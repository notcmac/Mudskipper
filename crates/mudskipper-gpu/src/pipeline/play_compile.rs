//! The master plan's S2.3 for Mudskipper: play while compiling (added
//! 2026-12-06 evening, after the compile-before-play question, S2.2).
//!
//! `MUD_PLAY_COMPILE=1` (off by default, the parity rule: on only after an
//! A/B on AMD and NVIDIA): once the title runs, the known pipelines no warm
//! has made yet are made in the run itself, beside the title, those earlier
//! runs drew with first (as `mudskipper warm` orders them; the app's
//! `warm::in_play` picks them and keeps each one made). So "Play now" on the
//! compile question no longer leaves the rest to the title's first draws:
//!
//! - the threads run at the lowest priority, `clamp(physical cores / 4, 2,
//!   6)` of them ([`threads_for`]), below the title and the run's own
//!   pipeline workers, which go on making what the title asks for first;
//! - they wait while the frames run 20% over their target, or the PC's
//!   memory commit is over 85% of its limit ([`pause_for`]);
//! - the HUD shows "Compiling pipelines N / M · about X min left · there may
//!   be hitches until it finishes" ([`Status`], `overlay::ui::play_compile`).
//!
//! What the plan asks next, not done here: the cost measured at 0, 2, 4 and
//! 6 threads on an 8-core PC (fps and 1% low), and the question recommending
//! Compile now where it is over 10% or hitches pass 100 ms.

use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use super::known::{self, Pace};

/// `MUD_PLAY_COMPILE=1`: on only when set (off by default).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_PLAY_COMPILE").is_some_and(|v| v == "1"))
}

/// The threads that compile in play for `physical` processor cores: a
/// quarter of them, 2 to 6 (the plan's S2.3).
pub fn threads_for(physical: usize) -> usize {
    (physical / 4).clamp(2, 6)
}

/// This PC's physical processor cores (half its logical processors where
/// Windows does not say).
pub fn physical_cores() -> usize {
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
    // Records of varying size, each saying how long it is.
    let (mut at, mut cores) = (0usize, 0usize);
    while at + 8 <= len as usize {
        // SAFETY: within `buf`; the header (relationship, size) is read unaligned.
        let size = unsafe {
            std::ptr::read_unaligned(buf.as_ptr().add(at).cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>()).Size
        } as usize;
        if size == 0 {
            break;
        }
        cores += 1;
        at += size;
    }
    if cores == 0 { logical_half() } else { cores }
}

/// Whether to wait before the next pipeline: the frames lately over their
/// target by 20% (`frame_ms` against `target_ms`; no target, no such wait),
/// or the commit `used` over 85% of its `limit`.
pub fn pause_for(frame_ms: Option<f64>, target_ms: Option<f64>, commit: Option<(u64, u64)>) -> bool {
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

static TOTAL: AtomicU64 = AtomicU64::new(0);
static DONE: AtomicU64 = AtomicU64::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);
static BEGAN: OnceLock<Instant> = OnceLock::new();

fn should_pause() -> bool {
    let target = crate::frame::intervals().0.filter(|d| !d.is_zero()).map(|d| d.as_secs_f64() * 1e3);
    let paused = pause_for(crate::frame::recent::ms(), target, commit());
    PAUSED.store(paused, Ordering::Relaxed);
    paused
}

/// Where the compile in play is, for the HUD.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Status {
    pub done: u64,
    pub total: u64,
    /// About how long the rest takes at the rate so far (none before the
    /// first few).
    pub minutes_left: Option<f64>,
    /// Waiting now ([`pause_for`]).
    pub paused: bool,
}

/// The compile in play now; `None` when none runs.
pub fn status() -> Option<Status> {
    if !RUNNING.load(Ordering::Relaxed) {
        return None;
    }
    let (done, total) = (DONE.load(Ordering::Relaxed), TOTAL.load(Ordering::Relaxed));
    let secs = BEGAN.get().map_or(0.0, |b| b.elapsed().as_secs_f64());
    Some(Status { done, total, minutes_left: minutes_left(done, total, secs), paused: PAUSED.load(Ordering::Relaxed) })
}

/// Minutes for the rest at the rate of `done` in `secs`.
pub fn minutes_left(done: u64, total: u64, secs: f64) -> Option<f64> {
    (done >= 20 && secs > 0.0).then(|| total.saturating_sub(done) as f64 / (done as f64 / secs) / 60.0)
}

/// Makes `which` of the known pipelines in `dir` in play, at the pace above;
/// `each` is told as `known::make` tells it. Returns the pipelines the host
/// refused (as `known::make`: the threads stop there).
pub fn run(dir: &Path, which: &[usize], mut each: impl FnMut(usize, Option<(f64, bool)>) + Send) -> Vec<usize> {
    let threads = threads_for(physical_cores());
    TOTAL.store(which.len() as u64, Ordering::Relaxed);
    DONE.store(0, Ordering::Relaxed);
    let _ = BEGAN.set(Instant::now());
    RUNNING.store(true, Ordering::Relaxed);
    tracing::info!(pipelines = which.len(), threads, "pipelines compiled in play (MUD_PLAY_COMPILE)");
    let pause = should_pause;
    // (`left_out`: none in play; the warm's record of those only ray tracing
    // uses is read by the caller's choice, 2026-12-06.)
    let pace = Pace { lowest: true, pause: Some(&pause), stop: None, left_out: None };
    let refused = known::make_paced(dir, which, threads, &pace, |n, came| {
        if came.is_some() {
            DONE.fetch_add(1, Ordering::Relaxed);
        }
        each(n, came);
    });
    RUNNING.store(false, Ordering::Relaxed);
    tracing::info!(
        made = DONE.load(Ordering::Relaxed),
        of = which.len(),
        refused = refused.len(),
        seconds = BEGAN.get().map_or(0, |b| b.elapsed().as_secs()),
        "pipelines compiled in play: done"
    );
    refused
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

    #[test]
    fn the_time_left_is_at_the_rate_so_far() {
        assert_eq!(minutes_left(10, 1000, 5.0), None, "too few to tell");
        let left = minutes_left(1000, 13_000, 60.0).unwrap();
        assert!((left - 12.0).abs() < 1e-9, "{left}");
        assert_eq!(minutes_left(100, 100, 10.0), Some(0.0));
    }

    #[test]
    fn nothing_runs_unless_asked() {
        assert!(status().is_none());
    }
}
