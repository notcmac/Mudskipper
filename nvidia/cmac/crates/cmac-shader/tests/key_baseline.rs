//! 2026-12-17. The translator's key with every later switch off is the key of the tree as it was
//! before the first later switch (commit 02d0170), so a player's kept translations stay theirs.
//!
//! The shader cache keys every translation by the code of the translator's sources
//! (`cmac_shader::sources`, `cmac-gpu`'s `shader_cache.rs` `build`). The ports from vodka 0.7.2
//! (skuza-oss/vodka, GPL-3.0-or-later: promoted bindings and what follows them) add code to those
//! sources that runs only behind switches that are off unless set. That code is written between
//! `// cmac-key:added-begin` and `// cmac-key:added-end` lines, and `cmac_shader::baseline_code_of`
//! leaves it out, so with the switches off the key hashes the text it hashed before. This test
//! holds the digests of that text, taken from the clean tree at 02d0170 before any of it was
//! edited: a change outside the marked lines of a keyed source fails here, and says which file.
//!
//! Here, not in `src/`: `lib.rs` is among the sources.

use std::path::{Path, PathBuf};

/// `cmac_shader::sources()`'s files, in its order, relative to `src`.
const CORE: &[&str] = &[
    "bvh.rs",
    "dxbc.rs",
    "dxil.rs",
    "emit/bitcode.rs",
    "emit/bitcode/opt.rs",
    "emit/bitcode/opt/legacy.rs",
    "emit/by_hash.rs",
    "emit/container.rs",
    "emit/f16native.rs",
    "emit/halves.rs",
    "emit/lower.rs",
    "emit/made.rs",
    "emit/mod.rs",
    "emit/postfx.rs",
    "emit/sampler.rs",
    "emit/shader.rs",
    "emit/sites.rs",
    "emit/tail_tests.rs",
    "emit/threading.rs",
    "emit/wave.rs",
    "gfx10/fields.rs",
    "gfx10/mod.rs",
    "gfx10/opcodes.rs",
    "gfx10/sp3.rs",
    "io.rs",
    "ir.rs",
    "lib.rs",
    "native.rs",
    "resource.rs",
    "scope.rs",
    "spill.rs",
    "structure.rs",
];

/// `cmac_shader::scoped_sources()`'s files, in its order: a program's key takes those it reaches.
const SCOPED: &[&str] = &[
    "emit/alike.rs",
    "emit/own_bits.rs",
    "emit/rayquery.rs",
    "emit/sites/plan.rs",
    "emit/bitcode/pairs.rs",
    "emit/intersect.rs",
    "emit/lower/perm.rs",
    "emit/counted.rs",
];

/// BLAKE3 of the baseline code of each keyed file at 02d0170, and of the whole of what `build`
/// hashes of the sources (each core source's code behind its length, then `shader_cache.rs`'s).
const PINNED: &[(&str, &str)] = &include!("key_baseline/pinned.in");

/// The `crates` folder the files are read from: this tree's, or for the print
/// (`CMAC_KEY_BASELINE_PRINT=1`) the clean export `CMAC_KEY_BASELINE_CRATES` names.
fn crates() -> PathBuf {
    if printing()
        && let Some(dir) = std::env::var_os("CMAC_KEY_BASELINE_CRATES")
    {
        return PathBuf::from(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn printing() -> bool {
    std::env::var("CMAC_KEY_BASELINE_PRINT").as_deref() == Ok("1")
}

fn src() -> PathBuf {
    crates().join("cmac-shader/src")
}

fn shader_cache() -> PathBuf {
    crates().join("cmac-gpu/src/shader_cache.rs")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// What the key hashes of the tree's sources with every later switch off.
fn digests() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut whole = blake3::Hasher::new();
    let mut one = |name: &str, text: &str, into_whole: bool| {
        let code = cmac_shader::baseline_code_of(text);
        if into_whole {
            whole.update(&(code.len() as u64).to_le_bytes());
            whole.update(code.as_bytes());
        }
        out.push((name.to_owned(), blake3::hash(code.as_bytes()).to_hex().to_string()));
    };
    for name in CORE {
        one(name, &read(&src().join(name)), true);
    }
    one("cmac-gpu/shader_cache.rs", &read(&shader_cache()), true);
    for name in SCOPED {
        one(name, &read(&src().join(name)), false);
    }
    out.push(("(build's sources)".to_owned(), whole.finalize().to_hex().to_string()));
    out
}

/// The lists above are the crate's: each file is the text `sources()` and `scoped_sources()`
/// hold at its place.
#[test]
fn the_lists_are_the_crates_sources_in_order() {
    if printing() {
        return;
    }
    let core = cmac_shader::sources();
    assert_eq!(core.len(), CORE.len());
    for (name, text) in CORE.iter().zip(core) {
        assert!(read(&src().join(name)) == *text, "{name}: not sources()'s entry at its place");
    }
    let scoped = cmac_shader::scoped_sources();
    assert_eq!(scoped.len(), SCOPED.len());
    for (name, text) in SCOPED.iter().zip(scoped) {
        assert!(read(&src().join(name)) == *text, "{name}: not scoped_sources()'s entry at its place");
    }
}

/// With every later switch off, the key hashes what it hashed at 02d0170.
/// `CMAC_KEY_BASELINE_PRINT=1` prints the table in place of the check (to take it from a clean
/// tree; never to make a changed tree pass).
#[test]
fn the_baseline_code_of_every_keyed_source_is_as_pinned() {
    let now = digests();
    if printing() {
        println!("[");
        for (name, hex) in &now {
            println!("    (\"{name}\", \"{hex}\"),");
        }
        println!("]");
        return;
    }
    assert_eq!(now.len(), PINNED.len());
    let mut moved = Vec::new();
    for ((name, hex), (pinned_name, pinned_hex)) in now.iter().zip(PINNED) {
        assert_eq!(name, pinned_name);
        if hex != pinned_hex {
            moved.push(name.clone());
        }
    }
    assert!(
        moved.is_empty(),
        "keyed code changed outside `cmac-key:added` lines, so every kept translation would be made again: {moved:?}"
    );
}
