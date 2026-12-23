//! `CMAC_DSTORAGE_TOPOLOGY_V2` (off unless `1`): fewer DirectStorage workers
//! on processors of up to 16 threads, where they share the cores with the
//! title's threads and the list translators: 5 up to 12 threads, 6 up to 16.
//! The bounds by the PC's memory stay as they are, and a worker count asked
//! for (`CMAC_DSTORAGE_WORKERS`) or cores of the workers' own
//! (`CMAC_CORES_BG=1`) are not touched.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0
//! `crates/larp-hle/src/modules/dstorage.rs` `worker_pool` (6d7f053, after
//! @Koaio #3318, @andrewpozdnakov7-jpg 7b2b890 and @Finesse9x #4268), where
//! it is off too; ported 2026-12-22. Off here because it is a lower number in place of the one in
//! use, and fewer loading threads means later textures. There the last two of them are helpers
//! below normal priority that take a read only when several wait. Here they
//! are workers like the others: a submitted read wakes one worker, not all
//! (`CMAC_DSTORAGE_WAKE`), so one that is not needed sleeps already.

/// Workers that always serve, up to 12 threads and up to 16, and vodka's helpers.
const UP_TO_12: usize = 3;
const UP_TO_16: usize = 4;
const HELPERS: usize = 2;

/// `CMAC_DSTORAGE_TOPOLOGY_V2`, read once, said once.
pub(super) fn asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = opt_in(std::env::var("CMAC_DSTORAGE_TOPOLOGY_V2").ok().as_deref());
        tracing::info!(on, "dstorage: fewer workers on up to 16 threads (CMAC_DSTORAGE_TOPOLOGY_V2; vodka 0.9.0, off unless 1)");
        on
    })
}

fn opt_in(value: Option<&str>) -> bool {
    value.is_some_and(|v| ["1", "on", "true", "yes"].iter().any(|s| v.trim().eq_ignore_ascii_case(s)))
}

/// For `CMAC_DSTORAGE_ZLIB_RECLAIM` (`super::reclaim`).
pub(super) fn unless_off(value: Option<&str>) -> bool {
    !value.is_some_and(|v| ["0", "off", "false", "no"].iter().any(|s| v.trim().eq_ignore_ascii_case(s)))
}

/// The most workers of the automatic pool on `threads` processor threads.
pub(super) fn cap(v2: bool, threads: usize, own_cores: bool) -> usize {
    match threads {
        _ if !v2 || own_cores => usize::MAX,
        ..=12 => UP_TO_12 + HELPERS,
        13..=16 => UP_TO_16 + HELPERS,
        _ => usize::MAX,
    }
}

/// The threads the starvation guard goes by: with the smaller pool it covers
/// up to 16, not 12.
pub(super) fn guard_threads(v2: bool, threads: usize) -> usize {
    if v2 && threads <= 16 { threads.min(12) } else { threads }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_smaller_pool_is_off_unless_asked_and_keeps_the_memory_bounds() {
        for value in [None, Some(""), Some("0"), Some("off"), Some("2")] {
            assert!(!opt_in(value), "{value:?}");
        }
        assert!(opt_in(Some(" On ")) && opt_in(Some("1")));
        assert!(unless_off(None) && unless_off(Some("1")));
        assert!(!unless_off(Some(" 0 ")) && !unless_off(Some("Off")));
        let pool = |ram, threads, v2, own_cores| super::super::dstorage_workers_for(ram, Some(64), threads).min(cap(v2, threads, own_cores));
        for threads in [4, 8, 12, 16, 24, 32] {
            assert_eq!(pool(Some(32), threads, false, false), super::super::dstorage_workers_for(Some(32), Some(64), threads));
            assert_eq!(pool(Some(32), threads, true, true), pool(Some(32), threads, false, false));
        }
        // (vodka's sums: 3 and 2, 4 and 2; 16 GiB of RAM allow 4 in all.)
        assert_eq!(pool(Some(32), 12, true, false), 5);
        assert_eq!(pool(Some(64), 16, true, false), 6);
        assert_eq!(pool(Some(16), 12, true, false), 4);
        assert_eq!(pool(Some(16), 16, true, false), 4);
        assert_eq!(pool(Some(32), 4, true, false), 4);
        assert_eq!(pool(Some(64), 24, true, false), 16);
    }

    #[test]
    fn the_starvation_guard_follows_the_smaller_pool() {
        let guard = |v2, threads| super::super::starvation_guard(None, guard_threads(v2, threads), false, false);
        for v2 in [false, true] {
            assert!(guard(v2, 12));
            assert_eq!(guard(v2, 16), v2);
            assert!(!guard(v2, 17));
        }
    }
}
