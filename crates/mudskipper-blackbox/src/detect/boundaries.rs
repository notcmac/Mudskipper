//! Lane rw-gaps (2026-12-20): the card's time between lists by boundary
//! (event 270, `list_boundaries`, the GPU crate's `host::costs`) and host
//! ray tracing's whole buffers made and recycled (event 271, `rt_recycle`,
//! the GPU crate's `rt::sparse`, `MUD_RT_RECYCLE`).
//!
//! `list_boundaries`: an info verdict splitting the gaps between lists into
//! changes of list before the game's lists (under 50 µs), longer gaps
//! before them (a call's start, a hold at a queue wait) and the stand at
//! each submission's end (before our compare after the lists), with µs
//! each; a warning when the submission ends cost 0.5 ms a frame or more.
//!
//! `rt_recycle`: the whole buffers host ray tracing made a frame, by class,
//! and those taken from the recycle bin instead; a warning when 0.1 or more
//! a frame were still made (each a wait for the system's paging on every
//! queue).
//!
//! Lane rw-gaps2 (2026-12-20): `list_gap_opens` (event 311) splits the gaps
//! before the game's lists by what opens the list (its barriers, a bare
//! change of list, other) and the calls' first lists; `sent_empty` (event
//! 312) names where the game lists sent with nothing in them were first
//! given work.

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// The events' frames (`aux`, masked) and each field's halves summed
/// weighed by them: (low, high) a frame for each field.
fn halves(events: &[&EventRec], mask: u16) -> (u64, [(f64, f64); 4]) {
    let frames: u64 = events.iter().map(|e| u64::from(e.aux & mask)).sum::<u64>().max(1);
    let mut out = [(0.0, 0.0); 4];
    for e in events {
        let w = f64::from(e.aux & mask);
        for (i, o) in out.iter_mut().enumerate() {
            o.0 += (e.p[i] & 0xffff_ffff) as f64 * w;
            o.1 += (e.p[i] >> 32) as f64 * w;
        }
    }
    (frames, out.map(|(a, b)| (a / frames as f64, b / frames as f64)))
}

/// The submission ends' ms a frame from which `list_boundaries` warns.
const ENDS_WARN_MS: f64 = 0.5;

pub fn list_boundaries(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::ListBoundaries).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let (frames, h) = halves(&events, 0x7fff);
    // (Each field: gaps ×10 low, µs high.)
    let part = |(n10, us): (f64, f64)| (n10 / 10.0, us / 1000.0);
    let (short_n, short_ms) = part(h[0]);
    let (long_n, long_ms) = part(h[1]);
    let (ends_n, ends_ms) = part(h[2]);
    let (held_n, held_ms) = part(h[3]);
    if short_n + long_n + ends_n <= 0.0 {
        return Vec::new();
    }
    let each = |ms: f64, n: f64| if n > 0.0 { ms * 1000.0 / n } else { 0.0 };
    let severity = if ends_ms >= ENDS_WARN_MS { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "between lists: changes into the game's lists {short_ms:.2} ms a frame ({:.1} µs each), submission ends {ends_ms:.2} ms ({:.0} µs each)",
            each(short_ms, short_n),
            each(ends_ms, ends_n),
        ),
    );
    v.what = format!(
        "Over {frames} frames ({} windows), a frame: before the game's lists {short_n:.1} gaps under 50 µs {short_ms:.2} ms ({:.1} µs each), \
         {long_n:.1} of 50 µs or more {long_ms:.2} ms ({:.0} µs each); before our compare after the lists (a submission's end) {ends_n:.1} \
         gaps {ends_ms:.2} ms ({:.0} µs each), {held_n:.1} of them 200 µs or more {held_ms:.2} ms.",
        events.len(),
        each(short_ms, short_n),
        each(long_ms, long_n),
        each(ends_ms, ends_n),
    );
    v.cause = if severity == Severity::Warning {
        "the card stands at each submission's end, after its last game list (the probes: not the compare's barrier nor its list); \
         fewer submissions (joins) or the cause from a capture of one boundary would save it"
            .into()
    } else {
        "the changes of list and the barriers at them; the longer gaps are calls' starts and holds at queue waits (card_held, new_memory)".into()
    };
    v.next.push("Capture one submission boundary in the Radeon GPU Profiler (plan Q4) to name the stand at a submission's end".into());
    v.next.push("Compare card_between_lists_us by MUD_AB phase with MUD_SHADER_COSTS=1".into());
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "gpu:list_boundaries".into();
    vec![v]
}

/// A bare change of list's µs from which `list_gap_opens` says the change
/// itself costs (fewer lists would save it).
const BARE_COSTLY_US: f64 = 4.0;

/// Lane rw-gaps2 (2026-12-20): the gaps before the game's lists by what
/// opens the list (event 311): whether the boundaries' cost follows the
/// game's barrier drains (then fewer lists save nothing) or the change of
/// list itself (then joining lists would). Info.
pub fn list_gap_opens(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::ListGapOpens).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let (frames, h) = halves(&events, 0x7fff);
    let part = |(n10, us): (f64, f64)| (n10 / 10.0, us / 1000.0);
    let (bar_n, bar_ms) = part(h[0]);
    let (bare_n, bare_ms) = part(h[1]);
    let (other_n, other_ms) = part(h[2]);
    let (start_n, start_ms) = part(h[3]);
    if bar_n + bare_n + other_n + start_n <= 0.0 {
        return Vec::new();
    }
    let each = |ms: f64, n: f64| if n > 0.0 { ms * 1000.0 / n } else { 0.0 };
    let (bar_us, bare_us) = (each(bar_ms, bar_n), each(bare_ms, bare_n));
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "before the game's lists: opened by barriers {bar_ms:.2} ms a frame ({bar_us:.1} µs each), bare changes {bare_ms:.2} ms ({bare_us:.1} µs each), \
             calls' first lists {start_ms:.2} ms"
        ),
    );
    v.what = format!(
        "Over {frames} frames ({} windows), a frame, inside a call: {bar_n:.1} lists opened by the game's barriers {bar_ms:.2} ms ({bar_us:.1} µs each), \
         {bare_n:.1} opened by work at once (a bare change of list) {bare_ms:.2} ms ({bare_us:.1} µs each), {other_n:.1} other (copies, clears, our \
         state changes, nothing timed) {other_ms:.2} ms ({:.1} µs each); at a call's first game list {start_n:.1} gaps {start_ms:.2} ms ({:.0} µs each). \
         Timed runs copy each list's stamps out at its end, which likely keeps one list from overlapping the next: a bare change here is an upper bound for normal play.",
        events.len(),
        each(other_ms, other_n),
        each(start_ms, start_n),
    );
    v.cause = if bare_n > 0.0 && bare_us >= BARE_COSTLY_US {
        format!("a bare change of list costs {bare_us:.1} µs: joining the game's lists (fewer host lists) would save about that per list")
    } else {
        "the boundaries' cost follows the game's barrier drains, not the change of list: fewer lists save little; the barriers' width or \
         the game's own order is the lever"
            .into()
    };
    v.next.push("Compare the bare and barrier-opened µs by MUD_AB phase with MUD_SHADER_COSTS=1".into());
    v.confidence = 0.6;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "gpu:list_gap_opens".into();
    vec![v]
}

/// Lane rw-gaps2 (2026-12-20): the game lists sent with nothing timed or
/// recorded in them, by where they were first given work (event 312): each
/// is a change of list on the card that `MUD_SKIP_EMPTY_LISTS` would leave
/// out had nothing made it more than state. Info; a warning from
/// [`SENT_EMPTY_WARN`] a frame.
pub fn sent_empty(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::SentEmpty).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    // (The windows' frames: once each, from the most's event, rank 0.)
    let frames: u64 = events.iter().filter(|e| e.p[1] == 0).map(|e| e.p[2]).sum::<u64>().max(1);
    let mut by: Vec<(&str, f64)> = Vec::new();
    for e in &events {
        let at = view.string(e.text_id()).unwrap_or("(place not kept)");
        let lists = e.p[0] as f64 / 10.0 * e.p[2] as f64;
        match by.iter_mut().find(|b| b.0 == at) {
            Some(b) => b.1 += lists,
            None => by.push((at, lists)),
        }
    }
    by.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let per = |n: f64| n / frames as f64;
    let all: f64 = by.iter().map(|b| b.1).sum();
    if all <= 0.0 {
        return Vec::new();
    }
    let severity = if per(all) >= SENT_EMPTY_WARN { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(severity, format!("{:.1} game lists a frame sent with nothing timed or recorded in them", per(all)));
    let listed: Vec<String> = by.iter().take(4).map(|(at, n)| format!("{at} {:.1}", per(*n))).collect();
    v.what = format!(
        "Over {frames} frames ({} events), a frame, by where each was first given work (the call that made it more than state): {}.",
        events.len(),
        listed.join(", ")
    );
    v.cause = "a call through the list that is not state alone (a query, a marker, a barrier folded to nothing, a command through \
               Deref) keeps the list from being left out; each is a change of list on the card"
        .into();
    v.next.push("Read the place named first: if it records nothing the card must run, mark it quiet so the list is left out".into());
    v.confidence = 0.6;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "gpu:sent_empty".into();
    vec![v]
}

/// Lists a frame from which `sent_empty` warns.
const SENT_EMPTY_WARN: f64 = 10.0;

/// Whole buffers made a frame from which `rt_recycle` warns.
const MADE_WARN: f64 = 0.1;

pub fn rt_recycle(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::RtRecycle).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let on = events.iter().any(|e| e.aux & 0x4000 != 0);
    let (frames, h) = halves(&events, 0x3fff);
    let (positions, structures) = (h[0].0 / 10.0, h[0].1 / 10.0);
    let (prebuilt, work) = (h[1].0 / 10.0, h[1].1 / 10.0);
    let (taken, put) = (h[2].0 / 10.0, h[2].1 / 10.0);
    let let_go = h[3].1 / 10.0;
    let kb = events.iter().map(|e| e.p[3] & 0xffff_ffff).max().unwrap_or(0);
    let made = positions + structures + prebuilt + work;
    if made + taken + put <= 0.0 {
        return Vec::new();
    }
    let severity = if made >= MADE_WARN { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("host ray tracing made {made:.2} whole buffers a frame (each a wait for the system's paging), {taken:.2} taken from the recycle bin"),
    );
    v.what = format!(
        "Over {frames} frames ({} lines), a frame: made {made:.2} (positions {positions:.2}, structures {structures:.2}, prebuilt {prebuilt:.2}, \
         work {work:.2}); MUD_RT_RECYCLE {}: taken from the bin {taken:.2}, put in it {put:.2}, let go from it {let_go:.2}; the most held {:.1} MB.",
        events.len(),
        if on { "on" } else { "off" },
        kb as f64 / 1024.0,
    );
    v.cause = if severity == Severity::Warning {
        "builds and compactions free and make committed buffers in steady play: each new one is mapped by the paging queue and every \
         queue's next submission waits for it (card_held)"
            .into()
    } else {
        "few whole buffers made: the builds reuse their memory".into()
    };
    if severity == Severity::Warning && !on {
        v.next.push("A/B MUD_RT_RECYCLE (MUD_AB=<s>,MUD_RT_RECYCLE with MUD_SHADER_COSTS=1): judge card_us and card_held".into());
    }
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "gpu:rt_recycle".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2 as pk;

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 1000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_the_events() {
        assert!(list_boundaries(&view(&[])).is_empty());
        assert!(rt_recycle(&view(&[])).is_empty());
        assert!(list_boundaries(&view(&[ev(EventKind::ListBoundaries, 5, 50, [0; 4])])).is_empty());
    }

    #[test]
    fn boundaries_told_and_costly_ends_warned() {
        // 220 short gaps of 4.5 µs, 2 long of 150, 6 ends of 145 (1 of 200+).
        let e = [ev(EventKind::ListBoundaries, 5, 50, [pk(2200, 990), pk(20, 300), pk(60, 870), pk(10, 250)])];
        let v = list_boundaries(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("changes into the game's lists 0.99 ms a frame (4.5 µs each), submission ends 0.87 ms (145 µs each)"), "{}", v[0].title);
        assert!(v[0].what.contains("2.0 of 50 µs or more 0.30 ms (150 µs each)"), "{}", v[0].what);
        assert!(v[0].what.contains("1.0 of them 200 µs or more 0.25 ms"), "{}", v[0].what);
        let e = [ev(EventKind::ListBoundaries, 5, 50, [pk(2200, 990), 0, pk(60, 300), 0])];
        assert_eq!(list_boundaries(&view(&e))[0].severity, Severity::Info);
    }

    #[test]
    fn rt_buffers_made_warned_and_recycled_told() {
        // Off: 0.3 a frame made (work 0.2), nothing recycled.
        let e = [ev(EventKind::RtRecycle, 5, 100, [pk(0, 1), pk(0, 2), 0, 0])];
        let v = rt_recycle(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("host ray tracing made 0.30 whole buffers a frame"), "{}", v[0].title);
        assert!(v[0].what.contains("MUD_RT_RECYCLE off"), "{}", v[0].what);
        assert!(v[0].next[0].contains("MUD_RT_RECYCLE"));
        // On: few made, most taken from the bin.
        let e = [ev(EventKind::RtRecycle, 5, 100 | 0x4000, [0, pk(0, 0), pk(3, 3), pk(65536, 0)])];
        let v = rt_recycle(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("MUD_RT_RECYCLE on: taken from the bin 0.30, put in it 0.30"), "{}", v[0].what);
        assert!(v[0].what.contains("the most held 64.0 MB"), "{}", v[0].what);
    }

    #[test]
    fn list_gap_opens_tells_drains_from_bare_changes() {
        assert!(list_gap_opens(&view(&[])).is_empty());
        // (A frame: 100 barrier-opened gaps 0.8 ms, 80 bare 0.16 ms, 20 other 0.1 ms, 4 call starts 0.4 ms.)
        let e = [ev(EventKind::ListGapOpens, 5, 50, [pk(1000, 800), pk(800, 160), pk(200, 100), pk(40, 400)])];
        let v = list_gap_opens(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("opened by barriers 0.80 ms a frame (8.0 µs each), bare changes 0.16 ms (2.0 µs each)"), "{}", v[0].title);
        assert!(v[0].cause.contains("barrier drains"), "{}", v[0].cause);
        let e = [ev(EventKind::ListGapOpens, 5, 50, [pk(1000, 800), pk(800, 480), 0, 0])];
        assert!(list_gap_opens(&view(&e))[0].cause.contains("6.0 µs"));
    }

    #[test]
    fn sent_empty_sums_the_places_over_the_windows() {
        assert!(sent_empty(&view(&[])).is_empty());
        // (Two windows of 50 frames: 30 then 10 lists a frame from the one
        // place, its name not kept.)
        let e = [ev(EventKind::SentEmpty, 5, 0, [300, 0, 50, 0]), ev(EventKind::SentEmpty, 9, 0, [100, 0, 50, 0])];
        let v = sent_empty(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("20.0 game lists a frame"), "{}", v[0].title);
        assert!(v[0].what.contains("(place not kept) 20.0"), "{}", v[0].what);
    }
}
