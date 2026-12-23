//! CMAC, 2026-12-22. The programs of the game that this crate's tests name, and a sample of the
//! others, taken out of the player's own copy of the game: nothing of the game is in this
//! repository. (After `larp-shader`'s `title_corpus.rs`, which does so for the Beer RR tests.)
//!
//! ```text
//! set CMAC_LMB_TITLE_SHADERS=<game folder>\shaders.rpf
//! set CMAC_LMB_CORPUS_DXBC_DIR=<a folder outside the repository>
//! set CMAC_LMB_CORPUS_EVERY=250      (optional: every 250th program too)
//! cargo test -p lmb-shader --test title_corpus -- --ignored --nocapture
//! ```
//!
//! It only reads the game's file. The record format is `cmac-game`'s `sgd5.rs`. The tests that
//! want such programs take the same folder (`CMAC_LMB_CORPUS_DXBC_DIR`,
//! `CMAC_LMB_DETERMINISM_CORPUS`, `CMAC_LMB_TEST_LDS_RACE_DIR`).
#![cfg(windows)]

use std::collections::{BTreeMap, BTreeSet};
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};

const MARKER: [u8; 4] = 0x000D_DCE7_u32.to_le_bytes();
const WINDOW: usize = 32 << 20;
const MOST: usize = 64 << 20;

fn unpack(packed: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut state = zlib_rs::Inflate::new(false, 15);
    let mut out = vec![0u8; size];
    state.decompress(packed, &mut out, zlib_rs::InflateFlush::Finish).ok()?;
    (state.total_out() as usize == size).then_some(out)
}

/// Files whose lists of programs the tests go through, beside those that name the corpus.
const LISTS: [&str; 2] = ["sun_shadows.rs", "rr_raw.rs"];

/// The numbers of sixteen hex digits in `text` (`0x1250_dc06_56b3_c091`), in lower case without
/// their underscores.
fn numbers(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split("0x").skip(1).filter_map(|rest| {
        let end = rest.find(|c: char| !c.is_ascii_hexdigit() && c != '_').unwrap_or(rest.len());
        let digits = rest[..end].replace('_', "").to_ascii_lowercase();
        (digits.len() == 16).then_some(digits)
    })
}

#[test]
fn a_program_is_found_by_its_number() {
    let text = "const A: u64 = 0x1250_dc06_56b3_c091; [0xEE37b3ae431d9657, 0x1ff, 0x7u64] 0x";
    assert_eq!(numbers(text).collect::<Vec<_>>(), ["1250dc0656b3c091", "ee37b3ae431d9657"]);
}

/// The sixteen hex digits a program is known by, where a string of this crate's tests is nothing
/// else (or that and `.dxbc`), or a number: the program, and the file that names it. A number that
/// is no program's is not found in the game's file, which is said and does no harm.
fn named(dir: &Path, only_tests: bool, out: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            named(&path, only_tests, out);
        } else if name.ends_with(".rs") {
            let text = std::fs::read_to_string(&path).unwrap();
            if only_tests && !text.contains("CMAC_LMB_CORPUS_DXBC_DIR") && !LISTS.contains(&name.as_str()) {
                continue;
            }
            for hash in numbers(&text) {
                out.insert(hash, name.clone());
            }
            for piece in text.split('"') {
                let hash = piece.strip_suffix(".dxbc").unwrap_or(piece);
                if hash.len() == 16 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                    out.insert(hash.to_owned(), name.clone());
                }
            }
        }
    }
}

#[test]
#[ignore = "reads the game's shader file (CMAC_LMB_TITLE_SHADERS) and writes CMAC_LMB_CORPUS_DXBC_DIR"]
fn take_the_corpus_from_the_games_shader_file() {
    let path = PathBuf::from(std::env::var_os("CMAC_LMB_TITLE_SHADERS").expect("CMAC_LMB_TITLE_SHADERS"));
    let dir = PathBuf::from(std::env::var_os("CMAC_LMB_CORPUS_DXBC_DIR").expect("CMAC_LMB_CORPUS_DXBC_DIR"));
    let every = std::env::var("CMAC_LMB_CORPUS_EVERY").ok().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut wanted = BTreeMap::new();
    named(&here.join("tests"), false, &mut wanted);
    named(&here.join("src"), true, &mut wanted);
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
    let mut seen = BTreeSet::new();
    let (mut found, mut sampled) = (BTreeSet::new(), 0);
    let mut start = 0;
    while start < length {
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
            let hash = blake3::hash(&container).to_hex()[..16].to_owned();
            if !seen.insert(hash.clone()) {
                continue;
            }
            let sample = every > 0 && seen.len() % every == 0;
            if wanted.contains_key(&hash) {
                found.insert(hash.clone());
            } else if sample {
                sampled += 1;
            } else {
                continue;
            }
            std::fs::write(dir.join(format!("{hash}.dxbc")), &container).unwrap();
        }
        start += WINDOW;
    }
    println!("{} programs in the file, {} of {} named found, {sampled} more as a sample", seen.len(), found.len(), wanted.len());
    for (hash, by) in wanted.iter().filter(|w| !found.contains(w.0)) {
        println!("not in the file: {hash} ({by})");
    }
    assert!(!found.is_empty(), "none of the programs is in {}", path.display());
}
