//! Our allocations alive by the code that asked for them, sampled
//! (`MUD_HEAP_SITES=1`; diagnostics builds; off by default).
//!
//! The RAM line (`crate::ram`) puts some 3 GB of the process heap down to
//! our small allocations and the title's `XMemAlloc` without saying whose.
//! Here the counting allocator (`crate::copystat`) hands every block made and
//! let go to [`made`] and [`gone`]: one block in each [`SAMPLE`] bytes a
//! thread allocates is sampled, the return addresses above it taken
//! (`RtlCaptureStackBackTrace`, which allocates nothing) and the block kept
//! in a table by its address with its weight (its size, at least
//! [`SAMPLE`]); a sampled block let go takes its weight back. Every ten
//! seconds the sites holding the most are a line of the log ([`line`]),
//! named from the program's symbols.
//!
//! Nothing here allocates on the allocator's path, and with the switch off
//! each block costs one load of a flag.

use std::sync::atomic::{AtomicI64, AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// One block sampled in so many bytes allocated, per thread.
const SAMPLE: i64 = 256 << 10;
/// Sampled blocks alive at most (by address), and how far a lookup goes.
const BLOCKS: usize = 1 << 16;
const PROBE: usize = 16;
/// Sites at most, and the return addresses kept for each.
const SITES: usize = 4096;
const FRAMES: usize = 10;

/// Bit 0: decided; bit 1: on. Read without allocating.
static ON: AtomicU8 = AtomicU8::new(0);

fn on() -> bool {
    let state = ON.load(Relaxed);
    if state & 1 != 0 {
        return state & 2 != 0;
    }
    let decided = 1 | if env_is_one("MUD_HEAP_SITES") { 2 } else { 0 };
    let _ = ON.compare_exchange(0, decided, Relaxed, Relaxed);
    ON.load(Relaxed) & 2 != 0
}

/// `name=1` in the environment, read without allocating.
fn env_is_one(name: &str) -> bool {
    use windows_sys::Win32::System::Environment::GetEnvironmentVariableW;
    let mut wide = [0u16; 64];
    for (to, from) in wide.iter_mut().take(63).zip(name.encode_utf16()) {
        *to = from;
    }
    let mut value = [0u16; 8];
    // SAFETY: a terminated name and a buffer of the size given.
    let n = unsafe { GetEnvironmentVariableW(wide.as_ptr(), value.as_mut_ptr(), value.len() as u32) };
    n == 1 && value[0] == u16::from(b'1')
}

/// Sampled blocks: address (0: free), site + 1, weight.
static BLOCK_AT: [AtomicUsize; BLOCKS] = [const { AtomicUsize::new(0) }; BLOCKS];
static BLOCK_SITE: [AtomicUsize; BLOCKS] = [const { AtomicUsize::new(0) }; BLOCKS];
static BLOCK_WEIGHT: [AtomicU64; BLOCKS] = [const { AtomicU64::new(0) }; BLOCKS];

/// Sites: their hash (0: free), return addresses, live weight, blocks.
static SITE_HASH: [AtomicU64; SITES] = [const { AtomicU64::new(0) }; SITES];
static SITE_FRAMES: [[AtomicUsize; FRAMES]; SITES] = [const { [const { AtomicUsize::new(0) }; FRAMES] }; SITES];
static SITE_LIVE: [AtomicI64; SITES] = [const { AtomicI64::new(0) }; SITES];
static SITE_BLOCKS: [AtomicI64; SITES] = [const { AtomicI64::new(0) }; SITES];
/// Samples that found no room (blocks, sites).
static FULL: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

thread_local! {
    /// Bytes this thread may still allocate before the next sample.
    static LEFT: std::cell::Cell<i64> = const { std::cell::Cell::new(SAMPLE) };
}

fn slot_of(at: usize) -> usize {
    (at.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40) % BLOCKS
}

/// A block of `size` bytes was made at `at` (the counting allocator).
pub(crate) fn made(at: *mut u8, size: usize) {
    if !on() {
        return;
    }
    let Ok(sampled) = LEFT.try_with(|left| {
        let rest = left.get() - size as i64;
        if rest > 0 {
            left.set(rest);
            false
        } else {
            left.set(SAMPLE);
            true
        }
    }) else {
        return;
    };
    if !sampled {
        return;
    }
    let mut frames = [std::ptr::null_mut::<std::ffi::c_void>(); FRAMES];
    // SAFETY: room for as many frames as said; nothing is allocated.
    let got = unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(2, FRAMES as u32, frames.as_mut_ptr(), std::ptr::null_mut())
    } as usize;
    let hash = frames[..got].iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &f| (h ^ f as u64).wrapping_mul(0x100_0000_01b3)) | 1;
    let Some(site) = site_for(hash, &frames[..got]) else {
        FULL[1].fetch_add(1, Relaxed);
        return;
    };
    let weight = (size as u64).max(SAMPLE as u64);
    let start = slot_of(at as usize);
    for k in 0..PROBE {
        let i = (start + k) % BLOCKS;
        if BLOCK_AT[i].compare_exchange(0, at as usize, Relaxed, Relaxed).is_ok() {
            BLOCK_SITE[i].store(site + 1, Relaxed);
            BLOCK_WEIGHT[i].store(weight, Relaxed);
            SITE_LIVE[site].fetch_add(weight as i64, Relaxed);
            SITE_BLOCKS[site].fetch_add(1, Relaxed);
            return;
        }
    }
    FULL[0].fetch_add(1, Relaxed);
}

/// The site of `hash` (made with `frames` if new), if there is room.
fn site_for(hash: u64, frames: &[*mut std::ffi::c_void]) -> Option<usize> {
    let start = (hash as usize) % SITES;
    for k in 0..64 {
        let i = (start + k) % SITES;
        let there = SITE_HASH[i].load(Relaxed);
        if there == hash {
            return Some(i);
        }
        if there == 0 && SITE_HASH[i].compare_exchange(0, hash, Relaxed, Relaxed).is_ok() {
            for (slot, &f) in SITE_FRAMES[i].iter().zip(frames) {
                slot.store(f as usize, Relaxed);
            }
            return Some(i);
        }
    }
    None
}

/// The block at `at` was let go (the counting allocator).
pub(crate) fn gone(at: *mut u8) {
    if ON.load(Relaxed) & 2 == 0 {
        return;
    }
    let start = slot_of(at as usize);
    for k in 0..PROBE {
        let i = (start + k) % BLOCKS;
        if BLOCK_AT[i].load(Relaxed) == at as usize {
            let site = BLOCK_SITE[i].swap(0, Relaxed);
            let weight = BLOCK_WEIGHT[i].swap(0, Relaxed);
            BLOCK_AT[i].store(0, Relaxed);
            if site != 0 {
                SITE_LIVE[site - 1].fetch_sub(weight as i64, Relaxed);
                SITE_BLOCKS[site - 1].fetch_sub(1, Relaxed);
            }
            return;
        }
    }
}

/// Every ten seconds, with the RAM line (`crate::ram`): the sites holding
/// the most, each named by the first of its functions that is not the
/// standard library's (and the one that called it). Nothing while off.
pub(crate) fn line() -> Option<String> {
    if !on() {
        return None;
    }
    let mut sites: Vec<(i64, i64, usize)> = (0..SITES)
        .filter(|&i| SITE_HASH[i].load(Relaxed) != 0)
        .map(|i| (SITE_LIVE[i].load(Relaxed), SITE_BLOCKS[i].load(Relaxed), i))
        .filter(|s| s.0 > 0)
        .collect();
    sites.sort_unstable_by_key(|s| std::cmp::Reverse(s.0));
    let total: i64 = sites.iter().map(|s| s.0).sum();
    let named: Vec<String> = sites
        .iter()
        .take(20)
        .map(|&(live, blocks, i)| {
            let names: Vec<String> = SITE_FRAMES[i]
                .iter()
                .map(|f| f.load(Relaxed))
                .filter(|&f| f != 0)
                .filter_map(crate::timeline::symbol_name)
                .filter(|n| !is_library(n))
                .take(2)
                .collect();
            format!("{:.0} MB in {blocks} sampled: {}", live as f64 / (1 << 20) as f64, names.join(" < "))
        })
        .collect();
    Some(format!(
        "HEAP sites (MUD_HEAP_SITES, one block in each {} KiB sampled): {:.0} MB alive by the samples, {} sites; the most: {}; \
         samples without room: {} blocks, {} sites",
        SAMPLE >> 10,
        total as f64 / (1 << 20) as f64,
        sites.len(),
        named.join("; "),
        FULL[0].load(Relaxed),
        FULL[1].load(Relaxed),
    ))
}

/// Whether a function is the allocator's or the standard library's (passed
/// over to name the code that asked).
fn is_library(name: &str) -> bool {
    let name = name.trim_start_matches('<');
    ["alloc::", "core::", "std::", "hashbrown::", "mudskipper_gpu::copystat", "mudskipper_gpu::bigalloc", "mudskipper_gpu::heapsites", "__rust", "smallvec::"]
        .iter()
        .any(|p| name.starts_with(p))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_standard_library_is_passed_over() {
        assert!(super::is_library("alloc::raw_vec::finish_grow"));
        assert!(super::is_library("<alloc::vec::Vec<u8> as core::clone::Clone>::clone"));
        assert!(super::is_library("hashbrown::raw::RawTable<T>::reserve_rehash"));
        assert!(!super::is_library("mudskipper_gpu::shadow::Shadow::new"));
    }
}
