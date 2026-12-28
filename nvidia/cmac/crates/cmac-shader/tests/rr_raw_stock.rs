//! CMAC, 2026-12-22. The stock translations of the five programs that have a Beer RR sibling
//! (`emit::RR_RAW`), their rules, and all the source code every kept translation is keyed by are
//! those of the build before the siblings came: the lines of `rr_raw_stock/pinned.in` were taken
//! by this same file in a copy of that build ("test build 2"), which knows no sibling. With
//! `rr_raw_siblings.rs`, which makes the siblings between two stock translations, it is the
//! proof that a sibling is an entry more and never one in the place of another.
//!
//! `key_baseline.rs` holds the code hashed with every later switch off; here it is what is
//! hashed with one of them on, as in every profile that promotes bindings.
//!
//! (2026-12-28: three programs taken anew. Their rules were changed on purpose on 25 and 26
//! December: soft light forgets sooner on what moves, `34992f2b65a789a5`, and the reflections'
//! filter shoots twice the rays, `63381c3250b287fa` and `ff6fdf23ce0b9048`.)
//!
//! The programs are the player's own (`larp-shader`'s `tests/title_corpus.rs`); without them
//! only the source code is checked.

use std::path::Path;

/// The settings the lines are made with: none, and the launcher's default profile's for the
/// translator (this tree's own; the other one's are `larp-shader`'s `tests/rr_raw_stock.rs`).
const RUNS: [(&str, &[&str]); 2] = [
    ("plain", &[]),
    ("promoted", &["CMAC_PROMOTE_BINDINGS", "CMAC_PROMOTE_CBV_ROWS", "CMAC_PROMOTE_TABLE_SRVS"]),
];

const PROGRAMS: [u64; 11] = [
    0xfd83_93c7_f4e0_e3da,
    0x0494_59e0_c78e_0d50,
    0x1127_6d0c_8bbe_180a,
    0x03e3_e267_83a5_799b,
    0xf0c9_1b4d_2578_f5bf,
    // The opaque resolve and a program of no concern here: stock with and without Beer RR.
    0x4031_c6c0_5fa7_ec48,
    0x1aa2_47ed_3653_b616,
    // Those with a form for reflections at the screen's resolution (`emit::FULL_RES`).
    0x7188_3e40_620a_567a,
    0x3499_2f2b_65a7_89a5,
    0x6338_1c32_50b2_87fa,
    0xff6f_df23_ce0b_9048,
];

const CHILD: &str = "CMAC_RR_RAW_TEST_RUN";

/// A process of its own for each run: the switches are read once.
#[test]
fn stock_translations_their_rules_and_the_keyed_code_are_those_before_the_siblings() {
    if let Ok(run) = std::env::var(CHILD) {
        return lines_of(&run);
    }
    let corpus = std::env::var_os("CMAC_CORPUS_DXBC_DIR");
    assert!(
        corpus.is_some() || std::env::var("CMAC_RR_RAW_REQUIRE").as_deref() != Ok("1"),
        "CMAC_RR_RAW_REQUIRE=1 without CMAC_CORPUS_DXBC_DIR"
    );
    let mut lines = Vec::new();
    for (run, switches) in RUNS {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if name.starts_with("CMAC_") && name != "CMAC_CORPUS_DXBC_DIR" {
                child.env_remove(&*name);
            }
        }
        for name in switches {
            child.env(name, "1");
        }
        let test = "stock_translations_their_rules_and_the_keyed_code_are_those_before_the_siblings";
        let out = child.env(CHILD, run).args(["--exact", test, "--nocapture"]).output().unwrap();
        assert!(out.status.success(), "{run}: {}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8(out.stdout).unwrap();
        lines.extend(text.lines().filter_map(|l| l.strip_prefix("LINE ").map(str::to_owned)));
    }
    if std::env::var("CMAC_KEY_BASELINE_PRINT").as_deref() == Ok("1") {
        for line in &lines {
            println!("{line}");
        }
        return;
    }
    let translated = |l: &&str| corpus.is_some() || !l.contains(" program ");
    let pinned: Vec<&str> = include_str!("rr_raw_stock/pinned.in").lines().filter(translated).collect();
    assert_eq!(lines.len(), pinned.len());
    for (now, before) in lines.iter().zip(pinned) {
        assert_eq!(now, before);
    }
}

fn short(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex()[..16].to_owned()
}

/// `cmac_shader::stock_of`, which the build before the siblings has not.
fn without_siblings(source: &str) -> String {
    let mut inside = false;
    let mut text = String::new();
    for line in source.split_inclusive('\n') {
        inside |= line.trim() == "// cmac-key:sibling-begin";
        if !inside {
            text.push_str(line);
        }
        inside &= line.trim() != "// cmac-key:sibling-end";
    }
    text
}

fn lines_of(run: &str) {
    use cmac_shader::emit;
    let cache = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cmac-gpu/src/shader_cache.rs");
    let cache = std::fs::read_to_string(cache).unwrap();
    let sources = cmac_shader::sources().iter().chain(cmac_shader::scoped_sources()).copied().chain([&*cache]);
    println!();
    for (i, source) in sources.enumerate() {
        // (And the whole text, which the compiler guard's memory goes by.)
        let text = short(without_siblings(source).as_bytes());
        println!("LINE {run} source {i} {} text {text}", short(cmac_shader::code_of(source).as_bytes()));
    }
    println!("LINE {run} later {}", short(format!("{:?}", cmac_shader::later_key()).as_bytes()));
    println!("LINE {run} switches {}", short(cmac_shader::SWITCHES.join(" ").as_bytes()));
    let Some(dir) = std::env::var_os("CMAC_CORPUS_DXBC_DIR") else { return };
    emit::set_host_nvidia(true);
    emit::set_host_max_wave(32);
    for hash in PROGRAMS {
        let bytes = std::fs::read(Path::new(&dir).join(format!("{hash:016x}.dxbc"))).unwrap();
        assert_eq!(&blake3::hash(&bytes).as_bytes()[..8], &hash.to_be_bytes());
        let rules = short(&emit::rules_for(&bytes));
        let made = short(format!("{:?}", emit::translate(&bytes).unwrap()).as_bytes());
        let unpromoted = emit::with_promotion(false, || emit::translate(&bytes)).unwrap();
        let unpromoted = short(format!("{unpromoted:?}").as_bytes());
        println!("LINE {run} program {hash:016x} rules {rules} translation {made} unpromoted {unpromoted}");
    }
}