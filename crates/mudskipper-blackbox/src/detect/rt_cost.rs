//! Lane rw-rtcost (2026-12-21): host ray tracing's steady cost a frame.
//!
//! [`rt_same_tops`] (event `rt_same_tops`, 415, once a second while
//! `MUD_RT_SKIP_SAME_TOPS` watches): top levels the title builds again
//! exactly as they stand (the same instance bytes, flags and bottom
//! levels as the structure at their name), and those left out. A build
//! left out whose instance list then changed before its list was sent is a
//! frame that may have traced the top level of before: that warns.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// One verdict over the session.
pub fn rt_same_tops(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtSameTops).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    // By phase (0 not leaving out, 1 leaving out): seconds, looked at, left
    // out, changed, not run, not trusted, late, late of those left out.
    let mut n = [[0u64; 8]; 2];
    for e in &events {
        let on = usize::from(e.aux & 1 != 0);
        let [left, changed] = unpack_u32x2(e.p[1]);
        let [not_ran, untrusted] = unpack_u32x2(e.p[2]);
        let [late, late_left] = unpack_u32x2(e.p[3]);
        for (k, v) in [1, e.p[0], left, changed, not_ran, untrusted, late, late_left].into_iter().enumerate() {
            n[on][k] += v;
        }
    }
    let all = |k: usize| n[0][k] + n[1][k];
    let frames = u64::from(last.frame.saturating_sub(first.frame)).max(1);
    let per_frame = |v: u64| v as f64 / frames as f64;
    let severity = if all(7) > 0 { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "top levels the same as they stand: {:.2} a frame left out, {:.2} a frame could be (the same, not yet trusted or counting); \
             {:.2} a frame changed",
            per_frame(all(2)),
            per_frame(all(5)),
            per_frame(all(3))
        ),
    );
    v.what = format!(
        "MUD_RT_SKIP_SAME_TOPS leaving out {} s, not {} s. Small top levels' full builds looked at {}: left out {}, built as \
         something changed {}, built the same as their last build's list had not run {}, built the same but not yet trusted \
         (or counting) {}. Instance lists changed between the build call and the list's submission {} (of builds left out {}).",
        n[1][0],
        n[0][0],
        all(1),
        all(2),
        all(3),
        all(4),
        all(5),
        all(6),
        all(7)
    );
    v.cause = if severity == Severity::Warning {
        "a top level left out had its instances written after the build call: that frame may have traced the top level \
         of before; the name is never left out again (the log's \"changed between its build call\")"
            .into()
    } else {
        "builds left out write nothing the structure did not hold: judge the switch by the card's \"host ray tracing: top \
         levels\" ms (MUD_CARD_TIMING) and the pictures"
            .into()
    };
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.next.push("the builds' line \"top levels the same as they stand\" (rt\\builds\\same.rs)".into());
    v.key = "speed:rt_same_tops".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;

    fn ev(frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: EventKind::RtSameTops as u16, aux, p, ..Default::default() }
    }

    fn run(e: &[EventRec]) -> Vec<Verdict> {
        rt_same_tops(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn left_out_builds_are_counted_a_frame() {
        // 60 frames a second, two of five top levels the same.
        let e: Vec<EventRec> = (0..4).map(|i| ev(i * 60, 1, [180, pack_u32x2(120, 60), 0, 0])).collect();
        let v = run(&e);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("top levels the same as they stand: 2.67 a frame left out"), "{}", v[0].title);
        assert!(v[0].what.contains("leaving out 4 s, not 0 s"), "{}", v[0].what);
        assert!(run(&[]).is_empty());
    }

    #[test]
    fn a_late_change_of_one_left_out_warns() {
        let e = [ev(0, 1, [3, pack_u32x2(2, 1), 0, 0]), ev(60, 1, [3, pack_u32x2(2, 1), 0, pack_u32x2(1, 1)])];
        let v = run(&e);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("never left out again"), "{}", v[0].cause);
        // Counting only: a late change of a build not left out is no warning.
        let e = [ev(0, 2, [3, pack_u32x2(0, 1), pack_u32x2(0, 2), pack_u32x2(1, 0)])];
        assert_eq!(run(&e)[0].severity, Severity::Info);
    }
}
