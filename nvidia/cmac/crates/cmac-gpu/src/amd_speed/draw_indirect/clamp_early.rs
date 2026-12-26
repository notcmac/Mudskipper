//! p16-s1 (2026-12-26): the argument clamp's pipeline made on a worker at the render phases' fence,
//! on an AMD card, behind `CMAC_AMD_CLAMP_EARLY` (off by default).
//!
//! Why [read in code + measured]: the clamp (`crate::indirect`'s `clamp`, a `OnceLock`) is HLSL
//! compiled with `D3DCompile` at run time, then its root signature and pipeline. On NVIDIA it is
//! made at the fence by the driver cache's probe thread (`crate::drivercache::warm_at_startup`),
//! which returns at once on any other card, so on AMD the clamp is made by the recording thread of
//! the first clamped indirect execution, inside the world-entry frame: 33-41 ms once a run in the
//! 12-26 flights [measured]. With the switch on, [`at_fence`] starts one short thread,
//! `cmac-clamp-early`, that makes it while the fence still waits for the kept-back pipelines.
//!
//! What it does not change: the same source (`hoist::clamp_source`, the same `CMAC_CLAMP_HOIST`
//! read), the same root signature and pipeline; only the thread and the time. The fence does not
//! wait for the worker: a recording thread that comes first waits on the same `OnceLock`, as long
//! as it would have made it itself (no worse than today). No make is begun once the world shows
//! (`crate::pipeline::before_world`, NVIDIA's rule). The driver cache's probe and trimmer are not
//! started (NVIDIA-tuned).
//!
//! Off (the default, and always on a card that is not AMD's): [`at_fence`] returns after one
//! switch read; no thread, no line, no event; the clamp is made at its first use as before.
//!
//! Black box: `amd.clamp_early` (814), once a run with the switch on; `aux` = [`Outcome`];
//! `p` = `[µs the worker waited for the clamp, made (1/0), 0, 0]`. Log line (tag `CLAMP_EARLY`):
//! `clamp pipeline made early (p16-s1, CMAC_AMD_CLAMP_EARLY): <ms> ms, on thread cmac-clamp-early,
//! ...`. The clamp's own line (`argument clamp: its pipeline made at its first use`) still says
//! which thread made it.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Instant;

use super::super::Switch;

/// The switch.
pub static SWITCH: Switch = Switch::new("CMAC_AMD_CLAMP_EARLY");

/// `amd.clamp_early`.
pub const CODE_CLAMP_EARLY: u16 = 814;

/// The worker's name (the clamp's own line shows it as `thread`).
pub const THREAD: &str = "cmac-clamp-early";

/// What came of the early make (the event's `aux`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Outcome {
    /// Made on the worker, at the fence.
    MadeHere = 0,
    /// Already made (or tried) when the worker came to it: a first use was earlier.
    FoundMade = 1,
    /// The world showed before the worker began: left to its first use.
    InPlay = 2,
    /// The worker made it but the make failed (the clamp's own warning says why).
    Failed = 3,
    /// The worker's thread could not be started.
    SpawnFailed = 4,
}

impl Outcome {
    pub const fn word(self) -> &'static str {
        match self {
            Outcome::MadeHere => "made at the fence",
            Outcome::FoundMade => "found made by its first use",
            Outcome::InPlay => "not begun, the world shows",
            Outcome::Failed => "make failed",
            Outcome::SpawnFailed => "thread not started",
        }
    }
}

/// Whether the fence starts the worker (pure): the switch on and its first call this run.
pub const fn starts(on: bool, begun_before: bool) -> bool {
    on && !begun_before
}

/// The worker's outcome (pure): `tried_before` = the clamp's make had ended when it began,
/// `before_world`, and `made` = what the clamp's `OnceLock` holds after (meaningless unless it ran).
pub const fn outcome(tried_before: bool, before_world: bool, made: bool) -> Outcome {
    if tried_before {
        Outcome::FoundMade
    } else if !before_world {
        Outcome::InPlay
    } else if made {
        Outcome::MadeHere
    } else {
        Outcome::Failed
    }
}

/// `crate::pipeline::make::wait_until_all_made`, at the first build's fence, beside
/// `crate::drivercache::warm_at_startup` (the hook, `exec/hooks/draw-indirect.md`): with the switch
/// on, starts the worker once a run and returns at once. Off: one switch read, nothing else.
pub fn at_fence() {
    static BEGUN: AtomicBool = AtomicBool::new(false);
    if !SWITCH.on() || !starts(true, BEGUN.swap(true, Relaxed)) {
        return;
    }
    let spawned = std::thread::Builder::new().name(THREAD.into()).spawn(|| {
        let began = Instant::now();
        let tried_before = crate::indirect::own_pipeline_tried();
        let before_world = crate::pipeline::before_world();
        let made = !tried_before && before_world && crate::indirect::own_pipeline().is_some();
        say(outcome(tried_before, before_world, made), began.elapsed().as_micros() as u64);
    });
    if spawned.is_err() {
        say(Outcome::SpawnFailed, 0);
    }
}

/// The line and the event.
fn say(outcome: Outcome, us: u64) {
    let made = matches!(outcome, Outcome::MadeHere);
    crate::overlay::record::logged(
        "CLAMP_EARLY",
        format!(
            "clamp pipeline made early (p16-s1, CMAC_AMD_CLAMP_EARLY): {:.1} ms, on thread {THREAD}, {}",
            us as f64 / 1000.0,
            outcome.word()
        ),
    );
    if mudskipper_blackbox::running() {
        super::super::event(CODE_CLAMP_EARLY, outcome as u16, [us, u64::from(made), 0, 0]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_another_card_the_fence_starts_nothing() {
        // The switch is never set in tests; on another card it is off whatever is set.
        super::super::super::test_card(false, || {
            assert!(!SWITCH.on());
            at_fence();
            // (Off: no thread, so the clamp is left to its first use; not asserted on the shared
            // `OnceLock`, which another test may fill.)
        });
        super::super::super::test_card(true, || {
            assert!(!SWITCH.on(), "unset: off on an AMD card too");
            at_fence();
        });
    }

    #[test]
    fn starts_once_and_only_on() {
        assert!(!starts(false, false));
        assert!(!starts(false, true));
        assert!(starts(true, false));
        assert!(!starts(true, true));
    }

    #[test]
    fn outcomes() {
        assert_eq!(outcome(true, true, true), Outcome::FoundMade);
        assert_eq!(outcome(true, false, false), Outcome::FoundMade);
        assert_eq!(outcome(false, false, false), Outcome::InPlay);
        assert_eq!(outcome(false, true, true), Outcome::MadeHere);
        assert_eq!(outcome(false, true, false), Outcome::Failed);
        assert_eq!(Outcome::SpawnFailed as u16, 4);
    }

    #[test]
    fn code_is_the_lanes() {
        assert!((809..817).contains(&CODE_CLAMP_EARLY));
        for other in [
            super::super::CODE_PER_DRAW,
            super::super::gathers::CODE_AREA_PHASES,
            super::super::gathers::CODE_GATHER_GROUPS,
            super::super::empty::CODE_EMPTY_INDIRECT,
            super::super::tune_pick::CODE_TUNE_PICK,
        ] {
            assert_ne!(other, CODE_CLAMP_EARLY);
        }
    }
}
