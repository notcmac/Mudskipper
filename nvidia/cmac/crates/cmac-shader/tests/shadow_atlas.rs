//! Issue #2806: the shadow-mask atlas of the constant-cost local shadows is
//! written and read as `round(63 sqrt(v)) << 2 | min(class, 3)` by every
//! program of it, so that the tiled lighting's byte / 255 reads the
//! visibility. The translated writers' rules store the value above the class,
//! and no replacement of the atlas keeps the console's `class << 6 | value`
//! in its build for the layer's layout.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, its port of
//! larpcity/larp #3096 by eipastel (2026-12-10). Ours on top: the
//! replacements hold both layouts (`#ifdef CMAC_SHADOW_ATLAS_PACKED`), so the
//! shaders' test reads each build's lines, and the console's build must keep
//! the console's layout whole (`CMAC_SHADOW_ATLAS=console`).
//!
//! Here, not in `src/`: `emit/by_hash.rs` is among `cmac_shader::sources`, and
//! a test added to it would change the key of every kept translation. The rules
//! are read from the text of `emit/by_hash/code.rs`, whose table is the
//! crate's own.

use std::path::Path;

/// The words of every rule of `code.rs` whose `fnv` is `fnv`, in table order.
fn rule_words(fnv: &str) -> Vec<u32> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/emit/by_hash/code.rs");
    let text = std::fs::read_to_string(path).unwrap();
    let mut words = Vec::new();
    for rule in text.split("Code {").skip(1) {
        if !rule.contains(&format!("fnv: {fnv},")) {
            continue;
        }
        let list = rule.split("words: &[").nth(1).unwrap();
        // Up to the list's `]`, past the comments (which name registers as `s[36:37]`).
        for line in list.lines().map(|l| l.split("//").next().unwrap().trim()) {
            let (line, end) = match line.split_once(']') {
                Some((line, _)) => (line, true),
                None => (line, false),
            };
            for word in line.split(',').map(str::trim).filter(|w| !w.is_empty()) {
                let hex = word.trim_start_matches("0x").replace('_', "");
                words.push(u32::from_str_radix(&hex, 16).unwrap());
            }
            if end {
                break;
            }
        }
    }
    assert!(!words.is_empty(), "no rule with fnv {fnv}");
    words
}

/// `words` in SP3 syntax.
fn text(words: &[u32]) -> Vec<String> {
    let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    bytes.extend(0xBF81_0000u32.to_le_bytes()); // s_endpgm, so the decoder ends there
    let insts = cmac_shader::gfx10::decode(&bytes).unwrap();
    insts[..insts.len() - 1]
        .iter()
        .map(|i| i.text(false))
        .collect()
}

#[test]
fn translated_writers_keep_the_visibility_in_the_high_bits() {
    // e6ac855a4cddb16d (the checkerboard trace) shifts the value it
    // stores with class 0 and puts the value above the class in the one it
    // encodes.
    assert_eq!(
        text(&rule_words("0x342a_9848_c7dc_1377")),
        [
            "s_and_b32 s39, s80, exec_lo",
            "s_mov_b32 s36, exec_lo",
            "v_fma_f32 v9, lit(0x427c0000), v9, 0.5",
            "v_cvt_u32_f32 v5, v9",
            "v_lshlrev_b32 v5, 2, v5",
            "v_lshl_or_b32 v6, v6, 2, v7",
        ]
    );
    // The checkerboard rule merges two `s_and_b32`: the title's words it
    // replaces decode as s0 = s80 & exec_lo, s36 = exec_lo, s39 = exec_lo & s0,
    // so s39 (and SCC, s39 != 0) is s80 & exec_lo, what the merged one computes.
    assert_eq!(
        text(&[0x8700_7E50, 0xBEA4_037E, 0x8727_007E]),
        [
            "s_and_b32 s0, s80, exec_lo",
            "s_mov_b32 s36, exec_lo",
            "s_and_b32 s39, exec_lo, s0",
        ]
    );
    // eb9a057a81d18c42 (the full-resolution trace) shifts the value it stores
    // with class 0, with the exec save it drops read from the one it keeps.
    assert_eq!(
        text(&rule_words("0x40c3_10aa_bce1_82f4")),
        [
            "s_mov_b64 s[36:37], exec",
            "v_fma_f32 v5, lit(0x427c0000), v5, 0.5",
            "v_cvt_u32_f32 v5, v5",
            "v_lshlrev_b32 v5, 2, v5",
            "s_mov_b64 exec, s[36:37]",
        ]
    );
}

/// The code lines of `text` as dxc compiles them with `CMAC_SHADOW_ATLAS_PACKED`
/// defined (`packed`) or not, and with `CMAC_LDS_TRIM` (the AMD build of 2.2.1,
/// `lds`) or not: the blocks of the two resolved, comment lines left out. (The
/// blocks do not nest, and the files have no other conditional.)
fn build_lines(text: &str, packed: bool, lds: bool) -> Vec<&str> {
    let mut lines = Vec::new();
    // None: outside a block; Some((taken, first)): whether the lines of the branch
    // it is in are compiled, and whether that is the one before `#else`.
    let mut branch: Option<(bool, bool)> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("#if") {
            assert_eq!(branch, None, "a nested block");
            // (The trimmed build is one of the layer's layout only: the files say so themselves.)
            let taken = if trimmed.starts_with("#ifdef CMAC_SHADOW_ATLAS_PACKED") {
                packed || lds
            } else if trimmed.starts_with("#ifdef CMAC_LDS_TRIM") {
                lds
            } else if trimmed.starts_with("#if defined(CMAC_LDS_TRIM) && !defined(CMAC_SHADOW_ATLAS_PACKED)") {
                lds && !packed
            } else {
                panic!("a conditional this test does not know: {trimmed}");
            };
            branch = Some((taken, true));
        } else if trimmed.starts_with("#else") {
            let Some((taken, true)) = branch else {
                panic!("#else outside a block")
            };
            branch = Some((!taken, false));
        } else if trimmed.starts_with("#endif") {
            assert!(branch.is_some(), "#endif outside a block");
            branch = None;
        } else if branch.is_none_or(|(taken, _)| taken) && !trimmed.starts_with("//") {
            lines.push(line);
        }
    }
    assert_eq!(branch, None, "an open block at the end");
    lines
}

#[test]
fn replacements_keep_the_visibility_in_the_high_bits() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    for hash in [
        "96ccb14ef981fd85",
        "0e64f14fae060d04",
        "002e93a6cc2aa355",
        "07c93bfb77fecebb",
        "dbdbf36298727135",
        "b1eb5db361c10621",
        "c07823591d4c66c0",
    ] {
        let text = std::fs::read_to_string(dir.join(format!("{hash}.compute.hlsl"))).unwrap();
        // The build for the layer's layout, and the AMD one of it: every store shifts the
        // value above the class, and no read takes the class from bit 6.
        let mut stores = 0;
        for lds in [false, true] {
            let code = build_lines(&text, true, lds);
            stores = code.iter().filter(|l| l.contains("mad(63.0f")).count();
            let ours = code
                .iter()
                .filter(|l| l.contains("mad(63.0f") && l.contains("<< 2u) |"))
                .count();
            assert!(
                stores > 0 && stores == ours,
                "{hash}, lds {lds}: {ours} of {stores} stores ours"
            );
            let class_at_6 = code.iter().any(|l| l.contains(">> 6u) & 3u"));
            assert!(!class_at_6, "{hash}, lds {lds} reads the class at bit 6");
        }
        // The console's build: the same stores, none of them shifted (the two layouts never
        // mix in one build).
        let console = build_lines(&text, false, false);
        let console_stores = console.iter().filter(|l| l.contains("mad(63.0f")).count();
        let shifted = console
            .iter()
            .filter(|l| l.contains("mad(63.0f") && l.contains("<< 2u) |"))
            .count();
        assert!(
            console_stores == stores && shifted == 0,
            "{hash}: the console's build has {shifted} of {console_stores} stores shifted"
        );
    }
}
