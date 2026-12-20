//! The master plan's S2.3 for cmac: play while compiling. Added 2026-12-07,
//! the twin of Mudskipper's `MUD_PLAY_COMPILE` (`mudskipper-gpu`
//! `pipeline\play_compile.rs`), with the same threads, pause rule and line.
//!
//! `CMAC_PLAY_COMPILE=1` (off by default, the parity rule: on only after an
//! A/B on AMD and NVIDIA): the title is not held at its menu while the
//! pipelines of earlier runs are made (`super::make::listed`). They are made
//! in the run itself, beside the title, and:
//!
//! - at most `clamp(physical cores / 4, 2, 6)` workers make listed ones at
//!   once ([`threads_for`]); the others take only what the title creates or a
//!   draw or dispatch asks for, which always goes first;
//! - no listed one is begun while the frames run 20% over their target, or
//!   the PC's memory commit is over 85% of its limit ([`pause_for`]);
//! - the bar at the top says "Compiling pipelines N / M · about X min left ·
//!   there may be hitches until it finishes" ([`text`]).
//!
//! The workers keep their priority (below normal; the lowest with
//! `CMAC_PIPELINE_LOWEST=1`), unlike Mudskipper's own threads for this: here
//! a draw that asks for a pipeline a worker is making waits for that worker,
//! and one at the lowest priority behind the title's threads would hold it.
//!
//! 2026-12-19: the pace holds only once the title's world is entered
//! (`super::make::entered_world`). At its menu and on its loading screen every
//! worker takes listed ones, so what has to be made in the game's process is
//! made with every core before the world, never with two. A player's log of
//! 2026-12-18 (RTX 5080, 9800X3D) had 83,548 listed pipelines remade from
//! their blobs at the menu by two workers: four and a half minutes, the six
//! others idle.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// `CMAC_PLAY_COMPILE=1`: on only when set (off by default).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("CMAC_PLAY_COMPILE").is_some_and(|v| v == "1");
        if on {
            tracing::info!(
                threads = threads(),
                "pipelines: those of earlier runs are made in play, the title not held at its menu (CMAC_PLAY_COMPILE): \
                 every worker before the world, this many in it"
            );
        }
        on
    })
}

/// The workers that make listed pipelines at once for `physical` processor
/// cores: a quarter of them, 2 to 6 (the plan's S2.3).
pub(crate) fn threads_for(physical: usize) -> usize {
    (physical / 4).clamp(2, 6)
}

fn threads() -> usize {
    static THREADS: OnceLock<usize> = OnceLock::new();
    *THREADS.get_or_init(|| threads_for(physical_cores()))
}

/// This PC's physical processor cores (half its logical processors where
/// Windows does not say).
fn physical_cores() -> usize {
    use windows_sys::Win32::System::SystemInformation::{
        GetLogicalProcessorInformationEx, RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
    };
    let logical_half = || std::thread::available_parallelism().map_or(4, |n| n.get()).div_ceil(2);
    let mut len = 0u32;
    // SAFETY: the first call only asks for the size.
    unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut len) };
    if len == 0 {
        return logical_half();
    }
    let mut buf = vec![0u8; len as usize];
    // SAFETY: `buf` is `len` bytes, as the first call asked.
    let ok = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, buf.as_mut_ptr().cast(), &mut len) };
    if ok == 0 {
        return logical_half();
    }
    let mut cores = 0;
    let mut at = 0usize;
    while at + size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>() <= len as usize {
        // SAFETY: within the bytes Windows filled; each record says its size.
        let size = unsafe { (*buf.as_ptr().add(at).cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>()).Size } as usize;
        if size == 0 {
            break;
        }
        cores += 1;
        at += size;
    }
    if cores == 0 { logical_half() } else { cores }
}

/// Whether to begin no listed pipeline now: the frames lately over their
/// target by 20% (`frame_ms` against `target_ms`; no target, no such wait),
/// or the commit `used` over 85% of its `limit`.
pub(crate) fn pause_for(frame_ms: Option<f64>, target_ms: Option<f64>, commit: Option<(u64, u64)>) -> bool {
    let slow = matches!((frame_ms, target_ms), (Some(frame), Some(target)) if target > 0.0 && frame > target * 1.2);
    let full = commit.is_some_and(|(used, limit)| limit > 0 && used as f64 > limit as f64 * 0.85);
    slow || full
}

/// The PC's memory commit in use and its limit, in bytes.
fn commit() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: `m` is a valid out parameter with its length set.
    (unsafe { GlobalMemoryStatusEx(&mut m) } != 0)
        .then(|| (m.ullTotalPageFile.saturating_sub(m.ullAvailPageFile), m.ullTotalPageFile))
}

/// The frame time smoothed over the last frames, in microseconds (0 before
/// the first).
static FRAME_US: AtomicU64 = AtomicU64::new(0);
static PAUSED: AtomicBool = AtomicBool::new(false);
/// The commit over 85% of its limit at the last reading (part of [`PAUSED`]).
static FULL: AtomicBool = AtomicBool::new(false);
/// Listed pipelines being made in play now, and made so far (said when
/// the title's queue runs out, `super::make::say_drained`).
static MAKING: AtomicUsize = AtomicUsize::new(0);
static MADE: AtomicU64 = AtomicU64::new(0);
static BEGAN: OnceLock<Instant> = OnceLock::new();

/// `old` moved an eighth of the way to `new`.
fn smoothed(old: u64, new: u64) -> u64 {
    if old == 0 { new } else { (old * 7 + new) / 8 }
}

/// At each presented frame (`super::make::frame_presented`), with the time
/// since the one before: the smoothed frame time, and whether to pause.
/// The commit is read every fifteenth frame.
pub(crate) fn frame(interval: Duration) {
    if !on() {
        return;
    }
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    let us = smoothed(FRAME_US.load(Ordering::Relaxed), u64::try_from(interval.as_micros()).unwrap_or(u64::MAX));
    FRAME_US.store(us, Ordering::Relaxed);
    if FRAMES.fetch_add(1, Ordering::Relaxed).is_multiple_of(15) {
        FULL.store(pause_for(None, None, commit()), Ordering::Relaxed);
    }
    let target = crate::frame::target().map(|d| d.as_secs_f64() * 1e3);
    let slow = pause_for(Some(us as f64 / 1e3), target, None);
    PAUSED.store(slow || FULL.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// Whether a worker may begin a listed pipeline now: off; or on, before the
/// world with the commit not full ([`may_take_for`]); or in the world, not
/// paused, and fewer than [`threads_for`] making them.
pub(crate) fn may_take() -> bool {
    may_take_for(
        on(),
        super::make::entered_world(),
        PAUSED.load(Ordering::Relaxed),
        FULL.load(Ordering::Relaxed),
        MAKING.load(Ordering::Relaxed),
        threads(),
    )
}

/// [`may_take`] for the switch `on`, the world entered or not, the pace's
/// pause (`paused`: slow frames or a full commit), the commit alone (`full`),
/// `making` listed ones now and the pace's `threads` (2026-12-19). Before the
/// world only a full commit holds a worker back: a pipeline compiled fresh
/// keeps 70 to 130 MB until the process ends.
fn may_take_for(on: bool, in_world: bool, paused: bool, full: bool, making: usize, threads: usize) -> bool {
    if !on {
        return true;
    }
    if !in_world {
        return !full;
    }
    !paused && making < threads
}

/// A worker began a listed pipeline.
pub(crate) fn taken() {
    let _ = BEGAN.set(Instant::now());
    MAKING.fetch_add(1, Ordering::Relaxed);
}

/// That worker is done with it (made, or lost with the compiler).
pub(crate) fn given_back() {
    MAKING.fetch_sub(1, Ordering::Relaxed);
    MADE.fetch_add(1, Ordering::Relaxed);
}

/// Listed pipelines made in play so far, and seconds since the first.
pub(crate) fn made_so_far() -> (u64, u64) {
    (MADE.load(Ordering::Relaxed), BEGAN.get().map_or(0, |b| b.elapsed().as_secs()))
}

/// Minutes for the rest at the rate of `done` in `secs`.
pub(crate) fn minutes_left(done: u64, total: u64, secs: f64) -> Option<f64> {
    (done >= 20 && secs > 0.0).then(|| total.saturating_sub(done) as f64 / (done as f64 / secs) / 60.0)
}

/// The bar's line for `made` of `of` (as Mudskipper's
/// `overlay::ui::play_compile_text`).
pub(crate) fn text(made: u64, of: u64) -> String {
    let (done, total) = (thousands(made), thousands(of));
    let secs = BEGAN.get().map_or(0.0, |b| b.elapsed().as_secs_f64());
    if PAUSED.load(Ordering::Relaxed) {
        cmac_core::i18n::format("overlay.play_compiling_paused", &[&done, &total])
    } else if let Some(minutes) = minutes_left(made, of, secs) {
        cmac_core::i18n::format("overlay.play_compiling", &[&done, &total, &(minutes.ceil().max(1.0) as u64)])
    } else {
        cmac_core::i18n::format("overlay.play_compiling_started", &[&done, &total])
    }
}

/// `n` with a comma every three digits (12,345). (The "compile all" notice's count too since
/// 2026-12-13: `super::make::notice_panel`.)
pub(crate) fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quarter_of_the_cores_two_to_six() {
        assert_eq!(threads_for(4), 2);
        assert_eq!(threads_for(8), 2);
        assert_eq!(threads_for(16), 4);
        assert_eq!(threads_for(24), 6);
        assert_eq!(threads_for(64), 6);
        assert!(physical_cores() >= 1);
    }

    #[test]
    fn it_waits_over_the_frame_target_or_the_commit() {
        // 30 fps target: over 40 ms waits.
        assert!(!pause_for(Some(39.0), Some(33.3), Some((50, 100))));
        assert!(pause_for(Some(41.0), Some(33.3), Some((50, 100))));
        // No target (uncapped) or no frames yet: the frames ask nothing.
        assert!(!pause_for(Some(200.0), None, None));
        assert!(!pause_for(None, Some(33.3), None));
        // Commit over 85% of the limit.
        assert!(pause_for(Some(10.0), Some(33.3), Some((86, 100))));
        assert!(!pause_for(Some(10.0), Some(33.3), Some((85, 100))));
    }

    /// 2026-12-19: every worker before the world (the commit permitting), the
    /// pace's few in it; off, no limit.
    #[test]
    fn every_worker_takes_listed_ones_until_the_world() {
        // Off: always.
        assert!(may_take_for(false, true, true, true, 99, 2));
        // At the menu: however many are making them, slow frames or not.
        assert!(may_take_for(true, false, true, false, 15, 2));
        assert!(!may_take_for(true, false, true, true, 0, 2), "a full commit still holds them back");
        // In the world: the pace.
        assert!(may_take_for(true, true, false, false, 1, 2));
        assert!(!may_take_for(true, true, false, false, 2, 2));
        assert!(!may_take_for(true, true, true, false, 0, 2));
    }

    #[test]
    fn the_time_left_is_at_the_rate_so_far() {
        assert_eq!(minutes_left(10, 1000, 5.0), None, "too few to tell");
        let left = minutes_left(1000, 13_000, 60.0).unwrap();
        assert!((left - 12.0).abs() < 1e-9, "{left}");
        assert_eq!(minutes_left(100, 100, 10.0), Some(0.0));
    }

    #[test]
    fn the_frame_time_is_smoothed_and_nothing_waits_unless_asked() {
        assert_eq!(smoothed(0, 16_000), 16_000);
        assert_eq!(smoothed(16_000, 24_000), 17_000);
        assert_eq!(thousands(88_479), "88,479");
        assert_eq!(thousands(999), "999");
        assert!(!on());
        assert!(may_take());
    }
}
