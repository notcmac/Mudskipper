//! `window_moves_hitch` (lane mem-4a7, 2026-12-19): the hitches that come
//! with windows of title memory left in the PC's memory (event 20) and with
//! falls of the card's budget (event 8), and what making those windows'
//! buffers cost the threads that asked (event 142).
//!
//! In the drives of 2026-12-18/19 about 245 of 847 driving hitches fell
//! within 60 frames of such a move or a budget change (moves 34 times more
//! often near a hitch than elsewhere); those hitches stood some 22 ms more at
//! the title's lists than the frames before, while each window's buffer made
//! on a list's translator took `MakeResident` and the mapping's wait (1.3 ms
//! on the mean, 21.6 ms at most, in bursts of up to 149 a second).
//! `MUD_PC_WINDOW_BLOCKS` places them in blocks made resident once (event 142
//! `placed`), `MUD_BUDGET_GLIDE` brings the lines down over a moment (event
//! 143): with them the costs near hitches fall to the placing's, and the
//! hitches near moves to the frames' own rate.

use super::{Severity, Step, Verdict, View, hitch};
use crate::schema::{EventKind, EventRec, FrameRec};

/// Event 142: `[bytes, us, placed, switch]`.
pub const EVENT_MOVE_COST: u16 = 142;
/// Event 143: `[before, floor, given, rate]`.
pub const EVENT_GLIDE: u16 = 143;
/// Frames before a hitch a move or a budget change counts in.
pub const NEAR_FRAMES: u64 = 60;
/// Frames before a hitch whose moves' cost counts as the hitch's.
pub const COST_FRAMES: u64 = 3;
/// A hitch's moves' cost on the asking threads from which it is named (µs).
pub const COST_WORTH_US: u64 = 4_000;
/// Hitches near moves from which the verdict is a warning (with the cost).
pub const WARN_HITCHES: usize = 10;
/// Steps cited.
const STEPS: usize = 8;

/// Whether one of `frames_of` (sorted) lies in `[frame - before, frame]`.
fn near(frames_of: &[u64], frame: u64, before: u64) -> bool {
    let a = frames_of.partition_point(|&f| f < frame.saturating_sub(before));
    frames_of.get(a).is_some_and(|&f| f <= frame)
}

/// The sorted frames of the events of `kind`.
fn frames_of(events: &[EventRec], kind: u16) -> Vec<u64> {
    let mut v: Vec<u64> = events.iter().filter(|e| e.kind == kind).map(|e| u64::from(e.frame)).collect();
    v.sort_unstable();
    v
}

/// The share of `frames` (by number) within [`NEAR_FRAMES`] after one of
/// `marks`.
fn share_near(frames: &[FrameRec], marks: &[u64]) -> f64 {
    if frames.is_empty() {
        return 0.0;
    }
    let n = frames.iter().filter(|f| near(marks, f.frame(), NEAR_FRAMES)).count();
    n as f64 / frames.len() as f64
}

/// The detector.
pub fn window_moves_hitch(view: &View<'_>) -> Vec<Verdict> {
    let moves = frames_of(view.events, EventKind::WindowToBus as u16);
    let budgets = frames_of(view.events, EventKind::BudgetChange as u16);
    if moves.is_empty() && budgets.len() <= 1 {
        return Vec::new();
    }
    let costs: Vec<&EventRec> = view.events.iter().filter(|e| e.kind == EVENT_MOVE_COST).collect();
    let glides = view.events.iter().filter(|e| e.kind == EVENT_GLIDE).count();
    let hitches = hitch::find(view.frames);
    let mut near_move = 0usize;
    let mut near_budget = 0usize;
    let mut costly = 0usize;
    let mut steps = Vec::new();
    for &(i, typical) in &hitches {
        let f = &view.frames[i];
        let frame = f.frame();
        let by_move = near(&moves, frame, NEAR_FRAMES);
        let by_budget = near(&budgets, frame, NEAR_FRAMES);
        near_move += usize::from(by_move);
        near_budget += usize::from(by_budget);
        let (n, us, placed) = costs
            .iter()
            .filter(|e| u64::from(e.frame) <= frame && u64::from(e.frame) + COST_FRAMES >= frame)
            .fold((0u64, 0u64, 0u64), |(n, us, p), e| (n + 1, us + e.p[1], p + e.p[2]));
        if us >= COST_WORTH_US {
            costly += 1;
        }
        if (by_move || by_budget) && steps.len() < STEPS {
            steps.push(Step {
                us: f.time_us(),
                frame,
                text: format!(
                    "frame {frame}: {:.1} ms (typical {:.1}); {}{}; windows' buffers in the {COST_FRAMES} frames before: {n} ({placed} placed) {:.1} ms on the asking threads",
                    f.get(crate::schema::Col::FrameUs) as f64 / 1e3,
                    typical as f64 / 1e3,
                    if by_move { "a window moved to the PC's memory" } else { "" },
                    if by_budget { if by_move { ", a budget change" } else { "a budget change" } } else { "" },
                    us as f64 / 1e3
                ),
            });
        }
    }
    let all_near = share_near(view.frames, &moves);
    let hitch_near = if hitches.is_empty() { 0.0 } else { near_move as f64 / hitches.len() as f64 };
    let times = if all_near > 0.0 { hitch_near / all_near } else { 0.0 };
    let (n, us, longest, placed) = costs.iter().fold((0u64, 0u64, 0u64, 0u64), |(n, us, l, p), e| (n + 1, us + e.p[1], l.max(e.p[1]), p + e.p[2]));
    let unplaced_us: u64 = costs.iter().filter(|e| e.p[2] == 0).map(|e| e.p[1]).sum();
    let warn = near_move >= WARN_HITCHES && (costly > 0 || unplaced_us >= 100_000);
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "{near_move} of {} hitches within {NEAR_FRAMES} frames of a window moved to the PC's memory ({times:.1}x the frames' rate), {near_budget} of a budget change; {costly} with 4 ms or more of windows' buffers made on the asking threads",
            hitches.len()
        ),
    );
    v.what = format!(
        "Windows moved to the PC's memory {} times, budget changes {}; their buffers' cost noted {n} times, {:.1} ms in all ({:.1} ms not placed), the longest {:.1} ms, {placed} placed in blocks (MUD_PC_WINDOW_BLOCKS); glides of the lines (MUD_BUDGET_GLIDE) {glides}.",
        moves.len(),
        budgets.len(),
        us as f64 / 1e3,
        unplaced_us as f64 / 1e3,
        longest as f64 / 1e3
    );
    v.cause = if costly > 0 {
        "each window left in the PC's memory had its buffer made, made resident and its mapping waited for on the list's translator that asked: in a burst the lists come late".into()
    } else if near_move > 0 {
        "the moves come with the hitches but cost the asking threads little: look at the card reading them over the bus (bus_window_read_bytes) and at the budget's falls".into()
    } else {
        "no hitch near the moves".into()
    };
    let on = |s: &str| view.switch(s).is_some_and(|v| !crate::says_off(&v));
    if !on("MUD_PC_WINDOW_BLOCKS") && unplaced_us > 0 {
        v.next.push("Try MUD_PC_WINDOW_BLOCKS=1 (windows left in the PC's memory placed in blocks made resident once)".into());
    }
    if !on("MUD_BUDGET_GLIDE") && near_budget > 0 {
        v.next.push("Try MUD_BUDGET_GLIDE=1 (the lines come down to a lower budget over a moment, not in one look)".into());
    }
    v.confidence = if warn { 0.6 } else { 0.8 };
    if let (Some(a), Some(b)) = (view.frames.first(), view.frames.last()) {
        v.frames = (a.frame(), b.frame());
        v.us = (a.time_us(), b.time_us());
    }
    v.steps = steps;
    v.key = "memory:window_moves_hitch".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::schema::Col;

    fn view<'a>(f: &'a [FrameRec], e: &'a [EventRec]) -> View<'a> {
        View { frames: f, events: e, history: &[], source: Source::None, online: false }
    }

    fn frames(n: u64, slow: &[u64]) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i);
                f.set(Col::TimeUs, (i + 1) * 20_000);
                f.set(Col::FrameUs, if slow.contains(&i) { 90_000 } else { 20_000 });
                f.set(Col::Draws, 3_000);
                f
            })
            .collect()
    }

    fn ev(id: u64, frame: u32, kind: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: u64::from(frame) * 20_000, frame, kind, aux: 0, text: 0, thread: 1, p }
    }

    #[test]
    fn nothing_without_moves_or_budget_changes() {
        assert!(window_moves_hitch(&view(&frames(100, &[50]), &[])).is_empty());
    }

    /// Hitches right after costly moves: a warning, the switch named.
    #[test]
    fn hitches_after_costly_moves_warn() {
        let slow: Vec<u64> = (0..12).map(|k| 200 + k * 100).collect();
        let f = frames(1_500, &slow);
        let mut e = Vec::new();
        for (k, &s) in slow.iter().enumerate() {
            let id = k as u64 * 2;
            e.push(ev(id, s as u32 - 1, EventKind::WindowToBus as u16, [4 << 20, 0, 0, 0]));
            e.push(ev(id + 1, s as u32 - 1, EVENT_MOVE_COST, [4 << 20, 9_000, 0, 0]));
        }
        let v = window_moves_hitch(&view(&f, &e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning), "{}", v[0].title);
        assert!(v[0].title.starts_with("12 of 12 hitches"), "{}", v[0].title);
        assert!(v[0].title.contains("12 with 4 ms or more"), "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_PC_WINDOW_BLOCKS=1")));
        assert!(v[0].what.contains("108.0 ms not placed"), "{}", v[0].what);
    }

    /// The same moves placed in blocks: cheap, so the hitches are not named
    /// on them, and nothing more to try.
    #[test]
    fn placed_moves_cost_nothing_and_say_so() {
        let f = frames(1_500, &[]);
        let e: Vec<EventRec> = (0..20u32)
            .flat_map(|k| {
                [
                    ev(u64::from(k) * 2, 100 + k * 50, EventKind::WindowToBus as u16, [4 << 20, 0, 0, 0]),
                    ev(u64::from(k) * 2 + 1, 100 + k * 50, EVENT_MOVE_COST, [4 << 20, 40, 1, 1]),
                ]
            })
            .collect();
        let v = window_moves_hitch(&view(&f, &e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("0 of 0 hitches"), "{}", v[0].title);
        assert!(v[0].what.contains("20 placed in blocks"), "{}", v[0].what);
        assert!(v[0].next.is_empty(), "{:?}", v[0].next);
    }

    #[test]
    fn near_looks_back_only() {
        assert!(near(&[10, 50], 60, 10));
        assert!(near(&[10, 50], 50, 0));
        assert!(!near(&[10, 50], 49, 30));
        assert!(near(&[10], 49, 39));
        assert!(!near(&[70], 60, 60));
        assert!(!near(&[], 60, 60));
    }
}
