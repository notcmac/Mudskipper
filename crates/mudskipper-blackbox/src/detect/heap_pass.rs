//! Lane line-aside (swarm 6, 2026-12-22): the heap's buffer-view pass and
//! our line's waits for it at a list's turn (`aside.rs:165`, the largest
//! named part of the 1 % lows in the Phase 1 sessions).
//!
//! - `heap_pass_mode` (600), from event 720: per `MUD_ASIDE_HEAP` mode seen
//!   (off, early, inline), the waits for the pass that waited, their ms a
//!   second and each; with the switch on, how often the frame's early look
//!   had ended when its top-up was begun; with both sides in one run (an
//!   `MUD_AB` A/B), the waits avoided a second. Warns when the switch is on
//!   and the line waits as long as with it off, or the early looks are
//!   seldom done in time.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// One mode's seconds summed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Side {
    seconds: u64,
    ready: u64,
    waits: u64,
    waited_us: u64,
    early: u64,
    top_ups: u64,
    early_ended: u64,
    lock_us: u64,
}

impl Side {
    fn add(&mut self, e: &EventRec) {
        let [_, early, top_ups, ended] = unpack_u16x4(e.p[0]);
        let [ready, waits] = unpack_u32x2(e.p[1]);
        let [waited, lock] = unpack_u32x2(e.p[2]);
        self.seconds += 1;
        self.ready += ready;
        self.waits += waits;
        self.waited_us += waited;
        self.early += early;
        self.top_ups += top_ups;
        self.early_ended += ended;
        self.lock_us += lock;
    }

    /// Ms waited a second.
    fn ms_a_second(&self) -> f64 {
        self.waited_us as f64 / 1e3 / self.seconds.max(1) as f64
    }

    /// Share of the turns that waited.
    fn waited_share(&self) -> f64 {
        self.waits as f64 / (self.waits + self.ready).max(1) as f64
    }

    fn words(&self, name: &str) -> String {
        let each = if self.waits > 0 {
            self.waited_us as f64 / 1e3 / self.waits as f64
        } else {
            0.0
        };
        let mut s = format!(
            "{name}: the line waited at {:.0}% of {} turns, {:.2} ms a second ({each:.2} ms each, {} s)",
            self.waited_share() * 100.0,
            self.waits + self.ready,
            self.ms_a_second(),
            self.seconds
        );
        if self.top_ups > 0 {
            s += &format!(
                "; early look done at {:.0}% of {} top-ups, top-ups waited {:.2} ms a second for it",
                self.early_ended as f64 * 100.0 / self.top_ups as f64,
                self.top_ups,
                self.lock_us as f64 / 1e3 / self.seconds.max(1) as f64
            );
        }
        s
    }
}

const NAMES: [&str; 3] = ["off", "early", "inline"];

/// `heap_pass_mode` (600).
pub fn heap_pass_mode(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::HeapPassMode).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let mut sides = [Side::default(); 3];
    for e in &events {
        let mode = (unpack_u16x4(e.p[0])[0] as usize).min(2);
        sides[mode].add(e);
    }
    let off = sides[0];
    let on: Vec<(usize, Side)> = (1..3)
        .filter(|&m| sides[m].seconds > 0)
        .map(|m| (m, sides[m]))
        .collect();
    let mut parts: Vec<String> = (0..3)
        .filter(|&m| sides[m].seconds > 0)
        .map(|m| sides[m].words(&format!("MUD_ASIDE_HEAP {}", NAMES[m])))
        .collect();
    let mut warn = Vec::new();
    for &(m, side) in &on {
        if off.seconds > 0 {
            let avoided = off.ms_a_second() - side.ms_a_second();
            parts.push(format!(
                "{}: {avoided:.2} ms a second of waits avoided against off",
                NAMES[m]
            ));
            if avoided <= 0.0 && off.ms_a_second() > 0.1 {
                warn.push(format!("{} waits no less than off", NAMES[m]));
            }
        }
        if side.top_ups >= 10 && side.early_ended * 2 < side.top_ups {
            warn.push(format!(
                "{}'s early look was done in time at under half the top-ups",
                NAMES[m]
            ));
        }
    }
    let mut v = Verdict::new(
        if warn.is_empty() {
            Severity::Info
        } else {
            Severity::Warning
        },
        format!(
            "Heap buffer-view pass at the lists' turns: {}",
            parts.join("; ")
        ),
    );
    v.what = "Our line waits at a list's turn (aside.rs Coming::wait) for the heap's buffer-view pass, begun at the frame's first \
              list that picks views. MUD_ASIDE_HEAP=early looks at the written slots at the frame's start, so the pass at the \
              list is a short top-up; =inline also runs that top-up on the recording thread, so no list waits at its turn."
        .into();
    v.cause = if !warn.is_empty() {
        warn.join("; ")
    } else if on.is_empty() {
        "the switch is off: these are today's waits (the baseline for an A/B)".into()
    } else {
        "the early look takes the pass's slow part off the line".into()
    };
    if on.is_empty() && off.waits > 0 {
        v.next.push(
            "A/B it standing: MUD_AB=10,MUD_ASIDE_HEAP (early), or MUD_ASIDE_HEAP=inline with it"
                .into(),
        );
    }
    v.confidence = 0.7;
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
    v.key = "line:heap_pass_mode".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(
        id: u64,
        mode: u64,
        ready: u64,
        waits: u64,
        waited_us: u64,
        top_ups: u64,
        ended: u64,
    ) -> EventRec {
        EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 60) as u32,
            kind: EventKind::HeapPassMode as u16,
            aux: 60,
            p: [
                pack_u16x4(mode, top_ups, top_ups, ended),
                pack_u32x2(ready, waits),
                pack_u32x2(waited_us, 0),
                pack_u32x2(0, 100),
            ],
            ..Default::default()
        }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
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
        assert!(heap_pass_mode(&view(&[])).is_empty());
    }

    #[test]
    fn off_alone_is_the_baseline() {
        let e = [
            ev(1, 0, 40, 15, 60_000, 0, 0),
            ev(2, 0, 40, 15, 60_000, 0, 0),
        ];
        let v = heap_pass_mode(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].title.contains(
                "MUD_ASIDE_HEAP off: the line waited at 27% of 110 turns, 60.00 ms a second"
            ),
            "{}",
            v[0].title
        );
        assert!(v[0].cause.contains("baseline"));
        assert!(!v[0].next.is_empty());
    }

    #[test]
    fn an_ab_tells_the_waits_avoided() {
        let e = [
            ev(1, 0, 40, 15, 60_000, 0, 0),
            ev(2, 1, 54, 1, 2_000, 55, 54),
        ];
        let v = heap_pass_mode(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].title
                .contains("early: 58.00 ms a second of waits avoided against off"),
            "{}",
            v[0].title
        );
        assert!(
            v[0].title.contains("early look done at 98% of 55 top-ups"),
            "{}",
            v[0].title
        );
    }

    #[test]
    fn no_gain_or_late_early_looks_warn() {
        let e = [
            ev(1, 0, 40, 15, 6_000, 0, 0),
            ev(2, 2, 40, 15, 7_000, 55, 10),
        ];
        let v = heap_pass_mode(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(
            v[0].cause.contains("inline waits no less than off"),
            "{}",
            v[0].cause
        );
        assert!(v[0].cause.contains("under half"), "{}", v[0].cause);
    }
}
