//! The AMD speed plan's `loader-title` lane (`research/speed-plan/exec/lanes.md` section 4, row 13):
//! its black-box codes 750-757 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! sc-everything-11 (`CMAC_AMD_AFTER_FROZEN`, AMD cards only, off by default): the loader's
//! `call_after` sites are frozen once the setup has made them, before title code runs, so each
//! call's enter and leave read them without the global lock. cmac-gpu does not depend on
//! cmac-loader, so the app's hook asks [`after_plan`], calls `cmac_loader::freeze_sites` and hands
//! the result and `cmac_loader::after_stats` to [`after_frozen`]. With `CMAC_AMD_W0_COUNTERS` the
//! calls and the lock waits are counted, recorded and logged each `CMAC_CARD_TIMES` window: the
//! plan parks the switch if no lock wait is seen.
//!
//! Black box: 750 `after_frozen` (p0 sites made, p1 sites frozen, p2 the mode asked for: bit 0
//! frozen, bit 1 counted; aux `AUX_SWITCH` when frozen), 751 `after_calls` (p0 calls, p1 lock waits,
//! p2 frozen reads, p3 the window's frames; aux the frames, capped). Meta `amd.after_frozen`.

use std::sync::OnceLock;

use mudskipper_blackbox as bb;

/// The plan row's switch.
pub const AFTER_FROZEN: &str = "CMAC_AMD_AFTER_FROZEN";
/// The sites frozen: when, how many and the mode.
pub const EV_AFTER_FROZEN: u16 = 750;
/// A window's calls, lock waits and frozen reads.
pub const EV_AFTER_CALLS: u16 = 751;

/// What `cmac_loader::after_stats` returns, as plain words: sites, frozen, calls, lock waits,
/// frozen reads.
pub type AfterCounts = [u64; 5];

/// `cmac_loader::after_stats(take)` as [`AfterCounts`], handed over by the app's hook.
static STATS: OnceLock<fn(bool) -> AfterCounts> = OnceLock::new();

/// What to ask the loader for, pure: (freeze, count). Both false off an AMD card.
pub const fn plan_for(asked: bool, count: bool, amd: bool) -> (bool, bool) {
    (super::on_for(asked, amd), count && amd)
}

/// (freeze, count) for `cmac_loader::freeze_sites`: `CMAC_AMD_AFTER_FROZEN` and
/// `CMAC_AMD_W0_COUNTERS`, each only on an AMD card. (false, false), the old way, unless set.
pub fn after_plan() -> (bool, bool) {
    let asked = super::switch(AFTER_FROZEN);
    let count = super::w0::on();
    if !asked && !count {
        return (false, false);
    }
    plan_for(asked, count, super::amd())
}

/// The log line the plan row names, at the freeze.
fn frozen_line(sites: u64, frozen: u64) -> String {
    format!("call_after: sites {frozen} frozen (of {sites} made)")
}

/// The log line the plan row names, each window.
fn calls_line(frozen: u64, calls: u64, waits: u64, frames: f64) -> String {
    let per = |n: u64| if frames > 0.0 { n as f64 / frames } else { 0.0 };
    format!(
        "call_after: sites {frozen} frozen, calls/frame {:.1}, lock waits {waits} ({:.3}/frame)",
        per(calls),
        per(waits)
    )
}

/// The app's hook, after `cmac_loader::freeze_sites(freeze, count)` (`frozen` its answer) and only
/// when [`after_plan`] asked for something: says so in the log and the black box and keeps `stats`
/// for the windows' counts.
pub fn after_frozen(plan: (bool, bool), frozen: usize, stats: fn(bool) -> AfterCounts) {
    if plan == (false, false) {
        return;
    }
    let _ = STATS.set(stats);
    let [sites, ..] = stats(false);
    let frozen = frozen as u64;
    let mode = u64::from(plan.0) | u64::from(plan.1) << 1;
    tracing::info!("{}", frozen_line(sites, frozen));
    bb::set_meta(
        "amd.after_frozen",
        &format!("{frozen} of {sites} sites, mode {mode}"),
    );
    let aux = if plan.0 { bb::AUX_SWITCH } else { 0 };
    super::event(EV_AFTER_FROZEN, aux, [sites, frozen, mode, 0]);
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none (the loader's
/// calls are processor time, not the card's). With the counters on, the window's calls and lock
/// waits are logged and recorded here, then counted again from 0.
pub fn card_rows(frames: f64, _rows: &mut Vec<super::CardRow>) {
    let Some(stats) = STATS.get() else { return };
    if !super::w0::on() {
        return;
    }
    let [_, frozen, calls, waits, frozen_reads] = stats(true);
    tracing::info!("{}", calls_line(frozen, calls, waits, frames));
    let frames_word = if frames > 0.0 { frames as u64 } else { 0 };
    let aux = frames_word.min(u64::from(bb::AUX_FRAMES)) as u16;
    super::event(
        EV_AFTER_CALLS,
        aux,
        [calls, waits, frozen_reads, frames_word],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_amd_or_unasked_the_loader_is_asked_for_nothing() {
        assert_eq!(plan_for(false, false, true), (false, false));
        assert_eq!(
            plan_for(true, true, false),
            (false, false),
            "never on another card"
        );
        assert_eq!(plan_for(true, false, true), (true, false));
        assert_eq!(plan_for(false, true, true), (false, true));
        // Unset in the test process: the old way on any card.
        crate::amd_speed::test_card(false, || assert_eq!(after_plan(), (false, false)));
        crate::amd_speed::test_card(true, || assert_eq!(after_plan(), (false, false)));
    }

    #[test]
    fn unasked_nothing_is_kept_or_recorded() {
        fn never(_: bool) -> AfterCounts {
            panic!("the loader's stats are not read unasked")
        }
        after_frozen((false, false), 0, never);
        assert!(STATS.get().is_none());
        let mut rows = Vec::new();
        card_rows(60.0, &mut rows);
        assert!(rows.is_empty());
    }

    #[test]
    fn the_lines_say_what_the_plan_row_names() {
        assert_eq!(
            frozen_line(41, 41),
            "call_after: sites 41 frozen (of 41 made)"
        );
        assert_eq!(
            calls_line(41, 600, 3, 60.0),
            "call_after: sites 41 frozen, calls/frame 10.0, lock waits 3 (0.050/frame)"
        );
        assert_eq!(
            calls_line(0, 5, 0, 0.0),
            "call_after: sites 0 frozen, calls/frame 0.0, lock waits 0 (0.000/frame)"
        );
    }

    #[test]
    fn codes_are_the_lanes() {
        for code in [EV_AFTER_FROZEN, EV_AFTER_CALLS] {
            assert!((750..=757).contains(&code));
            assert!(crate::amd_speed::plan_code(code));
        }
    }
}
