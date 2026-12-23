//! Native ray tracing triangles (2026-12-22): the six replacements that trace the picture's rays read
//! a hit triangle's corners from the NVIDIA driver, not from our copy of the positions.
//!
//! From LARP More Better v0.8.1 (larp-more-better, commit 82a3657, GPL-3.0-or-later),
//! `crates/larp-gpu/src/nvapi.rs` (the structures, the two calls, the slot guard, the self test's
//! idea), `rt.rs` (`host_prebuild`, `nvapi_triangles`, `elide_native_position_copies`) and
//! `crates/larp-shader/src/emit/rayquery.rs` (the shader's side,
//! `shaders/replace/rt_native_triangles.hlsli`).
//!
//! A bottom level that is built through NVAPI with "data access" keeps its triangles where a shader
//! can ask for them. So nothing has to copy the positions beside each build ([`Range`]), the pool
//! stays empty, and the six programs do not look a triangle up in it. What it takes:
//!
//! - the bottom levels are sized and built through NVAPI ([`prebuild`], [`build`]); top levels, copies
//!   and compactions are D3D12's own as before;
//! - the six programs run their second form (`apps/cmac/build_support/native_triangles.rs` makes it
//!   from the same source), whose pipelines are made while the driver holds the extension's slot
//!   ([`pipeline`]), with one more root parameter: a table with a view of nothing at u127 space99
//!   ([`null_view`]). They are made where the ordinary pipelines are, before the world;
//! - before any of that a small scene is built and traced on the card once, and every corner is
//!   compared ([`self_test`]). Anything short of all of it right, and today's way runs, said in one
//!   line ([`settle`]).
//!
//! On; `CMAC_RT_NVAPI_NATIVE=0` turns it off. `CMAC_RT_NVAPI_ELIDE_COPIES=0` keeps the copies while
//! nothing reads them. Ours beside the source: the answer is settled in one place for the pipelines
//! and the structures together, so no program asks for a triangle a structure was not built to give;
//! the self test runs the include the six programs run, in waves of 32, on a compacted copy and on an
//! updated structure, with an indexed and moved geometry; a program that has to run its ordinary form
//! after all turns the copies on again.
use super::*;
use std::ffi::c_void;
use std::sync::atomic::AtomicBool;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{IUnknown, w};

type Info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO;
type Inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS;
type Geometry = D3D12_RAYTRACING_GEOMETRY_DESC;
type Build = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC;
type Post = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC;

/// The extension's slot, in the shaders (`rt_native_triangles.hlsli`) and the root signature.
pub(crate) const REGISTER: u32 = 127;
pub(crate) const SPACE: u32 = 99;

/// NVAPI's build flag that keeps the triangles for a shader's question.
const ALLOW_DATA_ACCESS: u32 = 0x200;

// ---- what is asked for, and what was settled ----

fn switch(name: &str) -> bool {
    opt::on_for(std::env::var(name).ok().as_deref())
}

/// `CMAC_RT_NVAPI_NATIVE`: on unless `0`.
pub(crate) fn asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| switch("CMAC_RT_NVAPI_NATIVE"))
}

/// `CMAC_RT_NVAPI_ELIDE_COPIES`: on unless `0`; it acts while the native triangles do.
fn elide_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| switch("CMAC_RT_NVAPI_ELIDE_COPIES"))
}

static ACTIVE: OnceLock<bool> = OnceLock::new();

/// Whether the native triangles run, settled at the first call for the whole run: before the first
/// structure is sized (`rt::make_ready`), before the first pipeline of the six is made, and before
/// the warm manifest is named. The host is there by then.
pub(crate) fn settle() -> bool {
    *ACTIVE.get_or_init(|| {
        let began = std::time::Instant::now();
        match qualify() {
            Ok(largest) => {
                tracing::info!(
                    ms = format_args!("{:.1}", began.elapsed().as_secs_f64() * 1e3),
                    largest_difference = largest,
                    copies = !elide_asked(),
                    "native ray tracing triangles: on, the card's self test gave every triangle back \
                     (CMAC_RT_NVAPI_NATIVE=0 turns them off)"
                );
                true
            }
            Err(why) => {
                tracing::info!("native ray tracing triangles: not used, the positions are copied as before: {why}");
                false
            }
        }
    })
}

/// [`settle`]'s answer; false before it.
#[inline]
pub(super) fn active() -> bool {
    ACTIVE.get().is_some_and(|on| *on)
}

/// The largest difference of a corner in the self test, or why the native triangles are not used.
fn qualify() -> Result<f32, String> {
    if !asked() {
        return Err("CMAC_RT_NVAPI_NATIVE=0".into());
    }
    if off() {
        return Err("host ray tracing is off".into());
    }
    if crate::host::on_wine() {
        return Err("not under Wine".into());
    }
    let host = host().ok_or("no host device")?;
    // SAFETY: a plain query.
    let vendor = host.adapter().and_then(|a| unsafe { a.GetDesc1() }.ok()).map(|d| d.VendorId);
    if vendor != Some(0x10de) {
        return Err("not an NVIDIA card".into());
    }
    if crate::host::raytracing_tier(&host.device).unwrap_or(0) < D3D12_RAYTRACING_TIER_1_1.0 {
        return Err("the card has no inline ray queries".into());
    }
    let probe = crate::shader_replace::native_triangles_probe()?;
    self_test(&host.device, probe)
}

/// The warm manifest's identity of the replacements, with the native forms in it where they run: the
/// same as before where they do not, so a run without them finds the pipelines it made. Only for a
/// caller that has the host.
pub(crate) fn marked(identity: [u8; 32]) -> [u8; 32] {
    if !settle() {
        return identity;
    }
    let mut hash = blake3::Hasher::new();
    hash.update(&identity);
    hash.update(b"native-triangles-v1");
    *hash.finalize().as_bytes()
}

/// A program of the six runs its ordinary form in spite of [`active`]: the copies are written.
static COPIES_READ: AtomicBool = AtomicBool::new(false);

/// Whether the positions are not copied: the driver answers, and nothing reads the copies.
#[inline]
pub(super) fn elide() -> bool {
    active() && elide_asked() && !COPIES_READ.load(Ordering::Relaxed)
}

/// Something reads the pool (`rt::pool`), or will: the copies are written from the next build on.
#[inline]
pub(super) fn copies_read() {
    if active() && !COPIES_READ.load(Ordering::Relaxed) && !COPIES_READ.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            "native ray tracing triangles: a program runs its ordinary form, the positions are copied again"
        );
    }
}

// ---- NVAPI ----

/// NVAPI's geometry description: D3D12's with room behind its two kinds.
#[repr(C)]
#[derive(Clone, Copy)]
struct GeometryEx {
    kind: u32,
    flags: u32,
    data: GeometryExData,
}

#[repr(C)]
#[derive(Clone, Copy)]
union GeometryExData {
    triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC,
    raw: [u8; 240],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct InputsEx {
    kind: i32,
    flags: u32,
    count: u32,
    layout: i32,
    stride: u32,
    descs: u64,
}

#[repr(C)]
struct PrebuildParams {
    version: u32,
    inputs: *const InputsEx,
    info: *mut Info,
}

#[repr(C)]
struct BuildEx {
    dest: u64,
    inputs: InputsEx,
    source: u64,
    scratch: u64,
}

#[repr(C)]
struct BuildParams {
    version: u32,
    desc: *const BuildEx,
    posts: u32,
    post: *const Post,
}

const _: () = assert!(size_of::<GeometryEx>() == 248);
const _: () = assert!(size_of::<InputsEx>() == 32);
const _: () = assert!(size_of::<PrebuildParams>() == 24);
const _: () = assert!(size_of::<BuildEx>() == 56);
const _: () = assert!(size_of::<BuildParams>() == 32);

/// A parameter block's version word: its size, and version 1 of it.
const fn version<T>() -> u32 {
    size_of::<T>() as u32 | (1 << 16)
}

type QueryInterface = unsafe extern "C" fn(u32) -> *mut c_void;
type Initialize = unsafe extern "C" fn() -> i32;
type SetSlot = unsafe extern "C" fn(*mut c_void, u32, u32) -> i32;
type OpSupported = unsafe extern "C" fn(*mut c_void, u32, *mut u8) -> i32;
type PrebuildFn = unsafe extern "C" fn(*mut c_void, *mut PrebuildParams) -> i32;
type BuildFn = unsafe extern "C" fn(*mut c_void, *const BuildParams) -> i32;

struct Api {
    /// `NvAPI_D3D12_SetNvShaderExtnSlotSpaceLocalThread`.
    slot: SetSlot,
    /// `NvAPI_D3D12_IsNvShaderExtnOpCodeSupported`; not in every driver.
    op_supported: Option<OpSupported>,
    /// `NvAPI_D3D12_GetRaytracingAccelerationStructurePrebuildInfoEx`.
    prebuild: PrebuildFn,
    /// `NvAPI_D3D12_BuildRaytracingAccelerationStructureEx`.
    build: BuildFn,
}

/// NVAPI's calls, from the driver's own library in the system's folder; it stays loaded.
fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| {
        // SAFETY: the library is looked for in the system's folder only; each number is the published
        // one of the function it is taken as, and a null answer is refused.
        unsafe {
            let dll = LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(|e| format!("nvapi64.dll: {e}"))?;
            let query = GetProcAddress(dll, PCSTR::from_raw(c"nvapi_QueryInterface".as_ptr().cast()))
                .ok_or("nvapi64.dll has no nvapi_QueryInterface")?;
            let query = std::mem::transmute::<unsafe extern "system" fn() -> isize, QueryInterface>(query);
            let get = |id: u32, name: &str| {
                let at = query(id);
                if at.is_null() { Err(format!("the driver has no {name}")) } else { Ok(at) }
            };
            let initialize = std::mem::transmute::<*mut c_void, Initialize>(get(0x0150_e828, "NvAPI_Initialize")?);
            let status = initialize();
            if status != 0 {
                return Err(format!("NvAPI_Initialize: status {status}"));
            }
            Ok(Api {
                slot: std::mem::transmute::<*mut c_void, SetSlot>(get(0x43d8_67c0, "shader extension slot")?),
                op_supported: get(0x3dfa_cec8, "")
                    .ok()
                    .map(|at| std::mem::transmute::<*mut c_void, OpSupported>(at)),
                prebuild: std::mem::transmute::<*mut c_void, PrebuildFn>(get(0x8d02_5b77, "structure sizes call")?),
                build: std::mem::transmute::<*mut c_void, BuildFn>(get(0xe24e_ad45, "structure build call")?),
            })
        }
    })
    .as_ref()
    .map_err(Clone::clone)
}

/// The extension's slot, held by the thread that makes a pipeline: the driver takes the buffer at
/// [`REGISTER`], [`SPACE`] for its own while this lives.
struct Slot<'a> {
    device: &'a ID3D12Device,
    set: SetSlot,
    /// It is given back on the thread that took it.
    _thread: std::marker::PhantomData<*const ()>,
}

impl<'a> Slot<'a> {
    fn hold(device: &'a ID3D12Device) -> windows::core::Result<Self> {
        let refused = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
        let set = api().map_err(|_| refused())?.slot;
        // SAFETY: a live device; the slot is given back below.
        if unsafe { set(device.as_raw(), REGISTER, SPACE) } != 0 {
            return Err(refused());
        }
        Ok(Self { device, set, _thread: std::marker::PhantomData })
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        // SAFETY: the device lives and this is the thread that took the slot.
        unsafe { (self.set)(self.device.as_raw(), u32::MAX, 0) };
    }
}

/// The descriptions of a bottom level NVAPI builds: triangles only, one after another; `None` for a
/// top level and for one without geometry. What decides is in the inputs, so a structure's size and
/// its build agree.
fn triangles(inputs: &Inputs) -> Option<&[Geometry]> {
    if inputs.Type != D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL
        || inputs.DescsLayout != D3D12_ELEMENTS_LAYOUT_ARRAY
        || inputs.NumDescs == 0
    {
        return None;
    }
    // SAFETY: a bottom level's inputs in an array name their descriptions here, as many as it says.
    let descs = unsafe {
        let at = inputs.Anonymous.pGeometryDescs;
        if at.is_null() {
            return None;
        }
        std::slice::from_raw_parts(at, inputs.NumDescs as usize)
    };
    descs.iter().all(|g| g.Type == D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES).then_some(descs)
}

const SHORT: usize = 4;
const NOTHING: GeometryEx = GeometryEx { kind: 0, flags: 0, data: GeometryExData { raw: [0; 240] } };

/// `descs`, all triangles, in NVAPI's form; the common few without an allocation.
fn with_geometries<R>(descs: &[Geometry], f: impl FnOnce(&[GeometryEx]) -> R) -> R {
    let make = |g: &Geometry| {
        let mut ex = NOTHING;
        ex.kind = g.Type.0 as u32;
        ex.flags = g.Flags.0 as u32;
        // SAFETY: triangles ([`triangles`]).
        ex.data.triangles = unsafe { g.Anonymous.Triangles };
        ex
    };
    if descs.len() <= SHORT {
        let mut short = [NOTHING; SHORT];
        for (to, from) in short.iter_mut().zip(descs) {
            *to = make(from);
        }
        f(&short[..descs.len()])
    } else {
        f(&descs.iter().map(make).collect::<Vec<_>>())
    }
}

fn inputs_ex(flags: u32, geometries: &[GeometryEx]) -> InputsEx {
    InputsEx {
        kind: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL.0,
        flags: flags | ALLOW_DATA_ACCESS,
        count: geometries.len() as u32,
        layout: D3D12_ELEMENTS_LAYOUT_ARRAY.0,
        stride: size_of::<GeometryEx>() as u32,
        descs: geometries.as_ptr() as u64,
    }
}

fn sizes_of(device: &ID3D12Device5, inputs: &Inputs) -> Option<Info> {
    let descs = triangles(inputs)?;
    let ask = api().ok()?.prebuild;
    with_geometries(descs, |geometries| {
        let inputs = inputs_ex(inputs.Flags.0 as u32, geometries);
        let mut info = Info::default();
        let mut params =
            PrebuildParams { version: version::<PrebuildParams>(), inputs: &raw const inputs, info: &raw mut info };
        // SAFETY: a live device; the parameters and all they point at live through the call.
        let status = unsafe { ask(device.as_raw(), &raw mut params) };
        (status == 0 && info.ResultDataMaxSizeInBytes != 0).then_some(info)
    })
}

fn record(list: &ID3D12GraphicsCommandList4, desc: &Build, post: Option<&Post>) -> bool {
    let (Some(descs), Ok(api)) = (triangles(&desc.Inputs), api()) else { return false };
    with_geometries(descs, |geometries| {
        let desc = BuildEx {
            dest: desc.DestAccelerationStructureData,
            inputs: inputs_ex(desc.Inputs.Flags.0 as u32, geometries),
            source: desc.SourceAccelerationStructureData,
            scratch: desc.ScratchAccelerationStructureData,
        };
        let params = BuildParams {
            version: version::<BuildParams>(),
            desc: &raw const desc,
            posts: u32::from(post.is_some()),
            post: post.map_or(std::ptr::null(), |p| p),
        };
        // SAFETY: an open list; the parameters and all they point at live through the call.
        unsafe { (api.build)(list.as_raw(), &raw const params) == 0 }
    })
}

// ---- the title's structures ----

/// A shape was refused by [`prebuild`]: each build asks again whether its own is one of those.
static SHAPE_REFUSED: AtomicBool = AtomicBool::new(false);

/// The driver's sizes of a bottom level built through NVAPI (`rt::sizes`); `None`: D3D12 is asked,
/// as before.
pub(super) fn prebuild(device: &ID3D12Device5, inputs: &Inputs) -> Option<Info> {
    if !active() {
        return None;
    }
    triangles(inputs)?;
    let info = sizes_of(device, inputs);
    if info.is_none() && !SHAPE_REFUSED.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            geometries = inputs.NumDescs,
            flags = inputs.Flags.0,
            "native ray tracing triangles: a structure's sizes were refused, it is built as before"
        );
    }
    info
}

/// Records the bottom level `desc` through NVAPI (`rt::record_jobs`); false: nothing is recorded and
/// the caller builds it as before.
pub(super) fn build(
    device: &ID3D12Device5,
    list: &ID3D12GraphicsCommandList4,
    desc: &Build,
    post: Option<&Post>,
) -> bool {
    if !active() || triangles(&desc.Inputs).is_none() {
        return false;
    }
    // (The sizes the title was told are then D3D12's.)
    if SHAPE_REFUSED.load(Ordering::Relaxed) && sizes_of(device, &desc.Inputs).is_none() {
        return false;
    }
    if record(list, desc, post) {
        return true;
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::warn!("native ray tracing triangles: a structure's build was refused, it is built as before");
    });
    false
}

// ---- the six pipelines ----

/// A replacement's native form and the place of its table in the root signature.
pub(crate) struct Form {
    pub(crate) code: &'static [u8],
    pub(crate) param: u32,
}

/// The native form of `hash`, one of the six, where it runs, with its table pushed behind `params`
/// (before the root signature is made). `current` is the code it takes the place of.
pub(crate) fn form(
    hash: &str,
    current: Option<&[u8]>,
    params: &mut Vec<D3D12_ROOT_PARAMETER1>,
    ranges: &mut Vec<Box<D3D12_DESCRIPTOR_RANGE1>>,
) -> Option<Form> {
    if !settle() {
        return None;
    }
    let Some(code) = current.and_then(|current| crate::shader_replace::native_triangles_form(hash, current)) else {
        copies_read();
        return None;
    };
    ranges.push(Box::new(slot_range()));
    let range: *const D3D12_DESCRIPTOR_RANGE1 = &**ranges.last()?;
    let param = params.len() as u32;
    params.push(slot_table(range));
    Some(Form { code, param })
}

fn slot_range() -> D3D12_DESCRIPTOR_RANGE1 {
    D3D12_DESCRIPTOR_RANGE1 {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
        NumDescriptors: 1,
        BaseShaderRegister: REGISTER,
        RegisterSpace: SPACE,
        Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
        OffsetInDescriptorsFromTableStart: 0,
    }
}

fn slot_table(range: *const D3D12_DESCRIPTOR_RANGE1) -> D3D12_ROOT_PARAMETER1 {
    D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: range },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }
}

/// The pipeline of a native form, by `make` with the driver's slot held; `None` where the driver
/// refuses it: the ordinary form is made then, and the positions are copied for it.
pub(crate) fn pipeline(
    device: &ID3D12Device,
    hash: &str,
    make: impl FnOnce() -> windows::core::Result<ID3D12PipelineState>,
) -> Option<ID3D12PipelineState> {
    let made = Slot::hold(device).and_then(|slot| {
        let made = make();
        drop(slot);
        made
    });
    match made {
        Ok(pso) => {
            tracing::info!(hash, "native ray tracing triangles: a program's native form is active");
            Some(pso)
        }
        Err(error) => {
            tracing::warn!(%error, hash, "native ray tracing triangles: a program's native form was refused");
            copies_read();
            None
        }
    }
}

fn slot_view() -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_UNKNOWN,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV { NumElements: 1, StructureByteStride: 256, ..Default::default() },
        },
    }
}

/// Makes slot `index` (a dynamic one) of a view heap the view the native forms' table names: of
/// nothing, in the shape of the extension's buffer.
pub(crate) fn null_view(heap: &crate::descriptor::host::HostHeap, index: u32) {
    heap.null_raw_uav_at(index);
    let Some(host) = host() else { return };
    // SAFETY: a slot of our heap the caller holds; no resource is allowed with a description.
    unsafe {
        host.device.CreateUnorderedAccessView(
            None::<&ID3D12Resource>,
            None::<&ID3D12Resource>,
            Some(&slot_view()),
            heap.cpu(index),
        );
    }
}

// ---- the self test ----

/// The self test's own queue and list, and what they use until the card is done with it.
struct Bench {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList4,
    fence: ID3D12Fence,
    runs: u64,
    kept: Vec<IUnknown>,
}

fn at(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("self test, {what}: {e}")
}

impl Bench {
    fn new(device: &ID3D12Device) -> Result<Self, String> {
        let kind = D3D12_COMMAND_LIST_TYPE_COMPUTE;
        // SAFETY: plain creations on a live device.
        unsafe {
            let queue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() })
                .map_err(at("queue"))?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).map_err(at("allocator"))?;
            let list = device
                .CreateCommandList(0, kind, &allocator, None::<&ID3D12PipelineState>)
                .map_err(at("list"))?;
            let fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(at("fence"))?;
            Ok(Self { device: device.clone(), queue, allocator, list, fence, runs: 0, kept: Vec::new() })
        }
    }

    fn keep(&mut self, object: &impl Interface) {
        self.kept.extend(object.cast::<IUnknown>().ok());
    }

    fn buffer(&mut self, heap: D3D12_HEAP_TYPE, size: u64, state: D3D12_RESOURCE_STATES) -> Result<ID3D12Resource, String> {
        let own = heap == D3D12_HEAP_TYPE_DEFAULT;
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size.max(256).next_multiple_of(256),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: if own { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: descriptions that live through the call.
        unsafe {
            self.device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &desc,
                state,
                None,
                &mut made,
            )
        }
        .map_err(at("buffer"))?;
        let made = made.ok_or("self test: no buffer")?;
        self.keep(&made);
        Ok(made)
    }

    /// Runs what was recorded and waits for it, two seconds at the most.
    fn run(&mut self) -> Result<(), String> {
        self.runs += 1;
        // SAFETY: our list and queue; what they use is kept until the fence says it is done, or for
        // good where it does not.
        unsafe {
            self.list.Close().map_err(at("closing the list"))?;
            let list = self.list.cast::<ID3D12CommandList>().map_err(at("list"))?;
            self.queue.ExecuteCommandLists(&[Some(list)]);
            let signalled = self.queue.Signal(&self.fence, self.runs);
            let began = std::time::Instant::now();
            while signalled.is_err() || self.fence.GetCompletedValue() < self.runs {
                if signalled.is_err() || began.elapsed().as_secs() >= 2 {
                    std::mem::forget(std::mem::take(&mut self.kept));
                    std::mem::forget((self.queue.clone(), self.allocator.clone(), self.list.clone(), self.fence.clone()));
                    return Err("the card did not finish the self test in 2 s".into());
                }
                if began.elapsed().as_millis() < 5 {
                    std::thread::yield_now();
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
            self.device.GetDeviceRemovedReason().map_err(at("the device"))?;
            self.allocator.Reset().map_err(at("allocator"))?;
            self.list.Reset(&self.allocator, None::<&ID3D12PipelineState>).map_err(at("list"))
        }
    }
}

/// Triangles of each geometry of the self test, the geometries of a structure, the structures.
const TRIANGLES_EACH: usize = 16;
const TRACED: usize = 2 * 2 * TRIANGLES_EACH;
/// The second geometry's transform: twice as wide, half as deep, moved.
const MOVED: [[f32; 4]; 3] = [[2.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 16.0], [0.0, 0.0, 0.5, 2.0]];
/// Where the second structure stands in the scene.
const ASIDE: f32 = 512.0;

/// Corner `c` of triangle `p` of geometry `g` as the vertex buffers have it: the first structure's
/// (`set` 0), the second's before (1) and after its update (2).
fn corner(set: usize, g: usize, p: usize, c: usize) -> [f32; 3] {
    let p = p as f32;
    let at = [
        4.0 * p + [0.5, 2.5, 1.0][c],
        [0.25, 0.5, 2.75][c],
        4.0 + 0.25 * p + 0.5 * g as f32 + [0.0, 0.125, 0.0625][c],
    ];
    if set == 2 { [at[0] + 0.125, at[1] + 0.0625, at[2] + 1.0 + 0.03125 * p] } else { at }
}

/// The second geometry's indices of triangle `p`: another order than the vertices'.
fn indices(p: usize) -> [usize; 3] {
    [3 * p + 2, 3 * p, 3 * p + 1]
}

/// The corners a shader has to be given for triangle `p` of geometry `g` of structure `s`.
fn expected(s: usize, g: usize, p: usize) -> [[f32; 3]; 3] {
    let set = 2 * s;
    if g == 0 {
        return std::array::from_fn(|c| corner(set, 0, p, c));
    }
    indices(p).map(|i| {
        let v = corner(set, 1, i / 3, i % 3);
        MOVED.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2] + row[3])
    })
}

/// The triangle ray `i` is sent at: structure, geometry, triangle. Neighbours in a wave hit others.
fn target(i: usize) -> (usize, usize, usize) {
    let i = i * 37 % TRACED;
    (i / (2 * TRIANGLES_EACH), i / TRIANGLES_EACH % 2, i % TRIANGLES_EACH)
}

/// Builds two structures as the title's are (one compacted, one updated, each with an indexed, moved
/// geometry), sends a ray at every triangle and compares every corner the driver gives. The largest
/// difference, or what was wrong.
fn self_test(device: &ID3D12Device, probe: &[u8]) -> Result<f32, String> {
    let api = api()?;
    if let Some(supported) = api.op_supported {
        let mut yes = 0u8;
        // SAFETY: a live device and an answer of ours.
        let status = unsafe { supported(device.as_raw(), 86, &raw mut yes) };
        if status != 0 || yes == 0 {
            return Err(format!("the driver has no ray query extension (status {status})"));
        }
    }
    let device5 = device.cast::<ID3D12Device5>().map_err(at("device"))?;
    let mut bench = Bench::new(device)?;
    let (root, pipeline) = probe_pipeline(device, probe)?;
    bench.keep(&root);
    bench.keep(&pipeline);

    // Everything the card reads: three sets of vertices, the indices, the transform, the rays and the
    // instances, one after another.
    const SET: usize = 2 * TRIANGLES_EACH * 3 * 12;
    const INDICES: usize = (3 * SET).next_multiple_of(256);
    const TRANSFORM: usize = INDICES + 256;
    const RAYS: usize = TRANSFORM + 256;
    const INSTANCES_AT: usize = RAYS + 16 * TRACED;
    const BYTES: usize = INSTANCES_AT + 256;
    const _: () = assert!(RAYS % 256 == 0 && INSTANCES_AT % 256 == 0 && 2 * 3 * TRIANGLES_EACH <= 256);
    let upload = bench.buffer(D3D12_HEAP_TYPE_UPLOAD, BYTES as u64, D3D12_RESOURCE_STATE_GENERIC_READ)?;
    // SAFETY: a live buffer.
    let base = unsafe { upload.GetGPUVirtualAddress() };
    let mut mapped = std::ptr::null_mut();
    // SAFETY: an upload buffer nothing reads back; it stays mapped until it goes.
    unsafe { upload.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut mapped)) }.map_err(at("upload"))?;
    let put = |at: usize, words: &[u32]| {
        assert!(at + 4 * words.len() <= BYTES);
        // SAFETY: inside the mapping (just checked), and the card reads none of it yet.
        unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), mapped.cast::<u8>().add(at).cast::<u32>(), words.len()) };
    };
    for set in 0..3 {
        for g in 0..2 {
            for v in 0..3 * TRIANGLES_EACH {
                put(set * SET + (g * 3 * TRIANGLES_EACH + v) * 12, &corner(set, g, v / 3, v % 3).map(f32::to_bits));
            }
        }
    }
    let order: Vec<u16> = (0..TRIANGLES_EACH).flat_map(indices).map(|i| i as u16).collect();
    for (i, pair) in order.chunks(2).enumerate() {
        put(INDICES + 4 * i, &[u32::from(pair[0]) | u32::from(pair[1]) << 16]);
    }
    put(TRANSFORM, &MOVED.concat().iter().map(|x| x.to_bits()).collect::<Vec<_>>());
    for i in 0..TRACED {
        let (s, g, p) = target(i);
        let v = expected(s, g, p);
        let middle = |k: usize| (v[0][k] + v[1][k] + v[2][k]) / 3.0;
        put(RAYS + 16 * i, &[middle(0) + ASIDE * s as f32, middle(1), 0.0, 0.0].map(f32::to_bits));
    }

    let geometry = |set: usize| -> [Geometry; 2] {
        std::array::from_fn(|g| Geometry {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: if g == 1 { base + TRANSFORM as u64 } else { 0 },
                    IndexFormat: if g == 1 { DXGI_FORMAT_R16_UINT } else { DXGI_FORMAT_UNKNOWN },
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: if g == 1 { 3 * TRIANGLES_EACH as u32 } else { 0 },
                    VertexCount: 3 * TRIANGLES_EACH as u32,
                    IndexBuffer: if g == 1 { base + INDICES as u64 } else { 0 },
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                        StartAddress: base + (set * SET + g * 3 * TRIANGLES_EACH * 12) as u64,
                        StrideInBytes: 12,
                    },
                },
            },
        })
    };
    let (first, before, after) = (geometry(0), geometry(1), geometry(2));
    let flags = |f: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS| f.0 as u32;
    let compacted = flags(D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION)
        | flags(D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE);
    let updated = flags(D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_UPDATE)
        | flags(D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_BUILD);
    let inputs = |flags: u32, descs: &[Geometry]| Inputs {
        Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(flags as i32),
        NumDescs: descs.len() as u32,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { pGeometryDescs: descs.as_ptr() },
    };
    let refused = |what: &str| format!("the driver refused the self test's {what}");
    let first_size = sizes_of(&device5, &inputs(compacted, &first)).ok_or_else(|| refused("sizes"))?;
    let second_size = sizes_of(&device5, &inputs(updated, &before)).ok_or_else(|| refused("sizes"))?;
    let top = Inputs {
        Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
        NumDescs: 2,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { InstanceDescs: base + INSTANCES_AT as u64 },
    };
    let mut top_size = Info::default();
    // SAFETY: plain inputs, no address is read.
    unsafe { device5.GetRaytracingAccelerationStructurePrebuildInfo(&top, &mut top_size) };

    const AS: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE;
    const UAV: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let card = D3D12_HEAP_TYPE_DEFAULT;
    let whole = bench.buffer(card, first_size.ResultDataMaxSizeInBytes, AS)?;
    let moving = bench.buffer(card, second_size.ResultDataMaxSizeInBytes, AS)?;
    let scene = bench.buffer(card, top_size.ResultDataMaxSizeInBytes, AS)?;
    let scratch = [
        first_size.ScratchDataSizeInBytes,
        second_size.ScratchDataSizeInBytes,
        second_size.UpdateScratchDataSizeInBytes,
        top_size.ScratchDataSizeInBytes,
    ]
    .map(|size| bench.buffer(card, size, UAV));
    let [first_scratch, second_scratch, update_scratch, top_scratch] = scratch;
    let (first_scratch, second_scratch, update_scratch, top_scratch) =
        (first_scratch?, second_scratch?, update_scratch?, top_scratch?);
    let answers = bench.buffer(card, 64 * TRACED as u64, UAV)?;
    let size = bench.buffer(card, 256, UAV)?;
    let back = bench.buffer(D3D12_HEAP_TYPE_READBACK, 256 + 64 * TRACED as u64, D3D12_RESOURCE_STATE_COPY_DEST)?;
    // SAFETY: live buffers.
    let gpu = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
    let list = bench.list.clone();
    let desc = |dest: &ID3D12Resource, inputs: Inputs, source: u64, scratch: &ID3D12Resource| Build {
        DestAccelerationStructureData: gpu(dest),
        Inputs: inputs,
        SourceAccelerationStructureData: source,
        ScratchAccelerationStructureData: gpu(scratch),
    };

    // First: the two structures, the second's update, and the first one's compacted size.
    let post = Post { DestBuffer: gpu(&size), InfoType: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE };
    let perform = updated | flags(D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE);
    let built = record(&list, &desc(&whole, inputs(compacted, &first), 0, &first_scratch), Some(&post))
        && record(&list, &desc(&moving, inputs(updated, &before), 0, &second_scratch), None);
    if !built {
        return Err(refused("build"));
    }
    // SAFETY: our open list and live buffers.
    unsafe { list.ResourceBarrier(&[uav_barrier()]) };
    if !record(&list, &desc(&moving, inputs(perform, &after), gpu(&moving), &update_scratch), None) {
        return Err(refused("update"));
    }
    // SAFETY: as above.
    unsafe {
        list.ResourceBarrier(&[uav_barrier(), transition(&size, UAV, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        list.CopyBufferRegion(&back, 0, &size, 0, 8);
    }
    bench.run()?;
    let small = read_back(&back, 0, 2)?;
    let small = u64::from(small[0]) | u64::from(small[1]) << 32;
    if small == 0 || small > first_size.ResultDataMaxSizeInBytes {
        return Err(format!("the self test's compacted size is {small}"));
    }

    // Then: the compacted copy, the scene of both, and the rays.
    let copy = bench.buffer(card, small, AS)?;
    for (s, structure) in [&copy, &moving].into_iter().enumerate() {
        let x = (ASIDE * s as f32).to_bits();
        let one = 1.0f32.to_bits();
        let at = gpu(structure);
        put(
            INSTANCES_AT + 64 * s,
            &[one, 0, 0, x, 0, one, 0, 0, 0, 0, one, 0, 0xff << 24, 0, at as u32, (at >> 32) as u32],
        );
    }
    let heap: ID3D12DescriptorHeap = {
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 1,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        // SAFETY: plain creations on a live device.
        unsafe {
            let heap: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&desc).map_err(at("heap"))?;
            device.CreateUnorderedAccessView(
                None::<&ID3D12Resource>,
                None::<&ID3D12Resource>,
                Some(&slot_view()),
                heap.GetCPUDescriptorHandleForHeapStart(),
            );
            heap
        }
    };
    bench.keep(&heap);
    // SAFETY: our open list; all it names is kept by the bench.
    unsafe {
        list.CopyRaytracingAccelerationStructure(
            gpu(&copy),
            gpu(&whole),
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT,
        );
        list.ResourceBarrier(&[uav_barrier()]);
        list.BuildRaytracingAccelerationStructure(&desc(&scene, top, 0, &top_scratch), None);
        list.ResourceBarrier(&[uav_barrier()]);
        list.SetDescriptorHeaps(&[Some(heap.clone())]);
        list.SetComputeRootSignature(&root);
        list.SetPipelineState(&pipeline);
        list.SetComputeRootShaderResourceView(0, gpu(&scene));
        list.SetComputeRootShaderResourceView(1, base + RAYS as u64);
        list.SetComputeRootUnorderedAccessView(2, gpu(&answers));
        list.SetComputeRootDescriptorTable(3, heap.GetGPUDescriptorHandleForHeapStart());
        list.Dispatch((TRACED / 32) as u32, 1, 1);
        list.ResourceBarrier(&[transition(&answers, UAV, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        list.CopyBufferRegion(&back, 256, &answers, 0, 64 * TRACED as u64);
    }
    bench.run()?;
    let words = read_back(&back, 256, 16 * TRACED)?;
    let mut largest = 0.0f32;
    for (i, answer) in words.chunks_exact(16).enumerate() {
        let (s, g, p) = target(i);
        if answer[..4] != [1, s as u32, g as u32, p as u32] {
            return Err(format!("the self test's ray {i} hit {:?}, not {s} {g} {p}", &answer[..4]));
        }
        for (k, (word, right)) in answer[4..13].iter().zip(expected(s, g, p).concat()).enumerate() {
            let apart = (f32::from_bits(*word) - right).abs();
            // (not a number is no answer either)
            if !(apart <= 1.0 / 4096.0) {
                return Err(format!(
                    "the self test's triangle {s} {g} {p} came back wrong: value {k} is {}, not {right}",
                    f32::from_bits(*word)
                ));
            }
            largest = largest.max(apart);
        }
    }
    Ok(largest)
}

/// `words` dwords of the readback buffer `back` from byte `from` on.
fn read_back(back: &ID3D12Resource, from: usize, words: usize) -> Result<Vec<u32>, String> {
    let mut mapped = std::ptr::null_mut();
    // SAFETY: a readback buffer the card is done with, of at least that many bytes.
    unsafe {
        back.Map(0, Some(&D3D12_RANGE { Begin: from, End: from + 4 * words }), Some(&mut mapped)).map_err(at("readback"))?;
        let read = std::slice::from_raw_parts(mapped.cast::<u8>().add(from).cast::<u32>(), words).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(read)
    }
}

/// The self test's root signature and pipeline, made as the six are: with the driver's slot held.
fn probe_pipeline(device: &ID3D12Device, code: &[u8]) -> Result<(ID3D12RootSignature, ID3D12PipelineState), String> {
    let range = slot_range();
    let view = |kind, register| D3D12_ROOT_PARAMETER1 {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                ShaderRegister: register,
                RegisterSpace: 0,
                Flags: D3D12_ROOT_DESCRIPTOR_FLAG_NONE,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let params = [
        view(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
        view(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
        view(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        slot_table(&raw const range),
    ];
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: windows::Win32::Graphics::Direct3D12::D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                ..Default::default()
            },
        },
    };
    // SAFETY: descriptions and code that live through the calls; the blob is read before it goes.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        D3D12SerializeVersionedRootSignature(&desc, &mut blob, None).map_err(at("root signature"))?;
        let blob = blob.ok_or("self test: no root signature")?;
        let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes).map_err(at("root signature"))?;
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        };
        let slot = Slot::hold(device).map_err(at("shader extension"))?;
        let pipeline = device.CreateComputePipelineState(&desc);
        drop(slot);
        Ok((root, pipeline.map_err(at("pipeline"))?))
    }
}
