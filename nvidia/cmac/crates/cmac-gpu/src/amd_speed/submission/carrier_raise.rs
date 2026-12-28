//! p11-s3 (= p13-a4; speed plan section 3, 2026-12-26): raise the carrier limits on AMD by one
//! switch, `CMAC_AMD_CARRIER_LIMITS`.
//!
//! A host list of carriers (`list::carrier`) takes at most `CMAC_CARRIER_MAX_SEGMENTS` title
//! recordings and `CMAC_CARRIER_MAX_WORDS` words, and a run of free recordings is not shared out
//! among the threads below `CMAC_CARRIER_RUN_WORDS`. Each list boundary inside one
//! `ExecuteCommandLists` call costs the card a list start (about 60-67 a frame, 0.25-0.36 ms
//! [measured, profiling swarm 2]). With the switch on, the limits a run does not set itself are
//! raised to [`RAISED`] (each twice the default), so more recordings fold into one list. The p11-s3
//! counter (`carrier_limit`, black-box 801) names the limit that still binds.
//!
//! A limit set by its own variable keeps that value, switch or not: a flight can tune one limit
//! with the switch on. `CMAC_CARRIER_SMALL_WORDS` is not raised: it is capped at a chunk, and
//! holding larger recordings takes new code.
//!
//! On only with the switch set on an AMD card (vendor 0x1002, [`super::super::switch`]). Off, and
//! on every other card, the limits are the defaults as before, nothing is recorded and nothing
//! is said. On: black-box event 855 `amd.carrier_limits` once ([`payload`]) and the log line
//! "carriers: CMAC_AMD_CARRIER_LIMITS raises the limits ..." ([`text`]).

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_CARRIER_LIMITS";

/// The lane's black-box code for the once-a-run note (`amd.carrier_limits`).
pub const CODE: u16 = 855;

/// The carrier limits this item touches, as `list::carrier`'s `Limits` keeps them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Raise {
    pub max_words: u64,
    pub max_segments: u32,
    pub run_words: u64,
}

/// The limits with the switch on: twice `list::carrier`'s defaults (8192 words, 32 recordings,
/// 1536 run words). `MAX_WORDS` stays far below the variable's own clamp (1 << 20) and
/// `MAX_SEGMENTS` below 1024.
pub const RAISED: Raise = Raise { max_words: 16384, max_segments: 64, run_words: 3072 };

/// The variables of the limits, in [`Raise`]'s order: one that is set keeps its own value.
pub const VARS: [&str; 3] = ["CMAC_CARRIER_MAX_WORDS", "CMAC_CARRIER_MAX_SEGMENTS", "CMAC_CARRIER_RUN_WORDS"];

/// Whether the switch is on (set, and an AMD card). Read when the carrier limits are first made.
pub fn on() -> bool {
    super::super::switch(SWITCH)
}

/// The defaults the carrier limits start from: `stock` off (as on every card but AMD's), else
/// [`RAISED`]. Pure; the variables set by hand are applied over it by the caller, as before.
pub const fn defaults(on: bool, stock: Raise) -> Raise {
    if on { RAISED } else { stock }
}

/// Which limits the switch raised: bit 0 MAX_WORDS, 1 MAX_SEGMENTS, 2 RUN_WORDS (one set by its
/// own variable is not).
pub fn raised_mask(set: impl Fn(&str) -> bool) -> u64 {
    VARS.iter().enumerate().filter(|(_, v)| !set(v)).fold(0, |m, (i, _)| m | 1 << i)
}

/// Event 855's words: p0 max_words, p1 max_segments, p2 run_words (what the run uses), p3 the
/// raised mask ([`raised_mask`]) | stock max_words << 8 (32 bits). `aux` 0.
pub fn payload(now: Raise, stock: Raise, mask: u64) -> [u64; 4] {
    [now.max_words, u64::from(now.max_segments), now.run_words, mask | stock.max_words.min(0xFFFF_FFFF) << 8]
}

/// The once-a-run log line.
pub fn text(now: Raise, stock: Raise, mask: u64) -> String {
    let by = |bit: u64| if mask & 1 << bit != 0 { "raised" } else { "set by hand" };
    format!(
        "carriers: CMAC_AMD_CARRIER_LIMITS raises the limits: max_words {} (default {}, {}), max_segments {} \
         (default {}, {}), run_words {} (default {}, {}) (p11-s3, AMD only)",
        now.max_words,
        stock.max_words,
        by(0),
        now.max_segments,
        stock.max_segments,
        by(1),
        now.run_words,
        stock.run_words,
        by(2),
    )
}

/// Once, when the carrier limits are made with the switch on: the event and the line. Nothing
/// when it is off.
pub fn note(on: bool, now: Raise, stock: Raise, set: impl Fn(&str) -> bool) {
    if !on {
        return;
    }
    let mask = raised_mask(set);
    super::super::event(CODE, 0, payload(now, stock, mask));
    tracing::info!("{}", text(now, stock, mask));
}

#[cfg(test)]
mod tests {
    use super::*;

    const STOCK: Raise = Raise { max_words: 8192, max_segments: 32, run_words: 1536 };

    #[test]
    fn raised_is_twice_the_stock_limits() {
        assert_eq!(RAISED.max_words, STOCK.max_words * 2);
        assert_eq!(RAISED.max_segments, STOCK.max_segments * 2);
        assert_eq!(RAISED.run_words, STOCK.run_words * 2);
        const { assert!(RAISED.max_words <= 1 << 20 && RAISED.max_segments <= 1024) };
    }

    #[test]
    fn off_the_defaults_are_the_stock_ones() {
        assert_eq!(defaults(false, STOCK), STOCK);
        assert_eq!(defaults(true, STOCK), RAISED);
    }

    /// NVIDIA (any card but 0x1002): off whatever is set, so the limits are the stock ones.
    #[test]
    fn off_on_other_cards() {
        crate::amd_speed::test_card(false, || {
            assert!(!on());
            assert_eq!(defaults(on(), STOCK), STOCK);
        });
        assert!(!crate::amd_speed::on_for(true, false));
    }

    #[test]
    fn a_limit_set_by_hand_is_not_raised_and_the_note_says_so() {
        assert_eq!(raised_mask(|_| false), 0b111);
        assert_eq!(raised_mask(|v| v == "CMAC_CARRIER_MAX_SEGMENTS"), 0b101);
        let now = Raise { max_segments: 48, ..RAISED };
        let mask = raised_mask(|v| v == "CMAC_CARRIER_MAX_SEGMENTS");
        let p = payload(now, STOCK, mask);
        assert_eq!(p[0..3], [16384, 48, 3072]);
        assert_eq!(p[3] & 0xFF, 0b101);
        assert_eq!(p[3] >> 8, 8192);
        let line = text(now, STOCK, mask);
        assert!(line.starts_with("carriers: CMAC_AMD_CARRIER_LIMITS raises the limits: max_words 16384"), "{line}");
        assert!(line.contains("max_segments 48 (default 32, set by hand)"), "{line}");
    }
}
