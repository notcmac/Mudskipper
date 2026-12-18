// 2026-12-15: direct tiled lighting, adapted from vodka v0.7.5
// (926b76c, shaders/replace/tiled_light_rect.hlsli, GPL-3.0-or-later).
// Preserve material tests, depth and winding. Use CMAC's active heap layout.
// Direct draws use six vertices per tile. The optional paired path below
// replays the same three-vertex argument without rewriting GPU memory.
#include "replace/view_heap_layout.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[3]; };
ByteAddressBuffer tables : register(t252, space1);
static const uint maxOffset = 2147483584u;

uint word(uint base, uint offset) {
    return tables.Load(((base + offset) >> 5u) << 2u);
}

float4 main(uint id : SV_VertexID) : SV_Position {
    const uint4 args = ud[2];
    const uint encoded = word(args.x, 5696u);
    const bool packedView = (encoded >> 31u) != 0u;
    const uint at = packedView ? encoded << 4u : 0u;
    ByteAddressBuffer cb = ResourceDescriptorHeap[min(packedView ? HEAP_VIEW_SLOT : encoded, NULL_SLOT)];
    const uint4 hdr = cb.Load4(min(at, maxOffset));
    const uint columns = cb.Load(min(at + 16u, maxOffset));
    const float z = float(args.z) * asfloat(0x37800080u);
    // All corners coincide beyond the left clip plane for rejected tiles.
    const float4 hidden = float4(-2.0f, 0.0f, z, 1.0f);
    if (hdr.z == 0u || columns == 0u) return hidden;
    const uint directCount = hdr.z == 3u ? 6u : hdr.z;
#ifdef CMAC_TILE_PAIRED
    // 2026-12-15: these four non-indexed lighting programs have three
    // vertices per tile. Use the original SV_VertexID without applying
    // a CPU offset. A zero selector retains direct draw behavior.
    // The host checks dword 0 is unused by the original VS and restores it.
    const uint selector = ud[0].x;
    const uint n = selector == 0u ? directCount : 3u;
    const uint cornerBase = selector == 2u ? 3u : 0u;
#else
    const uint n = directCount;
    const uint cornerBase = 0u;
#endif
    const uint tile = id / n;
    const uint corner = min(id - tile * n + cornerBase, 5u);
    const uint row = tile / columns;
    const uint col = tile - row * columns;
    const int3 coord = int3(col, row, 0);
    const uint group = args.z / 30u;
    Texture2D<float4> materials = ResourceDescriptorHeap[min(word(args.y, 224u), NULL_SLOT)];
    [branch] if ((asuint(materials.Load(coord).x) & (1u << (args.z % 30u))) == 0u) return hidden;

    // 2026-12-15: a uniform flag decides whether the second mask is needed.
    // Avoid a dependent texture read when this material group cannot be vetoed.
    [branch] if ((cb.Load(min(at + 60u, maxOffset)) & 2u) != 0u) {
        Texture2D<float4> groups = ResourceDescriptorHeap[min(word(args.y, 192u), NULL_SLOT)];
        if ((asuint(groups.Load(coord).x) & (1u << (group & 31u))) == 0u) return hidden;
    }
    [branch] if (args.w != 0u) {
        if (args.w > 2u) return hidden;
        Texture2D<float4> test = ResourceDescriptorHeap[min(word(args.y, 256u), NULL_SLOT)];
        float sampleValue = test.Load(coord).x;
        if (!(args.w == 1u ? sampleValue > 0.0f : sampleValue == 0.0f)) return hidden;
    }
    // Corner bits encode (00,01,10) (10,01,11) with the shared diagonal.
    float2 xy = float2(col, row) + float2((0x2cu >> corner) & 1u, (0x32u >> corner) & 1u);
    float2 stepSize = asfloat(hdr.xy) * float2(2.0f, -2.0f);
    return float4(mad(stepSize, xy, float2(-1.0f, 1.0f)), z, 1.0f);
}
