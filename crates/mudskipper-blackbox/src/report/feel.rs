//! The measurement set of plan item M-1 (lane m-report, 2026-12-22): the
//! best and the worst 5-second window's frame rate, the 90th percentile
//! frame time, and smoothness: how much a frame's time differs from the one
//! before it (mean and 99th percentile of |frame(n) - frame(n-1)|), from the
//! frame times the report already has.
//!
//! Why: a mean and a 1% low did not tell a run that felt worse (drive 26
//! against 38); the owner judges by feel, which is the frame-to-frame swing
//! and the worst stretch, not the average.
//!
//! Windows and pairs run over the counted frames (the report's game frames)
//! and never across a break: a frame counts as following the one before
//! when its frame number is exactly one more (loading screens, our menu and
//! A/B flips break the run; so does a step back in the numbers, which is
//! where two phases of an A/B side were put end to end).

use super::at;
use crate::schema::{Col, FrameRec};

/// The window's length (session µs of frame time).
pub const WINDOW_US: u64 = 5_000_000;

/// A stutter (lane v154-lows, 2026-12-22: the user's "frames well over
/// their neighbours"): a frame at least [`STUTTER_TIMES`] the median of its
/// neighbours (up to [`STUTTER_SIDE`] following frames on each side, in the
/// same run of following frames, at least two of them) and at least
/// [`STUTTER_OVER_US`] longer than it. A steady 30 fps is no stutter; one
/// 33 ms frame in a 16 ms run is.
pub const STUTTER_TIMES: f64 = 2.0;
/// The least a stutter is over its neighbours' median (µs).
pub const STUTTER_OVER_US: u64 = 8_000;
/// Neighbours looked at on each side.
pub const STUTTER_SIDE: usize = 4;

/// Whether a frame of `us` is a stutter beside its neighbours' times
/// `around` (the frame itself not among them; sorted here). Pure.
pub fn is_stutter(us: u64, around: &mut [u64]) -> bool {
    if around.len() < 2 {
        return false;
    }
    around.sort_unstable();
    let mid = around.len() / 2;
    let median = if around.len().is_multiple_of(2) { (around[mid - 1] + around[mid]) / 2 } else { around[mid] };
    us as f64 >= STUTTER_TIMES * median as f64 && us.saturating_sub(median) >= STUTTER_OVER_US
}

/// The numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Feel {
    /// The highest frame rate of a [`WINDOW_US`] window of following frames
    /// (0: no run was that long).
    pub best5_fps: f64,
    /// The window's first frame.
    pub best5_frame: u64,
    /// The lowest.
    pub worst5_fps: f64,
    pub worst5_frame: u64,
    /// The 90th percentile frame time.
    pub p90_ms: f64,
    /// The mean of |frame(n) - frame(n-1)| over following frames (ms).
    pub jump_mean_ms: f64,
    /// Their 99th percentile (ms).
    pub jump_p99_ms: f64,
    /// Pairs of following frames counted.
    pub pairs: u64,
    /// Stutters ([`is_stutter`]) and the longest of them (ms; 0: none).
    pub stutters: u64,
    pub stutter_worst_ms: f64,
}

/// Whether `b` follows `a`: the very next frame (none left out between
/// them, and not a step back or the same number: lists put end to end).
fn follows(a: &FrameRec, b: &FrameRec) -> bool {
    b.frame() == a.frame() + 1
}

/// The numbers of `fs`, the counted frames in time order. Pure.
pub fn of(fs: &[&FrameRec]) -> Feel {
    let mut times: Vec<u64> = fs.iter().map(|f| f.get(Col::FrameUs)).collect();
    if times.is_empty() {
        return Feel::default();
    }
    let mut out = Feel { worst5_fps: f64::INFINITY, ..Feel::default() };
    // (The runs of following frames, each its windows: two pointers over
    // the run's frame times.)
    let mut start = 0;
    let mut jumps: Vec<u64> = Vec::with_capacity(fs.len());
    while start < fs.len() {
        let mut end = start + 1;
        while end < fs.len() && follows(fs[end - 1], fs[end]) {
            jumps.push(times[end].abs_diff(times[end - 1]));
            end += 1;
        }
        // (Stutters: each frame against its neighbours in the run.)
        let mut around = Vec::with_capacity(2 * STUTTER_SIDE);
        for j in start..end {
            around.clear();
            around.extend_from_slice(&times[j.saturating_sub(STUTTER_SIDE).max(start)..j]);
            around.extend_from_slice(&times[j + 1..(j + 1 + STUTTER_SIDE).min(end)]);
            if is_stutter(times[j], &mut around) {
                out.stutters += 1;
                out.stutter_worst_ms = out.stutter_worst_ms.max(times[j] as f64 / 1000.0);
            }
        }
        let (mut i, mut sum) = (start, 0u64);
        for j in start..end {
            sum += times[j];
            while i < j && sum - times[i] >= WINDOW_US {
                sum -= times[i];
                i += 1;
            }
            if sum >= WINDOW_US {
                let fps = (j + 1 - i) as f64 * 1e6 / sum as f64;
                if fps > out.best5_fps {
                    out.best5_fps = fps;
                    out.best5_frame = fs[i].frame();
                }
                if fps < out.worst5_fps {
                    out.worst5_fps = fps;
                    out.worst5_frame = fs[i].frame();
                }
            }
        }
        start = end;
    }
    if !out.worst5_fps.is_finite() {
        out.worst5_fps = 0.0;
    }
    times.sort_unstable();
    out.p90_ms = at(&times, 0.9) as f64 / 1000.0;
    if !jumps.is_empty() {
        out.pairs = jumps.len() as u64;
        out.jump_mean_ms = jumps.iter().sum::<u64>() as f64 / jumps.len() as f64 / 1000.0;
        jumps.sort_unstable();
        out.jump_p99_ms = at(&jumps, 0.99) as f64 / 1000.0;
    }
    out
}

/// `61.2 (frame 812)`, or `-` without a window.
pub fn window_text(fps: f64, frame: u64) -> String {
    if fps > 0.0 { format!("{fps:.1} (frame {frame})") } else { "-".into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(n: u64, us: u64) -> FrameRec {
        let mut r = FrameRec::ZERO;
        r.set(Col::Frame, n);
        r.set(Col::FrameUs, us);
        r
    }

    #[test]
    fn windows_find_the_best_and_worst_stretch() {
        // 10 s at 10 ms, then 10 s at 20 ms.
        let mut v: Vec<FrameRec> = (0..1000).map(|n| f(n, 10_000)).collect();
        v.extend((1000..1500).map(|n| f(n, 20_000)));
        let fs: Vec<&FrameRec> = v.iter().collect();
        let x = of(&fs);
        assert!((x.best5_fps - 100.0).abs() < 0.01, "{x:?}");
        assert!((x.worst5_fps - 50.0).abs() < 0.01, "{x:?}");
        assert_eq!(x.best5_frame, 0);
        assert!(x.worst5_frame >= 1000);
        assert!((x.p90_ms - 20.0).abs() < 1e-9);
        // One jump of 10 ms over 1499 pairs.
        assert_eq!(x.pairs, 1499);
        assert!((x.jump_mean_ms - 10.0 / 1499.0).abs() < 1e-9);
        assert_eq!(x.jump_p99_ms, 0.0);
    }

    #[test]
    fn smoothness_is_the_swing_between_following_frames() {
        // 10, 30, 10, 30 … ms: every pair swings 20 ms, the mean 20 ms
        // frame is the same as a steady 20 ms run's.
        let v: Vec<FrameRec> = (0..400).map(|n| f(n, if n % 2 == 0 { 10_000 } else { 30_000 })).collect();
        let fs: Vec<&FrameRec> = v.iter().collect();
        let x = of(&fs);
        assert!((x.jump_mean_ms - 20.0).abs() < 1e-9);
        assert!((x.jump_p99_ms - 20.0).abs() < 1e-9);
    }

    #[test]
    fn breaks_end_windows_and_pairs() {
        // Two 4 s runs with a gap between: no 5 s window, no pair across.
        let mut v: Vec<FrameRec> = (0..400).map(|n| f(n, 10_000)).collect();
        v.extend((500..633).map(|n| f(n, 30_000)));
        let fs: Vec<&FrameRec> = v.iter().collect();
        let x = of(&fs);
        assert_eq!(x.best5_fps, 0.0, "{x:?}");
        assert_eq!(x.worst5_fps, 0.0);
        assert_eq!(x.pairs, 399 + 132);
        assert_eq!(x.jump_p99_ms, 0.0, "the 20 ms step across the gap is no pair");
        assert_eq!(of(&[]), Feel::default());
    }

    #[test]
    fn stutters_are_frames_well_over_their_neighbours() {
        // A 16 ms run with one 33 ms frame, two 40 ms frames side by side,
        // a 24 ms frame (1.5x: no stutter) and a 30 fps stretch (steady: none).
        let mut v: Vec<FrameRec> = (0..300).map(|n| f(n, 16_000)).collect();
        v[50] = f(50, 33_000);
        v[100] = f(100, 40_000);
        v[101] = f(101, 40_000);
        v[150] = f(150, 24_000);
        for (n, r) in v.iter_mut().enumerate().skip(200) {
            *r = f(n as u64, 33_000);
        }
        let fs: Vec<&FrameRec> = v.iter().collect();
        let x = of(&fs);
        assert_eq!(x.stutters, 3, "{x:?}");
        assert!((x.stutter_worst_ms - 40.0).abs() < 1e-9);
        // No neighbours across a break.
        let w = [f(0, 16_000), f(1, 16_000), f(2, 60_000), f(10, 60_000), f(11, 60_000), f(12, 60_000)];
        let fs: Vec<&FrameRec> = w.iter().collect();
        assert_eq!(of(&fs).stutters, 1, "frame 10's run has no 16 ms neighbours");
        assert!(!is_stutter(60_000, &mut [16_000]), "one neighbour is too few");
        assert!(is_stutter(14_000, &mut [5_000, 6_000, 7_000]), "2.3x and 8 ms over");
        assert!(!is_stutter(13_000, &mut [5_000, 6_000, 7_000]), "7 ms over is not enough");
    }

    #[test]
    fn a_step_back_in_the_frame_numbers_is_a_break() {
        // Two phases' lists end to end (an A/B side of two combinations): 4 s
        // of frames 1000.. at 10 ms, then 4 s of frames 0.. at 30 ms. No pair
        // and no window across the join; the same number twice is no pair.
        let mut v: Vec<FrameRec> = (1000..1400).map(|n| f(n, 10_000)).collect();
        v.extend((0..133).map(|n| f(n, 30_000)));
        v.push(f(132, 90_000));
        let fs: Vec<&FrameRec> = v.iter().collect();
        let x = of(&fs);
        assert_eq!(x.pairs, 399 + 132);
        assert_eq!(x.jump_p99_ms, 0.0, "the 20 ms step across the join is no pair");
        assert_eq!((x.best5_fps, x.worst5_fps), (0.0, 0.0), "{x:?}");
    }
}
