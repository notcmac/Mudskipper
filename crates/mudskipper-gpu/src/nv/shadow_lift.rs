//! NVIDIA only: Darner's shadow lift (`MUD_NV_SHADOW_LIFT=<0..0.3>`), a
//! display-space lift of the scene's dark pixels before the interface is put
//! over it.
//!
//! Ported on 2026-12-05 from the Darner tree (`nvidia_support_and_lighting`,
//! `crates/darner-gpu/src/compose.rs`: `shadow_lift` and the lines of its `ps`
//! that use it; GPL-3.0-or-later). Part of the lighting the user chose: their
//! Darner runs had `DARNER_SHADOW_LIFT=0.03` (the menu's "10%"). Darner's own
//! words: bright and saturated highlights are kept, and the interface is put
//! over the scene only afterwards, so opaque phone and interface pixels keep
//! their own colour.
//!
//! As in Darner it acts where the two presented planes are composed
//! (`crate::compose`); the composer then uses [`SOURCE`], this tree's
//! composer with the lift, instead of its own. Unset, 0, or on a card that is
//! not NVIDIA: the composer is this tree's, unchanged. Read once.

/// The lift, when there is one: an NVIDIA card and `MUD_NV_SHADOW_LIFT`
/// above 0 (at most 0.3, as Darner takes it).
pub(crate) fn lift() -> Option<f32> {
    static LIFT: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *LIFT.get_or_init(|| {
        if !super::nvidia() {
            return None;
        }
        let lift = std::env::var("MUD_NV_SHADOW_LIFT")
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(0.0)
            .clamp(0.0, 0.3);
        (lift > 0.0).then(|| {
            tracing::info!(lift, "Darner's shadow lift in the composer (MUD_NV_SHADOW_LIFT; NVIDIA path)");
            lift
        })
    })
}

/// The composer's root parameter of the lift (the planes' table stays at 0).
pub(crate) const ROOT_PARAMETER: u32 = 1;

/// This tree's composer (`crate::compose`) with Darner's lift: the same
/// planes' table and sampler, the lift a root constant after them.
pub(crate) const SOURCE: &str = r#"
#define RS "DescriptorTable(SRV(t0, numDescriptors=2), visibility=SHADER_VISIBILITY_PIXEL), RootConstants(num32BitConstants=1, b0, visibility=SHADER_VISIBILITY_PIXEL), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP)"
Texture2D<float4> scene : register(t0);
Texture2D<float4> over : register(t1);
SamplerState smooth_ : register(s0);
cbuffer Lift : register(b0) { float shadow_lift; };
struct V { float4 at : SV_Position; float2 uv : TEXCOORD0; };
[RootSignature(RS)]
V vs(uint id : SV_VertexID) {
    V v;
    v.uv = float2((id << 1) & 2, id & 2);
    v.at = float4(v.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return v;
}
[RootSignature(RS)]
float4 ps(V v) : SV_Target {
    float4 s = scene.SampleLevel(smooth_, v.uv, 0);
    // Darner's lift: preserve bright and saturated highlights. The overlay
    // is blended only afterwards, so opaque phone/interface pixels retain
    // their own colour.
    float dark = saturate(1.0 - 2.0 * max(s.r, max(s.g, s.b)));
    s.rgb += shadow_lift * dark * dark;
    float4 o = over.SampleLevel(smooth_, v.uv, 0);
    return float4(saturate(o.rgb + s.rgb * (1 - saturate(o.a))), 1);
}
"#;
