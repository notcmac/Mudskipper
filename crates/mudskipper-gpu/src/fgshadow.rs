//! `MUD_FG_SHADOW_MASK=4` (a test, off by default, 2026-12-11; the user's
//! report: with frame generation, shadows flicker at the front and back of a
//! moving object): the pixels whose sun shadow changed between the two real
//! frames are made otherwise in our in-between frames.
//!
//! The ground under a moving shadow is still, so its motion vectors are 0
//! while its colour changes; interpolation warps the still ground and blends
//! the two frames' shadow edges, and the edges flicker. So:
//!
//! - the title's sun shadow mask (render size, `R8_UNORM`, written by its
//!   `CS_ShadowRenderTiled*` passes and read by the tiled lighting) is found
//!   when those passes bind it ([`binding`], [`uav_texture`]);
//! - at frame generation's prepare pass, on the title's list ([`prepare`]):
//!   the changed mask, jitter-proof (the picture's sub-pixel camera offsets
//!   and a shadow's edge moving by less than a pixel do not count): a pixel
//!   has changed only if this frame's mask is outside the range of the frame
//!   before's 3x3 around where the title's motion vectors say it was
//!   ([`MINMAX`], [`CHANGE3`]); the mask is kept for the next frame (two
//!   textures of ours, in turn), and the changed mask and the title's
//!   vectors are kept by the pass's number;
//! - a pixel on a moving shadow's edge holds two motions, the ground's (the
//!   camera's) and the shadow's (the caster's), and no one vector
//!   interpolates both. So in each in-between frame of ours, on its lane
//!   (`crate::host::multi`), the pixels of the change band, widened by
//!   [`RADIUS`], are made afresh ([`lane_inputs`], [`lane_blend`]): half of
//!   the real frame after, half of the one before, each moved half way along
//!   the pixel's own (the ground's) vector. The ground's texture stays in
//!   place and the shadow fades between its two places.
//!
//! Off: nothing of this runs. `1` (v1: every changed pixel patched), `2`
//! (v2: the shadows' own motion looked for) and `3` (v3: a search for the
//! shadows' own motion, its vectors and its patch given to FSR's frame
//! generation) were removed on 2026-12-12 (v3 with FSR's frame generation);
//! they are off now ([`parse_mode`]).

use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};

use crate::object::This;
use crate::pipeline::host::HostPipeline;

/// How much the mask must change (of 1) for a pixel to count as changed.
const THRESHOLD: f32 = 0.08;

/// How far the changed pixels are widened, in render pixels, at the patch.
const RADIUS: u32 = 2;

/// Sets of views in our heaps, used in turn: a list may still be waiting to
/// run with the views of the sets before.
const SETS: u32 = 16;

/// `MUD_FG_SHADOW_MASK`'s value: `4` (v4, the band made afresh as a blend
/// of the two real frames, on the lane of our in-between frames), else off.
/// Pure.
fn parse_mode(value: Option<&str>) -> u8 {
    match value.map(str::trim) {
        Some("4") => 4,
        _ => 0,
    }
}

/// Whether `value` asks for a mode removed on 2026-12-12: `1` (also `on`
/// or `true`; v1, every changed pixel patched), `2` (v2, its search) or `3`
/// (v3: its patch and its vectors went to FFX's frame generation, removed).
/// They are off, not taken as `4`: v4 makes the generated frames another
/// way, which a line asking for v1 or v2 did not ask for. Pure.
fn removed_mode(value: Option<&str>) -> bool {
    matches!(value.map(str::trim), Some("1" | "2" | "3" | "on" | "true"))
}

/// The mode (`MUD_FG_SHADOW_MASK`), read once.
pub(crate) fn mode() -> u8 {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let value = std::env::var("MUD_FG_SHADOW_MASK").ok();
        let mode = parse_mode(value.as_deref());
        if removed_mode(value.as_deref()) {
            tracing::warn!(
                value = value.as_deref().unwrap_or_default().trim(),
                "frame generation's shadow mask: MUD_FG_SHADOW_MASK=1, 2 and 3 (v1 to v3) were removed on 2026-12-12; it is off (4 remains)"
            );
        }
        if mode > 0 {
            tracing::warn!(
                mode,
                "frame generation: pixels whose sun shadow changed are made as a blend of the two real frames moved half way along the ground's vectors in our in-between frames (MUD_FG_SHADOW_MASK=4)"
            );
        }
        mode
    })
}

/// Whether it is on (`MUD_FG_SHADOW_MASK=4`).
pub(crate) fn on() -> bool {
    mode() > 0
}

/// Whether a program of `name` writes the title's sun shadow mask. Pure.
fn writes_mask(name: &str) -> bool {
    name.starts_with("CS_ShadowRenderTiled")
}

std::thread_local! {
    /// Whether the program this thread binds now writes the shadow mask.
    static WRITER: Cell<bool> = const { Cell::new(false) };
}

/// The title's shadow mask (its object), as last found, and the title's
/// present count then: an object not seen bound for [`MASK_FRESH`] presents
/// is not used (the title may have let it go).
static MASK: AtomicUsize = AtomicUsize::new(0);
static MASK_AT: AtomicU64 = AtomicU64::new(0);

/// How many of the title's presents a mask found stays in use.
const MASK_FRESH: u64 = 8;

/// Whether a mask found at present `at` is in use at present `now`. Pure.
fn fresh(at: u64, now: u64) -> bool {
    now.saturating_sub(at) <= MASK_FRESH
}

/// At the bind of a draw or dispatch of `p` (`crate::draw`): whether the
/// views made next are those of the shadow mask's writer.
pub(crate) fn binding(p: &HostPipeline) {
    if !on() {
        return;
    }
    let writer = p.compute && writes_mask(&crate::host::costs::name_of(p));
    WRITER.with(|w| w.set(writer));
}

/// A texture `resource` the program being bound writes through unordered
/// access (`crate::draw`'s `readable`): the shadow mask, if it is the
/// writer's one-channel 8-bit target.
pub(crate) fn uav_texture(resource: This) {
    if !on() || !WRITER.with(Cell::get) {
        return;
    }
    let Some(texture) = crate::resource::host_resource(resource) else { return };
    // SAFETY: a live resource.
    let desc = unsafe { texture.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || !matches!(desc.Format, DXGI_FORMAT_R8_UNORM | DXGI_FORMAT_R8_TYPELESS) {
        return;
    }
    MASK_AT.store(crate::queue::title_presents(), Relaxed);
    if MASK.swap(resource as usize, Relaxed) != resource as usize {
        tracing::info!(
            width = desc.Width,
            height = desc.Height,
            "frame generation's shadow mask (MUD_FG_SHADOW_MASK): the title's sun shadow mask found"
        );
    }
}

/// A compute pass of ours: its root signature and pipeline.
struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

/// Compiles `source` (with its root signature) into a [`Pass`].
fn pass(device: &ID3D12Device, what: &str, source: &str) -> Option<Pass> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; the out pointers
    // are ours.
    let compiled = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR::null(),
            None,
            None,
            s!("main"),
            s!("cs_5_1"),
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    let blob_bytes = |b: &ID3DBlob| {
        // SAFETY: the blob's own bytes, alive while it is.
        unsafe { std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize()) }.to_vec()
    };
    if compiled.is_err() {
        let text = errors.map(|e| String::from_utf8_lossy(&blob_bytes(&e)).into_owned());
        tracing::warn!(what, errors = text.unwrap_or_default(), "frame generation's shadow mask: a pass does not compile");
        return None;
    }
    let bytes = blob_bytes(&code?);
    // SAFETY: the compiled bytes hold the root signature, which outlives the
    // pipeline's creation.
    let made = unsafe {
        device.CreateRootSignature::<ID3D12RootSignature>(0, &bytes).and_then(|root| {
            let pso = device.CreateComputePipelineState::<ID3D12PipelineState>(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() },
                ..Default::default()
            })?;
            Ok(Pass { root, pso })
        })
    };
    made.map_err(|e| tracing::warn!(what, error = %e, "frame generation's shadow mask: a pass has no pipeline")).ok()
}

/// v3: the frame before's mask's least and most over 3x3 (t0 the mask; u0
/// least, u1 most).
const MINMAX: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), DescriptorTable(SRV(t0, numDescriptors=1), UAV(u0, numDescriptors=2))"
cbuffer C : register(b0) { uint2 size; uint2 unused; };
Texture2D<float> before : register(t0);
RWTexture2D<float> lo : register(u0);
RWTexture2D<float> hi : register(u1);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) return;
    float a = 1.0f;
    float b = 0.0f;
    for (int dy = -1; dy <= 1; dy++) {
        for (int dx = -1; dx <= 1; dx++) {
            float v = before[clamp(int2(id.xy) + int2(dx, dy), int2(0, 0), int2(size) - 1)];
            a = min(a, v);
            b = max(b, v);
        }
    }
    lo[id.xy] = a;
    hi[id.xy] = b;
}
"#;

/// v3's change pass: the mask now (t0), the frame before's least and most
/// over 3x3 (t1, t2), the title's motion vectors (t3); the changed mask
/// (u0) and the mask kept for the next frame (u1). Changed: outside the
/// range around where the pixel was, by more than the threshold.
const CHANGE3: &str = r#"
#define RS "RootConstants(num32BitConstants=8, b0), DescriptorTable(SRV(t0, numDescriptors=4), UAV(u0, numDescriptors=2))"
cbuffer C : register(b0) { uint2 size; uint2 mv_size; float2 mv_scale; float threshold; uint first; };
Texture2D<float> now_ : register(t0);
Texture2D<float> lo : register(t1);
Texture2D<float> hi : register(t2);
Texture2D<float2> motion : register(t3);
RWTexture2D<float> changed : register(u0);
RWTexture2D<float> kept : register(u1);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) return;
    float s = now_[id.xy];
    kept[id.xy] = s;
    float c = 0.0f;
    if (first == 0u) {
        float2 to_mv = float2(mv_size) / float2(size);
        uint2 m = min(uint2((float2(id.xy) + 0.5f) * to_mv), mv_size - 1u);
        float2 q = float2(id.xy) + 0.5f + motion[m] * mv_scale / to_mv;
        if (all(q >= 0.0f) && all(q < float2(size))) {
            uint2 u = uint2(q);
            c = (s < lo[u] - threshold || s > hi[u] + threshold) ? 1.0f : 0.0f;
        }
    }
    changed[id.xy] = c;
}
"#;

/// v4's blend, in an in-between frame: the changed mask (t0, the mask's
/// size), the real frame before (t1) and after (t2) as presented, the
/// title's vectors (t3, the mask's size); the in-between frame (u0). Pixels
/// outside the widened band stay as made.
const BLEND: &str = r#"
#define RS "RootConstants(num32BitConstants=8, b0), DescriptorTable(SRV(t0, numDescriptors=4), UAV(u0, numDescriptors=1))"
cbuffer C : register(b0) { uint2 size; uint2 mask_size; float2 mv_scale; int radius; uint unused; };
Texture2D<float> changed : register(t0);
Texture2D<float4> before : register(t1);
Texture2D<float4> after : register(t2);
Texture2D<float2> motion : register(t3);
RWTexture2D<float4> out_ : register(u0);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) return;
    float2 to_mask = float2(mask_size) / float2(size);
    int2 m = int2((float2(id.xy) + 0.5f) * to_mask);
    int2 most = int2(mask_size) - 1;
    float hit = 0.0f;
    for (int dy = -radius; dy <= radius; dy++) {
        for (int dx = -radius; dx <= radius; dx++) {
            hit = max(hit, changed[clamp(m + int2(dx, dy), int2(0, 0), most)]);
        }
    }
    if (hit <= 0.0f) return;
    // The ground's motion in pixels of the picture (where it was a frame
    // before, as the title's vectors say), half of it each way.
    float2 v = motion[clamp(m, int2(0, 0), most)] * mv_scale / to_mask;
    int2 last = int2(size) - 1;
    int2 a = clamp(int2(float2(id.xy) + 0.5f - 0.5f * v), int2(0, 0), last);
    int2 b = clamp(int2(float2(id.xy) + 0.5f + 0.5f * v), int2(0, 0), last);
    float4 now_c = after[a];
    out_[id.xy] = float4(0.5f * (now_c.rgb + before[b].rgb), now_c.a);
}
"#;

/// Our textures and passes.
struct State {
    /// The passes: the 3x3 range, the change, the blend.
    minmax: Pass,
    change3: Pass,
    blend: Pass,
    /// Shader-visible heaps of views: the change's (the range pass's and the
    /// change's), the blend's.
    heaps: [ID3D12DescriptorHeap; 2],
    /// By the prepare pass's number (even, odd), its changed mask and the
    /// title's vectors, copied ([`change`]).
    pairs: [Option<(ID3D12Resource, ID3D12Resource, u64)>; 2],
    /// Their vectors' scale (to pixels of the mask's grid).
    scales: [[f32; 2]; 2],
    /// v4 on the lane of our own in-between frames ([`lane_blend`]).
    lane: LaneShadow,
    step: u32,
    /// The masks kept, in turn, and the changed mask; their size.
    kept: [ID3D12Resource; 2],
    changed: ID3D12Resource,
    /// The frame before's least and most over 3x3 (render size).
    lo: ID3D12Resource,
    hi: ID3D12Resource,
    size: (u32, u32),
    /// Which of `kept` holds the frame before's mask; whether one does.
    turn: usize,
    filled: bool,
    /// The next set of views of each heap.
    next: [u32; 2],
    /// Textures of an earlier size, kept: lists made before may still use
    /// them (a few MB, after a change of resolution).
    retired: Vec<ID3D12Resource>,
}

// SAFETY: interfaces of free-threaded objects, used behind a lock.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// A render-size one-channel texture of ours, read and written by shaders.
fn mask_texture(device: &ID3D12Device, size: (u32, u32)) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size.0),
        Height: size.1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe {
        device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            None,
            &mut texture,
        )
    }
    .ok()?;
    texture
}

/// A copy of the title's motion vectors (the kept vectors and frame):
/// its format and size, read and written by shaders, kept where shaders read
/// it.
fn motion_texture(device: &ID3D12Device, format: DXGI_FORMAT, size: (u32, u32)) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size.0),
        Height: size.1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, SHADER_READ, None, &mut texture) }.ok()?;
    texture
}

/// The state the kept vectors are in: read by shaders of every kind.
const SHADER_READ: D3D12_RESOURCE_STATES =
    D3D12_RESOURCE_STATES(D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0);

/// The views of the change a frame: the range pass's 3, the change's 6.
const CHANGE_VIEWS: u32 = 9;

/// A shader-visible heap of `count` views.
fn view_heap(device: &ID3D12Device, count: u32) -> Option<ID3D12DescriptorHeap> {
    // SAFETY: plain creation.
    unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: count,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        })
    }
    .ok()
}

/// The state, made at the first use for masks of `size` (made again at
/// another size, the frame before's mask then none).
fn state_for<'a>(guard: &'a mut Option<State>, device: &ID3D12Device, size: (u32, u32)) -> Option<&'a mut State> {
    if guard.as_ref().is_some_and(|s| s.size != size) {
        if let Some(s) = guard.as_mut() {
            let made = (mask_texture(device, size), mask_texture(device, size), mask_texture(device, size));
            let (Some(a), Some(b), Some(c)) = made else { return None };
            let (lo, hi) = (mask_texture(device, size)?, mask_texture(device, size)?);
            let old = std::mem::replace(&mut s.kept, [a, b]);
            s.retired.extend(old);
            s.retired.push(std::mem::replace(&mut s.changed, c));
            s.retired.push(std::mem::replace(&mut s.lo, lo));
            s.retired.push(std::mem::replace(&mut s.hi, hi));
            s.size = size;
            s.filled = false;
        }
        return guard.as_mut();
    }
    // (Made once: a pass that does not compile is not tried again.)
    static FAILED: AtomicBool = AtomicBool::new(false);
    if guard.is_none() && !FAILED.load(Relaxed) {
        let made = (|| {
            let (minmax, change3) = (pass(device, "minmax", MINMAX)?, pass(device, "change3", CHANGE3)?);
            let blend = pass(device, "blend", BLEND)?;
            let heaps = [view_heap(device, CHANGE_VIEWS * SETS)?, view_heap(device, 5 * SETS)?];
            // SAFETY: a plain query.
            let step = unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) };
            Some(State {
                minmax,
                change3,
                blend,
                heaps,
                pairs: [None, None],
                scales: [[1.0; 2]; 2],
                lane: LaneShadow::default(),
                step,
                kept: [mask_texture(device, size)?, mask_texture(device, size)?],
                changed: mask_texture(device, size)?,
                lo: mask_texture(device, size)?,
                hi: mask_texture(device, size)?,
                size,
                turn: 0,
                filled: false,
                next: [0, 0],
                retired: Vec::new(),
            })
        })();
        if made.is_none() {
            FAILED.store(true, Relaxed);
            tracing::warn!("frame generation's shadow mask: its passes or textures could not be made; it is off");
        }
        *guard = made;
    }
    guard.as_mut()
}

/// The CPU and GPU handles of view `i` of set `set` of `heap` (sets of
/// `per` views).
fn handles(heap: &ID3D12DescriptorHeap, step: u32, set: u32, per: u32, i: u32) -> (D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_GPU_DESCRIPTOR_HANDLE) {
    let at = (set * per + i) * step;
    // SAFETY: plain queries of a live heap.
    let (cpu, gpu) = unsafe { (heap.GetCPUDescriptorHandleForHeapStart(), heap.GetGPUDescriptorHandleForHeapStart()) };
    (D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + at as usize }, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu.ptr + u64::from(at) })
}

/// The format a view of a texture of `format` reads it in: a typeless one
/// as its float or unorm kin. Pure.
fn view_format(format: DXGI_FORMAT) -> DXGI_FORMAT {
    match format {
        DXGI_FORMAT_R16G16_TYPELESS => DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R32G32_TYPELESS => DXGI_FORMAT_R32G32_FLOAT,
        DXGI_FORMAT_R8_TYPELESS => DXGI_FORMAT_R8_UNORM,
        DXGI_FORMAT_R8G8B8A8_TYPELESS => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS => DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => DXGI_FORMAT_R10G10B10A2_UNORM,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        other => other,
    }
}

/// A view of 2D texture `texture` at `at`: read (`write` false) or written.
fn texture_view(device: &ID3D12Device, texture: &ID3D12Resource, at: D3D12_CPU_DESCRIPTOR_HANDLE, write: bool) {
    // SAFETY: a live resource; a plain query.
    let format = view_format(unsafe { texture.GetDesc() }.Format);
    // SAFETY: a live resource and a handle of our heap.
    unsafe {
        if write {
            let mut desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            desc.Anonymous.Texture2D = D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 };
            device.CreateUnorderedAccessView(texture, None, Some(&desc), at);
        } else {
            let mut desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                ..Default::default()
            };
            desc.Anonymous.Texture2D = D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 };
            device.CreateShaderResourceView(texture, Some(&desc), at);
        }
    }
}

/// The mask's size against the motion vectors' (both in pixels), and the
/// scale that takes the vectors to pixels of their grid, as the shader's
/// constants ([`CHANGE3`]'s `C`). Pure.
fn change_constants(size: (u32, u32), mv_size: (u32, u32), mv_scale: [f32; 2], first: bool) -> [u32; 8] {
    [
        size.0,
        size.1,
        mv_size.0.max(1),
        mv_size.1.max(1),
        mv_scale[0].to_bits(),
        mv_scale[1].to_bits(),
        THRESHOLD.to_bits(),
        u32::from(first),
    ]
}

/// At frame generation's prepare pass, on the title's list `list`, which
/// the upscaler's dispatch was just recorded on (what is bound is the
/// title's again before its next draw): the changed mask of this frame, kept
/// with the title's vectors by the pass's number `frame` ([`change`]).
/// `motion` is the title's motion vectors as given to the upscaler, in
/// `motion_state` (one shaders read), and `motion_scale` theirs.
pub(crate) fn prepare(
    list: &crate::external::Recording<'_>,
    motion: &ID3D12Resource,
    motion_state: D3D12_RESOURCE_STATES,
    motion_scale: [f32; 2],
    frame: u64,
) {
    if !on() {
        return;
    }
    let mask = MASK.load(Relaxed);
    if mask == 0 || !fresh(MASK_AT.load(Relaxed), crate::queue::title_presents()) {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    if motion_state.0 & read.0 == 0 {
        return;
    }
    // (The title's mask moved to a state shaders read, on its list.)
    let Some((now, _)) = list.texture(mask as This, read.0 as u32) else { return };
    // SAFETY: live resources; plain queries.
    let (desc, mv_desc) = unsafe { (now.GetDesc(), motion.GetDesc()) };
    let size = (desc.Width as u32, desc.Height);
    let mv_size = (mv_desc.Width as u32, mv_desc.Height);
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = state_for(&mut guard, &host.device, size) else { return };
    // (The passes read the vectors texel for texel at the mask's size.)
    if mv_size == size {
        if change(s, &host.device, list.commands(), (&now, motion, motion_state), (size, motion_scale, frame)).is_some() {
            s.turn = 1 - s.turn;
            s.filled = true;
        }
        return;
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::warn!(?size, ?mv_size, "frame generation's shadow mask (MUD_FG_SHADOW_MASK): the motion vectors are not at the mask's size; nothing done");
    });
    s.filled = false;
}

/// The change on `l` (the frame before's 3x3 range, then the change), with
/// the mask now and the title's vectors (`textures`) at the mask's size
/// (`sizes`: it, the vectors' scale, the prepare pass's number); the changed
/// mask and the vectors then copied and kept by that number for the blend.
/// `None` where its textures could not be made.
fn change(
    s: &mut State,
    device: &ID3D12Device,
    l: &ID3D12GraphicsCommandList,
    textures: (&ID3D12Resource, &ID3D12Resource, D3D12_RESOURCE_STATES),
    sizes: ((u32, u32), [f32; 2], u64),
) -> Option<()> {
    let (now, motion, motion_state) = textures;
    let (size, motion_scale, frame) = sizes;
    // SAFETY: a live resource; a plain query.
    let mv_format = unsafe { motion.GetDesc() }.Format;
    let k = (frame % 2) as usize;
    if s.pairs[k].as_ref().is_none_or(|(m, v, _)| {
        // SAFETY: live resources; plain queries.
        let (md, vd) = unsafe { (m.GetDesc(), v.GetDesc()) };
        (md.Width as u32, md.Height, vd.Format) != (size.0, size.1, mv_format)
    }) {
        let made = (mask_texture(device, size)?, motion_texture(device, mv_format, size)?);
        if let Some((a, b, _)) = s.pairs[k].replace((made.0, made.1, 0)) {
            s.retired.push(a);
            s.retired.push(b);
        }
    }
    let (before, kept) = (s.kept[s.turn].clone(), s.kept[1 - s.turn].clone());
    let (lo, hi) = (s.lo.clone(), s.hi.clone());
    let set = s.next[0];
    s.next[0] = (set + 1) % SETS;
    let heap = s.heaps[0].clone();
    let step = s.step;
    let at = |i: u32| handles(&heap, step, set, CHANGE_VIEWS, i);
    // The views: the range pass's (0-2), the change's (3-8).
    let views: [(&ID3D12Resource, bool); 9] = [
        (&before, false),
        (&lo, true),
        (&hi, true),
        (now, false),
        (&lo, false),
        (&hi, false),
        (motion, false),
        (&s.changed, true),
        (&kept, true),
    ];
    for (i, (texture, write)) in views.iter().enumerate() {
        texture_view(device, texture, at(i as u32).0, *write);
    }
    let first = !s.filled;
    let change = change_constants(size, size, motion_scale, first);
    let plain: [u32; 4] = [size.0, size.1, size.0, size.1];
    let groups = (size.0.div_ceil(8), size.1.div_ceil(8));
    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let tr = crate::host::transition;
    // SAFETY: an open list; our resources, kept by us (see [`prepare`]); the
    // title's, held by its list.
    unsafe {
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        // The frame before's 3x3 range.
        l.ResourceBarrier(&[tr(&lo, read, uav), tr(&hi, read, uav)]);
        l.SetComputeRootSignature(&s.minmax.root);
        l.SetPipelineState(&s.minmax.pso);
        l.SetComputeRoot32BitConstants(0, 4, plain.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, at(0).1);
        l.Dispatch(groups.0, groups.1, 1);
        l.ResourceBarrier(&[tr(&lo, uav, read), tr(&hi, uav, read)]);
        // The change.
        l.ResourceBarrier(&[tr(&s.changed, read, uav), tr(&kept, read, uav)]);
        l.SetComputeRootSignature(&s.change3.root);
        l.SetPipelineState(&s.change3.pso);
        l.SetComputeRoot32BitConstants(0, 8, change.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, at(3).1);
        l.Dispatch(groups.0, groups.1, 1);
        l.ResourceBarrier(&[tr(&s.changed, uav, read), tr(&kept, uav, read)]);
        // The changed mask and the title's vectors kept for the blend.
        if let Some((m, v, at)) = s.pairs[k].as_mut() {
            let copy = D3D12_RESOURCE_STATE_COPY_DEST;
            let source = D3D12_RESOURCE_STATE_COPY_SOURCE;
            l.ResourceBarrier(&[
                tr(&s.changed, read, source),
                tr(m, read, copy),
                tr(motion, motion_state, source),
                tr(v, SHADER_READ, copy),
            ]);
            l.CopyResource(&*m, &s.changed);
            l.CopyResource(&*v, motion);
            l.ResourceBarrier(&[
                tr(&s.changed, source, read),
                tr(m, copy, read),
                tr(motion, source, motion_state),
                tr(v, copy, SHADER_READ),
            ]);
            *at = frame;
        }
    }
    s.scales[k] = motion_scale;
    Some(())
}

/// Whether a texture of `format` can be written by v4's blend (typed
/// unordered access loads and stores), asked of `device` once a format.
fn format_fits(device: &ID3D12Device, format: DXGI_FORMAT) -> bool {
    static ASKED: Mutex<Vec<(i32, bool)>> = Mutex::new(Vec::new());
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&(_, fits)) = asked.iter().find(|(f, _)| *f == format.0) {
        return fits;
    }
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: format, ..Default::default() };
    // SAFETY: a plain query with its own struct.
    let fits = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_FORMAT_SUPPORT,
            std::ptr::from_mut(&mut support).cast(),
            size_of::<D3D12_FEATURE_DATA_FORMAT_SUPPORT>() as u32,
        )
    }
    .is_ok()
        && support.Support1.0 & D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW.0 != 0
        && support.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_LOAD.0 != 0
        && support.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE.0 != 0;
    if !fits {
        tracing::warn!(format = format.0, "frame generation's shadow mask: the frame's format takes no typed unordered access; no blend");
    }
    asked.push((format.0, fits));
    fits
}

/// v4's blend on `l`: views of `[mask, before, after, vectors, out]` in
/// the next set of its heap, the vectors' `scale`, the frames' `size`.
///
/// # Safety
/// An open list; live textures in states its shader reads them in (`out`
/// in the unordered-access state), kept until the list has run.
unsafe fn dispatch_blend(
    s: &mut State,
    device: &ID3D12Device,
    l: &ID3D12GraphicsCommandList,
    views: [&ID3D12Resource; 5],
    scale: [f32; 2],
    size: (u32, u32),
) {
    // SAFETY: a live resource; a plain query.
    let mask_size = unsafe { views[0].GetDesc() };
    let mask_size = (mask_size.Width as u32, mask_size.Height);
    let set = s.next[1];
    s.next[1] = (set + 1) % SETS;
    for (i, texture) in views.iter().enumerate() {
        texture_view(device, texture, handles(&s.heaps[1], s.step, set, 5, i as u32).0, i == 4);
    }
    let constants: [u32; 8] = [size.0, size.1, mask_size.0, mask_size.1, scale[0].to_bits(), scale[1].to_bits(), RADIUS, 0];
    // SAFETY: the caller's.
    unsafe {
        l.SetDescriptorHeaps(&[Some(s.heaps[1].clone())]);
        l.SetComputeRootSignature(&s.blend.root);
        l.SetPipelineState(&s.blend.pso);
        l.SetComputeRoot32BitConstants(0, 8, constants.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, handles(&s.heaps[1], s.step, set, 5, 0).1);
        l.Dispatch(size.0.div_ceil(8), size.1.div_ceil(8), 1);
    }
}

/// v4 on the lane of our own in-between frames (`crate::host::multi`,
/// `MUD_FRAMEGEN_ASYNC`, on by default; FSR's frame generation, which had a blend of
/// its own, was removed 2026-12-12). Textures of the lane's, each
/// resting in the common state as the lane's compute lists take them: by
/// the prepare pass's number (even, odd), the changed mask and the title's
/// vectors copied again from [`State::pairs`] ([`lane_inputs`]) with their
/// scale; the real frame before, as the lane saw it ([`lane_blend`]).
#[derive(Default)]
struct LaneShadow {
    inputs: [Option<(ID3D12Resource, ID3D12Resource, u64)>; 2],
    scales: [[f32; 2]; 2],
    before: Option<(ID3D12Resource, DXGI_FORMAT, (u32, u32))>,
    before_filled: bool,
}

/// A texture of `like`'s size and format, without unordered access, in the
/// common state: one of the lane's ([`LaneShadow`]).
fn common_like(device: &ID3D12Device, like: &ID3D12Resource) -> Option<ID3D12Resource> {
    // SAFETY: a live resource; a plain query.
    let mut desc = unsafe { like.GetDesc() };
    desc.Flags = D3D12_RESOURCE_FLAG_NONE;
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut texture) }
        .ok()?;
    texture
}

/// Whether two textures have the same size and format.
fn same_kind(a: &ID3D12Resource, b: &ID3D12Resource) -> bool {
    // SAFETY: live resources; plain queries.
    let (a, b) = unsafe { (a.GetDesc(), b.GetDesc()) };
    (a.Width, a.Height, a.Format) == (b.Width, b.Height, b.Format)
}

/// v4 on the lane, at the game's present on our line (`crate::host::multi`):
/// on `list`, the game queue's list that copies the game's picture for the
/// lane, the changed mask and the title's vectors of prepare pass `frame`
/// ([`change`]) copied into the lane's textures ([`LaneShadow`]), all kept by
/// `list`; [`lane_blend`] then makes the band afresh in the in-between
/// frame. Only for one in-between frame (`between`). The
/// lane waits for `list` on the card before it runs; the copies go by the
/// pass's number in turn (even, odd), so the next copy into these is two
/// game frames later.
pub(crate) fn lane_inputs(list: &crate::host::HostList, frame: u64, between: usize) {
    if mode() != 4 || between != 1 {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = guard.as_mut() else { return };
    let k = (frame % 2) as usize;
    let Some((mask, vectors)) = s.pairs[k].as_ref().filter(|(.., at)| *at == frame).map(|(m, v, _)| (m.clone(), v.clone()))
    else {
        return;
    };
    if s.lane.inputs[k].as_ref().is_none_or(|(m, v, _)| !same_kind(m, &mask) || !same_kind(v, &vectors)) {
        let (Some(m), Some(v)) = (common_like(&host.device, &mask), common_like(&host.device, &vectors)) else {
            return;
        };
        if let Some((a, b, _)) = s.lane.inputs[k].replace((m, v, 0)) {
            s.retired.push(a);
            s.retired.push(b);
        }
    }
    let Some((m, v, at)) = s.lane.inputs[k].as_mut() else { return };
    list.keep(&mask);
    list.keep(&vectors);
    list.keep(m);
    list.keep(v);
    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let (source, copy, common) = (D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON);
    let tr = crate::host::transition;
    // SAFETY: an open list of the game's queue; the textures kept by it. The
    // mask rests read by compute, the vectors by every kind ([`change`]).
    unsafe {
        let l = &list.list;
        l.ResourceBarrier(&[tr(&mask, read, source), tr(&vectors, SHADER_READ, source), tr(m, common, copy), tr(v, common, copy)]);
        l.CopyResource(&*m, &mask);
        l.CopyResource(&*v, &vectors);
        l.ResourceBarrier(&[tr(&mask, source, read), tr(&vectors, source, SHADER_READ), tr(m, copy, common), tr(v, copy, common)]);
    }
    *at = frame;
    s.lane.scales[k] = s.scales[k];
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::info!("frame generation's shadow mask v4 (MUD_FG_SHADOW_MASK=4): the band made afresh in our own in-between frames, on their lane");
    });
}

/// v4 on the lane's compute list `l`, after the in-between frame `out` was
/// made between the real frame before and `after` (the game's picture of
/// prepare pass `frame`), all in the common state: the band [`lane_inputs`]
/// copied for `frame` made afresh in `out`; then
/// `after` kept as the next frame's before. Each texture is left in the
/// common state.
pub(crate) fn lane_blend(l: &ID3D12GraphicsCommandList, frame: u64, out: &ID3D12Resource, after: &ID3D12Resource) {
    if mode() != 4 {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    // SAFETY: live resources; plain queries.
    let (out_desc, after_desc) = unsafe { (out.GetDesc(), after.GetDesc()) };
    let size = (out_desc.Width as u32, out_desc.Height);
    if (after_desc.Width as u32, after_desc.Height) != size || !format_fits(&host.device, view_format(out_desc.Format)) {
        return;
    }
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = guard.as_mut() else { return };
    if s.lane.before.as_ref().is_none_or(|(_, f, z)| (*f, *z) != (after_desc.Format, size)) {
        let Some(made) = common_like(&host.device, after) else { return };
        if let Some((old, ..)) = s.lane.before.replace((made, after_desc.Format, size)) {
            s.retired.push(old);
        }
        s.lane.before_filled = false;
    }
    let Some(before) = s.lane.before.as_ref().map(|(t, ..)| t.clone()) else { return };
    let k = (frame % 2) as usize;
    let inputs = s.lane.inputs[k].as_ref().filter(|(.., at)| *at == frame).map(|(m, v, _)| (m.clone(), v.clone()));
    let (common, read, uav) =
        (D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    if let Some((mask, vectors)) = inputs.filter(|_| s.lane.before_filled) {
        let scale = s.lane.scales[k];
        // SAFETY: the lane's open list; `out` and `after` held by the lane's
        // list until it has run, ours kept by the state.
        unsafe {
            barriers(l, &[(out, common, uav), (after, common, read), (&before, common, read), (&mask, common, read), (&vectors, common, read)]);
            dispatch_blend(s, &host.device, l, [&mask, &before, after, &vectors, out], scale, size);
            barriers(l, &[(out, uav, common), (after, read, common), (&before, read, common), (&mask, read, common), (&vectors, read, common)]);
        }
        BLENDED.fetch_add(1, Relaxed);
    }
    // This real frame, kept as the next one's before.
    let (source, copy) = (D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST);
    // SAFETY: as above.
    unsafe {
        barriers(l, &[(after, common, source), (&before, common, copy)]);
        l.CopyResource(&before, after);
        barriers(l, &[(after, source, common), (&before, copy, common)]);
    }
    s.lane.before_filled = true;
}

/// v4's generated frames blended, since the start (said with the counters).
static BLENDED: AtomicU64 = AtomicU64::new(0);

/// State changes on `l`, leaving out those whose states are the same (a
/// resource may be handed over in the state we read it in).
///
/// # Safety
/// An open list; live resources in the states given.
unsafe fn barriers(l: &ID3D12GraphicsCommandList, changes: &[(&ID3D12Resource, D3D12_RESOURCE_STATES, D3D12_RESOURCE_STATES)]) {
    let list: Vec<D3D12_RESOURCE_BARRIER> =
        changes.iter().filter(|(_, a, b)| a != b).map(|(r, a, b)| crate::host::transition(r, *a, *b)).collect();
    if !list.is_empty() {
        // SAFETY: the caller's.
        unsafe { l.ResourceBarrier(&list) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_writers_of_the_shadow_mask_are_the_tiled_shadow_passes() {
        assert!(writes_mask("CS_ShadowRenderTiledCascades"));
        assert!(writes_mask("CS_ShadowRenderTiledMiscAlphaCB"));
        assert!(!writes_mask("CS_RaytraceShadows_Mixed"));
        assert!(!writes_mask("VS_TiledLighting + TL_PS_PBR_MATERIAL"));
    }

    /// The passes' HLSL (and their root signatures) compile with FXC.
    #[test]
    fn the_passes_compile() {
        for (what, source) in [
            ("minmax", MINMAX),
            ("change3", CHANGE3),
            ("blend", BLEND),
        ] {
            let mut code: Option<ID3DBlob> = None;
            let mut errors: Option<ID3DBlob> = None;
            // SAFETY: the source lives through the call; the out pointers are ours.
            let compiled = unsafe {
                D3DCompile(
                    source.as_ptr().cast(),
                    source.len(),
                    PCSTR::null(),
                    None,
                    None,
                    s!("main"),
                    s!("cs_5_1"),
                    0,
                    0,
                    &mut code,
                    Some(&mut errors),
                )
            };
            let text = errors.map(|e| {
                // SAFETY: the blob's own bytes, alive while it is.
                String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(e.GetBufferPointer().cast::<u8>(), e.GetBufferSize()) })
                    .into_owned()
            });
            assert!(compiled.is_ok() && code.is_some(), "{what}: {}", text.unwrap_or_default());
        }
    }

    #[test]
    fn the_switch_reads_four_and_else_off() {
        assert_eq!(parse_mode(None), 0);
        assert_eq!(parse_mode(Some("0")), 0);
        assert_eq!(parse_mode(Some(" 4 ")), 4);
        assert_eq!(parse_mode(Some("4")), 4);
        assert_eq!(parse_mode(Some("5")), 0);
        // The removed v1 to v3: off, and said so.
        for removed in ["1", " 2 ", " 3 ", "on", "true"] {
            assert_eq!(parse_mode(Some(removed)), 0, "{removed}");
            assert!(removed_mode(Some(removed)), "{removed}");
        }
        assert!(!removed_mode(None) && !removed_mode(Some("4")) && !removed_mode(Some("0")));
    }

    #[test]
    fn a_mask_found_stays_in_use_for_a_few_presents() {
        assert!(fresh(100, 100) && fresh(100, 108));
        assert!(!fresh(100, 109));
        assert!(fresh(100, 90));
    }

    #[test]
    fn typeless_textures_are_read_as_their_kin() {
        assert_eq!(view_format(DXGI_FORMAT_R16G16_TYPELESS), DXGI_FORMAT_R16G16_FLOAT);
        assert_eq!(view_format(DXGI_FORMAT_R8_TYPELESS), DXGI_FORMAT_R8_UNORM);
        assert_eq!(view_format(DXGI_FORMAT_R11G11B10_FLOAT), DXGI_FORMAT_R11G11B10_FLOAT);
    }

    #[test]
    fn the_change_pass_is_told_sizes_scale_threshold_and_whether_first() {
        let c = change_constants((1706, 960), (2560, 1440), [1706.0, -960.0], true);
        assert_eq!(&c[..4], &[1706, 960, 2560, 1440]);
        assert_eq!((f32::from_bits(c[4]), f32::from_bits(c[5])), (1706.0, -960.0));
        assert_eq!((f32::from_bits(c[6]), c[7]), (THRESHOLD, 1));
        assert_eq!(change_constants((1, 1), (0, 0), [0.0; 2], false)[2..4], [1, 1]);
    }
}
