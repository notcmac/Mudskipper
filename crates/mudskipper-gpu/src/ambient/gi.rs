//! Our indirect light (docs/render-cost-plan.md 3.5, steps R3a and R3b),
//! shown beside the light as it is, or in its place.
//!
//! Nothing here changes the picture unless it is turned on
//! (`MUD_OUR_LIGHT`, F1 "Our indirect light"; off by default, as R3c's
//! default of 3 was taken back, docs/render-cost-plan.md 7.11): 1 puts ours in the left
//! half of the picture with a bright line at the split, the light as it is
//! (the title's resolve and the stand-in after it) staying in the right
//! half; 2 puts ours in all of it, the title's passes all still running, so
//! the frame costs ours on top (the recording's OURS line, "our indirect
//! light"). 3 puts ours in all of it in place of the title's: its screen
//! probes' front end and final gathers run only at one resolve in a few
//! (`super::front`, R3b).
//!
//! What it computes, after the stand-in's own passes at the title's resolve
//! of the diffuse light:
//! - **Near:** at half the resolve's size, from each texel two slices
//!   (32 over a block of 4x4, turned by a Bayer pattern) march the depth
//!   buffer 10 steps each way out to 4 m, and a bitmask of 32 sectors of
//!   the slice (each an equal share of the cosine-weighted hemisphere)
//!   marks what surfaces cover, each taken 0.5 m thick. A sector first
//!   covered takes the light that surface sent out the frame before: the
//!   title's own screen radiance, kept from `CS_CacheScreenSpaceRadiance`
//!   ([`Role::Radiance`]) as R9G9B9E5.
//! - **Far:** what no surface covered takes the light around from further
//!   away: the stand-in's estimate at that point, as its `raise` takes it
//!   (the cells' light around, in the normal's direction), and out of doors
//!   at least the sky's (half the mean of the title's sky probe, or the
//!   title's typical light when the probe was not read), by how far out of
//!   doors the stand-in finds the view. (That share follows the title's
//!   light before its resolve, which in place (3) is its final gathers' at
//!   the last refresh: a mean over the picture a few frames old.)
//! - **Filter:** a 5x5 blur at half size weighted by depth and normal, which
//!   takes in the whole 4x4 pattern, then up to the resolve's size by the
//!   four texels around, weighted by depth and normal too. No history over
//!   frames yet (the upscaler's own steadies it).
//!
//! Normals come from depth, as the stand-in's do (`normal_at`): the
//! G-buffer's are not bound to the resolve (7.4).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use super::{FALLBACK_CAMERA, GATHERED, KEPT, Role, SOURCE, Set, Views, pass, pipelines_from, set, uav_barrier, uav_barriers};
use crate::host::{HostList, host};

/// The largest screen radiance kept (the title's is half the render size).
const GLOW_MOST: [u32; 2] = [2048, 1152];
/// The largest half-size light (half of a 3840x2176 resolve).
const HALF_MOST: [u32; 2] = [1920, 1088];
/// How far the slices march, in metres.
const RADIUS: f32 = 4.0;
/// How thick a surface seen is taken to be, in metres.
const THICKNESS: f32 = 0.5;
/// The screen light's largest brightness kept, as before the dark-area
/// fixes (`MUD_OUR_LIGHT_GLOW_CAP`).
const GLOW_CAP: f32 = 32.0;

/// The fixes for ours in dark places (the performance plan's L1: dark areas
/// looked really bad with ours in place, docs/render-cost-plan.md 7.11),
/// each read once at launch and as before unless asked for:
/// - `floor` (`MUD_OUR_LIGHT_FLOOR`, 0 to 1; 0, off): ours never darker
///   than this share of the light as it was at that texel (the title's
///   resolve and the stand-in after it). Ours bounces the screen's light of
///   the frame before, which in place holds ours, so a dark frame made the
///   next darker, with nothing below it.
/// - `sky` (`MUD_OUR_LIGHT_SKY=1`; 0, as before): the sky's least light by
///   whether the title's own light is the sky's and the sky was seen of
///   late (as the reflections' bound takes it), not by `outdoors()`, whose
///   share fell to 0 in night streets (lamps raise the screen's mean) and
///   stayed up to `SHUT_SECONDS` in a room entered by day.
/// - `glow_cap` (`MUD_OUR_LIGHT_GLOW_CAP`, 0.5 to 32; 32 as before): the
///   screen light's brightness kept: lamps above it are scaled down, so one
///   lamp taken by many texels' fixed pattern makes no blotch.
/// - `more`: the next ones (the plan's D-3 to D-5), bits of [`SOFT_GLOW`],
///   [`WIDE_NORMALS`], [`TURN`] and [`THICK_FAR`], each `1` or `on` to ask.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Dark {
    floor: f32,
    sky: u32,
    glow_cap: f32,
    more: u32,
}

/// The screen's light taken as the mean of the four texels around a step,
/// not one (`MUD_OUR_LIGHT_SOFT_GLOW`): a lamp a texel across no longer
/// lights a step alone.
const SOFT_GLOW: u32 = 2;
/// The normal across about 10 cm, as the stand-in's shading takes it
/// (`MUD_OUR_LIGHT_WIDE_NORMALS`): from one texel's depth a low-poly
/// surface shows each triangle's flat normal.
const WIDE_NORMALS: u32 = 4;
/// The slices' turn and the steps' jitter moved each frame, over 16
/// (`MUD_OUR_LIGHT_TURN`): the upscaler's history then averages what the
/// fixed pattern left as blotches. The frame's place in the 16 goes in the
/// bits from [`TURN_FRAME_SHIFT`] on.
const TURN: u32 = 8;
/// A surface seen taken as thicker further away, the thickness times the
/// distance over 10 m past it (`MUD_OUR_LIGHT_THICK_FAR`): far thin things
/// (poles, railings) left halos behind them at 0.5 m.
const THICK_FAR: u32 = 16;
/// The steps' sectors found without an arc cosine and a sine each
/// (`MUD_OUR_LIGHT_FAST_TRACE`, the plan's L3): the sine of the angle
/// against the normal's from the cosine by the angle-difference rule, the
/// same sectors but for rounding.
const FAST_TRACE: u32 = 32;
const TURN_FRAME_SHIFT: u32 = 8;

impl Dark {
    /// As before the fixes.
    const BEFORE: Dark = Dark { floor: 0.0, sky: 0, glow_cap: GLOW_CAP, more: 0 };

    fn from(floor: Option<&str>, sky: Option<&str>, glow_cap: Option<&str>) -> Dark {
        let number = |v: Option<&str>| v.and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite());
        Dark {
            floor: number(floor).map_or(0.0, |v| v.clamp(0.0, 1.0)),
            sky: u32::from(sky.is_some_and(|v| matches!(v.trim(), "1" | "on"))),
            glow_cap: number(glow_cap).filter(|v| *v > 0.0).map_or(GLOW_CAP, |v| v.clamp(0.5, GLOW_CAP)),
            more: 0,
        }
    }

    /// With the next fixes asked for (`asked`: each switch's value, in the
    /// order of their bits from [`SOFT_GLOW`] on).
    fn with_more(self, asked: [Option<&str>; 5]) -> Dark {
        let on = |v: Option<&str>| v.is_some_and(|v| matches!(v.trim(), "1" | "on"));
        let more = [SOFT_GLOW, WIDE_NORMALS, TURN, THICK_FAR, FAST_TRACE].into_iter().zip(asked).filter(|(_, v)| on(*v)).fold(0, |m, (b, _)| m | b);
        Dark { more, ..self }
    }

    /// As bound for frame `frame`: with [`TURN`], the frame's place in 16.
    fn at_frame(self, frame: u64) -> Dark {
        let turn = if self.more & TURN != 0 { ((frame % 16) as u32) << TURN_FRAME_SHIFT } else { 0 };
        Dark { more: self.more | turn, ..self }
    }
}

/// [`Dark`] as launched.
fn dark() -> Dark {
    static DARK: OnceLock<Dark> = OnceLock::new();
    *DARK.get_or_init(|| {
        let var = |name| std::env::var(name).ok();
        let d = Dark::from(
            var("MUD_OUR_LIGHT_FLOOR").as_deref(),
            var("MUD_OUR_LIGHT_SKY").as_deref(),
            var("MUD_OUR_LIGHT_GLOW_CAP").as_deref(),
        )
        .with_more([
            var("MUD_OUR_LIGHT_SOFT_GLOW").as_deref(),
            var("MUD_OUR_LIGHT_WIDE_NORMALS").as_deref(),
            var("MUD_OUR_LIGHT_TURN").as_deref(),
            var("MUD_OUR_LIGHT_THICK_FAR").as_deref(),
            var("MUD_OUR_LIGHT_FAST_TRACE").as_deref(),
        ]);
        if d != Dark::BEFORE {
            tracing::info!(floor = d.floor, sky = d.sky, glow_cap = d.glow_cap, more = d.more, "our indirect light: fixes for dark places");
        }
        d
    })
}

/// What is asked for: 0 off, 1 ours in the left half, 2 ours everywhere,
/// 3 ours in place of the title's ([`super::front::IN_PLACE`])
/// (`MUD_OUR_LIGHT`, rounded).
pub(crate) fn view() -> u32 {
    let v = crate::live::OUR_LIGHT.get();
    if v.is_finite() { v.round().clamp(0.0, MOST) as u32 } else { 0 }
}

/// The largest value of `MUD_OUR_LIGHT`.
const MOST: f32 = super::front::IN_PLACE as f32;

/// What `MUD_OUR_LIGHT` asks for at launch: a number from 0 to 3
/// (rounded), anything else 0.
pub(crate) fn view_at_start() -> f32 {
    parse(std::env::var("MUD_OUR_LIGHT").ok().as_deref())
}

fn parse(set: Option<&str>) -> f32 {
    set.and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite()).map_or(0.0, |v| v.round().clamp(0.0, MOST))
}

struct Gi {
    root: ID3D12RootSignature,
    keep: ID3D12PipelineState,
    trace: ID3D12PipelineState,
    blur: ID3D12PipelineState,
    apply: ID3D12PipelineState,
    /// The screen's light the frame before (R9G9B9E5 a texel).
    glow: ID3D12Resource,
    /// The half-size light as traced, and as filtered (R9G9B9E5, then depth
    /// and normal, a texel).
    traced: ID3D12Resource,
    blurred: ID3D12Resource,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Gi {}
// SAFETY: as above.
unsafe impl Sync for Gi {}

/// The passes' source: the stand-in's (its helpers and bindings) and ours.
fn source() -> String {
    format!("{SOURCE}\n{GI_SOURCE}")
}

/// Our passes, the first time the view is on (nothing is made before).
fn gi() -> Option<&'static Gi> {
    static GI: OnceLock<Option<Gi>> = OnceLock::new();
    GI.get_or_init(|| {
        let host = host()?;
        let made = || -> windows::core::Result<Gi> {
            let (root, [keep, trace, blur, apply]) = pipelines_from(&host.device, &source(), [
                ("GI_KEEP", s!("keep_glow")),
                ("GI_TRACE", s!("trace")),
                ("GI_BLUR", s!("blur")),
                ("GI_APPLY", s!("apply")),
            ])?;
            let buffer = |bytes: u64| host.later_uav_buffer(bytes).ok_or_else(windows::core::Error::empty);
            let half = u64::from(HALF_MOST[0]) * u64::from(HALF_MOST[1]) * 8;
            Ok(Gi {
                root,
                keep,
                trace,
                blur,
                apply,
                glow: buffer(u64::from(GLOW_MOST[0]) * u64::from(GLOW_MOST[1]) * 4)?,
                traced: buffer(half)?,
                blurred: buffer(half)?,
            })
        };
        made().inspect_err(|e| tracing::warn!(error = %e, "no indirect light of ours")).ok()
    })
    .as_ref()
}

/// The size of the screen's light kept (0: none yet).
static GLOW: Mutex<[u32; 2]> = Mutex::new([0; 2]);

fn warn_once(once: &'static std::sync::Once, what: &'static str) {
    once.call_once(|| tracing::warn!("no indirect light of ours: {what}"));
}

/// After the title's program of that role and the stand-in's passes, in
/// `list` with the program's view heap set: with ours on, the screen's
/// light kept ([`Role::Radiance`]) or our light written ([`Role::Resolve`],
/// told to [`super::front::resolved`]). Timed as ours while the card's
/// costs are measured. Replaces the list's compute root signature and
/// pipeline; false if it recorded nothing.
pub(crate) fn after(list: &HostList, role: Role, views: &Views) -> bool {
    let mode = view();
    if mode == 0 || !matches!(role, Role::Radiance | Role::Resolve { .. }) {
        return false;
    }
    static NO_ESTIMATE: std::sync::Once = std::sync::Once::new();
    if !matches!(set(), Set::Estimate(_)) {
        warn_once(&NO_ESTIMATE, "it needs the stand-in's estimate (MUD_AMBIENT=<share>)");
        return false;
    }
    let (Some(stand_in), Some(gi)) = (pass(), gi()) else {
        return false;
    };
    let at = list.own_begin("our indirect light");
    let recorded = match role {
        Role::Radiance => keep(list, stand_in, gi, views),
        _ => {
            let wrote = light(list, stand_in, gi, views, mode);
            super::front::resolved(wrote && mode == super::front::IN_PLACE);
            wrote
        }
    };
    list.cost_end(at);
    recorded
}

/// The words of our passes' constants, in the stand-in's `Set` (their
/// names there; ours in `GI_SOURCE`): the estimate's level, the view, the
/// radius, the camera, the resolve's size, the screen light's size and the
/// thickness; and the fixes for dark places ([`Dark`]) in words the
/// stand-in's helpers our passes call do not read.
fn words(level: f32, mode: u32, camera: [f32; 2], size: [u32; 2], glow: [u32; 2], dark: Dark) -> [u32; 16] {
    let mut w = [0u32; 16];
    w[0] = level.to_bits();
    w[1] = mode;
    w[2] = dark.glow_cap.to_bits();
    w[3] = RADIUS.to_bits();
    w[4] = camera[0].to_bits();
    w[5] = camera[1].to_bits();
    w[6] = size[0];
    w[7] = size[1];
    w[8] = glow[0];
    w[9] = glow[1];
    w[10] = THICKNESS.to_bits();
    w[11] = dark.sky | dark.more;
    w[15] = dark.floor.to_bits();
    w
}

/// Binds our root signature, its constants, the depth (`t0`) and the image
/// written (`u0`) as tables, and the buffers as root views in the order of
/// `GI_RS`: the stand-in's cells, points, stats and sky shares, then our
/// screen light, traced and filtered light.
fn bind_raw(
    s: &ID3D12GraphicsCommandList,
    root: &ID3D12RootSignature,
    words: &[u32; 16],
    t0: D3D12_GPU_DESCRIPTOR_HANDLE,
    u0: D3D12_GPU_DESCRIPTOR_HANDLE,
    buffers: [u64; 7],
) {
    // SAFETY: an open list with the heap of the views set; the caller keeps
    // the buffers alive until the list has run.
    unsafe {
        s.SetComputeRootSignature(root);
        s.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
        s.SetComputeRootDescriptorTable(1, t0);
        s.SetComputeRootDescriptorTable(2, u0);
        for (i, at) in buffers.into_iter().enumerate() {
            s.SetComputeRootUnorderedAccessView(3 + i as u32, at);
        }
    }
}

fn bind(list: &HostList, stand_in: &super::Pass, gi: &Gi, words: &[u32; 16], views: &Views) {
    let all = [&stand_in.cells, &stand_in.points, &stand_in.stats, &stand_in.skies, &gi.glow, &gi.traced, &gi.blurred];
    // SAFETY: live buffers.
    let at = all.map(|b| unsafe { b.GetGPUVirtualAddress() });
    bind_raw(list.list.quiet(), &gi.root, words, views.depth, views.image, at);
    for b in all {
        list.keep(b);
    }
}

fn dispatch(list: &HostList, pso: &ID3D12PipelineState, [x, y]: [u32; 2]) {
    // SAFETY: an open list with our root signature bound.
    unsafe {
        list.list.quiet().SetPipelineState(pso);
        list.list.Dispatch(x, y, 1);
    }
}

/// Keeps the screen's light the title's `CS_CacheScreenSpaceRadiance` just
/// wrote (R11G11B10F at `views.size`) for the resolve's passes.
fn keep(list: &HostList, stand_in: &super::Pass, gi: &Gi, views: &Views) -> bool {
    static TOO_BIG: std::sync::Once = std::sync::Once::new();
    let [w, h] = views.size;
    if w == 0 || h == 0 || w > GLOW_MOST[0] || h > GLOW_MOST[1] {
        warn_once(&TOO_BIG, "the screen's light is larger than kept");
        return false;
    }
    uav_barrier(&list.list);
    bind(list, stand_in, gi, &words(0.0, 0, FALLBACK_CAMERA, [0, 0], [w, h], dark()), views);
    dispatch(list, &gi.keep, [w.div_ceil(8), h.div_ceil(8)]);
    uav_barriers(&list.list, &[&gi.glow]);
    *GLOW.lock().unwrap_or_else(|e| e.into_inner()) = [w, h];
    true
}

/// Our light into the resolve's output (`views.image`, R9G9B9E5 as 32-bit
/// integers at `views.size`), after the stand-in's passes.
fn light(list: &HostList, stand_in: &super::Pass, gi: &Gi, views: &Views, mode: u32) -> bool {
    static TOO_BIG: std::sync::Once = std::sync::Once::new();
    let glow = *GLOW.lock().unwrap_or_else(|e| e.into_inner());
    if glow[0] == 0 || !KEPT.load(Ordering::Relaxed) || !GATHERED.load(Ordering::Relaxed) {
        return false;
    }
    let [w, h] = views.size;
    let half = [w.div_ceil(2), h.div_ceil(2)];
    if w == 0 || h == 0 || half[0] > HALF_MOST[0] || half[1] > HALF_MOST[1] {
        warn_once(&TOO_BIG, "the resolve is larger than its buffers");
        return false;
    }
    let camera = if crate::live::AMBIENT_CAMERA.get() { views.camera.unwrap_or(FALLBACK_CAMERA) } else { FALLBACK_CAMERA };
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Ordering::Relaxed) < 4 {
        tracing::info!(size = ?views.size, ?glow, mode, near = camera[0], tan_y = camera[1], "indirect light of ours");
    }
    let level = super::live::level();
    // (The stand-in's `raise` wrote the resolve's output and its buffers.)
    uav_barrier(&list.list);
    bind(list, stand_in, gi, &words(level, mode, camera, views.size, glow, dark().at_frame(crate::frame::current())), views);
    dispatch(list, &gi.trace, [half[0].div_ceil(8), half[1].div_ceil(8)]);
    uav_barriers(&list.list, &[&gi.traced]);
    dispatch(list, &gi.blur, [half[0].div_ceil(8), half[1].div_ceil(8)]);
    uav_barriers(&list.list, &[&gi.blurred]);
    dispatch(list, &gi.apply, [w.div_ceil(8), h.div_ceil(8)]);
    uav_barrier(&list.list);
    true
}

/// Our passes, after the stand-in's source (its constants `Set`, depth at
/// `t0`, its cells, points, stats and sky shares at `u1` to `u4`, and its
/// helpers: `seen`, `normal_at`, `around`, `pack`, `unpack`, `outdoors`).
const GI_SOURCE: &str = r#"
#define GI_RS "RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t0)), DescriptorTable(UAV(u0)), UAV(u1), UAV(u2), UAV(u3), UAV(u4), UAV(u5), UAV(u6), UAV(u7)"
// Our constants, in the stand-in's `Set`:
// `level`: the estimate's level; `constant`: the view (1: the left half,
// 2 and 3: all); `radius`: how far the slices march (m); `near`, `tan_y`,
// `width`, `height` as there; `follow`, `most`: the screen light's size;
// `air`: how thick a surface is taken to be (m); the fixes for dark places
// (`Dark`): `strength` the screen light's brightness kept, `probe` the sky's
// share (bit 0: 0 `outdoors()`, 1 as the reflections' bound) and the next
// fixes (bits 1 to 4, `Dark::more`; from bit 8 the frame's place in 16),
// `floor_light` the least share of the light as it was (0: none).
#define GI_MODE asuint(constant)
#define GLOW_W asuint(follow)
#define GLOW_H asuint(most)
#define GI_THICK air
#define GI_GLOW_CAP strength
#define GI_SKY (probe & 1u)
#define GI_MORE probe
#define GI_FLOOR floor_light
static const uint GI_SOFT_GLOW = 2u, GI_WIDE_NORMALS = 4u, GI_TURN = 8u, GI_THICK_FAR = 16u, GI_FAST_TRACE = 32u;
// From how far the thickness grows with distance (`GI_THICK_FAR`), in m.
static const float GI_THICK_FROM = 10.0;
// The screen's light the frame before (R9G9B9E5, GLOW_W x GLOW_H).
RWStructuredBuffer<uint> glow : register(u5);
// The half-size light, as traced and as filtered: R9G9B9E5, then depth
// (16-bit float, high) and the normal (octahedral, 8 + 8 bits, low).
RWStructuredBuffer<uint2> traced : register(u6);
RWStructuredBuffer<uint2> blurred : register(u7);

static const float BAYER[16] = { 0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5 };

uint half_w() { return (width + 1) / 2; }
uint half_h() { return (height + 1) / 2; }

uint oct8(float3 n) {
    n /= abs(n.x) + abs(n.y) + abs(n.z) + 1e-9;
    float2 o = n.z >= 0.0 ? n.xy : (1.0 - abs(n.yx)) * (n.xy >= 0.0 ? 1.0 : -1.0);
    uint2 b = uint2(saturate(o * 0.5 + 0.5) * 255.0 + 0.5);
    return (b.x << 8) | b.y;
}
float3 unoct8(uint v) {
    float2 e = float2((v >> 8) & 255u, v & 255u) / 255.0 * 2.0 - 1.0;
    float3 n = float3(e, 1.0 - abs(e.x) - abs(e.y));
    float t = saturate(-n.z);
    n.xy += n.xy >= 0.0 ? -t : t;
    return normalize(n);
}
// The stand-in's `wide_normal` (its RAISE pass's), for `GI_WIDE_NORMALS`.
float3 gi_wide_normal(int2 p, float2 size, float3 c, float3 n) {
    int s = int(clamp(0.1 * size.y / (2.0 * tan_y * max(c.z, 1e-3)), 2.0, 24.0));
    float3 l = seen(p + int2(-s, 0), size), r = seen(p + int2(s, 0), size);
    float3 u = seen(p + int2(0, -s), size), d = seen(p + int2(0, s), size);
    float tol = 0.1 * c.z;
    float el = abs(l.z - c.z), er = abs(r.z - c.z), eu = abs(u.z - c.z), ed = abs(d.z - c.z);
    if (min(el, er) > tol || min(eu, ed) > tol) return n;
    float3 dx = el < er ? c - l : r - c;
    float3 dy = eu < ed ? c - u : d - c;
    float3 w = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    return dot(w, c) > 0.0 ? -w : w;
}
// The surface's normal as ours takes it.
float3 gi_normal_at(int2 p, float2 size, out float3 c) {
    float3 n = normal_at(p, size, c);
    return (GI_MORE & GI_WIDE_NORMALS) != 0u ? gi_wide_normal(p, size, c, n) : n;
}
uint place_word(float z, float3 n) {
    return (f32tof16(z) << 16) | oct8(n);
}
float place_z(uint v) {
    return f16tof32(v >> 16);
}

#ifdef GI_KEEP
RWTexture2D<float3> radiance : register(u0);
[RootSignature(GI_RS)]
[numthreads(8, 8, 1)]
void keep_glow(uint3 at : SV_DispatchThreadID) {
    if (at.x >= GLOW_W || at.y >= GLOW_H) return;
    float3 c = radiance[at.xy];
    c = any(isnan(c)) || any(isinf(c)) ? 0.0 : max(c, 0.0);
    // Lamps and glints light their surroundings, but not without bound (32
    // unless `MUD_OUR_LIGHT_GLOW_CAP` asks for less).
    c /= max(1.0, dot(c, LUMA) / max(GI_GLOW_CAP, 0.5));
    glow[at.y * GLOW_W + at.x] = pack(c);
}
#endif

#ifdef GI_TRACE
// The screen's light the frame before at texel `q` of the picture: the texel
// of it there, or (`GI_SOFT_GLOW`) the mean of the four around.
float3 glow_at(int2 q, float2 size) {
    float2 gp = (float2(q) + 0.5) * float2(GLOW_W, GLOW_H) / size;
    if ((GI_MORE & GI_SOFT_GLOW) == 0u) {
        uint2 g = min(uint2(gp), uint2(GLOW_W, GLOW_H) - 1u);
        return unpack(glow[g.y * GLOW_W + g.x]);
    }
    int2 last = int2(GLOW_W, GLOW_H) - 1;
    int2 a = clamp(int2(floor(gp - 0.5)), int2(0, 0), last);
    int2 b = min(a + 1, last);
    return 0.25 * (unpack(glow[a.y * GLOW_W + a.x]) + unpack(glow[a.y * GLOW_W + b.x])
        + unpack(glow[b.y * GLOW_W + a.x]) + unpack(glow[b.y * GLOW_W + b.x]));
}

// The light from further away than the slices find: the stand-in's estimate
// as its `raise` takes it, and out of doors at least the sky's.
float3 far_light(int2 p, float2 size, float3 c, float3 n) {
    uint q[4];
    float w[4];
    around(p, size, c.z, noise_at(p), q, w);
    float4 sr = 0, sg = 0, sb = 0;
    float sum = 0;
    for (int k = 0; k < 4; k++) {
        uint a = q[k] * 3;
        sr += w[k] * points[a];
        sg += w[k] * points[a + 1];
        sb += w[k] * points[a + 2];
        sum += w[k];
    }
    float3 all = float3(sr.w, sg.w, sb.w) / max(sum, 1e-6);
    float3 f = all + 1.2 * float3(dot(sr.xyz, n), dot(sg.xyz, n), dot(sb.xyz, n)) / max(sum, 1e-6);
    f = clamp(f, 0.2 * all, 2.5 * all);
    f = lerp(f, cells[CELLS].rgb, 0.2) * level;
    float4 sky_probe = asfloat(stats.Load4(PROBE_AT));
    float3 sky_light = sky_probe.w > 0.0 ? 0.5 * sky_probe.rgb : title_light().xxx;
    // How far out of doors: as the stand-in finds it (as before), or
    // (`MUD_OUR_LIGHT_SKY=1`) by the title's own light against the sky's and
    // the sky seen of late, as the reflections' bound: in night streets
    // lamps raise the screen's mean and `outdoors()` fell to 0, leaving
    // what the lamps miss black.
    float share = GI_SKY == 1u ? room_sky_lit_of(title_light()) : outdoors();
    return max(f, sky_light * share);
}

[RootSignature(GI_RS)]
[numthreads(8, 8, 1)]
void trace(uint3 at : SV_DispatchThreadID) {
    uint hw = half_w(), hh = half_h();
    if (at.x >= hw || at.y >= hh) return;
    float2 size = float2(width, height);
    int2 p = int2(at.xy) * 2;
    float3 c;
    float3 n = gi_normal_at(p, size, c);
    uint idx = at.y * hw + at.x;
    if (c.z >= 999.0) {
        traced[idx] = uint2(0, place_word(1000.0, n));
        return;
    }
    float3 v = normalize(-c);
    float turn = BAYER[(at.x & 3u) + 4u * (at.y & 3u)] / 16.0;
    float jitter = noise_at(int2(at.xy));
    if ((GI_MORE & GI_TURN) != 0u) {
        // Moved each frame of 16, by the golden ratios (even spreads).
        float f = float((GI_MORE >> 8) & 15u);
        turn = frac(turn + 0.618034 * f);
        jitter = frac(jitter + 0.754878 * f);
    }
    float thick = (GI_MORE & GI_THICK_FAR) != 0u ? GI_THICK * max(1.0, c.z / GI_THICK_FROM) : GI_THICK;
    float px = clamp(radius * size.y / (2.0 * tan_y * c.z), 4.0, 192.0);
    const uint SLICES = 2;
    const uint STEPS = 10;
    float3 near_sum = 0;
    float open_sum = 0, weight = 0;
    [loop] for (uint s = 0; s < SLICES; s++) {
        float phi = (float(s) + turn) * (3.14159265 / SLICES);
        float2 dir = float2(cos(phi), sin(phi));
        float3 d3 = float3(dir.x, -dir.y, 0.0);
        float3 ortho = normalize(d3 - dot(d3, v) * v + float3(0, 0, 1e-9));
        float3 axis = normalize(cross(ortho, v));
        float3 pn = n - axis * dot(n, axis);
        float pl = length(pn);
        if (pl < 1e-4) continue;
        float na = (dot(pn, ortho) >= 0.0 ? 1.0 : -1.0) * acos(clamp(dot(pn, v) / pl, -1.0, 1.0));
        float cn = cos(na), sn = sin(na);
        bool fast = (GI_MORE & GI_FAST_TRACE) != 0u;
        uint covered = 0;
        float3 got = 0;
        [loop] for (uint side = 0; side < 2; side++) {
            float sgn = side == 0 ? 1.0 : -1.0;
            [loop] for (uint j = 0; j < STEPS; j++) {
                float t = (float(j) + jitter) / float(STEPS);
                float dist = max(t * t * px, float(j) + 1.0);
                int2 q = p + int2(round(sgn * dir * dist));
                if (any(q < 0) || any(q >= int2(size))) break;
                float3 s3 = seen(q, size);
                if (s3.z >= 999.0) continue;
                float3 df = s3 - c;
                float lf = length(df);
                if (lf > 2.0 * radius || lf < 1e-5) continue;
                float3 db = s3 + normalize(s3) * thick - c;
                float df_v = clamp(dot(df / lf, v), -1.0, 1.0);
                float db_v = clamp(dot(normalize(db), v), -1.0, 1.0);
                float2 u;
                if (fast) {
                    // sin(clamp(sgn acos(d) - na)) without either: the
                    // angle's sine and cosine by the difference rule; past
                    // the quarter turn (cosine below 0) the clamp's end,
                    // `sgn`. That is monotonic in the angle, so the lesser
                    // angle's is the lesser.
                    float2 d = float2(df_v, db_v);
                    float2 r = sgn * sqrt(saturate(1.0 - d * d));
                    float2 sa = r * cn - d * sn;
                    float2 ca = d * cn + r * sn;
                    sa = ca >= 0.0 ? sa : sgn;
                    u = (float2(min(sa.x, sa.y), max(sa.x, sa.y)) + 1.0) * 0.5;
                } else {
                    float af = sgn * acos(df_v);
                    float ab = sgn * acos(db_v);
                    float2 ang = clamp(float2(min(af, ab), max(af, ab)) - na, -1.5707963, 1.5707963);
                    // Sectors of equal cosine-weighted share.
                    u = (sin(ang) + 1.0) * 0.5;
                }
                uint a0 = min(uint(round(u.x * 32.0)), 32u);
                uint a1 = min(uint(round(u.y * 32.0)), 32u);
                if (a1 <= a0) continue;
                uint span = a1 - a0;
                uint mask = span >= 32u ? 0xffffffffu : (((1u << span) - 1u) << a0);
                uint fresh = mask & ~covered;
                if (fresh == 0u) continue;
                got += glow_at(q, size) * float(countbits(fresh));
                covered |= mask;
            }
        }
        near_sum += got / 32.0 * pl;
        open_sum += float(32u - countbits(covered)) / 32.0 * pl;
        weight += pl;
    }
    float3 near_light = weight > 0.0 ? near_sum / weight : 0.0;
    float open = weight > 0.0 ? open_sum / weight : 1.0;
    float3 lit = near_light + open * far_light(p, size, c, n);
    traced[idx] = uint2(pack(lit), place_word(c.z, n));
}
#endif

#ifdef GI_BLUR
[RootSignature(GI_RS)]
[numthreads(8, 8, 1)]
void blur(uint3 at : SV_DispatchThreadID) {
    uint hw = half_w(), hh = half_h();
    if (at.x >= hw || at.y >= hh) return;
    uint2 me = traced[at.y * hw + at.x];
    float z = place_z(me.y);
    if (z >= 999.0) {
        blurred[at.y * hw + at.x] = me;
        return;
    }
    float3 n = unoct8(me.y & 0xffffu);
    float3 sum = 0;
    float ws = 0;
    [loop] for (int dy = -2; dy <= 2; dy++) {
        [loop] for (int dx = -2; dx <= 2; dx++) {
            int2 q = clamp(int2(at.xy) + int2(dx, dy), int2(0, 0), int2(hw, hh) - 1);
            uint2 o = traced[q.y * hw + q.x];
            float zo = place_z(o.y);
            float w = saturate(1.0 - abs(zo - z) / (0.05 * z + 0.05));
            w *= pow(saturate(dot(n, unoct8(o.y & 0xffffu))), 8.0);
            sum += unpack(o.x) * w;
            ws += w;
        }
    }
    blurred[at.y * hw + at.x] = uint2(ws > 1e-6 ? pack(sum / ws) : me.x, me.y);
}
#endif

#ifdef GI_APPLY
RWTexture2D<uint> resolved : register(u0);
[RootSignature(GI_RS)]
[numthreads(8, 8, 1)]
void apply(uint3 at : SV_DispatchThreadID) {
    if (at.x >= width || at.y >= height) return;
    uint split = width / 2;
    if (GI_MODE == 1u && at.x >= split) return;
    if (GI_MODE == 1u && at.x + 2u >= split) {
        // The split's line.
        resolved[at.xy] = pack(float3(2.0, 2.0, 2.0));
        return;
    }
    float2 size = float2(width, height);
    float3 c;
    float3 n = gi_normal_at(int2(at.xy), size, c);
    if (c.z >= 999.0) return;
    uint hw = half_w(), hh = half_h();
    float2 g = float2(at.xy) / 2.0;
    int2 g0 = int2(floor(g));
    float2 f = g - float2(g0);
    float3 sum = 0;
    float ws = 0, nearest = 1e30;
    uint best = 0;
    for (int k = 0; k < 4; k++) {
        int2 q = clamp(g0 + int2(k & 1, k >> 1), int2(0, 0), int2(hw, hh) - 1);
        uint2 o = blurred[q.y * hw + q.x];
        float zo = place_z(o.y);
        float2 b = float2(k & 1 ? f.x : 1.0 - f.x, k >> 1 ? f.y : 1.0 - f.y);
        float w = (b.x * b.y + 1e-3) * saturate(1.0 - abs(zo - c.z) / (0.05 * c.z + 0.05));
        w *= saturate(dot(n, unoct8(o.y & 0xffffu))) * 0.9 + 0.1;
        sum += unpack(o.x) * w;
        ws += w;
        if (abs(zo - c.z) < nearest) {
            nearest = abs(zo - c.z);
            best = o.x;
        }
    }
    uint lit = ws > 1e-4 ? pack(sum / ws) : best;
    if (GI_FLOOR > 0.0) {
        // Never darker than that share of the light as it was here (the
        // title's resolve and the stand-in after it, `MUD_OUR_LIGHT_FLOOR`).
        lit = pack(max(unpack(lit), GI_FLOOR * unpack(resolved[at.xy])));
    }
    resolved[at.xy] = lit;
}
#endif
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{CELL_BYTES, CELLS, DIAG_AT, DIAG_BYTES, POINT_BYTES, SKY_BYTES};
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_UINT, DXGI_SAMPLE_DESC};
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    use windows::core::Interface;

    /// The camera of the made-up scenes: `[near, tan_y]` (16:9).
    const CAMERA: [f32; 2] = [0.1, 0.461538];
    /// Their size, and the sky's depth.
    const SIZE: [u32; 2] = [256, 144];
    const SKY: f32 = 1e9;

    /// The passes' `pack`.
    fn pack(c: [f32; 3]) -> u32 {
        let c = c.map(|v| v.clamp(0.0, 65408.0));
        let top = c[0].max(c[1]).max(c[2]);
        let mut e = (top.max(1e-9).log2().floor() as i32 + 16).clamp(0, 31);
        let mut scale = 2f32.powi(24 - e);
        if top * scale >= 511.5 {
            e = (e + 1).min(31);
            scale = 2f32.powi(24 - e);
        }
        let m = c.map(|v| ((v * scale + 0.5) as u32).min(511));
        m[0] | (m[1] << 9) | (m[2] << 18) | ((e as u32) << 27)
    }

    fn unpack(v: u32) -> [f32; 3] {
        let s = 2f32.powi((v >> 27) as i32 - 24);
        [(v & 511) as f32 * s, ((v >> 9) & 511) as f32 * s, ((v >> 18) & 511) as f32 * s]
    }

    fn buffer_desc(bytes: u64, uav: bool) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes.max(256),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
            ..Default::default()
        }
    }

    fn image_desc(format: DXGI_FORMAT, [w, h]: [u32; 2], uav: bool) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(w),
            Height: h,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
            ..Default::default()
        }
    }

    fn made(device: &ID3D12Device, heap: D3D12_HEAP_TYPE, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let mut r: Option<ID3D12Resource> = None;
        // SAFETY: a valid description.
        unsafe {
            device
                .CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() }, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut r)
                .expect("a resource");
        }
        r.expect("a resource")
    }

    /// Our trace, blur and apply on the card, on a made-up depth buffer
    /// (`depth(x, y)` in metres; [`SKY`]: the sky), with the screen's light
    /// `glow` and the stand-in's estimate `far` (grey, the same everywhere,
    /// no direction; indoors, the sky's light not read) and the resolve's
    /// output `before` to start with: what the output holds after, by texel.
    /// None without a card.
    fn run(depth: &dyn Fn(u32, u32) -> f32, glow: f32, far: f32, mode: u32, before: f32, dark: Dark) -> Option<Vec<[f32; 3]>> {
        let host = host()?;
        let device = &host.device;
        let (root, [_, trace, blur, apply]) = pipelines_from(device, &source(), [
            ("GI_KEEP", s!("keep_glow")),
            ("GI_TRACE", s!("trace")),
            ("GI_BLUR", s!("blur")),
            ("GI_APPLY", s!("apply")),
        ])
        .expect("our passes");
        let [w, h] = SIZE;
        let half = [w.div_ceil(2), h.div_ceil(2)];
        let half_bytes = u64::from(half[0] * half[1]) * 8;
        let glow_bytes = u64::from(half[0] * half[1]) * 4;
        // SAFETY (whole block): plain creations and recordings with valid
        // descriptions; every object outlives the lists naming it, which
        // are waited for.
        unsafe {
            let depth_img = made(device, D3D12_HEAP_TYPE_DEFAULT, &image_desc(DXGI_FORMAT_R32_FLOAT, SIZE, false), D3D12_RESOURCE_STATE_COPY_DEST);
            let out_img = made(device, D3D12_HEAP_TYPE_DEFAULT, &image_desc(DXGI_FORMAT_R32_UINT, SIZE, true), D3D12_RESOURCE_STATE_COPY_DEST);
            let mut parts = [D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); 2];
            let mut total = 0u64;
            device.GetCopyableFootprints(&depth_img.GetDesc(), 0, 1, 0, Some(&mut parts[0]), None, None, Some(&mut total));
            let out_at = total.next_multiple_of(512);
            device.GetCopyableFootprints(&out_img.GetDesc(), 0, 1, out_at, Some(&mut parts[1]), None, None, Some(&mut total));
            let cells_at = (out_at + total).next_multiple_of(512);
            let points_at = (cells_at + CELL_BYTES).next_multiple_of(256);
            let glow_at = (points_at + POINT_BYTES).next_multiple_of(256);
            let upload = made(device, D3D12_HEAP_TYPE_UPLOAD, &buffer_desc(glow_at + glow_bytes, false), D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut mapped = std::ptr::null_mut();
            upload.Map(0, None, Some(&mut mapped)).expect("the upload buffer");
            let base = mapped.cast::<u8>();
            let write = |at: u64, v: u32| base.add(at as usize).cast::<u32>().write_unaligned(v);
            for (i, part) in parts.iter().enumerate() {
                for y in 0..h {
                    for x in 0..w {
                        let at = part.Offset + u64::from(y * part.Footprint.RowPitch + x * 4);
                        let v = if i == 0 {
                            let z = depth(x, y);
                            if z >= SKY { 0.0f32.to_bits() } else { (CAMERA[0] / z).to_bits() }
                        } else {
                            pack([before; 3])
                        };
                        write(at, v);
                    }
                }
            }
            for i in 0..CELL_BYTES / 4 {
                write(cells_at + i * 4, 0);
            }
            for (k, v) in [far, far, far, 1.0].into_iter().enumerate() {
                write(cells_at + CELLS * 16 + k as u64 * 4, v.to_bits());
            }
            for i in 0..POINT_BYTES / 16 {
                for (k, v) in [0.0, 0.0, 0.0, far].into_iter().enumerate() {
                    write(points_at + i * 16 + k as u64 * 4, f32::to_bits(v));
                }
            }
            for i in 0..glow_bytes / 4 {
                write(glow_at + i * 4, pack([glow; 3]));
            }
            let uav = |bytes| made(device, D3D12_HEAP_TYPE_DEFAULT, &buffer_desc(bytes, true), D3D12_RESOURCE_STATE_COMMON);
            let (cells, points, stats, skies) = (uav(CELL_BYTES), uav(POINT_BYTES), uav(DIAG_AT as u64 + DIAG_BYTES), uav(SKY_BYTES));
            let (glow_buf, traced, blurred) = (uav(glow_bytes), uav(half_bytes), uav(half_bytes));
            let back = made(device, D3D12_HEAP_TYPE_READBACK, &buffer_desc(total, false), D3D12_RESOURCE_STATE_COPY_DEST);

            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 2,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .expect("a heap");
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let cpu = heap.GetCPUDescriptorHandleForHeapStart().ptr;
            let gpu = heap.GetGPUDescriptorHandleForHeapStart().ptr;
            let mut srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_FLOAT,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                ..Default::default()
            };
            srv.Anonymous.Texture2D = D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 };
            device.CreateShaderResourceView(&depth_img, Some(&srv), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu });
            let mut uav_desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_UINT,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            uav_desc.Anonymous.Texture2D = D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 };
            device.CreateUnorderedAccessView(&out_img, None::<&ID3D12Resource>, Some(&uav_desc), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + step });

            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .expect("a queue");
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            let event = CreateEventW(None, false, false, None).expect("an event");
            let mut submitted = 0u64;
            let mut submit = |list: &ID3D12GraphicsCommandList| {
                list.Close().expect("a closed list");
                queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().expect("a command list"))]);
                submitted += 1;
                queue.Signal(&fence, submitted).expect("a signal");
                fence.SetEventOnCompletion(submitted, event).expect("an event");
                WaitForSingleObject(event, INFINITE);
            };
            let location = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let placed = |r: &ID3D12Resource, part: D3D12_PLACED_SUBRESOURCE_FOOTPRINT| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: part },
            };

            // In: the images and the buffers.
            list.CopyTextureRegion(&location(&depth_img), 0, 0, 0, &placed(&upload, parts[0]), None);
            list.CopyTextureRegion(&location(&out_img), 0, 0, 0, &placed(&upload, parts[1]), None);
            list.CopyBufferRegion(&cells, 0, &upload, cells_at, CELL_BYTES);
            list.CopyBufferRegion(&points, 0, &upload, points_at, POINT_BYTES);
            list.CopyBufferRegion(&glow_buf, 0, &upload, glow_at, glow_bytes);
            list.ResourceBarrier(&[
                crate::host::transition(&depth_img, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                crate::host::transition(&out_img, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS),
            ]);
            submit(&list);

            // Our passes, as `light` records them, and the output back.
            allocator.Reset().expect("a reset");
            list.Reset(&allocator, None).expect("a reset");
            list.SetDescriptorHeaps(&[Some(heap.clone())]);
            let at = [&cells, &points, &stats, &skies, &glow_buf, &traced, &blurred].map(|b| b.GetGPUVirtualAddress());
            bind_raw(
                &list,
                &root,
                &words(1.0, mode, CAMERA, SIZE, half, dark),
                D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu },
                D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu + step as u64 },
                at,
            );
            for (pso, groups) in [(&trace, half), (&blur, half), (&apply, SIZE)] {
                list.SetPipelineState(pso);
                list.Dispatch(groups[0].div_ceil(8), groups[1].div_ceil(8), 1);
                list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() }]);
            }
            list.ResourceBarrier(&[crate::host::transition(&out_img, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let mut part = parts[1];
            part.Offset = 0;
            list.CopyTextureRegion(&placed(&back, part), 0, 0, 0, &location(&out_img), None);
            submit(&list);

            let mut read = std::ptr::null_mut();
            back.Map(0, None, Some(&mut read)).expect("the read-back");
            let read = read.cast::<u8>();
            let mut out = Vec::with_capacity((w * h) as usize);
            for y in 0..h {
                for x in 0..w {
                    out.push(unpack(read.add((y * part.Footprint.RowPitch + x * 4) as usize).cast::<u32>().read_unaligned()));
                }
            }
            Some(out)
        }
    }

    fn at(out: &[[f32; 3]], x: u32, y: u32) -> f32 {
        out[(y * SIZE[0] + x) as usize][1]
    }

    /// A flat wall facing the eye: nothing on it covers any of it, so all
    /// its light is the estimate's from further away, whatever the screen's
    /// light; ours everywhere (`2`).
    #[test]
    fn a_flat_wall_takes_the_light_from_further_away() {
        let Some(out) = run(&|_, _| 5.0, 3.0, 1.0, 2, 7.0, Dark::BEFORE) else {
            return;
        };
        for (x, y) in [(128, 72), (60, 40), (200, 110), (30, 120)] {
            let v = at(&out, x, y);
            assert!((v - 1.0).abs() < 0.03, "({x}, {y}): {v}");
        }
    }

    /// A pit 0.5 m deep and 40 pixels across in such a wall: its rim covers
    /// a little of the pit's middle (some 15% of its light), which takes
    /// the light of the rim from the screen in that share.
    #[test]
    fn a_pit_is_shaded_by_its_rim_and_lit_by_it() {
        let pit = |x: u32, y: u32| if (108..148).contains(&x) && (52..92).contains(&y) { 5.5 } else { 5.0 };
        let (Some(dark), Some(bright)) = (run(&pit, 0.0, 1.0, 2, 7.0, Dark::BEFORE), run(&pit, 2.0, 1.0, 2, 7.0, Dark::BEFORE)) else {
            return;
        };
        let (d, b) = (at(&dark, 128, 72), at(&bright, 128, 72));
        eprintln!("the pit's middle: {d} with a black rim, {b} with a rim of 2");
        assert!((0.7..0.95).contains(&d), "a black rim: {d}");
        assert!((1.05..1.4).contains(&b), "a rim of 2: {b}");
        // (Out on the wall, nothing covers it.)
        assert!((at(&dark, 30, 20) - 1.0).abs() < 0.03, "{}", at(&dark, 30, 20));
    }

    /// Beside (`1`): ours left of the line, the light as it was right of it;
    /// the sky keeps what is there.
    #[test]
    fn beside_leaves_the_right_half_and_the_sky() {
        let half_sky = |_: u32, y: u32| if y < 20 { SKY } else { 5.0 };
        let Some(out) = run(&half_sky, 3.0, 1.0, 1, 7.0, Dark::BEFORE) else {
            return;
        };
        let split = SIZE[0] / 2;
        assert!((at(&out, 40, 72) - 1.0).abs() < 0.03, "ours: {}", at(&out, 40, 72));
        assert!((at(&out, split - 1, 72) - 2.0).abs() < 0.02, "the line: {}", at(&out, split - 1, 72));
        assert_eq!(at(&out, split, 72), 7.0, "as it was");
        assert_eq!(at(&out, 200, 72), 7.0, "as it was");
        assert_eq!(at(&out, 40, 5), 7.0, "the sky");
    }

    /// In place (`3`): ours everywhere, with no line; the sky keeps what
    /// is there.
    #[test]
    fn in_place_writes_all_but_the_sky() {
        let half_sky = |_: u32, y: u32| if y < 20 { SKY } else { 5.0 };
        let Some(out) = run(&half_sky, 3.0, 1.0, super::super::front::IN_PLACE, 7.0, Dark::BEFORE) else {
            return;
        };
        let split = SIZE[0] / 2;
        for x in [40, split - 1, split, 200] {
            assert!((at(&out, x, 72) - 1.0).abs() < 0.03, "ours at {x}: {}", at(&out, x, 72));
        }
        assert_eq!(at(&out, 40, 5), 7.0, "the sky");
    }

    /// The setting: a number from 0 to 3, rounded; anything else off.
    #[test]
    fn the_view_is_off_unless_asked() {
        assert_eq!(parse(None), 0.0);
        assert_eq!(parse(Some("1")), 1.0);
        assert_eq!(parse(Some(" 2 ")), 2.0);
        assert_eq!(parse(Some("1.6")), 2.0);
        assert_eq!(parse(Some("3")), 3.0);
        assert_eq!(parse(Some("7")), 3.0);
        assert_eq!(parse(Some("-1")), 0.0);
        assert_eq!(parse(Some("on")), 0.0);
        assert_eq!(parse(Some("NaN")), 0.0);
    }

    /// The constants where the source reads them.
    #[test]
    fn the_words_are_where_the_source_reads_them() {
        let dark = Dark { floor: 0.6, sky: 1, glow_cap: 8.0, more: 0 };
        let w = words(0.75, 1, [0.1, 0.45], [1920, 1080], [960, 540], dark);
        assert_eq!(f32::from_bits(w[0]), 0.75);
        assert_eq!(w[1], 1);
        assert_eq!(f32::from_bits(w[3]), RADIUS);
        assert_eq!([f32::from_bits(w[4]), f32::from_bits(w[5])], [0.1, 0.45]);
        assert_eq!([w[6], w[7], w[8], w[9]], [1920, 1080, 960, 540]);
        assert_eq!(f32::from_bits(w[10]), THICKNESS);
        // The fixes for dark places, in `strength`, `probe` and
        // `floor_light`.
        assert_eq!(f32::from_bits(w[2]), 8.0);
        assert_eq!(w[11], 1);
        assert_eq!(f32::from_bits(w[15]), 0.6);
        assert_eq!(words(0.75, 1, [0.1, 0.45], [1920, 1080], [960, 540], Dark::BEFORE)[15], 0);
        // The next fixes beside the sky's bit, and the frame above them.
        let more = Dark { more: SOFT_GLOW | TURN, ..dark }.at_frame(21);
        assert_eq!(words(0.75, 1, [0.1, 0.45], [1920, 1080], [960, 540], more)[11], 1 | SOFT_GLOW | TURN | (5 << TURN_FRAME_SHIFT));
        assert!(GI_SOURCE.contains("GI_SOFT_GLOW = 2u, GI_WIDE_NORMALS = 4u, GI_TURN = 8u, GI_THICK_FAR = 16u, GI_FAST_TRACE = 32u"));
        assert_eq!((SOFT_GLOW, WIDE_NORMALS, TURN, THICK_FAR, FAST_TRACE, TURN_FRAME_SHIFT), (2, 4, 8, 16, 32, 8));
        // (`level`, `constant`, `strength`, `radius`, `near`, `tan_y`,
        // `width`, `height`, `follow`, `most`, `air` in `Set`.)
        assert!(SOURCE.contains("float level; float constant; float strength; float radius;"));
        assert!(SOURCE.contains("float near; float tan_y; uint width; uint height;"));
        assert!(SOURCE.contains("float follow; float most; float air; uint probe;"));
        assert!(SOURCE.contains("float jump; float fresh; float dt; float floor_light;"));
        // (None of the stand-in's helpers our passes call reads them.)
        for helper in ["float3 seen(", "float3 normal_at(", "float noise_at(", "void around(", "float title_light(", "float shut(", "float room_sky_lit_of("] {
            let at = SOURCE.find(helper).unwrap_or_else(|| panic!("{helper}"));
            let body = &SOURCE[at..at + SOURCE[at..].find("
}
").unwrap_or_else(|| panic!("{helper}'s end"))];
            for word in ["strength", "probe &", "probe >>", "floor_light"] {
                assert!(!body.contains(word), "{helper} reads {word}");
            }
        }
    }

    /// The fixes for dark places: as before unless asked for, each in its
    /// range.
    #[test]
    fn the_fixes_for_dark_places_are_off_unless_asked() {
        assert_eq!(Dark::from(None, None, None), Dark::BEFORE);
        assert_eq!(Dark::from(Some(""), Some("0"), Some("nonsense")), Dark::BEFORE);
        let d = Dark::from(Some(" 0.8 "), Some("1"), Some("6"));
        assert_eq!(d, Dark { floor: 0.8, sky: 1, glow_cap: 6.0, more: 0 });
        assert_eq!(Dark::from(Some("3"), Some("on"), Some("0.1")), Dark { floor: 1.0, sky: 1, glow_cap: 0.5, more: 0 });
        assert_eq!(Dark::from(Some("-1"), Some("2"), Some("100")), Dark { floor: 0.0, sky: 0, glow_cap: GLOW_CAP, more: 0 });
        assert_eq!(Dark::from(Some("NaN"), None, Some("0")), Dark::BEFORE);
        // The next ones, each on its own; the frame only with the turn.
        assert_eq!(Dark::BEFORE.with_more([None, Some(""), Some("0"), Some("yes"), None]), Dark::BEFORE);
        assert_eq!(Dark::BEFORE.with_more([Some("1"), None, None, None, None]).more, SOFT_GLOW);
        assert_eq!(Dark::BEFORE.with_more([None, Some(" on "), None, Some("1"), None]).more, WIDE_NORMALS | THICK_FAR);
        assert_eq!(Dark::BEFORE.with_more([None, None, None, None, Some("1")]).more, FAST_TRACE);
        assert_eq!(Dark::BEFORE.at_frame(37), Dark::BEFORE);
        assert_eq!(Dark::BEFORE.with_more([None, None, Some("1"), None, None]).at_frame(37).more, TURN | (5 << TURN_FRAME_SHIFT));
    }

    /// With a floor ours is never darker than that share of the light as it
    /// was; above it ours is left alone.
    #[test]
    fn a_floor_keeps_ours_from_falling_below_the_light_as_it_was() {
        let floor = |share| Dark { floor: share, ..Dark::BEFORE };
        // Ours on a flat wall is the estimate's 1.0; the light as it was 7.
        let (Some(full), Some(half), Some(low)) = (
            run(&|_, _| 5.0, 3.0, 1.0, 2, 7.0, floor(1.0)),
            run(&|_, _| 5.0, 3.0, 1.0, 2, 7.0, floor(0.5)),
            run(&|_, _| 5.0, 3.0, 1.0, 2, 1.5, floor(0.5)),
        ) else {
            return;
        };
        for (x, y) in [(128, 72), (30, 120)] {
            assert!((at(&full, x, y) - 7.0).abs() < 0.1, "a floor of 1: {}", at(&full, x, y));
            assert!((at(&half, x, y) - 3.5).abs() < 0.05, "a floor of 0.5: {}", at(&half, x, y));
            assert!((at(&low, x, y) - 1.0).abs() < 0.03, "ours above the floor: {}", at(&low, x, y));
        }
    }

    /// With the next fixes all on (a soft glow, wide normals, the turn at
    /// some frame, thickness growing far off), a flat wall still takes the
    /// light from further away and the pit's middle its rim's share: they
    /// move ours on real scenes, not on these.
    #[test]
    fn the_next_fixes_keep_the_made_up_scenes_as_they_were() {
        let all = Dark { more: SOFT_GLOW | WIDE_NORMALS | TURN | THICK_FAR, ..Dark::BEFORE }.at_frame(11);
        let pit = |x: u32, y: u32| if (108..148).contains(&x) && (52..92).contains(&y) { 5.5 } else { 5.0 };
        let (Some(wall), Some(dark), Some(bright)) =
            (run(&|_, _| 5.0, 3.0, 1.0, 2, 7.0, all), run(&pit, 0.0, 1.0, 2, 7.0, all), run(&pit, 2.0, 1.0, 2, 7.0, all))
        else {
            return;
        };
        for (x, y) in [(128, 72), (60, 40), (200, 110), (30, 120)] {
            assert!((at(&wall, x, y) - 1.0).abs() < 0.03, "the wall at ({x}, {y}): {}", at(&wall, x, y));
        }
        let (d, b) = (at(&dark, 128, 72), at(&bright, 128, 72));
        eprintln!("with the next fixes, the pit's middle: {d} with a black rim, {b} with a rim of 2");
        assert!((0.7..0.95).contains(&d), "a black rim: {d}");
        assert!((1.05..1.4).contains(&b), "a rim of 2: {b}");
    }

    /// The fast trace gives what the trace gave, but for rounding: on the
    /// pit, a slope and steps, texel for texel.
    #[test]
    fn the_fast_trace_finds_the_same_light() {
        let fast = Dark { more: FAST_TRACE, ..Dark::BEFORE };
        let pit = |x: u32, y: u32| -> f32 { if (108..148).contains(&x) && (52..92).contains(&y) { 5.5 } else { 5.0 } };
        let slope = |x: u32, _: u32| -> f32 { 3.0 + x as f32 * 0.03 };
        let steps = |x: u32, y: u32| -> f32 { 4.0 + ((x / 16 + y / 24) % 3) as f32 * 0.4 };
        for (name, scene) in [("pit", &pit as &dyn Fn(u32, u32) -> f32), ("slope", &slope), ("steps", &steps)] {
            let (Some(a), Some(b)) = (run(scene, 2.0, 1.0, 2, 7.0, Dark::BEFORE), run(scene, 2.0, 1.0, 2, 7.0, fast)) else {
                return;
            };
            let most = a.iter().zip(&b).map(|(p, q)| (p[1] - q[1]).abs() / p[1].max(1e-3)).fold(0.0f32, f32::max);
            eprintln!("{name}: the fast trace differs by at most {:.4}%", most * 100.0);
            assert!(most < 0.02, "{name}: {most}");
        }
    }

    /// Our passes compile with the stand-in's source before them.
    #[test]
    fn our_passes_compile() {
        let source = source();
        for (part, entry) in [
            ("GI_KEEP", s!("keep_glow")),
            ("GI_TRACE", s!("trace")),
            ("GI_BLUR", s!("blur")),
            ("GI_APPLY", s!("apply")),
        ] {
            crate::host::compile(&format!("#define {part}\n{source}"), entry, s!("cs_5_1"))
                .unwrap_or_else(|e| panic!("{part}: {e}"));
        }
    }
}
