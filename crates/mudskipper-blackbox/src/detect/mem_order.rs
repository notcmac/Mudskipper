//! `cold_kept_hot_out` (rewrite Phase G item 1, 2026-12-19): windows of title
//! memory read nearly every frame (hot: 16 of the last 32 frames, event 152's
//! `heat`) sent to the PC's memory while texture copies (cold by comparison:
//! the drain lets them go and they come back from title memory) stayed on
//! the card: the inverted priority of the drive play-1797722252 (342
//! windows on the bus, up to 218 MB a frame, with 6.7 GB of texture copies on
//! the card). With the residency order (`MUD_RESIDENCY_ORDER`, the GPU
//! crate's `vram::order`) no hot window should go there while the card has
//! room under its windows' line: one that does is a problem.
//!
//! Also the order's own account: its drains (event 145: what went, the
//! hottest victim's idle time, the classes) and the windows it kept on the
//! card that the line of before would have left out (event 146).

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, EventRec, FrameRec};

/// Event codes read (memory lane).
pub const WINDOW_TO_BUS_HEAT: u16 = 152;
pub const ORDER_DRAIN: u16 = 145;
pub const ORDER_WINDOW_KEPT: u16 = 146;
pub const ORDER_LINES: u16 = 147;
/// A window read in this many of the last 32 frames is hot (the GPU crate's
/// `HOT_FRAMES`).
pub const HOT: u64 = 16;
/// So many hot windows sent to the bus without the order is a problem.
pub const PROBLEM_WINDOWS: usize = 32;
/// Windows cited.
const WORST: usize = 8;

/// The texture copies on the card at the frame record nearest `us`.
fn copies_at(frames: &[FrameRec], us: u64) -> u64 {
    let i = frames.partition_point(|f| f.time_us() < us);
    frames.get(i).or_else(|| frames.last()).map_or(0, |f| f.get(Col::VramOwnTitleTextures))
}

/// The detector: a verdict when hot windows went to the bus (a problem with
/// the order on, or for many without it), else with the order on an info
/// line with its drains and the windows it kept.
pub fn cold_kept_hot_out(view: &View<'_>) -> Vec<Verdict> {
    let order_on = view.events.iter().any(|e| (ORDER_DRAIN..=ORDER_LINES).contains(&e.kind))
        || view.switch("MUD_RESIDENCY_ORDER").is_some_and(|v| v.trim() == "1");
    let hot: Vec<&EventRec> = view.events.iter().filter(|e| e.kind == WINDOW_TO_BUS_HEAT && e.p[2] >= HOT).collect();
    let drains: Vec<&EventRec> = view.events.iter().filter(|e| e.kind == ORDER_DRAIN).collect();
    let kept: Vec<&EventRec> = view.events.iter().filter(|e| e.kind == ORDER_WINDOW_KEPT).collect();
    let mb = |b: u64| b >> 20;
    let drained: u64 = drains.iter().map(|e| e.p[1]).sum();
    let hottest = drains.iter().map(|e| e.p[2]).min();
    let kept_bytes: u64 = kept.iter().map(|e| e.p[0]).sum();
    let order_text = format!(
        "The residency order {}: {} drains let go of {} MB of texture copies, coldest first (the hottest victim unused {}); {} \
         windows ({} MB) kept on the card that the windows' line of before would have left in the PC's memory.",
        if order_on { "on" } else { "off" },
        drains.len(),
        mb(drained),
        hottest.map_or("-".to_owned(), |t| format!("{:.1} s", t as f64 / 10.0)),
        kept.len(),
        mb(kept_bytes),
    );
    if hot.is_empty() {
        if !order_on {
            return Vec::new();
        }
        let mut v = Verdict::new(Severity::Info, "residency order: no hot window went to the PC's memory".to_owned());
        v.what = order_text;
        v.cause = "the order keeps windows (the hot class) on the card up to 86 % of the floor and lets cold copies go first".into();
        v.confidence = 0.7;
        v.key = "cold_kept_hot_out".into();
        return vec![v];
    }
    let bytes: u64 = hot.iter().map(|e| e.p[1]).sum();
    let copies: Vec<u64> = hot.iter().map(|e| copies_at(view.frames, e.us)).collect();
    let most_copies = copies.iter().copied().max().unwrap_or(0);
    let severity = if order_on || hot.len() >= PROBLEM_WINDOWS { Severity::Problem } else { Severity::Warning };
    let mut v = Verdict::new(severity, format!("{} hot windows sent to the PC's memory while texture copies stayed on the card", hot.len()));
    v.what = format!(
        "{} windows read in {HOT} or more of the last 32 frames ({} MB) were left in the PC's memory (event 152), with up to {} MB \
         of texture copies on the card at the time. {order_text}",
        hot.len(),
        mb(bytes),
        mb(most_copies),
    );
    v.cause = if order_on {
        "the order let a hot window go to the bus: the card was past its windows' line (86 % of the floor) or the windows' \
         most; read the order's line and event 147 for the lines"
            .into()
    } else {
        "inverted priority: new textures are admitted up to 93 % of the budget, windows only up to 80-85 %, and the drain lets \
         go only of what nothing holds"
            .into()
    };
    v.confidence = 0.6;
    v.frames = (hot.first().map_or(0, |e| u64::from(e.frame)), hot.last().map_or(0, |e| u64::from(e.frame)));
    v.us = (hot.first().map_or(0, |e| e.us), hot.last().map_or(0, |e| e.us));
    let mut worst: Vec<(&&EventRec, u64)> = hot.iter().zip(copies).collect();
    worst.sort_by_key(|(e, _)| std::cmp::Reverse(e.p[1]));
    for (e, c) in worst.into_iter().take(WORST) {
        v.steps.push(Step {
            us: e.us,
            frame: u64::from(e.frame),
            text: format!("window {:#x} of {} KiB, heat {} of 32, {} MB of texture copies on the card", e.p[0], e.p[1] >> 10, e.p[2], mb(c)),
        });
    }
    v.steps.sort_by_key(|s| s.us);
    if !order_on {
        v.next.push("A/B MUD_RESIDENCY_ORDER=1 (one order by heat: windows kept, cold copies let go first)".into());
    }
    v.key = "cold_kept_hot_out".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    fn frames(n: u64) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i + 1);
                f.set(Col::TimeUs, (i + 1) * 16_000);
                f.set(Col::FrameUs, 16_000);
                f.set(Col::VramOwnTitleTextures, 6_700 << 20);
                f
            })
            .collect()
    }

    fn event(kind: u16, us: u64, p: [u64; 4]) -> EventRec {
        EventRec { id: 0, us, frame: (us / 16_000) as u32, kind, aux: 0, text: 0, thread: 0, p }
    }

    fn run(f: &[FrameRec], e: &[EventRec]) -> Vec<Verdict> {
        cold_kept_hot_out(&View { frames: f, events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn nothing_without_hot_windows_or_the_order() {
        let e = [event(WINDOW_TO_BUS_HEAT, 32_000, [0x1000, 4 << 20, 3, 0])];
        assert!(run(&frames(100), &e).is_empty(), "a cold window is no matter here");
    }

    #[test]
    fn hot_windows_out_with_copies_kept_are_named() {
        let e: Vec<EventRec> = (0..40).map(|i| event(WINDOW_TO_BUS_HEAT, 32_000 + i * 16_000, [0x1000 * i, 4 << 20, 20, 0])).collect();
        let v = run(&frames(100), &e);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Problem, "40 of them without the order");
        assert!(v[0].what.contains("up to 6700 MB of texture copies"), "{}", v[0].what);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_RESIDENCY_ORDER=1")));
        let few = run(&frames(100), &e[..3]);
        assert_eq!(few[0].severity, Severity::Warning);
        // With the order on, one is a problem.
        let lines = event(ORDER_LINES, 16_000, [12_000 << 20, 17_300 << 20, 18_790 << 20, 21_851 << 20]);
        let on = run(&frames(100), &[lines, event(WINDOW_TO_BUS_HEAT, 32_000, [0, 4 << 20, 20, 0])]);
        assert_eq!(on[0].severity, Severity::Problem);
        assert!(on[0].cause.starts_with("the order let a hot window go"), "{}", on[0].cause);
    }

    #[test]
    fn the_order_on_and_clean_is_an_info_line_with_its_account() {
        let e = [
            event(ORDER_DRAIN, 20_000, [30, 120 << 20, 450, 12_000 << 20]),
            event(ORDER_DRAIN, 40_000, [10, 40 << 20, 320, 12_000 << 20]),
            event(ORDER_WINDOW_KEPT, 50_000, [4 << 20, 18_000 << 20, 17_480 << 20, 18_790 << 20]),
        ];
        let v = run(&frames(100), &e);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("2 drains let go of 160 MB"), "{}", v[0].what);
        assert!(v[0].what.contains("unused 32.0 s") && v[0].what.contains("1 windows (4 MB) kept"), "{}", v[0].what);
    }
}
