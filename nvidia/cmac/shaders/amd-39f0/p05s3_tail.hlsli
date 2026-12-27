// p05s3_tail.hlsli - the routing, the lane tail, the lane clear and the post-loop part of the hand program for
// 39f0e9aeb156a61c. Our own code. Each unit replaces only the body between its BEGIN / END markers (U0 wrote stubs
// with the final signatures; LaneClear3 is U0's draft of X2 for C7 to check against R7).
#ifndef P05S3_TAIL_HLSLI
#define P05S3_TAIL_HLSLI
#include "p05s3_common.hlsli"

// ==== BEGIN C7: RouteRetry, FirstCandidate, RetryStop, FinishRetry, LaneTail, LaneClear3 ========================
// C7 (spine): the routing between the two attempts, the retry stop and its candidate, the lane tail and the lane
// clear. Same float ops and votes as the translation in the same data order; integer steps may be rewritten by dxc
// (exact). Every float local is `precise`, every float compare a `precise bool`.

// ---- lane values made again from the lane (the translation makes them once at the start; dxc merges them) ----
uint LaneRev(uint lane) { return reversebits(lane); }
float LaneJitter(uint lane)
{
    precise float f = (float)lane;
    precise float h = 0.5f + f;
    precise float j = 0.03125f * h;
    return j;
}

// The probe row of the current layer: layer * probes-per-layer + this group's probe.
uint LayerRow(uint3 gid, Probe p, LoopState ls) { return p.stride * ls.layer + ProbeIndex(gid); }

// ---- the accept test of an attempt: facing (normal . probe normal > 0.7) and near (relative depth gap < 0.15) ----
// Shared parts as the translation writes them; the two callers keep their own budget test and vote.
struct AcceptParts
{
    bool flat;   // not facing: !(0.7 < n . pn)
    bool far_;   // not near: !(0.15 > saturate(|probe depth - depth| / max(1e-4, depth)))
};

// R4 (%7610): after the first attempt's cell test. Votes as the translation: every lane low score -> the accept
// test; every lane "budget left, facing, near" -> the retry loop (true). Otherwise the first attempt is accepted.
// `flags` comes in as the attempt's flags and leaves as the flags at the attempt join (| 8 when a corner is free).
bool RouteRetry(Probe p, First a, uint budget, bool flag8, inout uint flags)
{
    flags = a.flags | select(flag8, 8u, 0u);
    if (!WaveActiveAllTrue(p.low_score))
    {
        return false;
    }
    precise float d = asfloat(a.a40);
    precise float dm = max(asfloat(0x38D1B717u), d);    // 1e-4
    precise float mx = p.nrm_x * a.a32;
    precise float dd = asfloat(p.rec_w1) - d;
    bool spent = 1 > (int)budget;
    precise float inv = 1.0f / dm;
    precise float my = p.nrm_y * a.a30;
    precise float s1 = my + mx;
    precise float mz = p.nrm_z * a.a29;
    precise float dot3 = mz + s1;
    precise float ad = abs(dd);
    precise float rel = ad * inv;
    precise float sat = saturate(rel);
    precise bool flat = !(asfloat(0x3F333333u) < dot3);   // 0.7
    precise bool far_ = !(asfloat(0x3E19999Au) > sat);    // 0.15
    bool go = and(!far_, and(!flat, !spent));
    return WaveActiveAllTrue(go);
}

// The candidate of an accepted first attempt (the attempt join's first-attempt arm, phis %13357..%13372).
Candidate FirstCandidate(LoopState ls, First a, uint flags)
{
    Candidate c;
    c.budget = ls.budget;
    c.nrm_x_bits = a.a26;
    c.nrm_y_bits = a.a27;
    c.nrm_z_bits = a.a28;
    c.depth_bits = a.a40;
    c.pix_x = a.pix_x;
    c.pix_y = a.pix_y;
    c.f0 = a.a31;
    c.f1 = a.a35;
    c.f2 = a.a34;
    c.f3 = a.a36;
    c.hash_a = a.a38;
    c.flags = flags;
    c.material = a.a39;
    c.hash_b = a.a37;
    c.f4 = a.a33;
    return c;
}

// The retry's stop vote (%13277): any lane "out of budget (2 > b), not facing or not near" stops the retry. Two
// tests, never merged with the first accept test. b1 = b - 1 is made by the caller before the vote.
bool RetryStop(Probe p, RetryState rs, Retry m)
{
    precise float d = asfloat(m.b10);
    precise float dm = max(asfloat(0x38D1B717u), d);    // 1e-4
    precise float nz = asfloat(m.b07);
    precise float mx = p.nrm_x * nz;
    precise float dd = asfloat(p.rec_w1) - d;
    bool spent = 2 > (int)rs.b;
    precise float inv = 1.0f / dm;
    precise float nx = asfloat(m.b05);
    precise float my = p.nrm_y * nx;
    precise float s1 = my + mx;
    precise float ny = asfloat(m.b06);
    precise float mz = p.nrm_z * ny;
    precise float dot3 = mz + s1;
    precise float ad = abs(dd);
    precise float rel = ad * inv;
    precise float sat = saturate(rel);
    precise bool flat = !(asfloat(0x3F333333u) < dot3);   // 0.7
    precise bool far_ = !(asfloat(0x3E19999Au) > sat);    // 0.15
    return WaveActiveAnyTrue(or(far_, or(flat, spent)));
}

// The candidate of the retry that stopped (%13305, the attempt join's retry arm): the tangent frame of the retry
// normal (the first attempt makes its frame in R1) and the pixel hash.
Candidate FinishRetry(Retry m, uint b1, bool flag8)
{
    precise float nz = asfloat(m.b07);
    precise float nx = asfloat(m.b05);
    precise float ny = asfloat(m.b06);
    precise bool up = 0.0f <= ny;
    bool keep = m.b09 == 0xFFFFFFFFu;
    uint mat2 = (m.b08 & 0xFFFFFFF8u) | 2u;
    precise float sg = select(up, 1.0f, -1.0f);
    precise float d1 = sg + ny;
    uint material = select(keep, mat2, m.b08);
    precise float f0 = LegacyMulB(sg, nx);
    precise float rd = 1.0f / d1;
    uint x0 = m.pix_x * 0x915F77F5u;
    precise float g = LegacyMul(rd, nz);
    precise float f4 = LegacyMul(g, nx);
    precise float f1 = mad(g, nz, -sg);
    precise float f2 = LegacyMulA(f4, sg);
    precise float hh = LegacyMul(f0, nx);
    precise float f3 = mad(hh, rd, -1.0f);
    // pixel hash (two LCG rounds with xor-shift mixing)
    uint y0 = 1013904223u + m.pix_y * 0x915F77F5u;
    uint s = 1013904223u + (y0 * 0x915F77F5u + x0);
    uint t1 = (s >> 16u) ^ s;
    uint u1 = s * 0x915F77F5u + y0;
    uint t2 = (u1 >> 16u) ^ u1;
    uint u2 = t2 * 0x915F77F5u + t1;
    uint hb = (u2 >> 16u) ^ u2;
    uint u3 = u2 * 0x915F77F5u + t2;
    uint ha = (u3 >> 16u) ^ u3;

    Candidate c;
    c.budget = b1;
    c.nrm_x_bits = m.b05;
    c.nrm_y_bits = m.b06;
    c.nrm_z_bits = m.b07;
    c.depth_bits = m.b10;
    c.pix_x = m.pix_x;
    c.pix_y = m.pix_y;
    c.f0 = f0;
    c.f1 = f1;
    c.f2 = f2;
    c.f3 = f3;
    c.hash_a = ha;
    c.flags = m.flags | select(flag8, 8u, 0u);
    c.material = material;
    c.hash_b = hb;
    c.f4 = f4;
    return c;
}

// R6 body (%13356..%13561), with the lane values and the two views passed in (the unit harness passes its own).
// Every lane: a cosine-weighted direction in the candidate's frame from the lane's hash point, its octahedral
// 13:13 code plus the quadrant bits into the probe row's texel (lane); lane 0: the probe record (packed pixel,
// depth or -1, normal as unorm8 with the flags and material). The new budget is 0 for materials 3.
void LaneTailCore(Candidate c, uint lane, uint rev, float jitter, bool lane0, bool laneHi, uint row, uint recByte,
                  RWBuffer<float4> rows, RWByteAddressBuffer recs, inout uint budget, inout LaneRay ray)
{
    uint ha = rev ^ c.hash_a;
    uint hb = (c.hash_b << 16u) >> 16u;
    precise float fb = (float)hb;
    precise float fa = (float)ha;
    precise float u = mad(asfloat(0x37800000u), fb, jitter);   // 2^-16
    precise float va = asfloat(0x2F800000u) * fa;              // 2^-32
    precise float uf = FrcT(u);
    precise float vt = trunc(va);
    precise float vf = mad(asfloat(0x2F800000u), fa, -vt);
    precise float sr = sqrt(uf);
    precise float om = 1.0f - uf;
    precise float cv = CosRev(vf);
    precise float sv = SinRev(vf);
    precise float cs = cv * sr;
    precise float sq1 = sqrt(om);
    precise float ss = sv * sr;
    precise float t2 = LegacyMulA(cs, c.f2);
    precise float t3 = LegacyMulA(cs, c.f3);
    precise float t0 = LegacyMulA(cs, c.f0);
    precise float q1 = mad(ss, c.f1, t2);
    precise float q4 = mad(ss, c.f4, t3);
    precise float nz = asfloat(c.nrm_z_bits);
    precise float qz = mad(ss, nz, t0);
    precise float rb = mad(sq1, nz, q1);
    precise float nx = asfloat(c.nrm_x_bits);
    precise float ra = mad(sq1, nx, q4);
    precise float ny = asfloat(c.nrm_y_bits);
    precise float rc = mad(sq1, ny, qz);

    // octahedral code of (ra, rb, rc)
    uint signB = asuint(rb) & 0x80000000u;
    precise float aa = abs(ra);
    precise float ab = abs(rb);
    precise float mxab = max(aa, ab);
    precise float mnab = min(aa, ab);
    precise float ac = abs(rc);
    precise float omc = 1.0f - ac;
    precise bool aLess = aa < ab;
    uint signA = asuint(ra) & 0x80000000u;
    precise float den = asfloat(0x1F800000u) + mxab;            // 2^-64
    precise float sc = sqrt(omc);
    precise float rden = 1.0f / den;
    precise float x = LegacyMul(mnab, rden);
    precise float p0 = mad(asfloat(0xBCCDF082u), x, asfloat(0x3D2BA368u));
    precise float p1 = mad(p0, x, asfloat(0x3DB4962Eu));
    precise float p2 = mad(p1, x, asfloat(0xBE7D450Eu));
    precise float p3 = mad(p2, x, asfloat(0x3BC9C25Au));
    precise float p4 = mad(p3, x, asfloat(0x3F22DFBEu));
    precise float lo = mad(-p4, x, asfloat(0x3F7FFFBCu));
    precise float hi = mad(p4, x, asfloat(0x36887C4Bu));
    precise bool below = 0.0f > rc;
    precise float ang = select(aLess, lo, hi);
    precise float nang = -ang;
    precise float e0 = mad(sc, nang, sc);
    precise float e1 = LegacyMul(ang, sc);
    precise float e2 = mad(nang, sc, 1.0f);
    precise float e3 = 1.0f - e0;
    uint ox = select(below, asuint(e2), asuint(e0)) ^ signA;
    uint oy = select(below, asuint(e3), asuint(e1)) ^ signB;
    precise float fx = asfloat(ox);
    precise float ux = mad(fx, 0.5f, 0.5f);
    precise float fy = asfloat(oy);
    precise float uy = mad(fy, 0.5f, 0.5f);
    precise float afy = abs(fy);
    precise float gy = afy + (-0.5f);
    precise float hy = gy * 0.5f;
    precise bool xHi = 0.5f < ux;
    precise bool xLo = 0.5f > ux;
    precise bool yHi = 0.5f < uy;
    uint quad = select(and(yHi, xHi), 1u, 0u);
    precise bool yLo = 0.5f > uy;
    precise float afx = abs(fx);
    precise float gx = afx + (-0.5f);
    quad = select(and(yHi, xLo), 2u, quad);
    precise float edge = mad(0.5f, gx, hy);
    quad = select(and(yLo, xHi), 3u, quad);
    precise bool inner = 0.0f < edge;
    precise float sy = mad(4095.5f, fy, 4095.5f);
    precise float sx = mad(4095.5f, fx, 4095.5f);
    uint mat23 = c.material & 23u;
    uint qy = (uint)sy;
    uint qx = (uint)sx;
    uint q2 = select(inner, quad | 4u, quad);
    bool none = c.budget == 0u;
    uint word = ((qy << 13u) | qx) | (q2 << 26u);
    uint mat7 = c.material & 7u;
    bool m7 = mat7 == 3u;
    uint wordv = select(or(none, laneHi), word | 0x80000000u, word);
    bool m23 = mat23 == 3u;
    uint tidx = (row << 7u) + lane;
    budget = select(or(m23, m7), 0u, c.budget);
    rows[TypedIdx(tidx)] = asfloat(wordv).xxxx;

    if (lane0)
    {
        precise float s0 = saturate(mad(nx, 0.5f, 0.5f));
        precise float s1 = saturate(mad(nz, 0.5f, 0.5f));
        precise float s2 = saturate(mad(ny, 0.5f, 0.5f));
        uint fl = c.flags | 32u;
        bool anyLeft = 0 < (int)c.budget;
        precise float k0 = 255.0f * s0;
        precise float k1 = 255.0f * s1;
        precise float k2 = 255.0f * s2;
        uint fsel = select(anyLeft, fl, c.flags);
        precise float r0 = round(k0);
        precise float m0 = max(r0, 0.0f);
        precise float n0 = min(m0, 255.0f);
        uint b0 = (uint)n0;
        uint top = fsel << 26u;
        precise float r1 = round(k1);
        precise float m1 = max(r1, 0.0f);
        precise float n1 = min(m1, 255.0f);
        uint b1 = (uint)n1;
        uint w1 = (b0 & 0xFFFF00FFu) | (b1 << 8u);
        uint py = c.pix_y << 13u;
        uint mt = c.material << 24u;
        precise float r2 = round(k2);
        precise float m2 = max(r2, 0.0f);
        precise float n2 = min(m2, 255.0f);
        uint b2 = (uint)n2;
        uint w2 = (w1 & 0xFF00FFFFu) | (b2 << 16u);
        uint pix = py | c.pix_x;
        uint depth = select(none, 0xBF800000u, c.depth_bits);   // -1.0 when no budget is left
        // fourth unorm8 channel: the constant 0 (dxc folds its round / max / min; value 0 either way)
        precise float r3 = round(0.0f);
        precise float m3 = max(r3, 0.0f);
        precise float n3 = min(m3, 255.0f);
        uint b3 = (uint)n3;
        uint w3 = (w2 & 0x00FFFFFFu) | (b3 << 24u);
        uint rec0 = pix | top;
        uint rec2 = w3 | mt;
        recs.Store3(RawOff(OffsetAdd(row * 12u, recByte)), uint3(rec0, depth, rec2));
    }
    ray.a = asuint(ra);
    ray.b = asuint(rb);
    ray.c = rc;
}

// R6: the only per-lane work in the loop. Lane 0 writes the record of probe (layer * stride + g); every lane writes
// its texel of the probe row and takes its new ray; the new budget comes back in ls.budget.
void LaneTail(uint3 gid, Probe p, Candidate c, uint lane, inout LoopState ls, inout LaneRay ray)
{
    uint row = LayerRow(gid, p, ls);
    P05S3_TYPED_UAV(rows, 1, 12u);
    uint recWord = TableWord1(10u);
    RWByteAddressBuffer recs = ResourceDescriptorHeap[HeapIndexUav(recWord)];
    uint budget = ls.budget;
    LaneTailCore(c, lane, LaneRev(lane), LaneJitter(lane), lane == 0u, 31u < lane, row, UavByteOffset(recWord),
                 rows, recs, budget, ray);
    ls.budget = budget;
}

// R7 (X2): the three straight stores of the lane-clear pattern into the probe row's texels lane + 32, + 64, + 96
// (the translation's loop always runs 3 times for lane < 32; its cap exit is dead).
void LaneClear3(uint3 gid, Probe p, LoopState ls, uint lane)
{
    P05S3_TYPED_UAV(rows, 1, 12u);
    uint row = LayerRow(gid, p, ls) << 7u;
    float4 v = asfloat(LANE_CLEAR_BITS).xxxx;
    uint i0 = lane + 32u;
    rows[TypedIdx(row + i0)] = v;
    rows[TypedIdx(row + (i0 + 32u))] = v;
    rows[TypedIdx(row + (i0 + 64u))] = v;
}

// ---- STASH / FENCE levers (main's hooks): uniform records through LDS dwords 67.. (every lane stores the same
// word; the reload goes through WaveReadLaneFirst). Bit moves only. Probe floats at stash dwords 0..11, the
// candidate at 12..27.
#if P05S3_STASH >= 1
void StashProbe(Probe p)
{
    StashPut(0u, asuint(p.nrm_y));
    StashPut(1u, asuint(p.nrm_x));
    StashPut(2u, asuint(p.nrm_z));
    StashPut(3u, asuint(p.onb_0));
    StashPut(4u, asuint(p.onb_1));
    StashPut(5u, asuint(p.onb_2));
    StashPut(6u, asuint(p.onb_3));
    StashPut(7u, asuint(p.onb_4));
    StashPut(8u, asuint(p.h16_scaled));
    StashPut(9u, asuint(p.t0s28_w2_f));
    StashPut(10u, asuint(p.t1s4_w1_f));
    StashPut(11u, asuint(p.t1s4_w0_f));
}
Probe ReloadProbe(Probe p)
{
    p.nrm_y = asfloat(StashGet(0u));
    p.nrm_x = asfloat(StashGet(1u));
    p.nrm_z = asfloat(StashGet(2u));
    p.onb_0 = asfloat(StashGet(3u));
    p.onb_1 = asfloat(StashGet(4u));
    p.onb_2 = asfloat(StashGet(5u));
    p.onb_3 = asfloat(StashGet(6u));
    p.onb_4 = asfloat(StashGet(7u));
    p.h16_scaled = asfloat(StashGet(8u));
    p.t0s28_w2_f = asfloat(StashGet(9u));
    p.t1s4_w1_f = asfloat(StashGet(10u));
    p.t1s4_w0_f = asfloat(StashGet(11u));
    return p;
}
#endif
#if P05S3_STASH >= 2
void StashCandidate(Candidate c)
{
    StashPut(12u, c.budget);
    StashPut(13u, c.nrm_x_bits);
    StashPut(14u, c.nrm_y_bits);
    StashPut(15u, c.nrm_z_bits);
    StashPut(16u, c.depth_bits);
    StashPut(17u, c.pix_x);
    StashPut(18u, c.pix_y);
    StashPut(19u, asuint(c.f0));
    StashPut(20u, asuint(c.f1));
    StashPut(21u, asuint(c.f2));
    StashPut(22u, asuint(c.f3));
    StashPut(23u, c.hash_a);
    StashPut(24u, c.flags);
    StashPut(25u, c.material);
    StashPut(26u, c.hash_b);
    StashPut(27u, asuint(c.f4));
}
Candidate ReloadCandidate()
{
    Candidate c;
    c.budget = StashGet(12u);
    c.nrm_x_bits = StashGet(13u);
    c.nrm_y_bits = StashGet(14u);
    c.nrm_z_bits = StashGet(15u);
    c.depth_bits = StashGet(16u);
    c.pix_x = StashGet(17u);
    c.pix_y = StashGet(18u);
    c.f0 = asfloat(StashGet(19u));
    c.f1 = asfloat(StashGet(20u));
    c.f2 = asfloat(StashGet(21u));
    c.f3 = asfloat(StashGet(22u));
    c.hash_a = StashGet(23u);
    c.flags = StashGet(24u);
    c.material = StashGet(25u);
    c.hash_b = StashGet(26u);
    c.f4 = asfloat(StashGet(27u));
    return c;
}
#endif
// FENCE 2: a group memory barrier after the stash stores (no store-to-load forwarding across it). FENCE 1 is in
// main: the probe record is read again at the second seam (before the lane tail) instead of reused.
void StashFence()
{
#if P05S3_FENCE == 2
    GroupMemoryBarrier();
#endif
}
// ==== END C7 ====================================================================================================

// ==== BEGIN C8: PostLoop (P9-P10) ===============================================================================
// After the loop (or when it is skipped for fewer than 2 layers): the probe's own record (when budget >= 1), the
// three-slot lane pass (texels 32..127 of the probe's first row: a CDF search over the n2 packed slots and an
// equal-area decode for CDF lanes, a fixed ring for the upper lanes when the ring bit is set, then the octahedral
// pack and the store), then lane 0 alone: the tile record and the final counter add.
// Values are made as the translation makes them, op for op (U24Mad hash steps, LegacyMul forms, the NaN-aware
// clamp, the Sin/Cos revolution forms); `ring` is bit 0 of the flag word (the `| 32` never touches it).
static const uint P05S3_HASH_MUL = 12616645u;     // 24-bit hash step multiplier
static const uint P05S3_HASH_ADD = 1013904223u;   // and its increment
static const uint P05S3_M24 = 0x00FFFFFFu;

uint HashSeed24(uint v) { return (v & P05S3_M24) * P05S3_HASH_MUL + P05S3_HASH_ADD; }

// The translator's clamp of x to [1/16, 15/16] that gives 1/16 for a NaN (min/max return the other operand).
float ClampSixteenth(float x)
{
    precise float lo = min(x, 0.0625f);
    precise float up = max(x, 0.0625f);
    precise float hi = min(up, 0.9375f);
    precise float c = max(lo, hi);
    precise float n = min(lo, 0.9375f);
    bool isNan = (asuint(x) & 0x7FFFFFFFu) > 0x7F800000u;
    precise float r = select(isNan, n, c);
    return r;
}

void PostLoop(uint3 gid, Probe p, LaneRay ray, uint budget, uint n2, uint lane)
{
    uint4 row1 = ud[1];                 // X5: one root-constant read for the whole part
    uint g = gid.x + row1.z;            // the group's probe
    uint t1 = row1.y;                   // table 1 base

    // P9a: the probe's own record, only when the budget is at least 1.
    uint topw = p.rec_w0_top6;
    if (!(1 > (int)budget))
    {
        precise float sy = saturate(mad(p.nrm_y, 0.5f, 0.5f));
        precise float sx = saturate(mad(p.nrm_x, 0.5f, 0.5f));
        precise float sz = saturate(mad(p.nrm_z, 0.5f, 0.5f));
        uint pixw = (p.pix_y << 13u) | p.pix_x;
        precise float ey = 255.0f * sy;
        precise float ex = 255.0f * sx;
        precise float ez = 255.0f * sz;
        topw = p.rec_w0_top6 | 32u;
        precise float qy = min(max(round(ey), 0.0f), 255.0f);
        uint by = (uint)qy;
        uint w0 = pixw | (topw << 26u);
        uint w2top = p.rec_w2_top8 << 24u;
        precise float qx = min(max(round(ex), 0.0f), 255.0f);
        uint bx = (uint)qx;
        uint c = (by & 0xFFFF00FFu) | (bx << 8u);
        precise float qz = min(max(round(ez), 0.0f), 255.0f);
        uint bz = (uint)qz;
        c = (c & 0xFF00FFFFu) | (bz << 16u);
        precise float qw = min(max(round(0.0f), 0.0f), 255.0f);   // the empty fourth channel
        uint bw = (uint)qw;
        c = (c & 0x00FFFFFFu) | (bw << 24u);
        uint w2 = w2top | c;
        uint w10 = TableWordAt(t1, 10u * 32u);
        RWByteAddressBuffer rec = ResourceDescriptorHeap[HeapIndexUav(w10)];
        rec.Store3(RawOff(OffsetAdd(g * 12u, UavByteOffset(w10))), uint3(w0, p.rec_w1, w2));
    }

    // P9b: the lane pass setup.
    uint fbit = topw & 1u;
    precise float p7f = (float)p.p7_first;
    uint n8 = n2 << 3u;
    bool nz = 0u != n2;
    bool ring = 1u == fbit;
    uint w16 = TableWordAt(t1, 16u * 32u);
    ByteAddressBuffer lay = ResourceDescriptorHeap[HeapIndexSrv(w16)];
    uint seedw = lay.Load4(SrvByteBase0(w16) + 32u).z;
    uint w12 = TableWordAt(t1, 12u * 32u);

    uint j = 1u;
    P05S3_LOOP for (;;)
    {
        uint t = (j << 5u) + lane;          // texel 32 j + lane
        uint tm = t - 32u;
        bool hi = 119u < t;
        precise float tmf = (float)tm;
        precise bool inCdf = tmf < p7f;
        bool ringLane = and(hi, ring);
        bool notRing = or(!hi, !ring);
        if (!or(!inCdf, ringLane))
        {
            uint ht = HashSeed24(t);
            uint hw = P05S3_HASH_ADD + (seedw & P05S3_M24) * P05S3_HASH_MUL;
            bool noSearch = select(hi, and(!ring, !nz), !nz);
            uint packed = 0u;
            if (!noSearch)
            {
                // The CDF search: the first slot (ascending) whose value is strictly greater than the threshold.
                uint hg = P05S3_HASH_ADD + (g & P05S3_M24) * P05S3_HASH_MUL;
                uint total = lds[n8 >> 2u];
                uint x1 = U24Mad(ht, hw, hg);
                uint x2 = U24Mad(x1, hw, ht);
                uint x3 = U24Mad(x1, x2, hw);
                uint y1 = (x1 >> 12u) ^ x1;
                uint y2 = (x2 >> 12u) ^ x2;
                precise float tot = asfloat(0x33800000u) * asfloat(total);
                uint y3 = (x3 >> 12u) ^ x3;
                uint z = U24Mad(y2, y3, y1);
                precise float zf = (float)(P05S3_M24 & z);
                precise float thr = LegacyMulB(tot, zf);
                uint hit = 0u;
                uint off = 8u;
                uint idx = 0u;
                uint cap = 0u;
                P05S3_LOOP for (;;)
                {
                    off = (idx << 3u) + 8u;
                    uint v = lds[off >> 2u];
                    precise bool gt = asfloat(v) > thr;
                    if (gt)
                    {
                        hit = select(gt, 0xFFFFFFFFu, v);
                        break;
                    }
                    idx += 1u;
                    cap += 1u;
                    if (or(idx >= n2, cap >= TRIP_CAP))
                    {
                        hit = 0u;   // not found, or the cap: the same exit (no return here)
                        break;
                    }
                }
                bool found = 0xFFFFFFFFu == hit;
                bool usePair = and(found, notRing);
                uint pair = lds[(off + 4u) >> 2u];
                uint pick = select(usePair, pair, off);
                packed = select(found, pick, 0u);
            }
            // The equal-area decode of the jittered slot centre.
            uint ay = HashSeed24(p.pix_y);
            uint ax = HashSeed24(p.pix_x);
            uint u1 = U24Mad(ay, hw, ax);
            uint u2 = U24Mad(u1, ht, ay);
            uint u3 = U24Mad(u1, u2, ht);
            uint v1 = u1 ^ (u1 >> 12u);
            uint u4 = U24Mad(u2, u3, hw);
            uint v2 = (u2 >> 12u) ^ u2;
            uint v3 = (u3 >> 12u) ^ u3;
            uint v4 = (u4 >> 12u) ^ u4;
            uint z1 = U24Mad(v2, v4, v1);
            uint z2 = U24Mad(z1, v3, v2);
            precise float r1 = (float)(P05S3_M24 & z1);
            precise float e0 = mad(f16tof32(packed), 1.0f, -0.125f);
            precise float e1 = mad(f16tof32(packed >> 16u), 1.0f, -0.125f);
            precise float r2 = (float)(P05S3_M24 & z2);
            precise float o0 = mad(asfloat(0x32800000u), r1, e0);
            precise float o1 = mad(asfloat(0x32800000u), r2, e1);
            precise float c0 = ClampSixteenth(o0);
            precise float c1 = ClampSixteenth(o1);
            precise float sa = mad(c0, 2.0f, -1.0f);
            precise float sb = mad(c1, 2.0f, -1.0f);
            precise float us = sb + sa;
            precise float u = us * 0.5f;
            precise float vs = sa - sb;
            precise float v = vs * 0.5f;
            precise float au = abs(u);
            precise float d0 = 1.0f - au;
            uint aub = asuint(u) & 0x7FFFFFFFu;
            uint avb = asuint(v) & 0x7FFFFFFFu;
            precise float av = abs(v);
            precise float d1 = d0 - av;
            precise float ad1 = abs(d1);
            precise float s = 1.0f - ad1;
            precise bool sPos = 0.0f < s;
            precise bool sNeg = 0.0f > s;
            bool ok = and(sPos != sNeg, notRing);   // xor, not or(): see test_a in pre
            precise float inv = 1.0f / s;
            precise float rs = select(ok, inv, 0.0f);
            precise float dv = asfloat(avb) - asfloat(aub);
            precise float a0 = select(ok, dv, asfloat(aub));
            precise float a1 = mad(a0, rs, 1.0f);
            precise float a2 = select(ok, a1, asfloat(aub));
            precise float a3 = asfloat(0x3F490FDBu) * a2;
            precise float ang = select(ok, a3, 0.0f);
            precise float tr = asfloat(0x3E22F983u) * ang;
            precise bool uNeg = 0.0f > u;
            precise float ti = trunc(tr);
            precise float nti = -ti;
            precise float rev = mad(ang, asfloat(0x3E22F983u), nti);
            precise float ns = -s;
            precise float q2 = mad(ns, s, 2.0f);
            precise float cs = CosRev(rev);
            precise float sq = sqrt(q2);
            precise float sn = SinRev(rev);
            uint cab = asuint(cs) & 0x7FFFFFFFu;
            precise float rr = LegacyMul(sq, s);
            bool negU = and(uNeg, notRing);
            uint cxb = select(negU, cab ^ 0x80000000u, cab);
            precise bool vNeg = 0.0f > v;
            precise float q1 = mad(ns, s, 1.0f);
            uint sab = asuint(sn) & 0x7FFFFFFFu;
            precise float dx = LegacyMul(asfloat(cxb), rr);
            uint aq1 = asuint(q1) & 0x7FFFFFFFu;
            bool negV = and(vNeg, notRing);
            uint syb = select(negV, sab ^ 0x80000000u, sab);
            precise bool dNeg = 0.0f > d1;
            precise float m0p = dx * p.onb_2;
            precise bool dxz = dx == 0.0f;
            precise float m0 = select(or(dxz, p.onb_2_zero), 0.0f, m0p);
            precise float m1p = dx * p.onb_4;
            precise float m1 = select(or(dxz, p.onb_4_zero), 0.0f, m1p);
            precise float m2p = dx * p.onb_0;
            precise float m2 = select(or(dxz, p.onb_0_zero), 0.0f, m2p);
            precise float dy = LegacyMul(asfloat(syb), rr);
            bool negD = and(dNeg, notRing);
            uint dzb = select(negD, aq1 ^ 0x80000000u, aq1);
            precise float k0 = mad(dy, p.onb_1, m0);
            precise float k1 = mad(dy, p.onb_3, m1);
            precise float k2 = mad(dy, p.nrm_x, m2);
            precise float dz = asfloat(dzb);
            precise float na = mad(dz, p.nrm_y, k0);
            precise float nb = mad(dz, p.nrm_x, k1);
            precise float nc = mad(p.nrm_z, dz, k2);
            ray.a = asuint(na);
            ray.b = asuint(nb);
            ray.c = nc;
        }
        if (!and(inCdf, notRing))
        {
            if (!notRing)
            {
                // The fixed ring (upper lanes with the ring bit): a Hammersley-style point on the cone.
                uint t24 = t - 24u;
                precise float tf = (float)t24;
                uint rb = reversebits(t24);
                precise float th = 0.5f + tf;
                uint sx = p.seed_a ^ rb;
                precise float ph = mad(0.125f, th, p.h16_scaled);
                precise float fr = FrcT(ph);
                precise float sxf = (float)sx;
                precise float aa = mad(fr, 2.0f, -1.0f);
                precise float bb = mad(asfloat(0x30000000u), sxf, -1.0f);
                precise float aA = abs(aa);
                precise float aB = abs(bb);
                precise bool big = aA > aB;
                precise float ia = 1.0f / aa;
                precise float g0 = select(big, ia, sxf);
                precise float g1 = LegacyMulA(bb, g0);
                precise float g2 = select(big, g1, bb);
                precise float g3 = asfloat(0x3F490FDBu) * g2;
                precise float g4 = select(big, g3, bb);
                precise float ib = 1.0f / g4;
                precise float g5 = select(big, ia, ib);
                precise float g6 = LegacyMulA(aa, g5);
                precise float g7 = select(big, ia, g6);
                precise float g8 = mad(g7, asfloat(0xBF490FDBu), asfloat(0x3FC90FDBu));
                precise float ang = select(big, g3, g8);
                precise float tr = asfloat(0x3E22F983u) * ang;
                precise float rad0 = select(big, aa, bb);
                precise float rad = asfloat(0x3F36D211u) * rad0;
                precise float ti = trunc(tr);
                precise float nti = -ti;
                precise float rev = mad(ang, asfloat(0x3E22F983u), nti);
                precise float sn = SinRev(rev);
                precise float cs = CosRev(rev);
                precise float ps = LegacyMulA(rad, sn);
                precise float pc = LegacyMulA(rad, cs);
                precise float nps = -ps;
                precise float w0 = mad(nps, ps, 1.0f);
                precise float l0p = pc * p.onb_2;
                precise bool pcz = pc == 0.0f;
                precise float l0 = select(or(pcz, p.onb_2_zero), 0.0f, l0p);
                precise float npc = -pc;
                precise float w1 = mad(npc, pc, w0);
                precise float l1p = pc * p.onb_4;
                precise float l1 = select(or(pcz, p.onb_4_zero), 0.0f, l1p);
                precise float l2p = pc * p.onb_0;
                precise float l2 = select(or(pcz, p.onb_0_zero), 0.0f, l2p);
                precise float k0 = mad(ps, p.onb_1, l0);
                precise float sw = sqrt(w1);
                precise float k1 = mad(ps, p.onb_3, l1);
                precise float k2 = mad(ps, p.nrm_x, l2);
                precise float nsw = -sw;
                precise float nk0 = -k0;
                precise float ra = mad(nsw, p.nrm_y, nk0);
                precise float nk1 = -k1;
                precise float rb2 = mad(nsw, p.nrm_x, nk1);
                precise float nk2 = -k2;
                precise float rc = mad(nsw, p.nrm_z, nk2);
                ray.a = asuint(ra);
                ray.b = asuint(rb2);
                ray.c = rc;
            }
        }

        // The octahedral pack of the ray into the texel word (sign bit set for the non-CDF, non-ring lanes).
        precise float fa = asfloat(ray.a);
        precise float aa2 = abs(fa);
        precise float fb = asfloat(ray.b);
        precise float ab2 = abs(fb);
        precise float mx = max(aa2, ab2);
        precise float mn = min(aa2, ab2);
        precise float ac = abs(ray.c);
        precise float zc = 1.0f - ac;
        precise bool lt = aa2 < ab2;
        uint sga = 0x80000000u & ray.a;
        precise float mxe = asfloat(0x1F800000u) + mx;
        uint sgb = 0x80000000u & ray.b;
        precise float zs = sqrt(zc);
        uint texel = (g << 7u) + t;
        precise float imx = 1.0f / mxe;
        precise float rt = LegacyMul(mn, imx);
        precise float pl0 = mad(rt, asfloat(0xBCCDF082u), asfloat(0x3D2BA368u));
        precise float pl1 = mad(pl0, rt, asfloat(0x3DB4962Eu));
        precise float pl2 = mad(pl1, rt, asfloat(0xBE7D450Eu));
        precise float pl3 = mad(pl2, rt, asfloat(0x3BC9C25Au));
        precise float pl4 = mad(pl3, rt, asfloat(0x3F22DFBEu));
        precise float pl5 = mad(pl4, rt, asfloat(0x36887C4Bu));
        precise float npl4 = -pl4;
        precise float pl6 = mad(npl4, rt, asfloat(0x3F7FFFBCu));
        precise bool zNeg = 0.0f > ray.c;
        precise float sel = select(lt, pl6, pl5);
        precise float nsel = -sel;
        precise float e0 = mad(zs, nsel, zs);
        precise float e1 = LegacyMul(sel, zs);
        precise float e2 = mad(nsel, zs, 1.0f);
        precise float e3 = 1.0f - e0;
        uint ox = select(zNeg, asuint(e2), asuint(e0));
        uint oy = select(zNeg, asuint(e3), asuint(e1));
        uint fx = ox ^ sga;
        uint fy = oy ^ sgb;
        precise float X = asfloat(fx);
        precise float hx = mad(X, 0.5f, 0.5f);
        precise float Y = asfloat(fy);
        precise float hy = mad(Y, 0.5f, 0.5f);
        precise float ay2 = abs(Y);
        precise float ay3 = ay2 + -0.5f;
        precise float ay4 = ay3 * 0.5f;
        precise bool hxGt = 0.5f < hx;
        precise bool hxLt = 0.5f > hx;
        precise float qyf = mad(4095.5f, Y, 4095.5f);
        precise bool hyGt = 0.5f < hy;
        uint qyi = (uint)qyf;
        uint quad = select(and(hyGt, hxGt), 1u, 0u);
        precise bool hyLt = 0.5f > hy;
        precise float ax2 = abs(X);
        precise float ax3 = ax2 + -0.5f;
        precise float qxf = mad(4095.5f, X, 4095.5f);
        uint qyb = qyi << 13u;
        quad = select(and(hyGt, hxLt), 2u, quad);
        precise float sd = mad(0.5f, ax3, ay4);
        uint qxi = (uint)qxf;
        quad = select(and(hyLt, hxGt), 3u, quad);
        precise bool sdPos = 0.0f < sd;
        quad = select(sdPos, 4u | quad, quad);
        uint word = (qyb | qxi) | (quad << 26u);
        uint wordNeg = 0x80000000u | word;
        uint outw = select(or(inCdf, ringLane), word, wordNeg);
        RWBuffer<float4> rows = ResourceDescriptorHeap[HeapIndexUav(w12)];
        rows[TypedIdx(texel)] = asfloat(outw).xxxx;
        j += 1u;
        if (j == 4u)
        {
            break;
        }
    }

    // P10: lane 0 only: the probe's tile (pixel / tile size with the translator's reciprocal udiv, jittered by
    // the hash, clamped to the grid), the tile record and the per-tile counter add (its return is not used).
    if (lane == 0u)
    {
        uint d = p.t1s16_w2;
        precise float df = (float)d;
        uint nd = 0u - d;
        precise float rcpd = 1.0f / df;
        precise float scd = asfloat(0x4F7FFFFEu) * rcpd;
        uint m0 = WaveReadLaneFirst((uint)scd);
        uint e = nd * m0;
        uint m = m0 + (uint)(((uint64_t)m0 * (uint64_t)e) >> 32);
        uint q0 = (uint)(((uint64_t)p.pix_x * (uint64_t)m) >> 32);
        uint q1 = (uint)(((uint64_t)p.pix_y * (uint64_t)m) >> 32);
        uint rx0 = p.pix_x - q0 * d;
        bool cx0 = d <= rx0;
        uint qxa = select(cx0, q0 + 1u, q0);
        uint rx1 = select(cx0, rx0 - d, rx0);
        uint qx = select(d <= rx1, qxa + 1u, qxa);
        uint ry0 = p.pix_y - q1 * d;
        bool cy0 = d <= ry0;
        uint qya = select(cy0, q1 + 1u, q1);
        uint ry1 = select(cy0, ry0 - d, ry0);
        uint qy = select(d <= ry1, qya + 1u, qya);

        uint by = HashSeed24(p.pix_y);
        uint bw = HashSeed24(seedw);
        uint bx = HashSeed24(p.pix_x);
        uint s1 = U24Mad(by, bw, bx);
        precise float fqy = (float)qy;
        uint s2 = U24Mad(s1, bw, by);
        precise float ty = mad(0.0625f, fqy, -0.5f);
        uint s3 = U24Mad(s1, s2, bw);
        uint h1 = s1 ^ (s1 >> 12u);
        uint h2 = s2 ^ (s2 >> 12u);
        precise float my = MaxZeroT(ty);
        uint h3 = s3 ^ (s3 >> 12u);
        int iy = (int)my;
        precise float fy = FrcT(my);
        uint k1 = U24Mad(h2, h3, h1);
        uint k2 = U24Mad(k1, h3, h2);
        precise float fqx = (float)qx;
        uint w16b = TableWordAt(t1, 16u * 32u);
        ByteAddressBuffer lay2 = ResourceDescriptorHeap[HeapIndexSrv(w16b)];
        uint4 dims = lay2.Load4(SrvByteBase0(w16b) + 144u);
        precise float tx = mad(0.0625f, fqx, -0.5f);
        precise float hr1 = (float)(P05S3_M24 & k1);
        precise float hr2 = (float)(P05S3_M24 & k2);
        precise float mxx = MaxZeroT(tx);
        precise float j1 = asfloat(0x33800000u) * hr1;
        precise float j2 = asfloat(0x33800000u) * hr2;
        precise float fx = FrcT(mxx);
        int ix = (int)mxx;
        precise bool cy = fy > j2;
        int hyl = (int)dims.y - 1;
        int yy = iy + (int)cy;
        precise bool cx = fx > j1;
        int ylo = select(yy < 0, yy, 0);
        int yhi = select(yy > 0, yy, 0);
        int yhi2 = select(yhi < hyl, yhi, hyl);
        int ycl = select(ylo > yhi2, ylo, yhi2);
        int xx = ix + (int)cx;
        uint rowo = dims.x * (uint)ycl;
        int hxl = (int)dims.x - 1;
        int xlo = select(xx < 0, xx, 0);
        int xhi = select(xx > 0, xx, 0);
        int xhi2 = select(xhi < hxl, xhi, hxl);
        int xcl = select(xlo > xhi2, xlo, xhi2);
        uint tile = rowo + (uint)xcl;
        uint tw = p.p7_first | (tile << 8u);
        uint w11 = TableWordAt(t1, 11u * 32u);
        RWBuffer<float4> tiles = ResourceDescriptorHeap[HeapIndexUav(w11)];
        tiles[TypedIdx(g)] = asfloat(tw).xxxx;
        uint w14 = TableWordAt(t1, 14u * 32u);
        RWByteAddressBuffer cnt = ResourceDescriptorHeap[HeapIndexUav(w14)];
        cnt.InterlockedAdd(RawOff(OffsetAdd(tile * 4u, UavByteOffset(w14))), p.p7_first);
    }
}
// ==== END C8 ====================================================================================================

#endif // P05S3_TAIL_HLSLI
