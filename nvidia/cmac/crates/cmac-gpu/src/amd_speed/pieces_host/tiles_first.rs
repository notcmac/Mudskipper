//! sc-cpu-01 (PLAN.md F0140, corrected): the map-only tile sends first in a graphics submission's
//! preparing (`CMAC_AMD_TILES_FIRST`, AMD cards only, off by default).
//!
//! With `CMAC_FOLD_SENDS` (`crate::foldsends`) the layer's lists for the graphics queue are held
//! while a graphics submission is prepared and go as the first lists of its own call. A tile
//! mapping sent while lists are held first sends them in a call of their own
//! (`Host::tiles_send`, `foldsends::n::FLUSH_TILES`), one more ExecuteCommandLists boundary. The
//! reserved buffers' mappings (`crate::sparse::send`) and the alias pool's (`crate::poolheap::send`)
//! go out late in the preparing (the pieces' step, the texture step, after the copy fence's signal),
//! after the texture objects' and texture events' lists were held.
//!
//! With this switch on, the **new mappings only** go once at the start of the preparing, right after
//! the holder is opened and before anything is held (`Host::submit`, before `object_send`), so their
//! send finds nothing to flush. New mappings need no wait (nothing sent before reaches their tiles)
//! and run ahead of everything of the submission either way; the pieces' buffers still go behind
//! the copies sent so far first (`sparse::tiles_after_copies`), and the copy queue goes behind the
//! alias pool's mappings at once (`Host::copies_behind_tiles`, as the texture step did), the pieces'
//! copies behind theirs where they are sent (`Host::pieces_send`, `small_and_heap_send`, as now).
//! **Unmaps stay where they are** (they go behind every copy and compute flight in the air), and a
//! dead buffer's new mappings stay with its unmaps, in their old order. Later sends in the same
//! preparing find what is new since. The same mappings, at an earlier place on the same queue: no
//! command, view or byte the lists see changes; frame generation is not touched.
//!
//! Expected gain [estimate, PLAN.md]: 0-0.01 ms a frame (about 0.2 extra calls a frame [measured
//! there] at about 0.045 ms a boundary [measured there], of which only the map-only share goes).
//! Kept if neutral and the split count falls.
//!
//! The black box: code 768 `tiles_first`, with the fold-sends line (the periodic lines) when anything
//! was counted: aux = 1 with the switch on; p0 = pack_u32x2(map-only sends moved, unmap sends left
//! late), p1 = pack_u32x2(FLUSH_TILES splits, submissions whose preparing sent mappings first),
//! p2 = pack_u32x2(the alias pool's sends moved, the reserved buffers' sends moved), p3 =
//! pack_u32x2(mappings moved, 0). The line:
//! `tiles first: map-only sends moved N, unmaps left M, FLUSH_TILES splits S ...`.
//! The counts are kept with the switch on or with the plan's counters (`CMAC_AMD_W0_COUNTERS` on an
//! AMD card), so the off run of an A/B shows its splits too. Off (and on every other card): one or
//! two atomic loads a call, no clock read, no atomic write, no line and no event.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// This item's black-box code (the lane's 764-771): `tiles_first`.
pub const CODE: u16 = 768;

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_TILES_FIRST";

static ON: super::super::Switch = super::super::Switch::new(SWITCH);

/// Whether the switch is on (set and an AMD card).
#[inline]
pub fn on() -> bool {
    ON.on()
}

/// Whether the counts are kept: the switch on or the plan's counters.
#[inline]
fn counting() -> bool {
    on() || super::super::w0::on()
}

/// Whether a submission's preparing sends its new mappings first (pure): only a graphics submission
/// whose sends are folded (`folding`: the holder is open, so a tile send would split it), and only
/// with the switch on. The switch is not read for any other submission.
pub fn early_for(folding: bool, on: impl FnOnce() -> bool) -> bool {
    folding && on()
}

/// The counts since the last line; a type so the tests can keep their own.
pub(crate) struct Counts {
    /// Tile sends made first (one per `tiles_send` call), and of them the alias pool's and the
    /// reserved buffers'.
    pool: AtomicU64,
    sparse: AtomicU64,
    /// Mappings (regions) the reserved buffers' first sends held.
    maps: AtomicU64,
    /// Submissions whose preparing sent anything first.
    submissions: AtomicU64,
    /// Unmap sends left at their late places (`crate::sparse::send`).
    unmaps: AtomicU64,
    /// Held lists sent apart for a tile mapping (`foldsends::n::FLUSH_TILES`).
    splits: AtomicU64,
}

impl Counts {
    pub(crate) const fn new() -> Self {
        Self {
            pool: AtomicU64::new(0),
            sparse: AtomicU64::new(0),
            maps: AtomicU64::new(0),
            submissions: AtomicU64::new(0),
            unmaps: AtomicU64::new(0),
            splits: AtomicU64::new(0),
        }
    }

    // (Called from the hooks the registry applies: `exec/hooks/pieces-host.md`.)
    #[cfg_attr(not(test), allow(dead_code))]
    fn moved(&self, pool: bool, sparse_maps: usize) {
        if !pool && sparse_maps == 0 {
            return;
        }
        self.pool.fetch_add(u64::from(pool), Relaxed);
        self.sparse.fetch_add(u64::from(sparse_maps != 0), Relaxed);
        self.maps.fetch_add(sparse_maps as u64, Relaxed);
        self.submissions.fetch_add(1, Relaxed);
    }

    /// The counts, reset; `None` if nothing was counted.
    fn take(&self) -> Option<Taken> {
        let all = [&self.pool, &self.sparse, &self.maps, &self.submissions, &self.unmaps, &self.splits];
        if all.iter().all(|a| a.load(Relaxed) == 0) {
            return None;
        }
        Some(Taken {
            pool: self.pool.swap(0, Relaxed),
            sparse: self.sparse.swap(0, Relaxed),
            maps: self.maps.swap(0, Relaxed),
            submissions: self.submissions.swap(0, Relaxed),
            unmaps: self.unmaps.swap(0, Relaxed),
            splits: self.splits.swap(0, Relaxed),
        })
    }
}

static COUNTS: Counts = Counts::new();

/// Hook (`Host::submit`, right after the `CMAC_FOLD_SENDS` holder is opened, before
/// `object_send`): with the switch on and a folded graphics submission, the new mappings of the
/// alias pool and of the reserved buffers go now. `true` where the alias pool sent any, so the
/// caller puts the copy queue behind them (`Host::copies_behind_tiles`), as the texture step did.
/// Off (and on every other card): one atomic load, nothing sent.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn send_first(host: &crate::host::Host, folding: bool) -> bool {
    if !early_for(folding, on) {
        return false;
    }
    // The order of the late places with copy batching (`small_and_heap_send`): the pool's, then
    // the reserved buffers'. Different resources: their order between them does not matter.
    let pool = crate::poolheap::send(host);
    let sparse_maps = crate::sparse::send_maps(host);
    COUNTS.moved(pool, sparse_maps);
    pool
}

/// Hook (`crate::sparse::send`): an unmap send left at its late place. Nothing unless counting.
#[inline]
pub(crate) fn unmaps_left() {
    if counting() {
        COUNTS.unmaps.fetch_add(1, Relaxed);
    }
}

/// Hook (`crate::foldsends::flush`, where it gives lists back): held lists sent apart, for a tile
/// mapping when `tiles`. Nothing unless counting and `tiles`.
#[inline]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn flushed(tiles: bool) {
    if tiles && counting() {
        COUNTS.splits.fetch_add(1, Relaxed);
    }
}

/// A line's counts, as [`Counts::take`] gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub pool: u64,
    pub sparse: u64,
    pub maps: u64,
    pub submissions: u64,
    pub unmaps: u64,
    pub splits: u64,
}

impl Taken {
    /// Map-only tile sends moved first.
    pub fn moved(&self) -> u64 {
        self.pool + self.sparse
    }
}

/// The black box's four words (module comment). `aux`: 1 with the switch on.
pub fn words(on: bool, t: &Taken) -> (u16, [u64; 4]) {
    let pack = mudskipper_blackbox::payload::pack_u32x2;
    let c = |v: u64| v.min(u64::from(u32::MAX));
    (
        u16::from(on),
        [
            pack(c(t.moved()), c(t.unmaps)),
            pack(c(t.splits), c(t.submissions)),
            pack(c(t.pool), c(t.sparse)),
            pack(c(t.maps), 0),
        ],
    )
}

/// The line's text.
pub fn line(on: bool, t: &Taken) -> String {
    format!(
        "tiles first: map-only sends moved {} (alias pool {}, reserved buffers {} with {} mappings; over {} \
         submissions), unmaps left {}, FLUSH_TILES splits {} ({}; {SWITCH}, CMAC_AMD_W0_COUNTERS; sc-cpu-01)",
        t.moved(),
        t.pool,
        t.sparse,
        t.maps,
        t.submissions,
        t.unmaps,
        t.splits,
        if on { "on" } else { "off" },
    )
}

/// Hook (the periodic lines, right after `crate::foldsends::report()`): the line and the black
/// box's `tiles_first` (768), when anything was counted. Off: one or two atomic loads.
pub fn say() {
    if !counting() {
        return;
    }
    let on = on();
    let Some(t) = COUNTS.take() else { return };
    tracing::info!(moved = t.moved(), unmaps = t.unmaps, splits = t.splits, "{}", line(on, &t));
    if mudskipper_blackbox::running() {
        let (aux, p) = words(on, &t);
        super::super::event(CODE, aux, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_or_on_another_card_nothing_moves() {
        // Another card: off whatever the environment says, so the hook sends nothing.
        assert!(!crate::amd_speed::test_card(false, on));
        assert!(!crate::amd_speed::test_card(false, || early_for(true, on)));
        assert!(!crate::amd_speed::test_card(false, counting));
        // An unfolded submission never, and the switch is not even read for one.
        assert!(!early_for(false, || panic!("read for an unfolded submission")));
        assert!(!early_for(true, || false));
        assert!(early_for(true, || true));
        // The vendor gate: asked on another card stays off.
        assert!(!crate::amd_speed::on_for(true, false));
    }

    #[test]
    fn off_nothing_is_counted() {
        // On another card the hooks count nothing (they write the shared counts only when counting).
        crate::amd_speed::test_card(false, || {
            unmaps_left();
            flushed(true);
        });
        let c = Counts::new();
        // A first send that sent nothing is not counted.
        c.moved(false, 0);
        assert_eq!(c.take(), None);
    }

    #[test]
    fn counts_and_resets() {
        let c = Counts::new();
        c.moved(true, 3);
        c.moved(false, 2);
        c.moved(true, 0);
        c.unmaps.fetch_add(1, Relaxed);
        c.splits.fetch_add(4, Relaxed);
        let t = c.take().unwrap();
        assert_eq!(t, Taken { pool: 2, sparse: 2, maps: 5, submissions: 3, unmaps: 1, splits: 4 });
        assert_eq!(t.moved(), 4);
        assert_eq!(c.take(), None, "reset");
    }

    #[test]
    fn words_and_line() {
        let t = Taken { pool: 2, sparse: 5, maps: 11, submissions: 6, unmaps: 3, splits: 1 };
        let (aux, p) = words(true, &t);
        let un = mudskipper_blackbox::payload::unpack_u32x2;
        assert_eq!(aux, 1);
        assert_eq!(un(p[0]), [7, 3]);
        assert_eq!(un(p[1]), [1, 6]);
        assert_eq!(un(p[2]), [2, 5]);
        assert_eq!(un(p[3]), [11, 0]);
        assert_eq!(words(false, &t).0, 0);
        assert_eq!(
            line(true, &t),
            "tiles first: map-only sends moved 7 (alias pool 2, reserved buffers 5 with 11 mappings; over 6 \
             submissions), unmaps left 3, FLUSH_TILES splits 1 (on; CMAC_AMD_TILES_FIRST, CMAC_AMD_W0_COUNTERS; \
             sc-cpu-01)"
        );
        assert!(SWITCH.starts_with(crate::amd_speed::PREFIX));
        assert!(crate::amd_speed::plan_code(CODE));
        assert_eq!(mudskipper_blackbox::schema::reserved_events::speed_plan_lane(CODE), Some("speed plan: pieces-host"));
    }
}
