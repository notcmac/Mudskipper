//! Descriptor heaps: zeroed memory, with handles that are plain addresses
//! (CPU and GPU alike, as on the console).
//!
//! Descriptor sizes: views 32 bytes and samplers 16, the size of RDNA 2's
//! image and sampler descriptors, so a title that copies descriptors itself
//! moves whole ones. Render target and depth views are ours alone; 128 bytes
//! leaves room for whatever stride a title assumes.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use crate::object::{self, DESCRIPTOR_HEAP, E_INVALIDARG, HRESULT, Iid, Object, Table, This, guid};
use crate::resource::{Memory, PAGEABLE_IIDS};

mod buffer_index;
pub(crate) mod host;
#[cfg(test)]
mod read_tests;
pub(crate) mod stage;
// 2026-12-22: the shared write counters, waiting readers and copies of views; each on
// unless its switch is `0`.
mod stripes;

/// Offline translation as on a host whose view heap ends in the null slot
/// `null_slot`: the translator gets the two clamps the game sets from its
/// heap (`host::probe_view_limit`), the heap's null slot and the end of the
/// title's slots.
pub fn translate_as_host(null_slot: u32) {
    cmac_shader::emit::set_view_heap_limit(null_slot);
    cmac_shader::emit::set_view_title_limit(host::title_end(null_slot.saturating_add(1)));
}

const HEAP_IIDS: [Iid; 4] = [
    guid(
        0x8efb471d,
        0x616c,
        0x4f49,
        [0x90, 0xf7, 0x12, 0x7b, 0xb7, 0x63, 0xfa, 0x51],
    ),
    PAGEABLE_IIDS[0],
    PAGEABLE_IIDS[1],
    PAGEABLE_IIDS[2],
];

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeapDesc {
    kind: u32,
    count: u32,
    flags: u32,
    nodes: u32,
}

/// Newer titles (the title) pass the description followed by
/// memory of their own for the descriptors: an address and its size in
/// bytes, or a null address to have the heap allocate (inferred from the
/// title's call sites; older titles pass the plain description).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Placement {
    address: u64,
    size: u64,
}

#[cfg(test)]
impl HeapDesc {
    /// A shader-visible heap of `count` views.
    pub(crate) fn views(count: u32) -> Self {
        Self { kind: VIEWS_KIND, count, flags: SHADER_VISIBLE, nodes: 0 }
    }
}

#[repr(C)]
pub(crate) struct Heap {
    object: Object,
    desc: HeapDesc,
    /// The first descriptor: in `memory`, or in the title's own memory.
    pub(crate) start: u64,
    memory: Option<Memory>,
    /// Shader-visible view and sampler heaps get a host heap with the same
    /// descriptor order when a draw first uses them (decision 0007, step
    /// 3); slots written before wait in `pending`.
    host: std::sync::OnceLock<Option<host::HostHeap>>,
    pending: std::sync::Mutex<PendingWrites>,
}

/// The slots written before the host heap is made ([`Heap::host`]), and, once its making
/// has failed, when it is tried again. Now the cell is left empty, the writes go on
/// waiting, and the making is tried again: once at the next use, then once a second at
/// most.
#[derive(Default)]
struct PendingWrites {
    slots: Vec<u32>,
    retry: Option<Box<HeapRetry>>,
}

/// Only there once a making has failed. The replay reads each slot's record
/// as it is then, so a slot written again while the heap is tried again
/// needs no second entry, and the list stays within the heap's count.
struct HeapRetry {
    seen: std::collections::HashSet<u32>,
    next: std::time::Instant,
}

impl PendingWrites {
    fn failed(&mut self, now: std::time::Instant) {
        if let Some(retry) = &mut self.retry {
            // One try at the next use, then no driver call per draw.
            retry.next = now + std::time::Duration::from_secs(1);
        } else {
            let mut seen = std::collections::HashSet::new();
            self.slots.retain(|&i| seen.insert(i));
            self.retry = Some(Box::new(HeapRetry { seen, next: now }));
        }
    }

    fn queue(&mut self, index: u32) {
        match &mut self.retry {
            Some(retry) => {
                if retry.seen.insert(index) {
                    self.slots.push(index);
                }
            }
            None => self.slots.push(index),
        }
    }
}

pub(crate) fn heap<'a>(this: This) -> &'a Heap {
    // SAFETY: called from descriptor heap methods only.
    unsafe { &*this.cast::<Heap>() }
}

impl Heap {
    /// Whether this is a sampler heap.
    pub(crate) fn samplers(&self) -> bool {
        self.desc.kind == SAMPLERS
    }

    /// The host heap, made on first use from what the title wrote so far.
    /// Made late because a host view heap the size of the title's
    /// costs over 100 MB of commit, which its boot needs for its page pool.
    pub(crate) fn host(&self) -> Option<&host::HostHeap> {
        self.host_with(std::time::Instant::now, host::HostHeap::new)
    }

    /// [`Heap::host`] by the clock `now` and the maker `make` (the tests' own). A making
    /// that fails leaves the cell empty and the writes waiting, and is tried again.
    fn host_with(
        &self,
        now: impl Fn() -> std::time::Instant,
        make: impl FnOnce(bool, u32) -> Option<host::HostHeap>,
    ) -> Option<&host::HostHeap> {
        if let Some(h) = self.host.get() {
            return h.as_ref();
        }
        if self.desc.flags & SHADER_VISIBLE == 0 || !matches!(self.desc.kind, VIEWS_KIND | SAMPLERS)
        {
            return None;
        }
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        // Another recorder may have made it while this one waited.
        if let Some(h) = self.host.get() {
            return h.as_ref();
        }
        let step = u64::from(increment(self.desc.kind)?);
        if pending.retry.as_ref().is_some_and(|retry| now() < retry.next) {
            return None;
        }
        let Some(h) = make(self.samplers(), self.desc.count) else {
            pending.failed(now());
            return None;
        };
        for i in std::mem::take(&mut *pending).slots {
            h.mirror(i, self.start + u64::from(i) * step, false);
        }
        // A recorder can take the fast path as soon as the OnceLock is
        // initialized. Publish only after replaying the queued writes.
        self.host.get_or_init(|| Some(h)).as_ref()
    }

    /// The handle of descriptor `index` of this heap.
    pub(crate) fn handle(&self, index: u32) -> Option<u64> {
        let step = u64::from(increment(self.desc.kind)?);
        (index < self.desc.count).then(|| self.start + u64::from(index) * step)
    }

    /// The descriptor index of `handle` in this heap, if it lies in it. 2026-12-20.
    #[inline]
    pub(crate) fn index(&self, handle: u64) -> Option<u32> {
        let shift = increment_shift(self.desc.kind)?;
        let at = handle.checked_sub(self.start)?;
        let index = at >> shift;
        (index < u64::from(self.desc.count)).then_some(index as u32)
    }

    /// The handle past this heap's last descriptor (its start for a kind
    /// with no step, where [`Heap::index`] finds none). A handle at or past
    /// the start lies in the heap exactly when it is below this: for
    /// integers, floor((handle - start) / step) < count is
    /// handle - start < step * count. A run of handles from one that lies in
    /// the heap is so tested with no division.
    pub(crate) fn end(&self) -> u64 {
        increment(self.desc.kind).map_or(self.start, |step| self.start + u64::from(step) * u64::from(self.desc.count))
    }
}

const VIEWS_KIND: u32 = 0;
const SAMPLERS: u32 = 1;
const SHADER_VISIBLE: u32 = 1;

#[cfg(test)]
pub(crate) fn test_view_heap() -> Box<Heap> {
    Box::new(Heap { object: Object::new(&FUNCTIONS),
        desc: HeapDesc { kind: VIEWS_KIND, count: 32, flags: SHADER_VISIBLE, nodes: 0 },
        start: 0, memory: None, host: Default::default(), pending: Default::default() })
}

/// Shader-visible heaps by address range, for mirroring descriptor writes:
/// start, end, heap. Changed when a heap is made or dropped, and held by
/// [`release_dynamic`] over its use of one.
static SHADER_HEAPS: std::sync::RwLock<Vec<(u64, u64, usize)>> = std::sync::RwLock::new(Vec::new());

/// [`SHADER_HEAPS`] as of its last change, for [`shader_slot`]: every
/// recording thread asks at every descriptor the title writes, and a lock's
/// count, even one only read, is a line of memory they pass between them. A
/// list is published whole and stays for the run (a reader may be in it):
/// one for each heap made or dropped, a few a run. A reader in an older
/// list may find a heap dropped since, where the lock had the drop wait for
/// it: only for a descriptor the title writes into a heap it is releasing,
/// whose callers used the heap past the lock as well.
static SHADER_HEAPS_READ: std::sync::atomic::AtomicPtr<Vec<(u64, u64, usize)>> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// Changes [`SHADER_HEAPS`] by `f` and publishes it.
fn shader_heaps_change(f: impl FnOnce(&mut Vec<(u64, u64, usize)>)) {
    let mut heaps = SHADER_HEAPS.write().unwrap_or_else(|e| e.into_inner());
    f(&mut heaps);
    let read = Box::leak(Box::new(heaps.clone()));
    SHADER_HEAPS_READ.store(read, std::sync::atomic::Ordering::Release);
}

/// The shader-visible heap holding `handle`, and the descriptor's index.
fn shader_slot<'a>(handle: u64) -> Option<(&'a Heap, u32)> {
    // SAFETY: null, or a list published for the run.
    let heaps = unsafe { SHADER_HEAPS_READ.load(std::sync::atomic::Ordering::Acquire).as_ref() }?;
    let &(_, _, at) = heaps
        .iter()
        .find(|&&(start, end, _)| (start..end).contains(&handle))?;
    // SAFETY: a heap is in the list until it is dropped, and the title
    // writes no descriptor into a heap it is releasing ([`SHADER_HEAPS_READ`]).
    let heap = unsafe { &*(at as *const Heap) };
    Some((heap, heap.index(handle)?))
}

/// Makes the host descriptor for what the title wrote at `handle`, if it
/// is in a shader-visible heap.
fn mirror(handle: u64, by: host::By) {
    let Some((heap, index)) = shader_slot(handle) else {
        return;
    };
    // The host heap is there (it is published once, after the writes that
    // waited were replayed, [`Heap::host`]): nothing waits, and the lock
    // over the waiting writes is not taken.
    if let Some(host) = heap.host.get() {
        if let Some(host) = host {
            host.mirror_by(index, handle, by);
        }
        return;
    }
    let mut pending = heap.pending.lock().unwrap_or_else(|e| e.into_inner());
    match heap.host.get() {
        None => pending.queue(index),
        Some(host) => {
            drop(pending);
            if let Some(host) = host {
                host.mirror_by(index, handle, by);
            }
        }
    }
}

/// Makes the host slot for the record at `handle` now, inside a
/// submission's drain (`crate::texevents`: after the copy of what it shows
/// is submitted, or once a slot held on what it showed may show it, or its
/// hold ended), or, on the thread that does it, as `crate::slotfree` gives
/// a freed slot back to the title's pool
/// (`crate::texevents::slot_returning`: its record names no view, and the
/// slot is made null).
pub(crate) fn mirror_now(handle: u64) {
    mirror(handle, host::By::Drain);
}

/// The title is about to give the view slot at `handle` back to its pool
/// of single views (`desc_view_pool_free`), which has not run yet: what the
/// slot showed of the texture registry is over (`crate::texevents`
/// `slot_freed`), told before the free because the pool gives the slot to
/// the next view made on any thread.
pub fn view_slot_freeing(handle: u64) {
    crate::texevents::slot_freed(handle);
}

/// The title gave the view slot at `handle` back to its pool of single
/// views (`desc_view_pool_free`), with no device call, and the first word
/// of the slot's record, where our tag is, was cleared for it
/// (`crate::slotfree`, which holds the slot back from the pool and lets the
/// title's function store the free list's link there later). The record
/// names no view from there on ([`view`]), and this is the only word of
/// it: what keeps, from pass to pass, what a slot
/// holding a buffer view reads (`crate::draw`'s pass over the buffer views
/// shaders pick by index) is told the slot changed.
pub fn view_slot_freed(handle: u64) {
    if let Some((heap, index)) = shader_slot(handle)
        && let Some(Some(host)) = heap.host.get()
    {
        host.buffer_slot_freed(index);
    }
}

/// `crate::slotfree` is about to give the view slot at `handle` back to
/// the title's pool: a host slot that still holds a host resource is made
/// from its record, which names no view (null), and lets the resource go.
/// The lists that could pick the slot by an index have run by then, which
/// is all the slot held the resource for, and no view is written in it
/// until the pool has it again. A slot that showed a texture of
/// `crate::texevents`' registry was made so just before
/// (`crate::texevents::slot_returning`); this is for every other: without
/// it a slot that showed a texture object held it until the pool handed the
/// slot out again. The title releases every render-size target at a change
/// of its settings and makes the new ones while the old slots still wait
/// here, so in other slots, and the old targets' memory stayed.
pub(crate) fn view_slot_returning(handle: u64) {
    if let Some((heap, index)) = shader_slot(handle)
        && let Some(Some(host)) = heap.host.get()
        && host.keeps(index)
    {
        mirror_now(handle);
    }
}

/// [`view_slot_returning`] with `CMAC_AMD_SLOT_BATCH` on (sc-barriers-11, an AMD card only):
/// whether the slot keeps a host resource is asked by its bit first, and under its lock only
/// where the bit is set (`crate::amd_speed::descriptors::returning_look`). Whether the lock was
/// skipped, for the give-back's count.
pub(crate) fn view_slot_returning_by_bit(handle: u64) -> bool {
    use crate::amd_speed::descriptors::{Returning, returning_look};
    let Some((heap, index)) = shader_slot(handle) else { return false };
    let Some(Some(host)) = heap.host.get() else { return false };
    match returning_look(true, || host.keeps_by_bit(index), || host.keeps(index)) {
        Returning::Mirror => {
            mirror_now(handle);
            false
        }
        Returning::Nothing => false,
        Returning::SkippedByBit => true,
    }
}

/// Makes the host slot for the record at `handle` again, whatever it was
/// made from (`crate::rt`: a structure view whose top level was built
/// since; a submission's drain: a slot that shows a loaded handle whose
/// levels it sent), as `by` makes it.
pub(crate) fn remake(handle: u64, by: host::By) {
    let Some((heap, index)) = shader_slot(handle) else {
        return;
    };
    match heap.host.get() {
        Some(Some(host)) => host.remake(index, handle, by),
        Some(None) => {}
        None => mirror(handle, by),
    }
}

/// `CMAC_DRAIN_REMAKE` (default on): a submission's drain makes the slots the texture
/// events wrote again whatever their record, not only where it changed (`crate::host`
/// `texture_drain`); `0` or `off` mirrors them as before.
pub(crate) fn drain_remake() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_DRAIN_REMAKE", "the drain makes its slots again whatever their record")
}

/// The view slots, as (title heap, index), that show a resource placed in
/// one of `heaps`, by address those of replaced layouts of the title's alias
/// pool (`crate::poolheap`), which their records do not name any more. The
/// title releases the resources before it places the pool again, and writes
/// its views into other slots; a slot it neither frees nor writes goes on
/// showing one.
pub(crate) fn slots_placed_in(heaps: &[usize]) -> Vec<(usize, u32)> {
    let live = SHADER_HEAPS.read().unwrap_or_else(|e| e.into_inner());
    let mut slots = Vec::new();
    for &(start, _, at) in live.iter() {
        // SAFETY: registered heaps are live (removed when dropped, which
        // waits for the lock held here).
        let heap = unsafe { &*(at as *const Heap) };
        if let (Some(Some(host)), Some(step)) = (heap.host.get(), increment(heap.desc.kind)) {
            let there = host.slots_placed_in(heaps, |index| start + u64::from(index) * u64::from(step));
            slots.extend(there.into_iter().map(|index| (at, index)));
        }
    }
    slots
}

/// Makes each of `slots` ([`slots_placed_in`]) again from its record, as a
/// submission's drain does a buffer view, left null for the draw that reads
/// it; null too if the record names no view, one that has ended, or a
/// texture, whose view is made by what reads the slot next. One made again
/// since it was found is left.
/// How many let go of a resource in each of `heaps`. No submission in flight
/// may read the slots.
pub(crate) fn remake_placed_in(slots: &[(usize, u32)], heaps: &[usize]) -> Vec<usize> {
    let live = SHADER_HEAPS.read().unwrap_or_else(|e| e.into_inner());
    let mut let_go = vec![0; heaps.len()];
    for &(at, index) in slots {
        if !live.iter().any(|h| h.2 == at) {
            continue;
        }
        // SAFETY: as in `slots_placed_in`.
        let heap = unsafe { &*(at as *const Heap) };
        if let (Some(Some(host)), Some(handle)) = (heap.host.get(), heap.handle(index))
            && let Some(which) = host.remake_placed_in(index, handle, heaps)
        {
            let_go[which] += 1;
        }
    }
    let_go
}

/// The title address of the top level that the structure view at `handle`
/// names, if a shader-visible heap holds one there.
pub(crate) fn structure_view_at(handle: u64) -> Option<u64> {
    shader_slot(handle)?;
    view(handle).as_ref().and_then(structure_address)
}

/// The title address of the top level a structure view (a shader view of
/// dimension 11, `D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE`)
/// names: description words 4 and 5.
pub(crate) fn structure_address(view: &View) -> Option<u64> {
    match view {
        View::Shader(_, Some(d)) if d[1] == 11 => Some(u64::from(d[4]) | u64::from(d[5]) << 32),
        _ => None,
    }
}

/// Makes the host slot behind `handle` null if it shows `texture`, a
/// texture whose memory the title released, at the end of the slot's
/// linger (`crate::texevents::lingered`), and the linger is still over
/// (`host::HostHeap::unmake_shown`). True if it did.
pub(crate) fn unmake_shown(handle: u64, texture: &windows::Win32::Graphics::Direct3D12::ID3D12Resource) -> bool {
    let Some((heap, index)) = shader_slot(handle) else {
        return false;
    };
    match heap.host.get() {
        Some(Some(host)) => host.unmake_shown(index, handle, texture),
        _ => false,
    }
}

/// The host textures of render targets the title released, until the host slots that still show
/// them are made null ([`released`]). Held here so no new resource takes their address before
/// that.
static RELEASED: std::sync::Mutex<Vec<windows::Win32::Graphics::Direct3D12::ID3D12Resource>> =
    std::sync::Mutex::new(Vec::new());

/// Whether the slots that show a released render target are made null ([`released`]): on unless
/// `CMAC_RELEASED_SLOTS=0`, read once.
pub(crate) fn released_slots_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| released_slots_for(std::env::var("CMAC_RELEASED_SLOTS").ok().as_deref()))
}

/// [`released_slots_on`] of the switch's value.
fn released_slots_for(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

#[cfg(test)]
mod released_slots_tests {
    /// `CMAC_RELEASED_SLOTS`: on unless it is `0`.
    #[test]
    fn released_slots_are_let_go_unless_told_not_to() {
        for on in [None, Some(""), Some("1"), Some("on")] {
            assert!(super::released_slots_for(on), "{on:?}");
        }
        for off in [Some("0"), Some(" 0 ")] {
            assert!(!super::released_slots_for(off), "{off:?}");
        }
    }
}

/// The title released a texture the host renders to or writes (a target, a depth texture, one
/// of unordered access, or the twin of one), whose host copy is `texture`.
///
/// A host slot holds the resource it shows until the title writes the slot again
/// (`host::HostHeap::keep`), but at a frame reset (a respawn, an upscaler change in the menu)
/// the title makes its render targets anew in other slots and never writes the old ones again:
/// they held a whole frame's targets of the old size (some 100, 0.4 to 0.9 GB on the card) for
/// the rest of the run, and near the card's budget the driver moved hot resources to the PC's
/// memory. Such slots are made null, as they were before their view was made, a few seconds
/// later on a thread of their own (`host::HostHeap::unmake_released`): a slot the title uses
/// again is made again.
///
/// Ours: another port notes every texture the title releases. Here only those whose contents
/// exist on the host alone are noted (the caller's test): a texture filled from title memory
/// is the registry's (`crate::texevents`), whose slots have their own linger and may be shown
/// again, and an object at a loaded handle shows the handle's texture, which outlives it.
pub(crate) fn released(texture: &windows::Win32::Graphics::Direct3D12::ID3D12Resource) {
    static THREAD: std::sync::Once = std::sync::Once::new();
    RELEASED.lock().unwrap_or_else(|e| e.into_inner()).push(texture.clone());
    THREAD.call_once(|| {
        let spawned = std::thread::Builder::new().name("cmac-released-slots".into()).spawn(|| {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                let gone = std::mem::take(&mut *RELEASED.lock().unwrap_or_else(|e| e.into_inner()));
                if gone.is_empty() {
                    continue;
                }
                let _ = let_go_released(&gone);
                // (The slots' references were retired by the unmaking; these go now, one
                // at a time and beside no creation: `crate::releases`, 2026-12-22.)
                crate::releases::release_each(gone, crate::host::about_bytes);
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "descriptors: no thread for the slots of released targets; they stay as before");
        }
    });
}

/// Makes null the host slots of every shader heap that show one of `gone`; how many.
fn let_go_released(gone: &[windows::Win32::Graphics::Direct3D12::ID3D12Resource]) -> u32 {
    use windows::core::Interface;
    static SAID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let ptrs: std::collections::HashSet<usize> = gone.iter().map(|t| t.as_raw() as usize).collect();
    let heaps = SHADER_HEAPS.read().unwrap_or_else(|e| e.into_inner());
    let mut n = 0;
    for &(_, _, heap) in heaps.iter() {
        // SAFETY: registered heaps are live (removed when dropped, under the write lock this
        // read holds off).
        if let Some(Some(host)) = unsafe { &*(heap as *const Heap) }.host.get() {
            n += host.unmake_released(&ptrs);
        }
    }
    drop(heaps);
    // (A frame reset lets go of a hundred or so: said for the first few such.)
    if n >= 16 && SAID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 8 {
        tracing::info!(
            slots = n,
            textures = gone.len(),
            "descriptors: host slots that showed render targets the title released made null (CMAC_RELEASED_SLOTS)"
        );
    }
    n
}

/// Gives back dynamic slots of the host heap behind the title heap at
/// `heap`, if that heap still exists.
pub(crate) fn release_dynamic(heap: usize, first: u32, n: u32) {
    let heaps = SHADER_HEAPS.read().unwrap_or_else(|e| e.into_inner());
    if heaps.iter().any(|&(_, _, h)| h == heap)
        // SAFETY: registered heaps are live (removed when dropped).
        && let Some(Some(host)) = unsafe { &*(heap as *const Heap) }.host.get()
    {
        host.release(first, n);
    }
}

impl Drop for Heap {
    fn drop(&mut self) {
        let at = std::ptr::from_ref::<Heap>(self) as usize;
        shader_heaps_change(|heaps| heaps.retain(|&(_, _, h)| h != at));
        // Both caches are keyed by the HostHeap's address, which a later
        // Box<Heap> may reuse. Drop them before this heap's fields go.
        if let Some(Some(host)) = self.host.get() {
            crate::draw::forget_heap(host);
            crate::memory::forget_heap(host);
        }
    }
}

/// Bytes per descriptor, by heap type (views, samplers, render targets,
/// depth).
#[inline]
fn increment(kind: u32) -> Option<u32> {
    [32, 16, 128, 128].get(kind as usize).copied()
}

/// [`increment`] as a power of two.
#[inline]
fn increment_shift(kind: u32) -> Option<u32> {
    [5, 4, 7, 7].get(kind as usize).copied()
}

#[test]
fn heap_index_shift_matches_the_increment() {
    for kind in 0..4 {
        assert_eq!(1u32 << increment_shift(kind).unwrap(), increment(kind).unwrap());
    }
    assert_eq!(increment_shift(4), None);
}

/// Device method.
pub(crate) extern "system" fn increment_size(_: This, kind: u32) -> u32 {
    increment(kind).unwrap_or(0)
}

/// What our render target views hold: the resource and the view
/// description, turned into a host view when a command uses them.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct RtvRecord {
    tag: u32,
    described: u32,
    pub(crate) resource: This,
    desc: [u32; 6],
}
// SAFETY: plain words; `resource` is a title object's address, never
// followed through the record itself (a draw state keeps the records of
// the targets it set, and spare states are shared between threads).
unsafe impl Send for RtvRecord {}
const RTV_TAG: u32 = u32::from_le_bytes(*b"vRTV");
const _: () = assert!(size_of::<RtvRecord>() <= 112);

impl RtvRecord {
    /// The view description in the host's type (the same layout).
    pub(crate) fn desc(
        &self,
    ) -> Option<windows::Win32::Graphics::Direct3D12::D3D12_RENDER_TARGET_VIEW_DESC> {
        const TEXTURE_2D: u32 = 4;
        self.host_desc(TEXTURE_2D)
    }

    /// The depth view description in the host's type (the same layout).
    pub(crate) fn depth_desc(
        &self,
    ) -> Option<windows::Win32::Graphics::Direct3D12::D3D12_DEPTH_STENCIL_VIEW_DESC> {
        const TEXTURE_2D: u32 = 3;
        self.host_desc(TEXTURE_2D)
    }

    /// The description words as a host type, the format as the host has it.
    /// Without one, a typeless host copy gets a 2D view (`dimension`) in
    /// the title's format, which the host needs spelled out.
    fn host_desc<T>(&self, dimension: u32) -> Option<T> {
        assert!(size_of::<T>() <= size_of::<[u32; 6]>());
        let mut words = if self.described != 0 {
            self.desc
        } else {
            [
                crate::resource::view_format(self.resource)?,
                dimension,
                0,
                0,
                0,
                0,
            ]
        };
        // A target or depth view: of a target, in its stand-in format.
        words[0] = crate::resource::target_format(crate::resource::pc_format(words[0]));
        // SAFETY: both host view descriptions are 24 bytes in this layout.
        Some(unsafe { (&raw const words).cast::<T>().read_unaligned() })
    }
}

/// Device method: records the view at `handle` (descriptor memory).
pub(crate) extern "system" fn create_rtv(
    _: This,
    resource: This,
    desc: *const [u32; 6],
    handle: u64,
) {
    if handle == 0 {
        return;
    }
    // SAFETY: the title passes a description or null.
    let described = unsafe { desc.as_ref() };
    let record = RtvRecord {
        tag: RTV_TAG,
        described: u32::from(described.is_some()),
        resource,
        desc: described.copied().unwrap_or_default(),
    };
    // SAFETY: the handle is a descriptor slot, at least 112 bytes.
    unsafe { (handle as *mut RtvRecord).write_unaligned(record) };
}

/// Device method: a depth view, recorded as render target views are.
pub(crate) extern "system" fn create_dsv(
    this: This,
    resource: This,
    desc: *const [u32; 6],
    handle: u64,
) {
    create_rtv(this, resource, desc, handle);
    if handle != 0 {
        // SAFETY: just written by `create_rtv`.
        unsafe { (handle as *mut u32).write_unaligned(DSV_TAG) };
    }
}
const DSV_TAG: u32 = u32::from_le_bytes(*b"vDSV");

/// A shader view or sampler as the title described it (descriptions in the
/// host's layout, kept as words), for the host to build its own from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum View {
    /// Constant buffer: GPU address and size.
    Constant(u64, u32),
    /// Shader resource: resource, description (none: the resource's own).
    Shader(usize, Option<[u32; 10]>),
    /// Unordered access: resource, counter resource, description.
    Unordered(usize, usize, Option<[u32; 10]>),
    Sampler([u32; 13]),
    /// The console's own sampler description: flags, filters per axis,
    /// addressing, LOD and anisotropy settings, border color, then
    /// console-only tuning words.
    ConsoleSampler([u32; 27]),
    /// A view of memory without a resource object: whether it is unordered
    /// access, the resource description, then the view's (the plain one
    /// followed by the memory address and console fields).
    Placed(bool, [u32; 14], [u32; 16]),
}

impl View {
    /// Whether the view reads buffer memory (constant buffers, buffer views
    /// of resources or of memory): such views get host slots only for
    /// draws. So does an unordered-access view of a texture the title
    /// placed, which gets no host view on any path (`host::make`).
    pub(crate) fn is_buffer(&self) -> bool {
        const BUFFER: u32 = 1;
        match self {
            // A shader view of a texture the title placed has its host
            // texture whenever its record is there: the registry's
            // (`crate::texevents`), or the texture of the object at its
            // memory (`host::placed_texture`), whose bytes come at that
            // object's statements or from the card. Its slot is made at
            // the write.
            View::Placed(unordered, resource, _) => *unordered || resource[0] == BUFFER,
            View::Constant(..) => true,
            View::Shader(r, _) | View::Unordered(r, _, _) => {
                crate::resource::buffer_bytes(*r as This).is_some()
            }
            View::Sampler(_) | View::ConsoleSampler(_) => false,
        }
    }
}

/// Every distinct view in use; a descriptor holds a tag, an index into it
/// and the entry's generation, which survive titles copying descriptors as
/// bytes. A view of a resource lives as long as the resource: when the
/// title releases it, its entries are freed for reuse under a new
/// generation, so descriptors (and host slots made from them) naming the
/// old one go stale instead of naming whatever is made at the same address
/// next.
///
/// Views without a resource object have nothing that releases them, and a
/// title copies descriptors as bytes, so nothing says when the last
/// descriptor naming an entry is gone: such entries were kept for the run.
/// The title writes some 14,000 constant buffer views a frame,
/// each at the address its constants have that frame: 2,450,139 entries
/// after four minutes of play, 1,047 MB with the index, and 11,000 more
/// every second. So the two kinds that carry an address are not
/// entries any more: their records name them whole ([`constant_words`],
/// [`placed_words`]), and the table holds only what is bounded: views of
/// resource objects (freed with the resource), samplers (as many as there
/// are sampler states), and the shapes of placed views (their descriptions
/// without the address: as many as the title has kinds of textures and
/// sizes of buffers, however often it moves them).
struct Views {
    /// Each entry's view and generation.
    list: Vec<(View, u32)>,
    index: std::collections::BTreeMap<View, u32>,
    /// Entries naming each resource.
    by_resource: std::collections::BTreeMap<usize, Vec<u32>>,
    free: Vec<u32>,
    /// Table entries of views with no resource, oldest first
    /// ([`Views::entry`]). A placed view that no longer fits in a record
    /// becomes one of these, and nothing else ever frees it.
    ownerless: std::collections::VecDeque<(u32, u32)>,
    /// One bit an entry: an entry of [`Views::ownerless`] asked for again
    /// since it was queued or last passed over ([`Views::entry_kept`]).
    asked_again: Vec<u64>,
    /// How many shapes of views of placed memory there are
    /// ([`SHAPE_PAGES`]; the number of each: [`SHAPE_INDEX`]).
    shapes: usize,
}

static VIEWS: std::sync::Mutex<Views> = std::sync::Mutex::new(Views {
    list: Vec::new(),
    index: std::collections::BTreeMap::new(),
    by_resource: std::collections::BTreeMap::new(),
    free: Vec::new(),
    ownerless: std::collections::VecDeque::new(),
    asked_again: Vec::new(),
    shapes: 0,
});
const VIEW_TAG: u32 = u32::from_le_bytes(*b"vVIE");

/// A record is the tag and two words, `i` and `generation` (the host keeps
/// them as one 64-bit key per slot). The top two bits of `generation` say
/// what the other 62 bits are: 0, entry `i` of the table at that
/// generation; [`CONSTANT`], a constant buffer view, whole; [`PLACED`], a
/// view of placed memory: its address and the number of its shape; [`MIP`],
/// a view of a mip handle (`crate::mips`): the handle's generation and
/// index ([`crate::mips::RECORD_BITS`], in the place of the address) and
/// the number of its shape.
const KIND_SHIFT: u32 = 30;
/// Table generations stay below the kind bits (and above 0).
const GENERATIONS: u32 = (1 << KIND_SHIFT) - 1;
const CONSTANT: u32 = 1;
const PLACED: u32 = 2;
const MIP: u32 = 3;
/// Bits of a constant buffer view's address in its record: any address a
/// program can have. The 15 bits above them are its size.
const CONSTANT_ADDRESS_BITS: u32 = 47;
/// Bits of a placed view's address in its record: placed memory is title
/// memory, which lies below 1 TiB. The 22 bits above them number its shape.
const PLACED_ADDRESS_BITS: u32 = 40;
const SHAPES: usize = 1 << (62 - PLACED_ADDRESS_BITS);

/// A view of placed memory without its address: whether it is unordered
/// access, the resource description, and the view's words but the two that
/// hold the address (10 and 11).
type Shape = (bool, [u32; 14], [u32; 14]);

/// The shapes by number, in pages made as the numbers reach them. A shape
/// is written once, under [`VIEWS`]' lock, before any record names its
/// number, and stays: a record's shape is read with no lock ([`shape_at`]).
static SHAPE_PAGES: [std::sync::OnceLock<Box<[std::sync::OnceLock<Shape>]>>; SHAPES / SHAPE_PAGE] =
    [const { std::sync::OnceLock::new() }; SHAPES / SHAPE_PAGE];
const SHAPE_PAGE: usize = 1 << 10;

/// The shape numbered `n`.
fn shape_at(n: usize) -> Option<&'static Shape> {
    SHAPE_PAGES.get(n / SHAPE_PAGE)?.get()?.get(n % SHAPE_PAGE)?.get()
}

/// The shapes' numbers by their words' hash ([`shape_hash`]), read with no
/// lock: at the place a hash begins and the places after it, a shape's
/// number and one; 0 ends the search. A place is stored once, under
/// [`VIEWS`]' lock, after its shape is in its page. Twice as many places as
/// shapes, so a search ends. (The shapes are as many as the title has sizes
/// of buffers bound by address, hundreds of thousands in a session, and a
/// thread's own list holds few of them: what it does not hold is found
/// here, without the lock every recording thread would wait for.)
static SHAPE_INDEX: [std::sync::atomic::AtomicU32; SHAPES * 2] =
    [const { std::sync::atomic::AtomicU32::new(0) }; SHAPES * 2];

/// A shape's hash: its low bits place it in a thread's [`SHAPE_NUMBERS`],
/// its high bits in [`SHAPE_INDEX`].
fn shape_hash(shape: &Shape) -> u64 {
    if let Some(h) = crate::lmbsmall::pair_hash(shape.0, [&shape.1, &shape.2]) {
        return h;
    }
    let mut h = u64::from(shape.0);
    for &word in shape.1.iter().chain(&shape.2) {
        h = (h ^ u64::from(word)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^= h >> 29;
    }
    h
}

const SHAPE_INDEX_MASK: u32 = (1 << 23) - 1;
const SHAPE_TAG_SHIFT: u32 = 23;
const SHAPE_TAG_MASK: u32 = !SHAPE_INDEX_MASK;

/// `CMAC_SHAPE_TAGS`: on unless set `0`/`off`. Off, no entry of
/// [`SHAPE_INDEX`] carries a tag and a thread's own list keeps one shape a
/// place ([`shape_number`]), as before.
fn shape_tags() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_SHAPE_TAGS", "placed views' shapes found by tag and a two-way list")
}

/// The tag of a shape whose hash is `h`, where [`SHAPE_INDEX`] keeps it (0
/// with the switch off: every place then reads as a match and its shape is
/// looked at, as before).
#[inline]
fn shape_tag(h: u64) -> u32 {
    if shape_tags() { ((h as u32) << SHAPE_TAG_SHIFT) & SHAPE_TAG_MASK } else { 0 }
}

/// The number of `shape`, whose hash is `h`, from [`SHAPE_INDEX`]; the
/// place for its number if it has none.
fn shape_indexed(shape: &Shape, h: u64) -> Result<u32, usize> {
    const _: () = assert!((SHAPES * 2).is_power_of_two());
    const _: () = assert!(SHAPES <= SHAPE_INDEX_MASK as usize);
    let mut at = (h >> (64 - (SHAPES * 2).trailing_zeros())) as usize;
    let tag = shape_tag(h);
    loop {
        let entry = SHAPE_INDEX[at].load(std::sync::atomic::Ordering::Acquire);
        if entry == 0 {
            return Err(at);
        }
        if entry & SHAPE_TAG_MASK == tag {
            let n = (entry & SHAPE_INDEX_MASK) - 1;
            if shape_at(n as usize) == Some(shape) {
                return Ok(n);
            }
        }
        at = (at + 1) % (SHAPES * 2);
    }
}

/// Places of a thread's [`SHAPE_NUMBERS`], each of two shapes.
const SHAPE_NUMBERS_KEPT: usize = 1 << 9;

/// A shape in a thread's [`SHAPE_NUMBERS`], with its hash and its number.
struct CachedShape {
    hash: u64,
    number: u32,
    shape: Shape,
}

/// Shapes numbered, by where the number was had: the thread's own list,
/// [`SHAPE_INDEX`], under [`VIEWS`]' lock (diagnostics builds).
#[cfg(feature = "diagnostics")]
static SHAPES_NUMBERED: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// The report's line (diagnostics builds).
#[cfg(feature = "diagnostics")]
pub(crate) fn shapes_line(frames: f64) {
    use std::sync::atomic::Ordering::Relaxed;
    let [own, indexed, locked] = [0, 1, 2].map(|i| SHAPES_NUMBERED[i].swap(0, Relaxed) as f64 / frames);
    tracing::debug!(
        "  placed views' shapes numbered per frame: {own:.0} from the thread's own list, {indexed:.0} from the index, \
         {locked:.1} under the views' lock"
    );
}

thread_local! {
    /// (The numbers of the shapes the thread named last, each at the place its words hash
    /// to: a shape's number never changes, so the title's creates of placed views mostly
    /// find it here, with no lock. As many places as before, where another port keeps
    /// 4,096: a megabyte a thread. `CMAC_SHAPE_TAGS`, 2026-12-10.)
    static SHAPE_NUMBERS: std::cell::RefCell<Vec<[Option<CachedShape>; 2]>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The number of `shape` ([`Views::shape`]): from the thread's own list
/// where it is there, else from [`SHAPE_INDEX`], and under [`VIEWS`]' lock
/// only for a shape that has none yet.
fn shape_number(shape: Shape) -> Option<u32> {
    #[cfg(feature = "diagnostics")]
    let had = |by: usize| SHAPES_NUMBERED[by].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let h = shape_hash(&shape);
    let at = h as usize % SHAPE_NUMBERS_KEPT;
    let known = SHAPE_NUMBERS.with_borrow_mut(|kept| {
        let ways = kept.get_mut(at)?;
        if let Some(c) = &ways[0]
            && c.hash == h
            && c.shape == shape
        {
            return Some(c.number);
        }
        if let Some(c) = &ways[1]
            && c.hash == h
            && c.shape == shape
        {
            let number = c.number;
            ways.swap(0, 1);
            return Some(number);
        }
        None
    });
    if known.is_some() {
        #[cfg(feature = "diagnostics")]
        had(0);
        return known;
    }
    let n = match shape_indexed(&shape, h) {
        Ok(n) => {
            #[cfg(feature = "diagnostics")]
            had(1);
            n
        }
        Err(_) => {
            #[cfg(feature = "diagnostics")]
            had(2);
            VIEWS.lock().unwrap_or_else(|e| e.into_inner()).shape(shape, h)?
        }
    };
    SHAPE_NUMBERS.with_borrow_mut(|kept| {
        if kept.is_empty() {
            kept.resize_with(SHAPE_NUMBERS_KEPT, || [None, None]);
        }
        let ways = &mut kept[at];
        // The shape found last is the first of its place; the one before
        // it stays as the second (not with the switch off: one a place).
        if shape_tags() {
            ways[1] = ways[0].take();
        }
        ways[0] = Some(CachedShape { hash: h, number: n, shape });
    });
    Some(n)
}

#[cfg(test)]
mod shape_tests {
    use super::*;

    /// Ours (2026-12-10): a shape's number is the same from the thread's own
    /// list, from the index and at its first naming, for shapes that share a
    /// place of the list (three of them, so one is put out and found again
    /// through the index); and an entry of the index holds the number in its
    /// low bits whatever its tag.
    #[test]
    fn a_shapes_number_is_the_same_wherever_it_is_found() {
        // Shapes no other test names: a word no title view holds.
        let shape = |k: u32| -> Shape { (true, [0x5AFE_0000 | k; 14], [0xC0DE_0000 | k; 14]) };
        // Three shapes whose hashes share a place of the thread's list.
        let mut same: Vec<u32> = Vec::new();
        let place = shape_hash(&shape(0)) as usize % SHAPE_NUMBERS_KEPT;
        let mut k = 0;
        while same.len() < 3 {
            if shape_hash(&shape(k)) as usize % SHAPE_NUMBERS_KEPT == place {
                same.push(k);
            }
            k += 1;
        }
        let first: Vec<u32> = same.iter().map(|&k| shape_number(shape(k)).expect("room for a shape")).collect();
        assert!(first[0] != first[1] && first[1] != first[2] && first[0] != first[2]);
        for _ in 0..3 {
            for (i, &k) in same.iter().enumerate() {
                assert_eq!(shape_number(shape(k)), Some(first[i]));
                assert_eq!(shape_indexed(&shape(k), shape_hash(&shape(k))), Ok(first[i]));
                assert_eq!(shape_at(first[i] as usize), Some(&shape(k)));
            }
        }
        // A shape never named has a place and no number.
        let unknown = shape(0xFFFF);
        assert!(shape_indexed(&unknown, shape_hash(&unknown)).is_err());
        // The tag lies above the number.
        assert_eq!(shape_tag(u64::MAX) & SHAPE_INDEX_MASK, 0);
        assert!(SHAPES <= SHAPE_INDEX_MASK as usize);
    }
}

/// Views named whole in their records since the start: constant buffer
/// views, views of placed memory (for the memory line of a diagnostics
/// build; the title's recording threads name tens of thousands a frame,
/// and a count all of them write is a line of memory they pass between
/// them).
#[cfg(feature = "diagnostics")]
static NAMED_WHOLE: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// The two record words of the 62 bits `payload` of kind `kind`.
fn kind_words(kind: u32, payload: u64) -> [u32; 2] {
    [payload as u32, kind << KIND_SHIFT | (payload >> 32) as u32]
}

/// The 62 bits two record words carry beside their kind.
fn payload(i: u32, generation: u32) -> u64 {
    u64::from(generation & GENERATIONS) << 32 | u64::from(i)
}

/// The record words that name the constant buffer view of `size` bytes at
/// `address` whole; `None` if they cannot: an address past 47 bits, or a
/// size of 16 KiB or more that is no multiple of 256 or reaches 4 MiB (the
/// size has 15 bits: bytes below 16 KiB, else units of 256 bytes). Such a
/// view is a table entry.
fn constant_words(address: u64, size: u32) -> Option<[u32; 2]> {
    if address >> CONSTANT_ADDRESS_BITS != 0 {
        return None;
    }
    let code = if size < 1 << 14 {
        u64::from(size)
    } else if size.is_multiple_of(256) && size >> 8 < 1 << 14 {
        1 << 14 | u64::from(size >> 8)
    } else {
        return None;
    };
    Some(kind_words(CONSTANT, code << CONSTANT_ADDRESS_BITS | address))
}

/// The constant buffer view [`constant_words`] named.
fn constant_of(i: u32, generation: u32) -> View {
    let payload = payload(i, generation);
    let code = (payload >> CONSTANT_ADDRESS_BITS) as u32;
    let size = if code >> 14 == 0 { code } else { (code & 0x3fff) << 8 };
    View::Constant(payload & ((1 << CONSTANT_ADDRESS_BITS) - 1), size)
}

/// Says the count of placed views' shapes at 65,536 and at each doubling
/// after. Added 2026-12-07 for the master plan's Appendix C, item C6
/// ("check both engines for the growth"): a shape keeps every word of the
/// title's descriptions here, and those it builds on its stack carry
/// whatever lay there. In Mudskipper that made 1.6 million shapes in 3.5
/// minutes until such words were left out (its `descriptor::meaningful`);
/// past the [`SHAPES`] that have numbers, every placed view is a table
/// entry kept for the run (said once by cmac's own [`tell_once`] since its
/// #3901, which replaced ours in the 2026-12-08 merge).
/// One line per doubling, in every build.
fn shapes_said(n: usize) {
    if n >= 1 << 16 && n.is_power_of_two() {
        tracing::info!(
            shapes = n,
            of = SHAPES,
            "placed views: their shapes doubled (past {SHAPES} each new one is a table entry kept for the run)"
        );
    }
}

/// Zeroes struct padding and unused union tail words in a placed view
/// description so uninitialized stack bytes from the title do not create
/// distinct [`Shape`] entries for identical views.
fn normalize_placed_desc(unordered: bool, desc: &[u32; 16]) -> [u32; 16] {
    let mut out = [0u32; 16];
    let used = if unordered {
        match desc[1] {
            1 => 9,  // Buffer (words 0..9; word 9 is tail padding)
            2 => 3,  // Texture1D
            3 => 5,  // Texture1DArray
            4 => 4,  // Texture2D
            5 => 6,  // Texture2DArray
            8 => 5,  // Texture3D
            _ => 10, // Unknown dimension: keep all 10 view words
        }
    } else {
        match desc[1] {
            1 => 9,  // Buffer (word 3 padding, words 4..9 fields, word 9 tail padding)
            2 => 7,  // Texture1D
            3 => 9,  // Texture1DArray
            4 => 8,  // Texture2D
            5 => 10, // Texture2DArray
            6 => 4,  // Texture2DMS
            7 => 6,  // Texture2DMSArray
            8 => 7,  // Texture3D
            9 => 7,  // TextureCube
            10 => 9, // TextureCubeArray
            11 => 6, // RaytracingAccelerationStructure
            _ => 10, // Unknown dimension: keep all 10 view words
        }
    };
    out[..used].copy_from_slice(&desc[..used]);
    if !unordered {
        // Alignment padding between Shader4ComponentMapping (offset 8) and the 8-byte-aligned union (offset 16).
        out[3] = 0;
    }
    out[10] = desc[10];
    out[11] = desc[11];
    // Words 12..16 are console-only trailing fields never read by the host layer.
    out
}

/// A placed view's shape and its address.
fn shape_of(unordered: bool, resource: &[u32; 14], desc: &[u32; 16]) -> (Shape, u64) {
    let resource = crate::resource::placed_desc_key(resource);
    let desc = normalize_placed_desc(unordered, desc);
    let mut rest = [0u32; 14];
    rest[..10].copy_from_slice(&desc[..10]);
    rest[10..].copy_from_slice(&desc[12..]);
    (
        (unordered, resource, rest),
        u64::from(desc[10]) | u64::from(desc[11]) << 32,
    )
}

/// The record words that name the view of placed memory at `address` with
/// shape number `shape`.
fn placed_words(shape: u32, address: u64) -> [u32; 2] {
    kind_words(PLACED, u64::from(shape) << PLACED_ADDRESS_BITS | address)
}

/// The view of placed memory [`placed_words`] named, or of a mip handle
/// [`mip_words`] named.
fn placed_of(i: u32, generation: u32) -> Option<View> {
    let payload = payload(i, generation);
    let bits = payload & ((1 << PLACED_ADDRESS_BITS) - 1);
    let address = if generation >> KIND_SHIFT == MIP { crate::mips::from_record(bits) } else { bits };
    let &(unordered, resource, rest) = shape_at((payload >> PLACED_ADDRESS_BITS) as usize)?;
    let mut desc = [0u32; 16];
    desc[..10].copy_from_slice(&rest[..10]);
    (desc[10], desc[11]) = (address as u32, (address >> 32) as u32);
    desc[12..].copy_from_slice(&rest[10..]);
    Some(View::Placed(unordered, resource, desc))
}

/// The record words that name the view of the mip handle `handle` with
/// shape number `shape`: the handle's [`crate::mips::RECORD_BITS`] bits
/// where a placed view has its address.
fn mip_words(shape: u32, handle: u64) -> [u32; 2] {
    const _: () = assert!(crate::mips::RECORD_BITS == PLACED_ADDRESS_BITS);
    kind_words(MIP, u64::from(shape) << PLACED_ADDRESS_BITS | crate::mips::to_record(handle))
}

/// How many table entries of views without a resource are kept
/// ([`Views::ownerless`]). Once the shapes of placed views are full (the
/// title makes far more of them than it has kinds of textures when their
/// padding is left as the stack held it: 4,194,304 after half an hour),
/// every placed view it writes becomes such an entry, some 15,000 a second.
/// Kept for the run they took 16.7 GB after 70 minutes and the frame time
/// doubled, which is the slowdown and the stuttering sound after long play.
/// A descriptor names the view it was written with for a frame or a few, so
/// the oldest of a million are long out of use. `CMAC_OWNERLESS_VIEWS=<n>`
/// keeps `n` (0: all, as before).
fn ownerless_cap() -> usize {
    static CAP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        std::env::var("CMAC_OWNERLESS_VIEWS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(1 << 20)
    })
}

/// How full the views' table is, for [`fill_line`]: placed views' shapes
/// numbered, table entries of views without a resource kept, and placed
/// views since the last line that found the shapes full (each took
/// [`VIEWS`]' lock to become such an entry). Written under that lock, on
/// the paths that number a new shape or make a new entry only.
static FILL: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];
/// Whether the shapes have been full, and the entries without a resource at
/// their cap, yet: each is told once.
static FILL_TOLD: [std::sync::atomic::AtomicBool; 2] = [const { std::sync::atomic::AtomicBool::new(false) }; 2];

/// Tells once that `FILL_TOLD[which]` has happened.
fn tell_once(which: usize, text: impl FnOnce() -> String) {
    use std::sync::atomic::Ordering::Relaxed;
    if !FILL_TOLD[which].load(Relaxed) && !FILL_TOLD[which].swap(true, Relaxed) {
        tracing::warn!("{}", text());
    }
}

/// Whether a line kept to one every `every` ms is due at `now`: the first
/// caller at or past `next` moves it on.
fn due(next: &std::sync::atomic::AtomicU64, now: u64, every: u64) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let at = next.load(Relaxed);
    now >= at && next.compare_exchange(at, now + every, Relaxed, Relaxed).is_ok()
}

/// The text of [`fill_line`].
fn fill_text(shapes: u64, ownerless: u64, cap: usize, full: u64) -> String {
    let cap = if cap == 0 { "no cap".to_owned() } else { format!("cap {cap}") };
    format!(
        "views' table: placed views' shapes {shapes} of {SHAPES} ({:.1}%); entries without a resource {ownerless} \
         ({cap}); placed views that found the shapes full since the last line: {full}",
        shapes as f64 * 100.0 / SHAPES as f64,
    )
}

/// One line every five minutes (all builds) on how full the views' table
/// is: a long session slows as the shapes of placed views fill and new
/// placed views then become entries under [`VIEWS`]' lock.
pub(crate) fn fill_line() {
    use std::sync::atomic::Ordering::Relaxed;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if !due(&NEXT, crate::host::now_ms(), 300_000) {
        return;
    }
    let text = fill_text(FILL[0].load(Relaxed), FILL[1].load(Relaxed), ownerless_cap(), FILL[2].swap(0, Relaxed));
    tracing::info!("{text}");
}

impl Views {
    /// The number of `shape`, a new one if it is not there yet; `None` when
    /// the shapes are full (the view is then a table entry).
    fn shape(&mut self, shape: Shape, h: u64) -> Option<u32> {
        // (Another thread may have numbered it since the caller looked.)
        let place = match shape_indexed(&shape, h) {
            Ok(n) => return Some(n),
            Err(place) => place,
        };
        if self.shapes >= SHAPES {
            FILL[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            tell_once(0, || format!("views' table: placed views' shapes are full ({SHAPES}); new ones become entries"));
            return None;
        }
        let at = self.shapes;
        let page = SHAPE_PAGES[at / SHAPE_PAGE].get_or_init(|| (0..SHAPE_PAGE).map(|_| std::sync::OnceLock::new()).collect());
        let _ = page[at % SHAPE_PAGE].set(shape);
        self.shapes += 1;
        // (The plan's C6 check, 2026-12-07: [`shapes_said`].)
        shapes_said(self.shapes);
        FILL[0].store(self.shapes as u64, std::sync::atomic::Ordering::Relaxed);
        SHAPE_INDEX[place].store(shape_tag(h) | (at as u32 + 1), std::sync::atomic::Ordering::Release);
        Some(at as u32)
    }

    /// The record words of `view` as a table entry: its entry (a new or a
    /// freed one if the view is not there yet) and that entry's generation.
    fn entry(&mut self, view: View) -> [u32; 2] {
        self.entry_kept(view, ownerless_cap())
    }

    /// [`entry`](Self::entry), keeping at most `cap` entries of views
    /// without a resource (0: all).
    ///
    /// Past the cap the oldest entry goes, unless the title asked for its
    /// view again since it was queued: that one is queued again (a second
    /// chance) and the next oldest is looked at. Evicting by creation alone
    /// dropped a view the title was still using, as on a drive back into
    /// an area seen before, whose slots then read as no view (#3237). The
    /// cap, and so the memory, stay as they were; each entry is passed over
    /// at most once for each time it is asked for again.
    fn entry_kept(&mut self, view: View, cap: usize) -> [u32; 2] {
        let ownerless = view.resources() == [0, 0] && matches!(view, View::Constant(..) | View::Placed(..));
        let fresh = !self.index.contains_key(&view);
        let words = self.entry_made(view);
        if !ownerless {
            return words;
        }
        let i = words[0] as usize;
        let bit = 1u64 << (i % 64);
        if !fresh {
            if cap != 0 {
                if self.asked_again.len() <= i / 64 {
                    self.asked_again.resize(i / 64 + 1, 0);
                }
                self.asked_again[i / 64] |= bit;
            }
            return words;
        }
        if let Some(word) = self.asked_again.get_mut(i / 64) {
            *word &= !bit;
        }
        // Room is made before the new entry is queued, so it is never the
        // one passed over to.
        while cap != 0 && self.ownerless.len() >= cap {
            tell_once(1, || format!("views' table: entries without a resource reached their cap ({cap})"));
            let (i, generation) = self.ownerless.pop_front().expect("as long as cap");
            let (word, bit) = (i as usize / 64, 1u64 << (i % 64));
            let current = self.list.get(i as usize).is_some_and(|&(_, g)| g == generation);
            if current && self.asked_again.get(word).is_some_and(|bits| bits & bit != 0) {
                self.asked_again[word] &= !bit;
                self.ownerless.push_back((i, generation));
            } else {
                self.free_ownerless(i, generation);
            }
        }
        self.ownerless.push_back((words[0], words[1]));
        FILL[1].store(self.ownerless.len() as u64, std::sync::atomic::Ordering::Relaxed);
        words
    }

    /// Frees entry `i` if it still holds the view it had at `generation`
    /// (it may have been freed and made again for another view since).
    /// A slot still naming that generation reads as no view. The host
    /// descriptor stays until the title writes the slot again: these are
    /// the oldest of a million, and a placed view is rewritten within a
    /// frame, so telling the heap pass to remake them would null a slot
    /// the title has not replaced yet.
    fn free_ownerless(&mut self, i: u32, generation: u32) {
        let Some((view, current)) = self.list.get(i as usize).cloned() else {
            return;
        };
        if current != generation || self.index.get(&view) != Some(&i) {
            return;
        }
        self.index.remove(&view);
        self.list[i as usize].1 = ((generation + 1) & GENERATIONS).max(1);
        // sc-streaming-09: the lock-free copy (`CMAC_AMD_VIEWS_LOCKFREE`; off: nothing).
        crate::amd_speed::descriptors::views_lock::mirror(i, &view, self.list[i as usize].1);
        self.free.push(i);
    }

    fn entry_made(&mut self, view: View) -> [u32; 2] {
        let i = match self.index.get(&view) {
            Some(&i) => i,
            None => {
                let i = match self.free.pop() {
                    Some(i) => {
                        self.list[i as usize].0 = view.clone();
                        i
                    }
                    None => {
                        self.list.push((view.clone(), 1));
                        self.list.len() as u32 - 1
                    }
                };
                for r in view.resources().into_iter().filter(|&r| r != 0) {
                    self.by_resource.entry(r).or_default().push(i);
                }
                // sc-streaming-09: the lock-free copy (`CMAC_AMD_VIEWS_LOCKFREE`; off: nothing).
                crate::amd_speed::descriptors::views_lock::mirror(i, &view, self.list[i as usize].1);
                self.index.insert(view, i);
                i
            }
        };
        [i, self.list[i as usize].1]
    }
}

/// The two words that name `view` in a record: the view itself where its
/// kind allows ([`Views`]), else its table entry.
fn words_for(view: View) -> [u32; 2] {
    match &view {
        View::Constant(address, size) => {
            if let Some(words) = constant_words(*address, *size) {
                #[cfg(feature = "diagnostics")]
                NAMED_WHOLE[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return words;
            }
        }
        View::Placed(unordered, resource, desc) => {
            let (shape, address) = shape_of(*unordered, resource, desc);
            if crate::mips::is_handle(address)
                && let Some(shape) = shape_number(shape)
            {
                return mip_words(shape, address);
            }
            if address >> PLACED_ADDRESS_BITS == 0
                && let Some(shape) = shape_number(shape)
            {
                #[cfg(feature = "diagnostics")]
                NAMED_WHOLE[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return placed_words(shape, address);
            }
        }
        _ => {}
    }
    // sc-streaming-09: timed with the W0 counters or `CMAC_AMD_VIEWS_LOCKFREE` (off: `lock()`).
    use crate::amd_speed::descriptors::views_lock::{Site, lock};
    lock(&VIEWS, Site::WordsFor).entry(view)
}

/// For the memory line: the distinct views kept ([`Views`]), those of them
/// free for reuse, and the bytes the table and its index hold for them (an
/// estimate: an entry of the table, and one of the index with its share of
/// a tree node; the shapes, and the pages of their index); then the entries that are constant
/// buffer views and views of placed memory (those that did not fit a
/// record), the shapes of
/// placed views kept, and the views named whole in their records since the
/// start: constant buffer views, views of placed memory.
#[cfg(feature = "diagnostics")]
pub(crate) fn views_kept() -> [u64; 8] {
    use std::sync::atomic::Ordering::Relaxed;
    let views = VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    let each = size_of::<(View, u32)>() as u64;
    let shape = size_of::<Shape>() as u64;
    let (mut constants, mut placed) = (0, 0);
    for (view, _) in &views.list {
        match view {
            View::Constant(..) => constants += 1,
            View::Placed(..) => placed += 1,
            _ => {}
        }
    }
    [
        views.list.len() as u64,
        views.free.len() as u64,
        views.list.capacity() as u64 * each
            + views.index.len() as u64 * each * 3 / 2
            + views.asked_again.capacity() as u64 * 8
            + views.shapes.next_multiple_of(SHAPE_PAGE) as u64 * shape
            // (The index: a page for each shape until all its pages are touched.)
            + (views.shapes as u64 * 4096).min(SHAPES as u64 * 8),
        constants,
        placed,
        views.shapes as u64,
        NAMED_WHOLE[0].load(Relaxed),
        NAMED_WHOLE[1].load(Relaxed),
    ]
}

impl View {
    /// The resource objects the view names.
    fn resources(&self) -> [usize; 2] {
        match *self {
            View::Shader(r, _) => [r, 0],
            View::Unordered(r, counter, _) => [r, counter],
            _ => [0, 0],
        }
    }

    /// The texture object the view is of, if that texture has no host copy
    /// yet (`crate::resource::host_waits`): a slot written with such a
    /// view is left null until the texture is first used.
    fn waiting_texture(&self) -> Option<usize> {
        match *self {
            View::Shader(r, _) | View::Unordered(r, _, _)
                if crate::resource::host_waits(r as This) =>
            {
                Some(r)
            }
            _ => None,
        }
    }

    /// The texture a view made at a slot is of: the object it names, or of one placed at a
    /// texture object's memory the texture made for such views (`host::placed_texture`).
    fn texture(&self) -> Option<View> {
        match self {
            View::Placed(false, ..) => host::placed_texture(self),
            View::Shader(..) | View::Unordered(..) => Some(self.clone()),
            _ => None,
        }
    }

    /// [`View::waiting_texture`] of a view that was made and shows nothing.
    fn short_texture(&self) -> Option<usize> {
        self.texture()?.waiting_texture()
    }
}

/// Title slots (their handles) written with a view of a texture object
/// that had no host copy then, by texture. A title texture gets its host
/// copy on first use (`resource.rs` `Hosted`), and the title
/// writes each texture's views into its view heap when it creates the
/// texture: making those host slots would make every host copy at once.
/// They are made when the texture is: translated shaders index the heap
/// directly, so a slot is not always made again by the draw that reads it.
/// A texture the title fills gets its copy for them when it has both a
/// statement of the title's and a slot here, whichever comes second: at the
/// view's write if the statement stands (`host::HostHeap::mirror_by`), at
/// the statement if slots wait (`crate::texevents` `feed`). With no
/// statement its slots stay null, which read the zeros its copy would hold.
///
/// A set of each: a texture the system has no memory for goes on waiting while
/// the title copies its views into table after table, each of which comes here
/// (2026-12-30). It holds a slot of the title's heaps once, so no more than
/// they have, and none is lost.
static WAITING: std::sync::Mutex<std::collections::BTreeMap<usize, std::collections::BTreeSet<u64>>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Textures given their host copy since [`make_waiting`] last ran.
static MADE_LATE: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

/// Textures the title fills and has stated written whose view a slot made
/// inside a submission's drain was found to hold, with no host copy
/// ([`stated_late`]): the next submission makes their copies.
static STATED_LATE: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

/// A slot made inside a submission's drain holds a view of `resource`, a
/// texture the title fills and has stated written, which has no host copy.
/// Made there, the copy's fill (`crate::texevents` `object_made`) would be
/// sent with the next submission, behind the lists this one sends: the slot
/// waits ([`wait_for`]) and the next submission makes the copy, then the
/// slot, then sends the fill ([`make_waiting`], `Host::object_send`).
/// So does a slot whose write found no statement and whose texture was
/// stated written before the slot was waiting: that statement found no slot
/// (`host::HostHeap::mirror_by`).
pub(crate) fn stated_late(resource: usize) {
    STATED_LATE.lock().unwrap_or_else(|e| e.into_inner()).push(resource);
}

/// Whether slots wait for the host copy of texture `resource` ([`WAITING`]).
pub(crate) fn waits(resource: usize) -> bool {
    WAITING.lock().unwrap_or_else(|e| e.into_inner()).get(&resource).is_some_and(|slots| !slots.is_empty())
}

/// Diagnostics, since the start: what the title's statements made.
/// Slots made at
/// the write of a shader view the title placed at an object's memory, and
/// those of them the host made no view for; host copies of textures the
/// title fills made at a view's write because the title had stated them
/// written, and such views found by a slot made inside a drain (left to
/// the next submission); host copies made at a statement because slots
/// waited for them.
#[cfg(feature = "diagnostics")]
pub(crate) static MAKINGS: [std::sync::atomic::AtomicU64; 5] = [const { std::sync::atomic::AtomicU64::new(0) }; 5];
#[cfg(feature = "diagnostics")]
pub(crate) const PLACED_AT_WRITE: usize = 0;
#[cfg(feature = "diagnostics")]
pub(crate) const PLACED_AT_WRITE_NULL: usize = 1;
#[cfg(feature = "diagnostics")]
pub(crate) const COPY_AT_WRITE: usize = 2;
#[cfg(feature = "diagnostics")]
pub(crate) const COPY_LEFT_BY_DRAIN: usize = 3;
#[cfg(feature = "diagnostics")]
pub(crate) const COPY_AT_STATEMENT: usize = 4;

/// The report's line of [`MAKINGS`] (diagnostics builds).
#[cfg(feature = "diagnostics")]
pub(crate) fn makings_line() {
    let [placed, null, write, drain, statement] = MAKINGS.each_ref().map(|c| c.load(std::sync::atomic::Ordering::Relaxed));
    tracing::debug!(
        "texture views made at the title's statements since the start: {placed} slots made at the write of a view \
         placed at an object's memory ({null} of them null: the host made no view); host copies of textures the \
         title fills made because the title had stated them written: {write} at a view's write ({drain} more found \
         by a slot made inside a drain and left to the next submission), {statement} at the statement for slots \
         that waited"
    );
}

/// Title texture `resource` was given its host copy (called under that
/// texture's own lock: nothing else is locked here).
pub(crate) fn texture_made(resource: usize) {
    MADE_LATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(resource);
}

/// The slot at `handle` was written with a view of texture `resource`,
/// which has no host copy: it waits for one.
fn wait_for(resource: usize, handle: u64) {
    /// A texture with more slots waiting than this is in use for all we
    /// know (its views are being copied about): its host copy is made.
    const MOST: usize = 64;
    let many = {
        let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
        let slots = waiting.entry(resource).or_default();
        slots.insert(handle);
        slots.len() > MOST
    };
    if many {
        // Makes it, and notes it made. (Made by another thread by now: noted
        // too, and `make_waiting` had not taken these slots when this one was
        // added to them, so it takes them all.)
        let _ = crate::resource::host_copy(resource as This);
    } else if !crate::resource::host_waits(resource as This) {
        // Made by another thread since the slot was looked at: that making
        // may have been taken by `make_waiting` before this slot was noted.
        texture_made(resource);
    }
}

/// Makes the host slots that waited for a texture's host copy, for the
/// textures made since the last call. Called before a submission runs, by
/// the thread that submits: a slot is read when a list runs.
pub(crate) fn make_waiting() {
    // The copies a drain left to this submission ([`stated_late`]), first:
    // each making notes its texture made, for the slots below.
    let stated = std::mem::take(&mut *STATED_LATE.lock().unwrap_or_else(|e| e.into_inner()));
    for resource in stated {
        crate::resource::host_copy_stated(resource as This);
    }
    let made = std::mem::take(&mut *MADE_LATE.lock().unwrap_or_else(|e| e.into_inner()));
    for resource in made {
        let handles = WAITING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&resource);
        for handle in handles.into_iter().flatten() {
            // Only if the slot still holds a view of that texture: the
            // title may have written it since (and a view of another
            // texture without a host copy must go on waiting).
            // (Looked up first: the handle is read only while its heap is
            // there.)
            let Some((heap, index)) = shader_slot(handle) else {
                continue;
            };
            let same = match view(handle).and_then(|view| view.texture()) {
                Some(View::Shader(r, _) | View::Unordered(r, _, _)) => r == resource,
                _ => false,
            };
            if same && let Some(Some(host)) = heap.host.get() {
                host.mirror(index, handle, true);
            }
        }
    }
}

fn record(handle: u64, view: View) {
    if write_record(handle, view) {
        mirror(handle, host::By::Write);
        in_a_table(handle);
    }
}

/// 2026-12-30. A view the title made itself lies at `handle`, its host slot made too: a persistent
/// table it is in counts the write, as it counts a copy ([`copy_simple`]). A list and a stage that
/// know the table by that count then read it again. (The title is known to write those tables by
/// copies alone, but nothing holds it to that, and no such view was ever looked for. Two compares
/// for a view elsewhere.)
#[inline]
fn in_a_table(handle: u64) {
    crate::tablefill::written(handle, 1);
}

/// Writes `view`'s record at `handle` without making the host slot. False
/// for no slot.
fn write_record(handle: u64, view: View) -> bool {
    if handle == 0 {
        return false;
    }
    // A sampler's slot is 16 bytes; a view's 32, whose words past the
    // record carry nothing.
    let carried = (!matches!(view, View::Sampler(_) | View::ConsoleSampler(_))).then_some([0; 5]);
    let [i, generation] = words_for(view);
    write_words(handle, i, generation, carried);
    true
}

/// Writes the record words of view entry `i` of `generation` at `handle`
/// (not 0); in a view's slot (32 bytes) with the five words `carried`
/// after them ([`Record::carried`]).
fn write_words(handle: u64, i: u32, generation: u32, carried: Option<[u32; 5]>) {
    crate::tablefill::will_write(handle, 1);
    let _writing = writing(handle);
    match carried {
        Some([a, b, c, d, e]) => {
            // SAFETY: the handle is a view's descriptor slot, 32 bytes.
            unsafe { (handle as *mut [u32; 8]).write_unaligned([VIEW_TAG, i, generation, a, b, c, d, e]) };
        }
        // SAFETY: the handle is a descriptor slot, at least 16 bytes.
        None => unsafe { (handle as *mut [u32; 3]).write_unaligned([VIEW_TAG, i, generation]) },
    }
}

/// A slot's record is read by threads other than the one that writes it:
/// the title writes records on its threads (view creation, descriptor
/// copies) while recording threads make host slots from them at binds and
/// the submitting thread at its drain ([`read_record`]). A record is
/// several words, and a read that met a write half done would take the
/// index of one record with the generation of another: a lookup that
/// misses, or names another view.
///
/// So every write of a record the layer makes is counted in a stripe of
/// record addresses ([`writing`]): the low bits of the stripe's word count
/// the writes under way, the bits above ([`STRIPE_DONE`]) the writes done.
/// A reader reads the stripe's word, the record, and the word again, and
/// keeps what it read only if no write was under way and none finished
/// meanwhile; else it reads again. The reader pays two loads and takes no
/// lock; writers in a stripe count with no lock either, and the stripes
/// are a line of memory each, so writers of slots apart do not share one
/// (slots in a row lie in stripes in a row).
///
/// The title's own stores into records are not counted: the pool's push
/// of a freed slot (`crate::slotfree`) stores one word, the free list's
/// link, over the tag, and the transient tables' fill
/// (`descriptor_table_fill`) copies each record as one 32-byte store. A
/// reader reads a record's first 16 bytes, which hold the tag, index and
/// generation, as one aligned 16-byte load ([`read_words`]), which the
/// processors with AVX the title needs carry out whole; against those
/// stores it reads the record before or after, never a mix.
#[repr(align(128))]
struct Stripe(std::sync::atomic::AtomicU64);
// 2026-12-20.
const STRIPES: usize = 4096;
static STRIPE: [Stripe; STRIPES] = [const { Stripe(std::sync::atomic::AtomicU64::new(0)) }; STRIPES];
/// A stripe's word: the writes under way below this, the writes done in
/// units of it.
// Preserve the 16-bit writer count and reserve a bit for sleeping readers. Neither the
// stripe mapping nor descriptor bytes change.
const STRIPE_PARKED: u64 = 1 << 16;
const STRIPE_WRITERS: u64 = STRIPE_PARKED - 1;
const STRIPE_DONE: u64 = STRIPE_PARKED << 1;

/// The stripe of the record at `handle`: by its 32-byte slot (its 256 bytes with
/// `CMAC_DESCRIPTOR_COARSE_STRIPES`, [`stripes::stripe_shift`]).
#[inline(always)]
fn stripe(handle: u64) -> &'static std::sync::atomic::AtomicU64 {
    const _: () = assert!(STRIPES.is_power_of_two());
    let slot = (handle >> (5 + stripes::stripe_shift())) as usize;
    &STRIPE[(slot ^ (slot >> 12) ^ (slot >> 24)) & (STRIPES - 1)].0
}

/// A write of the record at a handle under way ([`writing`]).
pub(crate) struct Writing(&'static std::sync::atomic::AtomicU64);

impl Drop for Writing {
    fn drop(&mut self) {
        // The record's words are stored before the write counts done.
        use std::sync::atomic::Ordering::Release;
        let old = self.0.fetch_add(STRIPE_DONE - 1, Release);
        if old & (STRIPE_PARKED | STRIPE_WRITERS) == STRIPE_PARKED | 1 {
            self.0.fetch_and(!STRIPE_PARKED, Release);
            crate::fence::wake_address(self.0.as_ptr().cast());
        }
    }
}

/// The layer is about to write the record at `handle` (its stores follow,
/// and end when the guard goes): readers of the stripe read again until it
/// is done ([`Stripe`]). Holds no lock; nothing is to be waited for while
/// a guard is held.
pub(crate) fn writing(handle: u64) -> Writing {
    use std::sync::atomic::{Ordering, fence};
    let stripe = stripe(handle);
    stripe.fetch_add(1, Ordering::Relaxed);
    // The count is seen before any of the record's words.
    fence(Ordering::Release);
    Writing(stripe)
}

/// Spin iterations in [`read_record`] before sleeping 1 ms.
///
/// 32 spins (~1 µs) caused command-list recording threads to hit 1 ms sleeps
/// on ordinary, unpreempted writes to other slots in the same stripe, producing
/// periodic 50–100 ms frame-time spikes on Windows (first measured in #923).
/// 2048 spins (~tens of µs) lets normal writers finish without sleeping while
/// still backing off to 1 ms when a writer is genuinely preempted.
const READ_SPINS: u32 = 2048;

// 2026-12-15: opt-in early parking for a preempted writer. Register
// against the exact sampled word, so a completed write cannot leave a
// reader asleep. One millisecond also bounds a missed or unavailable wake.
#[cold]
fn park_reader(stripe: &std::sync::atomic::AtomicU64, observed: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let expected = observed | STRIPE_PARKED;
    if observed & STRIPE_WRITERS == 0
        || (observed != expected && stripe.compare_exchange(observed, expected, Relaxed, Relaxed).is_err())
    {
        return;
    }
    // SAFETY: both aligned words live until this bounded wait returns.
    unsafe {
        crate::fence::wait_on_address(stripe.as_ptr().cast(), std::ptr::from_ref(&expected).cast(), 8, 1);
    }
}

fn park_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| crate::rev3::enabled("CMAC_DESCRIPTOR_PARK"))
}

/// The first `N` words of the record at `handle` (3: tag, index,
/// generation; 8: a view's whole record), never parts of two writes
/// ([`Stripe`]).
pub(crate) fn read_record<const N: usize>(handle: u64) -> [u32; N] {
    #[cfg(test)]
    use read_tests::read_words;
    read_striped(handle, read_words::<N>)
}

/// [`read_record`] with the load `load` of the record at a handle.
#[inline]
fn read_striped<W>(handle: u64, mut load: impl FnMut(u64) -> W) -> W {
    #[cfg(test)]
    use read_tests::{sleep, spin_loop, yield_now};
    #[cfg(not(test))]
    use std::{hint::spin_loop, thread::{sleep, yield_now}};
    use std::sync::atomic::{Ordering, fence};
    let stripe = stripe(handle);
    let mut spins_left = READ_SPINS;
    #[cfg(feature = "diagnostics")]
    let mut again = false;
    loop {
        let before = stripe.load(Ordering::Acquire);
        if before & STRIPE_WRITERS == 0 {
            let words = load(handle);
            // The words are read before the stripe is read again.
            fence(Ordering::Acquire);
            if stripe.load(Ordering::Relaxed) == before {
                #[cfg(feature = "diagnostics")]
                if again {
                    RECORDS[READS_RETRIED].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                return words;
            }
        }
        #[cfg(feature = "diagnostics")]
        {
            again = true;
        }
        // A preempted lower-priority writer needs a runnable CPU to finish.
        // Yielding only to other runnable peers can keep all cores busy.
        // 2026-12-15: do not read configuration on an uncontended load.
        // On wake recheck both the writer count and the entire generation.
        if spins_left == READ_SPINS - 128 && before & STRIPE_WRITERS != 0 && park_enabled() {
            let since = crate::rev3::start();
            park_reader(stripe, before);
            crate::rev3::elapsed(crate::rev3::Metric::DescriptorUs, since);
            spins_left = READ_SPINS;
        } else if spins_left > 0 {
            spins_left -= 1;
            // 2026-12-22, another port: four chances for a writer that lost its processor
            // (`CMAC_DESC_READ_YIELD`).
            if stripes::yield_on_retry(READ_SPINS - spins_left) {
                yield_now();
            } else {
                spin_loop();
            }
        } else {
            let since = crate::rev3::start();
            sleep(std::time::Duration::from_millis(1));
            crate::rev3::elapsed(crate::rev3::Metric::DescriptorUs, since);
        }
    }
}

// 2026-12-17. Take one acquire fence for a small transient table. Each descriptor must be
// coherent individually. Retry a racing slot through the normal spin and park reader.
pub(crate) const TABLE_BATCH: usize = 32;

pub(crate) fn snapshot_table(table: u64, entries: &[u32], out: &mut [[u64; 4]]) {
    snapshot_slots(table, entries, out, read_words::<8>);
}

fn snapshot_slots(table: u64, entries: &[u32], out: &mut [[u64; 4]], mut load: impl FnMut(u64) -> [u32; 8]) {
    use std::sync::atomic::{Ordering, fence};
    assert_eq!(entries.len(), out.len());
    if stripes::single_pass() {
        let handle_of = |&entry: &u32| match table.checked_add(u64::from(entry & crate::tablefill::INDEX) * 32) {
            Some(handle) if table != 0 => handle,
            _ => 0,
        };
        return stripes::read_records_single_pass(entries, out, handle_of, load, std::convert::identity);
    }
    let mut pending = [(0, &STRIPE[0].0, 0); TABLE_BATCH];
    let slots = &mut pending[..entries.len()];
    // 2026-12-20.
    for ((slot, &entry), words) in slots.iter_mut().zip(entries).zip(out.iter_mut()) {
        let offset = u64::from(entry & crate::tablefill::INDEX) * 32;
        let handle = table.checked_add(offset).filter(|&p| table != 0 && p <= u64::MAX - 31).unwrap_or(0);
        let counter = stripe(handle);
        let before = counter.load(Ordering::Acquire);
        *slot = (handle, counter, before);
        if handle == 0 {
            *words = [0; 4];
        } else if before & STRIPE_WRITERS == 0 {
            // SAFETY: the caller checked each slot against the heap. Both
            // arrays have identical size and admit every bit pattern.
            *words = unsafe { std::mem::transmute::<[u32; 8], [u64; 4]>(load(handle)) };
        }
    }
    fence(Ordering::Acquire);
    for (&(handle, counter, before), words) in slots.iter().zip(out) {
        if handle != 0 && (before & STRIPE_WRITERS != 0 || counter.load(Ordering::Relaxed) != before) {
            // SAFETY: same slot and array sizes as the uncontended case.
            *words = unsafe { std::mem::transmute::<[u32; 8], [u64; 4]>(read_record::<8>(handle)) };
        }
    }
}

/// 2026-12-20. The records at `handles` (0, or one too near the end of the address space:
/// zeros), each whole, with one acquire fence a batch of up to [`TABLE_BATCH`]; a slot a
/// writer met is read again alone. As [`snapshot_table`], each record is coherent, not
/// the table at one instant.
// (Kept for callers with initialised room; the stand snapshot takes the uninit form.)
#[allow(dead_code)]
pub(crate) fn read_records_handles(handles: &[u64], out: &mut [[u64; 4]]) {
    // SAFETY: `MaybeUninit<T>` has `T`'s layout, and every element is
    // written with an initialised value only.
    let out = unsafe { &mut *(std::ptr::from_mut(out) as *mut [std::mem::MaybeUninit<[u64; 4]>]) };
    read_records_handles_uninit(handles, out);
}

/// [`read_records_handles`] into room not yet written: every element of
/// `out` is written on return, so a caller needs no zeroing first.
pub(crate) fn read_records_handles_uninit(handles: &[u64], out: &mut [std::mem::MaybeUninit<[u64; 4]>]) {
    read_records_with(handles, out, read_words::<8>);
}

fn read_records_with(
    handles: &[u64],
    out: &mut [std::mem::MaybeUninit<[u64; 4]>],
    mut load: impl FnMut(u64) -> [u32; 8],
) {
    use std::sync::atomic::{Ordering, fence};
    assert_eq!(handles.len(), out.len());
    let as_records = |w: [u32; 8]| {
        // SAFETY: both arrays have identical size and admit every bit pattern.
        unsafe { std::mem::transmute::<[u32; 8], [u64; 4]>(w) }
    };
    if stripes::single_pass() {
        return stripes::read_records_single_pass(handles, out, |&handle| handle, load, std::mem::MaybeUninit::new);
    }
    for (handles, out) in handles.chunks(TABLE_BATCH).zip(out.chunks_mut(TABLE_BATCH)) {
        let mut pending = [(0, &STRIPE[0].0, 0); TABLE_BATCH];
        let slots = &mut pending[..handles.len()];
        for ((slot, &handle), words) in slots.iter_mut().zip(handles).zip(out.iter_mut()) {
            let handle = if handle > u64::MAX - 31 { 0 } else { handle };
            let counter = stripe(handle);
            let before = counter.load(Ordering::Acquire);
            *slot = (handle, counter, before);
            if handle == 0 {
                words.write([0; 4]);
            } else if before & STRIPE_WRITERS == 0 {
                words.write(as_records(load(handle)));
            } else {
                // Read again below, alone; written now so all are written.
                words.write([0; 4]);
            }
        }
        fence(Ordering::Acquire);
        for (&(handle, counter, before), words) in slots.iter().zip(out.iter_mut()) {
            if handle != 0 && (before & STRIPE_WRITERS != 0 || counter.load(Ordering::Relaxed) != before) {
                words.write(as_records(read_record::<8>(handle)));
            }
        }
    }
}

#[test]
fn read_records_handles_batches_and_retries_changed_slots() {
    let data: Vec<[u64; 4]> = (0..40u64).map(|i| [i, i + 1, i + 2, i + 3]).collect();
    let mut handles: Vec<u64> = data.iter().map(|r| std::ptr::from_ref(r) as u64).collect();
    handles[3] = 0;
    handles[5] = u64::MAX;
    let raced = handles[7];
    // (Once: a read that checks each record as it is read loads it again itself.)
    let mut met = false;
    let mut out = vec![std::mem::MaybeUninit::<[u64; 4]>::uninit(); handles.len()];
    read_records_with(&handles, &mut out, |handle| {
        if handle == raced && !std::mem::replace(&mut met, true) {
            drop(writing(handle));
            [u32::MAX; 8]
        } else {
            read_words(handle)
        }
    });
    // SAFETY: every element is written on return.
    let out: Vec<[u64; 4]> = out.into_iter().map(|w| unsafe { w.assume_init() }).collect();
    for (k, record) in out.iter().enumerate() {
        let want = if k == 3 || k == 5 { [0; 4] } else { data[k] };
        assert_eq!(*record, want, "record {k}");
    }
    let mut again = [[9; 4]; 2];
    read_records_handles(&handles[..2], &mut again);
    assert_eq!(again, [data[0], data[1]]);
}

// 2026-12-17. Force a generation change between the reads and the
// shared fence. A torn sample must lose even for repeated sparse indices.
#[test]
fn transient_snapshot_retries_changed_slots() {
    let data = [[12u64; 4], [23; 4], [34; 4]];
    let table = data.as_ptr() as u64;
    let entries = [2, 1 << crate::tablefill::CLASS_SHIFT, 2];
    let mut words = [[0; 4]; 3];
    // (At every other load: a read that checks each record as it is read loads it again
    // itself.)
    let mut loads = 0;
    snapshot_slots(table, &entries, &mut words, |handle| {
        loads += usize::from(handle == table + 64);
        if handle == table + 64 && loads % 2 == 1 {
            drop(writing(handle));
            [u32::MAX; 8]
        } else {
            read_words(handle)
        }
    });
    assert_eq!(words, [data[2], data[0], data[2]]);
    snapshot_table(u64::MAX, &entries, &mut words);
    assert_eq!(words, [[0; 4]; 3]);
    snapshot_table(0, &entries, &mut words);
    assert_eq!(words, [[0; 4]; 3]);
}

/// The first `N` words at `handle`: at a 16-byte boundary (a slot of the
/// title's heaps) by 16-byte loads, each one access.
fn read_words<const N: usize>(handle: u64) -> [u32; N] {
    #[cfg(target_arch = "x86_64")]
    if handle.is_multiple_of(16) {
        // 2026-12-20. A whole record (8) or its header (3) without zeroing and the chunk
        // loop, as another port 0089284 reads them.
        if N == 8 {
            let p = handle as *const core::arch::x86_64::__m128i;
            // SAFETY: a 32-byte slot, 16-byte aligned; volatile, so each
            // 16-byte half is one load.
            let pair = unsafe { [p.read_volatile(), p.add(1).read_volatile()] };
            let mut out = std::mem::MaybeUninit::<[u32; N]>::uninit();
            // SAFETY: `N == 8`: 32 bytes, all written.
            unsafe {
                std::ptr::copy_nonoverlapping((&raw const pair).cast::<u32>(), out.as_mut_ptr().cast::<u32>(), 8);
                return out.assume_init();
            }
        }
        if N == 3 {
            // SAFETY: the slot's first 16 bytes, aligned; one load.
            let four: [u32; 4] = unsafe { std::mem::transmute((handle as *const core::arch::x86_64::__m128i).read_volatile()) };
            let mut out = std::mem::MaybeUninit::<[u32; N]>::uninit();
            // SAFETY: `N == 3`, all three written.
            unsafe {
                std::ptr::copy_nonoverlapping(four.as_ptr(), out.as_mut_ptr().cast::<u32>(), 3);
                return out.assume_init();
            }
        }
        let mut words = [0; N];
        for (k, part) in words.chunks_mut(4).enumerate() {
            // SAFETY: inside the slot (16 bytes at least, 32 for a view's
            // whole record), aligned; volatile, so one load of the 16 bytes.
            let four: [u32; 4] = unsafe {
                std::mem::transmute(((handle + 16 * k as u64) as *const core::arch::x86_64::__m128i).read_volatile())
            };
            part.copy_from_slice(&four[..part.len()]);
        }
        return words;
    }
    // SAFETY: the handle is a descriptor slot the title passes back.
    unsafe { (handle as *const [u32; N]).read_unaligned() }
}

/// Diagnostics, per frame: record reads that read again for a write of the
/// layer's under way in their stripe ([`read_record`]); records of texture
/// events written ([`event_record`]), and of them those that waited for a
/// making of their slot; ends of a linger refused at the null because the
/// slot was held, shown or made again since (`host::HostHeap::unmake_shown`);
/// slots made again whatever their record ([`remake`]), and of them those
/// kept on what they showed (`host::HostHeap::remake`).
#[cfg(feature = "diagnostics")]
pub(crate) static RECORDS: [std::sync::atomic::AtomicU64; 6] = [const { std::sync::atomic::AtomicU64::new(0) }; 6];
#[cfg(feature = "diagnostics")]
pub(crate) const READS_RETRIED: usize = 0;
#[cfg(feature = "diagnostics")]
pub(crate) const EVENT_WRITES: usize = 1;
#[cfg(feature = "diagnostics")]
pub(crate) const EVENT_WRITES_WAITED: usize = 2;
#[cfg(feature = "diagnostics")]
pub(crate) const LINGER_REFUSED: usize = 3;
#[cfg(feature = "diagnostics")]
pub(crate) const REMADE: usize = 4;
#[cfg(feature = "diagnostics")]
pub(crate) const REMADE_KEPT: usize = 5;

/// The report's line of [`RECORDS`] (diagnostics builds).
#[cfg(feature = "diagnostics")]
pub(crate) fn records_line(frames: f64) {
    let [retried, events, waited, refused, remade, kept] =
        RECORDS.each_ref().map(|c| c.swap(0, std::sync::atomic::Ordering::Relaxed) as f64 / frames);
    tracing::debug!(
        "  view records per frame: {retried:.2} reads read again for a write under way; {events:.1} written by \
         texture events, {waited:.2} of them after a making of their slot; {refused:.2} ends of a linger refused at \
         the null (the slot held, shown or made again since); {remade:.1} slots made again whatever their record, \
         {kept:.2} of them kept on what they showed"
    );
}

/// Table entries whose view a release ended ([`forget`]): the last
/// [`ENDED_LOG`] of them as (count after it, entry), and in [`ENDED_COUNT`]
/// how many there were. For what keeps, from one frame to the next, what a
/// slot's view reads without a draw naming the slot (`crate::draw`'s pass
/// over the buffer views shaders pick by index): it hears of a release
/// here. A table's entry hears of it at once (`stage::forgot`).
static ENDED: std::sync::Mutex<std::collections::VecDeque<(u64, u32)>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
static ENDED_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Entries [`ENDED`] keeps: after more releases than this between two asks,
/// the asker is told that it does not have them all, and the pass looks at
/// every buffer slot of the heap. A streaming burst (aiming, #3919:
/// 14,000-16,000 streamed buffers made a frame, 34,000-42,000 views) can
/// end more than the 16,384 the log kept when the title lets the buffers
/// it streamed before go. 262,144, the size the reporter's own build ran
/// with, holds such a frame several times over; at 16 bytes an entry the
/// log holds 4 MiB once full.
const ENDED_LOG: usize = 1 << 18;
/// What the log kept before the port (s3lverd's open pull request for #3919,
/// 5086b3d0; ported 2026-12-10 behind `CMAC_CHANGE_LOG_LONG`,
/// [`stage::long_logs`]).
const ENDED_LOG_BEFORE: usize = 1 << 14;

/// How many table entries releases have ended so far. A record read after
/// this count names a view a later release ends only with a later count.
pub(crate) fn ended_count() -> u64 {
    ENDED_COUNT.load(std::sync::atomic::Ordering::SeqCst)
}

/// The table entries whose views releases ended with counts in
/// `(after, upto]`; `None` if the log no longer has them all.
pub(crate) fn ended_in(after: u64, upto: u64) -> Option<Vec<u32>> {
    if upto <= after {
        return Some(Vec::new());
    }
    ended_from(&ENDED.lock().unwrap_or_else(|e| e.into_inner()), after, upto)
}

/// [`ended_in`] of `log`.
fn ended_from(log: &std::collections::VecDeque<(u64, u32)>, after: u64, upto: u64) -> Option<Vec<u32>> {
    if log.front().is_none_or(|e| e.0 > after + 1) {
        return None;
    }
    Some(log.iter().rev().skip_while(|e| e.0 > upto).take_while(|e| e.0 > after).map(|e| e.1).collect())
}

/// Adds `ended` (count after it, entry) to `log`, which keeps the last
/// [`ENDED_LOG`].
fn log_ended(log: &mut std::collections::VecDeque<(u64, u32)>, ended: (u64, u32)) {
    log_ended_to(log, ended, if stage::long_logs() { ENDED_LOG } else { ENDED_LOG_BEFORE });
}

/// [`log_ended`] for a log that keeps `most` (ours, 2026-12-10: so the
/// switch's two sizes are tested without the environment).
fn log_ended_to(log: &mut std::collections::VecDeque<(u64, u32)>, ended: (u64, u32), most: usize) {
    while log.len() >= most {
        log.pop_front();
    }
    log.push_back(ended);
}

/// The table entry the record at `handle` names, if it names one: a view of
/// a resource object, which that resource's release ends ([`forget`]). A
/// view its record holds whole is of no resource object.
pub(crate) fn entry_at(handle: u64) -> Option<u32> {
    if handle == 0 {
        return None;
    }
    let [tag, i, generation] = read_record::<3>(handle);
    (tag == VIEW_TAG && generation >> KIND_SHIFT == 0).then_some(i)
}

/// The title released `resource`: the views naming it go stale.
pub(crate) fn forget(resource: usize) {
    WAITING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&resource);
    // sc-streaming-09: timed with the W0 counters or `CMAC_AMD_VIEWS_LOCKFREE` (off: `lock()`),
    // and how long it is held (`_held` is dropped before `views`).
    use crate::amd_speed::descriptors::views_lock::{Held, Site, lock};
    let mut views = lock(&VIEWS, Site::Forget);
    let _held = Held::start();
    let Some(entries) = views.by_resource.remove(&resource) else {
        return;
    };
    // Under the views' lock, after the generation is changed: a record read
    // after a count names no view this release ended at or before it.
    let mut ended = ENDED.lock().unwrap_or_else(|e| e.into_inner());
    for i in entries {
        let (view, generation) = views.list[i as usize].clone();
        // Entries freed through a view's other resource may hold another
        // view by now.
        if views.index.get(&view) != Some(&i) || !view.resources().contains(&resource) {
            continue;
        }
        views.index.remove(&view);
        // (Below the bits that say a record is no table entry.)
        views.list[i as usize].1 = ((generation + 1) & GENERATIONS).max(1);
        // sc-streaming-09: the lock-free copy, before the end is counted below (off: nothing).
        crate::amd_speed::descriptors::views_lock::mirror(i, &view, views.list[i as usize].1);
        // The view's other resource (a counter) keeps a stale entry, which
        // `forget` of that resource skips.
        views.free.push(i);
        // (The count is given under the log's lock: the log's are in order.)
        log_ended(&mut ended, (ENDED_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1, i));
        // Under the lock: a staged view made of the entry after this asks
        // for its generation and finds the new one.
        stage::forgot(i, generation);
    }
}

// CMAC keeps 512 stripes and its own held-slot policy. Scan one bounded slice on
// diagnostic frames, without clearing a live view.
pub(crate) fn inspect_standing(frame: u64) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static CHECKED: AtomicU64 = AtomicU64::new(0);
    static STALE: AtomicU64 = AtomicU64::new(0);
    let slice = ((frame - 1) % 512) as usize;
    let Ok(live) = SHADER_HEAPS.try_read() else { return };
    let mut keys = Vec::new();
    for &(_, _, at) in live.iter() {
        // SAFETY: dropping a registered heap first requires the write lock.
        let heap = unsafe { &*(at as *const Heap) };
        if let Some(Some(host)) = heap.host.get() {
            host.standing_keys(slice, &mut keys);
        }
    }
    drop(live);
    if !keys.is_empty() && let Ok(v) = VIEWS.try_lock() {
        CHECKED.fetch_add(keys.len() as u64, Relaxed);
        let stale = keys.iter().filter(|&&key| v.list.get(key as u32 as usize)
            .is_none_or(|&(_, generation)| generation != (key >> 32) as u32)).count();
        STALE.fetch_add(stale as u64, Relaxed);
    }
    if slice == 511 {
        tracing::info!(frame, sampled = CHECKED.swap(0, Relaxed), candidate = STALE.swap(0, Relaxed),
            "rev5 descriptor lifetime samples, no views removed by the probe");
    }
}

/// The view the record words `i` and `generation` name: the one they hold
/// whole, or the view of entry `i` if `generation` is still its own.
fn view_at(i: u32, generation: u32) -> Option<View> {
    match generation >> KIND_SHIFT {
        0 => {
            // sc-streaming-09: with `CMAC_AMD_VIEWS_LOCKFREE` on (AMD only), the entry from the
            // lock-free copy where it can be read; off: `None`, the lock as before.
            use crate::amd_speed::descriptors::views_lock::{Site, lock, read};
            if let Some(found) = read(i, generation) {
                return found;
            }
            let views = lock(&VIEWS, Site::ViewAt);
            let (view, current) = views.list.get(i as usize)?;
            (*current == generation).then(|| view.clone())
        }
        CONSTANT => Some(constant_of(i, generation)),
        PLACED | MIP => placed_of(i, generation),
        _ => None,
    }
}

/// Diagnostics: what the record at a handle names ([`named`]).
#[cfg(feature = "diagnostics")]
pub(crate) enum Named {
    /// The handle is no slot of a shader-visible view heap.
    Outside,
    /// No record of ours: the record's first word (0 from the title's free
    /// of the slot until its pool has it back, `crate::slotfree`).
    None(u32),
    /// A record of a view that has ended (its resource was released).
    Ended,
    View(View),
}

/// Diagnostics: what the record at `handle` names, for a reader of slot
/// numbers the title wrote into data (`crate::tableslots`).
#[cfg(feature = "diagnostics")]
pub(crate) fn named(handle: u64) -> Named {
    if !shader_slot(handle).is_some_and(|(heap, _)| !heap.samplers()) {
        return Named::Outside;
    }
    let [tag, i, generation] = read_record::<3>(handle);
    if tag != VIEW_TAG {
        return Named::None(tag);
    }
    view_at(i, generation).map_or(Named::Ended, Named::View)
}

/// The view recorded at `handle`, if one is (and its resource is alive).
pub(crate) fn view(handle: u64) -> Option<View> {
    if handle == 0 {
        return None;
    }
    let [tag, i, generation] = read_record::<3>(handle);
    if tag != VIEW_TAG {
        return None;
    }
    view_at(i, generation)
}

/// Makes cmac's host view of the title's `view` at `at` (a slot of a heap of
/// the caller's, not the mirrored one) and returns the host resource it
/// views; `None` for a view of no host texture or one the host refuses.
/// Added 2026-12-06 for the light estimate with ray tracing off
/// (`crate::light::after_dispatch`), which binds the title's light images in
/// a heap of its own as the sharpening pass binds its images.
pub(crate) fn host_view(view: &View, at: windows::Win32::Graphics::Direct3D12::D3D12_CPU_DESCRIPTOR_HANDLE) -> Option<windows::Win32::Graphics::Direct3D12::ID3D12Resource> {
    host::make(view, at).and_then(|(kept, _)| kept)
}

/// The address in the record words `i` and `generation`, if they name a
/// view of placed memory whole ([`placed_words`]).
pub(crate) fn placed_address(i: u32, generation: u32) -> Option<u64> {
    (generation >> KIND_SHIFT == PLACED).then(|| payload(i, generation) & ((1 << PLACED_ADDRESS_BITS) - 1))
}

/// A view's record as [`write_words`] wrote it into its 32-byte slot: the
/// words `i` and `generation`, and the five after them. Those carry the
/// staging slot of the host view of a view of per-frame memory, made when
/// the title made the view, or the address and length of the bytes of the
/// fed heap such a view reads (no host view made), or the entry of a shader
/// view of a placed texture or a mip handle (`stage::carry`), for a bind to
/// name without a lookup; zero for any other view. The title's table fill copies a slot's
/// 32 bytes whole (`descriptor_table_fill`) and its device calls copy slots
/// whole ([`copy_simple`]); bytes 12 to 32 are the layer's alone.
#[derive(Clone, Copy)]
pub(crate) struct Record {
    pub(crate) i: u32,
    pub(crate) generation: u32,
    pub(crate) carried: [u32; 5],
}

/// The record at `handle` (a slot of a view heap), if it names a view that
/// is no constant buffer view (those name host memory of the draw's own):
/// what a staged view is found by (`stage`).
pub(crate) fn staged_record(handle: u64) -> Option<Record> {
    // (The handle is a view's descriptor slot the title passes back, 32
    // bytes.)
    let [tag, i, generation, a, b, c, d, e] = read_record::<8>(handle);
    (tag == VIEW_TAG && generation >> KIND_SHIFT != CONSTANT).then_some(Record { i, generation, carried: [a, b, c, d, e] })
}

/// 2026-12-18. [`staged_record`] of a record's 32 bytes read before, in place of a handle to
/// read them at (`CMAC_STAND_SNAPSHOT`, `crate::draw`'s `StandSnap`): the same answer from
/// the same words.
pub(crate) fn staged_record_in(record: &[u64; 4]) -> Option<Record> {
    let w = |n: usize| (record[n / 2] >> (32 * (n % 2))) as u32;
    let (tag, i, generation) = (w(0), w(1), w(2));
    (tag == VIEW_TAG && generation >> KIND_SHIFT != CONSTANT).then_some(Record { i, generation, carried: [w(3), w(4), w(5), w(6), w(7)] })
}

/// 2026-12-26 (`crate::tabletold`). Whether a record's 32 bytes are a record of the layer's.
pub(crate) fn is_record(record: &[u64; 4]) -> bool {
    record[0] as u32 == VIEW_TAG
}

/// 2026-12-26 (`crate::tabletold`). Whether a record of this generation is said whole by its two
/// words: an entry of the views' table or a constant view, whose records carry nothing more.
pub(crate) fn words_alone(generation: u32) -> bool {
    matches!(generation >> KIND_SHIFT, 0 | CONSTANT)
}

/// 2026-12-28 (`crate::tabletold`). Whether the two words of a record of this generation name one
/// view and no other, ever: all but a mip handle's. (What else the record holds says where that view
/// is found sooner.)
pub(crate) fn words_name(generation: u32) -> bool {
    generation >> KIND_SHIFT != MIP
}

/// 2026-12-28 (`crate::nativefill`). The address and size of the constant view these two words
/// name whole, if they name one.
pub(crate) fn constants_in(i: u32, generation: u32) -> Option<(u64, u32)> {
    if generation >> KIND_SHIFT != CONSTANT {
        return None;
    }
    match constant_of(i, generation) {
        View::Constant(address, size) => Some((address, size)),
        _ => None,
    }
}

/// 2026-12-26 (`crate::tabletold`). The 32 bytes of the record of these two words, where they say
/// it whole ([`words_alone`]).
pub(crate) fn record_of(i: u32, generation: u32) -> [u64; 4] {
    [u64::from(VIEW_TAG) | u64::from(i) << 32, u64::from(generation), 0, 0]
}

/// 2026-12-18. [`view`] of a record's 32 bytes read before (as [`staged_record_in`]): the
/// view they name, if one is (and its resource is alive now).
pub(crate) fn view_in(record: &[u64; 4]) -> Option<View> {
    view_of([record[0] as u32, (record[0] >> 32) as u32, record[1] as u32])
}

/// 2026-12-22. [`view`] of the first three words of a record read before (`read_record`).
pub(crate) fn view_of([tag, i, generation]: [u32; 3]) -> Option<View> {
    if tag != VIEW_TAG {
        return None;
    }
    view_at(i, generation)
}

/// 2026-12-22. Whether the first three words of a record say for good what it names: no view,
/// or one the words hold whole (a constant view, a view of placed memory, whose shape's
/// number is given once). Any other names an entry of the views' table, whose view ends with
/// its resource, or a mip handle.
pub(crate) fn holds_its_view([tag, _, generation]: [u32; 3]) -> bool {
    tag != VIEW_TAG || matches!(generation >> KIND_SHIFT, CONSTANT | PLACED)
}

// 2026-12-18. A record read whole and asked later names what the record at its handle names.
#[test]
fn a_record_read_before_names_what_the_record_at_its_handle_names() {
    #[repr(align(32))]
    struct Slot([u64; 4]);
    let whole = |handle: u64| {
        let w = read_record::<8>(handle);
        std::array::from_fn::<u64, 4, _>(|n| u64::from(w[2 * n]) | u64::from(w[2 * n + 1]) << 32)
    };
    // A constant view the title made: a view, and no staged record.
    let slot = Slot([0; 4]);
    let handle = std::ptr::from_ref(&slot) as u64;
    create_cbv(std::ptr::null_mut(), &[0x1234_5000, 0x1, 256, 0], handle);
    let read = whole(handle);
    assert_eq!(read, unsafe { (handle as *const [u64; 4]).read() });
    assert!(matches!(view(handle), Some(View::Constant(0x1_1234_5000, 256))));
    assert!(matches!(view_in(&read), Some(View::Constant(0x1_1234_5000, 256))));
    assert!(staged_record(handle).is_none() && staged_record_in(&read).is_none());
    // Words of a view that is no constant view: the same record either way.
    let slot = Slot([u64::from(VIEW_TAG) | 7 << 32, 3 | 0xaaaa_bbbb << 32, 0x1111_2222_3333_4444, 0x5555_6666_7777_8888]);
    let handle = std::ptr::from_ref(&slot) as u64;
    let read = whole(handle);
    assert_eq!(read, slot.0);
    let (at, of) = (staged_record(handle).expect("a record"), staged_record_in(&read).expect("a record"));
    assert_eq!((at.i, at.generation, at.carried), (of.i, of.generation, of.carried));
    assert_eq!((of.i, of.generation, of.carried), (7, 3, [0xaaaa_bbbb, 0x3333_4444, 0x1111_2222, 0x7777_8888, 0x5555_6666]));
    // No record of ours: none either way.
    let slot = Slot([u64::from(VIEW_TAG ^ 1) | 2 << 32, 3, 4, 5]);
    let handle = std::ptr::from_ref(&slot) as u64;
    assert!(view(handle).is_none() && view_in(&whole(handle)).is_none());
    assert!(staged_record(handle).is_none() && staged_record_in(&whole(handle)).is_none());
}

// 2026-12-30. A view made in a persistent table is a write into it, as one copied there is.
#[test]
fn a_view_made_in_a_persistent_table_counts_as_a_write() {
    use crate::tablefill::{self, Described};
    use std::sync::atomic::{AtomicU8, Ordering};
    #[repr(align(32))]
    struct Slots([[u64; 4]; 3]);
    // (The title's tables are read once a run and stay: all of this is left for the run.)
    let slots = |slots: Slots| std::ptr::from_mut(&mut Box::leak(Box::new(slots)).0) as u64;
    static MADE: AtomicU8 = AtomicU8::new(0);
    let table = slots(Slots([[0; 4]; 3]));
    // Its layout: two slots (at +8) and no entry.
    let layout = slots(Slots([[0, 2, 0, 0], [0; 4], [0; 4]]));
    let object: &'static [u64; 2] = Box::leak(Box::new([layout, table]));
    let array: &'static [usize; 1] = Box::leak(Box::new([std::ptr::from_ref(object) as usize]));
    tablefill::persistent_tables(std::ptr::from_ref(array) as usize, 1, MADE.as_ptr() as usize, 0, 8);
    // (Last: any thread reads the tables once that byte is set.)
    MADE.store(1, Ordering::Release);
    let Described::Persistent(i) = tablefill::unfilled(table) else { panic!("the table is not known") };

    assert_eq!(tablefill::writes(i), 0);
    create_cbv(std::ptr::null_mut(), &[0x1234_5000, 0x1, 256, 0], table);
    assert_eq!(tablefill::writes(i), 1, "made by the device method");
    placed_record(table + 32, View::Constant(0x1_1234_5000, 256));
    assert_eq!(tablefill::writes(i), 2, "made as a view of placed memory");
    create_cbv(std::ptr::null_mut(), &[0x1234_5000, 0x1, 256, 0], table + 64);
    assert_eq!(tablefill::writes(i), 2, "past the table's end");
    copy_simple(std::ptr::null(), 1, table, table + 64, VIEWS_KIND);
    assert_eq!(tablefill::writes(i), 3, "copied, as before");
}

/// A description of `N` words, if the title passes one.
fn words<const N: usize>(desc: *const [u32; N]) -> Option<[u32; N]> {
    // SAFETY: the title passes a description or null.
    (!desc.is_null()).then(|| unsafe { desc.read_unaligned() })
}

/// Device method.
pub(crate) extern "system" fn create_cbv(_: This, desc: *const [u32; 4], handle: u64) {
    let _zone = cmac_tracy::zone_fine!("views: the title creates a view");
    if let Some([lo, hi, size, _]) = words(desc) {
        let address = u64::from(lo) | u64::from(hi) << 32;
        record(handle, View::Constant(address, size));
    }
}

/// Device method.
pub(crate) extern "system" fn create_srv(
    _: This,
    resource: This,
    desc: *const [u32; 10],
    handle: u64,
) {
    let _zone = cmac_tracy::zone_fine!("views: the title creates a view");
    record(handle, View::Shader(resource as usize, words(desc)));
}

/// Device method.
pub(crate) extern "system" fn create_uav(
    _: This,
    resource: This,
    counter: This,
    desc: *const [u32; 10],
    handle: u64,
) {
    let _zone = cmac_tracy::zone_fine!("views: the title creates a view");
    let view = View::Unordered(resource as usize, counter as usize, words(desc));
    record(handle, view);
}

/// Device methods 0x230 and 0x238: shader resource and unordered access
/// views of memory the title placed itself, `(resource desc, view desc,
/// handle)`.
pub(crate) extern "system" fn create_placed_srv(
    _: This,
    resource: *const [u32; 14],
    desc: *const [u32; 16],
    handle: u64,
) {
    let _zone = cmac_tracy::zone_fine!("views: the title creates a view");
    if let (Some(resource), Some(desc)) = (words(resource), words(desc)) {
        let resource = crate::resource::placed_desc_key(&resource);
        let desc = normalize_placed_desc(false, &desc);
        // A mip handle where the address was: the view of the handle's
        // texture (`crate::mips`; the title's view writers call it directly).
        if crate::mips::is_handle(u64::from(desc[10]) | u64::from(desc[11]) << 32) {
            crate::mips::view_of(&resource, &desc, handle, true);
            return;
        }
        let view = View::Placed(false, resource, desc);
        // A texture of `crate::texevents`: its levels go up now, and the
        // slot is made after their copy, at the next submission.
        if crate::texevents::takes(&view) {
            crate::texevents::placed(&view);
            if handle != 0 {
                event_record(handle, view);
            }
            return;
        }
        #[cfg(feature = "diagnostics")]
        crate::texevents::left(&view);
        placed_record(handle, view);
    }
}

/// The record of `view`, a view of a mip handle (`crate::mips`), written at
/// the title slot `handle`, as a texture event's ([`event_record`]).
pub(crate) fn write_mip_view(handle: u64, view: View) {
    event_record(handle, view);
}

/// The record of a texture event's `view` (a placed texture of
/// `crate::texevents`, [`create_placed_srv`], or a view of a mip handle,
/// [`write_mip_view`]) written at the title slot `handle`, its slot made at
/// the next drain after the texture's copies.
///
/// The record is the slot's own (`crate::texevents::slot_writing`): a
/// making judges a record of the registry by whether it is the slot's own
/// or copied into it (`crate::texevents::hold`), and so the record it reads
/// and the slot's own record it compares with must be of one time. Every
/// making holds its host heap's lock over the slot's records
/// (`host::HostHeap::mirror_by`) from its read of the record to the end of
/// its judgement; the record and its note as the slot's own are written
/// under that lock ([`apart_from_makings`]), so a making reads both before
/// the write or both after it.
fn event_record(handle: u64, view: View) {
    let host = view.clone();
    let [i, generation] = words_for(view);
    let carried = stage::carry(&host, i, generation);
    #[cfg(feature = "diagnostics")]
    RECORDS[EVENT_WRITES].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // A persistent table's lock, if this is one's slot in a rewrite, before the host
    // heap's lock below, not under it.
    crate::tablefill::will_write(handle, 1);
    apart_from_makings(handle, || {
        crate::texevents::slot_writing(handle, u64::from(generation) << 32 | u64::from(i));
        write_words(handle, i, generation, Some(carried));
    });
    crate::texevents::slot_written(handle);
    in_a_table(handle);
}

/// Runs `f`, a write at `handle`, while no making of the slot's host slot
/// runs: under its host heap's lock over the slots' records
/// (`host::HostHeap::apart`), or, before the host heap is made, under the
/// lock its making replays the slots written by then under ([`Heap::host`]).
/// `f` may take the texture registry's lock (after those, as every making
/// does) and no lock of this module's.
fn apart_from_makings<R>(handle: u64, f: impl FnOnce() -> R) -> R {
    let Some((heap, index)) = shader_slot(handle) else {
        return f();
    };
    if let Some(host) = heap.host.get() {
        return match host {
            Some(host) => host.apart(index, f),
            None => f(),
        };
    }
    let pending = heap.pending.lock().unwrap_or_else(|e| e.into_inner());
    match heap.host.get() {
        Some(Some(host)) => {
            drop(pending);
            host.apart(index, f)
        }
        _ => f(),
    }
}

pub(crate) extern "system" fn create_placed_uav(
    _: This,
    resource: *const [u32; 14],
    desc: *const [u32; 16],
    handle: u64,
) {
    let _zone = cmac_tracy::zone_fine!("views: the title creates a view");
    if let (Some(resource), Some(desc)) = (words(resource), words(desc)) {
        let resource = crate::resource::placed_desc_key(&resource);
        let desc = normalize_placed_desc(true, &desc);
        placed_record(handle, View::Placed(true, resource, desc));
    }
}

/// [`record`] of a view of placed memory: a view of per-frame memory has
/// its host view made now, by the calling thread, and its record carries
/// the slot, or it reads bytes of the fed heap and its record carries their
/// place ([`Record::carried`], `stage::carry`).
fn placed_record(handle: u64, view: View) {
    if handle == 0 {
        return;
    }
    let host = view.clone();
    let [i, generation] = words_for(view);
    let carried = stage::carry(&host, i, generation);
    write_words(handle, i, generation, Some(carried));
    // With the padding normalized ([`normalize_placed_desc`]) a view of a
    // texture placed where one of the same shape was gets the record that
    // view had, so the slot would be taken for unchanged and keep the old
    // texture's copy, which the old texture's release then makes null (black
    // squares until something makes the slot again, seen at load-in). The
    // title's create always makes the slot, as every create did when the
    // padding made each record new.
    if let Some((heap, index)) = shader_slot(handle)
        && let Some(Some(host)) = heap.host.get()
    {
        host.remake(index, handle, host::By::Write);
        in_a_table(handle);
        return;
    }
    mirror(handle, host::By::Write);
    in_a_table(handle);
}

/// Device method.
pub(crate) extern "system" fn create_sampler(_: This, desc: *const [u32; 13], handle: u64) {
    if let Some(desc) = words(desc) {
        record(handle, View::Sampler(desc));
    }
}

/// Device method 0x1e8.
pub(crate) extern "system" fn create_sampler_x(_: This, desc: *const [u32; 27], handle: u64) {
    if let Some(desc) = words(desc) {
        record(handle, View::ConsoleSampler(desc));
    }
}

/// Device method: `count` descriptors of `kind` from `src` to `dst`.
pub(crate) extern "system" fn copy_simple(_: This, count: u32, dst: u64, src: u64, kind: u32) {
    let _zone = cmac_tracy::zone_fine!("views: the title copies views");
    let step = u64::from(increment(kind).unwrap_or(0));
    let len = u64::from(count) * step;
    if dst != 0 && src != 0 {
        // Slot by slot, each write counted in its stripe ([`writing`]); from
        // the last slot back where the destination overlaps the source past
        // its start, as a copy of the whole range would.
        let back = dst > src && dst < src + len;
        // Before the first slot changes.
        if kind == VIEWS_KIND {
            crate::tablefill::will_write(dst, len);
        }
        stripes::copy_and_mirror(count, dst, src, step, back, kind);
        // The only writes into the title's persistent tables known (but see [`in_a_table`]).
        if kind == VIEWS_KIND {
            crate::tablefill::written(dst, len);
        }
    }
}

/// Device method: ranges of descriptors (start and count each) gathered
/// from the sources and scattered to the destinations, in order.
#[allow(clippy::too_many_arguments)] // the method's own arguments
pub(crate) extern "system" fn copy(
    _: This,
    dst_ranges: u32,
    dst_starts: *const u64,
    dst_sizes: *const u32,
    src_ranges: u32,
    src_starts: *const u64,
    src_sizes: *const u32,
    kind: u32,
) {
    let _zone = cmac_tracy::zone_fine!("views: the title copies views");
    let Some(step) = increment(kind) else {
        return;
    };
    // Each range as (start, count); a null size array means one descriptor
    // per range.
    let ranges = |n: u32, starts: *const u64, sizes: *const u32| -> Vec<(u64, u32)> {
        (0..n as usize)
            .map(|i| {
                // SAFETY: the title passes `n` starts and sizes (or null sizes).
                unsafe {
                    (
                        *starts.add(i),
                        if sizes.is_null() { 1 } else { *sizes.add(i) },
                    )
                }
            })
            .collect()
    };
    if dst_starts.is_null() || src_starts.is_null() {
        return;
    }
    let src = ranges(src_ranges, src_starts, src_sizes);
    let mut dst = ranges(dst_ranges, dst_starts, dst_sizes).into_iter();
    let (mut to, mut room) = dst.next().unwrap_or((0, 0));
    for (mut from, mut left) in src {
        while left > 0 {
            while room == 0 {
                let Some(next) = dst.next() else { return };
                (to, room) = next;
            }
            let n = left.min(room);
            copy_simple(std::ptr::null(), n, to, from, kind);
            let bytes = u64::from(n) * u64::from(step);
            (to, from, room, left) = (to + bytes, from + bytes, room - n, left - n);
        }
    }
}

/// The view recorded at `handle`, if one is.
pub(crate) fn rtv_record(handle: u64) -> Option<RtvRecord> {
    tagged_record(handle, RTV_TAG)
}

/// The depth view recorded at `handle`, if one is.
pub(crate) fn dsv_record(handle: u64) -> Option<RtvRecord> {
    tagged_record(handle, DSV_TAG)
}

fn tagged_record(handle: u64, tag: u32) -> Option<RtvRecord> {
    if handle == 0 {
        return None;
    }
    // SAFETY: the handle is a descriptor slot the title passes back.
    let record = unsafe { (handle as *const RtvRecord).read_unaligned() };
    (record.tag == tag).then_some(record)
}

/// Device method.
pub(crate) extern "system" fn create_heap(
    _: This,
    desc_ptr: *const HeapDesc,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(&desc) = (unsafe { desc_ptr.as_ref() }) else {
        return E_INVALIDARG;
    };
    let Some(size) = increment(desc.kind).map(|i| u64::from(i) * u64::from(desc.count.max(1)))
    else {
        return E_INVALIDARG;
    };
    // SAFETY: read only as a hint: a title that passes the plain
    // description has its own stack or data after it.
    let placement = unsafe { desc_ptr.add(1).cast::<Placement>().read_unaligned() };
    // shortcut: a placement is recognised by its size matching the count,
    // since the plain and extended descriptions share the slot and the
    // interface version; find the flag that tells them apart if a title
    // trips over this.
    let placed = placement.address != 0 && placement.size == size;
    tracing::debug!(?desc, placed, "descriptor heap: created");
    let (start, memory) = if placed {
        (placement.address, None)
    } else {
        match Memory::zeroed(size, 64) {
            Ok(memory) => (memory.address(), Some(memory)),
            Err(hr) => return hr,
        }
    };
    let visible = desc.flags & SHADER_VISIBLE != 0 && matches!(desc.kind, VIEWS_KIND | SAMPLERS);
    let heap = Box::new(Heap {
        object: Object::new(&FUNCTIONS),
        desc,
        start,
        memory,
        host: std::sync::OnceLock::new(),
        pending: Default::default(),
    });
    if visible {
        let at = std::ptr::from_ref::<Heap>(&heap) as usize;
        shader_heaps_change(|heaps| heaps.push((start, start + size, at)));
    }
    object::hand_out(DESCRIPTOR_HEAP, heap, iid, &HEAP_IIDS, out)
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    let found = object::is(iid, &HEAP_IIDS).then_some(this);
    object::answer(DESCRIPTOR_HEAP, iid, found, out)
}
extern "system" fn release(this: This) -> u32 {
    object::release_boxed::<Heap>(this)
}
extern "system" fn desc(this: This, out: *mut HeapDesc) {
    if !out.is_null() {
        // SAFETY: checked non-null; the title passes room for a description.
        unsafe { out.write(heap(this).desc) };
    }
}
/// The same address for the CPU and the GPU start.
extern "system" fn start(this: This) -> u64 {
    heap(this).start
}

/// IUnknown 3, object 4, device child 1, heap 3.
static FUNCTIONS: Table<24> = {
    let mut f = object::d3d12_object(object::missing_table::<DESCRIPTOR_HEAP, 24>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = object::parent_device as *const (); // 0x38
    f[8] = desc as *const (); // 0x40
    f[9] = start as *const (); // 0x48 CPU
    f[10] = start as *const (); // 0x50 GPU
    Table(f)
};

/// Tests, 2026-12-22, a slot queued as [`mirror`] queues it.
#[cfg(test)]
mod host_retry_tests {
    use std::time::{Duration, Instant};

    use super::test_view_heap;

    #[test]
    fn failed_heap_creation_preserves_pending_writes_for_retry() {
        let heap = test_view_heap();
        let mut attempts = 0;
        for i in [3, 5] {
            heap.pending.lock().unwrap().queue(i);
            let made = heap.host_with(Instant::now, |_, _| {
                attempts += 1;
                None
            });
            assert!(made.is_none());
            // Nothing is remembered of the failure: the cell is empty for the next try.
            assert!(heap.host.get().is_none());
        }
        assert_eq!(attempts, 2);
        assert_eq!(heap.pending.lock().unwrap().slots, [3, 5]);
    }

    #[test]
    fn persistent_heap_failure_bounds_retries_and_repeated_writes() {
        let heap = test_view_heap();
        let start = Instant::now();
        let mut attempts = 0;
        for _ in 0..1024 {
            for i in [5, 6, 3] {
                heap.pending.lock().unwrap().queue(i);
            }
            let made = heap.host_with(|| start, |_, _| {
                attempts += 1;
                None
            });
            assert!(made.is_none());
        }
        // The first use and the one after it, then none within the second.
        assert_eq!(attempts, 2);
        assert_eq!(heap.pending.lock().unwrap().slots, [5, 6, 3]);
        let made = heap.host_with(|| start + Duration::from_secs(1), |_, _| {
            attempts += 1;
            None
        });
        assert!(made.is_none());
        assert_eq!(attempts, 3);
    }
}

/// 2026-12-30. The slots of a texture the title has stated written, which the system had no
/// memory for (`crate::resource::copies_again`).
#[cfg(test)]
mod short_of_memory_tests {
    use super::host::By;
    use super::*;
    use crate::resource::placed_unmap_tests::{DESC, filled_texture, filled_texture_at_address, hurry_copies};

    /// A shader-visible heap of `count` views, as the title makes one.
    fn view_heap(count: u32) -> &'static Heap {
        #[repr(C)]
        struct Described(HeapDesc, Placement);
        let desc = Described(HeapDesc::views(count), Placement { address: 0, size: 0 });
        let mut made: This = std::ptr::null();
        create_heap(std::ptr::null(), (&raw const desc).cast(), &HEAP_IIDS[0], &mut made);
        assert!(!made.is_null());
        heap(made)
    }

    /// Every way a slot is made while the memory is refused, the same view written again before
    /// and after there is some, and more slots than a texture not yet used is let have.
    #[test]
    fn a_slot_written_without_memory_shows_its_texture_once_there_is_some() {
        const NAME: &str =
            "descriptor::short_of_memory_tests::a_slot_written_without_memory_shows_its_texture_once_there_is_some";
        if crate::pager::alone::run(NAME, &[]) {
            return;
        }
        let heap = view_heap(512);
        let Some(host) = heap.host() else {
            eprintln!("skipped: no host GPU here");
            return;
        };
        let memory: &'static [u8] = vec![0x55; 1 << 18].leak();
        let texture = filled_texture((memory.as_ptr() as u64).next_multiple_of(1 << 16));
        let resource = texture as usize;
        let slot = |i: u32| heap.handle(i).unwrap();
        let write = |i: u32| create_srv(std::ptr::null(), texture, std::ptr::null(), slot(i));
        let record = |i: u32| assert!(write_record(slot(i), View::Shader(resource, None)));
        crate::cardmem::commit::refusing_all(|| {
            // By the title; by it again; by its copy of a view; inside a drain; for a draw.
            [1, 2, 2].into_iter().for_each(write);
            copy_simple(std::ptr::null(), 1, slot(3), slot(1), VIEWS_KIND);
            for (i, by) in [(4, By::Drain), (5, By::Draw)] {
                record(i);
                mirror(slot(i), by);
            }
            (10..110).for_each(write);
        });
        // Room again, and the pause still runs: the same view again, and one more slot of it.
        [2, 6].into_iter().for_each(write);
        remake(slot(6), By::Write);
        make_waiting();
        let slots = || (1..7).chain(10..110);
        assert!(crate::resource::host_waits(texture) && waits(resource));
        assert!(slots().all(|i| host.kept_by(i).is_none()));

        hurry_copies();
        crate::resource::copies_again();
        make_waiting();
        let copy = crate::resource::host_copy_made(texture).expect("the copy asked for again");
        let null = |slots: &mut dyn Iterator<Item = u32>| -> Vec<u32> {
            slots.filter(|&i| host.kept_by(i).as_ref() != Some(&copy.texture)).collect()
        };
        assert_eq!(null(&mut slots()), [], "slots left null");
        assert!(!waits(resource));

        // One found without a copy, and noted only after the others had their turn.
        record(7);
        wait_for(resource, slot(7));
        make_waiting();
        assert_eq!((null(&mut [7].into_iter()), waits(resource)), (Vec::new(), false));
    }

    /// The same of a view placed at the memory of a texture object, which is a view of another
    /// texture, made for it.
    #[test]
    fn a_view_placed_at_an_objects_memory_shows_it_once_there_is_some() {
        const NAME: &str =
            "descriptor::short_of_memory_tests::a_view_placed_at_an_objects_memory_shows_it_once_there_is_some";
        if crate::pager::alone::run(NAME, &[]) {
            return;
        }
        let heap = view_heap(64);
        let Some(host) = heap.host() else {
            eprintln!("skipped: no host GPU here");
            return;
        };
        let memory: &'static [u8] = vec![0x55; 1 << 18].leak();
        let at = (memory.as_ptr() as u64).next_multiple_of(1 << 16);
        filled_texture_at_address(at);
        let mut desc = [0; 16];
        // (A 2D view of its one level, the components as they are.)
        [desc[0], desc[1], desc[2], desc[5]] = [DESC[8], 4, 0x1688, 1];
        [desc[10], desc[11]] = [at as u32, (at >> 32) as u32];
        let slot = |i: u32| heap.handle(i).unwrap();
        let write = |i: u32| create_placed_srv(std::ptr::null(), &DESC, &desc, slot(i));
        crate::cardmem::commit::refusing_all(|| [1, 2, 2].into_iter().for_each(write));
        let Some(View::Shader(texture, _)) = view(slot(1)).and_then(|view| view.texture()) else {
            panic!("a view of the texture made for it");
        };
        assert!(crate::resource::host_waits(texture as This) && waits(texture));
        write(2);

        hurry_copies();
        crate::resource::copies_again();
        make_waiting();
        let copy = crate::resource::host_copy_made(texture as This).expect("the copy asked for again");
        let null: Vec<u32> = (1..3).filter(|&i| host.kept_by(i).as_ref() != Some(&copy.texture)).collect();
        assert_eq!((null, waits(texture)), (Vec::new(), false), "slots left null");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ENDED_LOG, ENDED_LOG_BEFORE, SHAPES, View, Views, due, ended_from, fill_text, log_ended, log_ended_to,
        normalize_placed_desc, shape_of,
    };

    fn views() -> Views {
        Views {
            list: Vec::new(),
            index: std::collections::BTreeMap::new(),
            by_resource: std::collections::BTreeMap::new(),
            free: Vec::new(),
            ownerless: std::collections::VecDeque::new(),
            asked_again: Vec::new(),
            shapes: 0,
        }
    }

    /// A view with no resource, told apart by `n`.
    fn ownerless(n: u64) -> View {
        View::Constant(0x1_0000 + n * 256, 256)
    }

    fn kept(views: &Views, n: u64) -> bool {
        views.index.contains_key(&ownerless(n))
    }

    /// A frame of a streaming burst ends more entries than the old log's
    /// 16,384: the next pass still hears of every one, and the oldest go
    /// once the log is full (#3919).
    #[test]
    fn ended_log_keeps_a_burst_and_says_when_it_lost_some() {
        let mut log = std::collections::VecDeque::new();
        let burst = 3 * (1u64 << 14);
        for count in 1..=burst {
            log_ended(&mut log, (count, count as u32));
        }
        let all = ended_from(&log, 0, burst).expect("the whole burst is kept");
        assert_eq!(all.len() as u64, burst);
        assert_eq!((all[0], all[all.len() - 1]), (burst as u32, 1));
        assert_eq!(ended_from(&log, burst - 2, burst - 1), Some(vec![(burst - 1) as u32]));
        let full = ENDED_LOG as u64 + 10;
        for count in burst + 1..=full {
            log_ended(&mut log, (count, count as u32));
        }
        assert_eq!(log.len(), ENDED_LOG);
        assert_eq!(ended_from(&log, 9, full), None);
        assert_eq!(ended_from(&log, 10, full).map(|v| v.len()), Some(ENDED_LOG));
    }

    /// `CMAC_CHANGE_LOG_LONG=0` (ours, 2026-12-10): the log keeps the 16,384
    /// it kept before the port, and a longer burst is lost as it was then.
    #[test]
    fn ended_log_of_the_size_before_loses_a_burst_as_before() {
        let mut log = std::collections::VecDeque::new();
        let burst = 3 * (1u64 << 14);
        for count in 1..=burst {
            log_ended_to(&mut log, (count, count as u32), ENDED_LOG_BEFORE);
        }
        assert_eq!(log.len(), ENDED_LOG_BEFORE);
        assert_eq!(ended_from(&log, 0, burst), None);
        let kept_from = burst - ENDED_LOG_BEFORE as u64;
        assert_eq!(ended_from(&log, kept_from, burst).map(|v| v.len()), Some(ENDED_LOG_BEFORE));
    }

    #[test]
    fn unlimited_hits_do_not_allocate_second_chance_bits() {
        let mut v = views();
        for n in 0..130 {
            let words = v.entry_kept(ownerless(n), 0);
            assert_eq!(v.entry_kept(ownerless(n), 0), words);
        }
        assert_eq!(v.ownerless.len(), 130);
        assert_eq!(v.asked_again.capacity(), 0);
    }

    #[test]
    fn past_the_cap_the_oldest_view_not_asked_for_again_goes() {
        let mut v = views();
        for n in 0..4 {
            v.entry_kept(ownerless(n), 4);
        }
        // View 0 is asked for again (the title came back to it); then a
        // fifth is made: view 1, the oldest not asked for again, goes.
        v.entry_kept(ownerless(0), 4);
        v.entry_kept(ownerless(4), 4);
        assert!(kept(&v, 0), "a view asked for again keeps its entry");
        assert!(!kept(&v, 1));
        assert!((2..5).all(|n| kept(&v, n)));
        assert_eq!(v.ownerless.len(), 4);
    }

    #[test]
    fn a_second_chance_is_used_up_when_not_asked_for_again() {
        let mut v = views();
        for n in 0..4 {
            v.entry_kept(ownerless(n), 4);
        }
        v.entry_kept(ownerless(0), 4);
        // Four new views: view 0 is passed over once, then goes in its turn.
        for n in 4..8 {
            v.entry_kept(ownerless(n), 4);
        }
        assert!(!kept(&v, 0));
        assert!((4..8).all(|n| kept(&v, n)));
        assert_eq!(v.ownerless.len(), 4);
    }

    #[test]
    fn every_view_asked_for_again_still_keeps_the_cap() {
        let mut v = views();
        for n in 0..4 {
            v.entry_kept(ownerless(n), 4);
        }
        for n in 0..4 {
            v.entry_kept(ownerless(n), 4);
        }
        v.entry_kept(ownerless(4), 4);
        assert_eq!(v.ownerless.len(), 4);
        assert_eq!((0..5).filter(|&n| kept(&v, n)).count(), 4);
        // All were passed over once; the oldest of them went.
        assert!(!kept(&v, 0) && kept(&v, 4));
    }

    #[test]
    fn a_freed_entry_made_again_for_another_view_starts_without_a_chance() {
        let mut v = views();
        for n in 0..2 {
            v.entry_kept(ownerless(n), 2);
        }
        v.entry_kept(ownerless(1), 2);
        // View 0 goes; its entry is made again for view 2.
        v.entry_kept(ownerless(2), 2);
        assert!(!kept(&v, 0));
        let [i, _] = v.entry_kept(ownerless(3), 2);
        // View 1 had a chance (passed over), view 2 had none: view 2 went
        // now, and view 3 took its freed entry.
        assert!(kept(&v, 1) && !kept(&v, 2) && kept(&v, 3));
        assert_eq!(v.list[i as usize].0, ownerless(3));
    }

    #[test]
    fn fill_line_is_due_once_per_interval() {
        let next = std::sync::atomic::AtomicU64::new(0);
        assert!(due(&next, 10, 300_000));
        assert!(!due(&next, 10, 300_000));
        assert!(!due(&next, 300_009, 300_000));
        assert!(due(&next, 300_010, 300_000));
        assert!(!due(&next, 300_011, 300_000));
    }

    #[test]
    fn fill_text_names_counts_and_cap() {
        let full = fill_text(SHAPES as u64, 1 << 20, 1 << 20, 42);
        assert!(full.contains(&format!("shapes {SHAPES} of {SHAPES} (100.0%)")), "{full}");
        assert!(full.contains("entries without a resource 1048576 (cap 1048576)"), "{full}");
        assert!(full.ends_with("since the last line: 42"), "{full}");
        let empty = fill_text(0, 0, 0, 0);
        assert!(empty.contains("(0.0%)") && empty.contains("(no cap)"), "{empty}");
    }

    #[test]
    fn normalize_placed_desc_preserves_tex1d_array_srv_min_lod_clamp() {
        let mut a = [0xDEAD_BEEF; 16];
        a[0] = 28; // DXGI_FORMAT_R8G8B8A8_UNORM
        a[1] = 3; // D3D12_SRV_DIMENSION_TEXTURE1DARRAY
        a[2] = 0x1688; // Shader4ComponentMapping
        a[3] = 0xCAFE_BABE; // alignment padding (must be zeroed)
        a[4] = 0; // MostDetailedMip
        a[5] = 4; // MipLevels
        a[6] = 1; // FirstArraySlice
        a[7] = 2; // ArraySize
        a[8] = 2.0f32.to_bits(); // ResourceMinLODClamp (must survive)
        a[9] = 0xBAAD_F00D; // union tail padding (must be zeroed)
        a[10] = 0x1111_2222; // placed address lo
        a[11] = 0x0000_0001; // placed address hi
        // a[12..16] stay 0xDEAD_BEEF (console trailing fields, must be zeroed)

        let norm_a = normalize_placed_desc(false, &a);
        assert_eq!(norm_a[3], 0, "SRV alignment padding word 3 must be zeroed");
        assert_eq!(
            norm_a[8],
            2.0f32.to_bits(),
            "Texture1DArray SRV ResourceMinLODClamp (word 8) must be preserved"
        );
        assert_eq!(norm_a[9], 0, "SRV union tail word 9 must be zeroed");
        assert_eq!(norm_a[10], a[10]);
        assert_eq!(norm_a[11], a[11]);
        assert_eq!(&norm_a[12..], &[0, 0, 0, 0], "console trailing words 12..16 must be zeroed");

        let mut b = a;
        b[8] = 3.0f32.to_bits();
        let resource = [0u32; 14];
        assert_ne!(
            shape_of(false, &resource, &a).0,
            shape_of(false, &resource, &b).0,
            "Texture1DArray SRVs with different ResourceMinLODClamp must produce distinct Shape keys"
        );

        let mut a_dirty = a;
        a_dirty[3] = 0x1234_5678;
        a_dirty[9] = 0x8765_4321;
        a_dirty[12] = 0xAAAA_BBBB;
        assert_eq!(
            shape_of(false, &resource, &a).0,
            shape_of(false, &resource, &a_dirty).0,
            "identical Texture1DArray SRVs with different padding/tail garbage must produce the same Shape key"
        );

        // UAV Texture1DArray uses 5 words (0..5); words 5..10 remain zeroed.
        let mut uav = [0xDEAD_BEEF; 16];
        uav[0] = 28;
        uav[1] = 3; // D3D12_UAV_DIMENSION_TEXTURE1DARRAY
        uav[2] = 0; // MipSlice
        uav[3] = 1; // FirstArraySlice
        uav[4] = 2; // ArraySize
        uav[10] = 0x3333_4444;
        uav[11] = 0x0000_0002;
        let norm_uav = normalize_placed_desc(true, &uav);
        assert_eq!(&norm_uav[..5], &uav[..5]);
        assert_eq!(&norm_uav[5..10], &[0; 5]);
        assert_eq!(norm_uav[10], uav[10]);
        assert_eq!(norm_uav[11], uav[11]);
        assert_eq!(&norm_uav[12..], &[0; 4]);
    }
}
