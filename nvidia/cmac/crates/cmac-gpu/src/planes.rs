//! The display planes of a present, drawn into the window's back buffer.
//!
//! The title hands the display one or two planes with each present
//! (`frame_end`): its back buffer, and, where its video settings ask for a
//! user interface of its own size (its Series S preset does), a second
//! back buffer that its HUD phase draws the whole interface into: start
//! screen, menus, map, HUD (`pass_rphase_hud_postfx_q`; with one plane it
//! draws the interface into a target of its own and lays that over its
//! back buffer itself). Each plane covers the whole screen (the placement
//! it passes is the constant 0, 0, 1, 1) whatever its size, and the
//! console's display lays them over each other.
//!
//! Here the window's back buffer is the screen: every plane is drawn over
//! all of it, stretched if it is of another size, the base plane as it is
//! and each other one, in the order the title gives them, blended over what
//! is there by its alpha. The blend takes the plane's colours as already
//! weighted by its alpha (one, one minus alpha): that is what blending
//! interface elements into a cleared target leaves in it.
//!
//! The base is the first plane, except under an HDR output mode with two
//! planes: there `frame_end` gives the interface first (sRGB, 8 bits) and
//! the scene second (HDR10 colour space, 10 bits), and the scene is the
//! base, the interface blended over it (`queue::base_plane`).
//!
//! Not read in the title: the blend its own one-plane path uses for the
//! same picture.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const SOURCE: &str = r#"
Texture2D<float4> plane : register(t0);
SamplerState stretch : register(s0);
cbuffer Params : register(b0) {
    float exposure_mul;
    float paper_white_nits;
    uint flags;
    float bar_u_scale;
    float reduction;
};
struct Corner {
    float4 at : SV_Position;
    float2 uv : TEXCOORD0;
};
Corner corner(uint i : SV_VertexID) {
    Corner c;
    c.uv = float2(float(i & 1), float(i >> 1)) * 2.0;
    c.at = float4(c.uv.x * 2.0 - 1.0, 1.0 - c.uv.y * 2.0, 0.0, 1.0);
    return c;
}
float3 pq_to_linear(float3 pq) {
    float3 p = pow(max(pq, 0.0), 1.0 / 78.84375);
    float3 num = max(p - 0.8359375, 0.0);
    float3 den = max(18.8515625 - 18.6875 * p, 1e-6);
    return pow(num / den, 1.0 / 0.1593017578125) * 10000.0;
}
float3 linear_to_pq(float3 nits) {
    float3 y = saturate(nits / 10000.0);
    float3 p = pow(y, 0.1593017578125);
    return pow((0.8359375 + 18.8515625 * p) / (1.0 + 18.6875 * p), 78.84375);
}
float3 srgb_to_linear(float3 v) {
    v = saturate(v);
    return lerp(v / 12.92, pow((v + 0.055) / 1.055, 2.4), step(0.04045, v));
}
float3 linear_to_srgb(float3 v) {
    v = saturate(v);
    return lerp(v * 12.92, 1.055 * pow(max(v, 1e-8), 1.0 / 2.4) - 0.055, step(0.0031308, v));
}
// Yellow-cast reduction (`crate::color_filter`).
float4 correct_scene(Corner c) : SV_Target {
    float4 col = plane.Sample(stretch, c.uv);
    if (reduction > 0.0) {
        bool hdr = (flags & 1u) != 0u;
        bool srgb_view = (flags & 4u) != 0u;
        float3 rgb = hdr ? pq_to_linear(col.rgb) : (srgb_view ? col.rgb : srgb_to_linear(col.rgb));
        // Only the excess shared by red and green is made neutral. The lift
        // of blue is held to 30% of its light, so that saturated yellows stay
        // yellow.
        float lift = reduction * clamp(min(rgb.r, rgb.g) - rgb.b, 0.0, 0.30 * rgb.b);
        // The light added is taken away again, in BT.2020 or BT.709.
        rgb += lift * (float3(0.0, 0.0, 1.0) - (hdr ? 0.0593 : 0.0722));
        if (lift > 0.0 || srgb_view)
            col.rgb = hdr ? linear_to_pq(rgb) : linear_to_srgb(rgb);
    }
    return col;
}
float4 texel(Corner c) : SV_Target {
    // bar_u_scale != 0: a 16:9 interface plane over a native output of
    // another aspect, drawn over the whole width. The plane's 16:9 area is
    // the middle: on a taller output (16:10) its sides are cropped; on a
    // wider one (21:9, 32:9), past it only the rows that are opaque black at
    // both of the plane's edges (a cinematic's bars) go on, so the bars span
    // the output (issue #1266). A row black at one edge only is left out, so
    // a dark texel at one edge cannot paint a line across that side.
    float2 uv = c.uv;
    if (bar_u_scale != 0.0) {
        uv.x = (uv.x - 0.5) * bar_u_scale + 0.5;
    }
    float4 col = plane.Sample(stretch, saturate(uv));
    if (uv.x < 0.0 || uv.x > 1.0) {
        float4 l = plane.SampleLevel(stretch, float2(0.0, uv.y), 0);
        float4 r = plane.SampleLevel(stretch, float2(1.0, uv.y), 0);
        float a = min(l.a, r.a);
        float m = max(max(l.r, max(l.g, l.b)), max(r.r, max(r.g, r.b)));
        if (a < 0.90 || m > 0.03) {
            discard;
        }
        col = float4(0.0, 0.0, 0.0, a);
    }
    // flags & 2: SDR UI plane over HDR10 PQ back buffer
    if ((flags & 2u) != 0u) {
        float3 lin709 = pow(saturate(col.rgb), 2.2);
        float3 lin2020 = float3(
            0.6274039 * lin709.r + 0.3292830 * lin709.g + 0.0433131 * lin709.b,
            0.0690973 * lin709.r + 0.9195404 * lin709.g + 0.0113623 * lin709.b,
            0.0163914 * lin709.r + 0.0880133 * lin709.g + 0.8955953 * lin709.b
        );
        col.rgb = linear_to_pq(lin2020 * paper_white_nits);
        return col;
    }
    if (exposure_mul != 1.0) {
        if ((flags & 1u) != 0u) {
            col.rgb = linear_to_pq(pq_to_linear(col.rgb) * exposure_mul);
        } else {
            float3 lin = pow(max(col.rgb, 0.0), 2.2) * exposure_mul;
            col.rgb = pow(saturate(lin), 1.0 / 2.2);
        }
    }
    return col;
}
"#;

/// Live exposure offset in EV (`CMAC_EXPOSURE`, -2.0 to +2.0, 0.0 = off), stored as f32 bits.
static EXPOSURE_EV: AtomicU32 = AtomicU32::new(0);

/// Sets the live exposure offset in EV (clamped to `-2.0..=2.0`, 0.0 = off).
pub fn ask_exposure(ev: f64) {
    let clamped = if ev.is_finite() { (ev as f32).clamp(-2.0, 2.0) } else { 0.0 };
    EXPOSURE_EV.store(clamped.to_bits(), Ordering::Relaxed);
}

/// Current exposure offset in EV.
pub fn exposure_ev() -> f32 {
    f32::from_bits(EXPOSURE_EV.load(Ordering::Relaxed))
}

/// Whether a non-zero exposure offset is currently active.
pub(crate) fn exposure_active() -> bool {
    exposure_ev().abs() > 1e-4
}

/// Status string for the F10 settings menu.
pub fn exposure_status() -> String {
    let ev = exposure_ev();
    if ev.abs() <= 1e-4 {
        String::new()
    } else {
        let sign_ev = format!("{ev:+.2}");
        let mul = format!("{:.2}", ev.exp2());
        cmac_core::i18n::format("status.exposure_active", &[&sign_ev, &mul])
    }
}

/// Views of planes, in a heap of ours used as a ring: a view lasts until
/// its list has run, and a present records one for each plane it draws.
const VIEWS: u32 = 64;

/// What the planes are drawn with: the heap of their views, the root
/// signature, and a pipeline for each back buffer format and pass kind
/// (`None`: the host refused).
struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    made: Mutex<Vec<(i32, PassKind, Option<ID3D12PipelineState>)>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| match Pass::new(device) {
        Ok(pass) => Some(pass),
        Err(e) => {
            tracing::warn!(error = %e, "present planes: nothing to draw them with, only the first is shown, if it has the window's size");
            None
        }
    })
    .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 1,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND,
        };
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS {
                        ShaderRegister: 0,
                        RegisterSpace: 0,
                        Num32BitValues: 5,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
        ];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderRegister: 0,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        // SAFETY: the description points at the live parameter, range and
        // sampler; the blob's bytes are used before it is dropped; plain
        // heap creation and queries.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                made: Mutex::default(),
            })
        }
    }

    /// The pipeline that draws a layer of `kind` into a target of `format`.
    fn pipeline(&self, device: &ID3D12Device, format: DXGI_FORMAT, kind: PassKind) -> Option<ID3D12PipelineState> {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, pipeline)) = made.iter().find(|m| (m.0, m.1) == (format.0, kind)) {
            return pipeline.clone();
        }
        let pipeline = match self.make(device, format, kind) {
            Ok(pipeline) => Some(pipeline),
            Err(e) => {
                tracing::warn!(error = %e, format = format.0, ?kind, "present planes: no pipeline to draw one, it is not shown");
                None
            }
        };
        made.push((format.0, kind, pipeline.clone()));
        pipeline
    }

    fn make(&self, device: &ID3D12Device, format: DXGI_FORMAT, kind: PassKind) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        // The scene's and the interface's shader has nothing of the correction.
        let entry = if kind == PassKind::Corrected { s!("correct_scene") } else { s!("texel") };
        let ps = crate::host::compile(SOURCE, entry, s!("ps_5_1"))?;
        let blend = kind == PassKind::Overlay;
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blending = D3D12_BLEND_DESC::default();
        blending.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: blend.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
            ..Default::default()
        };
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data through the call.
        unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&vs[..]),
                PS: code(&ps[..]),
                BlendState: blending,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            device.CreateGraphicsPipelineState(&desc)
        }
    }
}

/// Records into `list`, a list of the layer's own, the draw of `plane`
/// over all of `back`: `back` a render target of `size` and `format`,
/// `plane` readable by pixel shaders and viewed as `viewed`; blended over
/// what `back` holds (`blend`) or in place of it. The draw sets the list's
/// descriptor heap, root signature, pipeline, target, viewport, scissor
/// and topology and puts none of them back. False if nothing was drawn.
/// Computes an aspect-preserving viewport inside `buf` (`[buf_w, buf_h]`) for a window
/// client size `win` (`[win_w, win_h]`) so DWM's stretch onto 16:10 (`1920x1200`),
/// 21:9 (`3440x1440`), or 32:9 (`5120x1440`) monitors produces unstretched square pixels
/// with black letterbox/pillarbox bars (Issue #22). Returns `None` when the aspect ratio
/// already matches within 1% (all 16:9 monitors) or when `CMAC_STRETCH=1` is set.
fn aspect_viewport_for(buf: [u32; 2], win: [u32; 2]) -> Option<D3D12_VIEWPORT> {
    if buf[0] == 0 || buf[1] == 0 || win[0] == 0 || win[1] == 0 {
        return None;
    }
    let buf_ar = buf[0] as f32 / buf[1] as f32;
    let win_ar = win[0] as f32 / win[1] as f32;
    if (win_ar - buf_ar).abs() / buf_ar < 0.01 {
        return None;
    }
    let (bw, bh) = (buf[0] as f32, buf[1] as f32);
    let (x, y, w, h) = if win_ar < buf_ar {
        // Taller monitor (e.g. 1920x1200 16:10): letterbox top & bottom.
        let h = bh * (win_ar / buf_ar);
        (0.0, (bh - h) * 0.5, bw, h)
    } else {
        // Wider monitor (e.g. 3440x1440 21:9, 5120x1440 32:9): pillarbox left & right.
        let w = bw * (buf_ar / win_ar);
        ((bw - w) * 0.5, 0.0, w, bh)
    };
    Some(D3D12_VIEWPORT {
        TopLeftX: x,
        TopLeftY: y,
        Width: w,
        Height: h,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    })
}

fn stretch() -> bool {
    static STRETCH: OnceLock<bool> = OnceLock::new();
    *STRETCH.get_or_init(|| std::env::var("CMAC_STRETCH").is_ok_and(|v| v.trim() == "1"))
}

/// Where a picture of size `buf` shows in a window of client size `client`, as
/// `[left, top, width, height]` shares of it: all of it, or what the bars of
/// [`aspect_viewport`] leave.
pub fn picture_area(client: [u32; 2], buf: (u32, u32)) -> [f32; 4] {
    picture_area_for(client, buf, stretch())
}

fn picture_area_for(client: [u32; 2], buf: (u32, u32), stretch: bool) -> [f32; 4] {
    let (bw, bh) = (buf.0 as f32, buf.1 as f32);
    match (!stretch).then(|| aspect_viewport_for([buf.0, buf.1], client)).flatten() {
        Some(v) => [v.TopLeftX / bw, v.TopLeftY / bh, v.Width / bw, v.Height / bh],
        None => [0.0, 0.0, 1.0, 1.0],
    }
}

/// Where the title's interface shows in that window with a native `output`:
/// the picture and, in it, the centred 16:9 when the title lays its interface
/// out on a 16:9 `stage`.
pub fn interface_area(client: [u32; 2], output: (u32, u32), stage: (u32, u32)) -> [f32; 4] {
    interface_area_for(client, output, stage, stretch())
}

fn interface_area_for(client: [u32; 2], output: (u32, u32), stage: (u32, u32), stretch: bool) -> [f32; 4] {
    let mut area = picture_area_for(client, output, stretch);
    if output.1 == 0 || u64::from(stage.0) * 9 != u64::from(stage.1) * 16 {
        return area;
    }
    // The 16:9 interface's width over the output's: under 1 on ultrawide
    // (bars beside it), over 1 on 16:10 (bars above and below).
    let share = output.1 as f32 * 16.0 / 9.0 / output.0 as f32;
    if share < 1.0 {
        area[0] += area[2] * (1.0 - share) * 0.5;
        area[2] *= share;
    } else if share > 1.0 {
        area[1] += area[3] * (1.0 - 1.0 / share) * 0.5;
        area[3] /= share;
    }
    area
}

pub(crate) fn aspect_viewport(buf: [u32; 2]) -> Option<D3D12_VIEWPORT> {
    if stretch() {
        return None;
    }
    let win = crate::host::shown_client_size()?;
    aspect_viewport_for(buf, win)
}

// Upstream #2668 (release/v1.3.1 rc.4, taken 2026-12-10): a cinematic's bars
// go across a native ultrawide output.
/// For a 16:9 interface plane (`plane`, its size) blended over a native
/// output of `size`: the output's width over the width of its 16:9 area,
/// the factor the pass's shader maps the plane's u with when it draws over
/// the whole width. Above 1 (21:9, 32:9) the interface stays in the middle
/// and only its opaque black rows, a cinematic's bars, go on to the sides
/// (issue #1266); below 1 (16:10) the plane's sides are cropped, as the
/// widened viewport this replaces did. 0 (the plane over the whole target)
/// for a 16:9 output, a plane that is not 16:9, or an empty size.
fn interface_u_scale(size: [u32; 2], plane: [u64; 2]) -> f32 {
    if size[0] == 0 || size[1] == 0 || plane[1] == 0 || plane[0] * 9 != plane[1] * 16 {
        return 0.0;
    }
    if u64::from(size[0]) * 9 == u64::from(size[1]) * 16 {
        return 0.0;
    }
    size[0] as f32 / (size[1] as f32 * 16.0 / 9.0)
}

/// Whether the interface plane is mapped with [`interface_u_scale`]: a
/// blended (interface) plane, no HUD layout of the user's, and the back
/// buffer at the native output size cmac chose (`CMAC_RESOLUTION`).
fn maps_interface(blend: bool, hud_layout: bool, native: Option<(u32, u32)>, size: [u32; 2]) -> bool {
    blend && !hud_layout && native == Some((size[0], size[1]))
}

/// What a pipeline of the pass draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PassKind {
    /// In place of what the target holds.
    Scene,
    /// Blended over it.
    Overlay,
    /// The scene with its yellow cast reduced (`crate::color_filter`).
    Corrected,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Layer {
    Scene,
    Overlay,
    /// The reduction, 0 to 1.
    Corrected(f32),
}

impl Layer {
    fn kind(self) -> PassKind {
        match self {
            Self::Scene => PassKind::Scene,
            Self::Overlay => PassKind::Overlay,
            Self::Corrected(_) => PassKind::Corrected,
        }
    }
}

/// Makes the correction's pipeline for targets of `format`, where the swap
/// chain is made. False where the host refused it.
pub(crate) fn warm_corrected(host: &crate::host::Host, format: DXGI_FORMAT) -> bool {
    pass(&host.device).is_some_and(|pass| pass.pipeline(&host.device, format, PassKind::Corrected).is_some())
}

/// [`record`] of the scene with its yellow cast reduced by `strength` (0 to 1),
/// texel for texel into a target of the picture's own size.
// Eight parts, each its own thing, as `record`'s.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_corrected(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    target: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    scene: &ID3D12Resource,
    viewed: DXGI_FORMAT,
    strength: f32,
) -> bool {
    let Some(pass) = pass(&host.device) else { return false };
    let Some(pipeline) = pass.pipeline(&host.device, format, PassKind::Corrected) else { return false };
    let target = host.rtv(0, Some(target), None);
    draw(pass, &host.device, list, &pipeline, target, size, scene, viewed, Layer::Corrected(strength), crate::hdr::hdr_active());
    true
}

// Eight parts, each its own thing (2026-12-07, for the code checker).
#[allow(clippy::too_many_arguments)]
pub(crate) fn record(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    plane: &ID3D12Resource,
    viewed: DXGI_FORMAT,
    blend: bool,
) -> bool {
    let Some(pass) = pass(&host.device) else { return false };
    let layer = if blend { Layer::Overlay } else { Layer::Scene };
    let Some(pipeline) = pass.pipeline(&host.device, format, layer.kind()) else { return false };
    draw(pass, &host.device, list, &pipeline, host.rtv(0, Some(back), None), size, plane, viewed, layer, crate::hdr::hdr_active());
    true
}

// Ten parts: the pass's own beside `record`'s, so that a test can draw with
// one of another device.
#[allow(clippy::too_many_arguments)]
fn draw(
    pass: &Pass,
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    pipeline: &ID3D12PipelineState,
    target: D3D12_CPU_DESCRIPTOR_HANDLE,
    size: [u32; 2],
    plane: &ID3D12Resource,
    viewed: DXGI_FORMAT,
    layer: Layer,
    hdr: bool,
) {
    // (The corrected scene is a picture of ours, not the window.)
    let window_viewport = if matches!(layer, Layer::Corrected(_)) { None } else { aspect_viewport(size) };
    let bars_only = crate::amd_speed::present_bars::on();
    draw_at(pass, device, list, pipeline, target, size, plane, viewed, layer, hdr, window_viewport, bars_only);
}

/// [`draw`] in `window_viewport` (`None`: the whole target), its bars cleared
/// alone (`bars_only`, `CMAC_AMD_PRESENT_BARS`, AMD cards only) or with the
/// whole target, so that a test can draw into bars of its own.
#[allow(clippy::too_many_arguments)]
fn draw_at(
    pass: &Pass,
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    pipeline: &ID3D12PipelineState,
    target: D3D12_CPU_DESCRIPTOR_HANDLE,
    size: [u32; 2],
    plane: &ID3D12Resource,
    viewed: DXGI_FORMAT,
    layer: Layer,
    hdr: bool,
    window_viewport: Option<D3D12_VIEWPORT>,
    bars_only: bool,
) {
    let slot = pass.next.fetch_add(1, Ordering::Relaxed) % VIEWS;
    let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: viewed,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    };
    let cpu = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + (slot * pass.step) as usize };
    let gpu = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) };
    // SAFETY: an open list; a slot of our heap; live resources and objects
    // (the pass's own live as long as the process).
    unsafe {
        device.CreateShaderResourceView(plane, Some(&view), cpu);
        crate::shows::wrote(cpu, Some(plane), "as a pass's view of a plane");
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetGraphicsRootSignature(&pass.root);
        list.SetPipelineState(pipeline);
        list.SetGraphicsRootDescriptorTable(0, gpu);
        let blend = layer == Layer::Overlay;
        let exposure_mul = if layer == Layer::Scene { exposure_ev().exp2() } else { 1.0f32 };
        let paper_white = crate::hdr::paper_white();
        let mut flags: u32 = if hdr && blend {
            2
        } else if hdr {
            1
        } else {
            0
        };
        let mut reduction = 0.0f32;
        if let Layer::Corrected(strength) = layer {
            if matches!(viewed, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB) {
                flags |= 4;
            }
            reduction = strength;
        }
        let vp = window_viewport.unwrap_or(D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: size[0] as f32,
            Height: size[1] as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        });
        let mut bar_u_scale = 0.0f32;
        if maps_interface(blend, crate::hud_layout::active(), cmac_core::NATIVE_OUTPUT.get().copied(), size) {
            let source = plane.GetDesc();
            bar_u_scale = interface_u_scale(size, [source.Width, u64::from(source.Height)]);
        }
        let constants = [exposure_mul.to_bits(), paper_white.to_bits(), flags, bar_u_scale.to_bits(), reduction.to_bits()];
        list.SetGraphicsRoot32BitConstants(1, constants.len() as u32, constants.as_ptr().cast(), 0);
        if !blend && let Some(window) = window_viewport {
            clear_bars(list, target, size, &window, bars_only);
        }
        list.OMSetRenderTargets(1, Some(&target), false, None);
        list.RSSetViewports(&[vp]);
        list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: size[0] as i32, bottom: size[1] as i32 }]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
        list.DrawInstanced(3, 1, 0, 0);
    }
}

/// The black around a picture drawn in `window` (a viewport with bars) on a
/// target of `size`: the whole target as before, or with `bars_only` (AMD
/// cards only, `crate::amd_speed::present_bars`) the bars alone, which the
/// draw does not write. With the AMD counters on, the present's copy layer
/// is split at the clear so its card time is priced on its own.
fn clear_bars(list: &ID3D12GraphicsCommandList, target: D3D12_CPU_DESCRIPTOR_HANDLE, size: [u32; 2], window: &D3D12_VIEWPORT, bars_only: bool) {
    use crate::amd_speed::present_bars as bars;
    let split = bars::split_on();
    if split {
        crate::cardzones::layer_mark(list, bars::CLEAR_ROW);
    }
    let rects = bars_only
        .then(|| bars::bars(size, [window.TopLeftX, window.TopLeftY, window.Width, window.Height]))
        .flatten();
    // SAFETY: an open list and a live view of a render target.
    unsafe {
        match &rects {
            Some(r) => {
                let rects = r.map(|[left, top, right, bottom]| RECT { left, top, right, bottom });
                list.ClearRenderTargetView(target, &[0.0, 0.0, 0.0, 1.0], Some(&rects));
            }
            None => list.ClearRenderTargetView(target, &[0.0, 0.0, 0.0, 1.0], None),
        }
    }
    if split {
        crate::cardzones::layer_mark(list, bars::AFTER_ROW);
    }
    bars::cleared(rects.as_ref().map(bars::pixels));
}

/// The planes' tests on Windows' software device (WARP) one at a time: two of them drawing through `draw_at` at
/// once crashed the test process (an access violation, 23 of 60 parallel runs; 2026-12-30). Tests only.
#[cfg(all(test, windows))]
static WARP_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(all(test, windows))]
#[path = "planes/pixel_tests.rs"]
mod pixel_tests;

#[cfg(all(test, windows))]
#[path = "planes/bars_tests.rs"]
mod bars_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5)
    }

    #[test]
    fn the_interface_area_of_a_native_output() {
        let centred = (3840, 2160);
        // 32:9 and 21:9, a 16:9 stage: the middle 2560 of 5120 and of 3440.
        assert!(near(interface_area_for([5120, 1440], (5120, 1440), centred, false), [0.25, 0.0, 0.5, 1.0]));
        assert!(near(
            interface_area_for([3440, 1440], (3440, 1440), centred, false),
            [440.0 / 3440.0, 0.0, 2560.0 / 3440.0, 1.0]
        ));
        // Screen edges: the stage has the output's aspect.
        assert!(near(interface_area_for([5120, 1440], (5120, 1440), (7680, 2160), false), [0.0, 0.0, 1.0, 1.0]));
        assert!(near(interface_area_for([3440, 1440], (3440, 1440), (5160, 2160), false), [0.0, 0.0, 1.0, 1.0]));
        // 16:10: bars above and below.
        assert!(near(interface_area_for([1920, 1200], (1920, 1200), centred, false), [0.0, 0.05, 1.0, 0.9]));
        // 16:9 is the whole window.
        assert!(near(interface_area_for([2560, 1440], (2560, 1440), centred, false), [0.0, 0.0, 1.0, 1.0]));
        // A 21:9 picture with bars in a 32:9 window.
        assert!(near(interface_area_for([5120, 1440], (3440, 1440), centred, false), [0.25, 0.0, 0.5, 1.0]));
    }

    #[test]
    fn the_picture_area_leaves_out_the_bars() {
        let buf = (3840, 2160);
        assert!(near(picture_area_for([5120, 1440], buf, false), [0.25, 0.0, 0.5, 1.0]));
        assert!(near(picture_area_for([1920, 1200], buf, false), [0.0, 0.05, 1.0, 0.9]));
        assert!(near(picture_area_for([5120, 1440], buf, true), [0.0, 0.0, 1.0, 1.0]));
    }

    #[test]
    fn interface_u_scale_widens_only_past_16_9() {
        // 32:9 and 21:9 native outputs: the 16:9 plane is the middle part.
        assert_eq!(interface_u_scale([5120, 1440], [3840, 2160]), 2.0);
        assert!((interface_u_scale([3440, 1440], [3840, 2160]) - 3440.0 / 2560.0).abs() < 1e-6);
        // 16:9 outputs keep the plane over the whole target.
        assert_eq!(interface_u_scale([3840, 2160], [3840, 2160]), 0.0);
        assert_eq!(interface_u_scale([2560, 1440], [3840, 2160]), 0.0);
        // A 16:10 output crops the plane's sides, as the widened viewport did.
        assert!((interface_u_scale([1920, 1200], [3840, 2160]) - 0.9).abs() < 1e-6);
        assert!((interface_u_scale([2560, 1600], [3840, 2160]) - 0.9).abs() < 1e-6);
        // A plane that is not 16:9, or an empty size, is left alone.
        assert_eq!(interface_u_scale([5120, 1440], [5120, 1440]), 0.0);
        assert_eq!(interface_u_scale([5120, 1440], [0, 0]), 0.0);
        assert_eq!(interface_u_scale([0, 0], [3840, 2160]), 0.0);
    }

    #[test]
    fn maps_interface_only_for_the_blended_plane_at_the_native_output() {
        let native = Some((5120, 1440));
        assert!(maps_interface(true, false, native, [5120, 1440]));
        // the scene plane, a HUD layout of the user's, no native output, or
        // a back buffer of another size (a resize in flight) is left alone
        assert!(!maps_interface(false, false, native, [5120, 1440]));
        assert!(!maps_interface(true, true, native, [5120, 1440]));
        assert!(!maps_interface(true, false, None, [5120, 1440]));
        assert!(!maps_interface(true, false, native, [3440, 1440]));
    }

    #[test]
    fn aspect_viewport_matches_16_9_and_letterboxes_16_10_and_21_9() {
        assert!(aspect_viewport_for([3840, 2160], [1920, 1080]).is_none());
        assert!(aspect_viewport_for([3840, 2160], [2560, 1440]).is_none());
        // 1920x1200 (16:10): letterboxed vertically so displayed image is 1920x1080
        let vp = aspect_viewport_for([3840, 2160], [1920, 1200]).unwrap();
        assert_eq!(vp.TopLeftX, 0.0);
        assert!((vp.Height - 1944.0).abs() < 0.5);
        assert!((vp.TopLeftY - 108.0).abs() < 0.5);
        // 3440x1440 (21:9): pillarboxed horizontally so displayed image is 2560x1440
        let uw = aspect_viewport_for([3840, 2160], [3440, 1440]).unwrap();
        assert_eq!(uw.TopLeftY, 0.0);
        assert!((uw.Width - 2857.67).abs() < 1.0);
    }

    #[test]
    fn aspect_viewport_fills_a_native_32_10_window() {
        assert!(aspect_viewport_for([3840, 1200], [3840, 1200]).is_none());
    }
}
