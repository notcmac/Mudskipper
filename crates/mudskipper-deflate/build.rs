//! Builds libdeflate's decompression (libdeflate 1.27, MIT; its COPYING beside its sources),
//! as vodka's `larp-deflate` does (GPL-3.0-or-later; ported 2026-12-13): the DEFLATE and
//! zlib decompressors, Adler-32, its utilities and its processors' feature detection (x86 and ARM; the fast
//! paths are chosen at run time, so one binary suits every processor). No compression, no gzip, no CRC-32.
//!
//! The sources are those this repository carries for the NVIDIA engine
//! (`nvidia/cmac/third-party/libdeflate-1.27/`, only read here), or the folder `MUDSKIPPER_DEFLATE_SRC`
//! names. Without them the crate builds without libdeflate (a warning says so): `Decompressor::new` then
//! gives `None` and the caller keeps to zlib-rs.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rustc-check-cfg=cfg(libdeflate)");
    println!("cargo:rerun-if-env-changed=MUDSKIPPER_DEFLATE_SRC");
    println!("cargo:rerun-if-changed=build.rs");
    let root = std::env::var_os("MUDSKIPPER_DEFLATE_SRC").map(PathBuf::from).unwrap_or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("nvidia")
            .join("cmac")
            .join("third-party")
            .join("libdeflate-1.27")
    });
    println!("cargo:rerun-if-changed={}", root.display());
    if !root.join("libdeflate.h").exists() {
        println!(
            "cargo:warning=libdeflate: no sources at {} (set MUDSKIPPER_DEFLATE_SRC); MUD_LIBDEFLATE will keep to zlib-rs",
            root.display()
        );
        return;
    }
    let lib = root.join("lib");
    cc::Build::new()
        .include(&root)
        // (Its atomics, `stdatomic.h`, need C11: `/std:c11` under MSVC.)
        .std("c11")
        .files([
            lib.join("utils.c"),
            lib.join("x86").join("cpu_features.c"),
            lib.join("arm").join("cpu_features.c"),
            lib.join("deflate_decompress.c"),
            lib.join("zlib_decompress.c"),
            lib.join("adler32.c"),
        ])
        .warnings(false)
        .opt_level(2)
        .compile("mudskipper_deflate");
    println!("cargo:rustc-cfg=libdeflate");
}
