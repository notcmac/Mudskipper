//! `MUD_FG_SHADOW_MASK=1` (a test, off by default, 2026-12-11; the user's
//! report: with FSR frame generation, shadows flicker at the front and back
//! of a moving object): the pixels whose sun shadow changed between the two
//! real frames are shown from the newer real frame in the generated one,
//! not warped.
//!
//! The ground under a moving shadow is still, so its motion vectors are 0
//! while its colour changes; frame generation warps the still ground and
//! blends the two frames' shadow edges, and the edges flicker. FFX's frame
//! generation takes no mask; what it does not interpolate is the UI it is
//! given, laid over every presented frame. So:
//!
//! - the title's sun shadow mask (render size, `R8_UNORM`, written by its
//!   `CS_ShadowRenderTiled*` passes and read by the tiled lighting) is found
//!   when those passes bind it ([`binding`], [`uav_texture`]);
//! - at frame generation's prepare pass, on the title's list ([`prepare`]):
//!   `changed = |mask_now(p) - mask_before(p + motion(p))| > THRESHOLD`,
//!   the frame before's mask read where the title's motion vectors say the
//!   pixel was, so that the camera's own motion marks nothing; the mask is
//!   kept for the next frame (two textures of ours, in turn);
//! - at the present, after our overlay is drawn into the UI texture
//!   ([`patch`]): where the changed mask, widened by [`RADIUS`] render
//!   pixels, is set and our overlay drew nothing, the HUD-less picture of
//!   the real frame with alpha 1; elsewhere what the overlay drew, or
//!   nothing. The UI texture is then given to the swap chain every frame
//!   (`crate::framegen::Swap::overlay_patched`).
//!
//! Inside the mask the shadow's edge moves at the real frame rate, half a
//! frame early in the generated frame, instead of flickering. Off: nothing
//! of this runs, the UI texture is made and given as before.
//!
//! `MUD_FG_SHADOW_MASK=2` (v2, 2026-12-11; the user's drive: the patch is
//! right for shadows moving around a still camera, but the player's own
//! car's shadow, held on screen by the chase camera while the ground slides,
//! jitters): for each pixel near a changed one, the motion the shadow
//! itself moved with is looked for ([`SEARCH`]): the pixel's own vector
//! (the ground's), none (a caster held on screen), and the vectors 16 and
//! 32 pixels around it that differ from its own (the nearest moving
//! objects'), each scored by how well the frame before's mask, moved by it,
//! matches this frame's over a 5x5 block. A better match than the own
//! vector within [`TOLERANCE`]: frame generation is given that motion there,
//! in a copy of the title's motion vectors of ours (the title's own texture
//! is left as it is); no match: the patch as in v1; the own vector best:
//! nothing. Counted per frame on the log every 10 s: pixels given another
//! motion, patched, and left alone.
//!
//! `MUD_FG_SHADOW_MASK=3` (v3, 2026-12-11; the user's drive with v2: fast
//! driving still flickers, most changed pixels patched): the jitter of the
//! picture (FSR's sub-pixel camera offsets) no longer counts as a change,
//! nor does a shadow's edge moving by less than a pixel: a pixel has
//! changed only if this frame's mask is outside the range of the frame
//! before's 3x3 around where it was ([`MINMAX`], [`CHANGE3`]); the search
//! ([`SEARCH3`], per 2x2 pixels) tries, beside v2's candidates, rings whose
//! radius grows with the pixel's own motion, and the most different vector
//! of each 32x32 tile around (moving objects, [`TILES`]); and where nothing
//! fits and the pixel's own motion is fast (over [`FAST`] pixels a frame:
//! the camera moves), the pixel is left to FFX, not patched: the patch is
//! right for a still or slow camera only. Counted: moved, patched, left
//! alone, and left to FFX in fast motion.
//!
//! `MUD_FG_SHADOW_MASK=4` (v4, 2026-12-11; the user's drive with v3: still
//! flickery at medium speed): a pixel on a moving shadow's edge holds two
//! motions, the ground's (the camera's) and the shadow's (the caster's), and
//! no one vector interpolates both: v2 and v3's vectors made the ground's
//! texture slide in the band. So FFX is given the title's vectors as they
//! are, and in each generated frame the pixels of v3's (jitter-proof)
//! change band, widened by [`RADIUS`], are made afresh ([`blend`], from
//! FFX's generation callback): half of the real frame after, half of the
//! one before, each moved half way along the pixel's own (the ground's)
//! vector. The ground's texture stays in place and the shadow fades
//! between its two places, the same for every pixel and frame.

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

/// The most a block's mean difference may be for a motion to explain the
/// change there (v2, [`SEARCH`]).
const TOLERANCE: f32 = 0.05;

/// v3: the pixel's own motion, in render pixels a frame, over which an
/// unexplained change is left to FFX rather than patched ([`SEARCH3`]).
const FAST: f32 = 6.0;

/// `MUD_FG_SHADOW_MASK`'s value: `1` (v1, the patch), `2` (v2, the shadows'
/// own motion, the patch where none is found), else off. Pure.
fn parse_mode(value: Option<&str>) -> u8 {
    match value.map(str::trim) {
        Some("4") => 4,
        Some("3") => 3,
        Some("2") => 2,
        Some("1" | "on" | "true") => 1,
        _ => 0,
    }
}

/// The mode (`MUD_FG_SHADOW_MASK`), read once.
pub(crate) fn mode() -> u8 {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse_mode(std::env::var("MUD_FG_SHADOW_MASK").ok().as_deref());
        if mode > 0 {
            tracing::warn!(
                mode,
                "frame generation: pixels whose sun shadow changed are shown from the real frame (1), or moved with the shadow's own motion where found (2; 3: jitter-proof, wider search, left to FFX in fast motion), or made as a blend of the two real frames moved half way along the ground's vectors (4), in the generated ones (MUD_FG_SHADOW_MASK)"
            );
        }
        mode
    })
}

/// Whether it is on (`MUD_FG_SHADOW_MASK=1` or `2`).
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

/// The change pass ([`prepare`]): the mask now (t0), the frame before's
/// (t1), the title's motion vectors (t2); the changed mask (u0) and the
/// mask kept for the next frame (u1).
const CHANGE: &str = r#"
#define RS "RootConstants(num32BitConstants=8, b0), DescriptorTable(SRV(t0, numDescriptors=3), UAV(u0, numDescriptors=2))"
cbuffer C : register(b0) { uint2 size; uint2 mv_size; float2 mv_scale; float threshold; uint first; };
Texture2D<float> now_ : register(t0);
Texture2D<float> before : register(t1);
Texture2D<float2> motion : register(t2);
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
        // The title's vectors point to where the pixel was, in pixels of
        // their own grid once scaled.
        float2 v = motion[m] * mv_scale / to_mv;
        float2 q = float2(id.xy) + 0.5f + v;
        if (all(q >= 0.0f) && all(q < float2(size))) {
            c = abs(s - before[uint2(q)]) > threshold ? 1.0f : 0.0f;
        }
    }
    changed[id.xy] = c;
}
"#;

/// The patch pass ([`patch`]): the changed mask (t0) and the HUD-less
/// picture (t1); the UI texture (u0).
const PATCH: &str = r#"
#define RS "RootConstants(num32BitConstants=8, b0), DescriptorTable(SRV(t0, numDescriptors=2), UAV(u0, numDescriptors=1))"
cbuffer C : register(b0) { uint2 size; uint2 mask_size; uint keep_ui; int radius; uint2 unused; };
Texture2D<float> changed : register(t0);
Texture2D<float4> hudless : register(t1);
RWTexture2D<float4> ui : register(u0);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) return;
    if (keep_ui != 0u && ui[id.xy].a > 0.0f) return;
    int2 m = int2((float2(id.xy) + 0.5f) * float2(mask_size) / float2(size));
    int2 most = int2(mask_size) - 1;
    float hit = 0.0f;
    for (int dy = -radius; dy <= radius; dy++) {
        for (int dx = -radius; dx <= radius; dx++) {
            hit = max(hit, changed[clamp(m + int2(dx, dy), int2(0, 0), most)]);
        }
    }
    ui[id.xy] = hit > 0.0f ? float4(hudless[id.xy].rgb, 1.0f) : float4(0.0f, 0.0f, 0.0f, 0.0f);
}
"#;

/// The search pass of v2 ([`prepare`]): the changed mask (t0), the mask now
/// (t1), the frame before's (t2), the title's motion vectors (t3); our copy
/// of the vectors, with the shadows' own motion where found (u0), the mask
/// of the pixels left to the patch (u1), and the counters (u2: given
/// another motion, patched, left alone).
const SEARCH: &str = r#"
#define RS "RootConstants(num32BitConstants=8, b0), DescriptorTable(SRV(t0, numDescriptors=4), UAV(u0, numDescriptors=3))"
cbuffer C : register(b0) { uint2 size; uint2 mv_size; float2 mv_scale; float tolerance; uint first; };
Texture2D<float> changed : register(t0);
Texture2D<float> now_ : register(t1);
Texture2D<float> before : register(t2);
Texture2D<float2> motion : register(t3);
RWTexture2D<float2> moved : register(u0);
RWTexture2D<float> patched : register(u1);
RWByteAddressBuffer counts : register(u2);
groupshared uint g_counts[3];
static const int2 DIRS[8] = { int2(1, 0), int2(-1, 0), int2(0, 1), int2(0, -1), int2(1, 1), int2(-1, -1), int2(1, -1), int2(-1, 1) };
int2 at_(int2 p) { return clamp(p, int2(0, 0), int2(size) - 1); }
float2 vector_at(int2 p) {
    float2 to_mv = float2(mv_size) / float2(size);
    uint2 m = min(uint2((float2(at_(p)) + 0.5f) * to_mv), mv_size - 1u);
    return motion[m];
}
// A vector in render pixels: where the pixel was in the frame before.
float2 pixels(float2 v) { return v * mv_scale * float2(size) / float2(mv_size); }
// How far the frame before's mask, moved by d, is from this frame's over the
// 5x5 block around p (a sample out of the picture counts as all wrong).
float cost(int2 p, float2 d) {
    float e = 0.0f;
    for (int dy = -2; dy <= 2; dy++) {
        for (int dx = -2; dx <= 2; dx++) {
            int2 a = at_(p + int2(dx, dy));
            float2 q = float2(a) + 0.5f + d;
            if (all(q >= 0.0f) && all(q < float2(size))) {
                e += abs(now_[a] - before[uint2(q)]);
            } else {
                e += 1.0f;
            }
        }
    }
    return e / 25.0f;
}
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    if (gi < 3u) g_counts[gi] = 0u;
    GroupMemoryBarrierWithGroupSync();
    uint decision = 0u;
    if (all(id.xy < size)) {
        int2 p = int2(id.xy);
        float2 own = vector_at(p);
        float2 out_v = own;
        float near_ = 0.0f;
        if (first == 0u) {
            for (int dy = -1; dy <= 1; dy++) {
                for (int dx = -1; dx <= 1; dx++) {
                    near_ = max(near_, changed[at_(p + int2(dx, dy))]);
                }
            }
        }
        if (near_ > 0.0f) {
            float2 own_px = pixels(own);
            float best = cost(p, own_px);
            float2 best_v = own;
            bool other = false;
            float c0 = cost(p, float2(0.0f, 0.0f));
            if (length(own_px) > 1.0f && c0 + 1e-4f < best) {
                best = c0;
                best_v = float2(0.0f, 0.0f);
                other = true;
            }
            for (int r = 16; r <= 32; r += 16) {
                for (int k = 0; k < 8; k++) {
                    float2 v = vector_at(p + DIRS[k] * r);
                    float2 v_px = pixels(v);
                    if (length(v_px - own_px) > 1.0f) {
                        float c = cost(p, v_px);
                        if (c + 1e-4f < best) {
                            best = c;
                            best_v = v;
                            other = true;
                        }
                    }
                }
            }
            if (best >= tolerance) {
                decision = 2u;
            } else if (other) {
                decision = 1u;
                out_v = best_v;
            } else {
                decision = 3u;
            }
        }
        moved[id.xy] = out_v;
        patched[id.xy] = decision == 2u ? 1.0f : 0.0f;
    }
    uint was;
    if (decision != 0u) InterlockedAdd(g_counts[decision - 1u], 1u, was);
    GroupMemoryBarrierWithGroupSync();
    if (gi < 3u && g_counts[gi] != 0u) counts.InterlockedAdd(gi * 4u, g_counts[gi], was);
}
"#;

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

/// v3: per 32x32 tile of the mask's grid, the mean of the title's vectors
/// and the one farthest from it (a moving object's, most likely): t0 the
/// vectors; u0 the tiles (mean in xy, farthest in zw, the title's units).
const TILES: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), DescriptorTable(SRV(t0, numDescriptors=1), UAV(u0, numDescriptors=1))"
cbuffer C : register(b0) { uint2 size; uint2 mv_size; };
Texture2D<float2> motion : register(t0);
RWTexture2D<float4> tiles : register(u0);
groupshared float3 g_sum[64];
groupshared float3 g_far[64];
float2 vector_at(int2 p) {
    float2 to_mv = float2(mv_size) / float2(size);
    uint2 m = min(uint2((float2(p) + 0.5f) * to_mv), mv_size - 1u);
    return motion[m];
}
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 gid : SV_GroupID, uint3 gt : SV_GroupThreadID, uint gi : SV_GroupIndex) {
    int2 base = int2(gid.xy) * 32 + int2(gt.xy) * 4;
    float3 sum = float3(0.0f, 0.0f, 0.0f);
    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 4; x++) {
            int2 p = base + int2(x, y);
            if (all(p < int2(size))) sum += float3(vector_at(p), 1.0f);
        }
    }
    g_sum[gi] = sum;
    GroupMemoryBarrierWithGroupSync();
    for (uint s = 32u; s > 0u; s >>= 1u) {
        if (gi < s) g_sum[gi] += g_sum[gi + s];
        GroupMemoryBarrierWithGroupSync();
    }
    float2 mean = g_sum[0].z > 0.0f ? g_sum[0].xy / g_sum[0].z : float2(0.0f, 0.0f);
    float3 far_ = float3(mean, 0.0f);
    for (int y2 = 0; y2 < 4; y2++) {
        for (int x2 = 0; x2 < 4; x2++) {
            int2 p = base + int2(x2, y2);
            if (all(p < int2(size))) {
                float2 v = vector_at(p);
                float d = length(v - mean);
                if (d > far_.z) far_ = float3(v, d);
            }
        }
    }
    g_far[gi] = far_;
    GroupMemoryBarrierWithGroupSync();
    for (uint s2 = 32u; s2 > 0u; s2 >>= 1u) {
        if (gi < s2 && g_far[gi + s2].z > g_far[gi].z) g_far[gi] = g_far[gi + s2];
        GroupMemoryBarrierWithGroupSync();
    }
    if (gi == 0u) tiles[gid.xy] = float4(mean, g_far[0].xy);
}
"#;

/// v3's search, one thread per 2x2 pixels: the changed mask (t0), the mask
/// now (t1), the frame before's least and most over 3x3 (t2, t3), the
/// title's vectors (t4), the tiles (t5); our copy of the vectors (u0), the
/// pixels left to the patch (u1), the counters (u2: moved, patched, left
/// alone, left to FFX in fast motion).
const SEARCH3: &str = r#"
#define RS "RootConstants(num32BitConstants=9, b0), DescriptorTable(SRV(t0, numDescriptors=6), UAV(u0, numDescriptors=3))"
cbuffer C : register(b0) { uint2 size; uint2 mv_size; float2 mv_scale; float tolerance; uint first; float fast; };
Texture2D<float> changed : register(t0);
Texture2D<float> now_ : register(t1);
Texture2D<float> lo : register(t2);
Texture2D<float> hi : register(t3);
Texture2D<float2> motion : register(t4);
Texture2D<float4> tiles : register(t5);
RWTexture2D<float2> moved : register(u0);
RWTexture2D<float> patched : register(u1);
RWByteAddressBuffer counts : register(u2);
static const float2 DIRS[8] = { float2(1, 0), float2(-1, 0), float2(0, 1), float2(0, -1), float2(0.7071f, 0.7071f), float2(-0.7071f, -0.7071f), float2(0.7071f, -0.7071f), float2(-0.7071f, 0.7071f) };
groupshared uint g_counts[4];
int2 at_(int2 p) { return clamp(p, int2(0, 0), int2(size) - 1); }
float2 vector_at(int2 p) {
    float2 to_mv = float2(mv_size) / float2(size);
    uint2 m = min(uint2((float2(at_(p)) + 0.5f) * to_mv), mv_size - 1u);
    return motion[m];
}
float2 pixels(float2 v) { return v * mv_scale * float2(size) / float2(mv_size); }
// How far this frame's mask over the 3x3 around p is from the frame
// before's range where it was, moved by d (out of the picture: all wrong).
float cost(int2 p, float2 d) {
    float e = 0.0f;
    for (int dy = -1; dy <= 1; dy++) {
        for (int dx = -1; dx <= 1; dx++) {
            int2 a = at_(p + int2(dx, dy));
            float2 q = float2(a) + 0.5f + d;
            if (all(q >= 0.0f) && all(q < float2(size))) {
                uint2 u = uint2(q);
                float v = now_[a];
                e += max(0.0f, max(lo[u] - v, v - hi[u]));
            } else {
                e += 1.0f;
            }
        }
    }
    return e / 9.0f;
}
void consider(int2 p, float2 v, float2 own_px, inout float best, inout float2 best_v, inout bool other) {
    float2 v_px = pixels(v);
    if (length(v_px - own_px) <= 1.0f) return;
    float c = cost(p, v_px);
    if (c + 1e-4f < best) {
        best = c;
        best_v = v;
        other = true;
    }
}
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    if (gi < 4u) g_counts[gi] = 0u;
    GroupMemoryBarrierWithGroupSync();
    int2 p0 = int2(id.xy) * 2;
    uint decision = 0u;
    uint inside = 0u;
    if (all(p0 < int2(size))) {
        float near_ = 0.0f;
        if (first == 0u) {
            for (int dy = -1; dy <= 2; dy++) {
                for (int dx = -1; dx <= 2; dx++) {
                    near_ = max(near_, changed[at_(p0 + int2(dx, dy))]);
                }
            }
        }
        float2 chosen = float2(0.0f, 0.0f);
        bool use_chosen = false;
        if (near_ > 0.0f) {
            float2 own = vector_at(p0);
            float2 own_px = pixels(own);
            float speed = length(own_px);
            float best = cost(p0, own_px);
            float2 best_v = own;
            bool other = false;
            consider(p0, float2(0.0f, 0.0f), own_px, best, best_v, other);
            float r1 = max(16.0f, 2.0f * speed);
            for (int k = 0; k < 8; k++) {
                consider(p0, vector_at(p0 + int2(DIRS[k] * r1)), own_px, best, best_v, other);
                consider(p0, vector_at(p0 + int2(DIRS[k] * (2.0f * r1))), own_px, best, best_v, other);
            }
            int2 tile_most = int2((size + 31u) / 32u) - 1;
            int2 t = p0 / 32;
            for (int ty = -1; ty <= 1; ty++) {
                for (int tx = -1; tx <= 1; tx++) {
                    float4 tv = tiles[clamp(t + int2(tx, ty), int2(0, 0), tile_most)];
                    consider(p0, tv.zw, own_px, best, best_v, other);
                }
            }
            if (best < tolerance && other) {
                decision = 1u;
                chosen = best_v;
                use_chosen = true;
            } else if (best >= tolerance) {
                decision = speed > fast ? 4u : 2u;
            } else {
                decision = 3u;
            }
        }
        for (int y = 0; y <= 1; y++) {
            for (int x = 0; x <= 1; x++) {
                int2 p = p0 + int2(x, y);
                if (all(p < int2(size))) {
                    moved[p] = use_chosen ? chosen : vector_at(p);
                    patched[p] = decision == 2u ? 1.0f : 0.0f;
                    inside += 1u;
                }
            }
        }
    }
    uint was;
    if (decision != 0u) InterlockedAdd(g_counts[decision - 1u], inside, was);
    GroupMemoryBarrierWithGroupSync();
    if (gi < 4u && g_counts[gi] != 0u) counts.InterlockedAdd(gi * 4u, g_counts[gi], was);
}
"#;

/// v4's blend, in a generated frame: the changed mask (t0, the mask's
/// size), the real frame before (t1) and after (t2) as presented, the
/// title's vectors (t3, the mask's size); the generated frame (u0). Pixels
/// outside the widened band stay FFX's.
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
    change: Pass,
    patch: Pass,
    search: Pass,
    /// v3's passes: the 3x3 range, the change, the tiles, the search.
    minmax: Pass,
    change3: Pass,
    tiles: Pass,
    search3: Pass,
    blend: Pass,
    /// Shader-visible heaps of views: the change pass's, the patch's, the
    /// search's, v3's (all four passes'), v4's blend's.
    heaps: [ID3D12DescriptorHeap; 5],
    /// v4: by the prepare pass's number (even, odd), its changed mask and
    /// the title's vectors, copied ([`v3`]); the real frame before, as
    /// presented, and whether it holds one ([`blend`]).
    pairs: [Option<(ID3D12Resource, ID3D12Resource, u64)>; 2],
    /// Their vectors' scale (to pixels of the mask's grid).
    scales: [[f32; 2]; 2],
    before_frame: Option<(ID3D12Resource, DXGI_FORMAT, (u32, u32))>,
    before_filled: bool,
    step: u32,
    /// The masks kept, in turn, and the changed mask; their size.
    kept: [ID3D12Resource; 2],
    changed: ID3D12Resource,
    /// v2: the pixels left to the patch (render size), our copy of the
    /// title's motion vectors (made for their format and size), the
    /// counters and their read-back.
    patched: ID3D12Resource,
    moved: Option<(ID3D12Resource, DXGI_FORMAT, (u32, u32))>,
    /// v3: the frame before's least and most over 3x3 (render size), and
    /// the tiles (one texel per 32x32 pixels).
    lo: ID3D12Resource,
    hi: ID3D12Resource,
    tiles_texture: ID3D12Resource,
    counts: ID3D12Resource,
    readback: ID3D12Resource,
    counted: Counted,
    /// Whether this frame's search ran (then the patch takes `patched`, not
    /// `changed`).
    searched: bool,
    size: (u32, u32),
    /// Which of `kept` holds the frame before's mask; whether one does.
    turn: usize,
    filled: bool,
    /// The next set of views of each heap.
    next: [u32; 5],
    /// Textures of an earlier size, kept: lists made before may still use
    /// them (a few MB, after a change of resolution).
    retired: Vec<ID3D12Resource>,
}

// SAFETY: interfaces of free-threaded objects, used behind a lock.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Whether a changed mask was made for the frame being presented.
static READY: AtomicBool = AtomicBool::new(false);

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

/// A 16-byte buffer in a heap of `kind`, in `state` (the counters with
/// unordered access, their read-back).
fn buffer(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: 16,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if kind == D3D12_HEAP_TYPE_DEFAULT { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.ok()?;
    made
}

/// Our copy of the title's motion vectors (v2): its format and size, read
/// and written by shaders, kept where shaders read it.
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

/// The state our motion copy is kept in: read by shaders of every kind (FFX
/// reads it as `STATE_PIXEL_COMPUTE_READ`).
const SHADER_READ: D3D12_RESOURCE_STATES =
    D3D12_RESOURCE_STATES(D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0);

/// The counters as last read back (running totals: given another motion,
/// patched, left alone), the frames since the last line, and when that was
/// and when they were last copied.
#[derive(Default)]
struct Counted {
    totals: [u32; 4],
    frames: u64,
    line: Option<std::time::Instant>,
    copied: Option<std::time::Instant>,
}

/// The change of running 32-bit totals from `before` to `now`, wrapping. Pure.
fn added(before: [u32; 4], now: [u32; 4]) -> [u32; 4] {
    [0, 1, 2, 3].map(|i| now[i].wrapping_sub(before[i]))
}

/// v3's views a frame: the range pass 3, the change 6, the tiles 2, the
/// search 9.
const V3_VIEWS: u32 = 20;

/// The size of v3's tiles texture for a mask of `size`: one texel per 32x32
/// pixels. Pure.
fn tiles_size(size: (u32, u32)) -> (u32, u32) {
    (size.0.div_ceil(32).max(1), size.1.div_ceil(32).max(1))
}

/// v3's tiles texture (mean and farthest vector per tile, 16-bit floats).
fn tiles_texture(device: &ID3D12Device, size: (u32, u32)) -> Option<ID3D12Resource> {
    let (w, h) = tiles_size(size);
    motion_texture(device, DXGI_FORMAT_R16G16B16A16_FLOAT, (w, h))
}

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
            let d = mask_texture(device, size)?;
            let (lo, hi, tiles) = (mask_texture(device, size)?, mask_texture(device, size)?, tiles_texture(device, size)?);
            let old = std::mem::replace(&mut s.kept, [a, b]);
            s.retired.extend(old);
            s.retired.push(std::mem::replace(&mut s.changed, c));
            s.retired.push(std::mem::replace(&mut s.patched, d));
            s.retired.push(std::mem::replace(&mut s.lo, lo));
            s.retired.push(std::mem::replace(&mut s.hi, hi));
            s.retired.push(std::mem::replace(&mut s.tiles_texture, tiles));
            s.size = size;
            s.filled = false;
        }
        return guard.as_mut();
    }
    // (Made once: a pass that does not compile is not tried again.)
    static FAILED: AtomicBool = AtomicBool::new(false);
    if guard.is_none() && !FAILED.load(Relaxed) {
        let made = (|| {
            let change = pass(device, "change", CHANGE)?;
            let patch = pass(device, "patch", PATCH)?;
            let search = pass(device, "search", SEARCH)?;
            let (minmax, change3) = (pass(device, "minmax", MINMAX)?, pass(device, "change3", CHANGE3)?);
            let (tiles, search3) = (pass(device, "tiles", TILES)?, pass(device, "search3", SEARCH3)?);
            let blend = pass(device, "blend", BLEND)?;
            let heaps = [
                view_heap(device, 5 * SETS)?,
                view_heap(device, 3 * SETS)?,
                view_heap(device, 7 * SETS)?,
                view_heap(device, V3_VIEWS * SETS)?,
                view_heap(device, 5 * SETS)?,
            ];
            // SAFETY: a plain query.
            let step = unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) };
            Some(State {
                change,
                patch,
                search,
                minmax,
                change3,
                tiles,
                search3,
                blend,
                heaps,
                pairs: [None, None],
                scales: [[1.0; 2]; 2],
                before_frame: None,
                before_filled: false,
                step,
                kept: [mask_texture(device, size)?, mask_texture(device, size)?],
                changed: mask_texture(device, size)?,
                patched: mask_texture(device, size)?,
                moved: None,
                lo: mask_texture(device, size)?,
                hi: mask_texture(device, size)?,
                tiles_texture: tiles_texture(device, size)?,
                counts: buffer(device, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)?,
                readback: buffer(device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST)?,
                counted: Counted::default(),
                searched: false,
                size,
                turn: 0,
                filled: false,
                next: [0, 0, 0, 0, 0],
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
/// constants (`CHANGE`'s `C`). Pure.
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
/// title's again before its next draw), before FFX's pass: the changed mask
/// of this frame; with v2, the shadows' own motion looked for. `motion` is
/// the title's motion vectors as given to FFX, in `motion_state` (one
/// shaders read), and `motion_scale` theirs. With v2, our copy of the
/// vectors for FFX's prepare pass in place of the title's (in
/// [`SHADER_READ`]); `None`: the title's as they are.
pub(crate) fn prepare(
    list: &crate::external::Recording<'_>,
    motion: &ID3D12Resource,
    motion_state: D3D12_RESOURCE_STATES,
    motion_scale: [f32; 2],
    frame: u64,
) -> Option<ID3D12Resource> {
    READY.store(false, Relaxed);
    if !on() {
        return None;
    }
    let mask = MASK.load(Relaxed);
    if mask == 0 || !fresh(MASK_AT.load(Relaxed), crate::queue::title_presents()) {
        return None;
    }
    let host = crate::host::host()?;
    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    if motion_state.0 & read.0 == 0 {
        return None;
    }
    // (The title's mask moved to a state shaders read, on its list.)
    let (now, _) = list.texture(mask as This, read.0 as u32)?;
    // SAFETY: live resources; plain queries.
    let (desc, mv_desc) = unsafe { (now.GetDesc(), motion.GetDesc()) };
    let size = (desc.Width as u32, desc.Height);
    let mv_size = (mv_desc.Width as u32, mv_desc.Height);
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = state_for(&mut guard, &host.device, size)?;
    // (v3 and v4: their own passes, where the vectors are at the mask's
    // size; v4 gives FFX the title's vectors.)
    if mode() >= 3 && mv_size == size {
        let moved = v3(s, &host.device, list.commands(), (&now, motion, motion_state), (size, motion_scale, frame));
        s.searched = moved.is_some();
        s.turn = 1 - s.turn;
        s.filled = true;
        READY.store(true, Relaxed);
        return moved;
    }
    if mode() >= 3 {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(?size, ?mv_size, "frame generation's shadow mask (MUD_FG_SHADOW_MASK=3): the motion vectors are not at the mask's size; the patch alone, as with 1");
        });
    }
    let set = s.next[0];
    s.next[0] = (set + 1) % SETS;
    let (before, kept) = (s.kept[s.turn].clone(), s.kept[1 - s.turn].clone());
    let views = [(&now, false), (&before, false), (motion, false), (&s.changed, true), (&kept, true)];
    for (i, (texture, write)) in views.iter().enumerate() {
        texture_view(&host.device, texture, handles(&s.heaps[0], s.step, set, 5, i as u32).0, *write);
    }
    let first = !s.filled;
    let constants = change_constants(size, mv_size, motion_scale, first);
    let l = list.commands();
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    // SAFETY: an open list; our textures, kept by us while it may run (they
    // go only with a new size, after the lists of that frame ran: the swap
    // chain was made again); the title's, held by its list.
    unsafe {
        l.ResourceBarrier(&[
            crate::host::transition(&s.changed, read, uav),
            crate::host::transition(&kept, read, uav),
        ]);
        l.SetDescriptorHeaps(&[Some(s.heaps[0].clone())]);
        l.SetComputeRootSignature(&s.change.root);
        l.SetPipelineState(&s.change.pso);
        l.SetComputeRoot32BitConstants(0, 8, constants.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, handles(&s.heaps[0], s.step, set, 5, 0).1);
        l.Dispatch(size.0.div_ceil(8), size.1.div_ceil(8), 1);
        l.ResourceBarrier(&[
            crate::host::transition(&s.changed, uav, read),
            crate::host::transition(&kept, uav, read),
        ]);
    }
    let moved = if mode() == 2 { search(s, &host.device, l, (&now, &before, motion), (size, mv_size, motion_scale, first)) } else { None };
    s.searched = moved.is_some();
    s.turn = 1 - s.turn;
    s.filled = true;
    READY.store(true, Relaxed);
    moved
}

/// v2's search pass on `l`, after the change pass: our copy of the title's
/// motion vectors with the shadows' own motion where found, the mask of the
/// pixels left to the patch, and the counters (copied back once a second,
/// said every 10 s). `textures`: the mask now, the frame before's, the
/// title's vectors; `sizes`: the mask's, the vectors', their scale, whether
/// this is the first frame (nothing to compare with).
fn search(
    s: &mut State,
    device: &ID3D12Device,
    l: &ID3D12GraphicsCommandList,
    textures: (&ID3D12Resource, &ID3D12Resource, &ID3D12Resource),
    sizes: ((u32, u32), (u32, u32), [f32; 2], bool),
) -> Option<ID3D12Resource> {
    let (now, before, motion) = textures;
    let (size, mv_size, motion_scale, first) = sizes;
    // (Our copy is written texel for texel at the mask's grid: vectors on
    // another grid stay the title's, and the patch does as in v1.)
    if mv_size != size {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(?size, ?mv_size, "frame generation's shadow mask (MUD_FG_SHADOW_MASK=2): the motion vectors are not at the mask's size; the patch alone, as with 1");
        });
        return None;
    }
    // SAFETY: a live resource; a plain query.
    let mv_format = unsafe { motion.GetDesc() }.Format;
    if s.moved.as_ref().is_none_or(|(_, f, z)| (*f, *z) != (mv_format, mv_size)) {
        let made = motion_texture(device, mv_format, mv_size)?;
        if let Some((old, ..)) = s.moved.replace((made, mv_format, mv_size)) {
            s.retired.push(old);
        }
    }
    let moved = s.moved.as_ref()?.0.clone();
    let set = s.next[2];
    s.next[2] = (set + 1) % SETS;
    let views = [(&s.changed, false), (now, false), (before, false), (motion, false), (&moved, true), (&s.patched, true)];
    for (i, (texture, write)) in views.iter().enumerate() {
        texture_view(device, texture, handles(&s.heaps[2], s.step, set, 7, i as u32).0, *write);
    }
    let counts_at = handles(&s.heaps[2], s.step, set, 7, 6).0;
    let mut raw = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        ..Default::default()
    };
    raw.Anonymous.Buffer = D3D12_BUFFER_UAV { FirstElement: 0, NumElements: 4, StructureByteStride: 0, CounterOffsetInBytes: 0, Flags: D3D12_BUFFER_UAV_FLAG_RAW };
    let mut constants = change_constants(size, mv_size, motion_scale, first);
    constants[6] = TOLERANCE.to_bits();
    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let copy_now = s.counted.copied.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1));
    // SAFETY: an open list; our resources, kept by us (see [`prepare`]).
    unsafe {
        device.CreateUnorderedAccessView(&s.counts, None, Some(&raw), counts_at);
        l.ResourceBarrier(&[
            crate::host::transition(&moved, SHADER_READ, uav),
            crate::host::transition(&s.patched, read, uav),
        ]);
        l.SetDescriptorHeaps(&[Some(s.heaps[2].clone())]);
        l.SetComputeRootSignature(&s.search.root);
        l.SetPipelineState(&s.search.pso);
        l.SetComputeRoot32BitConstants(0, 8, constants.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, handles(&s.heaps[2], s.step, set, 7, 0).1);
        l.Dispatch(size.0.div_ceil(8), size.1.div_ceil(8), 1);
        l.ResourceBarrier(&[
            crate::host::transition(&moved, uav, SHADER_READ),
            crate::host::transition(&s.patched, uav, read),
        ]);
        if copy_now {
            l.ResourceBarrier(&[crate::host::transition(&s.counts, uav, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            l.CopyBufferRegion(&s.readback, 0, &s.counts, 0, 16);
            l.ResourceBarrier(&[crate::host::transition(&s.counts, D3D12_RESOURCE_STATE_COPY_SOURCE, uav)]);
        }
    }
    s.counted.frames += 1;
    if copy_now {
        s.counted.copied = Some(std::time::Instant::now());
        say_counts(s);
    }
    Some(moved)
}

/// v3's four passes on `l` (the frame before's 3x3 range, the change, the
/// tiles, the search), with the mask now and the title's vectors
/// (`textures`) at the mask's size (`sizes`: it, the vectors' scale): our
/// copy of the vectors for FFX, or `None` where it could not be made.
fn v3(
    s: &mut State,
    device: &ID3D12Device,
    l: &ID3D12GraphicsCommandList,
    textures: (&ID3D12Resource, &ID3D12Resource, D3D12_RESOURCE_STATES),
    sizes: ((u32, u32), [f32; 2], u64),
) -> Option<ID3D12Resource> {
    let (now, motion, motion_state) = textures;
    let (size, motion_scale, frame) = sizes;
    // (v4: this frame's changed mask and the title's vectors kept by the
    // prepare pass's number, for the blend in the generated frame.)
    if mode() == 4 {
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
    }
    // SAFETY: a live resource; a plain query.
    let mv_format = unsafe { motion.GetDesc() }.Format;
    if s.moved.as_ref().is_none_or(|(_, f, z)| (*f, *z) != (mv_format, size)) {
        let made = motion_texture(device, mv_format, size)?;
        if let Some((old, ..)) = s.moved.replace((made, mv_format, size)) {
            s.retired.push(old);
        }
    }
    let moved = s.moved.as_ref()?.0.clone();
    let (before, kept) = (s.kept[s.turn].clone(), s.kept[1 - s.turn].clone());
    let (lo, hi, tiles) = (s.lo.clone(), s.hi.clone(), s.tiles_texture.clone());
    let set = s.next[3];
    s.next[3] = (set + 1) % SETS;
    let heap = s.heaps[3].clone();
    let step = s.step;
    let at = |i: u32| handles(&heap, step, set, V3_VIEWS, i);
    // The views: the range pass's (0-2), the change's (3-8), the tiles'
    // (9-10), the search's (11-19; 19 the counters, raw).
    let views: [(&ID3D12Resource, bool); 19] = [
        (&before, false),
        (&lo, true),
        (&hi, true),
        (now, false),
        (&lo, false),
        (&hi, false),
        (motion, false),
        (&s.changed, true),
        (&kept, true),
        (motion, false),
        (&tiles, true),
        (&s.changed, false),
        (now, false),
        (&lo, false),
        (&hi, false),
        (motion, false),
        (&tiles, false),
        (&moved, true),
        (&s.patched, true),
    ];
    for (i, (texture, write)) in views.iter().enumerate() {
        texture_view(device, texture, at(i as u32).0, *write);
    }
    let mut raw = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        ..Default::default()
    };
    raw.Anonymous.Buffer = D3D12_BUFFER_UAV { FirstElement: 0, NumElements: 4, StructureByteStride: 0, CounterOffsetInBytes: 0, Flags: D3D12_BUFFER_UAV_FLAG_RAW };
    let first = !s.filled;
    let change = change_constants(size, size, motion_scale, first);
    let mut search = [0u32; 9];
    search[..8].copy_from_slice(&change);
    search[6] = TOLERANCE.to_bits();
    search[8] = FAST.to_bits();
    let plain: [u32; 4] = [size.0, size.1, size.0, size.1];
    let groups = (size.0.div_ceil(8), size.1.div_ceil(8));
    let tile_groups = tiles_size(size);
    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let copy_now = s.counted.copied.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1));
    let tr = crate::host::transition;
    // SAFETY: an open list; our resources, kept by us (see [`prepare`]); the
    // title's, held by its list.
    unsafe {
        device.CreateUnorderedAccessView(&s.counts, None, Some(&raw), at(19).0);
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
        // v4: the changed mask and the title's vectors kept for the blend;
        // no tiles, no search, FFX given the title's vectors.
        if mode() == 4 {
            let k = (frame % 2) as usize;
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
            s.scales[k] = motion_scale;
            return None;
        }
        // The tiles.
        l.ResourceBarrier(&[tr(&tiles, SHADER_READ, uav)]);
        l.SetComputeRootSignature(&s.tiles.root);
        l.SetPipelineState(&s.tiles.pso);
        l.SetComputeRoot32BitConstants(0, 4, plain.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, at(9).1);
        l.Dispatch(tile_groups.0, tile_groups.1, 1);
        l.ResourceBarrier(&[tr(&tiles, uav, SHADER_READ)]);
        // The search, a thread per 2x2 pixels.
        l.ResourceBarrier(&[tr(&moved, SHADER_READ, uav), tr(&s.patched, read, uav)]);
        l.SetComputeRootSignature(&s.search3.root);
        l.SetPipelineState(&s.search3.pso);
        l.SetComputeRoot32BitConstants(0, 9, search.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, at(11).1);
        l.Dispatch(size.0.div_ceil(16), size.1.div_ceil(16), 1);
        l.ResourceBarrier(&[tr(&moved, uav, SHADER_READ), tr(&s.patched, uav, read)]);
        if copy_now {
            l.ResourceBarrier(&[tr(&s.counts, uav, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            l.CopyBufferRegion(&s.readback, 0, &s.counts, 0, 16);
            l.ResourceBarrier(&[tr(&s.counts, D3D12_RESOURCE_STATE_COPY_SOURCE, uav)]);
        }
    }
    s.counted.frames += 1;
    if copy_now {
        s.counted.copied = Some(std::time::Instant::now());
        say_counts(s);
    }
    Some(moved)
}

/// Every 10 s: the counters' change since the line before, per frame
/// (read back from a copy at least a frame old).
fn say_counts(s: &mut State) {
    let now = std::time::Instant::now();
    let Some(last) = s.counted.line else {
        s.counted.line = Some(now);
        return;
    };
    if now - last < std::time::Duration::from_secs(10) {
        return;
    }
    let mut totals = [0u32; 4];
    let range = D3D12_RANGE { Begin: 0, End: 16 };
    let mut at: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: our read-back buffer, 16 bytes; the copy read is one the card
    // finished or one it has not begun (then a line a second behind).
    unsafe {
        if s.readback.Map(0, Some(&range), Some(&mut at)).is_err() || at.is_null() {
            return;
        }
        std::ptr::copy_nonoverlapping(at.cast::<u32>(), totals.as_mut_ptr(), 4);
        s.readback.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
    }
    let [moved, patched, alone, fast] = added(s.counted.totals, totals);
    let frames = s.counted.frames.max(1) as f64;
    tracing::info!(
        mode = mode(),
        frames = s.counted.frames,
        moved = format_args!("{:.0}", f64::from(moved) / frames),
        patched = format_args!("{:.0}", f64::from(patched) / frames),
        left_alone = format_args!("{:.0}", f64::from(alone) / frames),
        left_to_ffx_fast = format_args!("{:.0}", f64::from(fast) / frames),
        "frame generation's shadow mask (MUD_FG_SHADOW_MASK), pixels per frame: given the shadow's own motion, shown from the real frame, left to their own vectors, left to FFX in fast motion (3)"
    );
    s.counted.totals = totals;
    s.counted.frames = 0;
    s.counted.line = Some(now);
}

/// Whether the UI texture of `format` can be written by [`patch`] (typed
/// unordered access loads and stores), asked of `device` once a format.
pub(crate) fn ui_format_fits(device: &ID3D12Device, format: DXGI_FORMAT) -> bool {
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
        tracing::warn!(format = format.0, "frame generation's shadow mask: the UI texture's format takes no typed unordered access; no patch");
    }
    asked.push((format.0, fits));
    fits
}

/// At the present, on `list`, after our overlay was drawn (`drawn`) into
/// the UI texture `ui` (`size`, kept in `held` between frames): the pixels
/// the changed mask names, where the overlay drew nothing, from the real
/// frame's HUD-less picture `hudless` (of `size`, in a state shaders read).
/// Whether it was patched (then the texture is all written: given to the
/// swap chain).
pub(crate) fn patch(
    list: &crate::host::HostList,
    ui: &ID3D12Resource,
    size: (u32, u32),
    held: D3D12_RESOURCE_STATES,
    drawn: bool,
    hudless: Option<&ID3D12Resource>,
) -> bool {
    if !on() || !READY.swap(false, Relaxed) || mode() == 4 {
        return false;
    }
    let (Some(host), Some(hudless)) = (crate::host::host(), hudless) else { return false };
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = guard.as_mut() else { return false };
    let set = s.next[1];
    s.next[1] = (set + 1) % SETS;
    // (v2: only the pixels no motion explained.)
    let source = if s.searched { s.patched.clone() } else { s.changed.clone() };
    let views = [(&source, false), (hudless, false), (ui, true)];
    for (i, (texture, write)) in views.iter().enumerate() {
        texture_view(&host.device, texture, handles(&s.heaps[1], s.step, set, 3, i as u32).0, *write);
    }
    let constants: [u32; 8] = [size.0, size.1, s.size.0, s.size.1, u32::from(drawn), RADIUS, 0, 0];
    list.keep(ui);
    list.keep(hudless);
    list.keep(&source);
    let l = &list.list;
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    // SAFETY: an open list; the textures kept by it.
    unsafe {
        l.ResourceBarrier(&[crate::host::transition(ui, held, uav)]);
        l.SetDescriptorHeaps(&[Some(s.heaps[1].clone())]);
        l.SetComputeRootSignature(&s.patch.root);
        l.SetPipelineState(&s.patch.pso);
        l.SetComputeRoot32BitConstants(0, 8, constants.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, handles(&s.heaps[1], s.step, set, 3, 0).1);
        l.Dispatch(size.0.div_ceil(8), size.1.div_ceil(8), 1);
        l.ResourceBarrier(&[crate::host::transition(ui, uav, held)]);
    }
    true
}

/// v4, from FFX's generation callback after its frame was made on `l`:
/// the pixels of the changed band made afresh in the generated frame `out`
/// (in `out_state`) as a blend of the real frame before and `after` (the
/// real frame FFX presents next, in `after_state`), each moved half way
/// along the ground's vectors; then `after` is kept as the next frame's
/// before. Only for prepare pass `frame` with its mask and vectors kept, one
/// generated frame between two real ones, and a format the blend can write.
pub(crate) fn blend(
    l: &ID3D12GraphicsCommandList,
    frame: u64,
    out: (&ID3D12Resource, D3D12_RESOURCE_STATES),
    after: (&ID3D12Resource, D3D12_RESOURCE_STATES),
    generated: u32,
) {
    if mode() != 4 || generated != 1 {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let (out, out_state) = out;
    let (after, after_state) = after;
    // SAFETY: live resources; plain queries.
    let (out_desc, after_desc) = unsafe { (out.GetDesc(), after.GetDesc()) };
    let size = (out_desc.Width as u32, out_desc.Height);
    if (after_desc.Width as u32, after_desc.Height) != size || !ui_format_fits(&host.device, out_desc.Format) {
        return;
    }
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = guard.as_mut() else { return };
    // The frame before, as presented: made for this format and size.
    if s.before_frame.as_ref().is_none_or(|(_, f, z)| (*f, *z) != (after_desc.Format, size)) {
        let Some(made) = motion_texture(&host.device, after_desc.Format, size) else { return };
        if let Some((old, ..)) = s.before_frame.replace((made, after_desc.Format, size)) {
            s.retired.push(old);
        }
        s.before_filled = false;
    }
    let Some(before) = s.before_frame.as_ref().map(|(t, ..)| t.clone()) else { return };
    let k = (frame % 2) as usize;
    let pair = s.pairs[k].as_ref().filter(|(.., at)| *at == frame).map(|(m, v, _)| (m.clone(), v.clone()));
    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    if let Some((mask, vectors)) = pair.filter(|_| s.before_filled) {
        // SAFETY: a live resource; a plain query.
        let mask_size = unsafe { mask.GetDesc() };
        let mask_size = (mask_size.Width as u32, mask_size.Height);
        let set = s.next[4];
        s.next[4] = (set + 1) % SETS;
        let views = [(&mask, false), (&before, false), (after, false), (&vectors, false), (out, true)];
        for (i, (texture, write)) in views.iter().enumerate() {
            texture_view(&host.device, texture, handles(&s.heaps[4], s.step, set, 5, i as u32).0, *write);
        }
        let scale = s.scales[k];
        let constants: [u32; 8] = [size.0, size.1, mask_size.0, mask_size.1, scale[0].to_bits(), scale[1].to_bits(), RADIUS, 0];
        // SAFETY: FFX's open list; its resources for the length of the call,
        // ours kept by us.
        unsafe {
            barriers(l, &[(out, out_state, uav), (after, after_state, read)]);
            l.SetDescriptorHeaps(&[Some(s.heaps[4].clone())]);
            l.SetComputeRootSignature(&s.blend.root);
            l.SetPipelineState(&s.blend.pso);
            l.SetComputeRoot32BitConstants(0, 8, constants.as_ptr().cast(), 0);
            l.SetComputeRootDescriptorTable(1, handles(&s.heaps[4], s.step, set, 5, 0).1);
            l.Dispatch(size.0.div_ceil(8), size.1.div_ceil(8), 1);
            barriers(l, &[(out, uav, out_state), (after, read, after_state)]);
        }
        BLENDED.fetch_add(1, Relaxed);
    }
    // This real frame, kept as the next one's before.
    let copy = D3D12_RESOURCE_STATE_COPY_DEST;
    let source = D3D12_RESOURCE_STATE_COPY_SOURCE;
    // SAFETY: as above.
    unsafe {
        barriers(l, &[(after, after_state, source), (&before, SHADER_READ, copy)]);
        l.CopyResource(&before, after);
        barriers(l, &[(after, source, after_state), (&before, copy, SHADER_READ)]);
    }
    s.before_filled = true;
}

/// v4's generated frames blended, since the start (said with the counters).
static BLENDED: AtomicU64 = AtomicU64::new(0);

/// State changes on `l`, leaving out those whose states are the same (FFX
/// may hand a resource over in the state we read it in).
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

    /// The three passes' HLSL (and their root signatures) compile with FXC.
    #[test]
    fn the_passes_compile() {
        for (what, source) in [
            ("change", CHANGE),
            ("patch", PATCH),
            ("search", SEARCH),
            ("minmax", MINMAX),
            ("change3", CHANGE3),
            ("tiles", TILES),
            ("search3", SEARCH3),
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
    fn the_switch_reads_one_and_two_and_else_off() {
        assert_eq!(parse_mode(None), 0);
        assert_eq!(parse_mode(Some("0")), 0);
        assert_eq!(parse_mode(Some("1")), 1);
        assert_eq!(parse_mode(Some(" 2 ")), 2);
        assert_eq!(parse_mode(Some("3")), 3);
        assert_eq!(parse_mode(Some("4")), 4);
        assert_eq!(parse_mode(Some("5")), 0);
    }

    #[test]
    fn the_counters_change_is_taken_across_a_wrap() {
        assert_eq!(added([1, 2, 3, 4], [11, 2, 5, 4]), [10, 0, 2, 0]);
        assert_eq!(added([u32::MAX - 1, 0, 0, 0], [3, 0, 0, 1]), [5, 0, 0, 1]);
    }

    #[test]
    fn tiles_are_32_pixels() {
        assert_eq!(tiles_size((2560, 1440)), (80, 45));
        assert_eq!(tiles_size((1706, 960)), (54, 30));
        assert_eq!(tiles_size((1, 1)), (1, 1));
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
