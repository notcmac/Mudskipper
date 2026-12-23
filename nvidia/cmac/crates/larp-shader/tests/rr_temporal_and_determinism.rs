//! From LARP More Better (larp-more-better, GPL-3.0-or-later) v0.8.1, commit 82a3657,
//! `crates/larp-shader/tests/rr_temporal_and_determinism.rs`. Beer RR by Beer, as credited by
//! larp-more-better. Ported 2026-12-22.
//!
//! CMAC: the determinism part alone. The file's other test is of LMB's older "stripped" siblings
//! (`LARP_RR_RT_BLEND`, `translate_rr_stripped`), which this tree has not. The five siblings of
//! `emit/by_hash/rr_raw.rs` are repeated here too.

use larp_shader::emit::{self, RR_RAW, RrRaw};

const DET_HASH: u64 = 0x1aa2_47ed_3653_b616;

fn program(hash: u64) -> Option<Vec<u8>> {
    let require = std::env::var("CMAC_RR_RAW_REQUIRE").as_deref() == Ok("1");
    let dir = std::env::var_os("CMAC_CORPUS_DXBC_DIR").map(std::path::PathBuf::from);
    let bytes = dir.and_then(|d| std::fs::read(d.join(format!("{hash:016x}.dxbc"))).ok());
    assert!(bytes.is_some() || !require, "{hash:016x} is not in CMAC_CORPUS_DXBC_DIR");
    if bytes.is_none() {
        eprintln!("skipped: {hash:016x} is not in CMAC_CORPUS_DXBC_DIR");
    }
    bytes
}

fn wave32_nvidia() {
    emit::set_host_max_wave(32);
    emit::set_host_nvidia(true);
}

#[test]
fn shader_1aa247ed3653b616_is_deterministic_20x_on_wave32_nvidia() {
    let Some(bytes) = program(DET_HASH) else { return };
    wave32_nvidia();
    let first = emit::translate(&bytes).unwrap();
    for run in 1..20 {
        let next = emit::translate(&bytes).unwrap();
        assert!(next.dxil == first.dxil, "non-deterministic DXIL on {DET_HASH:016x} at repeat {run}");
    }
}

#[test]
fn rr_raw_siblings_are_deterministic_5x_on_wave32_nvidia() {
    wave32_nvidia();
    for hash in RR_RAW {
        let Some(bytes) = program(hash) else { return };
        let first = emit::translate_rr_raw(&bytes, RrRaw::default()).unwrap();
        for run in 1..5 {
            let next = emit::translate_rr_raw(&bytes, RrRaw::default()).unwrap();
            assert!(next.dxil == first.dxil, "non-deterministic DXIL on {hash:016x}'s sibling at repeat {run}");
        }
    }
}
