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
                NumDescriptors: SETS * PER,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            Ok(Passes { device: device.clone(), root, tiles, ahead, heap, step, next: 0, tile_tex: None, stores: Vec::new(), mend: None, mend_tex: None })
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
        let at = self.next * PER;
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
            let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: readable(uav.1),
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
            };
            self.device.CreateUnorderedAccessView(uav.0, None, Some(&desc), cpu_at(5));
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
            list.SetComputeRootDescriptorTable(2, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: table.ptr + u64::from(5 * self.step) });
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
fn fill_outside(slot: &Mutex<Option<Result<Passes, ()>>>, make: impl FnOnce() -> Result<Passes, ()>) -> bool {
    if let Some(done) = slot.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return done.is_ok();
    }
    let made = make();
    slot.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(made).is_ok()
}

/// Mud-Vision's warm-up (AMD only; nothing else calls it): builds the gap passes slide 1 uses, and the camera
/// passes with `camera`, on the caller's thread, off the pacer and its presenting lock (the first slide used to
/// build them inside its present: a 1.7-2.4 s stall, 2026-12-29). True once all asked for are built.
pub(crate) fn mudvision_warm(device: &ID3D12Device, camera: bool) -> bool {
    let cfg = super::mudvision::switches::config();
    let edges = cfg.edges.any() || cfg.shadow_follow;
    if edges && !edges_warm(device, camera) {
        return false;
    }
    let gap = fill_outside(&PASSES, || {
        Passes::new(device).map_err(|e| tracing::warn!(error = %e, "gap frames: the passes did not build; none made"))
    });
    let cam = !camera
        || fill_outside(&CAMERA_PASSES, || {
            let source = camera_source().ok_or_else(|| tracing::warn!("mud-vision: the camera gap pass's source did not form; slide 1 not made"))?;
            Passes::of(device, &source).map_err(|e| tracing::warn!(error = %e, "mud-vision: the camera gap passes did not build; slide 1 not made"))
        });
    gap && cam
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
/// in `camera_source`'s): the depth helper after `maxc`, the ahead pass's bits (ext.w: 1 reveal), and what a
/// point no surface lands on takes; and (shadows, ext.w bit 2) the landing's choice between a shadow that
/// follows its caster and the ground under it.
const EDGE_EDITS: [(&str, &str); 4] = [
    (
        "float maxc(float3 v) { return max(v.r, max(v.g, v.b)); }\n",
        r#"float maxc(float3 v) { return max(v.r, max(v.g, v.b)); }

// Mud-Vision's edges: the stash's nearness (larger near) from its depth (ext.y 1: log2 of nearness; ext.z 1:
// the device depth is larger near, else 1 - depth). The edge passes set ext.y and ext.z in every pass.
#define MV_REVEAL_FARTHER 0.95
#define MV_HOLE_MOTION 1.0
#define MV_HOLE_DEPTH 0.1
#define MV_DILATE_NEARER 0.02
float mv_nearness(float z) { return ext.y > 0.5 ? exp2(z) : (ext.z > 0.5 ? z : 1.0 - z); }

// Mud-Vision's shadows (`super::mudvision::edges`, shadows): a dark texel of the ground beside a mover, lit
// ground around it, takes the mover's motion (the mending pass, bit 4) and is marked (its fourth channel
// MV_SHADOW_MARK); the ahead pass (ext.w bit 2) lets a marked landing win over ground within MV_SHADOW_WIN of
// its nearness, so the shadow moves over the road. Shares of light are of the picture as stored [estimate].
#define MV_SHADOW_MARK -1.0
#define MV_SHADOW_DARK 0.5
#define MV_SHADOW_RING 40
#define MV_SHADOW_PLANE 0.03
#define MV_SHADOW_WIN 0.05
float mv_lum(float3 c) { return dot(max(c, 0.0), float3(0.2126, 0.7152, 0.0722)); }
// The same motion (shares; size: texels a share): within a texel, or a fifth of the larger.
bool mv_same(float2 a, float2 b, float2 size) {
    return length((a - b) * size) <= max(1.0, 0.2 * max(length(a * size), length(b * size)));
}
// A mover's motion against the ground's: off by more than 2 texels and half the ground's.
bool mv_mover(float2 v, float2 ground, float2 size) {
    return length((v - ground) * size) > max(2.0, 0.5 * length(ground * size));
}
"#,
    ),
    (
        "    float s = prm.w;\n",
        "    float s = prm.w;\n    uint mv_bits = (uint)(ext.w + 0.5);\n    bool mv_bsh = false;\n    float mv_bn = 0.0;\n",
    ),
    (
        "        if (inside && e < 1.0 + 0.05 * length(st.xy * rs * s) && (!found || d > bd)) {\n            found = true;\n            bd = d;\n",
        r#"        // (Shadows: a landing on a marked shadow against one on the ground under it, by nearness within
        // MV_SHADOW_WIN, the shadow first; else the nearer, as before.)
        bool mv_sh = (mv_bits & 2u) != 0u && st.w < -0.5;
        bool mv_better = !found || d > bd;
        if (found && mv_sh != mv_bsh) {
            float mv_n = mv_nearness(st.z);
            mv_better = mv_sh ? mv_n * (1.0 + MV_SHADOW_WIN) > mv_bn : mv_n > mv_bn * (1.0 + MV_SHADOW_WIN);
        }
        if (inside && e < 1.0 + 0.05 * length(st.xy * rs * s) && mv_better) {
            found = true;
            bd = d;
            mv_bsh = mv_sh;
            mv_bn = mv_nearness(st.z);
"#,
    ),
    (
        "    if (!found) bp = saturate(x - s * own.xy);\n",
        r#"    if (!found) bp = saturate(x - s * own.xy);
    // (Revealed and no background landed: of the starts' sources on the picture, the nearest to x whose
    // surface is clearly farther than that fallback's. Where x was a mover's and its own motion stepped onto
    // the mover again, the background behind the mover, never the mover pulled out over what it reveals.)
    if (!found && (mv_bits & 1u) != 0u) {
        float nb = mv_nearness(at_b(bp).z) * MV_REVEAL_FARTHER;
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
// 2 % (the stash pass took the nearest of 3 x 3 already; a mover's soft visible edge is wider than that).
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void mend(uint3 di : SV_DispatchThreadID) {
    BEGIN
    int2 p = int2(id);
    int2 m = int2(sz.xy) - 1;
    uint bits = (uint)(prm.w + 0.5);
    float4 c = T0.Load(int3(p, 0));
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
    if (lr && ud) c.xy = 0.25 * (hit[0] + hit[1] + hit[2] + hit[3]);
    else if (lr) c.xy = 0.5 * (hit[0] + hit[1]);
    else if (ud) c.xy = 0.5 * (hit[2] + hit[3]);
    bool dilated = false;
    if ((bits & 2u) != 0u) {
        float4 best = c;
        float nb = nc * (1.0 + MV_DILATE_NEARER);
        [unroll] for (int j = -1; j <= 1; j++)
            [unroll] for (int i = -1; i <= 1; i++) {
                float4 t = T0.Load(int3(clamp(p + int2(i, j), int2(0, 0), m), 0));
                float nt = mv_nearness(t.z);
                if (nt > nb) { nb = nt; best = t; dilated = true; }
            }
        c = best;
    }
    // (prm.w bit 4) Shadows follow their caster: a shadow has the ground's motion, so the slide left it where
    // it was until the next real frame. T1 is the frame's picture. The ring of 8 texels MV_SHADOW_RING away:
    // the ground's motion is the one most of them share; the light of lit ground is the third brightest of
    // those on the ground; the texel lies on the ground's plane (nearness between an opposite pair, within
    // MV_SHADOW_PLANE). A texel of the ground, on its plane, darker than MV_SHADOW_DARK of the lit ground, with
    // a mover within 32 texels (the nearest along 8 directions) and dark (or the mover) half way there, takes
    // the mover's motion and the mark.
    if ((bits & 4u) != 0u && !dilated) {
        int2 ring[8] = { int2(-1, -1), int2(0, -1), int2(1, -1), int2(-1, 0), int2(1, 0), int2(-1, 1), int2(0, 1), int2(1, 1) };
        float4 rt[8];
        float rl[8];
        [unroll] for (int k = 0; k < 8; k++) {
            int2 q = clamp(p + ring[k] * MV_SHADOW_RING, int2(0, 0), m);
            rt[k] = T0.Load(int3(q, 0));
            rl[k] = mv_lum(T1.SampleLevel(lin, (float2(q) + 0.5) * sz.zw, 0).rgb);
        }
        int bk = 0;
        int bn = -1;
        [unroll] for (int k1 = 0; k1 < 8; k1++) {
            int n = 0;
            [unroll] for (int j1 = 0; j1 < 8; j1++) n += mv_same(rt[k1].xy, rt[j1].xy, sz.xy) ? 1 : 0;
            if (n > bn) { bn = n; bk = k1; }
        }
        float2 vg = rt[bk].xy;
        float l1 = 0.0, l2 = 0.0, l3 = 0.0;
        int grounds = 0;
        [unroll] for (int k2 = 0; k2 < 8; k2++) {
            if (mv_same(rt[k2].xy, vg, sz.xy)) {
                grounds++;
                float l = rl[k2];
                if (l > l1) { l3 = l2; l2 = l1; l1 = l; }
                else if (l > l2) { l3 = l2; l2 = l; }
                else if (l > l3) { l3 = l; }
            }
        }
        bool plane = false;
        [unroll] for (int k3 = 0; k3 < 4; k3++) {
            float4 ta = rt[k3];
            float4 tb = rt[7 - k3];
            if (mv_same(ta.xy, vg, sz.xy) && mv_same(tb.xy, vg, sz.xy)) {
                float pred = 0.5 * (mv_nearness(ta.z) + mv_nearness(tb.z));
                if (abs(mv_nearness(c.z) - pred) <= MV_SHADOW_PLANE * max(pred, 1e-30)) plane = true;
            }
        }
        float lp = mv_lum(T1.SampleLevel(lin, (float2(p) + 0.5) * sz.zw, 0).rgb);
        if (grounds >= 3 && plane && mv_same(c.xy, vg, sz.xy) && lp < MV_SHADOW_DARK * l3) {
            int radii2[6] = { 2, 4, 8, 16, 24, 32 };
            float bd = 1e9;
            float2 vo = float2(0.0, 0.0);
            int2 bq = p;
            [unroll] for (int d2 = 0; d2 < 8; d2++) {
                bool hit2 = false;
                [unroll] for (int k4 = 0; k4 < 6; k4++) {
                    int2 q = clamp(p + ring[d2] * radii2[k4], int2(0, 0), m);
                    float4 t = T0.Load(int3(q, 0));
                    float dq = length(float2(q - p));
                    if (!hit2 && mv_mover(t.xy, vg, sz.xy)) {
                        hit2 = true;
                        if (dq < bd) { bd = dq; vo = t.xy; bq = q; }
                    }
                }
            }
            if (bd < 1e8) {
                int2 h = p + (bq - p) / 2;
                float4 th = T0.Load(int3(h, 0));
                float lh = mv_lum(T1.SampleLevel(lin, (float2(h) + 0.5) * sz.zw, 0).rgb);
                if (mv_mover(th.xy, vg, sz.xy) || lh < MV_SHADOW_DARK * l3) {
                    c.xy = vo;
                    c.w = MV_SHADOW_MARK;
                }
            }
        }
    }
    O[id] = c;
}
"#;

/// The edge passes' shader: `base` (`SOURCE`, or `camera_source`'s) with [`EDGE_EDITS`] and [`MEND_SOURCE`];
/// None if any edit is not found exactly once.
fn edges_source(base: &str) -> Option<String> {
    let mut source = base.to_owned();
    for (from, to) in EDGE_EDITS {
        if source.matches(from).count() != 1 {
            return None;
        }
        source = source.replacen(from, to, 1);
    }
    source.push_str(MEND_SOURCE);
    Some(source)
}

impl Passes {
    /// The edge passes of `source` ([`edges_source`]'s): the gap passes and the mending pass.
    fn of_edges(device: &ID3D12Device, source: &str) -> windows::core::Result<Passes> {
        let mut p = Self::of(device, source)?;
        let code = crate::host::compile(source, s!("mend"), s!("cs_5_1"))?;
        // SAFETY: a plain creation with the passes' own root signature (the same text's).
        p.mend = Some(unsafe {
            device.CreateComputePipelineState::<ID3D12PipelineState>(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&p.root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })?
        });
        Ok(p)
    }

    /// The mended stash's texture for a stash texture of `size` (half floats, in the unordered-access state
    /// between passes).
    fn mend_for(&mut self, size: [u32; 2]) -> Option<ID3D12Resource> {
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
        self.mend_tex = Some((made.clone(), size));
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

/// Mud-Vision's warm-up of the edge passes (`mudvision_warm` calls it when the edges are on).
fn edges_warm(device: &ID3D12Device, camera: bool) -> bool {
    let slot = if camera { &EDGE_CAMERA_PASSES } else { &EDGE_PASSES };
    fill_outside(slot, || build_edges(device, camera))
}

/// The ahead pass's bits (ext.w; [`EDGE_EDITS`]): 1 reveal, 2 shadows (a marked shadow wins its landing).
fn edge_ahead_bits(edges: crate::gdfg::mudvision::switches::Edges, shadows: bool) -> f32 {
    f32::from(u8::from(edges.reveal) + 2 * u8::from(shadows))
}

/// The mending pass's bits (prm.w; [`MEND_SOURCE`]): 1 holes, 2 dilate, 4 shadows; 0: no mending pass.
fn edge_mend_bits(edges: crate::gdfg::mudvision::switches::Edges, shadows: bool) -> f32 {
    f32::from(u8::from(edges.holes) + 2 * u8::from(edges.dilate) + 4 * u8::from(shadows))
}

/// Mud-Vision's slide 1 with the edge parts `edges` (at least one on): [`record_with_camera`]'s gap frame of
/// `r` (with `camera`, the camera's share of the motion from it) by the edge passes, the stash mended first when
/// `edges.holes`, `edges.dilate` or `shadows` (shadows follow their caster: the mending pass reads the
/// HUD-less picture too). False: not made, as [`record`].
pub(crate) fn record_edges(
    r: &Request,
    camera: Option<&CameraOverride>,
    edges: crate::gdfg::mudvision::switches::Edges,
    shadows: bool,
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
    let bits = edge_ahead_bits(edges, shadows);
    let mend_bits = edge_mend_bits(edges, shadows);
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
        let mended = if mend_bits > 0.0 { p.mend_for(stash_size).zip(p.mend.clone()) } else { None };
        if mend_bits > 0.0 && mended.is_none() {
            return false;
        }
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
            // (The shadows' part reads the HUD-less picture as T1; without it T1 is not read.)
            let picture = shadows.then_some((r.hudless.0, hd.Format));
            let table = p.table([raw_in, picture, None, None, None], (m, F16X4));
            p.dispatch_with(list, mend, table, used, [stash.share[0], stash.share[1], near, mend_bits], [0.0, depth[0], depth[1], 0.0], words.as_ref());
            // SAFETY: an open list; the mended stash of ours, written then read.
            unsafe { list.ResourceBarrier(&[tr(m, UAV, READ)]) };
            Some((m, F16X4))
        } else {
            raw_in
        };
        let table = p.table([stash_in, None, None, None, None], (&tiles, DXGI_FORMAT_R32G32B32A32_FLOAT));
        p.dispatch_with(list, &p.tiles.clone(), table, tile_grid(frame), [stash.share[0], stash.share[1], near, 0.0], [0.0, depth[0], depth[1], 0.0], words.as_ref());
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
            [if ui.is_some() { 1.0 } else { 0.0 }, depth[0], depth[1], bits],
            words.as_ref(),
        );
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
        true
    })
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    use windows::core::Interface;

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
        gap_frame_full(ui_layer, ahead, game, camera, None, false)
    }

    /// [`gap_frame_by`], through [`record_edges`] with `edges` when given; with `glass`, a dark band in the
    /// square (x 104 to 127, y 64 to 71) at its depth with the still background's motion (glass drawn after the
    /// motion pass).
    fn gap_frame_full(
        ui_layer: bool,
        ahead: f32,
        game: u64,
        camera: Option<CameraOverride>,
        edges: Option<crate::gdfg::mudvision::switches::Edges>,
        glass: bool,
    ) -> Option<Vec<u8>> {
        // (One at a time: the stashes are few and shared, and tests run side by side.)
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let host = crate::host::host()?;
        let device = &host.device;
        let (w, h) = (256u32, 144u32);
        let square = |x: u32, y: u32| (100..132).contains(&x) && (56..88).contains(&y);
        let band = |x: u32, y: u32| glass && (104..128).contains(&x) && (64..72).contains(&y);
        let pattern = |x: u32, y: u32| ((x * 7 + y * 13) % 17) as u8 + 40;
        let picture = |hud: bool| -> Vec<u8> {
            let mut px = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    let red = hud && (200..220).contains(&x) && (10..20).contains(&y);
                    px.extend(if red {
                        [255, 0, 0, 255]
                    } else if band(x, y) {
                        [20, 20, 20, 255]
                    } else if square(x, y) {
                        [230, 230, 230, 255]
                    } else {
                        let v = pattern(x, y);
                        [v, v, v, 255]
                    });
                }
            }
            px
        };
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
            let made = match edges {
                Some(e) => record_edges(&request, camera.as_ref(), e, false),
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
            drop((frame, hudless, ui, mv, dp, out, held));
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
            for entry in [s!("tiles"), s!("ahead"), s!("mend")] {
                if let Err(e) = crate::host::compile(&source, entry, s!("cs_5_1")) {
                    panic!("the edge passes compile: {e}");
                }
            }
        }
    }

    /// On the card: with every edge part the square and its glass band move together (the band's motion is the
    /// still background's, as the title's glass); plain, the band stays (and is stretched over the square's body). Every part
    /// off is not asked of `record_edges` (the slide then records through `record_with_camera`); one part alone
    /// (reveal) leaves the band as the plain gap frame does.
    #[test]
    fn the_edges_move_the_glass_with_its_mover_on_the_card() {
        use crate::gdfg::mudvision::switches::Edges;
        let Some(plain) = gap_frame_full(false, 0.5, 900_021, None, None, true) else { return };
        let Some(edges) = gap_frame_full(false, 0.5, 900_022, None, Some(Edges::ALL), true) else { return };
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
        let Some(reveal) = gap_frame_full(false, 0.5, 900_023, None, Some(Edges { reveal: true, ..Edges::NONE }), true) else { return };
        assert!(dark(px(&reveal, 110, 67)), "reveal alone: the band as plain {:?}", px(&reveal, 110, 67));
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
        // (Never a game of 0 mod 4: that stash slot is the slide pass tests' own, L12 note 9.)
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
