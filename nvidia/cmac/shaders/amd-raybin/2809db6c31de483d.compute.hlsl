// 2809db6c31de483d, compute: CS_GenerateRayBinOffsets (indirect diffuse lighting), AMD cards only.
// Speed plan p09-g1-a (2026-12-26), switch CMAC_AMD_RAYBIN_SCAN: built into `amd-raybin/` (and its
// `heap-2097152/`), never into the replacements' own folder, so no other card and no run without the
// switch ever reads it (`cmac-gpu` `shader_replace::take_amd_raybin`).
//
// What the console program does (its listing, 64 threads, one group a dispatch in the frames read):
// thread i (i = 64 g + lane, g the group plus the first group of this part) with i < x * y (dwords at
// bytes 144 and 148 of table +0x80's constants) walks the 8 bin types t in order:
//   n = counts[8 i + t] (table +0x0, a typed buffer); offsets[8 i + t] = run (table +0x60, all four
//   components); if n != 0: c = (n + 31) >> 5; the wave's first lane adds the wave's sum of c to the
//   counter (dword 0 of table +0x40, raw) and the lane's base is that return plus the exclusive wave
//   prefix of c; then for k = 0 .. c - 1: list[base + k] = ((32 k + run + (i * stride << 15)) & 0x7ffffff)
//   | (k == c - 1 ? n << 27 : 0) (table +0x20, all four components; stride the dword at byte 500 of the
//   constants); run += n.
// The translation adds a guard on the store loop: after 4,096 passes the lane ends (no later type, no
// later offset); it does so only when c > 4096. This file keeps it.
//
// The same values at the same indices, in one wave's work plus a flat store pass:
// - one group of 256 threads (4 waves of 64); the first wave does the console's 64 lanes: all 8 counts
//   loaded at once, the 8 offsets stored, the guard's end found per lane, and per type the wave's sum
//   and exclusive prefix of c (as the console: lanes ended or with n == 0 add nothing);
// - ONE atomic add of the sum over the 8 types (the console makes 8 in type order, each returning the
//   counter before it): the program is one wave and alone in its barrier group, so type t's return
//   is the first return plus the sums of the types before it, and the counter ends the same;
// - the list stores, at most min(c, 4096) per lane and type (the guard's), flattened over all 256
//   threads: store s belongs to the segment (type, lane) whose start (an exclusive prefix over the 512
//   segments, type-major) is the last at or below s, k = s - start. Every index is written once, so
//   their order does not matter.
// Bounds as the translation's: elements min 134217727; slots of the list entries with bits 28-29
// cleared, min the null slot; the constant view's slot from the top bit (the heap view) or the low 28
// bits, min the null slot; the counter's byte from bits 28-29 of its entry.
//
// Assumed, as the gate (gate-a3-a3-2809.md) read it: the counts (an SRV) are not the memory of the
// offsets (a UAV) in the same dispatch, so the counts may be read before the offsets are written; and
// list indices do not wrap past 2^32 (a counter that near 2^32 already holds wrong bins).

#include "../replace/view_heap_layout.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

ByteAddressBuffer table_lists : register(t252, space1);

static const uint MAX_ELEMENT = 134217727u;
static const uint PASS_CAP = 4096u;
static const uint TYPES = 8u;
static const uint LANES = 64u;
static const uint SEGMENTS = TYPES * LANES;
static const uint THREADS = 256u;

groupshared uint seg_start[SEGMENTS];
groupshared uint seg_base[SEGMENTS];
groupshared uint seg_run[SEGMENTS];
groupshared uint seg_n[SEGMENTS];
groupshared uint lane_high[LANES];
groupshared uint stores_total;

// The heap slot in the list entry for byte b of the table (ud[1].y, user-data dword 5).
uint table_entry(uint b) { return table_lists.Load(((ud[1].y + b) >> 5u) << 2u); }
// A buffer view's slot: the entry without its shift bits, min the null slot.
uint view_slot(uint e) { return min(e & 0xCFFFFFFFu, NULL_SLOT); }

[WaveSize(64)]
[numthreads(256, 1, 1)]
void main(uint3 group : SV_GroupID, uint flat : SV_GroupIndex)
{
    if (flat < LANES)
    {
        // The console's lane: the translation's ((first thread & ~63) + lane) & 63 of the first wave.
        uint lane = flat;
        uint i = ((group.x + ud[1].z) << 6u) + lane;

        uint ce = table_entry(128u);
        bool in_heap = (int)ce < 0;
        ByteAddressBuffer constants = ResourceDescriptorHeap[min(in_heap ? HEAP_VIEW_SLOT : (ce & 0x0FFFFFFFu), NULL_SLOT)];
        uint cb = in_heap ? (ce << 4u) : 0u;
        uint4 dims = constants.Load4(cb + 144u);
        bool active = dims.y * dims.x > i;

        uint n[TYPES];
        uint high = 0u;
        [unroll] for (uint t0 = 0u; t0 < TYPES; ++t0) { n[t0] = 0u; }
        if (active)
        {
            uint stride = constants.Load4(cb + 496u).y;
            high = (i * stride) << 15u;
            Buffer<float4> counts = ResourceDescriptorHeap[view_slot(table_entry(0u))];
            [unroll] for (uint t1 = 0u; t1 < TYPES; ++t1)
            {
                n[t1] = asuint(counts[min((i << 3u) + t1, MAX_ELEMENT)].x);
            }
        }

        RWBuffer<float4> offsets = ResourceDescriptorHeap[view_slot(table_entry(96u))];
        bool alive = active;
        uint run = 0u;
        uint chunks[TYPES];
        uint stores[TYPES];
        uint run_at[TYPES];
        bool any_part = false;
        [unroll] for (uint t2 = 0u; t2 < TYPES; ++t2)
        {
            run_at[t2] = run;
            if (alive)
            {
                offsets[min((i << 3u) + t2, MAX_ELEMENT)] = asfloat(run).xxxx;
            }
            bool part = alive && n[t2] != 0u;
            uint c = (n[t2] + 31u) >> 5u;
            chunks[t2] = part ? c : 0u;
            stores[t2] = part ? min(c, PASS_CAP) : 0u;
            any_part = any_part || WaveActiveAnyTrue(part);
            if (part && c > PASS_CAP)
            {
                alive = false;   // the translation's guard: the lane ends after its 4,096th store
            }
            else if (alive)
            {
                run += n[t2];
            }
        }

        uint sums[TYPES];
        uint grand = 0u;
        [unroll] for (uint t3 = 0u; t3 < TYPES; ++t3)
        {
            sums[t3] = WaveActiveSum(chunks[t3]);
            grand += sums[t3];
        }
        uint first = 0u;
        if (any_part && WaveIsFirstLane())
        {
            uint ae = table_entry(64u);
            RWByteAddressBuffer counter = ResourceDescriptorHeap[view_slot(ae)];
            counter.InterlockedAdd((ae >> 26u) & 12u, grand, first);
        }
        first = WaveReadLaneFirst(first);

        uint type_base = first;
        uint start = 0u;
        [unroll] for (uint t4 = 0u; t4 < TYPES; ++t4)
        {
            uint seg = t4 * LANES + lane;
            seg_start[seg] = start + WavePrefixSum(stores[t4]);
            seg_base[seg] = type_base + WavePrefixSum(chunks[t4]);
            seg_run[seg] = run_at[t4];
            seg_n[seg] = n[t4];
            type_base += sums[t4];
            start += WaveActiveSum(stores[t4]);
        }
        lane_high[lane] = high;
        if (lane == 0u)
        {
            stores_total = start;
        }
    }
    GroupMemoryBarrierWithGroupSync();

    uint total = stores_total;
    if (total == 0u)
    {
        return;
    }
    RWBuffer<float4> list = ResourceDescriptorHeap[view_slot(table_entry(32u))];
    for (uint s = flat; s < total; s += THREADS)
    {
        // The last segment starting at or below s (segment 0 starts at 0); it holds s.
        uint at = 0u;
        [unroll] for (uint step = SEGMENTS / 2u; step != 0u; step >>= 1u)
        {
            if (seg_start[at + step] <= s)
            {
                at += step;
            }
        }
        uint k = s - seg_start[at];
        uint n_at = seg_n[at];
        uint last = ((n_at + 31u) >> 5u) - 1u;
        uint value = ((((k << 5u) + seg_run[at]) + lane_high[at & (LANES - 1u)]) & 0x07FFFFFFu) | (k == last ? n_at << 27u : 0u);
        list[min(seg_base[at] + k, MAX_ELEMENT)] = asfloat(value).xxxx;
    }
}
