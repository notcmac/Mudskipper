// M3 revealed fill (L25; PLAN.md M3 "Revealed fill", interfaces §1.10 and §1.17).
//
// Called by the warp (slide.hlsl) only where a slide point found no surface of N (a revealed area) and FILL is
// given (flags bit 8, t11/t12 bound). The point's colour is made from N+1's G-buffer surfaces, copied at the
// phase-82 cut: its albedo, lit by the light the nearest surfaces around it had in N [estimate method]:
//   - rings of 8 taps at 4, 8, 16 and 32 output pixels, nearest ring first, stopping at the first ring with
//     enough weight;
//   - each tap q is read in N+1 (albedo, normal, depth) and followed by N+1's backward motion to where its
//     surface was in N; N's HUD-less colour there over q's albedo is the light ratio at q;
//   - a tap counts by depth likeness to the point (a revealed point is background, so its neighbours on the
//     same background have its depth), normal likeness, and nearness;
//   - too little weight: false, and the warp carries the background as before.
// The normal is read as xyz * 2 - 1 (unit length when valid) [estimate: the title's G-buffer normal coding is not
// read in code]; an invalid normal weighs as a quarter.
//
// Counting (event 1014): one point in 8 x 8 (both coordinates multiples of 8) adds 1 to MvFillCount[0, 0] when
// revealed and 1 to MvFillCount[1, 0] when filled. u1 is fill.rs's counter (R32_UINT, 2 x 1) when FILL is on; a
// null view drops the adds otherwise.

Texture2D<float4> MvAlbedo1 : register(t11);
Texture2D<float4> MvNormal1 : register(t12);
RWTexture2D<uint> MvFillCount : register(u1);

#define MV_FILL_MIN_WEIGHT 0.35
#define MV_FILL_DEPTH_TOL 0.1
#define MV_FILL_RATIO_MAX 16.0
#define MV_FILL_ALBEDO_MIN 0.02

// The N+1 texel (render size) under uv (shares of the picture).
int2 mv_fill_texel(float2 uv) {
    return clamp(int2(floor(saturate(uv) * render_size)), int2(0, 0), int2(max(render_size, 1.0)) - 1);
}
// Nearness (larger near) of an N+1 depth (flags bit 32: the depth is inverted).
float mv_fill_near(float d) { return (flags & 32u) != 0u ? d : 1.0 - d; }
// N+1's normal at a texel; zero when it does not read as one.
float3 mv_fill_normal(int2 t) {
    float3 v = MvNormal1.Load(int3(t, 0)).xyz * 2.0 - 1.0;
    float l = length(v);
    return l > 0.25 ? v / l : float3(0.0, 0.0, 0.0);
}

bool mv_fill_core(int2 p, out float3 c) {
    c = float3(0.0, 0.0, 0.0);
    static const float2 dirs[8] = {
        float2(1.0, 0.0), float2(-1.0, 0.0), float2(0.0, 1.0), float2(0.0, -1.0),
        float2(0.7071, 0.7071), float2(-0.7071, 0.7071), float2(0.7071, -0.7071), float2(-0.7071, -0.7071)
    };
    float2 uv = (float2(p) + 0.5) / out_size;
    int2 t = mv_fill_texel(uv);
    float3 alb = saturate(MvAlbedo1.Load(int3(t, 0)).rgb);
    float3 nrm = mv_fill_normal(t);
    float near = mv_fill_near(MvNextDepth.Load(int3(t, 0)).r);
    float3 sum = float3(0.0, 0.0, 0.0);
    float wsum = 0.0;
    [loop] for (int r = 0; r < 4; r++) {
        float rad = 4.0 * exp2((float)r);
        [unroll] for (int k = 0; k < 8; k++) {
            float2 quv = uv + dirs[k] * rad / out_size;
            if (any(quv < 0.0) || any(quv > 1.0)) continue;
            int2 tq = mv_fill_texel(quv);
            float nq = mv_fill_near(MvNextDepth.Load(int3(tq, 0)).r);
            float wd = saturate(1.0 - abs(nq - near) / (max(max(nq, near), 1e-6) * MV_FILL_DEPTH_TOL));
            if (wd <= 0.0) continue;
            float3 nn = mv_fill_normal(tq);
            float wn = (dot(nrm, nrm) > 0.0 && dot(nn, nn) > 0.0) ? pow(saturate(dot(nrm, nn)), 4.0) : 0.25;
            // Where q's surface was in N (N+1's backward motion, as the warp's mv_next_motion reads it: motion_scale
            // already turns a motion value into shares of the picture, so it is not divided by the size again).
            float2 mq = MvNextMotion.Load(int3(tq, 0)).xy * motion_scale;
            if (any(isnan(mq)) || any(isinf(mq))) mq = 0.0;
            float2 src = quv + clamp(mq, -0.5, 0.5);
            if (any(src < 0.0) || any(src > 1.0)) continue;
            float3 cn = max(MvN.SampleLevel(MvLin, src, 0).rgb, 0.0);
            float3 aq = saturate(MvAlbedo1.Load(int3(tq, 0)).rgb);
            float3 ratio = min(cn / max(aq, MV_FILL_ALBEDO_MIN), MV_FILL_RATIO_MAX);
            float w = wd * wn / (1.0 + rad / 8.0);
            sum += w * ratio;
            wsum += w;
        }
        if (wsum >= MV_FILL_MIN_WEIGHT) break;
    }
    if (wsum < MV_FILL_MIN_WEIGHT) return false;
    c = alb * (sum / wsum);
    return true;
}

bool mv_fill(int2 p, out float3 c) {
    bool filled = mv_fill_core(p, c);
    if (all((p & 7) == 0)) {
        InterlockedAdd(MvFillCount[uint2(0, 0)], 1u);
        if (filled) InterlockedAdd(MvFillCount[uint2(1, 0)], 1u);
    }
    return filled;
}
