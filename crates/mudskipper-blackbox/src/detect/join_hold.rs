//! Lane drains (2026-12-19): the line's hold of a submission for more parts
//! (event 245, `join_hold`, the GPU crate's `queue::behind::hold`,
//! `MUD_JOIN_HOLD`).
//!
//! An info verdict tells the holds a frame, the time held and the parts taken
//! along after them (each one submission end fewer on the card, ~0.2 ms of the
//! card standing each when measured standing at 1440p); a warning when most
//! holds ran to their budget and took little along: the line then waited for
//! nothing (a title thread polling memory the held work writes, or a frame
//! whose last submission comes long after), and a smaller budget is the next
//! A/B.

use super::{Severity, Verdict, View};
use crate::schema::EventKind;

/// Holds that ran to their budget, a share of all, from which the verdict
/// warns (with fewer parts gained than holds).
const TIMEOUT_WARN: f64 = 0.5;

pub fn join_hold(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::JoinHold).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let frames: u64 = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1);
    // (Each event's fields are a frame's; weighed by its frames.)
    let mean = |i: usize| events.iter().map(|e| e.p[i] as f64 * f64::from(e.aux & 0x7fff)).sum::<f64>() / frames as f64;
    let (holds, held_ms, gained, timeouts) = (mean(0) / 10.0, mean(1) / 1000.0, mean(2) / 10.0, mean(3) / 10.0);
    if holds <= 0.0 {
        return Vec::new();
    }
    let share = timeouts / holds;
    let severity = if share >= TIMEOUT_WARN && gained < holds { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "the line held a submission for more parts {holds:.1} times a frame ({held_ms:.2} ms), {gained:.1} parts taken along \
             after (submission ends fewer on the card)"
        ),
    );
    v.what = format!(
        "Over {frames} frames ({} lines): {holds:.1} holds a frame, {held_ms:.2} ms held, {gained:.1} parts taken along after \
         them, {timeouts:.1} ran to the budget ({:.0}%).",
        events.len(),
        share * 100.0,
    );
    v.cause = if severity == Severity::Warning {
        "most holds waited out the budget for nothing: what the title gives next comes later than the budget, or a thread of \
         the title polls memory the held work writes"
            .into()
    } else {
        "MUD_JOIN_HOLD: submissions held while the card has enough of ours ahead, so the title's next parts go in the same call"
            .into()
    };
    if severity == Severity::Warning {
        v.next.push("A/B a smaller budget: MUD_JOIN_HOLD=500 with MUD_AB=20,MUD_JOIN_HOLD standing".into());
    }
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "gpu:join_hold".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn ev(frame: u32, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 1000, frame, kind: EventKind::JoinHold as u16, aux: 50, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_the_event_or_a_hold() {
        assert!(join_hold(&view(&[])).is_empty());
        assert!(join_hold(&view(&[ev(50, [0; 4])])).is_empty());
    }

    #[test]
    fn holds_told_and_the_waits_for_nothing_warned() {
        // 4 holds a frame, 1.5 ms held, 3 parts gained, 1 ran out.
        let e = [ev(50, [40, 1500, 30, 10]), ev(100, [40, 1500, 30, 10])];
        let v = join_hold(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("the line held a submission for more parts 4.0 times a frame (1.50 ms), 3.0 parts"), "{}", v[0].title);
        assert!(v[0].what.contains("1.0 ran to the budget (25%)"), "{}", v[0].what);
        let e = [ev(50, [40, 6000, 5, 30])];
        let v = join_hold(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].next[0].contains("MUD_JOIN_HOLD=500"));
    }
}
