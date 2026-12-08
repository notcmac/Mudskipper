//! Descriptor heaps and the records in them (spec:
//! `docs/amd-engine/abi-device.md` section 4, `spec-descriptors.md`).
//!
//! Handles are plain addresses (`start + index * stride`), the same for the
//! CPU and the GPU. The title never writes hardware descriptors: every
//! record in a heap was written by a device `Create*` call, and the title
//! then copies records about as raw bytes (its frame allocator builds the
//! draws' tables one 32-byte record at a time). So a record must describe
//! its view whole within its slot and survive byte copies.
//!
//! The record format is this engine's own ([`Record`], 32 bytes; samplers
//! 16): a tag, then either the view named whole (a constant buffer's address
//! and size, a placed view's address and interned shape) or an entry of the
//! view table with its generation, which goes stale when the resource is
//! released. Unlike the old engine's 12-byte records, the whole slot is
//! written, so a slot's bytes are its identity: the host mirror
//! (`host.rs`) keys what it made by them and compares bytes to see what
//! changed.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError, RwLock};

use crate::object::{self, DESCRIPTOR_HEAP, E_INVALIDARG, E_OUTOFMEMORY, HRESULT, Iid, Object, Table, This, guid};

pub(crate) mod sampler;

const HEAP_IID: Iid = guid(0x8efb471d, 0x616c, 0x4f49, [0x90, 0xf7, 0x12, 0x7b, 0xb7, 0x63, 0xfa, 0x51]);

fn iids() -> [Iid; 4] {
    let p = crate::ids::PAGEABLE_IIDS;
    [HEAP_IID, p[0], p[1], p[2]]
}

pub(crate) const VIEWS: u32 = 0;
pub(crate) const SAMPLERS: u32 = 1;
pub(crate) const RTVS: u32 = 2;
pub(crate) const DSVS: u32 = 3;
/// The console's samplers whose border colours come from a short table:
/// kept as a plain sampler heap.
const UNBOUNDED_SAMPLERS: u32 = 4;
const SHADER_VISIBLE: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HeapDesc {
    pub(crate) kind: u32,
    pub(crate) count: u32,
    pub(crate) flags: u32,
    pub(crate) nodes: u32,
}

/// What newer titles pass after the description: memory of their own for
/// the descriptors, or a null address to have the heap allocate.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct Placement {
    address: u64,
    size: u64,
}

/// The stride of a heap of `kind`: 32 and 16 are the sizes of RDNA 2's
/// image and sampler descriptors (the title copies whole ones with 32-byte
/// stores); 128 for targets leaves room for whatever a title assumes.
pub(crate) fn increment(kind: u32) -> Option<u32> {
    match kind {
        VIEWS => Some(32),
        SAMPLERS | UNBOUNDED_SAMPLERS => Some(16),
        RTVS | DSVS => Some(128),
        _ => None,
    }
}

/// Device 0x78.
pub(crate) extern "system" fn increment_size(_: This, kind: u32) -> u32 {
    increment(kind).unwrap_or(0)
}

#[repr(C)]
pub(crate) struct Heap {
    object: Object,
    pub(crate) desc: HeapDesc,
    pub(crate) start: u64,
    /// The heap's own memory (none when the title placed it).
    own: Option<Vec<Block>>,
}

impl Heap {
    pub(crate) fn of<'a>(this: This) -> &'a Heap {
        // SAFETY: the title passes one of our heaps.
        unsafe { &*this.cast::<Heap>() }
    }

    pub(crate) fn stride(&self) -> u64 {
        u64::from(increment(self.desc.kind).unwrap_or(32))
    }

    pub(crate) fn visible(&self) -> bool {
        self.desc.flags & SHADER_VISIBLE != 0 && matches!(self.desc.kind, VIEWS | SAMPLERS)
    }

    /// The slot index of `handle`, if it is one of this heap's.
    pub(crate) fn index(&self, handle: u64) -> Option<u32> {
        let off = handle.checked_sub(self.start)?;
        (off % self.stride() == 0 && off / self.stride() < u64::from(self.desc.count)).then(|| (off / self.stride()) as u32)
    }
}

/// 64 bytes, 64-aligned: a heap's own memory is made of them.
#[repr(C, align(64))]
#[derive(Clone, Copy)]
struct Block([u8; 64]);

/// Every shader-visible heap: start to (end, heap).
static VISIBLE: RwLock<std::collections::BTreeMap<u64, (u64, usize)>> = RwLock::new(std::collections::BTreeMap::new());

/// The shader-visible heap holding `handle`.
pub(crate) fn visible_at(handle: u64) -> Option<This> {
    let map = VISIBLE.read().unwrap_or_else(PoisonError::into_inner);
    let (_, &(end, heap)) = map.range(..=handle).next_back()?;
    (handle < end).then_some(heap as This)
}

/// Device 0x70.
pub(crate) extern "system" fn create_heap(_: This, desc_ptr: *const HeapDesc, iid: *const Iid, out: *mut This) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(&(mut desc)) = (unsafe { desc_ptr.as_ref() }) else {
        return E_INVALIDARG;
    };
    if desc.kind == UNBOUNDED_SAMPLERS {
        desc.kind = SAMPLERS;
    }
    let Some(size) = increment(desc.kind).map(|i| u64::from(i) * u64::from(desc.count.max(1))) else {
        return E_INVALIDARG;
    };
    // SAFETY: read only as a hint: a title that passes the plain
    // description has its own stack or data after it.
    let placement = unsafe { desc_ptr.add(1).cast::<Placement>().read_unaligned() };
    // A placement is told by its size matching the count: the plain and
    // extended descriptions share the method.
    let placed = placement.address != 0 && placement.size == size;
    let (start, own) = if placed {
        if placement.address.checked_add(size).is_none() {
            return E_INVALIDARG;
        }
        (placement.address, None)
    } else {
        let mut own = Vec::new();
        let blocks = size.div_ceil(64) as usize;
        if own.try_reserve_exact(blocks).is_err() {
            return E_OUTOFMEMORY;
        }
        own.resize(blocks, Block([0; 64]));
        (own.as_ptr() as u64, Some(own))
    };
    tracing::debug!(?desc, placed, start = format_args!("{start:#x}"), "descriptor heap");
    let heap = Box::new(Heap { object: Object::new(&FUNCTIONS), desc, start, own });
    if heap.visible() {
        let at = std::ptr::from_ref::<Heap>(&heap) as usize;
        VISIBLE.write().unwrap_or_else(PoisonError::into_inner).insert(start, (start + size, at));
    }
    object::hand_out(DESCRIPTOR_HEAP, heap, iid, &iids(), out)
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(DESCRIPTOR_HEAP, iid, object::is(iid, &iids()).then_some(this), out)
}

extern "system" fn release(this: This) -> u32 {
    if object::refs(this) == 1 {
        let heap = Heap::of(this);
        let mut map = VISIBLE.write().unwrap_or_else(PoisonError::into_inner);
        if map.get(&heap.start).is_some_and(|&(_, at)| at == this as usize) {
            map.remove(&heap.start);
        }
        drop(map);
        #[cfg(windows)]
        host::heap_gone(this);
        let _ = &heap.own;
    }
    object::release_boxed::<Heap>(this)
}

extern "system" fn get_desc(this: This, out: *mut HeapDesc) {
    if !out.is_null() {
        // SAFETY: checked non-null; the title passes room for a description.
        unsafe { out.write(Heap::of(this).desc) };
    }
}

/// The same address for the CPU and the GPU start.
extern "system" fn start(this: This) -> u64 {
    Heap::of(this).start
}

/// IUnknown 3, object 4, device child 1, heap 3.
static FUNCTIONS: Table<24> = Table({
    let mut f = object::d3d12_object(object::missing_table::<DESCRIPTOR_HEAP, 24>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = object::parent_device as *const ();
    f[8] = get_desc as *const ();
    f[9] = start as *const ();
    f[10] = start as *const ();
    f
});

// ---------------------------------------------------------------- records

const fn tag(b: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*b)
}
pub(crate) const VIEW_TAG: u32 = tag(b"aVIE");
pub(crate) const SAMPLER_TAG: u32 = tag(b"aSMP");
pub(crate) const RTV_TAG: u32 = tag(b"aRTV");
pub(crate) const DSV_TAG: u32 = tag(b"aDSV");

/// A view slot's 32 bytes as this engine writes them.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Record {
    pub(crate) tag: u32,
    pub(crate) kind: u32,
    pub(crate) a: u64,
    pub(crate) b: u64,
    pub(crate) c: u64,
}
const _: () = assert!(size_of::<Record>() == 32);

/// Record kinds.
pub(crate) const CONSTANT: u32 = 1;
pub(crate) const ENTRY: u32 = 2;
pub(crate) const PLACED: u32 = 3;

/// What a view record names.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Named {
    /// A constant buffer: address and size.
    Constant { address: u64, size: u32 },
    /// A view of a resource object.
    Entry(View),
    /// A view of title-placed memory: whether unordered, the shape, the
    /// address.
    Placed { unordered: bool, shape: Shape, address: u64 },
}

/// A view of a resource object, as the title described it (null resource:
/// a null view of that description).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct View {
    pub(crate) unordered: bool,
    pub(crate) resource: usize,
    pub(crate) counter: usize,
    /// Whether the title passed a description (else: the default view).
    pub(crate) described: bool,
    pub(crate) desc: [u32; 10],
}

/// A placed view's description without its address: the resource's 14
/// words and the view's first 10, with words that mean nothing blanked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Shape {
    pub(crate) resource: [u32; 14],
    pub(crate) view: [u32; 10],
}

impl Record {
    pub(crate) fn read(handle: u64) -> Record {
        // SAFETY: the handle is a slot the title passes or a heap's slot.
        unsafe { (handle as *const Record).read_unaligned() }
    }

    fn write(self, handle: u64) {
        // SAFETY: the handle is a view slot the title owns (32 bytes).
        unsafe { (handle as *mut Record).write_unaligned(self) }
    }

    /// What the record names: `None` for no view (another tag, the
    /// allocator's other data) and for a stale entry.
    pub(crate) fn named(&self) -> Option<Named> {
        if self.tag != VIEW_TAG {
            return None;
        }
        match self.kind {
            CONSTANT => Some(Named::Constant { address: self.a, size: self.b as u32 }),
            ENTRY => entry(self.a as u32, self.b as u32).map(Named::Entry),
            PLACED => {
                let shape = shape(self.b as u32)?;
                Some(Named::Placed { unordered: self.c != 0, shape, address: self.a })
            }
            _ => None,
        }
    }
}

/// A sampler slot's 16 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct SamplerRecord {
    pub(crate) tag: u32,
    pub(crate) id: u32,
    pub(crate) check: u64,
}
const _: () = assert!(size_of::<SamplerRecord>() == 16);

impl SamplerRecord {
    pub(crate) fn read(handle: u64) -> SamplerRecord {
        // SAFETY: as `Record::read`.
        unsafe { (handle as *const SamplerRecord).read_unaligned() }
    }

    /// The sampler the record names.
    pub(crate) fn named(&self) -> Option<sampler::Host> {
        (self.tag == SAMPLER_TAG && self.check == u64::from(!self.id)).then(|| sampler::get(self.id)).flatten()
    }
}

/// A target or depth view record (in a 128-byte slot).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct TargetRecord {
    pub(crate) tag: u32,
    pub(crate) described: u32,
    pub(crate) resource: usize,
    pub(crate) desc: [u32; 6],
}
const _: () = assert!(size_of::<TargetRecord>() <= 128);

// ------------------------------------------------------------ view table

/// Views of resource objects, interned: the same view written again (the
/// title writes a texture's views at creation and copies them about) is
/// the same entry. An entry goes stale when its resource is released.
#[derive(Default)]
struct Views {
    entries: Vec<(Option<View>, u32)>,
    by_view: HashMap<View, u32>,
    by_resource: HashMap<usize, Vec<u32>>,
    free: Vec<u32>,
}

static VIEWS_TABLE: Mutex<Option<Views>> = Mutex::new(None);

fn intern(view: View) -> (u32, u32) {
    let mut guard = VIEWS_TABLE.lock().unwrap_or_else(PoisonError::into_inner);
    let v = guard.get_or_insert_with(Views::default);
    if let Some(&i) = v.by_view.get(&view) {
        return (i, v.entries[i as usize].1);
    }
    let i = match v.free.pop() {
        Some(i) => {
            let e = &mut v.entries[i as usize];
            e.0 = Some(view);
            i
        }
        None => {
            v.entries.push((Some(view), 1));
            (v.entries.len() - 1) as u32
        }
    };
    v.by_view.insert(view, i);
    for r in [view.resource, view.counter] {
        if r != 0 {
            v.by_resource.entry(r).or_default().push(i);
        }
    }
    (i, v.entries[i as usize].1)
}

fn entry(i: u32, generation: u32) -> Option<View> {
    let guard = VIEWS_TABLE.lock().unwrap_or_else(PoisonError::into_inner);
    let (view, g) = guard.as_ref()?.entries.get(i as usize)?;
    (*g == generation).then_some(*view).flatten()
}

/// The title released `resource`: every view of it goes stale.
pub(crate) fn forget(resource: usize) {
    let mut guard = VIEWS_TABLE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(v) = guard.as_mut() else { return };
    let Some(list) = v.by_resource.remove(&resource) else { return };
    for i in list {
        let e = &mut v.entries[i as usize];
        if let Some(view) = e.0.take() {
            v.by_view.remove(&view);
            let other = if view.resource == resource { view.counter } else { view.resource };
            if let Some(l) = v.by_resource.get_mut(&other) {
                l.retain(|&j| j != i);
            }
            e.1 = e.1.wrapping_add(1).max(1);
            v.free.push(i);
        }
    }
}

/// Views in the table, for the memory line.
pub(crate) fn views_kept() -> usize {
    let guard = VIEWS_TABLE.lock().unwrap_or_else(PoisonError::into_inner);
    guard.as_ref().map_or(0, |v| v.by_view.len())
}

/// Placed shapes, interned (few: the title's descriptions differ in few
/// meaningful words once filler is blanked).
static SHAPES: Mutex<Option<(Vec<Shape>, HashMap<Shape, u32>)>> = Mutex::new(None);

fn intern_shape(s: Shape) -> u32 {
    let mut guard = SHAPES.lock().unwrap_or_else(PoisonError::into_inner);
    let (list, by) = guard.get_or_insert_with(Default::default);
    *by.entry(s).or_insert_with(|| {
        list.push(s);
        (list.len() - 1) as u32
    })
}

fn shape(i: u32) -> Option<Shape> {
    let guard = SHAPES.lock().unwrap_or_else(PoisonError::into_inner);
    guard.as_ref()?.0.get(i as usize).copied()
}

/// The placed view without the words that mean nothing: the filler of both
/// descriptions and the union words its dimension does not have. The title
/// builds the descriptions on its stack; keyed with the filler, the old
/// engine had 1.6 million shapes after 3.5 minutes.
// Lists of kept word ranges, some of one range.
#[allow(clippy::single_range_in_vec_init)]
pub(crate) fn meaningful(unordered: bool, resource: &[u32; 14], desc: &[u32; 16]) -> Shape {
    let mut resource = *resource;
    (resource[1], resource[13]) = (0, 0);
    let kept: &[std::ops::Range<usize>] = match (unordered, desc[1]) {
        (false, 1) => &[0..3, 4..9],
        (false, 2 | 8 | 9) => &[0..3, 4..7],
        (false, 4) => &[0..3, 4..8],
        (false, 3 | 10) => &[0..3, 4..9],
        (false, 5) => &[0..3, 4..10],
        (false, 6) => &[0..3],
        (false, 7) => &[0..3, 4..6],
        (true, 1) => &[0..9],
        (true, 2) => &[0..3],
        (true, 3 | 8) => &[0..5],
        (true, 4) => &[0..4],
        (true, 5) => &[0..6],
        _ => &[0..10],
    };
    let mut view = [0u32; 10];
    for (k, w) in view.iter_mut().enumerate() {
        if kept.iter().any(|r| r.contains(&k)) {
            *w = desc[k];
        }
    }
    Shape { resource, view }
}

// ------------------------------------------------------------ the writes

/// Writes `record` at view slot `handle` and tells the mirror.
fn put(handle: u64, record: Record) {
    if handle == 0 {
        return;
    }
    record.write(handle);
    #[cfg(windows)]
    host::written(handle, 1);
}

/// Device 0x88.
pub(crate) extern "system" fn create_cbv(_: This, desc: *const [u32; 4], handle: u64) {
    // SAFETY: the title passes a description or null.
    let Some(d) = (unsafe { desc.as_ref() }) else { return };
    let address = u64::from(d[0]) | u64::from(d[1]) << 32;
    put(handle, Record { tag: VIEW_TAG, kind: CONSTANT, a: address, b: u64::from(d[2]), c: 0 });
}

fn view_record(view: View) -> Record {
    let (i, generation) = intern(view);
    Record { tag: VIEW_TAG, kind: ENTRY, a: u64::from(i), b: u64::from(generation), c: 0 }
}

/// Device 0x90.
pub(crate) extern "system" fn create_srv(_: This, resource: This, desc: *const [u32; 10], handle: u64) {
    // SAFETY: the title passes a description or null.
    let d = unsafe { desc.as_ref() };
    let view = View { unordered: false, resource: resource as usize, counter: 0, described: d.is_some(), desc: d.copied().unwrap_or_default() };
    put(handle, view_record(view));
}

/// Device 0x98.
pub(crate) extern "system" fn create_uav(_: This, resource: This, counter: This, desc: *const [u32; 10], handle: u64) {
    // SAFETY: the title passes a description or null.
    let d = unsafe { desc.as_ref() };
    let view = View { unordered: true, resource: resource as usize, counter: counter as usize, described: d.is_some(), desc: d.copied().unwrap_or_default() };
    put(handle, view_record(view));
}

fn placed(unordered: bool, resource: *const [u32; 14], desc: *const [u32; 16], handle: u64) {
    // SAFETY: the title passes both descriptions or null.
    let (Some(r), Some(d)) = (unsafe { resource.as_ref() }, unsafe { desc.as_ref() }) else {
        return;
    };
    let address = u64::from(d[10]) | u64::from(d[11]) << 32;
    let shape = intern_shape(meaningful(unordered, r, d));
    put(handle, Record { tag: VIEW_TAG, kind: PLACED, a: address, b: u64::from(shape), c: u64::from(unordered) });
}

/// Device 0x230: a shader view of title-placed memory.
pub(crate) extern "system" fn create_placed_srv(_: This, resource: *const [u32; 14], desc: *const [u32; 16], handle: u64) {
    placed(false, resource, desc, handle);
}

/// Device 0x238: an unordered view of title-placed memory.
pub(crate) extern "system" fn create_placed_uav(_: This, resource: *const [u32; 14], desc: *const [u32; 16], handle: u64) {
    placed(true, resource, desc, handle);
}

fn target_view(resource: This, desc: *const [u32; 6], handle: u64, depth: bool) {
    if handle == 0 {
        return;
    }
    // SAFETY: the title passes a description or null.
    let d = unsafe { desc.as_ref() };
    let record = TargetRecord {
        tag: if depth { DSV_TAG } else { RTV_TAG },
        described: u32::from(d.is_some()),
        resource: resource as usize,
        desc: d.copied().unwrap_or_default(),
    };
    // SAFETY: a 128-byte target slot the title owns.
    unsafe { (handle as *mut TargetRecord).write_unaligned(record) };
}

/// Device 0xa0.
pub(crate) extern "system" fn create_rtv(_: This, resource: This, desc: *const [u32; 6], handle: u64) {
    target_view(resource, desc, handle, false);
}

/// Device 0xa8.
pub(crate) extern "system" fn create_dsv(_: This, resource: This, desc: *const [u32; 6], handle: u64) {
    target_view(resource, desc, handle, true);
}

fn put_sampler(handle: u64, host: sampler::Host) {
    if handle == 0 {
        return;
    }
    let id = sampler::intern(host);
    let record = SamplerRecord { tag: SAMPLER_TAG, id, check: u64::from(!id) };
    // SAFETY: a 16-byte sampler slot the title owns.
    unsafe { (handle as *mut SamplerRecord).write_unaligned(record) };
    #[cfg(windows)]
    host::written(handle, 1);
}

/// Device 0xb0.
pub(crate) extern "system" fn create_sampler(_: This, desc: *const [u32; 13], handle: u64) {
    // SAFETY: the title passes a description or null.
    if let Some(d) = unsafe { desc.as_ref() } {
        put_sampler(handle, sampler::pc(d));
    }
}

/// Device 0x1e8: the console's sampler description.
pub(crate) extern "system" fn create_sampler_x(_: This, desc: *const [u32; 27], handle: u64) {
    // SAFETY: the title passes a description or null.
    if let Some(d) = unsafe { desc.as_ref() } {
        put_sampler(handle, sampler::console(d));
    }
}

/// Device 0xc0: `count` descriptors of `kind` from `src` to `dst`.
pub(crate) extern "system" fn copy_simple(_: This, count: u32, dst: u64, src: u64, kind: u32) {
    let Some(step) = increment(kind).map(u64::from) else { return };
    if dst == 0 || src == 0 || count == 0 {
        return;
    }
    // SAFETY: both ranges are descriptor slots the title owns (overlap
    // allowed).
    unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, (u64::from(count) * step) as usize) };
    #[cfg(windows)]
    if matches!(kind, VIEWS | SAMPLERS) {
        host::written(dst, count);
    }
}

/// Device 0xb8: ranges gathered from the sources and scattered to the
/// destinations, in order; a null size array means one per range.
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
    let Some(step) = increment(kind) else { return };
    if dst_starts.is_null() || src_starts.is_null() {
        return;
    }
    let ranges = |n: u32, starts: *const u64, sizes: *const u32| -> Vec<(u64, u32)> {
        (0..n as usize)
            // SAFETY: the title passes `n` starts and sizes (or null sizes).
            .map(|i| unsafe { (*starts.add(i), if sizes.is_null() { 1 } else { *sizes.add(i) }) })
            .collect()
    };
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

#[cfg(windows)]
pub(crate) mod blocks;
#[cfg(windows)]
pub(crate) mod host;

#[cfg(test)]
mod tests {
    use super::*;

    fn heap(kind: u32, count: u32, flags: u32) -> This {
        let mut out: This = std::ptr::null();
        let desc = [HeapDesc { kind, count, flags, nodes: 0 }, HeapDesc::default()];
        assert_eq!(create_heap(std::ptr::null(), desc.as_ptr(), &HEAP_IID, &mut out), 0);
        out
    }

    #[test]
    fn strides_are_the_consoles() {
        assert_eq!([0, 1, 2, 3, 4, 5].map(increment), [Some(32), Some(16), Some(128), Some(128), Some(16), None]);
    }

    #[test]
    fn a_heap_reports_its_kind_and_one_start() {
        let h = heap(UNBOUNDED_SAMPLERS, 8, 0);
        let mut d = HeapDesc::default();
        get_desc(h, &mut d);
        assert_eq!(d.kind, SAMPLERS);
        assert_eq!(start(h), Heap::of(h).start);
        assert_eq!(Heap::of(h).index(start(h) + 16 * 3), Some(3));
        assert_eq!(Heap::of(h).index(start(h) + 8), None);
        release(h);
    }

    #[test]
    fn records_survive_byte_copies_and_go_stale() {
        let h = heap(VIEWS, 4, 0);
        let s = start(h);
        let resource = 0xdead_0000usize as This;
        create_srv(std::ptr::null(), resource, std::ptr::null(), s);
        create_cbv(std::ptr::null(), &[0x1000, 0x7, 256, 0], s + 32);
        copy_simple(std::ptr::null(), 2, s + 64, s, VIEWS);
        let Some(Named::Entry(v)) = Record::read(s + 64).named() else { panic!("not a view") };
        assert_eq!(v.resource, resource as usize);
        assert!(!v.described);
        assert_eq!(Record::read(s + 96).named(), Some(Named::Constant { address: 0x7_0000_1000, size: 256 }));
        // The same view written again is the same record.
        create_srv(std::ptr::null(), resource, std::ptr::null(), s + 32);
        assert_eq!(Record::read(s + 32), Record::read(s));
        forget(resource as usize);
        assert_eq!(Record::read(s + 64).named(), None);
        release(h);
    }

    #[test]
    fn placed_shapes_ignore_filler() {
        let mut r = [0u32; 14];
        r[0] = 3;
        let mut d = [0u32; 16];
        (d[0], d[1], d[4], d[10]) = (71, 4, 10, 0x5000);
        let a = meaningful(false, &r, &d);
        (r[1], r[13], d[3], d[9], d[12]) = (77, 88, 99, 5, 6);
        assert_eq!(meaningful(false, &r, &d), a);
    }

    #[test]
    fn ranged_copies_scatter_in_order() {
        let h = heap(VIEWS, 8, 0);
        let s = start(h);
        for i in 0..3 {
            create_cbv(std::ptr::null(), &[0x100 * (i + 1), 0, 256, 0], s + u64::from(i) * 32);
        }
        let src = [s];
        let src_n = [3u32];
        let dst = [s + 5 * 32, s + 3 * 32];
        let dst_n = [1u32, 2];
        copy(std::ptr::null(), 2, dst.as_ptr(), dst_n.as_ptr(), 1, src.as_ptr(), src_n.as_ptr(), VIEWS);
        let address = |slot: u64| match Record::read(s + slot * 32).named() {
            Some(Named::Constant { address, .. }) => address,
            _ => 0,
        };
        assert_eq!([address(5), address(3), address(4)], [0x100, 0x200, 0x300]);
        release(h);
    }
}
