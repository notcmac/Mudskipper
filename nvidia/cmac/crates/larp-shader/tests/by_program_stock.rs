//! CMAC, 2026-12-22. The programs whose translation a switch changes one by one: three shadow masks (their
//! body in half waves, `CMAC_LOCAL_WAVE_BODY`) and the 34 that share the lighting tiles' list (the wider
//! word, `CMAC_WIDE_TILES`). With both off, their keys and translations are those of the build before the
//! switches came. The lines of
//! `by_program_stock/pinned.in` were taken in a copy of that build ("test build 2"): the program, its
//! form (without promoted bindings or with), its key, its translation (every field), the first 16 digits of the BLAKE3 each.
//!
//! The programs are the player's own; `title_corpus.rs` of `larp-shader` says how to get them into
//! `CMAC_CORPUS_DXBC_DIR`. Without them there is nothing to check here.

use larp_shader::emit;

/// The host as `cmac-gpu`'s `vodka077::ready` gives it on an NVIDIA card.
fn as_the_layer_has_it() {
    emit::set_host_nvidia(true);
    emit::set_host_amd(false);
    emit::set_host_rdna2(false);
    emit::set_host_max_wave(32);
    emit::set_translator_facts(emit::TranslatorFacts {
        wine: false,
        join_edges: false,
        loop_exit: false,
        uniform_first_lane: false,
        kill_exclusions: &[],
        promoted_cbv_shift: false,
    });
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(1_000_000 - (2 + (1 << 17) + (1 << 18)));
}

fn short(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex()[..16].to_owned()
}

fn program(hash: &str) -> Option<Vec<u8>> {
    let require = std::env::var("CMAC_BY_PROGRAM_REQUIRE").as_deref() == Ok("1");
    let dir = std::env::var_os("CMAC_CORPUS_DXBC_DIR").map(std::path::PathBuf::from);
    let bytes = dir.and_then(|d| std::fs::read(d.join(format!("{hash}.dxbc"))).ok());
    assert!(bytes.is_some() || !require, "{hash} is not in CMAC_CORPUS_DXBC_DIR");
    bytes
}

#[test]
fn with_both_off_every_key_and_translation_is_the_one_before_the_switches() {
    as_the_layer_has_it();
    assert!(!emit::wide_tiles(), "off until the layer asks");
    let mut checked = 0;
    for line in include_str!("by_program_stock/pinned.in").lines() {
        let [hash, form, key, made] = line.splitn(4, ' ').collect::<Vec<_>>()[..] else { panic!("{line}") };
        let Some(bytes) = program(hash) else { continue };
        let form = form == "true";
        emit::with_local_wave_body(false, || {
            assert_eq!(short(&emit::rules_for(&bytes)), key, "{hash}: another key");
            let now = if form { emit::with_promote_cbvs_disabled(|| emit::translate(&bytes)) } else { emit::translate(&bytes) };
            let now = match now {
                Ok(now) => short(format!("{now:?}").as_bytes()),
                Err(e) => format!("refused {}", short(e.to_string().as_bytes())),
            };
            assert_eq!(now, made, "{hash} {form}: another translation");
        });
        checked += 1;
    }
    println!("{checked} lines checked");
}

/// The three shadow masks: another key and another translation with the switch, the same bindings; and
/// no other program at hand knows of it.
#[test]
fn half_wave_bodies_change_the_three_programs_alone() {
    as_the_layer_has_it();
    const THREE: [&str; 3] = ["0a5ecfee6b79e13b", "bc76c37f9fa3672b", "12b0005a30bc18a9"];
    let mut hashes: Vec<&str> =
        include_str!("by_program_stock/pinned.in").lines().map(|l| l.split(' ').next().unwrap()).collect();
    hashes.dedup();
    for hash in hashes {
        let Some(bytes) = program(hash) else { continue };
        let made = |on| emit::with_local_wave_body(on, || (emit::rules_for(&bytes), emit::translate(&bytes)));
        let (off, on) = (made(false), made(true));
        assert_eq!(off.0 != on.0, THREE.contains(&hash), "{hash}: its key");
        if !THREE.contains(&hash) {
            assert_eq!(format!("{off:?}"), format!("{on:?}"), "{hash}");
            continue;
        }
        let (off, on) = (off.1.unwrap(), on.1.unwrap());
        assert_ne!(off.dxil, on.dxil, "{hash}: no change");
        let bound = |s: &emit::HostShader| emit::HostShader { dxil: Vec::new(), ..s.clone() };
        assert_eq!(format!("{:?}", bound(&off)), format!("{:?}", bound(&on)), "{hash}: other bindings");
        println!("{hash}: {} -> {} bytes of DXIL", off.dxil.len(), on.dxil.len());
    }
}