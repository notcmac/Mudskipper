//! **sc-everything-10 (2026-12-26): the colour ramp's CPU samples.** The title's colour ramp
//! sampler (`tex_colour_ramp_sample_cpu_q`) asks the app's `mips::ramp_address` for its texture's
//! address on every sample. For a loaded handle that is one lock of the mip layer
//! (`crate::mips::is_loaded`) and one read lock of the app's map of plain images (`RAMP_IMAGES`),
//! each sample [read in code].
//!
//! Step 1, the counter: with `CMAC_AMD_W0_COUNTERS` on an AMD card, the samples and the cache's
//! hits are counted and said once a minute as fields on the session watch's flicker line,
//! `; colour ramp: samples/frame S, cache hits H, generation G` (plus the black-box meta
//! `amd.ramp_samples`, the same text). The lane's codes 817-824 are all used (p17-a1, p15-a1), so
//! this is a meta, not an event.
//!
//! Step 2, the cache, behind `CMAC_AMD_RAMP_FAST` (AMD cards only, off by default): a
//! thread-local one-entry cache, handle -> the plain image's address, kept with the global
//! [`generation`] read before the miss path's `is_loaded`. A hit needs the same handle and the
//! same generation. The generation is bumped wherever a handle stops being loaded
//! (`crate::mips` `free`, the only place a record goes) and wherever the app drops a plain image
//! (its `release`, which removes the entry only while the handle is loaded, so an entry can be
//! stale [read in code]). The miss path keeps `is_loaded`, so a hit gives the pointer the map
//! would give: the same pointer, the same picture.
//!
//! Off (both switches unset, or any card not AMD's): no counter writes, no generation bump, no
//! thread-local is touched, and `ramp_address` runs as before.

use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use super::super::{Switch, w0};

/// The cache's switch.
pub const SWITCH: &str = "CMAC_AMD_RAMP_FAST";

static FAST: Switch = Switch::new(SWITCH);

/// Bumped wherever a handle stops being loaded or a ramp image is dropped (only while
/// [`SWITCH`] is asked); starts at 1, so a cache entry of 0 never matches.
static GENERATION: AtomicU64 = AtomicU64::new(1);

static SAMPLES: w0::Counter = w0::Counter::new();
static HITS: w0::Counter = w0::Counter::new();

thread_local! {
    /// The last answer on this thread: (handle, address, generation). Generation 0: none.
    static LAST: Cell<(u64, u64, u64)> = const { Cell::new((0, 0, 0)) };
}

/// Whether the cache is on: [`SWITCH`] on an AMD card.
#[inline]
pub fn fast() -> bool {
    FAST.on()
}

/// The generation now (read it before the miss path's `is_loaded`).
#[inline]
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// A handle stopped being loaded, or the app dropped a ramp image: every cached answer is old.
/// Only while [`SWITCH`] is asked (read once, any card), so off nothing is written; the cache
/// itself is filled only while it is on, which needs it asked.
#[inline]
pub fn bump() {
    if FAST.asked() {
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }
}

/// Every sample of the ramp (counted while [`w0::on`]).
#[inline]
pub fn sampled() {
    SAMPLES.add(1);
}

/// The cached address of `handle`, when the cache is on, this thread's last answer is for it, and
/// no handle stopped being loaded since (`now`: [`generation`]).
#[inline]
pub fn hit(handle: u64, now: u64) -> Option<u64> {
    let found = lookup(LAST.get(), handle, now)?;
    HITS.add(1);
    Some(found)
}

/// Keeps `address` as `handle`'s answer on this thread, with the generation read before the
/// miss path's `is_loaded` (`then`).
#[inline]
pub fn remember(handle: u64, address: u64, then: u64) {
    LAST.set((handle, address, then));
}

/// Pure: the cache entry's answer for `handle` at generation `now`.
const fn lookup(entry: (u64, u64, u64), handle: u64, now: u64) -> Option<u64> {
    let (h, address, then) = entry;
    if then != 0 && then == now && h == handle && address != 0 { Some(address) } else { None }
}

/// The frames at the last line.
static LAST_FRAMES: Mutex<Option<u64>> = Mutex::new(None);

/// The fields for the flicker line, from the minute's samples, hits and frames.
fn fields(samples: u64, hits: u64, frames: u64, generation: u64, fast: bool) -> String {
    let per = if frames == 0 { samples as f64 } else { samples as f64 / frames as f64 };
    format!(
        "; colour ramp: samples/frame {per:.1}, cache hits {hits}, generation {generation} ({}{})",
        w0::SWITCH,
        if fast { ", CMAC_AMD_RAMP_FAST on" } else { "" }
    )
}

/// The flicker line's minute ([`super::minute_if`], already only while [`w0::on`]).
pub(super) fn minute(line: &mut String) {
    let frames_now = crate::frame::current();
    let frames = {
        let mut last = LAST_FRAMES.lock().unwrap_or_else(|e| e.into_inner());
        let before = last.replace(frames_now).unwrap_or(0);
        frames_now.saturating_sub(before)
    };
    let (samples, hits, generation, fast) = (SAMPLES.take(), HITS.take(), GENERATION.load(Ordering::Relaxed), fast());
    let text = fields(samples, hits, frames, generation, fast);
    mudskipper_blackbox::set_meta("amd.ramp_samples", text.trim_start_matches("; "));
    super::super::event(super::EV_RAMP_SAMPLES, u16::from(fast), [samples, hits, frames, generation]);
    line.push_str(&text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_nothing_is_cached_counted_or_bumped() {
        for amd in [false, true] {
            super::super::super::test_card(amd, || {
                // Neither switch is set in tests.
                assert!(!fast());
                assert!(!w0::on());
                let g = generation();
                bump();
                assert_eq!(generation(), g, "off: no generation write");
                sampled();
                assert_eq!(SAMPLES.get(), 0, "off: no sample counted");
                // The app's path only remembers while fast(); unremembered, nothing hits.
                assert_eq!(hit(0x1234, g), None);
                assert_eq!(HITS.get(), 0);
                assert_eq!(LAST.get(), (0, 0, 0), "off: the thread-local is untouched");
            });
        }
    }

    #[test]
    fn a_hit_needs_the_same_handle_and_generation() {
        assert_eq!(lookup((7, 0x1000, 5), 7, 5), Some(0x1000));
        assert_eq!(lookup((7, 0x1000, 5), 8, 5), None, "another handle");
        assert_eq!(lookup((7, 0x1000, 5), 7, 6), None, "a handle stopped being loaded since");
        assert_eq!(lookup((0, 0, 0), 0, 0), None, "the empty entry never answers");
        assert_eq!(lookup((7, 0, 5), 7, 5), None, "no address kept");
    }

    #[test]
    fn remember_then_hit_returns_the_same_pointer() {
        let g = generation();
        remember(0x55, 0xABC0, g);
        assert_eq!(hit(0x55, g), Some(0xABC0));
        assert_eq!(hit(0x55, g + 1), None);
        LAST.set((0, 0, 0));
    }

    #[test]
    fn the_fields_say_samples_a_frame() {
        let f = fields(600, 590, 2, 9, true);
        assert_eq!(f, "; colour ramp: samples/frame 300.0, cache hits 590, generation 9 (CMAC_AMD_W0_COUNTERS, CMAC_AMD_RAMP_FAST on)");
        assert!(fields(3, 0, 0, 1, false).starts_with("; colour ramp: samples/frame 3.0, cache hits 0, generation 1 (CMAC_AMD_W0_COUNTERS)"));
    }
}
