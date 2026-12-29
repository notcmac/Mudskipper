//! 2026-12-23 (the learning plan's B1, `CMAC_TUNE`). The per-program AMD knobs change no key but
//! a tuned program's own, on either maker:
//!
//! - every line B1 adds to a keyed source lies in a new-work region tagged `tune`, and taking
//!   those regions out leaves every stock code and text as it is (`code_of`, and the text without
//!   siblings that the compiler guard goes by);
//! - B's part is in no global key: `emit::amd_code_key_for` and `emit::nv_new_work_key_for` are
//!   the same with the tuning's bit as without it;
//! - in a process of its own (no `CMAC_` switch), an NVIDIA host with the tuning's part said on
//!   makes no tuned translation and keys none (`translate_amd_tuned` refuses it as not AMD's,
//!   `rules_for_amd_tuned` refuses it too); an AMD host with the part on and no scope keys and
//!   translates every program as with it off. With the player's programs
//!   (`CMAC_CORPUS_DXBC_DIR`) for the programs too; without them, the keys only.
//!
//! `rr_raw_stock.rs`, `key_baseline.rs` and `nv_new_work_stock.rs` pin the rest and are not
//! taken again for B1. Here, not in `src/`: `lib.rs` is among the sources.

use cmac_shader::emit;
use std::path::Path;

const BEGIN: &str = "// cmac-key:sibling-begin";
const END: &str = "// cmac-key:sibling-end";
const TUNE_BEGIN: &str = "// cmac-key:new-work-begin tune";
const NEW_END: &str = "// cmac-key:new-work-end";

/// The programs of `nv_new_work_stock.rs` (Beer RR's, the full-resolution and local wave body
/// ones).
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

const CHILD: &str = "CMAC_AMD_TUNE_TEST_RUN";

/// `source` without its `tune` new-work regions, marker lines included.
fn without_tune(source: &str) -> String {
    let mut inside = false;
    let mut text = String::new();
    for line in source.split_inclusive('\n') {
        inside |= line.trim() == TUNE_BEGIN;
        if !inside {
            text.push_str(line);
        }
        inside &= line.trim() != NEW_END;
    }
    text
}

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

fn src(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(name)).unwrap()
}

/// B1's hooks are `tune` regions in its keyed files, and nowhere a stock key sees them. Wave 3's
/// pass knobs: the pass word in `shader_opt` (`emit/mod.rs`), the sampler-waterfall point
/// (`resource.rs`) and the hoist budget (`emit/bitcode/opt.rs`). §6c's rules module line
/// (`emit/bitcode/opt.rs`) and its hook in `Shader::finish` (`emit/shader.rs`). 2026-12-25, the cut plan's X7
/// (`CMAC_AMD_GUARD_SELECTS`, under the tuning's part): its exports (`emit/mod.rs`), its module
/// line (`emit/bitcode/opt.rs`) and its hook in `Shader::finish`; its pass word and feed lie in
/// the existing regions of `shader_opt` and `rules_for`.
#[test]
fn the_tunings_lines_are_in_no_stock_code_or_text() {
    for (name, regions) in [
        ("emit/by_hash.rs", 2),
        // (lower.rs: 4 before, and P11-K6's field, `alike`, construction, `smem` hook and survey)
        // (2026-12-28, round 1 lane guard: `CMAC_AMD_XR1_MED3_TRIM`, its hook in `med3`; its field,
        // construction and survey lie in the scalar reads regions)
        ("emit/lower.rs", 10),
        // (mod.rs: 3, then the cut plan P11-K9 `CMAC_AMD_ONE_EXIT`: its module and exports, and its
        // hook in `emit_forms`; P11-K6's module line; X15's exports, `CMAC_AMD_DEAD_LDS`; their feeds
        // lie in `rules_for`'s region, 2026-12-25)
        ("emit/mod.rs", 8),
        ("resource.rs", 1),
        // (opt.rs: 3 before the cut plan, X5's 3 and X7's module line; shader.rs: the rules hook
        // and X7's; recounted at the merge of perf/cut-plan into perf/cp-x7, 2026-12-25; PO-K1 step 3
        // adds 3, 2026-12-25: hoist's view-read form in the loop, its helpers, its test)
        // (P11-K1, `CMAC_AMD_GATHER_HOIST`: its branch-handle hook, 2026-12-25; its module line and
        // loop hook lie in the X7 module region and the hoist budget's.)
        // (X15, `CMAC_AMD_DEAD_LDS`: its module line in opt.rs and its hook in shader.rs, 2026-12-25)
        // (PO-K8, the atomic merge across lanes: its module line in opt.rs, 2026-12-25)
        // (2026-12-28 uniform-1, `CMAC_AMD_HELPER_OWN`: its module line in opt.rs and its hook in shader.rs;
        // its exports in mod.rs)
        // (2026-12-28 xr1 helper gate: `CMAC_AMD_HELPER_OWN`'s joins that meet again, four hooks in
        // `wave_uniform_set`, read only while its fold asks)
        ("emit/bitcode/opt.rs", 18),
        ("emit/shader.rs", 4),
    ] {
        let text = src(name);
        let found = text.lines().filter(|l| l.trim() == TUNE_BEGIN).count();
        assert_eq!(found, regions, "{name}: its tune regions");
        let stripped = without_tune(&text);
        assert_eq!(cmac_shader::code_of(&text), cmac_shader::code_of(&stripped), "{name}");
        assert_eq!(without_siblings(&text), without_siblings(&stripped), "{name}");
    }
    // Every keyed source (the sources, the scoped ones and the shader cache's file) alike.
    let cache = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../cmac-gpu/src/shader_cache.rs")).unwrap();
    let keyed = cmac_shader::sources().iter().chain(cmac_shader::scoped_sources()).copied().chain([cache.as_str()]);
    for (i, source) in keyed.enumerate() {
        let stripped = without_tune(source);
        assert_eq!(cmac_shader::code_of(source), cmac_shader::code_of(&stripped), "source {i}");
        assert_eq!(without_siblings(source), without_siblings(&stripped), "source {i}");
    }
    // The tuning's own file is a new-work source, not a source.
    let me = src("emit/new_work/tune.rs");
    assert!(cmac_shader::new_work_sources().iter().any(|s| s.replace("\r\n", "\n") == me.replace("\r\n", "\n")));
    assert!(!cmac_shader::sources().iter().any(|s| s.replace("\r\n", "\n") == me.replace("\r\n", "\n")));
}

/// B's part is in no global key, on either maker.
#[test]
fn the_tuning_is_in_no_global_key() {
    for c2 in [0, emit::NEW_WORK_LDS_TRIM] {
        assert_eq!(emit::amd_code_key_for(c2 | emit::NEW_WORK_TUNE), emit::amd_code_key_for(c2));
        assert_eq!(emit::nv_new_work_key_for(false, c2 | emit::NEW_WORK_TUNE), emit::nv_new_work_key_for(false, c2));
    }
    assert_eq!(emit::nv_new_work_key_for(false, emit::NEW_WORK_TUNE), None);
}

/// In a process of its own for each maker: the hosts are said once.
#[test]
fn a_host_without_a_tuned_scope_keys_and_translates_as_before() {
    if let Ok(run) = std::env::var(CHILD) {
        return run_as(&run);
    }
    for run in ["nvidia", "amd"] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if name.starts_with("CMAC_") && name != "CMAC_CORPUS_DXBC_DIR" {
                child.env_remove(&*name);
            }
        }
        let test = "a_host_without_a_tuned_scope_keys_and_translates_as_before";
        let out = child.env(CHILD, run).args(["--exact", test, "--nocapture"]).output().unwrap();
        assert!(out.status.success(), "{run}: {}", String::from_utf8_lossy(&out.stderr));
    }
}

fn run_as(run: &str) {
    let amd = run == "amd";
    if amd {
        emit::set_host_amd(true);
        emit::set_host_max_wave(64);
    } else {
        emit::set_host_nvidia(true);
        emit::set_host_max_wave(32);
    }
    let knobs = emit::AmdKnobs { declared_wave: Some(emit::DeclaredWave::W32), ..emit::AmdKnobs::default() };
    // Wave 3: a vector of pass knobs alone, every one set.
    let passes = emit::AmdKnobs {
        passes: emit::PassKnobs {
            wave_uniform: true,
            hoist: Some(emit::TuneHoist::Budget16),
            place: Some(emit::TunePlace::FourLane),
            dom_loads: true,
            raw_width: Some(emit::TuneRawWidth::JoinNarrow),
            sampler_waterfall_drop: true,
            interval_scan: true,
            // (2026-12-25, PO-K8: the place knob's atomic merge; off here, as this vector's
            // translations were pinned before it)
            merge_atomics: false,
        },
        ..emit::AmdKnobs::default()
    };
    // 2026-12-25 (the cut plan's X5): place's first-lane form alone.
    let first_lane = emit::AmdKnobs {
        passes: emit::PassKnobs { place: Some(emit::TunePlace::FirstLane), ..emit::PassKnobs::NONE },
        ..emit::AmdKnobs::default()
    };
    // Wave 5 (§5b): each pass set alone.
    let sets = emit::TuneOptSet::ALL.map(|s| emit::AmdKnobs { opt_set: Some(s), ..emit::AmdKnobs::default() });
    let off = (emit::amd_code_key().copied(), emit::nv_new_work_key());
    let word = emit::shader_opt();
    emit::set_new_work(emit::NEW_WORK_TUNE);
    assert_eq!((emit::amd_code_key().copied(), emit::nv_new_work_key()), off, "{run}: the global keys");
    assert_eq!(emit::shader_opt(), word, "{run}: the pass word with the part on, outside any scope");
    if !amd {
        assert_eq!(off, (None, None), "an NVIDIA card's keys have no new work");
        for k in [knobs, passes, first_lane].into_iter().chain(sets) {
            let refused = emit::translate_amd_tuned(&[], k).unwrap_err();
            assert_eq!(refused.refusal, emit::TuneRefusal::NotAmd);
            assert_eq!(emit::rules_for_amd_tuned(&[], k), Err(emit::TuneRefusal::NotAmd), "no tuned key either");
        }
        assert_eq!(emit::shader_opt(), word, "{run}: a refused vector leaves the pass word");
    }
    let Some(dir) = std::env::var_os("CMAC_CORPUS_DXBC_DIR") else { return };
    for hash in PROGRAMS {
        let Ok(bytes) = std::fs::read(Path::new(&dir).join(format!("{hash:016x}.dxbc"))) else { continue };
        let on = (emit::rules_for(&bytes), emit::translate(&bytes).ok());
        let off = emit::with_new_work(0, || (emit::rules_for(&bytes), emit::translate(&bytes).ok()));
        assert_eq!(on, off, "{run} {hash:016x}: no scope, the part on or off");
        if !amd {
            assert_eq!(emit::rules_for_amd_tuned(&bytes, knobs), Err(emit::TuneRefusal::NotAmd), "{hash:016x}: NVIDIA keys no tuned program");
            assert_eq!(emit::rules_for_amd_tuned(&bytes, passes), Err(emit::TuneRefusal::NotAmd), "{hash:016x}: nor one with pass knobs");
            for k in sets {
                assert_eq!(emit::rules_for_amd_tuned(&bytes, k), Err(emit::TuneRefusal::NotAmd), "{hash:016x}: nor one with a pass set");
            }
        } else {
            assert_ne!(emit::rules_for_amd_tuned(&bytes, passes).expect("an AMD host keys it"), on.0, "{hash:016x}: a pass vector keys its own");
            let mut keys = vec![on.0];
            for k in sets {
                let key = emit::rules_for_amd_tuned(&bytes, k).expect("an AMD host keys a pass set");
                assert!(!keys.contains(&key), "{hash:016x} {:?}: a pass set keys its own", k.opt_set);
                keys.push(key);
            }
            assert_eq!(emit::rules_for(&bytes), on.0, "{hash:016x}: and the stock key stays");
        }
    }
}
