//! Rev 9, 2026-12-16. Adapted from vodka v0.7.5 (skuza-oss/vodka,
//! GPL-3.0-or-later), list/thin.rs take_required, handoff, remaining_work
//! and the submission drain. The previous trial started long future work
//! before smaller lists. Here only an actual submission can change FIFO.
//! No thread handle, priority change from another thread or spin wait.

use super::{Arc, Recording, early};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};

static ENABLED: AtomicBool = AtomicBool::new(false);
// 2026-12-16: reuse the existing total for caller work plus waiting.
// Concurrent submissions overlap, so this is not GPU or frame time.
pub(super) static SUBMISSION_US: AtomicU64 = AtomicU64::new(0);

// 2026-12-16: keep the existing manual thread count, affinity and priority
// choices. Do not mix the policy with predictive or adaptive reordering.
pub(super) fn start() -> bool {
    let active = crate::rev9::demand()
        && !super::AUTO.get().copied().unwrap_or(false)
        && !crate::rev4::adaptive() && !crate::rev5::order()
        && !crate::rev5::predict() && !crate::rev5::priority();
    ENABLED.store(active, Release);
    active
}

pub(super) fn enabled() -> bool {
    ENABLED.load(Acquire)
}

// Rev 9, 2026-12-16: an advisory work counter updated by the only writer
// holding the recording lock. The old chunk counts still publish progress.
pub(super) fn work(recording: &Recording) -> u64 {
    let words = recording.pending_words.load(Relaxed);
    if words != 0 {
        return words;
    }
    recording.handed.load(Acquire).saturating_sub(recording.translated.load(Acquire))
}

// All counters are owned by READY. Keep a FIFO turn among required
// recordings under sustained concurrent demand, even in size order.
#[derive(Clone, Copy)]
pub(super) struct Stats {
    pub(super) picks: u64,
    pub(super) handoffs: u64,
    pub(super) wakes: u64,
    by_size: u8,
}

impl Stats {
    pub(super) const fn new() -> Self {
        Self { picks: 0, handoffs: 0, wakes: 0, by_size: 0 }
    }
}

/// 2026-12-16: the worker reads atomics only while holding READY. The
/// oldest equal-size entry wins. Never acquire a recording lock here.
fn required(ready: &mut early::Ready, by_size: bool) -> Option<Arc<Recording>> {
    let size = by_size && ready.demand.by_size < 8;
    let mut best = None;
    for (i, r) in ready.queue.iter().enumerate() {
        if !r.required.load(Acquire) || r.abandoned.load(Acquire) || r.done() {
            continue;
        }
        let weight = work(r);
        if !size || r.waiters.load(Acquire) != 0 {
            // FIFO turn or a sleeping caller already blocked on this item.
            best = Some((i, weight));
            break;
        }
        if best.is_none_or(|(_, previous)| weight > previous) {
            best = Some((i, weight));
        }
    }
    let (index, _) = best?;
    let picked = ready.queue.remove(index)?;
    ready.demand.by_size = if size { ready.demand.by_size + 1 } else { 0 };
    ready.demand.picks += 1;
    Some(picked)
}

pub(super) fn pick(ready: &mut early::Ready, submitting: bool, by_size: bool) -> Option<Arc<Recording>> {
    if submitting && let Some(r) = required(ready, by_size) {
        return Some(r);
    }
    ready.demand.by_size = 0;
    ready.queue.pop_front()
}

/// At a committed chunk boundary, exchange a worker's unfinished background
/// list for an already queued required one. Keep the existing back list and
/// all pinned references in the recording. A turn always completes a chunk.
pub(super) fn handoff(
    ready: &mut early::Ready,
    current: &Arc<Recording>,
    by_size: bool,
) -> Option<Arc<Recording>> {
    if current.required.load(Acquire) || current.waiters.load(Acquire) != 0
        || current.abandoned.load(Acquire) || current.done()
    {
        return None;
    }
    let next = required(ready, by_size)?;
    // Removing one item first guarantees a slot without growing the queue.
    ready.queue.push_back(current.clone());
    ready.demand.handoffs += 1;
    Some(next)
}

// 2026-12-16: ordinary external reads may need to resume between chunks.
// A caller that is only waiting for CLOSE cannot consume partial work.
pub(super) fn needs_wake(closed: bool, progress: usize, waiters: u32) -> bool {
    progress != 0 || (closed && waiters != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(kind: u32, required: bool, words: u64) -> Arc<Recording> {
        let r = Arc::new(Recording::new(kind));
        r.required.store(required, Release);
        r.pending_words.store(words, Relaxed);
        r
    }

    // 2026-12-16: adapt vodka's required order tests. A larger future
    // recording never jumps ahead of an active submission.
    #[test]
    fn selection_is_fifo_without_demand_and_stable_among_ties() {
        for (submitting, largest, expected) in [
            (false, true, [0, 1, 2, 3]),
            (true, false, [1, 2, 3, 0]),
            (true, true, [2, 3, 1, 0]),
        ] {
            let mut ready = early::Ready::new();
            ready.queue.extend([job(0, false, 5000), job(1, true, 12), job(2, true, 300), job(3, true, 300)]);
            for kind in expected {
                assert_eq!(pick(&mut ready, submitting, largest).unwrap().kind, kind);
            }
        }
    }

    #[test]
    fn handoff_requires_real_demand_and_preserves_every_queued_owner() {
        let mut ready = early::Ready::new();
        let active = job(0, false, 120);
        ready.queue.push_back(job(1, false, 10));
        assert!(handoff(&mut ready, &active, true).is_none());
        ready.queue.push_back(job(2, true, 100));
        active.required.store(true, Release);
        assert!(handoff(&mut ready, &active, true).is_none());
        active.required.store(false, Release);
        active.waiters.store(1, Release);
        assert!(handoff(&mut ready, &active, true).is_none());
        active.waiters.store(0, Release);
        active.abandoned.store(true, Release);
        assert!(handoff(&mut ready, &active, true).is_none());
        active.abandoned.store(false, Release);
        assert_eq!(handoff(&mut ready, &active, true).unwrap().kind, 2);
        assert_eq!(ready.queue.len(), 2);
        assert_eq!(ready.queue[0].kind, 1);
        assert!(Arc::ptr_eq(&ready.queue[1], &active));
        assert_eq!(ready.demand.handoffs, 1);
    }

    // 2026-12-16: bound bypasses for small required lists. An external
    // waiter must retain intermediate wakes while a submitter needs CLOSE.
    #[test]
    fn small_demands_progress_and_completion_waiters_sleep_until_close() {
        let mut ready = early::Ready::new();
        ready.queue.push_back(job(0, true, 1));
        for i in 1..=9 {
            ready.queue.push_back(job(i, true, 200));
        }
        for i in 1..=8 {
            assert_eq!(pick(&mut ready, true, true).unwrap().kind, i);
        }
        assert_eq!(pick(&mut ready, true, true).unwrap().kind, 0);
        assert!(!needs_wake(false, 0, 1));
        assert!(needs_wake(true, 0, 1));
        assert!(needs_wake(false, 1, 2));
        assert!(!needs_wake(true, 0, 0));
    }

    // 2026-12-16: a timeout must not leave the recording pinned to a
    // worker or cause a later completion-only waiter to wake every chunk.
    #[test]
    fn wait_registration_is_balanced_and_empty_estimates_use_remaining_chunks() {
        let r = job(0, true, 0);
        for whole in [false, true] {
            r.wait_for_change(super::super::held(&r.inner), whole, 0);
            assert_eq!(r.waiters.load(Acquire), 0);
            assert_eq!(super::super::held(&r.inner).progress_waiters, 0);
        }
        r.handed.store(9, Release);
        r.translated.store(2, Release);
        assert_eq!(work(&r), 7);
        r.pending_words.store(1024, Relaxed);
        assert_eq!(work(&r), 1024);
    }

    // 2026-12-16: stale completions and abandoned jobs do not attract
    // workers. A waiting caller can take precedence over a longer job.
    #[test]
    fn blocked_caller_gets_the_next_available_turn() {
        let mut ready = early::Ready::new();
        let complete = job(0, true, 500);
        complete.done.store(true, Release);
        let abandoned = job(1, true, 600);
        abandoned.abandoned.store(true, Release);
        let blocked = job(3, true, 2);
        blocked.waiters.store(1, Release);
        ready.queue.extend([complete, abandoned, job(2, true, 300), blocked]);
        assert_eq!(pick(&mut ready, true, true).unwrap().kind, 3);
        assert_eq!(pick(&mut ready, true, true).unwrap().kind, 2);
        assert_eq!(ready.queue.len(), 2);
    }
}
