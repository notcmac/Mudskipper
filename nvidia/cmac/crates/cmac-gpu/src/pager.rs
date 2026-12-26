//! The layer's allocator of streamed memory, in place of the title's pager.
//!
//! **What it replaces.** The title's pager hands streamed resources
//! address ranges in two windows (A for the CPU, B for the GPU) and
//! maps pool pages under them with page-mapping calls on its own copy
//! queue. Here the windows are one
//! arena of ordinary title memory, write-watched like any plain reservation
//! (`crate::watch`), and nothing is mapped or unmapped in it: the
//! front end replaces the pager's entry points whole (`apps/cmac`
//! `hooks::stream_pager`) and they call this module. `xmem_pager_init`
//! publishes the arena as both windows, so every address the title derives
//! from them (window B to A and back) is the arena address itself; the
//! title's own windows stay reserved and idle.
//!
//! **The arena.** A reservation of the window's size in the title's own
//! window's address range, made by the runtime as the title's plain
//! reservations are (`cmac_hle` xmem `XMemVirtualAlloc`, registered in
//! `crate::regions`). Its pages are committed where the title's pager
//! mapped pool pages and decommitted where it unmapped them: a block's
//! first pages, as many as its chunk's size rounded to 64 KiB (the title
//! maps no more of a block), and a small page, at the hand-out. Returned
//! blocks and emptied small pages stay committed in a bounded per-order
//! warm pool until reused or evicted; an evicted block rejoins the buddy
//! allocator only after its decommit, made with no lock held, completes. A
//! reused block that is longer than its chunk keeps its tail committed,
//! within the same bound ([`keep_commit`]): a decommit flushes the range
//! from every processor's TLB, and the pages fault again one by one at the
//! next storage write. No hand-out promises zeroes: warm blocks and shared
//! pages' slots come back with what they last held. A stale access can see
//! old or reused bytes. The layer's own reads of title memory at an address
//! it holds from before a release go through the kernel and can fail there
//! (`crate::safecopy`). Two
//! of its accesses come after the recording. The rectangle expansion
//! (`crate::draw`) reads its vertices at the submission: a streamed
//! buffer's only where a pipeline got no rectangle stage and its vertex
//! buffer is a piece (the pieces' line counts those reads). It reads a
//! piece's system copy with a copy that fails instead of faulting
//! (`crate::safecopy` `copy_known`): a page decommitted by then leaves the
//! rectangles zeroed and not drawn (counted in the pieces' line), and one
//! handed out again holds the next owner's bytes, as on the console. A
//! read-back's rows (`crate::host` `read_backs`) are written to the
//! address of the title's buffer object, which for a streamed buffer is
//! its piece's and no memory at all (`crate::pieces`).
//!
//! **The shapes.** As the title's pager hands them out:
//! - A chunk of over 61441 bytes gets a block of its own: 64 KiB pages, a
//!   power of two of them, aligned to the block's size, from a buddy
//!   allocator over the arena's pages ([`Buddy`]); the lowest free address
//!   that fits is taken.
//! - A smaller chunk gets 4 KiB slots in a small page (one 64 KiB page of 16
//!   slots); a chunk of the CPU (a resource map's virtual chunk) and one of
//!   the GPU (a physical chunk) never share a page. The first run of free
//!   slots that fits is taken, in the lowest page that has one.
//! - A map with a page count (`small_pages`, the trim of its last virtual
//!   chunk) gives back all of that chunk but its first slots: its page
//!   becomes a small page whose first `small_pages` slots stay handed out.
//!
//! **The budget.** The title's counter `g_mem_stream_pool_used` is kept as
//! the title's pager keeps it, under the title's own lock
//! (`g_xmem_pager_lock`, through the title's lock functions): a block adds
//! its chunk's size rounded to 64 KiB, a new small page adds 64 KiB, a
//! small page emptied takes it back. A map's blocks are reserved before any
//! hand-out and a new small page asks for its own 64 KiB; one that does not
//! fit under `g_mem_stream_pool_budget` is refused and sets
//! `g_mem_stream_starved` (from vodka (skuza-oss/vodka, GPL-3.0-or-later)
//! 7bb2154, #2411, 2026-12-10; it was an estimate of the whole map, the
//! blocks counted at its success). The peak is kept. This module keeps its
//! own count from what it holds, for the frame line beside the title's.
//!
//! **The GPU side.** Nothing of the arena is on the card: a buffer whose
//! memory lies in it has a piece of the layer's buffers (`crate::pieces`),
//! made from its bytes there and released when the memory comes back here
//! (a block, a small page's slots), and the ray-tracing structures named
//! in that memory end with it (`crate::rt::released`). Mip levels hold no
//! range of the arena: they are held under handles (`crate::mips`). A
//! loaded texture's bytes come with its chunk and go to the card under a
//! handle at the place; the pages that hold nothing else stay handed out
//! and committed, their content given up (`crate::streamed::placed`). Where
//! the title's pager would have unmapped pages of window B, the texture
//! events hear it (`crate::texevents::unmapped`).
//!
//! **Reads in flight.** The title's pager counts a block's users: a storage
//! read into a block holds it from its enqueue to its batch's poll, so a
//! block released meanwhile is not handed out again until the read is done.
//! Here a block or an emptied small page that a read the layer serves still
//! writes ([`install`]'s question, answered by the storage queue) rests
//! until it does not, and is looked at again before the next block is taken.
//! On a page with other owners only the slots written rest.
//! The title's count leaves at the release, as the title's does.
//!
//! **Checks.** A wrong hand-out corrupts memory silently. Every hand-out is
//! taken from free space only, so two live ones cannot overlap; every
//! release is checked against what is live there (a block of that shape, or
//! slots all handed out), and one that does not match is refused and said
//! loudly ([`breach`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering::{self, Relaxed}};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

/// The pager's page and a small page's slot.
pub const PAGE: usize = 64 << 10;
const SLOT: usize = 4 << 10;
/// The smallest chunk that gets a block of its own (the title's
/// `xmem_pager_alloc_resource_map`: a chunk of 0 to 61441 bytes gets slots).
const BIG: u64 = 61442;
/// Orders of the buddy allocator: blocks of 1 to 2^MAX_ORDER pages.
const MAX_ORDER: usize = 20;

// What follows, down to `finish_decommits`, is from vodka (skuza-oss/vodka,
// v0.9.0, crates/larp-gpu/src/pager.rs, GPL-3.0-or-later): a288e6c "keep
// streamed memory committed across reuse" and 105418f, on top of the warm pool
// of its 0.7.7 (adapted there from ExzoTikStyle's larpcity/larp#6758). It takes
// the place of the kept-page bitmap this tree had from vodka 682324b, so warm
// and buddy ownership never overlap (2026-12-22).

/// Maximum committed bytes retained in the per-order warm LIFO pool under healthy commit headroom.
const WARM_CAP_NORMAL: u64 = 512 << 20;
/// Reduced warm pool cap when system commit headroom drops below [`HEADROOM_LOW`].
const WARM_CAP_LOW: u64 = 128 << 20;
/// Warm pool cap when system commit headroom drops below [`HEADROOM_CRITICAL`].
const WARM_CAP_CRITICAL: u64 = 0;
/// The most with [`keep_commit`] off: what this tree kept before (vodka's
/// 0.7.7 has [`WARM_CAP_NORMAL`] there).
const WARM_CAP_OFF: u64 = 256 << 20;
const HEADROOM_LOW: u64 = 6 << 30;
const HEADROOM_CRITICAL: u64 = 3 << 30;
const HEADROOM_REFRESH: Duration = Duration::from_millis(250);
/// With [`keep_commit`], the pool may also take this share (1/4) of the
/// commit and physical headroom past [`KEEP_SPARE`], up to [`WARM_CAP_KEEP`],
/// on a host with more than [`KEEP_INSTALLED`] of memory. Every other host
/// keeps [`warm_cap_for_headroom`]'s caps, however much is free.
const KEEP_INSTALLED: u64 = 16 << 30;
const KEEP_SPARE: u64 = 8 << 30;
const KEEP_SHARE: u64 = 4;
const WARM_CAP_KEEP: u64 = 2 << 30;
/// Live blocks' kept tails take at most this share (1/4) of the cap, so they
/// cannot push the reusable blocks out of the pool.
const TAIL_SHARE: u64 = 4;
/// How many of an order's newest warm blocks are looked at for the best fit.
const FIT_SCAN: usize = 16;

static ARENA_GEN: AtomicU64 = AtomicU64::new(0);
static ARENA_LIFECYCLE: Mutex<()> = Mutex::new(());
// Absolute committed pages that outlived their arena (storage writes or
// failed decommits). Only an overlapping reservation can adopt them.
static RETIRED_PAGES: Mutex<BTreeSet<usize>> = Mutex::new(BTreeSet::new());
static ACTIVE_DECOMMITS: AtomicUsize = AtomicUsize::new(0);
static DECOMMIT_WAIT: Mutex<()> = Mutex::new(());
static DECOMMIT_CV: Condvar = Condvar::new();
static WARM_CAP_CACHE: Mutex<Option<std::time::Instant>> = Mutex::new(None);
static LAST_WARM_CAP: AtomicU64 = AtomicU64::new(WARM_CAP_NORMAL);
/// Whether the PC is short of memory ([`second`]).
static LOW_RAM: AtomicBool = AtomicBool::new(false);
const MAX_RECLAIM_RETRIES: usize = 2;

#[cfg(test)]
static TEST_HEADROOM: AtomicU64 = AtomicU64::new(u64::MAX);
#[cfg(test)]
static TEST_KEEP: AtomicBool = AtomicBool::new(true);

/// Streamed pages stay committed across reuse while the host has room
/// (`CMAC_STREAM_KEEP_COMMIT`, default on): the warm pool grows with spare
/// headroom, reused blocks keep their tails, a full arena gives back only
/// the blocks in the way, and adjacent decommits are one call. Off: at most
/// [`WARM_CAP_OFF`], every tail trimmed, the whole pool drained for room.
fn keep_commit() -> bool {
    #[cfg(test)]
    {
        TEST_KEEP.load(Relaxed)
    }
    #[cfg(not(test))]
    {
        static ON: OnceLock<bool> = OnceLock::new();
        crate::perf_flags::env_bool(&ON, "CMAC_STREAM_KEEP_COMMIT", "streamed memory stays committed across reuse")
    }
}

fn warm_cap_for_headroom(headroom: Option<u64>) -> u64 {
    match headroom {
        None => WARM_CAP_NORMAL,
        Some(h) if h < HEADROOM_CRITICAL => WARM_CAP_CRITICAL,
        Some(h) if h < HEADROOM_LOW => WARM_CAP_LOW,
        Some(_) => WARM_CAP_NORMAL,
    }
}

/// The host's physical memory in bytes, None if it cannot be told. Windows
/// leaves out what the firmware reserves, so 16 GiB installed reads as less.
fn installed_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    static BYTES: OnceLock<Option<u64>> = OnceLock::new();
    *BYTES.get_or_init(|| {
        // SAFETY: plain data the call fills in.
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: a sized structure.
        let ok = unsafe { GlobalMemoryStatusEx(&mut m) } != 0;
        (ok && m.ullTotalPhys != 0).then_some(m.ullTotalPhys)
    })
}

/// The warm pool's cap for the host's installed memory and its commit and
/// physical headroom.
fn warm_cap_for(keep: bool, installed: Option<u64>, headroom: Option<(u64, u64)>) -> u64 {
    let cap = warm_cap_for_headroom(headroom.map(|(commit, _)| commit));
    if !keep {
        return cap.min(WARM_CAP_OFF);
    }
    if cap < WARM_CAP_NORMAL || installed.is_none_or(|bytes| bytes <= KEEP_INSTALLED) {
        return cap;
    }
    // Both, as kept pages are resident: a large page file is no spare RAM.
    let spare = headroom.map_or(0, |(commit, physical)| commit.min(physical).saturating_sub(KEEP_SPARE));
    (cap + spare / KEEP_SHARE).min(WARM_CAP_KEEP) & !(PAGE as u64 - 1)
}

/// The most `CMAC_ARENA_KEEP` (MiB; 0 decommits every page) allows, where it
/// is set.
fn configured_warm_cap() -> Option<u64> {
    static LIMIT: OnceLock<Option<u64>> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        let mb = std::env::var("CMAC_ARENA_KEEP").ok().and_then(|v| v.trim().parse::<u64>().ok())?;
        tracing::info!(mb, "streamed memory: at most {mb} MB of arena pages given back stay committed (CMAC_ARENA_KEEP)");
        Some(mb.saturating_mul(1 << 20))
    })
}

/// Sample before acquiring either pager lock. Contenders reuse the last
/// sample instead of waiting on a system query.
fn cached_warm_cap() -> u64 {
    #[cfg(test)]
    {
        let headroom = TEST_HEADROOM.load(Relaxed);
        if headroom != u64::MAX {
            return warm_cap_for(keep_commit(), installed_memory(), Some((headroom, headroom)));
        }
    }
    if LOW_RAM.load(Relaxed) {
        return 0;
    }
    let limit = configured_warm_cap().unwrap_or(u64::MAX);
    if let Ok(mut checked) = WARM_CAP_CACHE.try_lock() {
        let now = std::time::Instant::now();
        if checked.is_none_or(|last| now.saturating_duration_since(last) >= HEADROOM_REFRESH) {
            // (With the room the page files can still grow into, as this
            // tree's commit valve counts it: a page file Windows sizes reads
            // as nearly full long before it is.)
            let cap = warm_cap_for(keep_commit(), installed_memory(), crate::commit::headroom());
            LAST_WARM_CAP.store(cap, Relaxed);
            *checked = Some(now);
        }
    }
    LAST_WARM_CAP.load(Relaxed).min(limit)
}

// Adapted there from JamesCicada's #1675: lean until both commit and physical
// memory recover.
fn ram_pressure(previous: bool, headroom: Option<(u64, u64)>) -> bool {
    let Some((commit, physical)) = headroom else { return previous };
    commit.min(physical) < if previous { 3 << 30 } else { 2 << 30 }
}

/// Once a second, from the host's sweep (`crate::commit::sample`): under low
/// memory the kept pages go back to the system, 16 calls at a time, and the
/// next hand-outs keep none (vodka has this in its `heaps.rs` `second`).
pub(crate) fn second() {
    if ARENA[1].load(Relaxed) == 0 {
        return;
    }
    let was = LOW_RAM.load(Relaxed);
    let low = ram_pressure(was, crate::commit::headroom());
    if low != was {
        LOW_RAM.store(low, Relaxed);
        tracing::info!(
            low,
            "streamed memory: under 2 GB of memory left the pages kept for reuse go back to the system, until 3 GB are"
        );
    }
    if low {
        reclaim_kept();
    }
}

#[derive(Clone, Copy, Debug)]
struct PendingDecommit {
    page: u32,
    order: Option<usize>,
    committed: u32,
}

impl PendingDecommit {
    /// The pages nothing else can hold: a whole block's, or just a tail's.
    fn span(&self) -> u32 {
        self.order.map_or(self.committed, |order| 1 << order)
    }
}

/// Decommits `items`, leaving 0 committed pages in those that were. Adjacent
/// ones share a call, as each call flushes every processor's TLB.
fn decommit_items(base: usize, items: &mut [PendingDecommit]) {
    if keep_commit() {
        items.sort_unstable_by_key(|item| item.page);
        for run in items.chunk_by_mut(|a, b| a.page + a.span() == b.page) {
            let [first, .., last] = &*run else { continue };
            let (page, span) = (first.page, last.page + last.committed - first.page);
            let committed = run.iter().map(|item| item.committed).sum();
            if State::decommit_at(base, page, span, committed) {
                run.iter_mut().for_each(|item| item.committed = 0);
            }
        }
    }
    // The rest, and each block of a run the host refused.
    for item in items.iter_mut().filter(|item| item.committed != 0) {
        if State::decommit_at(base, item.page, item.committed, item.committed) {
            item.committed = 0;
        }
    }
}

fn retire_pages(base: usize, page: u32, committed: u32) {
    let start = base + page as usize * PAGE;
    let mut retired = RETIRED_PAGES.lock().unwrap_or_else(|e| e.into_inner());
    retired.extend((0..committed).map(|i| start + i as usize * PAGE));
}

struct DecommitGuard;

impl DecommitGuard {
    fn acquire() -> Self {
        ACTIVE_DECOMMITS.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for DecommitGuard {
    fn drop(&mut self) {
        if ACTIVE_DECOMMITS.fetch_sub(1, Ordering::AcqRel) == 1 {
            let _guard = DECOMMIT_WAIT.lock().unwrap_or_else(|e| e.into_inner());
            DECOMMIT_CV.notify_all();
        }
    }
}

fn wait_pending_decommits() {
    if ACTIVE_DECOMMITS.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut guard = DECOMMIT_WAIT.lock().unwrap_or_else(|e| e.into_inner());
    while ACTIVE_DECOMMITS.load(Ordering::Acquire) != 0 {
        guard = DECOMMIT_CV.wait(guard).unwrap_or_else(|e| e.into_inner());
    }
}

struct PendingBatch {
    base: usize,
    arena_gen: u64,
    items: Vec<PendingDecommit>,
    _guard: DecommitGuard,
}

#[derive(Default)]
struct WarmPool {
    by_order: [VecDeque<WarmBlock>; MAX_ORDER + 1],
    next_age: u64,
    bytes: u64,
}

struct WarmBlock {
    page: u32,
    committed: u32,
    age: u64,
}

impl WarmPool {
    fn push(&mut self, page: u32, order: usize, committed: u32) {
        debug_assert!((1..=1 << order).contains(&committed));
        self.by_order[order].push_back(WarmBlock { page, committed, age: self.next_age });
        self.next_age += 1;
        self.bytes += u64::from(committed) * PAGE as u64;
    }

    fn pop_for(&mut self, order: usize) -> Option<WarmBlock> {
        let block = self.by_order[order].pop_back()?;
        self.bytes -= u64::from(block.committed) * PAGE as u64;
        Some(block)
    }

    /// Of an order's newest blocks, the one whose committed pages fit
    /// `needed` best: the shortest that covers it, else the longest. The
    /// newest of equals.
    fn pop_fitting(&mut self, order: usize, needed: u32) -> Option<WarmBlock> {
        let blocks = &mut self.by_order[order];
        let (i, _) = blocks.iter().enumerate().rev().take(FIT_SCAN).min_by_key(|(_, b)| {
            let short = needed.saturating_sub(b.committed);
            (short, b.committed)
        })?;
        let block = blocks.remove(i)?;
        self.bytes -= u64::from(block.committed) * PAGE as u64;
        Some(block)
    }

    fn evict_oldest(&mut self, pending: &mut Vec<PendingDecommit>) -> bool {
        // Only the 21 queue heads can be oldest, independent of pool size.
        let Some((_, order)) =
            self.by_order.iter().enumerate().filter_map(|(order, q)| Some((q.front()?.age, order))).min()
        else {
            return false;
        };
        let Some(block) = self.by_order[order].pop_front() else { return false };
        self.bytes -= u64::from(block.committed) * PAGE as u64;
        pending.push(PendingDecommit { page: block.page, order: Some(order), committed: block.committed });
        warm_count(WARM_EVICTED);
        true
    }

    fn evict_over(&mut self, cap: u64, pending: &mut Vec<PendingDecommit>) {
        while self.bytes > cap {
            if !self.evict_oldest(pending) {
                break;
            }
        }
    }
}

/// Decommits pending blocks outside both `STATE` and `Locked`, then briefly locks `STATE` to
/// return buddy-owned blocks if the same arena generation is still open. Keeping `_guard` alive
/// until all `VirtualFree` calls finish blocks `clear_arena`/`open` from reusing the range.
fn finish_decommits(batch: Option<PendingBatch>) {
    let Some(mut batch) = batch else {
        return;
    };
    // Record the remaining committed prefix in place. Only a successful
    // whole-block decommit can transfer ownership back to the buddy.
    decommit_items(batch.base, &mut batch.items);
    let mut g = state();
    let Some(st) = g.as_mut().filter(|s| s.arena_gen == batch.arena_gen && s.base == batch.base) else {
        drop(g);
        for item in batch.items {
            if item.committed != 0 {
                retire_pages(batch.base, item.page, item.committed);
            }
        }
        return;
    };
    for item in batch.items {
        if let Some(order) = item.order {
            if item.committed == 0 {
                st.buddy.give(item.page, order);
                continue;
            }
        } else if let Some((page, order, prefix)) = st.trimming.remove(&item.page).flatten() {
            // The prefix was freed during an off-lock retry. Reunite it
            // with any tail still committed before making it reusable.
            st.give(page, order, prefix + item.committed);
            // The freeing thread already enforced its cap without this
            // block. Use the current cap and leave eviction I/O off-lock.
            st.enforce_cap(st.warm_cap);
            continue;
        }
        if item.committed != 0 {
            st.pending_decommits.push(item);
        }
    }
}

// The title's pool raised for a while where it is full and the card has room (vodka v0.9.0, LARP More
// Better v0.8.1; 2026-12-22).
pub mod raise;
pub(crate) mod hold;

/// Where the title keeps what the allocator works with: offsets resolved to
/// addresses in its image.
#[derive(Clone, Copy, Debug)]
pub struct Title {
    /// `g_xmem_pager_lock` and the title's functions that take and give
    /// it (`fn(&lock)`).
    pub lock: usize,
    pub lock_fn: usize,
    pub unlock_fn: usize,
    /// `g_mem_stream_pool_used`, `g_mem_stream_pool_budget` (eight bytes
    /// each), `g_mem_stream_starved` (a byte) and the peak of the used
    /// count (eight bytes).
    pub used: usize,
    pub budget: usize,
    pub starved: usize,
    pub peak: usize,
    /// `g_mem_stream_category_budgets`: [`CATEGORIES`] budgets of eight
    /// bytes each.
    pub categories: usize,
}

/// The title's streaming categories, each with a budget of its own.
const CATEGORIES: usize = 10;

/// Where the title keeps the allocator's lock and counters ([`install`]).
static TITLE: OnceLock<Title> = OnceLock::new();
/// The pool budget the launch asked for, in bytes; 0 for the title's own
/// ([`install`], [`lower_budget`]).
static ASKED: AtomicU64 = AtomicU64::new(0);
/// Whether a storage read the layer serves, not finished, writes `[at, at +
/// len)` (`cmac_hle` dstorage `destination_in_flight`).
static IN_FLIGHT: OnceLock<fn(usize, usize) -> bool> = OnceLock::new();
/// The arena's start and length, from [`open`].
static ARENA: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
/// The length of the reservation [`open`] was given, which the title is told as its windows'
/// size (the arena is its whole 64 KiB pages).
static RESERVED: AtomicUsize = AtomicUsize::new(0);

/// Whether any of `[at, at + len)` lies in the address range of streamed memory: the
/// reservation published as the pager's windows, `[base, base + its size)` as the title tests
/// an address against them (false before [`open`]). No buffer of `crate::rt` that holds
/// ray-tracing structures has a card range that meets it, so a structure's card address is
/// never a prebuilt structure's title address, nor an address the title would rebase as one
/// of its windows'.
pub(crate) fn meets_window(at: u64, len: u64) -> bool {
    let (base, size) = (ARENA[0].load(Relaxed) as u64, RESERVED.load(Relaxed) as u64);
    size != 0 && at < base + size && base < at.saturating_add(len.max(1))
}

/// Whether `[at, at + len)` lies in the arena (none before [`open`]).
pub(crate) fn in_arena(at: usize, len: usize) -> bool {
    let (base, size) = (ARENA[0].load(Relaxed), ARENA[1].load(Relaxed));
    size != 0 && at >= base && at.checked_add(len).is_some_and(|end| end <= base + size)
}

/// The front end replaced the pager's entry points; `title` is where the
/// title keeps its lock and counters, `in_flight` whether a storage read
/// still writes a range, `budget` the pool budget the launch asked for in
/// place of the title's ([`lower_budget`]). Call before the title runs.
pub fn install(title: Title, in_flight: fn(usize, usize) -> bool, budget: Option<u64>) {
    let _ = TITLE.set(title);
    let _ = IN_FLIGHT.set(in_flight);
    ASKED.store(budget.unwrap_or(0), Relaxed);
}

/// The pool budget to lower the title's to: the launch's own where it asked
/// for one, else — on a card whose dedicated memory is under 10 GiB — half
/// the smaller of that and the process's current card budget (a third with
/// `half` off, [`auto_half`]), at most [`AUTO_MOST`], else none (the title's
/// stands). The classification is by the adapter's
/// physical memory, not the process budget (which moves with other
/// processes and `--card-budget`): a large card under pressure is not a
/// small card. The title's budgets are sized for a console's memory and
/// it asks the system nothing, so on an 8 GB card the unasked-for budget
/// streams past what the card can hold beside the title's other memory
/// and the layer's own heaps; half leaves that memory its room.
///
/// It is held at [`AUTO_FLOOR`] at least: a third on a 6 GB card (a process
/// budget of about 5.1 GB) is about 1.7 GB, and the title cannot fit
/// what it must show in that. It retries the refused loads without end
/// (50 to 125 million refusals a minute on an RTX 3060 Laptop 6 GB, #3080),
/// which burns the CPU and leaves roads, faces and lights unloaded, and
/// the run then ends at `cmac-image+0x2279daa`. The same card at 2200 and
/// 2500 MB ran 14 and 31 minutes without that crash, with the card's use
/// past its budget by some hundreds of MB, which the system places in the
/// PC's memory. [`lower_budget`] still only ever lowers.
fn auto_stream_budget(asked: u64, process_budget: u64, physical: u64, half: bool) -> u64 {
    if asked != 0 {
        return asked;
    }
    if physical == 0 || physical >= (10 << 30) {
        return 0;
    }
    let avail = process_budget.min(physical);
    let share = if half { (avail / 2).min(AUTO_MOST) } else { avail / 3 } & !0xFFFF;
    if share == 0 {
        return 0;
    }
    share.max(AUTO_FLOOR)
}

/// The most [`auto_stream_budget`] asks for with half of the card's memory, so
/// that the categories are still lowered below the native pool of the smaller
/// console, 3977 MiB (vodka v0.9.0).
const AUTO_MOST: u64 = 3600 << 20;

/// `CMAC_STREAM_AUTO_HALF` (default on): on a card under 10 GiB the title's
/// streaming categories get half of the card's memory; `0`: a third, as
/// before. From vodka (skuza-oss/vodka, v0.9.0, crates/larp-gpu/src/pager.rs,
/// GPL-3.0-or-later) 82200c5, 2026-12-22. ([`AUTO_FLOOR`] is this tree's own
/// and stays under both.)
fn auto_half() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_STREAM_AUTO_HALF", "streamed memory gets half of a small card's memory, not a third")
}

/// The least pool budget [`auto_stream_budget`] lowers the title's to
/// (a multiple of 64 KiB).
const AUTO_FLOOR: u64 = 2400 << 20;

/// Where the title's pool budget came from: [`BUDGET_TITLES`] until
/// [`lower_budget`] lowers it.
static BUDGET_FROM: AtomicU8 = AtomicU8::new(BUDGET_TITLES);
const BUDGET_TITLES: u8 = 0;
const BUDGET_ASKED: u8 = 1;
const BUDGET_AUTO: u8 = 2;

/// [`BUDGET_FROM`] in words, for the refusal line.
fn budget_from(from: u8) -> &'static str {
    match from {
        BUDGET_ASKED => "asked for at launch",
        BUDGET_AUTO => "automatic for this card's memory",
        _ => "the title's own",
    }
}

/// The budget the launch asked for (`cmac run --stream-budget`) takes
/// the place of the title's, with the category budgets lowered in its
/// ratio. Where the launch asked for none and the adapter's dedicated
/// memory is under 10 GiB, half the smaller of that and the
/// process's card budget is asked for instead ([`auto_stream_budget`]).
///
/// The title's budgets are constants its graphics init sets by the console
/// it sees (`xmem_set_stream_budgets`: the pool's and one for each
/// category), sized for a console's memory; it asks the system nothing.
/// The card's memory the layer takes for streamed textures and buffers
/// follows what the title streams, so a card with less memory than the
/// console needs the title to stream less, and the budgets are the title's
/// own means for that: its fit lowers the level caps of the lowest
/// priority owners of a category that is over its budget, and a hand-out
/// past the pool's is refused. Lowering the pool's alone would refuse
/// loads without telling the fit what to thin, hence the categories.
///
/// Called from [`open`]: the title's init calls the pager's init right
/// after it has set the budgets and has read the pool's for nothing but
/// that call's arguments, and no hand-out comes before it. A budget is a
/// multiple of 64 KiB, as the title counts its use (a small page is
/// refused where the use equals the budget). Only lower: one at or above
/// the title's leaves the title's.
fn lower_budget() {
    let asked = ASKED.load(Relaxed) & !0xFFFF;
    let from = if asked != 0 { BUDGET_ASKED } else { BUDGET_AUTO };
    let source = if asked != 0 { "--stream-budget" } else { "auto for this card's memory" };
    let physical = crate::host::host().map_or(0, |h| h.adapter_memory());
    let process = crate::cardmem::figures().map_or(0, |f| f.budget);
    let asked = auto_stream_budget(asked, process, physical, auto_half());
    if asked == 0 {
        return;
    }
    let t = title();
    // SAFETY: the title's pool budget, eight bytes in its mapped image.
    let own = unsafe { (t.budget as *const u64).read_volatile() };
    if own == 0 || asked >= own {
        tracing::warn!(
            asked_mb = asked >> 20,
            title_mb = own >> 20,
            "streamed memory: the budget asked for ({}) is not below the title's, which stays",
            source
        );
        return;
    }
    // SAFETY: the title's init thread is in the pager's init, before any
    // hand-out; the resolved counters and ten categories are live title memory.
    let Some(categories) = (unsafe { scale_categories(t, asked, small_keep()) }) else { return };
    let mb = |i: usize| categories.iter().map(|c| format!("{:.1}", c[i] as f64 / 1048576.0)).collect::<Vec<_>>().join(", ");
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 7bb2154, the phone/map/shirt
    // streaming fix (#2411): keep the title's native total pool and lower only the
    // category budgets. The total pool also admits loads the category fit cannot
    // thin (what a map or the phone needs to finish opening); lowered to a third of
    // an 8 GB card, those loads were refused and retried for good, and textures
    // stayed low or missing (since 2026-12-22 the target is half of it). The pool is the title's bookkeeping of the arena, not
    // the card's memory: the card's allocations still answer to the card's own
    // budget. `CMAC_STREAM_NATIVE_POOL=0` lowers the pool too, as before (2026-12-10).
    if native_pool() {
        tracing::info!(
            "streamed memory: the title's native total pool stays {} MB; category target {} MB ({}), its category \
             budgets from {} MB to {} MB (CMAC_STREAM_NATIVE_POOL)",
            own >> 20,
            asked >> 20,
            source,
            mb(0),
            mb(1)
        );
        return;
    }
    // SAFETY: the title's pool budget, as above.
    unsafe { (t.budget as *mut u64).write_volatile(asked) };
    BUDGET_FROM.store(from, Relaxed);
    tracing::info!(
        "streamed memory: the title's pool budget lowered from {} MB to {} MB ({}), its category budgets from {} MB to {} MB",
        own >> 20,
        asked >> 20,
        source,
        mb(0),
        mb(1)
    );
}

/// `CMAC_STREAM_NATIVE_POOL` (default on): [`lower_budget`] lowers only the
/// category budgets and leaves the title's total pool as it set it; `0` or
/// `off` lowers the pool as well, as before. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 7bb2154 (#2411), ported 2026-12-10.
fn native_pool() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_STREAM_NATIVE_POOL", "streamed memory keeps the title's native total pool")
}

/// Lowers the title's ten category budgets in the ratio of `asked` to its
/// total pool; returns each one's old and new budget, or `None` where
/// nothing is lowered (`asked` 0, the pool 0, or `asked` not below it). The
/// total pool itself is not written here. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 7bb2154 (#2411): split out of [`lower_budget`] so the
/// categories can be lowered alone, and tested (2026-12-10).
///
///
/// With `keep_small` ([`small_keep`]) a category of [`SMALL_CATEGORY`] or less
/// keeps the title's budget.
///
/// # Safety
/// The title's counters and category array are live, and its init is in the
/// pager's init, before any streaming worker can use them.
unsafe fn scale_categories(t: &Title, asked: u64, keep_small: bool) -> Option<[[u64; 2]; CATEGORIES]> {
    // SAFETY: the caller's live total pool counter.
    let own = unsafe { (t.budget as *const u64).read_volatile() };
    if asked == 0 || own == 0 || asked >= own {
        return None;
    }
    let mut categories = [[0u64; 2]; CATEGORIES];
    for (i, c) in categories.iter_mut().enumerate() {
        let at = (t.categories + i * 8) as *mut u64;
        // SAFETY: the title's ten budgets, eight bytes each, in its mapped
        // image; its init thread is in the pager's init and nothing reads
        // them before a hand-out.
        unsafe {
            c[0] = at.read_volatile();
            c[1] = if keep_small && c[0] <= SMALL_CATEGORY {
                c[0]
            } else {
                ((u128::from(c[0]) * u128::from(asked) / u128::from(own)) as u64) & !0xFFFF
            };
            at.write_volatile(c[1]);
        }
    }
    Some(categories)
}

/// A category budget of this much or less is not lowered ([`scale_categories`]). From larp-amd
/// (iceboerg00/larp-amd, GPL-3.0-or-later) 730235c, by larp-amd-fix after oloStar1337's analysis
/// (2026-12-10): lowering the title's four small categories (16, 8, 16 and 1 MB) in the pool's
/// ratio gained some 20 MB and starved what the map and the interface stream; with a lowered
/// stream budget the map and the pause menu stayed on a blue screen that never finished loading
/// on cards of 8 GB (larp-amd issue 376, an RX 7600 and an RX 6600 XT).
const SMALL_CATEGORY: u64 = 32 << 20;

/// Whether the small categories keep their budget where the others are lowered: on unless
/// `CMAC_STREAM_SMALL_KEEP=0`. (larp-amd 730235c has no switch; the switch is ours. Its other
/// half, a loan past a lowered pool while the title is paused, is not taken: the pool is not
/// lowered here, `CMAC_STREAM_NATIVE_POOL`.)
fn small_keep() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_STREAM_SMALL_KEEP", "streamed memory: categories of 32 MiB or less keep the title's budget")
}

/// Closes the arena open now, if any (vodka v0.9.0 105418f; the title opens
/// one a run, so this is for the tests and a second `xmem_pager_init`).
fn close_current_arena_locked(_lifecycle: &std::sync::MutexGuard<'_, ()>) {
    let prev = {
        let mut g = state();
        ARENA[1].store(0, Relaxed);
        RESERVED.store(0, Relaxed);
        ARENA[0].store(0, Relaxed);
        g.take()
    };
    // A batch still off-lock owns its pages until it ends: the old state may
    // hold the prefix of a block whose tail is being given back there. With
    // the state detached no other batch can start.
    wait_pending_decommits();
    drop(prev);
}

fn clear_arena() {
    let lifecycle = ARENA_LIFECYCLE.lock().unwrap_or_else(|e| e.into_inner());
    close_current_arena_locked(&lifecycle);
}

/// The arena `[base, base + len)` was reserved (in place of
/// `xmem_pager_init`): hand-outs come from it from now on.
pub fn open(base: usize, len: usize) {
    let pages = (len / PAGE) as u32;
    {
        let lifecycle = ARENA_LIFECYCLE.lock().unwrap_or_else(|e| e.into_inner());
        close_current_arena_locked(&lifecycle);
        let mut g = state();
        *g = Some(State::new(base, pages));
        RESERVED.store(len, Relaxed);
        ARENA[0].store(base, Relaxed);
        ARENA[1].store(pages as usize * PAGE, Relaxed);
    }
    lower_budget();
    raise::arm();
    hold::arm();
    tracing::debug!(
        base = format_args!("{base:#x}"),
        len = format_args!("{:#x}", pages as usize * PAGE),
        "streamed memory: the layer's allocator serves the pager's hand-outs from this arena (both of the pager's \
         windows)"
    );
    #[cfg(not(test))]
    tracing::info!(
        keep = keep_commit(),
        installed_mb = installed_memory().map_or(0, |b| b >> 20),
        cap_mb = cached_warm_cap() >> 20,
        "streamed memory: pages given back stay committed for reuse, up to the cap now (at most {} MB, less when \
         memory is short; CMAC_STREAM_KEEP_COMMIT)",
        if keep_commit() { WARM_CAP_KEEP >> 20 } else { WARM_CAP_OFF >> 20 }
    );
    // A structure buffer made before the range was known may meet it (counted).
    crate::rt::window_opened(base as u64, len as u64);
}

/// The arena of `len` bytes could not be reserved: the pager's windows
/// stay unset (said).
pub fn not_reserved(len: usize) {
    clear_arena();
    tracing::error!(
        len = format_args!("{len:#x}"),
        "streamed memory: the arena could not be reserved; the pager's windows stay unset"
    );
}

fn title() -> &'static Title {
    TITLE.get().expect("the allocator is installed before the title runs")
}

/// The title's lock, held while this lives. (A lifetime in place of
/// `'static` from vodka (skuza-oss/vodka, GPL-3.0-or-later) 7bb2154 (#2411),
/// so the tests can hold one over counters of their own; 2026-12-10.)
struct Locked<'a>(&'a Title);

impl Locked<'static> {
    fn take() -> Self {
        let t = title();
        // SAFETY: the title's lock function on its lock, as its pager calls it.
        let lock: extern "system" fn(usize) = unsafe { std::mem::transmute(t.lock_fn) };
        lock(t.lock);
        Locked(t)
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: as above.
        let unlock: extern "system" fn(usize) = unsafe { std::mem::transmute(self.0.unlock_fn) };
        unlock(self.0.lock);
    }
}

impl Locked<'_> {
    /// Whether `bytes` more of the title's count fit under its budget; if
    /// not, the title's starved flag is set and the refusal counted (as
    /// `said` bytes for the log). It checks bytes newly charged, not slots
    /// reused in a small page already counted. From vodka (skuza-oss/vodka,
    /// GPL-3.0-or-later) 7bb2154 (#2411): a new small page used to be refused
    /// only where the count stood exactly at the budget, and a map's blocks
    /// were counted after its hand-outs, so a map could pass the budget; now
    /// both ask this first (2026-12-10).
    fn allows(&self, bytes: u64, said: u64) -> bool {
        if self.used().checked_add(bytes).is_some_and(|used| used <= self.budget()) {
            return true;
        }
        self.starve();
        refuse(REFUSED_BUDGET, said);
        false
    }
    fn used(&self) -> u64 {
        // SAFETY: the title's counter, eight bytes in its image; written
        // under the lock this holds.
        unsafe { (self.0.used as *const u64).read_volatile() }
    }
    fn set_used(&self, v: u64) {
        // SAFETY: as above.
        unsafe { (self.0.used as *mut u64).write_volatile(v) }
    }
    /// `bytes` leave the title's count; said where it holds fewer, so that a
    /// bad counter never turns a release into a near-u64::MAX charge (vodka
    /// v0.9.0, adapted there from borxR's #1689, 2026-12-22).
    fn release_used(&self, bytes: u64) {
        let used = self.used();
        if bytes > used {
            breach(format_args!("release of {bytes} bytes exceeds the {used} bytes charged"));
        }
        self.set_used(used.saturating_sub(bytes));
    }
    fn budget(&self) -> u64 {
        // SAFETY: as above.
        unsafe { (self.0.budget as *const u64).read_volatile() }
    }
    fn starve(&self) {
        // SAFETY: the title's flag, a byte in its image.
        unsafe { (self.0.starved as *mut u8).write_volatile(1) }
    }
    fn peak(&self) {
        let used = self.used();
        // SAFETY: the title's peak, eight bytes in its image.
        unsafe {
            let peak = self.0.peak as *mut u64;
            if peak.read_volatile() < used {
                peak.write_volatile(used);
            }
        }
    }
}

/// What a block was handed out for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A resource map's virtual chunk: the CPU's.
    Cpu,
    /// A physical chunk: the GPU's.
    Gpu,
}

#[derive(Clone, Copy, Debug)]
struct Block {
    order: u8,
    kind: Kind,
    /// Its first pages that are committed and charged: its chunk's.
    committed: u32,
    /// Committed pages after those, kept from a longer chunk before it
    /// ([`keep_commit`]). Not charged to the title.
    tail: u32,
}

/// A small page: whether it holds GPU chunks, and which of its 16 slots are
/// handed out.
#[derive(Clone, Copy, Debug)]
struct Small {
    gpu: bool,
    used: u16,
    /// Slots given back while a storage read still wrote them, on a page
    /// other slots kept: not handed out until no read does
    /// ([`State::settle_slots`]). Only `used` is live. From vodka 0.8.0
    /// c21b51c (skuza-oss/vodka#4232 by v8816, GPL-3.0-or-later;
    /// `CMAC_PAGER_SLOT_REST`, 2026-12-19).
    resting: u16,
}

impl Small {
    /// The slots not free to hand out: live or resting.
    fn occupied(self) -> u16 {
        self.used | self.resting
    }
}

/// From vodka 0.8.0 c21b51c (skuza-oss/vodka#4232 by v8816): whether a
/// small page's slots given back while a storage read still writes them
/// rest until it does not (`CMAC_PAGER_SLOT_REST`, on unless `0`). Off: such
/// slots are handed out again at once, as before, and the read may write
/// into their next owner's memory (2026-12-19).
fn slot_rest() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !matches!(
            std::env::var("CMAC_PAGER_SLOT_REST").as_deref().map(str::trim),
            Ok("0" | "off" | "false")
        )
    })
}

/// The longest run of free slots in a small page's bitmap: its start and
/// length.
fn longest_free(used: u16) -> (u32, u32) {
    let (mut best, mut at, mut run) = ((0, 0), 0, 0);
    for slot in 0..16 {
        if used >> slot & 1 == 0 {
            if run == 0 {
                at = slot;
            }
            run += 1;
            if run > best.1 {
                best = (at, run);
            }
        } else {
            run = 0;
        }
    }
    best
}

/// The first run of `n` free slots in a small page's bitmap.
fn first_fit(used: u16, n: u32) -> Option<u32> {
    let mask = ((1u32 << n) - 1) as u16;
    (0..=16 - n).find(|&slot| used & (mask << slot) == 0)
}

/// The buddy allocator over the arena's pages: free blocks by order, each
/// at a page aligned to its size.
struct Buddy {
    free: Vec<BTreeSet<u32>>,
}

impl Buddy {
    fn new(pages: u32, reserved: impl Iterator<Item = u32>) -> Buddy {
        let mut free = vec![BTreeSet::new(); MAX_ORDER + 1];
        let mut at = 0u32;
        // Cover each free interval between the sorted, already committed pages.
        for end in reserved.chain(std::iter::once(pages)) {
            while at < end {
                let order = at.trailing_zeros().min((end - at).ilog2()).min(MAX_ORDER as u32);
                free[order as usize].insert(at);
                at += 1 << order;
            }
            at = end.saturating_add(1);
        }
        Buddy { free }
    }

    /// A block of 2^`order` pages: the lowest free one that fits.
    fn take(&mut self, order: usize) -> Option<u32> {
        let (mut k, at) =
            (order..=MAX_ORDER).filter_map(|k| Some((k, *self.free[k].first()?))).min_by_key(|&(_, at)| at)?;
        self.free[k].remove(&at);
        while k > order {
            k -= 1;
            self.free[k].insert(at + (1 << k));
        }
        Some(at)
    }

    fn give(&mut self, mut at: u32, mut order: usize) {
        while order < MAX_ORDER {
            let buddy = at ^ (1 << order);
            if !self.free[order].remove(&buddy) {
                break;
            }
            at = at.min(buddy);
            order += 1;
        }
        self.free[order].insert(at);
    }
}

/// The order of the block for `bytes`: the power of two of pages that holds
/// them.
fn order_for(bytes: u64) -> usize {
    let pages = bytes.div_ceil(PAGE as u64).max(1);
    pages.next_power_of_two().trailing_zeros() as usize
}

fn round64k(bytes: u64) -> u64 {
    bytes.wrapping_add(0xFFFF) & !0xFFFF
}

struct State {
    base: usize,
    pages: u32,
    buddy: Buddy,
    /// Live blocks by first page.
    blocks: BTreeMap<u32, Block>,
    /// Small pages by page, and per class (CPU 0, GPU 1) and longest free
    /// run (1 to 16) the pages that have it.
    small: BTreeMap<u32, Small>,
    runs: [[BTreeSet<u32>; 17]; 2],
    /// Blocks given back while a storage read still wrote them (first
    /// page, order and committed pages): free again once it does not
    /// ([`State::settle_for_take`]).
    resting: Vec<(u32, usize, u32)>,
    /// Small pages with at least one resting slot ([`Small::resting`]),
    /// once each (vodka 0.8.0 c21b51c, 2026-12-19).
    resting_small: Vec<u32>,
    /// Pages inherited from earlier reservations ([`RETIRED_PAGES`]). Drained
    /// through a decommit before reuse, since a fresh reservation can have
    /// the same address.
    inherited: Vec<u32>,
    /// What is handed out, by the allocator's own count: blocks of chunks
    /// (their chunks' bytes rounded to 64 KiB), small pages (64 KiB each).
    counted: u64,
    arena_gen: u64,
    warm: WarmPool,
    /// Bytes of live blocks' kept tails, within the pool's cap.
    tail_bytes: u64,
    /// Sampled outside both locks at the start of each map operation.
    warm_cap: u64,
    pending_decommits: Vec<PendingDecommit>,
    /// Tail start -> prefix returned while its trim was outside STATE.
    trimming: BTreeMap<u32, Option<(u32, usize, u32)>>,
}

/// One pass over a resource map ([`alloc_map`]).
#[derive(Default)]
struct Attempt {
    allow_reclaim: bool,
    used_warm: bool,
    /// The classes (CPU 0, GPU 1) whose resting slots were asked about.
    checked_slots: [bool; 2],
}

/// Why a hand-out got nothing. The two refusals were counted ([`refuse`]).
#[derive(Debug)]
enum TakeError {
    Budget,
    NoRoom,
    /// Warm blocks are in the way of a block of this order.
    ReclaimAndRetry(usize),
}

/// Settles resting blocks in place, keeping the vector's allocation for later waits.
fn settle_resting(
    resting: &mut Vec<(u32, usize, u32)>,
    mut written: impl FnMut(u32, usize) -> bool,
    mut release: impl FnMut(u32, usize, u32),
) {
    let mut i = 0;
    while i < resting.len() {
        let (page, order, committed) = resting[i];
        if written(page, order) {
            i += 1;
        } else {
            // Resting ranges are independent; their order does not affect release.
            resting.swap_remove(i);
            release(page, order, committed);
        }
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Skips a busy pager on the sweep under low memory, and stages at most 16
/// calls.
fn reclaim_kept() {
    let pending = {
        let Ok(mut guard) = STATE.try_lock() else { return };
        let Some(st) = guard.as_mut() else { return };
        st.settle_inherited(16);
        for _ in st.pending_decommits.len()..16 {
            if !st.warm.evict_oldest(&mut st.pending_decommits) {
                break;
            }
        }
        st.trim_tails(0, 16usize.saturating_sub(st.pending_decommits.len()));
        st.take_pending_up_to(16)
    };
    finish_decommits(pending);
}

impl Drop for State {
    fn drop(&mut self) {
        // The lifecycle lock excludes a reopen. The old state has already
        // been detached from STATE and needs no buddy returns.
        debug_assert_eq!(ACTIVE_DECOMMITS.load(Ordering::Acquire), 0, "a batch still owns pages of this arena");
        self.resting.extend(self.trimming.values().flatten().copied());
        self.resting.extend(self.inherited.drain(..).map(|page| (page, 0, 1)));
        for (page, order, committed) in self.resting.drain(..) {
            if Self::written_at(self.base, page, order) {
                retire_pages(self.base, page, committed);
            } else {
                // Just these pages, not the whole block: a tail whose trim
                // failed is retired on its own.
                self.pending_decommits.push(PendingDecommit { page, order: None, committed });
            }
        }
        // These pages still have owners, whose memory stays as it is. Only
        // keep a destination out of an arena opened over it.
        for page in self.resting_small.drain(..) {
            if Self::written_at(self.base, page, 0) {
                retire_pages(self.base, page, 1);
            }
        }
        self.warm.evict_over(0, &mut self.pending_decommits);
        self.trim_tails(0, usize::MAX);
        decommit_items(self.base, &mut self.pending_decommits);
        for item in self.pending_decommits.drain(..).filter(|item| item.committed != 0) {
            retire_pages(self.base, item.page, item.committed);
        }
    }
}

impl State {
    fn new(base: usize, pages: u32) -> State {
        // Reservations are PAGE-aligned. Split at page granularity so even
        // a shifted or smaller window inherits exactly its overlapping pages.
        let mut retired = RETIRED_PAGES.lock().unwrap_or_else(|e| e.into_inner());
        let inherited: Vec<_> = retired
            .range(base..base + pages as usize * PAGE)
            .map(|&at| ((at - base) / PAGE) as u32)
            .collect();
        for &page in &inherited {
            retired.remove(&(base + page as usize * PAGE));
        }
        drop(retired);
        State {
            base,
            pages,
            buddy: Buddy::new(pages, inherited.iter().copied()),
            blocks: BTreeMap::new(),
            small: BTreeMap::new(),
            runs: std::array::from_fn(|_| std::array::from_fn(|_| BTreeSet::new())),
            resting: Vec::new(),
            resting_small: Vec::new(),
            inherited,
            counted: 0,
            arena_gen: ARENA_GEN.fetch_add(1, Ordering::AcqRel),
            warm: WarmPool::default(),
            tail_bytes: 0,
            warm_cap: WARM_CAP_NORMAL,
            pending_decommits: Vec::new(),
            trimming: BTreeMap::new(),
        }
    }

    fn take_pending(&mut self) -> Option<PendingBatch> {
        self.take_pending_up_to(usize::MAX)
    }

    fn take_pending_up_to(&mut self, limit: usize) -> Option<PendingBatch> {
        if self.pending_decommits.is_empty() {
            return None;
        }
        let items = if self.pending_decommits.len() <= limit {
            std::mem::take(&mut self.pending_decommits)
        } else {
            self.pending_decommits.drain(..limit).collect()
        };
        for item in &items {
            if item.order.is_none() {
                self.trimming.insert(item.page, None);
            }
        }
        Some(PendingBatch { base: self.base, arena_gen: self.arena_gen, items, _guard: DecommitGuard::acquire() })
    }

    /// Absorbs an unstarted trim on rollback or a failed trim on release.
    fn absorb_pending_tail(&mut self, page: u32, order: usize, committed: u32) -> u32 {
        if committed == 1 << order {
            return committed;
        }
        let Some(tail_start) = page.checked_add(committed) else {
            return committed;
        };
        let block_end = page.saturating_add(1u32 << order);
        let Some(idx) = self.pending_decommits.iter().position(|item| {
            item.order.is_none()
                && item.page == tail_start
                && item.page.checked_add(item.committed).is_some_and(|end| end <= block_end)
        }) else {
            return committed;
        };
        let tail = self.pending_decommits.swap_remove(idx);
        committed.saturating_add(tail.committed)
    }

    fn address(&self, page: u32) -> usize {
        self.base + page as usize * PAGE
    }

    /// The arena page of `address`, if it lies in the arena.
    fn page_of(&self, address: usize) -> Option<u32> {
        let off = address.checked_sub(self.base)?;
        let page = u32::try_from(off / PAGE).ok()?;
        (page < self.pages).then_some(page)
    }

    /// Whether a storage read still writes the block of 2^`order` pages at
    /// `page`. Asks the scheduler's destination index with the allocator's
    /// lock held: counted, with its time.
    fn written(&self, page: u32, order: usize) -> bool {
        Self::written_at(self.base, page, order)
    }

    fn written_at(base: usize, page: u32, order: usize) -> bool {
        Self::written_range(base + page as usize * PAGE, PAGE << order)
    }

    /// Whether a storage read still writes `[at, at + len)` (vodka 0.8.0
    /// c21b51c: any range, for slots too).
    fn written_range(at: usize, len: usize) -> bool {
        let Some(f) = IN_FLIGHT.get() else { return false };
        let started = std::time::Instant::now();
        let written = f(at, len);
        add(IN_FLIGHT_ASKS, 1);
        add(IN_FLIGHT_NS, started.elapsed().as_nanos() as u64);
        written
    }

    /// A block nothing holds any more, its first `committed` pages committed,
    /// goes to the warm pool, or to the system and the buddy where it alone
    /// is past the cap. Never cache, decommit or recycle a destination while
    /// storage writes it: such a block rests as it is.
    fn give(&mut self, page: u32, order: usize, committed: u32) {
        // A failed trim can be retried while the map's owner is freeing it.
        // Never let a growing reuse race VirtualFree on that same tail.
        if committed < 1 << order
            && let Some(prefix) = self.trimming.get_mut(&(page + committed))
        {
            *prefix = Some((page, order, committed));
            return;
        }
        let committed = self.absorb_pending_tail(page, order, committed);
        if self.written(page, order) {
            self.resting.push((page, order, committed));
            add(RESTED, 1);
        } else if u64::from(committed) * PAGE as u64 > self.warm_cap {
            self.pending_decommits.push(PendingDecommit { page, order: Some(order), committed });
        } else {
            self.warm.push(page, order, committed);
        }
    }

    /// Brings what is kept for reuse under `cap`: live blocks' tails past
    /// their share go, then the oldest warm blocks.
    fn enforce_cap(&mut self, cap: u64) {
        self.trim_tails(cap / TAIL_SHARE, usize::MAX);
        self.warm.evict_over(cap.saturating_sub(self.tail_bytes), &mut self.pending_decommits);
    }

    /// Stages decommits of live blocks' tails, at most `calls` of them, until
    /// no more than `cap` bytes are kept. Nothing writes a tail: a block is
    /// only reused once no storage read writes any of it.
    fn trim_tails(&mut self, cap: u64, calls: usize) {
        if self.tail_bytes <= cap {
            return;
        }
        for (&page, b) in self.blocks.iter_mut().filter(|(_, b)| b.tail != 0).take(calls) {
            if self.tail_bytes <= cap {
                break;
            }
            let committed = std::mem::take(&mut b.tail);
            self.tail_bytes -= u64::from(committed) * PAGE as u64;
            self.pending_decommits.push(PendingDecommit { page: page + b.committed, order: None, committed });
        }
    }

    /// Makes room for a block of 2^`order` pages: evicts the warm blocks of
    /// the one aligned window that holds only warm and free pages, and of
    /// several the one with the least committed. False if there is none.
    fn reclaim_window(&mut self, order: usize) -> bool {
        let size = 1u32 << order;
        let window = |page: u32| page & !(size - 1);
        // Warm and committed pages by window.
        let mut windows = BTreeMap::<u32, (u32, u32)>::new();
        for (k, blocks) in self.warm.by_order.iter().enumerate() {
            for b in blocks {
                let w = windows.entry(window(b.page)).or_default();
                w.0 += (1u32 << k).min(size);
                w.1 += b.committed;
            }
        }
        let Some((&at, _)) = windows
            .iter()
            .filter(|&(&at, &(warm, _))| {
                let free: usize =
                    self.buddy.free[..order].iter().enumerate().map(|(k, free)| free.range(at..at + size).count() << k).sum();
                warm as usize + free == size as usize
            })
            .min_by_key(|&(_, &(_, committed))| committed)
        else {
            return false;
        };
        for (k, blocks) in self.warm.by_order.iter_mut().enumerate() {
            blocks.retain(|b| {
                if window(b.page) != at {
                    return true;
                }
                self.warm.bytes -= u64::from(b.committed) * PAGE as u64;
                self.pending_decommits.push(PendingDecommit { page: b.page, order: Some(k), committed: b.committed });
                warm_count(WARM_EVICTED);
                false
            });
        }
        true
    }

    fn settle_inherited(&mut self, limit: usize) {
        self.inherited.retain(|&page| {
            if self.pending_decommits.len() >= limit || Self::written_at(self.base, page, 0) {
                return true;
            }
            self.pending_decommits.push(PendingDecommit { page, order: Some(0), committed: 1 });
            false
        });
    }

    /// The resting blocks whose reads are done go to the warm pool.
    fn settle_for_take(&mut self) {
        self.settle_inherited(usize::MAX);
        let base = self.base;
        settle_resting(
            &mut self.resting,
            |page, order| Self::written_at(base, page, order),
            |page, order, committed| self.warm.push(page, order, committed),
        );
    }

    /// The first page of a block of 2^`order` with `needed` pages committed,
    /// and the committed pages it keeps after those.
    fn take_pages(&mut self, order: usize, needed: u32, attempt: &mut Attempt) -> Result<(u32, u32), TakeError> {
        // A matching block can be reused immediately even on a cap step-down.
        self.settle_for_take();
        let hit = if keep_commit() { self.warm.pop_fitting(order, needed) } else { self.warm.pop_for(order) };
        self.enforce_cap(self.warm_cap);
        if let Some(WarmBlock { page, committed, .. }) = hit {
            warm_count(WARM_HITS);
            attempt.used_warm = true;
            if committed < needed {
                if !self.commit(page + committed, needed - committed) {
                    self.pending_decommits.push(PendingDecommit { page, order: Some(order), committed });
                    return Err(TakeError::NoRoom);
                }
            } else if committed > needed {
                let tail = committed - needed;
                let bytes = self.tail_bytes + u64::from(tail) * PAGE as u64;
                if keep_commit() && bytes <= self.warm_cap / TAIL_SHARE && self.warm.bytes + bytes <= self.warm_cap {
                    return Ok((page, tail));
                }
                // Only the tail is decommitted. The buddy still belongs to
                // the live prefix, unless rollback absorbs the trim first.
                self.pending_decommits.push(PendingDecommit { page: page + needed, order: None, committed: tail });
            }
            return Ok((page, 0));
        }
        warm_count(WARM_MISSES);
        let Some(page) = self.buddy.take(order) else {
            // An earlier warm hit can itself prevent buddy coalescing.
            if attempt.allow_reclaim
                && (1u32 << order) <= self.pages
                && (attempt.used_warm
                    || self.warm.bytes != 0
                    || self.pending_decommits.iter().any(|p| p.order.is_some()))
            {
                return Err(TakeError::ReclaimAndRetry(order));
            }
            return Err(TakeError::NoRoom);
        };
        if !self.commit(page, needed) {
            self.buddy.give(page, order);
            return Err(TakeError::NoRoom);
        }
        Ok((page, 0))
    }

    /// Commits `pages` pages from `page`, none of them committed (the tail of
    /// a growing block too); false if the host refused.
    fn commit(&self, page: u32, pages: u32) -> bool {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, PAGE_READWRITE, VirtualAlloc};
        let _zone = cmac_tracy::zone_fine!("streamed: arena pages committed");
        let started = std::time::Instant::now();
        let (at, len) = (self.address(page), pages as usize * PAGE);
        // SAFETY: inside the arena's reservation, which is ours.
        let done = unsafe { VirtualAlloc(at as *const _, len, MEM_COMMIT, PAGE_READWRITE) };
        add(SYSTEM_NS, started.elapsed().as_nanos() as u64);
        if done.is_null() {
            tracing::error!(
                at = format_args!("{at:#x}"),
                len = format_args!("{len:#x}"),
                error = std::io::Error::last_os_error().to_string(),
                "streamed memory: the host refused to commit pages of the arena; the hand-out is refused"
            );
            return false;
        }
        add(COMMITS, 1);
        COMMITTED.fetch_add(len as u64, Relaxed);
        true
    }

    /// Decommits `pages` pages from `page`, of which `committed` were.
    /// Refused (said): they stay committed and counted.
    fn decommit_at(base: usize, page: u32, pages: u32, committed: u32) -> bool {
        use windows_sys::Win32::System::Memory::{MEM_DECOMMIT, VirtualFree};
        #[cfg(test)]
        if tests::FAIL_DECOMMIT.swap(false, Relaxed) {
            return false;
        }
        let _zone = cmac_tracy::zone_fine!("streamed: arena pages decommitted");
        let started = std::time::Instant::now();
        let (at, len) = (base + page as usize * PAGE, pages as usize * PAGE);
        // SAFETY: pages of the arena's reservation that nothing is handed
        // out in and no storage read writes (`give`, `settle_for_take`).
        let done = crate::vmcalls::timed(|| unsafe { VirtualFree(at as *mut _, len, MEM_DECOMMIT) }, |_| crate::vmcalls::Vm::GivenBack) != 0;
        add(SYSTEM_NS, started.elapsed().as_nanos() as u64);
        if !done {
            tracing::error!(
                at = format_args!("{at:#x}"),
                len = format_args!("{len:#x}"),
                error = std::io::Error::last_os_error().to_string(),
                "streamed memory: the host refused to decommit pages of the arena; they stay committed"
            );
            return false;
        }
        add(DECOMMITS, 1);
        COMMITTED.fetch_sub(u64::from(committed) * PAGE as u64, Relaxed);
        true
    }

    /// A block that holds `bytes`, handed out as `kind`: it counts `bytes`
    /// (a multiple of 64 KiB). The buddy reserves a power of two of pages,
    /// but only those covering the chunk are committed and charged.
    fn block(&mut self, bytes: u64, kind: Kind, attempt: &mut Attempt) -> Result<usize, TakeError> {
        let order = order_for(bytes);
        let committed = (round64k(bytes) / PAGE as u64) as u32;
        let taken = if order > MAX_ORDER { Err(TakeError::NoRoom) } else { self.take_pages(order, committed, attempt) };
        let (page, tail) = taken.inspect_err(|e| {
            if matches!(e, TakeError::NoRoom) {
                refuse(REFUSED_ROOM, round64k(bytes));
            }
        })?;
        self.blocks.insert(page, Block { order: order as u8, kind, committed, tail });
        self.tail_bytes += u64::from(tail) * PAGE as u64;
        self.counted += round64k(bytes);
        Ok(self.address(page))
    }

    /// Gives back the block at `address` that was handed out as `kind` for
    /// `bytes`: its bytes counted, or None (said) if no such block is live.
    fn unblock(&mut self, address: usize, bytes: u64, kind: Kind, what: &str) -> Option<Block> {
        let page = self.page_of(address).filter(|&p| self.address(p) == address);
        let Some((page, b)) = page.and_then(|p| Some((p, *self.blocks.get(&p)?))) else {
            breach(format_args!("{what}: {address:#x}+{bytes:#x} is no block handed out; nothing is given back"));
            return None;
        };
        if b.kind != kind || (PAGE << b.order) < round64k(bytes) as usize {
            breach(format_args!(
                "{what}: {address:#x}+{bytes:#x} does not match the block handed out there ({:?}, {:#x} bytes); \
                 nothing is given back",
                b.kind,
                PAGE << b.order
            ));
            return None;
        }
        self.blocks.remove(&page);
        self.tail_bytes -= u64::from(b.tail) * PAGE as u64;
        self.give(page, b.order as usize, b.committed + b.tail);
        self.counted = self.counted.saturating_sub(round64k(bytes));
        // The buffers whose memory lies in it have their pieces released, and the
        // ray-tracing structures named in it end.
        crate::pieces::released(address, PAGE << b.order);
        crate::rt::released(address, PAGE << b.order);
        Some(b)
    }

    fn index(&mut self, page: u32, s: Small, on: bool) {
        let occupied = s.occupied();
        let run = if occupied == u16::MAX { 0 } else { longest_free(occupied).1 } as usize;
        if run == 0 {
            return;
        }
        let set = &mut self.runs[usize::from(s.gpu)][run];
        if on {
            set.insert(page);
        } else {
            set.remove(&page);
        }
    }

    fn set_small(&mut self, page: u32, s: Small) {
        if let Some(old) = self.small.insert(page, s) {
            self.index(page, old, false);
        }
        self.index(page, s, true);
    }

    /// `n` slots (1 to 16) in a small page of the class, from an existing
    /// page if one has them; a new page adds 64 KiB to the title's count,
    /// unless it stands at the budget.
    fn slots(&mut self, t: &Locked, n: u32, gpu: bool, attempt: &mut Attempt) -> Result<usize, TakeError> {
        if n <= 15 {
            let class = usize::from(gpu);
            let mut found = self.page_with_run(n, gpu);
            // From vodka 0.8.0 c21b51c: each ask takes the storage
            // scheduler's lock under ours, so resting slots are looked at
            // only when the class would need another page (2026-12-19), once
            // per map.
            if found.is_none() && !self.resting_small.is_empty() && !attempt.checked_slots[class] {
                attempt.checked_slots[class] = true;
                self.settle_slots(gpu);
                found = self.page_with_run(n, gpu);
            }
            if let Some(page) = found {
                let mut s = self.small[&page];
                let slot = first_fit(s.occupied(), n).expect("a page indexed by its longest free run has it");
                s.used |= (((1u32 << n) - 1) as u16) << slot;
                self.set_small(page, s);
                return Ok(self.address(page) + slot as usize * SLOT);
            }
        }
        let asked = u64::from(n) * SLOT as u64;
        // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 7bb2154 (#2411): the new
        // page's 64 KiB must fit under the budget (was: refused only at exactly
        // the budget), so a map's small pages cannot take the count past it
        // (2026-12-10).
        if !t.allows(PAGE as u64, asked) {
            return Err(TakeError::Budget);
        }
        let (page, _) = self.take_pages(0, 1, attempt).inspect_err(|e| {
            if matches!(e, TakeError::NoRoom) {
                refuse(REFUSED_ROOM, asked);
            }
        })?;
        t.set_used(t.used() + PAGE as u64);
        self.counted += PAGE as u64;
        self.set_small(page, Small { gpu, used: ((1u32 << n) - 1) as u16, resting: 0 });
        add(SMALL_PAGES, 1);
        Ok(self.address(page))
    }

    /// The lowest small page of the class with `n` free slots in a row.
    fn page_with_run(&self, n: u32, gpu: bool) -> Option<u32> {
        (n as usize..=16).filter_map(|run| self.runs[usize::from(gpu)][run].first().copied()).min()
    }

    /// The slots of `mask` (not 0) on `page` a storage read still writes.
    /// The reads answer for themselves, so overlapping, failed and
    /// cancelled ones need no count here; the range is split only if some
    /// of it is written (vodka 0.8.0 c21b51c, 2026-12-19).
    fn written_slots(&self, page: u32, mask: u16) -> u16 {
        debug_assert_ne!(mask, 0);
        let base = self.address(page);
        let first = mask.trailing_zeros() as usize;
        let end = 16 - mask.leading_zeros() as usize;
        if !Self::written_range(base + first * SLOT, (end - first) * SLOT) {
            return 0;
        }
        if end == first + 1 {
            return mask;
        }
        let mut written = 0;
        for i in first..end {
            let bit = 1 << i;
            if mask & bit != 0 && Self::written_range(base + i * SLOT, SLOT) {
                written |= bit;
            }
        }
        written
    }

    /// The class's resting slots that no read writes any more are free
    /// again (vodka 0.8.0 c21b51c, 2026-12-19).
    fn settle_slots(&mut self, gpu: bool) {
        let mut pages = std::mem::take(&mut self.resting_small);
        pages.retain(|&page| {
            let Some(&s) = self.small.get(&page) else { return false };
            let mut s = s;
            if s.gpu == gpu && s.resting != 0 {
                let still = self.written_slots(page, s.resting);
                if still != s.resting {
                    s.resting = still;
                    self.set_small(page, s);
                }
            }
            s.resting != 0
        });
        self.resting_small = pages;
    }

    /// Gives back `n` slots from `address` (the title's
    /// `xmem_pager_free_small`): a page handed out as a one-page block
    /// becomes a small page first, all of its slots handed out; a small page
    /// emptied goes back, and takes 64 KiB from the title's count. Returns the
    /// resulting contiguous free slot run on the touched small-page class.
    ///
    /// A refused map's slots were never `published` to the title: no read
    /// can have been aimed at them (vodka 0.8.0 c21b51c). GPU slots given
    /// back are added to `ranges` (address, bytes): they can be handed out
    /// again before their page goes back (vodka v0.9.0 136d72f).
    fn unslot(
        &mut self,
        t: &Locked,
        address: usize,
        n: u32,
        what: &str,
        ranges: Option<&mut Vec<(u64, u64)>>,
        published: bool,
    ) -> FreedSlots {
        let Some(page) = self.page_of(address) else {
            breach(format_args!("{what}: {address:#x} is outside the arena; nothing is given back"));
            return FreedSlots::default();
        };
        let slot = ((address - self.address(page)) / SLOT) as u32;
        // (Tidied for the code checker, 2026-12-07: same behaviour.)
        if n == 0 || slot + n > 16 || !address.is_multiple_of(SLOT) {
            breach(format_args!(
                "{what}: {n} slots from {address:#x} do not lie in one small page; nothing is given back"
            ));
            return FreedSlots::default();
        }
        if !self.small.contains_key(&page) {
            match self.blocks.get(&page) {
                Some(b) if b.order == 0 => {
                    let gpu = b.kind == Kind::Gpu;
                    self.blocks.remove(&page);
                    // Its 64 KiB stay counted, as the small page's.
                    self.set_small(page, Small { gpu, used: u16::MAX, resting: 0 });
                    add(MADE_SMALL, 1);
                }
                _ => {
                    breach(format_args!(
                        "{what}: {n} slots from {address:#x}, a page that is no small page; nothing is given back"
                    ));
                    return FreedSlots::default();
                }
            }
        }
        let mut s = self.small[&page];
        let mask = (((1u32 << n) - 1) as u16) << slot;
        if s.used & mask != mask {
            breach(format_args!(
                "{what}: {n} slots from {address:#x}, of which some were not handed out (page {:#06x}); nothing is \
                 given back",
                s.used
            ));
            return FreedSlots::default();
        }
        s.used &= !mask;
        if s.gpu && let Some(ranges) = ranges {
            ranges.push((address as u64, u64::from(n) * SLOT as u64));
        }
        // The buffers whose memory lies in the slots have their pieces
        // released, and the ray-tracing structures named in them end.
        crate::pieces::released(address, (n as usize) << 12);
        crate::rt::released(address, (n as usize) << 12);
        if s.used != 0 {
            // From vodka 0.8.0 c21b51c: slots a storage read still writes
            // rest while other slots keep the page (2026-12-19).
            let written = if published && slot_rest() { self.written_slots(page, mask) } else { 0 };
            if written != 0 {
                if s.resting == 0 {
                    self.resting_small.push(page);
                }
                s.resting |= written;
                add(RESTED_SLOTS, u64::from(written.count_ones()));
            }
            self.set_small(page, s);
            return FreedSlots::single(s.gpu, longest_free(s.occupied()).1);
        }
        // The whole page goes through `give`'s check of the whole block.
        if s.resting != 0 {
            self.resting_small.retain(|&p| p != page);
        }
        self.index(page, self.small[&page], false);
        self.small.remove(&page);
        self.give(page, 0, 1);
        t.release_used(PAGE as u64);
        self.counted = self.counted.saturating_sub(PAGE as u64);
        add(SMALL_EMPTIED, 1);
        // The title's pager unmaps it for both processors.
        let at = self.address(page);
        crate::texevents::unmapped(at, PAGE);
        FreedSlots::single(s.gpu, MAX_REUSABLE_SLOTS as u32)
    }
}

/// A chunk of a resource map, 24 bytes from +16: `{source, destination,
/// size}`; the virtual chunks first.
///
/// # Safety
/// `map` is a live resource map with at least `i + 1` chunks.
unsafe fn chunk(map: *mut u8, i: usize) -> *mut u64 {
    // SAFETY: by the contract.
    unsafe { map.add(16 + 24 * i).cast::<u64>() }
}

/// Maximum contiguous slot run that can fit inside an already-charged small
/// page. A 16-slot request (`61441` bytes) always needs a fresh 64 KiB page
/// and therefore waits on [`BUDGET_FREE`] rather than slot releases.
const MAX_REUSABLE_SLOTS: usize = 15;
const REFUSAL_KINDS: usize = 1 + 2 * MAX_REUSABLE_SLOTS;

/// Largest contiguous free slot run left in a small page touched by
/// [`free_map`], split by CPU (`gpu = false`) and GPU (`gpu = true`) class.
#[derive(Clone, Copy, Default)]
struct FreedSlots {
    cpu_run: u32,
    gpu_run: u32,
}

impl FreedSlots {
    fn single(gpu: bool, run: u32) -> Self {
        if gpu {
            Self { cpu_run: 0, gpu_run: run }
        } else {
            Self { cpu_run: run, gpu_run: 0 }
        }
    }

    fn merge(&mut self, other: Self) {
        self.cpu_run = self.cpu_run.max(other.cpu_run);
        self.gpu_run = self.gpu_run.max(other.gpu_run);
    }
}

/// Generation and condvar family woken by [`free_map`] after releasing the
/// title's pager lock. Keeping separate signals for budget headroom and
/// per-class/per-run small-page slot availability stops unrelated slot churn
/// from waking or resetting budget-refused or other-class retries.
struct FreeSignal<const N: usize> {
    generations: [AtomicU64; N],
    waiters: [AtomicUsize; N],
    wait: (Mutex<u64>, Condvar),
}

impl<const N: usize> FreeSignal<N> {
    const fn new() -> Self {
        Self {
            generations: [const { AtomicU64::new(0) }; N],
            waiters: [const { AtomicUsize::new(0) }; N],
            wait: (Mutex::new(0), Condvar::new()),
        }
    }

    fn epoch(&self, idx: usize) -> u64 {
        self.generations[idx].load(Ordering::Acquire)
    }

    fn notify_up_to(&self, count: usize) {
        let limit = count.min(N);
        if limit == 0 {
            return;
        }
        let mut last = 0u64;
        for g in &self.generations[..limit] {
            last = g.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        }
        if self.waiters[..limit].iter().any(|w| w.load(Ordering::SeqCst) != 0) {
            let mut guard = self.wait.0.lock().unwrap_or_else(|e| e.into_inner());
            *guard = last;
            self.wait.1.notify_all();
        }
    }

    fn wait_timeout_with_hook(
        &self,
        idx: usize,
        epoch: u64,
        backoff: Duration,
        on_enter_wait: impl FnOnce(),
    ) {
        let guard = self.wait.0.lock().unwrap_or_else(|e| e.into_inner());
        let waiter = WaiterGuard::enter(&self.waiters[idx]);
        if self.generations[idx].load(Ordering::SeqCst) == epoch {
            on_enter_wait();
            let (guard, _) = self
                .wait
                .1
                .wait_timeout_while(guard, backoff, |_| self.generations[idx].load(Ordering::Acquire) == epoch)
                .unwrap_or_else(|e| e.into_inner());
            drop(waiter);
            drop(guard);
        } else {
            drop(waiter);
            drop(guard);
        }
    }
}

/// Bumped only when [`free_map`] lowers `g_mem_stream_pool_used` (charged
/// pool bytes returned); used by budget-refused allocations, whole-block
/// refusals, and 16-slot requests that always require a new 64 KiB page.
static BUDGET_FREE: FreeSignal<1> = FreeSignal::new();
/// Bumped per contiguous slot run `1..=15` when a CPU small page releases
/// slots (up to its resulting longest free run) or when budget headroom is
/// freed (all runs `1..=15`, since a new small page can now be allocated).
static CPU_SLOT_FREE: FreeSignal<MAX_REUSABLE_SLOTS> = FreeSignal::new();
/// Same as [`CPU_SLOT_FREE`] for GPU small pages.
static GPU_SLOT_FREE: FreeSignal<MAX_REUSABLE_SLOTS> = FreeSignal::new();

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RefusalKind {
    Budget,
    CpuSlots(u32),
    GpuSlots(u32),
}

impl RefusalKind {
    fn for_failed_chunk(size: u64, gpu: bool) -> Self {
        if size >= BIG {
            return Self::Budget;
        }
        let slots = slots_for(size);
        if slots > MAX_REUSABLE_SLOTS as u32 {
            return Self::Budget;
        }
        if gpu { Self::GpuSlots(slots) } else { Self::CpuSlots(slots) }
    }

    fn slot_index(n: u32) -> usize {
        (n as usize).saturating_sub(1).min(MAX_REUSABLE_SLOTS - 1)
    }

    fn spin_index(self) -> usize {
        match self {
            Self::Budget => 0,
            Self::CpuSlots(n) => 1 + Self::slot_index(n),
            Self::GpuSlots(n) => 1 + MAX_REUSABLE_SLOTS + Self::slot_index(n),
        }
    }

    fn epoch(self) -> u64 {
        match self {
            Self::Budget => BUDGET_FREE.epoch(0),
            Self::CpuSlots(n) => CPU_SLOT_FREE.epoch(Self::slot_index(n)),
            Self::GpuSlots(n) => GPU_SLOT_FREE.epoch(Self::slot_index(n)),
        }
    }

    fn wait_timeout_with_hook(self, epoch: u64, backoff: Duration, on_enter_wait: impl FnOnce()) {
        match self {
            Self::Budget => BUDGET_FREE.wait_timeout_with_hook(0, epoch, backoff, on_enter_wait),
            Self::CpuSlots(n) => {
                CPU_SLOT_FREE.wait_timeout_with_hook(Self::slot_index(n), epoch, backoff, on_enter_wait)
            }
            Self::GpuSlots(n) => {
                GPU_SLOT_FREE.wait_timeout_with_hook(Self::slot_index(n), epoch, backoff, on_enter_wait)
            }
        }
    }
}

/// Consecutive refusals on one thread without a matching [`free_map`] signal
/// before parking; short bursts (e.g. probing candidate LOD/mip sizes) return
/// immediately with zero wait.
const REFUSAL_SPIN_THRESHOLD: u32 = 16;
/// Upper bound on a single refusal park if no matching [`free_map`] arrives sooner.
const REFUSAL_BACKOFF: Duration = Duration::from_millis(1);

fn notify_freed(freed_budget: bool, freed_slots: FreedSlots) {
    if freed_budget {
        BUDGET_FREE.notify_up_to(1);
        CPU_SLOT_FREE.notify_up_to(MAX_REUSABLE_SLOTS);
        GPU_SLOT_FREE.notify_up_to(MAX_REUSABLE_SLOTS);
    } else {
        CPU_SLOT_FREE.notify_up_to(freed_slots.cpu_run as usize);
        GPU_SLOT_FREE.notify_up_to(freed_slots.gpu_run as usize);
    }
}

#[derive(Clone, Copy, Default)]
struct RefusalSpin {
    epoch: u64,
    streak: u32,
}

thread_local! {
    static REFUSAL_SPIN: std::cell::RefCell<[RefusalSpin; REFUSAL_KINDS]> = const {
        std::cell::RefCell::new([RefusalSpin { epoch: 0, streak: 0 }; REFUSAL_KINDS])
    };
    static REFUSAL_SPIN_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn reset_refusal_spin() {
    if REFUSAL_SPIN_ACTIVE.replace(false) {
        REFUSAL_SPIN.with(|cell| {
            for spin in cell.borrow_mut().iter_mut() {
                spin.streak = 0;
            }
        });
    }
}

struct WaiterGuard<'a>(&'a AtomicUsize);

impl<'a> WaiterGuard<'a> {
    fn enter(waiters: &'a AtomicUsize) -> Self {
        waiters.fetch_add(1, Ordering::SeqCst);
        Self(waiters)
    }
}

impl Drop for WaiterGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// Throttles tight title streaming spin-loops that hammer [`alloc_map`] after
/// the pool budget or arena room is exhausted (`g_xmem_pager_lock` contention
/// and core burn). Must be called AFTER dropping [`Locked`] and [`state()`].
/// Wakes immediately when [`free_map`] advances the matching signal.
#[cfg_attr(not(test), allow(dead_code))]
fn backoff_refusal_with_hook(kind: RefusalKind, backoff: Duration, on_enter_wait: impl FnOnce()) {
    if backoff.is_zero() {
        return;
    }
    let epoch = kind.epoch();
    let idx = kind.spin_index();
    let should_wait = REFUSAL_SPIN.with(|cell| {
        let mut spins = cell.borrow_mut();
        let spin = &mut spins[idx];
        if spin.streak == 0 || spin.epoch != epoch {
            spin.epoch = epoch;
            spin.streak = 1;
            false
        } else {
            spin.streak = spin.streak.saturating_add(1);
            spin.streak > REFUSAL_SPIN_THRESHOLD
        }
    });
    REFUSAL_SPIN_ACTIVE.set(true);
    if !should_wait {
        return;
    }
    kind.wait_timeout_with_hook(epoch, backoff, on_enter_wait);
}

#[cfg_attr(not(test), allow(dead_code))]
fn backoff_refusal_with(kind: RefusalKind, backoff: Duration) {
    backoff_refusal_with_hook(kind, backoff, || {});
}

/// Streak past which a refusal parks; between [`REFUSAL_SPIN_THRESHOLD`] and
/// this it only yields (vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later,
/// 41441a0 "bound pager refusal spin", after RussianSanta12's larpcity/larp#6659).
const REFUSAL_YIELD_THRESHOLD: u32 = 64;

#[derive(Debug, PartialEq, Eq)]
enum RefusalBackoff {
    Spin,
    Yield,
    Park,
}

fn refusal_backoff(streak: u32) -> RefusalBackoff {
    match streak {
        ..=REFUSAL_SPIN_THRESHOLD => RefusalBackoff::Spin,
        ..=REFUSAL_YIELD_THRESHOLD => RefusalBackoff::Yield,
        _ => RefusalBackoff::Park,
    }
}

/// A short burst returns at once, a longer one yields without parking the
/// title thread for a timer tick, and sustained pressure parks up to
/// [`REFUSAL_BACKOFF`] (woken early by a matching [`free_map`]).
fn backoff_refusal(kind: RefusalKind) {
    let epoch = kind.epoch();
    let idx = kind.spin_index();
    let streak = REFUSAL_SPIN.with(|cell| {
        let mut spins = cell.borrow_mut();
        let spin = &mut spins[idx];
        if spin.streak == 0 || spin.epoch != epoch {
            spin.epoch = epoch;
            spin.streak = 1;
        } else {
            spin.streak = spin.streak.saturating_add(1);
        }
        spin.streak
    });
    REFUSAL_SPIN_ACTIVE.set(true);
    match refusal_backoff(streak) {
        RefusalBackoff::Spin => {}
        RefusalBackoff::Yield => std::thread::yield_now(),
        RefusalBackoff::Park => kind.wait_timeout_with_hook(epoch, REFUSAL_BACKOFF, || {}),
    }
}

/// How one pass over a map ended ([`alloc_map_locked`]).
enum Handed {
    Done,
    ReclaimAndRetry(usize),
    Refused(RefusalKind),
}

/// In place of `xmem_pager_alloc_resource_map(cmds, map)`: every chunk of
/// the map gets its memory (the destination of each written in the map,
/// the map's base the first chunk's), or none does. True if they did.
///
/// # Safety
/// `map` is the title's resource map (`virtual_count` at +0,
/// `physical_count` at +1, the base at +8, the chunks from +16), alive and
/// the caller's for the call.
pub unsafe fn alloc_map(map: *mut u8) -> bool {
    for attempt in 0..=MAX_RECLAIM_RETRIES {
        let cap = cached_warm_cap();
        let t = Locked::take();
        let mut g = state();
        let Some(st) = g.as_mut() else {
            breach(format_args!("a resource map's hand-out before the arena was opened; it is refused"));
            return false;
        };
        st.warm_cap = cap;
        // SAFETY: the caller's map, with the title's lock held.
        let result = unsafe { alloc_map_locked(&t, st, map, attempt < MAX_RECLAIM_RETRIES) };
        st.enforce_cap(cap);
        if let Handed::ReclaimAndRetry(order) = result {
            // The blocks in the way first. If the map still does not fit, or
            // no window can be cleared, all of them.
            let cleared = attempt == 0 && keep_commit() && st.reclaim_window(order);
            if !cleared {
                st.warm.evict_over(0, &mut st.pending_decommits);
            }
        }
        let pending = st.take_pending();
        // The decommits and the back-off below run with no lock held.
        drop(g);
        drop(t);
        finish_decommits(pending);
        match result {
            Handed::Done => {
                reset_refusal_spin();
                return true;
            }
            Handed::ReclaimAndRetry(_) => {}
            Handed::Refused(kind) => {
                backoff_refusal(kind);
                return false;
            }
        }
    }
    unreachable!("the final attempt cannot request reclaim")
}

/// [`alloc_map`]'s work with the title's lock and the allocator's state held:
/// the refusal's kind on failure, for the back-off [`alloc_map`] makes once
/// both are let go. From vodka (skuza-oss/vodka, GPL-3.0-or-later) 7bb2154
/// (#2411), merged with this tree's refusal back-off as vodka's present
/// version has it (2026-12-10): the map's blocks are reserved under the
/// budget before any hand-out (the sum checked for overflow) and given back
/// if the map is refused, and each new small page asks the budget for its
/// own 64 KiB ([`State::slots`]). The old estimate summed the small chunks'
/// slots as if they shared pages, and counted the blocks after the hand-outs,
/// so a map whose CPU and GPU slots need separate pages could pass the budget.
/// With `allow_reclaim` a map that warm blocks keep out asks for them first
/// (nothing of it stays handed out then).
///
/// # Safety
/// As [`alloc_map`].
unsafe fn alloc_map_locked(t: &Locked, st: &mut State, map: *mut u8, allow_reclaim: bool) -> Handed {
    // SAFETY: the map's header and chunks, by the contract.
    let (virtuals, physicals) = unsafe { (usize::from(map.read()), usize::from(map.add(1).read())) };
    let count = virtuals + physicals;
    // SAFETY: as above.
    let size = |i: usize| unsafe { chunk(map, i).add(2).read_unaligned() };
    let mut blocks = 0u64;
    for i in 0..count {
        let s = size(i);
        if s >= BIG {
            let Some(total) = s.checked_add(0xFFFF).and_then(|rounded| blocks.checked_add(rounded & !0xFFFF)) else {
                // A size no budget can hold: refused before any hand-out (no
                // bytes summed for the log, which they would overflow).
                t.starve();
                refuse(REFUSED_BUDGET, 0);
                return Handed::Refused(RefusalKind::Budget);
            };
            blocks = total;
        }
    }
    if !t.allows(blocks, blocks) {
        return Handed::Refused(RefusalKind::Budget);
    }
    t.set_used(t.used() + blocks);
    let mut attempt = Attempt { allow_reclaim, ..Attempt::default() };
    let mut done = 0;
    let mut failure = None;
    for i in 0..count {
        let s = size(i);
        let gpu = i >= virtuals;
        let at = if s < BIG {
            st.slots(t, slots_for(s), gpu, &mut attempt)
        } else {
            st.block(round64k(s), if gpu { Kind::Gpu } else { Kind::Cpu }, &mut attempt)
        };
        let at = match at {
            Ok(at) => at,
            Err(err) => {
                failure = Some(err);
                break;
            }
        };
        // SAFETY: as above.
        unsafe { chunk(map, i).add(1).write_unaligned(at as u64) };
        done += 1;
    }
    if let Some(error) = failure {
        let refusal_kind = RefusalKind::for_failed_chunk(size(done), done >= virtuals);
        // What was handed out goes back, the last first; the title's count
        // keeps only what its small pages did, and the blocks' reservation
        // goes back.
        for i in (0..done).rev() {
            let s = size(i);
            // SAFETY: as above.
            let at = unsafe { chunk(map, i).add(1).read_unaligned() } as usize;
            if s < BIG {
                let _ = st.unslot(t, at, slots_for(s), "a refused map's hand-out back", None, false);
            } else {
                let kind = if i >= virtuals { Kind::Gpu } else { Kind::Cpu };
                let _ = st.unblock(at, round64k(s), kind, "a refused map's hand-out back");
            }
        }
        t.release_used(blocks);
        if let TakeError::ReclaimAndRetry(order) = error {
            return Handed::ReclaimAndRetry(order);
        }
        add(REFUSED_MAPS, 1);
        return Handed::Refused(refusal_kind);
    }
    for i in 0..count {
        let gpu = i >= virtuals;
        if size(i) >= BIG {
            add(if gpu { BLOCKS_GPU } else { BLOCKS_CPU }, 1);
        } else {
            add(if gpu { SLOTS_GPU } else { SLOTS_CPU }, 1);
        }
    }
    t.peak();
    // SAFETY: as above; the title's map takes its first chunk's address as
    // its base (whatever +24 holds when the map is empty).
    unsafe { map.add(8).cast::<u64>().write_unaligned(map.add(24).cast::<u64>().read_unaligned()) };
    Handed::Done
}

/// The slots of a small chunk of `size` bytes; a chunk of no bytes takes
/// one, so that its address is its own.
fn slots_for(size: u64) -> u32 {
    (size.wrapping_add(4095) >> 12).clamp(1, 16) as u32
}

/// In place of `xmem_pager_free_resource_map(cmds, map)`: the map's chunks
/// go back, but with a page count at +2 (`small_pages`) the last virtual
/// chunk keeps its first `small_pages` slots (as a small page), and the
/// title's loop then walks one chunk fewer from the first.
///
/// # Safety
/// As [`alloc_map`].
pub unsafe fn free_map(map: *mut u8) {
    // The textures made for views placed in the map's GPU memory leave with
    // it, before any of it can be handed out again (`CMAC_PLACED_UNMAP_EVICT`);
    // what that means for the staged views follows once both locks are let
    // go. From vodka (skuza-oss/vodka, v0.9.0, GPL-3.0-or-later) 136d72f and
    // dd7dc80, 2026-12-22.
    let mut placed = crate::resource::PlacedEvicted::new();
    let mut ranges = Vec::new();
    let cap = cached_warm_cap();
    let t = Locked::take();
    // SAFETY: the map's header, by the contract.
    let (mut virtuals, physicals, kept) =
        unsafe { (usize::from(map.read()), usize::from(map.add(1).read()), map.add(2).cast::<u16>().read_unaligned()) };
    // SAFETY: the map's chunks.
    let field = |i: usize, f: usize| unsafe { chunk(map, i).add(f).read_unaligned() };
    let mut g = state();
    let Some(st) = g.as_mut() else {
        breach(format_args!("a resource map's release before the arena was opened; nothing is given back"));
        return;
    };
    st.warm_cap = cap;
    let used_before = t.used();
    let mut freed_slots = FreedSlots::default();
    // The first physical chunk, as the header says.
    let first_physical = virtuals;
    if kept != 0 && virtuals != 0 {
        let i = virtuals - 1;
        let (at, size) = (field(i, 1) as usize, field(i, 2));
        freed_slots.merge(trim(st, &t, at, size, kept));
        virtuals -= 1;
    } else if kept != 0 {
        breach(format_args!("a map with a page count and no virtual chunk; the count is not read"));
    }
    if kept != 0 && physicals != 0 {
        breach(format_args!(
            "a map with a page count and {physicals} physical chunks: the title's release walks its chunks from the \
             first to one before the last, as here"
        ));
    }
    for i in 0..virtuals + physicals {
        let (at, size) = (field(i, 1) as usize, field(i, 2));
        let gpu = i >= first_physical;
        if size < BIG {
            freed_slots.merge(st.unslot(&t, at, slots_for(size), "a map's small chunk", Some(&mut ranges), true));
            add(if gpu { FREED_SLOTS_GPU } else { FREED_SLOTS_CPU }, 1);
            continue;
        }
        let bytes = round64k(size);
        if st.unblock(at, bytes, if gpu { Kind::Gpu } else { Kind::Cpu }, "a map's chunk").is_none() {
            continue;
        }
        t.release_used(bytes);
        add(if gpu { FREED_GPU } else { FREED_CPU }, 1);
        if gpu {
            crate::texevents::unmapped(at, bytes as usize);
            ranges.push((at as u64, bytes));
        }
    }
    placed.take_batch(&ranges);
    let freed_budget = t.used() < used_before;
    st.enforce_cap(cap);
    let pending = st.take_pending();
    drop(g);
    drop(t);
    drop(placed);
    finish_decommits(pending);
    notify_freed(freed_budget, freed_slots);
}

/// The trim of the chunk at `at`, `size` bytes, to its first `kept` slots
/// (the title's release of a map with a page count): the 64 KiB pages past
/// the kept slots' go back (and leave the title's count), and the kept
/// slots' last page becomes a small page whose slots past them go back.
/// Returns any resulting free slot run on the touched small-page class.
fn trim(st: &mut State, t: &Locked, at: usize, size: u64, kept: u16) -> FreedSlots {
    add(TRIMS, 1);
    let keep = (u64::from(kept) << 12).wrapping_add(0xFFFF) & 0x1FFF_0000;
    let gone = (size.wrapping_add(4095) & !0xFFFF).wrapping_sub(keep);
    if size >= BIG {
        let Some(page) = st.page_of(at).filter(|&p| st.address(p) == at) else {
            breach(format_args!("a trim of {at:#x}+{size:#x}, which is no block; nothing is given back"));
            return FreedSlots::default();
        };
        let Some(b) = st.blocks.get(&page).copied() else {
            breach(format_args!("a trim of {at:#x}+{size:#x}, which is no block; nothing is given back"));
            return FreedSlots::default();
        };
        if b.order != 0 || gone != 0 {
            // The title's trim writer trims chunks of at most 64 KiB, which
            // are one page.
            breach(format_args!(
                "a trim of {at:#x}+{size:#x} to {kept} slots, a block of {} pages: not a shape the title makes; the \
                 chunk is kept whole",
                1u32 << b.order
            ));
            return FreedSlots::default();
        }
        if kept & 0xF != 0 {
            return st.unslot(t, at + (usize::from(kept) << 12), 16 - u32::from(kept & 0xF), "a trim", None, true);
        }
        return FreedSlots::default();
    }
    // A chunk of slots: the slots past the kept ones go back. Under 61441
    // bytes the title's own arithmetic would also give back a range of
    // pages that is not there (its 64 KiB rounding of the size is 0 and of
    // the kept slots is not).
    if gone != 0 {
        breach(format_args!(
            "a trim of the small chunk {at:#x}+{size:#x} to {kept} slots, which the title's release would mishandle; \
             its slots past those go back"
        ));
    }
    let n = slots_for(size);
    if u32::from(kept) < n {
        return st.unslot(t, at + (usize::from(kept) << 12), n - u32::from(kept), "a trim of a small chunk", None, true);
    }
    FreedSlots::default()
}

/// [`WARM_HITS`], [`WARM_MISSES`] and [`WARM_EVICTED`] since the start, for
/// [`minute`].
static WARM_ALL: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn warm_count(i: usize) {
    add(i, 1);
    WARM_ALL[i - WARM_HITS].fetch_add(1, Relaxed);
}

/// With the session watch's minute (`crate::sessionwatch`), a line of its own:
/// the arena pages kept for reuse, and what became of the textures and view
/// slots whose memory the title gave back. The counts are of the minute; the
/// "handed out again" and "given back early" marked "expected 0" are ways an
/// old picture could show on a new texture, and "found no texture" is the
/// opposite fault: a view still drawn where a placed texture had just left,
/// which reads black (the review's, with "made anew": one log tells the two
/// apart). None before the arena is open. 2026-12-22.
pub(crate) fn minute() -> Option<String> {
    const FLOWS: usize = 11;
    static LAST: Mutex<[u64; FLOWS]> = Mutex::new([0; FLOWS]);
    let (warm, tails, cap) = state().as_ref().map(|s| (s.warm.bytes, s.tail_bytes, s.warm_cap))?;
    let [placed, held, unmapped, dropped, reused, again, none] = crate::resource::placed_figures();
    let [hits, misses, evicted] = WARM_ALL.each_ref().map(|n| n.load(Relaxed));
    let now = [
        hits,
        misses,
        evicted,
        unmapped,
        dropped,
        reused,
        crate::texevents::lingers_queued(),
        crate::slotfree::early(),
        crate::texevents::long_waits(),
        again,
        none,
    ];
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let [hits, misses, evicted, unmapped, dropped, reused, queued, early, long, again, none] =
        std::array::from_fn(|i| now[i].saturating_sub(last[i]));
    *last = now;
    Some(format!(
        "streamed memory this minute: {} MB of pages kept for reuse and {} MB behind shorter chunks, of at most {} MB; \
         {hits} blocks handed out from them, {misses} from new pages, {evicted} given back to the system. Placed \
         textures: {placed} at their addresses, {held} without one and in use still; {unmapped} left at an unmap, \
         {dropped} with their last title texture, {reused} handed out again after an unmap (expected 0); within 10 s of \
         one leaving, {again} made anew at its address and {none} views there found no texture (black; expected 0). \
         View slots: {queued} kept a released texture for lists queued ahead, {early} given back early (expected 0). \
         Texture reads: {long} drains waited over 2 s (expected 0); {}",
        warm >> 20,
        tails >> 20,
        cap >> 20,
        hold::minute(),
    ))
}
/// Something the allocator was asked that does not match what it holds:
/// said loudly (the first [`SAID`] of them), counted for the report.
fn breach(what: std::fmt::Arguments) {
    const SAID: u64 = 64;
    let n = BREACHES.fetch_add(1, Relaxed);
    if n < SAID {
        tracing::error!("streamed memory: {what} (an invariant of the allocator broken; {} so far)", n + 1);
    } else if n == SAID {
        tracing::error!("streamed memory: further broken invariants are counted in the report only");
    }
}

// Per-frame counts.
const BLOCKS_CPU: usize = 0;
const BLOCKS_GPU: usize = 1;
const SLOTS_CPU: usize = 2;
const SLOTS_GPU: usize = 3;
const FREED_CPU: usize = 5;
const FREED_GPU: usize = 6;
const FREED_SLOTS_CPU: usize = 7;
const FREED_SLOTS_GPU: usize = 8;
const SMALL_PAGES: usize = 10;
const SMALL_EMPTIED: usize = 11;
const MADE_SMALL: usize = 12;
const TRIMS: usize = 13;
const REFUSED_BUDGET: usize = 14;
const REFUSED_MAPS: usize = 15;
const REFUSED_ROOM: usize = 16;
/// Slots given back while a storage read wrote them, on a page other slots
/// kept (vodka 0.8.0 c21b51c).
const RESTED_SLOTS: usize = 20;
const RESTED: usize = 21;
const COMMITS: usize = 22;
const DECOMMITS: usize = 23;
/// Nanoseconds in the system's commits and decommits.
const SYSTEM_NS: usize = 24;
/// Asks whether a storage read writes a block ([`State::written`]), and
/// the nanoseconds in them.
const IN_FLIGHT_ASKS: usize = 25;
const IN_FLIGHT_NS: usize = 26;
/// The bytes asked for by the hand-outs refused for the budget and for room
/// (a refused map's estimate; a refused chunk's blocks or slots).
const REFUSED_BUDGET_BYTES: usize = 27;
const REFUSED_ROOM_BYTES: usize = 28;
/// Hand-outs of blocks served from the warm pool, and not; warm blocks given
/// back to the system.
const WARM_HITS: usize = 29;
const WARM_MISSES: usize = 30;
const WARM_EVICTED: usize = 31;
const COUNTS: usize = 32;

static FRAME: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
static BREACHES: AtomicU64 = AtomicU64::new(0);
/// Bytes of the arena committed now.
static COMMITTED: AtomicU64 = AtomicU64::new(0);

fn add(i: usize, n: u64) {
    FRAME[i].fetch_add(n, Relaxed);
}

/// A hand-out of `bytes` refused for the reason `i` ([`REFUSED_BUDGET`] or
/// [`REFUSED_ROOM`]): counted, and its bytes summed.
fn refuse(i: usize, bytes: u64) {
    add(i, 1);
    REFUSED_TOTAL.fetch_add(1, Relaxed);
    if i == REFUSED_BUDGET {
        raise::refused();
    }
    add(if i == REFUSED_BUDGET { REFUSED_BUDGET_BYTES } else { REFUSED_ROOM_BYTES }, bytes);
}

/// Hand-outs refused since the start, for any reason: never reset, so a
/// reader takes differences (`crate::cardmem`'s streaming pressure).
static REFUSED_TOTAL: AtomicU64 = AtomicU64::new(0);

/// The streamed pool as the streaming pressure reads it: hand-outs refused
/// since the start, and the title's pool use and budget in bytes. `None`
/// before the arena is open (the title's counters are not known yet).
pub(crate) fn pressure_sample() -> Option<(u64, u64, u64)> {
    if ARENA[1].load(Relaxed) == 0 {
        return None;
    }
    let (used, budget) = title_use();
    Some((REFUSED_TOTAL.load(Relaxed), used, budget))
}

/// The shortest time between two INFO lines of refused hand-outs.
const REFUSALS_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// Hand-outs refused for the title's budget and for room in the arena: how
/// many, and the bytes they asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Refused {
    budget: u64,
    budget_bytes: u64,
    room: u64,
    room_bytes: u64,
}

/// Hand-outs refused since the last INFO line about them, so a pool held at
/// its budget shows in the log of every build (the frame line below is DEBUG
/// only) without a line each frame (#375).
struct Refusals {
    /// When the last line was said; `None` before the first.
    said: Option<std::time::Instant>,
    sum: Refused,
}

impl Refusals {
    const fn new() -> Self {
        Self {
            said: None,
            sum: Refused { budget: 0, budget_bytes: 0, room: 0, room_bytes: 0 },
        }
    }

    /// Adds the refusals of one report. Returns the refusals to say now and
    /// the time since the last line (`None` for the first), at most once a
    /// [`REFUSALS_EVERY`]; the sums start again from zero once said.
    fn note(
        &mut self,
        now: std::time::Instant,
        r: Refused,
    ) -> Option<(Refused, Option<std::time::Duration>)> {
        let sum = &mut self.sum;
        // Saturating: a garbage estimate must not panic a debug build.
        sum.budget = sum.budget.saturating_add(r.budget);
        sum.budget_bytes = sum.budget_bytes.saturating_add(r.budget_bytes);
        sum.room = sum.room.saturating_add(r.room);
        sum.room_bytes = sum.room_bytes.saturating_add(r.room_bytes);
        if sum.budget == 0 && sum.room == 0 {
            return None;
        }
        let since = self.said.map(|s| now.saturating_duration_since(s));
        if since.is_some_and(|d| d < REFUSALS_EVERY) {
            return None;
        }
        self.said = Some(now);
        Some((std::mem::take(&mut self.sum), since))
    }

    /// Whether refusals are summed but not said yet.
    fn held(&self) -> bool {
        self.sum != Refused::default()
    }
}

/// Whether a report must take [`REFUSALS`]' lock: it has refusals (or their
/// bytes) to add, or some are held for a later line.
fn must_note(r: Refused, held: bool) -> bool {
    held || r != Refused::default()
}

/// The INFO line of the refusals `r` said `since` the last (`None`: since
/// the start), with the title's pool's use and budget in bytes and where
/// the budget came from ([`budget_from`]).
fn refusals_line(
    r: Refused,
    since: Option<std::time::Duration>,
    used: u64,
    budget: u64,
    from: &str,
) -> String {
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let since = since.map_or_else(
        || "since the start".to_owned(),
        |d| format!("in the last {} s", d.as_secs()),
    );
    let refusals = if r.budget == 1 { "refusal" } else { "refusals" };
    format!(
        "streamed memory: {} {refusals} of {:.1} MB in all for the title's budget and {} of {:.1} MB \
         for room in the arena {since} (in use {:.1} MB of a {:.1} MB budget, {from}); while \
         refused, the title may show lower-detail or missing streamed models and textures",
        r.budget,
        mb(r.budget_bytes),
        r.room,
        mb(r.room_bytes),
        mb(used),
        mb(budget),
    )
}

/// Refusals for the title's budget in one line's period (at least
/// [`REFUSALS_EVERY`]) from which a budget asked for at launch is said to
/// keep the pool full; start-up blips are a few.
const STARVED_REFUSALS: u64 = 10_000;

/// Whether the refusals `r` of one line show the budget asked for at launch
/// ([`BUDGET_ASKED`]) keeping the pool full. Not from the use: a period of
/// millions had more than a MB free. A budget the user did not set never is.
fn starved_by_asked_budget(r: Refused, from: u8) -> bool {
    from == BUDGET_ASKED && r.budget >= STARVED_REFUSALS
}

/// The WARN line, said once, of the refusals `r` said `since` the last under
/// a `budget` (bytes) asked for at launch ([`starved_by_asked_budget`]).
fn starved_line(r: Refused, since: Option<std::time::Duration>, budget: u64) -> String {
    let since = since.map_or_else(
        || "since the start".to_owned(),
        |d| format!("in the last {} s", d.as_secs()),
    );
    format!(
        "streamed memory: the title's budget of {} MB was asked for at launch, and {} streamed loads were \
         refused for it {since}; the title asks for them again, so streamed models and textures stay \
         lower-detail or missing. If the card has the memory, raise the Streaming budget (stream_budget \
         in the settings menu, or --stream-budget) or leave it at default",
        budget >> 20,
        r.budget,
    )
}

/// Whether [`starved_line`] was said.
static STARVED_SAID: AtomicBool = AtomicBool::new(false);

static REFUSALS: Mutex<Refusals> = Mutex::new(Refusals::new());
/// [`Refusals::held`] as of the last report, so a report with nothing
/// refused and nothing held skips the lock.
static REFUSALS_HELD: AtomicBool = AtomicBool::new(false);

/// The title's streamed pool's use and budget, in bytes.
fn title_use() -> (u64, u64) {
    let t = title();
    // SAFETY: the title's counters, eight bytes each in its image; read
    // without its lock, for the log.
    unsafe {
        (
            (t.used as *const u64).read_volatile(),
            (t.budget as *const u64).read_volatile(),
        )
    }
}

/// The shortest time between two INFO lines of content given up.
/// The shortest time between two lines of content given up once the session's
/// first has gone out at INFO.
const GIVEN_UP_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// Content given up since the last line about it, so a pool losing pages shows
/// in the log of every build (the frame line below is DEBUG only, and its own
/// window counters are compiled out of a release build) without a line each
/// second.
///
/// The first line of a session is INFO and the rest DEBUG, because giving
/// pages back is **routine**: [`crate::streamed::placed`] discards the
/// texture pages of every chunk it places, so a healthy pool feeding a moving
/// camera does this constantly. Said at INFO every minute it would bury the
/// file it is meant to help read, and it would stop meaning "something went
/// missing". One INFO line states the fact once; the rate is what the log is
/// for, and `CMAC_LOG` can turn the rest on.
struct GivenUp {
    /// When the last line was said; `None` before the first.
    said: Option<std::time::Instant>,
    /// [`crate::mips::given_up_bytes`] as of the last report.
    seen: u64,
    /// Bytes given up since the last line: added to at each report, said
    /// (and reset) when the line goes out.
    pending: u64,
}

impl GivenUp {
    const fn new() -> Self {
        Self { said: None, seen: 0, pending: 0 }
    }

    /// Adds one report's total and returns the bytes to say now with the
    /// time since the last line (`None` for the first) and whether this is
    /// the session's first line, at most once a [`GIVEN_UP_EVERY`]; the bytes
    /// start again from zero once said.
    fn note(
        &mut self,
        now: std::time::Instant,
        total: u64,
    ) -> Option<(u64, Option<std::time::Duration>, bool)> {
        // Saturating: the total counts from the start, so this cannot go
        // back, but a garbage figure must not panic a debug build.
        self.pending = self.pending.saturating_add(total.saturating_sub(self.seen));
        // Monotonic even if two reports arrive out of order: a caller samples
        // the total before taking the lock, so an older sample can reach
        // `note` after a newer one. Setting `seen` backwards would make the
        // next report count the same bytes again (a double count in a line
        // meant to be conservative). The total only ever rises, so the larger
        // sample is always the newer one.
        self.seen = self.seen.max(total);
        if self.pending == 0 {
            return None;
        }
        let since = self.said.map(|s| now.saturating_duration_since(s));
        let first = self.said.is_none();
        if since.is_some_and(|d| d < GIVEN_UP_EVERY) {
            return None;
        }
        self.said = Some(now);
        Some((std::mem::take(&mut self.pending), since, first))
    }
}

static GIVEN_UP: Mutex<GivenUp> = Mutex::new(GivenUp::new());

/// Takes this report's [`crate::mips::given_up_bytes`] and returns the bytes
/// given up to say now, or `None` if no line is due.
///
/// The lock is taken on every report, with no atomics in front of it. A
/// fast path that skipped the lock when "nothing moved and nothing is held"
/// cannot be made correct with two relaxed counters: a report can read
/// `held = false` before another thread's report sets `held = true` and
/// advances `seen`, then read that new `seen`, and skip the lock while bytes
/// are held for a line. If the total never rose again those bytes would
/// never be said. One counter would have to carry both facts, i.e. be the
/// same lock under another name.
///
/// What the unlock costs is nothing worth the care: [`line`] runs off the
/// meter's frame, so this is a few times a second on the presenter's own
/// thread, and `note` returns before doing any work when there is nothing to
/// say.
///
/// The window figure has to be a difference taken here. `mips` counts the
/// total since the start in every build ([`crate::mips::given_up_bytes`]),
/// but the per-window counters for the same quantity beside it
/// (`DISCARDED_BYTES`, `RESET_BYTES`) are compiled out of a release build
/// (`crate::mips::add`), and the one line that prints them is DEBUG.
fn given_up_since(
    now: std::time::Instant,
) -> Option<(u64, Option<std::time::Duration>, bool)> {
    let total = crate::mips::given_up_bytes();
    let mut g = GIVEN_UP.lock().unwrap_or_else(|e| e.into_inner());
    // `note` keeps `seen` monotonic itself, so a sample taken before another
    // caller's is harmless: it adds nothing and says nothing.
    g.note(now, total)
}

/// The line of `bytes` of loaded textures' pages given up `since` the last
/// line (`None`: since the process started).
///
/// It does not say whether anything was also refused for the budget: that
/// has a line of its own (#631), and guessing here could contradict it.
/// What it does say is where the bytes went, because that is the part a
/// reader of the log would otherwise have to infer from silence.
///
/// The first line counts from process start, not from the layer's start:
/// [`crate::mips::given_up_bytes`] is a plain atomic that begins at zero, and
/// nothing seeds it, so the only interval the first figure can honestly be is
/// the whole process's.
fn given_up_line(bytes: u64, since: Option<std::time::Duration>) -> String {
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let since = since.map_or_else(
        || "since the process started".to_owned(),
        |d| format!("in the last {} s", d.as_secs()),
    );
    format!(
        "streamed memory: {:.1} MB of loaded textures' pages given up to the system {since}; those bytes are still \
         committed and their textures are on the card, so a texture read again from there is fetched from storage \
         rather than found in the PC's memory",
        mb(bytes)
    )
}

/// The allocator's frame line, in every build, beside the line of changes
/// of title memory's mapping (`crate::host`).
pub(crate) fn line(frames: f64) {
    if ARENA[1].load(Relaxed) == 0 {
        return;
    }
    let n: [u64; COUNTS] = std::array::from_fn(|i| FRAME[i].swap(0, Relaxed));
    let c: [f64; COUNTS] = n.map(|n| n as f64 / frames);
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let refused = Refused {
        budget: n[REFUSED_BUDGET],
        budget_bytes: n[REFUSED_BUDGET_BYTES],
        room: n[REFUSED_ROOM],
        room_bytes: n[REFUSED_ROOM_BYTES],
    };
    let said = if must_note(refused, REFUSALS_HELD.load(Relaxed)) {
        let mut r = REFUSALS.lock().unwrap_or_else(|e| e.into_inner());
        let said = r.note(std::time::Instant::now(), refused);
        REFUSALS_HELD.store(r.held(), Relaxed);
        said
    } else {
        None
    };
    if let Some((r, since)) = said {
        let (used, budget) = title_use();
        let from = BUDGET_FROM.load(Relaxed);
        let words = budget_from(from);
        tracing::info!("{}", refusals_line(r, since, used, budget, words));
        if starved_by_asked_budget(r, from) && !STARVED_SAID.swap(true, Relaxed) {
            tracing::warn!("{}", starved_line(r, since, budget));
        }
    }
    // Content the pool gave back to the system while refusing nothing: the
    // case the refusal line above (#631) cannot cover, and the common one once
    // the pool rests at its budget rather than above it. Above the DEBUG return
    // below, so it can be said in every build - at INFO once a session, since
    // `crate::streamed::placed` gives pages up routinely and a repeating INFO
    // line would both bury the log and stop meaning anything; every later
    // line is DEBUG.
    if let Some((bytes, since, first)) = given_up_since(std::time::Instant::now()) {
        if first {
            tracing::info!("{}", given_up_line(bytes, since));
        } else {
            tracing::debug!("{}", given_up_line(bytes, since));
        }
    }
    // The registry walk and allocator lock below are only for the debug
    // line. Do not stop a title present or streaming worker for a hidden line.
    if !tracing::enabled!(tracing::Level::DEBUG) { return; }
    let (counted, resting, resting_small, warm, tails, cap) = state().as_ref().map_or((0, 0, 0, 0, 0, 0), |s| {
        let resting = s.resting.len() + s.inherited.len();
        (s.counted, resting, s.resting_small.len(), s.warm.bytes, s.tail_bytes, s.warm_cap)
    });
    let (used, budget) = title_use();
    let (textures, texture_bytes, texture_pages) =
        crate::texevents::placed_in(ARENA[0].load(Relaxed) as u64, ARENA[1].load(Relaxed) as u64);
    tracing::debug!(
        "streamed memory per frame (the layer's allocator): handed out {:.1} CPU blocks, {:.1} GPU blocks, {:.1} CPU \
         slot runs, {:.1} GPU slot runs ({:.1} new small pages); given back {:.1} CPU blocks, {:.1} GPU blocks, \
         {:.1} CPU slot runs, {:.1} GPU slot runs ({:.1} small pages emptied, {:.2} trims, {:.2} blocks made small \
         pages); refused {:.2} for the budget, {:.2} maps undone, {:.2} for room in the arena; blocks given back \
         under a read {:.2} (resting now {}), slots of shared pages {:.2} (pages with some now {}); now in use {:.1} MB by its count, {:.1} MB by the title's \
         (g_mem_stream_pool_used, budget {:.1} MB), arena committed {:.1} MB ({:.1} commits and {:.1} decommits a \
         frame, {:.3} ms in them); warm pool {:.1} MB and kept tails {:.1} MB of at most {:.1} MB ({:.1} hits, {:.1} \
         misses, {:.1} evicted); {:.1} asks whether a storage read writes a range, {:.3} ms in them; \
         textures placed in it now {} of \
         {:.1} MB, {:.1} MB of that on pages that hold nothing else; loaded textures' pages given up to the system \
         since the start {:.1} MB; broken invariants since the start {}",
        c[BLOCKS_CPU],
        c[BLOCKS_GPU],
        c[SLOTS_CPU],
        c[SLOTS_GPU],
        c[SMALL_PAGES],
        c[FREED_CPU],
        c[FREED_GPU],
        c[FREED_SLOTS_CPU],
        c[FREED_SLOTS_GPU],
        c[SMALL_EMPTIED],
        c[TRIMS],
        c[MADE_SMALL],
        c[REFUSED_BUDGET],
        c[REFUSED_MAPS],
        c[REFUSED_ROOM],
        c[RESTED],
        resting,
        c[RESTED_SLOTS],
        resting_small,
        mb(counted),
        mb(used),
        mb(budget),
        mb(COMMITTED.load(Relaxed)),
        c[COMMITS],
        c[DECOMMITS],
        c[SYSTEM_NS] / 1e6,
        mb(warm),
        mb(tails),
        mb(cap),
        c[WARM_HITS],
        c[WARM_MISSES],
        c[WARM_EVICTED],
        c[IN_FLIGHT_ASKS],
        c[IN_FLIGHT_NS] / 1e6,
        textures,
        mb(texture_bytes),
        mb(texture_pages),
        mb(crate::mips::given_up_bytes()),
        BREACHES.load(Relaxed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::{Duration, Instant};

    /// The warm pool's (src/pager/tests/warm.rs).
    mod warm;

    #[test]
    fn auto_stream_budget_only_lowers_small_cards_without_an_asked_budget() {
        const MIB: u64 = 1 << 20;
        for half in [false, true] {
            // An asked-for budget always stands, whatever the card.
            assert_eq!(auto_stream_budget(2000 * MIB, 8 << 30, 8 << 30, half), 2000 * MIB);
            assert_eq!(auto_stream_budget(2000 * MIB, 16 << 30, 16 << 30, half), 2000 * MIB);
            assert_eq!(auto_stream_budget(1500 * MIB, 5226 * MIB, 6 << 30, half), 1500 * MIB);
            // A larger adapter whose process budget currently sits below the
            // gate (pressure, or a low --card-budget) is not a small card.
            assert_eq!(auto_stream_budget(0, 8 << 30, 16 << 30, half), 0);
            assert_eq!(auto_stream_budget(0, 4 << 30, 16 << 30, half), 0);
            // At and above the physical gate, and with either figure unknown,
            // nothing is asked for.
            assert_eq!(auto_stream_budget(0, 10 << 30, 10 << 30, half), 0);
            assert_eq!(auto_stream_budget(0, 16 << 30, 16 << 30, half), 0);
            assert_eq!(auto_stream_budget(0, 0, 0, half), 0);
            assert_eq!(auto_stream_budget(0, 0, 8 << 30, half), 0);
            assert_eq!(auto_stream_budget(0, 8 << 30, 0, half), 0);
        }
        // No ask, `CMAC_STREAM_AUTO_HALF=0`: a third of the smaller of process
        // budget and the adapter's physical memory, gated on the physical size
        // being under 10 GiB.
        assert_eq!(auto_stream_budget(0, 8 << 30, 8 << 30, false), ((8 << 30) / 3) & !0xFFFF);
        // A third under the floor is raised to it: a 6 GB card's process
        // budget (5226 MB) would give 1742 MB, which the title cannot fit
        // in (#3080); an asked-for budget under it still stands.
        assert_eq!(auto_stream_budget(0, 6 << 30, 8 << 30, false), AUTO_FLOOR);
        assert_eq!(auto_stream_budget(0, 5226 * MIB, 6 << 30, false), AUTO_FLOOR);
        assert_eq!(AUTO_FLOOR & 0xFFFF, 0);
    }

    /// vodka 82200c5: half, at most 3600 MiB, whole 64 KiB; this tree's floor
    /// stays under it, and half is never less than the third was.
    #[test]
    fn a_small_card_streams_half_of_its_memory() {
        const MIB: u64 = 1 << 20;
        assert_eq!(auto_stream_budget(0, 8 << 30, 8 << 30, true), 3600 * MIB);
        assert_eq!(auto_stream_budget(0, 6000 * MIB, 8 << 30, true), 3000 * MIB);
        assert_eq!(auto_stream_budget(0, (6 << 30) + 0x1FFFF, 8 << 30, true), 3 << 30);
        assert_eq!(auto_stream_budget(0, 5226 * MIB, 6 << 30, true), 2613 * MIB);
        assert_eq!(auto_stream_budget(0, 3300 * MIB, 4 << 30, true), AUTO_FLOOR);
        for budget in (0..10 * 1024).step_by(97) {
            let of = |half| auto_stream_budget(0, budget * MIB, 8 << 30, half);
            assert!(of(true) >= of(false), "{budget}");
        }
    }
    fn refused(budget: u64, budget_bytes: u64, room: u64, room_bytes: u64) -> Refused {
        Refused { budget, budget_bytes, room, room_bytes }
    }

    // The tests below are from vodka (skuza-oss/vodka, GPL-3.0-or-later) 7bb2154
    // (#2411), adapted to this tree's refusal counts (2026-12-10): an allocator
    // over an arena of its own and title counters of its own, with no title lock.

    /// Runs `test` over a fresh allocator of `pages` pages and a title budget of
    /// `budget` bytes, then checks the title's count stayed under the budget and
    /// matches the allocator's own.
    fn with_map_pool(budget: u64, pages: u32, test: impl FnOnce(&Locked, &mut State)) {
        use windows_sys::Win32::System::Memory::{MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

        // (The counters the warm pool's tests read are the module's own.)
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        struct Arena(*mut std::ffi::c_void);
        impl Drop for Arena {
            fn drop(&mut self) {
                // SAFETY: the reservation made below, no longer in use.
                assert_ne!(unsafe { VirtualFree(self.0, 0, MEM_RELEASE) }, 0);
            }
        }
        // SAFETY: reserves a private arena; State commits only its pages.
        let arena = Arena(unsafe { VirtualAlloc(std::ptr::null(), pages as usize * PAGE, MEM_RESERVE, PAGE_READWRITE) });
        assert!(!arena.0.is_null());
        let (mut used, mut peak, mut starved) = (0u64, 0u64, 0u8);
        extern "system" fn unlock(_: usize) {}
        let title = Title {
            lock: 0,
            lock_fn: 0,
            unlock_fn: unlock as *const () as usize,
            used: (&raw mut used) as usize,
            budget: (&raw const budget) as usize,
            starved: (&raw mut starved) as usize,
            peak: (&raw mut peak) as usize,
            categories: 0,
        };
        // This pool has no other users and needs no title lock.
        let t = Locked(&title);
        let mut st = State::new(arena.0 as usize, pages);
        test(&t, &mut st);
        assert!(t.used() <= t.budget());
        assert_eq!(t.used(), st.counted);
    }

    /// A resource map of `sizes`, the first `virtuals` the CPU's, as `u64`s:
    /// the counts at +0 and +1, the base at +8, the chunks from +16.
    fn resource_map(virtuals: u8, sizes: &[u64]) -> Vec<u64> {
        let mut map = vec![0; 2 + 3 * sizes.len()];
        map[0] = u64::from(virtuals) | ((sizes.len() as u64 - u64::from(virtuals)) << 8);
        for (i, &size) in sizes.iter().enumerate() {
            map[4 + 3 * i] = size;
        }
        map
    }

    /// [`alloc_map_locked`] over a test map: whether it was handed out.
    fn alloc(t: &Locked, st: &mut State, map: &mut [u64]) -> bool {
        // SAFETY: a live map and an isolated pool, the test's own.
        matches!(unsafe { alloc_map_locked(t, st, map.as_mut_ptr().cast(), false) }, Handed::Done)
    }

    /// The test pool's starved flag.
    fn starved(t: &Locked) -> u8 {
        // SAFETY: the fixture's live flag.
        unsafe { (t.0.starved as *const u8).read() }
    }

    #[test]
    fn category_scaling_preserves_the_native_pool_for_required_loads() {
        const MIB: u64 = 1 << 20;
        with_map_pool(3977 * MIB, 2, |t, _| {
            // Captured from a Series S session that stalled at a 2500 MiB total
            // pool and recovered with only that total restored.
            let mut categories = [1029, 96, 100, 80, 100, 16, 8, 16, 1, 0].map(|mb| mb * MIB);
            let title = Title { categories: (&raw mut categories) as usize, ..*t.0 };
            // SAFETY: isolated live counters and category array, no workers.
            // (Every category lowered, as vodka captured it: `CMAC_STREAM_SMALL_KEEP=0`.)
            let changed = unsafe { scale_categories(&title, 2500 * MIB, false) }.unwrap();
            assert_eq!(categories, [678232064, 63242240, 65863680, 52690944, 65863680, 10485760, 5242880, 10485760, 655360, 0]);
            assert_eq!(changed[0], [1029 * MIB, categories[0]]);
            assert_eq!(t.budget(), 3977 * MIB);
            // The recovered session needed about 3799 MiB despite those lowered
            // category targets: its required loads must still fit.
            assert!(t.allows(3799 * MIB, 3799 * MIB));
        });
    }

    /// `CMAC_STREAM_SMALL_KEEP` (larp-amd 730235c, 2026-12-10): the four categories of 32 MiB
    /// or less keep the title's budget, the larger ones are lowered as before, and the pool
    /// stays the title's.
    #[test]
    fn category_scaling_keeps_the_small_categories() {
        const MIB: u64 = 1 << 20;
        with_map_pool(3977 * MIB, 2, |t, _| {
            let mut categories = [1029, 96, 100, 80, 100, 16, 8, 16, 1, 0].map(|mb| mb * MIB);
            let title = Title { categories: (&raw mut categories) as usize, ..*t.0 };
            // SAFETY: isolated live counters and category array, no workers.
            let changed = unsafe { scale_categories(&title, 2500 * MIB, true) }.unwrap();
            assert_eq!(
                categories,
                [678232064, 63242240, 65863680, 52690944, 65863680, 16 * MIB, 8 * MIB, 16 * MIB, MIB, 0]
            );
            assert_eq!(changed[5], [16 * MIB, 16 * MIB]);
            assert_eq!(changed[0], [1029 * MIB, 678232064]);
            // What it keeps is small: about 15 MiB of the title's 3977.
            let kept: u64 = [16 * MIB - 10485760, 8 * MIB - 5242880, 16 * MIB - 10485760, MIB - 655360].iter().sum();
            assert!(kept < 16 * MIB, "{kept}");
            assert_eq!(t.budget(), 3977 * MIB);
        });
    }

    #[test]
    fn category_scaling_leaves_default_and_nonreducing_targets_alone() {
        const MIB: u64 = 1 << 20;
        for (native, target) in [(3977 * MIB, 0), (3977 * MIB, 3977 * MIB), (3977 * MIB, 6000 * MIB), (0, 2500 * MIB)] {
            with_map_pool(native, 1, |t, _| {
                let original = [1029, 96, 100, 80, 100, 16, 8, 16, 1, 0].map(|mb| mb * MIB);
                let mut categories = original;
                let title = Title { categories: (&raw mut categories) as usize, ..*t.0 };
                // SAFETY: isolated live counters and category array.
                for keep_small in [false, true] {
                    assert_eq!(unsafe { scale_categories(&title, target, keep_small) }, None);
                }
                assert_eq!(categories, original);
                assert_eq!(t.budget(), native);
            });
        }
    }

    #[test]
    fn map_reuses_both_small_page_classes_at_the_budget() {
        with_map_pool(2 * PAGE as u64, 4, |t, st| {
            let cpu = st.slots(t, 1, false, &mut Attempt::default()).unwrap();
            let gpu = st.slots(t, 1, true, &mut Attempt::default()).unwrap();
            assert_eq!(t.used(), t.budget());
            let mut map = resource_map(1, &[SLOT as u64, SLOT as u64]);
            assert!(alloc(t, st, &mut map));
            assert_eq!(map[3] as usize, cpu + SLOT);
            assert_eq!(map[6] as usize, gpu + SLOT);
            assert_eq!(t.used(), 2 * PAGE as u64);
        });
    }

    #[test]
    fn map_reserves_blocks_before_charging_small_pages() {
        with_map_pool(2 * PAGE as u64, 4, |t, st| {
            // One block and separate CPU and GPU small pages need three pages.
            let mut map = resource_map(2, &[PAGE as u64, SLOT as u64, SLOT as u64]);
            assert!(!alloc(t, st, &mut map));
            assert_eq!(t.used(), 0);
            assert!(st.blocks.is_empty());
            assert!(st.small.is_empty());
        });
        with_map_pool(3 * PAGE as u64, 4, |t, st| {
            let mut map = resource_map(2, &[PAGE as u64, SLOT as u64, SLOT as u64]);
            // The same map fits when all three pages can be charged.
            assert!(alloc(t, st, &mut map));
            assert_eq!(t.used(), 3 * PAGE as u64);
            assert_eq!(st.blocks.len(), 1);
            assert_eq!(st.small.len(), 2);
        });
    }

    #[test]
    fn map_signals_pressure_when_separate_small_pages_exhaust_the_budget() {
        with_map_pool(PAGE as u64, 4, |t, st| {
            let mut map = resource_map(1, &[SLOT as u64, SLOT as u64]);
            assert!(!alloc(t, st, &mut map));
            assert_eq!(t.used(), 0);
            assert!(st.small.is_empty());
            assert_eq!(starved(t), 1);
        });
    }

    #[test]
    fn map_does_not_treat_fragmented_slots_as_a_free_page() {
        with_map_pool(PAGE as u64, 4, |t, st| {
            let live = st.slots(t, 15, false, &mut Attempt::default()).unwrap();
            let mut map = resource_map(1, &[2 * SLOT as u64]);
            assert!(!alloc(t, st, &mut map));
            assert_eq!(t.used(), PAGE as u64);
            assert_eq!(st.small[&st.page_of(live).unwrap()].used, 0x7fff);
        });
    }

    #[test]
    fn map_rollback_preserves_slots_owned_by_an_earlier_map() {
        with_map_pool(PAGE as u64, 4, |t, st| {
            let live = st.slots(t, 1, false, &mut Attempt::default()).unwrap();
            let mut map = resource_map(1, &[SLOT as u64, SLOT as u64]);
            // The CPU slots fit, but the GPU chunk needs another page.
            assert!(!alloc(t, st, &mut map));
            assert_eq!(t.used(), PAGE as u64);
            assert_eq!(st.small.len(), 1);
            assert_eq!(st.small[&st.page_of(live).unwrap()].used, 1);
        });
    }

    #[test]
    fn map_returns_reserved_block_budget_after_arena_exhaustion() {
        with_map_pool(4 * PAGE as u64, 2, |t, st| {
            let mut map = resource_map(1, &[PAGE as u64; 3]);
            assert!(!alloc(t, st, &mut map));
            assert_eq!(t.used(), 0);
            assert!(st.blocks.is_empty());
        });
    }

    fn assert_overflowing_map_refused_before_allocation(sizes: &[u64]) {
        with_map_pool(u64::MAX, 4, |t, st| {
            let mut map = resource_map(1, sizes);
            let before = map.clone();
            // Sizes refused must not reach the arena's allocator, even with a
            // budget that holds anything.
            assert!(!alloc(t, st, &mut map));
            assert_eq!(t.used(), 0);
            assert!(st.blocks.is_empty());
            assert!(st.small.is_empty());
            assert_eq!(starved(t), 1);
            assert_eq!(map, before, "even an earlier valid chunk must stay untouched");
        });
    }

    #[test]
    fn map_refuses_chunk_rounding_overflow_before_allocating() {
        for size in [u64::MAX, u64::MAX - 4095, u64::MAX - 0xFFFE] {
            assert_overflowing_map_refused_before_allocation(&[PAGE as u64, size]);
        }
    }

    #[test]
    fn map_refuses_block_reservation_sum_overflow_before_allocating() {
        // Each chunk can be rounded alone, but their sum cannot.
        assert_overflowing_map_refused_before_allocation(&[1 << 63, 1 << 63]);
        assert_overflowing_map_refused_before_allocation(&[PAGE as u64, u64::MAX - 0xFFFF]);
    }

    #[test]
    fn map_accepts_largest_roundable_size_before_checking_arena_capacity() {
        with_map_pool(u64::MAX, 2, |t, st| {
            let mut map = resource_map(1, &[u64::MAX - 0xFFFF]);
            let before = map.clone();
            // The size can be rounded and reserved; the two-page arena refuses
            // it for room, which is no budget refusal.
            assert!(!alloc(t, st, &mut map));
            assert_eq!(t.used(), 0);
            assert!(st.blocks.is_empty());
            assert_eq!(starved(t), 0);
            assert_eq!(map, before);
        });
    }

    #[test]
    fn settling_resting_entries_reuses_capacity_while_reads_remain_in_flight() {
        let mut resting = Vec::with_capacity(8);
        resting.extend([(1u32, 0usize, 1u32), (2, 0, 1), (3, 0, 1), (4, 0, 1)]);
        let capacity = resting.capacity();
        let mut released = [0u32; 2];
        let mut released_count = 0;

        settle_resting(
            &mut resting,
            |page, _| page % 2 == 0,
            |page, _, _| {
                released[released_count] = page;
                released_count += 1;
            },
        );

        released.sort_unstable();
        assert_eq!(released, [1, 3]);
        assert_eq!(resting.len(), 2);
        assert!(resting.iter().all(|(page, _, _)| page % 2 == 0));
        assert_eq!(resting.capacity(), capacity);

        for _ in 0..32 {
            settle_resting(
                &mut resting,
                |_, _| true,
                |_, _, _| panic!("in-flight entries must remain"),
            );
            assert_eq!(resting.capacity(), capacity);
        }
    }

    #[test]
    fn refusals_quiet_until_a_hand_out_is_refused() {
        let mut r = Refusals::new();
        let t0 = Instant::now();
        assert_eq!(r.note(t0, Refused::default()), None);
        assert_eq!(r.note(t0 + Duration::from_secs(600), Refused::default()), None);
    }

    #[test]
    fn first_refusal_said_at_once_then_at_most_once_a_period() {
        let mut r = Refusals::new();
        let t0 = Instant::now();
        assert_eq!(
            r.note(t0, refused(3, 3 << 20, 1, 64 << 10)),
            Some((refused(3, 3 << 20, 1, 64 << 10), None))
        );
        // Within the period: counted and summed, not said.
        assert_eq!(
            r.note(t0 + Duration::from_secs(1), refused(5, 5 << 20, 0, 0)),
            None
        );
        assert_eq!(
            r.note(
                t0 + REFUSALS_EVERY - Duration::from_millis(1),
                refused(2, 8 << 10, 4, 4 << 20)
            ),
            None
        );
        // At the period: the sums since the last line, per reason, and the time since it.
        assert_eq!(
            r.note(t0 + REFUSALS_EVERY, Refused::default()),
            Some((refused(7, (5 << 20) + (8 << 10), 4, 4 << 20), Some(REFUSALS_EVERY)))
        );
        // Counts and bytes start again from zero.
        assert_eq!(r.note(t0 + 3 * REFUSALS_EVERY, Refused::default()), None);
        assert_eq!(
            r.note(t0 + 3 * REFUSALS_EVERY, refused(0, 0, 2, 128 << 10)),
            Some((refused(0, 0, 2, 128 << 10), Some(2 * REFUSALS_EVERY)))
        );
    }

    #[test]
    fn refusals_line_says_the_bytes_refused_per_reason() {
        let line = refusals_line(
            refused(12, 48 << 20, 3, 1_258_291),
            Some(REFUSALS_EVERY),
            1998 << 20,
            2000 << 20,
            budget_from(BUDGET_AUTO),
        );
        assert_eq!(
            line,
            "streamed memory: 12 refusals of 48.0 MB in all for the title's budget and 3 of 1.2 MB \
             for room in the arena in the last 60 s (in use 1998.0 MB of a 2000.0 MB budget, \
             automatic for this card's memory); while refused, the title may show lower-detail or \
             missing streamed models and textures"
        );
        let first = refusals_line(
            refused(1, 64 << 10, 0, 0),
            None,
            0,
            0,
            budget_from(BUDGET_TITLES),
        );
        assert!(first.contains(
            "1 refusal of 0.1 MB in all for the title's budget and 0 of 0.0 MB for room in the \
             arena since the start (in use 0.0 MB of a 0.0 MB budget, the title's own)"
        ));
        assert_eq!(budget_from(BUDGET_ASKED), "asked for at launch");
    }

    #[test]
    fn only_an_asked_budget_refusing_thousands_a_period_warns() {
        // The reporter's period (#4320): 28,034,417 refusals under 2600 MB
        // asked for at launch.
        let storm = refused(28_034_417, 4_842_576_000_000, 0, 0);
        assert!(starved_by_asked_budget(storm, BUDGET_ASKED));
        // The user set nothing: the title's own budget, or the automatic one.
        assert!(!starved_by_asked_budget(storm, BUDGET_AUTO));
        assert!(!starved_by_asked_budget(storm, BUDGET_TITLES));
        // A start-up blip, and the boundary.
        for (n, warns) in [(4, false), (9_999, false), (10_000, true)] {
            let r = refused(n, n << 16, 0, 0);
            assert_eq!(starved_by_asked_budget(r, BUDGET_ASKED), warns, "{n}");
        }
        // Refusals for room in the arena are not the budget's.
        let room = refused(0, 0, 1_000_000, 0);
        assert!(!starved_by_asked_budget(room, BUDGET_ASKED));

        let line = starved_line(storm, Some(Duration::from_secs(60)), 2600 << 20);
        assert!(line.contains("2600 MB"), "{line}");
        assert!(line.contains("28034417 streamed loads"), "{line}");
        assert!(line.contains("in the last 60 s"), "{line}");
        assert!(line.contains("stream_budget"), "{line}");
        assert!(line.contains("--stream-budget"), "{line}");
    }

    #[test]
    fn the_lock_is_taken_only_with_refusals_new_or_held() {
        assert!(!must_note(Refused::default(), false));
        assert!(must_note(Refused::default(), true));
        assert!(must_note(refused(0, 0, 1, 0), false));
        // Bytes swapped in the report after their count still go in.
        assert!(must_note(refused(0, 64 << 10, 0, 0), false));
        let mut r = Refusals::new();
        let t0 = Instant::now();
        assert!(!r.held());
        assert!(r.note(t0, refused(1, 1, 0, 0)).is_some());
        assert!(!r.held());
        assert_eq!(r.note(t0, refused(0, 0, 1, 1)), None);
        assert!(r.held());
        assert!(r.note(t0 + REFUSALS_EVERY, Refused::default()).is_some());
        assert!(!r.held());
    }

    #[test]
    fn refusal_sums_saturate() {
        let mut r = Refusals::new();
        let t0 = Instant::now();
        assert!(r.note(t0, refused(1, 1, 0, 0)).is_some());
        assert_eq!(r.note(t0, refused(1, u64::MAX, 0, 0)), None);
        assert_eq!(
            r.note(t0 + REFUSALS_EVERY, Refused::default()),
            Some((refused(1, u64::MAX, 0, 0), Some(REFUSALS_EVERY)))
        );
    }

    static TEST_SERIAL: Mutex<()> = Mutex::new(());
    /// A byte a storage read writes in the tests, or 0 for none.
    static TEST_WRITING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    /// Pending reads by destination and length, each ending on its own.
    static TEST_READS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
    /// The next decommit is refused.
    pub(super) static FAIL_DECOMMIT: AtomicBool = AtomicBool::new(false);
    static TEST_TITLE_LOCK: AtomicBool = AtomicBool::new(false);
    static TEST_USED: AtomicU64 = AtomicU64::new(0);
    static TEST_BUDGET: AtomicU64 = AtomicU64::new(0);
    static TEST_STARVED: AtomicU8 = AtomicU8::new(0);
    static TEST_PEAK: AtomicU64 = AtomicU64::new(0);
    static TEST_CATEGORIES: [AtomicU64; CATEGORIES] = [const { AtomicU64::new(0) }; CATEGORIES];

    extern "system" fn test_lock(addr: usize) {
        // SAFETY: `addr` is the address of `TEST_TITLE_LOCK`.
        let flag = unsafe { &*(addr as *const AtomicBool) };
        while flag.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            std::hint::spin_loop();
        }
    }

    extern "system" fn test_unlock(addr: usize) {
        // SAFETY: `addr` is the address of `TEST_TITLE_LOCK`.
        let flag = unsafe { &*(addr as *const AtomicBool) };
        flag.store(false, Ordering::Release);
    }

    fn test_reads() -> std::sync::MutexGuard<'static, Vec<(usize, usize)>> {
        TEST_READS.lock().unwrap_or_else(|e| e.into_inner())
    }

    struct TestArena {
        base: usize,
    }

    impl TestArena {
        fn open(pages: usize, budget: u64) -> Self {
            Self::open_keeping(true, pages, budget)
        }

        /// With `CMAC_STREAM_KEEP_COMMIT` on or off.
        fn open_keeping(keep: bool, pages: usize, budget: u64) -> Self {
            use windows_sys::Win32::System::Memory::{MEM_RESERVE, PAGE_NOACCESS, VirtualAlloc};
            TEST_KEEP.store(keep, Relaxed);
            TEST_HEADROOM.store(8 << 30, Relaxed);
            TEST_TITLE_LOCK.store(false, Ordering::Release);
            TEST_USED.store(0, Relaxed);
            TEST_BUDGET.store(budget, Relaxed);
            TEST_STARVED.store(0, Relaxed);
            TEST_PEAK.store(0, Relaxed);
            install(
                Title {
                    lock: std::ptr::addr_of!(TEST_TITLE_LOCK) as usize,
                    lock_fn: (test_lock as extern "system" fn(usize)) as usize,
                    unlock_fn: (test_unlock as extern "system" fn(usize)) as usize,
                    used: TEST_USED.as_ptr() as usize,
                    budget: TEST_BUDGET.as_ptr() as usize,
                    starved: TEST_STARVED.as_ptr() as usize,
                    peak: TEST_PEAK.as_ptr() as usize,
                    categories: TEST_CATEGORIES[0].as_ptr() as usize,
                },
                // (vodka 0.8.0 c21b51c: a read writing at one byte.)
                |at, len| {
                    (at..at + len).contains(&TEST_WRITING.load(Relaxed))
                        || test_reads().iter().any(|&(a, n)| a < at + len && at < a + n)
                },
                None,
            );
            let len = pages * PAGE;
            // SAFETY: reserves `len` bytes of unbacked address space for the test arena.
            let ptr = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE, PAGE_NOACCESS) };
            assert!(!ptr.is_null(), "VirtualAlloc reserve failed");
            let base = ptr as usize;
            open(base, len);
            Self { base }
        }
    }

    impl Drop for TestArena {
        fn drop(&mut self) {
            use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
            FAIL_DECOMMIT.store(false, Relaxed);
            TEST_WRITING.store(0, Relaxed);
            test_reads().clear();
            clear_arena();
            TEST_HEADROOM.store(u64::MAX, Relaxed);
            TEST_KEEP.store(true, Relaxed);
            // SAFETY: `self.base` came from `VirtualAlloc(..., MEM_RESERVE, ...)`; `clear_arena`
            // drained all batches and no pager state references it any more.
            let ok = unsafe { VirtualFree(self.base as *mut _, 0, MEM_RELEASE) };
            assert_ne!(ok, 0, "VirtualFree release failed");
        }
    }

    const WAIT_READY_TIMEOUT: Duration = Duration::from_secs(5);

    impl RefusalKind {
        fn waiters(self) -> &'static AtomicUsize {
            match self {
                Self::Budget => &BUDGET_FREE.waiters[0],
                Self::CpuSlots(n) => &CPU_SLOT_FREE.waiters[Self::slot_index(n)],
                Self::GpuSlots(n) => &GPU_SLOT_FREE.waiters[Self::slot_index(n)],
            }
        }

        fn wait_lock(self) -> &'static Mutex<u64> {
            match self {
                Self::Budget => &BUDGET_FREE.wait.0,
                Self::CpuSlots(_) => &CPU_SLOT_FREE.wait.0,
                Self::GpuSlots(_) => &GPU_SLOT_FREE.wait.0,
            }
        }
    }

    struct ParkedWaiter {
        kind: RefusalKind,
        handle: Option<std::thread::JoinHandle<Duration>>,
    }

    impl ParkedWaiter {
        fn join(mut self) -> Duration {
            self.handle.take().expect("waiter already joined").join().expect("waiter thread should join")
        }
    }

    impl Drop for ParkedWaiter {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                match self.kind {
                    RefusalKind::Budget => BUDGET_FREE.notify_up_to(1),
                    RefusalKind::CpuSlots(_) => CPU_SLOT_FREE.notify_up_to(MAX_REUSABLE_SLOTS),
                    RefusalKind::GpuSlots(_) => GPU_SLOT_FREE.notify_up_to(MAX_REUSABLE_SLOTS),
                }
                let _ = handle.join();
            }
        }
    }

    fn spawn_parked_waiter(kind: RefusalKind, backoff: Duration) -> ParkedWaiter {
        let waiters_before = kind.waiters().load(Ordering::SeqCst);
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let handle = std::thread::spawn(move || {
            reset_refusal_spin();
            for _ in 0..REFUSAL_SPIN_THRESHOLD {
                backoff_refusal_with(kind, backoff);
            }
            let wait_start = Instant::now();
            backoff_refusal_with_hook(kind, backoff, move || {
                let _ = ready_tx.send(());
            });
            wait_start.elapsed()
        });
        let waiter = ParkedWaiter { kind, handle: Some(handle) };
        ready_rx
            .recv_timeout(WAIT_READY_TIMEOUT)
            .expect("waiter should reach condvar wait boundary before timeout");
        // `on_enter_wait` runs while the waiter holds `wait.0` right before
        // `Condvar::wait_timeout_while` atomically releases it and parks. Acquiring
        // `wait.0` proves the waiter reached the condvar wait boundary, and checking
        // `waiters` under `wait.0` verifies it has not already timed out and exited
        // before the test thread resumed.
        let _guard = kind.wait_lock().lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(
            kind.waiters().load(Ordering::SeqCst),
            waiters_before + 1,
            "waiter exited condvar wait before the test thread acquired the wait-boundary lock"
        );
        waiter
    }

    fn assert_all_waiters_zero() {
        assert_eq!(BUDGET_FREE.waiters[0].load(Ordering::SeqCst), 0);
        assert!(CPU_SLOT_FREE.waiters.iter().all(|w| w.load(Ordering::SeqCst) == 0));
        assert!(GPU_SLOT_FREE.waiters.iter().all(|w| w.load(Ordering::SeqCst) == 0));
    }

    fn single_virtual_map(size: u64) -> [u8; 40] {
        let mut map = [0u8; 40];
        map[0] = 1;
        map[1] = 0;
        map[32..40].copy_from_slice(&size.to_le_bytes());
        map
    }

    fn single_physical_map(size: u64) -> [u8; 40] {
        let mut map = [0u8; 40];
        map[0] = 0;
        map[1] = 1;
        map[32..40].copy_from_slice(&size.to_le_bytes());
        map
    }

    fn mixed_small_map(virtual_size: u64, physical_size: u64) -> [u8; 64] {
        let mut map = [0u8; 64];
        map[0] = 1;
        map[1] = 1;
        map[32..40].copy_from_slice(&virtual_size.to_le_bytes());
        map[56..64].copy_from_slice(&physical_size.to_le_bytes());
        map
    }

    fn map_dest(map: &[u8; 40]) -> usize {
        u64::from_le_bytes(map[24..32].try_into().expect("destination slice is 8 bytes")) as usize
    }

    /// vodka 0.8.0 c21b51c (skuza-oss/vodka#4232): a slot given back while
    /// a storage read still writes it, on a page a neighbour keeps, is not
    /// handed out until the read is done; its neighbours' free slots are.
    #[test]
    fn shared_slots_rest_while_a_storage_read_writes_them() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        if !slot_rest() {
            return;
        }
        for map in [single_virtual_map, single_physical_map] {
            let _arena = TestArena::open(1, PAGE as u64);
            let mut first = map(SLOT as u64);
            let mut neighbor = first;
            let mut next = map(14 * SLOT as u64);
            let mut reused = first;
            // SAFETY: single-chunk maps in the test arena, valid for each call.
            unsafe {
                assert!(alloc_map(first.as_mut_ptr()));
                assert!(alloc_map(neighbor.as_mut_ptr()));
                let at = map_dest(&first);
                assert_eq!(map_dest(&neighbor), at + SLOT);
                TEST_WRITING.store(at + SLOT - 1, Relaxed);
                free_map(first.as_mut_ptr());
                assert_eq!(state().as_ref().unwrap().resting_small.len(), 1);
                // The other free slots are handed out around the resting one.
                assert!(alloc_map(next.as_mut_ptr()));
                assert_eq!(map_dest(&next), at + 2 * SLOT);
                assert_eq!(TEST_USED.load(Relaxed), PAGE as u64);
                reset_refusal_spin();
                assert!(!alloc_map(reused.as_mut_ptr()));
                // The read done, the slot is handed out again.
                TEST_WRITING.store(0, Relaxed);
                reset_refusal_spin();
                assert!(alloc_map(reused.as_mut_ptr()));
                assert_eq!(map_dest(&reused), at);
                assert!(state().as_ref().unwrap().resting_small.is_empty());
                free_map(reused.as_mut_ptr());
                free_map(next.as_mut_ptr());
                free_map(neighbor.as_mut_ptr());
            }
            assert_eq!(TEST_USED.load(Relaxed), 0);
        }
    }

    /// The last slot of a page with a resting one takes the page through the
    /// whole-page check: it rests as a block until the read is done.
    #[test]
    fn a_page_emptied_around_a_resting_slot_leaves_the_list() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        if !slot_rest() {
            return;
        }
        let _arena = TestArena::open(2, 2 * PAGE as u64);
        let mut first = single_virtual_map(SLOT as u64);
        let mut neighbor = first;
        // SAFETY: as above.
        unsafe {
            assert!(alloc_map(first.as_mut_ptr()));
            assert!(alloc_map(neighbor.as_mut_ptr()));
            TEST_WRITING.store(map_dest(&first), Relaxed);
            free_map(first.as_mut_ptr());
            assert_eq!(state().as_ref().unwrap().resting_small.len(), 1);
            free_map(neighbor.as_mut_ptr());
            let st = state();
            let st = st.as_ref().unwrap();
            assert!(st.resting_small.is_empty());
            assert!(st.small.is_empty());
            assert_eq!(st.resting.len(), 1, "the page rests whole while the read writes it");
        }
        TEST_WRITING.store(0, Relaxed);
        assert_eq!(TEST_USED.load(Relaxed), 0);
    }

    #[test]
    fn sustained_refusal_yields_before_it_parks() {
        assert_eq!(refusal_backoff(16), RefusalBackoff::Spin);
        for count in [17, 64] {
            assert_eq!(refusal_backoff(count), RefusalBackoff::Yield);
        }
        for count in [65, 100_000, u32::MAX] {
            assert_eq!(refusal_backoff(count), RefusalBackoff::Park);
        }
    }

    #[test]
    fn refusal_backoff_skips_short_bursts_and_times_out() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        reset_refusal_spin();

        let t0 = Instant::now();
        for _ in 0..REFUSAL_SPIN_THRESHOLD {
            backoff_refusal_with(RefusalKind::Budget, Duration::from_millis(200));
        }
        assert!(t0.elapsed() < Duration::from_millis(50), "short bursts must not sleep");

        // A successful allocation restores the fast burst budget.
        reset_refusal_spin();
        let t1 = Instant::now();
        for _ in 0..REFUSAL_SPIN_THRESHOLD {
            backoff_refusal_with(RefusalKind::Budget, Duration::from_millis(200));
        }
        assert!(t1.elapsed() < Duration::from_millis(50), "reset_refusal_spin must restore burst budget");

        // A matching free epoch bump restores the fast burst budget.
        notify_freed(true, FreedSlots::default());
        let t2 = Instant::now();
        for _ in 0..REFUSAL_SPIN_THRESHOLD {
            backoff_refusal_with(RefusalKind::Budget, Duration::from_millis(200));
        }
        assert!(t2.elapsed() < Duration::from_millis(50), "notify_freed(true, _) must restore budget burst");

        // Next refusal exceeds the threshold and must sleep for the full backoff timeout.
        let wait_start = Instant::now();
        backoff_refusal_with(RefusalKind::Budget, Duration::from_millis(60));
        let waited = wait_start.elapsed();
        assert!(waited >= Duration::from_millis(35), "timeout path must park until backoff expires (waited {waited:?})");
        assert_all_waiters_zero();
    }

    #[test]
    fn refusal_backoff_wakes_promptly_at_wait_boundary() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        assert_all_waiters_zero();

        let waiter = spawn_parked_waiter(RefusalKind::Budget, Duration::from_secs(5));
        notify_freed(true, FreedSlots::default());

        let waited = waiter.join();
        assert!(waited < Duration::from_secs(1), "notify_freed should wake parked waiter promptly (waited {waited:?})");
        assert_all_waiters_zero();
    }

    #[test]
    fn slot_only_free_keeps_budget_backoff_throttled_until_last_slot_empties_page() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let breaches_before = BREACHES.load(Relaxed);
        let _arena = TestArena::open(4, (2 * PAGE) as u64);

        // Allocate two 4 KiB virtual chunks: both land in one 64 KiB small page,
        // leaving 64 KiB of budget headroom (used = 64 KiB, budget = 128 KiB).
        let mut map_a = single_virtual_map(SLOT as u64);
        let mut map_b = single_virtual_map(SLOT as u64);
        // SAFETY: valid 1-virtual-chunk resource maps for the duration of each call.
        assert!(unsafe { alloc_map(map_a.as_mut_ptr()) });
        // SAFETY: as above.
        assert!(unsafe { alloc_map(map_b.as_mut_ptr()) });
        assert_eq!(map_dest(&map_a) / PAGE, map_dest(&map_b) / PAGE, "both small chunks must share one 64 KiB page");
        assert_eq!(TEST_USED.load(Relaxed), PAGE as u64);

        // A 128 KiB map exceeds the 64 KiB remaining budget and is refused.
        let mut map_big = single_virtual_map((2 * PAGE) as u64);
        reset_refusal_spin();
        for _ in 0..REFUSAL_SPIN_THRESHOLD {
            // SAFETY: valid 1-virtual-chunk resource map.
            assert!(!unsafe { alloc_map(map_big.as_mut_ptr()) });
        }
        assert_eq!(TEST_STARVED.load(Relaxed), 1);

        // Slot-only free of `map_a` keeps the 64 KiB small page occupied and charged.
        // It must advance `CPU_SLOT_FREE` without advancing `BUDGET_FREE` or `GPU_SLOT_FREE`,
        // and without waking or resetting a budget-refused waiter.
        let budget_epoch_before = BUDGET_FREE.epoch(0);
        let cpu_epoch_before = CPU_SLOT_FREE.epoch(0);
        let gpu_epoch_before = GPU_SLOT_FREE.epoch(0);

        let cpu_slot_waiter = spawn_parked_waiter(RefusalKind::CpuSlots(1), Duration::from_secs(5));
        let budget_waiter = spawn_parked_waiter(RefusalKind::Budget, Duration::from_millis(250));

        // SAFETY: `map_a` holds a live 4 KiB allocation from `alloc_map` above.
        unsafe { free_map(map_a.as_mut_ptr()) };

        assert_eq!(TEST_USED.load(Relaxed), PAGE as u64, "partially occupied small page stays charged");
        assert_eq!(BUDGET_FREE.epoch(0), budget_epoch_before, "slot-only free must not advance BUDGET_FREE");
        assert_eq!(GPU_SLOT_FREE.epoch(0), gpu_epoch_before, "CPU slot-only free must not advance GPU_SLOT_FREE");
        assert_eq!(CPU_SLOT_FREE.epoch(0), cpu_epoch_before + 1, "CPU slot-only free must advance CPU_SLOT_FREE");

        let cpu_waited = cpu_slot_waiter.join();
        assert!(
            cpu_waited < Duration::from_secs(1),
            "CPU slot-only free must wake CPU slot waiter promptly (waited {cpu_waited:?})"
        );

        let budget_waited = budget_waiter.join();
        assert!(
            budget_waited >= Duration::from_millis(120),
            "slot-only free must not wake parked budget waiter early (waited {budget_waited:?})"
        );

        // Repeated slot churn on another thread inside the still-charged page must leave
        // the refusing thread's budget refusal streak throttled (not reset to 16 fresh retries).
        let mut map_c = single_virtual_map(SLOT as u64);
        let churner = std::thread::spawn(move || {
            for _ in 0..4 {
                // SAFETY: valid 4 KiB map allocated and freed in the already-charged small page.
                assert!(unsafe { alloc_map(map_c.as_mut_ptr()) });
                // SAFETY: as above.
                unsafe { free_map(map_c.as_mut_ptr()) };
            }
        });
        churner.join().expect("churn thread should join");
        assert_eq!(TEST_USED.load(Relaxed), PAGE as u64);
        assert_eq!(BUDGET_FREE.epoch(0), budget_epoch_before);
        let streak_wait_start = Instant::now();
        backoff_refusal_with(RefusalKind::Budget, Duration::from_millis(80));
        let streak_waited = streak_wait_start.elapsed();
        assert!(
            streak_waited >= Duration::from_millis(45),
            "slot-only churn on another thread must not reset budget refusal streak (waited {streak_waited:?})"
        );

        // Companion case: freeing the last live slot (`map_b`) empties the 64 KiB page,
        // lowers `g_mem_stream_pool_used`, advances `BUDGET_FREE`, and wakes a parked
        // budget waiter immediately.
        let empty_waiter = spawn_parked_waiter(RefusalKind::Budget, Duration::from_secs(5));

        // SAFETY: `map_b` holds the last live slot in the 64 KiB small page.
        unsafe { free_map(map_b.as_mut_ptr()) };

        assert_eq!(TEST_USED.load(Relaxed), 0, "emptying the small page must return charged bytes");
        assert_eq!(BUDGET_FREE.epoch(0), budget_epoch_before + 1, "returning charged bytes must advance BUDGET_FREE");
        let empty_waited = empty_waiter.join();
        assert!(
            empty_waited < Duration::from_secs(1),
            "emptying the small page must wake parked budget waiter promptly (waited {empty_waited:?})"
        );

        // With 128 KiB free again, the previously budget-refused 128 KiB map now succeeds.
        // SAFETY: valid 1-virtual-chunk 128 KiB map.
        assert!(unsafe { alloc_map(map_big.as_mut_ptr()) });
        assert_eq!(TEST_USED.load(Relaxed), (2 * PAGE) as u64);
        // SAFETY: `map_big` is live.
        unsafe { free_map(map_big.as_mut_ptr()) };
        assert_eq!(TEST_USED.load(Relaxed), 0);
        assert_all_waiters_zero();
        assert_eq!(BREACHES.load(Relaxed), breaches_before, "test must not trigger any allocator breaches");
    }

    #[test]
    fn partial_handout_budget_refusal_stays_throttled_across_unrelated_slot_churn() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let breaches_before = BREACHES.load(Relaxed);
        // 3 pages (192 KiB) budget: 1 CPU page (15/16 slots pinned) + 1 GPU page (16/16 slots
        // pinned) leaves 64 KiB of budget headroom and 1 free CPU slot.
        let _arena = TestArena::open(6, (3 * PAGE) as u64);

        let mut cpu_pinned = single_virtual_map((15 * SLOT) as u64);
        let mut gpu_pinned_a = single_physical_map((15 * SLOT) as u64);
        let mut gpu_pinned_b = single_physical_map(SLOT as u64);
        // SAFETY: valid single-chunk maps for the duration of each call.
        assert!(unsafe { alloc_map(cpu_pinned.as_mut_ptr()) });
        // SAFETY: as above.
        assert!(unsafe { alloc_map(gpu_pinned_a.as_mut_ptr()) });
        // SAFETY: as above.
        assert!(unsafe { alloc_map(gpu_pinned_b.as_mut_ptr()) });
        assert_eq!(
            map_dest(&gpu_pinned_a) / PAGE,
            map_dest(&gpu_pinned_b) / PAGE,
            "both GPU chunks must fill one 64 KiB GPU small page"
        );
        assert_eq!(TEST_USED.load(Relaxed), (2 * PAGE) as u64);

        // Mixed map: 8 KiB virtual (2 CPU slots) + 4 KiB physical (1 GPU slot). Combined
        // estimate rounds to 64 KiB, passing the precheck. The 8 KiB virtual chunk cannot
        // fit in the 1 free CPU slot and takes a temporary CPU page (consuming the 64 KiB
        // headroom); the 4 KiB physical chunk then hits the budget cap (no free GPU slots)
        // and rolls back the temporary CPU page.
        let mut mixed = mixed_small_map((2 * SLOT) as u64, SLOT as u64);
        reset_refusal_spin();
        for _ in 0..REFUSAL_SPIN_THRESHOLD {
            // SAFETY: valid 1-virtual + 1-physical chunk resource map.
            assert!(!unsafe { alloc_map(mixed.as_mut_ptr()) });
        }
        assert_eq!(TEST_USED.load(Relaxed), (2 * PAGE) as u64, "failed mixed hand-out must roll back");

        let budget_epoch_before = BUDGET_FREE.epoch(0);
        let cpu1_epoch_before = CPU_SLOT_FREE.epoch(0);
        let cpu2_epoch_before = CPU_SLOT_FREE.epoch(1);
        let gpu1_epoch_before = GPU_SLOT_FREE.epoch(0);

        let cpu1_waiter = spawn_parked_waiter(RefusalKind::CpuSlots(1), Duration::from_secs(5));
        let gpu1_waiter = spawn_parked_waiter(RefusalKind::GpuSlots(1), Duration::from_millis(250));

        // Churning the single remaining slot on the pinned CPU page must wake 1-slot CPU
        // waiters without waking or resetting the mixed map's `GpuSlots(1)` refusal streak.
        let mut map_churn = single_virtual_map(SLOT as u64);
        let churner = std::thread::spawn(move || {
            for _ in 0..4 {
                // SAFETY: valid 4 KiB virtual chunk fitting in the pinned CPU page's 1 free slot.
                assert!(unsafe { alloc_map(map_churn.as_mut_ptr()) });
                // SAFETY: as above.
                unsafe { free_map(map_churn.as_mut_ptr()) };
            }
        });
        churner.join().expect("churn thread should join");

        assert_eq!(TEST_USED.load(Relaxed), (2 * PAGE) as u64);
        assert_eq!(BUDGET_FREE.epoch(0), budget_epoch_before, "CPU 1-slot churn must not advance BUDGET_FREE");
        assert_eq!(GPU_SLOT_FREE.epoch(0), gpu1_epoch_before, "CPU 1-slot churn must not advance GPU_SLOT_FREE");
        assert_eq!(
            CPU_SLOT_FREE.epoch(1),
            cpu2_epoch_before,
            "CPU 1-slot churn must not advance 2-slot CPU epoch"
        );
        assert!(CPU_SLOT_FREE.epoch(0) > cpu1_epoch_before, "CPU 1-slot churn must advance 1-slot CPU epoch");

        let cpu1_waited = cpu1_waiter.join();
        assert!(
            cpu1_waited < Duration::from_secs(1),
            "CPU 1-slot churn must wake 1-slot CPU waiter promptly (waited {cpu1_waited:?})"
        );
        let gpu1_waited = gpu1_waiter.join();
        assert!(
            gpu1_waited >= Duration::from_millis(120),
            "CPU 1-slot churn must not wake parked GpuSlots(1) waiter early (waited {gpu1_waited:?})"
        );

        // The refusing thread's `GpuSlots(1)` streak must remain throttled across CPU churn.
        let streak_start = Instant::now();
        backoff_refusal_with(RefusalKind::GpuSlots(1), Duration::from_millis(80));
        let streak_waited = streak_start.elapsed();
        assert!(
            streak_waited >= Duration::from_millis(45),
            "unrelated CPU slot churn must not reset GpuSlots(1) refusal streak (waited {streak_waited:?})"
        );

        // Relevant slot free: releasing 1 GPU slot keeps `used` unchanged yet wakes
        // `GpuSlots(1)` promptly and lets the mixed map succeed.
        let gpu_slot_wake = spawn_parked_waiter(RefusalKind::GpuSlots(1), Duration::from_secs(5));
        // SAFETY: `gpu_pinned_b` holds a live 4 KiB GPU slot.
        unsafe { free_map(gpu_pinned_b.as_mut_ptr()) };
        assert_eq!(TEST_USED.load(Relaxed), (2 * PAGE) as u64);
        assert_eq!(BUDGET_FREE.epoch(0), budget_epoch_before);
        assert_eq!(GPU_SLOT_FREE.epoch(0), gpu1_epoch_before + 1);
        let gpu_slot_waited = gpu_slot_wake.join();
        assert!(
            gpu_slot_waited < Duration::from_secs(1),
            "relevant GPU slot free must wake GpuSlots(1) waiter promptly (waited {gpu_slot_waited:?})"
        );
        // SAFETY: valid mixed map; now succeeds using the 64 KiB headroom + freed GPU slot.
        assert!(unsafe { alloc_map(mixed.as_mut_ptr()) });
        assert_eq!(TEST_USED.load(Relaxed), (3 * PAGE) as u64);
        // SAFETY: `mixed` is live.
        unsafe { free_map(mixed.as_mut_ptr()) };

        // Re-fill the GPU small page so `mixed` is blocked again, then verify that freeing
        // budget headroom (emptying the pinned CPU page) also wakes `GpuSlots(1)` promptly
        // and lets `mixed` succeed.
        // SAFETY: valid 4 KiB physical chunk.
        assert!(unsafe { alloc_map(gpu_pinned_b.as_mut_ptr()) });
        assert_eq!(TEST_USED.load(Relaxed), (2 * PAGE) as u64);
        // SAFETY: valid mixed map; blocked again with GPU page full and 64 KiB headroom.
        assert!(!unsafe { alloc_map(mixed.as_mut_ptr()) });

        let budget_epoch_before_empty = BUDGET_FREE.epoch(0);
        let gpu_epoch_before_empty = GPU_SLOT_FREE.epoch(0);
        let budget_wake = spawn_parked_waiter(RefusalKind::GpuSlots(1), Duration::from_secs(5));
        // SAFETY: `cpu_pinned` holds all live slots of the CPU small page.
        unsafe { free_map(cpu_pinned.as_mut_ptr()) };
        assert_eq!(TEST_USED.load(Relaxed), PAGE as u64);
        assert_eq!(BUDGET_FREE.epoch(0), budget_epoch_before_empty + 1);
        assert_eq!(GPU_SLOT_FREE.epoch(0), gpu_epoch_before_empty + 1);
        let budget_wake_waited = budget_wake.join();
        assert!(
            budget_wake_waited < Duration::from_secs(1),
            "freeing budget headroom must wake GpuSlots(1) waiter promptly (waited {budget_wake_waited:?})"
        );
        // SAFETY: valid mixed map; now succeeds with 128 KiB budget headroom.
        assert!(unsafe { alloc_map(mixed.as_mut_ptr()) });
        assert_eq!(TEST_USED.load(Relaxed), (3 * PAGE) as u64);

        // SAFETY: clean up all live maps.
        unsafe {
            free_map(mixed.as_mut_ptr());
            free_map(gpu_pinned_b.as_mut_ptr());
            free_map(gpu_pinned_a.as_mut_ptr());
        }
        assert_eq!(TEST_USED.load(Relaxed), 0);
        assert_all_waiters_zero();
        assert_eq!(BREACHES.load(Relaxed), breaches_before, "test must not trigger any allocator breaches");
    }

    #[test]
    fn content_given_up_while_nothing_is_refused_says_a_line_at_most_once_a_minute() {
        const MIB: u64 = 1 << 20;
        let t0 = Instant::now();
        let mut g = GivenUp::new();
        // Nothing given up since the start: no line, however many reports.
        assert_eq!(g.note(t0, 0), None);
        assert_eq!(g.note(t0 + Duration::from_secs(3), 0), None);
        // The first bytes given up say a line at once, the whole window, and
        // are marked as the session's first so the caller can say it at INFO.
        assert_eq!(
            g.note(t0 + Duration::from_secs(10), 8 * MIB),
            Some((8 * MIB, None, true))
        );
        // Then the throttle holds, but the bytes are kept, not dropped.
        assert_eq!(g.note(t0 + Duration::from_secs(30), 12 * MIB), None);
        // A report one millisecond early is still too early.
        assert_eq!(
            g.note(
                t0 + GIVEN_UP_EVERY + Duration::from_secs(10) - Duration::from_millis(1),
                20 * MIB
            ),
            None
        );
        // At the minute the window's bytes go out together. (The gap is
        // from when the last line was said, at t0 + 10 s.) This one is not
        // the session's first, so it is for DEBUG.
        assert_eq!(
            g.note(t0 + GIVEN_UP_EVERY + Duration::from_secs(10), 20 * MIB),
            Some((12 * MIB, Some(GIVEN_UP_EVERY), false))
        );
        // A report where the total did not move says nothing, even once the
        // throttle has expired.
        assert_eq!(g.note(t0 + Duration::from_secs(150), 20 * MIB), None);
        // The next window counts from where the last line left the total,
        // and says how long it has been since that line.
        assert_eq!(
            g.note(t0 + Duration::from_secs(200), 28 * MIB),
            Some((8 * MIB, Some(Duration::from_secs(130)), false))
        );
    }

    #[test]
    fn a_line_about_given_up_content_says_the_window_and_its_limit() {
        let first = given_up_line(3 << 20, None);
        assert!(first.contains("3.0 MB"), "{first}");
        // The counter is process-wide and starts at zero, so the first line
        // must not claim to cover only the layer's own lifetime.
        assert!(first.contains("since the process started"), "{first}");
        assert!(!first.contains("since the layer started"), "{first}");
        // It must not claim anything about refusals: that is #631's line.
        assert!(!first.contains("nothing refused"), "{first}");
        assert!(first.contains("committed"), "{first}");
        let later = given_up_line((3 << 20) + (1 << 19), Some(GIVEN_UP_EVERY));
        assert!(later.contains("3.5 MB"), "{later}");
        assert!(later.contains("in the last 60 s"), "{later}");
    }

    #[test]
    fn a_report_whose_total_has_not_moved_still_says_the_bytes_it_holds() {
        // The bug this guards, in both the shapes it had: a report that
        // only asked whether the total moved would skip the lock, and bytes
        // held back by the throttle would wait for the next page given up -
        // which on a pool that has gone quiet may never come. Reading the
        // "held" flag beside the total as two relaxed atomics let a report
        // read a stale "not held" against a fresh total and skip the lock
        // with bytes held, so the lock is now taken on every report.
        const MIB: u64 = 1 << 20;
        let t0 = Instant::now();
        let mut g = GivenUp::new();
        // Nothing given up yet: the lock changes nothing.
        assert_eq!(g.note(t0, 0), None);
        // The first bytes go out at once, so the window opens.
        assert_eq!(g.note(t0, 10 * MIB), Some((10 * MIB, None, true)));
        // More bytes inside the throttle are held, not said.
        assert_eq!(g.note(t0 + Duration::from_secs(5), 20 * MIB), None);
        // The total then does not move at all. A report whose fast path
        // asked "did it move, and is anything held?" could answer "no" with
        // a stale flag and never take the lock again; taking it, the held
        // bytes go out as soon as the throttle allows, with no further page
        // given up needed.
        assert_eq!(
            g.note(t0 + GIVEN_UP_EVERY, 20 * MIB),
            Some((10 * MIB, Some(GIVEN_UP_EVERY), false))
        );
        // And with them said, further reports with nothing new are quiet.
        assert_eq!(g.note(t0 + Duration::from_secs(200), 20 * MIB), None);
    }

    #[test]
    fn an_older_report_arriving_late_does_not_count_its_bytes_twice() {
        // The total is sampled before the lock, so with more than one caller
        // an older sample can reach `note` after a newer one. `seen` must then
        // stay at the larger figure, or the next report sees a fall, adds the
        // difference again, and the line overstates what was given up.
        const MIB: u64 = 1 << 20;
        let t0 = Instant::now();
        let mut g = GivenUp::new();
        assert_eq!(g.note(t0, 10 * MIB), Some((10 * MIB, None, true)));
        // A stale sample of 8 MiB arrives after the 10 MiB one. Nothing new was
        // given up, so it must neither say a line nor move `seen` back.
        assert_eq!(g.note(t0 + Duration::from_secs(1), 8 * MIB), None);
        assert_eq!(g.seen, 10 * MIB);
        // The next genuine rise counts only the bytes beyond 10 MiB.
        assert_eq!(
            g.note(t0 + GIVEN_UP_EVERY, 12 * MIB),
            Some((2 * MIB, Some(GIVEN_UP_EVERY), false))
        );
    }
}

/// For tests of what the whole process shares, of this module and others.
#[cfg(test)]
pub(crate) mod alone {
    /// Runs `test` (its full name) alone in a process of its own with the
    /// environment `set`, and checks that it passed there; false in that
    /// process.
    pub(crate) fn run(test: &str, set: &[(&str, &str)]) -> bool {
        const CHILD: &str = "TEST_CMAC_ALONE";
        if std::env::var_os(CHILD).is_some() {
            return false;
        }
        let out = std::process::Command::new(std::env::current_exe().expect("this test binary"))
            .args(["--exact", test, "--nocapture"])
            .env(CHILD, "1")
            .envs(set.iter().copied())
            .output()
            .expect("the test's own process");
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
        true
    }
}