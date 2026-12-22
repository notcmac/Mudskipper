//! Lane rw-async (2026-12-21; step 3 item 1 of the city fps plan, prepared
//! early): the async compute survey (events `async_room` 410 and
//! `async_survey` 411, the GPU crate's `host::asyncpass`,
//! `MUD_ASYNC_PASSES`).
//!
//! `async_room`: one verdict per lighting family with runs: how much other
//! work lies between where its runs' inputs are ready and where their
//! outputs are first used (what a compute queue could run them beside with
//! the same results). A warning when most runs have no room: moving them
//! would only add a hand-off between the queues (about 0.1-0.25 ms each,
//! `MUD_COMPARE_QUEUE`'s A/B of 2026-12-11).
//!
//! `async_survey`: a warning when the survey cannot be trusted (many title
//! lists sent without notes) or costs the line much.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// The families' names, by `aux` bits 12-13.
pub const FAMILIES: [&str; 3] = ["indirect light", "final gather", "reflections"];

/// A family's room in commands a frame (before + after) under which, with
/// most runs having none, the verdict warns.
pub const ROOM_LEAST: f64 = 20.0;

/// Lists without notes (a share of all) and analysis µs a frame from which
/// `async_survey` warns.
pub const UNNOTED_SHARE: f64 = 0.25;
pub const COST_US: f64 = 3000.0;

/// Per family: frames, then a frame: runs, their commands, before
/// (commands, draws), after (commands, draws), submissions' starts inside,
/// runs with none.
fn sums(events: &[&EventRec]) -> [(u64, [f64; 8]); 3] {
    let mut out = [(0u64, [0.0; 8]); 3];
    for e in events {
        let f = usize::from(e.aux >> 12) & 3;
        let Some((frames, s)) = out.get_mut(f) else { continue };
        let w = f64::from(e.aux & 0x0fff);
        *frames += u64::from(e.aux & 0x0fff);
        for (i, p) in e.p.iter().enumerate() {
            let [a, b] = unpack_u32x2(*p);
            s[2 * i] += a as f64 * w / 10.0;
            s[2 * i + 1] += b as f64 * w / 10.0;
        }
    }
    for (frames, s) in &mut out {
        for v in s.iter_mut() {
            *v /= (*frames).max(1) as f64;
        }
    }
    out
}

pub fn async_room(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::AsyncRoom).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let nexts: Vec<&EventRec> = view.events_of(EventKind::AsyncNext).collect();
    let nexts = sums(&nexts);
    let mut out = Vec::new();
    for (f, (frames, s)) in sums(&events).iter().enumerate() {
        // (Event 412: the next frame's commands and draws, the runs reaching it, the loose room.)
        let [next, next_draws, crossed, _, loose, ..] = nexts[f].1;
        let [runs, ops, before, before_draws, after, after_draws, bounds, none] = *s;
        if *frames == 0 || runs <= 0.0 {
            continue;
        }
        let room = before + after;
        let severity = if room < ROOM_LEAST && none * 2.0 >= runs { Severity::Warning } else { Severity::Info };
        let mut v = Verdict::new(
            severity,
            format!(
                "{}: {room:.0} commands a frame a compute queue could run its {runs:.1} runs beside ({:.0} draws), {none:.1} runs with none",
                FAMILIES[f],
                before_draws + after_draws
            ),
        );
        v.what = format!(
            "Over {frames} frames analysed: {runs:.1} runs a frame of {ops:.0} commands; before them {before:.0} commands ({before_draws:.0} draws) \
             since their inputs were ready, after them {after:.0} ({after_draws:.0} draws) until their outputs are first used; \
             {bounds:.1} submissions' starts inside (a moved run makes the compare after the submission before wait for it); of the room after, {next:.0} commands ({next_draws:.0} draws) lie in the next frame ({crossed:.1} runs reach it: only if their outputs may wait); {loose:.0} commands of room where wild copies do not stop a window."
        );
        v.cause = if severity == Severity::Warning {
            "the family's runs are tied to the work right around them: moving them to a compute queue would cost a hand-off and overlap nothing".into()
        } else {
            "MUD_ASYNC_PASSES (survey): the room is other work independent of the runs; the gain is at most the smaller of the runs' card time and the room's".into()
        };
        v.next.push("Pair with MUD_SHADER_COSTS=1 for the families' card ms (the costs line); build MUD_ASYNC_PASSES=2 only for a family with room".into());
        v.confidence = 0.6;
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
        v.key = format!("gpu:async_room:{f}");
        out.push(v);
    }
    out
}

pub fn async_survey(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::AsyncSurvey).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let frames: u64 = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1);
    let mean = |g: &dyn Fn(&EventRec) -> f64| events.iter().map(|e| g(e) * f64::from(e.aux & 0x7fff)).sum::<f64>() / frames as f64;
    let runs = mean(&|e| e.p[0] as f64 / 10.0);
    let uses = mean(&|e| e.p[1] as f64);
    let noted = mean(&|e| unpack_u32x2(e.p[2])[0] as f64 / 10.0);
    let unnoted = mean(&|e| unpack_u32x2(e.p[2])[1] as f64 / 10.0);
    let cost = mean(&|e| e.p[3] as f64);
    let share = if noted + unnoted > 0.0 { unnoted / (noted + unnoted) } else { 0.0 };
    let severity = if share >= UNNOTED_SHARE || cost >= COST_US { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("async compute survey: {runs:.0} runs and {uses:.0} uses a frame noted, {:.0} % of title lists without notes, {cost:.0} µs to analyse", share * 100.0),
    );
    v.what = format!(
        "Over {frames} frames analysed ({} lines): {runs:.0} runs, {uses:.0} uses, title lists {noted:.1} with notes and {unnoted:.1} without, analysis {cost:.0} µs a frame on the line.",
        events.len()
    );
    v.cause = if severity == Severity::Warning {
        "many title lists went out without notes (recorded before the survey was on, or a path the survey does not see), or the analysis costs the line much: the room it gives is less sure".into()
    } else {
        "MUD_ASYNC_PASSES: observe only; one frame in 8 analysed".into()
    };
    v.confidence = 0.6;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "gpu:async_survey".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2;

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 1000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn run(f: fn(&View<'_>) -> Vec<Verdict>, e: &[EventRec]) -> Vec<Verdict> {
        f(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn nothing_without_the_events() {
        assert!(run(async_room, &[]).is_empty());
        assert!(run(async_survey, &[]).is_empty());
    }

    /// A family with room is told; one whose runs have none warns.
    #[test]
    fn room_is_told_and_none_warns() {
        let with = ev(EventKind::AsyncRoom, 10, 8, [pack_u32x2(20, 400), pack_u32x2(1000, 900), pack_u32x2(300, 0), pack_u32x2(10, 0)]);
        let none = ev(EventKind::AsyncRoom, 10, 8 | 2 << 12, [pack_u32x2(20, 400), pack_u32x2(0, 0), pack_u32x2(10, 0), pack_u32x2(0, 20)]);
        let v = run(async_room, &[with, none]);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("130 commands"), "{}", v[0].title);
        assert_eq!(v[1].severity, Severity::Warning);
        assert!(v[1].title.starts_with("reflections"));
    }

    /// Lists without notes make the survey a warning.
    #[test]
    fn unnoted_lists_warn() {
        let ok = ev(EventKind::AsyncSurvey, 10, 8, [5000, 20000, pack_u32x2(2300, 10), 400]);
        assert_eq!(run(async_survey, &[ok])[0].severity, Severity::Info);
        let bad = ev(EventKind::AsyncSurvey, 10, 8, [5000, 20000, pack_u32x2(1000, 1000), 400]);
        assert_eq!(run(async_survey, &[bad])[0].severity, Severity::Warning);
    }
}
