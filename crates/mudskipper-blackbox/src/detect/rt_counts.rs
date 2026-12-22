//! Lane bug-rthang (2026-12-21): host ray tracing's replaced programs'
//! indirect group counts, as the clamp read them on the card (the GPU
//! crate's `indirect::rt_counts`).
//!
//! The card was lost (0x887A0006) at the world's first frames in about half
//! of the standing loads with `MUD_RT_HOST=1`; the device-removed data named
//! an indirect dispatch of 3592426e3e9142d8, whose counts a pass of the
//! title's writes.
//!
//! - `rt_dispatch_cap` (385, event 496): records of a replaced program run
//!   empty for asking more groups than a screen needs (`MUD_RT_DISPATCH_CAP`).
//!   A warning with the program and the counts: garbage counts that would
//!   have run, or, if the counts look like a real pass, a cap too low.
//! - `rt_counts` (386, event 495): the counts each program's first
//!   dispatches asked for. Info; a warning when one asked for more than
//!   [`HUGE`] groups (no screen pass of the title's does).
//! - `rt_counts_lost` (387, event 497): the last counts each program's
//!   clamp read when the card was lost. Critical when one of them asked for
//!   more than [`HUGE`] groups (the counts hung the card), else a warning
//!   that the counts look sane (look at the structures it traced instead).

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// Groups no screen pass asks for: 3840x2160 pixels twice over, one thread
/// a pixel, in groups of 64.
pub const HUGE: u64 = 2 * 3840 * 2160 / 64;

/// (hash, x, y, z, the second word of `z_*`, the fourth payload word).
fn counts(e: &EventRec) -> (u64, [u64; 3], u64, u64) {
    let [x, y] = unpack_u32x2(e.p[1]);
    let [z, second] = unpack_u32x2(e.p[2]);
    (e.p[0], [x, y, z], second, e.p[3])
}

fn groups(g: [u64; 3]) -> u64 {
    g[0].saturating_mul(g[1]).saturating_mul(g[2])
}

pub fn rt_dispatch_cap(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtDispatchCap).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    // The last event of each program has its total.
    let mut by: Vec<(u64, [u64; 3], u64, u64)> = Vec::new();
    for e in &events {
        let c = counts(e);
        match by.iter_mut().find(|b| b.0 == c.0) {
            Some(b) => *b = c,
            None => by.push(c),
        }
    }
    let capped: u64 = by.iter().map(|b| b.3).sum();
    let list = by
        .iter()
        .map(|(h, g, cap, n)| {
            let cap = if *cap == 0 { "the screen's bound".to_owned() } else { format!("{cap} groups") };
            format!("{h:016x}: {n} records, the last asked {g:?} ({cap})")
        })
        .collect::<Vec<_>>()
        .join("; ");
    let mut v = Verdict::new(
        Severity::Warning,
        format!("host ray tracing: {capped} indirect dispatches of {} replaced programs asked for more groups than a screen needs, run empty (MUD_RT_DISPATCH_CAP)", by.len()),
    );
    v.what = format!("{list}.");
    v.cause = "the record the title's pass wrote for the dispatch held more than any screen pass asks for: left over or not written yet (garbage), which without the cap runs up to 2^20 groups of a ray-tracing program".into();
    v.next.push("If the counts look like a real pass (near a screen's tiles), raise the cap (MUD_RT_DISPATCH_CAP=<groups>); else find the record's writer: was it dropped or skipped that frame (the log's dropped indirect executions, MUD_RT_DROP_UNBUILT skips)".into());
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "rt_dispatch_cap".into();
    vec![v]
}

pub fn rt_counts(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtCounts).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    // Per program: dispatches told, the largest asked for, the smallest.
    let mut by: Vec<(u64, u64, [u64; 3], [u64; 3])> = Vec::new();
    for e in &events {
        let (h, g, _, _) = counts(e);
        match by.iter_mut().find(|b| b.0 == h) {
            Some(b) => {
                b.1 += 1;
                if groups(g) > groups(b.2) {
                    b.2 = g;
                }
                if groups(g) < groups(b.3) {
                    b.3 = g;
                }
            }
            None => by.push((h, 1, g, g)),
        }
    }
    let huge: Vec<_> = by.iter().filter(|b| groups(b.2) > HUGE).collect();
    let list = by
        .iter()
        .map(|(h, n, most, least)| format!("{h:016x}: {n} dispatches, {least:?} to {most:?}"))
        .collect::<Vec<_>>()
        .join("; ");
    let mut v = Verdict::new(
        if huge.is_empty() { Severity::Info } else { Severity::Warning },
        if huge.is_empty() {
            format!("host ray tracing: the first indirect dispatches of {} replaced programs asked for screen-sized group counts", by.len())
        } else {
            format!(
                "host ray tracing: {} of {} replaced programs had an indirect dispatch ask for more than {HUGE} groups (garbage counts)",
                huge.len(),
                by.len()
            )
        },
    );
    v.what = format!("The counts the clamp read on the card (MUD_RT_COUNTS), the fewest groups to the most: {list}.");
    v.cause = if huge.is_empty() {
        "the title's passes wrote the records before the dispatches read them".into()
    } else {
        "a record read before its writer ran, or left over from another pass: the program runs that many groups".into()
    };
    if !huge.is_empty() {
        v.next.push("Turn on MUD_RT_DISPATCH_CAP=1 (they run empty) and find the record's writer".into());
    }
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "rt_counts".into();
    vec![v]
}

pub fn rt_counts_lost(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtCountsLost).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let all: Vec<_> = events.iter().map(|e| counts(e)).collect();
    let huge: Vec<_> = all.iter().filter(|c| groups(c.1) > HUGE).collect();
    let list = all
        .iter()
        .map(|(h, g, read, capped)| format!("{h:016x} {g:?} ({read} records read, {capped} capped)"))
        .collect::<Vec<_>>()
        .join("; ");
    let mut v = Verdict::new(
        if huge.is_empty() { Severity::Warning } else { Severity::Critical },
        if huge.is_empty() {
            format!("the card was lost with host ray tracing; the {} replaced programs' last group counts look like screen passes", all.len())
        } else {
            format!(
                "the card was lost with host ray tracing; {} replaced program(s) last asked for more than {HUGE} groups: {}",
                huge.len(),
                huge.iter().map(|c| format!("{:016x} {:?}", c.0, c.1)).collect::<Vec<_>>().join(", ")
            )
        },
    );
    v.what = format!("The last counts each program's clamp read on the card before the loss (the dispatch that hung among them): {list}.");
    v.cause = if huge.is_empty() {
        "not the counts: a structure it traced (built, rehydrated or let go) or what it reads beside it".into()
    } else {
        "garbage group counts: the record's writer had not run, or ran wrong, when the dispatch read it".into()
    };
    v.next.push(if huge.is_empty() {
        "Match the device-removed data's program to these; look at the structures it traced (MUD_D3D12_DRED=faults)".into()
    } else {
        "Run with MUD_RT_DISPATCH_CAP=1 and find the record's writer".into()
    });
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "rt_counts_lost".into();
    vec![v]
}

/// Detector 388 (lane bug-rthang2, event 498): in-place indirect records'
/// waits for the argument fetch (`MUD_INDIRECT_PLACE_SYNC`) and the clamp
/// passes the replaced RT programs open (`MUD_RT_COUNTS`), a frame, to weigh
/// against the frame. Info; a warning when records were clamped for want of
/// enhanced barriers (the wait was not there to make).
pub fn indirect_place(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::IndirectPlace).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let frames = events.iter().map(|e| u64::from(e.aux & 0x3fff)).sum::<u64>().max(1) as f64;
    let sum = |f: &dyn Fn(&EventRec) -> u64| events.iter().map(|e| f(e)).sum::<u64>() as f64 / frames;
    let syncs = sum(&|e| unpack_u32x2(e.p[0])[0]);
    let clamped = sum(&|e| unpack_u32x2(e.p[0])[1]);
    let rt_passes = sum(&|e| unpack_u32x2(e.p[1])[0]);
    let passes = sum(&|e| unpack_u32x2(e.p[1])[1]);
    let rt_jobs = sum(&|e| e.p[2]);
    // (`MUD_INDIRECT_PLACE_SYNC=2` or `=3`, aux bit 15: waits saved; waits at a list's start
    // and for an untold store, two u16.)
    let saved = sum(&|e| unpack_u32x2(e.p[3])[0]);
    let starts = sum(&|e| unpack_u32x2(e.p[3])[1] >> 16);
    let untold = sum(&|e| unpack_u32x2(e.p[3])[1] & 0xffff);
    let targeted = saved + starts + untold > 0.0;
    let level = if events.iter().any(|e| e.aux & 0x4000 != 0) {
        "=4, exact: list starts decided at submission (see indirect_place_exact)"
    } else if events.iter().any(|e| e.aux & 0x8000 != 0) {
        "=3, ranges since the last wait"
    } else {
        "=2"
    };
    // (The targeted wait's goal: under about 20 a frame.)
    let many = targeted && syncs > 20.0;
    let mut v = Verdict::new(
        if clamped > 0.0 || many { Severity::Warning } else { Severity::Info },
        format!(
            "indirect records a frame: {syncs:.1} waits for the argument fetch before records run in place; host ray tracing's replaced programs opened {rt_passes:.1} of {passes:.1} clamp passes"
        ),
    );
    v.what = format!(
        "Over {frames:.0} frames ({} lines), a frame: {syncs:.1} enhanced global barriers (shading and copies' writes before the indirect argument fetch, MUD_INDIRECT_PLACE_SYNC), \
         {clamped:.1} records clamped instead for want of enhanced barriers; {rt_passes:.1} clamp passes opened by the replaced RT programs' dispatches ({rt_jobs:.1} jobs, MUD_RT_COUNTS) of {passes:.1} clamp passes in all. \
         The card's time of the clamp passes is under \"argument clamps\" with card timing on (MUD_SHADER_COSTS): the replaced programs' share is their passes over all.",
        events.len(),
    );
    if targeted {
        let met = (syncs - starts - untold).max(0.0);
        v.what.push_str(&format!(
            " Targeted (MUD_INDIRECT_PLACE_SYNC{level}), a frame: {saved:.1} waits saved; of the waits {starts:.1} at a list's first in-place record, \
             {untold:.1} after a store the declared writes do not tell, {met:.1} for a record a declared write met."
        ));
    }
    v.cause = "a record run where the title wrote it is read by the command processor's argument fetch, which the title's wait (a legacy unordered-access barrier) does not hold".into();
    if many {
        v.next.push("Over 20 targeted waits a frame: see which reason leads (list starts, untold stores, or records met by declared writes)".into());
    }
    if clamped > 0.0 {
        v.next.push("This card or list takes no enhanced barriers: the records were clamped; compare the frame with MUD_INDIRECT_PLACE_SYNC off".into());
    }
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "indirect_place".into();
    vec![v]
}

/// Detector 542 (lane r-placesync, event 656): `MUD_INDIRECT_PLACE_SYNC=4`'s
/// waits for the argument fetch, a frame: placed where a list starts at its
/// submission and left out there, in lists narrow (the stages that wrote
/// alone) and full; and, at every level, the fetch waits merged into the
/// barrier before that widened it (into a full drain). Info; a warning when
/// `=4` still widens barriers into full drains past 10 a frame, or places
/// a wait at more than half the lists' starts (the decision then saves
/// little: look at what makes the lists before unsure).
pub fn indirect_place_exact(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::IndirectPlaceExact).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let frames = events
        .iter()
        .map(|e| u64::from(e.aux & 0x3fff))
        .sum::<u64>()
        .max(1) as f64;
    let sum =
        |f: &dyn Fn(&EventRec) -> u64| events.iter().map(|e| f(e)).sum::<u64>() as f64 / frames;
    let placed = sum(&|e| unpack_u32x2(e.p[0])[0]);
    let skipped = sum(&|e| unpack_u32x2(e.p[0])[1]);
    let narrow = sum(&|e| unpack_u32x2(e.p[1])[0]);
    let full = sum(&|e| unpack_u32x2(e.p[1])[1]);
    let widened = sum(&|e| unpack_u32x2(e.p[2])[0]);
    let widened_full = sum(&|e| unpack_u32x2(e.p[2])[1]);
    let parts = sum(&|e| e.p[3]);
    let exact = events.iter().any(|e| e.aux & 0x4000 != 0);
    let starts = placed + skipped;
    let mostly_placed = exact && starts > 0.0 && placed > starts / 2.0;
    let drains = exact && widened_full > 10.0;
    let mut v = Verdict::new(
        if mostly_placed || drains {
            Severity::Warning
        } else {
            Severity::Info
        },
        if exact {
            format!(
                "fetch waits a frame (MUD_INDIRECT_PLACE_SYNC=4): {placed:.1} at lists' starts, {skipped:.1} left out; in lists {narrow:.1} narrow, {full:.1} full; \
                 {widened:.1} merges widened the barrier before ({widened_full:.1} into a full drain)"
            )
        } else {
            format!(
                "fetch waits merged widening the barrier before: {widened:.1} a frame ({widened_full:.1} into a full drain)"
            )
        },
    );
    v.what = format!(
        "Over {frames:.0} frames ({} lines), a frame: waits for the argument fetch placed where a list starts at its submission {placed:.1}, left out because \
         nothing run since the last could have written the list's in-place records {skipped:.1} ({parts:.1} parts of submissions begun unsure); waits in \
         lists for the stages that wrote alone {narrow:.1}, for every stage {full:.1}; fetch waits merged into the global barrier before that widened its \
         stages {widened:.1}, of them into a drain of every shading stage {widened_full:.1} (MUD_GLOBAL_MERGE). With =3 every list start waits in the list \
         and every wait is a full drain.",
        events.len(),
    );
    v.cause = "the argument fetch reads a record run in place; the wait is needed only after a write that may have reached it, and only for the stages that wrote".into();
    if mostly_placed {
        v.next.push("Most list starts still wait: the lists before are unsure (not the title's, an untold store) or each part begins one; see the parts count".into());
    }
    if drains {
        v.next.push("Fetch waits still widen barriers into full drains: the stores before them are draws or unknown (place_scope ANY)".into());
    }
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = events.iter().take(8).map(|e| e.id).collect();
    v.key = "indirect_place_exact".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2 as pk;

    fn ev(kind: EventKind, frame: u32, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 1000, frame, kind: kind as u16, aux: 0, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    const P: u64 = 0x3592_426e_3e91_42d8;

    #[test]
    fn nothing_without_the_events() {
        assert!(rt_dispatch_cap(&view(&[])).is_empty());
        assert!(rt_counts(&view(&[])).is_empty());
        assert!(rt_counts_lost(&view(&[])).is_empty());
    }

    #[test]
    fn a_cap_warns_with_the_program_and_its_counts() {
        let e = [
            ev(EventKind::RtDispatchCap, 5, [P, pk(65_535, 16), pk(1, 0), 1]),
            ev(EventKind::RtDispatchCap, 9, [P, pk(65_535, 15), pk(1, 0), 3]),
        ];
        let v = rt_dispatch_cap(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("3 indirect dispatches of 1 replaced programs"), "{}", v[0].title);
        assert!(v[0].what.contains("3592426e3e9142d8: 3 records, the last asked [65535, 15, 1]"), "{}", v[0].what);
    }

    #[test]
    fn the_first_counts_are_told_and_huge_ones_warned() {
        let sane = [
            ev(EventKind::RtCounts, 5, [P, pk(280, 158), pk(1, 1), 1]),
            ev(EventKind::RtCounts, 6, [P, pk(140, 79), pk(1, 2), 2]),
        ];
        let v = rt_counts(&view(&sane));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("2 dispatches, [140, 79, 1] to [280, 158, 1]"), "{}", v[0].what);
        let huge = [ev(EventKind::RtCounts, 5, [P, pk(65_535, 16), pk(1, 1), 1])];
        assert_eq!(rt_counts(&view(&huge))[0].severity, Severity::Warning);
    }

    #[test]
    fn the_loss_names_huge_counts_critical() {
        let e = [ev(EventKind::RtCountsLost, 5, [P, pk(65_535, 16), pk(1, 40), 0])];
        let v = rt_counts_lost(&view(&e));
        assert_eq!(v[0].severity, Severity::Critical);
        assert!(v[0].title.contains("3592426e3e9142d8 [65535, 16, 1]"), "{}", v[0].title);
        let e = [ev(EventKind::RtCountsLost, 5, [P, pk(280, 158), pk(1, 40), 0])];
        assert_eq!(rt_counts_lost(&view(&e))[0].severity, Severity::Warning);
    }

    #[test]
    fn the_place_line_reads_a_frame() {
        assert!(indirect_place(&view(&[])).is_empty());
        let mut e = ev(EventKind::IndirectPlace, 5, [pk(300, 0), pk(130, 2_180), 130, 0]);
        e.aux = 10;
        let v = indirect_place(&view(&[e]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("30.0 waits for the argument fetch"), "{}", v[0].title);
        assert!(v[0].title.contains("opened 13.0 of 218.0 clamp passes"), "{}", v[0].title);
        let mut e = ev(EventKind::IndirectPlace, 5, [pk(0, 40), pk(0, 2_180), 0, 0]);
        e.aux = 10;
        assert_eq!(indirect_place(&view(&[e]))[0].severity, Severity::Warning);
    }

    #[test]
    fn the_targeted_waits_tell_why_and_warn_past_twenty() {
        // 10 frames: 150 waits (40 at list starts, 10 untold), 9000 saved.
        let mut e = ev(EventKind::IndirectPlace, 5, [pk(150, 0), 0, 0, pk(9_000, (40 << 16) | 10)]);
        e.aux = 10;
        let v = indirect_place(&view(&[e]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("900.0 waits saved; of the waits 4.0 at a list's first in-place record, 1.0 after a store"), "{}", v[0].what);
        assert!(v[0].what.contains("10.0 for a record a declared write met"), "{}", v[0].what);
        let mut e = ev(EventKind::IndirectPlace, 5, [pk(300, 0), 0, 0, pk(9_000, 0)]);
        e.aux = 10;
        let v = indirect_place(&view(&[e]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].next.iter().any(|n| n.contains("Over 20 targeted waits")));
        assert!(v[0].what.contains("(MUD_INDIRECT_PLACE_SYNC=2)"), "{}", v[0].what);
        // `=3`: aux bit 15, frames still 10.
        let mut e = ev(EventKind::IndirectPlace, 5, [pk(20, 0), 0, 0, pk(9_000, 0)]);
        e.aux = 0x8000 | 10;
        let v = indirect_place(&view(&[e]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("2.0 waits for the argument fetch"), "{}", v[0].title);
        assert!(v[0].what.contains("(MUD_INDIRECT_PLACE_SYNC=3, ranges since the last wait)"), "{}", v[0].what);
    }

    #[test]
    fn the_exact_level_tells_starts_left_out_and_widened_merges() {
        assert!(indirect_place_exact(&view(&[])).is_empty());
        // =4 over 10 frames: 60 placed, 540 left out, 300 narrow, 80 full,
        // 20 widened (0 into a drain), 60 parts.
        let mut e = ev(
            EventKind::IndirectPlaceExact,
            5,
            [pk(60, 540), pk(300, 80), pk(20, 0), 60],
        );
        e.aux = 10 | 0x4000;
        let v = indirect_place_exact(&view(std::slice::from_ref(&e)));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("6.0 at lists' starts, 54.0 left out; in lists 30.0 narrow, 8.0 full; 2.0 merges widened"), "{}", v[0].title);
        assert!(
            v[0].what
                .contains("(6.0 parts of submissions begun unsure)"),
            "{}",
            v[0].what
        );
        // Most starts placed, and full drains: warned.
        let mut e = ev(
            EventKind::IndirectPlaceExact,
            5,
            [pk(500, 100), 0, pk(620, 610), 60],
        );
        e.aux = 10 | 0x4000;
        let v = indirect_place_exact(&view(std::slice::from_ref(&e)));
        assert_eq!(v[0].severity, Severity::Warning);
        assert_eq!(v[0].next.len(), 2);
        // =3: the widened merges alone, never a warning.
        let mut e = ev(EventKind::IndirectPlaceExact, 5, [0, 0, pk(620, 610), 0]);
        e.aux = 10;
        let v = indirect_place_exact(&view(std::slice::from_ref(&e)));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].title
                .contains("widening the barrier before: 62.0 a frame (61.0 into a full drain)"),
            "{}",
            v[0].title
        );
    }

    #[test]
    fn the_exact_bit_is_not_read_as_frames() {
        let mut e = ev(
            EventKind::IndirectPlace,
            5,
            [pk(150, 0), 0, 0, pk(9_000, 0)],
        );
        e.aux = 10 | 0x8000 | 0x4000;
        let v = indirect_place(&view(std::slice::from_ref(&e)));
        assert!(
            v[0].title.contains("15.0 waits for the argument fetch"),
            "{}",
            v[0].title
        );
        assert!(v[0].what.contains("=4, exact"), "{}", v[0].what);
    }
}
