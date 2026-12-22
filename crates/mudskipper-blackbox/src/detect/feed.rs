//! Lane r-feed (2026-12-22): verdicts on the fed graphics heap's v0.8.1
//! form (`MUD_HEAP_FEED=1` with `MUD_HEAP_FEED_FAST=1`).
//!
//! - `heapfeed_asks` (532), from event 646: the title's announcements on
//!   the lock-free path and on the lock path, and the switches in effect;
//!   warns when the lock-free path was asked for and most announcements
//!   still took the lock (a twin being filled all along, or the check on).
//! - `heapfeed_batch` (533), from event 647: pieces under 256 B batched
//!   per thread, the flushes, the rings full and the threads with no ring.
//! - `heapfeed_wait` (534), from event 648: submissions that waited for
//!   announcements still being copied, their time and the longest; warns
//!   when a wait passed 0.2 ms (a cost on the title's submitting thread).
//! - `heapfeed_unannounced` (535), from event 649 (diagnostics builds,
//!   `MUD_HEAP_FEED_CHECK=1`): flips where title memory held bytes no
//!   announcement carried. Must be 0: any is a stale constant on the card.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// The cited events' ids: the first eight.
fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// `heapfeed_asks` (532).
pub fn heapfeed_asks(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::HeapfeedAsks).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [fast, locked] = unpack_u32x2(last.p[2]);
    let (kib_fast, kib_locked) = events.iter().fold((0u64, 0u64), |(a, b), e| {
        let [x, y] = unpack_u32x2(e.p[1]);
        (a + x, b + y)
    });
    let mode = last.p[3];
    let fast_on = mode & 2 != 0;
    let all = fast + locked;
    let share = if all > 0 { 100.0 * (fast as f64) / all as f64 } else { 0.0 };
    let mostly_locked = fast_on && mode & 8 == 0 && all > 1000 && share < 50.0;
    let mut v = Verdict::new(
        if mostly_locked { Severity::Warning } else { Severity::Info },
        format!(
            "Fed graphics heap: {all} announcements, {fast} without the lock ({share:.1}%), {locked} with it; {:.1} MB and {:.1} MB \
             put in the twins; MUD_HEAP_FEED_FAST {}, batching {}, check {}",
            kib_fast as f64 / 1024.0,
            kib_locked as f64 / 1024.0,
            if fast_on { "on" } else { "off" },
            if mode & 4 != 0 { "on" } else { "off" },
            if mode & 8 != 0 { "on" } else { "off" },
        ),
    );
    v.what = "The title says which bytes of its graphics heap it wrote; each range is copied into the heap's twin in card \
              memory. The v0.8.1 form copies with no lock (each thread holds a snapshot of the twins and the card's own \
              ranges); the old form takes one lock per announcement on every title thread."
        .into();
    v.cause = if mostly_locked {
        "most announcements took the lock path with the lock-free one on: a twin being filled (announcements wait on the lock \
         then) or the check forcing it"
            .into()
    } else if fast_on {
        "the lock-free path in use".into()
    } else {
        "the lock path (MUD_HEAP_FEED_FAST off)".into()
    };
    if mostly_locked {
        v.next.push("look at the twin's lines for a twin made again and again (TWIN, MUD_PORT_TWIN)".into());
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "feed:heapfeed_asks".into();
    vec![v]
}

/// `heapfeed_batch` (533).
pub fn heapfeed_batch(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::HeapfeedBatch).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [batched, flushes] = unpack_u32x2(last.p[2]);
    let [full, no_ring] = unpack_u32x2(last.p[3]);
    let (bytes, at_once) = events.iter().fold((0u64, 0u64), |(a, b), e| {
        (a + unpack_u32x2(e.p[0])[1], b + unpack_u32x2(e.p[1])[1])
    });
    let per = if flushes > 0 { (batched as f64) / (flushes as f64) } else { 0.0 };
    let mut v = Verdict::new(
        if no_ring > 0 { Severity::Warning } else { Severity::Info },
        format!(
            "Fed heap batching: {batched} pieces under 256 B ({:.1} MB) batched per thread and copied in {flushes} flushes ({per:.1} \
             a flush), {at_once} pieces copied at once, {full} flushes for a full ring, {no_ring} pieces with no ring left",
            bytes as f64 / (1 << 20) as f64
        ),
    );
    v.what = "A piece under 256 B goes into its thread's ring (64 runs, 16 KiB, adjacent runs joined) and is copied from title \
              memory with the others at the next submission, flip or full ring: fewer, larger writes to card memory over the bus."
        .into();
    v.cause = if no_ring > 0 {
        "more than 64 threads announced: those past them copy at once (correct, not batched)".into()
    } else {
        "as designed".into()
    };
    v.confidence = 0.7;
    cite(&mut v, &events);
    v.key = "feed:heapfeed_batch".into();
    vec![v]
}

/// `heapfeed_wait` (534).
pub fn heapfeed_wait(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::HeapfeedWait).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [waited, over] = unpack_u32x2(last.p[2]);
    let (looked, us) = events.iter().fold((0u64, 0u64), |(a, b), e| {
        (a + unpack_u32x2(e.p[0])[0], b + unpack_u32x2(e.p[1])[0])
    });
    let most = events.iter().map(|e| e.p[3]).max().unwrap_or(0);
    let each = if waited > 0 { us as f64 / (waited as f64) } else { 0.0 };
    let mut v = Verdict::new(
        if over > 0 { Severity::Warning } else { Severity::Info },
        format!(
            "Fed heap in-flight wait: {waited} submissions of {looked} waited for announcements still being copied ({:.2} ms in all, \
             {each:.0} µs each, the longest {most} µs), {over} waits over 0.2 ms",
            us as f64 / 1e3
        ),
    );
    v.what = "Before a submission goes to the card, the copies other threads started into the twin are waited for, so the card \
              never reads a range half-written (the lock path left this open)."
        .into();
    v.cause = if over > 0 {
        "long copies (large announcements) on other threads as the title submitted: time on the title's submitting thread".into()
    } else {
        "the wait cost nothing worth naming".into()
    };
    if over > 0 {
        v.next.push("compare MUD_HEAP_FEED_FAST=0 by MUD_AB: the title's submit time against the wait".into());
    }
    v.confidence = 0.7;
    cite(&mut v, &events);
    v.key = "feed:heapfeed_wait".into();
    vec![v]
}

/// `heapfeed_unannounced` (535).
pub fn heapfeed_unannounced(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::HeapfeedCheck).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [checked, differing] = unpack_u32x2(last.p[2]);
    let bytes = last.p[3];
    let mut v = Verdict::new(
        if differing > 0 { Severity::Warning } else { Severity::Info },
        format!("Fed heap check: {checked} flips checked, {differing} with bytes no announcement carried ({bytes} bytes)"),
    );
    v.what = "Diagnostics (MUD_HEAP_FEED_CHECK=1): at each flip, title memory is compared with what the feed put in the twin, \
              outside the transient pool and the card's own ranges. A difference is a CPU write the card does not see."
        .into();
    v.cause = if differing > 0 {
        "a write the 17 hooks do not announce: the HEAPFEED check's warning lines name the ranges and the heap's part".into()
    } else {
        "every write announced".into()
    };
    if differing > 0 {
        v.next.push("read the 'fed graphics heap check' warnings for the ranges; keep MUD_HEAP_FEED off until found".into());
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "feed:heapfeed_unannounced".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2;

    fn ev(id: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame: (id * 60) as u32, kind: kind as u16, aux: 60, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_events() {
        assert!(heapfeed_asks(&view(&[])).is_empty());
        assert!(heapfeed_batch(&view(&[])).is_empty());
        assert!(heapfeed_wait(&view(&[])).is_empty());
        assert!(heapfeed_unannounced(&view(&[])).is_empty());
    }

    #[test]
    fn asks_tell_the_share_and_warn_when_mostly_locked() {
        let ok = [ev(1, EventKind::HeapfeedAsks, [0, pack_u32x2(2048, 0), pack_u32x2(9000, 1000), 1 | 2 | 4])];
        let v = heapfeed_asks(&view(&ok));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("10000 announcements, 9000 without the lock (90.0%)") && v[0].title.contains("2.0 MB"), "{}", v[0].title);
        let locked = [ev(1, EventKind::HeapfeedAsks, [0, 0, pack_u32x2(100, 5000), 1 | 2])];
        assert_eq!(heapfeed_asks(&view(&locked))[0].severity, Severity::Warning);
        let off = [ev(1, EventKind::HeapfeedAsks, [0, 0, pack_u32x2(0, 5000), 1])];
        let v = heapfeed_asks(&view(&off));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].cause.contains("FAST off"), "{}", v[0].cause);
    }

    #[test]
    fn batching_is_told_and_no_ring_warns() {
        let ok = [ev(1, EventKind::HeapfeedBatch, [pack_u32x2(400, 1 << 20), pack_u32x2(40, 9), pack_u32x2(400, 40), 0])];
        let v = heapfeed_batch(&view(&ok));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("400 pieces under 256 B (1.0 MB)") && v[0].title.contains("40 flushes (10.0 a flush), 9 pieces"), "{}", v[0].title);
        let full = [ev(1, EventKind::HeapfeedBatch, [0, 0, pack_u32x2(1, 1), pack_u32x2(0, 3)])];
        assert_eq!(heapfeed_batch(&view(&full))[0].severity, Severity::Warning);
    }

    #[test]
    fn waits_over_a_fifth_of_a_millisecond_warn() {
        let ok = [
            ev(1, EventKind::HeapfeedWait, [pack_u32x2(600, 10), pack_u32x2(300, 0), pack_u32x2(10, 0), 60]),
            ev(2, EventKind::HeapfeedWait, [pack_u32x2(600, 0), 0, pack_u32x2(10, 0), 0]),
        ];
        let v = heapfeed_wait(&view(&ok));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("10 submissions of 1200 waited") && v[0].title.contains("30 µs each, the longest 60 µs"), "{}", v[0].title);
        let slow = [ev(1, EventKind::HeapfeedWait, [pack_u32x2(5, 1), pack_u32x2(900, 1), pack_u32x2(1, 1), 900])];
        assert_eq!(heapfeed_wait(&view(&slow))[0].severity, Severity::Warning);
    }

    #[test]
    fn unannounced_bytes_warn() {
        let ok = [ev(1, EventKind::HeapfeedCheck, [pack_u32x2(60, 0), 0, pack_u32x2(600, 0), 0])];
        assert_eq!(heapfeed_unannounced(&view(&ok))[0].severity, Severity::Info);
        let bad = [ev(1, EventKind::HeapfeedCheck, [pack_u32x2(60, 2), 48, pack_u32x2(600, 2), 48])];
        let v = heapfeed_unannounced(&view(&bad));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("600 flips checked, 2 with bytes no announcement carried (48 bytes)"), "{}", v[0].title);
    }
}
