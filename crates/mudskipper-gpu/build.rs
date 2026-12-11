//! Fingerprints the shader translator, so that cached translations
//! (`src/shader_cache.rs`) last until the translator itself changes and not
//! only until the next build of anything.
//!
//! It also compiles the replacement shaders of host ray tracing
//! (`src/rt/replace.rs`; `plan-dxr-port.md`, phase 1): each
//! `<16 hex digits>.<stage>.hlsl` of the replacement folder into
//! `<16 hex digits>.<stage>.dxil` in `shader-replace` beside the program
//! this build makes (`target\<profile>\shader-replace`), and copies each
//! `.views` and `.interface` file beside it. The folder is the one
//! `MUD_RT_REPLACE_DIR` names when set at build time, else larp's
//! (`nvidia\larp\shaders\replace` of this tree). A file is compiled again
//! when its output is missing or older than it or than any include
//! (`*.hlsli`, `*.h`) of the folder. Outputs whose source is gone are taken
//! out. The script only passes paths to the compiler and copies files: it
//! never reads what they hold.
//!
//! The compiler is dxc: the one `DXC` names, else the newest of the Windows
//! Kits, else `dxc` on the path. The flags are larp's (`apps\larp\build.rs`):
//! `-T cs_6_6` (or the stage's), `-E main`, `-HV 2021`, `-enable-16bit-types`, `-O3`,
//! `-Qstrip_reflect`, with validation on, which writes the container's
//! digest. When the folder or the compiler is missing, or a file does not
//! compile, the build goes on with a warning and without that file (what
//! dxc said goes to `<name>.dxc-errors.txt` in the output folder): host
//! ray tracing then has fewer replacements, or none, and stays off.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn main() {
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    let crates = here.join("..");
    let root = crates.join("..");
    // The translator, what it is built from, and the form entries are kept in.
    let mut all = vec![
        crates.join("mudskipper-shader/Cargo.toml"),
        here.join("src/shader_cache.rs"),
        root.join("Cargo.lock"),
        root.join("rust-toolchain.toml"),
    ];
    let source = crates.join("mudskipper-shader/src");
    println!("cargo:rerun-if-changed={}", source.display());
    files(&source, &mut all);
    all.sort();
    let mut hash = blake3::Hasher::new();
    for path in &all {
        println!("cargo:rerun-if-changed={}", path.display());
        // Names and line endings as they are in every checkout.
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let bytes: Vec<u8> = std::fs::read(path).unwrap_or_default().into_iter().filter(|&b| b != 13).collect();
        hash.update(name.as_bytes());
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-env=MUD_TRANSLATOR={}", hash.finalize().to_hex());
    replacements(&root);
}

/// A replacement's stage names and dxc's target profiles (larp's).
const STAGES: [(&str, &str); 4] = [("compute", "cs_6_6"), ("pixel", "ps_6_6"), ("vertex", "vs_6_6"), ("mesh", "ms_6_6")];

/// The target profile of a file named `<16 hex digits>.<stage>` (without
/// its extension); `None` for any other name.
fn profile(name: &str) -> Option<&'static str> {
    let (hash, stage) = name.split_once('.')?;
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    STAGES.iter().find(|(s, _)| *s == stage).map(|(_, p)| *p)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The newest include under `dir`, by modification time.
fn newest_include(dir: &Path, newest: &mut Option<SystemTime>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            newest_include(&path, newest);
        } else if matches!(path.extension().and_then(|e| e.to_str()), Some("hlsli" | "h")) {
            *newest = (*newest).max(modified(&path));
        }
    }
}

/// The compiler: `DXC` when set, else the newest Windows Kits `dxc.exe`,
/// else `dxc` on the path.
fn dxc() -> PathBuf {
    if let Some(named) = std::env::var_os("DXC").filter(|d| !d.is_empty()) {
        return named.into();
    }
    let kits = std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"))
        .join("Windows Kits")
        .join("10")
        .join("bin");
    let mut found: Vec<PathBuf> = std::fs::read_dir(kits)
        .into_iter()
        .flatten()
        .flatten()
        .map(|version| version.path().join("x64").join("dxc.exe"))
        .filter(|exe| exe.is_file())
        .collect();
    found.sort();
    found.pop().unwrap_or_else(|| "dxc".into())
}

/// Why one file did not compile.
enum Failed {
    /// The compiler did not start (it is not there).
    NoCompiler(String),
    /// It ran and refused the file; what it said is in the errors file.
    Refused(String),
}

/// One file compiled; written beside the output and renamed, so a reader
/// never sees half a file. On failure the output is taken out (the set is
/// then without it) and dxc's words go to `<name>.dxc-errors.txt`.
fn compile(dxc: &Path, from: &Path, to: &Path, errors: &Path, profile: &str) -> Result<(), Failed> {
    let part = to.with_extension("dxil.part");
    let run = Command::new(dxc)
        // `-enable-16bit-types` (2026-12-11, with the user's word for this one line in this
        // crate): upstream larp's ray-tracing replacements (#5457, synced 2026-12-10) use
        // `float16_t`, and larp's own build passes this flag since; without it 49 of the
        // shared replacements failed to compile here and the AMD engine lost them.
        .args(["-nologo", "-T", profile, "-E", "main", "-HV", "2021", "-enable-16bit-types", "-O3", "-Qstrip_reflect"])
        .arg(from)
        .arg("-Fo")
        .arg(&part)
        .output();
    let run = match run {
        Ok(run) => run,
        Err(e) => return Err(Failed::NoCompiler(format!("dxc ({}) did not start: {e}; name it in DXC", dxc.display()))),
    };
    if !run.status.success() {
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(to);
        let mut words = run.stdout;
        words.extend_from_slice(&run.stderr);
        let _ = std::fs::write(errors, words);
        return Err(Failed::Refused(format!(
            "{} did not compile ({}); dxc's output is in {}",
            from.file_name().unwrap_or_default().to_string_lossy(),
            run.status,
            errors.display()
        )));
    }
    let _ = std::fs::remove_file(errors);
    std::fs::rename(&part, to).map_err(|e| Failed::Refused(format!("{}: {e}", to.display())))
}

/// The folder of the program this build makes (`target\<profile>`, or
/// `target\<triple>\<profile>`): three levels above `OUT_DIR`
/// (`<that>\build\mudskipper-gpu-<hash>\out`).
fn profile_dir() -> Option<PathBuf> {
    let out = PathBuf::from(std::env::var_os("OUT_DIR")?);
    out.ancestors().nth(3).map(Path::to_path_buf)
}

fn replacements(root: &Path) {
    println!("cargo:rerun-if-env-changed=MUD_RT_REPLACE_DIR");
    println!("cargo:rerun-if-env-changed=DXC");
    let sources = std::env::var_os("MUD_RT_REPLACE_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("nvidia").join("larp").join("shaders").join("replace"));
    let Some(out) = profile_dir().map(|d| d.join("shader-replace")) else {
        println!("cargo:warning=host ray tracing: OUT_DIR is not known; no replacement shaders are compiled");
        return;
    };
    // The run-time code looks here when no folder beside the program has them.
    println!("cargo:rustc-env=MUD_RT_REPLACE_BUILT={}", out.display());
    // (Named only when it is there: cargo runs a script again on every
    // build while a path it names is missing.)
    if sources.is_dir() {
        println!("cargo:rerun-if-changed={}", sources.display());
    }
    let Ok(entries) = std::fs::read_dir(&sources) else {
        // (Said only when asked for by name: a tree without larp's folder is usual.)
        if std::env::var_os("MUD_RT_REPLACE_DIR").is_some() {
            println!(
                "cargo:warning=host ray tracing: MUD_RT_REPLACE_DIR {} cannot be read; no replacement shaders",
                sources.display()
            );
        }
        prune(&out, &[]);
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    paths.sort();
    if let Err(e) = std::fs::create_dir_all(&out) {
        println!("cargo:warning=host ray tracing: {}: {e}; no replacement shaders", out.display());
        return;
    }
    let mut include = None;
    newest_include(&sources, &mut include);
    // What the output folder is to hold, and the sources still to compile.
    let mut wanted: Vec<String> = Vec::new();
    let mut work: Vec<(PathBuf, PathBuf, PathBuf, &'static str)> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for path in &paths {
        let (Some(name), Some(kind)) =
            (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|e| e.to_str()))
        else {
            continue;
        };
        if !matches!(kind, "hlsl" | "views" | "interface") {
            continue;
        }
        let Some(profile) = profile(name) else {
            warnings.push(format!(
                "{} is not named <16 hex digits>.<compute|pixel|vertex|mesh>.{kind}; left out",
                path.file_name().unwrap_or_default().to_string_lossy()
            ));
            continue;
        };
        let from = modified(path);
        if kind != "hlsl" {
            let to = out.join(format!("{name}.{kind}"));
            wanted.push(format!("{name}.{kind}"));
            if modified(&to) < from
                && let Err(e) = std::fs::copy(path, &to)
            {
                warnings.push(format!("{}: {e}", to.display()));
            }
            continue;
        }
        wanted.push(format!("{name}.dxil"));
        wanted.push(format!("{name}.dxc-errors.txt"));
        let to = out.join(format!("{name}.dxil"));
        if modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include) {
            continue;
        }
        work.push((path.clone(), to, out.join(format!("{name}.dxc-errors.txt")), profile));
    }
    prune(&out, &wanted);
    if !work.is_empty() {
        let compiler = dxc();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let failed = std::sync::Mutex::new(Vec::<Failed>::new());
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(work.len());
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((from, to, errors, profile)) = work.get(i) else { break };
                        if let Err(f) = compile(&compiler, from, to, errors, profile) {
                            let stop = matches!(f, Failed::NoCompiler(_));
                            failed.lock().unwrap_or_else(|e| e.into_inner()).push(f);
                            if stop {
                                // Nothing else will start either.
                                next.store(work.len(), std::sync::atomic::Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                });
            }
        });
        let failed = failed.into_inner().unwrap_or_else(|e| e.into_inner());
        if let Some(Failed::NoCompiler(why)) = failed.iter().find(|f| matches!(f, Failed::NoCompiler(_))) {
            warnings.push(format!("{why}; {} replacement shaders are not compiled", work.len()));
            // Outputs older than their sources are not served in their place.
            for (_, to, _, _) in &work {
                let _ = std::fs::remove_file(to);
            }
        }
        for f in &failed {
            if let Failed::Refused(why) = f {
                warnings.push(why.clone());
            }
        }
    }
    for w in &warnings {
        println!("cargo:warning=host ray tracing: {w}");
    }
}

/// Takes out of the output folder every file that is not in `wanted` and
/// is a replacement's (`<16 hex digits>.<stage>.<dxil|views|interface>` or
/// its errors file), so the folder holds what the sources make and no more.
fn prune(out: &Path, wanted: &[String]) {
    for entry in std::fs::read_dir(out).into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(file) = path.file_name().and_then(|n| n.to_str()) else { continue };
        let ours = [".dxil", ".views", ".interface", ".dxc-errors.txt", ".dxil.part"]
            .iter()
            .find_map(|suffix| file.strip_suffix(suffix))
            .is_some_and(|stem| profile(stem).is_some());
        if ours && !wanted.iter().any(|w| w == file) {
            let _ = std::fs::remove_file(&path);
        }
    }
}
