//! Lane r-guard (2026-12-22): verdicts on the title's long-session guards,
//! the water disturber order's probe and the two rain fixes (ported from
//! larp-more-better v0.8.1).
//!
//! - `guards_placed` (494), from event 608: each guard and fix placed or
//!   left out, and why.
//! - `recset_guard` (495), from event 609: the record-set overflow guard's
//!   pushes, the sets near the 16-bit limit, what it would have done
//!   (report mode) or did (act mode).
//! - `child_guard` (496), from event 610: children with no vtable skipped
//!   (each a fault of the title avoided).
//! - `water_order_probe` (497), from event 611: how the water passes fell
//!   around their rotation, and the torn count reads: whether the race the
//!   reference's fix closes happens here at all.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// The cited events' ids: the first eight.
fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

fn guard_name(guard: u64) -> &'static str {
    match guard {
        1 => "record-set overflow guard (MUD_RECSET_GUARD)",
        2 => "child entity guard (MUD_CHILD_GUARD)",
        3 => "water disturber order probe (MUD_WATER_ORDER)",
        4 => "rain fog height fix (MUD_RAIN_FOG_FIX)",
        5 => "rain fix (MUD_RAIN_FIX / F1 row)",
        _ => "unknown guard",
    }
}

fn state_words(guard: u64, state: u64, mode: u64) -> String {
    if guard == 5 {
        let by = if mode == 1 {
            "MUD_RAIN_FIX"
        } else {
            "the F1 row"
        };
        return format!("{} by {by}", if state == 1 { "on" } else { "off" });
    }
    let mode_word = match (guard, mode) {
        (_, 0) => "",
        (1, 1) => " in report mode (counts only)",
        (1, 2) => " acting",
        (3, _) => " (counts only)",
        _ => "",
    };
    match state {
        1 => format!("placed{mode_word}"),
        2 => "left out: switched off".into(),
        3 => "left out: another build of the title".into(),
        4 => "left out: the title's bytes differ".into(),
        5 => "left out: a hook could not be placed".into(),
        _ => format!("state {state}"),
    }
}

/// `guards_placed` (494).
pub fn guards_placed(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::GuardPlaced).collect();
    if events.is_empty() {
        return Vec::new();
    }
    // The last record of each guard.
    let mut last: Vec<&EventRec> = Vec::new();
    for e in &events {
        match last.iter_mut().find(|l| l.p[0] == e.p[0]) {
            Some(l) => *l = e,
            None => last.push(e),
        }
    }
    last.sort_by_key(|e| e.p[0]);
    // A guard asked for but not in place: bytes differ or a hook failed.
    let broken = last.iter().any(|e| e.p[0] != 5 && matches!(e.p[1], 4 | 5));
    let parts: Vec<String> = last
        .iter()
        .map(|e| {
            format!(
                "{}: {}",
                guard_name(e.p[0]),
                state_words(e.p[0], e.p[1], e.p[2])
            )
        })
        .collect();
    let mut v = Verdict::new(
        if broken {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!("Title guards and rain fixes: {}", parts.join("; ")),
    );
    v.what = "Guards against the title's own long-session faults and the water order probe (ported from larp-more-better \
              v0.8.1), and the rain fixes, each placed before the title runs after comparing the title's bytes."
        .into();
    v.cause = if broken {
        "a guard was asked for but the title's bytes were not the ones it knows (another patch of ours at the site, or \
         another build), or a hook could not be placed"
            .into()
    } else {
        "every guard asked for is in place".into()
    };
    if broken {
        v.next.push(
            "read the log's 'left out' line of that guard: it names the site and the bytes found"
                .into(),
        );
    }
    v.confidence = 0.9;
    cite(&mut v, &events);
    v.key = "title:guards_placed".into();
    vec![v]
}

/// `recset_guard` (495).
pub fn recset_guard(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RecsetGuard).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let pushes = last.p[0];
    let [near, would] = unpack_u32x2(last.p[1]);
    let [refused, dropped] = unpack_u32x2(last.p[2]);
    let [most_used, most_count, broken, resets] = unpack_u16x4(last.p[3]);
    let acting = last.aux & 0x7fff == 2;
    let hit = would > 0 || refused > 0;
    let mut v = Verdict::new(
        if hit || broken > 0 {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!(
            "Record-set overflow guard ({}): {pushes} type-0x1a pushes, {near} near the 16-bit limit, {} {}; largest set \
             {most_used:#x} bytes of 0xffe0 ({most_count} records), {resets} resets of a tracked set, {broken} walks that did \
             not add up",
            if acting { "acting" } else { "report mode" },
            if acting { refused } else { would },
            if acting {
                format!("overflows prevented ({dropped} oldest records dropped)")
            } else {
                "pushes it would have refused (the title then writes ~64 KiB below the set's buffer)".into()
            },
        ),
    );
    v.what = "The title stores a record set's capacity in 16 bits: a set whose live records pass 0xffe0 bytes gets a tiny \
              capacity and the next pushes write below its buffer (memory corruption in long sessions). The guard watches \
              every push of the one record type compaction never drops."
        .into();
    v.cause = if acting && refused > 0 {
        "a set reached the limit; the oldest records were dropped and the set compacted before the push".into()
    } else if hit {
        "a set reached the limit: in report mode nothing was done, so the title overflowed it"
            .into()
    } else {
        format!(
            "no set came near the limit (largest {:.0}% of it)",
            most_used as f64 * 100.0 / f64::from(0xffe0)
        )
    };
    if hit && !acting {
        v.next.push(
            "MUD_RECSET_GUARD=act keeps the set under the limit (the reference's default)".into(),
        );
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "title:recset_guard".into();
    vec![v]
}

/// `child_guard` (496).
pub fn child_guard(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::ChildGuard).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let (pass_on, ask) = (last.p[0], last.p[1]);
    let mut v = Verdict::new(
        if pass_on + ask > 0 {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!(
            "Child entity guard: {pass_on} children with no vtable skipped at the state pass-on, {ask} at the type question (each a fault of the title avoided)"
        ),
    );
    v.what = "A composite entity's child whose memory was given back reads as a null vtable; the title would fault reading \
              0x28. The guard skips such a child: nothing is called on it or written to it."
        .into();
    v.cause = "children freed while their parent still lists them (on the console freed memory keeps its contents)".into();
    v.confidence = 0.75;
    cite(&mut v, &events);
    v.key = "title:child_guard".into();
    vec![v]
}

/// `water_order_probe` (497).
pub fn water_order_probe(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::WaterOrderProbe).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let [passes, split] = unpack_u32x2(last.p[0]);
    let [late, early] = unpack_u32x2(last.p[1]);
    let [closed, anomalous] = unpack_u32x2(last.p[2]);
    let [hits, tears] = unpack_u32x2(last.p[3]);
    let skipped = u64::from(last.aux & 0x7fff);
    let race = anomalous > 0 || tears > 0;
    let pct = |a: u64, b: u64| {
        if b > 0 {
            a as f64 * 100.0 / b as f64
        } else {
            0.0
        }
    };
    let mut v = Verdict::new(
        if race {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!(
            "Water disturber order (probe): {passes} water passes: {late} after their frame's rotation, {early} before it, \
             {split} with a rotation inside; {closed} generations closed, {anomalous} with no pass or more than one ({:.1}%: \
             foam and ripples dropped or doubled); {hits} unlocked count reads after the locked one, {tears} found another \
             count ({:.2}%); {skipped} probe events skipped",
            pct(anomalous, closed),
            pct(tears, hits)
        ),
    );
    v.what = "The water pass runs on a recording thread with nothing ordering it against the once-a-frame rotation of the \
              disturber banks. The probe changes nothing: it counts how often a frame's generation gets no pass or two, \
              and how often the pass's unlocked count reads see another bank's count."
        .into();
    v.cause = if race {
        "the race happens here: the reference's fix (MUD_WATER_ORDER's fix, not built) would order the writes and hold the counts".into()
    } else if passes == 0 {
        "no water pass was seen (no small water in view?)".into()
    } else {
        "no race seen: the fix is not needed for this run".into()
    };
    if race {
        v.next.push("build the whole water order fix (group G2-15) and compare small water's foam in a recording".into());
    } else {
        v.next.push("stand at small water with a moving disturber (a boat or a swimmer) for a minute before concluding".into());
    }
    v.confidence = 0.7;
    cite(&mut v, &events);
    v.key = "title:water_order_probe".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 60) as u32,
            kind: kind as u16,
            aux,
            p,
            ..Default::default()
        }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View {
            frames: &[],
            events: e,
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    #[test]
    fn nothing_without_events() {
        let v = view(&[]);
        assert!(
            guards_placed(&v).is_empty()
                && recset_guard(&v).is_empty()
                && child_guard(&v).is_empty()
                && water_order_probe(&v).is_empty()
        );
    }

    #[test]
    fn placements_are_listed_and_a_byte_mismatch_warns() {
        let e = vec![
            ev(1, EventKind::GuardPlaced, 0, [1, 1, 1, 7]),
            ev(2, EventKind::GuardPlaced, 0, [2, 2, 0, 0]),
            ev(3, EventKind::GuardPlaced, 0, [3, 4, 1, 22]),
            ev(4, EventKind::GuardPlaced, 0, [4, 1, 2, 0]),
            ev(5, EventKind::GuardPlaced, 0, [5, 1, 2, 0]),
        ];
        let v = guards_placed(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        let t = &v[0].title;
        assert!(
            t.contains("record-set overflow guard (MUD_RECSET_GUARD): placed in report mode"),
            "{t}"
        );
        assert!(
            t.contains("child entity guard (MUD_CHILD_GUARD): left out: switched off"),
            "{t}"
        );
        assert!(
            t.contains(
                "water disturber order probe (MUD_WATER_ORDER): left out: the title's bytes differ"
            ),
            "{t}"
        );
        assert!(
            t.contains("rain fix (MUD_RAIN_FIX / F1 row): on by the F1 row"),
            "{t}"
        );
        let ok = guards_placed(&view(&e[..2]));
        assert_eq!(ok[0].severity, Severity::Info);
    }

    #[test]
    fn a_quiet_recset_guard_is_info_and_a_near_limit_warns() {
        let quiet = ev(
            1,
            EventKind::RecsetGuard,
            1,
            [
                5_000,
                pack_u32x2(0, 0),
                pack_u32x2(0, 0),
                pack_u16x4(0x7ff0, 682, 0, 3),
            ],
        );
        let v = recset_guard(&view(std::slice::from_ref(&quiet)));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].title
                .contains("report mode): 5000 type-0x1a pushes, 0 near"),
            "{}",
            v[0].title
        );
        let hit = ev(
            2,
            EventKind::RecsetGuard,
            1,
            [
                9_000,
                pack_u32x2(4, 2),
                pack_u32x2(0, 0),
                pack_u16x4(0xffd0, 1364, 0, 3),
            ],
        );
        let v = recset_guard(&view(&[quiet, hit]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(
            v[0].title.contains("2 pushes it would have refused"),
            "{}",
            v[0].title
        );
        assert!(v[0].next.iter().any(|n| n.contains("MUD_RECSET_GUARD=act")));
    }

    #[test]
    fn child_skips_warn() {
        let v = child_guard(&view(&[ev(1, EventKind::ChildGuard, 0, [3, 1, 3, 1])]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains(
            "3 children with no vtable skipped at the state pass-on, 1 at the type question"
        ));
    }

    #[test]
    fn the_probe_tells_the_race_or_its_absence() {
        let clean = ev(
            1,
            EventKind::WaterOrderProbe,
            0,
            [
                pack_u32x2(600, 0),
                pack_u32x2(600, 0),
                pack_u32x2(600, 0),
                pack_u32x2(4_200, 0),
            ],
        );
        let v = water_order_probe(&view(std::slice::from_ref(&clean)));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].cause.contains("no race seen"));
        let race = ev(
            2,
            EventKind::WaterOrderProbe,
            3,
            [
                pack_u32x2(600, 4),
                pack_u32x2(500, 96),
                pack_u32x2(600, 30),
                pack_u32x2(4_200, 21),
            ],
        );
        let v = water_order_probe(&view(&[clean, race]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(
            v[0].title
                .contains("30 with no pass or more than one (5.0%"),
            "{}",
            v[0].title
        );
        assert!(
            v[0].title
                .contains("21 found another count (0.50%); 3 probe events skipped"),
            "{}",
            v[0].title
        );
    }
}
