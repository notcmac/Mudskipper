//! Host lists' command allocators held only while a list may record or run
//! (`MUD_ALLOCATOR_POOL=<n>`: 256 by default since 2026-12-10; `0`: off, every
//! host list keeps its allocator). Measured in M7 against M8 (release, RT off,
//! standing, 150 s, with the allocators given back at a landing): 2,773
//! allocators against 889; the PC's memory the card uses 6,473 MB against
//! 4,367; the private commit less the card's memory 21.4 GB against 17.4.
//!
//! Every title list keeps a host list, and a host list kept its allocator
//! for good: one for each of the title's lists, waiting between its
//! submission and its next reset with the allocator of its last recording,
//! whose command memory (in the PC's memory the card reads, at least 1 MB
//! after a first recording, more as recordings grow, kept through resets:
//! `tests/allocator_memory.rs`) stays. In the run of 2026-12-10 (M4) 2,926
//! host lists were alive with an allocator each: at least 2,926 MB.
//!
//! Here a host list a title list is handed at its submission
//! (`crate::list::detach`: closed, run nothing since its reset) gives its
//! allocator back ([`give`], reset at once: nothing of it runs or will run),
//! and takes one at the title's next reset ([`take`], or a new one). A title
//! list submitted again without a reset in between has nothing recorded on
//! its host list then: it is left out of the submission
//! (`crate::list::detach`), as the empty host list it ran before would have
//! done nothing. At most `n` allocators wait in the pool, by list type; past
//! that they go (the driver keeps their memory for the allocators made
//! after: `tests/allocator_memory.rs`).

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{D3D12_COMMAND_LIST_TYPE, ID3D12CommandAllocator};

/// How many allocators wait in the pool at most (`MUD_ALLOCATOR_POOL=<n>`,
/// n > 0; unset: 256; 0: off, every host list keeps its allocator).
pub(crate) fn cap() -> Option<usize> {
    static CAP: OnceLock<Option<usize>> = OnceLock::new();
    *CAP.get_or_init(|| {
        let n = cap_of(std::env::var("MUD_ALLOCATOR_POOL").ok().as_deref())?;
        tracing::info!(n, "host lists' allocators held only while a list records or runs, at most this many waiting (MUD_ALLOCATOR_POOL)");
        Some(n)
    })
}

/// [`cap`] for the variable's text.
fn cap_of(value: Option<&str>) -> Option<usize> {
    match value {
        Some(v) => v.trim().parse::<usize>().ok().filter(|&n| n > 0),
        None => Some(256),
    }
}

/// The allocators waiting, with their list type.
static POOL: Mutex<Vec<(D3D12_COMMAND_LIST_TYPE, ID3D12CommandAllocator)>> = Mutex::new(Vec::new());

/// Since the start: allocators given back, taken from the pool, made new
/// for want of one there, let go past the cap; and now: host lists without
/// an allocator.
pub(crate) static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// An allocator of `kind` from the pool, if one waits.
pub(crate) fn take(kind: D3D12_COMMAND_LIST_TYPE) -> Option<ID3D12CommandAllocator> {
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    let at = pool.iter().rposition(|(k, _)| *k == kind)?;
    COUNTS[1].fetch_add(1, Relaxed);
    Some(pool.swap_remove(at).1)
}

/// A new allocator was made for want of one in the pool.
pub(crate) fn made() {
    COUNTS[2].fetch_add(1, Relaxed);
}

/// `allocator`, of `kind`, back to the pool (reset now), or let go past the
/// cap.
///
/// # Safety
/// No list recorded on it runs on the card or will be sent to it.
pub(crate) unsafe fn give(kind: D3D12_COMMAND_LIST_TYPE, allocator: ID3D12CommandAllocator) {
    COUNTS[0].fetch_add(1, Relaxed);
    // SAFETY: the caller's.
    if unsafe { allocator.Reset() }.is_err() {
        return;
    }
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if pool.len() < cap().unwrap_or(0) {
        pool.push((kind, allocator));
    } else {
        COUNTS[3].fetch_add(1, Relaxed);
    }
}

/// For the line of RAM by owner (`crate::ram`): allocators waiting now;
/// given back, taken, made new and let go since the start; host lists
/// without an allocator now.
pub(crate) fn counts() -> [u64; 6] {
    let waiting = POOL.lock().unwrap_or_else(|e| e.into_inner()).len() as u64;
    [waiting, COUNTS[0].load(Relaxed), COUNTS[1].load(Relaxed), COUNTS[2].load(Relaxed), COUNTS[3].load(Relaxed), COUNTS[4].load(Relaxed)]
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_pool_holds_256_unless_told_otherwise() {
        assert_eq!(super::cap_of(None), Some(256));
        assert_eq!(super::cap_of(Some("0")), None);
        assert_eq!(super::cap_of(Some("x")), None);
        assert_eq!(super::cap_of(Some(" 256 ")), Some(256));
    }
}
