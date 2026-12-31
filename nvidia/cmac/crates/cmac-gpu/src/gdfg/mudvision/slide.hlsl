// The warp (L12; the method of PLAN.md M1, interfaces §1.10).
//
// Mode 0: for each target point x at time a (0: N, 1: N+1), the N+1 point q with q + (1 - a) m(q) = x, m being
// N+1's backward motion (N+1 to N, shares of the picture), found by three fixed-point steps from seven starts
// (x's own motion, none, the motion 8 pixels to each side, and N's own motion at x turned back); of the starts
// that land (within a pixel and a twentieth of the step), the nearest N+1 surface. The colour is N's HUD-less
// picture at q + m(q), where that surface was. With N's stash given, a landing whose surface N had covered (N's
// depth there nearer by more than MV_DEPTH_TOL) is revealed: the fill fragment when FILL fills it, else the
// nearest point of N around (4 to 32 pixels) at the surface's depth, else the background (the farthest start's
// motion) carried on.
// Modes 1 and 2 (slide 1): x = q + a v(q) with v N's own motion from the stash (mode 1), or for the
// unclassed world the motion the camera override gives N's points (mode 2); the same starts and landing rule,
// the nearest of N's surfaces; none landing, x's own motion steps off onto what N hid (as the gap frames).
// Then N's masks: a reactive (or transparent) point is pulled toward N's own point by its level (2 to 7 of 7);
// a classed point (stencil_mask) that did not land keeps N's own point (never the road pasted into a car).
// Wherever N's final picture differs from its HUD-less picture over 3 x 3 by more than ui_tol, N's final point,
// unmoved.
// Mode 0 with `CMAC_AMD_MUDVISION_STEADY` (steady.hlsl): a thin surface of N+1's 3 x 3 landed on, a covered
// landing whose nearer surface moved with it not revealed, no reactive pull, the resample sharpened; with N's own
// phase-82 depth (t5), a landing the stash calls covered that N's own depth does not (glass, a treetop's halo) not
// revealed, and one seen through a tiny gap (leaves) taken from the nearest N texel at its depth; one whose N surface
// is another mover only slightly nearer (a tyre over its road) revealed (BEHIND); a landing seen in N read on its
// curved, nearness-timed path from N-1 -> N and N -> N+1 (PATH), not the straight line.
// Mode 0 with STEADY2 (stencil_mask's high bits, common.hlsl): CUTS, N unmoved where the card's own cut verdict for
// N -> N+1 (cuts.hlsl, t18) says a cut; EDGEMOTION, where every start leaves the picture the edge's motion only where
// N moved that way too (GDFG's FG3e, edgemotion.hlsl), never the held subject's colour in the bottom band.
// Mode 0 with `CMAC_AMD_MUDVISION_TWOSIDED` (twosided.hlsl): GDFG's two-sided test (surface, class, motion) in place
// of the one-sided covered test.
// (No `?:` on calls with out arguments and no return inside loops: HLSL evaluates both sides of `?:`.)

#define MV_DEPTH_TOL 0.1

// `CMAC_AMD_MUDVISION_BACK` (back.hlsl, back.rs): N's backward mask (N-1 against N) at t16, the stash texture's
// size (its used part the stash's share). The steady2 word is stencil_mask's upper half (the classes are 8 bits;
// the root signature has no word left): its bit 0 (MV_S2_BACK) says the mask is bound. A STATIC point (bit 1:
// screen-fixed by N-1 against N) is N's own, unmoved; a landing on a GHOST texel (bit 4: N's colour there moved
// with another surface) is revealed, and the reveal search skips GHOST texels. Unset: 0 everywhere, as before.
#define MV_S2_BACK (1u << 16)
#define MV_BACK_STATIC 1u
#define MV_BACK_GHOST 4u
Texture2D<uint> MvBack : register(t16);
uint mv_back_at(float2 uv) {
    if ((stencil_mask & MV_S2_BACK) == 0u) return 0u;
    uint bw, bh;
    MvBack.GetDimensions(bw, bh);
    int2 q = clamp(int2(floor(saturate(uv) * mv_stash_share() * float2(bw, bh))), int2(0, 0), int2(bw, bh) - 1);
    return MvBack.Load(int3(q, 0)).r;
}
// `CMAC_AMD_MUDVISION_TILES` (slide.rs, tiles.hlsl): N+1's tiles at t17, GDFG's `tiles` (gdfg.hlsl:112-128) over
// N+1's motion and depth as mode 0 reads them: one texel for each 32 x 32 output-pixel tile, xy the largest motion
// of 8 x 8 points of it, zw its farthest surface's motion (backward, N+1 to N, in shares, as `cand`). The steady2
// word is stencil_mask's upper half (the classes are 8 bits; the root signature has no word left): its bit
// MV_S2_TILES says the tiles are bound (mode 0 only). Then mode 0 (GDFG's starts, gdfg.hlsl:391-445) also starts
// from the 3 x 3 tiles' largest motions around x's tile, and where a tile within two moves more than a tile a frame
// from the 5 x 5 ring's too, every start with 6 steps, not 3 (a fast thin limb or wire whose motion no start had:
// missed in N+1, so drawn twice); and the background carried on (nothing landed, or a revealed landing with no N
// point at its depth around) moves by x's tile's farthest surface's motion (GDFG's BACKFILL vb, gdfg.hlsl:636-646),
// not the farthest of the 4 points 8 pixels away (all of them a subject wider than 16 pixels). Unset: as before.
#define MV_S2_TILES (1u << 17)
#define MV_TILE_PX 32.0
Texture2D<float4> MvTiles : register(t17);
bool mv_tiles_on() { return mode == 0u && (stencil_mask & MV_S2_TILES) != 0u; }
// The tile of uv (output pixels / MV_TILE_PX), and a tile's texel (clamped to the grid).
int2 mv_tile_of(float2 uv) { return int2(floor(saturate(uv) * out_size / MV_TILE_PX)); }
float4 mv_tile_at(int2 t) {
    uint tw, th;
    MvTiles.GetDimensions(tw, th);
    return MvTiles.Load(int3(clamp(t, int2(0, 0), int2(tw, th) - 1), 0));
}

float mv_maxc(float3 v) { return max(v.r, max(v.g, v.b)); }

// N's HUD-less picture sampled bicubic at uv (Catmull-Rom from 9 bilinear taps, as the gap frames).
float3 mv_cubic(float2 uv) {
    float2 ts = out_size, sp = uv * ts, p1 = floor(sp - 0.5) + 0.5, f = sp - p1;
    float2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f)), w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    float2 w2 = f * (0.5 + f * (2.0 - 1.5 * f)), w3 = f * f * (-0.5 + 0.5 * f);
    float2 w12 = w1 + w2, p0 = (p1 - 1.0) / ts, p3 = (p1 + 2.0) / ts, p12 = (p1 + w2 / w12) / ts;
    float3 r = MvN.SampleLevel(MvLin, float2(p0.x, p0.y), 0).rgb * w0.x * w0.y + MvN.SampleLevel(MvLin, float2(p12.x, p0.y), 0).rgb * w12.x * w0.y
             + MvN.SampleLevel(MvLin, float2(p3.x, p0.y), 0).rgb * w3.x * w0.y + MvN.SampleLevel(MvLin, float2(p0.x, p12.y), 0).rgb * w0.x * w12.y
             + MvN.SampleLevel(MvLin, float2(p12.x, p12.y), 0).rgb * w12.x * w12.y + MvN.SampleLevel(MvLin, float2(p3.x, p12.y), 0).rgb * w3.x * w12.y
             + MvN.SampleLevel(MvLin, float2(p0.x, p3.y), 0).rgb * w0.x * w3.y + MvN.SampleLevel(MvLin, float2(p12.x, p3.y), 0).rgb * w12.x * w3.y
             + MvN.SampleLevel(MvLin, float2(p3.x, p3.y), 0).rgb * w3.x * w3.y;
    return max(r, 0.0);
}

// N+1's point at uv (its textures read at the render size, the used part): its backward motion in shares
// (motion_scale turns a texel into a UV offset, as `inputs::NextMotion::scale`), and its nearness.
int2 mv_next_px(float2 uv) {
    return clamp(int2(floor(saturate(uv) * render_size)), int2(0, 0), int2(render_size) - 1);
}
// (STEADY's NEXT: N+1's stash, GDFG's nearest of each 3 x 3 at the same texels: its motion N to N+1 turned back, its
// depth as N's stash holds it.)
float2 mv_next_motion(float2 uv) {
    float2 m;
    if (mv_has(MV_FLAG_STEADY_NEXT)) m = -MvNextStash.Load(int3(mv_next_px(uv), 0)).xy;
    else m = MvNextMotion.Load(int3(mv_next_px(uv), 0)).xy * motion_scale;
    if (any(isnan(m)) || any(isinf(m))) m = 0.0;
    return clamp(m, -0.5, 0.5);
}
float mv_next_near(float2 uv) {
    if (mv_has(MV_FLAG_STEADY_NEXT)) {
        float z = MvNextStash.Load(int3(mv_next_px(uv), 0)).z;
        return isnan(z) ? 0.0 : mv_near_stash(z);
    }
    float d = MvNextDepth.Load(int3(mv_next_px(uv), 0)).r;
    return isnan(d) ? 0.0 : mv_near_next(d);
}

// N's own motion at uv toward the slide, a whole step (mode 1: the stash's; mode 2: the camera override's
// for the unclassed world, the stash's for classed surfaces).
float2 mv_own_motion(float2 uv) {
    float4 st = mv_stash_at(uv);
    float2 v = st.xy;
    if (mode == 2u && (mv_class_of(st.w) & MV_STENCIL) == 0u) {
        float4 h = mul(float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, mv_raw_stash(st.z), 1.0), cam_override);
        if (h.w > 1e-6) {
            float2 t = h.xy / h.w;
            v = float2(t.x * 0.5 + 0.5, 0.5 - t.y * 0.5) - uv;
        } else {
            v = 0.0;
        }
    }
    if (any(isnan(v)) || any(isinf(v))) v = 0.0;
    return clamp(v, -0.5, 0.5);
}

// Mode 0, one start v0 (a backward motion in shares): its fixed-point steps (3, or 6 when `wide`), and where it lands
// (within a pixel and a twentieth of the step), the nearer N+1 surface taken (the first of equals kept). For EDGEMOTION:
// any_in set when it stays on the picture, else (be, em) the miss and motion of the start that left it missing least.
void mv_next_start(float2 x, float s, float2 v0, bool wide, inout bool found, inout float bn, inout float2 bq, inout float2 bm,
    inout bool any_in, inout float be, inout float2 em) {
    float2 q = x - s * v0;
    float2 m = mv_next_motion(q);
    [unroll] for (int it = 0; it < 6; it++) {
        if (it < 3 || wide) {
            q = x - s * m;
            m = mv_next_motion(q);
        }
    }
    float e = length((q + s * m - x) * out_size);
    bool inside = all(q >= 0.0) && all(q <= 1.0);
    float n = mv_next_near(q);
    if (inside && e < 1.0 + 0.05 * length(s * m * out_size) && (!found || n > bn)) {
        found = true;
        bn = n;
        bq = q;
        bm = m;
    }
    if (inside) any_in = true;
    else if (e < be) {
        be = e;
        em = m;
    }
}

// Mode 0. True: x lands on an N+1 surface seen in N; src where it was in N, n1 its nearness, land the N+1 point it
// landed on. False: src the revealed point's source (around, or the background carried on); land x when nothing
// landed. landed: a start landed (after DIL), seen in N or not; kept_far: it landed, N had covered it and the search
// found no N point at its depth within 32 pixels (src the background carried on), or (STEADY's SURFACE) only one
// that is not of the landed surface by N's own depth (src that point).
bool mv_find_next(float2 x, out float2 src, out float n1, out float2 land, out bool landed, out bool kept_far) {
    float s = 1.0 - a;
    float2 px = 1.0 / out_size;
    float2 off[4] = { float2(-8.0 * px.x, 0.0), float2(8.0 * px.x, 0.0), float2(0.0, -8.0 * px.y), float2(0.0, 8.0 * px.y) };
    float2 cand[7];
    cand[0] = mv_next_motion(x);
    cand[1] = float2(0.0, 0.0);
    // (N's own motion turned back: where a fast surface came from, beyond the starts around.)
    cand[6] = mv_has(MV_FLAG_STASH) ? -mv_stash_at(x).xy : float2(0.0, 0.0);
    float far = 3.4e38;
    float2 bg = cand[0];
    [unroll] for (int k = 0; k < 4; k++) {
        float2 at = x + off[k];
        cand[k + 2] = mv_next_motion(at);
        float nk = mv_next_near(at);
        if (nk < far) { far = nk; bg = cand[k + 2]; }
    }
    // (TILES: x's tile's farthest surface's motion is the background's; wide where a tile within two moves more than a
    // tile a frame (GDFG's MUD_FRAMEGEN_WIDE_SEARCH).)
    bool tl = mv_tiles_on();
    bool wide = false;
    int2 tc = mv_tile_of(x);
    if (tl) {
        bg = mv_tile_at(tc).zw;
        float big = 0.0;
        [loop] for (int j0 = -2; j0 <= 2; j0++)
            [loop] for (int i0 = -2; i0 <= 2; i0++) big = max(big, length(mv_tile_at(tc + int2(i0, j0)).xy * out_size / MV_TILE_PX));
        wide = big > 1.0;
    }
    bool found = false;
    float bn = -3.4e38;
    float2 bq = x, bm = float2(0.0, 0.0);
    // (EDGEMOTION, edgemotion.hlsl: whether any start stayed on the picture, and the motion of the start that left
    // it missing least, GDFG's `best`.)
    bool any_in = false;
    float be = 3.4e38;
    float2 em = cand[0];
    [unroll] for (int c = 0; c < 7; c++) mv_next_start(x, s, cand[c], wide, found, bn, bq, bm, any_in, be, em);
    // (TILES: the 3 x 3 tiles' largest motions, then (wide) the 5 x 5 ring's; a start within half a render texel of x's
    // own motion or of none adds nothing (GDFG's rule).)
    if (tl) {
        [unroll] for (int tr = 0; tr < 2; tr++)
            [loop] for (int tj = -2; tj <= 2; tj++)
                [loop] for (int ti = -2; ti <= 2; ti++) {
                    bool ring = abs(ti) == 2 || abs(tj) == 2;
                    if (ring == (tr == 1) && (!ring || wide)) {
                        float2 v0 = mv_tile_at(tc + int2(ti, tj)).xy;
                        if (length((v0 - cand[0]) * render_size) >= 0.5 && length(v0 * render_size) >= 0.5)
                            mv_next_start(x, s, v0, wide, found, bn, bq, bm, any_in, be, em);
                    }
                }
    }
    // (STEADY's DIL: onto a thin surface of N+1 around the landing, steady.hlsl.)
    if (mv_has(MV_FLAG_STEADY_DIL)) mv_steady_land(x, s, found, bq, bm, bn);
    // (STEADY's NEEDLE, steady.hlsl: onto a nearer surface N had that x lands on or sits in a jitter puncture of, found
    // around the landing, else (or nothing landed) around where N's own motion at x turned back puts x.)
    if (mv_has(MV_FLAG_STASH) && mv_has(MV_FLAG_STEADY_NEEDLE)) {
        float floor_n = found ? bn : 0.0;
        float2 nq, nm;
        float nn;
        bool got = false;
        if (found) got = mv_steady_needle(x, s, bq, floor_n, nq, nm, nn);
        if (!got) got = mv_steady_needle(x, s, x - s * cand[6], floor_n, nq, nm, nn);
        if (got) {
            found = true;
            bq = nq;
            bm = nm;
            bn = nn;
        }
    }
    landed = found;
    kept_far = false;
    n1 = found ? bn : far;
    land = found ? bq : x;
    // (The background's surface: in N+1 at x - s bg, in N at x + a bg.)
    src = saturate(x + a * bg);
    // (EDGEMOTION: every start left the picture: x carried back by the edge's motion where N moved that way too, else the
    // ground walked to from there, else x; never the held subject above the band. Only with the stash.)
    if (!found && !any_in && mv_has(MV_FLAG_STASH) && mv_has2(MV_STEADY2_EDGEMOTION)) mv_edge_motion(x, em, src);
    // (One exit, no return inside the loops: the compiler kept the fallback's write past such returns.)
    bool seen = false;
    if (found) {
        float2 was = bq + bm;
        // (Covered in N: N's surface there nearer than this one.)
        bool covered = mv_has(MV_FLAG_STASH) && mv_near_stash(mv_stash_at(was).z) > bn * (1.0 + MV_DEPTH_TOL) + 1e-6;
        // (TWOSIDED, twosided.hlsl: GDFG's two-sided test in its place: covered unless the same surface, class and motion.)
        bool by_cam = false;
        if (mv_has(MV_FLAG_STASH) && mv_has2(MV_TWO_ON)) covered = !mv_two_same(bq, bm, bn, was, by_cam);
        // (STEADY's BEHIND: another mover there, nearer by less than the tolerance (a tyre over its road): covered. Not
        // where TWOSIDED's cameras said the landing is N's surface there: a receding ground's motion changes over a frame.)
        bool behind = mv_has(MV_FLAG_STASH) && mv_has(MV_FLAG_STEADY_BEHIND);
        if (!covered && behind && !by_cam && mv_steady_behind(was, bm, bn)) covered = true;
        // (STEADY's GLASS: N's own depth from before the glass, like N+1's, says what N covered.)
        if (covered && mv_has(MV_FLAG_STEADY_GLASS) && mv_steady_glass(was, bm, bn)) covered = false;
        // (STEADY's HALO: covered only by the stash's 3 x 3, its surface moving with the landed one within 15 %.)
        if (covered && mv_has(MV_FLAG_STEADY_HALO) && mv_steady_halo(was, bm, bn)) covered = false;
        // (STEADY's STILL: a nearer surface that moved with the landed one revealed nothing.)
        if (covered && mv_has(MV_FLAG_STEADY_STILL) && mv_steady_still(was, bm)) covered = false;
        // (STEADY's MASKS: what the game's masks call reactive or transparent is never revealed.)
        if (covered && mv_has(MV_FLAG_STEADY_MASKS) && mv_level_of(mv_stash_at(was).w) >= MV_STEADY_MASK_LEVEL - 1e-4) covered = false;
        // (STEADY's REVEAL: a classed nearer surface that moved with the landed one is that mover, receded.)
        if (covered && mv_has(MV_FLAG_STEADY_REVEAL) && mv_steady_same_mover(was, bm, bn)) covered = false;
        // (STEADY's STAY: N's nearer surface still beside the landing in N+1, moving with it: it uncovered nothing.)
        if (covered && mv_has(MV_FLAG_STEADY_STAY) && mv_steady_stay(bq, bm, bn, was)) covered = false;
        // (STEADY's MOTION, last: N's surface at `was` (or a texel around) moved unlike the landing,
        // N's at bq like it: covered. After the rules above, which read the stash at `was` alone: at a subject's edge
        // its 3 x 3 has the ground's motion, and GLASS would let the tailgate through again. Not where TWOSIDED's cameras
        // said the landing is N's surface: its motion test there is the 0.35 rule, as perspective changes the 30 %.)
        if (!covered && !by_cam && mv_has(MV_FLAG_STASH) && mv_has(MV_FLAG_STEADY_MOTION) && mv_steady_motion(bq, bm, bn, was)) covered = true;
        // (BACK's GHOST: N's colour at was moved with another surface than its motion says (a mover's soft edge left
        // with the road's motion): not the landed surface seen there; revealed. Last: nothing above clears it.)
        if (!covered && mv_has(MV_FLAG_STASH) && (mv_back_at(was) & MV_BACK_GHOST) != 0u) covered = true;
        if (!covered) {
            src = was;
            seen = true;
            // (STEADY's PATH: the source moved onto the surface's curved, nearness-timed path; 0 where it does not
            // apply, the source as before. Both samples, as GDFG's offset: N's point and the N+1 landing.)
            if (mv_has(MV_FLAG_STASH) && mv_has(MV_FLAG_STEADY_PATH)) {
                float2 kp = mv_steady_path(was, bm, bn);
                if (any(kp != 0.0)) {
                    src = was + kp;
                    land = bq + kp;
                }
            }
        } else {
            float2 dirs[4] = { float2(-px.x, 0.0), float2(px.x, 0.0), float2(0.0, -px.y), float2(0.0, px.y) };
            bool near_found = false;
            // (STEADY's GAPS: seen through a tiny gap, the nearest N texel at its depth by N's own depth.)
            // (BEHIND's skip is not asked of GAPS' rings: they take a point by N's own depth at the landed depth,
            // and the stash there is the 3 x 3 of the leaves around the gap, another mover: it would veto every gap.)
            if (mv_has(MV_FLAG_STEADY_GAPS)) {
                float2 g;
                if (mv_steady_gaps(bq, bm, bn, was, g)) {
                    src = g;
                    near_found = true;
                }
            }
            bool searched = false;
            // (STEADY's CHASE: first along the landing's own motion line, out from under what covered it.)
            if (!near_found && mv_has(MV_FLAG_STEADY_CHASE)) {
                float2 g;
                // (N's own depth is bound whenever a part that reads it is on: slide.rs drops them all otherwise.)
                bool own = mv_has(MV_FLAG_STEADY_GLASS | MV_FLAG_STEADY_HALO | MV_FLAG_STEADY_GAPS | MV_FLAG_STEADY_SURFACE | MV_FLAG_STEADY_STAY | MV_FLAG_STEADY_NEEDLE);
                if (mv_steady_chase(was, bm, bn, bn * (1.0 + MV_DEPTH_TOL) + 1e-6, behind, own, g)) {
                    src = g;
                    near_found = true;
                    searched = true;
                }
            }
            [unroll] for (int r = 4; r <= 32; r *= 2) {
                [unroll] for (int d = 0; d < 4; d++) {
                    float2 t = was + dirs[d] * float(r);
                    // (BACK's GHOST read nested: HLSL's && does not short-circuit; only for a candidate that passes.)
                    if (!near_found && all(t >= 0.0) && all(t <= 1.0) && mv_near_stash(mv_stash_at(t).z) <= bn * (1.0 + MV_DEPTH_TOL) + 1e-6
                        && !(behind && mv_steady_behind(t, bm, bn)) && mv_steady_ground(t, bm)) {
                        if ((mv_back_at(t) & MV_BACK_GHOST) == 0u) {
                            src = t;
                            near_found = true;
                            searched = true;
                        }
                    }
                }
            }
            kept_far = !near_found;
            // (STEADY's SURFACE: the search's point not of the landed surface by N's own depth is no N point at its
            // depth: kept_far, so a classed point keeps N's own; src stays that point for the rest, as before.)
            if (searched && mv_has(MV_FLAG_STEADY_SURFACE) && !mv_steady_surface(src, bn)) kept_far = true;
        }
    }
    return seen;
}

// Modes 1 and 2. True: x lands on one of N's surfaces carried a ahead; src that point of N.
bool mv_find_own(float2 x, out float2 src) {
    float2 px = 1.0 / out_size;
    float2 off[4] = { float2(-8.0 * px.x, 0.0), float2(8.0 * px.x, 0.0), float2(0.0, -8.0 * px.y), float2(0.0, 8.0 * px.y) };
    float2 cand[6];
    cand[0] = mv_own_motion(x);
    cand[1] = float2(0.0, 0.0);
    [unroll] for (int k = 0; k < 4; k++) cand[k + 2] = mv_own_motion(x + off[k]);
    bool found = false;
    float bn = -3.4e38;
    float2 bq = x;
    [unroll] for (int c = 0; c < 6; c++) {
        float2 q = x - a * cand[c];
        float2 v = mv_own_motion(q);
        [unroll] for (int it = 0; it < 3; it++) {
            q = x - a * v;
            v = mv_own_motion(q);
        }
        float e = length((q + a * v - x) * out_size);
        bool inside = all(q >= 0.0) && all(q <= 1.0);
        float n = mv_near_stash(mv_stash_at(q).z);
        if (inside && e < 1.0 + 0.05 * length(a * v * out_size) && (!found || n > bn)) {
            found = true;
            bn = n;
            bq = q;
        }
    }
    // (None landing: what N hides, uncovered behind something moving: x's own motion steps off it onto what
    // was behind, as the gap frames do; at an edge it stretches the edge.)
    src = found ? bq : saturate(x - a * cand[0]);
    return found;
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void slide(uint3 id : SV_DispatchThreadID) {
    if (any(float2(id.xy) >= out_size)) return;
    int2 p = int2(id.xy);
    int2 last = int2(out_size) - 1;
    float2 x = (float2(p) + 0.5) / out_size;
    float3 fin = max(MvFinal.Load(int3(p, 0)).rgb, 0.0);
    // (CUTS, cuts.hlsl: a cut judged on the card for N -> N+1: N, unmoved, with its HUD.)
    if (mode == 0u && mv_cut()) { MvOut[p] = float4(fin, 1.0); return; }
    float hud = 0.0;
    if (mv_has(MV_FLAG_HUDLESS)) {
        [unroll] for (int hy = -1; hy <= 1; hy++)
            [unroll] for (int hx = -1; hx <= 1; hx++) {
                int2 q = clamp(p + int2(hx, hy), int2(0, 0), last);
                float3 cq = max(MvFinal.Load(int3(q, 0)).rgb, 0.0);
                float3 hq = max(MvN.Load(int3(q, 0)).rgb, 0.0);
                hud = max(hud, smoothstep(ui_tol, ui_tol + 0.04, mv_maxc(abs(cq - hq)) / (mv_maxc(hq) + 0.1)));
            }
    }
    if (hud > 0.999) { MvOut[p] = float4(fin, 1.0); return; }
    float2 xs = mv_has(MV_FLAG_INPUT_CAM) ? mv_input_rotate(x) : x;
    float2 src;
    float n1 = 0.0;
    float2 land = xs;
    // (Not `?:`: HLSL evaluates both sides, and both write src.)
    bool found;
    bool landed = false;
    bool kept_far = false;
    // (BACK's STATIC: screen-fixed by N-1 against N (a panel in the HUD-less picture, the followed car's shadow):
    // N's own point, unmoved; no shadow step on it. Not where the follow moves x: a moving caster's shadow, whose
    // step is its caster's, not none.)
    // (Nested: HLSL's && does not short-circuit; the follow field is read only on a STATIC texel.)
    bool held = false;
    if ((mv_back_at(x) & MV_BACK_STATIC) != 0u) held = all(mv_follow_src(x) == x);
    if (held) {
        found = true;
        landed = true;
        src = x;
    } else if (mode == 0u) found = mv_find_next(xs, src, n1, land, landed, kept_far);
    else {
        found = mv_find_own(xs, src);
        landed = found;
    }
    float2 own_src = src;
    if (!held) src = mv_follow_src(src);
    // (Where the shadow was carried with its caster its colour is already the moved shadow's: no shadow-map
    // change on top, which would darken its leading edge twice and lighten its trailing edge past N's light.)
    bool followed = any(src != own_src);
    float3 c;
    float3 filled;
    if (!found && mv_has(MV_FLAG_FILL) && mv_fill(p, filled)) {
        c = filled;
    } else {
        c = mv_cubic(src);
        if (mv_has(MV_FLAG_STEADY_SHARP)) c = mv_steady_sharp(src, c);
    }
    if (mv_has(MV_FLAG_STASH)) {
        float w = mv_stash_at(x).w;
        float3 own = max(MvN.Load(int3(p, 0)).rgb, 0.0);
        // (STEADY's REVEAL: only where nothing landed, or the landing was revealed with no N point at its depth
        // around; without it, wherever mode 0 did not land and see, a landed revealed point too.)
        bool none = mv_has(MV_FLAG_STEADY_REVEAL) ? (!landed || kept_far) : !found;
        // (STEADY's CLASSMOVE, with REVEAL: N's point carried by its own motion, as slides 0-1, never N unmoved at p.)
        if (none && (mv_class_of(w) & MV_STENCIL) != 0u) {
            if (mv_has(MV_FLAG_STEADY_REVEAL) && mv_has(MV_FLAG_STEADY_CLASSMOVE)) {
                float2 osrc;
                mv_find_own(xs, osrc);
                c = mv_cubic(osrc);
                if (mv_has(MV_FLAG_STEADY_SHARP)) c = mv_steady_sharp(osrc, c);
            } else {
                c = own;
            }
        }
        // (Level 1 of 7 is also what the stash holds with no masks given: only 2 and up pull.)
        // (Not with STEADY's REACT: the gap slides never pull, steady.hlsl.)
        if (!mv_has(MV_FLAG_STEADY_REACT)) c = lerp(c, own, saturate((mv_level_of(w) * 7.0 - 1.0) / 6.0));
    }
    // (The shadow fragment gets the slide's own N+1 landing and N+1's raw depth there; found in mode 0 means
    // landed and not covered, so src is that landing's point in N. Otherwise it finds the landing itself.)
    if (mv_has(MV_FLAG_SHADOW) && !followed && !held) {
        if (found && mode == 0u) c = mv_shadow_adjust_at(c, land, src, mv_has(MV_FLAG_INVERTED) ? n1 : 1.0 - n1);
        else c = mv_shadow_adjust(c, p, 0.0);
    }
    if (mv_has(MV_FLAG_REFLECT)) c = mv_reflect(c, p, src);
    MvOut[p] = float4(lerp(c, fin, hud), 1.0);
}
