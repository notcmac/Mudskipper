//! Rev 5 upload diagnostics, 2026-12-15. Count source data, requested
//! footprints and CPU work separately. Only the present thread emits logs.
use super::{Arc, Mutex, Order, Ordering, SCRATCH_ARENAS, SCRATCH_BYTES, ScratchPool};
use std::time::Instant;

/// One eligible piece declined by the GPU. These are host observations,
/// never completion signals used by the allocator.
#[derive(Default)]
pub(crate) struct Miss {
    frame: u64,
    reason: &'static str,
    bytes: u64,
    pub(crate) source: u64,
    started: u64,
    finished: u64,
    owners: [usize; SCRATCH_ARENAS],
    tails: [u64; SCRATCH_ARENAS],
    free: u64,
    largest: u64,
    cpu_us: Option<u64>,
    ok: bool,
}

impl Miss {
    /// Sample the two arenas while the allocator still holds the pool lock.
    /// Capture the host's already observed submission counters without a wait.
    pub(super) fn capture<T>(
        pool: &ScratchPool<T>,
        order: Order,
        bytes: u64,
        reason: &'static str,
    ) -> Self {
        let mut m = Self {
            frame: crate::rev5::frame(),
            reason,
            bytes,
            started: crate::host::started(),
            finished: crate::host::finished(),
            ..Self::default()
        };
        for (i, arena) in pool.arenas.iter().enumerate() {
            m.owners[i] = Arc::strong_count(arena) - 1;
            let (tail, free, largest) = if order == Order::Ranges {
                pool.ranges[i].space()
            } else {
                let at = if m.owners[i] == 0 {
                    0
                } else {
                    arena.used.load(Ordering::Relaxed)
                };
                let tail = SCRATCH_BYTES - at;
                (tail, tail, tail)
            };
            m.tails[i] = tail;
            m.free += free;
            m.largest = m.largest.max(largest);
        }
        m
    }

    /// Only time the actual CPU conversion. Ordinary CPU-only levels in
    /// the same array slice would otherwise inflate the reported fallback.
    pub(crate) fn time(&mut self, convert: impl FnOnce() -> bool) -> bool {
        let t = Instant::now();
        self.ok = convert();
        self.cpu_us = Some(t.elapsed().as_micros() as u64);
        self.ok
    }

    /// Record even when the CPU upload could not be allocated or conversion
    /// stopped at an earlier piece. In those cases cpu_us stays absent.
    pub(crate) fn report(self) {
        let mut w = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        w.misses += 1;
        w.busy += u64::from(self.reason == "busy");
        w.missed_bytes += self.bytes;
        w.cpu_us += self.cpu_us.unwrap_or(0);
        w.attempted += u64::from(self.cpu_us.is_some());
        if w.details.len() < 32 {
            w.details.push(self);
        }
    }
}

/// Keep all totals and at most 32 individual failures between presents.
#[derive(Default)]
struct Window {
    input: u64,
    // Rev 6, 2026-12-15: measure actual use of both bounded input paths.
    paired: u64,
    card: u64,
    // Rev 7, 2026-12-15: distinguish recorded dispatches from workers
    // preparing future submissions during the same present interval.
    recorded: u64,
    groups: u64,
    grouped: u64,
    output: u64,
    holes: u64,
    misses: u64,
    busy: u64,
    missed_bytes: u64,
    cpu_us: u64,
    attempted: u64,
    details: Vec<Miss>,
}

/// Never hold this lock across GPU work, CPU conversion or log output.
static WINDOW: std::sync::LazyLock<Mutex<Window>> = std::sync::LazyLock::new(Mutex::default);

/// Successful GPU preparation. A reclaimed hole precedes another live span.
pub(super) fn prepared(input: u64, output: u64, hole: bool, kind: super::input::Kind) {
    let mut w = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    w.input += input;
    // 2026-12-15: shared bytes are input minus these two disjoint totals.
    match kind {
        super::input::Kind::Shared => {}
        super::input::Kind::Paired => w.paired += input,
        super::input::Kind::Card => w.card += input,
    }
    w.output += output;
    w.holes += u64::from(hole);
}

/// 2026-12-15: one immediate command sequence, no GPU timing claim.
pub(super) fn recorded(n: usize) {
    let mut w = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    w.recorded += n as u64;
    if n > 1 {
        w.groups += 1;
        w.grouped += n as u64;
    }
}

/// Diagnostic-only totals from workers finishing in this present interval.
pub(crate) fn present(interval_us: u64) {
    let w = std::mem::take(&mut *WINDOW.lock().unwrap_or_else(|e| e.into_inner()));
    if w.output == 0 && w.misses == 0 && w.recorded == 0 {
        return;
    }
    tracing::info!(
        frame = crate::rev5::frame(),
        interval_us,
        input = w.input,
        output = w.output,
        paired = w.paired,
        card = w.card,
        recorded = w.recorded,
        groups = w.groups,
        grouped = w.grouped,
        saved_transitions = 3 * (w.grouped - w.groups),
        holes = w.holes,
        misses = w.misses,
        busy = w.busy,
        missed_bytes = w.missed_bytes,
        attempted = w.attempted,
        cpu_us = w.cpu_us,
        omitted = w.misses - w.details.len() as u64,
        "rev5 texture pressure"
    );
    for m in w.details {
        tracing::info!(
            frame = m.frame, reason = m.reason, source = m.source, output = m.bytes,
            owners = ?m.owners, tails = ?m.tails, free = m.free, largest = m.largest,
            started = m.started, finished = m.finished, cpu_us = ?m.cpu_us, ok = m.ok,
            "rev5 texture fallback"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detile_gpu::{SCRATCH_BYTES, reserve_impl};

    /// 2026-12-15: pressure reports distinguish disjoint free bytes,
    /// the largest usable span and CPU work that did not run.
    #[test]
    fn fragmented_miss_retains_owner_counts_and_cpu_outcome() {
        let pool = Mutex::new(ScratchPool::new());
        let get = |n| reserve_impl(&pool, n, 5, Order::Ranges, &mut None, Some);
        let left = get(2 << 20).unwrap();
        let _middle = get(4 << 20).unwrap();
        let _other = get(SCRATCH_BYTES).unwrap();
        drop(left);
        assert!(get(4 << 20).is_none());
        let mut m = Miss::capture(&pool.lock().unwrap(), Order::Ranges, 4 << 20, "busy");
        assert_eq!(m.owners, [1, 1]);
        assert_eq!(m.tails, [2 << 20, 0]);
        assert_eq!((m.free, m.largest), (4 << 20, 2 << 20));
        assert!(m.cpu_us.is_none());
        assert!(!m.time(|| false));
        assert!(m.cpu_us.is_some());
        assert!(!m.ok);
    }
}
