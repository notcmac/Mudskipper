//! CMAC, 2026-12-22. The stock translations of the five programs that have a Beer RR sibling
//! (`emit::RR_RAW`), and everything their keys are made of, are those of the build before the
//! siblings came: the numbers below were taken by this same file in a copy of that build
//! ("test build 2"), which knows no sibling. With `rr_raw_siblings.rs`, which makes the
//! siblings between two stock translations, it is the proof that a sibling is an entry more
//! and never one in the place of another.
//!
//! The programs are the player's own (`title_corpus.rs`); without them only the first test
//! has anything to check.

use larp_shader::emit::{self, HostShader};

/// `larp_shader::emit::key::SOURCES_DIGEST` as the owner's build logs it: part of the key of
/// every translation kept of this translator (`cmac-gpu`, `vodka077::key`).
const SOURCES: &str = "65aa69c20fdc043be4606533cd4154f3a830f66c10d4fb94cbce2038d11dc2f7";

/// The program, its form without promoted bindings, its rules (`emit::rules_for`) and all of
/// its translation (every field of `HostShader`), the first 16 digits of the BLAKE3 each.
const PINNED: &[(u64, bool, &str, &str)] = &[
    (0xfd8393c7f4e0e3da, false, "2ada83c1819a5372", "c1603cf04e12f95d"),
    (0xfd8393c7f4e0e3da, true, "2ada83c1819a5372", "d7ed15b22abf31de"),
    (0x049459e0c78e0d50, false, "2ada83c1819a5372", "4ee81fff5a172e08"),
    (0x049459e0c78e0d50, true, "2ada83c1819a5372", "eb83b801f2a87ba3"),
    (0x11276d0c8bbe180a, false, "2ada83c1819a5372", "dffd00dfaae83e0d"),
    (0x11276d0c8bbe180a, true, "2ada83c1819a5372", "bec9f6e9a994829a"),
    (0x03e3e26783a5799b, false, "b0d03920373e3a0e", "c0bc5e92d5f65998"),
    (0x03e3e26783a5799b, true, "b0d03920373e3a0e", "71d22b5a28f27b7c"),
    (0xf0c91b4d2578f5bf, false, "2ada83c1819a5372", "e5d1d75342d5b904"),
    (0xf0c91b4d2578f5bf, true, "2ada83c1819a5372", "4c55db1aa0054340"),
    (0x4031c6c05fa7ec48, false, "2ada83c1819a5372", "74f4ef4fcc02aced"),
    (0x4031c6c05fa7ec48, true, "2ada83c1819a5372", "76cdba1de7b55c17"),
    (0x1aa247ed3653b616, false, "dbf031d376abc19b", "48e78a9b893d34c8"),
    (0x1aa247ed3653b616, true, "dbf031d376abc19b", "4df15aa46e5833ae"),
];

const PROGRAMS: [u64; 7] = [
    0xfd83_93c7_f4e0_e3da,
    0x0494_59e0_c78e_0d50,
    0x1127_6d0c_8bbe_180a,
    0x03e3_e267_83a5_799b,
    0xf0c9_1b4d_2578_f5bf,
    // The opaque resolve and a program of no concern here: stock with and without Beer RR.
    0x4031_c6c0_5fa7_ec48,
    0x1aa2_47ed_3653_b616,
];

fn corpus(hash: u64) -> Option<Vec<u8>> {
    let required = std::env::var("CMAC_RR_RAW_REQUIRE").as_deref() == Ok("1");
    let Some(dir) = std::env::var_os("CMAC_CORPUS_DXBC_DIR") else {
        assert!(!required, "CMAC_RR_RAW_REQUIRE=1 without CMAC_CORPUS_DXBC_DIR");
        return None;
    };
    let bytes = std::fs::read(std::path::Path::new(&dir).join(format!("{hash:016x}.dxbc"))).unwrap();
    assert_eq!(&blake3::hash(&bytes).as_bytes()[..8], &hash.to_be_bytes());
    Some(bytes)
}

fn short(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex()[..16].to_owned()
}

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

#[test]
fn the_digest_every_kept_translation_is_keyed_by_is_the_one_before_the_siblings() {
    assert_eq!(emit::key::SOURCES_DIGEST, SOURCES);
}

#[test]
fn stock_translations_and_their_rules_are_those_before_the_siblings() {
    as_the_layer_has_it();
    let mut rows = Vec::new();
    for hash in PROGRAMS {
        let Some(bytes) = corpus(hash) else {
            eprintln!("skipped: no CMAC_CORPUS_DXBC_DIR");
            return;
        };
        for lean in [false, true] {
            let made: HostShader = if lean {
                emit::with_promote_cbvs_disabled(|| emit::translate(&bytes)).unwrap()
            } else {
                emit::translate(&bytes).unwrap()
            };
            let rules = emit::rules_for(&bytes);
            rows.push((hash, lean, short(&rules), short(format!("{made:?}").as_bytes())));
        }
    }
    for (hash, lean, rules, all) in &rows {
        println!("    ({hash:#018x}, {lean}, \"{rules}\", \"{all}\"),");
    }
    let rows: Vec<_> = rows.iter().map(|r| (r.0, r.1, r.2.as_str(), r.3.as_str())).collect();
    assert_eq!(rows, PINNED);
}