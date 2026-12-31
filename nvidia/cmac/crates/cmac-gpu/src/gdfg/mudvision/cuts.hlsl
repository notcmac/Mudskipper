// Mud-Vision's cut verdict (`CMAC_AMD_MUDVISION_CUTS`, STEADY2 bit 8; slide.rs, the twin's `cut_verdict`): a copy
// of GDFG's `cuts` (gdfg.hlsl, MUD_FRAMEGEN_CUT_DETECT of 2026-12-10) for extrapolation. GDFG judges its stash
// against the last one; Mud-Vision has no N+1 colour and no N+1 stash yet, but it has N+1's early motion (t3) and
// depth (t4) and N's own phase-82 depth (t5), so the verdict for N -> N+1 exists before N+1's colour does. One group
// of 64 over a 32 x 18 grid of N+1's picture: a cut when most points (MV_CUTS_FAIL of those whose motion keeps them
// on N's picture, at least MV_CUTS_SEEN) fail GDFG's same-surface check (12 % in nearness) against N's own depth
// where N+1's motion says they were, or N+1's mean motion passes a quarter of the picture. N's own depth is copied
// before the glass and the water as N+1's (like with like); N's stash is written after them, so through a windscreen
// or over water every point would fail: without t5 (CUTS_OWN unset) no point is judged by depth. GDFG's third test
// (the mean motion past four times the last frame's) is not copied: N's stash motion is drawn after the glass, N+1's
// before, and a view through a windscreen (the glass still, the world streaming) would read as a jump every frame.
// The verdict in the texel u0 (0, 0): x 1 for a cut, y N+1's mean motion (shares), z the share of the points that
// failed, w 1 + the points judged (0: never written). The slide reads it at t18 (`mv_cut`) and shows N, unmoved, on a cut: no readback.
#define MV_CUTS_GX 32u
#define MV_CUTS_GY 18u
#define MV_CUTS_SAME 0.12
#define MV_CUTS_FAIL 0.6
#define MV_CUTS_SEEN 64.0
#define MV_CUTS_MEAN 0.25
Texture2D<float4> MvCut : register(t18);

// N+1's texel at uv, its backward motion in shares and its nearness (as slide.hlsl's `mv_next_*`, which this pass's
// own source has not).
int2 mv_cut_px(float2 uv) {
    return clamp(int2(floor(saturate(uv) * render_size)), int2(0, 0), int2(max(render_size, 1.0)) - 1);
}
float2 mv_cut_motion(float2 uv) {
    float2 m = MvNextMotion.Load(int3(mv_cut_px(uv), 0)).xy * motion_scale;
    if (any(isnan(m)) || any(isinf(m))) m = 0.0;
    return clamp(m, -0.5, 0.5);
}
float mv_cut_near(Texture2D<float> t, float2 uv) {
    float d = t.Load(int3(mv_cut_px(uv), 0)).r;
    return isnan(d) ? 0.0 : mv_near_next(d);
}

// The slide's read: a cut judged for this slide (STEADY2's CUTS set by slide.rs only with the verdict bound).
bool mv_cut() {
    return mv_has2(MV_STEADY2_CUTS) && MvCut.Load(int3(0, 0, 0)).x > 0.5;
}

groupshared float MV_CUTS[64][4];

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void mv_cuts(uint3 gt : SV_GroupThreadID) {
    uint li = gt.y * 8u + gt.x;
    bool own = mv_has2(MV_STEADY2_CUTS_OWN);
    float ml = 0.0, mn = 0.0, fails = 0.0, seen = 0.0;
    for (uint g = li; g < MV_CUTS_GX * MV_CUTS_GY; g += 64u) {
        float2 p = (float2(g % MV_CUTS_GX, g / MV_CUTS_GX) + 0.5) / float2(MV_CUTS_GX, MV_CUTS_GY);
        float2 m = mv_cut_motion(p);
        ml += length(m);
        mn += 1.0;
        // (Where N had it: N+1's motion is backward, N+1 to N.)
        float2 q = p + m;
        if (own && all(q >= 0.0) && all(q <= 1.0)) {
            float kn = mv_cut_near(MvNextDepth, p), ks = mv_cut_near(MvDepthN, q);
            seen += 1.0;
            if (abs(ks - kn) > MV_CUTS_SAME * max(ks, kn) + 1e-7) fails += 1.0;
        }
    }
    MV_CUTS[li][0] = ml;
    MV_CUTS[li][1] = mn;
    MV_CUTS[li][2] = fails;
    MV_CUTS[li][3] = seen;
    GroupMemoryBarrierWithGroupSync();
    if (li == 0u) {
        float4 t = float4(0.0, 0.0, 0.0, 0.0);
        for (uint k = 0u; k < 64u; k++) t += float4(MV_CUTS[k][0], MV_CUTS[k][1], MV_CUTS[k][2], MV_CUTS[k][3]);
        float m = t.x / max(t.y, 1.0);
        float fr = t.z / max(t.w, 1.0);
        bool cut = (t.w > MV_CUTS_SEEN && fr > MV_CUTS_FAIL) || m > MV_CUTS_MEAN;
        MvOut[uint2(0, 0)] = float4(cut ? 1.0 : 0.0, m, fr, 1.0 + t.w);
    }
}
