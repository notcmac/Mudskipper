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
    /// Runs `work` when the list is submitted, in its place among the
    /// list's steps (after the refreshes asked before it); a test's own
    /// list runs nothing.
    fn at_submit(&self, work: Box<dyn Fn() + Send + 'static>) {
        let _ = work;
    }
    /// Writes 8 bytes at the title address `dest` once the list has run:
    /// the slot's value, or `value` without a slot.
    fn write_after(&self, dest: u64, slot: Option<&Arc<SizeSlot>>, value: u64);
    /// Sets `flag` once the list has run and every submission running when
    /// it was sent has finished (a top level built on it may be shown in
    /// view heap slots from then on, phase 6).
    fn after_run(&self, flag: Arc<std::sync::atomic::AtomicBool>);
    /// The host list it records on, as a number a bind on the same list
    /// gives (`crate::host::HostList`'s address; `MUD_RT_BIND_RAN`); 0 for
    /// none (a test's own list).
    fn key(&self) -> usize {
        0
    }
    /// Begins timing `what` on the card ([`timed`]: the work of ours the
    /// measured recordings and the card-cost panel show by name,
    /// `crate::host::HostList::own_begin`); `None` where nothing is timed.
    fn time(&self, what: &'static str) -> Option<u32> {
        let _ = what;
        None
    }
    /// Ends the timing [`Rec::time`] began.
    fn timed(&self, mark: Option<u32>) {
        let _ = mark;
    }
}

/// The names the builds' work is timed under on the card ([`Rec::time`]),
/// by kind: the passes that decode inputs and rewrite instances, the bottom
/// levels built or updated, those rehydrated, the top levels, the copies of
/// positions, the post-build information and the structure copies.
pub(crate) mod timed {
    pub(crate) const PASSES: &str = "host ray tracing: input passes";
    pub(crate) const BOTTOMS: &str = "host ray tracing: bottom levels built or updated";
    pub(crate) const REHYDRATED: &str = "host ray tracing: bottom levels rehydrated";
    pub(crate) const TOPS: &str = "host ray tracing: top levels";
    pub(crate) const POSITIONS: &str = "host ray tracing: copies of positions";
    pub(crate) const POSTBUILD: &str = "host ray tracing: post-build sizes";
    pub(crate) const COPIES: &str = "host ray tracing: structure copies";
    /// Every one, in the order the line says them.
    pub(crate) const ALL: [&str; 7] = [PASSES, BOTTOMS, REHYDRATED, TOPS, POSITIONS, POSTBUILD, COPIES];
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
        let _timed = super::spent::time(super::spent::Part::Sources);
        let shadow = crate::shadow::find(at, len.max(1))?;
        if shadow.left(at) < len {
            return None;
        }
        #[cfg(feature = "diagnostics")]
        super::bind::claimed_source(at, len);
        shadow.refresh(self.host, at, len);
        Some(shadow.gpu(at))
    }

    fn hold(&self, held: Box<dyn Any + Send + Sync>) {
        self.host.defer_host(move || {
            let _ = &held;
        });
    }

    fn at_submit(&self, work: Box<dyn Fn() + Send + 'static>) {
        self.host.defer_host(work);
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

    fn key(&self) -> usize {
        list_key(self.host)
    }

    fn time(&self, what: &'static str) -> Option<u32> {
        self.host.own_begin(what)
    }

    fn timed(&self, mark: Option<u32>) {
        self.host.cost_end(mark);
    }
}

/// The number [`Rec::key`] gives for the host list `list`.
pub(crate) fn list_key(list: &crate::host::HostList) -> usize {
    std::ptr::from_ref(list) as usize
}

// ---- the builds' own buffers ----

/// The smallest buffer the pool makes; others are powers of two.
const SMALLEST: u64 = 64 << 10;
/// Bytes of idle buffers the pool keeps at most.
const KEPT_MOST: u64 = 64 << 20;

/// The pool: buffers a list may be holding (in use while another holds
/// them too).
static POOL: Mutex<Vec<Arc<Whole>>> = Mutex::new(Vec::new());

/// `MUD_RT_WORK_CHUNKS=1` (2026-12-10, off by default): the builds' buffers
/// are taken in quarter steps of a power of two instead of whole powers
/// ([`size_for`]), and each list carves the inputs and scratch of all its
/// builds from one chunk of each in turn ([`take_for`]), instead of a buffer
/// of each a build. Run R9 held 179 buffers of 189 MB. Off: as before.
pub(crate) fn chunks_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_RT_WORK_CHUNKS"))
}

/// The bytes a buffer of the pool for `len` bytes has: at least
/// [`SMALLEST`], a power of two, or with `quarters` the next of 1.25, 1.5,
/// 1.75 and 2 times the power of two below (a quarter of it at most
/// unused instead of a half).
pub(crate) fn size_for(len: u64, quarters: bool) -> u64 {
    let len = len.max(SMALLEST);
    let power = len.next_power_of_two();
    if !quarters || power == len {
        return power;
    }
    len.next_multiple_of(power / 8)
}

/// The least a list's chunk has ([`take_for`]): its builds' inputs or
/// scratch of a frame mostly fit one.
const CHUNK_LEAST: u64 = 1 << 20;

/// What a chunk of a list's holds ([`take_for`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Use {
    /// Decoded indices and positions, rewritten instances.
    Inputs,
    /// The builds' scratch.
    Scratch,
}

/// Each list's chunk in use for each [`Use`] and how much of it is taken,
/// by (list, use): until the list is reset ([`ListChunks`]).
static LISTS: Mutex<Option<std::collections::HashMap<(usize, Use), (Arc<Whole>, u64)>>> = Mutex::new(None);

/// Held by a list that has chunks ([`take_for`]): its entries go when it is
/// reset (every submission of it has run), and the chunks with them, once
/// the list's own holds of them are gone too.
struct ListChunks(usize);

impl Drop for ListChunks {
    fn drop(&mut self) {
        let mut lists = LISTS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = lists.as_mut() {
            map.retain(|(key, _), _| *key != self.0);
        }
    }
}

/// `len` bytes for `what` of a build on `rec`'s list: a buffer and the
/// offset in it (on 256). With [`chunks_on`] a range of the list's chunk
/// for `what` (a new chunk where it has no room: [`CHUNK_LEAST`] at least);
/// else, or for a record of no host list, a buffer of its own at 0
/// ([`take`]). The caller holds the buffer on the list.
pub(crate) fn take_for(rec: &dyn Rec, device: &ID3D12Device, what: Use, len: u64) -> Option<(Arc<Whole>, u64)> {
    take_in(rec, device, what, len, chunks_on())
}

/// [`take_for`] with the switch `chunks`.
fn take_in(rec: &dyn Rec, device: &ID3D12Device, what: Use, len: u64, chunks: bool) -> Option<(Arc<Whole>, u64)> {
    let key = rec.key();
    if !chunks || key == 0 {
        return take(device, len).map(|w| (w, 0));
    }
    let len = len.max(1).next_multiple_of(256);
    let mut lists = LISTS.lock().unwrap_or_else(|e| e.into_inner());
    let map = lists.get_or_insert_with(Default::default);
    if let Some((chunk, used)) = map.get_mut(&(key, what))
        && *used + len <= chunk.bytes()
    {
        let at = *used;
        *used += len;
        return Some((chunk.clone(), at));
    }
    let first = !map.keys().any(|(k, _)| *k == key);
    let chunk = take(device, len.max(CHUNK_LEAST))?;
    map.insert((key, what), (chunk.clone(), len));
    drop(lists);
    if first {
        rec.hold(Box::new(ListChunks(key)));
    }
    Some((chunk, 0))
}

/// A buffer of ours of at least `len` bytes on the card, in the common
/// state, that no list holds; the pool's if one is free, else made.
pub(crate) fn take(device: &ID3D12Device, len: u64) -> Option<Arc<Whole>> {
    let size = size_for(len, chunks_on());
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(free) = pool.iter().find(|w| w.bytes() >= size && w.bytes() < 2 * size && Arc::strong_count(w) == 1) {
        return Some(free.clone());
    }
    let made = Arc::new(Whole::new(device, size, D3D12_RESOURCE_STATE_COMMON, Class::Work)?);
    crate::host::name(made.resource(), || format!("host ray tracing: work {size:#x}"));
    pool.push(made.clone());
    trim_pool(&mut pool);
    Some(made)
}

/// Idle buffers of `pool` past [`KEPT_MOST`] go, the largest first (released
/// once the submissions running have finished: `Whole`'s drop).
fn trim_pool(pool: &mut Vec<Arc<Whole>>) {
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
}

/// `MUD_RT_WORK_TRIM` (on unless `0`, 2026-12-10): the idle work buffers
/// past [`KEPT_MOST`] go at each recorder line too ([`trim`]), not only when
/// a new buffer is made. The loading's thousands of rehydrations left 273
/// buffers of 795 MB in run R18, kept for good once the world needed none
/// anew. `0`: as before.
pub(crate) fn trim_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var_os("MUD_RT_WORK_TRIM").is_some_and(|v| v == "0"))
}

/// The idle buffers past [`KEPT_MOST`] go ([`trim_on`]; the builds' recorder
/// line calls it).
pub(crate) fn trim() {
    if trim_on() {
        trim_pool(&mut POOL.lock().unwrap_or_else(|e| e.into_inner()));
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt::testing::{Card, TestRec};

    /// A test's record that says it is on a host list (`key`), as a title
    /// list's record does.
    struct Keyed<'a>(TestRec<'a>, usize);

    impl Rec for Keyed<'_> {
        fn list(&self) -> &ID3D12GraphicsCommandList4 {
            self.0.list()
        }
        fn upload(&self, len: u64) -> Option<(u64, *mut u8)> {
            self.0.upload(len)
        }
        fn source(&self, at: u64, len: u64) -> Option<u64> {
            self.0.source(at, len)
        }
        fn hold(&self, held: Box<dyn Any + Send + Sync>) {
            self.0.hold(held);
        }
        fn write_after(&self, dest: u64, slot: Option<&Arc<SizeSlot>>, value: u64) {
            self.0.write_after(dest, slot, value);
        }
        fn after_run(&self, flag: Arc<std::sync::atomic::AtomicBool>) {
            self.0.after_run(flag);
        }
        fn key(&self) -> usize {
            self.1
        }
    }

    /// `MUD_RT_WORK_CHUNKS`' sizes: powers of two, or quarter steps of the
    /// power below.
    #[test]
    fn work_buffers_are_sized_in_quarter_steps() {
        assert_eq!(size_for(1, false), SMALLEST);
        assert_eq!(size_for(100 << 10, false), 128 << 10);
        assert_eq!(size_for(100 << 10, true), 112 << 10, "1.75 x 64 KiB");
        assert_eq!(size_for(65 << 10, true), 80 << 10, "1.25 x 64 KiB");
        assert_eq!(size_for(128 << 10, true), 128 << 10, "a power stays");
        assert_eq!(size_for(5 << 20, true), 5 << 20, "1.25 x 4 MiB");
    }

    /// `MUD_RT_WORK_CHUNKS`: a list's builds take ranges of one chunk for each
    /// use, on 256, a new chunk where it has no room; the list's chunks go
    /// when it is reset (its holds dropped). A record of no list takes a
    /// buffer of its own each time.
    #[test]
    fn a_lists_builds_share_its_chunks() {
        let Some(card) = Card::new() else { return };
        let rec = Keyed(TestRec::new(&card, Vec::new()), 0x4000_0001);
        let (a, at_a) = take_in(&rec, &card.device, Use::Inputs, 1000, true).expect("a chunk");
        let (b, at_b) = take_in(&rec, &card.device, Use::Inputs, 300, true).expect("the same chunk");
        assert!(Arc::ptr_eq(&a, &b), "one chunk for the list's inputs");
        assert_eq!((at_a, at_b), (0, 1024), "ranges on 256 one after the other");
        assert!(a.bytes() >= CHUNK_LEAST);
        let (s, at_s) = take_in(&rec, &card.device, Use::Scratch, 256, true).expect("a scratch chunk");
        assert!(!Arc::ptr_eq(&a, &s) && at_s == 0, "scratch in a chunk of its own");
        let (c, at_c) = take_in(&rec, &card.device, Use::Inputs, CHUNK_LEAST, true).expect("a new chunk");
        assert!(!Arc::ptr_eq(&a, &c) && at_c == 0, "no room left: a new chunk");
        // The list reset: its holds go, and its chunks with them.
        let key = rec.1;
        let held = |key: usize| LISTS.lock().unwrap().as_ref().is_some_and(|m| m.keys().any(|k| k.0 == key));
        assert!(held(key));
        rec.0.held.borrow_mut().clear();
        assert!(!held(key), "the list's chunks are let go at its reset");
        // Off, or no list: a buffer each.
        let plain = TestRec::new(&card, Vec::new());
        let (x, at_x) = take_in(&plain, &card.device, Use::Inputs, 1000, true).expect("a buffer");
        let (y, _) = take_in(&rec, &card.device, Use::Inputs, 1000, false).expect("a buffer");
        assert!(at_x == 0 && !Arc::ptr_eq(&x, &y));
    }
}
