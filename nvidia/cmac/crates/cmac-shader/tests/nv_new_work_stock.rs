//! 2026-12-23 (plan §0b, §2.1: T2 and T3). The learning-and-tuning work's translator code (the
//! lines between `// cmac-key:new-work-begin` and `// cmac-key:new-work-end`, and the files of
//! `cmac_shader::new_work_sources`) is invisible to every key an NVIDIA card makes while the
//! work's parts are off there, which they are until a tester turns them on:
//!
//! - the stock code (`code_of`) and the whole text without siblings are those of the sources with
//!   every new-work region taken out by this file's own parser (not `lib.rs`'s);
//! - the sibling code is the digest of the sibling lines without the new-work ones;
//! - with no part said, `emit::nv_new_work_key` and (on an NVIDIA host) `emit::amd_code_key` are
//!   `None`;
//! - the digests of the three per-program features an NVIDIA card's stock programs take (local
//!   wave bodies, wide tiles, full-resolution reflections: `cmac_shader::feature_code`) are the
//!   ones in `nv_new_work_stock/pinned.in`, taken at the commit that brought the marker in. With
//!   the player's programs (`CMAC_CORPUS_DXBC_DIR`), their rules and translations too.
//!
//! A later commit of the learning-and-tuning work that has to take the pinned lines again moved
//! NVIDIA keys: that is a bug in it, not a reason to take them again. The pinned lines move only
//! for an edit to a feature's own code or its hooks, which is meant to re-key its programs.
//!
//! Here, not in `src/`: `lib.rs` is among the sources.

use std::path::Path;

const BEGIN: &str = "// cmac-key:sibling-begin";
const END: &str = "// cmac-key:sibling-end";
const NEW_BEGIN: &str = "// cmac-key:new-work-begin";
const NEW_END: &str = "// cmac-key:new-work-end";

/// The rr_raw_stock programs and the three local wave body ones. (UNVERIFIED: two wide-tile
/// programs are to be added with the first corpus run; their table names them by code, not by
/// container hash.)
const PROGRAMS: [u64; 14] = [
    0xfd83_93c7_f4e0_e3da,
    0x0494_59e0_c78e_0d50,
    0x1127_6d0c_8bbe_180a,
    0x03e3_e267_83a5_799b,
    0xf0c9_1b4d_2578_f5bf,
    0x4031_c6c0_5fa7_ec48,
    0x1aa2_47ed_3653_b616,
    0x7188_3e40_620a_567a,
    0x3499_2f2b_65a7_89a5,
    0x6338_1c32_50b2_87fa,
    0xff6f_df23_ce0b_9048,
    0x0a5e_cfee_6b79_e13b,
    0xbc76_c37f_9fa3_672b,
    0x12b0_005a_30bc_18a9,
];

const CHILD: &str = "CMAC_NV_NEW_WORK_TEST_RUN";

fn is_new_begin(line: &str) -> bool {
    let t = line.trim();
    t == NEW_BEGIN || t.strip_prefix(NEW_BEGIN).is_some_and(|r| r.starts_with(' '))
}

/// `source` without its new-work regions, marker lines included.
fn without_new_work(source: &str) -> String {
    let mut inside = false;
    let mut text = String::new();
    for line in source.split_inclusive('\n') {
        inside |= is_new_begin(line);
        if !inside {
            text.push_str(line);
        }
        inside &= line.trim() != NEW_END;
    }
    text
}

/// `source` without its sibling regions (as `rr_raw_stock.rs` makes it).
fn without_siblings(source: &str) -> String {
    let mut inside = false;
    let mut text = String::new();
    for line in source.split_inclusive('\n') {
        inside |= line.trim() == BEGIN;
        if !inside {
            text.push_str(line);
        }
        inside &= line.trim() != END;
    }
    text
}

fn is_code(line: &str) -> bool {
    !line.trim().is_empty() && !line.trim_start().starts_with("//")
}

/// The sibling regions of `source` (code lines only, new-work lines left out), each a string.
fn sibling_regions(source: &str) -> Vec<String> {
    let mut regions = Vec::new();
    let mut inside = false;
    let mut current = String::new();
    for line in without_new_work(source).split_inclusive('\n') {
        if line.trim() == BEGIN {
            inside = true;
            current.clear();
            continue;
        }
        if inside && line.trim() == END {
            inside = false;
            regions.push(std::mem::take(&mut current));
            continue;
        }
        if inside && is_code(line) {
            current.push_str(line.trim_end());
            current.push('\n');
        }
    }
    regions
}

fn short(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex()[..16].to_owned()
}

fn shader_cache() -> String {
    let cache = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cmac-gpu/src/shader_cache.rs");
    std::fs::read_to_string(cache).unwrap()
}

/// T2 (1, 2): the stock code, the text without siblings and the sibling code leave the
/// new-work lines out.
#[test]
fn new_work_lines_are_in_no_stock_text_and_not_in_the_sibling_code() {
    let cache = shader_cache();
    let keyed = cmac_shader::sources().iter().chain(cmac_shader::scoped_sources()).copied().chain([cache.as_str()]);
    for (i, source) in keyed.enumerate() {
        let stripped = without_new_work(source);
        assert_eq!(cmac_shader::code_of(source), cmac_shader::code_of(&stripped), "source {i}");
        assert_eq!(without_siblings(source), without_siblings(&stripped), "source {i}");
    }
    // The sibling code by this file's parser: the sibling lines of the sources and of the
    // sibling sources, without the new-work ones, comments and blank lines.
    let mut hash = blake3::Hasher::new();
    for source in cmac_shader::sources().iter().chain(cmac_shader::sibling_sources()) {
        let code: String = sibling_regions(source).concat();
        hash.update(&(code.len() as u64).to_le_bytes());
        hash.update(code.as_bytes());
    }
    assert_eq!(hash.finalize().as_bytes(), cmac_shader::sibling_code());
}

/// T3: every new-work region lies inside a sibling region, is closed there and holds no other.
#[test]
fn every_new_work_region_lies_inside_a_sibling_region() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let mut texts: Vec<(String, String)> =
        files.iter().map(|p| (p.display().to_string(), std::fs::read_to_string(p).unwrap())).collect();
    texts.push(("shader_cache.rs".into(), shader_cache()));
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cmac-gpu/src/pipeline/manifest.rs");
    texts.push(("manifest.rs".into(), std::fs::read_to_string(manifest).unwrap()));
    for (name, text) in &texts {
        let (mut sibling, mut new_work) = (false, false);
        for (n, line) in text.lines().enumerate() {
            let t = line.trim();
            let at = format!("{name}:{}", n + 1);
            if t == BEGIN {
                assert!(!sibling, "{at}: a sibling region inside another");
                sibling = true;
            } else if t == END {
                assert!(sibling, "{at}: a sibling end with none open");
                assert!(!new_work, "{at}: a sibling region ends inside a new-work region");
                sibling = false;
            } else if is_new_begin(line) {
                assert!(sibling, "{at}: a new-work region outside a sibling region");
                assert!(!new_work, "{at}: a new-work region inside another");
                new_work = true;
            } else if t == NEW_END {
                assert!(new_work, "{at}: a new-work end with none open");
                new_work = false;
            } else if t.starts_with("// cmac-key:new-work") {
                panic!("{at}: not a new-work marker: {t}");
            }
        }
        assert!(!new_work, "{name}: a new-work region left open");
    }
    // The work's own files are whole new-work regions in sibling ones (the scan above covers them).
    for source in cmac_shader::new_work_sources() {
        let code: Vec<&str> = source.lines().map(str::trim).filter(|l| l.starts_with("// cmac-key:")).collect();
        assert_eq!(code.first().copied(), Some(BEGIN));
        assert!(code.get(1).is_some_and(|l| is_new_begin(l)));
        assert_eq!(code.last().copied(), Some(END));
    }
}

/// The name of the function a line declares, if it declares one.
fn fn_name(line: &str) -> Option<String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let at = words.iter().position(|w| *w == "fn")?;
    let lead = |w: &&str| w.starts_with("pub") || w.starts_with("crate::") || ["const", "unsafe"].contains(w);
    if !words[..at].iter().all(lead) {
        return None;
    }
    let name = words.get(at + 1)?.split(|c: char| !(c.is_alphanumeric() || c == '_')).next()?;
    (!name.is_empty()).then(|| name.to_owned())
}

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// A hook into a feature names it, so its digest takes it: a sibling region of a keyed source
/// that calls one of the feature's own functions holds one of its words. Names as common as
/// `get` or `feed` are left out: the feature's own ones are called through its module's path
/// (`wide::feed`, `full_res::replace`), which names it.
/// Function names too common to tell a hook by (see [`every_hook_into_a_feature_names_it`]).
const GENERIC: &[&str] = &["all", "apply", "body", "feed", "fields", "get", "old_fields", "old_word", "replace", "rules_of", "run", "word"];

#[test]
fn every_hook_into_a_feature_names_it() {
    let lib = include_str!("../src/lib.rs");
    for feature in cmac_shader::Feature::ALL {
        let names: Vec<String> = feature
            .files()
            .iter()
            .flat_map(|f| f.lines())
            .filter_map(fn_name)
            .filter(|n| !GENERIC.contains(&n.as_str()))
            .collect();
        assert!(!names.is_empty(), "{feature:?}");
        for source in cmac_shader::sources().iter().filter(|s| **s != lib) {
            for region in sibling_regions(source) {
                let calls = names.iter().any(|n| region.contains(&format!(".{n}(")) || region.contains(&format!("::{n}(")));
                if calls {
                    assert!(feature.words().iter().any(|w| region.contains(w)), "{feature:?}: a hook that does not name it:\n{region}");
                }
            }
        }
    }
}

/// T2 (3, 4) and the pin: in a process of its own with no `CMAC_` switch, an NVIDIA host.
#[test]
fn an_nvidia_cards_keys_do_not_see_the_new_work() {
    if std::env::var(CHILD).is_ok() {
        return lines_of();
    }
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy();
        if name.starts_with("CMAC_") && name != "CMAC_CORPUS_DXBC_DIR" {
            child.env_remove(&*name);
        }
    }
    let test = "an_nvidia_cards_keys_do_not_see_the_new_work";
    let out = child.env(CHILD, "1").args(["--exact", test, "--nocapture"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("LINE ")).collect();
    if std::env::var("CMAC_KEY_BASELINE_PRINT").as_deref() == Ok("1") {
        for line in &lines {
            println!("{line}");
        }
        return;
    }
    // The program lines count once the corpus is here and they are pinned.
    let pinned: Vec<&str> =
        include_str!("nv_new_work_stock/pinned.in").lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')).collect();
    let programs = pinned.iter().any(|l| l.starts_with("program ")) && std::env::var_os("CMAC_CORPUS_DXBC_DIR").is_some();
    let keep = |l: &&str| programs || !l.starts_with("program ");
    let now: Vec<&str> = lines.into_iter().filter(keep).collect();
    let pinned: Vec<&str> = pinned.into_iter().filter(keep).collect();
    assert_eq!(now, pinned);
}

fn lines_of() {
    use cmac_shader::emit;
    emit::set_host_nvidia(true);
    emit::set_host_max_wave(32);
    assert_eq!(emit::new_work_bits(), 0);
    assert_eq!(emit::nv_new_work_key(), None);
    assert_eq!(emit::amd_code_key(), None);
    println!();
    for feature in cmac_shader::Feature::ALL {
        println!("LINE feature {feature:?} {}", short(cmac_shader::feature_code(feature)));
    }
    let Some(dir) = std::env::var_os("CMAC_CORPUS_DXBC_DIR") else { return };
    for hash in PROGRAMS {
        let Ok(bytes) = std::fs::read(Path::new(&dir).join(format!("{hash:016x}.dxbc"))) else {
            println!("LINE program {hash:016x} missing");
            continue;
        };
        let rules = short(&emit::rules_for(&bytes));
        let made = short(format!("{:?}", emit::translate(&bytes).unwrap()).as_bytes());
        println!("LINE program {hash:016x} rules {rules} translation {made}");
    }
}
