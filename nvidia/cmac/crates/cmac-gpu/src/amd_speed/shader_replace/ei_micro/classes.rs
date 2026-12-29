//! Waste hunt item 3 (2026-12-29), the T09-P3 gate's added rows: does a merged, multi-record
//! `ExecuteIndirect` pay on RDNA 3 for every class of indirect draw the title issues, in the record
//! shape the title's draws really have?
//!
//! Test code only (`#[cfg(test)]`, `#[ignore]`, first 0x1002 adapter, skips elsewhere), like the
//! parent test; run it by hand on a quiet PC (no flight, no other card lane):
//! `cargo test -p cmac-gpu --lib ei_classes -- --ignored --nocapture`
//! (`EI_CLASSES_DEBUG=1` turns the D3D12 debug layer on and prints its messages at the end; time
//! only without it).
//!
//! First result (2026-12-29, RDNA 3, two timed runs and one debug-layer run, pictures equal, no
//! debug-layer errors) [measured]: direct 0.117-0.126 us a draw, today 0.27-0.45, merged with root
//! arguments 0.61-1.0 a record at every run length (worse than today), merged-z 0.18-0.29 a
//! drawn-or-dropped draw (0.44-0.76x of today, so about 0.33-0.42 us a record it still issues).
//!
//! **What that result covers, and what it does not.** Each draw is one triangle of about 3 px, so
//! every row is limited by command-processor and indirect-fetch overhead: direct costs 0.117-0.118
//! us a draw for `tiny`, `depth` and `heavy` alike, and today / merged / merged-z match cell for
//! cell across those classes [measured]. The stand-ins do NOT copy the slow streams' cost (in game
//! about 0.09 us a draw fast, 0.26-0.72 us slow [measured in the T09 pool]); no shader, group
//! memory, attribute or depth cost shows. So the result is about the merge mechanism's own
//! overhead on cheap draws (worse than today with root arguments; compaction wins only by dropping
//! empties), and it is NOT evidence about the slow classes, the pipelines they stand in for, or
//! "every class". The verdict says so: a gate class counts only when its `direct` cost is at least
//! [`SLOW_FACTOR`] times `tiny`'s ([`slowness`]); otherwise it prints a "stand-in not slow" warning
//! and the gate reads "not decided" (nothing is built either way). With the first result's rows the
//! gate is not decided.
//!
//! What it adds to `ei_micro_rdna3` (whose rows stay as they were):
//! - **Pipeline classes** (synthetic, named for the classes they were meant to stand for; no title
//!   program is held here; measured cost-alike, see above). `tiny`: the parent's 32-thread mesh +
//!   pixel. `depth`: a position-only mesh with no pixel stage into a D32 depth target (meant for
//!   the depth-prepass class of the slow phase 65 streams). `heavy`: a 128-thread mesh with 13,824
//!   B of group memory and 64 / 126 declared outputs with four attribute rows, a pixel stage and a
//!   depth test (meant for the g-buffer mesh + pixel class of phases 69 / 70 / 75; the LDS is the
//!   driver's figure for the phase 70 LOD mesh). `vertex`: a vertex + pixel pipeline drawn with
//!   `DrawInstanced` and `DRAW` records, the control for a non-mesh indirect draw.
//! - **The real record shape** (`kv`): root constants and a root SRV that changes on every draw,
//!   as the title's streams set them (root views change on 96-100 % of calls, T09
//!   architecture-2). `k` is the parent's constants-only shape.
//! - **The title's empty share** (`empty`): 40 % of the records draw nothing (0 groups / 0
//!   vertices), as measured at 1440p; `full` has none.
//! - **Compaction** (`merged-z`): the gather appends only the records that draw, in order, and
//!   writes each run's count; the run's `ExecuteIndirect` takes the count buffer.
//! - **Arguments in card memory**: the records and the gather's source live in a `DEFAULT` heap
//!   (the title's are in card memory), so the command processor's fetch does not cross PCIe.
//! - **One gather per section** (the design's one per segment), its time reported apart.
//!
//! Ways: `direct` (roots + `DispatchMesh` / `DrawInstanced` a draw), `today` (roots + a one-record
//! `ExecuteIndirect` a draw, as `draw.rs` records them), `merged` (one `ExecuteIndirect` a run of
//! records carrying the roots), `merged-z` (the same, compacted, with a count). Every way's picture
//! (colour and depth read back) must equal `today`'s at the same class, shape and load.
//!
//! Lines: `ei classes: <class> <shape> <load> <way> run R: cpu .., card .., gather .., total ..,
//! vs today X`, then one `ei classes verdict: ...` line per class (tagged with its `direct` cost
//! over `tiny`'s, or "command-processor bound" when that is under [`SLOW_FACTOR`]), a `warning`
//! line per gate class whose stand-in is not slow, and the build gate: the exact form (`kv`,
//! `empty`, best of `merged` / `merged-z`) at most 0.5x today's card time at every run of 4-16 on
//! the gate classes (`depth`, `heavy`) - `open` only when both are measured slow and pass,
//! `closed` when a slow one fails or a picture differs, `not decided` when a stand-in is not slow.

use super::{GATE_RATIO, GATE_RUNS, REPS, RUNS, SCATTER, SIDE, Sub, WORDS, buffer, code, dxc, median, mesh_arg, pick, signature, upload, words};
use windows::Win32::Foundation::{CloseHandle, RECT, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

/// Draws in one timed section (the parent's: its scatter and words are reused).
const DRAWS: u32 = super::DRAWS;
/// Bytes of one draw in the gather's source: 16 words, then 4 argument words.
const SOURCE_BYTES: u32 = 80;
/// Bytes of one draw's root-SRV block (16 words).
const BLOCK_BYTES: u32 = WORDS * 4;
/// The title's empty share at 1440p (T09 measure-3: 37-40 %): 2 of 5.
const EMPTY_OF_FIVE: u32 = 2;
/// The heavy class's group memory, in 32-bit words (13,824 B).
const HEAVY_LDS_WORDS: u32 = 3456;
/// How much slower than `tiny` a gate class's `direct` draws must be before its rows count as the
/// slow class (in game the slow streams cost about 3-8x the fast ones a draw).
const SLOW_FACTOR: f64 = 2.0;

/// A pipeline class (synthetic stand-ins for the title's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Tiny,
    Depth,
    Heavy,
    Vertex,
}

impl Class {
    const ALL: [Class; 4] = [Class::Tiny, Class::Depth, Class::Heavy, Class::Vertex];

    fn name(self) -> &'static str {
        match self {
            Class::Tiny => "tiny",
            Class::Depth => "depth",
            Class::Heavy => "heavy",
            Class::Vertex => "vertex",
        }
    }

    fn mesh(self) -> bool {
        self != Class::Vertex
    }

    /// Draws into the colour target (a pixel stage).
    fn color(self) -> bool {
        self != Class::Depth
    }

    /// Draws into the depth target (a depth test and write).
    fn depth(self) -> bool {
        matches!(self, Class::Depth | Class::Heavy)
    }

    /// Words of one draw's arguments: `DISPATCH_MESH` 3, `DRAW` 4.
    fn arg_words(self) -> u32 {
        if self.mesh() { 3 } else { 4 }
    }

    /// The mesh classes meant to stand for the slow streams (the build gate reads them, but only
    /// once [`slowness`] shows the stand-in really is slow).
    fn gates_build(self) -> bool {
        matches!(self, Class::Depth | Class::Heavy)
    }
}

/// The roots a draw sets: constants only (`k`), or constants and a root SRV (`kv`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    K,
    Kv,
}

impl Shape {
    const ALL: [Shape; 2] = [Shape::K, Shape::Kv];

    fn name(self) -> &'static str {
        match self {
            Shape::K => "k",
            Shape::Kv => "kv",
        }
    }

    /// The shaders' `FORM` define: 0 constants, 3 constants and a root SRV.
    fn form(self) -> u32 {
        match self {
            Shape::K => 0,
            Shape::Kv => 3,
        }
    }
}

/// The records' load: none empty, or the title's empty share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Load {
    Full,
    Empty,
}

impl Load {
    const ALL: [Load; 2] = [Load::Full, Load::Empty];

    fn name(self) -> &'static str {
        match self {
            Load::Full => "full",
            Load::Empty => "empty",
        }
    }
}

/// One way to record a section's draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Direct,
    Today,
    Merged,
    MergedZ,
}

impl Way {
    fn name(self) -> &'static str {
        match self {
            Way::Direct => "direct",
            Way::Today => "today",
            Way::Merged => "merged",
            Way::MergedZ => "merged-z",
        }
    }

    fn merged(self) -> bool {
        matches!(self, Way::Merged | Way::MergedZ)
    }

    /// The ways a load runs (compaction only where there is something to drop).
    fn of(load: Load) -> &'static [Way] {
        match load {
            Load::Full => &[Way::Today, Way::Direct, Way::Merged],
            Load::Empty => &[Way::Today, Way::Direct, Way::Merged, Way::MergedZ],
        }
    }
}

/// Bytes of one record of a merged way: 16 constant words, the root SRV's address (kv), the
/// arguments; kv records padded to 8 bytes so every address sits 8-aligned.
fn stride(class: Class, shape: Shape) -> u32 {
    let args = class.arg_words() * 4;
    match shape {
        Shape::K => WORDS * 4 + args,
        Shape::Kv => (WORDS * 4 + 8 + args).next_multiple_of(8),
    }
}

/// Whether draw `i` is empty under `load` (2 of 5 draws for `Empty`, spread by a hash).
fn empty(load: Load, i: u32) -> bool {
    load == Load::Empty && (i.wrapping_mul(0x9e37_79b9) >> 16) % 5 < EMPTY_OF_FIVE
}

/// Draw `i`'s arguments (4 words; mesh classes use the first 3).
fn args(class: Class, load: Load, i: u32) -> [u32; 4] {
    let on = u32::from(!empty(load, i));
    if class.mesh() { [on, 1, 1, 0] } else { [3 * on, 1, 0, 0] }
}

/// Draw `i`'s root-SRV block: words of its own, so a wrong view draws another colour.
fn block(i: u32) -> [u32; WORDS as usize] {
    let w = words(i);
    let mut b = [0u32; WORDS as usize];
    for (k, x) in b.iter_mut().enumerate() {
        *x = w[k].rotate_left(13) ^ 0x5bd1_e995u32.wrapping_mul(k as u32 + 1);
    }
    b
}

/// The gather's source: draw source `s` (the parent's scatter) at `s * SOURCE_BYTES`, the words
/// of the draw that reads it, then its 4 argument words.
fn source_words(class: Class, load: Load) -> Vec<u32> {
    let per = (SOURCE_BYTES / 4) as usize;
    let mut v = vec![0u32; per * DRAWS as usize];
    for i in 0..DRAWS {
        let w = words(i);
        let at = w[0] as usize * per;
        v[at..at + WORDS as usize].copy_from_slice(&w);
        v[at + WORDS as usize..at + WORDS as usize + 4].copy_from_slice(&args(class, load, i));
    }
    v
}

/// The one-record ways' argument records: draw `i`'s at `i * arg_words * 4`.
fn record_words(class: Class, load: Load) -> Vec<u32> {
    (0..DRAWS).flat_map(|i| args(class, load, i)[..class.arg_words() as usize].to_vec()).collect()
}

const PROGRAM: &str = r#"
cbuffer R : register(b0) { uint4 w[4]; };
#if FORM == 3
ByteAddressBuffer ks : register(t0);
#define W(i) (w[i] ^ ks.Load4((i) * 16))
#else
#define W(i) w[i]
#endif
#if DEPTH
struct V { float4 p : SV_Position; };
#elif HEAVY
struct V { float4 p : SV_Position; nointerpolation uint4 c : COLOR0; nointerpolation float4 a0 : TEXCOORD0;
           nointerpolation float4 a1 : TEXCOORD1; nointerpolation float4 a2 : TEXCOORD2; nointerpolation float4 a3 : TEXCOORD3; };
#else
struct V { float4 p : SV_Position; nointerpolation uint4 c : COLOR0; };
#endif
V corner(uint t, uint4 a, uint k) {
    float2 o = float2(a.x & 63u, (a.x >> 6) & 63u) / 32.0 - 1.0;
    float2 d = float2(t == 1 ? 0.05 : 0.0, t == 2 ? 0.05 : 0.0);
    uint4 b = W(1);
    V x;
    x.p = float4(o + d, float(b.x & 1023u) / 2048.0 + 0.25, 1.0);
#if !DEPTH
    x.c = a ^ b ^ W(2) ^ W(3) ^ k;
#endif
#if HEAVY
    x.a0 = float4(k & 255u, (k >> 8) & 255u, a.y & 255u, a.z & 255u) / 255.0;
    x.a1 = float4(b & 255u) / 255.0;
    x.a2 = float4((b >> 8) & 255u) / 255.0;
    x.a3 = float4((a >> 16) & 255u) / 255.0;
#endif
    return x;
}
#if HEAVY
groupshared uint lds[LDS_WORDS];
[outputtopology("triangle")]
[numthreads(128, 1, 1)]
void ms(uint t : SV_GroupThreadID, out vertices V v[64], out indices uint3 tri[126]) {
    uint4 a = W(0);
    lds[(a.y + t) % LDS_WORDS] = a.z ^ t;
    GroupMemoryBarrierWithGroupSync();
    uint k = lds[(a.y + ((t + 1u) & 127u)) % LDS_WORDS];
    SetMeshOutputCounts(3, 1);
    if (t < 3) { v[t] = corner(t, a, k); }
    if (t == 0) { tri[0] = uint3(0, 1, 2); }
}
#else
[outputtopology("triangle")]
[numthreads(32, 1, 1)]
void ms(uint t : SV_GroupThreadID, out vertices V v[3], out indices uint3 tri[1]) {
    uint4 a = W(0);
    SetMeshOutputCounts(3, 1);
    if (t < 3) { v[t] = corner(t, a, 0u); }
    if (t == 0) { tri[0] = uint3(0, 1, 2); }
}
#endif
V vs(uint t : SV_VertexID) { return corner(t, W(0), 0u); }
#if HEAVY
float4 ps(V i) : SV_Target { return float4((i.c ^ uint4(i.a0 * 255.0) ^ uint4(i.a1 * 255.0) ^ uint4(i.a2 * 255.0) ^ uint4(i.a3 * 255.0)) & 255u) / 255.0; }
#elif !DEPTH
float4 ps(V i) : SV_Target { return float4(i.c & 255u) / 255.0; }
#endif
"#;

const GATHER: &str = r#"
RWByteAddressBuffer rec : register(u0);
ByteAddressBuffer src : register(t0);
RWByteAddressBuffer cnt : register(u1);
cbuffer G : register(b0) { uint count; uint recStride; uint kv; uint argWords; uint blkLo; uint blkHi; uint scatter; uint run; uint compact; };
groupshared uint live[64];
[numthreads(64, 1, 1)]
void cs(uint i : SV_DispatchThreadID, uint t : SV_GroupThreadID) {
    uint s = ((i * scatter) & (count - 1)) * 80;
    uint4 a = src.Load4(s), b = src.Load4(s + 16), c = src.Load4(s + 32), d = src.Load4(s + 48);
    uint4 m = src.Load4(s + 64);
    uint on = m.x != 0 ? 1u : 0u;
    live[t] = on;
    GroupMemoryBarrierWithGroupSync();
    // Runs are powers of two of at most 64, so a run never crosses a group.
    uint lt = t - (t % run);
    uint before = 0;
    for (uint j = lt; j < t; j++) { before += live[j]; }
    if (compact != 0 && t % run == run - 1) { cnt.Store((i / run) * 4, before + on); }
    if (compact != 0 && on == 0) { return; }
    uint o = (compact != 0 ? (i - (t - lt)) + before : i) * recStride;
    rec.Store4(o, a); rec.Store4(o + 16, b); rec.Store4(o + 32, c); rec.Store4(o + 48, d);
    uint at = o + 64;
    if (kv != 0) {
        uint lo = blkLo + i * 64;
        rec.Store2(at, uint2(lo, blkHi + (lo < blkLo ? 1u : 0u)));
        at += 8;
    }
    if (argWords == 3) { rec.Store3(at, m.xyz); } else { rec.Store4(at, m); }
}
"#;

/// `source`'s `entry` as DXIL for `profile`, with `defines`.
fn compile(source: &str, entry: &str, profile: &str, defines: &[(&str, u32)]) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("cmac-ei-classes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let tag: String = defines.iter().map(|(k, v)| format!("-{k}{v}")).collect();
    let input = dir.join(format!("{entry}{tag}.hlsl"));
    let output = dir.join(format!("{entry}{tag}.dxil"));
    std::fs::write(&input, source).unwrap();
    let mut cmd = std::process::Command::new(dxc());
    cmd.args(["-nologo", "-O3", "-T", profile, "-E", entry]);
    for (k, v) in defines {
        cmd.arg("-D").arg(format!("{k}={v}"));
    }
    let ran = cmd.arg("-Fo").arg(&output).arg(&input).output().expect("dxc did not start: name it in DXC");
    assert!(ran.status.success(), "dxc {entry} {profile} {tag}: {}", String::from_utf8_lossy(&ran.stderr));
    std::fs::read(&output).unwrap()
}

#[repr(C)]
struct Stream {
    root: Sub<*mut std::ffi::c_void>,
    first: Sub<D3D12_SHADER_BYTECODE>,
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

/// The section's timestamps: before the gather, after its barrier, after the draws.
const QUERIES: u32 = 3;

/// One class's pipelines and data.
struct Kit {
    class: Class,
    /// Two equal pipelines a shape (alternated at each run's start), by `Shape::ALL`'s order.
    psos: Vec<[ID3D12PipelineState; 2]>,
    /// The one-record signature (`DISPATCH_MESH` or `DRAW`).
    plain: ID3D12CommandSignature,
    /// The merged signatures, by `Shape::ALL`'s order.
    merged: Vec<ID3D12CommandSignature>,
    /// The one-record ways' records and the gather's source, by `Load::ALL`'s order, in card memory.
    records: Vec<ID3D12Resource>,
    sources: Vec<ID3D12Resource>,
}

struct Bench {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    ticks: f64,
    root: ID3D12RootSignature,
    gather_root: ID3D12RootSignature,
    gather: ID3D12PipelineState,
    kits: Vec<Kit>,
    /// Every draw's root-SRV block, in card memory.
    blocks: ID3D12Resource,
    /// The merged ways' records (the gather's output) and the runs' counts.
    merged: ID3D12Resource,
    counts: ID3D12Resource,
    target: ID3D12Resource,
    rtvs: ID3D12DescriptorHeap,
    depth: ID3D12Resource,
    dsvs: ID3D12DescriptorHeap,
    depth_print: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    queries: ID3D12QueryHeap,
    stamps: ID3D12Resource,
    picture: ID3D12Resource,
    fence: ID3D12Fence,
    fenced: std::cell::Cell<u64>,
}

/// Bytes of the colour picture in the read-back (the depth picture follows).
const COLOR_BYTES: u32 = SIDE * SIDE * 4;

/// The debug layer's stored messages on `d` (none without `EI_CLASSES_DEBUG`), and the device's
/// removed reason, for a failure's text.
fn said(d: &ID3D12Device) -> String {
    let mut out = String::new();
    // SAFETY: a live device; each message is read into a buffer of its own reported size.
    unsafe {
        out.push_str(&format!("device {:?}", d.GetDeviceRemovedReason()));
        let Ok(queue) = d.cast::<ID3D12InfoQueue>() else { return out };
        for k in 0..queue.GetNumStoredMessages() {
            let mut len = 0usize;
            if queue.GetMessage(k, None, &mut len).is_err() || len == 0 {
                continue;
            }
            let mut bytes = vec![0u64; len.div_ceil(8)];
            let message = bytes.as_mut_ptr().cast::<D3D12_MESSAGE>();
            if queue.GetMessage(k, Some(message), &mut len).is_ok() {
                let m = &*message;
                let text = std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength.saturating_sub(1));
                out.push_str(&format!("\n  [{:?}] {}", m.Severity, String::from_utf8_lossy(text)));
            }
        }
    }
    out
}

impl Bench {
    /// Waits for everything on the queue.
    fn wait(&self) {
        let n = self.fenced.get() + 1;
        self.fenced.set(n);
        // SAFETY: live queue and fence; the event lives through the wait.
        unsafe {
            self.queue.Signal(&self.fence, n).unwrap_or_else(|e| panic!("ei classes: signal: {e}: {}", said(&self.device)));
            let event = CreateEventW(None, false, false, None).unwrap();
            self.fence.SetEventOnCompletion(n, event).unwrap();
            let waited = WaitForSingleObject(event, 10_000);
            CloseHandle(event).unwrap();
            let done = waited == WAIT_OBJECT_0 && self.fence.GetCompletedValue() >= n && self.device.GetDeviceRemovedReason().is_ok();
            assert!(done, "the card did not finish: {}", said(&self.device));
        }
    }

    /// `words` in a `DEFAULT` heap buffer left in `state`, copied from an upload buffer and waited for.
    fn on_card(&self, words: &[u32], state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let bytes = (words.len() * 4) as u64;
        let from = upload(&self.device, words);
        let to = buffer(&self.device, bytes, D3D12_HEAP_TYPE_DEFAULT, false, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: an open list; both buffers, the list and its allocator live past the wait (an
        // allocator released while its commands run faults the card).
        unsafe {
            let allocator: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            list.CopyBufferRegion(&to, 0, &from, 0, bytes);
            list.ResourceBarrier(&[crate::host::transition(&to, D3D12_RESOURCE_STATE_COPY_DEST, state)]);
            list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            self.wait();
        }
        to
    }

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
            eprintln!("ei classes: skipped, no AMD adapter (vendors {vendors:x?})");
            return None;
        };
        if std::env::var_os("EI_CLASSES_DEBUG").is_some() {
            // (By hand only: the D3D12 debug layer, for a run that faults.)
            let mut debug: Option<ID3D12Debug> = None;
            // SAFETY: the out pointer lives through the call.
            if unsafe { D3D12GetDebugInterface(&mut debug) }.is_ok()
                && let Some(debug) = debug
            {
                // SAFETY: a live debug interface, before the device is made.
                unsafe { debug.EnableDebugLayer() };
            }
        }
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: a live adapter; the out pointer lives through the call.
        if unsafe { D3D12CreateDevice(&adapters[at], D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
            eprintln!("ei classes: skipped, no D3D12 device on the AMD adapter");
            return None;
        }
        let d = device?;
        let mut o7 = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
        // SAFETY: the out structure is the feature's.
        let ok = unsafe { d.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS7, (&raw mut o7).cast(), size_of_val(&o7) as u32) }.is_ok();
        if !ok || o7.MeshShaderTier == D3D12_MESH_SHADER_TIER_NOT_SUPPORTED {
            eprintln!("ei classes: skipped, no mesh shaders");
            return None;
        }
        // SAFETY: initialized descriptions throughout; every pointer lives through its call.
        unsafe {
            let queue: ID3D12CommandQueue =
                d.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
            let ticks = queue.GetTimestampFrequency().ok()? as f64;
            use crate::host::{root_param_constants, root_param_descriptor};
            let root =
                super::root_signature(&d, &[root_param_constants(0, WORDS), root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0)]);
            let gather_root = super::root_signature(
                &d,
                &[
                    root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
                    root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
                    root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
                    root_param_constants(0, 9),
                ],
            );
            let cs = compile(GATHER, "cs", "cs_6_5", &[]);
            let gather = d
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&gather_root),
                    CS: code(&cs),
                    ..Default::default()
                })
                .ok()?;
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
            let depth_desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(SIDE),
                Height: SIDE,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_D32_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                ..Default::default()
            };
            let depth = {
                let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default() };
                let clear = D3D12_CLEAR_VALUE {
                    Format: DXGI_FORMAT_D32_FLOAT,
                    Anonymous: D3D12_CLEAR_VALUE_0 { DepthStencil: D3D12_DEPTH_STENCIL_VALUE { Depth: 1.0, Stencil: 0 } },
                };
                let mut made: Option<ID3D12Resource> = None;
                d.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &depth_desc, D3D12_RESOURCE_STATE_DEPTH_WRITE, Some(&clear), &mut made).ok()?;
                made?
            };
            let dsvs: ID3D12DescriptorHeap =
                d.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV, NumDescriptors: 1, ..Default::default() }).ok()?;
            d.CreateDepthStencilView(&depth, None, dsvs.GetCPUDescriptorHandleForHeapStart());
            let mut depth_print = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut depth_bytes = 0u64;
            d.GetCopyableFootprints(&depth_desc, 0, 1, u64::from(COLOR_BYTES), Some(&mut depth_print), None, None, Some(&mut depth_bytes));
            let ua = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            let merged = buffer(&d, u64::from(stride(Class::Vertex, Shape::Kv) * DRAWS), D3D12_HEAP_TYPE_DEFAULT, true, ua);
            let counts = buffer(&d, u64::from(DRAWS * 4), D3D12_HEAP_TYPE_DEFAULT, true, ua);
            let mut queries: Option<ID3D12QueryHeap> = None;
            d.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: QUERIES, NodeMask: 0 }, &mut queries).ok()?;
            let stamps = buffer(&d, u64::from(QUERIES) * 8, D3D12_HEAP_TYPE_READBACK, false, D3D12_RESOURCE_STATE_COPY_DEST);
            let picture = buffer(&d, u64::from(COLOR_BYTES) + depth_bytes, D3D12_HEAP_TYPE_READBACK, false, D3D12_RESOURCE_STATE_COPY_DEST);
            let fence: ID3D12Fence = d.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            let mut bench = Bench {
                device: d.clone(),
                queue,
                ticks,
                root,
                gather_root,
                gather,
                kits: Vec::new(),
                blocks: counts.clone(),
                merged,
                counts,
                target,
                rtvs,
                depth,
                dsvs,
                depth_print,
                queries: queries?,
                stamps,
                picture,
                fence,
                fenced: std::cell::Cell::new(0),
            };
            let srv = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
            let blocks: Vec<u32> = (0..DRAWS).flat_map(block).collect();
            bench.blocks = bench.on_card(&blocks, srv);
            let d2: ID3D12Device2 = d.cast().ok()?;
            for class in Class::ALL {
                eprintln!("ei classes: setting up {}", class.name());
                let mut psos = Vec::new();
                let mut merged = Vec::new();
                for shape in Shape::ALL {
                    let defines = [
                        ("FORM", shape.form()),
                        ("DEPTH", u32::from(class == Class::Depth)),
                        ("HEAVY", u32::from(class == Class::Heavy)),
                        ("LDS_WORDS", HEAVY_LDS_WORDS),
                    ];
                    let (first_type, first) = if class.mesh() {
                        (D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, compile(PROGRAM, "ms", "ms_6_5", &defines))
                    } else {
                        (D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS, compile(PROGRAM, "vs", "vs_6_5", &defines))
                    };
                    let ps = if class.color() { compile(PROGRAM, "ps", "ps_6_5", &defines) } else { Vec::new() };
                    let mut blend = D3D12_BLEND_DESC::default();
                    blend.RenderTarget[0].RenderTargetWriteMask = if class.color() { 0xf } else { 0 };
                    let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
                    let mut count = 0;
                    if class.color() {
                        formats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
                        count = 1;
                    }
                    let depth_state = if class.depth() {
                        D3D12_DEPTH_STENCIL_DESC {
                            DepthEnable: true.into(),
                            DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                            DepthFunc: D3D12_COMPARISON_FUNC_LESS,
                            ..Default::default()
                        }
                    } else {
                        D3D12_DEPTH_STENCIL_DESC::default()
                    };
                    let ps_code = if ps.is_empty() { D3D12_SHADER_BYTECODE::default() } else { code(&ps) };
                    let make = || {
                        let mut stream = Stream {
                            root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, bench.root.as_raw()),
                            first: Sub(first_type, code(&first)),
                            ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, ps_code),
                            blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, blend),
                            mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, u32::MAX),
                            raster: Sub(
                                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
                                D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, DepthClipEnable: true.into(), ..Default::default() },
                            ),
                            depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL, depth_state),
                            targets: Sub(
                                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
                                D3D12_RT_FORMAT_ARRAY { RTFormats: formats, NumRenderTargets: count },
                            ),
                            dsv: Sub(
                                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
                                if class.depth() { DXGI_FORMAT_D32_FLOAT } else { DXGI_FORMAT_UNKNOWN },
                            ),
                            samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }),
                            topology: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE),
                        };
                        let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
                            SizeInBytes: size_of::<Stream>(),
                            pPipelineStateSubobjectStream: std::ptr::from_mut(&mut stream).cast(),
                        };
                        d2.CreatePipelineState::<ID3D12PipelineState>(&desc).unwrap_or_else(|e| {
                            panic!("ei classes: {} {} pipeline: {e}: {}", class.name(), shape.name(), said(&d))
                        })
                    };
                    psos.push([make(), make()]);
                    let draw_arg = if class.mesh() {
                        mesh_arg()
                    } else {
                        D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DRAW, ..Default::default() }
                    };
                    let constants = D3D12_INDIRECT_ARGUMENT_DESC {
                        Type: D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT,
                        Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                            Constant: D3D12_INDIRECT_ARGUMENT_DESC_0_1 { RootParameterIndex: 0, DestOffsetIn32BitValues: 0, Num32BitValuesToSet: WORDS },
                        },
                    };
                    let view = D3D12_INDIRECT_ARGUMENT_DESC {
                        Type: D3D12_INDIRECT_ARGUMENT_TYPE_SHADER_RESOURCE_VIEW,
                        Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 { ShaderResourceView: D3D12_INDIRECT_ARGUMENT_DESC_0_3 { RootParameterIndex: 1 } },
                    };
                    let argsd: Vec<D3D12_INDIRECT_ARGUMENT_DESC> = match shape {
                        Shape::K => vec![constants, draw_arg],
                        Shape::Kv => vec![constants, view, draw_arg],
                    };
                    merged.push(signature(&d, stride(class, shape), &argsd, Some(&bench.root)));
                }
                let plain_arg = if class.mesh() {
                    mesh_arg()
                } else {
                    D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DRAW, ..Default::default() }
                };
                let plain = signature(&d, class.arg_words() * 4, &[plain_arg], None);
                let records = Load::ALL.iter().map(|&l| bench.on_card(&record_words(class, l), D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT)).collect();
                let sources = Load::ALL.iter().map(|&l| bench.on_card(&source_words(class, l), srv)).collect();
                bench.kits.push(Kit { class, psos, plain, merged, records, sources });
            }
            Some(bench)
        }
    }

    /// One timed section: (cpu, card, gather) per draw in microseconds, and the picture's bytes
    /// (colour, then depth, as the class draws them).
    fn section(&self, kit: &Kit, shape: Shape, load: Load, way: Way, run: u32) -> (f64, f64, f64, Vec<u8>) {
        use crate::host::transition;
        let class = kit.class;
        let si = Shape::ALL.iter().position(|&s| s == shape).unwrap();
        let li = Load::ALL.iter().position(|&l| l == load).unwrap();
        let kv = shape == Shape::Kv;
        let compact = way == Way::MergedZ;
        let ua = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let ia = D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT;
        // SAFETY: an open list; every resource lives in `self` past the wait at the end.
        unsafe {
            let allocator: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList6 = self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            let rtv = self.rtvs.GetCPUDescriptorHandleForHeapStart();
            let dsv = self.dsvs.GetCPUDescriptorHandleForHeapStart();
            list.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 0.0], None);
            list.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None);
            list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            let rec_stride = stride(class, shape);
            if way.merged() {
                let block_at = self.blocks.GetGPUVirtualAddress();
                let g: [u32; 9] = [
                    DRAWS,
                    rec_stride,
                    u32::from(kv),
                    class.arg_words(),
                    block_at as u32,
                    (block_at >> 32) as u32,
                    SCATTER,
                    run,
                    u32::from(compact),
                ];
                list.SetComputeRootSignature(&self.gather_root);
                list.SetPipelineState(&self.gather);
                list.SetComputeRootUnorderedAccessView(0, self.merged.GetGPUVirtualAddress());
                list.SetComputeRootShaderResourceView(1, kit.sources[li].GetGPUVirtualAddress());
                list.SetComputeRootUnorderedAccessView(2, self.counts.GetGPUVirtualAddress());
                list.SetComputeRoot32BitConstants(3, 9, g.as_ptr().cast(), 0);
                list.Dispatch(DRAWS.div_ceil(64), 1, 1);
                let mut to = vec![transition(&self.merged, ua, ia)];
                if compact {
                    to.push(transition(&self.counts, ua, ia));
                }
                list.ResourceBarrier(&to);
            }
            list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            let targets = u32::from(class.color());
            list.OMSetRenderTargets(targets, class.color().then_some(&raw const rtv), false, class.depth().then_some(&raw const dsv));
            list.RSSetViewports(&[D3D12_VIEWPORT { Width: SIDE as f32, Height: SIDE as f32, MaxDepth: 1.0, ..Default::default() }]);
            list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: SIDE as i32, bottom: SIDE as i32 }]);
            if !class.mesh() {
                list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            }
            list.SetGraphicsRootSignature(&self.root);
            if !kv {
                // (Bound once and never read by the `k` programs: a root SRV must be valid.)
                list.SetGraphicsRootShaderResourceView(1, self.blocks.GetGPUVirtualAddress());
            }
            let psos = &kit.psos[si];
            let blocks = self.blocks.GetGPUVirtualAddress();
            let arg_bytes = class.arg_words() * 4;
            let started = std::time::Instant::now();
            for r in 0..DRAWS / run {
                list.SetPipelineState(&psos[(r & 1) as usize]);
                let first = r * run;
                if way.merged() {
                    let counted = compact.then_some(&self.counts);
                    list.ExecuteIndirect(&kit.merged[si], run, &self.merged, u64::from(first * rec_stride), counted, if compact { u64::from(r * 4) } else { 0 });
                    continue;
                }
                for i in first..first + run {
                    let w = words(i);
                    list.SetGraphicsRoot32BitConstants(0, WORDS, w.as_ptr().cast(), 0);
                    if kv {
                        list.SetGraphicsRootShaderResourceView(1, blocks + u64::from(i * BLOCK_BYTES));
                    }
                    if way == Way::Direct {
                        let a = args(class, load, i);
                        if class.mesh() {
                            list.DispatchMesh(a[0], a[1], a[2]);
                        } else {
                            list.DrawInstanced(a[0], a[1], a[2], a[3]);
                        }
                    } else {
                        list.ExecuteIndirect(&kit.plain, 1, &kit.records[li], u64::from(i * arg_bytes), None, 0);
                    }
                }
            }
            let cpu = started.elapsed().as_secs_f64() * 1e6 / f64::from(DRAWS);
            list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 2);
            if way.merged() {
                let mut back = vec![transition(&self.merged, ia, ua)];
                if compact {
                    back.push(transition(&self.counts, ia, ua));
                }
                list.ResourceBarrier(&back);
            }
            list.ResolveQueryData(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, QUERIES, &self.stamps, 0);
            list.ResourceBarrier(&[
                transition(&self.target, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE),
                transition(&self.depth, D3D12_RESOURCE_STATE_DEPTH_WRITE, D3D12_RESOURCE_STATE_COPY_SOURCE),
            ]);
            let color_print = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R8G8B8A8_UNORM, Width: SIDE, Height: SIDE, Depth: 1, RowPitch: SIDE * 4 },
            };
            for (from, print) in [(&self.target, color_print), (&self.depth, self.depth_print)] {
                let dst = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&self.picture),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: print },
                };
                let src = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(from),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            }
            list.ResourceBarrier(&[
                transition(&self.target, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET),
                transition(&self.depth, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_DEPTH_WRITE),
            ]);
            list.Close().unwrap_or_else(|e| panic!("ei classes: {} {} {} {} run {run}: close: {e}: {}", class.name(), shape.name(), load.name(), way.name(), said(&self.device)));
            self.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            self.wait();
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
            let depth_end = (self.depth_print.Offset + u64::from(self.depth_print.Footprint.RowPitch) * u64::from(SIDE)) as usize;
            (cpu, card, gather, read(&self.picture, depth_end))
        }
    }
}

/// One row: a class, shape, load, way and run length, per draw in microseconds (medians).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Row {
    class: Class,
    shape: Shape,
    load: Load,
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

    fn same_cell(&self, o: &Row) -> bool {
        self.class == o.class && self.shape == o.shape && self.load == o.load && self.run == o.run
    }
}

/// `row`'s total over today's card time in the same cell.
fn ratio(rows: &[Row], row: &Row) -> Option<f64> {
    let today = rows.iter().find(|r| r.way == Way::Today && r.same_cell(row))?;
    (today.card > 0.0).then(|| row.total() / today.card)
}

fn line(rows: &[Row], row: &Row) -> String {
    let vs = ratio(rows, row).map_or_else(|| "-".to_owned(), |x| format!("{x:.2}x"));
    format!(
        "ei classes: {} {} {} {} run {}: cpu {:.3} us/draw, card {:.3} us/draw, gather {:.3} us/draw, total {:.3} us/draw, vs today {vs}",
        row.class.name(),
        row.shape.name(),
        row.load.name(),
        row.way.name(),
        row.run,
        row.cpu,
        row.card,
        row.gather,
        row.total()
    )
}

/// The best merged way's worst ratio over the gate's runs in one (class, shape, load), and whether
/// it passes (every gate run measured, at most [`GATE_RATIO`]). The best way is taken per run.
fn cell_gate(rows: &[Row], class: Class, shape: Shape, load: Load) -> (Option<f64>, bool) {
    let mut worst: Option<f64> = None;
    for run in GATE_RUNS {
        let best = rows
            .iter()
            .filter(|r| r.class == class && r.shape == shape && r.load == load && r.run == run && r.way.merged())
            .filter_map(|r| ratio(rows, r))
            .reduce(f64::min);
        let Some(x) = best else { return (worst, false) };
        worst = Some(worst.map_or(x, |w: f64| w.max(x)));
    }
    (worst, worst.is_some_and(|w| w <= GATE_RATIO))
}

/// Today's premium over direct in one cell group: the worst `today / direct` card ratio over
/// the gate's runs (what a merge could at most remove, as a factor).
fn premium(rows: &[Row], class: Class, shape: Shape, load: Load) -> Option<f64> {
    let mut worst: Option<f64> = None;
    for run in GATE_RUNS {
        let at = |way| rows.iter().find(|r| r.class == class && r.shape == shape && r.load == load && r.run == run && r.way == way);
        let (Some(t), Some(d)) = (at(Way::Today), at(Way::Direct)) else { return None };
        if d.card <= 0.0 {
            return None;
        }
        let x = t.card / d.card;
        worst = Some(worst.map_or(x, |w: f64| w.min(x)));
    }
    worst
}

/// How much slower `class`'s `direct` draws are than `tiny`'s in one (shape, load): the smallest
/// `direct(class) / direct(tiny)` card ratio over the gate's runs. A stand-in counts as the slow
/// class only at [`SLOW_FACTOR`] or more; below that its rows are command-processor bound.
fn slowness(rows: &[Row], class: Class, shape: Shape, load: Load) -> Option<f64> {
    let mut least: Option<f64> = None;
    for run in GATE_RUNS {
        let at = |c| rows.iter().find(|r| r.class == c && r.shape == shape && r.load == load && r.run == run && r.way == Way::Direct);
        let (Some(c), Some(t)) = (at(class), at(Class::Tiny)) else { return None };
        if t.card <= 0.0 {
            return None;
        }
        let x = c.card / t.card;
        least = Some(least.map_or(x, |l: f64| l.min(x)));
    }
    least
}

/// The build gate's three outcomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gate {
    /// Every gate class is measured slow and its exact form passes; pictures equal.
    Open,
    /// A measured-slow gate class fails its exact form, or a picture differs.
    Closed,
    /// No slow class failed, but a gate class's stand-in is not slow: the rows speak only for the
    /// merge mechanism's own overhead, not for the slow streams.
    NotDecided,
}

impl Gate {
    fn name(self) -> &'static str {
        match self {
            Gate::Open => "open",
            Gate::Closed => "closed",
            Gate::NotDecided => "not decided (stand-in not slow: command-processor bound rows measure the merge's own overhead only)",
        }
    }
}

/// The build gate over `rows`: the exact form (`kv`, `empty`) on every class that
/// [`Class::gates_build`], counted only where [`slowness`] reaches [`SLOW_FACTOR`].
fn gate(rows: &[Row], same: bool) -> Gate {
    if !same {
        return Gate::Closed;
    }
    let mut out = Gate::Open;
    for class in Class::ALL.into_iter().filter(|c| c.gates_build()) {
        let slow = slowness(rows, class, Shape::Kv, Load::Empty).is_some_and(|s| s >= SLOW_FACTOR);
        if !slow {
            out = if out == Gate::Closed { Gate::Closed } else { Gate::NotDecided };
        } else if !cell_gate(rows, class, Shape::Kv, Load::Empty).1 {
            out = Gate::Closed;
        }
    }
    out
}

/// One verdict line per class (tagged with its stand-in's [`slowness`]), a warning per gate class
/// whose stand-in is not slow, then the build gate ([`gate`]).
fn verdict_lines(rows: &[Row], same: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut warnings = Vec::new();
    for class in Class::ALL {
        let mut parts = Vec::new();
        for shape in Shape::ALL {
            for load in Load::ALL {
                let (worst, pass) = cell_gate(rows, class, shape, load);
                let w = worst.map_or_else(|| "-".to_owned(), |w| format!("{w:.2}x"));
                let p = premium(rows, class, shape, load).map_or_else(|| "-".to_owned(), |p| format!("{p:.2}x"));
                parts.push(format!("{} {} merged worst {w} {} (today/direct {p})", shape.name(), load.name(), if pass { "pass" } else { "fail" }));
            }
        }
        let slow = slowness(rows, class, Shape::Kv, Load::Empty);
        let s = slow.map_or_else(|| "-".to_owned(), |s| format!("{s:.2}x"));
        let tag = match class {
            Class::Tiny => "reference".to_owned(),
            _ if slow.is_some_and(|s| s >= SLOW_FACTOR) => format!("stand-in slow, direct {s} tiny's"),
            _ => format!("command-processor bound, direct {s} tiny's"),
        };
        if class.gates_build() && !slow.is_some_and(|s| s >= SLOW_FACTOR) {
            warnings.push(format!(
                "ei classes: warning: {} stand-in not slow (kv empty direct {s} tiny's, needs >= {SLOW_FACTOR}x): its rows do not stand for the slow streams",
                class.name()
            ));
        }
        out.push(format!("ei classes verdict: {} [{tag}]: {}", class.name(), parts.join("; ")));
    }
    out.extend(warnings);
    out.push(format!(
        "ei classes verdict: picture {}; CMAC_AMD_MESH_STREAM build gate (kv empty, depth + heavy measured >= {SLOW_FACTOR}x tiny, <= {GATE_RATIO}x at runs 4-16) {}",
        if same { "same" } else { "DIFFERS" },
        gate(rows, same).name()
    ));
    out
}

/// Every class, shape, load, way and run ([`REPS`] times each after one warm-up); the rows and
/// whether every way drew today's picture in its cell.
fn measure(bench: &Bench) -> (Vec<Row>, bool) {
    let mut rows = Vec::new();
    let mut same = true;
    for kit in &bench.kits {
        for shape in Shape::ALL {
            for load in Load::ALL {
                for run in RUNS {
                    let mut today: Option<Vec<u8>> = None;
                    for &way in Way::of(load) {
                        let _warm = bench.section(kit, shape, load, way, run);
                        let (mut cpu, mut card, mut gather) = (Vec::new(), Vec::new(), Vec::new());
                        let mut picture = Vec::new();
                        for _ in 0..REPS {
                            let (c, k, g, p) = bench.section(kit, shape, load, way, run);
                            cpu.push(c);
                            card.push(k);
                            gather.push(g);
                            picture = p;
                        }
                        match &today {
                            None => today = Some(picture),
                            Some(t) if *t != picture => {
                                eprintln!(
                                    "ei classes: {} {} {} {} run {run}: the picture differs from today's",
                                    kit.class.name(),
                                    shape.name(),
                                    load.name(),
                                    way.name()
                                );
                                same = false;
                            }
                            Some(_) => {}
                        }
                        rows.push(Row {
                            class: kit.class,
                            shape,
                            load,
                            way,
                            run,
                            cpu: median(&mut cpu),
                            card: median(&mut card),
                            gather: median(&mut gather),
                        });
                    }
                }
            }
        }
    }
    (rows, same)
}

/// The classes micro-test itself (uses the card: by hand, see the module's text).
#[test]
#[ignore = "uses an AMD card (waste hunt 3): run by hand on a quiet PC, no flight up"]
fn ei_classes_rdna3() {
    let Some(bench) = Bench::new() else { return };
    let (rows, same) = measure(&bench);
    for row in &rows {
        println!("{}", line(&rows, row));
    }
    for v in verdict_lines(&rows, same) {
        println!("{v}");
    }
    if std::env::var_os("EI_CLASSES_DEBUG").is_some() {
        eprintln!("ei classes: debug layer: {}", said(&bench.device));
    }
    assert!(same, "a way drew another picture than today's");
}

#[test]
fn records_are_sized_and_aligned_for_their_arguments() {
    // k: 16 constants + DISPATCH_MESH (3) / DRAW (4); kv: + an 8-byte address, padded to 8.
    assert_eq!(stride(Class::Tiny, Shape::K), 76);
    assert_eq!(stride(Class::Vertex, Shape::K), 80);
    assert_eq!(stride(Class::Heavy, Shape::Kv), 88);
    assert_eq!(stride(Class::Vertex, Shape::Kv), 88);
    for class in Class::ALL {
        assert_eq!(stride(class, Shape::Kv) % 8, 0, "the root SRV address of every record 8-aligned");
        assert!(WORDS * 4 + class.arg_words() * 4 <= SOURCE_BYTES);
    }
    // The merged buffer holds the largest record shape.
    assert!(Class::ALL.iter().all(|&c| stride(c, Shape::Kv) <= stride(Class::Vertex, Shape::Kv)));
}

#[test]
fn the_empty_share_is_the_titles_and_the_records_follow_it() {
    let empties = (0..DRAWS).filter(|&i| empty(Load::Empty, i)).count() as f64 / f64::from(DRAWS);
    assert!((0.36..=0.44).contains(&empties), "{empties}");
    assert!((0..DRAWS).all(|i| !empty(Load::Full, i)));
    // An empty mesh record has 0 groups, an empty draw 0 vertices; the rest are the parent's.
    for i in 0..DRAWS {
        let (m, v) = (args(Class::Depth, Load::Empty, i), args(Class::Vertex, Load::Empty, i));
        assert_eq!(m[0] == 0, empty(Load::Empty, i));
        assert_eq!(v[0] == 0, empty(Load::Empty, i));
        assert_eq!(&m[1..3], &[1, 1]);
    }
    // The source holds, where draw i reads, draw i's words and arguments.
    let src = source_words(Class::Heavy, Load::Empty);
    let per = (SOURCE_BYTES / 4) as usize;
    for i in [0, 1, 17, DRAWS - 1] {
        let at = ((i.wrapping_mul(SCATTER)) & (DRAWS - 1)) as usize * per;
        assert_eq!(&src[at..at + WORDS as usize], &words(i));
        assert_eq!(&src[at + WORDS as usize..at + WORDS as usize + 4], &args(Class::Heavy, Load::Empty, i));
    }
    assert_eq!(record_words(Class::Vertex, Load::Full).len(), 4 * DRAWS as usize);
    assert_eq!(record_words(Class::Tiny, Load::Full).len(), 3 * DRAWS as usize);
    // Blocks differ from the words, so a view left unset or wrong draws another colour.
    assert_ne!(block(5), words(5));
    // Every run length divides a gather group (64), as the gather's prefix needs.
    assert!(RUNS.iter().all(|r| 64 % r == 0));
}

/// Synthetic rows: today 1.0 everywhere; direct `tiny_direct` for `tiny` and `slow_direct` for the
/// rest; depth passes by merged-z only, heavy by merged, vertex fails.
fn gate_rows(tiny_direct: f64, slow_direct: f64) -> Vec<Row> {
    let mut rows = Vec::new();
    let row = |class, shape, load, way, run, card, gather| Row { class, shape, load, way, run, cpu: 0.0, card, gather };
    for class in Class::ALL {
        for shape in Shape::ALL {
            for load in Load::ALL {
                for run in RUNS {
                    rows.push(row(class, shape, load, Way::Today, run, 1.0, 0.0));
                    let direct = if class == Class::Tiny { tiny_direct } else { slow_direct };
                    rows.push(row(class, shape, load, Way::Direct, run, direct, 0.0));
                    // Depth passes by merged-z only; heavy by merged; vertex fails.
                    let (m, z) = match class {
                        Class::Depth => (0.7, 0.4),
                        Class::Vertex => (0.8, 0.9),
                        _ => (0.3, 0.6),
                    };
                    rows.push(row(class, shape, load, Way::Merged, run, m, 0.05));
                    if load == Load::Empty {
                        rows.push(row(class, shape, load, Way::MergedZ, run, z, 0.05));
                    }
                }
            }
        }
    }
    rows
}

/// Makes `class`'s exact-form merged rows at run 8 fail (0.9x today).
fn fail_exact(rows: &mut [Row], class: Class) {
    for r in rows.iter_mut().filter(|r| r.class == class && r.shape == Shape::Kv && r.load == Load::Empty && r.run == 8 && r.way.merged()) {
        r.card = 0.9;
    }
}

#[test]
fn the_build_gate_needs_both_slow_classes_in_the_exact_form() {
    // depth and heavy direct 2.5x tiny's: measured slow, so their rows count.
    let mut rows = gate_rows(0.2, 0.5);
    let (w, pass) = cell_gate(&rows, Class::Depth, Shape::Kv, Load::Empty);
    assert!(pass && (w.unwrap() - 0.45).abs() < 1e-9);
    let (w, pass) = cell_gate(&rows, Class::Depth, Shape::Kv, Load::Full);
    assert!(!pass && (w.unwrap() - 0.75).abs() < 1e-9, "no compaction on a full load");
    assert!(cell_gate(&rows, Class::Heavy, Shape::Kv, Load::Empty).1);
    assert!(!cell_gate(&rows, Class::Vertex, Shape::Kv, Load::Empty).1);
    assert!((premium(&rows, Class::Tiny, Shape::K, Load::Full).unwrap() - 5.0).abs() < 1e-9);
    assert!((slowness(&rows, Class::Heavy, Shape::Kv, Load::Empty).unwrap() - 2.5).abs() < 1e-9);
    assert_eq!(gate(&rows, true), Gate::Open);
    let v = verdict_lines(&rows, true);
    assert!(v.last().unwrap().ends_with("open"), "{v:?}");
    assert!(!v.iter().any(|l| l.contains("warning")), "{v:?}");
    assert!(v.iter().any(|l| l.starts_with("ei classes verdict: depth [stand-in slow, direct 2.50x tiny's]: ")), "{v:?}");
    assert_eq!(gate(&rows, false), Gate::Closed);
    assert!(verdict_lines(&rows, false).last().unwrap().ends_with("closed"));
    // Heavy failing its exact cell closes the gate, whatever depth does.
    fail_exact(&mut rows, Class::Heavy);
    assert_eq!(gate(&rows, true), Gate::Closed);
    assert!(verdict_lines(&rows, true).last().unwrap().ends_with("closed"));
    assert!(line(&rows, &rows[0]).starts_with("ei classes: tiny k full today run 1: "));
}

#[test]
fn a_stand_in_that_is_not_slow_leaves_the_gate_undecided() {
    // The first RDNA 3 result's shape: direct the same for every mesh class (command-processor
    // bound), so neither pass nor fail speaks for the slow streams.
    let mut rows = gate_rows(0.5, 0.5);
    assert!((slowness(&rows, Class::Depth, Shape::Kv, Load::Empty).unwrap() - 1.0).abs() < 1e-9);
    assert_eq!(gate(&rows, true), Gate::NotDecided, "a pass on cost-alike stand-ins does not open the gate");
    let v = verdict_lines(&rows, true);
    assert!(v.last().unwrap().contains("not decided"), "{v:?}");
    assert!(v.iter().any(|l| l.starts_with("ei classes: warning: depth stand-in not slow")), "{v:?}");
    assert!(v.iter().any(|l| l.starts_with("ei classes: warning: heavy stand-in not slow")), "{v:?}");
    assert!(v.iter().any(|l| l.starts_with("ei classes verdict: heavy [command-processor bound, direct 1.00x tiny's]: ")), "{v:?}");
    assert!(v.iter().any(|l| l.starts_with("ei classes verdict: tiny [reference]: ")), "{v:?}");
    fail_exact(&mut rows, Class::Heavy);
    assert_eq!(gate(&rows, true), Gate::NotDecided, "a fail on cost-alike stand-ins does not close it either");
    assert_eq!(gate(&rows, false), Gate::Closed, "a picture that differs always closes it");
    // One slow class failing closes it even when the other stand-in is not slow.
    let mut rows = gate_rows(0.2, 0.5);
    for r in rows.iter_mut().filter(|r| r.class == Class::Heavy && r.way == Way::Direct) {
        r.card = 0.2;
    }
    assert_eq!(gate(&rows, true), Gate::NotDecided);
    fail_exact(&mut rows, Class::Depth);
    assert_eq!(gate(&rows, true), Gate::Closed);
}
