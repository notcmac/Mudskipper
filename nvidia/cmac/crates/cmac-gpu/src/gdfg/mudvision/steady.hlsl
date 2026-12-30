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
// - FILL (bit 15, the free bit below NEEDLE; with CHASE): the player running in a circle under a turning camera (the
//   user's 12-30 clip 16:37:35, quads 316/364/384): where a limb swung away, every pixel of a row of the revealed band
//   walked to the same first free texel and took it, one texel stretched along the motion line (horizontal stripes, the
//   texel at the limb's edge, often the shirt's or the skin's colour: a second copy of the arm, up to 150 pixels wide on
//   slide 2 at 4K). With this bit, where the band is wide (a |bm| over MV_STEADY_FILL_NARROW render texels; a
//   narrower band keeps the stretch), the edge found by the walk is refined to a sixteenth of a texel (bisection on the
//   same depth test) and the background is taken mirrored about it, MV_STEADY_FILL_MARGIN texels out: src = was +
//   (2 d + margin) along the walk, d the distance to the edge. Each point under the occluder takes a different point
//   past it: the texture kept, moving with the background, and continuous with the background beside the edge (a
//   shifted copy past both exits jumps there by the occluder's width). The mirrored point and one texel to each side
//   of it along the line must pass the walk's own test (the landed depth, not the subject, not BEHIND); else the edge
//   point MV_STEADY_FILL_MARGIN out (clear of the subject's soft edge in N's picture), else the walk's point as before.
//   And a band longer than MV_STEADY_CHASE_MOST texels (the road under a chased pickup in the user's 16:47:27 drive,
//   quad 355, moving about 135 render texels a frame) is walked whole in MV_STEADY_CHASE_MOST longer steps: cut short
//   at 64, the band's far end found no ground, the 4 to 32 pixel search none either, and took `was` carried on, under
//   the car: a copy of the tailgate below it on slide 2 (it matches N shifted down 202 pixels at 4K).
// - HELD (bit 14, the free bit below FILL; t5 as GLASS; with CHASE): the 16:47:27 drive's quad 358, an enlarged copy of
//   the chased pickup's tailgate below it on slide 2 (it matches N at x + a bm exactly). The road just below the
//   bumper lands in N+1, and `was` lies on the tailgate in N; the covered test compares the tailgate's nearness in N
//   with the road's in N+1, but under a chase camera that road came as near as the tailgate or nearer, so neither it nor
//   BEHIND (which also asks the subject to be nearer) called it covered: `was` taken, the tailgate. With this bit a
//   landing moving over MV_STEADY_CHASE_MOVER render texels is covered, whatever the depth order, where N's surface at
//   `was` (the stash) moves off the landed one by BEHIND's limit and is still there in N+1: N+1's nearness at `was`
//   N's own phase-82 nearness there within MV_STEADY_GLASS_TOL, and N+1's motion there the stash's (STEP-scaled) within
//   HALO's tolerance. A subject held on the picture hid it. (A car starting off: N+1 at `was` is the road, another
//   nearness: not held.) Then the walk, the mirror's checks and the 4 to 32 pixel search take a point as the
//   background by motion, not by "not nearer than the landing" (the road just below the bumper is at the bumper's
//   depth): its stash motion off the held subject's (the stash at `was`) by BEHIND's limit. SURFACE is not asked of it:
//   the road's nearness changed over the frame, so the landed surface's depth in N is not bn.
// - RUN (bit 13; with CHASE): the running clip's quads 364/367, a second arm of the shirt's and the skin's colour beside
//   the player on slide 2. The walk took the first ground texel, which may be a hole in the hair or a gap between
//   fingers, one or two texels wide, and the band mirrored (or stretched) the subject's colour about it. With this bit
//   an exit counts only with MV_STEADY_CHASE_RUN ground texels in a row (the exit and the next two, a texel apart), in
//   the bands FILL mirrors (over MV_STEADY_FILL_NARROW texels; a narrow band's run past the first exit put a point
//   beside another thin thing, a needle's colour by it); none with the run, the first exit as before. LIMB's walk is
//   mirrored at any width where its exit lies past the plain walk's reach (one exit stretched over its band is a stripe).
// - LIMB (bit 12; with CHASE): the running clip's quad 387, N's own thigh pasted unmoved over the leg on slide 2. A
//   classed point whose fast landing N had covered, with no ground along the walk (to x and 2 texels on) or in the
//   search, kept N's own point (REVEAL's `!landed || kept_far`). With this bit such a point's walk (a classed x, the
//   landing over MV_STEADY_CHASE_MOVER texels) goes on up to MV_STEADY_LIMB_MOST texels from `was`: the ground past
//   the limb (mirrored with FILL), not N's limb. Slow landings never walk and keep N's own (the big window and the
//   big truck REVEAL was made for).
#define MV_FLAG_STEADY_LIMB (1u << 12)
#define MV_STEADY_LIMB_MOST 64
#define MV_FLAG_STEADY_RUN (1u << 13)
#define MV_STEADY_CHASE_RUN 3
#define MV_FLAG_STEADY_HELD (1u << 14)
#define MV_FLAG_STEADY_FILL (1u << 15)
#define MV_STEADY_FILL_NARROW 3.0
#define MV_STEADY_FILL_MARGIN 1.0
#define MV_STEADY_FILL_REFINE 4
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
// With FILL and a |bm| over MV_STEADY_FILL_NARROW: that point's edge refined, src the background mirrored about it.
// HELD and the walk's: BEHIND's limit for a landing moving bm (max(a render texel, MV_STEADY_BEHIND_SHARE of bm)).
float mv_steady_lim(float2 bm) {
    return max(MV_STEADY_STILL_TEXELS, MV_STEADY_BEHIND_SHARE * length(bm * render_size));
}
// HELD: the landing (bm) moves over MV_STEADY_CHASE_MOVER texels, N's surface at `was` (the stash) moves off it by
// BEHIND's limit, and that surface is still at `was` in N+1: N+1's nearness there N's own phase-82 nearness within
// MV_STEADY_GLASS_TOL, and N+1's motion there the stash's within HALO's tolerance (like with like: N+1's backward
// motion against the stash's forward one, STEP-scaled). A subject held on the picture hid the landing in N.
// (The cheap tests first: a seen landing's own surface at `was` moves with it, and loads nothing more.)
bool mv_steady_held(float2 was, float2 bm) {
    float l = length(bm * render_size);
    if (l <= MV_STEADY_CHASE_MOVER) return false;
    float2 sv = mv_steady_v(mv_stash_at(was));
    if (length((sv + bm) * render_size) <= mv_steady_lim(bm)) return false;
    int2 last = int2(max(render_size, 1.0)) - 1;
    int2 c = clamp(int2(floor(saturate(was) * render_size)), int2(0, 0), last);
    // (slide.hlsl's mv_next_motion at `was`, which comes after this fragment.)
    float2 m1 = MvNextMotion.Load(int3(c, 0)).xy * motion_scale;
    if (any(isnan(m1)) || any(isinf(m1))) m1 = 0.0;
    m1 = clamp(m1, -0.5, 0.5);
    float ns = mv_steady_own_near(was);
    float tol = max(MV_STEADY_STILL_TEXELS, MV_STEADY_HALO_SHARE * l);
    return abs(mv_steady_near_at(c) - ns) <= ns * MV_STEADY_GLASS_TOL + 1e-6 && length((m1 + sv) * render_size) < tol;
}
// HELD: N's surface at t is not the held subject (stash motion sv): its stash motion off sv by BEHIND's limit.
bool mv_steady_off_held(float2 t, float2 sv, float2 bm) {
    return length((mv_steady_v(mv_stash_at(t)) - sv) * render_size) > mv_steady_lim(bm);
}
// (HELD: `held`, the point by motion, off the held subject sv; else by depth as before.)
bool mv_steady_chase_at(float2 t, float2 bm, float bn, float limit, bool behind, bool own, bool held, float2 sv) {
    bool in_pic = all(t >= 0.0) && all(t <= 1.0);
    bool at_depth;
    if (held) at_depth = mv_steady_off_held(t, sv, bm);
    else if (own) at_depth = mv_steady_own_near(t) <= bn * MV_STEADY_NEARER + 1e-6;
    else at_depth = mv_near_stash(mv_stash_at(t).z) <= limit && !(behind && mv_steady_behind(t, bm, bn));
    return in_pic && at_depth;
}
// (LIMB: `limb`, a classed x: the walk goes on to MV_STEADY_LIMB_MOST texels. RUN: an exit only with
// MV_STEADY_CHASE_RUN ground texels in a row.)
bool mv_steady_chase(float2 was, float2 bm, float bn, float limit, bool behind, bool own, bool held, bool limb, out float2 src) {
    src = was;
    float2 mt = bm * render_size;
    float l = length(mt);
    bool got = false;
    int hit = 0;
    float h = 1.0;
    float2 stp = float2(0.0, 0.0);
    bool fill = mv_has(MV_FLAG_STEADY_FILL);
    // (RUN only where FILL mirrors (a band over MV_STEADY_FILL_NARROW texels): a narrow band's run past the first exit
    // takes a point past another thin thing, a needle's colour beside it.)
    bool run = mv_has(MV_FLAG_STEADY_RUN) && fill && a * l > MV_STEADY_FILL_NARROW;
    float2 sv = float2(0.0, 0.0);
    if (held) sv = mv_steady_v(mv_stash_at(was));
    if (l > MV_STEADY_CHASE_MOVER) {
        stp = -mt / l / render_size;
        int need = (int)ceil(a * l) + 2;
        if (limb) need = max(need, MV_STEADY_LIMB_MOST);
        // (FILL: a band longer than MV_STEADY_CHASE_MOST texels walked in MV_STEADY_CHASE_MOST longer steps, all of
        // it: cut short, its far end found nothing and took `was` carried on, the subject itself (a chased car's
        // tailgate pasted below it on slide 2).)
        if (fill && need > MV_STEADY_CHASE_MOST) h = float(need) / float(MV_STEADY_CHASE_MOST);
        int most = min(need, MV_STEADY_CHASE_MOST);
        // (RUN: the first exit kept, taken when no exit along the walk has the run: thin needles a few texels apart.)
        int first = 0;
        [loop] for (int k = 1; k <= most; k++) {
            float2 t = was + (float(k) * h) * stp;
            if (any(t < 0.0) || any(t > 1.0)) break;
            if (mv_steady_chase_at(t, bm, bn, limit, behind, own, held, sv)) {
                if (first == 0) first = k;
                bool whole = true;
                if (run) {
                    [unroll] for (int j = 1; j < MV_STEADY_CHASE_RUN; j++)
                        whole = whole && mv_steady_chase_at(was + (float(k) * h + float(j)) * stp, bm, bn, limit, behind, own, held, sv);
                }
                if (whole) {
                    src = t;
                    got = true;
                    hit = k;
                    break;
                }
            }
        }
        if (!got && first > 0) {
            src = was + (float(first) * h) * stp;
            got = true;
            hit = first;
        }
    }
    // (FILL: the edge between steps hit - 1 (covered) and hit (free) to a sixteenth of a texel, the mirror about it.)
    // (LIMB's walk mirrored at any width where its exit lies past the plain walk's reach (a |bm| + 2): it went past x,
    // and that one exit stretched over a narrow band is a stripe. Within the reach, as before.)
    bool past = limb && float(hit) * h > ceil(a * l) + 2.0;
    if (got && fill && (a * l > MV_STEADY_FILL_NARROW || past)) {
        float lo = float(hit - 1) * h, hi = float(hit) * h;
        [loop] for (int i = 0; i < MV_STEADY_FILL_REFINE + 8; i++) {
            if (hi - lo > 1.0 / 16.0 + 1e-4) {
                float mid = 0.5 * (lo + hi);
                if (mv_steady_chase_at(was + mid * stp, bm, bn, limit, behind, own, held, sv)) hi = mid;
                else lo = mid;
            }
        }
        float2 m = was + (2.0 * hi + MV_STEADY_FILL_MARGIN) * stp;
        float2 e = was + (hi + MV_STEADY_FILL_MARGIN) * stp;
        if (mv_steady_chase_at(m, bm, bn, limit, behind, own, held, sv) && mv_steady_chase_at(m - stp, bm, bn, limit, behind, own, held, sv)
            && mv_steady_chase_at(m + stp, bm, bn, limit, behind, own, held, sv)) src = m;
        else if (mv_steady_chase_at(e, bm, bn, limit, behind, own, held, sv)) src = e;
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
