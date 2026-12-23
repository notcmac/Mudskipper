//! Whether a thread is inside the title's `frame_run_render_phases` right now: the render half of a
//! frame. The job workers' spin before they sleep goes by it (`policy::sysdep_spin_iters`).
//!
//! Nothing is counted until [`enable_tracking`] is called, which `jobsleep::install` does only
//! when the sleep is installed and one of the two switches that read it is on: until then
//! [`inside`] costs one load and changes nothing.
//!
//! Credits. Ported from LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later),
//! `crates/larp-core/src/phase.rs` (`TRACK_RUN_PHASES`, `RUN_PHASES_DEPTH`, `run_phases_enter`,
//! `run_phases_exit`, `in_run_phases`) with its test. Ours: the guard, and a thread whose local
//! storage is already gone is not counted. Ported 2026-12-22.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static TRACK_RUN_PHASES: AtomicBool = AtomicBool::new(false);
static RUN_PHASES_DEPTH: AtomicU32 = AtomicU32::new(0);
/// Ours: a thread has been inside at least once, so the count can be trusted. Without the hook of
/// `subrender` it never is, and "nobody inside" would say nothing about the frame.
static SEEN: AtomicBool = AtomicBool::new(false);

struct LocalPhaseDepth(Cell<u32>);

impl Drop for LocalPhaseDepth {
    fn drop(&mut self) {
        if self.0.get() > 0 {
            self.0.set(0);
            let _ = RUN_PHASES_DEPTH
                .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |d| Some(d.saturating_sub(1)));
        }
    }
}

thread_local! {
    static LOCAL_RUN_PHASES_DEPTH: LocalPhaseDepth = const { LocalPhaseDepth(Cell::new(0)) };
}

/// Starts the counting, for the whole process. Before the title runs.
pub(crate) fn enable_tracking() {
    TRACK_RUN_PHASES.store(true, Ordering::Relaxed);
}

/// Whether any thread is inside `run_phases` (never, unless the counting was started).
#[inline]
pub(crate) fn in_run_phases() -> bool {
    RUN_PHASES_DEPTH.load(Ordering::Acquire) != 0
}

/// Whether the render half has been seen at all ([`SEEN`]).
#[inline]
pub(crate) fn seen() -> bool {
    SEEN.load(Ordering::Relaxed)
}

fn run_phases_enter() {
    let became_active = TRACK_RUN_PHASES.load(Ordering::Relaxed)
        && LOCAL_RUN_PHASES_DEPTH
            .try_with(|d| {
                let cur = d.0.get();
                if let Some(next) = cur.checked_add(1) {
                    d.0.set(next);
                    cur == 0
                } else {
                    false
                }
            })
            .unwrap_or(false);
    if became_active {
        RUN_PHASES_DEPTH.fetch_add(1, Ordering::Release);
        if !seen() {
            SEEN.store(true, Ordering::Relaxed);
        }
    }
}

fn run_phases_exit() {
    let became_inactive = TRACK_RUN_PHASES.load(Ordering::Relaxed)
        && LOCAL_RUN_PHASES_DEPTH
            .try_with(|d| {
                let cur = d.0.get();
                if cur > 0 {
                    let next = cur - 1;
                    d.0.set(next);
                    next == 0
                } else {
                    false
                }
            })
            .unwrap_or(false);
    if became_inactive {
        let _ = RUN_PHASES_DEPTH
            .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |d| Some(d.saturating_sub(1)));
    }
}

/// This thread is inside `run_phases` until the value is dropped.
pub(crate) struct Inside(());

/// For `subrender::run_phases`, around the title's function.
#[inline]
pub(crate) fn inside() -> Inside {
    run_phases_enter();
    Inside(())
}

impl Drop for Inside {
    fn drop(&mut self) {
        run_phases_exit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_run_phases_tracks_nesting_cross_thread_isolation_and_thread_exit_cleanup() {
        enable_tracking();
        assert!(!in_run_phases());
        run_phases_exit();
        assert!(!in_run_phases());

        run_phases_enter();
        assert!(in_run_phases());
        std::thread::spawn(|| {
            run_phases_exit();
        })
        .join()
        .expect("join helper");
        assert!(in_run_phases());

        run_phases_enter();
        assert!(in_run_phases());
        run_phases_exit();
        assert!(in_run_phases());
        run_phases_exit();
        assert!(!in_run_phases());

        std::thread::spawn(|| {
            run_phases_enter();
            assert!(in_run_phases());
        })
        .join()
        .expect("join abandoned-enter thread");
        assert!(!in_run_phases());

        // Ours: the guard is the pair.
        {
            let _inside = inside();
            assert!(in_run_phases());
        }
        assert!(!in_run_phases());
    }
}
