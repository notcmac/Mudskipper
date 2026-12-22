//! The CPU lane's second part (plan stage 7, lane cpu-7b, 2026-12-18): the
//! draws whose direct table entries were left whole (`MUD_PREPARE_SLIM`,
//! `lane_cpu_slim_*`; a stale checked hit is a problem: the slim way would
//! have been wrong), and the refreshes made ahead of the lists span by span
//! (`lane_cpu_ahead_*`: the threads' sum against the line's wall,
//! `line_refresh_ahead_us`, and the longest span). Event 182: the first
//! stale hit.

use super::{Severity, Verdict, View};
use crate::schema::{Col, FrameRec, flags};

/// The first stale hit of `MUD_PREPARE_SLIM=2`.
pub const EVENT_SLIM_STALE: u16 = 182;

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::FrameUs) > 0
}

fn sum(frames: &[&FrameRec], col: Col) -> u64 {
    frames.iter().map(|f| f.get(col)).sum()
}

/// `MUD_PREPARE_SLIM`: a problem if a checked hit went otherwise; else an
/// info line with how many draws and entries were left whole.
pub fn prepare_slim(view: &View<'_>) -> Vec<Verdict> {
    let g: Vec<&FrameRec> = view.frames.iter().filter(|f| game(f)).collect();
    let (Some(first), Some(last)) = (g.first(), g.last()) else {
        return Vec::new();
    };
    let [draws, entries, missed, stale] =
        [Col::CpuSlimDraws, Col::CpuSlimEntries, Col::CpuSlimMissed, Col::CpuSlimStale].map(|c| sum(&g, c));
    if draws + missed + stale == 0 {
        return Vec::new();
    }
    let n = g.len() as f64;
    let mut v = if stale > 0 {
        Verdict::new(
            Severity::Problem,
            format!("MUD_PREPARE_SLIM: {stale} draws' kept table entries went otherwise through the full way"),
        )
    } else {
        Verdict::new(
            Severity::Info,
            format!("MUD_PREPARE_SLIM left {:.0} draws' table entries whole a frame", draws as f64 / n),
        )
    };
    v.what = format!(
        "Game frames {}: {:.0} draws a frame left whole ({:.0} entries), {:.1} draws a frame whose kept plan no longer held, {stale} stale checked hits; \
         line {:.2} ms, frame {:.1} ms.",
        g.len(),
        draws as f64 / n,
        entries as f64 / n,
        missed as f64 / n,
        sum(&g, Col::LineWorkUs) as f64 / n / 1000.0,
        sum(&g, Col::FrameUs) as f64 / n / 1000.0,
    );
    if stale > 0 {
        v.cause = "a draw's direct entries were kept as gone through quickly, but the full way did work on them: something they depend on is not in the plan's key".into();
        v.next.push("Run with MUD_PREPARE_SLIM=0 and report the event 182 note; take it off the default (on since 2026-12-19) until fixed".into());
        v.confidence = 0.9;
    } else {
        v.cause = "most draws of a list bind what the draw before bound".into();
        v.confidence = 0.8;
    }
    v.frames = (first.frame(), last.frame());
    v.us = (first.time_us(), last.time_us());
    v.events = view.events.iter().filter(|e| e.kind == EVENT_SLIM_STALE).map(|e| e.id).take(4).collect();
    v.key = "prepare_slim".into();
    vec![v]
}

/// A tail of the refreshes ahead is worth a warning: the wall above this
/// share of the threads' sum spread over the threads it could have used,
/// with the wall at least this many µs a frame.
pub const TAIL_WALL_US: f64 = 1_500.0;
/// The longest span at least this share of the wall.
pub const TAIL_SHARE: f64 = 0.5;

/// The refreshes ahead span by span: an info line, and a warning where one
/// span is most of the wall (a tail the other threads stood beside).
pub fn refresh_ahead(view: &View<'_>) -> Vec<Verdict> {
    let g: Vec<&FrameRec> = view.frames.iter().filter(|f| game(f) && f.get(Col::CpuAheadSpans) > 0).collect();
    let (Some(first), Some(last)) = (g.first(), g.last()) else {
        return Vec::new();
    };
    let n = g.len() as f64;
    let [spans, worked, summed, wall] =
        [Col::CpuAheadSpans, Col::CpuAheadWorked, Col::CpuAheadSumUs, Col::CpuU3].map(|c| sum(&g, c) as f64 / n);
    let longest = g.iter().map(|f| f.get(Col::CpuAheadLongestUs)).sum::<u64>() as f64 / n;
    let tail = wall >= TAIL_WALL_US && longest >= TAIL_SHARE * wall;
    let mut v = Verdict::new(
        if tail { Severity::Warning } else { Severity::Info },
        if tail {
            format!("one refresh ahead is most of the line's {:.1} ms a frame of them: a tail", wall / 1000.0)
        } else {
            format!("refreshes ahead: {spans:.0} spans a frame, {:.1} ms on the line", wall / 1000.0)
        },
    );
    v.what = format!(
        "Game frames {}: {spans:.0} spans a frame refreshed ahead, {worked:.0} not said unchanged at once; the threads' sum {:.2} ms, \
         the line's wall {:.2} ms, the longest span {:.2} ms on the mean.",
        g.len(),
        summed / 1000.0,
        wall / 1000.0,
        longest / 1000.0,
    );
    v.cause = if tail {
        "the threads took the spans in the steps' order and a long copy came late: the others stood beside it".into()
    } else {
        "copies the submission's shaders write, brought up to date before its steps".into()
    };
    let longest_first = view.switch("MUD_AHEAD_LONGEST_FIRST").is_some_and(|s| !matches!(s.trim(), "" | "0" | "off"));
    if tail && !longest_first {
        v.next.push("A/B MUD_AHEAD_LONGEST_FIRST=1 (MUD_AB can pick it): the longest spans go to the threads first".into());
    }
    v.confidence = if tail { 0.7 } else { 0.85 };
    v.frames = (first.frame(), last.frame());
    v.us = (first.time_us(), last.time_us());
    v.key = "refresh_ahead".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    fn frames(n: usize, each: impl Fn(usize, &mut FrameRec)) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i as u64 + 1);
                f.set(Col::TimeUs, (i as u64 + 1) * 25_000);
                f.set(Col::FrameUs, 25_000);
                each(i, &mut f);
                f
            })
            .collect()
    }

    fn view(f: &[FrameRec]) -> View<'_> {
        View { frames: f, events: &[], history: &[], source: Source::None, online: false }
    }

    #[test]
    fn a_stale_slim_hit_is_a_problem_and_none_is_quiet() {
        assert!(prepare_slim(&view(&frames(50, |_, _| {}))).is_empty());
        let hits = frames(50, |_, f| {
            f.set(Col::CpuSlimDraws, 300);
            f.set(Col::CpuSlimEntries, 2_000);
        });
        let v = prepare_slim(&view(&hits));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("300 draws"), "{}", v[0].title);
        let stale = frames(50, |i, f| {
            f.set(Col::CpuSlimDraws, 300);
            f.set(Col::CpuSlimStale, u64::from(i == 7));
        });
        let v = prepare_slim(&view(&stale));
        assert_eq!(v[0].severity, Severity::Problem);
        assert!(v[0].title.contains("1 draws"), "{}", v[0].title);
    }

    #[test]
    fn a_long_span_that_is_most_of_the_wall_is_a_tail() {
        let even = frames(50, |_, f| {
            f.set(Col::CpuAheadSpans, 400);
            f.set(Col::CpuAheadWorked, 30);
            f.set(Col::CpuAheadSumUs, 6_000);
            f.set(Col::CpuU3, 2_500);
            f.set(Col::CpuAheadLongestUs, 300);
        });
        let v = refresh_ahead(&view(&even));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("400 spans"), "{}", v[0].what);
        let tail = frames(50, |_, f| {
            f.set(Col::CpuAheadSpans, 400);
            f.set(Col::CpuAheadSumUs, 4_000);
            f.set(Col::CpuU3, 2_500);
            f.set(Col::CpuAheadLongestUs, 2_000);
        });
        let v = refresh_ahead(&view(&tail));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_AHEAD_LONGEST_FIRST=1")), "{:?}", v[0].next);
        assert!(refresh_ahead(&view(&frames(50, |_, _| {}))).is_empty());
    }
}
