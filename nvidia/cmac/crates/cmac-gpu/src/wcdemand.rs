//! The title's write-combined heap, committed as it is used.
//!
//! The title commits the whole heap at start (`xmem_init_memtype_heaps`,
//! the console's size for it) and its allocator hands out ranges of it;
//! an allocation that finds no room stops the title at a break. The
//! allocator keeps its books beside the heap, not in it, and takes and
//! frees through two entries of its class (`xmem_extheap_alloc_vfn`,
//! `xmem_extheap_free_vfn`).
//! Nothing of the title's needs a byte of the heap
//! outside a live allocation, and none relies on an allocation's memory
//! being cleared.
//!
//! So the heap is only reserved here ([`on_demand`], asked by
//! `XMemVirtualAlloc`), at a size no quality option reaches, and the two
//! entries are detoured: an allocation's pages are committed when the
//! allocator hands it out ([`allocated`]), and when it is freed the pages
//! no neighbour shares are given back ([`freeing`]). The process then
//! holds what the title has allocated, not the console's worst case.
//!
//! The pages are given back before the allocator hears of the free: until
//! then no other allocation can be handed their range, and one handed a
//! neighbouring range meanwhile commits its own pages again before its
//! caller has the address.
//!
//! On the console a freed range stays readable. A read or write of the
//! heap outside a live allocation (the title's after a free, or one of
//! ours of a buffer just released) faults here; the handler commits the
//! page and has the instruction run again, and the count is in the memory
//! line ([`figures`]).
//!
//! With `CMAC_AMD_WC_WARM` on an AMD card (sc-streaming-10,
//! `crate::amd_speed::descriptors::WC_WARM`, off by default) the heap is
//! kept warm ([`Warm`]): a bitmap of the pages committed here lets an
//! allocation whose pages are all committed skip the commit, and the pages
//! a free gives back stay committed in a queue of at most [`WARM_BUDGET`]
//! bytes, the oldest decommitted first where no live allocation reaches.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_DECOMMIT, VirtualAlloc, VirtualFree};

/// The host's page.
const PAGE: usize = 4096;

/// The title's allocator object for the heap, 0 until [`arm`].
static ALLOCATOR: AtomicUsize = AtomicUsize::new(0);
/// The heap's reservation and the protection its pages are committed with,
/// zeros until [`reserved`].
static RANGE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static PROTECT: AtomicUsize = AtomicUsize::new(0);
/// A live allocation and the eager-commit bytes credited to it in `COUNTS[0]`.
/// Credits are per range, so a shared page can be counted more than once.
struct LiveRange {
    len: usize,
    eager_commit_credit: u64,
}

/// Live allocations by address.
static LIVE: Mutex<BTreeMap<usize, LiveRange>> = Mutex::new(BTreeMap::new());
/// Eager-commit credits for live ranges now and at most (a shared page may
/// count once per range), pages committed by the handler, and commits the
/// host refused; then, since [`figures`] last took them, the commits of
/// [`allocated`], nanoseconds in them, the decommits of [`freeing`] and
/// nanoseconds in them (each under the live allocations' lock, in every build).
static COUNTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
const COMMITS: usize = 4;
const COMMIT_NS: usize = 5;
const DECOMMITS: usize = 6;
const DECOMMIT_NS: usize = 7;
/// Frames presented when [`figures`] last took the per-frame counts.
static FIGURES_FRAME: AtomicU64 = AtomicU64::new(0);

/// The detours on the allocator's entries are in place for the allocator
/// object at `allocator`: from now on the heap's reservation is not
/// committed. Call before the title runs.
pub fn arm(allocator: usize) {
    ALLOCATOR.store(allocator, Relaxed);
}

/// Whether a reservation with these arguments of `XMemVirtualAlloc` is the
/// heap's and is to be made without its commit.
pub fn on_demand(kind: u32, flags: u64, protect: u32) -> bool {
    ALLOCATOR.load(Relaxed) != 0 && crate::regions::is_wc_heap(kind, flags, protect)
}

/// The heap was reserved at `[base, base + len)`, its pages to be
/// committed with the host protection `protect`.
pub fn reserved(base: usize, len: usize, protect: u32) {
    PROTECT.store(protect as usize, Relaxed);
    RANGE[1].store(base + len, Relaxed);
    RANGE[0].store(base, Relaxed);
    install();
}

fn in_range(at: usize) -> bool {
    let base = RANGE[0].load(Relaxed);
    base != 0 && base <= at && at < RANGE[1].load(Relaxed)
}

fn live() -> std::sync::MutexGuard<'static, BTreeMap<usize, LiveRange>> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner())
}

fn page_up(at: usize) -> Option<usize> {
    at.checked_add(PAGE - 1).map(|end| end & !(PAGE - 1))
}

fn page_span(at: usize, len: usize) -> Option<(usize, usize)> {
    let end = at.checked_add(len.max(1))?;
    Some((at & !(PAGE - 1), page_up(end)?))
}

/// Tracks `(at, len)` in `live` before committing `[from, to)`, so a failed
/// commit still protects the allocation's range from a neighbour's free.
fn commit_and_track(
    live: &mut BTreeMap<usize, LiveRange>,
    committed: &AtomicU64,
    peak: &AtomicU64,
    at: usize,
    len: usize,
    commit: impl FnOnce(usize, usize) -> bool,
) -> bool {
    let len = len.max(1);
    let Some((from, to)) = page_span(at, len) else {
        return false;
    };
    if let Some(previous) = live.insert(
        at,
        LiveRange {
            len,
            eager_commit_credit: 0,
        },
    ) && previous.eager_commit_credit > 0
    {
        committed.fetch_sub(previous.eager_commit_credit, Relaxed);
    }
    if !commit(from, to - from) {
        return false;
    }
    let bytes = (to - from) as u64;
    live.get_mut(&at)
        .expect("the range was just inserted")
        .eager_commit_credit = bytes;
    let now = committed.fetch_add(bytes, Relaxed) + bytes;
    peak.fetch_max(now, Relaxed);
    true
}

/// Untracks `at` from `live`, subtracts its eager-committed bytes from
/// `committed`, and returns the `[from, to)` page range not shared by any
/// live neighbour.
fn untrack_and_decommit_range(
    live: &mut BTreeMap<usize, LiveRange>,
    committed: &AtomicU64,
    at: usize,
) -> Option<(usize, usize)> {
    let range = live.get(&at)?;
    let (span_from, span_to) = page_span(at, range.len)?;
    let below_end = live
        .range(..at)
        .next_back()
        .map_or(Some(0), |(&a, range)| a.checked_add(range.len))?;
    let below = page_up(below_end)?;
    let above = live
        .range((std::ops::Bound::Excluded(at), std::ops::Bound::Unbounded))
        .next()
        .map_or(usize::MAX, |(&a, _)| a);
    let from = span_from.max(below);
    let to = span_to.min(above & !(PAGE - 1));
    let range = live.remove(&at)?;
    if range.eager_commit_credit > 0 {
        committed.fetch_sub(range.eager_commit_credit, Relaxed);
    }
    Some((from, to))
}

/// The allocator object `allocator` handed out `[at, at + len)`: its pages
/// are committed before the caller has the address.
pub fn allocated(allocator: usize, at: usize, len: usize) {
    if at == 0 || allocator != ALLOCATOR.load(Relaxed) || !in_range(at) {
        return;
    }
    let mut live = live();
    if warm_on() {
        let mut warm = warm();
        if warm.ensure() {
            let ok = commit_and_track(&mut live, &COUNTS[0], &COUNTS[1], at, len, |from, bytes| {
                warm.commit(from, from + bytes, |from, bytes| {
                    // SAFETY: as below.
                    !unsafe {
                        VirtualAlloc(
                            from as *const _,
                            bytes,
                            MEM_COMMIT,
                            PROTECT.load(Relaxed) as u32,
                        )
                    }
                    .is_null()
                })
            });
            if !ok {
                refused(at, len);
            }
            crate::amd_speed::descriptors::wc_heap_second(|| warm.take_second());
            return;
        }
    }
    let ok = commit_and_track(&mut live, &COUNTS[0], &COUNTS[1], at, len, |from, bytes| {
        let started = std::time::Instant::now();
        // SAFETY: pages of the heap's reservation; committing a committed page
        // leaves it as it is.
        let done = unsafe {
            VirtualAlloc(
                from as *const _,
                bytes,
                MEM_COMMIT,
                PROTECT.load(Relaxed) as u32,
            )
        };
        COUNTS[COMMIT_NS].fetch_add(started.elapsed().as_nanos() as u64, Relaxed);
        COUNTS[COMMITS].fetch_add(1, Relaxed);
        !done.is_null()
    });
    if !ok {
        refused(at, len);
    }
}

/// An allocation's commit the host refused: counted and said.
fn refused(at: usize, len: usize) {
    let error = std::io::Error::last_os_error();
    COUNTS[3].fetch_add(1, Relaxed);
    tracing::error!(at = format_args!("{at:#x}"), len, %error, "write-combined heap: an allocation's pages could not be committed");
}

/// The allocator object `allocator` is about to free the allocation at
/// `at`: the pages no live neighbour shares are given back.
pub fn freeing(allocator: usize, at: usize) {
    if at == 0 || allocator != ALLOCATOR.load(Relaxed) || !in_range(at) {
        return;
    }
    let mut live = live();
    if warm_on() {
        let mut warm = warm();
        if warm.ensure() {
            let Some((from, to)) = untrack_and_decommit_range(&mut live, &COUNTS[0], at) else {
                return;
            };
            warm.keep(from, to);
            let (n, ns) = warm.evict(&live, WARM_BUDGET, |from, bytes| {
                // SAFETY: whole pages of the heap's reservation that no live
                // allocation reaches (`free_gaps`). A range the allocator hands
                // out meanwhile is committed again by `allocated` before its
                // caller has the address: its pages' bits are cleared first,
                // under the same lock.
                unsafe { VirtualFree(from as *mut _, bytes, MEM_DECOMMIT) };
            });
            COUNTS[DECOMMITS].fetch_add(n, Relaxed);
            COUNTS[DECOMMIT_NS].fetch_add(ns, Relaxed);
            crate::amd_speed::descriptors::wc_heap_second(|| warm.take_second());
            return;
        }
    }
    let Some((from, to)) = untrack_and_decommit_range(&mut live, &COUNTS[0], at) else {
        return;
    };
    if from < to {
        let started = std::time::Instant::now();
        // SAFETY: whole pages of the heap's reservation that no live
        // allocation reaches; the allocator has not freed the range yet,
        // so none is handed it meanwhile.
        unsafe { VirtualFree(from as *mut _, to - from, MEM_DECOMMIT) };
        COUNTS[DECOMMIT_NS].fetch_add(started.elapsed().as_nanos() as u64, Relaxed);
        COUNTS[DECOMMITS].fetch_add(1, Relaxed);
    }
}

/// sc-streaming-10: the bytes of freed pages [`Warm`] keeps committed, at most.
pub const WARM_BUDGET: u64 = 256 << 20;

/// Whether the heap is kept warm (`CMAC_AMD_WC_WARM` on an AMD card), fixed at
/// the first allocation or free so the bitmap never meets the other path.
fn warm_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::amd_speed::descriptors::WC_WARM.on())
}

/// The warm heap's books, taken only under the live allocations' lock.
static WARM: Mutex<Warm> = Mutex::new(Warm::new());

fn warm() -> std::sync::MutexGuard<'static, Warm> {
    WARM.lock().unwrap_or_else(|e| e.into_inner())
}

/// sc-streaming-10's warm heap: which pages of the reservation were
/// committed here (a set bit is a committed page; a clear one may be either,
/// as the handler commits without the lock), and the freed ranges kept
/// committed, oldest first, with their bytes (an upper bound: a range an
/// allocation reuses stays counted until it leaves the queue).
pub(crate) struct Warm {
    base: usize,
    bits: Vec<u64>,
    queue: VecDeque<(usize, usize)>,
    bytes: u64,
    second: crate::amd_speed::descriptors::WcSecond,
}

impl Warm {
    const fn new() -> Self {
        Self {
            base: 0,
            bits: Vec::new(),
            queue: VecDeque::new(),
            bytes: 0,
            second: crate::amd_speed::descriptors::WcSecond {
                commits: 0,
                skipped: 0,
                decommits: 0,
                commit_ns: 0,
                decommit_ns: 0,
                warm: 0,
            },
        }
    }

    /// Books for the reservation `[base, base + len)`, every page clear.
    fn reset(&mut self, base: usize, len: usize) {
        self.base = base;
        self.bits = vec![0; (len / PAGE).div_ceil(64)];
        self.queue.clear();
        self.bytes = 0;
    }

    /// Books for the heap's reservation; false while there is none.
    fn ensure(&mut self) -> bool {
        let (base, end) = (RANGE[0].load(Relaxed), RANGE[1].load(Relaxed));
        if base == 0 || end <= base {
            return false;
        }
        if self.base != base {
            self.reset(base, end - base);
        }
        true
    }

    fn index(&self, page: usize) -> Option<usize> {
        let i = page.checked_sub(self.base)? / PAGE;
        (i < self.bits.len() * 64).then_some(i)
    }

    fn committed(&self, page: usize) -> bool {
        self.index(page)
            .is_some_and(|i| self.bits[i / 64] >> (i % 64) & 1 == 1)
    }

    fn mark(&mut self, from: usize, to: usize, committed: bool) {
        for page in (from..to).step_by(PAGE) {
            if let Some(i) = self.index(page) {
                if committed {
                    self.bits[i / 64] |= 1 << (i % 64);
                } else {
                    self.bits[i / 64] &= !(1 << (i % 64));
                }
            }
        }
    }

    /// The smallest page range holding every page of `[from, to)` not marked
    /// committed; `None` when all are.
    fn uncommitted(&self, from: usize, to: usize) -> Option<(usize, usize)> {
        let first = (from..to).step_by(PAGE).find(|&p| !self.committed(p))?;
        let last = (first..to)
            .step_by(PAGE)
            .rev()
            .find(|&p| !self.committed(p))?;
        Some((first, last + PAGE))
    }

    /// An allocation's pages `[from, to)`: committed through `commit(at,
    /// bytes)` only where not all are marked, then marked. Whether they are.
    fn commit(
        &mut self,
        from: usize,
        to: usize,
        commit: impl FnOnce(usize, usize) -> bool,
    ) -> bool {
        let Some((first, end)) = self.uncommitted(from, to) else {
            self.second.skipped += 1;
            return true;
        };
        let started = std::time::Instant::now();
        let ok = commit(first, end - first);
        let ns = started.elapsed().as_nanos() as u64;
        self.second.commits += 1;
        self.second.commit_ns += ns;
        COUNTS[COMMIT_NS].fetch_add(ns, Relaxed);
        COUNTS[COMMITS].fetch_add(1, Relaxed);
        if ok {
            self.mark(from, to, true);
        }
        ok
    }

    /// A free's pages `[from, to)` that no live neighbour shares: kept committed.
    fn keep(&mut self, from: usize, to: usize) {
        if from < to {
            self.queue.push_back((from, to));
            self.bytes += (to - from) as u64;
        }
    }

    /// While the kept bytes are over `budget`: the oldest kept range's pages
    /// no live allocation reaches are unmarked, then decommitted through
    /// `decommit(at, bytes)`. The decommits made and their nanoseconds.
    fn evict(
        &mut self,
        live: &BTreeMap<usize, LiveRange>,
        budget: u64,
        mut decommit: impl FnMut(usize, usize),
    ) -> (u64, u64) {
        let (mut n, mut ns) = (0, 0);
        while self.bytes > budget {
            let Some((from, to)) = self.queue.pop_front() else {
                self.bytes = 0;
                break;
            };
            self.bytes = self.bytes.saturating_sub((to - from) as u64);
            for (gap_from, gap_to) in free_gaps(live, from, to) {
                self.mark(gap_from, gap_to, false);
                let started = std::time::Instant::now();
                decommit(gap_from, gap_to - gap_from);
                ns += started.elapsed().as_nanos() as u64;
                n += 1;
            }
        }
        self.second.decommits += n;
        self.second.decommit_ns += ns;
        (n, ns)
    }

    /// The second's counts so far, with the kept bytes now; then reset.
    fn take_second(&mut self) -> crate::amd_speed::descriptors::WcSecond {
        let mut s = std::mem::take(&mut self.second);
        s.warm = self.bytes;
        s
    }
}

/// The whole-page ranges of `[from, to)` that no live allocation reaches (a
/// page shared with one is in none).
fn free_gaps(live: &BTreeMap<usize, LiveRange>, from: usize, to: usize) -> Vec<(usize, usize)> {
    let mut gaps = Vec::new();
    let mut at = from;
    let start = live.range(..from).next_back().map_or(from, |(&a, _)| a);
    for (&a, range) in live.range(start..) {
        let Some((live_from, live_to)) = page_span(a, range.len) else {
            continue;
        };
        if live_from >= to {
            break;
        }
        if live_to <= at {
            continue;
        }
        if live_from > at {
            gaps.push((at, live_from));
        }
        at = live_to;
        if at >= to {
            break;
        }
    }
    if at < to {
        gaps.push((at, to));
    }
    gaps
}

/// Per-range eager-commit credits for live allocations now and at most (a
/// page shared by allocations is counted once for each range), pages the
/// handler committed for an access outside a live allocation, and commits
/// the host refused; then per frame since the last call, commits, milliseconds
/// in them, decommits and milliseconds in them. These diagnostic credits are
/// not a unique-page total or a budget measurement. `None` while the heap is
/// the title's own commit.
pub(crate) fn figures() -> Option<([u64; 4], [f64; 4])> {
    if RANGE[0].load(Relaxed) == 0 {
        return None;
    }
    let now = crate::queue::presented();
    let frames = now.saturating_sub(FIGURES_FRAME.swap(now, Relaxed)).max(1) as f64;
    let per_frame = [COMMITS, COMMIT_NS, DECOMMITS, DECOMMIT_NS].map(|i| {
        let n = COUNTS[i].swap(0, Relaxed) as f64 / frames;
        if i == COMMIT_NS || i == DECOMMIT_NS {
            n / 1e6
        } else {
            n
        }
    });
    Some((std::array::from_fn(|i| COUNTS[i].load(Relaxed)), per_frame))
}

/// Installs the handler for an access of the heap outside a live
/// allocation, once.
fn install() {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH,
        EXCEPTION_POINTERS,
    };
    unsafe extern "system" fn outside(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        let r = unsafe { &*(*info).ExceptionRecord };
        if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS || r.NumberParameters < 2 {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let (what, at) = (r.ExceptionInformation[0], r.ExceptionInformation[1]);
        if what > 1 || !in_range(at) {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let page = at & !(PAGE - 1);
        // SAFETY: a page of the heap's reservation. No lock is taken: a
        // free giving the same page back at this moment leaves it to fault
        // once more.
        if unsafe {
            VirtualAlloc(
                page as *const _,
                PAGE,
                MEM_COMMIT,
                PROTECT.load(Relaxed) as u32,
            )
        }
        .is_null()
        {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        if COUNTS[2].fetch_add(1, Relaxed) < 8 {
            tracing::warn!(
                at = format_args!("{at:#x}"),
                code = format_args!("{:#x}", r.ExceptionAddress as usize),
                write = what == 1,
                "write-combined heap: an access outside a live allocation, its page committed"
            );
        }
        EXCEPTION_CONTINUE_EXECUTION
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: a handler that reads the record it is given and commits
    // memory of ours.
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(outside));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_commit_then_first_touch_preserves_shared_page_until_a_frees() {
        let mut live = BTreeMap::new();
        let committed = AtomicU64::new(0);
        let peak = AtomicU64::new(0);
        let mut pages = BTreeMap::new();

        let a = 0x10000;
        let b = 0x10100;
        assert!(!commit_and_track(
            &mut live,
            &committed,
            &peak,
            a,
            64,
            |_, _| false
        ));
        assert_eq!(live.get(&a).unwrap().eager_commit_credit, 0);
        assert_eq!(committed.load(Relaxed), 0);

        assert!(commit_and_track(
            &mut live,
            &committed,
            &peak,
            b,
            64,
            |from, bytes| {
                pages.insert(from, vec![0; bytes]);
                true
            }
        ));
        assert_eq!(committed.load(Relaxed), PAGE as u64);
        assert_eq!(peak.load(Relaxed), PAGE as u64);

        // Lock-free first-touch handler (`outside`) commits page 0x10000
        // without touching `live` or `committed`, and A writes to it.
        pages.entry(0x10000).or_insert_with(|| vec![0; PAGE]);
        let marker = [0x5a; 8];
        pages.get_mut(&0x10000).unwrap()[..marker.len()].copy_from_slice(&marker);

        let decommit_b = untrack_and_decommit_range(&mut live, &committed, b).unwrap();
        assert!(decommit_b.0 >= decommit_b.1);
        assert_eq!(committed.load(Relaxed), 0);
        assert_eq!(&pages[&0x10000][..marker.len()], marker);
        assert!(live.contains_key(&a));

        let (from_a, to_a) = untrack_and_decommit_range(&mut live, &committed, a).unwrap();
        assert_eq!((from_a, to_a), (0x10000, 0x11000));
        for page in (from_a..to_a).step_by(PAGE) {
            pages.remove(&page);
        }
        assert!(pages.is_empty());
        assert_eq!(committed.load(Relaxed), 0);
    }

    #[test]
    fn failed_commit_alone_and_duplicate_address_keep_committed_exact() {
        let mut live = BTreeMap::new();
        let committed = AtomicU64::new(0);
        let peak = AtomicU64::new(0);

        assert!(!commit_and_track(
            &mut live,
            &committed,
            &peak,
            0x20000,
            64,
            |_, _| false
        ));
        assert_eq!(committed.load(Relaxed), 0);
        assert_eq!(
            untrack_and_decommit_range(&mut live, &committed, 0x20000),
            Some((0x20000, 0x21000))
        );
        assert_eq!(committed.load(Relaxed), 0);

        assert!(commit_and_track(
            &mut live,
            &committed,
            &peak,
            0x30000,
            64,
            |_, _| true
        ));
        assert_eq!(committed.load(Relaxed), PAGE as u64);

        // Re-allocating the same address without a free drops the previous credit.
        assert!(!commit_and_track(
            &mut live,
            &committed,
            &peak,
            0x30000,
            64,
            |_, _| false
        ));
        assert_eq!(committed.load(Relaxed), 0);
        assert_eq!(
            untrack_and_decommit_range(&mut live, &committed, 0x30000),
            Some((0x30000, 0x31000))
        );
        assert_eq!(committed.load(Relaxed), 0);
    }

    #[test]
    fn successful_overlapping_ranges_credit_shared_page_until_both_are_freed() {
        for free_first in [0x10000, 0x10100] {
            let mut live = BTreeMap::new();
            let committed = AtomicU64::new(0);
            let peak = AtomicU64::new(0);
            let a = 0x10000;
            let b = 0x10100;

            assert!(commit_and_track(
                &mut live,
                &committed,
                &peak,
                a,
                64,
                |_, _| true
            ));
            assert!(commit_and_track(
                &mut live,
                &committed,
                &peak,
                b,
                64,
                |_, _| true
            ));
            assert_eq!(committed.load(Relaxed), (2 * PAGE) as u64);
            assert_eq!(peak.load(Relaxed), (2 * PAGE) as u64);

            let free_second = if free_first == a { b } else { a };
            let first_span = untrack_and_decommit_range(&mut live, &committed, free_first).unwrap();
            assert!(first_span.0 >= first_span.1);
            assert_eq!(committed.load(Relaxed), PAGE as u64);

            let last_span = untrack_and_decommit_range(&mut live, &committed, free_second).unwrap();
            assert_eq!(last_span, (0x10000, 0x11000));
            assert_eq!(committed.load(Relaxed), 0);
        }
    }

    fn live_at(ranges: &[(usize, usize)]) -> BTreeMap<usize, LiveRange> {
        ranges
            .iter()
            .map(|&(at, len)| {
                (
                    at,
                    LiveRange {
                        len,
                        eager_commit_credit: 0,
                    },
                )
            })
            .collect()
    }

    #[test]
    fn the_warm_switch_is_off_unset_and_on_another_card() {
        use crate::amd_speed::descriptors::{WC_HEAP_CODE, WC_WARM};
        for amd in [false, true] {
            // Never set in the tests: every allocation commits and every free
            // decommits, as before.
            crate::amd_speed::test_card(amd, || assert!(!WC_WARM.on()));
        }
        assert!(
            !crate::amd_speed::on_for(true, false),
            "set, on another card: off"
        );
        assert_eq!(WC_WARM.name(), "CMAC_AMD_WC_WARM");
        assert!(crate::amd_speed::plan_code(WC_HEAP_CODE));
        assert_eq!(
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(WC_HEAP_CODE),
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(841),
            "the lane's own range"
        );
        // The books start empty and are made only on the warm path.
        let w = Warm::new();
        assert!(w.bits.is_empty() && w.queue.is_empty() && w.bytes == 0);
    }

    #[test]
    fn a_committed_range_is_not_committed_again_and_a_partial_one_only_where_it_is_not() {
        let base = 0x10_0000;
        let mut w = Warm::new();
        w.reset(base, 64 * PAGE);
        let mut calls = Vec::new();
        assert!(w.commit(base, base + 3 * PAGE, |at, bytes| {
            calls.push((at, bytes));
            true
        }));
        assert!(w.commit(base + PAGE, base + 2 * PAGE, |_, _| panic!("all committed")));
        assert!(w.commit(base + 2 * PAGE, base + 5 * PAGE, |at, bytes| {
            calls.push((at, bytes));
            true
        }));
        assert_eq!(calls, [(base, 3 * PAGE), (base + 3 * PAGE, 2 * PAGE)]);
        let s = w.take_second();
        assert_eq!((s.commits, s.skipped), (2, 1));
        assert_eq!(w.take_second().commits, 0, "taken and reset");

        // A refused commit marks nothing, so the next asks again.
        assert!(!w.commit(base + 10 * PAGE, base + 11 * PAGE, |_, _| false));
        assert!(!w.committed(base + 10 * PAGE));
    }

    #[test]
    fn freed_pages_stay_committed_until_the_budget_and_then_only_unreached_ones_go() {
        let base = 0x10_0000;
        let mut w = Warm::new();
        w.reset(base, 64 * PAGE);
        w.commit(base, base + 8 * PAGE, |_, _| true);
        let budget = (4 * PAGE) as u64;

        // The first free stays committed: under the budget, nothing decommitted.
        w.keep(base, base + 4 * PAGE);
        let none = live_at(&[]);
        assert_eq!(
            w.evict(&none, budget, |_, _| panic!("under the budget")).0,
            0
        );
        assert!(w.committed(base));

        // The second passes it: the oldest range goes, except a page a live
        // allocation reaches meanwhile (one handed part of it again).
        w.keep(base + 4 * PAGE, base + 8 * PAGE);
        let live = live_at(&[(base + PAGE + 16, 64)]);
        let mut gone = Vec::new();
        let (n, _) = w.evict(&live, budget, |at, bytes| gone.push((at, bytes)));
        assert_eq!(n, 2);
        assert_eq!(gone, [(base, PAGE), (base + 2 * PAGE, 2 * PAGE)]);
        assert!(!w.committed(base) && w.committed(base + PAGE) && !w.committed(base + 3 * PAGE));
        assert!(w.committed(base + 4 * PAGE), "the newer range stays warm");
        assert_eq!(w.bytes, (4 * PAGE) as u64);

        // An allocation in a decommitted page commits it again.
        let mut asked = None;
        assert!(w.commit(base, base + PAGE, |at, bytes| {
            asked = Some((at, bytes));
            true
        }));
        assert_eq!(asked, Some((base, PAGE)));
    }

    #[test]
    fn free_gaps_leave_every_page_a_live_allocation_reaches() {
        let p = PAGE;
        let none = live_at(&[]);
        assert_eq!(free_gaps(&none, 0, 4 * p), [(0, 4 * p)]);
        // One below reaching into the range, one inside, one above it.
        let live = live_at(&[(0, p + 1), (2 * p + 8, 8), (5 * p, p)]);
        assert_eq!(free_gaps(&live, p, 5 * p), [(3 * p, 5 * p)]);
        assert_eq!(free_gaps(&live, 0, 2 * p), Vec::<(usize, usize)>::new());
        assert_eq!(
            free_gaps(&live, 3 * p, 8 * p),
            [(3 * p, 5 * p), (6 * p, 8 * p)]
        );
    }

    #[test]
    fn overflowing_page_spans_are_rejected_before_tracking_or_committing() {
        let mut live = BTreeMap::new();
        let committed = AtomicU64::new(0);
        let peak = AtomicU64::new(0);

        for (at, len) in [(usize::MAX - 7, 16), (usize::MAX - PAGE + 1, 1)] {
            assert!(!commit_and_track(
                &mut live,
                &committed,
                &peak,
                at,
                len,
                |_, _| panic!("an overflowing span must not be committed")
            ));
        }

        assert!(live.is_empty());
        assert_eq!(committed.load(Relaxed), 0);
        assert_eq!(peak.load(Relaxed), 0);
    }
}
