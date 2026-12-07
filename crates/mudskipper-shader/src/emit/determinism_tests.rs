//! The master plan's S2.4 (added 2026-12-06 evening): a new build can leave
//! the pipelines whose shaders did not change to the driver's cache only if
//! the translator gives the same bytes for the same program every time. The
//! driver keeps its compiled pipelines keyed by the exact DXIL bytes, so a
//! translation that differs in any byte from one run to the next (an order
//! taken from a hash map's iteration, an address, a time) would make the
//! driver compile every pipeline again after every start, not only after a
//! translator change. A test only: nothing in the translation changes.
//!
//! Each `HashMap` made in the process gets keys of its own, so an order
//! taken from one would show here as two translations in one process that
//! differ, and as one on a thread of its own that differs from both.

use super::*;
use crate::native::{ComputeIo, RootParam, StageIo};

/// A compute program that loads a texture from a root table and does an
/// image atomic on it (the shape of `atomic_tests`): `opcode` 16 is a
/// compare-and-swap, 17 an add; `wide` its 64-bit form.
fn program(opcode: u32, mask: u32, wide: bool) -> NativeProgram {
    let words = [
        0xBE81_0380, // s_mov_b32 s1, 0 (table address high)
        0xF40C_0200,
        0xFA00_0000, // s_load_dwordx8 s[8:15], s[0:1], 0
        0x7E00_0280,
        0x7E02_0280, // v0, v1 = coordinates
        0x7E04_0281,
        0x7E06_0282,
        0x7E08_0283,
        0x7E0A_0284, // v2..v5 = 1..4
        0xF000_2008 | opcode << 18 | mask << 8,
        0x0002_0200,
        0xF044_0008 | (if wide { 3 } else { 1 }) << 8,
        0x0002_0200,
        0xBF81_0000,
    ];
    NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 6,
        layout: vec![RootParam {
            root: RootType::Table,
            table_offset_dwords: 0,
            sgprs: 1,
            base_register: 0,
            user_data: 0,
            slot: 0,
        }],
        used: vec![],
        io: StageIo::Cs(ComputeIo { rsrc2: 2, threads: [32, 1, 1] }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

/// The DXIL `native` translates to.
fn translated(native: &NativeProgram) -> Vec<u8> {
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let bytes = crate::dxbc::build(&[]);
    emit(
        &Container::parse(&bytes).expect("container"),
        native,
        &p,
        &structure::structure(&p).expect("structure"),
        &io::raise(&p, native).expect("io::raise"),
        &resource::track(&p, &native.layout, native.stage, None).expect("track"),
    )
    .expect("emit")
    .dxil
}

const SHAPES: [(u32, u32, bool); 4] = [(16, 3, false), (16, 15, true), (17, 1, false), (17, 3, true)];

#[test]
fn the_same_program_gives_the_same_bytes_every_time() {
    let firsts: Vec<Vec<u8>> = SHAPES.iter().map(|&(o, m, w)| translated(&program(o, m, w))).collect();
    // Again, in the other order (no state carried from one to the next).
    for (n, &(o, m, w)) in SHAPES.iter().enumerate().rev() {
        assert_eq!(translated(&program(o, m, w)), firsts[n], "shape {n}, again");
    }
    // On threads of their own, all at once.
    let others: Vec<Vec<u8>> = std::thread::scope(|s| {
        let handles: Vec<_> = SHAPES.iter().map(|&(o, m, w)| s.spawn(move || translated(&program(o, m, w)))).collect();
        handles.into_iter().map(|h| h.join().expect("thread")).collect()
    });
    for (n, other) in others.iter().enumerate() {
        assert_eq!(other, &firsts[n], "shape {n}, on another thread");
    }
    // The shapes differ, so the test would see a translation that ignored them.
    assert_ne!(firsts[0], firsts[1]);
}
