//! Lane rw-winref (2026-12-21): the windows outside buffers that the CPU
//! writes through the bus, early and late in a drive.
//!
//! In drives 12-17 of 2026-12-21 the game streamed twice as much from about
//! minute 3, and the windows' refreshes went from 113 a frame at 25 µs and
//! 75 KB each to 155-160 at 45-60 µs and 125-150 KB: taking the stale pages
//! cost 0.49 µs a KB, the bus shared by the refreshes' threads.
//!
//! - `window_refresh` (350): from event `window_refresh` (460), the first
//!   180 s against what came after 240 s: windows a frame, bytes and µs a
//!   window, ms a frame (threads' sum). A Warning when the windows' ms a
//!   frame grew by 1 ms or more; else Info. (Event `window_mirror`, 461,
//!   is retired with its switch: not read.)

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// The early part ends here, the late begins here (µs since the start).
pub const EARLY_END_US: u64 = 180_000_000;
pub const LATE_FROM_US: u64 = 240_000_000;

/// Growth of the windows' taking a frame that warns (µs, threads' sum).
pub const GROW_WARN_US: f64 = 1_000.0;

/// Sums over a part of the drive.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub windows: u64,
    pub bytes: u64,
    pub taking_us: u64,
    pub frames: u64,
}

impl Part {
    fn add(&mut self, e: &EventRec) {
        self.windows += e.p[0];
        self.bytes += e.p[1];
        self.taking_us += e.p[2];
        self.frames += e.p[3];
    }
    fn per_frame(&self, v: u64) -> f64 {
        v as f64 / self.frames.max(1) as f64
    }
    fn per_window(&self, v: u64) -> f64 {
        v as f64 / self.windows.max(1) as f64
    }
}

/// One verdict when the drive has the events on both sides.
pub fn window_refresh(view: &View<'_>) -> Vec<Verdict> {
    let (mut early, mut late) = (Part::default(), Part::default());
    for e in view.events_of(EventKind::WindowRefresh) {
        if e.us < EARLY_END_US {
            early.add(e);
        } else if e.us >= LATE_FROM_US {
            late.add(e);
        }
    }
    if early.frames == 0 || late.frames == 0 {
        return Vec::new();
    }
    let grew = late.per_frame(late.taking_us) - early.per_frame(early.taking_us);
    let severity = if grew >= GROW_WARN_US { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "windows through the bus: {:.0} → {:.0} a frame, {:.0} → {:.0} µs and {:.0} → {:.0} KB a window, {:.1} → {:.1} ms a frame \
             (threads' sum), early against late",
            early.per_frame(early.windows),
            late.per_frame(late.windows),
            early.per_window(early.taking_us),
            late.per_window(late.taking_us),
            early.per_window(early.bytes) / 1024.0,
            late.per_window(late.bytes) / 1024.0,
            early.per_frame(early.taking_us) / 1e3,
            late.per_frame(late.taking_us) / 1e3,
        ),
    );
    v.what = format!(
        "Event 460 over the first {} s ({} frames) and after {} s ({} frames): every part the write watch names goes across \
         the bus whole.",
        EARLY_END_US / 1_000_000,
        early.frames,
        LATE_FROM_US / 1_000_000,
        late.frames,
    );
    v.cause = if grew >= GROW_WARN_US {
        "the game streams more late in the drive: more windows written, more bytes of each across the bus, which the refreshes' \
         threads share"
            .into()
    } else {
        "the windows' refreshes held".into()
    };
    v.confidence = 0.6;
    v.key = "speed:window_refresh".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::FrameRec;

    fn ev(kind: EventKind, us: u64, p: [u64; 4]) -> EventRec {
        EventRec { us, kind: kind as u16, p, ..Default::default() }
    }

    fn run(events: &[EventRec]) -> Vec<Verdict> {
        let frames: [FrameRec; 0] = [];
        window_refresh(&View { frames: &frames, events, history: &[], source: Source::None, online: false })
    }

    /// Drive 12's shape: 113 windows a frame at 27 µs early, 158 at 59
    /// late.
    #[test]
    fn windows_early_and_late_are_put_side_by_side() {
        let w = |us: u64, windows: u64, taking: u64| {
            ev(EventKind::WindowRefresh, us, [windows * 400, windows * 400 * 75_000 / 113, taking * 400, 400])
        };
        let plain = [w(60_000_000, 113, 113 * 27), w(300_000_000, 158, 158 * 59)];
        let v = run(&plain);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].title.starts_with("windows through the bus: 113 → 158 a frame, 27 → 59 µs"), "{}", v[0].title);
        // One side only: nothing.
        assert!(run(&plain[..1]).is_empty());
    }
}
