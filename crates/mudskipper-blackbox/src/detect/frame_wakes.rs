//! `frame_wakes` (470, lane b-fix1, 2026-12-22): from event `frame_wakes`
//! (580), the title's frame waits that slept to the clock's next tick (the
//! frame cap, `MUD_FRAME_INTERVAL_MS`): what they wanted against what they
//! really slept, how late they woke on average and at most, and how many
//! woke 0.5 ms and 1 ms late or more, each way of the spin at the end
//! (`MUD_FRAME_TIMER=1`, `MUD_AB`).
//!
//! Since the review of lane b-fix1 (2026-12-22) only the waits for the
//! frame's origin that slept to the tick are judged: the events with
//! [`AUX_OTHER`] in `aux` sum the waits for other frame events and the
//! waits that slept their own time-out out (polls, short sleeps the timer
//! is at its worst on), which are told beside and never warn or propose.
//! The spin's bit is each wait's own (read as the wait slept), not the
//! second's.
//!
//! Why: the frame cap's sleeps were recorded as wanted, never as slept, so
//! a late wake (the system's timer 0.5-1.5 ms late now and then, as vodka
//! found on processors of 8 cores and more) was not seen. The wait now
//! sleeps to an absolute deadline; this tells whether its wakes keep it, and
//! whether the spin is worth its core.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{AUX_SWITCH, EventKind, EventRec};

/// The share of waits woken 0.5 ms late or more (per mille) from which the
/// wakes are a warning.
pub const LATE_SHARE_PERMILLE: u64 = 50;
/// The average late wake (microseconds) from which the wakes are a warning.
pub const LATE_AVG_US: u64 = 300;
/// Waits needed before a side is judged.
pub const WAITS_JUDGED: u64 = 60;
/// `aux`'s bit of the events of waits that are not the frame cap's (for
/// another frame event than the origin, or slept to their own time-out).
pub const AUX_OTHER: u16 = 0x2000;

/// Sums of one side's events.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Side {
    pub seconds: u64,
    pub waits: u64,
    pub late_half: u64,
    pub late_one: u64,
    pub wanted_us: u64,
    pub slept_us: u64,
    pub late_us: u64,
    pub latest_us: u64,
    pub interval_us: u64,
}

impl Side {
    fn add(&mut self, e: &EventRec) {
        let [waits, half] = unpack_u32x2(e.p[0]);
        let [wanted, slept] = unpack_u32x2(e.p[1]);
        let [late, one] = unpack_u32x2(e.p[2]);
        let [latest, interval] = unpack_u32x2(e.p[3]);
        self.seconds += 1;
        self.waits += waits;
        self.late_half += half;
        self.late_one += one;
        self.wanted_us += wanted;
        self.slept_us += slept;
        self.late_us += late;
        self.latest_us = self.latest_us.max(latest);
        self.interval_us = self.interval_us.max(interval);
    }

    fn per_wait(&self, us: u64) -> u64 {
        us / self.waits.max(1)
    }

    /// Whether its wakes are late enough to warn of.
    pub fn late(&self) -> bool {
        self.waits >= WAITS_JUDGED
            && (self.late_half * 1000 >= self.waits * LATE_SHARE_PERMILLE || self.per_wait(self.late_us) >= LATE_AVG_US)
    }

    fn words(&self) -> String {
        format!(
            "{} sleeping waits over {} s (interval {:.3} ms): wanted {} us and slept {} us a wait on average, woken {} us late on \
             average, {} us the latest; {} woke 0.5 ms late or more ({:.1}%), {} 1 ms or more",
            self.waits,
            self.seconds,
            self.interval_us as f64 / 1e3,
            self.per_wait(self.wanted_us),
            self.per_wait(self.slept_us),
            self.per_wait(self.late_us),
            self.latest_us,
            self.late_half,
            self.late_half as f64 * 100.0 / self.waits.max(1) as f64,
            self.late_one,
        )
    }
}

/// The detector.
pub fn frame_wakes(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::FrameWakes).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let mut sides = [Side::default(); 2];
    let mut others = Side::default();
    let mut worst = (0u64, 0u64);
    for e in &events {
        if e.aux & AUX_OTHER != 0 {
            others.add(e);
            continue;
        }
        sides[usize::from(e.aux & AUX_SWITCH != 0)].add(e);
        let latest = unpack_u32x2(e.p[3])[0];
        if latest > worst.0 {
            worst = (latest, e.id);
        }
    }
    let [off, on] = sides;
    let both = off.waits > 0 && on.waits > 0;
    let late = off.late() || on.late();
    let propose = on.waits == 0 && off.late();
    let mut title = if both {
        format!("frame cap wakes: without the spin {}; with MUD_FRAME_TIMER's spin {}", off.words(), on.words())
    } else if off.waits == 0 && on.waits == 0 {
        "frame cap wakes: no wait for the frame's origin slept to the clock's tick".to_owned()
    } else {
        format!(
            "frame cap wakes{}: {}",
            if on.waits > 0 { " (MUD_FRAME_TIMER's spin on)" } else { "" },
            if on.waits > 0 { on.words() } else { off.words() }
        )
    };
    if others.waits > 0 {
        title.push_str(&format!(
            "; beside them (not judged) {} polls and waits for other frame events slept {} us on average, woken {} us late on average, {} us the latest",
            others.waits,
            others.per_wait(others.slept_us),
            others.per_wait(others.late_us),
            others.latest_us,
        ));
    }
    let mut v = Verdict::new(if late { Severity::Warning } else { Severity::Info }, title);
    v.what = "The title's frame waits sleep to the clock's next tick, an absolute deadline (start plus whole intervals), on a \
              high-resolution waitable timer of the thread's. A wake after the deadline starts the frame late by as much: \
              the frame cap's frames come unevenly."
        .into();
    v.cause = if late {
        "the system's timer woke the frame waits late".into()
    } else {
        "the frame waits woke on time".into()
    };
    if propose {
        v.next.push(
            "A/B the spin at the end (MUD_AB=<n>,MUD_FRAME_TIMER with MUD_FRAME_SPIN_US=1500), capped and standing: compare \
             these late wakes and the frame-time spread"
                .into(),
        );
    }
    v.next.push("judge it with the frame-time spread and the 1% lows at the cap".into());
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = std::iter::once(worst.1).filter(|&id| id > 0).chain(events.iter().take(7).map(|e| e.id)).collect();
    v.key = "pacing:frame_wakes".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2;

    fn ev(id: u64, spin: bool, waits: u64, half: u64, one: u64, late_us: u64, latest: u64) -> EventRec {
        EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 65) as u32,
            kind: EventKind::FrameWakes as u16,
            aux: 65 | if spin { AUX_SWITCH } else { 0 },
            p: [
                pack_u32x2(waits, half),
                pack_u32x2(waits * 5_000, waits * 5_000 + late_us),
                pack_u32x2(late_us, one),
                pack_u32x2(latest, 15_385),
            ],
            ..Default::default()
        }
    }

    fn run(e: &[EventRec]) -> Vec<Verdict> {
        frame_wakes(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn nothing_without_events() {
        assert!(run(&[]).is_empty());
    }

    #[test]
    fn on_time_wakes_are_info() {
        let e: Vec<EventRec> = (1..=3).map(|i| ev(i, false, 65, 0, 0, 65 * 40, 120)).collect();
        let v = run(&e);
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(
            v[0].title.contains("195 sleeping waits over 3 s (interval 15.385 ms): wanted 5000 us and slept 5040 us")
                && v[0].title.contains("woken 40 us late on average, 120 us the latest; 0 woke 0.5 ms late or more (0.0%)"),
            "{}",
            v[0].title
        );
        assert!(v[0].next.iter().all(|n| !n.contains("MUD_FRAME_SPIN_US")));
    }

    #[test]
    fn late_wakes_without_the_spin_warn_and_propose_it() {
        let e: Vec<EventRec> = (1..=2).map(|i| ev(i, false, 65, 10, 3, 65 * 200, 1_400 + i)).collect();
        let v = run(&e);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("20 woke 0.5 ms late or more (15.4%), 6 1 ms or more"), "{}", v[0].title);
        assert!(v[0].title.contains("1402 us the latest"), "{}", v[0].title);
        assert_eq!(v[0].events[0], 2, "the latest wake's event first");
        assert!(v[0].next.iter().any(|n| n.contains("MUD_FRAME_SPIN_US=1500")));
    }

    #[test]
    fn both_ways_are_told_and_a_high_average_warns() {
        let mut e = vec![ev(1, false, 65, 0, 0, 65 * 350, 480)];
        e.push(ev(2, true, 65, 0, 0, 65 * 5, 30));
        let v = run(&e);
        assert_eq!(v[0].severity, Severity::Warning, "350 us late on average");
        assert!(v[0].title.contains("without the spin 65 sleeping waits") && v[0].title.contains("with MUD_FRAME_TIMER's spin 65"));
        assert!(v[0].next.iter().all(|n| !n.contains("MUD_FRAME_SPIN_US")), "both ways ran: no proposal");
    }

    #[test]
    fn polls_and_other_events_are_told_but_never_judged() {
        // Late polls alone: no warning, no proposal.
        let mut poll = ev(1, false, 200, 150, 90, 200 * 900, 2_000);
        poll.aux |= AUX_OTHER;
        let v = run(std::slice::from_ref(&poll));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("frame cap wakes: no wait for the frame's origin slept"), "{}", v[0].title);
        assert!(v[0].title.contains("beside them (not judged) 200 polls and waits for other frame events"), "{}", v[0].title);
        assert!(v[0].next.iter().all(|n| !n.contains("MUD_FRAME_SPIN_US")));
        // Beside on-time origin waits they change nothing of the verdict.
        let mut e: Vec<EventRec> = (2..=4).map(|i| ev(i, false, 65, 0, 0, 65 * 40, 120)).collect();
        e.push(poll);
        let v = run(&e);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("195 sleeping waits over 3 s") && v[0].title.contains("120 us the latest; 0 woke"), "{}", v[0].title);
        assert!(v[0].title.contains("woken 900 us late on average, 2000 us the latest"), "{}", v[0].title);
    }

    #[test]
    fn few_waits_are_not_judged() {
        let v = run(&[ev(1, false, 10, 9, 9, 10 * 2_000, 3_000)]);
        assert_eq!(v[0].severity, Severity::Info);
    }
}
