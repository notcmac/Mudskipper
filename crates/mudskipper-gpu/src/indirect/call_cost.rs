//! What one mesh draw costs this card by how it is called (docs/gpu-plan.md,
//! step 0.1): a measurement, not a check (it asserts only that the card
//! answered).
//!
//! The title issues its mesh draws one record per indirect execution, each
//! from the next record of the same argument buffer (`draw.rs`, the
//! one-record path), about 9,000 a frame, and every mesh program of it costs
//! at least about 1 µs a draw on the card whatever it draws. Each variant
//! here is [`CALLS`] mesh draws of one group and one small triangle, called
//! directly, as one-record executions or as one execution of every record,
//! with root constants or the pipeline changed between calls as the
//! title's draws change them; timed on the card by one pair of timestamps
//! around the whole batch. The one-record executions are also timed with a
//! count buffer, as the title's mesh draws that carry one pass it through
//! (`draw.rs`, `counter`): whether the count is what makes the title's draws
//! cost about 1 µs against this bench's 0.31 µs (the performance plan's
//! A1/G-M6, G1; it is not: 0.21 µs). And with what else the title's draws
//! change between them (`draw.rs`, `set_root_view`): a root constant
//! buffer and a root buffer view, the view table, and all of it at once.
//! And through a guard amplification stage (the combined GPU plan's 1g,
//! system 2): each draw a direct `DispatchMesh(1, 1, 1)` of a one-thread
//! amplification program that reads the draw's record through a root view
//! moved to it, clamps its group count as the argument clamp does, charges a
//! lane budget with one atomic and launches the mesh program's groups. The
//! plan's go: at most 0.3 µs a draw.
//!
//! Needs a card with mesh shaders and the Windows SDK's `dxc.exe` (the
//! mesh program is compiled by it); run by name, no game needed:
//! `cargo test -p mudskipper-gpu --release -- --ignored mesh_call_cost --nocapture`

use std::path::PathBuf;

use windows::Win32::Foundation::{HANDLE, RECT};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::Interface;

use super::bare_cost::{buffer, heap, texture};
use crate::host::transition;

/// Mesh draws in a batch.
const CALLS: u32 = 10_000;
/// Bytes from one record to the next, as in the clamped scratch buffer the
/// host's batched executions read (`indirect/batch.rs`).
const STRIDE: u32 = 32;
const WIDTH: u32 = 2560;
const HEIGHT: u32 = 1440;
/// Root constants the programs declare: a large block, as the host's
/// translated programs carry their tables' offsets in theirs (with the
/// table the root signature's 64 dwords are nearly full).
const CONSTANTS: u32 = 48;
/// `D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH`.
const DISPATCH_MESH: i32 = 10;
/// Root constants a record of [`Call::RecordsWithConstants`] sets.
const RECORD_CONSTANTS: u32 = 16;
/// Bytes from one such record to the next: its constants, then the
/// dispatch's three counts, then a pad.
const CONSTANT_STRIDE: u32 = RECORD_CONSTANTS * 4 + 16;

/// One group of 32 threads giving one small triangle (about 180 pixels in
/// the middle of the target) that moves with two of the root constants,
/// and two pixel programs that read one texel through a table.
const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=48, b0), DescriptorTable(SRV(t0)), CBV(b1), SRV(t1)"
cbuffer Set : register(b0) { uint4 c[12]; };
cbuffer More : register(b1) { uint4 more; };
Texture2D<float4> image : register(t0);
StructuredBuffer<float4> extra : register(t1);
struct V { float4 at : SV_Position; };
[RootSignature(RS)]
[outputtopology("triangle")]
[numthreads(32, 1, 1)]
void tri(uint i : SV_GroupThreadID, out vertices V v[3], out indices uint3 t[1]) {
    SetMeshOutputCounts(3, 1);
    float shift = float(c[0].x & 1) * 0.001 + float(c[11].w & 1) * 0.001 + float(more.x & 1) * 0.001;
    if (i < 3) {
        float2 p = float2((i << 1) & 2, i & 2);
        v[i].at = float4(p * 0.02 - 0.01 + shift, 0.5, 1.0);
    }
    if (i == 0) {
        t[0] = uint3(0, 1, 2);
    }
}
[RootSignature(RS)]
float4 first(float4 at : SV_Position) : SV_Target {
    return image.Load(int3(0, 0, 0)) + extra[0] * 0.001;
}
[RootSignature(RS)]
float4 second(float4 at : SV_Position) : SV_Target {
    return 1.0 - image.Load(int3(0, 0, 0)) + extra[0] * 0.001;
}
#define RSG "RootConstants(num32BitConstants=48, b0), DescriptorTable(SRV(t0)), CBV(b1), SRV(t1), SRV(t2), UAV(u0)"
ByteAddressBuffer record : register(t2);
RWByteAddressBuffer budget : register(u0);
struct Payload { uint unused; };
groupshared Payload sent;
[RootSignature(RSG)]
[numthreads(1, 1, 1)]
void guard() {
    // The clamp of the mesh branch (indirect.rs): over 65,535 runs empty,
    // one-dimensional; then the list's lane budget.
    uint x = record.Load(0);
    x = x > 65535u ? 0u : x;
    uint was;
    budget.InterlockedAdd(0, x * 32u, was);
    if (was > (1u << 27)) x = 0u;
    sent.unused = 0u;
    DispatchMesh(x, 1, 1, sent);
}
[RootSignature(RSG)]
[outputtopology("triangle")]
[numthreads(32, 1, 1)]
void tri_g(uint i : SV_GroupThreadID, in payload Payload p, out vertices V v[3], out indices uint3 t[1]) {
    SetMeshOutputCounts(3, 1);
    float shift = float(c[0].x & 1) * 0.001 + float(c[11].w & 1) * 0.001 + float(more.x & 1) * 0.001 + float(p.unused);
    if (i < 3) {
        float2 q = float2((i << 1) & 2, i & 2);
        v[i].at = float4(q * 0.02 - 0.01 + shift, 0.5, 1.0);
    }
    if (i == 0) {
        t[0] = uint3(0, 1, 2);
    }
}
[RootSignature(RSG)]
float4 first_g(float4 at : SV_Position) : SV_Target {
    return image.Load(int3(0, 0, 0)) + extra[0] * 0.001;
}
[RootSignature(RSG)]
float4 second_g(float4 at : SV_Position) : SV_Target {
    return 1.0 - image.Load(int3(0, 0, 0)) + extra[0] * 0.001;
}
"#;

/// The newest `dxc.exe` of the Windows SDK, if any.
pub(super) fn dxc_tool() -> Option<PathBuf> {
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&kits)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path().join(r"x64\dxc.exe"))
        .filter(|p| p.exists())
        .collect();
    found.sort();
    found.pop()
}

/// [`SOURCE`]'s `entry` compiled for `profile` by `tool` (signed by the
/// SDK's `dxil.dll` beside it).
fn compiled(tool: &std::path::Path, entry: &str, profile: &str) -> Option<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!("mudskipper-call-cost-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let source = dir.join("calls.hlsl");
    std::fs::write(&source, SOURCE).ok()?;
    let out = dir.join(format!("{entry}.dxil"));
    let status = std::process::Command::new(tool)
        .args(["-nologo", "-T", profile, "-E", entry, "-Fo"])
        .arg(&out)
        .arg(&source)
        .status()
        .ok()?;
    let code = if status.success() { std::fs::read(&out).ok() } else { None };
    let _ = std::fs::remove_dir_all(&dir);
    code
}

/// How each draw of a batch is called.
#[derive(Clone, Copy, PartialEq)]
enum Call {
    /// `DispatchMesh(1, 1, 1)`.
    Direct,
    /// `ExecuteIndirect` of one record, the next record each time.
    OneRecord,
    /// One `ExecuteIndirect` of every record of the batch.
    AllRecords,
    /// One `ExecuteIndirect` of every record, each record setting
    /// [`RECORD_CONSTANTS`] root constants before its dispatch.
    RecordsWithConstants,
    /// [`Call::OneRecord`] with a count buffer: its own count (1) for every
    /// draw, read from the card's memory.
    OneRecordCounted,
    /// The same with every other count 0: half the records drawn, as about
    /// half the title's mesh records run empty.
    OneRecordCountedHalfEmpty,
    /// `DispatchMesh(1, 1, 1)` through the guard amplification stage, its
    /// root view moved to the next record each time.
    Guard,
}

/// What changes before every draw of a batch.
#[derive(Clone, Copy, PartialEq)]
enum Between {
    Nothing,
    /// The first 16 root constants, new values.
    Constants16,
    /// All 48 root constants, new values.
    Constants48,
    /// The pipeline: two alternate.
    Pipeline,
    /// All 48 root constants and the pipeline.
    Constants48AndPipeline,
    /// A timestamp before and after the draw, as measuring the card's
    /// time by command records them (`costs.rs`).
    Stamps,
    /// The root constant buffer and the root buffer view: two alternate.
    Views,
    /// The view table: two alternate.
    Table,
    /// All 48 root constants, the pipeline, the root views and the table.
    Everything,
}

#[repr(C, align(8))]
struct Sub<T>(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, T);

fn mesh_pipeline(device: &ID3D12Device, root: &ID3D12RootSignature, ms: &[u8], ps: &[u8]) -> Option<ID3D12PipelineState> {
    mesh_pipeline_with(device, root, &[], ms, ps)
}

/// [`mesh_pipeline`] with an amplification program (none when empty).
fn mesh_pipeline_with(device: &ID3D12Device, root: &ID3D12RootSignature, amp: &[u8], ms: &[u8], ps: &[u8]) -> Option<ID3D12PipelineState> {
    #[repr(C)]
    struct Stream {
        root: Sub<*mut std::ffi::c_void>,
        amp: Sub<D3D12_SHADER_BYTECODE>,
        ms: Sub<D3D12_SHADER_BYTECODE>,
        ps: Sub<D3D12_SHADER_BYTECODE>,
        blend: Sub<D3D12_BLEND_DESC>,
        mask: Sub<u32>,
        raster: Sub<D3D12_RASTERIZER_DESC>,
        depth: Sub<D3D12_DEPTH_STENCIL_DESC>,
        targets: Sub<D3D12_RT_FORMAT_ARRAY>,
        dsv: Sub<DXGI_FORMAT>,
        samples: Sub<DXGI_SAMPLE_DESC>,
    }
    let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE {
        pShaderBytecode: if bytes.is_empty() { std::ptr::null() } else { bytes.as_ptr().cast() },
        BytecodeLength: bytes.len(),
    };
    let mut blend = D3D12_BLEND_DESC::default();
    blend.RenderTarget[0].RenderTargetWriteMask = 0xf;
    let mut formats = [DXGI_FORMAT(0); 8];
    formats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    let mut stream = Stream {
        root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
        amp: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_AS, code(amp)),
        ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, code(ms)),
        ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, code(ps)),
        blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, blend),
        mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, u32::MAX),
        raster: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
            D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
        ),
        // Depth is tested and never written, as in `bare_cost`.
        depth: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL,
            D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ZERO,
                DepthFunc: D3D12_COMPARISON_FUNC_LESS_EQUAL,
                ..Default::default()
            },
        ),
        targets: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
            D3D12_RT_FORMAT_ARRAY {
                RTFormats: formats,
                NumRenderTargets: 1,
            },
        ),
        dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, DXGI_FORMAT_D32_FLOAT),
        samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }),
    };
    let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
        SizeInBytes: size_of::<Stream>(),
        pPipelineStateSubobjectStream: std::ptr::from_mut(&mut stream).cast(),
    };
    let device = device.cast::<ID3D12Device2>().ok()?;
    // SAFETY: the stream holds whole subobjects pointing at live data.
    unsafe { device.CreatePipelineState(&desc) }.ok()
}

/// What failed, by the line of this file.
trait Why<T> {
    fn why(self, line: u32) -> Result<T, String>;
}

impl<T> Why<T> for Option<T> {
    fn why(self, line: u32) -> Result<T, String> {
        self.ok_or_else(|| format!("call_cost.rs line {line}"))
    }
}

impl<T, E: std::fmt::Display> Why<T> for Result<T, E> {
    fn why(self, line: u32) -> Result<T, String> {
        self.map_err(|e| format!("call_cost.rs line {line}: {e}"))
    }
}

struct Rig {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList6,
    fence: ID3D12Fence,
    submitted: u64,
    event: HANDLE,
    root: ID3D12RootSignature,
    pipelines: [ID3D12PipelineState; 2],
    /// The guard stage's root signature and pipelines ([`Call::Guard`]).
    guard_root: ID3D12RootSignature,
    guard_pipelines: [ID3D12PipelineState; 2],
    /// Where the guard stage's budget word lies.
    budget: u64,
    signature: ID3D12CommandSignature,
    records: ID3D12Resource,
    constant_signature: ID3D12CommandSignature,
    constant_records: ID3D12Resource,
    /// The counts of [`Call::OneRecordCounted`] (all 1), then those of
    /// [`Call::OneRecordCountedHalfEmpty`] (1 and 0 in turn), a word each.
    counts: ID3D12Resource,
    per_draw: ID3D12QueryHeap,
    /// Kept alive: the views below name them.
    _kept: Vec<ID3D12Resource>,
    _target_heaps: [ID3D12DescriptorHeap; 2],
    heaps: [Option<ID3D12DescriptorHeap>; 2],
    /// Two view tables of the same texture.
    tables: [D3D12_GPU_DESCRIPTOR_HANDLE; 2],
    /// Two places in one buffer for the root constant buffer and view.
    views: [u64; 2],
    target: D3D12_CPU_DESCRIPTOR_HANDLE,
    depth_tested: D3D12_CPU_DESCRIPTOR_HANDLE,
    stamps: ID3D12QueryHeap,
    back: ID3D12Resource,
    card: String,
}

impl Rig {
    /// The default adapter; why not without one, on a software adapter,
    /// without mesh shaders or without `dxc.exe`.
    fn new() -> Result<Self, String> {
        let tool = dxc_tool().why(line!())?;
        let ms = compiled(&tool, "tri", "ms_6_5").why(line!())?;
        let ps = [compiled(&tool, "first", "ps_6_5").why(line!())?, compiled(&tool, "second", "ps_6_5").why(line!())?];
        let amp = compiled(&tool, "guard", "as_6_5").why(line!())?;
        let ms_g = compiled(&tool, "tri_g", "ms_6_5").why(line!())?;
        let ps_g = [compiled(&tool, "first_g", "ps_6_5").why(line!())?, compiled(&tool, "second_g", "ps_6_5").why(line!())?];
        // SAFETY: plain object creation on a device of our own; the views
        // are made in heaps that live as long as the rig.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).why(line!())?;
            let device = device.why(line!())?;
            let desc = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
                .and_then(|factory| factory.EnumAdapterByLuid::<IDXGIAdapter3>(device.GetAdapterLuid()))
                .why(line!())?
                .cast::<IDXGIAdapter1>()
                .why(line!())?
                .GetDesc1()
                .why(line!())?;
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                return Err("a software adapter".into());
            }
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
            device
                .CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS7,
                    std::ptr::from_mut(&mut options).cast(),
                    size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS7>() as u32,
                )
                .why(line!())?;
            if options.MeshShaderTier == D3D12_MESH_SHADER_TIER_NOT_SUPPORTED {
                return Err("no mesh shaders".into());
            }
            let card = String::from_utf16_lossy(&desc.Description)
                .trim_end_matches('\0')
                .to_owned();
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .why(line!())?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).why(line!())?;
            let list: ID3D12GraphicsCommandList6 = device
                .CreateCommandList::<_, _, ID3D12GraphicsCommandList>(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .why(line!())?
                .cast()
                .why(line!())?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).why(line!())?;
            let event = CreateEventW(None, false, false, None).why(line!())?;

            let root: ID3D12RootSignature = device.CreateRootSignature(0, &ms[..]).why(line!())?;
            let pipelines = [
                mesh_pipeline(&device, &root, &ms, &ps[0]).why(line!())?,
                mesh_pipeline(&device, &root, &ms, &ps[1]).why(line!())?,
            ];
            let guard_root: ID3D12RootSignature = device.CreateRootSignature(0, &amp[..]).why(line!())?;
            let guard_pipelines = [
                mesh_pipeline_with(&device, &guard_root, &amp, &ms_g, &ps_g[0]).why(line!())?,
                mesh_pipeline_with(&device, &guard_root, &amp, &ms_g, &ps_g[1]).why(line!())?,
            ];
            let budget = buffer(
                &device,
                256,
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            );
            let argument = D3D12_INDIRECT_ARGUMENT_DESC {
                Type: D3D12_INDIRECT_ARGUMENT_TYPE(DISPATCH_MESH),
                ..Default::default()
            };
            let mut signature: Option<ID3D12CommandSignature> = None;
            device
                .CreateCommandSignature(
                    &D3D12_COMMAND_SIGNATURE_DESC {
                        ByteStride: STRIDE,
                        NumArgumentDescs: 1,
                        pArgumentDescs: &argument,
                        NodeMask: 0,
                    },
                    None::<&ID3D12RootSignature>,
                    &mut signature,
                )
                .why(line!())?;
            let signature = signature.why(line!())?;
            let arguments = [
                D3D12_INDIRECT_ARGUMENT_DESC {
                    Type: D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT,
                    Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                        Constant: D3D12_INDIRECT_ARGUMENT_DESC_0_1 {
                            RootParameterIndex: 0,
                            DestOffsetIn32BitValues: 0,
                            Num32BitValuesToSet: RECORD_CONSTANTS,
                        },
                    },
                },
                D3D12_INDIRECT_ARGUMENT_DESC {
                    Type: D3D12_INDIRECT_ARGUMENT_TYPE(DISPATCH_MESH),
                    ..Default::default()
                },
            ];
            let mut constant_signature: Option<ID3D12CommandSignature> = None;
            device
                .CreateCommandSignature(
                    &D3D12_COMMAND_SIGNATURE_DESC {
                        ByteStride: CONSTANT_STRIDE,
                        NumArgumentDescs: arguments.len() as u32,
                        pArgumentDescs: arguments.as_ptr(),
                        NodeMask: 0,
                    },
                    &root,
                    &mut constant_signature,
                )
                .why(line!())?;
            let constant_signature = constant_signature.why(line!())?;

            // The records, each `(1, 1, 1)`, written into an upload buffer
            // and copied to the card's memory by the first list.
            let bytes = u64::from(CALLS * STRIDE);
            let records = buffer(
                &device,
                bytes,
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            let staging = buffer(
                &device,
                bytes,
                D3D12_HEAP_TYPE_UPLOAD,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            );
            let mut data = std::ptr::null_mut();
            staging.Map(0, None, Some(&mut data)).why(line!())?;
            let words = std::slice::from_raw_parts_mut(data.cast::<u32>(), (bytes / 4) as usize);
            for (i, word) in words.iter_mut().enumerate() {
                *word = u32::from(i % (STRIDE as usize / 4) < 3);
            }
            staging.Unmap(0, None);
            // Records with constants: new even values each (the triangle
            // stays put), then `(1, 1, 1)`.
            let constant_bytes = u64::from(CALLS * CONSTANT_STRIDE);
            let constant_records = buffer(
                &device,
                constant_bytes,
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            let constant_staging = buffer(
                &device,
                constant_bytes,
                D3D12_HEAP_TYPE_UPLOAD,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            );
            constant_staging.Map(0, None, Some(&mut data)).why(line!())?;
            let words = std::slice::from_raw_parts_mut(data.cast::<u32>(), (constant_bytes / 4) as usize);
            let per = (CONSTANT_STRIDE / 4) as usize;
            for (i, word) in words.iter_mut().enumerate() {
                let (record, at) = (i / per, i % per);
                *word = match at {
                    at if at < RECORD_CONSTANTS as usize => (record * 2) as u32,
                    at if at < RECORD_CONSTANTS as usize + 3 => 1,
                    _ => 0,
                };
            }
            constant_staging.Unmap(0, None);
            let count_bytes = u64::from(2 * CALLS * 4);
            let counts = buffer(
                &device,
                count_bytes,
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            let count_staging = buffer(
                &device,
                count_bytes,
                D3D12_HEAP_TYPE_UPLOAD,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            );
            count_staging.Map(0, None, Some(&mut data)).why(line!())?;
            let words = std::slice::from_raw_parts_mut(data.cast::<u32>(), (count_bytes / 4) as usize);
            for (i, word) in words.iter_mut().enumerate() {
                *word = if i < CALLS as usize { 1 } else { u32::from(i % 2 == 0) };
            }
            count_staging.Unmap(0, None);
            let mut per_draw: Option<ID3D12QueryHeap> = None;
            device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC {
                        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                        Count: 2 * CALLS,
                        NodeMask: 0,
                    },
                    &mut per_draw,
                )
                .why(line!())?;
            let per_draw = per_draw.why(line!())?;

            let size = (WIDTH, HEIGHT);
            let colour = texture(
                &device,
                size,
                DXGI_FORMAT_R8G8B8A8_UNORM,
                D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            );
            let depth = texture(
                &device,
                size,
                DXGI_FORMAT_D32_FLOAT,
                D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                D3D12_RESOURCE_STATE_DEPTH_WRITE,
            );
            let image = texture(
                &device,
                (4, 4),
                DXGI_FORMAT_R8G8B8A8_UNORM,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            );
            let back = buffer(
                &device,
                16,
                D3D12_HEAP_TYPE_READBACK,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            let mut stamps: Option<ID3D12QueryHeap> = None;
            device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC {
                        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                        Count: 2,
                        NodeMask: 0,
                    },
                    &mut stamps,
                )
                .why(line!())?;
            let stamps = stamps.why(line!())?;

            let rtvs = heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1, false);
            let target = rtvs.GetCPUDescriptorHandleForHeapStart();
            device.CreateRenderTargetView(&colour, None, target);
            let dsvs = heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 2, false);
            let dsv_step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_DSV) as usize;
            let depth_written = dsvs.GetCPUDescriptorHandleForHeapStart();
            let mut depth_tested = depth_written;
            depth_tested.ptr += dsv_step;
            device.CreateDepthStencilView(&depth, None, depth_written);
            let tested = D3D12_DEPTH_STENCIL_VIEW_DESC {
                Format: DXGI_FORMAT_D32_FLOAT,
                ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
                Flags: D3D12_DSV_FLAG_READ_ONLY_DEPTH,
                ..Default::default()
            };
            device.CreateDepthStencilView(&depth, Some(&tested), depth_tested);
            let views = heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2, true);
            let samplers = heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, 1, true);
            let view_step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            let mut tables = [views.GetGPUDescriptorHandleForHeapStart(); 2];
            tables[1].ptr += u64::from(view_step);
            for n in 0..2 {
                let mut at = views.GetCPUDescriptorHandleForHeapStart();
                at.ptr += n * view_step as usize;
                device.CreateShaderResourceView(&image, None, at);
            }
            // (Zeroed at creation: what is read is not what is measured.)
            let more = buffer(
                &device,
                512,
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            );
            let more_at = more.GetGPUVirtualAddress();

            list.ClearRenderTargetView(target, &[0.0; 4], None);
            list.ClearDepthStencilView(depth_written, D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None);
            list.CopyBufferRegion(&records, 0, &staging, 0, bytes);
            list.CopyBufferRegion(&constant_records, 0, &constant_staging, 0, constant_bytes);
            list.CopyBufferRegion(&counts, 0, &count_staging, 0, count_bytes);
            list.ResourceBarrier(&[
                transition(&counts, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT),
                // (Read by the guard stage through a root view too.)
                transition(
                    &records,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATES(
                        D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT.0 | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0,
                    ),
                ),
                transition(
                    &constant_records,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
                ),
            ]);
            let mut rig = Rig {
                queue,
                allocator,
                list,
                fence,
                submitted: 0,
                event,
                root,
                pipelines,
                guard_root,
                guard_pipelines,
                budget: budget.GetGPUVirtualAddress(),
                signature,
                records,
                constant_signature,
                constant_records,
                counts,
                per_draw,
                _kept: vec![colour, depth, image, staging, constant_staging, count_staging, more, budget],
                _target_heaps: [rtvs, dsvs],
                heaps: [Some(views), Some(samplers)],
                tables,
                views: [more_at, more_at + 256],
                target,
                depth_tested,
                stamps,
                back,
                card,
            };
            rig.finish();
            Ok(rig)
        }
    }

    /// Closes the open list, runs it, waits for the card and opens the list
    /// again.
    fn finish(&mut self) {
        self.submitted += 1;
        // SAFETY: our list, queue and fence; the allocator is reset only
        // after the card finished everything recorded from it.
        unsafe {
            self.list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(self.list.cast().unwrap())]);
            self.queue.Signal(&self.fence, self.submitted).unwrap();
            self.fence.SetEventOnCompletion(self.submitted, self.event).unwrap();
            WaitForSingleObject(self.event, INFINITE);
            self.allocator.Reset().unwrap();
            self.list.Reset(&self.allocator, None).unwrap();
        }
    }

    /// One batch of [`CALLS`] mesh draws called as `call`, with `between`
    /// recorded before every draw: the microseconds a draw took on the
    /// card, and the milliseconds recording took.
    fn batch(&mut self, call: Call, between: Between) -> (f64, f64) {
        let l = self.list.clone();
        let started = std::time::Instant::now();
        let mut values = [0u32; CONSTANTS as usize];
        // SAFETY: an open list with everything a draw needs set before the
        // first; our query heap, records and read-back buffer; live views.
        unsafe {
            l.EndQuery(&self.stamps, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            l.SetDescriptorHeaps(&self.heaps);
            let guard = call == Call::Guard;
            let pipelines = if guard { &self.guard_pipelines } else { &self.pipelines };
            l.SetGraphicsRootSignature(if guard { &self.guard_root } else { &self.root });
            l.SetPipelineState(&pipelines[0]);
            if guard {
                l.SetGraphicsRootShaderResourceView(4, self.records.GetGPUVirtualAddress());
                l.SetGraphicsRootUnorderedAccessView(5, self.budget);
            }
            l.SetGraphicsRoot32BitConstants(0, CONSTANTS, values.as_ptr().cast(), 0);
            l.SetGraphicsRootDescriptorTable(1, self.tables[0]);
            l.SetGraphicsRootConstantBufferView(2, self.views[0]);
            l.SetGraphicsRootShaderResourceView(3, self.views[0]);
            l.OMSetRenderTargets(1, Some(&self.target), false, Some(&self.depth_tested));
            l.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: WIDTH as f32,
                Height: HEIGHT as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            l.RSSetScissorRects(&[RECT {
                left: 0,
                top: 0,
                right: WIDTH as i32,
                bottom: HEIGHT as i32,
            }]);
            if call == Call::AllRecords {
                l.ExecuteIndirect(&self.signature, CALLS, &self.records, 0, None, 0);
            } else if call == Call::RecordsWithConstants {
                l.ExecuteIndirect(&self.constant_signature, CALLS, &self.constant_records, 0, None, 0);
            } else {
                for n in 0..CALLS {
                    let odd = (n % 2) as usize;
                    // New even values every draw: the triangle stays put.
                    let changed = match between {
                        Between::Nothing | Between::Pipeline | Between::Stamps | Between::Views | Between::Table => 0,
                        Between::Constants16 => 16,
                        Between::Constants48 | Between::Constants48AndPipeline | Between::Everything => CONSTANTS,
                    };
                    if changed > 0 {
                        for v in &mut values[..changed as usize] {
                            *v = v.wrapping_add(2);
                        }
                        l.SetGraphicsRoot32BitConstants(0, changed, values.as_ptr().cast(), 0);
                    }
                    if matches!(between, Between::Pipeline | Between::Constants48AndPipeline | Between::Everything) {
                        l.SetPipelineState(&pipelines[odd]);
                    }
                    // (Each draw has the other of the two from the draw
                    // before; the first, the other of those set above.)
                    if matches!(between, Between::Views | Between::Everything) {
                        l.SetGraphicsRootConstantBufferView(2, self.views[1 - odd]);
                        l.SetGraphicsRootShaderResourceView(3, self.views[1 - odd]);
                    }
                    if matches!(between, Between::Table | Between::Everything) {
                        l.SetGraphicsRootDescriptorTable(1, self.tables[1 - odd]);
                    }
                    let stamps = between == Between::Stamps;
                    if stamps {
                        l.EndQuery(&self.per_draw, D3D12_QUERY_TYPE_TIMESTAMP, 2 * n);
                    }
                    match call {
                        Call::Direct => l.DispatchMesh(1, 1, 1),
                        Call::Guard => {
                            l.SetGraphicsRootShaderResourceView(4, self.records.GetGPUVirtualAddress() + u64::from(n * STRIDE));
                            l.DispatchMesh(1, 1, 1);
                        }
                        Call::OneRecord => {
                            l.ExecuteIndirect(&self.signature, 1, &self.records, u64::from(n * STRIDE), None, 0);
                        }
                        Call::OneRecordCounted | Call::OneRecordCountedHalfEmpty => {
                            let first = if call == Call::OneRecordCounted { 0 } else { CALLS };
                            l.ExecuteIndirect(
                                &self.signature,
                                1,
                                &self.records,
                                u64::from(n * STRIDE),
                                &self.counts,
                                u64::from((first + n) * 4),
                            );
                        }
                        Call::AllRecords | Call::RecordsWithConstants => unreachable!(),
                    }
                    if stamps {
                        l.EndQuery(&self.per_draw, D3D12_QUERY_TYPE_TIMESTAMP, 2 * n + 1);
                    }
                }
            }
            l.EndQuery(&self.stamps, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            l.ResolveQueryData(&self.stamps, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &self.back, 0);
        }
        let recording = started.elapsed().as_secs_f64() * 1e3;
        self.finish();
        let mut data = std::ptr::null_mut();
        let range = D3D12_RANGE { Begin: 0, End: 16 };
        // SAFETY: a read-back buffer the finished list resolved two
        // timestamps into.
        let ticks = unsafe {
            self.back.Map(0, Some(&range), Some(&mut data)).unwrap();
            let stamps = std::slice::from_raw_parts(data.cast::<u64>(), 2).to_vec();
            self.back.Unmap(0, None);
            stamps[1].saturating_sub(stamps[0])
        };
        // SAFETY: a plain query of our queue.
        let frequency = unsafe { self.queue.GetTimestampFrequency() }.unwrap_or(1).max(1);
        (ticks as f64 * 1e6 / frequency as f64 / f64::from(CALLS), recording)
    }
}

#[test]
#[ignore = "a measurement on the card: run it by name with --ignored --nocapture"]
fn mesh_call_cost() {
    let mut rig = match Rig::new() {
        Ok(rig) => rig,
        Err(why) => {
            eprintln!("skipped (no hardware adapter with mesh shaders, or no dxc.exe in the Windows SDK): {why}");
            return;
        }
    };
    eprintln!(
        "mesh call cost on {}: {CALLS} mesh draws of one group and one small triangle into {WIDTH}x{HEIGHT}, three batches each",
        rig.card
    );
    // The first batch pays for whatever the driver does at first use.
    rig.batch(Call::OneRecord, Between::Nothing);
    let variants = [
        ("(a) direct DispatchMesh, nothing between", Call::Direct, Between::Nothing),
        ("(b) one-record ExecuteIndirect, nothing between", Call::OneRecord, Between::Nothing),
        ("(c) one ExecuteIndirect of every record", Call::AllRecords, Between::Nothing),
        ("(d) direct, 16 root constants changed every draw", Call::Direct, Between::Constants16),
        ("(e) one-record, 16 root constants changed every draw", Call::OneRecord, Between::Constants16),
        ("(f) direct, 48 root constants changed every draw", Call::Direct, Between::Constants48),
        ("(g) one-record, 48 root constants changed every draw", Call::OneRecord, Between::Constants48),
        ("(h) direct, another pipeline every draw", Call::Direct, Between::Pipeline),
        ("(i) one-record, another pipeline every draw", Call::OneRecord, Between::Pipeline),
        ("(j) one-record, 48 constants and another pipeline every draw", Call::OneRecord, Between::Constants48AndPipeline),
        ("(k) direct, a timestamp before and after every draw", Call::Direct, Between::Stamps),
        ("(l) one-record, a timestamp before and after every draw", Call::OneRecord, Between::Stamps),
        ("(m) one ExecuteIndirect of every record, each setting 16 root constants", Call::RecordsWithConstants, Between::Nothing),
        ("(n) one-record with a count buffer (count 1), nothing between", Call::OneRecordCounted, Between::Nothing),
        ("(o) one-record with a count buffer, every other count 0", Call::OneRecordCountedHalfEmpty, Between::Nothing),
        (
            "(p) one-record with a count buffer, 48 constants and another pipeline every draw",
            Call::OneRecordCounted,
            Between::Constants48AndPipeline,
        ),
        ("(q) one-record with a count buffer, a timestamp before and after every draw", Call::OneRecordCounted, Between::Stamps),
        ("(r) one-record, a root constant buffer and root view changed every draw", Call::OneRecord, Between::Views),
        ("(s) one-record, another view table every draw", Call::OneRecord, Between::Table),
        ("(t) direct, constants, pipeline, root views and table every draw", Call::Direct, Between::Everything),
        ("(u) one-record, constants, pipeline, root views and table every draw", Call::OneRecord, Between::Everything),
        (
            "(v) one-record with a count buffer, constants, pipeline, root views and table every draw",
            Call::OneRecordCounted,
            Between::Everything,
        ),
        ("(w) guard stage, its root view moved every draw", Call::Guard, Between::Nothing),
        ("(x) guard stage, 48 constants and another pipeline every draw", Call::Guard, Between::Constants48AndPipeline),
        ("(y) guard stage, constants, pipeline, root views and table every draw", Call::Guard, Between::Everything),
    ];
    let mut least = Vec::new();
    for (name, call, between) in variants {
        let mut runs: Vec<(f64, f64)> = (0..3).map(|_| rig.batch(call, between)).collect();
        runs.sort_by(|a, b| a.0.total_cmp(&b.0));
        eprintln!(
            "{name}: {:.2} microseconds a draw on the card (the three: {:.2}, {:.2}, {:.2}); recording took {:.1} ms",
            runs[0].0, runs[0].0, runs[1].0, runs[2].0, runs[0].1
        );
        least.push(runs[0].0);
    }
    assert!(least.iter().all(|us| us.is_finite() && *us > 0.0), "the card gave no time for a batch");
}
