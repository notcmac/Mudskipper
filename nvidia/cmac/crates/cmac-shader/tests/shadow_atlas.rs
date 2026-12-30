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
fn rule_words(fnv: &str) -> Vec<Vec<u32>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/emit/by_hash/code.rs");
    let text = std::fs::read_to_string(path).unwrap();
    let mut rules = Vec::new();
    for rule in text.split("Code {").skip(1) {
        if !rule.contains(&format!("fnv: {fnv},")) {
            continue;
        }
        let mut words = Vec::new();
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
        rules.push(words);
    }
    assert_eq!(rules.len(), 4, "the rules with fnv {fnv}");
    rules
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
        text(&rule_words("0x342a_9848_c7dc_1377")[..2].concat()),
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
        text(&rule_words("0x40c3_10aa_bce1_82f4")[..2].concat()),
        [
            "s_mov_b64 s[36:37], exec",
            "v_fma_f32 v5, lit(0x427c0000), v5, 0.5",
            "v_cvt_u32_f32 v5, v5",
            "v_lshlrev_b32 v5, 2, v5",
            "s_mov_b64 exec, s[36:37]",
        ]
    );
}

/// The conversion of the byte in `byte`, with three registers of its own (`t[0]` to `t[2]`), in SP3 syntax.
fn conversion(byte: &str, t: [&str; 3]) -> Vec<String> {
    let [u, some, dim] = t;
    vec![
        format!("v_lshrrev_b32 {u}, 2, {byte}"),
        format!("v_mul_u32_u24 {u}, {u}, {u}"),
        format!("v_cvt_f32_u32 {u}, {u}"),
        format!("v_fma_f32 {u}, lit(0x3d839581), {u}, 1.0"),
        format!("v_cvt_u32_f32 {u}, {u}"),
        format!("v_and_b32 {dim}, lit(0x000000fe), {u}"),
        format!("v_bfi_b32 {some}, 3, 1, {u}"),
        format!("v_add_nc_u32 {u}, -1, {u}"),
        // (As 32 lanes read it: the program of 64 has all of VCC here.)
        format!("v_cmp_ne_u32 vcc_lo, 0, {dim}"),
        format!("v_cndmask_b32 {byte}, {u}, {some}, vcc_lo"),
    ]
}

/// What [`conversion`] makes of a packed byte.
fn converted(p: u32) -> u32 {
    let q = p >> 2;
    let u = f32::from_bits(0x3d83_9581).mul_add((q * q) as f32, 1.0) as u32;
    if u & 0xfe != 0 { u & !3 | 1 } else { u - 1 }
}

/// The two translated writers give the lighting's atlas the visibility over 255, the ends as a tile of one value
/// reads, and the rest as class 0; the denoisers' atlas, stored before it, keeps the packed byte.
#[test]
fn translated_writers_give_the_lighting_its_own_byte() {
    let full = rule_words("0x40c3_10aa_bce1_82f4");
    assert_eq!(full[2], [0xBF82_0000 | (0x7328 - 0x6410) / 4]);
    let mut want = vec!["s_waitcnt lgkmcnt(0)".to_owned()];
    want.extend(conversion("v5", ["v6", "v7", "v8"]));
    // (Without the last word: the decoder takes no branch out of what it is given.)
    let made = text(&full[3][..full[3].len() - 1]);
    assert_eq!(made[..want.len()], want);
    // (Then the title's own store, moved whole, and back to the program's end.)
    assert_eq!(full[3][full[3].len() - 3..], [0xF020_1F08, 0x0002_0509, 0xBF82_0000 | (0x1_0000 - (0x7370 - 0x6418) / 4)]);
    assert_eq!(made.len(), want.len() + 1);

    let half = rule_words("0x342a_9848_c7dc_1377");
    assert_eq!(half[2][1..6], [0xF020_1F08, 0x0002_040D, 0xF020_1F0A, 0x0002_080C, 0xE]);
    assert_eq!(half[2][6..], [0xBF82_0000 | (0x7fec - 0x70c0) / 4]);
    let mut want = conversion("v4", ["v5", "v6", "v7"]);
    want.extend(conversion("v8", ["v9", "v10", "v11"]));
    let end = half[3].len() - 6;
    assert_eq!(text(&half[3][..end]), want);
    assert_eq!(half[3][end..end + 5], [0xF020_1F08, 0x0000_040D, 0xF020_1F0A, 0x0000_080C, 0xE]);
    assert_eq!(half[3][end + 5..], [0xBF82_0000 | (0x1_0000 - (0x8074 - 0x70d0) / 4)]);

    for p in 0..256u32 {
        let (b, v) = (converted(p), ((p >> 2) as f32 / 63.0).powi(2));
        assert!((b as f32 - 255.0 * v).abs() <= 2.01, "{p}: {b}");
        // No tile edge at the ends, and class 0 between them.
        match b {
            // (Under a quarter of 1 % of the light.)
            0 => assert!(p < 16, "{p}"),
            255 => assert!(p >= 252, "{p}"),
            _ => assert_eq!(b & 3, 1, "{p}: {b}"),
        }
    }
    assert_eq!([0, 252].map(converted), [0, 255]);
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

/// `lit_byte` of `shaders/replace/shadow_atlas_byte.hlsli`.
fn lit_byte(p: u32) -> u32 {
    const ONE: u32 = 63 * 63;
    let (q, k) = (p >> 2 & 63, p & 3);
    let n = q * q * 255;
    match k {
        0 => 4 * ((n + ONE) / (4 * ONE)).min(63) + 1,
        1 if n >= 7 * ONE => 8 * ((n + ONE) / (8 * ONE)).min(31) + 3,
        _ if q == 63 => 255,
        _ => 2 * ((n + ONE) / (2 * ONE)),
    }
}

/// `packed_byte` of `shaders/replace/shadow_atlas_byte.hlsli`.
fn packed_byte(b: u32) -> u32 {
    let young = b & 1 != 0 && b != 255;
    let k = match b {
        _ if !young => 3,
        _ if b & 3 == 1 => 0,
        _ => 1,
    };
    let q = match b {
        1 => 0,
        _ if young && b >= 247 => 63,
        _ => (63.0 * (b as f32 / 255.0).sqrt() + 0.5) as u32,
    };
    q << 2 | k
}

/// The atlas the lighting reads holds `byte / 255`, near enough that no tile edge
/// shows, and the next frame's tracers get back the visibility and the class they
/// tell apart (they count `min(3, 1 + class)` next, so 2 and 3 are one).
#[test]
fn the_lighting_byte_is_linear_and_keeps_the_history() {
    for p in 0..256u32 {
        let (q, class) = (p >> 2, p & 3);
        let v = (q as f32 / 63.0).powi(2);
        let b = lit_byte(p);
        assert!(b < 256, "{p}: {b}");
        let off = (b as f32 / 255.0 - v).abs();
        assert!(off <= [0.008, 0.016, 0.004, 0.004][class as usize], "{p}: reads {off} off");
        let again = packed_byte(b);
        assert!(again < 256, "{p}: {again}");
        let back = ((again >> 2) as f32 / 63.0).powi(2);
        let off = (back - v).abs();
        assert!(off <= [0.014, 0.032, 0.007, 0.007][class as usize], "{p}: comes back {off} off");
        let class_back = match class {
            0 => 0,
            1 if v * 255.0 >= 7.0 => 1,
            _ => 3,
        };
        assert_eq!(again & 3, class_back, "{p}");
    }
    // Full shadow reads as a tile of one value reads (0), class 0 one step above; full light as 1.
    assert_eq!([0, 1, 2, 3].map(lit_byte), [1, 0, 0, 0]);
    assert_eq!([252, 253, 254, 255].map(lit_byte), [253, 251, 255, 255]);
}

/// The seven replacements give the lighting's atlas `lit_byte` and read their history
/// through `packed_byte`; the denoisers' atlas keeps the packed byte. All or none.
#[test]
fn replacements_give_the_lighting_its_own_byte() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    // (The last is the number that holds the address of table 1 in the tracer.)
    for (hash, stores, reads, table) in [
        ("96ccb14ef981fd85", 4, 8, "_118"),
        ("0e64f14fae060d04", 4, 4, "_118"),
        ("002e93a6cc2aa355", 2, 2, "_108"),
        ("07c93bfb77fecebb", 1, 1, "_116"),
        ("dbdbf36298727135", 2, 2, "_106"),
        ("b1eb5db361c10621", 2, 0, "none"),
        ("c07823591d4c66c0", 2, 0, "none"),
    ] {
        let text = std::fs::read_to_string(dir.join(format!("{hash}.compute.hlsl"))).unwrap();
        let at = |needle: &str| text.lines().position(|l| l == format!("#include \"{needle}\""));
        let byte = at("shadow_atlas_byte.hlsli").unwrap_or_else(|| panic!("{hash}: no byte file"));
        // The rev 9 build defines the layout in trace_shadow_rays.hlsli: the byte comes after it.
        assert!(at("trace_shadow_rays.hlsli").is_none_or(|trace| trace < byte), "{hash}");
        for lds in [false, true] {
            let code = build_lines(&text, true, lds).join("\n");
            assert_eq!(code.matches("lit_byte(").count(), stores, "{hash}, lds {lds}: stores");
            assert_eq!(code.matches("packed_byte(").count(), reads, "{hash}, lds {lds}: reads");
        }
        // Each tracer reads its history at +0xe0 of table 1, and at no place but those above.
        let history = format!("({table} + 224u) >> 5u");
        assert_eq!(text.matches(&history).count(), reads, "{hash}: history reads");
    }
    // Both builds of the byte file: the packed one converts, the console's gives back its argument.
    let byte = std::fs::read_to_string(dir.join("shadow_atlas_byte.hlsli")).unwrap();
    let console = build_lines(&byte, false, false);
    assert_eq!(console.iter().filter(|l| l.trim_start().starts_with("return")).count(), 2);
    assert!(console.contains(&"    return p;") && console.contains(&"    return b;"));
    let packed = build_lines(&byte, true, false).join("\n");
    assert!(packed.contains("return q == 63u ? 255u : 2u * ((n + one) / (2u * one));"));
    assert!(packed.contains("return (q << 2u) | k;"));
}

/// The code lines of `comp_main` of a replacement, trimmed, each with the depth of the braces it stands in.
fn body(text: &str) -> Vec<(usize, &str)> {
    let start = text.find("void comp_main()").expect("comp_main");
    let mut depth = 0;
    let mut lines = Vec::new();
    for line in text[start..].lines().skip(1) {
        let code = line.split("//").next().unwrap().trim();
        depth -= code.matches('}').count();
        if !code.is_empty() {
            lines.push((depth, code));
        }
        depth += code.matches('{').count();
        if depth == 0 {
            return lines;
        }
    }
    panic!("comp_main has no end");
}

const WAIT: &str = "GroupMemoryBarrierWithGroupSync();";

/// The lanes of a group wait for each other between a write of the tile's figures and another
/// lane's read or write of them, at places every lane of the group comes to.
#[test]
fn the_tile_figures_are_whole_before_another_lane_reads_them() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    let read = |hash: &str| std::fs::read_to_string(dir.join(format!("{hash}.compute.hlsl"))).unwrap();
    for (hash, mac) in [("0e64f14fae060d04", "LDS_91("), ("96ccb14ef981fd85", "LDS_92(")] {
        let text = read(hash);
        let lines = body(&text);
        // What the program does with the figures, in order, up to the tile's entry: a clear (c), an atomic
        // (a), a read (r) or a wait (|), one letter for several of a kind.
        let mut order = String::new();
        for (depth, line) in &lines {
            let letter = match line {
                l if *l == WAIT => {
                    // The function's one branch around it is on a constant of the pass.
                    assert_eq!(*depth, 2, "{hash}: a wait not every lane may come to");
                    '|'
                }
                l if l.starts_with("Interlocked") && l.contains(mac) => 'a',
                l if l.starts_with(mac) => 'c',
                l if l.contains(mac) => 'r',
                _ => continue,
            };
            if !order.ends_with(letter) {
                order.push(letter);
            }
        }
        // (The last two: the entry's store and its read, which goes through the leader.)
        assert_eq!(order, "c|a|r|c|a|rcr", "{hash}");
        assert_eq!(lines.iter().filter(|(_, l)| l.starts_with("if (!(_142 == 1u))")).count(), 1, "{hash}");
    }
    // Low's: the entry and the traced depths, then the halves cleared since.
    let text = read("559d9f0184e15fe3");
    let lines = body(&text);
    let waits: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].1 == WAIT).collect();
    let [entry, halves] = waits[..] else { panic!("{} waits", waits.len()) };
    assert_eq!((lines[entry].0, lines[entry + 1].1), (1, "uint _5692 = _67[0u];"));
    assert_eq!((lines[entry + 2].0, lines[entry + 2].1), (1, "if (!(256u > _5692))"));
    assert_eq!((lines[halves].0, lines[halves - 1].1), (2, "InterlockedOr(_67[_5846], 0u << _5849, _5854);"));
    assert!(!lines[..halves].iter().any(|(_, l)| l.starts_with("return")), "a lane that never comes");
    assert!(!lines[entry..].iter().any(|(_, l)| l.starts_with("_67[0u] =")), "the entry changes after the wait");
}

/// The two full-resolution tracers run the console's wave of 64 lanes as two of 32: a figure of the
/// tile is made of both halves', which meet at places every lane of the group comes to.
#[test]
fn a_tile_is_judged_by_all_its_pixels() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    for (hash, depth, waits, figures) in [
        ("07c93bfb77fecebb", 2, 9, &["_13684", "_14803", "_14818", "_14819", "_14820", "_14821", "_14836"][..]),
        ("4e816e1ef600ddcf", 1, 8, &["_6215", "_6321", "_6329", "_6334"][..]),
    ] {
        let text = std::fs::read_to_string(dir.join(format!("{hash}.compute.hlsl"))).unwrap();
        let lines = body(&text);
        for figure in figures {
            let made: Vec<&str> = lines
                .iter()
                .map(|&(_, l)| l)
                .filter(|l| ["uint", "float", "bool"].iter().any(|t| l.starts_with(&format!("{t} {figure} = "))))
                .collect();
            let [made] = made[..] else { panic!("{hash}: {figure}: {made:?}") };
            assert!(made.contains("_wave_pair[0][") && made.contains("_wave_pair[1]["), "{hash}: {made}");
        }
        // No wait where a lane may not come: each is at the depth of the ones the program has always had.
        let at: Vec<usize> = lines.iter().filter(|(_, l)| *l == WAIT).map(|&(d, _)| d).collect();
        assert_eq!(at.len(), waits, "{hash}");
        assert!(at.iter().all(|&d| d <= depth), "{hash}: {at:?}");
        // Between a write of the pair and a read of it there is a wait.
        let mut wrote = false;
        for (_, line) in &lines {
            if *line == WAIT {
                wrote = false;
            } else if line.starts_with("_wave_pair[") {
                wrote = true;
            } else if line.contains("_wave_pair[") {
                assert!(!wrote, "{hash}: {line}");
            }
        }
    }
}

/// Every lane takes the tile's entry from the lane that wrote it.
#[test]
fn the_tile_entry_comes_from_the_lane_that_wrote_it() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    for (hash, read, uses) in [
        ("0e64f14fae060d04", "uint tile_entry = shadow_rays_tile_entry(LDS_91(_19578), _261 << 3u);", 2),
        ("96ccb14ef981fd85", "uint tile_entry = shadow_rays_tile_entry(LDS_92(_22651), _237 << 3u);", 2),
        ("002e93a6cc2aa355", "uint tile_entry = shadow_rays_tile_entry(LDS_79(512u), 0u);", 2),
        ("dbdbf36298727135", "uint tile_entry = shadow_rays_tile_entry(LDS_77(512u), 0u);", 2),
    ] {
        let text = std::fs::read_to_string(dir.join(format!("{hash}.compute.hlsl"))).unwrap();
        let lines = body(&text);
        let at = lines.iter().position(|(_, l)| *l == read).unwrap_or_else(|| panic!("{hash}: no read"));
        let mac = &read[read.find("LDS_").unwrap()..][..7];
        let rest = &lines[at + 1..];
        assert_eq!(rest.iter().filter(|(_, l)| l.contains("tile_entry")).count(), uses, "{hash}");
        assert!(!rest.iter().any(|(_, l)| l.contains(mac)), "{hash}: group memory read past the entry");
    }
}
