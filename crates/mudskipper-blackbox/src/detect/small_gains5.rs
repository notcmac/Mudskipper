//! Rewrite small gains 5 (2026-12-20): the readback objects' copies at the
//! end of the compare's list (`MUD_READBACKS_IN_COMPARE`, event
//! `readbacks_merged`), the timed lists' timestamps in slabs (`stamp_slabs`),
//! folds cloned for lists submitted again (`fold_clone`), the folds joined
//! beside the line (`MUD_JOIN_AHEAD`, `join_ahead`) and `MUD_AB`'s switches
//! looked up once per call site (`ab_picks`).

use super::{Severity, Verdict, View};
use crate::schema::EventKind;

/// The frames the events cover: their `aux`'s sum, at least one.
fn frames_of<'a>(events: impl Iterator<Item = &'a crate::schema::EventRec>) -> u64 {
    events.map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1)
}

/// The first and last event's frames and times on a verdict.
fn span(v: &mut Verdict, events: &[&crate::schema::EventRec]) {
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
}

/// Lists of copies still made a frame, with the switch on, from which the
/// verdict warns.
const OWN_WARN: f64 = 0.5;

/// One verdict where readback objects' copies went behind submissions:
/// the lists saved a frame (in the compare's list, in the game's last list)
/// against those still made; with the switch off, the lists it would save.
pub fn readbacks_merged(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::ReadbacksMerged).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let frames = frames_of(events.iter().copied());
    let in_compare: u64 = events.iter().map(|e| e.p[0] & 0xFFFF_FFFF).sum();
    let in_tail: u64 = events.iter().map(|e| e.p[0] >> 32).sum();
    let own: u64 = events.iter().map(|e| e.p[1]).sum();
    let on = events.iter().any(|e| e.p[3] != 0);
    let per = |n: u64| n as f64 / frames as f64;
    let saved = in_compare + in_tail;
    let severity = if on && per(own) >= OWN_WARN { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        if on {
            format!("readback copies at the compare's end (MUD_READBACKS_IN_COMPARE): {:.2} lists a frame saved, {:.2} still made", per(saved), per(own))
        } else {
            format!(
                "readback copies in a list of their own at each submission's end: {:.2} a frame (MUD_READBACKS_IN_COMPARE off)",
                per(own)
            )
        },
    );
    v.what = format!(
        "over {frames} frames: copies at the end of the compare's list {in_compare}, at the end of the game's last list {in_tail}, in lists of their own {own}"
    );
    v.cause = if !on {
        "each submission ends with the compare's list and then the copies' list: a change of list more on the card".into()
    } else if severity == Severity::Warning {
        "submissions with no compare, a compare on its own queue (MUD_COMPARE_QUEUE) or of another list type keep the copies' own list".into()
    } else {
        "the copies ride at the end of the compare: one change of list fewer at each submission's end".into()
    };
    v.confidence = 0.6;
    span(&mut v, &events);
    v.next.push(
        "compare card ms and the submission ends (list_boundaries) by MUD_AB phase: bench.ps1 -InLaunch MUD_READBACKS_IN_COMPARE with MUD_SHADER_COSTS=1"
            .into(),
    );
    v.key = "speed:readbacks_merged".into();
    vec![v]
}

/// Slabs made a second from which `stamp_slabs` warns (timed runs only).
const SLABS_A_SECOND_WARN: f64 = 1.0;

/// One verdict where timed lists were given places in slabs of timestamps:
/// the places, the slabs made and the allocations saved; a warning from
/// [`SLABS_A_SECOND_WARN`] slabs a second (a timed run still paging).
pub fn stamp_slabs(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::StampSlabs).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let frames = frames_of(events.iter().copied());
    let placed: u64 = events.iter().map(|e| e.p[0]).sum();
    let slabs: u64 = events.iter().map(|e| e.p[1]).sum();
    let bytes: u64 = events.iter().map(|e| e.p[2]).sum();
    let saved: u64 = events.iter().map(|e| e.p[3]).sum();
    let seconds = match (events.first(), events.last()) {
        (Some(a), Some(b)) => ((b.us.saturating_sub(a.us)) as f64 / 1e6).max(1.0),
        _ => 1.0,
    };
    let rate = slabs as f64 / seconds;
    let severity = if rate >= SLABS_A_SECOND_WARN { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("timed lists' timestamps: {placed} lists placed in {slabs} slabs, {saved} allocations (and paging waits) not made"),
    );
    v.what = format!(
        "over {frames} frames: {:.2} lists placed a frame, {slabs} slabs made ({:.1} MB of read-back buffers, {rate:.2} a second)",
        placed as f64 / frames as f64,
        bytes as f64 / (1 << 20) as f64
    );
    v.cause = if severity == Severity::Warning {
        "the title kept making new host lists fast: each slab is still one allocation every queue waits for".into()
    } else {
        "one allocation per 32 new timed lists instead of one each: the timed run's card times carry fewer paging waits of its own".into()
    };
    v.confidence = 0.6;
    span(&mut v, &events);
    v.next.push("compare card_held and new_memory of a timed run (MUD_SHADER_COSTS=1) against an untimed one".into());
    v.key = "measure:stamp_slabs".into();
    vec![v]
}

/// Folds missed a frame (submissions of a list again folded on the line)
/// from which `fold_clone` warns.
const MISSED_WARN: f64 = 1.0;

/// One verdict where folds from the lists' close were cloned, served again
/// or missed by lists submitted again (event 297, ×10 a frame).
pub fn fold_clone(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::FoldClone).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let frames = frames_of(events.iter().copied());
    // (Each field ×10 a frame over its event's frames: weighed back.)
    let mean = |i: usize| events.iter().map(|e| e.p[i] as f64 * f64::from(e.aux & 0x7fff)).sum::<f64>() / 10.0 / frames as f64;
    let (cloned, again, missed) = (mean(0), mean(1), mean(2));
    let marked: u64 = events.iter().map(|e| e.p[3]).sum();
    let severity = if missed >= MISSED_WARN { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("lists submitted again: {again:.2} folds a frame served from a kept clone, {missed:.2} still folded on the line"),
    );
    v.what = format!("over {frames} frames: {cloned:.2} folds cloned a frame, {again:.2} served again, {missed:.2} missed; {marked} lists marked as submitted again");
    v.cause = if severity == Severity::Warning {
        "lists submitted again whose fold was taken (first seen, or their steps grew between the submissions): folded on the line".into()
    } else {
        "a list submitted again takes a clone of its fold and leaves it for the next submission".into()
    };
    v.confidence = 0.6;
    span(&mut v, &events);
    v.next.push("read pre_ask's line part (event 267) by MUD_AB phase with MUD_FOLD_AT_CLOSE".into());
    v.key = "cpu:fold_clone".into();
    vec![v]
}

/// One verdict where plans joined their folds beside the line
/// (`MUD_JOIN_AHEAD`, event 298): used against fell back, the joining
/// beside a frame; a warning on any mismatch with the line's join.
pub fn join_ahead(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::JoinAhead).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let frames = events.iter().map(|e| u64::from(e.aux & crate::schema::AUX_FRAMES)).sum::<u64>().max(1);
    let mean = |i: usize, scale: f64| events.iter().map(|e| e.p[i] as f64 * f64::from(e.aux & crate::schema::AUX_FRAMES)).sum::<f64>() / scale / frames as f64;
    let (used, fell_back, beside_us) = (mean(0, 10.0), mean(1, 10.0), mean(3, 1.0));
    let checks: u64 = events.iter().map(|e| e.p[2] & 0xFFFF_FFFF).sum();
    let mismatches: u64 = events.iter().map(|e| e.p[2] >> 32).sum();
    let severity = if mismatches > 0 { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("folds joined beside the line (MUD_JOIN_AHEAD): {used:.2} plans a frame used it, {fell_back:.2} joined on the line"),
    );
    v.what = format!("over {frames} frames: {beside_us:.0} µs a frame of joining beside; checks against the line's join {checks}, mismatches {mismatches}");
    v.cause = if mismatches > 0 {
        "a join beside differed from the line's (the line's was used): a fold changed between its join and its take".into()
    } else if fell_back > used {
        "most plans had a fold made on the line (steps changed, a list's lock held, few steps): the line joined as before".into()
    } else {
        "the join moved off the line: the line only orders the copies joined".into()
    };
    v.confidence = 0.6;
    span(&mut v, &events);
    v.next.push("compare pre_ask's join part (event 267) and the line ms by MUD_AB phase: bench.ps1 -InLaunch MUD_JOIN_AHEAD".into());
    v.key = "cpu:join_ahead".into();
    vec![v]
}

/// Searches by name a frame from which `ab_picks` warns.
const SEARCHES_WARN: f64 = 10.0;

/// One verdict in A/B runs: the switches still searched by name at their
/// calls a frame (event 299) against the sites that look their bit up
/// once; a warning from [`SEARCHES_WARN`] a frame (the A/B's phases then
/// carry work plain runs do not).
pub fn ab_picks(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::AbPicks).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let frames = frames_of(events.iter().copied());
    let searches: u64 = events.iter().map(|e| e.p[0]).sum();
    let sites: u64 = events.iter().map(|e| e.p[1]).sum();
    let switches = events.iter().map(|e| e.p[3]).max().unwrap_or(0);
    let per = searches as f64 / frames as f64;
    let severity = if per >= SEARCHES_WARN { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(severity, format!("A/B run: {per:.1} searches of MUD_AB's switches by name a frame, {sites} call sites looked up once"));
    v.what = format!("over {frames} frames: {searches} searches by name ({switches} switches named in MUD_AB)");
    v.cause = if severity == Severity::Warning {
        "switches read through ab::pick on hot paths: each call searches MUD_AB by name, work a plain run does not do".into()
    } else {
        "the switches' bits are looked up once per call site (ab_pick!, chosen!, toggled!): the phases measure what plain runs do".into()
    };
    v.confidence = 0.5;
    span(&mut v, &events);
    v.next.push("move the hot ab::pick callers to crate::ab_pick! (or chosen!/toggled!)".into());
    v.key = "measure:ab_picks".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn rec(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 20_000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn readbacks_merged_says_saved_and_warns_on_own_lists() {
        let pack = crate::payload::pack_u32x2;
        let good = [rec(EventKind::ReadbacksMerged, 60, 60, [pack(340, 20), 2, 6000, 1])];
        let v = readbacks_merged(&view(&good));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("6.00 lists a frame saved"), "{}", v[0].title);
        let bad = [rec(EventKind::ReadbacksMerged, 60, 60, [pack(60, 0), 300, 1000, 1])];
        assert_eq!(readbacks_merged(&view(&bad))[0].severity, Severity::Warning);
        let off = [rec(EventKind::ReadbacksMerged, 60, 60, [0, 360, 0, 0])];
        let v = readbacks_merged(&view(&off));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("6.00 a frame"), "{}", v[0].title);
        assert!(readbacks_merged(&view(&[])).is_empty());
    }

    #[test]
    fn stamp_slabs_counts_the_allocations_saved() {
        let e = [rec(EventKind::StampSlabs, 60, 60, [64, 2, 4 << 20, 62]), rec(EventKind::StampSlabs, 600, 60, [32, 1, 2 << 20, 31])];
        let v = stamp_slabs(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("96 lists placed in 3 slabs, 93 allocations"), "{}", v[0].title);
        assert!(stamp_slabs(&view(&[])).is_empty());
    }

    #[test]
    fn fold_clone_says_served_and_warns_on_missed() {
        let e = [rec(EventKind::FoldClone, 60, 60, [20, 15, 2, 3])];
        let v = fold_clone(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("1.50 folds a frame served from a kept clone, 0.20 still folded"), "{}", v[0].title);
        let e = [rec(EventKind::FoldClone, 60, 60, [0, 0, 30, 0])];
        assert_eq!(fold_clone(&view(&e))[0].severity, Severity::Warning);
    }

    #[test]
    fn join_ahead_warns_on_a_mismatch() {
        let pack = crate::payload::pack_u32x2;
        let e = [rec(EventKind::JoinAhead, 60, 60, [55, 5, pack(3, 0), 40])];
        let v = join_ahead(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("5.50 plans a frame used it, 0.50 joined on the line"), "{}", v[0].title);
        assert!(v[0].what.contains("40 µs a frame"), "{}", v[0].what);
        let e = [rec(EventKind::JoinAhead, 60, 60, [55, 5, pack(3, 1), 40])];
        assert_eq!(join_ahead(&view(&e))[0].severity, Severity::Warning);
    }

    #[test]
    fn ab_picks_warns_on_many_searches() {
        let e = [rec(EventKind::AbPicks, 60, 60, [120, 140, 2000, 2])];
        let v = ab_picks(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("2.0 searches") && v[0].title.contains("140 call sites"), "{}", v[0].title);
        let e = [rec(EventKind::AbPicks, 60, 60, [6000, 0, 100_000, 2])];
        assert_eq!(ab_picks(&view(&e))[0].severity, Severity::Warning);
    }
}
