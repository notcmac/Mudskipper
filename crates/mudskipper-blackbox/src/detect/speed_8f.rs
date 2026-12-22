//! Lane speed-8f (plan stage 8, 2026-12-19): [`tail_barriers`], the game's
//! lists of barriers alone not sent because their barriers went at the end
//! of the list before (`MUD_TAIL_BARRIERS`, event `tail_barriers`), weighed
//! against the fallbacks (a state list of ours made for them at their
//! place) and the hazards (a list holding others' barriers submitted again).

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{Col, EventKind};

/// What a change into a game list costs the card, µs (lane speed-8d's costs
/// run: 3.16 ms over ~440 changes a frame).
const CHANGE_US: f64 = 7.0;

/// One verdict where the switch was on: lists saved a frame against the
/// fallbacks; a warning where fallbacks outnumber what was saved, a problem
/// for any hazard.
pub fn tail_barriers(view: &View<'_>) -> Vec<Verdict> {
    let tallies: Vec<_> = view.events_of(EventKind::TailBarriers).collect();
    if tallies.is_empty() {
        return Vec::new();
    }
    let tailed: u64 = tallies.iter().map(|e| e.p[0]).sum();
    let joined: u64 = tallies.iter().map(|e| e.p[1]).sum();
    let no_place: u64 = tallies.iter().map(|e| e.p[2]).sum();
    let resent: u64 = tallies.iter().map(|e| unpack_u32x2(e.p[3])[0]).sum();
    let hazards: u64 = tallies.iter().map(|e| unpack_u32x2(e.p[3])[1]).sum();
    let frames: u64 = tallies.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(view.frames.len() as u64).max(1);
    let saved = tailed + joined;
    let fallbacks = no_place + resent;
    let per = |n: u64| n as f64 / frames as f64;
    let card_ms = per(saved) * CHANGE_US / 1000.0;
    let share = fallbacks as f64 / (saved + fallbacks).max(1) as f64 * 100.0;
    let severity = if hazards > 0 {
        Severity::Problem
    } else if fallbacks > saved {
        Severity::Warning
    } else {
        Severity::Info
    };
    let mut v = Verdict::new(
        severity,
        format!(
            "{:.1} barrier lists a frame not sent (MUD_TAIL_BARRIERS): card about -{card_ms:.2} ms; fallbacks {share:.0} %, hazards {hazards}",
            per(saved)
        ),
    );
    v.what = format!(
        "over {frames} frames the game's lists of barriers alone: {tailed} recorded at the end of the list before, {joined} joined to \
         a state list made anyway (saved {:.1} a frame, about {card_ms:.2} ms at ~{CHANGE_US} µs a change of list); fallbacks: \
         {no_place} with no game list open before them, {resent} submitted again without a reset (a state list of ours at their \
         place, as the list itself); {hazards} lists holding others' barriers submitted again.",
        per(saved)
    );
    v.cause = if hazards > 0 {
        "a list that took a later list's barriers at its end ran again: those barriers ran twice; turn MUD_TAIL_BARRIERS off".into()
    } else if fallbacks > saved {
        "most folded lists found no game list open before them (MUD_TAIL_MOVES off for them, a part's first list): no gain".into()
    } else {
        "the same barriers at the same place in the queue, one change of list fewer each".into()
    };
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (tallies.first(), tallies.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    } else if let (Some(a), Some(b)) = (view.frames.first(), view.frames.last()) {
        v.frames = (a.get(Col::Frame), b.get(Col::Frame));
    }
    v.next.push(
        "Compare card_us and card_between_lists_us by MUD_AB phase (MUD_AB=<s>,MUD_TAIL_BARRIERS with MUD_TAIL_MOVES=1 in both)".into(),
    );
    v.key = "speed:tail_barriers".into();
    vec![v]
}

/// One verdict (info) where `MUD_TAIL_PRELUDES` recorded state lists of ours
/// whole at the end of the game's list before: how many a frame, by what
/// they held, and the card time they are worth.
pub fn tail_preludes(view: &View<'_>) -> Vec<Verdict> {
    let tallies: Vec<_> = view.events_of(EventKind::TailPreludes).collect();
    if tallies.is_empty() {
        return Vec::new();
    }
    let sum = |i: usize| tallies.iter().map(|e| e.p[i]).sum::<u64>();
    let (lists, uploads, copies, moves) = (sum(0), sum(1), sum(2), sum(3));
    let frames: u64 = tallies.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(view.frames.len() as u64).max(1);
    let per = |n: u64| n as f64 / frames as f64;
    // (Into a state list of ours: ~4 µs, docs/gpu-plan.md.)
    let card_ms = per(lists) * 4.0 / 1000.0;
    let mut v = Verdict::new(
        Severity::Info,
        format!("{:.1} state lists a frame recorded at the end of the list before (MUD_TAIL_PRELUDES): card about -{card_ms:.2} ms", per(lists)),
    );
    v.what = format!(
        "over {frames} frames {lists} state lists of ours were recorded whole at the end of the game's list before instead of \
         being made: {uploads} with uploads, {copies} with depth twins' copies, {moves} with moves."
    );
    v.cause = "the same commands at the same place in the queue, one change of list fewer each".into();
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (tallies.first(), tallies.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.key = "speed:tail_preludes".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;
    use crate::schema::EventRec;

    fn ev(frame: u32, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 1000, frame, kind: EventKind::TailBarriers as u16, aux: 50, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_the_event() {
        assert!(tail_barriers(&view(&[])).is_empty());
    }

    #[test]
    fn saved_against_fallbacks_and_hazards() {
        let e = [ev(50, [4000, 500, 100, pack_u32x2(0, 0)]), ev(100, [4000, 500, 100, 0])];
        let v = tail_barriers(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("90.0 barrier lists") && v[0].title.contains("-0.63 ms") && v[0].title.contains("fallbacks 2 %"), "{}", v[0].title);
        let e = [ev(50, [10, 0, 400, pack_u32x2(5, 0)])];
        assert_eq!(tail_barriers(&view(&e))[0].severity, Severity::Warning);
        let e = [ev(50, [4000, 0, 0, pack_u32x2(0, 1)])];
        assert_eq!(tail_barriers(&view(&e))[0].severity, Severity::Problem);
    }

    #[test]
    fn whole_state_lists_a_frame() {
        assert!(tail_preludes(&view(&[])).is_empty());
        let mut e = ev(50, [100, 60, 30, 90]);
        e.kind = EventKind::TailPreludes as u16;
        let v = tail_preludes(&view(&[e]));
        assert!(v[0].title.contains("2.0 state lists") && v[0].title.contains("-0.01 ms"), "{}", v[0].title);
    }
}
