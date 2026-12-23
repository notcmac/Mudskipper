//! Opt-in F1 performance alerts, 2026-12-18. Thresholds adapted from
//! vodka v0.7.7 (6a4f304, GPL-3.0-or-later), overlay/advisor.rs.
//! CMAC already measures title FPS and GPU load. Sample at its cadence and
//! paint only on a change, independently of the player's F3 and F5 panels.

use super::{Band, Panel, Place, Row, Span, Tone};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

const OFF: u8 = 0;
const AUTO: u8 = 1;
const ALWAYS: u8 = 2;
static MODE: AtomicU8 = AtomicU8::new(OFF);
static MONITOR: Mutex<Option<Monitor>> = Mutex::new(None);

/// Publish mode changes at once, including removing the old banner on reset.
pub fn set(value: Option<f64>) {
    let mode = match value {
        Some(1.0) => AUTO,
        Some(2.0) => ALWAYS,
        _ => OFF,
    };
    if MODE.load(Ordering::Acquire) == mode {
        return;
    }
    let mut state = MONITOR.lock().unwrap_or_else(|e| e.into_inner());
    MODE.store(mode, Ordering::Release);
    if state.take().is_some_and(|s| s.shown.is_some()) {
        super::take_away(Place::Alert);
    }
}

/// A line for the player at the alerts' place (the F1 menu's word on its keys, once the game
/// runs; 2026-12-22), or away with it. An alert goes before it. Whether the line is shown now.
pub fn hint(text: Option<&str>) -> bool {
    let state = MONITOR.lock().unwrap_or_else(|e| e.into_inner());
    if state.as_ref().is_some_and(|s| s.shown.is_some()) {
        return false;
    }
    match text {
        Some(text) => {
            let spans = vec![Span { column: 0, text: text.to_owned(), tone: Tone::Heading }];
            super::put(Place::Alert, Panel { columns: 36, rows: vec![Row { band: Band::Plain, spans }] }.fit(36));
        }
        None => super::take_away(Place::Alert),
    }
    text.is_some()
}

/// Whether the game's own picture is in sight without the start's progress over it.
pub fn start_is_over() -> bool {
    !crate::pipeline::startup_active() && !super::SLOTS[Place::Top as usize].shown.load(Ordering::Acquire)
}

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
    video: Option<[u64; 4]>,
    pressure: u32,
    commit_left: Option<u64>,
    compiling: u64,
}

impl Sample {
    fn cause(&self) -> Cause {
        let impaired = self.fps < self.cap.map_or(45.0, |cap| cap * 0.90);
        let [budget, used, shared_budget, shared] = self.video.unwrap_or_default();
        let near = if self.pressure > 0 { 0.95 } else { 0.98 };
        let full = budget > 0 && (used > budget || (impaired && used as f64 >= budget as f64 * near));
        if self.pressure >= 2 || full {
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
            // GPU idle time alone is insufficient to identify a CPU limit.
            Cause::Unknown
        }
    }
}

#[derive(Default)]
struct Monitor {
    candidate: Option<(Cause, Instant)>,
    shown: Option<&'static str>,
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

pub(crate) fn second(fps: f64, busy: Option<f64>) {
    let mode = MODE.load(Ordering::Acquire);
    if mode == OFF {
        return;
    }
    let sample = Sample {
        fps,
        busy,
        cap: crate::frame::target().filter(|d| !d.is_zero()).map(|d| 1.0 / d.as_secs_f64()),
        video: crate::host::host_if_initialized().and_then(|host| host.video_memory()),
        pressure: crate::cardmem::pressure_level(),
        commit_left: crate::host::system_commit().map(|(used, limit)| limit.saturating_sub(used)),
        compiling: crate::pipeline::host_counts()[3],
    };
    let mut guard = MONITOR.lock().unwrap_or_else(|e| e.into_inner());
    if mode != MODE.load(Ordering::Acquire) {
        return;
    }
    let state = guard.get_or_insert_with(Monitor::default);
    let cause = if crate::pipeline::startup_active() || !fps.is_finite() || fps <= 0.0 {
        state.candidate = None;
        None
    } else {
        state.next(Instant::now(), sample.cause(), mode)
    };
    let next = cause.map(|c| cmac_core::i18n::text(c.message()));
    if state.shown == next {
        return;
    }
    state.shown = next;
    if let Some(message) = next {
        let tone = if mode == AUTO { Tone::Fixed } else { Tone::Heading };
        let spans = vec![Span { column: 0, text: message.to_owned(), tone }];
        let rows = vec![Row { band: Band::Plain, spans }];
        super::put(Place::Alert, Panel { columns: 36, rows }.fit(36));
    } else {
        super::take_away(Place::Alert);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn honours_cap_before_attributing_gpu_or_short_shader_queue() {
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
    fn identifies_pressure_without_treating_unknown_budgets_as_full() {
        let mut s = Sample { fps: 30.0, video: Some([0; 4]), ..Default::default() };
        assert_eq!(s.cause(), Cause::Unknown);
        s.video = Some([100, 98, 100, 50]);
        assert_eq!(s.cause(), Cause::Vram);
        s.video = Some([100, 50, 100, 91]);
        assert_eq!(s.cause(), Cause::Shared);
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
        assert_eq!(m.next(at(12), Cause::Shaders, AUTO), None);
        assert_eq!(m.next(at(15), Cause::Shaders, AUTO), Some(Cause::Shaders));
        assert_eq!(m.next(at(16), Cause::Cap, ALWAYS), Some(Cause::Cap));
    }
}
