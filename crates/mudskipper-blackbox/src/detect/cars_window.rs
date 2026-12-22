//! Lane cars-2d (2026-12-18): what a loose window costs the landing.
//!
//! - `window_landing_cost` ([`landing_cost`]): game frames whose landing
//!   looked on the CPU for shader writes for long (`lane_cars_land_scan_us`
//!   over [`SCAN_MS`]) while loose windows were snapshotted for that look
//!   (`lane_cars_window_snap_bytes`): a window is read across the bus, and
//!   its compare held the relay's landing, so lists piled up in the air
//!   (MUD_SHADER_WRITES_SHARED=3 as cars-2c had it: 2.4 MB of windows a
//!   frame, 250 ms a frame of look, 3.7 fps; play-1797620544). Forwards into
//!   windows in the same frames (`lane_cars_window_forwards`) name the
//!   forwards as the cause. Holds let go by age, not by their writer's
//!   landing (`lane_cars_window_holds_expired`), are told too.

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, FrameRec, flags};

/// A landing look longer than this many ms a frame is long.
pub const SCAN_MS: u64 = 20;
/// So many such frames is a problem.
pub const PROBLEM_FRAMES: usize = 30;
/// Frames cited.
const WORST: usize = 8;

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::FrameUs) > 0
}

/// The detector.
pub fn landing_cost(view: &View<'_>) -> Vec<Verdict> {
    let g: Vec<&FrameRec> = view.frames.iter().filter(|f| game(f)).collect();
    let mut out = Vec::new();
    let slow: Vec<&&FrameRec> =
        g.iter().filter(|f| f.get(Col::CarsLandScanUs) > SCAN_MS * 1000 && f.get(Col::CarsWindowSnapBytes) > 0).collect();
    if !slow.is_empty() {
        let forwarded = slow.iter().filter(|f| f.get(Col::CarsWindowForwards) > 0).count();
        let scan: u64 = slow.iter().map(|f| f.get(Col::CarsLandScanUs)).sum();
        let snap: u64 = slow.iter().map(|f| f.get(Col::CarsWindowSnapBytes)).sum();
        let mut v = Verdict::new(
            if slow.len() >= PROBLEM_FRAMES { Severity::Problem } else { Severity::Warning },
            format!("the landing read loose windows on the CPU in {} game frames", slow.len()),
        );
        v.what = format!(
            "{} of {} game frames spent over {SCAN_MS} ms looking for shader writes on the CPU ({:.1} ms a frame on average) with loose windows \
             snapshotted for it ({:.2} MB a frame); {forwarded} of them forwarded into windows.",
            slow.len(),
            g.len(),
            scan as f64 / 1000.0 / slow.len() as f64,
            snap as f64 / (1 << 20) as f64 / slow.len() as f64,
        );
        v.cause = if forwarded * 2 >= slow.len() {
            "forwards into loose windows (MUD_SHADER_WRITES_SHARED=3) declared the windows written: each is snapshotted at the submission and \
             compared at the landing on the CPU, across the bus, and the relay's landing waits on it (lists pile up in the air). A window's \
             forward is to be held, not declared (lane cars-2d)"
                .into()
        } else {
            "shaders write through loose windows (declared written): their snapshots and the landing's compare read them on the CPU across \
             the bus"
                .into()
        };
        v.confidence = if forwarded * 2 >= slow.len() { 0.8 } else { 0.5 };
        v.frames = (slow.first().map_or(0, |f| f.frame()), slow.last().map_or(0, |f| f.frame()));
        let mut worst = slow.clone();
        worst.sort_by_key(|f| std::cmp::Reverse(f.get(Col::CarsLandScanUs)));
        for f in worst.into_iter().take(WORST) {
            v.steps.push(Step {
                us: f.time_us(),
                frame: f.frame(),
                text: format!(
                    "frame {}: landing look {:.1} ms, windows snapshotted {} KB, {} forwards into windows; {:.1} ms",
                    f.frame(),
                    f.get(Col::CarsLandScanUs) as f64 / 1000.0,
                    f.get(Col::CarsWindowSnapBytes) >> 10,
                    f.get(Col::CarsWindowForwards),
                    f.get(Col::FrameUs) as f64 / 1000.0
                ),
            });
        }
        v.steps.sort_by_key(|s| s.us);
        if let (Some(a), Some(b)) = (v.steps.first(), v.steps.last()) {
            v.us = (a.us, b.us);
        }
        v.next.push("The run log's \"shader writes looked for on the CPU\" and the landing line split the look by kind".into());
        v.key = "window_landing_cost".into();
        out.push(v);
    }
    let expired: u64 = g.iter().map(|f| f.get(Col::CarsWindowHoldsExpired)).sum();
    if expired > 0 {
        let landed: u64 = g.iter().map(|f| f.get(Col::CarsWindowHoldsLanded)).sum();
        let mut v = Verdict::new(Severity::Info, format!("{expired} window holds expired"));
        v.what = format!("{expired} forwards' holds on loose windows were let go after 16 frames, {landed} at their writer's landing.");
        v.cause = "the writer's range was not done with in a flight after the forward (its flight lost, or its range declared differently)".into();
        v.confidence = 0.4;
        v.key = "window_holds_expired".into();
        out.push(v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    fn frames(n: usize, scan_ms: u64, snap: u64, forwards: u64) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i as u64 + 1);
                f.set(Col::TimeUs, (i as u64 + 1) * 16_000);
                f.set(Col::FrameUs, 16_000);
                f.set(Col::CarsLandScanUs, scan_ms * 1000);
                f.set(Col::CarsWindowSnapBytes, snap);
                f.set(Col::CarsWindowForwards, forwards);
                f
            })
            .collect()
    }

    fn run(f: &[FrameRec]) -> Vec<Verdict> {
        landing_cost(&View { frames: f, events: &[], history: &[], source: Source::None, online: false })
    }

    #[test]
    fn windows_read_back_at_landing_are_blamed_on_their_forwards() {
        assert!(run(&frames(100, 1, 0, 120)).is_empty(), "held windows: a short look, nothing snapshotted");
        assert!(run(&frames(100, 250, 0, 120)).is_empty(), "a long look of title buffers' copies is not this");
        let v = run(&frames(100, 250, 2 << 20, 120));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Problem);
        assert!(v[0].what.starts_with("100 of 100 game frames"), "{}", v[0].what);
        assert!(v[0].cause.contains("MUD_SHADER_WRITES_SHARED=3"), "{}", v[0].cause);
        let v = run(&frames(10, 30, 4096, 0));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.starts_with("shaders write through loose windows"), "{}", v[0].cause);
    }

    #[test]
    fn expired_holds_are_told() {
        let mut f = frames(10, 1, 0, 5);
        f[3].set(Col::CarsWindowHoldsExpired, 2);
        f[4].set(Col::CarsWindowHoldsLanded, 7);
        let v = run(&f);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].key, "window_holds_expired");
        assert!(v[0].what.contains("7 at their writer's landing"), "{}", v[0].what);
    }
}
