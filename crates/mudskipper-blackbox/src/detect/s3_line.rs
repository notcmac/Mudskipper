//! Lane s3-line (2026-12-21): the submitting line's own time.
//!
//! - `line_wide` (event 475, the GPU crate's `shadow::linewide`): the line's
//!   flushes of refreshes with `MUD_LINE_WIDE` on (more kept threads) and
//!   off, their wall time a flush and how many threads' worth of work went
//!   on at once. Info with the two sides; a warning when the flushes took
//!   longer on than off (the extra threads cost more than they gave). Since
//!   2026-12-22 it no longer sends the reader to an A/B of the switch
//!   ([`LINE_WIDE_LOST`]): it says when the flush is not bound by the count
//!   of threads, and what would reopen the switch ([`LINE_WIDE_REOPENS`]).
//! - `close_beside` (event 476, `host::closebeside`): the game's lists
//!   closed beside the line (`MUD_CLOSE_BESIDE`), what they took on the
//!   kept threads and what was left on the line (marking them, waiting for
//!   them after its last fills). A warning when the line's share is above
//!   the 0.31 ms a frame the closes took it before.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::EventKind;

/// What the line spent closing the game's lists itself before (play-1797831780: 0.31-0.32 ms a frame).
pub const LINE_CLOSES_BEFORE_MS: f64 = 0.31;

/// Why `MUD_LINE_WIDE` is no longer proposed (2026-12-22): it failed this
/// detector's own measure in all three drives that turned it by `MUD_AB`. A
/// flush took the same wall time on 10 kept threads as on 6 (176/177,
/// 193/186 and 210/211 µs) while 4.8-5.7 threads' worth of work went on at
/// once against 4.1-4.4: more of the fast cores' time for the same flush.
/// The switch stays, off.
pub const LINE_WIDE_LOST: &str = "MUD_LINE_WIDE is tried and lost (sessions 1797838426, 1797881832, 1797890253: 176/177, 193/186, \
                                  210/211 µs a flush on 10 threads against 6, with more threads' worth of work at once)";

/// A flush's wall time on against off at or under which the switch would be
/// worth another look (with the title's own threads no slower).
pub const LINE_WIDE_REOPENS: f64 = 0.85;

/// Whether the flush is not bound by the count of threads: its wall time
/// within 5 % either way while over half a thread's worth more work went on
/// at once. Pure.
pub fn not_thread_bound(each_on: f64, each_off: f64, wide_on: f64, wide_off: f64) -> bool {
    each_off > 0.0 && (each_on - each_off).abs() / each_off < 0.05 && wide_on - wide_off > 0.5
}

/// The line's flushes by `MUD_LINE_WIDE`'s phase.
pub fn line_wide(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::LineWide).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    // [on, off] of flushes, wall µs, own µs.
    let sum = |i: usize, half: usize| events.iter().map(|e| unpack_u32x2(e.p[i])[half]).sum::<u64>() as f64;
    let (n_on, n_off) = (sum(0, 0), sum(0, 1));
    if n_on + n_off == 0.0 {
        return Vec::new();
    }
    let (wall_on, wall_off) = (sum(1, 0), sum(1, 1));
    let (own_on, own_off) = (sum(2, 0), sum(2, 1));
    let [helpers, usual] = unpack_u32x2(last.p[3]);
    let each = |wall: f64, n: f64| if n > 0.0 { wall / n } else { 0.0 };
    let wide = |own: f64, wall: f64| if wall > 0.0 { own / wall } else { 0.0 };
    let (each_on, each_off) = (each(wall_on, n_on), each(wall_off, n_off));
    let worse = n_on > 0.0 && n_off > 0.0 && each_on > each_off;
    let side = |n: f64, e: f64, w: f64| if n > 0.0 { format!("{e:.0} µs a flush ({w:.1}x)") } else { "none".into() };
    let mut v = Verdict::new(
        if worse { Severity::Warning } else { Severity::Info },
        format!(
            "the line's flushes on {helpers} kept threads: {} on, {} off ({usual} threads)",
            side(n_on, each_on, wide(own_on, wall_on)),
            side(n_off, each_off, wide(own_off, wall_off)),
        ),
    );
    v.what = format!(
        "Over {} lines: on (MUD_LINE_WIDE, {helpers} kept threads) {n_on:.0} flushes, {:.1} ms of wall time for {:.1} ms of the \
         refreshes' own; off ({usual}) {n_off:.0} flushes, {:.1} ms for {:.1} ms. A flush's wall time is the line's own time in \
         the lists' steps (the refreshes in front of the lists, the last refreshes).",
        events.len(),
        wall_on / 1000.0,
        own_on / 1000.0,
        wall_off / 1000.0,
        own_off / 1000.0,
    );
    v.cause = if worse {
        "the extra kept threads took the fast cores from other work (the title's job workers, our translators) more than they shared the flush".into()
    } else {
        "the line's refreshes shared over more kept threads: the same refreshes, each of a copy of its own".into()
    };
    let both = n_on > 0.0 && n_off > 0.0;
    if both && not_thread_bound(each_on, each_off, wide(own_on, wall_on), wide(own_off, wall_off)) {
        v.next.push(format!(
            "the flush is not bound by the count of threads: {:.1} more threads' worth of work at once for the same wall time. \
             Keep MUD_LINE_WIDE off ({LINE_WIDE_LOST}); what bounds the flush is its tail (its last refresh begins late) or \
             memory: see the lists' steps' flush times",
            wide(own_on, wall_on) - wide(own_off, wall_off),
        ));
    } else if worse || (both && each_on > each_off * LINE_WIDE_REOPENS) {
        v.next.push(format!(
            "Keep MUD_LINE_WIDE off: {LINE_WIDE_LOST}; only a flush at {:.0}% of the off side's wall time or under would reopen it",
            LINE_WIDE_REOPENS * 100.0
        ));
    } else if both {
        v.next.push(format!(
            "a flush took {:.0}% of the off side's wall time here, under the {:.0}% that reopens the switch ({LINE_WIDE_LOST}): \
             before anything, see that the title's own threads were no slower in the on phases, and that MUD_FLUSH_PREWAKE \
             was off (with it the off phases keep the extra threads awake too)",
            each_on / each_off * 100.0,
            LINE_WIDE_REOPENS * 100.0
        ));
    } else if n_on > 0.0 {
        v.next.push(format!("turn MUD_LINE_WIDE off: {LINE_WIDE_LOST}"));
    }
    v.confidence = 0.75;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "line_wide".into();
    vec![v]
}

/// The game's lists closed beside the line.
pub fn close_beside(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::CloseBeside).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let frames: u64 = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1);
    let f = frames as f64;
    let closed = events.iter().map(|e| e.p[0]).sum::<u64>() as f64 / f;
    let threads_ms = events.iter().map(|e| e.p[1]).sum::<u64>() as f64 / 1000.0 / f;
    let mark_ms = events.iter().map(|e| unpack_u32x2(e.p[2])[0]).sum::<u64>() as f64 / 1000.0 / f;
    let wait_ms = events.iter().map(|e| unpack_u32x2(e.p[2])[1]).sum::<u64>() as f64 / 1000.0 / f;
    let line_ms = mark_ms + wait_ms;
    let worse = line_ms > LINE_CLOSES_BEFORE_MS;
    let mut v = Verdict::new(
        if worse { Severity::Warning } else { Severity::Info },
        format!(
            "the game's lists closed beside the line: {closed:.0} a frame, {threads_ms:.2} ms on the kept threads, the line {line_ms:.2} ms"
        ),
    );
    v.what = format!(
        "Over {frames} frames ({} lines): {closed:.1} lists a frame closed on the kept threads (MUD_CLOSE_BESIDE) in {threads_ms:.3} ms; \
         the line {mark_ms:.3} ms marking them closed and {wait_ms:.3} ms waiting for them after its last fills and refreshes \
         (it closed them itself in {LINE_CLOSES_BEFORE_MS:.2} ms a frame before, play-1797831780).",
        events.len(),
    );
    v.cause = if worse {
        "the line waited for the closes after its last fills: they were queued behind other work on the kept threads".into()
    } else {
        "the driver's closes of the game's lists left to their submission, done beside the line's last fills".into()
    };
    if worse {
        v.next.push("Keep MUD_CLOSE_BESIDE off; or try it with MUD_LINE_POOL (the line's own kept threads)".into());
    }
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "close_beside".into();
    vec![v]
}

/// The line's refresh steps through the memo (`MUD_ADD_MEMO`).
pub fn add_memo(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::AddMemo).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let frames: u64 = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1);
    let sum = |i: usize| events.iter().map(|e| e.p[i]).sum::<u64>() as f64;
    let adds = sum(0);
    if adds == 0.0 {
        return Vec::new();
    }
    let pct = |n: f64| n * 100.0 / adds;
    let (ahead, covered, index) = (pct(sum(1)), pct(sum(2)), pct(sum(3)));
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "the line's refresh steps through the memo: {:.0} a frame, {ahead:.0} % answered in front, {index:.0} % by place",
            adds / frames as f64
        ),
    );
    v.what = format!(
        "Over {frames} frames ({} lines): {:.0} refresh steps a frame added with MUD_ADD_MEMO on; {ahead:.1} % answered by the memo \
         of the range done in front, {covered:.1} % passed over as done in front, {index:.1} % answered by the memo of their \
         pending refresh's place. Each answer saved a lookup in a hash table; the line ms is in the A/B table.",
        events.len(),
        adds / frames as f64,
    );
    v.cause = "the steps of a list come in runs on the same copy, mostly inside what the flush in front did".into();
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "add_memo".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2 as pk;
    use crate::schema::EventRec;

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 1000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_the_events() {
        assert!(line_wide(&view(&[])).is_empty());
        assert!(close_beside(&view(&[])).is_empty());
        assert!(line_wide(&view(&[ev(EventKind::LineWide, 5, 50, [0, 0, 0, pk(10, 6)])])).is_empty());
    }

    #[test]
    fn the_phases_are_compared() {
        // On: 100 flushes in 15 ms for 70 ms of work; off: 100 in 20 ms for 70 ms.
        let e = [ev(EventKind::LineWide, 5, 50, [pk(100, 100), pk(15_000, 20_000), pk(70_000, 70_000), pk(10, 6)])];
        let v = line_wide(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("on 10 kept threads: 150 µs a flush (4.7x) on, 200 µs a flush (3.5x) off (6 threads)"), "{}", v[0].title);
        // Slower on: a warning.
        let e = [ev(EventKind::LineWide, 5, 50, [pk(100, 100), pk(25_000, 20_000), pk(70_000, 70_000), pk(10, 6)])];
        let v = line_wide(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].next[0].starts_with("Keep MUD_LINE_WIDE off"), "{:?}", v[0].next);
    }

    /// The switch lost on this detector's own measure (2026-12-22): no text
    /// sends the reader to an A/B of it any more.
    #[test]
    fn the_lost_switch_is_not_proposed() {
        let next = |on_us: u64, off_us: u64, own_on: u64, own_off: u64| {
            let e = [ev(EventKind::LineWide, 5, 50, [pk(1000, 1000), pk(on_us, off_us), pk(own_on, own_off), pk(10, 6)])];
            let v = line_wide(&view(&e));
            assert_eq!(v[0].next.len(), 1, "{:?}", v[0].next);
            assert!(!v[0].next[0].contains("MUD_AB") && !v[0].next[0].contains("MUD_LINE_WIDE=8"), "{}", v[0].next[0]);
            (v[0].severity, v[0].next[0].clone())
        };
        // Session 1797881832: 193 against 186 µs a flush, 5.7x against 4.4x.
        let (severity, n) = next(193_000, 186_000, 1_100_100, 818_400);
        assert_eq!(severity, Severity::Warning, "longer on than off still warns");
        assert!(n.starts_with("the flush is not bound by the count of threads: 1.3 more threads' worth") && n.contains("tried and lost"), "{n}");
        assert!(not_thread_bound(193.0, 186.0, 5.7, 4.4) && not_thread_bound(176.0, 177.0, 4.8, 4.1));
        assert!(!not_thread_bound(150.0, 200.0, 4.7, 3.5) && !not_thread_bound(186.0, 186.0, 4.4, 4.4));
        // 10 % less on: not the 15 % that reopens it.
        let (severity, n) = next(180_000, 200_000, 700_000, 700_000);
        assert_eq!(severity, Severity::Info);
        assert!(n.starts_with("Keep MUD_LINE_WIDE off") && n.contains("85%"), "{n}");
        // 25 % less on: what would reopen it, with its conditions.
        let (_, n) = next(150_000, 200_000, 700_000, 700_000);
        assert!(n.starts_with("a flush took 75% of the off side's wall time") && n.contains("MUD_FLUSH_PREWAKE"), "{n}");
        // On alone: turned off.
        let e = [ev(EventKind::LineWide, 5, 50, [pk(100, 0), pk(15_000, 0), pk(70_000, 0), pk(10, 6)])];
        assert!(line_wide(&view(&e))[0].next[0].starts_with("turn MUD_LINE_WIDE off"));
    }

    #[test]
    fn the_closes_are_weighed_against_the_line_before() {
        // 10 frames: 2,500 lists, 1.5 ms on the threads, 0.2 ms marking, 0.3 waiting.
        let e = [ev(EventKind::CloseBeside, 5, 10, [2_500, 1_500, pk(200, 300), 70])];
        let v = close_beside(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("250 a frame, 0.15 ms on the kept threads, the line 0.05 ms"), "{}", v[0].title);
        let e = [ev(EventKind::CloseBeside, 5, 10, [2_500, 1_500, pk(200, 4_000), 70])];
        assert_eq!(close_beside(&view(&e))[0].severity, Severity::Warning);
    }
}

#[cfg(test)]
mod memo_tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    #[test]
    fn the_memo_is_told() {
        let view = |e: &[EventRec]| add_memo(&View { frames: &[], events: e, history: &[], source: Source::None, online: false });
        assert!(view(&[]).is_empty());
        let e = [EventRec { id: 1, us: 1000, frame: 1, kind: EventKind::AddMemo as u16, aux: 10, p: [200_000, 150_000, 160_000, 30_000], ..Default::default() }];
        let v = view(&e);
        assert!(v[0].title.contains("20000 a frame, 75 % answered in front, 15 % by place"), "{}", v[0].title);
    }
}

/// The refreshes in front of the lists beside the line (`MUD_FRONT_OVERLAP`).
pub fn front_overlap(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::FrontOverlap).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let frames: u64 = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1);
    let f = frames as f64;
    let fronts = events.iter().map(|e| e.p[0]).sum::<u64>() as f64;
    if fronts == 0.0 {
        return Vec::new();
    }
    let half = |i: usize, h: usize| events.iter().map(|e| unpack_u32x2(e.p[i])[h]).sum::<u64>() as f64;
    let (beside_ms, wait_ms) = (half(1, 0) / 1000.0 / f, half(1, 1) / 1000.0 / f);
    let (title, shaders, doors, passed) = (half(2, 0) / f, half(2, 1) / f, half(3, 0) / f, half(3, 1) / f);
    // Little gained: the line joined at once, nearly all of the flush waited.
    let little = beside_ms < 0.25 * (beside_ms + wait_ms);
    let mut v = Verdict::new(
        if little { Severity::Warning } else { Severity::Info },
        format!("the refreshes in front beside the line: {beside_ms:.2} ms a frame of the line's work beside them, {wait_ms:.2} ms waited at the join"),
    );
    v.what = format!(
        "Over {frames} frames ({} lines): {:.1} flushes a frame handed to the kept threads (MUD_FRONT_OVERLAP); the line worked \
         {beside_ms:.2} ms beside them and waited {wait_ms:.2} ms at the join; joined at a title step {title:.1} a frame, at \
         shaders' writes or textures {shaders:.1}, at the fills, flushes or the end {doors:.1}; {passed:.0} refresh steps passed beside.",
        events.len(),
        fronts / f,
    );
    v.cause = if little {
        "the first lists of a submission hold steps that touch what the refreshes touch (copies, shaders' writes, textures): the line joins at once".into()
    } else {
        "the line's walk of the steps and the preludes ran beside the refreshes in front".into()
    };
    if little {
        v.next.push("Keep MUD_FRONT_OVERLAP off; the joins by kind say which steps come first".into());
    }
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "front_overlap".into();
    vec![v]
}

#[cfg(test)]
mod front_tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2 as pk;
    use crate::schema::EventRec;

    #[test]
    fn the_overlap_is_weighed() {
        let view = |e: &[EventRec]| front_overlap(&View { frames: &[], events: e, history: &[], source: Source::None, online: false });
        assert!(view(&[]).is_empty());
        let ev = |p| [EventRec { id: 1, us: 1000, frame: 1, kind: EventKind::FrontOverlap as u16, aux: 10, p, ..Default::default() }];
        let v = view(&ev([70, pk(20_000, 8_000), pk(40, 20), pk(10, 9_000)]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("2.00 ms a frame of the line's work beside them, 0.80 ms waited"), "{}", v[0].title);
        let v = view(&ev([70, pk(1_000, 30_000), pk(60, 10), pk(0, 50)]));
        assert_eq!(v[0].severity, Severity::Warning);
    }
}

/// The refreshes in front waited for by copy (`MUD_FRONT_BY_COPY`): with
/// event 478, the line's own work beside the flush (its time beside less
/// its waits by copy) against the goal of 1.5 ms a frame.
pub fn front_by_copy(view: &View<'_>) -> Vec<Verdict> {
    const GOAL_MS: f64 = 1.5;
    let events: Vec<_> = view.events_of(EventKind::FrontByCopy).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let frames = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1);
    let f = frames as f64;
    let half = |i: usize, h: usize| events.iter().map(|e| unpack_u32x2(e.p[i])[h]).sum::<u64>() as f64;
    let (copies, stagings) = (half(0, 0) / f, half(0, 1) / f);
    let (no_copy, no_staging) = (half(1, 0) / f, half(1, 1) / f);
    let (wait_ms, ran_ms) = (half(2, 0) / 1000.0 / f, half(2, 1) / 1000.0 / f);
    let pending = events.iter().map(|e| e.p[3]).sum::<u64>() as f64 / f;
    // The same frames' event 478: the line's time from the hand-over to the
    // whole join, and its wait there.
    let overlap: Vec<_> = view
        .events_of(EventKind::FrontOverlap)
        .filter(|e| e.frame >= first.frame && e.frame <= last.frame)
        .collect();
    let of = overlap.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1) as f64;
    let beside = overlap.iter().map(|e| unpack_u32x2(e.p[1])[0]).sum::<u64>() as f64 / 1000.0 / of;
    let joined = overlap.iter().map(|e| unpack_u32x2(e.p[1])[1]).sum::<u64>() as f64 / 1000.0 / of;
    let work = (beside - wait_ms).max(0.0);
    let short = !overlap.is_empty() && work < GOAL_MS;
    let mut v = Verdict::new(
        if short { Severity::Warning } else { Severity::Info },
        format!("the refreshes in front by copy: the line's own work beside them {work:.2} ms a frame (goal {GOAL_MS} ms), {wait_ms:.2} ms waited by copy, {joined:.2} ms at the whole join"),
    );
    v.what = format!(
        "Over {frames} frames ({} lines): {copies:.1} waits a frame for a copy's refresh in front and {stagings:.1} for a staging \
         buffer's, {wait_ms:.2} ms waited ({ran_ms:.2} ms of it doing pieces itself); {no_copy:.1} shaders' writes and \
         {no_staging:.1} textures found none of theirs in front; {pending:.1} whole joins at shaders' writes with a refresh pending. \
         Event 478 the same frames: {beside:.2} ms from the hand-over to the whole join, {joined:.2} ms waited there.",
        events.len(),
    );
    v.cause = if short {
        "the line still waits early: by copy (the big copies' refreshes come first in the lists) or at the first title step".into()
    } else {
        "the line's steps and preludes ran beside the refreshes in front".into()
    };
    if short {
        v.next.push("If the whole join comes at the first title step, start the flush earlier (when the submission is ready)".into());
    }
    v.confidence = 0.75;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "front_by_copy".into();
    vec![v]
}

#[cfg(test)]
mod by_copy_tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2 as pk;
    use crate::schema::EventRec;

    #[test]
    fn the_work_beside_is_weighed_against_the_goal() {
        let view = |e: &[EventRec]| front_by_copy(&View { frames: &[], events: e, history: &[], source: Source::None, online: false });
        assert!(view(&[]).is_empty());
        let ev = |kind: EventKind, p| EventRec { id: 1, us: 1000, frame: 1, kind: kind as u16, aux: 10, p, ..Default::default() };
        // 2.5 ms beside, 0.5 of it waiting by copy: 2.0 ms of work.
        let good = [
            ev(EventKind::FrontByCopy, [pk(30, 20), pk(5, 40), pk(5_000, 1_000), 1]),
            ev(EventKind::FrontOverlap, [56, pk(25_000, 3_000), pk(6, 0), pk(0, 1500)]),
        ];
        let v = view(&good);
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].title.contains("2.00 ms a frame"), "{}", v[0].title);
        let poor = [
            ev(EventKind::FrontByCopy, [pk(30, 20), pk(5, 40), pk(15_000, 1_000), 1]),
            ev(EventKind::FrontOverlap, [56, pk(18_000, 3_000), pk(6, 0), pk(0, 1500)]),
        ];
        assert_eq!(view(&poor)[0].severity, Severity::Warning);
    }
}
