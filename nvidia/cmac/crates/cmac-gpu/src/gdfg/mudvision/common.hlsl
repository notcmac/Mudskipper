// Mud-Vision slide shader: bindings and constants (interfaces §1.10, L12). Joined before the fragments.
// Root signature limit: 64 DWORDs; 62 root constants + 2 descriptor tables = 64 (see "L00 changes").
#define RS "RootFlags(0), RootConstants(num32BitConstants=62, b0), DescriptorTable(SRV(t0, numDescriptors=16)), DescriptorTable(UAV(u0, numDescriptors=2)), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP)"
// t0 N hudless   t1 N final (with HUD)   t2 N stash (GDFG: motion + class/reactive)   t3 N+1 motion
// t4 N+1 depth   t5 N depth (stash)      t6 UI plane (none in cmac)                t7-t8 N+1 shadow cascades (M3)
// t9-t10 N shadow cascades (M3)          t11 N+1 albedo  t12 N+1 normal (M3 fill)   t13 reflection layer (M3)
// t14-t15 spare                          u0 out (generated[k])   u1 spare
// mode: 0 N+1 motion, 1 N motion (slide 1 gap), 2 N motion + camera override (slide 1 camera)
// flags bits: 1 SHADOW 2 SHADOW_MASK 4 REFLECT 8 FILL 16 INPUT_CAM 32 depth inverted 64 HUD-less given
// (The matrices first, so the 16-byte packing adds no padding: 248 bytes = 62 constants.)
cbuffer MvConst : register(b0) {
    float4x4 cam_override; float4x4 shadow_n1; float4x4 shadow_n;
    float a; uint mode; uint flags; float ui_tol;
    float2 out_size; float2 render_size;
    float2 motion_scale; float2 input_rot;
    uint stencil_mask; float pad;
};
Texture2D<float4> MvN : register(t0);
Texture2D<float4> MvFinal : register(t1);
Texture2D<float4> MvStash : register(t2);
Texture2D<float4> MvNextMotion : register(t3);
Texture2D<float> MvNextDepth : register(t4);
Texture2D<float> MvDepthN : register(t5);
RWTexture2D<float4> MvOut : register(u0);
SamplerState MvLin : register(s0);
