//! The AMD speed plan's `registry` lane (`research/speed-plan/exec/lanes.md` section 4, row 1):
//! its black-box codes 970-974, 976-978 (spares 712-719, 737-739, 758-759, 933-939) (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`]. Empty at the registry's step 0 (2026-12-26): the lane adds its logic here.
//!
//! - sc-diagnostics-08 (2026-12-26): [`before_bb_stop`]. The black box's stop flushes the slot
//!   coalescer (`mudskipper_blackbox::slots::flush_global`), which made it (about 12 MB of atomic
//!   words, touched once) even when nothing used it, just to flush zero counts. With
//!   [`EXIT_SLOTS`] on an AMD card the flush leaves an unmade coalescer unmade. Off (the default,
//!   and always on another card) nothing here runs and the exit is today's, byte for byte.
//! - sc-everything-04 (2026-12-26): [`job_watch_ms`]. The job workers' sleep (the `cmac` app's
//!   `jobsleep`) lets the one watching sleeper of each pool look at the queues again after 1 ms.
//!   [`JOB_WATCH_MS`] on an AMD card sets that watch to 1..=16 ms (to try 2 and 4); unset, or on
//!   another card, the watch stays the app's 1 ms. Unset, nothing is logged or recorded.
//! - sc-everything-12 (2026-12-26): [`PEEK_DIRECT`]. The title cheats' peeks (cmac-hle
//!   `title_cheats::peek`) went through `ReadProcessMemory` into a new `Vec` each, a few a frame
//!   on the update thread. On an AMD card the fixed image globals are loaded directly and the rest
//!   read into the stack; [`peek_frame`] logs the counts (`CMAC_AMD_W0_COUNTERS`, event 972).

/// sc-diagnostics-08's switch: the black box's exit flush leaves an unused slot coalescer unmade.
pub const EXIT_SLOTS: &str = "CMAC_AMD_BB_EXIT_SLOTS";

/// Black-box code 970 `RegistryExitSlots`: the stop's slot flush under [`EXIT_SLOTS`]. aux: 1 the
/// coalescer was never made (flush skipped), 0 it was made (flushed as before); p0 the bytes not
/// made (0 when made), p1..p3 0.
pub const EV_EXIT_SLOTS: u16 = 970;

/// The bytes the coalescer's tables take ([`mudskipper_blackbox::slots::SLOTS`] words of 8 and 4
/// bytes).
pub const COALESCER_BYTES: u64 = (mudskipper_blackbox::slots::SLOTS as u64) * 12;

/// What [`before_bb_stop`] does (pure): `None` while the switch is off, else the event's aux and
/// p0 for whether the coalescer was made.
pub const fn exit_slots_plan(on: bool, set_up: bool) -> Option<(u16, u64)> {
    match (on, set_up) {
        (false, _) => None,
        (true, true) => Some((0, 0)),
        (true, false) => Some((1, COALESCER_BYTES)),
    }
}

/// Just before the black box's stop (`crate::blackbox::stop`): under [`EXIT_SLOTS`] on an AMD
/// card, asks the stop's slot flush to leave an unmade coalescer unmade, says so in the log and
/// records event 970. Off: does nothing.
pub fn before_bb_stop() {
    let Some((aux, bytes)) = exit_slots_plan(
        super::switch(EXIT_SLOTS),
        mudskipper_blackbox::slots::global_set_up(),
    ) else {
        return;
    };
    mudskipper_blackbox::slots::set_exit_lazy(true);
    if aux == 1 {
        tracing::info!(bytes, "slots: coalescer never set up, flush skipped");
    }
    super::event(EV_EXIT_SLOTS, aux, [bytes, 0, 0, 0]);
}

/// sc-everything-04's switch: the watching job worker's sleep limit in ms (a number, 1..=16), AMD
/// cards only. Unset: the job sleep's own watch (1 ms).
pub const JOB_WATCH_MS: &str = "CMAC_AMD_JOB_WATCH_MS";

/// The longest watch [`JOB_WATCH_MS`] takes: the job sleep's rest limit (16 ms), so the watcher
/// never sleeps longer than the workers it watches for.
pub const JOB_WATCH_MAX_MS: u32 = 16;

/// Black-box code 971 `RegistryJobWatch` (`amd.job_watch`): [`JOB_WATCH_MS`] was set. aux: 1 the
/// asked watch is used, 0 it is not (another card, or not a number in 1..=16); p0 the watch used
/// (ms), p1 the watch asked (0 when unreadable), p2 the job sleep's own watch, p3 1 on an AMD card.
pub const EV_JOB_WATCH: u16 = 971;

/// What [`job_watch_ms`] does (pure): `None` when [`JOB_WATCH_MS`] is unset (the watch stays
/// `stock`, nothing said), else the watch used, the event's aux and the watch asked (0 when
/// unreadable).
pub fn job_watch_plan(raw: Option<&str>, amd: bool, stock: u32) -> Option<(u32, u16, u32)> {
    let asked = raw?.trim().parse::<u32>().ok().filter(|ms| (1..=JOB_WATCH_MAX_MS).contains(ms));
    Some(match asked {
        Some(ms) if amd => (ms, 1, ms),
        _ => (stock, 0, asked.unwrap_or(0)),
    })
}

/// The watching job worker's sleep limit in ms, read once by the caller: [`JOB_WATCH_MS`]'s
/// number on an AMD card, else `stock` (the job sleep's own). Called once, where the job sleep is
/// put in (before the title runs). When the switch is set it logs `amd.job_watch`, sets the
/// black-box meta `speed.CMAC_AMD_JOB_WATCH_MS` and records event 971. Unset: returns `stock` and
/// does nothing else.
pub fn job_watch_ms(stock: u32) -> u32 {
    let Some(raw) = std::env::var_os(JOB_WATCH_MS) else {
        return stock;
    };
    let raw = raw.to_string_lossy();
    let amd = super::amd();
    let Some((ms, aux, asked)) = job_watch_plan(Some(&raw), amd, stock) else {
        return stock;
    };
    tracing::info!(
        raw = %raw,
        amd,
        used = aux == 1,
        watch_ms = ms,
        stock_ms = stock,
        "amd.job_watch: {JOB_WATCH_MS} (AMD cards only, a number 1..={JOB_WATCH_MAX_MS}): the watching job \
         worker looks at its queues again after watch_ms"
    );
    mudskipper_blackbox::set_meta(
        &format!("speed.{JOB_WATCH_MS}"),
        &if aux == 1 { ms.to_string() } else { "off".to_owned() },
    );
    super::event(EV_JOB_WATCH, aux, [ms.into(), asked.into(), stock.into(), amd.into()]);
    ms
}

/// sc-everything-12's switch: the title cheats' peeks load the image's fixed globals directly and
/// read the rest into the stack (cmac-hle `title_cheats::peek_direct`), AMD cards only.
pub const PEEK_DIRECT: &str = "CMAC_AMD_PEEK_DIRECT";

/// Black-box code 972 `RegistryPeekDirect` (`amd.peek_direct`): the title cheats' peeks over the
/// last [`PEEK_EVERY`] updates, with `CMAC_AMD_W0_COUNTERS` on. aux: 1 [`PEEK_DIRECT`] is on, 0
/// off; p0 direct loads, p1 system calls (`ReadProcessMemory`), p2 updates, p3 the fixed globals
/// loaded directly now (0..=4).
pub const EV_PEEK_DIRECT: u16 = 972;

/// The updates between two of [`peek_frame`]'s lines.
pub const PEEK_EVERY: u64 = 1_800;

/// The title cheats' peeks loaded directly from the image (counted only while `w0::on()`).
pub static PEEK_DIRECT_LOADS: super::w0::Counter = super::w0::Counter::new();
/// The title cheats' peeks through `ReadProcessMemory` (counted only while `w0::on()`), both
/// switch states, so off and on compare.
pub static PEEK_SYSCALLS: super::w0::Counter = super::w0::Counter::new();
static PEEK_FRAMES: super::w0::Counter = super::w0::Counter::new();

/// The line's numbers (pure): a frame's direct loads and system calls, `None` without updates.
pub fn peek_rates(direct: u64, syscalls: u64, frames: u64) -> Option<(f64, f64)> {
    (frames > 0).then(|| (direct as f64 / frames as f64, syscalls as f64 / frames as f64))
}

/// One update of the title cheats (cmac-hle `title_cheats::update_point`), called only while
/// `w0::on()`: every [`PEEK_EVERY`] updates logs `title peeks: direct D, syscalls S a frame` and
/// records event 972. `on` the switch, `proven` the globals loaded directly now.
pub fn peek_frame(on: bool, proven: u64) {
    PEEK_FRAMES.add(1);
    if PEEK_FRAMES.get() < PEEK_EVERY {
        return;
    }
    let (frames, direct, syscalls) = (PEEK_FRAMES.take(), PEEK_DIRECT_LOADS.take(), PEEK_SYSCALLS.take());
    let Some((d, s)) = peek_rates(direct, syscalls, frames) else { return };
    tracing::info!(
        on,
        frames,
        direct,
        syscalls,
        proven,
        "amd.peek_direct: title peeks: direct {d:.2}, syscalls {s:.2} a frame ({PEEK_DIRECT} {})",
        if on { "on" } else { "off" }
    );
    super::event(EV_PEEK_DIRECT, u16::from(on), [direct, syscalls, frames, proven]);
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet.
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_slots_is_off_unless_asked_on_an_amd_card() {
        // Not an AMD card, asked or not: no plan, so the exit is today's.
        assert!(!super::super::on_for(true, false));
        assert_eq!(
            exit_slots_plan(super::super::on_for(true, false), false),
            None
        );
        assert_eq!(exit_slots_plan(false, true), None);
        // Unset, on any card: off, and the black box's flush stays today's.
        super::super::test_card(false, before_bb_stop);
        super::super::test_card(true, before_bb_stop);
        assert!(
            !mudskipper_blackbox::slots::exit_lazy(),
            "unset: the stop's flush is today's"
        );
        // On: skipped with the bytes when never made, flushed when made.
        assert_eq!(exit_slots_plan(true, false), Some((1, COALESCER_BYTES)));
        assert_eq!(exit_slots_plan(true, true), Some((0, 0)));
        assert_eq!(COALESCER_BYTES, 12 << 20);
        assert!(super::super::plan_code(EV_EXIT_SLOTS));
    }

    #[test]
    fn job_watch_keeps_the_stock_watch_unless_asked_on_an_amd_card() {
        // Unset, on any card: nothing, the job sleep's own watch.
        assert_eq!(job_watch_plan(None, true, 1), None);
        assert_eq!(job_watch_plan(None, false, 1), None);
        // Another card, whatever is asked: the stock watch, aux 0.
        assert_eq!(job_watch_plan(Some("4"), false, 1), Some((1, 0, 4)));
        assert_eq!(job_watch_plan(Some("2"), false, 1), Some((1, 0, 2)));
        assert_eq!(job_watch_plan(Some("x"), false, 1), Some((1, 0, 0)));
        // AMD: a number 1..=16 is used.
        assert_eq!(job_watch_plan(Some("2"), true, 1), Some((2, 1, 2)));
        assert_eq!(job_watch_plan(Some(" 4 "), true, 1), Some((4, 1, 4)));
        assert_eq!(job_watch_plan(Some("16"), true, 1), Some((16, 1, 16)));
        assert_eq!(job_watch_plan(Some("1"), true, 1), Some((1, 1, 1)));
        // AMD, unreadable or out of range: the stock watch, aux 0.
        for raw in ["0", "17", "on", "", "-2", "2.5"] {
            assert_eq!(job_watch_plan(Some(raw), true, 1), Some((1, 0, 0)), "{raw:?}");
        }
        // The switch is unset in the tests: the stock watch on both cards.
        assert!(std::env::var_os(JOB_WATCH_MS).is_none());
        assert_eq!(super::super::test_card(false, || job_watch_ms(1)), 1);
        assert_eq!(super::super::test_card(true, || job_watch_ms(1)), 1);
        assert!(super::super::plan_code(EV_JOB_WATCH));
        assert_ne!(EV_JOB_WATCH, EV_EXIT_SLOTS);
    }

    #[test]
    fn peek_counters_count_nothing_off() {
        // Not an AMD card: the switch is off whatever is asked.
        assert!(!super::super::on_for(true, false));
        // The counters are off in the tests (unset): nothing counted, no line.
        assert!(!super::super::w0::on());
        PEEK_SYSCALLS.add(5);
        PEEK_DIRECT_LOADS.add(5);
        assert_eq!((PEEK_SYSCALLS.get(), PEEK_DIRECT_LOADS.get()), (0, 0));
        assert_eq!(peek_rates(0, 0, 0), None);
        assert_eq!(peek_rates(1_800, 3_600, 1_800), Some((1.0, 2.0)));
        assert!(super::super::plan_code(EV_PEEK_DIRECT));
        assert!(![EV_EXIT_SLOTS, EV_JOB_WATCH].contains(&EV_PEEK_DIRECT));
        assert!(PEEK_DIRECT.starts_with(super::super::PREFIX));
    }
}
