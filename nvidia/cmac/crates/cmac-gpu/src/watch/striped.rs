//! The write watch with its locks striped by address (`CMAC_WATCH_STRIPED=1`;
//! the parent module, `crate::watch`, is the watch as it was and stays the
//! default until this one has had a run with the title).
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) 7bb2154 and a89d025, by
//! skuza, its port of MiniXS (Androtim/MiniXS, GPL-3.0-or-later) e7a8ae4 and
//! b33d725 (its #482 and #501, by Androtim), which ported CaullenOmdahl/Boxon
//! 19db553; ported here 2026-12-10. What it changes against the parent:
//!
//! - **The journal** is 64 journals by 64 MiB address stripe, each under its
//!   own lock, with the asking counter an atomic and the asked-ahead ranges
//!   under a lock of their own. A kernel asking and the noting of its answer
//!   hold only the stripes they touch, so refreshes of memory apart no longer
//!   wait for each other.
//! - **The guards** are under a read-write lock, with 64 stripes of 1 MiB of
//!   blocks beside it. Blocks clean under the guards are published in a
//!   lock-free bitmap, so a refresh of clean view memory takes no lock. A
//!   write fault on a block with no alias gives its write access back with
//!   the guards' lock released, under its stripe alone; dirty blocks are made
//!   read-only again the same way.
//! - **4 KiB dirty tracking** (`CMAC_DIRTY_4K`, on): for write-watched memory
//!   the kernel's answer is kept per 4 KiB page, and a refresh copies only
//!   those of a 64 KiB page (`crate::shadow`).
//! - **Chunk marks** (`CMAC_COLD_SKIP`, on): each journal keeps a mark per
//!   2 MiB chunk that moves with every write noted there, so a refresh passes
//!   over chunks with no write since it last walked them
//!   (`crate::shadow::cold_skip`).
//! - **Waits bounded** (MiniXS #501, vodka a89d025): the two waits that spun
//!   (an opening in flight off the lock, a journal note in flight) spin 64
//!   times, yield 192 times, then sleep 50 us a turn.
//!
//! Vodka's file is taken and not MiniXS's: it stands on the same upstream
//! state as the parent (#1587), and it numbers each kernel asking under its
//! stripe lock, where MiniXS numbers a whole asking ahead before its kernel
//! calls, so that a page another thread asked about and took in between could
//! be noted with the older number and its write missed.
//!
//! What is the parent's and is used from there, unchanged: the spans that
//! keep reads in place and changes of mapping apart, the counters, the
//! diagnostics' call table, and the helpers that ask Windows about memory.
//! What is this tree's and was carried over: the journal's pruning (cmac PR
//! #3896), upstream #5414's look at what a run to guard holds under Wine, and
//! upstream #5646's `writes_into` and `asked_any`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

// The parent's, shared by both watches (2026-12-10).
#[cfg(feature = "diagnostics")]
use super::{FAULTED, OBSERVED, calls, slow};
use super::{
    AHEAD_GAP, AHEAD_MAX, ALIASES, BLOCK, KERNEL_PAGE, LOCK_WAITS, MANY_VIEWS, PAGE, Piece, SPANS, hot, is_view,
    open_blocks, pieces, set_block, uncommitted_end, writable,
};

const FOUND_RETAIN: usize = 16_384;
const FOUND_MAX: usize = AHEAD_MAX * (PAGE / KERNEL_PAGE);
const FOUND_STALE_ASKS: u32 = 256;

/// Per-block (64 KiB) epoch table (or `CMAC_EPOCH_SHIFT` up to 30).
/// Incremented for only the block(s) touched whenever a guarded block is
/// opened, remapped, written through a journal update, or aliased.
///
/// Ours (2026-12-10): the counters start at 0 and are read as one more, where
/// vodka's start at 1. The answers are the same, and a table of a million
/// ones is 8 MiB of the executable's data where zeros cost nothing until a
/// page of them is touched.
const REGION_BUCKETS: usize = 1 << 20; // 64 GiB of 64 KiB blocks before two share a bucket
static REGION_EPOCHS: [AtomicU64; REGION_BUCKETS] =
    [const { AtomicU64::new(0) }; REGION_BUCKETS];

#[inline]
fn region_shift() -> usize {
    static SHIFT: OnceLock<usize> = OnceLock::new();
    *SHIFT.get_or_init(|| {
        std::env::var("CMAC_EPOCH_SHIFT")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .map_or(16, |s| s.clamp(16, 30))
    })
}

#[inline]
fn bump_region_epochs(start: usize, end: usize) {
    if start >= end {
        return;
    }
    let shift = region_shift();
    let first = start >> shift;
    let last = (end - 1) >> shift;
    let count = last - first + 1;
    if count >= REGION_BUCKETS {
        for slot in &REGION_EPOCHS {
            slot.fetch_add(1, Ordering::Release);
        }
    } else {
        for r in first..=last {
            REGION_EPOCHS[r & (REGION_BUCKETS - 1)].fetch_add(1, Ordering::Release);
        }
    }
}

/// Hash of the per-block write/remap epochs across `[start, end)`.
#[inline]
pub(crate) fn region_epoch(start: usize, end: usize) -> u64 {
    if start >= end {
        return 0;
    }
    let shift = region_shift();
    let first = start >> shift;
    let last = (end - 1) >> shift;
    let count = last - first + 1;
    let mut hash = 0u64;
    if count >= REGION_BUCKETS {
        for slot in &REGION_EPOCHS {
            hash = hash
                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                .wrapping_add(slot.load(Ordering::Acquire).wrapping_add(1));
        }
    } else {
        for r in first..=last {
            hash = hash
                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                .wrapping_add(REGION_EPOCHS[r & (REGION_BUCKETS - 1)].load(Ordering::Acquire).wrapping_add(1));
        }
    }
    hash
}

/// Monotonic asking counter; 0 means "never".
static ASKED: AtomicU64 = AtomicU64::new(0);

/// Serializes `GetWriteWatch(WRITE_WATCH_FLAG_RESET)` with recording its
/// cleared pages into [`JOURNALS`] so concurrent askers cannot miss a reset,
/// striped by 64 MiB address stripe so disjoint allocations run in parallel.
const WW_STRIPE_SHIFT: usize = 26;
const WW_SHARDS: usize = 64;
const JOURNAL_PAGE_STRIPE_SHIFT: usize = WW_STRIPE_SHIFT - 16; // 1024 * 64 KiB = 64 MiB
const JOURNAL_SHARDS: usize = WW_SHARDS;
static WRITE_WATCH_LOCKS: [Mutex<()>; WW_SHARDS] = [const { Mutex::new(()) }; WW_SHARDS];
static JOURNALS: [RwLock<crate::shadow::cold_skip::Written>; JOURNAL_SHARDS] =
    [const { RwLock::new(crate::shadow::cold_skip::Written::new()) }; JOURNAL_SHARDS];
/// With `CMAC_DIRTY_4K`: `(last_ask, prev_ask, mask_4k)` per 64 KiB page for
/// writes reported by `GetWriteWatch`, sharded identically to [`JOURNALS`].
static SUB_JOURNALS: [RwLock<BTreeMap<usize, (u64, u64, u16)>>; JOURNAL_SHARDS] =
    [const { RwLock::new(BTreeMap::new()) }; JOURNAL_SHARDS];
/// In-flight guarded write notes between `guard()` releasing `GUARDS` and
/// `journal_record_and_read_marked()` updating `JOURNALS`, per journal shard.
static PENDING_JOURNAL_NOTES: [AtomicUsize; JOURNAL_SHARDS] =
    [const { AtomicUsize::new(0) }; JOURNAL_SHARDS];

/// Whether refreshes of stale write-watched pages copy only the 4 KiB sub-pages
/// reported by `GetWriteWatch` (`CMAC_DIRTY_4K=0` disables; on by default).
pub(crate) fn dirty4k() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !matches!(std::env::var("CMAC_DIRTY_4K").as_deref(), Ok("0")))
}

/// Returns `(page, last_ask, prev_ask, mask_4k)` entries in page order for
/// `[start, end)` when `CMAC_DIRTY_4K` is enabled.
pub(crate) fn subpages(start: usize, end: usize) -> Vec<(usize, u64, u64, u16)> {
    if !dirty4k() || start >= end {
        return Vec::new();
    }
    let (first, last) = (start / PAGE, end.div_ceil(PAGE));
    let s0 = first >> JOURNAL_PAGE_STRIPE_SHIFT;
    let s1 = (last - 1) >> JOURNAL_PAGE_STRIPE_SHIFT;
    if s0 == s1 {
        let sub = SUB_JOURNALS[journal_shard(first)]
            .read()
            .unwrap_or_else(|e| e.into_inner());
        return sub
            .range(first..last)
            .map(|(&p, &(a, b, m))| (p, a, b, m))
            .collect();
    }
    let mut out = Vec::new();
    for stripe in s0..=s1 {
        let lo = first.max(stripe << JOURNAL_PAGE_STRIPE_SHIFT);
        let hi = last.min((stripe + 1) << JOURNAL_PAGE_STRIPE_SHIFT);
        let sub = SUB_JOURNALS[stripe & (JOURNAL_SHARDS - 1)]
            .read()
            .unwrap_or_else(|e| e.into_inner());
        out.extend(sub.range(lo..hi).map(|(&p, &(a, b, m))| (p, a, b, m)));
    }
    out
}

#[inline]
fn journal_shard(page: usize) -> usize {
    (page >> JOURNAL_PAGE_STRIPE_SHIFT) & (JOURNAL_SHARDS - 1)
}

fn journal_shard_read(shard: usize) -> std::sync::RwLockReadGuard<'static, crate::shadow::cold_skip::Written> {
    let lock = &JOURNALS[shard];
    let g = match lock.try_read() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            let started = std::time::Instant::now();
            let _noted = crate::stall::doing(crate::stall::Doing::JournalLock, shard as u64);
            let g = lock.read().unwrap_or_else(|e| e.into_inner());
            let us = started.elapsed().as_micros() as u64;
            LOCK_WAITS[1].fetch_add(us, Ordering::Relaxed);
            if us >= 100 {
                LOCK_WAITS[3].fetch_add(1, Ordering::Relaxed);
            }
            g
        }
    };
    crate::stall::took(1);
    g
}

fn journal_shard_write(shard: usize) -> std::sync::RwLockWriteGuard<'static, crate::shadow::cold_skip::Written> {
    let lock = &JOURNALS[shard];
    let g = match lock.try_write() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            let started = std::time::Instant::now();
            let _noted = crate::stall::doing(crate::stall::Doing::JournalLock, shard as u64);
            let g = lock.write().unwrap_or_else(|e| e.into_inner());
            let us = started.elapsed().as_micros() as u64;
            LOCK_WAITS[1].fetch_add(us, Ordering::Relaxed);
            if us >= 100 {
                LOCK_WAITS[3].fetch_add(1, Ordering::Relaxed);
            }
            g
        }
    };
    crate::stall::took(1);
    g
}

#[cfg(test)]
fn journal_read_range(first: usize, last: usize) -> Vec<(usize, u64)> {
    journal_read_range_marked(first, last, None)
}

fn journal_read_range_marked(
    first: usize,
    last: usize,
    marks: Option<&mut Vec<(usize, u64)>>,
) -> Vec<(usize, u64)> {
    let mut out = Vec::new();
    journal_read_range_into(first, last, marks, &mut out);
    out
}

/// [`journal_read_range_marked`] added to the caller's `out`, so a refresh
/// reuses one list (vodka 0.8.0, skuza-oss/vodka#4270 by @Finesse9x).
fn journal_read_range_into(
    first: usize,
    last: usize,
    mut marks: Option<&mut Vec<(usize, u64)>>,
    out: &mut Vec<(usize, u64)>,
) {
    if first >= last {
        return;
    }
    let s0 = first >> JOURNAL_PAGE_STRIPE_SHIFT;
    let s1 = (last - 1) >> JOURNAL_PAGE_STRIPE_SHIFT;
    if s0 == s1 {
        let j = journal_shard_read(journal_shard(first));
        j.extend_noted(first, last, marks, out);
        return;
    }
    for stripe in s0..=s1 {
        let lo = first.max(stripe << JOURNAL_PAGE_STRIPE_SHIFT);
        let hi = last.min((stripe + 1) << JOURNAL_PAGE_STRIPE_SHIFT);
        let j = journal_shard_read(stripe & (JOURNAL_SHARDS - 1));
        j.extend_noted(lo, hi, marks.as_deref_mut(), out);
    }
}

#[cfg(test)]
fn journal_record_and_read(
    pages: &[(usize, u16)],
    now: u64,
    first: usize,
    last: usize,
    kernel_sub: bool,
) -> Vec<(usize, u64)> {
    journal_record_and_read_marked(pages, now, first, last, kernel_sub, None)
}

fn record_sub_entry(
    sub: &mut BTreeMap<usize, (u64, u64, u16)>,
    page: usize,
    now: u64,
    before: u64,
    mask: u16,
) {
    if before == now {
        if let Some(entry) = sub.get_mut(&page)
            && entry.0 == now
        {
            entry.2 |= mask;
        }
    } else {
        sub.insert(page, (now, before, mask));
    }
}

/// Promotes or resets sub-page tracking on non-kernel whole-page writes so a
/// dirty byte can never be skipped by a stale 4 KiB bitmask.
fn promote_sub_whole(
    sub: &mut BTreeMap<usize, (u64, u64, u16)>,
    page: usize,
    now: u64,
    before: u64,
) {
    if let Some(entry) = sub.get_mut(&page) {
        let prev = if entry.0 == now { entry.1 } else { before };
        *entry = (now, prev, u16::MAX);
    }
}

fn journal_record_and_read_marked(
    pages: &[(usize, u16)],
    now: u64,
    first: usize,
    last: usize,
    kernel_sub: bool,
    marks: Option<&mut Vec<(usize, u64)>>,
) -> Vec<(usize, u64)> {
    let d4k = dirty4k();
    let track_sub = kernel_sub && d4k;
    let clear_sub = !kernel_sub && d4k;
    if pages.is_empty() {
        return if first < last {
            journal_read_range_marked(first, last, marks)
        } else {
            Vec::new()
        };
    }
    let single = if first < last {
        let s0 = first >> JOURNAL_PAGE_STRIPE_SHIFT;
        let s1 = (last - 1) >> JOURNAL_PAGE_STRIPE_SHIFT;
        (s0 == s1 && pages.iter().all(|&(p, _)| (p >> JOURNAL_PAGE_STRIPE_SHIFT) == s0)).then_some(s0)
    } else {
        let s0 = pages[0].0 >> JOURNAL_PAGE_STRIPE_SHIFT;
        pages
            .iter()
            .all(|&(p, _)| (p >> JOURNAL_PAGE_STRIPE_SHIFT) == s0)
            .then_some(s0)
    };
    if let Some(s0) = single {
        let shard = s0 & (JOURNAL_SHARDS - 1);
        let mut prevs: Vec<(usize, u64, u16)> = Vec::new();
        let mut out = Vec::new();
        {
            let mut j = journal_shard_write(shard);
            for &(page, mask) in pages {
                let before = j.insert(page, now).unwrap_or(0);
                if before != now {
                    bump_region_epochs(page * PAGE, (page + 1) * PAGE);
                }
                if d4k {
                    prevs.push((page, before, mask));
                }
            }
            if first < last {
                j.extend_noted(first, last, marks, &mut out);
            }
        }
        if track_sub && !prevs.is_empty() {
            let mut sub = SUB_JOURNALS[shard].write().unwrap_or_else(|e| e.into_inner());
            for (page, before, mask) in prevs {
                record_sub_entry(&mut sub, page, now, before, mask);
            }
        } else if clear_sub && !prevs.is_empty() {
            let mut sub = SUB_JOURNALS[shard].write().unwrap_or_else(|e| e.into_inner());
            for (page, before, _) in prevs {
                promote_sub_whole(&mut sub, page, now, before);
            }
        }
        return out;
    }
    let mut i = 0;
    while i < pages.len() {
        let stripe = pages[i].0 >> JOURNAL_PAGE_STRIPE_SHIFT;
        let shard = stripe & (JOURNAL_SHARDS - 1);
        let mut prevs: Vec<(usize, u64, u16)> = Vec::new();
        {
            let mut j = journal_shard_write(shard);
            while i < pages.len() && (pages[i].0 >> JOURNAL_PAGE_STRIPE_SHIFT) == stripe {
                let (page, mask) = pages[i];
                let before = j.insert(page, now).unwrap_or(0);
                if before != now {
                    bump_region_epochs(page * PAGE, (page + 1) * PAGE);
                }
                if d4k {
                    prevs.push((page, before, mask));
                }
                i += 1;
            }
        }
        if track_sub && !prevs.is_empty() {
            let mut sub = SUB_JOURNALS[shard].write().unwrap_or_else(|e| e.into_inner());
            for (page, before, mask) in prevs {
                record_sub_entry(&mut sub, page, now, before, mask);
            }
        } else if clear_sub && !prevs.is_empty() {
            let mut sub = SUB_JOURNALS[shard].write().unwrap_or_else(|e| e.into_inner());
            for (page, before, _) in prevs {
                promote_sub_whole(&mut sub, page, now, before);
            }
        }
    }
    if first < last {
        journal_read_range_marked(first, last, marks)
    } else {
        Vec::new()
    }
}

fn journal_record_range(first: usize, last: usize, now: u64) {
    if first >= last {
        return;
    }
    let clear_sub = dirty4k();
    let s0 = first >> JOURNAL_PAGE_STRIPE_SHIFT;
    let s1 = (last - 1) >> JOURNAL_PAGE_STRIPE_SHIFT;
    for stripe in s0..=s1 {
        let lo = first.max(stripe << JOURNAL_PAGE_STRIPE_SHIFT);
        let hi = last.min((stripe + 1) << JOURNAL_PAGE_STRIPE_SHIFT);
        let shard = stripe & (JOURNAL_SHARDS - 1);
        let mut prevs: Vec<(usize, u64)> = Vec::new();
        {
            let mut j = journal_shard_write(shard);
            for page in lo..hi {
                let before = j.insert(page, now).unwrap_or(0);
                if clear_sub {
                    prevs.push((page, before));
                }
            }
        }
        bump_region_epochs(lo * PAGE, hi * PAGE);
        if clear_sub && !prevs.is_empty() {
            let mut sub = SUB_JOURNALS[shard].write().unwrap_or_else(|e| e.into_inner());
            for (page, before) in prevs {
                promote_sub_whole(&mut sub, page, now, before);
            }
        }
    }
}

// This tree's pruning of the journal (LarpCity PR #3896; the parent's
// `prune_journal`), written again for 64 journals and the 4 KiB entries
// beside them (ours, 2026-12-10). An entry is dropped once no copy can ask
// for it again: its page was remapped after the write, or every copy over
// the page took it at or after the write. Dropping never makes a page
// stale, so the chunk marks stay as they are (`cold_skip`: a mark only has
// to move when a page is noted written). A 4 KiB entry goes with its page's:
// without it a refresh takes the whole 64 KiB page, which is always right.

/// Page ranges the runtime remapped since the last pruning, each with the
/// asking that stood then.
static PENDING_REMAPS: Mutex<Vec<(usize, usize, u64)>> = Mutex::new(Vec::new());
/// The most remapped ranges kept between two prunings.
const PENDING_REMAPS_MOST: usize = 4096;

/// Notes pages `[at, at + len)` remapped, for the next [`prune_journal`].
fn queue_remapped_pages(at: usize, len: usize) {
    if len == 0 {
        return;
    }
    let first = at / PAGE;
    let last = at.saturating_add(len).div_ceil(PAGE);
    let epoch = ASKED.load(Ordering::Acquire);
    let mut pending = PENDING_REMAPS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(prev) = pending.last_mut()
        && prev.2 == epoch
        && prev.1 >= first
        && prev.0 <= last
    {
        prev.0 = prev.0.min(first);
        prev.1 = prev.1.max(last);
    } else if pending.len() < PENDING_REMAPS_MOST {
        pending.push((first, last, epoch));
    }
    // Full: this range is left out, and its entries stay until the copies
    // over them have taken their pages. (The parent folds a full list into
    // one range from its lowest page to its highest. Not here: the pages
    // between two remapped ranges were not remapped, and an entry dropped
    // for a page that a copy has not taken since is a write that copy
    // never sees.)
}

/// Drops from `pages` (one journal's) the entries no copy can ask for again:
/// those of pages in `remaps` (sorted; first page, end, the asking that stood
/// at the remap) written at or before the remap, and those every copy of
/// `active` over the page (sorted; first page, end, the oldest asking any of
/// its pages was taken at, 0 if not known) took at or after the write. A
/// page under no copy is dropped. The pages dropped go into `removed`.
///
/// An entry noted after `horizon` (the asking that stood before `active`
/// was gathered) is kept whatever the lists say: a copy made since is not
/// in `active`, and without this an entry noted after that copy's first
/// refresh would be dropped as a page under no copy, and the copy would
/// never see that write. A copy made since took its pages at an asking
/// after `horizon`, so it needs no entry at or before it.
fn prune_pages(
    pages: &mut BTreeMap<usize, u64>,
    remaps: &[(usize, usize, u64)],
    active: &[(usize, usize, u64)],
    horizon: u64,
    mut removed: Option<&mut Vec<usize>>,
) {
    let (mut remap_idx, mut shadow_idx) = (0usize, 0usize);
    // (`retain` visits the keys in ascending order, which the two cursors rest on.)
    pages.retain(|&page, &mut write| {
        let keep = 'keep: {
            if write > horizon {
                break 'keep true;
            }
            while remap_idx < remaps.len() && remaps[remap_idx].1 <= page {
                remap_idx += 1;
            }
            for &(f, l, remap_epoch) in &remaps[remap_idx..] {
                if f > page {
                    break;
                }
                if l > page && write <= remap_epoch {
                    break 'keep false;
                }
            }
            while shadow_idx < active.len() && active[shadow_idx].1 <= page {
                shadow_idx += 1;
            }
            for &(f, l, min_copied) in &active[shadow_idx..] {
                if f > page {
                    break;
                }
                if l > page && write > min_copied {
                    break 'keep true;
                }
            }
            false
        };
        if !keep && let Some(removed) = removed.as_deref_mut() {
            removed.push(page);
        }
        keep
    });
}

/// Prunes the journals' entries superseded by remapped memory or older
/// than every copy over their page ([`prune_pages`]), and the 4 KiB entries
/// of the pages dropped.
pub(super) fn prune_journal() {
    let mut remaps = std::mem::take(&mut *PENDING_REMAPS.lock().unwrap_or_else(|e| e.into_inner()));
    if (0..JOURNAL_SHARDS).all(|shard| journal_shard_read(shard).is_empty()) {
        return;
    }
    remaps.sort_unstable_by_key(|r| (r.0, r.1));
    // Before the copies are gathered ([`prune_pages`]).
    let horizon = ASKED.load(Ordering::Acquire);
    // A copy that took no page yet (`u64::MAX`) asks for nothing noted so far.
    let mut active: Vec<(usize, usize, u64)> =
        crate::shadow::watched_snapshot().into_iter().filter(|&(_, _, min_copied)| min_copied != u64::MAX).collect();
    active.sort_unstable_by_key(|s| (s.0, s.1));
    let subs = dirty4k();
    for shard in 0..JOURNAL_SHARDS {
        if journal_shard_read(shard).is_empty() {
            continue;
        }
        let mut removed = Vec::new();
        {
            let mut j = journal_shard_write(shard);
            prune_pages(j.pages_mut(), &remaps, &active, horizon, subs.then_some(&mut removed));
        }
        if !removed.is_empty() {
            let mut sub = SUB_JOURNALS[shard].write().unwrap_or_else(|e| e.into_inner());
            for page in removed {
                sub.remove(&page);
            }
        }
    }
}

#[cfg(test)]
fn journal_clear_range(first: usize, last: usize) {
    if first >= last {
        return;
    }
    let s0 = first >> JOURNAL_PAGE_STRIPE_SHIFT;
    let s1 = (last - 1) >> JOURNAL_PAGE_STRIPE_SHIFT;
    for stripe in s0..=s1 {
        let lo = first.max(stripe << JOURNAL_PAGE_STRIPE_SHIFT);
        let hi = last.min((stripe + 1) << JOURNAL_PAGE_STRIPE_SHIFT);
        let shard = stripe & (JOURNAL_SHARDS - 1);
        {
            let mut j = journal_shard_write(shard);
            j.clear_range(lo, hi);
        }
        if dirty4k() {
            let mut sub = SUB_JOURNALS[shard].write().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<usize> = sub.range(lo..hi).map(|(&p, _)| p).collect();
            for p in keys {
                sub.remove(&p);
            }
        }
    }
}

#[allow(dead_code)]
enum WwGuard {
    One(std::sync::MutexGuard<'static, ()>),
    Many(Vec<std::sync::MutexGuard<'static, ()>>),
}

fn ww_shard_indices(start: usize, end: usize) -> Vec<usize> {
    if start >= end {
        return vec![(start >> WW_STRIPE_SHIFT) & (WW_SHARDS - 1)];
    }
    let first = start >> WW_STRIPE_SHIFT;
    let last = (end - 1) >> WW_STRIPE_SHIFT;
    if last - first + 1 >= WW_SHARDS {
        return (0..WW_SHARDS).collect();
    }
    let mut shards: Vec<usize> = (first..=last).map(|s| s & (WW_SHARDS - 1)).collect();
    shards.sort_unstable();
    shards.dedup();
    shards
}

fn lock_write_watch(start: usize, end: usize) -> WwGuard {
    if start >= end {
        let shard = (start >> WW_STRIPE_SHIFT) & (WW_SHARDS - 1);
        return WwGuard::One(WRITE_WATCH_LOCKS[shard].lock().unwrap_or_else(|e| e.into_inner()));
    }
    let first = start >> WW_STRIPE_SHIFT;
    let last = (end - 1) >> WW_STRIPE_SHIFT;
    if first == last {
        let shard = first & (WW_SHARDS - 1);
        return WwGuard::One(WRITE_WATCH_LOCKS[shard].lock().unwrap_or_else(|e| e.into_inner()));
    }
    let guards = ww_shard_indices(start, end)
        .into_iter()
        .map(|shard| WRITE_WATCH_LOCKS[shard].lock().unwrap_or_else(|e| e.into_inner()))
        .collect();
    WwGuard::Many(guards)
}

struct Ahead {
    /// Sorted, non-overlapping `(first_page, last_page)` intervals asked ahead.
    ranges: Vec<(usize, usize)>,
    /// The asking standing for `ranges`.
    asked: u64,
    /// The ahead asking stands for a whole submission ([`ask_once`]): no
    /// other ahead asking is made, and `ranges` stays, until [`ask_once_end`].
    kept: bool,
}

static AHEAD: RwLock<Ahead> = RwLock::new(Ahead {
    ranges: Vec::new(),
    asked: 0,
    kept: false,
});

/// Mirrors `Ahead::ranges` non-empty so callers skip `AHEAD` when inactive.
static AHEAD_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Mirrors `Ahead::kept` so callers can skip redundant `ask_ahead` /
/// `ask_ahead_done` work without acquiring `GUARDS` or `AHEAD`.
static KEPT: AtomicBool = AtomicBool::new(false);

/// Whether a submission-wide `ask_once` is currently active.
pub(crate) fn kept() -> bool {
    KEPT.load(Ordering::Acquire)
}

fn merge_page_intervals(intervals: &mut Vec<(usize, usize)>) {
    if intervals.is_empty() {
        return;
    }
    intervals.sort_unstable_by_key(|&(a, b)| (a, b));
    let mut write = 0;
    for i in 1..intervals.len() {
        let (first, last) = intervals[i];
        if first <= intervals[write].1 {
            intervals[write].1 = intervals[write].1.max(last);
        } else {
            write += 1;
            intervals[write] = (first, last);
        }
    }
    intervals.truncate(write + 1);
}

#[inline]
fn ahead_contains(ranges: &[(usize, usize)], first: usize, last: usize) -> bool {
    let idx = ranges.partition_point(|&(a, _)| a <= first);
    idx > 0 && ranges[idx - 1].1 >= last
}

fn trim_found(found: &mut Vec<usize>, stale: &mut u32) {
    if found.capacity() > FOUND_RETAIN {
        *stale += 1;
        if *stale >= FOUND_STALE_ASKS {
            found.truncate(FOUND_RETAIN);
            found.shrink_to(FOUND_RETAIN);
            *stale = 0;
        }
    } else {
        *stale = 0;
    }
    if found.len() > FOUND_MAX {
        found.truncate(FOUND_RETAIN);
        found.shrink_to(FOUND_RETAIN);
    }
}

/// Asks the kernel about many ranges `(start, end)` at once, before the
/// [`writes_marked`] of each: ranges close together are one asking, and `writes`
/// then answers from the journal until [`ask_ahead_done`]. The world's
/// submissions refresh thousands of host copies (6,664 askings a frame,
/// 456 ms, in one run). Ranges that are not write-watched, or lie alone, are
/// left to `writes`.
pub(crate) fn ask_ahead(ranges: &[(usize, usize)]) {
    if kept() {
        return;
    }
    let _zone = cmac_tracy::zone!("write watch: ask ahead");
    let covered = ask_ahead_ranges(ranges, false);
    if covered.is_empty() {
        return;
    }
    let final_now = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
    let mut ahead = AHEAD.write().unwrap_or_else(|e| e.into_inner());
    if ahead.kept {
        return;
    }
    ahead.ranges = covered;
    ahead.asked = final_now;
    AHEAD_ACTIVE.store(!ahead.ranges.is_empty(), Ordering::Release);
    #[cfg(feature = "diagnostics")]
    calls::covering(&ahead.ranges, ranges);
}

fn ask_ahead_ranges(ranges: &[(usize, usize)], allow_singletons: bool) -> Vec<(usize, usize)> {
    let mut pieces: Vec<(usize, usize)> = ranges
        .iter()
        .filter(|r| r.0 < r.1)
        .map(|&(start, end)| (start / PAGE, end.div_ceil(PAGE)))
        .collect();
    // Known views would fail the asking of every run they are in: left to
    // `writes`, which guards them.
    {
        let before = pieces.len();
        pieces.retain(|p| !known_view(p.0 * PAGE));
        for _ in pieces.len()..before {
            crate::vmcalls::spared();
        }
    }
    if pieces.is_empty() || (!allow_singletons && pieces.len() < 2) {
        return Vec::new();
    }
    pieces.sort_unstable();
    let mut covered = Vec::new();
    let mut i = 0;
    while i < pieces.len() {
        let first = pieces[i].0;
        let mut last = pieces[i].1;
        let mut k = i + 1;
        while k < pieces.len()
            && pieces[k].0 <= last + AHEAD_GAP
            && last.max(pieces[k].1) - first <= AHEAD_MAX
        {
            last = last.max(pieces[k].1);
            k += 1;
        }
        if k - i >= 2 {
            ask_run(&pieces[i..k], &mut covered);
        }
        i = k;
    }
    merge_page_intervals(&mut covered);
    if allow_singletons {
        // A failed batch can leave uncovered ranges when it splits down
        // to individual pieces. Ask about those once for the submission.
        for (first, last) in pieces {
            if !ahead_contains(&covered, first, last) && ask_kernel(first, last) {
                covered.push((first, last));
                merge_page_intervals(&mut covered);
            }
        }
    }
    covered
}

/// The submission's refreshes are done: `writes` asks the kernel again.
pub(crate) fn ask_ahead_done() {
    if kept() || !AHEAD_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let mut ahead = AHEAD.write().unwrap_or_else(|e| e.into_inner());
    if !ahead.kept {
        ahead.ranges.clear();
        AHEAD_ACTIVE.store(false, Ordering::Release);
    }
}

/// Asks once at the beginning of a submission, for
/// every range its lists refresh: asks about `ranges` as [`ask_ahead`]
/// does, and lets that asking stand until [`ask_once_end`].
///
/// What changes: memory the title's other threads write while the
/// submission is being prepared is seen by the next submission's asking,
/// not by this one's later groups. What this submission's lists read was
/// written before they were submitted, so before the asking. Our own
/// writes into title memory while preparing are told to the journal
/// ([`wrote`]) or end the asking ([`ask_once_end`]).
pub(crate) fn ask_once(ranges: &[(usize, usize)]) {
    let _zone = cmac_tracy::zone!("write watch: one asking");
    ask_once_end();
    let covered = ask_ahead_ranges(ranges, true);
    let final_now = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
    let mut ahead = AHEAD.write().unwrap_or_else(|e| e.into_inner());
    ahead.ranges = covered;
    ahead.asked = final_now;
    ahead.kept = !ahead.ranges.is_empty();
    KEPT.store(ahead.kept, Ordering::Release);
    AHEAD_ACTIVE.store(ahead.kept, Ordering::Release);
    #[cfg(feature = "diagnostics")]
    calls::covering(&ahead.ranges, ranges);
}

/// The submission's one asking stands no longer: its refreshes are done,
/// or title memory was written in a way the journal was not told.
pub(crate) fn ask_once_end() {
    if !kept() && !AHEAD_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let mut ahead = AHEAD.write().unwrap_or_else(|e| e.into_inner());
    ahead.kept = false;
    KEPT.store(false, Ordering::Release);
    AHEAD_ACTIVE.store(false, Ordering::Release);
    ahead.ranges.clear();
}

/// We wrote title memory `[at, at + len)` while a submission's one asking
/// stands (the title's buffer copies, done at submission): its pages count
/// as written after that asking, so the refreshes that follow copy them.
pub(crate) fn wrote(at: usize, len: usize) {
    if !kept() || len == 0 {
        return;
    }
    let end = at.saturating_add(len);
    // Keep manual write notes ordered with kernel resets on the same pages.
    // As in `writes_marked`, these stripes precede any AHEAD lock.
    let _ww = lock_write_watch(at, end);
    let mut ahead = AHEAD.write().unwrap_or_else(|e| e.into_inner());
    if !ahead.kept {
        return;
    }
    let now = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
    ahead.asked = now;
    journal_record_range(at / PAGE, end.div_ceil(PAGE), now);
}

/// One kernel asking for `pieces` (page ranges in order); by halves if it
/// fails, as a run across two reservations or into memory that is not
/// write-watched does. A piece alone is left to [`writes_marked`].
fn ask_run(pieces: &[(usize, usize)], covered: &mut Vec<(usize, usize)>) {
    if pieces.len() < 2 {
        return;
    }
    let first = pieces[0].0;
    let last = pieces.iter().map(|p| p.1).max().unwrap_or(first);
    if ask_kernel(first, last) {
        covered.push((first, last));
        return;
    }
    let (a, b) = pieces.split_at(pieces.len() / 2);
    ask_run(a, covered);
    ask_run(b, covered);
}

/// Runs `GetWriteWatch(WRITE_WATCH_FLAG_RESET)` for page range `[first, last)`
/// while caller holds `lock_write_watch(first * PAGE, last * PAGE)`.
fn query_write_watch_locked(
    first: usize,
    last: usize,
    site: u8,
) -> Option<Vec<(usize, u16)>> {
    use windows_sys::Win32::System::Memory::GetWriteWatch;
    const WRITE_WATCH_FLAG_RESET: u32 = 1;
    if first >= last {
        return Some(Vec::new());
    }
    let needed = (last - first) * (PAGE / KERNEL_PAGE);
    if needed == 0 {
        return Some(Vec::new());
    }
    thread_local! {
        static FOUND: std::cell::RefCell<(Vec<usize>, u32)> =
            const { std::cell::RefCell::new((Vec::new(), 0)) };
    }
    #[cfg(feature = "diagnostics")]
    let started = std::time::Instant::now();
    let max_pages = last - first;
    let (failed, pages) = FOUND.with(|cell| {
        let (found, stale) = &mut *cell.borrow_mut();
        if found.len() < needed {
            found.resize(needed, 0);
            *stale = 0;
        }
        let mut count = needed;
        let mut granularity = 0u32;
        // SAFETY: `found` holds at least `count` entries.
        let failed = crate::vmcalls::timed(
            || unsafe {
                // (This tree's count of the call, as in the parent; 2026-12-10.)
                crate::record_stats::watch();
                GetWriteWatch(
                    WRITE_WATCH_FLAG_RESET,
                    (first * PAGE) as *const _,
                    (last - first) * PAGE,
                    found.as_mut_ptr().cast(),
                    &mut count,
                    &mut granularity,
                )
            },
            |r| if *r == 0 { crate::vmcalls::Vm::Watch } else { crate::vmcalls::Vm::WatchFailed },
        ) != 0;
        #[cfg(feature = "diagnostics")]
        calls::note(site, first, last, failed);
        #[cfg(not(feature = "diagnostics"))]
        let _ = site;
        if failed {
            trim_found(found, stale);
            return (true, Vec::new());
        }
        let gran = granularity as usize;
        let mut dedup: Vec<(usize, u16)> = Vec::with_capacity(count.min(max_pages));
        for &at in &found[..count] {
            let page = at / PAGE;
            let bit = if gran >= PAGE {
                u16::MAX
            } else {
                1u16 << ((at % PAGE) / KERNEL_PAGE)
            };
            match dedup.last_mut() {
                Some((prev_page, mask)) if *prev_page == page => *mask |= bit,
                _ => dedup.push((page, bit)),
            }
        }
        trim_found(found, stale);
        (false, dedup)
    });
    if failed {
        return None;
    }
    #[cfg(feature = "diagnostics")]
    {
        use crate::copystat::{C, add};
        let us = started.elapsed().as_micros() as u64;
        add(C::Watches, 1);
        add(C::WatchUs, us);
        slow(us);
    }
    Some(pages)
}

/// Asks the kernel for the written pages of pages `[first, last)` and notes
/// them in the journal. Returns false if the range is not write-watched
/// memory of one reservation.
fn ask_kernel(first: usize, last: usize) -> bool {
    let _zone = cmac_tracy::zone!("write watch: GetWriteWatch over the asked run");
    let ww = lock_write_watch(first * PAGE, last * PAGE);
    let Some(pages) = query_write_watch_locked(first, last, 0) else {
        return false;
    };
    if !pages.is_empty() {
        // Assign the timestamp with the stripes held, in reset order.
        let now = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = journal_record_and_read_marked(&pages, now, 0, 0, true, None);
    }
    drop(ww);
    true
}

/// Zero-allocation fast check for clean write-watched spans covered by
/// [`ask_once`]: returns `Some(current_region_epoch)` iff `[start, end)` is
/// covered by `AHEAD` and either its region epoch still matches `clean_epoch`
/// or no `JOURNALS` entry in `[first, last)` is newer than `last_asked`.
pub(crate) fn clean_ahead_or_journal(
    start: usize,
    end: usize,
    last_asked: u64,
    clean_epoch: Option<u64>,
) -> Option<u64> {
    if !AHEAD_ACTIVE.load(Ordering::Acquire) || start >= end {
        return None;
    }
    let (first, last) = (start / PAGE, end.div_ceil(PAGE));
    if first >= last {
        return None;
    }
    let ahead = AHEAD.read().unwrap_or_else(|e| e.into_inner());
    if !ahead_contains(&ahead.ranges, first, last) {
        return None;
    }
    drop(ahead);
    let ep = region_epoch(start, end);
    if clean_epoch == Some(ep) {
        return Some(ep);
    }
    let s0 = first >> JOURNAL_PAGE_STRIPE_SHIFT;
    let s1 = (last - 1) >> JOURNAL_PAGE_STRIPE_SHIFT;
    for stripe in s0..=s1 {
        let lo = first.max(stripe << JOURNAL_PAGE_STRIPE_SHIFT);
        let hi = last.min((stripe + 1) << JOURNAL_PAGE_STRIPE_SHIFT);
        let j = journal_shard_read(stripe & (JOURNAL_SHARDS - 1));
        if j.range(lo..hi).any(|(_, &w)| w > last_asked) {
            return None;
        }
    }
    Some(ep)
}

/// The parent's `writes_into` (upstream #5646) for this watch: [`writes_marked`]
/// with the pages put into the caller's buffer (cleared first), and the
/// asking's number. For the callers that take whole pages and no chunk marks
/// (`crate::shadow`'s merge under writes, 2026-12-10).
pub(super) fn writes_into(start: usize, end: usize, out: &mut Vec<(usize, u64)>) -> Option<u64> {
    writes_marked_into(start, end, true, None, out)
}

/// The parent's `asked_any` (upstream #5646) for this watch: whether any page
/// written in `[start, end)` matches `pred`, from the journals alone, when
/// the asking ahead covers the range; `None` if the kernel would have to be
/// asked. Nothing is collected: each stripe is looked at under its read lock
/// (2026-12-10).
pub(super) fn asked_any(start: usize, end: usize, mut pred: impl FnMut(usize, u64) -> bool) -> Option<bool> {
    if !AHEAD_ACTIVE.load(Ordering::Acquire) || start >= end {
        return None;
    }
    let (first, last) = (start / PAGE, end.div_ceil(PAGE));
    {
        let ahead = AHEAD.read().unwrap_or_else(|e| e.into_inner());
        if !ahead_contains(&ahead.ranges, first, last) {
            return None;
        }
    }
    let s0 = first >> JOURNAL_PAGE_STRIPE_SHIFT;
    let s1 = (last - 1) >> JOURNAL_PAGE_STRIPE_SHIFT;
    for stripe in s0..=s1 {
        let lo = first.max(stripe << JOURNAL_PAGE_STRIPE_SHIFT);
        let hi = last.min((stripe + 1) << JOURNAL_PAGE_STRIPE_SHIFT);
        let j = journal_shard_read(stripe & (JOURNAL_SHARDS - 1));
        if j.range(lo..hi).any(|(&p, &w)| pred(p, w)) {
            return Some(true);
        }
    }
    Some(false)
}

/// The pages of `[start, end)` (whole pages) as last written, for pages
/// written since tracking began: `(page number, asking)` in page order, and
/// this asking's number, which is higher than any in the list but those the
/// kernel just reported. `None` if the memory is neither write-watched nor
/// (with `guarded`) view memory, which is guarded. It also records the
/// per-2 MiB chunk marks into `marks` under the same journal shard lock
/// (`CMAC_COLD_SKIP`, `crate::shadow::cold_skip`).
#[cfg(test)]
pub(crate) fn writes_marked(
    start: usize,
    end: usize,
    guarded: bool,
    marks: Option<&mut Vec<(usize, u64)>>,
) -> Option<(u64, Vec<(usize, u64)>)> {
    let mut out = Vec::new();
    writes_marked_into(start, end, guarded, marks, &mut out).map(|now| (now, out))
}

/// [`writes_marked`] into the caller's `out` (cleared first), so refreshes
/// reuse one list instead of allocating one per range asked (vodka 0.8.0,
/// skuza-oss/vodka#4270 by @Finesse9x). `out` holds only this asking's
/// pages on every way out, `None` included.
pub(crate) fn writes_marked_into(
    start: usize,
    end: usize,
    guarded: bool,
    marks: Option<&mut Vec<(usize, u64)>>,
    out: &mut Vec<(usize, u64)>,
) -> Option<u64> {
    let _zone = cmac_tracy::zone_fine!("write watch: writes in a range");
    out.clear();
    if start >= end {
        return Some(ASKED.load(Ordering::Acquire));
    }
    let (first, last) = (start / PAGE, end.div_ceil(PAGE));
    let (bfirst, blast) = (first * PAGE / BLOCK, (last * PAGE).div_ceil(BLOCK));
    // Lock-free fast path for known clean published guarded view spans.
    if guarded && light_refresh() && PUBLISHED.all(bfirst, blast) {
        let now = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
        journal_read_range_into(first, last, marks, out);
        return Some(now);
    }
    // Fast read-only path: when asked ahead for the submission, parallel
    // refresh threads share the journal without serializing on write-watch locks.
    if AHEAD_ACTIVE.load(Ordering::Acquire) && first < last {
        let ahead = AHEAD.read().unwrap_or_else(|e| e.into_inner());
        if ahead_contains(&ahead.ranges, first, last) {
            let asked = ahead.asked;
            drop(ahead);
            journal_read_range_into(first, last, marks, out);
            return Some(asked);
        }
    }
    // A known view: the kernel asking would fail.
    if guarded && known_view(first * PAGE) {
        crate::vmcalls::spared();
        return writes_guarded_marked_into(start, end, marks, out);
    }
    let ww = lock_write_watch(first * PAGE, last * PAGE);
    if AHEAD_ACTIVE.load(Ordering::Acquire) && first < last {
        let ahead = AHEAD.read().unwrap_or_else(|e| e.into_inner());
        if ahead_contains(&ahead.ranges, first, last) {
            let asked = ahead.asked;
            drop(ahead);
            drop(ww);
            journal_read_range_into(first, last, marks, out);
            return Some(asked);
        }
    }
    let Some(pages) = query_write_watch_locked(first, last, 1) else {
        drop(ww);
        if !guarded {
            return None;
        }
        return writes_guarded_marked_into(start, end, marks, out);
    };
    #[cfg(feature = "diagnostics")]
    calls::covered(first, last, start, end);
    let now = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
    if pages.is_empty() {
        drop(ww);
        journal_read_range_into(first, last, marks, out);
        return Some(now);
    }
    out.extend(journal_record_and_read_marked(&pages, now, first, last, true, marks));
    drop(ww);
    Some(now)
}

/// Zero-allocation fast check for clean guarded spans: returns
/// `Some(current_region_epoch)` iff `[start, end)` is completely published
/// clean under `GUARDS` and either its region epoch still matches `clean_epoch`
/// or no `JOURNALS` entry in `[first, last)` is newer than `last_asked`.
pub(crate) fn clean_guarded_or_journal(
    start: usize,
    end: usize,
    last_asked: u64,
    clean_epoch: Option<u64>,
) -> Option<u64> {
    if start >= end || !light_refresh() {
        return None;
    }
    let (first, last) = (start / PAGE, end.div_ceil(PAGE));
    let (bfirst, blast) = (first * PAGE / BLOCK, (last * PAGE).div_ceil(BLOCK));
    if !PUBLISHED.all(bfirst, blast) {
        return None;
    }
    let ep = region_epoch(start, end);
    if clean_epoch == Some(ep) {
        return Some(ep);
    }
    let s0 = first >> JOURNAL_PAGE_STRIPE_SHIFT;
    let s1 = (last - 1) >> JOURNAL_PAGE_STRIPE_SHIFT;
    for stripe in s0..=s1 {
        let lo = first.max(stripe << JOURNAL_PAGE_STRIPE_SHIFT);
        let hi = last.min((stripe + 1) << JOURNAL_PAGE_STRIPE_SHIFT);
        let j = journal_shard_read(stripe & (JOURNAL_SHARDS - 1));
        if j.range(lo..hi).any(|(_, &w)| w > last_asked) {
            return None;
        }
    }
    Some(ep)
}

/// [`writes_marked`] for memory already known to be guarded `MEM_MAPPED` view
/// memory: skips the `GetWriteWatch` syscall (which always fails on views).
#[cfg(test)]
pub(crate) fn writes_guarded_marked(
    start: usize,
    end: usize,
    marks: Option<&mut Vec<(usize, u64)>>,
) -> Option<(u64, Vec<(usize, u64)>)> {
    let mut out = Vec::new();
    writes_guarded_marked_into(start, end, marks, &mut out).map(|now| (now, out))
}

/// [`writes_guarded_marked`] into the caller's `out` (cleared first), as
/// [`writes_marked_into`] (vodka 0.8.0, skuza-oss/vodka#4270).
pub(crate) fn writes_guarded_marked_into(
    start: usize,
    end: usize,
    marks: Option<&mut Vec<(usize, u64)>>,
    out: &mut Vec<(usize, u64)>,
) -> Option<u64> {
    out.clear();
    if start >= end {
        return Some(ASKED.load(Ordering::Acquire));
    }
    let (first, last) = (start / PAGE, end.div_ceil(PAGE));
    let (bfirst, blast) = (first * PAGE / BLOCK, (last * PAGE).div_ceil(BLOCK));
    if light_refresh() && PUBLISHED.all(bfirst, blast) {
        let now = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
        journal_read_range_into(first, last, marks, out);
        return Some(now);
    }
    #[cfg(feature = "diagnostics")]
    let started = std::time::Instant::now();
    let (guarded, pending_note) = guard(first * PAGE, last * PAGE)?;
    #[cfg(feature = "diagnostics")]
    {
        use crate::copystat::{C, add};
        let guard_us = started.elapsed().as_micros() as u64;
        add(C::GuardUs, guard_us);
        add(C::Watches, 1);
        add(C::WatchUs, guard_us);
    }
    let now = if guarded.is_empty() {
        drop(pending_note);
        wait_pending_journal_notes(first, last);
        ASKED.fetch_add(1, Ordering::AcqRel) + 1
    } else {
        let now = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
        let whole: Vec<(usize, u16)> = guarded.into_iter().map(|p| (p, u16::MAX)).collect();
        let _ = journal_record_and_read_marked(&whole, now, 0, 0, false, None);
        drop(pending_note);
        wait_pending_journal_notes(first, last);
        now
    };
    journal_read_range_into(first, last, marks, out);
    publish_clean(bfirst, blast);
    Some(now)
}

/// Blocks per [`BLOCK_LOCKS`] stripe (`16 * 64 KiB = 1 MiB`), and stripes
/// protecting off-lock `VirtualProtect` calls.
const STRIPE_BLOCKS: usize = 16;
const BLOCK_STRIPES: usize = 64;
static BLOCK_LOCKS: [Mutex<()>; BLOCK_STRIPES] = [const { Mutex::new(()) }; BLOCK_STRIPES];
/// Number of off-lock `VirtualProtect(PAGE_READWRITE)` calls in flight per stripe.
static OFF_LOCK_OPEN: [AtomicUsize; BLOCK_STRIPES] = [const { AtomicUsize::new(0) }; BLOCK_STRIPES];
/// Incremented whenever [`views_mapped`] runs so off-lock arming re-checks for new aliases.
static VIEW_EPOCH: AtomicU64 = AtomicU64::new(0);

#[inline]
fn block_stripe(block: usize) -> usize {
    (block / STRIPE_BLOCKS) & (BLOCK_STRIPES - 1)
}

/// Bounded backoff replacing unbounded `spin_loop()` so 6-core CPUs never
/// livelock waiting on a preempted thread (MiniXS #501).
#[inline]
fn bounded_spin(spins: &mut u32) {
    let n = *spins;
    *spins = n.wrapping_add(1);
    if n < 64 {
        std::hint::spin_loop();
    } else if n < 256 {
        std::thread::yield_now();
    } else {
        std::thread::sleep(std::time::Duration::from_micros(50));
    }
}

/// Waits until all off-lock `VirtualProtect(PAGE_READWRITE)` calls in flight
/// on stripes overlapping `[from, to)` blocks have finished.
fn wait_off_lock_open_range(from: usize, to: usize) {
    if from >= to {
        return;
    }
    let s0 = from / STRIPE_BLOCKS;
    let s1 = (to - 1) / STRIPE_BLOCKS;
    if s1 - s0 + 1 >= BLOCK_STRIPES {
        for slot in &OFF_LOCK_OPEN {
            let mut spins = 0u32;
            while slot.load(Ordering::Acquire) != 0 {
                bounded_spin(&mut spins);
            }
        }
        return;
    }
    for s in s0..=s1 {
        let slot = &OFF_LOCK_OPEN[s & (BLOCK_STRIPES - 1)];
        let mut spins = 0u32;
        while slot.load(Ordering::Acquire) != 0 {
            bounded_spin(&mut spins);
        }
    }
}

#[allow(dead_code)]
enum BlockStripeGuard {
    One(std::sync::MutexGuard<'static, ()>),
    Many(Vec<std::sync::MutexGuard<'static, ()>>),
}

fn lock_block_stripes(start: usize, end: usize) -> BlockStripeGuard {
    if start >= end {
        return BlockStripeGuard::Many(Vec::new());
    }
    let b0 = start / BLOCK;
    let b1 = (end - 1) / BLOCK;
    let s0 = b0 / STRIPE_BLOCKS;
    let s1 = b1 / STRIPE_BLOCKS;
    if s0 == s1 {
        let stripe = s0 & (BLOCK_STRIPES - 1);
        return BlockStripeGuard::One(BLOCK_LOCKS[stripe].lock().unwrap_or_else(|e| e.into_inner()));
    }
    if s1 - s0 + 1 >= BLOCK_STRIPES {
        return BlockStripeGuard::Many(
            BLOCK_LOCKS
                .iter()
                .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()))
                .collect(),
        );
    }
    let mut stripes: Vec<usize> = (s0..=s1).map(|s| s & (BLOCK_STRIPES - 1)).collect();
    stripes.sort_unstable();
    stripes.dedup();
    BlockStripeGuard::Many(
        stripes
            .into_iter()
            .map(|s| BLOCK_LOCKS[s].lock().unwrap_or_else(|e| e.into_inner()))
            .collect(),
    )
}

fn lock_block_stripe_list(stripes: &mut Vec<usize>) -> Vec<std::sync::MutexGuard<'static, ()>> {
    stripes.sort_unstable();
    stripes.dedup();
    stripes
        .iter()
        .map(|&s| BLOCK_LOCKS[s].lock().unwrap_or_else(|e| e.into_inner()))
        .collect()
}

struct Guards {
    /// Blocks we made read-only.
    protected: BTreeSet<usize>,
    /// Of those, the ones not written since a copy took them.
    clean: BTreeSet<usize>,
    /// Blocks already copied as zeros. While they remain wholly uncommitted,
    /// the copy can skip hundreds of MB of failing kernel reads per world frame.
    absent: BTreeSet<usize>,
    /// Disjoint `[lo, hi)` block intervals already covered by guards; cleared
    /// on remap by [`unguarded`].
    covered: BTreeMap<usize, usize>,
    /// Blocks in `covered` that are open/dirty (not in `clean` and not in `absent`),
    /// so covered fast paths walk only dirty blocks.
    dirty: BTreeSet<usize>,
    /// Incremented whenever [`unguarded`] invalidates covered ranges.
    remap_epoch: u64,
    /// Other addresses of guarded blocks' bytes, made read-only with them:
    /// alias block → the guarded blocks whose bytes it shows. The title
    /// maps some physical pages twice and writes them through the other
    /// address (Bink decodes its video planes 0x600000000 below the
    /// textures the GPU samples); guarding only the texture's address saw
    /// none of those writes, and the planes changed only at the hash every
    /// eighth frame (three decode slots shown in turn, two of them stale).
    alias: BTreeMap<usize, BTreeSet<usize>>,
    /// Guarded block → its alias blocks (the reverse of `alias`).
    alias_of: BTreeMap<usize, BTreeSet<usize>>,
    /// Blocks found to be view memory by a guarding,
    /// kept until the runtime maps or unmaps them ([`title_memory_remapped`]).
    views: BTreeSet<usize>,
    /// When each guarded block was last made read-only, kept only with
    /// [`hot`] on: a write fault soon after makes the block hot.
    guarded_at: BTreeMap<usize, std::time::Instant>,
    /// Hot blocks → until when they rest unguarded ([`hot`]).
    hot: BTreeMap<usize, std::time::Instant>,
}

impl Guards {
    /// Whether every block in `[first, last)` lies within a covered interval.
    fn is_covered(&self, first: usize, last: usize) -> bool {
        if first >= last {
            return true;
        }
        self.covered
            .range(..=first)
            .next_back()
            .is_some_and(|(_, &hi)| hi >= last)
    }

    /// Records `[first, last)` in `covered`, coalescing overlapping or adjacent intervals.
    fn mark_covered(&mut self, first: usize, last: usize) {
        use std::ops::Bound::{Excluded, Included};
        if first >= last {
            return;
        }
        let mut lo = first;
        let mut hi = last;
        let mut to_remove = Vec::new();
        if let Some((&k, &v)) = self.covered.range(..=first).next_back()
            && v >= first
        {
            lo = k;
            hi = hi.max(v);
            to_remove.push(k);
        }
        for (&k, &v) in self.covered.range((Excluded(first), Included(last))) {
            hi = hi.max(v);
            to_remove.push(k);
        }
        for k in to_remove {
            self.covered.remove(&k);
        }
        self.covered.insert(lo, hi);
    }

    /// Subtracts `[first, last)` from `covered` and clears `dirty` entries in that span.
    fn uncover(&mut self, first: usize, last: usize) {
        if first >= last {
            return;
        }
        let dirty: Vec<usize> = self.dirty.range(first..last).copied().collect();
        for b in dirty {
            self.dirty.remove(&b);
        }
        let mut to_remove = Vec::new();
        let mut to_insert = Vec::new();
        if let Some((&k, &v)) = self.covered.range(..first).next_back()
            && v > first
        {
            to_remove.push(k);
            to_insert.push((k, first));
            if v > last {
                to_insert.push((last, v));
            }
        }
        for (&k, &v) in self.covered.range(first..last) {
            to_remove.push(k);
            if v > last {
                to_insert.push((last, v));
            }
        }
        for k in to_remove {
            self.covered.remove(&k);
        }
        for (k, v) in to_insert {
            self.covered.insert(k, v);
        }
    }
}

static GUARDS: RwLock<Guards> = RwLock::new(Guards {
    protected: BTreeSet::new(),
    clean: BTreeSet::new(),
    absent: BTreeSet::new(),
    covered: BTreeMap::new(),
    dirty: BTreeSet::new(),
    remap_epoch: 0,
    alias: BTreeMap::new(),
    alias_of: BTreeMap::new(),
    views: BTreeSet::new(),
    guarded_at: BTreeMap::new(),
    hot: BTreeMap::new(),
});

const BITS_WORDS: usize = 1 << 10;
const BITS_PIECES: usize = 1 << 15;
type BitsPiece = [AtomicU64; BITS_WORDS];

struct Bits([std::sync::atomic::AtomicPtr<BitsPiece>; BITS_PIECES]);

impl Bits {
    const fn new() -> Bits {
        Bits([const { std::sync::atomic::AtomicPtr::new(std::ptr::null_mut()) }; BITS_PIECES])
    }

    fn piece(&self, word: usize) -> Option<&BitsPiece> {
        let index = word / BITS_WORDS;
        if index >= BITS_PIECES {
            return None;
        }
        let ptr = self.0[index].load(Ordering::Acquire);
        if ptr.is_null() {
            return None;
        }
        // SAFETY: once published in `self.0[index]`, pieces stay allocated for process lifetime.
        Some(unsafe { &*ptr })
    }

    fn set(&self, block: usize) {
        let word = block / 64;
        let index = word / BITS_WORDS;
        if index >= BITS_PIECES {
            return;
        }
        if self.0[index].load(Ordering::Acquire).is_null() {
            let made = Box::into_raw(Box::new([const { AtomicU64::new(0) }; BITS_WORDS]));
            if self.0[index]
                .compare_exchange(std::ptr::null_mut(), made, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                // SAFETY: `made` was just allocated here and never published.
                drop(unsafe { Box::from_raw(made) });
            }
        }
        if let Some(piece) = self.piece(word) {
            piece[word % BITS_WORDS].fetch_or(1u64 << (block % 64), Ordering::SeqCst);
        }
    }

    fn clear(&self, block: usize) {
        let word = block / 64;
        if let Some(piece) = self.piece(word) {
            piece[word % BITS_WORDS].fetch_and(!(1u64 << (block % 64)), Ordering::SeqCst);
        }
    }

    fn clear_range(&self, first: usize, last: usize) {
        let mut block = first;
        while block < last {
            let word = block / 64;
            let until = ((word + 1) * 64).min(last);
            let mask = (u64::MAX >> (64 - (until - block))) << (block % 64);
            if let Some(piece) = self.piece(word) {
                piece[word % BITS_WORDS].fetch_and(!mask, Ordering::SeqCst);
            }
            block = until;
        }
    }

    fn all(&self, first: usize, last: usize) -> bool {
        let mut block = first;
        while block < last {
            let word = block / 64;
            let until = ((word + 1) * 64).min(last);
            let mask = (u64::MAX >> (64 - (until - block))) << (block % 64);
            let Some(piece) = self.piece(word) else {
                return false;
            };
            if piece[word % BITS_WORDS].load(Ordering::SeqCst) & mask != mask {
                return false;
            }
            block = until;
        }
        first < last
    }
}

/// Lock-free bitmap of 64 KiB blocks that are clean under [`GUARDS`] and have
/// all prior writes recorded in [`JOURNALS`].
static PUBLISHED: Bits = Bits::new();

#[cfg(test)]
thread_local! {
    pub(crate) static LIGHT_REFRESH_HERE: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

fn light_refresh() -> bool {
    #[cfg(test)]
    if let Some(enabled) = LIGHT_REFRESH_HERE.get() {
        return enabled;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !matches!(std::env::var("CMAC_LIGHT_REFRESH").as_deref(), Ok("0")))
}

struct PendingNote(Vec<usize>);

impl PendingNote {
    fn acquire_for_blocks(written: &[usize], to_arm: &[usize]) -> Option<Self> {
        if written.is_empty() && to_arm.is_empty() {
            return None;
        }
        let shards: Vec<usize> = written
            .iter()
            .chain(to_arm.iter())
            .map(|&b| journal_shard(b * BLOCK / PAGE))
            .collect();
        Self::from_shards(shards)
    }

    fn acquire_for_pages(pages: &[usize]) -> Option<Self> {
        if pages.is_empty() {
            return None;
        }
        let shards: Vec<usize> = pages.iter().map(|&p| journal_shard(p)).collect();
        Self::from_shards(shards)
    }

    fn from_shards(mut shards: Vec<usize>) -> Option<Self> {
        if shards.is_empty() {
            return None;
        }
        shards.sort_unstable();
        shards.dedup();
        for &shard in &shards {
            PENDING_JOURNAL_NOTES[shard].fetch_add(1, Ordering::SeqCst);
        }
        Some(Self(shards))
    }
}

impl Drop for PendingNote {
    fn drop(&mut self) {
        for &shard in &self.0 {
            PENDING_JOURNAL_NOTES[shard].fetch_sub(1, Ordering::SeqCst);
        }
    }
}

fn pending_journal_notes_zero(first_page: usize, last_page: usize) -> bool {
    if first_page >= last_page {
        return true;
    }
    let s0 = first_page >> JOURNAL_PAGE_STRIPE_SHIFT;
    let s1 = (last_page - 1) >> JOURNAL_PAGE_STRIPE_SHIFT;
    if s1 - s0 + 1 >= JOURNAL_SHARDS {
        return PENDING_JOURNAL_NOTES
            .iter()
            .all(|n| n.load(Ordering::SeqCst) == 0);
    }
    (s0..=s1).all(|s| PENDING_JOURNAL_NOTES[s & (JOURNAL_SHARDS - 1)].load(Ordering::SeqCst) == 0)
}

fn wait_pending_journal_notes(first_page: usize, last_page: usize) {
    let mut spins = 0u32;
    while !pending_journal_notes_zero(first_page, last_page) {
        bounded_spin(&mut spins);
    }
}

fn publish_clean(first: usize, last: usize) {
    if !light_refresh() || first >= last {
        return;
    }
    let g = guards_read();
    if !g.is_covered(first, last)
        || g.dirty.range(first..last).next().is_some()
        || (!g.absent.is_empty() && g.absent.range(first..last).next().is_some())
    {
        return;
    }
    if !pending_journal_notes_zero(first * BLOCK / PAGE, last * BLOCK / PAGE) {
        return;
    }
    let mut block = first;
    while block < last {
        let chunk_end = ((block / 64 + 1) * 64).min(last);
        if PUBLISHED.all(block, chunk_end) {
            block = chunk_end;
            continue;
        }
        for b in block..chunk_end {
            if g.clean.contains(&b) {
                PUBLISHED.set(b);
            }
        }
        block = chunk_end;
    }
}

// The other addresses of a guarded block's bytes. The title shows some
// physical pages at more than one address and writes them through one the
// copy did not take (see [`Guards::alias`]); the runtime's own writes into
// physical pages are told at every address they show at (`cmac-hle`
// xmem `written`), so only the title's threads' writes are in question.
// Every other address of a guarded block is made read-only too, and a
// write through one faults and marks the block written
// ([`protect_aliases`]): one more protection change per alias when the
// block is guarded, and per alias when it is written.

/// Whether block `block` is known view memory: memory found to be a view
/// stays known as one until the runtime changes its mapping.
///
/// Physical-page views cannot be write-watched, so every asking of the
/// kernel about one fails, and a failing asking costs as much as one that
/// answers: under Wine it waits for the lock over the process's memory map,
/// which the title's changes of mapping hold (about a millisecond each in
/// the world, `crate::vmcalls`). A texture in view memory was asked about
/// twice before its guards were looked at (`texture.rs`: `writes(.., false)`
/// then `writes(.., true)`), at every submission that samples it; a
/// submission's one asking split runs holding a view in halves until they
/// failed alone. So a range whose first block is a known view
/// goes straight to the guards (or is answered "not write-watched"), and is
/// left out of the askings ahead; nothing else changes: the guards decide
/// what was written, as they did after the failing askings.
///
/// What is known: blocks a guarding took as a view (by the guards' own
/// notes, or `is_view`), and blocks the guards hold read-only or absent.
/// What forgets: [`title_memory_remapped`] over the block. If a block known
/// as a view became write-watched memory without the runtime telling us, it
/// is guarded instead of watched: writes by the title's threads still fault
/// and are noted, and the kernel's are opened by [`kernel_write_begins`].
fn known_view(at: usize) -> bool {
    let block = at / BLOCK;
    if light_refresh() && PUBLISHED.all(block, block + 1) {
        return true;
    }
    let g = guards_read();
    g.is_covered(block, block + 1)
        || g.views.contains(&block)
        || g.protected.contains(&block)
        || g.absent.contains(&block)
}

fn guards_read() -> std::sync::RwLockReadGuard<'static, Guards> {
    let g = match GUARDS.try_read() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            let started = std::time::Instant::now();
            let _noted = crate::stall::doing(crate::stall::Doing::GuardsLock, 0);
            let g = GUARDS.read().unwrap_or_else(|e| e.into_inner());
            let us = started.elapsed().as_micros() as u64;
            LOCK_WAITS[0].fetch_add(us, Ordering::Relaxed);
            if us >= 100 {
                LOCK_WAITS[2].fetch_add(1, Ordering::Relaxed);
            }
            g
        }
    };
    crate::stall::took(0);
    g
}

fn guards_mut() -> std::sync::RwLockWriteGuard<'static, Guards> {
    let g = match GUARDS.try_write() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            let started = std::time::Instant::now();
            let _noted = crate::stall::doing(crate::stall::Doing::GuardsLock, 0);
            let g = GUARDS.write().unwrap_or_else(|e| e.into_inner());
            let us = started.elapsed().as_micros() as u64;
            LOCK_WAITS[0].fetch_add(us, Ordering::Relaxed);
            if us >= 100 {
                LOCK_WAITS[2].fetch_add(1, Ordering::Relaxed);
            }
            g
        }
    };
    crate::stall::took(0);
    g
}

/// For [`crate::stall`]: whether the guards' lock and the journal's are
/// held now, and what can be seen without waiting (reads in place and
/// changes of mapping).
pub(crate) fn locks_state() -> (bool, bool, String) {
    let mut text = String::new();
    let guards_held = matches!(GUARDS.try_write(), Err(std::sync::TryLockError::WouldBlock));
    let journal_held = JOURNALS
        .iter()
        .any(|j| matches!(j.try_write(), Err(std::sync::TryLockError::WouldBlock)));
    match SPANS.try_lock() {
        Ok(s) => {
            text += &format!(
                "reads in place {} (first {:x?}), changes of mapping {:x?}, threads waiting {}",
                s.reads.len(),
                s.reads.iter().take(6).collect::<Vec<_>>(),
                s.changes.iter().take(6).collect::<Vec<_>>(),
                s.waiting
            );
        }
        Err(_) => text += "the spans' lock held",
    }
    (guards_held, journal_held, text)
}


/// For view memory: the pages of `[start, end)`'s blocks written since
/// they were last guarded (all of a block's pages), guarding them again
/// before the caller copies them, plus an in-flight journal note guard.
/// `None` if the memory is not a view.
fn guard(start: usize, end: usize) -> Option<(Vec<usize>, Option<PendingNote>)> {
    let _zone = cmac_tracy::zone_fine!("guards: guard a range");
    let first = start / BLOCK;
    {
        let g = guards_read();
        if g.is_covered(first, end.div_ceil(BLOCK))
            && g.dirty.range(first..end.div_ceil(BLOCK)).next().is_none()
            && (g.absent.is_empty() || g.absent.range(first..end.div_ceil(BLOCK)).next().is_none())
        {
            return Some((Vec::new(), None));
        }
    }
    let known = {
        let g = guards_read();
        g.is_covered(first, first + 1)
            || g.protected.contains(&first)
            || g.absent.contains(&first)
            || g.views.contains(&first)
    };
    if !known && !is_view(start, end) {
        return None;
    }
    {
        let mut g = guards_mut();
        if !g.views.contains(&first) {
            g.views.extend(first..end.div_ceil(BLOCK));
        }
    }
    Some(guard_view(start, end))
}

/// [`guard`] for memory known to be a view.
fn guard_view(start: usize, end: usize) -> (Vec<usize>, Option<PendingNote>) {
    let _zone = cmac_tracy::zone_fine!("guards: guard a view");
    install();
    let (first, last) = (start / BLOCK, end.div_ceil(BLOCK));
    // Shared read-lock fast path: covered spans with no dirty/absent blocks
    // complete without exclusive lock contention or heap allocation.
    {
        let g = guards_read();
        if g.is_covered(first, last)
            && g.dirty.range(first..last).next().is_none()
            && (g.absent.is_empty() || g.absent.range(first..last).next().is_none())
        {
            return (Vec::new(), None);
        }
    }
    let mut g = guards_mut();
    if g.is_covered(first, last) {
        // Re-check any absent blocks in case ordinary allocations committed there.
        if !g.absent.is_empty() {
            let mut newly_committed = Vec::new();
            let mut uncommitted_until = first;
            for &block in g.absent.range(first..last) {
                if block >= uncommitted_until {
                    uncommitted_until = uncommitted_end(block);
                }
                if block >= uncommitted_until {
                    newly_committed.push(block);
                }
            }
            for block in newly_committed {
                g.absent.remove(&block);
                g.dirty.insert(block);
            }
        }
        thread_local! {
            static DIRTY_SCRATCH: std::cell::RefCell<Vec<usize>> =
                const { std::cell::RefCell::new(Vec::new()) };
        }
        let mut written_blocks = Vec::new();
        let mut to_arm = Vec::new();
        DIRTY_SCRATCH.with(|cell| {
            let mut dirty = cell.borrow_mut();
            dirty.clear();
            dirty.extend(g.dirty.range(first..last).copied());
            for &block in dirty.iter() {
                if g.absent.contains(&block) || g.clean.contains(&block) {
                    g.dirty.remove(&block);
                } else if g.protected.contains(&block) {
                    // Written through the runtime, still read-only.
                    g.clean.insert(block);
                    g.dirty.remove(&block);
                    written_blocks.push(block);
                    protect_aliases(&mut g, block, block + 1);
                } else if !g.hot.is_empty() && still_hot(&mut g, block) {
                    written_blocks.push(block);
                    bump_region_epochs(block * BLOCK, (block + 1) * BLOCK);
                } else {
                    to_arm.push(block);
                }
            }
        });
        if written_blocks.is_empty() && to_arm.is_empty() {
            return (Vec::new(), None);
        }
        let pending = PendingNote::acquire_for_blocks(&written_blocks, &to_arm);
        let mut written: Vec<usize> = written_blocks
            .into_iter()
            .flat_map(|b| b * BLOCK / PAGE..(b + 1) * BLOCK / PAGE)
            .collect();
        if !to_arm.is_empty() {
            arm_blocks(g, to_arm, &mut written);
        }
        return (written, pending);
    }

    // First-time slow path: establish clean/protected/absent/dirty status for [first, last).
    let mut written = Vec::new();
    let mut run: Option<usize> = None;
    let clean: Vec<usize> = g.clean.range(first..last).copied().collect();
    let mut next_clean = 0;
    let mut uncommitted_until = first;
    for block in first..=last {
        let is_clean = next_clean < clean.len() && clean[next_clean] == block;
        let mut open = block < last && !is_clean;
        if open && g.absent.contains(&block) {
            if block >= uncommitted_until {
                uncommitted_until = uncommitted_end(block);
            }
            open = block >= uncommitted_until;
            if open {
                g.absent.remove(&block);
            }
        }
        if is_clean {
            next_clean += 1;
        }
        if open {
            written.extend(block * BLOCK / PAGE..(block + 1) * BLOCK / PAGE);
            if g.protected.contains(&block) {
                g.clean.insert(block);
                g.dirty.remove(&block);
                protect_aliases(&mut g, block, block + 1);
            } else if !g.hot.is_empty() && still_hot(&mut g, block) {
                g.dirty.insert(block);
                bump_region_epochs(block * BLOCK, (block + 1) * BLOCK);
            } else {
                run.get_or_insert(block);
                continue;
            }
        }
        if let Some(from) = run.take() {
            protect(&mut g, from, block);
        }
    }
    g.mark_covered(first, last);
    let pending = PendingNote::acquire_for_pages(&written);
    drop(g);
    (written, pending)
}

fn arm_blocks(
    mut g: std::sync::RwLockWriteGuard<'static, Guards>,
    to_arm: Vec<usize>,
    written: &mut Vec<usize>,
) {
    let mut single_runs: Vec<(usize, usize)> = Vec::new();
    let mut aliased_blocks: Vec<usize> = Vec::new();
    for block in to_arm {
        let is_aliased = g.alias.contains_key(&block)
            || g.alias_of.contains_key(&block)
            || !crate::titleviews::aliases_of_block(block * BLOCK).is_empty();
        if is_aliased {
            aliased_blocks.push(block);
        } else {
            match single_runs.last_mut() {
                Some((_, r_to))
                    if *r_to == block && block_stripe(*r_to - 1) == block_stripe(block) =>
                {
                    *r_to = block + 1;
                }
                _ => single_runs.push((block, block + 1)),
            }
        }
    }
    for b in aliased_blocks {
        protect(&mut g, b, b + 1);
        if !g.absent.contains(&b) {
            written.extend(b * BLOCK / PAGE..(b + 1) * BLOCK / PAGE);
        }
    }
    if !single_runs.is_empty() {
        let epoch = g.remap_epoch;
        let snap_view = VIEW_EPOCH.load(Ordering::Acquire);
        drop(g);
        arm_stripes_off_lock(&single_runs, epoch, snap_view, written);
    }
}

/// Re-arms unaliased dirty block runs `[r_from, r_to)` per [`BLOCK_LOCKS`]
/// stripe with `GUARDS` unlocked across `VirtualProtect`.
fn arm_stripes_off_lock(
    runs: &[(usize, usize)],
    epoch: u64,
    snap_view: u64,
    written: &mut Vec<usize>,
) {
    use windows_sys::Win32::System::Memory::{PAGE_READONLY, PAGE_READWRITE, VirtualProtect};
    let now = hot().map(|_| std::time::Instant::now());
    for &(r_from, r_to) in runs {
        let stripe_idx = block_stripe(r_from);
        let _stripe = BLOCK_LOCKS[stripe_idx]
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut protected_blocks = Vec::new();
        let mut absent_blocks = Vec::new();
        let mut failed_blocks = Vec::new();
        let mut old = 0;
        let ok = crate::vmcalls::timed(
            // SAFETY: title view memory; protected by `_stripe` off `GUARDS`.
            || unsafe {
                VirtualProtect(
                    (r_from * BLOCK) as *const _,
                    (r_to - r_from) * BLOCK,
                    PAGE_READONLY,
                    &mut old,
                )
            },
            |_| crate::vmcalls::Vm::Protect,
        ) != 0;
        if ok {
            protected_blocks.extend(r_from..r_to);
        } else {
            for b in r_from..r_to {
                if set_block(b, PAGE_READONLY) {
                    protected_blocks.push(b);
                } else if b < uncommitted_end(b) {
                    absent_blocks.push(b);
                } else {
                    failed_blocks.push(b);
                }
            }
        }
        let mut to_undo = Vec::new();
        {
            let mut g = guards_mut();
            let valid_epoch =
                g.remap_epoch == epoch && VIEW_EPOCH.load(Ordering::Acquire) == snap_view;
            for b in absent_blocks {
                if valid_epoch && g.is_covered(b, b + 1) && g.dirty.contains(&b) {
                    g.absent.insert(b);
                    g.dirty.remove(&b);
                    PUBLISHED.clear(b);
                }
            }
            for b in failed_blocks {
                written.extend(b * BLOCK / PAGE..(b + 1) * BLOCK / PAGE);
            }
            for b in protected_blocks {
                if valid_epoch
                    && g.is_covered(b, b + 1)
                    && g.dirty.contains(&b)
                    && !g.clean.contains(&b)
                    && !g.absent.contains(&b)
                    && !g.protected.contains(&b)
                {
                    g.protected.insert(b);
                    g.clean.insert(b);
                    g.dirty.remove(&b);
                    if let Some(now) = now {
                        g.guarded_at.insert(b, now);
                    }
                    written.extend(b * BLOCK / PAGE..(b + 1) * BLOCK / PAGE);
                } else {
                    written.extend(b * BLOCK / PAGE..(b + 1) * BLOCK / PAGE);
                    if !g.protected.contains(&b) && !g.alias.contains_key(&b) {
                        bump_region_epochs(b * BLOCK, (b + 1) * BLOCK);
                        to_undo.push(b);
                    }
                }
            }
            if !to_undo.is_empty() {
                OFF_LOCK_OPEN[stripe_idx].fetch_add(1, Ordering::SeqCst);
            }
        }
        if !to_undo.is_empty() {
            for b in to_undo {
                set_block(b, PAGE_READWRITE);
            }
            OFF_LOCK_OPEN[stripe_idx].fetch_sub(1, Ordering::Release);
        }
    }
}

/// Whether `block` rests unguarded ([`hot`]) now; a rest that ended is
/// forgotten.
fn still_hot(g: &mut Guards, block: usize) -> bool {
    match g.hot.get(&block) {
        Some(&until) if std::time::Instant::now() < until => true,
        Some(_) => {
            g.hot.remove(&block);
            false
        }
        None => false,
    }
}

/// A title write fault opened `block` ([`install`]'s handler): if it was
/// guarded less than [`hot`]'s time ago, it rests unguarded that long.
fn faulted(g: &mut Guards, block: usize) {
    let Some(keep) = hot() else { return };
    if let Some(at) = g.guarded_at.remove(&block) {
        let now = std::time::Instant::now();
        if now.duration_since(at) < keep {
            g.hot.insert(block, now + keep);
        }
    }
}

/// [`protect_run`] for the blocks of `[from, to)` that are a view or a
/// hole; committed memory that is no view is left as it is. Upstream
/// #5414 (14f5212c), as in the parent, carried over here (2026-12-10; MiniXS
/// has it too since 179d80e, vodka not).
fn protect_views(g: &mut Guards, from: usize, to: usize) {
    for (a, b, kind) in pieces(from, to) {
        if kind == Piece::Other {
            static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if SAID.fetch_add(1, Ordering::Relaxed) < 4 {
                tracing::warn!(
                    "write watch: {:#x}..{:#x} is committed and no view, left unguarded (in a run to guard {:#x}..{:#x}; said 4 times)",
                    a * BLOCK,
                    b * BLOCK,
                    from * BLOCK,
                    to * BLOCK,
                );
            }
            continue;
        }
        protect_run(g, a, b);
    }
}

/// Makes blocks `[from, to)` read-only ([`protect_run`]). Under Wine the
/// system is asked first what is there ([`protect_views`]): an address the
/// title gave back can be another allocation's by the time its range is
/// guarded again (a thread's stack was seen there), and a read-only stack
/// ends the process at the thread's next push.
fn protect(g: &mut Guards, from: usize, to: usize) {
    if crate::host::on_wine() {
        protect_views(g, from, to);
    } else {
        protect_run(g, from, to);
    }
}

/// Makes blocks `[from, to)` read-only and notes them guarded and clean;
/// block by block if they span views, leaving out any that fail, and
/// noting those not committed (unmapped) absent.
fn protect_run(g: &mut Guards, from: usize, to: usize) {
    let _zone = cmac_tracy::zone!("guards: protect blocks");
    wait_off_lock_open_range(from, to);
    use windows_sys::Win32::System::Memory::{PAGE_READONLY, VirtualProtect};
    let set = |from: usize, to: usize| {
        let mut old = 0;
        // SAFETY: title view memory; only its protection changes.
        crate::vmcalls::timed(
            || unsafe {
                VirtualProtect((from * BLOCK) as *const _, (to - from) * BLOCK, PAGE_READONLY, &mut old)
            },
            |_| crate::vmcalls::Vm::Protect,
        ) != 0
    };
    let now = hot().map(|_| std::time::Instant::now());
    let note = |g: &mut Guards, from: usize, to: usize| {
        g.protected.extend(from..to);
        g.clean.extend(from..to);
        for b in from..to {
            g.dirty.remove(&b);
        }
        if let Some(now) = now {
            g.guarded_at.extend((from..to).map(|b| (b, now)));
        }
    };
    if set(from, to) {
        note(g, from, to);
    } else {
        for block in from..to {
            if set(block, block + 1) {
                note(g, block, block + 1);
            } else if block < uncommitted_end(block) {
                g.absent.insert(block);
                g.dirty.remove(&block);
                PUBLISHED.clear(block);
            } else {
                g.dirty.insert(block);
                PUBLISHED.clear(block);
            }
        }
    }
    protect_aliases(g, from, to);
}

/// The runtime mapped a view at `[at, at + len)` of bytes that other views
/// show (`crate::titleviews::title_memory_view`): it is read-write, so a guarded
/// block at another address of the same bytes can be written through it
/// unseen. Such blocks are noted written (no protection changes: they stay
/// read-only, and their next check reports them and guards the new view).
pub(crate) fn views_mapped(at: usize, len: usize) {
    if len == 0 {
        return;
    }
    VIEW_EPOCH.fetch_add(1, Ordering::Release);
    // The guards' lock, then the views' (the order `protect_aliases`
    // takes them in). With no block noted clean there is none to note
    // written: a frame reset maps some 28,000 views, of 5 to 33 or more
    // blocks each, whose aliases are not looked up then.
    let mut g = guards_mut();
    if g.clean.is_empty() {
        return;
    }
    crate::titleviews::aliases_of_range(at, len, MANY_VIEWS, |a| {
        let block = a / BLOCK;
        if g.protected.contains(&block) && g.clean.remove(&block) {
            PUBLISHED.clear(block);
            g.dirty.insert(block);
            bump_region_epochs(block * BLOCK, (block + 1) * BLOCK);
            ALIASES[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    });
}

/// Whether every block of `[at, at + len)` is one we made read-only
/// ourselves ([`protect`]: a `VirtualProtect` to `PAGE_READONLY` that
/// succeeded, so all its pages were committed, and no guard page or other
/// protection of the title's is left on them) and that has not been
/// remapped since: [`title_memory_remapped`] takes a block off before the
/// runtime changes its mapping, under a [`title_memory_remapping`] that a
/// caller holding [`title_memory_reading_now`] over the range excludes.
/// Opening a block ([`open_into`]) takes it off before making it
/// read-write. So while the caller holds that reading, the bytes can be
/// read in place with no fault and no side effect (`crate::safecopy`).
///
/// What it assumes, as the guards do: the title changes the protection of
/// view memory only through the runtime (no protection call of the title's
/// on a guarded block: one would already break the guards).
///
/// Not if the guards' lock is held (by this thread, or another): the
/// caller reads through the kernel.
///
/// 0 if it is; else why not: 1 the guards'
/// lock is held, 2 some block is view memory the guards know but not
/// read-only by us now (open for writing, absent, an alias), 3 some block
/// is memory the guards do not keep (write-watched heaps, windows outside
/// title memory, anything else).
pub(crate) fn read_only_why(at: usize, len: usize) -> u8 {
    if len == 0 {
        return 3;
    }
    let (first, last) = (at / BLOCK, at.saturating_add(len).div_ceil(BLOCK));
    let g = match GUARDS.try_read() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return 1,
    };
    if g.protected.range(first..last).copied().eq(first..last) {
        return 0;
    }
    // As the parent answers, and MiniXS: 2 or 3. Vodka's fourth answer (4:
    // every block known and none absent, for its own `safecopy`) is not
    // taken; this tree's `safecopy` knows 0 to 3 (2026-12-10). A block in a
    // covered run counts as known.
    let known = |b: &usize| {
        g.protected.contains(b)
            || g.absent.contains(b)
            || g.views.contains(b)
            || g.is_covered(*b, *b + 1)
            || g.alias.contains_key(b)
            || g.alias_of.contains_key(b)
    };
    if (first..last).all(|b| known(&b)) { 2 } else { 3 }
}

/// Makes the other addresses of the guarded blocks among `[from, to)`
/// read-only too (see [`Guards::alias`]), so that a write through any of
/// them faults and marks the block written.
fn protect_aliases(g: &mut Guards, from: usize, to: usize) {
    use windows_sys::Win32::System::Memory::PAGE_READONLY;
    for block in from..to {
        if !g.protected.contains(&block) {
            continue;
        }
        let aliases = crate::titleviews::aliases_of_block(block * BLOCK);
        if aliases.len() >= MANY_VIEWS {
            ALIASES[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            continue;
        }
        if !aliases.is_empty() && !g.alias_of.contains_key(&block) {
            ALIASES[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        for alias in aliases {
            let a = alias / BLOCK;
            // Read-only already: guarded itself, or an alias of another.
            let read_only = g.protected.contains(&a) || g.alias.contains_key(&a);
            if !read_only {
                wait_off_lock_open_range(a, a + 1);
                if !set_block(a, PAGE_READONLY) {
                    continue;
                }
                PUBLISHED.clear(a);
            }
            g.alias.entry(a).or_default().insert(block);
            g.alias_of.entry(block).or_default().insert(a);
        }
    }
}

/// Forgets the alias links of guarded block `block`, giving write access
/// back to aliases that guard nothing else (and are not guarded blocks).
/// The number of aliases whose protection changed.
fn release_aliases(g: &mut Guards, block: usize) -> usize {
    use windows_sys::Win32::System::Memory::PAGE_READWRITE;
    let mut opened = 0;
    for a in g.alias_of.remove(&block).unwrap_or_default() {
        let Some(shown) = g.alias.get_mut(&a) else { continue };
        shown.remove(&block);
        if shown.is_empty() {
            g.alias.remove(&a);
            if !g.protected.contains(&a) {
                PUBLISHED.clear(a);
                opened += usize::from(set_block(a, PAGE_READWRITE));
            }
        }
    }
    opened
}

/// Gives write access back to the guarded blocks of `[start, end)` and
/// notes them written; true if any was guarded.
fn open(g: &mut Guards, start: usize, end: usize) -> bool {
    if start >= end || (g.protected.is_empty() && g.alias.is_empty()) {
        return false;
    }
    let (first, last) = (start / BLOCK, end.div_ceil(BLOCK));
    // Zero-allocation fast path for single-block writes (every VEH fault in
    // `on_write` and single-piece `writing`/`our_write`) when no aliases exist.
    if first + 1 == last && g.alias.is_empty() {
        if g.protected.remove(&first) {
            PUBLISHED.clear(first);
            g.clean.remove(&first);
            g.dirty.insert(first);
            bump_region_epochs(first * BLOCK, (first + 1) * BLOCK);
            set_block(first, windows_sys::Win32::System::Memory::PAGE_READWRITE);
            return true;
        }
        return false;
    }
    let mut to_open = Vec::new();
    let opened = open_into(g, start, end, &mut to_open);
    open_blocks(to_open);
    opened
}

/// Before our writes into title memory at `ranges` (address, length), all
/// their guarded blocks are given write access back together, one
/// protection change per run of adjoining blocks across all of them; the
/// `writing` of each that follows then finds nothing to open.
///
/// What shaders wrote goes back by 64 KiB piece (927 pieces a frame in
/// one run); opened piece by piece, each protection change waited for the lock
/// over the process's memory map that the title's changes of mapping hold
/// under Wine (`crate::vmcalls`). What it costs: a piece opened ahead whose
/// bytes turn out to need no write counts as written at its copy's next
/// refresh, which then copies it once more.
pub(crate) fn opening(ranges: impl Iterator<Item = (usize, usize)>) {
    // What shaders wrote goes back there: not final any longer
    // (`crate::finals`).
    let ranges: Vec<(usize, usize)> = ranges.collect();
    for &(at, len) in &ranges {
        crate::finals::written(at, len, true);
    }
    let ranges = ranges.into_iter();
    // The byte ranges whose guarded blocks are opened.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut stripes: Vec<usize> = Vec::new();
    for (at, len) in ranges {
        let end = at.saturating_add(len);
        if at < end {
            let s0 = (at / BLOCK) / STRIPE_BLOCKS;
            let s1 = ((end - 1) / BLOCK) / STRIPE_BLOCKS;
            if s1 - s0 + 1 >= BLOCK_STRIPES {
                stripes.extend(0..BLOCK_STRIPES);
            } else {
                stripes.extend((s0..=s1).map(|s| s & (BLOCK_STRIPES - 1)));
            }
        }
        spans.push((at, end));
    }
    let _stripes = lock_block_stripe_list(&mut stripes);
    let mut g = guards_mut();
    // Every opening under one hold (a block taken off the guards here is
    // read-only until `open_blocks` below, and a write to it meanwhile must
    // find the lock held).
    let mut to_open = Vec::new();
    for (a, b) in spans {
        open_into(&mut g, a, b, &mut to_open);
    }
    open_blocks(to_open);
}

/// [`open`]'s notes; the blocks to give write access back to are put in
/// `to_open` if `later`, else opened here one by one.
fn open_into(g: &mut Guards, start: usize, end: usize, to_open: &mut Vec<usize>) -> bool {
    if start >= end || (g.protected.is_empty() && g.alias.is_empty()) {
        return false;
    }
    let (first, last) = (start / BLOCK, end.div_ceil(BLOCK));
    // Single-block fast path (e.g. 64 KiB pieces in `opening`) when `first` is
    // not itself an alias: avoids allocating `blocks` and `shown` `Vec`s.
    if first + 1 == last && (g.alias.is_empty() || !g.alias.contains_key(&first)) {
        if g.protected.remove(&first) {
            PUBLISHED.clear(first);
            g.clean.remove(&first);
            g.dirty.insert(first);
            bump_region_epochs(first * BLOCK, (first + 1) * BLOCK);
            to_open.push(first);
            let _ = release_aliases(g, first);
            return true;
        }
        return false;
    }
    let range = first..last;
    let blocks: Vec<usize> = g.protected.range(range.clone()).copied().collect();
    // Aliases in the range: the guarded blocks whose bytes they show are
    // written as well.
    let shown: Vec<usize> = if g.alias.is_empty() {
        Vec::new()
    } else {
        g.alias.range(range).flat_map(|(_, s)| s.iter().copied()).collect()
    };
    let mut opened = false;
    for block in blocks.into_iter().chain(shown) {
        if g.protected.remove(&block) {
            PUBLISHED.clear(block);
            g.clean.remove(&block);
            g.dirty.insert(block);
            bump_region_epochs(block * BLOCK, (block + 1) * BLOCK);
            // A block we made read-only.
            to_open.push(block);
            opened = true;
        }
        // Written: its aliases need no guard until it is guarded again.
        // Leaving them guarded for a write of ours at the block's own
        // address made the relay's protection changes fewer (one run: about
        // 7,000 a frame to 2,000-2,900) but their time did not fall: the
        // calls it saved were the cheap ones.
        opened |= release_aliases(g, block) > 0;
    }
    opened
}

/// What has to come before a write of ours into title memory `[at, at +
/// len)`: what is final there stops being so, and its guarded blocks are
/// opened. It tells no consumer of the bytes: the parent's `write_told` does,
/// once they are in (the parent's `writing` and `kernel_write_begins` come
/// here with this watch on).
pub(super) fn write_begins(at: usize, len: usize) {
    // Not final any longer (`crate::finals`): the guards see this write.
    crate::finals::written(at, len, false);
    // The length is the title's (`fread`'s size times count, saturated).
    let end = at.saturating_add(len);
    let _stripes = lock_block_stripes(at, end);
    let mut g = guards_mut();
    open(&mut g, at, end);
    #[cfg(feature = "diagnostics")]
    unobserve(at, end);
}

/// [`writing`] and then our own write `write` into title memory `[at, at +
/// len)` (`crate::host::write_mapped` of what shaders wrote), with the
/// guards' lock held from the opening until the bytes are in. `write` may
/// store only runs of the range (`crate::shadow`'s merge of what the card
/// changed): the range is what is told and opened, once.
///
/// Between the two another thread's guarding ([`guard`]: a refresh, the
/// submission's asking) could find the blocks just opened, report them
/// written, and make them read-only again, before our bytes went in.
/// Under Wine the write (a read of our own process into the title page,
/// which checks the page is writable first) then failed, piece by piece,
/// and what the shaders wrote never reached title memory; on Windows the
/// kernel's write goes through a read-only page and no guard sees it, so
/// the copies that took the block before it keep the old bytes. Either
/// way for good: the block stays clean.
pub(crate) fn our_write<R>(at: usize, len: usize, write: impl FnOnce() -> R) -> R {
    // What shaders wrote, put back: not final any longer
    // (`crate::finals`; a title copy done here was told so already).
    crate::finals::written(at, len, true);
    // Buffer objects of `crate::bufobj`'s class there leave it.
    crate::bufobj::layer_writes(at, len);
    // Textures of the title's events (`crate::texevents`) there: what the
    // card wrote through a view of the memory is in title memory only now,
    // so they are counted and uploaded again, as for [`writing`].
    crate::texevents::ours(at, len);
    let end = at.saturating_add(len);
    let _stripes = lock_block_stripes(at, end);
    let mut g = guards_mut();
    open(&mut g, at, end);
    #[cfg(feature = "diagnostics")]
    unobserve(at, end);
    let r = write();
    drop(g);
    drop(_stripes);
    // In the heap fed in the card's memory: the bytes go up to it too.
    crate::heapfeed::layer_wrote(at, len);
    r
}

/// The runtime mapped or unmapped title memory `[at, at + len)`: what it
/// shows is new and read-write, so it is no longer guarded (nor known
/// unmapped).
pub(super) fn title_memory_remapped(at: usize, len: usize) {
    crate::finals::remapped(at, len);
    // This tree's, as in the parent (2026-12-10): placed resources and the
    // title's texture events there are told, and the journal's entries
    // there are queued for pruning (LarpCity PR #3896).
    crate::resource::placed_memory_remapped(at, len);
    crate::texevents::remapped(at, len);
    queue_remapped_pages(at, len);
    #[cfg(feature = "diagnostics")]
    let _counted = crate::vmcalls::remapped(len);
    unguarded(at, len);
}

/// The runtime takes the view over title memory `[at, at + len)` away and
/// maps the same pages again at the same addresses, as a part of another
/// view (Windows cannot cut a mapped view or make one longer: to change a
/// page beside these the runtime takes their view away whole). What the
/// bytes show does not change, for the title or for the card: no placed
/// texture arrives or goes. Only the protection is the new view's, read-write: the
/// guards there are given up, and the views the runtime told us of are
/// forgotten until it tells them again. Called before the view goes.
pub(super) fn title_memory_view_again(at: usize, len: usize) {
    unguarded(at, len);
}

/// [`title_memory_remapped`] and [`title_memory_view_again`]: the views
/// told of `[at, at + len)` are forgotten and its guards given up.
fn unguarded(at: usize, len: usize) {
    if len == 0 {
        return;
    }
    let (first, last) = (at / BLOCK, at.saturating_add(len).div_ceil(BLOCK));
    let range = first..last;
    let _stripes = lock_block_stripes(at, at.saturating_add(len));
    let mut g = guards_mut();
    crate::titleviews::views_gone(at, len);
    PUBLISHED.clear_range(first, last);
    bump_region_epochs(at, at.saturating_add(len));
    g.uncover(first, last);
    g.remap_epoch = g.remap_epoch.wrapping_add(1);
    VIEW_EPOCH.fetch_add(1, Ordering::Release);
    // Other bytes now, with their own protection.
    #[cfg(feature = "diagnostics")]
    if crate::writers::observing() {
        OBSERVED.lock().unwrap_or_else(|e| e.into_inner()).retain(|block, _| !range.contains(block));
    }
    // Single-block fast path (common for `XMemMapPhysicalPagesScatter`
    // single-page remaps): zero `Vec` allocations under `GUARDS`.
    if first + 1 == last {
        g.absent.remove(&first);
        g.views.remove(&first);
        if !g.hot.is_empty() {
            g.hot.remove(&first);
        }
        if !g.guarded_at.is_empty() {
            g.guarded_at.remove(&first);
        }
        if g.protected.remove(&first) {
            g.clean.remove(&first);
            let _opened = release_aliases(&mut g, first);
            #[cfg(feature = "diagnostics")]
            crate::vmcalls::aliases_released(_opened);
        }
        if !g.alias.is_empty()
            && let Some(shown) = g.alias.remove(&first)
        {
            for block in shown {
                if let Some(set) = g.alias_of.get_mut(&block) {
                    set.remove(&first);
                    if set.is_empty() {
                        g.alias_of.remove(&block);
                    }
                }
            }
        }
        return;
    }
    if !g.absent.is_empty() {
        let absent: Vec<usize> = g.absent.range(range.clone()).copied().collect();
        for block in absent {
            g.absent.remove(&block);
        }
    }
    if !g.views.is_empty() {
        let views: Vec<usize> = g.views.range(range.clone()).copied().collect();
        for block in views {
            g.views.remove(&block);
        }
    }
    if !g.hot.is_empty() || !g.guarded_at.is_empty() {
        let gone: Vec<usize> = g.hot.range(range.clone()).map(|(&b, _)| b).collect();
        for block in gone {
            g.hot.remove(&block);
        }
        let gone: Vec<usize> = g.guarded_at.range(range.clone()).map(|(&b, _)| b).collect();
        for block in gone {
            g.guarded_at.remove(&block);
        }
    }
    if !g.protected.is_empty() {
        let blocks: Vec<usize> = g.protected.range(range.clone()).copied().collect();
        for block in blocks {
            g.protected.remove(&block);
            g.clean.remove(&block);
            // Its aliases elsewhere still show the old pages, read-only by us.
            let _opened = release_aliases(&mut g, block);
            #[cfg(feature = "diagnostics")]
            crate::vmcalls::aliases_released(_opened);
        }
    }
    // Aliases mapped anew here are read-write and show other bytes now.
    if !g.alias.is_empty() {
        let aliases: Vec<usize> = g.alias.range(range).map(|(&a, _)| a).collect();
        for a in aliases {
            for block in g.alias.remove(&a).unwrap_or_default() {
                if let Some(set) = g.alias_of.get_mut(&block) {
                    set.remove(&a);
                    if set.is_empty() {
                        g.alias_of.remove(&block);
                    }
                }
            }
        }
    }
}

/// Opens a single unaliased guarded `block`, releasing `GUARDS` before calling
/// `VirtualProtect` while caller holds `BLOCK_LOCKS[stripe_idx]`.
fn open_unaliased_block(
    mut g: std::sync::RwLockWriteGuard<'static, Guards>,
    block: usize,
    stripe_idx: usize,
) {
    PUBLISHED.clear(block);
    g.clean.remove(&block);
    g.dirty.insert(block);
    faulted(&mut g, block);
    OFF_LOCK_OPEN[stripe_idx].fetch_add(1, Ordering::SeqCst);
    drop(g);
    let _ = set_block(block, windows_sys::Win32::System::Memory::PAGE_READWRITE);
    bump_region_epochs(block * BLOCK, (block + 1) * BLOCK);
    OFF_LOCK_OPEN[stripe_idx].fetch_sub(1, Ordering::Release);
}

/// Opens a guarded block at `at` (or returns `true` if another thread already
/// made it read-write). Returns `(handled, guard_fault, observed_fault)`.
fn try_open_guarded_inner(at: usize) -> (bool, bool, bool) {
    let block = at / BLOCK;
    let stripe_idx = block_stripe(block);
    // Preserve `BLOCK_LOCKS -> GUARDS` across re-check, VirtualProtect, and writable().
    let _stripe = BLOCK_LOCKS[stripe_idx]
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    #[allow(unused_mut)]
    let mut observed_any = false;
    for _ in 0..2 {
        let mut g = guards_mut();
        #[cfg(feature = "diagnostics")]
        {
            observed_any |= unobserve(at, at + 1);
        }
        let is_aliased = g.alias.contains_key(&block) || g.alias_of.contains_key(&block);
        if is_aliased {
            if open(&mut g, at, at + 1) {
                faulted(&mut g, block);
                return (true, true, observed_any);
            }
            drop(g);
            if observed_any {
                return (true, false, true);
            }
            if writable(at) {
                return (true, false, false);
            }
            return (false, false, false);
        }
        if g.protected.remove(&block) {
            open_unaliased_block(g, block, stripe_idx);
            return (true, true, observed_any);
        }
        drop(g);
        if observed_any {
            return (true, false, true);
        }
        if writable(at) {
            return (true, false, false);
        }
    }
    (false, false, false)
}

#[cfg(test)]
pub(crate) fn try_open_guarded(at: usize) -> bool {
    let (handled, guard_fault, _) = try_open_guarded_inner(at);
    #[cfg(feature = "diagnostics")]
    if guard_fault {
        crate::copystat::add(crate::copystat::C::GuardFaults, 1);
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = guard_fault;
    handled
}

/// Registers the handler that takes writes to guarded blocks, once, ahead
/// of the crash reporter's.
fn install() {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH,
        EXCEPTION_POINTERS,
    };
    unsafe extern "system" fn on_write(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        let r = unsafe { &*(*info).ExceptionRecord };
        const WRITE: usize = 1;
        if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS
            || r.NumberParameters < 2
            || r.ExceptionInformation[0] != WRITE
        {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let at = r.ExceptionInformation[1];
        let _noted = crate::stall::doing(crate::stall::Doing::Handler, at as u64);
        let (handled, guard_fault, observed_fault) = try_open_guarded_inner(at);
        #[cfg(feature = "diagnostics")]
        {
            if guard_fault {
                crate::copystat::add(crate::copystat::C::GuardFaults, 1);
                *FAULTED.lock().unwrap_or_else(|e| e.into_inner()).entry(at / BLOCK).or_insert(0) += 1;
            }
            if guard_fault || observed_fault {
                // SAFETY: the system passes the faulting thread's context.
                crate::writers::fault(unsafe { (*info).ContextRecord }, at);
            }
        }
        #[cfg(not(feature = "diagnostics"))]
        let _ = (guard_fault, observed_fault);
        if handled {
            EXCEPTION_CONTINUE_EXECUTION
        } else {
            EXCEPTION_CONTINUE_SEARCH
        }
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: the handler only touches our guard state and protections.
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(on_write));
    });
}

/// A refresh asked about title memory `[start, end)`: with
/// `crate::writers::observing`, its blocks that are not view memory (which
/// has its guards) are made read-only until their next write.
///
/// A write the kernel makes for the title into such a block fails, as into
/// a guarded one; the runtime's own are announced ([`writing`]), and one
/// that races a refresh on another thread can still find the block
/// read-only again.
#[cfg(feature = "diagnostics")]
pub(crate) fn observe(start: usize, end: usize) {
    use windows_sys::Win32::System::Memory::{PAGE_READONLY, PAGE_READWRITE, VirtualProtect};
    if !crate::writers::observing() || start >= end {
        return;
    }
    let g = guards_read();
    let mut observed = OBSERVED.lock().unwrap_or_else(|e| e.into_inner());
    for block in start / BLOCK..end.div_ceil(BLOCK) {
        if g.protected.contains(&block) || g.absent.contains(&block) || g.views.contains(&block) || observed.contains_key(&block) {
            continue;
        }
        wait_off_lock_open_range(block, block + 1);
        let mut old = 0;
        // SAFETY: title memory; only its protection changes.
        if unsafe { VirtualProtect((block * BLOCK) as *const _, BLOCK, PAGE_READONLY, &mut old) } == 0 {
            continue;
        }
        if old == PAGE_READWRITE {
            observed.insert(block, old);
        } else {
            // Not plain read-write memory: as it was.
            // SAFETY: as above.
            unsafe { VirtualProtect((block * BLOCK) as *const _, BLOCK, old, &mut old) };
        }
    }
}

/// Gives the blocks of `[start, end)` made read-only by [`observe`] their
/// protection back; whether any was.
#[cfg(feature = "diagnostics")]
fn unobserve(start: usize, end: usize) -> bool {
    use windows_sys::Win32::System::Memory::VirtualProtect;
    if !crate::writers::observing() {
        return false;
    }
    let mut observed = OBSERVED.lock().unwrap_or_else(|e| e.into_inner());
    let blocks: Vec<(usize, u32)> = observed.range(start / BLOCK..end.div_ceil(BLOCK)).map(|(&b, &p)| (b, p)).collect();
    for &(block, protection) in &blocks {
        observed.remove(&block);
        let mut old = 0;
        // SAFETY: title memory; only its protection changes.
        unsafe { VirtualProtect((block * BLOCK) as *const _, BLOCK, protection, &mut old) };
    }
    !blocks.is_empty()
}

// Vodka's tests of this watch (7bb2154), and after them this tree's for
// what it added (2026-12-10).
#[cfg(test)]
mod watch_tests {
    use super::super::accessible;
    use super::*;
    use std::sync::{Arc, Barrier, Mutex};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Memory::{
        CreateFileMappingW, FILE_MAP_ALL_ACCESS, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
    };

    /// Serializes tests that touch `AHEAD` state or install/exercise `MEM_MAPPED` views.
    static WATCH_TEST_LOCK: Mutex<()> = Mutex::new(());

    struct MappedView {
        mapping: windows_sys::Win32::Foundation::HANDLE,
        base: usize,
        len: usize,
    }

    impl MappedView {
        fn new(blocks: usize) -> Self {
            let len = blocks * BLOCK;
            // SAFETY: creates an anonymous page-file-backed section and maps a read-write view.
            unsafe {
                let mapping = CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    std::ptr::null(),
                    PAGE_READWRITE,
                    0,
                    len as u32,
                    std::ptr::null(),
                );
                assert!(!mapping.is_null(), "CreateFileMappingW failed");
                let view = MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, len);
                assert!(!view.Value.is_null(), "MapViewOfFile failed");
                Self {
                    mapping,
                    base: view.Value as usize,
                    len,
                }
            }
        }
    }

    impl Drop for MappedView {
        fn drop(&mut self) {
            unguarded(self.base, self.len);
            let first = self.base / PAGE;
            let last = (self.base + self.len).div_ceil(PAGE);
            journal_clear_range(first, last);
            // SAFETY: handle and view came from CreateFileMappingW / MapViewOfFile.
            unsafe {
                UnmapViewOfFile(windows_sys::Win32::System::Memory::MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: self.base as *mut _,
                });
                CloseHandle(self.mapping);
            }
        }
    }

    #[test]
    fn journal_striping_records_and_reads_across_64mib_boundary() {
        let base_page = 0x20_0000usize;
        let boundary = ((base_page >> JOURNAL_PAGE_STRIPE_SHIFT) + 1) << JOURNAL_PAGE_STRIPE_SHIFT;
        let first = boundary - 2;
        let last = boundary + 3;
        journal_clear_range(first, last);
        let pages = [(first, 0x0001u16), (boundary - 1, 0x0010), (boundary, 0x0100), (last - 1, 0x8000)];
        let read = journal_record_and_read(&pages, 77, first, last, true);
        assert_eq!(
            read,
            vec![(first, 77), (boundary - 1, 77), (boundary, 77), (last - 1, 77)]
        );
        let read2 = journal_read_range(first, last);
        assert_eq!(read2, read);
        journal_clear_range(first, last);
    }

    #[test]
    fn subpages_accumulate_and_conservatively_promote_on_whole_page_write() {
        let first = 0x30_0000usize;
        let last = first + 2;
        journal_clear_range(first, last);
        assert!(dirty4k());

        let _ = journal_record_and_read(&[(first, 0x0002)], 10, first, last, true);
        // Same asking ORs sub-page bits instead of clobbering.
        let _ = journal_record_and_read(&[(first, 0x0040)], 10, first, last, true);
        let subs = subpages(first * PAGE, last * PAGE);
        assert_eq!(subs, vec![(first, 10, 0, 0x0042)]);

        // New asking sets prev_ask = 10 and resets mask to newly reported bits.
        let _ = journal_record_and_read(&[(first, 0x0008)], 11, first, last, true);
        let subs = subpages(first * PAGE, last * PAGE);
        assert_eq!(subs, vec![(first, 11, 10, 0x0008)]);

        // Non-kernel write must conservatively promote mask to u16::MAX (`0xFFFF`).
        journal_record_range(first, last, 12);
        let subs = subpages(first * PAGE, last * PAGE);
        assert_eq!(subs, vec![(first, 12, 11, u16::MAX)]);

        // Non-kernel `kernel_sub = false` record on second page also promotes existing entry to 0xFFFF.
        let _ = journal_record_and_read(&[(first + 1, 0x0001)], 13, first, last, true);
        let _ = journal_record_and_read(&[(first + 1, 0x0004)], 14, first, last, false);
        let subs = subpages(first * PAGE, last * PAGE);
        assert_eq!(
            subs,
            vec![(first, 12, 11, u16::MAX), (first + 1, 14, 13, u16::MAX)]
        );
        journal_clear_range(first, last);
    }

    #[test]
    fn ahead_partition_point_and_clean_ahead_or_journal() {
        let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let first = 0x40_0000usize;
        let last = first + 4;
        journal_clear_range(first, last);

        let mut intervals = vec![(first + 2, first + 4), (first, first + 2), (first + 10, first + 12)];
        merge_page_intervals(&mut intervals);
        assert_eq!(intervals, vec![(first, first + 4), (first + 10, first + 12)]);
        assert!(ahead_contains(&intervals, first, first + 4));
        assert!(ahead_contains(&intervals, first + 10, first + 12));
        assert!(!ahead_contains(&intervals, first, first + 5));
        assert!(!ahead_contains(&intervals, first + 4, first + 11));

        let prev = {
            let mut a = AHEAD.write().unwrap_or_else(|e| e.into_inner());
            let old = (
                std::mem::replace(&mut a.ranges, intervals),
                a.asked,
                a.kept,
                AHEAD_ACTIVE.load(Ordering::Acquire),
            );
            a.asked = 50;
            a.kept = false;
            AHEAD_ACTIVE.store(true, Ordering::Release);
            old
        };

        let _ = journal_record_and_read(&[(first + 1, 0x0001)], 40, first, last, true);
        let ep = clean_ahead_or_journal(first * PAGE, last * PAGE, 45, None)
            .expect("no write newer than 45 should hit fast path");
        assert_eq!(
            clean_ahead_or_journal(first * PAGE, last * PAGE, 45, Some(ep)),
            Some(ep)
        );
        // Unrelated page bump leaves [first, last) epoch intact.
        assert!(clean_ahead_or_journal(first * PAGE, last * PAGE, 45, Some(ep)).is_some());
        // Write inside [first, last) newer than 45 invalidates both epoch and clean check.
        let _ = journal_record_and_read(&[(first + 2, 0x0001)], 46, first, last, true);
        assert!(clean_ahead_or_journal(first * PAGE, last * PAGE, 45, Some(ep)).is_none());

        {
            let mut a = AHEAD.write().unwrap_or_else(|e| e.into_inner());
            a.ranges = prev.0;
            a.asked = prev.1;
            a.kept = prev.2;
            AHEAD_ACTIVE.store(prev.3, Ordering::Release);
        }
        journal_clear_range(first, last);
    }

    #[test]
    fn clean_guarded_and_concurrent_veh_unaliased_writes_do_not_race() {
        let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        LIGHT_REFRESH_HERE.set(Some(true));
        let view = MappedView::new(3);
        let start = view.base;
        let end = start + view.len;

        // First refresh discovers MEM_MAPPED view, guards all 3 blocks, and publishes them.
        let (ask1, w1) = writes_guarded_marked(start, end, None).expect("MEM_MAPPED view");
        assert_eq!(w1.len(), 3);
        assert!(PUBLISHED.all(start / BLOCK, end / BLOCK));
        let ep = clean_guarded_or_journal(start, end, ask1, None)
            .expect("clean guarded range must satisfy clean_guarded_or_journal");
        assert_eq!(
            clean_guarded_or_journal(start, end, ask1, Some(ep)),
            Some(ep)
        );

        // Hammer concurrent VEH faults across 8 threads hitting the EXACT SAME 64 KiB block (block 0)
        // plus block 2 across multiple rounds. Every fault must succeed cleanly under BLOCK_LOCKS!
        for round in 0..8usize {
            let barrier = Arc::new(Barrier::new(8));
            let mut handles = Vec::with_capacity(8);
            for tid in 0..8usize {
                let b = Arc::clone(&barrier);
                let addr0 = start + (tid * 64);
                let addr2 = start + 2 * BLOCK + (tid * 64);
                handles.push(std::thread::spawn(move || {
                    b.wait();
                    // SAFETY: writes into mapped RW/guarded view handled by our installed VEH.
                    unsafe {
                        std::ptr::write_volatile(addr0 as *mut u64, (round as u64) << 16 | tid as u64);
                        std::ptr::write_volatile(addr2 as *mut u64, (round as u64) << 16 | tid as u64);
                    }
                    assert!(writable(addr0));
                    assert!(writable(addr2));
                }));
            }
            for h in handles {
                h.join().expect("VEH thread panicked or faulted unhandled");
            }

            assert!(clean_guarded_or_journal(start, end, ask1, Some(ep)).is_none());
            let (ask_round, w_round) = writes_guarded_marked(start, end, None).expect("view");
            let pages: Vec<usize> = w_round.into_iter().filter(|&(_, a)| a == ask_round).map(|(p, _)| p).collect();
            assert_eq!(pages, vec![start / PAGE, start / PAGE + 2]);
            assert!(PUBLISHED.all(start / BLOCK, end / BLOCK));
        }

        // Also test simultaneous direct `try_open_guarded` calls on the same block.
        let fault_addr = start + BLOCK + 128;
        unsafe {
            // Trigger block 1 back to PAGE_READWRITE, then ensure clean & re-protected first:
            std::ptr::write_volatile(fault_addr as *mut u8, 1);
        }
        let _ = writes_guarded_marked(start, end, None).expect("view");
        let barrier = Arc::new(Barrier::new(6));
        let mut handles = Vec::with_capacity(6);
        for _ in 0..6 {
            let b = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                b.wait();
                assert!(try_open_guarded(fault_addr));
                assert!(writable(fault_addr));
            }));
        }
        for h in handles {
            h.join().expect("concurrent try_open_guarded failed");
        }

        LIGHT_REFRESH_HERE.set(None);
    }

    #[test]
    fn arm_stripes_off_lock_does_not_undo_already_protected_or_aliased_block() {
        let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        LIGHT_REFRESH_HERE.set(Some(true));
        let view = MappedView::new(2);
        let b0 = view.base / BLOCK;
        let b1 = b0 + 1;
        let p0 = view.base / PAGE;

        let _ = writes_guarded_marked(view.base, view.base + view.len, None).expect("MEM_MAPPED view");
        assert!(!writable(view.base) && accessible(view.base, false));
        assert!(!writable(b1 * BLOCK) && accessible(b1 * BLOCK, false));

        let (epoch, snap_view) = {
            let g = guards_read();
            assert!(g.protected.contains(&b0) && g.clean.contains(&b0));
            (g.remap_epoch, VIEW_EPOCH.load(Ordering::Acquire))
        };

        // Simulate a concurrent/duplicate arm_stripes_off_lock on already-protected block b0:
        // must enter the `else` branch without pushing b0 to `to_undo` or reverting to PAGE_READWRITE.
        let mut written = Vec::new();
        arm_stripes_off_lock(&[(b0, b0 + 1)], epoch, snap_view, &mut written);
        assert_eq!(written, vec![p0]);
        assert!(!writable(view.base) && accessible(view.base, false));
        assert!(PUBLISHED.all(b0, b0 + 1));
        {
            let g = guards_read();
            assert!(g.protected.contains(&b0));
            assert!(g.clean.contains(&b0));
        }

        // Also verify an aliased block in `g.alias` is never reverted to PAGE_READWRITE.
        {
            let mut g = guards_mut();
            g.protected.remove(&b1);
            g.clean.remove(&b1);
            g.dirty.remove(&b1);
            g.alias.entry(b1).or_default().insert(b0);
            g.alias_of.entry(b0).or_default().insert(b1);
        }
        written.clear();
        arm_stripes_off_lock(&[(b1, b1 + 1)], epoch, snap_view, &mut written);
        assert_eq!(written, vec![b1 * BLOCK / PAGE]);
        assert!(!writable(b1 * BLOCK) && accessible(b1 * BLOCK, false));
        {
            let mut g = guards_mut();
            g.alias.remove(&b1);
            if let Some(set) = g.alias_of.get_mut(&b0) {
                set.remove(&b1);
                if set.is_empty() {
                    g.alias_of.remove(&b0);
                }
            }
            g.protected.insert(b1);
            g.clean.insert(b1);
        }

        // Verify stale epoch on an unguarded, unaliased block DOES restore PAGE_READWRITE.
        assert!(try_open_guarded(view.base));
        assert!(writable(view.base));
        written.clear();
        arm_stripes_off_lock(&[(b0, b0 + 1)], epoch.wrapping_sub(1), snap_view, &mut written);
        assert!(writable(view.base));

        // Concurrent arm_stripes_off_lock race across multiple threads must leave protected blocks read-only.
        for _ in 0..8 {
            assert!(try_open_guarded(view.base) || writable(view.base));
            {
                let mut g = guards_mut();
                g.protected.remove(&b0);
                g.clean.remove(&b0);
                g.dirty.insert(b0);
            }
            let (ep, sv) = (guards_read().remap_epoch, VIEW_EPOCH.load(Ordering::Acquire));
            let barrier = Arc::new(Barrier::new(4));
            let mut handles = Vec::with_capacity(4);
            for _ in 0..4 {
                let b = Arc::clone(&barrier);
                handles.push(std::thread::spawn(move || {
                    b.wait();
                    let mut w = Vec::new();
                    arm_stripes_off_lock(&[(b0, b0 + 1)], ep, sv, &mut w);
                }));
            }
            for h in handles {
                h.join().expect("concurrent arm_stripes_off_lock thread panicked");
            }
            assert!(!writable(view.base) && accessible(view.base, false));
            let g = guards_read();
            assert!(g.protected.contains(&b0) && g.clean.contains(&b0));
        }

        LIGHT_REFRESH_HERE.set(None);
    }

    #[test]
    fn a_reused_list_holds_only_the_writes_of_the_last_asking() {
        // vodka 0.8.0 (skuza-oss/vodka#4270): every way an asking ends
        // leaves in a reused list what it leaves in a new one.
        const STALE: (usize, u64) = (usize::MAX, u64::MAX);
        let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        LIGHT_REFRESH_HERE.set(Some(true));
        let view = MappedView::new(3);
        let (start, end) = (view.base, view.base + view.len);
        let page = start / PAGE;
        let pages = |out: &[(usize, u64)]| out.iter().map(|w| w.0).collect::<Vec<_>>();
        let mut out = vec![STALE; 64];
        let (at, capacity) = (out.as_ptr(), out.capacity());

        // The first asking guards the blocks and finds all of them written.
        let mut marks = Vec::new();
        let now = writes_guarded_marked_into(start, end, Some(&mut marks), &mut out).expect("view");
        assert_eq!(out, [(page, now), (page + 1, now), (page + 2, now)]);
        assert!(!marks.is_empty());

        // Published as clean: the journal alone, by both ways in.
        let first = out.clone();
        out.fill(STALE);
        assert!(writes_guarded_marked_into(start, end, None, &mut out).expect("view") > now);
        assert_eq!(out, first);
        out.fill(STALE);
        assert!(writes_marked_into(start, end, true, None, &mut out).expect("view") > now);
        assert_eq!(out, first);
        // Fewer pages than the use before.
        assert!(writes_marked_into(start + PAGE, start + 2 * PAGE, true, None, &mut out).is_some());
        assert_eq!(pages(&out), [page + 1]);

        // A block written since is open again: found through the guards.
        // SAFETY: inside the mapped view; its guard is opened by the handler.
        unsafe { std::ptr::write_volatile((start + PAGE) as *mut u8, 1) };
        out.fill(STALE);
        let later = writes_marked_into(start, end, true, None, &mut out).expect("view");
        assert_eq!(out, [(page, now), (page + 1, later), (page + 2, now)]);

        // Light refresh off: the guards are asked and none was opened.
        LIGHT_REFRESH_HERE.set(Some(false));
        let before = out.clone();
        out.fill(STALE);
        assert!(writes_guarded_marked_into(start, end, None, &mut out).is_some());
        assert_eq!(out, before);
        assert_eq!(writes_guarded_marked(start, end, None).expect("view").1, before);
        LIGHT_REFRESH_HERE.set(Some(true));

        // Nothing asked, and nothing that can say: empty, not the last use's.
        out.push(STALE);
        assert!(writes_guarded_marked_into(start, start, None, &mut out).is_some());
        assert!(out.is_empty());
        out.push(STALE);
        assert!(writes_marked_into(start, start, true, None, &mut out).is_some());
        assert!(out.is_empty());
        let heap = vec![0u8; 4 * PAGE];
        let inside = (heap.as_ptr() as usize).next_multiple_of(PAGE);
        out.push(STALE);
        assert_eq!(writes_marked_into(inside, inside + PAGE, false, None, &mut out), None);
        assert!(out.is_empty());
        assert_eq!((out.as_ptr(), out.capacity()), (at, capacity));
        LIGHT_REFRESH_HERE.set(None);
    }

    #[test]
    fn writes_guarded_marked_waits_for_pending_journal_notes() {
        let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        LIGHT_REFRESH_HERE.set(Some(false));
        let view = MappedView::new(2);
        let b0 = view.base / BLOCK;
        let b1 = b0 + 1;
        let p0 = view.base / PAGE;
        let p1 = p0 + 1;
        let end = view.base + view.len;

        // Establish initial guarded clean state on [b0, b1+1).
        let _ = writes_guarded_marked(view.base, end, None).expect("MEM_MAPPED view");

        // Case 1: guarded.is_empty() branch must wait for overlapping PendingNote before reading JOURNALS.
        let note = PendingNote::acquire_for_pages(&[p0]).expect("pending note");
        let started = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let started_t = Arc::clone(&started);
        let done_t = Arc::clone(&done);
        let handle = std::thread::spawn(move || {
            LIGHT_REFRESH_HERE.set(Some(false));
            started_t.store(true, Ordering::Release);
            let res = writes_guarded_marked(view.base, view.base + BLOCK, None).expect("view");
            done_t.store(true, Ordering::Release);
            LIGHT_REFRESH_HERE.set(None);
            res
        });

        while !started.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(
            !done.load(Ordering::Acquire),
            "writes_guarded_marked returned stale JOURNALS while PendingNote was active"
        );

        let write_ask1 = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = journal_record_and_read_marked(&[(p0, u16::MAX)], write_ask1, 0, 0, false, None);
        drop(note);

        let (ask_after1, out1) = handle.join().expect("worker panicked");
        assert!(done.load(Ordering::Acquire));
        assert!(ask_after1 > write_ask1);
        assert!(out1.contains(&(p0, write_ask1)));

        // Case 2: non-empty guarded branch drops its own PendingNote before waiting for peer PendingNote
        // (no self-deadlock) and reads both its own and the peer's journal entries.
        assert!(try_open_guarded(b1 * BLOCK));
        let note2 = PendingNote::acquire_for_pages(&[p0]).expect("pending note 2");
        let started2 = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done2 = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let started2_t = Arc::clone(&started2);
        let done2_t = Arc::clone(&done2);
        let handle2 = std::thread::spawn(move || {
            LIGHT_REFRESH_HERE.set(Some(false));
            started2_t.store(true, Ordering::Release);
            let res = writes_guarded_marked(view.base, end, None).expect("view");
            done2_t.store(true, Ordering::Release);
            LIGHT_REFRESH_HERE.set(None);
            res
        });

        while !started2.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(
            !done2.load(Ordering::Acquire),
            "non-empty guarded branch returned before overlapping PendingNote drained"
        );

        let write_ask2 = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = journal_record_and_read_marked(&[(p0, u16::MAX)], write_ask2, 0, 0, false, None);
        drop(note2);

        let (ask_after2, out2) = handle2.join().expect("worker 2 panicked");
        assert!(done2.load(Ordering::Acquire));
        assert!(out2.contains(&(p0, write_ask2)));
        assert!(out2.contains(&(p1, ask_after2)));

        LIGHT_REFRESH_HERE.set(None);
    }

    #[test]
    fn wait_off_lock_open_range_drains_active_stripes() {
        let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let block = 100usize;
        let stripe = block_stripe(block);
        let other_block = block + STRIPE_BLOCKS;

        // Unrelated stripe returns immediately even while `stripe` is active.
        OFF_LOCK_OPEN[stripe].fetch_add(1, Ordering::SeqCst);
        wait_off_lock_open_range(other_block, other_block + 1);

        // Overlapping wait_off_lock_open_range blocks until OFF_LOCK_OPEN[stripe] drains to 0.
        let started = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let drained = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let started_t = Arc::clone(&started);
        let drained_t = Arc::clone(&drained);
        let h1 = std::thread::spawn(move || {
            started_t.store(true, Ordering::Release);
            wait_off_lock_open_range(block, block + 1);
            drained_t.store(true, Ordering::Release);
        });
        while !started.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(!drained.load(Ordering::Acquire));
        OFF_LOCK_OPEN[stripe].fetch_sub(1, Ordering::Release);
        h1.join().expect("drain thread panicked");
        assert!(drained.load(Ordering::Acquire));

        // Wide range (>= BLOCK_STRIPES stripes) drains all slots including the last stripe.
        let wide_stripe = BLOCK_STRIPES - 1;
        OFF_LOCK_OPEN[wide_stripe].fetch_add(1, Ordering::SeqCst);
        let drained_wide = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let drained_wide_t = Arc::clone(&drained_wide);
        let h_wide = std::thread::spawn(move || {
            wait_off_lock_open_range(0, BLOCK_STRIPES * STRIPE_BLOCKS + 1);
            drained_wide_t.store(true, Ordering::Release);
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(!drained_wide.load(Ordering::Acquire));
        OFF_LOCK_OPEN[wide_stripe].fetch_sub(1, Ordering::Release);
        h_wide.join().expect("wide drain thread panicked");
        assert!(drained_wide.load(Ordering::Acquire));

        // End-to-end: protect() must wait for active OFF_LOCK_OPEN before VirtualProtect(PAGE_READONLY).
        let view = MappedView::new(1);
        let vb = view.base / BLOCK;
        let vs = block_stripe(vb);
        OFF_LOCK_OPEN[vs].fetch_add(1, Ordering::SeqCst);
        let p_started = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let p_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let p_started_t = Arc::clone(&p_started);
        let p_done_t = Arc::clone(&p_done);
        let h_prot = std::thread::spawn(move || {
            p_started_t.store(true, Ordering::Release);
            let mut g = guards_mut();
            protect(&mut g, vb, vb + 1);
            p_done_t.store(true, Ordering::Release);
        });
        while !p_started.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(
            !p_done.load(Ordering::Acquire),
            "protect() did not drain OFF_LOCK_OPEN before protecting"
        );
        let _ = set_block(vb, PAGE_READWRITE);
        OFF_LOCK_OPEN[vs].fetch_sub(1, Ordering::Release);
        h_prot.join().expect("protect thread panicked");
        assert!(p_done.load(Ordering::Acquire));
        assert!(!writable(view.base) && accessible(view.base, false));
    }

    // Ours from here (2026-12-10).

    /// The parent's pruning rule, for one journal of this watch, with the
    /// horizon: an entry noted after the copies were gathered stays.
    #[test]
    fn prune_pages_drops_remapped_and_taken_entries_and_keeps_what_was_noted_since() {
        let mut pages = BTreeMap::from([
            (10usize, 50u64), // under the copy [10, 20) that took its pages at 60 or later: dropped
            (12, 80),         // under it, written after 60: kept
            (15, 70),         // remapped at 75, written before: dropped whatever the copy took
            (16, 90),         // remapped at 75, written after, and after 60: kept
            (30, 40),         // under no copy: dropped
            (40, 15),         // under no copy that took a page yet: dropped
            (50, 10),         // under a copy whose state is not known (0): kept
            (60, 200),        // under no copy known, noted after the horizon: kept
        ]);
        let remaps = [(14, 18, 75)];
        let active = [(10, 20, 60), (48, 55, 0)];
        let mut removed = Vec::new();
        prune_pages(&mut pages, &remaps, &active, 100, Some(&mut removed));
        assert_eq!(
            pages.into_iter().collect::<Vec<_>>(),
            [(12, 80), (16, 90), (50, 10), (60, 200)]
        );
        assert_eq!(removed, [10, 15, 30, 40]);
    }

    /// Remapped ranges that touch under one asking are one range; a full
    /// list takes no more, and never becomes one range over pages between.
    #[test]
    fn remapped_ranges_are_joined_and_a_full_list_takes_no_more() {
        let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let take = || std::mem::take(&mut *PENDING_REMAPS.lock().unwrap_or_else(|e| e.into_inner()));
        let before = take();
        queue_remapped_pages(10 * PAGE, 2 * PAGE);
        queue_remapped_pages(12 * PAGE, PAGE);
        queue_remapped_pages(40 * PAGE, PAGE);
        queue_remapped_pages(50 * PAGE, 0);
        let got: Vec<(usize, usize)> = take().into_iter().map(|r| (r.0, r.1)).collect();
        assert_eq!(got, [(10, 13), (40, 41)]);
        for i in 0..PENDING_REMAPS_MOST + 8 {
            queue_remapped_pages((1000 + 2 * i) * PAGE, PAGE);
        }
        let full = take();
        assert_eq!(full.len(), PENDING_REMAPS_MOST);
        assert!(full.iter().all(|r| r.1 - r.0 == 1));
        *PENDING_REMAPS.lock().unwrap_or_else(|e| e.into_inner()) = before;
    }

    /// `writes_into` and `asked_any`, as the parent's callers use them:
    /// from the journals when the asking ahead covers the range, across a
    /// stripe boundary.
    #[test]
    fn writes_into_and_asked_any_answer_from_the_journals_under_an_asking_ahead() {
        let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let boundary = ((0x50_0000usize >> JOURNAL_PAGE_STRIPE_SHIFT) + 1) << JOURNAL_PAGE_STRIPE_SHIFT;
        let (first, last) = (boundary - 2, boundary + 2);
        journal_clear_range(first, last);
        let prev = {
            let mut a = AHEAD.write().unwrap_or_else(|e| e.into_inner());
            let old = (std::mem::replace(&mut a.ranges, vec![(first, last)]), a.asked, a.kept, AHEAD_ACTIVE.load(Ordering::Acquire));
            a.asked = 60;
            a.kept = false;
            AHEAD_ACTIVE.store(true, Ordering::Release);
            old
        };
        let _ = journal_record_and_read(&[(boundary - 1, 0x0001), (boundary, 0x0001)], 55, 0, 0, true);

        // Not covered by the asking ahead: no answer from the journals.
        assert_eq!(asked_any(first * PAGE, (last + 1) * PAGE, |_, _| true), None);
        // Covered: every stripe is looked at.
        assert_eq!(asked_any(first * PAGE, last * PAGE, |_, w| w > 55), Some(false));
        assert_eq!(asked_any(first * PAGE, last * PAGE, |p, w| p == boundary && w == 55), Some(true));
        let mut out = vec![(1usize, 1u64)];
        assert_eq!(writes_into(first * PAGE, last * PAGE, &mut out), Some(60));
        assert_eq!(out, [(boundary - 1, 55), (boundary, 55)]);

        {
            let mut a = AHEAD.write().unwrap_or_else(|e| e.into_inner());
            a.ranges = prev.0;
            a.asked = prev.1;
            a.kept = prev.2;
            AHEAD_ACTIVE.store(prev.3, Ordering::Release);
        }
        journal_clear_range(first, last);
    }

    /// The counters behind `region_epoch` start at 0 here and are read as
    /// one more: a range nothing touched has the hash a table of ones gives,
    /// and a touch moves it.
    #[test]
    fn region_epochs_read_as_one_more_than_they_count() {
        // Blocks whose counters (the address's bits 16 to 35) no other test
        // here shares: those use pages at round numbers.
        let at = 0x7_1234_0000usize;
        let (start, end) = (at, at + 3 * PAGE);
        let ones = (0..3).fold(0u64, |h, _| h.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(1));
        assert_eq!(region_epoch(start, end), ones);
        assert_eq!(region_epoch(start, start), 0);
        bump_region_epochs(start + PAGE, start + PAGE + 1);
        assert_ne!(region_epoch(start, end), ones);
        assert_eq!(region_epoch(start, start + PAGE), 1);
        assert_eq!(region_epoch(start + PAGE, start + 2 * PAGE), 2);
    }

    /// Against real write-watched memory (vodka's tests cover the guards
    /// and the journals, not the kernel's write watch): the kernel's answer
    /// is noted per 64 KiB page with its 4 KiB pages; a later asking names
    /// the one before; under a submission's one asking the journals answer
    /// and the kernel is left alone, so a write of the title's waits for
    /// the next asking while a write of ours told to the journal counts at
    /// once.
    #[test]
    fn write_watched_memory_is_asked_noted_and_answered_from_the_journals() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, VirtualAlloc, VirtualFree};
        /// `MEM_WRITE_WATCH` (the bindings here do not name it).
        const MEM_WRITE_WATCH: u32 = 0x0020_0000;
        const K4: usize = 4096;
        let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let len = 4 * PAGE;
        // SAFETY: memory of this test's own, given back below.
        let base = unsafe {
            VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH, PAGE_READWRITE) as usize
        };
        assert_ne!(base, 0, "VirtualAlloc with write watching failed");
        assert_eq!(base % PAGE, 0);
        let (start, end) = (base, base + len);
        let first = base / PAGE;
        journal_clear_range(first, first + 4);
        // SAFETY: inside the allocation.
        let write = |at: usize, value: u8| unsafe { (at as *mut u8).write_volatile(value) };

        // Nothing written yet.
        let (ask0, w0) = writes_marked(start, end, false, None).expect("write-watched memory");
        assert!(w0.is_empty());
        assert!(subpages(start, end).is_empty());

        // Two 4 KiB pages of the second 64 KiB page and one of the fourth.
        write(base + PAGE + K4, 1);
        write(base + PAGE + 3 * K4 + 5, 2);
        write(base + 3 * PAGE, 3);
        let (ask1, w1) = writes_marked(start, end, false, None).expect("write-watched memory");
        assert!(ask1 > ask0);
        assert_eq!(w1, [(first + 1, ask1), (first + 3, ask1)]);
        assert_eq!(subpages(start, end), [(first + 1, ask1, 0, 0b1010), (first + 3, ask1, 0, 0b0001)]);

        // Asked again with nothing written since: the same pages at the same asking.
        let (ask2, w2) = writes_marked(start, end, false, None).expect("write-watched memory");
        assert!(ask2 > ask1);
        assert_eq!(w2, w1);

        // One more write to the second page: its 4 KiB entry names the asking before.
        write(base + PAGE + 15 * K4, 4);
        let (ask3, w3) = writes_marked(start, end, false, None).expect("write-watched memory");
        assert_eq!(w3, [(first + 1, ask3), (first + 3, ask1)]);
        assert_eq!(subpages(start, end), [(first + 1, ask3, ask1, 1 << 15), (first + 3, ask1, 0, 0b0001)]);

        // A submission's one asking over the range, as two of its copies.
        ask_once(&[(start, start + 2 * PAGE), (start + 2 * PAGE, end)]);
        assert!(kept());
        // The title writes the first page while the submission is prepared:
        // the journals answer, the kernel is not asked, so it is not seen yet.
        write(base, 9);
        let (ask4, w4) = writes_marked(start, end, false, None).expect("answered from the journals");
        assert_eq!(w4, w3);
        assert_eq!(asked_any(start, end, |page, _| page == first), Some(false));
        // A write of ours into the third page, told to the journal: it counts
        // after the asking that stood, and its 64 KiB page whole.
        wrote(base + 2 * PAGE, 16);
        let (ask5, w5) = writes_marked(start, end, false, None).expect("answered from the journals");
        assert!(ask5 > ask4);
        assert_eq!(w5, [(first + 1, ask3), (first + 2, ask5), (first + 3, ask1)]);
        ask_once_end();
        assert!(!kept());

        // The next asking is the kernel's again, and has the title's write.
        let (ask6, w6) = writes_marked(start, end, false, None).expect("write-watched memory");
        assert_eq!(w6, [(first, ask6), (first + 1, ask3), (first + 2, ask5), (first + 3, ask1)]);

        journal_clear_range(first, first + 4);
        // SAFETY: the allocation made above.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }
}
