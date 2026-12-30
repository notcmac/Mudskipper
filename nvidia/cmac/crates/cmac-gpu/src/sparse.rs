//! Buffers whose card memory follows their use: ray tracing's structure memory and positions'
//! pool (`crate::rt`) and the buffers of streamed geometry's pieces (`crate::pieces`), named by
//! addresses that must not change but used in a part of their size.
//!
//! A [`Sparse`] is a D3D12 reserved buffer (`CreateReservedResource`): its address range is its
//! whole size, and card memory is mapped into it chunk by chunk, a chunk a whole number of
//! 64 KiB tiles (`ID3D12CommandQueue::UpdateTileMappings`, whose ranges count "in tiles (not
//! bytes)"; a reserved resource may "have tiles from multiple heaps"). The memory of a chunk is
//! a piece of a heap of `crate::heaps` (kind `Card`, [`crate::heaps::Tiles`]), counted in the
//! memory account (`crate::hostmem`, the pool of the buffer's [`Class`]) while the chunk holds
//! it and back in the heaps when it does not. A buffer's layout is row-major, reserved or not, so its bytes
//! are where a whole buffer's are.
//!
//! Reserved resources need tiled resources tier 1 (`D3D12_FEATURE_D3D12_OPTIONS`); below it
//! they "cannot be used, not even for buffers". There, or where the creation fails,
//! [`Sparse::new`] makes nothing and the caller makes the buffer whole.
//!
//! "Mappings start off all NULL when a resource is initially created", and on tier 1 "GPU
//! reads or writes to NULL mappings are undefined": nothing may touch a chunk that is not
//! mapped. So what uses bytes of a buffer holds a [`Span`] of them ([`Sparse::span`]): each
//! chunk it touches counts one more user, and a chunk with no memory takes its piece then, at
//! the call, so that a want of heap memory is known where the work can still be refused. The
//! span's drop counts the users down. A chunk is unmapped (no memory), taken (its piece, the
//! mapping not yet on a queue) or mapped. A taken chunk whose users go to none gives its piece
//! back at once: nothing on a queue maps it. A mapped chunk with no user for [`IDLE_US`] is
//! unmapped: a structure freed and another built in its place a frame later costs no queue
//! operation.
//!
//! Acceleration structures (the ray-tracing specification, "Acceleration structure memory
//! restrictions"): "if a tile is ever mapped into an ASB and a non-ASB simultaneously ... this
//! is an error", so a piece is in one buffer at a time: it goes back to the heaps only after
//! its mapping to NULL has run ([`send`]), and a buffer that ends maps its chunks to NULL
//! before its pieces go. "Mapping a tile into or out of an acceleration structure invalidates
//! that tile's contents": a chunk is mapped before the first build into it, and unmapped only
//! with no user, so with no structure that lies in it.
//!
//! The queue operations ([`send`], from `Host::submit` beside the layer's other sends, ahead of
//! the submission's lists and under the submission lock): every taken chunk is mapped, on the
//! graphics queue, the send marked so that every compute submission from here on goes behind
//! it; every chunk to be unmapped is mapped to NULL there, behind every compute flight in the
//! air, and its piece goes back once the submission has finished (`crate::host::retire`). All
//! of a buffer's mappings go to the one queue, so they run in the order they were decided. A
//! span taken while a list is recorded has its chunks mapped at the start of the next
//! submission, whichever it is, ahead of that submission's lists; the list is submitted then or
//! later, behind the mapping in the graphics queue's order or by the compute queue's wait for
//! the sends.
//!
//! The pieces' buffers ([`Class::Geometry`]) are written from the copy queue (a piece's bytes
//! going up, `Host::pieces_send`), which nothing above orders against the graphics queue. So
//! every send that maps a chunk of theirs is followed by a signal of a fence of its own on the
//! graphics queue (`Host::geometry_tiles_sent`), and the copy queue waits for it before the
//! copies of that submission or any later one (`Host::copies_behind_tiles`): a copy into a
//! piece runs with the piece's chunks mapped. An unmapping needs no such wait: a chunk is
//! unmapped only when no piece holds it, and one a piece takes after that is mapped anew, behind
//! the unmapping on the same queue. A copy queued for a piece released since
//! may run with its chunk unmapped, and is dropped there: such a buffer is reserved only from
//! tier 2, where "writes to NULL mappings are discarded" and reads of them give zeros (a read
//! rounded up past a piece's end may reach a chunk with no memory).
//!
//! Lock order: [`SPARSE`] is taken under any of `crate::rt`'s locks (a span dropped with a
//! structure's record, a range of the positions' pool, what a top level holds or what a heap
//! slot shows, under the lock of what held it) and under `crate::pieces`' state (a piece's
//! span taken and dropped), never before one; under it only the heaps'
//! lock is taken (a chunk's piece taken or given back), and under that the list of what was
//! made (`crate::made`, a new heap). The submission lock is held around
//! [`send`] and never taken under [`SPARSE`]; nothing is retired under it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

/// D3D12's tile.
const TILE: u64 = D3D12_TILED_RESOURCE_TILE_SIZE_IN_BYTES as u64;

/// How long a mapped chunk stands with no user before it is unmapped, in microseconds.
const IDLE_US: u64 = 2_000_000;
/// The same under memory pressure: half a second.
const PRESSURE_IDLE_US: u64 = 500_000;

fn idle_timeout_for(level: u32, over_budget: impl FnOnce() -> bool) -> u64 {
    if level >= 3 || over_budget() { PRESSURE_IDLE_US } else { IDLE_US }
}

/// The idle time after which a chunk is unmapped now: [`PRESSURE_IDLE_US`] at
/// streaming pressure 3 or more or while the card is over its budget, else
/// [`IDLE_US`]. A calm answer is kept for the frame (at most 50 ms) so that a
/// submission does not take the card figures' lock each time.
fn idle_timeout_us() -> u64 {
    idle_timeout_for(crate::cardmem::pressure_level(), || {
        thread_local! {
            static CALM: std::cell::Cell<Option<(u64, u64)>> = const { std::cell::Cell::new(None) };
        }
        let frame = crate::frame::current();
        let now = crate::host::now_us();
        if CALM.get().is_some_and(|(last, until)| frame == last && now < until) {
            return false;
        }
        let over = crate::cardmem::figures().is_some_and(|f| f.over_budget());
        if !over {
            CALM.set(Some((frame, now + 50_000)));
        }
        over
    })
}

/// What a buffer is for, for the counts.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Class {
    /// The positions' pool.
    Positions = 0,
    /// The title's structure memory.
    Structures = 1,
    /// The buffers of streamed geometry's pieces.
    Geometry = 2,
}

/// How many [`Class`]es there are.
const CLASSES: usize = 3;

impl Class {
    /// The pool of the memory account its chunks' memory is counted in.
    fn pool(self) -> crate::hostmem::Pool {
        match self {
            Class::Positions | Class::Structures => crate::hostmem::Pool::RayTracing,
            Class::Geometry => crate::hostmem::Pool::Geometry,
        }
    }

    /// The least tiled resources tier a buffer of it is reserved at: where nothing touches a
    /// chunk that is not mapped, the first; where a read or a late write may (module comment,
    /// the pieces' buffers), the second.
    fn tier(self) -> i32 {
        match self {
            Class::Positions | Class::Structures => D3D12_TILED_RESOURCES_TIER_1.0,
            Class::Geometry => D3D12_TILED_RESOURCES_TIER_2.0,
        }
    }
}

/// A reserved buffer, mapped where it is used. Its memory is let go when the last holder drops
/// it: the owner and every [`Span`] of it.
pub(crate) struct Sparse {
    id: u64,
    resource: ID3D12Resource,
    width: u64,
    /// A chunk's bytes: whole tiles.
    chunk: u64,
    class: Class,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Sparse {}
// SAFETY: as above.
unsafe impl Sync for Sparse {}

/// Chunks `first` to `last` of a [`Sparse`] in use: mapped from the next submission on, and not
/// unmapped while the span is held.
pub(crate) struct Span {
    sparse: Arc<Sparse>,
    first: u32,
    last: u32,
}

/// A chunk with memory: its users, its piece, whether its mapping was sent, and since when it
/// has had no user (the time its last user went, in [`crate::host::now_us`]'s microseconds).
struct Chunk {
    users: u32,
    tiles: crate::heaps::Tiles,
    mapped: bool,
    idle_at: Option<u64>,
}

/// A buffer alive, by its id: its chunks with memory, by index. `dead`: its owner and spans are
/// gone; its mapped chunks are mapped to NULL at the next [`send`], then it goes.
struct Entry {
    resource: ID3D12Resource,
    chunk: u64,
    width: u64,
    class: Class,
    chunks: BTreeMap<u32, Chunk>,
    dead: bool,
}

/// The buffers alive and the work for the next [`send`]: chunks taken (to be mapped), chunks
/// whose last user went (by that time, oldest first; one used again since is passed over), and
/// buffers ended with chunks mapped.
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
    SPARSE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether [`send`] has work: set under [`SPARSE`]'s lock, read without it.
static PENDING: AtomicBool = AtomicBool::new(false);

/// The device's tiled resources tier, asked once (-1: not yet).
static TIER: AtomicI32 = AtomicI32::new(-1);

/// Per [`Class`]: reserved buffers alive, their bytes, bytes of chunks with memory, chunks
/// mapped; and since the start: buffers made whole in place of reserved ones, spans refused for
/// want of heap memory, chunks mapped and unmapped.
static BUFFERS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static RESERVED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static HELD: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static MAPPED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static WHOLE: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static REFUSED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static MAPS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static UNMAPS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
/// What [`MAPS`] and [`UNMAPS`] were at the last report ([`counts`]).
#[cfg(feature = "diagnostics")]
static REPORTED: [[AtomicU64; CLASSES]; 2] = [const { [const { AtomicU64::new(0) }; CLASSES] }; 2];

/// Whether `CMAC_WINE_NO_SPARSE`'s value `value` asks for no reserved
/// buffers: any value other than `0` (the only off word this variable
/// documents) once its surrounding whitespace is gone -- which cmd keeps,
/// so `set CMAC_WINE_NO_SPARSE=0 && ...` stores `"0 "` and must still undo
/// the workaround. `None` -- unset, or not text, which `env::var` reports
/// as `Err` too and the caller folds into `None` -- is the Wine default
/// `on_wine`, as before: trimming touches only the readable value.
fn wine_no_sparse(value: Option<&str>, on_wine: bool) -> bool {
    match value {
        Some(v) => v.trim() != "0",
        None => on_wine,
    }
}

/// The device's tiled resources tier (0 where it is not known).
fn tier(device: &ID3D12Device) -> i32 {
    let known = TIER.load(Ordering::Relaxed);
    if known >= 0 {
        return known;
    }
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS, (&raw mut options).cast(), size_of_val(&options) as u32)
    };
    let mut tier = if asked.is_ok() { options.TiledResourcesTier.0 } else { 0 };
    // `CMAC_RT_WHOLE`: the buffers are made whole whatever the device has, for a frame
    // capture: a replay builds the structures again in buffers it maps itself, and one of a
    // capture with reserved buffers stopped the card in a structure build (NVIDIA Nsight
    // Graphics 2026.4 under Proton; whether the mappings are why is not shown).
    // `CMAC_WINE_NO_SPARSE` (on by default under Wine; `=0` turns it off): no reserved
    // buffers. A session on an RTX 5070 Ti (driver 620.73, Proton + vkd3d) ended with the
    // whole PC down, the kernel saying `intermapRegisterDmaMapping: Failed to insert new
    // mapping node` and `gpu_vaspace.c:1846/4155` asserts: the GPU virtual address space
    // map/unmap paths that vkd3d's sparse binding (UpdateTileMappings -> vkQueueBindSparse)
    // drives at every chunk map/unmap. Whole buffers take no such path.
    let no_sparse = wine_no_sparse(
        std::env::var("CMAC_WINE_NO_SPARSE").ok().as_deref(),
        crate::host::on_wine(),
    );
    // Read `CMAC_RT_WHOLE` before either early return below: behind them
    // it was never read (and never warned on an unknown word) when the
    // tier was below 1.0 or `no_sparse` already made the buffers whole.
    let rt_whole = cmac_core::switch::on("CMAC_RT_WHOLE");
    if tier >= D3D12_TILED_RESOURCES_TIER_1.0 && no_sparse {
        tracing::warn!(
            tier,
            "CMAC_WINE_NO_SPARSE: no reserved buffers (NVIDIA GPU VA mapping crash under Wine); ray tracing's \
             structure memory, positions' pool and streamed geometry's buffers are made whole (CMAC_WINE_NO_SPARSE=0 to undo)"
        );
        tier = 0;
        TIER.store(tier, Ordering::Relaxed);
        return tier;
    }
    if tier >= D3D12_TILED_RESOURCES_TIER_1.0 && rt_whole {
        tracing::info!(
            tier,
            "CMAC_RT_WHOLE: ray tracing's structure memory and positions' pool are made whole although the host \
             device has tiled resources"
        );
        tier = 0;
        TIER.store(tier, Ordering::Relaxed);
        return tier;
    }
    TIER.store(tier, Ordering::Relaxed);
    if tier < D3D12_TILED_RESOURCES_TIER_1.0 {
        tracing::warn!(
            tier,
            "no tiled resources on the host device: ray tracing's structure memory and positions' pool and the buffers of \
             streamed geometry are made whole"
        );
    } else {
        tracing::info!(
            tier,
            "tiled resources on the host device: ray tracing's structure memory and positions' pool are reserved buffers, \
             mapped where they are used; the buffers of streamed geometry too from tier 2"
        );
    }
    tier
}

/// A buffer of `class` was made whole where a reserved one was asked for (counted).
pub(crate) fn whole(class: Class) {
    WHOLE[class as usize].fetch_add(1, Ordering::Relaxed);
}

/// Round a non-empty byte width up to whole chunks without overflowing.
fn round_up_to_chunk(size: u64, chunk: u64) -> Option<u64> {
    if chunk == 0 {
        return None;
    }
    let size = size.max(1);
    let remainder = size % chunk;
    if remainder == 0 {
        Some(size)
    } else {
        size.checked_add(chunk - remainder)
    }
}

/// The inclusive chunk range touched by a byte span, clamped to the buffer.
fn span_chunks(width: u64, chunk: u64, at: u64, len: u64) -> Option<(u32, u32)> {
    if chunk == 0 || at >= width {
        return None;
    }
    // A zero-length use still holds the byte at `at`. Saturation makes an
    // oversized range cover the remaining buffer instead of wrapping back
    // to an earlier chunk.
    let end = at.saturating_add(len.max(1)).min(width);
    Some(((at / chunk) as u32, ((end - 1) / chunk) as u32))
}

/// Dedicated VRAM threshold for committing streamed geometry buffers whole:
/// 14 GiB.
///
/// Using 14 GiB instead of an exact `16 << 30` includes 16 GB GPUs whose
/// driver/OS reserves a few dozen MiB (for example, cards reporting ~16,064 to
/// 16,338 MiB instead of 16,384 MiB), while keeping 8–12 GB GPUs on sparse
/// tile-mapped buffers.
const GEOMETRY_WHOLE_VRAM: u64 = 14 << 30;

/// Whether an adapter with `dedicated_vram` bytes has enough dedicated VRAM to
/// commit streamed geometry buffers whole instead of tile-mapping them.
#[inline]
fn geometry_whole_fits(dedicated_vram: u64) -> bool {
    dedicated_vram >= GEOMETRY_WHOLE_VRAM
}

/// `CMAC_GEOMETRY_WHOLE` (2026-12-19): `1`/`on` commits streamed geometry's buffers whole on
/// every card, `0`/`off` tile-maps them on every card that can, unset (or `auto`) goes by the
/// card's dedicated memory ([`geometry_whole_fits`]). For comparing the two paths on one card:
/// a card under the threshold tile-maps, and each mapping holds the copy queue behind the
/// graphics queue (module comment), which a 16 GB card never shows.
fn geometry_whole_asked(value: Option<&std::ffi::OsStr>) -> Option<bool> {
    match cmac_core::switch::word_in("CMAC_GEOMETRY_WHOLE", value, &["1", "on", "0", "off", "auto"]) {
        Some("1" | "on") => Some(true),
        Some("0" | "off") => Some(false),
        _ => None,
    }
}

/// [`geometry_whole_asked`] of the environment, read once.
fn geometry_whole_set() -> Option<bool> {
    static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| geometry_whole_asked(std::env::var_os("CMAC_GEOMETRY_WHOLE").as_deref()))
}

/// Whether streamed geometry's buffers are committed whole on a card of `dedicated_vram`
/// bytes: `CMAC_GEOMETRY_WHOLE`, else by the memory.
fn geometry_whole(dedicated_vram: u64) -> bool {
    geometry_whole_set().unwrap_or_else(|| geometry_whole_fits(dedicated_vram))
}

/// With the mix ([`geometry_mix`]), the large buffers of streamed geometry that are committed
/// whole before one is mapped by chunk: 1 GiB of them.
const GEOMETRY_MIX_WHOLE: u64 = (1 << 30) / crate::pieces::LARGE;

/// `CMAC_GEOMETRY_MIX` (off unless asked for): the first [`GEOMETRY_MIX_WHOLE`] large buffers of
/// streamed geometry are committed whole and the later ones mapped by chunk, and pieces go to
/// the whole ones first (`crate::pieces`). A large buffer is never let go, so a long session
/// keeps every one its busiest moment asked for; the later ones then give back what no piece
/// lies in: a chunk once it is idle ([`IDLE_US`]), and its heap, once every chunk of it is back,
/// at a pace (`crate::heaps::pace_geometry`).
///
/// Only where [`geometry_mix_for`] says: elsewhere the switch changes nothing, and that is said.
pub(crate) fn geometry_mix() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if let Some(&on) = ON.get() {
        return on;
    }
    // Not kept before there is a host: no large buffer is made then.
    let Some(host) = crate::host::host_if_initialized() else { return false };
    *ON.get_or_init(|| {
        if !cmac_core::switch::on("CMAC_GEOMETRY_MIX") {
            return false;
        }
        let (vram, amd, whole_set) = (host.adapter_memory(), host.is_amd(), geometry_whole_set());
        let on = geometry_mix_for(whole_set, vram, amd, || tier(&host.device));
        tracing::info!(
            on,
            whole_buffers = GEOMETRY_MIX_WHOLE,
            vram_mb = vram >> 20,
            amd,
            whole_set = ?whole_set,
            "streamed geometry: the first large buffers committed whole, the later ones mapped by chunk \
             (CMAC_GEOMETRY_MIX; only on a card with >= 14 GiB that is not AMD's, with tiled resources from tier 2 \
             and CMAC_GEOMETRY_WHOLE unset)"
        );
        on
    })
}

/// Whether the mix may be on: on a card whose buffers would all be committed whole by its
/// memory alone (`whole_set`: what `CMAC_GEOMETRY_WHOLE` says, which wins), that is not AMD's
/// (its memory system stays as it is), and that can map a buffer by chunk (`tier`, asked last:
/// with `CMAC_RT_WHOLE` or under Wine every buffer is whole).
fn geometry_mix_for(whole_set: Option<bool>, dedicated_vram: u64, amd: bool, tier: impl FnOnce() -> i32) -> bool {
    whole_set.is_none() && geometry_whole_fits(dedicated_vram) && !amd && tier() >= Class::Geometry.tier()
}

/// Whether the next large buffer of streamed geometry is committed whole in VRAM instead of
/// tile-mapped, with `whole` of them so already (the caller's count: this is asked under its
/// lock too).
///
/// On a card with >= 14 GiB dedicated VRAM: each `UpdateTileMappings` on the graphics queue
/// stalls the copy queue (`Host::copies_behind_tiles`), causing streaming hitches; `pieces`
/// commits a DEFAULT VRAM buffer whole then (zero system RAM commit).
pub(crate) fn geometry_next_whole(host: &crate::host::Host, whole: u64) -> bool {
    let vram = host.adapter_memory();
    let all = geometry_whole(vram);
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::info!(
            vram_mb = vram >> 20,
            whole = all,
            "streamed geometry: buffers committed whole in VRAM where whole, else tile-mapped \
             (by dedicated VRAM >= 14 GiB unless CMAC_GEOMETRY_WHOLE says)"
        );
    });
    geometry_next_whole_for(all, geometry_mix(), whole)
}

/// [`geometry_next_whole`] with what the card and the switches say given: `all` of them whole,
/// or with the `mix` the first [`GEOMETRY_MIX_WHOLE`].
pub(crate) fn geometry_next_whole_for(all: bool, mix: bool, whole: u64) -> bool {
    if mix { whole < GEOMETRY_MIX_WHOLE } else { all }
}

impl Sparse {
    /// A reserved buffer of `size` bytes (on `chunk`, whole tiles) starting in `state`, with
    /// unordered access, nothing mapped. `None` below the tiled resources tier its class needs
    /// ([`Class::tier`]), or where it cannot be made (said once): the caller makes the buffer
    /// whole. (Whether one of streamed geometry is to be whole anyway its caller asks first,
    /// [`geometry_next_whole`].)
    pub(crate) fn new(size: u64, chunk: u64, state: D3D12_RESOURCE_STATES, class: Class) -> Option<Arc<Sparse>> {
        let host = crate::host::host()?;
        if tier(&host.device) < class.tier() || chunk == 0 || !chunk.is_multiple_of(TILE) {
            return None;
        }
        let width = round_up_to_chunk(size, chunk)?;
        if width / chunk > u64::from(u32::MAX) {
            return None;
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: width,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a buffer.
        let r = {
            let _making = crate::releases::making();
            unsafe { host.device.CreateReservedResource(&desc, state, None, &mut made) }
        };
        let Some(resource) = r.as_ref().ok().and(made) else {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(error = ?r.err(), size, "a reserved buffer could not be made: made whole instead (said once)");
            });
            return None;
        };
        let id = {
            let mut r = registry();
            let id = r.next;
            r.next += 1;
            r.buffers.insert(
                id,
                Entry { resource: resource.clone(), chunk, width, class, chunks: BTreeMap::new(), dead: false },
            );
            id
        };
        BUFFERS[class as usize].fetch_add(1, Ordering::Relaxed);
        RESERVED[class as usize].fetch_add(width, Ordering::Relaxed);
        Some(Arc::new(Sparse { id, resource, width, chunk, class }))
    }

    /// The buffer (its width the size asked for, on its chunk).
    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// A span of the `len` bytes at `at` (from its start): every chunk they touch counts a user
    /// more, and one with no memory takes a piece of a heap now. `None` (counted, said once)
    /// where a piece cannot be had: nothing is taken. `None` too for bytes past its end (not
    /// reached: its users' ranges lie in it).
    pub(crate) fn span(self: &Arc<Self>, at: u64, len: u64) -> Option<Span> {
        let (first, last) = span_chunks(self.width, self.chunk, at, len)?;
        let host = crate::host::host()?;
        let mut r = registry();
        let Registry { buffers, to_map, .. } = &mut *r;
        let entry = buffers.get_mut(&self.id)?;
        for c in first..=last {
            if let Some(k) = entry.chunks.get_mut(&c) {
                k.users += 1;
                k.idle_at = None;
                continue;
            }
            match crate::heaps::tiles(&host.device, crate::heaps::Kind::Card, self.class.pool(), self.chunk) {
                Some(tiles) => {
                    entry.chunks.insert(c, Chunk { users: 1, tiles, mapped: false, idle_at: None });
                    to_map.insert((self.id, c));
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
                            "no heap memory for a chunk of a reserved buffer: what would use it is refused (said once, \
                             counted)"
                        );
                    });
                    return None;
                }
            }
        }
        if !r.to_map.is_empty() {
            PENDING.store(true, Ordering::Release);
        }
        Some(Span { sparse: self.clone(), first, last })
    }
}

impl Drop for Sparse {
    /// Its chunks that are not mapped give their pieces back now; those mapped are mapped to
    /// NULL at the next [`send`], and the buffer goes then. (No span of it is left: each holds
    /// it.)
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
            crate::host::retire(resource);
        }
    }
}

impl Span {
    /// Its chunks: the buffer's id, the first and the last.
    pub(crate) fn chunks(&self) -> (u64, u32, u32) {
        (self.sparse.id, self.first, self.last)
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        release(&mut registry(), self.sparse.id, self.first, self.last);
    }
}

/// Chunks `first` to `last` of buffer `id` count a user less (under [`SPARSE`]'s lock). One
/// left with none gives its piece back if it is not mapped (nothing on a queue maps it), else
/// stands idle from now.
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

/// A mapping to send: tiles of `resource` from `tile`, `tiles` of them, to a heap's tiles from
/// the second of `heap`, or to NULL.
struct Op {
    resource: ID3D12Resource,
    tile: u32,
    tiles: u32,
    heap: Option<(ID3D12Heap, u32)>,
}

/// The buffers' queue operations, ahead of the lists of the submission being prepared
/// (`Host::submit`, under the submission lock): every taken chunk mapped; every chunk idle for
/// [`IDLE_US`], and every mapped chunk of a buffer that ended, mapped to NULL, its piece going
/// back once this submission has finished (and an ended buffer with it).
pub(crate) fn send(host: &crate::host::Host) {
    send_part(host, true);
}

/// [`send`]'s new mappings only (`CMAC_AMD_TILES_FIRST`, AMD cards only,
/// `crate::amd_speed::pieces_host::tiles_first`): every taken chunk mapped, but those of a buffer
/// that ended, which stay with its unmaps; the idle and ended chunks' unmaps are left for [`send`]
/// at its place. The number of mappings sent.
// (Called from a hook the registry applies, `tiles_first::send_first`.)
#[allow(dead_code)]
pub(crate) fn send_maps(host: &crate::host::Host) -> usize {
    send_part(host, false)
}

/// [`send`] (`unmaps_too`) or [`send_maps`]; the number of mappings sent.
fn send_part(host: &crate::host::Host, unmaps_too: bool) -> usize {
    if !PENDING.load(Ordering::Acquire) {
        return 0;
    }
    let now = crate::host::now_us();
    // Asked before the registry's lock (the card figures take their own).
    let idle_us = idle_timeout_us();
    let (mut maps, mut unmaps) = (Vec::new(), Vec::new());
    // Whether a chunk of the pieces' buffers is among those mapped (module comment).
    let mut geometry = false;
    // Whether any mapping or unmapping is of the pieces' buffers, which the copy queue writes.
    let mut geometry_any = false;
    let mut back: Vec<crate::heaps::Tiles> = Vec::new();
    let mut ended: Vec<ID3D12Resource> = Vec::new();
    {
        let mut r = registry();
        let Registry { buffers, to_map, idle, dead, .. } = &mut *r;
        // (New mappings only: a dead buffer's stay for [`send`], with its unmaps.)
        let mut kept: Vec<(u64, u32)> = Vec::new();
        for (id, c) in std::mem::take(to_map) {
            let Some(e) = buffers.get_mut(&id) else { continue };
            if !unmaps_too && e.dead {
                kept.push((id, c));
                continue;
            }
            let Some(k) = e.chunks.get_mut(&c) else { continue };
            if k.mapped {
                continue;
            }
            k.mapped = true;
            geometry |= e.class == Class::Geometry;
            geometry_any |= e.class == Class::Geometry;
            let tiles = (e.chunk / TILE) as u32;
            maps.push(Op {
                resource: e.resource.clone(),
                tile: c * tiles,
                tiles,
                heap: Some((k.tiles.heap().clone(), (k.tiles.at() / TILE) as u32)),
            });
            MAPPED[e.class as usize].fetch_add(1, Ordering::Relaxed);
            MAPS[e.class as usize].fetch_add(1, Ordering::Relaxed);
        }
        to_map.extend(kept);
        while let Some(&(at, id, c)) = idle.front() {
            if !unmaps_too {
                break;
            }
            if at + idle_us > now {
                break;
            }
            idle.pop_front();
            let Some(e) = buffers.get_mut(&id).filter(|e| !e.dead) else { continue };
            if !e.chunks.get(&c).is_some_and(|k| k.mapped && k.users == 0 && k.idle_at == Some(at)) {
                continue;
            }
            let Some(k) = e.chunks.remove(&c) else { continue };
            geometry_any |= e.class == Class::Geometry;
            let tiles = (e.chunk / TILE) as u32;
            unmaps.push(Op { resource: e.resource.clone(), tile: c * tiles, tiles, heap: None });
            back.push(k.tiles);
            let class = e.class as usize;
            MAPPED[class].fetch_sub(1, Ordering::Relaxed);
            UNMAPS[class].fetch_add(1, Ordering::Relaxed);
            HELD[class].fetch_sub(e.chunk, Ordering::Relaxed);
        }
        let dead_now = if unmaps_too { std::mem::take(dead) } else { Vec::new() };
        for id in dead_now {
            let Some(e) = buffers.remove(&id) else { continue };
            geometry_any |= e.class == Class::Geometry;
            let (tiles, class) = ((e.chunk / TILE) as u32, e.class as usize);
            for (c, k) in e.chunks {
                unmaps.push(Op { resource: e.resource.clone(), tile: c * tiles, tiles, heap: None });
                back.push(k.tiles);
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
    // D3D12's debug layer calls a mapping of a resource while another queue has writes to it in
    // the air a race. The graphics queue goes behind the copies sent so far first. The copy
    // queue only waits for mappings signalled before this (`Host::copies_behind_tiles`), so
    // neither waits for the other. Unmaps already went behind the copies here (upstream #2378,
    // `Host::tiles_send`); this adds the new mappings, on every card.
    // `CMAC_TILES_AFTER_COPIES=0` leaves it out.
    if geometry_any && (!unmaps.is_empty() || !maps.is_empty()) && tiles_after_copies() {
        host.tiles_behind_copies();
    }
    if !unmaps.is_empty() {
        // (Counted with `CMAC_AMD_TILES_FIRST` or the speed plan's counters only.)
        crate::amd_speed::pieces_host::tiles_first::unmaps_left();
        host.tiles_send(true, |queue| update(queue, &mut unmaps));
    }
    let sent = maps.len();
    if !maps.is_empty() {
        host.tiles_send(false, |queue| update(queue, &mut maps));
    }
    if geometry {
        host.geometry_tiles_sent();
    }
    // The buffers before their pieces: no buffer left maps a piece given back.
    if !back.is_empty() || !ended.is_empty() {
        // (Only let go: by the reaper, with no creation under way; 2026-12-22.)
        crate::host::retire_gone(back.iter().map(crate::heaps::Tiles::bytes).sum(), (ended, back));
    }
    sent
}

/// Whether the pieces' mappings go behind the copy queue's writes ([`send`]): on unless
/// `CMAC_TILES_AFTER_COPIES=0`.
fn tiles_after_copies() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| tiles_after_copies_for(std::env::var("CMAC_TILES_AFTER_COPIES").ok().as_deref()))
}

/// [`tiles_after_copies`] of the switch's value.
fn tiles_after_copies_for(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

/// `ops` on `queue`: one `UpdateTileMappings` a buffer and heap (to NULL: a buffer).
fn update(queue: &ID3D12CommandQueue, ops: &mut [Op]) {
    let key = |o: &Op| (o.resource.as_raw() as usize, o.heap.as_ref().map_or(0, |h| h.0.as_raw() as usize));
    ops.sort_by_key(key);
    for group in ops.chunk_by(|a, b| key(a) == key(b)) {
        let coords: Vec<D3D12_TILED_RESOURCE_COORDINATE> =
            group.iter().map(|o| D3D12_TILED_RESOURCE_COORDINATE { X: o.tile, Y: 0, Z: 0, Subresource: 0 }).collect();
        let sizes: Vec<D3D12_TILE_REGION_SIZE> =
            group.iter().map(|o| D3D12_TILE_REGION_SIZE { NumTiles: o.tiles, UseBox: false.into(), ..Default::default() }).collect();
        let flags: Vec<D3D12_TILE_RANGE_FLAGS> = group
            .iter()
            .map(|o| if o.heap.is_some() { D3D12_TILE_RANGE_FLAG_NONE } else { D3D12_TILE_RANGE_FLAG_NULL })
            .collect();
        let offsets: Vec<u32> = group.iter().map(|o| o.heap.as_ref().map_or(0, |h| h.1)).collect();
        let counts: Vec<u32> = group.iter().map(|o| o.tiles).collect();
        let n = group.len() as u32;
        // SAFETY: our queue, a live reserved buffer and heap; arrays of `n` each; the regions lie
        // in the buffer and the heap ranges in the heap (pieces of it).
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

/// The bytes with memory of `class`'s reserved buffers now, and the chunks of
/// them mapped: for each minute's line of the streamed geometry
/// (`crate::pieces::minute`, 2026-12-25).
pub(crate) fn held(class: Class) -> (u64, u64) {
    (HELD[class as usize].load(Ordering::Relaxed), MAPPED[class as usize].load(Ordering::Relaxed))
}

/// Of `class`'s reserved buffers since the start: chunks mapped, chunks unmapped, and spans
/// refused for want of heap memory. For the same line as [`held`].
pub(crate) fn since_start(class: Class) -> [u64; 3] {
    [&MAPS, &UNMAPS, &REFUSED].map(|n| n[class as usize].load(Ordering::Relaxed))
}

/// A class's counts for the ray-tracing report.
#[cfg(feature = "diagnostics")]
pub(crate) struct Counts {
    /// The device's tiled resources tier (0: none, or not asked yet).
    pub(crate) tier: i32,
    /// Reserved buffers alive, their bytes, bytes with memory (chunks taken or mapped), chunks
    /// mapped.
    pub(crate) buffers: u64,
    pub(crate) reserved: u64,
    pub(crate) held: u64,
    pub(crate) mapped: u64,
    /// Since the start: buffers made whole in place of reserved ones, spans refused for want
    /// of heap memory.
    pub(crate) whole: u64,
    pub(crate) refused: u64,
    /// Since the last report: chunks mapped, unmapped.
    pub(crate) maps: u64,
    pub(crate) unmaps: u64,
}

/// [`Counts`] of `class` (the report takes those since the last).
#[cfg(feature = "diagnostics")]
pub(crate) fn counts(class: Class) -> Counts {
    let i = class as usize;
    let get = |a: &[AtomicU64; CLASSES]| a[i].load(Ordering::Relaxed);
    let since = |a: &[AtomicU64; CLASSES], reported: &[AtomicU64; CLASSES]| {
        let now = get(a);
        now.saturating_sub(reported[i].swap(now, Ordering::Relaxed))
    };
    Counts {
        tier: TIER.load(Ordering::Relaxed).max(0),
        buffers: get(&BUFFERS),
        reserved: get(&RESERVED),
        held: get(&HELD),
        mapped: get(&MAPPED),
        whole: get(&WHOLE),
        refused: get(&REFUSED),
        maps: since(&MAPS, &REPORTED[0]),
        unmaps: since(&UNMAPS, &REPORTED[1]),
    }
}

#[cfg(test)]
mod span_tests {
    // (2026-12-11, round 3 upstream sync: upstream #5848's wine_no_sparse test joins ours.)
    use super::{geometry_whole_asked, geometry_whole_fits, idle_timeout_for, round_up_to_chunk, span_chunks, tiles_after_copies_for, wine_no_sparse};
    use super::{GEOMETRY_MIX_WHOLE, geometry_mix_for, geometry_next_whole_for};

    /// `CMAC_GEOMETRY_MIX`: only on a card that commits every buffer whole by its memory and can
    /// map one by chunk; an AMD card, a smaller one and one told by `CMAC_GEOMETRY_WHOLE` stay as
    /// they are, and are not asked for their tier.
    #[test]
    fn the_mix_is_only_for_cards_whole_by_their_memory_that_can_map_chunks() {
        let card = 16_064 << 20;
        assert!(geometry_mix_for(None, card, false, || 2));
        assert!(geometry_mix_for(None, card, false, || 3));
        // Tier 1, and 0 (none, `CMAC_RT_WHOLE`, Wine).
        assert!(!geometry_mix_for(None, card, false, || 1));
        assert!(!geometry_mix_for(None, card, false, || 0));
        for (whole_set, vram, amd) in
            [(Some(true), card, false), (Some(false), card, false), (None, 12 << 30, false), (None, 0, false), (None, card, true)]
        {
            assert!(!geometry_mix_for(whole_set, vram, amd, || unreachable!()), "{whole_set:?} {vram} {amd}");
        }
    }

    /// Without the mix the card's answer for every buffer; with it the first GiB whole.
    #[test]
    fn the_mix_commits_the_first_buffers_whole_and_no_other() {
        assert_eq!(GEOMETRY_MIX_WHOLE * crate::pieces::LARGE, 1 << 30);
        for whole in 0..12 {
            assert!(geometry_next_whole_for(true, false, whole));
            assert!(!geometry_next_whole_for(false, false, whole));
            assert_eq!(geometry_next_whole_for(true, true, whole), whole < 4, "{whole}");
        }
    }

    #[test]
    fn sparse_idle_timeout_shortens_under_over_budget_pressure() {
        assert_eq!(idle_timeout_for(0, || false), 2_000_000);
        assert_eq!(idle_timeout_for(2, || false), 2_000_000);
        assert_eq!(idle_timeout_for(0, || true), 500_000);
        assert_eq!(idle_timeout_for(3, || unreachable!()), 500_000);
        assert_eq!(idle_timeout_for(4, || unreachable!()), 500_000);
    }

    #[test]
    fn geometry_whole_switch_reads_on_off_and_leaves_the_rest_to_the_card() {
        use std::ffi::OsStr;
        for on in ["1", "on", " ON "] {
            assert_eq!(geometry_whole_asked(Some(OsStr::new(on))), Some(true), "{on:?}");
        }
        for off in ["0", "off", "Off"] {
            assert_eq!(geometry_whole_asked(Some(OsStr::new(off))), Some(false), "{off:?}");
        }
        for card in [None, Some(""), Some("auto"), Some("2"), Some("whole")] {
            assert_eq!(geometry_whole_asked(card.map(OsStr::new)), None, "{card:?}");
        }
    }

    #[test]
    fn geometry_whole_threshold_includes_16gb_cards_with_os_reserve_and_excludes_12gb() {
        // Unknown (0), 8 GB, and 12 GB cards stay sparse/tiled.
        assert!(!geometry_whole_fits(0));
        assert!(!geometry_whole_fits(8 << 30));
        assert!(!geometry_whole_fits(12 << 30));
        assert!(!geometry_whole_fits((14 << 30) - 1));
        // 14 GiB boundary and 16 GB cards with slightly < 16,384 MiB reported VRAM.
        assert!(geometry_whole_fits(14 << 30));
        assert!(geometry_whole_fits(16_064 << 20));
        assert!(geometry_whole_fits(16_338 << 20));
        assert!(geometry_whole_fits(24 << 30));
    }

    #[test]
    fn rounds_nonempty_width_without_overflow() {
        assert_eq!(round_up_to_chunk(0, 4), Some(4));
        assert_eq!(round_up_to_chunk(4, 4), Some(4));
        assert_eq!(round_up_to_chunk(5, 4), Some(8));
        assert_eq!(round_up_to_chunk(u64::MAX, 4), None);
        assert_eq!(round_up_to_chunk(1, 0), None);
    }

    #[test]
    fn span_uses_one_byte_for_zero_length_and_clamps_to_width() {
        assert_eq!(span_chunks(16, 4, 3, 0), Some((0, 0)));
        assert_eq!(span_chunks(16, 4, 3, 2), Some((0, 1)));
        assert_eq!(span_chunks(16, 4, 12, 100), Some((3, 3)));
        assert_eq!(span_chunks(16, 4, 16, 1), None);
    }

    #[test]
    fn overflowing_span_end_saturates_at_buffer_end() {
        assert_eq!(span_chunks(16, 4, 15, u64::MAX), Some((3, 3)));
        assert_eq!(span_chunks(16, 4, 8, u64::MAX), Some((2, 3)));
    }

    /// `CMAC_TILES_AFTER_COPIES`: on unless it is `0`.
    #[test]
    fn tile_mappings_go_behind_the_copies_unless_told_not_to() {
        for on in [None, Some(""), Some("1"), Some("on"), Some("00")] {
            assert!(tiles_after_copies_for(on), "{on:?}");
        }
        for off in [Some("0"), Some(" 0 ")] {
            assert!(!tiles_after_copies_for(off), "{off:?}");
        }
    }

    #[test]
    fn wine_no_sparse_is_off_only_for_trimmed_zero() {
        // Unset (or not text: `env::var` errors there too, folded into
        // `None` by the caller) keeps the Wine default, whatever it is.
        assert!(wine_no_sparse(None, true), "unset on Wine");
        assert!(!wine_no_sparse(None, false), "unset off Wine");
        // The literal `0` -- with the trailing space cmd keeps
        // (`set CMAC_WINE_NO_SPARSE=0 && ...` stores `"0 "`) gone --
        // undoes the workaround on either default.
        for value in ["0", "0 ", " 0", " 0\r"] {
            assert!(!wine_no_sparse(Some(value), true), "{value:?} on Wine");
            assert!(!wine_no_sparse(Some(value), false), "{value:?} off Wine");
        }
        // `0` is the only off word here (see the variable's docs): any
        // other set value asks for no reserved buffers, `off` included --
        // the switch words are not widened to this variable.
        for value in ["1", "", "00", "off"] {
            assert!(wine_no_sparse(Some(value), false), "{value:?}");
        }
    }
}
