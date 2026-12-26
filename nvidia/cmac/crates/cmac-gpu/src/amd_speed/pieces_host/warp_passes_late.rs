//! sc-diagnostics-07 (PLAN.md F0035): the six native camera-warp passes (`framewarp::native`,
//! `prepare_before_world`) made on a thread of their own after the world shows, not on the title's
//! hold thread (`CMAC_AMD_WARP_PASSES_LATE`, AMD cards only, off by default).
//!
//! Today [read in code] `pipeline::make::wait_until_all_made` calls
//! `framewarp::native::prepare_before_world` on the title's thread while it holds the title before
//! the world, also with Frame Warp off, so turning the warp on in play makes no pipeline. That build
//! took 124-142 ms [measured, PLAN.md F0035] of the hold. With the switch on, and only while Frame
//! Warp's mode is Off at that moment, the hold skips it: a thread (`cmac-warp-passes`) waits until the
//! world shows (`pipeline::before_world` false) or the warp is turned on, whichever is first, and then
//! makes the same passes by the same call. Until they are made the warp acts as it does when they
//! could not be made (`MADE` None: `native::ready` says no, `native::stands_in` is false), so turning
//! it on in that gap warps as before (NVIDIA's warp, or none), and the passes take over once made.
//! The passes are never dispatched while the warp is Off, so with it off the picture is the same.
//! With the warp on at the hold the passes are made there, as today.
//!
//! The black box: code 769 `warp_passes_late`. aux = what happened ([`KEPT_OFF_THE_HOLD`],
//! [`BUILT_AFTER_WORLD`], [`ON_THE_HOLD_WARP_ON`]); p0 = pack_u32x2(build ms, ms from the hold to the
//! build's start), p1 = pack_u32x2(made 0/1, started by: 0 the world shows, 1 the warp turned on),
//! p2-p3 = 0. The log line: `frame warp: passes built after world, ms=N, made=true, ...`.
//!
//! Off (and on every other card, so NVIDIA keeps building at the hold): the hook is one atomic load
//! after the host is made ([`super::super::Switch::on`]), no thread, no line, no event.

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

/// This item's black-box code (the lane's 764-771): `warp_passes_late`.
pub const CODE: u16 = 769;

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_WARP_PASSES_LATE";

static LATE: super::super::Switch = super::super::Switch::new(SWITCH);

/// aux: the hold skipped the build (Frame Warp off), a thread makes it after the world shows.
pub const KEPT_OFF_THE_HOLD: u16 = 1;
/// aux: the thread made the passes.
pub const BUILT_AFTER_WORLD: u16 = 2;
/// aux: the switch is on but Frame Warp was on at the hold, so the passes are made there as before.
pub const ON_THE_HOLD_WARP_ON: u16 = 3;

const IDLE: u8 = 0;
const WAITING: u8 = 1;
const BUILDING: u8 = 2;
const DONE: u8 = 3;

static STATE: AtomicU8 = AtomicU8::new(IDLE);

/// How often the waiting thread looks at the world and the warp.
const LOOK: Duration = Duration::from_millis(50);

/// What the hold does (pure): skip the build only with the switch on (set and an AMD card) and
/// Frame Warp's mode Off.
pub const fn defer_for(on: bool, warp_on: bool) -> bool {
    on && !warp_on
}

/// Why the waiting thread starts the build now, if it does (pure): the world shows, or the warp was
/// turned on (then at once, so the passes take over as soon as they can).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    WorldShows = 0,
    WarpOn = 1,
}

pub const fn start_for(before_world: bool, warp_on: bool) -> Option<Start> {
    if warp_on {
        Some(Start::WarpOn)
    } else if !before_world {
        Some(Start::WorldShows)
    } else {
        None
    }
}

/// Hook (`framewarp::native::prepare_before_world`, after its first guard): whether the hold skips
/// the build. `make` makes the passes by the same function and says whether they were made; it is
/// called from the waiting thread, and then this says no, so the build goes on as before.
///
/// Off (and on every other card): false, one atomic load; nothing is started.
#[cfg_attr(not(test), allow(dead_code))] // until the registry applies the hook
pub fn defer(warp_on: bool, make: fn() -> bool) -> bool {
    // The waiting thread's own call back: build now.
    if STATE.load(Ordering::Acquire) == BUILDING {
        return false;
    }
    if !LATE.on() {
        return false;
    }
    if !defer_for(true, warp_on) {
        tracing::info!(
            "frame warp: the passes are made on the hold as before: Frame Warp is on ({SWITCH}; sc-diagnostics-07)"
        );
        record(ON_THE_HOLD_WARP_ON, [0; 4]);
        return false;
    }
    if STATE.compare_exchange(IDLE, WAITING, Ordering::AcqRel, Ordering::Acquire).is_err() {
        // Already waiting or made: the hold skips it again.
        return true;
    }
    let held = Instant::now();
    let spawned = std::thread::Builder::new()
        .name("cmac-warp-passes".into())
        .spawn(move || late(held, make));
    if let Err(error) = spawned {
        tracing::warn!(%error, "frame warp: no thread for the passes; made on the hold as before ({SWITCH}; sc-diagnostics-07)");
        STATE.store(IDLE, Ordering::Release);
        return false;
    }
    tracing::info!(
        "frame warp: the passes are kept off the hold (Frame Warp off); made on a thread after the world shows \
         ({SWITCH}; sc-diagnostics-07)"
    );
    record(KEPT_OFF_THE_HOLD, [0; 4]);
    true
}

/// The waiting thread: waits for the world or the warp, then makes the passes.
fn late(held: Instant, make: fn() -> bool) {
    let why = loop {
        if let Some(why) = start_for(crate::pipeline::before_world(), crate::framewarp::active()) {
            break why;
        }
        std::thread::sleep(LOOK);
    };
    let waited = held.elapsed();
    STATE.store(BUILDING, Ordering::Release);
    let began = Instant::now();
    let made = make();
    let ms = began.elapsed().as_millis() as u64;
    STATE.store(DONE, Ordering::Release);
    let waited_ms = waited.as_millis() as u64;
    tracing::info!(
        "frame warp: passes built after world, ms={ms}, made={made}, waited_ms={waited_ms}, started_by={} \
         ({SWITCH}; sc-diagnostics-07)",
        match why {
            Start::WorldShows => "the world",
            Start::WarpOn => "the warp turned on",
        }
    );
    record(BUILT_AFTER_WORLD, words(ms, waited_ms, made, why));
}

/// The black box's four words for a build after the world.
pub fn words(ms: u64, waited_ms: u64, made: bool, why: Start) -> [u64; 4] {
    let pack = mudskipper_blackbox::payload::pack_u32x2;
    let c = |v: u64| v.min(u64::from(u32::MAX));
    [pack(c(ms), c(waited_ms)), pack(u64::from(made), why as u64), 0, 0]
}

fn record(aux: u16, p: [u64; 4]) {
    if mudskipper_blackbox::running() {
        super::super::event(CODE, aux, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    static MADE_CALLED: AtomicBool = AtomicBool::new(false);

    fn make() -> bool {
        MADE_CALLED.store(true, Ordering::Relaxed);
        true
    }

    #[test]
    fn off_or_on_another_card_the_hold_makes_the_passes_as_before() {
        // Unset (the tests set no CMAC_AMD_*): never on, on any card, warp on or off.
        for amd in [false, true] {
            for warp_on in [false, true] {
                assert!(!crate::amd_speed::test_card(amd, || defer(warp_on, make)));
            }
        }
        assert!(!MADE_CALLED.load(Ordering::Relaxed), "off: no thread, nothing made late");
        assert_eq!(STATE.load(Ordering::Relaxed), IDLE);
        // Asked on another card: the vendor gate keeps the old path.
        assert!(!defer_for(crate::amd_speed::on_for(true, false), false));
        assert!(!defer_for(crate::amd_speed::on_for(false, true), false));
        // On AMD with Frame Warp on at the hold: made there, as before.
        assert!(!defer_for(crate::amd_speed::on_for(true, true), true));
        assert!(defer_for(crate::amd_speed::on_for(true, true), false));
    }

    #[test]
    fn the_thread_waits_for_the_world_or_the_warp() {
        assert_eq!(start_for(true, false), None);
        assert_eq!(start_for(false, false), Some(Start::WorldShows));
        // Turned on before the passes: they are made at once, and until then the warp falls back.
        assert_eq!(start_for(true, true), Some(Start::WarpOn));
        assert_eq!(start_for(false, true), Some(Start::WarpOn));
    }

    #[test]
    fn the_words() {
        let p = words(131, 4_200, true, Start::WorldShows);
        assert_eq!(mudskipper_blackbox::payload::unpack_u32x2(p[0]), [131, 4_200]);
        assert_eq!(mudskipper_blackbox::payload::unpack_u32x2(p[1]), [1, 0]);
        assert_eq!(&p[2..], &[0, 0]);
        let p = words(u64::MAX, 0, false, Start::WarpOn);
        assert_eq!(mudskipper_blackbox::payload::unpack_u32x2(p[0]), [u64::from(u32::MAX), 0]);
        assert_eq!(mudskipper_blackbox::payload::unpack_u32x2(p[1]), [0, 1]);
        assert!(crate::amd_speed::plan_code(CODE));
    }
}
