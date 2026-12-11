//! Frame generation's in-between frame made by motion search of our own
//! (`MUD_FRAMEGEN_MOTION=1`; off; no longer offered in the menu), in place of FSR's
//! interpolation inside FFX's frame-generation swap chain, which still paces
//! and presents the frames ([`crate::framegen`]'s `generate`).
//!
//! Ported from the user's capture viewer "Playstation Window" (its
//! `hdr/luma`, `down`, `search`, `median`, `select` and `smooth` passes and
//! its window shader's in-between frame), which makes in-between frames of
//! a capture card's picture that way: once per real frame, a brightness
//! pyramid of it (1/2 to 1/64 of 1600 pixels wide), bilateral block
//! matching between the last real frame and this one from the coarsest level
//! to the finest (each point of the in-between frame finds the motion v for
//! which the last frame at p - v/2 matches this one at p + v/2), a vector
//! median at each level, a wide consensus re-search and a tall spread-out
//! refinement at the finest, then every pixel's choice among the motions
//! around it (judged on the pictures themselves) and a clean-up; then each
//! in-between frame in one pass: the last frame moved forward by t of the
//! motion and this one back by the rest, blended by time, with bicubic
//! samples, falling back softly to the nearer frame where nothing matches.
//!
//! With the game's own motion (`MUD_FRAMEGEN_GAME_MOTION`, on): the
//! motion vectors and depth the upscaler was given are stashed at frame
//! generation's prepare pass, on the game's list ([`stash`]: each pixel the
//! motion of the nearest surface around it, as the picture moved from the
//! last frame to this one), and stand in for the whole search; the per-pixel
//! choice still judges them on the pictures (the HUD, which the game's motion
//! does not know, stays still that way). Without a stash for the frame (the
//! game's menus, the first frame), the search.
//!
//! The new method (`MUD_FRAMEGEN_VECTORS`; on, the only one the menu offers; in place of
//! the above while on; `docs/framegen-plan.md`): from the stash alone, no
//! search and no choice on the pictures. For each in-between time, the motion
//! there (each point the surface that reaches it, found from this frame's
//! motion by fixed-point steps, the nearest of those that land), then the
//! frame: this one and the last sampled along it and blended by time, the
//! scene read from the HUD-less pictures and the HUD this frame's, unmoved.
//! Without a stash for the frame, FSR's interpolation.
//!
//! Here the passes are compute shaders on the list FFX hands its
//! generation callback, with descriptor tables of our own heap; this frame
//! is FFX's copy of the real frame about to be presented, the last one our
//! own copy of it (RGBA16F), the outputs FFX's in-between frames. Any part
//! that cannot be done (an output without unordered access, a format the
//! card cannot store to) leaves the request to FSR's interpolation.

use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};

/// Levels of the brightness pyramid, finest first.
const LEVELS: usize = 6;
/// Search steps at each level (finest .. coarsest; the coarsest about
/// +-380 pixels of a 1600-wide level).
const RADIUS: [u32; LEVELS] = [2, 2, 2, 2, 2, 6];
/// Patch half-sizes at each level (5 x 5 .. 9 x 9).
const PATCH: [u32; LEVELS] = [2, 2, 2, 2, 3, 4];
/// Cost per pixel of difference from the predicted motion.
const PENALTY: f32 = 0.15;
/// The finest level's width, whatever the picture's (its height by the
/// picture's shape).
const BASE_WIDTH: u32 = 1600;
/// The per-pixel choice at most this size (smaller pictures: theirs).
const CHOICE_MOST: [u32; 2] = [2560, 1440];
/// The new method's motion at the in-between time at most this size (the
/// render size of a 4K picture upscaled 2x; smaller pictures: theirs).
const MOTION_MOST: [u32; 2] = [1920, 1080];
/// Descriptors of our heap (a ring; a frame takes some 150).
const DESCRIPTORS: u32 = 8192;
/// Stashes of the game's motion kept (a ring by the prepare pass's number).
const STASHES: usize = 4;

/// Whether in-between frames are made here ([`crate::live::FRAMEGEN_MOTION`],
/// or the new method, [`crate::live::FRAMEGEN_VECTORS`]).
pub(crate) fn on() -> bool {
    crate::live::FRAMEGEN_MOTION.get() || crate::live::FRAMEGEN_VECTORS.get()
}

/// Whether the game's motion vectors are stashed at the prepare pass: for the
/// new method, the Playstation Window's use of them
/// ([`crate::live::FRAMEGEN_GAME_MOTION`]) or a debug view.
pub(crate) fn stash_wanted() -> bool {
    on() && (crate::live::FRAMEGEN_VECTORS.get() || crate::live::FRAMEGEN_GAME_MOTION.get() || view() > 0)
}

/// What makes the in-between frames, for the fps counter (none: FSR).
pub(crate) fn method_label() -> Option<&'static str> {
    if !on() {
        None
    } else if view() == 6 {
        // (Debug view 6: what the game hands over beside motion and depth.)
        static LINE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        Some(match INPUTS_SEEN.get() {
            Some(seen) => LINE.get_or_init(|| format!("view 6 · {seen}")).as_str(),
            None => "view 6 · no game motion yet",
        })
    } else if crate::live::FRAMEGEN_VECTORS.get() {
        Some("game vectors (new)")
    } else if crate::live::FRAMEGEN_GAME_MOTION.get() {
        Some("window · game motion")
    } else {
        Some("window · picture search")
    }
}

pub(crate) const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t0, numDescriptors=6)), DescriptorTable(UAV(u0)), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP, addressW=TEXTURE_ADDRESS_CLAMP), StaticSampler(s1, filter=FILTER_MIN_MAG_MIP_POINT, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP, addressW=TEXTURE_ADDRESS_CLAMP)"
// sz: this target's width, height, 1/width, 1/height; prm, ext, more: the
// pass's own.
cbuffer Set : register(b0) { float4 sz; float4 prm; float4 ext; float4 more; };
Texture2D<float4> T0 : register(t0);
Texture2D<float4> T1 : register(t1);
Texture2D<float4> T2 : register(t2);
Texture2D<float4> T3 : register(t3);
Texture2D<float4> T4 : register(t4);
// A sixth input, for the passes that take one (`pass_six`): the frame before
// the last one (MUD_FRAMEGEN_THREE).
Texture2D<float4> T5 : register(t5);
// The depth's stencil plane where the stash reads it in place of T2.
Texture2D<uint4> SP : register(t2);
RWTexture2D<float4> O : register(u0);
SamplerState lin : register(s0);
SamplerState pnt : register(s1);
static const float3 LUMA = float3(0.299, 0.587, 0.114);
// The stash's depth as log2 of nearness (MUD_FRAMEGEN_DEPTH_LOG), set by the
// passes that read it: precise far away, where a half float of the depth
// itself runs out (the same-surface check failing or passing wrongly on the
// background seen at speed), at no extra memory.
static bool LOGZ = false;

#define BEGIN uint2 id = di.xy; if (id.x >= (uint)sz.x || id.y >= (uint)sz.y) return; float2 fc = float2(id) + 0.5;

// Step 1: the picture (T0) -> brightness at the finest level's size: four
// bilinear taps a quarter texel of this level apart.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void luma(uint3 di : SV_DispatchThreadID) {
    BEGIN
    float2 u = fc * sz.zw;
    float2 d = 0.25 * sz.zw;
    float3 c = T0.SampleLevel(lin, u + float2(-d.x, -d.y), 0).rgb + T0.SampleLevel(lin, u + float2(d.x, -d.y), 0).rgb
             + T0.SampleLevel(lin, u + float2(-d.x, d.y), 0).rgb + T0.SampleLevel(lin, u + float2(d.x, d.y), 0).rgb;
    O[id] = float4(dot(max(c, 0.0) * 0.25, LUMA), 0.0, 0.0, 1.0);
}

// Step 2: halve (one bilinear tap in the middle of each 2 x 2 block).
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void down(uint3 di : SV_DispatchThreadID) {
    BEGIN
    O[id] = float4(T0.SampleLevel(lin, fc * sz.zw, 0).r, 0.0, 0.0, 1.0);
}

// Step 3: bilateral block matching, coarse to fine. T0 the last frame's
// level, T1 this frame's, T2 the coarser level's motion, T3 the last
// frame's final motion. prm: x = radius + 16 x patch half-size + 256 x patch
// sample spacing + 4096 x step spacing, y = has a coarser level, z = penalty
// per pixel away from the prediction, w = the last motion is valid.
static int PH;
static int RAD;
static float DIL;
static float STEP;
static float2 gpred;
static float2 pv;

float cost(float2 u, float2 v) {
    float c = 0.0;
    float n = 25.0 / float((2 * PH + 1) * (2 * PH + 1));
    [loop] for (int y = -PH; y <= PH; y++) {
        [loop] for (int x = -PH; x <= PH; x++) {
            float2 q = u + float2(float(x), float(y)) * DIL * sz.zw;
            float a = T0.SampleLevel(lin, q - 0.5 * v, 0).r;
            float b = T1.SampleLevel(lin, q + 0.5 * v, 0).r;
            c += abs(a - b) / (0.5 * (a + b) + 0.25) * n;
        }
    }
    return c;
}

// Motion costs a little in itself (standing still wins where nothing tells
// motions apart), and every candidate pays for its distance to the nearer of
// the coarser level's motion and this spot's motion last frame.
float prior(float2 v) {
    float d = length((v - gpred) * sz.xy);
    if (prm.w > 0.5) d = min(d, length((v - pv) * sz.xy));
    float mc = prm.y > 0.5 ? 0.01 : 0.08;
    return prm.z * d + mc * length(v * sz.xy);
}

void consider(float2 u, float2 v, inout float best, inout float2 bv) {
    float c = cost(u, v) + prior(v);
    if (c < best) { best = c; bv = v; }
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void search(uint3 di : SV_DispatchThreadID) {
    BEGIN
    float2 u = fc * sz.zw;
    int pk = int(prm.x + 0.5);
    RAD = pk % 16;
    PH = (pk / 16) % 16;
    DIL = float(max(1, (pk / 256) % 16));
    STEP = float(max(1, (pk / 4096) % 16));
    float2 pred = prm.y > 0.5 ? T2.SampleLevel(lin, u, 0).xy : float2(0.0, 0.0);
    pv = prm.w > 0.5 ? T3.SampleLevel(lin, u, 0).xy : pred;
    gpred = pred;
    float best = 1e9;
    float2 bv = pred;
    consider(u, pred, best, bv);
    consider(u, float2(0.0, 0.0), best, bv);
    if (prm.w > 0.5) consider(u, T3.SampleLevel(lin, u, 0).xy, best, bv);
    if (prm.y > 0.5) {
        uint cw, ch;
        T2.GetDimensions(cw, ch);
        float2 cs = 1.0 / float2(cw, ch);
        [loop] for (int j = -1; j <= 1; j++)
            [loop] for (int i = -1; i <= 1; i++)
                if (i != 0 || j != 0) consider(u, T2.SampleLevel(lin, u + float2(float(i), float(j)) * cs, 0).xy, best, bv);
    }
    float2 base = bv;
    [loop] for (int j = -RAD; j <= RAD; j++)
        [loop] for (int i = -RAD; i <= RAD; i++)
            if (i != 0 || j != 0) consider(u, base + float2(float(i), float(j)) * STEP * sz.zw, best, bv);
    float2 b2 = bv;
    [loop] for (int j2 = -1; j2 <= 1; j2++)
        [loop] for (int i2 = -1; i2 <= 1; i2++)
            if (i2 != 0 || j2 != 0) consider(u, b2 + float2(float(i2), float(j2)) * 0.5 * sz.zw, best, bv);
    O[id] = float4(clamp(bv, -0.25, 0.25), best, 1.0);
}

// Step 4: 3 x 3 vector median (prm.x: spacing in texels, 0 = 1).
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void median(uint3 di : SV_DispatchThreadID) {
    BEGIN
    int2 p = int2(id);
    int2 m = int2(sz.xy) - 1;
    int sp = max(1, int(prm.x));
    float2 v[9];
    int n = 0;
    [unroll] for (int y = -1; y <= 1; y++)
        [unroll] for (int x = -1; x <= 1; x++)
            v[n++] = T0.Load(int3(clamp(p + int2(x, y) * sp, int2(0, 0), m), 0)).xy;
    int bi = 4;
    float bs = 1e9;
    [unroll] for (int i = 0; i < 9; i++) {
        float s = 0.0;
        [unroll] for (int k = 0; k < 9; k++) s += length(v[i] - v[k]);
        if (s < bs) { bs = s; bi = i; }
    }
    O[id] = float4(v[bi], 0.0, 1.0);
}

// Step 5: every point of the in-between frames picks its motion among the
// smoothed one here, the 9 of the estimate around it and none, by how well
// the two moved frames agree at the halfway time (5 points 2 pixels apart).
// T0 the last frame, T1 this one, T2 the motion; prm: the picture's width,
// height, 1/width, 1/height.
float maxc(float3 v) { return max(v.r, max(v.g, v.b)); }

float differ(float2 qx, float2 qy) {
    static const float2 o5[5] = { float2(0.0, 0.0), float2(2.0, 0.0), float2(-2.0, 0.0), float2(0.0, 2.0), float2(0.0, -2.0) };
    float e = 0.0;
    [unroll] for (int k = 0; k < 5; k++) {
        float2 d = o5[k] * prm.zw;
        float3 a = max(T0.SampleLevel(lin, qx + d, 0).rgb, 0.0);
        float3 b = max(T1.SampleLevel(lin, qy + d, 0).rgb, 0.0);
        e += maxc(abs(a - b)) / (maxc(0.5 * (a + b)) + 0.25);
    }
    return e * 0.2;
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void choose(uint3 di : SV_DispatchThreadID) {
    BEGIN
    float2 u = fc * sz.zw;
    uint fw, fh;
    T2.GetDimensions(fw, fh);
    int2 fs = int2(fw, fh);
    int2 c0 = int2(floor(u * float2(fs)));
    float2 vs = T2.SampleLevel(lin, u, 0).xy;
    float2 bv = vs;
    float be = differ(u - 0.5 * vs, u + 0.5 * vs) - 0.05;
    [loop] for (int j = -1; j <= 1; j++)
        [loop] for (int i = -1; i <= 1; i++) {
            float2 v = T2.Load(int3(clamp(c0 + int2(i, j), int2(0, 0), fs - 1), 0)).xy;
            float e = differ(u - 0.5 * v, u + 0.5 * v) + 0.004 * length((v - vs) * prm.xy);
            if (e < be) { be = e; bv = v; }
        }
    float e0 = differ(u, u);
    if (e0 < be) { be = e0; bv = float2(0.0, 0.0); }
    O[id] = float4(bv, max(be, 0.0), 0.0);
}

// Step 6: clean-up of the choices: a 3 x 3 vector median 2 pixels apart, and
// the mismatch averaged over 5 x 5 points 2 pixels apart.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void smooth(uint3 di : SV_DispatchThreadID) {
    BEGIN
    int2 p = int2(id);
    int2 m = int2(sz.xy) - 1;
    float4 c[9];
    int n = 0;
    [unroll] for (int y = -1; y <= 1; y++)
        [unroll] for (int x = -1; x <= 1; x++)
            c[n++] = T0.Load(int3(clamp(p + 2 * int2(x, y), int2(0, 0), m), 0));
    int bi = 4;
    float bs = 1e9;
    [unroll] for (int i = 0; i < 9; i++) {
        float s = 0.0;
        [unroll] for (int k = 0; k < 9; k++) s += length(c[i].xy - c[k].xy) + (c[i].w != c[k].w ? 0.002 : 0.0);
        if (s < bs) { bs = s; bi = i; }
    }
    float e = 0.0;
    [loop] for (int y2 = -2; y2 <= 2; y2++)
        [loop] for (int x2 = -2; x2 <= 2; x2++)
            e += T0.Load(int3(clamp(p + 2 * int2(x2, y2), int2(0, 0), m), 0)).z;
    O[id] = float4(c[bi].xy, e / 25.0, c[bi].w);
}

// The in-between frame at time t (prm.x): the last frame (T0) moved forward
// by t of each point's motion and this one (T1) back by the rest, blended
// by time, bicubic (Catmull-Rom from 9 bilinear taps); where the motion does
// not match well it blends towards the nearer real frame, moved. T2 the
// cleaned choice. prm.y: 1 with a last frame (0: this frame as it is).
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

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void between(uint3 di : SV_DispatchThreadID) {
    BEGIN
    if (prm.y < 0.5) {
        O[id] = float4(T1.Load(int3(int2(id), 0)).rgb, 1.0);
        return;
    }
    float t = prm.x;
    float2 u = fc * sz.zw;
    uint sw, sh;
    T2.GetDimensions(sw, sh);
    float4 c = T2.Load(int3(clamp(int2(u * float2(sw, sh)), int2(0, 0), int2(sw, sh) - 1), 0));
    float2 v = c.xy;
    float2 ua = u - t * v, ub = u + (1.0 - t) * v;
    bool ina = all(ua >= 0.0) && all(ua <= 1.0);
    bool inb = all(ub >= 0.0) && all(ub <= 1.0);
    float3 o;
    if (!ina || !inb) {
        float3 a0 = T0.Load(int3(int2(id), 0)).rgb, b0 = T1.Load(int3(int2(id), 0)).rgb;
        if (!ina && !inb) o = t < 0.5 ? a0 : b0;
        else o = ina ? cubic(T0, ua) : cubic(T1, ub);
    } else {
        float3 a = cubic(T0, ua), b = cubic(T1, ub);
        float3 moved = lerp(a, b, t);
        float3 nearest = t < 0.5 ? a : b;
        o = lerp(moved, nearest, smoothstep(0.2, 0.5, c.z));
    }
    O[id] = float4(o, 1.0);
}

// The game's motion, stashed at the prepare pass (on the game's list), at
// the render size (sz): T0 its motion vectors, T1 its depth. Each pixel takes
// the vector of the nearest surface of the 3 x 3 around it (edges move with
// what is in front), as the motion from the last frame to this one in shares
// of the picture: the game's vector times its scale (prm.xy) is in pixels of
// its own grid (ext.xy times the render size) and points to where the pixel
// was. prm.z: 1 for depth that is larger near.
// The fourth channel, 1 unless ext.w's bits ask (1: SP the depth's stencil
// plane, its bits kept ext.z; 2: T3 the reactive mask; 4: T4 the
// transparency mask, at the render size), holds the surface's stencil class
// and how reactive it is: class x 8 + level (0 to 7), exact in a half float.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void stash(uint3 di : SV_DispatchThreadID) {
    BEGIN
    int2 p = int2(id);
    int2 m = int2(sz.xy) - 1;
    float best = -3.4e38;
    int2 at = p;
    [unroll] for (int y = -1; y <= 1; y++)
        [unroll] for (int x = -1; x <= 1; x++) {
            int2 q = clamp(p + int2(x, y), int2(0, 0), m);
            float d = T1.Load(int3(q, 0)).r;
            float k = prm.z > 0.5 ? d : -d;
            if (k > best) { best = k; at = q; }
        }
    float2 grid = sz.xy * ext.xy;
    float2 mv = T0.Load(int3(int2((float2(at) + 0.5) * ext.xy), 0)).xy * prm.xy;
    float2 v = -mv / grid;
    if (any(isnan(v)) || any(isinf(v))) v = 0.0;
    float d = T1.Load(int3(at, 0)).r;
    uint fl = (uint)(ext.w + 0.5);
    float w = 1.0;
    if (fl != 0u) {
        uint cls = (fl & 1u) != 0u ? (SP.Load(int3(at, 0)).g & (uint)(ext.z + 0.5) & 255u) : 0u;
        // (Reactive things have no depth of their own: this pixel's or the
        // nearest surface's, the larger.)
        float r = 0.0;
        if ((fl & 2u) != 0u) r = max(T3.Load(int3(p, 0)).r, T3.Load(int3(at, 0)).r);
        if ((fl & 4u) != 0u) r = max(r, 0.5 * max(T4.Load(int3(p, 0)).r, T4.Load(int3(at, 0)).r));
        w = float(cls) * 8.0 + round(saturate(r) * 7.0);
    }
    float z = isnan(d) ? 0.0 : d;
    // (prm.w 1: log2 of nearness, MUD_FRAMEGEN_DEPTH_LOG.)
    if (prm.w > 0.5) z = log2(max(prm.z > 0.5 ? z : 1.0 - z, 1e-30));
    O[id] = float4(clamp(v, -0.5, 0.5), z, w);
}

// The largest motion in each tile of the picture (xy), and the motion of its
// farthest surface (zw: the background's, for MUD_FRAMEGEN_BACKFILL) (sz: the
// tiles; T0 the stash, prm.xy its used share; prm.z 1 for depth larger near,
// prm.w 1 for the stash's log nearness),
// from 8 x 8 points of it.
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
            float nk = (prm.w > 0.5 || prm.z > 0.5) ? s.z : -s.z;
            if (nk < far) { far = nk; fv = s.xy; }
        }
    O[id] = float4(bv, fv);
}

// The stashed motion (T0, its used share prm.xy; T1 its tiles) as the
// in-between frames' motion field at this target's size, in shares of the
// frame: the picture is the rectangle ext (left, top, width, height in
// shares of the frame); outside it, none. The game's motion is where things
// are in this frame; at time t (prm.z) a thing is (1 - t) of its motion back
// from there. So each point tries motions (its own, its own one step on, none,
// and the largest of each tile around) and keeps one that lands, that far on,
// on a pixel moving so (within a pixel and a tenth of the motion), the
// nearest such (prm.w: 1 for depth larger near); with none, the one that
// misses least (the choice after judges it on the pictures).
float4 at_b(float2 pu) { return T0.SampleLevel(pnt, saturate(pu) * prm.xy, 0); }

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void gameflow(uint3 di : SV_DispatchThreadID) {
    BEGIN
    float2 u = fc * sz.zw;
    float2 pu = (u - ext.xy) / max(ext.zw, 1e-6);
    if (any(pu < 0.0) || any(pu > 1.0)) { O[id] = float4(0.0, 0.0, 0.0, 1.0); return; }
    float t = prm.z;
    uint sw, sh, tw, th;
    T0.GetDimensions(sw, sh);
    T1.GetDimensions(tw, th);
    // (The tiles' last row is the cut verdict's, `cuts`.)
    th -= 1;
    float2 rs = prm.xy * float2(sw, sh);
    int2 tm = int2(tw, th) - 1;
    int2 tc = clamp(int2(floor(pu * float2(tw, th))), int2(0, 0), tm);
    float near = prm.w > 0.5 ? 1.0 : -1.0;
    float4 here = at_b(pu);
    float2 cand[12];
    cand[0] = here.xy;
    cand[1] = at_b(pu + (1.0 - t) * here.xy).xy;
    cand[2] = float2(0.0, 0.0);
    int n = 3;
    [unroll] for (int j = -1; j <= 1; j++)
        [unroll] for (int i = -1; i <= 1; i++)
            cand[n++] = T1.Load(int3(clamp(tc + int2(i, j), int2(0, 0), tm), 0)).xy;
    bool found = false;
    float bd = -3.4e38, be = 3.4e38;
    float2 bv = here.xy;
    [unroll] for (int k = 0; k < 12; k++) {
        float2 v = cand[k];
        float4 s = at_b(pu + (1.0 - t) * v);
        float e = length((s.xy - v) * rs);
        float d = s.z * near;
        if (e < 1.0 + 0.1 * length(v * rs)) {
            if (!found || d > bd) { found = true; bd = d; bv = v; }
        } else if (!found && e < be) {
            be = e;
            bv = v;
        }
    }
    O[id] = float4(bv * ext.zw, 0.0, 1.0);
}

// The new method (`crate::live::FRAMEGEN_VECTORS`), step 1: the motion at
// time t (prm.z) over the picture, at this target's size, from this frame's
// stash (T0, its used share prm.xy; T1 its tiles). The stash holds each
// surface's motion from the last frame to this one where it is in this one;
// at time t it is (1 - t) of that motion back. So each point x looks for the
// p with p - (1 - t) v(p) = x: three fixed-point steps from each of its own
// motion, none and the largest of each tile around. Of the starts that land
// (within a pixel and a twentieth of the motion), the nearest surface (prm.w:
// 1 for depth larger near); with none landing, the one that misses least (one
// that leaves the picture last: that surface is out of this frame).
//
// With the depth checks (ext.z 1: T2 the last frame's stash, its used share
// ext.xy), which frame each point is taken from:
// - a surface of this frame that lands: its partner in the last frame is t of
//   its motion back; if the last frame's depth there is of the same surface
//   (and, ext.w 1, its motion there and a pixel around agrees: a surface
//   keeps its motion from one frame to the next, while a car the camera
//   follows and the road under it can be as near as each other but never
//   move alike), both frames,
//   blended by time; if not, the last frame saw something else there (a car
//   since moved away): this frame alone;
// - none lands (what this frame hides, as just ahead of a moving car): the
//   surface the last frame saw, carried on as it moved into the last frame
//   (q + t v_last(q) = x, the same steps from its own motion, none and the
//   tiles), the nearest that lands: the last frame alone;
// - neither: the nearer real frame, unmoved.
// Without them, both frames everywhere (the least-missing motion where none
// lands). Out: the motion in shares of the picture, this frame's weight in
// the blend, and how it was made (1 this frame's surface, 0.5 the last
// frame's, 0 neither, 0.75 by the picture checks).
//
// ext.w's bits: 1 the motion checks; 2 the picture checks (T3 the last frame,
// T4 this one, HUD-less where given; more: the picture's rectangle in shares
// of the frame): where both frames would be blended but their pictures along
// the motion differ (a shadow moving with its car over a road that does not,
// a car's lights and their glow), the motion among its own, none and the
// tiles' whose pictures agree, or this frame alone; and where this frame
// alone is taken for the last frame's depth (the road nearing the camera
// while driving forward) but the pictures along the motion differ (the
// shadow of the car the camera follows, still on the screen over a road
// that streams by), this frame moved by such a motion; 4 the edge motion: where
// every start leaves the picture (this frame's surface there is out of it,
// the bands at the edges while moving), the last frame moved on by this
// frame's motion at the edge, as just inside, not by its own (slower where
// the motion speeds up), so the band has no seam; only where the last frame
// moved that way at least about a third as fast (not a car the camera
// follows, still on the screen just above the band).
// 8 the motion path: where both frames are blended (and in the edge band),
// both samples moved by k = (a / 2) t (1 - t), a this frame's motion less the
// last frame's at the partner (a surface speeding up or turning), at most 3
// pixels; 16 the stencil classes (the stash's fourth channel): the partner of
// the same class too, and on a classed surface (a car) the picture checks
// strict (0.12) and failing them the nearer real frame whole; 32 the reactive
// level: the blend pulled toward the nearer real frame by it.
//
// Out (an RGBA32F target): the motion and this frame's weight rounded as half
// floats (as the target held them before), and in the fourth channel how the
// point was made (0 neither, 1 the last frame's, 2 by the picture checks, 3
// this frame's surface, 4 filled by the background's motion, 5 one real frame
// whole by the speed rule) plus 8 n, n the path's k packed (0: none; else
// (kx + 512) x 1024 + ky + 512, in 1/65536 of the picture): an integer under
// 2^23, exact.
float4 at_last(float2 pu) { return T2.SampleLevel(pnt, saturate(pu) * ext.xy, 0); }

float4 packed(float2 v, float wc, float made, float2 k) {
    float n = 0.0;
    if (any(k != 0.0)) {
        int2 q = clamp(int2(round(k * 65536.0)), int2(-511, -511), int2(511, 511));
        if (any(q != 0)) n = float((q.x + 512) * 1024 + (q.y + 512));
    }
    // (made -1: filled by the background's motion; -2: one real frame whole
    // by the speed rule; both for debug view 7.)
    float m = made < -1.5 ? 5.0 : made < -0.5 ? 4.0 : made > 0.875 ? 3.0 : made > 0.625 ? 2.0 : made > 0.25 ? 1.0 : 0.0;
    return float4(f16tof32(f32tof16(v)), f16tof32(f32tof16(wc)), m + 8.0 * n);
}

// The stash's fourth channel: the stencil class and the reactive level (0 to 1).
uint class_of(float w) { return (uint)floor((w + 0.5) / 8.0); }
float level_of(float w) { return (w - 8.0 * floor((w + 0.5) / 8.0)) / 7.0; }

// The path's offset for this frame's motion vc and the last frame's vb at
// time t (shares of the picture, rs its size in pixels): at most 3 pixels.
float2 path_k(float2 vc, float2 vb, float t, float2 rs) {
    float2 k = 0.5 * (vc - vb) * t * (1.0 - t);
    float l = length(k * rs);
    return l > 3.0 ? k * (3.0 / l) : k;
}

// A blend weight wc pulled toward the nearer real frame by r.
float pulled(float wc, float t, float r) {
    return (wc > 0.001 && wc < 0.999) ? lerp(wc, t < 0.5 ? 0.0 : 1.0, r) : wc;
}

// Nearness that grows as 1 / distance with either depth convention.
float nearness(float d) { return LOGZ ? exp2(d) : prm.w > 0.5 ? d : 1.0 - d; }

bool same_surface(float a, float b) {
    float ka = nearness(a), kb = nearness(b);
    return abs(ka - kb) <= 0.12 * max(ka, kb) + 1e-7;
}

// The same surface's motion a frame apart (in shares of the picture, rs its
// size in pixels): within 2 pixels and 30 % of the faster.
bool same_motion(float2 a, float2 b, float2 rs) {
    return length((a - b) * rs) <= 2.0 + 0.3 * max(length(a * rs), length(b * rs));
}

// The pictures for the picture checks, at x in shares of the picture.
float3 pic_b(float2 x) { return max(T3.SampleLevel(lin, more.xy + saturate(x) * more.zw, 0).rgb, 0.0); }
float3 pic_c(float2 x) { return max(T4.SampleLevel(lin, more.xy + saturate(x) * more.zw, 0).rgb, 0.0); }
// The frame before the last one (MUD_FRAMEGEN_THREE), kept as the last one is.
float3 pic_a(float2 x) { return max(T5.SampleLevel(lin, more.xy + saturate(x) * more.zw, 0).rgb, 0.0); }

// How unlike the last frame t of v back from x and this one (1 - t) of v on
// from it are: the largest channel's difference against their brightness,
// over 5 points o apart.
float unlike(float2 x, float2 v, float t, float2 o) {
    float2 ub = x - t * v, uc = x + (1.0 - t) * v;
    float e = 0.0;
    [unroll] for (int k = 0; k < 5; k++) {
        float2 d = k == 0 ? float2(0.0, 0.0) : k == 1 ? float2(o.x, 0.0) : k == 2 ? float2(-o.x, 0.0) : k == 3 ? float2(0.0, o.y) : float2(0.0, -o.y);
        float3 b = pic_b(ub + d), c = pic_c(uc + d);
        e += maxc(abs(b - c)) / (maxc(0.5 * (b + c)) + 0.05);
    }
    return e * 0.2;
}

// Above this the pictures along a motion differ (the edge light's darkening,
// up to a fifth, stays below it).
static const float UNLIKE = 0.35;

// Camera cuts the game does not flag (MUD_FRAMEGEN_CUT_DETECT), one group of
// 64 over a 32 x 18 grid of the picture: T0 this frame's stash (prm.xy its
// used share), T2 the last frame's (ext.xy its used share); prm.w 1 for depth
// larger near, ext.w 1 for the stashes' log nearness. A cut when most points
// fail the same-surface check against where their motion says they were, or
// the mean motion passes a quarter of the picture, or jumps past four times
// the last frame's (its stash's, on the same grid; and 1% of the picture).
// The verdict in the tiles' extra row (O, row th; written only): x 1 for a
// cut, y the mean motion, z the share of points that failed.
groupshared float CUTS[64][5];

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void cuts(uint3 gt : SV_GroupThreadID) {
    LOGZ = ext.w > 0.5;
    uint li = gt.y * 8 + gt.x;
    uint tw, th;
    O.GetDimensions(tw, th);
    th -= 1;
    float ml = 0.0, mn = 0.0, fails = 0.0, seen = 0.0, mb = 0.0;
    for (uint g = li; g < 32u * 18u; g += 64u) {
        float2 p = (float2(g % 32u, g / 32u) + 0.5) / float2(32.0, 18.0);
        float4 s = T0.SampleLevel(pnt, p * prm.xy, 0);
        ml += length(s.xy);
        mb += length(T2.SampleLevel(pnt, p * ext.xy, 0).xy);
        mn += 1.0;
        float2 q = p - s.xy;
        if (all(q >= 0.0) && all(q <= 1.0)) {
            float4 l = T2.SampleLevel(pnt, q * ext.xy, 0);
            seen += 1.0;
            if (!same_surface(l.z, s.z)) fails += 1.0;
        }
    }
    CUTS[li][0] = ml;
    CUTS[li][1] = mn;
    CUTS[li][2] = fails;
    CUTS[li][3] = seen;
    CUTS[li][4] = mb;
    GroupMemoryBarrierWithGroupSync();
    if (li == 0u) {
        float4 t = float4(0.0, 0.0, 0.0, 0.0);
        float tb = 0.0;
        for (uint k = 0u; k < 64u; k++) {
            t += float4(CUTS[k][0], CUTS[k][1], CUTS[k][2], CUTS[k][3]);
            tb += CUTS[k][4];
        }
        float m = t.x / max(t.y, 1.0);
        float fr = t.z / max(t.w, 1.0);
        float before = tb / max(t.y, 1.0);
        bool cut = (t.w > 64.0 && fr > 0.6) || m > 0.25 || (before > 0.0 && m > 4.0 * before + 0.01);
        O[uint2(0, th)] = float4(cut ? 1.0 : 0.0, m, fr, 0.0);
    }
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void vecflow(uint3 di : SV_DispatchThreadID) {
    BEGIN
    uint fl = (uint)(ext.w + 0.5);
    LOGZ = (fl & 512u) != 0u;
    float2 x = fc * sz.zw;
    float k = 1.0 - prm.z;
    uint sw, sh, tw, th;
    T0.GetDimensions(sw, sh);
    T1.GetDimensions(tw, th);
    // (The tiles' last row is the cut verdict's, `cuts`.)
    th -= 1;
    if ((fl & 4096u) != 0u && T1.Load(int3(0, th, 0)).x > 0.5) {
        // (A cut: the in-between frame is a real frame, the nearer, whole.)
        O[id] = packed(float2(0.0, 0.0), prm.z < 0.5 ? 0.0 : 1.0, 0.0, float2(0.0, 0.0));
        return;
    }
    float2 rs = prm.xy * float2(sw, sh);
    int2 tm = int2(tw, th) - 1;
    int2 tc = clamp(int2(floor(x * float2(tw, th))), int2(0, 0), tm);
    float near = LOGZ || prm.w > 0.5 ? 1.0 : -1.0;
    float4 own = at_b(x);
    float2 cand[27];
    cand[0] = own.xy;
    cand[1] = float2(0.0, 0.0);
    int n = 2;
    [unroll] for (int j = -1; j <= 1; j++)
        [unroll] for (int i = -1; i <= 1; i++)
            cand[n++] = T1.Load(int3(clamp(tc + int2(i, j), int2(0, 0), tm), 0)).xy;
    // (The wider search, MUD_FRAMEGEN_WIDE_SEARCH: where a tile within two
    // moves more than a tile a frame, the right motion is often not among the
    // nearest nine; the 16 tiles of the next ring too, and up to 6 steps, not
    // 3.)
    bool wide = false;
    bool ring = (fl & 256u) != 0u;
    [unroll] for (int j2 = -2; j2 <= 2; j2++)
        [unroll] for (int i2 = -2; i2 <= 2; i2++)
            if (abs(i2) == 2 || abs(j2) == 2)
                cand[n++] = ring ? T1.Load(int3(clamp(tc + int2(i2, j2), int2(0, 0), tm), 0)).xy : float2(0.0, 0.0);
    if (ring) {
        float big = 0.0;
        [unroll] for (int q0 = 2; q0 < 27; q0++) big = max(big, length(cand[q0] * float2(tw, th)));
        wide = big > 1.0;
    }
    int nc = wide ? 27 : 11;
    bool found = false;
    float bd = -3.4e38, be = 3.4e38;
    float4 best = float4(own.xy, own.z, 0.0);
    float bw = own.w;
    [unroll] for (int c = 0; c < 27; c++) {
        if (c >= nc) continue;
        float2 v0 = cand[c];
        // (Starts within half a pixel of one tried already add nothing.)
        if (c == 1 && length(own.xy * rs) < 0.5) continue;
        if (c >= 2 && (length((v0 - own.xy) * rs) < 0.5 || length(v0 * rs) < 0.5)) continue;
        float2 p = x + k * v0;
        float4 s = at_b(p);
        [unroll] for (int it = 0; it < 6; it++) {
            if (it < 3 || wide) {
                p = x + k * s.xy;
                s = at_b(p);
            }
        }
        float e = length((p - k * s.xy - x) * rs);
        bool inside = all(p >= 0.0) && all(p <= 1.0);
        float d = s.z * near;
        if (inside && e < 1.0 + 0.05 * length(s.xy * rs)) {
            if (!found || d > bd) { found = true; bd = d; best = float4(s.xy, s.z, 1.0); bw = s.w; }
        } else if (!found) {
            float miss = e + (inside ? 0.0 : 1000.0);
            if (miss < be) { be = miss; best = float4(s.xy, s.z, 0.0); bw = s.w; }
        }
    }
    float t = prm.z;
    float nearer = t < 0.5 ? 0.0 : 1.0;
    // (The surface's reactive level and whether it is of a stencil class.)
    float r = (fl & 32u) != 0u ? level_of(bw) : 0.0;
    bool classed = (fl & 16u) != 0u && class_of(bw) != 0u;
    if (ext.z < 0.5) {
        O[id] = packed(best.xy, pulled(t, t, r), found ? 1.0 : 0.0, float2(0.0, 0.0));
        return;
    }
    uint lw, lh;
    T2.GetDimensions(lw, lh);
    float2 rl = ext.xy * float2(lw, lh);
    if (found) {
        // (A partner off the picture: the frame is made of this one alone
        // anyway.)
        float2 ub = x - t * best.xy;
        float wc = t;
        bool other = false;
        float2 kp = float2(0.0, 0.0);
        // (The last frame's motion at the partner, for the frame before it.)
        float2 lbv = float2(0.0, 0.0);
        bool lbok = false;
        if (all(ub >= 0.0) && all(ub <= 1.0)) {
            float4 lb = at_last(ub);
            lbv = lb.xy;
            lbok = true;
            bool same = same_surface(lb.z, best.z);
            if (same && (fl & 16u) != 0u) same = class_of(lb.w) == class_of(bw);
            if (same && (fl & 1u) != 0) {
                // (And the pixels around it: the motion was taken from the
                // nearest of 3 x 3, so a pixel at an edge can carry the other
                // side's.)
                float2 o = 1.0 / rl;
                same = same_motion(lb.xy, best.xy, rs)
                    && same_motion(at_last(ub + float2(o.x, 0.0)).xy, best.xy, rs)
                    && same_motion(at_last(ub - float2(o.x, 0.0)).xy, best.xy, rs)
                    && same_motion(at_last(ub + float2(0.0, o.y)).xy, best.xy, rs)
                    && same_motion(at_last(ub - float2(0.0, o.y)).xy, best.xy, rs);
            }
            if (!same) { wc = 1.0; other = true; }
            else {
                if ((fl & 8u) != 0u) kp = path_k(best.xy, lb.xy, t, rs);
                if ((fl & 1024u) != 0u) {
                    // (Perspective, MUD_FRAMEGEN_PERSPECTIVE: a surface nearing
                    // the camera speeds up on the screen, so at time t it is
                    // not t of the way along: with view depth z ~ 1 /
                    // nearness at both ends, the place is the blend
                    // ((1 - t) z_B x_B + t z_C x_C) / ((1 - t) z_B + t z_C),
                    // the last frame's weight wb below in place of 1 - t; as
                    // an offset of both samples, as the path's, at most 8
                    // pixels with it.)
                    float nb = nearness(lb.z), nc = nearness(best.z);
                    float wb = (1.0 - t) * nc / max((1.0 - t) * nc + t * nb, 1e-30);
                    kp += (wb - (1.0 - t)) * best.xy;
                    float lk = length(kp * rs);
                    if (lk > 8.0) kp *= 8.0 / lk;
                }
            }
        }
        // (On a classed surface, as a car's wheel turning under motion that
        // has only the car's, the pictures must agree closely to be blended;
        // and it keeps its own motion: another one, as none, would agree on
        // the road beside it and paste the road into the wheel. A reactive
        // one, the same.)
        float lim = classed ? 0.12 : UNLIKE;
        bool own_only = classed || r >= 0.5;
        // (Whether the speed rule made the bar stricter here.)
        bool strict = false;
        if ((wc < 0.999 || other) && (fl & 2u) != 0) {
            if ((fl & 64u) != 0u) {
                // (Stricter with speed, MUD_FRAMEGEN_SPEED_STRICT: the bar
                // falls from UNLIKE at 16 pixels a frame to 0.12 at 96, in
                // pixels of a 4K picture whatever the output (the plan's
                // measure), so a fast surface whose pictures differ shows as
                // one real frame, sharp, never as two half-bright copies. And
                // a thin thing, where the depth steps within a render pixel
                // of here, as a pole or a sign, the same: 0.12.)
                float spd = length(best.xy * float2(3840.0, 2160.0));
                lim = min(lim, lerp(UNLIKE, 0.12, saturate((spd - 16.0) / 80.0)));
                if (lim > 0.12) {
                    float2 o1 = 1.0 / rs;
                    if (!same_surface(at_b(x + float2(o1.x, 0.0)).z, own.z) || !same_surface(at_b(x - float2(o1.x, 0.0)).z, own.z)
                        || !same_surface(at_b(x + float2(0.0, o1.y)).z, own.z) || !same_surface(at_b(x - float2(0.0, o1.y)).z, own.z))
                        lim = 0.12;
                }
                strict = lim < UNLIKE;
            }
            float e0 = unlike(x, best.xy, t, sz.zw);
            if (e0 > lim) {
                // (Failed only by a stricter bar than UNLIKE, a class's, or
                // where the speed rule acts at all: its own motion, as a
                // class's, never another that agrees on the road beside it;
                // one real frame whole.)
                bool own = own_only || e0 <= UNLIKE || strict;
                // (Another motion only if its pictures agree, and clearly
                // better than the game's.)
                float bc = e0;
                float2 bvp = best.xy;
                [unroll] for (int c3 = 0; c3 < 11; c3++) {
                    float2 v1 = cand[c3];
                    if (own || length((v1 - best.xy) * rs) < 1.0) continue;
                    float e1 = unlike(x, v1, t, sz.zw) + 0.05;
                    if (e1 < bc) { bc = e1; bvp = v1; }
                }
                bool better = bc < lim && bc < 0.5 * e0;
                if (other) {
                    // (This frame alone, the last frame's depth another's:
                    // as the road nearing the camera while driving forward.
                    // A shadow moving with the car the camera follows is
                    // not where the road's motion takes it, and would land
                    // half a step off in every in-between frame, as a
                    // second shadow: this frame alone still, moved by a
                    // motion whose pictures agree.)
                    O[id] = better ? packed(bvp, 1.0, 0.75, float2(0.0, 0.0)) : packed(best.xy, 1.0, 1.0, float2(0.0, 0.0));
                    return;
                }
                // (A classed surface whose pictures differ: the nearer real
                // frame whole, moved by its motion; spokes in one place.)
                // (One real frame whole: the nearer one; with the frame
                // before the last one (MUD_FRAMEGEN_THREE), the one of the
                // two it agrees with along the surface's motion: the other
                // saw something else there, a ghost's source.)
                float wpick = own ? nearer : 1.0;
                if ((fl & 2048u) != 0u && lbok) {
                    float2 ub2 = x - t * best.xy, uc2 = x + (1.0 - t) * best.xy;
                    float2 ua = ub2 - lbv;
                    if (all(ua >= 0.0) && all(ua <= 1.0)) {
                        float3 pa = pic_a(ua), pb = pic_b(ub2), pcc = pic_c(uc2);
                        float db = maxc(abs(pb - pa)) / (maxc(0.5 * (pb + pa)) + 0.05);
                        float dc = maxc(abs(pcc - pa)) / (maxc(0.5 * (pcc + pa)) + 0.05);
                        wpick = db < dc ? 0.0 : 1.0;
                    }
                }
                O[id] = better ? packed(bvp, pulled(t, t, r), 0.75, float2(0.0, 0.0))
                               : packed(best.xy, wpick, strict && !own_only ? -2.0 : 0.75, float2(0.0, 0.0));
                return;
            }
        }
        O[id] = packed(best.xy, pulled(wc, t, r), 1.0, wc < 0.999 ? kp : float2(0.0, 0.0));
        return;
    }
    if ((fl & 4u) != 0 && be >= 1000.0) {
        // (Every start left the picture: the last frame there moved on by
        // this frame's motion at the edge, if the last frame moved that way
        // too, and at least about a third as fast: the road nearing the
        // camera speeds up, but a car the camera follows, just above the
        // band, hardly moves on the screen and would be copied into it.)
        float2 ub = x - t * best.xy;
        float2 lvs = at_last(ub).xy;
        float2 lv0 = lvs * rl, bp = best.xy * rs;
        if (all(ub >= 0.0) && all(ub <= 1.0) && dot(lv0, bp) > 0.7 * length(lv0) * length(bp)
            && length(lv0) >= 0.35 * length(bp)) {
            // (With the path: on along the curve the last frame's motion and
            // this one's at the edge make, as just inside.)
            O[id] = packed(best.xy, 0.0, 0.5, (fl & 8u) != 0u ? path_k(best.xy, lvs, t, rs) : float2(0.0, 0.0));
            return;
        }
    }
    float4 lown = at_last(x);
    cand[0] = lown.xy;
    bool lfound = false;
    float ld = -3.4e38;
    float2 lv = float2(0.0, 0.0);
    [unroll] for (int c2 = 0; c2 < 27; c2++) {
        if (c2 >= nc) continue;
        float2 v0 = cand[c2];
        if (c2 == 1 && length(lown.xy * rl) < 0.5) continue;
        if (c2 >= 2 && (length((v0 - lown.xy) * rl) < 0.5 || length(v0 * rl) < 0.5)) continue;
        float2 q = x - t * v0;
        float4 s = at_last(q);
        [unroll] for (int it = 0; it < 6; it++) {
            if (it < 3 || wide) {
                q = x - t * s.xy;
                s = at_last(q);
            }
        }
        float e = length((q + t * s.xy - x) * rl);
        bool inside = all(q >= 0.0) && all(q <= 1.0);
        float d = s.z * near;
        if (inside && e < 1.0 + 0.05 * length(s.xy * rl) && (!lfound || d > ld)) {
            lfound = true;
            ld = d;
            lv = s.xy;
        }
    }
    if (lfound) O[id] = packed(lv, 0.0, 0.5, float2(0.0, 0.0));
    else if ((fl & 128u) != 0u) {
        // (Fill by the background's motion, MUD_FRAMEGEN_BACKFILL: neither
        // frame lands, as the area opening behind a fast car. Unmoved, that
        // is a strip out of place; the tile's farthest surface's motion (the
        // background's) moves the frame that sees the background there: this
        // one for an area opening behind, the last one for an area being
        // covered, else the nearer.)
        float2 vb = T1.Load(int3(tc, 0)).zw;
        float2 pc = x + k * vb, qb = x - t * vb;
        if (all(pc >= 0.0) && all(pc <= 1.0) && same_motion(at_b(pc).xy, vb, rs)) O[id] = packed(vb, 1.0, -1.0, float2(0.0, 0.0));
        else if (all(qb >= 0.0) && all(qb <= 1.0) && same_motion(at_last(qb).xy, vb, rl)) O[id] = packed(vb, 0.0, -1.0, float2(0.0, 0.0));
        else O[id] = packed(vb, nearer, -1.0, float2(0.0, 0.0));
    }
    else O[id] = packed(float2(0.0, 0.0), nearer, 0.0, float2(0.0, 0.0));
}

// The edge light: the picture's own darkening fixed to the screen (a
// vignette; the shade under the car the camera follows), which a pixel moved
// along its motion would otherwise carry to its new place, so that the
// in-between frames' edges flash brighter or darker than the real frames'.
// Modelled over the picture (d = 2 pu - 1) as log V = c0 dx^2 + c1 dy^2 +
// c2 dx^4 + c3 dy^4 + c4 dy, fitted to the surfaces both frames see: the log
// of this frame's brightness of each over the last frame's against how the
// terms changed between its two places (and one more unknown, the frames'
// overall change), the sums kept from frame to frame, decayed.
void light_terms(float2 pu, out float t[5]) {
    float2 d = pu * 2.0 - 1.0;
    float2 d2 = d * d;
    t[0] = d2.x;
    t[1] = d2.y;
    t[2] = d2.x * d2.x;
    t[3] = d2.y * d2.y;
    t[4] = d.y;
}

// log V at pu from a fit (a: c0-c3, b: c4).
float light_log(float2 pu, float4 a, float b) {
    float2 d = pu * 2.0 - 1.0;
    float2 d2 = d * d;
    return a.x * d2.x + a.y * d2.y + a.z * d2.x * d2.x + a.w * d2.y * d2.y + b * d.y;
}

// Linear light from a frame's values (linf: a float frame, linear already;
// else sRGB-encoded) and back.
float3 to_linear(float3 c, bool linf) {
    if (linf) return c;
    c = saturate(c);
    return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4);
}

float3 from_linear(float3 c, bool linf) {
    if (linf) return c;
    c = saturate(c);
    return c <= 0.0031308 ? 12.92 * c : 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}

// A frame's value c as bright as if it lay where log V is g more than where
// it was taken from (at most twice or half).
float3 relit(float3 c, float g, bool linf) {
    return from_linear(to_linear(max(c, 0.0), linf) * exp(clamp(g, -0.7, 0.7)), linf);
}

// The edge light's sums over this frame's surfaces that the last frame saw
// too (same depth and motion where they were), one set per group of 8 x 8
// points of the motion's grid (sz): T0 this frame's stash (prm.xy its used
// share, prm.w 1 with depth larger near), T1 the last frame's (more.xy its
// used share), T2 the last frame, T3 this one (HUD-less if given), ext the
// picture's rectangle, more.z 1 for a float (linear) frame, more.w 1 for the
// stashes' log nearness. Out: 7 texels a
// group: the 21 of the matrix, the 6 of the right side, the count.
groupshared float LFIT[64][28];

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void litfit(uint3 di : SV_DispatchThreadID, uint3 gt : SV_GroupThreadID, uint3 gg : SV_GroupID) {
    LOGZ = more.w > 0.5;
    uint li = gt.y * 8 + gt.x;
    float f[6] = { 0.0, 0.0, 0.0, 0.0, 0.0, 0.0 };
    float y = 0.0, w = 0.0;
    if (di.x < (uint)sz.x && di.y < (uint)sz.y) {
        float2 p = (float2(di.xy) + 0.5) * sz.zw;
        uint sw, sh;
        T0.GetDimensions(sw, sh);
        float2 rs = prm.xy * float2(sw, sh);
        float4 s = T0.SampleLevel(pnt, p * prm.xy, 0);
        float2 q = p - s.xy;
        if (all(q >= 0.0) && all(q <= 1.0)) {
            float4 l = T1.SampleLevel(pnt, q * more.xy, 0);
            if (same_surface(l.z, s.z) && same_motion(l.xy, s.xy, rs)) {
                bool linf = more.z > 0.5;
                float lc = dot(to_linear(T3.SampleLevel(lin, ext.xy + p * ext.zw, 0).rgb, linf), LUMA);
                float lb = dot(to_linear(T2.SampleLevel(lin, ext.xy + q * ext.zw, 0).rgb, linf), LUMA);
                // (Not too dark to tell, nor at the encoding's top.)
                if (min(lc, lb) > 0.003 && (linf || max(lc, lb) < 0.9)) {
                    float tc[5], tb[5];
                    light_terms(p, tc);
                    light_terms(q, tb);
                    [unroll] for (int k = 0; k < 5; k++) f[k] = tc[k] - tb[k];
                    f[5] = 1.0;
                    y = clamp(log(lc / lb), -0.5, 0.5);
                    w = 1.0;
                }
            }
        }
    }
    int n = 0;
    [unroll] for (int i = 0; i < 6; i++) {
        [unroll] for (int j = i; j < 6; j++) {
            LFIT[li][n] = f[i] * f[j] * w;
            n++;
        }
    }
    [unroll] for (int i2 = 0; i2 < 6; i2++) LFIT[li][21 + i2] = f[i2] * y * w;
    LFIT[li][27] = w;
    GroupMemoryBarrierWithGroupSync();
    [unroll] for (uint st = 32; st > 0; st >>= 1) {
        if (li < st) {
            [unroll] for (int k2 = 0; k2 < 28; k2++) LFIT[li][k2] += LFIT[li + st][k2];
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (li < 7) O[uint2(gg.x * 7 + li, gg.y)] = float4(LFIT[0][li * 4], LFIT[0][li * 4 + 1], LFIT[0][li * 4 + 2], LFIT[0][li * 4 + 3]);
}

// The edge light's fit: the groups' sums (T0, prm.xy groups across and down)
// added to the ones kept (T1) decayed by prm.z (prm.w 1: none kept yet),
// kept (texels 0-6), and solved (texels 7 and 8: c0-c3, then c4, the
// frames' overall change and the count), no correction until some thousand
// surfaces were seen.
groupshared float LSUM[64][28];

[RootSignature(RS)]
[numthreads(64, 1, 1)]
void litsolve(uint3 gt : SV_GroupThreadID) {
    uint li = gt.x;
    uint gw = (uint)prm.x, gh = (uint)prm.y;
    float acc[28];
    [unroll] for (int k = 0; k < 28; k++) acc[k] = 0.0;
    [loop] for (uint g = li; g < gw * gh; g += 64) {
        uint gx = g % gw, gy = g / gw;
        [unroll] for (int t = 0; t < 7; t++) {
            float4 v = T0.Load(int3(gx * 7 + t, gy, 0));
            acc[t * 4] += v.x;
            acc[t * 4 + 1] += v.y;
            acc[t * 4 + 2] += v.z;
            acc[t * 4 + 3] += v.w;
        }
    }
    [unroll] for (int k2 = 0; k2 < 28; k2++) LSUM[li][k2] = acc[k2];
    GroupMemoryBarrierWithGroupSync();
    [unroll] for (uint st = 32; st > 0; st >>= 1) {
        if (li < st) {
            [unroll] for (int k3 = 0; k3 < 28; k3++) LSUM[li][k3] += LSUM[li + st][k3];
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (li != 0) return;
    float S[28];
    [unroll] for (int t2 = 0; t2 < 7; t2++) {
        float4 old = prm.w > 0.5 ? float4(0.0, 0.0, 0.0, 0.0) : T1.Load(int3(t2, 0, 0));
        float4 now = float4(LSUM[0][t2 * 4], LSUM[0][t2 * 4 + 1], LSUM[0][t2 * 4 + 2], LSUM[0][t2 * 4 + 3]);
        float4 kept = old * prm.z + now;
        S[t2 * 4] = kept.x;
        S[t2 * 4 + 1] = kept.y;
        S[t2 * 4 + 2] = kept.z;
        S[t2 * 4 + 3] = kept.w;
        O[uint2(t2, 0)] = kept;
    }
    // (A + a little) c = b over the count, by elimination (the matrix is
    // symmetric and positive: no pivots needed).
    float cnt = S[27];
    float inv = 1.0 / max(cnt, 1.0);
    float A[6][7];
    int n = 0;
    [unroll] for (int i = 0; i < 6; i++) {
        [unroll] for (int j = i; j < 6; j++) {
            A[i][j] = S[n] * inv;
            A[j][i] = S[n] * inv;
            n++;
        }
    }
    [unroll] for (int i3 = 0; i3 < 6; i3++) {
        A[i3][6] = S[21 + i3] * inv;
        A[i3][i3] += i3 < 5 ? 1e-4 : 1e-6;
    }
    [unroll] for (int c = 0; c < 6; c++) {
        float pv = A[c][c];
        pv = abs(pv) < 1e-12 ? 1e-12 : pv;
        [unroll] for (int r = c + 1; r < 6; r++) {
            float m = A[r][c] / pv;
            [unroll] for (int k4 = c; k4 < 7; k4++) A[r][k4] -= m * A[c][k4];
        }
    }
    float x[6] = { 0.0, 0.0, 0.0, 0.0, 0.0, 0.0 };
    [unroll] for (int r2 = 5; r2 >= 0; r2--) {
        float s = A[r2][6];
        [unroll] for (int k5 = r2 + 1; k5 < 6; k5++) s -= A[r2][k5] * x[k5];
        float pv2 = A[r2][r2];
        x[r2] = s / (abs(pv2) < 1e-12 ? 1e-12 : pv2);
    }
    bool enough = cnt > 2000.0;
    [unroll] for (int i4 = 0; i4 < 5; i4++) x[i4] = enough ? clamp(x[i4], -4.0, 4.0) : 0.0;
    O[uint2(7, 0)] = float4(x[0], x[1], x[2], x[3]);
    O[uint2(8, 0)] = float4(x[4], x[5], cnt, 0.0);
}

// Step 2: the in-between frame at time t (prm.x) from the motion at t (T2,
// over the picture: the rectangle ext, in shares of the frame). Each pixel's
// surface is (1 - t) of its motion on in this frame and was t of it back in
// the last one; both sampled (bicubic) and blended by this frame's weight
// (T2.z: t, or 1 or 0 for one frame alone). Where one falls off the picture,
// the other alone; both, the nearer real frame unmoved. prm.z 1: debug view
// 5 instead, how each point was made over the picture in grey (green both
// frames, blue this one alone, red the last one alone, yellow neither,
// magenta by the picture checks).
// The scene is read from the HUD-less pictures where they are given (prm.y 1:
// T3 this frame's, and the last frame, T0, was kept HUD-less), and the HUD
// (where this frame, T1, and its HUD-less picture differ) is this frame's,
// unmoved; outside the picture, this frame. prm.w 1 (2 for a float frame):
// each sample as bright as at its new place by the edge light's fit (T4);
// prm.z 2: the fit instead, as grey (half: no change, darker: the picture
// darker there).
float3 now_at(float2 uv) {
    if (prm.y > 0.5) return cubic(T3, uv);
    return cubic(T1, uv);
}

// This frame at uc and the last at ub, as bright as at the point made
// (log V there gu) if lit.
float3 moved_c(float2 uc, float gu, float4 la, float lb, bool lit, bool linf) {
    float3 c = now_at(uc);
    return lit ? relit(c, gu - light_log((uc - ext.xy) / max(ext.zw, 1e-6), la, lb), linf) : c;
}

float3 moved_b(float2 ub, float gu, float4 la, float lb, bool lit, bool linf) {
    float3 c = cubic(T0, ub);
    return lit ? relit(c, gu - light_log((ub - ext.xy) / max(ext.zw, 1e-6), la, lb), linf) : c;
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void vectors(uint3 di : SV_DispatchThreadID) {
    BEGIN
    float2 u = fc * sz.zw;
    float3 c0 = max(T1.Load(int3(int2(id), 0)).rgb, 0.0);
    float2 pu = (u - ext.xy) / max(ext.zw, 1e-6);
    if (any(pu < 0.0) || any(pu > 1.0)) { O[id] = float4(c0, 1.0); return; }
    float t = prm.x;
    bool lit = prm.w > 0.5, linf = prm.w > 1.5;
    float4 la = lit ? T4.Load(int3(7, 0, 0)) : float4(0.0, 0.0, 0.0, 0.0);
    float lb = lit ? T4.Load(int3(8, 0, 0)).x : 0.0;
    float gu = light_log(pu, la, lb);
    if (prm.z > 1.5) {
        O[id] = float4(saturate(exp(gu) * 0.5).xxx, 1.0);
        return;
    }
    float4 m = T2.SampleLevel(pnt, pu, 0);
    // (The fourth channel: how the point was made, and the path's k packed
    // above it: vecflow's `packed`.)
    float pn = floor((m.w + 0.5) / 8.0);
    float mi = m.w - 8.0 * pn;
    float made = mi > 4.5 ? 0.75 : mi > 3.5 ? 0.0 : mi > 2.5 ? 1.0 : mi > 1.5 ? 0.75 : mi > 0.5 ? 0.5 : 0.0;
    float2 kf = float2(0.0, 0.0);
    if (pn > 0.5) {
        float qx = floor((pn + 0.5) / 1024.0);
        kf = (float2(qx, pn - 1024.0 * qx) - 512.0) / 65536.0 * ext.zw;
    }
    if (prm.z > 2.5) {
        // (Debug view 7: where each point came from: blue this frame alone,
        // red the last frame alone, green both blended, cyan both along the
        // path or perspective, orange filled by the background's motion
        // (MUD_FRAMEGEN_BACKFILL), white one real frame whole by the speed
        // rule (MUD_FRAMEGEN_SPEED_STRICT), magenta by the picture checks,
        // yellow neither.)
        float3 src = mi > 4.5 ? float3(1.0, 1.0, 1.0)
                   : mi > 3.5 ? float3(1.0, 0.5, 0.0)
                   : mi > 2.5 ? (m.z > 0.999 ? float3(0.1, 0.3, 1.0) : m.z < 0.001 ? float3(1.0, 0.1, 0.1) : pn > 0.5 ? float3(0.1, 0.9, 0.9) : float3(0.1, 0.9, 0.2))
                   : mi > 1.5 ? float3(1.0, 0.1, 0.9)
                   : mi > 0.5 ? float3(1.0, 0.1, 0.1) : float3(1.0, 0.9, 0.1);
        O[id] = float4(lerp(dot(c0, LUMA).xxx * 0.5, src, 0.6), 1.0);
        return;
    }
    if (prm.z > 0.5) {
        // (Cyan: blended along the path.)
        float3 mode = made > 0.875 ? (m.z > 0.999 ? float3(0.1, 0.3, 1.0) : pn > 0.5 ? float3(0.1, 0.9, 0.9) : float3(0.1, 0.9, 0.2))
                    : made > 0.625 ? float3(1.0, 0.1, 0.9)
                    : made > 0.25 ? float3(1.0, 0.1, 0.1) : float3(1.0, 0.9, 0.1);
        O[id] = float4(lerp(dot(c0, LUMA).xxx * 0.5, mode, 0.5), 1.0);
        return;
    }
    float2 v = m.xy * ext.zw;
    float wc = m.z;
    float2 uc = u + (1.0 - t) * v + kf, ub = u - t * v + kf;
    float2 lo = ext.xy, hi = ext.xy + ext.zw;
    bool inc = all(uc >= lo) && all(uc <= hi);
    bool inb = all(ub >= lo) && all(ub <= hi);
    float3 h0 = prm.y > 0.5 ? max(T3.Load(int3(int2(id), 0)).rgb, 0.0) : c0;
    float3 o;
    if (inc && inb) {
        if (wc >= 0.999) o = moved_c(uc, gu, la, lb, lit, linf);
        else if (wc <= 0.001) o = moved_b(ub, gu, la, lb, lit, linf);
        else o = lerp(moved_b(ub, gu, la, lb, lit, linf), moved_c(uc, gu, la, lb, lit, linf), wc);
    }
    else if (inc) o = moved_c(uc, gu, la, lb, lit, linf);
    else if (inb) o = moved_b(ub, gu, la, lb, lit, linf);
    else if (t < 0.5) o = max(T0.Load(int3(int2(id), 0)).rgb, 0.0);
    else o = h0;
    if (prm.y > 0.5) {
        float hud = smoothstep(0.03, 0.07, maxc(abs(c0 - h0)) / (maxc(h0) + 0.1));
        o = lerp(o, c0, hud);
    }
    O[id] = float4(o, 1.0);
}

// Debug views (`crate::live::FRAMEGEN_VIEW`), in place of an in-between
// frame: T0 the last frame (B), T1 this frame (C), T2 the stash of the game's
// motion (B to C in shares of the picture, and depth), T3 this frame's
// HUD-less picture (or this frame). prm.xy: the stash's used share, prm.z the
// view (1 motion, 2 depth, 3 HUD, 4 C against B moved, 6 the stencil bits and
// reactive level the stash keeps), prm.w: 1 with depth
// larger near; ext: the picture's rectangle in shares of the frame.
float3 hue(float h) { return saturate(abs(frac(h + float3(0.0, 2.0 / 3.0, 1.0 / 3.0)) * 6.0 - 3.0) - 1.0); }

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void view(uint3 di : SV_DispatchThreadID) {
    BEGIN
    float2 u = fc * sz.zw;
    float2 pu = (u - ext.xy) / max(ext.zw, 1e-6);
    float3 c = max(T1.Load(int3(int2(id), 0)).rgb, 0.0);
    int mode = (int)(prm.z + 0.5);
    if (any(pu < 0.0) || any(pu > 1.0)) { O[id] = float4(c * 0.25, 1.0); return; }
    float4 s = T2.SampleLevel(pnt, pu * prm.xy, 0);
    float2 v = s.xy * ext.zw;
    float3 o;
    if (mode == 1) {
        float2 px = v * sz.xy;
        o = hue(atan2(px.y, px.x) / 6.2831853 + 0.5) * saturate(length(px) / 32.0);
    } else if (mode == 2) {
        float d = prm.w > 0.5 ? s.z : 1.0 - s.z;
        o = pow(saturate(d), 0.25).xxx;
    } else if (mode == 3) {
        float3 h = max(T3.Load(int3(int2(id), 0)).rgb, 0.0);
        float hud = step(0.05, maxc(abs(c - h)) / (maxc(h) + 0.1));
        o = lerp(c * 0.5, float3(1.0, 0.0, 0.0), hud);
    } else if (mode == 6) {
        // The stash's stencil bits, each its own hue (mixed where several),
        // and the reactive level whitened; a legend of the 8 bits (1 to 128,
        // left to right) along the top left.
        uint cls = class_of(s.w);
        float3 col = float3(0.0, 0.0, 0.0);
        float nb = 0.0;
        [unroll] for (uint b = 0; b < 8; b++)
            if (((cls >> b) & 1u) != 0u) { col += hue(float(b) / 8.0); nb += 1.0; }
        o = dot(c, LUMA).xxx * 0.4;
        if (nb > 0.0) o = lerp(o, col / nb, 0.65);
        o = lerp(o, float3(1.0, 1.0, 1.0), level_of(s.w) * 0.7);
        if (id.y < 20 && id.x < 8 * 28) o = (id.x % 28) < 24 ? hue(float(id.x / 28) / 8.0) : float3(0.0, 0.0, 0.0);
    } else {
        float3 b = max(T0.SampleLevel(lin, u - v, 0).rgb, 0.0);
        float e = maxc(abs(c - b)) / (maxc(0.5 * (b + c)) + 0.05);
        o = saturate(e * 2.0) * float3(1.0, 0.6, 0.2);
    }
    O[id] = float4(o, 1.0);
}

// A picture (T0) as 8-bit colour for a saved shot (the `[` key): prm.x 1 for
// linear light (an scRGB frame), encoded as sRGB.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void shot(uint3 di : SV_DispatchThreadID) {
    BEGIN
    float3 c = saturate(T0.Load(int3(int2(id), 0)).rgb);
    if (prm.x > 0.5) c = c <= 0.0031308 ? 12.92 * c : 1.055 * pow(c, 1.0 / 2.4) - 0.055;
    O[id] = float4(c, 1.0);
}

// This frame kept as the next one's last frame.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void keep(uint3 di : SV_DispatchThreadID) {
    BEGIN
    O[id] = T0.Load(int3(int2(id), 0));
}
"#;

/// The passes' entry points, in [`Pipes`] order.
pub(crate) const ENTRIES: [(&str, PCSTR); 18] = [
    ("luma", s!("luma")),
    ("down", s!("down")),
    ("search", s!("search")),
    ("median", s!("median")),
    ("choose", s!("choose")),
    ("smooth", s!("smooth")),
    ("between", s!("between")),
    ("keep", s!("keep")),
    ("stash", s!("stash")),
    ("gameflow", s!("gameflow")),
    ("tiles", s!("tiles")),
    ("view", s!("view")),
    ("vecflow", s!("vecflow")),
    ("vectors", s!("vectors")),
    ("shot", s!("shot")),
    ("litfit", s!("litfit")),
    ("litsolve", s!("litsolve")),
    ("cuts", s!("cuts")),
];

struct Pipes {
    root: ID3D12RootSignature,
    luma: ID3D12PipelineState,
    down: ID3D12PipelineState,
    search: ID3D12PipelineState,
    median: ID3D12PipelineState,
    choose: ID3D12PipelineState,
    smooth: ID3D12PipelineState,
    between: ID3D12PipelineState,
    keep: ID3D12PipelineState,
    stash: ID3D12PipelineState,
    gameflow: ID3D12PipelineState,
    tiles: ID3D12PipelineState,
    view: ID3D12PipelineState,
    vecflow: ID3D12PipelineState,
    vectors: ID3D12PipelineState,
    shot: ID3D12PipelineState,
    litfit: ID3D12PipelineState,
    litsolve: ID3D12PipelineState,
    cuts: ID3D12PipelineState,
}

/// One pass's bytecode, compiled once a process (`SOURCE` is fixed, so it
/// can't change): the tests make a fresh interpolator for each scene, and
/// compiling every pass with the system's compiler each time made the suite
/// take minutes.
fn compiled(name: &'static str, entry: PCSTR) -> windows::core::Result<std::sync::Arc<Vec<u8>>> {
    static DONE: Mutex<Vec<(&'static str, std::sync::Arc<Vec<u8>>)>> = Mutex::new(Vec::new());
    if let Some((_, code)) = DONE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(n, _)| *n == name) {
        return Ok(code.clone());
    }
    let code = std::sync::Arc::new(crate::host::compile(SOURCE, entry, s!("cs_5_1"))?);
    DONE.lock().unwrap_or_else(|e| e.into_inner()).push((name, code.clone()));
    Ok(code)
}

/// The passes compiled for `device`.
pub(crate) fn compile(device: &ID3D12Device) -> windows::core::Result<(ID3D12RootSignature, Vec<ID3D12PipelineState>)> {
    let mut root: Option<ID3D12RootSignature> = None;
    let mut made = Vec::new();
    for (name, entry) in ENTRIES {
        let code = compiled(name, entry)?;
        // SAFETY: the root signature is inside the shader; plain creations.
        unsafe {
            if root.is_none() {
                root = Some(device.CreateRootSignature(0, &code)?);
            }
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            };
            made.push(device.CreateComputePipelineState(&desc)?);
        }
    }
    Ok((root.ok_or_else(windows::core::Error::empty)?, made))
}

impl Pipes {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pipes> {
        let (root, made) = compile(device)?;
        let mut it = made.into_iter();
        let mut next = || it.next().ok_or_else(windows::core::Error::empty);
        Ok(Pipes {
            root,
            luma: next()?,
            down: next()?,
            search: next()?,
            median: next()?,
            choose: next()?,
            smooth: next()?,
            between: next()?,
            keep: next()?,
            stash: next()?,
            gameflow: next()?,
            tiles: next()?,
            view: next()?,
            vecflow: next()?,
            vectors: next()?,
            shot: next()?,
            litfit: next()?,
            litsolve: next()?,
            cuts: next()?,
        })
    }
}

/// A texture of ours and the state the list leaves it in.
struct Tex {
    res: ID3D12Resource,
    format: DXGI_FORMAT,
    state: D3D12_RESOURCE_STATES,
}

/// What is read by a pass: one of our textures, or one FFX handed us.
#[derive(Clone)]
enum In {
    Own(usize),
    /// A stash of the game's motion ([`Stashed`]).
    Stash(usize),
    Frame(ID3D12Resource, DXGI_FORMAT),
    /// The stencil plane (plane 1) of a depth resource, read as the given
    /// unsigned format.
    Plane1(ID3D12Resource, DXGI_FORMAT),
    None,
}

/// One frame's stash of the game's motion: the prepare pass's number it is
/// of (0: none) and the size of what it holds (its texture may be larger).
struct Stashed {
    tex: Tex,
    frame: u64,
    used: [u32; 2],
    /// Depth is larger near.
    near_larger: bool,
    /// The fourth channel holds stencil classes ([`stencil_mask`]) and
    /// reactive levels (`stash`'s note).
    classes: bool,
    levels: bool,
    /// Its depth as log2 of nearness ([`depth_log_on_here`]).
    log_depth: bool,
}

/// Tiles of the finest level's picture for the largest motions in them
/// (32 of its pixels a side).
const TILE: u32 = 32;

/// The textures for pictures of one size and format.
struct Sized {
    frame: [u32; 2],
    format: DXGI_FORMAT,
    levels: [[u32; 2]; LEVELS],
    choice: [u32; 2],
    texs: Vec<Tex>,
    /// Indices into `texs`.
    last: usize,
    pyr: [[usize; LEVELS]; 2],
    flow: [usize; LEVELS],
    flowc: [usize; LEVELS],
    flowm: [usize; 2],
    wide: usize,
    refined: usize,
    tall: usize,
    /// The game's motion at the finest level's size, and its tiles.
    game: usize,
    tiles: usize,
    chosen: usize,
    cleaned: usize,
    /// The new method's motion at an in-between time ([`motion_size`]).
    motion_t: usize,
    /// The edge light: each group's sums ([`light_sums_size`]), the two
    /// states (sums kept and the fit, read and written in turn), which one is
    /// current, and whether any fit was made.
    light_sums: usize,
    light: [usize; 2],
    light_at: usize,
    light_valid: bool,
    /// Whether the last frame's pyramid was made (not with the new method).
    pyramid_last: bool,
    /// The prepare pass's number the last frame is of (its stash, for the
    /// new method's depth checks).
    last_game: Option<u64>,
    /// A shot's textures (made at the first): each picture at 16 bits, and
    /// as 8-bit colour to read back.
    shot: Option<(usize, usize)>,
    /// Which pyramid this frame's goes into, and which final motion.
    new: usize,
    slot: usize,
    /// Whether the last frame, its pyramid and each final motion are of the
    /// frames before (none after a reset or a change of size).
    last_valid: bool,
    flow_valid: [bool; 2],
    /// The frame before the last one (A), kept as the last one is, made
    /// only with [`three_on_here`] at the start; and whether it is of the
    /// frame before the last one.
    before_last: Option<usize>,
    before_last_valid: bool,
}

/// The level sizes for a picture of `frame`: 1600 wide (or the picture's,
/// if narrower) by its shape, then halved.
pub(crate) fn level_sizes(frame: [u32; 2]) -> [[u32; 2]; LEVELS] {
    let w = BASE_WIDTH.min(frame[0]).max(1);
    let h = ((u64::from(w) * u64::from(frame[1])).div_ceil(u64::from(frame[0].max(1))) as u32).max(1);
    let mut out = [[1, 1]; LEVELS];
    let (mut w, mut h) = (w, h);
    for level in &mut out {
        *level = [w.max(1), h.max(1)];
        w = w.div_ceil(2);
        h = h.div_ceil(2);
    }
    out
}

/// The per-pixel choice's size for a picture of `frame`: the picture's, at
/// most [`CHOICE_MOST`] by its shape.
pub(crate) fn choice_size(frame: [u32; 2]) -> [u32; 2] {
    fit(frame, CHOICE_MOST)
}

/// The new method's motion size for a picture of `frame`: the picture's, at
/// most [`MOTION_MOST`] by its shape.
pub(crate) fn motion_size(frame: [u32; 2]) -> [u32; 2] {
    fit(frame, MOTION_MOST)
}

/// `frame`, scaled down by its shape to fit in `most`.
fn fit(frame: [u32; 2], most: [u32; 2]) -> [u32; 2] {
    let scale = (f64::from(most[0]) / f64::from(frame[0].max(1)))
        .min(f64::from(most[1]) / f64::from(frame[1].max(1)))
        .min(1.0);
    [((f64::from(frame[0]) * scale).round() as u32).max(1), ((f64::from(frame[1]) * scale).round() as u32).max(1)]
}

/// The time of in-between frame `i` of `n` between the last frame (0) and
/// this one (1).
pub(crate) fn time_of(i: u32, n: u32) -> f32 {
    (i + 1) as f32 / (n + 1) as f32
}

/// A format a shader can read a picture of `format` as (typeless and sRGB
/// forms as their plain ones).
fn readable(format: DXGI_FORMAT) -> DXGI_FORMAT {
    match format {
        DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => DXGI_FORMAT_R10G10B10A2_UNORM,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R16G16_TYPELESS => DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R32G32_TYPELESS => DXGI_FORMAT_R32G32_FLOAT,
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_D32_FLOAT => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_D16_UNORM => DXGI_FORMAT_R16_UNORM,
        DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_D24_UNORM_S8_UINT => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        f => f,
    }
}

pub(crate) struct Interp {
    device: ID3D12Device,
    pipes: Pipes,
    heap: ID3D12DescriptorHeap,
    step: u32,
    next: u32,
    sized: Option<Sized>,
    stashes: Vec<Stashed>,
    /// Stash textures let go of, with the stash count then (dropped some
    /// frames later, once the card is past them).
    retired: Vec<(Tex, u64)>,
    stashed: u64,
    /// In-between frames made from the game's motion (tests).
    pub(crate) by_game: u64,
    /// Requests made by the new method, and those it left to FSR (no stash
    /// for the frame).
    pub(crate) by_vectors: u64,
    pub(crate) to_fsr: u64,
    /// Shots being read back ([`shoot`]).
    shots: Vec<Shot>,
}

/// A shot's pictures being read back: saved once the requests' count is
/// `due` (FFX's list has surely run), into `folder`, with `about`.
struct Shot {
    due: u64,
    folder: std::path::PathBuf,
    about: String,
    pictures: Vec<(String, ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
}

/// What the new method's in-between frame is made from (see
/// [`Interp::new_method`]): this frame's stash, its used share, whether depth
/// is larger near, the tiles, the motion texture, the last frame, this one,
/// this one's HUD-less picture, the frame's size and the picture's rectangle
/// in it, whether the depth checks also check motion, and the edge light's
/// state to correct by (none: no correction).
#[derive(Clone)]
struct NewMethod {
    stash: usize,
    share: [f32; 2],
    near_larger: bool,
    tiles: usize,
    motion_t: usize,
    last: usize,
    this: In,
    hud: Option<In>,
    frame: [u32; 2],
    ext: [f32; 4],
    same_motion: bool,
    /// The picture checks ([`crate::live::FRAMEGEN_PICTURE`]).
    picture: bool,
    /// The edge motion ([`crate::live::FRAMEGEN_EDGE_MOTION`]).
    edge_motion: bool,
    light: Option<usize>,
    /// The frame before the last one, when kept and of it
    /// ([`three_on_here`]).
    before: Option<usize>,
}

/// What [`Interp::new_method`] makes: the in-between frame, or debug view 5
/// (how each point was made), or the edge light's fit as grey.
#[derive(Clone, Copy, PartialEq)]
enum Show {
    Frame,
    HowMade,
    Light,
    /// Debug view 7: where each point came from, the fill and the speed rule.
    Sources,
}

/// The edge light's sums kept: the share of the last ones left at each real
/// frame (about 1.5 s at 22 real frames a second).
const LIGHT_KEEP: f32 = 0.97;

/// The edge light's per-group sums for a picture of `frame`: 7 texels for
/// each group of 8 x 8 points of the motion's grid.
fn light_sums_size(frame: [u32; 2]) -> [u32; 2] {
    let grid = motion_size(frame);
    [grid[0].div_ceil(8) * 7, grid[1].div_ceil(8)]
}

/// Asks for a shot ([`shoot`]).
static SHOOT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The `[` key: every debug view of the next in-between frame made from the
/// game's motion saved as PNG files, with both real frames, its in-between
/// frame as shown and the new method's with and without its depth checks
/// (`%LOCALAPPDATA%\mudskipper\shots\<date-time>`, beside the recordings).
pub(crate) fn shoot() {
    SHOOT.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// One real frame's request: the list to record on, this frame and the
/// in-between frames to write (each with the state it is in, which it is
/// left in), and whether what came before counts.
pub(crate) struct Request<'a> {
    pub list: &'a ID3D12GraphicsCommandList,
    pub frame: &'a ID3D12Resource,
    pub frame_state: D3D12_RESOURCE_STATES,
    pub outputs: Vec<(&'a ID3D12Resource, D3D12_RESOURCE_STATES)>,
    pub reset: bool,
    /// The prepare pass's number the frame is of (its stash of the game's
    /// motion), and the picture's rectangle in the frame (left, top, width,
    /// height in pixels; none: all of it).
    pub game: Option<u64>,
    pub rect: Option<[u32; 4]>,
    /// This frame's picture before the game's UI composite, and its state
    /// (FFX's frame generation is given it: `crate::framegen`), if taken.
    pub hudless: Option<(&'a ID3D12Resource, D3D12_RESOURCE_STATES)>,
}

/// The debug view asked for ([`crate::live::FRAMEGEN_VIEW`]; 0 none).
pub(crate) fn view() -> u32 {
    crate::live::FRAMEGEN_VIEW.get().round().clamp(0.0, 7.0) as u32
}

/// Our in-between frames' ring stamps (`crate::host::costs`), read a few
/// frames on, once FFX's list has surely run: (the request's count, stamp).
static TIMED: Mutex<std::collections::VecDeque<(u64, crate::host::costs::RingStamp)>> =
    Mutex::new(std::collections::VecDeque::new());
/// Requests recorded so far, for [`TIMED`].
static RECORDED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The game's motion as the upscaler was given it, for [`stash`]: its motion
/// vectors and depth (each in the state it is in, which it is left in), the
/// render size, the size of the vectors' grid (the render size, or the
/// display's with vectors at display resolution), their scale to that grid's
/// pixels, and whether depth is larger near.
pub(crate) struct GameMotion<'a> {
    pub list: &'a ID3D12GraphicsCommandList,
    pub frame: u64,
    pub motion: (&'a ID3D12Resource, D3D12_RESOURCE_STATES),
    pub depth: (&'a ID3D12Resource, D3D12_RESOURCE_STATES),
    pub render: [u32; 2],
    pub grid: [u32; 2],
    pub scale: [f32; 2],
    pub inverted: bool,
    /// The reactive and transparency masks the upscaler was given, if the
    /// game gave them (each in the state it is in, which it is left in).
    pub reactive: Option<(&'a ID3D12Resource, D3D12_RESOURCE_STATES)>,
    pub transparency: Option<(&'a ID3D12Resource, D3D12_RESOURCE_STATES)>,
}

/// The unsigned format the stencil plane of a depth resource of `format` is
/// read as, if it has one.
fn stencil_plane(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    match format {
        DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_D24_UNORM_S8_UINT => Some(DXGI_FORMAT_X24_TYPELESS_G8_UINT),
        DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => Some(DXGI_FORMAT_X32_TYPELESS_G8X24_UINT),
        _ => None,
    }
}

/// What the game hands the stash beside motion and depth, as first seen: the
/// depth's format and whether it has a stencil plane, and whether the
/// reactive and transparency masks are given; for the fps counter's line in
/// debug view 6 and the log.
static INPUTS_SEEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn inputs_seen(depth: DXGI_FORMAT, reactive: bool, transparency: bool) {
    INPUTS_SEEN.get_or_init(|| {
        let yes = |b: bool| if b { "yes" } else { "no" };
        let line = format!(
            "depth {:?}, stencil {}, reactive {}, transparency {}",
            depth,
            yes(stencil_plane(depth).is_some()),
            yes(reactive),
            yes(transparency)
        );
        tracing::info!("frame generation's inputs from the game: {line}");
        line
    });
}

impl Interp {
    pub(crate) fn new(device: &ID3D12Device) -> windows::core::Result<Interp> {
        let pipes = Pipes::new(device)?;
        // SAFETY: plain object creation.
        let heap: ID3D12DescriptorHeap = unsafe {
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: DESCRIPTORS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?
        };
        // SAFETY: a plain query.
        let step = unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) };
        Ok(Interp {
            device: device.clone(),
            pipes,
            heap,
            step,
            next: 0,
            sized: None,
            stashes: Vec::new(),
            retired: Vec::new(),
            stashed: 0,
            by_game: 0,
            by_vectors: 0,
            to_fsr: 0,
            shots: Vec::new(),
        })
    }

    fn texture(&self, size: [u32; 2], format: DXGI_FORMAT) -> windows::core::Result<Tex> {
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
        // SAFETY: a valid description.
        unsafe {
            self.device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                None,
                &mut made,
            )?;
        }
        Ok(Tex { res: made.ok_or_else(windows::core::Error::empty)?, format, state: D3D12_RESOURCE_STATE_UNORDERED_ACCESS })
    }

    /// The textures for pictures of `frame` in `format`.
    fn make_sized(&self, frame: [u32; 2], format: DXGI_FORMAT) -> windows::core::Result<Sized> {
        let levels = level_sizes(frame);
        let choice = choice_size(frame);
        let mut texs = Vec::new();
        let mut add = |t: Tex| {
            texs.push(t);
            texs.len() - 1
        };
        const F16: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
        const F32: DXGI_FORMAT = DXGI_FORMAT_R32G32B32A32_FLOAT;
        let last = add(self.texture(frame, F16)?);
        let before_last = if three_on_here() { Some(add(self.texture(frame, F16)?)) } else { None };
        let mut pyr = [[0; LEVELS]; 2];
        for side in &mut pyr {
            for (l, at) in side.iter_mut().enumerate() {
                *at = add(self.texture(levels[l], F16)?);
            }
        }
        let mut flow = [0; LEVELS];
        let mut flowc = [0; LEVELS];
        for l in 0..LEVELS {
            flow[l] = add(self.texture(levels[l], F32)?);
            flowc[l] = add(self.texture(levels[l], F32)?);
        }
        let flowm = [add(self.texture(levels[0], F32)?), add(self.texture(levels[0], F32)?)];
        let wide = add(self.texture(levels[0], F32)?);
        let refined = add(self.texture(levels[0], F32)?);
        let tall = add(self.texture(levels[0], F32)?);
        let game = add(self.texture(levels[0], F32)?);
        // (One row more than the tiles: the cut verdict's, `cuts`.)
        let tiles = add(self.texture([levels[0][0].div_ceil(TILE), levels[0][1].div_ceil(TILE) + 1], F32)?);
        let chosen = add(self.texture(choice, F32)?);
        let cleaned = add(self.texture(choice, F32)?);
        // (Single floats: the fourth channel packs the motion path's offset;
        // `vecflow`'s `packed`.)
        let motion_t = add(self.texture(motion_size(frame), F32)?);
        let light_sums = add(self.texture(light_sums_size(frame), F32)?);
        let light = [add(self.texture([16, 1], F32)?), add(self.texture([16, 1], F32)?)];
        Ok(Sized {
            frame,
            format,
            levels,
            choice,
            texs,
            last,
            pyr,
            flow,
            flowc,
            flowm,
            wide,
            refined,
            tall,
            game,
            tiles,
            chosen,
            cleaned,
            motion_t,
            light_sums,
            light,
            light_at: 0,
            light_valid: false,
            pyramid_last: false,
            last_game: None,
            shot: None,
            new: 0,
            slot: 0,
            last_valid: false,
            flow_valid: [false, false],
            before_last,
            before_last_valid: false,
        })
    }

    /// Six descriptors in a row of the ring: five shader resources and one
    /// unordered-access view; the table's first.
    fn table(&mut self, srvs: &[In; 6], uav: (&ID3D12Resource, DXGI_FORMAT)) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        if self.next + 7 > DESCRIPTORS {
            self.next = 0;
        }
        let at = self.next;
        self.next += 7;
        // SAFETY: our heap; the views are made of live resources (or none).
        unsafe {
            let cpu = self.heap.GetCPUDescriptorHandleForHeapStart();
            let gpu = self.heap.GetGPUDescriptorHandleForHeapStart();
            let cpu_at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + ((at + k) * self.step) as usize };
            for (k, input) in srvs.iter().enumerate() {
                let (res, format, plane) = match input {
                    In::Plane1(r, f) => (Some(r.clone()), *f, 1),
                    In::Own(i) => {
                        let t = &self.sized.as_ref().expect("sized").texs[*i];
                        (Some(t.res.clone()), t.format, 0)
                    }
                    In::Stash(k) => {
                        let t = &self.stashes[*k].tex;
                        (Some(t.res.clone()), t.format, 0)
                    }
                    In::Frame(r, f) => (Some(r.clone()), *f, 0),
                    In::None => (None, DXGI_FORMAT_R32G32B32A32_FLOAT, 0),
                };
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: if plane == 1 { format } else { readable(format) },
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: plane, ResourceMinLODClamp: 0.0 },
                    },
                };
                self.device.CreateShaderResourceView(res.as_ref(), Some(&desc), cpu_at(k as u32));
            }
            let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: readable(uav.1),
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
            };
            self.device.CreateUnorderedAccessView(uav.0, None, Some(&desc), cpu_at(6));
            D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu.ptr + u64::from(at * self.step) }
        }
    }

    /// Our texture `i` to `state` on `list`, if it is not in it.
    fn to(&mut self, list: &ID3D12GraphicsCommandList, i: usize, state: D3D12_RESOURCE_STATES) {
        let t = &mut self.sized.as_mut().expect("sized").texs[i];
        if t.state == state {
            return;
        }
        let barrier = crate::host::transition(&t.res, t.state, state);
        t.state = state;
        // SAFETY: an open list; our texture.
        unsafe { list.ResourceBarrier(&[barrier]) };
    }

    /// One pass: its inputs read, our texture `out` written (or `external`),
    /// over a target of `size`, with the pass's own four constants.
    fn pass(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        pipe: &ID3D12PipelineState,
        inputs: [In; 5],
        out: Result<usize, (&ID3D12Resource, DXGI_FORMAT)>,
        size: [u32; 2],
        prm: [f32; 4],
    ) {
        self.pass_with(list, pipe, inputs, out, size, prm, [0.0; 4]);
    }

    /// [`Self::pass`] with four constants more (`ext`).
    #[allow(clippy::too_many_arguments)]
    fn pass_with(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        pipe: &ID3D12PipelineState,
        inputs: [In; 5],
        out: Result<usize, (&ID3D12Resource, DXGI_FORMAT)>,
        size: [u32; 2],
        prm: [f32; 4],
        ext: [f32; 4],
    ) {
        self.pass_more(list, pipe, inputs, out, size, prm, ext, [0.0; 4]);
    }

    /// [`Self::pass_with`] with four constants more still (`more`).
    #[allow(clippy::too_many_arguments)]
    fn pass_more(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        pipe: &ID3D12PipelineState,
        inputs: [In; 5],
        out: Result<usize, (&ID3D12Resource, DXGI_FORMAT)>,
        size: [u32; 2],
        prm: [f32; 4],
        ext: [f32; 4],
        more: [f32; 4],
    ) {
        let [a, b, c, d, e] = inputs;
        self.pass_six(list, pipe, [a, b, c, d, e, In::None], out, size, prm, ext, more);
    }

    /// [`Self::pass_more`] with a sixth input (`T5`).
    #[allow(clippy::too_many_arguments)]
    fn pass_six(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        pipe: &ID3D12PipelineState,
        inputs: [In; 6],
        out: Result<usize, (&ID3D12Resource, DXGI_FORMAT)>,
        size: [u32; 2],
        prm: [f32; 4],
        ext: [f32; 4],
        more: [f32; 4],
    ) {
        const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        for input in &inputs {
            if let In::Own(i) = input {
                self.to(list, *i, READ);
            }
        }
        let uav = match out {
            Ok(i) => {
                self.to(list, i, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
                let t = &self.sized.as_ref().expect("sized").texs[i];
                (t.res.clone(), t.format)
            }
            Err((r, f)) => (r.clone(), f),
        };
        let table = self.table(&inputs, (&uav.0, uav.1));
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
            more[0],
            more[1],
            more[2],
            more[3],
        ];
        // SAFETY: an open list; our root signature, pipeline and heap.
        unsafe {
            list.SetComputeRootSignature(&self.pipes.root);
            list.SetPipelineState(pipe);
            list.SetComputeRoot32BitConstants(0, 16, consts.as_ptr().cast(), 0);
            list.SetComputeRootDescriptorTable(1, table);
            let uav_table = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: table.ptr + u64::from(6 * self.step) };
            list.SetComputeRootDescriptorTable(2, uav_table);
            list.Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        }
    }

    /// Records the in-between frames of `r` (and keeps its frame as the next
    /// one's last). False: nothing recorded, the request is left to FSR.
    pub(crate) fn record(&mut self, r: &Request) -> bool {
        // SAFETY: a live resource's description.
        let desc = unsafe { r.frame.GetDesc() };
        let frame = [desc.Width as u32, desc.Height];
        let format = readable(desc.Format);
        if frame[0] == 0 || frame[1] == 0 {
            return false;
        }
        for (out, _) in &r.outputs {
            // SAFETY: as above.
            let o = unsafe { out.GetDesc() };
            if o.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 == 0
                || [o.Width as u32, o.Height] != frame
                || !self.can_store(readable(o.Format))
            {
                return false;
            }
        }
        if self.sized.as_ref().is_none_or(|s| s.frame != frame || s.format != format) {
            match self.make_sized(frame, format) {
                Ok(s) => self.sized = Some(s),
                Err(e) => {
                    tracing::warn!(error = %e, "motion interpolation: no textures; FSR's interpolation instead");
                    return false;
                }
            }
        }
        let view = view();
        // (Views 1 to 4 and 6 replace the in-between frames; 5 is the new
        // method's.)
        let debug = (1..=4).contains(&view) || view == 6;
        // The new method works from the game's motion for this frame only;
        // without it (the game's menus), FSR's interpolation, and the next
        // frame starts afresh (no last frame kept).
        let vectors = matches!(view, 0 | 5 | 7) && vectors_on_here();
        let stash_any = r.game.and_then(|id| self.stashes.iter().position(|s| s.frame == id && id != 0));
        if vectors && stash_any.is_none() {
            self.sized.as_mut().expect("sized").last_valid = false;
            self.to_fsr += 1;
            return false;
        }
        let list = r.list;
        // SAFETY: an open list; our heap.
        unsafe { list.SetDescriptorHeaps(&[Some(self.heap.clone())]) };
        // (Timed as ours while the card's costs are measured: read eight
        // requests on, when FFX's list has run.)
        let count = RECORDED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let timed = crate::host::costs::ring_begin(list, crate::host::costs::FRAMEGEN_OURS);
        {
            let mut queue = TIMED.lock().unwrap_or_else(|e| e.into_inner());
            let mut ready = Vec::new();
            while queue.front().is_some_and(|(at, _)| at + 8 <= count) {
                if let Some((_, stamp)) = queue.pop_front() {
                    ready.push(stamp);
                }
            }
            drop(queue);
            crate::host::costs::ring_read(&ready);
        }
        // Shots whose list has run, saved.
        let (due, waiting): (Vec<Shot>, Vec<Shot>) = std::mem::take(&mut self.shots).into_iter().partition(|s| s.due <= count);
        self.shots = waiting;
        for shot in due {
            drop(save_shot(shot));
        }
        const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        // This frame readable by compute shaders, as long as it needs to be.
        let frame_before = r.frame_state;
        let frame_read = if frame_before.0 & READ.0 == READ.0 { frame_before } else { READ };
        if frame_read != frame_before {
            // SAFETY: an open list; FFX's resource, put back below.
            unsafe { list.ResourceBarrier(&[crate::host::transition(r.frame, frame_before, frame_read)]) };
        }
        let this = In::Frame(r.frame.clone(), format);
        let p = self.pipes_clone();
        let (levels, choice) = {
            let s = self.sized.as_mut().expect("sized");
            if r.reset {
                s.last_valid = false;
                s.flow_valid = [false, false];
                s.before_last_valid = false;
            }
            (s.levels, s.choice)
        };
        let (new, prev, slot, last, valid, start, pyramid_last) = {
            let s = self.sized.as_ref().expect("sized");
            let new = s.new;
            (new, 1 - new, s.slot, s.last, s.last_valid, s.last_valid && s.flow_valid[1 - s.slot], s.pyramid_last)
        };
        // The pyramid of this frame (for the search; not with the new method).
        let (pyr_new, pyr_prev) = {
            let s = self.sized.as_ref().expect("sized");
            (s.pyr[new], s.pyr[prev])
        };
        if !vectors {
            self.pass(list, &p.luma, [this.clone(), In::None, In::None, In::None, In::None], Ok(pyr_new[0]), levels[0], [0.0; 4]);
            for l in 1..LEVELS {
                self.pass(list, &p.down, [In::Own(pyr_new[l - 1]), In::None, In::None, In::None, In::None], Ok(pyr_new[l]), levels[l], [0.0; 4]);
            }
        }
        let (flow, flowc, flowm, wide, refined, tall, chosen, cleaned, motion_t) = {
            let s = self.sized.as_ref().expect("sized");
            (s.flow, s.flowc, s.flowm, s.wide, s.refined, s.tall, s.chosen, s.cleaned, s.motion_t)
        };
        let top = LEVELS - 1;
        // The game's motion for this frame, if stashed (and its rectangle).
        let stash = r
            .game
            .filter(|_| !vectors && valid && game_motion_on_here())
            .and_then(|id| self.stashes.iter().position(|s| s.frame == id && id != 0));
        // (A debug view needs the stash whatever the switches say.)
        let viewed = stash_any.filter(|_| debug);
        // Whether this frame's motion was made (else: this frame as it is),
        // and whether by the search (its own last motion for the next).
        let mut moved = false;
        let mut searched = false;
        // The new method's stash for this frame, readable through the
        // in-between frames (with a last frame): its stash, the stash's used
        // share, whether depth is larger near, the tiles, and for the depth
        // checks the last frame's stash and its used share.
        let mut by_vectors = None;
        if debug {
            // (The view replaces the in-between frames: no motion is made.)
        } else if let Some(k) = stash_any.filter(|_| vectors && valid) {
            let (used, size, near_larger) = {
                let s = &self.stashes[k];
                // SAFETY: a live resource's description.
                let d = unsafe { s.tex.res.GetDesc() };
                (s.used, [d.Width as u32, d.Height], s.near_larger)
            };
            let share = [used[0] as f32 / size[0] as f32, used[1] as f32 / size[1] as f32];
            let tiles = self.sized.as_ref().expect("sized").tiles;
            let tile_size = [levels[0][0].div_ceil(TILE), levels[0][1].div_ceil(TILE)];
            self.stash_to(list, k, READ);
            self.pass(list, &p.tiles, [In::Stash(k), In::None, In::None, In::None, In::None], Ok(tiles), tile_size, [share[0], share[1], if near_larger { 1.0 } else { 0.0 }, if self.stashes[k].log_depth { 1.0 } else { 0.0 }]);
            let last_game = self.sized.as_ref().expect("sized").last_game;
            let prior = last_game
                .filter(|_| depth_on_here())
                .and_then(|id| self.stashes.iter().position(|s| s.frame == id && id != 0))
                .filter(|&b| b != k)
                .map(|b| {
                    let s = &self.stashes[b];
                    // SAFETY: a live resource's description.
                    let d = unsafe { s.tex.res.GetDesc() };
                    (b, [s.used[0] as f32 / d.Width as f32, s.used[1] as f32 / d.Height as f32])
                });
            if let Some((b, _)) = prior {
                self.stash_to(list, b, READ);
            }
            by_vectors = Some((k, share, near_larger, tiles, prior));
            moved = true;
            self.by_vectors += 1;
        } else if vectors {
            // (No last frame: this frame as it is.)
        } else if let Some(k) = stash {
            let (used, size, near_larger) = {
                let s = &self.stashes[k];
                // SAFETY: a live resource's description.
                let d = unsafe { s.tex.res.GetDesc() };
                (s.used, [d.Width as u32, d.Height], s.near_larger)
            };
            let rect = r.rect.unwrap_or([0, 0, frame[0], frame[1]]);
            let ext = [
                rect[0] as f32 / frame[0] as f32,
                rect[1] as f32 / frame[1] as f32,
                rect[2] as f32 / frame[0] as f32,
                rect[3] as f32 / frame[1] as f32,
            ];
            let share = [used[0] as f32 / size[0] as f32, used[1] as f32 / size[1] as f32];
            let (game, tiles) = {
                let s = self.sized.as_ref().expect("sized");
                (s.game, s.tiles)
            };
            let tile_size = [levels[0][0].div_ceil(TILE), levels[0][1].div_ceil(TILE)];
            self.stash_to(list, k, READ);
            self.pass(list, &p.tiles, [In::Stash(k), In::None, In::None, In::None, In::None], Ok(tiles), tile_size, [share[0], share[1], if near_larger { 1.0 } else { 0.0 }, if self.stashes[k].log_depth { 1.0 } else { 0.0 }]);
            // (At the middle in-between frame's time: the choice after is
            // judged there.)
            let middle = time_of(r.outputs.len().saturating_sub(1) as u32 / 2, r.outputs.len().max(1) as u32);
            self.pass_with(
                list,
                &p.gameflow,
                [In::Stash(k), In::Own(tiles), In::None, In::None, In::None],
                Ok(game),
                levels[0],
                [share[0], share[1], middle, if near_larger { 1.0 } else { 0.0 }],
                ext,
            );
            self.stash_to(list, k, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            let pic = [frame[0] as f32, frame[1] as f32, 1.0 / frame[0] as f32, 1.0 / frame[1] as f32];
            self.pass(list, &p.choose, [In::Own(last), this.clone(), In::Own(game), In::None, In::None], Ok(chosen), choice, pic);
            self.pass(list, &p.smooth, [In::Own(chosen), In::None, In::None, In::None, In::None], Ok(cleaned), choice, [0.0; 4]);
            self.by_game += 1;
            moved = true;
        } else if valid && pyramid_last {
            moved = true;
            searched = true;
            // Coarse to fine, each level cleaned before the next builds on it.
            for l in (0..LEVELS).rev() {
                let coarse = if l < top { In::Own(flowc[l + 1]) } else { In::None };
                let packed = (RADIUS[l] + 16 * PATCH[l]) as f32;
                let prm = [packed, if l < top { 1.0 } else { 0.0 }, PENALTY, if start { 1.0 } else { 0.0 }];
                self.pass(
                    list,
                    &p.search,
                    [In::Own(pyr_prev[l]), In::Own(pyr_new[l]), coarse, In::Own(flowm[1 - slot]), In::None],
                    Ok(flow[l]),
                    levels[l],
                    prm,
                );
                if l > 0 {
                    self.pass(list, &p.median, [In::Own(flow[l]), In::None, In::None, In::None, In::None], Ok(flowc[l]), levels[l], [0.0; 4]);
                }
            }
            // A wide consensus (a median 24 texels apart), the finest level
            // searched again against it, and once more with a tall,
            // spread-out patch; then the final median.
            self.pass(list, &p.median, [In::Own(flow[0]), In::None, In::None, In::None, In::None], Ok(wide), levels[0], [24.0, 0.0, 0.0, 0.0]);
            self.pass(
                list,
                &p.search,
                [In::Own(pyr_prev[0]), In::Own(pyr_new[0]), In::Own(wide), In::Own(flow[0]), In::None],
                Ok(refined),
                levels[0],
                [(1 + 16 * 2) as f32, 1.0, PENALTY * 2.0, 1.0],
            );
            self.pass(
                list,
                &p.search,
                [In::Own(pyr_prev[0]), In::Own(pyr_new[0]), In::Own(refined), In::Own(refined), In::None],
                Ok(tall),
                levels[0],
                [(2 + 16 + 256 * 10 + 4096 * 3) as f32, 1.0, 0.02, 0.0],
            );
            self.pass(list, &p.median, [In::Own(tall), In::None, In::None, In::None, In::None], Ok(flowm[slot]), levels[0], [0.0; 4]);
            // Every point's choice and its clean-up.
            let pic = [frame[0] as f32, frame[1] as f32, 1.0 / frame[0] as f32, 1.0 / frame[1] as f32];
            self.pass(list, &p.choose, [In::Own(last), this.clone(), In::Own(flowm[slot]), In::None, In::None], Ok(chosen), choice, pic);
            self.pass(list, &p.smooth, [In::Own(chosen), In::None, In::None, In::None, In::None], Ok(cleaned), choice, [0.0; 4]);
        }
        // A shot (the `[` key) of the first in-between frame made from the
        // game's motion with a last frame (else of a later one).
        let shot_stash = by_vectors.map(|b| b.0).or(stash);
        let shooting = !debug
            && valid
            && !r.outputs.is_empty()
            && shot_stash.is_some()
            && shoot_asked();
        // The HUD-less picture (of this frame's size), readable for a view of
        // the HUD, the new method and a shot.
        let hudless = r.hudless.filter(|_| view == 3 || vectors || shooting).and_then(|(res, state)| {
            // SAFETY: a live resource's description.
            let d = unsafe { res.GetDesc() };
            if [d.Width as u32, d.Height] != frame {
                return None;
            }
            let format = readable(d.Format);
            let read = if state.0 & READ.0 == READ.0 { state } else { READ };
            if read != state {
                // SAFETY: an open list; the HUD-less picture, put back below.
                unsafe { list.ResourceBarrier(&[crate::host::transition(res, state, read)]) };
            }
            Some((res, state, read, format))
        });
        let rect = r.rect.unwrap_or([0, 0, frame[0], frame[1]]);
        let ext = [
            rect[0] as f32 / frame[0] as f32,
            rect[1] as f32 / frame[1] as f32,
            rect[2] as f32 / frame[0] as f32,
            rect[3] as f32 / frame[1] as f32,
        ];
        let view_share = viewed.map(|k| {
            let s = &self.stashes[k];
            // SAFETY: a live resource's description.
            let d = unsafe { s.tex.res.GetDesc() };
            ([s.used[0] as f32 / d.Width as f32, s.used[1] as f32 / d.Height as f32], s.near_larger)
        });
        if let Some(k) = viewed {
            self.stash_to(list, k, READ);
        }
        // The in-between frames.
        let n = r.outputs.len() as u32;
        for (i, (out, state)) in r.outputs.iter().enumerate() {
            let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            if *state != uav {
                // SAFETY: an open list; FFX's resource, put back below.
                unsafe { list.ResourceBarrier(&[crate::host::transition(out, *state, uav)]) };
            }
            // SAFETY: a live resource's description.
            let o_format = unsafe { out.GetDesc() }.Format;
            if let (true, Some(k), Some((share, near_larger))) = (debug, viewed, view_share) {
                let hud = hudless.map_or(this.clone(), |(res, _, _, f)| In::Frame(res.clone(), f));
                self.pass_with(
                    list,
                    &p.view,
                    [In::Own(last), this.clone(), In::Stash(k), hud, In::None],
                    Err((out, o_format)),
                    frame,
                    [share[0], share[1], view as f32, if near_larger { 1.0 } else { 0.0 }],
                    ext,
                );
            } else if let Some((k, share, near_larger, tiles, prior)) = by_vectors {
                let mut how = NewMethod {
                    stash: k,
                    share,
                    near_larger,
                    tiles,
                    motion_t,
                    last,
                    this: this.clone(),
                    hud: hudless.map(|(res, _, _, f)| In::Frame(res.clone(), f)),
                    frame,
                    ext,
                    same_motion: same_motion_on_here(),
                    picture: picture_on_here(),
                    edge_motion: edge_motion_on_here(),
                    light: None,
                    before: self.before_now(),
                };
                // (The edge light fitted once a real frame, with the last
                // frame's stash.)
                if let (0, true, Some(b)) = (i, edge_light_on_here(), prior) {
                    self.fit_light(list, &p, &how, b);
                }
                how.light = self.light_now();
                let show = match view {
                    5 => Show::HowMade,
                    7 => Show::Sources,
                    _ => Show::Frame,
                };
                self.new_method(list, &p, &how, prior, time_of(i as u32, n), Err((out, o_format)), show);
            } else {
                self.pass(
                    list,
                    &p.between,
                    [In::Own(last), this.clone(), In::Own(cleaned), In::None, In::None],
                    Err((out, o_format)),
                    frame,
                    [time_of(i as u32, n), if moved { 1.0 } else { 0.0 }, 0.0, 0.0],
                );
            }
            // SAFETY: as above.
            unsafe {
                list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::transmute_copy(*out) }),
                    },
                }]);
                if *state != uav {
                    list.ResourceBarrier(&[crate::host::transition(out, uav, *state)]);
                }
            }
        }
        if let (true, Some(k)) = (shooting, shot_stash) {
            let (share, near_larger) = {
                let s = &self.stashes[k];
                // SAFETY: a live resource's description.
                let d = unsafe { s.tex.res.GetDesc() };
                ([s.used[0] as f32 / d.Width as f32, s.used[1] as f32 / d.Height as f32], s.near_larger)
            };
            let (tiles, last_game) = {
                let s = self.sized.as_ref().expect("sized");
                (s.tiles, s.last_game)
            };
            // (The last frame's stash whatever the depth checks' switch says.)
            let prior = last_game.and_then(|id| self.stashes.iter().position(|s| s.frame == id && id != 0)).filter(|&b| b != k).map(|b| {
                let s = &self.stashes[b];
                // SAFETY: a live resource's description.
                let d = unsafe { s.tex.res.GetDesc() };
                (b, [s.used[0] as f32 / d.Width as f32, s.used[1] as f32 / d.Height as f32])
            });
            let how = NewMethod {
                stash: k,
                share,
                near_larger,
                tiles,
                motion_t,
                last,
                this: this.clone(),
                hud: hudless.map(|(res, _, _, f)| In::Frame(res.clone(), f)),
                frame,
                ext,
                same_motion: same_motion_on_here(),
                    picture: picture_on_here(),
                    edge_motion: edge_motion_on_here(),
                light: self.light_now(),
                before: self.before_now(),
            };
            let shown = by_vectors.map(|b| b.4);
            let about = format!(
                "In-between time {:.3} (0 the last frame, 1 this one) of {} in-between frame(s); made by {}; depth checks {}; motion checks {}; edge light correction {}; picture checks {}; edge motion {}; HUD-less picture {}; frame {}x{}, format {}.\n\
                 this-frame: the real frame after it; last-frame: the real frame before it (the new method keeps it without the HUD).\n\
                 0-in-between: the in-between frame as shown. 1-motion: the game's motion (direction as colour, speed as brightness, 32 pixels a frame full). 2-depth: near bright. 3-hud: the HUD in red. 4-this-vs-last-moved: this frame against the last one moved by the motion (dark where they match).\n\
                 5-how-made: the new method's choice per pixel (green both frames, blue this frame alone, red the last frame alone, yellow neither, magenta by the picture checks). 6-new-without-depth-checks, 7-new-with-depth-checks and 8-new-with-depth-and-motion-checks: the new method's in-between frame each way (with the edge light correction as set; 7 and 8 without the picture checks and the edge motion, as before them). 9-new-without-edge-light: as 8 without the edge light correction. edge-light-map: the screen's own darkening as fitted (grey half: none; darker: the picture darker there).\n",
                time_of(0, n),
                n,
                if shown.is_some() { "the new method (game vectors)" } else { "the Playstation Window (game motion)" },
                if shown.is_some_and(|p| p.is_some()) { "on" } else { "off" },
                if shown.is_some_and(|p| p.is_some()) && how.same_motion { "on" } else { "off" },
                if shown.is_some() && how.light.is_some() { "on" } else { "off" },
                if shown.is_some_and(|p| p.is_some()) && how.picture { "on" } else { "off" },
                if shown.is_some_and(|p| p.is_some()) && how.edge_motion { "on" } else { "off" },
                if hudless.is_some() { "given" } else { "not given" },
                frame[0],
                frame[1],
                format.0,
            );
            self.take_shot(list, &p, &how, shown, prior, (cleaned, moved), time_of(0, n), about, count);
        }
        // This frame kept as the next one's last (for the new method its
        // HUD-less picture, if given: the HUD stays out of the scene).
        let kept = match hudless {
            Some((res, _, _, f)) if vectors => In::Frame(res.clone(), f),
            _ => this,
        };
        // (With the three frames, the last one first becomes the one before.)
        let (before_last, last_was_valid) = {
            let s = self.sized.as_ref().expect("sized");
            (s.before_last, s.last_valid)
        };
        if let Some(a) = before_last.filter(|_| vectors && three_on_here()) {
            if last_was_valid {
                self.pass(list, &p.keep, [In::Own(last), In::None, In::None, In::None, In::None], Ok(a), frame, [0.0; 4]);
            }
            self.sized.as_mut().expect("sized").before_last_valid = last_was_valid;
        }
        self.pass(list, &p.keep, [kept, In::None, In::None, In::None, In::None], Ok(last), frame, [0.0; 4]);
        if let Some(k) = viewed.or(by_vectors.map(|(k, ..)| k)) {
            self.stash_to(list, k, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        }
        if let Some((.., Some((b, _)))) = by_vectors {
            self.stash_to(list, b, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        }
        if let Some((res, state, read, _)) = hudless
            && read != state
        {
            // SAFETY: as above.
            unsafe { list.ResourceBarrier(&[crate::host::transition(res, read, state)]) };
        }
        if frame_read != frame_before {
            // SAFETY: as above.
            unsafe { list.ResourceBarrier(&[crate::host::transition(r.frame, frame_read, frame_before)]) };
        }
        if let Some(stamp) = timed {
            crate::host::costs::ring_end(list, &stamp);
            TIMED.lock().unwrap_or_else(|e| e.into_inner()).push_back((count, stamp));
        }
        let s = self.sized.as_mut().expect("sized");
        // (The search's own last motion only from the search.)
        s.flow_valid[slot] = searched;
        if searched {
            s.slot = 1 - slot;
        }
        s.new = prev;
        s.pyramid_last = !vectors;
        s.last_game = r.game;
        s.last_valid = true;
        true
    }

    /// The new method's in-between frame at time `t` into `out`: its motion
    /// at `t` (with the depth checks given the last frame's stash, `prior`),
    /// then the frame (or a debug picture, `show`).
    #[allow(clippy::too_many_arguments)]
    fn new_method(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        p: &Pipes,
        how: &NewMethod,
        prior: Option<(usize, [f32; 2])>,
        t: f32,
        out: Result<usize, (&ID3D12Resource, DXGI_FORMAT)>,
        show: Show,
    ) {
        let (last_stash, last_share) = prior.map_or((In::None, [0.0; 2]), |(b, sh)| (In::Stash(b), sh));
        // (The path needs the last frame's motion; the stencil classes and
        // reactive levels, stashes that hold them: this frame's, and for the
        // classes the last one's too.)
        let (this_classes, this_levels, this_log) = {
            let st = &self.stashes[how.stash];
            (st.classes, st.levels, st.log_depth)
        };
        let path = path_on_here() && prior.is_some();
        let classes = stencil_mask_here() != 0 && this_classes && prior.is_none_or(|(b, _)| self.stashes[b].classes);
        let levels = reactive_on_here() && this_levels;
        let speed_strict = speed_strict_on_here();
        // (The frame before the last one for the picture checks' choice.)
        let before_picture = match how.before {
            Some(a) if how.picture && prior.is_some() => In::Own(a),
            _ => In::None,
        };
        let three = !matches!(before_picture, In::None);
        // (Camera cuts the game does not flag: the verdict for this frame,
        // before its motion is made.)
        let cut_check = cut_detect_on_here() && prior.is_some();
        if let (true, Some((b, last_share))) = (cut_check, prior) {
            let log = if this_log { 1.0 } else { 0.0 };
            self.pass_more(
                list,
                &p.cuts,
                [In::Stash(how.stash), In::None, In::Stash(b), In::None, In::None],
                Ok(how.tiles),
                [8, 8],
                [how.share[0], how.share[1], 0.0, if how.near_larger { 1.0 } else { 0.0 }],
                [last_share[0], last_share[1], 0.0, log],
                [0.0; 4],
            );
        }
        let flags = u16::from(how.same_motion)
            + 2 * u16::from(how.picture)
            + 4 * u16::from(how.edge_motion)
            + 8 * u16::from(path)
            + 16 * u16::from(classes)
            + 32 * u16::from(levels)
            + 64 * u16::from(speed_strict)
            + 128 * u16::from(backfill_on_here())
            + 256 * u16::from(wide_search_on_here())
            + 512 * u16::from(this_log)
            + 1024 * u16::from(perspective_on_here() && prior.is_some())
            + 2048 * u16::from(three)
            + 4096 * u16::from(cut_check);
        let (last_picture, this_picture) = if how.picture {
            (In::Own(how.last), how.hud.clone().unwrap_or_else(|| how.this.clone()))
        } else {
            (In::None, In::None)
        };
        self.pass_six(
            list,
            &p.vecflow,
            [In::Stash(how.stash), In::Own(how.tiles), last_stash, last_picture, this_picture, before_picture],
            Ok(how.motion_t),
            motion_size(how.frame),
            [how.share[0], how.share[1], t, if how.near_larger { 1.0 } else { 0.0 }],
            [last_share[0], last_share[1], if prior.is_some() { 1.0 } else { 0.0 }, f32::from(flags)],
            how.ext,
        );
        let linear = self.sized.as_ref().is_some_and(|s| s.format == DXGI_FORMAT_R16G16B16A16_FLOAT);
        let lit = match how.light {
            None => 0.0,
            Some(_) if linear => 2.0,
            Some(_) => 1.0,
        };
        let shown = match show {
            Show::Frame => 0.0,
            Show::HowMade => 1.0,
            Show::Light => 2.0,
            Show::Sources => 3.0,
        };
        self.pass_with(
            list,
            &p.vectors,
            [In::Own(how.last), how.this.clone(), In::Own(how.motion_t), how.hud.clone().unwrap_or(In::None), how.light.map_or(In::None, In::Own)],
            out,
            how.frame,
            [t, if how.hud.is_some() { 1.0 } else { 0.0 }, shown, lit],
            how.ext,
        );
    }

    /// The edge light's fit (the shader's `litfit` and `litsolve`): this
    /// frame's surfaces against the last frame's (its stash `prior`), added
    /// to the sums kept and solved into the state not current, which then
    /// is.
    fn fit_light(&mut self, list: &ID3D12GraphicsCommandList, p: &Pipes, how: &NewMethod, prior: (usize, [f32; 2])) {
        let (sums, state, at, valid, linear) = {
            let s = self.sized.as_ref().expect("sized");
            (s.light_sums, s.light, s.light_at, s.light_valid, s.format == DXGI_FORMAT_R16G16B16A16_FLOAT)
        };
        let grid = motion_size(how.frame);
        self.pass_more(
            list,
            &p.litfit,
            [In::Stash(how.stash), In::Stash(prior.0), In::Own(how.last), how.hud.clone().unwrap_or_else(|| how.this.clone()), In::None],
            Ok(sums),
            grid,
            [how.share[0], how.share[1], 0.0, if how.near_larger { 1.0 } else { 0.0 }],
            how.ext,
            [prior.1[0], prior.1[1], if linear { 1.0 } else { 0.0 }, if self.stashes[how.stash].log_depth { 1.0 } else { 0.0 }],
        );
        self.pass(
            list,
            &p.litsolve,
            [In::Own(sums), In::Own(state[at]), In::None, In::None, In::None],
            Ok(state[1 - at]),
            [1, 1],
            [grid[0].div_ceil(8) as f32, grid[1].div_ceil(8) as f32, LIGHT_KEEP, if valid { 0.0 } else { 1.0 }],
        );
        let s = self.sized.as_mut().expect("sized");
        s.light_at = 1 - at;
        s.light_valid = true;
    }

    /// The frame before the last one, when kept and of it, with the three
    /// frames on ([`three_on_here`]).
    fn before_now(&self) -> Option<usize> {
        let s = self.sized.as_ref()?;
        s.before_last.filter(|_| s.before_last_valid && three_on_here())
    }

    /// The edge light's current state, if its switch is on and a fit was
    /// made.
    fn light_now(&self) -> Option<usize> {
        let s = self.sized.as_ref()?;
        (edge_light_on_here() && s.light_valid).then_some(s.light[s.light_at])
    }

    /// A shot ([`shoot`]) of this request's first in-between frame, at time
    /// `t`, before this frame replaces the last: both real frames, the
    /// in-between frame as shown (`shown`: by the new method, with the stash
    /// it checked depth against; none: the Playstation Window's, from
    /// `window`: its cleaned motion and whether it moved), every debug view,
    /// and the new method's frame without and with its depth checks; each
    /// read back, saved some requests on.
    #[allow(clippy::too_many_arguments)]
    fn take_shot(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        p: &Pipes,
        how: &NewMethod,
        shown: Option<Option<(usize, [f32; 2])>>,
        prior: Option<(usize, [f32; 2])>,
        window: (usize, bool),
        t: f32,
        about: String,
        count: u64,
    ) {
        const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        let Some((scratch, _)) = self.shot_textures(how.frame) else {
            return;
        };
        let Some(folder) = crate::overlay::record::shot_folder() else {
            return;
        };
        let float = self.sized.as_ref().is_some_and(|s| s.format == DXGI_FORMAT_R16G16B16A16_FLOAT);
        self.stash_to(list, how.stash, READ);
        if let Some((b, _)) = prior {
            self.stash_to(list, b, READ);
        }
        let none = || [In::None, In::None, In::None, In::None];
        let mut taken = Vec::new();
        let [a, b, c, d] = none();
        self.pass(list, &p.keep, [how.this.clone(), a, b, c, d], Ok(scratch), how.frame, [0.0; 4]);
        self.shot_out(list, p, "this-frame", float, &mut taken);
        let [a, b, c, d] = none();
        self.pass(list, &p.keep, [In::Own(how.last), a, b, c, d], Ok(scratch), how.frame, [0.0; 4]);
        self.shot_out(list, p, "last-frame", float, &mut taken);
        match shown {
            Some(checked) => self.new_method(list, p, how, checked, t, Ok(scratch), Show::Frame),
            None => self.pass(
                list,
                &p.between,
                [In::Own(how.last), how.this.clone(), In::Own(window.0), In::None, In::None],
                Ok(scratch),
                how.frame,
                [t, if window.1 { 1.0 } else { 0.0 }, 0.0, 0.0],
            ),
        }
        self.shot_out(list, p, "0-in-between", float, &mut taken);
        for (v, name) in [(1.0, "1-motion"), (2.0, "2-depth"), (3.0, "3-hud"), (4.0, "4-this-vs-last-moved")] {
            self.pass_with(
                list,
                &p.view,
                [In::Own(how.last), how.this.clone(), In::Stash(how.stash), how.hud.clone().unwrap_or_else(|| how.this.clone()), In::None],
                Ok(scratch),
                how.frame,
                [how.share[0], how.share[1], v, if how.near_larger { 1.0 } else { 0.0 }],
                how.ext,
            );
            self.shot_out(list, p, name, float, &mut taken);
        }
        self.new_method(list, p, how, prior, t, Ok(scratch), Show::HowMade);
        self.shot_out(list, p, "5-how-made", float, &mut taken);
        self.new_method(list, p, how, None, t, Ok(scratch), Show::Frame);
        self.shot_out(list, p, "6-new-without-depth-checks", float, &mut taken);
        if prior.is_some() {
            self.new_method(list, p, &NewMethod { same_motion: false, picture: false, edge_motion: false, ..how.clone() }, prior, t, Ok(scratch), Show::Frame);
            self.shot_out(list, p, "7-new-with-depth-checks", float, &mut taken);
            self.new_method(list, p, &NewMethod { same_motion: true, picture: false, edge_motion: false, ..how.clone() }, prior, t, Ok(scratch), Show::Frame);
            self.shot_out(list, p, "8-new-with-depth-and-motion-checks", float, &mut taken);
            self.new_method(list, p, &NewMethod { same_motion: true, picture: false, edge_motion: false, light: None, ..how.clone() }, prior, t, Ok(scratch), Show::Frame);
            self.shot_out(list, p, "9-new-without-edge-light", float, &mut taken);
        }
        // (The fit whether or not its correction is on.)
        let fitted = self.sized.as_ref().and_then(|s| s.light_valid.then_some(s.light[s.light_at]));
        self.new_method(list, p, &NewMethod { light: fitted, ..how.clone() }, prior, t, Ok(scratch), Show::Light);
        self.shot_out(list, p, "edge-light-map", float, &mut taken);
        self.stash_to(list, how.stash, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        if let Some((b, _)) = prior {
            self.stash_to(list, b, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        }
        crate::overlay::record::shot(&folder);
        self.shots.push(Shot { due: count + 16, folder, about, pictures: taken });
    }

    /// The shot's 16-bit picture as 8-bit colour, copied out to be read back
    /// as `name` (`float`: the frame is in linear light).
    fn shot_out(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        p: &Pipes,
        name: &str,
        float: bool,
        taken: &mut Vec<(String, ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
    ) {
        let Some((scratch, rgba, frame)) = self.sized.as_ref().and_then(|s| s.shot.map(|(a, b)| (a, b, s.frame))) else {
            return;
        };
        self.pass(list, &p.shot, [In::Own(scratch), In::None, In::None, In::None, In::None], Ok(rgba), frame, [if float { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0]);
        self.to(list, rgba, D3D12_RESOURCE_STATE_COPY_SOURCE);
        let tex = self.sized.as_ref().expect("sized").texs[rgba].res.clone();
        if let Some((buffer, footprint)) = read_back(&self.device, list, &tex) {
            taken.push((name.to_owned(), buffer, footprint));
        }
    }

    /// The shot's textures for frames of `frame` (made at the first shot).
    fn shot_textures(&mut self, frame: [u32; 2]) -> Option<(usize, usize)> {
        if let Some(at) = self.sized.as_ref()?.shot {
            return Some(at);
        }
        let wide = self.texture(frame, DXGI_FORMAT_R16G16B16A16_FLOAT).ok()?;
        let bytes = self.texture(frame, DXGI_FORMAT_R8G8B8A8_UNORM).ok()?;
        let s = self.sized.as_mut()?;
        s.texs.push(wide);
        s.texs.push(bytes);
        let at = (s.texs.len() - 2, s.texs.len() - 1);
        s.shot = Some(at);
        Some(at)
    }

    fn pipes_clone(&self) -> Pipes {
        Pipes {
            root: self.pipes.root.clone(),
            luma: self.pipes.luma.clone(),
            down: self.pipes.down.clone(),
            search: self.pipes.search.clone(),
            median: self.pipes.median.clone(),
            choose: self.pipes.choose.clone(),
            smooth: self.pipes.smooth.clone(),
            between: self.pipes.between.clone(),
            keep: self.pipes.keep.clone(),
            stash: self.pipes.stash.clone(),
            gameflow: self.pipes.gameflow.clone(),
            tiles: self.pipes.tiles.clone(),
            view: self.pipes.view.clone(),
            vecflow: self.pipes.vecflow.clone(),
            vectors: self.pipes.vectors.clone(),
            shot: self.pipes.shot.clone(),
            litfit: self.pipes.litfit.clone(),
            litsolve: self.pipes.litsolve.clone(),
            cuts: self.pipes.cuts.clone(),
        }
    }

    /// Stash `k`'s texture to `state` on `list`, if it is not in it.
    fn stash_to(&mut self, list: &ID3D12GraphicsCommandList, k: usize, state: D3D12_RESOURCE_STATES) {
        let t = &mut self.stashes[k].tex;
        if t.state == state {
            return;
        }
        let barrier = crate::host::transition(&t.res, t.state, state);
        t.state = state;
        // SAFETY: an open list; our texture.
        unsafe { list.ResourceBarrier(&[barrier]) };
    }

    /// A stash texture for `render`, or why not.
    fn stash_texture(&self, render: [u32; 2]) -> windows::core::Result<Stashed> {
        Ok(Stashed {
            tex: self.texture(render, DXGI_FORMAT_R16G16B16A16_FLOAT)?,
            frame: 0,
            used: [0, 0],
            near_larger: false,
            classes: false,
            levels: false,
            log_depth: false,
        })
    }

    /// Stashes the game's motion of prepare pass `g.frame` (see [`stash`]).
    /// False: nothing recorded.
    pub(crate) fn stash(&mut self, g: &GameMotion) -> bool {
        const F16X2: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
        const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        if g.frame == 0 || g.render.contains(&0) || g.grid.contains(&0) || !self.can_store(F16X2) {
            return false;
        }
        self.stashed += 1;
        let stashed = self.stashed;
        self.retired.retain(|(_, at)| stashed < at + 8);
        let k = (g.frame % STASHES as u64) as usize;
        while self.stashes.len() < STASHES {
            match self.stash_texture(g.render) {
                Ok(s) => self.stashes.push(s),
                Err(e) => {
                    tracing::warn!(error = %e, "motion interpolation: no stash for the game's motion; the search instead");
                    return false;
                }
            }
        }
        // SAFETY: a live resource's description.
        let d = unsafe { self.stashes[k].tex.res.GetDesc() };
        if d.Width < u64::from(g.render[0]) || d.Height < g.render[1] {
            let Ok(made) = self.stash_texture(g.render) else {
                return false;
            };
            let old = std::mem::replace(&mut self.stashes[k], made);
            self.retired.push((old.tex, stashed));
        }
        let list = g.list;
        let p = self.pipes_clone();
        // SAFETY: an open list; our heap (the list's own are bound again
        // before its next draw or dispatch: `crate::external::record`).
        unsafe { list.SetDescriptorHeaps(&[Some(self.heap.clone())]) };
        let mut put_back = Vec::new();
        // SAFETY: live resources' descriptions.
        let (mf, df) = unsafe { (g.motion.0.GetDesc().Format, g.depth.0.GetDesc().Format) };
        inputs_seen(df, g.reactive.is_some(), g.transparency.is_some());
        // The fourth channel: stencil classes (the bits kept, all of them for
        // debug view 6) and reactive levels, when asked for and given.
        let viewing = view() == 6;
        let mask = if viewing { 255 } else { stencil_mask_here() };
        let plane = stencil_plane(df).filter(|_| mask != 0);
        let levels = (viewing || reactive_on_here()) && (g.reactive.is_some() || g.transparency.is_some());
        let reactive = g.reactive.filter(|_| levels);
        let transparency = g.transparency.filter(|_| levels);
        let bits = u8::from(plane.is_some()) + 2 * u8::from(reactive.is_some()) + 4 * u8::from(transparency.is_some());
        // (Log nearness only for the new method, the one reader that knows it.)
        let log_depth = depth_log_on_here() && vectors_on_here();
        for (res, state) in [Some(g.motion), Some(g.depth), reactive, transparency].into_iter().flatten() {
            if state.0 & READ.0 != READ.0 {
                // (Read states add up; a writable one gives way.)
                let writes = D3D12_RESOURCE_STATE_UNORDERED_ACCESS.0
                    | D3D12_RESOURCE_STATE_COPY_DEST.0
                    | D3D12_RESOURCE_STATE_RENDER_TARGET.0
                    | D3D12_RESOURCE_STATE_DEPTH_WRITE.0;
                let to = if state.0 & writes != 0 || state == D3D12_RESOURCE_STATE_COMMON {
                    READ
                } else {
                    D3D12_RESOURCE_STATES(state.0 | READ.0)
                };
                // SAFETY: an open list; the game's resource, put back below.
                unsafe { list.ResourceBarrier(&[crate::host::transition(res, state, to)]) };
                put_back.push((res, to, state));
            }
        }
        self.stash_to(list, k, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        let out = self.stashes[k].tex.res.clone();
        let mask_in = |m: Option<(&ID3D12Resource, D3D12_RESOURCE_STATES)>| {
            // SAFETY: a live resource's description.
            m.map_or(In::None, |(r, _)| In::Frame(r.clone(), unsafe { r.GetDesc() }.Format))
        };
        self.pass_with(
            list,
            &p.stash,
            [
                In::Frame(g.motion.0.clone(), mf),
                In::Frame(g.depth.0.clone(), df),
                plane.map_or(In::None, |f| In::Plane1(g.depth.0.clone(), f)),
                mask_in(reactive),
                mask_in(transparency),
            ],
            Err((&out, F16X2)),
            g.render,
            [g.scale[0], g.scale[1], if g.inverted { 1.0 } else { 0.0 }, if log_depth { 1.0 } else { 0.0 }],
            [g.grid[0] as f32 / g.render[0] as f32, g.grid[1] as f32 / g.render[1] as f32, f32::from(mask), f32::from(bits)],
        );
        for (res, from, to) in put_back {
            // SAFETY: as above.
            unsafe { list.ResourceBarrier(&[crate::host::transition(res, from, to)]) };
        }
        let s = &mut self.stashes[k];
        s.frame = g.frame;
        s.used = g.render;
        s.near_larger = g.inverted;
        s.classes = plane.is_some();
        s.levels = levels;
        s.log_depth = log_depth;
        true
    }

    /// Whether the card stores to textures of `format` from shaders.
    fn can_store(&self, format: DXGI_FORMAT) -> bool {
        let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: format, ..Default::default() };
        // SAFETY: the query writes the structure of its size.
        let asked = unsafe {
            self.device.CheckFeatureSupport(
                D3D12_FEATURE_FORMAT_SUPPORT,
                (&raw mut support).cast(),
                size_of_val(&support) as u32,
            )
        };
        asked.is_ok() && support.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE.0 != 0
    }
}

/// A copy of `texture` (in the copy-source state) recorded on `list` into a
/// readback buffer of its own, and the rows' layout there.
fn read_back(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
) -> Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)> {
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0;
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: a live texture's layout; a plain creation; an open list and
    // locations naming live resources.
    unsafe {
        device.GetCopyableFootprints(&texture.GetDesc(), 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total));
        device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: total,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut buffer,
            )
            .ok()?;
        let buffer = buffer?;
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        Some((buffer, footprint))
    }
}

/// Whether a shot was asked for (and the ask taken; tests ask their own).
fn shoot_asked() -> bool {
    #[cfg(test)]
    if TEST_SHOOT.get() {
        TEST_SHOOT.set(false);
        return true;
    }
    SHOOT.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// A shot's pictures read back (their list has run) and saved as PNG files on
/// a thread of their own.
fn save_shot(shot: Shot) -> std::thread::JoinHandle<()> {
    let mut pictures = Vec::new();
    for (name, buffer, footprint) in &shot.pictures {
        let f = footprint.Footprint;
        let (w, h, pitch) = (f.Width as usize, f.Height as usize, f.RowPitch as usize);
        if w == 0 || h == 0 {
            continue;
        }
        let len = pitch * (h - 1) + w * 4;
        let mut data = std::ptr::null_mut();
        // SAFETY: a readback buffer of the footprint's rows, written by a
        // list that has run.
        unsafe {
            if buffer.Map(0, None, Some(&mut data)).is_err() {
                continue;
            }
            let rows = std::slice::from_raw_parts(data.cast::<u8>(), len).to_vec();
            buffer.Unmap(0, None);
            pictures.push((name.clone(), w, h, pitch, rows));
        }
    }
    let (folder, about) = (shot.folder, shot.about);
    std::thread::spawn(move || {
        if let Err(e) = std::fs::create_dir_all(&folder) {
            tracing::warn!(error = %e, folder = %folder.display(), "frame generation shot: no folder");
            return;
        }
        for (name, w, h, pitch, rows) in pictures {
            let mut rgb = Vec::with_capacity(w * h * 3);
            for y in 0..h {
                for px in rows[y * pitch..][..w * 4].chunks_exact(4) {
                    rgb.extend_from_slice(&px[..3]);
                }
            }
            let path = folder.join(format!("{name}.png"));
            if let Err(e) = std::fs::write(&path, crate::png::png(w as u32, h as u32, &rgb)) {
                tracing::warn!(error = %e, path = %path.display(), "frame generation shot: a picture not saved");
            }
        }
        let _ = std::fs::write(folder.join("about.txt"), about);
        tracing::info!(folder = %folder.display(), "frame generation shot saved");
    })
}

/// The interpolator, made at the first request.
static INTERP: Mutex<Option<Result<Interp, ()>>> = Mutex::new(None);

/// Records `r`'s in-between frames with ours ([`on`]); false: the request is
/// left to FSR's interpolation (not made, or not possible for it).
pub(crate) fn generate(r: &Request) -> bool {
    let mut slot = INTERP.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        let made = crate::host::host().ok_or(()).and_then(|h| {
            Interp::new(&h.device).map_err(|e| tracing::warn!(error = %e, "motion interpolation: the passes did not build; FSR's instead"))
        });
        *slot = Some(made);
    }
    let Some(Ok(interp)) = slot.as_mut() else {
        return false;
    };
    let to_fsr = interp.to_fsr;
    let done = interp.record(r);
    // (The new method leaving a frame without the game's motion to FSR is
    // expected.)
    if !done && interp.to_fsr == to_fsr {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!("motion interpolation: an in-between frame it cannot write; FSR's instead"));
    }
    done
}

/// Stashes the game's motion for the in-between frames of prepare pass
/// `g.frame` ([`stash_wanted`]); false: nothing recorded (they are then
/// made by the search, or FSR with the new method).
pub(crate) fn stash(g: &GameMotion) -> bool {
    let mut slot = INTERP.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        let made = crate::host::host().ok_or(()).and_then(|h| {
            Interp::new(&h.device).map_err(|e| tracing::warn!(error = %e, "motion interpolation: the passes did not build; FSR's instead"))
        });
        *slot = Some(made);
    }
    let Some(Ok(interp)) = slot.as_mut() else {
        return false;
    };
    interp.stash(g)
}

/// Whether a stash is used (the menu's switch; tests set their own).
fn game_motion_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_GAME_MOTION.get() {
        return on;
    }
    crate::live::FRAMEGEN_GAME_MOTION.get()
}

/// Whether the new method checks depth (the menu's switch; tests set their
/// own).
fn depth_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_DEPTH.get() {
        return on;
    }
    crate::live::FRAMEGEN_DEPTH.get()
}

/// Whether the new method corrects for the edge light (the menu's switch;
/// tests set their own).
fn edge_light_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_EDGE_LIGHT.get() {
        return on;
    }
    crate::live::FRAMEGEN_EDGE_LIGHT.get()
}

/// Whether the new method's depth checks also check motion (the menu's
/// switch; tests set their own).
fn same_motion_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_SAME_MOTION.get() {
        return on;
    }
    crate::live::FRAMEGEN_SAME_MOTION.get()
}

/// Whether the new method checks its blends on the pictures (the menu's
/// switch; tests set their own).
fn picture_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_PICTURE.get() {
        return on;
    }
    crate::live::FRAMEGEN_PICTURE.get()
}

/// Whether the new method moves the edge bands by this frame's motion (the
/// menu's switch; tests set their own).
fn edge_motion_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_EDGE_MOTION.get() {
        return on;
    }
    crate::live::FRAMEGEN_EDGE_MOTION.get()
}

/// Whether the new method makes the in-between frames (the menu's switch;
/// tests set their own).
fn vectors_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_VECTORS.get() {
        return on;
    }
    crate::live::FRAMEGEN_VECTORS.get()
}

/// The motion path ([`crate::live::FRAMEGEN_PATH`]; tests set their own).
fn path_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_PATH.get() {
        return on;
    }
    crate::live::FRAMEGEN_PATH.get()
}

/// The stencil bits that make a class ([`crate::live::FRAMEGEN_STENCIL`] on
/// and [`crate::live::FRAMEGEN_STENCIL_MASK`]; 0 none; tests set their own).
fn stencil_mask_here() -> u8 {
    #[cfg(test)]
    if let Some(mask) = TEST_STENCIL.get() {
        return mask;
    }
    if crate::live::FRAMEGEN_STENCIL.get() { crate::live::FRAMEGEN_STENCIL_MASK.get().round().clamp(0.0, 255.0) as u8 } else { 0 }
}

/// The reactive levels ([`crate::live::FRAMEGEN_REACTIVE`]; tests set their
/// own).
fn reactive_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_REACTIVE.get() {
        return on;
    }
    crate::live::FRAMEGEN_REACTIVE.get()
}

/// The stricter blending with speed, and for thin things
/// ([`crate::live::FRAMEGEN_SPEED_STRICT`]; tests set their own).
fn speed_strict_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_SPEED_STRICT.get() {
        return on;
    }
    crate::live::FRAMEGEN_SPEED_STRICT.get()
}

/// The fill by the background's motion where neither frame lands
/// ([`crate::live::FRAMEGEN_BACKFILL`]; tests set their own).
fn backfill_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_BACKFILL.get() {
        return on;
    }
    crate::live::FRAMEGEN_BACKFILL.get()
}

/// The wider search for large motion ([`crate::live::FRAMEGEN_WIDE_SEARCH`];
/// tests set their own).
fn wide_search_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_WIDE_SEARCH.get() {
        return on;
    }
    crate::live::FRAMEGEN_WIDE_SEARCH.get()
}

/// The stash's depth as log2 of nearness ([`crate::live::FRAMEGEN_DEPTH_LOG`];
/// tests set their own).
fn depth_log_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_DEPTH_LOG.get() {
        return on;
    }
    crate::live::FRAMEGEN_DEPTH_LOG.get()
}

/// The perspective-correct place at time t
/// ([`crate::live::FRAMEGEN_PERSPECTIVE`]; tests set their own).
fn perspective_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_PERSPECTIVE.get() {
        return on;
    }
    crate::live::FRAMEGEN_PERSPECTIVE.get()
}

/// The three frames: the frame before the last one kept, and the witness
/// where the last frame and this one disagree ([`crate::live::FRAMEGEN_THREE`];
/// tests set their own).
fn three_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_THREE.get() {
        return on;
    }
    crate::live::FRAMEGEN_THREE.get()
}

/// Camera cuts the game does not flag ([`crate::live::FRAMEGEN_CUT_DETECT`];
/// tests set their own).
fn cut_detect_on_here() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_CUT_DETECT.get() {
        return on;
    }
    crate::live::FRAMEGEN_CUT_DETECT.get()
}

#[cfg(test)]
thread_local! {
    static TEST_CUT_DETECT: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_THREE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_PERSPECTIVE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_DEPTH_LOG: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_BACKFILL: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_WIDE_SEARCH: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_SPEED_STRICT: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_PATH: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_STENCIL: std::cell::Cell<Option<u8>> = const { std::cell::Cell::new(None) };
    static TEST_REACTIVE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_GAME_MOTION: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_VECTORS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_DEPTH: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_SAME_MOTION: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_EDGE_LIGHT: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_PICTURE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_EDGE_MOTION: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_SHOOT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::Interface;

    #[test]
    fn the_levels_halve_from_1600_by_the_picture_shape() {
        let l = level_sizes([3840, 2160]);
        assert_eq!(l[0], [1600, 900]);
        assert_eq!(l[1], [800, 450]);
        assert_eq!(l[5], [50, 29]);
        // A narrow picture keeps its width.
        assert_eq!(level_sizes([640, 360])[0], [640, 360]);
        assert_eq!(choice_size([3840, 2160]), [2560, 1440]);
        assert_eq!(choice_size([1920, 1080]), [1920, 1080]);
        assert_eq!(time_of(0, 1), 0.5);
        assert_eq!(time_of(1, 3), 0.5);
    }

    /// The passes compile with the system's compiler and the host takes them.
    #[test]
    fn the_passes_build() {
        let Some(host) = crate::host::host() else {
            return;
        };
        let (_, made) = compile(&host.device).expect("the passes");
        assert_eq!(made.len(), ENTRIES.len());
    }

    /// On the host GPU: a bright square on grey moves 64 pixels right between
    /// two frames; the in-between frame shows it halfway, and the frame
    /// after a reset is the frame itself.
    #[test]
    fn the_in_between_frame_shows_a_moving_square_halfway() {
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
        let Some(host) = crate::host::host() else {
            return;
        };
        // (The search: the new method, on by default, needs a stash.)
        TEST_VECTORS.set(Some(false));
        let device = &host.device;
        let (w, h) = (512u32, 288u32);
        let square = |x0: u32| -> Vec<u8> {
            let mut px = vec![0u8; (w * h * 4) as usize];
            for y in 0..h {
                for x in 0..w {
                    let inside = (x0..x0 + 48).contains(&x) && (120..168).contains(&y);
                    let v = if inside { 230 } else { 60 };
                    // A faint texture: the background's stays, the square's
                    // moves with it.
                    let tx = if inside { x - x0 } else { x };
                    let n = ((tx * 7 + y * 13) % 17) as u8;
                    let at = ((y * w + x) * 4) as usize;
                    px[at..at + 4].copy_from_slice(&[v + n, v + n, v + n, 255]);
                }
            }
            px
        };
        let mut interp = Interp::new(device).expect("the interpolator");
        // SAFETY: plain creations; the list is waited for before reading.
        unsafe {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).expect("a queue");
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
            list.Close().expect("closed");
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            let event = CreateEventW(None, false, false, None).expect("an event");
            let mut done = 0u64;
            let mut submit = |list: &ID3D12GraphicsCommandList| {
                list.Close().expect("closed");
                queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().expect("a list"))]);
                done += 1;
                queue.Signal(&fence, done).expect("a signal");
                fence.SetEventOnCompletion(done, event).expect("an event");
                WaitForSingleObject(event, INFINITE);
            };
            let tex = |uav: bool| -> ID3D12Resource {
                let mut made: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                            Width: u64::from(w),
                            Height: h,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
                            ..Default::default()
                        },
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        None,
                        &mut made,
                    )
                    .expect("a texture");
                made.expect("a texture")
            };
            let buffer = |kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES| -> ID3D12Resource {
                let mut made: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                            Width: u64::from(w * h * 4),
                            Height: 1,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                            ..Default::default()
                        },
                        state,
                        None,
                        &mut made,
                    )
                    .expect("a buffer");
                made.expect("a buffer")
            };
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R8G8B8A8_UNORM, Width: w, Height: h, Depth: 1, RowPitch: w * 4 },
            };
            let at = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let placed = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
            };
            let output = tex(true);
            let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            // Two frames: the square at x 200, then at x 264; an in-between
            // frame for each (the first has no last frame: the frame itself).
            let mut shown = Vec::new();
            for (k, x0) in [200u32, 264].into_iter().enumerate() {
                let frame = tex(false);
                let upload = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
                let mut data = std::ptr::null_mut();
                upload.Map(0, None, Some(&mut data)).expect("mapped");
                let px = square(x0);
                std::ptr::copy_nonoverlapping(px.as_ptr(), data.cast::<u8>(), px.len());
                upload.Unmap(0, None);
                allocator.Reset().expect("reset");
                list.Reset(&allocator, None).expect("reset");
                list.CopyTextureRegion(&at(&frame), 0, 0, 0, &placed(&upload), None);
                list.ResourceBarrier(&[crate::host::transition(&frame, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
                let out_state = if k == 0 { D3D12_RESOURCE_STATE_COPY_DEST } else { D3D12_RESOURCE_STATE_COPY_SOURCE };
                let request = Request {
                    list: &list,
                    frame: &frame,
                    frame_state: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                    outputs: vec![(&output, out_state)],
                    reset: k == 0,
                    game: None,
                    rect: None,
                    hudless: None,
                };
                assert!(interp.record(&request), "recorded");
                if out_state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                    list.ResourceBarrier(&[crate::host::transition(&output, out_state, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                }
                list.CopyTextureRegion(&placed(&back), 0, 0, 0, &at(&output), None);
                submit(&list);
                let mut data = std::ptr::null_mut();
                back.Map(0, None, Some(&mut data)).expect("mapped");
                let got = std::slice::from_raw_parts(data.cast::<u8>(), (w * h * 4) as usize).to_vec();
                back.Unmap(0, None);
                shown.push(got);
            }
            // The longest run of bright columns on row 144 (above 150): the
            // square (an occlusion edge may leave a thin ghost beside it).
            let longest = |px: &[u8]| -> (u32, u32) {
                let (mut best, mut start) = ((0u32, 0u32), None);
                for x in 0..=w {
                    let bright = x < w && px[((144 * w + x) * 4) as usize] > 150;
                    match (bright, start) {
                        (true, None) => start = Some(x),
                        (false, Some(s)) => {
                            if x - s > best.1 - best.0 {
                                best = (s, x);
                            }
                            start = None;
                        }
                        _ => {}
                    }
                }
                best
            };
            assert_eq!(longest(&shown[0]), (200, 248), "after a reset: the frame itself");
            let (lo, hi) = longest(&shown[1]);
            eprintln!("in-between square from x {lo} to {} (halfway: 232 to 279)", hi - 1);
            let centre = (lo + hi) as f32 / 2.0;
            assert!((40..=56).contains(&(hi - lo)) && (252.0..=260.0).contains(&centre), "the square at {lo}..{hi}, not halfway");
        }
    }

    /// What [`with_stash`] gives back: each frame's in-between frame (none
    /// where it was left to FSR), the counters after it (by the game's
    /// motion, by the new method, left to FSR), and with a shot asked for at
    /// the second frame the files it saved and its about.txt.
    type Shown = (Vec<Option<Vec<u8>>>, Vec<[u64; 3]>, Vec<String>, String);

    /// On the host GPU: a square moves 64 pixels right (x 200, then 264, then
    /// 264 again), with the game's motion vectors (where each pixel of the
    /// second frame was: 64 to the left on the square, in shares of the
    /// picture with the render size as their scale, as games often give them)
    /// and depth (the square nearer, larger near) stashed as at a prepare
    /// pass for the first two frames (passes 6 and 7: none, then the move);
    /// the third asks for pass 8, which has none. With `vectors`, the new
    /// method (with `depth`, its depth checks); with `hud`, a red box over
    /// the square's path (x 240 to 260, y 130 to 140) drawn into each frame
    /// and not into its HUD-less picture; with `shoot`, a shot of the second
    /// frame (the `[` key), saved to a folder of the system's temporary ones.
    fn with_stash(setup: Setup) -> Option<Shown> {
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
        let Setup {
            vectors,
            depth,
            same_motion,
            light,
            hud,
            shoot,
            flat,
            vignette,
            picture: pictures,
            edge_motion,
            shadow,
            accel,
            car,
            road_shadow,
            path,
            slow_start,
            wheel,
            stencil,
            reactive,
            speed_strict,
            backfill,
            wide_search,
            fast,
            depth_log,
            perspective,
            cut_detect,
        } = setup;
        let host = crate::host::host()?;
        TEST_GAME_MOTION.set(Some(true));
        TEST_VECTORS.set(Some(vectors));
        TEST_DEPTH.set(Some(depth));
        TEST_SAME_MOTION.set(Some(same_motion));
        TEST_EDGE_LIGHT.set(Some(light));
        TEST_PICTURE.set(Some(pictures));
        TEST_EDGE_MOTION.set(Some(edge_motion));
        TEST_PATH.set(Some(path));
        TEST_STENCIL.set(Some(stencil));
        TEST_REACTIVE.set(Some(reactive));
        TEST_SPEED_STRICT.set(Some(speed_strict));
        TEST_BACKFILL.set(Some(backfill));
        TEST_WIDE_SEARCH.set(Some(wide_search));
        TEST_DEPTH_LOG.set(Some(depth_log));
        TEST_PERSPECTIVE.set(Some(perspective));
        TEST_CUT_DETECT.set(Some(cut_detect));
        // (How far the square moves a frame, and its first place.)
        let (step, start) = (if fast { 96u32 } else { 64 }, 200u32);
        let device = &host.device;
        let (w, h) = (512u32, 288u32);
        let inside = |x: u32, y: u32, x0: u32| (x0..x0 + 48).contains(&x) && (120..168).contains(&y);
        // (With `car`, in the scene moving down: a bright box just above the
        // bottom band that moves down only a pixel a frame, nearer.)
        let on_car = |x: u32, y: u32, x0: u32| {
            let top = 220 + (x0 - 200) / 64;
            car && accel && (200..312).contains(&x) && (top..top + 44).contains(&y)
        };
        // (The vignette scene: a pattern darkened toward the top and bottom,
        // fixed to the screen.)
        let edge = |y: u32| edge_of(y, h);
        let shade = |x: u32, y: u32| shade_of(x, y);
        let picture = |x0: u32, with_hud: bool| -> Vec<u8> {
            let mut px = vec![0u8; (w * h * 4) as usize];
            if road_shadow {
                // (A plain road with a shadow fixed to the screen.)
                for y in 0..h {
                    for x in 0..w {
                        let v = if (200..312).contains(&x) && (100..140).contains(&y) { 40 } else { 150 };
                        let at = ((y * w + x) * 4) as usize;
                        px[at..at + 4].copy_from_slice(&[v, v, v, 255]);
                    }
                }
                return px;
            }
            if vignette || accel {
                // (The scene moves down 32 pixels a frame: x0 200, 264 are
                // its first and second places.)
                let down = (x0 - 200) / 2;
                for y in 0..h {
                    for x in 0..w {
                        let dark = if accel { 1.0 } else { edge(y) };
                        let v = if on_car(x, y, x0) { 250 } else { (shade(x, y + h - down) * dark).round() as u8 };
                        let at = ((y * w + x) * 4) as usize;
                        px[at..at + 4].copy_from_slice(&[v, v, v, 255]);
                    }
                }
                return px;
            }
            for y in 0..h {
                for x in 0..w {
                    let i = inside(x, y, x0);
                    let v = if i && wheel { 100 } else if i { 230 } else { 60 };
                    let tx = if i { x - x0 } else { x };
                    // (With `wheel`, the square's pattern turns between
                    // frames: its motion is the square's, not the pattern's.)
                    let n = if i && wheel { (((tx * 11 + y * 5 + x0 * 3) % 17) * 8) as u8 } else { ((tx * 7 + y * 13) % 17) as u8 };
                    let at = ((y * w + x) * 4) as usize;
                    let red = with_hud && (240..260).contains(&x) && (130..140).contains(&y);
                    let dark = shadow && (x0..x0 + 48).contains(&x) && (168..184).contains(&y);
                    px[at..at + 4].copy_from_slice(&if red {
                        [255, 0, 0, 255]
                    } else if dark {
                        [15, 15, 15, 255]
                    } else {
                        [v + n, v + n, v + n, 255]
                    });
                }
            }
            px
        };
        let floats = |f: &dyn Fn(u32, u32) -> Vec<f32>| -> Vec<u8> {
            let mut out = Vec::new();
            for y in 0..h {
                for x in 0..w {
                    for v in f(x, y) {
                        out.extend(v.to_le_bytes());
                    }
                }
            }
            out
        };
        // (The square moves 64 pixels a frame: from 136 to 200 to 264.)
        let motion = |x0: u32| {
            floats(&|x, y| {
                if vignette || road_shadow {
                    vec![0.0, -32.0 / h as f32]
                } else if on_car(x, y, x0) {
                    vec![0.0, -1.0 / h as f32]
                } else if accel {
                    let first = if slow_start { 24.0 } else { 16.0 };
                    vec![0.0, -(if x0 == 200 { first } else { 32.0 }) / h as f32]
                } else if inside(x, y, x0) {
                    vec![-(step as f32) / w as f32, 0.0]
                } else {
                    vec![0.0, 0.0]
                }
            })
        };
        let near = if flat { 0.105 } else { 0.9 };
        // (The road with a shadow: a quarter nearer each frame, as the road
        // just ahead while driving forward.)
        let depth = |x0: u32| {
            floats(&|x, y| {
                vec![if road_shadow {
                    0.1 * 1.25f32.powi(((x0 - 136) / 64) as i32)
                } else if (inside(x, y, x0) && !vignette && !accel) || on_car(x, y, x0) {
                    near
                } else {
                    0.1
                }]
            })
        };
        let mut interp = Interp::new(device).expect("the interpolator");
        let mut shown = Vec::new();
        let mut counts = Vec::new();
        let (mut saved, mut about) = (Vec::new(), String::new());
        // SAFETY: plain creations; the list is waited for before reading.
        unsafe {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).expect("a queue");
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
            list.Close().expect("closed");
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            let event = CreateEventW(None, false, false, None).expect("an event");
            let mut done = 0u64;
            let mut submit = |list: &ID3D12GraphicsCommandList| {
                list.Close().expect("closed");
                queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().expect("a list"))]);
                done += 1;
                queue.Signal(&fence, done).expect("a signal");
                fence.SetEventOnCompletion(done, event).expect("an event");
                WaitForSingleObject(event, INFINITE);
            };
            let tex = |format: DXGI_FORMAT, uav: bool| -> ID3D12Resource {
                let mut made: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                            Width: u64::from(w),
                            Height: h,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            Format: format,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
                            ..Default::default()
                        },
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        None,
                        &mut made,
                    )
                    .expect("a texture");
                made.expect("a texture")
            };
            let buffer = |kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES, bytes: u64| -> ID3D12Resource {
                let mut made: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                            Width: bytes,
                            Height: 1,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                            ..Default::default()
                        },
                        state,
                        None,
                        &mut made,
                    )
                    .expect("a buffer");
                made.expect("a buffer")
            };
            let at = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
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
            // A texture of `format` filled with `bytes`, left readable by
            // compute (the uploads are kept until the list has run).
            let mut uploads = Vec::new();
            let mut filled = |list: &ID3D12GraphicsCommandList, format: DXGI_FORMAT, texel: u32, bytes: &[u8]| -> ID3D12Resource {
                let t = tex(format, false);
                let up = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, bytes.len() as u64);
                let mut data = std::ptr::null_mut();
                up.Map(0, None, Some(&mut data)).expect("mapped");
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len());
                up.Unmap(0, None);
                list.CopyTextureRegion(&at(&t), 0, 0, 0, &placed(&up, format, texel), None);
                list.ResourceBarrier(&[crate::host::transition(&t, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
                uploads.push(up);
                t
            };
            let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
            let output = tex(DXGI_FORMAT_R8G8B8A8_UNORM, true);
            let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, u64::from(w * h * 4));
            // (The game's textures live until the lists that read them ran.)
            let mut held = Vec::new();
            let mut out_state = D3D12_RESOURCE_STATE_COPY_DEST;
            for (k, x0) in [start, start + step, start + step].into_iter().enumerate() {
                allocator.Reset().expect("reset");
                list.Reset(&allocator, None).expect("reset");
                let frame = filled(&list, DXGI_FORMAT_R8G8B8A8_UNORM, 4, &picture(x0, hud));
                let hudless = hud.then(|| filled(&list, DXGI_FORMAT_R8G8B8A8_UNORM, 4, &picture(x0, false)));
                if k < 2 {
                    let mv = filled(&list, DXGI_FORMAT_R32G32_FLOAT, 8, &motion(x0));
                    // (With `stencil`, depth with a stencil plane: the square's
                    // bit 0x10, the rest 0x01.)
                    let dp = if stencil == 0 {
                        filled(&list, DXGI_FORMAT_R32_FLOAT, 4, &depth(x0))
                    } else {
                        let mut made: Option<ID3D12Resource> = None;
                        device
                            .CreateCommittedResource(
                                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                                D3D12_HEAP_FLAG_NONE,
                                &D3D12_RESOURCE_DESC {
                                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                                    Width: u64::from(w),
                                    Height: h,
                                    DepthOrArraySize: 1,
                                    MipLevels: 1,
                                    Format: DXGI_FORMAT_R32G8X24_TYPELESS,
                                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                                    Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                                    ..Default::default()
                                },
                                D3D12_RESOURCE_STATE_COPY_DEST,
                                None,
                                &mut made,
                            )
                            .expect("a depth-stencil texture");
                        let t = made.expect("a depth-stencil texture");
                        let bits: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| if inside(x, y, x0) { 0x10 } else { 0x01 }).collect();
                        for (plane, format, texel, bytes) in [(0u32, DXGI_FORMAT_R32_TYPELESS, 4u32, depth(x0)), (1, DXGI_FORMAT_R8_TYPELESS, 1, bits)] {
                            let up = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, bytes.len() as u64);
                            let mut data = std::ptr::null_mut();
                            up.Map(0, None, Some(&mut data)).expect("mapped");
                            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len());
                            up.Unmap(0, None);
                            let dst = D3D12_TEXTURE_COPY_LOCATION {
                                pResource: std::mem::transmute_copy(&t),
                                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: plane },
                            };
                            list.CopyTextureRegion(&dst, 0, 0, 0, &placed(&up, format, texel), None);
                            held.push(up);
                        }
                        list.ResourceBarrier(&[crate::host::transition(&t, D3D12_RESOURCE_STATE_COPY_DEST, read)]);
                        t
                    };
                    // (With `reactive`, the square fully reactive.)
                    let rm = reactive.then(|| {
                        let bytes: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| if inside(x, y, x0) { 255 } else { 0 }).collect();
                        filled(&list, DXGI_FORMAT_R8_UNORM, 1, &bytes)
                    });
                    held.push(mv.clone());
                    held.push(dp.clone());
                    held.extend(rm.clone());
                    assert!(
                        interp.stash(&GameMotion {
                            list: &list,
                            frame: 6 + k as u64,
                            motion: (&mv, read),
                            depth: (&dp, read),
                            render: [w, h],
                            grid: [w, h],
                            scale: [w as f32, h as f32],
                            inverted: true,
                            reactive: rm.as_ref().map(|r| (r, read)),
                            transparency: None,
                        }),
                        "stashed"
                    );
                }
                let request = Request {
                    list: &list,
                    frame: &frame,
                    frame_state: read,
                    outputs: vec![(&output, out_state)],
                    reset: k == 0,
                    game: Some(6 + k as u64),
                    rect: Some([0, 0, w, h]),
                    hudless: hudless.as_ref().map(|t| (t, read)),
                };
                TEST_SHOOT.set(shoot && k == 1);
                let recorded = interp.record(&request);
                if recorded {
                    if out_state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                        list.ResourceBarrier(&[crate::host::transition(&output, out_state, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                        out_state = D3D12_RESOURCE_STATE_COPY_SOURCE;
                    }
                    list.CopyTextureRegion(&placed(&back, DXGI_FORMAT_R8G8B8A8_UNORM, 4), 0, 0, 0, &at(&output), None);
                }
                held.push(frame);
                held.extend(hudless);
                submit(&list);
                if recorded {
                    let mut data = std::ptr::null_mut();
                    back.Map(0, None, Some(&mut data)).expect("mapped");
                    shown.push(Some(std::slice::from_raw_parts(data.cast::<u8>(), (w * h * 4) as usize).to_vec()));
                    back.Unmap(0, None);
                } else {
                    shown.push(None);
                }
                counts.push([interp.by_game, interp.by_vectors, interp.to_fsr]);
                if shoot && k == 1 {
                    let mut shot = interp.shots.pop().expect("a shot taken");
                    shot.folder = std::env::temp_dir().join(format!("mudskipper-shot-test-{}", std::process::id()));
                    let folder = shot.folder.clone();
                    save_shot(shot).join().expect("saved");
                    saved = std::fs::read_dir(&folder)
                        .expect("the shot's folder")
                        .filter_map(|e| e.ok()?.file_name().into_string().ok())
                        .collect();
                    saved.sort();
                    about = std::fs::read_to_string(folder.join("about.txt")).unwrap_or_default();
                    let _ = std::fs::remove_dir_all(&folder);
                }
            }
        }
        TEST_GAME_MOTION.set(None);
        TEST_VECTORS.set(None);
        TEST_DEPTH.set(None);
        TEST_SAME_MOTION.set(None);
        TEST_EDGE_LIGHT.set(None);
        TEST_PICTURE.set(None);
        TEST_EDGE_MOTION.set(None);
        TEST_PATH.set(None);
        TEST_STENCIL.set(None);
        TEST_REACTIVE.set(None);
        TEST_SPEED_STRICT.set(None);
        TEST_BACKFILL.set(None);
        TEST_WIDE_SEARCH.set(None);
        TEST_DEPTH_LOG.set(None);
        TEST_PERSPECTIVE.set(None);
        TEST_CUT_DETECT.set(None);
        TEST_SHOOT.set(false);
        Some((shown, counts, saved, about))
    }

    /// The vignette scene's darkening at row `y` of `h`: none in the middle,
    /// to 0.7 at the top and bottom rows.
    fn edge_of(y: u32, h: u32) -> f32 {
        let d = 2.0 * (y as f32 + 0.5) / h as f32 - 1.0;
        1.0 - 0.3 * d.powi(4)
    }

    /// The vignette scene's pattern (before its darkening): fine stripes over
    /// a 16-pixel checker, 90 to 204.
    fn shade_of(x: u32, y: u32) -> f32 {
        let fine = ((x * 7 + y * 13) % 17) as f32 * 4.0;
        let checker = if (x / 16 + y / 16).is_multiple_of(2) { 50.0 } else { 0.0 };
        90.0 + fine + checker
    }

    /// How [`with_stash`] runs: the new method, its depth checks and their
    /// motion checks on; a HUD; a shot of the second frame; the square about
    /// as near as the background, 5 % nearer (as a car the camera follows and
    /// the road just behind it).
    #[derive(Clone, Copy, Default)]
    struct Setup {
        vectors: bool,
        depth: bool,
        same_motion: bool,
        light: bool,
        hud: bool,
        shoot: bool,
        flat: bool,
        vignette: bool,
        picture: bool,
        edge_motion: bool,
        /// A shadow (dark, flat) just under the square that moves with it,
        /// where the game's motion is the background's, none.
        shadow: bool,
        /// The vignette scene without its darkening, moving down 16 pixels
        /// into the first frame and 32 into the second (speeding up).
        accel: bool,
        /// With `accel`: a car the camera follows, a bright box just above
        /// the bottom band that hardly moves (a pixel down a frame).
        car: bool,
        /// A plain road moving down 32 pixels a frame and a quarter nearer
        /// each frame (the depth checks take this frame alone), under a
        /// shadow fixed to the screen (as the car's the camera follows).
        road_shadow: bool,
        /// The motion path ([`path_on_here`]).
        path: bool,
        /// With `accel`: 24 pixels down into the first frame, not 16 (a
        /// speeding up the motion checks still take as the same surface).
        slow_start: bool,
        /// The square's pattern turns between frames (a wheel's spokes under
        /// the car's motion).
        wheel: bool,
        /// Depth with a stencil plane (the square's bit 0x10, the rest
        /// 0x01), and these bits a class ([`stencil_mask_here`]; 0 none).
        stencil: u8,
        /// The square fully reactive in the reactive mask, and the levels on
        /// ([`reactive_on_here`]).
        reactive: bool,
        /// The stricter blending with speed ([`speed_strict_on_here`]).
        speed_strict: bool,
        /// The fill by the background's motion ([`backfill_on_here`]).
        backfill: bool,
        /// The wider search ([`wide_search_on_here`]).
        wide_search: bool,
        /// The square moves 96 pixels a frame (x 200, then 296), not 64.
        fast: bool,
        /// The stash's depth as log2 of nearness ([`depth_log_on_here`]).
        depth_log: bool,
        /// The perspective-correct place ([`perspective_on_here`]).
        perspective: bool,
        /// Camera cuts the game does not flag ([`cut_detect_on_here`]).
        cut_detect: bool,
    }

    /// The new method with every check and correction, a HUD, no shot.
    const CHECKED: Setup =
        Setup {
            vectors: true,
            depth: true,
            same_motion: true,
            light: true,
            hud: true,
            shoot: false,
            flat: false,
            vignette: false,
            picture: true,
            edge_motion: true,
            shadow: false,
            accel: false,
            car: false,
            road_shadow: false,
            path: false,
            slow_start: false,
            wheel: false,
            stencil: 0,
            reactive: false,
            speed_strict: false,
            backfill: false,
            wide_search: false,
            fast: false,
            depth_log: false,
            perspective: false,
            cut_detect: false,
        };

    /// The longest run of bright grey columns on row `y` of a 512-wide
    /// picture (above 150, not red): (first, one past the last).
    fn longest(px: &[u8], y: u32) -> (u32, u32) {
        let w = 512u32;
        let (mut best, mut start) = ((0u32, 0u32), None);
        for x in 0..=w {
            let at = ((y * w + x) * 4) as usize;
            let bright = x < w && px[at] > 150 && px[at + 1] > 150;
            match (bright, start) {
                (true, None) => start = Some(x),
                (false, Some(s)) => {
                    if x - s > best.1 - best.0 {
                        best = (s, x);
                    }
                    start = None;
                }
                _ => {}
            }
        }
        best
    }

    /// With the game's motion (the Playstation Window's use of it): the
    /// square halfway from the stash; a frame without a stash is searched
    /// (the same pictures: the square where it is).
    #[test]
    fn the_games_motion_puts_the_square_halfway() {
        let Some((shown, counts, ..)) = with_stash(Setup::default()) else {
            return;
        };
        let by_game: Vec<u64> = counts.iter().map(|c| c[0]).collect();
        assert_eq!(by_game, [0, 1, 1], "made from the game's motion only with its stash and a last frame");
        let (lo, hi) = longest(shown[1].as_ref().expect("recorded"), 144);
        eprintln!("from the game's motion: the square from x {lo} to {} (halfway: 232 to 279)", hi - 1);
        let centre = (lo + hi) as f32 / 2.0;
        assert!((44..=52).contains(&(hi - lo)) && (254.0..=258.0).contains(&centre), "the square at {lo}..{hi}, not halfway");
        // Standing still (no stash): where it is.
        let (lo, hi) = longest(shown[2].as_ref().expect("recorded"), 144);
        assert!((262..=266).contains(&lo) && (310..=314).contains(&hi), "still: {lo}..{hi}");
    }

    /// The new method: after a reset the frame itself; then the square
    /// halfway, the HUD's red box where it is (none of it moved with the
    /// scene, none kept in the last frame); a frame without the game's motion
    /// is left to FSR.
    #[test]
    fn the_new_method_puts_the_square_halfway_and_keeps_the_hud_still() {
        let Some((shown, counts, ..)) = with_stash(CHECKED) else {
            return;
        };
        assert_eq!(counts, [[0, 0, 0], [0, 1, 0], [0, 1, 1]], "by the game's motion, by the new method, left to FSR");
        assert!(shown[2].is_none(), "no stash: left to FSR");
        let first = shown[0].as_ref().expect("recorded");
        assert_eq!(longest(first, 144), (200, 248), "after a reset: the frame itself");
        let px = shown[1].as_ref().expect("recorded");
        let (lo, hi) = longest(px, 144);
        eprintln!("the new method: the square from x {lo} to {} (halfway: 232 to 279)", hi - 1);
        let centre = (lo + hi) as f32 / 2.0;
        assert!((44..=52).contains(&(hi - lo)) && (254.0..=258.0).contains(&centre), "the square at {lo}..{hi}, not halfway");
        let red = |x: u32, y: u32| {
            let at = ((y * 512 + x) * 4) as usize;
            px[at] > 200 && px[at + 1] < 60 && px[at + 2] < 60
        };
        let reddish = |x: u32, y: u32| {
            let at = ((y * 512 + x) * 4) as usize;
            i32::from(px[at]) - i32::from(px[at + 1]) > 40
        };
        for y in 130..140 {
            for x in 240..260 {
                assert!(red(x, y), "the HUD at ({x}, {y}) is not this frame's");
            }
        }
        for y in 100..180 {
            for x in 0..512 {
                let hud = (240..260).contains(&x) && (130..140).contains(&y);
                assert!(hud || !reddish(x, y), "the HUD moved with the scene to ({x}, {y})");
            }
        }
    }

    /// The new method's depth checks: without them, the square's last place
    /// shows through behind it (both frames blended where the last one still
    /// had the square); with them, nothing of it behind or ahead, and the
    /// square still halfway.
    #[test]
    fn the_depth_checks_leave_no_ghost_behind_or_ahead() {
        let plain = Setup { vectors: true, ..Setup::default() };
        let (Some((plain, ..)), Some((checked, ..))) = (with_stash(plain), with_stash(Setup { depth: true, ..plain })) else {
            return;
        };
        let row = |px: &[u8], xs: std::ops::RangeInclusive<u32>| xs.map(|x| px[((144 * 512 + x) * 4) as usize]).max().unwrap_or(0);
        let plain = plain[1].as_ref().expect("recorded");
        let checked = checked[1].as_ref().expect("recorded");
        let ghost = row(plain, 204..=228);
        eprintln!("behind the square: {ghost} blended, {} checked; ahead: {} checked", row(checked, 196..=228), row(checked, 283..=316));
        assert!(ghost > 110, "without the checks the last frame's square shows behind ({ghost})");
        assert!(row(checked, 196..=228) < 110, "a ghost behind the square");
        assert!(row(checked, 283..=316) < 110, "a ghost ahead of the square");
        let (lo, hi) = longest(checked, 144);
        let centre = (lo + hi) as f32 / 2.0;
        assert!((44..=52).contains(&(hi - lo)) && (254.0..=258.0).contains(&centre), "the square at {lo}..{hi}, not halfway");
    }

    /// The edge light correction: a scene moving down 32 pixels a frame
    /// under a darkening fixed to the screen (to 0.7 at the top and bottom
    /// rows). At the bottom the in-between frame is made of the last frame
    /// alone (this one has moved it off the picture), at the top of this one
    /// alone; moved as they are, those bands are brighter than the frame
    /// should be there (the pattern 16 pixels on, under the darkening of
    /// each row); corrected, each row as bright as it should be.
    #[test]
    fn the_edge_light_correction_keeps_the_edges_as_bright_as_the_real_frames() {
        let plain = Setup { vectors: true, depth: true, same_motion: true, vignette: true, ..Setup::default() };
        let (Some((moved, ..)), Some((corrected, ..))) = (with_stash(plain), with_stash(Setup { light: true, ..plain })) else {
            return;
        };
        let (w, h) = (512u32, 288u32);
        let moved = moved[1].as_ref().expect("recorded");
        let corrected = corrected[1].as_ref().expect("recorded");
        // The row's mean against what it should be: the pattern halfway
        // (16 pixels on), under this row's darkening.
        let off = |px: &[u8], y: u32| {
            let (mut got, mut want) = (0.0f32, 0.0f32);
            for x in 0..w {
                got += f32::from(px[((y * w + x) * 4) as usize]);
                want += (shade_of(x, y + h - 16) * edge_of(y, h)).round();
            }
            (got - want) / w as f32
        };
        let worst = |px: &[u8], ys: &mut dyn Iterator<Item = u32>| ys.map(|y| off(px, y).abs()).fold(0.0f32, f32::max);
        let (moved_bottom, moved_top) = (worst(moved, &mut (276..288)), worst(moved, &mut (0..12)));
        let (fixed_bottom, fixed_top) = (worst(corrected, &mut (276..288)), worst(corrected, &mut (0..12)));
        let (moved_middle, fixed_middle) = (worst(moved, &mut (100..188)), worst(corrected, &mut (100..188)));
        eprintln!(
            "rows' brightness off by at most: bottom {moved_bottom:.1} moved, {fixed_bottom:.1} corrected; top {moved_top:.1}, {fixed_top:.1}; middle {moved_middle:.1}, {fixed_middle:.1}"
        );
        assert!(moved_bottom > 10.0, "moved as they are, the bottom band should be off ({moved_bottom})");
        assert!(fixed_bottom < moved_bottom / 3.0, "the bottom band still off ({fixed_bottom} against {moved_bottom})");
        assert!(fixed_top < moved_top.max(3.0), "the top band no better ({fixed_top} against {moved_top})");
        assert!(fixed_middle < 2.5, "the middle changed ({fixed_middle})");
    }

    /// The motion checks: the square about as near as the background (a car
    /// the camera follows, the road just behind it), so depth alone can't tell
    /// the last frame's square from the background it left: with depth
    /// checks only, its last place shows through behind it; with the motion
    /// checks (the last frame's square moved, the background didn't), nothing
    /// of it, and the square still halfway.
    #[test]
    fn the_motion_checks_leave_no_ghost_where_depths_match() {
        let depth_only = Setup { vectors: true, depth: true, flat: true, ..Setup::default() };
        let (Some((plain, ..)), Some((checked, ..))) = (with_stash(depth_only), with_stash(Setup { same_motion: true, ..depth_only })) else {
            return;
        };
        let row = |px: &[u8], xs: std::ops::RangeInclusive<u32>| xs.map(|x| px[((144 * 512 + x) * 4) as usize]).max().unwrap_or(0);
        let plain = plain[1].as_ref().expect("recorded");
        let checked = checked[1].as_ref().expect("recorded");
        let ghost = row(plain, 204..=228);
        eprintln!("behind the square: {ghost} with depth checks only, {} with motion checks; ahead: {}", row(checked, 196..=228), row(checked, 283..=316));
        assert!(ghost > 110, "with depth checks only, the last frame's square shows behind ({ghost})");
        assert!(row(checked, 196..=228) < 110, "a ghost behind the square");
        assert!(row(checked, 283..=316) < 110, "a ghost ahead of the square");
        let (lo, hi) = longest(checked, 144);
        let centre = (lo + hi) as f32 / 2.0;
        assert!((44..=52).contains(&(hi - lo)) && (254.0..=258.0).contains(&centre), "the square at {lo}..{hi}, not halfway");
    }

    /// A shadow that moves with its car over a road that does not, where the
    /// game's motion is the road's (none): blended along it, two half-dark
    /// shadows (the flicker); with the picture checks, none half dark.
    #[test]
    fn the_picture_checks_leave_no_half_dark_shadow() {
        let base = Setup { vectors: true, depth: true, same_motion: true, shadow: true, ..Setup::default() };
        let (Some((plain, ..)), Some((checked, ..))) = (with_stash(base), with_stash(Setup { picture: true, ..base })) else {
            return;
        };
        let plain = plain[1].as_ref().expect("recorded");
        let checked = checked[1].as_ref().expect("recorded");
        let count = |px: &[u8], y: u32, lo: u8, hi: u8| (190..330u32).filter(|&x| (lo..=hi).contains(&px[((y * 512 + x) * 4) as usize])).count();
        for y in [170u32, 176, 182] {
            let (half, kept, dark) = (count(plain, y, 28, 50), count(checked, y, 28, 50), count(checked, y, 0, 27));
            eprintln!("row {y}: half-dark {half} blended along the game's motion, {kept} with the picture checks ({dark} dark)");
            assert!(half > 60, "row {y}: blended along the game's motion, two half-dark shadows ({half})");
            assert!(kept <= 8, "row {y}: half-dark pixels with the picture checks ({kept})");
            // (Not all 48: where both frames show the road along the road's
            // motion, as between the shadow's two places when it moved
            // further than its width, nothing tells it apart.)
            assert!(dark >= 24, "row {y}: the shadow kept ({dark})");
        }
        // The square itself still halfway.
        let (lo, hi) = longest(checked, 144);
        let centre = (lo + hi) as f32 / 2.0;
        assert!((40..=56).contains(&(hi - lo)) && (252.0..=260.0).contains(&centre), "the square at {lo}..{hi}, not halfway");
    }

    /// The scene speeds up as it leaves the bottom (16 pixels into the last
    /// frame, 32 into this one): in the band where this frame's surface has
    /// left the picture, the last frame moved on by its own motion lands 8
    /// pixels short of the rest (a seam); by this frame's motion at the edge,
    /// where it belongs.
    #[test]
    fn the_edge_motion_leaves_no_seam_where_the_motion_speeds_up() {
        let base = Setup { vectors: true, depth: true, same_motion: true, accel: true, ..Setup::default() };
        let (Some((plain, ..)), Some((moved, ..))) = (with_stash(base), with_stash(Setup { edge_motion: true, ..base })) else {
            return;
        };
        let (w, h) = (512u32, 288u32);
        // (Halfway: 16 pixels down from the last frame.)
        let error = |px: &[u8], rows: std::ops::Range<u32>| {
            let (mut sum, mut n) = (0.0f64, 0u32);
            for y in rows {
                for x in 8..w - 8 {
                    let want = shade_of(x, y + h - 16).round();
                    sum += (f64::from(px[((y * w + x) * 4) as usize]) - f64::from(want)).abs();
                    n += 1;
                }
            }
            sum / f64::from(n)
        };
        let plain = plain[1].as_ref().expect("recorded");
        let moved = moved[1].as_ref().expect("recorded");
        let (band_plain, band_moved) = (error(plain, h - 14..h - 1), error(moved, h - 14..h - 1));
        let (above_plain, above_moved) = (error(plain, h - 60..h - 20), error(moved, h - 60..h - 20));
        eprintln!("bottom band: {band_plain:.1} levels off by the last frame's motion, {band_moved:.1} by this frame's; above it {above_plain:.1} and {above_moved:.1}");
        assert!(band_plain > 10.0, "the band by the last frame's own motion should land short ({band_plain:.1})");
        assert!(band_moved < 4.0, "the band by this frame's motion at the edge ({band_moved:.1})");
        assert!(above_moved < 4.0 && (above_plain - above_moved).abs() < 0.5, "above the band, unchanged ({above_plain:.1}, {above_moved:.1})");
    }

    /// The scene speeding up from 24 to 32 pixels a frame (the motion checks
    /// still take it as the same surface): with the motion path the
    /// in-between frame shows it on the curve, 15 pixels down, not 16, in the
    /// middle and in the bottom band alike (no seam between them).
    #[test]
    fn the_motion_path_puts_a_speeding_up_scene_on_its_curve() {
        let base = Setup { vectors: true, depth: true, same_motion: true, edge_motion: true, accel: true, slow_start: true, ..Setup::default() };
        let (Some((plain, ..)), Some((curved, ..))) = (with_stash(base), with_stash(Setup { path: true, ..base })) else {
            return;
        };
        let (w, h) = (512u32, 288u32);
        let error = |px: &[u8], rows: std::ops::Range<u32>, down: u32| {
            let (mut sum, mut n) = (0.0f64, 0u32);
            for y in rows {
                for x in 8..w - 8 {
                    let want = shade_of(x, y + h - down).round();
                    sum += (f64::from(px[((y * w + x) * 4) as usize]) - f64::from(want)).abs();
                    n += 1;
                }
            }
            sum / f64::from(n)
        };
        let plain = plain[1].as_ref().expect("recorded");
        let curved = curved[1].as_ref().expect("recorded");
        let (mid, band) = (h - 60..h - 20, h - 14..h - 1);
        eprintln!(
            "straight: middle {:.1} levels off 16 down, band {:.1}; path: middle {:.1} off 15 down, band {:.1} (16 down: {:.1})",
            error(plain, mid.clone(), 16),
            error(plain, band.clone(), 16),
            error(curved, mid.clone(), 15),
            error(curved, band.clone(), 15),
            error(curved, mid.clone(), 16)
        );
        assert!(error(plain, mid.clone(), 16) < 4.0, "without the path, halfway on the straight line");
        assert!(error(curved, mid.clone(), 15) < 4.0, "with the path, on the curve in the middle");
        assert!(error(curved, band, 15) < 4.0, "with the path, on the curve in the bottom band too");
        assert!(error(curved, mid, 16) > 10.0, "the path moved the middle");
    }

    /// At a constant speed the path is the straight line: the in-between
    /// frame is the same to the byte with it on.
    #[test]
    fn the_motion_path_changes_nothing_at_a_constant_speed() {
        let (Some((plain, ..)), Some((curved, ..))) = (with_stash(CHECKED), with_stash(Setup { path: true, ..CHECKED })) else {
            return;
        };
        assert!(plain[1].is_some() && plain[1] == curved[1], "the same in-between frame");
    }

    /// How far the in-between frame's turning square (x 232 to 280 at t 0.5)
    /// is from this frame's square moved 32 on: mean levels.
    fn off_this_frame(px: &[u8]) -> f64 {
        let w = 512u32;
        let (mut sum, mut n) = (0u32, 0u32);
        for y in 124..164 {
            for x in 236..276 {
                let tx = x + 32 - 264;
                let want = 100 + ((tx * 11 + y * 5 + 264 * 3) % 17) * 8;
                sum += u32::from(px[((y * w + x) * 4) as usize]).abs_diff(want);
                n += 1;
            }
        }
        f64::from(sum) / f64::from(n)
    }

    /// A square whose pattern turns between frames under the square's own
    /// motion (a wheel on a car): blended, its spokes show in two places;
    /// with its stencil bit a class, the nearer real frame whole. The road
    /// around it is the same either way.
    #[test]
    fn a_classed_wheel_shows_its_spokes_once() {
        let base = Setup { vectors: true, depth: true, same_motion: true, picture: true, wheel: true, ..Setup::default() };
        let (Some((plain, ..)), Some((classed, ..))) = (with_stash(Setup { stencil: 0, ..base }), with_stash(Setup { stencil: 0x10, ..base })) else {
            return;
        };
        let (plain, classed) = (plain[1].as_ref().expect("recorded"), classed[1].as_ref().expect("recorded"));
        let (a, b) = (off_this_frame(plain), off_this_frame(classed));
        eprintln!("the square off this frame's: {a:.1} levels blended, {b:.1} classed");
        assert!(a > 8.0, "without classes, blended ({a:.1})");
        assert!(b < 3.0 && b < a / 4.0, "with classes, this frame's whole ({b:.1})");
        let w = 512usize;
        assert!(plain[..100 * w * 4] == classed[..100 * w * 4], "the road above the square unchanged");
    }

    /// The same turning square, fully reactive in the game's mask: with the
    /// reactive levels, the nearer real frame whole, not two half-bright
    /// copies.
    #[test]
    fn a_reactive_square_shows_once() {
        let base = Setup { vectors: true, depth: true, same_motion: true, picture: true, wheel: true, ..Setup::default() };
        let (Some((plain, ..)), Some((pulled, ..))) = (with_stash(base), with_stash(Setup { reactive: true, ..base })) else {
            return;
        };
        let (plain, pulled) = (plain[1].as_ref().expect("recorded"), pulled[1].as_ref().expect("recorded"));
        let (a, b) = (off_this_frame(plain), off_this_frame(pulled));
        eprintln!("the square off this frame's: {a:.1} levels without the levels, {b:.1} with");
        assert!(a > 8.0, "without the levels, blended ({a:.1})");
        assert!(b < 3.0 && b < a / 4.0, "with the levels, this frame's whole ({b:.1})");
    }

    /// The same turning square, unclassed, at 64 pixels a frame of a 512-wide
    /// picture (480 of a 4K one, past the speed rule's 96): blended by
    /// the plain bar (its pictures differ less than it), two copies of its
    /// pattern; with the stricter bar at speed, this frame's whole. The
    /// road around it is the same either way (its pictures agree).
    #[test]
    fn the_speed_rule_shows_a_fast_turning_square_once() {
        let base = Setup { vectors: true, depth: true, same_motion: true, picture: true, wheel: true, ..Setup::default() };
        let (Some((plain, ..)), Some((strict, ..))) = (with_stash(base), with_stash(Setup { speed_strict: true, ..base })) else {
            return;
        };
        let (plain, strict) = (plain[1].as_ref().expect("recorded"), strict[1].as_ref().expect("recorded"));
        let (a, b) = (off_this_frame(plain), off_this_frame(strict));
        eprintln!("the square off this frame's: {a:.1} levels by the plain bar, {b:.1} by the speed rule");
        assert!(a > 8.0, "by the plain bar, blended ({a:.1})");
        assert!(b < 3.0 && b < a / 4.0, "by the speed rule, this frame's whole ({b:.1})");
        let w = 512usize;
        assert!(plain[..100 * w * 4] == strict[..100 * w * 4], "the road above the square unchanged");
    }

    /// The square moving 96 pixels a frame (200, then 296; halfway 248 to
    /// 296), over 9 tiles of this small picture: from the tiles around much
    /// of the in-between square none moves it right, and the plain search
    /// loses part of it; with the wider search (the next ring, up to 6
    /// steps) more of it lands halfway.
    #[test]
    fn the_wide_search_finds_a_fast_square() {
        let base = Setup { fast: true, ..CHECKED };
        let (Some((plain, ..)), Some((wide, ..))) = (with_stash(base), with_stash(Setup { wide_search: true, ..base })) else {
            return;
        };
        let (plain, wide) = (plain[1].as_ref().expect("recorded"), wide[1].as_ref().expect("recorded"));
        // (Bright square columns at the in-between square's place, 248 to 296.)
        let halfway = |px: &[u8]| (124..164u32).map(|y| (248..296u32).filter(|&x| px[((y * 512 + x) * 4) as usize] > 150).count()).sum::<usize>();
        let (a, b) = (halfway(plain), halfway(wide));
        eprintln!("the fast square's pixels halfway: {a} by the plain search, {b} by the wider one (of {})", 40 * 48);
        assert!(b > a, "the wider search found no more of the square ({a} against {b})");
    }

    /// The stash's depth as log2 of nearness gives the same in-between frame
    /// where the half float of the depth itself was precise enough (this
    /// scene's depths, near), and the same with every check on.
    #[test]
    fn the_log_depth_gives_the_same_frame_where_depth_was_precise() {
        let (Some((plain, ..)), Some((logged, ..))) = (with_stash(CHECKED), with_stash(Setup { depth_log: true, ..CHECKED })) else {
            return;
        };
        let (plain, logged) = (plain[1].as_ref().expect("recorded"), logged[1].as_ref().expect("recorded"));
        let differ = plain.iter().zip(logged).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        eprintln!("bytes more than 2 apart with the log depth: {differ} of {}", plain.len());
        assert!(differ < plain.len() / 1000, "the log depth changed the frame ({differ} bytes)");
    }

    /// A surface at the same depth in both frames moves at an even speed on
    /// the screen: the perspective-correct place is the straight line's, and
    /// the in-between frame is the same with it on.
    #[test]
    fn the_perspective_changes_nothing_at_a_constant_depth() {
        let (Some((plain, ..)), Some((persp, ..))) = (with_stash(CHECKED), with_stash(Setup { perspective: true, ..CHECKED })) else {
            return;
        };
        let (plain, persp) = (plain[1].as_ref().expect("recorded"), persp[1].as_ref().expect("recorded"));
        let differ = plain.iter().zip(persp).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        assert!(differ < plain.len() / 1000, "the perspective moved a surface at a constant depth ({differ} bytes)");
    }

    /// No cut in the moving square's scene (most points are the same surface
    /// as where their motion says they were, the motion small and steady):
    /// the cut check leaves the in-between frame as it was. A cut, where the
    /// last frame shows another place altogether, is the user's drive's (a
    /// camera switch).
    #[test]
    fn the_cut_check_finds_no_cut_in_a_steady_scene() {
        let (Some((plain, ..)), Some((checked, ..))) = (with_stash(CHECKED), with_stash(Setup { cut_detect: true, ..CHECKED })) else {
            return;
        };
        assert!(plain[1].is_some() && plain[1] == checked[1], "the same in-between frame");
    }

    /// Where every point lands in one frame or the other, the fill by the
    /// background's motion changes nothing: the in-between frame is the same
    /// to the byte with it on.
    #[test]
    fn the_backfill_changes_nothing_where_the_frames_land() {
        let (Some((plain, ..)), Some((filled, ..))) = (with_stash(CHECKED), with_stash(Setup { backfill: true, ..CHECKED })) else {
            return;
        };
        assert!(plain[1].is_some() && plain[1] == filled[1], "the same in-between frame");
    }

    /// A car the camera follows just above the bottom band, still on the
    /// screen while the road speeds by under it: the band below it is the
    /// road's, never the car copied into it by the road's motion (as a
    /// doubled bumper below the player's car, recordings 2026-12-04 035436
    /// and 035535).
    #[test]
    fn the_edge_motion_copies_no_still_car_into_the_band() {
        let Some((shown, ..)) = with_stash(Setup { vectors: true, depth: true, same_motion: true, accel: true, edge_motion: true, car: true, ..Setup::default() }) else {
            return;
        };
        let (w, h) = (512u32, 288u32);
        let px = shown[1].as_ref().expect("recorded");
        let copied = (h - 16..h).flat_map(|y| (200..312).map(move |x| (x, y))).filter(|&(x, y)| px[((y * w + x) * 4) as usize] > 230).count();
        eprintln!("car pixels in the bottom band below it: {copied}");
        assert_eq!(copied, 0, "the car copied into the bottom band");
    }

    /// The shadow of a car the camera follows, fixed to the screen over a
    /// road that streams by and nears the camera (the depth checks take
    /// this frame alone there): moved by the road's motion it lands half a
    /// step off in the in-between frame, a second shadow when shown
    /// (recording 2026-12-04 035535, view 5: blue around the player's
    /// car's shadow); with the picture checks, where it was.
    #[test]
    fn the_picture_checks_keep_a_still_shadow_still_where_only_this_frame_is_used() {
        let base = Setup { vectors: true, depth: true, same_motion: true, road_shadow: true, ..Setup::default() };
        let (Some((plain, ..)), Some((checked, ..))) = (with_stash(base), with_stash(Setup { picture: true, ..base })) else {
            return;
        };
        let w = 512u32;
        // (Rows 100 to 140 are the shadow's, 84 to 100 and 140 to 156 road
        // the road's motion would darken or light.)
        let wrong = |px: &[u8]| {
            let mut n = 0;
            for y in 84..156u32 {
                for x in 210..302u32 {
                    let v = px[((y * w + x) * 4) as usize];
                    let dark = (100..140).contains(&y);
                    if (dark && v > 95) || (!dark && v < 95) {
                        n += 1;
                    }
                }
            }
            n
        };
        let plain = plain[1].as_ref().expect("recorded");
        let checked = checked[1].as_ref().expect("recorded");
        let (off, on) = (wrong(plain), wrong(checked));
        eprintln!("pixels of the wrong shade around the still shadow: {off} by the road's motion, {on} with the picture checks");
        assert!(off > 500, "the road's motion should move the shadow ({off})");
        assert!(on < 60, "the shadow where it is ({on})");
    }

    /// The `[` key's shot: every picture saved, of the frame made by the new
    /// method with its checks, the frame shown the same as without a shot.
    #[test]
    fn a_shot_saves_every_view() {
        let (Some((plain, ..)), Some((shown, _, saved, about))) = (with_stash(CHECKED), with_stash(Setup { shoot: true, ..CHECKED })) else {
            return;
        };
        let want = [
            "0-in-between.png",
            "1-motion.png",
            "2-depth.png",
            "3-hud.png",
            "4-this-vs-last-moved.png",
            "5-how-made.png",
            "6-new-without-depth-checks.png",
            "7-new-with-depth-checks.png",
            "8-new-with-depth-and-motion-checks.png",
            "9-new-without-edge-light.png",
            "about.txt",
            "edge-light-map.png",
            "last-frame.png",
            "this-frame.png",
        ];
        assert_eq!(saved, want);
        assert!(about.contains("made by the new method") && about.contains("depth checks on") && about.contains("motion checks on") && about.contains("edge light correction on") && about.contains("picture checks on") && about.contains("edge motion on") && about.contains("HUD-less picture given"), "{about}");
        assert_eq!(plain[1], shown[1], "a shot changes the frame shown");
    }
}
