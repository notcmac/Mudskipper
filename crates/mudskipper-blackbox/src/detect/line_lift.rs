//! Lane rw-lines2 (2026-12-21): what our line waits for off the processor
//! on the translators.
//!
//! - `list_late` (event 435, the GPU crate's `linelift`): submitted lists
//!   that ended 20 ms or more after the title's submit, with their
//!   translation's processor time since. Little of it on the processor
//!   means the translator stood (its priority and processors, or a wait in
//!   the system), not that the list was long.
//! - `unfold_wait` (event 436): the line at a submission's turn waiting
//!   for its parts made by a translator (`MUD_UNFOLD_EARLY`): the frame
//!   line's "chose and joined".
//! - `line_lift` (event 437): `MUD_LINE_LIFT`'s lifts.

use super::{Severity, Step, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::EventKind;

/// The evidence lines kept per verdict.
const STEPS: usize = 8;

/// A late list that ran this share of its lateness or less on the processor
/// stood (its translator off the processor).
pub const STOOD_SHARE: f64 = 0.25;

fn flags_text(flags: u64) -> String {
    let mut parts = Vec::new();
    if flags & 4 != 0 {
        parts.push("its translator below its own priority at the submit");
    }
    if flags & 1 != 0 {
        parts.push("on a slow core at its end");
    }
    if flags & 2 != 0 {
        parts.push("lifted by our line");
    }
    if parts.is_empty() { String::new() } else { format!("; {}", parts.join(", ")) }
}

/// The submitted lists that ended late.
pub fn list_late(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::ListLate).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let n = events.len();
    let stood: Vec<_> = events.iter().filter(|e| e.p[1] as f64 <= e.p[0] as f64 * STOOD_SHARE).collect();
    let late: f64 = events.iter().map(|e| e.p[0]).sum::<u64>() as f64 / 1000.0;
    let running: f64 = events.iter().map(|e| e.p[1]).sum::<u64>() as f64 / 1000.0;
    let after: f64 = events.iter().map(|e| e.p[2]).sum::<u64>() as f64 / 1000.0;
    let flag = |bit: u64| events.iter().filter(|e| unpack_u32x2(e.p[3])[1] & bit != 0).count();
    let (slow, lifted, lowered) = (flag(1), flag(2), flag(4));
    let longest = events.iter().map(|e| e.p[0]).max().unwrap_or(0) as f64 / 1000.0;
    let severity = if stood.len() >= 3 && lifted * 2 < n { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "{n} submitted lists ended 20 ms or more after the title's submit (the longest {longest:.0} ms); {} of them stood off the processor",
            stood.len()
        ),
    );
    v.what = format!(
        "{late:.0} ms late in all, of it the translations on the processor {running:.1} ms and the making of the submissions' parts after \
         them {after:.1} ms; {} stood (on the processor a quarter of their lateness or less); at their end on a slow core {slow}, \
         below their own priority at the submit {lowered}, lifted by our line {lifted} (MUD_LINE_LIFT).",
        stood.len()
    );
    v.cause = if stood.len() * 2 >= n {
        "the translator holding the list stood off the processor: placed for a list not yet submitted (below its own priority, on \
         the slow cores beside the title's job workers) and lifted only in priority at the submit, or held in the system; the \
         line, and the title's present behind it, waited"
            .into()
    } else {
        "long lists, or lists submitted with much left to translate".into()
    };
    if lifted * 2 < n {
        v.next.push("A/B MUD_LINE_LIFT (MUD_AB=60,MUD_LINE_LIFT): the line lifts the translator it stands at".into());
    }
    v.next.push("unfold_wait: the line's waits for submissions' parts being made".into());
    v.steps = events
        .iter()
        .take(STEPS)
        .map(|e| {
            let [calls, flags] = unpack_u32x2(e.p[3]);
            Step {
                us: e.us,
                frame: u64::from(e.frame),
                text: format!(
                    "frame {}: a list of {calls} calls on lane {} ended {:.1} ms after its submit, {:.1} ms of it on the processor, \
                     {:.1} ms after its translation{}",
                    e.frame,
                    e.aux,
                    e.p[0] as f64 / 1000.0,
                    e.p[1] as f64 / 1000.0,
                    e.p[2] as f64 / 1000.0,
                    flags_text(flags),
                ),
            }
        })
        .collect();
    v.confidence = 0.65;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "list_late".into();
    vec![v]
}

/// The line's waits for submissions' parts being made.
pub fn unfold_wait(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::UnfoldWait).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let n = events.len();
    let ms = |i: usize| events.iter().map(|e| e.p[i]).sum::<u64>() as f64 / 1000.0;
    let (wait, make, running) = (ms(0), ms(1), ms(2));
    let lifted = events.iter().filter(|e| e.p[3] != 0).count();
    let mut v = Verdict::new(
        if wait >= 50.0 { Severity::Warning } else { Severity::Info },
        format!("our line waited {wait:.0} ms in {n} waits of 4 ms or more for submissions' parts a translator was making"),
    );
    v.what = format!(
        "the makings took {make:.1} ms, {running:.1} ms of it on the processor; the maker lifted by our line in {lifted} \
         (MUD_LINE_LIFT). The frame line shows these as \"chose and joined\"."
    );
    v.cause = if running * 4.0 <= make {
        "the translator that ended the submission's translation stood off the processor while it made the parts \
         (MUD_UNFOLD_EARLY): where its last stretch placed it, or a wait in the system (a driver call of the hand-over of new lists)"
            .into()
    } else {
        "making the parts is long (the hand-over of new lists to the title's: MUD_HAND_LAZY leaves them closed)".into()
    };
    v.next.push("A/B MUD_LINE_LIFT; MUD_HAND_LAZY=1 (no list opened and closed for each hand-over)".into());
    v.steps = events
        .iter()
        .take(STEPS)
        .map(|e| Step {
            us: e.us,
            frame: u64::from(e.frame),
            text: format!(
                "frame {}: waited {:.1} ms for lane {}: the making {:.1} ms, {:.1} on the processor{}",
                e.frame,
                e.p[0] as f64 / 1000.0,
                e.aux,
                e.p[1] as f64 / 1000.0,
                e.p[2] as f64 / 1000.0,
                if e.p[3] != 0 { ", lifted" } else { "" },
            ),
        })
        .collect();
    v.confidence = 0.65;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "unfold_wait".into();
    vec![v]
}

/// `MUD_LINE_LIFT`'s lifts.
pub fn line_lift(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::LineLift).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let sum = |on: bool, i: usize| events.iter().filter(|e| (e.aux & 1 != 0) == on).map(|e| e.p[i]).sum::<u64>();
    let phase = |on: bool| {
        let stands = sum(on, 2);
        format!(
            "lifts for lists {}, for parts being made {}; long stands at lists {stands} ({:.0} ms, {:.1} each)",
            sum(on, 0),
            sum(on, 1),
            sum(on, 3) as f64 / 1000.0,
            if stands > 0 { sum(on, 3) as f64 / 1000.0 / stands as f64 } else { 0.0 },
        )
    };
    let mut v = Verdict::new(
        Severity::Info,
        format!("our line lifted {} translators it stood at (MUD_LINE_LIFT)", sum(true, 0) + sum(true, 1)),
    );
    v.what = format!("on: {}; off: {}.", phase(true), phase(false));
    v.cause = "the line stood at a translator past the switch's time and placed it as for a submitted list".into();
    v.next.push("compare the phases' long stands at lists and the 1% low (MUD_AB)".into());
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "line_lift".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;
    use crate::schema::EventRec;

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 1000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn quiet_without_events() {
        assert!(list_late(&view(&[])).is_empty());
        assert!(unfold_wait(&view(&[])).is_empty());
        assert!(line_lift(&view(&[])).is_empty());
    }

    /// Lists that stood off the processor warn and name the A/B.
    #[test]
    fn late_lists_that_stood_warn() {
        let e: Vec<_> =
            (0..4).map(|i| ev(EventKind::ListLate, 10 + i, 3, [84_000, 400, 0, pack_u32x2(57, 4 | 1)])).collect();
        let v = list_late(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("4 of them stood"), "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_LINE_LIFT")));
        assert!(v[0].steps[0].text.contains("below its own priority"), "{}", v[0].steps[0].text);
    }

    #[test]
    fn unfold_waits_and_lifts_are_told() {
        let e = [ev(EventKind::UnfoldWait, 5, 2, [78_000, 80_000, 1_000, 0])];
        let v = unfold_wait(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("stood off the processor"), "{}", v[0].cause);
        let e = [ev(EventKind::LineLift, 5, 1, [3, 1, 4, 12_000]), ev(EventKind::LineLift, 9, 0, [0, 0, 6, 30_000])];
        let v = line_lift(&view(&e));
        assert!(v[0].title.contains("lifted 4"), "{}", v[0].title);
        assert!(v[0].what.contains("off: lifts for lists 0"), "{}", v[0].what);
    }
}
