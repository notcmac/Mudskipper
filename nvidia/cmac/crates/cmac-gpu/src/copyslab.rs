//! Standing slabs of PC memory for the small (under 1 MiB) mirrored copies of
//! title buffers (`CMAC_COPY_SLABS`, on by default), and one maker for a new
//! copy (`CMAC_ONE_MAKER`, on by default) in `crate::shadow::lookup`.
//!
//! Ported from LARP More Better v0.8.1 (GPL-3.0-or-later), commit 82a3657,
//! `crates/larp-gpu/src/copyslab.rs`; 2026-12-22. Names `LARP_X` are
//! `CMAC_X` here, the defaults are More Better's.
//!
//! - **Standing slabs.** A small title buffer's copy (`crate::shadow`'s
//!   `mirrored`) was one committed buffer each, made by the recording thread
//!   that first drew with it: a kernel allocation in the middle of a frame
//!   (More Better's note: 100-420 ms stalls). Here buffers of 64 KiB to
//!   960 KiB are placed and mapped ahead, in 4 MiB heaps of the PC's memory
//!   (write-back, pool L0: what `Host::shared_buffer` makes), by a worker
//!   thread below the frame's threads (`cmac-copy-slabs`). A piece given back
//!   waits until nothing else holds its buffer and every submission running
//!   then has finished (`crate::host::retire`), and is zeroed before it is
//!   handed out again: a committed buffer starts as zeros, and a copy is read
//!   where nothing was written.
//! - **One maker.** Two to eight recording threads that ask for the same new
//!   copy at once each made it and all but one threw theirs away. Now one
//!   makes it and the others wait for it (200 ms at most), with a guard
//!   against a thread waiting for itself.
//!
//! **What differs from More Better** (this tree's fit):
//! - No card memory is used: the heaps are the PC's. They are counted where
//!   this tree counts heaps of pieces (`crate::hostmem`: `heap_of_pieces` at
//!   `Place::Pc`, a piece into `Pool::Copies` while a copy holds it), so the
//!   stock shows as "free in the layer's heaps" and not as copies.
//! - The stock's bookkeeping ([`Class`]) is apart from the host's objects, so
//!   a test runs a long random pattern of take and give with no device.
//! - A piece goes back when its [`Slab`] is dropped (More Better: a call in
//!   the copy's drop), so a copy made and thrown away gives it back too.
//! - Under commit pressure (`crate::commit::pressed`) idle heaps go at once
//!   and down to one quarter heap of stock; More Better waits 60 s always.
//! - Counters for the session watch's minute line ([`minute`]).

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

const STEP: u64 = 64 << 10;
/// Size classes 1..=15 (64 KiB to 960 KiB), index = class - 1.
const CLASSES: usize = 15;
/// Target bytes per standing PC slab heap.
const HEAP_TARGET: u64 = 4 << 20;
/// How long a heap stays with every piece free before it goes (More Better's
/// `heaps::idle_pool_ttl`, 60 s; its 30 s on a PC with little RAM is not
/// ported: this tree's commit valve does that work, see [`trim_idle`]).
const IDLE_TTL: Duration = Duration::from_secs(60);

fn class_of(size: u64) -> Option<usize> {
    if size == 0 || !size.is_multiple_of(STEP) {
        return None;
    }
    let c = (size / STEP) as usize;
    (1..=CLASSES).contains(&c).then_some(c - 1)
}

fn class_bytes(i: usize) -> u64 {
    (i as u64 + 1) * STEP
}

fn pieces_per_heap(i: usize) -> u64 {
    (HEAP_TARGET / class_bytes(i)).max(4)
}

/// The stock a class keeps: under it a heap is made.
fn low_stock(i: usize) -> u64 {
    pieces_per_heap(i) / 4 + 1
}

// ------------------------------------------------------------ switches

/// `CMAC_COPY_SLABS` (on by default; `0` or `off`: every small copy is a
/// committed buffer, as before).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        static READ: OnceLock<bool> = OnceLock::new();
        let on = crate::perf_flags::env_bool(
            &READ,
            "CMAC_COPY_SLABS",
            "small copies of title buffers from standing slabs of PC memory made ahead",
        );
        if on {
            tracing::info!(bound_mb = bound() >> 20, "copy slabs: the most PC memory they hold (CMAC_COPY_SLABS_MB)");
        }
        on
    })
}

/// `CMAC_COPY_SLABS_MB` (256; 16 to 4096): the most PC memory the slabs hold.
fn bound() -> u64 {
    static B: OnceLock<u64> = OnceLock::new();
    *B.get_or_init(|| bound_of(std::env::var("CMAC_COPY_SLABS_MB").ok().as_deref()))
}

fn bound_of(value: Option<&str>) -> u64 {
    value.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(256).clamp(16, 4096) << 20
}

/// `CMAC_ONE_MAKER` (on by default; `0` or `off`: every thread that finds no
/// copy makes one, as before).
pub(crate) fn one_maker_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_ONE_MAKER", "one thread makes a new host copy, the others asking for it wait")
}

// ------------------------------------------------------------ counters

/// Pieces handed out, pieces given back, asks of a size the slabs hold that
/// found no piece (the copy was committed instead), heaps made, heaps the
/// bound refused, pieces zeroed on the asking thread, heaps that could not
/// be made, turns that waited for another maker, waits that ran out.
#[derive(Clone, Copy)]
enum N {
    Taken,
    Given,
    Refused,
    HeapsMade,
    BoundRefused,
    ZeroedInline,
    HeapFailed,
    Waited,
    WaitRanOut,
}
static COUNT: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

fn count(n: N) {
    COUNT[n as usize].fetch_add(1, Relaxed);
}

// ------------------------------------------------------------ the stock

/// One ready buffer: `resource` placed in heap number `heap` of its class,
/// mapped at `data`.
struct Piece<R> {
    resource: R,
    data: *mut u8,
    heap: usize,
    /// Stamped when this piece enters the zeroed free stock.
    free_since: Instant,
}
// SAFETY: D3D12 resources are free-threaded; `data` is a persistent CPU mapping
// of `resource` that remains valid for its lifetime.
unsafe impl<R: Send> Send for Piece<R> {}

struct SlabHeap<H> {
    _heap: H,
    /// Successfully placed and mapped pieces (creation may stop partway).
    pieces: usize,
}

/// The pieces of one size, by where they are: zeroed and ready (`free`),
/// back and not yet zeroed (`dirty`), given back and still held by a
/// submission or another holder (`parked`). The rest are with a copy, or on
/// their way through `crate::host::retire`.
struct Class<R, H> {
    /// An index is reused only after all pieces at that index are destroyed.
    heaps: Vec<Option<SlabHeap<H>>>,
    free: Vec<Piece<R>>,
    dirty: Vec<Piece<R>>,
    parked: Vec<Piece<R>>,
}

impl<R, H> Class<R, H> {
    fn new() -> Self {
        Class { heaps: Vec::new(), free: Vec::new(), dirty: Vec::new(), parked: Vec::new() }
    }

    /// A made heap and its pieces join the stock; its number.
    fn install(&mut self, heap: H, mut pieces: Vec<Piece<R>>, now: Instant) -> usize {
        let index = self.heaps.iter().position(Option::is_none).unwrap_or(self.heaps.len());
        let heap = Some(SlabHeap { _heap: heap, pieces: pieces.len() });
        if index == self.heaps.len() {
            self.heaps.push(heap);
        } else {
            self.heaps[index] = heap;
        }
        for p in &mut pieces {
            p.heap = index;
            p.free_since = now;
        }
        self.free.extend(pieces);
        index
    }

    /// A piece for a copy: a zeroed one, else one the taker must zero.
    fn take(&mut self) -> Option<(Piece<R>, bool)> {
        match self.free.pop() {
            Some(p) => Some((p, false)),
            None => self.dirty.pop().map(|p| (p, true)),
        }
    }

    /// The pieces that can be handed out without a heap being made.
    fn stock(&self) -> usize {
        self.free.len() + self.dirty.len()
    }

    /// All pieces placed, and those not in the zeroed free stock.
    fn pieces(&self) -> (usize, usize) {
        let all: usize = self.heaps.iter().flatten().map(|heap| heap.pieces).sum();
        (all, all - self.free.len())
    }

    /// The parked pieces nothing else holds (`idle`), taken out.
    fn unpark(&mut self, idle: impl Fn(&R) -> bool) -> Vec<Piece<R>> {
        let (go, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut self.parked).into_iter().partition(|p| idle(&p.resource));
        self.parked = stay;
        go
    }

    /// The heaps that can go ([`surplus_heaps`]) and their pieces, taken out
    /// of the stock: the caller drops the pieces, then the heaps.
    fn surplus(
        &mut self,
        minimum_stock: usize,
        now: Instant,
        ttl: Duration,
        idle: impl Fn(&R) -> bool,
    ) -> (Vec<Piece<R>>, Vec<SlabHeap<H>>) {
        if self.heaps.iter().flatten().take(2).count() < 2 {
            return (Vec::new(), Vec::new());
        }
        let mut ids = surplus_heaps(
            self.heaps.iter().map(|heap| heap.as_ref().map_or(0, |heap| heap.pieces)),
            self.free.iter().map(|p| (p.heap, p.free_since)),
            minimum_stock,
            now,
            ttl,
        );
        // A free piece normally has only our resource reference.
        // Keep the heap if a violated reference invariant is detected.
        let mut referenced = BTreeSet::new();
        for p in &self.free {
            if ids.binary_search(&p.heap).is_ok() && !idle(&p.resource) {
                referenced.insert(p.heap);
            }
        }
        ids.retain(|id| !referenced.contains(id));
        if ids.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let (pieces, kept): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.free).into_iter().partition(|p| ids.binary_search(&p.heap).is_ok());
        self.free = kept;
        let heaps = ids.into_iter().filter_map(|id| self.heaps[id].take()).collect();
        (pieces, heaps)
    }
}

type HostClass = Class<ID3D12Resource, ID3D12Heap>;

struct Slabs {
    classes: Vec<Mutex<HostClass>>,
    bytes: AtomicU64,
    heaps_released: AtomicU64,
    wake: Condvar,
    wake_lock: Mutex<bool>,
}
// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Slabs {}
// SAFETY: as above.
unsafe impl Sync for Slabs {}

static SLABS: OnceLock<Option<Slabs>> = OnceLock::new();

fn slabs() -> Option<&'static Slabs> {
    if let Some(made) = SLABS.get() {
        return made.as_ref();
    }
    // Only with a host that is there: this never makes the device (a test, or
    // an ask before the host is up, finds no slabs and nothing is decided).
    if !on() || crate::host::host_if_initialized().is_none() {
        return None;
    }
    SLABS
        .get_or_init(|| {
            let s = Slabs {
                classes: (0..CLASSES).map(|_| Mutex::new(Class::new())).collect(),
                bytes: AtomicU64::new(0),
                heaps_released: AtomicU64::new(0),
                wake: Condvar::new(),
                wake_lock: Mutex::new(false),
            };
            let spawned = std::thread::Builder::new().name("cmac-copy-slabs".into()).spawn(worker);
            if let Err(e) = spawned {
                tracing::warn!(error = %e, "CMAC_COPY_SLABS: failed to spawn worker; staying off");
                return None;
            }
            Some(s)
        })
        .as_ref()
}

fn class(s: &Slabs, i: usize) -> std::sync::MutexGuard<'_, HostClass> {
    s.classes[i].lock().unwrap_or_else(|e| e.into_inner())
}

fn nudge(s: &Slabs) {
    *s.wake_lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
    s.wake.notify_one();
}

fn make_heap(s: &Slabs, i: usize) -> bool {
    let Some(host) = crate::host::host_if_initialized() else { return false };
    let piece = class_bytes(i);
    let n = pieces_per_heap(i);
    let size = piece * n;
    if s.bytes.load(Relaxed) + size > bound() {
        count(N::BoundRefused);
        return false;
    }
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: size,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    let made = {
        let _making = crate::releases::making();
        // SAFETY: plain heap creation.
        unsafe { host.device.CreateHeap(&desc, &mut heap) }
    };
    let Some(heap) = made.as_ref().ok().and(heap) else {
        count(N::HeapFailed);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(error = ?made.err(), size, "CMAC_COPY_SLABS: standing heap creation failed (said once)");
        });
        return false;
    };
    crate::host::name(&heap, || format!("copy slabs, class {} KiB", piece >> 10));
    // The PC's memory, as the committed copies it stands for.
    crate::residency::set_heap(&host.device, &heap, crate::residency::Priority::Low);
    let mut pieces = Vec::with_capacity(n as usize);
    let now = Instant::now();
    for k in 0..n {
        let rd = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: piece,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut r: Option<ID3D12Resource> = None;
        // SAFETY: placed in a disjoint 64 KiB-aligned slice of our standing heap.
        let placed = unsafe {
            host.device
                .CreatePlacedResource(&heap, k * piece, &rd, D3D12_RESOURCE_STATE_COMMON, None, &mut r)
        };
        let Some(r) = placed.ok().and(r) else { break };
        let mut data = std::ptr::null_mut();
        // SAFETY: live write-back buffer mapped persistently for the run.
        if unsafe { r.Map(0, None, Some(&mut data)) }.is_err() {
            break;
        }
        pieces.push(Piece { resource: r, data: data.cast(), heap: 0, free_since: now });
    }
    if pieces.is_empty() {
        count(N::HeapFailed);
        return false;
    }
    // Counted from here until [`trim_idle`] lets it go (`crate::hostmem`).
    crate::made::at("heap of copy slabs", size);
    crate::hostmem::heap_of_pieces(crate::hostmem::Place::Pc, size);
    s.bytes.fetch_add(size, Relaxed);
    count(N::HeapsMade);
    class(s, i).install(heap, pieces, Instant::now());
    true
}

/// A heap is fully idle only if every mapped piece is in the zeroed
/// free list. The last piece to enter it starts the heap's idle hold.
fn surplus_heaps(
    pieces_by_heap: impl Iterator<Item = usize>,
    free_pieces: impl Iterator<Item = (usize, Instant)>,
    minimum_stock: usize,
    now: Instant,
    ttl: Duration,
) -> Vec<usize> {
    let mut heaps_left = 0;
    let mut stock: Vec<_> = pieces_by_heap
        .map(|total| {
            heaps_left += usize::from(total > 0);
            (total, 0, None)
        })
        .collect();
    if heaps_left <= 1 {
        return Vec::new();
    }
    let mut free_stock = 0;
    for (heap, since) in free_pieces {
        let (_, free, empty_since) = &mut stock[heap];
        *free += 1;
        *empty_since = (*empty_since).max(Some(since));
        free_stock += 1;
    }
    let mut released = Vec::new();
    for (index, (total, free, empty_since)) in stock.into_iter().enumerate() {
        if heaps_left <= 1 {
            break;
        }
        if total == free
            && free_stock - free >= minimum_stock
            && empty_since.is_some_and(|since| now.saturating_duration_since(since) >= ttl)
        {
            released.push(index);
            free_stock -= free;
            heaps_left -= 1;
        }
    }
    released
}

/// The hold and the stock kept when heaps go: More Better's (60 s idle, two
/// heaps' low mark), or, while the PC's commit is under its floor
/// (`crate::commit::pressed`, this tree's valve), at once and down to one
/// low mark, so that what is made ahead goes back under pressure.
fn trim_terms(i: usize, pressed: bool) -> (usize, Duration) {
    let low = low_stock(i) as usize;
    if pressed { (low, Duration::ZERO) } else { (2 * low, IDLE_TTL) }
}

fn trim_idle(s: &Slabs, now: Instant) {
    let pressed = crate::commit::pressed();
    for i in 0..CLASSES {
        let n = pieces_per_heap(i);
        let (minimum, ttl) = trim_terms(i, pressed);
        let (pieces, heaps) = class(s, i).surplus(minimum, now, ttl, |r| crate::host::references(r) == 1);
        if heaps.is_empty() {
            continue;
        }
        let count = heaps.len() as u64;
        // Free placed resources before their heaps, outside the queue lock.
        // (The heaps on the release thread, `crate::releases`, as every heap goes since the merge
        // with vodka v0.9.0's.)
        drop(pieces);
        crate::releases::release_each(heaps, |_| n * class_bytes(i));
        let bytes = count * n * class_bytes(i);
        crate::hostmem::heap_of_pieces_gone(crate::hostmem::Place::Pc, bytes);
        s.bytes.fetch_sub(bytes, Relaxed);
        s.heaps_released.fetch_add(count, Relaxed);
    }
}

/// Heap count, committed and limit bytes, pieces in use or pending reuse,
/// and heap releases since startup.
pub(crate) fn summary() -> (usize, u64, u64, usize, u64) {
    let Some(s) = SLABS.get().and_then(Option::as_ref) else { return (0, 0, bound(), 0, 0) };
    let mut heaps = 0;
    let mut occupied = 0;
    for i in 0..CLASSES {
        let class = class(s, i);
        heaps += class.heaps.iter().flatten().count();
        occupied += class.pieces().1;
    }
    (heaps, s.bytes.load(Relaxed), bound(), occupied, s.heaps_released.load(Relaxed))
}

/// For the session watch's minute line (`crate::madeahead::minute`): what the
/// slabs hold, what is in use and free, the largest piece free now, and what
/// was refused. `None` while there are no slabs.
pub(crate) fn minute() -> Option<String> {
    let s = SLABS.get().and_then(Option::as_ref)?;
    let (mut heaps, mut in_use, mut in_use_bytes, mut free, mut free_bytes, mut waiting, mut largest) = (0, 0, 0u64, 0, 0u64, 0, 0u64);
    for i in 0..CLASSES {
        let class = class(s, i);
        let bytes = class_bytes(i);
        heaps += class.heaps.iter().flatten().count();
        let (all, not_free) = class.pieces();
        // Given back and not yet zeroed, or still held: neither in use nor free.
        let back = class.dirty.len() + class.parked.len();
        in_use += not_free.saturating_sub(back);
        in_use_bytes += not_free.saturating_sub(back) as u64 * bytes;
        waiting += back;
        free += all - not_free;
        free_bytes += (all - not_free) as u64 * bytes;
        if all > not_free {
            largest = bytes;
        }
    }
    let c = |n: N| COUNT[n as usize].load(Relaxed);
    Some(format!(
        "copy slabs (CMAC_COPY_SLABS, PC memory): {heaps} heaps {} of {} MB; in use {in_use} pieces {:.1} MB, free {free} pieces \
         {:.1} MB, largest free piece {} KiB, {waiting} given back and waiting; since the start: {} taken, {} given back, {} \
         refused (committed instead), {} zeroed by the taker, heaps {} made {} released {} refused by the bound {} failed; \
         one maker (CMAC_ONE_MAKER): {} waits, {} ran out",
        s.bytes.load(Relaxed) >> 20,
        bound() >> 20,
        in_use_bytes as f64 / 1048576.0,
        free_bytes as f64 / 1048576.0,
        largest >> 10,
        c(N::Taken),
        c(N::Given),
        c(N::Refused),
        c(N::ZeroedInline),
        c(N::HeapsMade),
        s.heaps_released.load(Relaxed),
        c(N::BoundRefused),
        c(N::HeapFailed),
        c(N::Waited),
        c(N::WaitRanOut),
    ))
}

fn zero(p: &Piece<ID3D12Resource>, bytes: u64) {
    // SAFETY: `p.data` is valid for `bytes` and no copy or GPU submission holds `p`.
    unsafe { std::ptr::write_bytes(p.data, 0, bytes as usize) };
}

fn worker() {
    // Below frame threads.
    // SAFETY: plain call on our own thread.
    unsafe {
        use windows::Win32::System::Threading::*;
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    // (`SLABS` is set once the call that started this thread returns.)
    let s = loop {
        if let Some(s) = SLABS.get().and_then(Option::as_ref) {
            break s;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let began = Instant::now();
    for i in 0..CLASSES {
        make_heap(s, i);
    }
    let (heaps, bytes, ..) = summary();
    tracing::info!(
        mb = bytes >> 20,
        heaps,
        ms = began.elapsed().as_millis() as u64,
        "CMAC_COPY_SLABS: the first standing heaps of PC memory are ready"
    );
    let mut trimmed_at = Instant::now();
    loop {
        {
            let mut woken = s.wake_lock.lock().unwrap_or_else(|e| e.into_inner());
            if !*woken {
                woken = s
                    .wake
                    .wait_timeout(woken, Duration::from_millis(50))
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
            *woken = false;
        }
        for i in 0..CLASSES {
            let mut dirty = std::mem::take(&mut class(s, i).dirty);
            if !dirty.is_empty() {
                for p in &dirty {
                    zero(p, class_bytes(i));
                }
                let now = Instant::now();
                for p in &mut dirty {
                    p.free_since = now;
                }
                class(s, i).free.extend(dirty);
            }
            let free_again = class(s, i).unpark(|r| crate::host::references(r) == 1);
            for p in free_again {
                crate::host::retire(Back { piece: Some(p), class: i });
            }
            let stock = class(s, i).stock() as u64;
            if stock < low_stock(i) {
                make_heap(s, i);
            }
        }
        if trimmed_at.elapsed() >= Duration::from_secs(1) {
            trimmed_at = Instant::now();
            trim_idle(s, trimmed_at);
        }
    }
}

struct Back {
    piece: Option<Piece<ID3D12Resource>>,
    class: usize,
}

impl Drop for Back {
    fn drop(&mut self) {
        let Some(p) = self.piece.take() else { return };
        let Some(s) = SLABS.get().and_then(Option::as_ref) else { return };
        let mut c = class(s, self.class);
        if crate::host::references(&p.resource) != 1 {
            c.parked.push(p);
            return;
        }
        c.dirty.push(p);
    }
}

/// A standing slab piece owned by a `Shadow` copy; given back when dropped.
pub(crate) struct Slab {
    piece: Option<Piece<ID3D12Resource>>,
    class: usize,
}

impl Slab {
    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.piece.as_ref().expect("slab holds piece until give_back").resource
    }

    pub(crate) fn data(&self) -> *mut u8 {
        self.piece.as_ref().map_or(std::ptr::null_mut(), |p| p.data)
    }
}

impl Drop for Slab {
    /// Parks the piece so the worker retires, zeroes, and recycles it once
    /// all COM references and in-flight GPU submissions finish (More
    /// Better's `give_back`).
    fn drop(&mut self) {
        let Some(piece) = self.piece.take() else { return };
        crate::hostmem::piece_back(crate::hostmem::Pool::Copies, crate::hostmem::Place::Pc, class_bytes(self.class));
        count(N::Given);
        // (No slabs: the piece's buffer is released here, its heap stays with its other pieces.)
        let Some(s) = SLABS.get().and_then(Option::as_ref) else { return };
        class(s, self.class).parked.push(piece);
        nudge(s);
    }
}

/// Starts the standing slab worker proactively before gameplay begins: from
/// the host's sweep (`crate::madeahead::second`), so from the first second
/// the host is there.
pub(crate) fn warm() {
    let _ = slabs();
}

/// Hands out a zeroed, mapped PC slab of `size` bytes (a 64 KiB multiple under
/// 1 MiB) if one is available; `None` falls back to `Host::shared_buffer`.
pub(crate) fn take(size: u64) -> Option<Slab> {
    let i = class_of(size)?;
    let s = slabs()?;
    let bytes = class_bytes(i);
    let piece = loop {
        let got = class(s, i).take();
        let Some((p, here)) = got else { break None };
        if here {
            zero(&p, bytes);
            count(N::ZeroedInline);
        }
        if crate::host::references(&p.resource) != 1 {
            tracing::error!("CMAC_COPY_SLABS: piece still referenced at hand-out; re-parking until refs drop");
            // Re-park instead of `mem::forget` so the COM ref and its 4 MiB heap
            // can be reclaimed safely once external references finish.
            class(s, i).parked.push(p);
            nudge(s);
            continue;
        }
        break Some(p);
    };
    let Some(piece) = piece else {
        count(N::Refused);
        nudge(s);
        return None;
    };
    if class(s, i).free.len() as u64 <= pieces_per_heap(i) / 4 {
        nudge(s);
    }
    crate::hostmem::piece(crate::hostmem::Pool::Copies, crate::hostmem::Place::Pc, bytes);
    count(N::Taken);
    Some(Slab { piece: Some(piece), class: i })
}

// ------------------------------------------------------------ one maker

type MakeKey = (u64, u64, usize, bool);

struct Making {
    keys: Mutex<HashMap<MakeKey, u32>>,
    done: Condvar,
}

fn making() -> &'static Making {
    static M: OnceLock<Making> = OnceLock::new();
    M.get_or_init(|| Making { keys: Mutex::new(HashMap::new()), done: Condvar::new() })
}

thread_local! {
    /// Keys this thread is already making (prevents nested self-deadlock).
    static MINE: RefCell<Vec<MakeKey>> = const { RefCell::new(Vec::new()) };
}

pub(crate) struct MakerGuard {
    key: MakeKey,
}

impl Drop for MakerGuard {
    fn drop(&mut self) {
        let m = making();
        {
            let mut keys = m.keys.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(n) = keys.get_mut(&self.key) {
                *n -= 1;
                if *n == 0 {
                    keys.remove(&self.key);
                }
            }
        }
        MINE.with(|v| {
            let mut v = v.borrow_mut();
            if let Some(at) = v.iter().rposition(|k| *k == self.key) {
                v.remove(at);
            }
        });
        m.done.notify_all();
    }
}

pub(crate) enum Turn {
    Make(Option<MakerGuard>),
    Waited,
}

/// Deduplicates concurrent `shadow::lookup` copy creation for `(start, end, object, in_class)`.
pub(crate) fn turn(start: u64, end: u64, object: usize, in_class: bool) -> Turn {
    if !one_maker_on() {
        return Turn::Make(None);
    }
    turn_for((start, end, object, in_class))
}

fn turn_for(key: MakeKey) -> Turn {
    if MINE.with(|v| v.borrow().contains(&key)) {
        return Turn::Make(None);
    }
    let m = making();
    let mut keys = m.keys.lock().unwrap_or_else(|e| e.into_inner());
    if keys.contains_key(&key) {
        count(N::Waited);
        let began = Instant::now();
        let most = Duration::from_millis(200);
        while keys.contains_key(&key) {
            let left = most.saturating_sub(began.elapsed());
            if left.is_zero() {
                break;
            }
            keys = m.done.wait_timeout(keys, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        if !keys.contains_key(&key) {
            return Turn::Waited;
        }
        count(N::WaitRanOut);
    }
    *keys.entry(key).or_insert(0) += 1;
    drop(keys);
    MINE.with(|v| v.borrow_mut().push(key));
    Turn::Make(Some(MakerGuard { key }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slab_release_requires_full_idle_hold_and_headroom() {
        let start = Instant::now();
        let ttl = Duration::from_secs(60);
        let now = start + ttl;
        let minimum = 2 * (8 / 4 + 1);
        let free = |heap, n| (0..n).map(move |_| (heap, start));

        assert!(surplus_heaps([8].into_iter(), free(0, 8), minimum, now, ttl).is_empty());
        let low_stock = free(0, 8).chain(free(1, 5));
        assert!(surplus_heaps([8, 8].into_iter(), low_stock, minimum, now, ttl).is_empty());

        let checked_out = free(0, 7).chain(free(1, 7));
        assert!(surplus_heaps([8, 8].into_iter(), checked_out, minimum, now, ttl).is_empty());

        let just_returned = free(0, 7).chain([(0, now)]).chain(free(1, 6));
        assert!(surplus_heaps([8, 8].into_iter(), just_returned, minimum, now, ttl).is_empty());

        let surplus = free(0, 8).chain(free(1, 8));
        assert!(surplus_heaps([8, 8].into_iter(), surplus.clone(), minimum, now - Duration::from_millis(1), ttl).is_empty());
        assert_eq!(surplus_heaps([8, 8].into_iter(), surplus, minimum, now, ttl), [0]);

        // A partial heap must account for every successfully placed piece.
        let partial = free(0, 3).chain(free(1, 6));
        assert_eq!(surplus_heaps([3, 8].into_iter(), partial, minimum, now, ttl), [0]);
    }

    #[test]
    fn slab_release_rechecks_headroom_after_releasing_the_first_of_three_heaps() {
        let start = Instant::now();
        let ttl = Duration::from_secs(60);
        let free = |heap, n| (0..n).map(move |_| (heap, start));
        let stock = free(0, 8).chain(free(1, 8)).chain(free(2, 5));
        let minimum = 2 * (8 / 4 + 1);
        assert_eq!(surplus_heaps([8, 8, 8].into_iter(), stock, minimum, start + ttl, ttl), [0]);
    }

    #[test]
    fn size_classes_cover_64k_to_960k_only() {
        assert_eq!(class_of(0), None);
        assert_eq!(class_of(4096), None);
        assert_eq!(class_of(64 << 10), Some(0));
        assert_eq!(class_of(960 << 10), Some(14));
        assert_eq!(class_of(1 << 20), None);
        assert_eq!(class_bytes(0), 64 << 10);
        assert_eq!(class_bytes(14), 960 << 10);
        assert!(pieces_per_heap(0) >= 64);
        assert!(pieces_per_heap(14) >= 4);
    }

    #[test]
    fn one_maker_deduplicates_and_avoids_self_deadlock() {
        // (`turn_for`: the switch is not read, so the test does not depend on the environment.)
        let key = (0x1000, 0x2000, 0, false);
        let Turn::Make(guard) = turn_for(key) else {
            panic!("first caller should make");
        };
        assert!(guard.is_some());
        // Nested call on the same thread proceeds immediately without deadlocking.
        let Turn::Make(nested) = turn_for(key) else {
            panic!("nested same-thread call must not wait");
        };
        assert!(nested.is_none());
        // Another thread waits until `guard` drops, then gets `Turn::Waited`.
        // (This tree's, 2026-12-22: the guard is dropped once the second thread is seen
        // waiting, by its count, not after More Better's 15 ms. A busy machine did not start
        // the thread within 15 ms once: it came after the guard was gone and rightly made the
        // copy itself, and the test failed.)
        let waited = || COUNT[N::Waited as usize].load(Relaxed);
        let before = waited();
        let handle = std::thread::spawn(move || matches!(turn_for(key), Turn::Waited));
        let began = Instant::now();
        while waited() == before && began.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(guard);
        assert!(handle.join().unwrap(), "second thread should observe Turn::Waited");
    }

    // ---- this tree's own tests (not More Better's) ----

    #[test]
    fn the_bound_is_256_mb_and_stays_within_16_and_4096() {
        assert_eq!(bound_of(None), 256 << 20);
        assert_eq!(bound_of(Some(" 64 ")), 64 << 20);
        assert_eq!(bound_of(Some("1")), 16 << 20);
        assert_eq!(bound_of(Some("999999")), 4096 << 20);
        assert_eq!(bound_of(Some("many")), 256 << 20);
    }

    /// What the worker makes at the start, one heap a class: the figure the
    /// notes give for "when it fills".
    #[test]
    fn the_first_heaps_are_under_60_mb_and_every_class_fits_the_bound() {
        let first: u64 = (0..CLASSES).map(|i| class_bytes(i) * pieces_per_heap(i)).sum();
        assert_eq!(first, 58_112 << 10, "56.75 MiB: {first}");
        assert!(first < bound_of(None));
        // No heap of a class is over 4 MiB.
        assert_eq!((0..CLASSES).map(|i| class_bytes(i) * pieces_per_heap(i)).max(), Some(4 << 20));
    }

    #[test]
    fn under_pressure_heaps_go_at_once_and_down_to_one_low_mark() {
        let start = Instant::now();
        let free = |heap, n| (0..n).map(move |_| (heap, start));
        // Class 0: 64 pieces a heap, low mark 17.
        let (calm, hold) = trim_terms(0, false);
        let (pressed, at_once) = trim_terms(0, true);
        assert_eq!((calm, hold), (34, IDLE_TTL));
        assert_eq!((pressed, at_once), (17, Duration::ZERO));
        // Two heaps all free, just now: calm keeps both, pressure lets one go and never the last.
        let both = || free(0, 64).chain(free(1, 64));
        assert!(surplus_heaps([64, 64].into_iter(), both(), calm, start, hold).is_empty());
        assert_eq!(surplus_heaps([64, 64].into_iter(), both(), pressed, start, at_once), [0]);
        assert!(surplus_heaps([64].into_iter(), free(0, 64), pressed, start, at_once).is_empty());
        // What is left after pressure is no less than the mark under which a heap is made again.
        assert!(pressed as u64 >= low_stock(0));
    }

    /// A long random pattern of take and give, with heaps made when the stock
    /// is low and let go when idle, as the worker does it: no piece is ever
    /// in two places, none is lost, none of a heap that went is left, there
    /// are never more heaps than the pieces out at once asked for, and with
    /// everything given back the stock is whole.
    #[test]
    fn a_long_random_pattern_of_take_and_give_leaves_the_stock_whole() {
        const PER_HEAP: usize = 8;
        const LOW: usize = PER_HEAP / 4 + 1;
        let mut class: Class<u32, ()> = Class::new();
        let mut next_id = 0u32;
        let mut out: Vec<Piece<u32>> = Vec::new();
        // Pieces on their way back through `host::retire`.
        let mut retiring: Vec<Piece<u32>> = Vec::new();
        // The buffers something else still holds (a list, a cache).
        let mut held: BTreeSet<u32> = BTreeSet::new();
        let mut alive: BTreeSet<u32> = BTreeSet::new();
        let (mut made, mut released, mut most_heaps) = (0usize, 0usize, 0usize);
        // The most pieces that were not in the stock at once (with a copy,
        // held, or on their way back) when the worker looked.
        let mut most_out = 0usize;
        let start = Instant::now();
        let mut now = start;
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut make = |class: &mut Class<u32, ()>, alive: &mut BTreeSet<u32>, now: Instant| {
            let pieces: Vec<_> = (0..PER_HEAP)
                .map(|_| {
                    next_id += 1;
                    alive.insert(next_id);
                    Piece { resource: next_id, data: std::ptr::null_mut(), heap: usize::MAX, free_since: now }
                })
                .collect();
            class.install((), pieces, now);
        };
        for step in 0..200_000u32 {
            now += Duration::from_millis(random(40));
            // The load comes in waves, so that heaps are made and go again.
            let busy = (step / 5_000) % 2 == 0;
            match random(if busy { 7 } else { 10 }) {
                0..=2 if busy || random(4) == 0 => {
                    if let Some((p, _)) = class.take() {
                        assert!(!held.contains(&p.resource), "a held piece was handed out");
                        out.push(p);
                    }
                }
                3..=5 => {
                    if !out.is_empty() {
                        let p = out.swap_remove(random(out.len() as u64) as usize);
                        // One in five is still held by something for a while.
                        if random(5) == 0 {
                            held.insert(p.resource);
                        }
                        class.parked.push(p);
                    }
                }
                6 => {
                    if let Some(&id) = held.iter().next() {
                        held.remove(&id);
                    }
                }
                _ => {}
            }
            // The worker's pass, now and then.
            if random(3) == 0 {
                let dirty = std::mem::take(&mut class.dirty);
                for mut p in dirty {
                    p.free_since = now;
                    class.free.push(p);
                }
                for p in retiring.drain(..) {
                    if held.contains(&p.resource) { class.parked.push(p) } else { class.dirty.push(p) }
                }
                retiring.extend(class.unpark(|id| !held.contains(id)));
                most_out = most_out.max(class.pieces().0 - class.stock());
                if class.stock() < LOW {
                    make(&mut class, &mut alive, now);
                    made += 1;
                }
                let pressed = random(50) == 0;
                let (minimum, ttl) = if pressed { (LOW, Duration::ZERO) } else { (2 * LOW, Duration::from_secs(2)) };
                let (pieces, heaps) = class.surplus(minimum, now, ttl, |id| !held.contains(id));
                assert_eq!(pieces.len(), heaps.iter().map(|h| h.pieces).sum::<usize>(), "a heap went without all its pieces");
                released += heaps.len();
                for p in pieces {
                    assert!(alive.remove(&p.resource));
                }
            }
            most_heaps = most_heaps.max(class.heaps.iter().flatten().count());
            // Every piece alive is in exactly one place.
            if step % 97 == 0 {
                let mut seen = BTreeSet::new();
                let everywhere = class.free.iter().chain(&class.dirty).chain(&class.parked).chain(&out).chain(&retiring);
                for p in everywhere {
                    assert!(seen.insert(p.resource), "piece {} is in two places", p.resource);
                    assert!(class.heaps[p.heap].is_some(), "piece {} of a heap that went", p.resource);
                }
                assert_eq!(seen, alive, "a piece was lost");
                assert_eq!(class.pieces().0, alive.len());
            }
        }
        // Everything given back, nothing held, the worker run until it settles.
        held.clear();
        class.parked.extend(out.drain(..));
        for _ in 0..3 {
            let dirty = std::mem::take(&mut class.dirty);
            class.free.extend(dirty);
            class.dirty.extend(retiring.drain(..));
            retiring.extend(class.unpark(|_| true));
        }
        let (all, not_free) = class.pieces();
        assert_eq!(not_free, 0, "every piece is free again");
        assert_eq!(class.free.len(), alive.len());
        assert_eq!(all, class.heaps.iter().flatten().count() * PER_HEAP);
        assert_eq!(made - released, class.heaps.iter().flatten().count());
        assert!(made >= 10 && released >= 5, "the pattern made {made} heaps and let {released} go");
        // The stock never grew past what the pieces out at once asked for: a
        // heap is made only with under `LOW` pieces in stock, so the heaps
        // there ever were at once hold fewer pieces than the most that were
        // out, plus that mark, plus the one heap just made. (A stock that
        // crept up over the run, with heaps made and never let go, fails here.)
        assert!(
            most_heaps * PER_HEAP < most_out + LOW + PER_HEAP,
            "{most_heaps} heaps at once for at most {most_out} pieces out"
        );
        assert!(most_out >= 4 * PER_HEAP, "the pattern had {most_out} pieces out at once at most");
        // Idle long enough, all but the stock kept go, and never the last heap.
        let later = now + Duration::from_secs(3600);
        let (pieces, heaps) = class.surplus(2 * LOW, later, Duration::from_secs(2), |_| true);
        drop((pieces, heaps));
        let left = class.heaps.iter().flatten().count();
        assert!((1..=2).contains(&left), "{left} heaps left");
        assert_eq!(class.free.len(), left * PER_HEAP);
    }
}
