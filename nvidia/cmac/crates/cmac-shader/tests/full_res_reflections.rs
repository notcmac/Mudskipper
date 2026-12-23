//! CMAC, 2026-12-22. The four programs that filter the title's reflections, fitted to reflections
//! traced at the screen's resolution (`emit::FULL_RES`, `src/emit/by_hash/full_res.rs`; the rules
//! are vodka 0.7.7's, by zeldapkmn and MarkPorohnja): a form asked for by the layer, under a key
//! of its own, with the bindings of the stock one.
//!
//! The programs are the player's own (`larp-shader`'s `tests/title_corpus.rs` puts them in
//! `CMAC_CORPUS_DXBC_DIR`); without them there is nothing to check here.

use cmac_shader::emit::{self, FULL_RES, HostShader, with_full_res_reflections};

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

fn bound(s: &HostShader) -> HostShader {
    HostShader { dxil: Vec::new(), ..s.clone() }
}

#[test]
fn the_four_have_a_form_and_a_key_of_their_own_only_when_asked() {
    emit::set_host_nvidia(true);
    emit::set_host_max_wave(32);
    for hash in FULL_RES {
        let Some(bytes) = program(hash) else { return };
        for promoted in [false, true] {
            emit::with_promotion(promoted, || {
                let made = || (emit::rules_for(&bytes), emit::translate(&bytes).unwrap());
                let stock = made();
                let fitted = with_full_res_reflections(true, made);
                assert_ne!(fitted.0, stock.0, "{hash:016x}: one key for two forms");
                assert_ne!(fitted.1.dxil, stock.1.dxil, "{hash:016x}: no change");
                assert_eq!(bound(&fitted.1), bound(&stock.1), "{hash:016x}: other bindings");
                assert_eq!(with_full_res_reflections(true, made), fitted, "{hash:016x}: not the same twice");
                assert_eq!(made(), stock, "{hash:016x}: the stock form after the other");
            });
        }
    }
}

/// No other program knows of it: neither its key nor its code moves.
#[test]
fn every_other_program_is_what_it_was() {
    emit::set_host_nvidia(true);
    emit::set_host_max_wave(32);
    let others = emit::RR_RAW.into_iter().chain([0x4031_c6c0_5fa7_ec48, 0x1aa2_47ed_3653_b616]);
    for hash in others {
        let Some(bytes) = program(hash) else { return };
        let made = || (emit::rules_for(&bytes), emit::translate(&bytes).unwrap());
        assert_eq!(with_full_res_reflections(true, made), with_full_res_reflections(false, made), "{hash:016x}");
    }
}
