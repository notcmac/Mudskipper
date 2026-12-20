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
//! A piece may also be taken with no buffer in it ([`Tiles`]): the memory
//! that tiles of a reserved buffer are mapped to, ray tracing's structure
//! memory and positions' pool (`crate::sparse`), whose takers write every
//! byte before it is read too. Ray tracing's never move and lie in small card
//! heaps of their own ([`Kind::CardTilesFixed`], [`FIXED_TILE_HEAP`];
//! `CMAC_FIXED_TILE_HEAPS`). (From vodka (skuza-oss/vodka, GPL-3.0-or-later)
//! ec760fe, v0.6.0 wave 1, its port of LarpCity PR #5692; 2026-12-11.)
//!
//! **Heaps go back.** A piece is taken from the fullest heap that has room
//! for it, so that pieces gather in few heaps and the others empty. A heap
//! with every piece free is released, but for one spare of each kind kept
//! empty for the next buffers: made and let go every frame, they would
//! otherwise make and release a heap at the boundary, also while the card's
//! use is past the layer's target, where it stays on a small card. So
//! memory the reserved buffers give back is the card's again, but for one
//! heap. On a card whose budget is under 10 GiB, while the card's use is at
//! the target, that spare is released too once it has been empty for five
//! seconds ([`trim_idle_card_spare`], `CMAC_SPARE_TRIM`; from vodka
//! (skuza-oss/vodka, GPL-3.0-or-later) 4880fc4, 2026-12-10).
//! A heap's number stays its own while it lives (pieces name it); a released
//! one's number is taken by the next heap made. Releasing is safe once every
//! piece is free: a buffer's piece is given back when the host destroys the
//! buffer, and a [`Tiles`] only once no tile is mapped to it and no
//! submission may use it.
//!
//! **The lock.** `POOLS` protects the table of heaps and their free pieces.
//! The driver call that makes a heap is made with no lock held; the heap is
//! installed under the lock afterwards, its number looked for again there
//! ([`take`]). A heap is released after the lock is let go ([`put_back`]).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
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

/// A heap's size for [`Kind::CardTilesFixed`]. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) ec760fe, v0.6.0 wave 1: its port of the fixed-heap
/// sizing of LarpCity PR #5692 (commit `15e0c686`), without the PR's chunk
/// moves (2026-12-11). Its chunks are ray tracing's structures' single tiles
/// (`crate::rt` `BLOCK_CHUNK`, 64 KiB) and the positions' pool's 1 MiB, let go
/// in no order and never moved, so a heap goes back only once its last chunk
/// does. Among the frame's buffers in the card's [`HEAP`]s they kept those
/// from emptying; in 4 MiB heaps of their own a 6 GB card held 39 heaps with
/// 15-38 MB free, about 90 MB back to the texture streamer, the frame rate
/// unchanged (#5692's figures). No texture or budget is lowered: only where
/// those chunks lie.
pub(crate) const FIXED_TILE_HEAP: u64 = 4 << 20;

/// `CMAC_FIXED_TILE_HEAPS` (default on, as vodka has it with no switch; `0` or
/// `off`: ray tracing's tiles share the card's buffer heaps, as before):
/// whether [`tiles`] puts ray tracing's fixed chunks in heaps of
/// [`FIXED_TILE_HEAP`] (vodka ec760fe / LarpCity #5692, 2026-12-11).
fn fixed_tile_heaps_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_FIXED_TILE_HEAPS", "ray tracing's fixed tiles in small card heaps of their own")
}

/// Where a buffer's memory is and how it is reached.
// (`Debug` for the fixed heaps' test; vodka ec760fe, 2026-12-11.)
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
    /// The card's memory for [`Tiles`] of chunks that never move: ray
    /// tracing's structures and positions' pool (`crate::sparse`), in heaps
    /// of [`FIXED_TILE_HEAP`] apart from the buffers a frame makes. Chosen by
    /// [`tiles`] only; callers ask for [`Kind::Card`]. (From vodka
    /// (skuza-oss/vodka, GPL-3.0-or-later) ec760fe, LarpCity #5692;
    /// 2026-12-11.)
    CardTilesFixed = 4,
}

/// How many [`Kind`]s there are (vodka ec760fe, 2026-12-11).
const KINDS: usize = 5;

/// The size of a new heap of `kind` (vodka ec760fe / LarpCity #5692,
/// 2026-12-11).
fn heap_size_of(kind: Kind) -> u64 {
    match kind {
        Kind::CardTilesFixed => FIXED_TILE_HEAP,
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

/// The vendor and dedicated memory of the adapter `device` was made on, asked
/// once (0, 0 where it cannot be asked).
fn board(device: &ID3D12Device) -> (u32, u64) {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter3, IDXGIFactory4};
    static BOARD: std::sync::OnceLock<(u32, u64)> = std::sync::OnceLock::new();
    *BOARD.get_or_init(|| {
        // SAFETY: query only the adapter the live device was created on.
        let desc = unsafe {
            CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
                .and_then(|factory| factory.EnumAdapterByLuid::<IDXGIAdapter3>(device.GetAdapterLuid()))
                .and_then(|adapter| adapter.GetDesc1())
        };
        desc.map_or((0, 0), |d| (d.VendorId, d.DedicatedVideoMemory as u64))
    })
}

fn small_card_heaps(device: &ID3D12Device) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        if !std::env::var("CMAC_TRIAL_SMALL_HEAPS").is_ok_and(|s| s == "1") {
            return false;
        }
        let (vendor, dedicated) = board(device);
        let on = small_board(vendor, dedicated);
        tracing::info!(active = on, "NVIDIA 32 MiB placed buffer heap trial");
        on
    })
}

/// 2026-12-20. Card heaps of buffers on a card of 12 GiB or less
/// (`crate::texheap::compact_budget`): half the size, so a heap with a few
/// buffers left strands half as much and empties sooner. From tequila
/// (recompdev/tequila, GPL-3.0) 362809a ("smaller ... card buffer heaps
/// through 12 GiB"), on as tequila has it. Tequila's cards under 10 GiB take
/// 32 MiB ones; here those stay the opt-in trial's ([`small_card_heaps`]).
const MEDIUM_CARD_HEAP: u64 = 64 << 20;

fn medium_card_heaps(device: &ID3D12Device) -> bool {
    crate::texheap::compact_budget(board(device).1)
}

/// The heap a piece of `len` bytes of `kind` is cut from: [`SMALL_CARD_HEAP`]
/// with `small`, else [`MEDIUM_CARD_HEAP`] with `medium` (card heaps only).
fn placement_size(kind: Kind, len: u64, small: bool, medium: bool) -> Option<u64> {
    let size = match kind {
        Kind::Card if small => SMALL_CARD_HEAP,
        Kind::Card if medium => MEDIUM_CARD_HEAP,
        _ => heap_size_of(kind),
    };
    (len != 0 && len.is_multiple_of(STEP) && len <= size.min(MOST)).then_some(size)
}

impl Kind {
    /// Where its heaps lie, for `crate::hostmem`.
    fn place(self) -> crate::hostmem::Place {
        if self.on_card() { crate::hostmem::Place::Card } else { crate::hostmem::Place::Pc }
    }

    /// Whether its heaps are in the card's own memory (vodka ec760fe,
    /// 2026-12-11: the fixed tiles' heaps are too).
    fn on_card(self) -> bool {
        matches!(self, Kind::Card | Kind::CardTilesFixed)
    }

    /// The kind of a pool's index (`POOLS`), for [`release`] (2026-12-11).
    fn of_index(kind: usize) -> Kind {
        match kind {
            0 => Kind::Card,
            1 => Kind::Upload,
            2 => Kind::ReadBack,
            3 => Kind::Shared,
            _ => Kind::CardTilesFixed,
        }
    }
}

struct Heap<T = ID3D12Heap> {
    heap: T,
    /// Its size ([`heap_size_of`] its kind; vodka ec760fe, 2026-12-11).
    size: u64,
    free: Free,
    /// When a card heap was left with every piece free, cleared when a piece
    /// is taken from it again ([`trim_idle_card_spare`]; from vodka
    /// (skuza-oss/vodka, GPL-3.0-or-later) 4880fc4, 2026-12-10).
    empty_since: Option<u64>,
}

impl<T> Heap<T> {
    fn empty(&self) -> bool {
        // Against its own size: the fixed tiles' heaps are smaller (vodka
        // ec760fe, 2026-12-11).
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
    fn give_back(&mut self, mut at: u64, mut len: u64) {
        self.bytes += len;
        if let Some((&before, &n)) = self.pieces.range(..at).next_back()
            && before + n == at
        {
            self.pieces.remove(&before);
            at = before;
            len += n;
        }
        if let Some(&n) = self.pieces.get(&(at + len)) {
            self.pieces.remove(&(at + len));
            len += n;
        }
        self.pieces.insert(at, len);
    }

    /// Every piece of a heap of `size` bytes is free.
    fn empty(&self, size: u64) -> bool {
        self.bytes == size
    }
}

/// Give memory pressure time to ease before another 128 MiB allocation.
const HEAP_RETRY_DELAY: Duration = Duration::from_secs(1);

enum HeapCreation {
    Ready(u64),
    Cooling(u64, Instant),
    Retrying(u64),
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
            Self::Cooling(epoch, until) if now() >= until => {
                *self = Self::Retrying(epoch);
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
        if error != Some(HRESULT(crate::object::E_OUTOFMEMORY)) {
            *self = Self::Refused;
            return Some(CreationNotice::Refused);
        }
        let notice = match *self {
            Self::Ready(epoch) if epoch == attempt => Some(CreationNotice::OutOfMemory),
            Self::Retrying(epoch) if epoch == attempt => None,
            _ => return None,
        };
        // A new epoch leaves outstanding allocations unable to move the
        // deadline or reopen creation, whichever order they finish in.
        *self = Self::Cooling(attempt.wrapping_add(1), now() + HEAP_RETRY_DELAY);
        notice
    }

    fn succeeded(&mut self, attempt: u64) -> bool {
        if matches!(*self, Self::Retrying(epoch) if epoch == attempt) {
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

impl<T: Clone> Pool<T> {
    /// Take an existing fit before consulting the growth cooldown.
    fn request(&mut self, len: u64, now: impl FnOnce() -> Instant) -> Option<HeapRequest<T>> {
        let fullest = self
            .heaps
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let h = h.as_ref()?;
                let (at, n) = h.free.fit(len)?;
                Some((h.free.bytes, i, at, n))
            })
            .min_by_key(|&(free, ..)| free);
        if let Some((_, i, at, n)) = fullest
            && let Some(h) = self.heaps[i].as_mut()
        {
            h.free.take(at, n, len);
            // In use again: not an idle spare (vodka 4880fc4, 2026-12-10).
            // 2026-12-11 (round 3 upstream sync): upstream #4620
            // (cjt42554-crypto, f6c29944) moved this search out of `take`
            // into `Pool::request`; this tree's mark moved with it.
            h.empty_since = None;
            return Some(HeapRequest::Existing(h.heap.clone(), i, at));
        }
        self.creation.begin(now).map(HeapRequest::Grow)
    }
}

// One pool more for the fixed tiles' heaps (vodka ec760fe / LarpCity #5692,
// 2026-12-11).
static POOLS: Mutex<[Pool; KINDS]> = Mutex::new(
    [const { Pool { heaps: Vec::new(), creation: HeapCreation::Ready(0) } }; KINDS],
);

// From LarpCity (larpcity/larp, GPL-3.0-or-later) #5997 (540346c1, vanya890): Kind::Card pool tests serialised across heaps and shadow (2026-12-11, round 5 upstream sync).
#[cfg(test)]
pub(crate) static CARD_POOL_TEST_LOCK: Mutex<()> = Mutex::new(());

/// Buffers placed, buffers given back, pieces lost (a buffer that took no
/// private data), heaps released.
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
    let card = kind == Kind::Card;
    let size = placement_size(kind, len, card && small_card_heaps(device), card && medium_card_heaps(device))?;
    let attempt = match pools()[kind as usize].request(len, Instant::now)? {
        HeapRequest::Existing(heap, number, at) => return Some((heap, number, at)),
        HeapRequest::Grow(attempt) => attempt,
    };
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: size,
        Properties: match kind {
            Kind::Card | Kind::CardTilesFixed => {
                D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() }
            }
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
    let made = unsafe { device.CreateHeap(&desc, &mut heap) };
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
    // (Each with its size, and the fixed tiles' card heaps at the card
    // heaps' priority: vodka ec760fe / LarpCity #5692, 2026-12-11.)
    crate::made::at("heap of placed buffers", size);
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
/// "Heaps go back").
fn put_back(kind: usize, heap: usize, at: u64, len: u64) {
    let released = {
        let mut pools = pools();
        let pool = &mut pools[kind];
        let Some(Some(h)) = pool.heaps.get_mut(heap) else { return };
        h.free.give_back(at, len);
        // A card heap left empty: since when, for the idle spare's release
        // ([`trim_idle_card_spare`]; vodka 4880fc4, 2026-12-10).
        if kind == Kind::Card as usize && h.empty() {
            h.empty_since = Some(crate::host::now_ms());
        }
        let other_empty = || pool.heaps.iter().enumerate().any(|(i, h)| i != heap && h.as_ref().is_some_and(Heap::empty));
        if pool.heaps[heap].as_ref().is_some_and(Heap::empty) && other_empty() {
            pool.heaps[heap].take()
        } else {
            None
        }
    };
    release(kind, released);
}

/// A heap taken out of its pool, released: dropped outside the lock (the
/// host's release of the heap), and counted. (Out of [`put_back`] for
/// [`trim_idle_card_spare`] too; vodka 4880fc4, 2026-12-10.)
fn release(kind: usize, released: Option<Heap>) {
    if let Some(h) = released {
        // The fixed tiles' heaps are the card's too, and each goes with its
        // own size (vodka ec760fe / LarpCity #5692, 2026-12-11).
        crate::hostmem::heap_of_pieces_gone(Kind::of_index(kind).place(), h.size);
        COUNT[3].fetch_add(1, Ordering::Relaxed);
        drop(h);
    }
}

/// How long a card heap stays empty before it is an idle spare: the buffers
/// made and let go every frame take it again well within this.
const SPARE_IDLE_MS: u64 = 5_000;

/// Whether a heap empty since `empty_since` is an idle spare at `now`.
fn spare_idle(empty_since: Option<u64>, now: u64) -> bool {
    empty_since.is_some_and(|since| now.saturating_sub(since) >= SPARE_IDLE_MS)
}

/// `CMAC_SPARE_TRIM` (default on, as vodka has it with no switch): whether
/// [`trim_idle_card_spare`] releases the card's idle spare heap. 2026-12-10.
fn spare_trim_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_SPARE_TRIM", "an idle spare heap of card buffers is released at the target")
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 4880fc4, ported
/// 2026-12-10: the one spare card heap kept empty for the next buffers
/// (module comment, "Heaps go back") is 128 MiB of the card that nothing
/// uses while it waits. On a card whose budget is under 10 GiB
/// (`crate::cardmem::tight_budget`), while the card's use is at or over the
/// layer's target, a card heap that has stayed empty for five seconds is
/// released, once a second from the host's sweep. The pool's lock covers
/// the look and the release, so a buffer placed at the same time either
/// takes the heap (and clears its time) or looks for another. No texture or
/// budget is lowered; the next buffers that need it make a heap again.
pub(crate) fn trim_idle_card_spare() {
    // (Or while a spill past the system's budget lasts, on any card the spill
    // guard watches: `crate::cardmem::spill_spares`, tequila 5ec53af, 2026-12-20.)
    // (At the target through 12 GiB of budget, or at any streaming pressure,
    // since tequila 362809a, 2026-12-20: before, under 10 GiB at the target.)
    if !spare_trim_on()
        || !(crate::cardmem::spill_spares()
            || crate::cardmem::pressure_level() >= 1
            || crate::cardmem::figures()
                .is_some_and(|f| crate::texheap::compact_budget(f.budget) && f.used >= f.target()))
    {
        return;
    }
    let now = crate::host::now_ms();
    let released = {
        let mut pools = pools();
        pools[Kind::Card as usize]
            .heaps
            .iter_mut()
            .find(|h| h.as_ref().is_some_and(|h| h.empty() && spare_idle(h.empty_since, now)))
            .and_then(Option::take)
    };
    release(Kind::Card as usize, released);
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
    let placed = unsafe { device.CreatePlacedResource(&heap, at, &desc, state, None, &mut made) };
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
    // SAFETY: a plain call on a live buffer; the host takes a reference of
    // its own, and releases it when it destroys the buffer.
    if unsafe { buffer.SetPrivateDataInterface(&KEY, &unknown) }.is_err() {
        // The piece is given back when `unknown` goes, right here: keep it
        // out of the heap instead, so that nothing else is placed in it
        // while this buffer lives.
        std::mem::forget(unknown);
        COUNT[2].fetch_add(1, Ordering::Relaxed);
    }
    // Counted while taken; a lost piece stays counted, as it stays taken.
    crate::hostmem::piece(pool, kind.place(), len);
    COUNT[0].fetch_add(1, Ordering::Relaxed);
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
    // Ray tracing's fixed chunks in heaps of their own (vodka ec760fe /
    // LarpCity #5692, 2026-12-11; `CMAC_FIXED_TILE_HEAPS`).
    let kind = if fixed_tile_heaps_on() { fixed_kind(kind, pool, len) } else { kind };
    let (heap, number, at) = take(device, kind, len)?;
    crate::hostmem::piece(pool, kind.place(), len);
    Some(Tiles { heap, number, at, len, kind, pool })
}

/// The kind a chunk of `len` bytes for `pool` asked of `kind` is taken from:
/// the card's chunks of ray tracing (the structures' and positions' pool's,
/// `crate::sparse`, which never move) go to heaps of their own of
/// [`FIXED_TILE_HEAP`]; the rest as asked. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) ec760fe, LarpCity #5692 (`15e0c686`); 2026-12-11.
fn fixed_kind(kind: Kind, pool: crate::hostmem::Pool, len: u64) -> Kind {
    match kind {
        Kind::Card if matches!(pool, crate::hostmem::Pool::RayTracing) && len <= FIXED_TILE_HEAP => {
            Kind::CardTilesFixed
        }
        kind => kind,
    }
}

/// The kind a ray tracing structure slab of `size` bytes is placed in;
/// `None`: a committed buffer. `own`: a slab with a single long-lived
/// occupant, committed even at exactly [`FIXED_TILE_HEAP`].
///
/// What: with `CMAC_RT_SLAB_HEAPS=1`, a shared slab of exactly
/// [`FIXED_TILE_HEAP`] (4 MiB) goes to [`Kind::CardTilesFixed`], a 4 MiB
/// heap of its own, instead of the card's 128 MiB buffer heaps.
/// Why: a long-lived slab among the frame's buffers keeps its 128 MiB heap
/// from emptying and going back, as the fixed tiles did (see
/// [`FIXED_TILE_HEAP`]). Case: only structure slabs; a scratch buffer or
/// other block of the same size still asks for [`Kind::Card`].
/// Opt-in: unset or any other value keeps the default (always
/// [`Kind::Card`], as before); it does not depend on
/// `CMAC_FIXED_TILE_HEAPS`. Budgets are unchanged: the piece is charged to
/// its pool by [`buffer`] and given back when the host destroys the buffer,
/// as for every placed buffer. Callers must still opt in (`crate::rt`).
/// Ported from vodka (GPL-3.0-or-later) v0.7.7, tag commit 6a4f304
/// (`rt_slab_kind`/`slab_kind`), there default on; 2026-12-17.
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

/// [`rt_slab_kind`] with its switch given (testable). From vodka
/// (GPL-3.0-or-later) v0.7.7, 6a4f304 `slab_kind`; 2026-12-17.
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
/// start, pieces lost, heaps held, heaps released since the start.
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
        assert_eq!(placement_size(Kind::Card, MOST, false, false), Some(HEAP));
        assert_eq!(placement_size(Kind::Card, MOST, true, false), Some(SMALL_CARD_HEAP));
        // The trial wins over the medium heaps (tequila 362809a, 2026-12-20).
        assert_eq!(placement_size(Kind::Card, MOST, true, true), Some(SMALL_CARD_HEAP));
        assert_eq!(placement_size(Kind::Card, MOST, false, true), Some(MEDIUM_CARD_HEAP));
        for invalid in [0, STEP - 1, MOST + STEP, u64::MAX] {
            assert_eq!(placement_size(Kind::Card, invalid, true, false), None);
            assert_eq!(placement_size(Kind::Card, invalid, false, true), None);
        }
        for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
            assert_eq!(placement_size(kind, STEP, true, true), Some(HEAP));
        }
        assert_eq!(placement_size(Kind::CardTilesFixed, FIXED_TILE_HEAP, true, true), Some(FIXED_TILE_HEAP));
        assert_eq!(placement_size(Kind::CardTilesFixed, FIXED_TILE_HEAP + STEP, true, true), None);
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

    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 4880fc4 (2026-12-10):
    /// a spare is idle only after five seconds empty.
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
        let next_due = failed_at + HEAP_RETRY_DELAY;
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
            // (2026-12-11, round 3 upstream sync: this tree's heaps also
            // carry vodka 4880fc4's `empty_since`.)
            // (2026-12-11: and vodka ec760fe's `size`.)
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
        let next_due = first_due + HEAP_RETRY_DELAY;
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

    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) ec760fe, v0.6.0 wave 1
    /// (LarpCity #5692), 2026-12-11: ray tracing's fixed chunks take small
    /// card heaps of their own; geometry's and larger ones keep the card's
    /// buffer heaps.
    #[test]
    fn fixed_chunks_have_small_card_heaps_of_their_own() {
        assert!(Kind::CardTilesFixed.on_card() && Kind::Card.on_card());
        assert!(!Kind::Upload.on_card() && !Kind::ReadBack.on_card() && !Kind::Shared.on_card());
        assert!(matches!(Kind::CardTilesFixed.place(), crate::hostmem::Place::Card));
        assert_eq!(Kind::CardTilesFixed as usize, KINDS - 1);
        for kind in [Kind::Card, Kind::Upload, Kind::ReadBack, Kind::Shared, Kind::CardTilesFixed] {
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

    /// `CMAC_RT_SLAB_HEAPS` (2026-12-17; tests after vodka (GPL-3.0-or-later)
    /// v0.7.7, 6a4f304): a shared 4 MiB structure slab goes to a fixed heap
    /// only when opted in.
    #[test]
    fn a_ray_tracing_slab_goes_to_a_fixed_heap_only_when_opted_in() {
        assert_eq!(slab_kind(FIXED_TILE_HEAP, false, true), Some(Kind::CardTilesFixed));
        assert_eq!(slab_kind(FIXED_TILE_HEAP, false, false), Some(Kind::Card));
        // The slab fills its heap exactly, so it is one whole piece of it.
        assert_eq!(piece_len(FIXED_TILE_HEAP), Some(heap_size_of(Kind::CardTilesFixed)));
    }

    /// A slab of its own is committed when opted in, in the card heaps as
    /// before otherwise (vodka v0.7.7, 6a4f304; 2026-12-17).
    #[test]
    fn a_slab_of_its_own_is_committed_only_when_opted_in() {
        for size in [(2 << 20) + 256, FIXED_TILE_HEAP, 9 << 20] {
            assert_eq!(slab_kind(size, true, true), None);
            assert_eq!(slab_kind(size, true, false), Some(Kind::Card));
        }
    }

    /// Other sizes keep the card heaps, switch on or off (vodka v0.7.7,
    /// 6a4f304; 2026-12-17).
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
}
