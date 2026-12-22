//! Lane cpu-line (2026-12-19): the submitting thread's preparing by part
//! over the run (event 240, `line_parts`, the GPU crate's `host::lineparts`).
//!
//! An info verdict ranks the parts a frame (before the preparing's clock,
//! the write watch's asking, the lists' steps, what comes after them) and the
//! flushes of refreshes' shape; a warning when the line ran others' jobs on
//! the kept threads, or stood waiting for its helpers, for half a
//! millisecond a frame or more (`MUD_LINE_POOL` gives it threads of its own).

use crate::payload::unpack_u32x2;
use crate::schema::EventKind;
use super::{Severity, Verdict, View};

/// Others' jobs plus the wait for the helpers, ms a frame, from which the
/// verdict warns.
const POOL_WARN_MS: f64 = 0.5;

pub fn line_parts(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::LineParts).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let frames: u64 = events.iter().map(|e| u64::from(e.aux & 0x7fff)).sum::<u64>().max(1);
    let sum = |i: usize, half: usize| events.iter().map(|e| unpack_u32x2(e.p[i])[half]).sum::<u64>();
    let ms = |us: u64| us as f64 / 1000.0 / frames as f64;
    let (before, asking, steps, after) = (ms(sum(0, 0)), ms(sum(0, 1)), ms(sum(1, 0)), ms(sum(1, 1)));
    let (wall, own) = (ms(sum(2, 0)), ms(sum(2, 1)));
    let (others, wait) = (ms(sum(3, 0)), ms(sum(3, 1)));
    let mut parts = [("the lists' steps", steps), ("the write watch's asking", asking), ("after the steps", after), ("before the clock", before)];
    parts.sort_by(|a, b| b.1.total_cmp(&a.1));
    let pool = others + wait;
    let severity = if pool >= POOL_WARN_MS { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "the line's preparing a frame: {} {:.1} ms, {} {:.1}, {} {:.1}, {} {:.1}; the line with its helpers {:.2} ms",
            parts[0].0, parts[0].1, parts[1].0, parts[1].1, parts[2].0, parts[2].1, parts[3].0, parts[3].1, pool,
        ),
    );
    v.what = format!(
        "Over {frames} frames ({} lines): before the preparing's clock {before:.2} ms a frame, the write watch's asking {asking:.2}, \
         the lists' steps {steps:.2}, after them {after:.2}; refresh flushes {wall:.2} ms of wall time for {own:.2} ms of the \
         refreshes' own on all threads ({:.1}x); others' jobs run by the line {others:.2} ms, its wait for its helpers {wait:.2}.",
        events.len(),
        if wall > 0.0 { own / wall } else { 0.0 },
    );
    v.cause = if severity == Severity::Warning {
        "the line's spread work shares the kept threads' queue with others' (compares after the card, other threads' texture \
         splits): it runs their jobs while its own wait, or waits for threads busy with them"
            .into()
    } else {
        "the submitting line's own work per frame, by part".into()
    };
    if severity == Severity::Warning {
        v.next.push("A/B MUD_LINE_POOL (the line's own kept threads): MUD_AB=20,MUD_LINE_POOL standing".into());
    }
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "cpu:line_parts".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;
    use crate::schema::EventRec;

    fn ev(frame: u32, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 1000, frame, kind: EventKind::LineParts as u16, aux: 50, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_the_event() {
        assert!(line_parts(&view(&[])).is_empty());
    }

    #[test]
    fn parts_ranked_and_the_pool_warned() {
        // 50 frames each: asking 4 ms a frame, steps 6, after 2, before 1.
        let p = |others: u64| [pack_u32x2(50_000, 200_000), pack_u32x2(300_000, 100_000), pack_u32x2(140_000, 275_000), pack_u32x2(others, 10_000)];
        let e = [ev(50, p(0)), ev(100, p(0))];
        let v = line_parts(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("the line's preparing a frame: the lists' steps 6.0 ms, the write watch's asking 4.0"), "{}", v[0].title);
        assert!(v[0].what.contains("2.80 ms of wall time for 5.50"), "{}", v[0].what);
        let e = [ev(50, p(40_000)), ev(100, p(40_000))];
        let v = line_parts(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].next[0].contains("MUD_LINE_POOL"));
    }
}
