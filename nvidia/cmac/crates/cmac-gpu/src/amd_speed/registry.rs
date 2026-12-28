//! The AMD speed plan's `registry` lane (`research/speed-plan/exec/lanes.md` section 4, row 1):
//! its black-box codes 970-974, 976-978 (spares given out: 712-713 the registry's own, 714 pieces-host, 715-719 and 737 mips, 738 shader-replace's p05-s3 twin, 739 twin-frame p04-s3's slots, 939 the frame heap start-up guard, 758 mips' kept ceiling live, 759 barrier-tally's lists that did not close; 933-938 still free) (`mudskipper_blackbox::schema::reserved_events`), recorded through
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
//! - sc-barriers-05 (2026-12-26): [`block_order_mask`]. The light split's block order (the `cmac`
//!   app's `subrender::schedule`, `CMAC_LIGHT_BLOCK_ORDER`) lets Part B and Part C wait up to 2 ms
//!   for an earlier part to set any shared block it bound in the frame before. With
//!   [`BLOCK_ORDER_BLOCKS`] on an AMD card only the listed blocks wait (default 0x01, 0x2b, 0x2f);
//!   a wait for any other block returns at once and is counted as skipped. Out-of-order sets are
//!   still counted for every block. Unset, or on another card, every block waits as today.
//! - sc-diagnostics-05 + sc-streaming-26 (2026-12-26): [`before_online_detectors`] and
//!   [`online_tick`]. The online detectors (`mudskipper_blackbox::detect::Online::feed`) run on
//!   `mud-bb` before its disk sync, every 1 s tick that brought data. Step 1: with
//!   `CMAC_AMD_W0_COUNTERS` (or [`ONLINE_SLOW`]) on an AMD card each pass is timed, and once a
//!   minute the log says "online detectors: ticks N, mean X ms, max Y ms" and event 974 records
//!   it. Step 2: [`ONLINE_SLOW`] runs the pass once in 5 s instead (same 30 s window, so the same
//!   verdicts, up to 5 s later). Unset, or on another card, the pass is today's and untimed.
//! - sc-everything-14 (2026-12-26): [`core_meter`]. With `CMAC_AMD_CORE_METER` on an AMD card, a
//!   thread of its own logs once a second how busy the P and E cores were and the title threads'
//!   cycles a frame by role (events 976-978). Off: nothing is copied or started.
//! - sc-everything-06 (2026-12-26): [`title_sleep`]. With `CMAC_CARD_TIMES` and
//!   `CMAC_AMD_W0_COUNTERS` on an AMD card the title's `Sleep` calls are counted by site and thread
//!   role (`amd.title_sleep_role`, event 712, a spare); `CMAC_AMD_HIRES_SLEEP` serves the frame
//!   path's `Sleep(1..=100)` on a high-resolution timer (`amd.hires_sleep`, event 713, a spare).

/// sc-everything-14: the core meter (`CMAC_AMD_CORE_METER`).
pub mod core_meter;

/// sc-everything-06: the title's sleeps by thread role, and `CMAC_AMD_HIRES_SLEEP`.
pub mod title_sleep;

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

/// sc-barriers-05's switch: the light split's blocks that Part B and Part C still wait for, AMD
/// cards only. An on word (`1`, `on`, `true`, `yes`) takes [`BLOCK_ORDER_DEFAULT_MASK`]; else a
/// list of block numbers in hex (`01,2b,2f`, `0x34 04`; a lone block is written with two digits
/// or `0x`, as `01`, since `1` is the on word). An off word, a list with a bad item or an empty
/// list: every block waits (today's).
pub const BLOCK_ORDER_BLOCKS: &str = "CMAC_AMD_LIGHT_BLOCK_ORDER_BLOCKS";

/// Every block waits: the mask while [`BLOCK_ORDER_BLOCKS`] is unset, off or not on an AMD card.
pub const BLOCK_ORDER_ALL: u64 = u64::MAX;

/// The AMD default list for an on word: blocks 0x01, 0x2b and 0x2f wait, the rest do not.
pub const BLOCK_ORDER_DEFAULT_MASK: u64 = (1 << 0x01) | (1 << 0x2b) | (1 << 0x2f);

/// Black-box code 973 `RegistryBlockOrderMask` (`amd.block_order_mask`). aux 0:
/// [`BLOCK_ORDER_BLOCKS`] was set but is not used (another card, an off word or an unreadable
/// list), p0 the asked mask (0 when unreadable or off), p3 1 on an AMD card. aux 1: the mask is
/// used, p0 the mask, p3 1. aux 2: a minute of the split with the mask used, p0 the mask, p1 waits
/// skipped by the mask, p2 the microseconds waited, p3 out-of-order sets (all blocks).
pub const EV_BLOCK_ORDER_MASK: u16 = 973;

/// The mask a list of hex block numbers asks for (pure): `None` for an empty list, an item that is
/// not hex or a block past 0x3f.
pub fn parse_block_list(raw: &str) -> Option<u64> {
    let mut mask = 0u64;
    for item in raw.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|i| !i.is_empty()) {
        let digits = item.strip_prefix("0x").or_else(|| item.strip_prefix("0X")).unwrap_or(item);
        let block = u8::from_str_radix(digits, 16).ok().filter(|b| *b < 64)?;
        mask |= 1u64 << block;
    }
    (mask != 0).then_some(mask)
}

/// What [`block_order_mask`] does (pure): `None` when [`BLOCK_ORDER_BLOCKS`] is unset (every block
/// waits, nothing said), else the mask used, the event's aux (1 used, 0 not) and the mask asked (0
/// when unreadable or an off word).
pub fn block_order_mask_plan(raw: Option<&str>, amd: bool) -> Option<(u64, u16, u64)> {
    let raw = raw?.trim().to_ascii_lowercase();
    let asked = match raw.as_str() {
        "1" | "on" | "true" | "yes" => Some(BLOCK_ORDER_DEFAULT_MASK),
        "0" | "off" | "false" | "no" => None,
        list => parse_block_list(list),
    };
    Some(match asked {
        Some(mask) if amd => (mask, 1, mask),
        _ => (BLOCK_ORDER_ALL, 0, asked.unwrap_or(0)),
    })
}

/// The blocks of a mask, as the log writes them: `0x01, 0x2b, 0x2f`, or `all`.
pub fn block_mask_text(mask: u64) -> String {
    if mask == BLOCK_ORDER_ALL {
        return "all".to_owned();
    }
    (0..64u32)
        .filter(|b| mask & (1u64 << b) != 0)
        .map(|b| format!("{b:#04x}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The value [`block_order_mask`] reads (pure): the one set, else on an AMD card the on word (the
/// default list, an AMD default since 2026-12-27: pictures the same as two bases and waits 1020 /
/// 2718 -> 204 on s3, the next plan's C6), else `None` (every block waits, nothing said).
pub fn block_order_raw(set: Option<String>, amd: bool) -> Option<String> {
    set.or_else(|| amd.then(|| "1".to_owned()))
}

/// The light split's block-order mask, read once by the caller where the split's block order is
/// armed (`subrender::schedule`, only when its parts wait): [`BLOCK_ORDER_BLOCKS`]'s blocks on an
/// AMD card, else [`BLOCK_ORDER_ALL`]. When the switch is set it logs `amd.block_order_mask`, sets
/// the black-box meta `speed.CMAC_AMD_LIGHT_BLOCK_ORDER_BLOCKS` and records event 973. Unset:
/// returns [`BLOCK_ORDER_ALL`] and does nothing else.
pub fn block_order_mask() -> u64 {
    let amd = super::amd();
    let Some(raw) = block_order_raw(std::env::var_os(BLOCK_ORDER_BLOCKS).map(|r| r.to_string_lossy().into_owned()), amd)
    else {
        return BLOCK_ORDER_ALL;
    };
    let Some((mask, aux, asked)) = block_order_mask_plan(Some(&raw), amd) else {
        return BLOCK_ORDER_ALL;
    };
    tracing::info!(
        raw = %raw,
        amd,
        used = aux == 1,
        "amd.block_order_mask: {BLOCK_ORDER_BLOCKS} (AMD cards only): Part B and Part C wait for the earlier parts \
         to set blocks {}; a wait for any other block is skipped and counted",
        block_mask_text(mask)
    );
    mudskipper_blackbox::set_meta(
        &format!("speed.{BLOCK_ORDER_BLOCKS}"),
        &if aux == 1 { block_mask_text(mask) } else { "off".to_owned() },
    );
    super::event(EV_BLOCK_ORDER_MASK, aux, [asked, 0, 0, amd.into()]);
    mask
}

/// A minute of the light split with the mask used (`subrender::schedule` calls it only then):
/// records event 973 (aux 2) and returns the minute line's tail
/// ([`block_order_minute_text`]). `late` the minute line's per-block out-of-order text.
pub fn block_order_minute(mask: u64, waited_us: u64, skipped: u64, skipped_text: &str, late_sets: u64, late: &str) -> String {
    super::event(EV_BLOCK_ORDER_MASK, 2, [mask, skipped, waited_us, late_sets]);
    block_order_minute_text(mask, waited_us, skipped, skipped_text, late)
}

/// The text of [`block_order_minute`] (pure): "amd.block_order_mask (blocks): block order: waited
/// W ms, skipped by mask S (per block), out-of-order sets per block: ...".
pub fn block_order_minute_text(mask: u64, waited_us: u64, skipped: u64, skipped_text: &str, late: &str) -> String {
    format!(
        "amd.block_order_mask ({}): block order: waited {:.1} ms, skipped by mask {skipped}{}, out-of-order sets per \
         block: {}",
        block_mask_text(mask),
        waited_us as f64 / 1000.0,
        if skipped_text.is_empty() { String::new() } else { format!(" ({skipped_text})") },
        if late.is_empty() { "none" } else { late },
    )
}

/// sc-diagnostics-05's slow-down switch (also sc-streaming-26's): the online detectors run once
/// in [`ONLINE_SLOW_EVERY_US`] instead of every tick, timed.
pub const ONLINE_SLOW: &str = "CMAC_AMD_BB_ONLINE_SLOW";

/// The spaced pass's spacing: 5 s (the window stays 30 s).
pub const ONLINE_SLOW_EVERY_US: u64 = 5_000_000;

/// Black-box code 974 `RegistryOnlineTick` (`bb.online_tick`): the online detectors' minute.
/// aux: 1 spaced ([`ONLINE_SLOW`]) / 0 every tick; p0 passes timed, p1 mean µs, p2 max µs, p3
/// ticks with data left for the next spaced pass.
pub const EV_ONLINE_TICK: u16 = 974;

/// What [`before_online_detectors`] sets (pure): `None` (today's, nothing set) unless the
/// counters or the slow switch are on, which both need an AMD card.
pub const fn online_plan(counters: bool, slow: bool) -> Option<mudskipper_blackbox::detect::OnlineSpeed> {
    if !counters && !slow {
        return None;
    }
    Some(mudskipper_blackbox::detect::OnlineSpeed { timer: true, every_us: if slow { ONLINE_SLOW_EVERY_US } else { 0 } })
}

/// The minute's line (pure).
pub fn online_minute_text(c: &mudskipper_blackbox::detect::OnlineCost) -> String {
    format!(
        "online detectors: ticks {}, mean {:.3} ms, max {:.3} ms ({} left for the 5 s pass)",
        c.ticks,
        c.mean_us() as f64 / 1000.0,
        c.max_us as f64 / 1000.0,
        c.skipped
    )
}

/// Just before the black box installs the online detectors (`crate::blackbox::start`): on an AMD
/// card with `CMAC_AMD_W0_COUNTERS` or [`ONLINE_SLOW`], times the online pass (and spaces it,
/// with the slow switch). Otherwise does nothing, so the pass is today's.
pub fn before_online_detectors() {
    let Some(speed) = online_plan(super::w0::on(), super::switch(ONLINE_SLOW)) else {
        return;
    };
    mudskipper_blackbox::detect::set_online_speed(speed);
    tracing::info!(every_us = speed.every_us, "online detectors: timed, the pass every {} s", if speed.every_us == 0 { 1 } else { speed.every_us / 1_000_000 });
}

/// On `mud-bb`'s tick (`crate::blackbox::tick`): once a minute, while the pass is timed, the
/// minute's line and event 974. Untimed (the default, and every other card): one atomic load.
pub fn online_tick(now_us: u64) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static SAID_AT: AtomicU64 = AtomicU64::new(0);
    let speed = mudskipper_blackbox::detect::online_speed();
    if !speed.timer {
        return;
    }
    let minute = now_us / 60_000_000;
    if minute <= SAID_AT.load(Relaxed) {
        return;
    }
    SAID_AT.store(minute, Relaxed);
    let c = mudskipper_blackbox::detect::take_online_cost();
    if c.ticks == 0 && c.skipped == 0 {
        return;
    }
    tracing::info!("{}", online_minute_text(&c));
    super::event(EV_ONLINE_TICK, u16::from(speed.every_us != 0), [c.ticks, c.mean_us(), c.max_us, c.skipped]);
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
    fn block_order_mask_waits_for_every_block_unless_asked_on_an_amd_card() {
        // Unset, on any card: nothing, every block waits.
        assert_eq!(block_order_mask_plan(None, true), None);
        assert_eq!(block_order_mask_plan(None, false), None);
        // Another card, whatever is asked: every block, aux 0.
        assert_eq!(block_order_mask_plan(Some("1"), false), Some((BLOCK_ORDER_ALL, 0, BLOCK_ORDER_DEFAULT_MASK)));
        let m = (1u64 << 0x34) | (1 << 0x04);
        assert_eq!(block_order_mask_plan(Some("34,04"), false), Some((BLOCK_ORDER_ALL, 0, m)));
        // AMD: an on word takes the default list, a hex list its blocks.
        for on in ["1", "on", "TRUE", " yes "] {
            assert_eq!(block_order_mask_plan(Some(on), true), Some((BLOCK_ORDER_DEFAULT_MASK, 1, BLOCK_ORDER_DEFAULT_MASK)));
        }
        assert_eq!(block_order_mask_plan(Some("0x34 04"), true), Some((m, 1, m)));
        assert_eq!(block_order_mask_plan(Some("01,2b,2f"), true), Some((BLOCK_ORDER_DEFAULT_MASK, 1, BLOCK_ORDER_DEFAULT_MASK)));
        // AMD, an off word or unreadable: every block, aux 0.
        for raw in ["0", "off", "no", "", "40", "zz", "01,x"] {
            assert_eq!(block_order_mask_plan(Some(raw), true), Some((BLOCK_ORDER_ALL, 0, 0)), "{raw:?}");
        }
        // The switch is unset in the tests: every block on another card, the default list on AMD's.
        assert!(std::env::var_os(BLOCK_ORDER_BLOCKS).is_none());
        assert_eq!(super::super::test_card(false, block_order_mask), BLOCK_ORDER_ALL);
        assert_eq!(super::super::test_card(true, block_order_mask), BLOCK_ORDER_DEFAULT_MASK);
        assert_eq!(block_order_raw(None, false), None);
        assert_eq!(block_order_raw(None, true).as_deref(), Some("1"));
        assert_eq!(block_order_raw(Some("0".into()), true).as_deref(), Some("0"), "=0 turns it off");
        assert_eq!(block_order_mask_plan(block_order_raw(Some("0".into()), true).as_deref(), true), Some((BLOCK_ORDER_ALL, 0, 0)));
        assert_eq!(block_mask_text(BLOCK_ORDER_DEFAULT_MASK), "0x01, 0x2b, 0x2f");
        assert_eq!(block_mask_text(BLOCK_ORDER_ALL), "all");
        assert_eq!(
            block_order_minute_text(BLOCK_ORDER_DEFAULT_MASK, 1500, 3, "0x34 3", ""),
            "amd.block_order_mask (0x01, 0x2b, 0x2f): block order: waited 1.5 ms, skipped by mask 3 (0x34 3), \
             out-of-order sets per block: none"
        );
        assert!(super::super::plan_code(EV_BLOCK_ORDER_MASK));
        assert!(![EV_EXIT_SLOTS, EV_JOB_WATCH, EV_PEEK_DIRECT].contains(&EV_BLOCK_ORDER_MASK));
        assert!(BLOCK_ORDER_BLOCKS.starts_with(super::super::PREFIX));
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

    #[test]
    fn the_online_detectors_stay_todays_unless_asked_on_an_amd_card() {
        use mudskipper_blackbox::detect::{OnlineCost, OnlineSpeed, online_speed};
        // Not an AMD card: neither the counters nor the slow switch can be on.
        assert!(!super::super::on_for(true, false));
        assert_eq!(online_plan(false, false), None);
        // Unset in the tests, on both cards: nothing set, the pass is today's and untimed.
        assert!(std::env::var_os(ONLINE_SLOW).is_none());
        super::super::test_card(false, before_online_detectors);
        super::super::test_card(true, before_online_detectors);
        assert_eq!(online_speed(), OnlineSpeed::default());
        online_tick(120_000_000);
        // On (AMD only): the counters time every tick; the slow switch spaces the pass to 5 s.
        assert_eq!(online_plan(true, false), Some(OnlineSpeed { timer: true, every_us: 0 }));
        assert_eq!(online_plan(false, true), Some(OnlineSpeed { timer: true, every_us: 5_000_000 }));
        assert_eq!(online_plan(true, true), Some(OnlineSpeed { timer: true, every_us: 5_000_000 }));
        let c = OnlineCost { ticks: 12, skipped: 48, total_us: 3_000, max_us: 900 };
        assert_eq!(online_minute_text(&c), "online detectors: ticks 12, mean 0.250 ms, max 0.900 ms (48 left for the 5 s pass)");
        assert!(super::super::plan_code(EV_ONLINE_TICK));
        assert!(![EV_EXIT_SLOTS, EV_JOB_WATCH, EV_PEEK_DIRECT, EV_BLOCK_ORDER_MASK].contains(&EV_ONLINE_TICK));
        assert!(ONLINE_SLOW.starts_with(super::super::PREFIX));
    }
}
