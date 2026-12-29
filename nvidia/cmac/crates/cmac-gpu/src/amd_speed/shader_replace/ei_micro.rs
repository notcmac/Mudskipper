//! p08-a1, the AMD speed plan's place 8 micro-test (2026-12-26): does a multi-record mesh
//! `ExecuteIndirect` pay on RDNA 3, root-argument forms and the gather + barrier included?
//! It gates p08-s7 (`CMAC_AMD_EI_MERGE`, round 2): "root-argument form + gather <= 0.5x of
//! today at runs of 4-16".
//!
//! Standalone: test code only (`#[cfg(test)]`), so the exe holds none of it and nothing the
//! engine records changes on any card. It runs on a device of its own, on the first AMD
//! (0x1002) adapter only; on a PC without one it skips. It uses the card, so it is `#[ignore]`;
//! run it by hand (only after the shader-save flight, lanes.md row 11), with the Windows SDK's
//! dxc (or the one `DXC` names):
//! `cargo test -p cmac-gpu --lib ei_micro -- --ignored --nocapture`.
//!
//! What it times, each way on the same 4096 near-empty mesh draws (one tiny triangle each, 16
//! root words read by the mesh and pixel stages), cut into runs of 1-64 draws by a pipeline
//! change (two equal pipelines, alternated, as a real run ends):
//! - `direct`: root constants + `DispatchMesh` per draw (a reference);
//! - `today`: root constants + a one-record `ExecuteIndirect` per draw, as `draw.rs` records a
//!   mesh draw today (`host_signature`, no root arguments);
//! - `merged-k`: one `ExecuteIndirect` per run whose records carry the 16 words as root
//!   constants (`CONSTANT` + `DISPATCH_MESH`, 76 bytes a record);
//! - `merged-c` / `merged-s`: the same with a root CBV / root SRV address a record (20 bytes), the
//!   words in a per-draw block.
//!
//! Every merged way first runs the gather pass the merge would need: one compute dispatch that
//! reads each draw's words and arguments from a scattered source and writes the records (and the
//! blocks), then the barrier to indirect-argument (and constant / shader-resource) state. Its
//! time is reported apart and added to the merged total. Each way's picture is read back and
//! must equal `today`'s, byte for byte, so a merged form that drew something else fails.
//!
//! Lines: `ei micro: <way> run R: cpu C us/draw, card D us/draw, gather G us/draw, total T
//! us/draw, vs today X` for every way and run, then `ei micro verdict: ...` with the gate.

use windows::Win32::Foundation::{CloseHandle, RECT, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

/// Waste hunt item 3: the added rows (pipeline classes, the real record shape, the empty share,
/// compaction), in a `#[ignore]` test of their own.
mod classes;

/// AMD's PCI vendor id: the only vendor the micro-test runs on.
const AMD: u32 = 0x1002;
/// Root words a draw sets (the translator's user data is 12 or more).
const WORDS: u32 = 16;
/// Draws in one timed section (a power of two: the gather's scatter is a mask).
const DRAWS: u32 = 4096;
/// Run lengths: draws between two pipeline changes.
const RUNS: [u32; 7] = [1, 2, 4, 8, 16, 32, 64];
/// The run lengths the gate reads (PLAN.md p08-s7: "at runs of 4-16").
const GATE_RUNS: [u32; 3] = [4, 8, 16];
/// The gate: merged + gather at most this share of today's card time.
const GATE_RATIO: f64 = 0.5;
/// Timed repeats of each section; the median is reported.
const REPS: usize = 7;
/// Bytes of one draw in the gather's source: 16 words, 3 mesh arguments, 1 spare.
const SOURCE_BYTES: u32 = 80;
/// The scatter: draw `i` reads source `(i * SCATTER) % DRAWS` (odd, so every source once).
const SCATTER: u32 = 1597;
/// The render target's side, in pixels.
const SIDE: u32 = 128;

/// The first AMD adapter among `vendors` (in DXGI's order); none: the test skips. Nothing
/// runs on another vendor's card.
fn pick(vendors: &[u32]) -> Option<usize> {
    vendors.iter().position(|&v| v == AMD)
}

/// One way to record the section's draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Direct,
    Today,
    MergedK,
    MergedC,
    MergedS,
}

impl Way {
    const ALL: [Way; 5] = [Way::Direct, Way::Today, Way::MergedK, Way::MergedC, Way::MergedS];

    fn name(self) -> &'static str {
        match self {
            Way::Direct => "direct",
            Way::Today => "today",
            Way::MergedK => "merged-k",
            Way::MergedC => "merged-c",
            Way::MergedS => "merged-s",
        }
    }

    fn merged(self) -> bool {
        matches!(self, Way::MergedK | Way::MergedC | Way::MergedS)
    }

    /// The shaders' form: 0 root constants, 1 root CBV, 2 root SRV.
    fn form(self) -> u32 {
        match self {
            Way::MergedC => 1,
            Way::MergedS => 2,
            _ => 0,
        }
    }

    /// Bytes of one indirect record (0: no indirect call).
    fn stride(self) -> u32 {
        match self {
            Way::Direct => 0,
            Way::Today => 12,
            Way::MergedK => WORDS * 4 + 12,
            Way::MergedC | Way::MergedS => 8 + 12,
        }
    }

    /// Bytes of one draw's block (a CBV's must be 256-aligned).
    fn block(self) -> u32 {
        match self {
            Way::MergedC => 256,
            Way::MergedS => WORDS * 4,
            _ => 0,
        }
    }
}

/// The median of `v` (0 for none).
fn median(v: &mut [f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

/// One way at one run length, per draw, in microseconds (medians).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Row {
    way: Way,
    run: u32,
    cpu: f64,
    card: f64,
    gather: f64,
}

impl Row {
    fn total(&self) -> f64 {
        self.card + self.gather
    }
}

/// `row`'s total over today's card time at the same run length.
fn ratio(rows: &[Row], row: &Row) -> Option<f64> {
    let today = rows.iter().find(|r| r.way == Way::Today && r.run == row.run)?;
    (today.card > 0.0).then(|| row.total() / today.card)
}

/// A merged form's worst ratio over the gate's run lengths, and whether it passes (every gate
/// run measured and at most [`GATE_RATIO`]).
fn form_gate(rows: &[Row], way: Way) -> (Option<f64>, bool) {
    let mut worst: Option<f64> = None;
    for run in GATE_RUNS {
        let Some(row) = rows.iter().find(|r| r.way == way && r.run == run) else { return (worst, false) };
        let Some(x) = ratio(rows, row) else { return (worst, false) };
        worst = Some(worst.map_or(x, |w: f64| w.max(x)));
    }
    (worst, worst.is_some_and(|w| w <= GATE_RATIO))
}

fn line(rows: &[Row], row: &Row) -> String {
    let vs = ratio(rows, row).map_or_else(|| "-".to_owned(), |x| format!("{x:.2}x"));
    format!(
        "ei micro: {} run {}: cpu {:.3} us/draw, card {:.3} us/draw, gather {:.3} us/draw, total {:.3} us/draw, vs today {vs}",
        row.way.name(),
        row.run,
        row.cpu,
        row.card,
        row.gather,
        row.total()
    )
}

/// The verdict: each root-argument form's worst ratio at runs 4-16, and the p08-s7 gate (open
/// when any form passes).
fn verdict_line(rows: &[Row], same_picture: bool) -> String {
    let mut open = false;
    let mut parts = Vec::new();
    for way in [Way::MergedK, Way::MergedC, Way::MergedS] {
        let (worst, pass) = form_gate(rows, way);
        let pass = pass && same_picture;
        open |= pass;
        let worst = worst.map_or_else(|| "-".to_owned(), |w| format!("{w:.2}x"));
        parts.push(format!("{} worst {worst} {}", way.name(), if pass { "pass" } else { "fail" }));
    }
    format!(
        "ei micro verdict: {}; picture {}; p08-s7 gate (<= {GATE_RATIO}x at runs 4-16) {}",
        parts.join(", "),
        if same_picture { "same" } else { "DIFFERS" },
        if open { "open" } else { "closed" }
    )
}

/// Draw `i`'s 16 words and its source index (the gather's scatter, which `today` follows too,
/// so every way draws the same triangles in the same order).
fn words(i: u32) -> [u32; WORDS as usize] {
    let s = i.wrapping_mul(SCATTER) & (DRAWS - 1);
    let mut w = [0u32; WORDS as usize];
    w[0] = s;
    for (k, x) in w.iter_mut().enumerate().skip(1) {
        *x = s.wrapping_mul(0x9e37_79b9).rotate_left(k as u32) ^ (k as u32).wrapping_mul(0x85eb_ca6b);
    }
    w
}

/// The source buffer's bytes: draw source `s` at `s * SOURCE_BYTES`, its words then the mesh
/// arguments (1, 1, 1). Source `s` holds the words of the draw that reads it.
fn source_words() -> Vec<u32> {
    let per = (SOURCE_BYTES / 4) as usize;
    let mut v = vec![0u32; per * DRAWS as usize];
    for i in 0..DRAWS {
        let w = words(i);
        let at = w[0] as usize * per;
        v[at..at + WORDS as usize].copy_from_slice(&w);
        v[at + WORDS as usize..at + WORDS as usize + 3].copy_from_slice(&[1, 1, 1]);
    }
    v
}

const PROGRAM: &str = r#"
#if FORM == 2
StructuredBuffer<uint4> ks : register(t0);
#define W(i) ks[i]
#elif FORM == 1
cbuffer C : register(b1) { uint4 w[4]; };
#define W(i) w[i]
#else
cbuffer R : register(b0) { uint4 w[4]; };
#define W(i) w[i]
#endif
struct V { float4 p : SV_Position; nointerpolation uint4 c : COLOR0; };
[outputtopology("triangle")]
[numthreads(32, 1, 1)]
void ms(uint t : SV_GroupThreadID, out vertices V v[3], out indices uint3 tri[1]) {
    uint4 a = W(0);
    SetMeshOutputCounts(3, 1);
    if (t < 3) {
        float2 o = float2(a.x & 63u, (a.x >> 6) & 63u) / 32.0 - 1.0;
        float2 d = float2(t == 1 ? 0.05 : 0.0, t == 2 ? 0.05 : 0.0);
        V x;
        x.p = float4(o + d, 0.5, 1.0);
        x.c = a ^ W(1) ^ W(2) ^ W(3);
        v[t] = x;
    }
    if (t == 0) { tri[0] = uint3(0, 1, 2); }
}
float4 ps(V i) : SV_Target { return float4(i.c & 255u) / 255.0; }
"#;

const GATHER: &str = r#"
RWByteAddressBuffer rec : register(u0);
ByteAddressBuffer src : register(t0);
RWByteAddressBuffer blk : register(u1);
cbuffer G : register(b0) { uint form; uint count; uint recStride; uint blkStride; uint blkLo; uint blkHi; uint scatter; uint spare; };
[numthreads(64, 1, 1)]
void cs(uint i : SV_DispatchThreadID) {
    if (i >= count) return;
    uint s = ((i * scatter) & (count - 1)) * 80;
    uint4 a = src.Load4(s), b = src.Load4(s + 16), c = src.Load4(s + 32), d = src.Load4(s + 48);
    uint3 m = src.Load3(s + 64);
    uint o = i * recStride;
    if (form == 0) {
        rec.Store4(o, a); rec.Store4(o + 16, b); rec.Store4(o + 32, c); rec.Store4(o + 48, d);
        rec.Store3(o + 64, m);
    } else {
        uint bo = i * blkStride;
        blk.Store4(bo, a); blk.Store4(bo + 16, b); blk.Store4(bo + 32, c); blk.Store4(bo + 48, d);
        uint lo = blkLo + bo;
        rec.Store2(o, uint2(lo, blkHi + (lo < blkLo ? 1u : 0u)));
        rec.Store3(o + 8, m);
    }
}
"#;

/// The dxc to run: the one `DXC` names, else the newest Windows Kits x64 one, else `dxc`.
fn dxc() -> std::path::PathBuf {
    if let Some(named) = std::env::var_os("DXC") {
        return named.into();
    }
    let kits = std::path::Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut found: Vec<std::path::PathBuf> = std::fs::read_dir(kits)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("x64").join("dxc.exe"))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop().unwrap_or_else(|| "dxc".into())
}

/// `source`'s `entry` as DXIL for `profile`, with `FORM` defined as `form`.
fn compile(source: &str, entry: &str, profile: &str, form: u32) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("cmac-ei-micro-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join(format!("{entry}-{form}.hlsl"));
    let output = dir.join(format!("{entry}-{form}.dxil"));
    std::fs::write(&input, source).unwrap();
    let ran = std::process::Command::new(dxc())
        .args(["-nologo", "-O3", "-T", profile, "-E", entry])
        .arg("-D")
        .arg(format!("FORM={form}"))
        .arg("-Fo")
        .arg(&output)
        .arg(&input)
        .output()
        .expect("dxc did not start: name it in DXC");
    assert!(ran.status.success(), "dxc {entry} {profile}: {}", String::from_utf8_lossy(&ran.stderr));
    std::fs::read(&output).unwrap()
}

/// A stream subobject: its type, then its description, pointer-aligned.
#[repr(C, align(8))]
struct Sub<T>(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, T);

#[repr(C)]
struct MeshStream {
    root: Sub<*mut std::ffi::c_void>,
    ms: Sub<D3D12_SHADER_BYTECODE>,
    ps: Sub<D3D12_SHADER_BYTECODE>,
    blend: Sub<D3D12_BLEND_DESC>,
    mask: Sub<u32>,
    raster: Sub<D3D12_RASTERIZER_DESC>,
    depth: Sub<D3D12_DEPTH_STENCIL_DESC>,
    targets: Sub<D3D12_RT_FORMAT_ARRAY>,
    dsv: Sub<DXGI_FORMAT>,
    samples: Sub<DXGI_SAMPLE_DESC>,
    topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
}

fn code(bytes: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() }
}

fn buffer(d: &ID3D12Device, len: u64, heap: D3D12_HEAP_TYPE, uav: bool, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: len,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let props = D3D12_HEAP_PROPERTIES { Type: heap, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: initialized descriptions; the out pointer lives through the call.
    unsafe { d.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).unwrap() };
    made.unwrap()
}

fn upload(d: &ID3D12Device, words: &[u32]) -> ID3D12Resource {
    let b = buffer(d, (words.len() * 4) as u64, D3D12_HEAP_TYPE_UPLOAD, false, D3D12_RESOURCE_STATE_GENERIC_READ);
    let mut mapped = std::ptr::null_mut();
    // SAFETY: an upload buffer of exactly `words`' bytes.
    unsafe {
        b.Map(0, None, Some(&mut mapped)).unwrap();
        std::ptr::copy_nonoverlapping(words.as_ptr(), mapped.cast::<u32>(), words.len());
        b.Unmap(0, None);
    }
    b
}

fn root_signature(d: &ID3D12Device, params: &[D3D12_ROOT_PARAMETER]) -> ID3D12RootSignature {
    crate::host::root_signature_from_params(d, params).unwrap()
}

fn signature(d: &ID3D12Device, stride: u32, args: &[D3D12_INDIRECT_ARGUMENT_DESC], root: Option<&ID3D12RootSignature>) -> ID3D12CommandSignature {
    let desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: stride,
        NumArgumentDescs: args.len() as u32,
        pArgumentDescs: args.as_ptr(),
        NodeMask: 0,
    };
    let mut made: Option<ID3D12CommandSignature> = None;
    // SAFETY: an initialized description; the root signature lives through the call.
    unsafe { d.CreateCommandSignature(&desc, root, &mut made).unwrap() };
    made.unwrap()
}

fn mesh_arg() -> D3D12_INDIRECT_ARGUMENT_DESC {
    D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH, ..Default::default() }
}

/// The section's timestamps: before the gather, after its barrier, after the draws.
const QUERIES: u32 = 3;

struct Bench {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    ticks: f64,
    root: ID3D12RootSignature,
    gather_root: ID3D12RootSignature,
    /// Two equal pipelines per form (alternated at each run's start).
    psos: Vec<[ID3D12PipelineState; 2]>,
    gather: ID3D12PipelineState,
    plain: ID3D12CommandSignature,
    sig_k: ID3D12CommandSignature,
    sig_c: ID3D12CommandSignature,
    sig_s: ID3D12CommandSignature,
    target: ID3D12Resource,
    rtvs: ID3D12DescriptorHeap,
    args: ID3D12Resource,
    source: ID3D12Resource,
    records: ID3D12Resource,
    blocks: ID3D12Resource,
    queries: ID3D12QueryHeap,
    stamps: ID3D12Resource,
    picture: ID3D12Resource,
    fence: ID3D12Fence,
    fenced: std::cell::Cell<u64>,
}

impl Bench {
    /// On the first AMD adapter with mesh shaders; none (the test skips) elsewhere.
    fn new() -> Option<Bench> {
        // SAFETY: plain DXGI enumeration; the adapters live through the loop.
        let adapters: Vec<IDXGIAdapter1> = unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            (0..).map_while(|i| factory.EnumAdapters1(i).ok()).collect()
        };
        // SAFETY: a live adapter.
        let vendors: Vec<u32> = adapters.iter().map(|a| unsafe { a.GetDesc1() }.map_or(0, |d| d.VendorId)).collect();
        let Some(at) = pick(&vendors) else {
            eprintln!("ei micro: skipped, no AMD adapter (vendors {vendors:x?})");
            return None;
        };
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: a live adapter; the out pointer lives through the call.
        if unsafe { D3D12CreateDevice(&adapters[at], D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
            eprintln!("ei micro: skipped, no D3D12 device on the AMD adapter");
            return None;
        }
        let d = device?;
        let mut o7 = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
        // SAFETY: the out structure is the feature's.
        let ok = unsafe { d.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS7, (&raw mut o7).cast(), size_of_val(&o7) as u32) }.is_ok();
        if !ok || o7.MeshShaderTier == D3D12_MESH_SHADER_TIER_NOT_SUPPORTED {
            eprintln!("ei micro: skipped, no mesh shaders");
            return None;
        }
        // SAFETY: initialized descriptions throughout; every pointer lives through its call.
        unsafe {
            let queue: ID3D12CommandQueue =
                d.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
            let ticks = queue.GetTimestampFrequency().ok()? as f64;
            use crate::host::{root_param_constants, root_param_descriptor};
            let root = root_signature(
                &d,
                &[
                    root_param_constants(0, WORDS),
                    root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_CBV, 1),
                    root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
                ],
            );
            let gather_root = root_signature(
                &d,
                &[
                    root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
                    root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
                    root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
                    root_param_constants(0, 8),
                ],
            );
            let d2: ID3D12Device2 = d.cast().ok()?;
            let mut psos = Vec::new();
            for form in 0..3 {
                let ms = compile(PROGRAM, "ms", "ms_6_5", form);
                let ps = compile(PROGRAM, "ps", "ps_6_5", form);
                let mut blend = D3D12_BLEND_DESC::default();
                blend.RenderTarget[0].RenderTargetWriteMask = 0xf;
                let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
                formats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
                let make = || {
                    let mut stream = MeshStream {
                        root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
                        ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, code(&ms)),
                        ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, code(&ps)),
                        blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, blend),
                        mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, u32::MAX),
                        raster: Sub(
                            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
                            D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, DepthClipEnable: true.into(), ..Default::default() },
                        ),
                        depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL, D3D12_DEPTH_STENCIL_DESC::default()),
                        targets: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, D3D12_RT_FORMAT_ARRAY { RTFormats: formats, NumRenderTargets: 1 }),
                        dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, DXGI_FORMAT_UNKNOWN),
                        samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }),
                        topology: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE),
                    };
                    let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
                        SizeInBytes: size_of::<MeshStream>(),
                        pPipelineStateSubobjectStream: std::ptr::from_mut(&mut stream).cast(),
                    };
                    d2.CreatePipelineState::<ID3D12PipelineState>(&desc).unwrap()
                };
                psos.push([make(), make()]);
            }
            let cs = compile(GATHER, "cs", "cs_6_5", 0);
            let gather = d
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&gather_root),
                    CS: code(&cs),
                    ..Default::default()
                })
                .ok()?;
            let plain = signature(&d, Way::Today.stride(), &[mesh_arg()], None);
            let constants = D3D12_INDIRECT_ARGUMENT_DESC {
                Type: D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT,
                Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                    Constant: D3D12_INDIRECT_ARGUMENT_DESC_0_1 { RootParameterIndex: 0, DestOffsetIn32BitValues: 0, Num32BitValuesToSet: WORDS },
                },
            };
            let cbv = D3D12_INDIRECT_ARGUMENT_DESC {
                Type: D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT_BUFFER_VIEW,
                Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 { ConstantBufferView: D3D12_INDIRECT_ARGUMENT_DESC_0_2 { RootParameterIndex: 1 } },
            };
            let srv = D3D12_INDIRECT_ARGUMENT_DESC {
                Type: D3D12_INDIRECT_ARGUMENT_TYPE_SHADER_RESOURCE_VIEW,
                Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 { ShaderResourceView: D3D12_INDIRECT_ARGUMENT_DESC_0_3 { RootParameterIndex: 2 } },
            };
            let sig_k = signature(&d, Way::MergedK.stride(), &[constants, mesh_arg()], Some(&root));
            let sig_c = signature(&d, Way::MergedC.stride(), &[cbv, mesh_arg()], Some(&root));
            let sig_s = signature(&d, Way::MergedS.stride(), &[srv, mesh_arg()], Some(&root));
            let target = {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(SIDE),
                    Height: SIDE,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    ..Default::default()
                };
                let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default() };
                let mut made: Option<ID3D12Resource> = None;
                d.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_RENDER_TARGET, None, &mut made).ok()?;
                made?
            };
            let rtvs: ID3D12DescriptorHeap =
                d.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() }).ok()?;
            d.CreateRenderTargetView(&target, None, rtvs.GetCPUDescriptorHandleForHeapStart());
            let args = upload(&d, &vec![1u32; 3 * DRAWS as usize]);
            let source = upload(&d, &source_words());
            let ua = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            let records = buffer(&d, u64::from(Way::MergedK.stride() * DRAWS), D3D12_HEAP_TYPE_DEFAULT, true, ua);
            let blocks = buffer(&d, u64::from(Way::MergedC.block() * DRAWS), D3D12_HEAP_TYPE_DEFAULT, true, ua);
            let mut queries: Option<ID3D12QueryHeap> = None;
            d.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: QUERIES, NodeMask: 0 }, &mut queries).ok()?;
            let stamps = buffer(&d, u64::from(QUERIES) * 8, D3D12_HEAP_TYPE_READBACK, false, D3D12_RESOURCE_STATE_COPY_DEST);
            let picture = buffer(&d, u64::from(SIDE * SIDE * 4), D3D12_HEAP_TYPE_READBACK, false, D3D12_RESOURCE_STATE_COPY_DEST);
            let fence: ID3D12Fence = d.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            Some(Bench {
                device: d,
                queue,
                ticks,
                root,
                gather_root,
                psos,
                gather,
                plain,
                sig_k,
                sig_c,
                sig_s,
                target,
                rtvs,
                args,
                source,
                records,
                blocks,
                queries: queries?,
                stamps,
                picture,
                fence,
                fenced: std::cell::Cell::new(0),
            })
        }
    }

    /// The state the blocks are read in by `way`'s draws.
    fn block_state(way: Way) -> D3D12_RESOURCE_STATES {
        if way == Way::MergedC { D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER } else { D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE }
    }

    /// One timed section of `way` at runs of `run`: (cpu, card, gather) per draw in
    /// microseconds, and the picture's bytes.
    fn section(&self, way: Way, run: u32) -> (f64, f64, f64, Vec<u8>) {
        use crate::host::transition;
        // SAFETY: an open list; every resource lives in `self` past the wait at the end.
        unsafe {
            let allocator: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList6 = self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            let rtv = self.rtvs.GetCPUDescriptorHandleForHeapStart();
            list.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 0.0], None);
            let ua = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            let blocks = way.form() != 0;
            list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            if way.merged() {
                let records = self.records.GetGPUVirtualAddress();
                let block_at = self.blocks.GetGPUVirtualAddress();
                let g: [u32; 8] =
                    [way.form(), DRAWS, way.stride(), way.block(), block_at as u32, (block_at >> 32) as u32, SCATTER, 0];
                list.SetComputeRootSignature(&self.gather_root);
                list.SetPipelineState(&self.gather);
                list.SetComputeRootUnorderedAccessView(0, records);
                list.SetComputeRootShaderResourceView(1, self.source.GetGPUVirtualAddress());
                list.SetComputeRootUnorderedAccessView(2, block_at);
                list.SetComputeRoot32BitConstants(3, 8, g.as_ptr().cast(), 0);
                list.Dispatch(DRAWS.div_ceil(64), 1, 1);
                let mut to = vec![transition(&self.records, ua, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT)];
                if blocks {
                    to.push(transition(&self.blocks, ua, Self::block_state(way)));
                }
                list.ResourceBarrier(&to);
            }
            list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.RSSetViewports(&[D3D12_VIEWPORT { Width: SIDE as f32, Height: SIDE as f32, MaxDepth: 1.0, ..Default::default() }]);
            list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: SIDE as i32, bottom: SIDE as i32 }]);
            list.SetGraphicsRootSignature(&self.root);
            let psos = &self.psos[way.form() as usize];
            let started = std::time::Instant::now();
            for r in 0..DRAWS / run {
                list.SetPipelineState(&psos[(r & 1) as usize]);
                let first = r * run;
                match way {
                    Way::Direct | Way::Today => {
                        for i in first..first + run {
                            let w = words(i);
                            list.SetGraphicsRoot32BitConstants(0, WORDS, w.as_ptr().cast(), 0);
                            if way == Way::Direct {
                                list.DispatchMesh(1, 1, 1);
                            } else {
                                list.ExecuteIndirect(&self.plain, 1, &self.args, u64::from(i * 12), None, 0);
                            }
                        }
                    }
                    Way::MergedK | Way::MergedC | Way::MergedS => {
                        let sig = match way {
                            Way::MergedK => &self.sig_k,
                            Way::MergedC => &self.sig_c,
                            _ => &self.sig_s,
                        };
                        list.ExecuteIndirect(sig, run, &self.records, u64::from(first * way.stride()), None, 0);
                    }
                }
            }
            let cpu = started.elapsed().as_secs_f64() * 1e6 / f64::from(DRAWS);
            list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 2);
            if way.merged() {
                let mut back = vec![transition(&self.records, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT, ua)];
                if blocks {
                    back.push(transition(&self.blocks, Self::block_state(way), ua));
                }
                list.ResourceBarrier(&back);
            }
            list.ResolveQueryData(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, QUERIES, &self.stamps, 0);
            list.ResourceBarrier(&[transition(&self.target, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&self.picture),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R8G8B8A8_UNORM, Width: SIDE, Height: SIDE, Depth: 1, RowPitch: SIDE * 4 },
                    },
                },
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&self.target),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            list.ResourceBarrier(&[transition(&self.target, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
            list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let n = self.fenced.get() + 1;
            self.fenced.set(n);
            self.queue.Signal(&self.fence, n).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            self.fence.SetEventOnCompletion(n, event).unwrap();
            assert_eq!(WaitForSingleObject(event, 10_000), WAIT_OBJECT_0, "the section did not finish");
            CloseHandle(event).unwrap();
            let read = |b: &ID3D12Resource, len: usize| {
                let mut mapped = std::ptr::null_mut();
                b.Map(0, None, Some(&mut mapped)).unwrap();
                let v = std::slice::from_raw_parts(mapped.cast::<u8>(), len).to_vec();
                b.Unmap(0, None);
                v
            };
            let t = read(&self.stamps, QUERIES as usize * 8);
            let stamp = |k: usize| u64::from_le_bytes(t[k * 8..k * 8 + 8].try_into().unwrap());
            let per_draw = |ticks: u64| ticks as f64 * 1e6 / self.ticks / f64::from(DRAWS);
            let gather = per_draw(stamp(1).saturating_sub(stamp(0)));
            let card = per_draw(stamp(2).saturating_sub(stamp(1)));
            (cpu, card, gather, read(&self.picture, (SIDE * SIDE * 4) as usize))
        }
    }
}

/// Runs every way at every run length ([`REPS`] times each, one warm-up first) and prints the
/// lines. Returns the rows and whether every way drew `today`'s picture.
fn measure(bench: &Bench) -> (Vec<Row>, bool) {
    let mut rows = Vec::new();
    let mut same = true;
    let mut today_picture: Option<Vec<u8>> = None;
    for run in RUNS {
        for way in [Way::Today, Way::Direct, Way::MergedK, Way::MergedC, Way::MergedS] {
            let _warm = bench.section(way, run);
            let (mut cpu, mut card, mut gather) = (Vec::new(), Vec::new(), Vec::new());
            let mut picture = Vec::new();
            for _ in 0..REPS {
                let (c, k, g, p) = bench.section(way, run);
                cpu.push(c);
                card.push(k);
                gather.push(g);
                picture = p;
            }
            match &today_picture {
                None => today_picture = Some(picture),
                Some(t) if *t != picture => {
                    eprintln!("ei micro: {} run {run}: the picture differs from today's", way.name());
                    same = false;
                }
                Some(_) => {}
            }
            rows.push(Row { way, run, cpu: median(&mut cpu), card: median(&mut card), gather: median(&mut gather) });
        }
    }
    (rows, same)
}

/// The micro-test itself (uses the card: by hand, see the module's text).
#[test]
#[ignore = "uses an AMD card (p08-a1): run by hand after the shader-save flight"]
fn ei_micro_rdna3() {
    let Some(bench) = Bench::new() else { return };
    let (rows, same) = measure(&bench);
    for row in &rows {
        println!("{}", line(&rows, row));
    }
    println!("{}", verdict_line(&rows, same));
    assert!(same, "a way drew another picture than today's");
}

#[test]
fn only_amd_adapters_are_picked() {
    // NVIDIA (0x10de), Intel (0x8086), Microsoft's software adapter (0x1414): never.
    assert_eq!(pick(&[0x10de]), None);
    assert_eq!(pick(&[0x10de, 0x8086, 0x1414]), None);
    assert_eq!(pick(&[]), None);
    assert_eq!(pick(&[0x10de, 0x1002, 0x1002]), Some(1));
    assert_eq!(pick(&[0x1002]), Some(0));
}

#[test]
fn record_strides_match_their_arguments() {
    // CONSTANT (16 words) + DISPATCH_MESH (3 words); a root view's address (2 words) + 3.
    assert_eq!(Way::MergedK.stride(), 76);
    assert_eq!(Way::MergedC.stride(), 20);
    assert_eq!(Way::MergedS.stride(), 20);
    assert_eq!(Way::Today.stride(), 12);
    assert_eq!(Way::MergedC.block() % 256, 0, "a CBV's address must be 256-aligned");
    assert!(Way::ALL.iter().all(|w| w.merged() == (w.stride() > 12)));
    const { assert!(WORDS * 4 + 12 <= SOURCE_BYTES) };
}

#[test]
fn the_scatter_reads_every_source_once_and_today_follows_it() {
    let mut seen = vec![false; DRAWS as usize];
    for i in 0..DRAWS {
        let s = words(i)[0] as usize;
        assert!(!seen[s], "source {s} read twice");
        seen[s] = true;
    }
    // The source holds, at the place draw i reads, draw i's words (what today sets as roots).
    let src = source_words();
    let per = (SOURCE_BYTES / 4) as usize;
    for i in [0, 1, 17, DRAWS - 1] {
        let w = words(i);
        let at = ((i.wrapping_mul(SCATTER)) & (DRAWS - 1)) as usize * per;
        assert_eq!(&src[at..at + WORDS as usize], &w);
        assert_eq!(&src[at + WORDS as usize..at + WORDS as usize + 3], &[1, 1, 1]);
    }
}

#[test]
fn the_gate_needs_every_run_from_4_to_16_at_half_or_less() {
    let row = |way, run, card, gather| Row { way, run, cpu: 0.0, card, gather };
    let mut rows = Vec::new();
    for run in RUNS {
        rows.push(row(Way::Today, run, 1.0, 0.0));
        // K: 0.3 + 0.1 at every run: passes. C: 0.6 at run 8: fails. S: no run 16: fails.
        rows.push(row(Way::MergedK, run, 0.3, 0.1));
        rows.push(row(Way::MergedC, run, if run == 8 { 0.55 } else { 0.2 }, 0.05));
        if run != 16 {
            rows.push(row(Way::MergedS, run, 0.1, 0.1));
        }
    }
    let (k, kp) = form_gate(&rows, Way::MergedK);
    assert!(kp && (k.unwrap() - 0.4).abs() < 1e-9);
    let (c, cp) = form_gate(&rows, Way::MergedC);
    assert!(!cp && (c.unwrap() - 0.6).abs() < 1e-9);
    assert!(!form_gate(&rows, Way::MergedS).1);
    let v = verdict_line(&rows, true);
    assert!(v.contains("merged-k worst 0.40x pass") && v.contains("merged-c worst 0.60x fail") && v.ends_with("open"), "{v}");
    // A merged picture that differs closes the gate whatever the times.
    assert!(verdict_line(&rows, false).ends_with("closed"));
    assert!(line(&rows, &rows[1]).starts_with("ei micro: merged-k run 1: "));
}

#[test]
fn the_median_is_the_middle() {
    assert_eq!(median(&mut []), 0.0);
    assert_eq!(median(&mut [3.0, 1.0, 2.0]), 2.0);
    assert_eq!(median(&mut [4.0, 1.0, 3.0, 2.0]), 2.5);
}

// ---------------------------------------------------------------------------------------------
// onewave-1 step 1 (the next plan's 3c, 2026-12-27): empty indirect dispatches, plain or skipped
//
// The reflection-resolve runs record many `ExecuteIndirect` dispatches whose record runs no group
// (704 calls, 509 empty; li65: 157 empty calls in 32 us) [measured, RGP]. Is a call the card skips
// cheaper than a plain empty one? 157 different compute pipelines, each bound and then one
// `ExecuteIndirect` of a 0-group record, timed four ways (`--ignored`, by hand, as above):
// - `plain`: the record as the title made it (0, 0, 0 groups);
// - `predicated`: `SetPredication(pred, slot i, EQUAL_ZERO)` before each call, every word 0, so
//   every call is skipped (step 2 would write one word a record);
// - `zero-count`: the call with a count buffer of 0;
// - `bind-only`: the pipeline bound, no call (the floor).
// Lines: `ei empty: <way>: card C us/call (cpu P us/call)` and `ei empty verdict: ...`: step 2
// (`onewave-1`) is built only if `predicated` or `zero-count` costs at most half of `plain`.

/// Pipelines (one call each) in a timed section: li65's run.
const EMPTY_PIPELINES: u32 = 157;
/// Sections a timed repeat runs back to back (more card time for the timer).
const EMPTY_LOOPS: u32 = 8;
/// The step-2 gate: a skipped call at most this share of a plain one.
const EMPTY_GATE: f64 = 0.5;

/// One way to record the empty calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Empty {
    Plain,
    Predicated,
    ZeroCount,
    BindOnly,
}

impl Empty {
    const ALL: [Empty; 4] = [Empty::Plain, Empty::Predicated, Empty::ZeroCount, Empty::BindOnly];

    fn name(self) -> &'static str {
        match self {
            Empty::Plain => "plain",
            Empty::Predicated => "predicated",
            Empty::ZeroCount => "zero-count",
            Empty::BindOnly => "bind-only",
        }
    }
}

/// One way's medians, per call, in microseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
struct EmptyRow {
    way: Empty,
    cpu: f64,
    card: f64,
}

/// The best skipped way's card time over `plain`'s, and whether the step-2 gate opens.
fn empty_gate(rows: &[EmptyRow]) -> (Option<f64>, bool) {
    let card = |w: Empty| rows.iter().find(|r| r.way == w).map(|r| r.card);
    let Some(plain) = card(Empty::Plain).filter(|&p| p > 0.0) else { return (None, false) };
    let best = [Empty::Predicated, Empty::ZeroCount].into_iter().filter_map(card).reduce(f64::min);
    let ratio = best.map(|b| b / plain);
    (ratio, ratio.is_some_and(|r| r <= EMPTY_GATE))
}

fn empty_line(row: &EmptyRow) -> String {
    format!("ei empty: {}: card {:.3} us/call (cpu {:.3} us/call)", row.way.name(), row.card, row.cpu)
}

fn empty_verdict(rows: &[EmptyRow]) -> String {
    let (ratio, open) = empty_gate(rows);
    format!(
        "ei empty verdict: best skipped / plain {}; onewave-1 step 2 gate (<= {EMPTY_GATE}x) {}",
        ratio.map_or_else(|| "-".to_owned(), |r| format!("{r:.2}x")),
        if open { "open" } else { "closed" }
    )
}

/// Each pipeline's program: distinct code (its own constant), one group of 64 that would write a
/// word, which never runs (every record has 0 groups).
fn empty_program(k: u32) -> String {
    format!("RWByteAddressBuffer o : register(u0);\n[numthreads(64, 1, 1)]\nvoid cs(uint i : SV_DispatchThreadID) {{ o.Store(i * 4u, {k}u + i); }}\n")
}

/// `words` in a `DEFAULT` heap buffer, left in `INDIRECT_ARGUMENT` (the same state as
/// `PREDICATION`): copied from an upload buffer once, on `queue`, waited for with `fence` at `n`.
fn on_card(d: &ID3D12Device, queue: &ID3D12CommandQueue, fence: &ID3D12Fence, n: u64, words: &[u32]) -> ID3D12Resource {
    let bytes = (words.len() * 4) as u64;
    let from = upload(d, words);
    let to = buffer(d, bytes, D3D12_HEAP_TYPE_DEFAULT, false, D3D12_RESOURCE_STATE_COPY_DEST);
    // SAFETY: an open list; both buffers live past the wait at the end.
    unsafe {
        let allocator: ID3D12CommandAllocator = d.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let list: ID3D12GraphicsCommandList = d.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
        list.CopyBufferRegion(&to, 0, &from, 0, bytes);
        list.ResourceBarrier(&[crate::host::transition(&to, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT)]);
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        queue.Signal(fence, n).unwrap();
        let event = CreateEventW(None, false, false, None).unwrap();
        fence.SetEventOnCompletion(n, event).unwrap();
        assert_eq!(WaitForSingleObject(event, 10_000), WAIT_OBJECT_0, "the setup copy did not finish");
        CloseHandle(event).unwrap();
    }
    to
}

struct EmptyBench {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    ticks: f64,
    root: ID3D12RootSignature,
    psos: Vec<ID3D12PipelineState>,
    sig: ID3D12CommandSignature,
    /// 3 words of 0 a record (one record per pipeline).
    args: ID3D12Resource,
    /// A count of 0, and the predication words (0 each, 8 bytes a call).
    zeros: ID3D12Resource,
    out: ID3D12Resource,
    queries: ID3D12QueryHeap,
    stamps: ID3D12Resource,
    fence: ID3D12Fence,
    fenced: std::cell::Cell<u64>,
}

impl EmptyBench {
    /// On the first AMD adapter; none (the test skips) elsewhere.
    fn new() -> Option<EmptyBench> {
        // SAFETY: plain DXGI enumeration; the adapters live through the loop.
        let adapters: Vec<IDXGIAdapter1> = unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            (0..).map_while(|i| factory.EnumAdapters1(i).ok()).collect()
        };
        // SAFETY: a live adapter.
        let vendors: Vec<u32> = adapters.iter().map(|a| unsafe { a.GetDesc1() }.map_or(0, |d| d.VendorId)).collect();
        let Some(at) = pick(&vendors) else {
            eprintln!("ei empty: skipped, no AMD adapter (vendors {vendors:x?})");
            return None;
        };
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: a live adapter; the out pointer lives through the call.
        if unsafe { D3D12CreateDevice(&adapters[at], D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
            eprintln!("ei empty: skipped, no D3D12 device on the AMD adapter");
            return None;
        }
        let d = device?;
        // SAFETY: initialized descriptions throughout; every pointer lives through its call.
        unsafe {
            let queue: ID3D12CommandQueue =
                d.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
            let ticks = queue.GetTimestampFrequency().ok()? as f64;
            let root = root_signature(&d, &[crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0)]);
            let mut psos = Vec::new();
            for k in 0..EMPTY_PIPELINES {
                let cs = compile(&empty_program(k), "cs", "cs_6_5", k);
                psos.push(
                    d.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&root),
                        CS: code(&cs),
                        ..Default::default()
                    })
                    .ok()?,
                );
            }
            let dispatch = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ..Default::default() };
            let sig = signature(&d, 12, &[dispatch], None);
            let fence: ID3D12Fence = d.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            // (Review finding 6: the records and the predicate words in card memory, as the title's
            // are, so the command processor's fetch does not cross PCIe and skew plain vs skipped.)
            let args = on_card(&d, &queue, &fence, 1, &vec![0u32; 3 * EMPTY_PIPELINES as usize]);
            let zeros = on_card(&d, &queue, &fence, 2, &vec![0u32; 2 * EMPTY_PIPELINES as usize + 2]);
            let out = buffer(&d, 64 * 4, D3D12_HEAP_TYPE_DEFAULT, true, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            let mut queries: Option<ID3D12QueryHeap> = None;
            d.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut queries).ok()?;
            let stamps = buffer(&d, 16, D3D12_HEAP_TYPE_READBACK, false, D3D12_RESOURCE_STATE_COPY_DEST);
            Some(EmptyBench {
                device: d,
                queue,
                ticks,
                root,
                psos,
                sig,
                args,
                zeros,
                out,
                queries: queries?,
                stamps,
                fence,
                // (fence values 1 and 2: the two setup copies)
                fenced: std::cell::Cell::new(2),
            })
        }
    }

    /// One timed section of `way`: (cpu, card) per call in microseconds.
    fn section(&self, way: Empty) -> (f64, f64) {
        // SAFETY: an open list; every resource lives in `self` past the wait at the end.
        unsafe {
            let allocator: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            list.SetComputeRootSignature(&self.root);
            list.SetComputeRootUnorderedAccessView(0, self.out.GetGPUVirtualAddress());
            list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            let started = std::time::Instant::now();
            for _ in 0..EMPTY_LOOPS {
                for (k, pso) in self.psos.iter().enumerate() {
                    list.SetPipelineState(pso);
                    let record = (k * 12) as u64;
                    match way {
                        Empty::Plain => list.ExecuteIndirect(&self.sig, 1, &self.args, record, None, 0),
                        Empty::Predicated => {
                            // (word pair k + 1: the count buffer's word 0 is never a predicate)
                            list.SetPredication(&self.zeros, ((k + 1) * 8) as u64, D3D12_PREDICATION_OP_EQUAL_ZERO);
                            list.ExecuteIndirect(&self.sig, 1, &self.args, record, None, 0);
                        }
                        Empty::ZeroCount => list.ExecuteIndirect(&self.sig, 1, &self.args, record, &self.zeros, 0),
                        Empty::BindOnly => {}
                    }
                }
            }
            if way == Empty::Predicated {
                list.SetPredication(None, 0, D3D12_PREDICATION_OP_EQUAL_ZERO);
            }
            let calls = f64::from(EMPTY_PIPELINES * EMPTY_LOOPS);
            let cpu = started.elapsed().as_secs_f64() * 1e6 / calls;
            list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            list.ResolveQueryData(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &self.stamps, 0);
            list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let n = self.fenced.get() + 1;
            self.fenced.set(n);
            self.queue.Signal(&self.fence, n).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            self.fence.SetEventOnCompletion(n, event).unwrap();
            assert_eq!(WaitForSingleObject(event, 10_000), WAIT_OBJECT_0, "the section did not finish");
            CloseHandle(event).unwrap();
            let mut mapped = std::ptr::null_mut();
            self.stamps.Map(0, None, Some(&mut mapped)).unwrap();
            let t = std::slice::from_raw_parts(mapped.cast::<u64>(), 2).to_vec();
            self.stamps.Unmap(0, None);
            (cpu, t[1].saturating_sub(t[0]) as f64 * 1e6 / self.ticks / calls)
        }
    }
}

/// Every way, [`REPS`] times each after one warm-up; medians.
fn measure_empty(bench: &EmptyBench) -> Vec<EmptyRow> {
    Empty::ALL
        .into_iter()
        .map(|way| {
            let _warm = bench.section(way);
            let (mut cpu, mut card) = (Vec::new(), Vec::new());
            for _ in 0..REPS {
                let (c, k) = bench.section(way);
                cpu.push(c);
                card.push(k);
            }
            EmptyRow { way, cpu: median(&mut cpu), card: median(&mut card) }
        })
        .collect()
}

/// onewave-1 step 1 itself (uses the card: by hand, see above).
#[test]
#[ignore = "uses an AMD card (onewave-1 step 1): run by hand on a quiet PC, no flight up"]
fn ei_empty_rdna3() {
    let Some(bench) = EmptyBench::new() else { return };
    let rows = measure_empty(&bench);
    for row in &rows {
        println!("{}", empty_line(row));
    }
    println!("{}", empty_verdict(&rows));
}

#[test]
fn the_empty_gate_takes_the_best_skipped_way_at_half_or_less() {
    let row = |way, card| EmptyRow { way, cpu: 0.0, card };
    let rows = [row(Empty::Plain, 0.20), row(Empty::Predicated, 0.12), row(Empty::ZeroCount, 0.09), row(Empty::BindOnly, 0.05)];
    let (r, open) = empty_gate(&rows);
    assert!(open && (r.unwrap() - 0.45).abs() < 1e-9);
    let rows = [row(Empty::Plain, 0.20), row(Empty::Predicated, 0.15), row(Empty::ZeroCount, 0.11)];
    assert!(!empty_gate(&rows).1, "0.55x: closed");
    assert!(empty_verdict(&rows).ends_with("closed"));
    // No plain time (or 0): no ratio, closed.
    assert_eq!(empty_gate(&[row(Empty::Predicated, 0.1)]), (None, false));
    assert_eq!(empty_gate(&[row(Empty::Plain, 0.0), row(Empty::ZeroCount, 0.0)]), (None, false));
    assert!(empty_line(&rows[0]).starts_with("ei empty: plain: card 0.200 us/call"));
    // Every program differs (a pipeline change per call), and there is a predicate word a call
    // past the count's word.
    assert_ne!(empty_program(0), empty_program(1));
    assert_eq!(Empty::ALL.len(), 4);
}
