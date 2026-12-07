//! What the builds record with (`plan-dxr-port.md`, phase 5): the
//! list they record on ([`Rec`]: the host list behind a title list, or a
//! test's own), their own card buffers ([`take`]: scratch, decoded inputs,
//! rewritten instances, pooled) and the slots the card writes compacted
//! sizes into ([`SizeSlot`]).
//!
//! The builds use their own scratch, never the title's: the prebuild tells
//! the title 256 bytes of scratch, so its scratch memory costs nothing, and
//! the host's scratch is the size the host's driver asks for.
//!
//! Every buffer here is in the common state between uses: a buffer decays
//! to it when the submission that used it has run, and each use moves it
//! out and back within the work it records (two lists of one submission may
//! each use a buffer of the same pool in turn).

use std::any::Any;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::*;

use super::sparse::{Class, Whole};

/// Where the builds record: a list open for recording, upload memory alive
/// until it is reset, the title buffers' host copies, and what is to be
/// kept or written once it has run.
pub(crate) trait Rec {
    /// The list, in DXR's interface.
    fn list(&self) -> &ID3D12GraphicsCommandList4;
    /// `len` bytes of upload memory on 256 until the list is reset: the card
    /// address and the CPU pointer.
    fn upload(&self, len: u64) -> Option<(u64, *mut u8)>;
    /// The host card address of `len` bytes of title memory at `at`, brought
    /// up to date on the list; `None` without a host copy.
    fn source(&self, at: u64, len: u64) -> Option<u64>;
    /// Keeps `held` alive until the list has run and is reset.
    fn hold(&self, held: Box<dyn Any + Send + Sync>);
    /// Writes 8 bytes at the title address `dest` once the list has run:
    /// the slot's value, or `value` without a slot.
    fn write_after(&self, dest: u64, slot: Option<&Arc<SizeSlot>>, value: u64);
    /// Sets `flag` once the list has run and every submission running when
    /// it was sent has finished (a top level built on it may be shown in
    /// view heap slots from then on, phase 6).
    fn after_run(&self, flag: Arc<std::sync::atomic::AtomicBool>);
}

/// Sets its flag when dropped: given to `crate::host::retire` at a list's
/// submission ([`Rec::after_run`]).
struct Ran(Arc<std::sync::atomic::AtomicBool>);

impl Drop for Ran {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// The title's buffers through a [`Rec`], for `super::inputs::geometry`.
pub(crate) struct Via<'a>(pub(crate) &'a dyn Rec);

impl super::inputs::Sources for Via<'_> {
    fn host(&mut self, at: u64, len: u64) -> Option<u64> {
        self.0.source(at, len)
    }
}

/// The host list behind a title list, as the builds record on it.
pub(crate) struct TitleRec<'a> {
    pub(crate) host: &'a crate::host::HostList,
    pub(crate) list: ID3D12GraphicsCommandList4,
}

impl<'a> TitleRec<'a> {
    /// The list `host` in DXR's interface, its held barriers recorded first;
    /// `None` on a device without it.
    pub(crate) fn new(host: &'a crate::host::HostList) -> Option<TitleRec<'a>> {
        use windows::core::Interface;
        let list = (*host.list).cast::<ID3D12GraphicsCommandList4>().ok()?;
        Some(TitleRec { host, list })
    }
}

impl Rec for TitleRec<'_> {
    fn list(&self) -> &ID3D12GraphicsCommandList4 {
        &self.list
    }

    fn upload(&self, len: u64) -> Option<(u64, *mut u8)> {
        self.host.scratch(len)
    }

    fn source(&self, at: u64, len: u64) -> Option<u64> {
        let shadow = crate::shadow::find(at, len.max(1))?;
        if shadow.left(at) < len {
            return None;
        }
        shadow.refresh(self.host, at, len);
        Some(shadow.gpu(at))
    }

    fn hold(&self, held: Box<dyn Any + Send + Sync>) {
        self.host.defer_host(move || {
            let _ = &held;
        });
    }

    fn write_after(&self, dest: u64, slot: Option<&Arc<SizeSlot>>, value: u64) {
        let what = match slot {
            Some(slot) => {
                self.hold(Box::new(slot.clone()));
                crate::queue::Written::Mapped(slot.cpu() as usize)
            }
            None => crate::queue::Written::Value(value),
        };
        self.host.defer_write(dest as *mut u8, what, 8);
    }

    fn after_run(&self, flag: Arc<std::sync::atomic::AtomicBool>) {
        self.host.defer_host(move || crate::host::retire(Ran(flag.clone())));
    }
}

// ---- the builds' own buffers ----

/// The smallest buffer the pool makes; others are powers of two.
const SMALLEST: u64 = 64 << 10;
/// Bytes of idle buffers the pool keeps at most.
const KEPT_MOST: u64 = 64 << 20;

/// The pool: buffers a list may be holding (in use while another holds
/// them too).
static POOL: Mutex<Vec<Arc<Whole>>> = Mutex::new(Vec::new());

/// A buffer of ours of at least `len` bytes on the card, in the common
/// state, that no list holds; the pool's if one is free, else made.
pub(crate) fn take(device: &ID3D12Device, len: u64) -> Option<Arc<Whole>> {
    let size = len.max(SMALLEST).next_power_of_two();
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(free) = pool.iter().find(|w| w.bytes() >= size && w.bytes() < 2 * size && Arc::strong_count(w) == 1) {
        return Some(free.clone());
    }
    let made = Arc::new(Whole::new(device, size, D3D12_RESOURCE_STATE_COMMON, Class::Work)?);
    crate::host::name(made.resource(), || format!("host ray tracing: work {size:#x}"));
    pool.push(made.clone());
    // Idle buffers past the most kept go, the largest first.
    let idle: u64 = pool.iter().filter(|w| Arc::strong_count(w) == 1).map(|w| w.bytes()).sum();
    if idle > KEPT_MOST {
        pool.sort_by_key(|w| std::cmp::Reverse(w.bytes()));
        let mut over = idle - KEPT_MOST;
        pool.retain(|w| {
            if over > 0 && Arc::strong_count(w) == 1 {
                over = over.saturating_sub(w.bytes());
                return false;
            }
            true
        });
    }
    Some(made)
}

/// The pool's buffers and their bytes, for the recorder line.
pub(crate) fn pooled() -> (u64, u64) {
    let pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    (pool.len() as u64, pool.iter().map(|w| w.bytes()).sum())
}

/// Moves `resource` between two states on `list`.
pub(crate) fn barrier(list: &ID3D12GraphicsCommandList4, resources: &[&ID3D12Resource], before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) {
    if resources.is_empty() {
        return;
    }
    let barriers: Vec<D3D12_RESOURCE_BARRIER> = resources.iter().map(|r| crate::host::transition(r, before, after)).collect();
    // SAFETY: an open list; the resources outlive the list's run (held).
    unsafe { list.ResourceBarrier(&barriers) };
}

/// A barrier on every unordered access before it against every one after
/// (structures are written and read as unordered access).
pub(crate) fn uav_barrier(list: &ID3D12GraphicsCommandList4) {
    let barrier = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 { UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }) },
    };
    // SAFETY: an open list.
    unsafe { list.ResourceBarrier(&[barrier]) };
}

// ---- compacted sizes ----

/// Slots a page of them holds.
const PAGE_SLOTS: usize = 8192;

/// A page of slots: a buffer the CPU maps and the card writes.
struct Page {
    resource: ID3D12Resource,
    cpu: usize,
    gpu: u64,
}

// SAFETY: D3D12 objects are free-threaded; the mapping lives as the buffer.
unsafe impl Send for Page {}
// SAFETY: as above.
unsafe impl Sync for Page {}

/// The pages, and the slots free in them.
struct Slots {
    pages: Vec<Arc<Page>>,
    free: Vec<(usize, usize)>,
}

static SLOTS: Mutex<Slots> = Mutex::new(Slots { pages: Vec::new(), free: Vec::new() });

/// Slots handed out and alive.
static SLOTS_ALIVE: AtomicU64 = AtomicU64::new(0);

/// Eight bytes the card writes a structure's post-build information into
/// (its compacted size), which the CPU reads once the list has run. The slot
/// goes back to its page when the last holder drops it.
pub(crate) struct SizeSlot {
    page: Arc<Page>,
    index: usize,
}

impl SizeSlot {
    /// A free slot, set to 0; a new page of slots where none is free.
    pub(crate) fn new() -> Option<Arc<SizeSlot>> {
        let mut s = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        if s.free.is_empty() {
            let host = crate::host::host()?;
            let (resource, cpu) = host.later_shared_buffer((PAGE_SLOTS * 8) as u64)?;
            crate::host::name(&resource, || "host ray tracing: compacted sizes".to_owned());
            // SAFETY: a live buffer.
            let gpu = unsafe { resource.GetGPUVirtualAddress() };
            let page = s.pages.len();
            s.pages.push(Arc::new(Page { resource, cpu: cpu as usize, gpu }));
            s.free.extend((0..PAGE_SLOTS).rev().map(|i| (page, i)));
        }
        let (page, index) = s.free.pop()?;
        let slot = SizeSlot { page: s.pages[page].clone(), index };
        // SAFETY: the slot's eight bytes of the mapped page.
        unsafe { (slot.cpu() as *mut u64).write_volatile(0) };
        SLOTS_ALIVE.fetch_add(1, Ordering::Relaxed);
        Some(Arc::new(slot))
    }

    /// Its card address (in the page, on 8).
    pub(crate) fn gpu(&self) -> u64 {
        self.page.gpu + 8 * self.index as u64
    }

    /// Its CPU address.
    pub(crate) fn cpu(&self) -> *const u64 {
        (self.page.cpu + 8 * self.index) as *const u64
    }

    /// The page's buffer (for its barriers).
    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.page.resource
    }

    /// What the card wrote (0 until the list that writes it has run).
    pub(crate) fn value(&self) -> u64 {
        // SAFETY: the slot's eight bytes of the mapped page.
        unsafe { self.cpu().read_volatile() }
    }
}

impl Drop for SizeSlot {
    fn drop(&mut self) {
        let mut s = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        let page = s.pages.iter().position(|p| Arc::ptr_eq(p, &self.page)).unwrap_or(usize::MAX);
        if page != usize::MAX {
            s.free.push((page, self.index));
        }
        SLOTS_ALIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Size slots alive.
pub(crate) fn slots_alive() -> u64 {
    SLOTS_ALIVE.load(Ordering::Relaxed)
}
