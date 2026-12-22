//! `hot_windows_on_bus` (stage 4a P2, 2026-12-18): windows of title memory
//! read nearly every frame (hot: 16 of the last 32 frames) while they stand
//! in the PC's memory, so the card reads them across the bus each frame
//! (the 12-17 collapse to 7 fps). From the memory lane's window columns
//! (`lane_mem_win_hot_bus_reads`, `lane_mem_win_back_bytes`) and
//! `bus_window_read_bytes`. Goal: no hot reads, bus reads at most
//! [`BUS_MB_A_FRAME`] a frame.

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, FrameRec, flags};

/// Bus reads of windows a frame over this many MB are many.
pub const BUS_MB_A_FRAME: u64 = 50;
/// So many game frames with hot reads, or with many bus reads, is a problem.
pub const PROBLEM_FRAMES: usize = 60;
/// Frames cited.
const WORST: usize = 8;

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::FrameUs) > 0
}

/// The detector.
pub fn hot_windows_on_bus(view: &View<'_>) -> Vec<Verdict> {
    let g: Vec<&FrameRec> = view.frames.iter().filter(|f| game(f)).collect();
    let hot: Vec<&&FrameRec> = g.iter().filter(|f| f.get(Col::MemWinHotBusReads) > 0).collect();
    let many: Vec<&&FrameRec> = g.iter().filter(|f| f.get(Col::BusWindowReadBytes) > BUS_MB_A_FRAME << 20).collect();
    if hot.is_empty() && many.is_empty() {
        return Vec::new();
    }
    let back: u64 = g.iter().map(|f| f.get(Col::MemWinBackBytes)).sum();
    let bus: u64 = g.iter().map(|f| f.get(Col::BusWindowReadBytes)).sum();
    let worst_bus = g.iter().map(|f| f.get(Col::BusWindowReadBytes)).max().unwrap_or(0);
    let problem = hot.len() >= PROBLEM_FRAMES || many.len() >= PROBLEM_FRAMES;
    let mut v = Verdict::new(
        if problem { Severity::Problem } else { Severity::Warning },
        format!("hot windows in the PC's memory in {} game frames", hot.len()),
    );
    v.what = format!(
        "{} of {} game frames read hot windows across the bus, {} read over {BUS_MB_A_FRAME} MB of windows there (the most {} MB, {} MB in all); {} MB of windows moved back onto the card.",
        hot.len(),
        g.len(),
        many.len(),
        worst_bus >> 20,
        bus >> 20,
        back >> 20
    );
    v.cause = "windows read every frame were made, or left, in the PC's memory at the windows' line (MUD_WINDOWS_HOT_GUARD, MUD_WINDOWS_HOT_BACK)".into();
    v.confidence = 0.6;
    let first = hot.first().or(many.first()).map_or(0, |f| f.frame());
    let last = hot.last().or(many.last()).map_or(0, |f| f.frame());
    v.frames = (first, last);
    let mut worst: Vec<&&FrameRec> = g.iter().filter(|f| f.get(Col::MemWinHotBusReads) > 0 || f.get(Col::BusWindowReadBytes) > 0).collect();
    worst.sort_by_key(|f| std::cmp::Reverse(f.get(Col::BusWindowReadBytes)));
    for f in worst.into_iter().take(WORST) {
        v.steps.push(Step {
            us: f.time_us(),
            frame: f.frame(),
            text: format!(
                "frame {}: {} hot window reads, {} MB of windows read across the bus; {:.1} ms",
                f.frame(),
                f.get(Col::MemWinHotBusReads),
                f.get(Col::BusWindowReadBytes) >> 20,
                f.get(Col::FrameUs) as f64 / 1000.0
            ),
        });
    }
    v.steps.sort_by_key(|s| s.us);
    if let (Some(a), Some(b)) = (v.steps.first(), v.steps.last()) {
        v.us = (a.us, b.us);
    }
    v.next.push("Events 152/153 give each window left in the PC's memory or moved back with its heat; the card's memory line has the hot windows' totals".into());
    v.key = "hot_windows_on_bus".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    fn frames(hot: &[u64], bus_mb: u64) -> Vec<FrameRec> {
        hot.iter()
            .enumerate()
            .map(|(i, h)| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i as u64 + 1);
                f.set(Col::TimeUs, (i as u64 + 1) * 16_000);
                f.set(Col::FrameUs, 16_000);
                f.set(Col::MemWinHotBusReads, *h);
                f.set(Col::BusWindowReadBytes, if *h > 0 { bus_mb << 20 } else { 0 });
                f
            })
            .collect()
    }

    fn run(f: &[FrameRec]) -> Vec<Verdict> {
        hot_windows_on_bus(&View { frames: f, events: &[], history: &[], source: Source::None, online: false })
    }

    #[test]
    fn hot_windows_on_the_bus_for_long_are_a_problem() {
        assert!(run(&frames(&[0; 300], 0)).is_empty());
        let mut h = vec![0u64; 300];
        for x in &mut h[100..110] {
            *x = 3;
        }
        let v = run(&frames(&h, 10));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.starts_with("10 of 300 game frames"), "{}", v[0].what);
        for x in &mut h[100..200] {
            *x = 3;
        }
        let v = run(&frames(&h, 80));
        assert_eq!(v[0].severity, Severity::Problem);
        assert!(v[0].what.contains("100 read over 50 MB"), "{}", v[0].what);
    }
}
