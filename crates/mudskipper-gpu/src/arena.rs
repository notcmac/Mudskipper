//! The streaming arena of the layer's pager (`MUD_PAGER`,
//! `mudskipper_hle::pager`): where it lies and which of its 64 KiB pages are
//! committed, answered with no lock, and what the write watch costs there.
//!
//! With the switch the title's streamed memory is one reservation of
//! ordinary title memory whose pages the pager commits at a hand-out and
//! decommits at a release. Whether a texture's memory is there
//! (`crate::texture::mapped_bytes`) was asked of the kernel a 64 KiB block at
//! a time; for the arena the pager's own record answers ([`committed_bytes`]).
//! Unset, nothing is opened here and every answer is "not the arena" after
//! one load.
//!
//! **Guarded, not write-watched** ([`guard`]). The title's page pool was view
//! memory, which the kernel's write watch cannot see: `crate::watch` guarded
//! it (read-only after a copy, a title write faults once and is noted, the
//! runtime tells its own writes) and never asked the kernel about it. The
//! arena is reserved without the write watch and is guarded the same way:
//! asked as a write-watched reservation it cost some 57,000 kernel askings and
//! 300 ms a second (recording 2026-12-06 13:55), most of them the reset of
//! pages DirectStorage had just written, which the runtime tells anyway.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed, Ordering::Release, Ordering::Acquire};

/// The pager's page.
const PAGE: usize = 64 << 10;

/// The RAM copies of streamed pages let go (`MUD_TEX_RAM_RELEASE`).
pub mod release;

/// The arena's start and length (0: none).
static BASE: AtomicUsize = AtomicUsize::new(0);
static LEN: AtomicUsize = AtomicUsize::new(0);
/// A bit per page of the arena: committed.
static BITS: OnceLock<Box<[AtomicU64]>> = OnceLock::new();
/// The arena is guarded, not write-watched ([`guard`]).
static GUARDED: AtomicBool = AtomicBool::new(false);

/// The arena is `[base, base + len)` (whole pages). Once per process; a
/// second call is refused (false).
pub fn open(base: usize, len: usize) -> bool {
    let pages = len / PAGE;
    if BITS.set((0..pages.div_ceil(64)).map(|_| AtomicU64::new(0)).collect()).is_err() {
        return false;
    }
    BASE.store(base, Relaxed);
    LEN.store(pages * PAGE, Release);
    true
}

/// The arena was reserved without the write watch: `crate::watch` guards it
/// as view memory and never asks the kernel about it. Call right after
/// [`open`].
pub fn guard() {
    GUARDED.store(true, Release);
}

/// Whether `[at, at + len)` meets a guarded arena (false with none, after
/// one load): the kernel is not asked about it.
#[inline]
pub(crate) fn guarded_meets(at: usize, len: usize) -> bool {
    meets(at, len) && GUARDED.load(Acquire)
}

/// Whether `[at, at + len)` lies wholly in a guarded arena (false with none,
/// after one load): view memory as far as the guards go.
#[inline]
pub(crate) fn guarded_within(at: usize, len: usize) -> bool {
    let size = LEN.load(Relaxed);
    if size == 0 {
        return false;
    }
    let base = BASE.load(Relaxed);
    at >= base && at.saturating_add(len) <= base + size && GUARDED.load(Acquire)
}

/// The guards' work in the arena since the last look: blocks made read-only,
/// blocks a write of the title's opened (a fault).
static GUARDS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// `n` blocks from `at` were made read-only (counted if in the arena).
#[inline]
pub(crate) fn guarded(at: usize, n: usize) {
    if meets(at, n.max(1) * PAGE) {
        GUARDS[0].fetch_add(n as u64, Relaxed);
    }
}

/// A fault opened a block at `at` (counted if in the arena).
#[inline]
pub(crate) fn faulted(at: usize) {
    if meets(at, 1) {
        GUARDS[1].fetch_add(1, Relaxed);
    }
}

/// The guards' work in the arena since the last call: blocks made read-only,
/// faults that opened one (for the pager's line).
pub fn guards_taken() -> [u64; 2] {
    std::array::from_fn(|i| GUARDS[i].swap(0, Relaxed))
}

/// The arena as `(base, len)`, if one is open.
pub fn range() -> Option<(usize, usize)> {
    let len = LEN.load(Acquire);
    (len != 0).then(|| (BASE.load(Relaxed), len))
}

/// Whether `[at, at + len)` meets the arena (false with none, after one load).
#[inline]
pub fn meets(at: usize, len: usize) -> bool {
    let size = LEN.load(Relaxed);
    if size == 0 {
        return false;
    }
    let base = BASE.load(Relaxed);
    at < base + size && base < at.saturating_add(len.max(1))
}

/// The pages of `[at, at + len)` (in the arena) are now committed or not.
/// Told by the pager: after the commit, before the decommit.
pub fn set(at: usize, len: usize, committed: bool) {
    // Memory given back: the card cache keeps its textures' copies
    // (`MUD_PAGER_CARD_CACHE`; one load without it).
    if !committed {
        crate::cardcache::released(at, len);
    }
    let (Some((base, size)), Some(bits)) = (range(), BITS.get()) else { return };
    if len == 0 || at < base || at + len > base + size {
        return;
    }
    let (first, last) = ((at - base) / PAGE, (at - base + len).div_ceil(PAGE));
    for page in first..last {
        let (word, bit) = (page / 64, 1u64 << (page % 64));
        if committed {
            bits[word].fetch_or(bit, Relaxed);
        } else {
            bits[word].fetch_and(!bit, Relaxed);
        }
    }
    // The title's page map, the arena being its page windows
    // (`MUD_TEX_FOLLOW_TITLE`; one load without it).
    crate::resource::follow::pages_copied(at as u64, len as u64, committed);
    // No page of it is let go any more (`MUD_TEX_RAM_RELEASE`; one load
    // without it).
    release::committed_changed(at, len);
}

/// How many bytes of `[at, at + len)` lie on committed pages, if the range
/// lies wholly in the arena; None otherwise (a question for the kernel).
pub fn committed_bytes(at: usize, len: usize) -> Option<u64> {
    let size = LEN.load(Relaxed);
    if size == 0 || len == 0 {
        return None;
    }
    let base = BASE.load(Relaxed);
    let end = at.checked_add(len)?;
    if at < base || end > base + size {
        return None;
    }
    let bits = BITS.get()?;
    let mut there = 0u64;
    let mut page = (at - base) / PAGE;
    while base + page * PAGE < end {
        let (lo, hi) = ((base + page * PAGE).max(at), (base + (page + 1) * PAGE).min(end));
        if bits[page / 64].load(Relaxed) >> (page % 64) & 1 != 0 {
            there += (hi - lo) as u64;
        }
        page += 1;
    }
    Some(there)
}

/// The write watch's askings that met the arena since the last look:
/// askings, nanoseconds in them, pages they named written.
static WATCH: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// An asking of the write watch over the arena took `ns` and named `pages`.
pub(crate) fn watch_asked(ns: u64, pages: u64) {
    WATCH[0].fetch_add(1, Relaxed);
    WATCH[1].fetch_add(ns, Relaxed);
    WATCH[2].fetch_add(pages, Relaxed);
}

/// The write watch's askings over the arena since the last call: askings,
/// nanoseconds, pages named (for the pager's line).
pub fn watch_taken() -> [u64; 3] {
    std::array::from_fn(|i| WATCH[i].swap(0, Relaxed))
}

#[cfg(test)]
mod tests {
    #[test]
    fn committed_pages_answer_by_64k_and_outside_is_none() {
        // High in the address space, where no test's memory lies: the arena
        // is the process's, and guarded from here on.
        let base = 0x7E00_0000_0000usize;
        assert!(super::open(base, 16 * super::PAGE + 5));
        assert!(!super::open(base, 16 * super::PAGE));
        assert_eq!(super::range(), Some((base, 16 * super::PAGE)));
        assert!(super::meets(base + 3, 1) && !super::meets(base - 2, 2) && super::meets(base - 2, 3));
        assert_eq!(super::committed_bytes(base, 2 * super::PAGE), Some(0));
        super::set(base + super::PAGE, super::PAGE, true);
        assert_eq!(super::committed_bytes(base + super::PAGE / 2, 2 * super::PAGE), Some(super::PAGE as u64));
        assert_eq!(super::committed_bytes(base + super::PAGE + 10, 20), Some(20));
        super::set(base + super::PAGE, super::PAGE, false);
        assert_eq!(super::committed_bytes(base + super::PAGE, 1), Some(0));
        assert_eq!(super::committed_bytes(base + 15 * super::PAGE, 2 * super::PAGE), None);
        assert_eq!(super::committed_bytes(base - 1, 2), None);
        assert!(!super::guarded_meets(base, 1) && !super::guarded_within(base, 1));
        super::guard();
        assert!(super::guarded_meets(base - 2, 3) && !super::guarded_within(base - 2, 3));
        assert!(super::guarded_within(base, 16 * super::PAGE) && !super::guarded_within(base, 16 * super::PAGE + 1));
        super::guarded(base, 2);
        super::guarded(base - 4 * super::PAGE, 2);
        super::faulted(base + 7);
        super::faulted(base - 1);
        assert_eq!(super::guards_taken(), [2, 1]);
        assert_eq!(super::guards_taken(), [0, 0]);
        super::watch_asked(5, 2);
        assert_eq!(super::watch_taken(), [1, 5, 2]);
        assert_eq!(super::watch_taken(), [0, 0, 0]);
    }
}
