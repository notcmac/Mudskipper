//! `CMAC_DSTORAGE_ZLIB_RECLAIM` (on unless `0`): while the PC is short of
//! memory the decoded blocks of `inflate_cache` are given back and none is
//! kept: from under 2 GiB of free RAM, or of memory that may still be
//! committed, until both have 3 GiB. They were 192 to 768 MiB by the PC's RAM
//! until the game ended, given back only when an allocation failed.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0
//! `crates/larp-hle/src/modules/dstorage.rs` `Scheduler::ram_pressure`
//! (7d3ebbb) and `crates/larp-gpu/src/heaps.rs` `ram_pressure` (@JamesCicada,
//! its #1675), where it is off; ported 2026-12-22. There the host's look
//! once a second wakes a worker for it. Here a worker looks itself, at most
//! once a second, when it serves a request: the cache grows only then.

use super::inflate_cache::release_decoded;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

const EVERY_MS: u64 = 1000;
const LOW: u64 = 2 << 30;
const ENOUGH: u64 = 3 << 30;

/// The look the in-memory caches obey (one state, so one look empties both).
static STATE: State = State::new();

fn started() -> &'static Option<Instant> {
    static ON: OnceLock<Option<Instant>> = OnceLock::new();
    ON.get_or_init(|| {
        let on = super::topology::unless_off(std::env::var("CMAC_DSTORAGE_ZLIB_RECLAIM").ok().as_deref());
        tracing::info!(on, "dstorage: decoded blocks given back while memory is short (CMAC_DSTORAGE_ZLIB_RECLAIM; vodka 0.9.0, on unless 0)");
        on.then(Instant::now)
    })
}

/// What a short look gives back: the decoded zlib blocks and the loading ahead's warm set
/// (A4, 2026-12-23; nothing more while it is off).
fn release_all() {
    release_decoded();
    super::warm::release();
}

/// The cache's limit for this request: `budget`, or 0 while memory is short.
pub(super) fn limit(budget: usize) -> usize {
    let Some(start) = started() else { return budget };
    // (From 1 on: the first look is at once.)
    STATE.limit(budget, start.elapsed().as_millis() as u64 + EVERY_MS, headroom, release_all)
}

/// Whether the PC is short of memory now, for the loading ahead (A4): the same look and
/// thresholds as [`limit`] (at most once a second; its tick also makes the look happen while
/// the workers are idle). With `CMAC_DSTORAGE_ZLIB_RECLAIM=0` the loading ahead still looks,
/// through a state of its own that releases only its warm set.
pub(super) fn short_now() -> bool {
    static OWN: State = State::new();
    static OWN_START: OnceLock<Instant> = OnceLock::new();
    match started() {
        Some(_) => limit(1) == 0,
        None => {
            let start = OWN_START.get_or_init(Instant::now);
            OWN.limit(1, start.elapsed().as_millis() as u64 + EVERY_MS, headroom, super::warm::release) == 0
        }
    }
}

/// Bytes that may still be committed, and free RAM.
#[cfg(windows)]
fn headroom() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut mem = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: `dwLength` is initialized to the struct size and Windows fills the buffer.
    (unsafe { GlobalMemoryStatusEx(&mut mem) } != 0).then_some((mem.ullAvailPageFile, mem.ullAvailPhys))
}

#[cfg(not(windows))]
fn headroom() -> Option<(u64, u64)> {
    None
}

/// Whether memory is short now; a look that failed changes nothing.
fn short(before: bool, headroom: Option<(u64, u64)>) -> bool {
    let Some((commit, physical)) = headroom else { return before };
    commit.min(physical) < if before { ENOUGH } else { LOW }
}

struct State {
    short: AtomicBool,
    looked: AtomicU64,
}

impl State {
    const fn new() -> Self {
        Self { short: AtomicBool::new(false), looked: AtomicU64::new(0) }
    }

    fn limit(&self, budget: usize, now_ms: u64, headroom: impl FnOnce() -> Option<(u64, u64)>, release: impl FnOnce()) -> usize {
        let looked = self.looked.load(Relaxed);
        if now_ms.saturating_sub(looked) >= EVERY_MS
            && self.looked.compare_exchange(looked, now_ms, Relaxed, Relaxed).is_ok()
        {
            let before = self.short.load(Relaxed);
            let short = short(before, headroom());
            // Nothing is kept from here on, then what is there goes. At every
            // look while it lasts: a block decoded across the first one may
            // have been kept after it.
            self.short.store(short, Relaxed);
            if short {
                release();
            }
            if short != before {
                tracing::info!(short, "dstorage: the PC's memory (CMAC_DSTORAGE_ZLIB_RECLAIM)");
            }
        }
        if self.short.load(Relaxed) { 0 } else { budget }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const GIB: u64 = 1 << 30;

    /// (vodka's `ram_pressure_requires_both_headrooms_to_recover`.)
    #[test]
    fn both_kinds_of_memory_have_to_recover() {
        for sample in [(2 * GIB - 1, 8 * GIB), (8 * GIB, 2 * GIB - 1)] {
            assert!(short(false, Some(sample)));
        }
        assert!(!short(false, Some((2 * GIB, 2 * GIB))));
        assert!(short(true, Some((3 * GIB, 3 * GIB - 1))));
        assert!(!short(true, Some((3 * GIB, 3 * GIB))));
        for before in [false, true] {
            assert_eq!(short(before, None), before);
        }
    }

    #[test]
    fn blocks_go_back_while_memory_is_short_and_are_kept_again_after() {
        let state = State::new();
        let released = Cell::new(0);
        let look = |now, free: u64| state.limit(7, now, || Some((free, free)), || released.set(released.get() + 1));
        assert_eq!((look(1000, 8 * GIB), released.get()), (7, 0));
        // Within the second nobody looks.
        assert_eq!((look(1500, GIB), released.get()), (7, 0));
        assert_eq!((look(2000, GIB), released.get()), (0, 1));
        assert_eq!((look(2500, 8 * GIB), released.get()), (0, 1));
        assert_eq!((look(3000, 5 * GIB / 2), released.get()), (0, 2));
        assert_eq!((look(4000, 3 * GIB), released.get()), (7, 2));
        assert_eq!((look(5000, 5 * GIB / 2), released.get()), (7, 2));
    }
}
