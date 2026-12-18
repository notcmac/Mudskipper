// 2026-12-16: cache descriptor handles and shifts per shadow candidate.
// Vector loads and shift reuse adapted from skuza-oss/vodka v0.7.5
// shaders/replace/trace_shadow_rays.hlsli, GPL-3.0-or-later, via
// recompdev/tequila 94e3ef88 and larpcity/larp #3765. CMAC keeps both
// heap layouts, the original clamp at each independent address and the
// exact ordered alpha tests. The caller still owns traversal and hit data.

uint shadow9_slot(uint packed)
{
    return min(min(packed & 0x07ffffffu, TITLE_LIMIT), NULL_SLOT);
}

uint shadow9_shift(uint slot)
{
    return view_shifts.Load(min(slot, 2097151u) * 4u);
}

uint shadow9_address(uint shift, uint offset)
{
    uint aligned = min(offset, 2147483584u) & ~3u;
    uint at = aligned + shift;
    return at < shift ? aligned : at;
}

// 2026-12-16: +12 and +16 are independently clamped in the translation.
// Group them only when their final addresses really are consecutive, even
// for a wrapped record number. All other grouped loads in this file already
// start at one clamped word and read the following words in the original.
uint2 shadow9_record_slots(ByteAddressBuffer records, uint shift, uint base)
{
    uint first = shadow9_address(shift, base + 12u);
    uint next = shadow9_address(shift, base + 16u);
    [branch] if (next == first + 4u)
        return records.Load2(first);
    return uint2(records.Load(first), records.Load(next));
}

// The triangle reads three halfwords. The original drops bit 31 before
// clamping each aligned address, then chooses a half using the original bit 1.
uint shadow9_vertex(ByteAddressBuffer indices, uint shift, uint offset)
{
    uint pair = indices.Load(shadow9_address(shift, offset & 0x7ffffffcu));
    return (pair >> ((offset & 2u) * 8u)) & 65535u;
}

uint3 shadow9_vertices(uint slot, uint primitive)
{
    ByteAddressBuffer indices = ResourceDescriptorHeap[NonUniformResourceIndex(slot)];
    uint shift = shadow9_shift(slot);
    uint2 header = indices.Load2(shift);
    uint at = ((header.x << 4u) & 2097136u) | 12u;
    uint tri = indices.Load(shadow9_address(shift, at + (primitive << 2u)));
    uint2 span = indices.Load2(shadow9_address(shift, 12u + (32752u & (tri >> 17u))));
    uint first = (at + (header.y << 2u)) + ((((span.x << 2u) & 65536u) | (span.y & 65535u)) << 1u);
    return uint3(shadow9_vertex(indices, shift, first + (254u & (tri << 1u))),
                 shadow9_vertex(indices, shift, first + (254u & (tri >> 6u))),
                 shadow9_vertex(indices, shift, first + (254u & (tri >> 13u))));
}

uint shadow9_stream_offset(uint layout, uint vertex)
{
    return (60u & (layout >> 3u)) * vertex + (33554428u & (layout >> 7u));
}

float2 shadow9_uv(ByteAddressBuffer stream, uint shift, uint layout, uint vertex, float scale)
{
    uint at = shadow9_address(shift, shadow9_stream_offset(layout, vertex));
    if ((layout & 15u) == 2u)
        return asfloat(stream.Load2(at));
    uint packed = stream.Load(at);
    precise float2 normalized = float2(int(packed << 16u) >> 16, int(packed) >> 16) / 32767.0f;
    precise float2 uv = scale * max(normalized, -1.0f);
    return uv;
}

// Keep the original three products and two sums in order. Even a small
// change in interpolation can cross an alpha threshold on foliage.
float2 shadow9_interpolate(ByteAddressBuffer stream, uint shift, uint layout, uint3 vertices,
                           float scale, ShadowRaysCandidate c)
{
    float2 a = shadow9_uv(stream, shift, layout, vertices.x, scale);
    float2 b = shadow9_uv(stream, shift, layout, vertices.y, scale);
    float2 d = shadow9_uv(stream, shift, layout, vertices.z, scale);
    precise float first = (1.0f - c.i) - c.j;
    precise float2 uv = c.j * d + (first * a + c.i * b);
    return uv;
}

// Preserve the translated texture-size packing and zero handling. The
// second texture uses the first texture's LOD even if their sizes differ.
float shadow9_lod(Texture2D<float4> tex, ShadowRaysPass p, float t)
{
    precise float3 squares = p.zero_term * p.zero_term;
    precise float zero = sqrt(squares.z + (squares.x + squares.y)) * 0.0f + 0.0f;
    precise float distanceTerm = (0.0f + p.lod_scale) * t + zero;
    uint levels;
    uint2 dim = spvTextureSize(tex, 0u, levels);
    uint packed = (((dim.x - 1u) >> 2u) & 16383u) | ((dim.y - 1u) << 14u);
    uint width = (((dim.x - 1u) & 3u) | (packed << 2u)) & 65535u;
    uint height = (packed >> 14u) & 65535u;
    uint shift = ((2415923116u | ((levels - 1u) << 16u)) >> 12u) & 15u;
    float w = float(int((width + 1u) >> shift));
    float h = float(int((height + 1u) >> shift));
    uint either = asuint(w) | asuint(h);
    precise float biased = 7.0f + log2(distanceTerm + distanceTerm);
    float fromDistance = ((asuint(biased) & 2147483647u) == 0u) ? 0.0f : max(0.0f, biased);
    precise float level = -1.0f + log2(((either & 2147483647u) == 0u) ? asfloat(either) : min(w, h));
    precise float cap = -5.0f + level;
    float fromSize = ((asuint(cap) & 2147483647u) == 0u) ? 0.0f : max(0.0f, cap);
    uint both = asuint(fromDistance) | asuint(fromSize);
    return ((both & 2147483647u) == 0u) ? asfloat(both) : min(fromDistance, fromSize);
}

uint shadow_rays_body_at(ShadowRaysCandidate c, ShadowRaysPass p, SamplerState s0, uint kind, float bound)
{
    uint instance = c.instance_id & 16777215u;
    uint owner = ((instance >> 7u) << 4u) | ((c.contribution >> 20u) & 15u);
    bool matched = (p.key53 & 2147483647u) == owner || p.key52 == (((instance & 127u) << 21u) | owner);
    if (matched && ((p.key53 >> 31u) != 0u || (kind == 254u && bound < c.t)))
        return 0u;

    ByteAddressBuffer records = heap_srv_raw(p.records);
    uint rs = shadow9_shift(p.records);
    uint base = (c.geometry + (c.contribution & 16383u)) * 116u;
    uint flags = records.Load(shadow9_address(rs, base));
    if ((flags & 245760u) != 0u)
        return 0u;
    float cutoff = asfloat(records.Load(shadow9_address(rs, base + 84u)));
    if (!(0.0f < cutoff))
        return 0xffffffffu;

    uint2 slots = shadow9_record_slots(records, rs, base);
    uint3 vertices = shadow9_vertices(shadow9_slot(slots.x), c.primitive);
    if ((records.Load(shadow9_address(rs, base + 4u)) & 64u) != 0u)
        vertices = vertices.zyx;
    uint streamSlot = shadow9_slot(slots.y);
    ByteAddressBuffer stream = ResourceDescriptorHeap[NonUniformResourceIndex(streamSlot)];
    uint ss = shadow9_shift(streamSlot);
    uint layout = stream.Load(shadow9_address(ss, 12u));
    float scale = 0.0f;
    if ((layout & 15u) != 2u)
        scale = asfloat(stream.Load(shadow9_address(ss, 124u)));
    float2 uv = shadow9_interpolate(stream, ss, layout, vertices, scale, c);
    float4 transform = asfloat(records.Load4(shadow9_address(rs, base + 68u)));
    precise float2 sampleUv = transform.xy * uv + transform.zw;
    uint texSlot = shadow9_slot(records.Load(shadow9_address(rs, base + 52u)));
    Texture2D<float4> tex = ResourceDescriptorHeap[NonUniformResourceIndex(texSlot)];
    float lod = shadow9_lod(tex, p, c.t);
    if (!(tex.SampleLevel(s0, sampleUv, lod).w >= cutoff))
        return 0u;
    if ((flags & (1u << 18u)) == 0u)
        return 0xffffffffu;

    // 2026-12-16: only a passed primary test with bit 18 set can read
    // the palette and second UVs. Reuse the scale only for packed UVs.
    uint material = stream.Load(shadow9_address(ss, 4u));
    uint layout2 = stream.Load(shadow9_address(ss, 16u));
    uint entry = stream.Load(shadow9_address(ss, shadow9_stream_offset(material, vertices.x)));
    precise float weight = 0.0039215688593685626983642578125f * float((entry >> 8u) & 255u);
    precise float layer = 63.0f * weight;
    uint paletteBase = records.Load(shadow9_address(rs, base + 56u)) + (uint(layer) << 4u);
    ByteAddressBuffer palette = heap_srv_raw(p.palette);
    uint ps = shadow9_shift(p.palette);
    float3 rowY = asfloat(palette.Load3(shadow9_address(ps, 656u + paletteBase)));
    float3 rowX = asfloat(palette.Load3(shadow9_address(ps, 528u + paletteBase)));
    if ((layout2 & 15u) != 2u && (layout & 15u) == 2u)
        scale = asfloat(stream.Load(shadow9_address(ss, 124u)));
    float2 uv2 = shadow9_interpolate(stream, ss, layout2, vertices, scale, c);
    precise float2 secondUv = float2(rowX.z + (rowX.y * uv2.y + rowX.x * uv2.x),
                                     rowY.z + (rowY.y * uv2.y + rowY.x * uv2.x));
    uint secondSlot = shadow9_slot(palette.Load(shadow9_address(ps, 1936u + paletteBase)));
    Texture2D<float4> second = ResourceDescriptorHeap[NonUniformResourceIndex(secondSlot)];
    return 0.125f <= second.SampleLevel(s0, secondUv, lod).w ? 0xffffffffu : 0u;
}
