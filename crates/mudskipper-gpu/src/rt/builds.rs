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
            } else {
                say_started();
            }
            made
        })
        .as_ref()
}

/// The one line that says host ray tracing has started (the builder is set
/// up, at the title's first builder call) and with what: the switches of
/// the hang hunt and the view heap's layout the replacements read.
fn say_started() {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    let limit = mudskipper_shader::emit::view_heap_limit();
    let twins = mudskipper_shader::emit::raw_views();
    let variant = super::replace::variant();
    let build = variant.map_or("larp's (1,000,000 views)", |v| v.folder());
    let fits = match variant {
        Some(v) if v.wide() => twins == 1 << 21,
        _ => limit == 999_999,
    };
    tracing::warn!(
        replacements = build,
        layout_fits = fits,
        "host ray tracing: the replacements' build is {build}; {}",
        if fits {
            "it reads the view heaps as they are laid out"
        } else if variant.is_some_and(|v| v.wide()) {
            "the view heaps have no raw twins, so the replaced programs are skipped (MUD_RT_REPLACE_WIDE)"
        } else {
            "the view heaps have another layout: every raw twin and every slot from 999,999 reads as the null slot 999,999 \
             (zeros) in the replaced programs (MUD_RT_REPLACE_WIDE=1 is the build for raw twins)"
        }
    );
    tracing::warn!(
        ranges = ranges_on(),
        bind_ran = bind_ran_on(),
        bind_empty = bind_empty_on(),
        heap_1m = crate::rt::portable_heap(),
        null_slot = limit,
        raw_twins_at = twins,
        replace_skip = %var("MUD_RT_REPLACE_SKIP"),
        structure_mark = %var("MUD_RT_STRUCTURE_MARK"),
        "HOST RAY TRACING STARTED (MUD_RT_HOST=1): the title's structures are built through DXR from here on; \
         MUD_RT_RANGES {}, MUD_RT_BIND_RAN {}, MUD_RT_BIND_EMPTY {}, view heap null slot {limit} ({}), raw twins {}",
        if ranges_on() { "on" } else { "off" },
        if bind_ran_on() { "on" } else { "off" },
        if bind_empty_on() { "on (every structure view binds the empty top level: a split test)" } else { "off" },
        if limit == 999_999 { "the replacements' own layout" } else { "not the 1,000,000-view layout the replacements were made for" },
        if twins == 0 { "off".to_owned() } else { format!("from slot {twins}") },
    );
}

// ---- the hang hunt's switches (2026-12-09) ----

/// A switch read once.
fn switch_once(cell: &'static OnceLock<bool>, name: &str) -> bool {
    *cell.get_or_init(|| crate::switch::on(name))
}

/// `MUD_RT_RANGES=1`: a build or copy is refused (counted) where the bytes
/// it writes are more than the range the title's arena handed out at its
/// destination, or where that destination is at no range it handed out, and
/// a compacting copy is refused while its compacted size is not written
/// (larp's `placed`, `range_at`). Off: as before, only the block's width
/// bounds them.
pub(crate) fn ranges_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    switch_once(&ON, "MUD_RT_RANGES")
}

/// `MUD_RT_BIND_RAN=1`: a structure view's root SRV binds the host top level
/// only once the list that first built it there has run, or when the list
/// binding it is the one that recorded that build; else the empty one.
pub(crate) fn bind_ran_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    switch_once(&ON, "MUD_RT_BIND_RAN")
}

/// `MUD_RT_BIND_EMPTY=1` (a split test): every structure view, root SRV or
/// view heap slot, shows the empty top level; nothing the builds made is
/// traced. A hang that stays is the programs' or their bindings'; one that
/// goes is the structures'.
pub(crate) fn bind_empty_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    switch_once(&ON, "MUD_RT_BIND_EMPTY")
}

/// What `MUD_RT_RANGES` knows of a destination: asked of the title's arena
/// at the hook, before any lock of ours is taken ([`Room::at`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Room {
    /// The switch is on.
    on: bool,
    /// For a destination in the title's arena, the size of the range it
    /// handed out there (0: none); `None` outside the arena.
    range: Option<u64>,
}

impl Room {
    /// The room at `dest`. The arena takes a lock of the title's: called
    /// with no lock of ours held, as [`freed`] does.
    fn at(dest: u64) -> Room {
        room_of(dest, ranges_on(), ARENA.get())
    }

    /// Whether `need` bytes may be written at the destination.
    fn check(self, need: u64) -> Result<(), Refusal> {
        match self.range.filter(|_| self.on) {
            None => Ok(()),
            Some(0) => Err(Refusal::Unplaced),
            Some(range) if need > range => Err(Refusal::Range),
            Some(_) => Ok(()),
        }
    }
}

/// [`Room::at`] with the switch `on` and the title's arena `arena`.
fn room_of(dest: u64, on: bool, arena: Option<&Arena>) -> Room {
    let range = arena.filter(|_| on && dest != 0).and_then(|a| (a.in_arena)(dest).then(|| (a.handed_out)(dest)));
    Room { on, range }
}

/// Says the first few refusals of [`Room::check`] with their sizes.
fn room_refused(why: Refusal, dest: u64, need: u64, room: Room, what: &str) -> Refusal {
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Relaxed) < 16 {
        tracing::warn!(
            at = format_args!("{dest:#x}"),
            need,
            range = room.range.unwrap_or(0),
            what,
            why = why.name(),
            "host ray tracing (MUD_RT_RANGES): a structure is refused, it would write past the range the title's arena \
             handed out (the first 16 are said)"
        );
    }
    why
}

/// The bytes a copy writes at its destination: a compacting copy (`compact`)
/// the compacted size the card wrote (`written`, 0 until the build's list
/// has run), else the source's `full` bytes; refused where [`Room::check`]
/// refuses it, and with the switch on, a compacting copy whose size is not
/// written yet (the title sized its range from a size read before ours).
fn copy_need(compact: bool, written: u64, full: u64, room: Room) -> Result<u64, Refusal> {
    if room.on && compact && written == 0 {
        return Err(Refusal::Unsized);
    }
    let need = if compact && written != 0 { written } else { full };
    room.check(need)?;
    Ok(need)
}

/// Top levels recorded on a host list that has not been reset since, by
/// (list, name), and how many such records (`MUD_RT_BIND_RAN`): a bind on
/// that list after them binds what they build.
static ON_LIST: Mutex<BTreeMap<(usize, u64), u32>> = Mutex::new(BTreeMap::new());

/// One record in [`ON_LIST`], held by the list it was made on until that is
/// reset.
struct OnList(usize, u64);

impl OnList {
    fn new(key: usize, name: u64) -> OnList {
        *ON_LIST.lock().unwrap_or_else(|e| e.into_inner()).entry((key, name)).or_insert(0) += 1;
        OnList(key, name)
    }
}

impl Drop for OnList {
    fn drop(&mut self) {
        let mut on = ON_LIST.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = on.get_mut(&(self.0, self.1)) {
            *n -= 1;
            if *n == 0 {
                on.remove(&(self.0, self.1));
            }
        }
    }
}

/// Whether the list `key` recorded a build of the top level `name` and has
/// not been reset since.
fn built_on(key: usize, name: u64) -> bool {
    key != 0 && ON_LIST.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&(key, name))
}

/// Notes that `rec`'s list builds the top level `name` (with
/// `MUD_RT_BIND_RAN` on; nothing otherwise).
fn note_on_list(rec: &dyn Rec, name: u64) {
    let key = rec.key();
    if key != 0 && bind_ran_on() {
        rec.hold(Box::new(OnList::new(key, name)));
    }
}

/// What a bind of a structure view does with the switches
/// ([`Builder::bound_by`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct BindRule {
    /// `MUD_RT_BIND_EMPTY`.
    pub(crate) empty: bool,
    /// `MUD_RT_BIND_RAN`.
    pub(crate) ran: bool,
}

impl BindRule {
    fn now() -> BindRule {
        BindRule { empty: bind_empty_on(), ran: bind_ran_on() }
    }
}

/// Why binds gave the empty top level, since the last recorder line: no
/// host top level of that name, its build not run yet (`MUD_RT_BIND_RAN`),
/// every bind (`MUD_RT_BIND_EMPTY`).
static EMPTY_WHY: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// [`EMPTY_WHY`]'s counts, taken.
pub(crate) fn empty_why() -> [u64; 3] {
    EMPTY_WHY.each_ref().map(|a| a.swap(0, Relaxed))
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
    /// What an update of it must match ([`shape_of`], `MUD_RT_UPDATE_CHECK`,
    /// 2026-12-13): its level, instance or geometry count and each
    /// geometry's kind, flags, formats, counts and whether it has a
    /// transform, as it was built (a copy's is its source's).
    shape: u64,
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
    held: Vec<Arc<Structure>>,
}

/// The structures alive and the compacted sizes the title was promised.
#[derive(Default)]
struct Store {
    map: BTreeMap<u64, Arc<Structure>>,
    /// Bumped when a bottom level comes or goes: the table is made again.
    generation: u64,
    table: Option<(u64, bool, Arc<Table>)>,
    /// The title addresses post-build information is written to, and the
    /// slot the card writes it into.
    sizes: BTreeMap<u64, Arc<SizeSlot>>,
    /// The top levels' instance arrays by name, from the first build there
    /// until the memory is given back.
    arrays: BTreeMap<u64, Arc<Range>>,
    /// When each structure named here was last made or changed
    /// ([`crate::host::now_ms`]): those that stand still may be moved
    /// (`MUD_RT_SLAB_MOVE`, [`Builder::moves`]).
    made_at: BTreeMap<u64, u64>,
    /// The top levels of `map` again, kept by [`Store::insert`] and
    /// [`Store::remove`], for readers that take no lock of the store
    /// ([`Builder::shown`], `MUD_RT_TOPS_MAP`): the builder's own handle.
    tops: Tops,
}

/// The top levels alive by name, read without the store's lock.
type Tops = Arc<std::sync::RwLock<std::collections::HashMap<u64, Arc<Structure>>>>;

/// Promised sizes kept at most (the title reuses a few addresses).
const SIZES_MOST: usize = 4096;

impl Store {
    fn insert(&mut self, s: Arc<Structure>) {
        let top = s.top;
        let name = s.name;
        self.made_at.insert(name, crate::host::now_ms());
        if top {
            self.tops.write().unwrap_or_else(|e| e.into_inner()).insert(name, s.clone());
        }
        // (`MUD_RT_STRUCT_USAGE`: the memory of the one there before, unless
        // the new one keeps it, noted as gone from the store: `held`.)
        let kept = usage_on().then(|| s.mem.clone());
        let old = self.map.insert(name, s);
        if let (Some(kept), Some(o)) = (&kept, &old)
            && !Arc::ptr_eq(kept, &o.mem)
        {
            held::ended(&o.mem);
        }
        if !top && old.as_ref().is_some_and(|o| o.top) {
            self.tops.write().unwrap_or_else(|e| e.into_inner()).remove(&name);
        }
        if !top || old.is_some_and(|o| !o.top) {
            self.generation += 1;
        }
    }

    fn remove(&mut self, name: u64) {
        self.made_at.remove(&name);
        if let Some(old) = self.map.remove(&name) {
            held::ended(&old.mem);
            if old.top {
                self.tops.write().unwrap_or_else(|e| e.into_inner()).remove(&name);
            } else {
                self.generation += 1;
            }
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
        let hide = hide_updated();
        if let Some((g, h, t)) = &self.table
            && *g == self.generation
            && *h == hide
        {
            return t.clone();
        }
        let held: Vec<Arc<Structure>> = self.map.values().filter(|s| !s.top).cloned().collect();
        let mut bytes = Vec::with_capacity(held.len() * 16 + 16);
        let mut copies = Vec::with_capacity(held.len() * 4 + 16);
        let updated = if hide { recently_updated() } else { Default::default() };
        for s in &held {
            bytes.extend(s.name.to_le_bytes());
            // (`MUD_RT_HIDE_UPDATED`: a bottom level updated lately is named
            // by no structure, an instance of it inactive.)
            let gpu = if updated.contains(&s.name) { 0 } else { s.gpu() };
            bytes.extend(gpu.to_le_bytes());
            copies.extend(s.positions.as_ref().map_or(NONE, |r| r.offset() as u32).to_le_bytes());
        }
        let entries = held.len() as u32;
        bytes.resize(bytes.len().max(16), 0);
        copies.resize(copies.len().max(16), 0);
        let t = Arc::new(Table { bytes, copies, entries, held });
        self.table = Some((self.generation, hide, t.clone()));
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
    let (alive, alive_bytes, alive_kinds) = {
        let s = b.store.lock().unwrap_or_else(|e| e.into_inner());
        let mut kinds = BTreeMap::new();
        for s in s.map.values() {
            let k: &mut (u64, u64) = kinds.entry(kind_key(s.top, s.flags)).or_default();
            k.0 += 1;
            k.1 += s.mem.len();
        }
        (s.map.len(), s.map.values().map(|s| s.mem.len()).sum::<u64>(), kinds)
    };
    let built_kinds = std::mem::take(&mut *BUILT_KINDS.lock().unwrap_or_else(|e| e.into_inner()));
    work::trim();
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
        ) + &if copy_one() {
            format!(
                ", in one dispatch {} (one a geometry {}) since the start (MUD_RT_COPY_ONE)",
                COPY_ONE[0].load(Relaxed),
                COPY_ONE[1].load(Relaxed)
            )
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    let touched = TOUCHED.load(Relaxed);
    let touched = if touched > 0 { format!("; title CPU touches of structure memory {touched} pages") } else { String::new() };
    let text = format!(
        "host built: bottoms {} (+{} updated), tops {} (+{} updated), rehydrated {}, copies {} cloned {} compacted, {:.1} MB; \
         refused {} [{}], instances masked {}; {slots} size slots; alive {alive} ({:.1} MB), work {work_buffers} buffers ({:.1} MB), \
         structure memory {:.1} MB{positions}{touched}; {}",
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
        kinds_text(&built_kinds, &alive_kinds),
    );
    let streamed = if in_stream_on() {
        format!(
            "; builder calls recorded in the stream {}, at the call {} (MUD_RT_BUILDS_IN_STREAM; {:.1} KB of descriptions kept)",
            STREAMED[0].swap(0, Relaxed),
            STREAMED[1].swap(0, Relaxed),
            STREAMED[2].swap(0, Relaxed) as f64 / 1024.0
        )
    } else {
        String::new()
    };
    top_log_flush();
    work::release_due();
    let usage = if usage_on() { usage_text(b, mb) } else { String::new() } + &work::after_run_text();
    let text = format!("{text}{}{}{usage}", contributions_text(), churn_text());
    let text = format!("{text}{}{}", recheck_text(), update_check_text());
    let text = format!("{text}{streamed}{}{}{}{}{}{}", census_text(), inputs::geometry_kinds_text(), moves_text(), card_ms(), super::spent::text(), memory_text());
    if recording {
        crate::overlay::recording_line(&format!("RT {text}"));
    }
    tracing::info!("{text}");
}

/// Builds and updates since the last line by level and flags ([`kind_key`]).
static BUILT_KINDS: Mutex<BTreeMap<u32, u64>> = Mutex::new(BTreeMap::new());

/// The card addresses `ranges` (address, bytes) cover, as one span, for an
/// event of the loss report (`crate::host::loss::rt_event`).
pub(super) fn event_span(ranges: impl Iterator<Item = (u64, u64)>) -> String {
    let (mut lo, mut hi, mut n) = (u64::MAX, 0u64, 0usize);
    for (at, len) in ranges {
        lo = lo.min(at);
        hi = hi.max(at.saturating_add(len));
        n += 1;
    }
    if n == 0 { "nothing".to_owned() } else { format!("{lo:#x}..{hi:#x} ({n} ranges)") }
}

/// A level and its build flags as one key: the flags (`D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS`
/// but the update's), a top level's with 1 << 8.
fn kind_key(top: bool, flags: u32) -> u32 {
    u32::from(top) << 8 | flags & 0x3F & !inputs::PERFORM_UPDATE
}

/// The line's words for the builds since it by level and flags, and the
/// structures alive so (how many, bytes), for what trace speed and memory
/// the flags ask (0x1 updates allowed, 0x2 compaction, 0x4 fast trace, 0x8
/// fast build, 0x10 least memory).
fn kinds_text(built: &BTreeMap<u32, u64>, alive: &BTreeMap<u32, (u64, u64)>) -> String {
    let name = |k: u32| format!("{} {:#x}", if k >> 8 != 0 { "top" } else { "bottom" }, k & 0xFF);
    let built: Vec<String> = built.iter().map(|(&k, n)| format!("{} {n}", name(k))).collect();
    let alive: Vec<String> =
        alive.iter().map(|(&k, &(n, bytes))| format!("{} {n} ({:.1} MB)", name(k), bytes as f64 / (1 << 20) as f64)).collect();
    format!("by level and flags: built [{}], alive [{}]", built.join(", "), alive.join(", "))
}

/// The builds' card time a frame by kind (`work::timed`), while the card's
/// costs are measured (`MUD_SHADER_COSTS`, the F1 card-cost panel, a
/// measured recording); empty otherwise.
fn card_ms() -> String {
    let Some(shown) = crate::host::costs::shown() else { return String::new() };
    let of = |what: &str| shown.ours.iter().find(|o| o.0 == what).map_or((0.0, 0.0), |o| (o.1, o.2));
    let parts: Vec<String> = work::timed::ALL
        .iter()
        .filter_map(|&what| {
            let (ms, n) = of(what);
            (n > 0.0).then(|| format!("{} {ms:.2} ({n:.1})", what.trim_start_matches("host ray tracing: ")))
        })
        .collect();
    let all: f64 = work::timed::ALL.iter().map(|&w| of(w).0).sum();
    format!("; card a frame {all:.2} ms [{}]", parts.join(", "))
}

/// Where the structure memory is (`super::sparse::totals`): the heaps and
/// what of them is given out, the title's blocks' mapped chunks, the
/// prebuilt structures' slabs, the positions' pool, the builds' whole
/// buffers (work: scratch, decoded inputs, rewritten instances).
fn memory_text() -> String {
    let t = sparse::totals();
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let c = |class: Class| t.classes[class as usize];
    let [pool_size, pool_used, pool_most] = t.pool;
    let [leases, leased, slabs, slab_bytes] = t.slabs;
    let [quarter, half, three, more] = t.slab_fill;
    let blocks = c(Class::Structures);
    let work = c(Class::Work);
    format!(
        "; memory: heaps {:.1} MB (given {:.1}), title blocks {} ({:.1} MB reserved, {} chunks mapped, {:.1} MB held), \
         prebuilt {leases} in {slabs} slabs ({:.1} of {:.1} MB; shared ones by fill: under a quarter {quarter}, a half {half}, \
         three quarters {three}, more {more}), positions pool {:.1} of {:.1} MB (most {:.1}), work \
         {} buffers {:.1} MB (most {:.1}){}",
        mb(t.heaps),
        mb(t.heaps_given),
        blocks.reserved_buffers,
        mb(blocks.reserved_bytes),
        blocks.mapped_chunks,
        mb(blocks.held),
        mb(leased),
        mb(slab_bytes),
        mb(pool_used),
        mb(pool_size),
        mb(pool_most),
        work.whole_buffers,
        mb(work.whole_bytes),
        mb(work.whole_most),
        reuse_text(),
    )
}

/// `MUD_RT_WORK_REUSE`'s words for the memory part of the builds' line:
/// work buffers taken again on their list since the start and the MB the
/// pool would have made for them (empty with it off).
fn reuse_text() -> String {
    if !work::reuse_on() || work::chunks_on() {
        return String::new();
    }
    let (n, bytes) = work::reused();
    format!(", reused on their list (MUD_RT_WORK_REUSE) {n} so far, {:.1} MB not made", bytes as f64 / (1 << 20) as f64)
}

// ---- the builder ----

/// What the builds record with: the device's DXR interface, the three
/// passes, the empty top level and the structures alive.
pub(crate) struct Builder {
    device: ID3D12Device5,
    plain: ID3D12Device,
    passes: Passes,
    empty: Empty,
    store: Mutex<Store>,
    /// The store's top levels, read without its lock ([`Store::tops`]).
    tops: Tops,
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
    /// The title's range at `dest` (`MUD_RT_RANGES`), asked at the hook.
    room: Room,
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
    /// The title asked an update (flag 0x20), built or not as one
    /// ([`no_refit`]).
    asked_update: bool,
    /// Built with compaction allowed by us, to be compacted on the host
    /// once its compacted size is known ([`host_compact_on`]).
    host_compact: bool,
    /// What an update of it must match ([`shape_of`]; 2026-12-13).
    shape: u64,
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
        let tops = Tops::default();
        let store = Store { tops: tops.clone(), ..Store::default() };
        Some(Builder { device: device5, plain: device.clone(), passes, empty, store: Mutex::new(store), tops })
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
        // (Sized with the flags it is built with: with `MUD_RT_HOST_COMPACT`
        // a bottom level asked with no flags is built with compaction allowed
        // ([`host_compacts`]), which a driver may size larger; sized without
        // it, the title's range could be too small for the build, refused
        // as `Refusal::Range`. 2026-12-13: before, only the test was made to
        // size it so.)
        // (2026-12-14: with `MUD_AB` naming `MUD_RT_FAST_TRACE`, or
        // `MUD_RT_COMPACT_LONG`, the largest of the ways it may be built,
        // `options::size_flags`; otherwise the one way, as before.)
        let ways = options::size_flags(
            options::fast_trace_changes(),
            !h.top && options::compact_long_may(),
            |all| traced_flags_as(h.flags, if all { true } else { fast_trace_env().applies(h.top) }),
            |flags| host_compacts(h.top, flags),
        );
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        for flags in ways {
            let host = inputs::host_inputs(h.top, flags, h.count, &geometries, 0);
            let mut way = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
            // SAFETY: the inputs and the descriptions they point at live through the call.
            unsafe { self.device.GetRaytracingAccelerationStructurePrebuildInfo(&host, &mut way) };
            info.ResultDataMaxSizeInBytes = info.ResultDataMaxSizeInBytes.max(way.ResultDataMaxSizeInBytes);
            info.ScratchDataSizeInBytes = info.ScratchDataSizeInBytes.max(way.ScratchDataSizeInBytes);
            info.UpdateScratchDataSizeInBytes = info.UpdateScratchDataSizeInBytes.max(way.UpdateScratchDataSizeInBytes);
        }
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
        use super::spent::{Part, time};
        let reading = time(Part::Inputs);
        let h: Header = inputs::header(ask.inputs)?;
        let mut flags = traced_flags(h.top, h.flags);
        if rehydrate {
            flags &= !inputs::PERFORM_UPDATE;
        }
        // (`MUD_RT_HOST_COMPACT`: a bottom level the title builds once, with
        // neither updates nor compaction allowed, is built with compaction
        // allowed, to be compacted on the host.)
        // (`MUD_RT_COMPACT_LONG`, 2026-12-14: not for a level built again
        // where one stood less than `MOVE_STILL_MS`, `options::long_lived`.)
        let host_compact = host_compacts(h.top, flags)
            && (!options::compact_long() || {
                let last = self.store().made_at.get(&ask.dest).copied();
                let long = options::long_lived(last, crate::host::now_ms(), MOVE_STILL_MS);
                if !long {
                    options::SHORT_LIVED.fetch_add(1, Relaxed);
                }
                long
            });
        if host_compact {
            flags |= inputs::ALLOW_COMPACTION;
        }
        let update = flags & inputs::PERFORM_UPDATE != 0;
        // (`MUD_RT_UPDATE_CHECK`, 2026-12-13: an update with no structure to
        // update is a full build, not refused; whether one there matches is
        // told below, once the geometries are read.)
        let checked = update_check();
        let mut from = if update {
            let source = if ask.source == 0 { ask.dest } else { ask.source };
            match self.structure(source) {
                Some(s) if s.top == h.top && s.flags & inputs::ALLOW_UPDATE != 0 => Some(s),
                _ if checked => None,
                _ => return Err(Refusal::NoSource),
            }
        } else {
            None
        };
        // (2026-12-14, `MUD_AB` naming `MUD_RT_FAST_TRACE`: an update keeps
        // the build speed its source was built with, in either phase.)
        if options::fast_trace_changes()
            && let Some(source) = &from
        {
            flags = options::update_flags(flags, source.flags);
        }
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
            // (`MUD_RT_STRUCT_USAGE`: the title memory a rehydrated level is
            // made from, kept with a hash, to tell later whether it could be
            // made again from it.)
            let mut via = Noted { via: Via(rec), ranges: Vec::new(), on: rehydrate && usage_on() };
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
            if via.on {
                note_recipe(ask.dest, via.ranges);
            }
        }
        // (`MUD_RT_UPDATE_CHECK`, 2026-12-13; ported from vodka's
        // `update_compatible` and `geom_signature`, crates/larp-gpu/src/rt.rs,
        // larp #5464, GPL-3.0: D3D12 asks an update to have its source's
        // level and build flags, updates allowed, and the same instance count
        // or geometries of the same kinds, flags, formats, counts and
        // transforms; one that has not leaves a structure the card may walk
        // wrong. Such an update, and one with no source, is built in full.)
        let shape = shape_of(h.top, h.count, &geometries, transforms.iter().map(|t| t.0));
        if update && checked {
            let fits = from.as_ref().is_some_and(|s| update_fits(s.top, s.flags, s.shape, h.top, flags, shape));
            if !fits {
                UPDATE_CHECKED[usize::from(from.is_some())].fetch_add(1, Relaxed);
                from = None;
                flags &= !inputs::PERFORM_UPDATE;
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
        drop(reading);
        let host = inputs::host_inputs(h.top, flags & !inputs::PERFORM_UPDATE, h.count, &sized, 0);
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        let sizing = time(Part::Sizes);
        // SAFETY: the inputs and descriptions live through the call.
        unsafe { self.device.GetRaytracingAccelerationStructurePrebuildInfo(&host, &mut info) };
        drop(sizing);
        if info.ResultDataMaxSizeInBytes == 0 {
            return Err(Refusal::TooLarge);
        }
        let len = info.ResultDataMaxSizeInBytes.next_multiple_of(256);
        // (`MUD_RT_UPDATE_CHECK`, 2026-12-13, as vodka refuses it: an update
        // made a full build where the structure there has fewer bytes than a
        // build's, a compacted one, in a block of the title's, is refused: a
        // build there would write past those bytes into the title's next.)
        if update && checked && from.is_none() && full_over_smaller(self.structure(ask.dest).map(|s| s.mem.len()), len, sparse::block_at(ask.dest).is_some()) {
            UPDATE_CHECKED[2].fetch_add(1, Relaxed);
            return Err(Refusal::Room);
        }
        // (`MUD_RT_RANGES`: an update in place writes where its structure
        // stands, in that structure's bytes; anything else the host's size,
        // which the title was told at the prebuild.)
        let need = match &from {
            Some(from) if from.name == ask.dest => from.mem.len(),
            _ => len,
        };
        ask.room.check(need).map_err(|why| room_refused(why, ask.dest, need, ask.room, if h.top { "a top level" } else { "a bottom level" }))?;
        let in_place = from.as_ref().is_some_and(|from| from.name == ask.dest);
        let mem = match &from {
            Some(from) if from.name == ask.dest => from.mem.clone(),
            _ => self.place(ask.dest, len, true)?,
        };
        // (`MUD_RT_UPDATE_COMPACTED`: an update in place of a compacted
        // structure writes in its own bytes, fewer than a build's: D3D12
        // keeps what an update needs in a structure compacted with
        // ALLOW_UPDATE, as larp does.)
        if mem.len() < len && !(in_place && update_compacted()) {
            return Err(Refusal::Room);
        }
        // (`MUD_RT_NO_REFIT`: an update in place built in full there instead,
        // only where the structure has a build's room: run B of 2026-12-10
        // lost the card when updates of compacted structures, and those not
        // in place, were made builds.)
        if no_refit() && in_place && mem.len() >= len {
            from = None;
            flags &= !inputs::PERFORM_UPDATE;
        }
        let asked_update = !rehydrate && h.flags & inputs::PERFORM_UPDATE != 0;
        Ok(Job { ask, top: h.top, flags, geometries, decodes, positions, transforms, instances, from, info, mem, asked_update, host_compact, shape })
    }

    /// Records the structures `asks` on `rec`: refused ones counted (their
    /// names end), the others decoded, built (bottom levels first) and
    /// their post-build information written.
    fn record(&self, rec: &dyn Rec, asks: &[Ask], rehydrate: bool) {
        // (`MUD_VRAM_STEPS`: the builder calls counted, the first told.)
        crate::vram_steps::builder_call(if rehydrate { crate::vram_steps::Builder::Rehydrate } else { crate::vram_steps::Builder::Build });
        // (`MUD_RT_HELD_TRIM`: what lists held for their run, let go once due.)
        work::release_due();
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
                decoded.push((j, k, d, at_out(d.bytes())));
            }
            for &(k, q) in &job.positions {
                positioned.push((j, k, q, at_out(passes::positions_bytes(q.vertices))));
            }
            if let Some((gpu, count, title)) = job.instances {
                instanced.push((j, gpu, count, title, at_out(u64::from(count) * inputs::INSTANCE_BYTES)));
            }
        }
        let scratch_len: u64 = jobs.iter().map(|j| scratch_of(j).next_multiple_of(256)).sum();
        // (Each a buffer of its own, or with `MUD_RT_WORK_CHUNKS` a range of
        // the list's chunk: the offsets below.)
        let out = if out_len > 0 { work::take_for(rec, &self.plain, work::Use::Inputs, out_len) } else { None };
        let scratch = work::take_for(rec, &self.plain, work::Use::Scratch, scratch_len.max(256));
        let (out, out_at) = match out {
            Some((buffer, at)) => (Some(buffer), at),
            None => (None, 0),
        };
        let (scratch, scratch_at_chunk) = match scratch {
            Some((buffer, at)) => (Some(buffer), at),
            None => (None, 0),
        };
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
        let (out_gpu, scratch_gpu) = unsafe {
            (
                out.as_ref().map_or(0, |o| o.resource().GetGPUVirtualAddress() + out_at),
                scratch.resource().GetGPUVirtualAddress() + scratch_at_chunk,
            )
        };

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
                    shape: j.shape,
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
        for &(_, _, count, title, _) in &instanced {
            super::bind::note_instances(title, u64::from(count) * inputs::INSTANCE_BYTES);
            // (`MUD_RT_LATE_PROBE`: the frame's own reference.)
            super::bind::late_instances(rec, title, u64::from(count) * inputs::INSTANCE_BYTES);
        }
        if recheck_on() {
            for &(_, _, count, title, _) in &instanced {
                recheck(rec, title, count);
            }
        }
        if contrib_log_on() {
            for &(j, _, count, title, _) in &instanced {
                note_contributions(jobs[j].ask.dest, title, count);
            }
        }
        if top_log_on()
            && let Some(table) = &table
        {
            for &(j, gpu, count, title, _) in &instanced {
                note_top(jobs[j].ask.dest, title, gpu, count, table);
            }
        }
        if churn_on()
            && let Some(table) = &table
        {
            for &(_, _, count, title, _) in &instanced {
                note_churn(title, count, table);
            }
        }
        // (`MUD_RT_STRUCT_USAGE`: when each bottom level was last named by a
        // top level built.)
        if usage_on() {
            for &(_, _, count, title, _) in &instanced {
                note_usage(title, count);
            }
        }

        work::uav_barrier(list);
        if let Some(out) = &out {
            work::barrier(list, &[out.resource()], D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            let timing = rec.time(work::timed::PASSES);
            self.dispatch(rec, &decoded, &positioned, &instanced, out_gpu, table.as_deref(), &arrays);
            rec.timed(timing);
            work::barrier(list, &[out.resource()], D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
        }
        if copies.iter().any(Option::is_some) {
            let timing = rec.time(work::timed::POSITIONS);
            self.triangles(rec, &jobs, &copies);
            rec.timed(timing);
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
            if !jobs.iter().any(|j| j.top == top) {
                continue;
            }
            // (Each level's builds timed apart: `work::timed`.)
            let timing = rec.time(match (top, rehydrate) {
                (true, _) => work::timed::TOPS,
                (false, true) => work::timed::REHYDRATED,
                (false, false) => work::timed::BOTTOMS,
            });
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
                if !job.top && (update || job.asked_update) {
                    note_updated(job.ask.dest);
                }
                let counter = match (job.top, update) {
                    (false, false) => &COUNTS.bottoms,
                    (false, true) => &COUNTS.bottoms_updated,
                    (true, false) => &COUNTS.tops,
                    (true, true) => &COUNTS.tops_updated,
                };
                counter.fetch_add(1, Relaxed);
                *BUILT_KINDS.lock().unwrap_or_else(|e| e.into_inner()).entry(kind_key(job.top, job.flags)).or_default() += 1;
                if rehydrate {
                    COUNTS.rehydrated.fetch_add(1, Relaxed);
                }
                COUNTS.bytes.fetch_add(job.info.ResultDataMaxSizeInBytes, Relaxed);
            }
            rec.timed(timing);
        }
        // (For a lost device's report: what was built where, `crate::host::loss`.)
        crate::host::loss::rt_event(|| {
            let ranges = jobs.iter().map(|j| (j.mem.gpu(), j.mem.len()));
            let tops = jobs.iter().filter(|j| j.top).count();
            format!(
                "{} {} bottom levels and {tops} top levels ({} updates) into {}; scratch from {scratch_gpu:#x}, {:#x} bytes",
                if rehydrate { "rehydrated" } else { "built" },
                jobs.len() - tops,
                jobs.iter().filter(|j| j.from.is_some()).count(),
                event_span(ranges),
                scratch_at - scratch_gpu,
            )
        });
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
            // (`MUD_RT_HOST_COMPACT`: its compacted size asked by us.)
            if job.host_compact
                && compacted[j].is_none()
                && let Some(slot) = SizeSlot::new()
            {
                if !pages.iter().any(|p| p == slot.resource()) {
                    pages.push(slot.resource().clone());
                }
                emits.push((job.mem.gpu(), slot.clone()));
                compacted[j] = Some(slot);
            }
        }
        if !emits.is_empty() {
            let refs: Vec<&ID3D12Resource> = pages.iter().collect();
            work::barrier(list, &refs, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            let timing = rec.time(work::timed::POSTBUILD);
            for (gpu, slot) in &emits {
                let desc = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
                    DestBuffer: slot.gpu(),
                    InfoType: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
                };
                // SAFETY: an open list; the structure is built (barrier above)
                // and the slot is held.
                unsafe { list.EmitRaytracingAccelerationStructurePostbuildInfo(&desc, &[*gpu]) };
            }
            rec.timed(timing);
            work::barrier(list, &refs, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
        }
        if let Some(out) = &out {
            work::barrier(list, &[out.resource()], D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COMMON);
        }
        work::barrier(list, &[scratch.resource()], D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
        work::uav_barrier(list);
        // (`MUD_RT_WORK_REUSE`: every use of the two is recorded and they are
        // back in the common state: a later builder call on this list may
        // take them, its transitions out of the common state ordered after
        // these.)
        if let Some(out) = &out {
            work::done_with(rec, out);
        }
        work::done_with(rec, &scratch);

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
                shape: m.shape,
            });
            s.insert(structure.clone());
            held.push(Box::new(structure));
            held.push(Box::new(m));
        }
        drop(s);
        // (`MUD_RT_BIND_RAN`: a bind later on this list may bind them.)
        for job in jobs.iter().filter(|j| j.top) {
            note_on_list(rec, job.ask.dest);
        }
        for job in jobs {
            if let Some(from) = job.from {
                held.push(Box::new(from));
            }
        }
        held.push(Box::new(table));
        held.push(Box::new(out));
        held.push(Box::new(scratch));
        held.push(Box::new(pages.into_iter().map(Keep).collect::<Vec<_>>()));
        // (`MUD_RT_HELD_TRIM`: let go once the list has run, not at its reset.)
        rec.hold_until_run(Box::new(held));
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
        // Index buffers, each triangle bounded at its geometry's vertices:
        // the packed ones decoded, the plain ones copied.
        for packed in [true, false] {
            let mut bound = false;
            for &(_, _, d, at) in decoded.iter().filter(|d| (d.2.size == 0) == packed) {
                if !bound {
                    (if packed { &self.passes.decode } else { &self.passes.clamp }).bind(list);
                    bound = true;
                }
                let (second, threads) =
                    if packed { (u32::from(d.swap), d.triangles.div_ceil(2)) } else if d.size == 2 {
                        (2 | (u32::from(d.swap) << 8), d.triangles.div_ceil(2))
                    } else {
                        (4 | (u32::from(d.swap) << 8), d.triangles)
                    };
                constants([d.triangles, second, d.source.1, d.vertices]);
                // SAFETY: an open list; live, held buffers.
                unsafe {
                    list.SetComputeRootShaderResourceView(1, d.source.0);
                    list.SetComputeRootUnorderedAccessView(2, out_gpu + at);
                    list.Dispatch(threads.div_ceil(64).max(1), 1, 1);
                }
            }
        }
        if !positioned.is_empty() {
            self.passes.positions.bind(list);
            // (`MUD_RT_POS_GUARD`, 2026-12-13: what is no number, infinite
            // or past 1e10 an inactive triangle's, `super::passes::POSITIONS`.)
            let guard = u32::from(super::passes::pos_guard());
            for &(_, _, q, at) in positioned {
                constants([q.vertices, q.stride, q.source.1, guard]);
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
                constants([count, table.entries, bias, u32::from(array.is_some()) | (u32::from(flip_winding()) << 1) | (u32::from(cull_all()) << 2)]);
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
        // `MUD_RT_COPY_ONE`: a bottom level in one dispatch where it can be
        // ([`one_table`]); the others as before.
        let mut done = vec![false; jobs.len()];
        if copy_one() {
            let mut bound = false;
            for (j, (job, copy)) in jobs.iter().zip(copies).enumerate() {
                let Some(copy) = copy else {
                    done[j] = true;
                    continue;
                };
                let Some(one) = one_table(&job.geometries) else {
                    COPY_ONE[1].fetch_add(1, Relaxed);
                    continue;
                };
                let Some((table_gpu, cpu)) = rec.upload(one.table.len() as u64) else { continue };
                // SAFETY: upload memory of the table's length.
                unsafe { std::ptr::copy_nonoverlapping(one.table.as_ptr(), cpu, one.table.len()) };
                if !bound {
                    self.passes.triangles_one.bind(list);
                    bound = true;
                }
                let groups = one.total.max(one.geometries).div_ceil(64).clamp(1, inputs::MOST_GROUPS);
                let constants = [one.geometries, one.total, groups * 64, 0];
                // SAFETY: an open list with the pass bound; the inputs live
                // while the list holds them, the table until it is reset, the
                // pool's range while the structure (held by the list) does.
                unsafe {
                    list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
                    list.SetComputeRootShaderResourceView(1, one.windows[0]);
                    list.SetComputeRootShaderResourceView(2, one.windows[1]);
                    list.SetComputeRootShaderResourceView(3, one.windows[2]);
                    list.SetComputeRootShaderResourceView(4, table_gpu);
                    list.SetComputeRootUnorderedAccessView(5, copy.gpu());
                    list.Dispatch(groups, 1, 1);
                }
                done[j] = true;
                COPY_ONE[0].fetch_add(1, Relaxed);
                COUNTS.copies_written.fetch_add(1, Relaxed);
                COUNTS.copy_triangles.fetch_add(u64::from(one.total), Relaxed);
            }
            if done.iter().all(|&d| d) {
                return;
            }
        }
        self.passes.triangles.bind(list);
        let align = |a: u64| (a & !15, (a & 15) as u32);
        for (j, (job, copy)) in jobs.iter().zip(copies).enumerate() {
            let Some(copy) = copy else { continue };
            if done[j] {
                continue;
            }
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
    /// `mode` (0 clone, 1 compact); `room`, the title's range at `dest`
    /// (`MUD_RT_RANGES`, asked at the hook).
    fn copy(&self, rec: &dyn Rec, dest: u64, source: u64, mode: u32, room: Room) {
        crate::vram_steps::builder_call(crate::vram_steps::Builder::Copy);
        work::release_due();
        let Some(from) = self.structure(source).filter(|_| mode <= 1) else {
            refused(Refusal::NoSource, dest);
            self.store().remove(dest);
            return;
        };
        if dest == source {
            return;
        }
        let compact = mode == 1 && from.flags & inputs::ALLOW_COMPACTION != 0;
        let written = if compact { from.compacted.as_ref().map_or(0, |s| s.value()) } else { 0 };
        let len = match copy_need(compact, written, from.mem.len(), room) {
            Ok(need) => need.next_multiple_of(256),
            Err(why) => {
                let need = if written != 0 { written } else { from.mem.len() };
                refused(room_refused(why, dest, need, room, if compact { "a compacting copy" } else { "a copy" }), dest);
                self.store().remove(dest);
                return;
            }
        };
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
        let timing = rec.time(work::timed::COPIES);
        // SAFETY: an open list; both structures held to its run.
        unsafe { list.CopyRaytracingAccelerationStructure(mem.gpu(), from.gpu(), how) };
        rec.timed(timing);
        work::uav_barrier(list);
        COUNTS.copies[usize::from(compact)].fetch_add(1, Relaxed);
        // (For a lost device's report, `crate::host::loss`.)
        crate::host::loss::rt_event(|| {
            format!(
                "the title's {} copy {source:#x} -> {dest:#x}: {:#x}+{:#x} -> {:#x}+{len:#x}",
                if compact { "compacting" } else { "cloning" },
                from.gpu(),
                from.mem.len(),
                mem.gpu()
            )
        });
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
            shape: from.shape,
        });
        let top = structure.top;
        self.store().insert(structure.clone());
        rec.hold_until_run(Box::new((structure, from)));
        if top {
            note_on_list(rec, dest);
        }
    }
}

/// A structure being moved out of a sparse slab ([`Builder::moves`]): the
/// one it was, the range it is copied into, and whether the list that
/// copies it has run.
struct Move {
    from: Arc<Structure>,
    to: Arc<Mem>,
    ran: Arc<AtomicBool>,
    /// A compacting copy ([`host_compact_on`]), not a clone.
    compact: bool,
}

/// The moves whose copies have not run yet, or are not settled.
static MOVES: Mutex<Vec<Move>> = Mutex::new(Vec::new());

/// Since the last line: structures moved and their bytes, moves let go of
/// (the structure changed while its copy ran), copies recorded.
static MOVED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// A shared slab under this many bytes in use is emptied by moves.
const MOVE_BELOW: u64 = sparse::SLAB / 2;
/// Slabs emptied at once, at most.
const MOVE_SLABS: usize = 4;

/// [`MOVE_BELOW`] and [`MOVE_SLABS`] now: with `MUD_RT_HELD_TRIM`
/// (`sparse::held_trim`) slabs under three quarters full, eight at once,
/// the slabs packed harder.
fn move_limits() -> (u64, usize) {
    if sparse::held_trim() { (sparse::SLAB / 4 * 3, 2 * MOVE_SLABS) } else { (MOVE_BELOW, MOVE_SLABS) }
}
/// Bytes copied a round, at most, and the rounds' spacing.
const MOVE_BYTES: u64 = 8 << 20;
const MOVE_EVERY_MS: u64 = 250;
/// A structure unchanged for this long may be moved.
const MOVE_STILL_MS: u64 = 5_000;
/// Moves waiting at most: a copy on a list that is never run holds its
/// ranges for good (its new range cannot be given back while the list may
/// still run), so no more are begun past this.
const MOVES_WAITING_MOST: usize = 256;

impl Builder {
    /// With `MUD_RT_SLAB_MOVE` (`sparse::moves_on`), at a builder call on
    /// `rec`: the moves whose copies ran are settled ([`Builder::settle_moves`]);
    /// then, a round every [`MOVE_EVERY_MS`], bottom levels that have stood
    /// still for [`MOVE_STILL_MS`] and have run are cloned out of the
    /// emptiest shared slabs (under half full) into ranges of fuller ones,
    /// up to [`MOVE_BYTES`]. A moved structure takes its new place only once
    /// its copy has run, and only if it did not change meanwhile: the top
    /// levels built after that name it there; those built before hold the
    /// old one, whose range goes when they do, and the slab with its last.
    pub(crate) fn moves(&self, rec: &dyn Rec) {
        if !sparse::moves_on() && !host_compact_on() {
            return;
        }
        self.settle_moves();
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let now = crate::host::now_ms();
        if now < NEXT.load(Relaxed) {
            return;
        }
        NEXT.store(now + MOVE_EVERY_MS, Relaxed);
        if host_compact_on() {
            self.compactions(rec, now);
        }
        if !sparse::moves_on() {
            return;
        }
        let (below, most) = move_limits();
        let victims: Vec<u64> = sparse::sparse_slabs(below, most).into_iter().map(|(id, _)| id).collect();
        if victims.is_empty() {
            return;
        }
        let waiting: Vec<u64> = MOVES.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|m| m.from.name).collect();
        if waiting.len() >= MOVES_WAITING_MOST {
            return;
        }
        let candidates: Vec<Arc<Structure>> = {
            let s = self.store();
            s.map
                .values()
                .filter(|st| {
                    !st.top
                        && st.ran.load(Acquire)
                        && matches!(&*st.mem, Mem::Lease(l) if victims.contains(&l.slab()))
                        && s.made_at.get(&st.name).is_some_and(|&at| now.saturating_sub(at) >= MOVE_STILL_MS)
                        && !waiting.contains(&st.name)
                })
                .cloned()
                .collect()
        };
        self.move_out(rec, candidates, &victims, false, false);
    }

    /// `MUD_RT_HOST_COMPACT`: bottom levels with a compacted size written,
    /// in a slab, that have stood still for [`MOVE_STILL_MS`] and have run,
    /// whose compacted size is under nine tenths of their bytes, are copied
    /// compacted into ranges of their compacted size, as moves
    /// ([`Builder::move_out`]): the same structure, fewer bytes.
    fn compactions(&self, rec: &dyn Rec, now: u64) {
        let waiting: Vec<u64> = MOVES.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|m| m.from.name).collect();
        if waiting.len() >= MOVES_WAITING_MOST {
            return;
        }
        let candidates: Vec<Arc<Structure>> = {
            let s = self.store();
            s.map
                .values()
                .filter(|st| {
                    !st.top
                        && st.ran.load(Acquire)
                        && st.flags & inputs::ALLOW_COMPACTION != 0
                        && st.flags & inputs::ALLOW_UPDATE == 0
                        && matches!(&*st.mem, Mem::Lease(_))
                        && st.compacted.as_ref().is_some_and(|c| {
                            let v = c.value();
                            v != 0 && v.next_multiple_of(256) * 10 < st.mem.len() * 9
                        })
                        && s.made_at.get(&st.name).is_some_and(|&at| now.saturating_sub(at) >= MOVE_STILL_MS)
                        && !waiting.contains(&st.name)
                })
                .cloned()
                .collect()
        };
        if !candidates.is_empty() {
            self.move_out(rec, candidates, &[], true, true);
        }
    }

    /// Clones `candidates` on `rec` into ranges out of the slabs `victims`
    /// (in a new slab where none has room only if `new_slab`), up to
    /// [`MOVE_BYTES`]; each move waits for its list to run
    /// ([`Builder::settle_moves`]). How many were copied.
    fn move_out(&self, rec: &dyn Rec, candidates: Vec<Arc<Structure>>, victims: &[u64], new_slab: bool, compact: bool) -> u64 {
        let list = rec.list();
        let mut budget = MOVE_BYTES;
        let mut copied = 0u64;
        let mut timing = None;
        // (The copies' sources and targets, for the loss report.)
        let (mut sources, mut targets) = (Vec::new(), Vec::new());
        for from in candidates {
            // (Compacting: into its compacted size.)
            let len = match (compact, &from.compacted) {
                (true, Some(c)) if c.value() != 0 => c.value().next_multiple_of(256),
                (true, _) => continue,
                (false, _) => from.mem.len(),
            };
            if len > budget {
                continue;
            }
            let Some(lease) = sparse::lease_with(len, victims, new_slab) else { break };
            if copied == 0 {
                // (The copies read what the builds before them wrote.)
                work::uav_barrier(list);
                timing = rec.time(work::timed::COPIES);
            }
            let to = Arc::new(Mem::Lease(lease));
            // SAFETY: an open list; the structure and its new range are held
            // by the move until its list has run.
            unsafe {
                list.CopyRaytracingAccelerationStructure(
                    to.gpu(),
                    from.gpu(),
                    if compact {
                        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT
                    } else {
                        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE
                    },
                )
            };
            let ran = Arc::new(AtomicBool::new(false));
            rec.after_run(ran.clone());
            sources.push((from.gpu(), from.mem.len()));
            targets.push((to.gpu(), len));
            MOVES.lock().unwrap_or_else(|e| e.into_inner()).push(Move { from, to, ran, compact });
            budget -= len;
            copied += 1;
        }
        if copied > 0 {
            rec.timed(timing);
            work::uav_barrier(list);
            MOVED[3].fetch_add(copied, Relaxed);
            // (For a lost device's report, `crate::host::loss`.)
            crate::host::loss::rt_event(|| {
                format!(
                    "{} {copied} structures from {} into {}",
                    if compact { "compacted" } else { "moved" },
                    event_span(sources.into_iter()),
                    event_span(targets.into_iter())
                )
            });
        }
        copied
    }

    /// The moves whose copies have run: each structure takes its new range
    /// if it is still the one copied, else the copy is let go of.
    fn settle_moves(&self) {
        let done: Vec<Move> = {
            let mut moves = MOVES.lock().unwrap_or_else(|e| e.into_inner());
            let (done, waiting): (Vec<Move>, Vec<Move>) = moves.drain(..).partition(|m| m.ran.load(Acquire));
            *moves = waiting;
            done
        };
        if done.is_empty() {
            return;
        }
        let mut s = self.store();
        for Move { from, to, compact, .. } in done {
            if !s.map.get(&from.name).is_some_and(|now| Arc::ptr_eq(now, &from)) {
                MOVED[2].fetch_add(1, Relaxed);
                continue;
            }
            if compact {
                COMPACTED[0].fetch_add(1, Relaxed);
                COMPACTED[1].fetch_add(from.mem.len(), Relaxed);
                COMPACTED[2].fetch_add(to.len(), Relaxed);
            } else {
                MOVED[0].fetch_add(1, Relaxed);
                MOVED[1].fetch_add(to.len(), Relaxed);
            }
            s.insert(Arc::new(Structure {
                name: from.name,
                top: from.top,
                flags: from.flags,
                mem: to,
                bottoms: from.bottoms.clone(),
                compacted: from.compacted.clone(),
                positions: from.positions.clone(),
                array: from.array.clone(),
                ran: Arc::new(AtomicBool::new(true)),
                shared: AtomicBool::new(from.shared.load(Relaxed)),
                shape: from.shape,
            }));
        }
    }
}

/// The recorder's words for the moves since the last line, with them on
/// (`MUD_RT_SLAB_MOVE`); empty otherwise.
fn moves_text() -> String {
    let compacted = if host_compact_on() {
        let c = COMPACTED.each_ref().map(|a| a.load(Relaxed));
        format!(
            "; host compaction (MUD_RT_HOST_COMPACT): {} bottom levels so far, {:.1} MB into {:.1} MB{}",
            c[0],
            c[1] as f64 / (1 << 20) as f64,
            c[2] as f64 / (1 << 20) as f64,
            match options::SHORT_LIVED.load(Relaxed) {
                0 => String::new(),
                n => format!(", {n} short-lived levels built as asked (MUD_RT_COMPACT_LONG)"),
            }
        )
    } else {
        String::new()
    };
    if !sparse::moves_on() {
        return compacted;
    }
    let take = |i: usize| MOVED[i].swap(0, Relaxed);
    let (moved, bytes, let_go, copies) = (take(0), take(1), take(2), take(3));
    let waiting = MOVES.lock().unwrap_or_else(|e| e.into_inner()).len();
    format!(
        "; slab moves (MUD_RT_SLAB_MOVE): copies {copies}, moved {moved} ({:.1} MB), let go {let_go} (changed meanwhile), waiting {waiting}{compacted}",
        bytes as f64 / (1 << 20) as f64
    )
}

/// `MUD_RT_HOST_COMPACT` (on unless `0`, 2026-12-11; the card's memory
/// toward 12 GB): the bottom levels the title builds once, allowing neither
/// updates nor compaction (flags 0x14 in run AW1: 1,238 of them, 283 MB of
/// the 380 MB of structures alive), are built with compaction allowed, their
/// compacted size asked, and once it is known and they have stood still a
/// while, copied compacted into a range of that size ([`Builder::compactions`],
/// as the slab moves are made): the same structure for every ray, fewer
/// bytes. Where they were goes when nothing holds the old one any more.
/// Runs VR0/VR2/VR3 of 2026-12-11 (the user's mode, standing): 2,562 levels
/// compacted from 1,129.7 MB into 440.0 MB; with the slab moves the builds'
/// structure memory 814.6 MB before, 523.9 MB after, the ledger's 790-834 MB
/// of structures 516-537 MB. `0`: built and kept as the title asks, as
/// before.
/// Whether a level of `top` asked with `flags` (as traced) is built with
/// compaction allowed on the host: a bottom level with neither updates nor
/// compaction asked ([`host_compact_on`]). One rule for the build
/// (`Builder::job`) and its sizes (`Builder::sizes`), so the size the title
/// is told is the size built.
fn host_compacts(top: bool, flags: u32) -> bool {
    host_compact_on() && !top && flags & (inputs::ALLOW_UPDATE | inputs::ALLOW_COMPACTION | inputs::PERFORM_UPDATE) == 0
}

pub(crate) fn host_compact_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var_os("MUD_RT_HOST_COMPACT").is_some_and(|v| v == "0");
        if on {
            tracing::info!("host ray tracing: bottom levels built once are compacted on the host (MUD_RT_HOST_COMPACT, 0: off)");
        }
        on
    })
}

/// Since the start ([`host_compact_on`]): bottom levels compacted, their
/// bytes before and after.
static COMPACTED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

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

/// `MUD_RT_NO_REFIT=1` (a test, off by default, 2026-12-10: the black coat
/// on cars, the reflections' flashing and the flicker in shadowed areas,
/// all gone with host ray tracing off in run Test 18): an update of a
/// structure (flag 0x20, the cars' and other moving things' refits) in
/// place, whose memory has a full build's room (not a compacted one), is
/// built in full from its inputs there instead, as larp builds an update
/// with no source; other updates stay updates (run B lost the card when
/// every update was made a build). Tells whether the refits are what is wrong. With
/// `MUD_AB` naming it, on in its phases alone.
pub(crate) fn no_refit() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_RT_NO_REFIT");
        if on {
            tracing::warn!("host ray tracing: updates are built in full (MUD_RT_NO_REFIT)");
        }
        on
    });
    crate::ab::pick("MUD_RT_NO_REFIT").unwrap_or(on)
}

/// `MUD_RT_HIDE_UPDATED=1` (a test, off by default, 2026-12-10, as
/// [`no_refit`]): a bottom level updated within the last [`UPDATED_MS`]
/// (the moving things: cars, people, doors) is named by no structure in the
/// top levels built meanwhile, so its instances are inactive and no ray
/// hits them. Tells whether the moving things cause the three faults. With
/// `MUD_AB` naming it, on in its phases alone.
pub(crate) fn hide_updated() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_RT_HIDE_UPDATED");
        if on {
            tracing::warn!("host ray tracing: bottom levels updated lately are hidden from the top levels (MUD_RT_HIDE_UPDATED)");
        }
        on
    });
    crate::ab::pick("MUD_RT_HIDE_UPDATED").unwrap_or(on)
}

/// How long a bottom level counts as updated lately ([`hide_updated`]).
const UPDATED_MS: u64 = 2000;

/// The bottom levels updated, by name, with when (`crate::host::now_ms`).
static UPDATED: Mutex<Option<std::collections::HashMap<u64, u64>>> = Mutex::new(None);

/// Notes that bottom level `name` was updated now.
fn note_updated(name: u64) {
    let now = crate::host::now_ms();
    let mut u = UPDATED.lock().unwrap_or_else(|e| e.into_inner());
    let map = u.get_or_insert_with(std::collections::HashMap::new);
    map.insert(name, now);
    if map.len() > 4096 {
        map.retain(|_, &mut at| now.saturating_sub(at) < UPDATED_MS);
    }
}

/// The bottom levels updated within the last [`UPDATED_MS`].
fn recently_updated() -> std::collections::HashSet<u64> {
    let now = crate::host::now_ms();
    let u = UPDATED.lock().unwrap_or_else(|e| e.into_inner());
    u.as_ref().map_or_else(Default::default, |map| map.iter().filter(|&(_, &at)| now.saturating_sub(at) < UPDATED_MS).map(|(&n, _)| n).collect())
}

/// `MUD_RT_INSTANCES_RECHECK=1` (diagnostic, off by default, 2026-12-10):
/// each top level built has its instance descriptions read from title
/// memory twice, at the build call (when the list is recorded) and when the
/// list is submitted (as the refresh the instances pass reads is made then),
/// and the two compared ([`recheck`]). A difference means the title was
/// still writing its instance list after the call: what the card builds
/// from is what stands at the submission.
pub(crate) fn recheck_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_RT_INSTANCES_RECHECK");
        if on {
            tracing::warn!("host ray tracing: top levels' instance lists read again at their list's submission (MUD_RT_INSTANCES_RECHECK)");
        }
        on
    })
}

/// [`recheck`]'s counts since the last line: builds checked, those whose
/// list changed after the call, the instances that changed, the most in
/// one build, and those read at submission that could not be read.
static RECHECKED: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Reads `count` instance descriptions at title address `title` now and
/// again at `rec`'s submission, and counts what changed in between.
fn recheck(rec: &dyn Rec, title: u64, count: u32) {
    let len = count as usize * inputs::INSTANCE_BYTES as usize;
    let mut at_call = vec![0u8; len];
    if !crate::host::read_into(title as *const u8, &mut at_call) {
        return;
    }
    let frame = crate::frame::current();
    rec.at_submit(Box::new(move || {
        let mut now = vec![0u8; len];
        if !crate::host::read_into(title as *const u8, &mut now) {
            RECHECKED[4].fetch_add(1, Relaxed);
            return;
        }
        let differ = at_call.chunks_exact(64).zip(now.chunks_exact(64)).filter(|(a, b)| a != b).count() as u64;
        RECHECKED[0].fetch_add(1, Relaxed);
        if differ > 0 {
            let changed = RECHECKED[1].fetch_add(1, Relaxed);
            RECHECKED[2].fetch_add(differ, Relaxed);
            RECHECKED[3].fetch_max(differ, Relaxed);
            if changed < 8 {
                tracing::warn!(
                    title = format_args!("{title:#x}"),
                    count,
                    differ,
                    frame,
                    submitted_frame = crate::frame::current(),
                    "host ray tracing: a top level's instance list changed between its build call and its list's submission (MUD_RT_INSTANCES_RECHECK)"
                );
            }
        }
    }));
}

/// [`RECHECKED`] for the recorder's line, taken; empty with none checked.
fn recheck_text() -> String {
    let n = RECHECKED.each_ref().map(|a| a.swap(0, Relaxed));
    if n[0] == 0 && n[4] == 0 {
        return String::new();
    }
    format!(
        "; instance lists read again at submission (MUD_RT_INSTANCES_RECHECK): {} builds, {} changed since the build call ({} instances, the most in one {}), {} unreadable",
        n[0], n[1], n[2], n[3], n[4]
    )
}

/// `MUD_RT_UPDATE_CHECK=1` (a test, off by default, 2026-12-13; ported from
/// vodka's `update_compatible` and `geom_signature` in
/// crates/larp-gpu/src/rt.rs, larp #5464, GPL-3.0): an update (flag 0x20)
/// is made one only where the structure it updates matches it as D3D12
/// asks: the same level, built with updates allowed and with the same flags
/// (but the update's own and compaction's), the same instance count, or
/// geometries of the same kinds, flags, formats, vertex and index counts and
/// transforms ([`update_fits`], [`shape_of`]). Otherwise, and where there is
/// no structure to update, it is built in full; such a full build over a
/// structure of fewer bytes (a compacted one) in a block of the title's is
/// refused, as there ([`full_over_smaller`]). Off: an update is made of any
/// structure of its level that allows them, and one with no source is
/// refused (its structure ends, its instances masked until the next full
/// build). The counts are on the builds' line ([`update_check_text`]).
pub(crate) fn update_check() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        // (on by default since 2026-12-13 (the user tested them together and said: make those defaults); `0` or `off` turns it off.)
        let on = std::env::var("MUD_RT_UPDATE_CHECK").map_or(true, |v| !matches!(v.trim(), "0" | "off"));
        if on {
            tracing::warn!("host ray tracing: updates only of structures they match, else built in full (MUD_RT_UPDATE_CHECK)");
        }
        on
    })
}

/// Since the last builds' line ([`update_check`]): updates built in full for
/// want of a structure to update, for want of one that matches, and those
/// refused as larger than the compacted structure there.
static UPDATE_CHECKED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// [`UPDATE_CHECKED`] for the builds' line, taken; empty with the switch off.
fn update_check_text() -> String {
    if !update_check() {
        return String::new();
    }
    let n = UPDATE_CHECKED.each_ref().map(|a| a.swap(0, Relaxed));
    format!(
        "; updates built in full (MUD_RT_UPDATE_CHECK): no structure {}, not matching {}; refused over a compacted one {}",
        n[0], n[1], n[2]
    )
}

/// What an update of a structure must match ([`update_check`]): a hash of
/// its level and count (instances of a top level, geometries of a bottom
/// level) and, for a bottom level, each geometry's kind, flags, vertex
/// format and count, index format and count and whether it has a transform
/// (`transforms`, the indices of those that do: the descriptions' own field
/// is set later). As vodka's `geom_signature` (larp #5464). Pure.
pub(crate) fn shape_of(top: bool, count: u32, geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC], transforms: impl Iterator<Item = usize>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    top.hash(&mut h);
    count.hash(&mut h);
    if top {
        return h.finish();
    }
    let transformed: Vec<usize> = transforms.collect();
    geometries.len().hash(&mut h);
    for (k, d) in geometries.iter().enumerate() {
        d.Type.0.hash(&mut h);
        d.Flags.0.hash(&mut h);
        // SAFETY: triangle descriptions (`inputs::geometry` makes only those).
        let t = unsafe { d.Anonymous.Triangles };
        t.VertexFormat.0.hash(&mut h);
        t.VertexCount.hash(&mut h);
        t.IndexFormat.0.hash(&mut h);
        t.IndexCount.hash(&mut h);
        transformed.contains(&k).hash(&mut h);
    }
    h.finish()
}

/// Whether an update of `top` with the build flags `flags` and shape
/// `shape` ([`shape_of`]) may update a structure of `was_top` built with
/// `was_flags` and `was_shape`: the same level, updates allowed, the same
/// flags but the update's own and compaction's (vodka's mask: an update
/// there is made without compaction allowed), the same shape. As vodka's
/// `update_compatible` (larp #5464). Pure.
pub(crate) fn update_fits(was_top: bool, was_flags: u32, was_shape: u64, top: bool, flags: u32, shape: u64) -> bool {
    let mask = !(inputs::PERFORM_UPDATE | inputs::ALLOW_COMPACTION);
    was_top == top && was_flags & inputs::ALLOW_UPDATE != 0 && was_flags & mask == flags & mask && was_shape == shape
}

/// Whether an update made a full build ([`update_check`]) is refused: the
/// structure there (`there`, its bytes) has fewer than the build's `len`
/// and lies in a block of the title's (`in_block`), where a build would
/// write past its bytes; elsewhere it is given a new range. As vodka
/// refuses it as larger than its span. Pure.
pub(crate) fn full_over_smaller(there: Option<u64>, len: u64, in_block: bool) -> bool {
    in_block && there.is_some_and(|n| n < len)
}

/// `MUD_RT_TOP_LOG=1` (diagnostic, off by default, 2026-12-10: the back of
/// a billboard flipping between lit, black and brown frame to frame in the
/// picture run of 12:27, shadows "going crazy"): every top level built is
/// noted, and once a second ([`top_log_flush`]) a line a top level name
/// gives its builds in order, each as `f<frame> <hash>/<names hash>
/// <active>/<count> <unbuilt> @<title address> <host address>`: the
/// frame, a hash of the title's instance descriptions as they stand in
/// title memory at the build (all 64 bytes of each), a hash of their
/// bottom level names and masks alone, the instances naming a bottom level
/// with a mask not 0, all of them, those naming one the table lacks, and
/// the low 16 bits of the addresses the descriptions are read at (title,
/// and the host copy the instances pass reads). With the structure views
/// that bound the name since (program:view). Tells whether a top level's
/// contents alternate between builds.
pub(crate) fn top_log_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_RT_TOP_LOG");
        if on {
            tracing::warn!("host ray tracing: every top level's builds are logged once a second (MUD_RT_TOP_LOG)");
        }
        on
    })
}

/// The builds [`note_top`] noted since the last line, by top level name;
/// and the structure views that bound each name ([`note_view`]).
static TOPS: Mutex<Option<(BTreeMap<u64, Vec<String>>, BTreeMap<u64, std::collections::BTreeSet<String>>)>> = Mutex::new(None);

/// 64-bit FNV-1a of `bytes`.
fn fnv(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// `MUD_RT_CONTRIB_LOG=1` (diagnostic, off by default, 2026-12-10, the
/// flicker that the twin snapshot did not end): each top level's build is
/// compared with its build before, by object (bottom level named): of the
/// objects in both, how many now have another hit group contribution
/// (instance +52, which the traces' record lookups add the geometry to) or
/// another instance id (+48, which per-instance data is indexed by). The
/// title writes its instance list in another order every frame; if the
/// contributions and ids move with it, the records and per-instance data
/// the traces read must be of the very frame of the top level.
pub(crate) fn contrib_log_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_RT_CONTRIB_LOG"))
}

/// Per top level name, its last build's objects: bottom level name, then
/// the sorted (contribution, instance id) pairs of its instances.
type Objects = std::collections::HashMap<u64, Vec<(u32, u32)>>;

/// [`note_contributions`]' last builds by top level name, and its counts
/// since the line: builds compared, objects in both builds, of them with
/// another contribution, with another instance id, and instances.
static CONTRIBS: Mutex<Option<(std::collections::HashMap<u64, Objects>, [u64; 5])>> = Mutex::new(None);

/// Compares the `count` instance descriptions at title `title` of top level
/// `name` with its build before ([`contrib_log_on`]).
fn note_contributions(name: u64, title: u64, count: u32) {
    let mut bytes = vec![0u8; count as usize * inputs::INSTANCE_BYTES as usize];
    if !crate::host::read_into(title as *const u8, &mut bytes) {
        return;
    }
    let mut now: Objects = std::collections::HashMap::new();
    for d in bytes.chunks_exact(64) {
        let blas = u64::from_le_bytes(d[56..64].try_into().unwrap());
        if blas == 0 {
            continue;
        }
        let id = u32::from_le_bytes(d[48..52].try_into().unwrap()) & 0x00FF_FFFF;
        let contribution = u32::from_le_bytes(d[52..56].try_into().unwrap()) & 0x00FF_FFFF;
        now.entry(blas).or_default().push((contribution, id));
    }
    for v in now.values_mut() {
        v.sort_unstable();
    }
    let mut c = CONTRIBS.lock().unwrap_or_else(|e| e.into_inner());
    let (last, n) = c.get_or_insert_with(Default::default);
    if let Some(before) = last.get(&name) {
        n[0] += 1;
        n[4] += u64::from(count);
        for (blas, pairs) in &now {
            let Some(was) = before.get(blas) else { continue };
            n[1] += 1;
            let contributions = |v: &Vec<(u32, u32)>| v.iter().map(|p| p.0).collect::<Vec<_>>();
            let ids = |v: &Vec<(u32, u32)>| {
                let mut i: Vec<u32> = v.iter().map(|p| p.1).collect();
                i.sort_unstable();
                i
            };
            n[2] += u64::from(contributions(pairs) != contributions(was));
            n[3] += u64::from(ids(pairs) != ids(was));
        }
    }
    last.insert(name, now);
}

/// `MUD_RT_CHURN=1` (diagnostic, off by default, 2026-12-10, reflections'
/// off-screen objects popping in and out, Tests 29 and 30): the objects
/// (bottom levels named) of each frame's top levels, all of them together,
/// against the frame before: how many came and went, and of those that came
/// how many had been there within the last [`CHURN_BACK`] frames (an object
/// blinking out of the top level and back); all instances and those the
/// reflections' rays take (mask & 0xD5) apart; and instances that name no
/// bottom level, or one the table does not have (mask 0 in the pass), in
/// every build. Many blinks: the top level itself pops; none: what pops is
/// what the hits are shaded with.
pub(crate) fn churn_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_RT_CHURN"))
}

/// Frames back within which an object that comes again counts as a blink
/// ([`churn_on`]).
const CHURN_BACK: u64 = 30;

/// [`churn_on`]'s state: the frame (the title's presents) being gathered,
/// its objects (bottom level: whether the reflections' rays take one of its
/// instances), the frame before's, the frame each object was last in, and
/// the counts since the line: frames compared, objects in them, came, went,
/// came back within [`CHURN_BACK`] frames, the same three of the reflections'
/// objects, instances, instances naming no bottom level, naming one the
/// table does not have; then of those that came, how many in the place of
/// one that went (another bottom level within [`CHURN_NEAR`] of one of its
/// instances: a level of detail changed), of those that went, how many so,
/// and of those that came back, how many not in another's place (an object
/// gone from the top level for a while and back).
#[derive(Default)]
struct Churn {
    frame: u64,
    now: std::collections::HashMap<u64, ChurnObject>,
    before: std::collections::HashMap<u64, ChurnObject>,
    seen: std::collections::HashMap<u64, u64>,
    n: [u64; 14],
}

/// An object of a frame ([`Churn`]): whether the reflections' rays take one
/// of its instances, and where its first few instances are (world units).
#[derive(Default, Clone)]
struct ChurnObject {
    reflected: bool,
    at: Vec<[f32; 3]>,
}

/// How near (world units) an object that came must be to one that went to
/// count as taking its place ([`Churn`]).
const CHURN_NEAR: f32 = 2.0;

/// The cell of `p` in a grid of [`CHURN_NEAR`].
fn churn_cell(p: [f32; 3]) -> (i32, i32, i32) {
    let c = |v: f32| (v / CHURN_NEAR).floor() as i32;
    (c(p[0]), c(p[1]), c(p[2]))
}

/// Whether one of `at` lies within a cell of one of `grid`'s.
fn churn_near(grid: &std::collections::HashSet<(i32, i32, i32)>, at: &[[f32; 3]]) -> bool {
    at.iter().any(|&p| {
        let (x, y, z) = churn_cell(p);
        (-1..=1).any(|dx| (-1..=1).any(|dy| (-1..=1).any(|dz| grid.contains(&(x + dx, y + dy, z + dz)))))
    })
}

static CHURN: Mutex<Option<Churn>> = Mutex::new(None);

/// A top level built from the `count` instance descriptions at title `title`
/// against `table` ([`churn_on`]).
/// `MUD_RT_STRUCT_USAGE=1` (a diagnostic, off by default, 2026-12-11; the
/// user's traffic drive A: structure memory 0.8 to 2.2 GB with its bottom
/// levels 0.5 GB): each top level's instance list is read as it is built,
/// and each bottom level it names is stamped; the builds' line says how
/// much of the bottom levels was named in the last [`USED_MS`] and how much
/// was not (since then or ever), and how much of structure memory no bottom
/// or top level holds. Whether levels the title no longer names stay
/// (prebuilt ones end only when the title frees their memory).
fn usage_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_RT_STRUCT_USAGE");
        if on {
            tracing::warn!("host ray tracing: the bottom levels named by top levels are stamped, the unused said (MUD_RT_STRUCT_USAGE)");
        }
        on
    })
}

/// How long a bottom level not named by a top level counts as in use.
const USED_MS: u64 = 10_000;

/// The title's buffers through [`Via`], with the ranges asked for noted
/// when `on` (a rehydrated level's inputs, `MUD_RT_STRUCT_USAGE`).
struct Noted<'a> {
    via: Via<'a>,
    ranges: Vec<(u64, u64)>,
    on: bool,
}

impl inputs::Sources for Noted<'_> {
    fn host(&mut self, at: u64, len: u64) -> Option<u64> {
        if self.on && self.ranges.len() < 64 {
            self.ranges.push((at, len));
        }
        self.via.host(at, len)
    }
}

/// The bytes a range's hash samples at its start, middle and end.
const SAMPLE: u64 = 4096;

/// A hash of the title memory in `ranges`: each range's length and up to
/// [`SAMPLE`] bytes at its start, middle and end. `None` where some of it
/// cannot be read (unmapped).
fn ranges_hash(ranges: &[(u64, u64)]) -> Option<u64> {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut eat = |bytes: &[u8]| {
        for &b in bytes {
            h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    let mut buf = vec![0u8; SAMPLE as usize];
    for &(at, len) in ranges {
        eat(&len.to_le_bytes());
        for start in sample_starts(at, len) {
            let n = SAMPLE.min(at + len - start) as usize;
            if !crate::host::read_into(start as *const u8, &mut buf[..n]) {
                return None;
            }
            eat(&buf[..n]);
        }
    }
    Some(h)
}

/// Where [`ranges_hash`] samples a range at `at` of `len` bytes: its start,
/// middle and end (fewer for a short one). Pure.
fn sample_starts(at: u64, len: u64) -> Vec<u64> {
    if len <= SAMPLE {
        return vec![at];
    }
    let mut starts = vec![at, at + (len - SAMPLE) / 2, at + len - SAMPLE];
    starts.dedup();
    starts
}

/// A rehydrated level's inputs by its name: the ranges and their hash then.
static RECIPES: Mutex<Option<std::collections::HashMap<u64, (Vec<(u64, u64)>, u64)>>> = Mutex::new(None);

/// The inputs `ranges` of the level rehydrated at `dest`, kept with their hash.
fn note_recipe(dest: u64, ranges: Vec<(u64, u64)>) {
    let Some(hash) = ranges_hash(&ranges) else { return };
    let mut recipes = RECIPES.lock().unwrap_or_else(|e| e.into_inner());
    recipes.get_or_insert_with(Default::default).insert(dest, (ranges, hash));
}

/// The most unused rehydrated levels whose inputs are hashed again for a
/// line ([`usage_text`]).
const REHASHED: usize = 256;

/// When each bottom level (by name) was last named by a top level built
/// ([`crate::host::now_ms`]).
static USAGE: Mutex<Option<std::collections::HashMap<u64, u64>>> = Mutex::new(None);

/// The bottom levels named by the `count` instances at title `title` of a
/// top level built now, stamped ([`USAGE`]).
fn note_usage(title: u64, count: u32) {
    let mut bytes = vec![0u8; count as usize * inputs::INSTANCE_BYTES as usize];
    if !crate::host::read_into(title as *const u8, &mut bytes) {
        return;
    }
    let now = crate::host::now_ms();
    let mut usage = USAGE.lock().unwrap_or_else(|e| e.into_inner());
    let usage = usage.get_or_insert_with(Default::default);
    for d in bytes.chunks_exact(64) {
        let blas = u64::from_le_bytes(d[56..64].try_into().unwrap());
        if blas != 0 {
            usage.insert(blas, now);
        }
    }
}

/// Which of named in use, not named for a while, never named, a bottom level
/// last named at `at` (none: never) is at `now`: 0, 1, 2. Pure.
fn usage_class(at: Option<u64>, now: u64) -> usize {
    match at {
        Some(at) if now.saturating_sub(at) < USED_MS => 0,
        Some(_) => 1,
        None => 2,
    }
}

/// The usage part of the builds' line ([`usage_on`]): the bottom levels in
/// use, not named for [`USED_MS`], never named (count and MB), and the
/// structure memory no level holds; stamps of names gone are dropped.
fn usage_text(b: &Builder, mb: impl Fn(u64) -> f64) -> String {
    let now = crate::host::now_ms();
    let mut usage = USAGE.lock().unwrap_or_else(|e| e.into_inner());
    let usage = usage.get_or_insert_with(Default::default);
    let mut n = [(0u64, 0u64); 3];
    let mut held = 0u64;
    // (Unused levels rehydrated here: their names and sizes.)
    let mut unused: Vec<(u64, u64)> = Vec::new();
    // (Who holds the memory no level holds: `held`.)
    let holders;
    {
        let s = b.store.lock().unwrap_or_else(|e| e.into_inner());
        holders = held::text(&s, &mb);
        for st in s.map.values() {
            held += st.mem.len();
            if st.top {
                continue;
            }
            let class = usage_class(usage.get(&st.name).copied(), now);
            n[class].0 += 1;
            n[class].1 += st.mem.len();
            if class != 0 {
                unused.push((st.name, st.mem.len()));
            }
        }
        usage.retain(|name, _| s.map.contains_key(name));
        let mut recipes = RECIPES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = recipes.as_mut() {
            r.retain(|name, _| s.map.contains_key(name));
        }
    }
    // Of the unused ones with inputs kept (rehydrated), up to [`REHASHED`]:
    // whether those inputs are as they were (it could be made again), and
    // their MB; the share stands for the rest.
    let picked: Vec<(u64, u64, Vec<(u64, u64)>, u64)> = {
        let recipes = RECIPES.lock().unwrap_or_else(|e| e.into_inner());
        recipes
            .as_ref()
            .map(|r| unused.iter().filter_map(|&(name, len)| r.get(&name).map(|(ranges, hash)| (name, len, ranges.clone(), *hash))).collect())
            .unwrap_or_default()
    };
    let with_recipe = (picked.len(), picked.iter().map(|p| p.1).sum::<u64>());
    let mut same = (0usize, 0u64);
    let mut checked = 0usize;
    for (_, len, ranges, hash) in picked.iter().take(REHASHED) {
        checked += 1;
        if ranges_hash(ranges) == Some(*hash) {
            same.0 += 1;
            same.1 += len;
        }
    }
    let memory = super::sparse::card_bytes();
    format!(
        "; usage (MUD_RT_STRUCT_USAGE): bottom levels named in the last {} s {} ({:.1} MB), not named since {} ({:.1} MB), never named {} ({:.1} MB);          structure memory no level holds {:.1} MB; of the unused, rehydrated here {} ({:.1} MB), of them checked {} whose inputs are as they were {} ({:.1} MB)",
        USED_MS / 1000,
        n[0].0,
        mb(n[0].1),
        n[1].0,
        mb(n[1].1),
        n[2].0,
        mb(n[2].1),
        mb(memory.saturating_sub(held)),
        with_recipe.0,
        mb(with_recipe.1),
        checked,
        same.0,
        mb(same.1)
    ) + &holders
}

fn note_churn(title: u64, count: u32, table: &Table) {
    let mut bytes = vec![0u8; count as usize * inputs::INSTANCE_BYTES as usize];
    if !crate::host::read_into(title as *const u8, &mut bytes) {
        return;
    }
    let names: Vec<u64> = table.bytes.chunks_exact(16).take(table.entries as usize).map(|e| u64::from_le_bytes(e[..8].try_into().unwrap())).collect();
    let frame = crate::queue::title_presents();
    let mut c = CHURN.lock().unwrap_or_else(|e| e.into_inner());
    let c = c.get_or_insert_with(Default::default);
    if frame > c.frame {
        churn_frame(c);
        c.frame = frame;
    }
    for d in bytes.chunks_exact(64) {
        let blas = u64::from_le_bytes(d[56..64].try_into().unwrap());
        c.n[8] += 1;
        if blas == 0 {
            c.n[9] += 1;
            continue;
        }
        if names.binary_search(&blas).is_err() {
            c.n[10] += 1;
        }
        let reflected = d[51] & 0xD5 != 0;
        let f = |k: usize| f32::from_le_bytes(d[k..k + 4].try_into().unwrap());
        let object = c.now.entry(blas).or_default();
        object.reflected |= reflected;
        if object.at.len() < 4 {
            object.at.push([f(12), f(28), f(44)]);
        }
    }
}

/// The frame gathered is done: compared with the one before ([`churn_on`]).
fn churn_frame(c: &mut Churn) {
    let frame = c.frame;
    if !c.now.is_empty() && !c.before.is_empty() {
        c.n[0] += 1;
        c.n[1] += c.now.len() as u64;
        let grid = |of: &std::collections::HashMap<u64, ChurnObject>, not_in: &std::collections::HashMap<u64, ChurnObject>| {
            of.iter().filter(|(b, _)| !not_in.contains_key(b)).flat_map(|(_, o)| o.at.iter().map(|&p| churn_cell(p))).collect::<std::collections::HashSet<_>>()
        };
        let (came, went) = (grid(&c.now, &c.before), grid(&c.before, &c.now));
        for (&blas, object) in &c.now {
            if c.before.contains_key(&blas) {
                continue;
            }
            let back = c.seen.get(&blas).is_some_and(|&at| frame.saturating_sub(at) <= CHURN_BACK);
            let swapped = churn_near(&went, &object.at);
            c.n[2] += 1;
            c.n[4] += u64::from(back);
            c.n[5] += u64::from(object.reflected);
            c.n[7] += u64::from(object.reflected && back);
            c.n[11] += u64::from(swapped);
            c.n[13] += u64::from(back && !swapped);
        }
        for (&blas, object) in &c.before {
            if !c.now.contains_key(&blas) {
                c.n[3] += 1;
                c.n[6] += u64::from(object.reflected);
                c.n[12] += u64::from(churn_near(&came, &object.at));
            }
        }
    }
    if !c.now.is_empty() {
        for &blas in c.now.keys() {
            c.seen.insert(blas, frame);
        }
        if c.seen.len() > 1 << 20 {
            c.seen.retain(|_, at| frame.saturating_sub(*at) <= CHURN_BACK);
        }
        c.before = std::mem::take(&mut c.now);
    }
}

/// [`CHURN`]'s counts for the recorder's line, taken; empty with none.
fn churn_text() -> String {
    let mut c = CHURN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(c) = c.as_mut() else { return String::new() };
    let n = std::mem::take(&mut c.n);
    if n[0] == 0 && n[8] == 0 {
        return String::new();
    }
    format!(
        "; objects of each frame's top levels against the frame before (MUD_RT_CHURN): {} frames, {:.0} objects a frame, came {}, went {}, came back within {} frames {}; of the reflections' objects (mask & 0xD5) came {}, went {}, came back {}; instances {}, naming no bottom level {}, one the table does not have {}; came in the place of one that went (within {} units: a level of detail changed) {}, went with one coming in its place {}, came back not in another's place (gone for a while) {}",
        n[0],
        n[1] as f64 / n[0].max(1) as f64,
        n[2],
        n[3],
        CHURN_BACK,
        n[4],
        n[5],
        n[6],
        n[7],
        n[8],
        n[9],
        n[10],
        CHURN_NEAR,
        n[11],
        n[12],
        n[13]
    )
}

/// [`CONTRIBS`]' counts for the recorder's line, taken; empty with none.
fn contributions_text() -> String {
    let mut c = CONTRIBS.lock().unwrap_or_else(|e| e.into_inner());
    let Some((_, n)) = c.as_mut() else { return String::new() };
    let n = std::mem::take(n);
    if n[0] == 0 {
        return String::new();
    }
    format!(
        "; top levels against their build before (MUD_RT_CONTRIB_LOG): {} builds, {} objects in both, of them with another hit group contribution {}, another instance id {} ({} instances)",
        n[0], n[1], n[2], n[3], n[4]
    )
}

/// Notes a build of top level `name`: `count` instance descriptions at
/// title address `title`, read by the instances pass at `gpu`, against
/// `table`.
fn note_top(name: u64, title: u64, gpu: u64, count: u32, table: &Table) {
    let mut bytes = vec![0u8; count as usize * inputs::INSTANCE_BYTES as usize];
    if !crate::host::read_into(title as *const u8, &mut bytes) {
        return;
    }
    let names: Vec<u64> = table.bytes.chunks_exact(16).take(table.entries as usize).map(|e| u64::from_le_bytes(e[..8].try_into().unwrap())).collect();
    let (mut active, mut unbuilt) = (0u32, 0u32);
    for d in bytes.chunks_exact(64) {
        let blas = u64::from_le_bytes(d[56..64].try_into().unwrap());
        active += u32::from(blas != 0 && d[51] != 0);
        unbuilt += u32::from(blas != 0 && names.binary_search(&blas).is_err());
    }
    let all = fnv(bytes.iter().copied());
    let named = fnv(bytes.chunks_exact(64).flat_map(|d| d[51..52].iter().chain(&d[56..64]).copied().collect::<Vec<u8>>()));
    let entry = format!(
        "f{} {:04x}/{:04x} {active}/{count} {unbuilt} @{:04x} {:04x}",
        crate::frame::current(),
        all & 0xFFFF,
        named & 0xFFFF,
        title & 0xFFFF,
        gpu & 0xFFFF
    );
    let mut t = TOPS.lock().unwrap_or_else(|e| e.into_inner());
    let (tops, _) = t.get_or_insert_with(Default::default);
    let builds = tops.entry(name).or_default();
    if builds.len() < 256 {
        builds.push(entry);
    }
}

/// Notes that structure view `k` of program `hash` bound top level `name`
/// ([`top_log_on`]).
pub(crate) fn note_view(hash: &str, k: usize, name: u64) {
    let mut t = TOPS.lock().unwrap_or_else(|e| e.into_inner());
    let (_, views) = t.get_or_insert_with(Default::default);
    let set = views.entry(name).or_default();
    if set.len() < 16 {
        set.insert(format!("{}:{k}", &hash[..hash.len().min(4)]));
    }
}

/// Logs what [`note_top`] and [`note_view`] noted since the last call, a
/// line a top level name, and forgets it.
fn top_log_flush() {
    if !top_log_on() {
        return;
    }
    let Some((tops, views)) = TOPS.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    for (name, builds) in tops {
        let bound = views.get(&name).map_or_else(String::new, |v| v.iter().cloned().collect::<Vec<_>>().join(" "));
        tracing::info!(
            "host ray tracing: top level {name:#x} (bound by {bound}): {} builds: {}",
            builds.len(),
            builds.join(", ")
        );
    }
}

/// `MUD_RT_TOPS_MAP` (on unless `0`, 2026-12-10, speed): the structure
/// views the title's heaps make ([`shown`]: about 50 a frame, 11-26 us each
/// while driving, 0.57-1.31 ms a frame on its threads) and the slots shown
/// again find their top level in a map of the top levels alone, read under
/// a lock of its own, not the structure store's, which the builds on the
/// title's threads hold. The same answers. The walk A/B of 16:28 (330 s,
/// four phases each): structure views 0.19 ms a frame on the title's threads
/// without it, 0.02 with it, the frame time the same; with
/// `MUD_RT_BUILDS_IN_STREAM` the builds recorded in the stream 4.62 ms a
/// frame without it (the store's lock), 0.65 with it. With `MUD_AB` naming
/// it, on in its phases alone.
pub(crate) fn tops_map() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| std::env::var_os("MUD_RT_TOPS_MAP").is_none_or(|v| v != "0"));
    crate::ab::pick("MUD_RT_TOPS_MAP").unwrap_or(on)
}

/// `MUD_RT_CULL_ALL=1` (a test, off by default, 2026-12-10, the dark band's
/// return on a bridge in runs Test 13b and 14, where 60-67% of the
/// instances had culling off against 30-38% elsewhere): every instance's
/// D3D12 cull-disable flag is cleared (`super::passes::INSTANCES`), so the
/// rays that cull back faces (the distant shadow's) cull them on every
/// instance. Tells whether the band there is surfaces with culling off
/// shadowing themselves. With `MUD_AB` naming it, on in its phases alone.
pub(crate) fn cull_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_RT_CULL_ALL");
        if on {
            tracing::warn!("host ray tracing: every instance's cull-disable flag is cleared (MUD_RT_CULL_ALL)");
        }
        on
    });
    crate::ab::pick("MUD_RT_CULL_ALL").unwrap_or(on)
}

/// `MUD_RT_FLIP_WINDING=1` (a test, off by default, 2026-12-10, the dark
/// ring of the distant shadow): every instance of every top level has its
/// D3D12 front-counter-clockwise flag turned over (`super::passes::
/// INSTANCES`), so each triangle the queries saw as a front face is a back
/// face and the other way round: the culling of back faces (the distant
/// shadow's) and the hit kinds the bodies read turn over with it; the
/// positions copies' order stays. Tells whether our facing is the
/// console's.
pub(crate) fn flip_winding() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_RT_FLIP_WINDING");
        if on {
            tracing::warn!("host ray tracing: every instance's front-counter-clockwise flag is turned over (MUD_RT_FLIP_WINDING)");
        }
        on
    })
}

/// Which structures `MUD_RT_FAST_TRACE` builds for fast traces
/// ([`fast_trace`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FastTrace {
    /// None: the title's flags (unset or `0`, the default).
    Off,
    /// Top levels only (`top`, 2026-12-13).
    Top,
    /// Every level (`1`, any other value: as since 2026-12-10).
    All,
}

impl FastTrace {
    /// The mode for the switch's value `v` (`None`: unset). Pure.
    pub(crate) fn from_value(v: Option<&str>) -> FastTrace {
        match v.map(str::trim) {
            // (Unset: top levels, on by default since 2026-12-13 (the user tested them together and said: make those defaults).)
            None => FastTrace::Top,
            Some("0" | "off" | "") => FastTrace::Off,
            Some(v) if v.eq_ignore_ascii_case("top") || v.eq_ignore_ascii_case("tlas") => FastTrace::Top,
            Some(_) => FastTrace::All,
        }
    }

    /// Whether a structure of `top` is built for fast traces. Pure.
    pub(crate) fn applies(self, top: bool) -> bool {
        match self {
            FastTrace::Off => false,
            FastTrace::Top => top,
            FastTrace::All => true,
        }
    }
}

/// `MUD_RT_FAST_TRACE` (off by default): the structures are built for fast
/// traces ([`traced_flags`]) whatever build speed the title asks.
/// `1` (2026-12-10): every level. `top` (2026-12-13; ported from vodka's
/// `fast_trace_flags` in crates/larp-gpu/src/rt.rs, GPL-3.0, where it is
/// the default): top levels only, rebuilt each frame and crossed by every
/// ray, while the bottom levels keep the title's flags: on NVIDIA, bottom
/// levels built for fast traces grew 1.47 times and no longer fit the
/// title's fixed slots for their copies (vodka issue #66). Unset or `0`:
/// the title's flags, as before. Said once when on. With `MUD_AB` naming
/// it (2026-12-14, [`options`]): every level in its phases on, the
/// variable's mode in the others.
pub(crate) fn fast_trace() -> FastTrace {
    if options::fast_trace_phase() == Some(true) {
        return FastTrace::All;
    }
    fast_trace_env()
}

/// `MUD_RT_FAST_TRACE`'s mode as the variable says ([`fast_trace`]).
fn fast_trace_env() -> FastTrace {
    static MODE: OnceLock<FastTrace> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = FastTrace::from_value(std::env::var("MUD_RT_FAST_TRACE").ok().as_deref());
        match mode {
            FastTrace::Off => {}
            FastTrace::Top => tracing::info!("host ray tracing: top levels built for fast traces, bottom levels as the title asks (MUD_RT_FAST_TRACE=top)"),
            FastTrace::All => tracing::info!("host ray tracing: every structure built for fast traces (MUD_RT_FAST_TRACE)"),
        }
        mode
    })
}

/// The flags a structure is built and updated with for the title's `flags`:
/// with `fast` (the level's, [`fast_trace`]), fast trace (0x4) in place of fast build (0x8) or of
/// neither, where the title does not ask for the least memory (0x10): the
/// replaced programs' rays cross the structures each frame, the builds of
/// a frame cost 0.4 ms (run RT1). The same for a build and its updates (an
/// update must have its source's flags); what may be updated or compacted
/// (0x1, 0x2) stays the title's. Pure.
pub(crate) fn traced_flags_as(flags: u32, fast: bool) -> u32 {
    const FAST_TRACE: u32 = 0x4;
    const FAST_BUILD: u32 = 0x8;
    const LEAST_MEMORY: u32 = 0x10;
    if !fast || flags & LEAST_MEMORY != 0 {
        return flags;
    }
    (flags | FAST_TRACE) & !FAST_BUILD
}

/// [`traced_flags_as`] for a structure of `top` as the run asks
/// ([`fast_trace`]).
fn traced_flags(top: bool, flags: u32) -> u32 {
    traced_flags_as(flags, fast_trace().applies(top))
}

/// `MUD_RT_UPDATE_COMPACTED` (on unless `0`, 2026-12-10): the title's update
/// in place of a structure it compacted is made, in the compacted structure's
/// own bytes, where it was refused as larger than the room it has (run R18:
/// "larger than the range the title gave it" then "no host structure at the
/// source" for each later update: the structure gone from the rays, its
/// instances masked). D3D12 keeps what an update needs in a structure built
/// with ALLOW_UPDATE and compacted (the update checks the flag); larp makes
/// them the same way. `0`: refused, as before.
pub(crate) fn update_compacted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var_os("MUD_RT_UPDATE_COMPACTED").is_some_and(|v| v == "0"))
}

/// `MUD_RT_COPY_ONE=1` (2026-12-10, off by default): a bottom level's copy
/// of positions is written by one dispatch for all its geometries
/// ([`passes::TRIANGLES_ONE`]) instead of one a geometry, where its buffers
/// lie close enough together ([`one_table`]). The same bytes. Off: one a
/// geometry, as before.
pub(crate) fn copy_one() -> bool {
    // (A/B-able in every build, 2026-12-14: `MUD_AB=<s>,MUD_RT_COPY_ONE`;
    // the same bytes either way, decided per bottom level's copy.)
    if let Some(on) = options::copy_one_phase() {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_RT_COPY_ONE"))
}

/// Bottom levels whose copy took one dispatch, and those that took one a
/// geometry instead (their buffers too far apart), since the start.
static COPY_ONE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// What [`passes::TRIANGLES_ONE`] is given for one bottom level: its
/// geometries' table, the windows its vertices, indices and transforms are
/// read through (t0, t1, t2), the geometries and the triangles.
pub(crate) struct One {
    pub(crate) table: Vec<u8>,
    pub(crate) windows: [u64; 3],
    pub(crate) geometries: u32,
    pub(crate) total: u32,
}

/// [`One`] for `geometries` as the build takes them: each buffer's address
/// as a bias into the window at the lowest of that kind (on 16), which a
/// root view reads with a 32-bit offset. `None` where a geometry has no
/// vertex buffer, a bias would pass 2^31, or there are none.
pub(crate) fn one_table(geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC]) -> Option<One> {
    const REACH: u64 = 1 << 31;
    // Each geometry's (vertex, index, transform) addresses, 0 for none, and
    // its index size.
    let mut found = Vec::with_capacity(geometries.len());
    for d in geometries {
        // SAFETY: triangle descriptions (`inputs::geometry` makes only those).
        let t = unsafe { d.Anonymous.Triangles };
        let index_size = match t.IndexFormat {
            windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16_UINT => 2,
            windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT => 4,
            _ => 0,
        };
        if t.VertexBuffer.StartAddress == 0 {
            return None;
        }
        let ib = if index_size != 0 { t.IndexBuffer } else { 0 };
        found.push((t, index_size, [t.VertexBuffer.StartAddress, ib, t.Transform3x4]));
    }
    if found.is_empty() {
        return None;
    }
    let mut windows = [0u64; 3];
    for (k, window) in windows.iter_mut().enumerate() {
        let present = found.iter().map(|f| f.2[k]).filter(|&a| a != 0);
        // (A kind none has: the vertices' window, which nothing reads.)
        *window = present.clone().min().map_or(0, |a| a & !15);
        if *window != 0 && present.max().is_some_and(|a| a - *window >= REACH) {
            return None;
        }
    }
    if windows[1] == 0 {
        windows[1] = windows[0];
    }
    if windows[2] == 0 {
        windows[2] = windows[0];
    }
    let mut table = Vec::with_capacity(found.len() * passes::ONE_RECORD as usize);
    let mut first = 0u32;
    for ((t, index_size, at), d) in found.iter().zip(geometries) {
        let triangles = triangles_of(d);
        let bias = |k: usize| if at[k] == 0 { 0 } else { (at[k] - windows[k]) as u32 };
        let words = [
            triangles,
            first,
            t.VertexFormat.0 as u32,
            t.VertexBuffer.StrideInBytes as u32,
            t.VertexCount,
            bias(0),
            *index_size,
            bias(1),
            u32::from(at[2] != 0),
            bias(2),
            0,
            0,
        ];
        table.extend(words.iter().flat_map(|w| w.to_le_bytes()));
        first += triangles;
    }
    Some(One { table, windows, geometries: found.len() as u32, total: first })
}

/// The scratch a job's build needs.
fn scratch_of(job: &Job) -> u64 {
    if job.from.is_some() { job.info.UpdateScratchDataSizeInBytes } else { job.info.ScratchDataSizeInBytes }.max(256)
}

/// The post-build descriptions at `posts` (count, address): title address
/// and kind each.
fn posts((count, at): (u32, u64)) -> Vec<(u64, u32)> {
    // (Each description's 16 bytes in one read.)
    (0..u64::from(count.min(64)))
        .filter_map(|i| inputs::read::<[u32; 4]>(at + 16 * i).map(|post| (inputs::qword(&post, 0), post[2])))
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
    census(&bytes, table);
    let names: Vec<u64> = table.bytes.chunks_exact(16).take(table.entries as usize).map(|e| u64::from_le_bytes(e[..8].try_into().unwrap())).collect();
    bytes
        .chunks_exact(64)
        .map(|d| u64::from_le_bytes(d[56..64].try_into().unwrap()))
        .filter(|&blas| blas != 0 && names.binary_search(&blas).is_err())
        .count() as u64
}

/// The instances [`masked`] reads (one top level a second), by what their
/// flags byte (+55) and mask (+51) hold, as the title writes them (before
/// [`super::passes::INSTANCES`] cuts the flags): instances, D3D12's cull
/// disable (0x1), front counter-clockwise (0x2), force opaque (0x4), force
/// non-opaque (0x8), the title's 0x40 and 0x80, masks with 0x20 or 0x80 (the
/// distant shadow's 0xA0), masks with 0x10, masks 0, transforms that mirror
/// (the determinant of their 3x3 below 0); for the dark ring (2026-12-10).
static CENSUS: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];

/// Counts the 64-byte instance descriptions of `bytes` in [`CENSUS`], and
/// those 6d7f's masks take ([`REFLECTED`]) by what `table` has of them.
fn census(bytes: &[u8], table: &Table) {
    let names: Vec<u64> = table.bytes.chunks_exact(16).take(table.entries as usize).map(|e| u64::from_le_bytes(e[..8].try_into().unwrap())).collect();
    let mut r = [0u64; 5];
    let mut by_flags: BTreeMap<u32, u64> = BTreeMap::new();
    let mut n = [0u64; 11];
    for d in bytes.chunks_exact(64) {
        let (mask, flags) = (d[51], d[55]);
        n[0] += 1;
        for (k, bit) in [0x1u8, 0x2, 0x4, 0x8, 0x40, 0x80].into_iter().enumerate() {
            n[1 + k] += u64::from(flags & bit != 0);
        }
        n[7] += u64::from(mask & 0xA0 != 0);
        n[8] += u64::from(mask & 0x10 != 0);
        n[9] += u64::from(mask == 0);
        let m: [f32; 12] = std::array::from_fn(|k| f32::from_le_bytes([d[4 * k], d[4 * k + 1], d[4 * k + 2], d[4 * k + 3]]));
        let det = m[0] * (m[5] * m[10] - m[6] * m[9]) - m[1] * (m[4] * m[10] - m[6] * m[8]) + m[2] * (m[4] * m[9] - m[5] * m[8]);
        n[10] += u64::from(det < 0.0);
        // (6d7f's masks are 0xC5 or 0xD5.)
        if mask & 0xD5 != 0 {
            r[0] += 1;
            let blas = u64::from_le_bytes(d[56..64].try_into().unwrap());
            match names.binary_search(&blas) {
                _ if blas == 0 => r[1] += 1,
                Err(_) => r[2] += 1,
                Ok(k) => {
                    let copy = table.copies.get(4 * k..4 * k + 4).map_or(NONE, |c| u32::from_le_bytes(c.try_into().unwrap()));
                    if copy == NONE {
                        r[3] += 1;
                        let s = &table.held[k];
                        *by_flags.entry(s.flags | (u32::from(s.shared.load(Relaxed)) << 31)).or_default() += 1;
                    } else {
                        r[4] += 1;
                    }
                }
            }
        }
    }
    for (c, v) in CENSUS.iter().zip(n) {
        c.fetch_add(v, Relaxed);
    }
    for (c, v) in REFLECTED.iter().zip(r) {
        c.fetch_add(v, Relaxed);
    }
    let mut kinds = REFLECTED_KINDS.lock().unwrap_or_else(|e| e.into_inner());
    for (k, v) in by_flags {
        *kinds.entry(k).or_default() += v;
    }
}

/// Of the instances [`census`] reads that 6d7f's masks take (`& 0xD5`):
/// those, naming no bottom level, naming one the table lacks, one without a
/// copy of positions, one with (2026-12-10: 14-24% of its hits at sites 4
/// and 6 had no copy in run Test 13b).
static REFLECTED: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The bottom levels without a copy of [`REFLECTED`], by their build flags
/// (bit 31: a clone or compaction's, sharing its source's copy).
static REFLECTED_KINDS: Mutex<BTreeMap<u32, u64>> = Mutex::new(BTreeMap::new());

/// [`CENSUS`] for the recorder's line, taken; empty with none counted.
fn census_text() -> String {
    let n = CENSUS.each_ref().map(|a| a.swap(0, Relaxed));
    if n[0] == 0 {
        return String::new();
    }
    format!(
        "; instances looked at {} by flags: cull off {}, front counter-clockwise {}, opaque {}, non-opaque {}, 0x40 {}, 0x80 {}; masks with 0xA0 bits {}, with 0x10 {}, 0 {}; mirroring transforms {}{}",
        n[0], n[1], n[2], n[3], n[4], n[5], n[6], n[7], n[8], n[9], n[10], reflected_text()
    )
}

/// [`REFLECTED`] and [`REFLECTED_KINDS`] for [`census_text`], taken.
fn reflected_text() -> String {
    let r = REFLECTED.each_ref().map(|a| a.swap(0, Relaxed));
    let kinds = std::mem::take(&mut *REFLECTED_KINDS.lock().unwrap_or_else(|e| e.into_inner()));
    if r[0] == 0 {
        return String::new();
    }
    let kinds: Vec<String> = kinds
        .iter()
        .map(|(k, v)| format!("{:#x}{} {v}", k & 0x7FFF_FFFF, if k >> 31 != 0 { " shared" } else { "" }))
        .collect();
    format!(
        "; of them taken by the reflections' masks (& 0xD5) {}: naming none {}, not in the table {}, without a copy of positions {} [{}], with one {}",
        r[0],
        r[1],
        r[2],
        r[3],
        kinds.join(", "),
        r[4]
    )
}

/// `MUD_RT_EMPTY_INSTANCE` (on unless `0`, 2026-12-10): the top level bound
/// where nothing is built holds one instance, of a bottom level of one
/// triangle, with instance mask 0, which no ray includes: it is traced as a
/// structure with nothing to hit, but is not the structure of no instances
/// at all. The replaced programs hung the card on that one (runs R0-R8 of
/// 2026-12-09: every hang in the first frame where only it was bound, none
/// with `MUD_RT_SKIP_UNTIL_BUILT`); D3D12 allows it, the RX 7900 XTX's
/// driver may not walk it as expected. `0`: no instances, as before.
pub(crate) fn empty_instance() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var_os("MUD_RT_EMPTY_INSTANCE").is_some_and(|v| v == "0"))
}

/// The top level bound where nothing is built ([`empty_instance`]): its
/// memory, and the bottom level its one instance names (none without one).
pub(crate) struct Empty {
    top: Whole,
    _bottom: Option<Whole>,
}

impl Empty {
    fn resource(&self) -> &ID3D12Resource {
        self.top.resource()
    }
}

/// One triangle's vertices and one instance of mask 0 of the bottom level at
/// `bottom`, as the builds of [`empty_top`] read them: three float3, then
/// on 256 the instance (identity transform).
fn empty_inputs(bottom: u64) -> ([f32; 9], [u32; 16]) {
    // Far from the origin, where the title's camera-relative rays start: a
    // ray that took the instance in spite of its mask would still not reach
    // it (2026-12-10, the six-program miss hang of a standing A/B; it was
    // a unit triangle at the origin).
    const FAR: f32 = -1.0e6;
    let vertices = [FAR, FAR, FAR, FAR + 1.0, FAR, FAR, FAR, FAR + 1.0, FAR];
    let mut instance = [0u32; 16];
    for r in 0..3 {
        instance[r * 4 + r] = 1.0f32.to_bits();
    }
    // Instance id 0, mask 0 (dword 12); no contribution, no flags (13).
    instance[14] = bottom as u32;
    instance[15] = (bottom >> 32) as u32;
    (vertices, instance)
}

/// The empty top level ([`Empty`]), built once on a queue of its own and
/// waited for: no instances, or with [`empty_instance`] one of mask 0.
fn empty_top(device: &ID3D12Device, device5: &ID3D12Device5) -> Option<Empty> {
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    let one = empty_instance();
    let sizes = |inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS| {
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        // SAFETY: inputs whose descriptions live through the call.
        unsafe { device5.GetRaytracingAccelerationStructurePrebuildInfo(inputs, &mut info) };
        info
    };
    // With one instance: the triangle and the instance in upload memory
    // (which the builds read in place), and the bottom level.
    let host = crate::host::host()?;
    let (upload, cpu) = if one { host.upload_buffer(512)? } else { host.upload_buffer(256)? };
    // SAFETY: a live upload buffer.
    let upload_gpu = unsafe { upload.GetGPUVirtualAddress() };
    let geometry = [D3D12_RAYTRACING_GEOMETRY_DESC {
        Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
        Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
        Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
            Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                Transform3x4: 0,
                IndexFormat: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN,
                VertexFormat: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32_FLOAT,
                IndexCount: 0,
                VertexCount: 3,
                IndexBuffer: 0,
                VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE { StartAddress: upload_gpu, StrideInBytes: 12 },
            },
        },
    }];
    let bottom_inputs = inputs::host_inputs(false, 0, 1, &geometry, 0);
    let (bottom, bottom_info) = if one {
        let info = sizes(&bottom_inputs);
        let made = Whole::new(device, info.ResultDataMaxSizeInBytes.max(256), D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE, Class::Work)?;
        crate::host::name(made.resource(), || "host ray tracing: the empty top level's bottom level".to_owned());
        (Some(made), info)
    } else {
        (None, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default())
    };
    // SAFETY: a live buffer.
    let bottom_gpu = bottom.as_ref().map_or(0, |b| unsafe { b.resource().GetGPUVirtualAddress() });
    let (vertices, instance) = empty_inputs(bottom_gpu);
    // SAFETY: the upload buffer's mapping holds 512 bytes with one instance,
    // 256 without (the vertices alone).
    unsafe {
        std::ptr::copy_nonoverlapping(vertices.as_ptr().cast::<u8>(), cpu, 36);
        if one {
            std::ptr::copy_nonoverlapping(instance.as_ptr().cast::<u8>(), cpu.add(256), 64);
        }
    }
    let inputs = if one { inputs::host_inputs(true, 0, 1, &[], upload_gpu + 256) } else { inputs::host_inputs(true, 0, 0, &[], 0) };
    let info = sizes(&inputs);
    let structure = Whole::new(device, info.ResultDataMaxSizeInBytes.max(256), D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE, Class::Work)?;
    let scratch_len = info.ScratchDataSizeInBytes.max(bottom_info.ScratchDataSizeInBytes).max(256);
    let scratch = Whole::new(device, scratch_len, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, Class::Work)?;
    crate::host::name(structure.resource(), || "host ray tracing: the empty top level".to_owned());
    // SAFETY: objects of our own on the host device; the work is waited for.
    let built = unsafe {
        (|| -> windows::core::Result<bool> {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList4 = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
            if let Some(bottom) = &bottom {
                let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                    DestAccelerationStructureData: bottom.resource().GetGPUVirtualAddress(),
                    Inputs: bottom_inputs,
                    SourceAccelerationStructureData: 0,
                    ScratchAccelerationStructureData: scratch.resource().GetGPUVirtualAddress(),
                };
                list.BuildRaytracingAccelerationStructure(&desc, None);
                // (The top level's build reads it and takes the scratch.)
                work::uav_barrier(&list);
            }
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
    // (The upload buffer is read by the builds alone, which have run.)
    drop(upload);
    // SAFETY: a live buffer.
    let gpu = unsafe { structure.resource().GetGPUVirtualAddress() };
    tracing::info!(
        bytes = info.ResultDataMaxSizeInBytes,
        at = format_args!("{gpu:#x}"),
        one_instance = one,
        "host ray tracing: the empty top level is built ({}; a committed buffer in the structures' state, built on a \
         queue of its own and waited for before anything can bind it; MUD_RT_EMPTY_INSTANCE)",
        if one { "one instance of mask 0, which no ray includes" } else { "no instances" }
    );
    Some(Empty { top: structure, _bottom: bottom })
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
    let waited = super::spent::time(super::spent::Part::ListWait);
    let Some(this) = crate::list::thin::for_external(list as crate::object::This) else { return };
    drop(waited);
    let _timed = super::spent::time(super::spent::Part::Builds);
    crate::list::with_state(this, |host, state| {
        let Some(rec) = TitleRec::new(host) else { return };
        // (Timed by kind inside, `work::timed`: one pair around it all would
        // count the same card time twice in the work of ours.)
        f(&rec);
        // (`MUD_RT_SLAB_MOVE`: structures moved out of sparse slabs.)
        if let Some(b) = ready() {
            b.moves(&rec);
        }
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
            // (Its 80 bytes in one read: the destination, the source at
            // +0x20, the post-build count at +0x30 and pointer at +0x38.)
            let raw = inputs::read::<[u32; inputs::BATCHED_BYTES as usize / 4]>(d)?;
            let dest = inputs::qword(&raw, 0);
            Some(Ask {
                dest,
                inputs: d + 8,
                source: inputs::qword(&raw, 8),
                posts: (raw[inputs::POSTBUILD_COUNT_AT as usize / 4], inputs::qword(&raw, inputs::POSTBUILD_AT as usize / 4)),
                // (The arena's lock is the title's: asked here, with no lock
                // of ours held.)
                room: Room::at(dest),
            })
        })
        .collect();
    let went = in_stream(list, || kept(&asks), {
        let asks = asks.clone();
        move |rec| b.record(rec, &asks, false)
    });
    if !went {
        on_list(list, |rec| b.record(rec, &asks, false));
    }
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
            let dest = inputs::read::<u64>(d)?;
            Some(Ask { dest, inputs: d + 8, source: 0, posts: (0, 0), room: Room::at(dest) })
        })
        .collect();
    let went = in_stream(list, || kept(&asks), {
        let asks = asks.clone();
        move |rec| b.record(rec, &asks, true)
    });
    if !went {
        on_list(list, |rec| b.record(rec, &asks, true));
    }
    tick(b);
    0
}

/// In place of the builder's copy.
pub fn copy(this: usize, list: usize, dest: u64, source: u64, mode: u32, dll: CopyFn) {
    let Some(b) = ready() else { return dll(this, list, dest, source, mode) };
    // (The arena first, with no lock of ours held.)
    let room = Room::at(dest);
    // (A copy reads no description of the title's.)
    if !in_stream(list, inputs::Snapshot::default, move |rec| b.copy(rec, dest, source, mode, room)) {
        on_list(list, |rec| b.copy(rec, dest, source, mode, room));
    }
    tick(b);
}

/// `MUD_RT_BUILDS_IN_STREAM=1` (off by default, 2026-12-10): the builder's
/// calls are recorded where they stand among the title list's calls, when
/// our threads translate the list up to them ([`in_stream`]), and the
/// title's thread goes on at once. Off: the title's thread waits for our
/// threads to translate the list so far and records them itself
/// ([`on_list`]), as before: run P1 waited 0.9 to 2.1 ms a frame there (the
/// longest wait 3.4 to 8.7 ms) and recorded for 1.8 to 7 ms a frame (the
/// longest 2.6 to 8.9 ms), on the title's thread.
///
/// What a build reads of the title's descriptions is read at the call and
/// kept ([`kept`]); the title's buffers are read on the card as before. The
/// structures are named when a list is translated, not at the call: a list
/// translated before another the title recorded earlier may bind a top
/// level the other builds as not built yet (the recorder's "none built").
pub(crate) fn in_stream_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| crate::switch::on("MUD_RT_BUILDS_IN_STREAM"));
    // (A/B-able in release builds too: each builder call is recorded one
    // way or the other on its own, 2026-12-10, plan Q4.)
    crate::ab::pick("MUD_RT_BUILDS_IN_STREAM").unwrap_or(on)
}

/// Builder calls since the line recorded in the stream, and at the call
/// where they could not be, and the bytes of descriptions kept for them
/// (`MUD_RT_BUILDS_IN_STREAM`).
static STREAMED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// What the builds of `asks` read of the title's descriptions now.
fn kept(asks: &[Ask]) -> inputs::Snapshot {
    let _timed = super::spent::time(super::spent::Part::Kept);
    inputs::capture(|| {
        for ask in asks {
            inputs::touch(ask.inputs);
            let _ = posts(ask.posts);
        }
    })
}

/// With [`in_stream_on`]: `record` put among title list `list`'s calls
/// where the title stands, made on our list when our threads translate the
/// list up to it with the title's descriptions as `snapshot` read them at
/// the call. Whether it went there (else the caller records at once).
fn in_stream(list: usize, snapshot: impl FnOnce() -> inputs::Snapshot, record: impl FnOnce(&dyn Rec) + Send + 'static) -> bool {
    if !in_stream_on() {
        return false;
    }
    let snapshot = Arc::new(snapshot());
    STREAMED[2].fetch_add(snapshot.bytes() as u64, Relaxed);
    let call: crate::list::thin::HostCall = Box::new(move |back| {
        let _timed = super::spent::time(super::spent::Part::Builds);
        inputs::with_snapshot(&snapshot, || {
            crate::list::with_state(back, |host, state| {
                let Some(rec) = TitleRec::new(host) else { return };
                record(&rec);
                if let Some(b) = ready() {
                    b.moves(&rec);
                }
                state.external_compute();
            });
        });
    });
    let went = crate::list::thin::host_call(list as crate::object::This, call).is_ok();
    STREAMED[usize::from(!went)].fetch_add(1, Relaxed);
    went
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
    let _timed = super::spent::time(super::spent::Part::Ends);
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
    let _timed = super::spent::time(super::spent::Part::SizeCopies);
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
///
/// `MUD_RT_BIND_EMPTY=1`: always the empty top level. `MUD_RT_BIND_RAN=1`:
/// the empty one too while the list that first built the top level there
/// has not run, unless `list` itself recorded that build.
pub(crate) fn bind(list: &crate::host::HostList, name: u64) -> Option<Bound> {
    let b = ready()?;
    Some(b.bound(name, work::list_key(list), BindRule::now(), |s| {
        list.defer_host(move || {
            let _ = &s;
        });
    }))
}

/// [`bind`] of the empty top level whatever is named (`MUD_RT_MISS_ONLY`,
/// `super::bind`): every ray traced there misses. Counted as forced.
pub(crate) fn bind_empty(list: &crate::host::HostList) -> Option<Bound> {
    let b = ready()?;
    Some(b.bound(0, work::list_key(list), BindRule { empty: true, ran: false }, |_| {}))
}

impl Builder {
    /// [`bind`] for a builder, on the list `key` ([`Rec::key`]) under `rule`:
    /// `hold` keeps the host top level found. Why the empty top level was
    /// given is counted ([`empty_why`]).
    pub(crate) fn bound(&self, name: u64, key: usize, rule: BindRule, hold: impl FnOnce(Arc<Structure>)) -> Bound {
        let pool = positions_pool().unwrap_or(0);
        let empty = |why: usize| {
            EMPTY_WHY[why].fetch_add(1, Relaxed);
            Bound { gpu: self.empty_gpu(), array: pool, host: false }
        };
        if rule.empty {
            return empty(2);
        }
        match self.structure(name).filter(|s| s.top) {
            Some(s) if rule.ran && !s.ran.load(Acquire) && !built_on(key, s.name) => empty(1),
            Some(s) => {
                let bound = Bound { gpu: s.gpu(), array: s.array.as_ref().map_or(pool, |a| a.gpu()), host: true };
                hold(s);
                bound
            }
            None => empty(0),
        }
    }

    /// [`shown`] for a builder (`MUD_RT_BIND_EMPTY=1`: the empty top level).
    pub(crate) fn shown(&self, name: u64) -> (u64, Option<Arc<Structure>>) {
        if bind_empty_on() {
            return (self.empty_gpu(), None);
        }
        let found = if tops_map() {
            self.tops.read().unwrap_or_else(|e| e.into_inner()).get(&name).cloned()
        } else {
            self.structure(name)
        };
        match found.filter(|s| s.top && s.ran.load(Acquire)) {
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

/// [`shown`] of each of `names`, in order, the structures looked up under
/// one lock.
pub(crate) fn shown_all(names: &[u64]) -> Option<Vec<(u64, Option<Arc<Structure>>)>> {
    Some(ready()?.shown_all(names))
}

/// The title addresses of the top levels alive, at most `most`, lowest
/// first (`MUD_RT_WALKER_ROOTS`: where a walk of the title's own begins).
/// Empty with the builds not answering.
pub(crate) fn top_names(most: usize) -> Vec<u64> {
    let Some(b) = ready() else { return Vec::new() };
    let mut names: Vec<u64> = b.tops.read().unwrap_or_else(|e| e.into_inner()).keys().copied().collect();
    names.sort_unstable();
    names.truncate(most);
    names
}

impl Builder {
    /// [`shown_all`] for a builder.
    pub(crate) fn shown_all(&self, names: &[u64]) -> Vec<(u64, Option<Arc<Structure>>)> {
        let empty = self.empty_gpu();
        if bind_empty_on() {
            return names.iter().map(|_| (empty, None)).collect();
        }
        let pick = |found: Option<&Arc<Structure>>| match found.filter(|s| s.top && s.ran.load(Acquire)) {
            Some(s) => (s.gpu(), Some(s.clone())),
            None => (empty, None),
        };
        if tops_map() {
            let tops = self.tops.read().unwrap_or_else(|e| e.into_inner());
            return names.iter().map(|name| pick(tops.get(name))).collect();
        }
        let s = self.store();
        names.iter().map(|name| pick(s.map.get(name))).collect()
    }
}

/// The empty top level's card address.
pub(crate) fn empty_gpu() -> Option<u64> {
    ready().map(Builder::empty_gpu)
}

/// Who holds the structure memory no level holds (`MUD_RT_STRUCT_USAGE`).
mod held;

/// Build options that change while the title runs (2026-12-14).
mod options;

#[cfg(test)]
pub(crate) mod tests;
