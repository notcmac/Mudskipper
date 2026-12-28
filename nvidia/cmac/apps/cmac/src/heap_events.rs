//! The title's statements that a range of its graphics heap is written,
//! heard for the heap as a card buffer (`cmac_gpu::heapfeed`):
//! each detour turns its function's
//! arguments into byte ranges of title memory and tells the feed. The table
//! for the build is `cmac_game::hooks::HeapEvents`. What the feed does
//! with a range is its own.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering, fence};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use cmac_game::hooks::{Function, HeapEvents, ViewItems};
use cmac_gpu::amd_speed::cache_async;
use cmac_hle::heapfeed::{self, Event};

/// The build's table and the image's base, set before the first detour is
/// placed.
static TABLE: OnceLock<(HeapEvents, usize)> = OnceLock::new();

thread_local! {
    /// Reused on the update thread: the card-owned frame-heap ranges at each flip.
    static CARD_RANGES: RefCell<Vec<(usize, usize)>> = RefCell::new(Vec::with_capacity(3));
}

/// The functions as they were, one per hook, by the indices below.
static ORIGINALS: [AtomicUsize; 18] = [const { AtomicUsize::new(0) }; 18];
const WRITEBACK: usize = 0;
const FLIP: usize = 1;
const ENQUEUE_LISTS: usize = 2;
const ENQUEUE_BATCH: usize = 3;
const KICK: usize = 4;
const KICK_ASYNC: usize = 5;
const END_PHASE_SUBMIT: usize = 6;
const MATERIAL_CREATE: usize = 7;
const MATERIAL_SET_PARAM: usize = 8;
const MATERIAL_SET_TEXTURE: usize = 9;
const MATERIAL_REBUILD_TEXTURES: usize = 10;
const MATERIAL_BIND: usize = 11;
const RECORD_REBUILD: usize = 12;
const DRAWPACKET_BUILD: usize = 13;
const DISCARD_BATCH: usize = 14;
const VIEW_FINISH: usize = 15;
const MATERIAL_COPY_PARAM: usize = 16;
#[cfg(feature = "diagnostics")]
const HIT_RECORD: usize = 17;

/// # Safety
/// Slot `row` of [`ORIGINALS`] holds the function as it was, of type `F`
/// (stored by the detour before the hook could be reached).
unsafe fn original<F: Copy>(row: usize) -> F {
    let at = ORIGINALS[row].load(Ordering::Acquire);
    // SAFETY: by the contract, a function pointer of type `F`.
    unsafe { std::mem::transmute_copy(&at) }
}

/// A field of a title structure.
///
/// # Safety
/// `address` is readable for a `T`.
unsafe fn load<T: Copy>(address: usize) -> T {
    // SAFETY: by the contract.
    unsafe { (address as *const T).read_unaligned() }
}

/// A title global, which other threads may store meanwhile (a single
/// aligned load).
///
/// # Safety
/// `address` is a global of the title's image, aligned for a `T`.
unsafe fn global<T: Copy>(address: usize) -> T {
    // SAFETY: by the contract.
    unsafe { (address as *const T).read_volatile() }
}

/// What the detours saw that the reading of the title's code says does not
/// happen, since the start, by the indices below: a walk of a page chain longer than the
/// pool has pages (stopped there); a page or a kept cursor outside the
/// transient pool or its page (not marked); a page's mark below its
/// cursor, so of an earlier lifetime of the page (ignored); the bytes by
/// which a context's cursor at the nested enqueue of a kick and of an end
/// of phase stood below its cursor at the outer entry less the trim; the
/// transient bytes allocated inside an async kick. And how often a
/// material's bind ended while a setter of material instances ran on
/// another thread, and of those how often the setter was of the bound
/// material, so that the bind waited for it ([`setters_done`]).
static SEEN: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
const WALK_STOPPED: usize = 0;
const OUTSIDE: usize = 1;
const STALE_MARK: usize = 2;
const KICK_BELOW_TRIM: usize = 3;
const END_PHASE_BELOW_TRIM: usize = 4;
const ASYNC_KICK_ALLOCATED: usize = 5;
const BIND_WHILE_SETTING: usize = 6;
const BIND_WAITED: usize = 7;

fn seen(what: usize, n: u64) {
    SEEN[what].fetch_add(n, Ordering::Relaxed);
}

/// The flips between two lines of [`SEEN`].
const FLIPS_PER_LINE: u64 = 300;
static FLIPS: AtomicU64 = AtomicU64::new(0);

/// A walk's bound where the title gives none (the entries of a batch, and
/// the pages before the pool is known): a guard against a wrong offset on a
/// title thread, far above what a batch holds.
const WALK_GUARD: usize = 1 << 16;

/// The transient pool as `transient_pool_init` made it, and per page the
/// cursor its holder had at its last kick (0: none since its last release).
/// A fully sent retired page can use its base as the final cursor.
///
/// The marks' generations ([`PageMark`]) and `CMAC_TRANSIENT_SKIP_RETIRED` are
/// from vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0
/// `apps/larp/src/heap_events.rs` (db5ab17, a165752), 2026-12-22: a page given
/// back and taken again is told from the page a context left behind, and a walk
/// that was cut short forgets every mark.
struct Pool {
    base: usize,
    page: usize,
    marks: Box<[PageMark]>,
}

#[derive(Default)]
struct PageMark {
    cursor: AtomicUsize,
    // Serialize release with the final generation check and publication.
    // A cursor CAS alone cannot detect a release and kick at the same cursor.
    generation: Mutex<u64>,
}

impl PageMark {
    fn release(&self) -> usize {
        let mut generation = self.generation.lock().unwrap_or_else(PoisonError::into_inner);
        *generation = generation.wrapping_add(1);
        self.cursor.swap(0, Ordering::AcqRel)
    }

    fn generation(&self) -> u64 {
        *self.generation.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Pool {
    /// The mark of the page at `memory`, if it is a page of the pool.
    fn mark(&self, memory: usize) -> Option<&PageMark> {
        let offset = memory.wrapping_sub(self.base);
        // (Tidied for the code checker, 2026-12-07: same behaviour.)
        if !offset.is_multiple_of(self.page) {
            return None;
        }
        self.marks.get(offset / self.page)
    }

    fn kept_page(&self, memory: usize, cursor: usize) -> Option<KeptPage> {
        Some(KeptPage { memory, cursor, generation: self.mark(memory)?.generation() })
    }

    fn retire_kept(&self, left: KeptPage, skip: bool, write: impl FnOnce(usize, usize, Event)) {
        let KeptPage { memory, cursor, generation } = left;
        let Some(mark) = self.mark(memory) else { return };
        if cursor <= memory || mark.cursor.load(Ordering::Acquire) != cursor || mark.generation() != generation {
            return;
        }
        // Do not hold a page lock across the feed. A kick can advance the
        // cursor or a release can recycle the entire page during the write.
        write(memory, cursor - memory, Event::TransientRetired);
        if skip {
            let current = mark.generation.lock().unwrap_or_else(PoisonError::into_inner);
            if *current == generation {
                let _ = mark.cursor.compare_exchange(cursor, memory, Ordering::AcqRel, Ordering::Acquire);
            }
        }
    }
}

// Upstream LarpCity #2633's tests (68e98355, 6929f307; taken 2026-12-10), under their own name:
// this file's `tests` module, at its end, was here first.
#[cfg(test)]
mod pool_mark_tests {
    use super::{Ordering, PageMark, Pool};

    #[test]
    fn mark_selects_only_aligned_pages_inside_the_pool() {
        let pool = Pool {
            base: 0x1000,
            page: 0x100,
            marks: Box::new([PageMark::default(), PageMark::default()]),
        };

        pool.mark(0x1000).unwrap().cursor.store(0x1010, Ordering::Relaxed);
        pool.mark(0x1100).unwrap().cursor.store(0x1120, Ordering::Relaxed);
        assert_eq!(pool.marks[0].cursor.load(Ordering::Relaxed), 0x1010);
        assert_eq!(pool.marks[1].cursor.load(Ordering::Relaxed), 0x1120);

        for address in [0x0f00, 0x0fff, 0x1001, 0x11ff, 0x1200] {
            assert!(pool.mark(address).is_none(), "{address:#x}");
        }
    }
}

/// The detours' own state: how far each frame heap's write-back job went
/// (per heap of `FrameHeapGlobals::written_back`, the base it wrote back
/// from and the end of its range; (0, 0) none since the last flip), and the
/// transient pages' marks. The job writes on its thread and the flip reads
/// on the update thread; a page's mark is set by its context's thread at a
/// kick and taken by the enqueuing or discarding thread at its release,
/// which follows the page's retirement. The enqueues and the discard are
/// the only releases of a page to the free list.
struct Marks {
    heaps: Mutex<[(usize, usize); 3]>,
    pool: OnceLock<Pool>,
}

static MARKS: Marks = Marks { heaps: Mutex::new([(0, 0); 3]), pool: OnceLock::new() };

impl Marks {
    /// The write-back job wrote heap `i` back from its base to `end`.
    fn job_wrote(&self, i: usize, base: usize, end: usize) {
        self.heaps.lock().unwrap_or_else(PoisonError::into_inner)[i] = (base, end);
    }

    /// Where the job's range of heap `i` ended, if it was of the buffer at
    /// `base`; forgotten either way (the flip moves the heap on).
    fn job_end(&self, i: usize, base: usize) -> Option<usize> {
        let (of, end) = std::mem::take(&mut self.heaps.lock().unwrap_or_else(PoisonError::into_inner)[i]);
        (of == base && base != 0).then_some(end)
    }

    /// The transient pool, once the title has made it.
    fn pool(&self, t: &HeapEvents, image: usize) -> Option<&Pool> {
        if let Some(pool) = self.pool.get() {
            return Some(pool);
        }
        let tp = &t.transient;
        // SAFETY: the title's globals, aligned, in its mapped image; written
        // once by `transient_pool_init` before any page is handed out.
        let (base, page, count) = unsafe {
            (
                global::<usize>(image + tp.pool_base),
                global::<u32>(image + tp.page_size) as usize,
                global::<u32>(image + tp.page_count) as usize,
            )
        };
        if base == 0 || page == 0 || count == 0 {
            return None;
        }
        let marks = (0..count).map(|_| PageMark::default()).collect();
        let _ = self.pool.set(Pool { base, page, marks });
        self.pool.get()
    }
}

/// `CMAC_CLWB_SKIP` (off unless 1, and in the speed pack `CMAC_SPEED_PACK=1`; CMAC Engine, 2026-12-12,
/// the user: (words left out)): the title's
/// `xmem_cache_writeback_range` is a bare loop of `clwb` over every 64-byte line of the range and
/// returns nothing (the decompile; the study's CPU P5). On the console it puts what the processor wrote
/// for the graphics chip out to shared memory. On a PC it serves nothing: the card reads the PC's memory
/// through the processor's caches (coherently), and this engine copies or reads the range itself. It is
/// called from 36 places, the frame heaps' write-back job among them (heaps 1 to 3 and the whole gpupool
/// region, every frame); on a processor that runs `clwb` natively (AMD's) each line is written out to
/// memory, and on many dropped from the cache, just before this engine reads it. Skipped, the range is
/// still heard ([`written_back`]); only the loop is not run. Off by default, as every new switch starts
/// (the parity rule); not measured in the game here (the game is never run by us).
fn skips_write_backs() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| cmac_core::switch::on("CMAC_CLWB_SKIP"))
}

/// In place of `xmem_cache_writeback_range(address, len)`: the range is
/// final; a range from the current base of a heap the job writes back is
/// the job's (no other writer starts there), and its end is that heap's
/// mark. Then the function.
extern "system" fn written_back(address: usize, len: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize) -> u64 = unsafe { original(WRITEBACK) };
    // The title's write-back itself only when it is not skipped ([`skips_write_backs`]); what is heard of
    // the range is the same either way (2026-12-12).
    let original = |address, len| if skips_write_backs() { 0 } else { original(address, len) };
    if !heapfeed::on() {
        return original(address, len);
    }
    if let Some((t, image)) = TABLE.get() {
        if len > 0 {
            heapfeed::written(address, len, Event::WriteBack);
        }
        let f = &t.frame_heaps;
        for (i, &heap) in f.written_back.iter().enumerate() {
            // SAFETY: the title's global, eight bytes per heap.
            let base: usize = unsafe { global(image + f.base + size_of::<u64>() * heap) };
            if base != 0 && base == address {
                MARKS.job_wrote(i, base, address + len);
            }
        }
    }
    original(address, len)
}

/// In place of `frameheap_flip()`: before the function, the bottom-up
/// ranges of heaps 1 to 3 that the job did not write back (from its mark,
/// or from the base without one, to the bottom cursor), the buffers of
/// heaps 4 and 5 as the card's own, the transient pool, and the flip.
extern "system" fn flipping() -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn() -> u64 = unsafe { original(FLIP) };
    // The tick's frame is built: its number goes to the render thread.
    cmac_hle::reflex::frame_built();
    if !heapfeed::on() {
        return original();
    }
    if let Some((t, image)) = TABLE.get() {
        // SAFETY: the table's globals of this image; the flip runs on the
        // update thread with the render thread idle, so each heap's base and
        // cursors are those of the ending frame.
        unsafe { flip_ranges(t, *image) };
        let flips = FLIPS.fetch_add(1, Ordering::Relaxed) + 1;
        // (Speed plan sc-memory-10, CMAC_AMD_SETTER_STRIPES / CMAC_AMD_W0_COUNTERS on AMD: a flip counted.)
        cmac_gpu::amd_speed::descriptors::setters::flipped();
        // (Tidied for the code checker, 2026-12-07: same behaviour.)
        if flips.is_multiple_of(FLIPS_PER_LINE) {
            print_seen();
        }
    }
    original()
}

/// The names of the frame heaps' buffers, by heap and buffer slot, for the
/// check's report.
#[cfg(feature = "diagnostics")]
const FRAME_HEAP_BUFFERS: [[&str; 3]; 6] = [
    ["frame heap 0, buffer 0", "frame heap 0, buffer 1", "frame heap 0, buffer 2"],
    ["frame heap 1, buffer 0", "frame heap 1, buffer 1", "frame heap 1, buffer 2"],
    ["frame heap 2, buffer 0", "frame heap 2, buffer 1", "frame heap 2, buffer 2"],
    ["frame heap 3, buffer 0", "frame heap 3, buffer 1", "frame heap 3, buffer 2"],
    ["frame heap 4, buffer 0", "frame heap 4, buffer 1", "frame heap 4, buffer 2"],
    ["frame heap 5, buffer 0", "frame heap 5, buffer 1", "frame heap 5, buffer 2"],
];

/// Adds one live card-owned frame-heap range to the reusable scratch list.
#[inline]
fn push_card_range(cards: &mut Vec<(usize, usize)>, buffer: usize, size: usize) {
    if buffer != 0 && size != 0 {
        cards.push((buffer, buffer + size));
    }
}

/// # Safety
/// `t` is the table of the image at `image`, whose frame heaps and pool are
/// laid out.
unsafe fn flip_ranges(t: &HeapEvents, image: usize) {
    let f = &t.frame_heaps;
    for (i, &heap) in f.written_back.iter().enumerate() {
        // SAFETY: by the contract, eight bytes per heap each; the state's
        // low dword is the bottom cursor.
        let (base, state) = unsafe {
            (
                global::<usize>(image + f.base + size_of::<u64>() * heap),
                global::<u64>(image + f.state + size_of::<u64>() * heap),
            )
        };
        let start = MARKS.job_end(i, base).unwrap_or(base);
        let end = base + (state as u32) as usize;
        if base != 0 && end > start {
            heapfeed::written(start, end - start, Event::Flip);
        }
        // What is allocated from the top down is not written back with the rest: records that
        // programs count into are there. (Behind the frame's last announcement.)
        // SAFETY: by the contract, a u32 per heap; the state's high dword is the top cursor.
        let size = unsafe { global::<u32>(image + f.sizes + size_of::<u32>() * heap) } as usize;
        if base != 0 {
            heapfeed::processors_part(base, base + ((state >> 32) as usize).min(size), base + size);
        }
    }
    CARD_RANGES.with(|scratch| {
        let mut cards = scratch.borrow_mut();
        cards.clear();
        for &heap in &f.cards {
            // SAFETY: by the contract, a u32 per heap each and the heap's
            // buffer slots.
            unsafe {
                let count = (global::<u32>(image + f.counts + size_of::<u32>() * heap) as usize)
                    .min(f.buffer_slots);
                let size = global::<u32>(image + f.sizes + size_of::<u32>() * heap) as usize;
                for slot in 0..count {
                    let buffer: usize = global(
                        image + f.buffers + f.buffer_stride * heap + size_of::<u64>() * slot,
                    );
                    push_card_range(&mut cards, buffer, size);
                }
            }
        }
        heapfeed::cards_own(&cards);
    });
    // SAFETY: by the contract: the gpupool region's address and size.
    let (pool, bytes) = unsafe { (global::<usize>(image + f.gpupool), global::<u64>(image + f.gpupool_size) as usize) };
    if pool != 0 {
        heapfeed::processors_part(pool, pool + bytes, pool + bytes);
    }
    // These names are consumed only by the diagnostic heap comparison. Do
    // not build and drop this per-frame vector in ordinary release builds.
    #[cfg(feature = "diagnostics")]
    {
        let mut parts = Vec::with_capacity(FRAME_HEAP_BUFFERS.len() * f.buffer_slots + 1);
        for (heap, names) in FRAME_HEAP_BUFFERS.iter().enumerate().skip(1) {
            // SAFETY: by the contract, as above.
            unsafe {
                let count = (global::<u32>(image + f.counts + size_of::<u32>() * heap) as usize)
                    .min(f.buffer_slots);
                let size = global::<u32>(image + f.sizes + size_of::<u32>() * heap) as usize;
                for (slot, &name) in names.iter().enumerate().take(count) {
                    let buffer: usize = global(
                        image + f.buffers + f.buffer_stride * heap + size_of::<u64>() * slot,
                    );
                    if buffer != 0 && size != 0 {
                        parts.push(heapfeed::Region {
                            name,
                            from: buffer,
                            to: buffer + size,
                        });
                    }
                }
            }
        }
        // SAFETY: by the contract: the gpupool region's address and size.
        let (pool, bytes) = unsafe {
            (
                global::<usize>(image + f.gpupool),
                global::<u64>(image + f.gpupool_size) as usize,
            )
        };
        if pool != 0 && bytes != 0 {
            parts.push(heapfeed::Region {
                name: "the gpupool region",
                from: pool,
                to: pool + bytes,
            });
        }
        heapfeed::regions(&parts);
    }
    let tp = &t.transient;
    // SAFETY: by the contract.
    let (pool, bytes) = unsafe { (global::<usize>(image + tp.pool_base), global::<u64>(image + tp.pool_size) as usize) };
    heapfeed::transient_pool((pool, pool + bytes));
    if pool != 0 {
        heapfeed::processors_part(pool, pool + bytes, pool + bytes);
    }
    heapfeed::flipped();
}

/// The line of what the detours saw ([`SEEN`]).
fn print_seen() {
    let n = |i: usize| SEEN[i].load(Ordering::Relaxed);
    tracing::debug!(
        "heap events: since the start: page walks stopped at the pool's length {}, pages or cursors outside the \
         pool {}, marks of a page's earlier lifetime {}; bytes below the trimmed cursor at the nested enqueue: \
         kicks {}, ends of phase {}; transient bytes allocated inside an async kick {}; material binds ended while a \
         material setter ran {}, waiting for a setter of the bound material {}",
        n(WALK_STOPPED),
        n(OUTSIDE),
        n(STALE_MARK),
        n(KICK_BELOW_TRIM),
        n(END_PHASE_BELOW_TRIM),
        n(ASYNC_KICK_ALLOCATED),
        n(BIND_WHILE_SETTING),
        n(BIND_WAITED),
    );
}

// A truncated walk may have missed releases. Forget all cursors and
// invalidate outstanding keep notes before any page can be reused.
fn walk_stopped(pool: Option<&Pool>) {
    seen(WALK_STOPPED, 1);
    if let Some(pool) = pool {
        for mark in &pool.marks {
            mark.release();
        }
    }
}

/// Each page on the freed chains of a batch's entries, the pages the title
/// releases with the batch: `each(pool, memory, page size)`. False on truncation.
///
/// # Safety
/// `batch` is a submit batch the title passed to an enqueue or a discard,
/// alive for the call, laid out as the table says; `t` is the table of the
/// image at `image`.
unsafe fn walk_freed(t: &HeapEvents, image: usize, batch: usize, each: impl FnMut(Option<&Pool>, usize, usize)) -> bool {
    let tp = &t.transient;
    // SAFETY: by the contract.
    unsafe { walk_pages(t, image, batch, tp.entry_freed_at, tp.page_next_at, each) }
}

/// Each page on one chain of a batch's entries: the chain whose head is at
/// `head_at` of an entry and whose link is at `next_at` of a page record.
///
/// # Safety
/// As [`walk_freed`]; the two offsets are those of one of an entry's page
/// chains.
unsafe fn walk_pages(
    t: &HeapEvents,
    image: usize,
    batch: usize,
    head_at: usize,
    next_at: usize,
    mut each: impl FnMut(Option<&Pool>, usize, usize),
) -> bool {
    let tp = &t.transient;
    let pool = MARKS.pool(t, image);
    // SAFETY: by the contract, the title's global.
    let page = pool.map_or_else(|| unsafe { global::<u32>(image + tp.page_size) } as usize, |p| p.page);
    if batch == 0 || page == 0 {
        return true;
    }
    // A page is on one chain at a time.
    let most = pool.map_or(WALK_GUARD, |p| p.marks.len());
    let (mut entries, mut pages) = (0, 0);
    // SAFETY: by the contract: the batch's entries and their freed page
    // chains, each ending at 0, every link read only when not 0.
    unsafe {
        let mut entry: usize = load(batch + tp.batch_entries_at);
        while entry != 0 {
            entries += 1;
            if entries > WALK_GUARD {
                walk_stopped(pool);
                return false;
            }
            let mut record: usize = load(entry + head_at);
            while record != 0 {
                pages += 1;
                if pages > most {
                    walk_stopped(pool);
                    return false;
                }
                each(pool, load(record + tp.page_memory_at), page);
                record = load(record + next_at);
            }
            entry = load(entry + tp.entry_next_at);
        }
    }
    true
}

/// The pages on the freed chains of a batch's entries are final: each goes
/// up whole, or below its mark if it was kicked (the bytes above went up
/// at the kicks), and its mark is forgotten.
///
/// # Safety
/// As [`walk_freed`].
unsafe fn release_freed(t: &HeapEvents, image: usize, batch: usize) {
    // SAFETY: by the contract.
    unsafe { walk_freed(t, image, batch, release_page) };
}

/// What a keep-enqueue's context holds at its nested enqueue: its kept
/// page's memory (0: none), and the page it kept at its keep-enqueue
/// before with the cursor it had there, if it has left that page since.
#[derive(Clone, Copy, Default)]
struct Held {
    kept: usize,
    left: Option<KeptPage>,
}

#[derive(Clone, Copy)]
struct KeptPage {
    memory: usize,
    cursor: usize,
    generation: u64,
}

/// Per context (its page state's address): the page it kept at its last
/// keep-enqueue of the graphics queue and its cursor there, which is that
/// page's mark until the page is released.
static LAST_KEPT: Mutex<BTreeMap<usize, KeptPage>> = Mutex::new(BTreeMap::new());

fn skip_retired_asked(value: Option<&str>) -> bool {
    // (Off in vodka; on here by the owner's word of 2026-12-22.)
    !value.is_some_and(|v| ["0", "off", "false", "no"].iter().any(|s| v.trim().eq_ignore_ascii_case(s)))
}

fn skip_retired() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| skip_retired_asked(std::env::var("CMAC_TRANSIENT_SKIP_RETIRED").ok().as_deref()))
}

/// Send the final bytes before publishing the page's lowest possible
/// cursor. Release consumes it exactly once, even if it sends nothing.
fn retire_page(
    mark: Option<&PageMark>,
    memory: usize,
    bytes: usize,
    skip: bool,
    write: impl FnOnce(usize, usize, Event),
) {
    write(memory, bytes, Event::TransientRetired);
    if skip && let Some(mark) = mark {
        mark.cursor.store(memory, Ordering::Release);
    }
}

/// The pages a batch of the graphics queue names, at its enqueue. Its freed
/// pages are final ([`release_freed`]). So are the pages its context
/// retired and still holds: a context changes page when the current one is
/// full and drops only its own reference to the old one
/// (`transient_alloc_new_page`), while every constants block bound from it
/// keeps one until its slot is bound again or the context closes
/// (`gctx_release_slot_page_refs`, which no kick calls). Such a page is on
/// no freed chain and is not the kept page, and the lists a kick enqueues
/// read it: with the map on screen the post-processing chain's constants
/// lie at the top of a task's first page, the map's draws fill the pages
/// after it, and the kick that follows posts the chain's lists, whose
/// constants the card then read as the page's earlier lifetime had left
/// them (one run: in 174 of 299 map frames, the title's bytes right at
/// the bind and at the submission). The title names those pages at the
/// enqueue: every page first taken since the context's enqueue before is
/// on a chain of the batch's entries (`transient_page_take`), and the one
/// other page written since then is the page kept there, which the layer
/// knows by its mark. Each that is neither freed nor kept goes up, whole,
/// or below its mark: nothing but the CPU writes a page of the pool, and
/// below a retired page's last cursor lie bytes no list of this lifetime
/// reads. The final send lowers the mark to the base, so release only
/// clears it; with `CMAC_TRANSIENT_SKIP_RETIRED=0` release sends those
/// bytes again. Untracked pages still go up whole.
///
/// # Safety
/// As [`walk_freed`].
unsafe fn enqueue_pages(t: &HeapEvents, image: usize, batch: usize, held: Held) {
    let tp = &t.transient;
    let mut freed = Freed::new(cache_async::view_guard_prefetch());
    let freed = &mut freed.list;
    let skip = skip_retired();
    // SAFETY: by the contract.
    unsafe {
        let complete = walk_freed(t, image, batch, |pool, memory, page| {
            freed.push(memory);
            release_page(pool, memory, page);
        });
        walk_pages(t, image, batch, tp.entry_taken_at, tp.page_next_taken_at, |pool, memory, page| {
            if memory != 0 && memory != held.kept && !freed.contains(&memory) {
                // An incomplete freed list cannot prove a taken page is still held.
                let mark = if skip && complete { pool.and_then(|p| p.mark(memory)) } else { None };
                retire_page(mark, memory, page, skip, heapfeed::written);
            }
        });
    }
    if let Some(left) = held.left && let Some(pool) = MARKS.pool(t, image) {
        pool.retire_kept(left, skip, heapfeed::written);
    }
}

thread_local! {
    /// sc-barriers-23: the freed pages' list of [`enqueue_pages`], kept on each enqueuing thread
    /// for the next enqueue, only with `CMAC_AMD_VIEW_GUARD_PREFETCH` on an AMD card (it rides
    /// sc-memory-09's switch and its event, `amd.view_guard` aux 1).
    static FREED: Cell<Vec<usize>> = const { Cell::new(Vec::new()) };
}

/// The most pages a kept freed list holds room for; a larger one is let go.
const FREED_KEEP: usize = 4096;

/// The list of one enqueue's freed pages. Off (the default, and on every
/// other card): a new list, as before, which allocates only when a page is
/// freed. On: the thread's kept list, empty, given back at the end. A
/// nested enqueue on the same thread takes an empty list of its own.
struct Freed {
    list: Vec<usize>,
    reuse: bool,
}

impl Freed {
    fn new(reuse: bool) -> Self {
        Freed { list: if reuse { FREED.take() } else { Vec::new() }, reuse }
    }
}

impl Drop for Freed {
    fn drop(&mut self) {
        if !self.reuse {
            return;
        }
        let mut list = std::mem::take(&mut self.list);
        list.clear();
        if list.capacity() <= FREED_KEEP {
            FREED.set(list);
        }
    }
}

/// One released page at `memory`, `page` bytes.
fn release_page(pool: Option<&Pool>, memory: usize, page: usize) {
    if memory == 0 {
        seen(OUTSIDE, 1);
        return;
    }
    let bytes = release_bytes(pool, memory, page);
    if bytes != 0 {
        heapfeed::written(memory, bytes, Event::TransientRelease);
    }
}

fn release_bytes(pool: Option<&Pool>, memory: usize, page: usize) -> usize {
    let end = memory + page;
    let mark = match pool.and_then(|p| p.mark(memory)) {
        Some(mark) => mark.release(),
        None => {
            seen(OUTSIDE, 1);
            0
        }
    };
    let top = match mark {
        0 => end,
        m if (memory..=end).contains(&m) => m,
        _ => {
            seen(STALE_MARK, 1);
            end
        }
    };
    top - memory
}

/// A context's page state as it stands.
#[derive(Clone, Copy)]
struct PageState {
    /// The page record (0: no page), the page's memory and the cursor.
    record: usize,
    memory: usize,
    cursor: usize,
    /// The bytes left below the cursor.
    left: usize,
}

/// # Safety
/// `cmdbuf` is a context's page state, laid out as `t` says.
unsafe fn page_state(t: &HeapEvents, cmdbuf: usize) -> PageState {
    let tp = &t.transient;
    // SAFETY: by the contract; the record's memory read only when there is
    // a record.
    unsafe {
        let record: usize = load(cmdbuf + tp.page_at);
        PageState {
            record,
            memory: if record == 0 { 0 } else { load(record + tp.page_memory_at) },
            cursor: load(cmdbuf + tp.cursor_at),
            left: load::<u32>(cmdbuf + tp.left_at) as usize,
        }
    }
}

/// Where a cursor stands after the trim before a keep-enqueue.
fn trimmed(t: &HeapEvents, state: PageState) -> usize {
    state.cursor - (state.cursor % t.transient.trim).min(state.left)
}

/// The kept page of `cmdbuf` as it stands: from its cursor up to its mark,
/// or to its end without one, is final, and the mark moves to the cursor.
/// The state read, if the context has a page in the pool.
///
/// # Safety
/// As [`page_state`]; `t` is the table of the image at `image`.
unsafe fn kept(t: &HeapEvents, image: usize, cmdbuf: usize) -> Option<PageState> {
    // SAFETY: by the contract.
    let state = unsafe { page_state(t, cmdbuf) };
    if state.record == 0 {
        return None;
    }
    let pool = MARKS.pool(t, image)?;
    let end = state.memory + pool.page;
    if state.memory == 0 || !(state.memory..=end).contains(&state.cursor) {
        seen(OUTSIDE, 1);
        return None;
    }
    // A page outside the pool has no mark: its kicks and its release each
    // tell it whole.
    let previous = match pool.mark(state.memory) {
        Some(mark) => mark.cursor.swap(state.cursor, Ordering::AcqRel),
        None => {
            seen(OUTSIDE, 1);
            0
        }
    };
    let top = match previous {
        0 => end,
        m if (state.cursor..=end).contains(&m) => m,
        _ => {
            seen(STALE_MARK, 1);
            end
        }
    };
    if top > state.cursor {
        heapfeed::written(state.cursor, top - state.cursor, Event::TransientKick);
    }
    Some(state)
}

/// A keep-enqueue of the graphics queue running on this thread: its
/// context's page state, that state at the outer function's entry, and the
/// count of [`SEEN`] for the cursor's fall beyond the trim.
#[derive(Clone, Copy)]
struct Keeping {
    cmdbuf: usize,
    entry: PageState,
    below_trim: usize,
}

thread_local! {
    /// The keep-enqueue this thread is in, until the nested enqueue takes
    /// it or the outer function returns.
    static KEEPING: Cell<Option<Keeping>> = const { Cell::new(None) };
}

/// The note of a keep-enqueue, cleared when the outer function returns.
struct KeepNote(Option<Keeping>);

impl KeepNote {
    fn new(keeping: Keeping) -> Self {
        KeepNote(KEEPING.replace(Some(keeping)))
    }
}

impl Drop for KeepNote {
    fn drop(&mut self) {
        KEEPING.set(self.0);
    }
}

/// The note for a keep-enqueue of `cmdbuf` at the outer function's entry.
///
/// # Safety
/// As [`page_state`].
unsafe fn keep_note(t: &HeapEvents, cmdbuf: usize, below_trim: usize) -> KeepNote {
    // SAFETY: by the contract.
    KeepNote::new(Keeping { cmdbuf, entry: unsafe { page_state(t, cmdbuf) }, below_trim })
}

/// At the nested enqueue of a keep-enqueue on this thread (after the list
/// close and the trim, before anything is posted): the kept page from the
/// cursor as it stands now, and how far the cursor fell beyond the trim
/// since the outer entry, on the same page. What the context holds, for
/// [`enqueue_pages`].
///
/// # Safety
/// As [`kept`]; the note's page state is the title's, alive while the
/// outer function runs.
unsafe fn kept_at_enqueue(t: &HeapEvents, image: usize, keeping: Keeping) -> Held {
    // SAFETY: by the contract.
    let now = unsafe { kept(t, image, keeping.cmdbuf) };
    let mut last = LAST_KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(now) = now else {
        last.remove(&keeping.cmdbuf);
        return Held::default();
    };
    let before = match MARKS.pool(t, image).and_then(|pool| pool.kept_page(now.memory, now.cursor)) {
        Some(page) => last.insert(keeping.cmdbuf, page),
        None => last.remove(&keeping.cmdbuf),
    };
    drop(last);
    if now.record == keeping.entry.record {
        let expected = trimmed(t, keeping.entry);
        if now.cursor < expected {
            seen(keeping.below_trim, (expected - now.cursor) as u64);
        }
    }
    Held { kept: now.memory, left: before.filter(|b| b.memory != now.memory) }
}

/// In place of `frame_gpuqueue_enqueue_lists(batch, ...)`: a keep-enqueue
/// this thread is in reports its context's kept page; the batch's freed
/// pages are final, and the pages its context retired and still holds
/// ([`enqueue_pages`]); then the function.
extern "system" fn enqueueing_lists(batch: usize, b: usize, c: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 = unsafe { original(ENQUEUE_LISTS) };
    if !heapfeed::on() {
        return original(batch, b, c);
    }
    if let Some((t, image)) = TABLE.get() {
        // SAFETY: the context of the keep-enqueue this call is nested in,
        // on this thread.
        let held = KEEPING.take().map_or_else(Held::default, |keeping| unsafe { kept_at_enqueue(t, *image, keeping) });
        // SAFETY: the batch the title passed, alive for this call.
        unsafe { enqueue_pages(t, *image, batch, held) };
    }
    original(batch, b, c)
}

/// In place of `frame_gpuqueue_enqueue_batch(queue, batch, ...)`: the
/// batch's freed pages are final; then the function.
extern "system" fn enqueueing_batch(queue: usize, batch: usize, c: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 = unsafe { original(ENQUEUE_BATCH) };
    if !heapfeed::on() {
        return original(queue, batch, c);
    }
    if let Some((t, image)) = TABLE.get() {
        // SAFETY: the batch the title passed, alive for this call.
        unsafe { release_freed(t, *image, batch) };
    }
    original(queue, batch, c)
}

/// In place of `frame_gpuqueue_discard_batch_items_q(queue, batch)`: the
/// pages on the batch's freed chains go back to the free list unexecuted;
/// nothing goes up (no list reads them), and their marks are forgotten so
/// that none outlives the release. Then the function.
extern "system" fn discarding(queue: usize, batch: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize) -> u64 = unsafe { original(DISCARD_BATCH) };
    if !heapfeed::on() {
        return original(queue, batch);
    }
    if let Some((t, image)) = TABLE.get() {
        // SAFETY: the batch the title passed, alive for this call.
        unsafe {
            walk_freed(t, *image, batch, |pool, memory, _| {
                if let Some(mark) = pool.and_then(|p| p.mark(memory)) {
                    mark.release();
                }
            })
        };
    }
    original(queue, batch)
}

/// In place of `gctx_kick_q(cmdbuf, &token, ctx)`: the kick is noted on
/// this thread for the nested `frame_gpuqueue_enqueue_lists`, which
/// reports the kept page after the close and the trim; then the function.
extern "system" fn kicking(cmdbuf: usize, token: usize, ctx: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 = unsafe { original(KICK) };
    if !heapfeed::on() {
        return original(cmdbuf, token, ctx);
    }
    // SAFETY: the context's page state the title passed, alive for this
    // call.
    let _note = TABLE.get().map(|(t, _)| unsafe { keep_note(t, cmdbuf, KICK_BELOW_TRIM) });
    original(cmdbuf, token, ctx)
}

/// In place of `gctx_end_phase_submit(ctx)`: when the context's flag says
/// it enqueues, as [`kicking`] for its page state; then the function.
extern "system" fn phase_submitting(ctx: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize) -> u64 = unsafe { original(END_PHASE_SUBMIT) };
    if !heapfeed::on() {
        return original(ctx);
    }
    let _note = TABLE.get().and_then(|(t, _)| {
        let tp = &t.transient;
        // SAFETY: the context the title passed, alive for this call: its
        // flag byte and its page state.
        unsafe {
            (load::<u8>(ctx + tp.submit_flag_at) == tp.submit_flag)
                .then(|| keep_note(t, ctx + tp.context_cmdbuf_at, END_PHASE_BELOW_TRIM))
        }
    });
    original(ctx)
}

/// In place of `cctx_kick_async_q(cmdbuf, &token, cctx)`: the kept page
/// from its cursor at entry is final (the batch may be enqueued on another
/// thread before the function returns); then the function, and if the
/// cursor fell beyond the trim meanwhile on the same page, those bytes too,
/// counted, with the mark lowered to the cursor.
extern "system" fn kicking_async(cmdbuf: usize, token: usize, cctx: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 = unsafe { original(KICK_ASYNC) };
    if !heapfeed::on() {
        return original(cmdbuf, token, cctx);
    }
    let Some((t, image)) = TABLE.get() else {
        return original(cmdbuf, token, cctx);
    };
    // SAFETY: the context's page state the title passed, alive for this
    // call and after it (its context's).
    let entry = unsafe { kept(t, *image, cmdbuf) };
    let result = original(cmdbuf, token, cctx);
    if let Some(entry) = entry {
        // SAFETY: as above.
        let now = unsafe { page_state(t, cmdbuf) };
        let expected = trimmed(t, entry);
        if now.record == entry.record && now.cursor < expected {
            heapfeed::written(now.cursor, entry.cursor - now.cursor, Event::TransientKick);
            if let Some(mark) = MARKS.pool(t, *image).and_then(|p| p.mark(entry.memory)) {
                mark.cursor.store(now.cursor, Ordering::Release);
            }
            seen(ASYNC_KICK_ALLOCATED, (expected - now.cursor) as u64);
        }
    }
    result
}

/// A material's instances as its structures hold them now.
struct Instances {
    /// S, the handles H (0: none), the blocks n and the table's slots t.
    shader: usize,
    handles: usize,
    blocks: usize,
    slots: usize,
}

/// # Safety
/// `material` is 0 or a material the title passed, alive for the call, laid
/// out as `t` says.
unsafe fn instances(t: &HeapEvents, material: usize) -> Option<Instances> {
    let m = &t.materials;
    if material == 0 {
        return None;
    }
    // SAFETY: by the contract: P at +0, S at P+0, each read only when not 0.
    unsafe {
        let p: usize = load(material);
        if p == 0 {
            return None;
        }
        let shader: usize = load(p);
        if shader == 0 {
            return None;
        }
        Some(Instances {
            shader,
            handles: load(material + m.handles_at),
            blocks: usize::from(load::<u8>(shader + m.block_count_at)),
            slots: usize::from(load::<u8>(p + m.table_slots_at)),
        })
    }
}

/// Handle `i` of the instances (its pointer at +0).
fn handle(t: &HeapEvents, of: &Instances, i: usize) -> usize {
    of.handles + t.materials.handle * i
}

/// # Safety
/// `of` was read by [`instances`] with handles; handle `i` exists.
unsafe fn stamp(t: &HeapEvents, of: &Instances, i: usize) -> u64 {
    // SAFETY: by the contract.
    unsafe { load(handle(t, of, i) + t.materials.stamp_at) }
}

/// Block `k`'s instance is final.
///
/// # Safety
/// `of` was read by [`instances`] with handles.
unsafe fn block_written(t: &HeapEvents, of: &Instances, k: usize) {
    if k >= of.blocks {
        return;
    }
    // SAFETY: by the contract: handle k of n, and the shader's sizes (u16
    // each), read only when not 0.
    unsafe {
        let sizes: usize = load(of.shader + t.materials.block_sizes_at);
        if sizes == 0 {
            return;
        }
        let size = usize::from(load::<u16>(sizes + size_of::<u16>() * k));
        let ptr: usize = load(handle(t, of, k));
        if ptr != 0 && size != 0 {
            heapfeed::written(ptr, size, Event::Material);
        }
    }
}

/// The texture-index table's instance is final.
///
/// # Safety
/// `of` was read by [`instances`] with handles.
unsafe fn table_written(t: &HeapEvents, of: &Instances) {
    if of.slots == 0 {
        return;
    }
    // SAFETY: by the contract: with slots, the handles are n + 1 and the
    // table's is H[n].
    let ptr: usize = unsafe { load(handle(t, of, of.blocks)) };
    if ptr != 0 {
        heapfeed::written(ptr, t.materials.table_slot * of.slots, Event::Material);
    }
}

/// The setters of a material's instances in flight, which can be inside
/// their function while another thread binds that material
/// (`gbuf_material_set_cb_param_q`, `gbuf_material_set_texture_index_q`,
/// `gbuf_material_rebuild_texture_indices_q`), by the material each was
/// passed, one entry per setter. A setter that replaces a stamped instance
/// stores the new handle before it fills the new instance
/// (set_texture_index: handle @0x144F66A7D, copy of the old table
/// @0x144F66A8E, the slot @0x144F66A2D; rebuild: handle @0x14249A909, the
/// table @0x14249A929; set_cb_param: handle @0x144F969E6, the block
/// @0x144F96A0A), and one that finds the instance unstamped writes it in
/// place; neither holds anything against a bind. A bind in between binds
/// and stamps the handle as it then stands, and the bytes the bind's detour
/// took are of an instance still being written. The card reads them when
/// the list that bound them executes, which can come before the setter's
/// own announcement at its return; on the console the card reads memory at
/// that moment, long after the setter is done. So a bind whose material has
/// a setter in flight ends only when that setter's announcement is queued
/// ([`setters_done`]): what was queued for the bind is then complete, the
/// setter's copy taken after the bind's and applied after it. The setters
/// take only the pool's free-list lock (`xmem_matcb_pool_free_deferred`,
/// held by it and the deferred-free tick for a few stores, never across a
/// wait) and the current thread's allocator, and their detours the feed's
/// lock (never held across a wait); none of them waits for a recording
/// thread, and none calls a bind, so a waiting bind cannot hold up what it
/// waits for. The other two writers of the pool are not among them: every
/// caller found of the instances' creation
/// (`gbuf_material_cb_instances_create_q`) and of the copy of a parameter
/// (`gbuf_material_copy_param_q`, which takes texture slot references
/// before it runs the texture-index setter, itself counted) passes a
/// material placed, cloned or made in the same call.
struct Setters {
    materials: Mutex<Vec<usize>>,
    done: Condvar,
}

static SETTERS: Setters = Setters { materials: Mutex::new(Vec::new()), done: Condvar::new() };

/// How many entries [`SETTERS`] holds: read by every bind with no lock, so
/// that binds take the lock only while some setter is in flight.
static SETTING: AtomicUsize = AtomicUsize::new(0);

/// A setter of the material's instances in flight on this thread, from
/// before its function to after its announcement.
struct Setting(usize);

impl Setting {
    /// Entered before the title's function: the count's increment is a
    /// locked instruction, so it is visible before any store or load of
    /// the function (the handle's store, the stamp's test).
    fn new(material: usize) -> Self {
        // (Speed plan sc-memory-10, CMAC_AMD_SETTER_STRIPES on AMD: the striped registry; off, the lock as before.)
        if cmac_gpu::amd_speed::descriptors::setters::enter(material, &SETTING) {
            return Setting(material);
        }
        let mut materials = cmac_gpu::amd_speed::descriptors::setters::lock(&SETTERS.materials, true);
        materials.push(material);
        SETTING.fetch_add(1, Ordering::SeqCst);
        Setting(material)
    }
}

impl Drop for Setting {
    /// Left after the setter's announcement is queued.
    fn drop(&mut self) {
        if cmac_gpu::amd_speed::descriptors::setters::leave(self.0, &SETTING) {
            return;
        }
        let mut materials = cmac_gpu::amd_speed::descriptors::setters::lock(&SETTERS.materials, false);
        if let Some(i) = materials.iter().position(|&m| m == self.0) {
            materials.swap_remove(i);
        }
        SETTING.fetch_sub(1, Ordering::SeqCst);
        drop(materials);
        SETTERS.done.notify_all();
    }
}

/// At the end of a bind of `material`, with a setter in flight somewhere:
/// waits until no setter of `material` is (its announcement is queued).
fn setters_done(material: usize) {
    seen(BIND_WHILE_SETTING, 1);
    if let Some(waited) = cmac_gpu::amd_speed::descriptors::setters::wait(material) {
        if waited {
            seen(BIND_WAITED, 1);
        }
        return;
    }
    let mut materials = cmac_gpu::amd_speed::descriptors::setters::lock(&SETTERS.materials, false);
    if !materials.contains(&material) {
        return;
    }
    seen(BIND_WAITED, 1);
    cmac_gpu::amd_speed::descriptors::setters::waited();
    while materials.contains(&material) {
        materials = SETTERS.done.wait(materials).unwrap_or_else(PoisonError::into_inner);
    }
}

/// The instances of the material at `material`, as its writer left them.
fn material_written(material: usize, blocks: bool, table: bool) {
    let Some((t, _)) = TABLE.get() else {
        return;
    };
    // SAFETY: the material the title passed to the writer, alive at its
    // return; the handles read only when not 0.
    unsafe {
        let Some(of) = instances(t, material).filter(|of| of.handles != 0) else {
            return;
        };
        if blocks {
            for k in 0..of.blocks {
                block_written(t, &of, k);
            }
        }
        if table {
            table_written(t, &of);
        }
    }
}

/// In place of `gbuf_material_cb_instances_create_q(material)`: the
/// function, then every block and the table.
extern "system" fn material_created(material: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize) -> u64 = unsafe { original(MATERIAL_CREATE) };
    if !heapfeed::on() {
        return original(material);
    }
    let result = original(material);
    material_written(material, true, true);
    result
}

/// In place of `gbuf_material_set_cb_param_q(material, param, source,
/// size)`: the function, then the parameter's block (its handle read after
/// the function, which may have replaced it); parameter 0 writes nothing.
/// A setter in flight ([`Setting`]) from before the function to after the
/// block.
extern "system" fn material_param_set(material: usize, param: usize, source: usize, size: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize, usize) -> u64 = unsafe { original(MATERIAL_SET_PARAM) };
    if !heapfeed::on() {
        return original(material, param, source, size);
    }
    let _setting = Setting::new(material);
    let result = original(material, param, source, size);
    // A byte, in the low byte of its register.
    let param = param & 0xff;
    if param != 0
        && let Some((t, _)) = TABLE.get()
    {
        let m = &t.materials;
        // SAFETY: the material the title passed, alive at the return: its
        // shader's parameter table (read only when not 0) and the block it
        // names.
        unsafe {
            if let Some(of) = instances(t, material).filter(|of| of.handles != 0) {
                let params: usize = load(of.shader + m.params_at);
                if params != 0 {
                    let k = load::<u16>(params + m.param_stride * (param - 1) + m.param_block_at);
                    block_written(t, &of, usize::from(k));
                }
            }
        }
    }
    result
}

/// In place of `gbuf_material_copy_param_q(material, param, source, source
/// param)`: the function, then, for a constant parameter, its block, which
/// the function wrote whole in place whatever the instance's stamp.
extern "system" fn material_param_copied(material: usize, param: usize, source: usize, source_param: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize, usize) -> u64 = unsafe { original(MATERIAL_COPY_PARAM) };
    if !heapfeed::on() {
        return original(material, param, source, source_param);
    }
    let result = original(material, param, source, source_param);
    // A byte, in the low byte of its register.
    let param = param & 0xff;
    if param != 0
        && let Some((t, _)) = TABLE.get()
    {
        let m = &t.materials;
        // SAFETY: the material the title passed, alive at the return: its
        // shader's parameter table (read only when not 0), the parameter's
        // kind and the block it names.
        unsafe {
            if let Some(of) = instances(t, material).filter(|of| of.handles != 0) {
                let params: usize = load(of.shader + m.params_at);
                if params != 0 {
                    let record = params + m.param_stride * (param - 1);
                    if load::<u8>(record + m.param_kind_at) == m.param_constant {
                        block_written(t, &of, usize::from(load::<u16>(record + m.param_block_at)));
                    }
                }
            }
        }
    }
    result
}

/// In place of `gbuf_material_set_texture_index_q(material, slot)`: the
/// function, then the table; its value passed back. A setter in flight
/// ([`Setting`]) from before the function to after the table.
extern "system" fn material_texture_set(material: usize, slot: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize) -> u64 = unsafe { original(MATERIAL_SET_TEXTURE) };
    if !heapfeed::on() {
        return original(material, slot);
    }
    let setting = Setting::new(material);
    let result = original(material, slot);
    material_written(material, false, true);
    drop(setting);
    result
}

/// In place of `gbuf_material_rebuild_texture_indices_q(material)`: the
/// function, then the table. A setter in flight ([`Setting`]) from before
/// the function to after the table.
extern "system" fn material_textures_rebuilt(material: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize) -> u64 = unsafe { original(MATERIAL_REBUILD_TEXTURES) };
    if !heapfeed::on() {
        return original(material);
    }
    let setting = Setting::new(material);
    let result = original(material);
    material_written(material, false, true);
    drop(setting);
    result
}

/// In place of `gbuf_material_bind_instances_q(material, ctx, descriptor)`:
/// each handle the descriptor names whose stamp is 0 (bound for the first
/// time since it was written; a later writer of a stamped handle replaces
/// it) is final; then the function, which reads the handles again, binds
/// and stamps them all; then, while a setter of the material is in flight,
/// the wait for its announcement ([`setters_done`]). The function's stamps
/// and the load of [`SETTING`] are kept in order by a full fence: a setter
/// that the load does not see had not entered when the stamps were stored,
/// so its stamp test finds them and it writes a new instance this bind did
/// not name; one that published a handle this bind read had entered before
/// (the title's stores and loads keep their order on x86-64, and the entry
/// is a locked instruction). Once per draw: a load per named handle when
/// there is nothing to copy, the fence, and a load of the count.
extern "system" fn material_binding(material: usize, ctx: usize, descriptor: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 = unsafe { original(MATERIAL_BIND) };
    if !heapfeed::on() || descriptor == 0 {
        return original(material, ctx, descriptor);
    }
    if let Some((t, _)) = TABLE.get() {
        let m = &t.materials;
        // SAFETY: the material and the descriptor the title passed, alive
        // for this call: the descriptor's bytes as the table lays them out,
        // the handles it names (which the function stamps).
        unsafe {
            if let Some(of) = instances(t, material).filter(|of| of.handles != 0) {
                let root: u8 = load(descriptor + m.bind_root_at);
                let view: u8 = load(descriptor + m.bind_view_at);
                if (root != m.no_root_constant || view != 0) && of.slots != 0 {
                    #[cfg(feature = "diagnostics")]
                    table_looked(cmac_hle::tableslots::BIND, material, &of);
                    if stamp(t, &of, of.blocks) == 0 {
                        table_written(t, &of);
                    }
                }
                let textures = usize::from(load::<u8>(descriptor + m.bind_textures_at));
                let blocks_at = descriptor + m.bind_textures_at + 1 + textures;
                let named = usize::from(load::<u8>(blocks_at));
                for j in 0..named {
                    let k = usize::from(load::<u8>(blocks_at + 1 + j));
                    if k < of.blocks && stamp(t, &of, k) == 0 {
                        block_written(t, &of, k);
                    }
                }
            }
        }
    }
    let result = original(material, ctx, descriptor);
    fence(Ordering::SeqCst);
    if SETTING.load(Ordering::Relaxed) != 0 {
        setters_done(material);
    }
    result
}

/// Diagnostics: the title names the texture-index table of `material` for
/// the card at `place`; its slots as they stand are counted by what each
/// names (`cmac_gpu` `tableslots`).
///
/// # Safety
/// `of` was read by [`instances`] of `material` with handles.
#[cfg(feature = "diagnostics")]
unsafe fn table_looked(place: usize, material: usize, of: &Instances) {
    let Some((t, image)) = TABLE.get() else {
        return;
    };
    if of.slots == 0 {
        return;
    }
    // SAFETY: by the contract: with slots the table's handle is H[n], and
    // its instance holds that many slots; the title's global.
    unsafe {
        let ptr: usize = load(handle(t, of, of.blocks));
        if ptr == 0 {
            return;
        }
        let base: u64 = global(image + t.materials.view_index_base);
        let mut slots = [0u32; 256];
        for (i, slot) in slots[..of.slots].iter_mut().enumerate() {
            *slot = load(ptr + t.materials.table_slot * i);
        }
        cmac_hle::tableslots::table(place, material, ptr, base, &slots[..of.slots]);
    }
}

/// Diagnostics, in place of the hit records' builder `sub_144EE0570`: the
/// function, then the material's table when the record names it.
#[cfg(feature = "diagnostics")]
extern "system" fn hit_record_built(geometry: usize, record: usize, a3: usize, a4: usize, a5: usize, a6: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize, usize, usize, usize) -> u64 = unsafe { original(HIT_RECORD) };
    let result = original(geometry, record, a3, a4, a5, a6);
    if let Some((t, _)) = TABLE.get()
        && geometry != 0
        && record != 0
    {
        // SAFETY: the geometry and the record the title passed, alive for
        // this call; the material at the geometry's +0, as the function
        // read it.
        unsafe {
            if load::<u32>(record + t.hit_table_at) != 0 {
                let material: usize = load(geometry);
                if let Some(of) = instances(t, material).filter(|of| of.handles != 0) {
                    table_looked(cmac_hle::tableslots::HIT, material, &of);
                }
            }
        }
    }
    result
}

/// In place of `gpupool_record48_rebuild_q(set)`: whether it writes a
/// record is read at entry; then the function, and the record it wrote, by
/// the index it returns (passed back).
extern "system" fn record_rebuilt(set: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize) -> u64 = unsafe { original(RECORD_REBUILD) };
    if !heapfeed::on() {
        return original(set);
    }
    let Some((t, image)) = TABLE.get() else {
        return original(set);
    };
    let r = &t.record_pool;
    // SAFETY: the set the title passed, alive for this call.
    let writes = set != 0 && unsafe { load::<i64>(set + r.rebuild_at) } < 0;
    let result = original(set);
    if writes {
        // SAFETY: the title's global, the pool's descriptor (read only when
        // not 0): its records' base and stride.
        unsafe {
            let pool: usize = global(image + r.pool);
            if pool != 0 {
                let records: usize = load(pool + r.records_at);
                let stride = load::<u32>(pool + r.stride_at) as usize;
                let index = (result & r.index_mask) as usize;
                if records != 0 {
                    heapfeed::written(records + index * stride, r.record, Event::RecordPool);
                }
            }
        }
    }
    result
}

/// In place of `drawpacket_build(item, model, a, b, e)` (the fifth on the
/// stack, passed on there): the function, then the item's 92-byte draw
/// record, which it writes on every path after its write-backs.
extern "system" fn drawpacket_built(item: usize, model: usize, a: u64, b: u64, e: u64) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, u64, u64, u64) -> u64 = unsafe { original(DRAWPACKET_BUILD) };
    if !heapfeed::on() {
        return original(item, model, a, b, e);
    }
    let result = original(item, model, a, b, e);
    if item != 0
        && let Some((t, _)) = TABLE.get()
    {
        // SAFETY: the item the title passed; its caller uses it after the
        // call, so it is alive at the return.
        let record: usize = unsafe { load(item + t.draw_record_at) };
        if record != 0 {
            heapfeed::written(record, t.draw_record, Event::WriteBack);
        }
    }
    result
}

/// The drawpacket item of `entity` for `view` with sub-item 0, as the
/// title's `pass_entity_view_item_find(entity, view, 0)` finds it; 0 if it
/// has none.
///
/// # Safety
/// `entity` is an entity the title's list for the view names, alive while
/// the view's finish job runs, laid out as `t` says.
unsafe fn view_item(t: &HeapEvents, entity: usize, view: u32) -> usize {
    let v = &t.view_items;
    // SAFETY: by the contract: the entity's count of items and their
    // addresses, each item's key read only when the address is not 0.
    unsafe {
        let count = (load::<u32>(entity + v.item_count_at) as usize).min(v.items_most);
        for i in 0..count {
            let item: usize = load(entity + v.items_at + size_of::<u64>() * i);
            if item == 0 {
                continue;
            }
            let key: u32 = load(item + v.item_key_at);
            if key >> v.view_shift == view && (key >> v.sub_shift) & v.sub_mask == 0 {
                return item;
            }
        }
    }
    0
}

/// The key of `object` in the frame's instance map as the finish job forms
/// it, with the pool index `pool` (the object's own, or another for the
/// test below); `None` when the pool has no descriptor (the job would fault
/// there, it does not turn).
///
/// # Safety
/// `object` is 0 or an object the view's list names, laid out as `v` says,
/// in an image at `image`.
unsafe fn instance_key(v: &ViewItems, image: usize, object: usize, pool: usize) -> Option<u32> {
    if object == 0 {
        return Some(0x1FFFF);
    }
    // SAFETY: by the contract: the generation's address as the pool's
    // descriptor gives it.
    unsafe {
        let (index, at) = generation_at(v, image, object, pool)?;
        let generation: u32 = load(at);
        Some(index | (pool as u32 & 0x1F) << 17 | (generation << 5) & 0xFFC0_0000)
    }
}

/// The index of `object` (not 0) in its pool `pool` and the address of the
/// index's generation, as [`instance_key`] reads them; `None` where it has
/// no key.
///
/// # Safety
/// As [`instance_key`]'s.
unsafe fn generation_at(v: &ViewItems, image: usize, object: usize, pool: usize) -> Option<(u32, usize)> {
    // SAFETY: by the contract: the pools' table is the title's, each
    // descriptor's fields read only when it is not 0.
    unsafe {
        let descriptor: usize = global(image + v.pools + size_of::<u64>() * (pool & 0x1F));
        if descriptor == 0 {
            return None;
        }
        let base: usize = load(descriptor);
        let stride = load::<u32>(descriptor + v.pool_stride_at) as usize;
        let generations: usize = load(descriptor + v.pool_generations_at);
        if stride == 0 || generations == 0 || object < base {
            return None;
        }
        let index = ((object - base) / stride) as u32 & 0x1FFFF;
        Some((index, generations + size_of::<u32>() * index as usize))
    }
}

/// The frame's instance map's groups: their count (a power of two) and
/// address; `None` when it has none.
///
/// # Safety
/// The map's globals are the title's, as `v` says, in an image at `image`.
unsafe fn map_groups(v: &ViewItems, image: usize) -> Option<(u32, usize)> {
    // SAFETY: by the contract: the map's two globals.
    unsafe {
        let groups_n = global::<u32>(image + v.map);
        let groups: usize = global(image + v.map + size_of::<u64>());
        (groups_n != 0 && groups != 0 && groups_n.is_power_of_two()).then_some((groups_n, groups))
    }
}

/// The map's hash of `key`: its low 7 bits are the control byte, the bits
/// above the first group probed.
const fn map_hash(key: u32) -> u32 {
    let mut h = key ^ key >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^ h >> 16
}

/// Whether the frame's instance map holds `key`, probed as its inserter
/// probes it (a group with an empty control byte ends the search).
///
/// # Safety
/// The map's globals are the title's, as `v` says, in an image at `image`.
unsafe fn map_holds(v: &ViewItems, image: usize, key: u32) -> bool {
    // SAFETY: by the contract: the map's count and groups, each group read
    // only inside the count.
    unsafe {
        let Some((groups_n, groups)) = map_groups(v, image) else {
            return false;
        };
        let h = map_hash(key);
        let tag = (h & 0x7F) as u8;
        let mut group = (h >> 7) & (groups_n - 1);
        for _ in 0..groups_n {
            let at = groups + v.map_group * group as usize;
            let mut empty = false;
            for i in 0..16 {
                let control: u8 = load(at + i);
                if control == tag && load::<u32>(at + 16 + 8 * i) == key {
                    return true;
                }
                empty |= control == 0x80;
            }
            if empty {
                return false;
            }
            group = (group + 1) & (groups_n - 1);
        }
        false
    }
}

/// The object of entry `i` of the view's `entries` and its pool's index, as
/// the guard reads them; `None` when the entry's entity is passed over (its
/// object is not read).
///
/// # Safety
/// `entries` holds at least `i + 1` entries of the view's list, laid out as
/// `v` says, alive while the view's finish job runs.
unsafe fn entry_object(v: &ViewItems, entries: usize, i: usize) -> Option<(usize, usize)> {
    // SAFETY: by the contract: the entry, its entity and object as the
    // finish job reads them.
    unsafe {
        let entry = entries + v.entry * i;
        let entity: usize = load(entry + v.entry_entity_at);
        if entity != 0 && load::<u8>(entity + v.skip_at) & v.skip_bit != 0 {
            return None;
        }
        let object: usize = load(entry + v.entry_object_at);
        let pool = if object == 0 { 0 } else { load::<u8>(object + v.pool_at) as usize };
        Some((object, pool))
    }
}

/// Whether the map does not hold the object of entry `i`: its object, key
/// and pool when it does not.
///
/// # Safety
/// As [`entry_object`]'s, in an image at `image`.
unsafe fn entry_unheld(v: &ViewItems, image: usize, entries: usize, i: usize) -> Option<(usize, u32, usize)> {
    // SAFETY: by the contract.
    unsafe {
        let (object, pool) = entry_object(v, entries, i)?;
        let key = instance_key(v, image, object, pool)?;
        (!map_holds(v, image, key)).then_some((object, key, pool))
    }
}

/// A hint that the line at `address` is read soon: it reads nothing and
/// never faults, whatever the address.
#[inline(always)]
fn prefetch(address: usize) {
    #[cfg(target_arch = "x86_64")]
    {
        use core::arch::x86_64::{_MM_HINT_T0, _mm_prefetch};
        // SAFETY: a prefetch dereferences nothing.
        unsafe { _mm_prefetch::<_MM_HINT_T0>(address as *const i8) };
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = address;
}

/// How far ahead the prefetching walk asks for each line: an entry's entity
/// and object lines, the object's generation, the map's first group (each
/// stage reads what the stage before it asked for).
const AHEAD_LINES: usize = 8;
const AHEAD_GENERATION: usize = 4;
const AHEAD_GROUP: usize = 2;

/// The first entry of `count` that `unheld` says the map does not hold, as
/// `(0..count).find(unheld)` finds it, but asking for the lines the next
/// entries' probes read before they are probed (sc-memory-09 step 2,
/// `CMAC_AMD_VIEW_GUARD_PREFETCH`). It reads only what the guard reads of
/// those entries (every entry's probe runs, here or after the first unheld
/// one), under the same conditions, and earlier; the answer is the same.
///
/// # Safety
/// `entries` holds `count` entries of the view's list, as for
/// [`entry_unheld`].
unsafe fn find_prefetched(
    v: &ViewItems,
    image: usize,
    entries: usize,
    count: usize,
    unheld: impl Fn(usize) -> bool,
) -> Option<usize> {
    // SAFETY: by the contract: each entry read below is inside `count`, each
    // field read as `entry_object` and `instance_key` read it.
    unsafe {
        let groups = map_groups(v, image);
        for i in 0..count {
            if i + AHEAD_LINES < count {
                let entry = entries + v.entry * (i + AHEAD_LINES);
                let entity: usize = load(entry + v.entry_entity_at);
                if entity != 0 {
                    prefetch(entity + v.skip_at);
                }
                let object: usize = load(entry + v.entry_object_at);
                if object != 0 {
                    prefetch(object + v.pool_at);
                }
            }
            if i + AHEAD_GENERATION < count
                && let Some((object, pool)) = entry_object(v, entries, i + AHEAD_GENERATION)
                && object != 0
                && let Some((_, at)) = generation_at(v, image, object, pool)
            {
                prefetch(at);
            }
            if let Some((groups_n, groups)) = groups
                && i + AHEAD_GROUP < count
                && let Some((object, pool)) = entry_object(v, entries, i + AHEAD_GROUP)
                && let Some(key) = instance_key(v, image, object, pool)
            {
                prefetch(groups + v.map_group * ((map_hash(key) >> 7) & (groups_n - 1)) as usize);
            }
            if unheld(i) {
                return Some(i);
            }
        }
        None
    }
}

/// How often the finish job was spared an object its map does not hold.
static UNHELD: AtomicU64 = AtomicU64::new(0);

/// Calls the finish job `original` for `vis`, but first asks the frame's
/// instance map for every object of the view's list as the job will: the
/// job's own probe has no end, so one object the map does not hold keeps it
/// turning and the frame never begins (the stall reporter's "no frame
/// begun", then the title's watchdog). Such entries are left out of the
/// list the job reads (a list of our own, the title's put back at the
/// return), so their objects are not drawn in this view this frame, and
/// each case is told with what the map and the object say. Costs a hash
/// probe per entry; the list is untouched when every object is held.
///
/// # Safety
/// `vis` is the view the title passed to its finish job, at the job's entry.
unsafe fn without_unheld(vis: usize, original: extern "system" fn(usize) -> u64) -> u64 {
    let Some(&(ref t, image)) = TABLE.get() else {
        return original(vis);
    };
    let v = &t.view_items;
    if vis == 0 || v.map == 0 {
        return original(vis);
    }
    // SAFETY: the view the title passed and its list, which only its job
    // reads while it runs; each entry, object and entity as the job reads
    // them; the list's globals written back before the return.
    unsafe {
        let view = load::<i32>(vis + v.view_at);
        if view < 0 {
            return original(vis);
        }
        let list = image + v.lists + v.list_stride * view as usize;
        let count = global::<u32>(list + v.count_at) as usize;
        let entries: usize = global(list + v.entries_at);
        if entries == 0 || count == 0 || count > WALK_GUARD {
            return original(vis);
        }
        let unheld = |i: usize| entry_unheld(v, image, entries, i);
        // sc-memory-09: the find walk timed and counted under the AMD W0
        // counters, prefetching under its AMD switch; else today's walk.
        let since = cache_async::view_guard_timer();
        let prefetch = cache_async::view_guard_prefetch();
        let found = {
            let _zone = if since.is_some() { cmac_tracy::zone!("view finish guard", "{count}") } else { cmac_tracy::Zone::off() };
            if prefetch {
                find_prefetched(v, image, entries, count, |i| unheld(i).is_some())
            } else {
                (0..count).find(|&i| unheld(i).is_some())
            }
        };
        let found_at = since.map(|_| Instant::now());
        let Some(first) = found else {
            if let Some(at) = found_at {
                cache_async::note_view_guard(since, at, count, 0, prefetch);
            }
            return original(vis);
        };
        // Eight-byte words, as aligned as the title's entries.
        let words = v.entry / size_of::<u64>();
        let mut kept: Vec<u64> = Vec::with_capacity(count * words);
        let mut left = 0;
        for i in 0..count {
            let entry = entries + v.entry * i;
            if i >= first
                && let Some((object, key, pool)) = unheld(i)
            {
                left += 1;
                let n = UNHELD.fetch_add(1, Ordering::Relaxed);
                if n < 32 || n.is_power_of_two() {
                    let entity: usize = load(entry + v.entry_entity_at);
                    // The test of the bulk inserter, which takes the pool's
                    // index from a 4-bit field: does the map hold the object
                    // under the index's low four bits?
                    let low = instance_key(v, image, object, pool & 0xF).is_some_and(|k| map_holds(v, image, k));
                    tracing::warn!(
                        "view finish: the frame's instance map does not hold the object of entry {i} of view \
                         {view}'s {count} (object {object:#x}, pool {pool}, key {key:#010x}, entity \
                         {entity:#x}, has an item: {}); held under pool {}: {low}; map {} groups, {} entries; \
                         left out so the finish job does not turn for ever (case {})",
                        view_item(t, entity, view as u32) != 0,
                        pool & 0xF,
                        global::<u32>(image + v.map),
                        global::<u32>(image + v.map + 4),
                        n + 1,
                    );
                }
                continue;
            }
            kept.extend_from_slice(std::slice::from_raw_parts(entry as *const u64, words));
        }
        if let Some(at) = found_at {
            cache_async::note_view_guard(since, at, count, left, prefetch);
        }
        let entries_at = (list + v.entries_at) as *mut usize;
        let count_at = (list + v.count_at) as *mut u32;
        entries_at.write_volatile(kept.as_ptr() as usize);
        count_at.write_volatile((count - left) as u32);
        let result = original(vis);
        entries_at.write_volatile(entries);
        count_at.write_volatile(count as u32);
        result
    }
}

/// In place of `frameheap_view_finish_fill_items(vis)`: the function, then
/// the per-LOD instance lists of the items it filled, final now: the items
/// of the view's CPU-path entities, each list whole (as many entries as the
/// item's draw record says; the function fills a part).
extern "system" fn view_finished(vis: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize) -> u64 = unsafe { original(VIEW_FINISH) };
    // SAFETY: the view the title passed, at the entry of its finish job.
    let result = unsafe { without_unheld(vis, original) };
    if !heapfeed::on() {
        return result;
    }
    let Some((t, image)) = TABLE.get() else {
        return result;
    };
    if vis == 0 {
        return result;
    }
    let v = &t.view_items;
    // SAFETY: the view the title passed, alive at the return (its finish
    // job goes on with it); the view's list of CPU-path instances, which the
    // function has just walked and no other thread changes while the view's
    // job runs; each entity and item as the function read them.
    unsafe {
        let view = load::<i32>(vis + v.view_at);
        if view < 0 {
            return result;
        }
        let list = image + v.lists + v.list_stride * view as usize;
        let count = global::<u32>(list + v.count_at) as usize;
        let entries: usize = global(list + v.entries_at);
        if entries == 0 {
            return result;
        }
        // Consecutive entries of one entity are the rule: its item is told
        // once.
        let (mut last, mut told) = (0, 0);
        for i in 0..count.min(WALK_GUARD) {
            let entity: usize = load(entries + v.entry * i + v.entry_entity_at);
            if entity == 0 || entity == last || load::<u8>(entity + v.skip_at) & v.skip_bit != 0 {
                continue;
            }
            last = entity;
            let item = view_item(t, entity, view as u32);
            if item == 0 || item == told {
                continue;
            }
            told = item;
            let record: usize = load(item + t.draw_record_at);
            if record == 0 {
                continue;
            }
            let bytes = load::<u32>(record + v.record_count_at) as usize * v.list_entry;
            for lod in 0..v.lods {
                let lod_list: usize = load(item + v.lod_lists_at + size_of::<u64>() * lod);
                if lod_list != 0 && bytes != 0 {
                    heapfeed::written(lod_list, bytes, Event::InstanceLists);
                }
            }
        }
        if count > WALK_GUARD {
            seen(WALK_STOPPED, 1);
        }
    }
    result
}

/// Detours the title's statements that a range of its graphics heap is
/// written, in the image at `base`, if it is a build we have them for, and
/// tells the feed when all are in (`cmac_gpu::heapfeed::hooked`):
/// without all of them the heap is not fed (its buffers have host copies
/// of their own). Call before the title runs.
pub fn heap_events(blake3_hex: &str, base: usize) {
    let Some(events) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.heap_events) else {
        tracing::warn!("hook: none for this build (heap events); the graphics heap is not fed");
        return;
    };
    let _ = TABLE.set((events, base));
    // (Read here, before the title's threads.)
    let skip_retired = skip_retired();
    tracing::info!(
        skip_retired,
        "heap events: a retired page's second send left out (CMAC_TRANSIENT_SKIP_RETIRED; on unless 0)"
    );
    let e = &events;
    // The enqueues and the discard first, which take what the kicks note
    // and mark; the flip before the write-back, whose marks it takes. Until
    // the feed is told the hooks are in, each placed hook only calls the
    // function.
    let detours: [(&str, &Function, usize, usize); 17] = [
        ("frame_gpuqueue_enqueue_lists", &e.enqueue_lists, enqueueing_lists as *const () as usize, ENQUEUE_LISTS),
        ("frame_gpuqueue_enqueue_batch", &e.enqueue_batch, enqueueing_batch as *const () as usize, ENQUEUE_BATCH),
        (
            "frame_gpuqueue_discard_batch_items_q",
            &e.discard_batch,
            discarding as *const () as usize,
            DISCARD_BATCH,
        ),
        ("gctx_kick_q", &e.kick, kicking as *const () as usize, KICK),
        ("gctx_end_phase_submit", &e.end_phase_submit, phase_submitting as *const () as usize, END_PHASE_SUBMIT),
        ("cctx_kick_async_q", &e.kick_async, kicking_async as *const () as usize, KICK_ASYNC),
        ("frameheap_flip", &e.flip, flipping as *const () as usize, FLIP),
        ("xmem_cache_writeback_range", &e.writeback, written_back as *const () as usize, WRITEBACK),
        ("gbuf_material_cb_instances_create_q", &e.material_create, material_created as *const () as usize, MATERIAL_CREATE),
        ("gbuf_material_set_cb_param_q", &e.material_set_param, material_param_set as *const () as usize, MATERIAL_SET_PARAM),
        (
            "gbuf_material_copy_param_q",
            &e.material_copy_param,
            material_param_copied as *const () as usize,
            MATERIAL_COPY_PARAM,
        ),
        (
            "gbuf_material_set_texture_index_q",
            &e.material_set_texture,
            material_texture_set as *const () as usize,
            MATERIAL_SET_TEXTURE,
        ),
        (
            "gbuf_material_rebuild_texture_indices_q",
            &e.material_rebuild_textures,
            material_textures_rebuilt as *const () as usize,
            MATERIAL_REBUILD_TEXTURES,
        ),
        ("gbuf_material_bind_instances_q", &e.material_bind, material_binding as *const () as usize, MATERIAL_BIND),
        ("gpupool_record48_rebuild_q", &e.record_rebuild, record_rebuilt as *const () as usize, RECORD_REBUILD),
        ("drawpacket_build", &e.drawpacket_build, drawpacket_built as *const () as usize, DRAWPACKET_BUILD),
        ("frameheap_view_finish_fill_items", &e.view_finish, view_finished as *const () as usize, VIEW_FINISH),
    ];
    for (name, f, hook, row) in detours {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, &ORIGINALS[row]) } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (heap events)", f.rva),
            Err(e) => {
                tracing::warn!(
                    "hook: {name} at title+{:#x} not placed: {e}; the hooks after it are not placed and the \
                     graphics heap is not fed (heap events)",
                    f.rva
                );
                return;
            }
        }
    }
    // Diagnostics: the hit records' builder, for the slots their material
    // tables name (`cmac_gpu` `tableslots`). Nothing rests on it.
    #[cfg(feature = "diagnostics")]
    {
        let f = &e.hit_record;
        // SAFETY: as above.
        match unsafe {
            cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hit_record_built as *const () as usize, &ORIGINALS[HIT_RECORD])
        } {
            Ok(()) => tracing::debug!("hook: the hit records' builder at title+{:#x} (material tables' slots)", f.rva),
            Err(e) => tracing::debug!("hook: the hit records' builder at title+{:#x} not placed: {e}", f.rva),
        }
    }
    heapfeed::hooked();
    tracing::debug!("hook: heap events: all 17 hooks in; the title's statements that a range of the graphics heap is written are heard");
    // (2026-12-12: whether its cache write-backs run, [`skips_write_backs`].)
    if skips_write_backs() {
        tracing::info!("hook: the title's cache write-backs are skipped, the ranges still heard (CMAC_CLWB_SKIP)");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CARD_RANGES, Event, FREED, FREED_KEEP, Freed, PageMark, Pool, push_card_range, release_bytes, retire_page,
        skip_retired_asked, walk_stopped,
    };
    use std::sync::atomic::Ordering;

    /// sc-barriers-23 off (the default, and every card but AMD's): each
    /// enqueue gets a new list and the thread keeps nothing, as before.
    #[test]
    fn freed_list_off_is_new_each_time() {
        FREED.set(Vec::new());
        {
            let mut freed = Freed::new(false);
            assert_eq!(freed.list.capacity(), 0);
            freed.list.extend([1, 2, 3]);
        }
        assert_eq!(FREED.take().capacity(), 0, "off: nothing kept on the thread");
        let freed = Freed::new(false);
        assert!(freed.list.is_empty());
        assert_eq!(freed.list.capacity(), 0);
    }

    /// The switch the list rides is off on every card but AMD's.
    #[test]
    fn freed_list_switch_is_off_on_other_cards() {
        assert!(!cmac_gpu::amd_speed::on_for(true, false));
        assert!(!cmac_gpu::amd_speed::on_for(false, true));
    }

    /// On: the list comes back empty with its room, a nested enqueue gets
    /// its own, and an outsized one is let go.
    #[test]
    fn freed_list_on_is_reused_empty() {
        FREED.set(Vec::new());
        {
            let mut freed = Freed::new(true);
            freed.list.extend(0..10);
        }
        {
            let mut outer = Freed::new(true);
            assert!(outer.list.is_empty());
            assert!(outer.list.capacity() >= 10);
            let at = outer.list.as_ptr();
            {
                let inner = Freed::new(true);
                assert_eq!(inner.list.capacity(), 0, "nested: a list of its own");
            }
            outer.list.push(7);
            assert_eq!(outer.list.as_ptr(), at, "no new allocation");
        }
        {
            let mut freed = Freed::new(true);
            freed.list.extend(0..=FREED_KEEP);
        }
        assert!(FREED.take().capacity() <= FREED_KEEP);
    }

    fn check_retired_page(value: Option<&str>, previous: usize, expected: usize) {
        let (memory, page) = (0x1000, 0x400);
        let pool = Pool { base: memory, page, marks: Box::new([PageMark::default()]) };
        let mark = pool.mark(memory).unwrap();
        mark.cursor.store(previous, Ordering::Release);
        let bytes = if previous == 0 { page } else { previous - memory };
        let mut sent = None;
        retire_page(Some(mark), memory, bytes, skip_retired_asked(value), |at, len, event| {
            assert!(matches!(event, Event::TransientRetired));
            assert_eq!(mark.cursor.load(Ordering::Acquire), previous);
            sent = Some((at, len));
        });
        assert_eq!(sent, Some((memory, bytes)));
        assert_eq!(release_bytes(Some(&pool), memory, page), expected);
        assert_eq!(mark.cursor.load(Ordering::Acquire), 0);
        // The next lifetime has no mark and must send the whole page.
        assert_eq!(release_bytes(Some(&pool), memory, page), page);
    }

    #[test]
    fn stale_keep_cannot_retire_a_reused_page_at_the_same_cursor() {
        let (memory, page, cursor) = (0x1000, 0x400, 0x1100);
        let pool = Pool { base: memory, page, marks: Box::new([PageMark::default()]) };
        let mark = pool.mark(memory).unwrap();
        // Context A keeps the page, then releases it without replacing its note.
        mark.cursor.store(cursor, Ordering::Release);
        let stale = pool.kept_page(memory, cursor).unwrap();
        assert_eq!(release_bytes(Some(&pool), memory, page), cursor - memory);

        // B kicks at the identical cursor. Reusing A's context address
        // recovers its stale note, which must neither send nor mark B's bytes.
        mark.cursor.store(cursor, Ordering::Release);
        pool.retire_kept(stale, true, |_, _, _| panic!("stale keep sent another context's bytes"));
        assert_eq!(release_bytes(Some(&pool), memory, page), cursor - memory);
    }

    #[test]
    fn kept_publication_respects_a_kick_or_reuse_during_the_send() {
        let (memory, page, cursor) = (0x1000, 0x400, 0x1200);
        let pool = Pool { base: memory, page, marks: Box::new([PageMark::default()]) };
        let mark = pool.mark(memory).unwrap();
        for reuse in [false, true] {
            mark.cursor.store(cursor, Ordering::Release);
            let kept = pool.kept_page(memory, cursor).unwrap();
            let next = if reuse { cursor } else { cursor - 64 };
            pool.retire_kept(kept, true, |at, len, _| {
                assert_eq!((at, len), (memory, cursor - memory));
                if reuse {
                    mark.release();
                }
                mark.cursor.store(next, Ordering::Release);
            });
            assert_eq!(mark.cursor.load(Ordering::Acquire), next);
            let current = pool.kept_page(memory, next).unwrap();
            pool.retire_kept(current, true, |_, _, _| {});
            assert_eq!(release_bytes(Some(&pool), memory, page), 0);
        }
    }

    #[test]
    fn stopped_walk_forgets_all_marks_and_kept_generations() {
        let pool = Pool { base: 0x1000, page: 0x400, marks: Box::new([PageMark::default(), PageMark::default()]) };
        for (i, mark) in pool.marks.iter().enumerate() {
            mark.cursor.store(pool.base + i * pool.page, Ordering::Release);
        }
        walk_stopped(Some(&pool));
        for mark in &pool.marks {
            assert_eq!(mark.cursor.load(Ordering::Acquire), 0);
            assert_eq!(mark.generation(), 1);
        }
    }

    #[test]
    fn retired_pages_are_resent_with_the_switch_off() {
        for value in [Some("0"), Some(" off "), Some("No")] {
            check_retired_page(value, 0, 0x400);
            check_retired_page(value, 0x1100, 0x100);
        }
    }

    #[test]
    fn retired_pages_skip_only_the_redundant_release_by_default() {
        check_retired_page(None, 0, 0);
        check_retired_page(Some("1"), 0, 0);
        check_retired_page(Some(" 1 "), 0x1100, 0);
        let mut sent = false;
        retire_page(None, 0x1000, 0x400, true, |_, _, _| sent = true);
        assert!(sent);
        assert_eq!(release_bytes(None, 0x1000, 0x400), 0x400);
    }

    const INPUTS: [(usize, usize); 5] = [
        (0x1000, 0x100),
        (0, 0x200),
        (0x2000, 0),
        (0x3000, 0x80),
        (0x4000, 0x40),
    ];

    #[test]
    fn card_ranges_filter_null_entries_and_reuse_capacity() {
        CARD_RANGES.with(|scratch| {
            let mut scratch = scratch.borrow_mut();
            for _ in 0..2 {
                scratch.clear();
                for (buffer, size) in INPUTS {
                    push_card_range(&mut scratch, buffer, size);
                }
                assert_eq!(
                    scratch.as_slice(),
                    &[(0x1000, 0x1100), (0x3000, 0x3080), (0x4000, 0x4040)]
                );
            }

            let capacity = scratch.capacity();
            for _ in 0..10_000 {
                scratch.clear();
                for (buffer, size) in INPUTS {
                    push_card_range(&mut scratch, buffer, size);
                }
            }
            assert_eq!(
                scratch.capacity(),
                capacity,
                "repeated frame flips must not grow the scratch vector"
            );
        });
    }

    #[test]
    #[ignore = "manual release A/B benchmark"]
    fn benchmark_card_range_scratch_reuse() {
        use std::hint::black_box;
        use std::time::Instant;

        const FRAMES: usize = 1_000_000;

        let started = Instant::now();
        let mut fresh_total = 0usize;
        for _ in 0..FRAMES {
            let mut fresh = Vec::with_capacity(3);
            for (buffer, size) in INPUTS {
                push_card_range(&mut fresh, black_box(buffer), black_box(size));
            }
            fresh_total += black_box(fresh).len();
        }
        let fresh_ms = started.elapsed().as_secs_f64() * 1000.0;

        let started = Instant::now();
        let mut reused_total = 0usize;
        for _ in 0..FRAMES {
            CARD_RANGES.with(|scratch| {
                let mut scratch = scratch.borrow_mut();
                scratch.clear();
                for (buffer, size) in INPUTS {
                    push_card_range(&mut scratch, black_box(buffer), black_box(size));
                }
                reused_total += black_box(&scratch).len();
            });
        }
        let reused_ms = started.elapsed().as_secs_f64() * 1000.0;

        assert_eq!(fresh_total, reused_total);
        assert_eq!(reused_total, FRAMES * 3);
        println!(
            "card-range scratch A/B ({FRAMES} flips): fresh Vec = {fresh_ms:.2} ms; reused Vec = {reused_ms:.2} ms"
        );
    }
}

/// sc-memory-09: the prefetching find walk finds what today's walk finds.
#[cfg(test)]
mod view_guard_tests {
    use super::{ViewItems, entry_unheld, find_prefetched, instance_key, map_hash, map_holds};

    /// A view's list, its objects' pool and the frame's instance map, laid
    /// out in memory of ours as `ViewItems` says.
    struct Fake {
        v: ViewItems,
        image: Vec<u64>,
        _descriptor: Vec<u64>,
        objects: Vec<u64>,
        _generations: Vec<u32>,
        entities: Vec<u64>,
        map: Vec<u64>,
        entries: Vec<u64>,
    }

    const POOL: usize = 3;
    const GROUPS: usize = 4;
    const GROUP_WORDS: usize = 18;

    impl Fake {
        fn new(count: usize) -> Self {
            let v = ViewItems {
                view_at: 0,
                lists: 0,
                list_stride: 0,
                count_at: 0,
                entries_at: 0,
                entry: 16,
                entry_entity_at: 0,
                skip_at: 0,
                skip_bit: 1,
                item_count_at: 0,
                items_at: 0,
                items_most: 0,
                item_key_at: 0,
                view_shift: 0,
                sub_shift: 0,
                sub_mask: 0,
                lod_lists_at: 0,
                lods: 0,
                list_entry: 0,
                record_count_at: 0,
                map: 0x200,
                map_group: 8 * GROUP_WORDS,
                entry_object_at: 8,
                pool_at: 0,
                pools: 0x100,
                pool_stride_at: 8,
                pool_generations_at: 16,
            };
            let mut objects = vec![0u64; 8 * count];
            for o in objects.chunks_mut(8) {
                o[0] = POOL as u64;
            }
            let generations: Vec<u32> = (0..count as u32).map(|i| i.wrapping_mul(0x9E37_79B9)).collect();
            let descriptor = vec![objects.as_ptr() as u64, 64, generations.as_ptr() as u64];
            let mut image = vec![0u64; 0x300 / 8];
            image[0x100 / 8 + POOL] = descriptor.as_ptr() as u64;
            let mut map = vec![0u64; GROUPS * GROUP_WORDS];
            for g in map.chunks_mut(GROUP_WORDS) {
                g[0] = 0x8080_8080_8080_8080;
                g[1] = 0x8080_8080_8080_8080;
            }
            image[0x200 / 8] = GROUPS as u64;
            image[0x208 / 8] = map.as_ptr() as u64;
            let entities = vec![0u64; count];
            let mut entries = vec![0u64; 2 * count];
            for i in 0..count {
                entries[2 * i] = entities.as_ptr() as u64 + 8 * i as u64;
                entries[2 * i + 1] = objects.as_ptr() as u64 + 64 * i as u64;
            }
            Self { v, image, _descriptor: descriptor, objects, _generations: generations, entities, map, entries }
        }

        fn image(&self) -> usize {
            self.image.as_ptr() as usize
        }

        fn key(&self, i: usize) -> u32 {
            let object = self.entries[2 * i + 1] as usize;
            // SAFETY: our own memory, laid out as `v` says.
            unsafe { instance_key(&self.v, self.image(), object, if object == 0 { 0 } else { POOL }) }.unwrap()
        }

        fn insert(&mut self, key: u32) {
            let h = map_hash(key);
            let mut group = (h >> 7) as usize & (GROUPS - 1);
            loop {
                let base = group * GROUP_WORDS;
                let control = self.map[base..base + 2].as_mut_ptr().cast::<u8>();
                for slot in 0..16 {
                    // SAFETY: inside the group's 16 control bytes.
                    unsafe {
                        if *control.add(slot) == 0x80 {
                            *control.add(slot) = (h & 0x7F) as u8;
                            self.map[base + 2 + slot] = u64::from(key);
                            return;
                        }
                    }
                }
                group = (group + 1) & (GROUPS - 1);
            }
        }

        fn finds(&self, count: usize) -> (Option<usize>, Option<usize>) {
            let (v, image, entries) = (&self.v, self.image(), self.entries.as_ptr() as usize);
            // SAFETY: our own memory, `count` entries of it.
            unsafe {
                let today = (0..count).find(|&i| entry_unheld(v, image, entries, i).is_some());
                let prefetched = find_prefetched(v, image, entries, count, |i| entry_unheld(v, image, entries, i).is_some());
                (today, prefetched)
            }
        }
    }

    #[test]
    fn prefetching_walk_finds_what_todays_walk_finds() {
        const N: usize = 24;
        // Each case: entries left out of the map, entities passed over,
        // entries without an object.
        let cases: [(&[usize], &[usize], &[usize]); 7] = [
            (&[], &[], &[]),
            (&[0], &[], &[]),
            (&[N - 1], &[], &[]),
            (&[5, 17], &[], &[3]),
            (&[2, 9], &[2], &[]),
            (&[9], &[2, 9], &[11]),
            (&[1, 2, 3, 20], &[1], &[7]),
        ];
        for (missing, skipped, empty) in cases {
            let mut f = Fake::new(N);
            for &i in empty {
                f.entries[2 * i + 1] = 0;
            }
            for &i in skipped {
                f.entities[i] = 1;
            }
            let keys: Vec<u32> = (0..N).map(|i| f.key(i)).collect();
            for (i, &key) in keys.iter().enumerate() {
                if !missing.contains(&i) {
                    f.insert(key);
                }
            }
            let expected = missing.iter().copied().find(|i| !skipped.contains(i));
            for count in 0..=N {
                let (today, prefetched) = f.finds(count);
                assert_eq!(today, prefetched, "case {missing:?} {skipped:?} {empty:?}, {count} entries");
                assert_eq!(today, expected.filter(|&i| i < count), "case {missing:?} {skipped:?} {empty:?}, {count} entries");
            }
            // Every held key is still found as the map's inserter finds it.
            for (i, &key) in keys.iter().enumerate() {
                if !missing.contains(&i) && !empty.contains(&i) {
                    // SAFETY: our own memory.
                    assert!(unsafe { map_holds(&f.v, f.image(), key) });
                }
            }
            assert_eq!(f.objects.len(), 8 * N);
        }
    }

    #[test]
    fn map_hash_is_the_inserters() {
        // The murmur finaliser the map's inserter uses, as the guard had it inline.
        let inline = |key: u32| {
            let mut h = key ^ key >> 16;
            h = h.wrapping_mul(0x85EB_CA6B);
            h ^= h >> 13;
            h = h.wrapping_mul(0xC2B2_AE35);
            h ^= h >> 16;
            h
        };
        for key in [0, 1, 0x1FFFF, 0x0006_0005, 0xDEAD_BEEF, u32::MAX] {
            assert_eq!(map_hash(key), inline(key));
        }
    }
}
