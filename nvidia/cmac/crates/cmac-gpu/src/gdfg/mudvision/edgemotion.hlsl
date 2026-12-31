// Mud-Vision's edge motion for slide 2 (`CMAC_AMD_MUDVISION_EDGEMOTION`, STEADY2 bit 9; mode 0 only; the twin's
// `edge_motion`): GDFG's FG3e edge motion of 2026-12-04 (gdfg.hlsl's "every start left the picture" branch). Where
// every start of `mv_find_next` leaves N+1's picture (the road under a chase camera streaming out at the bottom edge,
// past where N+1 can say anything), the point's source in N is x carried back by the motion at the edge, em (the
// start that missed least: GDFG's `best`): x + a em. GDFG takes it only where the other frame moved that way too, at
// least about a third as fast: "the road nearing the camera speeds up, but a car the camera follows, just above the
// band, hardly moves on the screen and would be copied into it". Here: N's stash motion there (STEP-scaled, N-1 to
// N; and the 4 points MV_STEADY_GROUND_REACH pixels around it, the resample's reach) goes the edge's way (-em) within
// about 45 degrees at MV_STEADY_GROUND_SPEED of its speed or more. Where it does not (the source under the held
// subject), the first such point walking from it toward x, a render texel at a time (longer steps past
// MV_STEADY_CHASE_MOST: the whole line), else x itself: the ground at the edge stretched, never the subject's colour.
// An edge motion under a mover's distance (MV_STEADY_CHASE_MOVER render texels) leaves the source as it was: the
// background carried on (`x + a bg`), byte for byte as before.
// (After steady.hlsl: its `mv_steady_ground_one` and constants.)

// The 5 points around t all move the edge's way (-em turned to render texels: g, lg its length).
bool mv_edge_ground(float2 t, float2 g, float lg) {
    float2 o = MV_STEADY_GROUND_REACH / out_size;
    return mv_steady_ground_one(t, g, lg) && mv_steady_ground_one(t + float2(o.x, 0.0), g, lg) && mv_steady_ground_one(t - float2(o.x, 0.0), g, lg)
        && mv_steady_ground_one(t + float2(0.0, o.y), g, lg) && mv_steady_ground_one(t - float2(0.0, o.y), g, lg);
}

// src: the fallback's source (`x + a bg`), changed only as the header says.
void mv_edge_motion(float2 x, float2 em, inout float2 src) {
    float2 mt = em * render_size;
    float l = length(mt);
    if (l <= MV_STEADY_CHASE_MOVER) return;
    float2 g = -mt;
    float2 ub = x + a * em;
    bool got = all(ub >= 0.0) && all(ub <= 1.0) && mv_edge_ground(ub, g, l);
    float2 to = ub;
    if (!got) {
        // (From ub toward x: x - ub = -a em.)
        float2 stp = -mt / l / render_size;
        int most = min((int)floor(a * l + 1e-3), MV_STEADY_CHASE_MOST);
        if (a * l > float(MV_STEADY_CHASE_MOST)) stp *= a * l / float(MV_STEADY_CHASE_MOST);
        [loop] for (int k = 1; k <= most; k++) {
            float2 t = ub + float(k) * stp;
            if (all(t >= 0.0) && all(t <= 1.0) && mv_edge_ground(t, g, l)) {
                to = t;
                got = true;
                break;
            }
        }
    }
    src = got ? to : x;
}
