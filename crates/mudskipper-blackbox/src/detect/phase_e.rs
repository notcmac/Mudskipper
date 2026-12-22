//! Rewrite Phase E (2026-12-20): step S3, one barrier batch per boundary
//! (event 258, `one_batch`, the GPU crate's `host::onebatch`,
//! `MUD_ONE_BATCH`), and step S5, the fed hold (event 259, `hold_fed`, the
//! GPU crate's `queue::behind::hold`, `MUD_JOIN_HOLD_FED`), and step S4's counter (event 262, `compare_need`,
//! the GPU crate's `host::compare_tail`).
//!
//! `one_batch`: an info verdict with the barrier calls saved a frame and
//! where the lists' leading barriers went; a warning when more state lists
//! were made for them alone than went at the end of the list before (each
//! one change of list more on the card: the switch then costs).
//!
//! `hold_fed`: an info verdict with our calls to the drawing queue a frame
//! and the card's starvation; a warning when the card had nothing of ours
//! queued for 0.5 ms a frame or more while holds ran (the guard came too
//! late).

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// The events' frames (`aux`) and each field's mean a frame, weighed by
/// their frames.
fn means(events: &[&EventRec]) -> (u64, [f64; 4]) {
    let frames: u64 = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1);
    let mean = |i: usize| events.iter().map(|e| e.p[i] as f64 * f64::from(e.aux & 0x7fff)).sum::<f64>() / frames as f64;
    (frames, [mean(0), mean(1), mean(2), mean(3)])
}

/// Event 258's field `i` (two halves ×10, `pack_u32x2`), unpacked and
/// weighed as [`means`]: (low, high) a frame.
fn halves(events: &[&EventRec], frames: u64, i: usize) -> (f64, f64) {
    let (mut low, mut high) = (0.0, 0.0);
    for e in events {
        let w = f64::from(e.aux & 0x7fff);
        low += (e.p[i] & 0xffff_ffff) as f64 * w;
        high += (e.p[i] >> 32) as f64 * w;
    }
    (low / frames as f64 / 10.0, high / frames as f64 / 10.0)
}

pub fn one_batch(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::OneBatch).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let (frames, _) = means(&events);
    // (`saved_x10` = `pack_u32x2(saved, leads given again without a copy)`
    // since small gains 4; the high half 0 before.)
    let (saved, shared) = halves(&events, frames, 0);
    // (`chained_x10` = `pack_u32x2(chained, global barriers folded)` since
    // small gains 4; the high half 0 before.)
    let (chained, globals) = halves(&events, frames, 1);
    let (tailed, jointed) = halves(&events, frames, 2);
    let (joined, made) = halves(&events, frames, 3);
    if saved <= 0.0 && tailed + jointed + joined + made <= 0.0 {
        return Vec::new();
    }
    // (In the joint before their part they cost no list: as good as at the
    // end of the list before.)
    let severity = if made > tailed + jointed { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("{saved:.1} barrier calls a frame saved at list boundaries (MUD_ONE_BATCH), {tailed:.1} lists' leading barriers at the end of the list before"),
    );
    v.what = format!(
        "Over {frames} frames ({} lines): {saved:.1} barrier calls saved a frame, {chained:.1} changes chained, {globals:.1} global barriers folded into the one before; the lists' \
         leading barriers {tailed:.1} at the end of the list before, {jointed:.1} in the joint before their part, \
         {joined:.1} in a state list made anyway, {made:.1} in a state list made for them; {shared:.1} given to a submission again without a copy.",
        events.len(),
    );
    v.cause = if severity == Severity::Warning {
        "more state lists were made for the lists' leading barriers alone than went at the end of the list before or in a \
         joint: each is a change of list more on the card"
            .into()
    } else {
        "MUD_ONE_BATCH: the batches at a boundary (moves, folded barriers, the next list's leading barriers) recorded as one call"
            .into()
    };
    v.next.push("Compare card_us and card_between_lists_us by MUD_AB phase (MUD_AB=<s>,MUD_ONE_BATCH with MUD_SHADER_COSTS=1)".into());
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "gpu:one_batch".into();
    vec![v]
}

/// Card idle µs a frame during the fed hold from which the verdict warns.
const STARVED_WARN_US: f64 = 500.0;

pub fn hold_fed(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::HoldFed).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let (frames, m) = means(&events);
    let (calls, dry_ends, dry_us, holds) = (m[0] / 10.0, m[1] / 10.0, m[2], m[3] / 10.0);
    if calls <= 0.0 {
        return Vec::new();
    }
    let severity = if dry_us >= STARVED_WARN_US && holds > 0.0 { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("{calls:.1} calls to the drawing queue a frame (MUD_JOIN_HOLD_FED), the card without ours {:.2} ms a frame", dry_us / 1000.0),
    );
    v.what = format!(
        "Over {frames} frames ({} lines): {calls:.1} calls a frame, {holds:.1} holds a frame, {dry_ends:.1} ended because the card \
         ran dry, the card with nothing of ours queued {:.2} ms a frame.",
        events.len(),
        dry_us / 1000.0,
    );
    v.cause = if severity == Severity::Warning {
        "the card stood with nothing of ours queued while the line held parts: the guard comes too late; a smaller budget".into()
    } else {
        "MUD_JOIN_HOLD_FED: a ready part held while the card is fed, so the next parts go in the same call".into()
    };
    if severity == Severity::Warning {
        v.next.push("A/B a smaller budget: MUD_JOIN_HOLD=750 with MUD_AB=20,MUD_JOIN_HOLD_FED standing".into());
    }
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "gpu:hold_fed".into();
    vec![v]
}

/// The share of compares nothing read before the next compare from which
/// `compare_need` names the deferral as the next step.
const NEXT_FIRST_ROOM: f64 = 0.5;

/// Step S4's counter (event 262, `compare_need`, the GPU crate's
/// `host::compare_tail`): the compares after a submission's lists a frame,
/// by what read their twins' results before the next compare was recorded
/// (a landing of the relay's, a copy-back the submitting thread waited for,
/// nothing). Info only; when nothing read most of them, the next step is
/// named: their compare (and its barrier over all of memory) could go with
/// the next one's, had their landing waited for it.
pub fn compare_need(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::CompareNeed).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let (frames, m) = means(&events);
    let (compares, landed, waited, next) = (m[0] / 10.0, m[1] / 10.0, m[2] / 10.0, m[3] / 10.0);
    if compares <= 0.0 {
        return Vec::new();
    }
    let share = next / compares;
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "{compares:.1} compares a frame after the submissions' lists: {next:.1} with nothing reading their twins before the \
             next compare"
        ),
    );
    v.what = format!(
        "Over {frames} frames ({} lines): {compares:.1} compares a frame classed at the next one; their results read before it \
         by a landing {landed:.1}, by a waited copy-back {waited:.1}, by nothing {next:.1} ({:.0}%).",
        events.len(),
        share * 100.0,
    );
    v.cause = "S4's counter: a compare whose results nothing reads before the next compare could go with that one \
               (one barrier over all of memory and one change of list fewer), at the cost of its landing waiting for it"
        .into();
    if share >= NEXT_FIRST_ROOM {
        v.next.push(
            "most compares are read by nothing before the next: size the deferral (S4 step 2) with S6's capture of one \
             submission boundary"
                .into(),
        );
    }
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "gpu:compare_need".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn ev(kind: EventKind, frame: u32, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 1000, frame, kind: kind as u16, aux: 50, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_the_events() {
        assert!(one_batch(&view(&[])).is_empty());
        assert!(hold_fed(&view(&[])).is_empty());
        assert!(one_batch(&view(&[ev(EventKind::OneBatch, 50, [0; 4])])).is_empty());
    }

    #[test]
    fn batches_told_and_lists_made_for_them_warned() {
        let e = [ev(EventKind::OneBatch, 50, [900, 50, 850, (20u64 << 32) | 30])];
        let v = one_batch(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("90.0 barrier calls a frame saved"), "{}", v[0].title);
        assert!(v[0].what.contains("3.0 in a state list made anyway, 2.0 in a state list made for them"), "{}", v[0].what);
        let e = [ev(EventKind::OneBatch, 50, [100, 0, 10, 200u64 << 32])];
        assert_eq!(one_batch(&view(&e))[0].severity, Severity::Warning);
    }

    /// Leading barriers in the joint before their part (the high half of
    /// the third field) are told, and count as placed without a list.
    #[test]
    fn leads_in_joints_told_and_not_warned() {
        let e = [ev(EventKind::OneBatch, 50, [100, 0, 10 | (120u64 << 32), 100u64 << 32])];
        let v = one_batch(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("1.0 at the end of the list before, 12.0 in the joint before their part"), "{}", v[0].what);
        // (Only joints: still told.)
        let e = [ev(EventKind::OneBatch, 50, [0, 0, 120u64 << 32, 0])];
        assert_eq!(one_batch(&view(&e)).len(), 1);
    }

    /// Small gains 4: the global barriers folded into the one before them
    /// (the high half of the second field) are told beside the changes
    /// chained.
    #[test]
    fn globals_folded_told() {
        let e = [ev(EventKind::OneBatch, 50, [100, 50 | (30u64 << 32), 10, 0])];
        let v = one_batch(&view(&e));
        assert!(v[0].what.contains("5.0 changes chained, 3.0 global barriers folded into the one before"), "{}", v[0].what);
    }

    /// Small gains 4: leading barriers given to a submission again without
    /// a copy (the high half of the first field) are told.
    #[test]
    fn leads_shared_told() {
        let e = [ev(EventKind::OneBatch, 50, [100 | (20u64 << 32), 0, 10, 0])];
        let v = one_batch(&view(&e));
        assert!(v[0].title.starts_with("10.0 barrier calls a frame saved"), "{}", v[0].title);
        assert!(v[0].what.contains("2.0 given to a submission again without a copy"), "{}", v[0].what);
    }

    #[test]
    fn calls_told_and_starvation_warned() {
        let e = [ev(EventKind::HoldFed, 50, [31, 2, 120, 40])];
        let v = hold_fed(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("3.1 calls to the drawing queue a frame"), "{}", v[0].title);
        let e = [ev(EventKind::HoldFed, 50, [31, 2, 900, 40])];
        let v = hold_fed(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].next[0].contains("MUD_JOIN_HOLD=750"));
    }

    #[test]
    fn compares_told_by_what_read_them() {
        assert!(compare_need(&view(&[])).is_empty());
        assert!(compare_need(&view(&[ev(EventKind::CompareNeed, 50, [0; 4])])).is_empty());
        // 5 a frame: 1 landed, 0.5 waited, 3.5 read by nothing.
        let e = [ev(EventKind::CompareNeed, 50, [50, 10, 5, 35])];
        let v = compare_need(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("5.0 compares a frame after the submissions' lists: 3.5 with nothing"), "{}", v[0].title);
        assert!(v[0].what.contains("by a landing 1.0, by a waited copy-back 0.5, by nothing 3.5 (70%)"), "{}", v[0].what);
        assert!(v[0].next[0].contains("S4 step 2"));
        // Mostly landed first: no next step.
        let e = [ev(EventKind::CompareNeed, 50, [50, 40, 0, 10])];
        assert!(compare_need(&view(&e))[0].next.is_empty());
    }
}
