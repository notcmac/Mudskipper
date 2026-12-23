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
    // cmac-key:sibling-begin
    let source = &stock_of(source);
    // cmac-key:sibling-end
    // cmac-key:added-begin
    // 2026-12-17. With every later switch off the keys hash the code as it was before the first of
    // them ([`baseline_code_of`]): the code added for them does not run, and what the translator
    // makes is what it made, so the translations a player keeps stay theirs.
    if !later_on() {
        return baseline_code_of(source);
    }
    // cmac-key:added-end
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

// cmac-key:added-begin
// 2026-12-17. The later switches: ports from vodka 0.7.2 and after (skuza-oss/vodka,
// GPL-3.0-or-later; the direct root bindings after @frizzynero's Whiskey v0.1.1) that change what
// the translator makes, each off unless set. The owner's rule is that a new engine switch stays
// opt-in until two warm drives back it, and that a player's kept translations are not made again
// for code that does not run. So, unlike [`SWITCHES`] (whose names are hashed set or not, and
// whose code is hashed with the rest), what belongs to a later switch is kept out of the keys
// until one is on:
//
// - its code in a keyed source lies between a `// cmac-key:added-begin` line and a
//   `// cmac-key:added-end` line, as this does, and [`baseline_code_of`] leaves those lines out;
// - its own source files are in [`later_sources`], not in [`sources`];
// - its name is in [`LATER_SWITCHES`], not in [`SWITCHES`].
//
// With one of [`LATER_GATES`] on, the keys hash every line ([`code_of`]) and [`later_key`]:
// a translation made with a later switch never shares a key with one made without.
// `tests/key_baseline.rs` holds the digests of the keyed code as it was (02d0170).

/// The first and last line (trimmed) around code added for a later switch in a keyed source.
pub const KEY_ADDED: [&str; 2] = ["// cmac-key:added-begin", "// cmac-key:added-end"];

/// [`code_of`] of `source` as it was before the first later switch: without the lines between
/// the [`KEY_ADDED`] lines.
pub fn baseline_code_of(source: &str) -> String {
    // cmac-key:sibling-begin
    let source = &stock_of(source);
    // cmac-key:sibling-end
    let mut code = String::with_capacity(source.len());
    let mut added = false;
    for line in source.lines() {
        let line = line.trim_end();
        let text = line.trim_start();
        if text == KEY_ADDED[0] {
            added = true;
        } else if text == KEY_ADDED[1] {
            added = false;
        }
        if added || line.is_empty() || text.starts_with("//") {
            continue;
        }
        code.push_str(line);
        code.push('\n');
    }
    code
}

/// The later switches a translation reads (`CMAC_...`), hashed into the keys only while one of
/// [`LATER_GATES`] is on ([`later_key`]).
pub const LATER_SWITCHES: &[&str] = &[
    // Table constant views bound as root constant buffer views (`emit::promote`): the gate.
    "CMAC_PROMOTE_BINDINGS",
    // Which stages' constant views: all (unset), `cs`, `ps`, `0`, or program hashes.
    "CMAC_PROMOTE_CBVS",
    // `0`: a stage past its share of the root signature is not lowered again without them.
    "CMAC_ROOT_BUDGET_GUARD",
    // 2026-12-18. A promoted constant view's loads add the rows the host says its bytes begin
    // past 256 bytes, so the host binds bytes off 256 bytes where they lie.
    "CMAC_PROMOTE_CBV_ROWS",
    // 2026-12-18. Which stages' textures and typed buffers of tables are read by register, as
    // root descriptor tables of one view: none (unset), `1`, `cs`, `ps`, or program hashes.
    "CMAC_PROMOTE_TABLE_SRVS",
    // 2026-12-18. A stage whose planners left a candidate out for want of room is lowered
    // again with the room counted from what the first lowering came out with.
    "CMAC_PROMOTE_ROOM",
    // 2026-12-18. The views that find no table of their own share one, a run of view slots
    // the host fills with copies of them.
    "CMAC_PROMOTE_BUNDLE",
    "CMAC_PROMOTE_ROOT_SRVS",
    // 2026-12-18. The 16-bit float results narrowed by the host's own conversion
    // (`emit::half_host`): a gate of its own, nothing to do with promoted bindings.
    "CMAC_F16_HOST",
    // 2026-12-18. A mesh program of 64, 96 or 128 threads whose lanes never interact declares
    // 32 and loops over its body (`emit::bitcode::opt::mesh_fold`): a gate of its own.
    "CMAC_MESH_FOLD",
    // 2026-12-19. A comparing instruction's static sampler takes the comparison reduction in
    // place of the sampler's own (`emit::sampler::StaticSampler::compare_in`): a gate of its own.
    "CMAC_CMP_SAMPLER_FIX",
];

/// The later switches that turn a later feature on; the others of [`LATER_SWITCHES`] only shape
/// one. On: set, and not empty, `0`, `off`, `false` or `no`.
pub const LATER_GATES: &[&str] = &["CMAC_PROMOTE_BINDINGS", "CMAC_F16_HOST", "CMAC_MESH_FOLD", "CMAC_CMP_SAMPLER_FIX"];

/// Whether a later switch's value turns it on.
pub fn later_value_on(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        let v = v.trim();
        !(v.is_empty()
            || v == "0"
            || v.eq_ignore_ascii_case("off")
            || v.eq_ignore_ascii_case("false")
            || v.eq_ignore_ascii_case("no"))
    })
}

/// Whether the later switch `name` is on in this process's environment.
pub fn later_gate_on(name: &str) -> bool {
    later_value_on(std::env::var(name).ok().as_deref())
}

/// Whether any of [`LATER_GATES`] is on: read once, as the keys are made once.
pub fn later_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| LATER_GATES.iter().any(|name| later_gate_on(name)))
}

/// The source files that belong to later switches alone: hashed by [`later_key`].
pub fn later_sources() -> &'static [&'static str] {
    &[include_str!("emit/lower/promote.rs"), include_str!("emit/bitcode/opt/mesh_fold.rs")]
}

// cmac-key:sibling-begin
/// 2026-12-22. The source files of the AMD card's second try with 32-lane forms
/// (`CMAC_WAVE32_RETRY`): not in [`sources`], so an NVIDIA card's keys do not move for them;
/// keyed by `emit::wave32_retry_key` while the retry is armed (an AMD card of 64-lane waves).
pub fn amd_sources() -> &'static [&'static str] {
    &[include_str!("emit/wave32_retry.rs")]
}

// cmac-key:sibling-end
/// What the keys take in beside the sources and [`SWITCHES`] while a later switch is on: every
/// later switch as set, and the later sources' code. `None` with all of them off: the keys are
/// then the ones they were.
pub fn later_key() -> Option<[u8; 32]> {
    later_key_for(later_on(), |name| std::env::var_os(name).map(|v| v.as_encoded_bytes().to_vec()))
}

/// [`later_key`] for the gates on or not and the switches as `value` gives them.
pub fn later_key_for(on: bool, value: impl Fn(&str) -> Option<Vec<u8>>) -> Option<[u8; 32]> {
    if !on {
        return None;
    }
    let mut hash = blake3::Hasher::new();
    hash.update(b"cmac later switches 1");
    for name in LATER_SWITCHES {
        hash.update(&(name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        match value(name) {
            Some(value) => {
                hash.update(&[1]);
                hash.update(&(value.len() as u64).to_le_bytes());
                hash.update(&value);
            }
            None => {
                hash.update(&[0]);
            }
        }
    }
    for source in later_sources() {
        let code = full_code_of(source);
        hash.update(&(code.len() as u64).to_le_bytes());
        hash.update(code.as_bytes());
    }
    Some(*hash.finalize().as_bytes())
}

/// Every line of code of `source`, the added ones too, whatever is switched on.
fn full_code_of(source: &str) -> String {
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
fn code_added_for_a_later_switch_is_not_in_the_baseline_code() {
    let before = "fn f() -> u32 {\n    1\n}\n";
    let begin = KEY_ADDED[0];
    let end = KEY_ADDED[1];
    let after = format!("fn f() -> u32 {{\n    {begin}\n    if later() {{\n        return 2;\n    }}\n    {end}\n    1\n}}\n{begin}\nfn later() -> bool {{ false }}\n{end}\n");
    assert_eq!(baseline_code_of(before), baseline_code_of(&after));
    assert_eq!(baseline_code_of(before), "fn f() -> u32 {\n    1\n}\n");
    assert_ne!(full_code_of(before), full_code_of(&after), "with a later switch on the added code is keyed");
    // A marker with code on its line is a line of code, not a marker.
    let inline = format!("fn f() -> u32 {{\n    let s = \"{begin}\";\n    1\n}}\n");
    assert!(baseline_code_of(&inline).contains("let s"));
    assert!(baseline_code_of(&inline).ends_with("    1\n}\n"));
}

#[cfg(test)]
#[test]
fn the_later_key_is_there_only_with_a_gate_on_and_moves_with_every_later_switch() {
    let unset = |_: &str| None;
    assert_eq!(later_key_for(false, unset), None);
    assert_eq!(later_key_for(false, |_| Some(b"1".to_vec())), None);
    let on = later_key_for(true, |n| (n == "CMAC_PROMOTE_BINDINGS").then(|| b"1".to_vec())).unwrap();
    for name in LATER_SWITCHES.iter().filter(|n| **n != "CMAC_PROMOTE_BINDINGS") {
        let with = later_key_for(true, |n| (n == "CMAC_PROMOTE_BINDINGS" || n == *name).then(|| b"1".to_vec())).unwrap();
        assert_ne!(on, with, "{name}");
    }
    assert!(later_value_on(Some("1")) && later_value_on(Some("on")));
    for off in ["", "0", "off", "OFF", "false", "no", " 0 "] {
        assert!(!later_value_on(Some(off)), "{off:?}");
    }
    assert!(!later_value_on(None));
    // No later switch is one the keys always hash, and every gate is a later switch.
    for name in LATER_SWITCHES {
        assert!(!SWITCHES.contains(name), "{name}");
    }
    for name in LATER_GATES {
        assert!(LATER_SWITCHES.contains(name), "{name}");
    }
}
// cmac-key:added-end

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

// cmac-key:sibling-begin
// 2026-12-22. The sibling translations: second translations of a few programs, made beside the
// stock ones when a feature of the layer asks for them (Beer RR, `emit::RR_RAW`). No switch of
// the translator makes one, and a stock translation never runs their code. So that code is in no
// stock translation's key, whatever is switched on, and in every sibling's ([`sibling_code`]):
//
// - in a keyed source it lies between a `// cmac-key:sibling-begin` line and a
//   `// cmac-key:sibling-end` line, as this does, and [`code_of`] leaves those lines out;
// - its own source files are in [`sibling_sources`] alone.
//
// 2026-12-23. What only an AMD host runs lies between the same lines: an NVIDIA card's kept
// translations do not move for it, and an AMD card's keys take it in ([`emit::amd_code_key`]).

/// The first and last line (trimmed) around code of the sibling translations in a keyed source.
pub const SIBLING: [&str; 2] = ["// cmac-key:sibling-begin", "// cmac-key:sibling-end"];

/// The lines of `source`, line ends included, each with whether it belongs to a sibling.
fn sibling_lines(source: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut inside = false;
    source.split_inclusive('\n').map(move |line| {
        let marker = line.trim();
        inside |= marker == SIBLING[0];
        let sibling = inside;
        inside &= marker != SIBLING[1];
        (line, sibling)
    })
}

/// `source` as it was without the siblings.
pub fn stock_of(source: &str) -> String {
    sibling_lines(source).filter(|l| !l.1).map(|l| l.0).collect()
}

/// The source files that belong to the sibling translations alone.
pub fn sibling_sources() -> &'static [&'static str] {
    &[
        include_str!("emit/by_hash/rr_raw.rs"),
        include_str!("emit/lower/rr_raw.rs"),
        include_str!("emit/by_hash/full_res.rs"),
        include_str!("emit/by_hash/full_res_code.rs"),
        include_str!("emit/by_hash/local_wave_body.rs"),
        include_str!("emit/lower/local_wave_body.rs"),
        include_str!("emit/by_hash/wide_tiles.rs"),
        include_str!("emit/by_hash/wide_tile_rules.rs"),
    ]
}

/// The digest of the siblings' code, without whole-line comments and blank lines: part of each
/// sibling's own key ([`emit::rules_for_rr_raw`]).
pub(crate) fn sibling_code() -> &'static [u8; 32] {
    static CODE: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    CODE.get_or_init(|| {
        let mut hash = blake3::Hasher::new();
        for source in sources().iter().chain(sibling_sources()) {
            let code: String = sibling_lines(source)
                .filter(|(line, sibling)| *sibling && !line.trim().is_empty() && !line.trim_start().starts_with("//"))
                .flat_map(|(line, _)| [line.trim_end(), "\n"])
                .collect();
            hash.update(&(code.len() as u64).to_le_bytes());
            hash.update(code.as_bytes());
        }
        *hash.finalize().as_bytes()
    })
}

// cmac-key:sibling-end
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
