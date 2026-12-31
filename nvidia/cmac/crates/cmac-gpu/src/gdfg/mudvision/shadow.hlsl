// M3 shadows (L23): move a shadow that moved between N and N+1. The slide pixel shows the surface that sits at q
// in N+1 (the slide's landing, q + (1 - a) m(q) = x) and at src in N (where its colour was taken). Its world point
// comes from q's own NDC and N+1's device depth at q (one sample: the point and its depth agree). The lighting
// there is looked up in N's and N+1's first sun cascade (our copies, t9 and t7), or, with SHADOW_MASK, read from
// the title's screen shadow mask of both frames (our copies, t15 at src and t14 at q). The lighting is moved by
// the slide's own fraction a (0: N's, 1: N+1's; past 1 carried on, clamped to 0..1), and the colour is scaled by
// the moved lighting over N's. A lighting error both frames share (acne, bias) cancels in the ratio. Off unless
// flags bit 1 (SHADOW) is set, which shadow.rs gives only with the maps; bit 2 only with both masks.
// shadow_n1 / shadow_n: N+1's NDC (x, y, depth, 1) -> the map's (u, v, depth, w), bytes row-major (so mul(v, m)).
Texture2D<float> MvShadowN1 : register(t7);
Texture2D<float> MvShadowN1Next : register(t8);   // N+1's second cascade: bound, not read yet
Texture2D<float> MvShadowN : register(t9);
Texture2D<float> MvShadowNNext : register(t10);   // N's second cascade: bound, not read yet
Texture2D<float4> MvMaskN1 : register(t14);       // N+1's screen shadow mask (shadowmask.rs), lit share in .r
Texture2D<float4> MvMaskN : register(t15);        // N's (float4: t15 is also steady.hlsl's NEXT stash, one declaration)
static const float MV_SHADE = 0.45;               // the lighting of a shadowed pixel against a lit one [estimate]
static const float MV_SHADOW_EPS = 0.0001;        // map depth units

// Lit share (0..1) of a map at the homogeneous texel point h; -1 off the map.
float mv_shadow_lit(Texture2D<float> map, float4 h) {
    if (h.w <= 0.0) return -1.0;
    float3 s = h.xyz / h.w;
    if (any(s.xy <= 0.0) || any(s.xy >= 1.0)) return -1.0;
    uint2 size;
    map.GetDimensions(size.x, size.y);
    float2 t = s.xy * float2(size) - 0.5;
    int2 b = int2(floor(t));
    float2 f = t - float2(b);
    float d[4];
    [unroll] for (int k = 0; k < 4; k++) {
        int2 at = clamp(b + int2(k & 1, k >> 1), int2(0, 0), int2(size) - 1);
        d[k] = map.Load(int3(at, 0));
    }
    // The map's own slope across the 2x2 taps widens the "same surface" band.
    float slope = max(max(d[0], d[1]), max(d[2], d[3])) - min(min(d[0], d[1]), min(d[2], d[3]));
    float band = MV_SHADOW_EPS + slope;
    float l[4];
    [unroll] for (int j = 0; j < 4; j++) l[j] = abs(d[j] - s.z) <= band ? 1.0 : 0.0;
    return lerp(lerp(l[0], l[1], f.x), lerp(l[2], l[3], f.x), f.y);
}

// A screen mask's lit share at uv (shares of the picture), bilinear over its own size; -1 off the picture.
float mv_shadow_mask_at(Texture2D<float4> mask, float2 uv) {
    if (any(uv < 0.0) || any(uv > 1.0)) return -1.0;
    uint2 size;
    mask.GetDimensions(size.x, size.y);
    float2 t = uv * float2(size) - 0.5;
    int2 b = int2(floor(t));
    float2 f = t - float2(b);
    float v[4];
    [unroll] for (int k = 0; k < 4; k++) {
        int2 at = clamp(b + int2(k & 1, k >> 1), int2(0, 0), int2(size) - 1);
        v[k] = saturate(mask.Load(int3(at, 0)).r);
    }
    return lerp(lerp(v[0], v[1], f.x), lerp(v[2], v[3], f.x), f.y);
}

// The lighting moved by the slide's fraction t: N's lit share `now` toward N+1's `next`, carried on past 1 and
// kept in 0..1; the factor on N's colour is the moved lighting over N's.
float mv_shadow_factor(float now, float next, float t) {
    float l = saturate(lerp(now, next, max(t, 0.0)));
    return lerp(MV_SHADE, 1.0, l) / lerp(MV_SHADE, 1.0, now);
}

// The shadow step at the slide's landing: q the surface's N+1 point (shares), src its N point, depth_n1 N+1's
// raw device depth at q.
float3 mv_shadow_adjust_at(float3 c, float2 q, float2 src, float depth_n1) {
    if ((flags & 1u) == 0u) return c;
    float now = -1.0, next = -1.0;
    if ((flags & 2u) != 0u) {
        now = mv_shadow_mask_at(MvMaskN, src);
        next = mv_shadow_mask_at(MvMaskN1, q);
    } else {
        float4 ndc = float4(q.x * 2.0 - 1.0, 1.0 - q.y * 2.0, depth_n1, 1.0);
        now = mv_shadow_lit(MvShadowN, mul(ndc, shadow_n));
        next = mv_shadow_lit(MvShadowN1, mul(ndc, shadow_n1));
    }
    if (now < 0.0 || next < 0.0) return c;
    return c * mv_shadow_factor(now, next, a);
}

// N+1's backward motion at uv (as slide.hlsl's mv_next_motion, which is joined after this fragment).
float2 mv_shadow_motion(float2 uv) {
    int2 at = clamp(int2(floor(saturate(uv) * render_size)), int2(0, 0), int2(render_size) - 1);
    float2 m = MvNextMotion.Load(int3(at, 0)).xy * motion_scale;
    if (any(isnan(m)) || any(isinf(m))) m = 0.0;
    return clamp(m, -0.5, 0.5);
}

// The shadow step for the output pixel p when the caller has no landing: the landing of p's own start is
// found here (three fixed-point steps, as the slide's first start), and the depth is read at that same N+1
// point. depth_hint is not used (it may belong to another point). No landing: c unchanged.
float3 mv_shadow_adjust(float3 c, int2 p, float depth_hint) {
    if ((flags & 1u) == 0u || mode != 0u) return c;
    float s = 1.0 - a;
    float2 x = (float2(p) + 0.5) / out_size;
    float2 m = mv_shadow_motion(x);
    float2 q = x - s * m;
    [unroll] for (int it = 0; it < 3; it++) {
        m = mv_shadow_motion(q);
        q = x - s * m;
    }
    m = mv_shadow_motion(q);
    float e = length((q + s * m - x) * out_size);
    if (any(q < 0.0) || any(q > 1.0) || e > 1.0 + 0.05 * length(s * m * out_size)) return c;
    int2 at = clamp(int2(floor(q * render_size)), int2(0, 0), int2(render_size) - 1);
    float d = MvNextDepth.Load(int3(at, 0)).r;
    if (isnan(d)) return c;
    return mv_shadow_adjust_at(c, q, saturate(q + m), d);
}
