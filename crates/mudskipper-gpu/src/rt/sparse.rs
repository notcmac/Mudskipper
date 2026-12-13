//! Host ray tracing's card memory (`plan-dxr-port.md`, phase 4):
//! the blocks the title's structures are built in, the positions' pool and
//! the prebuilt structures' slabs. Only the memory: the builds that fill it
//! are `super::builds`'.
//!
//! Off unless `MUD_RT_HOST=1`, and then only on an AMD card with DXR tier
//! 1.1 ([`on`]); with it off nothing here is made, and the counts the room
//! line and the recorder read stay 0.
//!
//! **Reserved buffers** ([`Sparse`], ported from larp `larp-gpu\src\sparse.rs`):
//! a D3D12 reserved buffer (`CreateReservedResource`) has its whole size of
//! card addresses, so the addresses the title holds never change, and card
//! memory is mapped into it chunk by chunk where it is used
//! (`UpdateTileMappings`, on the queue). A chunk is whole tiles of 64 KiB:
//! one tile for a block of structures ([`BLOCK_CHUNK`]), 1 MiB for the
//! positions' pool ([`POOL_CHUNK`]). Its memory is a piece of a buffer-only
//! heap ([`super::pool`]). Reserved resources need tiled resources tier 1;
//! below it, or where one cannot be made, a block is made whole (a
//! committed buffer).
//!
//! Mappings start NULL and on tier 1 "GPU reads or writes to NULL mappings
//! are undefined": what uses bytes of a buffer holds a [`Span`] of them.
//! Each chunk the span touches counts one more user, and a chunk with no
//! memory takes its piece at once, so a want of memory is known where the
//! work can still be refused. A chunk is unmapped (no memory), taken (its
//! piece, the mapping not yet sent) or mapped. A taken chunk whose users go
//! to none gives its piece back at once; a mapped chunk with no user for
//! [`IDLE_US`] (2 s) is mapped to NULL at the next [`send`], and its piece
//! goes back once the submissions then running have finished
//! (`crate::host::retire`): a structure freed and another built in its
//! place a frame later costs no queue operation.
//!
//! The DXR specification's "Acceleration structure memory restrictions": a
//! tile mapped into a structure buffer and another buffer at once is an
//! error, and mapping a tile into or out of a structure buffer invalidates
//! its contents. So a piece is in one buffer at a time (back in the heaps
//! only after its mapping to NULL has run), and a chunk is mapped before
//! the first build into it and unmapped only with no user.
//!
//! [`send`] is called with the queue the lists that use the spans run on,
//! ahead of them (at submission, `super::builds::sent`, as `crate::tiles`
//! maps textures' levels): every taken chunk is mapped, every idle one and every
//! chunk of a buffer that ended is mapped to NULL.
//!
//! **Residency and room**: every heap and whole buffer here is set to the
//! high residency priority (`crate::vram::keep_first`) and noted in the
//! ledger. Their bytes are in what the system counts as used, so the room
//! line sees them; what the positions' pool may still take beyond the
//! heaps' free memory is kept as room ([`room_kept`],
//! `crate::resource::targets_room_kept`): textures never lose room to it
//! uncounted. [`card_bytes`] is the recorder's "ray tracing structures".
//!
//! Lock order: [`BLOCKS`], [`SLABS`] and [`POSITIONS`] are never held two at
//! once; [`SPARSE`] may be taken under any of them (the pool made under
//! [`POSITIONS`]' lock makes its reserved buffer) and never before one, and
//! a span is taken or dropped with them let go. Under [`SPARSE`] only the
//! heaps' lock is taken (`super::pool`).
//!
//! The API is the builds' (`super::builds`, phase 5); the positions' pool
//! holds the bottom levels' copies of positions and the top levels'
//! instance arrays (phase 6), which the replacements that read positions
//! bind.

#![allow(dead_code, reason = "some counts and accessors are only the tests'")]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

use super::pool::{Piece, Runs, TILE};

/// A chunk of a block of the title's structure memory: one tile (where the
/// title's allocators put a structure in a block is not known).
pub(crate) const BLOCK_CHUNK: u64 = TILE;

/// A chunk of the positions' pool: its ranges are taken first fit, so what
/// is in use lies low, and a chunk of several tiles is mapped in one go.
pub(crate) const POOL_CHUNK: u64 = 1 << 20;

/// `MUD_RT_HELD_TRIM` (on by default since 2026-12-13 (the user's fast drive
/// with the memory set: no collapse; the user: make what we have right now
/// default); `0` or `off` turns it off; A/B-able with `MUD_AB`; 2026-12-12):
/// host ray tracing's structure memory no level holds is cut where it is
/// slack (drive C, 2026-12-11: 1.1 GB of 1.65 GB): the positions' pool is
/// mapped in chunks of one tile instead of [`POOL_CHUNK`] ([`pool_chunk`]:
/// its in-use 294 MB held 355), the work buffers are sized in quarter steps
/// and at most 16 MB of idle ones kept (`super::work`, 260 MB), and the slab
/// moves empty shared slabs under three quarters full, eight at a time
/// (`super::builds`), and what a list holds for its builds is let go once
/// the list has run, not at its reset after the burial lag
/// (`super::work::release_after_run`; drive D, 2026-12-12: ended levels'
/// slab ranges held 1 to 30 s, up to 640 MB, while driving). Nothing in use
/// or in flight is freed: memory goes the
/// ways it always did (a chunk unmapped once idle and its piece back after
/// the unmapping ran, a buffer after the submissions running), and a moved
/// structure is a clone taken once its copy has run. The same builds.
pub(crate) fn held_trim() -> bool {
    if let Some(on) = crate::ab::pick("MUD_RT_HELD_TRIM") {
        return on;
    }
    held_trim_at_start()
}

/// [`held_trim`] as the run started (the switch alone): what is set up once,
/// the positions' pool's chunk, follows it.
fn held_trim_at_start() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        // (on by default since 2026-12-13 (the user's fast drive with the memory set: no collapse; the user: make what we have right now default); `0` or `off` turns it off.)
        let on = held_trim_of(std::env::var("MUD_RT_HELD_TRIM").ok().as_deref()) || crate::ab::bit("MUD_RT_HELD_TRIM").is_some();
        if on {
            tracing::info!("host ray tracing: structure memory slack trimmed (MUD_RT_HELD_TRIM)");
        }
        on
    })
}

/// [`held_trim`] for the variable's text: on unless `0` or `off`. Pure.
fn held_trim_of(value: Option<&str>) -> bool {
    crate::switch::on_unless_off(value)
}

/// The positions' pool's chunk: one tile with [`held_trim`] at the start,
/// else [`POOL_CHUNK`].
pub(crate) fn pool_chunk() -> u64 {
    if held_trim_at_start() { BLOCK_CHUNK } else { POOL_CHUNK }
}

/// A slab of prebuilt structures: they are ranges of it on 256 bytes
/// (D3D12's alignment of a structure), so a structure costs its own bytes
/// and not the 64 KiB a buffer of its own is placed on.
pub(crate) const SLAB: u64 = 4 << 20;

/// A prebuilt structure over this many bytes has a slab of its own, of its
/// size: one over half a slab would leave the rest to smaller ones only.
pub(crate) const SLAB_OWN: u64 = SLAB / 2;

/// How long a mapped chunk stands with no user before it is unmapped, in
/// microseconds.
pub(crate) const IDLE_US: u64 = 2_000_000;

/// The positions' pool by default, MiB; on a card of 16 GB or less
/// [`POSITIONS_MB_16GB`].
pub(crate) const POSITIONS_MB: u64 = 512;
pub(crate) const POSITIONS_MB_16GB: u64 = 256;

/// A card under this much memory is a "16 GB or less" one (a 16 GB card
/// tells a little under 16 GiB).
const CARD_16GB: u64 = 17 << 30;

/// The state structure buffers live in.
const STRUCTURES: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE;

// ---- the switch ----

/// Whether host ray tracing's structure memory is made: `MUD_RT_HOST=1`, a
/// host device on an AMD card, DXR tier 1.1 or later (`super::hardware`).
/// Asked once; with the switch unset nothing else is asked or made.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if !crate::switch::on("MUD_RT_HOST") {
            return false;
        }
        let Some(host) = crate::host::host() else {
            tracing::warn!("MUD_RT_HOST=1: no host device; host ray tracing stays off");
            return false;
        };
        if !super::hardware() {
            tracing::warn!("MUD_RT_HOST=1: the card has no DXR tier 1.1; host ray tracing stays off");
            return false;
        }
        if !crate::indirect::amd(&host.device) {
            tracing::warn!("MUD_RT_HOST=1: host ray tracing is for AMD cards only (NVIDIA cards have larp's); it stays off");
            return false;
        }
        let tier = tiled_tier(&host.device);
        let pool = positions_bytes().map_or_else(|| "none (a card of 10 GB or less)".to_owned(), |b| format!("{} MiB", b >> 20));
        tracing::info!(
            tiled_resources_tier = tier,
            reserved = tier >= D3D12_TILED_RESOURCES_TIER_1.0,
            positions_pool = %pool,
            "host ray tracing's structure memory (MUD_RT_HOST=1): blocks in 64 KiB chunks mapped where used, \
             unmapped after 2 s idle; prebuilt structures in 4 MiB slabs; the positions' pool in 1 MiB chunks \
             (MUD_RT_POSITIONS_MB)"
        );
        true
    })
}

/// The positions' pool's bytes for this card: `MUD_RT_POSITIONS_MB`, else
/// [`positions_mb`]'s default; `None` on a small card.
pub(crate) fn positions_bytes() -> Option<u64> {
    static BYTES: OnceLock<Option<u64>> = OnceLock::new();
    *BYTES.get_or_init(|| {
        let card = crate::host::host().and_then(|h| card_memory(&h.device));
        positions_mb(std::env::var("MUD_RT_POSITIONS_MB").ok().as_deref(), card, crate::fit::small_card()).map(|mb| mb << 20)
    })
}

/// The positions' pool in MiB: `var` (`MUD_RT_POSITIONS_MB`, 1 to 4095: a
/// pool offset is a dword), else [`POSITIONS_MB`], or [`POSITIONS_MB_16GB`]
/// on a card of `card` bytes of 16 GB or less. `None` on a `small` card
/// (`crate::fit::small_card`, 10 GB or less): not there until tested there.
pub(crate) fn positions_mb(var: Option<&str>, card: Option<u64>, small: bool) -> Option<u64> {
    if small {
        return None;
    }
    let asked = var.and_then(|v| v.trim().parse::<u64>().ok()).filter(|mb| (1..4096).contains(mb));
    Some(asked.unwrap_or(if card.is_some_and(|c| c < CARD_16GB) { POSITIONS_MB_16GB } else { POSITIONS_MB }))
}

/// The card's own memory (`DXGI_ADAPTER_DESC1::DedicatedVideoMemory`) of
/// `device`'s adapter.
fn card_memory(device: &ID3D12Device) -> Option<u64> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4};
    // SAFETY: plain queries.
    unsafe {
        CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter1>(device.GetAdapterLuid()))
            .and_then(|a| a.GetDesc1())
            .ok()
            .map(|d| d.DedicatedVideoMemory as u64)
    }
}

/// The device's tiled resources tier, asked once (-1: not yet).
static TIER: AtomicI32 = AtomicI32::new(-1);

fn tiled_tier(device: &ID3D12Device) -> i32 {
    let known = TIER.load(Ordering::Relaxed);
    if known >= 0 {
        return known;
    }
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS, (&raw mut options).cast(), size_of_val(&options) as u32)
    };
    let tier = if asked.is_ok() { options.TiledResourcesTier.0.max(0) } else { 0 };
    TIER.store(tier, Ordering::Relaxed);
    tier
}

// ---- counts ----

/// What a buffer is for, for the counts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub(crate) enum Class {
    /// The positions' pool.
    Positions = 0,
    /// Blocks of the title's structure memory.
    Structures = 1,
    /// Slabs of prebuilt structures (always whole).
    Prebuilt = 2,
    /// The builds' own buffers (`super::work`): scratch, decoded inputs,
    /// rewritten instances, the empty top level (always whole).
    Work = 3,
}

const CLASSES: usize = 4;

/// Per [`Class`]: reserved buffers alive, their bytes, bytes of chunks with
/// memory, chunks mapped; whole buffers alive and their bytes; spans refused
/// for want of memory since the start; chunks mapped and unmapped since the
/// start.
static BUFFERS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static RESERVED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static HELD: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static MAPPED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static WHOLE: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static WHOLE_BYTES: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
/// Per [`Class`]: the most whole bytes alive at once since the start.
static WHOLE_MOST: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static REFUSED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static MAPS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static UNMAPS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];

/// A class's counts.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ClassTotals {
    pub(crate) reserved_buffers: u64,
    pub(crate) reserved_bytes: u64,
    pub(crate) held: u64,
    pub(crate) mapped_chunks: u64,
    pub(crate) whole_buffers: u64,
    pub(crate) whole_bytes: u64,
    /// The most whole bytes alive at once since the start.
    pub(crate) whole_most: u64,
    pub(crate) refused: u64,
    pub(crate) maps: u64,
    pub(crate) unmaps: u64,
}

/// Everything at once, for a report.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Totals {
    /// The device's tiled resources tier (0: none, or not asked yet).
    pub(crate) tiled_tier: i32,
    /// The heaps' bytes, and of them given out as chunks' memory.
    pub(crate) heaps: u64,
    pub(crate) heaps_given: u64,
    /// By [`Class`].
    pub(crate) classes: [ClassTotals; CLASSES],
    /// The positions' pool: its bytes, in use now, the most in use.
    pub(crate) pool: [u64; 3],
    /// Prebuilt structures: ranges alive, their bytes, slabs, their bytes.
    pub(crate) slabs: [u64; 4],
    /// The shared slabs (not one structure's own) by how full they are: under
    /// a quarter, a half, three quarters, and the rest.
    pub(crate) slab_fill: [u64; 4],
}

pub(crate) fn totals() -> Totals {
    let get = |a: &[AtomicU64; CLASSES], i: usize| a[i].load(Ordering::Relaxed);
    let classes = std::array::from_fn(|i| ClassTotals {
        reserved_buffers: get(&BUFFERS, i),
        reserved_bytes: get(&RESERVED, i),
        held: get(&HELD, i),
        mapped_chunks: get(&MAPPED, i),
        whole_buffers: get(&WHOLE, i),
        whole_bytes: get(&WHOLE_BYTES, i),
        whole_most: get(&WHOLE_MOST, i),
        refused: get(&REFUSED, i),
        maps: get(&MAPS, i),
        unmaps: get(&UNMAPS, i),
    });
    let pool = lock(&POSITIONS).as_ref().map_or([0; 3], |p| [p.ranges.size, p.ranges.used, p.ranges.most]);
    let (slabs, slab_fill) = {
        let s = lock(&SLABS);
        let fill = fill_quarters(s.by_id.values().filter(|b| b.len == SLAB).map(|b| b.used));
        ([s.leases, s.leased, s.by_id.len() as u64, s.by_id.values().map(|b| b.len).sum()], fill)
    };
    Totals {
        tiled_tier: TIER.load(Ordering::Relaxed).max(0),
        heaps: super::pool::heap_bytes(),
        heaps_given: super::pool::given_bytes(),
        classes,
        pool,
        slabs,
        slab_fill,
    }
}

/// The card's memory host ray tracing holds now: its heaps and its whole
/// buffers (the recorder's "ray tracing structures"). 0 with it off.
pub(crate) fn card_bytes() -> u64 {
    let whole: u64 = WHOLE_BYTES.iter().map(|b| b.load(Ordering::Relaxed)).sum();
    super::pool::heap_bytes().saturating_add(whole)
}

/// The card's memory host ray tracing may still take that the system does
/// not count as used yet: the reserved positions' pool's bytes without
/// memory, less the free memory of the heaps already made. The room line
/// counts it as used (`crate::resource::targets_room_kept`), so the texture
/// queue stops short of it instead of the pool taking it from textures
/// uncounted. (A block of structures takes its memory chunk by chunk as the
/// title builds into it: those bytes are counted as they are mapped.) Only
/// atomics: cheap, and 0 with host ray tracing off.
pub(crate) fn room_kept() -> u64 {
    // Switch unset nothing is reserved in the game; in tests another
    // thread's pool (`POOL_HERE`) is not this thread's.
    if !on() && !pool_in_tests() {
        return 0;
    }
    let p = Class::Positions as usize;
    let unbacked = RESERVED[p].load(Ordering::Relaxed).saturating_sub(HELD[p].load(Ordering::Relaxed));
    if unbacked == 0 {
        return 0;
    }
    let spare = super::pool::heap_bytes().saturating_sub(super::pool::given_bytes());
    unbacked.saturating_sub(spare)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- whole buffers ----

/// A committed buffer on the card counted in its class's whole bytes, let go
/// (after the submissions running) when dropped.
pub(crate) struct Whole {
    resource: ID3D12Resource,
    bytes: u64,
    class: Class,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Whole {}
// SAFETY: as above.
unsafe impl Sync for Whole {}

impl Whole {
    /// A device-local buffer of `size` bytes with unordered access in
    /// `state`, at the high residency priority, noted in the ledger.
    pub(crate) fn new(device: &ID3D12Device, size: u64, state: D3D12_RESOURCE_STATES, class: Class) -> Option<Whole> {
        let desc = buffer_desc(size);
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a buffer.
        let r = unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) };
        let Some(resource) = r.as_ref().ok().and(made) else {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(error = ?r.err(), size, "host ray tracing: a buffer could not be made (said once)"));
            return None;
        };
        let bytes = crate::ledger::buffer_bytes(size);
        crate::vram::keep_first(device, &resource);
        static SLOT: OnceLock<usize> = OnceLock::new();
        crate::ledger::note(&resource, crate::ledger::slot_in(&SLOT, "host ray tracing: whole structure buffers", true), bytes, || {
            format!("a ray tracing buffer ({class:?})")
        });
        WHOLE[class as usize].fetch_add(1, Ordering::Relaxed);
        let now = WHOLE_BYTES[class as usize].fetch_add(bytes, Ordering::Relaxed) + bytes;
        WHOLE_MOST[class as usize].fetch_max(now, Ordering::Relaxed);
        Some(Whole { resource, bytes, class })
    }

    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// Its bytes as counted (the buffer's on D3D12's step).
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl Drop for Whole {
    fn drop(&mut self) {
        WHOLE[self.class as usize].fetch_sub(1, Ordering::Relaxed);
        WHOLE_BYTES[self.class as usize].fetch_sub(self.bytes, Ordering::Relaxed);
        crate::host::retire_resource(self.resource.clone());
    }
}

/// A buffer of `width` bytes (at least 1) with unordered access.
pub(crate) fn buffer_desc(width: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: width.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    }
}

// ---- reserved buffers ----

/// A reserved buffer, mapped where it is used. Its memory is let go when
/// the last holder drops it: the owner and every [`Span`] of it.
pub(crate) struct Sparse {
    id: u64,
    resource: ID3D12Resource,
    width: u64,
    chunk: u64,
    class: Class,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Sparse {}
// SAFETY: as above.
unsafe impl Sync for Sparse {}

/// Chunks `first` to `last` of a [`Sparse`] in use: mapped from the next
/// [`send`] on, and not unmapped while the span is held. A span of a whole
/// buffer holds nothing.
pub(crate) struct Span {
    sparse: Option<Arc<Sparse>>,
    first: u32,
    last: u32,
}

/// A chunk with memory: its users, its piece, whether its mapping was sent,
/// and since when it has had no user ([`crate::host::now_us`]).
struct Chunk {
    users: u32,
    piece: Piece,
    mapped: bool,
    idle_at: Option<u64>,
}

/// A buffer alive: its chunks with memory, by index. `dead`: its owner and
/// spans are gone; its mapped chunks are mapped to NULL at the next
/// [`send`], then it goes.
struct Entry {
    resource: ID3D12Resource,
    chunk: u64,
    width: u64,
    class: Class,
    chunks: BTreeMap<u32, Chunk>,
    dead: bool,
}

/// The buffers alive and the work for the next [`send`]: chunks taken (to
/// be mapped), chunks whose last user went (by that time, oldest first; one
/// used again since is passed over), and buffers ended with chunks mapped.
struct Registry {
    buffers: BTreeMap<u64, Entry>,
    next: u64,
    to_map: BTreeSet<(u64, u32)>,
    idle: VecDeque<(u64, u64, u32)>,
    dead: Vec<u64>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Registry {}

static SPARSE: Mutex<Registry> =
    Mutex::new(Registry { buffers: BTreeMap::new(), next: 0, to_map: BTreeSet::new(), idle: VecDeque::new(), dead: Vec::new() });

fn registry() -> std::sync::MutexGuard<'static, Registry> {
    lock(&SPARSE)
}

/// Whether [`send`] has work: set under [`SPARSE`]'s lock, read without it.
static PENDING: AtomicBool = AtomicBool::new(false);

/// The chunks (first, last) of a buffer of `width` bytes on `chunk` that
/// the `len` bytes at `at` touch; `None` past its end.
pub(crate) fn chunks_of(at: u64, len: u64, width: u64, chunk: u64) -> Option<(u32, u32)> {
    if at >= width || chunk == 0 {
        return None;
    }
    let end = at.saturating_add(len.max(1)).min(width);
    Some(((at / chunk) as u32, ((end - 1) / chunk) as u32))
}

impl Sparse {
    /// A reserved buffer of `size` bytes (on `chunk`, whole tiles) starting
    /// in `state`, with unordered access, nothing mapped. `None` below tiled
    /// resources tier 1 or where it cannot be made (said once): the caller
    /// makes the buffer whole.
    pub(crate) fn new(size: u64, chunk: u64, state: D3D12_RESOURCE_STATES, class: Class) -> Option<Arc<Sparse>> {
        let host = crate::host::host()?;
        if tiled_tier(&host.device) < D3D12_TILED_RESOURCES_TIER_1.0 || chunk == 0 || !chunk.is_multiple_of(TILE) {
            return None;
        }
        let width = size.max(1).next_multiple_of(chunk);
        if width / chunk > u64::from(u32::MAX) {
            return None;
        }
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a buffer.
        let r = unsafe { host.device.CreateReservedResource(&buffer_desc(width), state, None, &mut made) };
        let Some(resource) = r.as_ref().ok().and(made) else {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(error = ?r.err(), size, "host ray tracing: a reserved buffer could not be made: made whole instead (said once)");
            });
            return None;
        };
        let id = {
            let mut r = registry();
            let id = r.next;
            r.next += 1;
            r.buffers.insert(id, Entry { resource: resource.clone(), chunk, width, class, chunks: BTreeMap::new(), dead: false });
            id
        };
        BUFFERS[class as usize].fetch_add(1, Ordering::Relaxed);
        RESERVED[class as usize].fetch_add(width, Ordering::Relaxed);
        Some(Arc::new(Sparse { id, resource, width, chunk, class }))
    }

    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// Its bytes (the size asked for, on its chunk).
    pub(crate) fn width(&self) -> u64 {
        self.width
    }

    /// A span of the `len` bytes at `at`: every chunk they touch counts a
    /// user more, and one with no memory takes a piece of a heap now.
    /// `None` (counted, said once) where a piece cannot be had: nothing is
    /// taken. `None` too for bytes past its end.
    pub(crate) fn span(self: &Arc<Self>, at: u64, len: u64) -> Option<Span> {
        let (first, last) = chunks_of(at, len, self.width, self.chunk)?;
        let host = crate::host::host()?;
        let mut r = registry();
        let entry = r.buffers.get_mut(&self.id)?;
        let mut taken = Vec::new();
        for c in first..=last {
            if let Some(k) = entry.chunks.get_mut(&c) {
                k.users += 1;
                k.idle_at = None;
                continue;
            }
            match super::pool::take(&host.device, self.chunk) {
                Some(piece) => {
                    entry.chunks.insert(c, Chunk { users: 1, piece, mapped: false, idle_at: None });
                    taken.push(c);
                    HELD[self.class as usize].fetch_add(self.chunk, Ordering::Relaxed);
                }
                None => {
                    if c > first {
                        release(&mut r, self.id, first, c - 1);
                    }
                    REFUSED[self.class as usize].fetch_add(1, Ordering::Relaxed);
                    static SAID: std::sync::Once = std::sync::Once::new();
                    SAID.call_once(|| {
                        tracing::warn!(
                            bytes = self.chunk,
                            "host ray tracing: no heap memory for a chunk of a reserved buffer: what would use it is refused (said once, counted)"
                        );
                    });
                    return None;
                }
            }
        }
        if !taken.is_empty() {
            r.to_map.extend(taken.into_iter().map(|c| (self.id, c)));
            PENDING.store(true, Ordering::Release);
        }
        Some(Span { sparse: Some(self.clone()), first, last })
    }

    /// Its chunks with memory and of them those mapped (for tests).
    #[cfg(test)]
    fn chunk_state(&self) -> (usize, usize) {
        let r = registry();
        r.buffers.get(&self.id).map_or((0, 0), |e| (e.chunks.len(), e.chunks.values().filter(|k| k.mapped).count()))
    }
}

impl Drop for Sparse {
    /// Its chunks that are not mapped give their pieces back now; those
    /// mapped are mapped to NULL at the next [`send`], and the buffer goes
    /// then. (No span of it is left: each holds it.)
    fn drop(&mut self) {
        let ended = {
            let mut r = registry();
            let Some(entry) = r.buffers.get_mut(&self.id) else { return };
            let before = entry.chunks.len() as u64;
            entry.chunks.retain(|_, k| k.mapped);
            let freed = before - entry.chunks.len() as u64;
            HELD[self.class as usize].fetch_sub(freed * self.chunk, Ordering::Relaxed);
            if entry.chunks.is_empty() {
                RESERVED[self.class as usize].fetch_sub(self.width, Ordering::Relaxed);
                BUFFERS[self.class as usize].fetch_sub(1, Ordering::Relaxed);
                r.buffers.remove(&self.id).map(|e| e.resource)
            } else {
                entry.dead = true;
                r.dead.push(self.id);
                PENDING.store(true, Ordering::Release);
                None
            }
        };
        // (a submission running now may have used it)
        if let Some(resource) = ended {
            crate::host::retire_resource(resource);
        }
    }
}

impl Span {
    /// Its chunks: the buffer's id, the first and the last (`None` for a
    /// whole buffer).
    pub(crate) fn chunks(&self) -> Option<(u64, u32, u32)> {
        self.sparse.as_ref().map(|s| (s.id, self.first, self.last))
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(s) = &self.sparse {
            release(&mut registry(), s.id, self.first, self.last);
        }
    }
}

/// Chunks `first` to `last` of buffer `id` count a user less (under
/// [`SPARSE`]'s lock). One left with none gives its piece back if it is not
/// mapped (nothing on a queue maps it), else stands idle from now.
fn release(r: &mut Registry, id: u64, first: u32, last: u32) {
    let Registry { buffers, to_map, idle, .. } = r;
    let Some(entry) = buffers.get_mut(&id) else { return };
    let now = crate::host::now_us();
    for c in first..=last {
        let Some(k) = entry.chunks.get_mut(&c) else { continue };
        k.users = k.users.saturating_sub(1);
        if k.users > 0 {
            continue;
        }
        if k.mapped {
            k.idle_at = Some(now);
            idle.push_back((now, id, c));
            PENDING.store(true, Ordering::Release);
        } else {
            entry.chunks.remove(&c);
            to_map.remove(&(id, c));
            HELD[entry.class as usize].fetch_sub(entry.chunk, Ordering::Relaxed);
        }
    }
}

/// A mapping to send: tiles of `resource` from `tile`, `tiles` of them, to
/// a heap's tiles from the second of `heap`, or to NULL.
struct Op {
    resource: ID3D12Resource,
    tile: u32,
    tiles: u32,
    heap: Option<(ID3D12Heap, u32)>,
}

/// The reserved buffers' queue operations on `queue`, ahead of the lists
/// that use their spans: every taken chunk mapped; every chunk idle for
/// [`IDLE_US`], and every mapped chunk of a buffer that ended, mapped to
/// NULL, its piece going back once the submissions running now have
/// finished (an ended buffer with it). Nothing to do: one atomic load.
pub(crate) fn send(queue: &ID3D12CommandQueue) {
    if PENDING.load(Ordering::Acquire) {
        let _timed = super::spent::time(super::spent::Part::Mappings);
        send_at(queue, crate::host::now_us());
    }
}

/// [`send`] as at `now` (microseconds of [`crate::host::now_us`]).
fn send_at(queue: &ID3D12CommandQueue, now: u64) {
    let (mut maps, mut unmaps) = (Vec::new(), Vec::new());
    let mut back: Vec<Piece> = Vec::new();
    let mut ended: Vec<ID3D12Resource> = Vec::new();
    {
        let mut r = registry();
        let Registry { buffers, to_map, idle, dead, .. } = &mut *r;
        for (id, c) in std::mem::take(to_map) {
            let Some(e) = buffers.get_mut(&id) else { continue };
            let Some(k) = e.chunks.get_mut(&c) else { continue };
            if k.mapped {
                continue;
            }
            k.mapped = true;
            let tiles = (e.chunk / TILE) as u32;
            maps.push(Op { resource: e.resource.clone(), tile: c * tiles, tiles, heap: Some((k.piece.heap().clone(), k.piece.tile())) });
            MAPPED[e.class as usize].fetch_add(1, Ordering::Relaxed);
            MAPS[e.class as usize].fetch_add(1, Ordering::Relaxed);
        }
        while let Some(&(at, id, c)) = idle.front() {
            if at.saturating_add(IDLE_US) > now {
                break;
            }
            idle.pop_front();
            let Some(e) = buffers.get_mut(&id).filter(|e| !e.dead) else { continue };
            if !e.chunks.get(&c).is_some_and(|k| k.mapped && k.users == 0 && k.idle_at == Some(at)) {
                continue;
            }
            let Some(k) = e.chunks.remove(&c) else { continue };
            let tiles = (e.chunk / TILE) as u32;
            unmaps.push(Op { resource: e.resource.clone(), tile: c * tiles, tiles, heap: None });
            back.push(k.piece);
            let class = e.class as usize;
            MAPPED[class].fetch_sub(1, Ordering::Relaxed);
            UNMAPS[class].fetch_add(1, Ordering::Relaxed);
            HELD[class].fetch_sub(e.chunk, Ordering::Relaxed);
        }
        for id in std::mem::take(dead) {
            let Some(e) = buffers.remove(&id) else { continue };
            let (tiles, class) = ((e.chunk / TILE) as u32, e.class as usize);
            for (c, k) in e.chunks {
                unmaps.push(Op { resource: e.resource.clone(), tile: c * tiles, tiles, heap: None });
                back.push(k.piece);
                MAPPED[class].fetch_sub(1, Ordering::Relaxed);
                UNMAPS[class].fetch_add(1, Ordering::Relaxed);
                HELD[class].fetch_sub(e.chunk, Ordering::Relaxed);
            }
            RESERVED[class].fetch_sub(e.width, Ordering::Relaxed);
            BUFFERS[class].fetch_sub(1, Ordering::Relaxed);
            ended.push(e.resource);
        }
        PENDING.store(!to_map.is_empty() || !idle.is_empty() || !dead.is_empty(), Ordering::Release);
    }
    // The unmappings first: a piece given back is never mapped again before
    // its mapping to NULL (it is back only after the submissions running).
    if !unmaps.is_empty() {
        update(queue, &mut unmaps);
    }
    if !maps.is_empty() {
        update(queue, &mut maps);
    }
    // (For a lost device's report: the card addresses mapped and unmapped,
    // `crate::host::loss`.)
    if !maps.is_empty() || !unmaps.is_empty() || !ended.is_empty() {
        crate::host::loss::rt_event(|| {
            let span = |ops: &[Op]| {
                super::builds::event_span(ops.iter().map(|o| {
                    // SAFETY: a plain query of a live buffer.
                    let gpu = unsafe { o.resource.GetGPUVirtualAddress() };
                    (gpu + u64::from(o.tile) * TILE, u64::from(o.tiles) * TILE)
                }))
            };
            format!(
                "structure memory: {} chunks mapped at {}, {} mapped to NULL at {} ({} buffers ended)",
                maps.len(),
                span(&maps),
                unmaps.len(),
                span(&unmaps),
                ended.len()
            )
        });
    }
    // The buffers before their pieces: no buffer left maps a piece given back.
    if !back.is_empty() || !ended.is_empty() {
        crate::host::retire((ended, back));
    }
}

/// `ops` on `queue`: one `UpdateTileMappings` a buffer and heap (to NULL: a
/// buffer).
fn update(queue: &ID3D12CommandQueue, ops: &mut [Op]) {
    let key = |o: &Op| (o.resource.as_raw() as usize, o.heap.as_ref().map_or(0, |h| h.0.as_raw() as usize));
    ops.sort_by_key(key);
    for group in ops.chunk_by(|a, b| key(a) == key(b)) {
        let coords: Vec<D3D12_TILED_RESOURCE_COORDINATE> =
            group.iter().map(|o| D3D12_TILED_RESOURCE_COORDINATE { X: o.tile, Y: 0, Z: 0, Subresource: 0 }).collect();
        let sizes: Vec<D3D12_TILE_REGION_SIZE> =
            group.iter().map(|o| D3D12_TILE_REGION_SIZE { NumTiles: o.tiles, UseBox: false.into(), ..Default::default() }).collect();
        let flags: Vec<D3D12_TILE_RANGE_FLAGS> =
            group.iter().map(|o| if o.heap.is_some() { D3D12_TILE_RANGE_FLAG_NONE } else { D3D12_TILE_RANGE_FLAG_NULL }).collect();
        let offsets: Vec<u32> = group.iter().map(|o| o.heap.as_ref().map_or(0, |h| h.1)).collect();
        let counts: Vec<u32> = group.iter().map(|o| o.tiles).collect();
        let n = group.len() as u32;
        // SAFETY: our queue, a live reserved buffer and heap; arrays of `n`
        // each; the regions lie in the buffer and the heap ranges in the
        // heap (pieces of it).
        unsafe {
            queue.UpdateTileMappings(
                &group[0].resource,
                n,
                Some(coords.as_ptr()),
                Some(sizes.as_ptr()),
                group[0].heap.as_ref().map(|h| &h.0),
                n,
                Some(flags.as_ptr()),
                Some(offsets.as_ptr()),
                Some(counts.as_ptr()),
                D3D12_TILE_MAPPING_FLAG_NONE,
            );
        }
    }
}

// ---- blocks of the title's structure memory ----

/// A block of structure memory: a buffer in the structures' state named by
/// its card address. A reserved buffer in chunks of [`BLOCK_CHUNK`] mapped
/// where structures lie ([`Block::span`]); a whole one below tiled
/// resources tier 1 or where a reserved one cannot be made.
pub(crate) struct Block {
    resource: ID3D12Resource,
    sparse: Option<Arc<Sparse>>,
    _whole: Option<Whole>,
    len: u64,
    width: u64,
    gpu: u64,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Block {}
// SAFETY: as above.
unsafe impl Sync for Block {}

impl Block {
    /// A block of `len` bytes. `None` where no buffer could be made.
    pub(crate) fn new(len: u64) -> Option<Block> {
        let host = crate::host::host()?;
        let (resource, sparse, whole) = match Sparse::new(len, BLOCK_CHUNK, STRUCTURES, Class::Structures) {
            Some(s) => (s.resource().clone(), Some(s), None),
            None => {
                let w = Whole::new(&host.device, len, STRUCTURES, Class::Structures)?;
                (w.resource.clone(), None, Some(w))
            }
        };
        crate::host::name(&resource, || "host ray tracing: a block of structure memory".into());
        // SAFETY: a live buffer.
        let (gpu, width) = unsafe { (resource.GetGPUVirtualAddress(), resource.GetDesc().Width) };
        Some(Block { resource, sparse, _whole: whole, len, width, gpu })
    }

    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// Its card address.
    pub(crate) fn gpu(&self) -> u64 {
        self.gpu
    }

    /// The bytes asked for, and the buffer's.
    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    pub(crate) fn width(&self) -> u64 {
        self.width
    }

    /// Whether it is a reserved buffer (else whole).
    pub(crate) fn reserved(&self) -> bool {
        self.sparse.is_some()
    }

    /// The `len` bytes at `at` in use (a structure built there): their
    /// chunks mapped from the next [`send`], and kept while the span lives.
    /// A whole block's span holds nothing. `None` past its end or where no
    /// memory could be had.
    pub(crate) fn span(&self, at: u64, len: u64) -> Option<Span> {
        match &self.sparse {
            Some(s) => s.span(at, len),
            None => (at < self.width).then_some(Span { sparse: None, first: 0, last: 0 }),
        }
    }
}

/// The blocks alive by card address ([`allocate`]).
static BLOCKS: Mutex<BTreeMap<u64, Arc<Block>>> = Mutex::new(BTreeMap::new());

/// In place of the title's allocation of `len` bytes of structure memory: a
/// block, by its card address. `None` with host ray tracing off ([`on`]) or
/// where no buffer could be made.
pub(crate) fn allocate(len: u64) -> Option<(u64, Arc<Block>)> {
    if !on() {
        return None;
    }
    register(len)
}

/// [`allocate`] without asking [`on`]: for the builds' tests, which make
/// blocks on the card with the switch unset (`super::builds`).
pub(crate) fn register(len: u64) -> Option<(u64, Arc<Block>)> {
    let block = Arc::new(Block::new(len)?);
    let gpu = block.gpu();
    lock(&BLOCKS).insert(gpu, block.clone());
    Some((gpu, block))
}

/// In place of the title's free of the block at `gpu`: it goes once its
/// last holder (a span of it, a list) lets it go. Whether it was one.
pub(crate) fn free(gpu: u64) -> bool {
    let gone = lock(&BLOCKS).remove(&gpu);
    gone.is_some()
}

/// The block an address lies in, and the address's offset in it.
pub(crate) fn block_at(gpu: u64) -> Option<(Arc<Block>, u64)> {
    let blocks = lock(&BLOCKS);
    let (&start, b) = blocks.range(..=gpu).next_back()?;
    (gpu - start < b.width).then(|| (b.clone(), gpu - start))
}

// ---- prebuilt structures' slabs ----

/// A whole buffer in the structures' state that prebuilt structures lie in,
/// several to it, each a range on 256 bytes ([`Lease`]).
struct Slab {
    whole: Whole,
    gpu: u64,
    len: u64,
    free: Runs,
    used: u64,
}

/// The slabs by the order they were made in, which is the order a range is
/// looked for in: the oldest fill first, the newest empty and go first.
struct Slabs {
    by_id: BTreeMap<u64, Slab>,
    next: u64,
    leases: u64,
    leased: u64,
}

static SLABS: Mutex<Slabs> = Mutex::new(Slabs { by_id: BTreeMap::new(), next: 0, leases: 0, leased: 0 });

/// A prebuilt structure of `size` bytes: its bytes on 256, and the bytes of
/// a new slab made for it (a slab of its own over [`SLAB_OWN`]).
pub(crate) fn slab_len(size: u64) -> (u64, u64) {
    let len = size.max(1).next_multiple_of(256);
    (len, if len > SLAB_OWN { len } else { SLAB })
}

/// A prebuilt structure's range of a slab: free again when dropped (a slab
/// left empty goes after the submissions running).
pub(crate) struct Lease {
    slab: u64,
    at: u64,
    len: u64,
    resource: ID3D12Resource,
    gpu: u64,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Lease {}
// SAFETY: as above.
unsafe impl Sync for Lease {}

impl Lease {
    /// The slab it is a range of.
    pub(crate) fn slab(&self) -> u64 {
        self.slab
    }

    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// The range's card address and bytes.
    pub(crate) fn gpu(&self) -> u64 {
        self.gpu
    }

    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// Its offset in its buffer.
    pub(crate) fn offset(&self) -> u64 {
        self.at
    }
}

/// How many shared slabs, of the bytes each has in use, are under a quarter
/// full, a half, three quarters, and the rest. Pure.
fn fill_quarters(used: impl Iterator<Item = u64>) -> [u64; 4] {
    let mut fill = [0u64; 4];
    for u in used {
        fill[((4 * u / SLAB) as usize).min(3)] += 1;
    }
    fill
}

/// `MUD_RT_SLAB_FULLEST=1` (off by default, 2026-12-10): a structure's range
/// is taken in the fullest shared slab with room, not the oldest, so the
/// emptier ones may empty as their structures end and go. Run T1's slabs
/// held 429 MB of structures in 697 MB (the recorder's slabs by fill tell
/// how they stand). Off: the oldest with room first, as before.
pub(crate) fn slab_fullest() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_RT_SLAB_FULLEST"))
}

/// A range for a prebuilt structure of `size` bytes: in the first slab with
/// room, else in a new one. `None` with host ray tracing off or where no
/// buffer could be made.
pub(crate) fn prebuilt(size: u64) -> Option<Lease> {
    if !on() {
        return None;
    }
    lease(size)
}

/// [`prebuilt`] without asking [`on`] (the builds' tests).
pub(crate) fn lease(size: u64) -> Option<Lease> {
    lease_with(size, &[], true)
}

/// The shared slabs with fewer than `below` bytes in use, the emptiest
/// first, at most `most` of them: (id, bytes in use).
pub(crate) fn sparse_slabs(below: u64, most: usize) -> Vec<(u64, u64)> {
    let s = lock(&SLABS);
    let mut found: Vec<(u64, u64)> =
        s.by_id.iter().filter(|(_, b)| b.len == SLAB && b.used < below).map(|(&id, b)| (id, b.used)).collect();
    found.sort_unstable_by_key(|&(id, used)| (used, id));
    found.truncate(most);
    found
}

/// `MUD_RT_SLAB_MOVE` (on unless `0`, since 2026-12-11; off before): the
/// structures that have not changed for a while are moved out of the
/// emptiest shared slabs into fuller ones, and a slab left empty goes
/// (`super::builds`, `moves`); new ranges are taken in the fullest slab with
/// room, as with [`slab_fullest`]. Run T1's slabs held 429 MB of structures
/// in 697 MB. With host compaction (`super::builds::host_compact_on`), runs
/// VR0/VR3 of 2026-12-11: the slabs 538.5 MB holding 408 MB before, 227.6 MB
/// holding 213 MB after; the builds' structure memory 814.6 MB, 523.9 MB.
/// `0`: structures stay where they were made, as before.
pub(crate) fn moves_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var_os("MUD_RT_SLAB_MOVE").is_some_and(|v| v == "0"))
}

/// [`lease`] out of the slabs `avoid` (a structure moved out of them,
/// [`moves_on`]): in the fullest other shared slab with room, or in a new
/// slab where none has room if `new_slab` (`None` otherwise).
pub(crate) fn lease_with(size: u64, avoid: &[u64], new_slab: bool) -> Option<Lease> {
    let host = crate::host::host()?;
    let (len, whole) = slab_len(size);
    if !new_slab && len > SLAB_OWN {
        return None;
    }
    let mut s = lock(&SLABS);
    let found = if len > SLAB_OWN {
        None
    } else if slab_fullest() || moves_on() || !avoid.is_empty() {
        // The fullest slab with room first: the emptier ones are left to
        // empty as their structures end, and go.
        let mut order: Vec<(u64, u64)> =
            s.by_id.iter().filter(|(id, b)| b.len == SLAB && !avoid.contains(id)).map(|(&id, b)| (b.used, id)).collect();
        order.sort_unstable_by(|a, b| b.cmp(a));
        order.into_iter().find_map(|(_, id)| s.by_id.get_mut(&id).and_then(|b| b.free.take(len)).map(|at| (id, at)))
    } else {
        s.by_id.iter_mut().find_map(|(&id, b)| b.free.take(len).map(|at| (id, at)))
    };
    let (id, at) = match found {
        Some(f) => f,
        None if !new_slab => return None,
        None => {
            let w = Whole::new(&host.device, whole, STRUCTURES, Class::Prebuilt)?;
            crate::host::name(&w.resource, || "host ray tracing: prebuilt structures".into());
            // SAFETY: a live buffer.
            let gpu = unsafe { w.resource.GetGPUVirtualAddress() };
            let mut free = Runs::new(whole);
            let at = free.take(len)?;
            let id = s.next;
            s.next += 1;
            s.by_id.insert(id, Slab { whole: w, gpu, len: whole, free, used: 0 });
            (id, at)
        }
    };
    let b = s.by_id.get_mut(&id)?;
    b.used += len;
    let (resource, gpu) = (b.whole.resource.clone(), b.gpu + at);
    s.leases += 1;
    s.leased += len;
    Some(Lease { slab: id, at, len, resource, gpu })
}

impl Drop for Lease {
    fn drop(&mut self) {
        let emptied = {
            let mut s = lock(&SLABS);
            s.leases -= 1;
            s.leased -= self.len;
            match s.by_id.get_mut(&self.slab) {
                Some(b) => {
                    b.free.give(self.at, self.len);
                    b.used -= self.len;
                    if b.used == 0 { s.by_id.remove(&self.slab) } else { None }
                }
                None => None,
            }
        };
        // (its `Whole` lets the buffer go after the submissions running)
        drop(emptied);
    }
}

// ---- the positions' pool ----

/// The pool's ranges: free ones by offset, and the bytes in use.
pub(crate) struct Ranges {
    size: u64,
    free: Runs,
    used: u64,
    most: u64,
}

impl Ranges {
    pub(crate) fn new(size: u64) -> Ranges {
        Ranges { size, free: Runs::new(size), used: 0, most: 0 }
    }

    /// The first free range of `len` bytes on 16: its offset and bytes.
    pub(crate) fn take(&mut self, len: u64) -> Option<(u64, u64)> {
        let len = len.max(16).next_multiple_of(16);
        let at = self.free.take(len)?;
        self.used += len;
        self.most = self.most.max(self.used);
        Some((at, len))
    }

    pub(crate) fn give(&mut self, at: u64, len: u64) {
        self.free.give(at, len);
        self.used = self.used.saturating_sub(len);
    }
}

/// The pool: one buffer in unordered access for good (it is written on
/// some lists and read on others), reserved in [`POOL_CHUNK`]s where it can
/// be, else whole.
struct Positions {
    resource: ID3D12Resource,
    sparse: Option<Arc<Sparse>>,
    _whole: Option<Whole>,
    gpu: u64,
    ranges: Ranges,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Positions {}

static POSITIONS: Mutex<Option<Positions>> = Mutex::new(None);
/// The pool was tried (made or not): it is made once.
static POSITIONS_TRIED: AtomicBool = AtomicBool::new(false);

/// The positions' pool, made at the first asking: its buffer, card address
/// and bytes. `None` with host ray tracing off, on a small card, or where
/// it could not be made.
pub(crate) fn positions() -> Option<(ID3D12Resource, u64, u64)> {
    if !on() && !pool_in_tests() {
        return None;
    }
    let mut p = lock(&POSITIONS);
    if p.is_none() && !POSITIONS_TRIED.swap(true, Ordering::Relaxed) {
        *p = make_positions(positions_bytes()?);
    }
    p.as_ref().map(|p| (p.resource.clone(), p.gpu, p.ranges.size))
}

fn make_positions(size: u64) -> Option<Positions> {
    let host = crate::host::host()?;
    const STATE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let (resource, sparse, whole) = match Sparse::new(size, pool_chunk(), STATE, Class::Positions) {
        Some(s) => (s.resource().clone(), Some(s), None),
        None => {
            let w = Whole::new(&host.device, size, STATE, Class::Positions)?;
            (w.resource.clone(), None, Some(w))
        }
    };
    crate::host::name(&resource, || "host ray tracing: the positions' pool".into());
    // SAFETY: a live buffer.
    let gpu = unsafe { resource.GetGPUVirtualAddress() };
    tracing::info!(mb = size >> 20, reserved = sparse.is_some(), "host ray tracing: the positions' pool made");
    Some(Positions { resource, sparse, _whole: whole, gpu, ranges: Ranges::new(size) })
}

#[cfg(test)]
thread_local! {
    /// For a test's thread alone: the positions' pool is there with the
    /// switch unset ([`positions`]), as `register` makes blocks.
    pub(crate) static POOL_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn pool_in_tests() -> bool {
    #[cfg(test)]
    if POOL_HERE.get() {
        return true;
    }
    false
}

/// A range of the positions' pool: its bytes are mapped while it lives and
/// free again when it is dropped.
pub(crate) struct Range {
    at: u64,
    len: u64,
    gpu: u64,
    _span: Option<Span>,
}

impl Range {
    /// Its offset in the pool, bytes and card address.
    pub(crate) fn offset(&self) -> u64 {
        self.at
    }

    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    pub(crate) fn gpu(&self) -> u64 {
        self.gpu
    }
}

impl Drop for Range {
    fn drop(&mut self) {
        if let Some(p) = lock(&POSITIONS).as_mut() {
            p.ranges.give(self.at, self.len);
        }
        // (its span goes after, with the pool's lock let go)
    }
}

/// A range of `len` bytes (on 16) of the positions' pool, its chunks taking
/// memory now. `None` with no pool, no room, or no memory for its chunks.
pub(crate) fn positions_take(len: u64) -> Option<Range> {
    positions()?;
    let (taken, sparse, base) = {
        let mut p = lock(&POSITIONS);
        let p = p.as_mut()?;
        (p.ranges.take(len), p.sparse.clone(), p.gpu)
    };
    let (at, len) = taken?;
    let span = match &sparse {
        Some(s) => match s.span(at, len) {
            Some(span) => Some(span),
            None => {
                if let Some(p) = lock(&POSITIONS).as_mut() {
                    p.ranges.give(at, len);
                }
                return None;
            }
        },
        None => None,
    };
    Some(Range { at, len, gpu: base + at, _span: span })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_RT_HELD_TRIM`: on by default since 2026-12-13 (the user's fast
    /// drive with the memory set: no collapse; the user: make what we have
    /// right now default); `0` or `off` turns it off.
    #[test]
    fn held_trim_is_on_unless_zero_or_off() {
        assert!(held_trim_of(None) && held_trim_of(Some("1")));
        assert!(!held_trim_of(Some("0")) && !held_trim_of(Some(" off ")));
    }

    #[test]
    fn slabs_are_counted_by_how_full_they_are() {
        let used = [0, SLAB / 4 - 256, SLAB / 4, SLAB / 2 + 1, SLAB - 256, SLAB];
        assert_eq!(fill_quarters(used.into_iter()), [2, 1, 1, 2]);
    }

    #[test]
    fn the_positions_pool_is_256_on_16gb_cards_and_none_on_small_ones() {
        const GIB: u64 = 1 << 30;
        // A 24 GB 7900 XTX, a 20 GB card: 512.
        assert_eq!(positions_mb(None, Some(24 * GIB), false), Some(512));
        assert_eq!(positions_mb(None, Some(20 * GIB), false), Some(512));
        // A 16 GB card tells a little under 16 GiB; a 12 GB one: 256.
        assert_eq!(positions_mb(None, Some(16 * GIB - (16 << 20)), false), Some(256));
        assert_eq!(positions_mb(None, Some(16 * GIB), false), Some(256));
        assert_eq!(positions_mb(None, Some(12 * GIB), false), Some(256));
        // Not known: the default.
        assert_eq!(positions_mb(None, None, false), Some(512));
        // The 10 GB small-card set: none, whatever is asked.
        assert_eq!(positions_mb(None, Some(8 * GIB), true), None);
        assert_eq!(positions_mb(Some("128"), Some(8 * GIB), true), None);
        // Asked: 1 to 4095; anything else is the default.
        assert_eq!(positions_mb(Some("1"), Some(24 * GIB), false), Some(1));
        assert_eq!(positions_mb(Some(" 4095 "), Some(12 * GIB), false), Some(4095));
        assert_eq!(positions_mb(Some("4096"), Some(24 * GIB), false), Some(512));
        assert_eq!(positions_mb(Some("0"), Some(12 * GIB), false), Some(256));
        assert_eq!(positions_mb(Some("lots"), Some(24 * GIB), false), Some(512));
    }

    #[test]
    fn spans_touch_the_chunks_their_bytes_lie_in() {
        const K: u64 = 64 << 10;
        assert_eq!(chunks_of(0, 1, 10 * K, K), Some((0, 0)));
        assert_eq!(chunks_of(0, K, 10 * K, K), Some((0, 0)));
        assert_eq!(chunks_of(0, K + 1, 10 * K, K), Some((0, 1)));
        assert_eq!(chunks_of(K - 1, 2, 10 * K, K), Some((0, 1)));
        assert_eq!(chunks_of(3 * K, 0, 10 * K, K), Some((3, 3)), "an empty span holds its chunk");
        assert_eq!(chunks_of(9 * K, 5 * K, 10 * K, K), Some((9, 9)), "cut at the end");
        assert_eq!(chunks_of(10 * K, 1, 10 * K, K), None, "past the end");
        assert_eq!(chunks_of(0, u64::MAX, 10 * K, K), Some((0, 9)));
        assert_eq!(chunks_of(2 << 20, 3 << 20, 512 << 20, POOL_CHUNK), Some((2, 4)));
    }

    #[test]
    fn prebuilt_structures_share_4mb_slabs_up_to_half_a_slab() {
        assert_eq!(slab_len(1), (256, SLAB));
        assert_eq!(slab_len(257), (512, SLAB));
        assert_eq!(slab_len(SLAB_OWN), (SLAB_OWN, SLAB));
        assert_eq!(slab_len(SLAB_OWN + 1), (SLAB_OWN + 256, SLAB_OWN + 256), "a slab of its own");
        assert_eq!(slab_len(9 << 20), (9 << 20, 9 << 20));
        // Ranges of one slab: first fit on 256, given back joined.
        let mut free = Runs::new(SLAB);
        let a = free.take(slab_len(1000).0).unwrap();
        let b = free.take(slab_len(SLAB_OWN).0).unwrap();
        assert_eq!((a, b), (0, 1024));
        assert_eq!(free.free(), SLAB - 1024 - SLAB_OWN);
        free.give(a, 1024);
        free.give(b, SLAB_OWN);
        assert_eq!(free.free(), SLAB);
    }

    #[test]
    fn the_pools_ranges_are_on_16_and_counted() {
        let mut r = Ranges::new(1 << 20);
        assert_eq!(r.take(1), Some((0, 16)));
        assert_eq!(r.take(17), Some((16, 32)));
        assert_eq!((r.used, r.most), (48, 48));
        r.give(0, 16);
        assert_eq!(r.take(16), Some((0, 16)), "first fit");
        r.give(0, 16);
        r.give(16, 32);
        assert_eq!((r.used, r.most), (0, 48));
        assert_eq!(r.take(1 << 20), Some((0, 1 << 20)));
        assert_eq!(r.take(16), None, "full");
    }

    #[test]
    fn with_the_switch_unset_nothing_is_made() {
        if std::env::var_os("MUD_RT_HOST").is_some() {
            eprintln!("MUD_RT_HOST is set in this environment: not checked");
            return;
        }
        assert!(!on());
        assert!(allocate(1 << 20).is_none());
        assert!(prebuilt(4096).is_none());
        assert!(positions().is_none());
        assert!(positions_take(64).is_none());
        assert!(block_at(0).is_none());
        assert_eq!(room_kept(), 0);
    }

    /// On the real card: a block of structure memory made, chunks of it
    /// mapped and unmapped, then freed; and a reserved buffer of the
    /// positions' pool's kind whose mapped chunk holds what was copied in.
    #[test]
    fn a_block_is_made_mapped_and_freed_on_the_card() {
        use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
        let Some(host) = crate::host::host() else {
            eprintln!("no D3D12 device: not run");
            return;
        };
        if !super::super::hardware() {
            eprintln!("the card has no DXR tier 1.1: not run");
            return;
        }
        let device = &host.device;
        let tier = tiled_tier(device);
        // SAFETY: plain object creation on the host device.
        let (queue, fence, event) = unsafe {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            (queue, fence, CreateEventW(None, false, false, None).unwrap())
        };
        let mut signalled = 0u64;
        let mut wait = |queue: &ID3D12CommandQueue| {
            signalled += 1;
            // SAFETY: our queue, fence and event.
            unsafe {
                queue.Signal(&fence, signalled).unwrap();
                fence.SetEventOnCompletion(signalled, event).unwrap();
                WaitForSingleObject(event, 5_000);
                assert_eq!(fence.GetCompletedValue(), signalled, "the queue did not finish");
                device.GetDeviceRemovedReason().expect("the device is lost");
            }
        };

        // A block of 5 chunks and a bit: 6 chunks of addresses.
        let block = Block::new(5 * BLOCK_CHUNK + 100).expect("a block of structure memory");
        assert_ne!(block.gpu(), 0);
        assert_eq!(block.gpu() % 256, 0, "a structure's address is on 256");
        eprintln!("tiled resources tier {tier}: the block is {}", if block.reserved() { "reserved" } else { "whole" });
        if tier < D3D12_TILED_RESOURCES_TIER_1.0 {
            assert!(!block.reserved());
            assert!(block.span(0, 100).is_some_and(|s| s.chunks().is_none()));
            drop(block);
            return;
        }
        assert!(block.reserved());
        assert_eq!(block.width(), 6 * BLOCK_CHUNK);
        let sparse = block.sparse.clone().unwrap();
        // Chunks 1 to 4 in use: taken now, mapped at the send.
        let span = block.span(BLOCK_CHUNK + 10, 3 * BLOCK_CHUNK).expect("memory for four chunks");
        assert_eq!(span.chunks().map(|c| (c.1, c.2)), Some((1, 4)));
        assert_eq!(sparse.chunk_state(), (4, 0));
        // A second user of chunk 4 and 5.
        let other = block.span(4 * BLOCK_CHUNK, 2 * BLOCK_CHUNK).unwrap();
        assert_eq!(sparse.chunk_state(), (5, 0));
        assert!(block.span(6 * BLOCK_CHUNK, 1).is_none(), "past the end");
        send(&queue);
        wait(&queue);
        assert_eq!(sparse.chunk_state(), (5, 5));
        // Their users gone: still mapped, until two seconds idle.
        drop(span);
        drop(other);
        send_at(&queue, crate::host::now_us() + 1_000);
        assert_eq!(sparse.chunk_state(), (5, 5), "not idle long enough");
        send_at(&queue, crate::host::now_us() + IDLE_US + 1_000);
        wait(&queue);
        assert_eq!(sparse.chunk_state(), (0, 0), "unmapped after two seconds idle");
        // Used again then freed with a chunk mapped: unmapped at the next send.
        let again = block.span(0, 1).unwrap();
        send(&queue);
        drop(again);
        drop(sparse);
        drop(block);
        send_at(&queue, crate::host::now_us() + 1_000);
        wait(&queue);

        // The positions' kind: what is copied into a mapped chunk is read back.
        let pool = Sparse::new(4 * POOL_CHUNK, POOL_CHUNK, D3D12_RESOURCE_STATE_COMMON, Class::Positions).expect("a reserved buffer");
        let range = pool.span(2 * POOL_CHUNK + 64, 256).unwrap();
        assert_eq!(pool.chunk_state(), (1, 0));
        send(&queue);
        assert_eq!(pool.chunk_state(), (1, 1));
        let upload = whole_on(device, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, 256);
        let back = whole_on(device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, 256);
        let bytes: Vec<u8> = (0..=255u8).collect();
        // SAFETY: lists of our own on our queue; the buffers are 256 bytes,
        // the pool's range lies in its mapped chunk 2.
        unsafe {
            let mut data = std::ptr::null_mut();
            upload.Map(0, None, Some(&mut data)).unwrap();
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), 256);
            upload.Unmap(0, None);
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            // (buffers in the common state are promoted for a copy and
            // decay back at the end of the submission)
            list.CopyBufferRegion(pool.resource(), 2 * POOL_CHUNK + 64, &upload, 0, 256);
            list.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            wait(&queue);
            allocator.Reset().unwrap();
            list.Reset(&allocator, None).unwrap();
            list.CopyBufferRegion(&back, 0, pool.resource(), 2 * POOL_CHUNK + 64, 256);
            list.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            wait(&queue);
            let mut data = std::ptr::null_mut();
            back.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 256 }), Some(&mut data)).unwrap();
            let read = std::slice::from_raw_parts(data.cast::<u8>(), 256).to_vec();
            back.Unmap(0, None);
            assert_eq!(read, bytes, "the mapped chunk holds what was copied in");
        }
        drop(range);
        drop(pool);
        send_at(&queue, crate::host::now_us() + 1_000);
        wait(&queue);
        eprintln!("a block made, four of its chunks mapped and unmapped, freed; a pool chunk mapped and read back");
    }

    /// A committed buffer of `size` bytes on a heap of `kind`, for the test.
    fn whole_on(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES, size: u64) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..buffer_desc(size) };
        let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
        let mut out: Option<ID3D12Resource> = None;
        // SAFETY: plain buffer creation.
        unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out).unwrap() };
        out.unwrap()
    }
}
