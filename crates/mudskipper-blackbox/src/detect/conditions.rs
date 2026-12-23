//! Lane m-report (2026-12-22): the run's conditions from event 521
//! `sys_load` (the GPU crate's `sysload`, about once a second): the fast
//! cores' clock and the other processes' share of all processors. The report
//! shows them in its header ([`Conditions::text`]); `sys_conditions`
//! (detector 411) warns when they made the run unlike the others.
//!
//! Why: plan section M-1 "dead hours": two runs of the same build differed
//! with nothing of ours changed; a clock held low (power or heat limits) or
//! another program busy on the processors would explain it, and no run said.
//!
//! Lane fx-report (2026-12-22): the clock is the measured one (`aux` 1: a
//! chain of adds timed on the processor). The first version's clock was the
//! system's reported state, which read the rated base clock every second on
//! a processor that picks its own speed ("3.20 GHz median (lowest 3.20, most
//! 3.20)"), so 'clock held low' could not fire; sessions of that version
//! (`aux` 0) are read without a clock. 'Held low' is judged against the best
//! clock seen in the session, not against a rated one. The other processes'
//! share includes the system's own work (interrupts, driver calls, the
//! desktop's composing), so its line is above a quiet run's level.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// `sys_load`'s `aux` with the measured clock.
pub const AUX_CLOCK_MEASURED: u16 = 1;
/// Other processes' (and the system's own work's) mean share, percent of
/// all processors, from which the run is said disturbed. 8%: about 2.5 of
/// 32 logical processors. A quiet run's level is the system's own work for
/// our presents and the desktop (a few percent at most); the one measured
/// run with much else going on (16 helper programs working) read 12.4%.
pub const OTHERS_WARN_PCT: f64 = 8.0;
/// A second with other processes over this share (percent) counts as busy.
pub const OTHERS_BUSY_PCT: f64 = 15.0;
/// Busy seconds from which the run is said disturbed: this many and this
/// share of the seconds sampled.
pub const OTHERS_BUSY_SECONDS: u64 = 5;
pub const OTHERS_BUSY_SHARE: f64 = 0.10;
/// A second's fast clock under this share of the session's best is low.
pub const CLOCK_WARN_SHARE: f64 = 0.85;
/// Low seconds from which the clock is said held low: this many and this
/// share of the seconds with a clock sample.
pub const CLOCK_LOW_SECONDS: u64 = 5;
pub const CLOCK_LOW_SHARE: f64 = 0.20;

/// The conditions over a run.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Conditions {
    /// Seconds sampled.
    pub seconds: u64,
    /// Seconds with a measured fast clock (0: none, or a session from
    /// before the measured clock).
    pub clock_seconds: u64,
    /// The fast processors' measured MHz (one processor a second, in turn):
    /// median and lowest over the seconds.
    pub pcore_mhz_median: u32,
    pub pcore_mhz_min: u32,
    /// The best fast sample of the session.
    pub pcore_best_mhz: u32,
    /// Seconds whose fast clock was under [`CLOCK_WARN_SHARE`] of the best.
    pub clock_low_seconds: u64,
    /// The slow processors' measured MHz, median (0: none sampled).
    pub ecore_mhz_median: u32,
    /// Other processes' and the system's own work's share of all processors
    /// (percent): mean, most.
    pub others_mean_pct: f64,
    pub others_max_pct: f64,
    /// Seconds with other processes over [`OTHERS_BUSY_PCT`].
    pub others_busy_seconds: u64,
    /// Our process's share (percent), mean.
    pub ours_mean_pct: f64,
}

fn median(mut v: Vec<u32>) -> u32 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[v.len() / 2]
}

impl Conditions {
    /// From the `sys_load` events (`None` without any).
    pub fn of<'a>(events: impl Iterator<Item = &'a EventRec>) -> Option<Conditions> {
        let (mut pc, mut ec, mut others, mut ours) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut best = 0u32;
        for e in events.filter(|e| e.kind == EventKind::SysLoad as u16) {
            // (Sessions of the first version: no clock to read.)
            if e.aux & AUX_CLOCK_MEASURED != 0 {
                let [p, b] = unpack_u32x2(e.p[0]).map(|x| x as u32);
                let [_, s] = unpack_u32x2(e.p[1]).map(|x| x as u32);
                if p > 0 {
                    pc.push(p);
                }
                if s > 0 {
                    ec.push(s);
                }
                best = best.max(b).max(p);
            }
            let [o, u] = unpack_u32x2(e.p[2]).map(|x| x as u32);
            others.push(f64::from(o) / 10.0);
            ours.push(f64::from(u) / 10.0);
        }
        if others.is_empty() {
            return None;
        }
        let n = others.len() as f64;
        Some(Conditions {
            seconds: others.len() as u64,
            clock_seconds: pc.len() as u64,
            pcore_mhz_min: pc.iter().copied().min().unwrap_or(0),
            clock_low_seconds: pc.iter().filter(|&&p| f64::from(p) < CLOCK_WARN_SHARE * f64::from(best)).count() as u64,
            pcore_mhz_median: median(pc),
            pcore_best_mhz: best,
            ecore_mhz_median: median(ec),
            others_mean_pct: others.iter().sum::<f64>() / n,
            others_max_pct: others.iter().copied().fold(0.0, f64::max),
            others_busy_seconds: others.iter().filter(|&&o| o > OTHERS_BUSY_PCT).count() as u64,
            ours_mean_pct: ours.iter().sum::<f64>() / n,
        })
    }

    /// The fast cores' clock held low: [`CLOCK_LOW_SECONDS`] seconds or more,
    /// and [`CLOCK_LOW_SHARE`] of the sampled ones or more, under
    /// [`CLOCK_WARN_SHARE`] of the best clock seen in the session.
    pub fn clock_low(&self) -> bool {
        self.clock_low_seconds >= CLOCK_LOW_SECONDS && self.clock_low_seconds as f64 >= CLOCK_LOW_SHARE * self.clock_seconds as f64
    }

    /// Other processes busy enough to change the run.
    pub fn others_busy(&self) -> bool {
        self.others_mean_pct >= OTHERS_WARN_PCT
            || (self.others_busy_seconds >= OTHERS_BUSY_SECONDS && self.others_busy_seconds as f64 >= OTHERS_BUSY_SHARE * self.seconds as f64)
    }

    /// One line: `fast cores 5.52 GHz median, measured (lowest 4.31, best
    /// 5.71, 12 of 118 s under 85% of the best) · slow cores 4.30 GHz · other
    /// processes and system work 3.1% of all processors on average (most
    /// 12.0%, 4 s over 15%) · ours 38.0% · 120 s sampled`.
    pub fn text(&self) -> String {
        let ghz = |m: u32| f64::from(m) / 1000.0;
        let mut s = if self.clock_seconds == 0 {
            "fast cores' clock not measured".to_string()
        } else {
            format!(
                "fast cores {:.2} GHz median, measured (lowest {:.2}, best {:.2}, {} of {} s under {:.0}% of the best)",
                ghz(self.pcore_mhz_median),
                ghz(self.pcore_mhz_min),
                ghz(self.pcore_best_mhz),
                self.clock_low_seconds,
                self.clock_seconds,
                CLOCK_WARN_SHARE * 100.0
            )
        };
        if self.ecore_mhz_median > 0 {
            s.push_str(&format!(" · slow cores {:.2} GHz", ghz(self.ecore_mhz_median)));
        }
        s.push_str(&format!(
            " · other processes and system work {:.1}% of all processors on average (most {:.1}%, {} s over {OTHERS_BUSY_PCT:.0}%) · ours {:.1}% · {} s sampled",
            self.others_mean_pct, self.others_max_pct, self.others_busy_seconds, self.ours_mean_pct, self.seconds
        ));
        s
    }
}

/// One verdict on the conditions: a warning when the fast cores' clock was
/// held low or other processes were busy, Info otherwise.
pub fn sys_conditions(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::SysLoad).collect();
    let Some(c) = Conditions::of(events.iter().copied()) else {
        return Vec::new();
    };
    let (clock, others) = (c.clock_low(), c.others_busy());
    let severity = if clock || others { Severity::Warning } else { Severity::Info };
    let title = match (clock, others) {
        (true, true) => "the run's conditions: the fast cores' clock held low and other processes busy",
        (true, false) => "the run's conditions: the fast cores' clock held low",
        (false, true) => "the run's conditions: other processes busy on the processors",
        _ if c.clock_seconds == 0 => "the run's conditions: the processors left to us (the clock was not measured)",
        _ => "the run's conditions: the clock near its best all run, the processors left to us",
    };
    let mut v = Verdict::new(severity, title.to_string());
    v.what = c.text();
    v.cause = if clock || others {
        "outside the engine: power or heat limits, or another program's work; compare runs only with like conditions".into()
    } else {
        String::new()
    };
    v.confidence = 0.8;
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    if others {
        v.next.push(
            "close other programs (browsers, launchers, updaters, captures, helper programs at work) and run again; the share \
             includes the system's own work (interrupts, driver calls, the desktop's composing), a few percent of it in a quiet run"
                .into(),
        );
    }
    if clock {
        v.next.push(
            "the power plan (High performance), the cooler, and the BIOS's power limits; the clock is one fast processor's a second, \
             measured (a core just woken can read low for one sample, which is why seconds are counted)"
                .into(),
        );
    }
    if c.clock_seconds == 0 {
        v.missing.push("the fast cores' measured clock (a session from before it, or no sample: the processors were never free for the sampler)".into());
    }
    v.key = "measure:sys_conditions".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;

    /// A second: the fast clock sampled, the best so far, the slow clock,
    /// other processes' per mille.
    fn sec(n: u64, pmhz: u64, best: u64, others: u64) -> EventRec {
        EventRec {
            id: n,
            us: n * 1_000_000,
            frame: (n * 60) as u32,
            kind: EventKind::SysLoad as u16,
            aux: AUX_CLOCK_MEASURED,
            p: [pack_u32x2(pmhz, best), pack_u32x2(n % 16 + 1, if n % 4 == 3 { 4300 } else { 0 }), pack_u32x2(others, 380), pack_u32x2(450, 1000)],
            ..Default::default()
        }
    }

    fn run(e: &[EventRec]) -> Vec<Verdict> {
        sys_conditions(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn a_quiet_run_is_info_with_the_numbers() {
        // (5.5-5.7 GHz by the processor in turn; one second without a sample.)
        let e: Vec<EventRec> = (1..=60).map(|n| sec(n, if n == 7 { 0 } else { 5500 + n % 3 * 100 }, 5700, 20)).collect();
        let v = run(&e);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].what.starts_with("fast cores 5.60 GHz median, measured (lowest 5.50, best 5.70, 0 of 59 s under 85% of the best) · slow cores 4.30 GHz"),
            "{}",
            v[0].what
        );
        assert!(
            v[0].what.contains("other processes and system work 2.0% of all processors on average (most 2.0%, 0 s over 15%) · ours 38.0% · 60 s sampled"),
            "{}",
            v[0].what
        );
        assert!(run(&[]).is_empty());
    }

    #[test]
    fn a_clock_held_low_is_judged_against_the_session_s_best() {
        // The first 40 s at 5.6, then held at 4.3 (heat): 20 of 60 s low.
        let e: Vec<EventRec> = (1..=60).map(|n| sec(n, if n <= 40 { 5600 } else { 4300 }, 5600, 20)).collect();
        let v = run(&e);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.ends_with("the fast cores' clock held low"), "{}", v[0].title);
        assert!(v[0].what.contains("lowest 4.30, best 5.60, 20 of 60 s under 85% of the best"), "{}", v[0].what);
        // A few low samples (cores just woken) do not warn.
        let e: Vec<EventRec> = (1..=60).map(|n| sec(n, if n % 20 == 0 { 3900 } else { 5600 }, 5600, 20)).collect();
        assert_eq!(run(&e)[0].severity, Severity::Info);
        // The best may be from before the span seen (the online window).
        let e: Vec<EventRec> = (1..=30).map(|n| sec(n, 4300, 5600, 20)).collect();
        assert!(run(&e)[0].title.contains("clock held low"));
        // All run at one clock, whatever it is: nothing to say against.
        let e: Vec<EventRec> = (1..=30).map(|n| sec(n, 4300, 4300, 20)).collect();
        assert_eq!(run(&e)[0].severity, Severity::Info);
    }

    #[test]
    fn busy_others_warn_above_the_system_s_own_work() {
        // 4% (a quiet run with the system's own work): nothing; the old line was 5%.
        let e: Vec<EventRec> = (1..=60).map(|n| sec(n, 5600, 5600, 40)).collect();
        assert_eq!(run(&e)[0].severity, Severity::Info);
        // 12.4% on average (the run with 16 helper programs at work).
        let e: Vec<EventRec> = (1..=60).map(|n| sec(n, 5600, 5600, 124)).collect();
        let v = run(&e);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("other processes busy"), "{}", v[0].title);
        assert!(v[0].next[0].contains("system's own work"), "{}", v[0].next[0]);
        // Bursts: 10 of 60 s over 15% with a mean under the line.
        let e: Vec<EventRec> = (1..=60).map(|n| sec(n, 5600, 5600, if n % 6 == 0 { 250 } else { 20 })).collect();
        let v = run(&e);
        assert!(v[0].title.contains("other processes busy") && v[0].what.contains("10 s over 15%"), "{} {}", v[0].title, v[0].what);
        // Three such seconds in a minute: not a disturbed run.
        let e: Vec<EventRec> = (1..=60).map(|n| sec(n, 5600, 5600, if n % 20 == 0 { 250 } else { 20 })).collect();
        assert_eq!(run(&e)[0].severity, Severity::Info);
    }

    #[test]
    fn the_first_version_s_clock_is_not_read() {
        // (aux 0: current 3200, most 3200, limit 3200, slow 3200.)
        let e: Vec<EventRec> = (1..=60)
            .map(|n| EventRec { aux: 0, p: [pack_u32x2(3200, 3200), pack_u32x2(3200, 3200), pack_u32x2(20, 380), pack_u32x2(400, 1000)], ..sec(n, 0, 0, 0) })
            .collect();
        let v = run(&e);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.starts_with("fast cores' clock not measured · other processes"), "{}", v[0].what);
        assert!(v[0].title.contains("the clock was not measured") && v[0].missing.len() == 1);
    }
}
