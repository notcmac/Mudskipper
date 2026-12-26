// p05s3_cell.hlsli - the cell search of the hand program for 39f0e9aeb156a61c: the cascade step (one function for
// both attempts), the cell prefix and the occupancy test (X1: one test instead of the two corner trees). Our own
// code. C6 replaces only the body between its BEGIN / END markers (U0 wrote stubs with the final signatures).
#ifndef P05S3_CELL_HLSLI
#define P05S3_CELL_HLSLI
#include "p05s3_common.hlsli"

// CascadeSelect results.
static const uint CELL_FOUND = 0u;   // a cascade holds the position: go to the occupancy test
static const uint CELL_NONE = 1u;    // no cascade holds it (the "none found" exit)
static const uint CELL_CAP = 2u;     // the step loop's 4096 cap: main returns

// ==== BEGIN C6: CascadeSelect, CellPrefix, AnyFreeCorner ========================================================
// Table 0 slot 28 holds the cascade records (raw view): per cascade k, 16 bytes at 1200 + 16 k (scale in .w, offset
// in .xyz) and one word at 1292 + 16 k (the z scale); the cascade count at 1836; the grid dims (X, Z) at 1032.
// Table 0 slot 50 is the occupancy grid (typed view, one float4 a cell; bit 29 of .x set = occupied).
static const uint CELL_REC_SLOT = 28u;
static const uint CELL_OCC_SLOT = 50u;
static const uint CELL_REC_XYW = 1200u;     // cascade record: offset x, y, z and the x/y scale
static const uint CELL_REC_ZS = 1292u;      // cascade record: the z scale
static const uint CELL_REC_DIMS = 1032u;    // grid dims: X (bounds x and y), Z (bounds z)
static const uint CELL_REC_COUNT = 1836u;   // cascade count
static const uint CELL_OCC_BIT = 0x20000000u;

// The cascade step loop from the attempt's position (px, py, pz) and its three start words (the position in cascade
// 0, as bits). Steps to the next cascade while the position is outside [-1, 1]^3 and a next cascade exists; then
// one vote: every lane must see a component strictly inside 1 (or NaN). Same loads, same float ops in the same data
// order as the translation's step loop, one function for both attempts (R2 = R5b).
// Returns CELL_FOUND (c = cascade and its position), CELL_NONE, or CELL_CAP (4096 steps: main returns).
// The cap counter of the translation is the cascade index itself (both start at 0 and step by 1 together).
uint CascadeSelect(float px, float py, float pz, uint w0, uint w1, uint w2, out Cell c)
{
    c = (Cell)0;
    // X4 / X5: the record view and its byte base made here from the table word, not carried.
    uint recWord = TableWord0(CELL_REC_SLOT);
    uint recBase = SrvByteBase(recWord);
    ByteAddressBuffer rec = ResourceDescriptorHeap[HeapIndexSrv(recWord)];

    uint casc = 0u;
    uint bx = w0;
    uint by = w1;
    uint bz = w2;
    P05S3_LOOP for (;;)
    {
        precise float x = asfloat(bx);
        precise float y = asfloat(by);
        precise float z = asfloat(bz);
        precise bool inX = abs(x) <= 1.0f;
        precise bool inY = abs(y) <= 1.0f;
        precise bool inZ = abs(z) <= 1.0f;
        bool inside = and(and(inY, inX), inZ);
        // Outside: step on while a next cascade exists (the count is read only on this path).
        uint next = 0u;
        if (!inside)
        {
            uint count = rec.Load(CELL_REC_COUNT + recBase);
            next = select((count - 1u) > casc, 0xFFFFFFFFu, 0u);
        }
        if (next == 0xFFFFFFFFu)
        {
            casc += 1u;
            uint rowOff = casc << 4u;
            uint offXyw = WaveReadLaneFirst(CELL_REC_XYW + rowOff);
            uint offZs = WaveReadLaneFirst(CELL_REC_ZS + rowOff);
            uint4 r = rec.Load4(RawOff(OffsetAdd(offXyw, recBase)));
            uint rz = rec.Load(RawOff(OffsetAdd(offZs, recBase)));
            precise float sxy = asfloat(r.w);
            precise float nx = mad(sxy, px, asfloat(r.x));
            precise float ny = mad(sxy, py, asfloat(r.y));
            precise float nz = mad(asfloat(rz), pz, asfloat(r.z));
            bx = asuint(nx);
            by = asuint(ny);
            bz = asuint(nz);
            if (!(casc < TRIP_CAP))
            {
                return CELL_CAP;
            }
            continue;
        }
        // The vote: |c| from the bits (sign cleared), compared ordered against 1.
        precise bool geX = 1.0f <= asfloat(bx & 0x7FFFFFFFu);
        precise bool geY = 1.0f <= asfloat(by & 0x7FFFFFFFu);
        precise bool geZ = 1.0f <= asfloat(bz & 0x7FFFFFFFu);
        bool anyIn = or(!geZ, or(!geY, !geX));
        c.cascade = casc;
        c.c01 = x;
        c.c02 = y;
        c.c03 = z;
        return select(WaveActiveAllTrue(anyIn), CELL_FOUND, CELL_NONE);
    }
}

// The base cell of the occupancy test: the layer and the cell (x, y, z) of the cascade-space position, and the
// grid dims. All values uniform (WaveReadLaneFirst as the translation).
struct CellBase
{
    uint layer;
    uint x;
    uint y;
    uint z;
    uint dimX;
    uint dimZ;
};

// The prefix before the corner test, in the translation's order: p * 0.5 + 0.5, the layer through float, the dims
// load, dim * h - 0.5, then the three cells (fptosi each, then WaveReadLaneFirst).
CellBase CellPrefix(Cell c)
{
    CellBase b;
    uint recWord = TableWord0(CELL_REC_SLOT);   // X5: read again (a wave vote came in between)
    uint recBase = SrvByteBase(recWord);
    ByteAddressBuffer rec = ResourceDescriptorHeap[HeapIndexSrv(recWord)];
    precise float hx = mad(c.c01, 0.5f, 0.5f);
    precise float hy = mad(c.c02, 0.5f, 0.5f);
    precise float hz = mad(c.c03, 0.5f, 0.5f);
    precise float layerF = (float)c.cascade;
    b.layer = WaveReadLaneFirst((uint)layerF);
    uint2 dims = rec.Load2(CELL_REC_DIMS + recBase);
    b.dimX = dims.x;
    b.dimZ = dims.y;
    precise float dxF = (float)dims.x;
    precise float dzF = (float)dims.y;
    precise float fx = mad(dxF, hx, -0.5f);
    precise float fy = mad(dxF, hy, -0.5f);
    precise float fz = mad(dzF, hz, -0.5f);
    b.x = WaveReadLaneFirst((uint)(int)fx);
    b.y = WaveReadLaneFirst((uint)(int)fy);
    b.z = WaveReadLaneFirst((uint)(int)fz);
    return b;
}

// Corner k (bits: 4 = +x, 2 = +y, 1 = +z) of the base cell: in bounds (unsigned against the dims, and no
// component negative) and its clamped grid index z + Z y + Z X x + X L X Z.
bool CornerInBounds(CellBase b, uint k, out uint idx)
{
    uint cx = b.x + ((k >> 2u) & 1u);
    uint cy = b.y + ((k >> 1u) & 1u);
    uint cz = b.z + (k & 1u);
    uint layerBase = ((b.dimX * b.layer) * b.dimX) * b.dimZ;
    idx = TypedIdx(cz + b.dimZ * cy + (b.dimZ * b.dimX) * cx + layerBase);
    return and(and(cx < b.dimX, cy < b.dimX), and(cz < b.dimZ, (int)(cx | cy | cz) >= 0));
}

// X1: flag8 = OR over the 8 corners of (corner in bounds and its bit 29 clear). The translation's two trees are
// the short-circuit form of this OR (proved path by path, u-dxil-shape section 3); P05S3_TREE picks the form here,
// each one re-proved on its own compiled DXIL (T3 treeproof). Every form reads each loaded word through
// WaveReadLaneFirst, as the translation does (form 0 then needs no extra wave op outside the cut tree).
bool AnyFreeCorner(Cell c)
{
    CellBase b = CellPrefix(c);
    P05S3_TYPED_SRV(occ, 0, CELL_OCC_SLOT);   // X4: the occupancy view at its use
#if P05S3_TREE == 0
    // Branch-free: all 8 loads (clamped index, no side effects), each word through WaveReadLaneFirst as the
    // translation reads it, masked by the corner's in-bounds test, one OR.
    uint m = 0u;
    [unroll] for (uint k = 0u; k < 8u; ++k)
    {
        uint idx;
        bool inb = CornerInBounds(b, k, idx);
        uint w = WaveReadLaneFirst(asuint(occ[idx].x));
        m |= select(and(inb, (w & CELL_OCC_BIT) == 0u), 1u << k, 0u);
    }
    return m != 0u;
#elif P05S3_TREE == 1
    // A loop over the in-bounds corners, lowest first; loads only those, stops at the first free one.
    uint m = 0u;
    [unroll] for (uint k = 0u; k < 8u; ++k)
    {
        uint idx;
        m |= select(CornerInBounds(b, k, idx), 1u << k, 0u);
    }
    [loop] while (m != 0u)
    {
        uint k = firstbitlow(m);
        m &= m - 1u;
        uint idx;
        CornerInBounds(b, k, idx);
        if ((WaveReadLaneFirst(asuint(occ[idx].x)) & CELL_OCC_BIT) == 0u)
        {
            return true;
        }
    }
    return false;
#else
    // Eight unrolled tests with early stop (loads only in-bounds corners until the first free one).
    bool hit = false;
    [unroll] for (uint k = 0u; k < 8u; ++k)
    {
        uint idx;
        bool inb = CornerInBounds(b, k, idx);
        if (and(!hit, inb))
        {
            hit = (WaveReadLaneFirst(asuint(occ[idx].x)) & CELL_OCC_BIT) == 0u;
        }
    }
    return hit;
#endif
}
// ==== END C6 ====================================================================================================

#endif // P05S3_CELL_HLSLI
