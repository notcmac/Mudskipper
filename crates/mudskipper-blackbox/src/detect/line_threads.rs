//! Lane rw-threads (2026-12-20): the line's work spread over threads.
//!
//! - `flush_wake` (event 360, the GPU crate's `shadow::flushwake`): how late
//!   the kept threads begin the line's flushes of refreshes (about 20 a
//!   frame in the city, 3.6-4.1 ms of the line's 7.8 ms of lists' steps),
//!   and with `MUD_FLUSH_PREWAKE` what keeping them awake for the flush
//!   cost. A warning when they begin 30 µs or more late on average and the
//!   switch is off: the next A/B.
//! - `present_mark` (event 361, `host::present_off`): the present's order
//!   mark, the one part of a present left on the line, split into the
//!   submission lock, settles and the rest.

use super::{Severity, Verdict, View};
use crate::schema::EventKind;

/// A mean start of the kept threads this late (µs) is worth a warning.
pub const LATE_START_US: f64 = 30.0;
/// An order mark this long on average (ms) is worth a warning.
pub const MARK_WARN_MS: f64 = 0.5;

/// The kept threads at the line's flushes.
pub fn flush_wake(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::FlushWake).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let frames: u64 = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1);
    let weigh = |f: &dyn Fn(&[u64; 4]) -> f64| {
        events.iter().map(|e| f(&e.p) * f64::from(e.aux & 0x7fff)).sum::<f64>() / frames as f64
    };
    let flushes = weigh(&|p| p[0] as f64) / 10.0;
    if flushes <= 0.0 {
        return Vec::new();
    }
    // (The starts are per flush: weighed by the flushes too.)
    let by_flush = |i: usize| {
        let w: f64 = events.iter().map(|e| e.p[0] as f64 * f64::from(e.aux & 0x7fff)).sum();
        events.iter().map(|e| e.p[i] as f64 * e.p[0] as f64 * f64::from(e.aux & 0x7fff)).sum::<f64>() / w.max(1e-9) / 10.0
    };
    let (start, latest) = (by_flush(1), by_flush(2));
    let spun_ms = weigh(&|p| (p[3] >> 32) as f64) / 1000.0;
    let came = weigh(&|p| (p[3] & 0xffff_ffff) as f64) / 10.0;
    let prewake = spun_ms > 0.0 || came > 0.0;
    let late = start >= LATE_START_US && !prewake;
    let mut v = Verdict::new(
        if late { Severity::Warning } else { Severity::Info },
        format!("the kept threads began the line's flushes {start:.0} µs late on average ({flushes:.1} flushes a frame)"),
    );
    v.what = format!(
        "Over {frames} frames ({} lines): {flushes:.1} flushes of refreshes a frame; a kept thread began its part {start:.1} µs \
         after the flush began on average, the last one {latest:.1} µs; woken ahead (MUD_FLUSH_PREWAKE): {came:.1} flushes a \
         frame came while they were awake, {spun_ms:.2} ms of threads awake for them a frame.",
        events.len(),
    );
    v.cause = if prewake {
        "MUD_FLUSH_PREWAKE: the kept threads woken once the asking is done, awake until the flush comes".into()
    } else {
        "the kept threads sleep between flushes and are woken by the flush: the line does more of it itself and waits for the tail".into()
    };
    if late {
        v.next.push("A/B MUD_FLUSH_PREWAKE (MUD_AB=45,MUD_FLUSH_PREWAKE): the line's lists' steps and line_parts' flush wall".into());
    }
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "flush_wake".into();
    vec![v]
}

/// The present's order mark on the line.
pub fn present_mark(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::PresentMark).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let presents: u64 = events.iter().map(|e| u64::from(e.aux)).sum::<u64>().max(1);
    let sum = |i: usize| events.iter().map(|e| e.p[i]).sum::<u64>() as f64 / 1000.0;
    let (mark, lock, settles) = (sum(0), sum(1), sum(2));
    let most = events.iter().map(|e| e.p[3]).max().unwrap_or(0) as f64 / 1000.0;
    let each = mark / presents as f64;
    let rest = (mark - lock - settles).max(0.0);
    let warn = each >= MARK_WARN_MS;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!("the present's order mark took the line {each:.2} ms a present"),
    );
    v.what = format!(
        "{presents} presents off the line: their order marks {mark:.1} ms in all ({each:.3} ms each, the longest {most:.2}); of it \
         the submission lock {lock:.1} ms, settles {settles:.1} ms, the rest of the submission {rest:.1} ms."
    );
    v.cause = if lock >= rest && lock >= settles {
        "the mark waited for the submission lock, held by another thread (a settle or a copy-back)".into()
    } else if settles >= rest {
        "the mark's submission settled flights first".into()
    } else {
        "the mark goes through a whole submission (asking, sweep, sending) for an empty list".into()
    };
    if warn {
        v.next.push("A cheaper mark: a signal on the drawing queue behind the frame's last submission, not a whole submission".into());
    }
    v.confidence = 0.6;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "present_mark".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 1000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_the_events() {
        assert!(flush_wake(&view(&[])).is_empty());
        assert!(present_mark(&view(&[])).is_empty());
        assert!(flush_wake(&view(&[ev(EventKind::FlushWake, 1, 50, [0; 4])])).is_empty());
    }

    #[test]
    fn late_starts_warn_without_the_switch_and_inform_with_it() {
        let e = [ev(EventKind::FlushWake, 1, 50, [200, 600, 900, 0]), ev(EventKind::FlushWake, 2, 50, [200, 400, 700, 0])];
        let v = flush_wake(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("50 µs late") && v[0].title.contains("20.0 flushes"), "{}", v[0].title);
        let on = [ev(EventKind::FlushWake, 1, 50, [200, 600, 900, (1_500 << 32) | 180])];
        let v = flush_wake(&view(&on));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("18.0 flushes") && v[0].what.contains("1.50 ms"), "{}", v[0].what);
    }

    #[test]
    fn the_mark_names_its_biggest_part() {
        let e = [ev(EventKind::PresentMark, 1, 200, [160_000, 100_000, 10_000, 9_000])];
        let v = present_mark(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("0.80 ms"), "{}", v[0].title);
        assert!(v[0].cause.contains("submission lock"), "{}", v[0].cause);
        let e = [ev(EventKind::PresentMark, 1, 200, [40_000, 0, 0, 900])];
        let v = present_mark(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].cause.contains("whole submission"), "{}", v[0].cause);
    }
}
