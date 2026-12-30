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
/// 2026-12-12, to shorten the preparation before play, 20 minutes and more at a first start. The keys hashed every byte of the sources, so a comment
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
// the translator makes, each off unless set. The rule is that a new engine switch stays opt-in until two warm drives back it, and that a player's kept translations are not made again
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

// cmac-key:new-work-begin keys
/// 2026-12-26 (the AMD speed plan's registry step 0). The translator lanes' files (`emit::amd_speed`):
/// in no key, as they change no translation yet; a lane whose code does moves its file to the list
/// that keys it (`amd_sources`, or a later switch's) with that code.
pub fn amd_speed_sources() -> &'static [&'static str] {
    &[
        include_str!("emit/amd_speed/mod.rs"),
        include_str!("emit/amd_speed/translator_pipeline.rs"),
        include_str!("emit/amd_speed/translator_tune.rs"),
        include_str!("emit/amd_speed/tt_wave_count.rs"),
        include_str!("emit/amd_speed/tt_half_fma.rs"),
        include_str!("emit/amd_speed/tt_half_fma_lower.rs"),
        include_str!("emit/amd_speed/tt_fma_fuse.rs"),
        include_str!("emit/amd_speed/tt_forwarders.rs"),
        include_str!("emit/amd_speed/tt_xr3_combine.rs"),
        include_str!("emit/amd_speed/tt_xr3_60aa.rs"),
        // (2026-12-27, the next plan's scale-2: the overhaul's per-program key, which keys the
        // programs it arms with this file's code itself.)
        include_str!("emit/amd_speed/overhaul.rs"),
        // (2026-12-27, the next plan's wave N2: the overhaul's transforms, in the overhaul's code
        // (`overhaul::FILES`), so they key the armed programs alone.)
        include_str!("emit/amd_speed/overhaul_xlate.rs"),
        // (2026-12-27, the next plan's pipe-3: the single-exit cap form, in the overhaul's code.)
        include_str!("emit/amd_speed/overhaul_caps.rs"),
        // (2026-12-27, the next plan's lows-8: the default move's pin, no translation; kept out
        // of the overhaul's code so it moves no armed program's key.)
        include_str!("emit/amd_speed/overhaul_pin.rs"),
        // (2026-12-27, the next plan's nvref-5 and uniform-3: the lowering diagnostics, offline
        // only and in no key; their hooks lie in `diag` regions.)
        include_str!("emit/amd_speed/lower_diag.rs"),
        // (2026-12-27, the next plan's dk-2: views in the root signature, which keys the programs it
        // takes with this file's code itself.)
        include_str!("emit/amd_speed/root_views.rs"),
        // (2026-12-29, translator round 2 items 5 and 6: two pass lists extended by switch, in no
        // key; the programs they add key through each pass's own feed.)
        include_str!("emit/amd_speed/xr2_more.rs"),
    ]
}

/// 2026-12-27 (the next plan's nvref-5 and uniform-3). The tag of the new-work regions that hold
/// the lowering diagnostics' hooks (`emit::amd_speed::lower_diag`): no part's and not the
/// overhaul's, so no digest at all takes their lines. Their switches (`CMAC_DIAG_NO_*`) are read
/// only by a diagnostics build's offline translate (`cmac translate --host`), never in play, so a
/// translation they change is never kept under a key.
pub const NEW_WORK_DIAG: &str = "diag";

/// 2026-12-27 (the next plan's scale-2). The tag of the new-work regions that hold the translator
/// overhaul's hooks (`emit::amd_speed::overhaul`): no part's, so no part digest and no stock,
/// sibling or feature digest takes their lines; the overhaul keys the programs it arms itself.
pub const NEW_WORK_OVERHAUL: &str = "overhaul";

/// 2026-12-27 (review of the next plan's scale-2). The digest of the overhaul's code, which an
/// armed program's key takes (`emit::amd_speed::overhaul::key_for`): every code line in a
/// [`NEW_WORK_OVERHAUL`] region of every translator source list (the transforms' lowering hooks,
/// which no other digest takes), and every code line of the overhaul's own files
/// (`emit::amd_speed::overhaul::FILES`). An edit to a transform re-keys the armed programs alone.
pub fn overhaul_code() -> &'static [u8; 32] {
    static CODE: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    CODE.get_or_init(|| {
        let keyed = new_work_keyed().chain(amd_speed_sources().iter().copied()).chain(new_work_sources().iter().copied());
        overhaul_digest(keyed, emit::amd_speed::overhaul::FILES.iter().copied())
    })
}

/// [`overhaul_code`] with `keyed` as the sources whose overhaul regions it takes and `own` as the
/// overhaul's own files (pure).
pub fn overhaul_digest<'a>(keyed: impl Iterator<Item = &'a str>, own: impl Iterator<Item = &'a str>) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(b"cmac overhaul 1");
    for source in keyed {
        let code: String = marked_lines(source)
            .filter(|l| l.new_work == Some(Some(NEW_WORK_OVERHAUL)) && is_code(l.text))
            .flat_map(|l| [l.text.trim_end(), "\n"])
            .collect();
        hash.update(&(code.len() as u64).to_le_bytes());
        hash.update(code.as_bytes());
    }
    for source in own {
        let code: String = source.lines().filter(|l| is_code(l)).flat_map(|l| [l.trim_end(), "\n"]).collect();
        hash.update(&(code.len() as u64).to_le_bytes());
        hash.update(code.as_bytes());
    }
    *hash.finalize().as_bytes()
}
// cmac-key:new-work-end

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
    // cmac-key:sibling-begin
    // cmac-key:new-work-begin keys
    // 2026-12-25 (cut plan X6, `CMAC_AMD_PROMOTE_CBVS`). Without the sibling lines of a later
    // source: what only an AMD host runs there is keyed in the rules digest of each program it
    // takes (`emit::lower::promote::amd_feed`), so the later key of every card stays as it was.
    // No later source had a sibling line before, so no later key moves for this line.
    let source = &stock_of(source);
    // cmac-key:new-work-end
    // cmac-key:sibling-end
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
/// sibling's own key ([`emit::rules_for_rr_raw`]) and of an AMD host's ([`emit::amd_code_key`]).
///
/// 2026-12-23 (plan §2.1). Without the learning-and-tuning work's lines ([`NEW_WORK`]), which
/// [`new_work_code`] keys; and no longer in the three per-program features an NVIDIA card runs
/// (local wave bodies, wide tiles, full-resolution reflections), which [`feature_code`] keys.
pub fn sibling_code() -> &'static [u8; 32] {
    static CODE: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    CODE.get_or_init(|| sibling_digest(sources().iter().chain(sibling_sources()).copied()))
}

/// [`sibling_code`] of `sources`.
fn sibling_digest<'a>(sources: impl Iterator<Item = &'a str>) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    for source in sources {
        let code: String = marked_lines(source)
            .filter(|l| l.sibling && l.new_work.is_none() && is_code(l.text))
            .flat_map(|l| [l.text.trim_end(), "\n"])
            .collect();
        hash.update(&(code.len() as u64).to_le_bytes());
        hash.update(code.as_bytes());
    }
    *hash.finalize().as_bytes()
}

/// Whether `line` is code for a key: not blank, not a whole-line comment.
fn is_code(line: &str) -> bool {
    !line.trim().is_empty() && !line.trim_start().starts_with("//")
}

/// A line of a keyed source and the regions it lies in.
#[derive(Clone, Copy, Debug)]
struct Marked<'a> {
    /// The line, its end included.
    text: &'a str,
    /// In a sibling region ([`SIBLING`]).
    sibling: bool,
    /// In a new-work region ([`NEW_WORK`]): `Some(None)` untagged (every part's), `Some(Some(t))`
    /// for the part whose [`NewWorkPart::tag`] is `t`.
    new_work: Option<Option<&'a str>>,
}

/// The lines of `source`, marker lines included, with the regions they lie in. The sibling regions
/// are [`sibling_lines`]'s.
fn marked_lines(source: &str) -> impl Iterator<Item = Marked<'_>> {
    let mut sibling = false;
    let mut new_work: Option<Option<&str>> = None;
    source.split_inclusive('\n').map(move |text| {
        let marker = text.trim();
        sibling |= marker == SIBLING[0];
        if let Some(tag) = new_work_begin(marker) {
            new_work = Some(tag);
        }
        let line = Marked { text, sibling, new_work };
        sibling &= marker != SIBLING[1];
        if marker == NEW_WORK[1] {
            new_work = None;
        }
        line
    })
}

/// The tag of a trimmed new-work begin line (`Some(None)` with none), `None` for any other line.
fn new_work_begin(marker: &str) -> Option<Option<&str>> {
    let rest = marker.strip_prefix(NEW_WORK[0])?;
    if rest.is_empty() {
        return Some(None);
    }
    rest.strip_prefix(' ').map(|tag| Some(tag.trim()))
}

/// 2026-12-23 (plan §2.1, Q3). The per-program features of the sibling code that an NVIDIA
/// card's stock programs take: each keys its programs by the digest of its own code
/// ([`feature_code`]), not by all the sibling code ([`sibling_code`]), so an edit to code only an
/// AMD host runs no longer moves those programs' keys on an NVIDIA card (it did in every release
/// since 2.2.0: about 37 programs prepared again).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Feature {
    /// `emit/by_hash/local_wave_body.rs` with `emit/lower/local_wave_body.rs`.
    LocalWaveBody,
    /// `emit/by_hash/wide_tile_rules.rs` with its table `emit/by_hash/wide_tiles.rs`.
    WideTiles,
    /// `emit/by_hash/full_res.rs` with its table `emit/by_hash/full_res_code.rs`.
    FullRes,
}

impl Feature {
    pub const ALL: [Feature; 3] = [Feature::LocalWaveBody, Feature::WideTiles, Feature::FullRes];

    /// Its own two source files (both in [`sibling_sources`]).
    pub fn files(self) -> [&'static str; 2] {
        match self {
            Feature::LocalWaveBody => {
                [include_str!("emit/by_hash/local_wave_body.rs"), include_str!("emit/lower/local_wave_body.rs")]
            }
            Feature::WideTiles => [include_str!("emit/by_hash/wide_tile_rules.rs"), include_str!("emit/by_hash/wide_tiles.rs")],
            Feature::FullRes => [include_str!("emit/by_hash/full_res.rs"), include_str!("emit/by_hash/full_res_code.rs")],
        }
    }

    /// What its hooks say: a sibling region of a keyed source with a line of code holding one of
    /// these is the feature's ([`feature_code`]). A hook into a feature must name it so;
    /// `tests/nv_new_work_stock.rs` checks the calls into the feature's own functions.
    pub fn words(self) -> &'static [&'static str] {
        match self {
            Feature::LocalWaveBody => &["local_wave_body", "local_body"],
            Feature::WideTiles => &["wide_tile", "wide::", "WIDE_TILES"],
            Feature::FullRes => &["full_res", "FULL_RES"],
        }
    }
}

/// The digest a [`Feature`]'s programs are keyed by while they have it: its own files' code and
/// the sibling regions of the keyed sources that hook into it, without whole-line comments,
/// blank lines and new-work lines. `lib.rs` itself is left out: its sibling lines are the keys'
/// own mechanism, not translation code.
pub fn feature_code(feature: Feature) -> &'static [u8; 32] {
    static CODES: [std::sync::OnceLock<[u8; 32]>; 3] = [const { std::sync::OnceLock::new() }; 3];
    CODES[feature as usize].get_or_init(|| {
        let keyed = sources().iter().copied().filter(|s| *s != include_str!("lib.rs"));
        feature_digest(feature, keyed, feature.files().into_iter())
    })
}

/// [`feature_code`] with `keyed` as the keyed sources and `own` as the feature's files.
fn feature_digest<'a>(feature: Feature, keyed: impl Iterator<Item = &'a str>, own: impl Iterator<Item = &'a str>) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(b"cmac feature code 1");
    hash.update(&[feature as u8]);
    fn code<'a>(lines: impl Iterator<Item = Marked<'a>>) -> String {
        lines.filter(|l| l.new_work.is_none() && is_code(l.text)).flat_map(|l| [l.text.trim_end(), "\n"]).collect()
    }
    for source in own {
        let text = code(marked_lines(source));
        hash.update(&(text.len() as u64).to_le_bytes());
        hash.update(text.as_bytes());
    }
    for source in keyed {
        for region in sibling_regions(source) {
            let text = code(region.into_iter());
            if feature.words().iter().any(|w| text.contains(w)) {
                hash.update(&(text.len() as u64).to_le_bytes());
                hash.update(text.as_bytes());
            }
        }
    }
    *hash.finalize().as_bytes()
}

/// The sibling regions of `source`, each its lines from the begin line to the end line.
fn sibling_regions(source: &str) -> Vec<Vec<Marked<'_>>> {
    let mut regions: Vec<Vec<Marked<'_>>> = Vec::new();
    let mut open = false;
    for line in marked_lines(source) {
        if !line.sibling {
            open = false;
            continue;
        }
        if !open {
            regions.push(Vec::new());
            open = true;
        }
        regions.last_mut().expect("pushed").push(line);
        if line.text.trim() == SIBLING[1] {
            open = false;
        }
    }
    regions
}

// cmac-key:new-work-begin keys
// 2026-12-23 (plan §0b, §2.1). The learning-and-tuning work's translator code: the automatic
// group-memory trim (C2), the learned constants (C1) and the per-program tuning (B). Both makers
// run it when its part is on; an NVIDIA card holds every part off until a tester turns it on.
// Its lines lie between a new-work begin line and a new-work end line ([`NEW_WORK`]), as these
// do, always inside a sibling region:
//
// - the stock keys leave them out with the siblings ([`code_of`]);
// - [`sibling_code`] and [`feature_code`] leave them out too, so the per-program keys an NVIDIA
//   card's stock programs take (wide tiles, local wave bodies, full-resolution reflections) and
//   the Beer RR siblings' do not move for them;
// - they are keyed by [`new_work_code`] alone: through `emit::amd_code_key` on an AMD host (C2's
//   part only) and `emit::nv_new_work_key` on any other while C2 is on; B and C1 key the programs
//   they change in their own per-program feeds, on both makers.
//
// A begin line may name one part after a space ([`NewWorkPart::tag`], e.g. `lds-trim`): its
// lines are then that part's alone; untagged lines are every part's. The tag [`NEW_WORK_KEYS`]
// marks the keys' own mechanism (this region, and `emit/mod.rs`'s switch words): no part's, so
// adding a part's file to [`NEW_WORK_FILES`] or editing these tests moves no part's digest (review
// waves 0-2 [keys]; untagged, it moved every part's, C2's global key too). The work's own files are in
// [`new_work_sources`], never in [`sources`] (a file more there moves every key: `build()`
// hashes each source's length). `tests/nv_new_work_stock.rs` pins that NVIDIA's keys stay.

/// The first and last line (trimmed) around the learning-and-tuning work's code in a source.
/// The first may carry one part's [`NewWorkPart::tag`] after a space.
pub const NEW_WORK: [&str; 2] = ["// cmac-key:new-work-begin", "// cmac-key:new-work-end"];

/// The tag of the new-work regions that hold the keys' own mechanism, not translation code: in
/// no part's [`new_work_code`].
pub const NEW_WORK_KEYS: &str = "keys";

/// The parts of the learning-and-tuning work that change what the translator makes. Their bits
/// are `cmac-gpu`'s `new_work::Part` bits (`emit::NEW_WORK_LDS_TRIM` and the rest; bit 1 is the
/// library's, which is not the translator's).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NewWorkPart {
    /// C2, `CMAC_LDS_AUTO_TRIM`: every program's translation (an all-program part).
    LdsTrim,
    /// C1, `CMAC_CONST_LEARN`: the programs it specialises, keyed one by one.
    ConstLearn,
    /// B, `CMAC_TUNE`: the programs it tunes, keyed one by one.
    Tune,
    /// 2026-12-23. The wave-vote fold, `CMAC_VOTE_FOLD` (`emit/new_work/vote_fold.rs`): an AMD
    /// host's own switch, read by the translator, keyed by `emit::vote_fold_key` while armed.
    VoteFold,
    /// 2026-12-25. One site per mesh output, `CMAC_AMD_MESH_ONE_SITE` (`emit/new_work/mesh_one_site.rs`):
    /// an AMD host's own switch, keyed in the rules digest of each program it takes.
    MeshOneSite,
    /// 2026-12-25. The signed-zero fix-ups dropped, `CMAC_AMD_ZERO_SIGN`
    /// (`emit/bitcode/opt/zero_sign.rs`, the cut plan's X3): an AMD host's own switch, read by
    /// the translator, keyed in the rules digest of each program it takes.
    ZeroSign,
    /// 2026-12-25. Native 16-bit float add, subtract and multiply, `CMAC_AMD_HALF_ALU`
    /// (`emit/new_work/half_alu.rs`): an AMD host's own switch, read by the translator, keyed in
    /// the rules digest of each program it takes (`emit::half_alu::feed`).
    HalfAlu,
}

impl NewWorkPart {
    pub const ALL: [NewWorkPart; 7] = [
        NewWorkPart::LdsTrim,
        NewWorkPart::ConstLearn,
        NewWorkPart::Tune,
        NewWorkPart::VoteFold,
        NewWorkPart::MeshOneSite,
        NewWorkPart::ZeroSign,
        NewWorkPart::HalfAlu,
    ];

    /// Its bit in `emit::set_new_work`'s word.
    pub const fn bit(self) -> u8 {
        match self {
            NewWorkPart::LdsTrim => 1 << 0,
            NewWorkPart::ConstLearn => 1 << 2,
            NewWorkPart::Tune => 1 << 3,
            // (no part of `cmac-gpu`'s `new_work` and never in `emit::set_new_work`'s word: the
            // fold has its own switch; a bit past `cmac-gpu`'s parts, so none is taken for it)
            NewWorkPart::VoteFold => 1 << 5,
            // (likewise its own switch, never in that word)
            NewWorkPart::MeshOneSite => 1 << 6,
            // (likewise its own switch, never in that word: the next bit past the mesh one-site's)
            NewWorkPart::ZeroSign => 1 << 7,
            // (likewise its own switch, never in that word: the word is a u8 and bits 5-7 are taken,
            // so the one bit left that no part here has; `cmac-gpu`'s library prefetch sub-part has
            // it in the layer's word, which this part never enters)
            NewWorkPart::HalfAlu => 1 << 4,
        }
    }

    /// The tag of a begin line whose region is this part's alone.
    pub const fn tag(self) -> &'static str {
        match self {
            NewWorkPart::LdsTrim => "lds-trim",
            NewWorkPart::ConstLearn => "const-learn",
            NewWorkPart::Tune => "tune",
            NewWorkPart::VoteFold => "vote-fold",
            NewWorkPart::MeshOneSite => "mesh-one-site",
            NewWorkPart::ZeroSign => "zero-sign",
            NewWorkPart::HalfAlu => "half-alu",
        }
    }
}

/// The learning-and-tuning work's own source files, with their parts. Empty until the parts'
/// lanes add them: `emit/new_work/tune.rs` (B1), `emit/new_work/const_spec.rs` (C1) and
/// `emit/bitcode/opt/lds_trim.rs` (C2), each as `(part, include_str!(..))`. Such a file starts
/// with a sibling begin line and then a new-work begin line, and ends with the two end lines;
/// `tests/sources.rs` lists it in `NEW_WORK`.
const NEW_WORK_FILES: &[(NewWorkPart, &str)] = &[
    (NewWorkPart::LdsTrim, include_str!("emit/bitcode/opt/lds_trim.rs")),
    (NewWorkPart::Tune, include_str!("emit/new_work/tune.rs")),
    // (2026-12-23, plan §6c: the rewrite rules, their laboratory and the search's cost estimate.)
    (NewWorkPart::Tune, include_str!("emit/new_work/rules/mod.rs")),
    (NewWorkPart::Tune, include_str!("emit/new_work/rules/addr.rs")),
    (NewWorkPart::Tune, include_str!("emit/new_work/rules/int.rs")),
    (NewWorkPart::Tune, include_str!("emit/new_work/rules/lab.rs")),
    (NewWorkPart::Tune, include_str!("emit/new_work/rules/sel.rs")),
    (NewWorkPart::Tune, include_str!("emit/new_work/search_cost.rs")),
    // (2026-12-25: the cut plan's X7, `CMAC_AMD_GUARD_SELECTS`, under the tuning's part.)
    (NewWorkPart::Tune, include_str!("emit/new_work/guard_sel.rs")),
    // (2026-12-25: the cut plan's P11-K1, `CMAC_AMD_GATHER_HOIST`, under the tuning's part.)
    (NewWorkPart::Tune, include_str!("emit/new_work/gather_hoist.rs")),
    // (2026-12-25: the cut plan's P11-K9, `CMAC_AMD_ONE_EXIT`, under the tuning's part.)
    (NewWorkPart::Tune, include_str!("emit/new_work/one_exit.rs")),
    // (2026-12-28: the translator plan's phase 3b, `CMAC_AMD_XR3B_WAVE`, under the tuning's part.)
    (NewWorkPart::Tune, include_str!("emit/new_work/console_wave.rs")),
    // (2026-12-25: the cut plan's P11-K6, `CMAC_AMD_SCALAR_READS`, under the tuning's part.)
    (NewWorkPart::Tune, include_str!("emit/new_work/scalar_reads.rs")),
    // (2026-12-28: order 66 row 7, `CMAC_AMD_HELPER_OWN`, under the tuning's part.)
    (NewWorkPart::Tune, include_str!("emit/new_work/helper_own.rs")),
    // (2026-12-25: the cut plan's X15, `CMAC_AMD_DEAD_LDS`, under the tuning's part.)
    (NewWorkPart::Tune, include_str!("emit/new_work/dead_lds.rs")),
    (NewWorkPart::ConstLearn, include_str!("emit/new_work/const_spec.rs")),
    // (2026-12-23: the wave-vote fold, `CMAC_VOTE_FOLD`.)
    (NewWorkPart::VoteFold, include_str!("emit/new_work/vote_fold.rs")),
    // (2026-12-25: one site per mesh output, `CMAC_AMD_MESH_ONE_SITE`.)
    (NewWorkPart::MeshOneSite, include_str!("emit/new_work/mesh_one_site.rs")),
    // (2026-12-25: the signed-zero fix-ups, `CMAC_AMD_ZERO_SIGN`.)
    (NewWorkPart::ZeroSign, include_str!("emit/bitcode/opt/zero_sign.rs")),
    // (2026-12-25: native 16-bit float add, subtract and multiply, `CMAC_AMD_HALF_ALU`.)
    (NewWorkPart::HalfAlu, include_str!("emit/new_work/half_alu.rs")),
    // (2026-12-25: the value form of a narrowing only widened again, `CMAC_AMD_HALF_VALUE`.)
    (NewWorkPart::HalfAlu, include_str!("emit/new_work/half_value.rs")),
    // (2026-12-28: shorter f16 narrowings, `CMAC_AMD_XR1_F16_VALUE` / `CMAC_AMD_XR1_F16_RTZ`.)
    (NewWorkPart::HalfAlu, include_str!("emit/new_work/f16_xr1.rs")),
];

/// The source files of the learning-and-tuning work alone ([`NEW_WORK_FILES`]): not in
/// [`sources`], keyed by [`new_work_code`] only.
pub fn new_work_sources() -> &'static [&'static str] {
    static FILES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    FILES.get_or_init(|| NEW_WORK_FILES.iter().map(|f| f.1).collect())
}

/// Every source whose new-work lines a part's digest takes: all the translator's lists but the
/// work's own files and the auxiliary ones.
fn new_work_keyed() -> impl Iterator<Item = &'static str> {
    sources().iter().chain(scoped_sources()).chain(later_sources()).chain(sibling_sources()).chain(amd_sources()).copied()
}

/// The digest of `part`'s code: the untagged new-work lines of the keyed sources and those tagged
/// with its [`NewWorkPart::tag`], and every line of its own files, without whole-line comments
/// and blank lines.
pub fn new_work_code(part: NewWorkPart) -> &'static [u8; 32] {
    static CODES: [std::sync::OnceLock<[u8; 32]>; 7] = [const { std::sync::OnceLock::new() }; 7];
    CODES[part as usize].get_or_init(|| {
        let own = NEW_WORK_FILES.iter().filter(|f| f.0 == part).map(|f| f.1);
        new_work_digest(part, new_work_keyed(), own)
    })
}

/// [`new_work_code`] with `keyed` as the keyed sources and `own` as the part's files.
fn new_work_digest<'a>(part: NewWorkPart, keyed: impl Iterator<Item = &'a str>, own: impl Iterator<Item = &'a str>) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(b"cmac new work 1");
    hash.update(part.tag().as_bytes());
    for source in keyed {
        let code: String = marked_lines(source)
            .filter(|l| l.new_work.is_some_and(|tag| tag.is_none_or(|t| t == part.tag())) && is_code(l.text))
            .flat_map(|l| [l.text.trim_end(), "\n"])
            .collect();
        hash.update(&(code.len() as u64).to_le_bytes());
        hash.update(code.as_bytes());
    }
    for source in own {
        let code: String = source.lines().filter(|l| is_code(l)).flat_map(|l| [l.trim_end(), "\n"]).collect();
        hash.update(&(code.len() as u64).to_le_bytes());
        hash.update(code.as_bytes());
    }
    *hash.finalize().as_bytes()
}

#[cfg(test)]
mod new_work_tests {
    //! 2026-12-23 (plan §2.1). In the new-work region: these tests move no key.
    use super::*;

    const BEGIN: &str = "// cmac-key:sibling-begin\n";
    const END: &str = "// cmac-key:sibling-end\n";

    /// `source` with `code` in a new-work region (tagged `tag`) at the end of its first sibling
    /// region.
    fn with_new_work(source: &str, tag: &str, code: &str) -> String {
        let begin = if tag.is_empty() { NEW_WORK[0].to_owned() } else { format!("{} {tag}", NEW_WORK[0]) };
        source.replacen(END, &format!("    {begin}\n    {code}\n    {}\n{END}", NEW_WORK[1]), 1)
    }

    #[test]
    fn new_work_lines_move_neither_the_stock_code_nor_the_sibling_code_nor_a_feature() {
        let before = format!("fn f() -> u32 {{\n    1\n}}\n{BEGIN}fn hook() {{ local_body::go(); wide::go(); full_res::go(); }}\n{END}");
        let after = with_new_work(&before, "", "let trim = lds_trim::run();");
        let tagged = with_new_work(&before, "tune", "let tune = 1;");
        for after in [&after, &tagged] {
            assert_ne!(&before, after);
            assert_eq!(code_of(&before), code_of(after));
            assert_eq!(stock_of(&before), stock_of(after));
            assert_eq!(sibling_digest([before.as_str()].into_iter()), sibling_digest([after.as_str()].into_iter()));
            for feature in Feature::ALL {
                let own = feature.files();
                assert_eq!(
                    feature_digest(feature, [before.as_str()].into_iter(), own.into_iter()),
                    feature_digest(feature, [after.as_str()].into_iter(), own.into_iter()),
                    "{feature:?}"
                );
            }
        }
        // A sibling line (not new work) does move the sibling code.
        let sibling = before.replacen(END, &format!("let amd = 1;\n{END}"), 1);
        assert_ne!(sibling_digest([before.as_str()].into_iter()), sibling_digest([sibling.as_str()].into_iter()));
    }

    /// 2026-12-27 (the next plan's nvref-5 / uniform-3): a `diag` region's lines are in no digest:
    /// not the stock code, the sibling code, a feature's, a part's, nor the overhaul's.
    #[test]
    fn diag_lines_are_in_no_digest() {
        let before = format!("fn f() -> u32 {{\n    1\n}}\n{BEGIN}fn hook() {{ local_body::go(); wide::go(); full_res::go(); }}\n{END}");
        let after = with_new_work(&before, NEW_WORK_DIAG, "if diag_off(Feature::LoopCaps) { local_body::go(); }");
        assert_ne!(before, after);
        assert_eq!(code_of(&before), code_of(&after));
        assert_eq!(stock_of(&before), stock_of(&after));
        assert_eq!(sibling_digest([before.as_str()].into_iter()), sibling_digest([after.as_str()].into_iter()));
        for feature in Feature::ALL {
            let own = feature.files();
            assert_eq!(
                feature_digest(feature, [before.as_str()].into_iter(), own.into_iter()),
                feature_digest(feature, [after.as_str()].into_iter(), own.into_iter()),
                "{feature:?}"
            );
        }
        for part in NewWorkPart::ALL {
            assert_ne!(part.tag(), NEW_WORK_DIAG, "{part:?}");
            let digest = |s: &str| new_work_digest(part, [s].into_iter(), std::iter::empty());
            assert_eq!(digest(&before), digest(&after), "{part:?}");
        }
        assert_ne!(NEW_WORK_DIAG, NEW_WORK_OVERHAUL);
        assert_ne!(NEW_WORK_DIAG, NEW_WORK_KEYS);
        let none: [&str; 0] = [];
        assert_eq!(
            overhaul_digest([before.as_str()].into_iter(), none.into_iter()),
            overhaul_digest([after.as_str()].into_iter(), none.into_iter())
        );
    }

    #[test]
    fn a_part_takes_the_untagged_lines_and_its_own_tagged_ones() {
        let base = format!("fn f() {{}}\n{BEGIN}fn g() {{}}\n{END}");
        let digest = |s: &str, part| new_work_digest(part, [s].into_iter(), std::iter::empty());
        let untagged = with_new_work(&base, "", "let all = 1;");
        let trim = with_new_work(&base, NewWorkPart::LdsTrim.tag(), "let trim = 1;");
        let tune = with_new_work(&base, NewWorkPart::Tune.tag(), "let tune = 1;");
        for part in NewWorkPart::ALL {
            assert_ne!(digest(&base, part), digest(&untagged, part), "{part:?}");
        }
        assert_ne!(digest(&base, NewWorkPart::LdsTrim), digest(&trim, NewWorkPart::LdsTrim));
        assert_eq!(digest(&base, NewWorkPart::Tune), digest(&trim, NewWorkPart::Tune));
        assert_eq!(digest(&base, NewWorkPart::ConstLearn), digest(&trim, NewWorkPart::ConstLearn));
        assert_ne!(digest(&base, NewWorkPart::Tune), digest(&tune, NewWorkPart::Tune));
        assert_eq!(digest(&base, NewWorkPart::LdsTrim), digest(&tune, NewWorkPart::LdsTrim));
        // A part's own file, and the parts never share a digest.
        let own = new_work_digest(NewWorkPart::Tune, [base.as_str()].into_iter(), ["fn own() {}\n"].into_iter());
        assert_ne!(own, digest(&base, NewWorkPart::Tune));
        assert_ne!(digest(&base, NewWorkPart::Tune), digest(&base, NewWorkPart::ConstLearn));
    }

    #[test]
    fn a_feature_takes_the_regions_that_name_it_and_no_other() {
        let base = format!("fn f() {{}}\n{BEGIN}let x = local_body::feed();\n{END}{BEGIN}let amd = 1;\n{END}");
        let digest = |s: &str, f: Feature| feature_digest(f, [s].into_iter(), f.files().into_iter());
        let amd_edit = base.replace("let amd = 1;", "let amd = 2;");
        let hook_edit = base.replace("local_body::feed()", "local_body::feed2()");
        for f in Feature::ALL {
            assert_eq!(digest(&base, f), digest(&amd_edit, f), "{f:?}: an AMD-only edit");
        }
        assert_ne!(digest(&base, Feature::LocalWaveBody), digest(&hook_edit, Feature::LocalWaveBody));
        assert_eq!(digest(&base, Feature::WideTiles), digest(&hook_edit, Feature::WideTiles));
        assert_ne!(digest(&base, Feature::WideTiles), digest(&base, Feature::FullRes));
    }

    #[test]
    fn the_part_bits_are_the_layers_and_the_begin_line_takes_a_tag() {
        // (the wave-vote fold's bit, 32, the mesh one-site bit, 64, the zero-sign bit, 128, and the
        // half-alu bit, 16, are no layer part's: each has its own switch)
        assert_eq!(NewWorkPart::ALL.map(NewWorkPart::bit), [1, 4, 8, 32, 64, 128, 16]);
        assert_eq!(NewWorkPart::ALL.iter().fold(0, |a, p| a | p.bit()) & 0b10, 0, "bit 1 is the library's");
        assert_eq!(new_work_begin("// cmac-key:new-work-begin"), Some(None));
        assert_eq!(new_work_begin("// cmac-key:new-work-begin tune"), Some(Some("tune")));
        assert_eq!(new_work_begin("// cmac-key:new-work-beginx"), None);
        assert_eq!(new_work_begin("// cmac-key:sibling-begin"), None);
        assert_eq!(new_work_sources().len(), NEW_WORK_FILES.len());
    }

    /// Review of scale-2 (2026-12-27): a line in an overhaul region moves the overhaul's digest
    /// alone: not the stock code, the text without siblings, the sibling code, any part's digest
    /// or any feature's; an edit inside the region moves it again. The overhaul's own files too.
    #[test]
    fn an_overhaul_region_moves_the_overhaul_digest_alone() {
        let base = format!("fn f() -> u32 {{\n    1\n}}\n{BEGIN}fn hook() {{ local_body::go(); wide::go(); full_res::go(); }}\n{END}");
        let one = with_new_work(&base, NEW_WORK_OVERHAUL, "let pressure = transform::run(1);");
        let two = with_new_work(&base, NEW_WORK_OVERHAUL, "let pressure = transform::run(2);");
        let oh = |s: &str| overhaul_digest([s].into_iter(), std::iter::empty());
        assert_ne!(oh(&base), oh(&one), "a hook added");
        assert_ne!(oh(&one), oh(&two), "a hook edited");
        assert_ne!(
            overhaul_digest([one.as_str()].into_iter(), ["fn a() {}\n"].into_iter()),
            overhaul_digest([one.as_str()].into_iter(), ["fn b() {}\n"].into_iter()),
            "its own file"
        );
        for s in [&one, &two] {
            assert_eq!(code_of(&base), code_of(s));
            assert_eq!(stock_of(&base), stock_of(s));
            assert_eq!(sibling_digest([base.as_str()].into_iter()), sibling_digest([s.as_str()].into_iter()));
            for part in NewWorkPart::ALL {
                assert_ne!(part.tag(), NEW_WORK_OVERHAUL);
                let d = |x: &str| new_work_digest(part, [x].into_iter(), std::iter::empty());
                assert_eq!(d(&base), d(s), "{part:?}");
            }
            for feature in Feature::ALL {
                let own = feature.files();
                assert_eq!(
                    feature_digest(feature, [base.as_str()].into_iter(), own.into_iter()),
                    feature_digest(feature, [s.as_str()].into_iter(), own.into_iter()),
                    "{feature:?}"
                );
            }
        }
        // A part's own tagged line is not the overhaul's.
        let tune = with_new_work(&base, NewWorkPart::Tune.tag(), "let tune = 1;");
        assert_eq!(oh(&base), oh(&tune));
    }

    /// Review waves 0-2 [keys]: the keys' own lines (tag [`NEW_WORK_KEYS`]) are no part's, and
    /// no keyed source has an untagged new-work region today, so the file list, the switch words
    /// and these tests move no part's digest (an untagged region would move all of them, C2's
    /// global key too). A region shared by parts later may be untagged on purpose.
    #[test]
    fn the_keys_own_lines_move_no_part() {
        let base = format!("fn f() {{}}\n{BEGIN}fn g() {{}}\n{END}");
        let keys = with_new_work(&base, NEW_WORK_KEYS, "const FILES: &[&str] = &[\"const_spec.rs\"];");
        for part in NewWorkPart::ALL {
            assert_ne!(part.tag(), NEW_WORK_KEYS);
            let digest = |s: &str| new_work_digest(part, [s].into_iter(), std::iter::empty());
            assert_eq!(digest(&base), digest(&keys), "{part:?}");
        }
        for source in new_work_keyed() {
            let untagged = source.lines().filter(|l| new_work_begin(l.trim()) == Some(None)).count();
            assert_eq!(untagged, 0, "an untagged new-work region in a keyed source");
        }
        assert!(include_str!("lib.rs").lines().any(|l| new_work_begin(l.trim()) == Some(Some(NEW_WORK_KEYS))));
    }
}
// cmac-key:new-work-end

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
