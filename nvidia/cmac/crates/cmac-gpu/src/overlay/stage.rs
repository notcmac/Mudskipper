//! A panel that moves on the card (2026-12-22, the F1 menu's drawers and F3's card).
//!
//! The painters of the overlay draw with the processor. That is right for text, and wrong for
//! motion: a menu that slides would be painted and sent again at every present. Here a picture is
//! painted once and *staged*: at each present its owner says where its parts stand
//! ([`Part`]), and the card draws them there. So the F1 menu's drawer slides, its focus outline
//! glides and F3's card unrolls at whatever rate the picture is shown at, with nothing painted
//! and nothing sent while they do.
//!
//! Four things are drawn, each by one triangle inside a scissor box:
//!
//! - a [`Piece`] of a painted picture, at any place, whole pixels or between them, as large as it
//!   was painted or not. An owner has up to [`SHEETS`] pictures: the F1 menu's own, the page that
//!   slides over it (the achievements) and an opened one's medal, which come and go with that page;
//! - a [`Pane`] of frosted glass: the game's picture under a box blurred and dimmed, with a soft
//!   shadow around it;
//! - a [`Shape`], a rounded box with a fill, an outline and a light around it (the focus
//!   outline);
//! - a [`Plot`], a line of frame times that is newer at every present (F3's graph).
//!
//! Everything it takes is made with the swap chain ([`warm`]): the shaders, the pipelines for the
//! back buffer's format. Nothing is made in play but plain buffers, when a menu opens, and those
//! go again when it closes. While no panel shows none of this runs.
//!
//! The idea of a menu whose moving parts are drawn by the card at each present, and of blurred
//! glass under it, is LARP More Better's (v0.8.1, commit 82a3657, GPL-3.0-or-later:
//! `crates/larp-ingame-ui/src/{paint,blur}.rs`, whose drawer slides over a blurred game). No code
//! of it is here: that one draws primitives through a glyph atlas, this one stages a picture.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

use crate::host::transition;

/// A box in pixels: left, top, right, bottom.
pub type Rect = [f32; 4];
/// A colour as shown and how solid it is, each 0 to 1.
pub type Ink = [f32; 4];

/// How many pictures one owner can have at once.
pub const SHEETS: usize = 3;

/// A part of a painted picture and where it stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    /// Which of the owner's pictures it is of.
    pub of: usize,
    /// The part, in the picture's pixels.
    pub from: Rect,
    /// Where its top left corner stands on the output; between two pixels it is drawn between
    /// them, so slow motion does not step.
    pub to: [f32; 2],
    /// How large it is drawn: 1 as it was painted (down to about a half without speckles).
    pub by: f32,
    /// Nothing of it is drawn outside this box of the output.
    pub clip: Rect,
    pub alpha: f32,
}

/// Frosted glass: the game's picture under `frame`, blurred.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pane {
    pub frame: Rect,
    pub radius: f32,
    pub clip: Rect,
    pub alpha: f32,
    /// How bright the game shows through (1: as it is).
    pub dim: f32,
    /// How far the shadow around it reaches, and how dark it is at the edge.
    pub shadow: (f32, f32),
    /// Whether the game is blurred under it. Without, only the shadow is drawn.
    pub blur: bool,
}

/// A rounded box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub frame: Rect,
    pub radius: f32,
    pub clip: Rect,
    pub alpha: f32,
    /// The fill at one end and at the other, from left to right, or from top to bottom (`down`).
    pub fill: [Ink; 2],
    pub down: bool,
    pub line: Ink,
    /// How thick the outline is, inside the edge.
    pub width: f32,
    pub glow: Ink,
    /// How far the light around it reaches.
    pub reach: f32,
}

/// A line through the title's last frame times (`super::stats::newest`), the newest at the right
/// edge. The times are read as it is drawn, so it is as new as the present.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plot {
    pub frame: Rect,
    pub clip: Rect,
    pub alpha: f32,
    /// How many of them the frame's width shows.
    pub across: f32,
    /// The values at the frame's bottom and top, and the one from which on it is a spike.
    pub range: (f32, f32),
    pub spike: f32,
    pub line: Ink,
    pub hot: Ink,
    /// How thick the line is.
    pub width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Pane(Pane),
    Piece(Piece),
    Shape(Shape),
    Plot(Plot),
}

impl Part {
    /// The same part drawn only inside `clip` too.
    pub fn within(mut self, clip: Rect) -> Self {
        let c = match &mut self {
            Part::Pane(p) => &mut p.clip,
            Part::Piece(p) => &mut p.clip,
            Part::Shape(p) => &mut p.clip,
            Part::Plot(p) => &mut p.clip,
        };
        *c = meet(*c, clip);
        self
    }

    /// The same part moved.
    pub fn moved(mut self, by: [f32; 2]) -> Self {
        let shift = |r: &mut Rect| {
            r[0] += by[0];
            r[1] += by[1];
            r[2] += by[0];
            r[3] += by[1];
        };
        match &mut self {
            Part::Pane(p) => shift(&mut p.frame),
            Part::Piece(p) => {
                p.to[0] += by[0];
                p.to[1] += by[1];
            }
            Part::Shape(p) => shift(&mut p.frame),
            Part::Plot(p) => shift(&mut p.frame),
        }
        self
    }

    /// The same part at `by` of its strength.
    pub fn faded(mut self, by: f32) -> Self {
        let a = match &mut self {
            Part::Pane(p) => &mut p.alpha,
            Part::Piece(p) => &mut p.alpha,
            Part::Shape(p) => &mut p.alpha,
            Part::Plot(p) => &mut p.alpha,
        };
        *a *= by;
        self
    }

    /// The box of the output it can touch.
    fn reach(&self) -> Rect {
        let (r, by) = match self {
            Part::Pane(p) => (p.frame, p.shadow.0 * 1.25),
            Part::Piece(p) => ([p.to[0], p.to[1], p.to[0] + (p.from[2] - p.from[0]) * p.by, p.to[1] + (p.from[3] - p.from[1]) * p.by], 0.0),
            Part::Shape(p) => (p.frame, p.reach),
            Part::Plot(p) => (p.frame, p.width),
        };
        let clip = match self {
            Part::Pane(p) => p.clip,
            Part::Piece(p) => p.clip,
            Part::Shape(p) => p.clip,
            Part::Plot(p) => p.clip,
        };
        meet([r[0] - by - 1.0, r[1] - by - 1.0, r[2] + by + 1.0, r[3] + by + 1.0], clip)
    }

    fn alpha(&self) -> f32 {
        match self {
            Part::Pane(p) => p.alpha,
            Part::Piece(p) => p.alpha,
            Part::Shape(p) => p.alpha,
            Part::Plot(p) => p.alpha,
        }
    }
}

fn meet(a: Rect, b: Rect) -> Rect {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

/// What changed in a picture given again: which one, its size, its pixels (rows top to bottom,
/// straight alpha), and the boxes that differ from the last one given, or none for all of it. One
/// of no size at all is not needed any more: its memory is let go.
pub type Put<'a> = &'a mut dyn FnMut(usize, (u32, u32), &[[u8; 4]], Option<&[[u32; 4]]>);

/// The owner of a staged picture.
pub trait Staged: Send + Sync {
    /// Asked at every present for an output of this size. `fresh` says of each of its pictures
    /// that the overlay does not have it (yet, or any more), so that it has to be `put` whole for
    /// its pieces to show. Gives the parts to draw, back to front, or none once it is over and is
    /// to be taken away.
    fn step(&self, output: (u32, u32), fresh: [bool; SHEETS], put: Put) -> Option<Vec<Part>>;
}

// ---------------------------------------------------------------- the card's programs

/// How many of the constants are the same for every program ([`Surface::words`]).
const COMMON: usize = 8;
const WORDS: usize = 32;

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=32, b0), SRV(t0)"
cbuffer Set : register(b0) {
    float2 centre; float2 squeeze; uint linear_light; uint pq; float paper_white; float alpha;
    float4 a; float4 b; float4 c; float4 d; float4 e; float4 g;
};
ByteAddressBuffer data : register(t0);

static const float PQ_M1 = 0.1593017578125, PQ_M2 = 78.84375;
static const float PQ_C1 = 0.8359375, PQ_C2 = 18.8515625, PQ_C3 = 18.6875;
static const float3x3 BT709_TO_BT2020 = {
    0.6274039, 0.3292830, 0.0433131,
    0.0690973, 0.9195404, 0.0113623,
    0.0163914, 0.0880133, 0.8955953,
};

// A colour as shown, as the back buffer holds it.
float3 held(float3 v) {
    if (linear_light != 0) {
        v = lerp(pow((v + 0.055) / 1.055, 2.4), v / 12.92, step(v, 0.04045));
    }
    if (pq != 0) {
        v = mul(BT709_TO_BT2020, pow(v, 2.2)) * (paper_white / 10000.0);
        float3 q = pow(saturate(v), PQ_M1);
        v = pow((PQ_C1 + PQ_C2 * q) / (1 + PQ_C3 * q), PQ_M2);
    }
    return v;
}

// A pixel of the output before the window's stretch is made up for.
float2 virtual_place(float2 at) {
    return (at - centre) / squeeze + centre;
}

// How far `p` is outside a rounded box.
float edge(float2 p, float4 box, float r) {
    float2 q = abs(p - (box.xy + box.zw) * 0.5) - (box.zw - box.xy) * 0.5 + r;
    return length(max(q, 0)) + min(max(q.x, q.y), 0) - r;
}

[RootSignature(RS)]
float4 corner(uint i : SV_VertexID) : SV_Position {
    return float4(float(i & 1) * 4.0 - 1.0, float(i >> 1) * 4.0 - 1.0, 0.0, 1.0);
}

// ---- a part of a picture. a: the part; b.xy: where it stands; b.z: the rows' pitch; b.w: how
// large it is drawn.
float4 texel(int2 p) {
    int2 q = clamp(p, int2(a.xy), int2(a.zw) - 1);
    uint w = data.Load(q.y * asuint(b.z) + q.x * 4);
    float4 t = float4(w & 255, (w >> 8) & 255, (w >> 16) & 255, w >> 24) / 255.0;
    t.rgb *= t.a;
    return all(q == p) ? t : float4(0, 0, 0, 0);
}
float4 between(float2 p) {
    p -= 0.5;
    float2 base = floor(p);
    float2 t = p - base;
    int2 i = int2(base);
    if (all(t < 0.002)) return texel(i);
    return lerp(lerp(texel(i), texel(i + int2(1, 0)), t.x), lerp(texel(i + int2(0, 1)), texel(i + int2(1, 1)), t.x), t.y);
}
[RootSignature(RS)]
float4 piece(float4 at : SV_Position) : SV_Target {
    float2 p = (virtual_place(at.xy) - b.xy) / b.w + a.xy;
    float4 v;
    float2 each = 1.0 / (squeeze * b.w);
    if (any(each > 1.005)) {
        // Drawn smaller than it was painted: the mean of what the pixel covers.
        float2 h = 0.25 * each;
        v = (between(p - h) + between(p + float2(h.x, -h.y)) + between(p + float2(-h.x, h.y)) + between(p + h)) * 0.25;
    } else {
        v = between(p);
    }
    return float4(held(v.rgb / max(v.a, 0.0001)), v.a * alpha);
}

// ---- glass. a: the box; b: radius, shadow's reach, its strength, how bright;
// c: the blurred picture's place, how many pixels one of its is, whether there is one; d.xy: its size.
float3 frost(int2 p) {
    int2 q = clamp(p, int2(0, 0), int2(asuint(d.xy)) - 1);
    uint2 w = data.Load2((q.y * asuint(d.x) + q.x) * 8);
    return float3(f16tof32(w.x), f16tof32(w.x >> 16), f16tof32(w.y));
}
[RootSignature(RS)]
float4 pane(float4 at : SV_Position) : SV_Target {
    float2 o = virtual_place(at.xy);
    float cover = saturate(0.5 - edge(o, a, b.x));
    float out_by = max(edge(o - float2(0, b.y * 0.22), a, b.x), 0);
    float dark = saturate(1 - out_by / max(b.y, 1));
    dark = dark * dark * b.z * (1 - cover);
    float3 v = 0;
    [branch] if (c.w > 0 && cover > 0) {
        float2 p = (at.xy - c.xy) / c.z - 0.5;
        float2 base = floor(p);
        float2 t = p - base;
        int2 i = int2(base);
        v = lerp(lerp(frost(i), frost(i + int2(1, 0)), t.x), lerp(frost(i + int2(0, 1)), frost(i + int2(1, 1)), t.x), t.y);
        // A little richer in colour than the game: what a blur takes away.
        float grey = dot(v, float3(0.2126, 0.7152, 0.0722));
        v = max(lerp(grey.xxx, v, 1.18), 0);
        v *= linear_light != 0 ? pow(b.w, 2.2) : pq != 0 ? lerp(1.0, b.w, 0.4) : b.w;
    } else {
        cover = 0;
    }
    float all_of = cover + dark;
    return float4(v * cover / max(all_of, 0.0001), all_of * alpha);
}

// ---- a rounded box. a: the box; b, c: its fill at either end; d: the outline; e: the light;
// g: radius, the outline's width, the light's reach, whether the fill runs down.
[RootSignature(RS)]
float4 shape(float4 at : SV_Position) : SV_Target {
    float2 o = virtual_place(at.xy);
    float off = edge(o, a, g.x);
    float cover = saturate(0.5 - off);
    float ring = cover - saturate(0.5 - off - g.y);
    float2 along = saturate((o - a.xy) / max(a.zw - a.xy, 1));
    float4 fill = lerp(b, c, g.w > 0 ? along.y : along.x);
    float fa = fill.a * cover, la = d.a * ring;
    float4 v = float4(fill.rgb * fa * (1 - la) + d.rgb * la, fa * (1 - la) + la);
    float light = g.z > 0 ? saturate(1 - max(off, 0) / g.z) : 0;
    light = light * light * e.a * (1 - cover);
    v += float4(e.rgb * light, light);
    return float4(held(v.rgb / max(v.a, 0.0001)), v.a * alpha);
}

// ---- a line through values. a: the frame; b: first, how many, how many across, the shift;
// c: bottom, top, spike, the line's width; d: the line; e: a spike.
float value(int i) {
    return asfloat(data.Load((int(asuint(b.x)) + clamp(i, 0, int(asuint(b.y)) - 1)) * 4));
}
float level(float v) {
    return a.w - saturate((v - c.x) / max(c.y - c.x, 0.0001)) * (a.w - a.y);
}
float from_line(float2 p, float2 q, float2 r) {
    float2 pq_ = r - q;
    float t = saturate(dot(p - q, pq_) / max(dot(pq_, pq_), 0.000001));
    return length(p - q - pq_ * t);
}
[RootSignature(RS)]
float4 plot(float4 at : SV_Position) : SV_Target {
    float2 o = virtual_place(at.xy);
    float each = (a.z - a.x) / max(b.z, 1);
    int many = int(asuint(b.y));
    // Which value stands at this pixel: the newest at the right edge, moved in by the shift.
    float u = float(many - 1) - (a.z - o.x) / each + b.w;
    int near = int(floor(u));
    float off = 1000000, hot = 0;
    for (int i = near - 1; i <= near + 1; i++) {
        if (i < 0 || i + 1 >= many) continue;
        float v0 = value(i), v1 = value(i + 1);
        float x0 = a.z - (float(many - 1 - i) + b.w) * each;
        float this_off = from_line(o, float2(x0, level(v0)), float2(x0 + each, level(v1)));
        if (this_off < off) { off = this_off; }
        if (max(v0, v1) >= c.z) { hot = max(hot, saturate(1 - abs(u - (v1 > v0 ? i + 1 : i)) * 0.5)); }
    }
    float inked = saturate(c.w * 0.5 + 0.5 - off);
    // Under the line a tint that thins out towards the bottom.
    float under = 0;
    if (u >= 0 && u <= float(many - 1)) {
        float y = level(lerp(value(near), value(near + 1), u - floor(u)));
        under = o.y > y ? saturate((a.w - o.y) / max(a.w - a.y, 1)) * 0.28 + 0.03 : 0;
    }
    float3 tone = lerp(d.rgb, e.rgb, hot);
    float strong = max(inked * d.a, under * d.a);
    // The oldest fade out at the left.
    strong *= saturate((o.x - a.x) / max((a.z - a.x) * 0.12, 1));
    return float4(held(tone), strong * alpha);
}
"#;

/// The blur: the game's picture made small, then blurred across and down. Buffers in, buffers
/// out, so that no descriptor heap is needed on the presents' lists.
const FROST: &str = r#"
#define RS "RootConstants(num32BitConstants=8, b0), SRV(t0), UAV(u0)"
cbuffer Set : register(b0) { uint2 from; uint pitch; uint kind; uint2 small; uint factor; float sigma; };
ByteAddressBuffer data : register(t0);
RWByteAddressBuffer made : register(u0);

float3 pixel(uint2 p) {
    p = min(p, from - 1);
    [branch] if (kind == 3) {
        uint2 w = data.Load2(p.y * pitch + p.x * 8);
        // (What is brighter than this would be a lamp through the glass.)
        return clamp(float3(f16tof32(w.x), f16tof32(w.x >> 16), f16tof32(w.y)), 0.0, 4.0);
    }
    uint w = data.Load(p.y * pitch + p.x * 4);
    if (kind == 2) return float3(w & 1023, (w >> 10) & 1023, (w >> 20) & 1023) / 1023.0;
    float3 v = float3(w & 255, (w >> 8) & 255, (w >> 16) & 255) / 255.0;
    return kind == 1 ? v.bgr : v;
}
void keep(uint2 p, float3 v) {
    made.Store2((p.y * small.x + p.x) * 8, uint2(f32tof16(v.r) | f32tof16(v.g) << 16, f32tof16(v.b)));
}
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void shrink(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= small)) return;
    float3 sum = 0;
    for (uint y = 0; y < factor; y++)
        for (uint x = 0; x < factor; x++)
            sum += pixel(id.xy * factor + uint2(x, y));
    keep(id.xy, sum / float(factor * factor));
}
float3 kept(int2 p) {
    p = clamp(p, int2(0, 0), int2(small) - 1);
    uint2 w = data.Load2((p.y * small.x + p.x) * 8);
    return float3(f16tof32(w.x), f16tof32(w.x >> 16), f16tof32(w.y));
}
void blur(uint3 id, int2 step_by) {
    if (any(id.xy >= small)) return;
    float3 sum = 0;
    float total = 0;
    int r = int(ceil(sigma * 2.5));
    for (int i = -r; i <= r; i++) {
        float w = exp(-float(i * i) / (2 * sigma * sigma));
        sum += kept(int2(id.xy) + step_by * i) * w;
        total += w;
    }
    keep(id.xy, sum / total);
}
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void across(uint3 id : SV_DispatchThreadID) { blur(id, int2(1, 0)); }
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void down(uint3 id : SV_DispatchThreadID) { blur(id, int2(0, 1)); }
"#;

/// The programs that draw a part each, in [`Programs::draw`]'s order.
const DRAWS: usize = 4;

pub(crate) struct Programs {
    root: ID3D12RootSignature,
    vs: Vec<u8>,
    ps: [Vec<u8>; DRAWS],
    /// Per back-buffer format: the drawing pipelines, or none where they could not be made.
    draw: Mutex<Vec<(i32, Option<[ID3D12PipelineState; DRAWS]>)>>,
    /// The blur's root signature and its three steps.
    frost: Option<(ID3D12RootSignature, [ID3D12PipelineState; 3])>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Programs {}
// SAFETY: as above.
unsafe impl Sync for Programs {}

fn code(bytes: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() }
}

fn frost_of(device: &ID3D12Device) -> windows::core::Result<(ID3D12RootSignature, [ID3D12PipelineState; 3])> {
    let made: Vec<Vec<u8>> = [s!("shrink"), s!("across"), s!("down")]
        .into_iter()
        .map(|entry| crate::host::compile(FROST, entry, s!("cs_5_1")))
        .collect::<windows::core::Result<_>>()?;
    // SAFETY: the root signature is inside the shader.
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &made[0][..])? };
    let one = |cs: &[u8]| {
        // SAFETY: the description points at live data and never releases its pointer.
        unsafe {
            device.CreateComputePipelineState::<ID3D12PipelineState>(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: code(cs),
                ..Default::default()
            })
        }
    };
    let steps = [one(&made[0])?, one(&made[1])?, one(&made[2])?];
    Ok((root, steps))
}

impl Programs {
    fn make(device: &ID3D12Device) -> windows::core::Result<Self> {
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        let ps = |entry| crate::host::compile(SOURCE, entry, s!("ps_5_1"));
        let ps = [ps(s!("piece"))?, ps(s!("pane"))?, ps(s!("shape"))?, ps(s!("plot"))?];
        // SAFETY: the root signature is inside the shader.
        let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &ps[0][..])? };
        let frost = frost_of(device).inspect_err(|e| tracing::warn!(error = %e, "overlay: no blur, the menu's glass is clear")).ok();
        Ok(Self { root, vs, ps, draw: Mutex::default(), frost })
    }

    /// The pipelines for a back buffer of `format`, made the first time it is asked for.
    fn draw(&self, device: &ID3D12Device, format: DXGI_FORMAT) -> Option<[ID3D12PipelineState; DRAWS]> {
        let mut made = self.draw.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, p)) = made.iter().find(|m| m.0 == format.0) {
            return p.clone();
        }
        let mut blend = D3D12_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D12_BLEND_SRC_ALPHA,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ZERO,
            DestBlendAlpha: D3D12_BLEND_ONE,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            RenderTargetWriteMask: 0x7,
            ..Default::default()
        };
        let mut formats = [DXGI_FORMAT(0); 8];
        formats[0] = format;
        let one = |ps: &[u8]| {
            // SAFETY: the description points at live data and never releases its pointer.
            unsafe {
                let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&self.root),
                    VS: code(&self.vs),
                    PS: code(ps),
                    BlendState: blend,
                    SampleMask: u32::MAX,
                    RasterizerState: D3D12_RASTERIZER_DESC {
                        FillMode: D3D12_FILL_MODE_SOLID,
                        CullMode: D3D12_CULL_MODE_NONE,
                        DepthClipEnable: true.into(),
                        ..Default::default()
                    },
                    PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                    NumRenderTargets: 1,
                    RTVFormats: formats,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..Default::default()
                };
                device.CreateGraphicsPipelineState::<ID3D12PipelineState>(&desc)
            }
        };
        let all = (|| Ok::<_, windows::core::Error>([one(&self.ps[0])?, one(&self.ps[1])?, one(&self.ps[2])?, one(&self.ps[3])?]))()
            .inspect_err(|e| tracing::warn!(error = %e, format = format.0, "overlay: no staged pipelines for this format"))
            .ok();
        made.push((format.0, all.clone()));
        all
    }
}

/// What the stage takes of the engine: a device, a view to draw into, memory to send from.
pub(crate) trait Card {
    fn device(&self) -> &ID3D12Device;
    fn view(&self, back: &ID3D12Resource) -> D3D12_CPU_DESCRIPTOR_HANDLE;
    fn upload(&self, size: u64) -> Option<(ID3D12Resource, *mut u8)>;
    fn programs(&self) -> Option<&Programs>;
}

impl Card for crate::host::Host {
    fn device(&self) -> &ID3D12Device {
        &self.device
    }

    fn view(&self, back: &ID3D12Resource) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        self.rtv(0, Some(back), None)
    }

    fn upload(&self, size: u64) -> Option<(ID3D12Resource, *mut u8)> {
        self.upload_buffer(crate::hostmem::Pool::Upload, size)
    }

    fn programs(&self) -> Option<&Programs> {
        static MADE: OnceLock<Option<Programs>> = OnceLock::new();
        MADE.get_or_init(|| {
            Programs::make(&self.device).inspect_err(|e| tracing::warn!(error = %e, "overlay: no stage, the menu does not move")).ok()
        })
        .as_ref()
    }
}

/// Whether pictures can be staged over the back buffer in use: 0 not known yet, 1 yes, 2 no.
static CAN: AtomicU8 = AtomicU8::new(0);

/// Makes ready what staging takes over a back buffer of `format`, with the swap chain.
pub(super) fn warm(host: &crate::host::Host, format: DXGI_FORMAT) {
    let can = super::blend::takes(format) && host.programs().is_some_and(|p| p.draw(&host.device, format).is_some());
    CAN.store(if can { 1 } else { 2 }, Ordering::Relaxed);
}

/// Whether a staged picture can be shown; before the swap chain is made nobody knows, and it is
/// taken to.
pub fn possible() -> bool {
    CAN.load(Ordering::Relaxed) != 2
}

// ---------------------------------------------------------------- drawing

/// The back buffer drawn into, and how its pixels are to be written.
pub(crate) struct Surface<'a> {
    pub(crate) list: &'a ID3D12GraphicsCommandList,
    /// In the copy-destination state, and left so.
    pub(crate) back: &'a ID3D12Resource,
    pub(crate) format: DXGI_FORMAT,
    pub(crate) size: (u32, u32),
    /// How much narrower and lower everything is drawn (`super::squeeze_of`, 1 for not).
    pub(crate) squeeze: (f32, f32),
    pub(crate) pq: bool,
    pub(crate) paper_white: f32,
}

impl Surface<'_> {
    pub(super) fn centre(&self) -> [f32; 2] {
        // (Whole, so that at rest a picture's pixels fall on the output's.)
        [(self.size.0 / 2) as f32, (self.size.1 / 2) as f32]
    }

    /// A box of the output as staged, in the back buffer's pixels.
    pub(super) fn real(&self, r: Rect) -> Rect {
        let c = self.centre();
        let x = |v: f32| (v - c[0]) * self.squeeze.0 + c[0];
        let y = |v: f32| (v - c[1]) * self.squeeze.1 + c[1];
        [x(r[0]), y(r[1]), x(r[2]), y(r[3])]
    }

    fn scissor(&self, r: Rect) -> Option<RECT> {
        let r = self.real(r);
        let rect = RECT {
            left: r[0].floor().clamp(0.0, self.size.0 as f32) as i32,
            top: r[1].floor().clamp(0.0, self.size.1 as f32) as i32,
            right: r[2].ceil().clamp(0.0, self.size.0 as f32) as i32,
            bottom: r[3].ceil().clamp(0.0, self.size.1 as f32) as i32,
        };
        (rect.left < rect.right && rect.top < rect.bottom).then_some(rect)
    }

    fn words(&self, alpha: f32) -> [u32; WORDS] {
        let mut w = [0u32; WORDS];
        let c = self.centre();
        w[0] = c[0].to_bits();
        w[1] = c[1].to_bits();
        w[2] = self.squeeze.0.to_bits();
        w[3] = self.squeeze.1.to_bits();
        w[4] = u32::from(self.format == DXGI_FORMAT_R16G16B16A16_FLOAT);
        w[5] = u32::from(self.pq);
        w[6] = self.paper_white.to_bits();
        w[7] = alpha.clamp(0.0, 1.0).to_bits();
        w
    }
}

/// The game's picture blurred for one present: which part of the output, how small it was made,
/// and the buffers it is in.
struct Frost {
    room: Arc<Room>,
    left: u32,
    top: u32,
    small: (u32, u32),
    factor: u32,
}

/// The memory one present's blur takes: the picture as copied and the two small ones.
struct Room {
    raw: ID3D12Resource,
    small: [ID3D12Resource; 2],
    raw_size: u64,
    small_size: u64,
}
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Room {}
// SAFETY: as above.
unsafe impl Sync for Room {}

fn on_card(device: &ID3D12Device, size: u64, written: bool) -> Option<ID3D12Resource> {
    crate::made::at("menu glass buffer", size);
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if written { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain committed buffer; the out pointer is ours.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made) }
        .inspect_err(|e| tracing::debug!(error = %e, size, "overlay: no buffer for the glass"))
        .ok()?;
    made
}

fn pixel_kind(format: DXGI_FORMAT) -> Option<(u32, u32)> {
    // (What the blur reads it as, and its bytes a pixel.)
    Some(match format {
        DXGI_FORMAT_R8G8B8A8_UNORM => (0, 4),
        DXGI_FORMAT_B8G8R8A8_UNORM => (1, 4),
        DXGI_FORMAT_R10G10B10A2_UNORM => (2, 4),
        DXGI_FORMAT_R16G16B16A16_FLOAT => (3, 8),
        _ => return None,
    })
}

/// Blurs the game's picture under `around` (a box of the output as staged). The back buffer is a
/// copy destination before and after.
fn frost(card: &dyn Card, programs: &Programs, to: &Surface, around: Rect, rooms: &mut Vec<Arc<Room>>) -> Option<Frost> {
    let (root, steps) = programs.frost.as_ref()?;
    let (kind, bytes) = pixel_kind(to.format)?;
    let k = (to.size.1 as f32 / 1080.0).max(0.5);
    // As many small pixels on every output, so that the glass looks the same and costs about the
    // same on each.
    let factor = ((4.0 * k).round() as u32).clamp(2, 16);
    let sigma = 4.5f32;
    let more = sigma * 2.5 * factor as f32;
    let r = to.scissor([around[0] - more, around[1] - more, around[2] + more, around[3] + more])?;
    let (w, h) = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
    let small = (w.div_ceil(factor), h.div_ceil(factor));
    let pitch = (w * bytes).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
    let (raw_size, small_size) = (u64::from(pitch) * u64::from(h), u64::from(small.0) * u64::from(small.1) * 8);
    // One no list still reads, large enough; else a new one, for most of the output at once, so
    // that the drawer's way in does not ask for a larger one at each present.
    rooms.retain(|room| Arc::strong_count(room) > 1 || (room.raw_size >= raw_size && room.small_size >= small_size));
    let found = rooms.iter().find(|room| Arc::strong_count(room) == 1).cloned();
    let room = match found {
        Some(room) => room,
        None => {
            let most = u64::from(to.size.0) * 4 / 5 * u64::from(to.size.1);
            let whole = |v: u64| v.next_multiple_of(64 * 1024);
            let (raw_size, small_size) = (
                whole(raw_size.max(most * u64::from(bytes))),
                whole(small_size.max(most * 8 / u64::from(factor * factor))),
            );
            let room = Arc::new(Room {
                raw: on_card(card.device(), raw_size, false)?,
                small: [on_card(card.device(), small_size, true)?, on_card(card.device(), small_size, true)?],
                raw_size,
                small_size,
            });
            if rooms.len() >= 6 {
                rooms.remove(0);
            }
            rooms.push(Arc::clone(&room));
            room
        }
    };
    let list = to.list;
    let (copy_from, copy_to) = (D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST);
    let (read, write) = (D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    // SAFETY: an open list; live resources, each in the state its barrier names: the buffers
    // start in the common state, which the first use promotes, and fall back to it when the list
    // has run; the copy's footprint fits the raw buffer.
    unsafe {
        list.ResourceBarrier(&[transition(to.back, copy_to, copy_from)]);
        let into = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&room.raw),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: to.format, Width: w, Height: h, Depth: 1, RowPitch: pitch },
                },
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(to.back),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let part = D3D12_BOX { left: r.left as u32, top: r.top as u32, front: 0, right: r.right as u32, bottom: r.bottom as u32, back: 1 };
        list.CopyTextureRegion(&into, 0, 0, 0, &from, Some(&part));
        list.ResourceBarrier(&[
            transition(to.back, copy_from, copy_to),
            transition(&room.raw, copy_to, read),
            transition(&room.small[0], D3D12_RESOURCE_STATE_COMMON, write),
            transition(&room.small[1], D3D12_RESOURCE_STATE_COMMON, write),
        ]);
        list.SetComputeRootSignature(root);
        let words = [w, h, pitch, kind, small.0, small.1, factor, sigma.to_bits()];
        list.SetComputeRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
        let groups = (small.0.div_ceil(8), small.1.div_ceil(8));
        // Small, then across into the second, then down into the first again.
        for (i, (source, target)) in [(&room.raw, 0usize), (&room.small[0], 1), (&room.small[1], 0)].into_iter().enumerate() {
            list.SetPipelineState(&steps[i]);
            list.SetComputeRootShaderResourceView(1, source.GetGPUVirtualAddress());
            list.SetComputeRootUnorderedAccessView(2, room.small[target].GetGPUVirtualAddress());
            list.Dispatch(groups.0, groups.1, 1);
            match i {
                0 => list.ResourceBarrier(&[transition(&room.small[0], write, read)]),
                1 => list.ResourceBarrier(&[transition(&room.small[1], write, read), transition(&room.small[0], read, write)]),
                _ => list.ResourceBarrier(&[transition(&room.small[0], write, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)]),
            }
        }
    }
    Some(Frost { room, left: r.left as u32, top: r.top as u32, small, factor })
}

/// Draws `parts` over the back buffer, back to front. `pictures` are the painted pictures' buffers
/// and their rows' pitches; `values` the buffer the plots read, how many it holds, and how far the
/// newest has moved in from the right edge (in values).
fn draw(
    card: &dyn Card,
    programs: &Programs,
    to: &Surface,
    parts: &[Part],
    pictures: [Option<(&ID3D12Resource, u32)>; SHEETS],
    values: Option<(&ID3D12Resource, u32, f32)>,
    glass: Option<&Frost>,
) -> bool {
    let Some(pipelines) = programs.draw(card.device(), to.format) else { return false };
    let list = to.list;
    let view = card.view(to.back);
    // SAFETY: an open list and live resources; the programs live as long as the process.
    unsafe {
        list.ResourceBarrier(&[transition(to.back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
        list.SetGraphicsRootSignature(&programs.root);
        list.OMSetRenderTargets(1, Some(&view), false, None);
        list.RSSetViewports(&[D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: to.size.0 as f32,
            Height: to.size.1 as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        }]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
    }
    let mut set = usize::MAX;
    for part in parts {
        if part.alpha() <= 0.002 {
            continue;
        }
        let Some(rect) = to.scissor(part.reach()) else { continue };
        let mut words = to.words(part.alpha());
        let mut put = |at: usize, v: &[f32]| {
            for (w, v) in words[COMMON + at * 4..].iter_mut().zip(v) {
                *w = v.to_bits();
            }
        };
        // (A program that reads nothing is given what there is: a root view may not be left out.)
        let some = pictures.iter().flatten().next().map(|p| p.0).or(values.map(|v| v.0));
        let (which, source) = match part {
            Part::Piece(p) => {
                let Some((buffer, pitch)) = pictures.get(p.of).copied().flatten().filter(|_| p.by > 0.01) else { continue };
                put(0, &p.from);
                put(1, &[p.to[0], p.to[1], f32::from_bits(pitch), p.by]);
                (0, buffer)
            }
            Part::Pane(p) => {
                put(0, &p.frame);
                put(1, &[p.radius, p.shadow.0, p.shadow.1, p.dim]);
                let blurred = glass.filter(|_| p.blur);
                match blurred {
                    Some(f) => {
                        put(2, &[f.left as f32, f.top as f32, f.factor as f32, 1.0]);
                        put(3, &[f32::from_bits(f.small.0), f32::from_bits(f.small.1)]);
                    }
                    // (Nothing is read of it; one pixel large, so that nothing could be read
                    // past its end either: a root view has no bounds of its own.)
                    None => {
                        put(2, &[0.0, 0.0, 1.0, 0.0]);
                        put(3, &[f32::from_bits(1), f32::from_bits(1)]);
                    }
                }
                let Some(buffer) = blurred.map(|f| &f.room.small[0]).or(some) else { continue };
                (1, buffer)
            }
            Part::Shape(p) => {
                put(0, &p.frame);
                put(1, &p.fill[0]);
                put(2, &p.fill[1]);
                put(3, &p.line);
                put(4, &p.glow);
                let r = p.radius.min((p.frame[2] - p.frame[0]) / 2.0).min((p.frame[3] - p.frame[1]) / 2.0).max(0.0);
                put(5, &[r, p.width, p.reach, if p.down { 1.0 } else { 0.0 }]);
                let Some(buffer) = some else { continue };
                (2, buffer)
            }
            Part::Plot(p) => {
                let Some((buffer, many, shift)) = values.filter(|v| v.1 >= 2) else { continue };
                put(0, &p.frame);
                put(1, &[f32::from_bits(0), f32::from_bits(many), p.across, shift]);
                put(2, &[p.range.0, p.range.1, p.spike, p.width]);
                put(3, &p.line);
                put(4, &p.hot);
                (3, buffer)
            }
        };
        // SAFETY: as above; the constants are the root signature's own number.
        unsafe {
            if set != which {
                list.SetPipelineState(&pipelines[which]);
                set = which;
            }
            list.SetGraphicsRoot32BitConstants(0, WORDS as u32, words.as_ptr().cast(), 0);
            list.SetGraphicsRootShaderResourceView(1, source.GetGPUVirtualAddress());
            list.RSSetScissorRects(&[rect]);
            list.DrawInstanced(3, 1, 0, 0);
        }
    }
    // SAFETY: as above.
    unsafe { list.ResourceBarrier(&[transition(to.back, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST)]) };
    true
}

// ---------------------------------------------------------------- the picture's memory

/// An upload buffer that holds the picture as it was at `serial`.
struct Copy {
    resource: ID3D12Resource,
    data: *mut u8,
    size: (u32, u32),
    serial: AtomicU64,
}
// SAFETY: D3D12 resources and their mappings are free-threaded; writes happen only while no list
// reads it and nobody else holds it (`strong_count == 1`).
unsafe impl Send for Copy {}
// SAFETY: as above.
unsafe impl Sync for Copy {}

/// How many of the last changes are remembered, so that a buffer some presents old is brought up
/// to date by its changed boxes alone.
const REMEMBERED: usize = 16;

/// Which boxes of the picture changed at which giving.
#[derive(Default)]
struct Changes {
    serial: u64,
    /// A copy older than this has to be written whole.
    whole: u64,
    last: VecDeque<(u64, Vec<[u32; 4]>)>,
}

impl Changes {
    /// A picture given: its boxes that changed, or none for all of it.
    fn note(&mut self, boxes: Option<&[[u32; 4]]>) {
        self.serial += 1;
        match boxes {
            None => {
                self.whole = self.serial;
                self.last.clear();
            }
            Some(boxes) => {
                self.last.push_back((self.serial, boxes.to_vec()));
                if self.last.len() > REMEMBERED
                    && let Some((old, _)) = self.last.pop_front()
                {
                    self.whole = self.whole.max(old);
                }
            }
        }
    }

    /// What a copy made at `serial` lacks: boxes, or none for all of the picture.
    fn since(&self, serial: u64) -> Option<Vec<[u32; 4]>> {
        (serial >= self.whole && serial > 0).then(|| self.last.iter().filter(|c| c.0 > serial).flat_map(|c| c.1.iter().copied()).collect())
    }
}

/// What an owner's pictures take while they show.
#[derive(Default)]
struct Shown {
    sheets: [Sheet; SHEETS],
    rooms: Vec<Arc<Room>>,
    /// The panes shown at the last present ([`covers`]).
    panes: Vec<Rect>,
}

/// A staged picture's own memory.
#[derive(Default)]
struct Sheet {
    size: (u32, u32),
    current: Option<Arc<Copy>>,
    pool: Vec<Arc<Copy>>,
    changes: Changes,
}

impl Sheet {
    /// Takes a picture given by its owner into a buffer no list reads.
    fn take(&mut self, card: &dyn Card, size: (u32, u32), pixels: &[[u8; 4]], boxes: Option<&[[u32; 4]]>) {
        if size == (0, 0) {
            *self = Self::default();
            return;
        }
        if size.0 == 0 || size.1 == 0 || pixels.len() != size.0 as usize * size.1 as usize {
            return;
        }
        if size != self.size {
            self.size = size;
            self.current = None;
            self.pool.clear();
        }
        self.changes.note(boxes.filter(|_| self.current.is_some()));
        if let Some(old) = self.current.take() {
            self.pool.push(old);
        }
        // The newest of the idle ones lacks the least.
        let idle = (0..self.pool.len()).filter(|&i| Arc::strong_count(&self.pool[i]) == 1).max_by_key(|&i| self.pool[i].serial.load(Ordering::Relaxed));
        let copy = match idle {
            Some(i) => self.pool.swap_remove(i),
            None => {
                let bytes = u64::from(size.0) * u64::from(size.1) * 4;
                let Some((resource, data)) = card.upload(bytes) else { return };
                Arc::new(Copy { resource, data, size, serial: AtomicU64::new(0) })
            }
        };
        debug_assert_eq!(copy.size, size);
        if self.pool.len() > 5 {
            self.pool.retain(|c| Arc::strong_count(c) > 1);
        }
        let row = size.0 as usize;
        let write = |b: [u32; 4]| {
            let (x0, x1) = (b[0].min(size.0) as usize, b[2].min(size.0) as usize);
            for y in b[1] as usize..b[3].min(size.1) as usize {
                if x0 < x1 {
                    let from = &pixels[y * row + x0..y * row + x1];
                    // SAFETY: inside the buffer, which holds `size` pixels and which nobody else
                    // holds (`strong_count == 1`).
                    unsafe { std::ptr::copy_nonoverlapping(from.as_ptr().cast::<u8>(), copy.data.add((y * row + x0) * 4), from.len() * 4) };
                }
            }
        };
        match self.changes.since(copy.serial.load(Ordering::Relaxed)) {
            Some(boxes) => boxes.into_iter().for_each(write),
            None => write([0, 0, size.0, size.1]),
        }
        copy.serial.store(self.changes.serial, Ordering::Relaxed);
        self.current = Some(copy);
    }
}

/// What the caller keeps until the list that reads it has run.
pub(crate) type Kept = Arc<dyn std::any::Any + Send + Sync>;

/// One present of a staged picture: asks its owner for its parts, brings the picture up to date
/// and draws. Gives what the list reads, or none if the owner is done and is to be taken away.
fn present(card: &dyn Card, to: &Surface, shown: &mut Shown, owner: &dyn Staged) -> Option<Vec<Kept>> {
    let fresh = std::array::from_fn(|i| shown.sheets[i].current.is_none());
    let sheets = &mut shown.sheets;
    let parts = owner.step(to.size, fresh, &mut |which, size, pixels, boxes| {
        if let Some(sheet) = sheets.get_mut(which) {
            sheet.take(card, size, pixels, boxes);
        }
    })?;
    shown.panes = parts.iter().filter_map(|p| if let Part::Pane(p) = p { Some(meet(p.frame, p.clip)) } else { None }).collect();
    let mut kept: Vec<Kept> = Vec::new();
    let copies: [Option<Arc<Copy>>; SHEETS] = std::array::from_fn(|i| shown.sheets[i].current.clone());
    let Some(programs) = card.programs().filter(|_| copies.iter().any(Option::is_some)) else { return Some(kept) };
    if parts.is_empty() {
        return Some(kept);
    }
    let around = parts
        .iter()
        .filter_map(|p| match p {
            Part::Pane(p) if p.blur && p.alpha > 0.002 => Some(meet(p.frame, p.clip)),
            _ => None,
        })
        .filter(|r| r[0] < r[2] && r[1] < r[3])
        .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
    let glass = around.and_then(|r| frost(card, programs, to, r, &mut shown.rooms));
    let line = line_of(card, &parts);
    let values = line.as_ref().map(|l| (&l.0.resource, l.1, l.2));
    let pictures = std::array::from_fn(|i| copies[i].as_ref().map(|c| (&c.resource, c.size.0 * 4)));
    if draw(card, programs, to, &parts, pictures, values, glass.as_ref()) {
        kept.extend(copies.into_iter().flatten().map(|c| c as Kept));
        if let Some(glass) = glass {
            kept.push(glass.room);
        }
        if let Some(line) = line {
            kept.push(line.0);
        }
    }
    Some(kept)
}

/// The most frames a line shows ([`Plot::across`]).
const LINE: usize = 240;

/// The title's last frame times in upload memory, where a plot is among `parts`: the buffer, how
/// many, and how far the newest has moved in since it came (one place in the time a frame takes,
/// so that the line moves on between the title's frames too while more are shown than it makes).
fn line_of(card: &dyn Card, parts: &[Part]) -> Option<(Arc<Copy>, u32, f32)> {
    let most = parts.iter().filter_map(|p| if let Part::Plot(p) = p { Some(p.across) } else { None }).reduce(f32::max)?;
    let (times, since) = super::stats::newest::read((most as usize + 2).min(LINE + 2), std::time::Instant::now());
    let last = &times[times.len().saturating_sub(8)..];
    let mean = last.iter().sum::<f32>() / last.len().max(1) as f32;
    let shift = if mean > 0.0 { (since / mean).clamp(0.0, 1.0) } else { 0.0 };
    let many = times.len() as u32;
    if many < 2 {
        return None;
    }
    let held = VALUES.lock().unwrap_or_else(|e| e.into_inner()).take(card, &times)?;
    Some((held, many, shift))
}

/// The middle's staged picture (the F1 menu).
static MIDDLE: Mutex<Option<Shown>> = Mutex::new(None);

/// Draws the middle's staged picture into the back buffer at a present. Gives what the list
/// reads; the flag says that the owner is done.
pub(super) fn record(host: &crate::host::Host, to: &Surface, owner: &Arc<dyn Staged>) -> (Vec<Kept>, bool) {
    record_at(&MIDDLE, host, to, owner.as_ref())
}

/// The picture over a black screen before the world (`super::loading`, 2026-12-26), under the menu.
static LOADING: Mutex<Option<Shown>> = Mutex::new(None);

/// Draws the loading picture into the back buffer at a present; gives what the list reads.
pub(super) fn record_loading(host: &crate::host::Host, to: &Surface, owner: &dyn Staged) -> Vec<Kept> {
    record_at(&LOADING, host, to, owner).0
}

/// The loading picture is not needed again in this run: its memory is let go.
pub(super) fn loading_over() {
    *LOADING.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn record_at(place: &Mutex<Option<Shown>>, host: &crate::host::Host, to: &Surface, owner: &dyn Staged) -> (Vec<Kept>, bool) {
    let mut middle = place.lock().unwrap_or_else(|e| e.into_inner());
    // (Shown anew by the same owner, the buffers stay: it says itself what changed.)
    let shown = middle.get_or_insert_with(Shown::default);
    match present(host, to, shown, owner) {
        Some(kept) => (kept, false),
        None => {
            *middle = None;
            (Vec::new(), true)
        }
    }
}

/// The middle shows something else, or nothing: its memory is let go (what the card still reads
/// lives until those lists have run). Never waits: a present under way lets it go itself.
pub(super) fn let_go() {
    if let Ok(mut middle) = MIDDLE.try_lock() {
        *middle = None;
    }
}

/// Whether the middle's staged picture has a pane over some of `r` (the F1 menu's drawers, asked
/// for F3's card beside them).
pub(super) fn covers(r: Rect) -> bool {
    let middle = MIDDLE.lock().unwrap_or_else(|e| e.into_inner());
    middle.as_ref().is_some_and(|m| m.panes.iter().any(|p| p[0] < r[2] && r[0] < p[2] && p[1] < r[3] && r[1] < p[3]))
}

/// Values for the plots in upload memory, a buffer for each present under way.
#[derive(Default)]
struct Values {
    pool: Vec<Arc<Copy>>,
}

impl Values {
    fn take(&mut self, card: &dyn Card, values: &[f32]) -> Option<Arc<Copy>> {
        /// As many as fit one buffer.
        const ROOM: usize = 1024;
        let copy = match self.pool.iter().find(|c| Arc::strong_count(c) == 1) {
            Some(copy) => Arc::clone(copy),
            None => {
                let (resource, data) = card.upload(ROOM as u64 * 4)?;
                let copy = Arc::new(Copy { resource, data, size: (ROOM as u32, 1), serial: AtomicU64::new(0) });
                if self.pool.len() < 8 {
                    self.pool.push(Arc::clone(&copy));
                }
                copy
            }
        };
        let n = values.len().min(ROOM);
        // SAFETY: inside the buffer, which no list reads now.
        unsafe { std::ptr::copy_nonoverlapping(values.as_ptr().cast::<u8>(), copy.data, n * 4) };
        Some(copy)
    }
}

static VALUES: Mutex<Values> = Mutex::new(Values { pool: Vec::new() });

/// Draws `parts` whose pieces are of `picture` (RGBA rows `pitch` bytes apart in an upload
/// buffer). Gives what else the list reads, for the caller to keep until it has run; none if
/// nothing was drawn.
pub(super) fn draw_over(host: &crate::host::Host, to: &Surface, parts: &[Part], picture: (&ID3D12Resource, u32)) -> Option<Option<Kept>> {
    let programs = host.programs()?;
    let line = line_of(host, parts);
    let values = line.as_ref().map(|l| (&l.0.resource, l.1, l.2));
    draw(host, programs, to, parts, [Some(picture), None, None], values, None).then(|| line.map(|l| l.0 as Kept))
}

pub mod proof;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_lacks_what_changed_since_it_was_made() {
        let mut c = Changes::default();
        c.note(None);
        assert_eq!(c.since(0), None, "a new buffer is written whole");
        assert_eq!(c.since(1), Some(vec![]));
        c.note(Some(&[[0, 0, 4, 4]]));
        c.note(Some(&[[8, 0, 9, 2], [1, 1, 2, 2]]));
        assert_eq!(c.since(1), Some(vec![[0, 0, 4, 4], [8, 0, 9, 2], [1, 1, 2, 2]]));
        assert_eq!(c.since(2), Some(vec![[8, 0, 9, 2], [1, 1, 2, 2]]));
        assert_eq!(c.since(3), Some(vec![]));
        // More changes than are remembered: one that old is written whole again.
        for i in 0..REMEMBERED as u32 {
            c.note(Some(&[[i, 0, i + 1, 1]]));
        }
        assert_eq!(c.since(2), None);
        assert_eq!(c.since(3).map(|b| b.len()), Some(REMEMBERED));
        c.note(None);
        assert_eq!(c.since(c.serial - 1), None);
    }

    #[test]
    fn parts_are_moved_clipped_and_faded_alike() {
        let clip = [0.0, 0.0, 1920.0, 1080.0];
        let piece = Part::Piece(Piece { of: 0, from: [10.0, 20.0, 110.0, 220.0], to: [500.0, 60.0], by: 1.0, clip, alpha: 1.0 });
        let shape = Part::Shape(Shape {
            frame: [0.0, 0.0, 10.0, 10.0],
            radius: 4.0,
            clip,
            alpha: 0.5,
            fill: [[1.0; 4]; 2],
            down: false,
            line: [0.0; 4],
            width: 1.0,
            glow: [0.0; 4],
            reach: 6.0,
        });
        assert_eq!(piece.reach(), [499.0, 59.0, 601.0, 261.0]);
        assert_eq!(piece.moved([-20.0, 5.0]).reach(), [479.0, 64.0, 581.0, 266.0]);
        let Part::Piece(half) = piece else { unreachable!() };
        assert_eq!(Part::Piece(Piece { by: 0.5, ..half }).reach(), [499.0, 59.0, 551.0, 161.0], "drawn half as large");
        assert_eq!(piece.within([520.0, 0.0, 560.0, 100.0]).reach(), [520.0, 59.0, 560.0, 100.0]);
        assert_eq!(shape.reach(), [0.0, 0.0, 17.0, 17.0], "its light too, inside the output");
        assert_eq!(shape.faded(0.5).alpha(), 0.25);
    }
}
