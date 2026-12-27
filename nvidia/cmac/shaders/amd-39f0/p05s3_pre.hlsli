// p05s3_pre.hlsli - P0-P7 of the hand program for 39f0e9aeb156a61c: probe setup and clear, the validity vote,
// the lane's cosine sample, the history gather, the pack, the coverage sums and the budget. Our own code.
// Each unit replaces only the body between its BEGIN / END markers (U0 wrote stubs with the final signatures).
#ifndef P05S3_PRE_HLSLI
#define P05S3_PRE_HLSLI
#include "p05s3_common.hlsli"

// ==== BEGIN C1: SetupClear, ProbeValid, SampleRays (P0-P3) ======================================================
// P0-P3 of the hand program (unit C1). Our own code. Every float op, built-in op and wave op is written in the
// translation's data order; integer helpers may be folded by dxc (exact integer identities only).

// Probe hash constants (an integer LCG step and its odd multiplier).
static const uint C1_HASH_MUL = 0x915F77F5u;
static const uint C1_HASH_ADD = 0x3C6EF35Fu;

// The probe's integer hash chain from its pixel (pure integer ops): returns the mid value and its mixed partner.
// Written once and called from both SetupClear and SampleRays, so dxc merges the two calls into one chain.
void C1ProbeHash(uint px, uint py, out uint mixed, out uint mid)
{
    uint hy = py * C1_HASH_MUL;
    uint hx = px * C1_HASH_MUL;
    uint s1 = hy + C1_HASH_ADD;
    uint s2 = (s1 * C1_HASH_MUL + hx) + C1_HASH_ADD;
    uint s3 = s2 * C1_HASH_MUL + s1;
    mixed = (s3 >> 16u) ^ s3;
    mid = mixed * C1_HASH_MUL + ((s2 >> 16u) ^ s2);
}

// P0-P1: read and decode the probe's record (pixel, packed normal), build the normal's basis, and clear the
// probe's four typed slots per layer (lane-strided, only when the layer count is not 0).
Setup SetupClear(uint3 gid, uint lane, inout Probe p)
{
    Setup s = (Setup)0;
    uint4 row1 = ud[1];                                   // one root-constant read for all of P0-P3
    uint probe = gid.x + row1.z;

    // The probe record (3 words), the layer count, and two config words.
    uint recWord = TableWordAt(row1.y, 320u);             // table 1 slot 10
    RWByteAddressBuffer records = ResourceDescriptorHeap[HeapIndexUav(recWord)];
    uint3 rec = records.Load3(RawOff(OffsetAdd(probe * 12u, UavByteOffset(recWord))));
    uint cfgWord = TableWordAt(row1.y, 512u);             // table 1 slot 16
    ByteAddressBuffer cfg = ResourceDescriptorHeap[HeapIndexSrv(cfgWord)];
    uint layers = cfg.Load4(SrvByteBase0(cfgWord) + 496u).y;
    uint v4Word = TableWordAt(row1.y, 128u);              // table 1 slot 4
    ByteAddressBuffer v4 = ResourceDescriptorHeap[HeapIndexSrv(v4Word)];
    uint2 scale = v4.Load2(76u + SrvByteBase(v4Word));
    uint w2 = WaveReadLaneFirst(rec.z);
    uint w0 = WaveReadLaneFirst(rec.x);
    uint w1 = WaveReadLaneFirst(rec.y);

    // Packed normal: three unorm8 fields of word 2 (y in bits 0-7, x in 8-15, z in 16-23), to [-1, 1].
    precise float bx = (float)((w2 >> 8u) & 255u);
    precise float by = (float)(w2 & 255u);
    precise float bz = (float)((w2 >> 16u) & 255u);
    uint py = (w0 >> 13u) & 8191u;
    uint px = w0 & 8191u;
    precise float ux = asfloat(0x3B808081u) * bx;          // 1/255
    precise float uy = asfloat(0x3B808081u) * by;
    precise float uz = asfloat(0x3B808081u) * bz;
    precise float tx = ux * 2.0f;
    precise float nx = tx + -1.0f;
    precise float ty = uy * 2.0f;
    precise float ny = ty + -1.0f;
    precise float tz = uz * 2.0f;
    precise float nz = tz + -1.0f;
    precise float fpx = (float)px;
    precise float xx = nx * nx;
    precise float yy = ny * ny;
    precise float xy2 = yy + xx;
    precise float zz = nz * nz;
    precise float len2 = zz + xy2;
    precise float rl = rsqrt(len2);
    uint hashMixed, hashMid;
    C1ProbeHash(px, py, hashMixed, hashMid);
    precise float zn0 = nz * rl;
    precise float yn = ny * rl;
    precise float xn = nx * rl;
    uint zbits = WaveReadLaneFirst(asuint(zn0));
    precise float cx = 0.5f + fpx;                         // pixel centre x
    uint seedA = ((hashMid * C1_HASH_MUL + hashMixed) >> 16u) ^ (hashMid * C1_HASH_MUL + hashMixed);
    precise float zn = asfloat(zbits);

    // Orthonormal basis around the normal (branch-free, sign of z), with the translator's zero-operand rule.
    precise bool zpos = zn >= 0.0f;
    precise float sg = select(zpos, 1.0f, -1.0f);
    precise float d = mad(nz, rl, sg);
    precise float fpy = (float)py;
    precise float b0p = sg * yn;
    precise bool yz = yn == 0.0f;
    precise float b0 = select(yz, 0.0f, b0p);
    precise float inv = 1.0f / d;
    precise float axp = xn * inv;
    precise bool xz = xn == 0.0f;
    precise bool iz = inv == 0.0f;
    precise bool axz = or(xz, iz);
    precise float ax = select(axz, 0.0f, axp);
    precise float ayp = inv * yn;
    precise bool ayz = or(iz, yz);
    precise float ay = select(ayz, 0.0f, ayp);
    precise float cy = 0.5f + fpy;                         // pixel centre y
    precise float sx = asfloat(scale.x);
    precise float s00 = sx * cx;
    precise float b1p = ax * yn;
    precise bool az = ax == 0.0f;
    precise bool b1z = or(az, yz);
    precise float b1 = select(b1z, 0.0f, b1p);
    precise float b2 = mad(ay, b0, -1.0f);
    precise float sy = asfloat(scale.y);
    precise float s01 = sy * cy;
    precise float nsg = -sg;
    precise float b3 = mad(ax, xn, nsg);
    precise float b4p = sg * b1;
    precise bool b1zero = b1 == 0.0f;
    precise float b4 = select(b1zero, 0.0f, b4p);
    uint t0Base = row1.x;

    // Pre-loop clear: for each layer j < L (at most the trip cap), the probe's 4 lane-strided typed slots get
    // the clear pattern. The cap exit leaves the loop (not the program), as the translation.
    if (!(layers == 0u))
    {
        uint j = 0u;
        uint guard = 0u;
        [loop] for (;;)
        {
            uint w28 = TableWordAt(t0Base, 896u);         // table 0 slot 28
            ByteAddressBuffer v28 = ResourceDescriptorHeap[HeapIndexSrv(w28)];
            uint2 lay = v28.Load2(1796u + SrvByteBase(w28));
            uint jn = j + 1u;
            uint row = (lay.x * j) * lay.y + probe;
            bool last = jn >= layers;
            uint e0 = (row << 7u) + lane;
            uint w13 = TableWordAt(row1.y, 416u);         // table 1 slot 13
            RWBuffer<float4> slots = ResourceDescriptorHeap[HeapIndexUav(w13)];
            float4 clr = asfloat(uint4(PRE_CLEAR_BITS, PRE_CLEAR_BITS, PRE_CLEAR_BITS, PRE_CLEAR_BITS));
            slots[TypedIdx(e0)] = clr;
            slots[TypedIdx(32u + e0)] = clr;
            slots[TypedIdx(64u + e0)] = clr;
            slots[TypedIdx(96u + e0)] = clr;
            uint gn = guard + 1u;
            if (or(last, gn >= TRIP_CAP))
            {
                break;
            }
            j = jn;
            guard = gn;
        }
    }

    p.layers = layers;
    p.rec_w1 = w1;
    p.pix_y = py;
    p.pix_x = px;
    p.nrm_y = yn;
    p.nrm_x = xn;
    p.nrm_z = zn;
    p.onb_0 = b0;
    p.onb_1 = b1;
    p.onb_2 = b2;
    p.onb_3 = b3;
    p.onb_4 = b4;
    p.seed_a = seedA;
    p.rec_w2_top8 = w2 >> 24u;
    p.rec_w0_top6 = w0 >> 26u;
    s.s00 = s00;
    s.s01 = s01;
    s.t0_base = t0Base;
    s.cfg_word = cfgWord;
    s.v4_word = v4Word;
    s.seed_mid = hashMid;
    return s;
}

// P2: the validity vote (every lane's record word 1, as a float, not below 0 and not NaN). False = the program ends
// at once (a plain return in main, nothing after it).
bool ProbeValid(Probe p, Setup s, uint lane)
{
    precise float w1f = asfloat(p.rec_w1);
    precise bool bad = !(w1f >= 0.0f);
    return WaveActiveAllTrue(!bad);
}

// P3: lane 0 clears the two LDS counters; then the lane's cosine-weighted hemisphere sample in the probe's basis
// (the loop's first LaneRay: ray_a, ray_b, ray_c) and the probe's two jittered texel coordinates.
void SampleRays(uint lane, inout Probe p, inout Setup s)
{
    if (lane == 0u)
    {
        lds[LDS_COVER] = 0u;
        lds[LDS_COUNT] = 0u;
    }
    uint rev = reversebits(lane);
    uint mid = s.seed_mid;
    uint lo16 = mid & 65535u;
    ByteAddressBuffer cfg = ResourceDescriptorHeap[HeapIndexSrv(s.cfg_word)];   // the P0 view again
    uint s02 = cfg.Load4(SrvByteBase0(s.cfg_word) + 256u).w;
    uint seedB = (mid >> 16u) ^ lo16;
    uint kind = p.rec_w2_top8 & 7u;
    bool kind1 = (p.rec_w2_top8 & 3u) == 1u;
    bool kind2 = kind == 2u;
    uint texWord = TableWordAt(s.t0_base, 2080u);         // table 0 slot 65
    Texture2D<float4> tex = ResourceDescriptorHeap[HeapIndexUav(texWord)];
    float4 texel = tex.Load(int3(p.pix_x, p.pix_y, 0));
    precise float tx0 = texel.x;
    precise float tx1 = texel.y;
    precise float fl = (float)lane;
    uint laneSeed = p.seed_a ^ rev;
    precise float lc = 0.5f + fl;
    precise float u0 = 0.03125f * lc;                      // the lane's stratum centre
    precise float fs = (float)laneSeed;
    precise float fb = (float)seedB;
    ByteAddressBuffer v4 = ResourceDescriptorHeap[HeapIndexSrv(s.v4_word)];      // the P0 view again
    uint2 scale = v4.Load2(76u + SrvByteBase(s.v4_word));                        // read again, as the translation
    uint w28 = TableWordAt(s.t0_base, 896u);              // table 0 slot 28
    ByteAddressBuffer v28 = ResourceDescriptorHeap[HeapIndexSrv(w28)];
    uint4 dims = v28.Load4(1796u + SrvByteBase(w28));
    precise float fs32 = asfloat(0x2F800000u) * fs;        // 2^-32
    precise float h16 = asfloat(0x37800000u) * fb;         // 2^-16
    precise float vr = mad(asfloat(0x37800000u), fb, u0);
    precise float fsi = trunc(fs32);
    precise float v = FrcT(vr);
    precise float nfsi = -fsi;
    precise float ur = mad(asfloat(0x2F800000u), fs, nfsi);
    precise float sv = sqrt(v);
    precise float omv = 1.0f - v;
    precise float dimx = (float)dims.x;
    precise float c = CosRev(ur);
    precise float dimy = (float)dims.y;
    precise float sn = SinRev(ur);
    precise float lx = c * sv;
    precise float lz = sqrt(omv);
    precise float ly = sn * sv;
    precise float m0p = lx * p.onb_2;
    precise bool lxz = lx == 0.0f;
    precise bool o2z = p.onb_2 == 0.0f;
    precise float m0 = select(lxz, 0.0f, m0p);
    precise float m1p = lx * p.onb_4;
    precise bool o4z = p.onb_4 == 0.0f;
    precise float m1 = select(lxz, 0.0f, m1p);
    precise float m2p = lx * p.onb_0;
    precise bool o0z = p.onb_0 == 0.0f;
    precise float m2 = select(lxz, 0.0f, m2p);
    precise float q0 = mad(ly, p.onb_1, m0);
    precise float q1 = mad(ly, p.onb_3, m1);
    precise float q2 = mad(ly, p.nrm_x, m2);
    precise float ra = mad(lz, p.nrm_y, q0);
    precise float rb = mad(lz, p.nrm_x, q1);
    precise float rc = mad(p.nrm_z, lz, q2);
    precise float scx = asfloat(scale.x);
    precise float jx0 = scx * tx0;
    precise float jx = jx0 + s.s00;
    precise float scy = asfloat(scale.y);
    precise float jy0 = scy * tx1;
    precise float jy = jy0 + s.s01;
    precise float ex0 = jx * dimx;
    precise float ex = ex0 + -0.5f;
    precise float ey0 = jy * dimy;
    precise float ey = ey0 + -0.5f;
    int ix = (int)ex;
    int iy = (int)ey;
    uint texX = WaveReadLaneFirst((uint)ix);
    uint texY = WaveReadLaneFirst((uint)iy);

    p.t0s28_w2 = dims.z;
    p.h16_scaled = h16;
    p.onb_2_zero = o2z;
    p.onb_4_zero = o4z;
    p.onb_0_zero = o0z;
    s.s02 = s02;
    s.s03 = kind;
    s.s04 = kind1;
    s.s05 = kind2;
    s.s06 = dims.x;
    s.s07 = dims.y;
    s.s08 = dimx;
    s.s09 = dimy;
    s.s10 = lx;
    s.s11 = asuint(lx);
    s.s12 = lz;
    s.s13 = ly;
    s.s14 = asuint(ly);
    s.ray_a_f = ra;
    s.ray_a = asuint(ra);
    s.ray_b_f = rb;
    s.ray_b = asuint(rb);
    s.ray_c = rc;
    s.s20 = scx;
    s.s21 = scy;
    s.s22 = texX;
    s.s23 = texY;
}
// ==== END C1 ====================================================================================================

// ==== BEGIN C2: GatherHistory (P4) ==============================================================================
// The 2x2 history gather around the probe's texel. Each in-range cell's history record (packed pixel, depth, packed
// normal + kind bits) is weighted by depth agreement; the weights gather the atlas colour, a facing weight, a
// cosine-weighted extra term and a history sum. After the two loops: the facing-weighted colour is normalised and
// scaled by an exposure word, turned into a luma, and the lane's sample weight is scaled by it.
// Outputs (History, names kept from U0; meaning [estimate]):
//   h00 = kind flag word (0, or 1.0f bits once a cell's kind rule picks it), h01 = rounded count term (uniform),
//   h02 = history average (float bits; the raw sum when no weight), h03 = h01 as float,
//   h04 = saturated luma term (0 when not facing), h05 = the lane's scaled sample weight (float bits, per lane).
// The caller branches on 0 < asfloat(h05) (that compare closes this region; C3 writes it).
// Loop shape kept as the translation: outer over x (2 trips), inner over y (2 trips), no unroll, no trip cap.
History GatherHistory(Probe p, Setup s, uint lane)
{
    History h = (History)0;
    uint tbl0 = Table0Base();
    uint tbl1 = Table1Base();
    precise float recDepth = asfloat(p.rec_w1);

    uint  kindFlag = 0u;        // flag word
    precise float accB = 0.0f;  // weighted atlas .z
    precise float accG = 0.0f;  // weighted atlas .y
    precise float accR = 0.0f;  // weighted atlas .x
    precise float wSum = 0.0f;  // depth weight sum
    uint  histBits = 0u;        // weighted history sum, as float bits
    precise float wFace = 0.0f; // facing weight sum
    precise float wCos = 0.0f;  // cosine-weighted extra sum

    uint gx = 0u;
    [loop] do
    {
        int cx = (int)(gx + s.s22);
        uint gy = 0u;
        [loop] do
        {
            int cy = (int)(gy + s.s23);
            if ((cy | cx) < 0)
                continue;
            if (or(s.s06 <= (uint)cx, s.s07 <= (uint)cy))
                continue;
            uint cell = s.s06 * (uint)cy + (uint)cx;
            uint wRec = TableWordAt(tbl1, 160u);
            ByteAddressBuffer recs = ResourceDescriptorHeap[HeapIndexSrv(wRec)];
            uint4 rec = recs.Load4(RawOff(OffsetAdd(cell * 12u, SrvByteBase(wRec))));
            precise float depth = asfloat(rec.y);
            precise bool noDepth = !(depth >= 0.0f);
            if (noDepth)
                continue;

            // Packed normal (8:8:8) and kind bits.
            uint nrmPack = rec.z;
            precise float n8 = (float)((nrmPack >> 8u) & 255u);
            precise float n0 = (float)(nrmPack & 255u);
            precise float n16 = (float)((nrmPack >> 16u) & 255u);
            uint top = nrmPack >> 24u;
            uint kind = top & 3u;
            uint pixX = rec.x & 8191u;
            precise float u8 = asfloat(0x3B808081u) * n8;
            precise float u0 = asfloat(0x3B808081u) * n0;
            precise float u16 = asfloat(0x3B808081u) * n16;
            uint pixY = (rec.x >> 13u) & 8191u;
            uint cls = top & 7u;
            precise float sx = u8 * 2.0f;
            precise float nx = sx + -1.0f;
            precise float sy = u0 * 2.0f;
            precise float ny = sy + -1.0f;
            precise float sz = u16 * 2.0f;
            precise float nz = sz + -1.0f;
            bool kindIs1 = kind == 1u;
            precise float depthFloor = max(asfloat(0x3727C5ACu), recDepth);
            precise float nx2 = nx * nx;
            bool clsIs2 = cls == 2u;
            precise float depthOff = depth + asfloat(s.s02);
            precise float ny2 = ny * ny;
            precise float nxy2 = ny2 + nx2;
            uint texRow = (cell >> 5u) & 134217720u;
            precise float invFloor = 1.0f / depthFloor;
            precise float dOff = depthOff - recDepth;
            precise float nz2 = nz * nz;
            precise float len2 = nz2 + nxy2;
            precise float dRaw = depth - recDepth;
            precise float rl = rsqrt(len2);
            precise float aOff = abs(dOff);
            precise float relOff = aOff * invFloor;
            precise float aRaw = abs(dRaw);
            precise float relRaw = aRaw * invFloor;

            // Unit normal, its octahedral-style fold against the lane's ray.
            precise float vz = nz * rl;
            precise float vy = ny * rl;
            precise float vx = nx * rl;
            precise bool zUp = 0.0f <= vz;
            precise float t453 = LegacyMul(vy, s.ray_a_f);
            precise float t454 = mad(vx, s.ray_b_f, t453);
            precise float sgn = select(zUp, 1.0f, -1.0f);
            precise float t456 = mad(nz, rl, sgn);
            precise float t458 = LegacyMulB(sgn, vy);
            precise float cosRay = mad(vz, s.ray_c, t454);
            precise float inv456 = 1.0f / t456;
            precise float aCos = abs(cosRay);
            precise float t462 = 1.0f - aCos;
            precise float sinRay = sqrt(t462);
            precise float t468 = LegacyMul(vx, inv456);
            precise float t471 = LegacyMul(inv456, vy);
            precise float t475 = LegacyMul(t468, vy);
            precise float t476 = mad(t471, t458, -1.0f);
            precise float nsgn = -sgn;
            precise float t478 = mad(t468, vx, nsgn);
            precise float t479 = p.nrm_x * vx;
            precise float t482 = LegacyMulB(sgn, t475);
            precise float t486 = LegacyMul(t476, s.ray_a_f);
            precise float t489 = LegacyMul(t475, s.ray_a_f);
            precise float t490 = p.nrm_y * vy;
            precise float t491 = t490 + t479;
            precise float t492 = mad(t482, s.ray_b_f, t486);
            precise float t493 = mad(t478, s.ray_b_f, t489);
            precise float t494 = p.nrm_z * vz;
            precise float cosN = t494 + t491;
            precise float tanA = mad(t458, s.ray_c, t492);
            precise float tanB = mad(vx, s.ray_c, t493);
            precise float cosPos = MaxZeroT(cosN);

            // atan-style polynomial of min/max of the two tangent terms.
            precise float a505 = abs(tanA);
            precise float a506 = abs(tanB);
            precise float mx = max(a505, a506);
            precise float mn = min(a505, a506);
            precise bool aLess = a505 < a506;
            uint sgnB = 0x80000000u & asuint(tanB);
            uint sgnA = 0x80000000u & asuint(tanA);
            precise float mxEps = asfloat(0x1F800000u) + mx;
            precise float invMx = 1.0f / mxEps;
            precise float q = LegacyMul(mn, invMx);
            precise float c519 = mad(q, asfloat(0xBCCDF082u), asfloat(0x3D2BA368u));
            precise float c520 = mad(c519, q, asfloat(0x3DB4962Eu));
            precise float c521 = mad(c520, q, asfloat(0xBE7D450Eu));
            precise float c522 = mad(c521, q, asfloat(0x3BC9C25Au));
            precise float c523 = mad(c522, q, asfloat(0x3F22DFBEu));
            precise float c524 = -c523;
            precise float c525 = mad(c524, q, asfloat(0x3F7FFFBCu));
            precise float c526 = mad(c523, q, asfloat(0x36887C4Bu));
            precise bool below = 0.0f > cosRay;
            precise float ang = select(aLess, c525, c526);
            precise float nang = -ang;
            precise float t530 = mad(sinRay, nang, sinRay);
            precise float t532 = mad(nang, sinRay, 1.0f);
            precise float t538 = LegacyMul(ang, sinRay);
            precise float pxf = (float)pixX;
            precise float t541 = 1.0f - t530;
            uint selA = select(below, asuint(t532), asuint(t530));
            precise float pxc = 0.5f + pxf;
            uint selB = select(below, asuint(t541), asuint(t538));
            uint octA = selA ^ sgnA;
            uint texCol = (cell << 3u) & 2040u;
            precise float pyf = (float)pixY;
            uint octB = selB ^ sgnB;
            precise float npxc = -pxc;
            precise float offX = mad(s.s20, npxc, s.s00);
            precise bool above = 0.0f < cosRay;
            precise float pyc = 0.5f + pyf;
            precise float octAf = asfloat(octA);
            precise float octBf = asfloat(octB);
            precise float t557 = octAf - octBf;
            precise float t558 = octBf + octAf;
            precise float offXs = s.s08 * offX;
            precise float npyc = -pyc;
            precise float offY = mad(s.s21, npyc, s.s01);
            precise float t562 = mad(t557, 4.0f, 4.0f);
            precise float t563 = mad(t558, 4.0f, 4.0f);

            // Two typed history views at the cell (made at use).
            P05S3_TYPED_SRV(histB, 1, 3u);
            uint ti = TypedIdx(cell);
            float bY = histB.Load(ti).y;
            P05S3_TYPED_SRV(histA, 1, 2u);
            float aX = histA.Load(ti).x;

            precise float offYs = s.s09 * offY;
            uint octIx = (uint)t562;
            uint octIy = (uint)t563;
            precise float offY2 = offYs * offYs;
            uint octIxc = select(7u < octIx, 7u, octIx);
            uint octIyc = select(7u < octIy, 7u, octIy);
            bool anyKind = or(s.s05, s.s04);
            bool noKind = and(!s.s05, !s.s04);
            bool pick = select(kindIs1, noKind, anyKind);
            pick = select(clsIs2, noKind, pick);
            uint kindNew = select(pick, kindFlag, 0x3F800000u);
            precise float dist2 = mad(offXs, offXs, offY2);
            uint texY = texRow | octIxc;
            uint texX = texCol | octIyc;
            precise float relMinF = min(relRaw, relOff);
            uint relBits = asuint(relRaw) | asuint(relOff);
            precise float relMin = select((relBits & 0x7FFFFFFFu) == 0u, asfloat(relBits), relMinF);
            precise float distW = mad(0.25f, dist2, 1.0f);

            // The atlas texel of the cell's octahedral sub-tile.
            P05S3_TEX2D(atlas, 1, 7u);
            float4 col = atlas.Load(int3(texX, texY, 0));

            precise float rel4 = relMin * 4.0f;
            precise float relSat = saturate(rel4);
            precise float invDistW = 1.0f / distW;
            precise float wgt = 1.0f - relSat;
            precise float wCosT = wgt * cosPos;
            precise float wSumN = wSum + wgt;
            precise float wDist = invDistW * wgt;
            precise float face = select(above, 1.0f, 0.0f);
            precise float wCol = wDist * face;
            precise float wFaceN = mad(wDist, face, wFace);
            precise float bYf = (float)asuint(bY);
            precise float aXf = (float)asuint(aX);
            precise float histPrev = asfloat(histBits);
            precise float histT = wgt * bYf;
            precise float histN = histT + histPrev;
            precise float wCosA = aXf * wCosT;
            precise float wCosN = wCosA + wCos;
            precise float accBN = mad(wCol, col.z, accB);
            precise float accGN = mad(wCol, col.y, accG);
            precise float accRN = mad(wCol, col.x, accR);

            kindFlag = kindNew;
            accB = accBN;
            accG = accGN;
            accR = accRN;
            wSum = wSumN;
            histBits = asuint(histN);
            wFace = wFaceN;
            wCos = wCosN;
        } while (++gy != 2u);   // `continue` above comes here: the latch is the only join
    } while (++gx != 2u);

    // Facing-weighted colour: normalise and scale by the exposure word (table 0 slot 38).
    precise bool facing = 0.0f < wFace;
    precise float colB = accB;
    precise float colG = accG;
    precise float colR = accR;
    if (facing)
    {
        uint wExp = TableWordAt(tbl0, 1216u);
        ByteAddressBuffer expo = ResourceDescriptorHeap[HeapIndexSrv(wExp)];
        uint expBits = expo.Load(SrvByteBase(wExp));
        precise float invFace = 1.0f / wFace;
        precise float nR = LegacyMulA(accR, invFace);
        precise float nG = LegacyMulA(accG, invFace);
        precise float nB = LegacyMulA(accB, invFace);
        precise float ex = asfloat(expBits);
        colR = LegacyMulA(ex, nR);
        colG = LegacyMulA(ex, nG);
        colB = LegacyMulA(ex, nB);
    }

    precise float invW = 1.0f / wSum;
    precise float cosQ = 0.25f * wCos;
    precise float cosR = cosQ + 0.5f;
    precise bool haveW = 0.0f < wSum;
    uint cosU = (uint)cosR;
    precise float wNorm = wSum * invW;
    uint cnt = WaveReadLaneFirst(cosU);
    precise float invNorm = 1.0f / wNorm;
    precise float histF = asfloat(histBits);
    precise float histAvg = histF * invNorm;
    precise float histS = asfloat(0x3B808081u) * histAvg;
    uint histOut = select(haveW, asuint(histS), histBits);
    precise float lumG = asfloat(0x3F372474u) * colG;
    precise float l718 = select(facing, lumG, colG);
    precise float lumRG = mad(asfloat(0x3E59999Au), colR, l718);
    precise float l720 = select(facing, lumRG, colG);
    precise float cntF = (float)cnt;
    precise float l722 = select(facing, cntF, colR);
    precise float lum = mad(asfloat(0x3D93A92Au), colB, l720);
    precise float l724 = select(facing, lum, colG);
    precise float l725 = 0.125f * l722;
    precise float l726 = saturate(l725);
    precise float lumSat = select(facing, l726, 0.0f);
    precise float wLane = LegacyMul(l724, s.s12);
    precise float wOut = select(facing, wLane, s.s12);

    h.h00 = kindFlag;
    h.h01 = cnt;
    h.h02 = histOut;
    h.h03 = cntF;
    h.h04 = lumSat;
    h.h05 = asuint(wOut);
    return h;
}
// ==== END C2 ====================================================================================================

// ==== BEGIN C3: PackAndBudget (P5-P7) ===========================================================================
// Slot atomic with return, coverage add, f16 pack, lane 0's CDF loop, the stale-slot read, the budget. Fills the
// Probe fields made here; returns the first budget. n (the pack count) is read again after the loop (X3).
//
// The order of every float op, built-in op, wave op and LDS op follows the translation's P5-P7 in text order.
// Views are made at their use from the table word (X4); table words and the root constants are read here again
// (X5): nothing in this dispatch writes them.

// max(a, b) with the translator's signed-zero rule: when both are zeros (either sign) the result is the AND of the
// two bit patterns (so +0 wins over -0); otherwise the IEEE max.
float C3MaxSz(float a, float b)
{
    precise float m = max(a, b);
    uint ab = asuint(a);
    uint bb = asuint(b);
    precise float r = select(((ab | bb) & 0x7FFFFFFFu) == 0u, asfloat(ab & bb), m);
    return r;
}

// The translator's infinity test on a float's bits: its class code (0/1 NaN, 2 -inf, ..., 9 +inf) selects a bit
// of the mask 516 (bits 2 and 9). Integer only, written as the translation does it.
bool C3IsInfBits(uint x)
{
    uint ex = (x >> 23u) & 255u;
    uint mant = x & 8388607u;
    bool ex0 = ex == 0u;
    bool ex255 = ex == 255u;
    bool m0 = mant == 0u;
    bool quiet = (x & 4194304u) != 0u;
    uint c = select(m0, 6u, 7u);
    c = select(ex0, c, 8u);
    c = select(ex255, 9u, c);
    uint cneg = 11u - c;
    c = select((x >> 31u) != 0u, cneg, c);
    uint cnan = select(quiet, 1u, 0u);
    c = select(and(!m0, ex255), cnan, c);
    return ((516u >> c) & 1u) != 0u;
}

// The translator's unsigned divide of a 13-bit value by d through the f32 reciprocal: m = m0 + umulhi(m0, -d * m0),
// q = umulhi(x, m), then two correction steps. rcpBits = the shared WaveReadLaneFirst'ed reciprocal m0.
uint C3UDiv(uint x, uint d, uint m)
{
    uint q = (uint)(((uint64_t)x * (uint64_t)m) >> 32u);
    uint r = x - q * d;
    bool c1 = d <= r;
    uint q1 = select(c1, q + 1u, q);
    uint r1 = select(c1, r - d, r);
    bool c2 = d <= r1;
    return select(c2, q1 + 1u, q1);
}

uint PackAndBudget(uint3 gid, uint lane, Setup s, History h, inout Probe p)
{
    // ---- P5: pack the lane's direction into the next slot (lanes whose weight is above zero) -------------------
    uint m840 = s.s14;
    uint m841 = s.s11;
    precise bool pos = 0.0f < asfloat(h.h05);
    [branch] if (pos)
    {
        // octahedral-style fold of the 2D direction (s10, s13) with the arctangent polynomial
        precise float ax = abs(s.s10);
        precise float ay = abs(s.s13);
        precise float hi = max(ax, ay);
        precise float lo = min(ax, ay);
        precise float om = 1.0f - s.s12;
        precise bool xlt = ax < ay;
        precise float hie = asfloat(0x1F800000u) + hi;
        uint sx = 0x80000000u & s.s11;
        uint sy = 0x80000000u & s.s14;
        precise float rt = sqrt(om);
        precise float rh = 1.0f / hie;
        precise float t = lo * rh;
        precise float k1 = mad(t, asfloat(0xBCCDF082u), asfloat(0x3D2BA368u));
        precise float k2 = mad(k1, t, asfloat(0x3DB4962Eu));
        precise float k3 = mad(k2, t, asfloat(0xBE7D450Eu));
        precise float k4 = mad(k3, t, asfloat(0x3BC9C25Au));
        precise float k5 = mad(k4, t, asfloat(0x3F22DFBEu));
        precise float k6 = mad(k5, t, asfloat(0x36887C4Bu));
        precise float k5n = -k5;
        precise float k7 = mad(k5n, t, asfloat(0x3F7FFFBCu));
        precise float ang = select(xlt, k7, k6);
        precise float u0 = LegacyMulA(ang, rt);
        uint u0b = asuint(u0);
        precise float angn = -ang;
        precise float u1 = mad(angn, rt, rt);
        uint u1b = asuint(u1);
        uint e0 = u0b ^ sy;
        uint e1 = u1b ^ sx;
        uint slot;
        InterlockedAdd(lds[LDS_COUNT], 1u, slot);
        precise float f1 = asfloat(e1);
        precise float f0 = asfloat(e0);
        precise float dif = f1 - f0;
        precise float sum = f0 + f1;
        uint sumb = asuint(sum);
        precise float pd = mad(dif, 0.5f, 0.5f);
        uint hd = F32ToF16Rne(pd);
        uint wd = (e1 & 0xFFFF0000u) | hd;
        precise float ps = mad(sum, 0.5f, 0.5f);
        uint hs = F32ToF16Rne(ps);
        uint ws = (sumb & 0xFFFF0000u) | hs;
        uint packed = (wd << 16u) | ((ws << 16u) >> 16u);
        uint sb = slot << 3u;
        lds[(sb + 8u) >> 2u] = h.h05;
        lds[(sb + 12u) >> 2u] = packed;
        m840 = packed;
        m841 = sb;
    }

    // ---- P5: coverage add (lanes whose second weight is above zero) --------------------------------------------
    precise bool cov = 0.0f < h.h04;
    precise float cv = 255.0f * h.h04;
    precise float cvs = select(cov, cv, asfloat(m840));
    uint cvb = asuint(cvs);
    uint caddr = select(cov, 0u, m841);
    uint cvi = (uint)cvs;
    uint cval = select(cov, cvi, cvb);
    [branch] if (cov)
    {
        InterlockedAdd(lds[caddr >> 2u], cval);
    }

    uint cover = lds[LDS_COVER];
    uint n = WaveReadLaneFirst(lds[LDS_COUNT]);   // X3: the pack count, uniform (one wave per group)
    precise float coverf = (float)cover;
    precise float covFrac = asfloat(0x39008081u) * coverf;

    // ---- P6: lane 0's running sums over the packed slots and the deviation term (slot 2 read even when n < 2) ---
    [branch] if (lane == 0u)
    {
        bool few = 2u > n;
        uint first = lds[LDS_SLOT0];
        precise float firstf = asfloat(first);
        precise float sq0 = firstf * firstf;
        uint tot = first;
        precise float sq = sq0;
        [branch] if (!few)
        {
            uint g = 0u;
            uint j = 1u;
            uint totj = first;
            precise float sqj = sq0;
            precise float pre = 0.0f;
            [loop] for (;;)
            {
                uint j8 = j << 3u;
                uint jn = j + 1u;
                bool last = jn == n;
                uint idx = (j8 + 8u) >> 2u;
                uint vb = lds[idx];
                precise float v = asfloat(vb);
                precise float npre = v + pre;
                uint npreb = asuint(npre);
                precise float nsq = mad(v, v, sqj);
                precise float totf = asfloat(totj);
                precise float ntot = v + totf;
                uint ntotb = asuint(ntot);
                lds[idx] = npreb;
                uint g1 = g + 1u;
                bool cap = g1 >= TRIP_CAP;
                pre = npre;
                sqj = nsq;
                totj = ntotb;
                if (or(last, cap))
                {
                    break;   // this loop's cap ends the loop (no return)
                }
                g = g1;
                j = jn;
            }
            tot = totj;
            sq = sqj;
        }
        precise float nf = (float)n;
        precise float rn = 1.0f / nf;
        precise float totf2 = asfloat(tot);
        precise float mean = LegacyMul(totf2, rn);
        precise float msq = LegacyMul(sq, rn);
        precise float meann = -mean;
        precise float var = mad(meann, mean, msq);
        precise float avar = abs(var);
        precise float dev = sqrt(avar);
        lds[LDS_STD] = asuint(dev);
    }

    // ---- P7: the probe's score and budget inputs ---------------------------------------------------------------
    uint4 row1 = ud[1];                               // X5: root constants read here again (table 1 base, probe)
    uint probe = gid.x + row1.z;
    uint t0 = s.t0_base;                              // table 0 base, P0's read (C1 carries it)
    uint w16 = s.cfg_word;                            // the T1:16 word P0 read (C1 carries it); view at use (X4)
    ByteAddressBuffer cfg = ResourceDescriptorHeap[HeapIndexSrv(w16)];
    uint cfgBase = SrvByteBase0(w16);

    precise bool none = 0.0f >= covFrac;
    precise float rem = 1.0f - covFrac;
    precise float remz = MaxZeroT(rem);
    uint fade = asuint(remz);
    [branch] if (none)
    {
        // no coverage left: the fade stays max(0, 1 - coverage)
    }
    else
    {
        uint w80 = TableWordAt(t0, 2560u);
        Texture2D<float4> t80 = ResourceDescriptorHeap[HeapIndexUav(w80)];
        precise float tex0 = t80.Load(int3(0, 0, 0)).x;
        uint devb = lds[LDS_STD];
        uint w38 = TableWordAt(t0, 1216u);
        ByteAddressBuffer v38 = ResourceDescriptorHeap[HeapIndexSrv(w38)];
        uint k952 = v38.Load(SrvByteBase(w38));
        uint k955 = cfg.Load4(cfgBase + 448u).y;
        precise float devf = asfloat(devb);
        precise float e0 = asfloat(0xBFB8AA3Bu) * devf;
        precise float k952f = asfloat(k952);
        precise float e1 = LegacyMulA(k952f, e0);
        precise float e2 = LegacyMulB(e1, tex0);
        precise float k955f = asfloat(k955);
        precise float e3 = LegacyMulA(k955f, e2);
        precise float ex = exp2(e3);
        precise float ome = 1.0f - ex;
        precise float fd = LegacyMulB(ome, remz);
        fade = asuint(fd);
    }

    uint w4 = s.v4_word;                              // the T1:4 word P0 read (C1 carries it); view at use
    ByteAddressBuffer v4 = ResourceDescriptorHeap[HeapIndexSrv(w4)];
    uint4 q4 = v4.Load4(68u + SrvByteBase(w4));
    precise float nb = mad(s.s01, 2.0f, -1.0f);
    precise float na = mad(s.s00, 2.0f, -1.0f);
    precise float dimf = (float)p.t0s28_w2;
    uint4 q432 = cfg.Load4(cfgBase + 432u);
    precise float anb = abs(nb);
    precise float g992 = asfloat(0xBF59999Au) + anb;
    precise float q4y = asfloat(q4.y);
    precise float rq4y = 1.0f / q4y;
    precise float g995 = q4y * g992;
    precise float q432zf = (float)q432.z;
    precise float q4x = asfloat(q4.x);
    precise float g998 = mad(asfloat(0xBE19999Au), q4y, q4x);
    uint negDim = 0u - p.t0s28_w2;
    precise float sc0 = asfloat(0x40D55555u) * rq4y;
    uint sc0b = asuint(sc0);
    precise float sc1 = asfloat(0x40D55558u) * rq4y;
    uint sc1b = asuint(sc1);
    precise float ana = abs(na);
    precise float g998n = -g998;
    precise float g1006 = mad(q4x, ana, g998n);
    precise float g1007 = asfloat(0x3C2AAAABu) * q432zf;
    uint g1007b = asuint(g1007);
    uint sc0f = select(C3IsInfBits(sc0b), 0x7FFFFFFFu & sc0b, sc0b);
    uint sc1f = select(C3IsInfBits(sc1b), 0x7FFFFFFFu & sc1b, sc1b);
    precise float sc0ff = asfloat(sc0f);
    precise float g1059 = LegacyMulB(sc0ff, g1006);
    precise float g1060 = saturate(g1059);
    precise float g1062 = 0.5f * g1060;
    precise float sc1ff = asfloat(sc1f);
    precise float g1067 = LegacyMulB(sc1ff, g995);
    precise float g1068 = saturate(g1067);
    precise float g1069 = 0.5f * g1068;
    precise float g1077 = C3MaxSz(g1062, g1069);
    precise float rdim = 1.0f / dimf;
    p.p7_bits = asuint(rdim);
    precise float fadef = asfloat(fade);
    precise float g1088 = C3MaxSz(fadef, g1007);
    precise float g1096 = C3MaxSz(g1088, g1077);

    // the probe's texel: (pix_x, pix_y) / dim through the translator's reciprocal divide
    precise float rscaled = asfloat(0x4F7FFFFEu) * rdim;
    uint m0 = WaveReadLaneFirst((uint)rscaled);
    uint e = negDim * m0;
    uint m = m0 + (uint)(((uint64_t)m0 * (uint64_t)e) >> 32u);
    precise float h03m4 = -4.0f + h.h03;
    p.tex_x = C3UDiv(p.pix_x, p.t0s28_w2, m);
    p.tex_y = C3UDiv(p.pix_y, p.t0s28_w2, m);

    bool histMany = h.h01 > 1u;
    bool skipBudget = (p.rec_w0_top6 & 2u) != 0u;
    precise float g1140 = h03m4 * -0.5f;
    precise float g1141 = saturate(g1140);
    precise float h02f = asfloat(h.h02);
    precise float g1143 = -0.5f + h02f;
    precise float g1144 = 0.5f * g1141;
    precise float g1146 = g1143 + g1143;
    precise float g1147 = saturate(g1146);
    precise float g1155 = C3MaxSz(g1147, g1144);
    precise float h00f = asfloat(h.h00);
    precise float g1158 = 1.0f - h00f;
    precise float g1166 = C3MaxSz(g1155, g1158);
    precise float score = select(histMany, g1166, g1155);
    precise bool lowScore = asfloat(0x3C23D70Au) > score;
    p.low_score = lowScore;

    uint budget = 0u;
    [branch] if (!skipBudget)
    {
        bool m3 = s.s03 == 3u;
        bool r3 = (p.rec_w2_top8 & 23u) == 3u;
        uint w6 = TableWordAt(row1.y, 192u);
        Texture2D<float4> t6 = ResourceDescriptorHeap[HeapIndexUav(w6)];
        precise float d0 = t6.Load(int3(p.tex_x, p.tex_y, 0)).x;
        uint w8 = TableWordAt(row1.y, 256u);
        Texture2D<float4> t8 = ResourceDescriptorHeap[HeapIndexUav(w8)];
        precise float d1 = t8.Load(int3(p.tex_x, p.tex_y, 0)).x;
        precise float d0c = max(asfloat(0x38D1B717u), d0);
        precise float dd = d0 - d1;
        precise float rd0 = 1.0f / d0c;
        precise float rel = dd * rd0;
        precise float rels = saturate(rel);
        precise float relk = asfloat(0x40D55555u) * rels;
        precise float relks = saturate(relk);
        precise float relh = 0.5f * relks;
        bool half_it = or(r3, m3);
        precise float layersf = (float)p.layers;
        precise float g1205 = select(half_it, relh, relks);
        precise float g1214 = C3MaxSz(g1205, score);
        precise float g1215 = g1214 * layersf;
        budget = (uint)(int)g1215;
    }

    // ---- P7: the lane's ray cell, written to the per-lane ray record --------------------------------------------
    precise float ara = abs(s.ray_a_f);
    precise float arb = abs(s.ray_b_f);
    precise float rhi = max(ara, arb);
    precise float rlo = min(ara, arb);
    uint top3 = p.rec_w0_top6 << 3u;
    precise float q432wf = asfloat(q432.w);
    precise float g1225 = q432wf + g1096;
    precise float g1226 = saturate(g1225);
    uint ntop = top3 ^ 0xFFFFFFFFu;
    uint bit8 = 8u & ntop;
    precise float rhie = asfloat(0x1F800000u) + rhi;
    uint lvl = bit8 + 88u;
    precise bool rlt = ara < arb;
    uint lvl8 = lvl & 255u;
    precise float lvlf = (float)lvl8;
    precise float rrh = 1.0f / rhie;
    uint4 q64 = cfg.Load4(cfgBase + 64u);
    precise float g1240 = g1226 * lvlf;
    uint probe7 = probe << 7u;
    uint g1242 = (uint)g1240;
    precise float rt = LegacyMul(rlo, rrh);
    p.p7_first = WaveReadLaneFirst(g1242);
    precise float arc = abs(s.ray_c);
    precise float omc = 1.0f - arc;
    precise float j1 = mad(asfloat(0xBCCDF082u), rt, asfloat(0x3D2BA368u));
    precise float rsq = sqrt(omc);
    precise float j2 = mad(j1, rt, asfloat(0x3DB4962Eu));
    precise float j3 = mad(j2, rt, asfloat(0xBE7D450Eu));
    precise float j4 = mad(j3, rt, asfloat(0x3BC9C25Au));
    precise float j5 = mad(j4, rt, asfloat(0x3F22DFBEu));
    precise float j6 = mad(j5, rt, asfloat(0x36887C4Bu));
    precise float j5n = -j5;
    precise float j7 = mad(j5n, rt, asfloat(0x3F7FFFBCu));
    precise bool below = 0.0f > s.ray_c;
    precise float rang = select(rlt, j7, j6);
    precise float rangn = -rang;
    precise float o0 = mad(rsq, rangn, rsq);
    uint o0b = asuint(o0);
    precise float o1 = mad(rangn, rsq, 1.0f);
    uint o1b = asuint(o1);
    precise float o2 = LegacyMul(rang, rsq);
    uint o2b = asuint(o2);
    precise float o3 = 1.0f - o0;
    uint o3b = asuint(o3);
    uint ox = select(below, o1b, o0b);
    uint sgb = 0x80000000u & s.ray_b;
    uint oy = select(below, o3b, o2b);
    uint sga = 0x80000000u & s.ray_a;
    uint cyb = oy ^ sgb;
    uint cxb = ox ^ sga;
    precise float cy = asfloat(cyb);
    precise float uy = mad(cy, 0.5f, 0.5f);
    precise float cx = asfloat(cxb);
    precise float ux = mad(cx, 0.5f, 0.5f);
    precise bool yHi = 0.5f < uy;
    precise bool xHi = 0.5f < ux;
    uint quad = select(and(xHi, yHi), 1u, 0u);
    precise bool xLo = 0.5f > ux;
    quad = select(and(xLo, yHi), 2u, quad);
    precise bool yLo = 0.5f > uy;
    precise float acx = abs(cx);
    precise float bx = acx + -0.5f;
    precise float acy = abs(cy);
    precise float by = acy + -0.5f;
    precise float byh = by * 0.5f;
    precise float tx = mad(4095.5f, cy, 4095.5f);
    precise float ty = mad(4095.5f, cx, 4095.5f);
    bool fewLayers = p.layers < 2u;
    quad = select(and(yLo, xHi), 3u, quad);
    precise float edge = mad(0.5f, bx, byh);
    uint txi = (uint)tx;
    uint tyi = (uint)ty;
    bool laneHi = 31u < lane;
    uint quad4 = 4u | quad;
    precise bool outer = 0.0f < edge;
    uint qsel = select(outer, quad4, quad);
    uint cellw = ((txi << 13u) | tyi) | (qsel << 26u);
    uint cellf = select(laneHi, 0x80000000u | cellw, cellw);
    uint w12 = TableWordAt(row1.y, 384u);
    RWBuffer<float4> rays = ResourceDescriptorHeap[HeapIndexUav(w12)];
    float cellv = asfloat(cellf);
    rays[TypedIdx(probe7 + lane)] = float4(cellv, cellv, cellv, cellv);

    p.t1s4_w2 = q4.z;
    p.t1s4_w3 = q4.w;
    p.t0s28_w2_f = dimf;
    p.t1s4_w1_f = q4y;
    p.t1s4_w0_f = q4x;
    p.t1s16_w2 = q64.z;

    // ---- the main loop's invariants (made only when the loop runs: 2 layers or more) ---------------------------
    [branch] if (!fewLayers)
    {
        p.stride = q64.y * q64.x;
        uint k1333 = cfg.Load4(cfgBase + 32u).z;
        p.t1s16_w0 = cfg.Load4(cfgBase + 96u).x;
        uint w15 = TableWordAt(row1.y, 480u);
        ByteAddressBuffer v15 = ResourceDescriptorHeap[HeapIndexSrv(w15)];
        p.t1s15_w2 = v15.Load4(SrvByteBase0(w15) + 192u).z;
        uint w123 = TableWordAt(t0, 3936u);
        ByteAddressBuffer v123 = ResourceDescriptorHeap[HeapIndexSrv(w123)];
        uint b123 = SrvByteBase0(w123);
        p.t0s123_w3 = v123.Load4(b123 + 1856u).w;
        uint4 q2512 = v123.Load4(b123 + 2512u);
        uint k1375 = v123.Load4(b123 + 2352u).x;
        p.t0s123_w0 = k1375;
        uint tyn = p.tex_y + 1u;
        uint txn = p.tex_x + 1u;
        p.mul_a = p.t0s28_w2 * tyn;
        uint w122 = TableWordAt(t0, 3904u);
        ByteAddressBuffer v122 = ResourceDescriptorHeap[HeapIndexSrv(w122)];
        uint4 q48 = v122.Load4(SrvByteBase0(w122) + 48u);
        p.t0s122_w2 = q48.z;
        p.t0s122_w3 = q48.w;
        uint k1398 = v123.Load4(b123 + 2832u).y;
        p.zero_a = q2512.z == 0u;
        precise float k1375f = asfloat(k1375);
        precise bool aLt = k1375f < -1.0f;
        precise bool aGt = k1375f > -1.0f;
        p.test_a = aLt != aGt;   // never both true, so this is their or; an or() becomes one ordered-not-equal compare, which the driver lowers unordered
        p.zero_b = q2512.w == 0u;
        p.mul_b = p.t0s28_w2 * txn;
        p.seed_b = k1333 * 0x915F77F5u + 1013904223u;
        precise float k1398f = asfloat(k1398);
        precise bool bLt = k1398f < -1.0f;
        precise bool bGt = k1398f > -1.0f;
        p.test_b = bLt != bGt;   // as test_a
    }
    return budget;
}
// ==== END C3 ====================================================================================================

#endif // P05S3_PRE_HLSLI
