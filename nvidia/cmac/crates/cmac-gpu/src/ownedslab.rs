//! Host copies of memory the GPU owns outside the title's alias pool
//! (`crate::shadow`'s owned copies), placed in heaps shared by many.
//!
//! Each such copy was a committed buffer of its own. Making one is a call
//! into the kernel, 1 to 3 ms on an RTX 5060, on the title's render thread
//! that binds the view asking for it. A frame reset made about 210 of them
//! in one frame (190 to 370 ms of the reset's stall), and the world's entry
//! 2,320 (640 ms). Placing a buffer in a heap made already takes
//! microseconds. A copy larger than [`LARGEST`] is committed as before, and
//! so is one whose heap or placement the host refuses.
//!
//! **Reuse** (`CMAC_COPY_SLAB_REUSE`, on). A copy's range is a slot of a
//! reusable heap: a private COM tag on its buffer gives the slot back on the
//! buffer's final release, once every submission running then has finished
//! (`crate::host::retire`). A slot handed out again is cleared on the copy
//! queue (from `Host::zeros`) ahead of any upload or read of that
//! submission ([`take_pending_zeros`]), so a copy still starts zeroed as a
//! committed buffer did. Heaps are 8 MiB (4 MiB on a card under 10 GiB); an
//! empty heap goes when another is empty too, or when a tight card is over
//! its budget, or after it stayed empty a while ([`sweep`]). From vodka
//! 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later), f6426ea (4 MiB reusable copy
//! slabs with GPU zero-fill) and 41441a0 (F1, retire freed slab slots).
//!
//! **Bump placement** (`CMAC_COPY_SLAB_REUSE=0`). A copy is placed at the
//! next free offset of the heap placed in last, and a range is never placed
//! twice: a heap is zeroed when it is made. With `CMAC_COPY_SLAB_BINS=1`
//! (opt-in, as in vodka) copies are placed in heaps binned by their size,
//! each heap holding 2 to 8 of them, never past 2 MiB; vodka 0.8.1 f5377c8,
//! adapted from likecrank-dotcom's #2008.
//!
//! **What heaps keep.** The bytes of the copies alive (`Counts::live`) and
//! of the heaps (`Counts::kept`, and `Counts::reserved` with those still
//! being made) are counted, and a heap is made only while the heaps, with
//! it, stay within twice the copies alive and [`SLACK`] ([`may_grow`]). Past
//! that a copy is committed on its own until copies are let go.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::{AcqRel, Acquire, Relaxed, Release}};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, ID3D12Heap,
    ID3D12Resource,
};
use windows::core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface};

/// The bytes of a bump heap.
const HEAP: u64 = 16 << 20;
/// The largest copy placed.
const LARGEST: u64 = 1 << 20;
/// A buffer's placement alignment.
const ALIGN: u64 = 1 << 16;
/// What the heaps kept may hold past twice the copies alive.
const SLACK: u64 = 64 << 20;

/// The bytes of copies placed and alive, and of the heaps that hold them.
#[derive(Default)]
struct Counts {
    live: AtomicU64,
    kept: AtomicU64,
    /// [`Counts::kept`] and the heaps still being made.
    reserved: AtomicU64,
}

static COUNTS: Counts = Counts { live: AtomicU64::new(0), kept: AtomicU64::new(0), reserved: AtomicU64::new(0) };

/// A heap's share of the counts, given back when the heap goes.
struct Book {
    counts: &'static Counts,
    capacity: u64,
    published: bool,
}

impl Drop for Book {
    fn drop(&mut self) {
        if self.published {
            self.counts.kept.fetch_sub(self.capacity, Relaxed);
        }
        self.counts.reserved.fetch_sub(self.capacity, Relaxed);
    }
}

/// A copy's place: kept with the copy, it counts a bump placement's bytes
/// as alive and its heap as kept until the copy is let go. A reused slot's
/// is empty: its slot tag on the buffer does that.
pub(crate) struct Placed {
    book: Option<Arc<Book>>,
    bytes: u64,
}

impl Drop for Placed {
    fn drop(&mut self) {
        if let Some(book) = &self.book {
            book.counts.live.fetch_sub(self.bytes, Relaxed);
        }
    }
}

/// Where in a heap of `capacity` bytes whose next free offset is `next` a
/// buffer of `size` bytes goes (the offset, and the next free one after
/// it); `None` if it does not fit.
fn fit(next: u64, size: u64, capacity: u64) -> Option<(u64, u64)> {
    let at = next.checked_next_multiple_of(ALIGN)?;
    let end = at.checked_add(size.checked_next_multiple_of(ALIGN)?)?;
    (end <= capacity).then_some((at, end))
}

/// Whether one more heap of `capacity` may be made for a copy of `size`
/// bytes, with `live` bytes of copies alive and `kept` bytes of heaps.
fn may_grow(live: u64, kept: u64, size: u64, capacity: u64) -> bool {
    kept.saturating_add(capacity) <= live.saturating_add(size).saturating_mul(2).saturating_add(SLACK)
}

/// Size classes of the bins, one per 64 KiB up to [`LARGEST`].
const CLASSES: usize = (LARGEST / ALIGN) as usize;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// One bump heap of [`HEAP`] for every size, as before.
    Legacy,
    /// Bump heaps binned by size (`CMAC_COPY_SLAB_BINS=1`).
    Binned,
}

impl Kind {
    fn bin(self, bytes: u64) -> usize {
        match self {
            Self::Legacy => 0,
            Self::Binned => (bytes / ALIGN - 1) as usize,
        }
    }

    /// A new heap's capacity for copies of `bytes`: a binned heap holds
    /// fewer of them as the heaps' slack over the copies alive grows. From
    /// vodka 0.8.1 f5377c8, adapted from likecrank-dotcom (#2008).
    fn capacity(self, bytes: u64, slack: u64) -> u64 {
        if self == Self::Legacy {
            return HEAP;
        }
        let slots = if slack >= 128 << 20 {
            2
        } else if slack >= 64 << 20 {
            4
        } else {
            8
        };
        bytes * slots.min((2 << 20) / bytes)
    }
}

/// A bump heap placed in now, and its next free offset.
struct Now<H> {
    heap: H,
    next: u64,
    book: Arc<Book>,
    last_used: u64,
}

impl<H: Clone> Now<H> {
    fn place(&mut self, bytes: u64, now: u64) -> Option<(H, u64, Placed)> {
        let (at, end) = fit(self.next, bytes, self.book.capacity)?;
        self.next = end;
        self.last_used = now;
        self.book.counts.live.fetch_add(bytes, Relaxed);
        Some((self.heap.clone(), at, Placed { book: Some(self.book.clone()), bytes }))
    }
}

/// The bump heaps placed in now, one a bin, of `H` (a host heap; a stand-in
/// in the tests).
struct Slabs<H> {
    counts: &'static Counts,
    bins: [Option<Now<H>>; CLASSES],
}

impl<H> Slabs<H> {
    const fn new(counts: &'static Counts) -> Self {
        Self { counts, bins: [const { None }; CLASSES] }
    }
}

/// A bump placement of `size` bytes in a heap of `kind`'s bin, made by
/// `make` (with the capacity) if the bin's does not hold it and `allow` and
/// [`may_grow`] let one be made. The heap is made, and a heap let go
/// released, outside the lock: both can wait in the driver (from LarpCity
/// (larpcity/larp, GPL-3.0) #6276 134918fa5 by Yahia Kemari, and vodka
/// #1644). A reservation lost to another thread's heap rolls back.
fn allocate<H: Clone + Send + 'static>(
    slabs: &Mutex<Slabs<H>>,
    size: u64,
    kind: Kind,
    now: u64,
    allow: impl FnOnce(u64) -> bool,
    make: impl FnOnce(u64) -> Option<H>,
) -> Option<(H, u64, Placed)> {
    if size == 0 || size > LARGEST {
        return None;
    }
    let bytes = size.next_multiple_of(ALIGN);
    let index = kind.bin(bytes);
    let mut locked = slabs.lock().unwrap_or_else(|e| e.into_inner());
    let counts = locked.counts;
    let bin = &mut locked.bins[index];
    if let Some(hit) = bin.as_mut().and_then(|n| n.place(bytes, now)) {
        // A full heap needs no place in its bin.
        let full = bin.take_if(|n| n.next == n.book.capacity);
        drop(locked);
        drop(full);
        return Some(hit);
    }
    let gone = bin.take().map(|n| n.heap);
    let live = counts.live.load(Relaxed);
    let reserved = counts.reserved.load(Relaxed);
    let capacity = kind.capacity(bytes, reserved.saturating_sub(live));
    let reservation = (may_grow(live, reserved, bytes, capacity) && allow(capacity)).then(|| {
        counts.reserved.fetch_add(capacity, Relaxed);
        Book { counts, capacity, published: false }
    });
    drop(locked);
    // (A heap no copy lives in goes on the release thread, `crate::releases`: this may be a
    // recording thread. vodka v0.9.0, c694c8a, `ownedslab.rs`; 2026-12-22, and as such below.)
    if let Some(gone) = gone {
        crate::releases::release_one(gone, HEAP);
    }
    let mut book = reservation?;
    let heap = make(capacity)?;
    let mut locked = slabs.lock().unwrap_or_else(|e| e.into_inner());
    let bin = &mut locked.bins[index];
    if let Some(hit) = bin.as_mut().and_then(|n| n.place(bytes, now)) {
        let full = bin.take_if(|n| n.next == n.book.capacity);
        drop(locked);
        drop(full);
        crate::releases::release_one(heap, capacity);
        return Some(hit);
    }
    counts.kept.fetch_add(capacity, Relaxed);
    book.published = true;
    let mut fresh = Now { heap, next: 0, book: Arc::new(book), last_used: now };
    let placed = fresh.place(bytes, now);
    let replaced = bin.replace(fresh);
    drop(locked);
    if let Some(Now { heap, book, .. }) = replaced {
        crate::releases::release_one(heap, book.capacity);
    }
    placed
}

static SLABS: Mutex<Slabs<ID3D12Heap>> = Mutex::new(Slabs::new(&COUNTS));

/// A reusable heap: the ranges never handed out lie past `zeroed_hwm` (zero
/// as made); those given back are kept free, merged, and cleared when
/// handed out again.
struct ReuseHeap<H> {
    id: u64,
    heap: H,
    size: u64,
    zeroed_hwm: u64,
    free: BTreeMap<u64, u64>,
    live_bytes: u64,
    free_bytes: u64,
    empty_since: Option<u64>,
    _book: Book,
}

impl<H> ReuseHeap<H> {
    fn candidate(&self, bytes: u64, can_zero: bool) -> Option<u64> {
        if self.size - self.zeroed_hwm >= bytes {
            return Some(self.zeroed_hwm);
        }
        if !can_zero {
            return None;
        }
        self.free.iter().find_map(|(&at, &len)| (len >= bytes).then_some(at))
    }

    /// Takes `bytes` at `offset`: whether they must be cleared first.
    fn take(&mut self, offset: u64, bytes: u64) -> bool {
        let needs_zero = offset < self.zeroed_hwm;
        if needs_zero {
            let len = self.free.remove(&offset).expect("a free range's start");
            if len > bytes {
                self.free.insert(offset + bytes, len - bytes);
            }
        } else {
            self.zeroed_hwm += bytes;
        }
        self.empty_since = None;
        self.live_bytes += bytes;
        self.free_bytes -= bytes;
        needs_zero
    }

    fn give(&mut self, mut offset: u64, bytes: u64, now: u64) {
        let mut len = bytes;
        if let Some((&at, &prev)) = self.free.range(..offset).next_back()
            && at + prev == offset
        {
            self.free.remove(&at);
            offset = at;
            len += prev;
        }
        if let Some(next) = self.free.remove(&(offset + len)) {
            len += next;
        }
        self.free.insert(offset, len);
        self.live_bytes -= bytes;
        self.free_bytes += bytes;
        if self.live_bytes == 0 {
            self.empty_since = Some(now);
        }
    }
}

/// The reusable heaps.
struct ReuseSlabs<H> {
    heaps: Mutex<Vec<ReuseHeap<H>>>,
    counts: &'static Counts,
    over_budget: fn() -> bool,
    clock: fn() -> u64,
}

static REUSE_SLABS: ReuseSlabs<ID3D12Heap> = ReuseSlabs::new(&COUNTS, tight_over_budget, crate::host::moment);

fn tight_over_budget() -> bool {
    crate::cardmem::tight_budget() && crate::cardmem::figures().is_some_and(|f| f.over_budget())
}

fn reuse_capacity(tight: bool) -> u64 {
    if tight { 4 << 20 } else { 8 << 20 }
}

/// Whether a heap may be made: only `CMAC_COPY_SLAB_BUDGET=1` asks the
/// card's budget. Refusing one commits each copy on its own, which can cost
/// more than the heap even on a tight card (vodka 0.8.1, 41441a0 A1).
fn growth_allowed(explicit: bool, cap: u64, may_grow: impl FnOnce(u64) -> bool) -> bool {
    !explicit || may_grow(cap)
}

impl<H> ReuseSlabs<H> {
    const fn new(counts: &'static Counts, over_budget: fn() -> bool, clock: fn() -> u64) -> Self {
        Self { heaps: Mutex::new(Vec::new()), counts, over_budget, clock }
    }

    /// Lets go of the empty heaps `idle` names by when they emptied, after
    /// the lock; none if the lock is busy.
    #[must_use = "the caller lets them go, with no lock held"]
    fn sweep(&self, idle: impl Fn(u64) -> bool) -> Vec<ReuseHeap<H>> {
        let Ok(mut heaps) = self.heaps.try_lock() else { return Vec::new() };
        heaps.extract_if(.., |h| h.empty_since.is_some_and(&idle)).collect()
    }
}

impl<H: Clone + Send + 'static> ReuseSlabs<H> {
    /// A slot of `size` bytes: in the fullest heap that holds it, else in a
    /// new heap of `capacity` (made outside the lock). With `can_zero`
    /// false (no zero source) only ranges never handed out are used.
    fn allocate(
        &'static self,
        size: u64,
        capacity: u64,
        can_zero: bool,
        allow: impl FnOnce(u64) -> bool,
        make: impl FnOnce(u64) -> Option<H>,
    ) -> Option<Slot<H>> {
        if size == 0 || size > LARGEST {
            return None;
        }
        let bytes = size.next_multiple_of(ALIGN);
        let counts = self.counts;
        let place = |heaps: &mut Vec<ReuseHeap<H>>| {
            let (h, offset) = heaps
                .iter_mut()
                .filter(|h| h.free_bytes >= bytes)
                .filter_map(|h| h.candidate(bytes, can_zero).map(|at| (h, at)))
                .min_by_key(|(h, _)| h.free_bytes)?;
            let needs_zero = h.take(offset, bytes);
            counts.live.fetch_add(bytes, Relaxed);
            Some(Slot { slabs: self, heap: h.heap.clone(), heap_id: h.id, offset, bytes, needs_zero })
        };
        let mut heaps = self.heaps.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = place(&mut heaps) {
            return Some(hit);
        }
        if !may_grow(counts.live.load(Relaxed), counts.reserved.load(Relaxed), bytes, capacity) || !allow(capacity) {
            return None;
        }
        counts.reserved.fetch_add(capacity, Relaxed);
        let mut book = Book { counts, capacity, published: false };
        drop(heaps);
        let heap = make(capacity)?;
        let mut heaps = self.heaps.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = place(&mut heaps) {
            drop(heaps);
            crate::releases::release_one(heap, capacity);
            return Some(hit);
        }
        counts.kept.fetch_add(capacity, Relaxed);
        book.published = true;
        heaps.push(ReuseHeap {
            id: crate::host::fresh_id(),
            heap,
            size: capacity,
            zeroed_hwm: 0,
            free: BTreeMap::new(),
            live_bytes: 0,
            free_bytes: capacity,
            empty_since: None,
            _book: book,
        });
        place(&mut heaps)
    }
}

/// A reused range and its heap. Moved into the buffer's slot tag once the
/// buffer is made; a buffer not made gives it back at once.
struct Slot<H: Send + 'static> {
    slabs: &'static ReuseSlabs<H>,
    heap: H,
    heap_id: u64,
    offset: u64,
    bytes: u64,
    needs_zero: bool,
}

impl<H: Send + 'static> Drop for Slot<H> {
    fn drop(&mut self) {
        let mut heaps = self.slabs.heaps.lock().unwrap_or_else(|e| e.into_inner());
        let Some(index) = heaps.iter().position(|h| h.id == self.heap_id) else { return };
        heaps[index].give(self.offset, self.bytes, (self.slabs.clock)());
        self.slabs.counts.live.fetch_sub(self.bytes, Relaxed);
        if heaps[index].live_bytes != 0 {
            return;
        }
        // One empty heap is kept for the next copies.
        let other = heaps.iter().any(|h| h.id != self.heap_id && h.live_bytes == 0);
        let gone = other.then(|| heaps.swap_remove(index));
        drop(heaps);
        // (On the thread that lands, or wherever a buffer not made drops its slot: the heap
        // goes on the release thread, its share of the counts here.)
        if let Some(gone) = gone {
            crate::releases::release_one(gone.heap, gone.size);
        }
        if !(self.slabs.over_budget)() {
            return;
        }
        // A tight card over its budget lets go of the last empty one too
        // (the card's figures asked outside the heaps' lock).
        let mut heaps = self.slabs.heaps.lock().unwrap_or_else(|e| e.into_inner());
        let spare = heaps.iter().position(|h| h.live_bytes == 0).map(|i| heaps.swap_remove(i));
        drop(heaps);
        if let Some(spare) = spare {
            crate::releases::release_one(spare.heap, spare.size);
        }
    }
}

const SLOT_TAG_GUID: GUID = GUID::from_u128(0x5a91_6b22_1939_4f86_a8da_561b_e265_cd84);

/// A COM object holding a [`Slot`], kept as private data of the buffer in
/// it: the buffer's final release releases it, and its slot is retired.
#[repr(C)]
struct SlotTag<H: Send + 'static> {
    methods: &'static IUnknown_Vtbl,
    refs: AtomicU32,
    slot: Slot<H>,
}

impl<H: Send + Sync> SlotTag<H> {
    const METHODS: IUnknown_Vtbl =
        IUnknown_Vtbl { QueryInterface: Self::query, AddRef: Self::add_ref, Release: Self::release };

    fn unknown(slot: Slot<H>) -> IUnknown {
        let tag = Box::new(Self { methods: &Self::METHODS, refs: AtomicU32::new(1), slot });
        // SAFETY: repr(C) with the IUnknown vtable first, one owned reference.
        unsafe { IUnknown::from_raw(Box::into_raw(tag).cast()) }
    }

    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        use windows::Win32::Foundation::{E_NOINTERFACE, E_POINTER, S_OK};
        if out.is_null() {
            return E_POINTER;
        }
        // SAFETY: the caller passes a live tag and valid pointers.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Self::add_ref(this);
                *out = this;
                return S_OK;
            }
            *out = std::ptr::null_mut();
        }
        E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live tag of this vtable's type.
        unsafe { &*this.cast::<Self>() }.refs.fetch_add(1, Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: this call gives up one owned reference.
        let left = unsafe { &*this.cast::<Self>() }.refs.fetch_sub(1, AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference to the box `unknown` made.
            let tag = unsafe { Box::from_raw(this.cast::<Self>()) };
            // The range is handed out again (and cleared) only once every
            // submission that could still use these bytes has finished.
            crate::host::retire(tag.slot);
        }
        left
    }
}

/// Reused slots' buffers to clear (their widths) ahead of the next
/// submission's uploads and lists.
static PENDING_ZEROS: Mutex<Vec<(ID3D12Resource, u64)>> = Mutex::new(Vec::new());
static ZEROS_WAITING: AtomicBool = AtomicBool::new(false);

/// The clears' source: `Host::zeros` where it covers [`LARGEST`], else a
/// buffer of its own (zero as made, never written).
pub(crate) fn zero_source() -> Option<&'static ID3D12Resource> {
    static SOURCE: OnceLock<Option<ID3D12Resource>> = OnceLock::new();
    SOURCE
        .get_or_init(|| {
            let host = crate::host::host()?;
            let buffer = host.uav_buffer(crate::hostmem::Pool::Copies, LARGEST)?;
            crate::host::name(&buffer, || "zeros for reused copy slots".to_owned());
            Some(buffer)
        })
        .as_ref()
}

fn queue_zero<T: Clone>(pending: &Mutex<Vec<(T, u64)>>, waiting: &AtomicBool, needs_zero: bool, dst: &T, size: u64) {
    if needs_zero {
        pending.lock().unwrap_or_else(|e| e.into_inner()).push((dst.clone(), size));
        waiting.store(true, Release);
    }
}

/// Whether reused slots wait for their clear.
pub(crate) fn zeros_waiting() -> bool {
    ZEROS_WAITING.load(Acquire)
}

/// The clears waiting, for the copy queue ahead of everything else of the
/// submission (`Host::slab_zeros_send`).
pub(crate) fn take_pending_zeros() -> Vec<(ID3D12Resource, u64)> {
    let mut queue = PENDING_ZEROS.lock().unwrap_or_else(|e| e.into_inner());
    ZEROS_WAITING.store(false, Release);
    std::mem::take(&mut *queue)
}

/// Copies' bytes alive and heaps' bytes kept.
#[allow(dead_code)]
pub(crate) fn stats() -> (u64, u64) {
    (COUNTS.live.load(Relaxed), COUNTS.kept.load(Relaxed))
}

/// Idle bump heaps placed in no more, unless a copy in them lives: for the
/// caller to let go, with no lock held.
#[must_use = "the caller lets them go, with no lock held"]
fn trim_idle<H>(slabs: &Mutex<Slabs<H>>, idle: impl Fn(u64) -> bool) -> Vec<Now<H>> {
    let mut gone = Vec::new();
    let Ok(mut locked) = slabs.try_lock() else { return gone };
    for bin in &mut locked.bins {
        if let Some(now) = bin.take_if(|n| Arc::strong_count(&n.book) == 1 && idle(n.last_used)) {
            gone.push(now);
        }
    }
    gone
}

/// Once a second (`crate::host` sweep): at or over the card's target, empty
/// heaps idle 2 s and 60 frames go; on a card under 10 GiB, those idle 10 s
/// and 300 frames; over the budget every empty reusable heap. A copy alive
/// keeps its heap by its slot tag or `crate::poolheap::hold`. From vodka
/// 0.8.1, f6426ea.
pub(crate) fn sweep() {
    let Some(f) = crate::cardmem::figures().filter(|f| f.budget != 0) else { return };
    let (ms, frames) = if f.used > f.target() {
        (2_000, 60)
    } else if crate::cardmem::tight_budget() {
        (10_000, 300)
    } else {
        return;
    };
    let idle = |stamp| crate::host::long_ago(stamp, ms, frames);
    // (The heaps on the release thread, and not here, where the title submits: vodka v0.9.0,
    // c694c8a, `ownedslab.rs`; 2026-12-22. Their share of the counts is given back at once.)
    let gone: Vec<(ID3D12Heap, u64)> = if reuse_enabled() {
        REUSE_SLABS.sweep(|stamp| f.over_budget() || idle(stamp)).into_iter().map(|h| (h.heap, h.size)).collect()
    } else {
        trim_idle(&SLABS, idle).into_iter().map(|n| (n.heap, n.book.capacity)).collect()
    };
    crate::releases::release_each(gone, |g| g.1);
}

/// `CMAC_COPY_SLAB_REUSE`: freed slots are handed out again, cleared (on;
/// `0` or `off`: bump placement as before).
fn reuse_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_COPY_SLAB_REUSE", "reuse freed copy-slab slots")
}

/// `CMAC_COPY_SLAB_BINS=1`: bump heaps binned by size (opt-in, as in vodka).
fn bins_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("CMAC_COPY_SLAB_BINS").is_ok_and(|v| v.trim() == "1");
        tracing::info!(on, "perf: bin bump copy slabs by size (CMAC_COPY_SLAB_BINS)");
        on
    })
}

/// `CMAC_COPY_SLAB_BUDGET=1`: a heap is made only where the card's target
/// has room for it (opt-in, as in vodka).
fn budget_gate_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("CMAC_COPY_SLAB_BUDGET").is_ok_and(|v| v.trim() == "1");
        tracing::info!(on, "perf: gate copy slab growth on card budget (CMAC_COPY_SLAB_BUDGET)");
        on
    })
}

/// A GPU-owned copy's buffer of `size` bytes in a shared heap, and the
/// place to keep with the copy; `None` for a copy to commit on its own.
pub(crate) fn owned_buffer(size: u64) -> Option<(ID3D12Resource, Placed)> {
    if size == 0 || size > LARGEST {
        return None;
    }
    let host = crate::host::host()?;
    let gate = budget_gate_enabled();
    if reuse_enabled() {
        let can_zero = zero_source().is_some();
        let slot = REUSE_SLABS.allocate(
            size,
            reuse_capacity(crate::cardmem::tight_budget()),
            can_zero,
            |cap| growth_allowed(gate, cap, crate::cardmem::may_grow),
            make,
        )?;
        let needs_zero = slot.needs_zero;
        let buffer = host.owned_title_buffer(size, Some((&slot.heap, slot.offset)))?;
        let unknown = SlotTag::unknown(slot);
        // SAFETY: the buffer keeps the tag to its final release.
        if let Err(error) = unsafe { buffer.SetPrivateDataInterface(&SLOT_TAG_GUID, &unknown) } {
            // The range and its heap stay out of use: the driver may hold
            // the tag anyway.
            std::mem::forget(unknown);
            tracing::warn!(%error, "host copies: a copy slot's tag was refused; the slot is retired for good");
            return None;
        }
        // Only the buffer's width: the rest of its slot is never read.
        queue_zero(&PENDING_ZEROS, &ZEROS_WAITING, needs_zero, &buffer, size);
        return Some((buffer, Placed { book: None, bytes: 0 }));
    }
    let kind = if bins_enabled() { Kind::Binned } else { Kind::Legacy };
    let (heap, offset, placed) =
        allocate(&SLABS, size, kind, crate::host::moment(), |cap| growth_allowed(gate, cap, crate::cardmem::may_grow), make)?;
    let buffer = host.owned_title_buffer(size, Some((&heap, offset)))?;
    crate::poolheap::hold(&buffer, &heap).then_some((buffer, placed))
}

fn make(capacity: u64) -> Option<ID3D12Heap> {
    let host = crate::host::host()?;
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: capacity,
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    let made = {
        let _making = crate::releases::making();
        unsafe { host.device.CreateHeap(&desc, &mut heap) }
    };
    let Some(heap) = made.as_ref().ok().and(heap) else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(error = ?made.err(), "host copies: no heap to place them in: each is made on its own (said once)")
        });
        return None;
    };
    crate::hostmem::heap(crate::hostmem::Pool::Copies, &heap);
    // At the committed shader-writable buffers' priority, with `CMAC_RESIDENCY_PLACED_HEAPS=1`
    // (`crate::residency::placed_heaps`, off by default). From LarpCity (larpcity/larp, GPL-3.0)
    // #3288 cfd3e7c4 (2026-12-12, round 8).
    // (After every target since 2026-12-25: `crate::residency::copies_heap`.)
    if crate::residency::placed_heaps() {
        crate::residency::set_heap(&host.device, &heap, crate::residency::copies_heap());
    }
    crate::host::name(&heap, || "host copies of memory the GPU owns".to_owned());
    tracing::debug!(
        live_mb = COUNTS.live.load(Relaxed) >> 20,
        kept_mb = (COUNTS.kept.load(Relaxed) + capacity) >> 20,
        "host copies: a heap made for copies of memory the GPU owns"
    );
    Some(heap)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts() -> &'static Counts {
        Box::leak(Box::default())
    }

    fn slabs<H>() -> Mutex<Slabs<H>> {
        Mutex::new(Slabs::new(counts()))
    }

    fn place<H: Clone + Send + 'static>(s: &Mutex<Slabs<H>>, size: u64, make: impl FnOnce() -> Option<H>) -> Option<(H, u64, Placed)> {
        allocate(s, size, Kind::Legacy, 0, |_| true, |_| make())
    }

    fn reusable<H>(over: fn() -> bool) -> &'static ReuseSlabs<H> {
        Box::leak(Box::new(ReuseSlabs::new(counts(), over, || 0)))
    }

    fn slot(slabs: &'static ReuseSlabs<u64>, bytes: u64) -> Slot<u64> {
        slabs.allocate(bytes, 4 * ALIGN, true, |_| true, |_| Some(crate::host::fresh_id())).unwrap()
    }

    #[test]
    fn copies_are_placed_one_after_another_on_64_kib() {
        assert_eq!(fit(0, 1, HEAP), Some((0, ALIGN)));
        assert_eq!(fit(ALIGN, 3 * ALIGN, HEAP), Some((ALIGN, 4 * ALIGN)));
        assert_eq!(fit(ALIGN + 1, ALIGN, HEAP), Some((2 * ALIGN, 3 * ALIGN)));
        assert_eq!(fit(HEAP - ALIGN, ALIGN + 1, HEAP), None);
        assert_eq!(fit(u64::MAX - 1, ALIGN, HEAP), None);
    }

    #[test]
    fn copies_and_heaps_are_counted_until_let_go() {
        let s = slabs::<u32>();
        let c = s.lock().unwrap().counts;
        let a = place(&s, 1, || Some(1)).unwrap();
        let b = place(&s, ALIGN + 1, || unreachable!()).unwrap();
        assert_eq!((a.0, a.1, b.0, b.1), (1, 0, 1, ALIGN));
        assert_eq!((c.live.load(Relaxed), c.kept.load(Relaxed)), (3 * ALIGN, HEAP));
        assert!(place(&s, LARGEST + 1, || unreachable!()).is_none());
        drop((a, b));
        assert_eq!(c.live.load(Relaxed), 0);
        assert_eq!(c.kept.load(Relaxed), HEAP);
        drop(trim_idle(&s, |_| true));
        assert_eq!((c.kept.load(Relaxed), c.reserved.load(Relaxed)), (0, 0));
    }

    /// vodka 0.8.1 (f5377c8, #2008): binned heaps hold 2 to 8 copies of
    /// their size, never past 2 MiB, fewer as the slack grows.
    #[test]
    fn binned_heaps_hold_a_few_copies_of_their_size() {
        assert_eq!(Kind::Legacy.capacity(ALIGN, 0), HEAP);
        assert_eq!(Kind::Binned.capacity(ALIGN, 0), 8 * ALIGN);
        assert_eq!(Kind::Binned.capacity(ALIGN, 64 << 20), 4 * ALIGN);
        assert_eq!(Kind::Binned.capacity(ALIGN, 128 << 20), 2 * ALIGN);
        assert_eq!(Kind::Binned.capacity(LARGEST, 0), 2 << 20);
        assert_ne!(Kind::Binned.bin(ALIGN), Kind::Binned.bin(2 * ALIGN));
        let s = slabs::<u32>();
        let a = allocate(&s, ALIGN, Kind::Binned, 0, |_| true, |_| Some(1)).unwrap();
        let b = allocate(&s, 2 * ALIGN, Kind::Binned, 0, |_| true, |_| Some(2)).unwrap();
        let c = allocate(&s, ALIGN, Kind::Binned, 0, |_| true, |_| unreachable!()).unwrap();
        assert_eq!((a.0, b.0, c.0, c.1), (1, 2, 1, ALIGN));
        // Refused growth commits the copy.
        assert!(allocate(&s, 3 * ALIGN, Kind::Binned, 0, |_| false, |_| unreachable!()).is_none());
    }

    /// vodka 0.8.1 (f6426ea): a slot handed out again waits for a clear; a
    /// range never handed out does not.
    #[test]
    fn reused_slot_queues_zero_and_virgin_slot_does_not() {
        let slabs = reusable(|| false);
        let pending = Mutex::new(Vec::new());
        let waiting = AtomicBool::new(false);
        let first = slot(slabs, 2 * ALIGN);
        let id = first.heap_id;
        drop(first);
        let tail = slot(slabs, 2 * ALIGN);
        assert_eq!((tail.heap_id, tail.offset), (id, 2 * ALIGN));
        queue_zero(&pending, &waiting, tail.needs_zero, &tail.offset, tail.bytes);
        assert!(!waiting.load(Acquire));
        // With no zero source, freed ranges are never handed out.
        assert!(slabs.allocate(ALIGN, 4 * ALIGN, false, |_| false, |_| unreachable!()).is_none());
        let reused = slot(slabs, ALIGN);
        assert_eq!((reused.heap_id, reused.offset), (id, 0));
        queue_zero(&pending, &waiting, reused.needs_zero, &reused.offset, reused.bytes);
        assert!(waiting.load(Acquire));
        assert_eq!(*pending.lock().unwrap(), [(0, ALIGN)]);
        let split = slot(slabs, ALIGN);
        assert_eq!((split.heap_id, split.offset, split.needs_zero), (id, ALIGN, true));
    }

    /// vodka 0.8.1 (f6426ea, 41441a0 F1): a slot comes back on the tag's
    /// last release, merged with its neighbours; empty heaps go on a sweep.
    #[test]
    fn slot_only_returns_after_last_ref_drop_and_coalesces() {
        let slabs = reusable(|| false);
        let a = slot(slabs, ALIGN);
        let b = slot(slabs, ALIGN);
        let id = b.heap_id;
        let c = slot(slabs, 2 * ALIGN);
        let resource = SlotTag::unknown(b);
        let descriptor = resource.cast::<IUnknown>().unwrap();
        let list = descriptor.clone();
        drop((a, c, resource, descriptor));
        assert_eq!(slabs.counts.live.load(Relaxed), ALIGN);
        assert!(slabs.allocate(3 * ALIGN, 4 * ALIGN, true, |_| false, |_| unreachable!()).is_none());
        drop(list);
        assert_eq!(slabs.counts.live.load(Relaxed), 0);
        let all = slot(slabs, 4 * ALIGN);
        assert_eq!((all.heap_id, all.offset, all.needs_zero), (id, 0, true));
        drop(slabs.sweep(|_| true));
        assert_eq!(slabs.counts.kept.load(Relaxed), 4 * ALIGN);
        drop(all);
        drop(slabs.sweep(|_| false));
        assert_eq!(slabs.counts.kept.load(Relaxed), 4 * ALIGN);
        drop(slabs.sweep(|_| true));
        assert_eq!(slabs.counts.reserved.load(Relaxed), 0);
    }

    #[test]
    fn a_second_empty_heap_goes_and_over_budget_the_last_too() {
        let slabs = reusable(|| false);
        let a = slot(slabs, 4 * ALIGN);
        let b = slot(slabs, 4 * ALIGN);
        assert_ne!(a.heap_id, b.heap_id);
        drop(a);
        assert_eq!(slabs.counts.kept.load(Relaxed), 8 * ALIGN);
        drop(b);
        assert_eq!(slabs.counts.kept.load(Relaxed), 4 * ALIGN);
        let tight = reusable(|| true);
        drop(slot(tight, ALIGN));
        assert_eq!(tight.counts.reserved.load(Relaxed), 0);
    }

    #[test]
    fn growth_asks_the_budget_only_when_gated() {
        assert!(growth_allowed(false, 1, |_| unreachable!()));
        assert!(!growth_allowed(true, 1, |_| false));
        assert!(growth_allowed(true, 1, |_| true));
    }

    /// Places 200,000 copies of 64 KiB, the `n`th let go `life(n)` copies
    /// later (never for `None`), and checks after each that the heaps kept
    /// stay within twice the most copies alive so far, the slack and the
    /// heap being filled.
    fn churn(life: impl Fn(u32) -> Option<u32>) -> (u32, u32) {
        let s = slabs::<u32>();
        let c = s.lock().unwrap().counts;
        let mut alive: std::collections::BTreeMap<u32, Vec<Placed>> = Default::default();
        let mut forever = Vec::new();
        let (mut placed, mut committed, mut most) = (0, 0, 0);
        for n in 0..200_000u32 {
            alive.remove(&n);
            match place(&s, ALIGN, || Some(n)) {
                Some((_, _, p)) => {
                    placed += 1;
                    match life(n) {
                        Some(l) => alive.entry(n + l.max(1)).or_default().push(p),
                        None => forever.push(p),
                    }
                }
                None => committed += 1,
            }
            let (live, kept) = (c.live.load(Relaxed), c.kept.load(Relaxed));
            most = most.max(live);
            assert!(kept <= 2 * most + SLACK + HEAP, "kept {kept} most alive {most} at {n}");
        }
        (placed, committed)
    }

    #[test]
    fn short_lived_copies_are_all_placed() {
        assert_eq!(churn(|n| Some(200 + n % 300)), (200_000, 0));
    }

    #[test]
    fn copies_kept_for_good_fall_back_to_their_own_buffers() {
        let (placed, committed) = churn(|n| (n % 7 != 0).then_some(300));
        assert!(placed > 0 && committed > 0, "placed {placed} committed {committed}");
    }
}
