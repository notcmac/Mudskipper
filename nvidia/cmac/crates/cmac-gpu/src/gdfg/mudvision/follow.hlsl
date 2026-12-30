// Mud-Vision's shadows follow their caster (`CMAC_AMD_MUDVISION_SHADOW_FOLLOW`, flags bit 1024; gapframe's
// FOLLOW_HLSL makes the field once per real frame, for both slide paths). t6: N's follow field at the stash's
// texture size (its used part the stash's share): xy a moving shadow's own motion over its ground d (shares a
// frame), zw the ground's motion with z plus 32 on the shadow, plus 48 on its soft trailing end, plus 16 beside it (mv_follow_code). The point p of
// N the colour is read at moves to q = p - a d wherever p or q is the shadow, onto the ground only (N's motion at
// p and at q the ground's). Bit set only with N's stash given. Where p moved, slide.hlsl skips the shadow maps'
// change (the colour is already the moved shadow's).
#define MV_FLAG_FOLLOW 1024u
Texture2D<float4> MvFollow : register(t6);

float4 mv_follow_at(float2 uv) {
    uint fw, fh;
    MvFollow.GetDimensions(fw, fh);
    // (The field is the stash texture's size; its used part is the stash's share.)
    int2 q = clamp(int2(floor(saturate(uv) * mv_stash_share() * float2(fw, fh))), int2(0, 0), int2(fw, fh) - 1);
    return MvFollow.Load(int3(q, 0));
}

float mv_follow_code(float z) { return floor((z + 8.0) / 16.0); }

bool mv_follow_same(float2 u, float2 v, float2 size) {
    return length((u - v) * size) <= max(1.0, 0.2 * max(length(u * size), length(v * size)));
}

float2 mv_follow_src(float2 p) {
    if (!mv_has(MV_FLAG_FOLLOW)) return p;
    float4 f = mv_follow_at(p);
    float code = mv_follow_code(f.z);
    // (STEADY's CHASE (bit 17) with STEP (bit 19; steady.hlsl, defined after this fragment), mode 0: d is N-1 to N,
    // the slide steps N to N+1: d scaled by the step ratio (cam_override's first word), as every other motion there.)
    float k = (flags & ((1u << 17) | (1u << 19))) == ((1u << 17) | (1u << 19)) && mode == 0u ? cam_override[0][0] : 1.0;
    float2 q = p - a * k * f.xy;
    if (code < 0.5 || any(q < 0.0) || any(q > 1.0)) return p;
    if (!(code > 1.5 || mv_follow_code(mv_follow_at(q).z) > 1.5)) return p;
    float2 ground = float2(f.z - 16.0 * code, f.w);
    uint sw, sh;
    MvStash.GetDimensions(sw, sh);
    float2 size = max(mv_stash_share() * float2(sw, sh), 1.0);
    bool on_ground = mv_follow_same(mv_stash_at(p).xy, ground, size) && mv_follow_same(mv_stash_at(q).xy, ground, size);
    return on_ground ? q : p;
}
