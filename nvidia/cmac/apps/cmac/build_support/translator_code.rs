//! 2026-12-30. One number for the code the kept translations follow from, for the shader pass that
//! may be left out (`src/run/prepare/kept.rs`, `CMAC_PRELOAD_SHADERS_KEPT`). A kept translation's own
//! key says most of it, but the rules by hash stand in each program's key alone, which nobody has
//! without reading every shader of the game.
//!
//! No list of files by hand:
//! - every translator (`crates/*-shader`) and the cache its work is kept in, whole but their tests;
//! - the module the pass calls for each shader (`cmac-gpu`'s `lmb081`) and those it names, each
//!   with its folder, but the host's ([`ANSWERS`]);
//! - the pass itself.

use std::collections::BTreeSet;
use std::hash::Hasher;
use std::io;
use std::path::{Path, PathBuf};

/// What the pass calls (`cmac_gpu::pipeline::prepare_shader`).
const CALLED: &str = "crates/cmac-gpu/src/lmb081.rs";
/// The host's facts: the run's key takes in what they answer, not their code.
const ANSWERS: [&str; 2] = ["host.rs", "descriptor/host.rs"];

fn walk(at: &Path, out: &mut BTreeSet<PathBuf>) -> io::Result<()> {
    for entry in std::fs::read_dir(at)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            out.insert(entry.path());
        } else if entry.file_name() != "tests" && entry.file_name() != "target" {
            walk(&entry.path(), out)?;
        }
    }
    Ok(())
}

/// The files of the modules `code` names as `crate::…`: for each the innermost one there is.
fn named(src: &Path, code: &str) -> io::Result<BTreeSet<PathBuf>> {
    let mut out = BTreeSet::new();
    for line in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
        for rest in line.split("crate::").skip(1) {
            if rest.starts_with(['{', '*']) {
                return Err(io::Error::other(format!("several modules in one name: {line}")));
            }
            let path = rest.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == ':')).next().unwrap_or_default();
            let (mut at, mut file) = (src.to_path_buf(), None);
            for part in path.split("::") {
                at.push(part);
                file = Some(at.with_extension("rs")).filter(|f| f.is_file()).or(file);
            }
            out.extend(file);
        }
    }
    Ok(out)
}

/// The files, sorted, under `cmac` (the engine's workspace).
pub fn files(cmac: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = BTreeSet::new();
    for entry in std::fs::read_dir(cmac.join("crates"))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with("-shader") || name == "cmac-pipeline" {
            walk(&entry.path(), &mut out)?;
        }
    }
    let src = cmac.join("crates/cmac-gpu/src");
    let called = cmac.join(CALLED);
    let mut modules = named(&src, &std::fs::read_to_string(&called)?)?;
    modules.retain(|m| ANSWERS.iter().all(|a| *m != src.join(a)));
    modules.insert(called);
    modules.insert(cmac.join("apps/cmac/src/run/prepare.rs"));
    for module in modules {
        let folder = module.with_extension("");
        if folder.is_dir() {
            walk(&folder, &mut out)?;
        }
        out.insert(module);
    }
    Ok(out.into_iter().collect())
}

/// `files` by their places under `cmac` and their bytes, whatever the checkout's line ends, as 32
/// hexadecimal digits. (The standard library's hash twice: this script has no other, and another
/// one after a new compiler only means one pass more.)
pub fn digest(cmac: &Path, files: &[PathBuf]) -> io::Result<String> {
    let mut halves = [std::hash::DefaultHasher::new(), std::hash::DefaultHasher::new()];
    halves[1].write(b"the second half");
    for file in files {
        let name = file.strip_prefix(cmac).unwrap_or(file).to_string_lossy().replace('\\', "/");
        let mut bytes = std::fs::read(file)?;
        bytes.retain(|&b| b != b'\r');
        for half in &mut halves {
            for part in [name.as_bytes(), &bytes] {
                half.write(&(part.len() as u64).to_le_bytes());
                half.write(part);
            }
        }
    }
    Ok(halves.iter().map(|h| format!("{:016x}", h.finish())).collect())
}
