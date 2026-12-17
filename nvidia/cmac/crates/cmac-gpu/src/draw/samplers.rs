//! 2026-12-15: adapt vodka PR #2932 (c3d550d, GPL-3.0-or-later) to CMAC.
//! Resolve repeated sampler slots once per table walk. CMAC's general
//! mirror also handles views reached by offsets, so keep its exact fallback.
//! No binding, descriptor value or host reference survives this walk.

use super::{HostList, Root, State, This, UsedResource};

/// The grouped path has already ruled out a view at the base. It can still
/// name a valid entry when the base itself lies outside both bound heaps.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Via {
    Direct,
    Grouped,
}

/// 2026-12-15: the direct list may interleave slots. Group only adjacent
/// uses so a write between different bindings is observed in the same order.
#[inline]
pub(super) fn walk_direct(
    roots: &[Root],
    used: &[UsedResource],
    mut visit: impl FnMut(u64, &[UsedResource]),
) {
    for group in used.chunk_by(|a, b| a.slot == b.slot) {
        if let Some(&Root::Table(table)) = roots.get(usize::from(group[0].slot)) {
            visit(table, group);
        }
    }
}

/// 2026-12-15: the view heap is checked first in CMAC. If its start is above
/// the sampler base, an increasing offset could enter it. If below, the base
/// is already past its end. Never use a shortcut across this boundary.
struct Table {
    base: u64,
    first: u32,
    next_view: u64,
}

/// Preserve the two independent checks: host limit at the base heap, then
/// the owner of the actual entry, which can differ even within one group.
#[derive(Debug, PartialEq, Eq)]
enum Entry {
    Live(u32, u64),
    PastHost,
    Resolve,
}

impl Table {
    /// 2026-12-15: local to confirmed sampler bases only.
    #[inline]
    fn new(base: u64, first: u32, view_start: Option<u64>) -> Self {
        Self {
            base,
            first,
            next_view: view_start.filter(|&start| start > base).unwrap_or(u64::MAX),
        }
    }

    /// The original base lookup already checked offset zero. For any other
    /// offset ask the heap once, retaining its exact alignment and end rules.
    #[inline]
    fn entry(&self, dwords: u32, host_count: u32, index: impl FnOnce(u64) -> Option<u32>) -> Entry {
        let handle = self.base.wrapping_add(u64::from(dwords) * 4);
        if handle < self.base || handle >= self.next_view {
            return Entry::Resolve;
        }
        let slot = if dwords == 0 {
            self.first
        } else if let Some(slot) = index(handle) {
            slot
        } else {
            return Entry::Resolve;
        };
        if slot >= host_count {
            Entry::PastHost
        } else {
            Entry::Live(slot, handle)
        }
    }
}

impl State {
    /// 2026-12-15: cache only an immutable heap binding, never a descriptor.
    /// The ordinary path retains diagnostics, host limits and resource pins.
    pub(super) fn sampler_group(
        &self,
        list: &HostList,
        compute: bool,
        table: u64,
        used: &[UsedResource],
        via: Via,
    ) {
        if used.is_empty() {
            return;
        }
        let ordinary = |u: &UsedResource| {
            if !self.past_host(u, compute) {
                self.table_entry(list, u, compute);
            }
        };
        let Some((heap, first)) = self.heap_index(table).filter(|(h, _)| h.samplers()) else {
            if via == Via::Grouped {
                used.iter().for_each(ordinary);
            }
            return;
        };
        let Some(host) = heap.host() else {
            used.iter().for_each(ordinary);
            return;
        };
        let view = self.heaps[0];
        let walk = Table::new(
            table,
            first,
            (view != 0).then(|| crate::descriptor::heap(view as This).start),
        );
        for u in used {
            match walk.entry(u.table_offset_dwords, host.count(), |h| heap.index(h)) {
                Entry::Live(index, handle) => Self::mirror_entry(list, u, host, index, handle),
                Entry::PastHost => (),
                Entry::Resolve => ordinary(u),
            }
        }
    }
}

// 2026-12-15: deterministic overlap, truncation and interleaving cases with
// a host that can have fewer slots than the title's sampler heap.
#[cfg(test)]
mod tests {
    use super::*;
    use cmac_shader::{ResourceType, RootType};

    #[test]
    fn sampler_lookup_reuses_zero_but_reads_each_live_record_and_limit() {
        let walk = Table::new(2048, 0, None);
        let mut reads = Vec::new();
        for (limit, record) in [(1, 21), (0, 25), (1, 37)] {
            if let Entry::Live(index, handle) =
                walk.entry(0, limit, |_| panic!("looked up the base twice"))
            {
                reads.push((index, handle, record));
            }
        }
        assert_eq!(reads, [(0, 2048, 21), (0, 2048, 37)]);
        assert_eq!(walk.entry(4, 1, |_| Some(1)), Entry::PastHost);
        assert_eq!(walk.entry(4, 2, |_| Some(1)), Entry::Live(1, 2064));
        let near_end = Table::new(u64::MAX - 2, 0, None);
        assert_eq!(near_end.entry(1, 1, |_| panic!()), Entry::Resolve);
    }

    #[test]
    fn sampler_lookup_checks_view_precedence_crossing_and_unaligned_offsets() {
        let index = |h: u64| {
            h.checked_sub(2048)
                .map(|d| d / 16)
                .filter(|&i| i < 32)
                .map(|i| i as u32)
        };
        for view_start in [None, Some(0), Some(2144), Some(2559), Some(2560)] {
            for base in [2048, 2059, 2100, 2137] {
                let walk = Table::new(base, index(base).unwrap(), view_start);
                for count in [0, 1, 4, 31, 32] {
                    for dwords in 0..=160 {
                        let handle = base + u64::from(dwords) * 4;
                        let expected = if view_start.is_some_and(|s| s > base && handle >= s) {
                            Entry::Resolve
                        } else {
                            match index(handle) {
                                None => Entry::Resolve,
                                Some(i) if i >= count => Entry::PastHost,
                                Some(i) => Entry::Live(i, handle),
                            }
                        };
                        assert_eq!(walk.entry(dwords, count, index), expected);
                    }
                }
            }
        }
    }

    #[test]
    fn sampler_lookup_direct_walk_preserves_order_and_rebinding() {
        let used = [1, 1, 2, 0, 3, 1, 0].map(|slot| UsedResource {
            slot,
            root: RootType::Table,
            kind: ResourceType::Sampler,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 0,
        });
        for address in [2048, 8192] {
            let roots = [Root::Table(1024), Root::Table(address), Root::None];
            let mut visits = Vec::new();
            walk_direct(&roots, &used, |base, entries| {
                visits.push((base, entries.len()))
            });
            assert_eq!(visits, [(address, 2), (1024, 1), (address, 1), (1024, 1)]);
        }
    }
}
