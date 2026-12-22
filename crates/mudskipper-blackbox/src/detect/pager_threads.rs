//! Lane rw-pager (2026-12-20): the pager's commits and decommits on the
//! game's threads against ours (`MUD_PAGER_DEFER`, `MUD_PAGER_KEEP_BG`),
//! from the `pager_threads` event (316), by switch side.
//!
//! In the user's city drives 126 of 201 hitches were the game's own job
//! workers late while the city streamed in, and the pager's changes on
//! those threads grew with them (7.5 ms in a late frame against 1.7 in a
//! smooth one). This tells how much of that time each side of the switches
//! left on the game's threads, what moved to ours, and whether the queue
//! was too small (changes made at once for want of room or its lock).

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// Game-thread ms a second of the pager's changes from which, with neither
/// switch on, the verdict warns (try them).
const GAME_MS_WARN: f64 = 5.0;

/// The share of blocks changed at once (queue full or busy) among those
/// given to our thread from which the verdict warns.
const AT_ONCE_WARN: f64 = 0.1;

#[derive(Default, Clone, Copy)]
struct Side {
    seconds: u64,
    commit_us: u64,
    decommit_us: u64,
    background_us: u64,
    most_us: u64,
    deferred: u64,
    at_once: u64,
    most_queued_pages: u64,
}

impl Side {
    fn add(&mut self, e: &EventRec) {
        let lo = |x: u64| x & 0xFFFF_FFFF;
        let hi = |x: u64| x >> 32;
        self.seconds += 1;
        self.commit_us += lo(e.p[0]);
        self.decommit_us += hi(e.p[0]);
        self.background_us += lo(e.p[1]);
        self.most_us = self.most_us.max(hi(e.p[1]));
        self.most_queued_pages = self.most_queued_pages.max(hi(e.p[2]));
        self.deferred += lo(e.p[3]);
        self.at_once += hi(e.p[3]);
    }

    /// ms a second.
    fn per(&self, us: u64) -> f64 {
        us as f64 / 1000.0 / self.seconds.max(1) as f64
    }

    fn game(&self) -> f64 {
        self.per(self.commit_us + self.decommit_us)
    }

    fn text(&self, name: &str) -> String {
        format!(
            "{name}: {} s, on the game's threads {:.2} ms a second (commits {:.2}, decommits and keeps {:.2}, the longest \
             one {:.2} ms), on ours {:.2} ms a second, {:.1} runs a second given to ours, {:.2} blocks a second changed at \
             once for want of room or its lock, the most queued {:.1} MB",
            self.seconds,
            self.game(),
            self.per(self.commit_us),
            self.per(self.decommit_us),
            self.most_us as f64 / 1000.0,
            self.per(self.background_us),
            self.deferred as f64 / self.seconds.max(1) as f64,
            self.at_once as f64 / self.seconds.max(1) as f64,
            self.most_queued_pages as f64 / 16.0,
        )
    }
}

/// One verdict: the pager's change time on the game's threads and ours, a
/// second, with the switches off and on (either; `MUD_AB` phases split by
/// the event's aux). A warning when the game's threads still pay 5 ms a
/// second or more with both off, or when the queue turned 10% or more of
/// its blocks away.
pub fn pager_threads(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PagerThreads).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let mut side = [Side::default(); 2];
    let mut warm = false;
    for e in &events {
        side[usize::from(e.aux & 3 != 0)].add(e);
        warm |= e.aux & 4 != 0;
    }
    let [off, on] = side;
    let title = match (off.seconds, on.seconds) {
        (_, 0) => format!("the pager's changes on the game's threads: {:.2} ms a second (switches off)", off.game()),
        (0, _) => format!(
            "the pager's changes on the game's threads: {:.2} ms a second, {:.2} on our thread (switches on)",
            on.game(),
            on.per(on.background_us)
        ),
        _ => format!(
            "the pager's changes on the game's threads: {:.2} ms a second off, {:.2} on (our thread {:.2})",
            off.game(),
            on.game(),
            on.per(on.background_us)
        ),
    };
    let turned_away = on.deferred > 0 && on.at_once as f64 >= AT_ONCE_WARN * on.deferred as f64;
    let severity = if (on.seconds == 0 && off.game() >= GAME_MS_WARN) || turned_away {
        Severity::Warning
    } else {
        Severity::Info
    };
    let mut v = Verdict::new(severity, title);
    let mut parts = Vec::new();
    if off.seconds > 0 {
        parts.push(off.text("MUD_PAGER_DEFER and MUD_PAGER_KEEP_BG off"));
    }
    if on.seconds > 0 {
        parts.push(on.text("either on"));
    }
    v.what = format!("{}; the warm pool (MUD_PAGER_KEEP_MB) {}.", parts.join("; "), if warm { "on" } else { "off" });
    v.cause = if turned_away {
        "our thread's queue was full or busy for many blocks (256 MB cap): their changes ran on the game's threads as before"
            .into()
    } else {
        "a decommit is an address-space lock and a TLB shootdown on the calling thread, a commit zero-fill faults; in the \
         city they run on the game's job workers while the city streams in"
            .into()
    };
    if on.seconds == 0 {
        v.next.push("A/B it: MUD_AB=20,MUD_PAGER_DEFER (and with MUD_PAGER_KEEP_MB=256, MUD_PAGER_KEEP_BG)".into());
    }
    if !warm {
        v.next.push("For commits too: MUD_PAGER_KEEP_MB=256 with MUD_PAGER_KEEP_BG=1 (up to 256 MB more RAM)".into());
    }
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "hle:pager_threads".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2 as pk;

    fn rec(us: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: us, us, frame: (us / 16_000) as u32, kind: EventKind::PagerThreads as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn splits_the_game_threads_time_by_switch_side() {
        assert!(pager_threads(&view(&[])).is_empty());
        // Off: 12 ms a second on the game's threads; warns.
        let off = [rec(1_000_000, 0, [pk(4000, 8000), pk(0, 5700), 0, 0])];
        let v = pager_threads(&view(&off));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("12.00 ms a second (switches off)"), "{}", v[0].title);
        assert!(v[0].what.contains("the longest one 5.70 ms"), "{}", v[0].what);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_AB=20,MUD_PAGER_DEFER")));
        // An A/B: the decommits moved to ours.
        let ab = [
            rec(1_000_000, 0, [pk(4000, 8000), 0, 0, 0]),
            rec(2_000_000, 1, [pk(4000, 100), pk(7900, 300), pk(2, 32), pk(500, 1)]),
        ];
        let v = pager_threads(&view(&ab));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("12.00 ms a second off, 4.10 on (our thread 7.90)"), "{}", v[0].title);
        assert!(v[0].what.contains("the most queued 2.0 MB"), "{}", v[0].what);
        // The queue turned many away.
        let full = [rec(1_000_000, 5, [0, 0, 0, pk(100, 50)])];
        let v = pager_threads(&view(&full));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("queue was full"), "{}", v[0].cause);
        assert!(v[0].what.contains("warm pool (MUD_PAGER_KEEP_MB) on"), "{}", v[0].what);
    }
}
