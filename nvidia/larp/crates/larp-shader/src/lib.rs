//! Xbox Series shaders to host shaders.
//!
//! An Xbox Series shader is a standard DXBC container ([`dxbc`]). Its `DXIL`
//! part ([`dxil`]) may carry Xbox additions around the LLVM bitcode: an
//! `XDAT` table before it indexing blobs after it, among them `xbop`
//! (compiler options) and the zlib-compressed GFX10 code. The bitcode may use
//! console-only intrinsics, so the GFX10 code is translated in general.

pub mod bvh;
pub mod dxbc;
pub mod dxil;
pub mod emit;
pub mod gfx10;
pub mod io;
pub mod ir;
pub mod native;
pub mod resource;
pub mod spill;
pub mod structure;

pub use dxbc::{Container, FourCC, Part};
pub use dxil::{DxilProgram, ShaderKind, XboxExtras};
pub use native::{
    HwStage, NativeProgram, ResourceType, RootParam, RootType, UsedResource, native_programs,
};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ShaderError {
    #[error("not a DXBC container")]
    NotDxbc,
    #[error("malformed shader: {0}")]
    Malformed(&'static str),
    #[error("GFX10 code at {offset:#x}: {reason}")]
    Isa { offset: usize, reason: &'static str },
    /// Valid code the translator cannot handle yet: an opcode name or a construct.
    #[error("GFX10 code at {offset:#x}: {what} is not supported")]
    Unsupported { offset: usize, what: &'static str },
}

/// Subsystem sources included per-program via [`emit::rules_for`] rather than
/// hashing them into every shader's global key (`emit/rayquery.rs` and
/// `emit/sites/plan.rs` for inline ray-query sites, `emit/alike.rs` for
/// `by_hash::ALIKE`, `emit/own_bits.rs` for wave64 CS > 32 threads on wave32
/// hosts, `emit/bitcode/pairs.rs` for `Rule::LanePairs`, `emit/intersect.rs`
/// for BVH ray-intersection opcodes, `emit/lower/perm.rs` for `v_perm_b32` /
/// `v_movrel*`, and `emit/counted.rs` for shaders with backward branches).
/// Since 2026-12-11 `emit/alike.rs` also keys every compute program with a
/// `v_readfirstlane_b32`, which `emit::UNIFORM_FIRST` (vodka's "S5",
/// skuza-oss/vodka, GPL-3.0-or-later, 15818ed) lowers by it
/// (`by_hash::uniform_first_gate`).
pub(crate) const SCOPED_ALIKE: &str = include_str!("emit/alike.rs");
pub(crate) const SCOPED_OWN_BITS: &str = include_str!("emit/own_bits.rs");
pub(crate) const SCOPED_RAYQUERY: &str = include_str!("emit/rayquery.rs");
pub(crate) const SCOPED_SITES_PLAN: &str = include_str!("emit/sites/plan.rs");
pub(crate) const SCOPED_PAIRS: &str = include_str!("emit/bitcode/pairs.rs");
pub(crate) const SCOPED_INTERSECT: &str = include_str!("emit/intersect.rs");
pub(crate) const SCOPED_PERM: &str = include_str!("emit/lower/perm.rs");
pub(crate) const SCOPED_COUNTED: &str = include_str!("emit/counted.rs");

/// The translator's core sources, by which translations kept on disk tell
/// whether this translator made them (`larp-gpu` `shader_cache`): a
/// rebuild that changed no file here keeps them (the fork larp-amd,
/// 4436f8f1).
///
/// Excluded here (all verified in `tests/sources.rs`):
/// - Data files of rules by hash (`emit/by_hash/*.rs`, `emit/sites/table.rs`):
///   keyed per program via [`emit::rules_for`].
/// - Scoped subsystem implementations ([`scoped_sources`]): keyed per matching
///   program inside [`emit::rules_for`].
/// - Auxiliary/test/non-translator sources ([`aux_sources`]): never executed
///   by [`emit::translate`] or [`emit::translate_quad_masked`].
pub fn sources() -> &'static [&'static str] {
    &[
        include_str!("bvh.rs"),
        include_str!("dxbc.rs"),
        include_str!("dxil.rs"),
        include_str!("emit/bitcode.rs"),
        include_str!("emit/bitcode/opt.rs"),
        // Our `LARP_LEGACY_MUL=data` clean-up, part of every translation's
        // key (put back on 2026-12-09: larp's new list in the merge left it
        // out, as larp has no such file).
        include_str!("emit/bitcode/opt/legacy.rs"),
        include_str!("emit/by_hash.rs"),
        include_str!("emit/container.rs"),
        // From vodka (skuza-oss/vodka, GPL-3.0-or-later) b766927, after GIMZZY: the short
        // 16-bit float narrowing's switch, tallies and model (2026-12-10).
        include_str!("emit/f16native.rs"),
        include_str!("emit/halves.rs"),
        include_str!("emit/lower.rs"),
        include_str!("emit/made.rs"),
        include_str!("emit/mod.rs"),
        // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 16cf2f1: the screen-effect strips run
        // in every translation, so they key every kept one (2026-12-10).
        include_str!("emit/postfx.rs"),
        include_str!("emit/sampler.rs"),
        include_str!("emit/shader.rs"),
        include_str!("emit/sites.rs"),
        include_str!("emit/threading.rs"),
        include_str!("emit/wave.rs"),
        include_str!("gfx10/fields.rs"),
        include_str!("gfx10/mod.rs"),
        include_str!("gfx10/opcodes.rs"),
        include_str!("gfx10/sp3.rs"),
        include_str!("io.rs"),
        include_str!("ir.rs"),
        include_str!("lib.rs"),
        include_str!("native.rs"),
        include_str!("resource.rs"),
        include_str!("spill.rs"),
        include_str!("structure.rs"),
    ]
}

/// Optional translation subsystems hashed per-program in [`emit::rules_for`]
/// rather than globally in [`sources`].
pub fn scoped_sources() -> &'static [&'static str] {
    &[
        SCOPED_ALIKE,
        SCOPED_OWN_BITS,
        SCOPED_RAYQUERY,
        SCOPED_SITES_PLAN,
        SCOPED_PAIRS,
        SCOPED_INTERSECT,
        SCOPED_PERM,
        SCOPED_COUNTED,
    ]
}

/// Crate source files outside shader translation (`emit::translate` /
/// `emit::translate_quad_masked`): offline tests, host D3D12 test runner,
/// DXIL validator wrapper, the synthetic geometry shader `rect_list_gs`, and
/// `ir.rs`'s tests (`ir/tests.rs`, compiled by tests only).
pub fn aux_sources() -> &'static [&'static str] {
    &[
        include_str!("emit/buffer_tests.rs"),
        include_str!("emit/host.rs"),
        include_str!("emit/rect.rs"),
        include_str!("emit/validator.rs"),
        // (From vodka, skuza-oss/vodka, GPL-3.0-or-later, b766927: the tests of the wave-wide
        // retry by group size; 2026-12-10.)
        include_str!("emit/widen_tests.rs"),
        include_str!("ir/tests.rs"),
    ]
}

/// The switches the translation of a shader reads (`LARP_...`): part of
/// what a kept translation was made with.
///
/// The screen effects' switches (`LARP_DEPTH_OF_FIELD`, `LARP_DARK_EDGES`, `LARP_HEAT_HAZE`, and
/// their settings rows) are not among them: the translator reads none of them, `larp-gpu`'s
/// `shader_cache` takes them from the settings and keys only the programs they change
/// ([`emit::with_postfx_strips`]). (From vodka, skuza-oss/vodka, GPL-3.0-or-later, 16cf2f1;
/// 2026-12-10.)
pub const SWITCHES: &[&str] = &[
    // From larp-amd (iceboerg00/larp-amd, GPL-3.0-or-later) 9c7e942: joined descriptors left
    // per lane on an AMD host (`emit::amd_split_joins_enabled`), 2026-12-10.
    "LARP_AMD_SPLIT_JOINS",
    "LARP_BVH_FENCES",
    // (From vodka, skuza-oss/vodka, GPL-3.0-or-later: the classifiers' tile flags typed R32_UINT
    // unless `0` or `off`, this tree's default; 2026-12-10.)
    "LARP_CLASSIFIER_UINT",
    "LARP_COHERENT_VIEWS",
    // (From vodka b766927, after GIMZZY: the short 16-bit float narrowing; 2026-12-10.)
    "LARP_F16_NATIVE",
    "LARP_HEAP_FIRST_LANE",
    // From larp-amd (iceboerg00/larp-amd, GPL-3.0-or-later) 39da78c: programs whose heap
    // indices are marked non-uniform (`emit::heap_nonuniform_programs`), 2026-12-10.
    "LARP_HEAP_NONUNIFORM",
    "LARP_LEGACY_MUL",
    "LARP_LOOP_REPORT",
    "LARP_MESH_EDGE_FLAGS",
    // (2026-12-11: vodka's `LARP_MESH_EXACT` is not here; upstream larp #5460's mesh count
    // plan does the same without a switch.)
    // (From LarpCity, larpcity/larp, GPL-3.0-or-later, #5437 (2de369b2): the console's pixel-shader
    // waterfall loops kept, Windows RDNA 1; 2026-12-11, round 5 upstream sync.)
    "LARP_PS_KEEP_WATERFALL",
    "LARP_SHADER_LOOP_LIMIT",
    "LARP_SHADER_OPT",
    // (Ours, for vodka b766927's wave-wide retry, which vodka runs without a switch: on unless
    // `0` or `off`; 2026-12-10.)
    "LARP_WIDEN_SEEDED",
];

#[cfg(test)]
mod tests {
    /// `LARP_LEGACY_MUL` changes the translation, so it is part of the
    /// shader cache's key (`larp-gpu` `shader_cache` hashes every switch
    /// here): a run with it set is never served translations made without it.
    #[test]
    fn the_legacy_product_switch_keys_the_cache() {
        assert!(super::SWITCHES.contains(&"LARP_LEGACY_MUL"));
        assert!(super::sources().contains(&include_str!("emit/bitcode/opt/legacy.rs")));
    }
}
