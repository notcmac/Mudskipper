//! The coalesced slot events (2026-12-18).

use super::*;
use crate::payload::stand_in::{GRAY, HAD_TEXTURE, HELD, LATE, NULL};
use crate::{Config, Pump, Session, Stats};
use std::sync::Arc;

fn kinds(rec: &Recorder, kind: EventKind) -> Vec<crate::EventRec> {
    rec.snapshot().events.into_iter().filter(|e| e.kind == kind as u16).collect()
}

#[test]
fn a_slot_begins_once_and_ends_once() {
    let rec = Recorder::new(4 << 20);
    let s = SlotEvents::new();
    // Had a texture: recorded at once; given again while open: counted only.
    assert_ne!(s.given(&rec, 7, (GRAY, 0, true), 1, 0x0004_001c), EventId(0));
    for _ in 0..50 {
        assert_eq!(s.given(&rec, 7, (GRAY, 0, true), 1, 0), EventId(0));
    }
    assert_ne!(s.left(&rec, 7, 0, 0, GRAY as u16), EventId(0), "a recorded begin's end is recorded");
    assert_eq!(s.left(&rec, 7, 0, 0, GRAY as u16), EventId(0), "left twice: once");
    let b = kinds(&rec, EventKind::StandInBegin);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].aux & HAD_TEXTURE, HAD_TEXTURE);
    assert_eq!(payload::stand_in::unpack_reason(b[0].p[3]), (1, 0x1c, 4), "format and dimension carried");
    assert_eq!(kinds(&rec, EventKind::StandInEnd).len(), 1);
    let t = s.flush(&rec).map(|_| tally_of(&rec.snapshot().events)).unwrap();
    assert_eq!((t.begins, t.begins_recorded, t.ends, t.ends_recorded, t.repeats), (1, 1, 1, 1, 50));
}

#[test]
fn routine_gray_frames_are_counted_long_ones_recorded() {
    let rec = Recorder::new(4 << 20);
    let s = SlotEvents::new();
    // A new slot gray for a moment: nothing but the tally.
    s.given(&rec, 1, (GRAY, 0, false), 1, 0);
    s.left(&rec, 1, 0, 0, GRAY as u16);
    // One gray for 3 s: its late begin at the census, then its end.
    s.given(&rec, 2, (NULL, 0, false), 3, 0);
    assert_eq!(s.still(&rec, 2), EventId(0), "too young yet");
    s.skew.store(3_000_000, Relaxed);
    assert_ne!(s.still(&rec, 2), EventId(0));
    assert_eq!(s.still(&rec, 2), EventId(0), "once");
    assert_ne!(s.left(&rec, 2, 0, 0, GRAY as u16), EventId(0));
    // One gray for 3 s that the census never saw: an end with its length.
    s.given(&rec, 3, (GRAY, 0, false), 1, 0);
    s.skew.store(6_000_000, Relaxed);
    assert_ne!(s.left(&rec, 3, 0, 0, GRAY as u16), EventId(0));
    let b = kinds(&rec, EventKind::StandInBegin);
    assert_eq!(b.len(), 1);
    assert_eq!((b[0].p[0], b[0].aux & LATE, b[0].p[2]), (2, LATE, NULL));
    assert!(b[0].p[1] >= 3_000_000, "p1: how long before it began");
    let e = kinds(&rec, EventKind::StandInEnd);
    assert_eq!(e.len(), 2);
    assert!(e[1].p[3] >= 3_000_000);
}

#[test]
fn the_fill_hold_is_recorded_and_shown_other_once_a_minute() {
    let rec = Recorder::new(4 << 20);
    let s = SlotEvents::new();
    assert_ne!(s.given(&rec, 9, (HELD, 0xB000, true), 16, 0), EventId(0));
    assert_ne!(s.shown_other(&rec, 4, 0x10, 0x20, 1), EventId(0));
    assert_eq!(s.shown_other(&rec, 4, 0x10, 0x20, 1), EventId(0));
    s.skew.store(61_000_000, Relaxed);
    assert_ne!(s.shown_other(&rec, 4, 0x10, 0x20, 1), EventId(0));
}

#[test]
fn caps_hold_a_second() {
    let rec = Recorder::new(16 << 20);
    let s = SlotEvents::new();
    for slot in 0..5_000 {
        s.given(&rec, slot, (GRAY, 0, true), 1, 0);
        s.shown_other(&rec, 100_000 + slot, 1, 2, 3);
    }
    assert_eq!(kinds(&rec, EventKind::StandInBegin).len() as u64, BEGIN_CAP);
    assert_eq!(kinds(&rec, EventKind::SlotShownOther).len() as u64, SHOWN_CAP);
    s.flush(&rec);
    let t = tally_of(&rec.snapshot().events);
    assert_eq!((t.begins, t.shown), (5_000, 5_000));
    assert_eq!(t.capped, 5_000 - BEGIN_CAP + 5_000 - SHOWN_CAP);
}

/// One simulated second of session-1797564062's slot traffic (its mean:
/// 10,700 stand-in gives over 7,100 distinct slots, 5% of them having shown
/// a texture, 7,100 leaving, 2,070 shown-other calls over 1,500 slots).
fn second(n: u32, mut call: impl FnMut(u32, u32, bool)) {
    for i in 0..7_100u32 {
        let slot = n * 7_100 + i;
        call(0, slot, i % 20 == 0);
        if i % 2 == 0 {
            call(0, slot, i % 20 == 0);
        }
        if i % 3 == 0 {
            call(0, slot, i % 20 == 0);
        }
    }
    for i in 0..7_100u32 {
        call(1, n * 7_100 + i, false);
    }
    for i in 0..2_070u32 {
        call(2, 500_000 + i % 1_500, false);
    }
}

/// The flood, before and after: 15 s of the run's traffic with the writer
/// held up (a slow disk), into a 48 MB recorder (262,144 events in memory).
#[test]
fn a_synthetic_flood_overruns_the_ring_only_without_coalescing() {
    let run = |coalesce: bool| -> (Stats, u64) {
        let dir = tempfile::tempdir().unwrap();
        let rec = Arc::new(Recorder::new(48 << 20));
        let mut cfg = Config::new("test");
        cfg.dir = dir.path().to_owned();
        let mut pump = Pump::create(rec.clone(), cfg).unwrap();
        let s = SlotEvents::new();
        let mut calls = 0u64;
        for n in 0..15 {
            s.skew.store(u64::from(n) * 1_000_000, Relaxed);
            second(n, |what, slot, had| {
                calls += 1;
                if coalesce {
                    match what {
                        0 => s.given(&rec, slot, (GRAY, 0, had), 1, 0),
                        1 => s.left(&rec, slot, 0, 0, GRAY as u16),
                        _ => s.shown_other(&rec, slot, 1, 2, 0),
                    };
                } else {
                    let kind = [EventKind::StandInBegin, EventKind::StandInEnd, EventKind::SlotShownOther][what as usize];
                    rec.event_raw(kind as u16, 0, StrId::NONE, [u64::from(slot), 0, 1, 1], None);
                }
            });
        }
        s.flush(&rec);
        pump.tick(&mut []).unwrap();
        let path = pump.path();
        drop(pump);
        let stats = Session::open(&path).unwrap().stats;
        (stats, calls)
    };
    let (before, calls) = run(false);
    let (after, _) = run(true);
    eprintln!(
        "flood of {calls} calls over 15 s: before {} events, {} lost in the ring; after {} events ({:.0}/s), {} lost",
        before.events,
        before.events_lost,
        after.events,
        after.events as f64 / 15.0,
        after.events_lost
    );
    assert!(before.events_lost > 0, "the raw flood overruns 262,144 events");
    assert_eq!(after.events_lost, 0);
    assert!(after.events < 2_000 * 15, "under 2,000 events a second");
}

/// The default budget keeps 8,192 frames in memory (about 2 min at 60 fps):
/// the 198-column merge (2026-12-18) had halved it to 4,096 at 48 MB.
#[test]
fn the_default_budget_keeps_8192_frames() {
    let rec = Recorder::new(Config::new("test").ring_bytes);
    assert!(rec.frames.capacity() >= 8192, "frames {}", rec.frames.capacity());
}

/// sc-diagnostics-08: the stop's flush is today's unless the AMD engine asks (its switch on a
/// 0x1002 card); asked, a coalescer never made is not made just to flush zero counts.
#[test]
fn the_exit_flush_is_todays_unless_the_amd_engine_asks() {
    // Unset (every other card, and the default): today's path, made or not.
    assert!(!exit_lazy(), "off by default");
    assert_eq!(exit_flush(false, false), ExitFlush::Make);
    assert_eq!(exit_flush(false, true), ExitFlush::Make);
    // Asked: a made coalescer is flushed, one never made stays unmade.
    assert_eq!(exit_flush(true, true), ExitFlush::Flush);
    assert_eq!(exit_flush(true, false), ExitFlush::Skip);
    // A coalescer that saw nothing flushes no tally, so skipping it loses no event.
    let rec = Recorder::new(4 << 20);
    assert_eq!(SlotEvents::new().flush(&rec), None);
    assert!(kinds(&rec, EventKind::SlotTally).is_empty());
}
