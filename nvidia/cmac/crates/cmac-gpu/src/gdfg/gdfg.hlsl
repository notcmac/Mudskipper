
#define RS "RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t0, numDescriptors=6)), DescriptorTable(UAV(u0, numDescriptors=2)), CBV(b1), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP, addressW=TEXTURE_ADDRESS_CLAMP), StaticSampler(s1, filter=FILTER_MIN_MAG_MIP_POINT, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP, addressW=TEXTURE_ADDRESS_CLAMP)"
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
// A second output, for the passes that take one (`pass_two`; a null view
// otherwise): `vectors_keep`'s kept frame (MUD_FG_FOLD_KEEP).
RWTexture2D<float4> O2 : register(u1);
SamplerState lin : register(s0);
SamplerState pnt : register(s1);
static const float3 LUMA = float3(0.299, 0.587, 0.114);
// The stash's depth as log2 of nearness (MUD_FRAMEGEN_DEPTH_LOG), set by the
// passes that read it: precise far away, where a half float of the depth
// itself runs out (the same-surface check failing or passing wrongly on the
// background seen at speed), at no extra memory.
static bool LOGZ = false;

#define BEGIN uint2 id = di.xy; if (id.x >= (uint)sz.x || id.y >= (uint)sz.y) return; float2 fc = float2(id) + 0.5;

// The largest of a colour's channels.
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

// The in-between frame where no motion was made (no last frame: the first
// frame, after a reset; a debug view without the game's motion): this frame
// (T1) as it is.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void between(uint3 di : SV_DispatchThreadID) {
    BEGIN
    O[id] = float4(T1.Load(int3(int2(id), 0)).rgb, 1.0);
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

// This frame's stash (T0, its used share prm.xy) at pu, in shares of the
// picture.
float4 at_b(float2 pu) { return T0.SampleLevel(pnt, saturate(pu) * prm.xy, 0); }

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

// GDFG (`crate::fgcamera`, b1): this frame's camera CC and the last frame's
// CB, each right, up, back, position, (scale x, scale y, offset x, offset
// y), (depth terms a, b); CF.x 1 where both are given.
cbuffer Cams : register(b1) { float4 CC[6]; float4 CB[6]; float4 CF; };

// The device depth a stash holds as s (prm.w 1: larger near).
float device_depth(float s) { return LOGZ ? (prm.w > 0.5 ? exp2(s) : 1.0 - exp2(s)) : s; }

// Where this frame's surface at p (shares of the picture), of device depth
// D, was in the last frame by the cameras alone (j 1: with the projections'
// offsets, the jitter; 0 without): xy there, z its device depth there; w 0
// where it cannot be told (the sky, behind either camera).
float4 by_cameras(float2 p, float D, float j) {
    float den = D + CC[5].x;
    if (abs(den) < 1e-12) return float4(0.0, 0.0, 0.0, 0.0);
    float z = -CC[5].y / den;
    if (!(z < 0.0)) return float4(0.0, 0.0, 0.0, 0.0);
    float2 ndc = float2(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0);
    float3 v = float3(-z * (ndc.x + j * CC[4].z) / CC[4].x, -z * (ndc.y + j * CC[4].w) / CC[4].y, z);
    float3 w = CC[3].xyz + v.x * CC[0].xyz + v.y * CC[1].xyz + v.z * CC[2].xyz;
    float3 r = w - CB[3].xyz;
    float3 b = float3(dot(r, CB[0].xyz), dot(r, CB[1].xyz), dot(r, CB[2].xyz));
    if (!(b.z < 0.0)) return float4(0.0, 0.0, 0.0, 0.0);
    float iw = -1.0 / b.z;
    float2 nb = float2(b.x * CB[4].x + j * b.z * CB[4].z, b.y * CB[4].y + j * b.z * CB[4].w) * iw;
    float db = (b.z * CB[5].x + CB[5].y) * iw;
    return float4(nb.x * 0.5 + 0.5, 0.5 - nb.y * 0.5, db, 1.0);
}

// With the cameras (CF.x): whether the last frame's depth lb (a stash's) at
// the partner is of this frame's surface at p (its stash s: motion, depth)
// where only the camera moved it (its motion within a pixel of the cameras',
// with or without the jitter, rs the picture's size in pixels): 1 the same
// (the depth the cameras give it there, within 4 %), 0 not; -1 where the
// cameras cannot tell (none given, the sky, a surface that moved itself),
// for the rule without them. Without it, a surface nearing the camera by
// more than 12 % a frame (the road just ahead while driving) failed.
float cam_same(float2 p, float4 s, float lb, float2 rs) {
    if (CF.x < 0.5) return -1.0;
    float D = device_depth(s.z);
    float4 q0 = by_cameras(p, D, 0.0);
    float4 q1 = by_cameras(p, D, 1.0);
    float e0 = q0.w > 0.5 ? length((p - q0.xy - s.xy) * rs) : 1e30;
    float e1 = q1.w > 0.5 ? length((p - q1.xy - s.xy) * rs) : 1e30;
    float4 q = e0 <= e1 ? q0 : q1;
    if (min(e0, e1) > 1.0) return -1.0;
    float kp = prm.w > 0.5 ? q.z : 1.0 - q.z;
    float kl = nearness(lb);
    return abs(kp - kl) <= 0.04 * max(kp, kl) + 1e-7 ? 1.0 : 0.0;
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
    // (Where the surface taken lands, for the cameras' check.)
    float2 bp = x;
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
            if (!found || d > bd) { found = true; bd = d; best = float4(s.xy, s.z, 1.0); bw = s.w; bp = p; }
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
            // (GDFG: where only the camera moved the surface, the depth the
            // cameras give it in the last frame, not the 12 % rule.)
            float by_cam = cam_same(bp, best, lb.z, rs);
            bool same = by_cam >= 0.0 ? by_cam > 0.5 : same_surface(lb.z, best.z);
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

// This frame at uv, bilinear (HUD-less where given, as `now_at`).
float3 this_lin(float2 uv) {
    if (prm.y > 0.5) return max(T3.SampleLevel(lin, uv, 0).rgb, 0.0);
    return max(T1.SampleLevel(lin, uv, 0).rgb, 0.0);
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
    // (more.z 1, MUD_FRAMEGEN_STATIC: what stays put on the screen while the
    // motion says it moves: the minimap and other panels drawn before the
    // HUD-less picture, the shadow a car the camera follows carries along,
    // its own body. Where the two real frames at this very point agree much
    // better (within more.w, against the brightness) than along the motion,
    // over a cross of five points, the point is taken unmoved, from uniform ground agrees both ways and keeps its
    // motion.)
    if (more.z > 0.5 && inc && inb) {
        float2 px = sz.zw;
        float es = 0.0, em = 0.0;
        [unroll] for (int k = 0; k < 5; k++) {
            float2 d = k == 0 ? float2(0.0, 0.0) : k == 1 ? float2(px.x, 0.0) : k == 2 ? float2(-px.x, 0.0) : k == 3 ? float2(0.0, px.y) : float2(0.0, -px.y);
            float3 cs = this_lin(u + d);
            float3 bs = max(T0.SampleLevel(lin, u + d, 0).rgb, 0.0);
            float3 cm = this_lin(uc + d);
            float3 bm = max(T0.SampleLevel(lin, ub + d, 0).rgb, 0.0);
            float lum = maxc(0.5 * (cs + bs)) + 0.05;
            es = max(es, maxc(abs(cs - bs)) / lum);
            em = max(em, maxc(abs(cm - bm)) / (maxc(0.5 * (cm + bm)) + 0.05));
        }
        // (Taken unmoved from one real frame, never two blended: a wheel
        // turning in place stands still too, and two of its pictures would
        // show its spokes twice. The frame the motion made it from where that
        // was one whole, else the nearer.)
        if (em > more.w && es < 0.5 * em) {
            bool from_c = wc >= 0.999 || (wc > 0.001 && t >= 0.5);
            o = from_c ? h0 : max(T0.Load(int3(int2(id), 0)).rgb, 0.0);
        }
    }
    if (prm.y > 0.5) {
        // (The HUD where this frame and its HUD-less picture differ, over the
        // 3 x 3 around the point: a see-through panel whose colour meets the
        // scene's behind it at some points (the minimap over the road) is
        // HUD there too, not the scene's motion in holes, 2026-12-12.)
        float hud = 0.0;
        [unroll] for (int hy = -1; hy <= 1; hy++)
            [unroll] for (int hx = -1; hx <= 1; hx++) {
                int2 q = clamp(int2(id) + int2(hx, hy), int2(0, 0), int2(sz.xy) - 1);
                float3 cq = max(T1.Load(int3(q, 0)).rgb, 0.0);
                float3 hq = max(T3.Load(int3(q, 0)).rgb, 0.0);
                hud = max(hud, smoothstep(0.03, 0.07, maxc(abs(cq - hq)) / (maxc(hq) + 0.1)));
            }
        // With the title's UI layer (more.x, T5; MUD_FRAMEGEN_UI_LAYER): laid
        // over the scene as its composite lays it, premultiplied or by its
        // alpha, whichever remakes this frame from its HUD-less picture here
        // (within more.y of the brightness); elsewhere the HUD as told by
        // the pictures.
        bool exact = false;
        // What the UI layer covers (its alpha over the 3 x 3 around the point)
        // is never moved by the scene's motion: there the UI laid as the
        // composite lays it, or else this frame's point as it is (2026-12-12,
        // the user: "why are motion vectors being applied to UI?").
        bool covered = false;
        if (more.x > 0.5) {
            float4 U = T5.SampleLevel(lin, u, 0);
            float a = saturate(U.a);
            float cover = 0.0;
            [unroll] for (int uy = -1; uy <= 1; uy++)
                [unroll] for (int ux = -1; ux <= 1; ux++)
                    cover = max(cover, T5.SampleLevel(lin, u + float2(ux, uy) * sz.zw, 0).a);
            float3 pre = U.rgb, str = U.rgb * a;
            float rp = maxc(abs(c0 - (h0 * (1.0 - a) + pre)));
            float rs = maxc(abs(c0 - (h0 * (1.0 - a) + str)));
            float tol = more.y * (maxc(c0) + 0.1);
            if (min(rp, rs) <= tol) {
                o = o * (1.0 - a) + (rp <= rs ? pre : str);
                exact = true;
            } else if (cover > 0.01) {
                o = c0;
                covered = true;
            }
        }
        if (!exact && !covered) o = lerp(o, c0, hud);
    }
    O[id] = float4(o, 1.0);
}

// MUD_FG_LEAN_VECTORS (FG1, the speed list's frame generation cost): `vectors`
// with what it does not use left unread, the same to the bit: the UI layer
// judged first, a covered point (not remade exactly) this frame's point
// before any motion is sampled; its 3 x 3 cover read only where the layer
// does not remake the point; the 3 x 3 HUD only where the layer does not lay
// it; the static check's ten samples at this very point only once the ten
// along the motion pass its bar. Every value as `vectors` reckons it.
void vectors_lean(uint3 di) {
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
    float pn = floor((m.w + 0.5) / 8.0);
    float mi = m.w - 8.0 * pn;
    float made = mi > 4.5 ? 0.75 : mi > 3.5 ? 0.0 : mi > 2.5 ? 1.0 : mi > 1.5 ? 0.75 : mi > 0.5 ? 0.5 : 0.0;
    float2 kf = float2(0.0, 0.0);
    if (pn > 0.5) {
        float qx = floor((pn + 0.5) / 1024.0);
        kf = (float2(qx, pn - 1024.0 * qx) - 512.0) / 65536.0 * ext.zw;
    }
    if (prm.z > 2.5) {
        float3 src = mi > 4.5 ? float3(1.0, 1.0, 1.0)
                   : mi > 3.5 ? float3(1.0, 0.5, 0.0)
                   : mi > 2.5 ? (m.z > 0.999 ? float3(0.1, 0.3, 1.0) : m.z < 0.001 ? float3(1.0, 0.1, 0.1) : pn > 0.5 ? float3(0.1, 0.9, 0.9) : float3(0.1, 0.9, 0.2))
                   : mi > 1.5 ? float3(1.0, 0.1, 0.9)
                   : mi > 0.5 ? float3(1.0, 0.1, 0.1) : float3(1.0, 0.9, 0.1);
        O[id] = float4(lerp(dot(c0, LUMA).xxx * 0.5, src, 0.6), 1.0);
        return;
    }
    if (prm.z > 0.5) {
        float3 mode = made > 0.875 ? (m.z > 0.999 ? float3(0.1, 0.3, 1.0) : pn > 0.5 ? float3(0.1, 0.9, 0.9) : float3(0.1, 0.9, 0.2))
                    : made > 0.625 ? float3(1.0, 0.1, 0.9)
                    : made > 0.25 ? float3(1.0, 0.1, 0.1) : float3(1.0, 0.9, 0.1);
        O[id] = float4(lerp(dot(c0, LUMA).xxx * 0.5, mode, 0.5), 1.0);
        return;
    }
    float3 h0 = prm.y > 0.5 ? max(T3.Load(int3(int2(id), 0)).rgb, 0.0) : c0;
    // (The UI layer first: what it remakes exactly is laid at the end; what
    // it covers otherwise is this frame's point, whatever the motion.)
    bool exact = false;
    float a = 0.0;
    float3 lay = float3(0.0, 0.0, 0.0);
    if (prm.y > 0.5 && more.x > 0.5) {
        float4 U = T5.SampleLevel(lin, u, 0);
        a = saturate(U.a);
        float3 pre = U.rgb, str = U.rgb * a;
        float rp = maxc(abs(c0 - (h0 * (1.0 - a) + pre)));
        float rs = maxc(abs(c0 - (h0 * (1.0 - a) + str)));
        float tol = more.y * (maxc(c0) + 0.1);
        if (min(rp, rs) <= tol) {
            exact = true;
            lay = rp <= rs ? pre : str;
        } else {
            float cover = 0.0;
            [unroll] for (int uy = -1; uy <= 1; uy++)
                [unroll] for (int ux = -1; ux <= 1; ux++)
                    cover = max(cover, T5.SampleLevel(lin, u + float2(ux, uy) * sz.zw, 0).a);
            if (cover > 0.01) { O[id] = float4(c0, 1.0); return; }
        }
    }
    float2 v = m.xy * ext.zw;
    float wc = m.z;
    float2 uc = u + (1.0 - t) * v + kf, ub = u - t * v + kf;
    float2 lo = ext.xy, hi = ext.xy + ext.zw;
    bool inc = all(uc >= lo) && all(uc <= hi);
    bool inb = all(ub >= lo) && all(ub <= hi);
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
    if (more.z > 0.5 && inc && inb) {
        float2 px = sz.zw;
        float em = 0.0;
        [unroll] for (int k = 0; k < 5; k++) {
            float2 d = k == 0 ? float2(0.0, 0.0) : k == 1 ? float2(px.x, 0.0) : k == 2 ? float2(-px.x, 0.0) : k == 3 ? float2(0.0, px.y) : float2(0.0, -px.y);
            float3 cm = this_lin(uc + d);
            float3 bm = max(T0.SampleLevel(lin, ub + d, 0).rgb, 0.0);
            em = max(em, maxc(abs(cm - bm)) / (maxc(0.5 * (cm + bm)) + 0.05));
        }
        if (em > more.w) {
            float es = 0.0;
            [unroll] for (int k2 = 0; k2 < 5; k2++) {
                float2 d = k2 == 0 ? float2(0.0, 0.0) : k2 == 1 ? float2(px.x, 0.0) : k2 == 2 ? float2(-px.x, 0.0) : k2 == 3 ? float2(0.0, px.y) : float2(0.0, -px.y);
                float3 cs = this_lin(u + d);
                float3 bs = max(T0.SampleLevel(lin, u + d, 0).rgb, 0.0);
                float lum = maxc(0.5 * (cs + bs)) + 0.05;
                es = max(es, maxc(abs(cs - bs)) / lum);
            }
            if (es < 0.5 * em) {
                bool from_c = wc >= 0.999 || (wc > 0.001 && t >= 0.5);
                o = from_c ? h0 : max(T0.Load(int3(int2(id), 0)).rgb, 0.0);
            }
        }
    }
    if (prm.y > 0.5) {
        if (exact) {
            o = o * (1.0 - a) + lay;
        } else {
            float hud = 0.0;
            [unroll] for (int hy = -1; hy <= 1; hy++)
                [unroll] for (int hx = -1; hx <= 1; hx++) {
                    int2 q = clamp(int2(id) + int2(hx, hy), int2(0, 0), int2(sz.xy) - 1);
                    float3 cq = max(T1.Load(int3(q, 0)).rgb, 0.0);
                    float3 hq = max(T3.Load(int3(q, 0)).rgb, 0.0);
                    hud = max(hud, smoothstep(0.03, 0.07, maxc(abs(cq - hq)) / (maxc(hq) + 0.1)));
                }
            o = lerp(o, c0, hud);
        }
    }
    O[id] = float4(o, 1.0);
}

// MUD_FG_FOLD_KEEP (FG5): this frame (its HUD-less picture where given, as
// `keep` is given it) kept as the next one's last frame, into the second
// output, by the in-between frame's own pass: `keep`'s pass left out.
void keep_too(uint3 di) {
    uint2 id = di.xy;
    if (id.x >= (uint)sz.x || id.y >= (uint)sz.y) return;
    O2[id] = prm.y > 0.5 ? T3.Load(int3(int2(id), 0)) : T1.Load(int3(int2(id), 0));
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void vectors_keep(uint3 di : SV_DispatchThreadID) {
    keep_too(di);
    vectors(di);
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void vectors_lean_pass(uint3 di : SV_DispatchThreadID) {
    vectors_lean(di);
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void vectors_lean_keep(uint3 di : SV_DispatchThreadID) {
    keep_too(di);
    vectors_lean(di);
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
