//! Command lists and allocators (spec: `docs/amd-engine/abi-list.md`).
//!
//! The title's list is the console's layout: the header, the list type at
//! +0x10, the put pointer and its limits at +0x18..+0x3F kept at zero (so
//! every command reaches the table instead of being written inline), 0x960
//! bytes the title may write, then our fields.
//!
//! Every call appends one command to the list's **tape** and copies what the
//! title passed by pointer (it is only valid during the call). Nothing reaches
//! the card here: at submission the tape is cut at its memory waits and
//! bottom-of-pipe writes into timeline entries, and workers turn the pieces
//! into host lists (`translate`).
#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(clippy::too_many_arguments)]

use std::ops::Range;
use std::sync::Arc;

use crate::object::{self, E_INVALIDARG, HRESULT, Iid, Object, S_OK, Table, This, guid};

/// The list interfaces up to the console's List6 (the title asks for List6),
/// then the device child's.
const LIST_IIDS: [Iid; 10] = [
    guid(0x7116d91c, 0xe7e4, 0x47ce, [0xb8, 0xc6, 0xec, 0x81, 0x68, 0xf4, 0x37, 0xe5]),
    guid(0x5b160d0f, 0xac1b, 0x4185, [0x8b, 0xa8, 0xb3, 0xae, 0x42, 0xa5, 0xa4, 0x55]),
    guid(0x553103fb, 0x1fe7, 0x4557, [0xbb, 0x38, 0x94, 0x6d, 0x7d, 0x0e, 0x7c, 0xa7]),
    guid(0x38c3e585, 0xff17, 0x412c, [0x91, 0x50, 0x4f, 0xc6, 0xf9, 0xd7, 0x2a, 0x28]),
    guid(0x6fda83a7, 0xb84c, 0x4e38, [0x9a, 0xc8, 0xc7, 0xbd, 0x22, 0x01, 0x6b, 0x3d]),
    guid(0x8754318e, 0xd3a9, 0x4541, [0x98, 0xcf, 0x64, 0x5b, 0x50, 0xdc, 0x48, 0x74]),
    guid(0x55050859, 0x4024, 0x474c, [0x98, 0xcf, 0x64, 0x5b, 0x51, 0xdc, 0x48, 0x74]),
    guid(0xc3827890, 0x4024, 0x474c, [0x98, 0xcf, 0x64, 0x5b, 0x51, 0xdc, 0x48, 0x74]),
    crate::ids::PAGEABLE_IIDS[1],
    crate::ids::PAGEABLE_IIDS[2],
];

const ALLOCATOR_IID: Iid = guid(0x6102dee4, 0xaf59, 0x4b09, [0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0, 0x9b, 0x24]);

// ---------------------------------------------------------------- the tape

/// A copied RTV or DSV record (the slot's first bytes, read at the call:
/// the title writes slots again right after).
pub(crate) type ViewRecord = [u64; 8];

/// One recorded command. Variable data lives in the tape's `words`.
#[derive(Clone, Debug)]
pub(crate) enum Cmd {
    /// The state a (re)set list starts from.
    Begin { pipeline: usize },
    Draw { vertices: u32, instances: u32, first_vertex: u32, first_instance: u32 },
    DrawIndexed { indices: u32, instances: u32, first_index: u32, base_vertex: i32, first_instance: u32 },
    /// `threads`: x, y, z count threads, not groups (DispatchX flag 0x20).
    Dispatch { x: u32, y: u32, z: u32, threads: bool },
    /// The console numbers mesh groups in x only (y and z kept as given).
    DispatchMesh { x: u32, #[allow(dead_code)] y: u32, #[allow(dead_code)] z: u32 },
    CopyBuffer { dst: usize, dst_offset: u64, src: usize, src_offset: u64, bytes: u64 },
    /// Words: destination location (12), x, y, z, source location (12), box (6, or none).
    CopyTexture { at: Range<u32>, boxed: bool },
    CopyResource { dst: usize, src: usize },
    Resolve { dst: usize, dst_sub: u32, src: usize, src_sub: u32, format: u32 },
    CopyMemory { dst: u64, src: u64, bytes: u64 },
    Topology(u32),
    /// Words: 6 floats per viewport.
    Viewports(Range<u32>),
    /// Words: 4 per rectangle.
    Scissors(Range<u32>),
    BlendFactor([f32; 4]),
    StencilRef(u32),
    DepthBounds(f32, f32),
    Pipeline(usize),
    /// Words: the 32-byte barriers as the title passed them. The engine
    /// keeps its own texture states: every title barrier is a point where
    /// all go back to rest (the words are kept for the tape's tests).
    Barriers(#[allow(dead_code)] Range<u32>),
    /// Words: groups flattened (kind, count, then the barriers' words).
    BarrierGroups(#[allow(dead_code)] Range<u32>),
    /// A pipeline sync (top or bottom of the pipe).
    #[allow(dead_code)]
    Sync { flags: u32, control: u32 },
    /// Not carried out yet (logged once).
    #[allow(dead_code)]
    ResolveQueries { heap: usize, kind: u32, first: u32, count: u32, dst: usize, offset: u64 },
    /// Words: the heap pointers, two words each.
    Heaps(Range<u32>),
    Table { compute: bool, index: u32, handle: u64 },
    /// Words: the values.
    Constants { compute: bool, index: u32, offset: u32, values: Range<u32> },
    /// 0 constants, 1 shader resource, 2 unordered access (the slots share a function).
    RootView { compute: bool, index: u32, address: u64 },
    IndexBuffer { address: u64, size: u32, format: u32 },
    /// Words: 4 per view (address lo, hi, size, stride); empty: clear the slots.
    VertexBuffers { start: u32, count: u32, views: Range<u32> },
    /// Records copied at the call; `depth` the last if present.
    Targets { colors: u32, records: Range<u32>, depth: bool },
    /// Words: the record, then 4 per rectangle.
    ClearDepth { record: Range<u32>, flags: u32, depth: f32, stencil: u8, rects: Range<u32> },
    ClearTarget { record: Range<u32>, color: [f32; 4], rects: Range<u32> },
    Indirect { signature: usize, max: u32, args: usize, args_offset: u64, count: usize, count_offset: u64 },
    /// A cut: the work before it must have run first.
    Write(crate::timeline::MemoryWrite),
    /// A cut: the work after it waits for the value.
    Wait(crate::timeline::MemoryWait),
}

/// What a list recorded between Reset and Close, and the memory the title
/// was given for it (`AllocateFromCommandAllocatorX`), which lives as long
/// as the tape.
#[derive(Default)]
pub(crate) struct Tape {
    pub(crate) cmds: Vec<Cmd>,
    pub(crate) words: Vec<u32>,
    uploads: Vec<Box<[u128]>>,
    /// Commands that are draws or dispatches (for the frame log).
    pub(crate) work: u32,
}

impl Tape {
    fn put(&mut self, words: &[u32]) -> Range<u32> {
        let start = self.words.len() as u32;
        self.words.extend_from_slice(words);
        start..self.words.len() as u32
    }

    /// `count` items of `size` bytes from the title's memory, as words.
    fn copy<T>(&mut self, data: *const T, count: usize) -> Range<u32> {
        let start = self.words.len() as u32;
        if !data.is_null() && count > 0 {
            let bytes = count * size_of::<T>();
            debug_assert!(bytes.is_multiple_of(4));
            // SAFETY: the title passes `count` items at `data`, valid for the call.
            let words = unsafe { std::slice::from_raw_parts(data.cast::<u32>(), bytes / 4) };
            self.words.extend(words.iter().map(|w| {
                // SAFETY: title data may be unaligned.
                unsafe { std::ptr::read_unaligned(w) }
            }));
        }
        start..self.words.len() as u32
    }

    pub(crate) fn words(&self, r: &Range<u32>) -> &[u32] {
        &self.words[r.start as usize..r.end as usize]
    }

    fn clear(&mut self) {
        self.cmds.clear();
        self.words.clear();
        self.uploads.clear();
        self.work = 0;
    }

    /// The pieces between cuts and the cuts themselves, in order.
    pub(crate) fn pieces(&self) -> Vec<Piece> {
        let mut out = Vec::new();
        let mut start = 0;
        for (i, cmd) in self.cmds.iter().enumerate() {
            let cut = match cmd {
                Cmd::Write(w) => Piece::Write(*w),
                Cmd::Wait(w) => Piece::Wait(*w),
                _ => continue,
            };
            if i > start {
                out.push(Piece::Work(start..i));
            }
            out.push(cut);
            start = i + 1;
        }
        if self.cmds.len() > start || out.is_empty() {
            out.push(Piece::Work(start..self.cmds.len()));
        }
        out
    }
}

/// A part of a tape at submission.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Piece {
    Work(Range<usize>),
    Write(crate::timeline::MemoryWrite),
    Wait(crate::timeline::MemoryWait),
}

impl PartialEq for crate::timeline::MemoryWrite {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl PartialEq for crate::timeline::MemoryWait {
    fn eq(&self, other: &Self) -> bool {
        (self.address, self.compare, self.reference, self.mask, self.wide)
            == (other.address, other.compare, other.reference, other.mask, other.wide)
    }
}

// ---------------------------------------------------------------- objects

#[repr(C)]
struct Allocator {
    object: Object,
    kind: u32,
}

#[repr(C)]
pub(crate) struct List {
    object: Object,
    /// +0x10: the list type (0 direct, 1 bundle, 2 compute, 3 copy).
    kind: u32,
    _pad: u32,
    /// +0x18: put pointer, plain, draw, API and unbiased API limits: zero.
    put: [u64; 5],
    reserved: [u32; 64],
    graphics_root_headers: [u32; 128],
    compute_root_headers: [u32; 128],
    pipeline_shadow: [u32; 8],
    /// Newer titles write past 0x560 (their state flush copies a pipeline's
    /// 32 bytes to +0x544..+0x564); its size is unknown.
    newer: [u32; 256],
    // ---- ours, from 0x960
    tape: Arc<Tape>,
    closed: bool,
    /// The pipeline bound at creation or reset.
    initial: usize,
}
const _: () = assert!(std::mem::offset_of!(List, kind) == 0x10);
const _: () = assert!(std::mem::offset_of!(List, put) == 0x18);
const _: () = assert!(std::mem::offset_of!(List, pipeline_shadow) + 32 == 0x560);
const _: () = assert!(std::mem::offset_of!(List, tape) == 0x960);

impl List {
    fn of<'a>(this: This) -> &'a mut List {
        // SAFETY: the title passes one of our lists, from one thread at a time.
        unsafe { &mut *this.cast_mut().cast::<List>() }
    }

    /// The tape to append to (a new one if the old went to a queue).
    fn tape(&mut self) -> &mut Tape {
        if Arc::get_mut(&mut self.tape).is_none() {
            self.tape = Arc::new(Tape::default());
        }
        Arc::get_mut(&mut self.tape).expect("just made unique")
    }

    fn rec(&mut self, cmd: Cmd) {
        if self.closed {
            return;
        }
        self.tape().cmds.push(cmd);
    }

    fn begin(&mut self, pipeline: usize) {
        self.closed = false;
        self.initial = pipeline;
        let tape = self.tape();
        tape.clear();
        tape.cmds.push(Cmd::Begin { pipeline });
    }
}

/// The tape of a closed list, for a queue (the list may be reset at once).
pub(crate) fn sealed(list: This) -> Option<Arc<Tape>> {
    if list.is_null() {
        return None;
    }
    let l = List::of(list);
    if !l.closed {
        tracing::warn!("a list was submitted open");
    }
    Some(l.tape.clone())
}

pub(crate) fn kind(list: This) -> u32 {
    List::of(list).kind
}

// ---------------------------------------------------------------- creation

/// Device 0x48: `(this, kind, iid, out)`.
pub(crate) extern "system" fn create_allocator(_: This, kind: u32, iid: *const Iid, out: *mut This) -> HRESULT {
    let allocator = Box::new(Allocator { object: Object::new(&ALLOCATOR_FUNCTIONS), kind });
    let p = crate::ids::PAGEABLE_IIDS;
    object::hand_out(object::ALLOCATOR, allocator, iid, &[ALLOCATOR_IID, p[0], p[1], p[2]], out)
}

/// Device 0x60: `(this, nodes, kind, allocator, pipeline, iid, out)`.
pub(crate) extern "system" fn create_list(
    _: This,
    _nodes: u32,
    kind: u32,
    allocator: This,
    pipeline: This,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    new_list(kind, allocator, pipeline, iid, out)
}

/// The console's list description: kind, flags, nodes, barrier batch size.
#[repr(C)]
pub(crate) struct ListDesc {
    kind: u32,
    flags: u32,
    nodes: u32,
    barrier_batch: u32,
}

/// Device 0x248: `(this, desc, allocator, pipeline, iid, out)`.
pub(crate) extern "system" fn create_list_x(
    _: This,
    desc: *const ListDesc,
    allocator: This,
    pipeline: This,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes its description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    new_list(desc.kind, allocator, pipeline, iid, out)
}

/// Lists start open, as in D3D12, with `pipeline` bound as after a reset.
fn new_list(kind: u32, allocator: This, pipeline: This, iid: *const Iid, out: *mut This) -> HRESULT {
    if allocator.is_null() {
        return E_INVALIDARG;
    }
    let table: &'static Table<160> = if crate::device::newer() { &NEWER_FUNCTIONS } else { &FUNCTIONS };
    let mut list = Box::new(List {
        object: Object::new(table),
        kind,
        _pad: 0,
        put: [0; 5],
        reserved: [0; 64],
        graphics_root_headers: [0; 128],
        compute_root_headers: [0; 128],
        pipeline_shadow: [0; 8],
        newer: [0; 256],
        tape: Arc::new(Tape::default()),
        closed: false,
        initial: 0,
    });
    list.begin(pipeline as usize);
    object::hand_out(object::LIST, list, iid, &LIST_IIDS, out)
}

// ---------------------------------------------------------------- methods

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(object::LIST, iid, object::is(iid, &LIST_IIDS).then_some(this), out)
}

extern "system" fn release(this: This) -> u32 {
    object::release_boxed::<List>(this)
}

extern "system" fn list_type(this: This) -> u32 {
    List::of(this).kind
}

extern "system" fn close(this: This) -> HRESULT {
    List::of(this).closed = true;
    S_OK
}

extern "system" fn reset(this: This, allocator: This, pipeline: This) -> HRESULT {
    if allocator.is_null() {
        return E_INVALIDARG;
    }
    List::of(this).begin(pipeline as usize);
    S_OK
}

/// The title asserts on failure; the flags only tune console command memory.
extern "system" fn reset_x(this: This, allocator: This, pipeline: This, _flags: u32) -> HRESULT {
    reset(this, allocator, pipeline)
}

extern "system" fn draw(this: This, vertices: u32, instances: u32, first_vertex: u32, first_instance: u32) {
    let l = List::of(this);
    l.rec(Cmd::Draw { vertices, instances, first_vertex, first_instance });
    l.tape().work += 1;
}

extern "system" fn draw_indexed(this: This, indices: u32, instances: u32, first_index: u32, base_vertex: i32, first_instance: u32) {
    let l = List::of(this);
    l.rec(Cmd::DrawIndexed { indices, instances, first_index, base_vertex, first_instance });
    l.tape().work += 1;
}

extern "system" fn dispatch(this: This, x: u32, y: u32, z: u32) {
    let l = List::of(this);
    l.rec(Cmd::Dispatch { x, y, z, threads: false });
    l.tape().work += 1;
}

/// DispatchX: flag 0x20 gives threads, not groups.
extern "system" fn dispatch_x(this: This, x: u32, y: u32, z: u32, flags: u32) {
    let l = List::of(this);
    l.rec(Cmd::Dispatch { x, y, z, threads: flags & 0x20 != 0 });
    l.tape().work += 1;
}

extern "system" fn dispatch_mesh(this: This, x: u32, y: u32, z: u32) {
    let l = List::of(this);
    l.rec(Cmd::DispatchMesh { x, y, z });
    l.tape().work += 1;
}

/// DispatchMeshX: `(x, flags, indirect, payload)`; an indirect one is not
/// known to be used and is counted as dropped.
extern "system" fn dispatch_mesh_x(this: This, x: u32, _flags: u64, indirect: u64, _payload: u64) {
    if indirect != 0 {
        crate::watch::faults::note(crate::watch::faults::Fault::DrawDropped);
        return;
    }
    dispatch_mesh(this, x, 1, 1);
}

extern "system" fn copy_buffer_region(this: This, dst: This, dst_offset: u64, src: This, src_offset: u64, bytes: u64) {
    List::of(this).rec(Cmd::CopyBuffer { dst: dst as usize, dst_offset, src: src as usize, src_offset, bytes });
}

/// A copy location: resource, kind (0 subresource, 1 footprint), then the
/// index or the footprint (offset, format, width, height, depth, pitch).
type CopyLocation = [u32; 12];

extern "system" fn copy_texture_region(this: This, dst: *const CopyLocation, x: u32, y: u32, z: u32, src: *const CopyLocation, boxed: *const [u32; 6]) {
    if dst.is_null() || src.is_null() {
        return;
    }
    let l = List::of(this);
    if l.closed {
        return;
    }
    let t = l.tape();
    let start = t.copy(dst, 1).start;
    t.put(&[x, y, z]);
    t.copy(src, 1);
    t.copy(boxed, 1);
    let end = t.words.len() as u32;
    l.rec(Cmd::CopyTexture { at: start..end, boxed: !boxed.is_null() });
}

extern "system" fn copy_texture_region_x(this: This, dst: *const CopyLocation, x: u32, y: u32, z: u32, src: *const CopyLocation, boxed: *const [u32; 6], _flags: u32) {
    copy_texture_region(this, dst, x, y, z, src, boxed);
}

extern "system" fn copy_resource(this: This, dst: This, src: This) {
    List::of(this).rec(Cmd::CopyResource { dst: dst as usize, src: src as usize });
}

extern "system" fn copy_resource_x(this: This, dst: This, src: This, _flags: u32) {
    copy_resource(this, dst, src);
}

extern "system" fn resolve(this: This, dst: This, dst_sub: u32, src: This, src_sub: u32, format: u32) {
    List::of(this).rec(Cmd::Resolve { dst: dst as usize, dst_sub, src: src as usize, src_sub, format });
}

extern "system" fn copy_memory(this: This, dst: u64, src: u64, bytes: u64, _flags: u32) {
    if dst == 0 || src == 0 {
        return;
    }
    List::of(this).rec(Cmd::CopyMemory { dst, src, bytes });
}

extern "system" fn topology(this: This, topology: u32) {
    List::of(this).rec(Cmd::Topology(topology));
}

extern "system" fn viewports(this: This, count: u32, views: *const [f32; 6]) {
    let l = List::of(this);
    if l.closed {
        return;
    }
    let r = l.tape().copy(views, count.min(16) as usize);
    l.rec(Cmd::Viewports(r));
}

extern "system" fn scissors(this: This, count: u32, rects: *const [i32; 4]) {
    let l = List::of(this);
    if l.closed {
        return;
    }
    let r = l.tape().copy(rects, count.min(16) as usize);
    l.rec(Cmd::Scissors(r));
}

extern "system" fn blend_factor(this: This, factor: *const [f32; 4]) {
    // SAFETY: the title passes four floats (null: all ones).
    let f = unsafe { factor.as_ref() }.copied().unwrap_or([1.0; 4]);
    List::of(this).rec(Cmd::BlendFactor(f));
}

extern "system" fn stencil_ref(this: This, value: u32) {
    List::of(this).rec(Cmd::StencilRef(value));
}

extern "system" fn depth_bounds(this: This, min: f32, max: f32) {
    List::of(this).rec(Cmd::DepthBounds(min, max));
}

extern "system" fn set_pipeline(this: This, pipeline: This) {
    List::of(this).rec(Cmd::Pipeline(pipeline as usize));
}

/// Legacy barriers: returns the console's barrier "actions" (none).
extern "system" fn barrier(this: This, count: u32, barriers: *const [u32; 8]) -> u32 {
    let l = List::of(this);
    if l.closed || count == 0 {
        return 0;
    }
    let r = l.tape().copy(barriers, count.min(4096) as usize);
    l.rec(Cmd::Barriers(r));
    0
}

/// A barrier group: kind (0 global, 1 texture, 2 buffer), count, barriers.
#[repr(C)]
struct Group {
    kind: u32,
    count: u32,
    barriers: *const u32,
}

/// Enhanced barrier groups (newer slot 146).
extern "system" fn barrier_groups(this: This, count: u32, groups: *const Group) {
    let l = List::of(this);
    if l.closed || count == 0 || groups.is_null() {
        return;
    }
    let t = l.tape();
    let start = t.words.len() as u32;
    for i in 0..count.min(256) as usize {
        // SAFETY: the title passes `count` groups.
        let g = unsafe { &*groups.add(i) };
        let words = match g.kind {
            0 => 4,
            1 => 16,
            2 => 10,
            _ => continue,
        };
        let n = g.count.min(1024);
        t.put(&[g.kind, n]);
        t.copy(g.barriers, (n * words) as usize);
    }
    let end = t.words.len() as u32;
    l.rec(Cmd::BarrierGroups(start..end));
}

extern "system" fn sync(this: This, flags: u32, control: u32, _address: u64, _size: u64) {
    List::of(this).rec(Cmd::Sync { flags, control });
}

/// Begin and end query: queries are answered, not measured.
extern "system" fn query_mark(_: This, _heap: This, _kind: u32, _index: u32) {}

extern "system" fn resolve_queries(this: This, heap: This, kind: u32, first: u32, count: u32, dst: This, offset: u64) {
    List::of(this).rec(Cmd::ResolveQueries { heap: heap as usize, kind, first, count, dst: dst as usize, offset });
}

extern "system" fn heaps(this: This, count: u32, heaps: *const This) {
    let l = List::of(this);
    if l.closed {
        return;
    }
    let r = l.tape().copy(heaps, count.min(2) as usize);
    l.rec(Cmd::Heaps(r));
}

extern "system" fn compute_table(this: This, index: u32, handle: u64) {
    List::of(this).rec(Cmd::Table { compute: true, index, handle });
}

extern "system" fn graphics_table(this: This, index: u32, handle: u64) {
    List::of(this).rec(Cmd::Table { compute: false, index, handle });
}

fn constants(this: This, compute: bool, index: u32, count: u32, values: *const u32, offset: u32) {
    let l = List::of(this);
    if l.closed {
        return;
    }
    let r = l.tape().copy(values, count.min(64) as usize);
    l.rec(Cmd::Constants { compute, index, offset, values: r });
}

extern "system" fn compute_constant(this: This, index: u32, value: u32, offset: u32) {
    constants(this, true, index, 1, &value, offset);
}

extern "system" fn graphics_constant(this: This, index: u32, value: u32, offset: u32) {
    constants(this, false, index, 1, &value, offset);
}

extern "system" fn compute_constants(this: This, index: u32, count: u32, values: *const u32, offset: u32) {
    constants(this, true, index, count, values, offset);
}

extern "system" fn graphics_constants(this: This, index: u32, count: u32, values: *const u32, offset: u32) {
    constants(this, false, index, count, values, offset);
}

extern "system" fn compute_view(this: This, index: u32, address: u64) {
    List::of(this).rec(Cmd::RootView { compute: true, index, address });
}

extern "system" fn graphics_view(this: This, index: u32, address: u64) {
    List::of(this).rec(Cmd::RootView { compute: false, index, address });
}

extern "system" fn index_buffer(this: This, view: *const [u32; 4]) {
    // SAFETY: the title passes its view (null unbinds).
    let v = unsafe { view.as_ref() }.copied().unwrap_or([0; 4]);
    List::of(this).rec(Cmd::IndexBuffer { address: u64::from(v[0]) | u64::from(v[1]) << 32, size: v[2], format: v[3] });
}

/// Null views clear `count` slots from `start`.
extern "system" fn vertex_buffers(this: This, start: u32, count: u32, views: *const [u32; 4]) {
    let l = List::of(this);
    if l.closed {
        return;
    }
    let count = count.min(32);
    let r = l.tape().copy(views, count as usize);
    l.rec(Cmd::VertexBuffers { start, count, views: r });
}

/// Copies a view record from the title's RTV/DSV heap.
fn view_record(handle: u64) -> ViewRecord {
    let mut record = [0u64; 8];
    if handle != 0 {
        // SAFETY: RTV/DSV handles are addresses of our 128-byte records.
        unsafe { std::ptr::copy_nonoverlapping(handle as *const u64, record.as_mut_ptr(), 8) };
    }
    record
}

fn record_words(t: &mut Tape, record: &ViewRecord) -> Range<u32> {
    t.copy(record.as_ptr(), record.len())
}

/// With `single_range`, handle i is the first plus 128 bytes each (the
/// console's RTV descriptor size).
extern "system" fn targets(this: This, count: u32, handles: *const u64, single_range: i32, depth: *const u64) {
    let l = List::of(this);
    if l.closed {
        return;
    }
    let count = count.min(8);
    let t = l.tape();
    let start = t.words.len() as u32;
    for i in 0..count as usize {
        let handle = if handles.is_null() {
            0
        } else if single_range != 0 {
            // SAFETY: the title passes the first handle.
            (unsafe { handles.read_unaligned() }) + 128 * i as u64
        } else {
            // SAFETY: the title passes `count` handles.
            unsafe { handles.add(i).read_unaligned() }
        };
        record_words(t, &view_record(handle));
    }
    // SAFETY: the title passes a depth handle or null.
    let depth = unsafe { depth.as_ref() }.copied();
    if let Some(d) = depth {
        record_words(t, &view_record(d));
    }
    let end = t.words.len() as u32;
    l.rec(Cmd::Targets { colors: count, records: start..end, depth: depth.is_some() });
}

extern "system" fn clear_dsv(this: This, handle: u64, flags: u32, depth: f32, stencil: u8, count: u32, rects: *const [i32; 4]) {
    let l = List::of(this);
    if l.closed || handle == 0 {
        return;
    }
    let t = l.tape();
    let record = record_words(t, &view_record(handle));
    let rects = t.copy(rects, count.min(16) as usize);
    l.rec(Cmd::ClearDepth { record, flags: flags & 3, depth, stencil, rects });
}

extern "system" fn clear_rtv(this: This, handle: u64, color: *const [f32; 4], count: u32, rects: *const [i32; 4]) {
    let l = List::of(this);
    // SAFETY: the title passes four floats.
    let Some(&color) = (unsafe { color.as_ref() }) else {
        return;
    };
    if l.closed || handle == 0 {
        return;
    }
    let t = l.tape();
    let record = record_words(t, &view_record(handle));
    let rects = t.copy(rects, count.min(16) as usize);
    l.rec(Cmd::ClearTarget { record, color, rects });
}

extern "system" fn execute_indirect(this: This, signature: This, max: u32, args: This, args_offset: u64, count: This, count_offset: u64) {
    let l = List::of(this);
    l.rec(Cmd::Indirect { signature: signature as usize, max, args: args as usize, args_offset, count: count as usize, count_offset });
    l.tape().work += 1;
}

fn written(value: u64, flags: u32) -> crate::timeline::Written {
    use crate::timeline::Written;
    match flags {
        1 => Written::CardTime,
        2 => Written::SystemTime,
        _ => Written::Value(value),
    }
}

/// Bottom-of-pipe writes: stored when the card ran the work before them.
extern "system" fn write32(this: This, address: u64, value: u32, _flush: u32, flags: u32) {
    write(this, address, written(value.into(), flags), false);
}

extern "system" fn write64(this: This, address: u64, value: u64, _flush: u32, flags: u32) {
    write(this, address, written(value, flags), true);
}

fn write(this: This, address: u64, written: crate::timeline::Written, wide: bool) {
    if address == 0 {
        return;
    }
    // The id is given at submission (a tape can be submitted more than once).
    List::of(this).rec(Cmd::Write(crate::timeline::MemoryWrite { address, written, wide, id: 0 }));
}

/// A mask of 0 is taken as all 32 bits (a caller built against a layout
/// without the mask passes its flags there).
extern "system" fn wait_value(this: This, address: u64, compare: u32, reference: u32, mask: u32, _flags: u32) {
    let mask = if mask == 0 { u32::MAX } else { mask };
    List::of(this).rec(Cmd::Wait(crate::timeline::MemoryWait {
        address,
        compare,
        reference: reference.into(),
        mask: mask.into(),
        wide: false,
    }));
}

extern "system" fn wait_value64(this: This, address: u64, compare: u32, reference: u64) {
    List::of(this).rec(Cmd::Wait(crate::timeline::MemoryWait { address, compare, reference, mask: u64::MAX, wide: true }));
}

/// Memory the CPU writes now and the card reads at the same address, alive
/// until the list's submission ran (the tape keeps it). Both arguments are
/// 32-bit: the upper halves of their registers are not the caller's.
extern "system" fn allocate_upload(this: This, size: u64, alignment: u64) -> *mut u8 {
    let (size, alignment) = (size as u32 as usize, (alignment as u32 as usize).max(16));
    if this.is_null() || !alignment.is_power_of_two() {
        return std::ptr::null_mut();
    }
    let Some(len) = size.checked_add(alignment) else {
        return std::ptr::null_mut();
    };
    let mut block: Box<[u128]> = vec![0u128; len.div_ceil(16)].into_boxed_slice();
    let start = block.as_mut_ptr().cast::<u8>();
    // SAFETY: the offset is below `alignment`, so `size` bytes fit after it.
    let at = unsafe { start.add(start.align_offset(alignment)) };
    List::of(this).tape().uploads.push(block);
    at
}

/// Driver hints: none taken.
extern "system" fn driver_hint(_: This, _feature: u64, _value: u64) -> u64 {
    0
}

/// State the host has no use for: root signatures (ours come with the
/// pipeline), depth order hints, shading rates, newer slot 142.
extern "system" fn ignored(_: This) {}

// ---------------------------------------------------------------- tables

/// Base-layout slots. Newer lists have every slot from 59 on two later.
const METHODS: [(usize, *const ()); 61] = [
    (0, query as *const ()),
    (2, release as *const ()),
    (7, object::parent_device as *const ()),
    (8, list_type as *const ()),
    (9, close as *const ()),
    (10, reset as *const ()),
    (12, draw as *const ()),
    (13, draw_indexed as *const ()),
    (14, dispatch as *const ()),
    (15, copy_buffer_region as *const ()),
    (16, copy_texture_region as *const ()),
    (17, copy_resource as *const ()),
    (19, resolve as *const ()),
    (20, topology as *const ()),
    (21, viewports as *const ()),
    (22, scissors as *const ()),
    (23, blend_factor as *const ()),
    (24, stencil_ref as *const ()),
    (25, set_pipeline as *const ()),
    (26, barrier as *const ()),
    (28, query_mark as *const ()),
    (29, query_mark as *const ()),
    (30, resolve_queries as *const ()),
    (32, heaps as *const ()),
    (33, ignored as *const ()),
    (34, ignored as *const ()),
    (35, compute_table as *const ()),
    (36, graphics_table as *const ()),
    (37, compute_constant as *const ()),
    (38, graphics_constant as *const ()),
    (39, compute_constants as *const ()),
    (40, graphics_constants as *const ()),
    (41, compute_view as *const ()),
    (42, graphics_view as *const ()),
    (43, compute_view as *const ()),
    (44, graphics_view as *const ()),
    (45, compute_view as *const ()),
    (46, graphics_view as *const ()),
    (47, index_buffer as *const ()),
    (48, vertex_buffers as *const ()),
    (50, targets as *const ()),
    (51, clear_dsv as *const ()),
    (52, clear_rtv as *const ()),
    (59, execute_indirect as *const ()),
    (60, copy_memory as *const ()),
    (68, depth_bounds as *const ()),
    (69, write32 as *const ()),
    (70, write64 as *const ()),
    (71, wait_value as *const ()),
    (72, wait_value64 as *const ()),
    (73, ignored as *const ()),
    (78, dispatch_x as *const ()),
    (83, copy_texture_region_x as *const ()),
    (84, copy_resource_x as *const ()),
    (98, dispatch_mesh_x as *const ()),
    (99, driver_hint as *const ()),
    (124, ignored as *const ()),
    (127, dispatch_mesh as *const ()),
    (129, sync as *const ()),
    (130, sync as *const ()),
    (137, reset_x as *const ()),
];

/// Newer-only methods, at their own slots.
const NEWER_METHODS: [(usize, *const ()); 3] =
    [(142, ignored as *const ()), (146, barrier_groups as *const ()), (148, allocate_upload as *const ())];

const fn newer_slot(slot: usize) -> usize {
    if slot >= 59 { slot + 2 } else { slot }
}

const fn table(newer: bool) -> Table<160> {
    let mut f = object::d3d12_object(object::missing_table::<{ object::LIST }, 160>());
    let mut i = 0;
    while i < METHODS.len() {
        let (slot, method) = METHODS[i];
        f[if newer { newer_slot(slot) } else { slot }] = method;
        i += 1;
    }
    if newer {
        let mut i = 0;
        while i < NEWER_METHODS.len() {
            f[NEWER_METHODS[i].0] = NEWER_METHODS[i].1;
            i += 1;
        }
    }
    Table(f)
}

static FUNCTIONS: Table<160> = table(false);
static NEWER_FUNCTIONS: Table<160> = table(true);

extern "system" fn allocator_query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    let p = crate::ids::PAGEABLE_IIDS;
    object::answer(object::ALLOCATOR, iid, object::is(iid, &[ALLOCATOR_IID, p[0], p[1], p[2]]).then_some(this), out)
}

extern "system" fn allocator_release(this: This) -> u32 {
    object::release_boxed::<Allocator>(this)
}

/// The allocator owns no memory: the list's tape does.
extern "system" fn allocator_reset(_: This) -> HRESULT {
    S_OK
}

static ALLOCATOR_FUNCTIONS: Table<24> = Table({
    let mut f = object::d3d12_object(object::missing_table::<{ object::ALLOCATOR }, 24>());
    f[0] = allocator_query as *const ();
    f[2] = allocator_release as *const ();
    f[7] = object::parent_device as *const ();
    f[8] = allocator_reset as *const ();
    f[9] = object::ignore as *const ();
    f
});

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::slot;

    fn make() -> (This, This) {
        let device = crate::device::device();
        let mut allocator: This = std::ptr::null();
        assert_eq!(create_allocator(device, 0, &ALLOCATOR_IID, &mut allocator), S_OK);
        let mut list: This = std::ptr::null();
        assert_eq!(create_list(device, 0, 0, allocator, std::ptr::null(), &LIST_IIDS[7], &mut list), S_OK);
        (allocator, list)
    }

    #[test]
    fn every_inline_command_falls_back_to_the_table() {
        let (_, list) = make();
        let words = list.cast::<u64>();
        // SAFETY: our list's put pointer and limits.
        let put: Vec<u64> = (3..8).map(|i| unsafe { *words.add(i) }).collect();
        assert_eq!(put, [0; 5]);
        assert_eq!(slot::<extern "system" fn(This) -> u32>(list, 0x40)(list), 0);
        release(list);
    }

    #[test]
    fn both_layouts_place_the_methods_where_the_title_calls_them() {
        let at = |t: &Table<160>, off: usize| t.0[off / 8];
        assert_eq!(at(&FUNCTIONS, 0x1d8), execute_indirect as *const ());
        assert_eq!(at(&NEWER_FUNCTIONS, 0x1e8), execute_indirect as *const ());
        assert_eq!(at(&NEWER_FUNCTIONS, 0x238), write32 as *const ());
        assert_eq!(at(&NEWER_FUNCTIONS, 0x248), wait_value as *const ());
        assert_eq!(at(&NEWER_FUNCTIONS, 0x418), sync as *const ());
        assert_eq!(at(&NEWER_FUNCTIONS, 0x458), reset_x as *const ());
        assert_eq!(at(&NEWER_FUNCTIONS, 0x490), barrier_groups as *const ());
        assert_eq!(at(&NEWER_FUNCTIONS, 0x4a0), allocate_upload as *const ());
        assert_eq!(at(&FUNCTIONS, 0x1a0), clear_rtv as *const ());
        assert_eq!(at(&NEWER_FUNCTIONS, 0x1a0), clear_rtv as *const ());
    }

    #[test]
    fn a_tape_is_cut_at_its_waits_and_writes() {
        let (allocator, list) = make();
        draw(list, 3, 1, 0, 0);
        wait_value(list, 0x1000, 7, 1, 0, 0);
        dispatch(list, 1, 1, 1);
        write64(list, 0x2000, 5, 0, 0);
        close(list);
        let tape = sealed(list).unwrap();
        let pieces = tape.pieces();
        assert_eq!(pieces.len(), 4);
        assert_eq!(pieces[0], Piece::Work(0..2)); // Begin, Draw
        let Piece::Wait(w) = pieces[1] else { panic!("{pieces:?}") };
        assert_eq!((w.mask, w.reference), (u64::from(u32::MAX), 1));
        assert_eq!(pieces[2], Piece::Work(3..4));
        assert!(matches!(pieces[3], Piece::Write(_)));
        // The title may reset at once: the sealed tape stays as it was.
        reset(list, allocator, std::ptr::null());
        draw(list, 6, 1, 0, 0);
        assert_eq!(tape.cmds.len(), 5);
        release(list);
    }

    #[test]
    fn upload_memory_is_aligned_and_ignores_the_upper_halves() {
        let (_, list) = make();
        let p = allocate_upload(list, 0xdead_0000_0000_0040, 0xbeef_0000_0000_0100);
        assert!(!p.is_null());
        assert_eq!(p as usize % 0x100, 0);
        // SAFETY: 0x40 bytes were given.
        unsafe { p.write_bytes(0xab, 0x40) };
        assert!(allocate_upload(list, 16, 48).is_null());
        release(list);
    }

    #[test]
    fn target_records_are_copied_at_the_call() {
        let (_, list) = make();
        let mut heap = vec![0u64; 16 * 3];
        heap[0] = 0x1111;
        heap[16] = 0x2222;
        let first = heap.as_ptr() as u64;
        targets(list, 2, &first, 1, std::ptr::null());
        heap[0] = 0x9999;
        close(list);
        let tape = sealed(list).unwrap();
        let Cmd::Targets { colors, records, depth } = &tape.cmds[1] else { panic!() };
        assert_eq!((*colors, *depth), (2, false));
        let w = tape.words(records);
        assert_eq!((w[0], w[16]), (0x1111, 0x2222));
        release(list);
    }
}
