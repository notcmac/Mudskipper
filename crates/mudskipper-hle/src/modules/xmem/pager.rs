//! The layer's allocator of streamed memory in place of the title's pager
//! (`MUD_PAGER=1`; unset, nothing here runs and the title's pager, its page
//! pool and its page-mapping copies stay as they are; off by default since
//! the 2026-12-06 evening merge, plan rule 1).
//!
//! Ported from larp (the larp tree beside Mudskipper, `nvidia/larp`,
//! `crates/larp-gpu/src/pager.rs`, with cnf-amd's index of DirectStorage's
//! destinations and its debug line that takes no lock unasked;
//! GPL-3.0-or-later). The differences:
//! - Mip levels lie in the arena too. larp holds them on the card under
//!   handles that are no memory (its `mips`, `texevents`); here the title's
//!   mip functions, replaced with larp's transcriptions
//!   (`apps/mudskipper` `pager_mips.rs`), are handed out ranges of the arena
//!   ([`mip_hand_out`]), real memory, and the title's own view writers and
//!   readers serve them as on the console.
//! - Nothing of larp's GPU side comes with it (its pieces, reserved buffers,
//!   texture events and texture heaps): the arena is ordinary title memory,
//!   write-watched like any plain reservation, and Mudskipper's GPU side
//!   serves it as it serves the rest (the shadow, placed textures). It is
//!   told of every commit and decommit as of a mapping and an unmapping
//!   (`mudskipper_gpu::title_memory_remapped`, `_unmapping`, under
//!   `title_memory_remapping`), and keeps a bit per committed page
//!   (`mudskipper_gpu::arena`) that answers whether a texture is there.
//! - The arena is twice the window's size: the resource maps and the mip
//!   ranges share it, as they shared the window on the console, and the buddy
//!   rounds a block up to a power of two of pages. Address space only.
//! - The title's budget is never lowered (larp's `--stream-budget` is not
//!   ported: it would take texture room).
//!
//! **What it replaces.** The title's pager handed streamed resources ranges
//! in two windows (A for the CPU, B for the GPU) and mapped pool pages under
//! them with page-mapping calls on its own copy queue: some 6,000 pages a
//! second while driving, its scattered maps under its batch ring's lock, and
//! DirectStorage's status entries held behind the copies (`xmem` `soft`).
//! Here the windows are one arena of ordinary title memory, and nothing is
//! mapped: the front end replaces the pager's entry points whole and they
//! call this module. `xmem_pager_init` publishes the arena as both windows.
//!
//! **The shapes** (as the title's pager hands them out, larp's reading):
//! - a chunk of over 61441 bytes gets a block of its own: 64 KiB pages, a
//!   power of two of them, aligned to its size, from a buddy allocator; the
//!   lowest free address that fits is taken; its first pages, as many as the
//!   chunk's size rounded to 64 KiB, are committed;
//! - a smaller chunk gets 4 KiB slots in a small page (one 64 KiB page of 16
//!   slots); CPU chunks, GPU chunks and mip ranges never share a page;
//! - a map with a page count (`small_pages`, the trim of its last virtual
//!   chunk) gives back all of that chunk but its first slots.
//!
//! **The budget.** The title's counter `g_mem_stream_pool_used` is kept as
//! its pager kept it, under its own lock (`g_xmem_pager_lock`, through its
//! lock functions): a block adds its chunk's size rounded to 64 KiB, a new
//! small page of maps 64 KiB, an emptied one takes it back. A map whose
//! estimate does not fit under the budget is refused and sets
//! `g_mem_stream_starved`. Mip ranges are not counted here: the title's mip
//! functions count their own (`xmem_stream_pool_release`), as before.
//!
//! **Reads in flight.** A block or emptied small page that a DirectStorage
//! read still writes (asked of its index of destinations) rests until it
//! does not, and is looked at again before the next block is taken; its
//! pages are decommitted only then.
//!
//! **Checks.** Every hand-out comes from free space only; every release is
//! checked against what is live there, and one that does not match is
//! refused and said ([`breach`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The pager's page and a small page's slot.
pub const PAGE: usize = 64 << 10;
const SLOT: usize = 4 << 10;
/// The smallest chunk that gets a block of its own (the title's
/// `xmem_pager_alloc_resource_map`: a chunk of 0 to 61441 bytes gets slots).
const BIG: u64 = 61442;
/// Orders of the buddy allocator: blocks of 1 to 2^MAX_ORDER pages.
const MAX_ORDER: usize = 20;
/// The arena's size in windows' sizes ([`open`]).
pub const ARENA_WINDOWS: usize = 2;

/// Whether the launch wants the pager's replacement: `MUD_PAGER=1`.
/// Mudskipper(1) had it on by default after the matched A/B of 14:10 and
/// 14:22 on 2026-12-06 (an AMD card); off by default again since the
/// evening merge that day, plan rule 1: on by default only once the NVIDIA
/// card's A/B is in too.
pub fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    *ON.get_or_init(|| std::env::var("MUD_PAGER").map_or(true, |v| v.trim() != "0"))
}

/// Whether the replacements are all in (`apps/mudskipper` `pager.rs`): from
/// then on DirectStorage keeps its index of destinations. Never on without `MUD_PAGER=1`.
static LIVE: AtomicBool = AtomicBool::new(false);

pub fn live() -> bool {
    LIVE.load(Relaxed)
}

/// Every replacement is in; call before the title runs.
pub fn set_live() {
    LIVE.store(true, Relaxed);
}

/// Where the title keeps what the allocator works with: offsets resolved to
/// addresses in its image.
#[derive(Clone, Copy, Debug)]
pub struct Title {
    /// `g_xmem_pager_lock` and the title's functions that take and give it
    /// (`fn(&lock)`).
    pub lock: usize,
    pub lock_fn: usize,
    pub unlock_fn: usize,
    /// `g_mem_stream_pool_used`, `g_mem_stream_pool_budget` (eight bytes
    /// each), `g_mem_stream_starved` (a byte) and the used count's peak.
    pub used: usize,
    pub budget: usize,
    pub starved: usize,
    pub peak: usize,
}

static TITLE: OnceLock<Title> = OnceLock::new();
/// Whether a DirectStorage read not finished writes `[at, at + len)`
/// (`crate::modules::dstorage::destination_in_flight`).
static IN_FLIGHT: OnceLock<fn(usize, usize) -> bool> = OnceLock::new();
/// The arena's start and length, from [`open`].
static ARENA: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

/// The front end will replace the pager's entry points; `title` is where
/// the title keeps its lock and counters, `in_flight` whether a storage read
/// still writes a range. Call before the title runs.
pub fn install(title: Title, in_flight: fn(usize, usize) -> bool) {
    let _ = TITLE.set(title);
    let _ = IN_FLIGHT.set(in_flight);
}

/// Whether arena memory at `at` is the GPU's: in a GPU block, a mip range,
/// or a small page of theirs; not a map's CPU memory, nor free
/// (`MUD_TEX_RAM_RELEASE`, `crate::modules::dstorage`'s `release`, lets go
/// of the GPU's alone).
pub fn gpu_memory(at: usize) -> bool {
    state().as_ref().is_some_and(|st| st.gpu_memory(at))
}

impl State {
    /// [`gpu_memory`] of this state.
    fn gpu_memory(&self, at: usize) -> bool {
        if self.mip_at(at).is_some() {
            return true;
        }
        let Some(page) = self.page_of(at) else { return false };
        if let Some(small) = self.small.get(&page) {
            return usize::from(small.class) != Kind::Cpu.class();
        }
        self.blocks.range(..=page).next_back().is_some_and(|(&first, b)| page - first < 1u32 << b.order && b.kind != Kind::Cpu)
    }
}

/// Whether `[at, at + len)` lies in the arena (none before [`open`]).
pub fn in_arena(at: usize, len: usize) -> bool {
    let (base, size) = (ARENA[0].load(Relaxed), ARENA[1].load(Relaxed));
    size != 0 && at >= base && at.checked_add(len).is_some_and(|end| end <= base + size)
}

/// The arena `[base, base + len)` was reserved (in place of
/// `xmem_pager_init`): hand-outs come from it from now on.
pub fn open(base: usize, len: usize) {
    let pages = (len / PAGE) as u32;
    ARENA[0].store(base, Relaxed);
    ARENA[1].store(pages as usize * PAGE, Relaxed);
    let in_flight = IN_FLIGHT.get().copied();
    *state() = Some(State::new(base, pages, in_flight, system_change).with_warm(keep_pages().min(pages)));
    mudskipper_gpu::arena::open(base, pages as usize * PAGE);
    // Reserved without the write watch (`apps/mudskipper` `pager.rs`): the
    // GPU side guards it as view memory and does not ask the kernel.
    mudskipper_gpu::arena::guard();
    // Counted with the streamed memory where the GPU side guards blocks.
    mudskipper_gpu::title_memory_streamed(base, pages as usize * PAGE);
    tracing::info!(
        base = format_args!("{base:#x}"),
        len = format_args!("{:#x}", pages as usize * PAGE),
        "pager (MUD_PAGER): the layer's allocator serves the streaming pager's hand-outs and the mip ranges from this \
         arena (both of the pager's windows)"
    );
}

/// The arena of `len` bytes could not be reserved: the pager's windows stay
/// unset (said).
pub fn not_reserved(len: usize) {
    tracing::error!(
        len = format_args!("{len:#x}"),
        "pager (MUD_PAGER): the arena could not be reserved; the pager's windows stay unset"
    );
}

/// The title's counters the allocator keeps (behind the title's lock).
trait Pool {
    fn used(&self) -> u64;
    fn set_used(&self, v: u64);
    fn budget(&self) -> u64;
    fn starve(&self);
    fn peak(&self);
}

/// The title's lock, held while this lives.
struct Locked(&'static Title);

impl Locked {
    fn take() -> Locked {
        let t = TITLE.get().expect("the allocator is installed before the title runs");
        // SAFETY: the title's lock function on its lock, as its pager calls it.
        let lock: extern "system" fn(usize) = unsafe { std::mem::transmute(t.lock_fn) };
        lock(t.lock);
        Locked(t)
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        // SAFETY: as above.
        let unlock: extern "system" fn(usize) = unsafe { std::mem::transmute(self.0.unlock_fn) };
        unlock(self.0.lock);
    }
}

impl Pool for Locked {
    fn used(&self) -> u64 {
        // SAFETY: the title's counter, eight bytes in its image; written
        // under the lock this holds.
        unsafe { (self.0.used as *const u64).read_volatile() }
    }
    fn set_used(&self, v: u64) {
        // SAFETY: as above.
        unsafe { (self.0.used as *mut u64).write_volatile(v) }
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
    /// A mip range ([`mip_hand_out`]).
    Mip,
}

impl Kind {
    /// The class of small page it takes slots in.
    fn class(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug)]
struct Block {
    order: u8,
    kind: Kind,
    /// Its first pages that are committed: its chunk's (a map's block).
    committed: u32,
}

/// A small page: its class ([`Kind::class`]) and which of its 16 slots are
/// handed out.
#[derive(Clone, Copy, Debug)]
struct Small {
    class: u8,
    used: u16,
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
    fn new(pages: u32) -> Buddy {
        let mut free = vec![BTreeSet::new(); MAX_ORDER + 1];
        let mut at = 0u32;
        while at < pages {
            let order = (0..=MAX_ORDER as u32)
                .rev()
                // (`is_multiple_of`, as CI's clippy asks, 2026-12-06.)
                .find(|&k| at.is_multiple_of(1 << k) && at as u64 + (1u64 << k) <= pages as u64)
                .unwrap_or(0);
            free[order as usize].insert(at);
            at += 1 << order;
        }
        Buddy { free }
    }

    /// A block of 2^`order` pages: the lowest free one that fits.
    fn take(&mut self, order: usize) -> Option<u32> {
        if order > MAX_ORDER {
            return None;
        }
        let (mut k, at) =
            (order..=MAX_ORDER).filter_map(|k| Some((k, *self.free[k].first()?))).min_by_key(|&(_, at)| at)?;
        self.free[k].remove(&at);
        while k > order {
            k -= 1;
            self.free[k].insert(at + (1 << k));
        }
        Some(at)
    }

    /// A block of 2^`order` pages: the highest free one that fits, cut from
    /// the top of the block it comes from.
    fn take_high(&mut self, order: usize) -> Option<u32> {
        if order > MAX_ORDER {
            return None;
        }
        let (mut k, mut at) =
            (order..=MAX_ORDER).filter_map(|k| Some((k, *self.free[k].last()?))).max_by_key(|&(k, at)| at + (1 << k))?;
        self.free[k].remove(&at);
        while k > order {
            k -= 1;
            self.free[k].insert(at);
            at += 1 << k;
        }
        Some(at)
    }

    /// The block of 2^`order` pages at `at` (aligned to its size), if it is
    /// free, whole or as part of a larger free block (cut from it).
    fn take_at(&mut self, at: u32, order: usize) -> bool {
        if order > MAX_ORDER || !at.is_multiple_of(1 << order) {
            return false;
        }
        let Some(mut k) = (order..=MAX_ORDER).find(|&k| self.free[k].contains(&(at & !((1u32 << k) - 1)))) else {
            return false;
        };
        let mut base = at & !((1u32 << k) - 1);
        self.free[k].remove(&base);
        while k > order {
            k -= 1;
            if at & (1 << k) != 0 {
                self.free[k].insert(base);
                base += 1 << k;
            } else {
                self.free[k].insert(base + (1 << k));
            }
        }
        true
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

/// A change of the arena's pages: commit or decommit; with the warm pool
/// (`MUD_PAGER_KEEP_MB`) also keep (given back but left committed) and
/// rewarm (kept pages handed out again, no commit).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Change {
    Commit,
    Decommit,
    /// The GPU side is told of an unmapping as at a decommit, and the pages
    /// stay committed, read-write. False: they could not be kept (a page
    /// with no memory, `MUD_TEX_RAM_RELEASE`) and were decommitted instead.
    Keep,
    /// The pages are zeroed, as a fresh commit's are, and the GPU side is
    /// told of a mapping as at a commit; nothing is asked of the system (the
    /// pages are committed already).
    Rewarm,
}

/// Makes a change of `[at, at + len)`; false if the host refused.
type Changer = fn(Change, usize, usize) -> bool;

/// The warm pool's cap in pages (`MUD_PAGER_KEEP_MB`, megabytes; unset or 0:
/// off, every page given back is decommitted as before). 2026-12-12, the
/// HLE sweep's F2: about 1,000 commits and decommits a second came and went
/// while the total stayed flat; each decommit is an address-space lock and a
/// TLB shootdown, each commit zero-fill faults. Kept pages are zeroed when
/// handed out again ([`Change::Rewarm`]), as a fresh commit's are: the
/// title's own pager would not need it (`FUN_14014c640` → `FUN_1400f7c20` →
/// `FUN_14221bad0` records page-map commands, no fill), but no stale bytes
/// can then show (the user, 2026-12-12).
fn keep_pages() -> u32 {
    static PAGES: OnceLock<u32> = OnceLock::new();
    *PAGES.get_or_init(|| {
        let mb = std::env::var("MUD_PAGER_KEEP_MB").ok().and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0);
        let pages = mb.saturating_mul(((1 << 20) / PAGE) as u32);
        if pages != 0 {
            tracing::info!(
                mb,
                "pager (MUD_PAGER_KEEP_MB): the warm pool is on: pages given back stay committed up to this many MB \
                 and are handed out first; the GPU side is told of unmappings and mappings as before"
            );
        }
        pages
    })
}

/// The change, told to the GPU side as the runtime tells it of a mapping
/// and an unmapping (`xmem`), and to the arena's bits.
fn system_change(change: Change, at: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_DECOMMIT, PAGE_READWRITE, VirtualAlloc, VirtualFree};
    match change {
        Change::Commit => {
            let done = {
                // (Only the reads in place that meet this range wait, with
                // `MUD_REMAP_RANGE_LOCK`; else the whole lock, as before.)
                let asked = std::time::Instant::now();
                let _changing = mudskipper_gpu::title_memory_remapping_at(at, len);
                LOCK_WAIT_MOST_NS.fetch_max(asked.elapsed().as_nanos() as u64, Relaxed);
                // SAFETY: pages of the arena's reservation, which is ours.
                let done = !unsafe { VirtualAlloc(at as *const _, len, MEM_COMMIT, PAGE_READWRITE) }.is_null();
                if done {
                    mudskipper_gpu::title_memory_remapped(at, len);
                }
                done
            };
            if done {
                mudskipper_gpu::arena::set(at, len, true);
            }
            done
        }
        Change::Decommit => {
            mudskipper_gpu::arena::set(at, len, false);
            let asked = std::time::Instant::now();
            let _changing = mudskipper_gpu::title_memory_remapping_at(at, len);
            LOCK_WAIT_MOST_NS.fetch_max(asked.elapsed().as_nanos() as u64, Relaxed);
            mudskipper_gpu::title_memory_unmapping(at, len);
            // SAFETY: pages of the arena's reservation that nothing is handed
            // out in and no storage read writes.
            let done = unsafe { VirtualFree(at as *mut _, len, MEM_DECOMMIT) } != 0;
            if !done {
                mudskipper_gpu::arena::set(at, len, true);
            }
            done
        }
        Change::Keep => {
            use windows_sys::Win32::System::Memory::VirtualProtect;
            mudskipper_gpu::arena::set(at, len, false);
            let asked = std::time::Instant::now();
            let _changing = mudskipper_gpu::title_memory_remapping_at(at, len);
            LOCK_WAIT_MOST_NS.fetch_max(asked.elapsed().as_nanos() as u64, Relaxed);
            mudskipper_gpu::title_memory_unmapping(at, len);
            // The GPU side forgot its guards there (a decommit would take
            // them away): write access back, before the change ends and a
            // refresh may guard them again (then known, and opened at the
            // mapping). It fails where a page has no memory (let go by
            // `MUD_TEX_RAM_RELEASE`): then decommitted, as before.
            let mut old = 0;
            // SAFETY: pages of the arena's reservation that nothing is handed
            // out in and no storage read writes.
            if unsafe { VirtualProtect(at as *const _, len, PAGE_READWRITE, &mut old) } != 0 {
                return true;
            }
            // SAFETY: as above.
            if unsafe { VirtualFree(at as *mut _, len, MEM_DECOMMIT) } == 0 {
                mudskipper_gpu::arena::set(at, len, true);
                tracing::error!(
                    at = format_args!("{at:#x}"),
                    len = format_args!("{len:#x}"),
                    error = std::io::Error::last_os_error().to_string(),
                    "pager (MUD_PAGER_KEEP_MB): pages that could not be kept could not be decommitted either; they stay \
                     committed"
                );
            }
            false
        }
        Change::Rewarm => {
            // Zeroed first, as a fresh commit's pages are (the system fills
            // them with zeros at their first touch): the title gets what it
            // got before, never a block's stale bytes (2026-12-12, the
            // user's (words left out); the cost is about that of the zero-fill
            // faults a fresh commit would take). Nothing uses the pages yet:
            // no hand-out holds them, the GPU side has them unmapped.
            // SAFETY: committed read-write pages of the arena's reservation
            // that nothing is handed out in.
            unsafe { std::ptr::write_bytes(at as *mut u8, 0, len) };
            {
                let asked = std::time::Instant::now();
                let _changing = mudskipper_gpu::title_memory_remapping_at(at, len);
                LOCK_WAIT_MOST_NS.fetch_max(asked.elapsed().as_nanos() as u64, Relaxed);
                mudskipper_gpu::title_memory_remapped(at, len);
            }
            mudskipper_gpu::arena::set(at, len, true);
            true
        }
    }
}

/// A mip range ([`mip_hand_out`]).
#[derive(Clone, Debug)]
struct Mip {
    size: u64,
    place: Place,
}

#[derive(Clone, Debug)]
enum Place {
    /// A block of 2^`order` pages from `page`, with a bit per page committed.
    Block { page: u32, order: u8, committed: Vec<u64> },
    /// `n` slots of a small page of mip ranges (committed with their page).
    Slots { n: u32 },
}

struct State {
    base: usize,
    pages: u32,
    buddy: Buddy,
    /// Live blocks of maps by first page.
    blocks: BTreeMap<u32, Block>,
    /// Small pages by page, and per class (CPU 0, GPU 1, mip 2) and longest
    /// free run (1 to 16) the pages that have it.
    small: BTreeMap<u32, Small>,
    runs: [[BTreeSet<u32>; 17]; 3],
    /// Live mip ranges by address.
    mips: BTreeMap<usize, Mip>,
    /// Blocks given back while a storage read still wrote them (first page,
    /// order, the committed runs of pages and whether it was taken from the
    /// top): free again once it does not ([`State::settle`]).
    resting: Vec<(u32, usize, Vec<(u32, u32)>, bool)>,
    /// What maps hold, by the allocator's own count (blocks by their chunks'
    /// bytes rounded to 64 KiB, small pages of maps 64 KiB each), and what
    /// mip ranges hold (their sizes).
    counted: u64,
    mip_bytes: u64,
    in_flight: Option<fn(usize, usize) -> bool>,
    change: Changer,
    /// The warm pool (`MUD_PAGER_KEEP_MB`); None: off.
    warm: Option<Warm>,
}

/// Pages given back that stay committed, up to a cap, and the blocks they
/// were given back in, handed out first ([`keep_pages`]).
struct Warm {
    /// The cap, in pages.
    cap: u32,
    /// A bit per page of the arena: committed and handed out to nobody (or
    /// past what a live block committed).
    bits: Vec<u64>,
    count: u32,
    /// Blocks given back warm, by side (0: taken from the bottom, the GPU
    /// chunks'; 1: from the top) and order, to be taken first. Hints only:
    /// one no longer free or warm is dropped when met.
    hints: [Vec<BTreeSet<u32>>; 2],
}

impl Warm {
    fn new(cap: u32, pages: u32) -> Warm {
        Warm {
            cap,
            bits: vec![0; (pages as usize).div_ceil(64)],
            count: 0,
            hints: std::array::from_fn(|_| vec![BTreeSet::new(); MAX_ORDER + 1]),
        }
    }

    fn is(&self, page: u32) -> bool {
        self.bits.get(page as usize / 64).is_some_and(|w| w >> (page % 64) & 1 != 0)
    }

    fn mark(&mut self, page: u32, pages: u32, warm: bool) {
        for p in page..page + pages {
            let (w, b) = (p as usize / 64, 1u64 << (p % 64));
            if (self.bits[w] & b != 0) == warm {
                continue;
            }
            self.bits[w] ^= b;
            if warm {
                self.count += 1;
            } else {
                self.count -= 1;
            }
        }
    }

    /// A block given back warm, to be taken first; stale hints of its set
    /// go once the set outgrows what the pool can hold.
    fn hint(&mut self, page: u32, order: usize, high: bool) {
        let limit = (self.cap as usize).max(64);
        let set = &mut self.hints[usize::from(high)][order];
        set.insert(page);
        if set.len() > limit {
            let bits = &self.bits;
            set.retain(|&p| bits.get(p as usize / 64).is_some_and(|w| w >> (p % 64) & 1 != 0));
        }
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    fn new(base: usize, pages: u32, in_flight: Option<fn(usize, usize) -> bool>, change: Changer) -> State {
        State {
            base,
            pages,
            buddy: Buddy::new(pages),
            blocks: BTreeMap::new(),
            small: BTreeMap::new(),
            runs: std::array::from_fn(|_| std::array::from_fn(|_| BTreeSet::new())),
            mips: BTreeMap::new(),
            resting: Vec::new(),
            counted: 0,
            mip_bytes: 0,
            in_flight,
            change,
            warm: None,
        }
    }

    /// With the warm pool of `cap` pages (0: none).
    fn with_warm(mut self, cap: u32) -> State {
        self.warm = (cap != 0).then(|| Warm::new(cap, self.pages));
        self
    }

    fn address(&self, page: u32) -> usize {
        self.base + page as usize * PAGE
    }

    /// The arena page of `address`, if it lies in the arena.
    fn page_of(&self, address: usize) -> Option<u32> {
        let off = address.checked_sub(self.base)?;
        let page = (off / PAGE) as u32;
        (page < self.pages).then_some(page)
    }

    /// Whether a storage read still writes the block of 2^`order` pages at
    /// `page`. Asks DirectStorage's index of destinations: counted, with
    /// its time.
    fn written(&self, page: u32, order: usize) -> bool {
        let Some(f) = self.in_flight else { return false };
        let started = std::time::Instant::now();
        let written = f(self.address(page), PAGE << order);
        add(IN_FLIGHT_ASKS, 1);
        add(IN_FLIGHT_NS, started.elapsed().as_nanos() as u64);
        written
    }

    /// A block nothing holds any more, with its committed runs of pages,
    /// goes back to the free ones and its pages to the system (or to the
    /// warm pool), unless a storage read still writes it: then it rests as
    /// it is. `high`: it was taken from the top ([`State::take`]).
    fn give(&mut self, page: u32, order: usize, committed: Vec<(u32, u32)>, high: bool) {
        if self.written(page, order) {
            self.resting.push((page, order, committed, high));
            add(RESTED, 1);
        } else {
            self.give_now(page, order, committed, high);
        }
    }

    /// [`State::give`] once no read writes the block.
    fn give_now(&mut self, page: u32, order: usize, committed: Vec<(u32, u32)>, high: bool) {
        let mut kept = false;
        for (at, n) in committed {
            kept |= self.decommit(at, n);
        }
        self.buddy.give(page, order);
        if kept && let Some(w) = self.warm.as_mut() {
            w.hint(page, order, high);
        }
    }

    /// The resting blocks whose reads are done go back to the free ones.
    fn settle(&mut self) {
        if self.resting.is_empty() {
            return;
        }
        for (page, order, committed, high) in std::mem::take(&mut self.resting) {
            if self.written(page, order) {
                self.resting.push((page, order, committed, high));
            } else {
                self.give_now(page, order, committed, high);
            }
        }
    }

    /// Commits `pages` pages from `page` (none of them handed out); false if
    /// the host refused (said; what this call had committed goes back). With
    /// the warm pool, the pages it holds are handed out again as they are
    /// and only the rest is committed.
    fn commit(&mut self, page: u32, pages: u32) -> bool {
        if self.warm.is_none() {
            return self.commit_cold(page, pages);
        }
        let end = page + pages;
        let mut p = page;
        while p < end {
            let warm = self.warm.as_ref().is_some_and(|w| w.is(p));
            let mut q = p + 1;
            while q < end && self.warm.as_ref().is_some_and(|w| w.is(q)) == warm {
                q += 1;
            }
            if warm {
                self.rewarm(p, q - p);
            } else if !self.commit_cold(p, q - p) {
                // What this call committed or took from the pool goes back.
                self.decommit(page, p - page);
                return false;
            }
            p = q;
        }
        true
    }

    /// Hands out again `pages` pages from `page` of the warm pool: the GPU
    /// side is told of a mapping; the system is asked nothing.
    fn rewarm(&mut self, page: u32, pages: u32) {
        let started = std::time::Instant::now();
        let (at, len) = (self.address(page), pages as usize * PAGE);
        (self.change)(Change::Rewarm, at, len);
        add(WARM_NS, started.elapsed().as_nanos() as u64);
        if let Some(w) = self.warm.as_mut() {
            w.mark(page, pages, false);
        }
        add(REWARMS, 1);
        add(REWARM_PAGES, u64::from(pages));
    }

    /// Commits `pages` pages from `page`, none of them committed; false if
    /// the host refused (said).
    fn commit_cold(&self, page: u32, pages: u32) -> bool {
        if pages == 0 {
            return true;
        }
        let started = std::time::Instant::now();
        let (at, len) = (self.address(page), pages as usize * PAGE);
        let done = (self.change)(Change::Commit, at, len);
        let ns = started.elapsed().as_nanos() as u64;
        add(SYSTEM_NS, ns);
        SYSTEM_MOST_NS.fetch_max(ns, Relaxed);
        if !done {
            tracing::error!(
                at = format_args!("{at:#x}"),
                len = format_args!("{len:#x}"),
                error = std::io::Error::last_os_error().to_string(),
                "pager (MUD_PAGER): the host refused to commit pages of the arena; the hand-out is refused"
            );
            return false;
        }
        add(COMMITS, 1);
        COMMITTED.fetch_add(len as u64, Relaxed);
        true
    }

    /// The `pages` committed pages from `page` go back to the system, or to
    /// the warm pool while it has room (true: kept). Refused (said): they
    /// stay committed and counted, and a later commit finds them so.
    fn decommit(&mut self, page: u32, pages: u32) -> bool {
        if pages == 0 {
            return false;
        }
        if self.warm.as_ref().is_some_and(|w| w.count + pages <= w.cap) {
            let started = std::time::Instant::now();
            let (at, len) = (self.address(page), pages as usize * PAGE);
            let kept = (self.change)(Change::Keep, at, len);
            add(WARM_NS, started.elapsed().as_nanos() as u64);
            if kept {
                if let Some(w) = self.warm.as_mut() {
                    w.mark(page, pages, true);
                }
                add(KEPT, 1);
                add(KEPT_PAGES, u64::from(pages));
                return true;
            }
            // Not kept: decommitted by the change (a page with no memory).
            add(KEEP_REFUSED, 1);
            add(DECOMMITS, 1);
            COMMITTED.fetch_sub(len as u64, Relaxed);
            return false;
        }
        if self.warm.is_some() {
            add(KEEP_FULL, 1);
        }
        let started = std::time::Instant::now();
        let (at, len) = (self.address(page), pages as usize * PAGE);
        let done = (self.change)(Change::Decommit, at, len);
        let ns = started.elapsed().as_nanos() as u64;
        add(SYSTEM_NS, ns);
        SYSTEM_MOST_NS.fetch_max(ns, Relaxed);
        if !done {
            tracing::error!(
                at = format_args!("{at:#x}"),
                len = format_args!("{len:#x}"),
                error = std::io::Error::last_os_error().to_string(),
                "pager (MUD_PAGER): the host refused to decommit pages of the arena; they stay committed"
            );
            return false;
        }
        add(DECOMMITS, 1);
        COMMITTED.fetch_sub(len as u64, Relaxed);
        false
    }

    /// A block of 2^`order` pages for `kind`: a GPU chunk's from the bottom
    /// of the arena, anything else's from the top. What the card reads by
    /// address (vertices, indices: the GPU chunks) then lies together, in as
    /// few of the GPU side's 4 MiB windows as it can, not spread among the mip
    /// ranges and the CPU's chunks (recording 2026-12-06 13:55: 7.5 GiB of
    /// windows left in system memory for want of card room in 3.6 min).
    /// With the warm pool, a block given back warm on the same side and of
    /// the same order is taken first.
    fn take(&mut self, order: usize, kind: Kind) -> Option<u32> {
        if let Some(page) = self.take_warm(order, kind != Kind::Gpu) {
            add(WARM_FIRST, 1);
            return Some(page);
        }
        if kind == Kind::Gpu { self.buddy.take(order) } else { self.buddy.take_high(order) }
    }

    /// A block of 2^`order` pages given back warm on this side (`high`: the
    /// top's), still free and its first page still warm: the lowest (the
    /// bottom's) or the highest (the top's).
    fn take_warm(&mut self, order: usize, high: bool) -> Option<u32> {
        let w = self.warm.as_mut()?;
        let set = w.hints[usize::from(high)].get_mut(order)?;
        loop {
            let page = if high { set.pop_last()? } else { set.pop_first()? };
            let warm = w.bits.get(page as usize / 64).is_some_and(|b| b >> (page % 64) & 1 != 0);
            if warm && self.buddy.take_at(page, order) {
                return Some(page);
            }
        }
    }

    /// The end of the highest page of the GPU chunks' blocks and small
    /// pages, in bytes from the arena's start (for the line).
    fn gpu_top(&self) -> u64 {
        let blocks = self.blocks.iter().filter(|(_, b)| b.kind == Kind::Gpu).map(|(&p, b)| p as u64 + (1u64 << b.order));
        let small = self.small.iter().filter(|(_, s)| usize::from(s.class) == Kind::Gpu.class()).map(|(&p, _)| p as u64 + 1);
        blocks.chain(small).max().unwrap_or(0) * PAGE as u64
    }

    /// A block of a map's chunk that holds `bytes`, handed out as `kind`: it
    /// counts `bytes` (a multiple of 64 KiB).
    fn block(&mut self, bytes: u64, kind: Kind) -> Option<usize> {
        let order = order_for(bytes);
        self.settle();
        let Some(page) = self.take(order, kind) else {
            add(REFUSED_ROOM, 1);
            return None;
        };
        let committed = (round64k(bytes) / PAGE as u64) as u32;
        if !self.commit(page, committed) {
            self.buddy.give(page, order);
            add(REFUSED_ROOM, 1);
            return None;
        }
        self.blocks.insert(page, Block { order: order as u8, kind, committed });
        self.counted += round64k(bytes);
        Some(self.address(page))
    }

    /// Gives back the map's block at `address` handed out as `kind` for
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
        self.give(page, b.order as usize, vec![(page, b.committed)], b.kind != Kind::Gpu);
        self.counted = self.counted.saturating_sub(round64k(bytes));
        Some(b)
    }

    fn index(&mut self, page: u32, s: Small, on: bool) {
        let run = if s.used == u16::MAX { 0 } else { longest_free(s.used).1 } as usize;
        if run == 0 {
            return;
        }
        let set = &mut self.runs[usize::from(s.class)][run];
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

    /// `n` slots (1 to 16) in a small page of `class`, from an existing page
    /// if one has them. A new page of maps (`t` given) adds 64 KiB to the
    /// title's count, unless it stands at the budget; one of mip ranges is
    /// not counted there.
    fn slots(&mut self, t: Option<&dyn Pool>, n: u32, class: usize) -> Option<usize> {
        if n <= 15 {
            let found = (n as usize..=16).filter_map(|run| self.runs[class][run].first().copied()).min();
            if let Some(page) = found {
                let mut s = self.small[&page];
                let slot = first_fit(s.used, n).expect("a page indexed by its longest free run has it");
                s.used |= (((1u32 << n) - 1) as u16) << slot;
                self.set_small(page, s);
                return Some(self.address(page) + slot as usize * SLOT);
            }
        }
        if let Some(t) = t
            && t.used() == t.budget()
        {
            add(REFUSED_BUDGET, 1);
            return None;
        }
        self.settle();
        let Some(page) = self.take(0, if class == Kind::Gpu.class() { Kind::Gpu } else { Kind::Cpu }) else {
            add(REFUSED_ROOM, 1);
            return None;
        };
        if !self.commit(page, 1) {
            self.buddy.give(page, 0);
            add(REFUSED_ROOM, 1);
            return None;
        }
        if let Some(t) = t {
            t.set_used(t.used() + PAGE as u64);
            self.counted += PAGE as u64;
        }
        self.set_small(page, Small { class: class as u8, used: ((1u32 << n) - 1) as u16 });
        add(SMALL_PAGES, 1);
        Some(self.address(page))
    }

    /// Gives back `n` slots from `address` (the title's
    /// `xmem_pager_free_small`): a map's page handed out as a one-page block
    /// becomes a small page first, all of its slots handed out; a small page
    /// emptied goes back, and a map's takes 64 KiB from the title's count.
    fn unslot(&mut self, t: Option<&dyn Pool>, address: usize, n: u32, what: &str) {
        let Some(page) = self.page_of(address) else {
            breach(format_args!("{what}: {address:#x} is outside the arena; nothing is given back"));
            return;
        };
        let slot = ((address - self.address(page)) / SLOT) as u32;
        // (`is_multiple_of`, as CI's clippy asks, 2026-12-06.)
        if n == 0 || slot + n > 16 || !address.is_multiple_of(SLOT) {
            breach(format_args!("{what}: {n} slots from {address:#x} do not lie in one small page; nothing is given back"));
            return;
        }
        if !self.small.contains_key(&page) {
            match self.blocks.get(&page) {
                Some(b) if b.order == 0 && b.kind != Kind::Mip => {
                    let class = b.kind.class() as u8;
                    self.blocks.remove(&page);
                    // Its 64 KiB stay counted, as the small page's.
                    self.set_small(page, Small { class, used: u16::MAX });
                    add(MADE_SMALL, 1);
                }
                _ => {
                    breach(format_args!("{what}: {n} slots from {address:#x}, a page that is no small page; nothing is given back"));
                    return;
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
            return;
        }
        s.used &= !mask;
        if s.used != 0 {
            self.set_small(page, s);
            return;
        }
        self.index(page, self.small[&page], false);
        self.small.remove(&page);
        self.give(page, 0, vec![(page, 1)], usize::from(s.class) != Kind::Gpu.class());
        if usize::from(s.class) != Kind::Mip.class() {
            if let Some(t) = t {
                t.set_used(t.used().wrapping_sub(PAGE as u64));
            }
            self.counted = self.counted.saturating_sub(PAGE as u64);
        }
        add(SMALL_EMPTIED, 1);
    }

    /// The live mip range that holds `address`: its start.
    fn mip_at(&self, address: usize) -> Option<usize> {
        let (&start, mip) = self.mips.range(..=address).next_back()?;
        (address < start + (mip.size as usize).max(1)).then_some(start)
    }

    /// A mip range of `size` bytes; `whole`: all of its pages committed now
    /// (a whole set, read at once), else as its reads come ([`mip_commit`]).
    fn mip(&mut self, size: u64, whole: bool) -> Option<usize> {
        let size = size.max(1);
        let (start, place) = if size < BIG {
            let n = slots_for(size);
            (self.slots(None, n, Kind::Mip.class())?, Place::Slots { n })
        } else {
            let order = order_for(size);
            self.settle();
            let Some(page) = self.take(order, Kind::Mip) else {
                add(REFUSED_ROOM, 1);
                return None;
            };
            let mut committed = vec![0u64; (1usize << order).div_ceil(64)];
            if whole {
                let pages = (round64k(size) / PAGE as u64) as u32;
                if !self.commit(page, pages) {
                    self.buddy.give(page, order);
                    add(REFUSED_ROOM, 1);
                    return None;
                }
                for p in 0..pages as usize {
                    committed[p / 64] |= 1 << (p % 64);
                }
            }
            (self.address(page), Place::Block { page, order: order as u8, committed })
        };
        self.mips.insert(start, Mip { size, place });
        self.mip_bytes += size;
        add(MIPS_OUT, 1);
        Some(start)
    }

    /// The pages of `[at + offset, + len)` of the mip range holding `at`
    /// committed, those not committed yet in runs.
    fn mip_commit(&mut self, at: usize, offset: u64, len: u64) -> bool {
        let Some(start) = self.mip_at(at) else {
            breach(format_args!("a read into {at:#x}+{offset:#x}, which is no mip range; nothing is committed"));
            return false;
        };
        let mip = self.mips.get_mut(&start).expect("found above");
        let size = mip.size;
        let Place::Block { page, order, committed } = &mut mip.place else {
            return true;
        };
        let (page, order) = (*page, *order);
        let from = (at - start) as u64 + offset;
        let to = from.saturating_add(len.max(1));
        if to > PAGE as u64 * (1u64 << order) {
            breach(format_args!(
                "a read of {at:#x}+{offset:#x}+{len:#x} past its mip range of {size:#x} bytes; only what lies in it is committed"
            ));
        }
        let last = (to.div_ceil(PAGE as u64) as usize).min(1 << order);
        let first = (from / PAGE as u64) as usize;
        let mut wanted = Vec::new();
        let mut p = first;
        while p < last {
            if committed[p / 64] >> (p % 64) & 1 != 0 {
                p += 1;
                continue;
            }
            let run = p;
            while p < last && committed[p / 64] >> (p % 64) & 1 == 0 {
                p += 1;
            }
            wanted.push((run, p - run));
        }
        let mut ok = true;
        for (run, n) in wanted {
            if self.commit(page + run as u32, n as u32) {
                if let Some(Mip { place: Place::Block { committed, .. }, .. }) = self.mips.get_mut(&start) {
                    for q in run..run + n {
                        committed[q / 64] |= 1 << (q % 64);
                    }
                }
            } else {
                ok = false;
            }
        }
        ok
    }

    /// Gives back the mip range holding `at`; false (said) if none does.
    fn mip_release(&mut self, at: usize) -> bool {
        let Some(start) = self.mip_at(at) else {
            breach(format_args!("a mip range given back at {at:#x}, where none is; nothing is given back"));
            return false;
        };
        let mip = self.mips.remove(&start).expect("found above");
        self.mip_bytes = self.mip_bytes.saturating_sub(mip.size);
        add(MIPS_BACK, 1);
        match mip.place {
            Place::Slots { n } => self.unslot(None, start, n, "a mip range"),
            Place::Block { page, order, committed } => {
                let mut runs = Vec::new();
                let mut p = 0usize;
                while p < 1 << order {
                    if committed[p / 64] >> (p % 64) & 1 == 0 {
                        p += 1;
                        continue;
                    }
                    let run = p;
                    while p < 1 << order && committed[p / 64] >> (p % 64) & 1 != 0 {
                        p += 1;
                    }
                    runs.push((page + run as u32, (p - run) as u32));
                }
                self.give(page, order as usize, runs, true);
            }
        }
        true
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

/// In place of `xmem_pager_alloc_resource_map(cmds, map)`: every chunk of
/// the map gets its memory (the destination of each written in the map, the
/// map's base the first chunk's), or none does. True if they did.
///
/// # Safety
/// `map` is the title's resource map (`virtual_count` at +0,
/// `physical_count` at +1, the base at +8, the chunks from +16), alive and
/// the caller's for the call.
pub unsafe fn alloc_map(map: *mut u8) -> bool {
    let done = {
        let t = Locked::take();
        let mut g = state();
        match g.as_mut() {
            // SAFETY: by the contract.
            Some(st) => unsafe { alloc_map_in(st, &t, map) },
            None => {
                breach(format_args!("a resource map's hand-out before the arena was opened; it is refused"));
                false
            }
        }
    };
    line();
    done
}

/// [`alloc_map`] with the state and the title's counters at hand.
///
/// # Safety
/// As [`alloc_map`].
unsafe fn alloc_map_in(st: &mut State, t: &dyn Pool, map: *mut u8) -> bool {
    // SAFETY: the map's header and chunks, by the contract.
    let (virtuals, physicals) = unsafe { (usize::from(map.read()), usize::from(map.add(1).read())) };
    let count = virtuals + physicals;
    // SAFETY: as above.
    let size = |i: usize| unsafe { chunk(map, i).add(2).read_unaligned() };
    // The title's estimate before any hand-out: blocks by their 64 KiB, the
    // slots of the small chunks (4 KiB each, summed in 32 bits) by the 64 KiB
    // pages they would fill together.
    let (mut slots, mut blocks) = (0u32, 0u64);
    for i in 0..count {
        let s = size(i);
        if s.wrapping_add(4095) < 0x10000 {
            slots = slots.wrapping_add((s.wrapping_add(4095) & 0xF000) as u32);
        } else {
            blocks = blocks.wrapping_add(round64k(s));
        }
    }
    let total = blocks.wrapping_add(u64::from(slots.wrapping_add(0xFFFF) & 0xFFFF_0000));
    if t.used().wrapping_add(total) > t.budget() {
        t.starve();
        add(REFUSED_BUDGET, 1);
        return false;
    }
    let mut done = 0;
    for i in 0..count {
        let s = size(i);
        let gpu = i >= virtuals;
        let kind = if gpu { Kind::Gpu } else { Kind::Cpu };
        let at = if s < BIG { st.slots(Some(t), slots_for(s), kind.class()) } else { st.block(round64k(s), kind) };
        let Some(at) = at else { break };
        // SAFETY: as above.
        unsafe { chunk(map, i).add(1).write_unaligned(at as u64) };
        done += 1;
    }
    if done < count {
        // What was handed out goes back, the last first; the title's count
        // keeps only what its small pages did.
        for i in (0..done).rev() {
            let s = size(i);
            // SAFETY: as above.
            let at = unsafe { chunk(map, i).add(1).read_unaligned() } as usize;
            if s < BIG {
                st.unslot(Some(t), at, slots_for(s), "a refused map's hand-out back");
            } else {
                let kind = if i >= virtuals { Kind::Gpu } else { Kind::Cpu };
                let _ = st.unblock(at, round64k(s), kind, "a refused map's hand-out back");
            }
        }
        add(REFUSED_MAPS, 1);
        return false;
    }
    for i in 0..count {
        let s = size(i);
        let gpu = i >= virtuals;
        // (2026-12-13: the memory handed out to a new map, for the late finds
        // of textures picked by index: what lies there is the last owner's
        // until it is written. Atomics alone.)
        #[cfg(windows)]
        {
            // SAFETY: as above.
            let at = unsafe { chunk(map, i).add(1).read_unaligned() } as usize;
            mudskipper_gpu::texclean::note(mudskipper_gpu::texclean::Writer::Pager, at, s.max(1) as usize);
        }
        if s >= BIG {
            t.set_used(t.used().wrapping_add(round64k(s)));
            add(if gpu { BLOCKS_GPU } else { BLOCKS_CPU }, 1);
        } else {
            add(if gpu { SLOTS_GPU } else { SLOTS_CPU }, 1);
        }
    }
    t.peak();
    // SAFETY: as above; the title's map takes its first chunk's address as
    // its base (whatever +24 holds when the map is empty).
    unsafe { map.add(8).cast::<u64>().write_unaligned(map.add(24).cast::<u64>().read_unaligned()) };
    true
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
    {
        let t = Locked::take();
        let mut g = state();
        match g.as_mut() {
            // SAFETY: by the contract.
            Some(st) => unsafe { free_map_in(st, &t, map) },
            None => breach(format_args!("a resource map's release before the arena was opened; nothing is given back")),
        }
    }
    line();
}

/// [`free_map`] with the state and the title's counters at hand.
///
/// # Safety
/// As [`alloc_map`].
unsafe fn free_map_in(st: &mut State, t: &dyn Pool, map: *mut u8) {
    // SAFETY: the map's header, by the contract.
    let (mut virtuals, physicals, kept) =
        unsafe { (usize::from(map.read()), usize::from(map.add(1).read()), map.add(2).cast::<u16>().read_unaligned()) };
    // SAFETY: the map's chunks.
    let field = |i: usize, f: usize| unsafe { chunk(map, i).add(f).read_unaligned() };
    let first_physical = virtuals;
    if kept != 0 && virtuals != 0 {
        let i = virtuals - 1;
        let (at, size) = (field(i, 1) as usize, field(i, 2));
        trim(st, t, at, size, kept);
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
            st.unslot(Some(t), at, slots_for(size), "a map's small chunk");
            add(if gpu { FREED_SLOTS_GPU } else { FREED_SLOTS_CPU }, 1);
            continue;
        }
        let bytes = round64k(size);
        if st.unblock(at, bytes, if gpu { Kind::Gpu } else { Kind::Cpu }, "a map's chunk").is_none() {
            continue;
        }
        t.set_used(t.used().wrapping_sub(bytes));
        add(if gpu { FREED_GPU } else { FREED_CPU }, 1);
    }
}

/// The trim of the chunk at `at`, `size` bytes, to its first `kept` slots
/// (the title's release of a map with a page count): the 64 KiB pages past
/// the kept slots' go back (and leave the title's count), and the kept
/// slots' last page becomes a small page whose slots past them go back.
fn trim(st: &mut State, t: &dyn Pool, at: usize, size: u64, kept: u16) {
    add(TRIMS, 1);
    let keep = (u64::from(kept) << 12).wrapping_add(0xFFFF) & 0x1FFF_0000;
    let gone = (size.wrapping_add(4095) & !0xFFFF).wrapping_sub(keep);
    if size >= BIG {
        let Some(page) = st.page_of(at).filter(|&p| st.address(p) == at) else {
            breach(format_args!("a trim of {at:#x}+{size:#x}, which is no block; nothing is given back"));
            return;
        };
        let Some(b) = st.blocks.get(&page).copied() else {
            breach(format_args!("a trim of {at:#x}+{size:#x}, which is no block; nothing is given back"));
            return;
        };
        if b.order != 0 || gone != 0 {
            // The title's trim writer trims chunks of at most 64 KiB, which
            // are one page.
            breach(format_args!(
                "a trim of {at:#x}+{size:#x} to {kept} slots, a block of {} pages: not a shape the title makes; the \
                 chunk is kept whole",
                1u32 << b.order
            ));
            return;
        }
        if kept & 0xF != 0 {
            st.unslot(Some(t), at + (usize::from(kept) << 12), 16 - u32::from(kept & 0xF), "a trim");
        }
        return;
    }
    // A chunk of slots: the slots past the kept ones go back. Under 61441
    // bytes the title's own arithmetic would also give back a range of pages
    // that is not there (its 64 KiB rounding of the size is 0 and of the
    // kept slots is not).
    if gone != 0 {
        breach(format_args!(
            "a trim of the small chunk {at:#x}+{size:#x} to {kept} slots, which the title's release would mishandle; \
             its slots past those go back"
        ));
    }
    let n = slots_for(size);
    if u32::from(kept) < n {
        st.unslot(Some(t), at + (usize::from(kept) << 12), n - u32::from(kept), "a trim of a small chunk");
    }
}

/// A mip range of `size` bytes from the arena (in place of the title's
/// ranges of its window and the pages it mapped there): its address, or
/// None if the arena has no room (said, counted). `whole`: committed now,
/// else page by page as its reads come ([`mip_commit`]).
pub fn mip_hand_out(size: u64, whole: bool) -> Option<u64> {
    let at = state().as_mut().and_then(|st| st.mip(size, whole));
    if at.is_none() {
        breach(format_args!("a mip range of {size:#x} bytes refused: no room in the arena"));
    }
    line();
    at.map(|a| a as u64)
}

/// A read of `len` bytes at `offset` from `at` (an address in a mip range)
/// is to come: the pages it writes are committed (where the title mapped
/// them before its read).
pub fn mip_commit(at: u64, offset: u64, len: u64) -> bool {
    state().as_mut().is_some_and(|st| st.mip_commit(at as usize, offset, len))
}

/// Gives back the mip range holding `at` (any address in it).
pub fn mip_release(at: u64) -> bool {
    let done = state().as_mut().is_some_and(|st| st.mip_release(at as usize));
    line();
    done
}

/// The mip range holding `at`: (start, size).
pub fn mip_range(at: u64) -> Option<(u64, u64)> {
    let g = state();
    let st = g.as_ref()?;
    let start = st.mip_at(at as usize)?;
    Some((start as u64, st.mips[&start].size))
}

/// Whether a storage read not finished still writes the mip range holding
/// `at` (the title asked whether its pages were I/O-pinned).
pub fn mip_reads_pending(at: u64) -> bool {
    let Some((start, size)) = mip_range(at) else { return false };
    IN_FLIGHT.get().is_some_and(|f| f(start as usize, size as usize))
}

/// Something the allocator was asked that does not match what it holds:
/// said loudly (the first [`SAID`] of them), counted for the line.
fn breach(what: std::fmt::Arguments) {
    const SAID: u64 = 64;
    let n = BREACHES.fetch_add(1, Relaxed);
    if n < SAID {
        tracing::error!("pager (MUD_PAGER): {what} (an invariant of the allocator broken; {} so far)", n + 1);
    } else if n == SAID {
        tracing::error!("pager (MUD_PAGER): further broken invariants are counted in its line only");
    }
}

// Counts since the last line.
const BLOCKS_CPU: usize = 0;
const BLOCKS_GPU: usize = 1;
const SLOTS_CPU: usize = 2;
const SLOTS_GPU: usize = 3;
const FREED_CPU: usize = 4;
const FREED_GPU: usize = 5;
const FREED_SLOTS_CPU: usize = 6;
const FREED_SLOTS_GPU: usize = 7;
const SMALL_PAGES: usize = 8;
const SMALL_EMPTIED: usize = 9;
const MADE_SMALL: usize = 10;
const TRIMS: usize = 11;
const REFUSED_BUDGET: usize = 12;
const REFUSED_MAPS: usize = 13;
const REFUSED_ROOM: usize = 14;
const RESTED: usize = 15;
const COMMITS: usize = 16;
const DECOMMITS: usize = 17;
/// Nanoseconds in the system's commits and decommits.
const SYSTEM_NS: usize = 18;
/// Asks whether a storage read writes a block, and the nanoseconds in them.
const IN_FLIGHT_ASKS: usize = 19;
const IN_FLIGHT_NS: usize = 20;
const MIPS_OUT: usize = 21;
const MIPS_BACK: usize = 22;
/// The warm pool (`MUD_PAGER_KEEP_MB`): runs of pages kept and their pages,
/// runs that could not be kept (decommitted), runs decommitted for want of
/// room in it, runs handed out again and their pages, blocks taken first as
/// given back warm, and the nanoseconds in its changes.
const KEPT: usize = 23;
const KEPT_PAGES: usize = 24;
const KEEP_REFUSED: usize = 25;
const KEEP_FULL: usize = 26;
const REWARMS: usize = 27;
const REWARM_PAGES: usize = 28;
const WARM_FIRST: usize = 29;
const WARM_NS: usize = 30;
const COUNTS: usize = 31;

static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
static BREACHES: AtomicU64 = AtomicU64::new(0);
/// Bytes of the arena committed now.
static COMMITTED: AtomicU64 = AtomicU64::new(0);
/// Since the last line: the longest single commit or decommit, and the
/// longest wait for the lock over title memory's mapping within one
/// (nanoseconds; 2026-12-12, the HLE sweep's F1: the pager's changes take
/// that lock under the title's own pager lock, and the whole of it unless
/// `MUD_REMAP_RANGE_LOCK`).
static SYSTEM_MOST_NS: AtomicU64 = AtomicU64::new(0);
static LOCK_WAIT_MOST_NS: AtomicU64 = AtomicU64::new(0);

fn add(i: usize, n: u64) {
    COUNT[i].fetch_add(n, Relaxed);
    // (The F2 recording's frame lines take the commits, decommits and the
    // time in them frame by frame: `mudskipper_gpu::threadcpu`, 2026-12-13.)
    match i {
        COMMITS => mudskipper_gpu::threadcpu::pager_changed(0, n),
        DECOMMITS => mudskipper_gpu::threadcpu::pager_changed(1, n),
        SYSTEM_NS => mudskipper_gpu::threadcpu::pager_changed(2, n),
        _ => {}
    }
}

/// The process's open handles now (2026-12-12, the HLE sweep's F6: no line
/// told whether a long session leaks them); 0 where unknown.
fn handles() -> u32 {
    #[cfg(windows)]
    {
        let mut n = 0u32;
        // SAFETY: the process's own pseudo handle and a count to fill.
        let ok = unsafe {
            windows_sys::Win32::System::Threading::GetProcessHandleCount(
                windows_sys::Win32::System::Threading::GetCurrentProcess(),
                &mut n,
            )
        };
        if ok != 0 { n } else { 0 }
    }
    #[cfg(not(windows))]
    0
}

/// The allocator's line, every ten seconds while it works: in the log and
/// in the recording (F2). It takes the allocator's lock once for it, with no
/// walk of anything; the per-second figures are since the line before.
fn line() {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    static LAST: AtomicU64 = AtomicU64::new(0);
    let started = START.get_or_init(std::time::Instant::now);
    let ms = started.elapsed().as_millis() as u64;
    let last = LAST.load(Relaxed);
    if ms < last + 10_000 || LAST.compare_exchange(last, ms, Relaxed, Relaxed).is_err() {
        return;
    }
    let secs = ((ms - last) as f64 / 1000.0).max(0.001);
    let c: [f64; COUNTS] = std::array::from_fn(|i| COUNT[i].swap(0, Relaxed) as f64 / secs);
    let (counted, mip_bytes, resting, gpu_top, warm) = state().as_ref().map_or((0, 0, 0, 0, None), |s| {
        (s.counted, s.mip_bytes, s.resting.len(), s.gpu_top(), s.warm.as_ref().map(|w| (w.count, w.cap)))
    });
    let (used, budget) = TITLE.get().map_or((0, 0), |t| {
        // SAFETY: the title's counters, eight bytes each in its image; read
        // without its lock, for the line.
        unsafe { ((t.used as *const u64).read_volatile(), (t.budget as *const u64).read_volatile()) }
    });
    let [watch_asks, watch_ns, watch_pages] = mudskipper_gpu::arena::watch_taken();
    let [guarded, faulted] = mudskipper_gpu::arena::guards_taken();
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let text = format!(
        "PAGER (MUD_PAGER) a second: handed out {:.1} CPU blocks, {:.1} GPU blocks, {:.1} CPU slot runs, {:.1} GPU slot \
         runs, {:.1} mip ranges ({:.1} new small pages); given back {:.1} CPU blocks, {:.1} GPU blocks, {:.1} CPU slot \
         runs, {:.1} GPU slot runs, {:.1} mip ranges ({:.1} small pages emptied, {:.2} trims, {:.2} blocks made small \
         pages); refused {:.2} for the budget, {:.2} maps undone, {:.2} for room in the arena; given back under a read \
         {:.2} (resting now {resting}); in use {:.1} MB of maps by its count, {:.1} MB by the title's (budget {:.1} \
         MB), {:.1} MB of mip ranges; arena committed {:.1} MB ({:.1} commits, {:.1} decommits, {:.3} ms in them, the longest one {:.3} ms, the          longest wait for the mapping's lock in one {:.3} ms); \
         {:.1} asks of DirectStorage's destinations ({:.3} ms); write watch over the arena {:.1} askings, {:.3} ms, \
         {:.0} pages named (0 expected: the arena is guarded); guards over the arena {:.0} blocks made read-only, \
         {:.1} opened by a write of the title's; GPU chunks' blocks below {:.1} MB of the arena; broken invariants \
         since the start {}; the process's handles {} (a count that only grows over a long session is a leak)",
        c[BLOCKS_CPU],
        c[BLOCKS_GPU],
        c[SLOTS_CPU],
        c[SLOTS_GPU],
        c[MIPS_OUT],
        c[SMALL_PAGES],
        c[FREED_CPU],
        c[FREED_GPU],
        c[FREED_SLOTS_CPU],
        c[FREED_SLOTS_GPU],
        c[MIPS_BACK],
        c[SMALL_EMPTIED],
        c[TRIMS],
        c[MADE_SMALL],
        c[REFUSED_BUDGET],
        c[REFUSED_MAPS],
        c[REFUSED_ROOM],
        c[RESTED],
        mb(counted),
        mb(used),
        mb(budget),
        mb(mip_bytes),
        mb(COMMITTED.load(Relaxed)),
        c[COMMITS],
        c[DECOMMITS],
        c[SYSTEM_NS] / 1e6,
        SYSTEM_MOST_NS.swap(0, Relaxed) as f64 / 1e6,
        LOCK_WAIT_MOST_NS.swap(0, Relaxed) as f64 / 1e6,
        c[IN_FLIGHT_ASKS],
        c[IN_FLIGHT_NS] / 1e6,
        watch_asks as f64 / secs,
        watch_ns as f64 / secs / 1e6,
        watch_pages as f64 / secs,
        guarded as f64 / secs,
        faulted as f64 / secs,
        mb(gpu_top),
        BREACHES.load(Relaxed),
        handles(),
    );
    // The warm pool's part (`MUD_PAGER_KEEP_MB`), when it is on.
    let text = match warm {
        Some((count, cap)) => format!(
            "{text}; warm pool (MUD_PAGER_KEEP_MB) a second: {:.1} runs kept ({:.1} MB), {:.1} handed out again ({:.1}              MB, no commit), {:.1} blocks taken first as given back warm, {:.2} not kept for want of memory behind a              page, {:.1} decommitted for want of room in it, {:.3} ms in its changes; warm now {:.1} of {:.1} MB",
            c[KEPT],
            c[KEPT_PAGES] * PAGE as f64 / (1 << 20) as f64,
            c[REWARMS],
            c[REWARM_PAGES] * PAGE as f64 / (1 << 20) as f64,
            c[WARM_FIRST],
            c[KEEP_REFUSED],
            c[KEEP_FULL],
            c[WARM_NS] / 1e6,
            mb(u64::from(count) * PAGE as u64),
            mb(u64::from(cap) * PAGE as u64),
        ),
        None => text,
    };
    tracing::info!("{text}");
    mudskipper_gpu::overlay::recording_line(&text);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// The title's counters, as a test holds them.
    struct Counters {
        used: Cell<u64>,
        budget: Cell<u64>,
        starved: Cell<bool>,
        peak: Cell<u64>,
    }

    impl Counters {
        fn new(budget: u64) -> Counters {
            Counters { used: Cell::new(0), budget: Cell::new(budget), starved: Cell::new(false), peak: Cell::new(0) }
        }
    }

    impl Pool for Counters {
        fn used(&self) -> u64 {
            self.used.get()
        }
        fn set_used(&self, v: u64) {
            self.used.set(v)
        }
        fn budget(&self) -> u64 {
            self.budget.get()
        }
        fn starve(&self) {
            self.starved.set(true)
        }
        fn peak(&self) {
            self.peak.set(self.peak.get().max(self.used.get()))
        }
    }

    /// A reservation of `pages` pages for the arena, never committed whole.
    fn reserve(pages: u32) -> usize {
        use windows_sys::Win32::System::Memory::{MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        // SAFETY: a new reservation of ours.
        let at = unsafe { VirtualAlloc(std::ptr::null(), pages as usize * PAGE, MEM_RESERVE, PAGE_READWRITE) };
        assert!(!at.is_null());
        at as usize
    }

    thread_local! {
        static CHANGES: std::cell::RefCell<Vec<(Change, usize, usize)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// The system's change alone, noted for the test.
    fn plain_change(change: Change, at: usize, len: usize) -> bool {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_DECOMMIT, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        CHANGES.with(|c| c.borrow_mut().push((change, at, len)));
        // SAFETY: pages of the test's reservation.
        unsafe {
            match change {
                Change::Commit => !VirtualAlloc(at as *const _, len, MEM_COMMIT, PAGE_READWRITE).is_null(),
                Change::Decommit => VirtualFree(at as *mut _, len, MEM_DECOMMIT) != 0,
                // Kept: the pages stay committed; handed out again: nothing.
                Change::Keep | Change::Rewarm => true,
            }
        }
    }

    /// As [`plain_change`], but no page can be kept: decommitted instead.
    fn keepless_change(change: Change, at: usize, len: usize) -> bool {
        use windows_sys::Win32::System::Memory::{MEM_DECOMMIT, VirtualFree};
        if change != Change::Keep {
            return plain_change(change, at, len);
        }
        CHANGES.with(|c| c.borrow_mut().push((change, at, len)));
        // SAFETY: pages of the test's reservation.
        unsafe { VirtualFree(at as *mut _, len, MEM_DECOMMIT) };
        false
    }

    fn changes() -> Vec<(Change, usize, usize)> {
        CHANGES.with(|c| std::mem::take(&mut *c.borrow_mut()))
    }

    fn arena(pages: u32, in_flight: Option<fn(usize, usize) -> bool>) -> State {
        let _ = changes();
        State::new(reserve(pages), pages, in_flight, plain_change)
    }

    /// A map of `virtuals` and then physical chunks of these sizes.
    fn map(virtuals: u8, sizes: &[u64]) -> Vec<u64> {
        let mut m = vec![0u64; 2 + 3 * sizes.len()];
        let bytes = virtuals as u64 | (sizes.len() as u64 - virtuals as u64) << 8;
        m[0] = bytes;
        for (i, &s) in sizes.iter().enumerate() {
            m[2 + 3 * i + 2] = s;
        }
        m
    }

    fn dest(m: &[u64], i: usize) -> usize {
        m[2 + 3 * i + 1] as usize
    }

    #[test]
    fn the_buddy_takes_the_lowest_and_joins_what_comes_back() {
        let mut b = Buddy::new(12);
        assert_eq!(b.take(0), Some(0));
        assert_eq!(b.take(2), Some(4));
        assert_eq!(b.take(1), Some(2));
        assert_eq!(b.take(2), Some(8));
        assert_eq!(b.take(0), Some(1));
        assert_eq!(b.take(0), None);
        for (at, order) in [(0, 0), (1, 0), (2, 1), (4, 2), (8, 2)] {
            b.give(at, order);
        }
        assert_eq!(b.free[3].iter().copied().collect::<Vec<_>>(), [0]);
        assert_eq!(b.free[2].iter().copied().collect::<Vec<_>>(), [8]);
        assert_eq!((order_for(1), order_for(PAGE as u64), order_for(PAGE as u64 + 1), order_for(5 * PAGE as u64)), (0, 0, 1, 3));
        assert_eq!(b.take(MAX_ORDER + 1), None);
    }

    #[test]
    fn the_buddy_takes_from_the_top_for_the_high_side() {
        let mut b = Buddy::new(16);
        assert_eq!(b.take_high(0), Some(15));
        assert_eq!(b.take_high(1), Some(12));
        assert_eq!(b.take_high(2), Some(8));
        b.give(15, 0);
        b.give(12, 1);
        b.give(8, 2);
        assert_eq!(b.free[4].iter().copied().collect::<Vec<_>>(), [0]);
        assert_eq!(b.take_high(MAX_ORDER + 1), None);
    }

    #[test]
    fn gpu_chunks_pack_low_and_the_rest_packs_high() {
        let mut st = arena(64, None);
        let g = st.block(4 * PAGE as u64, Kind::Gpu).unwrap();
        let c = st.block(4 * PAGE as u64, Kind::Cpu).unwrap();
        let m = st.block(4 * PAGE as u64, Kind::Mip).unwrap();
        let g2 = st.block(PAGE as u64, Kind::Gpu).unwrap();
        assert_eq!((g - st.base, g2 - st.base), (0, 4 * PAGE));
        assert_eq!((c - st.base, m - st.base), (60 * PAGE, 56 * PAGE));
        assert_eq!(st.gpu_top(), 5 * PAGE as u64);
    }

    /// `MUD_TEX_RAM_RELEASE` lets go of the GPU's memory alone: GPU blocks,
    /// mip ranges (blocks and slots), small pages of the GPU's; never a map's
    /// CPU block or CPU slots, nor memory nobody was handed.
    #[test]
    fn gpu_memory_is_the_gpus_blocks_mips_and_small_pages() {
        let mut st = arena(64, None);
        let gpu = st.block(3 * PAGE as u64, Kind::Gpu).unwrap();
        let cpu = st.block(2 * PAGE as u64, Kind::Cpu).unwrap();
        let mip = st.mip(5 * PAGE as u64, true).unwrap();
        let small_mip = st.mip(3000, false).unwrap();
        let cpu_slots = st.slots(None, 2, Kind::Cpu.class()).unwrap();
        let gpu_slots = st.slots(None, 1, Kind::Gpu.class()).unwrap();
        // A block of 3 pages takes 4 (its order): all of them the GPU's.
        for at in [gpu, gpu + PAGE + 7, gpu + 3 * PAGE + PAGE - 1] {
            assert!(st.gpu_memory(at), "{:#x}", at - st.base);
        }
        assert!(!st.gpu_memory(cpu) && !st.gpu_memory(cpu + PAGE + 1), "a map's CPU block");
        assert!(st.gpu_memory(mip) && st.gpu_memory(mip + 4 * PAGE + 9), "a mip range");
        assert!(st.gpu_memory(small_mip), "a mip range in slots");
        assert!(!st.gpu_memory(cpu_slots) && !st.gpu_memory(cpu_slots + SLOT), "CPU slots");
        assert!(st.gpu_memory(gpu_slots), "GPU slots");
        // Free memory and memory past the arena.
        let free = (0..64u32).map(|p| (p, st.base + p as usize * PAGE)).find(|&(page, at)| {
            st.blocks.range(..=page).next_back().is_none_or(|(&f, b)| page - f >= 1 << b.order)
                && !st.small.contains_key(&page)
                && st.mip_at(at).is_none()
        });
        assert!(free.is_some_and(|(_, at)| !st.gpu_memory(at)), "nobody's");
        assert!(!st.gpu_memory(st.base + 64 * PAGE) && !st.gpu_memory(st.base - 1));
    }

    #[test]
    fn small_page_runs() {
        assert_eq!(longest_free(0), (0, 16));
        assert_eq!(longest_free(0b0000_0000_0001_0001), (5, 11));
        assert_eq!(first_fit(0b0111, 2), Some(3));
        assert_eq!(first_fit(0xFFFE, 1), Some(0));
        assert_eq!(first_fit(0xFFFF, 1), None);
        assert_eq!((slots_for(0), slots_for(1), slots_for(4096), slots_for(4097), slots_for(70000)), (1, 1, 1, 2, 16));
    }

    #[test]
    fn a_map_gets_all_its_chunks_counted_and_gives_them_back() {
        let mut st = arena(64, None);
        let t = Counters::new(64 * PAGE as u64);
        let mut m = map(1, &[5000, 200_000, 100]);
        // SAFETY: a map of the layout, alive for the call.
        assert!(unsafe { alloc_map_in(&mut st, &t, m.as_mut_ptr().cast()) });
        let (a, b, c) = (dest(&m, 0), dest(&m, 1), dest(&m, 2));
        // The CPU slots and the GPU slots are in pages of their own; the block
        // is 4 pages for 200,000 bytes, of which 4 committed (round 64 KiB).
        assert_eq!(m[1] as usize, a);
        assert_ne!(a / PAGE, c / PAGE);
        assert_eq!((b - st.base) % (4 * PAGE), 0);
        assert_eq!(t.used.get(), 2 * PAGE as u64 + round64k(200_000));
        assert_eq!(t.peak.get(), t.used.get());
        assert_eq!(st.counted, t.used.get());
        // The pages are there to be written.
        // SAFETY: committed by the hand-outs.
        unsafe {
            (a as *mut u8).write(1);
            ((b + 200_000 - 1) as *mut u8).write(1);
            (c as *mut u8).write(1);
        }
        // SAFETY: as above.
        unsafe { free_map_in(&mut st, &t, m.as_mut_ptr().cast()) };
        assert_eq!(t.used.get(), 0);
        assert_eq!(st.counted, 0);
        assert!(st.blocks.is_empty() && st.small.is_empty());
        let decommitted: usize = changes().iter().filter(|c| c.0 == Change::Decommit).map(|c| c.2).sum();
        assert_eq!(decommitted, 2 * PAGE + round64k(200_000) as usize);
        assert_eq!(st.buddy.free[6].len(), 1);
    }

    #[test]
    fn a_map_past_the_budget_is_refused_and_starves() {
        let mut st = arena(16, None);
        let t = Counters::new(2 * PAGE as u64);
        let mut m = map(0, &[3 * PAGE as u64]);
        // SAFETY: a map of the layout.
        assert!(!unsafe { alloc_map_in(&mut st, &t, m.as_mut_ptr().cast()) });
        assert!(t.starved.get());
        assert_eq!(t.used.get(), 0);
        assert!(changes().is_empty());
    }

    #[test]
    fn a_map_without_room_gives_back_what_it_had() {
        let mut st = arena(4, None);
        let t = Counters::new(1 << 40);
        let mut m = map(0, &[100, 2 * PAGE as u64, 4 * PAGE as u64]);
        // SAFETY: a map of the layout.
        assert!(!unsafe { alloc_map_in(&mut st, &t, m.as_mut_ptr().cast()) });
        assert_eq!(t.used.get(), 0);
        assert_eq!(st.counted, 0);
        assert!(st.blocks.is_empty() && st.small.is_empty());
        assert_eq!(st.buddy.free[2].len(), 1);
        let c = changes();
        let commits: usize = c.iter().filter(|c| c.0 == Change::Commit).map(|c| c.2).sum();
        let decommits: usize = c.iter().filter(|c| c.0 == Change::Decommit).map(|c| c.2).sum();
        assert_eq!(commits, decommits);
    }

    #[test]
    fn a_wrong_release_is_refused_and_changes_nothing() {
        let mut st = arena(16, None);
        let t = Counters::new(1 << 40);
        let mut m = map(0, &[2 * PAGE as u64]);
        // SAFETY: a map of the layout.
        assert!(unsafe { alloc_map_in(&mut st, &t, m.as_mut_ptr().cast()) });
        let before = BREACHES.load(Relaxed);
        assert!(st.unblock(dest(&m, 0), 2 * PAGE as u64, Kind::Cpu, "test").is_none());
        assert!(st.unblock(dest(&m, 0) + PAGE, PAGE as u64, Kind::Gpu, "test").is_none());
        st.unslot(Some(&t), dest(&m, 0) + 4 * PAGE, 1, "test");
        assert!(BREACHES.load(Relaxed) >= before + 3);
        assert_eq!(st.blocks.len(), 1);
    }

    #[test]
    fn a_trim_keeps_the_first_slots_as_a_small_page() {
        let mut st = arena(16, None);
        let t = Counters::new(1 << 40);
        let mut m = map(1, &[PAGE as u64]);
        // SAFETY: a map of the layout.
        assert!(unsafe { alloc_map_in(&mut st, &t, m.as_mut_ptr().cast()) });
        let at = dest(&m, 0);
        assert_eq!(t.used.get(), PAGE as u64);
        // The page count at +2: three slots kept.
        m[0] |= 3 << 16;
        // SAFETY: as above.
        unsafe { free_map_in(&mut st, &t, m.as_mut_ptr().cast()) };
        let page = st.page_of(at).unwrap();
        assert_eq!(st.small[&page].used, 0b111);
        assert_eq!(t.used.get(), PAGE as u64);
        // The kept slots go back in their turn, and the page with them.
        st.unslot(Some(&t), at, 3, "test");
        assert!(st.small.is_empty());
        assert_eq!(t.used.get(), 0);
    }

    fn always_written(_: usize, _: usize) -> bool {
        WRITTEN.load(Relaxed)
    }
    static WRITTEN: AtomicBool = AtomicBool::new(true);

    #[test]
    fn a_block_a_read_still_writes_rests_until_the_read_is_done() {
        let mut st = arena(4, Some(always_written));
        let t = Counters::new(1 << 40);
        WRITTEN.store(true, Relaxed);
        let mut m = map(0, &[4 * PAGE as u64]);
        // SAFETY: a map of the layout.
        assert!(unsafe { alloc_map_in(&mut st, &t, m.as_mut_ptr().cast()) });
        // SAFETY: as above.
        unsafe { free_map_in(&mut st, &t, m.as_mut_ptr().cast()) };
        assert_eq!(st.resting.len(), 1);
        assert!(!changes().iter().any(|c| c.0 == Change::Decommit));
        // Still written: nothing to hand out.
        assert_eq!(st.block(PAGE as u64, Kind::Gpu), None);
        WRITTEN.store(false, Relaxed);
        assert!(st.block(PAGE as u64, Kind::Gpu).is_some());
        assert!(st.resting.is_empty());
        let decommitted: usize = changes().iter().filter(|c| c.0 == Change::Decommit).map(|c| c.2).sum();
        assert_eq!(decommitted, 4 * PAGE);
    }

    #[test]
    fn mip_ranges_commit_as_read_and_never_touch_the_titles_count() {
        let mut st = arena(64, None);
        // A whole set: all committed at the hand-out.
        let whole = st.mip(3 * PAGE as u64 + 10, true).unwrap();
        assert_eq!(changes(), [(Change::Commit, whole, 4 * PAGE)]);
        // In place: nothing until its reads, then their pages only.
        let in_place = st.mip(20 * PAGE as u64, false).unwrap();
        assert!(changes().is_empty());
        // (`in_place` is a `usize` already: no cast, for CI's clippy, 2026-12-06.)
        assert!(st.mip_commit(in_place + 100, 5 * PAGE as u64, 2 * PAGE as u64));
        assert_eq!(changes(), [(Change::Commit, in_place + 5 * PAGE, 3 * PAGE)]);
        assert!(st.mip_commit(in_place, 4 * PAGE as u64, 5 * PAGE as u64));
        assert_eq!(changes(), [(Change::Commit, in_place + 4 * PAGE, PAGE), (Change::Commit, in_place + 8 * PAGE, PAGE)]);
        // SAFETY: committed by the reads above.
        unsafe { ((in_place + 4 * PAGE) as *mut u8).write(7) };
        // Found from any address in it.
        assert_eq!(st.mip_at(in_place + 19 * PAGE), Some(in_place));
        assert_eq!(st.mip_at(in_place + 20 * PAGE), None);
        // Small ranges share pages of their own.
        let small = st.mip(0x3000, true).unwrap();
        let small2 = st.mip(0x2000, false).unwrap();
        assert_eq!(small / PAGE, small2 / PAGE);
        assert_eq!(small2, small + 0x3000);
        assert_eq!(st.counted, 0);
        assert_eq!(st.mip_bytes, 3 * PAGE as u64 + 10 + 20 * PAGE as u64 + 0x5000);
        let _ = changes();
        assert!(st.mip_release(in_place + 77));
        assert_eq!(changes(), [(Change::Decommit, in_place + 4 * PAGE, 5 * PAGE)]);
        assert!(st.mip_release(small));
        assert!(changes().is_empty());
        assert!(st.mip_release(small2));
        assert_eq!(changes(), [(Change::Decommit, small & !(PAGE - 1), PAGE)]);
        assert!(st.mip_release(whole));
        assert!(!st.mip_release(whole));
        assert_eq!(st.mip_bytes, 0);
        assert_eq!(st.counted, 0);
        assert_eq!(st.buddy.free[6].len(), 1);
    }

    #[test]
    fn the_buddy_takes_a_given_block_cut_from_a_larger_one() {
        let mut b = Buddy::new(16);
        assert!(b.take_at(4, 1));
        // The rest of the 16: 0-3 (order 2), 6-7 (order 1), 8-15 (order 3).
        assert_eq!(b.free[2].iter().copied().collect::<Vec<_>>(), [0]);
        assert_eq!(b.free[1].iter().copied().collect::<Vec<_>>(), [6]);
        assert_eq!(b.free[3].iter().copied().collect::<Vec<_>>(), [8]);
        assert!(!b.take_at(4, 1), "taken already");
        assert!(!b.take_at(5, 1), "not aligned to its order");
        assert!(b.take_at(7, 0));
        assert_eq!(b.free[0].iter().copied().collect::<Vec<_>>(), [6]);
        b.give(7, 0);
        b.give(4, 1);
        assert_eq!(b.free[4].iter().copied().collect::<Vec<_>>(), [0]);
    }

    /// `MUD_PAGER_KEEP_MB`: a block given back stays committed (the GPU side
    /// told of an unmapping), and the next hand-out of its order and side
    /// takes it first and commits nothing (told of a mapping).
    #[test]
    fn the_warm_pool_keeps_pages_and_hands_them_out_first() {
        let mut st = arena(64, None).with_warm(16);
        let a = st.block(3 * PAGE as u64, Kind::Cpu).unwrap();
        let _b = st.block(4 * PAGE as u64, Kind::Cpu).unwrap();
        let _ = changes();
        assert!(st.unblock(a, 3 * PAGE as u64, Kind::Cpu, "test").is_some());
        assert_eq!(changes(), [(Change::Keep, a, 3 * PAGE)]);
        assert_eq!(st.warm.as_ref().unwrap().count, 3);
        // A CPU block of the same order: the same pages, none committed.
        let again = st.block(4 * PAGE as u64, Kind::Cpu).unwrap();
        assert_eq!(again, a);
        assert_eq!(changes(), [(Change::Rewarm, a, 3 * PAGE), (Change::Commit, a + 3 * PAGE, PAGE)]);
        assert_eq!(st.warm.as_ref().unwrap().count, 0);
        // The pages are there to be written.
        // SAFETY: committed (kept or committed now).
        unsafe { ((again + 4 * PAGE - 1) as *mut u8).write(1) };
        // A GPU block does not take a top-side block given back warm.
        assert!(st.unblock(again, 4 * PAGE as u64, Kind::Cpu, "test").is_some());
        let _ = changes();
        let g = st.block(4 * PAGE as u64, Kind::Gpu).unwrap();
        assert_eq!(g - st.base, 0);
        assert_eq!(changes(), [(Change::Commit, g, 4 * PAGE)]);
    }

    /// Past the cap, pages given back are decommitted as before; a run that
    /// could not be kept is decommitted and not counted warm.
    #[test]
    fn the_warm_pool_stops_at_its_cap_and_when_a_page_cannot_be_kept() {
        let mut st = arena(64, None).with_warm(4);
        let a = st.block(4 * PAGE as u64, Kind::Gpu).unwrap();
        let b = st.block(2 * PAGE as u64, Kind::Gpu).unwrap();
        let _ = changes();
        assert!(st.unblock(a, 4 * PAGE as u64, Kind::Gpu, "test").is_some());
        assert!(st.unblock(b, 2 * PAGE as u64, Kind::Gpu, "test").is_some());
        assert_eq!(changes(), [(Change::Keep, a, 4 * PAGE), (Change::Decommit, b, 2 * PAGE)]);
        assert_eq!(st.warm.as_ref().unwrap().count, 4);

        let mut st = arena(64, None).with_warm(16);
        st.change = keepless_change;
        let a = st.block(4 * PAGE as u64, Kind::Gpu).unwrap();
        let _ = changes();
        assert!(st.unblock(a, 4 * PAGE as u64, Kind::Gpu, "test").is_some());
        assert_eq!(changes(), [(Change::Keep, a, 4 * PAGE)]);
        assert_eq!(st.warm.as_ref().unwrap().count, 0);
        assert!(st.warm.as_ref().unwrap().hints.iter().all(|side| side.iter().all(|set| set.is_empty())));
        let again = st.block(4 * PAGE as u64, Kind::Gpu).unwrap();
        assert_eq!(changes(), [(Change::Commit, again, 4 * PAGE)]);
    }

    /// A hand-out over warm and cold pages commits only the cold runs, and
    /// a refused commit gives back what the call took (to the pool).
    #[test]
    fn a_commit_over_warm_and_cold_pages_commits_only_the_cold() {
        let mut st = arena(64, None).with_warm(64);
        let at = st.mip(8 * PAGE as u64, false).unwrap();
        let page = st.page_of(at).unwrap();
        // Pages 2-3 and 6 of the range warm.
        st.warm.as_mut().unwrap().mark(page + 2, 2, true);
        st.warm.as_mut().unwrap().mark(page + 6, 1, true);
        let _ = changes();
        assert!(st.mip_commit(at, 0, 8 * PAGE as u64));
        assert_eq!(
            changes(),
            [
                (Change::Commit, at, 2 * PAGE),
                (Change::Rewarm, at + 2 * PAGE, 2 * PAGE),
                (Change::Commit, at + 4 * PAGE, 2 * PAGE),
                (Change::Rewarm, at + 6 * PAGE, PAGE),
                (Change::Commit, at + 7 * PAGE, PAGE),
            ]
        );
        assert_eq!(st.warm.as_ref().unwrap().count, 0);
        // Given back: all eight kept, in one run.
        assert!(st.mip_release(at));
        assert_eq!(changes(), [(Change::Keep, at, 8 * PAGE)]);
        assert_eq!(st.warm.as_ref().unwrap().count, 8);
        assert_eq!(st.mip_bytes, 0);
    }

    #[test]
    fn a_read_past_a_mip_range_commits_only_the_range() {
        let mut st = arena(16, None);
        let at = st.mip(2 * PAGE as u64, false).unwrap();
        let _ = changes();
        assert!(st.mip_commit(at, PAGE as u64, 8 * PAGE as u64));
        assert_eq!(changes(), [(Change::Commit, at + PAGE, PAGE)]);
        assert!(!st.mip_commit(at + 4 * PAGE, 0, 1));
    }
}
