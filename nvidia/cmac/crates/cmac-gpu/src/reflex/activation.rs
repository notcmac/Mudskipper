//! `CMAC_REFLEX_PAIRED_MARKS` (on unless `0`): no marker reaches the driver after Reflex was
//! turned off, none of a frame from before it was turned on again, and no end of a part whose
//! start the driver did not see.
//!
//! After vodka (skuza-oss/vodka), v0.9.0 (e71f45a), commit b9378de (`crates/larp-gpu/src/
//! reflex.rs` `Frames`, itself adapted from recompdev/tequila v0.3.0, 49973e7, GPL-3.0), with
//! its cases as tests. GPL-3.0-or-later. 2026-12-22. That off is off through Streamline too
//! (`give`) was here before.
//!
//! Why: a frame's six markers come from three threads. One of them overtaken by an off and an
//! on marked an end the driver had no start of, or carried a number of the earlier time into
//! the new one; and a present with no submission of its own ended one that never began.
//! Here against vodka: vodka moved the frame's whole way from tick to present under one lock.
//! CMAC's way is shared with other work (`super::Submitting`), and its numbers come from one
//! counter that only rises, so the number itself says which time a frame is of: [`admit`]
//! stands in front of every marker and asks for a number given since Reflex went on.

use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use super::Kind;

fn setting(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim(), "0" | "off"))
}

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = setting(std::env::var("CMAC_REFLEX_PAIRED_MARKS").ok().as_deref());
        if !on {
            tracing::info!("Reflex: a frame's markers are not held to pairs (CMAC_REFLEX_PAIRED_MARKS=0)");
        }
        on
    })
}

/// The time since Reflex last went on or off: whether it is on, the last frame number given
/// before, and the frame whose simulation, submission and present the driver was last told
/// the start of (0: none, or its end was told too).
#[derive(Default)]
pub(super) struct Pairs {
    active: bool,
    since: u64,
    open: [u64; 3],
}

impl Pairs {
    /// The driver took the mode as `active`, `last` being the last number given. Whether that
    /// is a change: then nothing on its way is of the new time.
    pub(super) fn change(&mut self, active: bool, last: u64) -> bool {
        let changed = self.active != active;
        if changed {
            *self = Pairs { active, since: last, open: [0; 3] };
        }
        changed
    }

    /// Whether the driver is told `kind` of `frame`.
    fn admits(&mut self, frame: u64, kind: Kind) -> bool {
        if !self.active || frame <= self.since {
            return false;
        }
        let (part, start) = match kind {
            Kind::SimulationStart => (0, true),
            Kind::SimulationEnd => (0, false),
            Kind::SubmitStart => (1, true),
            Kind::SubmitEnd => (1, false),
            Kind::PresentStart => (2, true),
            Kind::PresentEnd => (2, false),
        };
        if start {
            self.open[part] = frame;
            return true;
        }
        if self.open[part] != frame {
            return false;
        }
        self.open[part] = 0;
        true
    }
}

static PAIRS: Mutex<Pairs> = Mutex::new(Pairs { active: false, since: 0, open: [0; 3] });

/// Held while the driver is given a mode, so that no marker goes between the call and what is
/// kept of it (`super::give`). `None` with the switch off.
pub(super) fn changing() -> Option<MutexGuard<'static, Pairs>> {
    on().then(|| PAIRS.lock().unwrap_or_else(PoisonError::into_inner))
}

/// To be held while the driver is told `kind` of `frame`; `None`: it is not told.
pub(super) fn admit(frame: u64, kind: Kind) -> Option<Option<MutexGuard<'static, Pairs>>> {
    match changing() {
        None => Some(None),
        Some(mut pairs) => pairs.admits(frame, kind).then_some(Some(pairs)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Kind; 6] = [
        Kind::SimulationStart,
        Kind::SimulationEnd,
        Kind::SubmitStart,
        Kind::SubmitEnd,
        Kind::PresentStart,
        Kind::PresentEnd,
    ];

    #[test]
    fn on_unless_turned_off() {
        assert!(setting(None) && setting(Some("1")));
        assert!(!setting(Some(" 0 ")) && !setting(Some("off")));
    }

    #[test]
    fn frames_without_a_change_are_marked_from_tick_to_present() {
        let mut p = Pairs::default();
        assert!(!p.admits(1, Kind::SimulationStart), "off from the start: nothing");
        assert!(p.change(true, 0));
        for frame in 1..4 {
            for kind in ALL {
                assert!(p.admits(frame, kind));
            }
        }
        assert!(!p.change(true, 3), "boost for on is no change");
        // The second tick runs while the first frame is submitted.
        for (frame, kind) in [(4, Kind::SimulationStart), (4, Kind::SimulationEnd), (5, Kind::SimulationStart), (4, Kind::SubmitStart)] {
            assert!(p.admits(frame, kind));
        }
        for (frame, kind) in [(5, Kind::SimulationEnd), (4, Kind::SubmitEnd), (4, Kind::PresentStart), (4, Kind::PresentEnd)] {
            assert!(p.admits(frame, kind));
        }
    }

    // vodka v0.9.0 `a_tick_or_a_submission_across_off_and_on_marks_no_end` and its neighbours.
    #[test]
    fn a_frame_across_off_and_on_marks_nothing_more() {
        for begun in 0..ALL.len() {
            let mut p = Pairs::default();
            p.change(true, 0);
            for kind in &ALL[..begun] {
                assert!(p.admits(1, *kind));
            }
            p.change(false, 1);
            for kind in ALL {
                assert!(!p.admits(1, kind) && !p.admits(2, kind), "off: nothing");
            }
            p.change(true, 2);
            for kind in &ALL[begun..] {
                assert!(!p.admits(1, *kind) && !p.admits(2, *kind), "a number of before");
            }
            for kind in ALL {
                assert!(p.admits(3, kind));
            }
        }
    }

    #[test]
    fn an_end_without_its_start_is_not_told_and_no_end_twice() {
        let mut p = Pairs::default();
        p.change(true, 0);
        // A present with no submission of its own marks its present only.
        assert!(!p.admits(1, Kind::SubmitEnd));
        assert!(p.admits(1, Kind::PresentStart) && p.admits(1, Kind::PresentEnd));
        assert!(!p.admits(1, Kind::PresentEnd));
    }
}
