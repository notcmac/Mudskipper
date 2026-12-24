//! Lane idle-barriers (2026-12-23, M4 of the idle-gap plan): the CMAC engine's own barriers, from
//! its `barriers::tally` windows (every build): `copy_waits_ours` (930), `read_widened_ours` (931)
//! and `rt_build_barriers` (932), the three written together each window.
//!
//! The plan's bar for narrowing any of them: at least [`FULL_WAITS_WORTH`] full waits a frame (each
//! drains the whole card), or [`RT_BARRIERS_WORTH`] barrier calls a ray-tracing build call. Under
//! it the verdicts are information; over it they name the switch to try next.
//!
//! Lane idle2-rtbar (2026-12-23), AMD cards alone: `rt_join` (950) and `rt_join_why` (951) say how
//! many ray-tracing build calls follow another's builds with nothing between and could share its
//! barriers (`CMAC_AMD_RT_JOIN_CALLS`), and how many build bottom and top levels in one call (a
//! level change with no barrier unless `CMAC_RT_SCOPED`); `barrier_runs` (952) the barrier calls
//! back to back and the copies on the card in runs (`CMAC_AMD_COPY_RUNS`). Bars from the idle-2
//! plan: [`RT_JOINABLE_WORTH`] joinable calls a frame, [`RT_JOIN_LOST_ADJACENT`] adjacent calls with
//! none joined while the switch is on, [`COPY_PAIRS_WORTH`] free copy pairs a frame.

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// Full copy waits a frame from which narrowing them is worth a build (the plan's M4).
pub const FULL_WAITS_WORTH: f64 = 30.0;
/// Barrier calls a ray-tracing build call from which folding them is worth a build.
pub const RT_BARRIERS_WORTH: f64 = 3.0;

fn hi(v: u64) -> u64 {
    v >> 32
}

fn lo(v: u64) -> u64 {
    v & 0xFFFF_FFFF
}

/// A frame-weighted mean of a ×10 value over windows (`frames` each window's frames).
fn mean(values: impl Iterator<Item = (u64, u64)>) -> f64 {
    let (mut sum, mut frames) = (0u64, 0u64);
    for (x10, f) in values {
        sum += x10 * f;
        frames += f;
    }
    sum as f64 / frames.max(1) as f64 / 10.0
}

/// Joinable ray-tracing calls a frame from which `CMAC_AMD_RT_JOIN_CALLS` is worth a run (the plan's
/// M-RT1 bar, at the evening clock).
pub const RT_JOINABLE_WORTH: f64 = 15.0;
/// Adjacent calls a frame with none joined while the switch is on: the join is lost.
pub const RT_JOIN_LOST_ADJACENT: f64 = 8.0;
/// Copy pairs a frame that need no wait, from which `CMAC_AMD_COPY_RUNS` is worth a run (B-M2's bar).
pub const COPY_PAIRS_WORTH: f64 = 15.0;

/// A 16-bit field of a word (`at` 0 the highest).
fn f16(v: u64, at: u32) -> u64 {
    (v >> (48 - 16 * at)) & 0xFFFF
}

fn spans(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
}

/// Up to three verdicts: the copy waits, the read entries given COPY, the ray-tracing calls.
pub fn our_barriers(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let reads: Vec<&EventRec> = view.events_of(EventKind::ReadWidenedOurs).collect();
    let waits: Vec<&EventRec> = view.events_of(EventKind::CopyWaitsOurs).collect();
    let rt: Vec<&EventRec> = view.events_of(EventKind::RtBuildBarriers).collect();
    let frames: u64 = reads.iter().map(|e| e.p[3]).sum();
    if frames == 0 {
        return out;
    }
    // (The copy waits' window has no frames field: its read window's, written beside it.)
    if !waits.is_empty() {
        let at =
            |f: fn(&EventRec) -> u64| mean(waits.iter().zip(&reads).map(|(w, r)| (f(w), r.p[3])));
        let full = at(|e| hi(e.p[0]));
        let narrow = at(|e| lo(e.p[0]));
        let scoped = at(|e| hi(e.p[1]));
        let paired = at(|e| lo(e.p[1]));
        let buffers = at(|e| hi(e.p[2]));
        let into = at(|e| lo(e.p[2]));
        let to_buffers = at(|e| hi(e.p[3]));
        let blocks = at(|e| lo(e.p[3]));
        let worth = full >= FULL_WAITS_WORTH;
        let mut v = Verdict::new(
            Severity::Info,
            format!(
                "our copy waits: {full:.1} full a frame (worth narrowing from {FULL_WAITS_WORTH:.0}), {narrow:.1} narrower, \
                 {scoped:.1} as buffer barriers, {paired:.1} pairs made one"
            ),
        );
        v.what = format!(
            "Over {frames} frames, the waits the layer records around its copies on the card, a frame: {full:.1} name every \
             stage on a side (the card drains), {narrow:.1} are narrower, {scoped:.1} were recorded as buffer barriers, \
             {paired:.1} pairs became one wait of copies on copies. Where asked for, a frame: {buffers:.1} at copies of \
             buffers (and elsewhere), {into:.1} at copies into textures, {to_buffers:.1} at copies of textures into \
             buffers, {blocks:.1} at copies into readback blocks."
        );
        v.cause = "every build counts the layer's own waits (barriers::tally)".into();
        v.confidence = 0.9;
        if worth {
            v.next.push("try CMAC_SCOPED_BARRIERS=1 in one standing run on AMD and compare the card's between-lists time".into());
        }
        spans(&mut v, &waits);
        v.key = "speed:our_barriers:copy_waits".into();
        out.push(v);
    }
    let entries = mean(reads.iter().map(|e| (e.p[0], e.p[3])));
    let widened = mean(reads.iter().map(|e| (e.p[1], e.p[3])));
    let graphics = mean(reads.iter().map(|e| (e.p[2], e.p[3])));
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "title texture entries given COPY on the host: {widened:.1} a frame, {graphics:.1} on graphics stages alone"
        ),
    );
    v.what = format!(
        "Over {frames} frames, {entries:.1} title texture barrier entries a frame were passed; {widened:.1} were given \
         the COPY stage the title did not name (shader reads that the layer's own copies may follow); {graphics:.1} of \
         them named graphics stages alone, where COPY is the one bit that can widen the wait."
    );
    v.cause =
        "every build counts the title's texture entries as they are translated (barriers::tally)"
            .into();
    v.confidence = 0.9;
    spans(&mut v, &reads);
    v.key = "speed:our_barriers:read_widened".into();
    out.push(v);
    if !rt.is_empty() {
        let rt_frames: u64 = rt.iter().map(|e| e.p[3]).sum();
        let calls = mean(rt.iter().map(|e| (hi(e.p[0]), e.p[3])));
        let builds = mean(rt.iter().map(|e| (lo(e.p[0]), e.p[3])));
        let per_call = |n: f64| if calls > 0.0 { n / calls } else { 0.0 };
        let barriers = per_call(mean(rt.iter().map(|e| (hi(e.p[1]), e.p[3]))));
        let globals = per_call(mean(rt.iter().map(|e| (lo(e.p[1]), e.p[3]))));
        let folded = per_call(mean(rt.iter().map(|e| (e.p[2], e.p[3]))));
        let mut v = Verdict::new(
            Severity::Info,
            format!(
                "ray-tracing build calls: {calls:.1} a frame, {barriers:.2} barrier calls each (worth folding from \
                 {RT_BARRIERS_WORTH:.0}), {globals:.2} global, {folded:.2} left out"
            ),
        );
        v.what = format!(
            "Over {rt_frames} frames, {calls:.1} build calls a frame with {builds:.1} builds; a call recorded {barriers:.2} \
             barrier calls, {globals:.2} of them with the global unordered access barrier; CMAC_RT_BARRIER_FOLD left \
             {folded:.2} trailing ones out."
        );
        v.cause = "every build counts the barriers around the structure builds (rt.rs record_jobs)"
            .into();
        v.confidence = 0.9;
        if barriers >= RT_BARRIERS_WORTH {
            v.next.push("the calls carry many barriers: weigh CMAC_RT_BARRIER_FOLD=named in one standing run on AMD".into());
        }
        spans(&mut v, &rt);
        v.key = "speed:our_barriers:rt".into();
        out.push(v);
    }
    out
}

/// Lane idle2-rtbar: the ray-tracing calls by what stands behind them (950, 951): one info verdict
/// with the counts and the bar; a warning where the join is on and lost (at least
/// [`RT_JOIN_LOST_ADJACENT`] adjacent calls a frame, none joined); a warning where calls build bottom
/// and top levels together without `CMAC_RT_SCOPED` in force.
pub fn rt_join(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let join: Vec<&EventRec> = view.events_of(EventKind::RtJoin).collect();
    let why: Vec<&EventRec> = view.events_of(EventKind::RtJoinWhy).collect();
    let frames = |e: &EventRec| lo(e.p[3]);
    let total: u64 = join.iter().map(|e| frames(e)).sum();
    if total == 0 {
        return out;
    }
    let at = |events: &[&EventRec], word: usize, field: u32| {
        mean(events.iter().map(|e| (f16(e.p[word], field), frames(e))))
    };
    let adjacent = at(&join, 0, 0);
    let joinable = at(&join, 0, 1);
    let joined = at(&join, 0, 2);
    let mixed = at(&join, 0, 3);
    let by = [at(&join, 1, 0), at(&join, 1, 1), at(&join, 1, 2), at(&join, 1, 3), at(&join, 2, 0), at(&join, 2, 1)];
    let fresh = at(&join, 2, 2);
    let calls = at(&why, 1, 2);
    let reasons = [at(&why, 0, 0), at(&why, 0, 1), at(&why, 0, 2), at(&why, 0, 3), at(&why, 1, 0), at(&why, 1, 1)];
    let switches = join.last().map_or(0, |e| hi(e.p[3]));
    let (join_on, scoped) = (switches & 1 != 0, switches & 2 != 0);
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "ray-tracing build calls: {calls:.1} a frame, {adjacent:.1} right behind another's builds, {joinable:.1} \
             joinable (worth a run from {RT_JOINABLE_WORTH:.0}), {joined:.1} joined"
        ),
    );
    v.what = format!(
        "Over {total} frames, a frame: {calls:.1} build calls; {fresh:.1} first on their list; {adjacent:.1} with \
         nothing recorded since the call before's builds, {joinable:.1} of them joinable, {joined:.1} joined \
         (CMAC_AMD_RT_JOIN_CALLS {}). Not joinable: {:.1} top level, {:.1} decode, {:.1} compacted size, {:.1} layer \
         scratch, {:.1} ranges met, {:.1} barrier shape. Parted from the call before by: {:.1} a command, {:.1} a \
         barrier, {:.1} a title barrier, {:.1} a title dispatch, {:.1} a copy wait, {:.1} its own uploads.",
        if join_on { "on" } else { "off" },
        reasons[0],
        reasons[1],
        reasons[2],
        reasons[3],
        reasons[4],
        reasons[5],
        by[0],
        by[1],
        by[2],
        by[3],
        by[4],
        by[5],
    );
    v.cause = "every build on an AMD card marks the list behind each call's builds (barriers::held, rt.rs record)".into();
    v.confidence = 0.9;
    if joinable >= RT_JOINABLE_WORTH && !join_on {
        v.next.push(
            "enough calls could share their barriers: one standing pair at 18:30, CMAC_CARD_TIMES=1 with and without \
             CMAC_AMD_RT_JOIN_CALLS=1, compare 'layer: ray-tracing structure builds' and the pictures"
                .into(),
        );
    }
    spans(&mut v, &join);
    v.key = "speed:our_barriers:rt_join".into();
    out.push(v);
    if join_on && adjacent >= RT_JOIN_LOST_ADJACENT && joined == 0.0 {
        let mut v = Verdict::new(
            Severity::Warning,
            format!("CMAC_AMD_RT_JOIN_CALLS is on and joined nothing: {adjacent:.1} adjacent calls a frame"),
        );
        v.what = format!(
            "Over {total} frames {adjacent:.1} build calls a frame came right behind another's builds, and none was \
             joined: the switch costs a run and buys nothing here (not joinable: {:.1} ranges met, {:.1} barrier shape).",
            reasons[4], reasons[5]
        );
        v.cause = "the calls' reasons above; the join needs bottom levels alone, global barriers and disjoint ranges".into();
        v.confidence = 0.8;
        v.next.push("leave CMAC_AMD_RT_JOIN_CALLS off".into());
        spans(&mut v, &join);
        v.key = "speed:our_barriers:rt_join_lost".into();
        out.push(v);
    }
    if mixed > 0.0 && !scoped {
        let mut v = Verdict::new(
            Severity::Warning,
            format!("{mixed:.1} ray-tracing build calls a frame build bottom and top levels together"),
        );
        v.what = format!(
            "Over {total} frames {mixed:.1} calls a frame held bottom and top levels in one call. Without \
             CMAC_RT_SCOPED in force a top level built after a bottom level of the same call finds no barrier \
             between them unless their bytes meet; it may read the bottom level half built."
        );
        v.cause = "rt.rs record_jobs: the level-change barrier comes only with CMAC_RT_SCOPED".into();
        v.confidence = 0.6;
        v.next.push("one standing run with CMAC_AMD_RT_SCOPED=1 on AMD, pictures compared".into());
        spans(&mut v, &join);
        v.key = "correct:our_barriers:rt_mixed_levels".into();
        out.push(v);
    }
    out
}

/// Lane idle2-rtbar: the barrier calls back to back and the copies' runs (952), one info verdict.
pub fn barrier_runs(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let runs: Vec<&EventRec> = view.events_of(EventKind::BarrierRuns).collect();
    let frames = |e: &EventRec| lo(e.p[3]);
    let total: u64 = runs.iter().map(|e| frames(e)).sum();
    if total == 0 {
        return out;
    }
    let at = |f: &dyn Fn(&EventRec) -> u64| mean(runs.iter().map(|e| (f(e), frames(e))));
    let calls = at(&|e| hi(e.p[0]));
    let back = at(&|e| lo(e.p[0]));
    let legacy = at(&|e| f16(e.p[1], 0));
    let transitions = at(&|e| f16(e.p[1], 1));
    let multi = at(&|e| f16(e.p[1], 2));
    let begin = at(&|e| f16(e.p[1], 3));
    let alone = at(&|e| f16(e.p[2], 0));
    let pairs = at(&|e| f16(e.p[2], 1));
    let free = at(&|e| f16(e.p[2], 2));
    let run_count = at(&|e| f16(e.p[2], 3));
    let dropped = at(&|e| f16(e.p[3], 1));
    let longest = runs.iter().map(|e| f16(e.p[3], 0)).max().unwrap_or(0) as f64 / 10.0;
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "our barrier calls: {calls:.1} a frame, {back:.1} back to back; copies on the card {pairs:.1} pairs a frame, \
             {free:.1} needing no wait (worth a run from {COPY_PAIRS_WORTH:.0})"
        ),
    );
    v.what = format!(
        "Over {total} frames, a frame: {calls:.1} Barrier calls (the layer's and the title's), {back:.1} of them right \
         after another with no command between; the title's legacy barrier calls {legacy:.1} with {transitions:.1} \
         transitions, {multi:.1} with 2 or more, {begin:.1} split first halves dropped; copies on the card {alone:.1} \
         alone, {pairs:.1} right after another with only waits between, {free:.1} of those touching no byte of the \
         run's, {run_count:.1} runs of 2 or more, the longest {longest:.0}; {dropped:.1} pairs of waits left out \
         (CMAC_AMD_COPY_RUNS)."
    );
    v.cause = "every build on an AMD card marks what the list recorded last (barriers::held)".into();
    v.confidence = 0.9;
    if free >= COPY_PAIRS_WORTH && dropped == 0.0 {
        v.next.push(
            "enough copy pairs need no wait: one standing pair with and without CMAC_AMD_COPY_RUNS=1, pictures \
             compared (rain must still fall)"
                .into(),
        );
    }
    spans(&mut v, &runs);
    v.key = "speed:our_barriers:barrier_runs".into();
    out.push(v);
    out
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn rec(id: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec {
            id,
            us: id * 1000,
            frame: id as u32,
            kind: kind as u16,
            p,
            ..Default::default()
        }
    }

    #[test]
    fn copy_waits_read_entries_and_rt_calls_by_frame() {
        let e = [
            rec(
                1,
                EventKind::CopyWaitsOurs,
                [
                    (400 << 32) | 20,
                    (10 << 32) | 5,
                    (300 << 32) | 50,
                    (40 << 32) | 10,
                ],
            ),
            rec(1, EventKind::ReadWidenedOurs, [1000, 200, 50, 100]),
            rec(
                1,
                EventKind::RtBuildBarriers,
                [(20 << 32) | 280, (80 << 32) | 20, 10, 100],
            ),
            rec(2, EventKind::CopyWaitsOurs, [(200 << 32) | 40, 0, 0, 0]),
            rec(2, EventKind::ReadWidenedOurs, [1000, 100, 10, 300]),
            rec(
                2,
                EventKind::RtBuildBarriers,
                [(20 << 32) | 280, (80 << 32) | 20, 10, 300],
            ),
        ];
        let v = our_barriers(&View {
            frames: &[],
            events: &e,
            history: &[],
            source: Source::None,
            online: false,
        });
        assert_eq!(v.len(), 3);
        // (400·100 + 200·300) / 400 / 10 = 25.0 full: under the bar, no next step.
        assert!(v[0].title.contains("25.0 full a frame"), "{}", v[0].title);
        assert!(v[0].next.is_empty());
        // (200·100 + 100·300) / 400 / 10 = 12.5; (50·100 + 10·300) / 400 / 10 = 2.0.
        assert!(
            v[1].title
                .contains("12.5 a frame, 2.0 on graphics stages alone"),
            "{}",
            v[1].title
        );
        // 2.0 calls, 8.0 barrier calls and 2.0 global a frame: 4 and 1 a call, past the bar.
        assert!(
            v[2].title.contains("2.0 a frame, 4.00 barrier calls each"),
            "{}",
            v[2].title
        );
        assert!(
            v[2].title.contains("1.00 global, 0.50 left out"),
            "{}",
            v[2].title
        );
        assert_eq!(v[2].next.len(), 1);
        assert!(
            our_barriers(&View {
                frames: &[],
                events: &[],
                history: &[],
                source: Source::None,
                online: false
            })
            .is_empty()
        );
    }

    fn four(a: u64, b: u64, c: u64, d: u64) -> u64 {
        (a << 48) | (b << 32) | (c << 16) | d
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View {
            frames: &[],
            events: e,
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    #[test]
    fn rt_calls_by_what_stands_behind_them_and_the_lost_join() {
        // 20 adjacent, 16 joinable, 0 joined, 3 mixed a frame; join on (bit 0), scoped off.
        let e = [
            rec(1, EventKind::RtJoin, [four(200, 160, 0, 30), four(10, 20, 30, 0), four(0, 5, 40, 0), (1 << 32) | 100]),
            rec(1, EventKind::RtJoinWhy, [four(10, 0, 0, 0), four(20, 10, 300, 280), 0, (1 << 32) | 100]),
        ];
        let v = rt_join(&view(&e));
        assert_eq!(v.len(), 3, "{v:?}");
        assert!(v[0].title.contains("30.0 a frame, 20.0 right behind another's builds, 16.0 joinable"), "{}", v[0].title);
        assert!(v[0].what.contains("2.0 ranges met, 1.0 barrier shape"), "{}", v[0].what);
        // (on already: no next step)
        assert!(v[0].next.is_empty());
        assert_eq!(v[1].severity, Severity::Warning);
        assert!(v[1].key.ends_with("rt_join_lost"));
        assert!(v[2].key.ends_with("rt_mixed_levels"));
        // Off, joinable past the bar, no mixed calls: one verdict naming the run.
        let e = [
            rec(1, EventKind::RtJoin, [four(200, 160, 0, 0), 0, 0, 100]),
            rec(1, EventKind::RtJoinWhy, [0, four(0, 0, 300, 280), 0, 100]),
        ];
        let v = rt_join(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].next.len(), 1);
        assert!(rt_join(&view(&[])).is_empty());
    }

    #[test]
    fn barrier_runs_say_the_free_copy_pairs() {
        let e = [rec(
            1,
            EventKind::BarrierRuns,
            [(9000 << 32) | 1200, four(5, 8, 2, 1), four(300, 200, 160, 40), (60 << 48) | 100],
        )];
        let v = barrier_runs(&view(&e));
        assert_eq!(v.len(), 1);
        assert!(v[0].title.contains("900.0 a frame, 120.0 back to back"), "{}", v[0].title);
        assert!(v[0].title.contains("20.0 pairs a frame, 16.0 needing no wait"), "{}", v[0].title);
        assert!(v[0].what.contains("the longest 6"), "{}", v[0].what);
        assert_eq!(v[0].next.len(), 1);
    }
}
