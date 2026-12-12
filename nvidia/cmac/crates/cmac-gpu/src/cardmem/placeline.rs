//! Revisit large read-only copies of title memory that fell back to the PC's
//! memory under the card's placement line or the copies' caps
//! (`crate::shadow` `card_for`, `window_mapped_for`): once the card has room
//! again, a copy that draws and dispatches still bind is made again in the
//! card's memory, up to [`PER_FRAME`] bytes a frame, and the table names the
//! new one. Without this a copy made while the world loaded (the card full of
//! what the load was bringing in) stayed in the PC's memory for as long as the
//! title kept its buffer, read across the bus by every draw.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) 64253c8, its port of
//! GIMZZY's `placeline` (GIMZZY's LarpCity fork v3.0.0, GPL-3.0-or-later);
//! 2026-12-10. `CMAC_PLACE_MOVE=1` (or `on`) turns it on. Off by default here
//! (on in vodka): this tree's copies differ from vodka's (windows with a card
//! copy, the host RAM floor, the carded copies' hints), the swap could not be
//! tried in the title, and a copy swapped at the wrong moment shows as stale
//! geometry.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use crate::askwhy::Who;
use crate::shadow::Shadow;

/// The most bytes moved to the card in one frame.
const PER_FRAME: u64 = 64 << 20;
/// A copy that did not fall back for room: never looked at.
const UNTRACKED: u64 = 0;
/// One that did, and was not bound since.
const SPILLED: u64 = 1;
/// One that shaders wrote, or that was moved: never moved (again).
const INELIGIBLE: u64 = u64::MAX;

/// Whether copies are moved (`CMAC_PLACE_MOVE`: `1`, `on` or `true`; read once).
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = asked(std::env::var("CMAC_PLACE_MOVE").ok().as_deref());
        tracing::info!(on, "card memory: copies that fell back to the PC's memory move to the card (CMAC_PLACE_MOVE)");
        on
    })
}

/// What a `CMAC_PLACE_MOVE` value asks.
fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        let v = v.trim();
        v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true")
    })
}

/// A copy's state for the mover: [`UNTRACKED`], [`SPILLED`], [`INELIGIBLE`],
/// or the frame until which its last read-only binding counts as recent
/// (the binding's frame + 2).
pub(crate) struct Mark(AtomicU64);

impl Mark {
    pub(crate) const fn new() -> Self {
        Self(AtomicU64::new(UNTRACKED))
    }

    /// The copy fell back to the PC's memory for want of room on the card.
    pub(crate) fn spilled(&mut self) {
        if enabled() {
            *self.0.get_mut() = SPILLED;
        }
    }

    /// The copy was bound by `who`: a draw's or a dispatch's read marks it
    /// recent; a title copy, a fill and the structure builder's ranges do not.
    pub(crate) fn asked(&self, who: Who) {
        let state = self.0.load(Relaxed);
        if state == UNTRACKED
            || state == INELIGIBLE
            || matches!(who, Who::CopySource | Who::CopyDest | Who::Fill | Who::RtRange | Who::RtWhole)
        {
            return;
        }
        let now = crate::frame::current() + 2;
        if state < now {
            // A recording thread may declare a write while another is
            // recording a read. INELIGIBLE must remain terminal.
            self.0.fetch_max(now, Relaxed);
        }
    }

    /// Shaders write the copy: it is never moved.
    pub(crate) fn wrote(&self) {
        if self.0.load(Relaxed) != UNTRACKED {
            self.0.store(INELIGIBLE, Relaxed);
        }
    }

    /// The copy was replaced by one on the card.
    pub(crate) fn promoted(&self) {
        self.0.store(INELIGIBLE, Relaxed);
    }

    fn eligible(&self) -> bool {
        !matches!(self.0.load(Relaxed), UNTRACKED | INELIGIBLE)
    }

    /// Whether the copy was bound read-only in `frame` or the one before.
    pub(crate) fn recent(&self, frame: u64) -> bool {
        let state = self.0.load(Relaxed);
        state > SPILLED && state != INELIGIBLE && state > frame
    }
}

/// The copies that fell back, until they are moved, written or dropped.
static SPILLS: Mutex<Vec<Weak<Shadow>>> = Mutex::new(Vec::new());

/// Called after a copy is stored, with neither table of copies locked.
pub(crate) fn note(copy: &Arc<Shadow>) {
    // A recording thread may already have bound the copy after the table
    // was unlocked. Its frame stamp still identifies an eligible spill.
    if copy.place.eligible() {
        SPILLS.lock().unwrap_or_else(|e| e.into_inner()).push(Arc::downgrade(copy));
    }
}

/// Called under the submission lock before any new flight is planned: once a
/// frame, moves the recently bound fallen-back copies to the card while the
/// layer's budget has room (`super::placement_room`). A copy a flight in the
/// air writes, or with writes pending, is left for a later frame.
pub(crate) fn mover() {
    if !enabled() {
        return;
    }
    static LAST: AtomicU64 = AtomicU64::new(u64::MAX);
    let frame = crate::frame::current();
    if LAST.swap(frame, Relaxed) == frame {
        return;
    }

    let candidates: Vec<_> = {
        let mut spills = SPILLS.lock().unwrap_or_else(|e| e.into_inner());
        let mut candidates = Vec::new();
        spills.retain(|weak| {
            let Some(copy) = weak.upgrade() else { return false };
            if copy.place.recent(frame) {
                candidates.push(copy);
                true
            } else {
                copy.place.eligible()
            }
        });
        candidates
    };
    if candidates.is_empty() {
        return;
    }

    let mut room = super::placement_room().min(PER_FRAME);
    let mut moved = 0;
    for copy in candidates {
        if room == 0 {
            break;
        }
        let (start, len) = copy.span();
        let bytes = len.next_multiple_of(1 << 16);
        if bytes > room
            || crate::host::flights_write(start as usize, (start + len) as usize)
            || copy.writes_pending()
        {
            continue;
        }
        if crate::shadow::place_move(&copy, bytes, frame) {
            room -= bytes;
            moved += bytes;
        }
    }
    if moved != 0 {
        tracing::debug!(frame, mib = (moved as f64) / ((1 << 20) as f64), "card memory: moved read-only copies to the card");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_off_unless_asked() {
        for (value, on) in [(None, false), (Some("0"), false), (Some(""), false), (Some("1"), true), (Some(" ON "), true), (Some("true"), true)] {
            assert_eq!(asked(value), on, "{value:?}");
        }
    }

    #[test]
    fn only_recent_read_only_bindings_are_candidates() {
        let frame = crate::frame::current();
        let mark = Mark(AtomicU64::new(SPILLED));
        mark.asked(Who::CopySource);
        assert!(!mark.recent(frame));
        mark.asked(Who::RtWhole);
        assert!(!mark.recent(frame));
        mark.asked(Who::Vertex);
        assert!(mark.eligible());
        assert!(mark.recent(frame));
        assert!(mark.recent(frame + 1));
        assert!(!mark.recent(frame + 2));
        mark.wrote();
        mark.asked(Who::Index);
        assert!(!mark.recent(frame));
        assert!(!mark.eligible());
        // A copy that never fell back is never tracked, whatever binds or writes it.
        let untracked = Mark::new();
        untracked.asked(Who::Vertex);
        untracked.wrote();
        assert!(!untracked.eligible() && !untracked.recent(frame));
    }
}
