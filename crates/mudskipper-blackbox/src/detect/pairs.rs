//! Lane s3-pair (2026-12-21): two of the title's frames in one of ours, on
//! every drive (`paired_frames`), and what `MUD_PAIR_FEED` did (`pair_feed`).
//!
//! A pair is a frame record of the world (our menu's frames left out) with
//! two or more of the title's presents (the column `title_presents`), the
//! next record holding none. In the city drives of 2026-12-21 (sessions
//! 1797827035, 1797831139, 1797831781) they were 1.3-2.4 % of the frames
//! and 18-27 % of the worst 1 %: ~39-45 ms, then ~17-20. The card was busy
//! only 23-25 ms in them and did its draws at less than its usual cost (1.7
//! against 2.4 ms per 1,000: the next frame's draws are counted in); the
//! line held one job of 8 ms or more (event 184, joined submissions) in
//! 65-100 % of them, long while its thread was off the processor. The twice
//! worse card per draw read from the recordings was our menu's frames,
//! which the recording does not mark. Event 490 (the GPU crate's `pairs`)
//! adds the longest job's time on the processor, the early present's lead
//! and, with `MUD_LINE_WAITS`, what kept the line off the processor.

use super::{Severity, Step, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{Col, EventKind, EventRec, FrameRec, flags};

/// Event 184: the frame's longest job on our line (`[longest_us, kind, ..]`).
const EVENT_LINE_LONG_JOB: u16 = 184;
/// A share of the worst 1 % frames that are pairs from which it warns.
pub const WARN_SHARE: f64 = 0.15;
/// And at least this many pairs.
pub const WARN_MIN: usize = 20;
/// Pairs cited.
const STEPS: usize = 8;
/// The groups of event 490's `waits`, in its order.
pub const WAIT_GROUPS: [&str; 4] = [
    "ready to run but not running",
    "waiting for our helpers, locks or events",
    "in D3D12's kernel calls",
    "in the address space's calls, kernel locks or page faults",
];

/// Whether the frame counts: the world's, not generated, not with our menu
/// open, with a time.
fn counted(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::FrameUs) > 0
}

/// What [`paired_frames`] says, as numbers. Pure.
#[derive(Debug, Default, PartialEq)]
pub struct Pairs {
    /// Counted frames, and of them pairs.
    pub frames: usize,
    pub pairs: usize,
    /// The worst 1 % (at or over the 99th percentile frame time), and of
    /// them pairs.
    pub worst: usize,
    pub worst_pairs: usize,
    /// Pairs a minute of counted frames.
    pub per_minute: f64,
    /// The pairs' mean frame and card (ms), and the card's ms per 1,000
    /// draws in them and in frames of one title present.
    pub frame_ms: f64,
    pub card_ms: f64,
    pub per_k_pairs: f64,
    pub per_k_single: f64,
}

/// The pairs among `frames` and the numbers. Pure.
pub fn count(frames: &[FrameRec]) -> (Pairs, Vec<&FrameRec>) {
    let g: Vec<&FrameRec> = frames.iter().filter(|f| counted(f)).collect();
    let pairs: Vec<&FrameRec> = g.iter().copied().filter(|f| f.get(Col::CpuC1) >= 2).collect();
    let mut p = Pairs { frames: g.len(), pairs: pairs.len(), ..Pairs::default() };
    if g.is_empty() || pairs.is_empty() {
        return (p, pairs);
    }
    let mut t: Vec<u64> = g.iter().map(|f| f.get(Col::FrameUs)).collect();
    t.sort_unstable();
    let threshold = t[((t.len() - 1) as f64 * 0.99).round() as usize];
    p.worst = g.iter().filter(|f| f.get(Col::FrameUs) >= threshold).count();
    p.worst_pairs = pairs.iter().filter(|f| f.get(Col::FrameUs) >= threshold).count();
    let minutes = t.iter().sum::<u64>() as f64 / 60e6;
    p.per_minute = if minutes > 0.0 { p.pairs as f64 / minutes } else { 0.0 };
    let mean = |s: &[&FrameRec], c: Col| s.iter().map(|f| f.get(c) as f64).sum::<f64>() / s.len().max(1) as f64;
    p.frame_ms = mean(&pairs, Col::FrameUs) / 1e3;
    p.card_ms = mean(&pairs, Col::CardUs) / 1e3;
    let per_k = |s: &[&FrameRec]| {
        let draws: f64 = s.iter().map(|f| f.get(Col::Draws) as f64).sum();
        if draws > 0.0 { s.iter().map(|f| f.get(Col::CardUs) as f64).sum::<f64>() / draws } else { 0.0 }
    };
    let single: Vec<&FrameRec> = g.iter().copied().filter(|f| f.get(Col::CpuC1) == 1).collect();
    p.per_k_pairs = per_k(&pairs);
    p.per_k_single = per_k(&single);
    (p, pairs)
}

/// One verdict on every drive with the title's presents counted: how many
/// pairs, their share of the worst 1 %, the card and the line in them.
pub fn paired_frames(view: &View<'_>) -> Vec<Verdict> {
    if !view.frames.iter().any(|f| f.get(Col::CpuC1) > 0) {
        return Vec::new();
    }
    let (p, pairs) = count(view.frames);
    if p.pairs == 0 {
        return Vec::new();
    }
    let at = |events: &[&'_ EventRec], frame: u64| -> Option<[u64; 4]> {
        events
            .iter()
            .find(|e| u64::from(e.frame) == frame || u64::from(e.frame) == frame + 1)
            .map(|e| e.p)
    };
    let long: Vec<&EventRec> = view.events.iter().filter(|e| e.kind == EVENT_LINE_LONG_JOB).collect();
    let ours: Vec<&EventRec> = view.events_of(EventKind::PairFrame).collect();
    let (mut with_long, mut longest) = (0usize, Vec::new());
    let (mut job_us, mut job_cpu_us, mut lead_us, mut with_event) = (0u64, 0u64, 0u64, 0usize);
    let mut waits = [0u64; 4];
    let mut steps = Vec::new();
    for f in &pairs {
        let job = at(&long, f.frame());
        if let Some(j) = job {
            with_long += 1;
            longest.push(j[0]);
        }
        let mine = at(&ours, f.frame());
        if let Some(e) = mine {
            let [wall, cpu] = unpack_u32x2(e[1]);
            job_us += wall;
            job_cpu_us += cpu;
            lead_us += unpack_u32x2(e[2])[0];
            for (w, v) in waits.iter_mut().zip(unpack_u16x4(e[3])) {
                *w += v * 100;
            }
            with_event += 1;
        }
        if steps.len() < STEPS && f.get(Col::FrameUs) >= 35_000 {
            steps.push(Step {
                us: f.get(Col::TimeUs),
                frame: f.frame(),
                text: format!(
                    "frame {}: {:.1} ms, card {:.1} ms, {} draws; the longest job on our line {}; a title present stood {:.1} ms in the line",
                    f.frame(),
                    f.get(Col::FrameUs) as f64 / 1e3,
                    f.get(Col::CardUs) as f64 / 1e3,
                    f.get(Col::Draws),
                    job.map_or("under 8 ms".to_owned(), |j| format!("{:.1} ms", j[0] as f64 / 1e3)),
                    f.get(Col::CpuG0) as f64 / 1e3,
                ),
            });
        }
    }
    longest.sort_unstable();
    let median_long = longest.get(longest.len() / 2).map_or(0.0, |&u| u as f64 / 1e3);
    let share = p.worst_pairs as f64 / p.worst.max(1) as f64;
    let severity = if share >= WARN_SHARE && p.pairs >= WARN_MIN { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "{} pairs of the title's frames in one of ours ({:.1} a minute): {} of the {} worst 1 % frames ({:.0} %)",
            p.pairs,
            p.per_minute,
            p.worst_pairs,
            p.worst,
            share * 100.0
        ),
    );
    let mut what = format!(
        "Frames of the world with two or more title presents, our menu's left out ({} frames counted): {:.1} ms on average, \
         the card {:.1} ms of it; the card {:.2} ms per 1,000 draws in them against {:.2} in frames of one present (the next \
         frame's draws are counted in, so above 1.5x would be the card's own); {} of them ({:.0} %) with a job of 8 ms or \
         more on our line, median {median_long:.1} ms.",
        p.frames,
        p.frame_ms,
        p.card_ms,
        p.per_k_pairs * 1e3,
        p.per_k_single * 1e3,
        with_long,
        100.0 * with_long as f64 / p.pairs as f64,
    );
    if with_event > 0 {
        let n = with_event as f64;
        what.push_str(&format!(
            " Event 490 on {with_event}: the longest job {:.1} ms, {:.0} % of it on the processor; the title let go {:.1} ms \
             before its present was sent (MUD_PRESENT_EARLY).",
            job_us as f64 / n / 1e3,
            100.0 * job_cpu_us as f64 / job_us.max(1) as f64,
            lead_us as f64 / n / 1e3,
        ));
        if waits.iter().any(|&w| w > 0) {
            let parts: Vec<String> =
                WAIT_GROUPS.iter().zip(waits).map(|(name, us)| format!("{name} {:.1}", us as f64 / n / 1e3)).collect();
            what.push_str(&format!(" The line's work in them off the processor (MUD_LINE_WAITS, ms a pair): {}.", parts.join(", ")));
        }
    }
    v.what = what;
    let card_own = p.per_k_single > 0.0 && p.per_k_pairs >= 1.5 * p.per_k_single;
    v.cause = if card_own {
        "the card did these frames' draws at 1.5x its usual cost or more: the card's own (its passes, new memory)".into()
    } else if with_long * 2 >= p.pairs {
        "one long job on our line (joined submissions) held the frame's present while the card stood; the early present let \
         the title present again meanwhile, so its next frame came right behind: the line's job, seen twice"
            .into()
    } else {
        "the title's presents bunched at our line without a long job of ours: its own pacing".into()
    };
    v.confidence = if with_event > 0 { 0.7 } else { 0.55 };
    if with_event == 0 || waits.iter().all(|&w| w == 0) {
        v.next.push("MUD_LINE_WAITS=1 (cheap): event 490 then says what kept the line's thread off the processor in each pair".into());
    }
    v.next.push("MUD_AB=45,MUD_PAIR_FEED: the card fed a submission at a time while it has little of ours queued".into());
    v.missing = if with_event == 0 {
        vec!["event 490 (pair_frame): sessions from lane s3-pair on".into()]
    } else {
        Vec::new()
    };
    if let (Some(a), Some(b)) = (pairs.first(), pairs.last()) {
        v.frames = (a.frame(), b.frame());
        v.us = (a.get(Col::TimeUs), b.get(Col::TimeUs));
    }
    v.steps = steps;
    v.key = "speed:paired_frames".into();
    vec![v]
}

/// One verdict where `MUD_PAIR_FEED` may have been on (event 491): the
/// submissions it sent without the parts behind them, by phase.
pub fn pair_feed(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PairFeed).collect();
    if events.is_empty() {
        return Vec::new();
    }
    // (on, off): looked, cuts, dry, frames.
    let mut by = [[0u64; 4]; 2];
    for e in &events {
        let phase = usize::from(e.aux & 1 == 0);
        for (s, v) in by[phase].iter_mut().zip(e.p) {
            *s += v;
        }
    }
    let [on, off] = by;
    let per = |n: u64, frames: u64| n as f64 / frames.max(1) as f64;
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "MUD_PAIR_FEED: {:.2} submissions a frame sent without the parts behind them ({:.2} with the card dry) over {} frames on",
            per(on[1], on[3]),
            per(on[2], on[3]),
            on[3]
        ),
    );
    v.what = format!(
        "On: {} parts looked at, {} sent at once (the card had under 2 submissions of ours queued), {} of them with nothing \
         of ours queued, over {} frames. Off phases: {} frames. Judge it by the frame-time lows and the pairs (paired_frames) \
         of the phases, not by this count.",
        on[0], on[1], on[2], on[3], off[3]
    );
    v.cause = "the card nearly dry while the line prepared parts joined: each such part goes as soon as it is ready".into();
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.key = "speed:pair_feed".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn frame(n: u64, ms: u64, card_ms: u64, draws: u64, presents: u64, menu: bool) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::TimeUs, n * 25_000);
        f.set(Col::FrameUs, ms * 1000);
        f.set(Col::CardUs, card_ms * 1000);
        f.set(Col::Draws, draws);
        f.set(Col::CpuC1, presents);
        if menu {
            f.set(Col::Flags, flags::OUR_MENU);
        }
        f
    }

    fn ev(kind: u16, frame: u32, p: [u64; 4], aux: u16) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 25_000, frame, kind, aux, p, ..Default::default() }
    }

    fn view<'a>(frames: &'a [FrameRec], events: &'a [EventRec]) -> View<'a> {
        View { frames, events, history: &[], source: Source::None, online: false }
    }

    /// 400 frames of 25 ms; every 20th a pair of 45 ms (card 23, 14,000
    /// draws), the next 18 ms with few draws; menu frames with card spikes.
    fn drive() -> Vec<FrameRec> {
        (0..400)
            .map(|n| match n % 20 {
                0 => frame(n, 45, 23, 14_000, 2, false),
                1 => frame(n, 18, 18, 1_500, 0, false),
                _ if n >= 380 => frame(n, 160, 155, 25_000, 2, true),
                _ => frame(n, 25, 21, 9_000, 1, false),
            })
            .collect()
    }

    #[test]
    fn pairs_leave_our_menu_out_and_compare_the_card_per_draw() {
        let f = drive();
        let (p, pairs) = count(&f);
        assert_eq!(p.pairs, 20, "the menu's frames are not pairs");
        assert_eq!(pairs.len(), 20);
        assert_eq!(p.frames, 400 - 18);
        assert!(p.worst_pairs >= 1 && p.worst_pairs == p.worst, "{p:?}");
        assert!((p.frame_ms - 45.0).abs() < 1e-9);
        assert!(p.per_k_pairs < p.per_k_single, "{p:?}");
    }

    #[test]
    fn the_verdict_names_the_line_with_long_jobs_and_says_the_waits() {
        let f = drive();
        let mut e: Vec<EventRec> = (0..400u32).step_by(20).map(|n| ev(EVENT_LINE_LONG_JOB, n, [21_000, 1, 1, 21_000], 0)).collect();
        e.push(ev(
            EventKind::PairFrame as u16,
            0,
            [pack_u32x2(45_000, 23_000), pack_u32x2(21_000, 7_000), pack_u32x2(13_000, 30_000), pack_u16x4(40, 60, 0, 30)],
            2,
        ));
        let v = paired_frames(&view(&f, &e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("long job"), "{}", v[0].cause);
        assert!(v[0].what.contains("33 % of it on the processor"), "{}", v[0].what);
        assert!(v[0].what.contains("ready to run but not running 4.0"), "{}", v[0].what);
        assert!(!v[0].next.iter().any(|n| n.starts_with("MUD_LINE_WAITS")));
        // Without the title's presents recorded: nothing.
        let mut none = drive();
        for x in &mut none {
            x.set(Col::CpuC1, 0);
        }
        assert!(paired_frames(&view(&none, &[])).is_empty());
    }

    #[test]
    fn the_feed_is_told_by_phase() {
        let e = [
            ev(EventKind::PairFeed as u16, 40, [100, 30, 10, 40], 1),
            ev(EventKind::PairFeed as u16, 80, [0, 0, 0, 40], 0),
            ev(EventKind::PairFeed as u16, 120, [60, 10, 2, 40], 1),
        ];
        let v = pair_feed(&view(&[], &e));
        assert_eq!(v.len(), 1);
        assert!(v[0].title.contains("0.50 submissions a frame"), "{}", v[0].title);
        assert!(v[0].what.contains("Off phases: 40 frames"), "{}", v[0].what);
        assert!(pair_feed(&view(&[], &[])).is_empty());
    }
}
