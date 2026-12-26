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
//! - sc-barriers-05 (2026-12-26): [`block_order_mask`]. The light split's block order (the `cmac`
//!   app's `subrender::schedule`, `CMAC_LIGHT_BLOCK_ORDER`) lets Part B and Part C wait up to 2 ms
//!   for an earlier part to set any shared block it bound in the frame before. With
//!   [`BLOCK_ORDER_BLOCKS`] on an AMD card only the listed blocks wait (default 0x01, 0x2b, 0x2f);
//!   a wait for any other block returns at once and is counted as skipped. Out-of-order sets are
//!   still counted for every block. Unset, or on another card, every block waits as today.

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

/// The light split's block-order mask, read once by the caller where the split's block order is
/// armed (`subrender::schedule`, only when its parts wait): [`BLOCK_ORDER_BLOCKS`]'s blocks on an
/// AMD card, else [`BLOCK_ORDER_ALL`]. When the switch is set it logs `amd.block_order_mask`, sets
/// the black-box meta `speed.CMAC_AMD_LIGHT_BLOCK_ORDER_BLOCKS` and records event 973. Unset:
/// returns [`BLOCK_ORDER_ALL`] and does nothing else.
pub fn block_order_mask() -> u64 {
    let Some(raw) = std::env::var_os(BLOCK_ORDER_BLOCKS) else {
        return BLOCK_ORDER_ALL;
    };
    let raw = raw.to_string_lossy();
    let amd = super::amd();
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
        // The switch is unset in the tests: every block on both cards.
        assert!(std::env::var_os(BLOCK_ORDER_BLOCKS).is_none());
        assert_eq!(super::super::test_card(false, block_order_mask), BLOCK_ORDER_ALL);
        assert_eq!(super::super::test_card(true, block_order_mask), BLOCK_ORDER_ALL);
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
}
