// Two-sided covered test (`CMAC_AMD_MUDVISION_TWOSIDED`, twosided.rs; GDFG's same-surface test of 2026-12-02..12,
// gdfg.hlsl `same_surface`, `cam_same`, `same_motion` and vecflow's class rule). Mode 0 with N's stash only; after
// steady.hlsl (its helpers), before slide.hlsl. Its bits (11, 12) are in the second flag word (STEADY2, common.hlsl:
// `mv_has2`).
//
// Mode 0's covered test is one-sided: a landing is covered only where N's stash at `was` is nearer by MV_DEPTH_TOL.
// GDFG asks the other way round: the partner is the same surface, or the point is not seen there. Here a landing
// (bq, bm, bn) is seen at `was` = bq + bm only where all three hold:
// - the same surface by depth: with N+1's and N's cameras given (MV_TWO_CAM: the N+1 -> N matrix in cam_override,
//   twosided.rs) and the landing moved by the cameras alone (the cameras put its N+1 texel's centre, at that texel's
//   raw depth, within MV_TWO_CAM_TEXELS of where its own motion does), N's depth where the cameras put it (N's own
//   phase-82 depth bilinear there where it is bound, t5, raw as N+1's; else the stash's) the one the cameras give it
//   within MV_TWO_CAM_TOL (cam_same: a road nearing or receding by more than 12 % a frame is still itself). Where the
//   cameras cannot tell (a mover, the sky, no matrix): N's depth at `was` not nearer than MV_TWO_SURFACE, the near
//   side only (GDFG's far side is what broke on the road nearing the camera, its reason for cam_same);
// - the same class, where both are known: N's class at `was` and at bq (N+1 has no classes: N's surface at the
//   landing's own place stands in for it, where it moved like the landing), each only where the stash's surface is
//   the texel's own (N's own depth agrees within MV_TWO_OWN_TOL; not the 3 x 3's nearer neighbour);
// - the same motion: N's stash motion (STEP-scaled) at `was` and a render texel around it, within GDFG's 2 texels
//   and 30 % of the faster of the landing's (-bm); where the cameras said it is N's surface and the landing moves a
//   mover's distance, GDFG's edge guard instead (the 0.35 rule, steady.hlsl's mv_steady_ground_one: perspective
//   changes a near ground's motion by more than 30 % a frame at a steady speed). Asked only where N's surface at bq
//   moved like the landing (else the landing changed its own motion: a car starting off, still in N-1 -> N).
// Not all three: covered. The rules after it apply as before, but BEHIND and MOTION not where the cameras said it is
// N's surface (by_cam: the cameras' verdict is the stronger one). Without the bit: the one-sided test, byte for byte.
#define MV_TWO_ON (1u << 11)
#define MV_TWO_CAM (1u << 12)
#define MV_TWO_SURFACE 0.12
#define MV_TWO_CAM_TOL 0.04
#define MV_TWO_CAM_TEXELS 1.0
#define MV_TWO_OWN_TOL 0.02

// N's own phase-82 depth is bound (slide.rs binds t5 whenever a part that reads it is on).
bool mv_two_own() {
    return mv_has(MV_FLAG_STEADY_GLASS | MV_FLAG_STEADY_HALO | MV_FLAG_STEADY_GAPS | MV_FLAG_STEADY_SURFACE | MV_FLAG_STEADY_STAY | MV_FLAG_STEADY_NEEDLE);
}

// N's own phase-82 nearness at uv, bilinear over its render texels (a smooth surface's nearness between texel centres,
// as the cameras give it at any point; across an edge a blend that matches neither side).
float mv_two_own_lin(float2 uv) {
    float2 p = saturate(uv) * render_size - 0.5;
    int2 i = int2(floor(p));
    float2 f = p - float2(i);
    float a0 = mv_steady_own_near_at(i), a1 = mv_steady_own_near_at(i + int2(1, 0));
    float b0 = mv_steady_own_near_at(i + int2(0, 1)), b1 = mv_steady_own_near_at(i + int2(1, 1));
    return lerp(lerp(a0, a1, f.x), lerp(b0, b1, f.x), f.y);
}

// cam_same (GDFG's, at N+1's landing texel as GDFG's at its own pixel): 1 N's nearness where the cameras put the
// landing's texel (bq's: its centre, its raw depth) is the one they give it there, within MV_TWO_CAM_TOL; 0 not; -1
// the cameras cannot tell (none given, the sky, behind N's camera, or the texel moved itself: its motion off the
// cameras' by more than MV_TWO_CAM_TEXELS). N's nearness by its own depth (bilinear) where bound, else the stash's.
float mv_two_cam(float2 bq, bool own) {
    if (!mv_has2(MV_TWO_CAM)) return -1.0;
    int2 last = int2(max(render_size, 1.0)) - 1;
    int2 px = clamp(int2(floor(saturate(bq) * render_size)), int2(0, 0), last);
    float2 c = (float2(px) + 0.5) / render_size;
    float d = MvNextDepth.Load(int3(px, 0)).r;
    float2 m = MvNextMotion.Load(int3(px, 0)).xy * motion_scale;
    if (isnan(d) || !(mv_near_next(d) > 1e-6) || any(isnan(m)) || any(isinf(m))) return -1.0;
    float4 h = mul(float4(c.x * 2.0 - 1.0, 1.0 - c.y * 2.0, d, 1.0), cam_override);
    if (!(h.w > 1e-8)) return -1.0;
    float3 t = h.xyz / h.w;
    float2 q = float2(t.x * 0.5 + 0.5, 0.5 - t.y * 0.5);
    if (any(isnan(q)) || any(q < 0.0) || any(q > 1.0) || length((q - c - clamp(m, -0.5, 0.5)) * render_size) > MV_TWO_CAM_TEXELS) return -1.0;
    float kp = mv_near_next(t.z);
    float kn = own ? mv_two_own_lin(q) : mv_near_stash(mv_stash_at(q).z);
    return abs(kp - kn) <= MV_TWO_CAM_TOL * max(kp, kn) + 1e-7 ? 1.0 : 0.0;
}

// The stash's surface at uv is the texel's own (by N's own depth, where bound; else taken as it is).
bool mv_two_own_texel(float2 uv, bool own) {
    if (!own) return true;
    float ks = mv_near_stash(mv_stash_at(uv).z), ko = mv_steady_own_near(uv);
    return abs(ks - ko) <= MV_TWO_OWN_TOL * max(ks, ko) + 1e-7;
}

// The two-sided test: true where the landing (bq, bm, bn) is the surface N had at `was` (seen), false covered. by_cam:
// the cameras said it is that surface (cam_same 1; BEHIND's other mover is not asked then, slide.hlsl).
bool mv_two_same(float2 bq, float2 bm, float bn, float2 was, out bool by_cam) {
    bool own = mv_two_own();
    float4 sw = mv_stash_at(was);
    float kn = own ? mv_steady_own_near(was) : mv_near_stash(sw.z);
    float cs = mv_two_cam(bq, own);
    by_cam = cs > 0.5;
    // (Without the cameras the near side only: GDFG's far side is what failed on the road nearing the camera, the
    // reason it added cam_same; here a wrong "covered" pastes the reveal search's point, not one real frame.)
    bool same = cs >= 0.0 ? cs > 0.5 : kn <= bn * (1.0 + MV_TWO_SURFACE) + 1e-7;
    // (N's surface at bq moved like the landing: it stands in for the landing's class and motion field.)
    bool like = mv_steady_same_motion(bq, bm);
    if (same && like && mv_two_own_texel(was, own) && mv_two_own_texel(bq, own))
        same = (mv_class_of(sw.w) & MV_STENCIL) == (mv_class_of(mv_stash_at(bq).w) & MV_STENCIL);
    if (same && like) {
        // (Where the cameras said it is N's surface, moving a mover's distance: GDFG's edge guard (the 0.35 rule) in
        // place of its 30 %: under perspective a near ground's motion N-1 -> N and N -> N+1 differ by up to 2x at
        // a steady speed, while a held subject there (a tyre at the road's depth) barely moves.)
        float2 g = -bm * render_size;
        float lg = length(g);
        bool way = by_cam && lg > MV_STEADY_CHASE_MOVER;
        float2 o = 1.0 / render_size;
        float2 pts[5] = { was, was + float2(o.x, 0.0), was - float2(o.x, 0.0), was + float2(0.0, o.y), was - float2(0.0, o.y) };
        [unroll] for (int k = 0; k < 5; k++)
            same = same && (way ? mv_steady_ground_one(pts[k], g, lg) : mv_steady_same_motion(pts[k], bm));
    }
    return same;
}
