//! CMAC, 2026-12-22. The few programs of the game that the tests of single programs read
//! (`rr_raw_siblings.rs`, `rr_raw_stock.rs`, `by_program_stock.rs`, here and in `cmac-shader`), taken out of the
//! player's own copy of the game: nothing of the game is in this repository.
//!
//! ```text
//! set CMAC_TITLE_SHADERS=<game folder>\shaders.rpf
//! set CMAC_CORPUS_DXBC_DIR=<an empty folder outside the repository>
//! cargo test -p larp-shader --test title_corpus -- --ignored
//! ```
//! `CMAC_CORPUS_ALSO=<file>` takes further programs, those whose names begin a line of the file (as the file of
//! `CMAC_NVIDIA_PROGRAM_TURNS` has them, for that switch's own test).
//!
//! It only reads the game's file. The record format is `cmac-game`'s `sgd5.rs`.

use std::os::windows::fs::FileExt;
use std::path::PathBuf;

/// The first 8 bytes of the BLAKE3 of each container, as the logs name it.
const WANTED: [(u64, &str); 12] = [
    (0xfd83_93c7_f4e0_e3da, "Beer RR: opaque ray"),
    (0x0494_59e0_c78e_0d50, "Beer RR: water ray"),
    (0x1127_6d0c_8bbe_180a, "Beer RR: water ray after SSR"),
    (0x03e3_e267_83a5_799b, "Beer RR: ray budget cull"),
    (0xf0c9_1b4d_2578_f5bf, "Beer RR: material masks"),
    (0x4031_c6c0_5fa7_ec48, "the opaque resolve, which stays stock"),
    (0x6338_1c32_50b2_87fa, "a program without packed stores; full-resolution reflections"),
    (0x7188_3e40_620a_567a, "full-resolution reflections: the opaque temporal resolve"),
    (0x3499_2f2b_65a7_89a5, "full-resolution reflections: the alpha temporal resolve"),
    (0xff6f_df23_ce0b_9048, "full-resolution reflections: the other spatial filter"),
    (0x1aa2_47ed_3653_b616, "LMB's determinism test"),
    (0x9991_e29f_eaa2_6e3e, "the tiles of the sun's shadows (cmac-gpu, CMAC_SUN_ZONE_SKIP)"),
];

/// The programs that a switch changes one by one (`by_program_stock.rs`): three shadow masks, and the 34
/// that write or read the lighting tiles' list.
const BY_PROGRAM: [u64; 37] = [
    0x0a5e_cfee_6b79_e13b,
    0xbc76_c37f_9fa3_672b,
    0x12b0_005a_30bc_18a9,
    0x4e9b_58cc_637d_9272,
    0xb8f3_f797_9d6b_bc50,
    0x1782_9ac7_1aab_4e8d,
    0x65de_113e_23fa_4fdd,
    0xa1b2_0bc4_7e3c_9597,
    0x804b_342c_b4b9_d1e9,
    0xafee_a48b_bb99_13ad,
    0xe8c9_6235_8d86_2e3f,
    0x191e_caed_66ee_a3b1,
    0x31d7_0320_7b51_549a,
    0x240c_b516_c1af_0bc3,
    0x1d44_a723_bdeb_bf27,
    0xab54_55fc_6abb_804f,
    0x466e_c41d_3f9d_24c0,
    0x56f3_bf2d_9388_e5a7,
    0xce79_e9eb_a7ae_0348,
    0xb4b0_4272_3270_7598,
    0xfa0b_d10a_35bf_ef3c,
    0xbe6c_e5d8_49d5_1127,
    0xabd7_a221_0689_8c66,
    0xd7db_5773_1ada_919b,
    0x922e_1d0e_e1e1_9a85,
    0x22f3_f0f7_4693_bff9,
    0x2219_25bf_9ed4_e06e,
    0x534b_3645_dd34_4ab2,
    0x8137_8347_8ebb_80e6,
    0x693d_1d78_7d4a_22eb,
    0xa41f_0b55_3a07_e79d,
    0x20b7_8ee1_2ecd_b57d,
    0x7ec1_22fc_9eed_f367,
    0xf133_e35e_fed2_a48a,
    0xfb51_5ca9_5d69_4c18,
    0x1250_dc06_56b3_c091,
    0xffd9_788b_a9fe_c033,
];
/// The mesh programs `CMAC_MESH_LANES` rewrites (`emit/bitcode/mesh_lanes.rs`).
const MESH_LANES: &[(u64, u8)] = include!("../src/emit/by_hash/mesh_lanes.rs");
const MARKER: [u8; 4] = 0x000D_DCE7_u32.to_le_bytes();
const WINDOW: usize = 32 << 20;
const MOST: usize = 64 << 20;

fn unpack(packed: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut state = zlib_rs::Inflate::new(false, 15);
    let mut out = vec![0u8; size];
    state.decompress(packed, &mut out, zlib_rs::InflateFlush::Finish).ok()?;
    (state.total_out() as usize == size).then_some(out)
}

#[test]
#[ignore = "reads the game's shader file (CMAC_TITLE_SHADERS) and writes CMAC_CORPUS_DXBC_DIR"]
fn take_the_corpus_from_the_games_shader_file() {
    let path = PathBuf::from(std::env::var_os("CMAC_TITLE_SHADERS").expect("CMAC_TITLE_SHADERS"));
    let dir = PathBuf::from(std::env::var_os("CMAC_CORPUS_DXBC_DIR").expect("CMAC_CORPUS_DXBC_DIR"));
    std::fs::create_dir_all(&dir).unwrap();
    let file = std::fs::File::open(&path).unwrap();
    let length = file.metadata().unwrap().len() as usize;
    let read = |at: usize, n: usize| {
        let mut bytes = vec![0u8; n.min(length.saturating_sub(at))];
        let mut done = 0;
        while done < bytes.len() {
            let got = file.seek_read(&mut bytes[done..], (at + done) as u64).unwrap();
            assert!(got > 0, "{} ends early", path.display());
            done += got;
        }
        bytes
    };
    let by_program = BY_PROGRAM.map(|hash| (hash, "changed by a switch of its own"));
    let mesh = MESH_LANES.iter().map(|&(hash, _)| (hash, "a mesh program of several lanes in a thread"));
    let also = std::env::var("CMAC_CORPUS_ALSO").map_or(String::new(), |file| std::fs::read_to_string(file).unwrap());
    let also = also.lines().filter_map(|l| u64::from_str_radix(l.get(..16)?, 16).ok()).map(|hash| (hash, "asked for"));
    let mut wanted: Vec<(u64, &str)> = WANTED.into_iter().chain(by_program).chain(mesh).collect();
    for one in also {
        if wanted.iter().all(|w| w.0 != one.0) {
            wanted.push(one);
        }
    }
    let mut found = vec![false; wanted.len()];
    let mut records = 0;
    let mut start = 0;
    while start < length && found.contains(&false) {
        // (4 bytes before and 12 after a marker are its record's header.)
        let window = read(start, WINDOW + 16);
        for at in 4..window.len().saturating_sub(12) {
            if window[at..at + 4] != MARKER {
                continue;
            }
            let word = |o: usize| u32::from_le_bytes(window[o..o + 4].try_into().unwrap()) as usize;
            let (n, size) = (word(at - 4), word(at + 8));
            if word(at + 4) != n || !(12..MOST).contains(&n) || size > MOST {
                continue;
            }
            let packed = match window.get(at + 12..at + n) {
                Some(packed) => packed.to_vec(),
                None => read(start + at + 12, n - 12),
            };
            let Some(container) = unpack(&packed, size) else { continue };
            records += 1;
            let hash = u64::from_be_bytes(blake3::hash(&container).as_bytes()[..8].try_into().unwrap());
            if let Some(i) = wanted.iter().position(|w| w.0 == hash) {
                std::fs::write(dir.join(format!("{hash:016x}.dxbc")), &container).unwrap();
                found[i] = true;
                println!("{hash:016x} {} bytes at {:#x}: {}", container.len(), start + at, wanted[i].1);
            }
        }
        start += WINDOW;
    }
    println!("{records} records read");
    for (i, (hash, what)) in wanted.iter().enumerate() {
        assert!(found[i], "{hash:016x} ({what}) is not in {}", path.display());
    }
}
