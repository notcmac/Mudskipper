//! Optional CPU and streaming measurements for the first NVIDIA trial,
//! 2026-12-15. Keep the per-pipeline trace independent of short frame captures.
//! All counters are wall time, overlap across workers and never drive policy.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

pub(crate) fn enabled(key: &str) -> bool {
    std::env::var(key).is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true"))
}

pub(crate) fn trace() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| enabled("CMAC_TRACE_PIPELINES"))
}

pub(crate) fn timing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| enabled("CMAC_TRACE_WORK"))
}

/// Distinguish the caller's own translation from waiting behind a worker.
#[derive(Clone, Copy)]
pub(crate) enum Metric {
    QueueUs,
    WorkerUs,
    DescriptorUs,
    StealUs,
    SleepUs,
    LockUs,
    Boosts,
    Dispatch,
    Oversize,
    Busy,
    AllocationFailed,
    Allocating,
    Reused,
    UploadBytes,
    // 2026-12-15: time between completion and resource recycling.
    CleanupUs,
}
use Metric::*;

const N: usize = CleanupUs as usize + 1;
static VALUES: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static FRAMES: AtomicU64 = AtomicU64::new(0);

#[inline]
pub(crate) fn add(metric: Metric, amount: u64) {
    if timing() {
        VALUES[metric as usize].fetch_add(amount, Relaxed);
    }
}

pub(crate) fn start() -> Option<Instant> {
    timing().then(Instant::now)
}

pub(crate) fn elapsed(metric: Metric, since: Option<Instant>) {
    if let Some(t) = since {
        // 2026-12-15: distinguish descriptor contention inside a slow translation.
        let us = t.elapsed().as_micros() as u64;
        if matches!(metric, DescriptorUs) && crate::rev5::trace() {
            crate::list::descriptor_wait(us);
        }
        add(metric, us);
    }
}

/// Monotonic, nonzero enqueue timestamp. No clocks are read when disabled.
pub(crate) fn micros() -> u64 {
    static BASE: OnceLock<Instant> = OnceLock::new();
    BASE.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

/// Once per 300 presents, outside timed drives. Use the recent hitch line
/// for individual stalls. The queue delay includes work waiting in READY.
pub(crate) fn present(interval_us: u64) {
    if !timing() {
        return;
    }
    let frames = FRAMES.fetch_add(1, Relaxed) + 1;
    // 2026-12-15: isolate work for each slow present without resetting
    // worker counters twice. Cumulative totals can overlap on several threads.
    static LAST: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
    let snapshot = VALUES.each_ref().map(|x| x.load(Relaxed));
    let delta: [u64; N] = std::array::from_fn(|i| snapshot[i].wrapping_sub(LAST[i].swap(snapshot[i], Relaxed)));
    if interval_us >= 33_334 {
        let d = |metric: Metric| delta[metric as usize];
        tracing::info!(
            frames, interval_us, queue_us = d(QueueUs), worker_us = d(WorkerUs), inline_us = d(StealUs),
            asleep_us = d(SleepUs), ready_lock_us = d(LockUs), descriptor_us = d(DescriptorUs),
            cleanup_us = d(CleanupUs), scratch_busy = d(Busy), too_large = d(Oversize), upload_bytes = d(UploadBytes),
            "NVIDIA slow present (work completed since prior present, CPU times overlap)"
        );
    }
    if !frames.is_multiple_of(300) {
        return;
    }
    // 2026-12-15: correlate upload pressure with measured shared use and
    // Windows commit. Missing counters stay unknown. Never change budgets.
    if let Some([budget, used, shared_budget, shared_used]) =
        crate::host::host_if_initialized().and_then(|host| host.video_memory())
    {
        let commit = crate::host::system_commit().map(|(used, limit)| (used >> 20, limit >> 20));
        tracing::info!(
            frames, vram_mib = used >> 20, budget_mib = budget >> 20,
            shared_mib = shared_used >> 20, shared_budget_mib = shared_budget >> 20,
            commit_mib = ?commit, "NVIDIA memory at sampling point"
        );
    }
    static PREVIOUS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
    let totals: [u64; N] = std::array::from_fn(|i| snapshot[i].wrapping_sub(PREVIOUS[i].swap(snapshot[i], Relaxed)));
    let n = |m: Metric| totals[m as usize];
    tracing::info!(
        frames, queue_us = n(QueueUs), worker_us = n(WorkerUs), submit_work_us = n(StealUs),
        submit_sleep_us = n(SleepUs), ready_lock_us = n(LockUs), boosts = n(Boosts),
        descriptor_wait_us = n(DescriptorUs), gpu_detiles = n(Dispatch), oversize = n(Oversize), busy = n(Busy),
        allocation_failed = n(AllocationFailed), allocating = n(Allocating),
        reused = n(Reused), upload_bytes = n(UploadBytes), cleanup_us = n(CleanupUs),
        "NVIDIA work in last 300 presents (CPU intervals overlap)"
    );
}
