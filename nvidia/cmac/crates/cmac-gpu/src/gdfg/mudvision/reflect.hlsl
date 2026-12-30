// M3 reflections (L24). Joined after common.hlsl. Off (flags bit 4 clear, the default): c unchanged.
// t13 = N+1's ray-traced reflection layer (render size, read in shares of the picture), bound only when
// `reflect::usable` found it stamped final in time for this slide (slide.rs `reflect_layer`; at most slide 3:
// the layer is final late in phase 11, see reflect.rs). No hit distance is known, so no virtual-depth motion: the
// warped colour c (N's pixel at src, whose reflection slid with its surface) gets the change of the layer between
// where the surface came from (src) and where it is now (p), weighted by a. [design, estimate]
// `src` is in shares of the picture (as `mv_find_next`/`mv_find_own` give it), not pixels.
Texture2D<float4> MvReflectLayer : register(t13);

float3 mv_reflect(float3 c, int2 p, float2 src) {
    if ((flags & 4u) == 0u) return c;
    float2 uv_p = (float2(p) + 0.5) / out_size;
    float2 uv_s = src;
    if (any(uv_s < 0.0) || any(uv_s > 1.0)) return c;
    float3 r_p = MvReflectLayer.SampleLevel(MvLin, uv_p, 0).rgb;
    float3 r_s = MvReflectLayer.SampleLevel(MvLin, uv_s, 0).rgb;
    // Only where a reflection is there at all; never pushes the colour below 0.
    float w = saturate(max(max(r_p.r, r_p.g), r_p.b) * 4.0);
    return max(c + saturate(a) * w * (r_p - r_s), 0.0);
}
