// 9d1d228b02e56a96, compute: CS_GenerateRayBinOffsets (the ray-tracing pass's second ray-bin offsets
// program), AMD cards only. Next plan onewave-4 (2026-12-27), switch CMAC_AMD_RAYBIN_9D1D (a sub-switch
// of CMAC_AMD_RAYBIN_SCAN: on only with it): built into `amd-raybin/` (and its `heap-2097152/`),
// never into the replacements' own folder, so no other card and no run without the switch ever reads
// it (`cmac-gpu` `shader_replace::take_amd_raybin_9d1d`).
//
// What the console program does (its listing: the same body as 2809's, 64 threads, one wave a
// dispatch, alone in its barrier group in the frames read): thread i (i = 64 g + lane, g the group
// plus the first group of this part, user-data dword 10) with i < bound (the dword at byte
// ((rc + 49) << 4) | 8 of the constants, rc the root constant in user-data dword 6; the constants
// are table entry +0x1020 of the table in user-data dword 4) walks the 8 bin types t in order:
//   n = counts[8 i + t] (table +0x00, a typed buffer); offsets[8 i + t] = run (table +0x40, all four
//   components); if n != 0: c = (n + 31) >> 5; the wave's first lane adds the wave's sum of c to the
//   counter (dword 0 of table +0x20, raw) and the lane's base is that return plus the exclusive wave
//   prefix of c; then for k = 0 .. c - 1: list[base + k] = ((32 k + run + i * S * S) & 0x7ffffff)
//   | (k == c - 1 ? n << 27 : 0) (table +0x60, all four components; S the dword at byte 0xb4 of the
//   constants); run += n.
// The translation adds a guard on the store loop: after 4,096 passes the lane ends (no later type, no
// later offset); it does so only when c > 4096. This file keeps it.
//
// The light one-wave form (onewave-4's N0 verdict; not 2809's 256-thread form, whose LDS table and
// group barrier cost more than this program's whole dispatch):
// - one group of 64 threads, one wave, no group memory, no barrier;
// - the 8 counts loaded at once, then each lane's offsets, chunks and guard end found from them alone;
// - ONE atomic add of the sum over the 8 types (the console makes 8 in type order, each returning the
//   counter before it): the program is one wave and alone in its barrier group, so type t's return
//   is the first return plus the wave sums of the types before it, and the counter ends the same;
// - then, type by type as the console: every lane's offset, then every lane's list stores (the same
//   per-lane store loop, min(c, 4096) stores). The writes are the console's, in its order per type;
//   only the atomic comes before the first offset store.
// Bounds as the translation's: elements min 134217727; slots of the list entries with bits 28-29
// cleared, min the null slot; the constant view's slot from the top bit (the heap view) or the low 28
// bits, min the null slot; the bound's byte (low 2 bits cleared) min 0x7fffffc0; the counter's byte
// from bits 28-29 of its entry.
//
// Assumed, as 2809's gate read it: the counts (an SRV) are not the memory of the offsets or the list
// (UAVs) in the same dispatch, so the counts may be read before the offsets are written; and list
// indices do not wrap past 2^32 (a counter that near 2^32 already holds wrong bins).

#include "../replace/view_heap_layout.hlsli"

// User-data dwords 0-11, as the translation places them (its b0 is the console's user data, one
// dword each: 4 = the constants' table, 5 = the views' table, 6 = rc, 10 = the first group).
cbuffer UserData : register(b0, space0) { uint4 ud[3]; };

ByteAddressBuffer table_lists : register(t252, space1);

static const uint MAX_ELEMENT = 134217727u;
static const uint PASS_CAP = 4096u;
static const uint TYPES = 8u;
static const uint BOUND_CAP = 0x7FFFFFC0u;

// The heap slot in the list entry for byte b of the table that starts at byte `table`.
uint table_entry(uint table, uint b) { return table_lists.Load(((table + b) >> 5u) << 2u); }
// A buffer view's slot: the entry without its shift bits, min the null slot.
uint view_slot(uint e) { return min(e & 0xCFFFFFFFu, NULL_SLOT); }

[WaveSize(64)]
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint lane : SV_GroupIndex)
{
    uint i = ((group.x + ud[2].z) << 6u) + lane;
    uint views = ud[1].y;

    uint ce = table_entry(ud[1].x, 4128u);
    bool in_heap = (int)ce < 0;
    ByteAddressBuffer constants = ResourceDescriptorHeap[min(in_heap ? HEAP_VIEW_SLOT : (ce & 0x0FFFFFFFu), NULL_SLOT)];
    uint cb = in_heap ? (ce << 4u) : 0u;
    uint bound = constants.Load(min(cb + ((((ud[1].z + 49u) << 4u) | 8u) & ~3u), BOUND_CAP));
    bool active = bound > i;

    uint n[TYPES];
    uint high = 0u;
    [unroll] for (uint t0 = 0u; t0 < TYPES; ++t0) { n[t0] = 0u; }
    if (active)
    {
        uint stride = constants.Load4(cb + 176u).y;
        high = i * stride * stride;
        Buffer<float4> counts = ResourceDescriptorHeap[view_slot(table_entry(views, 0u))];
        [unroll] for (uint t1 = 0u; t1 < TYPES; ++t1)
        {
            n[t1] = asuint(counts[min((i << 3u) + t1, MAX_ELEMENT)].x);
        }
    }

    // Each lane's walk from its counts alone: where it is alive, its run before each type, its chunks
    // (what the atomic adds) and its stores (the guard's).
    bool alive = active;
    uint run = 0u;
    bool alive_at[TYPES];
    uint run_at[TYPES];
    uint chunks[TYPES];
    uint stores[TYPES];
    bool any_part = false;
    [unroll] for (uint t2 = 0u; t2 < TYPES; ++t2)
    {
        alive_at[t2] = alive;
        run_at[t2] = run;
        bool part = alive && n[t2] != 0u;
        uint c = (n[t2] + 31u) >> 5u;
        chunks[t2] = part ? c : 0u;
        stores[t2] = part ? min(c, PASS_CAP) : 0u;
        any_part = any_part || part;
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
    if (WaveActiveAnyTrue(any_part) && WaveIsFirstLane())
    {
        uint ae = table_entry(views, 32u);
        RWByteAddressBuffer counter = ResourceDescriptorHeap[view_slot(ae)];
        counter.InterlockedAdd((ae >> 26u) & 12u, grand, first);
    }
    first = WaveReadLaneFirst(first);

    RWBuffer<float4> offsets = ResourceDescriptorHeap[view_slot(table_entry(views, 64u))];
    RWBuffer<float4> list = ResourceDescriptorHeap[view_slot(table_entry(views, 96u))];
    uint type_base = first;
    [unroll] for (uint t4 = 0u; t4 < TYPES; ++t4)
    {
        if (alive_at[t4])
        {
            offsets[min((i << 3u) + t4, MAX_ELEMENT)] = asfloat(run_at[t4]).xxxx;
        }
        uint base = type_base + WavePrefixSum(chunks[t4]);
        uint c4 = chunks[t4];
        uint mark = n[t4] << 27u;   // the last chunk's (k == c - 1) count bits
        for (uint k = 0u; k < stores[t4]; ++k)
        {
            uint value = ((((k << 5u) + run_at[t4]) + high) & 0x07FFFFFFu) | (k == c4 - 1u ? mark : 0u);
            list[min(base + k, MAX_ELEMENT)] = asfloat(value).xxxx;
        }
        type_base += sums[t4];
    }
}
