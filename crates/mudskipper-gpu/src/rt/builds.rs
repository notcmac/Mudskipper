//! The title's ray-tracing structures built on the card through D3D12's DXR
//! (`plan-dxr-port.md`, phase 5; ported from larp
//! `larp-gpu\src\rt.rs`, GPL-3.0-or-later). AMD cards only, behind
//! `MUD_RT_HOST=1`: NVIDIA cards run larp, which does this already.
//!
//! The title calls its builder (`XboxBvhBuilder.dll`) through four imports
//! and takes its structure memory through two functions of its own;
//! `mudskipper_hle::rt_hooks` holds all six and hands the calls here
//! ([`install`] sets our answer). From then on:
//!
//! - **Memory** ([`block`], [`freed`]): a block of the title's structure
//!   memory is a host buffer (`super::sparse::Block`, reserved where it can
//!   be) and its card address is the name the title uses for it. The CPU's
//!   addresses over that range are reserved too, so no title memory is ever
//!   handed out there and no name stands for two things. A prebuilt
//!   (rehydrated) structure, whose address is title memory, gets a range of
//!   a slab (`super::sparse::Lease`) named by that address. A structure ends
//!   when the title frees or unmaps the memory its name lies in
//!   ([`released`]).
//! - **Prebuild** ([`prebuild`]): the host driver's sizes for the host's
//!   form of the inputs (`super::inputs`), and 256 bytes of scratch: the
//!   builds use scratch of their own (`super::work`). Inputs the host
//!   cannot build are sized by the title's own builder.
//! - **Build** ([`build`]), **rehydrate** ([`rehydrate`], built in full
//!   from its inputs) and **copy** ([`copy`], cloning and compacting): each
//!   is recorded on the host list behind the title's list. The console's
//!   packed indices and quantised positions are decoded first, and a top
//!   level's instances rewritten to name the host structures
//!   (`super::passes`); a structure the host did not build gets mask 0 in
//!   every top level. Compacted sizes are written by the card into slots of
//!   ours and stored at the title's addresses once the list has run, and a
//!   copy of one the title makes on its list reads the slot
//!   ([`size_copied`]). Updates (flag 0x20) update the host structure.
//! - **Refusals**: a structure the host cannot build is counted by reason
//!   (said once each) and has no host structure.
//! - **Lifetimes**: every list holds what it records with (structures,
//!   buffers, slots) until it is reset; a top level holds the bottom levels
//!   its instances could name while it is alive.
//!
//! Host ray tracing wins over `MUD_BVH_BUILDER`: with it taken
//! ([`taken`]), the title's builder programs are never made or run.
//!
//! **Positions** (phase 6, larp's `TRIANGLES` and instance arrays): with the
//! positions' pool there (`super::sparse::positions`; none on a card of 10
//! GB or less), each bottom level built gets a copy of its triangles'
//! positions in the pool (`super::passes::TRIANGLES`), in place again at a
//! rebuild where it fits and no copy of the structure shares it; a copy of a
//! structure shares its source's. Each top level has an instance array in
//! the pool for its name, from its first build until its memory is given
//! back, written by the instances pass: a dword an instance, the pool
//! offset of its bottom level's copy (`super::passes::NONE` for none). A top
//! level that cannot have one is not built (counted). The replacements that
//! read positions bind both (`super::bind`).
//!
//! The trace (phase 6, `super::bind`) finds a top level by the title's
//! address with [`bind`], which gives the empty top level for a name with
//! none, and a view heap slot's with [`shown`], which gives a top level only
//! once the list that first built it has run.
//!
//! **CPU addresses**: a block's are reserved so no title memory is handed
//! out there. The title never touches its structure memory on the CPU (larp
//! reserves nothing and runs); should it, a handler commits the page it
//! touched instead of letting the access fault ([`touched`], counted on the
//! recorder's line). What it writes there is not the structure's.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed}};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::inputs::{self, Header, Refusal};
use super::passes::{self, NONE, Passes};
use super::sparse::{self, Block, Class, Lease, Range, Span, Whole};
use super::work::{self, Rec, SizeSlot, TitleRec, Via};

// ---- the switch ----

/// The title's structure arena, asked through `mudskipper_hle::rt_hooks`:
/// the size of the range it handed out at an address (0 for none), and
/// whether an address lies in its block. Both take a lock of the title's:
/// asked with no lock of ours held.
#[derive(Clone, Copy)]
pub struct Arena {
    pub handed_out: fn(u64) -> u64,
    pub in_arena: fn(u64) -> bool,
}

/// Set once the builder's calls are ours (`install`).
static TAKEN: AtomicBool = AtomicBool::new(false);
static ARENA: OnceLock<Arena> = OnceLock::new();

/// Called once the title's four builder imports and two memory functions
/// are held (`mudskipper_hle::rt_hooks::install`): whether the builds
/// answer them from now on. False (said) with host ray tracing's memory off
/// (`super::sparse::on`: the switch, an AMD card, DXR tier 1.1).
pub fn install(arena: Arena) -> bool {
    if !sparse::on() {
        tracing::warn!("host ray tracing (MUD_RT_HOST): no structure memory on this card; the title's builder answers its calls");
        return false;
    }
    let _ = ARENA.set(arena);
    TAKEN.store(true, Relaxed);
    if std::env::var_os("MUD_BVH_BUILDER").is_some_and(|v| v == "1") {
        tracing::info!("host ray tracing (MUD_RT_HOST) wins over MUD_BVH_BUILDER: the title's builder programs are never made or run");
    }
    tracing::info!(
        "host ray tracing (MUD_RT_HOST): the title's structures are built on the card through DXR (prebuild, build, \
         rehydrate, copy, update); the title's structure memory is host buffers"
    );
    true
}

/// Whether the builds answer the title's builder (and its own builder's
/// programs are not to run). One atomic: free with the switch unset.
pub(crate) fn taken() -> bool {
    TAKEN.load(Relaxed)
}

/// The builder, made at the first call that needs it: `None` (said) where
/// the device has no DXR interface, a pass does not compile or the empty
/// top level cannot be built; the title's own builder then answers.
fn ready() -> Option<&'static Builder> {
    if !taken() {
        return None;
    }
    static READY: OnceLock<Option<Builder>> = OnceLock::new();
    READY
        .get_or_init(|| {
            let made = crate::host::host().and_then(|h| Builder::new(&h.device));
            if made.is_none() {
                tracing::warn!("host ray tracing (MUD_RT_HOST): the builds could not be set up; the title's builder answers its calls");
            }
            made
        })
        .as_ref()
}

// ---- structures ----

/// Where a structure lies.
enum Mem {
    /// In a block of ours, at its name.
    Block { _span: Span, _block: Arc<Block>, gpu: u64, len: u64 },
    /// A slab's range (a prebuilt structure, or a destination outside our
    /// blocks).
    Lease(Lease),
}

impl Mem {
    fn gpu(&self) -> u64 {
        match self {
            Mem::Block { gpu, .. } => *gpu,
            Mem::Lease(l) => l.gpu(),
        }
    }

    fn len(&self) -> u64 {
        match self {
            Mem::Block { len, .. } => *len,
            Mem::Lease(l) => l.len(),
        }
    }
}

/// A host structure, named by the title's address.
pub(crate) struct Structure {
    name: u64,
    top: bool,
    flags: u32,
    mem: Arc<Mem>,
    /// For a top level, the bottom levels its instances could name.
    bottoms: Option<Arc<Table>>,
    /// Its compacted size, when a build asked for it.
    compacted: Option<Arc<SizeSlot>>,
    /// A bottom level's copy of its triangles' positions in the pool.
    positions: Option<Arc<Range>>,
    /// A top level's instance array in the pool.
    array: Option<Arc<Range>>,
    /// Set once the list that first built it there has run and the
    /// submissions running then have finished ([`Rec::after_run`]).
    ran: Arc<AtomicBool>,
    /// Its copy of positions is shared with a copy of the structure: a
    /// rebuild writes another.
    shared: AtomicBool,
}

impl Structure {
    pub(crate) fn gpu(&self) -> u64 {
        self.mem.gpu()
    }
}

/// The bottom levels alive, as the instances pass reads them: (name, card
/// address) pairs sorted by name, beside them the pool offset of each one's
/// copy of positions ([`NONE`] for none), and the structures, held.
pub(crate) struct Table {
    bytes: Vec<u8>,
    copies: Vec<u8>,
    entries: u32,
    _held: Vec<Arc<Structure>>,
}

/// The structures alive and the compacted sizes the title was promised.
#[derive(Default)]
struct Store {
    map: BTreeMap<u64, Arc<Structure>>,
    /// Bumped when a bottom level comes or goes: the table is made again.
    generation: u64,
    table: Option<(u64, Arc<Table>)>,
    /// The title addresses post-build information is written to, and the
    /// slot the card writes it into.
    sizes: BTreeMap<u64, Arc<SizeSlot>>,
    /// The top levels' instance arrays by name, from the first build there
    /// until the memory is given back.
    arrays: BTreeMap<u64, Arc<Range>>,
}

/// Promised sizes kept at most (the title reuses a few addresses).
const SIZES_MOST: usize = 4096;

impl Store {
    fn insert(&mut self, s: Arc<Structure>) {
        let top = s.top;
        let old = self.map.insert(s.name, s);
        if !top || old.is_some_and(|o| !o.top) {
            self.generation += 1;
        }
    }

    fn remove(&mut self, name: u64) {
        if let Some(old) = self.map.remove(&name)
            && !old.top
        {
            self.generation += 1;
        }
    }

    /// Ends every structure named in `[at, at + len)`, and the sizes
    /// promised there.
    fn end(&mut self, at: u64, len: u64) -> u64 {
        let end = at.saturating_add(len.max(1));
        let names: Vec<u64> = self.map.range(at..end).map(|(&n, _)| n).collect();
        for &n in &names {
            self.remove(n);
        }
        let sizes: Vec<u64> = self.sizes.range(at..end).map(|(&n, _)| n).collect();
        for n in sizes {
            self.sizes.remove(&n);
        }
        let arrays: Vec<u64> = self.arrays.range(at..end).map(|(&n, _)| n).collect();
        for n in arrays {
            self.arrays.remove(&n);
        }
        names.len() as u64
    }

    /// The table of bottom levels, made again when one came or went.
    fn table(&mut self) -> Arc<Table> {
        if let Some((g, t)) = &self.table
            && *g == self.generation
        {
            return t.clone();
        }
        let held: Vec<Arc<Structure>> = self.map.values().filter(|s| !s.top).cloned().collect();
        let mut bytes = Vec::with_capacity(held.len() * 16 + 16);
        let mut copies = Vec::with_capacity(held.len() * 4 + 16);
        for s in &held {
            bytes.extend(s.name.to_le_bytes());
            bytes.extend(s.gpu().to_le_bytes());
            copies.extend(s.positions.as_ref().map_or(NONE, |r| r.offset() as u32).to_le_bytes());
        }
        let entries = held.len() as u32;
        bytes.resize(bytes.len().max(16), 0);
        copies.resize(copies.len().max(16), 0);
        let t = Arc::new(Table { bytes, copies, entries, _held: held });
        self.table = Some((self.generation, t.clone()));
        t
    }

    fn promise(&mut self, dest: u64, slot: Arc<SizeSlot>) {
        if self.sizes.len() >= SIZES_MOST && !self.sizes.contains_key(&dest) {
            self.sizes.clear();
        }
        self.sizes.insert(dest, slot);
    }
}

// ---- counts ----

/// The builds' counts since the last recorder line, and since the start.
struct Counts {
    bottoms: AtomicU64,
    bottoms_updated: AtomicU64,
    tops: AtomicU64,
    tops_updated: AtomicU64,
    rehydrated: AtomicU64,
    copies: [AtomicU64; 2],
    bytes: AtomicU64,
    refused: [AtomicU64; Refusal::ALL.len()],
    refused_all: [AtomicU64; Refusal::ALL.len()],
    masked: AtomicU64,
    /// Positions: copies written and their triangles, copies refused (no
    /// room: the bottom level has none), instance arrays made, refused (the
    /// top level is not built) and made anew at another place.
    copies_written: AtomicU64,
    copy_triangles: AtomicU64,
    copies_refused: AtomicU64,
    arrays: AtomicU64,
    arrays_refused: AtomicU64,
    arrays_moved: AtomicU64,
}

static COUNTS: Counts = Counts {
    bottoms: AtomicU64::new(0),
    bottoms_updated: AtomicU64::new(0),
    tops: AtomicU64::new(0),
    tops_updated: AtomicU64::new(0),
    rehydrated: AtomicU64::new(0),
    copies: [const { AtomicU64::new(0) }; 2],
    bytes: AtomicU64::new(0),
    refused: [const { AtomicU64::new(0) }; Refusal::ALL.len()],
    refused_all: [const { AtomicU64::new(0) }; Refusal::ALL.len()],
    masked: AtomicU64::new(0),
    copies_written: AtomicU64::new(0),
    copy_triangles: AtomicU64::new(0),
    copies_refused: AtomicU64::new(0),
    arrays: AtomicU64::new(0),
    arrays_refused: AtomicU64::new(0),
    arrays_moved: AtomicU64::new(0),
};

/// Counts a structure refused, said the first time for each reason.
fn refused(why: Refusal, dest: u64) {
    COUNTS.refused[why.index()].fetch_add(1, Relaxed);
    if COUNTS.refused_all[why.index()].fetch_add(1, Relaxed) == 0 {
        tracing::warn!(
            why = why.name(),
            dest = format_args!("{dest:#x}"),
            "host ray tracing: a structure is not built on the host (its instances get mask 0); the first of this reason"
        );
    }
}

/// The recorder's line: every second while F2 records, else every five.
fn tick(b: &Builder) {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let recording = crate::overlay::record::recording();
    let every = std::time::Duration::from_secs(if recording { 1 } else { 5 });
    {
        let Ok(mut last) = LAST.try_lock() else { return };
        let now = std::time::Instant::now();
        match *last {
            Some(t) if now - t < every => return,
            None => {
                *last = Some(now);
                return;
            }
            _ => *last = Some(now),
        }
    }
    let take = |a: &AtomicU64| a.swap(0, Relaxed);
    let refusals: Vec<String> = Refusal::ALL
        .iter()
        .filter_map(|r| {
            let n = take(&COUNTS.refused[r.index()]);
            (n > 0).then(|| format!("{} {n}", r.name()))
        })
        .collect();
    let (alive, alive_bytes) = {
        let s = b.store.lock().unwrap_or_else(|e| e.into_inner());
        (s.map.len(), s.map.values().map(|s| s.mem.len()).sum::<u64>())
    };
    let (work_buffers, work_bytes) = work::pooled();
    let slots = work::slots_alive();
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let positions = if positions_pool().is_some() {
        format!(
            "; positions: copies {} ({} triangles), refused {}, arrays {} (refused {}, moved {})",
            take(&COUNTS.copies_written),
            take(&COUNTS.copy_triangles),
            take(&COUNTS.copies_refused),
            take(&COUNTS.arrays),
            take(&COUNTS.arrays_refused),
            take(&COUNTS.arrays_moved),
        )
    } else {
        String::new()
    };
    let touched = TOUCHED.load(Relaxed);
    let touched = if touched > 0 { format!("; title CPU touches of structure memory {touched} pages") } else { String::new() };
    let text = format!(
        "host built: bottoms {} (+{} updated), tops {} (+{} updated), rehydrated {}, copies {} cloned {} compacted, {:.1} MB; \
         refused {} [{}], instances masked {}; {slots} size slots; alive {alive} ({:.1} MB), work {work_buffers} buffers ({:.1} MB), \
         structure memory {:.1} MB{positions}{touched}",
        take(&COUNTS.bottoms),
        take(&COUNTS.bottoms_updated),
        take(&COUNTS.tops),
        take(&COUNTS.tops_updated),
        take(&COUNTS.rehydrated),
        take(&COUNTS.copies[0]),
        take(&COUNTS.copies[1]),
        mb(take(&COUNTS.bytes)),
        refusals.len(),
        refusals.join(", "),
        take(&COUNTS.masked),
        mb(alive_bytes),
        mb(work_bytes),
        mb(sparse::card_bytes()),
    );
    if recording {
        crate::overlay::recording_line(&format!("RT {text}"));
    }
    tracing::info!("{text}");
}

// ---- the builder ----

/// What the builds record with: the device's DXR interface, the three
/// passes, the empty top level and the structures alive.
pub(crate) struct Builder {
    device: ID3D12Device5,
    plain: ID3D12Device,
    passes: Passes,
    empty: Whole,
    store: Mutex<Store>,
}

// SAFETY: D3D12 objects are free-threaded; the store is behind its lock.
unsafe impl Send for Builder {}
// SAFETY: as above.
unsafe impl Sync for Builder {}

/// A structure the title asked for, read from its description.
#[derive(Clone, Copy, Debug)]
struct Ask {
    dest: u64,
    /// The title address of its 24 bytes of inputs.
    inputs: u64,
    source: u64,
    /// Post-build descriptions: count and address (16 bytes each).
    posts: (u32, u64),
}

/// A structure to build, ready to record.
struct Job {
    ask: Ask,
    top: bool,
    flags: u32,
    geometries: Vec<D3D12_RAYTRACING_GEOMETRY_DESC>,
    decodes: Vec<(usize, inputs::Decode)>,
    positions: Vec<(usize, inputs::Quantised)>,
    transforms: Vec<(usize, [u32; 12])>,
    /// A top level's instances: host card address of the title's, their
    /// count and title address.
    instances: Option<(u64, u32, u64)>,
    /// The structure updated (flag 0x20).
    from: Option<Arc<Structure>>,
    info: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
    mem: Arc<Mem>,
}

impl Builder {
    /// The builder on `device`; `None` (said) where it cannot be.
    pub(crate) fn new(device: &ID3D12Device) -> Option<Builder> {
        let Ok(device5) = device.cast::<ID3D12Device5>() else {
            tracing::warn!("host ray tracing: the device has no DXR interface (ID3D12Device5)");
            return None;
        };
        let passes = Passes::new(device)?;
        let empty = empty_top(device, &device5)?;
        Some(Builder { device: device5, plain: device.clone(), passes, empty, store: Mutex::new(Store::default()) })
    }

    fn store(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The empty top level's card address.
    pub(crate) fn empty_gpu(&self) -> u64 {
        // SAFETY: a live buffer.
        unsafe { self.empty.resource().GetGPUVirtualAddress() }
    }

    /// The structure named `name`, if the host has one.
    pub(crate) fn structure(&self, name: u64) -> Option<Arc<Structure>> {
        self.store().map.get(&name).cloned()
    }

    /// The host driver's sizes for the title's inputs at `at`, or why the
    /// host would not build them.
    fn sizes(&self, at: u64) -> Result<D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO, Refusal> {
        let h = inputs::header(at)?;
        if !h.top && h.count > inputs::MOST_GEOMETRIES {
            return Err(Refusal::TooLarge);
        }
        let geometries = inputs::described(&h, 256)?;
        let host = inputs::host_inputs(h.top, h.flags & !inputs::PERFORM_UPDATE, h.count, &geometries, 0);
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        // SAFETY: the inputs and the descriptions they point at live through the call.
        unsafe { self.device.GetRaytracingAccelerationStructurePrebuildInfo(&host, &mut info) };
        Ok(info)
    }

    /// Where the structure named `dest` of `len` bytes lies: the memory of
    /// the one there now if it is large enough, the block of ours it lies
    /// in, else a slab's range.
    fn place(&self, dest: u64, len: u64, reuse: bool) -> Result<Arc<Mem>, Refusal> {
        if reuse
            && let Some(s) = self.structure(dest)
            && s.mem.len() >= len
        {
            return Ok(s.mem.clone());
        }
        if let Some((block, at)) = sparse::block_at(dest) {
            // (`is_multiple_of`, as CI's clippy asks, 2026-12-06.)
            if !dest.is_multiple_of(256) || at + len > block.width() {
                return Err(Refusal::Room);
            }
            let span = block.span(at, len).ok_or(Refusal::Memory)?;
            return Ok(Arc::new(Mem::Block { _span: span, _block: block, gpu: dest, len }));
        }
        sparse::lease(len).map(|l| Arc::new(Mem::Lease(l))).ok_or(Refusal::Memory)
    }

    /// The job for `ask`, its buffers found and its memory placed.
    fn job(&self, rec: &dyn Rec, ask: Ask, rehydrate: bool) -> Result<Job, Refusal> {
        let h: Header = inputs::header(ask.inputs)?;
        let mut flags = h.flags;
        if rehydrate {
            flags &= !inputs::PERFORM_UPDATE;
        }
        let update = flags & inputs::PERFORM_UPDATE != 0;
        let from = if update {
            let source = if ask.source == 0 { ask.dest } else { ask.source };
            let s = self.structure(source).ok_or(Refusal::NoSource)?;
            if s.top != h.top || s.flags & inputs::ALLOW_UPDATE == 0 {
                return Err(Refusal::NoSource);
            }
            Some(s)
        } else {
            None
        };
        let (mut geometries, mut decodes, mut positions, mut transforms) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut instances = None;
        if h.top {
            if h.count > 0 {
                if h.count.div_ceil(64) > inputs::MOST_GROUPS {
                    return Err(Refusal::TooLarge);
                }
                let gpu = rec.source(h.descs, u64::from(h.count) * inputs::INSTANCE_BYTES).ok_or(Refusal::NoCopy)?;
                instances = Some((gpu, h.count, h.descs));
            }
        } else {
            if h.count > inputs::MOST_GEOMETRIES {
                return Err(Refusal::TooLarge);
            }
            let mut via = Via(rec);
            for i in 0..u64::from(h.count) {
                let g = inputs::geometry(h.descs + i * inputs::GEOMETRY_BYTES, &mut via)?;
                let at = geometries.len();
                if let Some(d) = g.decode {
                    decodes.push((at, d));
                }
                if let Some(p) = g.positions {
                    positions.push((at, p));
                }
                if let Some(t) = g.transform {
                    transforms.push((at, t));
                }
                geometries.push(g.desc);
            }
        }
        // The sizes, with a stand-in where a pass or the upload memory sets
        // an address later (the driver looks only at whether it is null).
        let mut sized = geometries.clone();
        for &(k, _) in &decodes {
            sized[k].Anonymous.Triangles.IndexBuffer = 256;
        }
        for &(k, _) in &positions {
            sized[k].Anonymous.Triangles.VertexBuffer.StartAddress = 256;
        }
        for &(k, _) in &transforms {
            sized[k].Anonymous.Triangles.Transform3x4 = 256;
        }
        let host = inputs::host_inputs(h.top, flags & !inputs::PERFORM_UPDATE, h.count, &sized, 0);
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        // SAFETY: the inputs and descriptions live through the call.
        unsafe { self.device.GetRaytracingAccelerationStructurePrebuildInfo(&host, &mut info) };
        if info.ResultDataMaxSizeInBytes == 0 {
            return Err(Refusal::TooLarge);
        }
        let len = info.ResultDataMaxSizeInBytes.next_multiple_of(256);
        let mem = match &from {
            Some(from) if from.name == ask.dest => from.mem.clone(),
            _ => self.place(ask.dest, len, true)?,
        };
        if mem.len() < len {
            return Err(Refusal::Room);
        }
        Ok(Job { ask, top: h.top, flags, geometries, decodes, positions, transforms, instances, from, info, mem })
    }

    /// Records the structures `asks` on `rec`: refused ones counted (their
    /// names end), the others decoded, built (bottom levels first) and
    /// their post-build information written.
    fn record(&self, rec: &dyn Rec, asks: &[Ask], rehydrate: bool) {
        let mut jobs = Vec::new();
        for &ask in asks {
            match self.job(rec, ask, rehydrate) {
                Ok(j) => jobs.push(j),
                Err(why) => {
                    refused(why, ask.dest);
                    self.store().remove(ask.dest);
                    // What the title is told of a structure that is not
                    // built: a size it can make a copy of (which is refused
                    // in turn).
                    for (dest, _) in posts(ask.posts) {
                        rec.write_after(dest, None, 256);
                    }
                }
            }
        }
        if jobs.is_empty() {
            return;
        }
        // The positions' pool (phase 6): each top level's instance array
        // first, as a top level that cannot have one is not built.
        let pool = positions_pool();
        let mut arrays: Vec<Option<Arc<Range>>> = Vec::with_capacity(jobs.len());
        if pool.is_some() {
            jobs.retain(|job| {
                let Some((_, count, _)) = job.instances.filter(|_| job.top) else {
                    arrays.push(None);
                    return true;
                };
                if let Some(array) = self.array_for(job.ask.dest, count) {
                    arrays.push(Some(array));
                    return true;
                }
                refused(Refusal::Memory, job.ask.dest);
                self.store().remove(job.ask.dest);
                for (dest, _) in posts(job.ask.posts) {
                    rec.write_after(dest, None, 256);
                }
                false
            });
            if jobs.is_empty() {
                return;
            }
        } else {
            arrays.resize(jobs.len(), None);
        }
        let list = rec.list();
        let mut held: Vec<Box<dyn std::any::Any + Send + Sync>> = Vec::new();

        // The passes' outputs, one buffer: decoded indices, positions,
        // rewritten instances, each on 256.
        let mut out_len = 0u64;
        let mut at_out = |len: u64| {
            let at = out_len;
            out_len += len.next_multiple_of(256);
            at
        };
        let mut decoded = Vec::new();
        let mut positioned = Vec::new();
        let mut instanced = Vec::new();
        for (j, job) in jobs.iter().enumerate() {
            for &(k, d) in &job.decodes {
                decoded.push((j, k, d, at_out(passes::decoded_bytes(d.triangles))));
            }
            for &(k, q) in &job.positions {
                positioned.push((j, k, q, at_out(passes::positions_bytes(q.vertices))));
            }
            if let Some((gpu, count, title)) = job.instances {
                instanced.push((j, gpu, count, title, at_out(u64::from(count) * inputs::INSTANCE_BYTES)));
            }
        }
        let scratch_len: u64 = jobs.iter().map(|j| scratch_of(j).next_multiple_of(256)).sum();
        let out = if out_len > 0 { work::take(&self.plain, out_len) } else { None };
        let scratch = work::take(&self.plain, scratch_len.max(256));
        if (out_len > 0 && out.is_none()) || scratch.is_none() {
            for job in &jobs {
                refused(Refusal::Memory, job.ask.dest);
                self.store().remove(job.ask.dest);
                for (dest, _) in posts(job.ask.posts) {
                    rec.write_after(dest, None, 256);
                }
            }
            return;
        }
        let scratch = scratch.unwrap();
        // SAFETY: live buffers.
        let (out_gpu, scratch_gpu) = unsafe { (out.as_ref().map_or(0, |o| o.resource().GetGPUVirtualAddress()), scratch.resource().GetGPUVirtualAddress()) };

        // Each geometry's addresses: the passes' outputs and its transform
        // in upload memory.
        for &(j, k, _, at) in &decoded {
            jobs[j].geometries[k].Anonymous.Triangles.IndexBuffer = out_gpu + at;
        }
        for &(j, k, _, at) in &positioned {
            jobs[j].geometries[k].Anonymous.Triangles.VertexBuffer.StartAddress = out_gpu + at;
        }
        for job in &mut jobs {
            if job.transforms.is_empty() {
                continue;
            }
            let Some((gpu, cpu)) = rec.upload(48 * job.transforms.len() as u64) else { continue };
            for (n, (k, t)) in job.transforms.iter().enumerate() {
                // SAFETY: 48 bytes a transform of the upload memory asked for.
                unsafe {
                    std::ptr::copy_nonoverlapping(t.as_ptr().cast::<u8>(), cpu.add(48 * n), 48);
                    job.geometries[*k].Anonymous.Triangles.Transform3x4 = gpu + 48 * n as u64;
                }
            }
        }

        // Each bottom level's copy of positions (with the pool), from the
        // geometries as the build takes them.
        let copies: Vec<Option<Arc<Range>>> =
            jobs.iter().map(|j| if pool.is_some() && !j.top { self.copy_for(j) } else { None }).collect();
        // Shown in view heap slots once the list that first built it there
        // has run: a rebuild in place keeps the flag of before.
        let ran: Vec<Arc<AtomicBool>> = jobs
            .iter()
            .map(|j| match self.structure(j.ask.dest).filter(|s| s.gpu() == j.mem.gpu() && s.ran.load(Relaxed)) {
                Some(s) => s.ran.clone(),
                None => {
                    let flag = Arc::new(AtomicBool::new(false));
                    rec.after_run(flag.clone());
                    flag
                }
            })
            .collect();
        // The bottom levels are named before the top levels' table is made:
        // a top level built in the same batch finds them.
        let made: Vec<Arc<Structure>> = jobs
            .iter()
            .enumerate()
            .map(|(k, j)| {
                Arc::new(Structure {
                    name: j.ask.dest,
                    top: j.top,
                    flags: j.flags & !inputs::PERFORM_UPDATE,
                    mem: j.mem.clone(),
                    bottoms: None,
                    compacted: None,
                    positions: copies[k].clone(),
                    array: arrays[k].clone(),
                    ran: ran[k].clone(),
                    shared: AtomicBool::new(false),
                })
            })
            .collect();
        let table = {
            let mut s = self.store();
            for m in made.iter().filter(|m| !m.top) {
                s.insert(m.clone());
            }
            if instanced.is_empty() { None } else { Some(s.table()) }
        };

        work::uav_barrier(list);
        if let Some(out) = &out {
            work::barrier(list, &[out.resource()], D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            self.dispatch(rec, &decoded, &positioned, &instanced, out_gpu, table.as_deref(), &arrays);
            work::barrier(list, &[out.resource()], D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
        }
        if copies.iter().any(Option::is_some) {
            self.triangles(rec, &jobs, &copies);
        }
        work::barrier(list, &[scratch.resource()], D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        let mut scratch_at = scratch_gpu;
        let mut scratches = Vec::new();
        for job in &jobs {
            scratches.push(scratch_at);
            scratch_at += scratch_of(job).next_multiple_of(256);
        }
        for top in [false, true] {
            if top && jobs.iter().any(|j| !j.top) {
                work::uav_barrier(list);
            }
            for (j, job) in jobs.iter().enumerate().filter(|(_, j)| j.top == top) {
                let instances = instanced.iter().find(|i| i.0 == j).map_or(0, |i| out_gpu + i.4);
                let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                    DestAccelerationStructureData: job.mem.gpu(),
                    Inputs: inputs::host_inputs(job.top, job.flags, job.instances.map_or(0, |i| i.1), &job.geometries, instances),
                    SourceAccelerationStructureData: job.from.as_ref().map_or(0, |f| f.gpu()),
                    ScratchAccelerationStructureData: scratches[j],
                };
                // SAFETY: an open list; every address is live and held to the
                // list's run.
                unsafe { list.BuildRaytracingAccelerationStructure(&desc, None) };
                let update = job.from.is_some();
                let counter = match (job.top, update) {
                    (false, false) => &COUNTS.bottoms,
                    (false, true) => &COUNTS.bottoms_updated,
                    (true, false) => &COUNTS.tops,
                    (true, true) => &COUNTS.tops_updated,
                };
                counter.fetch_add(1, Relaxed);
                if rehydrate {
                    COUNTS.rehydrated.fetch_add(1, Relaxed);
                }
                COUNTS.bytes.fetch_add(job.info.ResultDataMaxSizeInBytes, Relaxed);
            }
        }
        work::uav_barrier(list);

        // Post-build information: compacted sizes written by the card into
        // slots, the others told from the host's sizes.
        let mut compacted: Vec<Option<Arc<SizeSlot>>> = vec![None; jobs.len()];
        let mut pages: Vec<ID3D12Resource> = Vec::new();
        let mut emits = Vec::new();
        for (j, job) in jobs.iter().enumerate() {
            for (dest, kind) in posts(job.ask.posts) {
                let compacting = kind == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE.0 as u32
                    && job.flags & inputs::ALLOW_COMPACTION != 0;
                let slot = if compacting { compacted[j].clone().or_else(SizeSlot::new) } else { None };
                match slot {
                    Some(slot) => {
                        if compacted[j].is_none() {
                            if !pages.iter().any(|p| p == slot.resource()) {
                                pages.push(slot.resource().clone());
                            }
                            emits.push((job.mem.gpu(), slot.clone()));
                            compacted[j] = Some(slot.clone());
                        }
                        rec.write_after(dest, Some(&slot), 0);
                        self.store().promise(dest, slot);
                    }
                    None => rec.write_after(dest, None, job.info.ResultDataMaxSizeInBytes.next_multiple_of(256)),
                }
            }
        }
        if !emits.is_empty() {
            let refs: Vec<&ID3D12Resource> = pages.iter().collect();
            work::barrier(list, &refs, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            for (gpu, slot) in &emits {
                let desc = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
                    DestBuffer: slot.gpu(),
                    InfoType: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
                };
                // SAFETY: an open list; the structure is built (barrier above)
                // and the slot is held.
                unsafe { list.EmitRaytracingAccelerationStructurePostbuildInfo(&desc, &[*gpu]) };
            }
            work::barrier(list, &refs, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
        }
        if let Some(out) = &out {
            work::barrier(list, &[out.resource()], D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COMMON);
        }
        work::barrier(list, &[scratch.resource()], D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
        work::uav_barrier(list);

        // Named: the bottom levels with their compacted sizes, the top
        // levels with the table they could name.
        let mut s = self.store();
        for (j, m) in made.into_iter().enumerate() {
            let structure = Arc::new(Structure {
                name: m.name,
                top: m.top,
                flags: m.flags,
                mem: m.mem.clone(),
                bottoms: if m.top { table.clone() } else { None },
                compacted: compacted[j].take(),
                positions: m.positions.clone(),
                array: m.array.clone(),
                ran: m.ran.clone(),
                shared: AtomicBool::new(false),
            });
            s.insert(structure.clone());
            held.push(Box::new(structure));
            held.push(Box::new(m));
        }
        drop(s);
        for job in jobs {
            if let Some(from) = job.from {
                held.push(Box::new(from));
            }
        }
        held.push(Box::new(table));
        held.push(Box::new(out));
        held.push(Box::new(scratch));
        held.push(Box::new(pages.into_iter().map(Keep).collect::<Vec<_>>()));
        rec.hold(Box::new(held));
    }

    /// The passes for one batch: packed indices, quantised positions, then
    /// instances, into `out` (in the unordered access state).
    // (Each input is one of the batch's lists; let through for CI's clippy,
    // 2026-12-06.)
    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &self,
        rec: &dyn Rec,
        decoded: &[(usize, usize, inputs::Decode, u64)],
        positioned: &[(usize, usize, inputs::Quantised, u64)],
        instanced: &[(usize, u64, u32, u64, u64)],
        out_gpu: u64,
        table: Option<&Table>,
        arrays: &[Option<Arc<Range>>],
    ) {
        let list = rec.list();
        let constants = |c: [u32; 4]| {
            // SAFETY: an open list with a pass's root signature set.
            unsafe { list.SetComputeRoot32BitConstants(0, 4, c.as_ptr().cast(), 0) };
        };
        if !decoded.is_empty() {
            self.passes.decode.bind(list);
            for &(_, _, d, at) in decoded {
                constants([d.triangles, u32::from(d.swap), d.source.1, 0]);
                // SAFETY: an open list; live, held buffers.
                unsafe {
                    list.SetComputeRootShaderResourceView(1, d.source.0);
                    list.SetComputeRootUnorderedAccessView(2, out_gpu + at);
                    list.Dispatch(d.triangles.div_ceil(2).div_ceil(64).max(1), 1, 1);
                }
            }
        }
        if !positioned.is_empty() {
            self.passes.positions.bind(list);
            for &(_, _, q, at) in positioned {
                constants([q.vertices, q.stride, q.source.1, 0]);
                // SAFETY: as above.
                unsafe {
                    list.SetComputeRootShaderResourceView(1, q.source.0);
                    list.SetComputeRootUnorderedAccessView(2, out_gpu + at);
                    list.Dispatch(q.vertices.div_ceil(64).max(1), 1, 1);
                }
            }
        }
        if let Some(table) = table.filter(|_| !instanced.is_empty()) {
            let Some((table_gpu, cpu)) = rec.upload(table.bytes.len() as u64) else { return };
            // SAFETY: upload memory of the table's length.
            unsafe { std::ptr::copy_nonoverlapping(table.bytes.as_ptr(), cpu, table.bytes.len()) };
            // The copies' offsets beside it, where a top level has an
            // instance array to write.
            let copies_gpu = if arrays.iter().any(Option::is_some) {
                let Some((gpu, cpu)) = rec.upload(table.copies.len() as u64) else { return };
                // SAFETY: upload memory of the offsets' length.
                unsafe { std::ptr::copy_nonoverlapping(table.copies.as_ptr(), cpu, table.copies.len()) };
                gpu
            } else {
                table_gpu
            };
            self.passes.instances.bind(list);
            for &(j, gpu, count, title, at) in instanced {
                let (source, bias) = inputs::split(gpu);
                let array = arrays.get(j).and_then(Option::as_ref);
                constants([count, table.entries, bias, u32::from(array.is_some())]);
                // SAFETY: as above; without an array the pass writes none
                // (its view is the output's, not written through).
                unsafe {
                    list.SetComputeRootShaderResourceView(1, source);
                    list.SetComputeRootShaderResourceView(2, table_gpu);
                    list.SetComputeRootUnorderedAccessView(3, out_gpu + at);
                    list.SetComputeRootShaderResourceView(4, copies_gpu);
                    list.SetComputeRootUnorderedAccessView(5, array.map_or(out_gpu + at, |a| a.gpu()));
                    list.Dispatch(count.div_ceil(64).max(1), 1, 1);
                }
                COUNTS.masked.fetch_add(masked(title, count, table), Relaxed);
            }
        }
    }

    /// The instance array of the top level named `dest`, for `count`
    /// instances: the one it has where that holds them (the top level is
    /// rebuilt in place, so a list recorded before a build and run after it
    /// reads the array that build writes), else one of room for at least
    /// [`ARRAY_LEAST`] (counted as made anew where it had one). `None` with
    /// no room in the pool (counted).
    fn array_for(&self, dest: u64, count: u32) -> Option<Arc<Range>> {
        let len = u64::from(count) * 4;
        if let Some(a) = self.store().arrays.get(&dest).filter(|a| a.len() >= len) {
            return Some(a.clone());
        }
        let room = u64::from(count.max(ARRAY_LEAST).next_power_of_two()) * 4;
        let Some(made) = sparse::positions_take(room).map(Arc::new) else {
            COUNTS.arrays_refused.fetch_add(1, Relaxed);
            return None;
        };
        COUNTS.arrays.fetch_add(1, Relaxed);
        if self.store().arrays.insert(dest, made.clone()).is_some() {
            COUNTS.arrays_moved.fetch_add(1, Relaxed);
        }
        Some(made)
    }

    /// The range of the pool for bottom level `job`'s copy of positions: its
    /// own of before where it fits and no copy of the structure shares it,
    /// else a new one. `None` with no room (counted: the bottom level has no
    /// copy, and its instances read [`NONE`]).
    fn copy_for(&self, job: &Job) -> Option<Arc<Range>> {
        let triangles: u64 = job.geometries.iter().map(|g| u64::from(triangles_of(g))).sum();
        let len = passes::copy_bytes(job.geometries.len(), triangles);
        let before = self.structure(job.ask.dest).filter(|s| !s.top && !s.shared.load(Relaxed));
        if let Some(r) = before.as_ref().and_then(|s| s.positions.clone()).filter(|r| r.len() >= len) {
            return Some(r);
        }
        let made = sparse::positions_take(len).map(Arc::new);
        if made.is_none() {
            COUNTS.copies_refused.fetch_add(1, Relaxed);
        }
        made
    }

    /// Records [`passes::TRIANGLES`] for each bottom level of `jobs` with a
    /// copy in `copies`: one dispatch a geometry, from its descriptions as
    /// the build takes them (the decoded indices and positions in place of
    /// the console's formats, readable by now).
    fn triangles(&self, rec: &dyn Rec, jobs: &[Job], copies: &[Option<Arc<Range>>]) {
        let list = rec.list();
        self.passes.triangles.bind(list);
        let align = |a: u64| (a & !15, (a & 15) as u32);
        for (job, copy) in jobs.iter().zip(copies) {
            let Some(copy) = copy else { continue };
            let geometries = job.geometries.len() as u32;
            let mut first = 0u32;
            for (g, d) in job.geometries.iter().enumerate() {
                let triangles = triangles_of(d);
                // SAFETY: triangle descriptions (`inputs::geometry` makes only those).
                let t = unsafe { d.Anonymous.Triangles };
                let index_size = match t.IndexFormat {
                    windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16_UINT => 2,
                    windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT => 4,
                    _ => 0,
                };
                // (a view nothing reads, where a geometry has no such buffer)
                let any = if t.VertexBuffer.StartAddress != 0 { t.VertexBuffer.StartAddress } else { copy.gpu() };
                let (vb, vbias) = align(any);
                let (ib, ibias) = align(if index_size != 0 && t.IndexBuffer != 0 { t.IndexBuffer } else { any });
                let (tf, tbias) = align(if t.Transform3x4 != 0 { t.Transform3x4 } else { any });
                let groups = triangles.div_ceil(64).clamp(1, inputs::MOST_GROUPS);
                let constants = [
                    triangles,
                    first,
                    g as u32,
                    geometries,
                    t.VertexFormat.0 as u32,
                    t.VertexBuffer.StrideInBytes as u32,
                    t.VertexCount,
                    vbias,
                    index_size,
                    ibias,
                    u32::from(t.Transform3x4 != 0),
                    tbias,
                    groups * 64,
                    0,
                    0,
                    0,
                ];
                // SAFETY: an open list with the pass bound; the inputs live
                // while the list holds them, the pool's range while the
                // structure (held by the list) does.
                unsafe {
                    list.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
                    list.SetComputeRootShaderResourceView(1, vb);
                    list.SetComputeRootShaderResourceView(2, ib);
                    list.SetComputeRootShaderResourceView(3, tf);
                    list.SetComputeRootUnorderedAccessView(4, copy.gpu());
                    list.Dispatch(groups, 1, 1);
                }
                first += triangles;
            }
            COUNTS.copies_written.fetch_add(1, Relaxed);
            COUNTS.copy_triangles.fetch_add(u64::from(first), Relaxed);
        }
    }

    /// Records the title's copy of the structure `source` to `dest` in
    /// `mode` (0 clone, 1 compact).
    fn copy(&self, rec: &dyn Rec, dest: u64, source: u64, mode: u32) {
        let Some(from) = self.structure(source).filter(|_| mode <= 1) else {
            refused(Refusal::NoSource, dest);
            self.store().remove(dest);
            return;
        };
        if dest == source {
            return;
        }
        let compact = mode == 1 && from.flags & inputs::ALLOW_COMPACTION != 0;
        let len = if compact { from.compacted.as_ref().map_or(0, |s| s.value()) } else { 0 };
        let len = if len == 0 { from.mem.len() } else { len.next_multiple_of(256) };
        let mem = match self.place(dest, len, false) {
            Ok(m) => m,
            Err(why) => {
                refused(why, dest);
                self.store().remove(dest);
                return;
            }
        };
        let list = rec.list();
        work::uav_barrier(list);
        let how = if compact {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT
        } else {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE
        };
        // SAFETY: an open list; both structures held to its run.
        unsafe { list.CopyRaytracingAccelerationStructure(mem.gpu(), from.gpu(), how) };
        work::uav_barrier(list);
        COUNTS.copies[usize::from(compact)].fetch_add(1, Relaxed);
        // The copy of positions and the instance array are the source's,
        // shared: a rebuild of either writes another copy.
        from.shared.store(true, Relaxed);
        let ran = Arc::new(AtomicBool::new(false));
        rec.after_run(ran.clone());
        let structure = Arc::new(Structure {
            name: dest,
            top: from.top,
            flags: from.flags,
            mem,
            bottoms: from.bottoms.clone(),
            compacted: None,
            positions: from.positions.clone(),
            array: from.array.clone(),
            ran,
            shared: AtomicBool::new(true),
        });
        self.store().insert(structure.clone());
        rec.hold(Box::new((structure, from)));
    }
}

/// An object held by a list (a page of slots' buffer).
struct Keep(#[allow(dead_code, reason = "held, not read")] ID3D12Resource);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Keep {}
// SAFETY: as above.
unsafe impl Sync for Keep {}

/// Room for this many instances at least in a top level's instance array
/// (16 KiB): the title sizes a top level once and builds any count up to
/// that there, and an array made anew elsewhere is counted.
const ARRAY_LEAST: u32 = 4096;

/// The triangles of a geometry as the host builds it (D3D12's primitive
/// indices run below it).
fn triangles_of(d: &D3D12_RAYTRACING_GEOMETRY_DESC) -> u32 {
    // SAFETY: triangle descriptions (`inputs::geometry` makes only those).
    let t = unsafe { d.Anonymous.Triangles };
    if t.VertexCount == 0 || t.VertexBuffer.StartAddress == 0 {
        0
    } else if t.IndexFormat == windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN {
        t.VertexCount / 3
    } else {
        t.IndexCount / 3
    }
}

/// The positions' pool: its card address (`None` with none, or on a card
/// of 10 GB or less).
fn positions_pool() -> Option<u64> {
    sparse::positions().map(|p| p.1)
}

/// The scratch a job's build needs.
fn scratch_of(job: &Job) -> u64 {
    if job.from.is_some() { job.info.UpdateScratchDataSizeInBytes } else { job.info.ScratchDataSizeInBytes }.max(256)
}

/// The post-build descriptions at `posts` (count, address): title address
/// and kind each.
fn posts((count, at): (u32, u64)) -> Vec<(u64, u32)> {
    (0..u64::from(count.min(64)))
        .filter_map(|i| Some((inputs::read::<u64>(at + 16 * i)?, inputs::read::<u32>(at + 16 * i + 8)?)))
        .filter(|&(dest, _)| dest != 0)
        .collect()
}

/// How many of `count` instances at the title address `at` name a bottom
/// level the table does not have (the pass gives them mask 0), for the
/// recorder: counted on the CPU from title memory, one top level a second
/// (else 0).
fn masked(at: u64, count: u32, table: &Table) -> u64 {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let Ok(mut last) = LAST.try_lock() else { return 0 };
        let now = std::time::Instant::now();
        if last.is_some_and(|t| now - t < std::time::Duration::from_secs(1)) {
            return 0;
        }
        *last = Some(now);
    }
    let mut bytes = vec![0u8; count as usize * inputs::INSTANCE_BYTES as usize];
    if !crate::host::read_into(at as *const u8, &mut bytes) {
        return 0;
    }
    let names: Vec<u64> = table.bytes.chunks_exact(16).take(table.entries as usize).map(|e| u64::from_le_bytes(e[..8].try_into().unwrap())).collect();
    bytes
        .chunks_exact(64)
        .map(|d| u64::from_le_bytes(d[56..64].try_into().unwrap()))
        .filter(|&blas| blas != 0 && names.binary_search(&blas).is_err())
        .count() as u64
}

/// The empty top level, built once on a queue of its own.
fn empty_top(device: &ID3D12Device, device5: &ID3D12Device5) -> Option<Whole> {
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    let inputs = inputs::host_inputs(true, 0, 0, &[], 0);
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    // SAFETY: inputs without descriptions.
    unsafe { device5.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info) };
    let structure = Whole::new(device, info.ResultDataMaxSizeInBytes.max(256), D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE, Class::Work)?;
    let scratch = Whole::new(device, info.ScratchDataSizeInBytes.max(256), D3D12_RESOURCE_STATE_UNORDERED_ACCESS, Class::Work)?;
    crate::host::name(structure.resource(), || "host ray tracing: the empty top level".to_owned());
    // SAFETY: objects of our own on the host device; the work is waited for.
    let built = unsafe {
        (|| -> windows::core::Result<bool> {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList4 = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
            let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: structure.resource().GetGPUVirtualAddress(),
                Inputs: inputs,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.resource().GetGPUVirtualAddress(),
            };
            list.BuildRaytracingAccelerationStructure(&desc, None);
            list.Close()?;
            queue.ExecuteCommandLists(&[Some(list.cast()?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            let event = CreateEventW(None, false, false, None)?;
            queue.Signal(&fence, 1)?;
            fence.SetEventOnCompletion(1, event)?;
            WaitForSingleObject(event, 10_000);
            let _ = windows::Win32::Foundation::CloseHandle(event);
            Ok(fence.GetCompletedValue() >= 1)
        })()
    };
    if !matches!(built, Ok(true)) {
        tracing::warn!(error = ?built.err(), "host ray tracing: the empty top level could not be built");
        return None;
    }
    Some(structure)
}

// ---- the answers (`mudskipper_hle::rt_hooks::Answer`) ----

/// The title's `GetRaytracingAccelerationStructurePrebuildInfo`.
type PrebuildFn = extern "system" fn(usize, *const u8, *const u8, *mut u8);
/// The title's `BuildRaytracingAccelerationStructureBatched2X`.
type BuildFn = extern "system" fn(usize, usize, u32, *const u8);
/// The title's `RehydrateRaytracingAccelerationStructureBatched2X`.
type RehydrateFn = extern "system" fn(usize, usize, u32, *const u8, *const u64) -> i32;
/// The title's `CopyRaytracingAccelerationStructure`.
type CopyFn = extern "system" fn(usize, usize, u64, u64, u32);

/// In place of the builder's prebuild: the host's sizes for the inputs (the
/// result on 256, 256 bytes of scratch and of update scratch: the builds
/// use their own). Inputs the host would not build, and every call before
/// the builder is ready, go to the title's own builder.
// Title code calls this in place of the builder's prebuild, passing pointers
// the real API would trust (as `gameinput`'s hooks; for CI's clippy,
// 2026-12-06).
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn prebuild(this: usize, inputs: *const u8, stream: *const u8, info: *mut u8, dll: PrebuildFn) {
    let Some(b) = ready().filter(|_| !inputs.is_null() && !info.is_null()) else {
        return dll(this, inputs, stream, info);
    };
    match b.sizes(inputs as u64) {
        Ok(sizes) => {
            let told = [sizes.ResultDataMaxSizeInBytes.next_multiple_of(256), 256, 256];
            // SAFETY: the title passes 24 writable bytes.
            unsafe { std::ptr::copy_nonoverlapping(told.as_ptr().cast::<u8>(), info, 24) };
        }
        Err(_) => dll(this, inputs, stream, info),
    }
}

/// The title's list, as the builds record on it: `f` runs with the host list
/// behind it, our pipeline and root signature replaced before its next
/// dispatch.
fn on_list(list: usize, f: impl FnOnce(&dyn Rec)) {
    let Some(this) = crate::list::thin::for_external(list as crate::object::This) else { return };
    crate::list::with_state(this, |host, state| {
        let Some(rec) = TitleRec::new(host) else { return };
        let timed = host.own_begin("host ray tracing: structure builds");
        f(&rec);
        host.cost_end(timed);
        state.external_compute();
    });
}

/// In place of the builder's batched build: `count` descriptions of 80
/// bytes.
pub fn build(this: usize, list: usize, count: u32, descs: *const u8, dll: BuildFn) {
    let Some(b) = ready() else { return dll(this, list, count, descs) };
    let at = descs as u64;
    let asks: Vec<Ask> = (0..u64::from(count.min(1 << 16)))
        .filter_map(|i| {
            let d = at + i * inputs::BATCHED_BYTES;
            Some(Ask {
                dest: inputs::read::<u64>(d)?,
                inputs: d + 8,
                source: inputs::read::<u64>(d + 32)?,
                posts: (inputs::read::<u32>(d + inputs::POSTBUILD_COUNT_AT)?, inputs::read::<u64>(d + inputs::POSTBUILD_AT)?),
            })
        })
        .collect();
    on_list(list, |rec| b.record(rec, &asks, false));
    tick(b);
}

/// In place of the builder's batched rehydrate: each of `count` build
/// descriptions (48 bytes) built in full from its inputs. S_OK.
pub fn rehydrate(this: usize, list: usize, count: u32, descs: *const u8, cpu: *const u64, dll: RehydrateFn) -> i32 {
    let Some(b) = ready() else { return dll(this, list, count, descs, cpu) };
    let at = descs as u64;
    let asks: Vec<Ask> = (0..u64::from(count.min(1 << 16)))
        .filter_map(|i| {
            let d = at + i * inputs::BUILD_BYTES;
            Some(Ask { dest: inputs::read::<u64>(d)?, inputs: d + 8, source: 0, posts: (0, 0) })
        })
        .collect();
    on_list(list, |rec| b.record(rec, &asks, true));
    tick(b);
    0
}

/// In place of the builder's copy.
pub fn copy(this: usize, list: usize, dest: u64, source: u64, mode: u32, dll: CopyFn) {
    let Some(b) = ready() else { return dll(this, list, dest, source, mode) };
    on_list(list, |rec| b.copy(rec, dest, source, mode));
    tick(b);
}

/// The CPU addresses reserved over blocks' card ranges: block address to
/// the reservation's base (0 where there was none to make) and bytes.
static RESERVED: Mutex<BTreeMap<u64, (usize, u64)>> = Mutex::new(BTreeMap::new());
/// Pages of those the title touched on the CPU, committed by [`touched`].
static TOUCHED: AtomicU64 = AtomicU64::new(0);

/// Reserves the CPU addresses `[at, at + len)` so no title memory is handed
/// out there: `Some(base)` (0 for a range past the user addresses, where
/// none can be), `None` where another allocation holds some of them.
fn reserve_cpu(at: u64, len: u64) -> Option<usize> {
    use windows_sys::Win32::System::Memory::{MEM_RESERVE, PAGE_NOACCESS, VirtualAlloc};
    if at.saturating_add(len) > 0x7FFF_FFFE_FFFF {
        return Some(0);
    }
    install_touched();
    // SAFETY: a reservation of addresses nothing else holds, or a failure.
    let base = unsafe { VirtualAlloc(at as *const _, len as usize, MEM_RESERVE, PAGE_NOACCESS) };
    (!base.is_null()).then_some(base as usize)
}

/// Installs [`touched`] once.
fn install_touched() {
    use windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler;
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: a handler that reads the record it is given and commits pages
    // of reservations of ours.
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(touched));
    });
}

/// An access by the CPU of a page of a block's reserved CPU range (which
/// only keeps title memory out of it): the page is committed and the access
/// made again, so the title does not fault where larp's would not (larp
/// reserves nothing). Counted for the recorder; anything else is passed on.
/// What the title writes there is its own: the structure is the card's.
unsafe extern "system" fn touched(info: *mut windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH};
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, PAGE_READWRITE, VirtualAlloc};
    // SAFETY: the system passes the exception being dispatched.
    let r = unsafe { &*(*info).ExceptionRecord };
    if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS || r.NumberParameters < 2 || r.ExceptionInformation[0] > 1 {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let page = (r.ExceptionInformation[1] & !0xFFF) as u64;
    // (Nothing of ours touches the range while it holds the lock; another
    // thread may hold it for a moment.)
    let mut ours = None;
    for _ in 0..10_000 {
        if let Ok(reserved) = RESERVED.try_lock() {
            ours = Some(
                reserved
                    .range(..=page)
                    .next_back()
                    .is_some_and(|(&at, &(base, len))| base != 0 && page < at + len),
            );
            break;
        }
        std::hint::spin_loop();
    }
    if ours != Some(true) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: a page of a reservation of ours.
    if unsafe { VirtualAlloc(page as *const _, 0x1000, MEM_COMMIT, PAGE_READWRITE) }.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    TOUCHED.fetch_add(1, Relaxed);
    EXCEPTION_CONTINUE_EXECUTION
}

fn unreserve_cpu(base: usize) {
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
    if base != 0 {
        // SAFETY: a reservation of ours.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }
}

/// In place of `xmem_alloc_wc_256_or_break(size)`: a block of ours whose
/// card address is its name, its CPU addresses reserved. The title's own
/// function makes it before the builder is ready, or where no block could
/// be made.
pub fn block(size: u64, title: &dyn Fn(u64) -> u64) -> u64 {
    if ready().is_none() {
        return title(size);
    }
    let mut aside = Vec::new();
    let mut made = None;
    for _ in 0..16 {
        let Some((gpu, block)) = sparse::register(size) else { break };
        match reserve_cpu(gpu, block.width()) {
            Some(base) => {
                RESERVED.lock().unwrap_or_else(|e| e.into_inner()).insert(gpu, (base, block.width()));
                made = Some(gpu);
                break;
            }
            None => aside.push(gpu),
        }
    }
    for gpu in aside {
        sparse::free(gpu);
    }
    match made {
        Some(gpu) => gpu,
        None => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(size, "host ray tracing: no block of structure memory could be made; the title's function makes it (said once)"));
            title(size)
        }
    }
}

/// In place of `xmem_free_bvh(at)`: the structures named in what is given
/// back end. A block of ours goes (once lists holding it have run) and the
/// title's function does not run; anything else is the title's.
pub fn freed(at: u64, _block_len: u64) -> bool {
    let Some(b) = ready().filter(|_| at != 0) else { return true };
    // The arena first, with no lock of ours held: it takes the title's.
    let arena = ARENA.get().map_or(0, |a| if (a.in_arena)(at) { (a.handed_out)(at) } else { 0 });
    if arena != 0 {
        b.store().end(at, arena);
        return true;
    }
    match sparse::block_at(at).filter(|(block, off)| *off == 0 && block.gpu() == at) {
        Some((block, _)) => {
            b.store().end(at, block.width());
            sparse::free(at);
            if let Some((base, _)) = RESERVED.lock().unwrap_or_else(|e| e.into_inner()).remove(&at) {
                unreserve_cpu(base);
            }
            false
        }
        None => {
            b.store().end(at, 1);
            true
        }
    }
}

// ---- the hooks elsewhere ----

/// The title freed or unmapped `[at, at + len)` of its memory: prebuilt
/// structures named there end. One atomic with host ray tracing off.
pub(crate) fn released(at: u64, len: u64) {
    if !taken() {
        return;
    }
    if let Some(b) = ready() {
        b.store().end(at, len);
    }
}

/// At submission, ahead of the lists: the structure memory's mappings sent
/// to `queue` (`super::sparse::send`). One atomic with host ray tracing off.
///
/// The lists of a submission that go to the compute queue
/// (`MUD_COMPUTE_QUEUE`, `crate::host::cq::execute`) are ordered behind
/// these mappings too: each stretch of them waits for a fence the drawing
/// queue signals after them. An unmapping comes only after a chunk's last
/// user (a list holding a span until it is reset) is gone and two seconds
/// idle.
pub(crate) fn sent(queue: &ID3D12CommandQueue) {
    if taken() {
        sparse::send(queue);
    }
}

/// The title's list copies `len` bytes from `from` to `to`: where each 8
/// bytes of `from` is a compacted size promised (written once the list that
/// built it has run), `to` gets the same once this list has run, and the
/// copy is not made. Whether it was so. One atomic with host ray tracing
/// off.
pub(crate) fn size_copied(list: &crate::host::HostList, to: u64, from: u64, len: usize) -> bool {
    // (`is_multiple_of`, as CI's clippy asks, 2026-12-06.)
    if !taken() || len == 0 || !len.is_multiple_of(8) || len > 4096 {
        return false;
    }
    let Some(b) = ready() else { return false };
    let slots: Option<Vec<Arc<SizeSlot>>> = {
        let s = b.store();
        (0..len as u64 / 8).map(|i| s.sizes.get(&(from + 8 * i)).cloned()).collect()
    };
    let Some(slots) = slots else { return false };
    for (i, slot) in slots.into_iter().enumerate() {
        list.defer_write((to + 8 * i as u64) as *mut u8, crate::queue::Written::Mapped(slot.cpu() as usize), 8);
        list.defer_host(move || {
            let _ = &slot;
        });
    }
    true
}

/// A top level as a structure view's root SRV binds it ([`bind`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Bound {
    /// Its card address.
    pub(crate) gpu: u64,
    /// Its instance array's card address: the pool's start for the empty top
    /// level or one without an array (a top level with no instances has no
    /// hit to read one for); 0 without the pool.
    pub(crate) array: u64,
    /// Whether it is a host top level (else the empty one).
    pub(crate) host: bool,
}

/// The top level the title names `name` for a structure view's root SRV,
/// with its instance array, held by `list` (with the bottom levels and
/// copies of positions it can name) until it is reset; the empty top level
/// for a name with no host top level. `None` with the builds not answering.
pub(crate) fn bind(list: &crate::host::HostList, name: u64) -> Option<Bound> {
    let b = ready()?;
    Some(b.bound(name, |s| {
        list.defer_host(move || {
            let _ = &s;
        });
    }))
}

impl Builder {
    /// [`bind`] for a builder: `hold` keeps the host top level found.
    pub(crate) fn bound(&self, name: u64, hold: impl FnOnce(Arc<Structure>)) -> Bound {
        let pool = positions_pool().unwrap_or(0);
        match self.structure(name).filter(|s| s.top) {
            Some(s) => {
                let bound = Bound { gpu: s.gpu(), array: s.array.as_ref().map_or(pool, |a| a.gpu()), host: true };
                hold(s);
                bound
            }
            None => Bound { gpu: self.empty_gpu(), array: pool, host: false },
        }
    }

    /// [`shown`] for a builder.
    pub(crate) fn shown(&self, name: u64) -> (u64, Option<Arc<Structure>>) {
        match self.structure(name).filter(|s| s.top && s.ran.load(Acquire)) {
            Some(s) => (s.gpu(), Some(s)),
            None => (self.empty_gpu(), None),
        }
    }
}

/// What a view heap slot holding a structure view of `name` shows: the
/// host top level there once the list that first built it has run (a list
/// sent before then may read the slot), else the empty top level; with the
/// structure, which whoever shows it holds. `None` with the builds not
/// answering.
pub(crate) fn shown(name: u64) -> Option<(u64, Option<Arc<Structure>>)> {
    Some(ready()?.shown(name))
}

/// The empty top level's card address.
pub(crate) fn empty_gpu() -> Option<u64> {
    ready().map(Builder::empty_gpu)
}

#[cfg(test)]
pub(crate) mod tests;
