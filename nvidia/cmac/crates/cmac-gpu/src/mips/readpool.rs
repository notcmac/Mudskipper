//! The memory a streamed texture's read lands in, kept for later reads instead of being made
//! and zeroed for each.
//!
//! Ported 2026-12-22 from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit
//! 82a3657, GPL-3.0-or-later), `crates/larp-gpu/src/mips.rs`: `class_of`, `Pool`, `trim_idle`
//! and `Memory::for_read` (`LARP_MIPS_READ_POOL`, on there), with their tests.
//! `CMAC_MIPS_READ_POOL` here, on unless `0`; off, every read's memory is made (zeroed) and
//! freed as before.
//!
//! A read of up to 128 MiB made a fresh zeroed allocation, which goes back to Windows at its
//! end: every page of it is faulted in again at the next one, on the storage threads while the
//! title streams.
//!
//! **What would make a kept block wrong, and where it is settled.** A block holds an earlier
//! read's bytes. They are never seen:
//!
//! - A buffer is read only once every byte of it has landed from requests that did not fail
//!   (`super::landed`: `covered` against its size, `failed`).
//! - A request that lands writes all of its destination: the bytes it brings, and zeros for the
//!   rest of it (`cmac-hle` `dstorage.rs` `into_destination`, `zero_rest`; before this file the
//!   rest was zero because the memory was new). That part is not behind the switch: with new
//!   memory it writes zeros over zeros.
//! - A block comes back only when the last reference to it goes ([`super::Memory`]'s `Drop`):
//!   the buffer's in the map and one of every request that names memory in it. So no request
//!   still writes a block that is handed out again, and none names it.
//!
//! What is kept: 128 MiB at most in all; blocks nobody took for a minute are freed, but for one
//! of each class up to 1 MiB ([`trim_idle`], from the housekeeping of `crate::host`).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::Memory;

/// The alignment of a block.
const ALIGN: usize = 64;
/// The smallest class: 4 KiB.
const MIN_SHIFT: u32 = 12;
/// The classes, by powers of two from 4 KiB to [`MOST`]; a larger read has memory of its own.
const CLASSES: usize = 16;
/// The most bytes kept for later reads.
const MOST: usize = 128 << 20;
/// How long a block stays without a taker.
const IDLE: Duration = Duration::from_secs(60);

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::on(&ON, "CMAC_MIPS_READ_POOL", "the memory of streamed textures' reads is kept for later reads")
}

/// The class of a read of `len` bytes and its block's size; none past [`MOST`].
fn class_of(len: usize) -> Option<(usize, usize)> {
    if len > MOST {
        return None;
    }
    let cap = len.max(1).checked_next_power_of_two()?.max(1 << MIN_SHIFT);
    if cap > MOST {
        return None;
    }
    let class = (cap.trailing_zeros() - MIN_SHIFT) as usize;
    (class < CLASSES).then_some((class, cap))
}

/// Idle blocks by class, in the order they came back, and their bytes.
struct Pool {
    free: [VecDeque<(usize, Instant)>; CLASSES],
    bytes: usize,
}

impl Pool {
    const fn new() -> Pool {
        Pool { free: [const { VecDeque::new() }; CLASSES], bytes: 0 }
    }

    /// The block of `class` that came back last.
    fn take(&mut self, class: usize, cap: usize) -> Option<usize> {
        let (at, _) = self.free.get_mut(class)?.pop_back()?;
        self.bytes -= cap;
        Some(at)
    }

    /// Keeps the block at `at`; false (the caller frees it) where [`MOST`] would be passed.
    fn give(&mut self, class: usize, cap: usize, at: usize, now: Instant) -> bool {
        if self.bytes + cap > MOST {
            return false;
        }
        let Some(free) = self.free.get_mut(class) else { return false };
        free.push_back((at, now));
        self.bytes += cap;
        true
    }

    /// The blocks nobody took for `ttl`, taken out: all of them over 1 MiB, all but one of a
    /// class up to that.
    fn expired(&mut self, now: Instant, ttl: Duration) -> Vec<(usize, usize)> {
        let mut expired = Vec::new();
        for (class, free) in self.free.iter_mut().enumerate() {
            let cap = 1usize << (MIN_SHIFT as usize + class);
            let least = usize::from(cap <= 1 << 20);
            while free.len() > least && free.front().is_some_and(|(_, at)| now.saturating_duration_since(*at) >= ttl) {
                let Some((at, _)) = free.pop_front() else { break };
                self.bytes -= cap;
                expired.push((at, cap));
            }
        }
        expired
    }
}

static POOL: Mutex<Pool> = Mutex::new(Pool::new());
/// Reads given a kept block, and reads whose block was made.
static TAKEN: AtomicU64 = AtomicU64::new(0);
static MADE: AtomicU64 = AtomicU64::new(0);

fn pool() -> std::sync::MutexGuard<'static, Pool> {
    POOL.lock().unwrap_or_else(|e| e.into_inner())
}

fn layout(cap: usize) -> std::alloc::Layout {
    std::alloc::Layout::from_size_align(cap, ALIGN).expect("a class's layout")
}

/// Memory for a read of `len` bytes (not 0): a kept block, a new one of its class, or, with the
/// switch off or past [`MOST`], zeroed memory of its own. Called with no lock of `super`'s.
pub(super) fn memory(len: usize) -> Arc<Memory> {
    let Some((class, cap)) = class_of(len).filter(|_| on()) else {
        return Memory::zeroed(len);
    };
    let kept = pool().take(class, cap);
    let at = match kept {
        Some(at) => {
            TAKEN.fetch_add(1, Relaxed);
            at as *mut u8
        }
        None => {
            MADE.fetch_add(1, Relaxed);
            // SAFETY: a layout of a size over 0.
            let at = unsafe { std::alloc::alloc_zeroed(layout(cap)) };
            if at.is_null() {
                std::alloc::handle_alloc_error(layout(cap));
            }
            at
        }
    };
    let n = TAKEN.load(Relaxed) + MADE.load(Relaxed);
    if n >= 1024 && n.is_power_of_two() {
        tracing::debug!(
            taken = TAKEN.load(Relaxed),
            made = MADE.load(Relaxed),
            kept_mb = pool().bytes >> 20,
            "mips: reads given kept memory (said at powers of two)"
        );
    }
    Arc::new(Memory { at, len, pooled: true })
}

/// The block at `at`, made here for a read of `len` bytes, that nothing names any more: kept
/// for a later read, or freed.
pub(super) fn give_back(at: *mut u8, len: usize) {
    let Some((class, cap)) = class_of(len) else {
        return;
    };
    if !pool().give(class, cap, at as usize, Instant::now()) {
        // SAFETY: `memory` made it with this layout, and nothing names it.
        unsafe { std::alloc::dealloc(at, layout(cap)) };
    }
}

/// Frees the blocks nobody took for a minute.
pub(crate) fn trim_idle() {
    free_idle(IDLE);
}

/// Frees every idle block (but one of a small class): memory was refused
/// (`crate::cardmem::commit`).
pub(crate) fn empty() {
    free_idle(Duration::ZERO);
}

fn free_idle(ttl: Duration) {
    if !on() {
        return;
    }
    let expired = pool().expired(Instant::now(), ttl);
    for (at, cap) in expired {
        // SAFETY: `memory` made it with this layout; it was idle in the pool.
        unsafe { std::alloc::dealloc(at as *mut u8, layout(cap)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_class_holds_its_reads_and_no_read_past_the_most_has_one() {
        assert_eq!(class_of(1), Some((0, 4096)));
        assert_eq!(class_of(4096), Some((0, 4096)));
        assert_eq!(class_of(4097), Some((1, 8192)));
        assert_eq!(class_of(MOST), Some((CLASSES - 1, MOST)));
        assert_eq!(class_of(MOST + 1), None);
    }

    #[test]
    fn idle_blocks_go_and_a_small_class_keeps_its_newest() {
        let mut pool = Pool::new();
        let start = Instant::now();
        let ttl = Duration::from_secs(60);
        let (small, small_cap) = class_of(4096).unwrap();
        let (big, big_cap) = class_of(4 << 20).unwrap();
        assert!(pool.give(small, small_cap, 1, start));
        assert!(pool.give(small, small_cap, 2, start));
        assert!(pool.give(big, big_cap, 99, start));
        assert!(pool.expired(start + ttl - Duration::from_millis(1), ttl).is_empty());
        assert_eq!(pool.expired(start + ttl, ttl), [(1, small_cap), (99, big_cap)]);
        assert_eq!(pool.bytes, small_cap);
        assert_eq!(pool.take(small, small_cap), Some(2));
        assert_eq!(pool.take(big, big_cap), None);
        assert_eq!(pool.bytes, 0);
    }

    #[test]
    fn no_more_than_the_most_is_kept() {
        let mut pool = Pool::new();
        let now = Instant::now();
        let (class, cap) = class_of(MOST / 2).unwrap();
        assert!(pool.give(class, cap, 1, now));
        assert!(pool.give(class, cap, 2, now));
        assert!(!pool.give(0, 4096, 3, now));
        assert_eq!(pool.take(class, cap), Some(2));
        assert!(pool.give(0, 4096, 3, now));
    }
}
