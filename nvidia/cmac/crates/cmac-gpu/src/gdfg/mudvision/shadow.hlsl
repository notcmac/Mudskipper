// M3 shadows (L23): move a shadow that moved between N and N+1. For the slide pixel p (N+1's device depth
// depth_n1 there), its world point is looked up in N+1's and N's first sun cascade (our copies, t7 and t9) and
// the colour is scaled by the ratio of the two lightings. A lighting error both frames share (acne, bias)
// cancels in the ratio. Off unless flags bit 1 (SHADOW) is set, which shadow.rs gives only with the maps.
// shadow_n1 / shadow_n: N+1's NDC (x, y, depth, 1) -> the map's (u, v, depth, w), bytes row-major (so mul(v, m)).
Texture2D<float> MvShadowN1 : register(t7);
Texture2D<float> MvShadowN1Next : register(t8);   // N+1's second cascade: bound, not read yet
Texture2D<float> MvShadowN : register(t9);
Texture2D<float> MvShadowNNext : register(t10);   // N's second cascade: bound, not read yet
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

float3 mv_shadow_adjust(float3 c, int2 p, float depth_n1) {
    if ((flags & 1u) == 0u) return c;
    float2 uv = (float2(p) + 0.5) / out_size;
    float4 ndc = float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth_n1, 1.0);
    float now = mv_shadow_lit(MvShadowN, mul(ndc, shadow_n));
    float next = mv_shadow_lit(MvShadowN1, mul(ndc, shadow_n1));
    if (now < 0.0 || next < 0.0) return c;
    return c * (lerp(MV_SHADE, 1.0, next) / lerp(MV_SHADE, 1.0, now));
}
