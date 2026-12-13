//! Not a check (ignored): the console machine code of a saved container as text.
//!
//! `MUD_TEST_CONTAINER=<file> MUD_TEST_ISA_OUT=<file> cargo test -p mudskipper-shader --test
//! isa_listing -- --ignored`: the container as `MUD_SHADER_SAVE` keeps it
//! (`<hash>.<stage>.cdxil`) written as SP3 text, each program's instructions with their
//! offsets and words, outside the repository (the title's code). To read a program's float
//! semantics against its translation (2026-12-12, the reflection pre-pass
//! `CS_RayPrePass_Opaque_SSR`, 7168dd781ca7efb9: its stores' formats, `v_rcp_f32`, the
//! `v_*_legacy_f32` products, `s_setreg` of MODE, `v_cvt_pkrtz_f16_f32`).
//!
//! Here, not in `src`: the translator's sources are its cache key (`build.rs`), and a test
//! added there would make every kept translation be made again.

use mudskipper_shader::{Container, FourCC, gfx10, native_programs};

#[test]
#[ignore = "needs a saved container (MUD_TEST_CONTAINER) and MUD_TEST_ISA_OUT"]
fn isa_listing_to_a_file() {
    let (Some(input), Some(output)) = (std::env::var_os("MUD_TEST_CONTAINER"), std::env::var_os("MUD_TEST_ISA_OUT")) else {
        eprintln!("MUD_TEST_CONTAINER and MUD_TEST_ISA_OUT not set: nothing done");
        return;
    };
    let bytes = std::fs::read(input).expect("container");
    let c = Container::parse(&bytes).expect("a container");
    let part = c.part(FourCC::DXIL).or(c.part(FourCC::ACCC)).expect("a program part");
    let mut text = String::new();
    for (n, p) in native_programs(part.data).expect("programs").iter().enumerate() {
        text.push_str(&format!("; program {n}: {:?}, wave64 {}, {} VGPRs\n", p.stage, p.wave64, p.vgprs));
        for i in gfx10::decode(&p.code).unwrap_or_default() {
            let words: Vec<String> = i.words.iter().map(|w| format!("{w:08X}")).collect();
            text.push_str(&format!("{:06x}: {:<28} {}\n", i.offset, words.join(" "), i.text(p.wave64)));
        }
    }
    std::fs::write(output, text).expect("written");
}
