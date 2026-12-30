// Steady slides (`CMAC_AMD_MUDVISION_STEADY`, steady.rs; research flicker-ghosting-2026-12-30.md). Mode 0 only.
//
// N's GDFG stash holds for each texel the nearest surface of its 3 x 3 (motion and depth), N+1's copies are raw.
// A wire under one render texel wide is in only some of N+1's texels (the jitter moves it), so a slide pixel on
// it landed on the sky, and the covered test (N's dilated wire nearer than N+1's raw sky) sent it to the sky
// 4 to 32 pixels away: the wire in dashes on the slides made with N+1's motion, whole on the real frames.
// - DIL (bit 20): after the landing, N+1's nearest of 3 x 3 around it; when that is nearer (by 2 %) and its own
//   motion lands x again (as the starts land), that surface is taken. The covered test then weighs N's stash
//   against N+1's nearest of 3 x 3 at the landing, like for like. A mover's soft edge goes with it (as EDGES'
//   dilate does for the gap slides); a thin wire stays whole.
// (Bit 21 is not used: landings judged within a render texel, tried in the twin, took a mover's inside for the
// pixel just past its leading edge at a = 0.75; research note.)
// - REACT (bit 22): no pull of reactive points toward N's unmoved point in mode 0. The gap slides never pull, so
//   water and glass went forward on two slides and back on the third. (No masks reach the stash today, so every
//   point reads level 1 and nothing is pulled either way; kept so the slides agree once they do.)
// - STILL (bit 23): N+1's depth and motion are copied before the water and the glass are drawn, N's stash after:
//   on water N's surface reads nearer than N+1's landing everywhere and the covered test fired over the whole
//   water (N pasted from 4 to 32 pixels away, smears along the shore). A covered landing whose nearer N surface
//   (and N 8 pixels to each side of it) moved with the landed one to within a render texel over the frame, and is
//   of no class, revealed nothing: N there is taken. (A classed mover, or one beside a moving body, is revealed
//   as before.)

#define MV_FLAG_STEADY_DIL (1u << 20)
#define MV_FLAG_STEADY_REACT (1u << 22)
#define MV_FLAG_STEADY_STILL (1u << 23)
#define MV_STEADY_NEARER 1.02
#define MV_STEADY_STILL_TEXELS 1.0

// N+1's nearest texel of the 3 x 3 around uv (the centre first, so a tie keeps it): its nearness, and its motion in
// shares in m.
float mv_steady_dil(float2 uv, out float2 m) {
    int2 last = int2(max(render_size, 1.0)) - 1;
    int2 c = clamp(int2(floor(saturate(uv) * render_size)), int2(0, 0), last);
    float d0 = MvNextDepth.Load(int3(c, 0)).r;
    float bn = isnan(d0) ? 0.0 : mv_near_next(d0);
    int2 bt = c;
    [unroll] for (int dy = -1; dy <= 1; dy++) {
        [unroll] for (int dx = -1; dx <= 1; dx++) {
            int2 t = clamp(c + int2(dx, dy), int2(0, 0), last);
            float d = MvNextDepth.Load(int3(t, 0)).r;
            float n = isnan(d) ? 0.0 : mv_near_next(d);
            if (n > bn) { bn = n; bt = t; }
        }
    }
    m = MvNextMotion.Load(int3(bt, 0)).xy * motion_scale;
    if (any(isnan(m)) || any(isinf(m))) m = 0.0;
    m = clamp(m, -0.5, 0.5);
    return bn;
}

// DIL: the landing (q, m, nearness n; found or not) moved onto N+1's nearest surface around it where that one
// lands x too. dn: N+1's nearest of 3 x 3 at the landing kept (for the covered test).
void mv_steady_land(float2 x, float s, inout bool found, inout float2 q, inout float2 m, inout float n, out float dn) {
    float2 dm;
    float2 at = found ? q : x;
    dn = mv_steady_dil(at, dm);
    if (!found || dn > n * MV_STEADY_NEARER + 1e-6) {
        float2 q2 = x - s * dm;
        float2 dm2;
        float dn2 = mv_steady_dil(q2, dm2);
        float e = length((q2 + s * dm2 - x) * out_size);
        bool inside = all(q2 >= 0.0) && all(q2 <= 1.0);
        if (inside && e < 1.0 + 0.05 * length(s * dm2 * out_size) && (!found || dn2 > n * MV_STEADY_NEARER + 1e-6)) {
            found = true;
            q = q2;
            m = dm2;
            n = dn2;
            dn = dn2;
        }
    }
}

// STILL: N's nearer surface at `was` and 8 output pixels to each side moved with the landed one (bm, N+1's backward
// motion) to within a render texel over the frame, and is of no class.
bool mv_steady_still(float2 was, float2 bm) {
    if ((mv_class_of(mv_stash_at(was).w) & stencil_mask) != 0u) return false;
    float2 px = 1.0 / out_size;
    float2 pts[5] = { was, was - float2(8.0 * px.x, 0.0), was + float2(8.0 * px.x, 0.0), was - float2(0.0, 8.0 * px.y), was + float2(0.0, 8.0 * px.y) };
    bool still = true;
    [unroll] for (int k = 0; k < 5; k++) {
        float2 d = (mv_stash_at(pts[k]).xy + bm) * render_size;
        still = still && length(d) < MV_STEADY_STILL_TEXELS;
    }
    return still;
}