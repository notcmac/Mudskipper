//! Rev 5 streamed mip bursts, 2026-12-15. Reclaim a finished interval even
//! when a later, unrelated upload still holds the same scratch resource.
//! The scratch pool lock serializes all access to this sorted list.
use super::{Arc, SCRATCH_BYTES};
use std::sync::atomic::{AtomicBool, Ordering};

/// Every eligible output holds at least 64 KiB of texels. Keep metadata
/// bounded even for synthetic or malformed footprints smaller than that.
const SLOTS: usize = (SCRATCH_BYTES / (64 * 1024)) as usize;

/// 2026-12-15: remember whether another live span followed this allocation.
pub(super) struct Span {
    start: u64,
    end: u64,
    pub(super) hole: bool,
    // Rev 6, 2026-12-15: every GPU output lease permits at most one
    // matching input write, even if a preparation is subsequently cloned.
    input_claimed: AtomicBool,
}

impl Span {
    /// Rev 7, 2026-12-15: expose the live interval for dispatch validation
    /// without giving the recorder any way to release or reassign a lease.
    pub(super) fn interval(&self) -> (u64, u64) {
        (self.start, self.end)
    }

    /// 2026-12-15: reject larger padded sources, and never write again
    /// once the first worker has acquired this input interval.
    pub(super) fn claim_input(&self, bytes: u64) -> Option<u64> {
        if bytes == 0 || bytes > self.end - self.start || self.end > SCRATCH_BYTES {
            return None;
        }
        (!self.input_claimed.swap(true, Ordering::Relaxed)).then_some(self.start)
    }
}

/// One reference belongs to this index. Prepared uploads and the host's
/// retirement batch each hold another until their last consumer finishes.
pub(super) type Lease = Arc<Span>;

/// Each live range is aligned, wholly inside one buffer and non-overlapping.
pub(super) struct Live(Vec<Lease>);

impl Live {
    /// Do not allocate any range metadata for the normal whole-arena policy.
    pub(super) const fn new() -> Self {
        Self(Vec::new())
    }

    /// Smallest complete hole, including the tail. Only exclusive ownership
    /// permits removal. A frame change never proves a submission finished.
    pub(super) fn best(&mut self, len: u64) -> Option<(u64, u64)> {
        // 2026-12-15: avoid the exclusive ownership probe on visibly live
        // leases. A racing final drop can cost one attempt, never a reuse.
        self.0
            .retain_mut(|hold| Arc::strong_count(hold) > 1 || Arc::get_mut(hold).is_none());
        if self.0.len() >= SLOTS {
            return None;
        }
        self.gaps()
            .filter(|&(_, size)| size >= len)
            .min_by_key(|&(_, size)| size)
    }

    /// The caller still holds the pool lock from best() through insertion.
    pub(super) fn claim(&mut self, at: u64, len: u64) -> Lease {
        let i = self.0.partition_point(|hold| hold.start < at);
        debug_assert!(self.0.len() < SLOTS && at + len <= SCRATCH_BYTES);
        debug_assert!(i == 0 || self.0[i - 1].end <= at);
        debug_assert!(self.0.get(i).is_none_or(|next| at + len <= next.start));
        let hold = Arc::new(Span {
            start: at,
            end: at + len,
            hole: i < self.0.len(),
            input_claimed: AtomicBool::new(false),
        });
        self.0.insert(i, hold.clone());
        hold
    }

    /// Adjoining retired spans merge implicitly as the next live start moves.
    fn gaps(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        let mut at = 0;
        self.0.iter().map(Some).chain([None]).map(move |next| {
            let end = next.map_or(SCRATCH_BYTES, |hold| hold.start);
            let gap = (at, end - at);
            at = next.map_or(SCRATCH_BYTES, |hold| hold.end);
            gap
        })
    }

    /// Separate tail, total free and largest contiguous area for diagnostics.
    pub(super) fn space(&self) -> (u64, u64, u64) {
        self.gaps()
            .fold((0, 0, 0), |(_, total, largest), (_, size)| {
                (size, total + size, largest.max(size))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rev 6, 2026-12-15: an input survives both graphics consumers.
    /// A recycled output offset receives a fresh one-use input lease.
    #[test]
    fn paired_source_is_bounded_and_written_only_once_until_retirement() {
        let mut live = Live::new();
        let first = live.claim(0, 512);
        let second = live.claim(512, SCRATCH_BYTES - 512);
        let queued = first.clone();
        assert_eq!(first.claim_input(0), None);
        assert_eq!(first.claim_input(513), None);
        assert_eq!(first.claim_input(512), Some(0));
        assert_eq!(queued.claim_input(1), None);
        assert_eq!(second.claim_input(SCRATCH_BYTES - 512), Some(512));
        drop(first);
        assert_eq!(live.best(512), None);
        drop(queued);
        assert_eq!(live.best(512), Some((0, 512)));
        assert_eq!(live.claim(0, 512).claim_input(512), Some(0));
    }
}
