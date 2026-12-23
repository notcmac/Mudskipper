//! Lane d02-input (swarm 6, 2026-12-22): the keyboard layer's counters and
//! controls.ini's reloads and imports.
//!
//! - `kbm_strip` (552), from event `kbm_counts` (667, `MUD_INPUT_COUNTERS`):
//!   keys taken out of the title's keyboard reading by `MUD_KBM_STRIP`
//!   against the title's keyboard readings, per `MUD_AB` side, plus the
//!   side buttons and the extra actions; says when the title never read
//!   the keyboard (the strip is moot), warns when the strip ran for 30
//!   seconds with keys held and took nothing out (its predicate broken).
//! - `controls_state` (553), from events `controls_reloaded` (668) and
//!   `controls_imported` (669): reloads, the profile now and the binds;
//!   warns on a reload with problem lines and on an import that skipped
//!   more than a quarter of its lines; a problem when a reload left the
//!   foot table with no keys (the keyboard dead on foot).
//!
//! The mouse half of the design: events 665/666 and detectors 550/551 are
//! lane inputa's (give-way and mixed input); the mouse counters are lane d01's (events 660-664, detectors
//! 546-549).

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// Seconds the strip must run with keys held and readings before "took
/// nothing out" is a warning.
const STRIP_IDLE_SECONDS: usize = 30;

fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// A profile's code (events 668) in words.
pub fn profile_name(code: u64) -> &'static str {
    match code {
        0 => "modern",
        1 => "classic",
        2 => "vodka",
        3 => "custom",
        _ => "unknown",
    }
}

fn source_name(code: u64) -> &'static str {
    match code {
        0 => "start",
        1 => "file watch",
        2 => "profile choice",
        3 => "import",
        _ => "unknown",
    }
}

fn format_name(code: u64) -> &'static str {
    match code {
        1 => "bindings.ini (pad names)",
        2 => "INPUT_* names",
        3 => "the other format's controls.ini",
        _ => "unknown format",
    }
}

/// `kbm_strip` (552).
pub fn kbm_strip(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::KbmCounts).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [total_stripped, total_reads] = unpack_u32x2(last.p[3]);
    // Per MUD_AB side (aux bit 0): [stripped, readings, seconds].
    let mut side = [[0u64; 3]; 2];
    let (mut x1, mut x2) = (0u64, 0u64);
    let mut acts = [0u64; 4];
    // Seconds the strip ran with keys held and readings, and what it took out in them.
    let (mut idle_seconds, mut idle_stripped) = (0usize, 0u64);
    for e in &events {
        let on = usize::from(e.aux & 1 != 0);
        let [stripped, reads] = unpack_u32x2(e.p[0]);
        side[on][0] += stripped;
        side[on][1] += reads;
        side[on][2] += 1;
        let [a, b] = unpack_u32x2(e.p[1]);
        x1 += a;
        x2 += b;
        for (sum, n) in acts.iter_mut().zip(unpack_u16x4(e.p[2])) {
            *sum += n;
        }
        let held = u64::from(e.aux >> 4 & 0x7ff);
        if on == 1 && held > 0 && reads > 0 {
            idle_seconds += 1;
            idle_stripped += stripped;
        }
    }
    let modes = last.aux & 0xf;
    let mode_words: Vec<&str> = [(1, "strip"), (2, "round diagonals"), (4, "side buttons"), (8, "extra actions")]
        .iter()
        .filter(|(bit, _)| modes & bit != 0)
        .map(|(_, w)| *w)
        .collect();
    let broken = idle_seconds >= STRIP_IDLE_SECONDS && idle_stripped == 0;
    let moot = total_reads == 0;
    let title = if moot {
        format!(
            "Keyboard layer: the title never read the keyboard in this run: MUD_KBM_STRIP changes nothing; side buttons {x1}/{x2} \
             presses, Walk {} polls, HalfTrigger {} polls, Focus {} presses, sprint toggles {}",
            acts[0], acts[1], acts[2], acts[3]
        )
    } else {
        format!(
            "Keyboard layer: {total_stripped} keys taken out of {total_reads} title keyboard readings; strip side {} taken / {} \
             readings over {} s, other side {} / {} over {} s; side buttons {x1}/{x2} presses, Walk {} polls, HalfTrigger {} polls, \
             Focus {} presses, sprint toggles {}",
            side[1][0], side[1][1], side[1][2], side[0][0], side[0][1], side[0][2], acts[0], acts[1], acts[2], acts[3]
        )
    };
    let mut v = Verdict::new(if broken { Severity::Warning } else { Severity::Info }, title);
    v.what = format!(
        "MUD_KBM_STRIP takes keys bound to pad buttons out of the title's own keyboard reading, so one key does not do two things \
         (movement and the keyed right stick are never taken). On at the end: {}.",
        if mode_words.is_empty() { "none".to_owned() } else { mode_words.join(", ") }
    );
    v.cause = if broken {
        format!("the strip ran {idle_seconds} s with keys held and readings but took nothing out: its pad-key test finds no bound key")
    } else if moot {
        "the title reads only the pad here: the strip is moot, leave it off".into()
    } else {
        "the counters as expected".into()
    };
    if broken {
        v.next.push("check the context table the strip reads (MUD_KBM_CONTEXT) against the keys pressed".into());
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "input:kbm_strip".into();
    vec![v]
}

/// `controls_state` (553).
pub fn controls_state(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let reloads: Vec<&EventRec> = view.events_of(EventKind::ControlsReloaded).collect();
    if let Some(last) = reloads.last() {
        let with_problems: Vec<&EventRec> = reloads.iter().copied().filter(|e| e.p[1] > 0).collect();
        let dead: Vec<&EventRec> = reloads.iter().copied().filter(|e| unpack_u32x2(e.p[0])[1] == 0).collect();
        let [binds, foot] = unpack_u32x2(last.p[0]);
        let severity = if !dead.is_empty() {
            Severity::Problem
        } else if !with_problems.is_empty() {
            Severity::Warning
        } else {
            Severity::Info
        };
        let mut v = Verdict::new(
            severity,
            format!(
                "Controls: read {} time(s), profile now {}, {binds} keys bound ({foot} in the foot table), last from {}; {} read(s) \
                 with problem lines, {} with no foot keys",
                reloads.len(),
                profile_name(last.p[2]),
                source_name(last.p[3]),
                with_problems.len(),
                dead.len()
            ),
        );
        v.what = "controls.ini is read at the start and again on a file change (MUD_CONTROLS_WATCH), a profile choice (F1 or \
                  MUD_KBM_PROFILE) or an import (MUD_CONTROLS_IMPORT); a read with problem lines still applies the lines it could read."
            .into();
        let notes: Vec<&str> = with_problems.iter().filter_map(|e| view.note(e.id)).take(3).collect();
        v.cause = if !dead.is_empty() {
            "a read left the foot table with no keys: the keyboard does nothing on foot".into()
        } else if !with_problems.is_empty() {
            if notes.is_empty() { "lines the reader did not understand".into() } else { notes.join(" | ") }
        } else {
            "every read clean".into()
        };
        if severity != Severity::Info {
            v.next.push("fix the named lines in controls.ini, or delete it to get the default back".into());
        }
        v.confidence = 0.9;
        cite(&mut v, if dead.is_empty() { if with_problems.is_empty() { &reloads } else { &with_problems } } else { &dead });
        v.key = "input:controls_state".into();
        out.push(v);
    }
    let imports: Vec<&EventRec> = view.events_of(EventKind::ControlsImported).collect();
    if !imports.is_empty() {
        let lossy: Vec<&EventRec> = imports.iter().copied().filter(|e| e.p[2] * 4 > e.p[0]).collect();
        let last = imports[imports.len() - 1];
        let mut v = Verdict::new(
            if lossy.is_empty() { Severity::Info } else { Severity::Warning },
            format!(
                "Controls import: {} import(s); the last read {} lines of {}, took {} binds, skipped {}{}",
                imports.len(),
                last.p[0],
                format_name(last.p[3]),
                last.p[1],
                last.p[2],
                view.note(last.id).map(|n| format!(" ({n})")).unwrap_or_default()
            ),
        );
        v.what = "MUD_CONTROLS_IMPORT reads a bindings file of the other format and writes our sectioned controls.ini (never over \
                  an edited one)."
            .into();
        v.cause = if lossy.is_empty() {
            "the import mapped most lines".into()
        } else {
            format!("{} import(s) skipped more than a quarter of their lines (names with no action here)", lossy.len())
        };
        v.confidence = 0.8;
        cite(&mut v, if lossy.is_empty() { &imports } else { &lossy });
        v.key = "input:controls_import".into();
        out.push(v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame: (id * 60) as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_events() {
        assert!(kbm_strip(&view(&[])).is_empty());
        assert!(controls_state(&view(&[])).is_empty());
    }

    #[test]
    fn kbm_strip_says_moot_when_no_keyboard_reads() {
        let e = [ev(1, EventKind::KbmCounts, 1 | 5 << 4, [pack_u32x2(0, 0), pack_u32x2(2, 1), pack_u16x4(3, 0, 1, 0), 0])];
        let v = kbm_strip(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.contains("never read the keyboard") && v[0].title.contains("changes nothing"), "{}", v[0].title);
        assert!(v[0].title.contains("side buttons 2/1"), "{}", v[0].title);
    }

    #[test]
    fn kbm_strip_counts_per_side() {
        let e = [
            ev(1, EventKind::KbmCounts, 1 | 10 << 4, [pack_u32x2(4, 50), 0, 0, pack_u32x2(4, 50)]),
            ev(2, EventKind::KbmCounts, 10 << 4, [pack_u32x2(0, 40), 0, 0, pack_u32x2(4, 90)]),
        ];
        let v = kbm_strip(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("4 keys taken out of 90") && v[0].title.contains("strip side 4 taken / 50 readings over 1 s"), "{}", v[0].title);
        assert!(v[0].title.contains("other side 0 / 40 over 1 s"), "{}", v[0].title);
    }

    #[test]
    fn strip_that_takes_nothing_for_30_seconds_warns() {
        let e: Vec<EventRec> = (1..=30).map(|i| ev(i, EventKind::KbmCounts, 1 | 20 << 4, [pack_u32x2(0, 60), 0, 0, pack_u32x2(0, 60 * i)])).collect();
        assert_eq!(kbm_strip(&view(&e))[0].severity, Severity::Warning);
        // No keys held (aux bits 4-14 zero): nothing to say about the predicate.
        let e: Vec<EventRec> = (1..=30).map(|i| ev(i, EventKind::KbmCounts, 1, [pack_u32x2(0, 60), 0, 0, pack_u32x2(0, 60 * i)])).collect();
        assert_eq!(kbm_strip(&view(&e))[0].severity, Severity::Info);
    }

    #[test]
    fn controls_problem_reload_warns() {
        let ok = [ev(1, EventKind::ControlsReloaded, 0, [pack_u32x2(60, 20), 0, 0, 0])];
        let v = controls_state(&view(&ok));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.contains("profile now modern") && v[0].title.contains("60 keys bound (20 in the foot table)"), "{}", v[0].title);
        let bad = [ok[0], ev(2, EventKind::ControlsReloaded, 0, [pack_u32x2(59, 19), 2, 3, 1])];
        let v = controls_state(&view(&bad));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("profile now custom") && v[0].title.contains("last from file watch"), "{}", v[0].title);
    }

    #[test]
    fn empty_foot_table_is_problem() {
        let e = [ev(1, EventKind::ControlsReloaded, 0, [pack_u32x2(30, 0), 1, 3, 1])];
        assert_eq!(controls_state(&view(&e))[0].severity, Severity::Problem);
    }

    #[test]
    fn lossy_import_warns() {
        let ok = [ev(1, EventKind::ControlsImported, 0, [40, 35, 5, 1])];
        let v = controls_state(&view(&ok));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        let bad = [ev(1, EventKind::ControlsImported, 0, [40, 20, 11, 2])];
        let v = controls_state(&view(&bad));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("INPUT_* names"), "{}", v[0].title);
    }
}
