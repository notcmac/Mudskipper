// LARP More Better's own camera warp (v0.8.1, 82a3657, GPL-3.0-or-later, crates/larp-gpu/src/framewarp.hlsl),
// 2026-12-22. Matrices multiply row vectors on the left. Different here: the interface is not in the picture
// (its planes go over it after the warp), so the passes that told it from the picture are left out.
cbuffer Matrices : register(b0) {
    row_major float4x4 TargetToSource;
    row_major float4x4 SourceToTarget;
    row_major float4x4 TargetToPrevious;
};
cbuffer Options : register(b1) {
    uint2 OutputSize;
    uint2 RenderSize;
    uint Flags;
    float ProjectionA;
    float ProjectionB;
    uint Padding;
};
#define INVERTED 1
#define HISTORY 2

Texture2D<float4> Source : register(t0);
Texture2D<float4> PrevPicture : register(t1);
Texture2D<float> Depth : register(t2);
Texture2D<float4> Background : register(t3);

RWTexture2D<float4> Output : register(u0);
RWTexture2D<uint> Keys : register(u1);
RWTexture2D<uint> SplatSource : register(u2);
RWTexture2D<float4> BackgroundOut : register(u3);
SamplerState LinearClamp : register(s0);

float2 UV(float2 pixel, uint2 size) { return (pixel + 0.5) / float2(size); }
float2 NDC(float2 uv) { return uv * float2(2, -2) + float2(-1, 1); }
float2 FromNDC(float2 ndc) { return ndc * float2(0.5, -0.5) + 0.5; }
bool Inside(float2 uv) { return all(uv >= 0.0) && all(uv <= 1.0); }

float3 Project(float2 uv, float z, row_major float4x4 m) {
    float4 p = mul(float4(NDC(uv), z, 1.0), m);
    return float3(FromNDC(p.xy / max(p.w, 1e-6)), p.z / max(p.w, 1e-6));
}

// ----- The turn around the eye -----

float3 MirrorBokeh(float2 raw) {
    float2 border = saturate(raw);
    float2 excess = abs(raw - border);
    float overshoot = max(excess.x, excess.y);
    float2 reflected = 1.0 - abs(frac(raw * 0.5) * 2.0 - 1.0);
    float2 uv = lerp(border, reflected, smoothstep(0.0, 0.03, overshoot));
    float2 radius = clamp(overshoot * 0.65 * OutputSize.y, 2.0, 64.0) / float2(OutputSize);
    float3 blurred = 0.0;
    [unroll] for (int y = -1; y <= 1; ++y) {
        [unroll] for (int x = -1; x <= 1; ++x) {
            float2 sampleUv = uv + float2(x, y) * radius;
            sampleUv = 1.0 - abs(frac(sampleUv * 0.5) * 2.0 - 1.0);
            float weight = (x == 0 ? 2.0 : 1.0) * (y == 0 ? 2.0 : 1.0) / 16.0;
            blurred += weight * Source.SampleLevel(LinearClamp, sampleUv, 0).rgb;
        }
    }
    return lerp(Source.SampleLevel(LinearClamp, border, 0).rgb, blurred, smoothstep(0.0, 0.03, overshoot));
}

float3 Rotation(float2 uv) {
    float farZ = (Flags & INVERTED) != 0 ? 0.0 : 1.0;
    float2 src = Project(uv, farZ, TargetToSource).xy;
    float3 color = 0.0;
    if (Inside(src)) {
        color = Source.SampleLevel(LinearClamp, src, 0).rgb;
    } else {
        float2 prev = Project(uv, farZ, TargetToPrevious).xy;
        if ((Flags & HISTORY) != 0 && all(abs(NDC(prev)) < 0.996)) {
            color = PrevPicture.SampleLevel(LinearClamp, prev, 0).rgb;
        } else {
            color = MirrorBokeh(src);
        }
    }
    return color;
}

[numthreads(16, 16, 1)]
void CS_Rotate(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= OutputSize)) return;
    Output[id.xy] = float4(Rotation(UV(id.xy, OutputSize)), Source.Load(int3(id.xy, 0)).a);
}

// ----- The step sideways, by depth -----

float DepthAt(float2 uv) {
    return Depth.Load(int3(min(uint2(saturate(uv) * RenderSize), RenderSize - 1), 0));
}

float LinearDepth(float z) { return abs(ProjectionB) / max(abs(z - ProjectionA), 1e-7); }
bool Weapon(float z) { return LinearDepth(z) < 0.75; }
float NearOrder(float z) { return (Flags & INVERTED) != 0 ? z : 1.0 - z; }
float FromNearOrder(float z) { return NearOrder(z); }
uint SplatKey(float z) {
    // Canonicalize signed zero before comparing float bits as unsigned keys.
    return (asuint(NearOrder(saturate(z))) & 0x7fffffff) + 1;
}

// Keeps, at half size, the picture of what lies behind nearer things (its distance in the fourth channel).
[numthreads(16, 16, 1)]
void CS_KeepBackground(uint3 id : SV_DispatchThreadID) {
    uint2 p = id.xy;
    uint2 halfSize = (RenderSize + 1) / 2;
    if (any(p >= halfSize)) return;
    float2 uv = UV(p, halfSize);
    float z = DepthAt(uv);
    float meters = LinearDepth(z);
    float4 value = Weapon(z) ? 0.0 : float4(Source.SampleLevel(LinearClamp, uv, 0).rgb, min(meters, 65504.0));
    if ((Flags & HISTORY) != 0) {
        float3 prev = Project(uv, z, TargetToPrevious);
        if (Inside(prev.xy)) {
            float4 older = Background.Load(int3(min(uint2(prev.xy * halfSize), halfSize - 1), 0));
            // Carry a background seen behind nearer geometry. Ignore changing
            // foreground content and reserve zero depth for invalid history.
            if (older.a >= 0.75 && (value.a == 0.0 || older.a > meters * 1.05)) {
                value = older;
            }
        }
    }
    BackgroundOut[p] = value;
}

[numthreads(16, 16, 1)]
void CS_Clear(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= RenderSize)) return;
    Keys[id.xy] = 0;
    SplatSource[id.xy] = 0;
}

void Splat(uint2 src, bool writeSource) {
    if (any(src >= RenderSize)) return;
    float z = Depth.Load(int3(src, 0));
    if (Weapon(z)) return;
    float3 dst = Project(UV(src, RenderSize), z, SourceToTarget);
    if (!Inside(dst.xy)) return;
    int2 base = int2(floor(dst.xy * RenderSize - 0.5));
    uint key = SplatKey(dst.z);
    [unroll] for (int y = 0; y < 2; ++y) {
        [unroll] for (int x = 0; x < 2; ++x) {
            int2 p = base + int2(x, y);
            if (all(p >= 0) && all(p < int2(RenderSize))) {
                if (!writeSource) {
                    InterlockedMax(Keys[p], key);
                } else if (Keys[p] == key) {
                    // Deterministic ownership when several sources tie.
                    InterlockedMax(SplatSource[p], src.y * RenderSize.x + src.x + 1);
                }
            }
        }
    }
}

[numthreads(16, 16, 1)]
void CS_ForwardSplat(uint3 id : SV_DispatchThreadID) { Splat(id.xy, false); }

[numthreads(16, 16, 1)]
void CS_SelectSplatSource(uint3 id : SV_DispatchThreadID) { Splat(id.xy, true); }

uint2 SplatPixel(uint matchId) {
    uint index = matchId - 1;
    return uint2(index % RenderSize.x, index / RenderSize.x);
}

float3 SplatColor(uint matchId) {
    return Source.SampleLevel(LinearClamp, UV(SplatPixel(matchId), RenderSize), 0).rgb;
}

bool SubpixelSplat(float2 delta) { return dot(delta, delta) < 0.25; }

float3 ResolveSplat(uint matchId, uint2 outputPixel) {
    uint2 src = SplatPixel(matchId);
    float2 srcUV = UV(src, RenderSize);
    float z = Depth.Load(int3(src, 0));
    float2 dstUV = Project(srcUV, z, SourceToTarget).xy;
    float2 shift = dstUV - srcUV;
    float2 delta = shift * OutputSize;
    float3 color = Source.Load(int3(outputPixel, 0)).rgb;
    if (!SubpixelSplat(delta)) {
        color = Source.SampleLevel(LinearClamp, UV(outputPixel, OutputSize) - shift, 0).rgb;
    }
    return color;
}

float3 HoleColor(int2 p, float2 uv) {
    const int2 dirs[8] = {int2(1,0), int2(-1,0), int2(0,1), int2(0,-1), int2(1,1), int2(-1,1), int2(1,-1), int2(-1,-1)};
    uint nearest[8];
    float depth[8];
    float distance[8];
    float bg = 2.0;
    [unroll] for (int i = 0; i < 8; ++i) {
        nearest[i] = 0;
        depth[i] = 0.0;
        distance[i] = 0.0;
        int step = 1;
        [loop] for (int j = 0; j < 11; ++j) {
            int2 q = p + dirs[i] * step;
            if (any(q < 0) || any(q >= int2(RenderSize))) break;
            uint index = SplatSource[q];
            if (index != 0) {
                nearest[i] = index;
                depth[i] = asfloat(Keys[q] - 1);
                distance[i] = float(step);
                bg = min(bg, depth[i]);
                break;
            }
            step += max(1, step >> 1);
        }
    }
    float4 cached = 0.0;
    if (bg <= 1.0 && (Flags & HISTORY) != 0) {
        float z = FromNearOrder(bg);
        float3 prev = Project(uv, z, TargetToPrevious);
        if (Inside(prev.xy)) {
            uint2 halfSize = (RenderSize + 1) / 2;
            cached = Background.Load(int3(min(uint2(prev.xy * halfSize), halfSize - 1), 0));
            if (cached.a < max(0.75, 0.90 * LinearDepth(prev.z))) cached.a = 0.0;
        }
    }
    float3 color = Source.Load(int3(min(uint2(uv * OutputSize), OutputSize - 1), 0)).rgb;
    if (cached.a > 0.0) {
        color = cached.rgb;
    } else if (bg <= 1.0) {
        float4 sum = 0.0;
        [unroll] for (int k = 0; k < 8; ++k) {
            if (nearest[k] != 0 && abs(depth[k] - bg) < 0.05) {
                float weight = exp(-120.0 * abs(depth[k] - bg)) / (distance[k] + 1.0);
                sum += float4(SplatColor(nearest[k]) * weight, weight);
            }
        }
        if (sum.w > 0.0) color = sum.rgb / sum.w;
    }
    return color;
}

[numthreads(16, 16, 1)]
void CS_ResolveInpaint(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= OutputSize)) return;
    float2 uv = UV(id.xy, OutputSize);
    float4 still = Source.Load(int3(id.xy, 0));
    float3 color = still.rgb;
    if (!Weapon(DepthAt(uv))) {
        int2 p = min(int2(uv * RenderSize), int2(RenderSize) - 1);
        uint index = SplatSource[p];
        if (index != 0) {
            color = ResolveSplat(index, id.xy);
        } else {
            color = HoleColor(p, uv);
        }
    }
    Output[id.xy] = float4(color, still.a);
}