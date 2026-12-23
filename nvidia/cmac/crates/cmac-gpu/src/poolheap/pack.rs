//! `CMAC_POOL_PACK`: more orders for the alias pool's members where they are
//! placed whole (not in tiles), beside the seven of
//! [`super::pack_alias_heaps_within`]: by where they lie in the title's own
//! pages, at that very place where it is allowed, and each at the first offset
//! that is free at all, not only at the end of another member. The layout that
//! takes the fewest bytes is kept, the seven's best unless one is smaller.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later), v0.9.0, 613d1d9,
//! `crates/larp-gpu/src/poolheap.rs` (`multi_order_pack`, `pack_offset`,
//! `layout_respects`), there from nerofrizzy/Whiskey 86cb4e1 via
//! recompdev/tequila 49973e7 (GPL-3.0); 2026-12-22. Off in vodka; on here
//! unless `0`, by the owner's word of the same day. `CMAC_UHD_PACK=0` leaves
//! pools of more than 256 members out.

use super::PAGE;
use std::collections::HashMap;

/// `CMAC_POOL_PACK`, read once: on unless `0`.
fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_POOL_PACK", "the alias pool is packed in more orders")
}

/// `CMAC_UHD_PACK`, read once: on unless `0`.
fn large_pools() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("CMAC_UHD_PACK").is_ok_and(|v| v.trim() == "0"))
}

/// A member as it is packed.
#[derive(Clone, Copy)]
struct Packed {
    size: u64,
    alignment: u64,
    heap: usize,
    address: usize,
}

/// The layout of `items` (`(size, alignment, heap, address)`) in `heaps_n`
/// heaps with these orders, `fallback` with the switch off, for a pool of more
/// members than they are tried for, or where none is smaller. `allow` (empty:
/// no limit) as in [`super::pack_one_order`]; `spans`, `bytes`: of each member,
/// the pages it lies on (page, from, to) and the title's bytes.
#[allow(clippy::type_complexity)]
pub(super) fn smaller(
    items: &[(u64, u64, usize, usize)],
    shares: &[Vec<bool>],
    allow: &[Vec<u64>],
    heaps_n: usize,
    pages: &[(&[([usize; 2], usize, usize)], u64)],
    fallback: (Vec<u64>, Heaps),
) -> (Vec<u64>, Heaps) {
    let large = items.len() > 256;
    if !on() || items.len() > 1024 || (large && !large_pools()) {
        return fallback;
    }
    // Where each member lies in the pool's pages laid end to end.
    let mut unique: Vec<[usize; 2]> = pages.iter().flat_map(|(spans, _)| spans.iter().map(|s| s.0)).collect();
    unique.sort_unstable();
    unique.dedup();
    let page_at: HashMap<[usize; 2], u64> = unique.iter().enumerate().map(|(k, &page)| (page, k as u64 * PAGE as u64)).collect();
    let hints: Vec<u64> = pages
        .iter()
        .map(|(spans, _)| spans.iter().filter_map(|&(page, from, _)| page_at.get(&page).map(|&at| at + from as u64)).min().unwrap_or(0))
        .collect();
    let expanded: Vec<bool> = items.iter().zip(pages).map(|(item, (_, bytes))| item.0 > *bytes).collect();
    let ones: Vec<Packed> =
        items.iter().map(|&(size, alignment, heap, address)| Packed { size, alignment, heap, address }).collect();
    let mut by_size: Vec<usize> = (0..items.len()).collect();
    by_size.sort_by_key(|&i| (std::cmp::Reverse(items[i].0), items[i].3));
    let most = |i: usize, j: usize| if allow.is_empty() { u64::MAX } else { allow[i][j] };
    multi_order_pack(&ones, heaps_n, &by_size, &hints, &expanded, shares, most, large, fallback)
}
/// A heap's members: (from, to, member).
pub(super) type Heaps = Vec<Vec<(u64, u64, usize)>>;

/// Use the same page and alignment rounding to score and allocate heaps.
fn heap_dimensions(members: impl Iterator<Item = (u64, u64)>) -> (u64, u64) {
    let page = PAGE as u64;
    let (top, alignment) = members.fold((page, page), |(top, align), (end, a)| (top.max(end), align.max(a)));
    (top.next_multiple_of(page).next_multiple_of(alignment), alignment)
}

fn heaps_bytes(ones: &[Packed], placed: &Heaps) -> u64 {
    placed.iter().map(|there| {
        heap_dimensions(there.iter().map(|&(_, end, i)| (end, ones[i].alignment))).0
    }).sum()
}

/// Whether in `placed` every member is on its alignment and every two
/// members overlap by no more than `allow`, and only where `shares` permits.
fn layout_respects(
    ones: &[Packed],
    offsets: &[u64],
    placed: &Heaps,
    shares: &[Vec<bool>],
    allow: impl Fn(usize, usize) -> u64,
) -> bool {
    placed.iter().all(|there| {
        there.iter().enumerate().all(|(k, &(a0, a1, i))| {
            offsets[i] == a0
                && a0 % ones[i].alignment.max(1) == 0
                && there[k + 1..].iter().all(|&(b0, b1, j)| {
                    let overlap = a1.min(b1).saturating_sub(a0.max(b0));
                    overlap == 0 || (shares[i][j] && shares[j][i] && overlap <= allow(i, j).min(allow(j, i)))
                })
        })
    })
}

/// Placed alias-pool packing in several orders (up to 256 members; with
/// `CMAC_UHD_PACK` up to 1024),
/// each member at the lowest aligned offset where it overlaps everything
/// placed by no more than `allow` and only what it `shares` a page with
/// ([`pack_offset`]). The layout whose heaps come to the fewest bytes is
/// kept, `fallback` (the size-ordered one made before) unless one is
/// strictly smaller; every candidate is checked against the same limits
/// ([`layout_respects`]) before it can be kept.
#[allow(clippy::too_many_arguments)]
fn multi_order_pack(
    ones: &[Packed],
    heaps_n: usize,
    by_size: &[usize],
    phys_hint: &[u64],
    expanded: &[bool],
    shares: &[Vec<bool>],
    allow: impl Fn(usize, usize) -> u64,
    large: bool,
    fallback: (Vec<u64>, Heaps),
) -> (Vec<u64>, Heaps) {
    let n = ones.len();
    let mut candidates = Vec::new();
    let mut run = |order: &[usize], hinted: bool| -> (Vec<u64>, Heaps) {
        let mut placed: Heaps = vec![Vec::new(); heaps_n];
        let mut offsets = vec![0u64; n];
        for &i in order {
            let one = &ones[i];
            let there = &mut placed[one.heap];
            let hint = hinted.then(|| phys_hint[i]);
            let at = pack_offset(one.size, one.alignment, hint, there, &mut candidates, |j| shares[i][j], |j| allow(i, j));
            offsets[i] = at;
            there.push((at, at + one.size, i));
        }
        (offsets, placed)
    };
    let mut trials: Vec<((Vec<u64>, Heaps), &'static str)> = Vec::new();
    trials.push((run(by_size, false), "size"));
    let mut by_phys: Vec<usize> = (0..n).collect();
    by_phys.sort_by_key(|&i| (expanded[i], phys_hint[i], std::cmp::Reverse(ones[i].size), ones[i].address));
    trials.push((run(&by_phys, true), "physical"));
    by_phys.sort_by_key(|&i| (expanded[i], std::cmp::Reverse(ones[i].size), phys_hint[i], ones[i].address));
    trials.push((run(&by_phys, true), "physical, largest first"));
    // Hard-to-place members first: each strategy re-sorts the last order
    // (stably), as the reference does.
    let mut order = by_size.to_vec();
    order.sort_by_key(|&i| std::cmp::Reverse(ones[i].alignment));
    let strategies = if large && n > 256 { 7 } else { 3 };
    for strategy in 0..strategies {
        match strategy {
            1 => order.sort_by_cached_key(|&i| shares[i].iter().filter(|&&b| b).count()),
            2 => order.sort_by_key(|&i| phys_hint[i]),
            3 => order.sort_by_key(|&i| std::cmp::Reverse(phys_hint[i])),
            4 => order.sort_by_key(|&i| ones[i].address),
            5 => order.sort_by_key(|&i| std::cmp::Reverse(ones[i].address)),
            6 => order.sort_by_cached_key(|&i| {
                // Large, poorly shareable members have the fewest options.
                let others = shares[i].iter().filter(|&&b| b).count() as u64;
                std::cmp::Reverse((ones[i].size / (1 + others), ones[i].size))
            }),
            _ => {}
        }
        trials.push((run(&order, false), "alignment/sharing"));
    }
    let before = heaps_bytes(ones, &fallback.1);
    let mut best = fallback;
    let mut best_total = before;
    let mut kind = "size (greedy)";
    for (trial, name) in trials {
        let bytes = heaps_bytes(ones, &trial.1);
        if bytes < best_total {
            if layout_respects(ones, &trial.0, &trial.1, shares, &allow) {
                best = trial;
                best_total = bytes;
                kind = name;
            } else {
                // (Never expected: `pack_offset` places under the same limits.)
                tracing::warn!(order = name, "alias pool packing: a candidate broke the overlap limits; not used");
            }
        }
    }
    tracing::info!(members = n, before, best_total, saved = before - best_total, order = kind, "alias pool packing");
    best
}

/// The lowest `alignment`-aligned offset for a member of `size` bytes that
/// overlaps every placed `(from, to, j)` by no more than `allow(j)`, and
/// only those it `shares` a page with. With
/// `phys_hint` (from the console's page map laid end to end), the hint on
/// its alignment is tried first, up then down, so staggered console
/// members keep their console layout where that is allowed.
fn pack_offset(
    size: u64,
    alignment: u64,
    phys_hint: Option<u64>,
    there: &[(u64, u64, usize)],
    candidates: &mut Vec<(u64, u64)>,
    shares: impl Fn(usize) -> bool,
    allow: impl Fn(usize) -> u64,
) -> u64 {
    let align = alignment.max(1);
    let fits = |at: u64| {
        there.iter().all(|&(from, to, j)| {
            to <= at || from >= at + size || (shares(j) && to.min(at + size) - from.max(at) <= allow(j))
        })
    };
    if let Some(hint) = phys_hint {
        let up = hint.next_multiple_of(align);
        if fits(up) {
            return up;
        }
        let down = (hint / align) * align;
        if down != up && fits(down) {
            return down;
        }
    }
    // Each placed [from, to) excludes one interval of starts: the overlap
    // passes `a` exactly when both lengths pass `a`, start + size > from + a
    // and start < to - a. One sweep over those intervals, sorted, finds
    // the first aligned start in none of them.
    candidates.clear();
    for &(from, to, j) in there {
        let a = if shares(j) { allow(j) } else { 0 };
        if a < size && a < to - from {
            candidates.push(((from + a + 1).saturating_sub(size), to - a));
        }
    }
    candidates.sort_unstable();
    let mut at = 0;
    for &(start, end) in candidates.iter() {
        if at < start {
            break;
        }
        if at < end {
            at = end.next_multiple_of(align);
        }
    }
    debug_assert!(fits(at));
    at
}

#[cfg(test)]
mod packing_tests {
    use super::*;

    #[test]
    fn partial_overlap_beats_greedy_but_never_overlaps_protected_formats() {
        let p = PAGE as u64;
        let ones = [0, 1, 2].map(|address| Packed { size: 4 * p, alignment: p, heap: 0, address });
        let shares = vec![vec![false, true, false], vec![true, false, false], vec![false; 3]];
        let fallback = (vec![0, 4 * p, 8 * p], vec![vec![(0, 4 * p, 0), (4 * p, 8 * p, 1), (8 * p, 12 * p, 2)]]);
        let (offsets, heaps) = multi_order_pack(
            &ones, 1, &[0, 1, 2], &[0, 2 * p, 0], &[false; 3], &shares, |_, _| 2 * p, false, fallback,
        );
        assert_eq!(offsets, [0, 2 * p, 6 * p]);
        assert!(layout_respects(&ones, &offsets, &heaps, &shares, |_, _| 2 * p));
        assert!(!layout_respects(&ones, &offsets, &heaps, &shares, |_, _| p));
    }

    #[test]
    fn interval_packer_returns_first_legal_aligned_start() {
        let mut seed = 917u32;
        let mut next = |n| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            u64::from(seed) % n
        };
        for _ in 0..4096 {
            let mut entries = Vec::new();
            let mut limits = Vec::new();
            for i in 0..12 {
                let start = next(160);
                entries.push((start, start + 1 + next(37), i));
                limits.push(next(24));
            }
            let size = 1 + next(60);
            let alignment = 1 << next(5);
            let shares = |j: usize| j % 3 != 0;
            let at = pack_offset(size, alignment, None, &entries, &mut Vec::new(), shares, |j| limits[j]);
            let expected = (0u64..=256).step_by(alignment as usize).find(|&x| {
                entries.iter().all(|&(lo, hi, j)| {
                    let used = hi.min(x + size).saturating_sub(lo.max(x));
                    used == 0 || (shares(j) && used <= limits[j])
                })
            });
            assert_eq!(Some(at), expected);
        }
    }

    #[test]
    fn pack_offset_packs_partially_overlapping_members_tightly() {
        const MB: u64 = 1 << 20;
        const ALIGN: u64 = 64 << 10;
        // A = 32 MiB at 0; B = 24 MiB may overlap A by 20 MiB: at 12 MiB.
        let mut there = vec![(0, 32 * MB, 0)];
        let mut candidates = Vec::new();
        let at_b = pack_offset(24 * MB, ALIGN, None, &there, &mut candidates, |_| true, |_| 20 * MB);
        assert_eq!(at_b, 12 * MB);
        there.push((at_b, at_b + 24 * MB, 1));
        // C = 24 MiB, 16 MiB with A and 20 MiB with B: at 16 MiB.
        let cap = |j: usize| if j == 0 { 16 * MB } else { 20 * MB };
        let at_c = pack_offset(24 * MB, ALIGN, None, &there, &mut candidates, |_| true, cap);
        assert_eq!(at_c, 16 * MB);
        for &(from, to, j) in &there {
            let overlap = to.min(at_c + 24 * MB).saturating_sub(from.max(at_c));
            assert!(overlap <= cap(j), "overlap {overlap} exceeded cap for member {j}");
        }
        // Physical hints keep staggered console offsets [0..64], [32..96], [64..128].
        let mut phys = Vec::new();
        let at0 = pack_offset(64 * MB, ALIGN, Some(0), &phys, &mut candidates, |_| true, |_| 0);
        assert_eq!(at0, 0);
        phys.push((at0, at0 + 64 * MB, 0));
        let at1 = pack_offset(64 * MB, ALIGN, Some(32 * MB), &phys, &mut candidates, |_| true, |_| 32 * MB);
        assert_eq!(at1, 32 * MB);
        phys.push((at1, at1 + 64 * MB, 1));
        let at2 = pack_offset(64 * MB, ALIGN, Some(64 * MB), &phys, &mut candidates, |j| j == 1, |j| {
            if j == 1 { 32 * MB } else { 0 }
        });
        assert_eq!(at2, 64 * MB);
    }

    #[test]
    fn every_packing_order_respects_nonsharing_and_alignment() {
        for order in [[0, 1, 2], [2, 0, 1], [1, 2, 0]] {
            let mut placed = Vec::new();
            for i in order {
                let alignment = [4, 16, 8][i];
                let size = [20, 48, 32][i];
                let at = pack_offset(size, alignment, None, &placed, &mut Vec::new(), |j| i + j == 2, |_| 4);
                assert_eq!(at % alignment, 0);
                for &(start, end, j) in &placed {
                    let overlap = end.min(at + size).saturating_sub(start.max(at));
                    assert!(overlap <= if i + j == 2 { 4 } else { 0 });
                }
                placed.push((at, at + size, i));
            }
        }
    }

    /// Random pools: the multi-order layout never breaks a pair's limit,
    /// never puts two members that share nothing over one byte, and never
    /// comes to more heap bytes than the size-ordered greedy layout.
    #[test]
    fn multi_order_layouts_are_legal_and_never_larger() {
        let p = PAGE as u64;
        let mut seed = 0x5eed_u32;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            u64::from(seed >> 8) % n
        };
        for round in 0..300 {
            // Exercise all ten orders for a pool above the small-pool cutoff.
            let n = if round == 0 { 257 } else { 2 + next(40) as usize };
            let heaps_n = if round % 3 == 0 { 3 } else { 1 };
            let ones: Vec<Packed> = (0..n)
                .map(|address| Packed {
                    size: (1 + next(32)) * p,
                    alignment: if next(4) == 0 { 4 * p } else { p },
                    heap: next(heaps_n as u64) as usize,
                    address,
                })
                .collect();
            let mut shares = vec![vec![false; n]; n];
            let mut limit = vec![vec![0u64; n]; n];
            for i in 0..n {
                for j in i + 1..n {
                    if next(3) != 0 {
                        shares[i][j] = true;
                        shares[j][i] = true;
                        let l = next(ones[i].size.min(ones[j].size) + 1);
                        limit[i][j] = l;
                        limit[j][i] = l;
                    }
                }
            }
            let allow = |i: usize, j: usize| limit[i][j];
            let mut order: Vec<usize> = (0..n).collect();
            order.sort_by_key(|&i| (std::cmp::Reverse(ones[i].size), ones[i].address));
            // Also compare against an interval-packed size order.
            let mut placed: Heaps = vec![Vec::new(); heaps_n];
            let mut offsets = vec![0u64; n];
            for &i in &order {
                let one = &ones[i];
                let there = &mut placed[one.heap];
                let at = pack_offset(one.size, one.alignment, None, there, &mut Vec::new(), |j| shares[i][j], |j| allow(i, j));
                offsets[i] = at;
                there.push((at, at + one.size, i));
            }
            assert!(layout_respects(&ones, &offsets, &placed, &shares, allow));
            let before = heaps_bytes(&ones, &placed);
            let hints: Vec<u64> = (0..n).map(|_| next(64) * p).collect();
            let expanded: Vec<bool> = (0..n).map(|_| next(2) == 0).collect();
            let (o, best) =
                multi_order_pack(&ones, heaps_n, &order, &hints, &expanded, &shares, allow, round % 2 == 0, (offsets, placed));
            assert!(layout_respects(&ones, &o, &best, &shares, allow));
            assert_eq!(best.iter().map(Vec::len).sum::<usize>(), n);
            let after = heaps_bytes(&ones, &best);
            assert!(after <= before);
        }
    }
}
