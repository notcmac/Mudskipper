//! **p15-a3 (2026-12-26): card detile pieces grouped without the trial bundle.**
//!
//! `Host::mips_send` records each piece detiled on the card (`crate::detile_gpu`) as its own
//! sequence: a barrier into the unordered state, the root signature and pipeline, the dispatch, a
//! barrier into the copy state, the copy, a barrier back to the common state. The grouped recorder
//! (`detile_gpu/batch.rs`) records up to eight adjacent pieces of one scratch buffer with one pair
//! of barriers and one root signature and pipeline. It runs today only with the two trial bundles
//! `CMAC_REV7=stream` and `CMAC_REV5=stream` together; `CMAC_REV7=stream` also changes how the CPU
//! slices of a read are committed (`crate::mips`), and `CMAC_REV5` is all or nothing [read in code].
//! The grouped recorder needs only the scratch pool's per-range leases (`Order::Ranges`, each piece
//! its own span) and the host retiring every piece's lease with its submission.
//!
//! `CMAC_AMD_DETILE_GROUP` (AMD cards only, off by default) turns on just those three: the scratch
//! order by ranges, the grouped recorder and the per-range retirement. Nothing else of either
//! bundle. Each group is checked again before anything is recorded: every output range disjoint,
//! no piece's texture the input of another, no texture subresource twice (the "overlap assert"); a
//! group that fails is recorded piece by piece as before, and counted.
//!
//! The two `host.rs` lines (the grouped flag and the retirement) are ONE hook request
//! (`research/speed-plan/exec/hooks/mips.md`, p15-a3): the switch must not be flown before both are
//! in, because the ranges order with the old retirement (one hold per buffer) would free a piece's
//! range before its submission finished.
//!
//! Black box: the meta `amd.detile_grouped` (the line's text) once a minute while on, and the
//! fields `; detile groups: N pieces in G (most M), alone A, overlaps refused O
//! (CMAC_AMD_DETILE_GROUP)` at the end of the session watch's flicker line. The lane's codes
//! 817-824 are all used (p17-a1, p15-a1), so this is a meta, not an event. Off (unset, or any card
//! not AMD's): no counter is written, the scratch order, the recorded commands and the line are as
//! they were.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::super::Switch;

/// The switch's name.
pub const NAME: &str = "CMAC_AMD_DETILE_GROUP";

/// The switch (AMD cards only, off by default).
static SWITCH: Switch = Switch::new(NAME);

/// Whether card detile pieces are grouped on their own: [`NAME`] on an AMD card. Off this is one
/// read of a cached answer.
#[inline]
pub(crate) fn on() -> bool {
    SWITCH.on()
}

/// The counts since the start: groups, their pieces, the most pieces in one, pieces recorded alone,
/// groups refused by the overlap check. Written only while [`on`].
static GROUPS: AtomicU64 = AtomicU64::new(0);
static PIECES: AtomicU64 = AtomicU64::new(0);
static MOST: AtomicU64 = AtomicU64::new(0);
static ALONE: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// `detile_gpu::batch::record`: a group of `n` pieces was recorded.
#[inline]
pub(crate) fn grouped(n: usize) {
    if on() {
        GROUPS.fetch_add(1, Relaxed);
        PIECES.fetch_add(n as u64, Relaxed);
        MOST.fetch_max(n as u64, Relaxed);
    }
}

/// `detile_gpu::record`: a piece was recorded on its own.
#[inline]
pub(crate) fn alone() {
    if on() {
        ALONE.fetch_add(1, Relaxed);
    }
}

/// `detile_gpu::batch::record_with`: a group failed the overlap check and was not recorded.
#[inline]
pub(crate) fn refused() {
    if on() {
        REFUSED.fetch_add(1, Relaxed);
    }
}

/// One piece of a group as the overlap check sees it: its output range in the scratch buffer
/// (begin, end), its input buffer, its texture and subresource (pointers as numbers).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Extent {
    pub(crate) begin: u64,
    pub(crate) end: u64,
    pub(crate) input: usize,
    pub(crate) target: usize,
    pub(crate) subresource: u32,
}

/// Pure: whether the pieces of a group can share one pair of barriers. Every output range is
/// non-empty and apart from every other, no piece writes a texture another piece reads, and no
/// texture subresource is written twice (two copies into it would race once their barriers are
/// shared). Inputs may be shared: they are only read.
pub(crate) fn apart(pieces: &[Extent]) -> bool {
    pieces.iter().enumerate().all(|(i, a)| {
        a.begin < a.end
            && pieces[i + 1..].iter().all(|b| {
                (a.end <= b.begin || b.end <= a.begin)
                    && a.target != b.input
                    && b.target != a.input
                    && (a.target != b.target || a.subresource != b.subresource)
            })
    })
}

/// The flicker line's fields from the counts (pure).
fn fields(groups: u64, pieces: u64, most: u64, alone: u64, refused: u64) -> String {
    format!("; detile groups: {pieces} pieces in {groups} (most {most}), alone {alone}, overlaps refused {refused} ({NAME})")
}

/// The flicker line's minute (`super::minute`): while [`on`], adds the fields and sets the meta;
/// off, `line` is left as it is and nothing is set.
pub(super) fn minute(line: &mut String) {
    if !on() {
        return;
    }
    let (groups, pieces, most, alone, refused) =
        (GROUPS.load(Relaxed), PIECES.load(Relaxed), MOST.load(Relaxed), ALONE.load(Relaxed), REFUSED.load(Relaxed));
    let text = fields(groups, pieces, most, alone, refused);
    mudskipper_blackbox::set_meta("amd.detile_grouped", text.trim_start_matches("; "));
    let pack = mudskipper_blackbox::payload::pack_u32x2;
    super::super::event(super::EV_DETILE_GROUPED, 0, [groups, pieces, pack(most, alone), refused]);
    line.push_str(&text);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(begin: u64, end: u64, target: usize, subresource: u32) -> Extent {
        Extent { begin, end, input: 100 + target, target, subresource }
    }

    #[test]
    fn off_on_either_card_nothing_counts_and_the_line_is_as_it_was() {
        for amd in [false, true] {
            super::super::super::test_card(amd, || {
                // The switch is never set in tests: off on either card (NVIDIA's path unchanged).
                assert!(!on());
                grouped(3);
                alone();
                refused();
                let mut line = "session watch: flicker counters, ...".to_owned();
                let before = line.clone();
                minute(&mut line);
                assert_eq!(line, before, "off: the flicker line is byte for byte as it was");
            });
        }
        for c in [&GROUPS, &PIECES, &MOST, &ALONE, &REFUSED] {
            assert_eq!(c.load(Relaxed), 0, "off: no counter written");
        }
        assert!(!super::super::super::on_for(false, true));
        assert!(!super::super::super::on_for(true, false), "set on another card: off");
    }

    #[test]
    fn a_group_is_apart_only_with_disjoint_outputs_and_distinct_copies() {
        let a = piece(0, 512, 1, 0);
        let b = piece(512, 1024, 1, 1);
        let c = piece(1024, 2048, 2, 0);
        assert!(apart(&[a, b, c]));
        assert!(apart(&[a]));
        assert!(apart(&[]));
        assert!(!apart(&[a, piece(511, 1024, 2, 0)]), "outputs overlap by one byte");
        assert!(!apart(&[a, piece(1024, 1024, 2, 0)]), "an empty range");
        assert!(!apart(&[a, b, piece(2048, 2560, 1, 1)]), "the same subresource twice");
        let reads_a = Extent { input: a.target, ..c };
        assert!(!apart(&[a, reads_a]), "a piece reads a texture another writes");
        let shared_input = Extent { input: a.input, ..c };
        assert!(apart(&[a, shared_input]), "inputs are only read: they may be shared");
    }

    #[test]
    fn the_fields_name_pieces_groups_and_the_switch() {
        assert_eq!(
            fields(4, 13, 8, 7, 0),
            "; detile groups: 13 pieces in 4 (most 8), alone 7, overlaps refused 0 (CMAC_AMD_DETILE_GROUP)"
        );
    }
}
