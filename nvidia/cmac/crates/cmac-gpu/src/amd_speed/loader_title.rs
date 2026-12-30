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
//!
//! sc-everything-07 (`CMAC_AMD_INSTANCE_PERMIT_SKIP`, AMD cards only, off by default): the title
//! guard of the instance list (`apps/cmac/src/title_guards.rs`, this lane's file) takes a permit,
//! two read-modify-writes on one global word, on every append. With the switch, an append whose
//! cursor still has 4,096 records or more before the 256 reserved ones goes on without the
//! permit; the cursor check is kept, and near the end every append takes its permit as before.
//! With `CMAC_AMD_W0_COUNTERS` the appends are counted first: the plan builds on the switch only
//! if they pass ~2,000 a frame. The guard asks [`instance_plan`] at install and hands its counts
//! to [`instance_ready`].
//!
//! Black box: 752 `instance_plan` (p0 the mode: bit 0 skip, bit 1 counted; p1 the permits, p2 the
//! headroom in records; aux `AUX_SWITCH` when skipping), 753 `instance_appends` (p0 appends, p1
//! permits skipped, p2 refused, p3 the window's frames; aux the frames, capped). Meta
//! `amd.instance_appends`.
//!
//! sc-everything-13 (`CMAC_AMD_TLS_PLAN_PARALLEL`, AMD cards only, off by default): the loader's
//! direct thread-local reads take ~1.8 s at the start of a run, never split. With
//! `CMAC_AMD_W0_COUNTERS` (or the switch) each phase of that commit is timed and the committed
//! code hashed; with the switch the plan is also made on a worker from the image's mapping on,
//! overlapping the rest of the setup, and taken only if made from the same inputs (same bytes:
//! the plan hash is the same off and on). The app asks [`tls_plan`] before the image is loaded
//! and hands it and [`tls_planned`] to `cmac_loader::set_tls_plan`. `CMAC_TLS_PLAN_PARALLEL`
//! ([`TLS_PLAN_ANY_CARD`], off by default) asks for the same on any card, and the loader, which
//! reads it too, then makes the plan by several threads and plans as without it if they fail.
//!
//! Black box: 754 `tls_plan` (p0 the total µs, p1 the plan's µs, p2 the plan hash, p3 the wait
//! µs low and the flags high: bit 0 parallel asked, bit 1 its plan taken, bit 2 made; aux
//! `AUX_SWITCH` when the worker's plan was taken), 755 `tls_phases` (p0 copy and checks µs, p1
//! thunks and baseline µs, p2 take and commit µs, each two u32 low then high; p3 the worker's
//! µs). Meta `amd.tls_plan`.
//!
//! sc-streaming-23 (`CMAC_AMD_EXTRQ_THUNK`, AMD cards only, off by default): on a host without
//! SSE4a the loader's console-instruction traps lump `extrq` and the register `insertq` into
//! "other" with `rdpru`, `rdpid` and `clwb`. With `CMAC_AMD_W0_COUNTERS` they are counted apart;
//! with the switch the immediate `extrq` becomes a call to a native thunk where it first faults,
//! as the immediate `insertq` already does (bit-exact with the emulator's `extrq`). The app asks
//! [`console_plan`], calls `cmac_loader::set_console_speed` and hands
//! `cmac_loader::console_trap_stats` to [`console_ready`]; each `CMAC_CARD_TIMES` window logs the
//! run's totals so far (the last is the run end's).
//!
//! Black box: 756 `console_plan` (p0 the mode: bit 0 counted, bit 1 extrq thunk; aux
//! `AUX_SWITCH` with the thunk), 757 `console_traps` (the window's own: p0 extrq imm and reg,
//! p1 insertq reg and imm, each two u32 low then high; p2 the rest of "other"; p3 the run's
//! extrq sites made calls and refused, low then high; aux the frames, capped). Meta
//! `amd.console_insn`.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use mudskipper_blackbox as bb;

/// The plan row's switch.
pub const AFTER_FROZEN: &str = "CMAC_AMD_AFTER_FROZEN";
/// The sites frozen: when, how many and the mode.
pub const EV_AFTER_FROZEN: u16 = 750;
/// A window's calls, lock waits and frozen reads.
pub const EV_AFTER_CALLS: u16 = 751;

/// sc-everything-13's switch.
pub const TLS_PLAN_PARALLEL: &str = "CMAC_AMD_TLS_PLAN_PARALLEL";
/// The parallel plan on any card, off unless set. No [`super::Switch`]: those are an AMD card's own,
/// and the card is not known yet when the loader is asked.
pub const TLS_PLAN_ANY_CARD: &str = "CMAC_TLS_PLAN_PARALLEL";
/// The direct reads' commit: total, plan, hash, wait and flags.
pub const EV_TLS_PLAN: u16 = 754;
/// The direct reads' commit, phase by phase.
pub const EV_TLS_PHASES: u16 = 755;

/// `cmac_loader::TLS_PLAN_WORDS` (the loader's `Report` layout, `tls/direct/speed.rs`): copy,
/// checks, thunks, baseline, plan, take, commit, wait, worker, total (µs), flags, hash.
pub const TLS_WORDS: usize = 12;
/// The loader's flags word: the parallel plan asked, its plan taken, the reads made.
const TLS_ASKED: u64 = 1;
const TLS_USED: u64 = 2;
const TLS_OK: u64 = 4;

/// (phases, parallel) for `cmac_loader::set_tls_plan`: the counters or the switch time the
/// commit, the switch plans on a worker, each only on an AMD card; [`TLS_PLAN_ANY_CARD`] asks
/// for both on any. (false, false), the old way, unless set.
pub fn tls_plan() -> (bool, bool) {
    if cmac_core::switch::on(TLS_PLAN_ANY_CARD) {
        return (true, true);
    }
    let asked = super::switch(TLS_PLAN_PARALLEL);
    let count = super::w0::on();
    if !asked && !count {
        return (false, false);
    }
    tls_plan_for(asked, count, super::amd())
}

/// [`tls_plan`], pure: (phases, parallel). Both false off an AMD card.
pub const fn tls_plan_for(asked: bool, count: bool, amd: bool) -> (bool, bool) {
    let parallel = super::on_for(asked, amd);
    ((count && amd) || parallel, parallel)
}

/// The log line the plan row names, from the loader's words.
fn tls_line(w: &[u64; TLS_WORDS]) -> String {
    let ms = |us: u64| us as f64 / 1000.0;
    let names = ["copy", "checks", "thunks", "baseline", "plan", "take", "commit", "wait", "worker"];
    let phases: Vec<String> = names
        .iter()
        .zip(w)
        .map(|(name, &us)| format!("phase {name} ms {:.1}", ms(us)))
        .collect();
    let flags = w[10];
    let parallel = match (flags & TLS_ASKED != 0, flags & TLS_USED != 0) {
        (_, true) => "yes",
        (true, false) => "no (asked; planned on the main thread)",
        (false, false) => "no",
    };
    format!(
        "tls direct: {}, total {:.1} ms, parallel {parallel}, made {}, plan hash {:016x}",
        phases.join(", "),
        ms(w[9]),
        if flags & TLS_OK != 0 { "yes" } else { "no" },
        w[11]
    )
}

/// The loader's report at the commit (only when [`tls_plan`] asked for something): logged,
/// kept as meta and recorded.
pub fn tls_planned(w: &[u64; TLS_WORDS]) {
    let line = tls_line(w);
    tracing::info!("{line}");
    bb::set_meta("amd.tls_plan", &line);
    let pack = bb::payload::pack_u32x2;
    let aux = if w[10] & TLS_USED != 0 { bb::AUX_SWITCH } else { 0 };
    super::event(EV_TLS_PLAN, aux, [w[9], w[4], w[11], pack(w[7], w[10])]);
    super::event(
        EV_TLS_PHASES,
        0,
        [pack(w[0], w[1]), pack(w[2], w[3]), pack(w[5], w[6]), w[8]],
    );
}

/// sc-everything-07's switch.
pub const INSTANCE_PERMIT_SKIP: &str = "CMAC_AMD_INSTANCE_PERMIT_SKIP";
/// The instance list guard's mode, at install.
pub const EV_INSTANCE_PLAN: u16 = 752;
/// A window's appends, permits skipped and refusals.
pub const EV_INSTANCE_APPENDS: u16 = 753;

/// The instance list guard's counts, as plain words: appends and permits skipped since the last
/// take (`take` counts them again from 0), and the refusals since install.
pub type InstanceCounts = [u64; 3];

/// The guard's counts, handed over at install.
static INSTANCE_STATS: OnceLock<fn(bool) -> InstanceCounts> = OnceLock::new();
/// The refusals at the last window, to give each window its own.
static INSTANCE_REFUSED: AtomicU64 = AtomicU64::new(0);

/// (skip, count) for the instance list guard: `CMAC_AMD_INSTANCE_PERMIT_SKIP` and
/// `CMAC_AMD_W0_COUNTERS`, each only on an AMD card. (false, false), the old way, unless set.
pub fn instance_plan() -> (bool, bool) {
    let asked = super::switch(INSTANCE_PERMIT_SKIP);
    let count = super::w0::on();
    if !asked && !count {
        return (false, false);
    }
    plan_for(asked, count, super::amd())
}

/// The log line the plan row names, each window.
fn instance_line(appends: u64, skipped: u64, refused: u64, frames: f64) -> String {
    let per = |n: u64| if frames > 0.0 { n as f64 / frames } else { 0.0 };
    format!(
        "instance list: appends/frame {:.1}, permits skipped {:.1}/frame, refused {refused}",
        per(appends),
        per(skipped)
    )
}

/// The guard's hook at install, only when [`instance_plan`] asked for something: says so in the
/// log and the black box and keeps `stats` for the windows' counts.
pub fn instance_ready(
    plan: (bool, bool),
    permits: usize,
    headroom: usize,
    stats: fn(bool) -> InstanceCounts,
) {
    if plan == (false, false) {
        return;
    }
    let _ = INSTANCE_STATS.set(stats);
    let mode = u64::from(plan.0) | u64::from(plan.1) << 1;
    tracing::info!(
        skip = plan.0,
        counted = plan.1,
        "instance list: permits skipped while {headroom} records or more are left before the {permits} reserved"
    );
    bb::set_meta(
        "amd.instance_appends",
        &format!("mode {mode}, headroom {headroom}"),
    );
    let aux = if plan.0 { bb::AUX_SWITCH } else { 0 };
    super::event(
        EV_INSTANCE_PLAN,
        aux,
        [mode, permits as u64, headroom as u64, 0],
    );
}

/// The window's instance list counts, logged and recorded, with the counters on.
fn instance_rows(frames: f64) {
    let Some(stats) = INSTANCE_STATS.get() else { return };
    if !super::w0::on() {
        return;
    }
    let [appends, skipped, refused_total] = stats(true);
    let refused =
        refused_total.saturating_sub(INSTANCE_REFUSED.swap(refused_total, Ordering::Relaxed));
    let line = instance_line(appends, skipped, refused, frames);
    tracing::info!("{line}");
    bb::set_meta("amd.instance_appends", &line);
    let frames_word = if frames > 0.0 { frames as u64 } else { 0 };
    let aux = frames_word.min(u64::from(bb::AUX_FRAMES)) as u16;
    super::event(
        EV_INSTANCE_APPENDS,
        aux,
        [appends, skipped, refused, frames_word],
    );
}

/// sc-streaming-23's switch: the immediate `extrq` made a call to native code where it first
/// faults (a host without SSE4a), as `insertq` already is.
pub const EXTRQ_THUNK: &str = "CMAC_AMD_EXTRQ_THUNK";
/// The console traps' mode, at the hook.
pub const EV_CONSOLE_PLAN: u16 = 756;
/// A window's console traps, split.
pub const EV_CONSOLE_TRAPS: u16 = 757;

/// `cmac_loader::console_trap_stats` as plain words, the run's totals: extrq (immediate), extrq
/// (register), insertq (immediate), insertq (register), the rest of "other", extrq sites made
/// calls, extrq sites refused.
pub type ConsoleCounts = [u64; 7];

/// The loader's counts, handed over at the hook.
static CONSOLE_STATS: OnceLock<fn() -> ConsoleCounts> = OnceLock::new();
/// The totals at the last window, to give each window its own.
static CONSOLE_LAST: std::sync::Mutex<ConsoleCounts> = std::sync::Mutex::new([0; 7]);

/// (count, thunk) for `cmac_loader::set_console_speed`: `CMAC_AMD_W0_COUNTERS` and
/// `CMAC_AMD_EXTRQ_THUNK`, each only on an AMD card. (false, false), the old way, unless set.
pub fn console_plan() -> (bool, bool) {
    let asked = super::switch(EXTRQ_THUNK);
    let count = super::w0::on();
    if !asked && !count {
        return (false, false);
    }
    console_plan_for(asked, count, super::amd())
}

/// [`console_plan`], pure: (count, thunk). Both false off an AMD card.
pub const fn console_plan_for(asked: bool, count: bool, amd: bool) -> (bool, bool) {
    (count && amd, super::on_for(asked, amd))
}

/// The log line the plan row names: the run's totals (the last window's line is the run end's).
fn console_line(c: &ConsoleCounts) -> String {
    let [extrq_imm, extrq_reg, insertq_imm, insertq_reg, other, thunks, refused] = *c;
    format!(
        "console traps: extrq {}, insertq-reg {insertq_reg}, other {other} \
         (extrq imm {extrq_imm}, reg {extrq_reg}; insertq-imm {insertq_imm}; \
         extrq thunks {thunks}, refused {refused})",
        extrq_imm + extrq_reg
    )
}

/// The app's hook, after `cmac_loader::set_console_speed(plan.0, plan.1)` and only when
/// [`console_plan`] asked for something: says so in the log and the black box and keeps `stats`.
pub fn console_ready(plan: (bool, bool), stats: fn() -> ConsoleCounts) {
    if plan == (false, false) {
        return;
    }
    let _ = CONSOLE_STATS.set(stats);
    let mode = u64::from(plan.0) | u64::from(plan.1) << 1;
    tracing::info!(
        counted = plan.0,
        extrq_thunk = plan.1,
        "console traps: extrq and insertq counted apart, extrq made a call where it faults as asked"
    );
    bb::set_meta("amd.console_insn", &format!("mode {mode}"));
    let aux = if plan.1 { bb::AUX_SWITCH } else { 0 };
    super::event(EV_CONSOLE_PLAN, aux, [mode, 0, 0, 0]);
}

/// The window's console traps (asked for at the hook): logged, kept as meta (the run's totals)
/// and recorded (the window's own).
fn console_rows(frames: f64) {
    let Some(stats) = CONSOLE_STATS.get() else { return };
    let now = stats();
    let was = {
        let mut last = CONSOLE_LAST.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::replace(&mut *last, now)
    };
    let d: Vec<u64> = now.iter().zip(was).map(|(n, w)| n.saturating_sub(w)).collect();
    let line = console_line(&now);
    tracing::info!("{line}");
    bb::set_meta("amd.console_insn", &line);
    let pack = bb::payload::pack_u32x2;
    let frames_word = if frames > 0.0 { frames as u64 } else { 0 };
    let aux = frames_word.min(u64::from(bb::AUX_FRAMES)) as u16;
    super::event(
        EV_CONSOLE_TRAPS,
        aux,
        [pack(d[0], d[1]), pack(d[3], d[2]), d[4], pack(now[5], now[6])],
    );
}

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
/// calls and the instance list's appends are processor time, not the card's). With the counters
/// on, the window's calls and lock waits, and its appends and skipped permits, are logged and
/// recorded here, then counted again from 0.
pub fn card_rows(frames: f64, _rows: &mut Vec<super::CardRow>) {
    instance_rows(frames);
    console_rows(frames);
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
    fn instance_list_unasked_or_off_amd_is_the_old_way() {
        assert_eq!(plan_for(true, true, false), (false, false));
        crate::amd_speed::test_card(false, || assert_eq!(instance_plan(), (false, false)));
        crate::amd_speed::test_card(true, || assert_eq!(instance_plan(), (false, false)));
        fn never(_: bool) -> InstanceCounts {
            panic!("the guard's counts are not read unasked")
        }
        instance_ready((false, false), 256, 4096, never);
        assert!(INSTANCE_STATS.get().is_none());
        instance_rows(60.0);
    }

    #[test]
    fn the_instance_line_says_what_the_plan_row_names() {
        assert_eq!(
            instance_line(150_000, 120_000, 0, 60.0),
            "instance list: appends/frame 2500.0, permits skipped 2000.0/frame, refused 0"
        );
        assert_eq!(
            instance_line(3, 0, 1, 0.0),
            "instance list: appends/frame 0.0, permits skipped 0.0/frame, refused 1"
        );
    }

    #[test]
    fn tls_plan_unasked_or_off_amd_asks_the_loader_for_nothing() {
        assert_eq!(tls_plan_for(false, false, true), (false, false));
        assert_eq!(tls_plan_for(true, true, false), (false, false), "never on another card");
        assert_eq!(tls_plan_for(false, true, true), (true, false), "the counters time it only");
        assert_eq!(tls_plan_for(true, false, true), (true, true), "the switch times it too");
        // Unset in the test process: the old way on another card; on an AMD card the AMD defaults
        // table asks for it (2026-12-27), so the plan is made in parallel and timed.
        crate::amd_speed::test_card(false, || assert_eq!(tls_plan(), (false, false)));
        crate::amd_speed::test_card(true, || assert_eq!(tls_plan(), (true, true)));
    }

    #[test]
    fn the_tls_line_says_what_the_plan_row_names() {
        let mut w = [0u64; TLS_WORDS];
        w[..9].copy_from_slice(&[40_000, 2_000, 150_000, 90_000, 1_400_000, 120_000, 8_000, 0, 0]);
        w[9] = 1_785_000;
        w[10] = TLS_OK;
        w[11] = 0x0123_4567_89ab_cdef;
        assert_eq!(
            tls_line(&w),
            "tls direct: phase copy ms 40.0, phase checks ms 2.0, phase thunks ms 150.0, phase baseline ms 90.0, \
             phase plan ms 1400.0, phase take ms 120.0, phase commit ms 8.0, phase wait ms 0.0, phase worker ms 0.0, \
             total 1785.0 ms, parallel no, made yes, plan hash 0123456789abcdef"
        );
        w[10] = TLS_ASKED | TLS_USED | TLS_OK;
        assert!(tls_line(&w).contains("parallel yes, made yes"));
        w[10] = TLS_ASKED;
        assert!(tls_line(&w).contains("parallel no (asked; planned on the main thread), made no"));
    }

    #[test]
    fn console_traps_unasked_or_off_amd_ask_the_loader_for_nothing() {
        assert_eq!(console_plan_for(false, false, true), (false, false));
        assert_eq!(console_plan_for(true, true, false), (false, false), "never on another card");
        assert_eq!(console_plan_for(false, true, true), (true, false), "the counters only");
        assert_eq!(console_plan_for(true, false, true), (false, true), "the thunk only");
        // Unset in the test process: the old way on any card.
        crate::amd_speed::test_card(false, || assert_eq!(console_plan(), (false, false)));
        crate::amd_speed::test_card(true, || assert_eq!(console_plan(), (false, false)));
        fn never() -> ConsoleCounts {
            panic!("the loader's counts are not read unasked")
        }
        console_ready((false, false), never);
        assert!(CONSOLE_STATS.get().is_none());
        console_rows(60.0);
    }

    #[test]
    fn the_console_line_says_what_the_plan_row_names() {
        assert_eq!(
            console_line(&[1200, 30, 5, 400, 77, 3, 1]),
            "console traps: extrq 1230, insertq-reg 400, other 77 \
             (extrq imm 1200, reg 30; insertq-imm 5; extrq thunks 3, refused 1)"
        );
    }

    #[test]
    fn codes_are_the_lanes() {
        for code in [
            EV_AFTER_FROZEN,
            EV_AFTER_CALLS,
            EV_INSTANCE_PLAN,
            EV_INSTANCE_APPENDS,
            EV_TLS_PLAN,
            EV_TLS_PHASES,
            EV_CONSOLE_PLAN,
            EV_CONSOLE_TRAPS,
        ] {
            assert!((750..=757).contains(&code));
            assert!(crate::amd_speed::plan_code(code));
        }
    }
}
