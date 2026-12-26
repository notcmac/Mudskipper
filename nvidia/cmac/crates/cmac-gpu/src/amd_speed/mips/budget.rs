//! **p09-a1 (= p15-a2, 2026-12-26): a byte and piece budget for each mip handles' list.**
//!
//! `Host::mips_send` takes every op the mip handles queued (`crate::mips::take`) into one list a
//! submission. After a burst of reads that list is long, and the frame it lands in stretches (the
//! plan's "mip-copy stretch": 0.065-0.068 ms a frame on the full track, longest 9.41 / 10.23 ms
//! [measured, 12-26]). With `CMAC_AMD_MIP_BUDGET` on an AMD card, `take` hands over only a prefix
//! of the queue: once the list's bytes (uploads and card-detiled pieces) or pieces (subresource
//! copies, card pieces, kept-level copies) pass the [`Budget`], the list is cut, and **only right
//! after a `Shows` op**. The rest stays queued, in its order, for the next submission's list.
//!
//! Why the cut is safe [read in code, `crate::mips` and `crate::texevents`]:
//! - The ops of an exchange are queued under the queue's lock before its `Shows`
//!   (`crate::mips::exchange`, the loaded path), so a list cut right after a `Shows` holds every
//!   op that `Shows` stands behind. No `Shows` goes out before its ops ("Shows before its op" = 0
//!   by construction), and the order of the ops is never changed, only split between lists.
//! - A texture whose `Shows` waits is not the handle's entry yet (`texevents::handle_shows`: an
//!   unsent texture waits behind the entry), so makings go on showing the older texture, whose
//!   copies are ahead of every list: the picture shows the older level a submission longer, never
//!   an unfilled texture. This is why the item "may change the picture in motion" (PLAN.md 3,
//!   timing items) and needs the moving flip-book compare before it can be a default.
//! - The ops hold their textures and upload buffers (`Arc<Hosted>`, the buffer, the card piece's
//!   scratch hold), so nothing they name is freed while they wait. A loaded handle's level read
//!   before its upload is sent is read from its upload memory, as before (`mips::level_image`).
//! - A wait is bounded: after [`MOST_CUTS`] cut lists in a row the next list takes the whole queue
//!   (counted, "sent whole"), so a long burst can hold an exchange back at most that many
//!   submissions.
//!
//! Black box: the meta `amd.mip_budget_cut` (the line's text) once a minute while on, the log line
//! once at the first cut, and the fields `; mips_send cut (CMAC_AMD_MIP_BUDGET, B MiB / P pieces a
//! list): lists N, bytes moved X MB, ops moved O, shows moved S, sent whole after K cuts W` on the
//! session watch's flicker line. "shows moved" counts each exchange held back a submission: the
//! mip/pop-in count the moving flip-book compare reads. The lane's codes 817-824 are all used
//! (p17-a1, p15-a1), so this is a meta, not an event (a spare code is asked of the registry,
//! `research/speed-plan/exec/hooks/mips.md`).
//!
//! Off (unset, or any card not AMD's) `take` is as it was: one cached read, the whole queue taken,
//! no counter written, nothing said, the recorded commands byte for byte the same.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use super::super::Switch;

/// The switch's name.
pub const NAME: &str = "CMAC_AMD_MIP_BUDGET";

/// The switch (AMD cards only, off by default).
static SWITCH: Switch = Switch::new(NAME);

/// The budget's bytes a list, in MiB, when `CMAC_AMD_MIP_BUDGET_MB` names none: p15-a1's long-list
/// bytes (`sends::LONG_BYTES`) [estimate: the ordinary lists stay whole, the long ones are split].
pub const DEFAULT_MB: u64 = 16;
/// The budget's pieces a list when `CMAC_AMD_MIP_BUDGET_PIECES` names none: p15-a1's long-list ops.
pub const DEFAULT_PIECES: u64 = 256;
/// The most cut lists in a row; the list after them takes the whole queue.
pub const MOST_CUTS: u32 = 8;

/// A list's budget: it is cut once either is passed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Budget {
    pub(crate) bytes: u64,
    pub(crate) pieces: u64,
}

impl Budget {
    /// From the two values (`None`, empty, 0 or not a number: the default).
    fn from(mb: Option<&str>, pieces: Option<&str>) -> Budget {
        let read = |v: Option<&str>, default: u64| {
            v.and_then(|v| v.trim().parse::<u64>().ok()).filter(|&n| n > 0).unwrap_or(default)
        };
        Budget { bytes: read(mb, DEFAULT_MB).saturating_mul(1 << 20), pieces: read(pieces, DEFAULT_PIECES) }
    }

    fn passed(&self, bytes: u64, pieces: u64) -> bool {
        bytes > self.bytes || pieces > self.pieces
    }
}

/// One op as the budget sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Size {
    pub(crate) bytes: u64,
    pub(crate) pieces: u64,
    pub(crate) shows: bool,
}

/// A cut: the list takes the ops before `at`; the rest wait, with these sizes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cut {
    pub(crate) at: usize,
    pub(crate) ops: u64,
    pub(crate) bytes: u64,
    pub(crate) shows: u64,
}

/// Pure: where the list of `sizes` is cut, after `cuts` cut lists in a row. `None`: the whole
/// queue goes (within the budget, no `Shows` to cut after, or [`MOST_CUTS`] reached). A cut is
/// always right after a `Shows`: the last one before the budget is passed, or the first one after,
/// so a list always carries at least one exchange.
pub(crate) fn plan(sizes: &[Size], budget: Budget, cuts: u32) -> Option<Cut> {
    if cuts >= MOST_CUTS {
        return None;
    }
    let (mut bytes, mut pieces) = (0u64, 0u64);
    let mut after_shows = None;
    let mut at = None;
    for (i, s) in sizes.iter().enumerate() {
        bytes = bytes.saturating_add(s.bytes);
        pieces = pieces.saturating_add(s.pieces);
        let passed = budget.passed(bytes, pieces);
        if s.shows {
            after_shows = Some(i + 1);
            if passed {
                at = after_shows;
                break;
            }
        } else if passed && after_shows.is_some() {
            at = after_shows;
            break;
        }
    }
    let at = at.filter(|&at| at < sizes.len())?;
    let rest = &sizes[at..];
    Some(Cut {
        at,
        ops: rest.len() as u64,
        bytes: rest.iter().map(|s| s.bytes).sum(),
        shows: rest.iter().filter(|s| s.shows).count() as u64,
    })
}

/// An op's size: its bytes (as p15-a1 counts them) and pieces.
fn size(op: &crate::mips::Op) -> Size {
    use crate::mips::Op;
    use super::sends::footprint_bytes;
    match op {
        Op::Upload { copies, .. } => Size {
            bytes: copies.iter().map(|(_, f)| footprint_bytes(f)).sum(),
            pieces: copies.len() as u64,
            shows: false,
        },
        Op::GpuUpload { prepared, .. } => Size { bytes: footprint_bytes(&prepared.footprint), pieces: 1, shows: false },
        Op::Copy { subresources, .. } => Size { bytes: 0, pieces: subresources.len() as u64, shows: false },
        Op::Shows { .. } => Size { bytes: 0, pieces: 0, shows: true },
    }
}

/// The budget, read once (only while on).
fn budget() -> Budget {
    static B: OnceLock<Budget> = OnceLock::new();
    *B.get_or_init(|| {
        Budget::from(
            std::env::var("CMAC_AMD_MIP_BUDGET_MB").ok().as_deref(),
            std::env::var("CMAC_AMD_MIP_BUDGET_PIECES").ok().as_deref(),
        )
    })
}

/// Cut lists in a row (the bound on a wait).
static IN_A_ROW: AtomicU32 = AtomicU32::new(0);
/// The counts since the start: lists cut, ops moved, bytes moved, shows moved, lists sent whole
/// after [`MOST_CUTS`] cuts. Written only while on.
static LISTS: AtomicU64 = AtomicU64::new(0);
static OPS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static SHOWS: AtomicU64 = AtomicU64::new(0);
static WHOLE: AtomicU64 = AtomicU64::new(0);

/// `crate::mips::take`, under the queue's lock: where to cut the queued `ops` (`None`: take them
/// all, as before). Off this is one read of a cached answer and `None`.
#[inline]
pub(crate) fn cut(ops: &[crate::mips::Op]) -> Option<usize> {
    if !SWITCH.on() || ops.is_empty() {
        return None;
    }
    let sizes: Vec<Size> = ops.iter().map(size).collect();
    let b = budget();
    let row = IN_A_ROW.load(Relaxed);
    let Some(c) = plan(&sizes, b, row) else {
        if row >= MOST_CUTS {
            WHOLE.fetch_add(1, Relaxed);
        }
        IN_A_ROW.store(0, Relaxed);
        return None;
    };
    IN_A_ROW.store(row + 1, Relaxed);
    if LISTS.fetch_add(1, Relaxed) == 0 {
        tracing::info!(
            "mips_send cut: the first list cut after {} of {} ops, {} ops ({:.1} MB, {} shows) wait for the next \
             submission ({NAME}, {} MiB / {} pieces a list)",
            c.at,
            ops.len(),
            c.ops,
            c.bytes as f64 / (1u64 << 20) as f64,
            c.shows,
            b.bytes >> 20,
            b.pieces
        );
    }
    OPS.fetch_add(c.ops, Relaxed);
    BYTES.fetch_add(c.bytes, Relaxed);
    SHOWS.fetch_add(c.shows, Relaxed);
    Some(c.at)
}

/// The flicker line's fields from the counts (pure).
fn fields(b: Budget, lists: u64, ops: u64, bytes: u64, shows: u64, whole: u64) -> String {
    format!(
        "; mips_send cut ({NAME}, {} MiB / {} pieces a list): lists {lists}, bytes moved {:.1} MB, ops moved {ops}, \
         shows moved {shows}, sent whole after {MOST_CUTS} cuts {whole}",
        b.bytes >> 20,
        b.pieces,
        bytes as f64 / (1u64 << 20) as f64,
    )
}

/// The flicker line's minute (`super::minute`): while on, adds the fields and sets the meta
/// `amd.mip_budget_cut`; off, `line` is left as it is and nothing is set.
pub(super) fn minute(line: &mut String) {
    if !SWITCH.on() {
        return;
    }
    let (lists, ops, bytes, shows, whole) =
        (LISTS.load(Relaxed), OPS.load(Relaxed), BYTES.load(Relaxed), SHOWS.load(Relaxed), WHOLE.load(Relaxed));
    let text = fields(budget(), lists, ops, bytes, shows, whole);
    mudskipper_blackbox::set_meta("amd.mip_budget_cut", text.trim_start_matches("; "));
    let pack = mudskipper_blackbox::payload::pack_u32x2;
    super::super::event(super::EV_MIP_BUDGET_CUT, 0, [lists, ops, bytes, pack(shows, whole)]);
    line.push_str(&text);
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: Budget = Budget { bytes: 100, pieces: 10 };

    fn up(bytes: u64) -> Size {
        Size { bytes, pieces: 1, shows: false }
    }
    const SHOW: Size = Size { bytes: 0, pieces: 0, shows: true };

    /// Off (the switch is never set in tests), on an AMD card or another: the whole queue is taken
    /// as before, nothing is counted and the flicker line is byte for byte as it was.
    #[test]
    fn off_on_either_card_the_whole_queue_goes_and_nothing_counts() {
        for amd in [false, true] {
            super::super::super::test_card(amd, || {
                assert!(!SWITCH.on());
                assert_eq!(cut(&[]), None);
                let mut line = "session watch: flicker counters, ...".to_owned();
                let before = line.clone();
                minute(&mut line);
                assert_eq!(line, before, "off: the flicker line is as it was");
            });
        }
        for c in [&LISTS, &OPS, &BYTES, &SHOWS, &WHOLE] {
            assert_eq!(c.load(Relaxed), 0, "off: no counter written");
        }
        assert_eq!(IN_A_ROW.load(Relaxed), 0);
        assert!(!super::super::super::on_for(true, false), "set on another card: off");
    }

    #[test]
    fn within_the_budget_the_list_is_whole() {
        assert_eq!(plan(&[], B, 0), None);
        assert_eq!(plan(&[up(40), up(40), SHOW], B, 0), None);
        assert_eq!(plan(&[up(100), SHOW, up(0)], B, 0), None, "at the budget is within it");
    }

    #[test]
    fn a_cut_is_only_right_after_a_shows() {
        // Passed at the third upload: cut after the Shows before it.
        let s = [up(40), SHOW, up(40), up(40), SHOW];
        assert_eq!(plan(&s, B, 0), Some(Cut { at: 2, ops: 3, bytes: 80, shows: 1 }));
        // Passed before any Shows: the list goes on to the first one.
        let s = [up(90), up(90), SHOW, up(5), SHOW];
        assert_eq!(plan(&s, B, 0), Some(Cut { at: 3, ops: 2, bytes: 5, shows: 1 }));
        // Passed by pieces alone.
        let many: Vec<Size> = (0..12).map(|i| if i == 4 { SHOW } else { Size { bytes: 0, pieces: 1, shows: false } }).collect();
        assert_eq!(plan(&many, B, 0).map(|c| c.at), Some(5));
        // Every cut leaves no Shows ahead of an op it stands behind: the op just before the cut is
        // a Shows.
        for s in [&[up(40), SHOW, up(40), up(40), SHOW][..], &[up(200), SHOW, up(1), SHOW][..]] {
            let c = plan(s, B, 0).unwrap();
            assert!(s[c.at - 1].shows);
        }
    }

    #[test]
    fn no_shows_to_cut_after_or_the_last_op_a_shows_takes_all() {
        assert_eq!(plan(&[up(500), up(500)], B, 0), None, "no Shows: no cut");
        assert_eq!(plan(&[up(500), up(500), SHOW], B, 0), None, "nothing after the only Shows");
    }

    #[test]
    fn after_most_cuts_in_a_row_the_whole_queue_goes() {
        let s = [up(200), SHOW, up(200), SHOW];
        assert!(plan(&s, B, MOST_CUTS - 1).is_some());
        assert_eq!(plan(&s, B, MOST_CUTS), None);
    }

    #[test]
    fn the_budget_reads_its_values_or_the_defaults() {
        let d = Budget { bytes: DEFAULT_MB << 20, pieces: DEFAULT_PIECES };
        assert_eq!(Budget::from(None, None), d);
        assert_eq!(Budget::from(Some("0"), Some("x")), d);
        assert_eq!(Budget::from(Some(" 8 "), Some("64")), Budget { bytes: 8 << 20, pieces: 64 });
    }

    #[test]
    fn the_fields_name_the_switch_and_the_counts() {
        let b = Budget { bytes: 16 << 20, pieces: 256 };
        assert_eq!(
            fields(b, 3, 40, 5 << 20, 2, 1),
            "; mips_send cut (CMAC_AMD_MIP_BUDGET, 16 MiB / 256 pieces a list): lists 3, bytes moved 5.0 MB, ops moved \
             40, shows moved 2, sent whole after 8 cuts 1"
        );
    }
}
