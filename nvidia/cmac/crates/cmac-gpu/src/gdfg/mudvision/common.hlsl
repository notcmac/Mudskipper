// Mud-Vision slide shader: bindings and constants (interfaces §1.10, L12). Joined before the fragments.
// Root signature limit: 64 DWORDs; 62 root constants + 2 descriptor tables = 64 (see "L00 changes").
#define RS "RootFlags(0), RootConstants(num32BitConstants=62, b0), DescriptorTable(SRV(t0, numDescriptors=19)), DescriptorTable(UAV(u0, numDescriptors=2)), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP)"
// t0 N hudless   t1 N final (with HUD)   t2 N stash (GDFG: motion + class/reactive)   t3 N+1 motion
// t4 N+1 depth   t5 N's own depth        t6 the follow field (FOLLOW, follow.hlsl)  t7-t8 N+1 shadow cascades (M3)
// t9-t10 N shadow cascades (M3)          t11 N+1 albedo  t12 N+1 normal (M3 fill)   t13 reflection layer (M3)
// t14-t15 N+1 and N screen shadow masks (shadow.hlsl; t15 is also NEXT's stash)   t16 N's backward mask (back.hlsl;
// BACK)   t17 N+1 tiles (TILES, slide.hlsl)   t18 the cut verdict (cuts.hlsl; CUTS)
// u0 out (generated[k]; the tiles in the tiles pass, tiles.hlsl; the cut pass: its verdict texel)   u1 spare (the fill counter)
// (t5, N's own phase-82 copy, is bound only in mode 0 with a STEADY part that reads it (GLASS, HALO, GAPS, SURFACE,
// STAY, NEEDLE: steady.rs `OWN_DEPTH`, steady.hlsl) and, in the cut pass's own set, with CUTS_OWN; else it is null and
// N's depth is the stash's third channel. t6-t18 are declared by the fragments that read them.)
// mode: 0 N+1 motion, 1 N motion (slide 1 gap), 2 N motion + camera override (slide 1 camera)
// flags bits: 1 SHADOW 2 SHADOW_MASK 4 REFLECT 8 FILL 16 INPUT_CAM 32 depth inverted 64 HUD-less given
//   (L12) 128 stash given (t2) 256 the stash's depth is log2 of nearness 512 the stash's depth is larger near
//   1024 FOLLOW (t6); the higher bits are the lanes' and STEADY's (steady.hlsl's MV_FLAG_STEADY_*)
// (The matrices first, so the 16-byte packing adds no padding: 248 bytes = 62 constants.)
// Matrices are sent as the rows of M (`[[f32; 4]; 4]`, row r = m[r]); the default column-major packing reads
// them as M's transpose, so `mul(v, M)` with a row vector v is M·v.
// cam_override (mode 2): N's clip position (uv as NDC, N's raw depth, 1) to the clip position it has at a = 1.
// stencil_mask: the stencil classes in its low 8 bits (MV_STENCIL); STEADY2, the second flag word, in its high 24
// (every bit of `flags` is taken and the root signature is full: 62 constants + 2 tables). STEADY2's bits, one word
// for every part, each its own: 8 CUTS, 9 EDGEMOTION, 10 CUTS_OWN (MV_STEADY2_*, steady.rs `flag2`), 11 TWOSIDED's
// ON and 12 its CAM (MV_TWO_*, twosided.rs `bit`), 16 BACK (MV_S2_BACK, back.rs), 17 TILES (MV_S2_TILES, slide.rs).
// Read with `mv_has2`; a class test reads MV_STENCIL, never the whole word.
// pad (L12): the stash's used share of its texture, x in the low 16 bits and y in the high, unorm16.
cbuffer MvConst : register(b0) {
    float4x4 cam_override; float4x4 shadow_n1; float4x4 shadow_n;
    float a; uint mode; uint flags; float ui_tol;
    float2 out_size; float2 render_size;
    float2 motion_scale; float2 input_rot;
    uint stencil_mask; uint pad;
};
#define MV_FLAG_SHADOW 1u
#define MV_FLAG_SHADOW_MASK 2u
#define MV_FLAG_REFLECT 4u
#define MV_FLAG_FILL 8u
#define MV_FLAG_INPUT_CAM 16u
#define MV_FLAG_INVERTED 32u
#define MV_FLAG_HUDLESS 64u
#define MV_FLAG_STASH 128u
#define MV_FLAG_STASH_LOG 256u
#define MV_FLAG_STASH_NEAR 512u
Texture2D<float4> MvN : register(t0);
Texture2D<float4> MvFinal : register(t1);
Texture2D<float4> MvStash : register(t2);
Texture2D<float4> MvNextMotion : register(t3);
Texture2D<float> MvNextDepth : register(t4);
Texture2D<float> MvDepthN : register(t5);
RWTexture2D<float4> MvOut : register(u0);
SamplerState MvLin : register(s0);

bool mv_has(uint bit) { return (flags & bit) != 0u; }
// STEADY2 (steady.rs `flag2`): CUTS (bit 8), EDGEMOTION (bit 9), CUTS_OWN (bit 10, t5 bound for the cut pass); the
// other parts' bits are defined where they are read (see the constants' header above).
#define MV_STENCIL (stencil_mask & 0xFFu)
#define MV_STEADY2_CUTS (1u << 8)
#define MV_STEADY2_EDGEMOTION (1u << 9)
#define MV_STEADY2_CUTS_OWN (1u << 10)
bool mv_has2(uint bit) { return (stencil_mask & bit) != 0u; }

// The stash's used share of its texture (pad).
float2 mv_stash_share() {
    uint u = pad;
    return float2(float(u & 0xFFFFu), float(u >> 16)) / 65535.0;
}

// N's stash at uv (shares of the picture): xy its motion from N-1 to N in shares, z its depth (as stashed),
// w class x 8 + reactive level. Point read of the used part.
float4 mv_stash_at(float2 uv) {
    uint sw, sh;
    MvStash.GetDimensions(sw, sh);
    float2 used = max(mv_stash_share() * float2(sw, sh), 1.0);
    int2 q = clamp(int2(floor(saturate(uv) * used)), int2(0, 0), int2(used) - 1);
    return MvStash.Load(int3(q, 0));
}

// Nearness (larger near, in (0, 1]) of a stash depth and of an N+1 depth.
float mv_near_stash(float z) {
    if (mv_has(MV_FLAG_STASH_LOG)) return exp2(z);
    return mv_has(MV_FLAG_STASH_NEAR) ? z : 1.0 - z;
}
float mv_near_next(float d) { return mv_has(MV_FLAG_INVERTED) ? d : 1.0 - d; }
// The raw depth a stash depth stands for (as the title wrote it).
float mv_raw_stash(float z) {
    float n = mv_near_stash(z);
    return mv_has(MV_FLAG_STASH_NEAR) ? n : 1.0 - n;
}

// The stash's class and reactive level (as GDFG's `class_of`/`level_of`).
uint mv_class_of(float w) { return (uint)floor((w + 0.5) / 8.0); }
float mv_level_of(float w) { return saturate((w - 8.0 * floor((w + 0.5) / 8.0)) / 7.0); }
