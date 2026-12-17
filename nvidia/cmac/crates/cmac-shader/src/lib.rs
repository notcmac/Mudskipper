//! Xbox Series shaders to host shaders.
//!
//! An Xbox Series shader is a standard DXBC container ([`dxbc`]). Its `DXIL`
//! part ([`dxil`]) may carry Xbox additions around the LLVM bitcode: an
//! `XDAT` table before it indexing blobs after it, among them `xbop`
//! (compiler options) and the zlib-compressed GFX10 code. The bitcode may use
//! console-only intrinsics, so the GFX10 code is translated in general.

// From LarpCity (larpcity/larp, GPL-3.0-or-later) #2755 (Thiago Diogo, e59310e27): a console
// line that cannot be written (a closed pipe, a full disk) no longer panics and ends the game
// (2026-12-12).
/// `eprintln!` for this crate without the standard one's panic when the
/// write fails (a closed pipe, a full disk): this crate runs in the
/// title's process, where that panic ends the game. As `cmac_core::out`,
/// which this crate does not depend on. Defined before the modules.
/// (Tests keep the standard one, whose lines the test harness captures.)
#[cfg(not(test))]
#[allow(unused_macros)]
macro_rules! eprintln {
    ($($line:tt)*) => {{
        use ::std::io::Write as _;
        let _ = ::std::writeln!(::std::io::stderr().lock(), $($line)*);
    }};
}

pub mod bvh;
pub mod dxbc;
pub mod dxil;
pub mod emit;
pub mod gfx10;
pub mod io;
pub mod ir;
pub mod native;
pub mod resource;
// From LarpCity (larpcity/larp, GPL-3.0) #1586 cf0996a2b (mihalij, ExzoTikStyle, vanya890): flags restored on unwind (2026-12-12, round 8).
pub(crate) mod scope;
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
/// whether this translator made them (`cmac-gpu` `shader_cache`): a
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
        // Our `CMAC_LEGACY_MUL=data` clean-up, part of every translation's
        // key (put back on 2026-12-09: cmac's new list in the merge left it
        // out, as cmac has no such file).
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
        include_str!("emit/tail_tests.rs"),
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
        // (LarpCity #1586 cf0996a2b, 2026-12-12, round 8.)
        include_str!("scope.rs"),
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

/// A source as the translator's keys hash it ([`sources`], [`scoped_sources`]): its lines without the
/// whole-line comments (`//`, `///`, `//!`), the blank lines and the spaces at their ends.
///
/// 2026-12-12, the user: "it takes 20mins plus to do all the pipeline shit before you play for the first
/// time, look into finding a way to lower that". The keys hashed every byte of the sources, so a comment
/// edited here (every change in this tree carries a dated comment) gave every translation a new key: every
/// player's next start translated every shader again, then made the pipelines anew. A comment does not
/// change what the translator makes; code does, and a line of code with a comment after it is kept whole,
/// so its comment still counts. Changing this function changes every key once.
pub fn code_of(source: &str) -> String {
    let mut code = String::with_capacity(source.len());
    for line in source.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.trim_start().starts_with("//") {
            continue;
        }
        code.push_str(line);
        code.push('\n');
    }
    code
}

#[cfg(test)]
#[test]
fn a_comment_does_not_change_the_code_a_key_hashes() {
    // 2026-12-12: comment-only edits keep the translations on disk.
    let before = "fn f() -> u32 {\n    // one\n    1 // one\n}\n";
    let comment = "/// Docs.\nfn f() -> u32 {\n    // one, edited\n\n    1 // one   \n}\n";
    let code = "fn f() -> u32 {\n    // one\n    2 // one\n}\n";
    let trailing = "fn f() -> u32 {\n    // one\n    1 // two\n}\n";
    assert_eq!(code_of(before), code_of(comment));
    assert_ne!(code_of(before), code_of(code), "code changes the key");
    assert_ne!(code_of(before), code_of(trailing), "a comment after code is kept whole");
    assert_eq!(code_of(before), "fn f() -> u32 {\n    1 // one\n}\n");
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

/// The switches the translation of a shader reads (`CMAC_...`): part of
/// what a kept translation was made with.
///
/// The screen effects' switches (`CMAC_DEPTH_OF_FIELD`, `CMAC_DARK_EDGES`, `CMAC_HEAT_HAZE`, and
/// their settings rows) are not among them: the translator reads none of them, `cmac-gpu`'s
/// `shader_cache` takes them from the settings and keys only the programs they change
/// ([`emit::with_postfx_strips`]). (From vodka, skuza-oss/vodka, GPL-3.0-or-later, 16cf2f1;
/// 2026-12-10.)
pub const SWITCHES: &[&str] = &[
    // From larp-amd (iceboerg00/larp-amd, GPL-3.0-or-later) 9c7e942: joined descriptors left
    // per lane on an AMD host (`emit::amd_split_joins_enabled`), 2026-12-10.
    "CMAC_AMD_SPLIT_JOINS",
    "CMAC_BVH_FENCES",
    // (From vodka, skuza-oss/vodka, GPL-3.0-or-later: the classifiers' tile flags typed R32_UINT
    // unless `0` or `off`, this tree's default; 2026-12-10.)
    "CMAC_CLASSIFIER_UINT",
    "CMAC_COHERENT_VIEWS",
    // (From vodka b766927, after GIMZZY: the short 16-bit float narrowing; 2026-12-10.)
    "CMAC_F16_NATIVE",
    "CMAC_HEAP_FIRST_LANE",
    // From larp-amd (iceboerg00/larp-amd, GPL-3.0-or-later) 39da78c: programs whose heap
    // indices are marked non-uniform (`emit::heap_nonuniform_programs`), 2026-12-10.
    "CMAC_HEAP_NONUNIFORM",
    // (From MiniXS, Androtim/MiniXS, GPL-3.0-or-later, d690c55b, its PR #562 by baron-of-binary:
    // every host-wave LDS meeting of a split wave64 program kept, `emit::lower::lds_meet_all_enabled`;
    // off by default; 2026-12-12, round 7.)
    "CMAC_LDS_MEET_ALL",
    "CMAC_LEGACY_MUL",
    "CMAC_LOOP_REPORT",
    "CMAC_MESH_EDGE_FLAGS",
    // (2026-12-11: vodka's `CMAC_MESH_EXACT` is not here; upstream LarpCity #5460's mesh count
    // plan does the same without a switch.)
    // (From LarpCity, larpcity/larp, GPL-3.0-or-later, #5437 (2de369b2): the console's pixel-shader
    // waterfall loops kept, Windows RDNA 1; 2026-12-11, round 5 upstream sync.)
    "CMAC_PS_KEEP_WATERFALL",
    // 2026-12-16. Keep the optional NVIDIA early-depth translations out of the
    // ordinary shader and PSO caches (skuza-oss/vodka v0.7.5, GPL-3.0-or-later).
    "CMAC_REV9_DEPTH",
    // 2026-12-16. Shader and PSO caches key the fixed-count mesh bounds trial
    // independently of ordinary translations (skuza-oss/vodka v0.7.5).
    "CMAC_REV9_MESH",
    "CMAC_SHADER_LOOP_LIMIT",
    "CMAC_SHADER_OPT",
    // (Ours, for vodka b766927's wave-wide retry, which vodka runs without a switch: on unless
    // `0` or `off`; 2026-12-10.)
    "CMAC_WIDEN_SEEDED",
];

#[cfg(test)]
mod tests {
    // 2026-12-16. Switching between trials must invalidate the translated pixels.
    #[test]
    fn rev9_depth_keys_the_shader_cache() {
        assert!(super::SWITCHES.contains(&"CMAC_REV9_DEPTH"));
    }

    /// `CMAC_LEGACY_MUL` changes the translation, so it is part of the
    /// shader cache's key (`cmac-gpu` `shader_cache` hashes every switch
    /// here): a run with it set is never served translations made without it.
    #[test]
    fn the_legacy_product_switch_keys_the_cache() {
        assert!(super::SWITCHES.contains(&"CMAC_LEGACY_MUL"));
        assert!(super::sources().contains(&include_str!("emit/bitcode/opt/legacy.rs")));
    }
}
