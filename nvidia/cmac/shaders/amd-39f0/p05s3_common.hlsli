// p05s3_common.hlsli - shared part of the AMD-only hand program for compute 39f0e9aeb156a61c (speed plan p05-s3).
// Our own code. Bindings, table and view helpers, the translator's float idioms, the LDS map, the lever defines and
// the records passed between the region functions. Every region file includes this one first.
//
// Exactness rules for every function that includes this file:
// - every float local is `precise` (the build has no -Gis; without `precise` dxc adds fast-math flags);
// - every float compare is a `precise bool` (or sits inside a `precise` float's definition): a plain compare
//   gets the `fast` flag, and dxc may then fold it as if no NaN could come;
// - a fused multiply-add is `mad()`; an unfused multiply then add stays two ops;
// - an unordered compare is written as the negated ordered one, e.g. `!(a >= b)`;
// - a bit-pattern store is `asfloat(constant)`, never float math;
// - `and()` / `or()` / `select()` instead of `&&` / `||` / `?:` on scalars (HLSL 2021 short-circuits those into
//   branches);
// - no dynamically indexed local arrays (they can lower to scratch);
// - heap indices only through HeapIndexSrv / HeapIndexUav (the null and heap-view slots come from
//   view_heap_layout.hlsli, so both heap sizes build from this one source).
#ifndef P05S3_COMMON_HLSLI
#define P05S3_COMMON_HLSLI

#include "../replace/view_heap_layout.hlsli"

// ---------------------------------------------------------------------------------------------------------------
// Levers (development only; the chosen set is written in here as the defaults and the build passes no define).
// ---------------------------------------------------------------------------------------------------------------
#ifndef P05S3_TREE
#define P05S3_TREE 0        // occupancy test: 0 branch-free batch, 1 loop over the in-bounds mask, 2 eight ifs
#endif
#ifndef P05S3_CUT
#define P05S3_CUT 2         // 0: no handle remake / re-read (attribution only), 1: handles at use, 2: + re-reads
#endif
#ifndef P05S3_PIN
#define P05S3_PIN 0         // 1: retry table words get the always-zero `((g2 >> 12) << 5)` term
#endif
#ifndef P05S3_STASH
#define P05S3_STASH 0       // 1: probe floats through LDS 67..127, 2: + the candidate across the attempt join
#endif
#ifndef P05S3_FENCE
#define P05S3_FENCE 0       // 1: WaveReadLaneFirst re-read of a stashed record, 2: GroupMemoryBarrier()
#endif
#ifndef P05S3_LOOPATTR
#define P05S3_LOOPATTR 0    // 0: [loop] on the step and retry loops, 1: no attribute
#endif
#ifndef P05S3_MASK
#define P05S3_MASK 0        // material table: 0 switch, 1 select chain
#endif

#if P05S3_LOOPATTR == 0
#define P05S3_LOOP [loop]
#else
#define P05S3_LOOP
#endif

// ---------------------------------------------------------------------------------------------------------------
// Bindings: exactly the translation's interface (root constants b0, the t252 table list, the two static samplers,
// everything else through the descriptor heap). No [RootSignature]: the layer builds it from the translation's.
// ---------------------------------------------------------------------------------------------------------------
cbuffer UserData : register(b0, space0) { uint4 ud[2]; };
ByteAddressBuffer table_lists : register(t252, space1);
SamplerState smp_linear_wrap : register(s0, space0);   // static: linear, wrap, max LOD 12
SamplerState smp_point_clamp : register(s1, space0);   // static: point, clamp, max LOD 12
groupshared uint lds[128];                              // 512 B, as the translation

// LDS map (dword indices). One wave per group, so no barrier is needed between a lane's store and another's load.
static const uint LDS_COVER = 0u;        // coverage sum (lane 0 clears, lanes add)
static const uint LDS_COUNT = 1u;        // pack count n (lane 0 clears, lanes add with return = slot)
static const uint LDS_SLOT0 = 2u;        // slot i: dwords 2 + 2i (value) and 3 + 2i (packed pair), i < 32
static const uint LDS_STD = 66u;         // lane 0: the deviation term
static const uint LDS_STASH0 = 67u;      // 67..127: never used by the translation (STASH lever only)
static const uint LDS_STASH_DWORDS = 61u;

// Translator limits.
static const uint TRIP_CAP = 4096u;              // every loop's trip cap (its exit is a `return`)
static const uint MAX_TYPED_INDEX = 134217727u;  // typed buffer element clamp
static const uint MAX_RAW_OFFSET = 2147483584u;  // raw buffer byte clamp

// ---------------------------------------------------------------------------------------------------------------
// Table words and heap indices.
// ---------------------------------------------------------------------------------------------------------------
// User data row 1: x = table 0 base, y = table 1 base, z = first group of this dispatch part.
uint Table0Base() { return ud[1].x; }
uint Table1Base() { return ud[1].y; }
uint FirstGroup() { return ud[1].z; }

// The 32-bit word for byte `byteOff` of a table: word index ((base + byteOff) >> 5) << 2 into t252.
uint TableWordAt(uint base, uint byteOff) { return table_lists.Load(((base + byteOff) >> 5u) << 2u); }
// Slot `slot` of table 0 or 1 (32 bytes a slot).
uint TableWord0(uint slot) { return TableWordAt(Table0Base(), slot * 32u); }
uint TableWord1(uint slot) { return TableWordAt(Table1Base(), slot * 32u); }

// Raw (ByteAddress) SRV words: the top bit selects the heap view, whose byte base is word << 4.
uint HeapIndexSrv(uint w) { return min(select((int)w < 0, HEAP_VIEW_SLOT, w & 0x0FFFFFFFu), NULL_SLOT); }
// Byte base of a raw SRV: heap view -> w << 4, else the word's offset bits ((w >> 26) & 12).
uint SrvByteBase(uint w) { return select((int)w < 0, w << 4u, (w >> 26u) & 12u); }
// The same with 0 when not the heap view (the form some sites use; copy the site).
uint SrvByteBase0(uint w) { return select((int)w < 0, w << 4u, 0u); }
// Every other view (UAVs, typed SRVs, textures): the word without its offset bits 28-29, min the null slot.
uint HeapIndexUav(uint w) { return min(w & 0xCFFFFFFFu, NULL_SLOT); }
// Byte offset bits of a raw UAV word.
uint UavByteOffset(uint w) { return (w >> 26u) & 12u; }
// Note: a ud read after a wave op is a new cbufferLoadLegacy (dxc treats wave ops as memory clobbers); where the
// translation reads ud once, read ud[1] once into a local and pass its words (TableWordAt).
// The translator's offset add: a + off, keeping a when the add wraps.
uint OffsetAdd(uint a, uint off) { uint s = a + off; return select(s < off, a, s); }
// Address clamps.
uint TypedIdx(uint i) { return min(i, MAX_TYPED_INDEX); }
uint RawOff(uint o) { return min(o, MAX_RAW_OFFSET); }

// Views made at their use (X4): one declaration next to the load, from the table slot.
#define P05S3_RAW_SRV(name, table, slot)  ByteAddressBuffer name = ResourceDescriptorHeap[HeapIndexSrv(TableWord##table(slot))]
#define P05S3_RAW_UAV(name, table, slot)  RWByteAddressBuffer name = ResourceDescriptorHeap[HeapIndexUav(TableWord##table(slot))]
#define P05S3_TYPED_SRV(name, table, slot) Buffer<float4> name = ResourceDescriptorHeap[HeapIndexUav(TableWord##table(slot))]
#define P05S3_TYPED_UAV(name, table, slot) RWBuffer<float4> name = ResourceDescriptorHeap[HeapIndexUav(TableWord##table(slot))]
#define P05S3_TEX2D(name, table, slot)    Texture2D<float4> name = ResourceDescriptorHeap[HeapIndexUav(TableWord##table(slot))]
#define P05S3_TEX2DU(name, table, slot)   Texture2D<uint4> name = ResourceDescriptorHeap[HeapIndexUav(TableWord##table(slot))]

// ---------------------------------------------------------------------------------------------------------------
// Lane and probe.
// ---------------------------------------------------------------------------------------------------------------
// The translator's lane: ((first lane's flat thread id) & ~31) + wave lane index, low 5 bits. With one wave32 group
// this is the lane index; the form is kept so the program keeps the translation's ops.
uint LaneOfTranslation(uint flatTid) { return ((WaveReadLaneFirst(flatTid) & 0xFFFFFFE0u) + WaveGetLaneIndex()) & 31u; }
// The group's probe: group x plus the first group of this part.
uint ProbeIndex(uint3 gid) { return gid.x + FirstGroup(); }

// ---------------------------------------------------------------------------------------------------------------
// Translator float idioms (one function each; each site copies the form the translation uses there).
// ---------------------------------------------------------------------------------------------------------------
// Legacy multiply: 0 when either operand is 0 (also 0 * inf and 0 * NaN), else the IEEE product.
float LegacyMul(float a, float b)
{
    precise float p = a * b;
    precise bool az = a == 0.0f;
    precise bool bz = b == 0.0f;
    precise float r = select(or(az, bz), 0.0f, p);
    return r;
}
// The sites where the translator checks only one operand (the other is known finite and non-zero there).
float LegacyMulA(float a, float b)
{
    precise float p = a * b;
    precise bool az = a == 0.0f;
    precise float r = select(az, 0.0f, p);
    return r;
}
float LegacyMulB(float a, float b)
{
    precise float p = a * b;
    precise bool bz = b == 0.0f;
    precise float r = select(bz, 0.0f, p);
    return r;
}
// (Sites with no check at all are a plain `precise` multiply.)

// Fraction with the 1-ulp clamp: frac can round up to 1.0; the hardware op never returns 1.0.
float FrcT(float x)
{
    precise float f = frac(x);
    precise bool one = f >= 1.0f;
    precise float r = select(one, asfloat(0x3F7FFFFFu), f);
    return r;
}

// Sine and cosine of an angle in revolutions: reduce by round-to-nearest-even (x itself when x is 0), scale by
// 2 pi, then force the exact zeros the hardware gives at a quarter (cos) and a half (sin) turn.
float RevReduce(float x)
{
    precise float d = x - round(x);
    precise bool zero = x == 0.0f;
    precise float r = select(zero, x, d);
    return r;
}
float CosRev(float x)
{
    precise float r = RevReduce(x);
    precise float t = r * asfloat(0x40C90FDBu);
    precise float c = cos(t);
    precise bool quarter = abs(r) == 0.25f;
    precise float v = select(quarter, 0.0f, c);
    return v;
}
float SinRev(float x)
{
    precise float r = RevReduce(x);
    precise float t = r * asfloat(0x40C90FDBu);
    precise float s = sin(t);
    precise bool half_turn = abs(r) == 0.5f;
    precise float v = select(half_turn, 0.0f, s);
    return v;
}

// f32 -> f16 bits, round to nearest even, with the translator's denormal, overflow and NaN (0x7E00 | mantissa) rules.
// Integer bit math only: never f32tof16 or half (with -enable-16bit-types those are real halves).
uint F32ToF16Rne(float x)
{
    uint u = asuint(x);
    uint sgn = (u >> 16u) & 0x8000u;
    uint a = u & 0x7FFFFFFFu;
    uint t = a - 0x38000000u;
    uint nrm = ((t + 4095u) + ((t >> 13u) & 1u)) >> 13u;
    nrm = select(nrm >= 0x7C00u, 0x7C00u, nrm);
    precise float scaled = asfloat(a + 0x0C000000u);
    precise float rounded = round(scaled);
    uint den = (uint)rounded;
    uint h = select(a < 0x38800000u, den, nrm);
    h = select(a > 0x7F800000u, ((a >> 13u) & 1023u) | 0x7E00u, h);
    return h | sgn;
}

// max(0, x) with the +0 fix: a zero input (either sign) gives +0.
float MaxZeroT(float x)
{
    precise float m = max(0.0f, x);
    precise float r = select((asuint(x) & 0x7FFFFFFFu) == 0u, 0.0f, m);
    return r;
}

// 24-bit multiply-add (the operands' low 24 bits).
uint U24Mad(uint a, uint b, uint c) { return (a & 0xFFFFFFu) * (b & 0xFFFFFFu) + c; }

// The bit pattern the lane clear stores (a negative denormal; never through float math).
static const uint LANE_CLEAR_BITS = 0x81FFEFFFu;
// The bit pattern of the pre-loop clear.
static const uint PRE_CLEAR_BITS = 0x0000FFFFu;

// LDS stash (STASH lever): every lane stores the same uniform word; the load goes through WaveReadLaneFirst.
void StashPut(uint dw, uint v) { lds[LDS_STASH0 + dw] = v; }
uint StashGet(uint dw) { return WaveReadLaneFirst(lds[LDS_STASH0 + dw]); }

// ---------------------------------------------------------------------------------------------------------------
// Records passed between the region functions (field lists from the T6 contracts; names are ours, the scratch
// cross-reference xref-u0.md maps them). Fields named fNN / sNN / hNN / aNN / cNN / bNN have no known meaning yet;
// the unit that writes them may rename them (and the readers with it).
// ---------------------------------------------------------------------------------------------------------------
// Probe: the uniform values the main loop carries (made in P0-P7). Values that are only a bitcast or a widening of
// a field are made at use; handles and table / root-constant values are made or read again at use (X4, X5).
struct Probe
{
    uint   layers;
    uint   rec_w1;
    uint   pix_y;
    uint   pix_x;
    float  nrm_y;
    float  nrm_x;
    float  nrm_z;
    float  onb_0;
    float  onb_1;
    float  onb_2;
    float  onb_3;
    float  onb_4;
    uint   seed_a;
    uint   rec_w2_top8;
    uint   rec_w0_top6;
    uint   t0s28_w2;
    float  h16_scaled;
    bool   onb_2_zero;
    bool   onb_4_zero;
    bool   onb_0_zero;
    uint   t1s4_w2;
    uint   t1s4_w3;
    float  t0s28_w2_f;
    float  t1s4_w1_f;
    float  t1s4_w0_f;
    uint   p7_bits;
    uint   tex_x;
    uint   tex_y;
    bool   low_score;
    uint   t1s16_w2;
    uint   p7_first;
    uint   stride;
    uint   t1s16_w0;
    uint   t1s15_w2;
    uint   t0s123_w3;
    uint   t0s123_w0;
    uint   mul_a;
    uint   t0s122_w2;
    uint   t0s122_w3;
    bool   zero_a;
    bool   test_a;
    bool   zero_b;
    uint   mul_b;
    uint   seed_b;
    bool   test_b;
};

// Setup: P0-P3 results that P4-P7 use and the loop does not carry (C1 -> C2, C3).
struct Setup
{
    float  s00;
    float  s01;
    uint   s02;
    uint   s03;
    bool   s04;
    bool   s05;
    uint   s06;
    uint   s07;
    float  s08;
    float  s09;
    float  s10;   // per lane
    uint   s11;   // per lane
    float  s12;   // per lane
    float  s13;   // per lane
    uint   s14;   // per lane
    float  ray_a_f;   // per lane
    uint   ray_a;   // per lane
    float  ray_b_f;   // per lane
    uint   ray_b;   // per lane
    float  ray_c;   // per lane
    float  s20;
    float  s21;
    uint   s22;
    uint   s23;
    // C1 only (P0 -> P3, across the validity vote): kept so P3 reuses P0's values as the translation does, instead
    // of a second root-constant read, a second table read and a second heap-index clamp (added by C1).
    uint   t0_base;    // table-0 base (user data row 1 x), read once at entry
    uint   cfg_word;   // the table word of view T1:16 (P3 loads through the same view)
    uint   v4_word;    // the table word of view T1:4 (P3 loads the same two words again)
    uint   seed_mid;   // the probe hash value whose two halves P3 mixes
};

// History: the P4 accumulators (C2 -> C3).
struct History
{
    uint   h00;
    uint   h01;
    uint   h02;
    float  h03;
    float  h04;   // per lane
    uint   h05;   // per lane
};

// First: the first placement attempt (R1) values that the cell search, the route, the retry and the lane tail
// read (C4 -> C5, C6, C7).
struct First
{
    float  a00;
    uint   a01;
    float  a02;
    uint   a03;
    uint   a04;
    uint   a05;
    uint   a06;
    float  a07;
    float  a08;
    float  a09;
    float  a10;
    float  a11;
    uint   pix_x;
    uint   pix_y;
    float  a14;
    float  a15;
    float  a16;
    float  a17;
    float  a18;
    uint   a19;
    uint   a20;
    bool   a21;
    float  a22;
    float  pos_x;
    float  pos_y;
    float  pos_z;
    uint   a26;
    uint   a27;
    uint   a28;
    float  a29;
    float  a30;
    float  a31;
    float  a32;
    float  a33;
    float  a34;
    float  a35;
    float  a36;
    uint   a37;
    uint   a38;
    uint   a39;
    uint   a40;
    uint   flags;
    float  a42;
    float  a43;
    uint   step_w0;
    float  a45;
    uint   step_w1;
    float  a47;
    float  a48;
    uint   step_w2;
};

// Cell: the cascade step result (cascade index and the cascade-space position) (C6).
struct Cell
{
    uint   cascade;
    float  c01;
    float  c02;
    float  c03;
};

// Retry: the retry placement (R5a) values (C5 -> C6, C7).
struct Retry
{
    uint   pix_x;
    uint   pix_y;
    float  pos_x;
    float  pos_y;
    float  pos_z;
    uint   b05;
    uint   b06;
    uint   b07;
    uint   b08;
    uint   b09;
    uint   b10;
    uint   flags;
    uint   step_w0;
    uint   step_w1;
    uint   step_w2;
};

// Main loop state (header phis): outer cap counter, layer i (from 1), budget.
struct LoopState
{
    uint guard;
    uint layer;
    uint budget;
};

// The lane's ray, carried through the loop (per lane): two components as bits and one as a float.
struct LaneRay
{
    uint  a;   // per lane
    uint  b;   // per lane
    float c;   // per lane
};

// Retry loop state (inner header phis): inner cap counter g2 (from 0), attempt k (from 1), budget b.
struct RetryState
{
    uint g2;
    uint k;
    uint b;
};

// The accepted placement, as the attempt join receives it (first attempt or retry), in the join's order.
struct Candidate
{
    uint  budget;      // budget (first attempt) or b - 1 (retry)
    uint  nrm_x_bits;
    uint  nrm_y_bits;
    uint  nrm_z_bits;
    uint  depth_bits;  // the lane tail picks -1.0 or this
    uint  pix_x;       // low 13 bits of the packed pixel
    uint  pix_y;       // next 13 bits
    float f0;
    float f1;
    float f2;
    float f3;
    uint  hash_a;      // xor'ed with the reversed lane in the lane tail
    uint  flags;       // | 32 in the lane tail
    uint  material;    // << 24, & 23, & 7 in the lane tail
    uint  hash_b;      // low 16 bits used in the lane tail
    float f4;
};

#endif // P05S3_COMMON_HLSLI
