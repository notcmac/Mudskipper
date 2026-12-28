// p05s3_place.hlsli - the two placement attempts of the hand program for 39f0e9aeb156a61c: the first attempt (R1)
// and the retry attempt (R5a), each with its own material table (they are not the same ops). Our own code.
// Each unit replaces only the body between its BEGIN / END markers (U0 wrote stubs with the final signatures).
#ifndef P05S3_PLACE_HLSLI
#define P05S3_PLACE_HLSLI
#include "p05s3_common.hlsli"

// ==== BEGIN C4: PlaceFirst, MaterialMaskA (R1) ==================================================================
// The first placement attempt of a layer: a hashed jitter inside the probe's tile, the screen pixel it lands on,
// the view ray through it, the scene reads at that pixel (depth, tile bits, material id, normal, surface words),
// the material's flag word, the shading-normal choice, the probe's tangent frame, the coverage weight, the
// occupancy test of the coarse grid, and the cascade-space position the cell search starts from.
// Every float op, built-in op and wave op is the translation's, in its order (see the exactness rules in
// p05s3_common.hlsli). Integer helpers that only feed addresses may be written in any order.

static const uint PF_HASH_MUL = 2438952949u;   // the hash's multiplier (as an unsigned word)
static const uint PF_HASH_ADD = 1013904223u;   // the hash's increment

// min(a, b) with the translator's signed-zero rule: when both are zeros the result is the OR of their bits.
float PfMinZ(float a, float b)
{
    precise float m = min(a, b);
    uint o = asuint(a) | asuint(b);
    precise float r = select((o & 0x7FFFFFFFu) == 0u, asfloat(o), m);
    return r;
}

// Octahedral fold of a signed 2D code (ex, ey) into an unnormalised direction (x, y, z), in the translator's form
// (max of the value with itself and its zero fix, saturate, sign moved by bits).
void PfOctFold(float ex, float ey, out float ox, out float oy, out float oz)
{
    precise float ax = abs(ex);
    precise float t0 = 1.0f - ax;
    precise bool sx = 0.0f <= ex;
    precise float ay = abs(ey);
    precise float z = t0 - ay;
    precise float nz = -z;
    precise float m = max(nz, nz);
    precise float c = select((asuint(nz) & 0x7FFFFFFFu) == 0u, nz, m);
    precise float t = saturate(c);
    uint tb = asuint(t);
    uint tn = tb ^ 0x80000000u;
    precise bool sy = 0.0f <= ey;
    precise float x = ex + asfloat(select(sx, tn, tb));
    precise float y = ey + asfloat(select(sy, tn, tb));
    ox = x;
    oy = y;
    oz = z;
}

// The flag word of a material id (1..29; 0 and the ids not listed give 0).
uint MaterialMaskA(uint material)
{
#if P05S3_MASK == 0
    switch (material)
    {
    case 1u:  return 1u;
    case 2u:  return 4u;
    case 3u:  return 2u;
    case 4u:  return 64u;
    case 5u:  return 16u;
    case 6u:  return 128u;
    case 7u:  return 8u;
    case 8u:  return 4096u;
    case 9u:  return 512u;
    case 10u: return 16384u;
    case 11u: return 32768u;
    case 12u: return 98304u;
    case 28u: return 262144u;
    case 29u: return 8224u;
    case 13u: return 5u;
    case 14u: return 32769u;
    case 15u: return 98305u;
    case 16u: return 3u;
    case 17u: return 4097u;
    case 18u: return 12u;
    case 19u: return 44u;
    case 20u: return 10u;
    case 21u: return 1058u;
    case 22u: return 1570u;
    case 23u: return 576u;
    case 24u: return 32832u;
    case 25u: return 33280u;
    case 26u: return 135168u;
    case 27u: return 135184u;
    default:  return 0u;
    }
#else
    uint r = select(material == 27u, 135184u, 0u);
    r = select(material == 26u, 135168u, r);
    r = select(material == 25u, 33280u, r);
    r = select(material == 24u, 32832u, r);
    r = select(material == 23u, 576u, r);
    r = select(material == 22u, 1570u, r);
    r = select(material == 21u, 1058u, r);
    r = select(material == 20u, 10u, r);
    r = select(material == 19u, 44u, r);
    r = select(material == 18u, 12u, r);
    r = select(material == 17u, 4097u, r);
    r = select(material == 16u, 3u, r);
    r = select(material == 15u, 98305u, r);
    r = select(material == 14u, 32769u, r);
    r = select(material == 13u, 5u, r);
    r = select(material == 29u, 8224u, r);
    r = select(material == 28u, 262144u, r);
    r = select(material == 12u, 98304u, r);
    r = select(material == 11u, 32768u, r);
    r = select(material == 10u, 16384u, r);
    r = select(material == 9u, 512u, r);
    r = select(material == 8u, 4096u, r);
    r = select(material == 7u, 8u, r);
    r = select(material == 6u, 128u, r);
    r = select(material == 5u, 16u, r);
    r = select(material == 4u, 64u, r);
    r = select(material == 3u, 2u, r);
    r = select(material == 2u, 4u, r);
    r = select(material == 1u, 1u, r);
    return r;
#endif
}

// The two record lookups keyed by the packed surface id: the id's entry (48 bytes, word 3) gives a second index
// whose entry (32 bytes, word 6) is returned.
uint PfIdRecord(uint packedId)
{
    uint off49 = (packedId * 48u) | 12u;
    uint w49 = TableWord0(49u);
    ByteAddressBuffer v49 = ResourceDescriptorHeap[HeapIndexSrv(w49)];
    uint e49 = v49.Load(RawOff(OffsetAdd(off49, SrvByteBase(w49))));
    uint off8 = ((e49 >> 16u) << 5u) | 24u;
    uint w8 = TableWord0(8u);
    ByteAddressBuffer v8 = ResourceDescriptorHeap[HeapIndexSrv(w8)];
    return v8.Load(RawOff(OffsetAdd(off8, SrvByteBase(w8))));
}

// Fraction with the 1-ulp clamp (FrcT), in a form dxc does not fold into the following multiply-add: the clamp
// word has `zero` added, which the caller passes as a value that is 0 on every reachable path (dxc cannot see
// that, so it keeps the select after the frac, as the translation has it).
float PfFrcT(float x, uint zero)
{
    precise float f = frac(x);
    precise bool one = f >= 1.0f;
    precise float r = select(one, asfloat(0x3F7FFFFFu + zero), f);
    return r;
}

// The coverage code of a surface word: its high nibble scaled to [0, 1] (bits).
uint PfCoverCode(float w)
{
    precise float s = 255.0f * w;
    uint q = WaveReadLaneFirst((uint)s);
    uint n = ((q >> 4u) & 15u) & 255u;
    precise float f = (float)n;
    precise float r = asfloat(0x3D888889u) * f;
    return asuint(r);
}

// First attempt for layer ls.layer: the jittered position, the depth and normal reads, the material, the world
// position and the cascade-space input of the cell search.
First PlaceFirst(uint3 gid, Probe p, LoopState ls)
{
    First a = (First)0;

    // The two views this attempt reads that the translation made before the loop (X4: made here). They are made
    // first, so their two heap-index clamps lead the op list (E1 allows exactly these two).
    uint w4 = TableWord1(4u);
    ByteAddressBuffer cam = ResourceDescriptorHeap[HeapIndexSrv(w4)];
    uint camBase = SrvByteBase(w4);
    uint w28 = TableWord0(28u);
    ByteAddressBuffer lim = ResourceDescriptorHeap[HeapIndexSrv(w28)];
    uint limBase = SrvByteBase(w28);

    // --- the tile's jitter window and the hashed sample in it ----------------------------------------------
    precise float hiX = p.t1s4_w1_f + -1.0f;
    uint baseX = p.t0s28_w2 * p.tex_x;
    precise float hiY = p.t1s4_w0_f + -1.0f;
    precise float fMulB = (float)p.mul_b;
    precise float fMulA = (float)p.mul_a;
    precise float fBaseX = (float)baseX;
    uint baseY = p.t0s28_w2 * p.tex_y;
    precise float limA = PfMinZ(fMulB, hiY);
    precise float limB = PfMinZ(fMulA, hiX);
    precise float fBaseY = (float)baseY;
    precise float spanA = limA - fBaseX;
    precise float spanB = limB - fBaseY;
    precise float halfA = 0.5f * spanA;
    precise float halfB = 0.5f * spanB;
    uint iHalfA = (uint)halfA;
    uint cA = WaveReadLaneFirst(iHalfA);
    uint iHalfB = (uint)halfB;
    uint ctrA = cA + baseX;
    uint cB = WaveReadLaneFirst(iHalfB);
    precise float fCtrA = (float)ctrA;
    precise float fCA = (float)cA;
    uint ctrB = cB + baseY;
    uint wCtrA = WaveReadLaneFirst(asuint(fCtrA));
    uint hy = p.tex_y * PF_HASH_MUL;
    precise float fCtrB = (float)ctrB;
    uint s1 = hy + PF_HASH_ADD;
    uint hx = p.tex_x * PF_HASH_MUL;
    uint h3 = s1 * p.seed_b;
    uint hl = ls.layer * PF_HASH_MUL;
    uint h5 = h3 + hx;
    uint s2 = hl + PF_HASH_ADD;
    uint s3 = h5 + PF_HASH_ADD;
    uint wCtrB = WaveReadLaneFirst(asuint(fCtrB));
    uint h6 = s3 * s2;
    uint wCA = WaveReadLaneFirst(asuint(fCA));
    uint h7 = h6 + s1;
    precise float fCB = (float)cB;
    uint h8 = s3 * h7;
    uint h9 = h7 >> 16u;
    uint h10 = h8 + s2;
    uint h11 = h7 * h10;
    uint h12 = s3 >> 16u;
    uint h13 = h11 + p.seed_b;
    uint h14 = h9 ^ h7;
    uint h15 = h13 >> 16u;
    uint mixS = h12 ^ s3;
    uint h16 = h15 ^ h13;
    uint wCB = WaveReadLaneFirst(asuint(fCB));
    uint h17 = h14 * h16;
    uint h18 = h17 + mixS;
    uint pick = (h18 & 63u) & 255u;
    precise float fPick = (float)pick;
    precise float jA0 = asfloat(0x3F413FA9u) * fPick;
    precise float jA1 = jA0 + 0.5f;
    precise float jB0 = asfloat(0x3F11E10Du) * fPick;
    precise float jB1 = jB0 + 0.5f;
    uint zero13 = ls.layer >> 13u;   // 0: the layer never passes the 4096 trip cap
    precise float fa = PfFrcT(jA1, zero13);
    precise float fb = PfFrcT(jB1, zero13);
    precise float ua = fa * 2.0f;
    precise float sa = ua + -1.0f;
    precise float ub = fb * 2.0f;
    precise float sb = ub + -1.0f;
    precise float jScale = asfloat(p.t1s16_w0);
    precise float ja = jScale * sa;
    precise float jb = jScale * sb;

    // --- the camera rows (view T1:4) -------------------------------------------------------------------------
    uint4 row0 = cam.Load4(8u + camBase);
    uint4 row1 = cam.Load4(24u + camBase);
    uint4 row2 = cam.Load4(40u + camBase);
    precise float fCAf = asfloat(wCA);
    precise float fCtrAf = asfloat(wCtrA);
    precise float qa = fCAf * ja;
    precise float posA = qa + fCtrAf;
    precise float fCBf = asfloat(wCB);
    precise float fCtrBf = asfloat(wCtrB);
    precise float qb = fCBf * jb;
    precise float posB = qb + fCtrBf;
    precise float cpA = PfMinZ(posA, hiY);
    precise float cpB = PfMinZ(posB, hiX);
    uint ipA = (uint)cpA;
    uint ipB = (uint)cpB;
    uint px = WaveReadLaneFirst(ipA);
    uint py = WaveReadLaneFirst(ipB);
    precise float fpx = (float)px;
    precise float fpy = (float)py;
    uint pyTile = py >> 4u;
    precise float cx0 = fpx + 0.5f;
    precise float cx = cx0 * 2.0f;
    precise float cy0 = fpy + 0.5f;
    precise float cy = cy0 * 2.0f;
    precise float sclX = asfloat(p.t1s4_w2);
    precise float ndcX = mad(cx, sclX, -1.0f);
    precise float ncy = -cy;
    precise float sclY = asfloat(p.t1s4_w3);
    precise float ndcY = mad(ncy, sclY, 1.0f);
    precise float r0 = mad(asfloat(row0.w), ndcY, asfloat(row1.x));
    precise float r1 = mad(asfloat(row1.z), ndcY, asfloat(row1.w));
    precise float r2 = mad(asfloat(row2.y), ndcY, asfloat(row2.z));
    precise float dirX = mad(asfloat(row0.z), ndcX, r0);
    precise float dirY = mad(asfloat(row1.y), ndcX, r1);
    precise float dirZ = mad(asfloat(row2.x), ndcX, r2);

    // --- the scene reads at the pixel -------------------------------------------------------------------------
    P05S3_TEX2D(depthTex, 0, 86u);
    precise float depth = depthTex.Load(int3(px, py, 0)).x;
    uint w31 = TableWord0(31u);
    ByteAddressBuffer scn = ResourceDescriptorHeap[HeapIndexSrv(w31)];
    uint scnBase = SrvByteBase(w31);
    uint2 dims = scn.Load2(900u + scnBase);
    uint lastY = dims.y - 1u;
    uint lastX = dims.x - 1u;
    uint tY = select(lastY < pyTile, lastY, pyTile);
    uint tX = select(lastX < px, lastX, px);
    P05S3_TEX2DU(tileTex, 0, 61u);
    uint tileBits = tileTex.Load(int3(tX, tY, 0)).x;
    uint tileBit = 1u << ((py & 15u) & 31u);
    uint tileW = WaveReadLaneFirst(tileBits);
    bool inTile = (tileW & tileBit) != 0u;
    P05S3_TEX2DU(idTex, 0, 58u);
    uint idY = idTex.Load(int3(px, py, 0)).y;
    P05S3_TEX2D(t70, 0, 70u);
    precise float w70 = t70.Load(int3(px, py, 0)).w;
    uint kind = WaveReadLaneFirst(idY);
    P05S3_TEX2D(t108, 0, 108u);
    float4 g108 = t108.Load(int3(px, py, 0));
    precise float m255 = 255.0f * w70;
    P05S3_TEX2D(t78, 0, 78u);
    float4 g78 = t78.Load(int3(px, py, 0));
    uint covBits = asuint(g78.w);
    uint im = (uint)m255;
    P05S3_TEX2D(t95, 0, 95u);
    float4 g95 = t95.Load(int3(px, py, 0));
    P05S3_TEX2D(t113, 0, 113u);
    float4 g113 = t113.Load(int3(px, py, 0));
    uint g113wBits = asuint(g113.w);
    uint matW = WaveReadLaneFirst(im);
    uint material = matW & 31u;
    precise float e0 = 255.0f * g108.y;
    precise float e1 = 255.0f * g108.z;
    precise float e2 = 255.0f * g108.w;
    uint i0 = (uint)e0;
    uint k0 = WaveReadLaneFirst(i0);
    uint i1 = (uint)e1;
    uint k1 = WaveReadLaneFirst(i1);
    uint i2 = (uint)e2;
    uint k01 = (k1 << 8u) | k0;
    uint k2 = WaveReadLaneFirst(i2);
    uint k012 = k01 | (k2 << 16u);
    uint ox = k01 & 4095u;
    uint oy = (k012 >> 12u) & 4095u;
    precise float fox = (float)ox;
    precise float foy = (float)oy;
    precise float sox = asfloat(0x39800801u) * fox;
    precise float soy = asfloat(0x39800801u) * foy;
    precise float ex0 = sox * 2.0f;
    precise float ex = ex0 + -1.0f;
    precise float ey0 = soy * 2.0f;
    precise float ey = ey0 + -1.0f;
    float ux, uy, uz;
    PfOctFold(ex, ey, ux, uy, uz);
    precise float uyy = uy * uy;
    precise float uxx = ux * ux;
    precise float us0 = uxx + uyy;
    precise float uzz = uz * uz;
    precise float us1 = uzz + us0;
    precise float urn = rsqrt(us1);
    precise float e3 = 255.0f * g95.z;
    uint i3 = (uint)e3;
    precise float nX = ux * urn;
    uint k3 = WaveReadLaneFirst(i3);
    precise float e4 = 255.0f * g95.w;
    precise float nY = uy * urn;
    precise float nZ = uz * urn;
    uint i4 = (uint)e4;
    uint k4 = WaveReadLaneFirst(i4);
    uint k4s = k4 << 8u;
    uint mask = 0u;
    if (material != 0u)
    {
        mask = WaveReadLaneFirst(MaterialMaskA(material));
    }
    uint nXb = asuint(nX);
    uint nYb = asuint(nY);
    uint nZb = asuint(nZ);

    // --- the extra weight of the surface --------------------------------------------------------------------
    uint packedId = k4s | k3;
    uint m128 = matW & 128u;
    precise float inv95 = 1.0f - g95.y;
    uint inv95Bits = asuint(inv95);
    uint flagWord = scn.Load(1804u + scnBase);
    bool noExtra = (flagWord & 2097152u) == 0u;
    precise float extra = 0.0f;
    if (!noExtra)
    {
        uint k7 = kind & 7u;
        if (k7 == 2u)
        {
            precise float e = (float)((m128 >> 7u) & 255u);
            extra = e;
        }
        else
        {
            bool skip = and((kind & 3u) != 1u, k7 != 0u);
            if (!skip)
            {
                uint rec = PfIdRecord(packedId);
                precise float e = asfloat(0x3B808081u) * (float)(rec & 255u);
                extra = e;
            }
        }
    }

    // --- the world position on the view ray (view T1:4 again) -----------------------------------------------
    uint2 nf = cam.Load2(8u + camBase);
    precise float farP = asfloat(nf.y) + 1.0f;
    uint farW = WaveReadLaneFirst(asuint(farP));
    precise float farU = asfloat(farW);
    precise float dz = farU - depth;
    precise float rdz = 1.0f / dz;
    precise float tScale = asfloat(nf.x) * rdz;
    precise float posX = LegacyMulB(tScale, dirX);
    precise float posY = LegacyMulB(tScale, dirY);
    precise float posZ = LegacyMulB(tScale, dirZ);

    // --- the height gap inside the tile ---------------------------------------------------------------------
    precise float gap = 0.0f;
    if (inTile)
    {
        uint fallback = select(p.test_a, p.t0s123_w0, p.t0s123_w3);
        P05S3_TEX2D(t116, 0, 116u);
        precise float d116 = t116.Load(int3(px, py, 0)).x;
        P05S3_TEX2D(t73, 0, 73u);
        precise float d73 = t73.Load(int3(px, py, 0)).x;
        precise bool n116 = !(0.0f < d116);
        precise bool n73 = !(0.0f < d73);
        uint hitBits = 0xC47A0000u;   // -1000.0
        if (!and(n73, n116))
        {
            precise bool nearer = !(d73 > d116);
            if (nearer)
            {
                uint q = cam.Load(8u + camBase);
                precise float dd = farU - d116;
                precise float rd = 1.0f / dd;
                precise float sc = LegacyMulA(asfloat(q), rd);
                precise float nb = -asfloat(p.t1s15_w2);
                precise float hv = mad(sc, dirZ, nb);
                hitBits = asuint(hv);
            }
            else
            {
                hitBits = scn.Load(880u + scnBase);
            }
        }
        precise float hit = asfloat(hitBits);
        precise bool gtm = -1000.0f < hit;
        precise bool ltm = -1000.0f > hit;
        bool valid = gtm != ltm;   // never both true, so this is their or (dxc would merge an or into one compare)
        precise float base15 = asfloat(p.t1s15_w2);
        precise float dzz = base15 - posZ;
        uint useBits = select(valid, hitBits, fallback);
        precise float sum = dzz + asfloat(useBits);
        precise float mz = MaxZeroT(sum);
        precise float gv = max(mz, asfloat(0x38D1B717u));
        gap = gv;
    }

    // --- the shading normal: the decoded one, a detail map, a blend, or the surface word ------------------
    uint flags;                      // material flags after the choice
    uint oXb, oYb, oZb;              // the chosen normal (bits)
    precise float fX, fY, fZ;        // the same normal as floats
    uint cov;                        // coverage word
    uint inv;                        // inverse-coverage word
    uint gXb, gYb, gZb;              // the alternative normal (bits)
    if ((mask & 128u) != 0u)
    {
        precise float d0 = g113.z * 2.0f;
        precise float dx = d0 + -1.0f;
        precise float d1 = g113.w * 2.0f;
        precise float dy = d1 + -1.0f;
        float vx, vy, vz;
        PfOctFold(dx, dy, vx, vy, vz);
        precise float vyy = vy * vy;
        precise float vxx = vx * vx;
        precise float vs0 = vxx + vyy;
        precise float vzz = vz * vz;
        precise float vs1 = vzz + vs0;
        precise float vrn = rsqrt(vs1);
        precise float gx = vx * vrn;
        precise float gy = vy * vrn;
        precise float gz = vz * vrn;
        flags = mask;
        oXb = nXb;
        oYb = nYb;
        oZb = nZb;
        fX = nX;
        fZ = nZ;
        cov = covBits;
        inv = inv95Bits;
        fY = nY;
        gZb = asuint(gz);
        gXb = asuint(gx);
        gYb = asuint(gy);
    }
    else
    {
        uint flg2 = mask;
        uint cov2 = 0u;
        uint inv2 = inv95Bits;
        uint oX2 = nXb;
        uint oY2 = nYb;
        uint oZ2 = nZb;
        precise float fX2 = nX;
        precise float fY2 = nY;
        precise float fZ2 = nZ;
        if ((mask & 9216u) != 0u)
        {
            precise float lin0 = p.t1s4_w0_f * fpy;
            precise float lin = lin0 + fpx;
            uint li = WaveReadLaneFirst((uint)lin);
            uint word = li >> 5u;
            uint bitL = 1u << (li & 31u);
            P05S3_TYPED_SRV(visBuf, 0, 12u);
            uint visW = WaveReadLaneFirst(asuint(visBuf[word].x));
            uint visHit = bitL & visW;
            bool vis1 = visHit != 0u;
            uint selX = select(vis1, nXb, 0u);
            uint selZ = select(vis1, nZb, 0x3F800000u);
            uint selY = select(vis1, nYb, 0u);
            uint mk;
            uint bitflag;
            uint invA;
            precise float aY, aZ, aX;
            uint covA;
            uint zb, xb, yb;
            if ((mask & 8192u) != 0u)
            {
                precise float e113 = 255.0f * g113.x;
                uint b113 = WaveReadLaneFirst((uint)e113) & 128u;
                uint flagT = 0u;
                if ((visHit | b113) != 0u)
                {
                    precise float e95 = 255.0f * g95.x;
                    flagT = (WaveReadLaneFirst((uint)e95) >> 6u) & 1u;
                }
                precise float inv78 = 1.0f - g78.w;
                uint mask16 = mask | 16u;
                uint rYb = 0u;
                uint rZb = 0x3F800000u;
                uint rXb = 0u;
                if (vis1)
                {
                    precise float lY = nY - nY;
                    precise float lX = nX - nX;
                    precise float lZ = nZ - nZ;
                    precise float mY = 0.0f * lY;
                    precise float qY = mY + nY;
                    precise float mX = 0.0f * lX;
                    precise float qX = mX + nX;
                    precise float mZ = 0.0f * lZ;
                    precise float qZ = mZ + nZ;
                    precise float qyy = qY * qY;
                    precise float qxx = qX * qX;
                    precise float qs0 = qxx + qyy;
                    precise float qzz = qZ * qZ;
                    precise float qs1 = qzz + qs0;
                    precise float qrn = rsqrt(qs1);
                    precise float rx = qX * qrn;
                    precise float ry = qY * qrn;
                    precise float rz = qZ * qrn;
                    rXb = asuint(rx);
                    rYb = asuint(ry);
                    rZb = asuint(rz);
                }
                mk = mask16;
                bitflag = flagT;
                invA = asuint(inv78);
                aY = nY;
                aZ = nZ;
                covA = g113wBits;
                zb = rZb;
                xb = rXb;
                yb = rYb;
                aX = nX;
            }
            else
            {
                uint mk0 = mask;
                uint bf0 = 0u;
                uint inv0 = inv95Bits;
                precise float y0 = nY;
                precise float z0 = nZ;
                uint zb0 = selZ;
                uint xb0 = selX;
                uint yb0 = selY;
                precise float x0 = nX;
                if ((mask & 1024u) != 0u)
                {
                    precise float e95x = 255.0f * g95.x;
                    precise bool full = !(1.0f > g113.z);
                    uint kx = WaveReadLaneFirst((uint)e95x);
                    precise float e113x = 255.0f * g113.x;
                    uint kA = WaveReadLaneFirst((uint)e113x);
                    precise float e113y = 255.0f * g113.y;
                    uint kB = WaveReadLaneFirst((uint)e113y);
                    precise float inv78b = 1.0f - g78.w;
                    uint detailId = ((kB << 8u) & 1792u) | kA;
                    precise float qY = nY;
                    precise float qZ = nZ;
                    precise float qX = nX;
                    if (!or(2047u == detailId, full))
                    {
                        precise float dScale = asfloat(p.t0s122_w3);
                        precise float dv = dScale * g78.z;
                        precise float du = dScale * g78.y;
                        precise float wB = 1.0f - g113.z;
                        P05S3_TEX2D(detailTex, 0, 53u);
                        float4 ds = detailTex.SampleLevel(smp_linear_wrap, float2(du, dv), 0.0f);
                        uint dOff = detailId << 5u;
                        uint dOff12 = dOff | 12u;
                        uint w40 = TableWord0(40u);
                        ByteAddressBuffer frames = ResourceDescriptorHeap[HeapIndexSrv(w40)];
                        uint fb40 = SrvByteBase(w40);
                        uint4 fq = frames.Load4(RawOff(OffsetAdd(dOff12, fb40)));
                        uint4 fv = frames.Load4(RawOff(OffsetAdd(dOff, fb40)));
                        precise float vb = asfloat(fv.y);
                        precise float qb2 = asfloat(fq.y);
                        precise float t98 = vb * qb2;
                        precise float va = asfloat(fv.x);
                        precise float qc = asfloat(fq.z);
                        precise float t01 = va * qc;
                        precise float vc = asfloat(fv.z);
                        precise float t03 = vc * qb2;
                        precise float qa2 = asfloat(fq.x);
                        precise float t05 = vb * qa2;
                        precise float t06 = va * qa2;
                        precise float t07 = t06 + t98;
                        precise float n01 = -t01;
                        precise float t09 = vc * qa2;
                        precise float t10 = t09 + n01;
                        precise float n03 = -t03;
                        precise float t12 = vb * qc;
                        precise float t13 = t12 + n03;
                        precise float n05 = -t05;
                        precise float t15 = va * qb2;
                        precise float t16 = t15 + n05;
                        precise float t17 = vc * qc;
                        precise float t18 = t17 + t07;
                        precise float t19 = t10 * t10;
                        precise float nqb = -qb2;
                        precise float t21 = nqb * t18;
                        precise float t22 = t21 + vb;
                        precise float t23 = t13 * t13;
                        precise float t24 = t23 + t19;
                        precise float nqa = -qa2;
                        precise float t26 = nqa * t18;
                        precise float t27 = t26 + va;
                        precise float nqc = -qc;
                        precise float t29 = nqc * t18;
                        precise float t30 = t29 + vc;
                        precise float t31 = t22 * t22;
                        precise float t32 = t16 * t16;
                        precise float t33 = t32 + t24;
                        precise float t34 = t27 * t27;
                        precise float t35 = t34 + t31;
                        precise float t36 = rsqrt(t33);
                        precise float t37 = t30 * t30;
                        precise float t38 = t37 + t35;
                        precise float t39 = rsqrt(t38);
                        precise float t40 = t36 * t10;
                        precise float t41 = t36 * t13;
                        precise float t42 = t36 * t16;
                        precise float t43 = t22 * t39;
                        precise float t44 = t27 * t39;
                        precise float s45 = ds.y * 2.0f;
                        precise float s46 = s45 + -1.0f;
                        precise float s47 = ds.x * 2.0f;
                        precise float s48 = s47 + -1.0f;
                        precise float dAmp = asfloat(p.t0s122_w2);
                        precise float s50 = dAmp * s46;
                        precise float s51 = dAmp * s48;
                        precise float s52 = t40 * s50;
                        precise float s53 = t41 * s50;
                        precise float s54 = t42 * s50;
                        precise float s55 = t43 * s51;
                        precise float s56 = s55 + s52;
                        precise float s57 = t44 * s51;
                        precise float s58 = s57 + s53;
                        precise float s59 = t30 * t39;
                        precise float s60 = wB * s56;
                        precise float s61 = s60 + nY;
                        precise float s62 = wB * s58;
                        precise float s63 = s62 + nX;
                        precise float s64 = s59 * s51;
                        precise float s65 = s64 + s54;
                        precise float s66 = s61 * s61;
                        precise float s67 = wB * s65;
                        precise float s68 = s67 + nZ;
                        precise float s69 = s63 * s63;
                        precise float s70 = s69 + s66;
                        precise float s71 = s68 * s68;
                        precise float s72 = s71 + s70;
                        precise float s73 = rsqrt(s72);
                        precise float s74 = s73 * s68;
                        precise float s75 = s73 * s61;
                        precise float s76 = s73 * s63;
                        qY = s75;
                        qZ = s74;
                        qX = s76;
                    }
                    precise float bY = select(vis1, nY, 0.0f);
                    precise float cY = bY - qY;
                    precise float bX = select(vis1, nX, 0.0f);
                    precise float cX = bX - qX;
                    precise float bZ = select(vis1, nZ, 1.0f);
                    precise float cZ = bZ - qZ;
                    uint bfK = (kx >> 6u) & 1u;
                    uint mask1 = mask | 1u;
                    precise float mY = 0.0f * cY;
                    precise float lY = mY + qY;
                    precise float mX = 0.0f * cX;
                    precise float lX = mX + qX;
                    precise float mZ = 0.0f * cZ;
                    precise float lZ = mZ + qZ;
                    precise float lyy = lY * lY;
                    precise float lxx = lX * lX;
                    precise float ls0 = lxx + lyy;
                    precise float lzz = lZ * lZ;
                    precise float ls1 = lzz + ls0;
                    precise float lrn = rsqrt(ls1);
                    precise float hx2 = lX * lrn;
                    precise float hy2 = lY * lrn;
                    precise float hz2 = lZ * lrn;
                    mk0 = mask1;
                    bf0 = bfK;
                    inv0 = asuint(inv78b);
                    y0 = qY;
                    z0 = qZ;
                    zb0 = asuint(hz2);
                    xb0 = asuint(hx2);
                    yb0 = asuint(hy2);
                    x0 = qX;
                }
                bitflag = WaveReadLaneFirst(bf0);
                mk = WaveReadLaneFirst(mk0);
                invA = inv0;
                aY = y0;
                aZ = z0;
                covA = 0u;
                zb = zb0;
                xb = xb0;
                yb = yb0;
                aX = x0;
            }
            uint m1024 = mk & 1024u;
            bool has1024 = m1024 != 0u;
            inv2 = invA;
            fY2 = aY;
            fZ2 = aZ;
            fX2 = aX;
            if ((m1024 | visHit) != 0u)
            {
                precise float inv78c = 1.0f - g78.w;
                bool noBit = bitflag == 0u;
                uint invS = select(has1024, asuint(inv78c), invA);
                inv2 = invS;
                if (!noBit)
                {
                    precise float pYf = asfloat(yb);
                    precise float dY0 = pYf - nY;
                    precise float dY1 = pYf - aY;
                    precise float pXf = asfloat(xb);
                    precise float dX0 = pXf - nX;
                    precise float dX1 = pXf - aX;
                    precise float pZf = asfloat(zb);
                    precise float dZ0 = pZf - nZ;
                    precise float mY0 = 0.0f * dY0;
                    precise float lY0 = mY0 + nY;
                    precise float mY1 = 0.0f * dY1;
                    precise float lY1 = mY1 + aY;
                    precise float dZ1 = pZf - aZ;
                    precise float mX0 = 0.0f * dX0;
                    precise float lX0 = mX0 + nX;
                    precise float mX1 = 0.0f * dX1;
                    precise float lX1 = mX1 + aX;
                    precise float yy0 = lY0 * lY0;
                    precise float yy1 = lY1 * lY1;
                    precise float mZ0 = 0.0f * dZ0;
                    precise float lZ0 = mZ0 + nZ;
                    precise float mZ1 = 0.0f * dZ1;
                    precise float lZ1 = mZ1 + aZ;
                    precise float xx0 = lX0 * lX0;
                    precise float ss0 = xx0 + yy0;
                    precise float xx1 = lX1 * lX1;
                    precise float ss1 = xx1 + yy1;
                    precise float zz0 = lZ0 * lZ0;
                    precise float st0 = zz0 + ss0;
                    precise float zz1 = lZ1 * lZ1;
                    precise float st1 = zz1 + ss1;
                    precise float rn0 = rsqrt(st0);
                    precise float rn1 = rsqrt(st1);
                    precise float oX0 = lX0 * rn0;
                    precise float oY0 = lY0 * rn0;
                    precise float oZ0 = lZ0 * rn0;
                    precise float oX1 = lX1 * rn1;
                    precise float oY1 = lY1 * rn1;
                    precise float oZ1 = lZ1 * rn1;
                    oX2 = asuint(oX0);
                    oY2 = asuint(oY0);
                    oZ2 = asuint(oZ0);
                    fY2 = oY1;
                    fZ2 = oZ1;
                    fX2 = oX1;
                }
            }
            flg2 = mk;
            cov2 = covA;
        }
        else if ((mask & 5u) != 5u)
        {
            uint f3 = mask;
            uint c3 = 0u;
            if ((mask & 32769u) == 32769u)
            {
            }
            else if ((mask & 3u) == 3u)
            {
            }
            else if ((mask & 4097u) == 4097u)
            {
            }
            else if (or((mask & 12u) == 12u, (mask & 10u) == 10u))
            {
                precise bool covPos = 0.0f < g78.w;
                f3 = select(covPos, mask | 16u, mask);
                c3 = covBits;
            }
            else if ((mask & 32832u) != 32832u)
            {
                uint f5 = mask;
                uint c5 = 0u;
                if ((mask & 4096u) != 0u)
                {
                    if (!or((mask & 16u) == 0u, (mask & 131072u) == 0u))
                    {
                        c5 = PfCoverCode(g78.w);
                    }
                }
                else if ((mask & 16u) != 0u)
                {
                    c5 = covBits;
                    if (material == 27u)
                    {
                        c5 = PfCoverCode(g78.w);
                    }
                }
                else
                {
                    uint f6 = mask;
                    uint c6 = 0u;
                    if (and((mask & 16896u) == 0u, (mask & 1u) == 0u))
                    {
                        precise bool cp = 0.0f < g78.w;
                        bool both = and(mask != 0u, cp);
                        f6 = select(both, mask | 16u, mask);
                        c6 = select(both, covBits, 0u);
                    }
                    f5 = WaveReadLaneFirst(f6);
                    c5 = c6;
                }
                f3 = f5;
                c3 = c5;
            }
            flg2 = f3;
            cov2 = c3;
        }
        flags = WaveReadLaneFirst(flg2);
        oXb = oX2;
        oYb = oY2;
        oZb = oZ2;
        fX = fX2;
        fZ = fZ2;
        cov = cov2;
        inv = inv2;
        fY = fY2;
        gZb = 0x3F800000u;
        gXb = 0u;
        gYb = 0u;
    }

    // --- the coverage weight and the final normal -----------------------------------------------------------
    precise float invF = asfloat(inv);
    precise float covF = asfloat(cov);
    precise float cw = invF * covF;
    precise float cws = saturate(cw);
    bool no128 = (flags & 128u) == 0u;
    uint k7b = kind & 7u;
    bool not5 = k7b != 5u;
    bool is5 = k7b == 5u;
    bool b10 = (1u & (flags >> 10u)) == 1u;
    bool keepO = or(is5, no128);
    uint sX = select(keepO, oXb, gXb);
    uint b7 = 1u & (flags >> 7u);
    bool no160 = (flags & 160u) == 0u;
    uint sY = select(keepO, oYb, gYb);
    uint sZ = select(keepO, oZb, gZb);
    bool b4 = (1u & (flags >> 4u)) == 1u;
    uint flagsNo11 = flags & 0xFFFFF7FFu;
    precise bool lt1 = 1.0f > invF;
    uint cwBits = select(b4, asuint(cws), 0u);
    bool clr = and(lt1, b10);
    uint flagsA = select(clr, flagsNo11, flags);
    bool b7s = b7 == 1u;
    uint flagsB = WaveReadLaneFirst(flagsA);
    uint gX7 = select(b7s, gXb, 0u);
    uint gZ7 = select(b7s, gZb, 0u);
    uint gY7 = select(b7s, gYb, 0u);
    uint covSel = select(no160, cwBits, cov);
    bool nb128 = (flagsB & 128u) == 0u;
    uint vY = select(nb128, sY, gY7);
    uint vX = select(nb128, sX, gX7);
    uint vZ = select(nb128, sZ, gZ7);
    if (!or(nb128, not5))
    {
        precise float wY0 = asfloat(0x3F7D70A4u) * fY;
        precise float wY = wY0 + asfloat(gY7);
        precise float wX0 = asfloat(0x3F7D70A4u) * fX;
        precise float wX = wX0 + asfloat(gX7);
        precise float wZ0 = asfloat(0x3F7D70A4u) * fZ;
        precise float wZ = wZ0 + asfloat(gZ7);
        precise float wyy = wY * wY;
        precise float wxx = wX * wX;
        precise float ws0 = wxx + wyy;
        precise float wzz = wZ * wZ;
        precise float ws1 = wzz + ws0;
        precise float wrn = rsqrt(ws1);
        precise float ax = wX * wrn;
        precise float ay = wY * wrn;
        precise float az = wZ * wrn;
        vX = asuint(ax);
        vY = asuint(ay);
        vZ = asuint(az);
    }

    // --- the tangent frame of the normal (branch-free form) and the hash of the pixel -----------------------
    precise float bnZ = asfloat(vZ);
    precise bool zPos = 0.0f <= bnZ;
    precise bool depthSet = !(0.0f == depth);
    uint hp0 = py * PF_HASH_MUL;
    uint hp1 = hp0 + PF_HASH_ADD;
    uint hp2 = px * PF_HASH_MUL;
    uint hp3 = hp1 * PF_HASH_MUL;
    precise float sgn = select(zPos, 1.0f, -1.0f);
    precise float sz = sgn + bnZ;
    uint hp4 = hp3 + hp2;
    uint hp5 = hp4 + PF_HASH_ADD;
    precise float rsz = 1.0f / sz;
    uint hp6 = hp5 * PF_HASH_MUL;
    precise float bnX = asfloat(vX);
    precise float sx = LegacyMulB(sgn, bnX);
    uint hp7 = hp6 + hp1;
    uint hp8 = hp7 >> 16u;
    uint hp9 = hp8 ^ hp7;
    uint hp10 = hp5 >> 16u;
    uint hp11 = hp9 * PF_HASH_MUL;
    precise float bnY = asfloat(vY);
    precise float bq = LegacyMul(rsz, bnY);
    uint hp12 = hp10 ^ hp5;
    uint hp13 = hp11 + hp12;
    uint hp14 = hp13 * PF_HASH_MUL;
    precise float bxy = LegacyMul(bq, bnX);
    uint hp15 = hp14 + hp9;
    uint hp16 = hp13 >> 16u;
    uint hp17 = hp15 >> 16u;
    bool k2s = k7b == 2u;
    precise float t1y = LegacyMulA(bxy, sgn);
    precise float nsgn = -sgn;
    precise float t1x = mad(bq, bnY, nsgn);
    precise float sxx = LegacyMul(sx, bnX);
    bool idFull = 65535u == packedId;
    precise float t2x = mad(sxx, rsz, -1.0f);
    uint depthBits = select(depthSet, asuint(tScale), 0xBF800000u);
    uint kind2 = kind;
    if (!or(idFull, k2s))
    {
        uint rec = PfIdRecord(packedId);
        kind2 = select((rec & 262144u) == 0u, kind, (kind & 0xFFFFFFF8u) | 2u);
    }
    uint kindW = WaveReadLaneFirst(kind2);
    precise bool extraPos = 0.0f < extra;
    uint hashA = hp16 ^ hp13;
    bool f18 = (flagsB & 262144u) != 0u;
    uint kindHi = kindW & 0xFFFFFFF8u;
    uint f16 = select(extraPos, 16u, 0u);
    uint kind2b = kindHi | 2u;
    uint hashB = hp17 ^ hp15;
    uint kindOut = select(extraPos, kind2b, kindW);
    uint f16w = WaveReadLaneFirst(f16);

    // --- the cover test against the probe's limit (view T0:28) ---------------------------------------------
    bool go = f18;
    if (!f18)
    {
        uint z = 0u;
        if ((flagsB & 16u) != 0u)
        {
            uint r = 0u;
            bool skip2 = or(k2s, or(k7b == 4u, (kind & 3u) == 1u));
            if (!skip2)
            {
                precise float limV = asfloat(lim.Load(2012u + limBase));
                precise float cs = asfloat(covSel);
                precise bool below = limV < cs;
                if (below)
                {
                    r = 0xFFFFFFFFu;
                }
                else
                {
                    uint k23 = kind & 23u;
                    precise bool csPos = 0.0f < cs;
                    r = select(and(k23 == 3u, csPos), 0xFFFFFFFFu, 0u);
                }
            }
            if (0xFFFFFFFFu == r)
            {
                z = 1u;
            }
        }
        go = 0u != z;
    }
    uint w2;
    if (go)
    {
        uint r20 = 0u;
        if (!idFull)
        {
            uint rec = PfIdRecord(packedId);
            r20 = (rec >> 20u) & 1u;
        }
        w2 = (r20 | f16w) ^ 1u;
    }
    else
    {
        w2 = f16w;
    }
    uint flagsC = WaveReadLaneFirst(w2);
    precise bool gapPos = 0.0f < gap;
    uint fc2 = flagsC | 2u;
    precise float dsel = select(depthSet, tScale, -1.0f);
    precise bool dNeg = !(0.0f <= dsel);
    uint fsel = select(p.test_b, fc2, flagsC);
    uint fsel2 = select(gapPos, fsel, flagsC);
    uint kb = (kind >> 1u) & 4u;
    uint flagsD = WaveReadLaneFirst(fsel2);

    // --- the coarse occupancy test ---------------------------------------------------------------------------
    uint depthOut = depthBits;
    if (!dNeg)
    {
        uint occ = 0u;
        if (!(p.t0s28_w2 > 16u))
        {
            if (!or(p.zero_b, p.zero_a))
            {
                P05S3_TEX2DU(occBits, 0, 56u);
                uint o = WaveReadLaneFirst(occBits.Load(int3(px >> 4u, pyTile, 0)).x);
                occ = select(o != 0u, 1u, 0u);
            }
        }
        else
        {
            if (!or(p.zero_b, p.zero_a))
            {
                uint ib = asuint(p.t0s28_w2_f);
                uint mA = (ib & 8388607u) | 8388608u;
                uint eA = (ib >> 23u) & 255u;
                bool normA = (eA - 1u) <= 250u;
                uint mB = (p.p7_bits & 8388607u) | 8388608u;
                uint prod = mA * mB;
                precise float absB = asfloat(p.p7_bits & 0x7FFFFFFFu);
                precise float expA = asfloat(ib & 0x7F800000u);
                precise float qs0 = absB * expA;
                precise float qs1 = qs0 * asfloat(0x34000000u);
                precise float fprod = (float)(int)prod;
                precise float q0 = fprod * qs1;
                precise float qr = round(q0);
                int qi = (int)qr;
                uint rem = p.p7_bits - (uint)qi;
                uint mR = (rem & 8388607u) | 8388608u;
                uint pr2 = (mA * mR) << 1u;
                int negA = 0 - (int)mA;
                uint c1 = select((int)pr2 > (int)mA, 1u, 0u);
                uint rem1 = rem - c1;
                uint c2 = select((int)pr2 < negA, 1u, 0u);
                uint rem2 = rem1 + c2;
                uint qbits = select(normA, rem2, p.p7_bits);
                precise float qf = asfloat(qbits);
                precise float gx0 = fpx * qf;
                precise float gy0 = fpy * qf;
                precise float gxf = floor(gx0);
                precise float gyf = floor(gy0);
                precise float gx1 = 0.5f + gxf;
                precise float gy1 = 0.5f + gyf;
                precise float gx2 = gx1 * p.t0s28_w2_f;
                precise float gy2 = gy1 * p.t0s28_w2_f;
                precise float gu = sclX * gx2;
                precise float gv = sclY * gy2;
                P05S3_TEX2D(occTex, 0, 56u);
                float4 g = occTex.Gather(smp_point_clamp, float2(gu, gv));
                uint o0 = WaveReadLaneFirst(asuint(g.x));
                uint o1 = WaveReadLaneFirst(asuint(g.y));
                uint o2 = WaveReadLaneFirst(asuint(g.z));
                uint o3 = WaveReadLaneFirst(asuint(g.w));
                bool all1 = and(o3 == 1u, and(o2 == 1u, and(o1 == 1u, o0 == 1u)));
                occ = select(all1, 1u, 0u);
            }
        }
        depthOut = select(0u == occ, depthBits, 0xBF800000u);
    }
    uint flagsOut = flagsD | kb;

    // --- the cascade-space start of the cell search (view T0:28 again) -------------------------------------
    uint4 stp = lim.Load4(1200u + limBase);
    uint stz = lim.Load(1292u + limBase);
    precise float sScale = asfloat(stp.w);
    precise float sOffX = asfloat(stp.x);
    precise float cxs = mad(sScale, posX, sOffX);
    precise float sOffY = asfloat(stp.y);
    precise float cys = mad(sScale, posY, sOffY);
    precise float sScaleZ = asfloat(stz);
    precise float sOffZ = asfloat(stp.z);
    precise float czs = mad(sScaleZ, posZ, sOffZ);

    // --- outputs --------------------------------------------------------------------------------------------
    a.a00 = hiX;
    a.a01 = asuint(hiX);
    a.a02 = hiY;
    a.a03 = asuint(hiY);
    a.a04 = s1;
    a.a05 = s3;
    a.a06 = mixS;
    a.a07 = jScale;
    a.a08 = fCAf;
    a.a09 = fCtrAf;
    a.a10 = fCBf;
    a.a11 = fCtrBf;
    a.pix_x = px;
    a.pix_y = py;
    a.a14 = sclX;
    a.a15 = sclY;
    a.a16 = asfloat(row2.y);
    a.a17 = asfloat(row2.z);
    a.a18 = asfloat(row2.x);
    a.a19 = lastY;
    a.a20 = lastX;
    a.a21 = noExtra;
    a.a22 = farU;
    a.pos_x = posX;
    a.pos_y = posY;
    a.pos_z = posZ;
    a.a26 = vX;
    a.a27 = vZ;
    a.a28 = vY;
    a.a29 = bnZ;
    a.a30 = bnX;
    a.a31 = sx;
    a.a32 = bnY;
    a.a33 = bxy;
    a.a34 = t1y;
    a.a35 = t1x;
    a.a36 = t2x;
    a.a37 = hashA;
    a.a38 = hashB;
    a.a39 = kindOut;
    a.a40 = depthOut;
    a.flags = flagsOut;
    a.a42 = sScale;
    a.a43 = sOffX;
    a.step_w0 = asuint(cxs);
    a.a45 = sOffY;
    a.step_w1 = asuint(cys);
    a.a47 = sScaleZ;
    a.a48 = sOffZ;
    a.step_w2 = asuint(czs);
    return a;
}
// ==== END C4 ====================================================================================================

// ==== BEGIN C5: PlaceRetry, MaterialMaskB (R5a) =================================================================
// The retry attempt. It is the first attempt's steps again, in the retry's own order and with its own material
// table; the two are not the same op list, so they stay two functions.
//
// Views (X4) and table words (X5). The retry reads twelve views that the translation made once before the main loop.
// Here each is made again next to its load, from its table word, read again at the use (P05S3_CUT 2). With CUT 0/1
// the words are read once at the top of the attempt instead (attribution only). The views the translation itself
// makes inside the retry are made at the same places as there. P05S3_PIN 1 adds the always-zero term
// ((g2 >> 12) << 5) to every table byte offset read here (g2 <= 4095 on every trip that reaches this code).
// The unit harness (UNIT_TEST_C5) defines C5_VIEWS_FROM_INPUTS and gives the pre-loop views, their byte bases, the
// table list and the table-0 base from its input words, so the E1 data-flow check can line them up with the
// translation's live-ins. Every other line is the same code in both builds.

#if P05S3_PIN
#define C5_PIN(rs) (((rs).g2 >> 12u) << 5u)
#else
#define C5_PIN(rs) 0u
#endif

#ifndef C5_VIEWS_FROM_INPUTS
// Table words read inside the attempt (also the views the translation makes here).
uint C5Word0(uint slot, RetryState rs) { return TableWordAt(Table0Base(), slot * 32u + C5_PIN(rs)); }
uint C5Word1(uint slot, RetryState rs) { return TableWordAt(Table1Base(), slot * 32u + C5_PIN(rs)); }

// The words of the twelve pre-loop views.
struct C5PreWords
{
    uint t1s4;    // raw SRV: the placement rows
    uint t0s28;   // raw SRV: the grid parameters
    uint t0s86;   // texture: depth
    uint t0s31;   // raw SRV: the view limits
    uint t0s61;   // texture (uint): the coarse occupancy bits
    uint t0s58;   // texture (uint): the material word
    uint t0s70;   // texture: the material id channel
    uint t0s108;  // texture: the packed normal channels
    uint t0s78;   // texture: the surface channels
    uint t0s95;   // texture: the shading channels
    uint t0s113;  // texture: the detail channels
};
C5PreWords C5LoadPreWords(RetryState rs)
{
    C5PreWords w;
    w.t1s4 = C5Word1(4u, rs);
    w.t0s28 = C5Word0(28u, rs);
    w.t0s86 = C5Word0(86u, rs);
    w.t0s31 = C5Word0(31u, rs);
    w.t0s61 = C5Word0(61u, rs);
    w.t0s58 = C5Word0(58u, rs);
    w.t0s70 = C5Word0(70u, rs);
    w.t0s108 = C5Word0(108u, rs);
    w.t0s78 = C5Word0(78u, rs);
    w.t0s95 = C5Word0(95u, rs);
    w.t0s113 = C5Word0(113u, rs);
    return w;
}
#if P05S3_CUT >= 2
#define C5_PRE(field, table, slot) C5Word##table(slot, rs)
#define C5_PRE_SETUP
#else
#define C5_PRE(field, table, slot) pre.field
#define C5_PRE_SETUP C5PreWords pre = C5LoadPreWords(rs);
#endif
// Pre-loop views and their byte bases, made at the use.
#define C5_V_T1S4(n)   ByteAddressBuffer n = ResourceDescriptorHeap[HeapIndexSrv(C5_PRE(t1s4, 1, 4u))]
#define C5_B_T1S4(k)   ((k) + SrvByteBase(C5_PRE(t1s4, 1, 4u)))
#define C5_V_T0S28(n)  ByteAddressBuffer n = ResourceDescriptorHeap[HeapIndexSrv(C5_PRE(t0s28, 0, 28u))]
#define C5_B_T0S28     SrvByteBase(C5_PRE(t0s28, 0, 28u))
#define C5_V_T0S31(n)  ByteAddressBuffer n = ResourceDescriptorHeap[HeapIndexSrv(C5_PRE(t0s31, 0, 31u))]
#define C5_B_T0S31     SrvByteBase(C5_PRE(t0s31, 0, 31u))
#define C5_V_TEX(n, field, slot)  Texture2D<float4> n = ResourceDescriptorHeap[HeapIndexUav(C5_PRE(field, 0, slot))]
#define C5_V_TEXU(n, field, slot) Texture2D<uint4> n = ResourceDescriptorHeap[HeapIndexUav(C5_PRE(field, 0, slot))]
#endif // !C5_VIEWS_FROM_INPUTS

// Views the translation makes inside the retry (same code in both builds).
#define C5_IN_RAW(n, b, slot)  uint n##_w = C5Word0(slot, rs); \
                               ByteAddressBuffer n = ResourceDescriptorHeap[HeapIndexSrv(n##_w)]; \
                               uint b = SrvByteBase(n##_w)
#define C5_IN_TEX(n, slot)     Texture2D<float4> n = ResourceDescriptorHeap[HeapIndexUav(C5Word0(slot, rs))]
#define C5_IN_TEXU(n, slot)    Texture2D<uint4> n = ResourceDescriptorHeap[HeapIndexUav(C5Word0(slot, rs))]
#define C5_IN_TYPED(n, slot)   Buffer<float4> n = ResourceDescriptorHeap[HeapIndexUav(C5Word0(slot, rs))]

// Material table of the retry (material id 1..31; id 0 never comes here). Ids 30 and 31 have no entry.
uint MaterialMaskB(uint material)
{
#if P05S3_MASK == 0
    switch (material)
    {
    case 1u: return 1u;
    case 2u: return 4u;
    case 3u: return 2u;
    case 4u: return 64u;
    case 5u: return 16u;
    case 6u: return 128u;
    case 7u: return 8u;
    case 8u: return 4096u;
    case 9u: return 512u;
    case 10u: return 16384u;
    case 11u: return 32768u;
    case 12u: return 98304u;
    case 13u: return 5u;
    case 14u: return 32769u;
    case 15u: return 98305u;
    case 16u: return 3u;
    case 17u: return 4097u;
    case 18u: return 12u;
    case 19u: return 44u;
    case 20u: return 10u;
    case 21u: return 1058u;
    case 22u: return 1570u;
    case 23u: return 576u;
    case 24u: return 32832u;
    case 25u: return 33280u;
    case 26u: return 135168u;
    case 27u: return 135184u;
    case 28u: return 262144u;
    case 29u: return 8224u;
    default: return 0u;
    }
#else
    uint m = select(material == 27u, 135184u, 0u);
    m = select(material == 26u, 135168u, m);
    m = select(material == 25u, 33280u, m);
    m = select(material == 24u, 32832u, m);
    m = select(material == 23u, 576u, m);
    m = select(material == 22u, 1570u, m);
    m = select(material == 21u, 1058u, m);
    m = select(material == 20u, 10u, m);
    m = select(material == 19u, 44u, m);
    m = select(material == 18u, 12u, m);
    m = select(material == 17u, 4097u, m);
    m = select(material == 16u, 3u, m);
    m = select(material == 15u, 98305u, m);
    m = select(material == 14u, 32769u, m);
    m = select(material == 13u, 5u, m);
    m = select(material == 29u, 8224u, m);
    m = select(material == 28u, 262144u, m);
    m = select(material == 12u, 98304u, m);
    m = select(material == 11u, 32768u, m);
    m = select(material == 10u, 16384u, m);
    m = select(material == 9u, 512u, m);
    m = select(material == 8u, 4096u, m);
    m = select(material == 7u, 8u, m);
    m = select(material == 6u, 128u, m);
    m = select(material == 5u, 16u, m);
    m = select(material == 4u, 64u, m);
    m = select(material == 3u, 2u, m);
    m = select(material == 2u, 4u, m);
    m = select(material == 1u, 1u, m);
    return m;
#endif
}

// The material-table word of the surface at the placed texel (a 4-bit column of a packed row), reached through
// the record table of slot 49 and the row table of slot 8: returns the word at row (w >> 16).
uint C5RowWord(uint key, RetryState rs)
{
    uint off = (key * 48u) | 12u;
    C5_IN_RAW(rec, recBase, 49u);
    uint rw = rec.Load(RawOff(OffsetAdd(off, recBase)));
    uint off2 = ((rw >> 16u) << 5u) | 24u;
    C5_IN_RAW(row, rowBase, 8u);
    return row.Load(RawOff(OffsetAdd(off2, rowBase)));
}

// Retry attempt k of layer ls.layer: the jittered texel, the depth and normal reads, the material and its shading
// branches, the world position, and the cascade-space input of the cell search.
Retry PlaceRetry(uint3 gid, Probe p, LoopState ls, First a, RetryState rs)
{
    Retry m;
#ifndef C5_VIEWS_FROM_INPUTS
    C5_PRE_SETUP
#endif
    // Jitter: a hash of (k, layer) with the first attempt's seeds.
    uint hs = ((rs.k << 2u) + ls.layer) * 0x915F77F5u + 1013904223u;
    uint h1 = a.a05 * hs + a.a04;
    uint h2 = a.a05 * h1 + hs;
    uint h4 = h1 * h2 + p.seed_b;
    uint m1 = (h1 >> 16u) ^ h1;
    uint m2 = (h4 >> 16u) ^ h4;
    C5_V_T1S4(rows);
    uint4 row0 = rows.Load4(C5_B_T1S4(8u));
    uint4 row1 = rows.Load4(C5_B_T1S4(24u));
    uint jit = (m1 * m2 + a.a06) & 63u;
    precise float jf = (float)(jit & 255u);
    precise float ju0 = asfloat(0x3F413FA9u) * jf;
    precise float ju = ju0 + 0.5f;
    precise float jv0 = asfloat(0x3F11E10Du) * jf;
    precise float jv = jv0 + 0.5f;
    precise float fu = FrcT(ju);
    precise float fv = FrcT(jv);
    precise float su0 = fu * 2.0f;
    precise float su = su0 + -1.0f;
    precise float sv0 = fv * 2.0f;
    precise float sv = sv0 + -1.0f;
    precise float ru = a.a07 * su;
    precise float rv = a.a07 * sv;
    precise float tu0 = a.a08 * ru;
    precise float tu = tu0 + a.a09;
    precise float tv0 = a.a10 * rv;
    precise float tv = tv0 + a.a11;
    // Clamp to the view limits (a zero pair keeps the OR of the two zeros).
    precise float cu0 = min(tu, a.a02);
    uint cuBits = asuint(tu) | a.a03;
    precise float cu = select((cuBits & 0x7FFFFFFFu) == 0u, asfloat(cuBits), cu0);
    precise float cv0 = min(tv, a.a00);
    uint cvBits = asuint(tv) | a.a01;
    precise float cv = select((cvBits & 0x7FFFFFFFu) == 0u, asfloat(cvBits), cv0);
    uint cui = (uint)cu;
    uint cvi = (uint)cv;
    uint tx = WaveReadLaneFirst(cui);
    uint ty = WaveReadLaneFirst(cvi);
    m.pix_x = tx;
    m.pix_y = ty;
    precise float fx = (float)tx;
    precise float fy = (float)ty;
    precise float hy0 = fy + 0.5f;
    precise float hy = hy0 * 2.0f;
    precise float hx0 = fx + 0.5f;
    precise float hx = hx0 * 2.0f;
    precise float nhy = -hy;
    precise float ny = mad(nhy, a.a15, 1.0f);
    uint tyc = ty >> 4u;
    precise float nx = mad(hx, a.a14, -1.0f);
    uint cx = select(a.a20 < tx, a.a20, tx);
    // View-space position from the two placement rows.
    precise float e0 = mad(asfloat(row0.w), ny, asfloat(row1.x));
    precise float e1 = mad(asfloat(row1.z), ny, asfloat(row1.w));
    precise float e2 = mad(a.a16, ny, a.a17);
    precise float o0 = mad(asfloat(row0.z), nx, e0);
    precise float o1 = mad(asfloat(row1.y), nx, e1);
    precise float o2 = mad(a.a18, nx, e2);
    // Texel reads.
    C5_V_TEX(depthTex, t0s86, 86u);
    precise float depth = depthTex.Load(int3(tx, ty, 0)).x;
    uint cy = select(a.a19 < tyc, a.a19, tyc);
    C5_V_TEXU(occTex, t0s61, 61u);
    uint occWord = occTex.Load(int3(cx, cy, 0)).x;
    uint occBit = 1u << (ty & 15u);
    bool occ = (WaveReadLaneFirst(occWord) & occBit) != 0u;
    C5_V_TEXU(matTex, t0s58, 58u);
    uint matRaw = matTex.Load(int3(tx, ty, 0)).y;
    C5_V_TEX(idTex, t0s70, 70u);
    precise float idCh = idTex.Load(int3(tx, ty, 0)).w;
    uint matWord = WaveReadLaneFirst(matRaw);
    C5_V_TEX(nrmTex, t0s108, 108u);
    float4 nrmT = nrmTex.Load(int3(tx, ty, 0));
    precise float nrm1 = nrmT.y;
    precise float nrm2 = nrmT.z;
    precise float nrm3 = nrmT.w;
    C5_V_TEX(surfTex, t0s78, 78u);
    float4 surfT = surfTex.Load(int3(tx, ty, 0));
    precise float surf1 = surfT.y;
    precise float surf2 = surfT.z;
    precise float surf3 = surfT.w;
    uint surf3Bits = asuint(surf3);
    C5_V_TEX(shadeTex, t0s95, 95u);
    float4 shadeT = shadeTex.Load(int3(tx, ty, 0));
    precise float shade0 = shadeT.x;
    precise float shade1 = shadeT.y;
    precise float shade2 = shadeT.z;
    precise float shade3 = shadeT.w;
    C5_V_TEX(detTex, t0s113, 113u);
    float4 detT = detTex.Load(int3(tx, ty, 0));
    precise float det0 = detT.x;
    precise float det1 = detT.y;
    precise float det2 = detT.z;
    precise float det3 = detT.w;
    uint det3Bits = asuint(det3);
    precise float idS = 255.0f * idCh;
    uint idByte = WaveReadLaneFirst((uint)idS);
    uint material = idByte & 31u;
    precise float nb0 = 255.0f * nrm1;
    precise float nb1 = 255.0f * nrm2;
    precise float nb2 = 255.0f * nrm3;
    uint nByte0 = WaveReadLaneFirst((uint)nb0);
    uint nByte1 = WaveReadLaneFirst((uint)nb1);
    uint nb2u = (uint)nb2;
    uint nLo = (nByte1 << 8u) | nByte0;
    uint nByte2 = WaveReadLaneFirst(nb2u);
    uint nAll = nLo | (nByte2 << 16u);
    // Octahedral normal from two 12-bit fields.
    precise float qu0 = (float)(nLo & 4095u);
    precise float qv0 = (float)((nAll >> 12u) & 4095u);
    precise float qu1 = asfloat(0x39800801u) * qu0;
    precise float qv1 = asfloat(0x39800801u) * qv0;
    precise float qu2 = qu1 * 2.0f;
    precise float eu = qu2 + -1.0f;
    precise float qv2 = qv1 * 2.0f;
    precise float ev = qv2 + -1.0f;
    precise float au = abs(eu);
    precise float zu = 1.0f - au;
    precise bool uPos = 0.0f <= eu;
    precise float av = abs(ev);
    precise float nz = zu - av;
    precise float nnz = -nz;
    precise float fold0 = max(nnz, nnz);
    precise float fold1 = select((asuint(nnz) & 0x7FFFFFFFu) == 0u, nnz, fold0);
    precise float fold = saturate(fold1);
    uint foldBits = asuint(fold);
    uint foldNeg = foldBits ^ 0x80000000u;
    uint du = select(uPos, foldNeg, foldBits);
    precise bool vPos = 0.0f <= ev;
    precise float gu = eu + asfloat(du);
    uint dv = select(vPos, foldNeg, foldBits);
    precise float gv = ev + asfloat(dv);
    precise float gv2 = gv * gv;
    precise float gu2 = gu * gu;
    precise float gs0 = gu2 + gv2;
    precise float gz2 = nz * nz;
    precise float gs = gz2 + gs0;
    precise float gr = rsqrt(gs);
    precise float gX = gv * gr;
    uint gXBits = asuint(gX);
    precise float gZ = nz * gr;
    uint gZBits = asuint(gZ);
    precise float s2b = 255.0f * shade2;
    precise float gY = gu * gr;
    uint gYBits = asuint(gY);
    uint sByte2 = WaveReadLaneFirst((uint)s2b);
    precise float s3b = 255.0f * shade3;
    uint sByte3 = WaveReadLaneFirst((uint)s3b);
    uint sHi = sByte3 << 8u;
    // Material flags (the WaveReadLaneFirst only on a non-zero id).
    uint mf = 0u;
    [branch] if (material != 0u)
    {
        mf = WaveReadLaneFirst(MaterialMaskB(material));
    }
    precise float shadeInv = 1.0f - shade1;
    uint shadeInvBits = asuint(shadeInv);
    uint rowKey = sHi | sByte2;
    uint idHigh = idByte & 128u;
    // Emissive weight.
    precise float emit = 0.0f;
    [branch] if (!a.a21)
    {
        uint kindE = matWord & 7u;
        bool kindNZ = kindE != 0u;
        [branch] if (kindE == 2u)
        {
            emit = (float)((idHigh >> 7u) & 255u);
        }
        else
        {
            bool skip = and((matWord & 3u) != 1u, kindNZ);
            [branch] if (!skip)
            {
                uint rw = C5RowWord(rowKey, rs);
                precise float eb = (float)(rw & 255u);
                emit = asfloat(0x3B808081u) * eb;
            }
        }
    }
    // Depth to view distance, and the placed position.
    uint scaleWord = rows.Load(C5_B_T1S4(8u));
    precise float dd = a.a22 - depth;
    precise float di = 1.0f / dd;
    precise float sc = asfloat(scaleWord) * di;
    uint scBits = asuint(sc);
    precise float px = LegacyMulB(sc, o0);
    precise float py = LegacyMulB(sc, o1);
    precise float pz = LegacyMulB(sc, o2);
    m.pos_x = px;
    m.pos_y = py;
    m.pos_z = pz;
    // Height above the occupied cell.
    precise float lift = 0.0f;
    [branch] if (occ)
    {
        uint fallback = select(p.test_a, p.t0s123_w0, p.t0s123_w3);
        C5_IN_TEX(nearTex, 116u);
        precise float dNear = nearTex.Load(int3(tx, ty, 0)).x;
        C5_IN_TEX(farTex, 73u);
        precise float dFar = farTex.Load(int3(tx, ty, 0)).x;
        precise bool noNear = !(0.0f < dNear);
        precise bool noFar = !(0.0f < dFar);
        uint hBits;
        [branch] if (and(noFar, noNear))
        {
            hBits = 0xC47A0000u;
        }
        else
        {
            precise bool nearFirst = !(dFar > dNear);
            [branch] if (nearFirst)
            {
                uint scaleWord2 = rows.Load(C5_B_T1S4(8u));
                precise float dd2 = a.a22 - dNear;
                precise float di2 = 1.0f / dd2;
                precise float sc2 = LegacyMulA(asfloat(scaleWord2), di2);
                precise float base2 = -asfloat(p.t1s15_w2);
                precise float h2f = mad(sc2, o2, base2);
                hBits = asuint(h2f);
            }
            else
            {
                C5_V_T0S31(lim);
                hBits = lim.Load(880u + C5_B_T0S31);
            }
        }
        precise float hf = asfloat(hBits);
        precise bool above = -1000.0f < hf;
        precise bool below = -1000.0f > hf;
        bool known = above != below;   // as test_a in pre
        precise float ground = asfloat(p.t1s15_w2) - pz;
        uint hPick = select(known, hBits, fallback);
        precise float hSum = ground + asfloat(hPick);
        precise float hMax = max(hSum, 0.0f);
        precise float hPos = select((asuint(hSum) & 0x7FFFFFFFu) == 0u, 0.0f, hMax);
        lift = max(hPos, asfloat(0x38D1B717u));
    }
    // Shading normal, detail normal and flags. Names at the join: FL flags, (NY, NZ, NX) base normal bits,
    // (FY, FZ, FX) blend normal, AUX the auxiliary word, (DZ, DY, DX) detail normal bits, SW the shading weight bits.
    uint FL, NY, NZ, NX, AUX, DZ, DY, DX, SW;
    precise float FY, FZ, FX;
    [branch] if ((mf & 128u) != 0u)
    {
        // Detail normal from the detail texture's z/w (octahedral).
        precise float wu0 = det2 * 2.0f;
        precise float wu = wu0 + -1.0f;
        precise float wv0 = det3 * 2.0f;
        precise float wv = wv0 + -1.0f;
        precise float wau = abs(wu);
        precise float wzu = 1.0f - wau;
        precise bool wuPos = 0.0f <= wu;
        precise float wav = abs(wv);
        precise float wz = wzu - wav;
        precise float wnz = -wz;
        precise float wf0 = max(wnz, wnz);
        precise float wf1 = select((asuint(wnz) & 0x7FFFFFFFu) == 0u, wnz, wf0);
        precise float wf = saturate(wf1);
        uint wfBits = asuint(wf);
        uint wfNeg = wfBits ^ 0x80000000u;
        uint wdu = select(wuPos, wfNeg, wfBits);
        precise bool wvPos = 0.0f <= wv;
        precise float wgu = wu + asfloat(wdu);
        uint wdv = select(wvPos, wfNeg, wfBits);
        precise float wgv = wv + asfloat(wdv);
        precise float wgv2 = wgv * wgv;
        precise float wgu2 = wgu * wgu;
        precise float ws0 = wgu2 + wgv2;
        precise float wz2 = wz * wz;
        precise float ws = wz2 + ws0;
        precise float wr = rsqrt(ws);
        precise float wX = wgu * wr;
        precise float wY = wgv * wr;
        precise float wZ = wz * wr;
        FL = mf;
        NY = gYBits;
        NZ = gZBits;
        NX = gXBits;
        FY = gY;
        FZ = gZ;
        AUX = surf3Bits;
        FX = gX;
        DZ = asuint(wZ);
        DY = asuint(wY);
        SW = shadeInvBits;
        DX = asuint(wX);
    }
    else
    {
        // The join of the lit / layered branch (9216) and the plain branch.
        uint kFL, kAUX, kNY, kNZ, kNX, kSW;
        precise float kFY, kFZ, kFX;
        [branch] if ((mf & 9216u) != 0u)
        {
            // Lit test: one bit of the light mask at the texel's linear index.
            precise float lk0 = p.t1s4_w0_f * fy;
            precise float lk = lk0 + fx;
            uint lki = WaveReadLaneFirst((uint)lk);
            uint lword = lki >> 5u;
            uint lbit = 1u << (lki & 31u);
            C5_IN_TYPED(litBuf, 12u);
            uint litBits = WaveReadLaneFirst(asuint(litBuf.Load(lword).x));
            uint lit = lbit & litBits;
            bool isLit = lit != 0u;
            uint f8192 = mf & 8192u;
            uint litY = select(isLit, gYBits, 0u);
            uint litZ = select(isLit, gZBits, 0x3F800000u);
            uint litX = select(isLit, gXBits, 0u);
            // Values at the inner join: flags, rough bit, blend normal, aux, weight, lit normal bits.
            uint jFL, jRough, jAUX, jSW, jZ, jY, jX;
            precise float jFY, jFX, jFZ;
            [branch] if (f8192 != 0u)
            {
                precise float d0b = 255.0f * det0;
                uint d0Byte = WaveReadLaneFirst((uint)d0b);
                uint glow = lit | (d0Byte & 128u);
                uint rough = 0u;
                [branch] if (glow != 0u)
                {
                    precise float s0b = 255.0f * shade0;
                    uint s0Byte = WaveReadLaneFirst((uint)s0b);
                    rough = (s0Byte >> 6u) & 1u;
                }
                precise float surfInv = 1.0f - surf3;
                uint surfInvBits = asuint(surfInv);
                uint fl16 = mf | 16u;
                uint kX = 0u;
                uint kZ = 0x3F800000u;
                uint kY = 0u;
                [branch] if (isLit)
                {
                    precise float z0 = gX - gX;
                    precise float z1 = gY - gY;
                    precise float z2 = gZ - gZ;
                    precise float l0a = 0.0f * z0;
                    precise float l0 = l0a + gX;
                    precise float l1a = 0.0f * z1;
                    precise float l1 = l1a + gY;
                    precise float l2a = 0.0f * z2;
                    precise float l2 = l2a + gZ;
                    precise float l0s = l0 * l0;
                    precise float l1s = l1 * l1;
                    precise float ls0 = l1s + l0s;
                    precise float l2s = l2 * l2;
                    precise float lsum = l2s + ls0;
                    precise float lr = rsqrt(lsum);
                    precise float lY = l1 * lr;
                    kY = asuint(lY);
                    precise float lX = l0 * lr;
                    kX = asuint(lX);
                    precise float lZ = l2 * lr;
                    kZ = asuint(lZ);
                }
                jFL = fl16;
                jRough = rough;
                jFY = gY;
                jFX = gX;
                jAUX = det3Bits;
                jSW = surfInvBits;
                jFZ = gZ;
                jZ = kZ;
                jY = kY;
                jX = kX;
            }
            else
            {
                uint tFL = mf;
                uint tRough = 0u;
                precise float tFY = gY;
                precise float tFX = gX;
                uint tSW = shadeInvBits;
                precise float tFZ = gZ;
                uint tZ = litZ;
                uint tY = litY;
                uint tX = litX;
                [branch] if ((mf & 1024u) != 0u)
                {
                    // Layered surface: a bump sample and a frame from the frame table.
                    precise float d0c = 255.0f * det0;
                    precise float s0c = 255.0f * shade0;
                    precise bool fullLayer = !(det2 < 1.0f);
                    precise float sInv2 = 1.0f - surf3;
                    uint sInv2Bits = asuint(sInv2);
                    uint d0i = (uint)d0c;
                    uint s0i = (uint)s0c;
                    uint d0B = WaveReadLaneFirst(d0i);
                    precise float d1c = 255.0f * det1;
                    uint s0B = WaveReadLaneFirst(s0i);
                    uint d1B = WaveReadLaneFirst((uint)d1c);
                    uint layerKey = ((d1B << 8u) & 1792u) | d0B;
                    bool noLayer = or(2047u == layerKey, fullLayer);
                    precise float bY = gY;
                    precise float bX = gX;
                    precise float bZ = gZ;
                    [branch] if (!noLayer)
                    {
                        precise float uvs = asfloat(p.t0s122_w3);
                        precise float uvy = uvs * surf2;
                        precise float uvx = uvs * surf1;
                        C5_IN_TEX(bumpTex, 53u);
                        float4 bump = bumpTex.SampleLevel(smp_linear_wrap, float2(uvx, uvy), 0.0f);
                        precise float bump0 = bump.x;
                        precise float bump1 = bump.y;
                        uint frOff = layerKey << 5u;
                        uint frOff12 = frOff | 12u;
                        C5_IN_RAW(frames, frBase, 40u);
                        uint4 fa = frames.Load4(RawOff(OffsetAdd(frOff12, frBase)));
                        uint4 fb = frames.Load4(RawOff(OffsetAdd(frOff, frBase)));
                        precise float qa = asfloat(fb.y);
                        precise float qb = asfloat(fa.y);
                        precise float qab = qa * qb;
                        precise float qc = asfloat(fb.x);
                        precise float qd = asfloat(fa.z);
                        precise float qcd = qc * qd;
                        precise float qe = asfloat(fb.z);
                        precise float qeb = qe * qb;
                        precise float qf = asfloat(fa.x);
                        precise float qaf = qa * qf;
                        precise float qcf = qc * qf;
                        precise float dot0 = qcf + qab;
                        precise float nqcd = -qcd;
                        precise float qef = qe * qf;
                        precise float t0 = qef + nqcd;
                        uint t0Bits = asuint(t0);
                        precise float nqeb = -qeb;
                        precise float qad = qa * qd;
                        precise float t1 = qad + nqeb;
                        uint t1Bits = asuint(t1);
                        precise float qed = qe * qd;
                        precise float dotv = qed + dot0;
                        precise float nqb = -qb;
                        precise float t2a = nqb * dotv;
                        precise float t2 = t2a + qa;
                        uint t2Bits = asuint(t2);
                        precise float nqf = -qf;
                        precise float t3a = nqf * dotv;
                        precise float t3 = t3a + qc;
                        uint t3Bits = asuint(t3);
                        uint u0 = WaveReadLaneFirst(t0Bits);
                        precise float nqaf = -qaf;
                        precise float qcb = qc * qb;
                        precise float t4 = qcb + nqaf;
                        uint t4Bits = asuint(t4);
                        precise float nqd = -qd;
                        precise float t5a = nqd * dotv;
                        precise float t5 = t5a + qe;
                        uint t5Bits = asuint(t5);
                        uint u2 = WaveReadLaneFirst(t2Bits);
                        uint u1 = WaveReadLaneFirst(t1Bits);
                        precise float v0 = asfloat(u0);
                        precise float v0s = v0 * v0;
                        uint u3 = WaveReadLaneFirst(t3Bits);
                        uint u4 = WaveReadLaneFirst(t4Bits);
                        precise float v2 = asfloat(u2);
                        precise float v2s = v2 * v2;
                        uint u5 = WaveReadLaneFirst(t5Bits);
                        precise float v1 = asfloat(u1);
                        precise float v1s = v1 * v1;
                        precise float tA0 = v1s + v0s;
                        precise float v3 = asfloat(u3);
                        precise float v3s = v3 * v3;
                        precise float tB0 = v3s + v2s;
                        precise float v4 = asfloat(u4);
                        precise float v4s = v4 * v4;
                        precise float tA = v4s + tA0;
                        precise float v5 = asfloat(u5);
                        precise float v5s = v5 * v5;
                        precise float tB = v5s + tB0;
                        precise float rA = rsqrt(tA);
                        precise float tanX = v0 * rA;
                        precise float tanY = v1 * rA;
                        precise float rB = rsqrt(tB);
                        precise float bitX0 = v2 * rB;
                        uint bitX0Bits = asuint(bitX0);
                        precise float tanZ = v4 * rA;
                        precise float bitY = v3 * rB;
                        uint bitX = WaveReadLaneFirst(bitX0Bits);
                        precise float layerW = 1.0f - det2;
                        precise float bitZ = v5 * rB;
                        precise float by0 = bump1 * 2.0f;
                        precise float byv = by0 + -1.0f;
                        precise float bx0 = bump0 * 2.0f;
                        precise float bxv = bx0 + -1.0f;
                        precise float bumpS = asfloat(p.t0s122_w2);
                        precise float sbY = bumpS * byv;
                        precise float sbX = bumpS * bxv;
                        precise float pX0 = tanX * sbY;
                        precise float pY0 = tanY * sbY;
                        precise float pZ0 = tanZ * sbY;
                        precise float bitXf = asfloat(bitX);
                        precise float pX1 = bitXf * sbX;
                        precise float pX = pX1 + pX0;
                        precise float pY1 = bitY * sbX;
                        precise float pY = pY1 + pY0;
                        precise float pZ1 = bitZ * sbX;
                        precise float pZ = pZ1 + pZ0;
                        precise float mX0 = layerW * pX;
                        precise float mX = mX0 + gX;
                        precise float mY0 = layerW * pY;
                        precise float mY = mY0 + gY;
                        precise float mZ0 = layerW * pZ;
                        precise float mZ = mZ0 + gZ;
                        precise float mXs = mX * mX;
                        precise float mYs = mY * mY;
                        precise float ms0 = mYs + mXs;
                        precise float mZs = mZ * mZ;
                        precise float ms = mZs + ms0;
                        precise float mr = rsqrt(ms);
                        bX = mr * mX;
                        bZ = mr * mZ;
                        bY = mr * mY;
                    }
                    precise float baseX = select(isLit, gX, 0.0f);
                    precise float eX = baseX - bX;
                    precise float baseY = select(isLit, gY, 0.0f);
                    precise float eY = baseY - bY;
                    precise float baseZ = select(isLit, gZ, 1.0f);
                    precise float eZ = baseZ - bZ;
                    uint s0Rough = (s0B >> 6u) & 1u;
                    uint fl1 = mf | 1u;
                    precise float cX0 = 0.0f * eX;
                    precise float cX = cX0 + bX;
                    precise float cY0 = 0.0f * eY;
                    precise float cY = cY0 + bY;
                    precise float cZ0 = 0.0f * eZ;
                    precise float cZ = cZ0 + bZ;
                    precise float cXs = cX * cX;
                    precise float cYs = cY * cY;
                    precise float cs0 = cYs + cXs;
                    precise float cZs = cZ * cZ;
                    precise float cs = cZs + cs0;
                    precise float cr = rsqrt(cs);
                    precise float oY = cY * cr;
                    precise float oX = cX * cr;
                    precise float oZ = cZ * cr;
                    tFL = fl1;
                    tRough = s0Rough;
                    tFY = bY;
                    tFX = bX;
                    tSW = sInv2Bits;
                    tFZ = bZ;
                    tZ = asuint(oZ);
                    tY = asuint(oY);
                    tX = asuint(oX);
                }
                jRough = WaveReadLaneFirst(tRough);
                jFL = WaveReadLaneFirst(tFL);
                jFY = tFY;
                jFX = tFX;
                jAUX = 0u;
                jSW = tSW;
                jFZ = tFZ;
                jZ = tZ;
                jY = tY;
                jX = tX;
            }
            // Blend toward the lit normal when the layer bit or the lit bit is set.
            uint jl1024 = jFL & 1024u;
            bool layered = jl1024 != 0u;
            kNY = gYBits;
            kNZ = gZBits;
            kNX = gXBits;
            kFY = jFY;
            kFX = jFX;
            kSW = jSW;
            kFZ = jFZ;
            [branch] if ((jl1024 | lit) != 0u)
            {
                precise float surfInv3 = 1.0f - surf3;
                uint surfInv3Bits = asuint(surfInv3);
                bool smooth = jRough == 0u;
                kSW = select(layered, surfInv3Bits, jSW);
                [branch] if (!smooth)
                {
                    precise float hX = asfloat(jX);
                    precise float hX0 = hX - gX;
                    precise float hX1 = hX - jFX;
                    precise float hY = asfloat(jY);
                    precise float hY0 = hY - gY;
                    precise float hZ = asfloat(jZ);
                    precise float hZ0 = hZ - gZ;
                    precise float iX0 = 0.0f * hX0;
                    precise float iX = iX0 + gX;
                    precise float hY1 = hY - jFY;
                    precise float iXb0 = 0.0f * hX1;
                    precise float iXb = iXb0 + jFX;
                    precise float hZ1 = hZ - jFZ;
                    precise float iY0 = 0.0f * hY0;
                    precise float iY = iY0 + gY;
                    precise float iXs = iX * iX;
                    precise float iYb0 = 0.0f * hY1;
                    precise float iYb = iYb0 + jFY;
                    precise float iXbs = iXb * iXb;
                    precise float iZ0 = 0.0f * hZ0;
                    precise float iZ = iZ0 + gZ;
                    precise float iZb0 = 0.0f * hZ1;
                    precise float iZb = iZb0 + jFZ;
                    precise float iYs = iY * iY;
                    precise float is0 = iYs + iXs;
                    precise float iYbs = iYb * iYb;
                    precise float isb0 = iYbs + iXbs;
                    precise float iZs = iZ * iZ;
                    precise float is1 = iZs + is0;
                    precise float iZbs = iZb * iZb;
                    precise float isb1 = iZbs + isb0;
                    precise float ir = rsqrt(is1);
                    precise float irb = rsqrt(isb1);
                    precise float kY0 = iY * ir;
                    kNY = asuint(kY0);
                    precise float kX0 = iX * ir;
                    kNX = asuint(kX0);
                    precise float kZ0 = iZ * ir;
                    kNZ = asuint(kZ0);
                    kFY = iYb * irb;
                    kFX = iXb * irb;
                    kFZ = iZb * irb;
                }
            }
            kFL = jFL;
            kAUX = jAUX;
        }
        else
        {
            // Plain surfaces: flag fix-ups by material class.
            uint pFL = mf;
            uint pAUX = 0u;
            [branch] if ((mf & 5u) != 5u)
            {
                [branch] if ((mf & 32769u) == 32769u)
                {
                }
                else [branch] if ((mf & 3u) == 3u)
                {
                }
                else [branch] if ((mf & 4097u) != 4097u)
                {
                    bool c12 = (mf & 12u) == 12u;
                    bool c10 = (mf & 10u) == 10u;
                    [branch] if (or(c12, c10))
                    {
                        precise bool wet = 0.0f < surf3;
                        pFL = select(wet, mf | 16u, mf);
                        pAUX = surf3Bits;
                    }
                    else [branch] if ((mf & 32832u) != 32832u)
                    {
                        uint qFL = mf;
                        uint qAUX = 0u;
                        [branch] if ((mf & 4096u) != 0u)
                        {
                            [branch] if (!or((mf & 131072u) == 0u, (mf & 16u) == 0u))
                            {
                                precise float rq0 = 255.0f * surf3;
                                uint rqB = WaveReadLaneFirst((uint)rq0);
                                precise float rqf = (float)(((rqB >> 4u) & 15u) & 255u);
                                precise float rq = asfloat(0x3D888889u) * rqf;
                                qAUX = asuint(rq);
                            }
                        }
                        else
                        {
                            [branch] if ((mf & 16u) != 0u)
                            {
                                uint auxV = surf3Bits;
                                [branch] if (material == 27u)
                                {
                                    precise float rq1 = 255.0f * surf3;
                                    uint rqB1 = WaveReadLaneFirst((uint)rq1);
                                    precise float rqf1 = (float)(((rqB1 >> 4u) & 15u) & 255u);
                                    precise float rq2 = asfloat(0x3D888889u) * rqf1;
                                    auxV = asuint(rq2);
                                }
                                qAUX = auxV;
                            }
                            else
                            {
                                uint wFL = mf;
                                uint wAUX = 0u;
                                [branch] if ((mf & 16896u) == 0u)
                                {
                                    [branch] if ((mf & 1u) == 0u)
                                    {
                                        bool anyFlag = mf != 0u;
                                        precise bool wet2 = 0.0f < surf3;
                                        bool both = and(anyFlag, wet2);
                                        wFL = select(both, mf | 16u, mf);
                                        wAUX = select(both, surf3Bits, 0u);
                                    }
                                }
                                qFL = WaveReadLaneFirst(wFL);
                                qAUX = wAUX;
                            }
                        }
                        pFL = qFL;
                        pAUX = qAUX;
                    }
                }
            }
            kFL = pFL;
            kAUX = pAUX;
            kNY = gYBits;
            kNZ = gZBits;
            kNX = gXBits;
            kFY = gY;
            kFZ = gZ;
            kFX = gX;
            kSW = shadeInvBits;
        }
        FL = WaveReadLaneFirst(kFL);
        NY = kNY;
        NZ = kNZ;
        NX = kNX;
        FY = kFY;
        FZ = kFZ;
        AUX = kAUX;
        FX = kFX;
        DZ = 0x3F800000u;
        DY = 0u;
        SW = kSW;
        DX = 0u;
    }
    // Pick the base or the detail normal, and the roughness word.
    uint fl128 = FL & 128u;
    precise float swF = asfloat(SW);
    precise float auxF = asfloat(AUX);
    precise float wmul = swF * auxF;
    precise float wsat = saturate(wmul);
    uint wsatBits = asuint(wsat);
    bool no128 = fl128 == 0u;
    precise bool swLow = 1.0f > swF;
    uint kind = matWord & 7u;
    bool not5 = kind != 5u;
    bool is5 = kind == 5u;
    uint fl10 = FL >> 10u;
    bool useBase = or(is5, no128);
    uint selY = select(useBase, NY, DX);
    uint b10 = 1u & fl10;
    uint selZ = select(useBase, NZ, DZ);
    bool bit10 = b10 == 1u;
    uint selX = select(useBase, NX, DY);
    uint fl7 = FL >> 7u;
    uint fl160 = FL & 160u;
    uint b7 = 1u & fl7;
    bool no160 = fl160 == 0u;
    bool bit7 = b7 == 1u;
    uint fl4 = FL >> 4u;
    uint b4 = 1u & fl4;
    uint dXs = select(bit7, DX, 0u);
    bool bit4 = b4 == 1u;
    uint wPick = select(bit4, wsatBits, 0u);
    uint rough = select(no160, wPick, AUX);
    uint dZs = select(bit7, DZ, 0u);
    uint flNo11 = FL & 0xFFFFF7FFu;
    uint dYs = select(bit7, DY, 0u);
    bool drop11 = and(bit10, swLow);
    uint FL2 = WaveReadLaneFirst(select(drop11, flNo11, FL));
    bool no128b = (FL2 & 128u) == 0u;
    uint rY = select(no128b, selY, dXs);
    uint rZ = select(no128b, selZ, dZs);
    uint rX = select(no128b, selX, dYs);
    [branch] if (!or(no128b, not5))
    {
        // Mix of the two normals for class 5.
        precise float bx0 = asfloat(0x3F7D70A4u) * FX;
        precise float bx = bx0 + asfloat(dYs);
        precise float by0 = asfloat(0x3F7D70A4u) * FY;
        precise float by = by0 + asfloat(dXs);
        precise float bz0 = asfloat(0x3F7D70A4u) * FZ;
        precise float bz = bz0 + asfloat(dZs);
        precise float bxs = bx * bx;
        precise float bys = by * by;
        precise float bs0 = bys + bxs;
        precise float bzs = bz * bz;
        precise float bs = bzs + bs0;
        precise float br = rsqrt(bs);
        precise float ny2 = by * br;
        rY = asuint(ny2);
        precise float nx2 = bx * br;
        rX = asuint(nx2);
        precise float nz2 = bz * br;
        rZ = asuint(nz2);
    }
    m.b05 = rY;
    m.b06 = rZ;
    m.b07 = rX;
    // Distance word, material word and the hit vote.
    precise bool depthSet = !(depth == 0.0f);
    bool kind2 = kind == 2u;
    bool noRow = 65535u == rowKey;
    uint distBits = select(depthSet, scBits, 0xBF800000u);
    uint matOut = matWord;
    [branch] if (!or(noRow, kind2))
    {
        uint mat2 = (matWord & 0xFFFFFFF8u) | 2u;
        uint rw2 = C5RowWord(rowKey, rs);
        matOut = select((rw2 & 262144u) == 0u, matWord, mat2);
    }
    m.b08 = matOut;
    precise bool emitPos = 0.0f < emit;
    bool bit18 = (FL2 & 262144u) != 0u;
    uint emit1 = select(emitPos, 1u, 0u);
    uint emit16 = select(emitPos, 16u, 0u);
    m.b09 = select(1u == (1u & emit1), 0xFFFFFFFFu, 0u);
    uint emitFlag = WaveReadLaneFirst(emit16);
    uint vote = emitFlag;
    bool take = true;
    [branch] if (!bit18)
    {
        uint t = 0u;
        [branch] if ((FL2 & 16u) != 0u)
        {
            bool skipH = or(kind2, or(kind == 4u, (matWord & 3u) == 1u));
            uint t2 = 0u;
            [branch] if (!skipH)
            {
                C5_V_T0S28(grid);
                precise float gridH = asfloat(grid.Load(2012u + C5_B_T0S28));
                precise float roughF = asfloat(rough);
                precise bool lower = gridH < roughF;
                [branch] if (lower)
                {
                    t2 = 0xFFFFFFFFu;
                }
                else
                {
                    bool m3 = (matWord & 23u) == 3u;
                    precise bool roughPos = 0.0f < roughF;
                    t2 = select(and(m3, roughPos), 0xFFFFFFFFu, 0u);
                }
            }
            t = select(0xFFFFFFFFu == t2, 1u, 0u);
        }
        take = 0u != t;
    }
    [branch] if (take)
    {
        uint r20 = 0u;
        [branch] if (!noRow)
        {
            uint rw3 = C5RowWord(rowKey, rs);
            r20 = (rw3 >> 20u) & 1u;
        }
        vote = (r20 | emitFlag) ^ 1u;
    }
    uint voteW = WaveReadLaneFirst(vote);
    precise bool liftPos = 0.0f < lift;
    uint voteW2 = voteW | 2u;
    precise float distF = select(depthSet, sc, -1.0f);
    precise bool behind = !(0.0f <= distF);
    uint fSel = select(p.test_b, voteW2, voteW);
    uint fSel2 = select(liftPos, fSel, voteW);
    uint matBit = (matWord >> 1u) & 4u;
    uint flagsOut = WaveReadLaneFirst(fSel2);
    uint dist = distBits;
    [branch] if (!behind)
    {
        uint hit = 0u;
        [branch] if (p.t0s28_w2 <= 16u)
        {
            [branch] if (!or(p.zero_b, p.zero_a))
            {
                C5_IN_TEXU(coarse, 56u);
                uint cw = coarse.Load(int3(tx >> 4u, tyc, 0)).x;
                hit = select(WaveReadLaneFirst(cw) != 0u, 1u, 0u);
            }
        }
        else
        {
            [branch] if (!or(p.zero_b, p.zero_a))
            {
                // Grid cell of the texel: the cell size as a float from the two grid words (the translator's
                // bit routine, kept as is), then a gather of the four corner flags.
                uint gs = asuint(p.t0s28_w2_f);
                uint gm = (gs & 0x7FFFFFu) | 0x800000u;
                uint ge = (gs >> 23u) & 255u;
                bool geOk = (ge - 1u) <= 250u;
                uint pm = (p.p7_bits & 0x7FFFFFu) | 0x800000u;
                uint mm = gm * pm;
                precise float pa = asfloat(p.p7_bits & 0x7FFFFFFFu);
                precise float pe = asfloat(gs & 0x7F800000u);
                precise float q0 = pa * pe;
                precise float q1 = q0 * asfloat(0x34000000u);
                precise float qm = (float)(int)mm;
                precise float q2 = qm * q1;
                precise float q3 = round(q2);
                int qi = (int)q3;
                uint dq = p.p7_bits - (uint)qi;
                uint dm = (dq & 0x7FFFFFu) | 0x800000u;
                uint gdd = (gm * dm) << 1u;
                int ngm = 0 - (int)gm;
                uint cUp = select((int)gdd > (int)gm, 1u, 0u);
                uint dq1 = dq - cUp;
                uint cDn = select((int)gdd < ngm, 1u, 0u);
                uint dq2 = dq1 + cDn;
                uint cellBits = select(geOk, dq2, p.p7_bits);
                precise float cell = asfloat(cellBits);
                precise float gx0 = fx * cell;
                precise float gy0 = fy * cell;
                precise float gx1 = floor(gx0);
                precise float gy1 = floor(gy0);
                precise float gx2 = 0.5f + gx1;
                precise float gy2 = 0.5f + gy1;
                precise float gx3 = gx2 * p.t0s28_w2_f;
                precise float gy3 = gy2 * p.t0s28_w2_f;
                precise float cellU = a.a14 * gx3;
                precise float cellV = a.a15 * gy3;
                C5_IN_TEX(cornerTex, 56u);
                float4 cg = cornerTex.GatherRed(smp_point_clamp, float2(cellU, cellV));
                uint c0 = WaveReadLaneFirst(asuint(cg.x));
                uint c1 = WaveReadLaneFirst(asuint(cg.y));
                uint c2 = WaveReadLaneFirst(asuint(cg.z));
                uint c3 = WaveReadLaneFirst(asuint(cg.w));
                bool all4 = and(c3 == 1u, and(c2 == 1u, and(c1 == 1u, c0 == 1u)));
                hit = select(all4, 1u, 0u);
            }
        }
        dist = select(0u == hit, distBits, 0xBF800000u);
    }
    m.b10 = dist;
    m.flags = flagsOut | matBit;
    // Cascade-space input of the cell search. The three mads stay in the translation's text order (z, x, y); each
    // word is stored by role (step_w0 = x, step_w1 = y, step_w2 = z), as PlaceFirst does and as CascadeSelect reads
    // them (bx, by, bz). The old stores put z in the x slot: the bit 29 hunt (rec0 bit 29 differed 1 in 60).
    precise float sw0 = mad(a.a47, pz, a.a48);
    precise float sw1 = mad(a.a42, px, a.a43);
    precise float sw2 = mad(a.a42, py, a.a45);
    m.step_w0 = asuint(sw1);
    m.step_w1 = asuint(sw2);
    m.step_w2 = asuint(sw0);
    return m;
}
// ==== END C5 ====================================================================================================

#endif // P05S3_PLACE_HLSLI
