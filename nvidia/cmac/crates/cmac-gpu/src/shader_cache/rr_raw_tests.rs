//! 2026-12-22. The Beer RR siblings' cache entries and the way each takes to its translation
//! ([`host_shader_rr_raw`]). A file of its own, so that no stock translation's key knows of it.
//!
//! The first test is LARP More Better's (larp-more-better v0.8.1, 82a3657, GPL-3.0-or-later,
//! `crates/larp-gpu/src/shader_cache.rs`); Beer RR by Beer, as credited by larp-more-better. The
//! others read the title's programs from `CMAC_CORPUS_DXBC_DIR` (`larp-shader`'s
//! `tests/title_corpus.rs`) and have nothing to check without it.

use super::*;
use cmac_shader::emit::{RR_RAW, RrRaw};

fn stub(tag: u8) -> HostShader {
    HostShader {
        stage: HwStage::Cs,
        dxil: vec![0x44, 0x58, 0x42, 0x43, tag],
        user_data: Vec::new(),
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        lds_meetings: [u32::from(tag), 0],
        constant_reads: Vec::new(),
        slot_views: Vec::new(),
        promoted: Default::default(),
    }
}

#[test]
fn rr_raw_siblings_keep_entries_apart_from_stock_and_each_keep_mask() {
    let mut names: Vec<&str> = RR_RAW_IDS.as_flattened().to_vec();
    names.extend(["shader.dxil", "shader-unpromoted.dxil", "vodka077.dxil", "vodka077-unpromoted.dxil"]);
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 8, "an entry's name for two things");

    const CONTAINER: &[u8] = b"a program with a sibling";
    const STOCK_RULES: [u8; 32] = [1; 32];
    const KEEP_444_RULES: [u8; 32] = [40; 32];
    const KEEP_244_RULES: [u8; 32] = [41; 32];
    let dir = std::env::temp_dir().join(format!("cmac-rr-raw-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let entries = [
        ("shader.dxil", STOCK_RULES, 20),
        (RR_RAW_IDS[0][0], STOCK_RULES, 21),
        (RR_RAW_IDS[0][0], KEEP_444_RULES, 22),
        (RR_RAW_IDS[0][0], KEEP_244_RULES, 23),
        (RR_RAW_IDS[0][1], KEEP_444_RULES, 24),
        (RR_RAW_IDS[1][0], KEEP_444_RULES, 25),
    ];
    let cache = Cache::open(&dir).unwrap();
    for &(id, rules, tag) in &entries {
        let ran = AtomicBool::new(false);
        let made = cached(&cache, id, &[9; 32], true, false, &rules, CONTAINER, |_| {
            ran.store(true, Ordering::Relaxed);
            Ok(stub(tag))
        });
        assert_eq!(made, Ok(stub(tag)));
        assert!(ran.load(Ordering::Relaxed), "{id}: served another variant's entry");
    }
    drop(cache);
    let cache = Cache::open(&dir).unwrap();
    for &(id, rules, tag) in &entries {
        let never = |_: &[u8]| -> Result<HostShader, String> { panic!("{id}: made again") };
        assert_eq!(cached(&cache, id, &[9; 32], true, false, &rules, CONTAINER, never), Ok(stub(tag)));
    }
    // A sibling that cannot be made leaves no entry: it is asked for again at the next start.
    let refused = |_: &[u8]| Err("missing raw reflection instruction".to_owned());
    let refusal = cached(&cache, RR_RAW_IDS[0][0], &[9; 32], true, false, &[42; 32], CONTAINER, refused).unwrap_err();
    assert!(refusal.contains("missing raw reflection instruction"), "{refusal}");
    let later = cached(&cache, RR_RAW_IDS[0][0], &[9; 32], true, false, &[42; 32], CONTAINER, |_| Ok(stub(26)));
    assert_eq!(later, Ok(stub(26)));
    drop(cache);
    let _ = std::fs::remove_dir_all(dir);
}

fn program(hash: u64) -> Option<Vec<u8>> {
    let dir = std::env::var_os("CMAC_CORPUS_DXBC_DIR")?;
    let bytes = std::fs::read(std::path::Path::new(&dir).join(format!("{hash:016x}.dxbc"))).unwrap();
    assert_eq!(&blake3::hash(&bytes).as_bytes()[..8], &hash.to_be_bytes());
    Some(bytes)
}

/// The settings the runs below are made with: none, this tree's promoted bindings, vodka
/// 0.7.7's translator with them as the launcher's default profile for RTX cards sets the two,
/// and the same with a replacement for the material masks, which this tree ships.
const RUNS: [&str; 4] = ["plain", "promoted", "vodka077", "vodka077 replaced"];

#[test]
fn a_sibling_has_the_bindings_of_the_stock_program_in_every_profile() {
    if program(RR_RAW[0]).is_none() {
        assert!(std::env::var("CMAC_RR_RAW_REQUIRE").as_deref() != Ok("1"), "CMAC_CORPUS_DXBC_DIR is not set");
        eprintln!("skipped: no CMAC_CORPUS_DXBC_DIR");
        return;
    }
    const CHILD: &str = "CMAC_RR_RAW_TEST_RUN";
    if let Ok(run) = std::env::var(CHILD) {
        return one_run(&run);
    }
    let dir = std::env::temp_dir().join(format!("cmac-rr-raw-runs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for run in RUNS {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if (name.starts_with("CMAC_") || name.starts_with("LARP_")) && !name.starts_with("CMAC_CORPUS_") {
                child.env_remove(&*name);
            }
        }
        child.env(CHILD, run).env("CMAC_SHADER_REPLACE", "0");
        if run != "plain" {
            for name in ["CMAC_PROMOTE_BINDINGS", "CMAC_PROMOTE_CBV_ROWS", "CMAC_PROMOTE_TABLE_SRVS"] {
                child.env(name, "1");
            }
        }
        if run.starts_with("vodka077") {
            child.env("CMAC_SHADER_TRANSLATOR", "vodka077");
        }
        if run.ends_with("replaced") {
            // (The material masks' replacement, which this tree ships as a source: a stand-in for its
            // compiled file, since only its being there is asked for here.)
            let files = dir.join("replace");
            std::fs::create_dir_all(&files).unwrap();
            let stand_in = cmac_shader::emit::translate(&program(RR_RAW[4]).unwrap()).unwrap();
            std::fs::write(files.join(format!("{:016x}.compute.dxil", RR_RAW[4])), stand_in.dxil).unwrap();
            child.env("CMAC_SHADER_REPLACE", files);
        }
        let out = child
            .args(["--exact", "shader_cache::rr_raw_tests::a_sibling_has_the_bindings_of_the_stock_program_in_every_profile"])
            .arg("--nocapture")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{run}: {text}{}", String::from_utf8_lossy(&out.stderr));
        assert!(text.contains(&format!("run {run}: 9 siblings compared")), "{run}: {text}");
        println!("{text}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

fn one_run(run: &str) {
    cmac_shader::emit::set_host_nvidia(true);
    cmac_shader::emit::set_host_max_wave(32);
    // (As the engine's start does, before it asks for any shader.)
    crate::shader_replace::open().unwrap();
    let vodka = run.starts_with("vodka077");
    let (mut compared, mut guarded) = (0, Vec::new());
    for hash in RR_RAW {
        let bytes = program(hash).unwrap();
        let stock = host_shader(&bytes).unwrap();
        let replaced = run.ends_with("replaced") && hash == RR_RAW[4];
        assert_eq!(vodka_translates(&bytes), vodka && !replaced, "{run} {hash:016x}");
        // A program that reads a constant view at an offset it computes: the bounds guard gives out
        // its unpromoted form ([`bounded`]), and the sibling has to follow.
        let lean = runs_unpromoted(&stock.dxil);
        if lean {
            guarded.push(hash);
        }
        assert_eq!(stock.promoted.is_empty(), run == "plain" || replaced || lean, "{run} {hash:016x}");
        let keeps: &[u16] = if hash == RR_RAW[3] { &[0x444, 0x244, 0x144, 0x744, 0x440] } else { &[0x444] };
        for &keep in keeps {
            let sibling = host_shader_rr_raw(&bytes, RrRaw { keep }).unwrap();
            assert_ne!(sibling.dxil, stock.dxil, "{run} {hash:016x} {keep:03x}");
            assert_eq!(vodka077_knows(&sibling), vodka && !replaced, "{run} {hash:016x}");
            assert_eq!(
                crate::vodka077::more_of(&sibling.dxil),
                crate::vodka077::more_of(&stock.dxil),
                "{run} {hash:016x} {keep:03x}"
            );
            // (The bounds guard is for vodka 0.7.7's translator alone ([`bounded`]): under this tree's
            // own the stock program has none, and its sibling must only not be the first to need it.)
            assert!(promoted_cbv_bounds());
            let (now, before) = (unbounded_cbv(&sibling), unbounded_cbv(&stock));
            assert!(
                now.is_none() || (!vodka && before.is_some()),
                "{run} {hash:016x} {keep:03x}: a root view read past its bounds: {now:?}, stock {before:?}"
            );
            // (Everything the layer binds by. What the code reads of the tables' constants may
            // differ: the cull program's sibling reads the frame's number.)
            let bound = |s: &HostShader| HostShader { dxil: Vec::new(), constant_reads: Vec::new(), ..s.clone() };
            assert_eq!(bound(&sibling), bound(&stock), "{run} {hash:016x} {keep:03x}");
            compared += 1;
        }
        assert_eq!(host_shader(&bytes).unwrap(), stock, "{run} {hash:016x}: the stock program after its siblings");
    }
    // (The guard is of vodka 0.7.7's translator: the water ray after SSR and the cull program at least.)
    assert_eq!([RR_RAW[2], RR_RAW[3]].map(|hash| guarded.contains(&hash)), [vodka; 2], "{run}: {guarded:x?}");
    assert!(vodka || guarded.is_empty(), "{run}: {guarded:x?}");
    // Every other program has none, and says so.
    let resolve = program(0x4031_c6c0_5fa7_ec48).unwrap();
    assert!(host_shader_rr_raw(&resolve, RrRaw::default()).is_err());
    println!("run {run}: {compared} siblings compared");
}

fn vodka077_knows(shader: &HostShader) -> bool {
    crate::vodka077::more_of(&shader.dxil).is_some()
}