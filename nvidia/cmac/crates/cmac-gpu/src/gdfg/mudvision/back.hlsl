// Mud-Vision's backward picture checks (`CMAC_AMD_MUDVISION_BACK`, back.rs; AMD only): GDFG's picture checks
// compare the two real frames' pictures along the motion, and the second picture is N+1's, which Mud-Vision never
// has. Run backward, N-1 against N, they say whether N's own motion explains N's own colour, which is what fails on
// panels drawn into the HUD-less picture, the shadow a followed car carries along, a mover's soft edge left with the
// road's motion and shadow edges.
// - keep (MV_BACK_KEEP 1; GDFG's `keep`, gdfg.hlsl:1246-1252, which does not run under Mud-Vision): N's HUD-less
//   picture at each stash texel (bilinear at the texel's centre over the used part, as `follow_lum` reads it), kept
//   for N+1's checks. One RGBA16F picture at the stash texture's size (the render size).
// - mask (MV_BACK_KEEP 0): per stash texel t of N (centre pc, motion v from N-1 to N, so it was at pb = pc - v in
//   N-1), out one byte (R8_UINT) the slides read:
//   1 STATIC (gdfg.hlsl:948-976, backward): where N-1 and N agree at the very point much better than along the
//     motion, over a cross of five points a texel apart (the worst of the five; against the brightness): em above
//     MV_BACK_STATIC_ABOVE (GDFG's STATIC_ABOVE) and es under half em; at the render size the mean of the five unlike
//     along the motion too (ea: a flat mover's inside by its edge, where N-1 between texels blends the edge into
//     one of the five, is no screen-fixed point). What stays put on the screen while its motion says it moves: the
//     minimap and the panels drawn before the HUD-less picture, the shadow a followed car carries, its own body.
//     Uniform ground agrees both ways and keeps its motion.
//   2 UNLIKE (gdfg.hlsl:298-314, backward): N-1 at pb and N at pc unlike over the cross (the mean, past GDFG's
//     UNLIKE 0.35): N's motion does not explain N's colour there (a light, a reveal, a shadow edge, a soft edge).
//   4 GHOST (gdfg.hlsl:517-586's candidate swap, backward): UNLIKE, and the motion of a stash texel MV_BACK_REACH
//     away (8 directions) that is not t's own (GDFG's `same_motion`) explains it (unlike within 0.35): t's colour
//     moved with another surface than its motion says (a mover's soft edge, wider than the stash's dilation, left
//     with the road's motion: the slides' car ghosts; hair over the road). Mode 0 reveals a landing on it.
//   8 / 16 SHADE (fgshadow v4's change detector, `git show a61c24a2:crates/mudskipper-gpu/src/fgshadow.rs`, on the
//     light: the title's sun shadow mask has no source in cmac): N's light at pc darker (8) or lighter (16) than
//     every one of N-1's 3 x 3 around pb by more than MV_BACK_SHADE (jitter-proof: a sub-texel shift of an edge
//     stays within the range). The follow field's votes (`gapframe.rs` follow_field) count only with it.
//   Nothing (0) where N-1's picture is not kept (had 0), pb is off the picture, or v is not finite.
// Constants: used (the stash's used part, texels), tsize (the stash texture's size), had (1: T2 holds N-1 at the same
// used part). T0 N's stash, T1 N's HUD-less picture, T2 N-1's kept picture; u0 the mask (or the kept picture).
#define RS "RootConstants(num32BitConstants=8, b0), DescriptorTable(SRV(t0, numDescriptors=3)), DescriptorTable(UAV(u0, numDescriptors=1)), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP, addressW=TEXTURE_ADDRESS_CLAMP)"
cbuffer Back : register(b0) { float2 used; float2 tsize; float had; float unused0; float unused1; float unused2; };
Texture2D<float4> T0 : register(t0);
Texture2D<float4> T1 : register(t1);
Texture2D<float4> T2 : register(t2);
#if MV_BACK_KEEP
RWTexture2D<float4> O : register(u0);
#else
RWTexture2D<uint> O : register(u0);
#endif
SamplerState lin : register(s0);

#define MV_BACK_STATIC_ABOVE 0.12
#define MV_BACK_UNLIKE 0.35
#define MV_BACK_REACH 2
#define MV_BACK_SHADE 0.08
#define MV_BACK_STATIC 1u
#define MV_BACK_UNLIKE_BIT 2u
#define MV_BACK_GHOST 4u
#define MV_BACK_DARKER 8u
#define MV_BACK_LIGHTER 16u

float mv_back_maxc(float3 v) { return max(v.r, max(v.g, v.b)); }
float mv_back_lum(float3 c) { return dot(max(c, 0.0), float3(0.2126, 0.7152, 0.0722)); }
// N's picture at q (texels of the used part, centres at + 0.5), and N-1's kept one (bilinear between its texels).
float3 mv_back_n(float2 q) { return max(T1.SampleLevel(lin, q / used, 0).rgb, 0.0); }
float3 mv_back_k(float2 q) { return max(T2.SampleLevel(lin, clamp(q, 0.5, used - 0.5) / tsize, 0).rgb, 0.0); }
float mv_back_diff(float3 a, float3 b) { return mv_back_maxc(abs(a - b)) / (mv_back_maxc(0.5 * (a + b)) + 0.05); }
// GDFG's `unlike`, backward: N-1 at pb and N at pc over the cross of five points a texel apart (the mean).
float mv_back_unlike(float2 pc, float2 pb) {
    float2 o[5] = { float2(0.0, 0.0), float2(1.0, 0.0), float2(-1.0, 0.0), float2(0.0, 1.0), float2(0.0, -1.0) };
    float e = 0.0;
    [unroll] for (int k = 0; k < 5; k++) e += mv_back_diff(mv_back_k(pb + o[k]), mv_back_n(pc + o[k]));
    return e * 0.2;
}
// GDFG's `same_motion` (texels): within 2 and 30 % of the faster.
bool mv_back_same(float2 a, float2 b) { return length(a - b) <= 2.0 + 0.3 * max(length(a), length(b)); }
bool mv_back_inside(float2 q) { return all(q >= 0.0) && all(q <= used); }

#if MV_BACK_KEEP
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void keep(uint3 di : SV_DispatchThreadID) {
    if (any(float2(di.xy) >= used)) return;
    O[di.xy] = float4(mv_back_n(float2(di.xy) + 0.5), 1.0);
}
#else
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void mask(uint3 di : SV_DispatchThreadID) {
    if (any(float2(di.xy) >= used)) return;
    int2 t = int2(di.xy);
    int2 m = int2(used) - 1;
    float4 st = T0.Load(int3(t, 0));
    float2 v = st.xy * used;
    float2 pc = float2(t) + 0.5;
    float2 pb = pc - v;
    if (!(had > 0.5) || any(isnan(v)) || any(isinf(v)) || !mv_back_inside(pb)) { O[t] = 0u; return; }
    float2 o[5] = { float2(0.0, 0.0), float2(1.0, 0.0), float2(-1.0, 0.0), float2(0.0, 1.0), float2(0.0, -1.0) };
    float es = 0.0, em = 0.0, ea = 0.0;
    [unroll] for (int k = 0; k < 5; k++) {
        float3 cs = mv_back_n(pc + o[k]);
        es = max(es, mv_back_diff(cs, mv_back_k(pc + o[k])));
        float m = mv_back_diff(cs, mv_back_k(pb + o[k]));
        em = max(em, m);
        ea += 0.2 * m;
    }
    uint bits = 0u;
    if (em > MV_BACK_STATIC_ABOVE && es < min(0.5 * em, MV_BACK_STATIC_ABOVE) && ea > MV_BACK_STATIC_ABOVE) {
        bits |= MV_BACK_STATIC;
    } else if (mv_back_unlike(pc, pb) > MV_BACK_UNLIKE) {
        bits |= MV_BACK_UNLIKE_BIT;
        int2 ring[8] = { int2(-1, -1), int2(0, -1), int2(1, -1), int2(-1, 0), int2(1, 0), int2(-1, 1), int2(0, 1), int2(1, 1) };
        bool ghost = false;
        [unroll] for (int j = 0; j < 8; j++) {
            float2 v2 = T0.Load(int3(clamp(t + ring[j] * MV_BACK_REACH, int2(0, 0), m), 0)).xy * used;
            float2 p2 = pc - v2;
            if (!ghost && !any(isnan(v2)) && !mv_back_same(v, v2) && mv_back_inside(p2) && mv_back_unlike(pc, p2) <= MV_BACK_UNLIKE) ghost = true;
        }
        if (ghost) bits |= MV_BACK_GHOST;
    }
    float l = mv_back_lum(mv_back_n(pc));
    float lo = 3.4e38, hi = 0.0;
    int2 b = clamp(int2(floor(pb)), int2(0, 0), m);
    [unroll] for (int y = -1; y <= 1; y++)
        [unroll] for (int x = -1; x <= 1; x++) {
            float lk = mv_back_lum(T2.Load(int3(clamp(b + int2(x, y), int2(0, 0), m), 0)).rgb);
            lo = min(lo, lk);
            hi = max(hi, lk);
        }
    if (l < lo * (1.0 - MV_BACK_SHADE) - 1e-4) bits |= MV_BACK_DARKER;
    else if (l > hi * (1.0 + MV_BACK_SHADE) + 1e-4) bits |= MV_BACK_LIGHTER;
    O[t] = bits;
}
#endif
