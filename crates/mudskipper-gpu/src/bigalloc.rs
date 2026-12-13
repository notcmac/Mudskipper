//! Big blocks of the process's allocator straight from the system's virtual
//! memory, outside the process heap's lock (`MUD_BIG_DIRECT`, on; `0`: all
//! through the heap, as before).
//!
//! The heap makes a block of a megabyte or more with a call for virtual
//! memory of its own, and makes it under its one lock: every other
//! allocation of every thread waits meanwhile. While an area streams in the
//! DirectStorage workers' buffers and the translating threads' maps of a
//! list's table entries grow by such blocks, and the translating threads
//! waited for the heap's lock 4-5 % of their wall time, 11 % of the time they
//! held a list (profile of play-20261127-160853, 22:10:16-21: RtlAllocateHeap
//! and RtlFreeHeap in RtlEnterCriticalSection, NtAllocateVirtualMemory under
//! it). A block of [`BIG`] bytes or more is now asked of the system by the
//! thread itself, without that lock; the system gives it zeroed.
//!
//! Whether a block is one of these follows from its layout alone (size and
//! alignment), which its release and its reallocation are given again; the
//! switch is read once, at the first allocation, without allocating.
//!
//! The smaller blocks (and the big ones with `MUD_BIG_DIRECT=0`) go to
//! mimalloc v3 (Microsoft, MIT; the `mimalloc` crate) since 2026-12-13, as in
//! vodka (`apps/larp/src/main.rs`, GPL-3.0-or-later) and our
//! NVIDIA tree: its per-thread heaps take no process-wide lock, where the
//! system heap made every allocating thread wait for its one lock (the 4-5 %
//! above were waits for that lock by blocks of every size). With vodka's tuning
//! (from MiniXS 179d80e, its #553): freed pages given back
//! after 200 ms (mimalloc's default 1000) and a page's memory committed as it
//! is first used (`MUD_MIMALLOC_TUNE=0`: mimalloc's own defaults; a
//! `MIMALLOC_*` variable still wins). `MUD_MIMALLOC=0` keeps the system heap;
//! a build without the `mimalloc` feature has only the system heap. Read with
//! the other switches at the first allocation, before any block is made, so
//! every block goes back to the allocator it came from. Only Rust's blocks
//! (ours and the title's `XMemAlloc`, which takes them) change allocator: the
//! C and C++ runtimes' `malloc`, D3D12 and the driver keep the system heaps.

use std::alloc::{GlobalAlloc, Layout, System};

/// Blocks of this many bytes and more are asked of the system directly.
pub(crate) const BIG: usize = 1 << 20;
/// The system's granularity: alignments up to it are met.
const GRANULE: usize = 64 << 10;

/// Bit 0: decided; bit 1: blocks asked directly; bit 2: kept for reuse
/// ([`kept`]); bit 3: counted (`MUD_RAM_HEAPS=1`); bit 4: the other blocks
/// from mimalloc ([`MIMALLOC`]). Decided once, at the first allocation.
static ON: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// [`ON`]'s bit for mimalloc.
const MIMALLOC: u8 = 16;

fn state() -> u8 {
    use std::sync::atomic::Ordering::Relaxed;
    let state = ON.load(Relaxed);
    if state & 1 != 0 {
        return state;
    }
    let mut decided = 1;
    if !switched_off("MUD_BIG_DIRECT") {
        decided |= 2;
        if !switched_off("MUD_BIG_KEEP") {
            decided |= 4;
        }
    }
    if switched_one("MUD_RAM_HEAPS") {
        decided |= 8;
    }
    if cfg!(feature = "mimalloc") && !switched_off("MUD_MIMALLOC") {
        decided |= MIMALLOC;
        // Before this thread's (or any thread's) first block from it: every
        // thread that decides tunes before it publishes its decision.
        if !switched_off("MUD_MIMALLOC_TUNE") {
            tune_mimalloc();
        }
    }
    // The first reader decides; every later call sees that.
    let _ = ON.compare_exchange(0, decided, Relaxed, Relaxed);
    ON.load(Relaxed)
}

fn on() -> bool {
    state() & 2 != 0
}

/// Whether Rust's blocks under [`BIG`] come from mimalloc (`MUD_MIMALLOC`,
/// on in builds with the `mimalloc` feature; `0`: the system heap).
pub(crate) fn mimalloc_on() -> bool {
    state() & MIMALLOC != 0
}

/// mimalloc's functions the `mimalloc` crate does not re-export without its
/// `extended` feature (all in the library it links).
#[cfg(feature = "mimalloc")]
mod mi {
    /// `mi_subproc_id_t`.
    #[repr(C)]
    pub(super) struct Subproc(*mut std::ffi::c_void);

    /// `mi_stats_t` of `mimalloc-stats.h` (`MI_STAT_VERSION` 5, mimalloc v3
    /// as libmimalloc-sys 0.1.49 bundles it): its size and version, then 173
    /// counts of three `int64_t` (total, peak, current) and 25 counters of
    /// one, as `i64`s. `mi_subproc_stats_get_exclusive` copies nothing
    /// unless both match (`tests::mimalloc_stats_are_read`).
    #[repr(C)]
    pub(super) struct Stats {
        pub(super) size: usize,
        pub(super) version: usize,
        pub(super) fields: [i64; 173 * 3 + 25],
    }
    pub(super) const STAT_VERSION: usize = 5;
    /// `reserved.current` and `committed.current` among [`Stats::fields`]
    /// (after `pages`, then `reserved`, then `committed`, three each).
    pub(super) const RESERVED: usize = 3 + 2;
    pub(super) const COMMITTED: usize = 6 + 2;
    /// `mi_option_e` of mimalloc v3 (libmimalloc-sys 0.1.49, checked
    /// against its `mimalloc.h`; v2 has no `page_commit_on_demand`):
    /// recheck both when bumping it.
    pub(super) const OPTION_PURGE_DELAY: i32 = 15;
    pub(super) const OPTION_PAGE_COMMIT_ON_DEMAND: i32 = 40;

    unsafe extern "C" {
        pub(super) fn mi_option_set_default(option: i32, value: std::ffi::c_long);
        pub(super) fn mi_subproc_main() -> Subproc;
        pub(super) fn mi_subproc_stats_get_exclusive(subproc: Subproc, stats: *mut Stats) -> bool;
        pub(super) fn mi_collect(force: bool);
    }
}

/// vodka's mimalloc tuning (`tune_allocator`, from MiniXS 179d80e, its #553;
/// MiniXS measured 635 to 950 MB less private commit in
/// play on an 8 GB card): freed pages purged after 200 ms instead of 1000,
/// page memory committed on demand. Defaults only, so a `MIMALLOC_*`
/// variable still wins. Allocates nothing.
fn tune_mimalloc() {
    #[cfg(feature = "mimalloc")]
    // SAFETY: mimalloc's own call for an option's default, with valid v3
    // option ids; it writes its option table and nothing else.
    unsafe {
        mi::mi_option_set_default(mi::OPTION_PURGE_DELAY, 200);
        mi::mi_option_set_default(mi::OPTION_PAGE_COMMIT_ON_DEMAND, 1);
    }
}

/// mimalloc's memory now: committed and reserved bytes (its own count of
/// what it asked the system for; Rust's blocks under [`BIG`], the title's
/// `XMemAlloc` among them, and mimalloc's free pages not yet purged).
/// `None` without mimalloc ([`mimalloc_on`]). Takes no lock: a copy of its
/// process-wide counters, which it updates atomically.
pub(crate) fn mimalloc_memory() -> Option<[u64; 2]> {
    if !mimalloc_on() {
        return None;
    }
    #[cfg(feature = "mimalloc")]
    {
        let mut stats = mi::Stats { size: size_of::<mi::Stats>(), version: mi::STAT_VERSION, fields: [0; 173 * 3 + 25] };
        // SAFETY: a sized structure of the header's form, with its size and
        // version set as `mi_stats_init` does.
        let ok = unsafe { mi::mi_subproc_stats_get_exclusive(mi::mi_subproc_main(), &mut stats) };
        let at = |i: usize| stats.fields[i].max(0) as u64;
        ok.then(|| [at(mi::COMMITTED), at(mi::RESERVED)])
    }
    #[cfg(not(feature = "mimalloc"))]
    None
}

/// Asks mimalloc to give back what it holds free now (`mi_collect(true)`:
/// this thread's heap collected and the freed pages purged at once, not
/// after their delay), for the commit valve (`crate::commit`) beside the
/// process heap's `HeapCompact`. Nothing without mimalloc.
pub(crate) fn mimalloc_collect() {
    if !mimalloc_on() {
        return;
    }
    #[cfg(feature = "mimalloc")]
    // SAFETY: a plain call into the allocator, from a thread of ours.
    unsafe {
        mi::mi_collect(true);
    }
}

/// A block under [`BIG`] (or any, with `MUD_BIG_DIRECT=0`) from mimalloc or
/// the system heap ([`mimalloc_on`]).
///
/// # Safety
/// As for [`GlobalAlloc::alloc`].
unsafe fn heap_alloc(layout: Layout, zeroed: bool) -> *mut u8 {
    #[cfg(feature = "mimalloc")]
    if mimalloc_on() {
        // SAFETY: the caller's contract, passed on.
        return unsafe { if zeroed { mimalloc::MiMalloc.alloc_zeroed(layout) } else { mimalloc::MiMalloc.alloc(layout) } };
    }
    // SAFETY: the caller's contract, passed on.
    unsafe { if zeroed { System.alloc_zeroed(layout) } else { System.alloc(layout) } }
}

/// [`GlobalAlloc::dealloc`] of a block [`heap_alloc`] made.
///
/// # Safety
/// As for [`GlobalAlloc::dealloc`].
unsafe fn heap_dealloc(at: *mut u8, layout: Layout) {
    #[cfg(feature = "mimalloc")]
    if mimalloc_on() {
        // SAFETY: the caller's contract, passed on (made by mimalloc: the
        // choice never changes once made).
        return unsafe { mimalloc::MiMalloc.dealloc(at, layout) };
    }
    // SAFETY: the caller's contract, passed on.
    unsafe { System.dealloc(at, layout) }
}

/// [`GlobalAlloc::realloc`] of a block [`heap_alloc`] made, staying there.
///
/// # Safety
/// As for [`GlobalAlloc::realloc`].
unsafe fn heap_realloc(at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
    #[cfg(feature = "mimalloc")]
    if mimalloc_on() {
        // SAFETY: the caller's contract, passed on.
        return unsafe { mimalloc::MiMalloc.realloc(at, layout, size) };
    }
    // SAFETY: the caller's contract, passed on.
    unsafe { System.realloc(at, layout, size) }
}

/// Whether big blocks let go are kept for the next of their size class
/// (`MUD_BIG_KEEP`, on; `0`: given back at once).
///
/// Asked and given back each time, they were calls for virtual memory, each
/// waiting for the process's address-space lock, which the page copier's
/// mappings and unmappings wait for too: 8.7 s of `VirtualAlloc` and
/// `VirtualFree` over 60 s of the threads' time in the freezes of
/// play-20261127-184149 (lists' maps of table entries made and let go with
/// their lists, DirectStorage's destination buffers, the sweep's lists),
/// while the copier went at 0.3-0.7 ms a page. Blocks are made at the size
/// of their class (four classes for each power of two: at most a quarter
/// more), and up to [`KEPT_BYTES`] of them kept, none over [`KEPT_LARGEST`].
fn keeping() -> bool {
    state() & 4 != 0
}

/// `name=0` in the environment, read without allocating.
#[cfg(windows)]
fn switched_off(name: &str) -> bool {
    use windows_sys::Win32::System::Environment::GetEnvironmentVariableW;
    // (Terminated: one zero more than the name's units.)
    let mut wide = [0u16; 64];
    for (to, from) in wide.iter_mut().take(63).zip(name.encode_utf16()) {
        *to = from;
    }
    let mut value = [0u16; 8];
    // SAFETY: a terminated name and a buffer of the size given.
    let n = unsafe { GetEnvironmentVariableW(wide.as_ptr(), value.as_mut_ptr(), value.len() as u32) };
    n == 1 && value[0] == u16::from(b'0')
}

#[cfg(not(windows))]
fn switched_off(_: &str) -> bool {
    true
}

/// `name=1` in the environment, read without allocating.
#[cfg(windows)]
fn switched_one(name: &str) -> bool {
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

#[cfg(not(windows))]
fn switched_one(_: &str) -> bool {
    false
}

/// With `MUD_RAM_HEAPS=1` (the line of RAM by owner sums the heaps,
/// `crate::ram`): the bytes alive of our blocks under [`BIG`] (Rust's
/// allocations in mimalloc, [`mimalloc_on`], or else in the process heap;
/// the title's `XMemAlloc` among them), and
/// of them the title's `XMemAlloc` ([`title_heap_bytes`]); two atomic
/// additions an allocation, none without the switch.
static SMALL_LIVE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
static TITLE_LIVE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

fn counting() -> bool {
    state() & 8 != 0
}

fn small(delta: i64) {
    if counting() {
        SMALL_LIVE.fetch_add(delta, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The title's `XMemAlloc` (`mudskipper_hle`'s xmem) made (`delta` > 0) or
/// let go of a block of that many bytes: counted with `MUD_RAM_HEAPS=1`.
pub fn title_heap_bytes(delta: i64) {
    if counting() {
        TITLE_LIVE.fetch_add(delta, std::sync::atomic::Ordering::Relaxed);
    }
}

/// [`SMALL_LIVE`] and [`TITLE_LIVE`] (bytes; 0 without `MUD_RAM_HEAPS=1`).
pub(crate) fn small_live() -> [u64; 2] {
    use std::sync::atomic::Ordering::Relaxed;
    [SMALL_LIVE.load(Relaxed).max(0) as u64, TITLE_LIVE.load(Relaxed).max(0) as u64]
}

/// The size a block of `size` bytes (at least [`BIG`]) is made at: rounded
/// up to a quarter of its power of two.
fn class(size: usize) -> usize {
    let top = usize::BITS - 1 - size.leading_zeros();
    let step = (1usize << top) / 4;
    size.div_ceil(step) * step
}

/// Bytes of kept blocks at most, and the largest block kept.
const KEPT_BYTES: usize = 256 << 20;
const KEPT_LARGEST: usize = 64 << 20;
/// Places for kept blocks.
const KEPT_PLACES: usize = 128;

/// Kept blocks (address and size; 0: a free place) and their bytes, under a
/// lock of its own that never allocates.
struct Kept {
    blocks: [(usize, usize); KEPT_PLACES],
    bytes: usize,
}

static KEPT: std::sync::Mutex<Kept> = std::sync::Mutex::new(Kept { blocks: [(0, 0); KEPT_PLACES], bytes: 0 });

/// Since the start: big blocks taken from the kept ones, made, kept, given
/// back.
pub(crate) static KEPT_COUNTS: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];

/// Bytes of big blocks the system gave and that were not given back (kept
/// ones among them): for the line of RAM by owner (`crate::ram`).
static HELD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Big blocks' bytes the system gave and not given back, and of them those
/// kept for reuse.
pub(crate) fn held() -> [u64; 2] {
    [HELD.load(std::sync::atomic::Ordering::Relaxed), kept().bytes as u64]
}

/// [`system_alloc`], counted in [`HELD`].
fn system_alloc_held(size: usize) -> *mut u8 {
    let at = system_alloc(size);
    if !at.is_null() {
        HELD.fetch_add(size as u64, std::sync::atomic::Ordering::Relaxed);
    }
    at
}

fn kept() -> std::sync::MutexGuard<'static, Kept> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner())
}

/// A kept block of exactly `size` bytes (a class size), if there is one.
fn take_kept(size: usize) -> Option<*mut u8> {
    let mut kept = kept();
    let place = kept.blocks.iter().position(|&(at, s)| at != 0 && s == size)?;
    let (at, _) = std::mem::take(&mut kept.blocks[place]);
    kept.bytes -= size;
    Some(at as *mut u8)
}

/// Over the process's RAM aim (`MUD_RAM_AIM_MB`, `crate::commit::aim`,
/// 2026-12-13): no big block is kept, each is given back at once.
static HELD_BACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// [`HELD_BACK`] set or cleared (the sweep's thread, once a second).
pub(crate) fn hold_back(on: bool) {
    HELD_BACK.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Gives every kept big block back to the system (over the RAM aim,
/// `crate::commit::aim`); the bytes given back. Taken out under the lock
/// (which never allocates), given back after it.
pub(crate) fn let_go_kept() -> u64 {
    let taken = {
        let mut kept = kept();
        if kept.bytes == 0 {
            return 0;
        }
        kept.bytes = 0;
        std::mem::replace(&mut kept.blocks, [(0, 0); KEPT_PLACES])
    };
    let mut bytes = 0u64;
    for (at, size) in taken.into_iter().filter(|&(at, _)| at != 0) {
        system_free(at as *mut u8);
        HELD.fetch_sub(size as u64, std::sync::atomic::Ordering::Relaxed);
        KEPT_COUNTS[3].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        bytes += size as u64;
    }
    bytes
}

/// Keeps the block at `at` of `size` bytes if there is room; whether it did.
fn keep(at: *mut u8, size: usize) -> bool {
    if size > KEPT_LARGEST || HELD_BACK.load(std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    let mut kept = kept();
    if (kept.bytes + size) as u64 > crate::fit::in_ram(KEPT_BYTES as u64) {
        return false;
    }
    let Some(place) = kept.blocks.iter().position(|&(at, _)| at == 0) else {
        return false;
    };
    kept.blocks[place] = (at as usize, size);
    kept.bytes += size;
    true
}

/// Asks the system for a block of `size` bytes, or takes a kept one.
fn make(size: usize, zeroed: bool) -> *mut u8 {
    use std::sync::atomic::Ordering::Relaxed;
    if !keeping() {
        return system_alloc_held(size);
    }
    let size = class(size);
    if let Some(at) = take_kept(size) {
        KEPT_COUNTS[0].fetch_add(1, Relaxed);
        if zeroed {
            // SAFETY: a block of ours of `size` bytes, nobody else's now.
            unsafe { std::ptr::write_bytes(at, 0, size) };
        }
        return at;
    }
    KEPT_COUNTS[1].fetch_add(1, Relaxed);
    system_alloc_held(size)
}

/// Lets go of a block [`make`] made for `size` bytes.
fn let_go(at: *mut u8, size: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    if keeping() && keep(at, class(size)) {
        KEPT_COUNTS[2].fetch_add(1, Relaxed);
        return;
    }
    KEPT_COUNTS[3].fetch_add(1, Relaxed);
    system_free(at);
    let made = if keeping() { class(size) } else { size };
    HELD.fetch_sub(made as u64, Relaxed);
}

/// Whether a block of `layout` is asked of the system directly.
fn direct(layout: &Layout) -> bool {
    layout.size() >= BIG && layout.align() <= GRANULE && on()
}

/// [`GlobalAlloc::alloc`] (`zeroed`: `alloc_zeroed`).
///
/// # Safety
/// As for [`GlobalAlloc::alloc`].
pub(crate) unsafe fn alloc(layout: Layout, zeroed: bool) -> *mut u8 {
    if direct(&layout) {
        return make(layout.size(), zeroed);
    }
    // SAFETY: the caller's contract, passed on.
    let at = unsafe { heap_alloc(layout, zeroed) };
    if !at.is_null() {
        small(layout.size() as i64);
    }
    at
}

/// [`GlobalAlloc::dealloc`].
///
/// # Safety
/// As for [`GlobalAlloc::dealloc`].
pub(crate) unsafe fn dealloc(at: *mut u8, layout: Layout) {
    if direct(&layout) {
        let_go(at, layout.size());
        return;
    }
    small(-(layout.size() as i64));
    // SAFETY: the caller's contract, passed on.
    unsafe { heap_dealloc(at, layout) }
}

/// [`GlobalAlloc::realloc`].
///
/// # Safety
/// As for [`GlobalAlloc::realloc`].
pub(crate) unsafe fn realloc(at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
    let Ok(new) = Layout::from_size_align(size, layout.align()) else {
        return std::ptr::null_mut();
    };
    if !direct(&layout) && !direct(&new) {
        // SAFETY: the caller's contract, passed on.
        let moved = unsafe { heap_realloc(at, layout, size) };
        if !moved.is_null() {
            small(size as i64 - layout.size() as i64);
        }
        return moved;
    }
    // Made at its class's size: one of the same class fits as it is.
    if keeping() && direct(&layout) && direct(&new) && class(layout.size()) == class(size) {
        return at;
    }
    // SAFETY: a valid layout of a non-zero size (`realloc`'s contract).
    let moved = unsafe { alloc(new, false) };
    if !moved.is_null() {
        // SAFETY: both blocks hold at least the bytes copied; distinct blocks.
        unsafe {
            std::ptr::copy_nonoverlapping(at, moved, layout.size().min(size));
            dealloc(at, layout);
        }
    }
    moved
}

#[cfg(windows)]
fn system_alloc(size: usize) -> *mut u8 {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
    // SAFETY: a fresh reservation and commit of our own.
    unsafe { VirtualAlloc(std::ptr::null(), size, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE).cast() }
}

#[cfg(windows)]
fn system_free(at: *mut u8) {
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
    // SAFETY: a block `system_alloc` made, released whole.
    unsafe { VirtualFree(at.cast(), 0, MEM_RELEASE) };
}

#[cfg(not(windows))]
fn system_alloc(_: usize) -> *mut u8 {
    std::ptr::null_mut()
}

#[cfg(not(windows))]
fn system_free(_: *mut u8) {}

/// The process's allocator in builds without the counting one
/// (`crate::copystat`, diagnostics builds): mimalloc's or the system's
/// ([`mimalloc_on`]), with the big blocks asked for directly.
#[cfg(not(feature = "diagnostics"))]
struct Direct;

// SAFETY: blocks go to mimalloc or the system's allocator (one of them for
// the whole process, chosen before the first block) or to the system's
// virtual memory, and each comes back to the one it came from (decided by
// its layout).
#[cfg(not(feature = "diagnostics"))]
unsafe impl GlobalAlloc for Direct {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        unsafe { alloc(layout, false) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        unsafe { alloc(layout, true) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        // SAFETY: the caller's contract, passed on.
        unsafe { dealloc(at, layout) }
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        unsafe { realloc(at, layout, size) }
    }
}

#[cfg(not(feature = "diagnostics"))]
#[global_allocator]
static HEAP: Direct = Direct;

#[cfg(test)]
mod tests {
    use super::*;

    /// With mimalloc in use (the test process's allocator too): its counters
    /// are read (the header's size and version match the library's, or it
    /// copies nothing), they count blocks made through it, and a collect
    /// runs.
    #[test]
    fn mimalloc_stats_are_read() {
        if cfg!(all(windows, feature = "mimalloc")) && std::env::var_os("MUD_MIMALLOC").is_none() {
            assert!(mimalloc_on(), "on by default in builds with the feature");
        }
        if !mimalloc_on() {
            assert!(mimalloc_memory().is_none());
            return;
        }
        let [committed, reserved] = mimalloc_memory().expect("mimalloc's statistics (MI_STAT_VERSION and size)");
        assert!(committed > 0 && reserved >= committed, "{committed} {reserved}");
        let blocks: Vec<Vec<u8>> = (0..64).map(|i| vec![i as u8; 256 << 10]).collect();
        let [after, _] = mimalloc_memory().unwrap();
        assert!(after >= 8 << 20, "64 blocks of 256 KiB alive, {after} committed");
        assert!(blocks.iter().enumerate().all(|(i, b)| b[1000] == i as u8));
        drop(blocks);
        mimalloc_collect();
    }

    /// Classes: a quarter of each power of two, never less than asked.
    #[test]
    fn classes_round_up_to_a_quarter_of_their_power_of_two() {
        assert_eq!(class(BIG), BIG);
        assert_eq!(class(BIG + 1), BIG + BIG / 4);
        assert_eq!(class(3 * BIG / 2 + 7), 7 * BIG / 4);
        assert_eq!(class(2 * BIG - 1), 2 * BIG);
        assert_eq!(class(5 * BIG), 5 * BIG);
        for size in [BIG, BIG + 4095, 3 * BIG + 1, 33 * BIG + 5, 1000 * BIG + 3] {
            assert!(class(size) >= size && class(size) <= size + size / 4, "{size}");
        }
    }

    /// A block let go is kept and made again for one of its class, zeroed
    /// when asked; one grown within its class stays where it is.
    #[test]
    fn kept_blocks_come_back_for_their_class() {
        if !keeping() {
            return;
        }
        // SAFETY: layouts of non-zero sizes; each block released with its own.
        unsafe {
            let layout = Layout::from_size_align(3 * BIG + 100, 16).unwrap();
            let at = alloc(layout, false);
            std::ptr::write_bytes(at, 0x5a, layout.size());
            let grown = realloc(at, layout, 3 * BIG + 200);
            assert_eq!(grown, at, "the same class");
            dealloc(grown, Layout::from_size_align(3 * BIG + 200, 16).unwrap());
            let again = alloc(Layout::from_size_align(3 * BIG + 50, 16).unwrap(), true);
            assert!((0..3 * BIG + 50).step_by(4093).all(|i| *again.add(i) == 0), "zeroed");
            dealloc(again, Layout::from_size_align(3 * BIG + 50, 16).unwrap());
        }
    }

    /// Over the RAM aim (2026-12-13): the kept blocks are given back and
    /// counted out of those held, and none is kept while held back.
    #[test]
    fn kept_blocks_go_back_over_the_ram_aim() {
        if !keeping() {
            return;
        }
        // SAFETY: layouts of non-zero sizes; each block released with its own.
        unsafe {
            let layout = Layout::from_size_align(5 * BIG + 3, 16).unwrap();
            let at = alloc(layout, false);
            assert!(!at.is_null());
            dealloc(at, layout);
            assert!(held()[1] >= class(layout.size()) as u64, "kept");
            // (Held back first, so that no other test's block is kept
            // between the giving back and the looks.)
            hold_back(true);
            let gone = let_go_kept();
            assert!(gone >= class(layout.size()) as u64, "{gone}");
            assert_eq!(held()[1], 0);
            let again = alloc(layout, false);
            dealloc(again, layout);
            assert_eq!(held()[1], 0, "none kept while held back");
            hold_back(false);
        }
    }

    /// Big blocks come zeroed, keep what was written over reallocations
    /// across the threshold either way, and go back to where they came from.
    #[test]
    fn big_blocks_keep_their_bytes_across_the_threshold() {
        // SAFETY: layouts of non-zero sizes; each block released with its own.
        unsafe {
            let small = Layout::from_size_align(4096, 16).unwrap();
            let at = alloc(small, false);
            assert!(!at.is_null());
            std::ptr::write_bytes(at, 0xab, 4096);
            let grown = realloc(at, small, 3 * BIG);
            assert!(!grown.is_null());
            assert!((0..4096).all(|i| *grown.add(i) == 0xab));
            let big = Layout::from_size_align(3 * BIG, 16).unwrap();
            let shrunk = realloc(grown, big, 1000);
            assert!((0..1000).all(|i| *shrunk.add(i) == 0xab));
            dealloc(shrunk, Layout::from_size_align(1000, 16).unwrap());
            let zeroed = alloc(Layout::from_size_align(BIG, 4096).unwrap(), true);
            assert!((0..BIG).step_by(4093).all(|i| *zeroed.add(i) == 0));
            dealloc(zeroed, Layout::from_size_align(BIG, 4096).unwrap());
        }
    }
}
