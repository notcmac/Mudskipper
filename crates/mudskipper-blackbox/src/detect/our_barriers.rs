//! Lane idle-barriers (2026-12-23, M4 of the idle-gap plan): the CMAC engine's own barriers, from
//! its `barriers::tally` windows (every build): `copy_waits_ours` (930), `read_widened_ours` (931)
//! and `rt_build_barriers` (932), the three written together each window.
//!
//! The plan's bar for narrowing any of them: at least [`FULL_WAITS_WORTH`] full waits a frame (each
//! drains the whole card), or [`RT_BARRIERS_WORTH`] barrier calls a ray-tracing build call. Under
//! it the verdicts are information; over it they name the switch to try next.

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
}
