//! `CMAC_INDIRECT_ADAPTIVE_SPLIT` (on unless `0`): an indirect dispatch
//! of the final gather or of the projected decals runs in as many parts as its tile list
//! can hold, not always in all [`SPLIT`] of them, and as the title made it (no clamp pass
//! at all) where one part holds the whole list.
//!
//! Ported from vodka (skuza-oss/vodka), v0.9.0 (e71f45a), commit ffcd228,
//! `crates/larp-gpu/src/indirect.rs` (`adaptive_split_enabled`, `TileList`,
//! `gather_groups`, `decal_groups`, `parts_for_groups`, `tile_list`,
//! `PipelineFlags::active_parts`) with its tests. GPL-3.0-or-later. 2026-12-22. Vodka has it
//! off unless `LARP_INDIRECT_ADAPTIVE_SPLIT=1`; on here by the owner's word of the same day.
//!
//! What: the six programs below append to a list of one word (or of fixed words) per
//! screen tile, and run one group per entry. The list's capacity in bytes, read from the
//! views the dispatch has bound (`crate::draw` `State::split_groups`), bounds the groups
//! the record can ask: `groups / PART`, rounded up, parts are enough.
//! Why: every part is an `ExecuteIndirect` and a root constant, and the clamp before them
//! is a compute pass with its own pipeline and a wait after it; at the owner's 1707x960
//! the gather's list holds 51,360 groups, which one part runs.
//! Case: only for the six programs by hash and thread
//! shape, only where every view read is the exact one expected. Anything else: all
//! [`SPLIT`] parts, as before.
//! Here as in vodka the program's kind is kept in its pipeline's flags
//! (`super::PipelineFlags`, later on the same day). CMAC's [`SPLIT`] is 4
//! where vodka's is 6: the arithmetic is the same, its tests' tables are capped at ours.

use super::{PART, SPLIT};

/// Whether a `CMAC_INDIRECT_ADAPTIVE_SPLIT` value leaves it on: any but `0` and `off`.
fn adaptive_setting(value: Option<&str>) -> bool {
    !value.is_some_and(|s| matches!(s.trim(), "0" | "off"))
}

/// `CMAC_INDIRECT_ADAPTIVE_SPLIT` (read once; on unless `0` or `off`).
pub(crate) fn adaptive_split_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = adaptive_setting(std::env::var("CMAC_INDIRECT_ADAPTIVE_SPLIT").ok().as_deref());
        tracing::info!(
            "indirect dispatches: the final gather and the decals run in {} parts (CMAC_INDIRECT_ADAPTIVE_SPLIT)",
            if on { "as many as their lists hold" } else { "all their" }
        );
        on
    })
}

/// Only one-dimensional lists with a known entry layout. A texture by
/// itself says nothing about how many times the writer can append a tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TileList {
    Gather,
    DecalReduce,
    DecalResolve,
}

// Two equal lists, each one word per 16x16 tile. List 1 starts at
// tilesW * tilesH (940c2635dc1312f4). Both index within their list by
// group >> 3, or >> 2 for checkerboarding.
pub(crate) fn gather_groups((w, h): (u32, u32), mask: (u32, u32), list_bytes: u64) -> Option<u64> {
    let grid = (w.div_ceil(16), h.div_ceil(16));
    let tiles = u64::from(grid.0) * u64::from(grid.1);
    (tiles != 0 && mask == grid && list_bytes == tiles * 2 * 4).then_some(tiles * 8)
}

// One word and one four-word mask per 8x8 group. The two variants
// walk the same allocation from opposite ends. Allow 16x16 padding.
pub(crate) fn decal_groups((w, h): (u32, u32), list_bytes: u64, mask_bytes: u64) -> Option<u64> {
    let dense = u64::from(w.div_ceil(8)) * u64::from(h.div_ceil(8));
    let padded = u64::from(w.div_ceil(16)) * u64::from(h.div_ceil(16)) * 4;
    [dense, padded].into_iter().find(|&n| n != 0 && list_bytes == n * 4 && mask_bytes == n * 16)
}

/// The parts that run `groups` groups: all of them for none (nothing known) and for more
/// than they hold (the clamp then decides, as before).
fn parts_for_groups(groups: u64) -> u32 {
    let parts = groups.div_ceil(u64::from(PART));
    if parts == 0 { SPLIT } else { parts.min(u64::from(SPLIT)) as u32 }
}

pub(super) fn tile_list(hash: &str, threads: Option<[u32; 3]>) -> Option<TileList> {
    Some(match (hash, threads) {
        ("2dc364df5d3278b8" | "940c2635dc1312f4", Some([8, 4, 1])) => TileList::Gather,
        ("1f1fbd86759b3da2" | "b96880482a17f632", Some([64, 1, 1])) => TileList::DecalReduce,
        ("c4183d3cbee28e8e" | "e4a9f58e3acfcf7b", Some([64, 1, 1])) => TileList::DecalResolve,
        // The shadow counts depend on content. Neither a reflection
        // texture (possibly half size) nor Transmission establishes the
        // writer's grid.
        _ => return None,
    })
}

/// The parts an indirect dispatch of a program over `layout` ([`tile_list`]) is executed in:
/// [`SPLIT`] unless `enabled`, the program is one of the tile lists' and `inspect` reads a
/// capacity for it from the bound views.
pub(super) fn parts_of(enabled: bool, layout: Option<TileList>, inspect: impl FnOnce(TileList) -> Option<u64>) -> u32 {
    if enabled { layout.and_then(inspect).map_or(SPLIT, parts_for_groups) } else { SPLIT }
}

/// [`parts_of`] program `hash` with thread shape `threads`.
#[cfg(test)]
fn active_parts(enabled: bool, hash: &str, threads: Option<[u32; 3]>, inspect: impl FnOnce(TileList) -> Option<u64>) -> u32 {
    parts_of(enabled, tile_list(hash, threads), inspect)
}

#[cfg(test)]
mod tests {
    //! vodka v0.9.0's tests of the same names (`indirect.rs`), their tables capped at
    //! CMAC's four parts.
    use super::super::OVER;
    use super::*;

    #[test]
    fn adaptive_split_is_on_unless_turned_off() {
        assert!(adaptive_setting(None));
        assert!(adaptive_setting(Some("")));
        assert!(adaptive_setting(Some("1")));
        assert!(!adaptive_setting(Some(" 0 ")));
        assert!(!adaptive_setting(Some("off")));
    }

    #[test]
    fn adaptive_parts_round_up_and_preserve_the_full_clamp_limit() {
        assert_eq!(parts_for_groups(0), SPLIT);
        assert_eq!(parts_for_groups(65_535), 1);
        assert_eq!(parts_for_groups(65_536), 2);
        for n in 1..=SPLIT {
            let edge = u64::from(n * PART);
            assert_eq!(parts_for_groups(edge - 1), n);
            assert_eq!(parts_for_groups(edge), n);
            assert_eq!(parts_for_groups(edge + 1), (n + 1).min(SPLIT));
        }
        assert_eq!(parts_for_groups(u64::MAX), SPLIT);
    }

    #[test]
    fn adaptive_lists_use_the_current_render_grid() {
        // Revisit a smaller grid after an ultrawide one. Neither the
        // display nor a previous dispatch sets the bound.
        // (vodka's table, for six parts; ours are four at most. The owner's render size,
        // 1707x960, is the second row: one part for both.)
        for (w, h, x, y, gather, decal) in [
            (1280, 720, 80, 45, 1, 1),
            (1707, 960, 107, 60, 1, 1),
            (1920, 1080, 120, 68, 1, 1),
            (1920, 1089, 120, 69, 2, 1),
            (2560, 1440, 160, 90, 2, 1),
            (3440, 1440, 215, 90, 3, 2),
            (3840, 2160, 240, 135, 4, 2),
            (3840, 2176, 240, 136, 4, 2),
            (5120, 2160, 320, 135, 6, 3),
            (7680, 4320, 480, 270, 6, 6),
            (1279, 719, 80, 45, 1, 1),
        ] {
            let tiles = u64::from(x) * u64::from(y);
            let groups = gather_groups((w, h), (x, y), tiles * 8).unwrap();
            assert_eq!(groups, tiles * 8);
            assert_eq!(parts_for_groups(groups), SPLIT.min(gather), "{w}x{h}");
            let groups = decal_groups((w, h), tiles * 16, tiles * 64).unwrap();
            assert_eq!(groups, tiles * 4);
            assert_eq!(parts_for_groups(groups), SPLIT.min(decal), "{w}x{h}");
        }
        assert_eq!(decal_groups((1920, 1080), 32_400 * 4, 32_400 * 16), Some(32_400));
        assert_eq!(decal_groups((2048, 2048), 65_536 * 4, 65_536 * 16), Some(65_536));
    }

    #[test]
    fn adaptive_lists_require_matching_capacities() {
        assert_eq!(gather_groups((0, 720), (0, 45), 0), None);
        assert_eq!(gather_groups((1280, 720), (45, 80), 28_800), None);
        assert_eq!(gather_groups((1280, 720), (80, 45), 65_280), None);
        assert_eq!(gather_groups((1280, 720), (80, 45), 14_400), None);
        assert_eq!(decal_groups((1280, 0), 0, 0), None);
        assert_eq!(decal_groups((1280, 720), 14_400 * 4, 14_399 * 16), None);
        assert_eq!(decal_groups((1280, 720), 14_400 * 4 + 1, 14_400 * 16), None);
        assert_eq!(decal_groups((u32::MAX, u32::MAX), 4, 16), None);
    }

    #[test]
    fn adaptive_split_requires_a_known_one_dimensional_list() {
        let mut lists = 0;
        for &hash in OVER {
            let (shape, layout) = match hash {
                "2dc364df5d3278b8" | "940c2635dc1312f4" => ([8, 4, 1], TileList::Gather),
                "1f1fbd86759b3da2" | "b96880482a17f632" => ([64, 1, 1], TileList::DecalReduce),
                "c4183d3cbee28e8e" | "e4a9f58e3acfcf7b" => ([64, 1, 1], TileList::DecalResolve),
                _ => {
                    for shape in [[8, 4, 1], [64, 1, 1], [8, 8, 1]] {
                        assert_eq!(active_parts(true, hash, Some(shape), |_| unreachable!()), SPLIT);
                    }
                    continue;
                }
            };
            lists += 1;
            // Off: nothing is read and every part runs, as before the port.
            assert_eq!(active_parts(false, hash, Some(shape), |_| unreachable!()), SPLIT);
            assert_eq!(active_parts(true, hash, Some(shape), |_| None), SPLIT);
            for other in [None, Some([8, 4, 2]), Some([1, 64, 1])] {
                assert_eq!(active_parts(true, hash, other, |_| unreachable!()), SPLIT);
            }
            for (groups, expected) in [(65_280, 1), (115_200, 2), (345_600, SPLIT)] {
                let n = active_parts(true, hash, Some(shape), |actual| {
                    assert_eq!(actual, layout);
                    Some(groups)
                });
                assert_eq!(n, expected, "{hash}");
            }
        }
        // All six programs are among the ones executed in parts here too.
        assert_eq!(lists, 6);
        for hash in ["9a33a94e28209a2f", "unknown"] {
            assert_eq!(active_parts(true, hash, Some([8, 4, 1]), |_| unreachable!()), SPLIT);
        }
    }
}
