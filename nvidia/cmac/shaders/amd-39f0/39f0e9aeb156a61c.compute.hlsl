// 39f0e9aeb156a61c, compute: screen-probe ray activation (adaptive probe placement), AMD cards only.
// Speed plan p05-s3, switch CMAC_AMD_39F0_HAND: built into `amd-39f0/` (and its `heap-2097152/`), never into the
// replacements' own folder, so no other card and no run without the switch reads it.
//
// What it is: our own hand-written form of the translation of this program. It keeps every float op, every
// built-in op and every wave op of the translation in the same data order, with five changes, each exact:
// - X1: the two corner-occupancy trees become one test (any corner in bounds with its bit 29 clear): the same
//   loads, clamped, and the same answer on every path;
// - X2: the lane-clear loop becomes its three stores (for lane < 32 the loop always runs three times; its cap exit
//   is never taken);
// - X3: the pack count is read from LDS again after the main loop instead of carried (nothing writes it there);
// - X4: every descriptor view is made next to its load (the same index gives the same descriptor);
// - X5: table words and root constants are read again at their use (nothing in this dispatch writes them).
// Everything else is the translation's own shape: the 4096 trip caps with their return, the read of slot 2 when
// fewer than 2 slots are packed, the per-lane slot atomic with its return value, every vote.
//
// Assumes one wave32 per group (no barrier anywhere, as the translation): [WaveSize(32)] [numthreads(32, 1, 1)].
//
// Files: p05s3_common.hlsli (bindings, helpers, records), p05s3_pre.hlsli (P0-P7), p05s3_place.hlsli (the two
// attempts), p05s3_cell.hlsli (cascade step and occupancy test), p05s3_tail.hlsli (routing, lane tail, lane clear,
// post-loop part).

#include "p05s3_common.hlsli"

// PIN lever hook (C7 owns main; C5 applies it): the term the retry adds to its decoded table-word addresses. It is 0
// on every reachable trip (g2 <= 4095: the retry loop's cap returns before g2 reaches 4096); with P05S3_PIN 1 the
// addresses depend on the loop counter, so the driver cannot hoist the table loads out of the retry loop.
uint PinTerm(uint g2)
{
#if P05S3_PIN
    return (g2 >> 12u) << 5u;
#else
    return 0u;
#endif
}

#include "p05s3_pre.hlsli"
#include "p05s3_place.hlsli"
#include "p05s3_cell.hlsli"
#include "p05s3_tail.hlsli"

[WaveSize(32)]
[numthreads(32, 1, 1)]
void main(uint3 gid : SV_GroupID, uint flat : SV_GroupIndex)
{
    uint lane = LaneOfTranslation(flat);

    // P0-P3
    Probe p = (Probe)0;
    Setup s = SetupClear(gid, lane, p);
    if (!ProbeValid(p, s, lane))
    {
        return;   // P2: a plain return, nothing after it
    }
    SampleRays(lane, p, s);

    // P4-P7
    History h = GatherHistory(p, s, lane);
    uint budget0 = PackAndBudget(gid, lane, s, h, p);

#if P05S3_STASH >= 1
    StashProbe(p);   // the probe floats through LDS 67.. (bit moves), read again inside the loop
    StashFence();
#endif

    LaneRay ray;
    ray.a = s.ray_a;
    ray.b = s.ray_b;
    ray.c = s.ray_c;
    uint budget = budget0;

    // P8: the main loop runs only for 2 layers or more (otherwise P9 starts from the first budget and base ray).
    if (!(p.layers < 2u))
    {
        LoopState ls;
        ls.guard = 0u;
        ls.layer = 1u;
        ls.budget = budget0;
        P05S3_LOOP for (;;)
        {
            // Header vote: false goes to the lane clear and the latch, not out of the loop.
            if (WaveActiveAllTrue(!(ls.layer >= ls.budget)))
            {
#if P05S3_STASH >= 1
                p = ReloadProbe(p);   // after the header vote (a wave op), so the loads stay in the loop
#endif
                First a = PlaceFirst(gid, p, ls);
                Cell c1;
                uint cs1 = CascadeSelect(a.pos_x, a.pos_y, a.pos_z, a.step_w0, a.step_w1, a.step_w2, c1);
                if (cs1 == CELL_CAP)
                {
                    return;
                }
                bool flag8 = false;
                if (cs1 == CELL_FOUND)
                {
                    flag8 = AnyFreeCorner(c1);
                }
                uint flags = a.flags;
                Candidate cand;
                if (RouteRetry(p, a, ls.budget, flag8, flags))
                {
                    RetryState rs;
                    rs.g2 = 0u;
                    rs.k = 1u;
                    rs.b = ls.budget;
                    P05S3_LOOP for (;;)   // not rotated: place first, vote after
                    {
                        Retry m = PlaceRetry(gid, p, ls, a, rs);
                        Cell c2;
                        uint cs2 = CascadeSelect(m.pos_x, m.pos_y, m.pos_z, m.step_w0, m.step_w1, m.step_w2, c2);
                        if (cs2 == CELL_CAP)
                        {
                            return;
                        }
                        bool flag8r = false;
                        if (cs2 == CELL_FOUND)
                        {
                            flag8r = AnyFreeCorner(c2);
                        }
                        uint b1 = rs.b - 1u;   // made before the vote
                        if (RetryStop(p, rs, m))
                        {
                            cand = FinishRetry(m, b1, flag8r);
#if P05S3_STASH >= 2
                            StashCandidate(cand);
#endif
                            break;
                        }
                        rs.k += 1u;
                        rs.g2 += 1u;
                        if (!(rs.g2 < TRIP_CAP))
                        {
                            return;   // inner cap
                        }
                        rs.b = b1;
                    }
                }
                else
                {
                    cand = FirstCandidate(ls, a, flags);
#if P05S3_STASH >= 2
                    StashCandidate(cand);
#endif
                }
#if P05S3_STASH >= 2
                StashFence();
                cand = ReloadCandidate();   // the attempt join carries no candidate values
#endif
#if P05S3_STASH >= 1 && P05S3_FENCE == 1
                p = ReloadProbe(p);   // FENCE 1: the probe floats read again at the lane-tail seam
#endif
                LaneTail(gid, p, cand, lane, ls, ray);
            }
            LaneClear3(gid, p, ls, lane);
            if (ls.layer + 1u >= p.layers)
            {
                break;
            }
            ls.layer += 1u;
            ls.guard += 1u;
            if (!(ls.guard < TRIP_CAP))
            {
                return;   // outer cap
            }
        }
        budget = ls.budget;
    }

    // X3: the pack count again, from LDS.
    uint n2 = WaveReadLaneFirst(lds[LDS_COUNT]);
#if P05S3_STASH >= 1
    p = ReloadProbe(p);   // the post-loop part reads the probe floats from the stash too
#endif
    PostLoop(gid, p, ray, budget, n2, lane);
}
