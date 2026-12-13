//! The process's stalls, named by time (2026-12-12; the CPU sweep's C5).
//!
//! The user's release run (play-1797088305) had presents 186-357 ms apart in
//! four of fourteen five-second windows, and the audio's DSP gap reached
//! 51-133 ms in the same windows: the audio threads run at time-critical
//! priority, so the whole process stood still, not our submitting line. Its
//! lines could not say when within the five seconds, nor what else happened
//! then. A thread of its own at time-critical priority sleeps 1 ms at a time
//! and notes every wake that came more than [`GAP_MS`] late: such a gap is a
//! stall of the process (a lock of the address space, paging, a driver
//! call holding the scheduler), not of the CPU's load, which this thread's
//! priority stands above. Each gap is logged at once with the time it began,
//! so it lines up against the pager's, the census's and the memory lines;
//! and a summary every 10 s. Always on: one wake a millisecond.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// A wake this much later than asked is a gap.
const GAP_MS: u64 = 30;
/// The summary's period.
const SUMMARY_S: u64 = 10;
/// Gaps logged one by one in a summary's period at most (the rest counted).
const LOGGED_MOST: u32 = 20;

/// Since the start: gaps over [`GAP_MS`], over 100 ms, and the longest (ms).
static GAPS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The class of a wake `late_ms` late: none, a gap, or a gap over 100 ms.
/// Pure.
fn class_of(late_ms: u64) -> u8 {
    match late_ms {
        l if l > 100 => 2,
        l if l > GAP_MS => 1,
        _ => 0,
    }
}

/// Starts the watching thread, once.
pub(crate) fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let made = std::thread::Builder::new().name("mud-gaps".into()).stack_size(64 << 10).spawn(watch);
        match made {
            Ok(_) => tracing::info!(
                gap_ms = GAP_MS,
                "the process's stalls are watched by a time-critical thread waking every millisecond; each wake over the gap \
                 late is logged with its time (crate::gaps)"
            ),
            Err(e) => tracing::warn!(error = %e, "no thread to watch the process's stalls (crate::gaps)"),
        }
    });
}

fn watch() {
    #[cfg(windows)]
    // SAFETY: the calling thread's own priority.
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    }
    let mut summary_at = Instant::now();
    let (mut gaps, mut big, mut longest, mut logged, mut wakes, mut slept_ms) = (0u64, 0u64, 0u64, 0u32, 0u64, 0f64);
    loop {
        let asked = Instant::now();
        std::thread::sleep(Duration::from_millis(1));
        let woke = Instant::now();
        let took = woke.duration_since(asked);
        wakes += 1;
        slept_ms += took.as_secs_f64() * 1000.0;
        let late_ms = took.as_millis() as u64;
        let class = class_of(late_ms);
        if class > 0 {
            gaps += 1;
            big += u64::from(class == 2);
            longest = longest.max(late_ms);
            GAPS[0].fetch_add(1, Relaxed);
            GAPS[1].fetch_add(u64::from(class == 2), Relaxed);
            GAPS[2].fetch_max(late_ms, Relaxed);
            if logged < LOGGED_MOST {
                logged += 1;
                tracing::warn!(
                    ms = late_ms,
                    began_at_ms = crate::host::now_ms().saturating_sub(late_ms),
                    "STALL: the process stood still, ending at this line's time (a time-critical thread asked to wake in 1 ms woke {late_ms} ms later; crate::gaps)"
                );
            }
        }
        if summary_at.elapsed() >= Duration::from_secs(SUMMARY_S) {
            if gaps > 0 {
                tracing::info!(
                    "stalls of the process in {SUMMARY_S} s (crate::gaps): {gaps} over {GAP_MS} ms, {big} over 100 ms, the longest \
                     {longest} ms ({} logged one by one); a 1 ms sleep took {:.2} ms on average; since the start {} over {GAP_MS} ms, {} \
                     over 100 ms, the longest {} ms",
                    logged,
                    slept_ms / wakes.max(1) as f64,
                    GAPS[0].load(Relaxed),
                    GAPS[1].load(Relaxed),
                    GAPS[2].load(Relaxed),
                );
            }
            summary_at = Instant::now();
            (gaps, big, longest, logged, wakes, slept_ms) = (0, 0, 0, 0, 0, 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::class_of;

    #[test]
    fn a_wake_over_30_ms_late_is_a_gap_and_over_100_a_big_one() {
        assert_eq!(class_of(1), 0);
        assert_eq!(class_of(16), 0, "a coarse timer's tick is not a gap");
        assert_eq!(class_of(30), 0);
        assert_eq!(class_of(31), 1);
        assert_eq!(class_of(100), 1);
        assert_eq!(class_of(101), 2);
    }
}
