//! A host list's D3D12 list, with barrier calls joined
//! (`MUD_JOIN_BARRIERS=1`; off by default; A/B-able with
//! `MUD_AB=<s>,MUD_JOIN_BARRIERS`).
//!
//! The state changes the host asks for (`crate::list::ensure_state`, the
//! aliasing before a texture's first upload) and the title's own barriers
//! wait here instead of going to the list at once; they go, in the order
//! they were asked for, in one call, at the next use of the list for
//! anything else. Every use goes through [`Rec`]'s `Deref`, so nothing is
//! recorded before a barrier asked for earlier. In a replay of capture
//! replay5 joining the calls that had no work between them saved 2.4 ms of
//! 79.5 (2,490 calls joined, 1,619 of them a texture's state change after
//! its upload followed by the next texture's aliasing).
//!
//! With [`more`] (`MUD_JOIN_BARRIERS_MORE=1`) more of them are joined:
//! see there.
//!
//! It also tells whether anything but state was recorded in the list since
//! it was opened ([`Rec::recorded`]): a list of state alone does nothing on
//! the card and may be left out of its submission (`super::lean`).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

/// Whether barriers are held now (`MUD_JOIN_BARRIERS=1`, or its phase
/// of `MUD_AB`).
pub(crate) fn on() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_JOIN_BARRIERS") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_JOIN_BARRIERS").is_some_and(|v| v == "1"))
}

/// Whether, with [`on`], more barrier calls are joined
/// (`MUD_JOIN_BARRIERS_MORE=1`, or its phase of `MUD_AB`; off by
/// default):
/// - a state change of a resource whose change before it is held is folded
///   into that one ([`fold`]) instead of sending what is held first: `A -> B`
///   then `B -> C` is `A -> C`, and a way there and back again with nothing
///   between is nothing (or a wait for unordered writes, from and to that
///   state);
/// - the state the draws set (root signature, pipeline, view heaps, root
///   constants: [`Rec::quiet`]) leaves held barriers held.
///
/// What it was (replay of capture-3, 2026-11-28, `--merge-barriers`, which
/// joins every legacy barrier call to the one before it when no work lies
/// between): 624 calls fewer, the frame 1.20 ms shorter on the card (57.45
/// to 56.24, median of 9, `--awake`), the picture the same (83.1 dB against
/// 82.8 between unchanged runs). Of those 624: 144 were a depth target taken
/// from depth writes to shader reads and back with only root constants
/// between (a draw's table showing its own depth target), 39 a buffer from
/// unordered access to shader reads and back, 64 calls of other resources
/// with a pipeline and root signature between and 23 with root constants:
/// what this switch joins (~280 calls). Not joined: 301 calls one after the
/// other of different resources, most of them the host's own passes calling
/// `ResourceBarrier` on the list directly (uploads' and clamps' barriers):
/// holding those would need each such pass checked for work it records
/// through another interface of the list (`cast`) after the call.
pub(crate) fn more() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_JOIN_BARRIERS_MORE") {
        return on && self::on();
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    on() && *ON.get_or_init(|| std::env::var_os("MUD_JOIN_BARRIERS_MORE").is_some_and(|v| v == "1"))
}

/// Barriers held. Their resources are borrowed: the list's states hold the
/// textures (`HostList::transition`), and the title's barriers name what
/// the title keeps alive until the list has run. Ahead of them, in order,
/// what a list of barriers alone held before (`MUD_FOLD_BARRIER_LISTS`):
/// joined barriers and global barriers ([`Rec::global`]).
struct Held(Vec<D3D12_RESOURCE_BARRIER>, Vec<Barriers>);

// SAFETY: borrowed interface pointers of free-threaded objects.
unsafe impl Send for Held {}

/// Barriers of a list held in order: a call of joined ones, or one global
/// barrier (enhanced barriers, `ID3D12GraphicsCommandList7`).
pub(crate) enum Barriers {
    Legacy(Vec<D3D12_RESOURCE_BARRIER>),
    Global(D3D12_GLOBAL_BARRIER),
}

/// Records `steps` on `list` in order; a global barrier through `list7`
/// (cast from `list` if not given).
///
/// # Safety
/// An open list; the barriers' resources alive until it has run.
pub(crate) unsafe fn record_barriers(
    list: &ID3D12GraphicsCommandList,
    list7: Option<&ID3D12GraphicsCommandList7>,
    steps: &[Barriers],
) {
    let mut cast: Option<ID3D12GraphicsCommandList7> = None;
    for step in steps {
        match step {
            Barriers::Legacy(barriers) if !barriers.is_empty() => {
                // SAFETY: the caller's.
                unsafe { list.ResourceBarrier(barriers) };
            }
            Barriers::Legacy(_) => {}
            Barriers::Global(barrier) => {
                if list7.is_none() && cast.is_none() {
                    cast = windows::core::Interface::cast(list).ok();
                }
                let group = D3D12_BARRIER_GROUP {
                    Type: D3D12_BARRIER_TYPE_GLOBAL,
                    NumBarriers: 1,
                    Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: barrier },
                };
                match list7.or(cast.as_ref()) {
                    // SAFETY: the caller's; the barrier outlives the call.
                    Some(list7) => unsafe { list7.Barrier(&[group]) },
                    // (Not met: a global barrier is held only of a list that
                    // takes enhanced barriers, and every list of the device
                    // does. A wait for all unordered writes, the nearest.)
                    None => {
                        let wait = D3D12_RESOURCE_BARRIER {
                            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                                    pResource: std::mem::ManuallyDrop::new(None),
                                }),
                            },
                        };
                        // SAFETY: the caller's; names no resource.
                        unsafe { list.ResourceBarrier(&[wait]) };
                    }
                }
            }
        }
    }
}

/// Since the last frame-rate line: barrier calls asked for while held, calls
/// made of them, and state changes folded into a held one ([`more`]).
pub(crate) static STATS: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

pub(crate) struct Rec {
    list: ID3D12GraphicsCommandList,
    list1: Option<ID3D12GraphicsCommandList1>,
    list6: Option<ID3D12GraphicsCommandList6>,
    list7: Option<ID3D12GraphicsCommandList7>,
    any: AtomicBool,
    held: Mutex<Held>,
    /// Something but state was recorded since the list was opened: every
    /// use through `Deref` (draws, dispatches, copies, clears, queries, the
    /// interfaces cast from it), barriers, mesh draws; not the state
    /// [`Rec::quiet`] and [`Rec::list1_quiet`] give the list to.
    work: AtomicBool,
    /// Closed with nothing but state recorded, and allowed to be left out
    /// of its submission ([`Rec::close_list`]).
    left: AtomicBool,
    /// Closed with nothing recorded but the barriers it held, which it keeps
    /// here for its submission to record elsewhere at its place
    /// (`MUD_FOLD_BARRIER_LISTS`, [`Rec::close_list_folding`]).
    folded: Mutex<Held>,
}

impl Rec {
    pub(crate) fn new(list: ID3D12GraphicsCommandList) -> Self {
        let list1 = windows::core::Interface::cast::<ID3D12GraphicsCommandList1>(&list).ok();
        let list6 = windows::core::Interface::cast::<ID3D12GraphicsCommandList6>(&list).ok();
        let list7 = windows::core::Interface::cast::<ID3D12GraphicsCommandList7>(&list).ok();
        Self {
            list,
            list1,
            list6,
            list7,
            any: AtomicBool::new(false),
            held: Mutex::new(Held(Vec::new(), Vec::new())),
            work: AtomicBool::new(false),
            left: AtomicBool::new(false),
            folded: Mutex::new(Held(Vec::new(), Vec::new())),
        }
    }


    /// Whether anything but state was recorded since the list was opened,
    /// barriers held included.
    pub(crate) fn recorded(&self) -> bool {
        self.work.load(Relaxed) || self.any.load(Relaxed)
    }

    /// Whether the list was closed with nothing but state recorded, and may
    /// be left out of its submission (`super::lean`).
    pub(crate) fn left(&self) -> bool {
        self.left.load(Relaxed)
    }

    /// Closes the list, what is held recorded first; `may_leave`: it may be
    /// left out of its submission if nothing but state was recorded
    /// ([`Rec::left`]).
    #[cfg(test)]
    pub(crate) fn close_list(&self, may_leave: bool) -> windows::core::Result<()> {
        self.close_list_folding(may_leave, false)
    }

    /// [`Rec::close_list`]; with `fold`, a list in which nothing was recorded
    /// but the barriers it holds (the title's own, and the state changes the
    /// host asked for) is closed without them, and keeps them for its
    /// submission to record where the list would have run them
    /// ([`Rec::take_folded`], `super::lean`): the list itself then holds
    /// nothing and is not sent.
    pub(crate) fn close_list_folding(&self, may_leave: bool, fold: bool) -> windows::core::Result<()> {
        if self.any.load(Relaxed) {
            if fold && !self.work.load(Relaxed) {
                let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
                let mut folded = self.folded.lock().unwrap_or_else(|e| e.into_inner());
                // (In order: what was held ahead, global barriers among it,
                // then the barriers held last.)
                folded.1 = std::mem::take(&mut held.1);
                let last = std::mem::take(&mut held.0);
                if !last.is_empty() {
                    folded.1.push(Barriers::Legacy(last));
                }
                self.any.store(false, Relaxed);
            } else {
                self.flush();
            }
        }
        self.left.store(may_leave && !self.work.load(Relaxed), Relaxed);
        // SAFETY: our list.
        unsafe { self.list.Close() }
    }

    /// Whether nothing was recorded but barriers still held: such a list may
    /// be folded at its close ([`Rec::close_list_folding`]).
    pub(crate) fn barriers_alone(&self) -> bool {
        self.any.load(Relaxed) && !self.work.load(Relaxed)
    }

    /// The barriers [`Rec::close_list_folding`] kept, in order, taken (empty
    /// if none): they name resources the list's states and the title keep
    /// alive until its submission has run, as held ones do.
    pub(crate) fn take_folded(&self) -> Vec<Barriers> {
        std::mem::take(&mut self.folded.lock().unwrap_or_else(|e| e.into_inner()).1)
    }

    /// Opens the closed list again on `allocator`: nothing recorded in it.
    ///
    /// # Safety
    /// As `Reset`'s: the list is not executing.
    pub(crate) unsafe fn reset(&self, allocator: &ID3D12CommandAllocator) -> windows::core::Result<()> {
        // SAFETY: the caller's.
        let reset = unsafe { self.list.Reset(allocator, None) };
        self.work.store(false, Relaxed);
        self.left.store(false, Relaxed);
        self.folded.lock().unwrap_or_else(|e| e.into_inner()).1.clear();
        self.held.lock().unwrap_or_else(|e| e.into_inner()).1.clear();
        reset
    }

    /// The list's interface pointer, its name (records nothing).
    pub(crate) fn as_raw(&self) -> *mut std::ffi::c_void {
        windows::core::Interface::as_raw(&self.list)
    }

    /// Records `barriers` now, or holds them for the next use of the list.
    ///
    /// # Safety
    /// As `ResourceBarrier`'s: an open list, live resources.
    pub(crate) unsafe fn barriers(&self, barriers: &[D3D12_RESOURCE_BARRIER]) {
        if barriers.is_empty() {
            return;
        }
        if !on() {
            // (What was held while it was on goes first.)
            if self.any.load(Relaxed) {
                self.flush();
            }
            self.work.store(true, Relaxed);
            // SAFETY: the caller's.
            unsafe { self.list.ResourceBarrier(barriers) };
            return;
        }
        let more = more();
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        if barriers.len() <= 64 {
            let mut keep = 0u64;
            let mut folded = 0u64;
            for (i, b) in barriers.iter().enumerate() {
                if more && fold(&mut held.0, b) {
                    folded += 1;
                } else {
                    keep |= 1u64 << i;
                }
            }
            if folded > 0 {
                STATS[2].fetch_add(folded, Relaxed);
            }
            if keep != 0 {
                let conflict = !held.0.is_empty()
                    && barriers.iter().enumerate().any(|(i, b)| {
                        keep & (1u64 << i) != 0
                            && named(b).is_some_and(|r| held.0.iter().filter_map(named).any(|h| h == r))
                    });
                if conflict {
                    self.put_first(&mut held);
                }
                for (i, b) in barriers.iter().enumerate() {
                    if keep & (1u64 << i) != 0 {
                        // SAFETY: a plain copy of the descriptions; nothing is released
                        // through them (their pointers are borrowed, `ManuallyDrop`).
                        held.0.push(unsafe { std::ptr::read(b) });
                    }
                }
            }
        } else {
            let mut rest: Vec<&D3D12_RESOURCE_BARRIER> = barriers.iter().collect();
            if more {
                // Folded into what is held, each in turn: what is left is added.
                let before = rest.len();
                rest.retain(|b| !fold(&mut held.0, b));
                STATS[2].fetch_add((before - rest.len()) as u64, Relaxed);
            }
            // A resource whose state changes again: what is held goes first, so
            // that no call holds two changes of one resource.
            if rest.iter().filter_map(|b| named(b)).any(|r| held.0.iter().filter_map(named).any(|h| h == r)) {
                self.put_first(&mut held);
            }
            // SAFETY: a plain copy of the descriptions; nothing is released
            // through them (their pointers are borrowed, `ManuallyDrop`).
            held.0.extend(rest.iter().map(|b| unsafe { std::ptr::read(*b) }));
        }
        STATS[0].fetch_add(1, Relaxed);
        self.any.store(!held.0.is_empty() || !held.1.is_empty(), Relaxed);
    }

    /// What is held goes ahead of barriers that change a resource it changes
    /// again: recorded now, or, in a list of barriers alone so far with
    /// `MUD_FOLD_BARRIER_LISTS`, kept in order ahead of what is held next
    /// (the same order on the card, and the list may still be folded).
    fn put_first(&self, held: &mut Held) {
        if held.0.is_empty() {
            return;
        }
        if !self.work.load(Relaxed) && super::lean::fold_barriers_on() {
            held.1.push(Barriers::Legacy(std::mem::take(&mut held.0)));
            return;
        }
        self.emit(held);
    }

    /// What is held goes to the list, in order: what was held ahead, then
    /// the barriers held last.
    fn emit(&self, held: &mut Held) {
        if held.0.is_empty() && held.1.is_empty() {
            return;
        }
        self.work.store(true, Relaxed);
        if !held.1.is_empty() {
            let ahead = std::mem::take(&mut held.1);
            // SAFETY: the barriers were asked for on this open list, in
            // order; their resources are alive (`Held`).
            unsafe { record_barriers(&self.list, self.list7.as_ref(), &ahead) };
        }
        if !held.0.is_empty() {
            // SAFETY: as above.
            unsafe { self.list.ResourceBarrier(&held.0) };
            held.0.clear();
            STATS[1].fetch_add(1, Relaxed);
        }
    }

    /// The list for state that no barrier has to go before: the root
    /// signature, the pipeline, view heaps, root constants, root views,
    /// vertex/index buffers, targets, topology, viewports, scissors, blend
    /// factor, stencil reference and depth bounds (none of them reads or
    /// writes a resource until a draw, clear or dispatch, which goes through
    /// `Deref`). With [`more`] what is held stays held; else it is recorded
    /// first, as `Deref` does. Not counted as recorded ([`Rec::recorded`]).
    pub(crate) fn quiet(&self) -> &ID3D12GraphicsCommandList {
        if !more() && self.any.load(Relaxed) {
            self.flush();
        }
        &self.list
    }

    /// Cached `ID3D12GraphicsCommandList1`, leaving held barriers held when
    /// [`more`] is on (for `OMSetDepthBounds`).
    pub(crate) fn list1_quiet(&self) -> Option<&ID3D12GraphicsCommandList1> {
        if !more() && self.any.load(Relaxed) {
            self.flush();
        }
        self.list1.as_ref()
    }

    /// Cached `ID3D12GraphicsCommandList6`, with held barriers recorded first
    /// (for `DispatchMesh`).
    pub(crate) fn list6(&self) -> Option<&ID3D12GraphicsCommandList6> {
        if self.any.load(Relaxed) {
            self.flush();
        }
        self.work.store(true, Relaxed);
        self.list6.as_ref()
    }

    /// Records one enhanced global barrier, after what is held; `false` if
    /// the list does not take enhanced barriers (nothing recorded).
    ///
    /// # Safety
    /// An open list.
    pub(crate) unsafe fn global(&self, barrier: &D3D12_GLOBAL_BARRIER) -> bool {
        // (`MUD_FOLD_BARRIER_LISTS`: in a list of barriers alone so far it is
        // held too, in order after what is held, so that the list may be
        // folded; recorded at the list's next use as before. The game's
        // barriers are mostly these, with precise barriers: 84 of its 166
        // lists a frame held nothing else, 2026-12-10.)
        if self.list7.is_some() && on() && !self.work.load(Relaxed) && super::lean::fold_barriers_on() {
            let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
            let last = std::mem::take(&mut held.0);
            if !last.is_empty() {
                held.1.push(Barriers::Legacy(last));
            }
            held.1.push(Barriers::Global(*barrier));
            self.any.store(true, Relaxed);
            return true;
        }
        if self.any.load(Relaxed) {
            self.flush();
        }
        let Some(list) = self.list7.as_ref() else {
            return false;
        };
        self.work.store(true, Relaxed);
        let group = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_GLOBAL,
            NumBarriers: 1,
            Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: barrier },
        };
        // SAFETY: the caller's; the barrier outlives the call.
        unsafe { list.Barrier(&[group]) };
        true
    }

    /// What is held goes to the list (what was held ahead first, in order;
    /// the barriers held last in one call).
    fn flush(&self) {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        self.any.store(false, Relaxed);
        self.emit(&mut held);
    }
}

/// The resource a state change or aliasing names (its interface pointer).
fn named(b: &D3D12_RESOURCE_BARRIER) -> Option<usize> {
    // SAFETY: the union's member is the one `Type` says; a pointer read.
    unsafe {
        let p: Option<&ID3D12Resource> = match b.Type {
            D3D12_RESOURCE_BARRIER_TYPE_TRANSITION => b.Anonymous.Transition.pResource.as_ref(),
            D3D12_RESOURCE_BARRIER_TYPE_ALIASING => b.Anonymous.Aliasing.pResourceAfter.as_ref(),
            _ => None,
        };
        p.map(|r| windows::core::Interface::as_raw(r) as usize)
    }
}

/// States no command writes a resource in: a way into another state and back
/// with nothing between changes nothing.
const READ_ONLY: i32 = D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER.0
    | D3D12_RESOURCE_STATE_INDEX_BUFFER.0
    | D3D12_RESOURCE_STATE_DEPTH_READ.0
    | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0
    | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0
    | D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT.0
    | D3D12_RESOURCE_STATE_COPY_SOURCE.0
    | D3D12_RESOURCE_STATE_RESOLVE_SOURCE.0;

/// What a way from `state` and back to it (nothing recorded between) leaves:
/// `Some(false)` nothing, `Some(true)` a wait for the unordered writes
/// before, `None` not known to be either (the two changes stay).
///
/// Render targets and depth writes need no barrier between two draws in the
/// same state (the rasterizer keeps their order); unordered access does, a
/// wait for the writes before. Copies, resolves and the common state (copies
/// promote to it) are left alone.
fn round_trip(state: D3D12_RESOURCE_STATES) -> Option<bool> {
    let s = state.0;
    if state == D3D12_RESOURCE_STATE_UNORDERED_ACCESS {
        return Some(true);
    }
    if state == D3D12_RESOURCE_STATE_RENDER_TARGET || state == D3D12_RESOURCE_STATE_DEPTH_WRITE || (s != 0 && s & !READ_ONLY == 0) {
        return Some(false);
    }
    None
}

/// Folds a state change `b` into the change of the same resource held in
/// `held`, whether it did. Only a whole change (no split, flags none) of the
/// same subresources whose state after is `b`'s before, the only one held of
/// that resource: `A -> B` and `B -> C` become `A -> C`; `A -> B` and
/// `B -> A` go ([`round_trip`]), leaving a wait for unordered writes of the
/// resource where `A` is unordered access.
fn fold(held: &mut Vec<D3D12_RESOURCE_BARRIER>, b: &D3D12_RESOURCE_BARRIER) -> bool {
    if b.Type != D3D12_RESOURCE_BARRIER_TYPE_TRANSITION || b.Flags != D3D12_RESOURCE_BARRIER_FLAG_NONE {
        return false;
    }
    let Some(resource) = named(b) else {
        return false;
    };
    let mut found = None;
    for (i, h) in held.iter().enumerate() {
        if named(h) == Some(resource) {
            if found.is_some() {
                return false;
            }
            found = Some(i);
        }
    }
    let Some(i) = found else {
        return false;
    };
    let h = &held[i];
    if h.Type != D3D12_RESOURCE_BARRIER_TYPE_TRANSITION || h.Flags != D3D12_RESOURCE_BARRIER_FLAG_NONE {
        return false;
    }
    // SAFETY: both are transitions (checked above).
    let (was, now) = unsafe { (&h.Anonymous.Transition, &b.Anonymous.Transition) };
    if was.Subresource != now.Subresource || was.StateAfter != now.StateBefore {
        return false;
    }
    if was.StateBefore != now.StateAfter {
        let (subresource, from, to) = (was.Subresource, was.StateBefore, now.StateAfter);
        // SAFETY: a transition; only plain fields change.
        unsafe {
            let t = &mut *held[i].Anonymous.Transition;
            t.Subresource = subresource;
            t.StateBefore = from;
            t.StateAfter = to;
        }
        return true;
    }
    let Some(wait) = round_trip(was.StateBefore) else {
        return false;
    };
    // (The description is a copy whose pointer is borrowed: nothing to let go.)
    let gone = held.remove(i);
    if wait {
        // SAFETY: a transition (checked above); the pointer is copied, as
        // borrowed as it was.
        let pointer: std::mem::ManuallyDrop<Option<ID3D12Resource>> = unsafe { std::ptr::read(&gone.Anonymous.Transition.pResource) };
        let covered = held.iter().any(|h| {
            // SAFETY: the union's member is the one `Type` says.
            h.Type == D3D12_RESOURCE_BARRIER_TYPE_UAV
                && unsafe { h.Anonymous.UAV.pResource.as_ref() }.is_none_or(|r| windows::core::Interface::as_raw(r) as usize == resource)
        });
        if !covered {
            held.push(D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 { UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: pointer }) },
            });
        }
    }
    true
}

impl std::ops::Deref for Rec {
    type Target = ID3D12GraphicsCommandList;

    /// The list, with what is held recorded first; counted as recorded in
    /// ([`Rec::recorded`]).
    fn deref(&self) -> &ID3D12GraphicsCommandList {
        if self.any.load(Relaxed) {
            self.flush();
        }
        self.work.store(true, Relaxed);
        &self.list
    }
}

/// For the frame-rate line.
pub(crate) fn line(frames: f64) {
    let [asked, made, folded] = [0, 1, 2].map(|i| STATS[i].swap(0, Relaxed) as f64 / frames);
    if asked > 0.0 {
        tracing::info!(
            "barrier calls per frame (MUD_JOIN_BARRIERS): {asked:.0} asked for, {made:.0} made of them; {folded:.0} state changes \
             folded into a held one (MUD_JOIN_BARRIERS_MORE={})",
            u8::from(more())
        );
    }
    crate::list::groups::line(frames);
    crate::list::syncs::line(frames);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A buffer of the host device, or `None` without one.
    fn buffer() -> Option<ID3D12Resource> {
        Some(crate::host::host()?.shared_buffer(65536)?.0)
    }

    fn change(r: &ID3D12Resource, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
        crate::host::transition(r, from, to)
    }

    /// (type, resource, before, after) of each.
    fn seen(held: &[D3D12_RESOURCE_BARRIER]) -> Vec<(i32, Option<usize>, i32, i32)> {
        held.iter()
            .map(|h| {
                // SAFETY: the union's member is the one `Type` says.
                unsafe {
                    match h.Type {
                        D3D12_RESOURCE_BARRIER_TYPE_TRANSITION => {
                            let t = &h.Anonymous.Transition;
                            (h.Type.0, named(h), t.StateBefore.0, t.StateAfter.0)
                        }
                        D3D12_RESOURCE_BARRIER_TYPE_UAV => {
                            (h.Type.0, h.Anonymous.UAV.pResource.as_ref().map(|r| windows::core::Interface::as_raw(r) as usize), 0, 0)
                        }
                        _ => (h.Type.0, None, 0, 0),
                    }
                }
            })
            .collect()
    }

    #[test]
    fn a_change_then_the_next_is_one_change() {
        let Some(a) = buffer() else { return };
        let (srv, uav, copy) = (D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
        let mut held = vec![change(&a, uav, srv)];
        assert!(fold(&mut held, &change(&a, srv, copy)));
        let id = windows::core::Interface::as_raw(&a) as usize;
        assert_eq!(seen(&held), vec![(D3D12_RESOURCE_BARRIER_TYPE_TRANSITION.0, Some(id), uav.0, copy.0)]);
    }

    #[test]
    fn there_and_back_is_nothing_or_a_wait_for_unordered_writes() {
        let (Some(a), Some(b)) = (buffer(), buffer()) else { return };
        let (srv, uav, depth) =
            (D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_DEPTH_WRITE);
        // Depth writes to shader reads and back: nothing.
        let mut held = vec![change(&b, srv, D3D12_RESOURCE_STATE_COPY_DEST), change(&a, depth, srv)];
        assert!(fold(&mut held, &change(&a, srv, depth)));
        assert_eq!(seen(&held).len(), 1);
        // Unordered access and back: a wait for that resource's writes.
        let mut held = vec![change(&a, uav, srv)];
        assert!(fold(&mut held, &change(&a, srv, uav)));
        let id = windows::core::Interface::as_raw(&a) as usize;
        assert_eq!(seen(&held), vec![(D3D12_RESOURCE_BARRIER_TYPE_UAV.0, Some(id), 0, 0)]);
    }

    #[test]
    fn what_is_not_known_to_be_alike_is_not_folded() {
        let (Some(a), Some(b)) = (buffer(), buffer()) else { return };
        let (srv, dest, common) = (D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON);
        // Copies' state and back: left alone.
        let mut held = vec![change(&a, dest, srv)];
        assert!(!fold(&mut held, &change(&a, srv, dest)));
        // The common state and back: left alone.
        let mut held = vec![change(&a, common, srv)];
        assert!(!fold(&mut held, &change(&a, srv, common)));
        // Not from the state the held one ends in.
        let mut held = vec![change(&a, common, srv)];
        assert!(!fold(&mut held, &change(&a, dest, common)));
        // Another resource: nothing to fold into.
        let mut held = vec![change(&a, common, srv)];
        assert!(!fold(&mut held, &change(&b, srv, dest)));
        // Two held changes of the resource: not one to fold into.
        let mut half = change(&a, common, srv);
        // SAFETY: a transition.
        unsafe { (*half.Anonymous.Transition).Subresource = 0 };
        let mut held = vec![half, change(&a, srv, dest)];
        assert!(!fold(&mut held, &change(&a, dest, srv)));
        // Of one subresource after a change of all of them.
        let mut held = vec![change(&a, common, srv)];
        let mut one = change(&a, srv, dest);
        // SAFETY: a transition.
        unsafe { (*one.Anonymous.Transition).Subresource = 0 };
        assert!(!fold(&mut held, &one));
    }

    /// Held barriers are recorded in one call; a list with them closes and
    /// runs on the card (the debug layer, if on, finds nothing wrong).
    #[test]
    fn folded_barriers_record_and_run() {
        let Some(host) = crate::host::host() else { return };
        let (Some(a), Some(b)) = (buffer(), buffer()) else { return };
        let Ok(list) = host.new_list() else { return };
        let (common, srv, dest) = (D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COPY_DEST);
        let mut held = vec![change(&a, common, dest), change(&b, common, srv)];
        assert!(fold(&mut held, &change(&a, dest, srv)));
        assert!(fold(&mut held, &change(&b, srv, dest)));
        // Back to the common state: not folded away (copies promote to it).
        assert!(!fold(&mut held, &change(&a, srv, common)));
        assert_eq!(held.len(), 2);
        // SAFETY: an open list, live buffers.
        unsafe {
            list.list.barriers(&held);
            list.list.barriers(&[change(&a, srv, common), change(&b, dest, common)]);
        }
        list.close();
    }

    /// Folded barriers recorded elsewhere, in order: joined ones and a global
    /// barrier, on a list of the device (through its enhanced barriers, or
    /// the nearest wait without them); the list closes.
    #[test]
    fn folded_steps_record_on_another_list() {
        let Some(host) = crate::host::host() else { return };
        let Some(a) = buffer() else { return };
        let Ok(list) = host.new_list() else { return };
        let global = D3D12_GLOBAL_BARRIER {
            SyncBefore: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
            SyncAfter: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
            AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
            AccessAfter: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        };
        let (common, dest) = (D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST);
        let steps = [
            Barriers::Legacy(vec![change(&a, common, dest)]),
            Barriers::Global(global),
            Barriers::Legacy(vec![change(&a, dest, common)]),
        ];
        // SAFETY: an open list, a live buffer.
        unsafe { record_barriers(&list.list.list, None, &steps) };
        list.list.close_list(false).unwrap();
    }

    /// A list holding barriers alone, closed folding, keeps them for its
    /// submission and records nothing; taken once. Closed without folding, it
    /// records them as before.
    #[test]
    fn a_list_of_barriers_alone_keeps_them_for_its_submission() {
        let Some(host) = crate::host::host() else { return };
        let Some(a) = buffer() else { return };
        let Ok(list) = host.new_list() else { return };
        let hold = |list: &crate::host::HostList| {
            // (Held as joining holds them, `on`.)
            list.list.held.lock().unwrap().0.push(change(&a, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST));
            list.list.any.store(true, Relaxed);
        };
        hold(&list);
        list.list.close_list_folding(false, true).unwrap();
        assert!(!list.list.recorded(), "nothing recorded in the list");
        assert_eq!(list.list.take_folded().len(), 1);
        assert!(list.list.take_folded().is_empty(), "taken once");
        // SAFETY: the list never ran.
        unsafe { list.list.reset(&list.allocator.now()) }.unwrap();
        hold(&list);
        list.list.close_list_folding(false, false).unwrap();
        assert!(list.list.recorded() && list.list.take_folded().is_empty(), "recorded as before");
    }

    /// A list given state alone (through `quiet`) may be left out; one with
    /// a barrier recorded may not; a reset opens it with nothing recorded.
    #[test]
    fn a_list_of_state_alone_may_be_left_out() {
        let Some(host) = crate::host::host() else { return };
        let Ok(list) = host.new_list() else { return };
        let viewport = D3D12_VIEWPORT { Width: 16.0, Height: 16.0, MaxDepth: 1.0, ..Default::default() };
        // SAFETY: an open list.
        unsafe { list.list.quiet().RSSetViewports(&[viewport]) };
        let _ = list.list.as_raw();
        assert!(!list.list.recorded());
        list.list.close_list(true).unwrap();
        assert!(list.list.left());
        // SAFETY: the list never ran.
        unsafe { list.list.reset(&list.allocator.now()) }.unwrap();
        assert!(!list.list.left() && !list.list.recorded());
        let wait = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
            },
        };
        // SAFETY: an open list; a wait for all unordered writes.
        unsafe { list.list.barriers(&[wait]) };
        assert!(list.list.recorded());
        list.list.close_list(true).unwrap();
        assert!(!list.list.left());
        // SAFETY: the list never ran.
        unsafe { list.list.reset(&list.allocator.now()) }.unwrap();
        list.list.close_list(false).unwrap();
        assert!(!list.list.left(), "not allowed to be left out");
    }

}
