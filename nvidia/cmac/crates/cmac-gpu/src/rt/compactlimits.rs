//! How much one frame may compact of the prebuilt bottom levels, and which of them go first
//! (`super::compact_prebuilt`, `CMAC_RT_COMPACT_PREBUILT`).
//!
//! Ported from vodka (skuza-oss/vodka), v0.9.0 (e71f45a), commits 07bf934 and b79e623,
//! `crates/larp-gpu/src/rt.rs` (`compact_most`, `rt_pressure`, `CompactCandidate::priority`,
//! `CompactBudget`, `prioritize`) with its tests. GPL-3.0-or-later. 2026-12-22.
//!
//! What: a call copied up to 64 structures whatever their size. Now a frame's copies are of
//! at most 64 MiB of sources, and past the card's memory target of at most 128 MiB and 256
//! structures, those that give the most back first. `CMAC_RT_COMPACT_MOST=<n>` names the
//! count for both (`0`: none).
//! Why: a frame that copies hundreds of megabytes of structures is a hitch, and a full card
//! needs the memory back sooner.
//! Not ported: vodka's a38d381 lets no compaction start or land while a title copy of the
//! structure is recorded and not yet run, because its lists can run again with another
//! generation behind the name. Here a title copy holds its source's range until its list is
//! reset (`super::copied`), lists never run twice, and a landed compaction only moves the
//! name to the new range: the copy still reads the bytes it was recorded with.

use std::cmp::Reverse;
use std::sync::OnceLock;

fn most_setting(value: Option<&str>) -> Option<usize> {
    value?.trim().parse().ok()
}

/// The structures one call may compact: `CMAC_RT_COMPACT_MOST`, else 64, or 256 with the
/// card's memory `pressed`.
pub(super) fn most(pressed: bool) -> usize {
    static LIMIT: OnceLock<Option<usize>> = OnceLock::new();
    LIMIT
        .get_or_init(|| most_setting(std::env::var("CMAC_RT_COMPACT_MOST").ok().as_deref()))
        .unwrap_or(if pressed { 256 } else { 64 })
}

/// The card's memory in use is past the layer's target.
pub(super) fn pressed(figures: Option<crate::cardmem::Figures>) -> bool {
    figures.is_some_and(|f| f.budget != 0 && f.used > f.target())
}

/// A structure to compact as the choice sees it: the bytes of its range, its compacted size
/// and its name.
pub(super) type Sized = (u64, u64, u64);

/// The first `most` of `found`, best first: one with a buffer of its own (over half a slab of
/// `regular` bytes; its memory goes back at once, no sibling holds it), then the most bytes
/// given back.
pub(super) fn prioritize<T>(found: &mut Vec<T>, most: usize, regular: u64, sized: impl Fn(&T) -> Sized) {
    let priority = |c: &T| {
        let (old, size, name) = sized(c);
        Reverse((old > regular / 2, old.saturating_sub(size.next_multiple_of(256)), name))
    };
    if found.len() > most {
        found.select_nth_unstable_by_key(most, priority);
        found.truncate(most);
    }
    found.sort_unstable_by_key(priority);
}

/// The bytes of sources copied in the frame under way.
#[derive(Default)]
pub(super) struct Budget {
    frame: u64,
    bytes: u64,
}

impl Budget {
    pub(super) const fn new() -> Budget {
        Budget { frame: 0, bytes: 0 }
    }

    /// Cuts `found` to what `frame` has left: 64 MiB of sources, 128 with memory `pressed`.
    /// Several lists can record top levels in one frame. One oversized source is always let
    /// in at the start of a frame, so it cannot starve.
    pub(super) fn reserve<T>(&mut self, frame: u64, pressed: bool, found: &mut Vec<T>, old: impl Fn(&T) -> u64) {
        if self.frame < frame {
            *self = Budget { frame, bytes: 0 };
        }
        let limit: u64 = if pressed { 128 << 20 } else { 64 << 20 };
        for i in 0..found.len() {
            let len = old(&found[i]);
            if self.bytes != 0 && self.bytes.saturating_add(len) > limit {
                found.truncate(i);
                break;
            }
            self.bytes += len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    fn lengths(v: &[Sized]) -> Vec<u64> {
        v.iter().map(|c| c.0).collect()
    }

    // vodka v0.9.0 `pressure_candidates_prioritize_own_slabs_and_largest_savings_within_byte_cap`.
    #[test]
    fn pressure_candidates_prioritize_own_slabs_and_largest_savings_within_byte_cap() {
        let candidate = |old: u64, size: u64| -> Sized { (old, size, old) };
        let mut found = vec![
            candidate(MIB, MIB / 4),
            candidate(32 << 10, 16 << 10),
            candidate(2 * MIB, 7 * MIB / 4),
            candidate(3 * MIB, 5 * MIB / 2),
            candidate(125 * MIB, 60 * MIB),
        ];
        let mut tight = found.clone();
        prioritize(&mut tight, 4, 2 * MIB, |c| *c);
        assert_eq!(lengths(&tight), [125 * MIB, 3 * MIB, 2 * MIB, MIB]);
        prioritize(&mut found, 4, 4 * MIB, |c| *c);
        assert_eq!(lengths(&found), [125 * MIB, 3 * MIB, MIB, 2 * MIB]);
        let mut budget = Budget::default();
        budget.reserve(1, true, &mut found, |c| c.0);
        assert_eq!(lengths(&found), [125 * MIB, 3 * MIB]);
        let mut again = vec![candidate(MIB, 512)];
        budget.reserve(1, true, &mut again, |c| c.0);
        assert!(again.is_empty());
        budget.reserve(2, false, &mut found, |c| c.0);
        assert_eq!(lengths(&found), [125 * MIB], "one oversized source is let in");
        let mut calm = vec![candidate(64 * MIB, 256), candidate(MIB, 512)];
        budget.reserve(3, false, &mut calm, |c| c.0);
        assert_eq!(lengths(&calm), [64 * MIB]);
    }

    // vodka v0.9.0 `only_over_target_use_increases_the_default_batch`.
    #[test]
    fn only_over_target_use_increases_the_default_batch() {
        let figures = |budget: u64, used: u64| crate::cardmem::Figures { budget, system: 0, used };
        assert!(!pressed(None));
        assert!(!pressed(Some(figures(0, 1))));
        let target = figures(8 << 30, 0).target();
        assert!(!pressed(Some(figures(8 << 30, target))));
        assert!(pressed(Some(figures(8 << 30, target + 1))));
    }

    #[test]
    fn the_count_is_a_number_or_nothing() {
        assert_eq!(most_setting(None), None);
        assert_eq!(most_setting(Some("")), None);
        assert_eq!(most_setting(Some("many")), None);
        assert_eq!(most_setting(Some(" 0 ")), Some(0));
        assert_eq!(most_setting(Some("512")), Some(512));
    }
}
