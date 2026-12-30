//! `CS_GenerateMaterialMasks` (f0c91b4d2578f5bf) decodes the G-buffer's specular
//! color as x^2 * (2 - x^2): `v_fma_f32 v24, -v39, v39, 2.0` times
//! `v_mul_legacy_f32 v7, v39, v39` in the title's code, for each channel.
//! Ray Reconstruction's guide conversion (`cmac-gpu` `rr/convert.rs`)
//! decodes the same texture.
//!
//! From vodka `02b49c4` (skuza-oss/vodka, GPL-3.0-or-later), which adapted
//! fromthemoonx's vodka #4684; ported 2026-12-22. The replacement shader here
//! had the title's decode already: the test keeps it.
//!
//! Here, not in `src/`: a test there would change the key of every kept translation.

use std::path::Path;

#[test]
fn material_masks_square_the_specular_before_the_decode() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    if !dir.is_dir() {
        return; // A tree without the replacement shaders (vodka-rdna uses the release pack).
    }
    let text = std::fs::read_to_string(dir.join("f0c91b4d2578f5bf.compute.hlsl")).unwrap();
    for line in [
        "float3 specSq  = gbSpec.xyz * gbSpec.xyz;",
        "float3 baseAlb = specSq * (2.0f - specSq);",
    ] {
        assert_eq!(text.matches(line).count(), 1, "{line}");
    }
    assert!(!text.contains("(2.0f - gbSpec"), "the decode subtracts the unsquared texel");
}

/// The noise that shares out the reflection rays goes on for 256 frames, in both sources alike
/// (2026-12-30).
#[test]
fn material_masks_noise_does_not_repeat_after_eight_frames() {
    let shaders = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders");
    for dir in ["replace", "promoted"].map(|d| shaders.join(d)).iter().filter(|d| d.is_dir()) {
        let text = std::fs::read_to_string(dir.join("f0c91b4d2578f5bf.compute.hlsl")).unwrap();
        let line = "float ign = eval_ign(pCenter, (float)((frameIdx5504 + 4u) & 255u));";
        assert_eq!(text.matches(line).count(), 1, "{}", dir.display());
        assert!(!text.contains("frameIdx5504 & 7u"), "{}", dir.display());
    }
}
