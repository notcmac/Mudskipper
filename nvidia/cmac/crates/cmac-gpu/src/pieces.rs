//! Buffers of streamed memory on the card: pieces of the layer's own
//! buffers, named by addresses of the layer's.
//!
//! **What the title does.** A buffer object (`rage_gpu_buffer`) holds its
//! CPU memory at +0x18 and the address the GPU reads at +0x38 (for bind & 4
//! a constant-view record made from it). The title's `gbuf_create_resource`
//! is the one writer of both for the buffers it creates and those placed in
//! a streamed resource; on the console the two are the same bytes. The
//! streaming allocator's arena (`crate::pager`) holds the system copy of
//! every streamed buffer: the bytes the loader read, final from the place
//! to the release (`crate::streamed`), and a vertex copy's bytes, written
//! at each of its fills.
//!
//! **What is done with it.** The front end replaces `gbuf_create_resource`
//! (`apps/cmac` `pieces.rs`): a buffer whose memory lies in the arena
//! gets a piece here ([`make`]), its +0x18 stays the system copy and its
//! +0x38 is the piece's address, and the title's readers of +0x38 as a GPU
//! address (the root view setters, the ray-tracing geometry, its views and
//! resource objects, made from it by the title's own callers) name the
//! piece. Its readers of +0x18 as one are rewritten to read +0x38.
//!
//! - **The address.** A range the front end reserves beside the arena at
//!   start-up, by the same call, and never backs with memory ([`open`]): a
//!   piece's address is a number under the title's 40 bits, held wherever
//!   the title and the layer hold a title address (views, records, the
//!   raw-view directory), told apart by a range test ([`holds`]), and a CPU
//!   access through one faults at once. Each [`LARGE`] bytes of the range
//!   is a slot: a large buffer's, or one of an own buffer's.
//! - **The buffers.** Large buffers: buffers on the card of [`LARGE`]
//!   bytes (one raw-view section, `crate::memory`), which shaders may write
//!   (the compute graph's constants are written by programs), made as they
//!   are needed; pieces take their first [`LARGE`] - [`TAIL`] bytes, so a
//!   read rounded up past a piece at the end (a constant view's size to
//!   256, the packed indices' estimate) stays inside the buffer. A piece
//!   over half of one gets a committed buffer of its own, of its size and
//!   the tail.
//! - **A large buffer's memory** is where its pieces lie. The buffer is a
//!   reserved one (`crate::sparse`, class `Geometry`), its memory mapped in
//!   chunks of [`geometry_sizing`]: a piece holds the chunks it lies on from its
//!   making until its space is free again, and a chunk no piece holds is
//!   unmapped after the reserved buffers' idle time. So the card holds the
//!   pieces' bytes on its chunks, not [`LARGE`] bytes a buffer: a drive as a
//!   Series S had 611 MB of pieces in four large buffers, 1,024 MB. Pieces
//!   are placed in the fullest chunk that fits, so that lightly used ones
//!   empty ([`pick_place`]; `CMAC_GEOMETRY_FULLEST_FIRST=0`: first fit, which
//!   keeps them low and the chunks few). Where
//!   the host cannot do it (`crate::sparse` has from which tier and why)
//!   the buffer is committed whole, and on a card of 14 GiB or more every one is
//!   (`crate::sparse::geometry_next_whole`). With `CMAC_GEOMETRY_MIX` only the
//!   first four are there, the later ones are reserved, and a piece goes to a
//!   reserved one only when no whole one has room for it ([`place_in`]).
//! - **A piece** is a range of one: on 256 bytes (a constant view's
//!   alignment), its length the buffer's count times stride rounded up to
//!   256. Free space per large buffer: free runs in 256-byte units
//!   ([`Space`]).
//! - **Bytes up.** At the making the system copy's bytes are read into
//!   upload memory on the making thread (a placed buffer's are final then);
//!   a vertex copy's go up again at each fill ([`filled`]). The copies go
//!   to the copy queue ahead of the next host submission, which runs behind
//!   them (`Host::pieces_send`, [`take`]). Upload bytes waiting are bounded
//!   ([`MOST`]): a making past the bound waits for a submission to take
//!   them, at most a second. The table's lock protects the table: upload
//!   memory is made with no lock held and installed under the lock
//!   afterwards ([`upload`]).
//! - **A piece lives as long as its buffer object.** It is made where the
//!   title makes the object's resource (`gbuf_create_resource`) and
//!   released where the title ends it: `gbuf_release`, which every buffer
//!   class's destructor reaches while the object has memory or a resource,
//!   and which the title also calls on an object it will make again
//!   ([`ended`], told by the front end's detour). Some placed objects the
//!   title never ends: their headers are file data in a chunk, gone when
//!   the chunk is used again.
//!   Those are released
//!   with the system copy: every piece whose system range meets memory the
//!   streaming allocator takes back, a block or a small page's slots
//!   (`crate::pager`, [`released`]), whatever the memory was handed out
//!   for. A released piece's space, and an own buffer's slots, are free
//!   again once the host submissions started before the release have
//!   finished. The title releases memory and waits for no GPU work, and
//!   nothing of its ties a release to the lists that name the buffer:
//!   a list it recorded before a release and sends after the rest reads
//!   what the space holds by then, as the console's card reads memory the
//!   title has freed.
//! - **Several buffer objects over the same bytes.** The title makes more
//!   than one buffer object over one range, or over a part of another's (a
//!   geometry's vertex buffer and its meshlet descriptors' buffers; the
//!   instance lists of map data, each a part of the data another object
//!   holds). Each object has a piece of its own, with the bytes as they
//!   are at its making: nothing is concluded from two objects' addresses
//!   meeting, as nothing tells whether the earlier one is still the
//!   title's. The title's CPU code writes no placed buffer's bytes after
//!   the load, so the copies are equal; a program's write through one
//!   object is not seen through another (the compute graph's constants,
//!   the one place the title does that, name their source's piece:
//!   [`alias_source`]). The makings over bytes a live piece has are
//!   counted, with those bytes.
//! - **Found** by address (a bind; the layer's reads, [`system`]), by
//!   system range (the release, the fills) and by buffer object (the
//!   compute graph's constants, [`alias_source`]).
//!
//! **A bind.** Each large or own buffer has one host copy object
//! (`Shadow::pieces`), owned (the card's memory is the only holder) and
//! never refreshed; `crate::shadow` `found` answers an address in the range
//! with it ([`answer`]) before anything else, so every path that reaches
//! the card through a title address serves pieces with no change. Shader
//! writes declared into one mark the piece ([`gpu_written`]): it is the
//! GPU's from then on, and nothing is copied back.
//!
//! **Where the layer itself reads or writes memory at an address it was
//! given**, a piece's address is not memory. A read goes to the piece's
//! system copy ([`readable`]), counted when a program was declared to
//! write the piece; a write is refused and counted ([`refused`]); none is
//! expected. A copy to or from a piece is made on the card (`crate::list`
//! `copy_owned`).
//!
//! Diagnostics builds count it in the frame lines ([`report`]), with the
//! title's premises the design rests on.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::shadow::Shadow;

/// A large buffer's bytes, and a slot of the address range.
pub(crate) const LARGE: u64 = 256 << 20;
/// The bytes at the end of every buffer no piece takes.
const TAIL: u64 = 1 << 20;
/// A piece's alignment and unit.
const UNIT: u64 = 256;
/// The units of a large buffer pieces may take.
const UNITS: u32 = ((LARGE - TAIL) / UNIT) as u32;
/// A piece over this many bytes gets a buffer of its own.
const OWN: u64 = LARGE / 2;
/// The bytes of a large buffer that get their memory together: large enough that the
/// pieces made and released each frame map and unmap few of them (a mapping is an
/// operation on the graphics queue, which the copy queue then waits for:
/// `Host::copies_behind_tiles`), small against what a buffer holds. A card of 14 GiB or
/// more has none of these: its geometry is committed whole (`crate::sparse`,
/// `CMAC_GEOMETRY_WHOLE`; all of it but with `CMAC_GEOMETRY_MIX`).
pub(crate) const CHUNK_NORMAL: u64 = 4 << 20;
pub(crate) const CHUNK_TIGHT: u64 = 2 << 20;
/// On a card whose budget is under 10 GiB (2026-12-25): in chunks of 2 MiB an 8 GB
/// card held 290 to 376 MB of card memory with nothing in it, of 1,340.
pub(crate) const CHUNK_SMALL: u64 = 1 << 20;
/// How long an emptied chunk is taken to be mapped still ([`pick_place`]): under the
/// reserved buffers' shortest idle time.
const RECENT_EMPTY_MS: u64 = 450;
/// Upload memory is cut from buffers of this size; a request over
/// [`OWN_UPLOAD`] gets a buffer of its own.
const UPLOAD: u64 = 32 << 20;
const OWN_UPLOAD: u64 = 8 << 20;
/// The most upload bytes that wait for a submission before a making waits.
const MOST: u64 = 256 << 20;
/// The arena's bytes one entry of the index by system copy stands for.
const REACH: usize = 1 << 16;

/// `CMAC_GEOMETRY_HEAPS`: the streamed geometry's chunks in heaps of their own
/// (`crate::heaps::Kind::CardGeometryTiles`), and 2 MiB chunks where the card has little
/// room.
pub(crate) fn geometry_heaps_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_GEOMETRY_HEAPS", "streamed geometry's chunks in heaps of their own, sized by the budget")
}

/// A `CMAC_GEOMETRY_CHUNK_MB` value: 1, 2 or 4.
fn parse_chunk_override(raw: &str) -> Option<u64> {
    match raw.trim() {
        "1" => Some(1 << 20),
        "2" => Some(2 << 20),
        "4" => Some(4 << 20),
        _ => None,
    }
}

fn chunk_size_for(tight: bool, small: bool, asked: Option<u64>) -> u64 {
    asked.unwrap_or(match (tight, small) {
        (true, true) => CHUNK_SMALL,
        (true, false) => CHUNK_TIGHT,
        (false, _) => CHUNK_NORMAL,
    })
}

/// The geometry's chunk, in bytes, and whether its heaps are the small ones: asked
/// together once the host is there, and then for the run (`CMAC_GEOMETRY_CHUNK_MB` 1, 2
/// or 4 sets the chunk; a heap has as many chunks as before then).
pub(crate) fn geometry_sizing() -> (u64, bool) {
    static SIZING: OnceLock<(u64, bool)> = OnceLock::new();
    if let Some(&sizing) = SIZING.get() {
        return sizing;
    }
    let asked = std::env::var("CMAC_GEOMETRY_CHUNK_MB").ok().and_then(|raw| {
        let parsed = parse_chunk_override(&raw);
        if parsed.is_none() {
            tracing::warn!("CMAC_GEOMETRY_CHUNK_MB is 1, 2 or 4: {raw:?} is not taken, the chunk goes by the budget");
        }
        parsed
    });
    // Not kept before there is a host: nothing is made with it then.
    let Some(host) = crate::host::host_if_initialized() else {
        return (chunk_size_for(false, false, asked), false);
    };
    *SIZING.get_or_init(|| {
        let tight = geometry_heaps_on() && crate::heaps::geometry_tight(host.adapter_memory());
        let chunk = chunk_size_for(tight, crate::cardmem::tight_budget(), asked);
        tracing::info!(chunk_mb = chunk >> 20, tight, asked = asked.is_some(), "streamed geometry: the chunk its memory is mapped by (CMAC_GEOMETRY_CHUNK_MB, CMAC_GEOMETRY_HEAPS)");
        (chunk, tight)
    })
}

/// [`pick_place`] instead of the first fit, unless `CMAC_GEOMETRY_FULLEST_FIRST=0`.
fn fullest_first() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on_unless_off("CMAC_GEOMETRY_FULLEST_FIRST");
        tracing::info!(on, "perf: streamed geometry's pieces go to the fullest chunk that fits (CMAC_GEOMETRY_FULLEST_FIRST, on unless 0)");
        on
    })
}

/// The reserved range: start and length (0 before [`open`]).
static RANGE: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// The address range `[base, base + len)` was reserved for pieces (by the
/// front end, beside the arena, before the title runs).
pub fn open(base: usize, len: usize) {
    let slots = len as u64 / LARGE;
    RANGE[0].store(base as u64, Relaxed);
    RANGE[1].store(slots * LARGE, Relaxed);
    *SHADOWS.write().unwrap_or_else(|e| e.into_inner()) = vec![None; slots as usize];
    LENT.iter().for_each(|at| at.store(std::ptr::null_mut(), Ordering::Release));
    tracing::debug!(
        base = format_args!("{base:#x}"),
        len = format_args!("{:#x}", slots * LARGE),
        slots,
        "pieces: buffers of streamed memory are named by addresses in this range"
    );
}

/// The address range could not be reserved: no buffer gets a piece (said).
pub fn not_reserved(len: usize) {
    tracing::warn!(
        len = format_args!("{len:#x}"),
        "pieces: their address range could not be reserved; streamed buffers are served from title memory"
    );
}

/// Whether `[at, at + len)` starts in the range of pieces' addresses.
#[inline]
pub fn holds(at: u64, len: u64) -> bool {
    let _ = len;
    let (base, size) = (RANGE[0].load(Relaxed), RANGE[1].load(Relaxed));
    at.wrapping_sub(base) < size
}

/// The classes of buffer objects a piece is counted by: the vtables of a
/// buffer placed in a streamed resource (`gbuf_place_from_resource`) and of
/// a vertex buffer (`gbuf_vertex_buffer_create`; in the arena, a vertex
/// copy's). Set by the front end before the title runs.
static CLASSES: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

pub fn classes(placed: usize, vertex: usize) {
    CLASSES[0].store(placed, Relaxed);
    CLASSES[1].store(vertex, Relaxed);
}

/// A piece's kind, by its buffer object's class; for the report only.
/// The class of placed buffers is also that of the title's plain buffer
/// objects whose bind has no vertex, index or constant bit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Placed = 0,
    VertexCopy = 1,
    Other = 2,
}

#[cfg(feature = "diagnostics")]
const KINDS: [&str; 3] = ["placed", "vertex copy", "other"];

fn kind_of(vtable: usize) -> Kind {
    if vtable != 0 && vtable == CLASSES[0].load(Relaxed) {
        Kind::Placed
    } else if vtable != 0 && vtable == CLASSES[1].load(Relaxed) {
        Kind::VertexCopy
    } else {
        Kind::Other
    }
}

struct Piece {
    /// Which making this is (a copy queued for an older one is dropped).
    id: u64,
    /// The slot of its buffer, its offset there and its bytes (on 256).
    slot: u32,
    offset: u64,
    len: u64,
    /// The system copy: the buffer object's memory, and the bytes it uses
    /// (count x stride).
    system: usize,
    used: usize,
    object: usize,
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    bind: u16,
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    kind: Kind,
    /// A program was declared to write it.
    written: bool,
    /// The chunks of its buffer it lies on, where the buffer is a reserved
    /// one: they keep their memory while this is held.
    span: Option<crate::sparse::Span>,
    /// A bind was answered from it (diagnostics).
    #[cfg(feature = "diagnostics")]
    bound: bool,
}

impl Piece {
    fn meets(&self, a: usize, b: usize) -> bool {
        self.system < b && a < self.system + self.used.max(1)
    }
}

/// A buffer of pieces: a large one (its free units) or one of its own.
struct Buffer {
    resource: ID3D12Resource,
    /// The slots it takes.
    slots: u32,
    /// A large buffer's room; `None`: a piece's own buffer.
    space: Option<Space>,
    /// A large buffer that is a reserved one: its memory follows its
    /// pieces' spans.
    sparse: Option<Arc<crate::sparse::Sparse>>,
}

/// A large buffer's room: its free units (first unit to units, apart), and the units used
/// of each chunk. Both change together, under [`STATE`]; the units of a piece that waits
/// for submissions are used until they are given back.
struct Space {
    free: BTreeMap<u32, u32>,
    chunk_units: u32,
    chunk_used: Vec<u32>,
    chunk_emptied_ms: Vec<u64>,
    /// The chunks' counts are kept (always, unless `CMAC_AMD_WHOLE_FIRST_FIT`
    /// on an AMD card made the buffer whole and untracked,
    /// `crate::amd_speed::pieces_host::whole_first_fit`): an untracked room
    /// is placed by the first fit only, never by [`pick_place`].
    tracked: bool,
    /// The units taken (sc-streaming-06's room count, `crate::amd_speed::pieces_host::make_unlocked`,
    /// and [`minute`]'s; no placement reads it).
    used: u32,
    /// The buffer is committed whole ([`State::install`]): for [`place_in`]'s order and
    /// [`State::whole_large`].
    whole: bool,
}

impl Space {
    fn new(chunk: u64) -> Self {
        let count = (LARGE / chunk) as usize;
        Self {
            free: BTreeMap::from([(0, UNITS)]),
            chunk_units: (chunk / UNIT) as u32,
            chunk_used: vec![0; count],
            chunk_emptied_ms: vec![0; count],
            tracked: true,
            used: 0,
            whole: false,
        }
    }

    /// A room of a buffer committed whole with the switch on (sc-diagnostics-06):
    /// its chunks' counts are not kept.
    fn untracked(chunk: u64) -> Self {
        Self { tracked: false, ..Self::new(chunk) }
    }

    fn chunk_range(&self, c: usize) -> (u32, u32) {
        let start = c as u32 * self.chunk_units;
        (start, (start + self.chunk_units).min(UNITS))
    }

    fn chunk_cap(&self, c: usize) -> u32 {
        let (start, end) = self.chunk_range(c);
        end.saturating_sub(start)
    }

    fn take(&mut self, first: u32, n: u32) {
        take_range(&mut self.free, first, n);
        self.used += n;
        self.adjust_chunks(first, n, true, 0);
    }

    /// A rollback passes zero so it cannot advertise a failed mapping as recent.
    fn release(&mut self, first: u32, n: u32, now_ms: u64) {
        give(&mut self.free, first, n);
        self.used = self.used.saturating_sub(n);
        self.adjust_chunks(first, n, false, now_ms);
    }

    fn adjust_chunks(&mut self, first: u32, n: u32, add: bool, now_ms: u64) {
        if !self.tracked {
            return;
        }
        let end = first + n;
        let mut at = first;
        while at < end {
            let c = (at / self.chunk_units) as usize;
            let next = ((c as u32 + 1) * self.chunk_units).min(end);
            let delta = next - at;
            if add {
                self.chunk_used[c] += delta;
                self.chunk_emptied_ms[c] = 0;
            } else {
                self.chunk_used[c] -= delta;
                if self.chunk_used[c] == 0 {
                    self.chunk_emptied_ms[c] = now_ms;
                }
            }
            at = next;
        }
    }
}

/// What waits for the submissions started at a release to finish.
enum Rest {
    /// Units of a large buffer, with the chunks the piece held: a list
    /// started before the release may still read them.
    Units(u32, u32, u32, Option<crate::sparse::Span>),
    /// An own buffer's slots.
    Own(u32),
}

struct Upload {
    buffer: ID3D12Resource,
    data: *mut u8,
    used: u64,
}

/// Objects removed from `State` during [`State::settle`] to be dropped
/// after releasing `STATE` (and offloaded to `cmac-reaper` on the submit path).
// (Held only to be dropped: nothing reads them.)
#[allow(dead_code)]
enum SettledDrop {
    Span(crate::sparse::Span),
    Buffer(Buffer),
}
// SAFETY: `ID3D12Resource`, `Sparse`, and `Span` are free-threaded / Send.
unsafe impl Send for SettledDrop {}

#[derive(Default)]
struct State {
    /// By first slot.
    buffers: BTreeMap<u32, Buffer>,
    /// Slots taken, by any buffer.
    taken: Vec<bool>,
    /// By address.
    pieces: BTreeMap<u64, Piece>,
    /// By each [`REACH`] bytes of the arena its system copy meets (pieces'
    /// system ranges may meet each other's).
    by_system: crate::host::FastMap<usize, Vec<u64>>,
    /// A buffer object's piece.
    by_object: crate::host::FastMap<usize, u64>,
    resting: VecDeque<(u64, Rest)>,
    upload: Option<Upload>,
    next_id: u64,
    large_made: u64,
    own_made: u64,
    /// sc-streaming-06 (`CMAC_AMD_PIECES_MAKE_UNLOCKED` on an AMD card only; always `None` else): a
    /// large buffer made outside the lock, installed by the next placement that finds no room.
    spare: Option<Fresh>,
}

/// A buffer made and not yet given a slot ([`make_fresh`], [`State::install`]).
struct Fresh {
    resource: ID3D12Resource,
    sparse: Option<Arc<crate::sparse::Sparse>>,
    size: u64,
    chunk: u64,
}

/// A buffer's creation, with no slot yet: a reserved one where the host can for a large buffer,
/// else a committed one. Under the lock as before ([`State::new_buffer`]), or outside it
/// (sc-streaming-06, `crate::amd_speed::pieces_host::make_unlocked`). `whole`: the large buffers
/// committed whole so far ([`State::whole_large`]); the caller counts them, as it may hold the
/// lock here.
fn make_fresh(size: u64, large: bool, whole: u64) -> Option<Fresh> {
    let host = crate::host::host()?;
    let (chunk, _) = geometry_sizing();
    // A large buffer is a reserved one where the host can (module
    // comment), unless it is to be whole: in the common state, as a
    // committed one is.
    let sparse = if large {
        let sparse = if crate::sparse::geometry_next_whole(host, whole) {
            None
        } else {
            crate::sparse::Sparse::new(
                size,
                chunk,
                windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COMMON,
                crate::sparse::Class::Geometry,
            )
        };
        if sparse.is_none() {
            crate::sparse::whole(crate::sparse::Class::Geometry);
        }
        sparse
    } else {
        None
    };
    let resource = match &sparse {
        Some(s) => {
            crate::host::note_buffer("streamed geometry's pieces, reserved", s.resource(), size);
            Some(s.resource().clone())
        }
        None => host.uav_buffer(crate::hostmem::Pool::Geometry, size),
    };
    let Some(resource) = resource else {
        add(NO_BUFFER, 1);
        said_once(&SAID_BUFFER, "pieces: no buffer on the card for more pieces; buffers made from now on are served from title memory (said once; counted)");
        return None;
    };
    Some(Fresh { resource, sparse, size, chunk })
}

/// A buffer made outside the lock and not installed, let go (after the lock).
fn let_go(fresh: Fresh) {
    let Fresh { resource, sparse, size, .. } = fresh;
    if sparse.is_none() {
        crate::releases::release_one(resource, size);
    }
}
// SAFETY: D3D12 objects are free-threaded; the upload mapping is written
// only by the thread that cut its range.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Copies waiting for the next submission. Only the queued bytes leave with them: others
/// may still be preparing uploads outside the lock while a submission takes them.
#[derive(Default)]
struct Waiting {
    copies: Vec<crate::host::CopyUp>,
    preparing: u64,
    queued: u64,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Waiting {}

/// Apart from [`STATE`], so that a submission ([`take`]) waits for no thread that makes or
/// releases pieces. Taken after [`STATE`]'s lock where both are held.
static WAITING: Mutex<Waiting> = Mutex::new(Waiting { copies: Vec::new(), preparing: 0, queued: 0 });
/// Lock-free mirrors of `Waiting::copies` non-empty and the earliest
/// `State::resting` submission number so [`take`] skips the locks when idle.
static HAS_COPIES: AtomicBool = AtomicBool::new(false);
static NEXT_REST: AtomicU64 = AtomicU64::new(u64::MAX);
/// Signalled when a submission took what waited.
static DRAINED: Condvar = Condvar::new();

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    // sc-barriers-17: a wait for the lock timed with `CMAC_AMD_W0_COUNTERS` on AMD (off: one atomic
    // load, then the plain lock).
    crate::amd_speed::pieces_host::pieces_lock::lock(&STATE, false)
}

/// [`state`] for an address lookup: its waits counted apart (sc-barriers-17).
fn state_for_lookup() -> std::sync::MutexGuard<'static, Option<State>> {
    crate::amd_speed::pieces_host::pieces_lock::lock(&STATE, true)
}

/// sc-barriers-17: what the read lock's mirror holds of a piece.
fn view_of(p: &Piece) -> crate::amd_speed::pieces_host::pieces_lock::View {
    crate::amd_speed::pieces_host::pieces_lock::View {
        id: p.id,
        len: p.len,
        system: p.system,
        used: p.used,
        written: p.written,
    }
}

fn waiting() -> std::sync::MutexGuard<'static, Waiting> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

/// How full chunks are, for [`minute`]: the chunks with anything in them, by
/// the quarter of their units used (the last: over three quarters), and the
/// units used in all.
fn chunks_by_use(space: &Space, by: &mut [u64; 4], units: &mut u64) {
    for c in 0..space.chunk_used.len() {
        let (used, cap) = (space.chunk_used[c], space.chunk_cap(c));
        if used == 0 || cap == 0 {
            continue;
        }
        by[((used - 1) as usize * 4 / cap as usize).min(3)] += 1;
        *units += u64::from(used);
    }
}

/// The large buffers by how they get their memory, and the work that took since the start: the
/// last part of [`minute`]'s line. Whole ones never give back what is empty in them; those mapped
/// by chunk do, for mappings and heaps of chunks made and released.
#[derive(Default)]
struct ByKind {
    /// Large buffers committed whole, and the units used in them.
    whole: u64,
    whole_units: u64,
    /// Those mapped by chunk, and the units used in them.
    chunked: u64,
    chunked_units: u64,
    /// Since the start: chunks mapped, chunks unmapped, pieces refused for want of a chunk's
    /// memory (`crate::sparse::since_start`).
    chunks: [u64; 3],
    /// Since the start: waits of the copy queue for a mapping ([`copies_waited`]).
    copy_waits: u64,
    /// Since the start: heaps of chunks made, and released.
    heaps: [u64; 2],
    /// Since the start: buffers of one piece made.
    own_made: u64,
}

impl ByKind {
    fn count(&mut self, space: &Space) {
        let (buffers, units) =
            if space.whole { (&mut self.whole, &mut self.whole_units) } else { (&mut self.chunked, &mut self.chunked_units) };
        *buffers += 1;
        *units += u64::from(space.used);
    }

    fn text(&self) -> String {
        let mb = |units: u64| (units * UNIT) >> 20;
        let [maps, unmaps, refused] = self.chunks;
        let [made, released] = self.heaps;
        format!(
            "{} of the large buffers committed whole ({} MB, {} MB of it used), {} mapped by chunk ({} MB used); since the \
             start: {maps} chunks mapped, {unmaps} unmapped, {} waits of the copy queue for a mapping, {refused} pieces \
             refused for want of a chunk's memory, {made} heaps of chunks made, {released} released, {} buffers of one \
             piece made",
            self.whole,
            self.whole * (LARGE >> 20),
            mb(self.whole_units),
            self.chunked,
            mb(self.chunked_units),
            self.copy_waits,
            self.own_made,
        )
    }
}

/// The line of each minute of the session watch for the streamed geometry:
/// the pieces, what they take, what of it only waits for the card, and how
/// full the chunks with memory are, so that a log tells a title that streams
/// more from space lost between pieces. `None` with no piece made. (Ours,
/// 2026-12-25: on a player's 12 GB card the geometry grew from 1.05 to
/// 2.35 GB in 40 minutes, and nothing said which it was.) And the two kinds
/// of large buffers apart ([`ByKind`]).
pub(crate) fn minute() -> Option<String> {
    let (chunk, _) = geometry_sizing();
    let g = state();
    let s = g.as_ref()?;
    let (mut by, mut units, mut own, mut large) = ([0u64; 4], 0u64, 0u64, 0u64);
    let mut kinds = ByKind { own_made: s.own_made, ..ByKind::default() };
    for b in s.buffers.values() {
        match &b.space {
            Some(space) => {
                large += 1;
                chunks_by_use(space, &mut by, &mut units);
                kinds.count(space);
            }
            None => own += 1,
        }
    }
    let resting: u64 = s.resting.iter().map(|(_, r)| if let Rest::Units(_, _, n, _) = r { u64::from(*n) } else { 0 }).sum();
    let (pieces, waiting) = (s.pieces.len(), s.resting.len());
    drop(g);
    let (held, mapped) = crate::sparse::held(crate::sparse::Class::Geometry);
    let [heaps, _, free, _] = crate::heaps::kind_figures(crate::heaps::Kind::CardGeometryTiles);
    // (The heaps there are before those made: one made at the same moment can count as released.)
    let made = crate::heaps::made_of(crate::heaps::Kind::CardGeometryTiles);
    kinds.heaps = [made, made.saturating_sub(heaps)];
    kinds.chunks = crate::sparse::since_start(crate::sparse::Class::Geometry);
    kinds.copy_waits = COPY_QUEUE_WAITS.load(Relaxed);
    let mb = |b: u64| b >> 20;
    let used = units * UNIT;
    Some(format!(
        "streamed geometry: {pieces} pieces, {} MB in {large} large buffers ({} MB of it in {waiting} released pieces that wait \
         for the card), {own} buffers of one piece; {} chunks of {} MB with something in them, {} at most a quarter full, {} a \
         half, {} three quarters, {} more; memory on the card for them {} MB ({mapped} chunks mapped), so {} MB of it holds \
         nothing; {heaps} heaps with {} MB more free; {}",
        mb(used),
        mb(resting * UNIT),
        by.iter().sum::<u64>(),
        chunk >> 20,
        by[0],
        by[1],
        by[2],
        by[3],
        mb(held),
        // (Of the memory mapped by chunk, so less what lies in buffers mapped so.)
        mb(held.saturating_sub(kinds.chunked_units * UNIT)),
        mb(free),
        kinds.text(),
    ))
}

/// The host copy object of each slot (an own buffer's in each of its
/// slots), read at every bind without the state's lock.
static SHADOWS: RwLock<Vec<Option<Arc<Shadow>>>> = RwLock::new(Vec::new());

/// The slots whose large buffers' copies are lent ([`lent`]): 256 GiB of addresses.
const LENT_SLOTS: usize = 1024;

/// 2026-12-26. The copy of each slot's large buffer, once made. Such a buffer is never let go
/// (only an own one is, [`Rest::Own`]), so its copy stands for the run and every thread may
/// read it here: at every indirect draw each of them took [`SHADOWS`]' lock and the copy's
/// count, two lines of memory they all wrote.
static LENT: [AtomicPtr<Arc<Shadow>>; LENT_SLOTS] = [const { AtomicPtr::new(std::ptr::null_mut()) }; LENT_SLOTS];

/// The copy [`answer`] gives for `[address, address + len)`, lent: none for a piece with a
/// buffer of its own, and none with `CMAC_LEAN_BINDS=0` (`crate::lean`).
#[inline]
pub(crate) fn lent(address: u64, len: u64) -> Option<&'static Arc<Shadow>> {
    // (A diagnostics build notes each piece asked for, which only `answer` does.)
    if cfg!(feature = "diagnostics") || !holds(address, len) || !crate::lean::binds() {
        return None;
    }
    let copy = LENT.get(slot_of(address) as usize)?.load(Ordering::Acquire);
    // SAFETY: null, or a box `new_buffer` made and nothing frees.
    unsafe { copy.as_ref() }
}

fn slot_of(address: u64) -> u32 {
    ((address - RANGE[0].load(Relaxed)) / LARGE) as u32
}

fn slot_address(slot: u32) -> u64 {
    RANGE[0].load(Relaxed) + u64::from(slot) * LARGE
}

impl State {
    /// The piece holding `address`.
    fn at(&self, address: u64) -> Option<(&u64, &Piece)> {
        self.pieces.range(..=address).next_back().filter(|(a, p)| address < **a + p.len.max(UNIT))
    }

    /// Live pieces whose system range meets `[a, b)`, by address.
    fn meeting(&self, a: usize, b: usize) -> Vec<u64> {
        let mut found = Vec::new();
        for part in a / REACH..=(b.max(a + 1) - 1) / REACH {
            let Some(there) = self.by_system.get(&part) else { continue };
            found.extend(there.iter().copied().filter(|address| self.pieces.get(address).is_some_and(|p| p.meets(a, b))));
        }
        found.sort_unstable();
        found.dedup();
        found
    }

    /// What waited for submissions that have now finished is free again.
    /// Returns detached buffers/spans so the caller drops them outside `STATE`.
    fn settle(&mut self) -> Vec<SettledDrop> {
        let finished = crate::host::submissions().1;
        let mut dropped = Vec::new();
        while self.resting.front().is_some_and(|r| r.0 <= finished) {
            let Some((_, rest)) = self.resting.pop_front() else { break };
            add(SETTLED, 1);
            match rest {
                Rest::Units(slot, first, n, span) => {
                    if let Some(space) = self.buffers.get_mut(&slot).and_then(|b| b.space.as_mut()) {
                        space.release(first, n, crate::host::now_ms().max(1));
                    }
                    if let Some(span) = span {
                        dropped.push(SettledDrop::Span(span));
                    }
                }
                Rest::Own(slot) => {
                    if let Some(b) = self.buffers.remove(&slot) {
                        let mut shadows = SHADOWS.write().unwrap_or_else(|e| e.into_inner());
                        for s in slot..slot + b.slots {
                            self.taken[s as usize] = false;
                            if let Some(e) = shadows.get_mut(s as usize) {
                                *e = None;
                            }
                        }
                        // Views staged there answer no more.
                        let start = slot_address(slot);
                        crate::descriptor::stage::changed(start, start + u64::from(b.slots) * LARGE);
                        // Lists not yet run that still hold the host copy
                        // keep the buffer; drop outside `STATE`.
                        dropped.push(SettledDrop::Buffer(b));
                    }
                }
            }
        }
        NEXT_REST.store(self.resting.front().map_or(u64::MAX, |r| r.0), Ordering::Release);
        dropped
    }

    /// The first run of `n` free slots.
    fn free_slots(&self, n: u32) -> Option<u32> {
        let mut run = 0;
        for (i, &t) in self.taken.iter().enumerate() {
            run = if t { 0 } else { run + 1 };
            if run == n {
                return Some(i as u32 + 1 - n);
            }
        }
        None
    }

    /// A buffer of `slots` slots, `size` bytes, its host copy over its
    /// slots' addresses; `large` with all its units free.
    fn new_buffer(&mut self, slots: u32, size: u64, large: bool) -> Option<u32> {
        let slot = self.slot_for(slots)?;
        // sc-streaming-06: with the plan's counters on an AMD card and the switch off, the
        // creation under the lock is timed (off: nothing).
        let timer = large.then(crate::amd_speed::pieces_host::make_unlocked::Timer::start);
        let fresh = make_fresh(size, large, self.whole_large())?;
        let slot = self.install(slot, slots, fresh, large);
        if let Some(us) = timer.as_ref().and_then(|t| t.us()) {
            self.say_made(crate::amd_speed::pieces_host::make_unlocked::UNDER_LOCK, us, size);
        }
        Some(slot)
    }

    /// The first run of `slots` free slots (the address range made the first time), or none
    /// (counted).
    fn slot_for(&mut self, slots: u32) -> Option<u32> {
        if self.taken.is_empty() {
            self.taken = vec![false; (RANGE[1].load(Relaxed) / LARGE) as usize];
        }
        let Some(slot) = self.free_slots(slots) else {
            add(NO_SLOT, 1);
            said_once(&SAID_SLOTS, "pieces: their address range is full; buffers made from now on are served from title memory (said once; counted)");
            return None;
        };
        Some(slot)
    }

    /// The spare (sc-streaming-06) installed as a large buffer at the first free slot; `None`
    /// (and the spare let go) when the range is full.
    fn install_spare(&mut self) -> Option<Option<u32>> {
        let fresh = self.spare.take()?;
        let Some(slot) = self.slot_for(1) else {
            let_go(fresh);
            return Some(None);
        };
        let size = fresh.size;
        let slot = self.install(slot, 1, fresh, true);
        self.say_made(crate::amd_speed::pieces_host::make_unlocked::SPARE_TAKEN, 0, size);
        Some(Some(slot))
    }

    /// The large buffers committed whole, however they came to be, the spare with them: what
    /// `crate::sparse::geometry_next_whole` goes by. Never fewer later: none is let go.
    fn whole_large(&self) -> u64 {
        let made = self.buffers.values().filter(|b| b.space.as_ref().is_some_and(|s| s.whole)).count();
        let spare = self.spare.iter().filter(|f| f.sparse.is_none()).count();
        (made + spare) as u64
    }

    /// The large buffers' free units (sc-streaming-06's look ahead; read with the switch on only).
    fn room_left(&self) -> u64 {
        self.buffers.values().filter_map(|b| b.space.as_ref()).map(|s| u64::from(UNITS.saturating_sub(s.used))).sum()
    }

    /// sc-streaming-06's line and event, with the state as it is now.
    fn say_made(&self, how: u16, us: u64, bytes: u64) {
        crate::amd_speed::pieces_host::make_unlocked::say(crate::amd_speed::pieces_host::make_unlocked::Made {
            how,
            us,
            bytes,
            spare_ready: self.spare.is_some(),
            large: self.buffers.values().filter(|b| b.space.is_some()).count() as u64,
            free_units: self.room_left(),
        });
    }

    /// `fresh` given the slots from `slot` on: its host copy over their addresses; `large` with
    /// all its units free.
    fn install(&mut self, slot: u32, slots: u32, fresh: Fresh, large: bool) -> u32 {
        let Fresh { resource, sparse, size, chunk } = fresh;
        let start = slot_address(slot);
        crate::host::name(&resource, || {
            format!("pieces {start:#x}+{size:#x}, {}", if large { "large" } else { "a piece's own" })
        });
        let shadow = Arc::new(Shadow::pieces(resource.clone(), start, size));
        {
            let mut shadows = SHADOWS.write().unwrap_or_else(|e| e.into_inner());
            for s in slot..slot + slots {
                self.taken[s as usize] = true;
                if let Some(e) = shadows.get_mut(s as usize) {
                    *e = Some(shadow.clone());
                }
                if let Some(at) = LENT.get(s as usize).filter(|_| large) {
                    at.store(Box::into_raw(Box::new(shadow.clone())), Ordering::Release);
                }
            }
            crate::descriptor::stage::changed(start, start + u64::from(slots) * LARGE);
        }
        // sc-diagnostics-06: a buffer committed whole holds all its memory, so with
        // `CMAC_AMD_WHOLE_FIRST_FIT` on an AMD card it keeps no chunk counts and
        // takes the first fit (off, and on every other card: as before).
        let space = large.then(|| {
            let space = if crate::amd_speed::pieces_host::whole_first_fit::untracked(sparse.is_none()) {
                crate::amd_speed::pieces_host::whole_first_fit::made_whole();
                Space::untracked(chunk)
            } else {
                Space::new(chunk)
            };
            Space { whole: sparse.is_none(), ..space }
        });
        self.buffers.insert(slot, Buffer { resource, slots, space, sparse });
        if large {
            self.large_made += 1;
            add(LARGE_MADE, 1);
        } else {
            self.own_made += 1;
            add(OWN_MADE, 1);
        }
        slot
    }

    /// Room for a piece of `len` bytes: its slot and offset, and the chunks
    /// it holds of a reserved buffer. `None` too (counted with no buffer)
    /// where the card has no memory for a chunk it needs.
    #[cfg(test)]
    fn room(&mut self, len: u64) -> Option<Room> {
        self.room_in(len, false).unwrap_or(None)
    }

    /// [`Self::room`]; `unlocked` (sc-streaming-06, `CMAC_AMD_PIECES_MAKE_UNLOCKED` on an AMD card):
    /// where a large buffer is wanted and no spare is ready, [`NeedLarge`] so the making makes one
    /// with the lock let go. Not `unlocked`, never [`NeedLarge`]. The spare, when there is one
    /// (only with the switch on), is installed where a new buffer would be made.
    fn room_in(&mut self, len: u64, unlocked: bool) -> Result<Option<Room>, NeedLarge> {
        if len > OWN {
            return Ok(self.own_room(len));
        }
        let n = (len / UNIT) as u32;
        let spaces = self.buffers.iter().filter_map(|(&slot, b)| Some((slot, b.space.as_ref()?)));
        let timer = crate::amd_speed::pieces_host::whole_first_fit::Timer::start();
        let (found, by_first_fit) =
            place_in(spaces, n, fullest_first(), crate::sparse::geometry_mix(), crate::host::now_ms);
        if found.is_some() {
            crate::amd_speed::pieces_host::whole_first_fit::placed(timer, by_first_fit);
        }
        let found = match found {
            Some(found) => Some(found),
            None => match self.install_spare() {
                Some(slot) => slot.map(|slot| (slot, 0)),
                None if unlocked => return Err(NeedLarge),
                None => self.new_buffer(1, LARGE, true).map(|slot| (slot, 0)),
            },
        };
        Ok(found.and_then(|(slot, first)| self.take_room(slot, first, n, len)))
    }

    /// A piece's own buffer of over [`OWN`] bytes (made under the lock, as before).
    fn own_room(&mut self, len: u64) -> Option<Room> {
        let size = (len + TAIL).next_multiple_of(1 << 16);
        let slot = self.new_buffer(size.div_ceil(LARGE) as u32, size, false)?;
        Some((slot, 0, None))
    }

    /// `n` units from `first` of the large buffer at `slot` taken for a piece of `len` bytes, with
    /// its chunks where the buffer is a reserved one.
    fn take_room(&mut self, slot: u32, first: u32, n: u32, len: u64) -> Option<Room> {
        let offset = u64::from(first) * UNIT;
        let b = self.buffers.get_mut(&slot)?;
        let space = b.space.as_mut()?;
        space.take(first, n);
        let span = match &b.sparse {
            Some(sparse) => match sparse.span(offset, len) {
                Some(span) => Some(span),
                None => {
                    space.release(first, n, 0);
                    add(NO_BUFFER, 1);
                    return None;
                }
            },
            None => None,
        };
        Some((slot, offset, span))
    }

    /// The piece at `address` is released: its space rests until the
    /// submissions started now have finished, and the staged views' entries
    /// of the views the title made of it end
    /// (`crate::descriptor::stage::left`).
    fn release(&mut self, address: u64) {
        let Some(p) = self.pieces.remove(&address) else { return };
        // sc-barriers-17: out of the read lock's mirror too (its write lock waits for a copy reading it).
        crate::amd_speed::pieces_host::pieces_lock::removed(address);
        crate::descriptor::stage::left(address, address + p.len.max(1));
        for part in p.system / REACH..=(p.system + p.used.max(1) - 1) / REACH {
            if let Some(there) = self.by_system.get_mut(&part) {
                there.retain(|&a| a != address);
                if there.is_empty() {
                    self.by_system.remove(&part);
                }
            }
        }
        if self.by_object.get(&p.object) == Some(&address) {
            self.by_object.remove(&p.object);
        }
        let started = crate::host::submissions().0;
        let own = self.buffers.get(&p.slot).is_some_and(|b| b.space.is_none());
        let rest = if own { Rest::Own(p.slot) } else { Rest::Units(p.slot, (p.offset / UNIT) as u32, (p.len / UNIT) as u32, p.span) };
        self.resting.push_back((started, rest));
        NEXT_REST.store(self.resting.front().map_or(u64::MAX, |r| r.0), Ordering::Release);
    }

    /// `len` bytes of upload memory, cut from the current upload buffer, or
    /// what must be made first. `made`, memory made for an earlier `Want`
    /// of the same `len`: a buffer of its own is taken; an upload buffer
    /// replaces the current one only if that still lacks room. What is not
    /// used any more (the made buffer, or the one it replaced) is handed
    /// back, to be let go after the lock.
    fn cut(&mut self, len: u64, made: Option<Made>) -> Result<(Cut, Option<Made>), Want> {
        if len > OWN_UPLOAD {
            return match made {
                Some(Made::Own(buffer, data)) => Ok(((buffer, 0, data), None)),
                _ => Err(Want::Own(len)),
            };
        }
        let len16 = len.next_multiple_of(16);
        let spare = if self.upload.as_ref().is_none_or(|a| a.used + len16 > UPLOAD) {
            match made {
                Some(Made::Upload(a)) => self.upload.replace(a).map(Made::Upload),
                _ => return Err(Want::Upload),
            }
        } else {
            made
        };
        let a = self.upload.as_mut().ok_or(Want::Upload)?;
        let at = a.used;
        a.used += len16;
        // SAFETY: inside the upload buffer's mapping (`UPLOAD` bytes).
        Ok(((a.buffer.clone(), at, unsafe { a.data.add(at as usize) }), spare))
    }
}

/// A piece's room: its slot, its offset there, its chunks of a reserved buffer.
type Room = (u32, u64, Option<crate::sparse::Span>);

/// [`State::room_in`]: a large buffer is wanted, to be made with the lock let go (sc-streaming-06).
#[derive(Debug, PartialEq, Eq)]
struct NeedLarge;

/// Upload memory a cut lacks ([`State::cut`]): a buffer of its own of that
/// many bytes, or a new upload buffer.
enum Want {
    Own(u64),
    Upload,
}

/// Upload memory made for a [`Want`], with no lock held ([`make_upload`]).
enum Made {
    Own(ID3D12Resource, *mut u8),
    Upload(Upload),
}

/// A cut of upload memory: the buffer, the offset in it, where the CPU
/// writes the bytes.
type Cut = (ID3D12Resource, u64, *mut u8);

/// The upload memory `want` asks for. Called with no lock held: a creation
/// is a driver call.
fn make_upload(want: Want) -> Option<Made> {
    let host = crate::host::host()?;
    Some(match want {
        Want::Own(len) => {
            let (buffer, data) = crate::staging::upload_memory(host, len, crate::staging::Use::Stream)?;
            Made::Own(buffer, data)
        }
        Want::Upload => {
            let (buffer, data) = crate::staging::upload_memory(host, UPLOAD, crate::staging::Use::Stream)?;
            crate::host::name(&buffer, || "the pieces' upload memory".into());
            Made::Upload(Upload { buffer, data, used: 0 })
        }
    })
}

/// `len` bytes of upload memory: the buffer, the offset in it, where the
/// CPU writes them. `STATE` protects the table only: memory to be made (a
/// new upload buffer, or a buffer of its own over [`OWN_UPLOAD`]) is made
/// with the lock let go ([`make_upload`]), so that a submission's [`take`]
/// is not held up by a creation; then the lock is taken again and the cut
/// made with the new memory, which replaces the current buffer only if that
/// still lacks room (another cut may have made one meanwhile; the spare is
/// let go after the lock).
fn upload(len: u64) -> Option<Cut> {
    let want = {
        let mut g = state();
        match g.get_or_insert_with(State::default).cut(len, None) {
            Ok((cut, _)) => return Some(cut),
            Err(want) => want,
        }
    };
    let made = make_upload(want)?;
    let mut g = state();
    let (cut, spare) = g.get_or_insert_with(State::default).cut(len, Some(made)).ok()?;
    drop(g);
    // (On the release thread, `crate::releases`, 2026-12-22.)
    match spare {
        Some(Made::Upload(spare)) => crate::releases::release_one(spare.buffer, UPLOAD),
        Some(Made::Own(buffer, _)) => crate::releases::release_one(buffer, len),
        None => {}
    }
    Some(cut)
}

// 2026-12-22.

/// Remove a possibly interior range, retaining both free remainders.
fn take_range(free: &mut BTreeMap<u32, u32>, at: u32, n: u32) {
    // First-fit takes the head of a run. Only an interior placement
    // needs a predecessor search and leaves a prefix behind.
    let end = if let Some(len) = free.remove(&at) {
        at + len
    } else {
        let (&start, len) = free.range_mut(..at).next_back().expect("placement in a free run");
        let end = start + *len;
        *len = at - start;
        end
    };
    debug_assert!(at + n <= end);
    if at + n < end {
        free.insert(at + n, end - (at + n));
    }
}

fn first_fit_in_chunk(free: &BTreeMap<u32, u32>, (start, end): (u32, u32), n: u32) -> Option<u32> {
    if end.saturating_sub(start) < n {
        return None;
    }
    if let Some((&a, &len)) = free.range(..start).next_back()
        && a + len >= start + n
    {
        return Some(start);
    }
    free.range(start..=end - n).find_map(|(&a, &len)| (len >= n).then_some(a))
}

/// The first free run that has `n` units, in the lowest buffer.
fn first_fit<'a>(mut spaces: impl Iterator<Item = (u32, &'a Space)>, n: u32) -> Option<(u32, u32)> {
    spaces.find_map(|(slot, s)| {
        let (&first, _) = s.free.iter().find(|&(_, &len)| len >= n)?;
        Some((slot, first))
    })
}

/// Where a piece of `n` units goes, of all the large buffers: [`place`]. With
/// the `mix` (`crate::sparse::geometry_mix`) [`place`] over those committed
/// whole, and over those mapped by chunk only where none of them has room,
/// whichever search it makes: so that the chunks empty and their memory goes
/// back.
fn place_in<'a>(
    spaces: impl Iterator<Item = (u32, &'a Space)> + Clone,
    n: u32,
    fullest: bool,
    mix: bool,
    now_ms: impl Fn() -> u64,
) -> (Option<(u32, u32)>, bool) {
    if !mix {
        return place(spaces, n, fullest, now_ms);
    }
    let whole = place(spaces.clone().filter(|(_, s)| s.whole), n, fullest, &now_ms);
    if whole.0.is_some() {
        return whole;
    }
    place(spaces.filter(|(_, s)| !s.whole), n, fullest, now_ms)
}

/// Where a piece of `n` units goes: with `fullest` ([`fullest_first`]) the
/// fullest-first search over the tracked rooms, then (sc-diagnostics-06) the
/// first fit over the untracked ones; else the first fit over all. And whether
/// the untracked rooms' first fit placed it. Every room is tracked unless
/// `CMAC_AMD_WHOLE_FIRST_FIT` is on an AMD card, so off this is the search it
/// was (`now_ms` read only for the search, as before).
fn place<'a>(
    spaces: impl Iterator<Item = (u32, &'a Space)> + Clone,
    n: u32,
    fullest: bool,
    now_ms: impl FnOnce() -> u64,
) -> (Option<(u32, u32)>, bool) {
    if !fullest {
        return (first_fit(spaces, n), false);
    }
    if let Some(found) = pick_place(spaces.clone().filter(|(_, s)| s.tracked), n, now_ms()) {
        return (Some(found), false);
    }
    let found = first_fit(spaces.filter(|(_, s)| !s.tracked), n);
    (found, found.is_some())
}

/// Search across all slots before falling back to the next tier. Keep the
/// lowest slot and address on ties. Only take the winning range in room().
fn pick_place<'a>(
    spaces: impl Iterator<Item = (u32, &'a Space)> + Clone,
    n: u32,
    now_ms: u64,
) -> Option<(u32, u32)> {
    // 1. Pack the fullest occupied chunk with a contiguous fit.
    let mut best: Option<(u32, u32, u32)> = None;
    for (slot, s) in spaces.clone() {
        if n > s.chunk_units {
            continue;
        }
        for (c, &used) in s.chunk_used.iter().enumerate() {
            if used == 0 || best.is_some_and(|(score, ..)| used <= score) || s.chunk_cap(c) - used < n {
                continue;
            }
            if let Some(first) = first_fit_in_chunk(&s.free, s.chunk_range(c), n) {
                best = Some((used, slot, first));
            }
        }
    }
    if let Some((_, slot, first)) = best {
        return Some((slot, first));
    }

    // 2. Straddle two occupied chunks, maximizing the less occupied side.
    // A free run spanning more than one boundary has an empty middle
    // chunk. With no intra-chunk fit, a qualifying run must straddle.
    for (slot, s) in spaces.clone() {
        if n > s.chunk_units {
            continue;
        }
        for (&first, &len) in &s.free {
            if len < n {
                continue;
            }
            let c = (first / s.chunk_units) as usize;
            if (first + len - 1) / s.chunk_units != c as u32 + 1 {
                continue;
            }
            let score = s.chunk_used[c].min(s.chunk_used[c + 1]);
            if score > 0 && best.is_none_or(|(prev, ..)| score > prev) {
                best = Some((score, slot, first));
            }
        }
    }
    if let Some((_, slot, first)) = best {
        return Some((slot, first));
    }

    // 3. A wholly free chunk is one contiguous fit. Prefer the most
    // recently emptied chunk while it is likely to still be mapped.
    let mut empty: Option<(u64, u32, u32)> = None;
    for (slot, s) in spaces.clone() {
        if n > s.chunk_units {
            continue;
        }
        for (c, &used) in s.chunk_used.iter().enumerate() {
            if used != 0 || s.chunk_cap(c) < n {
                continue;
            }
            let at = s.chunk_emptied_ms[c];
            let score = if now_ms.saturating_sub(at) <= RECENT_EMPTY_MS { at } else { 0 };
            if empty.is_none_or(|(prev, ..)| score > prev) {
                empty = Some((score, slot, s.chunk_range(c).0));
            }
        }
    }
    if let Some((_, slot, first)) = empty {
        return Some((slot, first));
    }

    // 4. For a large or fragmented request minimize new chunks, then total
    // chunks touched. Check the run start and the first aligned alternative.
    let mut multi: Option<((usize, usize), u32, u32)> = None;
    for (slot, s) in spaces {
        for (&start, &len) in &s.free {
            if len < n {
                continue;
            }
            let aligned = start.next_multiple_of(s.chunk_units);
            let extra = (aligned > start && aligned + n <= start + len).then_some(aligned);
            for first in std::iter::once(start).chain(extra) {
                let a = (first / s.chunk_units) as usize;
                let b = ((first + n - 1) / s.chunk_units) as usize;
                let new = s.chunk_used[a..=b].iter().filter(|&&used| used == 0).count();
                let score = (new, b - a + 1);
                if multi.is_none_or(|(prev, ..)| score < prev) {
                    multi = Some((score, slot, first));
                }
            }
        }
    }
    multi.map(|(_, slot, first)| (slot, first))
}

/// Units `[first, first + n)` free again, joined with their neighbours.
fn give(free: &mut BTreeMap<u32, u32>, first: u32, mut n: u32) {
    // Remove the right neighbour once, then extend the left one in place.
    if let Some(right) = free.remove(&(first + n)) {
        n += right;
    }
    if let Some((&left, width)) = free.range_mut(..first).next_back()
        && left + *width == first
    {
        *width += n;
    } else {
        free.insert(first, n);
    }
}


static SAID_SLOTS: std::sync::Once = std::sync::Once::new();
static SAID_BUFFER: std::sync::Once = std::sync::Once::new();
static SAID_UPLOAD: std::sync::Once = std::sync::Once::new();
static SAID_UNREADABLE: std::sync::Once = std::sync::Once::new();

fn said_once(once: &'static std::sync::Once, text: &'static str) {
    once.call_once(|| tracing::warn!("{text}"));
}

/// The title creates buffer object `object` (its vtable `vtable`, bind
/// `bind`) over `len` bytes of memory at `system` (`gbuf_create_resource`,
/// replaced by the front end). Memory in the arena gets a piece: its
/// address, which the object's +0x38 holds from now on, its bytes as they
/// are now on their way up. None for memory outside the arena, and
/// (counted) when the card or the range has no room: the buffer is then
/// served from title memory as any other.
pub fn make(object: usize, vtable: usize, system: usize, len: usize, bind: u16) -> Option<u64> {
    if RANGE[1].load(Relaxed) == 0 {
        return None;
    }
    if !crate::pager::in_arena(system, len.max(1)) {
        // The object was made before, over memory in the arena, and not
        // ended since: that piece is not its any more.
        if let Some(s) = state().as_mut()
            && let Some(old) = s.by_object.get(&object).copied()
        {
            s.release(old);
            add(REMADE, 1);
        }
        return None;
    }
    let _zone = cmac_tracy::zone!("pieces: made");
    #[cfg(feature = "diagnostics")]
    let began = std::time::Instant::now();
    let kind = kind_of(vtable);
    let plen = (len as u64).max(1).next_multiple_of(UNIT);
    // Asked with no lock held the first time (it asks the system for the
    // budget); kept from then on.
    geometry_sizing();
    // sc-streaming-06 (`CMAC_AMD_PIECES_MAKE_UNLOCKED`, AMD only; off: one atomic load, as before).
    let unlocked = crate::amd_speed::pieces_host::make_unlocked::on();
    let mut ahead = false;
    let mut surplus = None;
    let settled_drop;
    let (address, id) = {
        let mut g = state();
        let s = g.get_or_insert_with(State::default);
        settled_drop = s.settle();
        // The same object made again with no end between: its piece is
        // not the title's any more.
        if let Some(&old) = s.by_object.get(&object) {
            s.release(old);
            add(REMADE, 1);
        }
        let meeting = s.meeting(system, system + len.max(1));
        let over = !meeting.is_empty();
        if over {
            add(OVER_LIVE, 1);
            let twice: usize = meeting
                .iter()
                .filter_map(|a| s.pieces.get(a))
                .map(|p| (system + len).min(p.system + p.used).saturating_sub(system.max(p.system)))
                .max()
                .unwrap_or(0);
            add(OVER_BYTES, twice as u64);
            #[cfg(feature = "diagnostics")]
            for old in &meeting {
                if let Some(p) = s.pieces.get(old) {
                    made_over(*old, p, s.next_id, object, vtable, system, len, bind);
                }
            }
        }
        let room = match s.room_in(plen, unlocked) {
            Ok(room) => room,
            // sc-streaming-06: no room and no spare: the large buffer is made with the lock let
            // go, handed in as the spare, and the placement made again (it installs the spare
            // where a buffer made under the lock would go, unless another making made room).
            Err(NeedLarge) => {
                let whole = s.whole_large();
                let (again, fresh, took) =
                    crate::amd_speed::pieces_host::make_unlocked::outside(g, &STATE, || make_fresh(LARGE, true, whole));
                g = again;
                let s = g.get_or_insert_with(State::default);
                if let Some(fresh) = fresh {
                    let us = took.as_micros() as u64;
                    surplus = crate::amd_speed::pieces_host::make_unlocked::keep_or_surplus(&mut s.spare, fresh);
                    let how = if surplus.is_some() {
                        crate::amd_speed::pieces_host::make_unlocked::LET_GO
                    } else {
                        crate::amd_speed::pieces_host::make_unlocked::BY_MAKING
                    };
                    s.say_made(how, us, LARGE);
                }
                s.room_in(plen, false).unwrap_or(None)
            }
        };
        let s = g.get_or_insert_with(State::default);
        let Some((slot, offset, span)) = room else {
            add(REFUSED, 1);
            return None;
        };
        if unlocked {
            ahead = crate::amd_speed::pieces_host::make_unlocked::wants_ahead(
                s.spare.is_some(),
                crate::amd_speed::pieces_host::make_unlocked::ahead_in_flight(),
                s.room_left(),
                u64::from(UNITS),
            );
        }
        let address = slot_address(slot) + offset;
        s.next_id += 1;
        let id = s.next_id;
        s.pieces.insert(
            address,
            Piece {
                id,
                slot,
                offset,
                len: plen,
                system,
                used: len,
                object,
                bind,
                kind,
                written: false,
                span,
                #[cfg(feature = "diagnostics")]
                bound: false,
            },
        );
        // sc-barriers-17 (`CMAC_AMD_PIECES_RWLOCK`, AMD only): decided once with the host made (the
        // mirror filled from the table then, this piece included). Off: two atomic loads.
        if crate::amd_speed::pieces_host::pieces_lock::decide_with(|map| {
            map.extend(s.pieces.iter().map(|(a, p)| (*a, view_of(p))));
        }) {
            crate::amd_speed::pieces_host::pieces_lock::inserted(address, || view_of(&s.pieces[&address]));
        }
        for part in system / REACH..=(system + len.max(1) - 1) / REACH {
            s.by_system.entry(part).or_default().push(address);
        }
        s.by_object.insert(object, address);
        (address, id)
    };
    if !settled_drop.is_empty() {
        crate::host::reap_now(0, settled_drop);
    }
    // sc-streaming-06: a buffer made outside the lock that was not wanted, let go; the spare made
    // ahead on a worker when the large buffers' room runs low (off: neither).
    if let Some(surplus) = surplus {
        let_go(surplus);
    }
    if ahead {
        crate::amd_speed::pieces_host::make_unlocked::ahead(make_spare_ahead);
    }
    // sc-diagnostics-06's line, at most once a second (off: two atomic loads).
    crate::amd_speed::pieces_host::whole_first_fit::say();
    // sc-barriers-17's line, at most once a second (off: one atomic load).
    crate::amd_speed::pieces_host::pieces_lock::say();
    add(MADE + kind as usize, 1);
    #[cfg(feature = "diagnostics")]
    made_bind(bind, kind, vtable);
    go_up(address, id, system, len, 0);
    add(MADE_BYTES, len as u64);
    #[cfg(feature = "diagnostics")]
    add(MADE_US, began.elapsed().as_micros() as u64);
    Some(address)
}

/// sc-streaming-06's worker: a large buffer made with no lock held, kept as the spare (or let
/// go when one is ready by then).
fn make_spare_ahead() {
    let whole = state().as_ref().map_or(0, State::whole_large);
    let began = std::time::Instant::now();
    let Some(fresh) = make_fresh(LARGE, true, whole) else { return };
    let us = began.elapsed().as_micros() as u64;
    let surplus = {
        let mut g = state();
        let s = g.get_or_insert_with(State::default);
        let surplus = crate::amd_speed::pieces_host::make_unlocked::keep_or_surplus(&mut s.spare, fresh);
        let how = if surplus.is_some() {
            crate::amd_speed::pieces_host::make_unlocked::LET_GO
        } else {
            crate::amd_speed::pieces_host::make_unlocked::AHEAD
        };
        s.say_made(how, us, LARGE);
        surplus
    };
    if let Some(surplus) = surplus {
        let_go(surplus);
    }
}

/// The piece made at `address` was not used after all (the title's
/// creation failed after it): released at once.
pub fn unmade(address: u64) {
    let mut g = state();
    if let Some(s) = g.as_mut() {
        s.release(address);
    }
}

/// The title ends buffer object `object`, whose memory is at `system`
/// (`gbuf_release`, before it runs): its piece is released. An object in
/// the arena with no piece is counted (one refused a piece, or one over a
/// piece's address: the compute graph's).
pub fn ended(object: usize, system: usize) {
    if RANGE[1].load(Relaxed) == 0 {
        return;
    }
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    match s.by_object.get(&object).copied() {
        Some(address) => {
            s.release(address);
            add(ENDED, 1);
        }
        None if crate::pager::in_arena(system, 1) => add(ENDED_NO_PIECE, 1),
        None => {}
    }
}

/// `len` bytes of the system copy at `system` go up to `at` bytes into the
/// piece `id` at `address`, queued for the next submission; dropped if the
/// piece is gone by then.
fn go_up(address: u64, id: u64, system: usize, len: usize, at: u64) {
    if len == 0 {
        return;
    }
    let mut reservation = wait_for_room(len as u64);
    let upload = upload(len as u64);
    let Some((buffer, offset, data)) = upload else {
        add(NO_UPLOAD, 1);
        said_once(&SAID_UPLOAD, "pieces: no upload memory; a piece's bytes did not go up (said once; counted)");
        return;
    };
    // SAFETY: the upload memory cut for these `len` bytes.
    let into = unsafe { std::slice::from_raw_parts_mut(data, len) };
    let (read, how) = read_system(system, into);
    match how {
        SystemRead::InPlace => add(IN_PLACE, 1),
        SystemRead::Faulted => add(IN_PLACE_FAULTED, 1),
        SystemRead::Guarded => {}
    }
    if !read {
        add(UNREADABLE, 1);
        said_once(
            &SAID_UNREADABLE,
            "pieces: a piece's system copy could not be read; its bytes went up as zeros (said once; counted)",
        );
    }
    let mut g = state();
    let s = g.get_or_insert_with(State::default);
    let Some(to) = s.pieces.get(&address).filter(|p| p.id == id).and_then(|p| Some((s.buffers.get(&p.slot)?.resource.clone(), p.offset)))
    else {
        drop(g); // The reservation cancels after STATE is let go.
        return;
    };
    let (to, offset_in) = to;
    // (With the table's lock held: a piece released from here on rests until
    // the submissions started by then have finished.)
    let mut w = waiting();
    w.copies.push(crate::host::CopyUp {
        class: crate::host::CopyClass::Pieces,
        to,
        from: buffer,
        offset,
        at: offset_in + at,
        len: len as u64,
    });
    reservation.commit(&mut w);
    HAS_COPIES.store(true, Ordering::Release);
}

/// `read` fills `into` with a system copy's bytes, or says it could not: then every byte
/// of `into` is zero, as the console answers a read that fails. A reader that stopped
/// part of the way leaves what it had copied beside what the upload memory held before (a
/// piece of a heap of ours used again, `Host::upload_buffer`: an older upload's bytes),
/// and the upload is sent all the same, for a piece that may still be live.
fn read_or_zeros(into: &mut [u8], read: impl FnOnce(&mut [u8]) -> bool) -> bool {
    let all = read(&mut *into);
    if !all {
        into.fill(0);
    }
    all
}

/// `CMAC_PIECES_READ_IN_PLACE`: a piece's system copy in the streaming allocator's arena
/// is read where it is ([`read_system`]). Off, through the guarded reader alone, as
/// before. Read once, said once.
fn read_in_place() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on_unless_off("CMAC_PIECES_READ_IN_PLACE");
        tracing::info!(on, "pieces: system copies in the streaming arena are read where they are (CMAC_PIECES_READ_IN_PLACE)");
        on
    })
}

/// How a piece's system copy was read ([`read_system`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SystemRead {
    /// Copied where it is, with no call into the system.
    InPlace,
    /// The copy in place faulted, and the guarded reader was asked.
    Faulted,
    /// By the guarded reader alone (`crate::host::read_title`).
    Guarded,
}

/// The `into.len()` bytes of a piece's system copy at `system` into `into`
/// (upload memory of ours: written, never read). Whether every byte was
/// read, and how; not every byte: `into` is all zeros ([`read_or_zeros`]).
///
/// The system copy is memory of the streaming allocator's arena (`crate::pager`): no heap
/// committed at its reservation and no view the runtime shows, so the guarded reader's
/// copy in place refuses it and every piece made went through the kernel. The arena is
/// the pager's own reservation: its pages are committed readable and writable or not
/// committed at all, never a guard page. At a piece's making and at a vertex copy's fill
/// the title's thread is inside the call that owns the chunk, so the pages are there, and
/// the bytes are copied where they are (`crate::safecopy::copy_known`). The pager may
/// still take a block back on another thread; the copy then faults, the vectored handler
/// returns it as failed, and the guarded reader is asked as before: it reads through the
/// kernel and writes every byte of `into` again, or says the copy is not readable.
/// Outside the arena, and with [`read_in_place`] off, the guarded reader alone.
///
/// Neither reader is one step against a writer of the same bytes, and
/// neither has to be: the bytes are final from the load on, a vertex copy's
/// are read inside the call that filled them, and a piece whose memory the
/// pager took back meanwhile is released with it, so its upload is dropped
/// ([`go_up`] asks for the piece again under the table's lock).
fn read_system(system: usize, into: &mut [u8]) -> (bool, SystemRead) {
    let in_arena = read_in_place() && crate::pager::in_arena(system, into.len());
    read_system_with(
        system,
        into,
        in_arena,
        |src, dst, len| {
            #[cfg(feature = "diagnostics")]
            crate::regions::read_any(src as usize, len);
            crate::safecopy::copy_known(src, dst, len)
        },
        crate::host::read_title,
    )
}

/// [`read_system`] with whether the copy lies in the arena and in place
/// reads are on (`in_arena`), the copy in place (`in_place`: source,
/// destination, bytes; false if it faulted, part of the destination
/// written) and the guarded reader (`guarded`).
fn read_system_with(
    system: usize,
    into: &mut [u8],
    in_arena: bool,
    in_place: impl FnOnce(*const u8, *mut u8, usize) -> bool,
    guarded: impl FnOnce(*const u8, &mut [u8]) -> bool,
) -> (bool, SystemRead) {
    let how = if !in_arena {
        SystemRead::Guarded
    } else if in_place(system as *const u8, into.as_mut_ptr(), into.len()) {
        return (true, SystemRead::InPlace);
    } else {
        SystemRead::Faulted
    };
    // Never part of a copy beside what the upload memory held before.
    (read_or_zeros(into, |into| guarded(system as *const u8, into)), how)
}

impl Waiting {
    /// The bytes reserved: being prepared and queued for the submission.
    fn outstanding(&self) -> u64 {
        self.preparing.saturating_add(self.queued)
    }

    fn busy(&self, len: u64) -> bool {
        let pending = self.outstanding();
        pending != 0 && pending.saturating_add(len) > MOST
    }

    /// The queued copies and their bytes; what is being prepared stays.
    fn drain_uploads(&mut self) -> (Vec<crate::host::CopyUp>, u64) {
        (std::mem::take(&mut self.copies), std::mem::take(&mut self.queued))
    }
}

/// An upload's reservation while it is prepared: committed to the queued bytes with its
/// copy, or, dropped first (no upload memory, the piece gone, an unwind), cancelled under
/// the lock again with the waiters woken. Made before the last lock of `go_up`, so it
/// never drops under it.
struct PreparingGuard<'a> {
    waiting: &'a Mutex<Waiting>,
    drained: &'a Condvar,
    len: u64,
}

impl PreparingGuard<'_> {
    fn commit(&mut self, w: &mut Waiting) {
        w.preparing -= self.len;
        w.queued += self.len;
        self.len = 0;
    }
}

impl Drop for PreparingGuard<'_> {
    fn drop(&mut self) {
        if self.len == 0 {
            return;
        }
        self.waiting.lock().unwrap_or_else(|e| e.into_inner()).preparing -= self.len;
        self.drained.notify_all();
    }
}

/// Waits, if upload bytes over the bound wait for a submission, until one
/// took them or a preparation was cancelled (at most a second, counted);
/// then reserves `len` as being prepared.
fn wait_for_room(len: u64) -> PreparingGuard<'static> {
    reserve(&WAITING, &DRAINED, len, || add(WAITS, 1))
}

fn reserve<'a>(
    waiting: &'a Mutex<Waiting>,
    drained: &'a Condvar,
    len: u64,
    on_wait: impl FnOnce(),
) -> PreparingGuard<'a> {
    let mut g = waiting.lock().unwrap_or_else(|e| e.into_inner());
    if g.busy(len) {
        on_wait();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while g.busy(len) {
            let left = until.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                add(WAIT_TIMEOUTS, 1);
                break;
            }
            g = drained.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
    g.preparing += len;
    PreparingGuard { waiting, drained, len }
}

/// The copies waiting for the submission about to start (`Host::pieces_send`,
/// ahead of its lists).
pub(crate) fn take() -> Vec<crate::host::CopyUp> {
    // sc-barriers-17's line, at most once a second (off: one atomic load).
    crate::amd_speed::pieces_host::pieces_lock::say();
    if !HAS_COPIES.load(Ordering::Acquire)
        && NEXT_REST.load(Ordering::Acquire) > crate::host::submissions().1
    {
        return Vec::new();
    }
    // What rested is free again, if no thread has the table: the next making
    // and the next submission see to it as well, and this one waits for none.
    let table = match STATE.try_lock() {
        Ok(g) => Some(g),
        Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    };
    let settled_drop = table.and_then(|mut g| g.as_mut().map(State::settle)).unwrap_or_default();
    if !settled_drop.is_empty() {
        crate::host::reap_now(0, settled_drop);
    }
    let mut w = waiting();
    let (copies, had) = w.drain_uploads();
    HAS_COPIES.store(false, Ordering::Release);
    drop(w);
    if had != 0 {
        DRAINED.notify_all();
    }
    copies
}

/// The title finished writing a vertex copy whose vertex buffer uses `len`
/// bytes at `system` (`crate::streamed::filled`): those bytes of its pieces
/// go up again.
pub(crate) fn filled(system: usize, len: usize) {
    if RANGE[1].load(Relaxed) == 0 || len == 0 {
        return;
    }
    let found: Vec<(u64, u64, usize, usize, u64)> = {
        let mut g = state();
        let Some(s) = g.as_mut() else { return };
        let (a, b) = (system, system + len);
        let meeting = s.meeting(a, b);
        meeting
            .into_iter()
            .filter_map(|address| {
                let p = s.pieces.get_mut(&address)?;
                #[cfg(feature = "diagnostics")]
                if p.bound {
                    add(FILLED_BOUND, 1);
                    p.bound = false;
                }
                let from = a.max(p.system);
                let to = b.min(p.system + p.used);
                (to > from).then(|| (address, p.id, from, to - from, (from - p.system) as u64))
            })
            .collect()
    };
    if found.is_empty() {
        add(FILLS_NO_PIECE, 1);
    }
    for (address, id, from, n, at) in found {
        go_up(address, id, from, n, at);
        add(FILLS, 1);
        add(FILL_BYTES, n as u64);
    }
}

/// The streaming allocator takes the memory `[system, system + len)` back
/// (`crate::pager`): the pieces whose system copies meet it are released.
pub(crate) fn released(system: usize, len: usize) {
    if RANGE[1].load(Relaxed) == 0 {
        return;
    }
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    for address in s.meeting(system, system + len.max(1)) {
        s.release(address);
        add(RELEASED, 1);
    }
}

/// The host copy object of the buffer that holds `address`, a piece's
/// address (`crate::shadow` `found`, before anything else); None outside the
/// range or in a slot with no buffer.
#[track_caller]
pub(crate) fn answer(address: u64) -> Option<Arc<Shadow>> {
    if !holds(address, 1) {
        return None;
    }
    let shadow = SHADOWS.read().unwrap_or_else(|e| e.into_inner()).get(slot_of(address) as usize)?.clone();
    #[cfg(feature = "diagnostics")]
    {
        ANSWERED.note(std::panic::Location::caller(), 1);
        if let Some(s) = state().as_mut()
            && let Some(address) = s.at(address).map(|(a, _)| *a)
            && let Some(p) = s.pieces.get_mut(&address)
        {
            p.bound = true;
        }
    }
    shadow
}

/// Diagnostics: an address of the arena reached the card with no piece
/// behind it (`crate::shadow` `found`): answered as any title memory, and
/// counted with its asker.
#[cfg(feature = "diagnostics")]
pub(crate) fn arena_asked(address: u64, at: &'static std::panic::Location<'static>) {
    ARENA_ASKERS.note(at, 1);
    let mut first = FIRST_ARENA.lock().unwrap_or_else(|e| e.into_inner());
    if first.len() < 8 && !first.contains(&(address >> 16)) {
        first.push(address >> 16);
    }
}

/// The system copy of piece address `address`: where the CPU finds the
/// bytes the piece was made from. None for an address with no live piece.
pub fn system(address: u64) -> Option<u64> {
    if !holds(address, 1) {
        return None;
    }
    // sc-barriers-17 (`CMAC_AMD_PIECES_RWLOCK`, AMD only): the read lock's mirror; off: `STATE`.
    if crate::amd_speed::pieces_host::pieces_lock::enabled() {
        return crate::amd_speed::pieces_host::pieces_lock::INDEX
            .with_at(address, |v| v.map(|(a, v)| v.system as u64 + (address - a)));
    }
    let g = state_for_lookup();
    let (a, p) = g.as_ref()?.at(address)?;
    Some(p.system as u64 + (address - a))
}

/// Who reads at an address it was given ([`readable`]).
#[derive(Clone, Copy)]
pub(crate) enum Reader {
    /// A fill of constants or of a list's scratch memory (`HostList::defer_fill`).
    Fill = 0,
    /// A table's constant view off 256 bytes inside a piece (`crate::draw`).
    Constants = 1,
    /// Rectangle expansion (`crate::draw`).
    Rects = 2,
    /// The ray-tracing input's vertex header (`crate::rt`).
    Header = 3,
    /// The packed indices of format 53 (`crate::bvh`).
    PackedIndices = 4,
    /// A `Map` of a resource object at a piece (`crate::resource`).
    Map = 5,
}

#[cfg(feature = "diagnostics")]
const READERS: [&str; 6] = ["fills", "constant views", "rectangles", "vertex headers", "packed indices", "maps"];

/// Where the layer reads `[at, at + len)` (an address it was given): a
/// piece's system copy for a piece's address (counted by reader, and apart
/// where a program was declared to write the piece: its bytes on the card
/// are not the system copy's), else `at`.
pub(crate) fn readable(at: u64, len: u64, reader: Reader) -> u64 {
    if !holds(at, len) {
        return at;
    }
    // sc-barriers-17 (`CMAC_AMD_PIECES_RWLOCK`, AMD only): the read lock's mirror; off: `STATE`.
    if crate::amd_speed::pieces_host::pieces_lock::enabled() {
        return crate::amd_speed::pieces_host::pieces_lock::INDEX.with_at(at, |v| {
            let Some((a, p)) = v else {
                add(READ_NO_PIECE, 1);
                return at;
            };
            add(READS + reader as usize, 1);
            if p.written {
                add(READS_WRITTEN + reader as usize, 1);
            }
            p.system as u64 + (at - a)
        });
    }
    let g = state_for_lookup();
    let Some((a, p)) = g.as_ref().and_then(|s| s.at(at)) else {
        add(READ_NO_PIECE, 1);
        return at;
    };
    add(READS + reader as usize, 1);
    if p.written {
        add(READS_WRITTEN + reader as usize, 1);
    }
    p.system as u64 + (at - a)
}

/// [`readable`] for a piece no program was declared to write: None for
/// the address of one that was (its bytes on the card are not the system
/// copy's).
pub(crate) fn readable_unwritten(at: u64, len: u64, reader: Reader) -> Option<u64> {
    if !holds(at, len) {
        return Some(at);
    }
    // sc-barriers-17 (`CMAC_AMD_PIECES_RWLOCK`, AMD only): the read lock's mirror; off: `STATE`.
    if crate::amd_speed::pieces_host::pieces_lock::enabled() {
        return crate::amd_speed::pieces_host::pieces_lock::INDEX.with_at(at, |v| {
            let Some((a, p)) = v else {
                add(READ_NO_PIECE, 1);
                return Some(at);
            };
            if p.written {
                return None;
            }
            add(READS + reader as usize, 1);
            Some(p.system as u64 + (at - a))
        });
    }
    let g = state_for_lookup();
    let Some((a, p)) = g.as_ref().and_then(|s| s.at(at)) else {
        add(READ_NO_PIECE, 1);
        return Some(at);
    };
    if p.written {
        return None;
    }
    add(READS + reader as usize, 1);
    Some(p.system as u64 + (at - a))
}

/// A streamed constant view must still belong to this precise generation after list
/// scratch allocation, even if both addresses are reused.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConstantRead {
    base: u64,
    id: u64,
    at: u64,
    from: usize,
    len: usize,
}

impl ConstantRead {
    /// Only actual source bytes are readable, never 256-byte alignment
    /// padding. Check pointer arithmetic before asking for a mapping.
    fn identify(base: u64, p: &Piece, at: u64, len: usize) -> Option<Self> {
        Self::identify_parts(base, p.id, p.written, p.system, p.used, at, len)
    }

    /// [`Self::identify`] for the read lock's mirror's view of a piece (sc-barriers-17).
    fn identify_view(base: u64, v: &crate::amd_speed::pieces_host::pieces_lock::View, at: u64, len: usize) -> Option<Self> {
        Self::identify_parts(base, v.id, v.written, v.system, v.used, at, len)
    }

    fn identify_parts(base: u64, id: u64, written: bool, system: usize, used: usize, at: u64, len: usize) -> Option<Self> {
        let offset = usize::try_from(at.checked_sub(base)?).ok()?;
        if written || len == 0 || offset.checked_add(len)? > used {
            return None;
        }
        let from = system.checked_add(offset)?;
        from.checked_add(len)?;
        Some(Self { base, id, at, from, len })
    }

    /// No state or mapping lock survives this lookup. Allocating destination
    /// scratch can enter the driver and must happen between the two checks.
    pub(crate) fn find(at: u64, len: usize) -> Option<Self> {
        if !holds(at, len as u64) {
            return None;
        }
        // sc-barriers-17 (`CMAC_AMD_PIECES_RWLOCK`, AMD only): the read lock's mirror; off: `STATE`.
        if crate::amd_speed::pieces_host::pieces_lock::enabled() {
            return crate::amd_speed::pieces_host::pieces_lock::INDEX.with_at(at, |v| {
                let Some((base, p)) = v else {
                    add(READ_NO_PIECE, 1);
                    return None;
                };
                if p.written {
                    crate::host::CARD_CONSTANTS[10].fetch_add(1, Relaxed);
                    return None;
                }
                let read = Self::identify_view(base, p, at, len)?;
                add(READS + Reader::Constants as usize, 1);
                Some(read)
            });
        }
        let g = state_for_lookup();
        let Some((&base, p)) = g.as_ref().and_then(|s| s.at(at)) else {
            add(READ_NO_PIECE, 1);
            return None;
        };
        if p.written {
            crate::host::CARD_CONSTANTS[10].fetch_add(1, Relaxed);
            return None;
        }
        let read = Self::identify(base, p, at, len)?;
        add(READS + Reader::Constants as usize, 1);
        Some(read)
    }

    /// 2026-12-15: after scratch allocation, recheck both the owner and
    /// the writable flag. The pager waits for STATE before it can return a
    /// slot to another user. A simultaneous decommit can still fault, so
    /// copy_known must succeed before the new scratch view is published.
    fn copy_locked(self, s: &State, into: &mut [u8]) -> Option<()> {
        let p = s.pieces.get(&self.base)?;
        if Self::identify(self.base, p, self.at, self.len)? != self {
            return None;
        }
        let dest = into.get_mut(..self.len)?;
        crate::safecopy::copy_known(self.from as *const u8, dest.as_mut_ptr(), self.len).then_some(())
    }

    /// [`Self::copy_locked`] under the read lock's mirror (sc-barriers-17): the same owner and
    /// writable recheck, the same copy.
    fn copy_viewed(self, v: Option<&crate::amd_speed::pieces_host::pieces_lock::View>, into: &mut [u8]) -> Option<()> {
        if Self::identify_view(self.base, v?, self.at, self.len)? != self {
            return None;
        }
        let dest = into.get_mut(..self.len)?;
        crate::safecopy::copy_known(self.from as *const u8, dest.as_mut_ptr(), self.len).then_some(())
    }

    /// 2026-12-15: take the non-waiting mapping lease before STATE.
    /// Do not query the pager, allocate, wait for a remap or call a driver
    /// while holding STATE. A failed check leaves the copy to the card.
    pub(crate) fn copy(self, into: &mut [u8]) -> Option<()> {
        let mapped = crate::watch::title_memory_reading_now(self.from, self.len)?;
        if crate::amd_speed::pieces_host::pieces_lock::enabled() {
            // sc-barriers-17 (`CMAC_AMD_PIECES_RWLOCK`, AMD only): held through the copy, so a
            // release's removal (the mirror's write lock) waits for it as it waited for STATE.
            crate::amd_speed::pieces_host::pieces_lock::INDEX.with_get(self.base, |v| self.copy_viewed(v, into))?;
        } else {
            let g = state_for_lookup();
            self.copy_locked(g.as_ref()?, into)?;
        }
        drop(mapped);
        #[cfg(feature = "diagnostics")]
        crate::regions::read_any(self.from, self.len);
        Some(())
    }
}

/// Shaders were declared to write `[address, address + len)`, piece
/// addresses (`Shadow::gpu_writes`): the piece is the GPU's from now on.
/// Counted by asker, kind and bind.
#[track_caller]
pub(crate) fn gpu_written(address: u64, len: u64) {
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    let Some(a) = s.at(address).map(|(a, _)| *a) else {
        add(WRITES_NO_PIECE, 1);
        return;
    };
    let Some(p) = s.pieces.get_mut(&a) else { return };
    p.written = true;
    // sc-barriers-17: the mirror's flag too (off: one atomic load).
    crate::amd_speed::pieces_host::pieces_lock::written(a);
    #[cfg(feature = "diagnostics")]
    {
        WRITERS.note(std::panic::Location::caller(), 1);
        add(WRITES + p.kind as usize, 1);
        add(WRITE_BYTES, len);
        let bind = p.bind;
        drop(g);
        let mut binds = WRITE_BINDS.lock().unwrap_or_else(|e| e.into_inner());
        *binds.entry(bind).or_default() += 1;
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = len;
}

/// A write the layer would make itself at a piece's address.
#[derive(Clone, Copy)]
pub(crate) enum Refused {
    /// The ray-tracing post-build size (`crate::rt`).
    PostBuild = 0,
    /// A list's write of a value (`crate::list` `defer_write_on`).
    ListWrite = 1,
    /// A title copy made in memory, to or from a piece (`crate::host`
    /// `copy_mapped`).
    TitleCopy = 2,
}

const REFUSALS: [&str; 3] = ["post-build sizes", "list writes", "title copies in memory"];

/// A write at a piece's address is refused: counted, the first of each
/// kind said.
pub(crate) fn refused(what: Refused, at: u64, len: u64) {
    add(REFUSED_WRITES + what as usize, 1);
    static SAID: [std::sync::Once; 3] = [const { std::sync::Once::new() }; 3];
    SAID[what as usize].call_once(|| {
        tracing::warn!(
            at = format_args!("{at:#x}"),
            len,
            "pieces: a write of the layer's own at a piece's address is refused ({}; said once per kind, counted)",
            REFUSALS[what as usize]
        )
    });
}

/// A write of ours into title memory the layer makes for the card's work.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
pub(crate) enum Ours {
    /// A list's bottom-of-pipe write (`crate::queue`).
    BottomOfPipe = 0,
    /// A title copy carried out in memory (`crate::host` `copy_mapped`).
    TitleCopy = 1,
}

/// Diagnostics: a write of ours into `[at, at + len)` that meets a live
/// piece's system copy is counted (none expected: the piece does not see
/// it).
#[cfg(feature = "diagnostics")]
pub(crate) fn ours(at: usize, len: usize, kind: Ours) {
    if RANGE[1].load(Relaxed) == 0 || !crate::pager::in_arena(at, len.max(1)) {
        return;
    }
    let meets = state().as_ref().is_some_and(|s| !s.meeting(at, at + len.max(1)).is_empty());
    if meets {
        add(OURS + kind as usize, 1);
    }
}

/// The compute graph's source object `object` (`gbuf_uav_alias_slot_create_q`,
/// replaced by the front end) asks for `size` bytes over its buffer: its
/// piece's address, the memory the title's new buffer is made at. None
/// (counted) for a source with no piece; a size past the piece's end is
/// counted and the piece's address given.
pub fn alias_source(object: usize, size: u64) -> Option<u64> {
    if RANGE[1].load(Relaxed) == 0 {
        return None;
    }
    let g = state();
    let s = g.as_ref()?;
    let Some(&address) = s.by_object.get(&object) else {
        add(ALIAS_NO_PIECE, 1);
        return None;
    };
    if s.at(address).is_some_and(|(a, p)| address - a + size > p.len) {
        add(ALIAS_PAST_END, 1);
    }
    Some(address)
}

/// Diagnostics: the ray-tracing input reads the 32 bytes before the vertex
/// buffer at `vb` from `header` (`crate::rt`): counted when `vb` is a
/// piece's and the header lies outside that piece (the format's header is
/// shorter than the input reads).
pub(crate) fn header(header: u64, vb: u64) {
    if !holds(vb, 1) {
        return;
    }
    let g = state();
    let Some(s) = g.as_ref() else { return };
    let same = match (s.at(header), s.at(vb)) {
        (Some((a, _)), Some((b, _))) => a == b,
        _ => false,
    };
    if !same {
        add(HEADER_OUTSIDE, 1);
    }
}

// ---- counts (diagnostics) ----

mod at {
    pub(super) const MADE: usize = 0; // by kind, 3
    pub(super) const MADE_BYTES: usize = 3;
    #[cfg(feature = "diagnostics")]
    pub(super) const MADE_US: usize = 4;
    pub(super) const OVER_LIVE: usize = 5;
    pub(super) const REFUSED: usize = 6;
    pub(super) const NO_SLOT: usize = 7;
    pub(super) const NO_BUFFER: usize = 8;
    pub(super) const LARGE_MADE: usize = 9;
    pub(super) const OWN_MADE: usize = 10;
    pub(super) const RELEASED: usize = 11;
    pub(super) const SETTLED: usize = 12;
    pub(super) const FILLS: usize = 13;
    pub(super) const FILL_BYTES: usize = 14;
    pub(super) const FILLS_NO_PIECE: usize = 15;
    #[cfg(feature = "diagnostics")]
    pub(super) const FILLED_BOUND: usize = 16;
    pub(super) const NO_UPLOAD: usize = 17;
    pub(super) const UNREADABLE: usize = 18;
    pub(super) const WAITS: usize = 19;
    pub(super) const WAIT_TIMEOUTS: usize = 20;
    pub(super) const READS: usize = 21; // by reader, 6
    pub(super) const READS_WRITTEN: usize = 27; // by reader, 6
    pub(super) const READ_NO_PIECE: usize = 33;
    #[cfg(feature = "diagnostics")]
    pub(super) const WRITES: usize = 34; // by kind, 3
    #[cfg(feature = "diagnostics")]
    pub(super) const WRITE_BYTES: usize = 37;
    pub(super) const WRITES_NO_PIECE: usize = 38;
    pub(super) const REFUSED_WRITES: usize = 39; // by kind, 3
    #[cfg(feature = "diagnostics")]
    pub(super) const OURS: usize = 42; // by kind, 2
    pub(super) const ALIAS_NO_PIECE: usize = 44;
    pub(super) const ALIAS_PAST_END: usize = 45;
    pub(super) const HEADER_OUTSIDE: usize = 46;
    #[cfg(feature = "diagnostics")]
    pub(super) const VERTEX_CONSTANT: usize = 47;
    pub(super) const UPLOADED: usize = 48;
    pub(super) const UPLOADED_BYTES: usize = 49;
    pub(super) const REMADE: usize = 50;
    pub(super) const OVER_BYTES: usize = 51;
    pub(super) const ENDED: usize = 52;
    pub(super) const ENDED_NO_PIECE: usize = 53;
    pub(super) const COPY_WAITS: usize = 54;
    pub(super) const RECTS_GONE: usize = 55;
    pub(super) const IN_PLACE: usize = 56;
    pub(super) const IN_PLACE_FAULTED: usize = 57;
    pub(super) const COUNTS: usize = 58;
}
use at::*;

static FRAME: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

#[inline]
fn add(i: usize, n: u64) {
    #[cfg(feature = "diagnostics")]
    FRAME[i].fetch_add(n, Relaxed);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (i, n, &FRAME);
}

/// [`copies_waited`]'s count since the start, in every build ([`minute`]).
static COPY_QUEUE_WAITS: AtomicU64 = AtomicU64::new(0);

/// The copy queue was told to wait for tile mappings of the pieces'
/// buffers before a submission's copies (`Host::copies_behind_tiles`).
pub(crate) fn copies_waited() {
    add(COPY_WAITS, 1);
    COPY_QUEUE_WAITS.fetch_add(1, Relaxed);
}

/// The rectangle expansion found a piece's system copy gone at submission
/// (`crate::draw`): its vertices were zeroed.
pub(crate) fn rects_gone() {
    add(RECTS_GONE, 1);
}

/// The copies a submission sent up (`Host::pieces_send`).
pub(crate) fn sent(copies: &[crate::host::CopyUp]) {
    add(UPLOADED, copies.len() as u64);
    add(UPLOADED_BYTES, copies.iter().map(|c| c.len).sum());
}

/// Counts by where in our code they were asked: the place (a `&'static
/// Location` as an address, 0 while free) and its count. No lock.
#[cfg(feature = "diagnostics")]
struct Askers([(AtomicUsize, AtomicU64); 32]);

#[cfg(feature = "diagnostics")]
impl Askers {
    const fn new() -> Askers {
        Askers([const { (AtomicUsize::new(0), AtomicU64::new(0)) }; 32])
    }

    fn note(&self, at: &'static std::panic::Location<'static>, n: u64) {
        let key = std::ptr::from_ref(at) as usize;
        for slot in &self.0 {
            let held = slot.0.load(Relaxed);
            let ours = held == key
                || (held == 0 && slot.0.compare_exchange(0, key, Relaxed, Relaxed).map_or_else(|now| now == key, |_| true));
            if ours {
                slot.1.fetch_add(n, Relaxed);
                return;
            }
        }
    }

    /// The counts since the last take, largest first, as "where n".
    fn take(&self, frames: f64) -> (f64, String) {
        let mut v: Vec<(String, u64)> = self
            .0
            .iter()
            .filter_map(|slot| {
                let (key, n) = (slot.0.load(Relaxed), slot.1.swap(0, Relaxed));
                // SAFETY: a key is the address of the `&'static Location` it was stored from.
                (key != 0 && n > 0).then(|| (unsafe { &*(key as *const std::panic::Location<'static>) }.to_string(), n))
            })
            .collect();
        // (Tidied for the code checker, 2026-12-07: same behaviour.)
        v.sort_by_key(|x| std::cmp::Reverse(x.1));
        let all = v.iter().map(|a| a.1).sum::<u64>() as f64 / frames;
        let named = v.iter().take(8).map(|(at, n)| format!("{at} {:.1}", *n as f64 / frames)).collect::<Vec<_>>().join(", ");
        (all, named)
    }
}

#[cfg(feature = "diagnostics")]
static ANSWERED: Askers = Askers::new();
#[cfg(feature = "diagnostics")]
static ARENA_ASKERS: Askers = Askers::new();
#[cfg(feature = "diagnostics")]
static WRITERS: Askers = Askers::new();
/// The first 64 KiB blocks of the arena asked for with no piece since the
/// last line.
#[cfg(feature = "diagnostics")]
static FIRST_ARENA: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// Pieces made by bind bit, since the last line.
#[cfg(feature = "diagnostics")]
static BIND_BITS: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
/// Shader writes declared by the piece's bind, since the last line.
#[cfg(feature = "diagnostics")]
static WRITE_BINDS: Mutex<BTreeMap<u16, u64>> = Mutex::new(BTreeMap::new());
/// The classes of the pieces of kind "other" seen, each named once.
#[cfg(feature = "diagnostics")]
static OTHER_CLASSES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Diagnostics, since the start: buffer objects made over bytes of a live
/// piece, by whether the bytes are the first object's exactly or only meet
/// them, and by whether the first object's header is still as it was made.
#[cfg(feature = "diagnostics")]
static OVER: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// The first of them, named.
#[cfg(feature = "diagnostics")]
static OVER_NAMED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Diagnostics: buffer object `object` is made over bytes of the live
/// piece `old` at `address`: counted by what the two are, the first 24
/// named with the title's chain at the second making. A live piece's
/// object was not ended by the title (`ended`); whether it is still there
/// is read from its header: its memory (+0x18) the piece's system copy
/// and, unless it is a constant buffer (whose +0x38 is a view record), its
/// +0x38 the piece's address. A header that changed is a placed object
/// whose chunk was used again with no end.
#[cfg(feature = "diagnostics")]
#[allow(clippy::too_many_arguments)]
fn made_over(address: u64, old: &Piece, made: u64, object: usize, vtable: usize, system: usize, len: usize, bind: u16) {
    let word = |at: usize| {
        let mut held = [0u8; 8];
        crate::host::read_title((old.object + at) as *const u8, &mut held).then(|| u64::from_le_bytes(held))
    };
    let as_made = word(0x18) == Some(old.system as u64) && (old.bind & 4 != 0 || word(0x38) == Some(address));
    let same_bytes = old.system == system && old.used == len;
    let case = usize::from(!same_bytes) * 2 + usize::from(!as_made);
    OVER[case].fetch_add(1, Relaxed);
    static NAMED: AtomicU64 = AtomicU64::new(0);
    if NAMED.fetch_add(1, Relaxed) < 24 {
        OVER_NAMED.lock().unwrap_or_else(|e| e.into_inner()).push(format!(
            "first: object {:#x} {:?} bind {:#x} memory {:#x}+{:#x} made {} makings ago, its header {}; second: \
             object {object:#x} {:?} bind {bind:#x} memory {system:#x}+{len:#x}; by {}",
            old.object,
            old.kind,
            old.bind,
            old.system,
            old.used,
            made.saturating_sub(old.id),
            if as_made { "as it was made" } else { "changed" },
            kind_of(vtable),
            crate::writers::chain_text(&crate::writers::title_chain()),
        ));
    }
}

/// Diagnostics: a piece made with bind `bind`: counted by bit; one with a
/// vertex or index bit and the constant-buffer bit (its +0x38 a record,
/// which the rewritten loads would bind as an address) is named once; a
/// class of kind "other" is named once.
#[cfg(feature = "diagnostics")]
fn made_bind(bind: u16, kind: Kind, vtable: usize) {
    for (bit, n) in BIND_BITS.iter().enumerate() {
        if bind >> bit & 1 != 0 {
            n.fetch_add(1, Relaxed);
        }
    }
    if bind & 3 != 0 && bind & 4 != 0 {
        add(VERTEX_CONSTANT, 1);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                bind = format_args!("{bind:#x}"),
                vtable = format_args!("{vtable:#x}"),
                "pieces: a buffer with a vertex or index bind and the constant-buffer bit has a piece; its +0x38 is a \
                 view record, which the root view loads take for an address (said once; counted)"
            )
        });
    }
    if kind == Kind::Other {
        let mut seen = OTHER_CLASSES.lock().unwrap_or_else(|e| e.into_inner());
        if !seen.contains(&vtable) {
            seen.push(vtable);
            tracing::debug!(
                vtable = format_args!("{vtable:#x}"),
                bind = format_args!("{bind:#x}"),
                "pieces: a piece of a buffer object of another class than placed buffers and vertex buffers (said once \
                 per class)"
            );
        }
    }
}

/// The frame lines (diagnostics), with the range open.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    if RANGE[1].load(Relaxed) == 0 {
        return;
    }
    let c: [u64; COUNTS] = std::array::from_fn(|i| FRAME[i].swap(0, Relaxed));
    let per = |i: usize| c[i] as f64 / frames;
    let mb = |i: usize| c[i] as f64 / 1e6 / frames;
    let waiting = waiting().outstanding();
    let (live, live_bytes, large, own, resting) = state().as_ref().map_or((0, 0, 0, 0, 0), |s| {
        (
            s.pieces.len(),
            s.pieces.values().map(|p| p.len).sum::<u64>(),
            s.buffers.values().filter(|b| b.space.is_some()).count(),
            s.buffers.values().filter(|b| b.space.is_none()).count(),
            s.resting.len(),
        )
    });
    tracing::debug!(
        "  pieces per frame: made {:.2} placed, {:.2} vertex copies, {:.2} other ({:.2} MB, {:.2} ms on the making \
         threads); vertex copies' fills {:.2} ({:.3} MB), fills with no piece {:.2}; copies sent up {:.2} ({:.2} MB); \
         released by the allocator {:.2}, at their object's end {:.2} (ends of objects in the arena with no piece \
         {:.2}), at their object's making again {:.2}; spaces free again once the submissions started at their \
         release finished {:.2}; buffer objects made over bytes a live piece has {:.2} ({:.3} MB of such bytes); large \
         buffers made {:.3}, own buffers made {:.3}; now \
         {live} pieces ({} MB), {large} large buffers, {own} own buffers, {resting} spaces waiting, {:.1} MB up \
         waiting; refused (served from title memory) {}: no slot {}, no buffer {}; upload memory refused {}, reads \
         not all there {}, system copies read in place {:.2} (of them faulted and read through the kernel {}), waits \
         for upload memory {:.2} ({:.2} gave up after 1 s)",
        per(MADE),
        per(MADE + 1),
        per(MADE + 2),
        mb(MADE_BYTES),
        c[MADE_US] as f64 / 1e3 / frames,
        per(FILLS),
        mb(FILL_BYTES),
        per(FILLS_NO_PIECE),
        per(UPLOADED),
        mb(UPLOADED_BYTES),
        per(RELEASED),
        per(ENDED),
        per(ENDED_NO_PIECE),
        per(REMADE),
        per(SETTLED),
        per(OVER_LIVE),
        mb(OVER_BYTES),
        per(LARGE_MADE),
        per(OWN_MADE),
        live_bytes >> 20,
        waiting as f64 / 1e6,
        c[REFUSED],
        c[NO_SLOT],
        c[NO_BUFFER],
        c[NO_UPLOAD],
        c[UNREADABLE],
        per(IN_PLACE) + per(IN_PLACE_FAULTED),
        c[IN_PLACE_FAULTED],
        per(WAITS),
        per(WAIT_TIMEOUTS),
    );
    let n = crate::sparse::counts(crate::sparse::Class::Geometry);
    let mib = |b: u64| b as f64 / (1 << 20) as f64;
    // What the live pieces would hold with memory in steps of each size:
    // the steps any piece lies on (the pieces are in address order).
    const STEPS: [u64; 5] = [64 << 10, 256 << 10, 1 << 20, CHUNK_TIGHT, CHUNK_NORMAL];
    let on_steps = state().as_ref().map_or([0; STEPS.len()], |s| {
        let mut held = [0u64; STEPS.len()];
        let mut next = [0u64; STEPS.len()];
        for (&address, p) in &s.pieces {
            for (i, step) in STEPS.iter().enumerate() {
                let first = (address / step).max(next[i]);
                let end = (address + p.len).div_ceil(*step);
                if end > first {
                    held[i] += (end - first) * step;
                    next[i] = end;
                }
            }
        }
        held
    });
    tracing::debug!(
        "  pieces, the large buffers as reserved buffers with memory where pieces lie (tiled resources tier {}; from \
         tier 2): {} alive ({:.0} MB reserved, {:.1} MB with memory in {} chunks of {} MiB mapped); per frame: chunks mapped \
         {:.2}, unmapped {:.2}, the copy queue told to wait for mappings {:.2}; since the start: pieces refused for \
         want of a chunk's memory {} (expected 0), large buffers made whole instead {}; the live pieces lie on {:.0} \
         MB in steps of 64 KiB, {:.0} of 256 KiB, {:.0} of 1 MiB, {:.0} of 2 MiB, {:.0} of 4 MiB (own buffers with them)",
        n.tier,
        n.buffers,
        mib(n.reserved),
        mib(n.held),
        n.mapped,
        geometry_sizing().0 >> 20,
        n.maps as f64 / frames,
        n.unmaps as f64 / frames,
        per(COPY_WAITS),
        n.refused,
        n.whole,
        mib(on_steps[0]),
        mib(on_steps[1]),
        mib(on_steps[2]),
        mib(on_steps[3]),
        mib(on_steps[4]),
    );
    let (answered, answerers) = ANSWERED.take(frames);
    let (arena, arena_askers) = ARENA_ASKERS.take(frames);
    let first: Vec<u64> = std::mem::take(&mut *FIRST_ARENA.lock().unwrap_or_else(|e| e.into_inner()));
    tracing::debug!(
        "  pieces per frame, lookups answered from pieces {answered:.0} ({answerers}; a bind kept by a draw's memo or \
         a staged view asks once); arena addresses with no piece \
         answered as title memory {arena:.1} ({arena_askers}; the first blocks: {})",
        first.iter().map(|b| format!("{:#x}", b << 16)).collect::<Vec<_>>().join(", "),
    );
    let (writes, writers) = WRITERS.take(frames);
    let binds: BTreeMap<u16, u64> = std::mem::take(&mut *WRITE_BINDS.lock().unwrap_or_else(|e| e.into_inner()));
    tracing::debug!(
        "  pieces per frame, shader writes declared into pieces {writes:.2} ({writers}; {:.2} MB), by kind {}, by bind \
         {}; into the range with no piece {:.2}",
        mb(WRITE_BYTES),
        KINDS.iter().enumerate().map(|(i, k)| format!("{k} {:.2}", per(WRITES + i))).collect::<Vec<_>>().join(", "),
        binds.iter().map(|(b, n)| format!("{b:#x} {:.2}", *n as f64 / frames)).collect::<Vec<_>>().join(", "),
        per(WRITES_NO_PIECE),
    );
    tracing::debug!(
        "  pieces per frame, the layer's reads at a piece's address, from its system copy: {}; of pieces a program was \
         declared to write (the card's bytes differ): {}; at an address of the range with no piece {:.2}; rectangles \
         whose system copy was gone at submission (not drawn) {:.2}; writes of ours refused (expected 0): {}; \
         writes of ours into a live piece's system copy (expected 0): bottom-of-pipe \
         {:.2}, title copies {:.2}",
        READERS.iter().enumerate().map(|(i, r)| format!("{r} {:.2}", per(READS + i))).collect::<Vec<_>>().join(", "),
        READERS
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{r} {:.2}", per(READS_WRITTEN + i)))
            .collect::<Vec<_>>()
            .join(", "),
        per(READ_NO_PIECE),
        per(RECTS_GONE),
        REFUSALS.iter().enumerate().map(|(i, r)| format!("{r} {:.2}", per(REFUSED_WRITES + i))).collect::<Vec<_>>().join(", "),
        per(OURS),
        per(OURS + 1),
    );
    let bits: Vec<String> = BIND_BITS
        .iter()
        .enumerate()
        .filter_map(|(bit, n)| {
            let n = n.swap(0, Relaxed);
            (n > 0).then(|| format!("{:#x} {:.2}", 1u32 << bit, n as f64 / frames))
        })
        .collect();
    tracing::debug!(
        "  pieces per frame, the title's premises: pieces made by bind bit {}; with a vertex or index bit and the \
         constant-buffer bit {:.2} (expected 0); vertex copies filled again after a lookup answered from them {:.2} (expected 0); \
         ray-tracing vertex headers outside the vertex buffer's piece {:.2}; compute graph sources with no piece \
         {:.2}, asking past their piece's end {:.2}",
        if bits.is_empty() { "none".to_owned() } else { bits.join(", ") },
        per(VERTEX_CONSTANT),
        per(FILLED_BOUND),
        per(HEADER_OUTSIDE),
        per(ALIAS_NO_PIECE),
        per(ALIAS_PAST_END),
    );
    let over: Vec<u64> = OVER.iter().map(|n| n.load(Relaxed)).collect();
    if over.iter().any(|&n| n > 0) {
        tracing::debug!(
            "  pieces, buffer objects made over bytes of a live piece since the start: over the same bytes, the first \
             object's header as it was made {}, changed {}; over other bytes that meet them, as it was made {}, \
             changed {}",
            over[0],
            over[1],
            over[2],
            over[3],
        );
        for line in std::mem::take(&mut *OVER_NAMED.lock().unwrap_or_else(|e| e.into_inner())).iter() {
            tracing::debug!("  pieces, a buffer object made over bytes of a live piece: {line}");
        }
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod constant_read_tests {
    use super::*;
    const BASE: u64 = 1 << 46;

    /// A valid 32-byte source in a 256-byte device slot.
    fn piece(src: &[u8]) -> Piece {
        Piece {
            id: 1,
            slot: 0,
            offset: 0,
            len: UNIT,
            system: src.as_ptr() as usize,
            used: src.len(),
            object: 0,
            bind: 0,
            kind: Kind::Placed,
            written: false,
            span: None,
            #[cfg(feature = "diagnostics")]
            bound: false,
        }
    }

    /// A matching address pair does not make the next occupant the owner.
    #[test]
    fn a_reused_constant_address_never_reads_the_next_owner() {
        let mut src = [0x33u8; 32];
        let mut dest = [0xaau8; 16];
        let mut s = State::default();
        let p = piece(&src);
        let read = ConstantRead::identify(BASE, &p, BASE + 16, 16).unwrap();
        assert!(read.copy_locked(&s, &mut dest).is_none());
        src.fill(0x55);
        let mut next = piece(&src);
        next.id += 1;
        let retry = ConstantRead::identify(BASE, &next, BASE + 16, 16).unwrap();
        s.pieces.insert(BASE, next);
        assert!(read.copy_locked(&s, &mut dest).is_none());
        assert_eq!(dest, [0xaa; 16]);
        assert!(retry.copy_locked(&s, &mut dest).is_some());
        assert_eq!(dest, [0x55; 16]);
    }

    /// A new GPU write, a short destination or alignment padding requires
    /// the card copy. Never publish a partial view from the system copy.
    #[test]
    fn constant_reads_check_both_bounds_and_late_shader_writes() {
        let src = [0x33u8; 32];
        let mut dest = [0xaau8; 16];
        let mut s = State::default();
        let p = piece(&src);
        assert!(ConstantRead::identify(BASE, &p, BASE + 17, 16).is_none());
        assert!(ConstantRead::identify(BASE, &p, BASE + 16, usize::MAX).is_none());
        let read = ConstantRead::identify(BASE, &p, BASE + 16, 16).unwrap();
        s.pieces.insert(BASE, p);
        assert!(read.copy_locked(&s, &mut dest[..15]).is_none());
        s.pieces.get_mut(&BASE).unwrap().written = true;
        assert!(read.copy_locked(&s, &mut dest).is_none());
        assert_eq!(dest, [0xaa; 16]);
    }

    /// sc-barriers-17: the read lock's mirror rechecks and copies exactly as `STATE`'s table does,
    /// and with the switch off (here: never decided) the table's changes leave the mirror alone.
    #[test]
    fn the_mirror_reads_as_the_table_and_off_it_is_left_alone() {
        use crate::amd_speed::pieces_host::pieces_lock as pl;
        let mut src = [0x33u8; 32];
        let p = piece(&src);
        let v = view_of(&p);
        for (at, len) in [(BASE, 32), (BASE + 16, 16), (BASE + 17, 16), (BASE + 16, usize::MAX), (BASE, 0)] {
            assert!(ConstantRead::identify(BASE, &p, at, len) == ConstantRead::identify_view(BASE, &v, at, len));
        }
        let read = ConstantRead::identify(BASE, &p, BASE + 16, 16).unwrap();
        let mut s = State::default();
        s.pieces.insert(BASE, p);
        let (mut a, mut b) = ([0xaau8; 16], [0xaau8; 16]);
        assert_eq!(read.copy_locked(&s, &mut a), read.copy_viewed(Some(&v), &mut b));
        assert_eq!(a, b);
        // The next owner, a written piece, no piece: refused both ways.
        src.fill(0x55);
        let next = Piece { id: 2, ..piece(&src) };
        assert!(read.copy_viewed(Some(&view_of(&next)), &mut b).is_none());
        assert!(read.copy_viewed(Some(&pl::View { written: true, ..v }), &mut b).is_none());
        assert!(read.copy_viewed(None, &mut b).is_none());
        // Off: a release and a write in the table do not touch the mirror.
        assert!(!pl::enabled());
        s.pieces.get_mut(&BASE).unwrap().written = true;
        pl::written(BASE);
        s.release(BASE);
        assert!(pl::INDEX.with_get(BASE, |v| v.is_none()));
    }
}

#[cfg(test)]
mod upload_reservation_tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn submission_only_releases_queued_bytes_while_another_prepares() {
        let state = Mutex::new(Waiting::default());
        let drained = Condvar::new();
        let slow = reserve(&state, &drained, 192 << 20, || unreachable!());
        let mut fast = reserve(&state, &drained, 64 << 20, || unreachable!());
        {
            let mut s = state.lock().unwrap();
            fast.commit(&mut s);
            assert_eq!(s.outstanding(), MOST);
            assert!(s.busy(1));
            assert_eq!(s.drain_uploads().1, 64 << 20);
            assert_eq!(s.drain_uploads().1, 0);
            assert_eq!(s.outstanding(), 192 << 20);
            assert!(!s.busy(64 << 20));
            assert!(s.busy((64 << 20) + 1));
        }
        drop(fast);
        drop(slow);
        assert_eq!(state.lock().unwrap().outstanding(), 0);
    }

    /// On threads of their own: a submission that waited for the table would never end.
    #[test]
    fn a_submission_takes_the_copies_while_another_thread_has_the_table() {
        let table = STATE.lock().unwrap_or_else(|e| e.into_inner());
        HAS_COPIES.store(true, Ordering::Release);
        let (done, taken) = mpsc::channel();
        std::thread::spawn(move || done.send(take().len()));
        assert!(taken.recv_timeout(Duration::from_secs(10)).is_ok(), "the submission waited for the table");
        drop(table);
    }

    #[test]
    fn a_cancelled_preparation_wakes_a_waiting_producer() {
        for unwind in [false, true] {
            let state = Mutex::new(Waiting::default());
            let drained = Condvar::new();
            let (waiting, ready) = mpsc::channel();
            let (done, woke) = mpsc::channel();
            std::thread::scope(|scope| {
                let guard = reserve(&state, &drained, MOST, || unreachable!());
                scope.spawn(|| {
                    let _next = reserve(&state, &drained, 1, || waiting.send(()).unwrap());
                    done.send(()).unwrap();
                });
                ready.recv_timeout(Duration::from_secs(2)).unwrap();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                    let _guard = guard;
                    if unwind {
                        panic!("cancel during preparation");
                    }
                }));
                assert_eq!(result.is_err(), unwind);
                woke.recv_timeout(Duration::from_millis(750)).unwrap();
            });
            let g = state.lock().unwrap_or_else(|e| e.into_inner());
            assert_eq!(g.outstanding(), 0);
        }
    }

    #[test]
    fn a_copy_that_cannot_be_read_goes_up_as_zeros() {
        let src: Vec<u8> = (0..5000u32).map(|i| i as u8 | 1).collect();
        // Upload memory used before.
        let mut into = vec![0xddu8; src.len()];
        let all = read_or_zeros(&mut into, |into| {
            // The reader stops part of the way.
            let part = into.len() / 2;
            into[..part].copy_from_slice(&src[..part]);
            false
        });
        assert!(!all);
        assert_eq!(into, vec![0u8; src.len()], "part of a copy, or bytes of an earlier upload, would go up");
        // Readable: the bytes as they are.
        into.fill(0xdd);
        assert!(read_or_zeros(&mut into, |into| {
            into.copy_from_slice(&src);
            true
        }));
        assert_eq!(into, src);
    }
}

/// Reading a piece's system copy where it is ([`read_system`]).
#[cfg(test)]
mod system_read_tests {
    use super::*;

    fn source(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i ^ (i >> 8) ^ 0x5a) as u8).collect()
    }

    #[test]
    fn a_system_copy_in_the_arena_is_copied_where_it_is_and_the_kernel_is_not_asked() {
        let src = source(5000);
        let mut into = vec![0xccu8; src.len()];
        let how = read_system_with(
            src.as_ptr() as usize,
            &mut into,
            true,
            |from, to, len| {
                assert_eq!((from, len), (src.as_ptr(), src.len()));
                // SAFETY: the test's buffers, `len` bytes each.
                unsafe { std::ptr::copy_nonoverlapping(from, to, len) };
                true
            },
            |_, _| panic!("the guarded reader was asked for a copy read in place"),
        );
        assert_eq!(how, (true, SystemRead::InPlace));
        assert_eq!(into, src);
    }

    #[test]
    fn a_fault_in_place_asks_the_guarded_reader_which_writes_every_byte_again() {
        let src = source(5000);
        let mut into = vec![0xccu8; src.len()];
        let how = read_system_with(
            src.as_ptr() as usize,
            &mut into,
            true,
            |_, to, len| {
                // Part of the destination is written before the fault.
                // SAFETY: the test's destination, `len` bytes.
                unsafe { std::ptr::write_bytes(to, 0xee, len / 2) };
                false
            },
            |from, into| {
                // SAFETY: the test's source, as long as `into`.
                into.copy_from_slice(unsafe { std::slice::from_raw_parts(from, into.len()) });
                true
            },
        );
        assert_eq!(how, (true, SystemRead::Faulted));
        assert_eq!(into, src, "bytes written before the fault are left in the upload");
    }

    /// A copy that faults in place after part of it is written, with the
    /// guarded reader failing too after part of it: nothing of either part
    /// and nothing the upload memory held before is left.
    #[test]
    fn a_copy_neither_reader_can_read_goes_up_as_zeros() {
        let src = source(5000);
        // Upload memory used before.
        let mut into = vec![0xddu8; src.len()];
        let how = read_system_with(
            src.as_ptr() as usize,
            &mut into,
            true,
            |from, to, len| {
                // SAFETY: the test's buffers, `len` bytes each.
                unsafe { std::ptr::copy_nonoverlapping(from, to, len / 2) };
                false
            },
            |_, into| {
                let part = into.len() / 4;
                into[..part].fill(0xee);
                false
            },
        );
        assert_eq!(how, (false, SystemRead::Faulted));
        assert_eq!(into, vec![0u8; src.len()], "part of a copy, or bytes of an earlier upload, would go up");
        // The guarded reader alone, failing after part of it: zeros too.
        into.fill(0xdd);
        let how = read_system_with(
            src.as_ptr() as usize,
            &mut into,
            false,
            |_, _, _| panic!("read in place outside the arena"),
            |_, into| {
                into[..100].fill(0xee);
                false
            },
        );
        assert_eq!(how, (false, SystemRead::Guarded));
        assert_eq!(into, vec![0u8; src.len()]);
    }

    #[test]
    fn outside_the_arena_or_switched_off_only_the_guarded_reader_reads() {
        let src = source(300);
        let mut into = vec![0u8; src.len()];
        for readable in [true, false] {
            let how = read_system_with(
                src.as_ptr() as usize,
                &mut into,
                false,
                |_, _, _| panic!("read in place outside the arena"),
                |from, into| {
                    assert_eq!(from, src.as_ptr());
                    into.copy_from_slice(&src);
                    readable
                },
            );
            assert_eq!(how, (readable, SystemRead::Guarded));
            // Readable: the bytes. Not: zeros, whatever the reader left.
            assert_eq!(into, if readable { src.clone() } else { vec![0u8; src.len()] });
        }
        // (No arena is open in a test process: the real reader goes the
        // same way.)
        into.fill(0);
        assert_eq!(read_system(src.as_ptr() as usize, &mut into), (true, SystemRead::Guarded));
        assert_eq!(into, src);
    }

    /// With the real copies on real pages, as the pager leaves them: read
    /// in place while committed; a page decommitted under the copy faults
    /// into the kernel's read, which fails without a crash; committed
    /// again, the next read is in place again.
    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn decommitted_pages_fault_into_the_kernels_read_and_the_next_copy_is_in_place_again() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_DECOMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        const PAGE: usize = 4096;
        let real = |system: usize, into: &mut [u8]| {
            read_system_with(system, into, true, crate::safecopy::copy_known, crate::host::read_title)
        };
        // SAFETY: three pages of our own, reserved and committed.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 3 * PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) }.cast::<u8>();
        assert!(!base.is_null());
        let src = source(3 * PAGE);
        // SAFETY: the pages just committed.
        unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), base, src.len()) };
        let mut into = vec![0xccu8; 3 * PAGE];
        assert_eq!(real(base as usize, &mut into), (true, SystemRead::InPlace));
        assert_eq!(into, src);
        // An unaligned part that ends inside the last page.
        let mut part = vec![0u8; PAGE + 123];
        assert_eq!(real(base as usize + 1000, &mut part), (true, SystemRead::InPlace));
        assert_eq!(part, src[1000..1000 + PAGE + 123]);

        // The pager takes the middle page back.
        // SAFETY: a page of our allocation.
        assert_ne!(unsafe { VirtualFree(base.add(PAGE).cast(), PAGE, MEM_DECOMMIT) }, 0);
        assert_eq!(real(base as usize, &mut into), (false, SystemRead::Faulted));
        assert_eq!(into, vec![0u8; 3 * PAGE], "the page read before the fault is left in the upload");
        // What lies before the page is still read in place.
        let mut first = vec![0u8; PAGE];
        assert_eq!(real(base as usize, &mut first), (true, SystemRead::InPlace));
        assert_eq!(first, src[..PAGE]);

        // Committed again (zeros): readable in place.
        // SAFETY: the page decommitted above, inside our reservation.
        assert!(!unsafe { VirtualAlloc(base.add(PAGE).cast(), PAGE, MEM_COMMIT, PAGE_READWRITE) }.is_null());
        assert_eq!(real(base as usize, &mut into), (true, SystemRead::InPlace));
        assert_eq!(into[..PAGE], src[..PAGE]);
        assert_eq!(into[PAGE..2 * PAGE], [0u8; PAGE]);
        assert_eq!(into[2 * PAGE..], src[2 * PAGE..]);
        // SAFETY: our whole allocation, released once.
        assert_ne!(unsafe { VirtualFree(base.cast(), 0, MEM_RELEASE) }, 0);
    }
}

#[cfg(test)]
mod space_tests {
    use super::*;

    #[test]
    fn chunk_size_for_selects_2mib_on_tight_and_honors_valid_overrides() {
        for (tight, small, default) in [(true, true, 1 << 20), (true, false, 2 << 20), (false, false, 4 << 20)] {
            assert_eq!(chunk_size_for(tight, small, None), default);
            for (raw, mib) in [("1", 1), ("2", 2), ("4", 4), (" 2 ", 2)] {
                let chunk = chunk_size_for(tight, small, parse_chunk_override(raw));
                assert_eq!(chunk, mib << 20);
                assert!(chunk.is_multiple_of(64 << 10) && LARGE.is_multiple_of(chunk));
                let space = Space::new(chunk);
                let last = space.chunk_used.len() - 1;
                assert_eq!(space.chunk_cap(last), ((chunk - TAIL) / UNIT) as u32);
                assert_eq!(space.chunk_range(last).1, UNITS);
            }
            for invalid in ["", "0", "3", "8", "16", "-1", "2MB"] {
                assert_eq!(parse_chunk_override(invalid), None);
                assert_eq!(chunk_size_for(tight, small, parse_chunk_override(invalid)), default);
            }
        }
    }

    fn pick(s: &Space, n: u32, now_ms: u64) -> Option<u32> {
        pick_place(std::iter::once((0, s)), n, now_ms).map(|(_, first)| first)
    }

    #[test]
    fn fullest_chunk_first_packs_occupied_before_unmapped_and_drains_sparse_chunks() {
        let mut s = Space::new(CHUNK_TIGHT);
        let u = s.chunk_units;
        let piece = u / 10;
        s.take(0, piece);
        s.take(2 * u, u - 2 * piece);
        for expected in [3 * u - 2 * piece, 3 * u - piece] {
            let first = pick(&s, piece, 100).unwrap();
            assert_eq!(first, expected);
            s.take(first, piece);
        }
        assert_eq!(pick(&s, piece, 100), Some(piece));
        assert_eq!(&s.chunk_used[..3], &[piece, 0, u]);

        // The last old piece can settle without a new piece pinning chunk 0.
        s.release(0, piece, 100);
        assert_eq!(s.chunk_used[0], 0);
        s.release(3 * u - piece, piece, 200);
        assert_eq!(pick(&s, piece, 1000), Some(3 * u - piece));
    }

    #[test]
    fn fullest_fit_across_slots_can_start_inside_a_run_but_never_crosses_a_boundary() {
        let mut low = Space::new(CHUNK_TIGHT);
        let mut high = Space::new(CHUNK_TIGHT);
        let u = low.chunk_units;
        low.take(0, 1);
        high.take(u + 32, u - 32);
        assert_eq!(pick_place([(1, &low), (5, &high)].into_iter(), 32, 100), Some((5, u)));
        assert_eq!(pick(&high, 33, 100), Some(0));
        // Two separate holes are not one contiguous fit.
        high.release(u + 64, 16, 100);
        assert_eq!(pick(&high, 40, 100), Some(0));
    }

    #[test]
    fn straddle_only_when_no_intra_chunk_fit_and_prefer_the_fuller_pair() {
        let mut s = Space::new(CHUNK_TIGHT);
        let u = s.chunk_units;
        s.take(0, u - 4);
        s.take(u + 4, u - 4);
        s.take(2 * u, u - 4);
        s.take(3 * u + 4, u - 4);
        s.release(8, 6, 10);
        assert_eq!(pick(&s, 8, 100), Some(3 * u - 4));
        s.release(32, 8, 10);
        assert_eq!(pick(&s, 8, 100), Some(32));
        assert_eq!(pick(&s, 9, 100), Some(4 * u));
    }

    #[test]
    fn empty_chunk_prefers_recently_emptied_within_idle_window() {
        let mut s = Space::new(CHUNK_TIGHT);
        let u = s.chunk_units;
        for (c, at) in [(1, 900), (2, 1000)] {
            s.take(c * u, 1);
            s.release(c * u, 1, at);
        }
        assert_eq!(pick(&s, u, 1100), Some(2 * u));
        assert_eq!(pick(&s, u, 1450), Some(2 * u));
        assert_eq!(pick(&s, u, 1451), Some(0));
        s.take(2 * u, 1);
        assert_eq!(s.chunk_emptied_ms[2], 0);
    }

    #[test]
    fn multi_chunk_piece_aligns_to_chunk_boundary_to_avoid_extra_chunk() {
        let mut s = Space::new(CHUNK_TIGHT);
        let u = s.chunk_units;
        let start = 3 * u / 4;
        let n = 5 * u / 4;
        s.take(0, start);
        s.take(start + 3 * u, UNITS - (start + 3 * u));
        // 1.5 + 2.5 MiB ends exactly at 4 MiB and needs just one new chunk.
        assert_eq!(pick(&s, n, 100), Some(start));
        // One unit later would touch three chunks with the same two new maps.
        s.take(start, 1);
        assert_eq!(pick(&s, n, 100), Some(u));
    }

    #[test]
    fn run_edges_and_bridges_preserve_free_units() {
        let mut free = BTreeMap::from([(2, 8), (14, 4)]);
        take_range(&mut free, 2, 3);
        assert_eq!(free, BTreeMap::from([(5, 5), (14, 4)]));
        take_range(&mut free, 14, 4);
        take_range(&mut free, 8, 2);
        assert_eq!(free, BTreeMap::from([(5, 3)]));
        give(&mut free, 2, 3);
        give(&mut free, 14, 4);
        give(&mut free, 8, 6);
        assert_eq!(free, BTreeMap::from([(2, 16)]));
    }

    #[test]
    fn take_range_splits_middle_of_free_run_and_rollback_restores_chunk_used() {
        let mut s = Space::new(CHUNK_TIGHT);
        s.take(32768, UNITS - 32768);
        s.take(8192, 4096);
        assert_eq!(s.free, BTreeMap::from([(0, 8192), (12288, 20480)]));
        assert_eq!(s.chunk_used[1], 4096);
        s.release(8192, 4096, 0);
        assert_eq!(s.free, BTreeMap::from([(0, 32768)]));
        assert_eq!(s.chunk_used[1], 0);
        assert_eq!(s.chunk_emptied_ms[1], 0);

        s.take(8191, 8194);
        assert_eq!(&s.chunk_used[..3], &[1, 8192, 1]);
        s.release(8191, 8194, 0);
        assert_eq!(&s.chunk_used[..3], &[0; 3]);
        assert_eq!(&s.chunk_emptied_ms[..3], &[0; 3]);
        assert_eq!(s.free, BTreeMap::from([(0, 32768)]));
    }

    /// The first fit takes the same units as the search it was before
    /// (`take_units`: the first free run that has them, from its start), and
    /// what is given back leaves the same free runs.
    #[test]
    fn the_first_fit_and_the_free_runs_are_what_they_were() {
        fn take_units(free: &mut BTreeMap<u32, u32>, n: u32) -> Option<u32> {
            let (&first, &len) = free.iter().find(|&(_, &len)| len >= n)?;
            free.remove(&first);
            if len > n {
                free.insert(first + n, len - n);
            }
            Some(first)
        }
        fn give_before(free: &mut BTreeMap<u32, u32>, mut first: u32, mut n: u32) {
            if let Some((&a, &len)) = free.range(..first).next_back()
                && a + len == first
            {
                free.remove(&a);
                first = a;
                n += len;
            }
            if let Some(&len) = free.get(&(first + n)) {
                free.remove(&(first + n));
                n += len;
            }
            free.insert(first, n);
        }
        let mut s = Space::new(CHUNK_TIGHT);
        let mut before = BTreeMap::from([(0, UNITS)]);
        let mut held: Vec<(u32, u32)> = Vec::new();
        let mut seed = 0x2545_f491u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..20_000 {
            let r = next();
            if held.is_empty() || r % 5 < 3 {
                let n = 1 + next() % 30_000;
                let first = s.free.iter().find(|&(_, &len)| len >= n).map(|(&first, _)| first);
                assert_eq!(first, take_units(&mut before, n));
                if let Some(first) = first {
                    s.take(first, n);
                    held.push((first, n));
                }
            } else {
                let (first, n) = held.swap_remove(next() as usize % held.len());
                s.release(first, n, 1);
                give_before(&mut before, first, n);
            }
            assert_eq!(s.free, before);
        }
        let used: u32 = held.iter().map(|h| h.1).sum();
        assert_eq!(s.chunk_used.iter().sum::<u32>(), used);
        // Every place the fullest first names is free, and as long as asked.
        for n in [1, 100, 8192, 20_000] {
            if let Some((_, first)) = pick_place(std::iter::once((0, &s)), n, 10) {
                let (&run, &len) = s.free.range(..=first).next_back().expect("a free run");
                assert!(first + n <= run + len);
            }
        }
    }

    /// sc-diagnostics-06, the off path (every room tracked: the switch off, and
    /// every card but AMD's): [`place`] gives what the search and the first fit
    /// gave before, over a long run of makings and releases in two buffers.
    #[test]
    fn with_every_room_tracked_the_placement_is_as_it_was() {
        for fullest in [true, false] {
            let mut rooms = [Space::new(CHUNK_TIGHT), Space::new(CHUNK_TIGHT)];
            let mut held: Vec<(usize, u32, u32)> = Vec::new();
            let mut seed = 0x9e37_79b9u32;
            let mut next = || {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed
            };
            for step in 0..6_000u64 {
                let now = step * 7;
                if held.is_empty() || next() % 5 < 3 {
                    let n = 1 + next() % 20_000;
                    let spaces = || rooms.iter().enumerate().map(|(i, s)| (i as u32 * 3, s));
                    let before = if fullest {
                        pick_place(spaces(), n, now)
                    } else {
                        spaces().find_map(|(slot, s)| {
                            let (&first, _) = s.free.iter().find(|&(_, &len)| len >= n)?;
                            Some((slot, first))
                        })
                    };
                    let mut read = false;
                    let (found, by_first_fit) = place(spaces(), n, fullest, || {
                        read = true;
                        now
                    });
                    assert_eq!(found, before);
                    assert!(!by_first_fit);
                    assert_eq!(read, fullest, "the clock is read for the search only, as before");
                    if let Some((slot, first)) = found {
                        let i = (slot / 3) as usize;
                        rooms[i].take(first, n);
                        held.push((i, first, n));
                    }
                } else {
                    let (i, first, n) = held.swap_remove(next() as usize % held.len());
                    rooms[i].release(first, n, now);
                }
            }
            for (i, room) in rooms.iter().enumerate() {
                let used: u32 = held.iter().filter(|h| h.0 == i).map(|h| h.2).sum();
                assert_eq!(room.chunk_used.iter().sum::<u32>(), used);
            }
        }
    }

    /// sc-diagnostics-06, on: an untracked room (a buffer committed whole) keeps
    /// no chunk counts and takes the first fit; a tracked room still goes first
    /// by the search.
    #[test]
    fn an_untracked_room_takes_the_first_fit_and_keeps_no_chunk_counts() {
        let mut whole = Space::untracked(CHUNK_TIGHT);
        let u = whole.chunk_units;
        whole.take(0, 10);
        whole.take(10, u);
        whole.release(0, 10, 50);
        assert!(whole.chunk_used.iter().all(|&c| c == 0));
        assert!(whole.chunk_emptied_ms.iter().all(|&c| c == 0));
        assert_eq!(whole.free, BTreeMap::from([(0, 10), (10 + u, UNITS - 10 - u)]));
        // The first fit, from the lowest run that has them.
        assert_eq!(place(std::iter::once((2, &whole)), 8, true, || 0), (Some((2, 0)), true));
        assert_eq!(place(std::iter::once((2, &whole)), 11, true, || 0), (Some((2, 10 + u)), true));
        // With the fullest first off, the first fit as before (not counted as the switch's).
        assert_eq!(place(std::iter::once((2, &whole)), 8, false, || 0), (Some((2, 0)), false));
        // A tracked room beside it is searched first.
        let mut reserved = Space::new(CHUNK_TIGHT);
        reserved.take(0, 1);
        assert_eq!(place([(2, &whole), (4, &reserved)].into_iter(), 8, true, || 0), (Some((4, 1)), false));
        // Nothing fits anywhere: a new buffer is made, by neither.
        assert_eq!(place([(2, &whole), (4, &reserved)].into_iter(), UNITS, true, || 0), (None, false));
    }

    /// `CMAC_GEOMETRY_MIX`: a piece goes to a buffer committed whole that has room, whatever the
    /// chunks hold and whichever search is made; to one mapped by chunk only where none has. Off:
    /// where it went.
    #[test]
    fn with_the_mix_whole_buffers_are_filled_before_any_chunk() {
        // In the lower slot, and with the fuller chunk: every search of all of them ends there.
        let mut mapped = Space::new(CHUNK_TIGHT);
        let u = mapped.chunk_units;
        mapped.take(0, u - 100);
        for untracked in [false, true] {
            let new = if untracked { Space::untracked(CHUNK_TIGHT) } else { Space::new(CHUNK_TIGHT) };
            let mut whole = Space { whole: true, ..new };
            whole.take(0, 1);
            for fullest in [true, false] {
                let place_in = |whole: &Space, n: u32, mix: bool| {
                    place_in([(1, &mapped), (7, whole)].into_iter(), n, fullest, mix, || 0).0
                };
                assert_eq!(place_in(&whole, 50, false), Some((1, u - 100)));
                assert_eq!(place_in(&whole, 50, true), Some((7, 1)));
                assert_eq!(place_in(&whole, UNITS, true), None, "a new buffer is made");
            }
            whole.take(1, UNITS - 1);
            for fullest in [true, false] {
                let found = place_in([(1, &mapped), (7, &whole)].into_iter(), 50, fullest, true, || 0);
                assert_eq!(found, (Some((1, u - 100)), false), "no whole buffer has room");
            }
        }
    }

    /// The mix over a busy time and after it: four buffers whole, the later ones by chunk; what is
    /// made once there is room goes to the whole ones, so the chunks stay empty.
    #[test]
    fn the_mix_makes_four_buffers_whole_and_the_later_ones_empty_again() {
        fn put(rooms: &mut Vec<Space>, n: u32) -> (usize, u32) {
            let found = place_in(rooms.iter().enumerate().map(|(i, s)| (i as u32, s)), n, true, true, || 0).0;
            let (slot, first) = found.unwrap_or_else(|| {
                let whole = rooms.iter().filter(|s| s.whole).count() as u64;
                let whole = crate::sparse::geometry_next_whole_for(true, true, whole);
                rooms.push(Space { whole, ..Space::new(CHUNK_NORMAL) });
                (rooms.len() as u32 - 1, 0)
            });
            rooms[slot as usize].take(first, n);
            (slot as usize, first)
        }
        assert_eq!(State::default().whole_large(), 0);
        // Two pieces a buffer.
        let n = UNITS / 2;
        let mut rooms = Vec::new();
        let held: Vec<(usize, u32)> = (0..12).map(|_| put(&mut rooms, n)).collect();
        assert_eq!(rooms.iter().map(|s| s.whole).collect::<Vec<_>>(), [true, true, true, true, false, false]);
        // The busy time ends: those by chunk empty, and one piece of a whole one goes.
        for &(slot, first) in held.iter().filter(|h| h.0 >= 4) {
            rooms[slot].release(first, n, 1);
        }
        let mut last = held[2];
        for _ in 0..8 {
            rooms[last.0].release(last.1, n, 1);
            last = put(&mut rooms, n);
            assert!(rooms[last.0].whole);
        }
        assert_eq!(rooms.len(), 6);
        for mapped in rooms.iter().filter(|s| !s.whole) {
            assert_eq!(mapped.used, 0);
            assert!(mapped.chunk_used.iter().all(|&c| c == 0));
        }
    }

    /// The minute line's last part: each kind of large buffer apart, and the work since the start.
    #[test]
    fn the_minute_line_tells_the_two_kinds_of_buffers_apart() {
        const MB: u32 = ((1 << 20) / UNIT) as u32;
        let mut kinds = ByKind { chunks: [30, 12, 1], copy_waits: 9, heaps: [5, 3], own_made: 7, ..ByKind::default() };
        // (An untracked one keeps no chunk counts: its units are told all the same.)
        for (used, whole, tracked) in [(100, true, true), (50, true, false), (20, false, true)] {
            let new = if tracked { Space::new(CHUNK_NORMAL) } else { Space::untracked(CHUNK_NORMAL) };
            let mut space = Space { whole, ..new };
            space.take(0, used * MB);
            kinds.count(&space);
        }
        assert_eq!(
            kinds.text(),
            "2 of the large buffers committed whole (512 MB, 150 MB of it used), 1 mapped by chunk (20 MB used); since the \
             start: 30 chunks mapped, 12 unmapped, 9 waits of the copy queue for a mapping, 1 pieces refused for want of a \
             chunk's memory, 5 heaps of chunks made, 3 released, 7 buffers of one piece made"
        );
    }

    /// sc-streaming-06: with the switch off (every card but an AMD one asked for it) a placement
    /// that finds no room asks for nothing outside the lock and keeps no spare; asked to, it says
    /// a large buffer is wanted and makes nothing under the lock.
    #[test]
    fn with_make_unlocked_off_no_room_never_leaves_the_lock() {
        assert!(!crate::amd_speed::test_card(false, crate::amd_speed::pieces_host::make_unlocked::on));
        let mut s = State::default();
        // Off: the old path (no host in the tests, so no buffer either), never NeedLarge.
        assert_eq!(s.room_in(4096, false).map(|r| r.is_some()), Ok(false));
        assert!(s.room(4096).is_none());
        assert!(s.spare.is_none() && s.buffers.is_empty());
        // On: a large buffer is wanted, nothing made or taken under the lock.
        assert_eq!(s.room_in(4096, true).map(|r| r.is_some()), Err(NeedLarge));
        assert!(s.spare.is_none() && s.buffers.is_empty() && s.room_left() == 0);
        // A piece's own buffer is never asked for outside the lock.
        assert_eq!(s.room_in(OWN + 1, true).map(|r| r.is_some()), Ok(false));
    }

    /// sc-streaming-06: a room's taken units follow its takes and releases (the look ahead's count).
    #[test]
    fn a_rooms_used_units_follow_its_takes_and_releases() {
        let mut s = Space::new(CHUNK_TIGHT);
        s.take(0, 10);
        s.take(100, 5);
        assert_eq!(s.used, 15);
        s.release(0, 10, 0);
        assert_eq!(s.used, 5);
        let mut w = Space::untracked(CHUNK_TIGHT);
        w.take(0, 7);
        assert_eq!(w.used, 7);
    }
}
