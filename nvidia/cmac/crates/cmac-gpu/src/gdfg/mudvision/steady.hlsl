// Steady slides (`CMAC_AMD_MUDVISION_STEADY`, steady.rs; research flicker-ghosting-2026-12-30.md). Mode 0 only.
//
// N's GDFG stash holds for each texel the nearest surface of its 3 x 3 (motion and depth), N+1's copies are raw.
// A wire under one render texel wide is in only some of N+1's texels (the jitter moves it), so a slide pixel on
// it landed on the sky, and the covered test (N's dilated wire nearer than N+1's raw sky) sent it to the sky
// 4 to 32 pixels away: the wire in dashes on the slides made with N+1's motion, whole on the real frames.
// - DIL (bit 20): after the landing, N+1's nearest of 3 x 3 around it; when that is nearer (by 2 %), THIN (both
//   texels beside it farther, across or down) and its own motion lands x again (as the starts land), that surface is
//   taken: a wire missed by N+1's raw texels is landed on again, and then N's stash agrees with it. Thick edges and
//   points that found no surface are left as they were (review: dilating every edge dragged a band of background
//   with poles under parallax, and tore the road ahead of fast movers). The re-landing must lie ON the wire: in its
//   texel, or in a one-texel gap of it (the texel past the gap, the other way, as near): a wire's jitter dash. The
//   background beside a wire lands on a texel beside it, with the background past it, and keeps its own landing
//   (review 2 2026-12-30: it was carried at the wire's motion, a halo of up to 2 pixels under parallax that snapped
//   back on the real frames). A texel past the grid's side is farther (a wire on the first or last row or column is
//   thin) and no gap's other side.
// (Bit 21 was first tried for landings judged within a render texel: that took a mover's inside for the pixel just
// past its leading edge at a = 0.75; research note. It is SURFACE's now.)
// - SURFACE (bit 21; t5 as GLASS, and only with REVEAL): a classed covered landing that GLASS, HALO, STILL, MASKS,
//   REVEAL's same mover and GAPS let through takes the reveal search's N point (4 to 32 pixels) only where N's own
//   phase-82 depth there is the landed surface's within MV_STEADY_GLASS_TOL; else that point counts as none at its
//   depth (kept_far) and the classed point keeps N's own, as before REVEAL. In foliage the search lands past the
//   leaves on another surface (the far hills past a bush's edge, the billboard behind a lit canopy, the water past
//   the pond's canopy): one bright or dark pixel of it in the leaves (the slide-2 leaf speckles of the 12-30 build,
//   most where BEHIND calls a back leaf under a swaying front leaf covered). The road the search finds behind a car,
//   a pole or a tyre is at the landed road's depth and still taken. Unclassed points are as before (src the point).
// - STEP (bit 19, the first free bit below DIL; bits 11-19 are not used by common.hlsl or follow.hlsl): the stash
//   motion is N-1 to N, bm N+1 to N: motions over two different frames. At an uneven pace
//   (the title's step N-1 -> N near nothing and N -> N+1 doubled, or the
//   reverse: the flip books' repeat/jump quads) they disagree on every surface, so BEHIND called a receding car's
//   own pixels another mover (covered: the reveal search pasted road into it in bands) and GLASS, HALO, STILL and
//   REVEAL never matched (a guardrail torn). With this bit the stash motion is scaled by the camera's step N -> N+1
//   over N-1 -> N (steady.rs `step_ratio`, sent in cam_override's first word, unused in mode 0) before every motion
//   comparison: like with like. Within 20 % of 1, or unknown, 1 (the bit dropped: as before, byte for byte).
// - REACT (bit 22): no pull of reactive points toward N's unmoved point in mode 0. The gap slides never pull, so
//   water and glass went forward on two slides and back on the third. (No masks reach the stash today, so every
//   point reads level 1 and nothing is pulled either way; kept so the slides agree once they do.)
// - STILL (bit 23): N+1's depth and motion are copied before the water and the glass are drawn, N's stash after:
//   on water N's surface reads nearer than N+1's landing everywhere and the covered test fired over the whole
//   water (N pasted from 4 to 32 pixels away, smears along the shore). A covered landing whose nearer N surface
//   (and N 8 pixels to each side of it) moved with the landed one to within a render texel over the frame, and is
//   of no class, revealed nothing: N there is taken. (A classed mover, or one beside a moving body, is revealed
//   as before.)
// - SHARP (bit 24): the slides were softer than the real frames (water detail -18 to -40 %, the road -16 to -27 %:
//   evidence-water-pics), a crisp-soft-soft-soft beat at the real-frame rate. The resample's softening is given back:
//   what the Catmull-Rom sample has over the bilinear one at the same point, once more, held within the 2 x 2 texels
//   around it (no ringing). At a texel's centre both are the texel, so an unmoved picture is unchanged. The gap
//   slides do the same (gapframe.rs EDGE_EDITS, ext.w bit 4), and only there: with CMAC_AMD_MUDVISION_EDGES=off
//   (the plain gap frame) this bit is not set either (steady.rs `with_edges`).
// - MASKS (bit 25; asked for by name, not on by default): the game's reactive and transparency masks reach N's stash
//   (masks.rs, copied at the upscaler's dispatch). A covered landing whose N point the masks call reactive or
//   transparent (level 2 of 7 or more: water, glass, smoke, drawn over what is behind them) revealed nothing: N there
//   is taken, not N 4 to 32 pixels away.
// - REVEAL (bit 26): a classed point keeps N's own point only where nothing landed (slide.hlsl). mv_find_next's
//   answer is "landed and seen", so a landing N had covered (the background a classed near thing just uncovered:
//   its trailing band) also kept N's unmoved pixel, the thing drawn twice (a doubled crossarm, a copy of a car's
//   rear, stair steps at the render texel). With this bit a landed, revealed point takes the reveal search's N
//   point, as an unclassed one does; one whose search found nothing within 32 pixels (a big window, a big truck)
//   still keeps N's own point, never the background start (research fix-plan-slide2-2026-12-30.md C1). A covered
//   landing whose nearer N surface is classed and moved with the landed one (within a render texel, as STILL) is
//   that surface with its depth changed (a car pulling away, the view backing off a parked car): not revealed, the
//   landing taken (review of C1: the car's rim had road pasted over it). Only within MV_STEADY_SAME_TOL in nearness:
//   the stash motion is N-1 to N and bm N+1 to N, so the motion alone took a car starting off (still N-1 to N, its
//   road still too) for the road it uncovered; one surface's nearness changes little over a frame, the road
//   behind a near thing is farther (review 2 of C1).
// - GLASS (bit 27; t5 bound, else slide.rs drops the bit): the covered test compared N's stash, written after the
//   glass is drawn, with N+1's phase-82 depth, copied before it: a car's window looked covered and took the reveal
//   search (road pasted from 4 to 32 pixels away, or N's unmoved pixel: black, ragged blocks on moving cars' glass).
//   N's own phase-82 depth (copied into its own ring, inputs.rs, leased to each slide that binds it until that
//   slide's list has run, and done on the card; present.rs record_next) is like for like: a landing the stash calls covered that N's own depth does not, whose
//   stash surface moved with the landed one (within a render texel), revealed nothing. The stash's 3 x 3 over a mover's
//   trailing soft edge (another motion) stays covered, so no ghost of that edge (twin: comparing the raw depths alone
//   left a 12 pixel ghost of a fast box's edge). (Fix plan slide 2, C5.)
// - HALO (bit 28; t5 as GLASS): leaves against the sky (the foliage regression of slide 2). A landing covered only
//   by the stash's 3 x 3 (N's own phase-82 depth at `was` saw the landed surface, within MV_STEADY_GLASS_TOL) whose
//   stash surface moved with the landed one within max(1 texel, 0.15 of the landing's motion) revealed nothing: a
//   camera pan that speeds up (stash N-1 to N, bm N+1 to N) differs by more than a texel over a fast pan, and a classed
//   canopy is no STILL, so the sky above a treetop went to the reveal search (the treetop outlined on slide 2). A
//   mover's trailing edge (another motion, by its whole motion) stays covered.
// - GAPS (bit 29; t5 as GLASS): a covered landing seen through a tiny gap (N+1's raw nearness nearer than the
//   landing's by 2 % on both sides of it within 1 to 3 render texels along its motion: leaves over a moving road)
//   takes the nearest render texel of N (itself, then rings of 1, 2, 3 texels, 8 directions) whose own phase-82 depth
//   is the landing's within MV_STEADY_GLASS_TOL, at its centre; else the reveal search as before. The stash's 3 x 3
//   closes such gaps, so the search found no N point at the road's depth and pasted the leaves. A landing that did
//   not move (under 0.5 texel) is no gap of this kind, and a mover's trailing band (as wide as its motion, 4 texels
//   and up) is not tiny.
// - BEHIND (bit 30): the covered test asks N's surface to be nearer by MV_DEPTH_TOL (10 %), but a fast car's tyres and
//   low bodywork are only 0 to 4 % nearer than the road under them: the road the car uncovered landed, read as seen,
//   and took N's tyre there (a dark smear or tear behind the wheels on slides 1 and 2). A landing whose N surface is
//   another mover (its stash motion off the landed one's by more than a render texel and a quarter of the landed
//   motion) and nearer by MV_STEADY_MOVER_NEARER (1 %) is covered too, and the reveal search skips such points (else
//   it took the tyre 4 pixels on). Same motion (a flat road, its own shadow, a car's own pixels): never.
// - ACROSS (bit 31): DIL's re-landing also lies on a thin surface from a texel beside it (across it, or past a
//   diagonal's stair step) within half a render texel of its edge, where N+1's texels missed the surface along its
//   run (a texel either side of it along the run farther): under a texel wide, held only where the jitter
//   put a texel centre on it, while N's 4K picture of it is the soft footprint of every jitter, wider than those
//   texels. Without it that footprint landed on the ground beside the wire: near drop wires and their shadows beaded
//   and dashed on the slides made with N+1's motion, whole on the real frames. A surface whole along its run (a pole,
//   a resolved wire) is resolved: the texel beside it is the wall and keeps its own landing (review 2's halo).
// - STAY (bit 18; t5 as GLASS): a covered landing whose N surface (N's own phase-82 depth at `was`) is still beside
//   it in N+1 (N+1's nearest of the 3 x 3 around the landing that near within MV_STEADY_GLASS_TOL, nearer than the
//   landing) and moves there with the landed one (N+1's motions, within HALO's tolerance) uncovered nothing: N there is taken. A leaf's or a car
//   roof's edge texel that N's jitter put on the leaf and N+1's on the sky behind (still, or panned) was called
//   covered, and HALO (N's own depth on the leaf too), STILL (classed), REVEAL's same mover (another depth) and GAPS
//   (not moving, or no gap) let it through: the reveal search took the sky 4 to 32 pixels away, and REVEAL then kept
//   it on a classed point (bright dots along treetops and car roofs on slide 2, even with the view still). A car
//   starting off (N's stash motion still the road's) moves in N+1 unlike the road it uncovers: still revealed.

// - CHASE (bit 17): a chase camera's subject still on the picture, the ground streaming past it (the user's 12-30
//   drive: the back of the car ghosty, a ring round the player running in a circle; never with the view still). The
//   ground behind the subject's rear lands, and N had the subject there (covered, or BEHIND); GLASS, HALO, STILL,
//   REVEAL's same mover and STAY all ask the stash motion to be the landing's, so none lets it through, and the
//   reveal search's 4 directions at 4 to 32 pixels copied the ground from stepped offsets: about N's own pixel at x,
//   the ground frozen in a band behind the rear. With this bit a covered landing moving a mover's distance (over
//   MV_STEADY_CHASE_MOVER render texels a frame) first walks from `was` toward x along its own motion line (-bm), a
//   render texel at a time up to a |bm| + 2, and takes the first N point at its depth (not BEHIND): the ground
//   stretched out from under the subject, as the gap slides do. None found, the search as before. A still ground
//   (the view still, a car driving off) never walks.
// - NEEDLE (bit 16; t5 as GLASS): thin pine needles over far sand under a pan's parallax (slide 2 of the 13:56 book,
//   quads 598/602: far copies 3.5x the morning's, sand dots between the needles). N+1's raw texel missed a needle
//   (a jitter puncture: N+1 has the needle on both sides of it), so the landing is the sand under it, covered in N
//   (the needle), and since REVEAL a classed point takes the reveal search's sand 4 to 32 pixels away (SURFACE lets it
//   through: the sand is at the landed depth). With this bit, after DIL: a landing whose N+1 texel lies in a hole of
//   1 or 2 texels of a nearer surface (N+1 nearer than it by MV_DEPTH_TOL on both sides along a row, a column or a
//   diagonal, the two sides one surface within the tolerance), where that surface's motion carries x into the hole and
//   N's own phase-82 depth there is that surface's (N had it: the hole is N+1's jitter alone), lands on that surface:
//   N's needle, carried as the needle. A real gap (leaves over a road, a window, sand between needles) moves with the
//   surface and N's own depth sees it too, so it is left as it was; a mover's trailing band has it on one side only.
// - MOTION (bit 15; GDFG's FG3c same-motion check of 2026-12-02, gdfg.hlsl `same_motion`): a landing N saw within
//   the depth band (N's stash at `was` not nearer than bn by MV_DEPTH_TOL; no far bound: the road nearing the camera
//   is 10 to 20 % nearer at the landing than the subject that hid it, the twin's tailgate)
//   whose N surface there moved unlike the landed one (stash motion, STEP-scaled, off -bm by more than 2 render texels
//   and 30 % of the faster), while N's surface at the landing's own place bq moved like it, is covered: under a chase
//   camera the road behind the subject's rear lands as near as the subject's tailgate, and "landed and seen" pasted N's
//   tailgate there (the slide-2 tailgate copy). A landing moving under a mover's distance (the view still) never.
// - GROUND (bit 14; GDFG's FG3e edge-motion guard of 2026-12-04, gdfg.hlsl's 0.35 rule): CHASE's walk and the reveal
//   search take a point only where N's stash motion there (STEP-scaled) goes the landed ground's way (-bm, within
//   about 45 degrees) at 0.35 of its speed or more, for landings moving a mover's distance: depth alone took the held
//   subject's low body, its soft edge (the stash's 3 x 3 ring) and its tailgate. And the walk covers the whole band:
//   past MV_STEADY_CHASE_MOST texels it takes longer steps, at most that many (the cap left deep bands with no ground);
//   up to x, never past it (the road there ran back), and with none by x, x itself at the ground's depth.
// - CLASSMOVE (bit 13; GDFG's classed rule, gdfg.hlsl: a classed surface keeps its own motion): a classed point that
//   did not land and see (REVEAL's none; with REVEAL only) takes N's point carried by its own motion (`mv_find_own`, as slides 0-1),
//   never N's pixel unmoved at p (a revealed limb or car drawn where it used to be).
#define MV_FLAG_STEADY_CLASSMOVE (1u << 13)
#define MV_FLAG_STEADY_GROUND (1u << 14)
#define MV_STEADY_GROUND_SPEED 0.35
#define MV_STEADY_GROUND_COS 0.7
#define MV_STEADY_GROUND_REACH 2.0
#define MV_FLAG_STEADY_MOTION (1u << 15)
#define MV_STEADY_MOTION_TEXELS 2.0
#define MV_STEADY_MOTION_SHARE 0.3
// - PATH (bit 11; GDFG's `path_k` and MUD_FRAMEGEN_PERSPECTIVE, gdfg.hlsl:216-220 and 490-505, as a Mud-Vision copy):
//   a landing seen in N moved linearly in a, from `was` (N) to the landing (N+1). Mud-Vision has the surface's
//   motion N-1 -> N (the stash at `was`, STEP-scaled) and N -> N+1 (-bm) and both nearnesses, so the slide point is
//   put on the surface's path: (1) curved, by GDFG's offset 0.5 (v1 - v0) a (1 - a), only its part ACROSS v1 (a turn;
//   the part along v1 is the pace's or the depth's, and an uneven pace would fake it), at most
//   MV_STEADY_PATH_CURVE render texels; (2) spaced by nearness (a surface nearing the camera speeds up on the
//   screen: at a it is ((1 - a) z0 x0 + a z1 x1) / ((1 - a) z0 + a z1) of the way, z ~ 1 / nearness; N's nearness
//   from N's own phase-82 depth where it is bound, else the stash), at most MV_STEADY_PATH_MOST texels in all. Only
//   where both motions are one surface's (GDFG's same_motion: 2 texels and 30 % of the faster), the landing moves
//   (half a texel), the nearnesses are within MV_STEADY_PATH_RATIO, and 0 < a < 1; the moved source must be the same
//   surface in N's stash (nearness within MV_STEADY_PATH_SURF, same motion), else half the offset, else none (an
//   edge keeps its linear place: no fringe of the other side pulled in). A still view (bm 0), a straight
//   even move at one depth: offset exactly 0, the slide byte for byte as before.
#define MV_FLAG_STEADY_PATH (1u << 11)
#define MV_STEADY_PATH_CURVE 3.0
#define MV_STEADY_PATH_MOST 8.0
#define MV_STEADY_PATH_RATIO 2.0
#define MV_STEADY_PATH_SURF 0.12
#define MV_STEADY_PATH_MIN 0.5
// - NEXT (bit 12; t15, slide.rs drops the bit when it is not bound): N's stash is GDFG's nearest of each 3 x 3, N+1's
//   copies were raw, so a wire, a hair or a needle in only some of N+1's texels was landed past (the sky, the sand),
//   and N's dilated stash there called the landing covered: the reveal search's point 4 to 32 pixels away, dashes and
//   specks on slide 2. With this bit N+1's early motion and depth are stashed by GDFG's own, unchanged stash pass when
//   they are copied (inputs.rs `record_copy`, the same list, so done on the card with the copy), and mode 0's
//   `mv_next_motion` and `mv_next_near` read that stash (its motion turned back to N+1 -> N, its depth as N's stash
//   holds it): landing and covered test like with like. The thin-texel detectors (DIL, ACROSS, NEEDLE, STAY, GAPS) still
//   read N+1's raw texels. (t15 is shadow.hlsl's MvMaskN, declared float4 for both: two declarations of one register
//   do not compile once both are read; slide.rs binds one or the other, never both.) Asked for by name only: every
//   thick edge of N+1 is dilated too, so the road a car uncovered beside a still pole lands on the pole's dilated
//   texel, N's stash there (the pole's 3 x 3) is as near, and N's car is pasted in a band (review 1's), and the road
//   past a drop wire is carried with the wire a texel further (steady.rs, the NEXT tests).
#define MV_FLAG_STEADY_NEXT (1u << 12)
#define MvNextStash MvMaskN
#define MV_FLAG_STEADY_NEEDLE (1u << 16)
#define MV_STEADY_NEEDLE_GAP 2
#define MV_FLAG_STEADY_CHASE (1u << 17)
#define MV_STEADY_CHASE_MOVER 2.0
#define MV_STEADY_CHASE_MOST 64
#define MV_FLAG_STEADY_STAY (1u << 18)
#define MV_FLAG_STEADY_STEP (1u << 19)
#define MV_FLAG_STEADY_DIL (1u << 20)
#define MV_FLAG_STEADY_SURFACE (1u << 21)
#define MV_FLAG_STEADY_REACT (1u << 22)
#define MV_FLAG_STEADY_STILL (1u << 23)
#define MV_FLAG_STEADY_SHARP (1u << 24)
#define MV_FLAG_STEADY_MASKS (1u << 25)
#define MV_FLAG_STEADY_REVEAL (1u << 26)
#define MV_FLAG_STEADY_GLASS (1u << 27)
#define MV_FLAG_STEADY_HALO (1u << 28)
#define MV_FLAG_STEADY_GAPS (1u << 29)
#define MV_FLAG_STEADY_BEHIND (1u << 30)
#define MV_FLAG_STEADY_ACROSS (1u << 31)
// (slide.hlsl's MV_DEPTH_TOL, defined after this fragment.)
#define MV_STEADY_GLASS_TOL 0.1
// (A stash level at or above this, of 7: the game's reactive or transparency mask says water, glass, smoke.)
#define MV_STEADY_MASK_LEVEL (2.0 / 7.0)
#define MV_STEADY_SHARP 1.0
#define MV_STEADY_NEARER 1.02
#define MV_STEADY_STILL_TEXELS 1.0
// (REVEAL's same mover: N's nearness at most this much over the landing's, one surface over one frame.)
#define MV_STEADY_SAME_TOL 0.3
// (HALO's motion tolerance: this share of the landing's motion, at least MV_STEADY_STILL_TEXELS.)
#define MV_STEADY_HALO_SHARE 0.15
// (GAPS: the gap's sides looked for within this many render texels, and the rings around `was` as far; a landing
// moving less than MV_STEADY_GAPS_MIN texels has no direction.)
#define MV_STEADY_GAPS_TEXELS 3
#define MV_STEADY_GAPS_MIN 0.5
// (BEHIND: another mover nearer by this share; its motion off the landed one's by more than this share of it.)
#define MV_STEADY_MOVER_NEARER 0.01
#define MV_STEADY_BEHIND_SHARE 0.25

// STEP: a stash point's motion (N-1 to N) over N's step to N+1 (the camera's step N -> N+1 over N-1 -> N in
// cam_override's first word, mode 0 only), as the motions the comparisons hold it against (bm: N+1 to N). Without
// the bit, the stash's own.
float2 mv_steady_v(float4 st) {
    return mv_has(MV_FLAG_STEADY_STEP) && mode == 0u ? st.xy * cam_override[0][0] : st.xy;
}

// N+1's nearness at render texel t (clamped to the grid).
float mv_steady_near_at(int2 t) {
    int2 last = int2(max(render_size, 1.0)) - 1;
    float d = MvNextDepth.Load(int3(clamp(t, int2(0, 0), last), 0)).r;
    return isnan(d) ? 0.0 : mv_near_next(d);
}

// N+1's nearest texel of the 3 x 3 around uv (the centre first, so a tie keeps it): its nearness, its motion in shares
// in m, the texel in t.
float mv_steady_dil(float2 uv, out float2 m, out int2 t) {
    int2 last = int2(max(render_size, 1.0)) - 1;
    int2 c = clamp(int2(floor(saturate(uv) * render_size)), int2(0, 0), last);
    float bn = mv_steady_near_at(c);
    t = c;
    [unroll] for (int dy = -1; dy <= 1; dy++) {
        [unroll] for (int dx = -1; dx <= 1; dx++) {
            int2 q = clamp(c + int2(dx, dy), int2(0, 0), last);
            float n = mv_steady_near_at(q);
            if (n > bn) { bn = n; t = q; }
        }
    }
    m = MvNextMotion.Load(int3(t, 0)).xy * motion_scale;
    if (any(isnan(m)) || any(isinf(m))) m = 0.0;
    m = clamp(m, -0.5, 0.5);
    return bn;
}

// N+1's nearness at render texel t as a side of a surface: past the grid, farther than anything (-1).
float mv_steady_side(int2 t) {
    int2 size = int2(max(render_size, 1.0));
    if (any(t < int2(0, 0)) || any(t >= size)) return -1.0;
    return mv_steady_near_at(t);
}

// A thin surface at texel t (nearness n): both texels beside it, left and right or above and below, farther by 2 %
// (past the grid's side counts as farther). A wire is; a pole's, a fence's or a car's edge is not (one side of it is
// the same surface).
bool mv_steady_thin(int2 t, float n) {
    float f = n / MV_STEADY_NEARER;
    bool across = mv_steady_side(t - int2(1, 0)) < f && mv_steady_side(t + int2(1, 0)) < f;
    bool down = mv_steady_side(t - int2(0, 1)) < f && mv_steady_side(t + int2(0, 1)) < f;
    return across || down;
}

// ACROSS: q (N+1's uv) within half a render texel of a texel t beside its own (the three toward q's corner: no
// other is that near) as near as n (q's 3 x 3's nearest) within 2 %, where t is thin (both texels beside it on one
// axis farther by 2 %) and N+1's texels missed the surface along its run (a texel either side of t on the other
// axis farther too: under a texel wide, or a diagonal's stair step). A surface whole along its run (a pole, a
// resolved wire) is not. (Not the 3 x 3's first nearest: on a diagonal that is often a stair step away.)
bool mv_steady_across(float2 q, float n) {
    int2 last = int2(max(render_size, 1.0)) - 1;
    float2 p = saturate(q) * render_size;
    int2 c = clamp(int2(floor(p)), int2(0, 0), last);
    int sx = p.x - float(c.x) >= 0.5 ? 1 : -1;
    int sy = p.y - float(c.y) >= 0.5 ? 1 : -1;
    int2 ts[3] = { c + int2(sx, 0), c + int2(0, sy), c + int2(sx, sy) };
    bool on = false;
    [unroll] for (int k = 0; k < 3; k++) {
        int2 t = ts[k];
        float tn = mv_steady_side(t);
        float f = tn / MV_STEADY_NEARER;
        bool l = mv_steady_side(t - int2(1, 0)) < f, r = mv_steady_side(t + int2(1, 0)) < f;
        bool u = mv_steady_side(t - int2(0, 1)) < f, b = mv_steady_side(t + int2(0, 1)) < f;
        bool thin_missed = (l && r && (u || b)) || (u && b && (l || r));
        float2 o = max(max(float2(t) - p, p - float2(t + 1)), 0.0);
        on = on || (tn * MV_STEADY_NEARER >= n && thin_missed && length(o) <= 0.5);
    }
    return on;
}

// The point q (N+1's uv) lies on the surface at texel t (nearness n, of q's 3 x 3): in t, or in a one-texel gap of
// it (the texel on q's other side, away from t, as near within 2 %: a wire's jitter dash), or (ACROSS) within half a
// texel across a surface under a texel wide. Beside it otherwise: no.
bool mv_steady_on(float2 q, int2 t, float n) {
    int2 last = int2(max(render_size, 1.0)) - 1;
    int2 c = clamp(int2(floor(saturate(q) * render_size)), int2(0, 0), last);
    int2 d = t - c;
    if (all(d == int2(0, 0))) return true;
    if (mv_has(MV_FLAG_STEADY_ACROSS) && mv_steady_across(q, n)) return true;
    return mv_steady_side(c - d) * MV_STEADY_NEARER >= n;
}

// DIL: the landing (q, m, nearness n; found or not) moved onto a THIN surface of N+1 within its 3 x 3 (nearer by 2 %)
// where that one lands x too, and on it (`mv_steady_on`). Any other edge keeps its landing, and a point that found
// none keeps the background path (review 2026-12-30: a background band dragged along thick edges, tears ahead of fast
// movers; review 2: the background beside a wire carried at the wire's motion).
void mv_steady_land(float2 x, float s, inout bool found, inout float2 q, inout float2 m, inout float n) {
    float2 dm;
    int2 dt;
    float dn = mv_steady_dil(found ? q : x, dm, dt);
    if ((!found || dn > n * MV_STEADY_NEARER + 1e-6) && mv_steady_thin(dt, dn)) {
        float2 q2 = x - s * dm;
        float2 dm2;
        int2 dt2;
        float dn2 = mv_steady_dil(q2, dm2, dt2);
        float e = length((q2 + s * dm2 - x) * out_size);
        bool inside = all(q2 >= 0.0) && all(q2 <= 1.0);
        bool landed = inside && e < 1.0 + 0.05 * length(s * dm2 * out_size);
        if (landed && (!found || dn2 > n * MV_STEADY_NEARER + 1e-6) && mv_steady_on(q2, dt2, dn2)) {
            found = true;
            q = q2;
            m = dm2;
            n = dn2;
        }
    }
}
// N's own phase-82 nearness at uv (t5: copied as N+1's is, before the glass and the water; N's render grid).
float mv_steady_own_near(float2 uv) {
    int2 last = int2(max(render_size, 1.0)) - 1;
    float d = MvDepthN.Load(int3(clamp(int2(floor(saturate(uv) * render_size)), int2(0, 0), last), 0)).r;
    return isnan(d) ? 0.0 : mv_near_next(d);
}
// GLASS: a landing N's stash calls covered at `was` that N's own phase-82 depth there does not (not nearer than the
// landing's bn by the tolerance), where the stash's nearer surface moved with the landed one (bm, N+1's backward
// motion) to within a render texel: drawn after phase 82 on the same mover (its glass), nothing N covered. A nearer
// surface of another motion is the stash's 3 x 3 over a mover's edge (its soft edge left behind): covered, as before.
bool mv_steady_glass(float2 was, float2 bm, float bn) {
    float2 d = (mv_steady_v(mv_stash_at(was)) + bm) * render_size;
    return mv_steady_own_near(was) <= bn * (1.0 + MV_STEADY_GLASS_TOL) + 1e-6 && length(d) < MV_STEADY_STILL_TEXELS;
}
// N's own phase-82 nearness at render texel t (clamped).
float mv_steady_own_near_at(int2 t) {
    int2 last = int2(max(render_size, 1.0)) - 1;
    float d = MvDepthN.Load(int3(clamp(t, int2(0, 0), last), 0)).r;
    return isnan(d) ? 0.0 : mv_near_next(d);
}
// NEEDLE: N+1's nearest of the 3 x 3 around `anchor` (the landing, or where N's own motion at x turned back puts x),
// nearer than the landing (`floor`) by MV_STEADY_GLASS_TOL: carried by its motion, x lands on it (no start had its
// motion), or is in a puncture of it (a farther texel with that surface on both sides along a row, a column or a
// diagonal within 1 to MV_STEADY_NEEDLE_GAP texels, a hole at most that long); and N's own phase-82 depth where that
// puts x in N is that surface's within the tolerance (N had it: the hole is N+1's jitter, not a gap that moved with
// the surface). True: q, m, n that landing.
bool mv_steady_needle(float2 x, float s, float2 anchor, float floor_n, out float2 q, out float2 m, out float n) {
    int2 t;
    float2 dm;
    float dn = mv_steady_dil(anchor, dm, t);
    float2 q2 = x - s * dm;
    q = q2;
    m = dm;
    n = dn;
    int2 last = int2(max(render_size, 1.0)) - 1;
    int2 c = clamp(int2(floor(saturate(q2) * render_size)), int2(0, 0), last);
    float tol = dn * MV_STEADY_GLASS_TOL + 1e-6;
    float nc = mv_steady_near_at(c);
    // (On it: that texel the surface, and its motion lands x as the starts land.)
    // (slide.hlsl's mv_next_motion at q2, which comes after this fragment.)
    float2 m2 = MvNextMotion.Load(int3(c, 0)).xy * motion_scale;
    if (any(isnan(m2)) || any(isinf(m2))) m2 = 0.0;
    m2 = clamp(m2, -0.5, 0.5);
    float e = length((q2 + s * m2 - x) * out_size);
    bool on = abs(nc - dn) <= tol && e < 1.0 + 0.05 * length(s * m2 * out_size);
    // (In a hole of it.)
    bool hole = false;
    if (nc * (1.0 + MV_STEADY_GLASS_TOL) < dn) {
        int2 dirs[4] = { int2(1, 0), int2(0, 1), int2(1, 1), int2(1, -1) };
        [unroll] for (int d = 0; d < 4; d++) {
            // (The first texel of the surface each way.)
            int kp = 0, km = 0;
            [unroll] for (int k = MV_STEADY_NEEDLE_GAP; k >= 1; k--) {
                if (abs(mv_steady_side(c + dirs[d] * k) - dn) <= tol) kp = k;
                if (abs(mv_steady_side(c - dirs[d] * k) - dn) <= tol) km = k;
            }
            hole = hole || (kp > 0 && km > 0 && kp + km - 1 <= MV_STEADY_NEEDLE_GAP);
        }
    }
    bool inside = all(q2 >= 0.0) && all(q2 <= 1.0);
    return dn > floor_n * (1.0 + MV_STEADY_GLASS_TOL) + 1e-6 && inside && (on || hole) && abs(mv_steady_own_near(q2 + dm) - dn) <= tol;
}
// HALO: N's own depth at `was` saw the landed surface (bn), and the stash's nearer surface there moved with the landed
// one (bm) within max(a render texel, MV_STEADY_HALO_SHARE of bm): only the stash's 3 x 3 covered it.
bool mv_steady_halo(float2 was, float2 bm, float bn) {
    float2 d = (mv_steady_v(mv_stash_at(was)) + bm) * render_size;
    float tol = max(MV_STEADY_STILL_TEXELS, MV_STEADY_HALO_SHARE * length(bm * render_size));
    return mv_steady_own_near(was) <= bn * (1.0 + MV_STEADY_GLASS_TOL) + 1e-6 && length(d) < tol;
}
// SURFACE: N's own phase-82 nearness at uv t is the landed surface's (bn) within MV_STEADY_GLASS_TOL.
bool mv_steady_surface(float2 t, float bn) {
    return abs(mv_steady_own_near(t) - bn) <= bn * MV_STEADY_GLASS_TOL + 1e-6;
}
// GAPS: the landing bq (motion bm, nearness bn) in a tiny gap of N+1: a texel nearer than bn by 2 % on both sides of it
// within 1 to MV_STEADY_GAPS_TEXELS render texels along its motion. Then src the centre of the nearest render texel of
// N around `was` (its own, then rings of 1 to 3, 8 directions) whose own depth is bn's within MV_STEADY_GLASS_TOL, and
// true; else false (src `was`).
bool mv_steady_gaps(float2 bq, float2 bm, float bn, float2 was, out float2 src) {
    src = was;
    float2 mt = bm * render_size;
    float l = length(mt);
    bool tiny = false;
    if (l >= MV_STEADY_GAPS_MIN) {
        float2 dir = mt / l;
        float2 c = saturate(bq) * render_size;
        float f = bn * MV_STEADY_NEARER + 1e-6;
        bool plus = false;
        bool minus = false;
        [unroll] for (int k = 1; k <= MV_STEADY_GAPS_TEXELS; k++) {
            plus = plus || mv_steady_side(int2(floor(c + dir * float(k)))) > f;
            minus = minus || mv_steady_side(int2(floor(c - dir * float(k)))) > f;
        }
        tiny = plus && minus;
    }
    bool got = false;
    if (tiny) {
        int2 size = int2(max(render_size, 1.0));
        int2 w = clamp(int2(floor(saturate(was) * render_size)), int2(0, 0), size - 1);
        float tol = bn * MV_STEADY_GLASS_TOL + 1e-6;
        int2 t = w;
        got = abs(mv_steady_own_near_at(w) - bn) <= tol;
        int2 dirs[8] = { int2(-1, 0), int2(1, 0), int2(0, -1), int2(0, 1), int2(-1, -1), int2(1, -1), int2(-1, 1), int2(1, 1) };
        [unroll] for (int r = 1; r <= MV_STEADY_GAPS_TEXELS; r++) {
            [unroll] for (int d = 0; d < 8; d++) {
                int2 q = w + dirs[d] * r;
                if (!got && all(q >= int2(0, 0)) && all(q < size) && abs(mv_steady_own_near_at(q) - bn) <= tol) {
                    t = q;
                    got = true;
                }
            }
        }
        if (got) src = (float2(t) + 0.5) / render_size;
    }
    return got;
}
// REVEAL: N's nearer surface at `was` is classed and moved with the landed one (bm, N+1's backward motion) to within
// a render texel over the frame, and N's nearness there within MV_STEADY_SAME_TOL of the landing's (bn): the same
// mover, nearer in N (it receded), nothing it covered.
bool mv_steady_same_mover(float2 was, float2 bm, float bn) {
    float4 st = mv_stash_at(was);
    return (mv_class_of(st.w) & stencil_mask) != 0u && length((mv_steady_v(st) + bm) * render_size) < MV_STEADY_STILL_TEXELS
        && mv_near_stash(st.z) <= bn * (1.0 + MV_STEADY_SAME_TOL) + 1e-6;
}
// BEHIND: N's surface at t is another mover than the landed one (bm, N+1's backward motion; bn its nearness): its
// stash motion off bm by more than a render texel and a quarter of bm, and nearer by MV_STEADY_MOVER_NEARER.
bool mv_steady_behind(float2 t, float2 bm, float bn) {
    float4 st = mv_stash_at(t);
    float lim = max(MV_STEADY_STILL_TEXELS, MV_STEADY_BEHIND_SHARE * length(bm * render_size));
    return mv_near_stash(st.z) > bn * (1.0 + MV_STEADY_MOVER_NEARER) + 1e-6 && length((mv_steady_v(st) + bm) * render_size) > lim;
}
// CHASE: from `was` toward x (along -bm), a render texel at a time up to a |bm| + 2 (bm over a mover's distance), the
// first N point at the landing's depth: with N's own phase-82 depth held (`own`), that depth not nearer than bn by
// MV_STEADY_NEARER (the stash's 3 x 3 ring of the subject is ground there: the ground stretched from the subject's
// own edge, not two texels on; a tyre 3 % nearer is no ground); else the stash's nearness within `limit` (the
// covered test's) and, with `behind`, not BEHIND's other mover. True and src that point; else false (src `was`).
// GROUND: N's stash motion at t (STEP-scaled, N-1 to N) goes g's way (-bm turned, render texels) within about 45
// degrees, at MV_STEADY_GROUND_SPEED of its speed or more (GDFG's edge-motion guard).
bool mv_steady_ground_one(float2 t, float2 g, float lg) {
    float2 v = mv_steady_v(mv_stash_at(t)) * render_size;
    float lv = length(v);
    return dot(v, g) > MV_STEADY_GROUND_COS * lv * lg && lv >= MV_STEADY_GROUND_SPEED * lg;
}
// GROUND: the point t and the 4 points MV_STEADY_GROUND_REACH output pixels around it (the resample's reach: the
// stash's 3 x 3 can give a subject's edge texel the ground's motion, and the picture's soft edge lies a texel past the
// depth's) all move the landed ground's way. True for a landing moving under a mover's distance, or with the bit off
// (as before).
bool mv_steady_ground(float2 t, float2 bm) {
    float2 g = -bm * render_size;
    float lg = length(g);
    if (!mv_has(MV_FLAG_STEADY_GROUND) || lg <= MV_STEADY_CHASE_MOVER) return true;
    float2 o = MV_STEADY_GROUND_REACH / out_size;
    return mv_steady_ground_one(t, g, lg) && mv_steady_ground_one(t + float2(o.x, 0.0), g, lg) && mv_steady_ground_one(t - float2(o.x, 0.0), g, lg)
        && mv_steady_ground_one(t + float2(0.0, o.y), g, lg) && mv_steady_ground_one(t - float2(0.0, o.y), g, lg);
}
// MOTION: GDFG's same motion (within MV_STEADY_MOTION_TEXELS render texels and MV_STEADY_MOTION_SHARE of the faster)
// of N's stash motion at t (STEP-scaled) and the landed one's (-bm).
bool mv_steady_same_motion(float2 t, float2 bm) {
    float2 v = mv_steady_v(mv_stash_at(t)) * render_size, g = -bm * render_size;
    return length(v - g) <= MV_STEADY_MOTION_TEXELS + MV_STEADY_MOTION_SHARE * max(length(v), length(g));
}
// PATH: GDFG's same_motion (gdfg.hlsl:288-290) on render texels: two motions in shares within 2 texels and 30 % of the
// faster.
bool mv_steady_motions_same(float2 u, float2 v) {
    float2 ur = u * render_size, vr = v * render_size;
    return length(ur - vr) <= 2.0 + 0.3 * max(length(ur), length(vr));
}
// NEXT's own texel (MOTION, as PATH's): without STEADY's NEXT true; with it bm and bn are N+1's stash, the nearest of
// each 3 x 3, so on a rim the dilation added they are a neighbour's: true only where N+1's raw texel at bq is the
// landed surface (nearness within MV_STEADY_PATH_SURF, the same motion).
bool mv_steady_next_own(float2 bq, float2 bm, float bn) {
    if (!mv_has(MV_FLAG_STEADY_NEXT)) return true;
    int2 last = int2(max(render_size, 1.0)) - 1;
    int2 t = clamp(int2(floor(saturate(bq) * render_size)), int2(0, 0), last);
    float rn = mv_steady_near_at(t);
    float2 rm = MvNextMotion.Load(int3(t, 0)).xy * motion_scale;
    if (any(isnan(rm)) || any(isinf(rm))) rm = 0.0;
    rm = clamp(rm, -0.5, 0.5);
    return abs(rn - bn) <= MV_STEADY_PATH_SURF * max(rn, bn) + 1e-7 && mv_steady_motions_same(rm, bm);
}
// MOTION: the landing (bq, bm, bn) N saw at `was` (not nearer than it by MV_DEPTH_TOL: the caller's verdict) is
// covered after all: it moves a mover's distance, N's surface at
// `was` or a render texel around it (GDFG's 4 around: the stash's 3 x 3 gives an edge texel the other side's motion)
// moved unlike it, and N's surface at bq like it (the motion field there is the ground's, `was` another thing).
bool mv_steady_motion(float2 bq, float2 bm, float bn, float2 was) {
    if (length(bm * render_size) <= MV_STEADY_CHASE_MOVER) return false;
    // (With STEADY's NEXT: only on N+1's own texel, not a rim its stash's dilation added.)
    if (!mv_steady_next_own(bq, bm, bn)) return false;
    float2 o = 1.0 / render_size;
    bool same = mv_steady_same_motion(was, bm) && mv_steady_same_motion(was + float2(o.x, 0.0), bm) && mv_steady_same_motion(was - float2(o.x, 0.0), bm)
        && mv_steady_same_motion(was + float2(0.0, o.y), bm) && mv_steady_same_motion(was - float2(0.0, o.y), bm);
    return !same && mv_steady_same_motion(bq, bm);
}
// CHASE's depth test at t (as `mv_steady_chase` below).
bool mv_steady_chase_depth(float2 t, float2 bm, float bn, float limit, bool behind, bool own) {
    return own ? mv_steady_own_near(t) <= bn * MV_STEADY_NEARER + 1e-6
               : mv_near_stash(mv_stash_at(t).z) <= limit && !(behind && mv_steady_behind(t, bm, bn));
}
bool mv_steady_chase(float2 was, float2 bm, float bn, float limit, bool behind, bool own, out float2 src) {
    src = was;
    float2 mt = bm * render_size;
    float l = length(mt);
    bool got = false;
    if (l > MV_STEADY_CHASE_MOVER) {
        float2 stp = -mt / l / render_size;
        bool ground = mv_has(MV_FLAG_STEADY_GROUND);
        int most = min((int)ceil(a * l) + 2, MV_STEADY_CHASE_MOST);
        // (GROUND: up to x, never past it (the road there ran back); past the most, longer steps over the whole band.)
        if (ground) {
            most = min((int)floor(a * l + 1e-3), MV_STEADY_CHASE_MOST);
            if (a * l > float(MV_STEADY_CHASE_MOST)) stp *= a * l / float(MV_STEADY_CHASE_MOST);
        }
        [loop] for (int k = 1; k <= most; k++) {
            float2 t = was + float(k) * stp;
            if (any(t < 0.0) || any(t > 1.0)) break;
            if (mv_steady_chase_depth(t, bm, bn, limit, behind, own) && mv_steady_ground(t, bm)) {
                src = t;
                got = true;
                break;
            }
        }
        // (GROUND: none moving the ground's way by x, x itself at the ground's depth: the subject's soft edge beside
        // it, there in N+1 too, as the walk took it before.)
        float2 x = was - a * bm;
        if (ground && !got && all(x >= 0.0) && all(x <= 1.0) && mv_steady_chase_depth(x, bm, bn, limit, behind, own)) {
            src = x;
            got = true;
        }
    }
    return got;
}
// STAY: N+1's nearest of the 3 x 3 around the landing bq is nearer than the landing (bn) by MV_STEADY_GLASS_TOL, is
// N's own surface at `was` by N's own phase-82 nearness (within MV_STEADY_GLASS_TOL; not the stash's, the nearest of
// its 3 x 3, which can be a pole beside where a car was), and moves with the landed one (bm) within max(a render texel,
// MV_STEADY_HALO_SHARE of bm): N+1's motions both, like with like.
bool mv_steady_stay(float2 bq, float2 bm, float bn, float2 was) {
    float2 dm;
    int2 dt;
    float dn = mv_steady_dil(bq, dm, dt);
    float ns = mv_steady_own_near(was);
    float tol = max(MV_STEADY_STILL_TEXELS, MV_STEADY_HALO_SHARE * length(bm * render_size));
    return dn > bn * (1.0 + MV_STEADY_GLASS_TOL) + 1e-6 && abs(dn - ns) <= ns * MV_STEADY_GLASS_TOL + 1e-6
        && length((dm - bm) * render_size) < tol;
}
// STILL: N's nearer surface at `was` and 8 output pixels to each side moved with the landed one (bm, N+1's backward
// motion) to within a render texel over the frame, and is of no class.
bool mv_steady_still(float2 was, float2 bm) {
    if ((mv_class_of(mv_stash_at(was).w) & stencil_mask) != 0u) return false;
    float2 px = 1.0 / out_size;
    float2 pts[5] = { was, was - float2(8.0 * px.x, 0.0), was + float2(8.0 * px.x, 0.0), was - float2(0.0, 8.0 * px.y), was + float2(0.0, 8.0 * px.y) };
    bool still = true;
    [unroll] for (int k = 0; k < 5; k++) {
        float2 d = (mv_steady_v(mv_stash_at(pts[k])) + bm) * render_size;
        still = still && length(d) < MV_STEADY_STILL_TEXELS;
    }
    return still;
}
// SHARP: c (N's Catmull-Rom sample at uv) with the resample's softening given back, within the 2 x 2 texels of N around
// uv.
float3 mv_steady_sharp(float2 uv, float3 c) {
    float3 b = max(MvN.SampleLevel(MvLin, uv, 0).rgb, 0.0);
    int2 last = int2(out_size) - 1;
    int2 i0 = int2(floor(uv * out_size - 0.5));
    float3 t00 = max(MvN.Load(int3(clamp(i0, int2(0, 0), last), 0)).rgb, 0.0);
    float3 t10 = max(MvN.Load(int3(clamp(i0 + int2(1, 0), int2(0, 0), last), 0)).rgb, 0.0);
    float3 t01 = max(MvN.Load(int3(clamp(i0 + int2(0, 1), int2(0, 0), last), 0)).rgb, 0.0);
    float3 t11 = max(MvN.Load(int3(clamp(i0 + int2(1, 1), int2(0, 0), last), 0)).rgb, 0.0);
    float3 lo = min(min(t00, t10), min(t01, t11)), hi = max(max(t00, t10), max(t01, t11));
    return clamp(c + MV_STEADY_SHARP * (c - b), lo, hi);
}
// PATH: the stash point at uv the same surface as st (N's stash at `was`, nearness ns): on the picture, its nearness
// within MV_STEADY_PATH_SURF, its motion GDFG's same.
bool mv_steady_path_on(float2 uv, float4 st, float ns) {
    float4 sq = mv_stash_at(uv);
    float nq = mv_near_stash(sq.z);
    return all(uv >= 0.0) && all(uv <= 1.0) && abs(nq - ns) <= MV_STEADY_PATH_SURF * max(nq, ns) + 1e-7
        && mv_steady_motions_same(sq.xy, st.xy);
}
// PATH: the offset (shares) of the source of a landing seen in N at `was` (bm N+1's backward motion there, bn its
// nearness): the curve across the motion and the nearness timing, held on the surface; 0 where it does not apply.
float2 mv_steady_path(float2 was, float2 bm, float bn) {
    float2 kp = float2(0.0, 0.0);
    float4 st = mv_stash_at(was);
    float2 v1 = -bm;
    float2 u0 = mv_steady_v(st);
    float2 vr = v1 * render_size;
    float lv = length(vr);
    // (With STEADY's NEXT, bm and bn are N+1's stash, the nearest of each 3 x 3: on a rim the dilation added they are
    // a neighbour's. PATH only where N+1's raw texel at the landing is that surface, nearness and motion.)
    bool mv_own = true;
    if (mv_has(MV_FLAG_STEADY_NEXT)) {
        int2 last = int2(max(render_size, 1.0)) - 1;
        int2 t = clamp(int2(floor(saturate(was - bm) * render_size)), int2(0, 0), last);
        float rn = mv_steady_near_at(t);
        float2 rm = MvNextMotion.Load(int3(t, 0)).xy * motion_scale;
        if (any(isnan(rm)) || any(isinf(rm))) rm = 0.0;
        rm = clamp(rm, -0.5, 0.5);
        mv_own = abs(rn - bn) <= MV_STEADY_PATH_SURF * max(rn, bn) + 1e-7 && mv_steady_motions_same(rm, bm);
    }
    if (mv_own && a > 0.0 && a < 1.0 && lv >= MV_STEADY_PATH_MIN && mv_steady_motions_same(u0, v1)) {
        float t = a * (1.0 - a);
        // (The curve: GDFG's path_k, its part across v1.)
        float2 dir = vr / lv;
        float2 dr = 0.5 * (v1 - u0) * render_size;
        float2 kr = (dr - dot(dr, dir) * dir) * t;
        float lk = length(kr);
        if (lk > MV_STEADY_PATH_CURVE) kr *= MV_STEADY_PATH_CURVE / lk;
        // (The timing: N's weight (1 - a) n1 / ((1 - a) n1 + a n0) in place of 1 - a, as an offset along v1.)
        bool own = mv_has(MV_FLAG_STEADY_GLASS | MV_FLAG_STEADY_HALO | MV_FLAG_STEADY_GAPS | MV_FLAG_STEADY_SURFACE | MV_FLAG_STEADY_STAY | MV_FLAG_STEADY_NEEDLE);
        float n0 = own ? mv_steady_own_near(was) : mv_near_stash(st.z);
        float n1 = bn;
        if (n0 > 0.0 && n1 > 0.0 && max(n0, n1) <= MV_STEADY_PATH_RATIO * min(n0, n1)) {
            kr += t * (n1 - n0) / ((1.0 - a) * n1 + a * n0) * vr;
        }
        float lt = length(kr);
        if (lt > MV_STEADY_PATH_MOST) kr *= MV_STEADY_PATH_MOST / lt;
        float2 k = kr / render_size;
        if (any(k != 0.0)) {
            float ns = mv_near_stash(st.z);
            if (mv_steady_path_on(was + k, st, ns)) kp = k;
            else if (mv_steady_path_on(was + 0.5 * k, st, ns)) kp = 0.5 * k;
        }
    }
    return kp;
}
