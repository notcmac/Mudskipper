//! LARP More Better's small savings in the path of a draw and of a submission: how their switches
//! are read.
//!
//! Ported 2026-12-22 from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit
//! 82a3657, GPL-3.0-or-later). Each saving stands in a file beside the code it changes, with
//! what it remembers, what would make that wrong and where it is thrown away:
//!
//! | Switch | File |
//! |---|---|
//! | `CMAC_HELD_LATELY_64` | `host/heldlately.rs` |
//! | `CMAC_CONSTANTS_ONCE` | `draw/constants_once.rs` |
//! | `CMAC_DRAW_BORROW_FED` | `draw/held.rs` |
//! | `CMAC_FEED_KEEP_UPLOAD`, `CMAC_FEED_MERGE` | `heapfeed/keep.rs` |
//! | `CMAC_HEAPFEED_FAST_COPY` (`_MIN`, `_THREADS`, `_SPIN_US`) | `heapfeed/fastcopy.rs` |
//! | `CMAC_STAGE_ELIDE`, `CMAC_OWN_TABLE_CACHE` | `draw/elide.rs` |
//! | `CMAC_HEAP_PASS_SETTLE` | `draw/settle.rs` |
//! | `CMAC_PLACED_SRV_CACHE`, `CMAC_ENTRY_BUSY_DIRECT`, `CMAC_STAGE_FAST` | `descriptor/stage/savings.rs` |
//! | `CMAC_ASYNC_PRELUDE_SPLIT` | `host/preludesplit.rs` |
//! | `CMAC_TWIN_ASKED_GATE` | `twingate.rs` |
//! | `CMAC_MIPS_READ_POOL` | `mips/readpool.rs` |
//! | `CMAC_DESC_SHAPE_FAST` | here, [`pair_hash`] |
//!
//! Every one is on but two; `=0` (or `off`, `false`, `no`) of its switch gives the path of before.
//! `CMAC_FEED_MERGE` and `CMAC_ASYNC_PRELUDE_SPLIT` are off unless `1` ([`asked`]; the reason stands
//! in their files).

use std::ffi::OsStr;
use std::sync::OnceLock;

/// Whether the saving of `var` is on: unless it is `0`, `off`, `false` or `no`. Read once, said
/// once.
#[inline]
pub(crate) fn on(cell: &OnceLock<bool>, var: &'static str, label: &'static str) -> bool {
    *cell.get_or_init(|| {
        let on = left_on(std::env::var_os(var).as_deref());
        tracing::info!(on, "More Better's small savings: {label} ({var})");
        on
    })
}

/// Whether the saving of `var`, off by default, is asked for: `1`, `on`, `true` or `yes`. Read once,
/// said once.
#[inline]
pub(crate) fn asked(cell: &OnceLock<bool>, var: &'static str, label: &'static str) -> bool {
    *cell.get_or_init(|| {
        let on = switched_on(std::env::var_os(var).as_deref());
        tracing::info!(on, "More Better's small savings: {label} ({var})");
        on
    })
}

fn switched_on(value: Option<&OsStr>) -> bool {
    value
        .and_then(OsStr::to_str)
        .is_some_and(|v| ["1", "on", "true", "yes"].iter().any(|on| v.trim().eq_ignore_ascii_case(on)))
}

/// (Trimmed: `set X=0 && ...` in a `.cmd` keeps the space.)
fn left_on(value: Option<&OsStr>) -> bool {
    value
        .and_then(OsStr::to_str)
        .is_none_or(|v| !["0", "off", "false", "no"].iter().any(|off| v.trim().eq_ignore_ascii_case(off)))
}

/// A whole number from `var` between `least` and `most`, or `default` where it is not set to one.
pub(crate) fn number(var: &str, default: usize, least: usize, most: usize) -> usize {
    number_of(std::env::var(var).ok().as_deref(), default, least, most)
}

fn number_of(value: Option<&str>, default: usize, least: usize, most: usize) -> usize {
    value.and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(default).clamp(least, most)
}

/// `CMAC_DESC_SHAPE_FAST`: the hash of a placed view's shape (`crate::descriptor`, `shape_hash`),
/// two words at a time, half the steps; `None` with the switch off (word by word there).
///
/// Nothing is remembered: every word goes in. Shapes are looked up by this hash and compared
/// whole, so two shapes with one hash cost a second look, not a wrong view. The hash is kept in
/// this process only, and the switch is read once, so one run never has both.
#[inline]
pub(crate) fn pair_hash(first: bool, words: [&[u32; 14]; 2]) -> Option<u64> {
    static ON: OnceLock<bool> = OnceLock::new();
    on(&ON, "CMAC_DESC_SHAPE_FAST", "placed views' shapes hashed two words at a time").then(|| pairs(first, words))
}

fn pairs(first: bool, words: [&[u32; 14]; 2]) -> u64 {
    let mut h = u64::from(first);
    for pair in words.into_iter().flat_map(|half| half.chunks_exact(2)) {
        let word = u64::from(pair[0]) | u64::from(pair[1]) << 32;
        h = (h ^ word).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^= h >> 29;
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_of_a_shape_changes_its_hash() {
        let shape = [std::array::from_fn::<u32, 14, _>(|i| i as u32 * 7), [3; 14]];
        let whole = pairs(false, [&shape[0], &shape[1]]);
        assert_ne!(whole, pairs(true, [&shape[0], &shape[1]]));
        for half in 0..2 {
            for at in 0..14 {
                let mut other = shape;
                other[half][at] ^= 1;
                assert_ne!(whole, pairs(false, [&other[0], &other[1]]), "{half} {at}");
            }
        }
    }

    #[test]
    fn a_saving_is_on_unless_it_is_switched_off() {
        assert!(left_on(None), "unset is on");
        for off in ["0", "off", "OFF", "false", "No", " 0 ", "0\r\n"] {
            assert!(!left_on(Some(OsStr::new(off))), "{off:?}");
        }
        for on in ["", "1", "on", "true", "yes"] {
            assert!(left_on(Some(OsStr::new(on))), "{on:?}");
        }
    }

    #[test]
    fn a_saving_off_by_default_is_on_only_when_asked_for() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("2")] {
            assert!(!switched_on(off.map(OsStr::new)), "{off:?}");
        }
        for on in ["1", " 1 ", "on", "TRUE", "yes"] {
            assert!(switched_on(Some(OsStr::new(on))), "{on:?}");
        }
    }

    #[test]
    fn a_number_out_of_its_range_is_brought_into_it_and_no_number_is_the_default() {
        assert_eq!(number_of(None, 2, 0, 8), 2);
        assert_eq!(number_of(Some("5"), 2, 0, 8), 5);
        assert_eq!(number_of(Some(" 99 "), 2, 0, 8), 8);
        assert_eq!(number_of(Some("x"), 2, 0, 8), 2);
        assert_eq!(number_of(Some("1"), 200, 64, 800), 64);
    }
}