//! Rev 8, 2026-12-15. Adapted from vodka #3164 (2451093cb3) and its
//! v0.7.5 submission guard (skuza-oss/vodka, GPL-3.0-or-later). Start a
//! long independent recording sooner while shorter ones can run alongside.
//! CMAC already tracks outstanding chunks, so this needs no per-draw
//! instrumentation, historical predictions or transfer of a running job.

use super::{Arc, Recording, VecDeque, demand};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};

static ENABLED: AtomicBool = AtomicBool::new(false);
pub(super) static SUBMITTING: AtomicUsize = AtomicUsize::new(0);

// 2026-12-15: keep explicit worker layouts, low-thread-count machines and
// the older timing/prediction experiments independent of this trial.
fn eligible(logical: usize, workers: usize, largest: bool, pinned: bool, other: bool) -> bool {
    logical > 12 && workers > 6 && largest && !pinned && !other
}

pub(super) fn start(workers: usize) -> bool {
    // Rev 9, 2026-12-16: the demand trial never starts speculative jobs.
    let active = !demand::enabled() && crate::rev8::overlap() && eligible(
        std::thread::available_parallelism().map_or(0, |n| n.get()),
        workers,
        super::largest_first(),
        std::env::var_os("CMAC_THIN_THREADS").is_some() || std::env::var_os("CMAC_THIN_CORES").is_some(),
        super::AUTO.get().copied().unwrap_or(false)
            || crate::rev4::adaptive() || crate::rev5::order()
            || crate::rev5::predict() || crate::rev5::priority(),
    );
    ENABLED.store(active, Release);
    active
}

// 2026-12-15: count callers rather than clearing another thread's demand
// on return. No queue or recording lock is held for the duration.
pub(super) struct Submission;

pub(super) fn enter() -> Option<Submission> {
    ENABLED.load(Acquire).then(begin)
}

// Rev 9, 2026-12-16: demand uses the same counter, but only enters it
// once a caller has an unfinished recording to close.
pub(super) fn begin() -> Submission {
    SUBMITTING.fetch_add(1, AcqRel);
    Submission
}

impl Drop for Submission {
    fn drop(&mut self) {
        SUBMITTING.fetch_sub(1, Release);
    }
}

pub(super) fn submitting() -> bool {
    SUBMITTING.load(Acquire) != 0
}

pub(super) struct Ready {
    pub(super) queue: VecDeque<Arc<Recording>>,
    /// Translators that watch for an entry instead of sleeping
    /// ([`super::spin`], 2026-12-22). Each takes this lock and looks at the
    /// queue once more before it sleeps.
    pub(super) spinning: usize,
    // 2026-12-16: caller and worker selection counters share this lock.
    pub(super) demand: demand::Stats,
    serve_front: bool,
    large_picks: u64,
    urgent_picks: u64,
}

impl Ready {
    pub(super) const fn new() -> Self {
        Self { queue: VecDeque::new(), spinning: 0, demand: demand::Stats::new(), serve_front: false, large_picks: 0, urgent_picks: 0 }
    }

    // 2026-12-15: look only at independent entries, never behind a waiter.
    // All workers together owe the oldest recording the next ordinary turn.
    // A caller can still claim its own list directly under the queue lock.
    pub(super) fn pick(&mut self, submitting: impl Fn() -> bool) -> Option<Arc<Recording>> {
        if submitting() {
            // 2026-12-15: between close and the caller's promotion of
            // the batch, take the oldest visible demand, never a speculative
            // pick. Once promoted the first required item is at the head.
            if let Some(i) = self.queue.iter().take(8).position(|r| {
                r.required.load(Acquire) || r.waiters.load(Acquire) != 0
            }) && i != 0 {
                self.urgent_picks += 1;
                return self.queue.remove(i);
            }
            return self.queue.pop_front();
        }
        if std::mem::take(&mut self.serve_front) || self.queue.len() < 2 {
            return self.queue.pop_front();
        }
        let mut best = 0;
        let mut minimum = 4;
        for (i, r) in self.queue.iter().take(8).enumerate() {
            if r.required.load(Acquire) || r.waiters.load(Acquire) != 0 {
                return self.queue.pop_front();
            }
            let left = r.handed.load(Acquire).saturating_sub(r.translated.load(Acquire));
            if i == 0 {
                minimum = minimum.max(left.saturating_mul(2));
            } else if left >= minimum && !r.abandoned.load(Acquire) && !r.done() {
                best = i;
                minimum = left.saturating_add(1);
            }
        }
        // A submission may have begun while we read the eight counters.
        if best == 0 || submitting() {
            return self.queue.pop_front();
        }
        self.serve_front = true;
        self.large_picks += 1;
        self.queue.remove(best)
    }
}

// 2026-12-15: distinguish configured scheduling from real queue opportunities.
// Snapshot cumulative counts without blocking a translator or logging under READY.
pub(super) fn report() {
    if !ENABLED.load(Relaxed) && !demand::enabled() {
        return;
    }
    let frame = crate::frame::current();
    if frame == 0 || !frame.is_multiple_of(300) {
        return;
    }
    let Ok(ready) = super::READY.try_lock() else { return };
    let (large_picks, urgent_picks) = (ready.large_picks, ready.urgent_picks);
    let stats = ready.demand;
    drop(ready);
    // 2026-12-22: groups sent before the rest was translated, their lists, and
    // how long before (a group's lead, not time saved in a frame).
    let [early_groups, early_lists, early_lead_us] = super::send::early_counts();
    // How often one translator went a step higher for a submission's end.
    let tail_boosts = super::boost::tail().map(super::boost::TailBoost::grants);
    // Spins that saw what they waited for and that did not; first and second
    // places withheld from translating ahead (nothing with either switch off).
    let spins = super::spin::counts().map(|n| format!("{n:?}"));
    let shed = super::reserve::adaptive_shed().map(|s| format!("{:?}", s.steps()));
    // Rev 9, 2026-12-16: count real exchanges separately from requested
    // notifications. Neither is an estimate of GPU or CPU time saved.
    if demand::enabled() {
        tracing::info!(
            frame, required = stats.picks, handoffs = stats.handoffs, wake_requests = stats.wakes,
            // 2026-12-16: caller elapsed time, including steals and sleep.
            thin_us = demand::SUBMISSION_US.load(Relaxed),
            early_groups, early_lists, early_lead_us, tail_boosts, early_picks = stats.early_picks, spins, shed,
            "rev9 translator selections since launch"
        );
        return;
    }
    tracing::info!(
        frame, large_picks, urgent_picks, early_groups, early_lists, early_lead_us,
        "rev8 translator selections since launch"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(kind: u32, handed: u64) -> Arc<Recording> {
        let r = Arc::new(Recording::new(kind));
        r.handed.store(handed, Release);
        r
    }

    // 2026-12-15: the 6C/12T profile, manual controls and competing
    // ordering trials retain their original queue policy.
    #[test]
    fn early_large_respects_profiles_and_manual_choices() {
        assert!(eligible(16, 8, true, false, false));
        assert!(!eligible(12, 8, true, false, false));
        assert!(!eligible(16, 6, true, false, false));
        assert!(!eligible(16, 8, false, false, false));
        assert!(!eligible(16, 8, true, true, false));
        assert!(!eligible(16, 8, true, false, true));
    }

    // 2026-12-15: vodka #3164 queue sequence, using CMAC's chunk counters.
    #[test]
    fn early_large_is_bounded_stable_and_owes_a_shared_fifo_turn() {
        let mut ready = Ready::new();
        for (i, n) in [1, 2, 9, 5, 5, 3, 1, 1, 30].into_iter().enumerate() {
            ready.queue.push_back(job(i as u32, n));
        }
        ready.queue[2].translated.store(8, Release);
        for i in [3, 0, 8, 1, 4, 2, 5, 6, 7] {
            assert_eq!(ready.pick(|| false).unwrap().kind, i);
        }
        assert!(ready.queue.is_empty());
        assert_eq!(ready.large_picks, 3);
    }

    // 2026-12-15: block on demands even after finding a candidate, and
    // recheck a submitter that arrives while the scan is in progress.
    #[test]
    fn early_large_preserves_submission_and_waiters() {
        for (front, large, waiter, required, gone) in [
            (1, 3, 0, false, false),
            (3, 5, 0, false, false),
            (1, 8, 1, false, false),
            (1, 8, 0, true, false),
            (1, 8, 0, false, true),
        ] {
            let mut ready = Ready::new();
            ready.queue.extend([job(0, front), job(1, large), job(2, 1)]);
            ready.queue[2].waiters.store(waiter, Release);
            ready.queue[2].required.store(required, Release);
            ready.queue[1].abandoned.store(gone, Release);
            assert_eq!(ready.pick(|| false).unwrap().kind, 0);
        }
        for active in [true, false] {
            let mut ready = Ready::new();
            ready.queue.extend([job(0, 1), job(1, 20)]);
            let began = std::cell::Cell::new(active);
            assert_eq!(ready.pick(|| began.replace(true)).unwrap().kind, 0);
            assert!(!ready.serve_front);
        }
        let mut ready = Ready::new();
        ready.queue.extend([job(0, 1), job(1, 20), job(2, 1), job(3, 10)]);
        ready.queue[2].required.store(true, Release);
        ready.queue[3].required.store(true, Release);
        assert_eq!(ready.pick(|| true).unwrap().kind, 2);
        assert_eq!(ready.pick(|| true).unwrap().kind, 3);
        assert_eq!(ready.urgent_picks, 2);
        assert_eq!(ready.large_picks, 0);
    }
}
