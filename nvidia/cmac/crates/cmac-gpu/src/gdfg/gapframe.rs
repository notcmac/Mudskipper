//! Gap frames for GDFG (`CMAC_GDFG_GAPS`, or the AMD engine's `MUD_FG_GAP_FILL`; off by default),
//! ported from Mudskipper's AMD engine (its `gapframe.rs`, the passes and shader as there): while the
//! title's next frame is late, the last real frame carried on along its own motion, shown at the time it was
//! due (`crate::dlssfg`'s GDFG side decides when and shows it; the AMD engine's `host::multi` there).
//!
//! What the AMD engine's notes say of it, kept as they were:
//!
//! > Extrapolation, not interpolation: an in-between frame needs the next real
//! > frame, so showing one always holds every real frame back by part of a
//! > frame (frame generation's latency); a gap frame needs only the frame
//! > already shown, so a real frame on time is never held and a late one is
//! > shown the moment it is ready. What it cannot know is what the last frame
//! > hides (what a moving thing uncovers, what comes in at an edge): there the
//! > background around is carried on, or the edge stretched. So a gap frame is
//! > made only from a frame with its HUD-less picture and the game's motion,
//! > never after a camera cut, at most a frame ahead; and the title's UI is
//! > never moved: wherever the frame has UI (the title's UI layer covers it,
//! > or the frame differs from its HUD-less picture), the frame's own point.
//!
//! The passes are compute shaders of their own (GDFG's stash of the game's motion read through
//! [`super::with_stash`]), on a list of ours, into a texture of ours. In cmac the inputs come in the
//! states their owners keep them in ([`Request`]); there is no UI layer of the title's (its interface is
//! either planes of the present, laid over every shown picture, or told apart by the HUD-less picture).

use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t0, numDescriptors=5)), DescriptorTable(UAV(u0)), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP, addressW=TEXTURE_ADDRESS_CLAMP), StaticSampler(s1, filter=FILTER_MIN_MAG_MIP_POINT, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP, addressW=TEXTURE_ADDRESS_CLAMP)"
// sz: this target's width, height, 1/width, 1/height; prm, ext, more: the
// pass's own.
cbuffer Set : register(b0) { float4 sz; float4 prm; float4 ext; float4 more; };
Texture2D<float4> T0 : register(t0);
Texture2D<float4> T1 : register(t1);
Texture2D<float4> T2 : register(t2);
Texture2D<float4> T3 : register(t3);
Texture2D<float4> T4 : register(t4);
RWTexture2D<float4> O : register(u0);
SamplerState lin : register(s0);
SamplerState pnt : register(s1);

#define BEGIN uint2 id = di.xy; if (id.x >= (uint)sz.x || id.y >= (uint)sz.y) return; float2 fc = float2(id) + 0.5;

float maxc(float3 v) { return max(v.r, max(v.g, v.b)); }

// A picture T sampled bicubic at uv (Catmull-Rom from 9 bilinear taps; sz
// its size).
float3 cubic(Texture2D<float4> T, float2 uv) {
    float2 ts = sz.xy, sp = uv * ts, p1 = floor(sp - 0.5) + 0.5, f = sp - p1;
    float2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f)), w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    float2 w2 = f * (0.5 + f * (2.0 - 1.5 * f)), w3 = f * f * (-0.5 + 0.5 * f);
    float2 w12 = w1 + w2, p0 = (p1 - 1.0) / ts, p3 = (p1 + 2.0) / ts, p12 = (p1 + w2 / w12) / ts;
    float3 r = T.SampleLevel(lin, float2(p0.x, p0.y), 0).rgb * w0.x * w0.y + T.SampleLevel(lin, float2(p12.x, p0.y), 0).rgb * w12.x * w0.y
             + T.SampleLevel(lin, float2(p3.x, p0.y), 0).rgb * w3.x * w0.y + T.SampleLevel(lin, float2(p0.x, p12.y), 0).rgb * w0.x * w12.y
             + T.SampleLevel(lin, float2(p12.x, p12.y), 0).rgb * w12.x * w12.y + T.SampleLevel(lin, float2(p3.x, p12.y), 0).rgb * w3.x * w12.y
             + T.SampleLevel(lin, float2(p0.x, p3.y), 0).rgb * w0.x * w3.y + T.SampleLevel(lin, float2(p12.x, p3.y), 0).rgb * w12.x * w3.y
             + T.SampleLevel(lin, float2(p3.x, p3.y), 0).rgb * w3.x * w3.y;
    return max(r, 0.0);
}

// The largest motion in each tile of the picture (xy), and the motion of its
// farthest surface (zw) (sz: the tiles; T0 the stash, its used share prm.xy;
// its nearness rises with z when prm.z is 1), from 8 x 8 points of it. The
// stash holds each pixel's motion from the last frame to this one in shares
// of the picture, and its depth.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void tiles(uint3 di : SV_DispatchThreadID) {
    BEGIN
    float best = -1.0, far = 3.4e38;
    float2 bv = float2(0.0, 0.0), fv = float2(0.0, 0.0);
    [loop] for (int y = 0; y < 8; y++)
        [loop] for (int x = 0; x < 8; x++) {
            float2 pu = (float2(id) + (float2(x, y) + 0.5) / 8.0) * sz.zw;
            float4 s = T0.SampleLevel(pnt, pu * prm.xy, 0);
            float l = dot(s.xy, s.xy);
            if (l > best) { best = l; bv = s.xy; }
            float nk = prm.z > 0.5 ? s.z : -s.z;
            if (nk < far) { far = nk; fv = s.xy; }
        }
    O[id] = float4(bv, fv);
}

// The stash (T0, its used share prm.xy) at pu, in shares of the picture.
float4 at_b(float2 pu) { return T0.SampleLevel(pnt, saturate(pu) * prm.xy, 0); }

// The gap frame: this frame carried on by s (prm.w) of a frame along its own
// motion. T0 the stash (prm.z 1: nearness rises with z), T1 its tiles, T2 the
// frame's HUD-less picture, T3 the frame as presented, T4 the title's UI
// layer (ext.x 1: given). Each point x looks for the surface p of this
// frame with p + s v(p) = x: three fixed-point steps from its own motion,
// none, and the largest of each tile around; of the starts that land (within
// a pixel and a twentieth of the motion), the nearest surface. None landing
// (what this frame hides: uncovered behind something moving): the farthest
// surface's motion of the tiles around, the nearest of those on the picture
// (the background carried on); else (coming in at an edge) the point's own
// motion, the edge stretched. The scene from the HUD-less picture; wherever
// the frame has UI (the UI layer covers it over 3 x 3, or the frame differs
// from its HUD-less picture there), the frame's own point, unmoved.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void ahead(uint3 di : SV_DispatchThreadID) {
    BEGIN
    int2 p0 = int2(id);
    int2 last = int2(sz.xy) - 1;
    float2 x = fc * sz.zw;
    float3 c0 = max(T3.Load(int3(p0, 0)).rgb, 0.0);
    float hud = 0.0;
    [unroll] for (int hy = -1; hy <= 1; hy++)
        [unroll] for (int hx = -1; hx <= 1; hx++) {
            int2 q = clamp(p0 + int2(hx, hy), int2(0, 0), last);
            float3 cq = max(T3.Load(int3(q, 0)).rgb, 0.0);
            float3 hq = max(T2.Load(int3(q, 0)).rgb, 0.0);
            hud = max(hud, smoothstep(0.03, 0.07, maxc(abs(cq - hq)) / (maxc(hq) + 0.1)));
            if (ext.x > 0.5) hud = max(hud, smoothstep(0.004, 0.02, T4.SampleLevel(lin, x + float2(hx, hy) * sz.zw, 0).a));
        }
    if (hud > 0.999) { O[id] = float4(c0, 1.0); return; }
    float s = prm.w;
    uint sw, sh, tw, th;
    T0.GetDimensions(sw, sh);
    T1.GetDimensions(tw, th);
    float2 rs = prm.xy * float2(sw, sh);
    int2 tm = int2(tw, th) - 1;
    int2 tc = clamp(int2(floor(x * float2(tw, th))), int2(0, 0), tm);
    float near = prm.z > 0.5 ? 1.0 : -1.0;
    float4 own = at_b(x);
    float2 cand[11];
    float2 back[9];
    cand[0] = own.xy;
    cand[1] = float2(0.0, 0.0);
    int n = 2;
    [unroll] for (int j = -1; j <= 1; j++)
        [unroll] for (int i = -1; i <= 1; i++) {
            float4 t = T1.Load(int3(clamp(tc + int2(i, j), int2(0, 0), tm), 0));
            back[n - 2] = t.zw;
            cand[n++] = t.xy;
        }
    bool found = false;
    float bd = -3.4e38;
    float2 bp = x;
    [unroll] for (int c = 0; c < 11; c++) {
        float2 v0 = cand[c];
        // (Starts within half a pixel of one tried already add nothing.)
        if (c == 1 && length(own.xy * rs * s) < 0.5) continue;
        if (c >= 2 && (length((v0 - own.xy) * rs * s) < 0.5 || length(v0 * rs * s) < 0.5)) continue;
        float2 p = x - s * v0;
        float4 st = at_b(p);
        [unroll] for (int it = 0; it < 3; it++) {
            p = x - s * st.xy;
            st = at_b(p);
        }
        float e = length((p + s * st.xy - x) * rs);
        bool inside = all(p >= 0.0) && all(p <= 1.0);
        float d = st.z * near;
        if (inside && e < 1.0 + 0.05 * length(st.xy * rs * s) && (!found || d > bd)) {
            found = true;
            bd = d;
            bp = p;
        }
    }
    if (!found) {
        float fd = 3.4e38;
        [unroll] for (int b = 0; b < 9; b++) {
            float2 p = x - s * back[b];
            float4 st = at_b(p);
            bool inside = all(p >= 0.0) && all(p <= 1.0);
            float d = st.z * near;
            // (Only where that background is on this frame there.)
            if (inside && length((p + s * st.xy - x) * rs) < 1.0 + 0.05 * length(st.xy * rs * s) && d < fd) {
                fd = d;
                bp = p;
                found = true;
            }
        }
    }
    if (!found) bp = saturate(x - s * own.xy);
    float3 o = cubic(T2, bp);
    O[id] = float4(lerp(o, c0, hud), 1.0);
}
"#;

/// Tiles of this many pixels a side of the picture.
const TILE: u32 = 32;
/// Sets of descriptors in our heap, used in turn (a list of the lane may
/// still wait to run with the sets before).
const SETS: u32 = 64;
/// Descriptors a pass takes: five shader resources and one unordered-access
/// view.
const PER: u32 = 6;

/// The tiles across and down for a picture of `frame`.
fn tile_grid(frame: [u32; 2]) -> [u32; 2] {
    [frame[0].div_ceil(TILE).max(1), frame[1].div_ceil(TILE).max(1)]
}

/// A format a shader can read a picture of `format` as (typeless and sRGB
/// forms as their plain ones).
fn readable(format: DXGI_FORMAT) -> DXGI_FORMAT {
    match format {
        DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => DXGI_FORMAT_R10G10B10A2_UNORM,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        f => f,
    }
}

struct Passes {
    device: ID3D12Device,
    root: ID3D12RootSignature,
    tiles: ID3D12PipelineState,
    ahead: ID3D12PipelineState,
    heap: ID3D12DescriptorHeap,
    step: u32,
    next: u32,
    /// The tiles' texture and its size.
    tile_tex: Option<(ID3D12Resource, [u32; 2])>,
    /// Formats asked whether a shader can store to them.
    stores: Vec<(i32, bool)>,
    /// Mud-Vision's edge passes only ([`edges_source`]): the stash-mending pass and its texture with its size.
    mend: Option<ID3D12PipelineState>,
    mend_tex: Option<(ID3D12Resource, [u32; 2])>,
    /// Mended stashes of another size, each with the stash's number it was let go at: a list sent before may still
    /// use one ([`still_kept`]).
    mend_retired: Vec<(ID3D12Resource, u64)>,
    /// Mud-Vision's edge passes only: the follow passes (`follow_lum`, `follow_tiles`, `follow_grow`, `follow_field`,
    /// `follow_spread`, `follow_fill`, `follow_plane`; [`FOLLOW_HLSL`]). Run only by [`FOLLOW`]'s own passes.
    follow: Option<[ID3D12PipelineState; 7]>,
    /// Shader resources a set: 5 (GDFG's gap passes, as they were), the edge passes 6 (t5: Mud-Vision's BACK mask,
    /// R8_UINT, `super::mudvision::back`; a null view where none). The unordered-access view follows them.
    srvs: u32,
}

/// The follow passes' textures for a stash texture of `size` (as the mended stash's: the render size inside it
/// changes from frame to frame, the texture does not; the passes work on the used part): each frame's light (two,
/// by frame; one half float a texel; at rest in a shader's read), the motion bounds of the stash's 32 x 32 tiles,
/// grown along x and then along y ([`FOLLOW_TILE`]; full floats; at rest in a shader's read) and the field (two,
/// by frame; at rest in a shader's read).
struct FollowTex {
    size: [u32; 2],
    light: [ID3D12Resource; 2],
    tiles: ID3D12Resource,
    across: ID3D12Resource,
    grown: ID3D12Resource,
    field: [ID3D12Resource; 2],
    /// SHADOWFILL's input: the field as `follow_field` made it, `follow_fill` writing the frame's field from it (at rest
    /// in a shader's read).
    raw: ID3D12Resource,
}

/// The follow light's format: its one channel (`follow_lum`'s r, the same half float as in four channels).
const LIGHT_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16_FLOAT;

/// The texels a side of a tile of the follow passes' motion bounds (`follow_tiles`).
const FOLLOW_TILE: u32 = 32;

/// A follow field's key: its frame and the stash's used part it was made at.
type FollowKey = (u64, [u32; 2]);

/// Mud-Vision's one follow field per real frame, for both slide paths (the gap path's edge passes with or without
/// the camera, and the N+1 slide): its own edge passes (heap and follow pipelines; built only by the warm-up,
/// never on the present path), its textures, textures retired with the frame they were let go at (kept 8 frames,
/// as the stash's own: slides recorded before may still be queued), and which frame's field and light are known
/// to have been sent to the card.
struct Follow {
    passes: Passes,
    tex: Option<FollowTex>,
    retired: Vec<(FollowTex, u64)>,
    /// Made in the slide being recorded, not yet known to be sent ([`mudvision_follow_settle`]).
    pending: Option<FollowKey>,
    /// The last field (and light) in a list that was sent: the cache within its frame, the last frame's light for
    /// the next.
    sent: Option<FollowKey>,
    /// `sent` before the last settle, while the list that settled it may still fail to go
    /// ([`mudvision_follow_unsent`]).
    undo: Option<Option<FollowKey>>,
    /// The on-card timing test's query heap (5 timestamps around the passes; `the_follow_passes_card_time`).
    #[cfg(test)]
    stamps: Option<ID3D12QueryHeap>,
}

// SAFETY: D3D12 objects are free-threaded; used under `FOLLOW`'s lock.
unsafe impl Send for Follow {}

/// [`Follow`]: filled by [`mudvision_warm_all`] when the shadows follow (`CMAC_AMD_MUDVISION_SHADOW_FOLLOW` with the
/// edges); its lock is taken last (inside an edge slot's and the stash's), never before another.
static FOLLOW: Mutex<Option<Result<Follow, ()>>> = Mutex::new(None);

/// Frames a retired texture (a follow texture, a mended stash) is kept past the frame it was let go at.
const RETIRE_FRAMES: u64 = 8;

/// Whether a texture let go at frame `at` is still kept at frame `now` (pure; tested).
fn still_kept(at: u64, now: u64) -> bool {
    now < at.saturating_add(RETIRE_FRAMES)
}

/// The follow field's state after one step (pure; tested): `made` true settles `pending` as sent, keeping the
/// sent before as the undo; false drops it. Returns (pending, sent, undo).
fn follow_settled(pending: Option<FollowKey>, sent: Option<FollowKey>, made: bool) -> (Option<FollowKey>, Option<FollowKey>, Option<Option<FollowKey>>) {
    match (made, pending) {
        (true, Some(k)) => (None, Some(k), Some(sent)),
        _ => (None, sent, None),
    }
}

/// The follow field's format: full floats (the ground's motion shares its third channel with the code).
pub(crate) const FIELD_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R32G32B32A32_FLOAT;

/// Follow fields made and gap-path slides that read one (1012 aux 1; `mudvision_follow_counts`).
static FOLLOW_FIELDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FOLLOW_GAP_SLIDES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Mud-Vision's follow counts since the start: (fields made, gap-path slides that read one).
pub(crate) fn mudvision_follow_counts() -> [u64; 2] {
    use std::sync::atomic::Ordering::Relaxed;
    [FOLLOW_FIELDS.load(Relaxed), FOLLOW_GAP_SLIDES.load(Relaxed)]
}

// SAFETY: D3D12 objects are free-threaded; used under `PASSES`' lock.
unsafe impl Send for Passes {}

static PASSES: Mutex<Option<Result<Passes, ()>>> = Mutex::new(None);

impl Passes {
    fn new(device: &ID3D12Device) -> windows::core::Result<Passes> {
        Self::of(device, SOURCE)
    }

    /// The passes of `source` (this file's [`SOURCE`], or Mud-Vision's [`camera_source`] made from it).
    fn of(device: &ID3D12Device, source: &str) -> windows::core::Result<Passes> {
        Self::of_with(device, source, PER - 1)
    }

    /// [`Passes::of`] with `srvs` shader resources a set: 5, or the edge passes' 6 (t5: Mud-Vision's BACK mask).
    fn of_with(device: &ID3D12Device, source: &str, srvs: u32) -> windows::core::Result<Passes> {
        let tiles_code = crate::host::compile(source, s!("tiles"), s!("cs_5_1"))?;
        let ahead_code = crate::host::compile(source, s!("ahead"), s!("cs_5_1"))?;
        // SAFETY: the root signature is inside the shader; plain creations.
        unsafe {
            let root: ID3D12RootSignature = device.CreateRootSignature(0, &tiles_code)?;
            let pipe = |code: &[u8]| {
                device.CreateComputePipelineState::<ID3D12PipelineState>(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })
            };
            let (tiles, ahead) = (pipe(&tiles_code)?, pipe(&ahead_code)?);
            let heap: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: SETS * (srvs + 1),
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            Ok(Passes {
                device: device.clone(),
                root,
                tiles,
                ahead,
                heap,
                step,
                next: 0,
                tile_tex: None,
                stores: Vec::new(),
                mend: None,
                mend_tex: None,
                mend_retired: Vec::new(),
                follow: None,
                srvs,
            })
        }
    }

    /// Whether a shader can store to a texture of `format`.
    fn can_store(&mut self, format: DXGI_FORMAT) -> bool {
        if let Some(&(_, fits)) = self.stores.iter().find(|(f, _)| *f == format.0) {
            return fits;
        }
        let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: format, ..Default::default() };
        // SAFETY: the query writes the structure of its size.
        let asked = unsafe {
            self.device.CheckFeatureSupport(D3D12_FEATURE_FORMAT_SUPPORT, (&raw mut support).cast(), size_of_val(&support) as u32)
        };
        let fits = asked.is_ok() && support.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE.0 != 0;
        self.stores.push((format.0, fits));
        fits
    }

    /// The tiles' texture for a picture of `frame` (in the unordered-access
    /// state between passes).
    fn tiles_for(&mut self, frame: [u32; 2]) -> Option<ID3D12Resource> {
        let grid = tile_grid(frame);
        if let Some((t, g)) = &self.tile_tex
            && *g == grid
        {
            return Some(t.clone());
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(grid[0]),
            Height: grid[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: a plain creation of a texture of ours.
        unsafe {
            self.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    None,
                    &mut made,
                )
                .ok()?;
        }
        let made = made?;
        self.tile_tex = Some((made.clone(), grid));
        Some(made)
    }

    /// One pass's descriptors (`srvs`, then `uav`) in the next set; the
    /// table's first.
    fn table(&mut self, srvs: [Option<(&ID3D12Resource, DXGI_FORMAT)>; 5], uav: (&ID3D12Resource, DXGI_FORMAT)) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        self.table6(srvs, None, uav)
    }

    /// [`Passes::table`] with the edge passes' t5 (`sixth`, an R8_UINT texture; not written for the plain passes,
    /// whose sets are [`PER`] as before).
    fn table6(
        &mut self,
        srvs: [Option<(&ID3D12Resource, DXGI_FORMAT)>; 5],
        sixth: Option<&ID3D12Resource>,
        uav: (&ID3D12Resource, DXGI_FORMAT),
    ) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        let at = self.next * (self.srvs + 1);
        self.next = (self.next + 1) % SETS;
        // SAFETY: our heap; views of live resources (or none).
        unsafe {
            let cpu = self.heap.GetCPUDescriptorHandleForHeapStart();
            let gpu = self.heap.GetGPUDescriptorHandleForHeapStart();
            let cpu_at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + ((at + k) * self.step) as usize };
            for (k, srv) in srvs.iter().enumerate() {
                let format = srv.map_or(DXGI_FORMAT_R8G8B8A8_UNORM, |(_, f)| readable(f));
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
                    },
                };
                self.device.CreateShaderResourceView(srv.map(|(r, _)| r), Some(&desc), cpu_at(k as u32));
            }
            if self.srvs > 5 {
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: crate::gdfg::mudvision::back::MASK_FORMAT,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
                    },
                };
                self.device.CreateShaderResourceView(sixth, Some(&desc), cpu_at(5));
            }
            let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: readable(uav.1),
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
            };
            self.device.CreateUnorderedAccessView(uav.0, None, Some(&desc), cpu_at(self.srvs));
            D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu.ptr + u64::from(at * self.step) }
        }
    }

    /// One pass on `list`: its table, its constants, its size.
    fn dispatch(&self, list: &ID3D12GraphicsCommandList, pipe: &ID3D12PipelineState, table: D3D12_GPU_DESCRIPTOR_HANDLE, size: [u32; 2], prm: [f32; 4], ext: [f32; 4]) {
        self.dispatch_with(list, pipe, table, size, prm, ext, None);
    }

    /// [`Passes::dispatch`], with Mud-Vision's camera constants (root parameter 3 of [`camera_source`]'s
    /// root signature) when `camera` is given.
    #[allow(clippy::too_many_arguments)]
    fn dispatch_with(
        &self,
        list: &ID3D12GraphicsCommandList,
        pipe: &ID3D12PipelineState,
        table: D3D12_GPU_DESCRIPTOR_HANDLE,
        size: [u32; 2],
        prm: [f32; 4],
        ext: [f32; 4],
        camera: Option<&[f32; CAMERA_WORDS as usize]>,
    ) {
        let consts = [
            size[0] as f32,
            size[1] as f32,
            1.0 / size[0] as f32,
            1.0 / size[1] as f32,
            prm[0],
            prm[1],
            prm[2],
            prm[3],
            ext[0],
            ext[1],
            ext[2],
            ext[3],
            0.0,
            0.0,
            0.0,
            0.0,
        ];
        // SAFETY: an open list; our root signature, pipeline and heap.
        unsafe {
            list.SetComputeRootSignature(&self.root);
            list.SetPipelineState(pipe);
            list.SetComputeRoot32BitConstants(0, 16, consts.as_ptr().cast(), 0);
            list.SetComputeRootDescriptorTable(1, table);
            list.SetComputeRootDescriptorTable(2, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: table.ptr + u64::from(self.srvs * self.step) });
            if let Some(words) = camera {
                list.SetComputeRoot32BitConstants(3, CAMERA_WORDS, words.as_ptr().cast(), 0);
            }
            list.Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        }
    }
}

/// A gap frame asked for: the list to record on (open), the prepare pass the frame is of (its stash of the
/// game's motion), the frame as presented and its HUD-less picture, each with the state it is in (left in it;
/// one with a shader's read outside the pixel stage taken as it is), the title's UI layer (none in cmac) and
/// the texture to write (the frame's size, unordered access) with its state (left in it); how far ahead, in
/// shares of the game's frame.
pub(crate) struct Request<'a> {
    pub list: &'a ID3D12GraphicsCommandList,
    pub game: u64,
    pub frame: (&'a ID3D12Resource, D3D12_RESOURCE_STATES),
    pub hudless: (&'a ID3D12Resource, D3D12_RESOURCE_STATES),
    pub ui: Option<(&'a ID3D12Resource, D3D12_RESOURCE_STATES)>,
    pub out: (&'a ID3D12Resource, D3D12_RESOURCE_STATES),
    pub ahead: f32,
}

/// The most a gap frame is carried on: a whole frame (further, the late
/// real frame shown next would step back).
pub(crate) const MOST_AHEAD: f32 = 1.0;

/// Records the gap frame of `r`; false: not made (no stash of the game's
/// motion for its frame, sizes or formats that do not fit, the passes not
/// built), the frame then shown again instead.
pub(crate) fn record(r: &Request) -> bool {
    let mut slot = PASSES.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        let made = crate::host::host().ok_or(()).and_then(|h| {
            Passes::new(&h.device).map_err(|e| tracing::warn!(error = %e, "gap frames: the passes did not build; none made"))
        });
        *slot = Some(made);
    }
    let Some(Ok(p)) = slot.as_mut() else {
        return false;
    };
    // SAFETY: live resources' descriptions.
    let (fd, hd, od) = unsafe { (r.frame.0.GetDesc(), r.hudless.0.GetDesc(), r.out.0.GetDesc()) };
    let frame = [fd.Width as u32, fd.Height];
    if frame.contains(&0)
        || [hd.Width as u32, hd.Height] != frame
        || [od.Width as u32, od.Height] != frame
        || od.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 == 0
        || !p.can_store(readable(od.Format))
    {
        return false;
    }
    let Some(tiles) = p.tiles_for(frame) else { return false };
    let ahead = r.ahead.clamp(0.0, MOST_AHEAD);
    let list = r.list;
    const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    const UAV: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let tr = crate::host::transition;
    super::with_stash(list, r.game, |stash| {
        let near = if stash.near_larger || stash.log_depth { 1.0 } else { 0.0 };
        // (Inputs not readable by compute shaders as they are moved there and back.)
        let moved: Vec<(&ID3D12Resource, D3D12_RESOURCE_STATES)> =
            [Some(r.frame), Some(r.hudless), r.ui].into_iter().flatten().filter(|(_, state)| state.0 & READ.0 != READ.0).collect();
        // SAFETY: an open list; our heap; the inputs moved to a shader's read
        // and put back; ours.
        unsafe {
            list.SetDescriptorHeaps(&[Some(p.heap.clone())]);
            let mut before: Vec<_> = moved.iter().map(|(t, s)| tr(t, *s, READ)).collect();
            if r.out.1 != UAV {
                before.push(tr(r.out.0, r.out.1, UAV));
            }
            list.ResourceBarrier(&before);
        }
        let stash_in = Some((&stash.tex, DXGI_FORMAT_R16G16B16A16_FLOAT));
        let table = p.table([stash_in, None, None, None, None], (&tiles, DXGI_FORMAT_R32G32B32A32_FLOAT));
        p.dispatch(list, &p.tiles.clone(), table, tile_grid(frame), [stash.share[0], stash.share[1], near, 0.0], [0.0; 4]);
        // SAFETY: an open list; the tiles of ours, written then read.
        unsafe { list.ResourceBarrier(&[tr(&tiles, UAV, READ)]) };
        let ui = r.ui.map(|(u, _)| {
            // SAFETY: a live resource's description.
            (u, unsafe { u.GetDesc() }.Format)
        });
        let table = p.table(
            [stash_in, Some((&tiles, DXGI_FORMAT_R32G32B32A32_FLOAT)), Some((r.hudless.0, hd.Format)), Some((r.frame.0, fd.Format)), ui],
            (r.out.0, od.Format),
        );
        p.dispatch(list, &p.ahead.clone(), table, frame, [stash.share[0], stash.share[1], near, ahead], [if ui.is_some() { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0]);
        // SAFETY: as above; everything back to its state between uses.
        unsafe {
            let mut after: Vec<_> = moved.iter().map(|(t, s)| tr(t, READ, *s)).collect();
            if r.out.1 != UAV {
                after.push(tr(r.out.0, UAV, r.out.1));
            }
            after.push(tr(&tiles, READ, UAV));
            list.ResourceBarrier(&after);
        }
    })
    .is_some()
}

// Mud-Vision's slide 1 in camera mode (`super::mudvision::slide1`; AMD only, behind `CMAC_AMD_MUDVISION` and
// `CMAC_AMD_MUDVISION_SLIDE1=camera`): the gap frame above, with the camera's share of each surface's motion
// taken from the title's next camera (read on the CPU before its frame is drawn) instead of carried on from
// the last frame's. Everything above is untouched (`record` and `SOURCE` byte for byte: a test holds them); the
// camera passes are a shader of their own made from `SOURCE` by `camera_source`, built only at their first use.

/// The camera constants' words: two matrices of 16.
const CAMERA_WORDS: u32 = 32;

/// The two cameras the camera passes reproject by, each a matrix taking a point of this frame's picture
/// (x and y in its clip space, its device depth, 1) to the other camera's clip space (x, y, w in rows 0, 1
/// and 3; row 2 says whether the point lies ahead of this frame's camera: > 0 ahead, a point at infinity 0).
/// Rows as below, applied to the point as a column (`super::mudvision::slide1::reprojection` makes them).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CameraOverride {
    /// To the title's next frame's camera: where each surface is when that frame is drawn, as far as the
    /// camera alone moves it.
    pub next: [[f32; 4]; 4],
    /// To the last frame's camera: the camera's share of the motion the frame was drawn with, taken off it
    /// (what remains is the surface's own motion, carried on as the gap frame does).
    pub last: [[f32; 4]; 4],
}

impl CameraOverride {
    /// The words of the shader's constants (`Cam`, rows first).
    fn words(&self) -> [f32; CAMERA_WORDS as usize] {
        let mut w = [0.0; CAMERA_WORDS as usize];
        for (i, row) in self.next.iter().chain(self.last.iter()).enumerate() {
            w[i * 4..i * 4 + 4].copy_from_slice(row);
        }
        w
    }
}

/// What the camera source puts in place of [`SOURCE`]'s text, each found exactly once there: the root
/// signature gains the camera constants (parameter 3, after the tables, so [`Passes::dispatch`]'s
/// parameters keep their places; 16 + 1 + 1 + 32 = 50 of the 64 words), the camera's motion is defined
/// after `maxc`, and the two reads of the stash's motion (the tiles' and `at_b`) go through it.
const CAMERA_EDITS: [(&str, &str); 4] = [
    (
        "DescriptorTable(UAV(u0)), StaticSampler(s0,",
        "DescriptorTable(UAV(u0)), RootConstants(num32BitConstants=32, b1), StaticSampler(s0,",
    ),
    (
        "float maxc(float3 v) { return max(v.r, max(v.g, v.b)); }\n",
        r#"float maxc(float3 v) { return max(v.r, max(v.g, v.b)); }

// Mud-Vision's camera: cam_next takes a point of this frame (clip x, y, its
// device depth, 1) to the next frame's camera, cam_last to the last frame's
// (rows: clip x, y, ahead of this camera (> 0; 0 at infinity), clip w).
cbuffer Cam : register(b1) { row_major float4x4 cam_next; row_major float4x4 cam_last; };

// The stash's sample s at pu (shares of the picture) with the camera's share
// of its motion from the last frame swapped for the camera's move to the
// next: v - (pu - where it was) + (where it will be - pu). Kept as it is
// where either camera cannot see it. The stash's depth is the device depth,
// or with ext.y 1 the log2 of nearness (ext.z 1: the device depth is larger
// near, so nearness is the depth; else 1 - depth). (ext.y, ext.z: unused by
// the gap frame's passes, set by the camera mode for both.)
float4 cam_motion(float4 s, float2 pu) {
    float d = s.z;
    if (ext.y > 0.5) { float n = exp2(s.z); d = ext.z > 0.5 ? n : 1.0 - n; }
    float4 i = float4(pu.x * 2.0 - 1.0, 1.0 - pu.y * 2.0, d, 1.0);
    float4 a = mul(cam_next, i);
    float4 b = mul(cam_last, i);
    if (!(a.z >= 0.0 && b.z >= 0.0 && a.w > 1e-20 && b.w > 1e-20)) return s;
    float2 un = float2(a.x / a.w * 0.5 + 0.5, 0.5 - a.y / a.w * 0.5);
    float2 ul = float2(b.x / b.w * 0.5 + 0.5, 0.5 - b.y / b.w * 0.5);
    float2 v = s.xy - (pu - ul) + (un - pu);
    if (any(isnan(v)) || any(isinf(v))) return s;
    return float4(v, s.zw);
}
"#,
    ),
    (
        "float4 s = T0.SampleLevel(pnt, pu * prm.xy, 0);",
        "float4 s = cam_motion(T0.SampleLevel(pnt, pu * prm.xy, 0), pu);",
    ),
    (
        "float4 at_b(float2 pu) { return T0.SampleLevel(pnt, saturate(pu) * prm.xy, 0); }",
        "float4 at_b(float2 pu) { return cam_motion(T0.SampleLevel(pnt, saturate(pu) * prm.xy, 0), saturate(pu)); }",
    ),
];

/// The camera passes' shader: [`SOURCE`] with [`CAMERA_EDITS`]; None if any is not found exactly once.
fn camera_source() -> Option<String> {
    let mut source = SOURCE.to_owned();
    for (from, to) in CAMERA_EDITS {
        if source.matches(from).count() != 1 {
            return None;
        }
        source = source.replacen(from, to, 1);
    }
    Some(source)
}

/// A passes slot filled once, the build made outside its lock (Mud-Vision's warm-up): a `record` meanwhile is not
/// held behind the compile; what is already in the slot is kept. True when the slot holds built passes.
fn fill_outside<T>(slot: &Mutex<Option<Result<T, ()>>>, make: impl FnOnce() -> Result<T, ()>) -> bool {
    if let Some(done) = slot.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return done.is_ok();
    }
    let made = make();
    slot.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(made).is_ok()
}

/// Mud-Vision's warm-up (AMD only; nothing else calls it): builds the gap passes slide 1 uses off the pacer and its
/// presenting lock (the first slide used to build them inside its present: a 1.7-2.4 s stall, 2026-12-29): the plain passes and, with `camera`, the camera ones, each slot built on a thread of its
/// own at once (2026-12-31: one after another they took most of a minute in FXC under the title's load; the slots
/// are independent), each inside Mud-Vision's shader cache (`mudvision::shadercache::scope`). True once all are built.
pub(crate) fn mudvision_warm_all(device: &ID3D12Device, camera: bool) -> bool {
    let cfg = super::mudvision::switches::config();
    let edges = cfg.edges.any();
    let mut jobs: Vec<Box<dyn FnOnce(ID3D12Device) -> bool + Send>> = Vec::new();
    if edges {
        jobs.push(Box::new(|d| edges_warm(&d, false)));
        if camera {
            jobs.push(Box::new(|d| edges_warm(&d, true)));
        }
    }
    // (The slide recorder's decision variant, only with its debug switch: a failure leaves the dumps without it.)
    if edges && super::mudvision::slidecap::inputs_asked() {
        jobs.push(Box::new(move |d| {
            let slot = if camera { &DECISION_CAMERA_PASSES } else { &DECISION_PASSES };
            let _ = fill_outside(slot, || build_decision(&d, camera));
            true
        }));
    }
    if cfg.shadow_follow {
        jobs.push(Box::new(|d| fill_outside(&FOLLOW, || build_follow(&d))));
    }
    jobs.push(Box::new(|d| {
        fill_outside(&PASSES, || Passes::new(&d).map_err(|e| tracing::warn!(error = %e, "gap frames: the passes did not build; none made")))
    }));
    if camera {
        jobs.push(Box::new(|d| {
            fill_outside(&CAMERA_PASSES, || {
                let source = camera_source().ok_or_else(|| tracing::warn!("mud-vision: the camera gap pass's source did not form; slide 1 not made"))?;
                Passes::of(&d, &source).map_err(|e| tracing::warn!(error = %e, "mud-vision: the camera gap passes did not build; slide 1 not made"))
            })
        }));
    }
    std::thread::scope(|s| {
        let running: Vec<_> = jobs
            .into_iter()
            .map(|job| {
                let d = device.clone();
                s.spawn(move || super::mudvision::shadercache::scope(|| job(d)))
            })
            .collect();
        // (Every thread joined, even past a failure: no build left running behind the verdict.)
        running.into_iter().map(|t| t.join().unwrap_or(false)).fold(true, |all, ok| all && ok)
    })
}

/// The camera passes, apart from [`PASSES`] (whose gap frames never see them).
static CAMERA_PASSES: Mutex<Option<Result<Passes, ()>>> = Mutex::new(None);

/// Mud-Vision's slide 1: [`record`] itself without `camera`; with it, the gap frame of `r` by the camera
/// passes (the camera's share of each surface's motion from `camera`). False: not made, as [`record`].
/// (The body is [`record`]'s, kept apart rather than shared so that `record` stays byte for byte as it was.)
pub(crate) fn record_with_camera(r: &Request, camera: Option<&CameraOverride>) -> bool {
    let Some(camera) = camera else { return record(r) };
    let mut slot = CAMERA_PASSES.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        let made = crate::host::host().ok_or(()).and_then(|h| {
            let source = camera_source().ok_or_else(|| tracing::warn!("mud-vision: the camera gap pass's source did not form; slide 1 not made"))?;
            Passes::of(&h.device, &source).map_err(|e| tracing::warn!(error = %e, "mud-vision: the camera gap passes did not build; slide 1 not made"))
        });
        *slot = Some(made);
    }
    let Some(Ok(p)) = slot.as_mut() else {
        return false;
    };
    // SAFETY: live resources' descriptions.
    let (fd, hd, od) = unsafe { (r.frame.0.GetDesc(), r.hudless.0.GetDesc(), r.out.0.GetDesc()) };
    let frame = [fd.Width as u32, fd.Height];
    if frame.contains(&0)
        || [hd.Width as u32, hd.Height] != frame
        || [od.Width as u32, od.Height] != frame
        || od.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 == 0
        || !p.can_store(readable(od.Format))
    {
        return false;
    }
    let Some(tiles) = p.tiles_for(frame) else { return false };
    let ahead = r.ahead.clamp(0.0, MOST_AHEAD);
    let list = r.list;
    const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    const UAV: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let tr = crate::host::transition;
    super::with_stash(list, r.game, |stash| {
        let near = if stash.near_larger || stash.log_depth { 1.0 } else { 0.0 };
        let words = camera.words();
        // (How the stash holds depth: a log of nearness, larger near.)
        let depth = [if stash.log_depth { 1.0 } else { 0.0 }, if stash.near_larger { 1.0 } else { 0.0 }];
        let moved: Vec<(&ID3D12Resource, D3D12_RESOURCE_STATES)> =
            [Some(r.frame), Some(r.hudless), r.ui].into_iter().flatten().filter(|(_, state)| state.0 & READ.0 != READ.0).collect();
        // SAFETY: an open list; our heap; the inputs moved to a shader's read and put back; ours.
        unsafe {
            list.SetDescriptorHeaps(&[Some(p.heap.clone())]);
            let mut before: Vec<_> = moved.iter().map(|(t, s)| tr(t, *s, READ)).collect();
            if r.out.1 != UAV {
                before.push(tr(r.out.0, r.out.1, UAV));
            }
            list.ResourceBarrier(&before);
        }
        let stash_in = Some((&stash.tex, DXGI_FORMAT_R16G16B16A16_FLOAT));
        let table = p.table([stash_in, None, None, None, None], (&tiles, DXGI_FORMAT_R32G32B32A32_FLOAT));
        p.dispatch_with(list, &p.tiles.clone(), table, tile_grid(frame), [stash.share[0], stash.share[1], near, 0.0], [0.0, depth[0], depth[1], 0.0], Some(&words));
        // SAFETY: an open list; the tiles of ours, written then read.
        unsafe { list.ResourceBarrier(&[tr(&tiles, UAV, READ)]) };
        let ui = r.ui.map(|(u, _)| {
            // SAFETY: a live resource's description.
            (u, unsafe { u.GetDesc() }.Format)
        });
        let table = p.table(
            [stash_in, Some((&tiles, DXGI_FORMAT_R32G32B32A32_FLOAT)), Some((r.hudless.0, hd.Format)), Some((r.frame.0, fd.Format)), ui],
            (r.out.0, od.Format),
        );
        p.dispatch_with(
            list,
            &p.ahead.clone(),
            table,
            frame,
            [stash.share[0], stash.share[1], near, ahead],
            [if ui.is_some() { 1.0 } else { 0.0 }, depth[0], depth[1], 0.0],
            Some(&words),
        );
        // SAFETY: as above; everything back to its state between uses.
        unsafe {
            let mut after: Vec<_> = moved.iter().map(|(t, s)| tr(t, READ, *s)).collect();
            if r.out.1 != UAV {
                after.push(tr(r.out.0, UAV, r.out.1));
            }
            after.push(tr(&tiles, READ, UAV));
            list.ResourceBarrier(&after);
        }
    })
    .is_some()
}

// Mud-Vision's slide edges (`super::mudvision::edges`; AMD only, behind `CMAC_AMD_MUDVISION` and
// `CMAC_AMD_MUDVISION_EDGES`, all parts on by default under the master): the gap frame (or its camera mode) with
// three changes for moving things' edges, made from `SOURCE` (or `camera_source`) by `EDGE_EDITS` and the
// `mend` pass in `MEND_SOURCE`. `record`, `SOURCE` and the camera passes are untouched (a test holds the first
// two byte for byte); with the switch off the slide records through `record_with_camera` as before.

/// What the edge passes put in place of their source's text, each found exactly once there (in `SOURCE` and
/// in `camera_source`'s): the depth helper after `maxc`, the ahead pass's bits (ext.w: 1 reveal, 2 the shadows'
/// step, 4 STEADY's sharp), and what a point no surface lands on takes; and the shadows' step on the chosen point
/// before its colour is read ([`FOLLOW_HLSL`]), then the sharpening of that sample (`mudvision::steady`); and the
/// gap-ahead rules' helpers before the ahead pass (`mudvision::gapahead`: ext.w bits 16 class, 32 reactive, 64 thin,
/// 128 thin's point read), their hold after the reveal, their point read and pull after the sharpening. The last
/// two: Mud-Vision's BACK mask at t5 (`mudvision::back`, ext.w bit 512; the edge passes' sets hold 6 shader resources).
const EDGE_EDITS: [(&str, &str); 7] = [
    (
        "float maxc(float3 v) { return max(v.r, max(v.g, v.b)); }\n",
        r#"float maxc(float3 v) { return max(v.r, max(v.g, v.b)); }

// Mud-Vision's edges: the stash's nearness (larger near) from its depth (ext.y 1: log2 of nearness; ext.z 1:
// the device depth is larger near, else 1 - depth). The edge passes set ext.y and ext.z in every pass.
#define MV_REVEAL_FARTHER 0.95
#define MV_HOLE_MOTION 1.0
#define MV_HOLE_DEPTH 0.1
#define MV_DILATE_NEARER 0.02
// (STEADY's CHASE: a motion more than MV_CHASE_MOVER stash texels from none is a mover's; under MV_CHASE_STILL a
// frame is still on the picture; the reveal's walk takes at most MV_CHASE_MOST texels.)
#define MV_CHASE_MOVER 2.0
#define MV_CHASE_STILL 1.0
#define MV_CHASE_MOST 64
// (STEADY's GROUND, ext.w bit 1024: GDFG's edge-motion guard, the walk's texel moving the background's way, within
// about 45 degrees and at MV_GROUND_SPEED of its speed or more.)
#define MV_GROUND_SPEED 0.35
#define MV_GROUND_COS 0.7
#define MV_GROUND_REACH 2.0
// (BUMPER, ext.w bit 65536: its occluder moves at most MV_BUMPER_STILL of the picture's height a frame and
// MV_BUMPER_SLOW of the background's motion, which is MV_BUMPER_FAST of the height or more; the road beside it between
// MV_BUMPER_BY and MV_BUMPER_NEARER times as near as it.)
#define MV_BUMPER_STILL 0.011
#define MV_BUMPER_SLOW 0.25
#define MV_BUMPER_FAST 0.015
#define MV_BUMPER_NEARER 1.3
#define MV_BUMPER_BY 0.6
// (RINGBACK, ext.w bit 8192: its colour samples each side, and the background samples' range widened by this share of
// N's colour's distance to the mover's.)
#define MV_RING_SAMPLES 4
#define MV_RING_REACH 0.25
float mv_nearness(float z) { return ext.y > 0.5 ? exp2(z) : (ext.z > 0.5 ? z : 1.0 - z); }
// GROUND: motion v (shares) goes background motion g's way (size: texels a share).
bool mv_ground(float2 v, float2 g, float2 size) {
    float2 a = v * size, b = g * size;
    float la = length(a), lb = length(b);
    return dot(a, b) > MV_GROUND_COS * la * lb && la >= MV_GROUND_SPEED * lb;
}
// EDGEMOTION (ext.w bit 2048): the stash point q and the 4 points o around it all go g's way (GROUND's test; a macro, as
// `at_b` and `rs` come after this text: only the ahead pass uses it).
#define MV_EDGE_GROUND(q, g, o) (mv_ground(at_b(q).xy, g, rs) && mv_ground(at_b((q) + float2((o).x, 0.0)).xy, g, rs) \
    && mv_ground(at_b((q) - float2((o).x, 0.0)).xy, g, rs) && mv_ground(at_b((q) + float2(0.0, (o).y)).xy, g, rs) \
    && mv_ground(at_b((q) - float2(0.0, (o).y)).xy, g, rs))

// Mud-Vision's shadows (ext.w bit 2): the follow field of this frame in T4 (`follow_field`, its size the
// stash's used part; xy the shadow's motion against its ground d in shares; zw the ground's motion, z plus 32 on
// a moving shadow, plus 48 on its soft trailing end (moved as the shadow), plus 16 beside one, 0 elsewhere:
// mv_follow_code, 2, 3, 1 and 0).
// The point p the colour is read at moves to q = p - s d (a shadow moved by s of its own motion over its ground)
// wherever p or q is the shadow (mv_follow_q), onto the ground only: the caller checks q's motion is p's.
float4 mv_follow_at(float2 uv) {
    uint fw, fh;
    T4.GetDimensions(fw, fh);
    // (The field is the stash texture's size; its used part is the stash's share, prm.xy.)
    int2 q = clamp(int2(floor(saturate(uv) * prm.xy * float2(fw, fh))), int2(0, 0), int2(fw, fh) - 1);
    return T4.Load(int3(q, 0));
}
// 2 a moving shadow, 1 beside one, 0 neither; and the ground's motion.
float mv_follow_code(float z) { return floor((z + 8.0) / 16.0); }
float2 mv_follow_ground(float4 f) { return float2(f.z - 16.0 * mv_follow_code(f.z), f.w); }
bool mv_follow_q(float2 p, float s, out float2 q, out float2 ground) {
    float4 f = mv_follow_at(p);
    float code = mv_follow_code(f.z);
    q = p - s * f.xy;
    ground = mv_follow_ground(f);
    if (code < 0.5 || any(q < 0.0) || any(q > 1.0)) return false;
    return code > 1.5 || mv_follow_code(mv_follow_at(q).z) > 1.5;
}
// The same motion (shares; size: texels a share): within a texel, or a fifth of the larger.
bool mv_same(float2 a, float2 b, float2 size) {
    return length((a - b) * size) <= max(1.0, 0.2 * max(length(a * size), length(b * size)));
}
// The shadow's step lands on its ground: the ground's motion (mv_same), or with SHADOWFLOW (ext.w bit 16384) no mover
// against it (follow_field's mv_mover: a road streaming down and out under a chased car is no one motion).
bool mv_follow_ground_ok(float2 a, float2 ground, float2 size, uint bits) {
    if ((bits & 16384u) != 0u) return !(length((a - ground) * size) > max(2.0, 0.5 * length(ground * size)));
    return mv_same(a, ground, size);
}
// STEADY's sharp (ext.w bit 4; `mudvision::steady`, the same as `steady.hlsl`'s `mv_steady_sharp`): the resample's
// softening given back, what the Catmull-Rom sample has over the bilinear one at uv once more, held within the 2 x 2
// texels around uv (no ringing). At a texel's centre both are the texel: nothing changes there.
#define MV_SHARP 1.0
float3 mv_sharp(Texture2D<float4> T, float2 uv, float3 c) {
    float3 b = max(T.SampleLevel(lin, uv, 0).rgb, 0.0);
    int2 last = int2(sz.xy) - 1;
    int2 i0 = int2(floor(uv * sz.xy - 0.5));
    float3 t00 = max(T.Load(int3(clamp(i0, int2(0, 0), last), 0)).rgb, 0.0);
    float3 t10 = max(T.Load(int3(clamp(i0 + int2(1, 0), int2(0, 0), last), 0)).rgb, 0.0);
    float3 t01 = max(T.Load(int3(clamp(i0 + int2(0, 1), int2(0, 0), last), 0)).rgb, 0.0);
    float3 t11 = max(T.Load(int3(clamp(i0 + int2(1, 1), int2(0, 0), last), 0)).rgb, 0.0);
    float3 lo = min(min(t00, t10), min(t01, t11)), hi = max(max(t00, t10), max(t01, t11));
    return clamp(c + MV_SHARP * (c - b), lo, hi);
}
"#,
    ),
    (
        "    float3 o = cubic(T2, bp);\n",
        r#"    // (Shadows follow their caster: ext.w bit 2.)
    // (Onto the ground only: both points' motion the ground's, never a mover's or its soft edge.)
    float2 mv_fq, mv_fg;
    // (BACK, ext.w bit 512: N's point screen-fixed by N-1 against N (STATIC, T5, `mudvision/back.hlsl`): N's own,
    // unmoved, and no shadow step on it; not where the follow field moves x (a moving caster's shadow, whose step
    // is its caster's, not none).)
    // (Nested: HLSL's && does not short-circuit; the mask and the follow field are read only with their bits.)
    bool mv_held = false;
    if ((mv_bits & 512u) != 0u) {
        if ((mv_back_at(x) & 1u) != 0u) {
            mv_held = true;
            if ((mv_bits & 2u) != 0u) mv_held = !mv_follow_q(x, s, mv_fq, mv_fg);
        }
    }
    if (mv_held) bp = x;
    if (!mv_held && (mv_bits & 2u) != 0u && !mv_xs) {
        // (SHADOWFLOW, ext.w bit 16384: onto the ground the flow's way, no mover against its motion, not within a fifth.)
        if (mv_follow_q(bp, s, mv_fq, mv_fg) && mv_follow_ground_ok(at_b(mv_fq).xy, mv_fg, rs, mv_bits) && mv_follow_ground_ok(at_b(bp).xy, mv_fg, rs, mv_bits)) bp = mv_fq;
    }
    float3 o = cubic(T2, bp);
    // (STEADY's sharp: ext.w bit 4.)
    if ((mv_bits & 4u) != 0u) o = mv_sharp(T2, bp, o);
    // (Gap-ahead's thin read, ext.w bit 128: a thin source, one point of the picture, no Catmull-Rom over its edge.)
    // (Nested: HLSL's && does not short-circuit, and the test reads 13 stash texels.)
    if ((mv_bits & 128u) != 0u) {
        if (mv_thin_at(bp)) o = max(T2.SampleLevel(pnt, bp, 0).rgb, 0.0);
    }
    // (Gap-ahead's reactive pull, ext.w bit 32: toward N's own point by x's level, 2 to 7 of 7, as mode 0 pulls
    // without STEADY's REACT; the bit is sent only then, so the slides agree.)
    if ((mv_bits & 32u) != 0u) o = lerp(o, max(T2.Load(int3(p0, 0)).rgb, 0.0), saturate((mv_level_w(own.w) * 7.0 - 1.0) / 6.0));
"#,
    ),
    (
        "    float s = prm.w;\n",
        "    float s = prm.w;\n    uint mv_bits = (uint)(ext.w + 0.5);\n",
    ),
    (
        "    if (!found) bp = saturate(x - s * own.xy);\n",
        r#"    if (!found) bp = saturate(x - s * own.xy);
    // (EDGEMOTION, ext.w bit 2048: GDFG's FG3e edge motion of 2026-12-04, where every start left the picture (each of
    // the 11 starts after its 3 steps, and the 9 background starts): content coming in at the edge, and x - s own, the
    // edge stretched, is clamped onto the picture's edge. GDFG takes the frame there only if it moved that way too, at
    // least about a third as fast (a car the camera follows, touching the edge, hardly moves on the screen and would be
    // stretched into the band beside it, where the road nearing the camera is as near as the car: no depth test tells
    // them apart). Where that point and the 4 GROUND_REACH pixels around it do not all go own's way, x itself (N there,
    // the edge's content held: what came in from off the picture is unknown); and the reveal's pick and CHASE are not
    // asked of it (they would take the car again, by depth). No walk toward x as slide 2's: the stash's mend spreads
    // the nearer road's motion over the car's rows there, and a walk took the car for road. Under a mover's distance
    // (MV_CHASE_MOVER), or with any start on the picture, as before.)
    bool mv_em = false;
    if (!found && (mv_bits & 2048u) != 0u) {
        float mv_el = length(own.xy * rs);
        float2 mv_eo = MV_GROUND_REACH * sz.zw;
        bool mv_out = true;
        [unroll] for (int c2 = 0; c2 < 11; c2++) {
            float2 p2 = x - s * cand[c2];
            float4 st2 = at_b(p2);
            [unroll] for (int it2 = 0; it2 < 3; it2++) {
                p2 = x - s * st2.xy;
                st2 = at_b(p2);
            }
            if (all(p2 >= 0.0) && all(p2 <= 1.0)) mv_out = false;
        }
        [unroll] for (int b2 = 0; b2 < 9; b2++) {
            float2 p2 = x - s * back[b2];
            if (all(p2 >= 0.0) && all(p2 <= 1.0)) mv_out = false;
        }
        if (mv_out && mv_el > MV_CHASE_MOVER && !MV_EDGE_GROUND(bp, own.xy, mv_eo)) {
            mv_em = true;
            bp = x;
        }
    }
    // (RINGBACK, ext.w bit 8192: the ring the stash's dilations gave a mover (its 3 x 3 nearest, and the mending pass's
    // one more). Those texels carry the mover's motion and depth but N shows what lies beside it there; on its trailing
    // side no start lands on them (x - s v steps onto the background, which steps back), and the fallback x - s v(x) was
    // the background s v further on: the road behind a passing car dragged along with it. Where x's own motion is a
    // mover's distance from its tile's farthest surface's g, the background's edge within the rim and a texel along
    // g - v(x) (a texel farther by 5 % moving as g), and N's colour at x within the range of the background's samples
    // past that edge (widened by a quarter of its distance to the nearest of the mover's past the rim): background. It
    // takes the background's own motion, x - s g (x itself within half a texel: N's own pixel, no resample reaching over
    // the mover's edge; farther, only onto the background), and no pick, CHASE or BACKFILL. None found, or N's colour
    // the mover's (its soft edge, a shrunk motion edge): as before.)
    bool mv_rg = false;
    // (UNDERPART, ext.w bit 32768: x itself taken by GROUND (no shadow step on it: x is already where its shadow is).)
    bool mv_xs = false;
    if (!found && !mv_em && (mv_bits & 8192u) != 0u) {
        float2 mv_g = back[4];
        float2 mv_rrel = (mv_g - own.xy) * rs;
        float mv_rlr = length(mv_rrel);
        if (!mv_same_motion(own.xy, mv_g, rs) && mv_rlr > MV_CHASE_MOVER) {
            float2 mv_rstp = mv_rrel / mv_rlr / rs;
            float mv_rnb = mv_nearness(own.z) * MV_REVEAL_FARTHER;
            int mv_rr = mv_rim();
            int mv_kb = 0;
            [loop] for (int mv_rk = 1; mv_rk <= mv_rr + 1; mv_rk++) {
                float2 q = x + float(mv_rk) * mv_rstp;
                if (any(q < 0.0) || any(q > 1.0)) break;
                float4 t = at_b(q);
                if (mv_nearness(t.z) < mv_rnb && mv_same_motion(t.xy, mv_g, rs)) { mv_kb = mv_rk; break; }
            }
            if (mv_kb > 0) {
                float3 mv_rc = max(T2.Load(int3(p0, 0)).rgb, 0.0);
                float3 mv_lo = 3.4e38, mv_hi = -3.4e38;
                float mv_dmv = 3.4e38;
                bool mv_any = false;
                [unroll] for (int mv_rj = 0; mv_rj < MV_RING_SAMPLES; mv_rj++) {
                    float2 qb = x + float(mv_kb + mv_rj) * mv_rstp;
                    if (all(qb >= 0.0) && all(qb <= 1.0) && mv_nearness(at_b(qb).z) < mv_rnb) {
                        float3 cb = max(T2.SampleLevel(pnt, qb, 0).rgb, 0.0);
                        mv_lo = min(mv_lo, cb);
                        mv_hi = max(mv_hi, cb);
                        mv_any = true;
                    }
                    float2 qm = x + float(mv_kb - mv_rr - 2 - mv_rj) * mv_rstp;
                    if (all(qm >= 0.0) && all(qm <= 1.0) && mv_nearness(at_b(qm).z) >= mv_rnb)
                        mv_dmv = min(mv_dmv, maxc(abs(mv_rc - max(T2.SampleLevel(pnt, qm, 0).rgb, 0.0))));
                }
                float2 mv_rh = x - s * mv_g;
                float4 mv_rhb = at_b(mv_rh);
                bool mv_byx = length((mv_rh - x) * rs) < 0.5;
                bool mv_src = mv_byx || (mv_nearness(mv_rhb.z) < mv_rnb && mv_same_motion(mv_rhb.xy, mv_g, rs));
                float mv_w = MV_RING_REACH * mv_dmv;
                bool mv_within = mv_dmv < 3.0e38 && mv_any && all(mv_rc >= mv_lo - mv_w) && all(mv_rc <= mv_hi + mv_w);
                if (mv_within && all(mv_rh >= 0.0) && all(mv_rh <= 1.0) && mv_src) {
                    mv_rg = true;
                    bp = mv_byx ? x : mv_rh;
                }
            }
        }
    }
    // (Revealed and no background landed: of the starts' sources on the picture, the nearest to x whose
    // surface is clearly farther than that fallback's. Where x was a mover's and its own motion stepped onto
    // the mover again, the background behind the mover, never the mover pulled out over what it reveals.)
    if (!found && !mv_em && !mv_rg && (mv_bits & 1u) != 0u) {
        float nb = mv_nearness(at_b(bp).z) * MV_REVEAL_FARTHER;
        float4 mv_usrc = at_b(bp);
        float2 pick = bp;
        float pd = 3.4e38;
        [unroll] for (int r0 = 0; r0 < 11; r0++) {
            float2 q = x - s * cand[r0];
            float dq = length((q - x) * rs);
            if (all(q >= 0.0) && all(q <= 1.0) && dq < pd && mv_nearness(at_b(q).z) < nb) { pd = dq; pick = q; }
        }
        [unroll] for (int r1 = 0; r1 < 9; r1++) {
            float2 q = x - s * back[r1];
            float dq = length((q - x) * rs);
            if (all(q >= 0.0) && all(q <= 1.0) && dq < pd && mv_nearness(at_b(q).z) < nb) { pd = dq; pick = q; }
        }
        bp = pick;
        // (STEADY's CHASE, ext.w bit 8: the farthest surface's motion of x's tile a mover's: its source x - s vb lies
        // under the occluder; stepped along vb a texel at a time, out of it, the first farther texel: the background
        // stretched over the band, never x itself unmoved (the background frozen behind a still subject).)
        float2 vb = back[4];
        float2 vt = vb * rs;
        float lv = length(vt);
        if ((mv_bits & 8u) != 0u && lv > MV_CHASE_MOVER) {
            float2 q0 = x - s * vb;
            float2 stp = vt / lv / rs;
            // (STEADY's GROUND, ext.w bit 1024: only a texel moving the background's way, it and the 4 points
            // MV_GROUND_REACH pixels around it (the resample's reach: the stash's 3 x 3 and the picture's soft edge),
            // never the held subject's low body at the background's depth; up to x, never past it (the road there ran
            // back), past the most longer steps over the whole band; none by x, x itself at the background's depth.)
            bool mv_gr = (mv_bits & 1024u) != 0u;
            int most = min((int)ceil(s * lv) + 2, MV_CHASE_MOST);
            if (mv_gr) {
                most = min((int)floor(s * lv + 1e-3), MV_CHASE_MOST);
                if (s * lv > float(MV_CHASE_MOST)) stp *= s * lv / float(MV_CHASE_MOST);
            }
            float2 mv_o = MV_GROUND_REACH * sz.zw;
            bool mv_got = false;
            [loop] for (int k = 0; k <= most; k++) {
                float2 q = q0 + float(k) * stp;
                if (any(q < 0.0) || any(q > 1.0)) break;
                float4 bq4 = at_b(q);
                bool mv_ok = mv_nearness(bq4.z) < nb;
                if (mv_ok && mv_gr) {
                    mv_ok = mv_ground(bq4.xy, vb, rs) && mv_ground(at_b(q + float2(mv_o.x, 0.0)).xy, vb, rs) && mv_ground(at_b(q - float2(mv_o.x, 0.0)).xy, vb, rs)
                        && mv_ground(at_b(q + float2(0.0, mv_o.y)).xy, vb, rs) && mv_ground(at_b(q - float2(0.0, mv_o.y)).xy, vb, rs);
                }
                if (mv_ok) { bp = q; mv_got = true; break; }
            }
            // (UNDERPART, ext.w bit 32768: the source a part that does not move the background's way (a hitch, an exhaust,
            // a bumper's underside): x itself where it moves the background's way and is farther than that part at all; the
            // road right behind a part hanging low is barely farther than it, never 5 %. Nested: HLSL's && does not
            // short-circuit.)
            bool mv_xg = mv_nearness(at_b(x).z) < nb;
            if (mv_gr && !mv_got && !mv_xg && (mv_bits & 32768u) != 0u) {
                if (!mv_ground(mv_usrc.xy, vb, rs)) mv_xg = mv_nearness(at_b(x).z) < mv_nearness(mv_usrc.z) && mv_ground(at_b(x).xy, vb, rs);
            }
            if (mv_gr && !mv_got && mv_xg) { bp = x; mv_xs = (mv_bits & 32768u) != 0u; }
        }
    }
    // (BACKFILL, ext.w bit 4096: GDFG's BACKFILL with its same_motion (gdfg.hlsl) for the slides along N's own motion.
    // A revealed point's background source h = x - s vb (vb: x's tile's farthest surface's motion) on a surface that
    // does not move as the background (the occluder: a chased car, a passing car, or the ring the stash's dilation gave
    // it): walked from h away from the occluder (along vb - v(h)), a stash texel at a time, at most the band's width
    // s |vb - v(h)| and 2 texels more, to the first texel that moves as the background (same_motion, it and the 4
    // points MV_GROUND_REACH pixels around) and is clearly farther than the occluder: the background's edge. Then the
    // point as far past that edge as h lay under the occluder (the background mirrored at its edge: its texture, never
    // one texel stretched over the band, and no seam where the band meets what lands), or the edge itself where that
    // point is not background. None found: as the rules before gave.)
    if (!found && !mv_em && !mv_rg && (mv_bits & 4096u) != 0u) {
        float2 mv_bv = back[4];
        float2 mv_bh = x - s * mv_bv;
        if (all(mv_bh >= 0.0) && all(mv_bh <= 1.0)) {
            float4 mv_bo = at_b(mv_bh);
            float2 mv_brel = (mv_bv - mv_bo.xy) * rs;
            float mv_blr = length(mv_brel);
            if (!mv_same_motion(mv_bo.xy, mv_bv, rs) && mv_blr > MV_CHASE_MOVER) {
                float mv_bnb = mv_nearness(mv_bo.z) * MV_REVEAL_FARTHER;
                float2 mv_bstp = mv_brel / mv_blr / rs;
                float2 mv_boff = MV_GROUND_REACH * sz.zw;
                int mv_bmost = min((int)ceil(s * mv_blr) + 2, MV_CHASE_MOST);
                // (BUMPER, ext.w bit 65536, a chase camera's own car: the occluder hardly moves on the picture while the
                // background streams. x stepped back the occluder's way, x - s v(h), lies beside it in N just as x does in
                // the slide: road N shows, in the car's own shadow, whatever the car's outline. Only ground (the follow
                // field's w 1: no ground, or nothing to tell shadows by, where the rest of that shadow slides with the
                // road), no mover, about as near as the occluder (much nearer: the car fills x's tile and h is the
                // background). No walk, no mirror, no shadow step. Nested: HLSL's && does not short-circuit.)
                if ((mv_bits & 65536u) != 0u) {
                    float mv_bl = length(mv_bv * rs);
                    float2 mv_bc = x - s * mv_bo.xy;
                    if (mv_bl >= MV_BUMPER_FAST * rs.y && length(mv_bo.xy * rs) <= min(MV_BUMPER_STILL * rs.y, MV_BUMPER_SLOW * mv_bl)
                        && all(mv_bc >= 0.0) && all(mv_bc <= 1.0)) {
                        float4 mv_bb = at_b(mv_bc);
                        float4 mv_bf = mv_follow_at(mv_bc);
                        float mv_bn = mv_nearness(mv_bb.z), mv_bon = mv_nearness(mv_bo.z);
                        if ((mv_follow_code(mv_bf.z) > 0.5 || mv_bf.w < 0.5) && mv_bn >= MV_BUMPER_BY * mv_bon && mv_bn <= MV_BUMPER_NEARER * mv_bon
                            && length((mv_bb.xy - mv_bv) * rs) <= max(2.0, 0.5 * mv_bl)) {
                            bp = mv_bc;
                            mv_xs = true;
                            mv_bmost = 0;
                        }
                    }
                }
                [loop] for (int mv_bk = 1; mv_bk <= mv_bmost; mv_bk++) {
                    float2 q = mv_bh + float(mv_bk) * mv_bstp;
                    if (any(q < 0.0) || any(q > 1.0)) break;
                    if (mv_backlike(q, mv_bv, mv_bnb, mv_boff, rs)) {
                        float2 mq = q + float(mv_bk) * mv_bstp;
                        bp = all(mq >= 0.0) && all(mq <= 1.0) && mv_backlike(mq, mv_bv, mv_bnb, mv_boff, rs) ? mq : q;
                        break;
                    }
                }
            }
        }
    }
    // (Gap-ahead's hold, ext.w bits 16, 32, 64: GDFG's classed, reactive and thin points keep their own motion.
    // Where x's own surface (classed, reactive at half or more, or thin) is still at x - s v(x) (the same surface by
    // 12 %, a class the same class), x takes that, never a farther surface found by another start, the background's
    // motion, the reveal's pick or CHASE's walk: hair, leaves and wires not punctured by what lies behind them. Where
    // x's own motion steps off its surface (a mover's trailing band) nothing changes.)
    if ((mv_bits & 112u) != 0u) {
        float2 mv_q = x - s * own.xy;
        float4 mv_o = at_b(mv_q);
        float4 mv_b = at_b(bp);
        // (Only where bp is a farther surface and x's own one is still there; then x's own texel no rim the stash's
        // 3 x 3 dilation added (its picture is what lies beside the thing), and the thin test. Nested: HLSL's && does
        // not short-circuit, and those read 9 and 13 stash texels.)
        if (all(mv_q >= 0.0) && all(mv_q <= 1.0) && mv_same_surface(mv_o.z, own.z)
            && mv_nearness(mv_b.z) < mv_nearness(own.z) && !mv_same_surface(mv_b.z, own.z)) {
            bool mv_keep = ((mv_bits & 16u) != 0u && mv_class_w(own.w) != 0u && mv_class_w(mv_o.w) == mv_class_w(own.w))
                || ((mv_bits & 32u) != 0u && mv_level_w(own.w) >= 0.5);
            if (!mv_keep && (mv_bits & 64u) != 0u) mv_keep = mv_thin_at(x);
            if (mv_keep) {
                if (mv_whole_at(x)) bp = mv_q;
            }
        }
    }
"#,
    ),
    (
        "// The gap frame: this frame carried on by s (prm.w) of a frame along its own\n",
        r#"// Mud-Vision's gap-ahead rules (ext.w bits 16 class, 32 reactive, 64 thin, 128 thin's point read, 256 the stash
// dilated once more by the mending pass; `mudvision::gapahead`): GDFG's classed, reactive and thin rules
// (gdfg.hlsl) for the slides along N's own motion. The stash's fourth channel holds class x 8 + reactive level (0 to
// 7), as GDFG's `class_of` and `level_of` read it.
#define MV_SAME_SURFACE 0.12
uint mv_class_w(float w) { return (uint)floor((w + 0.5) / 8.0); }
float mv_level_w(float w) { return saturate((w - 8.0 * floor((w + 0.5) / 8.0)) / 7.0); }
// GDFG's same_surface: the nearness within 12 % of the larger.
bool mv_same_surface(float za, float zb) {
    float a = mv_nearness(za), b = mv_nearness(zb);
    return abs(a - b) <= MV_SAME_SURFACE * max(a, b) + 1e-7;
}
// How many texels the stash grew things by: 1 (the stash pass's 3 x 3), 2 with the mending pass's dilation (bit 256).
int mv_rim() { return ((uint)(ext.w + 0.5) & 256u) != 0u ? 2 : 1; }
// The stash texel at uv and the used part's last texel.
int2 mv_texel(float2 uv, out int2 m) {
    uint sw, sh;
    T0.GetDimensions(sw, sh);
    float2 us = prm.xy * float2(sw, sh);
    m = max(int2(us + 0.5), int2(1, 1)) - 1;
    return clamp(int2(floor(saturate(uv) * us)), int2(0, 0), m);
}
// THIN: the stash texel at uv lies in a run of one surface (same_surface) at most 1 + 2 rims long along its row or
// its column, a depth step (or the used part's side) past both ends: a render texel wide before the stash grew it (a
// wire, a hair strand, a leaf), or a gap that narrow once grown over. A thick thing's edge is no run.
bool mv_thin_at(float2 uv) {
    int2 m;
    int2 t = mv_texel(uv, m);
    int most = 1 + 2 * mv_rim();
    float z = T0.Load(int3(t, 0)).z;
    bool thin = false;
    [unroll] for (int ax = 0; ax < 2; ax++) {
        int2 d = ax == 0 ? int2(1, 0) : int2(0, 1);
        int run = 1;
        [unroll] for (int sd = 0; sd < 2; sd++) {
            bool open = true;
            [unroll] for (int k = 1; k <= 5; k++) {
                int2 q = t + (sd == 0 ? d : -d) * k;
                bool past = k > most || any(q < 0) || any(q > m);
                if (open && (past || !mv_same_surface(T0.Load(int3(clamp(q, int2(0, 0), m), 0)).z, z))) open = false;
                if (open) run++;
            }
        }
        if (run <= most) thin = true;
    }
    return thin;
}
// The stash texels within a rim of uv's all of its surface (same_surface): no rim the stash grew a thing by (its
// picture is what lies beside the thing).
bool mv_whole_at(float2 uv) {
    int2 m;
    int2 t = mv_texel(uv, m);
    int r = mv_rim();
    float z = T0.Load(int3(t, 0)).z;
    bool whole = true;
    [unroll] for (int j = -2; j <= 2; j++)
        [unroll] for (int i = -2; i <= 2; i++)
            if (max(abs(i), abs(j)) <= r && !mv_same_surface(T0.Load(int3(clamp(t + int2(i, j), int2(0, 0), m), 0)).z, z)) whole = false;
    return whole;
}

// BACKFILL (ext.w bit 4096): GDFG's same_motion, the same surface's motion within 2 pixels and 30 % of the faster
// (shares; size: texels a share).
bool mv_same_motion(float2 a, float2 b, float2 size) {
    return length((a - b) * size) <= 2.0 + 0.3 * max(length(a * size), length(b * size));
}
// The stash point q background moving as g: it and the 4 points o around it the same motion as g, and q farther than
// nearness nb.
bool mv_backlike(float2 q, float2 g, float nb, float2 o, float2 size) {
    float4 t = at_b(q);
    return mv_nearness(t.z) < nb && mv_same_motion(t.xy, g, size) && mv_same_motion(at_b(q + float2(o.x, 0.0)).xy, g, size)
        && mv_same_motion(at_b(q - float2(o.x, 0.0)).xy, g, size) && mv_same_motion(at_b(q + float2(0.0, o.y)).xy, g, size)
        && mv_same_motion(at_b(q - float2(0.0, o.y)).xy, g, size);
}

// The gap frame: this frame carried on by s (prm.w) of a frame along its own
"#,
    ),
    // (Mud-Vision's BACK: the edge passes' sets hold a sixth shader resource, the mask at t5.)
    ("DescriptorTable(SRV(t0, numDescriptors=5))", "DescriptorTable(SRV(t0, numDescriptors=6))"),
    (
        "Texture2D<float4> T4 : register(t4);\n",
        r#"Texture2D<float4> T4 : register(t4);
// Mud-Vision's BACK (`mudvision/back.hlsl`): N's backward mask (R8_UINT; 1 STATIC, 2 UNLIKE, 4 GHOST, 8 darker and
// 16 lighter past N-1's 3 x 3: SHADE) at the stash texture's size, its used part the stash's share (prm.xy in the
// ahead pass); a null view (0) where none is bound.
Texture2D<uint> T5 : register(t5);
uint mv_back_at(float2 uv) {
    uint bw, bh;
    T5.GetDimensions(bw, bh);
    if (bw == 0u) return 0u;
    int2 q = clamp(int2(floor(saturate(uv) * prm.xy * float2(bw, bh))), int2(0, 0), int2(bw, bh) - 1);
    return T5.Load(int3(q, 0)).r;
}
"#,
    ),
];

/// The mending pass, added after the edited source.
const MEND_SOURCE: &str = r#"
// Mud-Vision's mended stash (sz: the stash's used part; T0 the stash; ext.y, ext.z its depth's form). A texel
// whose motion differs from that of the surfaces at its own depth on both sides of it (left and right, or above
// and below; the first texel of another motion within 24 each way), those two agreeing, takes theirs: a part of
// a moving thing drawn without its own motion (glass drawn after the motion pass: the camera's motion only)
// moves with it. A texel whose first other-motion neighbour is not at its depth (a see-through hole, an edge)
// keeps its own. Within a pixel of motion is the same motion (prm.w bit 1).
// Then (prm.w bit 2) one texel more of dilation: the nearest of the 3 x 3 around, where it is nearer by more than
// 2 % (the stash pass took the nearest of 3 x 3 already; a mover's soft visible edge is wider than that), with
// that texel's mended motion: a texel that takes a glass texel takes the glass's mended motion, not the camera's.
// mv_mend_xy: the holes walk at texel p, whose stash value is c (c's own motion without bit 1).
float2 mv_mend_xy(int2 p, float4 c) {
    int2 m = int2(sz.xy) - 1;
    uint bits = (uint)(prm.w + 0.5);
    float nc = mv_nearness(c.z);
    int2 dirs[4] = { int2(-1, 0), int2(1, 0), int2(0, -1), int2(0, 1) };
    int radii[5] = { 2, 4, 8, 16, 24 };
    float2 hit[4];
    bool got[4];
    [unroll] for (int d = 0; d < 4; d++) {
        hit[d] = float2(0.0, 0.0);
        got[d] = false;
        bool stop = false;
        [unroll] for (int k = 0; k < 5; k++) {
            int2 q = p + dirs[d] * radii[k];
            if (any(q < 0) || any(q > m)) stop = true;
            if (!stop && !got[d] && (bits & 1u) != 0u) {
                float4 t = T0.Load(int3(q, 0));
                if (length((t.xy - c.xy) * sz.xy) > MV_HOLE_MOTION) {
                    float nt = mv_nearness(t.z);
                    if (abs(nt - nc) <= MV_HOLE_DEPTH * max(max(nt, nc), 1e-30)) {
                        hit[d] = t.xy;
                        got[d] = true;
                    } else {
                        stop = true;
                    }
                }
            }
        }
    }
    bool lr = got[0] && got[1] && length((hit[0] - hit[1]) * sz.xy) <= MV_HOLE_MOTION;
    bool ud = got[2] && got[3] && length((hit[2] - hit[3]) * sz.xy) <= MV_HOLE_MOTION;
    if (lr && ud) return 0.25 * (hit[0] + hit[1] + hit[2] + hit[3]);
    if (lr) return 0.5 * (hit[0] + hit[1]);
    if (ud) return 0.5 * (hit[2] + hit[3]);
    return c.xy;
}
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void mend(uint3 di : SV_DispatchThreadID) {
    BEGIN
    int2 p = int2(id);
    int2 m = int2(sz.xy) - 1;
    uint bits = (uint)(prm.w + 0.5);
    float4 c = T0.Load(int3(p, 0));
    float nc = mv_nearness(c.z);
    c.xy = mv_mend_xy(p, c);
    if ((bits & 2u) != 0u) {
        float4 best = c;
        int2 bq = p;
        float nb = nc * (1.0 + MV_DILATE_NEARER);
        [unroll] for (int j = -1; j <= 1; j++)
            [unroll] for (int i = -1; i <= 1; i++) {
                int2 q = clamp(p + int2(i, j), int2(0, 0), m);
                float4 t = T0.Load(int3(q, 0));
                float nt = mv_nearness(t.z);
                // (STEADY's CHASE, bit 4: never a surface still on the picture over a texel whose motion is a
                // mover's distance from it: a chase camera's subject over its streaming ground.)
                bool still_over = (bits & 4u) != 0u && length(t.xy * sz.xy) < MV_CHASE_STILL && length((c.xy - t.xy) * sz.xy) > MV_CHASE_MOVER;
                if (nt > nb && !still_over) { nb = nt; best = t; bq = q; }
            }
        if (any(bq != p)) best.xy = mv_mend_xy(bq, best);
        c = best;
    }
    O[id] = c;
}
"#;

/// Mud-Vision's shadows follow their caster (`CMAC_AMD_MUDVISION_SHADOW_FOLLOW`; `super::mudvision::edges`): five
/// passes (six dispatches) once per real frame, over the stash's used part (sz), whose follow field both slide
/// paths read.
/// - `follow_lum`: the frame's light (T1 its HUD-less picture) at each stash texel, kept for the next frame too
///   (one half float a texel).
/// - `follow_tiles` and `follow_grow` (along x, then y): the least and most motion of each 32 x 32 tile of the
///   stash, then of every tile within the mover search's reach of each; `follow_field` skips the search (and all
///   after it) where no motion in reach can be a mover's against the ground's. Only a gate: the field is the same
///   bit for bit.
/// - `follow_field`: T0 the stash, T1 this frame's light, T2 the last frame's (prm.z 1: it is the last frame's),
///   T3 the grown bounds, prm.w the scale (render height / 1440). Its cheap tests come first (the last frame's
///   light; darker than half the third brightest of all 16 ring texels, before the stash is read; the bounds), and
///   the edge marches stop at their first lit point. A texel is a moving shadow when it is on the ground (its motion the
///   one most of a ring of 8, R = 40 scale texels away, share; nearness on the plane of an opposite pair within
///   3 %), darker than half the lit ground (the third brightest of the ground in rings R and 3R), a mover lies
///   within 192 scale texels (the nearest along 8 directions; dark or the mover half way there), and the light of
///   the last frame says the shadow moved with it: along the shadow's own motion over its ground d (the mover's
///   less the ground's; edges looked for up to 6 R away), its trailing edge (the first lit point behind) was dark in the last frame at the same
///   ground point, and its leading edge (the last dark point ahead) was lit; each edge found and on the ground
///   votes, any vote for still and it is not. Out: (d, 1, 0), else 0. A tree's or a parked car's shadow beside a
///   passing car stays: its edges were where they are.
/// - `follow_spread`: in place on the field, each moving shadow's texel marks the ground ahead of it along d (up
///   to two frames' worth) as beside the shadow, with its d, so the slide finds the shadow's leading edge from the
///   lit ground it reaches; then walks back over the shadow's soft trailing end (a penumbra: darker than the lit
///   ground by 8 % and brightening outward, up to a quarter ring), marked to move as the shadow (T1 the light).
///   Only shadow texels work.
/// - `follow_plane` (SHADOWGROUND, before `follow_field`): the ground's plane, kept in the grown bounds' last row; the
///   field, `follow_fill` (then a closing of the marks' holes) and the spread mark texels on it only.
const FOLLOW_HLSL: &str = r#"
#define MV_SHADOW_DARK 0.5
#define MV_SHADOW_RING 40.0
#define MV_SHADOW_PLANE 0.03
#define MV_SHADOW_MOVED 0.6
#define MV_SHADOW_STILL 0.85
float mv_lum(float3 c) { return dot(max(c, 0.0), float3(0.2126, 0.7152, 0.0722)); }
bool mv_mover(float2 v, float2 ground, float2 size) {
    return length((v - ground) * size) > max(2.0, 0.5 * length(ground * size));
}
// The light at t (texels, centres at + 0.5), bilinear inside the used part sz.xy of the texture: this frame's
// and the last frame's.
float2 mv_light_uv(float2 t) {
    uint w, h;
    T1.GetDimensions(w, h);
    return clamp(t, 0.5, sz.xy - 0.5) / float2(w, h);
}
float mv_light_now(float2 t) { return T1.SampleLevel(lin, mv_light_uv(t), 0).r; }
float mv_light_last(float2 t) { return T2.SampleLevel(lin, mv_light_uv(t), 0).r; }

// SHADOWGROUND (ext.w 8 in the field's, the fill's and the spread's passes): the ground's plane (`follow_plane`), its
// nearness a x + b y + c over the stash's shares, in the last row of T3 (past the bounds' used part). On it: a texel
// within MV_PLANE_ON of it; a caster stands in front of it by MV_PLANE_OVER or more. None found: (0, 0, -1), nothing on it.
#define MV_PLANE_FIT 0.025
#define MV_PLANE_ON 0.05
#define MV_PLANE_OVER 0.03
#define MV_PLANE_LEAST 41u
float3 mv_plane() {
    uint w, h;
    T3.GetDimensions(w, h);
    return T3.Load(int3(0, int(h) - 1, 0)).xyz;
}
float mv_plane_at(float3 pl, int2 q) { return pl.x * (float(q.x) + 0.5) / sz.x + pl.y * (float(q.y) + 0.5) / sz.y + pl.z; }
bool mv_on_plane(float3 pl, float z, int2 q) {
    float g = mv_plane_at(pl, q);
    return g > 0.0 && abs(mv_nearness(z) - g) <= MV_PLANE_ON * g;
}
bool mv_over_plane(float3 pl, float z, int2 q) { return mv_nearness(z) > (1.0 + MV_PLANE_OVER) * mv_plane_at(pl, q); }

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void follow_lum(uint3 di : SV_DispatchThreadID) {
    BEGIN
    O[id] = float4(mv_lum(T1.SampleLevel(lin, fc * sz.zw, 0).rgb), 0.0, 0.0, 1.0);
}

// The stash's motion bounds for the mover search's gate. follow_tiles: T0 the stash, prm.xy its used part; one
// 8 x 8 group a 32 x 32 tile (16 loads a thread, each of the group's 8 x 8 side by side), out the least (xy) and
// most (zw) motion of its texels. follow_grow, along x (prm.x 0) then y (1): T0 the tiles (sz their used part),
// prm.w the scale; out the bounds of every tile within the search's reach (192 scale texels) of each along the
// axis, so after both of every tile in the square of that reach. Past MV_GROW_MOST tiles, every motion.
#define MV_GROW_MOST 16
groupshared float4 mv_bounds[64];
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void follow_tiles(uint3 gt : SV_GroupThreadID, uint3 g : SV_GroupID, uint gi : SV_GroupIndex) {
    int2 m = int2(prm.xy) - 1;
    float inf = asfloat(0x7f800000);
    float4 b = float4(inf, inf, -inf, -inf);
    int2 o = int2(g.xy) * 32 + int2(gt.xy);
    [unroll] for (int j = 0; j < 4; j++)
        [unroll] for (int i = 0; i < 4; i++) {
            float2 v = T0.Load(int3(min(o + int2(i, j) * 8, m), 0)).xy;
            b = float4(min(b.xy, v), max(b.zw, v));
        }
    mv_bounds[gi] = b;
    GroupMemoryBarrierWithGroupSync();
    [unroll] for (uint s = 32u; s > 0u; s >>= 1) {
        if (gi < s) {
            float4 n = mv_bounds[gi + s];
            b = float4(min(b.xy, n.xy), max(b.zw, n.zw));
            mv_bounds[gi] = b;
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (gi == 0u) O[g.xy] = b;
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void follow_grow(uint3 di : SV_DispatchThreadID) {
    BEGIN
    int2 t = int2(id);
    int2 m = int2(sz.xy) - 1;
    // (A tile more than the search's farthest radius: its texels lie within this many tiles of the texel's.)
    int g = (max(1, (int)(192.0 * prm.w + 0.5)) + 32) / 32;
    int2 ax = prm.x > 0.5 ? int2(0, 1) : int2(1, 0);
    float4 b = T0.Load(int3(t, 0));
    [unroll] for (int i = 1; i <= MV_GROW_MOST; i++) {
        if (i <= g) {
            float4 n0 = T0.Load(int3(clamp(t + ax * i, int2(0, 0), m), 0));
            float4 n1 = T0.Load(int3(clamp(t - ax * i, int2(0, 0), m), 0));
            b = float4(min(b.xy, min(n0.xy, n1.xy)), max(b.zw, max(n0.zw, n1.zw)));
        }
    }
    float inf = asfloat(0x7f800000);
    O[id] = g > MV_GROW_MOST ? float4(-inf, -inf, inf, inf) : b;
}

// SHADOWGROUND: the ground's plane in N's stash (T0, prm.xy its used part; one group). A flat thing's nearness is linear
// on the picture, and the ground's grows downward, hardly across, from 0 at the horizon: the best of 1024 planes through
// three of 512 samples (most of 128 of them, spread evenly, within MV_PLANE_FIT of it), then the least squares of all its
// samples. Out (in O's last row, the grown bounds' spare one) a, b, c; (0, 0, -1) where the best holds under a twelfth of
// the samples.
groupshared float3 mv_ps[512];
groupshared uint mv_pn[64];
groupshared float3 mv_pp[64];
bool mv_plane_has(float3 pl, float3 p) {
    float q = pl.x * p.x + pl.y * p.y + pl.z;
    return q > 0.0 && abs(p.z - q) < MV_PLANE_FIT * q;
}
bool mv_plane_sound(float3 pl) {
    float horizon = -(pl.z + 0.5 * pl.x);
    return pl.y > 0.0 && abs(pl.x) <= 0.5 * pl.y && horizon >= -pl.y && horizon <= 0.75 * pl.y;
}
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void follow_plane(uint gi : SV_GroupIndex) {
    [unroll] for (uint i = 0u; i < 8u; i++) {
        uint n = gi * 8u + i;
        float u = (float(n % 32u) + 0.5) / 32.0;
        float v = 0.3 + (1.0 - 0.3) * (float(n / 32u) + 0.5) / 16.0;
        int2 q = int2(float2(u, v) * prm.xy);
        mv_ps[n] = float3((float2(q) + 0.5) / prm.xy, mv_nearness(T0.Load(int3(q, 0)).z));
    }
    GroupMemoryBarrierWithGroupSync();
    uint best = 0u;
    float3 got = float3(0.0, 0.0, -1.0);
    [loop] for (uint t = 0u; t < 16u; t++) {
        uint r = ((gi * 16u + t) * 0x9e3779b9u) ^ 0x12345678u;
        float3 p[3];
        [unroll] for (int k = 0; k < 3; k++) {
            r ^= r << 13;
            r ^= r >> 17;
            r ^= r << 5;
            p[k] = mv_ps[r % 512u];
        }
        float3 e1 = p[1] - p[0], e2 = p[2] - p[0];
        float det = e1.x * e2.y - e2.x * e1.y;
        if (abs(det) > 0.004) {
            float2 g = float2(e1.z * e2.y - e2.z * e1.y, e1.x * e2.z - e2.x * e1.z) / det;
            float3 pl = float3(g, p[0].z - g.x * p[0].x - g.y * p[0].y);
            if (mv_plane_sound(pl)) {
                uint count = 0u;
                [loop] for (uint j = 0u; j < 128u; j++) count += mv_plane_has(pl, mv_ps[(j * 5u) % 512u]) ? 1u : 0u;
                if (count > best) { best = count; got = pl; }
            }
        }
    }
    mv_pn[gi] = best;
    mv_pp[gi] = got;
    GroupMemoryBarrierWithGroupSync();
    if (gi != 0u) return;
    [loop] for (uint b = 1u; b < 64u; b++)
        if (mv_pn[b] > best) { best = mv_pn[b]; got = mv_pp[b]; }
    {
        // (The least squares over its samples, each off by a share of its nearness.)
        uint on = 0u;
        float3 ma = float3(0.0, 0.0, 0.0), mb = ma, mt = ma;
        [loop] for (uint j = 0u; j < 512u; j++) {
            float3 s = mv_ps[j];
            if (mv_plane_has(got, s)) {
                on++;
                float3 a = float3(s.x - 0.5, s.y - 0.5, 1.0) / s.z;
                ma += a.x * a;
                mb += float3(a.y * a.y, a.y * a.z, a.z * a.z);
                mt += a;
            }
        }
        float3 c0 = float3(mb.x * mb.z - mb.y * mb.y, ma.z * mb.y - ma.y * mb.z, ma.y * mb.y - ma.z * mb.x);
        float det = dot(ma, c0);
        float c11 = ma.x * mb.z - ma.z * ma.z, c12 = ma.y * ma.z - ma.x * mb.y, c22 = ma.x * mb.x - ma.y * ma.y;
        float3 fit = float3(dot(c0, mt), dot(float3(c0.y, c11, c12), mt), dot(float3(c0.z, c12, c22), mt)) / det;
        fit.z -= 0.5 * (fit.x + fit.y);
        if (on < MV_PLANE_LEAST) got = float3(0.0, 0.0, -1.0);
        else if (det > 0.0 && mv_plane_sound(fit)) got = fit;
    }
    uint ow, oh;
    O.GetDimensions(ow, oh);
    O[uint2(0u, oh - 1u)] = float4(got, 0.0);
}

// SHADOWFLOW (flow; the field pass's ext.w bit 2, where the texel is no moving shadow without it): the ground's motion
// at p is p's own (c), and the ground is told by a flow, not one motion (a car driven forward: the road streams down
// and outward, its motion growing with nearness, so no two ring texels R apart move within a fifth of each other and
// no shadow under a chased car was marked at speed): the flow at q is p's motion plus the inner ring's gradients
// across (3, 4) and down (1, 6), each where both ends are no mover against p's motion (else none). A plane: an
// opposite pair at p's nearness whose mean motion is p's; the ground and a mover: told against the flow at their
// point; no gate on the bounds; an edge's evidence point on the ground the same way, the same ground point a frame ago
// along its own motion, under the caster (CHASE) where that is a mover against it.
float2 mv_flow_at(float2 vg, float2 gx, float2 gy, int2 p, int2 q) {
    return vg + gx * float(q.x - p.x) + gy * float(q.y - p.y);
}
float4 mv_field_at(int2 p, bool flow) {
    float4 none = float4(0.0, 0.0, 0.0, 0.0);
    int2 m = int2(sz.xy) - 1;
    float k = prm.w;
    int r1 = max(8, (int)(MV_SHADOW_RING * k + 0.5));
    int2 ring[8] = { int2(-1, -1), int2(0, -1), int2(1, -1), int2(-1, 0), int2(1, 0), int2(-1, 1), int2(0, 1), int2(1, 1) };
    float lp = T1.Load(int3(p, 0)).r;
    int2 rq[16];
    float rl[16];
    float a1 = 0.0, a2 = 0.0, a3 = 0.0;
    [unroll] for (int j = 0; j < 16; j++) {
        rq[j] = clamp(p + ring[j & 7] * (j < 8 ? r1 : 3 * r1), int2(0, 0), m);
        rl[j] = T1.Load(int3(rq[j], 0)).r;
        float l = rl[j];
        if (l > a1) { a3 = a2; a2 = a1; a1 = l; }
        else if (l > a2) { a3 = a2; a2 = l; }
        else if (l > a3) { a3 = l; }
    }
    // (A shadow is darker than half the third brightest of its ground's ring texels, some of these 16: so of all
    // 16 too. Most texels stop here, before the stash is read.)
    if (!(lp < MV_SHADOW_DARK * a3)) return none;
    // (No mover within the search's reach whatever the ground: the ground's motion is a ring texel's, inside the
    // bounds of every motion around (T3, follow_grow) when the ring lies within their reach, and no two motions
    // in them are a mover's distance apart (the box's diagonal under 2 texels and under half its least motion;
    // margins for rounding). Still and evenly panning ground stops here, before the stash is read.)
    float4 bb = T3.Load(int3(p / 32, 0));
    int reach = 32 * ((max(1, (int)(192.0 * k + 0.5)) + 32) / 32) - 31;
    float2 span = (bb.zw - bb.xy) * sz.xy;
    float2 low = max(max(bb.xy, -bb.zw), 0.0) * sz.xy;
    if (3 * r1 <= reach && length(span) * 1.001 < max(2.0, 0.5 * length(low) * 0.999)) return none;
    float4 c = T0.Load(int3(p, 0));
    // (SHADOWGROUND, ext.w 8: only the ground can hold a moving shadow.)
    bool gnd = ((uint)(ext.w + 0.5) & 8u) != 0u;
    float3 gpl = gnd ? mv_plane() : float3(0.0, 0.0, -1.0);
    if (gnd) {
        if (!mv_on_plane(gpl, c.z, p)) return none;
    }
    float4 rt[16];
    [unroll] for (int j2 = 0; j2 < 16; j2++) rt[j2] = T0.Load(int3(rq[j2], 0));
    // (Which of the 8 near ring texels move as which: bit j of sm[i]; the same either way round.)
    uint sm[8];
    [unroll] for (int k0 = 0; k0 < 8; k0++) sm[k0] = 0u;
    [unroll] for (int k1 = 0; k1 < 8; k1++)
        [unroll] for (int j1 = k1; j1 < 8; j1++)
            if (mv_same(rt[k1].xy, rt[j1].xy, sz.xy)) { sm[k1] |= 1u << j1; sm[j1] |= 1u << k1; }
    int bn = -1;
    uint gm = 0u;
    float2 vg = rt[0].xy;
    [unroll] for (int k5 = 0; k5 < 8; k5++) {
        int n = (int)countbits(sm[k5]);
        if (n > bn) { bn = n; gm = sm[k5]; vg = rt[k5].xy; }
    }
    float2 gx = float2(0.0, 0.0), gy = float2(0.0, 0.0);
    if (flow) {
        vg = c.xy;
        float sx = float(rq[4].x - rq[3].x), sy = float(rq[6].y - rq[1].y);
        if (sx > 0.0 && !mv_mover(rt[3].xy, vg, sz.xy) && !mv_mover(rt[4].xy, vg, sz.xy)) gx = (rt[4].xy - rt[3].xy) / sx;
        if (sy > 0.0 && !mv_mover(rt[1].xy, vg, sz.xy) && !mv_mover(rt[6].xy, vg, sz.xy)) gy = (rt[6].xy - rt[1].xy) / sy;
    }
    float l1 = 0.0, l2 = 0.0, l3 = 0.0;
    int grounds = 0;
    [unroll] for (int k2 = 0; k2 < 16; k2++) {
        if (flow ? !mv_mover(rt[k2].xy, mv_flow_at(vg, gx, gy, p, rq[k2]), sz.xy) : k2 < 8 ? ((gm >> k2) & 1u) != 0u : mv_same(rt[k2].xy, vg, sz.xy)) {
            grounds++;
            float l = rl[k2];
            if (l > l1) { l3 = l2; l2 = l1; l1 = l; }
            else if (l > l2) { l3 = l2; l2 = l; }
            else if (l > l3) { l3 = l; }
        }
    }
    // (SHADOWGROUND: p is on the ground already; right under its caster no pair of the ring is.)
    bool plane = gnd;
    [unroll] for (int k3 = 0; k3 < 4; k3++) {
        float4 ta = rt[k3];
        float4 tb = rt[7 - k3];
        if (flow ? mv_same(0.5 * (ta.xy + tb.xy), vg, sz.xy) : ((gm >> k3) & 1u) != 0u && ((gm >> (7 - k3)) & 1u) != 0u) {
            float pred = 0.5 * (mv_nearness(ta.z) + mv_nearness(tb.z));
            if (abs(mv_nearness(c.z) - pred) <= MV_SHADOW_PLANE * max(pred, 1e-30)) plane = true;
        }
    }
    float lit = MV_SHADOW_DARK * l3;
    if (!(grounds >= 3 && plane && mv_same(c.xy, vg, sz.xy) && lp < lit)) return none;
    // (No mover within the search's reach: every motion around within a mover's distance of the ground's, with a
    // margin for rounding.)
    float2 far = max(abs(bb.xy - vg), abs(bb.zw - vg)) * sz.xy;
    if (!flow && length(far) * 1.001 < max(2.0, 0.5 * length(vg * sz.xy))) return none;
    float bd = 1e9;
    float2 vo = float2(0.0, 0.0);
    int2 bq = p;
    int2 bdv = int2(0, 0);
    int blo = 0, bhi = 0;
    // (Every radius loaded, unrolled: the loads go out together. Stopping at a direction's first hit, or past the
    // nearest so far, was measured slower on the card: each load then waits on the last.)
    int radii[8] = { 2, 4, 8, 16, 32, 64, 128, 192 };
    [unroll] for (int d2 = 0; d2 < 8; d2++) {
        bool hit = false;
        int rlo = 0;
        [unroll] for (int k4 = 0; k4 < 8; k4++) {
            int rr = max(1, (int)(radii[k4] * k + 0.5));
            int2 q = clamp(p + ring[d2] * rr, int2(0, 0), m);
            float4 t = T0.Load(int3(q, 0));
            float dq = length(float2(q - p));
            // (SHADOWGROUND: a caster stands in front of the ground.)
            if (!hit && mv_mover(t.xy, mv_flow_at(vg, gx, gy, p, q), sz.xy) && (!gnd || mv_over_plane(gpl, t.z, q))) {
                hit = true;
                if (dq < bd) { bd = dq; vo = t.xy; bq = q; bdv = ring[d2]; blo = rlo; bhi = rr; }
            }
            if (!hit) rlo = rr;
        }
    }
    if (bd > 1e8) return none;
    // (The first hit lies up to twice as far as the mover's edge, deep inside it: the edge, by halving between the
    // last miss and the hit, so that the half-way texel below is half-way to the caster, not into it.)
    [unroll] for (int b1 = 0; b1 < 5; b1++) {
        int mid = (blo + bhi) / 2;
        int2 q = clamp(p + bdv * mid, int2(0, 0), m);
        if (mv_mover(T0.Load(int3(q, 0)).xy, mv_flow_at(vg, gx, gy, p, q), sz.xy)) { bhi = mid; bq = q; } else blo = mid;
    }
    int2 h = p + (bq - p) / 2;
    if (!(mv_mover(T0.Load(int3(h, 0)).xy, mv_flow_at(vg, gx, gy, p, h), sz.xy) || T1.Load(int3(h, 0)).r < lit)) return none;
    float2 d = vo - vg;
    float2 u = normalize(d * sz.xy);
    float stp = 6.0 * float(r1) / 24.0;
    float2 pc = float2(p) + 0.5;
    int moved = 0, still = 0;
    // (How far the dark run reaches behind p: the leading edge's evidence point stays within it.)
    float back = 0.0;
    [unroll] for (int side = 0; side < 2; side++) {
        // (0: behind the shadow's own motion, its trailing edge; 1: ahead, its leading edge.)
        float sg = side == 0 ? -1.0 : 1.0;
        float lo = 0.0, hi = -1.0;
        [loop] for (int i = 1; i <= 24; i++) {
            float t = float(i) * stp;
            if (mv_light_now(pc + sg * u * t) >= lit) { hi = t; break; }
            lo = t;
        }
        if (hi > 0.0) {
            [unroll] for (int b = 0; b < 4; b++) {
                float mid = 0.5 * (lo + hi);
                if (mv_light_now(pc + sg * u * mid) >= lit) hi = mid; else lo = mid;
            }
            // (A little off the edge, into the lit side behind and the dark side ahead: the same ground point in
            // the last frame is as light as now when the shadow is still, darker behind or lighter ahead when it
            // moved with its caster. Up to a quarter of the ring off, past a soft edge's penumbra, and at most half
            // the motion: still inside the band the shadow moved over. Ahead, half the motion behind the leading
            // edge even where p lies nearer it than that, within the dark run: never p itself in its stead, which
            // was lit in the last frame wherever the shadow moved at all, so too large a d (a wheel's motion, not
            // the caster's) would vote moved.)
            float off = clamp(0.5 * length(d * sz.xy), 0.75, 0.25 * float(r1));
            float2 e = pc + sg * u * (side == 0 ? hi + off : max(lo - off, -back));
            float4 te = T0.Load(int3(clamp(int2(floor(e)), int2(0, 0), m), 0));
            int2 mv_ei = int2(floor(e));
            float2 ve = flow ? te.xy : vg;
            float2 el = e - ve * sz.xy;
            float2 tl = T0.Load(int3(clamp(int2(floor(el)), int2(0, 0), m), 0)).xy;
            bool ground = flow ? !mv_mover(te.xy, mv_flow_at(vg, gx, gy, p, mv_ei), sz.xy) : mv_same(te.xy, vg, sz.xy);
            if (gnd && !mv_on_plane(gpl, te.z, clamp(mv_ei, int2(0, 0), m))) ground = false;
            // (STEADY's CHASE, prm.x 1: the same ground point a frame ago, e - vg, not on the ground in N's stash:
            // under a still caster (a chase camera's own car) its light is the caster's. Then the caster's frame
            // instead: a shadow moving with its caster has at e - vo a frame ago the light it has at e now (lit past
            // its trailing edge, dark inside its leading one); a shadow still on the ground had there its other side,
            // up to |d| away. e - vo is never under the caster (e is the ground). The two lights are of other ground
            // points, so the ground's own texture tells them apart too: alike within MV_SHADOW_MOVED.)
            bool hidden = prm.x > 0.5 && (flow ? mv_mover(tl, ve, sz.xy) : !mv_same(tl, vg, sz.xy));
            if (ground && hidden) {
                float now = mv_light_now(e);
                float then = mv_light_last(e - vo * sz.xy);
                if (min(now, then) >= MV_SHADOW_MOVED * max(now, then)) moved++;
                else still++;
            } else if (ground) {
                float now = mv_light_now(e);
                float last = mv_light_last(el);
                float lighter = side == 0 ? now : last;
                float darker = side == 0 ? last : now;
                // (Mud-Vision's BACK, prm.y 1: fgshadow v4's jitter-proof change detector at e (the mask's SHADE
                // bits, T5): the shadow moved over e only where e's light left the range of the last frame's 3 x 3
                // there, lighter behind the shadow (16), darker ahead (8); unchanged within the jitter, still.)
                uint mv_sh = prm.y > 0.5 ? T5.Load(int3(clamp(int2(floor(e)), int2(0, 0), m), 0)).r : 24u;
                bool mv_changed = (mv_sh & (side == 0 ? 16u : 8u)) != 0u;
                if (darker < MV_SHADOW_MOVED * lighter && mv_changed) moved++;
                else if (darker > MV_SHADOW_STILL * lighter || (mv_sh & 24u) == 0u) still++;
            }
        }
        if (side == 0) back = lo;
    }
    bool mv_marked = moved > 0 && still == 0;
    // (SHADOWHOLD, ext.w 1: T4 the last frame's field. A texel the votes did not mark, but not both edges voting
    // still, stays a moving shadow where the last field marked one a frame ago (at pc - vo, the caster's motion) with
    // the same d: one edge's noisy vote (a road mark through its evidence point) no longer flips the shadow from moving
    // with its caster to moving with the road and back, frame by frame.)
    if (!mv_marked && still < 2 && ((uint)(ext.w + 0.5) & 1u) != 0u) {
        float4 mv_lf = T4.Load(int3(clamp(int2(floor(pc - vo * sz.xy)), int2(0, 0), m), 0));
        float mv_lc = mv_follow_code(mv_lf.z);
        if (mv_lc > 1.5 && mv_lc < 2.5 && mv_same(mv_lf.xy, d, sz.xy)) mv_marked = true;
    }
    // (No moving shadow whose edges voted still: z -4 (code 0), SHADOWFILL's stop; none after follow_field.)
    return mv_marked ? float4(d, vg.x + 32.0, vg.y) : still > 0 ? float4(0.0, 0.0, -4.0, 0.0) : none;
}

// The field: plain (one ground motion), then with SHADOWFLOW (ext.w bit 2) where that is no moving shadow. With
// SHADOWFILL (ext.w bit 4; out the raw field follow_fill reads) a texel whose edges voted still keeps z -4; else none.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void follow_field(uint3 di : SV_DispatchThreadID) {
    BEGIN
    // (Without the last frame's light there is no evidence: nothing moves, nothing is read; w 1: BUMPER's stop, as
    // follow_fill gives what is no ground.)
    if (!(prm.z > 0.5)) { O[id] = float4(0.0, 0.0, 0.0, 1.0); return; }
    uint mv_fb = (uint)(ext.w + 0.5);
    float4 f = mv_field_at(int2(id), false);
    if ((mv_fb & 2u) != 0u && !(mv_follow_code(f.z) > 0.5)) {
        float4 fl = mv_field_at(int2(id), true);
        f = mv_follow_code(fl.z) > 0.5 ? fl : (f.z < 0.0 || fl.z < 0.0) ? float4(0.0, 0.0, -4.0, 0.0) : float4(0.0, 0.0, 0.0, 0.0);
    }
    if (f.z < 0.0 && (mv_fb & 4u) == 0u) f = float4(0.0, 0.0, 0.0, 0.0);
    O[id] = f;
}

// SHADOWFILL (`follow_fill`, after follow_field, before follow_spread; T0 the stash, T1 this frame's light, T4 the
// field follow_field made, O the field): a texel the votes left unmarked, darker than half the third brightest of its
// 16 ring texels (the field's first gate) and joined to a moving shadow's texel along one of 8 directions by dark
// ground (each look on the way as dark, none a mover against the texel's own motion), is that shadow: the nearest such
// texel's caster motion (its d plus its ground) against the texel's own. The votes are per texel and the mover search
// reaches 192 scale texels: a shadow moves as one piece, never part with its caster and part with the road.
//
// With SHADOWGROUND (ext.w 8) first the closing: a ground texel the votes left unmarked with MV_CLOSE_LEAST or more of its
// 16 looks (8 directions at 8 and 16 scale texels) moving shadows, and no lighter than twice their mean light, is that
// shadow, whatever its own votes (a shadow's grain and edge noise): its first marked look's caster. And the fill (ext.w 4)
// over the ground only.
#define MV_FILL_FLOW 0.25
#define MV_CLOSE_LEAST 5
#define MV_CLOSE_LIGHT 2.0
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void follow_fill(uint3 di : SV_DispatchThreadID) {
    BEGIN
    int2 p = int2(id);
    int2 m = int2(sz.xy) - 1;
    float k = prm.w;
    float4 f = T4.Load(int3(p, 0));
    if (mv_follow_code(f.z) > 1.5) { O[id] = f; return; }
    uint mv_fb = (uint)(ext.w + 0.5);
    bool gnd = (mv_fb & 8u) != 0u;
    float3 gpl = gnd ? mv_plane() : float3(0.0, 0.0, -1.0);
    if (gnd) {
        float4 own = T0.Load(int3(p, 0));
        if (!mv_on_plane(gpl, own.z, p)) { O[id] = float4(0.0, 0.0, 0.0, 1.0); return; }
        int2 mv_cd[8] = { int2(-1, -1), int2(0, -1), int2(1, -1), int2(-1, 0), int2(1, 0), int2(-1, 1), int2(0, 1), int2(1, 1) };
        int looks = 0;
        float light = 0.0;
        float4 first = float4(0.0, 0.0, 0.0, 0.0);
        [unroll] for (int j0 = 0; j0 < 16; j0++) {
            int2 q = p + mv_cd[j0 & 7] * max(1, (int)((j0 < 8 ? 8.0 : 16.0) * k + 0.5));
            if (all(q >= 0) && all(q <= m)) {
                float4 t = T4.Load(int3(q, 0));
                if (mv_follow_code(t.z) > 1.5) {
                    if (looks == 0) first = t;
                    looks++;
                    light += T1.Load(int3(q, 0)).r;
                }
            }
        }
        if (looks >= MV_CLOSE_LEAST && T1.Load(int3(p, 0)).r * float(looks) <= MV_CLOSE_LIGHT * light) {
            O[id] = float4(first.xy + mv_follow_ground(first) - own.xy, own.x + 32.0, own.y);
            return;
        }
        if ((mv_fb & 4u) == 0u) { O[id] = float4(0.0, 0.0, 0.0, f.z < 0.0 ? 0.0 : f.w); return; }
    }
    // (A texel whose edges voted still is none, never filled.)
    if (f.z < 0.0) { O[id] = float4(0.0, 0.0, 0.0, 0.0); return; }
    int r1 = max(8, (int)(MV_SHADOW_RING * k + 0.5));
    int2 ring[8] = { int2(-1, -1), int2(0, -1), int2(1, -1), int2(-1, 0), int2(1, 0), int2(-1, 1), int2(0, 1), int2(1, 1) };
    float lp = T1.Load(int3(p, 0)).r;
    float a1 = 0.0, a2 = 0.0, a3 = 0.0;
    [unroll] for (int j = 0; j < 16; j++) {
        float l = T1.Load(int3(clamp(p + ring[j & 7] * (j < 8 ? r1 : 3 * r1), int2(0, 0), m), 0)).r;
        if (l > a1) { a3 = a2; a2 = a1; a1 = l; }
        else if (l > a2) { a3 = a2; a2 = l; }
        else if (l > a3) { a3 = l; }
    }
    float lit = MV_SHADOW_DARK * a3;
    if (!(lp < lit)) { O[id] = f; return; }
    float2 vc = T0.Load(int3(p, 0)).xy;
    int radii[8] = { 2, 4, 8, 16, 32, 64, 128, 256 };
    int bd = 0x7fffffff;
    float4 g = float4(0.0, 0.0, 0.0, 0.0);
    [unroll] for (int d2 = 0; d2 < 8; d2++) {
        [loop] for (int k4 = 0; k4 < 8; k4++) {
            int rr = max(1, (int)(radii[k4] * k + 0.5));
            int2 q = clamp(p + ring[d2] * rr, int2(0, 0), m);
            if (!(T1.Load(int3(q, 0)).r < lit) || mv_mover(T0.Load(int3(q, 0)).xy, vc, sz.xy) || rr >= bd) break;
            if (gnd) {
                if (!mv_on_plane(gpl, T0.Load(int3(q, 0)).z, q)) break;
            }
            float4 t = T4.Load(int3(q, 0));
            // (A still shadow's voted texel on the way: no join through it.)
            if (t.z < 0.0) break;
            if (mv_follow_code(t.z) > 1.5) { bd = rr; g = t; break; }
        }
    }
    if (bd == 0x7fffffff) { O[id] = f; return; }
    float2 vo = g.xy + mv_follow_ground(g);
    // (Only where the ground is no one motion: the joined texel's ground and the texel's own motion more than
    // MV_FILL_FLOW texels a frame apart, a flow, as under a chased car at speed.)
    if (!mv_mover(vo, vc, sz.xy) || length((mv_follow_ground(g) - vc) * sz.xy) <= MV_FILL_FLOW) { O[id] = f; return; }
    O[id] = float4(vo - vc, vc.x + 32.0, vc.y);
}

// Then each moving shadow's texel spreads its d ahead of it, along its own motion, over the ground it reaches
// in up to two frames (and 2 texels more; at most 64), wherever no moving shadow is. In place (O the field as
// follow_field made it): only texels that are no moving shadow are written, and only with codes beside one, so
// a moving shadow's texel and its code are the field's own whenever read; a write may race another texel's of
// the same shadow: the same values.
// Then it walks back along its motion over the shadow's soft trailing end (lighter than half the lit ground, so
// never a shadow texel of follow_field's), the trail: T1 this frame's light, the lit ground's the third brightest
// of the 16 ring texels (follow_field's first gate); past the shadow's own texels, each texel darker than that by
// MV_SHADOW_PENUMBRA and at least MV_SHADOW_RISE lighter than the one before it (a penumbra brightens outward; a
// still shadow or a dark patch beside it does not), up to a quarter of the ring, is marked code 3 (moved as the
// shadow is) wherever no shadow or trail is. Whatever the order of the writes, a texel a trail reaches ends 3
// (the ahead marks skip it, the trail overwrites them), and the trail reads only the light and the shadow's own
// texels (code 2, never written): the codes are the twin's.
#define MV_SHADOW_PENUMBRA 0.92
#define MV_SHADOW_RISE 1.02
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void follow_spread(uint3 di : SV_DispatchThreadID) {
    BEGIN
    int2 p = int2(id);
    int2 m = int2(sz.xy) - 1;
    float4 c = O[p];
    float cp = mv_follow_code(c.z);
    if (!(cp > 1.5 && cp < 2.5)) return;
    // (SHADOWGROUND, ext.w 8: T0 the stash, T3 the plane: marks on the ground only.)
    bool gnd = ((uint)(ext.w + 0.5) & 8u) != 0u;
    float3 gpl = gnd ? mv_plane() : float3(0.0, 0.0, -1.0);
    float2 dt = c.xy * sz.xy;
    float n = min(64.0, ceil(2.0 * length(dt) + 2.0));
    float2 u = normalize(dt);
    float4 zone = float4(c.xy, c.z - 16.0, c.w);
    [loop] for (float t = 1.0; t <= n; t += 1.0) {
        int2 q = clamp(int2(floor(float2(p) + 0.5 + u * t)), int2(0, 0), m);
        if (mv_follow_code(O[q].z) < 1.5) {
            bool lies = true;
            if (gnd) lies = mv_on_plane(gpl, T0.Load(int3(q, 0)).z, q);
            if (lies) O[q] = zone;
        }
    }
    int r1 = max(8, (int)(MV_SHADOW_RING * prm.w + 0.5));
    int w = max(2, (int)(0.25 * MV_SHADOW_RING * prm.w + 0.5));
    int2 ring[8] = { int2(-1, -1), int2(0, -1), int2(1, -1), int2(-1, 0), int2(1, 0), int2(-1, 1), int2(0, 1), int2(1, 1) };
    float a1 = 0.0, a2 = 0.0, a3 = 0.0;
    [unroll] for (int j = 0; j < 16; j++) {
        float l = T1.Load(int3(clamp(p + ring[j & 7] * (j < 8 ? r1 : 3 * r1), int2(0, 0), m), 0)).r;
        if (l > a1) { a3 = a2; a2 = a1; a1 = l; }
        else if (l > a2) { a3 = a2; a2 = l; }
        else if (l > a3) { a3 = l; }
    }
    float top = MV_SHADOW_PENUMBRA * a3;
    float prev = T1.Load(int3(p, 0)).r;
    float4 trail = float4(c.xy, c.z + 16.0, c.w);
    [loop] for (int i = 1; i <= w; i++) {
        int2 q = clamp(int2(floor(float2(p) + 0.5 - u * float(i))), int2(0, 0), m);
        float l = T1.Load(int3(q, 0)).r;
        float cq = mv_follow_code(O[q].z);
        if (cq > 1.5 && cq < 2.5) { prev = l; continue; }
        if (!(l < top && l >= MV_SHADOW_RISE * prev)) break;
        if (gnd) {
            if (!mv_on_plane(gpl, T0.Load(int3(q, 0)).z, q)) break;
        }
        prev = l;
        if (cq < 1.5) O[q] = trail;
    }
}
"#;

/// The edge passes' shader: `base` (`SOURCE`, or `camera_source`'s) with [`EDGE_EDITS`], [`MEND_SOURCE`] and
/// [`FOLLOW_HLSL`]; None if any edit is not found exactly once.
fn edges_source(base: &str) -> Option<String> {
    let mut source = base.to_owned();
    for (from, to) in EDGE_EDITS {
        if source.matches(from).count() != 1 {
            return None;
        }
        source = source.replacen(from, to, 1);
    }
    source.push_str(MEND_SOURCE);
    source.push_str(FOLLOW_HLSL);
    Some(source)
}

/// The slide recorder's decision variant of the edge passes' ahead pass (`slidecap`'s
/// `CMAC_AMD_MUDVISION_SLIDECAP_INPUTS`, a debug option; built only with it): the same pass, writing for each output
/// pixel, in place of its colour, where it read (x, y: the point less the pixel's centre, output pixels), the rules
/// that chose it (z: `slidecap::DECISION_BITS`) and the extra bits (w: `slidecap::DECISION_EXTRA`). Each found exactly
/// once in [`edges_source`]'s text (with or without the camera); the plain edge passes never see them.
const DECISION_EDITS: [(&str, &str); 14] = [
    ("                            mv_bmost = 0;\n", "                            mv_bmost = 0;\n                            mv_dbg |= 256u;\n                            mv_dbx |= 16u;\n"),
    ("    if (hud > 0.999) { O[id] = float4(c0, 1.0); return; }\n", "    if (hud > 0.999) { O[id] = float4(0.0, 0.0, 0.0, 4.0); return; }\n"),
    ("    if (!found) {\n        float fd = 3.4e38;", "    uint mv_dbg = found ? 1u : 0u;\n    uint mv_dbx = 0u;\n    if (!found) {\n        float fd = 3.4e38;"),
    ("    if (!found) bp = saturate(x - s * own.xy);\n", "    if (found && mv_dbg == 0u) mv_dbg = 2u;\n    if (!found) mv_dbg = 4u;\n    if (!found) bp = saturate(x - s * own.xy);\n"),
    ("            mv_em = true;\n            bp = x;\n", "            mv_em = true;\n            bp = x;\n            mv_dbg |= 8u;\n"),
    ("                    mv_rg = true;\n", "                    mv_rg = true;\n                    mv_dbg |= 16u;\n"),
    ("        bp = pick;\n", "        if (any(pick != bp)) mv_dbg |= 32u;\n        bp = pick;\n"),
    ("                if (mv_ok) { bp = q; mv_got = true; break; }\n", "                if (mv_ok) { bp = q; mv_got = true; mv_dbg |= 64u; break; }\n"),
    ("            if (mv_gr && !mv_got && mv_xg) { bp = x; mv_xs = (mv_bits & 32768u) != 0u; }\n", "            if (mv_gr && !mv_got && mv_xg) { bp = x; mv_xs = (mv_bits & 32768u) != 0u; mv_dbg |= 128u; }\n"),
    (
        "                        bp = all(mq >= 0.0) && all(mq <= 1.0) && mv_backlike(mq, mv_bv, mv_bnb, mv_boff, rs) ? mq : q;\n",
        "                        bool mv_mir = all(mq >= 0.0) && all(mq <= 1.0) && mv_backlike(mq, mv_bv, mv_bnb, mv_boff, rs);\n                        bp = mv_mir ? mq : q;\n                        mv_dbg |= mv_mir ? 768u : 256u;\n",
    ),
    ("                if (mv_whole_at(x)) bp = mv_q;\n", "                if (mv_whole_at(x)) { bp = mv_q; mv_dbg |= 1024u; }\n"),
    ("    if (mv_held) bp = x;\n", "    if (mv_held) { bp = x; mv_dbx |= 1u; }\n"),
    (
        "mv_follow_ground_ok(at_b(bp).xy, mv_fg, rs, mv_bits)) bp = mv_fq;\n",
        "mv_follow_ground_ok(at_b(bp).xy, mv_fg, rs, mv_bits)) { bp = mv_fq; mv_dbx |= 2u; }\n",
    ),
    ("    O[id] = float4(lerp(o, c0, hud), 1.0);\n", "    O[id] = float4((bp - x) * sz.xy, float(mv_dbg), float(mv_dbx + (hud > 0.0 ? 8u : 0u)));\n"),
];

/// The decision variant's source: [`edges_source`]'s with [`DECISION_EDITS`]; None if any is not found exactly once.
fn decision_source(camera: bool) -> Option<String> {
    let base = if camera { camera_source()? } else { SOURCE.to_owned() };
    let mut source = edges_source(&base)?;
    for (from, to) in DECISION_EDITS {
        if source.matches(from).count() != 1 {
            return None;
        }
        source = source.replacen(from, to, 1);
    }
    Some(source)
}

/// The decision variant (its tiles and ahead passes only; their root signature is the edge passes' text), without and
/// with the camera, and the texture it writes (the output's size).
struct Decision {
    passes: Passes,
    tex: Option<(ID3D12Resource, [u32; 2])>,
}

// SAFETY: D3D12 objects are free-threaded; used under its slot's lock.
unsafe impl Send for Decision {}

static DECISION_PASSES: Mutex<Option<Result<Decision, ()>>> = Mutex::new(None);
static DECISION_CAMERA_PASSES: Mutex<Option<Result<Decision, ()>>> = Mutex::new(None);

/// The decision's format: (x, y, rule bits, extra bits) in half floats (the bits are below 2048: exact).
const DECISION_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;

fn build_decision(device: &ID3D12Device, camera: bool) -> Result<Decision, ()> {
    let source = decision_source(camera).ok_or_else(|| tracing::warn!("mud-vision: the decision pass's source did not form; no decisions dumped"))?;
    let passes = Passes::of_with(device, &source, 6).map_err(|e| tracing::warn!(error = %e, "mud-vision: the decision pass did not build; no decisions dumped"))?;
    Ok(Decision { passes, tex: None })
}

/// The decision variant run on `list` with the edge ahead pass's own inputs (`srvs`, `mask`; each in a shader's read)
/// and constants, into its texture (left in the unordered-access state). Sets its own descriptor heap (the caller sets
/// its own after). None: not built (only the warm-up builds it), or no texture.
#[allow(clippy::too_many_arguments)]
fn decision_dispatch(
    list: &ID3D12GraphicsCommandList,
    camera: bool,
    srvs: [Option<(&ID3D12Resource, DXGI_FORMAT)>; 5],
    mask: Option<&ID3D12Resource>,
    frame: [u32; 2],
    prm: [f32; 4],
    ext: [f32; 4],
    words: Option<&[f32; CAMERA_WORDS as usize]>,
) -> Option<ID3D12Resource> {
    let slot = if camera { &DECISION_CAMERA_PASSES } else { &DECISION_PASSES };
    let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Ok(d)) = slot.as_mut() else { return None };
    if d.tex.as_ref().is_none_or(|(_, s)| *s != frame) {
        let t = d.passes.float_tex(frame, DECISION_FORMAT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)?;
        d.tex = Some((t, frame));
    }
    let tex = d.tex.as_ref()?.0.clone();
    let p = &mut d.passes;
    // SAFETY: an open list; the decision pass's own heap.
    unsafe { list.SetDescriptorHeaps(&[Some(p.heap.clone())]) };
    let table = p.table6(srvs, mask, (&tex, DECISION_FORMAT));
    p.dispatch_with(list, &p.ahead.clone(), table, frame, prm, ext, words);
    Some(tex)
}

impl Passes {
    /// The edge passes of `source` ([`edges_source`]'s): the gap passes and the mending pass.
    fn of_edges(device: &ID3D12Device, source: &str) -> windows::core::Result<Passes> {
        let mut p = Self::of_with(device, source, 6)?;
        let pipe = |entry: windows::core::PCSTR| -> windows::core::Result<ID3D12PipelineState> {
            let code = crate::host::compile(source, entry, s!("cs_5_1"))?;
            // SAFETY: a plain creation with the passes' own root signature (the same text's).
            unsafe {
                device.CreateComputePipelineState::<ID3D12PipelineState>(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&p.root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })
            }
        };
        let mend = pipe(s!("mend"))?;
        let follow = [pipe(s!("follow_lum"))?, pipe(s!("follow_tiles"))?, pipe(s!("follow_grow"))?, pipe(s!("follow_field"))?, pipe(s!("follow_spread"))?, pipe(s!("follow_fill"))?, pipe(s!("follow_plane"))?];
        p.mend = Some(mend);
        p.follow = Some(follow);
        Ok(p)
    }

    /// A texture of ours of `size` and `format`, open to unordered access, made in `state`.
    fn float_tex(&self, size: [u32; 2], format: DXGI_FORMAT, state: D3D12_RESOURCE_STATES) -> Option<ID3D12Resource> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: a plain creation of a texture of ours.
        unsafe {
            self.device
                .CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)
                .ok()?;
        }
        made
    }

    /// The mended stash's texture for a stash texture of `size` (half floats, in the unordered-access state
    /// between passes), for the stash numbered `game` (one a frame, rising). One of another size is retired, not let
    /// go at once: a list sent before may still use it.
    fn mend_for(&mut self, size: [u32; 2], game: u64) -> Option<ID3D12Resource> {
        self.mend_retired.retain(|&(_, at)| still_kept(at, game));
        if let Some((t, s)) = &self.mend_tex
            && *s == size
        {
            return Some(t.clone());
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: a plain creation of a texture of ours.
        unsafe {
            self.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    None,
                    &mut made,
                )
                .ok()?;
        }
        let made = made?;
        if let Some((old, _)) = self.mend_tex.replace((made.clone(), size)) {
            self.mend_retired.push((old, game));
        }
        Some(made)
    }
}

/// The edge passes, without and with the camera: apart from [`PASSES`] and [`CAMERA_PASSES`].
static EDGE_PASSES: Mutex<Option<Result<Passes, ()>>> = Mutex::new(None);
static EDGE_CAMERA_PASSES: Mutex<Option<Result<Passes, ()>>> = Mutex::new(None);

/// Builds the edge passes (with the camera: from the camera source) on `device`.
fn build_edges(device: &ID3D12Device, camera: bool) -> Result<Passes, ()> {
    let base = if camera {
        camera_source().ok_or_else(|| tracing::warn!("mud-vision: the camera gap pass's source did not form; slide 1 not made"))?
    } else {
        SOURCE.to_owned()
    };
    let source = edges_source(&base).ok_or_else(|| tracing::warn!("mud-vision: the edge passes' source did not form; slide 1 not made"))?;
    Passes::of_edges(device, &source).map_err(|e| tracing::warn!(error = %e, "mud-vision: the edge passes did not build; slide 1 not made"))
}

/// Builds [`Follow`] on `device`: its own edge passes (without the camera).
fn build_follow(device: &ID3D12Device) -> Result<Follow, ()> {
    let passes = build_edges(device, false)?;
    Ok(Follow {
        passes,
        tex: None,
        retired: Vec::new(),
        pending: None,
        sent: None,
        undo: None,
        #[cfg(test)]
        stamps: None,
    })
}

impl Follow {
    /// Frame `n`'s follow field ([`FOLLOW_HLSL`]), made on `list` once per frame (the first slide of `n`
    /// whose list is sent; its later slides read the same), from the stash (`stash` its texture, `used` its used
    /// part, `depth` its form as the edge passes' ext.y and ext.z) and the HUD-less picture (already in a shader's
    /// read). Left in a shader's read; the list's descriptor heap is set to ours. The last frame's light counts
    /// only when frame n - 1's field at the same used part was sent. None: no textures.
    fn field(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        stash: &ID3D12Resource,
        used: [u32; 2],
        depth: [f32; 2],
        hudless: (&ID3D12Resource, DXGI_FORMAT),
        n: u64,
        back: Option<&ID3D12Resource>,
    ) -> Option<ID3D12Resource> {
        const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        const UAV: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        const F16X4: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
        const F32X4: DXGI_FORMAT = DXGI_FORMAT_R32G32B32A32_FLOAT;
        let [lum, tiles, grow, field, spread, fill, plane] = self.passes.follow.clone()?;
        // SAFETY: a live resource's description.
        let sd = unsafe { stash.GetDesc() };
        let size = [sd.Width as u32, sd.Height];
        self.retired.retain(|&(_, at)| still_kept(at, n));
        if self.tex.as_ref().is_none_or(|t| t.size != size) {
            let p = &self.passes;
            let light = [p.float_tex(size, LIGHT_FORMAT, READ)?, p.float_tex(size, LIGHT_FORMAT, READ)?];
            let grid = size.map(|s| s.div_ceil(FOLLOW_TILE));
            // (The grown bounds' one row more holds SHADOWGROUND's plane.)
            let (tiles, across, grown) = (p.float_tex(grid, F32X4, READ)?, p.float_tex(grid, F32X4, READ)?, p.float_tex([grid[0], grid[1] + 1], F32X4, READ)?);
            let field = [p.float_tex(size, FIELD_FORMAT, READ)?, p.float_tex(size, FIELD_FORMAT, READ)?];
            let raw = p.float_tex(size, FIELD_FORMAT, READ)?;
            if let Some(old) = self.tex.replace(FollowTex { size, light, tiles, across, grown, field, raw }) {
                self.retired.push((old, n));
            }
            (self.pending, self.sent, self.undo) = (None, None, None);
        }
        let key = (n, used);
        let slot = (n % 2) as usize;
        let t = self.tex.as_ref()?;
        if self.sent == Some(key) || self.pending == Some(key) {
            // SAFETY: an open list; our heap (the caller sets its own after).
            unsafe { list.SetDescriptorHeaps(&[Some(self.passes.heap.clone())]) };
            return Some(t.field[slot].clone());
        }
        let had_last = n.checked_sub(1).is_some_and(|l| self.sent == Some((l, used)));
        let (now, last, out) = (t.light[slot].clone(), t.light[1 - slot].clone(), t.field[slot].clone());
        let last_field = t.field[1 - slot].clone();
        let raw = t.raw.clone();
        let (tiles_tex, across, grown) = (t.tiles.clone(), t.across.clone(), t.grown.clone());
        let grid = used.map(|s| s.div_ceil(FOLLOW_TILE));
        let scale = used[1] as f32 / 1440.0;
        #[cfg(test)]
        let stamp = {
            let q = self.stamps.clone();
            move |list: &ID3D12GraphicsCommandList, i: u32| {
                if let Some(q) = &q {
                    // SAFETY: an open list; the test's own query heap of 5.
                    unsafe { list.EndQuery(q, D3D12_QUERY_TYPE_TIMESTAMP, i) }
                }
            }
        };
        #[cfg(not(test))]
        let stamp = |_: &ID3D12GraphicsCommandList, _: u32| {};
        let p = &mut self.passes;
        let tr = crate::host::transition;
        let ext = [0.0, depth[0], depth[1], 0.0];
        stamp(list, 0);
        // SAFETY: an open list; our heap; textures of ours, moved between their rest states and back.
        unsafe {
            list.SetDescriptorHeaps(&[Some(p.heap.clone())]);
            list.ResourceBarrier(&[tr(&now, READ, UAV), tr(&tiles_tex, READ, UAV), tr(&out, READ, UAV)]);
        }
        let table = p.table([None, Some(hudless), None, None, None], (&now, LIGHT_FORMAT));
        p.dispatch_with(list, &lum, table, used, [0.0, 0.0, 0.0, scale], ext, None);
        // (One 8 x 8 group a tile.)
        let table = p.table([Some((stash, F16X4)), None, None, None, None], (&tiles_tex, F32X4));
        p.dispatch_with(list, &tiles, table, grid.map(|g| g * 8), [used[0] as f32, used[1] as f32, 0.0, scale], ext, None);
        // SAFETY: as above.
        unsafe { list.ResourceBarrier(&[tr(&now, UAV, READ), tr(&tiles_tex, UAV, READ), tr(&across, READ, UAV)]) };
        stamp(list, 1);
        let table = p.table([Some((&tiles_tex, F32X4)), None, None, None, None], (&across, F32X4));
        p.dispatch_with(list, &grow, table, grid, [0.0, 0.0, 0.0, scale], ext, None);
        // SAFETY: as above.
        unsafe { list.ResourceBarrier(&[tr(&across, UAV, READ), tr(&grown, READ, UAV)]) };
        let table = p.table([Some((&across, F32X4)), None, None, None, None], (&grown, F32X4));
        p.dispatch_with(list, &grow, table, grid, [1.0, 0.0, 0.0, scale], ext, None);
        // (SHADOWGROUND: the ground's plane into the grown bounds' last row: one group.)
        let ground = shadow_ground_on();
        if ground {
            let table = p.table([Some((stash, F16X4)), None, None, None, None], (&grown, F32X4));
            p.dispatch_with(list, &plane, table, [8, 8], [used[0] as f32, used[1] as f32, 0.0, scale], ext, None);
        }
        // SAFETY: as above.
        unsafe { list.ResourceBarrier(&[tr(&grown, UAV, READ)]) };
        stamp(list, 2);
        // (SHADOWHOLD, ext.w 1: the last frame's field in T4, read only with it; at rest in a shader's read, as this one
        // will be.)
        let hold = had_last && shadow_hold_on();
        let held = hold.then_some((&last_field, FIELD_FORMAT));
        // (SHADOWFILL, SHADOWGROUND's closing: the field made into `raw`, then `follow_fill` from it into the frame's.)
        let (flow, fill_on) = shadow_flow_fill_on();
        let filled = fill_on || ground;
        let made = if filled { &raw } else { &out };
        if filled {
            // SAFETY: an open list; ours, from its rest state.
            unsafe { list.ResourceBarrier(&[tr(&raw, READ, UAV)]) };
        }
        let table = p.table6([Some((stash, F16X4)), Some((&now, LIGHT_FORMAT)), Some((&last, LIGHT_FORMAT)), Some((&grown, F32X4)), held], back, (made, FIELD_FORMAT));
        let had = if had_last { 1.0 } else { 0.0 };
        // (prm.x: STEADY's CHASE, the evidence under a still caster in its frame.)
        let chase = if crate::gdfg::mudvision::steady::flags() & crate::gdfg::mudvision::steady::flag::CHASE != 0 { 1.0 } else { 0.0 };
        // (prm.y: Mud-Vision's BACK mask in T5, its SHADE bits gate the edges' votes.)
        let gated = if back.is_some() { 1.0 } else { 0.0 };
        // (ext.w: 1 SHADOWHOLD, 2 SHADOWFLOW, 4 SHADOWFILL, 8 SHADOWGROUND.)
        let field_ext = [ext[0], ext[1], ext[2], f32::from(u8::from(hold) + 2 * u8::from(flow) + 4 * u8::from(fill_on) + 8 * u8::from(ground))];
        let bounds = Some((&grown, F32X4)).filter(|_| ground);
        p.dispatch_with(list, &field, table, used, [chase, gated, had, scale], field_ext, None);
        if filled {
            // SAFETY: an open list; the raw field written, then read.
            unsafe { list.ResourceBarrier(&[tr(&raw, UAV, READ)]) };
            let table = p.table([Some((stash, F16X4)), Some((&now, LIGHT_FORMAT)), None, bounds, Some((&raw, FIELD_FORMAT))], (&out, FIELD_FORMAT));
            p.dispatch_with(list, &fill, table, used, [0.0, 0.0, 0.0, scale], field_ext, None);
        }
        // SAFETY: an open list; the field written before the spread reads and writes it in place.
        unsafe { list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() }]) };
        stamp(list, 3);
        let table = p.table([Some((stash, F16X4)).filter(|_| ground), Some((&now, LIGHT_FORMAT)), None, bounds, None], (&out, FIELD_FORMAT));
        p.dispatch_with(list, &spread, table, used, [0.0, 0.0, 0.0, scale], field_ext, None);
        // SAFETY: as above.
        unsafe { list.ResourceBarrier(&[tr(&out, UAV, READ)]) };
        stamp(list, 4);
        self.pending = Some(key);
        self.undo = None;
        FOLLOW_FIELDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(out)
    }
}

/// The slide recorder's look at frame `n`'s follow textures (`CMAC_AMD_MUDVISION_SLIDECAP_INPUTS`): the raw field
/// (SHADOWFILL's input), this frame's light and the last frame's, each at rest in a shader's read; None unless `n`'s
/// field is the one made or sent.
pub(crate) fn mudvision_follow_parts(n: u64) -> Option<[ID3D12Resource; 3]> {
    let slot = FOLLOW.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Ok(f)) = slot.as_ref() else { return None };
    let ours = |k: Option<FollowKey>| k.is_some_and(|(m, _)| m == n);
    if !ours(f.pending) && !ours(f.sent) {
        return None;
    }
    let t = f.tex.as_ref()?;
    let slot = (n % 2) as usize;
    Some([t.raw.clone(), t.light[slot].clone(), t.light[1 - slot].clone()])
}

/// After a slide was recorded (`present::record_slide`, both paths): `made` true, the follow field it made (if
/// any) is taken as sent; false (its list is not sent), it is forgotten, and made again by the next slide.
pub(crate) fn mudvision_follow_settle(made: bool) {
    let mut slot = FOLLOW.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(Ok(f)) = slot.as_mut() {
        (f.pending, f.sent, f.undo) = follow_settled(f.pending, f.sent, made);
    }
}

/// The list of the slide just settled was not sent after all (`queue::run_slide`'s failure after recording): the
/// follow field it made is not taken as sent.
pub(crate) fn mudvision_follow_unsent() {
    let mut slot = FOLLOW.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(Ok(f)) = slot.as_mut()
        && let Some(before) = f.undo.take()
    {
        f.sent = before;
    }
}

/// Mud-Vision's warm-up of the edge passes (`mudvision_warm_all` calls it when the edges are on).
fn edges_warm(device: &ID3D12Device, camera: bool) -> bool {
    let slot = if camera { &EDGE_CAMERA_PASSES } else { &EDGE_PASSES };
    fill_outside(slot, || build_edges(device, camera))
}

/// The ahead pass's ext.w bit for Mud-Vision's BACK mask in T5 (`EDGE_EDITS`' `mv_bits & 512u`), above every bit
/// [`edge_ahead_bits`] sends (tested: `the_back_bit_matches_the_shader`).
const EDGE_BACK_BIT: u32 = 512;

/// The ahead pass's bits (ext.w; [`EDGE_EDITS`]): 1 reveal, 2 the shadows' step (a follow field in T4), 4 sharp,
/// 8 chase (`CMAC_AMD_MUDVISION_STEADY`'s parts; chase only with reveal), and `rules`, the gap-ahead rules' bits
/// (`mudvision::gapahead::ahead_bits`: 16 class, 32 reactive, 64 thin, 128 thin's point read), with 256 when any is on and the
/// mending pass dilates the stash once more (`edges.dilate`: the rules' rim is 2 texels then); 1024 ground
/// ([`EDGE_GROUND_BIT`]; ground only with chase), 2048 edge motion ([`EDGE_MOTION_BIT`], `CMAC_AMD_MUDVISION_EDGEMOTION`),
/// 4096 backfill ([`EDGE_BACKFILL_BIT`], `CMAC_AMD_MUDVISION_BACKFILL`), 8192 ring ([`EDGE_RING_BIT`],
/// `CMAC_AMD_MUDVISION_RINGBACK`; 256 with it too where the mending pass dilates: its rim is 2 texels then).
/// (512, BACK's mask in T5, is added by `record_edges`: [`EDGE_BACK_BIT`].)
#[allow(clippy::too_many_arguments)]
fn edge_ahead_bits(
    edges: crate::gdfg::mudvision::switches::Edges,
    follow: bool,
    sharp: bool,
    chase: bool,
    ground: bool,
    edge_motion: bool,
    backfill: bool,
    ring: bool,
    rules: u32,
) -> f32 {
    let chase = chase && edges.reveal;
    let base = u32::from(edges.reveal)
        + 2 * u32::from(follow)
        + 4 * u32::from(sharp)
        + 8 * u32::from(chase)
        + EDGE_GROUND_BIT * u32::from(ground && chase)
        + EDGE_MOTION_BIT * u32::from(edge_motion)
        + EDGE_BACKFILL_BIT * u32::from(backfill)
        + EDGE_RING_BIT * u32::from(ring);
    let rules = rules & crate::gdfg::mudvision::gapahead::bit::EVERY;
    let dilated = if (rules != 0 || ring) && edges.dilate { crate::gdfg::mudvision::gapahead::bit::DILATED } else { 0 };
    (base | rules | dilated) as f32
}

/// The ahead pass's ext.w bit for EDGEMOTION (`mudvision::steady::flag2::EDGEMOTION`): a source that does not move
/// the point's own way (GDFG's 0.35 rule) is walked off toward x.
pub(crate) const EDGE_MOTION_BIT: u32 = 2048;

/// The ahead pass's ext.w bit for BACKFILL (`CMAC_AMD_MUDVISION_BACKFILL`): a revealed point whose background source
/// lies on what does not move as the background takes the background past the occluder's edge, mirrored (GDFG's
/// BACKFILL and same_motion).
pub(crate) const EDGE_BACKFILL_BIT: u32 = 4096;

/// The ahead pass's ext.w bit for RINGBACK (`CMAC_AMD_MUDVISION_RINGBACK`): a point no surface lands on whose own texel
/// is the ring the stash's dilations gave a mover, N's colour there the background's, takes the background's own motion.
pub(crate) const EDGE_RING_BIT: u32 = 8192;

#[cfg(test)]
thread_local! {
    /// The card tests' BACKFILL, SHADOWHOLD and RINGBACK on this thread, in place of the switches' (which a test run
    /// reads with the master off): None, as the switches say.
    pub(crate) static TEST_EXTRA: std::cell::Cell<Option<[bool; 5]>> = const { std::cell::Cell::new(None) };
}

/// The ahead pass's BACKFILL and RINGBACK (`CMAC_AMD_MUDVISION_BACKFILL`, `CMAC_AMD_MUDVISION_RINGBACK`).
/// The ahead pass's ext.w bit for UNDERPART (`CMAC_AMD_MUDVISION_UNDERPART`, with STEADY's GROUND): x itself behind a low
/// part that does not move the background's way (farther at all, not 5 %), and no shadow step on it.
pub(crate) const EDGE_UNDER_BIT: u32 = 32768;

#[cfg(test)]
thread_local! {
    /// The card tests' UNDERPART on this thread, in place of the switch's: None, as the switch says.
    pub(crate) static TEST_UNDER: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// The ahead pass's UNDERPART (`CMAC_AMD_MUDVISION_UNDERPART`).
fn edge_under_on() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_UNDER.with(std::cell::Cell::get) {
        return on;
    }
    crate::gdfg::mudvision::switches::config().under_part
}

/// The ahead pass's ext.w bit for BUMPER (`CMAC_AMD_MUDVISION_BUMPER`, with BACKFILL and the follow field): the road a
/// chase camera's own car uncovers is read beside the car, with no walk, mirror or shadow step.
pub(crate) const EDGE_BUMPER_BIT: u32 = 65536;

#[cfg(test)]
thread_local! {
    /// The card tests' BUMPER on this thread, in place of the switch's: None, as the switch says.
    pub(crate) static TEST_BUMPER: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// The ahead pass's BUMPER (`CMAC_AMD_MUDVISION_BUMPER`).
fn edge_bumper_on() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_BUMPER.with(std::cell::Cell::get) {
        return on;
    }
    crate::gdfg::mudvision::switches::config().bumper
}

fn edge_extra_parts() -> (bool, bool) {
    #[cfg(test)]
    if let Some([backfill, _, ring, _, _]) = TEST_EXTRA.with(std::cell::Cell::get) {
        return (backfill, ring);
    }
    let cfg = crate::gdfg::mudvision::switches::config();
    (cfg.backfill, cfg.ring_back)
}

/// The follow field's hold (`CMAC_AMD_MUDVISION_SHADOWHOLD`).
fn shadow_hold_on() -> bool {
    #[cfg(test)]
    if let Some([_, hold, _, _, _]) = TEST_EXTRA.with(std::cell::Cell::get) {
        return hold;
    }
    crate::gdfg::mudvision::switches::config().shadow_hold
}

/// The follow field's SHADOWFLOW and SHADOWFILL (`CMAC_AMD_MUDVISION_SHADOWFLOW`, `CMAC_AMD_MUDVISION_SHADOWFILL`).
fn shadow_flow_fill_on() -> (bool, bool) {
    #[cfg(test)]
    if let Some([_, _, _, flow, fill]) = TEST_EXTRA.with(std::cell::Cell::get) {
        return (flow, fill);
    }
    let cfg = crate::gdfg::mudvision::switches::config();
    (cfg.shadow_flow, cfg.shadow_fill)
}

#[cfg(test)]
thread_local! {
    /// The card tests' SHADOWGROUND on this thread, in place of the switch's: None, as the switch says.
    pub(crate) static TEST_SHADOW_GROUND: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// The follow field's SHADOWGROUND (`CMAC_AMD_MUDVISION_SHADOWGROUND`).
fn shadow_ground_on() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_SHADOW_GROUND.with(std::cell::Cell::get) {
        return on;
    }
    crate::gdfg::mudvision::switches::config().shadow_ground
}

/// The ahead pass's ext.w bit for SHADOWFLOW (`CMAC_AMD_MUDVISION_SHADOWFLOW`): the shadows' step lands on what is no
/// mover against the ground's motion (a flow), not only on the ground's one motion.
pub(crate) const EDGE_FLOW_BIT: u32 = 16384;

/// The ahead pass's ext.w bit for STEADY's GROUND (`mudvision::steady::flag::GROUND`): the CHASE walk takes only a
/// texel moving the background's way, over the whole band.
pub(crate) const EDGE_GROUND_BIT: u32 = 1024;

/// The mending pass's bits (prm.w; [`MEND_SOURCE`]): 1 holes, 2 dilate, 4 chase (only with dilate); 0: no mending
/// pass.
fn edge_mend_bits(edges: crate::gdfg::mudvision::switches::Edges, chase: bool) -> f32 {
    f32::from(u8::from(edges.holes) + 2 * u8::from(edges.dilate) + 4 * u8::from(chase && edges.dilate))
}

/// Mud-Vision's slide 1 with the edge parts `edges` (at least one on): [`record_with_camera`]'s gap frame of
/// `r` (with `camera`, the camera's share of the motion from it) by the edge passes, the stash mended first when
/// `edges.holes` or `edges.dilate`. With `follow` (frame N's id; `CMAC_AMD_MUDVISION_SHADOW_FOLLOW`) and no UI
/// layer, N's follow field ([`FOLLOW_HLSL`], made once per frame) moves shadows with their caster. False: not
/// made, as [`record`].
/// With `back` (frame N's id; `CMAC_AMD_MUDVISION_BACK`), N's backward mask (`mudvision::back`, made once per
/// frame) holds what N-1 against N calls screen-fixed, and gates the follow field's votes.
pub(crate) fn record_edges(
    r: &Request,
    camera: Option<&CameraOverride>,
    edges: crate::gdfg::mudvision::switches::Edges,
    follow: Option<u64>,
    back: Option<u64>,
) -> bool {
    let slot = if camera.is_some() { &EDGE_CAMERA_PASSES } else { &EDGE_PASSES };
    let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        let made = crate::host::host().ok_or(()).and_then(|h| build_edges(&h.device, camera.is_some()));
        *slot = Some(made);
    }
    let Some(Ok(p)) = slot.as_mut() else {
        return false;
    };
    // SAFETY: live resources' descriptions.
    let (fd, hd, od) = unsafe { (r.frame.0.GetDesc(), r.hudless.0.GetDesc(), r.out.0.GetDesc()) };
    let frame = [fd.Width as u32, fd.Height];
    if frame.contains(&0)
        || [hd.Width as u32, hd.Height] != frame
        || [od.Width as u32, od.Height] != frame
        || od.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 == 0
        || !p.can_store(readable(od.Format))
    {
        return false;
    }
    let Some(tiles) = p.tiles_for(frame) else { return false };
    let ahead = r.ahead.clamp(0.0, MOST_AHEAD);
    let list = r.list;
    const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    const UAV: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    const F16X4: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
    let tr = crate::host::transition;
    let words = camera.map(CameraOverride::words);
    let sharp = crate::gdfg::mudvision::steady::flags() & crate::gdfg::mudvision::steady::flag::SHARP != 0;
    let chase = crate::gdfg::mudvision::steady::flags() & crate::gdfg::mudvision::steady::flag::CHASE != 0;
    let ground = crate::gdfg::mudvision::steady::flags() & crate::gdfg::mudvision::steady::flag::GROUND != 0;
    let mend_bits = edge_mend_bits(edges, chase);
    let rules = crate::gdfg::mudvision::gapahead::ahead_bits(crate::gdfg::mudvision::gapahead::flags(), crate::gdfg::mudvision::steady::flags());
    super::with_stash(list, r.game, |stash| {
        let near = if stash.near_larger || stash.log_depth { 1.0 } else { 0.0 };
        let depth = [if stash.log_depth { 1.0 } else { 0.0 }, if stash.near_larger { 1.0 } else { 0.0 }];
        // SAFETY: a live resource's description.
        let sd = unsafe { stash.tex.GetDesc() };
        let stash_size = [sd.Width as u32, sd.Height];
        let used = [
            ((stash.share[0] * stash_size[0] as f32).round() as u32).clamp(1, stash_size[0]),
            ((stash.share[1] * stash_size[1] as f32).round() as u32).clamp(1, stash_size[1]),
        ];
        let mended = if mend_bits > 0.0 { p.mend_for(stash_size, r.game).zip(p.mend.clone()) } else { None };
        if mend_bits > 0.0 && mended.is_none() {
            return false;
        }
        // (Shadows: N's follow field, one per frame for both paths, in T4 where the UI layer would be: none here.
        // Made first: it sets its own heap, ours is set after.)
        // (Mud-Vision's BACK: N's backward mask, one per frame for both paths, made before the follow field reads it;
        // it sets its own heap too.)
        let mask = back.and_then(|n| crate::gdfg::mudvision::back::mask_for(list, stash, r.hudless, n));
        let field = match follow {
            Some(n) if r.ui.is_none() => mudvision_follow_field(list, stash, r.hudless, n, mask.as_ref()),
            _ => None,
        };
        let moved: Vec<(&ID3D12Resource, D3D12_RESOURCE_STATES)> =
            [Some(r.frame), Some(r.hudless), r.ui].into_iter().flatten().filter(|(_, state)| state.0 & READ.0 != READ.0).collect();
        // SAFETY: an open list; our heap; the inputs moved to a shader's read and put back; ours.
        unsafe {
            list.SetDescriptorHeaps(&[Some(p.heap.clone())]);
            let mut before: Vec<_> = moved.iter().map(|(t, s)| tr(t, *s, READ)).collect();
            if r.out.1 != UAV {
                before.push(tr(r.out.0, r.out.1, UAV));
            }
            list.ResourceBarrier(&before);
        }
        let raw_in = Some((&stash.tex, F16X4));
        let stash_in = if let Some((m, mend)) = &mended {
            let table = p.table([raw_in, None, None, None, None], (m, F16X4));
            p.dispatch_with(list, mend, table, used, [stash.share[0], stash.share[1], near, mend_bits], [0.0, depth[0], depth[1], 0.0], words.as_ref());
            // SAFETY: an open list; the mended stash of ours, written then read.
            unsafe { list.ResourceBarrier(&[tr(m, UAV, READ)]) };
            Some((m, F16X4))
        } else {
            raw_in
        };
        // (ext.w bit 512 (EDGE_BACK_BIT): BACK's mask in T5; the gap-ahead rules hold 16 to 256, GROUND 1024, EDGEMOTION
        // 2048.)
        let edge_motion = crate::gdfg::mudvision::steady::flags2() & crate::gdfg::mudvision::steady::flag2::EDGEMOTION != 0;
        let (backfill, ring) = edge_extra_parts();
        let flow = field.is_some() && shadow_flow_fill_on().0;
        let bits = edge_ahead_bits(edges, field.is_some(), sharp, chase, ground, edge_motion, backfill, ring, rules)
            + if mask.is_some() { EDGE_BACK_BIT as f32 } else { 0.0 }
            + if flow { EDGE_FLOW_BIT as f32 } else { 0.0 }
            + if ground && chase && edge_under_on() { EDGE_UNDER_BIT as f32 } else { 0.0 }
            + if backfill && field.is_some() && edge_bumper_on() { EDGE_BUMPER_BIT as f32 } else { 0.0 };
        let table = p.table([stash_in, None, None, None, None], (&tiles, DXGI_FORMAT_R32G32B32A32_FLOAT));
        p.dispatch_with(list, &p.tiles.clone(), table, tile_grid(frame), [stash.share[0], stash.share[1], near, 0.0], [0.0, depth[0], depth[1], 0.0], words.as_ref());
        // SAFETY: an open list; the tiles of ours, written then read.
        unsafe { list.ResourceBarrier(&[tr(&tiles, UAV, READ)]) };
        let ui = r.ui.map(|(u, _)| {
            // SAFETY: a live resource's description.
            (u, unsafe { u.GetDesc() }.Format)
        });
        let table = p.table6(
            [
                stash_in,
                Some((&tiles, DXGI_FORMAT_R32G32B32A32_FLOAT)),
                Some((r.hudless.0, hd.Format)),
                Some((r.frame.0, fd.Format)),
                ui.or(field.as_ref().map(|f| (f, FIELD_FORMAT))),
            ],
            mask.as_ref(),
            (r.out.0, od.Format),
        );
        p.dispatch_with(
            list,
            &p.ahead.clone(),
            table,
            frame,
            [stash.share[0], stash.share[1], near, ahead],
            [if ui.is_some() { 1.0 } else { 0.0 }, depth[0], depth[1], bits],
            words.as_ref(),
        );
        // (The slide recorder's debug option: this slide's inputs and its per-pixel decision copied out. Off: one
        // atomic load.)
        if crate::gdfg::mudvision::slidecap::inputs_wanted() {
            let ahead_ext = [if ui.is_some() { 1.0 } else { 0.0 }, depth[0], depth[1], bits];
            let srvs = [
                stash_in,
                Some((&tiles, DXGI_FORMAT_R32G32B32A32_FLOAT)),
                Some((r.hudless.0, hd.Format)),
                Some((r.frame.0, fd.Format)),
                ui.or(field.as_ref().map(|f| (f, FIELD_FORMAT))),
            ];
            let decision = decision_dispatch(list, camera.is_some(), srvs, mask.as_ref(), frame, [stash.share[0], stash.share[1], near, ahead], ahead_ext, words.as_ref());
            // SAFETY: an open list; the edge passes' heap back for what follows.
            unsafe { list.SetDescriptorHeaps(&[Some(p.heap.clone())]) };
            let state_of = |t: &(&ID3D12Resource, D3D12_RESOURCE_STATES)| if t.1.0 & READ.0 != READ.0 { READ } else { t.1 };
            let meta = format!(
                "s={ahead}\ngame={}\nshare={} {}\nstash texture={}x{}\nused={}x{}\nframe={}x{}\nnear={near}\nlog_depth={}\nnear_larger={}\nbits={bits}\nmend_bits={mend_bits}\ncamera={}\nfollow={}\nback={}\nui={}\nhudless is frame={}\nhudless format={}\nframe format={}\nout format={}\nsteady={}\nsteady2={}\n",
                r.game,
                stash.share[0],
                stash.share[1],
                stash_size[0],
                stash_size[1],
                used[0],
                used[1],
                frame[0],
                frame[1],
                u8::from(stash.log_depth),
                u8::from(stash.near_larger),
                words.as_ref().map_or_else(|| "none".to_owned(), |w| w.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(" ")),
                follow.map_or(-1, |n| n as i64),
                back.map_or(-1, |n| n as i64),
                u8::from(ui.is_some()),
                u8::from(r.hudless.0 == r.frame.0),
                hd.Format.0,
                fd.Format.0,
                od.Format.0,
                crate::gdfg::mudvision::steady::flags(),
                crate::gdfg::mudvision::steady::flags2(),
            );
            let follow_parts = follow.filter(|_| field.is_some()).and_then(mudvision_follow_parts);
            use crate::gdfg::mudvision::slidecap::Part;
            let mut parts = vec![Part { name: "stash", res: &stash.tex, state: READ, used: Some(used) }];
            if let Some((m, _)) = &mended {
                parts.push(Part { name: "mended", res: m, state: READ, used: Some(used) });
            }
            parts.push(Part { name: "tiles", res: &tiles, state: READ, used: None });
            if let Some(f) = &field {
                parts.push(Part { name: "field", res: f, state: READ, used: Some(used) });
            }
            if let Some([raw, now, last]) = &follow_parts {
                parts.push(Part { name: "field-raw", res: raw, state: READ, used: Some(used) });
                parts.push(Part { name: "light-now", res: now, state: READ, used: Some(used) });
                parts.push(Part { name: "light-last", res: last, state: READ, used: Some(used) });
            }
            if let Some(m) = &mask {
                parts.push(Part { name: "mask", res: m, state: READ, used: Some(used) });
            }
            if let Some(d) = &decision {
                parts.push(Part { name: "decision", res: d, state: UAV, used: None });
            }
            parts.push(Part { name: "slide", res: r.out.0, state: UAV, used: None });
            parts.push(Part { name: "hudless", res: r.hudless.0, state: state_of(&r.hudless), used: None });
            if r.hudless.0 != r.frame.0 {
                parts.push(Part { name: "frame", res: r.frame.0, state: state_of(&r.frame), used: None });
            }
            crate::gdfg::mudvision::slidecap::inputs_record(&p.device, list, "B", &meta, &parts);
        }
        // SAFETY: as above; everything back to its state between uses.
        unsafe {
            let mut after: Vec<_> = moved.iter().map(|(t, s)| tr(t, READ, *s)).collect();
            if r.out.1 != UAV {
                after.push(tr(r.out.0, UAV, r.out.1));
            }
            after.push(tr(&tiles, READ, UAV));
            if let Some((m, _)) = &mended {
                after.push(tr(m, READ, UAV));
            }
            list.ResourceBarrier(&after);
        }
        if field.is_some() {
            FOLLOW_GAP_SLIDES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if mask.is_some() {
            crate::gdfg::mudvision::back::count_slide(false);
        }
        crate::gdfg::mudvision::gapahead::count_slide(rules);
        true
    })
    .unwrap_or(false)
}

/// Mud-Vision's follow field of frame `n` ([`Follow::field`]), the one both slide paths read: from N's stash
/// (readable: inside `with_stash`) and its HUD-less picture in `state` (moved to a shader's read and back). Sets
/// [`FOLLOW`]'s descriptor heap on `list` (the caller's pass sets its own after). None: not warmed (never built
/// here, on the present path), or no textures: the slide is made without the shadows' step. `back`: N's BACK mask
/// (`mudvision::back`, in a shader's read), whose change detector gates the edges' votes; None: as before.
pub(crate) fn mudvision_follow_field(
    list: &ID3D12GraphicsCommandList,
    stash: &super::StashRead,
    hudless: (&ID3D12Resource, D3D12_RESOURCE_STATES),
    n: u64,
    back: Option<&ID3D12Resource>,
) -> Option<ID3D12Resource> {
    const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let mut slot = FOLLOW.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Ok(f)) = slot.as_mut() else { return None };
    // SAFETY: live resources' descriptions.
    let (sd, hd) = unsafe { (stash.tex.GetDesc(), hudless.0.GetDesc()) };
    let used = [
        ((stash.share[0] * sd.Width as f32).round() as u32).clamp(1, sd.Width as u32),
        ((stash.share[1] * sd.Height as f32).round() as u32).clamp(1, sd.Height),
    ];
    let depth = [if stash.log_depth { 1.0 } else { 0.0 }, if stash.near_larger { 1.0 } else { 0.0 }];
    let moved = hudless.1.0 & READ.0 != READ.0;
    let tr = crate::host::transition;
    if moved {
        // SAFETY: an open list; the picture moved to a shader's read and back.
        unsafe { list.ResourceBarrier(&[tr(hudless.0, hudless.1, READ)]) };
    }
    let field = f.field(list, &stash.tex, used, depth, (hudless.0, hd.Format), n, back);
    if moved {
        // SAFETY: as above.
        unsafe { list.ResourceBarrier(&[tr(hudless.0, READ, hudless.1)]) };
    }
    field
}

/// The edge passes on the card for their CPU twin (`mudvision::edges::twin`): a made scene's pictures and raw motion
/// through [`record_edges`], the slide and N's stash read back, so a twin test runs both on the same inputs.
#[cfg(test)]
pub(crate) mod card {
    use super::*;
    use crate::gdfg::mudvision::edges::twin::Img;
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    use windows::core::Interface;

    /// The card harnesses one at a time: the stashes are few and shared, and tests run side by side.
    pub(crate) static CARD_ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// What the card made: the last slide (one channel in .0, as the twin's pictures), N's stash as the edge passes read
    /// it (its used part; the depth as nearness, the twin's form), and the pictures as the card was given them (8 bits).
    pub(crate) struct Run {
        pub out: Img,
        pub stash: Img,
        pub pics: Vec<Img>,
    }

    /// What the edge parts are on the card in [`slide`]: every `Edges` part, STEADY's `steady` flags, and
    /// [`TEST_EXTRA`]'s `extra` (BACKFILL, SHADOWHOLD, RINGBACK, SHADOWFLOW, SHADOWFILL); the gap-ahead rules and EDGEMOTION off (their
    /// switches read with the master off).
    pub(crate) struct Ask {
        pub steady: u32,
        pub extra: [bool; 5],
        pub follow: bool,
    }

    /// [`slide`]'s timed repeats of the last slide (3 descriptor sets each of the passes' 64).
    const TIMED: u32 = 16;
    thread_local! {
        /// Set to Some before [`slide`]: the last slide's card times (mending, tiles and ahead passes; its field is made
        /// before), milliseconds, least first.
        pub(crate) static TIMES: std::cell::RefCell<Option<Vec<f64>>> = const { std::cell::RefCell::new(None) };
    }

    fn half(h: u16) -> f32 {
        let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
        let e = i32::from((h >> 10) & 0x1f);
        let m = f32::from(h & 0x3ff);
        sign * match e {
            0 => m * 2f32.powi(-24),
            31 => f32::INFINITY,
            _ => (1.0 + m / 1024.0) * 2f32.powi(e - 15),
        }
    }

    /// `pics` (grey, 0 to 1, the output's size; oldest first) each through [`record_edges`] with every edge part (the
    /// follow field asked for each, frames `4 game + k`, with `ask.follow`), the last one's slide `ahead`; N's game
    /// motion and depth from `raw` (the render's size, the twin's form: xy the motion in shares from the last frame to
    /// this one, z the nearness, larger near) stashed once at a prepare pass (its 3 x 3 nearest). None: no card.
    pub(crate) fn slide(pics: &[&Img], raw: &Img, ahead: f32, game: u64, ask: &Ask) -> Option<Run> {
        let _one = CARD_ONE.lock().unwrap_or_else(|e| e.into_inner());
        let host = crate::host::host()?;
        let device = &host.device;
        let (w, h) = (pics[0].w as u32, pics[0].h as u32);
        let (rw, rh) = (raw.w as u32, raw.h as u32);
        let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let bytes_of = |p: &Img| -> Vec<u8> { p.px.iter().flat_map(|c| [to8(c[0]), to8(c[0]), to8(c[0]), 255]).collect() };
        let floats = |f: &dyn Fn([f32; 4]) -> Vec<f32>| -> Vec<u8> { raw.px.iter().flat_map(|&t| f(t)).flat_map(f32::to_le_bytes).collect() };
        // (The game's vector points to where the pixel was: the twin's motion negated.)
        let motion = floats(&|t| vec![-t[0], -t[1]]);
        let depth = floats(&|t| vec![t[2]]);
        // SAFETY: plain creations; the list is waited for before reading.
        unsafe {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).ok()?;
            let resource = |desc: D3D12_RESOURCE_DESC, kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES| -> Option<ID3D12Resource> {
                let mut made: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)
                    .ok()?;
                made
            };
            let tex_desc = |format: DXGI_FORMAT, size: [u32; 2], uav: bool| D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(size[0]),
                Height: size[1],
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
                ..Default::default()
            };
            let buf_desc = |bytes: u64| D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let placed = |r: &ID3D12Resource, fp: D3D12_PLACED_SUBRESOURCE_FOOTPRINT| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp },
            };
            let packed = |format: DXGI_FORMAT, size: [u32; 2], texel: u32| D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: size[0], Height: size[1], Depth: 1, RowPitch: (size[0] * texel).next_multiple_of(256) },
            };
            let at = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let mut held = Vec::new();
            // A texture of `format` filled with `bytes` (rows packed), left in `state`.
            let mut filled = |format: DXGI_FORMAT, size: [u32; 2], texel: u32, bytes: &[u8], state: D3D12_RESOURCE_STATES| -> Option<ID3D12Resource> {
                let t = resource(tex_desc(format, size, false), D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST)?;
                let fp = packed(format, size, texel);
                let pitch = fp.Footprint.RowPitch as usize;
                let row = (size[0] * texel) as usize;
                let up = resource(buf_desc((pitch * size[1] as usize) as u64), D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ)?;
                let mut data = std::ptr::null_mut();
                up.Map(0, None, Some(&mut data)).ok()?;
                for y in 0..size[1] as usize {
                    std::ptr::copy_nonoverlapping(bytes[y * row..].as_ptr(), data.cast::<u8>().add(y * pitch), row);
                }
                up.Unmap(0, None);
                list.CopyTextureRegion(&at(&t), 0, 0, 0, &placed(&up, fp), None);
                list.ResourceBarrier(&[crate::host::transition(&t, D3D12_RESOURCE_STATE_COPY_DEST, state)]);
                held.push(up);
                Some(t)
            };
            let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
            let common = D3D12_RESOURCE_STATE_COMMON;
            let mut textures = Vec::new();
            for p in pics {
                textures.push(filled(DXGI_FORMAT_R8G8B8A8_UNORM, [w, h], 4, &bytes_of(p), common)?);
            }
            let mv = filled(DXGI_FORMAT_R32G32_FLOAT, [rw, rh], 8, &motion, read)?;
            let dp = filled(DXGI_FORMAT_R32_FLOAT, [rw, rh], 4, &depth, read)?;
            let out = resource(tex_desc(DXGI_FORMAT_R8G8B8A8_UNORM, [w, h], true), D3D12_HEAP_TYPE_DEFAULT, common)?;
            let out_fp = packed(DXGI_FORMAT_R8G8B8A8_UNORM, [w, h], 4);
            let back = resource(buf_desc(u64::from(out_fp.Footprint.RowPitch * h)), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST)?;
            let stashed = super::super::stash(&super::super::GameMotion {
                list: &list,
                frame: game,
                motion: (&mv, read),
                depth: (&dp, read),
                render: [rw, rh],
                grid: [rw, rh],
                scale: [rw as f32, rh as f32],
                inverted: true,
                reactive: None,
                transparency: None,
                camera: None,
            });
            assert!(stashed, "stashed");
            crate::gdfg::mudvision::steady::TEST_FLAGS.with(|t| t.set(Some(ask.steady)));
            TEST_EXTRA.with(|t| t.set(Some(ask.extra)));
            if ask.follow {
                assert!(fill_outside(&FOLLOW, || build_follow(device)), "the follow passes build");
            }
            let mut made_all = true;
            let mut stamps = None;
            for (k, t) in textures.iter().enumerate() {
                let request = Request { list: &list, game, frame: (t, common), hudless: (t, common), ui: None, out: (&out, common), ahead };
                let made = record_edges(&request, None, crate::gdfg::mudvision::switches::Edges::ALL, ask.follow.then_some(4 * game + k as u64), None);
                // (The ahead pass's time: the last slide again and again, its field made.)
                if k + 1 == textures.len() && TIMES.with(|t| t.borrow().is_some()) {
                    let n = 2 * TIMED;
                    let mut heap: Option<ID3D12QueryHeap> = None;
                    device.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: n, NodeMask: 0 }, &mut heap).ok()?;
                    let times = resource(buf_desc(u64::from(n) * 8), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST)?;
                    for i in 0..TIMED {
                        list.EndQuery(heap.as_ref()?, D3D12_QUERY_TYPE_TIMESTAMP, 2 * i);
                        made_all &= record_edges(&request, None, crate::gdfg::mudvision::switches::Edges::ALL, ask.follow.then_some(4 * game + k as u64), None);
                        list.EndQuery(heap.as_ref()?, D3D12_QUERY_TYPE_TIMESTAMP, 2 * i + 1);
                    }
                    list.ResolveQueryData(heap.as_ref()?, D3D12_QUERY_TYPE_TIMESTAMP, 0, n, &times, 0);
                    stamps = Some((heap, times));
                }
                if ask.follow {
                    mudvision_follow_settle(made);
                }
                made_all &= made;
            }
            crate::gdfg::mudvision::steady::TEST_FLAGS.with(|t| t.set(None));
            TEST_EXTRA.with(|t| t.set(None));
            assert!(made_all, "the slides recorded");
            // (N's stash read back, as the edge passes read it.)
            let stash_back = super::super::with_stash(&list, game, |st| {
                let desc = st.tex.GetDesc();
                let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
                let mut total = 0u64;
                device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut fp), None, None, Some(&mut total));
                let buf = resource(buf_desc(total), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST)?;
                list.ResourceBarrier(&[crate::host::transition(&st.tex, read, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                list.CopyTextureRegion(&placed(&buf, fp), 0, 0, 0, &at(&st.tex), None);
                list.ResourceBarrier(&[crate::host::transition(&st.tex, D3D12_RESOURCE_STATE_COPY_SOURCE, read)]);
                Some((buf, fp, st.share, st.near_larger, st.log_depth))
            })??;
            list.ResourceBarrier(&[crate::host::transition(&out, common, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyTextureRegion(&placed(&back, out_fp), 0, 0, 0, &at(&out), None);
            list.Close().ok()?;
            queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().ok()?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            queue.Signal(&fence, 1).ok()?;
            let event = CreateEventW(None, false, false, None).ok()?;
            fence.SetEventOnCompletion(1, event).ok()?;
            WaitForSingleObject(event, INFINITE);
            let _ = windows::Win32::Foundation::CloseHandle(event);
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).ok()?;
            let pitch = out_fp.Footprint.RowPitch as usize;
            let raw_out = std::slice::from_raw_parts(data.cast::<u8>(), pitch * h as usize);
            let out_img = Img::new(w as usize, h as usize, |x, y| {
                let v = f32::from(raw_out[y * pitch + 4 * x]) / 255.0;
                [v, v, v, 1.0]
            });
            back.Unmap(0, None);
            if let Some((_, times)) = &stamps {
                let ticks = queue.GetTimestampFrequency().ok()? as f64;
                let mut data = std::ptr::null_mut();
                times.Map(0, None, Some(&mut data)).ok()?;
                let s = std::slice::from_raw_parts(data.cast::<u64>(), 2 * TIMED as usize);
                let mut ms: Vec<f64> = s.chunks(2).map(|p| (p[1] - p[0]) as f64 * 1000.0 / ticks).collect();
                times.Unmap(0, None);
                ms.sort_by(f64::total_cmp);
                TIMES.with(|t| *t.borrow_mut() = Some(ms));
            }
            let (buf, fp, share, near_larger, log_depth) = stash_back;
            let (sw, sh, spitch) = (fp.Footprint.Width as usize, fp.Footprint.Height as usize, fp.Footprint.RowPitch as usize);
            let used = [((share[0] * sw as f32).round() as usize).clamp(1, sw), ((share[1] * sh as f32).round() as usize).clamp(1, sh)];
            let mut data = std::ptr::null_mut();
            buf.Map(0, None, Some(&mut data)).ok()?;
            let raw_st = std::slice::from_raw_parts(data.cast::<u8>(), spitch * sh);
            let stash = Img::new(used[0], used[1], |x, y| {
                let at = y * spitch + x * 8;
                let c = |k: usize| half(u16::from_le_bytes([raw_st[at + 2 * k], raw_st[at + 2 * k + 1]]));
                let z = c(2);
                let n = if log_depth { z.exp2() } else if near_larger { z } else { 1.0 - z };
                [c(0), c(1), n, c(3)]
            });
            buf.Unmap(0, None);
            let pics8 = pics
                .iter()
                .map(|p| Img::new(p.w, p.h, |x, y| {
                    let v = f32::from(to8(p.px[y * p.w + x][0])) / 255.0;
                    [v, v, v, 1.0]
                }))
                .collect();
            drop((textures, mv, dp, out, held));
            Some(Run { out: out_img, stash, pics: pics8 })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    use windows::core::Interface;

    use super::card::CARD_ONE;

    /// BACK's ext.w bit added by `record_edges` is the one the ahead pass tests (`EDGE_EDITS`' `mv_bits & 512u`), and
    /// no bit `edge_ahead_bits` can send (the edge parts' 1 to 8, the gap-ahead rules' 16 to 256, GROUND's 1024 and
    /// EDGEMOTION's 2048) is it, so the sum is a plain bitwise or (and exact in a float: all under 2^24).
    #[test]
    fn the_back_bit_matches_the_shader() {
        use crate::gdfg::mudvision::gapahead::bit;
        use crate::gdfg::mudvision::switches::Edges;
        assert_eq!(EDGE_BACK_BIT, 512);
        let src = include_str!("gapframe.rs");
        assert!(src.contains(&format!("(mv_bits & {EDGE_BACK_BIT}u)")), "the ahead pass's BACK test");
        assert!(src.contains(&format!("(mv_bits & {EDGE_BACKFILL_BIT}u)")), "the ahead pass's BACKFILL test");
        assert!(src.contains(&format!("(mv_bits & {EDGE_RING_BIT}u)")), "the ahead pass's RINGBACK test");
        assert!(src.contains(&format!("(bits & {EDGE_FLOW_BIT}u)")), "the ahead pass's SHADOWFLOW test");
        assert!(EDGE_FLOW_BIT > EDGE_RING_BIT && EDGE_FLOW_BIT < 1 << 24);
        assert!(src.contains(&format!("(mv_bits & {EDGE_UNDER_BIT}u)")), "the ahead pass's UNDERPART test");
        assert!(EDGE_UNDER_BIT > EDGE_FLOW_BIT && EDGE_UNDER_BIT < 1 << 24);
        assert!(src.contains(&format!("(mv_bits & {EDGE_BUMPER_BIT}u)")), "the ahead pass's BUMPER test");
        assert!(EDGE_BUMPER_BIT > EDGE_UNDER_BIT && EDGE_BUMPER_BIT < 1 << 24);
        assert!((bit::EVERY | bit::DILATED) < EDGE_BACK_BIT, "the gap-ahead bits below BACK's");
        assert!(bit::DILATED <= 256 && bit::EVERY < bit::DILATED);
        for k in 0..8u32 {
            let edges = Edges { holes: k & 1 != 0, dilate: k & 2 != 0, reveal: k & 4 != 0 };
            for (follow, sharp, chase, ground, edge_motion) in [(false, false, false, false, false), (true, true, true, true, true)] {
                let b = edge_ahead_bits(edges, follow, sharp, chase, ground, edge_motion, edge_motion, edge_motion, u32::MAX) as u32;
                assert_eq!(b & EDGE_BACK_BIT, 0, "{b}");
                assert!(b < 1 << 24, "{b}");
                assert_eq!((b as f32 + EDGE_BACK_BIT as f32) as u32, b | EDGE_BACK_BIT);
            }
        }
    }

    /// The follow field is taken as sent only with its slide made: one not made is dropped (the next slide makes
    /// it again, and the next frame has no last light from it); a made one keeps the sent before as the undo,
    /// for a list that then fails to go.
    #[test]
    fn the_follow_field_counts_only_once_sent() {
        let (k7, k8) = ((7, [100, 50]), (8, [100, 50]));
        assert_eq!(follow_settled(Some(k8), Some(k7), true), (None, Some(k8), Some(Some(k7))));
        assert_eq!(follow_settled(Some(k8), Some(k7), false), (None, Some(k7), None));
        // (A slide that made no field of its own: nothing changes, nothing to undo.)
        assert_eq!(follow_settled(None, Some(k7), true), (None, Some(k7), None));
        assert_eq!(follow_settled(None, None, false), (None, None, None));
    }

    /// A texture let go while lists that use it may still be queued is kept 8 frames on; a slide of an earlier
    /// frame does not free it sooner.
    #[test]
    fn a_retired_texture_outlives_the_lists_sent_before() {
        assert!(still_kept(100, 100) && still_kept(100, 107) && still_kept(100, 98));
        assert!(!still_kept(100, 108));
        assert!(still_kept(u64::MAX, u64::MAX - 1));
    }

    #[test]
    fn the_tiles_cover_the_picture() {
        assert_eq!(tile_grid([3840, 2160]), [120, 68]);
        assert_eq!(tile_grid([31, 1]), [1, 1]);
        assert_eq!(readable(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB), DXGI_FORMAT_R8G8B8A8_UNORM);
        assert_eq!(readable(DXGI_FORMAT_R10G10B10A2_UNORM), DXGI_FORMAT_R10G10B10A2_UNORM);
    }

    /// On the host GPU: a bright square (x 100 to 131, y 56 to 87) moving
    /// 16 pixels right a frame over a still pattern, with the game's motion
    /// and depth stashed as at a prepare pass; a red box of the HUD (x 200
    /// to 219, y 10 to 19) in the frame and not in its HUD-less picture;
    /// with `ui`, the title's UI layer covering x 100 to 107 over the
    /// square. The gap frame half a frame ahead, as RGBA8 bytes.
    fn gap_frame(ui_layer: bool, ahead: f32, game: u64) -> Option<Vec<u8>> {
        gap_frame_by(ui_layer, ahead, game, None)
    }

    /// [`gap_frame`], by [`record_with_camera`] with `camera`.
    fn gap_frame_by(ui_layer: bool, ahead: f32, game: u64, camera: Option<CameraOverride>) -> Option<Vec<u8>> {
        gap_frame_full(ui_layer, ahead, game, camera, None, false, None)
    }

    /// [`gap_frame_by`], through [`record_edges`] with `edges` when given; with `glass`, a dark band in the
    /// square (x 104 to 127, y 64 to 71) at its depth with the still background's motion (glass drawn after the
    /// motion pass). With `shadow` (Some(follow)): the square's shadow on the background below it (x 100 to 131,
    /// y 88 to 99, a fifth of its light, the background's motion), 16 pixels further left in the last frame;
    /// `record_edges` is first run with the last frame's HUD-less picture (frame 1 before this one) and then with
    /// this one's, the follow field asked for both when `follow`.
    fn gap_frame_full(
        ui_layer: bool,
        ahead: f32,
        game: u64,
        camera: Option<CameraOverride>,
        edges: Option<crate::gdfg::mudvision::switches::Edges>,
        glass: bool,
        shadow: Option<bool>,
    ) -> Option<Vec<u8>> {
        // (One at a time: the stashes are few and shared, and tests run side by side.)
        let _one = CARD_ONE.lock().unwrap_or_else(|e| e.into_inner());
        let host = crate::host::host()?;
        let device = &host.device;
        let (w, h) = (256u32, 144u32);
        let square = |x: u32, y: u32| (100..132).contains(&x) && (56..88).contains(&y);
        let band = |x: u32, y: u32| glass && (104..128).contains(&x) && (64..72).contains(&y);
        let pattern = |x: u32, y: u32| ((x * 7 + y * 13) % 17) as u8 + 40;
        let shade = |x: u32, y: u32, left: u32| shadow.is_some() && (100 - left..132 - left).contains(&x) && (88..100).contains(&y);
        let picture_of = |hud: bool, last: bool| -> Vec<u8> {
            let mut px = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    let red = hud && (200..220).contains(&x) && (10..20).contains(&y);
                    let on_square = if last { (84..116).contains(&x) && (56..88).contains(&y) } else { square(x, y) };
                    px.extend(if red {
                        [255, 0, 0, 255]
                    } else if band(x, y) {
                        [20, 20, 20, 255]
                    } else if on_square {
                        [230, 230, 230, 255]
                    } else {
                        let v = pattern(x, y);
                        let v = if shade(x, y, if last { 16 } else { 0 }) { v / 5 } else { v };
                        [v, v, v, 255]
                    });
                }
            }
            px
        };
        let picture = |hud: bool| picture_of(hud, false);
        let floats = |f: &dyn Fn(u32, u32) -> Vec<f32>| -> Vec<u8> {
            (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).flat_map(f32::to_le_bytes).collect()
        };
        // (Where each pixel was: 16 to the left on the square, in shares of
        // the picture with the render size as their scale.)
        let motion = floats(&|x, y| if square(x, y) && !band(x, y) { vec![-16.0 / w as f32, 0.0] } else { vec![0.0, 0.0] });
        let depth = floats(&|x, y| vec![if square(x, y) { 0.9 } else { 0.1 }]);
        let ui_bytes: Vec<u8> =
            (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| if (100..108).contains(&x) && (56..88).contains(&y) { [0, 0, 0, 255] } else { [0, 0, 0, 0] }).collect();
        // SAFETY: plain creations; the list is waited for before reading.
        unsafe {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).ok()?;
            let resource = |desc: D3D12_RESOURCE_DESC, kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES| -> Option<ID3D12Resource> {
                let mut made: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)
                    .ok()?;
                made
            };
            let tex_desc = |format: DXGI_FORMAT, uav: bool| D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(w),
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
                ..Default::default()
            };
            let buf_desc = |bytes: u64| D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let placed = |r: &ID3D12Resource, format: DXGI_FORMAT, texel: u32| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: w, Height: h, Depth: 1, RowPitch: w * texel },
                    },
                },
            };
            let at = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let mut held = Vec::new();
            // A texture of `format` filled with `bytes`, left in `state`.
            let mut filled = |format: DXGI_FORMAT, texel: u32, bytes: &[u8], state: D3D12_RESOURCE_STATES| -> Option<ID3D12Resource> {
                let t = resource(tex_desc(format, false), D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST)?;
                let up = resource(buf_desc(bytes.len() as u64), D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ)?;
                let mut data = std::ptr::null_mut();
                up.Map(0, None, Some(&mut data)).ok()?;
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len());
                up.Unmap(0, None);
                list.CopyTextureRegion(&at(&t), 0, 0, 0, &placed(&up, format, texel), None);
                list.ResourceBarrier(&[crate::host::transition(&t, D3D12_RESOURCE_STATE_COPY_DEST, state)]);
                held.push(up);
                Some(t)
            };
            let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
            let common = D3D12_RESOURCE_STATE_COMMON;
            let frame = filled(DXGI_FORMAT_R8G8B8A8_UNORM, 4, &picture(true), common)?;
            let hudless = filled(DXGI_FORMAT_R8G8B8A8_UNORM, 4, &picture(false), common)?;
            let ui = if ui_layer { Some(filled(DXGI_FORMAT_R8G8B8A8_UNORM, 4, &ui_bytes, common)?) } else { None };
            let mv = filled(DXGI_FORMAT_R32G32_FLOAT, 8, &motion, read)?;
            let dp = filled(DXGI_FORMAT_R32_FLOAT, 4, &depth, read)?;
            let out = resource(tex_desc(DXGI_FORMAT_R8G8B8A8_UNORM, true), D3D12_HEAP_TYPE_DEFAULT, common)?;
            let back = resource(buf_desc(u64::from(w * h * 4)), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST)?;
            let stashed = super::super::stash(&super::super::GameMotion {
                list: &list,
                frame: game,
                motion: (&mv, read),
                depth: (&dp, read),
                render: [w, h],
                grid: [w, h],
                scale: [w as f32, h as f32],
                inverted: true,
                reactive: None,
                transparency: None,
                camera: None,
            });
            assert!(stashed, "stashed");
            let request = Request {
                list: &list,
                game,
                frame: (&frame, common),
                hudless: (&hudless, common),
                ui: ui.as_ref().map(|u| (u, common)),
                out: (&out, common),
                ahead,
            };
            let follow = shadow == Some(true);
            let mut last_held = None;
            if shadow.is_some() {
                // (The last frame first: its light is the evidence the shadow moved with the square.)
                let last = filled(DXGI_FORMAT_R8G8B8A8_UNORM, 4, &picture_of(false, true), common)?;
                let earlier = Request {
                    list: &list,
                    game,
                    frame: (&frame, common),
                    hudless: (&last, common),
                    ui: ui.as_ref().map(|u| (u, common)),
                    out: (&out, common),
                    ahead,
                };
                let all = crate::gdfg::mudvision::switches::Edges::ALL;
                // (As the warm-up: the shadows' own passes, never built on the slide's path.)
                assert!(fill_outside(&FOLLOW, || build_follow(device)), "the follow passes build");
                let _ = record_edges(&earlier, camera.as_ref(), edges.unwrap_or(all), follow.then_some(2 * game), None);
                // (As `present::record_slide`: the slide made, its list sent below with the rest.)
                mudvision_follow_settle(true);
                last_held = Some(last);
            }
            let made = match edges {
                Some(e) => {
                    let made = record_edges(&request, camera.as_ref(), e, follow.then_some(2 * game + 1), None);
                    if shadow.is_some() {
                        mudvision_follow_settle(made);
                    }
                    made
                }
                None => record_with_camera(&request, camera.as_ref()),
            };
            assert!(made, "a gap frame recorded");
            list.ResourceBarrier(&[crate::host::transition(&out, common, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyTextureRegion(&placed(&back, DXGI_FORMAT_R8G8B8A8_UNORM, 4), 0, 0, 0, &at(&out), None);
            list.Close().ok()?;
            queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().ok()?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            queue.Signal(&fence, 1).ok()?;
            let event = CreateEventW(None, false, false, None).ok()?;
            fence.SetEventOnCompletion(1, event).ok()?;
            WaitForSingleObject(event, INFINITE);
            let _ = windows::Win32::Foundation::CloseHandle(event);
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).ok()?;
            let bytes = std::slice::from_raw_parts(data.cast::<u8>(), (w * h * 4) as usize).to_vec();
            back.Unmap(0, None);
            drop((frame, hudless, ui, mv, dp, out, held, last_held));
            Some(bytes)
        }
    }

    fn px(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
        let at = ((y * 256 + x) * 4) as usize;
        [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]
    }

    /// The square carried on half a frame (8 pixels) right: its new right
    /// edge covered, its old left edge uncovered (the still background there),
    /// the still background and the HUD's box unmoved.
    #[test]
    fn a_gap_frame_carries_the_scene_on_and_leaves_the_hud_alone() {
        let Some(out) = gap_frame(false, 0.5, 900_001) else {
            return;
        };
        let bright = |p: [u8; 4]| p[0] > 200 && p[1] > 200;
        assert!(bright(px(&out, 136, 70)), "ahead of the square: covered {:?}", px(&out, 136, 70));
        assert!(bright(px(&out, 120, 70)), "inside it {:?}", px(&out, 120, 70));
        let bg = |x: u32, y: u32| ((x * 7 + y * 13) % 17) as u8 + 40;
        let p = px(&out, 103, 70);
        // (What the square uncovers was hidden in the frame: the background
        // just behind it carried in, never the square smeared.)
        assert!((36..=60).contains(&p[0]), "behind it: background, not the square {p:?}");
        assert!(px(&out, 40, 30)[0].abs_diff(bg(40, 30)) <= 1, "the background unmoved {:?}", px(&out, 40, 30));
        for (x, y) in [(200, 10), (210, 15), (219, 19)] {
            assert_eq!(px(&out, x, y), [255, 0, 0, 255], "the HUD's box at {x},{y}");
        }
        // Nothing ahead: the frame as it is (the HUD-less picture with its HUD).
        let Some(still) = gap_frame(false, 0.0, 900_002) else { return };
        assert!(bright(px(&still, 103, 70)) && !bright(px(&still, 136, 70)));
    }

    /// Where the title's UI layer covers the picture, the frame's own point,
    /// though the scene under it moves: the UI is never moved.
    #[test]
    fn what_the_ui_layer_covers_stays_put() {
        let Some(out) = gap_frame(true, 0.5, 900_003) else {
            return;
        };
        let bright = |p: [u8; 4]| p[0] > 200 && p[1] > 200;
        // (Without the layer this point would be the background uncovered.)
        assert!(bright(px(&out, 103, 70)), "covered by the UI layer: unmoved {:?}", px(&out, 103, 70));
        assert!(bright(px(&out, 136, 70)), "elsewhere carried on {:?}", px(&out, 136, 70));
    }

    /// FNV-1a (64 bits) of `text`.
    fn fnv(text: &str) -> u64 {
        text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
    }

    /// `record` (its whole text in this file) and `SOURCE` are byte for byte as before Mud-Vision's slide 1
    /// was added (base 77f9aee8): GDFG's gap frames are untouched by it. Line ends taken out, so a checkout's
    /// own line ends do not matter.
    #[test]
    fn the_gap_frame_is_untouched_by_the_camera_mode() {
        let file: String = include_str!("gapframe.rs").replace('\r', "");
        let start = file.find("pub(crate) fn record(r: &Request) -> bool {").expect("record");
        let end = start + file[start..].find("\n}\n").expect("its end") + 3;
        let source: String = SOURCE.replace('\r', "");
        assert_eq!((fnv(&file[start..end]), fnv(&source)), (RECORD_FNV, SOURCE_FNV), "record or SOURCE changed");
    }

    const RECORD_FNV: u64 = 13228122193521117286;
    const SOURCE_FNV: u64 = 474191510115904626;

    /// The camera passes' source: each edit found once in `SOURCE`, the camera constants after the tables
    /// (parameter 3), both reads of the stash's motion through `cam_motion`, and it compiles.
    #[test]
    fn the_camera_source_is_the_gap_source_with_the_camera() {
        let source = camera_source().expect("every edit found once");
        for (from, to) in CAMERA_EDITS {
            assert!(source.contains(to), "{to}");
            if !to.contains(from) {
                assert!(!source.contains(from), "{from} left");
            }
        }
        assert_eq!(source.matches("cam_motion(T0.SampleLevel").count(), 2);
        let rs = source.lines().find(|l| l.starts_with("#define RS")).unwrap();
        let tables = rs.find("DescriptorTable(UAV(u0))").unwrap();
        assert!(rs.find("RootConstants(num32BitConstants=32, b1)").unwrap() > tables, "{rs}");
        assert_eq!(CAMERA_WORDS, 32);
        for entry in [s!("tiles"), s!("ahead")] {
            if let Err(e) = crate::host::compile(&source, entry, s!("cs_5_1")) {
                panic!("the camera passes compile: {e}");
            }
        }
        let o = CameraOverride { next: [[1.0, 2.0, 3.0, 4.0]; 4], last: [[5.0, 6.0, 7.0, 8.0]; 4] };
        let w = o.words();
        assert_eq!((w[0], w[15], w[16], w[31]), (1.0, 4.0, 5.0, 8.0));
    }

    /// The edge passes' source: every edit found once in `SOURCE` and in the camera source, the gap frame's
    /// landing and fallback still there, and all three passes compile both ways.
    #[test]
    fn the_edge_source_is_the_gap_source_with_the_edges() {
        for base in [SOURCE.to_owned(), camera_source().expect("the camera source")] {
            let source = edges_source(&base).expect("every edit found once");
            for (_, to) in EDGE_EDITS {
                assert!(source.contains(to), "{to}");
            }
            assert!(source.contains("void mend("));
            for entry in [s!("tiles"), s!("ahead"), s!("mend"), s!("follow_lum"), s!("follow_tiles"), s!("follow_grow"), s!("follow_field"), s!("follow_spread"), s!("follow_fill")] {
                if let Err(e) = crate::host::compile(&source, entry, s!("cs_5_1")) {
                    panic!("the edge passes compile: {e}");
                }
            }
        }
    }

    /// The slide recorder's decision variant: every edit found once in the edge source with and without the camera, its
    /// tiles and ahead passes compile, its rule bits are the recorder's (`slidecap::DECISION_BITS`, all under 2048: exact
    /// in a half float), and the edge passes' own source is untouched by it (no `mv_dbg` there).
    #[test]
    fn the_decision_source_is_the_edge_source_with_its_marks() {
        for camera in [false, true] {
            let source = decision_source(camera).expect("every decision edit found once");
            let base = if camera { camera_source().expect("the camera source") } else { SOURCE.to_owned() };
            assert!(!edges_source(&base).expect("the edge source").contains("mv_dbg"));
            for (_, to) in DECISION_EDITS {
                assert!(source.contains(to), "{to}");
            }
            for entry in [s!("tiles"), s!("ahead")] {
                if let Err(e) = crate::host::compile(&source, entry, s!("cs_5_1")) {
                    panic!("the decision pass compiles: {e}");
                }
            }
        }
        let bits: Vec<u32> = crate::gdfg::mudvision::slidecap::DECISION_BITS.iter().map(|(b, _)| *b).collect();
        assert!(bits.iter().all(|b| b.is_power_of_two()) && bits.iter().sum::<u32>() < 2048);
    }

    /// On the card: the square's shadow below it (12 rows, a fifth of the light) moved with the square from the
    /// last frame (16 pixels). Half a frame on, with the follow field the shadow has moved 8 pixels right with the
    /// square (x 100 lit again, x 136 dark); without it the shadow stays where it was (x 100 dark, x 136 lit).
    #[test]
    fn the_shadow_moves_with_its_square_on_the_card() {
        use crate::gdfg::mudvision::switches::Edges;
        let Some(plain) = gap_frame_full(false, 0.5, 900_031, None, Some(Edges::ALL), false, Some(false)) else { return };
        let Some(follow) = gap_frame_full(false, 0.5, 900_032, None, Some(Edges::ALL), false, Some(true)) else { return };
        let dark = |p: [u8; 4]| p[0] < 25;
        for y in [90, 94, 98] {
            assert!(dark(px(&plain, 102, y)) && !dark(px(&plain, 136, y)), "plain row {y}: {:?} {:?}", px(&plain, 102, y), px(&plain, 136, y));
            assert!(!dark(px(&follow, 102, y)) && dark(px(&follow, 136, y)), "follow row {y}: {:?} {:?}", px(&follow, 102, y), px(&follow, 136, y));
        }
    }

    /// On the card: with every edge part the square and its glass band move together (the band's motion is the
    /// still background's, as the title's glass); plain, the band stays (and is stretched over the square's body). Every part
    /// off is not asked of `record_edges` (the slide then records through `record_with_camera`); one part alone
    /// (reveal) leaves the band as the plain gap frame does.
    #[test]
    fn the_edges_move_the_glass_with_its_mover_on_the_card() {
        use crate::gdfg::mudvision::switches::Edges;
        let Some(plain) = gap_frame_full(false, 0.5, 900_021, None, None, true, None) else { return };
        let Some(edges) = gap_frame_full(false, 0.5, 900_022, None, Some(Edges::ALL), true, None) else { return };
        let dark = |p: [u8; 4]| p[0] < 60;
        // (Half a frame: 8 pixels right. The square at x 108 to 139 then, its band at 112 to 135: x 110 its body, 132 the band; plain, the
        // band still at 104 to 127.)
        assert!(dark(px(&plain, 106, 67)), "plain: the band still where it was {:?}", px(&plain, 106, 67));
        assert!(!dark(px(&edges, 110, 67)) && dark(px(&edges, 132, 67)), "edges: the band moved {:?} {:?}", px(&edges, 110, 67), px(&edges, 132, 67));
        // (The rest as the gap frame: the square covered ahead, the background behind, the HUD's box.)
        let bright = |p: [u8; 4]| p[0] > 200 && p[1] > 200;
        assert!(bright(px(&edges, 136, 60)) && bright(px(&edges, 120, 80)), "the square carried on");
        assert!((36..=60).contains(&px(&edges, 103, 70)[0]), "behind it: background {:?}", px(&edges, 103, 70));
        assert_eq!(px(&edges, 210, 15), [255, 0, 0, 255], "the HUD's box");
        let Some(reveal) = gap_frame_full(false, 0.5, 900_023, None, Some(Edges { reveal: true, ..Edges::NONE }), true, None) else { return };
        assert!(dark(px(&reveal, 110, 67)), "reveal alone: the band as plain {:?}", px(&reveal, 110, 67));
    }

    /// f32 to f16 bits (to nearest; the made scene's values are normal or zero).
    fn f16_bits(x: f32) -> u16 {
        let b = x.to_bits();
        let sign = ((b >> 16) & 0x8000) as u16;
        let e = ((b >> 23) & 0xff) as i32 - 127 + 15;
        if x == 0.0 || e <= 0 {
            return sign;
        }
        let m = b & 0x7f_ffff;
        let mut h = ((e as u32) << 10) | (m >> 13);
        let rest = m & 0x1fff;
        if rest > 0x1000 || (rest == 0x1000 && h & 1 == 1) {
            h += 1;
        }
        sign | h as u16
    }

    /// On the card, once by hand (`--ignored --nocapture`): [`Follow::field`]'s card time at a 2560 x 1440 render,
    /// per pass (median of 31, after 5 untimed), on a made street: block-noise ground (light 0.3 to 0.9, so about
    /// a quarter of it darker than half its brightest neighbour), a sloped ground plane, still dark patches
    /// (trees), 12 movers 24 texels a frame with a shadow each that moved with them; still ground, then panning (2
    /// to 8 texels a frame, top to bottom), then still with 3 movers only (most of the ground beyond the mover
    /// search's reach). Prints the times, the marks and hashes of the field (all of it, and its moving shadows'
    /// texels alone, which the spread's races never touch): the same before and after a change that keeps the
    /// field bit for bit. (Measured on an RX 7900 XTX, against the passes before in the same run: 0.665,
    /// 0.676 and 0.595 ms before; 0.429, 0.440 and 0.227 after; the same marks.)
    #[test]
    #[ignore = "on-card timing, run by hand"]
    fn the_follow_passes_card_time() {
        let Some(host) = crate::host::host() else { return };
        let device = &host.device;
        let (w, h) = (2560u32, 1440u32);
        let hash = |x: u32, y: u32| {
            let mut v = x.wrapping_mul(0x9e37_79b1) ^ y.wrapping_mul(0x85eb_ca77);
            v ^= v >> 15;
            v = v.wrapping_mul(0x2c1b_3c6d);
            v ^= v >> 12;
            v
        };
        let cars: Vec<[u32; 2]> = (0..12).map(|i| [180 + (i % 4) * 600, 200 + (i / 4) * 420]).collect();
        let shift = 24u32;
        let on_car = |x: u32, y: u32, left: u32, n: usize| cars.iter().take(n).any(|c| (c[0] - left..c[0] + 200 - left).contains(&x) && (c[1]..c[1] + 100).contains(&y));
        let on_shadow = |x: u32, y: u32, left: u32, n: usize| cars.iter().take(n).any(|c| (c[0] + 20 - left..c[0] + 220 - left).contains(&x) && (c[1] + 100..c[1] + 150).contains(&y));
        let on_tree = |x: u32, y: u32| (x / 320 + y / 240) % 3 == 0 && (x % 320) < 140 && (y % 240) < 110;
        let light_of = |x: u32, y: u32, last: bool, n: usize| -> f32 {
            let left = if last { shift } else { 0 };
            if on_car(x, y, left, n) {
                return 0.95;
            }
            let g = 0.3 + 0.6 * (hash(x / 8, y / 8) % 1000) as f32 / 1000.0;
            if on_shadow(x, y, left, n) {
                g * 0.2
            } else if on_tree(x, y) {
                g * 0.25
            } else {
                g
            }
        };
        let picture = |last: bool, n: usize| -> Vec<u8> {
            (0..h)
                .flat_map(|y| (0..w).map(move |x| (x, y)))
                .flat_map(|(x, y)| {
                    let v = (light_of(x, y, last, n) * 255.0 + 0.5) as u8;
                    [v, v, v, 255]
                })
                .collect()
        };
        const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        const F16X4: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
        const RUNS: usize = 31;
        for ((pan, n), [shadow, gnd]) in [(false, 12), (true, 12), (false, 3)].into_iter().flat_map(|c| [(c, [false, false]), (c, [true, false]), (c, [true, true])]) {
            // (shadow: SHADOWFLOW and SHADOWFILL on (the fill's time in the field's); off: the passes as before them;
            // ground: SHADOWGROUND, without SHADOWFILL, as the game has them.)
            TEST_EXTRA.with(|t| t.set(Some([false, false, false, shadow, shadow && !gnd])));
            TEST_SHADOW_GROUND.with(|t| t.set(Some(gnd)));
            let pics = [picture(true, n), picture(false, n)];
            let ground = |y: u32| if pan { (2.0 + 6.0 * y as f32 / h as f32) / w as f32 } else { 0.0 };
            let stash: Vec<u8> = (0..h)
                .flat_map(|y| (0..w).map(move |x| (x, y)))
                .flat_map(|(x, y)| {
                    let (vx, z) = if on_car(x, y, 0, n) { (ground(y) - shift as f32 / w as f32, 0.9) } else { (ground(y), 0.1 + 0.3 * y as f32 / h as f32) };
                    [vx, 0.0, z, 0.0]
                })
                .flat_map(|v| f16_bits(v).to_le_bytes())
                .collect();
            let Ok(mut f) = build_follow(device) else { panic!("the follow passes build") };
            // SAFETY: plain creations; each list is waited for before the next and before reading.
            unsafe {
                let queue: ID3D12CommandQueue =
                    device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).expect("queue");
                let ticks = queue.GetTimestampFrequency().expect("ticks") as f64;
                let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("allocator");
                let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("list");
                let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fence");
                let mut fv = 0u64;
                let mut run = |list: &ID3D12GraphicsCommandList| {
                    list.Close().expect("close");
                    queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().unwrap())]);
                    fv += 1;
                    queue.Signal(&fence, fv).unwrap();
                    let event = CreateEventW(None, false, false, None).unwrap();
                    fence.SetEventOnCompletion(fv, event).unwrap();
                    WaitForSingleObject(event, INFINITE);
                    let _ = windows::Win32::Foundation::CloseHandle(event);
                    allocator.Reset().unwrap();
                    list.Reset(&allocator, None).unwrap();
                };
                let resource = |desc: D3D12_RESOURCE_DESC, kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES| -> ID3D12Resource {
                    let mut made: Option<ID3D12Resource> = None;
                    device.CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).expect("resource");
                    made.unwrap()
                };
                let tex = |format: DXGI_FORMAT| D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(w),
                    Height: h,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..Default::default()
                };
                let buf = |bytes: u64| D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: bytes,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                };
                let placed = |r: &ID3D12Resource, format: DXGI_FORMAT, texel: u32| D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(r),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: w, Height: h, Depth: 1, RowPitch: w * texel },
                        },
                    },
                };
                let at = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(r),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                let mut ups = Vec::new();
                let mut filled = |list: &ID3D12GraphicsCommandList, format: DXGI_FORMAT, texel: u32, bytes: &[u8]| -> ID3D12Resource {
                    let t = resource(tex(format), D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST);
                    let up = resource(buf(bytes.len() as u64), D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
                    let mut data = std::ptr::null_mut();
                    up.Map(0, None, Some(&mut data)).unwrap();
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len());
                    up.Unmap(0, None);
                    list.CopyTextureRegion(&at(&t), 0, 0, 0, &placed(&up, format, texel), None);
                    list.ResourceBarrier(&[crate::host::transition(&t, D3D12_RESOURCE_STATE_COPY_DEST, READ)]);
                    ups.push(up);
                    t
                };
                let st = filled(&list, F16X4, 8, &stash);
                let pic = [filled(&list, DXGI_FORMAT_R8G8B8A8_UNORM, 4, &pics[0]), filled(&list, DXGI_FORMAT_R8G8B8A8_UNORM, 4, &pics[1])];
                run(&list);
                drop(ups);
                let mut queries: Option<ID3D12QueryHeap> = None;
                device.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 5, NodeMask: 0 }, &mut queries).unwrap();
                let stamps = resource(buf(5 * 8), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
                let back = resource(buf(u64::from(w * h * 16)), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
                let (used, depth) = ([w, h], [0.0f32, 1.0]);
                let mut times: Vec<[f64; 4]> = Vec::new();
                let mut out = None;
                for r in 0..(RUNS + 5) as u64 {
                    // (Frame 2r + 1 from the last picture, untimed, then frame 2r + 2 from this one, timed, with
                    // the last frame's light as sent.)
                    f.stamps = None;
                    f.field(&list, &st, used, depth, (&pic[0], DXGI_FORMAT_R8G8B8A8_UNORM), 2 * r + 1, None).expect("the last frame's field");
                    (f.pending, f.sent) = (None, Some((2 * r + 1, used)));
                    f.stamps = queries.clone();
                    out = Some(f.field(&list, &st, used, depth, (&pic[1], DXGI_FORMAT_R8G8B8A8_UNORM), 2 * r + 2, None).expect("the field"));
                    (f.pending, f.sent) = (None, Some((2 * r + 2, used)));
                    list.ResolveQueryData(queries.as_ref().unwrap(), D3D12_QUERY_TYPE_TIMESTAMP, 0, 5, &stamps, 0);
                    run(&list);
                    let mut data = std::ptr::null_mut();
                    stamps.Map(0, None, Some(&mut data)).unwrap();
                    let s = std::slice::from_raw_parts(data.cast::<u64>(), 5).to_vec();
                    stamps.Unmap(0, None);
                    if r >= 5 {
                        times.push(std::array::from_fn(|i| (s[i + 1] - s[i]) as f64 * 1000.0 / ticks));
                    }
                }
                let out = out.unwrap();
                let tr = crate::host::transition;
                list.ResourceBarrier(&[tr(&out, READ, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                list.CopyTextureRegion(&placed(&back, FIELD_FORMAT, 16), 0, 0, 0, &at(&out), None);
                list.ResourceBarrier(&[tr(&out, D3D12_RESOURCE_STATE_COPY_SOURCE, READ)]);
                run(&list);
                let mut data = std::ptr::null_mut();
                back.Map(0, None, Some(&mut data)).unwrap();
                let px = std::slice::from_raw_parts(data.cast::<[f32; 4]>(), (w * h) as usize).to_vec();
                back.Unmap(0, None);
                let code = |z: f32| ((z + 8.0) / 16.0).floor();
                let fnv = |it: &mut dyn Iterator<Item = &[f32; 4]>| {
                    it.flat_map(|t| t.iter().flat_map(|v| v.to_bits().to_le_bytes()).collect::<Vec<u8>>())
                        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
                };
                let shadows = px.iter().filter(|t| code(t[2]) > 1.5).count();
                let beside = px.iter().filter(|t| (0.5..1.5).contains(&code(t[2]))).count();
                let (all, marks) = (fnv(&mut px.iter()), fnv(&mut px.iter().filter(|t| code(t[2]) > 1.5)));
                let med = |i: usize| {
                    let mut v: Vec<f64> = times.iter().map(|t| t[i]).collect();
                    v.sort_by(f64::total_cmp);
                    v[v.len() / 2]
                };
                let total: f64 = (0..4).map(med).sum();
                println!(
                    "pan {pan}, {n} movers, shadow {shadow} ground {gnd}: follow card time ms (median of {RUNS}): lum+tiles {:.4} grow x+y {:.4} field {:.4} spread {:.4} total {total:.4}",
                    med(0),
                    med(1),
                    med(2),
                    med(3)
                );
                println!("pan {pan}, {n} movers, shadow {shadow} ground {gnd}: {shadows} shadow texels, {beside} beside; fnv all {all:016x}, marks {marks:016x}");
                assert!(shadows > 0 || pan, "the made street's shadows are marked");
            }
            TEST_EXTRA.with(|t| t.set(None));
        }
    }

    /// A camera at `x` looking down -z (16:9, reversed infinite depth, near 0.1: device depth 0.1 is 1 away).
    fn cam(x: f32) -> crate::fgcamera::Camera {
        crate::fgcamera::Camera {
            position: [x, 0.0, 0.0],
            right: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            back: [0.0, 0.0, 1.0],
            scale: [1.0, 16.0 / 9.0],
            offset: [0.0, 0.0],
            depth: [0.0, 0.1],
            viewport: [256.0, 144.0],
        }
    }

    /// The camera mode with no camera move at all is the gap frame itself; with the next camera moved right
    /// (the background 1 away goes 8 pixels left a frame), half a frame ahead the background is 4 pixels
    /// left, the HUD still where it was.
    #[test]
    fn the_camera_mode_moves_the_scene_by_the_next_camera() {
        let Some(plain) = gap_frame(false, 0.5, 900_011) else { return };
        let still = crate::gdfg::mudvision::slide1::override_of(&cam(0.0), &cam(0.0), &cam(0.0)).unwrap();
        // (Never a game of 0 mod 4: that stash slot is the slide pass tests' own.)
        let Some(same) = gap_frame_by(false, 0.5, 900_014, Some(still)) else { return };
        assert!(plain.iter().zip(&same).all(|(a, b)| a.abs_diff(*b) <= 1), "no camera move: the gap frame");
        let panned = crate::gdfg::mudvision::slide1::override_of(&cam(0.0), &cam(0.0625), &cam(0.0)).unwrap();
        let Some(out) = gap_frame_by(false, 0.5, 900_013, Some(panned)) else { return };
        let bg = |x: u32, y: u32| ((x * 7 + y * 13) % 17) as u8 + 40;
        for (x, y) in [(40, 30), (20, 120), (230, 100)] {
            assert!(px(&out, x, y)[0].abs_diff(bg(x + 4, y)) <= 1, "background at {x},{y} from {}: {:?}", x + 4, px(&out, x, y));
        }
        for (x, y) in [(200, 10), (210, 15), (219, 19)] {
            assert_eq!(px(&out, x, y), [255, 0, 0, 255], "the HUD's box at {x},{y}");
        }
    }
}
