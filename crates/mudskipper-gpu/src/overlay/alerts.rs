//! F1's performance alerts (`perf_alerts`: off, auto, always;
//! `crate::title_options`), ported 2026-12-18 from the NVIDIA engine's
//! `cmac-gpu` `overlay/alerts.rs` (the owner: the same F1 menu on both
//! engines), whose thresholds are adapted from vodka v0.7.7 (6a4f304,
//! GPL-3.0-or-later), `overlay/advisor.rs`.
//!
//! Sampled once a second from the overlay's own figures (`super::ui::Stats`)
//! and shown as one line at the top of the picture (`super::look`). Figures
//! this engine does not have (a shared memory budget, the card's pressure
//! level) are left out, never guessed: those causes stay quiet here.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::ui::Stats;

const OFF: u8 = 0;
#[cfg(test)]
const AUTO: u8 = 1;
const ALWAYS: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cause {
    Vram,
    Memory,
    Shared,
    Shaders,
    Cap,
    Gpu,
    Unknown,
}

impl Cause {
    fn message(self) -> &'static str {
        match self {
            Self::Vram => "perf.alert.vram",
            Self::Memory => "perf.alert.memory",
            Self::Shared => "perf.alert.shared",
            Self::Shaders => "perf.alert.shaders",
            Self::Cap => "perf.alert.cap",
            Self::Gpu => "perf.alert.gpu",
            Self::Unknown => "perf.alert.unknown",
        }
    }
}

#[derive(Default)]
struct Sample {
    fps: f64,
    busy: Option<f64>,
    cap: Option<f64>,
    /// Budget, used, shared budget, shared (bytes; 0 unknown).
    video: Option<[u64; 4]>,
    commit_left: Option<u64>,
    compiling: u64,
}

impl Sample {
    fn of(s: &Stats) -> Self {
        let cap = crate::live::FRAME_INTERVAL_SET.get().then(|| crate::live::FRAME_INTERVAL_MS.get()).filter(|&ms| ms > 0.0).map(|ms| 1000.0 / f64::from(ms));
        Sample {
            fps: s.fps,
            busy: (s.card_busy > 0.0).then_some(s.card_busy),
            cap,
            video: s.vram_local.map(|(used, budget)| [budget, used, 0, s.vram_shared.unwrap_or(0)]),
            commit_left: (s.commit_total > 0).then(|| s.commit_total.saturating_sub(s.commit_used)),
            compiling: s.pipelines_making,
        }
    }

    fn cause(&self) -> Cause {
        let impaired = self.fps < self.cap.map_or(45.0, |cap| cap * 0.90);
        let [budget, used, shared_budget, shared] = self.video.unwrap_or_default();
        let full = budget > 0 && (used > budget || (impaired && used as f64 >= budget as f64 * 0.98));
        if full {
            Cause::Vram
        } else if self.commit_left.is_some_and(|left| left < 2 << 30) {
            Cause::Memory
        } else if shared_budget > 0 && shared as f64 >= shared_budget as f64 * 0.90 {
            Cause::Shared
        } else if self.compiling >= 20 || (impaired && self.compiling >= 10) {
            Cause::Shaders
        } else if self.cap.is_some_and(|cap| self.fps >= cap * 0.95) {
            Cause::Cap
        } else if self.busy.is_some_and(|busy| busy >= 85.0) {
            Cause::Gpu
        } else {
            // The card's idle time alone does not say the processor limits.
            Cause::Unknown
        }
    }
}

#[derive(Default)]
struct Monitor {
    candidate: Option<(Cause, Instant)>,
    mode: u8,
    at: Option<Instant>,
    shown: Option<(&'static str, bool)>,
}

impl Monitor {
    fn next(&mut self, now: Instant, cause: Cause, mode: u8) -> Option<Cause> {
        if mode == ALWAYS {
            return Some(cause);
        }
        let seconds = match cause {
            Cause::Shaders => 3,
            Cause::Memory | Cause::Vram | Cause::Shared => 5,
            _ => {
                self.candidate = None;
                return None;
            }
        };
        if self.candidate.is_none_or(|(last, _)| last != cause) {
            self.candidate = Some((cause, now));
        }
        self.candidate.filter(|(_, since)| now.duration_since(*since) >= Duration::from_secs(seconds)).map(|(c, _)| c)
    }
}

static MONITOR: Mutex<Option<Monitor>> = Mutex::new(None);

/// The alert's catalog key to show now, and whether it is the `always`
/// mode's (else a warning); sampled anew once a second.
pub(crate) fn current(s: &Stats) -> Option<(&'static str, bool)> {
    let mode = crate::title_options::perf_alerts();
    let mut guard = MONITOR.lock().unwrap_or_else(|e| e.into_inner());
    if mode == OFF {
        *guard = None;
        return None;
    }
    let m = guard.get_or_insert_with(Monitor::default);
    if m.mode != mode {
        *m = Monitor { mode, ..Monitor::default() };
    }
    let now = Instant::now();
    if m.at.is_some_and(|at| now.duration_since(at) < Duration::from_secs(1)) {
        return m.shown;
    }
    m.at = Some(now);
    let cause = if crate::pipeline::holding_input() || !s.fps.is_finite() || s.fps <= 0.0 {
        m.candidate = None;
        None
    } else {
        m.next(now, Sample::of(s).cause(), mode)
    };
    m.shown = cause.map(|c| (c.message(), mode == ALWAYS));
    m.shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cap_comes_before_the_card_or_a_short_shader_queue() {
        let mut s = Sample { fps: 30.0, cap: Some(30.0), busy: Some(97.0), compiling: 11, ..Default::default() };
        assert_eq!(s.cause(), Cause::Cap);
        s.cap = None;
        assert_eq!(s.cause(), Cause::Shaders);
        s.compiling = 0;
        assert_eq!(s.cause(), Cause::Gpu);
        s.busy = None;
        assert_eq!(s.cause(), Cause::Unknown);
    }

    #[test]
    fn unknown_budgets_are_not_full() {
        let mut s = Sample { fps: 30.0, video: Some([0; 4]), ..Default::default() };
        assert_eq!(s.cause(), Cause::Unknown);
        s.video = Some([100, 99, 0, 50]);
        assert_eq!(s.cause(), Cause::Vram);
        s.video = Some([100, 50, 0, 91]);
        assert_eq!(s.cause(), Cause::Unknown);
        s.commit_left = Some(1 << 30);
        assert_eq!(s.cause(), Cause::Memory);
    }

    #[test]
    fn automatic_warnings_wait_for_a_sustained_cause() {
        let mut m = Monitor::default();
        let start = Instant::now();
        let at = |n| start + Duration::from_secs(n);
        assert_eq!(m.next(start, Cause::Vram, AUTO), None);
        assert_eq!(m.next(at(4), Cause::Vram, AUTO), None);
        assert_eq!(m.next(at(5), Cause::Memory, AUTO), None);
        assert_eq!(m.next(at(10), Cause::Memory, AUTO), Some(Cause::Memory));
        assert_eq!(m.next(at(11), Cause::Unknown, AUTO), None);
        assert_eq!(m.next(at(16), Cause::Cap, ALWAYS), Some(Cause::Cap));
    }

    #[test]
    fn off_by_default_shows_nothing() {
        assert_eq!(current(&Stats::default()), None);
    }
}
