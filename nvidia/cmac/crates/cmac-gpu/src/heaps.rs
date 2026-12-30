//! Host buffers cut from heaps of ours, for the buffers a frame makes and
//! lets go.
//!
//! A committed buffer is an allocation of the graphics kernel's on
//! Microsoft's runtime (`crate::made`): made and freed every frame by the
//! hundred, they keep the card at paging work. A placed buffer is a piece of
//! a heap that stays: making one maps nothing, and letting it go gives its
//! piece back for the next. vkd3d-proton cuts its buffers so by itself.
//!
//! A piece is whole multiples of 64 KiB, the alignment D3D12 places a
//! buffer on; it is given back when the host destroys the buffer, by a
//! private-data object of the buffer's that the host releases then (as
//! `crate::host`'s `Gone`). The layer lets a buffer go only once the
//! submissions that name it have finished (`crate::host::retire`, a list's
//! reset), so a piece is never taken again while the card may use it.
//!
//! What a piece holds when it is taken again is what the buffer before it
//! held: a committed buffer starts zeroed, a placed one does not. So only
//! buffers whose taker writes every byte it reads later are cut here: upload
//! memory the CPU fills, read-back buffers a copy fills, ray tracing's
//! structures, scratch, decoded inputs, instance arrays and compacted sizes
//! (zeroed by their maker), a list's indirect arguments, and buffer objects'
//! uploaded copies, whose every byte of the object goes up before their
//! first use (`crate::shadow`'s `Shadow::uploaded_copy`). Other host copies
//! of title memory, which are read where nothing was written, stay committed
//! (the fed graphics heap's is placed over a heap of its own, new and
//! zeroed: `Host::uav_buffer_in_heap`).
//!
//! A piece may also be taken with no buffer in it ([`Tiles`]): the memory that tiles of a
//! reserved buffer are mapped to, ray tracing's structure memory and positions' pool
//! (`crate::sparse`), whose takers write every byte before it is read too. Ray tracing's
//! never move and lie in small card heaps of their own ([`Kind::CardTilesFixed`],
//! [`FIXED_TILE_HEAP`]; the streamed geometry's in [`Kind::CardGeometryTiles`];
//! `CMAC_FIXED_TILE_HEAPS`).
//!
//! **Heaps go back.** A piece is taken from the fullest heap that has room for it, so
//! that pieces gather in few heaps and the others empty. A heap with every piece free is
//! released, but for one spare of each kind kept empty for the next buffers: made and let
//! go every frame, they would otherwise make and release a heap at the boundary, also
//! while the card's use is past the layer's target, where it stays on a small card. So
//! memory the reserved buffers give back is the card's again, but for one heap. While there is
//! room for them, two more of a kind stay (`CMAC_KEEP_EMPTY_HEAPS`, [`EMPTIES_WITH_ROOM`]): the
//! driver can take 200 ms to destroy one, and the frame waits for it. The heaps of the
//! streamed geometry's chunks all stay as they empty with `CMAC_GEOMETRY_MIX`, and go back
//! at a pace ([`pace_geometry`]). On a card
//! whose budget is under 10 GiB, while the card's use is at the target, that spare is
//! released too once it has been empty for five seconds. A heap's number stays its own
//! while it lives (pieces name it); a released one's number is taken by the next heap
//! made. Releasing is safe once every piece is free: a buffer's piece is given back when
//! the host destroys the buffer, and a [`Tiles`] only once no tile is mapped to it and no
//! submission may use it.
//!
//! **The lock.** `POOLS` protects the table of heaps and their free pieces.
//! The driver call that makes a heap is made with no lock held; the heap is
//! installed under the lock afterwards, its number looked for again there
//! ([`take`]). A heap is released after the lock is let go ([`put_back`]).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// A heap's size, and the largest buffer cut from one (larger ones are
/// committed, as before).
const HEAP: u64 = 128 << 20;
const MOST: u64 = 32 << 20;

/// The piece a buffer of `size` bytes takes (whole 64 KiB steps); `None`
/// where it is larger than [`MOST`] (the caller commits it).
fn piece_len(size: u64) -> Option<u64> {
    // 2026-12-17. An overflowing round-up must take the oversized
    // caller fallback even on a 32 MiB heap.
    let len = size.max(1).checked_next_multiple_of(STEP)?;
    (len <= MOST).then_some(len)
}
/// What a buffer is placed on (`D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT`).
const STEP: u64 = 64 << 10;

/// A heap's size for [`Kind::CardTilesFixed`]. Its chunks are ray tracing's structures'
/// single tiles (`crate::rt` `BLOCK_CHUNK`, 64 KiB) and the positions' pool's 1 MiB, let
/// go in no order and never moved, so a heap goes back only once its last chunk does.
/// Among the frame's buffers in the card's [`HEAP`]s they kept those from emptying; in 4
/// MiB heaps of their own a 6 GB card held 39 heaps with 15-38 MB free, about 90 MB back
/// to the texture streamer, the frame rate unchanged (#5692's figures). No texture or
/// budget is lowered: only where those chunks lie.
pub(crate) const FIXED_TILE_HEAP: u64 = 4 << 20;

/// `CMAC_FIXED_TILE_HEAPS`: whether [`tiles`] puts ray tracing's fixed chunks in heaps of
/// [`FIXED_TILE_HEAP`].
fn fixed_tile_heaps_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_FIXED_TILE_HEAPS", "ray tracing's fixed tiles in small card heaps of their own")
}

/// Whether the streamed geometry's chunks and heaps are sized for a card with little
/// room: by the budget the system gives, by the card's own memory where it gives none.
/// Asked once, with the chunk's size (`crate::pieces::geometry_sizing`).
///
/// 2026-12-25: up to a budget of 12 GiB, 10 before. A player's 12 GB card has
/// a budget of 10.3 GB; its streamed geometry grew from 1.05 to 2.35 GB in 40
/// minutes, in chunks of 4 MiB, each held whole by the last piece in it.
pub(crate) fn geometry_tight(dedicated: u64) -> bool {
    if crate::cardmem::figures().is_some() {
        crate::cardmem::budget_under(12 << 30)
    } else {
        dedicated != 0 && dedicated < 13 << 30
    }
}

/// A heap's size for [`Kind::CardGeometryTiles`]: four chunks where the card has little
/// room, eight elsewhere (8 MiB of 2 MiB chunks, 32 MiB of 4 MiB ones).
///
/// `near` the budget one chunk, so that each heap goes back with its chunk; the larger
/// ones made before are filled first and go as they empty.
fn geometry_heap_size(chunk: u64, tight: bool, near: bool) -> u64 {
    chunk
        * match (near, tight) {
            (true, _) => 1,
            (false, true) => 4,
            (false, false) => 8,
        }
}

/// Where a buffer's memory is and how it is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Kind {
    /// The card's memory; shaders may write it.
    Card = 0,
    /// Upload memory, mapped for writing.
    Upload = 1,
    /// Read-back memory.
    ReadBack = 2,
    /// System memory the CPU maps (write-back) and shaders read and write
    /// (`Host::shared_buffer`'s).
    Shared = 3,
    /// The card's memory for [`Tiles`] of chunks that never move: ray tracing's
    /// structures and positions' pool (`crate::sparse`), in heaps of [`FIXED_TILE_HEAP`]
    /// apart from the buffers a frame makes. Chosen by [`tiles`] only; callers ask for
    /// [`Kind::Card`].
    CardTilesFixed = 4,
    /// The card's memory for the streamed geometry's chunks (`crate::pieces`), which live
    /// as long as their pieces: in the frame's buffer heaps one chunk kept 128 MiB from
    /// going back. In heaps of [`geometry_heap_size`]. Chosen by [`tiles`] only
    /// (`CMAC_GEOMETRY_HEAPS`); callers ask for [`Kind::Card`].
    CardGeometryTiles = 5,
    /// The card's memory, mapped for the CPU to write (`GPU_UPLOAD`; only
    /// where the host has such heaps): buffer objects written in place
    /// (`crate::shadow` `objdirect`, 2026-12-22).
    CardMapped = 6,
}

/// How many [`Kind`]s there are.
const KINDS: usize = 7;

/// A heap's size for [`Kind::CardMapped`].
const MAPPED_HEAP: u64 = 32 << 20;

/// The size of a new heap of `kind`.
fn heap_size_of(kind: Kind) -> u64 {
    match kind {
        Kind::CardTilesFixed => FIXED_TILE_HEAP,
        Kind::CardGeometryTiles => {
            let (chunk, tight) = crate::pieces::geometry_sizing();
            // ([`HEAP`] more: so much may be made ahead and at once.)
            geometry_heap_size(chunk, tight, crate::cardmem::near_target(HEAP))
        }
        Kind::CardMapped => MAPPED_HEAP,
        _ => HEAP,
    }
}

// 2026-12-17. A7, inspired by DarlingLucia v2.4.9's small-board sizing.
// Only change the granularity of ordinary placed buffers on known NVIDIA
// adapters below 9 GiB. Keep fixed RT slabs, host pools, budgets and all
// texture decisions separate. Query the actual D3D12 device once without
// re-entering host initialization or holding the heap lock.
const SMALL_CARD_HEAP: u64 = 32 << 20;

fn small_board(vendor: u32, dedicated: u64) -> bool {
    vendor == 0x10de && (1..(9 << 30)).contains(&dedicated)
}

fn small_card_heaps(device: &ID3D12Device) -> bool {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter3, IDXGIFactory4};
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        if !std::env::var("CMAC_TRIAL_SMALL_HEAPS").is_ok_and(|s| s == "1") {
            return false;
        }
        // SAFETY: query only the adapter the live device was created on.
        let desc = unsafe {
            CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
                .and_then(|factory| factory.EnumAdapterByLuid::<IDXGIAdapter3>(device.GetAdapterLuid()))
                .and_then(|adapter| adapter.GetDesc1())
        };
        let on = desc.is_ok_and(|d| small_board(d.VendorId, crate::hwinfo::dedicated(d.DedicatedVideoMemory as u64)));
        tracing::info!(active = on, "NVIDIA 32 MiB placed buffer heap trial");
        on
    })
}

fn placement_size(kind: Kind, len: u64, small: bool) -> Option<u64> {
    let size = if small && kind == Kind::Card { SMALL_CARD_HEAP } else { heap_size_of(kind) };
    (len != 0 && len.is_multiple_of(STEP) && len <= size.min(MOST)).then_some(size)
}

impl Kind {
    /// Where its heaps lie, for `crate::hostmem`.
    fn place(self) -> crate::hostmem::Place {
        if self.on_card() { crate::hostmem::Place::Card } else { crate::hostmem::Place::Pc }
    }

    /// Whether its heaps are in the card's own memory.
    fn on_card(self) -> bool {
        matches!(self, Kind::Card | Kind::CardTilesFixed | Kind::CardGeometryTiles | Kind::CardMapped)
    }

    /// The kind of a pool's index (`POOLS`), for [`release`] (2026-12-11).
    fn of_index(kind: usize) -> Kind {
        match kind {
            0 => Kind::Card,
            1 => Kind::Upload,
            2 => Kind::ReadBack,
            3 => Kind::Shared,
            4 => Kind::CardTilesFixed,
            5 => Kind::CardGeometryTiles,
            _ => Kind::CardMapped,
        }
    }
}

struct Heap<T = ID3D12Heap> {
    heap: T,
    /// Its size.
    size: u64,
    free: Free,
    /// When a card heap was left with every piece free, cleared when a piece is taken
    /// from it again.
    empty_since: Option<u64>,
}

impl<T> Heap<T> {
    fn empty(&self) -> bool {
        // Against its own size: the fixed tiles' heaps are smaller.
        self.free.empty(self.size)
    }
}

/// A heap's free pieces, apart from the heap (no device needed to test them).
struct Free {
    /// Offset to length, none touching another.
    pieces: BTreeMap<u64, u64>,
    /// Their bytes.
    bytes: u64,
}

impl Free {
    /// A new heap of `size` bytes whose first piece, `len` bytes at 0, is taken.
    fn first_taken(size: u64, len: u64) -> Free {
        let mut pieces = BTreeMap::new();
        if size > len {
            pieces.insert(len, size - len);
        }
        Free {
            pieces,
            bytes: size - len,
        }
    }

    /// The first free piece at least `len` long: its offset and length.
    fn fit(&self, len: u64) -> Option<(u64, u64)> {
        self.pieces
            .iter()
            .find(|&(_, &n)| n >= len)
            .map(|(&at, &n)| (at, n))
    }

    /// `len` bytes taken from the front of the free piece of `n` at `at` ([`Free::fit`]'s).
    fn take(&mut self, at: u64, n: u64, len: u64) {
        self.pieces.remove(&at);
        if n > len {
            self.pieces.insert(at + len, n - len);
        }
        self.bytes -= len;
    }

    /// A piece free again: joined with the free pieces beside it.
    fn give_back(&mut self, at: u64, mut len: u64) {
        self.bytes += len;
        if let Some(after) = self.pieces.remove(&(at + len)) {
            len += after;
        }
        if let Some((&before, n)) = self.pieces.range_mut(..at).next_back()
            && before + *n == at
        {
            *n += len;
        } else {
            self.pieces.insert(at, len);
        }
    }

    /// Every piece of a heap of `size` bytes is free.
    fn empty(&self, size: u64) -> bool {
        self.bytes == size
    }
}

/// Give memory pressure time to ease before another 128 MiB allocation: this
/// long after the first refusal, twice as long after each one more, up to
/// [`HEAP_RETRY_MOST`].
const HEAP_RETRY_DELAY: Duration = Duration::from_secs(1);
const HEAP_RETRY_MOST: Duration = Duration::from_secs(8);

enum HeapCreation {
    Ready(u64),
    /// Until when, and how long that pause is.
    Cooling(u64, Instant, Duration),
    /// After a pause this long.
    Retrying(u64, Duration),
    Refused,
}

#[derive(Debug, PartialEq, Eq)]
enum CreationNotice {
    OutOfMemory,
    Refused,
}

impl HeapCreation {
    /// Open one retry after the cooldown. The caller holds the pool lock.
    fn begin(&mut self, now: impl FnOnce() -> Instant) -> Option<u64> {
        match *self {
            Self::Ready(epoch) => Some(epoch),
            Self::Cooling(epoch, until, pause) if now() >= until => {
                *self = Self::Retrying(epoch, pause);
                Some(epoch)
            }
            _ => None,
        }
    }

    fn failed(
        &mut self,
        attempt: u64,
        error: Option<HRESULT>,
        now: impl FnOnce() -> Instant,
    ) -> Option<CreationNotice> {
        if matches!(self, Self::Refused) {
            return None;
        }
        // (Any of the system's codes for want of memory: with two of them the
        // kind made no heap again until the next start.)
        if !error.is_some_and(crate::cardmem::commit::no_memory) {
            *self = Self::Refused;
            return Some(CreationNotice::Refused);
        }
        let (notice, pause) = match *self {
            Self::Ready(epoch) if epoch == attempt => (Some(CreationNotice::OutOfMemory), HEAP_RETRY_DELAY),
            Self::Retrying(epoch, pause) if epoch == attempt => (None, (pause * 2).min(HEAP_RETRY_MOST)),
            _ => return None,
        };
        // A new epoch leaves outstanding allocations unable to move the
        // deadline or reopen creation, whichever order they finish in.
        *self = Self::Cooling(attempt.wrapping_add(1), now() + pause, pause);
        notice
    }

    fn succeeded(&mut self, attempt: u64) -> bool {
        if matches!(*self, Self::Retrying(epoch, _) if epoch == attempt) {
            *self = Self::Ready(attempt);
            true
        } else {
            false
        }
    }
}

struct Pool<T = ID3D12Heap> {
    /// By number; `None`: released, the number free for the next heap made.
    heaps: Vec<Option<Heap<T>>>,
    creation: HeapCreation,
}
// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Pool {}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
enum HeapRequest<T> {
    Existing(T, usize, u64),
    Grow(u64),
}

/// The fullest heap with a free piece of `len`, the first of equals: its number, the
/// piece's offset and length. Once one fits, a heap with as many free bytes or more is
/// not searched.
///
/// An empty heap comes last whatever its size: the streamed geometry's are of two sizes,
/// and a small empty one has fewer free bytes than a large one in use.
fn fullest_fit<T>(heaps: &[Option<Heap<T>>], len: u64) -> Option<(usize, u64, u64)> {
    let mut best = None;
    let mut least_free = (true, u64::MAX);
    for (i, heap) in heaps.iter().enumerate() {
        let Some(h) = heap else { continue };
        let free = (h.empty(), h.free.bytes);
        if best.is_some() && free >= least_free {
            continue;
        }
        if let Some((at, n)) = h.free.fit(len) {
            best = Some((i, at, n));
            least_free = free;
            if least_free == (false, len) {
                break;
            }
        }
    }
    best
}

impl<T: Clone> Pool<T> {
    /// Take an existing fit before consulting the growth cooldown.
    fn request(&mut self, len: u64, now: impl FnOnce() -> Instant) -> Option<HeapRequest<T>> {
        if let Some((i, at, n)) = fullest_fit(&self.heaps, len)
            && let Some(h) = self.heaps[i].as_mut()
        {
            h.free.take(at, n, len);
            // In use again: not an idle spare. 2026-12-11 (round 3 upstream sync):
            // upstream #4620 (cjt42554-crypto, f6c29944) moved this search out of `take`
            // into `Pool::request`; this tree's mark moved with it.
            h.empty_since = None;
            return Some(HeapRequest::Existing(h.heap.clone(), i, at));
        }
        self.creation.begin(now).map(HeapRequest::Grow)
    }
}

// One pool more for the fixed tiles' heaps.
static POOLS: Mutex<[Pool; KINDS]> = Mutex::new(
    [const { Pool { heaps: Vec::new(), creation: HeapCreation::Ready(0) } }; KINDS],
);

#[cfg(test)]
pub(crate) static CARD_POOL_TEST_LOCK: Mutex<()> = Mutex::new(());

/// Buffers placed, buffers given back, buffers that refused their piece, heaps released.
static COUNT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn pools() -> std::sync::MutexGuard<'static, [Pool; KINDS]> {
    POOLS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A piece of `len` bytes of a heap of `kind`: the heap, its number and the
/// offset. Taken from the fullest heap with a free piece that long (module
/// comment, "Heaps go back"), first fit within it; a heap is made when none
/// has room.
///
/// `POOLS` protects the table only: the heap is made with no lock held, so
/// that a creation (a driver call of 128 MiB) never holds up the buffers the
/// host gives back ([`put_back`]) or another take that finds room. The made
/// heap is then installed under the lock, in a free number looked for again
/// (one may have been released meanwhile), with its first piece cut from it.
/// A heap is in `POOLS` only once installed, so nothing cuts from it or
/// releases it before. Two takes short of room at once can make a heap each.
/// Out of memory pauses growth of that kind and admits one retry at a time.
#[track_caller]
fn take(device: &ID3D12Device, kind: Kind, len: u64) -> Option<(ID3D12Heap, usize, u64)> {
    // 2026-12-17. Reject an unplaceable piece before reserving a retry
    // or cutting from a pool. The caller retains its committed fallback.
    let size = placement_size(kind, len, kind == Kind::Card && small_card_heaps(device))?;
    let attempt = match pools()[kind as usize].request(len, Instant::now)? {
        HeapRequest::Existing(heap, number, at) => return Some((heap, number, at)),
        HeapRequest::Grow(attempt) => attempt,
    };
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: size,
        Properties: match kind {
            Kind::Card | Kind::CardTilesFixed | Kind::CardGeometryTiles => {
                D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() }
            }
            Kind::CardMapped => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_GPU_UPLOAD, ..Default::default() },
            Kind::Upload => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
            Kind::ReadBack => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            Kind::Shared => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    let made = crate::cardmem::commit::again("a heap of placed buffers", size, || {
        let _making = crate::releases::making();
        unsafe { device.CreateHeap(&desc, &mut heap) }
    });
    let Some(heap) = made.as_ref().ok().and(heap) else {
        let error = made.err().map(|err| err.code());
        let notice = pools()[kind as usize].creation.failed(attempt, error, Instant::now);
        match notice {
            Some(CreationNotice::OutOfMemory) => tracing::warn!(
                kind = kind as usize,
                cooldown = ?HEAP_RETRY_DELAY,
                "out of memory creating a heap for placed buffers; pausing heap creation of this kind"
            ),
            Some(CreationNotice::Refused) => tracing::warn!(
                kind = kind as usize,
                ?error,
                "no heap for placed buffers; disabling heap creation of this kind"
            ),
            None => (),
        }
        return None;
    };
    crate::made::at("heap of placed buffers", size);
    // (Counted only: order 66 C3's arena pool line, 2026-12-28.)
    MADE_BY_KIND[kind as usize].fetch_add(1, Ordering::Relaxed);
    crate::hostmem::heap_of_pieces(kind.place(), size);
    crate::residency::set_heap(
        device,
        &heap,
        if kind.on_card() { crate::residency::Priority::Critical } else { crate::residency::Priority::Low },
    );
    crate::host::name(&heap, || "a heap of placed buffers".into());
    let made = Heap {
        heap: heap.clone(),
        size,
        free: Free::first_taken(size, len),
        empty_since: None,
    };
    let mut pools = pools();
    let pool = &mut pools[kind as usize];
    let number = match pool.heaps.iter().position(Option::is_none) {
        Some(i) => {
            pool.heaps[i] = Some(made);
            i
        }
        None => {
            pool.heaps.push(Some(made));
            pool.heaps.len() - 1
        }
    };
    let recovered = pool.creation.succeeded(attempt);
    drop(pools);
    if recovered {
        tracing::info!(kind = kind as usize, "heap creation for placed buffers resumed");
    }
    Some((heap, number, 0))
}

/// Gives a placed buffer's piece back ([`put_back`]), counted.
fn give(kind: usize, heap: usize, at: u64, len: u64) {
    put_back(kind, heap, at, len);
    COUNT[1].fetch_add(1, Ordering::Relaxed);
}

/// A piece free again: joined with the free pieces beside it. A heap it
/// leaves empty is released unless it is its kind's spare (module comment,
/// "Heaps go back"). (The card-mapped kind keeps more than one with the AMD
/// arena pool on, `CMAC_AMD_TEXEV_ARENA_POOL`, order 66 C3, 2026-12-28: asked
/// before the lock; one, as before, off and on every other card.)
fn put_back(kind: usize, heap: usize, at: u64, len: u64) {
    let keep = crate::amd_speed::texture_upload::empty_heaps_kept(kind == Kind::CardMapped as usize);
    let released = {
        let mut pools = pools();
        let pool = &mut pools[kind];
        let Some(Some(h)) = pool.heaps.get_mut(heap) else { return };
        h.free.give_back(at, len);
        // Left empty: since when, for the release of those nothing takes again.
        if h.empty() {
            h.empty_since = Some(crate::host::now_ms());
        }
        spare_to_release(&pool.heaps, heap, keep.max(empties_kept(kind))).and_then(|i| pool.heaps[i].take())
    };
    release(kind, released);
}

/// Whether a buffer of `size` bytes can be a piece of a heap of `kind` (not
/// larger than the largest piece, nor than the kind's heap): else
/// [`buffer`] gives `None` at once and the caller commits one. For the AMD
/// arena pool's test that its 32 MiB arenas are placeable (order 66 C3).
#[cfg(test)]
pub(crate) fn fits_a_piece(kind: Kind, size: u64) -> bool {
    piece_len(size).is_some_and(|len| placement_size(kind, len, false).is_some())
}

/// Heaps made by kind since the start (`crate::amd_speed::texture_upload`'s
/// arena pool line: how many 32 MiB card-mapped heaps were made, each a
/// zeroed allocation; order 66 C3, 2026-12-28). Counted only, nothing reads
/// it to decide.
static MADE_BY_KIND: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// [`MADE_BY_KIND`] of `kind`.
pub(crate) fn made_of(kind: Kind) -> u64 {
    MADE_BY_KIND[kind as usize].load(Ordering::Relaxed)
}

/// The heap to release after a piece of heap `heap` came back: none while that one has
/// pieces or while at most `kept` are empty (one: the kind's spare), else it, or the
/// largest other empty one where that is larger (the streamed geometry's heaps are of
/// two sizes: the small spare stays; 2026-12-25, after Darner 2985d174's
/// `sweep_pick_bytes`). (The card-mapped kind keeps two with the AMD arena pool on,
/// order 66 C3, 2026-12-28: [`put_back`] passes the larger of that and [`empties_kept`].)
fn spare_to_release<T>(heaps: &[Option<Heap<T>>], heap: usize, kept: usize) -> Option<usize> {
    let size = heaps[heap].as_ref().filter(|h| h.empty())?.size;
    if heaps.iter().flatten().filter(|h| h.empty()).count() <= kept {
        return None;
    }
    let other = heaps
        .iter()
        .enumerate()
        .filter_map(|(i, h)| h.as_ref().filter(|h| i != heap && h.empty()).map(|h| (h.size, i)))
        .max()?;
    Some(if other.0 > size { other.1 } else { heap })
}

/// The empty heaps of a kind that stay while there is room for them (`CMAC_KEEP_EMPTY_HEAPS`):
/// its spare and two more.
///
/// 2026-12-28, from a player's session (16 GB card, 5 GB of it free): a frame of 70 to 255 ms
/// every half minute, and in most of them one heap of 128 MiB let go for nearly as long.
/// `crate::nextheap` made a heap ahead, the title's next burst took and emptied it, and with two
/// empty one was destroyed, to be made again for the next burst. The release thread keeps the
/// call off the frame's threads, but not the driver's lock, which they need too.
const EMPTIES_WITH_ROOM: usize = 3;

/// By kind: whether there is room to keep more than one empty heap now. Said by the worker of
/// `crate::nextheap` twenty times a second ([`room_to_keep`]), so that [`put_back`] asks nobody
/// for figures under the table's lock. Without that worker it stays false: one spare, as before.
static ROOM_TO_KEEP: [AtomicBool; KINDS] = [const { AtomicBool::new(false) }; KINDS];

/// The empty heaps of a kind that stay for a moment without that room: its spare and one more,
/// which goes once nothing took it for five seconds ([`room_to_keep`]).
///
/// 2026-12-29, from the end of a player's mission (16 GB card, 13.1 of 14.6 GB in use): a heap was
/// let go the moment it was empty and made again at once, 323 times in four minutes, at 140 to
/// 190 ms of the driver's lock each.
const EMPTIES_LINGERING: usize = 2;

/// By kind: the worker of `crate::nextheap` looks after its idle empty heaps.
static LINGER: [AtomicBool; KINDS] = [const { AtomicBool::new(false) }; KINDS];

/// How many empty heaps of a kind stay now.
fn empties_kept(kind: usize) -> usize {
    empties_kept_for(kind, ROOM_TO_KEEP[kind].load(Ordering::Relaxed), LINGER[kind].load(Ordering::Relaxed))
}

/// [`empties_kept`] with what the worker said of the kind given. Every one of the streamed
/// geometry's, once the worker looks after them: they go at its pace ([`pace_geometry`]).
fn empties_kept_for(kind: usize, room: bool, linger: bool) -> usize {
    if room {
        EMPTIES_WITH_ROOM
    } else if linger && kind == Kind::CardGeometryTiles as usize {
        usize::MAX
    } else if linger {
        EMPTIES_LINGERING
    } else {
        1
    }
}

/// Between two idle empty heaps of one kind released within the budget: each can hold a frame up
/// for 200 ms.
const IDLE_RELEASE_GAP_MS: u64 = 30_000;

/// When the last one of each kind went ([`crate::host::now_ms`]; 0: none yet).
static IDLE_RELEASED_AT: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// Whether another idle one may go at `now`, the last having gone at `last`.
pub(crate) fn idle_gap_over(last: u64, now: u64) -> bool {
    last == 0 || now.saturating_sub(last) >= IDLE_RELEASE_GAP_MS
}

fn idle_release_due(kind: Kind, now: u64) -> bool {
    !keep_empties_on() || idle_gap_over(IDLE_RELEASED_AT[kind as usize].load(Ordering::Relaxed), now)
}

/// An idle empty heap taken out of its pool, released, and the moment noted; whether there was one.
fn release_idle(kind: Kind, released: Option<Heap>, now: u64) -> bool {
    let was = released.is_some();
    if was {
        IDLE_RELEASED_AT[kind as usize].store(now.max(1), Ordering::Relaxed);
    }
    release(kind as usize, released);
    was
}

/// `CMAC_KEEP_EMPTY_HEAPS` (on; `0`: one empty heap of each kind stays, the others are released
/// at once, as before; and the fed heap's idle upload buffers go after three seconds,
/// `crate::heapfeed::keep`).
///
/// On an AMD card off unless typed (2026-12-28, the in-dev-2.2.5 merge: the AMD memory system
/// stays as it was, [`crate::hwinfo::on_unless_amd`]): one empty heap of each kind (two
/// card-mapped ones with the AMD arena pool), `crate::nextheap` and `crate::heapfeed::keep` as
/// before. Said in the black box as `speed.CMAC_KEEP_EMPTY_HEAPS`. NVIDIA and other cards as
/// upstream.
pub(crate) fn keep_empties_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::hwinfo::on_unless_amd("CMAC_KEEP_EMPTY_HEAPS");
        crate::blackbox::note_speed_switch("CMAC_KEEP_EMPTY_HEAPS", on);
        on
    })
}

/// Whether `kind`'s further empty heaps are worth keeping: those of the buffers a frame makes and
/// lets go. The tiles' heaps are smaller, and their chunks stay for long.
fn keeps_empties(kind: Kind) -> bool {
    matches!(kind, Kind::Card | Kind::Upload | Kind::ReadBack | Kind::Shared | Kind::CardMapped)
}

/// Says whether there is `room` for more empty heaps of `kind` than its spare. Where there is
/// none any more, one of those kept is released once it has been empty for five seconds, and that
/// is said: called again at each look, the rest goes one by one, [`IDLE_RELEASE_GAP_MS`] apart.
pub(crate) fn room_to_keep(kind: Kind, room: bool) -> bool {
    if !keeps_empties(kind) || !keep_empties_on() {
        return false;
    }
    ROOM_TO_KEEP[kind as usize].store(room, Ordering::Relaxed);
    LINGER[kind as usize].store(true, Ordering::Relaxed);
    let now = crate::host::now_ms();
    if room || !idle_release_due(kind, now) {
        return false;
    }
    let released = {
        let mut pools = pools();
        let heaps = &mut pools[kind as usize].heaps;
        extra_empty(heaps, now).and_then(|i| heaps[i].take())
    };
    release_idle(kind, released, now)
}

/// The largest empty heap nothing took for five seconds, where more than one is empty.
fn extra_empty<T>(heaps: &[Option<Heap<T>>], now: u64) -> Option<usize> {
    let empty = || heaps.iter().enumerate().filter_map(|(i, h)| h.as_ref().filter(|h| h.empty()).map(|h| (h, i)));
    if empty().count() < 2 {
        return None;
    }
    empty().filter(|(h, _)| spare_idle(h.empty_since, now)).map(|(h, i)| (h.size, i)).max().map(|(_, i)| i)
}

/// The pace of [`pace_geometry`]: so many bytes (a heap of eight 4 MiB chunks) each
/// [`IDLE_RELEASE_GAP_MS`], and each [`GEOMETRY_GAP_SHORT_MS`] where the card is short of room
/// ([`Wanted::Soon`]). By bytes, as a heap made near the target is a single chunk
/// ([`geometry_heap_size`]): one of those a gap would hold memory back where it is wanted.
const GEOMETRY_PACE: u64 = 32 << 20;
const GEOMETRY_GAP_SHORT_MS: u64 = 2_000;

/// The bytes of the last heap that went at that pace (its moment: [`IDLE_RELEASED_AT`]).
static GEOMETRY_WENT: AtomicU64 = AtomicU64::new(0);

/// How much the card wants the empty heaps of [`pace_geometry`] back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wanted {
    /// It has room.
    No,
    /// The kept mip textures give way too (`crate::cardmem::Figures::past_kept`).
    Soon,
    /// Over the budget, where the trimmer lets every idle heap of the other kinds go
    /// (`crate::cardmem::trim::over`).
    Now,
}

/// [`Wanted`] with the card's last figures (none: as with room) and what the trimmer says.
fn wanted(card: Option<crate::cardmem::Figures>, over: bool) -> Wanted {
    if over {
        Wanted::Now
    } else if crate::cardmem::pressure_figures(card).is_some_and(|f| f.past_kept() > 0) {
        Wanted::Soon
    } else {
        Wanted::No
    }
}

/// The streamed geometry's empty heaps while its first buffers are whole and the later ones
/// mapped by chunk (`crate::sparse::geometry_mix`), at each look of `crate::nextheap`'s worker:
/// the largest that nothing took for five seconds is released once its turn has come, but for
/// the kind's spare; over the budget one at each look, the spare too. Whether one was. `card`:
/// the card's figures as last looked at.
///
/// A busy part of the title leaves a dozen of them empty at once. They went as they emptied, one
/// driver call after the other, and were made again for the next busy part, on the thread that
/// asks. From the first look here on none goes in [`put_back`] ([`empties_kept`]); an allocation
/// the system refuses takes them all ([`release_empty_geometry_heaps`]).
///
/// Without the mix (every AMD card, every one under 14 GiB) or with `CMAC_KEEP_EMPTY_HEAPS=0`
/// nothing is done here, and without the worker it is never asked: they go as before then.
pub(crate) fn pace_geometry(card: Option<crate::cardmem::Figures>) -> bool {
    const KIND: Kind = Kind::CardGeometryTiles;
    if !crate::sparse::geometry_mix() || !keep_empties_on() {
        return false;
    }
    if !LINGER[KIND as usize].swap(true, Ordering::Relaxed) {
        tracing::info!(
            mb = GEOMETRY_PACE >> 20,
            every_ms = IDLE_RELEASE_GAP_MS,
            short_of_room_ms = GEOMETRY_GAP_SHORT_MS,
            "streamed geometry: the empty heaps of its chunks go back to the card at a pace, not as they empty \
             (CMAC_GEOMETRY_MIX)"
        );
    }
    let wanted = wanted(card, crate::cardmem::trim::over());
    let now = crate::host::now_ms();
    let went = (IDLE_RELEASED_AT[KIND as usize].load(Ordering::Relaxed), GEOMETRY_WENT.load(Ordering::Relaxed));
    let released = {
        let mut pools = pools();
        let heaps = &mut pools[KIND as usize].heaps;
        paced_out(heaps, went, now, wanted).and_then(|i| heaps[i].take())
    };
    if let Some(h) = &released {
        GEOMETRY_WENT.store(h.size, Ordering::Relaxed);
    }
    release_idle(KIND, released, now)
}

/// The heap [`pace_geometry`] releases at `now`, the last having gone at `went.0` (0: none yet)
/// with `went.1` bytes. Never one with a piece taken ([`Heap::empty`]): a piece is back only once
/// no submission may use it ([`Tiles`]).
fn paced_out<T>(heaps: &[Option<Heap<T>>], went: (u64, u64), now: u64, wanted: Wanted) -> Option<usize> {
    let (at, bytes) = went;
    let gap = match wanted {
        Wanted::No => IDLE_RELEASE_GAP_MS,
        Wanted::Soon => GEOMETRY_GAP_SHORT_MS,
        // As the other kinds' idle ones ([`release_idle_empty_card_heaps`]).
        Wanted::Now => {
            return heaps.iter().position(|h| h.as_ref().is_some_and(|h| h.empty() && spare_idle(h.empty_since, now)));
        }
    };
    if at != 0 && now.saturating_sub(at) < gap * bytes / GEOMETRY_PACE {
        return None;
    }
    extra_empty(heaps, now)
}

/// A heap taken out of its pool, released: dropped outside the lock (the host's release
/// of the heap), and counted. By the release thread, with no creation under way
/// (`crate::releases`): 128 MiB let go here were let go on the thread that landed the
/// last buffer in it, or that submits.
fn release(kind: usize, released: Option<Heap>) {
    if let Some(h) = released {
        // The fixed tiles' heaps are the card's too, and each goes with its own size.
        crate::hostmem::heap_of_pieces_gone(Kind::of_index(kind).place(), h.size);
        COUNT[3].fetch_add(1, Ordering::Relaxed);
        crate::releases::release_named(h.heap, h.size, heap_name(Kind::of_index(kind)));
    }
}

/// What the log calls a heap of `kind` that took long to go (`crate::releases::Release`).
fn heap_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Card => "a heap of placed buffers: Card",
        Kind::Upload => "a heap of placed buffers: Upload",
        Kind::ReadBack => "a heap of placed buffers: ReadBack",
        Kind::Shared => "a heap of placed buffers: Shared",
        Kind::CardTilesFixed => "a heap of placed buffers: CardTilesFixed",
        Kind::CardGeometryTiles => "a heap of placed buffers: CardGeometryTiles",
        Kind::CardMapped => "a heap of placed buffers: CardMapped",
    }
}

/// How long a card heap stays empty before it is an idle spare: the buffers
/// made and let go every frame take it again well within this.
const SPARE_IDLE_MS: u64 = 5_000;

/// Whether a heap empty since `empty_since` is an idle spare at `now`.
fn spare_idle(empty_since: Option<u64>, now: u64) -> bool {
    empty_since.is_some_and(|since| now.saturating_sub(since) >= SPARE_IDLE_MS)
}

/// `CMAC_SPARE_TRIM`: whether [`trim_idle_card_spare`] releases the card's idle spare
/// heap. 2026-12-10.
fn spare_trim_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_SPARE_TRIM", "an idle spare heap of card buffers is released at the target")
}

/// On a card whose budget is under 10 GiB (`crate::cardmem::tight_budget`), while the
/// card's use is at or over the layer's target, a card heap that has stayed empty for
/// five seconds is released, once a second from the host's sweep. The pool's lock covers
/// the look and the release, so a buffer placed at the same time either takes the heap
/// (and clears its time) or looks for another. No texture or budget is lowered; the next
/// buffers that need it make a heap again.
pub(crate) fn trim_idle_card_spare() {
    if !spare_trim_on()
        || !crate::cardmem::tight_budget()
        || !crate::cardmem::figures().is_some_and(|f| f.used >= f.target())
    {
        return;
    }
    release_idle_empty(Kind::Card);
}

/// Every card heap that has stayed empty for five seconds released: the bytes. For the trimmer
/// over the budget (`crate::cardmem::trim`), where [`crate::nextheap`]'s worker looks after the
/// empty ones: one in use from frame to frame stays, as it would be made again at once. (With
/// `CMAC_GEOMETRY_MIX` that worker takes the streamed geometry's idle ones then, one a look,
/// [`pace_geometry`]: there can be a dozen, and those the release thread has no room for would be
/// destroyed here, on a thread below normal priority.)
pub(crate) fn release_idle_empty_card_heaps() -> u64 {
    let now = crate::host::now_ms();
    let mut out = Vec::new();
    {
        let mut pools = pools();
        for kind in [Kind::Card, Kind::CardTilesFixed] {
            let idle = pools[kind as usize]
                .heaps
                .iter_mut()
                .filter(|h| h.as_ref().is_some_and(|h| h.empty() && spare_idle(h.empty_since, now)));
            out.extend(idle.filter_map(Option::take).map(|h| (kind, h)));
        }
    }
    let mut bytes = 0;
    for (kind, h) in out {
        bytes += h.size;
        release_idle(kind, Some(h), now);
    }
    bytes
}

/// Every empty card heap but `keep` of each kind released at once: the bytes. (`keep` of one or
/// more: those that stay for the next burst while there is room too, [`empties_kept`].) The look
/// and the taking out are under the pools' lock, so a buffer placed at the same time has
/// its heap or finds another; an empty heap has no buffer left that a submission could
/// use (the piece comes back when the host destroys the buffer).
pub(crate) fn release_empty_card_heaps(keep: usize) -> u64 {
    let mut out = Vec::new();
    {
        let mut pools = pools();
        for kind in [Kind::Card, Kind::CardTilesFixed] {
            let stay = if keep == 0 { 0 } else { keep.max(empties_kept(kind as usize)) };
            let empty = pools[kind as usize].heaps.iter_mut().filter(|h| h.as_ref().is_some_and(Heap::empty));
            out.extend(empty.skip(stay).filter_map(Option::take).map(|h| (kind as usize, h)));
        }
    }
    let mut bytes = 0;
    for (kind, h) in out {
        bytes += h.size;
        release(kind, Some(h));
    }
    bytes
}

/// Every empty heap of the streamed geometry's chunks, held for [`pace_geometry`], released for
/// an allocation the system refused (`crate::cardmem::commit`, the one caller): the bytes. On
/// this thread, as the release thread may come to them only after the refused call is made
/// again. 0 without the mix.
pub(crate) fn release_empty_geometry_heaps() -> u64 {
    const KIND: Kind = Kind::CardGeometryTiles;
    if !crate::sparse::geometry_mix() {
        return 0;
    }
    let out = empties_out(&mut pools()[KIND as usize].heaps);
    let mut bytes = 0;
    for h in out {
        let size = h.size;
        bytes += size;
        crate::hostmem::heap_of_pieces_gone(KIND.place(), size);
        COUNT[3].fetch_add(1, Ordering::Relaxed);
        let timed = crate::releases::Release::begin();
        drop(h);
        timed.end(heap_name(KIND), size);
    }
    bytes
}

/// The empty heaps taken out of `heaps`.
fn empties_out<T>(heaps: &mut [Option<Heap<T>>]) -> Vec<Heap<T>> {
    let empty = heaps.iter_mut().filter(|h| h.as_ref().is_some_and(Heap::empty));
    empty.filter_map(Option::take).collect()
}

/// The piece a placed buffer lies in, given back when the host destroys the
/// buffer: private data of the buffer, a minimal COM object (its first
/// field the table of `IUnknown`'s three methods). Its bytes are counted in
/// `pool` (`crate::hostmem`) while it is taken.
#[repr(C)]
struct Piece {
    methods: &'static Methods,
    refs: AtomicU32,
    pool: crate::hostmem::Pool,
    kind: Kind,
    heap: usize,
    at: u64,
    len: u64,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods { query: Piece::query, add_ref: Piece::add_ref, release: Piece::release };

/// The key of a [`Piece`] in a buffer's private data.
const KEY: GUID = GUID::from_u128(0x8f3a_2c51_6d0b_4e7a_9c14_5b2e_71d8_a6f3);

impl Piece {
    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Piece`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Piece::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        unsafe { &*this.cast::<Piece>() }.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        let left = unsafe { &*this.cast::<Piece>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `buffer`.
            let piece = unsafe { Box::from_raw(this.cast::<Piece>()) };
            crate::hostmem::piece_back(piece.pool, piece.kind.place(), piece.len);
            give(piece.kind as usize, piece.heap, piece.at, piece.len);
        }
        left
    }
}

/// A buffer of `size` bytes of `kind` for `pool`, placed in a heap of ours,
/// starting in `state` with `flags`; `None` where it is too large for one
/// or no heap can be made (the caller makes a committed one, as before).
/// Its bytes are not zeroed.
#[track_caller]
pub(crate) fn buffer(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
) -> Option<ID3D12Resource> {
    buffer_with(device, kind, pool, size, state, flags, |buffer, owner| {
        // SAFETY: a plain call on a live buffer; the host takes a reference
        // of its own, and releases it when it destroys the buffer.
        unsafe { buffer.SetPrivateDataInterface(&KEY, owner) }
    })
}

/// [`buffer`] with the call that hangs the piece on the buffer given (testable). Before,
/// the piece was lost for the run.
#[track_caller]
fn buffer_with(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
    attach: impl FnOnce(&ID3D12Resource, &IUnknown) -> windows::core::Result<()>,
) -> Option<ID3D12Resource> {
    let len = piece_len(size)?;
    let (heap, number, at) = take(device, kind, len)?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a heap of ours and a piece of it nothing else lies in.
    let placed = {
        let _making = crate::releases::making();
        unsafe { device.CreatePlacedResource(&heap, at, &desc, state, None, &mut made) }
    };
    let Some(buffer) = placed.as_ref().ok().and(made) else {
        give(kind as usize, number, at, len);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = ?placed.err(),
                size,
                kind = kind as usize,
                "a buffer could not be placed in a heap of ours: committed instead (said once)"
            );
        });
        return None;
    };
    let piece = Box::into_raw(Box::new(Piece {
        methods: &METHODS,
        refs: AtomicU32::new(1),
        pool,
        kind,
        heap: number,
        at,
        len,
    }));
    // SAFETY: a COM object of ours, its first field its method table; the
    // `IUnknown` made here owns the reference it was made with.
    let unknown = unsafe { IUnknown::from_raw(piece.cast()) };
    // Counted before the piece can come back: `Piece::release` takes it off
    // both counts, also when the host refuses it below.
    crate::hostmem::piece(pool, kind.place(), len);
    COUNT[0].fetch_add(1, Ordering::Relaxed);
    if let Err(error) = attach(&buffer, &unknown) {
        // Nobody has seen this buffer. It goes first, then the last
        // reference to its piece, which gives the piece back: nothing else
        // is placed there while the buffer lives.
        drop(buffer);
        drop(unknown);
        COUNT[2].fetch_add(1, Ordering::Relaxed);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(%error, size, ?kind, "a placed buffer refused its heap piece: committed instead (said once)");
        });
        return None;
    }
    Some(buffer)
}

/// A piece of a heap of ours with no buffer placed in it: memory that tiles of a reserved
/// resource are mapped to (`crate::sparse`). Counted in its pool (`crate::hostmem`) while it is
/// held, and given back when it is dropped: its holder drops it only once no tile is mapped to
/// it and no submission that may use it is running, so a piece is never another buffer's while
/// the card may reach it through a mapping.
/// A piece that was one buffer's is another's only in a later submission: D3D12 needs no
/// aliasing barrier there ("the synchronization definition of ExecuteCommandLists is equivalent
/// to an aliasing barrier", `CreatePlacedResource`), and a buffer needs no initialization.
pub(crate) struct Tiles {
    heap: ID3D12Heap,
    number: usize,
    at: u64,
    len: u64,
    kind: Kind,
    pool: crate::hostmem::Pool,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Tiles {}
// SAFETY: as above.
unsafe impl Sync for Tiles {}

impl Tiles {
    /// The heap it lies in.
    pub(crate) fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }

    /// Its bytes.
    pub(crate) fn bytes(&self) -> u64 {
        self.len
    }

    /// Its offset in the heap, in bytes (on 64 KiB, a tile's size).
    pub(crate) fn at(&self) -> u64 {
        self.at
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        crate::hostmem::piece_back(self.pool, self.kind.place(), self.len);
        put_back(self.kind as usize, self.number, self.at, self.len);
    }
}

/// A piece of `len` bytes (whole 64 KiB tiles, at most the largest piece a buffer is cut from)
/// of a heap of `kind` for `pool`, with no buffer in it; `None` where it is larger or no heap
/// has room and none can be made.
pub(crate) fn tiles(device: &ID3D12Device, kind: Kind, pool: crate::hostmem::Pool, len: u64) -> Option<Tiles> {
    if len == 0 || !len.is_multiple_of(STEP) || len > MOST {
        return None;
    }
    // Ray tracing's fixed chunks in heaps of their own.
    let kind = if fixed_tile_heaps_on() { fixed_kind(kind, pool, len) } else { kind };
    // The streamed geometry's in heaps of their own too.
    let kind = if matches!(pool, crate::hostmem::Pool::Geometry) && crate::pieces::geometry_heaps_on() {
        geometry_kind(kind, pool, len, crate::pieces::geometry_sizing().0)
    } else {
        kind
    };
    let (heap, number, at) = take(device, kind, len)?;
    crate::hostmem::piece(pool, kind.place(), len);
    Some(Tiles { heap, number, at, len, kind, pool })
}

/// The kind a chunk of `len` bytes for `pool` asked of `kind` is taken from: the card's
/// chunks of ray tracing (the structures' and positions' pool's, `crate::sparse`, which
/// never move) go to heaps of their own of [`FIXED_TILE_HEAP`]; the rest as asked.
fn fixed_kind(kind: Kind, pool: crate::hostmem::Pool, len: u64) -> Kind {
    match kind {
        Kind::Card if matches!(pool, crate::hostmem::Pool::RayTracing) && len <= FIXED_TILE_HEAP => {
            Kind::CardTilesFixed
        }
        kind => kind,
    }
}

/// The kind a chunk of `len` bytes for `pool` asked of `kind` is taken from, for the
/// streamed geometry's chunks of `chunk` bytes: heaps of their own
/// ([`Kind::CardGeometryTiles`]); the rest as asked.
fn geometry_kind(kind: Kind, pool: crate::hostmem::Pool, len: u64, chunk: u64) -> Kind {
    match kind {
        Kind::Card if matches!(pool, crate::hostmem::Pool::Geometry) && len == chunk => Kind::CardGeometryTiles,
        kind => kind,
    }
}

/// The kind a ray tracing structure slab of `size` bytes is placed in;
/// `None`: a committed buffer. `own`: a slab with a single long-lived
/// occupant, committed even at exactly [`FIXED_TILE_HEAP`].
///
/// What: with `CMAC_RT_SLAB_HEAPS=1`, a shared slab of exactly [`FIXED_TILE_HEAP`] (4
/// MiB) goes to [`Kind::CardTilesFixed`], a 4 MiB heap of its own, instead of the card's
/// 128 MiB buffer heaps. Why: a long-lived slab among the frame's buffers keeps its 128
/// MiB heap from emptying and going back, as the fixed tiles did (see
/// [`FIXED_TILE_HEAP`]). Case: only structure slabs; a scratch buffer or other block of
/// the same size still asks for [`Kind::Card`]. Opt-in: unset or any other value keeps
/// the default (always [`Kind::Card`], as before); it does not depend on
/// `CMAC_FIXED_TILE_HEAPS`. Budgets are unchanged: the piece is charged to its pool by
/// [`buffer`] and given back when the host destroys the buffer, as for every placed
/// buffer. Callers must still opt in (`crate::rt`).
pub(crate) fn rt_slab_kind(size: u64, own: bool) -> Option<Kind> {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| rt_slab_heaps_value(std::env::var("CMAC_RT_SLAB_HEAPS").ok().as_deref()));
    slab_kind(size, own, on)
}

/// Whether a `CMAC_RT_SLAB_HEAPS` value turns the slab heaps on: only `1`
/// (opt-in; 2026-12-17, for [`rt_slab_kind`]).
fn rt_slab_heaps_value(raw: Option<&str>) -> bool {
    raw.is_some_and(|v| v.trim() == "1")
}

/// [`rt_slab_kind`] with its switch given (testable).
fn slab_kind(size: u64, own: bool, enabled: bool) -> Option<Kind> {
    if !enabled {
        Some(Kind::Card)
    } else if own {
        None
    } else if size == FIXED_TILE_HEAP {
        Some(fixed_kind(Kind::Card, crate::hostmem::Pool::RayTracing, size))
    } else {
        Some(Kind::Card)
    }
}

/// For the line of `crate::made`: buffers placed and given back since the
/// start, buffers that refused their piece, heaps held, heaps released since
/// the start.
pub(crate) fn counts() -> [u64; 5] {
    let heaps = pools().iter().map(|p| p.heaps.iter().flatten().count() as u64).sum();
    [
        COUNT[0].load(Ordering::Relaxed),
        COUNT[1].load(Ordering::Relaxed),
        COUNT[2].load(Ordering::Relaxed),
        heaps,
        COUNT[3].load(Ordering::Relaxed),
    ]
}

/// The heaps of buffers on the card that the CPU does not map, for `crate::residency::strayed`.
pub(crate) fn card_heaps_held() -> Vec<ID3D12Heap> {
    let kinds = [Kind::Card, Kind::CardTilesFixed, Kind::CardGeometryTiles];
    let pools = pools();
    kinds.iter().flat_map(|&kind| pools[kind as usize].heaps.iter().flatten().map(|h| h.heap.clone())).collect()
}

/// For `crate::card_pool`'s minute line: the heaps of `kind` held now, their
/// bytes, the bytes free in them, and the largest free run in one of them.
/// (Read only; 2026-12-22.)
pub(crate) fn kind_figures(kind: Kind) -> [u64; 4] {
    let pools = pools();
    let (mut heaps, mut bytes, mut free, mut largest) = (0, 0, 0, 0);
    for h in pools[kind as usize].heaps.iter().flatten() {
        heaps += 1;
        bytes += h.size;
        free += h.free.bytes;
        largest = largest.max(h.free.pieces.values().copied().max().unwrap_or(0));
    }
    [heaps, bytes, free, largest]
}

// ------------------------------------------------------------------------ The next heap
// of a kind made ahead. Only new functions: [`take`], [`put_back`] and [`release`] are
// called, not changed.

/// The piece that says a heap of `size` bytes has room left: a quarter of it
/// (32 MiB of a 128 MiB heap, the largest piece cut from one).
fn next_piece(size: u64) -> u64 {
    (size / 4).min(MOST)
}

impl<T> Pool<T> {
    /// Whether the kind's next heap is wanted ahead of the ask that would
    /// make it: it has heaps (a kind nothing uses gets none), none of them
    /// has a free piece of `piece` bytes left (the newest is three quarters
    /// used, and none is empty), and a heap may be made now (no pause after
    /// the host refused one).
    fn wants_next(&self, piece: u64) -> bool {
        // (The free bytes first: a heap with fewer than `piece` free has no such piece, and
        // its pieces need no walk. This runs twenty times a second under the table's lock.)
        matches!(self.creation, HeapCreation::Ready(_))
            && self.heaps.iter().flatten().next().is_some()
            && self.heaps.iter().flatten().all(|h| h.free.bytes < piece || h.free.fit(piece).is_none())
    }
}

/// What `crate::nextheap` reads of each kind at a look.
pub(crate) struct Room {
    pub(crate) kind: Kind,
    /// Its heaps are in the card's memory.
    pub(crate) on_card: bool,
    /// A new heap's size.
    pub(crate) size: u64,
    /// [`Pool::wants_next`].
    pub(crate) wanted: bool,
    /// It has a heap with every piece free.
    pub(crate) empty: bool,
}

pub(crate) fn rooms(device: &ID3D12Device) -> [Room; KINDS] {
    let small = small_card_heaps(device);
    // (Before the lock: the geometry's asks the card's figures, 2026-12-25.)
    let sizes: [u64; KINDS] = std::array::from_fn(|i| heap_size_of(Kind::of_index(i)));
    let pools = pools();
    std::array::from_fn(|i| {
        let kind = Kind::of_index(i);
        let size = if small && kind == Kind::Card { SMALL_CARD_HEAP } else { sizes[i] };
        Room {
            kind,
            on_card: kind.on_card(),
            size,
            wanted: pools[i].wants_next(next_piece(size)),
            empty: pools[i].heaps.iter().flatten().any(Heap::empty),
        }
    })
}

/// Makes `kind`'s next heap now, on the calling thread (the worker of
/// `crate::nextheap`), as [`take`] makes one for an ask that finds no room:
/// the piece that no heap has is taken, which makes a heap, and given back at
/// once, which leaves that heap empty: the kind's spare, which the next asks
/// find (module comment, "Heaps go back"; at most one empty heap of a kind is
/// kept, as before). False where none was made: a heap had the piece after
/// all, or the host refused.
pub(crate) fn make_next(device: &ID3D12Device, kind: Kind, size: u64) -> bool {
    let piece = next_piece(size);
    // (Counted by the heaps there are: another thread's making or release at the same moment
    // can make this count wrong by one, the heaps themselves never.)
    let heaps = || pools()[kind as usize].heaps.iter().flatten().count();
    let had = heaps();
    let Some((_, number, at)) = take(device, kind, piece) else { return false };
    put_back(kind as usize, number, at, piece);
    heaps() > had
}

/// Releases one heap of `kind` that has stayed empty for five seconds
/// ([`spare_idle`]: the buffers made and let go every frame take a spare
/// again well within that, so one in use every frame never goes), for
/// `crate::nextheap` while the card is at its target: [`trim_idle_card_spare`]
/// without its limit to cards under 10 GiB. The pool's lock
/// covers the look and the taking out, so an ask at the same time either
/// takes a piece of the heap first or looks for another. False with none, and
/// within [`IDLE_RELEASE_GAP_MS`] of the last.
pub(crate) fn release_idle_empty(kind: Kind) -> bool {
    let now = crate::host::now_ms();
    if !idle_release_due(kind, now) {
        return false;
    }
    let released = {
        let mut pools = pools();
        pools[kind as usize]
            .heaps
            .iter_mut()
            .find(|h| h.as_ref().is_some_and(|h| h.empty() && spare_idle(h.empty_since, now)))
            .and_then(Option::take)
    };
    // RELEASES: through [`release`], as every heap goes.
    release_idle(kind, released, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-17. Strict board boundary, host pools and fixed slabs,
    // alignment saturation and a full small heap's retry/reuse path.
    #[test]
    fn small_buffer_heaps_preserve_limits_and_fixed_allocations() {
        assert!(small_board(0x10de, 8 << 30));
        assert!(small_board(0x10de, (9 << 30) - 1));
        assert!(!small_board(0x10de, 9 << 30));
        assert!(!small_board(0x10de, 0));
        assert!(!small_board(0x1002, 8 << 30));
        assert_eq!(piece_len(u64::MAX), None);
        assert_eq!(placement_size(Kind::Card, MOST, false), Some(HEAP));
        assert_eq!(placement_size(Kind::Card, MOST, true), Some(SMALL_CARD_HEAP));
        for invalid in [0, STEP - 1, MOST + STEP, u64::MAX] {
            assert_eq!(placement_size(Kind::Card, invalid, true), None);
        }
        for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
            assert_eq!(placement_size(kind, STEP, true), Some(HEAP));
        }
        assert_eq!(placement_size(Kind::CardTilesFixed, FIXED_TILE_HEAP, true), Some(FIXED_TILE_HEAP));
        assert_eq!(placement_size(Kind::CardTilesFixed, FIXED_TILE_HEAP + STEP, true), None);
        let mut pool = Pool {
            heaps: vec![Some(Heap {
                heap: 18u8, size: SMALL_CARD_HEAP, free: Free::first_taken(SMALL_CARD_HEAP, MOST), empty_since: None,
            })],
            creation: HeapCreation::Ready(0),
        };
        let now = Instant::now();
        let Some(HeapRequest::Grow(epoch)) = pool.request(STEP, || now) else { panic!("expected growth") };
        assert_eq!(pool.creation.failed(epoch, OOM, || now), Some(CreationNotice::OutOfMemory));
        assert!(pool.request(STEP, || now).is_none());
        pool.heaps[0].as_mut().unwrap().free.give_back(0, MOST);
        assert!(matches!(pool.request(MOST, unexpected_clock), Some(HeapRequest::Existing(18, 0, 0))));
    }

    #[test]
    fn trim_requires_a_continuously_empty_spare() {
        assert!(!spare_idle(None, 20_000));
        assert!(!spare_idle(Some(1_000), 999));
        assert!(!spare_idle(Some(1_000), 1_000 + SPARE_IDLE_MS - 1));
        assert!(spare_idle(Some(1_000), 1_000 + SPARE_IDLE_MS));
        assert!(!spare_idle(Some(6_001), 6_001));
    }

    const OOM: Option<HRESULT> = Some(HRESULT(crate::object::E_OUTOFMEMORY));

    fn unexpected_clock() -> Instant {
        panic!("this creation state should not need the clock");
    }

    #[test]
    fn out_of_memory_allows_one_retry_per_cooldown_until_recovered() {
        let start = Instant::now();
        let mut creation = HeapCreation::Ready(0);
        let attempt = creation.begin(unexpected_clock).unwrap();
        assert_eq!(creation.begin(unexpected_clock), Some(attempt));
        assert_eq!(
            creation.failed(attempt, OOM, || start),
            Some(CreationNotice::OutOfMemory)
        );

        let due = start + HEAP_RETRY_DELAY;
        assert_eq!(creation.begin(|| due - Duration::from_millis(1)), None);
        let retry = creation.begin(|| due).unwrap();
        assert_eq!(creation.begin(unexpected_clock), None);

        let failed_at = due + HEAP_RETRY_DELAY;
        assert_eq!(creation.failed(retry, OOM, || failed_at), None);
        let next_due = failed_at + 2 * HEAP_RETRY_DELAY;
        assert_eq!(creation.begin(|| next_due - Duration::from_millis(1)), None);
        let retry = creation.begin(|| next_due).unwrap();
        assert_eq!(creation.begin(unexpected_clock), None);
        assert!(creation.succeeded(retry));

        let successful = creation.begin(unexpected_clock).unwrap();
        let attempt = creation.begin(unexpected_clock).unwrap();
        assert_eq!(successful, attempt);
        assert!(!creation.succeeded(successful));
        assert_eq!(
            creation.failed(attempt, OOM, || next_due),
            Some(CreationNotice::OutOfMemory)
        );
    }

    /// 2026-12-30: two of the system's three codes for want of memory ended a
    /// kind's heaps until the next start, and a refusal that went on was asked
    /// for again every second.
    #[test]
    fn every_code_for_memory_pauses_ever_longer_and_ends_nothing() {
        for code in [0x8007_000E_u32, 0x8007_0008, 0x8007_05AF] {
            let error = Some(HRESULT(code as i32));
            let mut now = Instant::now();
            let mut creation = HeapCreation::Ready(0);
            let mut attempt = creation.begin(unexpected_clock).unwrap();
            let mut pauses = Vec::new();
            for refusal in 0..8 {
                let said = creation.failed(attempt, error, || now);
                assert_eq!(said, (refusal == 0).then_some(CreationNotice::OutOfMemory), "said once");
                let from = now;
                attempt = loop {
                    now += Duration::from_millis(500);
                    if let Some(attempt) = creation.begin(|| now) {
                        break attempt;
                    }
                };
                pauses.push((now - from).as_secs());
            }
            assert_eq!(pauses, [1, 2, 4, 8, 8, 8, 8, 8], "code {code:#x}");
            // Room again: heaps as ever, and the next refusal begins with the first pause.
            assert!(creation.succeeded(attempt));
            let attempt = creation.begin(unexpected_clock).unwrap();
            assert_eq!(creation.failed(attempt, error, || now), Some(CreationNotice::OutOfMemory));
            assert!(creation.begin(|| now + HEAP_RETRY_DELAY).is_some());
        }
    }

    #[test]
    fn outstanding_creations_cannot_change_a_newer_retry_epoch() {
        let start = Instant::now();
        let mut creation = HeapCreation::Ready(0);
        let attempt = creation.begin(unexpected_clock).unwrap();
        let early_oom = creation.begin(unexpected_clock).unwrap();
        let early_ok = creation.begin(unexpected_clock).unwrap();
        let late_ok = creation.begin(unexpected_clock).unwrap();
        let late_oom = creation.begin(unexpected_clock).unwrap();
        let after_recovery_oom = creation.begin(unexpected_clock).unwrap();
        assert_eq!(
            creation.failed(attempt, OOM, || start),
            Some(CreationNotice::OutOfMemory)
        );
        assert_eq!(creation.failed(early_oom, OOM, unexpected_clock), None);
        assert!(!creation.succeeded(early_ok));

        let retry = creation.begin(|| start + HEAP_RETRY_DELAY).unwrap();
        assert!(!creation.succeeded(late_ok));
        assert_eq!(creation.failed(late_oom, OOM, unexpected_clock), None);
        assert_eq!(creation.begin(unexpected_clock), None);
        assert!(creation.succeeded(retry));
        assert_eq!(creation.failed(after_recovery_oom, OOM, unexpected_clock), None);
        assert_eq!(creation.begin(unexpected_clock), Some(retry));
    }

    #[test]
    fn a_freed_range_bypasses_growth_during_cooldown_and_retry() {
        let start = Instant::now();
        let mut pool = Pool {
            heaps: vec![Some(Heap { heap: 17u8, size: HEAP, free: Free::first_taken(HEAP, HEAP), empty_since: None })],
            creation: HeapCreation::Ready(0),
        };
        let growth = |pool: &mut Pool<u8>, now| match pool.request(STEP, || now) {
            Some(HeapRequest::Grow(epoch)) => epoch,
            _ => panic!("expected to begin a heap creation"),
        };
        let initial_oom = growth(&mut pool, start);
        let old_oom = growth(&mut pool, start);
        let old_success = growth(&mut pool, start);
        assert_eq!(pool.creation.failed(initial_oom, OOM, || start), Some(CreationNotice::OutOfMemory));

        let first_due = start + HEAP_RETRY_DELAY;
        let failed_retry = growth(&mut pool, first_due);
        assert_eq!(pool.creation.failed(failed_retry, OOM, || first_due), None);
        assert_eq!(pool.creation.failed(old_oom, OOM, unexpected_clock), None);

        let reuse = |pool: &mut Pool<u8>| {
            pool.heaps[0].as_mut().unwrap().free.give_back(STEP, STEP);
            assert_eq!(pool.request(STEP, unexpected_clock), Some(HeapRequest::Existing(17, 0, STEP)));
        };
        reuse(&mut pool);
        let next_due = first_due + 2 * HEAP_RETRY_DELAY;
        assert_eq!(pool.request(STEP, || next_due - Duration::from_millis(1)), None);
        let active = growth(&mut pool, next_due);
        assert!(!pool.creation.succeeded(old_success));
        reuse(&mut pool);
        assert_eq!(pool.request(STEP, unexpected_clock), None);
        assert!(pool.creation.succeeded(active));
        assert_eq!(pool.request(STEP, unexpected_clock), Some(HeapRequest::Grow(active)));
    }

    #[test]
    fn a_permanent_failure_wins_over_an_outstanding_retry_for_its_kind() {
        let start = Instant::now();
        let invalid = Some(HRESULT(crate::object::E_INVALIDARG));
        for failure in [invalid, None] {
            let [mut creation, mut other_kind] = [HeapCreation::Ready(0), HeapCreation::Ready(0)];
            let attempt = creation.begin(unexpected_clock).unwrap();
            let will_refuse = creation.begin(unexpected_clock).unwrap();
            let second_refusal = creation.begin(unexpected_clock).unwrap();
            assert_eq!(
                creation.failed(attempt, OOM, || start),
                Some(CreationNotice::OutOfMemory)
            );
            let retry = creation.begin(|| start + HEAP_RETRY_DELAY).unwrap();
            assert_eq!(
                creation.failed(will_refuse, failure, unexpected_clock),
                Some(CreationNotice::Refused)
            );
            assert!(!creation.succeeded(retry));
            assert_eq!(creation.failed(second_refusal, failure, unexpected_clock), None);
            assert_eq!(creation.begin(unexpected_clock), None);
            assert_eq!(other_kind.begin(unexpected_clock), Some(0));
        }
    }

    /// A buffer object's uploaded copy (`crate::shadow`'s
    /// `Shadow::uploaded_copy`) as it asks for it: a card-heap piece in the
    /// copies' pool with unordered access, of the asked width, given back
    /// when the host destroys it and then taken by the next one; a copy past
    /// the largest piece is left to the caller, which commits it. Skipped
    /// without a D3D12 device.
    #[test]
    fn uploaded_copies_are_card_heap_pieces_up_to_the_largest() {
        let _card_pool = super::CARD_POOL_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON, D3D12CreateDevice,
        };
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter.
        if unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
            eprintln!("no D3D12 device: skipped");
            return;
        }
        let device = device.expect("a device");
        let copy = |size| {
            buffer(
                &device,
                Kind::Card,
                crate::hostmem::Pool::Copies,
                size,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            )
        };
        for size in [STEP, 3 * STEP, MOST] {
            let placed = copy(size).expect("placed in a card heap");
            // SAFETY: a live buffer.
            let desc = unsafe { placed.GetDesc() };
            assert_eq!(desc.Width, size);
            assert!(desc.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS));
            // SAFETY: as above.
            let at = unsafe { placed.GetGPUVirtualAddress() };
            drop(placed);
            let again = copy(size).expect("placed again");
            // SAFETY: as above.
            assert_eq!(unsafe { again.GetGPUVirtualAddress() }, at, "the piece given back is taken again");
        }
        assert!(copy(MOST + STEP).is_none(), "past the largest piece: committed by the caller");
    }

    #[test]
    fn fixed_chunks_have_small_card_heaps_of_their_own() {
        assert!(Kind::CardTilesFixed.on_card() && Kind::Card.on_card());
        assert!(!Kind::Upload.on_card() && !Kind::ReadBack.on_card() && !Kind::Shared.on_card());
        assert!(matches!(Kind::CardTilesFixed.place(), crate::hostmem::Place::Card));
        assert_eq!(Kind::CardMapped as usize, KINDS - 1);
        assert_eq!(Kind::of_index(KINDS - 1), Kind::CardMapped);
        for kind in [Kind::Card, Kind::Upload, Kind::ReadBack, Kind::Shared, Kind::CardTilesFixed, Kind::CardGeometryTiles] {
            assert_eq!(Kind::of_index(kind as usize), kind);
        }
        assert_eq!(heap_size_of(Kind::CardTilesFixed), FIXED_TILE_HEAP);
        assert_eq!(heap_size_of(Kind::Card), HEAP);
        // The fixed chunks (a structure's 64 KiB tile, the positions' pool's 1 MiB) fit,
        // several of the largest to a heap.
        const { assert!(FIXED_TILE_HEAP < HEAP && FIXED_TILE_HEAP.is_multiple_of(STEP)) };
        const { assert!(FIXED_TILE_HEAP >= 4 * (1 << 20)) };
        assert_eq!(fixed_kind(Kind::Card, crate::hostmem::Pool::RayTracing, 1 << 20), Kind::CardTilesFixed);
        assert_eq!(fixed_kind(Kind::Card, crate::hostmem::Pool::RayTracing, 64 << 10), Kind::CardTilesFixed);
        assert_eq!(fixed_kind(Kind::Card, crate::hostmem::Pool::Geometry, 4 << 20), Kind::Card);
        assert_eq!(fixed_kind(Kind::Card, crate::hostmem::Pool::RayTracing, 8 << 20), Kind::Card);
        assert_eq!(fixed_kind(Kind::Upload, crate::hostmem::Pool::RayTracing, 1 << 20), Kind::Upload);
        // A fixed heap is empty against its own size, not the buffer heaps'.
        let heap = Heap { heap: 0u8, size: FIXED_TILE_HEAP, free: Free::first_taken(FIXED_TILE_HEAP, STEP), empty_since: None };
        assert!(!heap.empty());
        let mut heap = heap;
        heap.free.give_back(0, STEP);
        assert!(heap.empty());
    }

    #[test]
    fn geometry_chunks_have_heaps_of_their_own() {
        use crate::hostmem::Pool::{Geometry, RayTracing};
        use crate::pieces::{CHUNK_NORMAL, CHUNK_TIGHT};
        assert_eq!(geometry_heap_size(CHUNK_TIGHT, true, false), 8 << 20);
        assert_eq!(geometry_heap_size(CHUNK_NORMAL, false, false), 32 << 20);
        // Near the card's budget each chunk has a heap of its own.
        assert_eq!(geometry_heap_size(CHUNK_TIGHT, true, true), CHUNK_TIGHT);
        assert_eq!(geometry_heap_size(CHUNK_NORMAL, false, true), CHUNK_NORMAL);
        assert!(Kind::CardGeometryTiles.on_card());
        assert!(matches!(Kind::CardGeometryTiles.place(), crate::hostmem::Place::Card));
        for chunk in [1 << 20, CHUNK_TIGHT, CHUNK_NORMAL] {
            assert_eq!(geometry_kind(Kind::Card, Geometry, chunk, chunk), Kind::CardGeometryTiles);
            for (tight, near) in [(false, false), (true, false), (false, true), (true, true)] {
                let size = geometry_heap_size(chunk, tight, near);
                assert!(size <= MOST && size.is_multiple_of(STEP) && size.is_multiple_of(chunk));
            }
            assert_eq!(geometry_kind(Kind::Upload, Geometry, chunk, chunk), Kind::Upload);
            assert_eq!(geometry_kind(Kind::Card, RayTracing, chunk, chunk), Kind::Card);
            for len in [chunk - STEP, chunk + STEP] {
                assert_eq!(geometry_kind(Kind::Card, Geometry, len, chunk), Kind::Card);
            }
        }
        // By the card's own memory where the system gives no budget.
        if crate::cardmem::figures().is_none() {
            // (12 GB cards too since 2026-12-25, 16 GB ones not.)
            assert!(geometry_tight(8 << 30) && geometry_tight(12 << 30) && !geometry_tight(16 << 30) && !geometry_tight(0));
        }
    }

    /// 2026-12-25: heaps of two sizes in one pool.
    #[test]
    fn an_empty_heap_is_cut_last_and_the_larger_empty_one_goes() {
        let heap = |size: u64, free: &[(u64, u64)]| {
            Some(Heap {
                heap: 0u8,
                size,
                free: Free { pieces: free.iter().copied().collect(), bytes: free.iter().map(|e| e.1).sum() },
                empty_since: None,
            })
        };
        let heaps = [heap(4, &[(0, 4)]), heap(32, &[]), heap(32, &[(8, 4), (16, 16)])];
        assert_eq!(fullest_fit(&heaps, 4), Some((2, 8, 4)), "the one in use, though it has more free");
        assert_eq!(fullest_fit(&heaps[..2], 4), Some((0, 0, 4)));
        // Nothing goes while the heap has pieces or is the only empty one.
        assert_eq!(spare_to_release(&heaps, 2, 1), None);
        assert_eq!(spare_to_release(&heaps, 0, 1), None);
        // Of two empty ones the larger goes, of equals the one just emptied.
        let two = [heap(4, &[(0, 4)]), heap(32, &[(0, 32)]), None, heap(4, &[(0, 4)])];
        assert_eq!(spare_to_release(&two, 0, 1), Some(1));
        assert_eq!(spare_to_release(&two, 1, 1), Some(1));
        assert_eq!(spare_to_release(&[heap(4, &[(0, 4)]), heap(4, &[(0, 4)])], 1, 1), Some(1));
        // With room three stay, and a fourth goes as before.
        assert_eq!(spare_to_release(&two, 0, EMPTIES_WITH_ROOM), None);
        assert_eq!(spare_to_release(&[heap(4, &[(0, 4)]), heap(4, &[(0, 4)])], 1, EMPTIES_WITH_ROOM), None);
        let four = [heap(4, &[(0, 4)]), heap(4, &[(0, 4)]), heap(4, &[(0, 4)]), heap(4, &[(0, 4)])];
        assert_eq!(spare_to_release(&four, 2, EMPTIES_WITH_ROOM), Some(2));
    }

    /// 2026-12-28: once memory has no room for them, the further empty heaps go one by one and
    /// the kind's spare stays.
    #[test]
    fn without_room_the_further_empty_heaps_go_and_the_spare_stays() {
        let heap = |size: u64, taken: u64| Some(Heap { heap: 0u8, size, free: Free::first_taken(size, taken), empty_since: None });
        let empty = |size: u64| {
            let mut h = heap(size, STEP);
            let h1 = h.as_mut().unwrap();
            h1.free.give_back(0, STEP);
            h1.empty_since = Some(1_000);
            h
        };
        let now = 1_000 + SPARE_IDLE_MS;
        assert_eq!(extra_empty::<u8>(&[], now), None);
        assert_eq!(extra_empty(&[heap(HEAP, STEP), None, empty(HEAP)], now), None, "the only empty one is the spare");
        let mut heaps = [empty(MAPPED_HEAP), heap(HEAP, STEP), empty(HEAP), None, empty(MAPPED_HEAP)];
        assert_eq!(extra_empty(&heaps, now - 1), None, "one that emptied a moment ago may be taken again");
        assert_eq!(extra_empty(&heaps, now), Some(2), "the largest first");
        // One in use from frame to frame does not keep an idle one from going.
        heaps[2].as_mut().unwrap().empty_since = Some(now);
        assert_eq!(extra_empty(&heaps, now), Some(4));
        heaps[2] = None;
        let next = extra_empty(&heaps, now).expect("two are empty still");
        heaps[next] = None;
        assert_eq!(extra_empty(&heaps, now), None);
        // And they go apart from each other.
        assert!(idle_gap_over(0, 5) && !idle_gap_over(1_000, 1_000 + IDLE_RELEASE_GAP_MS - 1));
        assert!(idle_gap_over(1_000, 1_000 + IDLE_RELEASE_GAP_MS));
        assert_eq!(heaps.iter().flatten().filter(|h| h.empty()).count(), 1);
        // The frame's kinds only.
        let kept: Vec<usize> = (0..KINDS).filter(|&i| keeps_empties(Kind::of_index(i))).collect();
        assert_eq!(kept, [0, 1, 2, 3, 6]);
    }

    /// A heap of the streamed geometry's chunks with its first `taken` bytes in use.
    fn chunk_heap(size: u64, taken: u64, empty_since: Option<u64>) -> Option<Heap<u8>> {
        Some(Heap { heap: 0u8, size, free: Free::first_taken(size, taken), empty_since })
    }

    /// `CMAC_GEOMETRY_MIX`: a busy part leaves thirteen heaps empty at once. None goes as it
    /// empties; they go one by one, evenly apart, a small one sooner after the last, and the
    /// spare stays.
    #[test]
    fn with_the_mix_the_geometrys_empty_heaps_go_back_at_an_even_pace() {
        use crate::pieces::CHUNK_NORMAL;
        let large = geometry_heap_size(CHUNK_NORMAL, false, false);
        let small = geometry_heap_size(CHUNK_NORMAL, false, true);
        assert_eq!((large, small), (GEOMETRY_PACE, GEOMETRY_PACE / 8));
        let kept = empties_kept_for(Kind::CardGeometryTiles as usize, false, true);
        for (size, wanted, gap) in
            [(large, Wanted::No, 30_000), (large, Wanted::Soon, 2_000), (small, Wanted::No, 3_750), (small, Wanted::Soon, 250)]
        {
            let emptied = 1_000u64;
            let mut heaps: Vec<_> = (0..13).map(|_| chunk_heap(size, 0, Some(emptied))).collect();
            assert!((0..13).all(|i| spare_to_release(&heaps, i, kept).is_none()), "none goes as it empties");
            let (mut went, mut moments) = ((0, 0), Vec::new());
            // The worker's looks.
            for now in (emptied..emptied + 500_000).step_by(50) {
                if let Some(i) = paced_out(&heaps, went, now, wanted) {
                    went = (now, heaps[i].take().unwrap().size);
                    moments.push(now);
                }
            }
            let due: Vec<u64> = (0..12).map(|n| emptied + SPARE_IDLE_MS + n * gap).collect();
            assert_eq!(moments, due, "{size} {wanted:?}");
            assert_eq!(heaps.iter().flatten().count(), 1, "the spare stays");
        }
    }

    /// A heap with a chunk in it goes neither at the pace nor for a refused allocation, nor does
    /// one an ask took again go before it has stood empty for five seconds anew.
    #[test]
    fn a_geometry_heap_in_use_never_goes() {
        let (size, chunk) = (GEOMETRY_PACE, crate::pieces::CHUNK_NORMAL);
        // (A time left on the first: its pieces alone say that it is in use.)
        let mut heaps = [
            chunk_heap(size, chunk, Some(1)),
            None,
            chunk_heap(size, 0, Some(1)),
            chunk_heap(size, 0, Some(50_000)),
            chunk_heap(size, size, None),
        ];
        for wanted in [Wanted::No, Wanted::Soon, Wanted::Now] {
            assert_eq!(paced_out(&heaps, (0, 0), 54_000, wanted), Some(2), "the fourth emptied four seconds ago");
        }
        assert_eq!(empties_out(&mut heaps).len(), 2);
        let left: Vec<usize> = heaps.iter().enumerate().filter_map(|(i, h)| h.as_ref().map(|_| i)).collect();
        assert_eq!(left, [0, 4]);

        // Two empty for long: one is taken again, and given back at 70 s.
        let mut pool = Pool {
            heaps: vec![chunk_heap(size, 0, Some(1)), chunk_heap(size, 0, Some(1))],
            creation: HeapCreation::Ready(0),
        };
        assert_eq!(paced_out(&pool.heaps, (0, 0), 60_000, Wanted::Soon), Some(1));
        assert_eq!(pool.request(chunk, unexpected_clock), Some(HeapRequest::Existing(0, 0, 0)));
        assert_eq!(paced_out(&pool.heaps, (0, 0), 60_000, Wanted::Soon), None, "the other is the spare now");
        let h = pool.heaps[0].as_mut().unwrap();
        h.free.give_back(0, chunk);
        h.empty_since = Some(70_000);
        pool.heaps[1].as_mut().unwrap().empty_since = Some(74_000);
        for wanted in [Wanted::Soon, Wanted::Now] {
            assert_eq!(paced_out(&pool.heaps, (0, 0), 70_000 + SPARE_IDLE_MS - 1, wanted), None);
            assert_eq!(paced_out(&pool.heaps, (0, 0), 70_000 + SPARE_IDLE_MS, wanted), Some(0));
        }
    }

    /// The short gap begins where the kept mip textures give way, the reserve under the target;
    /// over the budget the trimmer's word counts. No figures, or a budget of zero: the slow pace.
    #[test]
    fn the_geometrys_empty_heaps_are_wanted_from_where_kept_textures_give_way() {
        let card = |used| Some(crate::cardmem::Figures { budget: 14_600 << 20, system: 14_600 << 20, used });
        let f = card(0).unwrap();
        let line = f.kept_target() - f.reserve();
        assert!(line + (900 << 20) < f.kept_target(), "well before the target");
        assert_eq!(wanted(card(line), false), Wanted::No);
        assert_eq!(wanted(card(line + 1), false), Wanted::Soon);
        assert_eq!(wanted(card(line + 1), true), Wanted::Now);
        assert_eq!(wanted(None, false), Wanted::No);
        assert_eq!(wanted(Some(crate::cardmem::Figures { budget: 0, system: 0, used: 1 << 30 }), false), Wanted::No);
    }

    /// The short way out: where the card is short of room the short gap counts from the next look
    /// on, over the budget none does, and an allocation the system refused takes every empty heap
    /// at once; the spare goes in the last two.
    #[test]
    fn near_the_budget_the_geometrys_empty_heaps_go_sooner_and_all_at_once_when_wanted() {
        let mut heaps = [
            chunk_heap(GEOMETRY_PACE, 0, Some(1_000)),
            chunk_heap(GEOMETRY_PACE, STEP, None),
            chunk_heap(GEOMETRY_PACE, 0, Some(1_000)),
            // (Emptied this moment.)
            chunk_heap(GEOMETRY_PACE, 0, Some(12_000)),
        ];
        let went = (10_000, GEOMETRY_PACE);
        assert_eq!(paced_out(&heaps, went, 12_000, Wanted::No), None);
        assert_eq!(paced_out(&heaps, went, 10_000 + GEOMETRY_GAP_SHORT_MS - 1, Wanted::Soon), None);
        assert_eq!(paced_out(&heaps, went, 10_000 + GEOMETRY_GAP_SHORT_MS, Wanted::Soon), Some(2));
        // Over the budget: one a look, each once idle, down to none.
        for (now, goes) in [(12_000, Some(0)), (12_050, Some(2)), (12_100, None), (17_000, Some(3)), (17_050, None)] {
            assert_eq!(paced_out(&heaps, (now - 50, GEOMETRY_PACE), now, Wanted::Now), goes, "{now}");
            if let Some(i) = goes {
                heaps[i] = None;
            }
        }
        // Refused: also one that emptied this moment.
        heaps[0] = chunk_heap(GEOMETRY_PACE, 0, Some(17_050));
        heaps[2] = chunk_heap(GEOMETRY_PACE, 0, Some(1_000));
        assert_eq!(empties_out(&mut heaps).len(), 2);
        assert!(heaps[1].is_some() && heaps.iter().flatten().count() == 1);
    }

    /// Without the mix (no host here, as with the switch unset or on an AMD card) the worker's
    /// look changes nothing, over the budget or not: one empty heap stays, a second goes as it
    /// empties, and a refused allocation takes none of them.
    #[test]
    fn without_the_mix_the_geometrys_empty_heaps_go_as_they_empty() {
        const GEOMETRY: usize = Kind::CardGeometryTiles as usize;
        for card in [None, Some(crate::cardmem::Figures { budget: 8 << 30, system: 8 << 30, used: 9 << 30 })] {
            assert!(!pace_geometry(card));
        }
        assert_eq!(release_empty_geometry_heaps(), 0);
        assert_eq!(empties_kept(GEOMETRY), 1);
        let heaps = [chunk_heap(GEOMETRY_PACE, STEP, None), chunk_heap(GEOMETRY_PACE, 0, Some(1)), chunk_heap(GEOMETRY_PACE, 0, Some(2))];
        assert_eq!(spare_to_release(&heaps, 2, empties_kept(GEOMETRY)), Some(2));
        assert_eq!(spare_to_release(&heaps[..2], 1, empties_kept(GEOMETRY)), None);
        // The other kinds, whatever the worker said of them.
        for kind in (0..KINDS).filter(|&k| k != GEOMETRY) {
            assert_eq!(empties_kept_for(kind, true, true), EMPTIES_WITH_ROOM);
            assert_eq!(empties_kept_for(kind, false, true), EMPTIES_LINGERING);
            assert_eq!(empties_kept_for(kind, false, false), 1);
        }
    }

    /// Order 66 C3 (2026-12-28): with the AMD arena pool on, the card-mapped
    /// kind keeps two empty 32 MiB heaps for the next arenas; the third empty
    /// one goes. A heap with an arena in it (its piece not back: a copy that
    /// reads it has not finished) never goes, and is never cut again.
    #[test]
    fn the_card_mapped_kind_keeps_two_empty_heaps_with_the_arena_pool() {
        let heap = |free: &[(u64, u64)]| {
            Some(Heap {
                heap: 0u8,
                size: MAPPED_HEAP,
                free: Free { pieces: free.iter().copied().collect(), bytes: free.iter().map(|e| e.1).sum() },
                empty_since: None,
            })
        };
        let empty = || heap(&[(0, MAPPED_HEAP)]);
        let full = || heap(&[]);
        // An arena retiring (full), one just back (empty), one empty spare.
        let heaps = [full(), empty(), empty()];
        assert_eq!(spare_to_release(&heaps, 1, 2), None, "two empty: both stay");
        assert_eq!(spare_to_release(&heaps, 0, 2), None, "in use: stays");
        assert_eq!(spare_to_release(&heaps, 1, 1), Some(1), "one kept: as before");
        let three = [full(), empty(), empty(), empty()];
        assert_eq!(spare_to_release(&three, 3, 2), Some(3), "the third empty one goes");
        // The next arena is cut from an empty heap, never from the one still in use.
        assert_eq!(fullest_fit(&heaps, MAPPED_HEAP).map(|f| f.0), Some(1));
        assert_eq!(fullest_fit(&[full(), full()], MAPPED_HEAP), None, "none empty: a heap is made");
    }

    /// The texture events' 32 MiB arenas are placeable in a card-mapped heap
    /// (one arena a heap), so the pool does not fall back for their size.
    #[test]
    fn a_texture_arena_fills_one_card_mapped_heap() {
        assert!(fits_a_piece(Kind::CardMapped, 32 << 20));
        assert!(!fits_a_piece(Kind::CardMapped, (32 << 20) + 1));
        let mut free = Free::first_taken(MAPPED_HEAP, 32 << 20);
        assert_eq!(free.fit(STEP), None, "nothing else fits while the arena is out");
        free.give_back(0, 32 << 20);
        assert_eq!(free.fit(32 << 20).map(|f| f.0), Some(0), "the same piece, once back");
    }

    #[test]
    fn the_fullest_fit_skips_heaps_in_pieces_and_keeps_the_first_of_equals() {
        let heap = |free: &[(u64, u64)]| {
            Some(Heap {
                heap: 0u8,
                size: 64,
                free: Free { pieces: free.iter().copied().collect(), bytes: free.iter().map(|e| e.1).sum() },
                empty_since: None,
            })
        };
        let heaps = [
            None,
            heap(&[(0, 48)]),
            heap(&[(0, 8), (16, 8)]),
            heap(&[(0, 8), (24, 16)]),
            heap(&[(0, 24)]),
            heap(&[(32, 16)]),
        ];
        assert_eq!(fullest_fit(&heaps[..5], 16), Some((3, 24, 16)));
        assert_eq!(fullest_fit(&heaps, 16), Some((5, 32, 16)));
        assert_eq!(fullest_fit(&heaps, 49), None);
        for len in 1..=49 {
            let every = heaps
                .iter()
                .enumerate()
                .filter_map(|(i, h)| {
                    let h = h.as_ref()?;
                    let (at, n) = h.free.fit(len)?;
                    Some((h.free.bytes, i, at, n))
                })
                .min_by_key(|&(free, ..)| free)
                .map(|(_, i, at, n)| (i, at, n));
            assert_eq!(fullest_fit(&heaps, len), every, "{len}");
        }
    }

    #[test]
    #[ignore = "requires a D3D12 device and a process of its own (the pools are the process's)"]
    fn a_buffer_that_refuses_its_piece_goes_and_the_piece_comes_back() {
        use crate::hostmem;
        use windows::Win32::Foundation::E_FAIL;
        use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, ID3DDestructionNotifier};

        static BACK_AT_DESTRUCTION: AtomicU64 = AtomicU64::new(u64::MAX);
        unsafe extern "system" fn destroyed(_: *mut c_void) {
            BACK_AT_DESTRUCTION.store(COUNT[1].load(Ordering::Relaxed), Ordering::Relaxed);
        }

        let mut device: Option<ID3D12Device> = None;
        // SAFETY: a live output slot and the default adapter.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.expect("D3D12 device");
        let device = device.expect("D3D12 device");
        let purpose = hostmem::Pool::Copies;
        for (nth, (kind, state)) in
            [(Kind::Card, D3D12_RESOURCE_STATE_COMMON), (Kind::Upload, D3D12_RESOURCE_STATE_GENERIC_READ)]
                .into_iter()
                .enumerate()
        {
            let place = kind.place() as usize;
            let charged = || hostmem::now().pools[purpose as usize][place];
            let before = charged();
            let [placed, returned, ..] = counts();
            BACK_AT_DESTRUCTION.store(u64::MAX, Ordering::Relaxed);
            let mut address = 0;
            let failed = buffer_with(&device, kind, purpose, STEP, state, D3D12_RESOURCE_FLAG_NONE, |b, _| {
                assert_eq!(charged(), before + STEP);
                let notifier = b.cast::<ID3DDestructionNotifier>().expect("a destruction notifier");
                // SAFETY: a live buffer and a static callback that uses no context.
                unsafe {
                    address = b.GetGPUVirtualAddress();
                    notifier.RegisterDestructionCallback(Some(destroyed), std::ptr::null()).expect("the callback");
                }
                Err(E_FAIL.into())
            });
            assert!(failed.is_none(), "{kind:?}: the caller commits one");
            // The buffer went before its piece came back.
            assert_eq!(BACK_AT_DESTRUCTION.load(Ordering::Relaxed), returned);
            assert_eq!(counts()[..3], [placed + 1, returned + 1, nth as u64 + 1]);
            assert_eq!(charged(), before);
            let again = buffer(&device, kind, purpose, STEP, state, D3D12_RESOURCE_FLAG_NONE).expect("placed");
            // SAFETY: a live buffer.
            assert_eq!(unsafe { again.GetGPUVirtualAddress() }, address, "the same piece");
            drop(again);
            assert_eq!(charged(), before);
        }
    }

    #[test]
    fn a_ray_tracing_slab_goes_to_a_fixed_heap_only_when_opted_in() {
        assert_eq!(slab_kind(FIXED_TILE_HEAP, false, true), Some(Kind::CardTilesFixed));
        assert_eq!(slab_kind(FIXED_TILE_HEAP, false, false), Some(Kind::Card));
        // The slab fills its heap exactly, so it is one whole piece of it.
        assert_eq!(piece_len(FIXED_TILE_HEAP), Some(heap_size_of(Kind::CardTilesFixed)));
    }

    /// A slab of its own is committed when opted in, in the card heaps as before
    /// otherwise.
    #[test]
    fn a_slab_of_its_own_is_committed_only_when_opted_in() {
        for size in [(2 << 20) + 256, FIXED_TILE_HEAP, 9 << 20] {
            assert_eq!(slab_kind(size, true, true), None);
            assert_eq!(slab_kind(size, true, false), Some(Kind::Card));
        }
    }

    /// Other sizes keep the card heaps, switch on or off.
    #[test]
    fn other_slab_sizes_are_unchanged() {
        for size in [64 << 10, 1 << 20, FIXED_TILE_HEAP - 256, FIXED_TILE_HEAP + 256, MOST] {
            assert_eq!(slab_kind(size, false, true), Some(Kind::Card));
            assert_eq!(slab_kind(size, false, false), Some(Kind::Card));
        }
        assert_eq!(fixed_kind(Kind::Card, crate::hostmem::Pool::Copies, FIXED_TILE_HEAP), Kind::Card);
    }

    /// Only `1` opts in; unset, `0`, other values keep the default (2026-12-17).
    #[test]
    fn rt_slab_heaps_switch_is_opt_in() {
        assert!(rt_slab_heaps_value(Some("1")));
        assert!(rt_slab_heaps_value(Some(" 1 ")));
        for raw in [None, Some(""), Some("0"), Some("off"), Some("true"), Some("2")] {
            assert!(!rt_slab_heaps_value(raw), "{raw:?}");
        }
    }

    #[test]
    fn a_piece_is_whole_steps_up_to_the_largest() {
        assert_eq!(piece_len(0), Some(STEP));
        assert_eq!(piece_len(STEP + 1), Some(2 * STEP));
        assert_eq!(piece_len(MOST - 1), Some(MOST));
        assert_eq!(piece_len(MOST), Some(MOST));
        // Larger buffers are committed, not placed.
        assert_eq!(piece_len(MOST + 1), None);
    }

    /// A heap as large as its largest piece: that piece fills it and
    /// leaves no free piece behind.
    #[test]
    fn a_heap_filled_by_one_piece_is_empty_once_it_is_back() {
        let mut free = Free::first_taken(MOST, MOST);
        assert!(free.pieces.is_empty());
        assert!(!free.empty(MOST));
        assert_eq!(free.fit(STEP), None);
        free.give_back(0, MOST);
        assert!(free.empty(MOST));
        assert_eq!(free.pieces.iter().collect::<Vec<_>>(), [(&0, &MOST)]);
    }

    #[test]
    fn a_heap_is_empty_only_after_its_last_piece_is_back() {
        let mut free = Free::first_taken(HEAP, STEP);
        let mut taken = vec![(0, STEP)];
        for len in [3 * STEP, 8 * STEP, 100 * STEP] {
            let (at, n) = free.fit(len).expect("room");
            free.take(at, n, len);
            taken.push((at, len));
        }
        // The rest of the heap, so that no byte is free.
        let (at, n) = free.fit(STEP).expect("room");
        free.take(at, n, n);
        taken.push((at, n));
        assert_eq!(free.bytes, 0);
        // Back out of order, the last one between two free pieces.
        for &i in &[0, 2, 4, 1] {
            let (at, len) = taken[i];
            free.give_back(at, len);
            assert!(!free.empty(HEAP));
        }
        let (at, len) = taken[3];
        free.give_back(at, len);
        assert!(free.empty(HEAP));
        assert_eq!(free.pieces.iter().collect::<Vec<_>>(), [(&0, &HEAP)]);
    }

    /// The next heap is wanted ahead only for a kind that has heaps, with no
    /// free piece of a quarter heap left in any, and not while the host's
    /// refusal pauses heap making; made (its first piece taken and given
    /// back) it is the kind's empty heap, and no further one is wanted.
    /// 2026-12-22, `crate::nextheap`.
    #[test]
    fn the_next_heap_is_wanted_when_no_heap_has_a_quarter_free() {
        let piece = next_piece(HEAP);
        assert_eq!((piece, next_piece(SMALL_CARD_HEAP), next_piece(FIXED_TILE_HEAP)), (MOST, 8 << 20, 1 << 20));
        for size in [HEAP, SMALL_CARD_HEAP, FIXED_TILE_HEAP] {
            assert!(next_piece(size).is_multiple_of(STEP) && next_piece(size) <= size.min(MOST));
        }
        let heap = |taken: u64| Some(Heap { heap: 0u8, size: HEAP, free: Free::first_taken(HEAP, taken), empty_since: None });
        let pool = |heaps| Pool { heaps, creation: HeapCreation::Ready(0) };
        // No heap yet: the kind's first heap is its first ask's.
        assert!(!pool(vec![]).wants_next(piece));
        assert!(!pool(vec![None]).wants_next(piece));
        // Three quarters used exactly: a quarter is free still. One step more: wanted.
        assert!(!pool(vec![heap(HEAP - piece)]).wants_next(piece));
        assert!(pool(vec![heap(HEAP - piece + STEP)]).wants_next(piece));
        assert!(pool(vec![heap(HEAP)]).wants_next(piece));
        // Another heap with room, or an empty one: not wanted.
        assert!(!pool(vec![heap(HEAP), heap(HEAP / 2)]).wants_next(piece));
        // Not while heap making is paused or refused.
        let mut paused = pool(vec![heap(HEAP)]);
        paused.creation = HeapCreation::Cooling(1, Instant::now() + HEAP_RETRY_DELAY, HEAP_RETRY_DELAY);
        assert!(!paused.wants_next(piece));
        paused.creation = HeapCreation::Refused;
        assert!(!paused.wants_next(piece));
        // Made as `make_next` makes it: the piece taken from a new heap and given back.
        let mut full = pool(vec![heap(HEAP)]);
        let mut made = Heap { heap: 1u8, size: HEAP, free: Free::first_taken(HEAP, piece), empty_since: None };
        made.free.give_back(0, piece);
        assert!(made.empty());
        full.heaps.push(Some(made));
        assert!(!full.wants_next(piece));
    }

    /// A long random pattern of take and give in a 4 MiB heap, with the sizes
    /// `crate::card_pool` asks for (one to four 64 KiB steps): no two pieces ever
    /// overlap, the free bytes are always the heap's less what is taken, no two free
    /// pieces touch, and with everything given back the heap is one free piece again (it
    /// can be released). 2026-12-22, for the card pool that another port package 3 puts
    /// on these heaps.
    #[test]
    fn a_long_random_pattern_of_take_and_give_leaves_a_heap_whole() {
        const SIZE: u64 = FIXED_TILE_HEAP;
        let first = STEP;
        let mut free = Free::first_taken(SIZE, first);
        let mut taken: Vec<(u64, u64)> = vec![(0, first)];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut random = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let (mut refused, mut placed) = (0u32, 0u32);
        for step in 0..200_000u32 {
            // In waves, so that the heap fills up and empties again.
            let filling = (step / 2_000) % 2 == 0;
            if random(if filling { 3 } else { 5 }) < 2 {
                let len = (1 + random(4)) * STEP;
                match free.fit(len) {
                    Some((at, n)) => {
                        free.take(at, n, len);
                        assert!(taken.iter().all(|&(a, l)| at + len <= a || a + l <= at), "piece {at:#x}+{len:#x} overlaps");
                        taken.push((at, len));
                        placed += 1;
                    }
                    None => refused += 1,
                }
            } else if !taken.is_empty() {
                let (at, len) = taken.swap_remove(random(taken.len() as u64) as usize);
                free.give_back(at, len);
            }
            let in_use: u64 = taken.iter().map(|t| t.1).sum();
            assert_eq!(free.bytes, SIZE - in_use);
            if step % 101 == 0 {
                assert_eq!(free.pieces.values().sum::<u64>(), free.bytes);
                let mut end = None;
                for (&at, &n) in &free.pieces {
                    assert!(end.is_none_or(|end| end < at), "free pieces at {at:#x} touch or overlap");
                    end = Some(at + n);
                }
            }
        }
        assert!(placed > 30_000 && refused > 100, "{placed} placed, {refused} refused: the heap was full at times");
        for (at, len) in taken.drain(..) {
            free.give_back(at, len);
        }
        assert!(free.empty(SIZE));
        assert_eq!(free.pieces.iter().collect::<Vec<_>>(), [(&0, &SIZE)]);
    }
}
