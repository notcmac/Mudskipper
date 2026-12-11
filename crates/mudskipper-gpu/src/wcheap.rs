//! The title's write-combined heap (`MUD_FINALS`): a buffer there is final
//! from the end of a write of the title's to the next one (`crate::finals`,
//! class [`Class::WcHeap`]), and a buffer only the GPU writes is the GPU's
//! from its creation to its release ("taken"). Ported from larp (cnf-amd
//! 2026.12.05-amd-4.2, `larp-gpu/src/wcheap.rs`, GPL-3.0-or-later),
//! without larp's buffer objects (`bufobj`) and readback objects, which
//! stay mirrored here as before.
//!
//! **What the title says.** A buffer lies in the heap when its creator's
//! cpu_kind (mem_flags & 3) is 0 or 1 and `gbuf_create_resource` allocated
//! its memory (mem_flags bit 2 says so). Every CPU write to such a buffer
//! is inside a window that ends at `tex_unlock`: a `gbuf_ring_lock_write`
//! or a `tex_lock` window, or the initial-data copy inside
//! `gbuf_create_resource`. The unlock carries the whole locked range. A
//! buffer's memory goes back to the heap through `gbuf_release_parts`,
//! which names it.
//!
//! **What is done with it.** `apps/mudskipper` `hooks.rs` detours those
//! functions (`mudskipper_game::hooks`, per build), keeping each as it was.
//! A write lock opened over the heap ends what is final there and is noted
//! open ([`locked`]); its unlock ([`unlocking`]) makes the locked part of
//! the buffer final with a new generation, if the lock was seen open, it
//! was a write lock (mode 2) and this was its last opener. A creation with
//! initial data makes the buffer final ([`created`]); one without, and a
//! release ([`released`]), end what is final there. Only ranges in the
//! heap's reservation ([`title_memory_wc_heap`]) are touched.
//!
//! **Buffers the GPU writes.** A buffer `gbuf_create_resource` allocates
//! in the heap with the unordered-access bind (0x80) or a copy-destination
//! bind (0x104, 0x108), that is not a readback ring (bit 2 of the GPU's
//! kind, `(mem_flags >> 3) & 2`) and not a ring member (made inside
//! `gbuf_ring_fill`), is the GPU's from its creation to its release, as the
//! render-target pool is (`crate::watch::gpu_only`, `MUD_GPU_ONLY`): its
//! host copy is never refreshed from title memory, and what shaders write
//! there is not compared or written back. So are the members with that bind
//! of the rings made inside the four functions [`taken_rings_making`] is
//! told of (larp's reading of the title: no CPU code reads them). It is
//! taken where the layer registers its resource inside the title's
//! creation ([`registering`], from `crate::shadow::register`), so no copy
//! of it is made before. Its initial data, and the whole buffer at the
//! close of each write lock on it, go up from title memory to its copy
//! ahead of the next submission ([`Taken::sends`], `crate::shadow`). Its
//! release gives the range back and lets the copy go.
//!
//! **Readback objects** (`MUD_READBACK_EVENTS`, `crate::readbacks`): with
//! that switch the detours are placed without `MUD_FINALS` too, and the
//! readback rings of this heap and of the coherent heaps are taken as well
//! ([`registering`]); everything else here then needs `MUD_FINALS`.
//!
//! **Without final ranges** (`MUD_HOME_GPU=1`, `crate::home`): a buffer the
//! take's rule holds for is not taken but claimed ([`registering`]): what
//! shaders write in it stays on the card (never declared, compared or
//! landed), while the title's writes go up as to any copy (the write watch,
//! the guards). The detours are placed for it, and for the census of
//! `MUD_HOME_CENSUS` ([`detours_wanted`]), which is told every creation and
//! release.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};

use crate::finals::{Class, Ended};

// ----- The heap's reservation -----

/// The write-combined heap's reservations.
static WC_HEAPS: RwLock<Vec<(usize, usize)>> = RwLock::new(Vec::new());
/// Whether [`WC_HEAPS`] holds any range.
static ANY_WC_HEAP: AtomicBool = AtomicBool::new(false);

/// The title reserved `[at, at + len)` for its write-combined heap
/// (`mudskipper_hle`'s `XMemVirtualAlloc`, by its kind, flags and
/// protection). Noted only with `MUD_FINALS`, `MUD_READBACK_EVENTS`,
/// `MUD_HOME_GPU` or `MUD_HOME_CENSUS` ([`detours_wanted`]).
pub fn title_memory_wc_heap(at: usize, len: usize) {
    if !detours_wanted() || len == 0 {
        return;
    }
    let mut heaps = WC_HEAPS.write().unwrap_or_else(|e| e.into_inner());
    if heaps.iter().any(|&(b, n)| b <= at && at + len <= b + n) {
        return;
    }
    heaps.push((at, len));
    ANY_WC_HEAP.store(true, Relaxed);
    tracing::info!(
        at = format_args!("{at:#x}"),
        mb = len >> 20,
        "write-combined heap: its reservation (its buffers' final ranges, MUD_FINALS)"
    );
}

/// Whether all of `[at, at + len)` lies in the write-combined heap's
/// reservation; a `len` of 0 asks about the byte at `at`.
fn in_wc_heap(at: usize, len: usize) -> bool {
    if !ANY_WC_HEAP.load(Relaxed) {
        return false;
    }
    let end = at.saturating_add(len.max(1));
    WC_HEAPS.read().unwrap_or_else(|e| e.into_inner()).iter().any(|&(base, n)| base <= at && end <= base + n)
}

/// Whether the byte at `at` lies in the write-combined heap (for
/// `crate::home`'s census).
pub(crate) fn in_heap(at: usize) -> bool {
    in_wc_heap(at, 0)
}

/// Whether any of `[at, at + len)` lies in the write-combined heap.
fn meets_wc_heap(at: usize, len: usize) -> bool {
    if !ANY_WC_HEAP.load(Relaxed) {
        return false;
    }
    let end = at.saturating_add(len.max(1));
    WC_HEAPS.read().unwrap_or_else(|e| e.into_inner()).iter().any(|&(base, n)| base < end && at < base + n)
}

// ----- The switches -----

/// `MUD_FINALS`: everything here but the readback objects. (In this crate's
/// tests on, as it was before them, unless a test turns it off on its
/// thread.)
fn finals() -> bool {
    #[cfg(test)]
    return !tests::FINALS_OFF.with(Cell::get);
    #[cfg(not(test))]
    crate::finals::on()
}

/// `MUD_READBACK_EVENTS`: readback objects are taken. (In this crate's
/// tests as a test asks on its thread.)
fn readbacks_on() -> bool {
    #[cfg(test)]
    return tests::READBACKS.with(Cell::get);
    #[cfg(not(test))]
    crate::readbacks::on()
}

/// `MUD_HOME_GPU` (`crate::home`): buffers the take's rule holds for are
/// claimed, their shader writes left on the card, without final ranges.
/// (In this crate's tests as a test asks on its thread.)
fn home_claims() -> bool {
    #[cfg(test)]
    return tests::HOME.with(Cell::get);
    #[cfg(not(test))]
    crate::home::gpu_wanted()
}

/// `MUD_HOME_GPU_WIDE` (`crate::home`): unordered-access buffers outside the
/// heap are claimed too. (In this crate's tests as a test asks on its
/// thread.)
fn home_wide_claims() -> bool {
    #[cfg(test)]
    return tests::WIDE.with(Cell::get);
    #[cfg(not(test))]
    crate::home::wide_wanted()
}

/// Whether the title's creations, locks and releases are wanted here: for
/// final ranges (`MUD_FINALS`), readback objects (`MUD_READBACK_EVENTS`),
/// the GPU's buffers without final ranges (`MUD_HOME_GPU`) or the census
/// (`MUD_HOME_CENSUS`). `apps/mudskipper` places its detours by this.
pub fn detours_wanted() -> bool {
    crate::finals::on() || crate::readbacks::on() || crate::home::wanted()
}

// ----- Taken buffers -----

/// A buffer the GPU has alone: its end, and how often its title bytes were
/// to go up whole (its creation with initial data counts one; each close of
/// a write lock on it one more). A copy that sent fewer sends it whole at
/// its next refresh (`crate::shadow`).
pub(crate) struct Taken {
    pub(crate) end: usize,
    pub(crate) sends: AtomicU64,
}

/// Taken buffers by start; they never overlap.
static TAKEN: RwLock<BTreeMap<usize, Arc<Taken>>> = RwLock::new(BTreeMap::new());
static ANY_TAKEN: AtomicBool = AtomicBool::new(false);
/// For the FINALS line: taken now and their bytes; whole sends since the
/// line before.
static TAKEN_NOW: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static TAKEN_SENDS: AtomicU64 = AtomicU64::new(0);

/// Taken buffers now, their bytes, and whole sends asked since the last
/// call (`crate::finals::line`).
pub(crate) fn taken_counts() -> (u64, u64, u64) {
    (TAKEN_NOW[0].load(Relaxed), TAKEN_NOW[1].load(Relaxed), TAKEN_SENDS.swap(0, Relaxed))
}

/// Taken buffers now and their bytes (`crate::home`'s line; the FINALS
/// line's sends left as they are).
pub(crate) fn taken_now() -> (u64, u64) {
    (TAKEN_NOW[0].load(Relaxed), TAKEN_NOW[1].load(Relaxed))
}

/// Read locks the title took on taken buffers since the start (must be 0).
pub(crate) fn read_locks_taken() -> u64 {
    READ_LOCKS_TAKEN.load(Relaxed)
}

/// Creations of the title's told since the start (0: its hooks not placed).
static CREATIONS: AtomicU64 = AtomicU64::new(0);

/// [`CREATIONS`].
pub(crate) fn creations_seen() -> u64 {
    CREATIONS.load(Relaxed)
}

fn taken_map() -> std::sync::RwLockReadGuard<'static, BTreeMap<usize, Arc<Taken>>> {
    TAKEN.read().unwrap_or_else(|e| e.into_inner())
}

/// The taken buffer that is exactly `[start, end)`, for a copy of it
/// (`crate::shadow::Shadow`).
pub(crate) fn taken_exact(start: usize, end: usize) -> Option<Arc<Taken>> {
    if !ANY_TAKEN.load(Relaxed) {
        return None;
    }
    taken_map().get(&start).filter(|t| t.end == end).cloned()
}

/// The taken buffers sharing a byte with `[from, to)`, by start.
fn taken_meeting(map: &BTreeMap<usize, Arc<Taken>>, from: usize, to: usize) -> Vec<usize> {
    let before = map.range(..from).next_back().filter(|(_, t)| t.end > from).map(|(&s, _)| s);
    before.into_iter().chain(map.range(from..to).map(|(&s, _)| s)).collect()
}

/// `[start, start + len)` is the GPU's from now on, unless some of it is
/// already (taken, or the render-target pool's). `sends`: 1 if title memory
/// holds bytes for it (initial data), else 0.
fn take(start: usize, len: usize, sends: u64) -> bool {
    let end = start + len;
    if crate::watch::gpu_only(start, end) {
        return false;
    }
    let mut map = TAKEN.write().unwrap_or_else(|e| e.into_inner());
    if !taken_meeting(&map, start, end).is_empty() {
        return false;
    }
    map.insert(start, Arc::new(Taken { end, sends: AtomicU64::new(sends) }));
    ANY_TAKEN.store(true, Relaxed);
    TAKEN_NOW[0].fetch_add(1, Relaxed);
    TAKEN_NOW[1].fetch_add(len as u64, Relaxed);
    crate::home::take_changed(true);
    true
}

/// The taken buffer at `start` is not the GPU's any longer: its copy is let
/// go (lists that hold it keep it). Whether there was one.
fn untake(start: usize) -> bool {
    let Some(gone) = TAKEN.write().unwrap_or_else(|e| e.into_inner()).remove(&start) else {
        return false;
    };
    TAKEN_NOW[0].fetch_sub(1, Relaxed);
    TAKEN_NOW[1].fetch_sub((gone.end - start) as u64, Relaxed);
    crate::home::take_changed(false);
    crate::shadow::let_go_taken(start as u64, gone.end as u64);
    // A readback object's name goes with its take.
    crate::readbacks::released(start);
    true
}

/// The taken buffer at `start` goes up whole from title memory ahead of the
/// next submission (a CPU write found in a readback object).
fn send_whole(start: usize) {
    if let Some(taken) = taken_map().get(&start) {
        taken.sends.fetch_add(1, Relaxed);
        TAKEN_SENDS.fetch_add(1, Relaxed);
    }
}

// ----- The title's creations -----

/// What the title's creation of a buffer under way on this thread says
/// ([`creating`]), and what was taken inside it.
#[derive(Clone, Copy)]
struct Creating {
    bind: u16,
    mem_flags: u16,
    /// The creation allocates the memory (from the heap for cpu_kind 0/1).
    allocates: bool,
    initial_data: bool,
    /// Inside `gbuf_ring_fill`: a ring member.
    ring: bool,
    /// Inside the creation of rings whose members are taken.
    taken_ring: bool,
    /// The resource the layer registered inside it: (start, bytes), and
    /// whether it was taken.
    registered: Option<(usize, usize, bool)>,
}

thread_local! {
    static CREATING: Cell<Option<Creating>> = const { Cell::new(None) };
    /// `gbuf_ring_fill` calls open on this thread.
    static RING_DEPTH: Cell<u32> = const { Cell::new(0) };
    /// Calls open on this thread of the functions that make the rings whose
    /// members are taken.
    static TAKEN_RING_DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// `gbuf_ring_fill` begins (`entering`) or ends on this thread: the buffers
/// made between are ring members.
pub fn ring_filling(entering: bool) {
    RING_DEPTH.with(|d| d.set(if entering { d.get() + 1 } else { d.get().saturating_sub(1) }));
}

/// A function that makes rings whose members are taken begins
/// (`entering`) or ends on this thread: the ring members with a GPU-write
/// bind made between are taken as the GPU's.
pub fn taken_rings_making(entering: bool) {
    TAKEN_RING_DEPTH.with(|d| d.set(if entering { d.get() + 1 } else { d.get().saturating_sub(1) }));
}

/// The bind flags the take is for: unordered access, or a copy destination.
fn take_bind(bind: u16) -> bool {
    bind & 0x80 != 0 || bind == 0x104 || bind == 0x108
}

/// `gbuf_create_resource` is about to run for a buffer with these bind
/// flags and mem_flags; `allocates`: its init has no memory, so it
/// allocates; `initial_data`: it copies initial data in.
pub fn creating(bind: u16, mem_flags: u16, allocates: bool, initial_data: bool) {
    let ring = RING_DEPTH.with(Cell::get) > 0;
    let taken_ring = ring && TAKEN_RING_DEPTH.with(Cell::get) > 0;
    CREATIONS.fetch_add(1, Relaxed);
    CREATING.with(|c| {
        c.set(Some(Creating { bind, mem_flags, allocates, initial_data, ring, taken_ring, registered: None }))
    });
}

/// The layer registers a buffer resource over `[start, start + len)`
/// (`crate::shadow::register`): if it is the buffer the title is creating
/// on this thread and the take's rule holds, the range is the GPU's from
/// now on.
pub(crate) fn registering(start: usize, len: usize) {
    let Some(mut c) = CREATING.with(Cell::get) else { return };
    if c.registered.is_some() {
        return;
    }
    // A readback object (`crate::readbacks`, `MUD_READBACK_EVENTS`), in
    // either heap: the readback mark and the unordered-access bind, memory
    // the creation allocated. Its title bytes go up once, when its copy is
    // made.
    if readbacks_on()
        && c.allocates
        && c.bind & 0x80 != 0
        && (c.mem_flags >> 3) & 2 != 0
        && c.mem_flags & 0x1F80 != 0x980
        && len > 0
    {
        let coherent = crate::reservations::in_coherent(start, len);
        if (coherent || in_wc_heap(start, len)) && take(start, len, 1) {
            c.registered = Some((start, len, true));
            CREATING.with(|cell| cell.set(Some(c)));
            crate::readbacks::created(start, len, coherent);
            crate::home::created(start, len, c.bind, c.mem_flags, c.ring, false, true);
            return;
        }
    }
    // The take's rule (larp's reading of the title): memory the creation
    // allocated from the write-combined heap, for the GPU to write, not a
    // texture, not a readback ring, not a ring member but those of the rings
    // whose members are taken. With final ranges (`MUD_FINALS`) such a
    // buffer is taken, the GPU's alone; without them, with `MUD_HOME_GPU`,
    // only what its shaders write stays on the card (`crate::home::claim`):
    // the title's writes still go up as to any copy. The census counts by
    // the rule either way.
    let rule = c.allocates
        && take_bind(c.bind)
        && c.mem_flags & 3 <= 1
        && c.mem_flags & 0x1F80 != 0x980
        && len > 0
        && in_wc_heap(start, len)
        && (!c.ring || c.taken_ring)
        && (c.mem_flags >> 3) & 2 == 0;
    let taken = rule && finals() && take(start, len, u64::from(c.initial_data));
    // `MUD_HOME_GPU_WIDE`: an unordered-access buffer outside the heap (in
    // memory the title gives the creation), but not in a coherent heap (the
    // CPU reads what lies there) and not of a CPU-reading kind, with the
    // rule's other exclusions.
    let wide = !rule
        && home_wide_claims()
        && c.bind & 0x80 != 0
        && c.mem_flags & 3 <= 1
        && c.mem_flags & 0x1F80 != 0x980
        && len > 0
        && !in_wc_heap(start, len)
        && !crate::reservations::in_coherent(start, len)
        && (!c.ring || c.taken_ring)
        && (c.mem_flags >> 3) & 2 == 0;
    let homed = !taken
        && home_claims()
        && (rule || wide)
        && crate::home::claim(start, len, c.bind, c.mem_flags, wide);
    if !homed {
        // (A claim over this memory whose release was not seen ends.)
        crate::home::unclaim_meeting(start, len);
    }
    c.registered = Some((start, len, taken));
    CREATING.with(|cell| cell.set(Some(c)));
    crate::home::created(start, len, c.bind, c.mem_flags, c.ring, rule || wide, taken || homed);
}

/// `gbuf_create_resource` returned (`ok`: it succeeded) on this thread: a
/// take inside a creation that failed is given back.
pub fn create_ended(ok: bool) {
    let Some(c) = CREATING.with(Cell::take) else { return };
    if let Some((start, _, taken)) = c.registered
        && !ok
    {
        if taken {
            untake(start);
        }
        crate::home::unclaim(start);
        crate::home::released(start);
    }
    if finals() {
        crate::finals::line();
    }
}

/// Creations over a taken buffer whose release was not seen, since the
/// start (must be 0): [`created`] gives the old one back.
static STALE_TAKES: AtomicU64 = AtomicU64::new(0);

/// A title resource as its object says (`rage_gpu_buffer`: mem_flags at
/// +0x10, memory at +0x18, count at +8 and stride at +0xC give `len`, the
/// bind flags at +0xE).
#[derive(Clone, Copy, Debug)]
pub struct Resource {
    pub mem_flags: u16,
    pub bind: u16,
    pub memory: usize,
    /// count * stride: the buffer's bytes.
    pub len: usize,
}

impl Resource {
    /// `mem_flags & 0x1F80` (format << 7) is 0x980 for textures.
    fn texture(&self) -> bool {
        self.mem_flags & 0x1F80 == 0x980
    }

    /// Memory `gbuf_create_resource` allocated (bit 2), from the
    /// write-combined heap (cpu_kind 0 or 1).
    fn owned_here(&self) -> bool {
        self.mem_flags & 4 != 0 && self.mem_flags & 3 <= 1
    }
}

/// `gbuf_create_resource` returned true for `resource`, having allocated
/// its memory; `initial_data`: it copied initial data in. With it the
/// buffer is final with a new generation; without, what is final there
/// ends.
pub fn created(resource: Resource, initial_data: bool) {
    let mine = stale_takes(&resource);
    if !finals() {
        return;
    }
    if resource.memory == 0 || resource.len == 0 || !resource.owned_here() {
        return;
    }
    let Some(end) = resource.memory.checked_add(resource.len) else { return };
    if !in_wc_heap(resource.memory, resource.len) {
        return;
    }
    // A taken buffer has no final range: nothing refreshes its copy.
    if mine.is_some() {
        crate::finals::end(resource.memory, end, Ended::Allocated);
        return;
    }
    if initial_data {
        crate::finals::make(Class::WcHeap, resource.memory, end, resource.memory, "a creation with initial data");
    } else {
        crate::finals::end(resource.memory, end, Ended::Allocated);
    }
}

/// At the return of a creation that allocated `resource`'s memory: the
/// take this creation made, if any, returned. The title allocates a
/// buffer's memory only from memory no live buffer holds; so another take
/// still standing over memory just allocated is one whose release was not
/// seen, and it is given back (counted; must not happen).
fn stale_takes(resource: &Resource) -> Option<usize> {
    let mine = CREATING.with(Cell::get).and_then(|c| c.registered).filter(|r| r.2).map(|r| r.0);
    if resource.memory == 0 || resource.len == 0 || resource.mem_flags & 4 == 0 || !ANY_TAKEN.load(Relaxed) {
        return mine;
    }
    let stale: Vec<usize> = taken_meeting(&taken_map(), resource.memory, resource.memory + resource.len)
        .into_iter()
        .filter(|&s| Some(s) != mine)
        .collect();
    for start in stale {
        untake(start);
        if STALE_TAKES.fetch_add(1, Relaxed) == 0 {
            tracing::warn!(
                taken = format_args!("{start:#x}"),
                memory = format_args!("{:#x}", resource.memory),
                len = resource.len,
                "a buffer was created over a buffer the GPU had alone whose release was not seen: the old one is \
                 given back (said once; counted)"
            );
        }
    }
    mine
}

// ----- The title's locks -----

/// A title lock (`rage_tex_lock`: ptr +0, size +0x18, resource +0x30,
/// mode +0x3C) as it is at a call.
#[derive(Clone, Copy, Debug)]
pub struct Lock {
    pub ptr: usize,
    pub size: usize,
    /// 1 read, 2 write, 3 read-write, 4 discard, 5 no-overwrite.
    pub mode: u8,
    /// `None` for a null resource.
    pub resource: Option<Resource>,
}

/// A write lock seen open, by its pointer.
struct Open {
    end: usize,
    /// Locks opened on the range and not yet unlocked.
    openers: u32,
}

static OPEN: Mutex<BTreeMap<usize, Open>> = Mutex::new(BTreeMap::new());

fn open() -> std::sync::MutexGuard<'static, BTreeMap<usize, Open>> {
    OPEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether `resource` is a taken buffer's (its memory starts one).
fn taken_at(resource: &Resource) -> Option<Arc<Taken>> {
    if !ANY_TAKEN.load(Relaxed) || resource.len == 0 {
        return None;
    }
    taken_map().get(&resource.memory).cloned()
}

/// Read locks on taken buffers since the start (must be 0).
static READ_LOCKS_TAKEN: AtomicU64 = AtomicU64::new(0);

/// `tex_lock` returned true for `lock`: a lock that may write (any mode
/// but read) over the heap ends what is final there before the title has
/// its pointer, and is noted open.
pub fn locked(lock: Lock) {
    if lock.ptr == 0 || lock.size == 0 {
        return;
    }
    // A readback object: a read finds the newest copy landed, counted by
    // what that is (`crate::readbacks`).
    if let Some(rb) = lock.resource.and_then(|r| crate::readbacks::at(r.memory)) {
        crate::readbacks::locked(&rb, lock.mode == 1);
        return;
    }
    // A read (or read-write) lock on a buffer `MUD_HOME_GPU` claimed: the
    // title reads it (`crate::home::read_locked`, which may end the claim).
    if matches!(lock.mode, 1 | 3)
        && let Some(resource) = lock.resource
    {
        crate::home::read_locked(resource.memory);
    }
    if !finals() {
        return;
    }
    if lock.mode == 1 {
        // A read lock on a buffer the GPU has: the title reads GPU output
        // there, which title memory does not hold (must be 0).
        if let Some(resource) = lock.resource
            && taken_at(&resource).is_some()
            && READ_LOCKS_TAKEN.fetch_add(1, Relaxed) == 0
        {
            tracing::warn!(
                memory = format_args!("{:#x}", resource.memory),
                len = resource.len,
                bind = format_args!("{:#x}", resource.bind),
                "a read lock on a buffer the GPU has alone: the title reads GPU output that title memory does not \
                 hold (said once; counted)"
            );
        }
        return;
    }
    let Some(end) = lock.ptr.checked_add(lock.size) else { return };
    if !meets_wc_heap(lock.ptr, lock.size) {
        return;
    }
    crate::finals::end(lock.ptr, end, Ended::LockOpened);
    let mut open = open();
    let entry = open.entry(lock.ptr).or_insert(Open { end, openers: 0 });
    entry.end = entry.end.max(end);
    entry.openers += 1;
}

/// `tex_unlock(lock)` is about to run: the end of a write window. The
/// locked part of the buffer becomes final with a new generation if
/// nothing says otherwise; a taken buffer goes up whole.
pub fn unlocking(lock: Lock) {
    if lock.ptr == 0 || lock.size == 0 {
        return;
    }
    let Some(resource) = lock.resource else { return };
    // A readback object: a CPU write found at the close goes up whole.
    if let Some(rb) = crate::readbacks::at(resource.memory) {
        if crate::readbacks::closing(&rb) {
            send_whole(rb.start);
        }
        return;
    }
    if !finals() {
        return;
    }
    if !meets_wc_heap(lock.ptr, lock.size) {
        return;
    }
    let seen = {
        let mut open = open();
        match open.get_mut(&lock.ptr) {
            None => None,
            Some(entry) => {
                entry.openers -= 1;
                let last = entry.openers == 0;
                if last {
                    open.remove(&lock.ptr);
                }
                Some(last)
            }
        }
    };
    // A taken buffer: no final range; the whole buffer goes up from title
    // memory to its copy ahead of the next submission.
    // (One `if ... && let`, as CI's clippy asks, 2026-12-06.)
    if seen.is_some()
        && lock.mode != 1
        && let Some(taken) = taken_at(&resource)
    {
        taken.sends.fetch_add(1, Relaxed);
        TAKEN_SENDS.fetch_add(1, Relaxed);
        return;
    }
    let (start, end) = (
        lock.ptr.max(resource.memory),
        lock.ptr.saturating_add(lock.size).min(resource.memory.saturating_add(resource.len)),
    );
    let finalable = seen == Some(true)
        && lock.mode == 2
        && !resource.texture()
        && resource.owned_here()
        && start < end
        && in_wc_heap(start, end - start);
    if finalable {
        crate::finals::make(Class::WcHeap, start, end, resource.memory, "an unlock");
    }
    crate::finals::line();
}

/// `gbuf_release_parts` is about to give the buffer memory at `memory`
/// (cpu_kind `cpu_kind`) back to its heap: the buffer's final ranges end,
/// and a taken buffer is the GPU's no longer.
pub fn released(memory: usize, cpu_kind: u8) {
    if memory == 0 {
        return;
    }
    crate::home::released(memory);
    // Its shader writes no longer the card's alone (`MUD_HOME_GPU`).
    crate::home::unclaim(memory);
    // A readback object (either heap): no longer the GPU's.
    if crate::readbacks::at(memory).is_some() {
        untake(memory);
        return;
    }
    if cpu_kind > 1 {
        return;
    }
    untake(memory);
    if finals() {
        crate::finals::end_origin(Class::WcHeap, memory, Ended::BufferReleased);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// [`finals`] off on this thread.
        pub(super) static FINALS_OFF: Cell<bool> = const { Cell::new(false) };
        /// [`readbacks_on`] on this thread.
        pub(super) static READBACKS: Cell<bool> = const { Cell::new(false) };
        /// [`home_claims`] on this thread.
        pub(super) static HOME: Cell<bool> = const { Cell::new(false) };
        /// [`home_wide_claims`] on this thread.
        pub(super) static WIDE: Cell<bool> = const { Cell::new(false) };
    }

    /// Whether `[start, end)` is claimed (`crate::home`).
    fn claimed_exact(start: usize, end: usize) -> bool {
        crate::home::claimed_exact(start, end).is_some()
    }

    /// `MUD_HOME_GPU_WIDE`: an unordered-access buffer outside the heap is
    /// claimed (by the wide rule) only with it, not in a coherent heap, not a
    /// readback ring, not a copy destination there.
    #[test]
    fn the_wide_rule_claims_unordered_buffers_outside_the_heap() {
        const OUT: usize = 0x7120_0000_0000;
        const COHERENT: usize = 0x7130_0000_0000;
        crate::reservations::title_reserved(COHERENT, 1 << 20, 0x22004);
        FINALS_OFF.with(|f| f.set(true));
        HOME.with(|h| h.set(true));
        // Without the switch: not claimed (the creation gave the memory).
        creating(0x80, 0x1c80, false, false);
        registering(OUT, 0x45_5d80);
        create_ended(true);
        assert!(!claimed_exact(OUT, OUT + 0x45_5d80));
        released(OUT, 0);
        WIDE.with(|w| w.set(true));
        creating(0x80, 0x1c80, false, false);
        registering(OUT, 0x45_5d80);
        create_ended(true);
        assert_eq!(crate::home::claimed_exact(OUT, OUT + 0x45_5d80), Some(true), "by the wide rule");
        // Not in a coherent heap, not a readback ring, not a copy destination.
        creating(0x80, 0x1c80, false, false);
        registering(COHERENT, 0x100);
        create_ended(true);
        creating(0x80, 0x1c80 | (2 << 3), false, false);
        registering(OUT + 0x50_0000, 0x100);
        create_ended(true);
        creating(0x104, 0x1c80, false, false);
        registering(OUT + 0x60_0000, 0x100);
        create_ended(true);
        assert!(!claimed_exact(COHERENT, COHERENT + 0x100));
        assert!(!claimed_exact(OUT + 0x50_0000, OUT + 0x50_0100));
        assert!(!claimed_exact(OUT + 0x60_0000, OUT + 0x60_0100));
        released(OUT, 0);
        assert!(!claimed_exact(OUT, OUT + 0x45_5d80));
        WIDE.with(|w| w.set(false));
        HOME.with(|h| h.set(false));
        FINALS_OFF.with(|f| f.set(false));
    }

    /// `MUD_HOME_GPU` without `MUD_FINALS`: a buffer the GPU writes is not
    /// taken (the title's writes still go up) but claimed, its shader writes
    /// the card's; not a readback ring, a ring member, another bind, or a
    /// creation that failed; a release, or another creation over it, ends it.
    #[test]
    fn without_finals_the_home_claims_gpu_written_buffers() {
        heap();
        let at = HEAP + 0x40_0000;
        FINALS_OFF.with(|f| f.set(true));
        HOME.with(|h| h.set(true));
        creating(0x80, 4, true, true);
        registering(at, 0x200);
        create_ended(true);
        assert!(taken_exact(at, at + 0x200).is_none(), "not taken: no gpu_only copy");
        assert!(claimed_exact(at, at + 0x200));
        // A copy-destination buffer too.
        let dst = HEAP + 0x41_0000;
        creating(0x104, 4, true, false);
        registering(dst, 0x100);
        create_ended(true);
        assert!(claimed_exact(dst, dst + 0x100));
        released(dst, 0);
        assert!(!claimed_exact(dst, dst + 0x100));
        let other = HEAP + 0x42_0000;
        creating(0x80, 4 | (2 << 3), true, false);
        registering(other, 0x100);
        create_ended(true);
        ring_filling(true);
        creating(0x80, 4, true, false);
        registering(other + 0x1000, 0x100);
        create_ended(true);
        ring_filling(false);
        creating(0x8, 4, true, true);
        registering(other + 0x2000, 0x100);
        create_ended(true);
        creating(0x80, 4, true, false);
        registering(other + 0x3000, 0x100);
        create_ended(false);
        for start in [other, other + 0x1000, other + 0x2000, other + 0x3000] {
            assert!(!claimed_exact(start, start + 0x100), "{start:#x}");
        }
        // Off: a buffer created now is not claimed; the one claimed stays.
        HOME.with(|h| h.set(false));
        creating(0x80, 4, true, false);
        registering(other + 0x4000, 0x100);
        create_ended(true);
        assert!(!claimed_exact(other + 0x4000, other + 0x4100));
        assert!(claimed_exact(at, at + 0x200));
        // Another creation over its memory (its release not seen) ends it.
        creating(0x8, 4, true, false);
        registering(at + 0x100, 0x100);
        create_ended(true);
        assert!(!claimed_exact(at, at + 0x200));
        released(at + 0x100, 0);
        FINALS_OFF.with(|f| f.set(false));
    }

    const HEAP: usize = 0x7100_0000_0000;

    fn heap() {
        let mut heaps = WC_HEAPS.write().unwrap();
        if !heaps.contains(&(HEAP, 1 << 30)) {
            heaps.push((HEAP, 1 << 30));
        }
        ANY_WC_HEAP.store(true, Relaxed);
    }

    #[test]
    fn a_gpu_written_buffer_is_taken_till_its_release() {
        heap();
        let at = HEAP + 0x1000;
        // An unordered-access buffer the creation allocates, with initial data.
        creating(0x80, 4, true, true);
        registering(at, 0x200);
        let taken = taken_exact(at, at + 0x200).expect("taken");
        assert_eq!(taken.sends.load(Relaxed), 1);
        create_ended(true);
        // A write lock's close sends it whole again.
        let resource = Resource { mem_flags: 4, bind: 0x80, memory: at, len: 0x200 };
        locked(Lock { ptr: at, size: 0x200, mode: 2, resource: Some(resource) });
        unlocking(Lock { ptr: at, size: 0x200, mode: 2, resource: Some(resource) });
        assert_eq!(taken.sends.load(Relaxed), 2);
        released(at, 0);
        assert!(taken_exact(at, at + 0x200).is_none());
    }

    #[test]
    fn ring_members_readbacks_and_failures_are_not_taken() {
        heap();
        let at = HEAP + 0x10_0000;
        // A ring member of a ring not made by the taken rings' functions.
        ring_filling(true);
        creating(0x80, 4, true, false);
        registering(at, 0x100);
        create_ended(true);
        ring_filling(false);
        assert!(taken_exact(at, at + 0x100).is_none());
        // The same inside a taken rings' function is taken.
        taken_rings_making(true);
        ring_filling(true);
        creating(0x80, 4, true, false);
        registering(at, 0x100);
        create_ended(true);
        ring_filling(false);
        taken_rings_making(false);
        assert!(taken_exact(at, at + 0x100).is_some());
        released(at, 0);
        // A readback ring (bit 2 of the GPU's kind).
        creating(0x80, 4 | (2 << 3), true, false);
        registering(at, 0x100);
        create_ended(true);
        assert!(taken_exact(at, at + 0x100).is_none());
        // A creation that failed gives its take back.
        creating(0x80, 4, true, false);
        registering(at, 0x100);
        create_ended(false);
        assert!(taken_exact(at, at + 0x100).is_none());
        // Outside the heap, nothing.
        creating(0x80, 4, true, false);
        registering(0x10, 0x100);
        create_ended(true);
        assert!(taken_exact(0x10, 0x110).is_none());
    }

    /// With `MUD_READBACK_EVENTS` a readback ring is taken as a readback
    /// object, sent up once; a CPU write found at a lock's close sends it
    /// whole again; its release lets both go.
    #[test]
    fn a_readback_ring_is_taken_and_sent_up_after_a_cpu_write() {
        // Title memory of its own inside a heap made of it.
        let mut bytes = vec![3u8; 0x2000];
        let at = (bytes.as_ptr() as usize).next_multiple_of(0x100);
        {
            let mut heaps = WC_HEAPS.write().unwrap();
            heaps.push((bytes.as_ptr() as usize, 0x2000));
        }
        ANY_WC_HEAP.store(true, Relaxed);
        READBACKS.with(|r| r.set(true));
        creating(0x80, 4 | (2 << 3), true, false);
        registering(at, 0x100);
        create_ended(true);
        READBACKS.with(|r| r.set(false));
        let taken = taken_exact(at, at + 0x100).expect("taken");
        assert_eq!(taken.sends.load(Relaxed), 1);
        assert!(crate::readbacks::of(at, 0x100).is_some());
        let resource = Resource { mem_flags: 4 | (2 << 3), bind: 0x80, memory: at, len: 0x100 };
        // A read lock closed with title memory as left: nothing goes up.
        locked(Lock { ptr: at, size: 0x100, mode: 1, resource: Some(resource) });
        unlocking(Lock { ptr: at, size: 0x100, mode: 1, resource: Some(resource) });
        assert_eq!(taken.sends.load(Relaxed), 1);
        // The CPU wrote into it inside the lock: it goes up whole.
        locked(Lock { ptr: at, size: 0x100, mode: 1, resource: Some(resource) });
        let base = bytes.as_ptr() as usize;
        bytes[at - base + 8] = 0x55;
        unlocking(Lock { ptr: at, size: 0x100, mode: 1, resource: Some(resource) });
        assert_eq!(taken.sends.load(Relaxed), 2);
        released(at, 2);
        assert!(taken_exact(at, at + 0x100).is_none());
        assert!(crate::readbacks::at(at).is_none());
        drop(bytes);
    }

    /// Without `MUD_FINALS` (the detours placed for readback objects alone)
    /// no buffer is taken but readback objects, and nothing is made final.
    #[test]
    fn without_finals_only_readback_objects_are_taken() {
        heap();
        let at = HEAP + 0x30_0000;
        FINALS_OFF.with(|f| f.set(true));
        creating(0x80, 4, true, true);
        registering(at, 0x200);
        create_ended(true);
        assert!(taken_exact(at, at + 0x200).is_none());
        let resource = Resource { mem_flags: 4, bind: 0x8, memory: at, len: 0x400 };
        locked(Lock { ptr: at, size: 0x400, mode: 2, resource: Some(resource) });
        unlocking(Lock { ptr: at, size: 0x400, mode: 2, resource: Some(resource) });
        FINALS_OFF.with(|f| f.set(false));
        let held = crate::finals::Held::default();
        assert!(crate::finals::refresh(&held, at, at + 0x400, |_, _| {}).is_none_or(|(p, _)| p.len() == 1));
        assert!(open().get(&at).is_none());
    }

    #[test]
    fn a_write_window_makes_its_range_final() {
        heap();
        let at = HEAP + 0x20_0000;
        let resource = Resource { mem_flags: 4, bind: 0x8, memory: at, len: 0x400 };
        locked(Lock { ptr: at, size: 0x400, mode: 2, resource: Some(resource) });
        assert!(!crate::finals::touches(at, at + 0x400) || !crate::finals::Held::default().holds_all(at, at + 0x400));
        unlocking(Lock { ptr: at, size: 0x400, mode: 2, resource: Some(resource) });
        // Final now: a copy takes it once.
        let held = crate::finals::Held::default();
        let (plain, copied) = crate::finals::refresh(&held, at, at + 0x400, |_, _| {}).unwrap();
        assert!(plain.is_empty());
        assert_eq!(copied, 0x400);
        assert!(held.holds_all(at, at + 0x400));
        // An unlock never seen opened makes nothing final.
        let other = Resource { memory: at + 0x1000, ..resource };
        unlocking(Lock { ptr: at + 0x1000, size: 0x400, mode: 2, resource: Some(other) });
        assert!(crate::finals::refresh(&held, at + 0x1000, at + 0x1400, |_, _| {}).is_none_or(|(p, _)| p.len() == 1));
        // The next lock ends it; its release ends what is left.
        locked(Lock { ptr: at, size: 0x100, mode: 2, resource: Some(resource) });
        assert!(!held.holds_all(at, at + 0x400));
        released(at, 0);
    }
}
