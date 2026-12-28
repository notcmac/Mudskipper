//! Exports the two data symbols the D3D12 loader reads to pick the Agility
//! SDK's runtime (`src/agility.rs`), and compiles the replacement shaders.
//!
//! The replacement shaders (`shaders/replace/`, its `README.md`) are loaded
//! by the layer from `target/shader-replace/`, compiled. They are compiled
//! here so that no build of the program leaves them out or behind their
//! sources: each `<16 hex>.<stage>.hlsl` into `<16 hex>.<stage>.dxil` when
//! that is missing or older than the source, any include (`*.hlsli`, `*.h`
//! under `shaders/`), or the compiler; and a `.views` or `.interface` file
//! beside a source of the same name is copied beside the output. A source
//! that uses `CMAC_RT_COUNTS` (itself or through an include) is compiled
//! once more with it defined, into `rt-counts/`: the diagnostic counters,
//! which only a diagnostics build of the layer loads. A file that fails,
//! is misnamed, or names no source, and a subdirectory under
//! `shaders/replace`, fails the build.
//!
//! The compiler is dxc: the one `DXC` names, else on a Windows host the
//! newest of the Windows Kits, else `dxc` on the path: the file `PATH` (with
//! `PATHEXT` on Windows) gives for it, as for a bare name in `DXC`
//! (`build_support/dxc_path.rs`). Flags: `-O3` (dxc's
//! default, stated); validation on, which also writes the container's hash
//! (native D3D12 refuses a container without one outside developer mode);
//! `-Qstrip_reflect` drops the reflection part, which no runtime reads;
//! `-Qstrip_debug` defensively ensures no debug container section is emitted
//! (without `-Zi`/`-Zs`, current SDK 10.0.26100 emits none, keeping `.dxil`
//! outputs byte-for-byte identical). The AMD 39f0 hand program's outputs then
//! have dxc's precise mark taken off their FMads in place
//! (`build_support/fmad_unmark.rs`); the composite 7c649c422f6208e4's are
//! copied the same way into `amd-fma-7c64/`, for AMD cards that ask for it.
//!
//! The script runs again when anything under `shaders/` changes, when the
//! resolved dxc.exe does (with `DXC`, and `PATH` and `PATHEXT` when the
//! compiler is found by them; one that is no file cannot be watched, and the
//! build warns), and when the output folder does: a compiled file
//! taken out of it (to see a fault go with a replacement) is put back by the
//! next build. A build that wrote into that folder is therefore followed by
//! one more run of the script, which writes nothing.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

/// The commit the program is built from, for the first line of its log
/// (`src/header.rs`): `CMAC_COMMIT` where the build sets it (a source
/// archive has no repository), else what git says of the checkout, with
/// `-dirty` when tracked files differ from it. "unknown" without either.
fn source_commit() {
    println!("cargo:rerun-if-env-changed=CMAC_COMMIT");
    println!("cargo:rerun-if-env-changed=CMAC_BUILD");
    let git = |args: &[&str]| -> Option<String> {
        let out = Command::new("git").args(args).output().ok()?;
        let text = String::from_utf8(out.stdout).ok()?;
        (out.status.success() && !text.trim().is_empty()).then(|| text.trim().to_owned())
    };
    // A commit or a checkout moves HEAD's log (a linked worktree has its own).
    for file in ["HEAD", "logs/HEAD"] {
        if let Some(path) = git(&["rev-parse", "--git-path", file]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let commit = std::env::var("CMAC_COMMIT").ok().filter(|c| !c.trim().is_empty()).or_else(|| {
        let commit = git(&["rev-parse", "--short=12", "HEAD"])?;
        let dirty = Command::new("git").args(["diff", "--quiet", "HEAD"]).status().is_ok_and(|s| !s.success());
        Some(if dirty { format!("{commit}-dirty") } else { commit })
    });
    let commit = commit.unwrap_or_else(|| "unknown".to_owned());
    let commit: String = commit.trim().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_')).collect();
    println!("cargo:rustc-env=CMAC_COMMIT_BUILT={commit}");
}

#[path = "build_support/shader_sources.rs"]
mod shader_sources;
#[path = "build_support/dxc_path.rs"]
mod dxc_path;
// 2026-12-22: the native ray tracing triangles' second form of six replacements.
#[path = "build_support/native_triangles.rs"]
mod native_triangles;
// 2026-12-26 (speed plan p05-s3): the AMD 39f0 hand program's FMads without dxc's precise mark.
#[path = "build_support/fmad_unmark.rs"]
mod fmad_unmark;
// 2026-12-27 (np-narrow): the runtime files' list, with the debug layer for test builds.
#[path = "build_support/runtimes.rs"]
mod runtimes;
use runtimes::Runtime;
use shader_sources::source_files;

fn main() {
    // (`cmac_counting`: the build that counts which code runs hot, `cmac-gpu`'s `counting.rs`,
    // 2026-12-26. Said here: the workspace's own file is part of every kept translation's key.)
    println!("cargo:rustc-check-cfg=cfg(cmac_counting)");
    // 2026-12-17. The launcher and Play must inherit the desktop token.
    // Only the explicit Ready Check helper requests elevation.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTUAC:level='asInvoker' uiAccess='false'");
    }
    println!("cargo:rerun-if-changed=build.rs");
    source_commit();
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKVersion,DATA");
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKPath,DATA");
        // A `winmm.dll` proxy beside the program is loaded by `mods::load_all`,
        // not while Windows starts the process: mods that read the host's
        // name then see `CMAC_HOST_NAME` (`src/host_name.rs`).
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:winmm.dll");
        // Windows reads `D3D12SDKVersion` when `d3d12.dll` is loaded: on
        // its first use, after `agility::choose` set it in `main`.
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:d3d12.dll");
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
        resources();
        runtime_files();
    }
    replacements();
}

/// Puts [`runtimes::RUNTIMES`] beside the program in a release build's folder
/// (`target/release`, or `target/<triple>/release`) where one is missing:
/// from the folder `CMAC_RUNTIME_DIR` names (each by its path there, or by
/// its file name alone), else from `target/runtime-cache`, else downloaded
/// into that cache, checked against its SHA-256 (`CMAC_RUNTIME_FETCH=0`: no
/// download). A file already there is kept. A release build that cannot get
/// one stops; other builds say so and go on (cmac then takes Windows' own
/// D3D12 runtime and reads pads through XInput and HID only).
///
/// 2026-12-27 (np-narrow): with `CMAC_RUNTIME_DEBUG_LAYER=1` (a test build's,
/// off by default) the Agility SDK's debug layer [`runtimes::DEBUG_LAYER`]
/// too, the same way, from the same pinned package; one it cannot get is
/// said and the build goes on. The launcher packs it only with
/// `MUD_CMAC_PACK_DEBUG_LAYER=1` (`apps/mudskipper/build.rs` `cmac_pack`).
fn runtime_files() {
    println!("cargo:rerun-if-env-changed=CMAC_RUNTIME_DIR");
    println!("cargo:rerun-if-env-changed=CMAC_RUNTIME_FETCH");
    println!("cargo:rerun-if-env-changed=CMAC_RUNTIME_DEBUG_LAYER");
    if std::env::var("PROFILE").as_deref() != Ok("release") {
        return;
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    // `<profile folder>/build/cmac-<hash>/out`.
    let Some(folder) = out.ancestors().nth(3).map(Path::to_path_buf) else {
        panic!("{}: no profile folder above the build script's output", out.display());
    };
    let named = std::env::var_os("CMAC_RUNTIME_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
    let fetch = !std::env::var("CMAC_RUNTIME_FETCH").is_ok_and(|v| matches!(v.trim(), "0" | "off"));
    let debug_layer = runtimes::debug_layer_asked(std::env::var("CMAC_RUNTIME_DEBUG_LAYER").ok().as_deref());
    let cache = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("target").join("runtime-cache");
    let mut failed = Vec::new();
    for (runtime, needed) in runtimes::placed(debug_layer) {
        let to = runtime.name.split('/').fold(folder.clone(), |path, part| path.join(part));
        // Deleting it runs this again.
        println!("cargo:rerun-if-changed={}", to.display());
        // (np-narrow review, 2026-12-27: the debug layer, never needed, is checked against its pin
        // wherever it came from; one that is not the pinned file is taken away, said, and placed
        // again from a source that is.)
        let pinned = |path: &Path| needed || runtimes::sha256_matches(runtime, file_sha256(path).ok().as_deref());
        if to.is_file() {
            if pinned(&to) {
                continue;
            }
            println!("cargo:warning={} beside cmac.exe is not the pinned file (SHA-256 not {}): placed again", runtime.name, runtime.sha256);
            let _ = std::fs::remove_file(&to);
        }
        let file_name = runtime.name.rsplit('/').next().expect("a file name");
        let from = match named.as_ref().and_then(|dir| {
            [runtime.name.split('/').fold(dir.clone(), |path, part| path.join(part)), dir.join(file_name)]
                .into_iter()
                .find(|p| p.is_file())
        }) {
            Some(from) => Ok(from),
            None => cached(runtime, &cache, fetch),
        };
        let placed = from.and_then(|from| {
            std::fs::create_dir_all(to.parent().expect("a folder"))
                .and_then(|()| std::fs::copy(&from, &to))
                .map(drop)
                .map_err(|e| format!("{} to {}: {e}", from.display(), to.display()))
                .and_then(|()| {
                    if pinned(&to) {
                        Ok(())
                    } else {
                        let _ = std::fs::remove_file(&to);
                        Err(format!("{} is not the pinned file (SHA-256 not {})", from.display(), runtime.sha256))
                    }
                })
        });
        match placed {
            Err(e) if needed => failed.push(format!("{}: {e}", runtime.name)),
            Err(e) => println!(
                "cargo:warning={} (CMAC_RUNTIME_DEBUG_LAYER) is not beside cmac.exe: {e}; CMAC_D3D12_DEBUG then gets no layer",
                runtime.name
            ),
            Ok(()) => {}
        }
    }
    if !failed.is_empty() {
        panic!(
            "cmac's runtime files are not beside cmac.exe in {}, so the launcher would be built without cmac:\n{}\n\
             Name a folder holding them in CMAC_RUNTIME_DIR, or let the build download them (CMAC_RUNTIME_FETCH unset)",
            folder.display(),
            failed.join("\n")
        );
    }
}

/// A file's SHA-256, lowercase hex, by Windows PowerShell's `Get-FileHash` (as [`cached`] checks a
/// download). For the debug layer from any source (np-narrow review, 2026-12-27).
fn file_sha256(path: &Path) -> Result<String, String> {
    let run = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "(Get-FileHash -Algorithm SHA256 -LiteralPath $env:RUNTIME_HASH_FILE).Hash",
        ])
        .env("RUNTIME_HASH_FILE", path)
        .output()
        .map_err(|e| format!("powershell.exe did not start ({e})"))?;
    if !run.status.success() {
        return Err(format!("Get-FileHash failed: {}", String::from_utf8_lossy(&run.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&run.stdout).trim().to_ascii_lowercase())
}

/// `runtime` from the cache, downloaded into it first where it is not there
/// and `fetch` allows: the archive is fetched, its entry taken out and its
/// SHA-256 checked by Windows PowerShell (no crate for it here); only a file
/// that matches is renamed into the cache, so one there is a checked one.
fn cached(runtime: &Runtime, cache: &Path, fetch: bool) -> Result<PathBuf, String> {
    let file_name = runtime.name.rsplit('/').next().expect("a file name");
    let dir = cache.join(&runtime.sha256[..16]);
    let path = dir.join(file_name);
    if path.is_file() {
        return Ok(path);
    }
    if !fetch {
        return Err(format!("not in {} and CMAC_RUNTIME_FETCH=0", dir.display()));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let archive = dir.join("archive.zip.part");
    let part = dir.join(format!("{file_name}.part"));
    let script = "$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'; \
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
        Invoke-WebRequest -UseBasicParsing -Uri $env:RUNTIME_FETCH_URL -OutFile $env:RUNTIME_FETCH_ARCHIVE; \
        Add-Type -AssemblyName System.IO.Compression.FileSystem; \
        $zip = [IO.Compression.ZipFile]::OpenRead($env:RUNTIME_FETCH_ARCHIVE); \
        try { $entry = $zip.GetEntry($env:RUNTIME_FETCH_ENTRY); if (-not $entry) { throw ('no ' + $env:RUNTIME_FETCH_ENTRY + ' in the archive') }; \
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $env:RUNTIME_FETCH_PART, $true) } finally { $zip.Dispose() }; \
        Remove-Item -LiteralPath $env:RUNTIME_FETCH_ARCHIVE; \
        (Get-FileHash -Algorithm SHA256 -LiteralPath $env:RUNTIME_FETCH_PART).Hash";
    let run = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .env("RUNTIME_FETCH_URL", runtime.url)
        .env("RUNTIME_FETCH_ARCHIVE", &archive)
        .env("RUNTIME_FETCH_ENTRY", runtime.entry)
        .env("RUNTIME_FETCH_PART", &part)
        .output()
        .map_err(|e| format!("powershell.exe did not start ({e})"))?;
    if !run.status.success() {
        return Err(format!("downloading {} failed: {}", runtime.url, String::from_utf8_lossy(&run.stderr).trim()));
    }
    let hash = String::from_utf8_lossy(&run.stdout).trim().to_ascii_lowercase();
    if hash != runtime.sha256 {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{} from {} has SHA-256 {hash}, not {}", runtime.entry, runtime.url, runtime.sha256));
    }
    std::fs::rename(&part, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// The program's own resources, as Mudskipper's build script makes them for
/// mudskipper.exe: Mudskipper's icon (`assets/mudskipper.ico`, a copy of
/// `apps/mudskipper/assets/mudskipper.ico`) as resource 1, which the title's
/// window, its taskbar button and Explorer show, and a version block named
/// "Mudskipper × CMAC" (Task Manager's name for the process; "CMAC" since
/// 2026-12-12, the user: (words left out). The file
/// itself stays cmac.exe, the user: (words left out)). Compiled by the
/// Windows SDK's `rc.exe`; without it the build goes on without them, said.
fn resources() {
    println!("cargo:rerun-if-changed=assets/mudskipper.ico");
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon = here.join("assets").join("mudskipper.ico");
    if !icon.is_file() {
        println!("cargo:warning={} is missing: cmac.exe is built without its icon", icon.display());
        return;
    }
    let Some(rc) = rc_exe() else {
        println!("cargo:warning=rc.exe (Windows SDK) was not found: cmac.exe is built without its icon");
        return;
    };
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let (major, minor, patch) = (number("CARGO_PKG_VERSION_MAJOR"), number("CARGO_PKG_VERSION_MINOR"), number("CARGO_PKG_VERSION_PATCH"));
    let path = icon.display().to_string().replace('\\', "\\\\");
    let script = format!(
        "#pragma code_page(65001)\n\
         1 ICON \"{path}\"\n\
         1 VERSIONINFO\n\
         FILEVERSION {major},{minor},{patch},0\n\
         PRODUCTVERSION {major},{minor},{patch},0\n\
         FILEOS 0x40004\n\
         FILETYPE 0x1\n\
         BEGIN\n\
           BLOCK \"StringFileInfo\"\n\
           BEGIN\n\
             BLOCK \"040904B0\"\n\
             BEGIN\n\
               VALUE \"FileDescription\", \"Mudskipper \u{00d7} CMAC\"\n\
               VALUE \"FileVersion\", \"{version}\"\n\
               VALUE \"InternalName\", \"cmac\"\n\
               VALUE \"OriginalFilename\", \"cmac.exe\"\n\
               VALUE \"ProductName\", \"Mudskipper \u{00d7} CMAC\"\n\
               VALUE \"ProductVersion\", \"{version}\"\n\
             END\n\
           END\n\
           BLOCK \"VarFileInfo\"\n\
           BEGIN\n\
             VALUE \"Translation\", 0x409, 1200\n\
           END\n\
         END\n"
    );
    let rc_file = out.join("cmac.rc");
    std::fs::write(&rc_file, script).expect("writing the resource script");
    let res = out.join("cmac.res");
    match Command::new(&rc).arg("/nologo").arg("/fo").arg(&res).arg(&rc_file).status() {
        Ok(status) if status.success() => println!("cargo:rustc-link-arg-bins={}", res.display()),
        Ok(status) => println!("cargo:warning={} failed ({status}): cmac.exe is built without its icon", rc.display()),
        Err(e) => println!("cargo:warning={} could not run ({e}): cmac.exe is built without its icon", rc.display()),
    }
}

/// The resource compiler: one on the path (a developer prompt), else the
/// newest Windows 10/11 SDK's.
fn rc_exe() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from)?.join("Windows Kits").join("10").join("bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&kits)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("10.")))
        .collect();
    versions.sort();
    versions.into_iter().rev().map(|v| v.join("x64").join("rc.exe")).find(|p| p.is_file())
}

/// A replacement's stage names and dxc's target profiles.
const STAGES: [(&str, &str); 4] = [("compute", "cs_6_6"), ("pixel", "ps_6_6"), ("vertex", "vs_6_6"), ("mesh", "ms_6_6")];

/// The target profile of a file named `<16 hex>.<stage>` (without its
/// extension); `None` for any other name.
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

/// Walks `dir` for the shaders' inputs: a rerun line for every file the
/// compile reads (sources, includes, and the `.views`/`.interface` copies),
/// and the newest include's modification time, since every `.hlsl` output
/// depends on any include.
fn shader_inputs(dir: &Path, newest: &mut Option<SystemTime>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            shader_inputs(&path, newest);
            continue;
        }
        let Some(kind) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        // (2026-12-18: and the `.promoted` declarations of `shaders/promoted`.)
        if !matches!(kind, "hlsl" | "hlsli" | "h" | "views" | "interface" | "promoted") {
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        if matches!(kind, "hlsli" | "h") {
            *newest = (*newest).max(modified(&path));
        }
    }
}

/// The compiler: a file's path wherever one can be told, so that it is
/// watched (`replacements`) and the file watched is the file run.
fn dxc() -> PathBuf {
    let named = std::env::var_os("DXC").filter(|d| !d.is_empty());
    if let Some(named) = &named
        && !dxc_path::is_bare(named)
    {
        return named.into();
    }
    if cfg!(windows) && named.is_none() {
        let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
        let mut found: Vec<PathBuf> = std::fs::read_dir(kits)
            .into_iter()
            .flatten()
            .flatten()
            .map(|version| version.path().join("x64").join("dxc.exe"))
            .filter(|exe| exe.is_file())
            .collect();
        found.sort();
        if let Some(newest) = found.pop() {
            return newest;
        }
    }
    // A bare name (`DXC=dxc`, or no `DXC` and no Windows Kits) is looked for
    // on the path here, not left to the system when dxc is started: cargo
    // watches files, so only a file found now can be watched, and a path
    // that changes gives another one.
    println!("cargo:rerun-if-env-changed=PATH");
    println!("cargo:rerun-if-env-changed=PATHEXT");
    let name = named.unwrap_or_else(|| "dxc".into());
    let path = std::env::var_os("PATH").unwrap_or_default();
    let pathext = cfg!(windows).then(|| std::env::var("PATHEXT").unwrap_or_default());
    dxc_path::on_path(&name, &path, pathext.as_deref(), Path::is_file).unwrap_or_else(|| name.into())
}

/// One file compiled; written beside the output and renamed, so a reader
/// never sees half a file, and on failure the old output stays. `includes`
/// names a folder dxc also looks in for a quoted include (2026-12-22: the AMD
/// builds compile a copy of the source kept in `OUT_DIR`, whose includes stay
/// in `shaders/replace`).
#[allow(clippy::too_many_arguments)]
fn compile(
    dxc: &Path,
    from: &Path,
    to: &Path,
    profile: &str,
    heap_size: Option<u32>,
    opt_flag: &str,
    defines: &[&str],
    includes: Option<&Path>,
) -> Result<(), String> {
    let part = to.with_extension("dxil.part");
    let mut command = Command::new(dxc);
    command.args([
        "-nologo",
        "-T",
        profile,
        "-E",
        "main",
        "-HV",
        "2021",
        "-enable-16bit-types",
        opt_flag,
        "-Qstrip_reflect",
        "-Qstrip_debug",
    ]);
    // A variant's own define (2026-12-10, the merge of upstream #5457 with the vodka ports): the
    // shadow atlas' layer layout (`SHADOW_ATLAS`), the cascade program's unsigned tile list, or the
    // diagnostic counters (`CMAC_RT_COUNTS=1`, into `rt-counts/`). Upstream's `rt_counts: bool` and
    // our list of defines are one parameter now, so every variant is built the same way.
    for define in defines {
        command.arg(format!("-D{define}"));
    }
    if let Some(size) = heap_size {
        // No -validator-version pin: dxc 1.8 (the current Windows SDK) rejects
        // 1.9, and the DXIL it emits is what every existing replacement uses.
        command.arg(format!("-DCMAC_VIEW_HEAP_SIZE={size}u"));
    }
    if let Some(dir) = includes {
        command.arg("-I").arg(dir);
    }
    let run = command
        .arg(from)
        .arg("-Fo")
        .arg(&part)
        .output()
        .map_err(|e| format!("dxc ({}) did not start: {e}; name the compiler in DXC", dxc.display()))?;
    if !run.status.success() {
        return Err(format!("{}:\n{}", from.display(), String::from_utf8_lossy(&run.stderr)));
    }
    std::fs::rename(&part, to).map_err(|e| format!("{}: {e}", to.display()))
}

/// How many dxc runs go at once. Large sources need no serial pass: dxc peaks
/// near 260 MB on the largest (3 MiB) source and near 110 MB on
/// `191ecaed66eea3b1`, so the default four workers stay near 1 GB. (#249 is the
/// driver's compiler at runtime, not dxc.)
fn parallel_jobs() -> usize {
    if let Ok(val) = std::env::var("CMAC_DXC_JOBS")
        && let Ok(n) = val.trim().parse::<usize>()
    {
        return n.clamp(1, 16);
    }
    std::thread::available_parallelism().map_or(2, |n| n.get().min(4))
}

// Upstream LarpCity #5457 (5ea84561, taken 2026-12-10) replaces the build-time `CMAC_RT_COUNTS=1`
// define this tree had from vodka (d582f18, c446437): a source that uses the RaytraceVBuffer lane
// counters is compiled both ways on every build, without them into `target/shader-replace` and
// with them into `rt-counts/`, which only a diagnostics build of the layer loads. So a plain build
// still ships them compiled out, as vodka does, and no stamp in `target/` decides the flavour.

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, its port of larpcity/larp #3096 by
/// eipastel (issue #2806), 2026-12-10: the seven replacements that write or read the ray-traced
/// local shadows' mask atlas. Each is also compiled with `CMAC_SHADOW_ATLAS_PACKED` into
/// `shadow-atlas-packed/` (and its `heap-2097152/`): the layer's layout of the atlas byte, which
/// the layer takes for all seven together with the translated writers' rules unless
/// `CMAC_SHADOW_ATLAS=console` (`cmac-gpu` `shader_replace`, `cmac-shader` `shadow_atlas_packed`).
/// The outputs beside the others keep the console's layout, as every older set has it.
const SHADOW_ATLAS: [&str; 7] = [
    "002e93a6cc2aa355.compute",
    "07c93bfb77fecebb.compute",
    "0e64f14fae060d04.compute",
    "96ccb14ef981fd85.compute",
    "b1eb5db361c10621.compute",
    "c07823591d4c66c0.compute",
    "dbdbf36298727135.compute",
];

/// 2026-12-22. From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), d43fc84, after #3916 and
/// fablinoo/kelvaroq: the replacements that write (`b8f3f7979d6bbc50`) or read the lighting tiles'
/// packed word. Each is also compiled with `CMAC_WIDE_TILES` into `wide-tiles/`, in every form its own
/// build has: the word with nine bits for the column, for pictures wider than 4,096 pixels. The layer
/// takes those of all sixteen together with the translated programs' rules, or none (`cmac-gpu`
/// `shader_replace`, `CMAC_WIDE_TILES`). The outputs beside the others keep the title's word.
const WIDE_TILES: [&str; 16] = [
    "1250dc0656b3c091.compute",
    "17829ac71aab4e8d.compute",
    "191ecaed66eea3b1.compute",
    "221925bf9ed4e06e.compute",
    "22f3f0f74693bff9.compute",
    "534b3645dd344ab2.compute",
    "693d1d787d4a22eb.compute",
    "7ec122fc9eedf367.compute",
    "813783478ebb80e6.compute",
    "a1b20bc47e3c9597.compute",
    "a41f0b553a07e79d.compute",
    "afeea48bbb9913ad.compute",
    "b8f3f7979d6bbc50.compute",
    "e8c962358d862e3f.compute",
    "fb515ca95d694c18.compute",
    "ffd9788ba9fec033.compute",
];

/// 2026-12-22. The graphics replacements an NVIDIA host keeps (`cmac-gpu` `shader_replace`,
/// `KEPT_ON_NVIDIA`). Each is also compiled with `CMAC_USER_ZERO` into `user-zero/` (and its
/// `heap-2097152/`): there it reads its user-data row at the row plus the dword the host sets to
/// 0 (`cmac-shader` `USER_ZERO`), as the translations do, because NVIDIA drivers can answer a read
/// of root constants at a row the code names with an older draw's values (LarpCity #2811). The
/// layer takes that build on an NVIDIA host and no other. The outputs beside the others read
/// their row as before.
const USER_ZERO: [&str; 2] = ["7c649c422f6208e4.pixel", "c3f65a5eb6b8cbb3.pixel"];

/// The replacement outputs' lock (vodka 2185717, GPL-3.0-or-later; 2026-12-11):
/// `path` opened with no sharing, so a second build's open fails with a
/// sharing violation until the first's handle is closed (at the end of
/// [`replacements`], or when its process ends, so no lock is left behind).
/// Waits for it, a tenth of a second at a time, for up to 30 minutes.
#[cfg(windows)]
fn replacement_lock(path: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    /// `ERROR_SHARING_VIOLATION`.
    const SHARING_VIOLATION: i32 = 32;
    let started = std::time::Instant::now();
    loop {
        match std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).share_mode(0).open(path) {
            Ok(file) => return file,
            Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) && started.elapsed() < std::time::Duration::from_secs(30 * 60) => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => panic!("{}: {e}", path.display()),
        }
    }
}

/// No lock elsewhere (this workspace builds on Windows; 2026-12-11).
#[cfg(not(windows))]
fn replacement_lock(_path: &Path) {}

/// The copy of replacement `name`'s `source` without `[noinline]` that its AMD builds compile
/// (2026-12-22, [`shader_sources::inlined`]), in `OUT_DIR/amd-inlined`, written only when what it
/// holds changes (so its time stays); `None` for a source without `[noinline]`.
fn amd_inlined_copy(source: &str, name: &str) -> Option<PathBuf> {
    let (text, n) = shader_sources::inlined(source);
    if n == 0 {
        return None;
    }
    let dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join(shader_sources::AMD_INLINED_DIR);
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    let copy = dir.join(format!("{name}.hlsl"));
    if std::fs::read_to_string(&copy).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(&copy, &text).unwrap_or_else(|e| panic!("{}: {e}", copy.display()));
    }
    Some(copy)
}

fn replacements() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let shaders = repo.join("shaders");
    let sources = shaders.join("replace");
    let out = repo.join("target").join("shader-replace");
    println!("cargo:rerun-if-changed={}", shaders.display());
    println!("cargo:rerun-if-changed={}", out.display());
    println!("cargo:rerun-if-env-changed=DXC");
    println!("cargo:rerun-if-env-changed=CMAC_DXC_JOBS");
    // The compiler is an input too: a newer dxc can emit different DXIL, and
    // an output kept from the old one would never be rebuilt. The compiler's
    // file is watched (`dxc` finds the one a bare name has on the path, and
    // watches `PATH` then); `DXC` itself is watched above. One that is no
    // file cannot be watched: say so, since its outputs are not rebuilt when
    // it is replaced.
    let compiler = dxc();
    if compiler.is_file() {
        println!("cargo:rerun-if-changed={}", compiler.display());
    } else {
        println!(
            "cargo:warning=dxc ({}) is not a file found by DXC, the Windows Kits or PATH: the compiler is not \
             cache-tracked, so replacing it does not rebuild target/shader-replace; name its file in DXC",
            compiler.display()
        );
    }
    let mut files = source_files(&sources).unwrap_or_else(|e| {
        panic!(
            "{e}; include `shaders/replace` (also in sparse checkouts); refusing incomplete build"
        )
    });
    // `source_files` lists one directory: a subdirectory under it would be
    // skipped without a word, so refuse it instead of building a smaller set.
    for path in &files {
        if path.is_dir() {
            panic!(
                "{}: subdirectories under shaders/replace are not compiled; move its files up",
                path.display()
            );
        }
    }
    files.sort();
    std::fs::create_dir_all(&out).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    // Debug, release and test builds share this output, even with separate
    // Cargo target folders: the freshness check and the writes are serialised
    // so another build cannot rename the same staging file under this one.
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 2185717, 2026-12-11; held
    // until the end of this function. (Vodka's `File::lock` is newer than this
    // workspace's minimum Rust version: [`replacement_lock`] opens the file
    // unshared instead.)
    let _lock = replacement_lock(&repo.join("target").join("shader-replace.lock"));
    let mut include = None;
    shader_inputs(&shaders, &mut include);
    // The compiler and build script are inputs like an include: an output older
    // than either is rebuilt, so a dxc or compile-flag update does not keep stale DXIL.
    if compiler.is_file() {
        include = include.max(modified(&compiler));
    }
    include = include.max(modified(&Path::new(env!("CARGO_MANIFEST_DIR")).join("build.rs")));
    let mut failed: Vec<String> = Vec::new();
    // (the last: a variant's own define, `SHADOW_ATLAS`, the tile list or `CMAC_RT_COUNTS=1`, 2026-12-10)
    // (2026-12-22: the source owned, for the AMD builds' copies in `OUT_DIR`, [`amd_inlined_copy`])
    #[allow(clippy::type_complexity)]
    let mut jobs: Vec<(PathBuf, PathBuf, &'static str, Option<u32>, &'static str, Option<&'static str>)> = Vec::new();
    // 2026-12-22. The AMD builds (`amd-inlined/`, [`shader_sources::inlined`]): the outputs the
    // sources with `[noinline]` have there; any other `.dxil` there is removed below.
    let amd_dir = out.join(shader_sources::AMD_INLINED_DIR);
    let mut amd_wanted: Vec<PathBuf> = Vec::new();
    for path in &files {
        let (Some(name), Some(kind)) =
            (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|e| e.to_str()))
        else {
            continue;
        };
        if !matches!(kind, "hlsl" | "views" | "interface") {
            continue;
        }
        let Some(profile) = profile(name) else {
            failed.push(format!("{}: not named <16 hex digits>.<compute|pixel|vertex|mesh>.{kind}", path.display()));
            continue;
        };
        let from = modified(path);
        if kind != "hlsl" {
            // A `.views`/`.interface` is data for the `.hlsl` of the same
            // name (the stem): one without it would be copied for nothing.
            let source = sources.join(format!("{name}.hlsl"));
            if !source.is_file() {
                failed.push(format!(
                    "{}: no source named {}",
                    path.display(),
                    source.display()
                ));
                continue;
            }
            let to = out.join(format!("{name}.{kind}"));
            if modified(&to) < from
                && let Err(e) = std::fs::copy(path, &to)
            {
                failed.push(format!("{}: {e}", to.display()));
            }
            continue;
        }
        let source = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let uses_layout = source.lines().any(|line| {
            line.trim_start().starts_with("#include") && line.contains("view_heap_layout.hlsli")
        });
        // The diagnostic RT position counters (u252 atomics) are compiled only
        // with `-DCMAC_RT_COUNTS=1`. Every build compiles a source that uses
        // the define (itself or through an include) both ways: without it into
        // the folder, and with it into `rt-counts/`, which only a diagnostics
        // build of the layer reads (`shader_replace`). So neither flavour of
        // the program reads the other's, whichever was built last; the
        // counters are added in diagnostics runs only.
        let uses_rt_counts = shader_sources::mentions(&source, &sources, "CMAC_RT_COUNTS", &mut |include| {
            std::fs::read_to_string(include).ok()
        });
        let needs_nvidia_od = name == "191ecaed66eea3b1.compute";
        // The shadow atlas' seven: a second build in the layer's layout (2026-12-10, `SHADOW_ATLAS`).
        let atlas = SHADOW_ATLAS.contains(&name).then_some("CMAC_SHADOW_ATLAS_PACKED");
        let atlas_dir = out.join("shadow-atlas-packed");
        // The two an NVIDIA host keeps: a second build with the host's zero in its row (2026-12-22, `USER_ZERO`).
        let zero = USER_ZERO.contains(&name).then_some("CMAC_USER_ZERO");
        let zero_dir = out.join("user-zero");
        // The lighting tiles' sixteen: a second build with the wider word (2026-12-22, `WIDE_TILES`).
        let tiles = WIDE_TILES.contains(&name).then(|| out.join("wide-tiles"));
        let counted = out.join("rt-counts");
        // 2026-12-15: keep both GI experiments beside the original replacements.
        // The CPU and GPU must agree about the slot packing and heap size.
        let gi = matches!(name, "2dc364df5d3278b8.compute" | "34fb51b8a0312e82.compute");
        let gi_dir = out.join("gi-slots-v1");
        // 2026-12-15: isolate the extra translucent pass and reduced probe
        // work so the earlier GI trial remains available for a direct A/B.
        let gi2 = gi || name == "940c2635dc1312f4.compute";
        let gi2_dir = out.join("gi-slots-v2");
        // 2026-12-16: only the five local-shadow tracers share the candidate
        // filter. Keep both of its packed-atlas variants separate so neither
        // the ordinary packed set nor the console layout changes.
        let shadow_trial = atlas.is_some() && uses_layout && source.contains("#include \"trace_shadow_rays.hlsli\"");
        let shadow_dir = out.join("rev9-shadows");
        let lds_trim = shader_sources::AMD_LDS_TRIM.iter().any(|(n, ..)| *n == name);
        let lean = shader_sources::AMD_LEAN.contains(&name);
        let variants: Vec<(PathBuf, Option<u32>, &str, Option<&'static str>)> = [
            (out.clone(), uses_layout.then_some(1_000_000), "-O3", None),
        ]
        .into_iter()
        .chain(uses_layout.then(|| (out.join("heap-2097152"), Some(2_097_152), "-O3", None)))
        .chain(gi.then(|| (gi_dir.clone(), Some(1_000_000), "-O3", Some("CMAC_GI_SLOTS_V1"))))
        .chain(gi.then(|| (gi_dir.join("heap-2097152"), Some(2_097_152), "-O3", Some("CMAC_GI_SLOTS_V1"))))
        .chain(gi2.then(|| (gi2_dir.clone(), Some(1_000_000), "-O3", Some("CMAC_GI_SLOTS_V2"))))
        .chain(gi2.then(|| (gi2_dir.join("heap-2097152"), Some(2_097_152), "-O3", Some("CMAC_GI_SLOTS_V2"))))
        .chain(needs_nvidia_od.then(|| (out.join("nvidia-od"), uses_layout.then_some(1_000_000), "-Od", None)))
        .chain((needs_nvidia_od && uses_layout).then(|| {
            (out.join("nvidia-od").join("heap-2097152"), Some(2_097_152), "-Od", None)
        }))
        .chain(atlas.map(|define| (atlas_dir.clone(), uses_layout.then_some(1_000_000), "-O3", Some(define))))
        .chain(atlas.filter(|_| uses_layout).map(|define| {
            (atlas_dir.join("heap-2097152"), Some(2_097_152), "-O3", Some(define))
        }))
        .chain(zero.map(|define| (zero_dir.clone(), uses_layout.then_some(1_000_000), "-O3", Some(define))))
        .chain(zero.filter(|_| uses_layout).map(|define| {
            (zero_dir.join("heap-2097152"), Some(2_097_152), "-O3", Some(define))
        }))
        // 2026-12-23. The five local shadow traces once more with their dead groupshared dwords
        // left out (`CMAC_LDS_TRIM`, which implies the layer's atlas layout), into `amd-lds/` and
        // its `heap-2097152/`: only an AMD card reads them (`cmac-gpu` `shader_replace`,
        // `CMAC_AMD_LDS_TRIM`), so every other output stays byte for byte what it was.
        .chain(lds_trim.then(|| {
            (out.join(shader_sources::AMD_LDS_DIR), uses_layout.then_some(1_000_000), "-O3", Some(shader_sources::LDS_TRIM_DEFINE))
        }))
        .chain((lds_trim && uses_layout).then(|| {
            (out.join(shader_sources::AMD_LDS_DIR).join("heap-2097152"), Some(2_097_152), "-O3", Some(shader_sources::LDS_TRIM_DEFINE))
        }))
        // 2026-12-25 (the cut plan's X8 / P11-K10). The register-lean AMD builds into `amd-lean/`:
        // only an AMD card whose `CMAC_AMD_LEAN_REPLACE` names the program reads them.
        .chain(lean.then(|| {
            (out.join(shader_sources::AMD_LEAN_DIR), uses_layout.then_some(1_000_000), "-O3", Some(shader_sources::LEAN_DEFINE))
        }))
        .chain((lean && uses_layout).then(|| {
            (out.join(shader_sources::AMD_LEAN_DIR).join("heap-2097152"), Some(2_097_152), "-O3", Some(shader_sources::LEAN_DEFINE))
        }))
        // 2026-12-25. 6d7f once more with its AMD register step (`CMAC_AMD_REGS_6D7F`), into
        // `amd-regs-6d7f/` and its `heap-2097152/`: only an AMD card with the switch on reads them.
        .chain((name == shader_sources::AMD_REGS_6D7F).then(|| {
            (out.join(shader_sources::AMD_REGS_6D7F_DIR), uses_layout.then_some(1_000_000), "-O3", Some(shader_sources::AMD_REGS_6D7F_DEFINE))
        }))
        .chain((name == shader_sources::AMD_REGS_6D7F && uses_layout).then(|| {
            (out.join(shader_sources::AMD_REGS_6D7F_DIR).join("heap-2097152"), Some(2_097_152), "-O3", Some(shader_sources::AMD_REGS_6D7F_DEFINE))
        }))
        // 2026-12-26 (speed plan sc-gpu-21). 6d7f once more with its views' reads merged into one
        // waterfall each (`CMAC_AMD_6D7F_HEAP_MERGE`), into `amd-heap-6d7f/` and its `heap-2097152/`:
        // only an AMD card with the switch on reads them; every other output stays what it was.
        .chain((name == shader_sources::AMD_REGS_6D7F).then(|| {
            (out.join(shader_sources::AMD_HEAP_6D7F_DIR), uses_layout.then_some(1_000_000), "-O3", Some(shader_sources::AMD_HEAP_6D7F_DEFINE))
        }))
        .chain((name == shader_sources::AMD_REGS_6D7F && uses_layout).then(|| {
            (out.join(shader_sources::AMD_HEAP_6D7F_DIR).join("heap-2097152"), Some(2_097_152), "-O3", Some(shader_sources::AMD_HEAP_6D7F_DEFINE))
        }))
        .chain(shadow_trial.then(|| (shadow_dir.clone(), Some(1_000_000), "-O3", Some("CMAC_REV9_SHADOWS"))))
        .chain(shadow_trial.then(|| {
            (shadow_dir.join("heap-2097152"), Some(2_097_152), "-O3", Some("CMAC_REV9_SHADOWS"))
        }))
        // From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, 2026-12-10: the cascade shadow
        // program's builds with its tile list as an unsigned view (`CMAC_TILE_LIST_UINT`), in
        // `tile-list-uint/` with the same four variants as its own (both heap sizes, `-O3` and the
        // `-Od` sidecar). The layer takes them unless `CMAC_TILE_LIST_UINT=0` (`cmac-gpu`
        // `shader_replace`); the outputs beside the others keep the float handle, as older sets.
        .chain(
            needs_nvidia_od
                .then(|| {
                    let dir = out.join("tile-list-uint");
                    let define = Some("CMAC_TILE_LIST_UINT");
                    let wide = uses_layout.then_some(Some(2_097_152));
                    [
                        Some((dir.clone(), uses_layout.then_some(1_000_000), "-O3", define)),
                        wide.map(|size| (dir.join("heap-2097152"), size, "-O3", define)),
                        Some((dir.join("nvidia-od"), uses_layout.then_some(1_000_000), "-Od", define)),
                        wide.map(|size| (dir.join("nvidia-od").join("heap-2097152"), size, "-Od", define)),
                    ]
                })
                .into_iter()
                .flatten()
                .flatten(),
        )
        // The lighting tiles' sixteen with the wider word, in the forms the program's own build has; for
        // the cascade shadow program also those with its tile list as an unsigned view (one define for
        // both, `CMAC_WIDE_TILES_UINT`) (2026-12-22, `WIDE_TILES`).
        .chain(tiles.into_iter().flat_map(|dir| {
            let mut forms = Vec::new();
            let uint = needs_nvidia_od.then(|| (dir.join("tile-list-uint"), "CMAC_WIDE_TILES_UINT"));
            for (dir, define) in [(dir, "CMAC_WIDE_TILES")].into_iter().chain(uint) {
                let od = needs_nvidia_od.then(|| (dir.join("nvidia-od"), "-Od"));
                for (dir, opt) in [(dir.clone(), "-O3")].into_iter().chain(od) {
                    if uses_layout {
                        forms.push((dir.join("heap-2097152"), Some(2_097_152), opt, Some(define)));
                    }
                    forms.push((dir, uses_layout.then_some(1_000_000), opt, Some(define)));
                }
            }
            forms
        }))
        // Upstream #5457 (with the merge, 2026-12-10): a source that uses the counters is built
        // once more with them, into `rt-counts/`, which only a diagnostics build reads.
        .chain(uses_rt_counts.then(|| (counted.clone(), uses_layout.then_some(1_000_000), "-O3", Some("CMAC_RT_COUNTS=1"))))
        .chain((uses_rt_counts && uses_layout).then(|| {
            (counted.join("heap-2097152"), Some(2_097_152), "-O3", Some("CMAC_RT_COUNTS=1"))
        }))
        .collect();
        for (dir, heap_size, opt_flag, variant_define) in variants {
            std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            let to = dir.join(format!("{name}.dxil"));
            if modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include) {
                continue;
            }
            jobs.push((path.clone(), to, profile, heap_size, opt_flag, variant_define));
        }
        // 2026-12-22 (one engine for both makers). A source with `[noinline]` is also compiled
        // for AMD cards from a copy without it (ported from Mudskipper's AMD engine,
        // `crates/mudskipper-gpu/build.rs` `inlined`): AMD's compiler takes no out-of-line
        // calls, and the driver removes the device as it makes the pipeline (0x887A0020,
        // `shaders/replace/README.md`). Into `amd-inlined/` (and its `heap-2097152/`), which only
        // an AMD card reads; the outputs beside the others stay as they were.
        if let Some(copy) = amd_inlined_copy(&source, name) {
            let builds = [(amd_dir.clone(), uses_layout.then_some(1_000_000))]
                .into_iter()
                .chain(uses_layout.then(|| (amd_dir.join("heap-2097152"), Some(2_097_152))));
            for (dir, heap_size) in builds {
                std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
                let to = dir.join(format!("{name}.dxil"));
                amd_wanted.push(to.clone());
                let copied = modified(&copy);
                if modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include && Some(made) >= copied) {
                    continue;
                }
                jobs.push((copy.clone(), to, profile, heap_size, "-O3", None));
            }
        }
    }
    // An AMD build whose source has no `[noinline]` now (or no source) is removed, so an AMD
    // card never takes an old program in place of the replacement (2026-12-22).
    for dir in [amd_dir.clone(), amd_dir.join("heap-2097152")] {
        for path in std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()) {
            if path.extension().is_some_and(|e| e == "dxil")
                && !amd_wanted.contains(&path)
                && let Err(e) = std::fs::remove_file(&path)
            {
                failed.push(format!("{}: {e} (an AMD build whose source has no [noinline])", path.display()));
            }
        }
    }
    // 2026-12-15: one shared vertex variant for verified direct tile draws.
    // Keep it outside the automatic replacement set, including wide heaps.
    let tiles = shaders.join("rev7-tiles.vertex.hlsl");
    // 2026-12-15: keep the dual-triangle selector in its own folder so a
    // stale direct-only program cannot handle a pair of indirect calls.
    for (sub, size, mode) in [
        ("rev7-tiles", None, None),
        ("rev7-tiles/heap-2097152", Some(2_097_152), None),
        ("rev8-tiles", None, Some("CMAC_TILE_PAIRED")),
        ("rev8-tiles/heap-2097152", Some(2_097_152), Some("CMAC_TILE_PAIRED")),
    ] {
        let dir = out.join(sub);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        let to = dir.join("25ebc92075b62822.vertex.dxil");
        if !modified(&to).is_some_and(|made| Some(made) >= modified(&tiles) && Some(made) >= include) {
            jobs.push((tiles.clone(), to, "vs_6_6", size, "-O3", mode));
        }
    }
    // 2026-12-18. The promoted forms of replacements (`shaders/promoted`, from vodka,
    // skuza-oss/vodka, GPL-3.0-or-later, 0.7.7): each `<hash>.<stage>.hlsl` compiled into
    // `promoted/`, with the `<hash>.<stage>.promoted` beside it that declares its bindings.
    // In a folder of their own, which the layer reads only with `CMAC_PROMOTE_REPLACED`
    // (`cmac-gpu` `shader_replace`): the replacements' own outputs are what they were.
    let promoted_out = out.join("promoted");
    let mut promoted_sources = source_files(&shaders.join("promoted")).unwrap_or_default();
    promoted_sources.sort();
    for path in &promoted_sources {
        let (Some(name), Some(kind)) =
            (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|e| e.to_str()))
        else {
            continue;
        };
        if !matches!(kind, "hlsl" | "promoted") {
            continue;
        }
        let Some(profile) = profile(name) else {
            failed.push(format!("{}: not named <16 hex digits>.<compute|pixel|vertex|mesh>.{kind}", path.display()));
            continue;
        };
        std::fs::create_dir_all(&promoted_out).unwrap_or_else(|e| panic!("{}: {e}", promoted_out.display()));
        let from = modified(path);
        if kind == "promoted" {
            let to = promoted_out.join(format!("{name}.promoted"));
            if modified(&to) < from
                && let Err(e) = std::fs::copy(path, &to)
            {
                failed.push(format!("{}: {e}", to.display()));
            }
            continue;
        }
        let to = promoted_out.join(format!("{name}.dxil"));
        if !modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include) {
            jobs.push((path.clone(), to, profile, None, "-O3", None));
        }
    }
    // 2026-12-26 (speed plan p09-g1-a). The AMD-only replacement of a program that has none in
    // `shaders/replace` (`shaders/amd-raybin`, 2809's parallel ray-bin scan): compiled for both heaps
    // into `amd-raybin/` and its `heap-2097152/`, never into the folder itself, which only an AMD
    // card with `CMAC_AMD_RAYBIN_SCAN` reads (`cmac-gpu` `shader_replace`). Every other output and the
    // folder's own set stay what they were.
    // (2026-12-27, the next plan's onewave-4: 9d1d's light one-wave form beside it, read only with
    // `CMAC_AMD_RAYBIN_9D1D` as well.)
    let raybin_out = out.join(shader_sources::AMD_RAYBIN_DIR);
    for program in [shader_sources::AMD_RAYBIN, shader_sources::AMD_RAYBIN_9D1D] {
        let raybin_src = shaders.join(shader_sources::AMD_RAYBIN_DIR).join(format!("{program}.hlsl"));
        if !raybin_src.is_file() {
            failed.push(format!("{}: missing (an AMD ray-bin replacement's source)", raybin_src.display()));
            continue;
        }
        let from = modified(&raybin_src);
        for (dir, size) in [(raybin_out.clone(), 1_000_000), (raybin_out.join("heap-2097152"), 2_097_152)] {
            std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            let to = dir.join(format!("{program}.dxil"));
            if !modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include) {
                jobs.push((raybin_src.clone(), to, "cs_6_6", Some(size), "-O3", None));
            }
        }
    }
    // 2026-12-26 (speed plan p05-s3). The AMD-only hand program for 39f0e9aeb156a61c, which has no
    // replacement in `shaders/replace` (`shaders/amd-39f0`, its `.hlsli` parts beside it, which
    // `shader_inputs` counts as includes): compiled as 2809's, for both heaps, no define, into
    // `amd-39f0/` and its `heap-2097152/`, never into the folder itself, which only an AMD card with
    // `CMAC_AMD_39F0_HAND` reads (`cmac-gpu` `shader_replace`). Every other output and the folder's
    // own set stay what they were.
    let hand_39f0_out = out.join(shader_sources::AMD_39F0_DIR);
    let hand_39f0_src = shaders.join(shader_sources::AMD_39F0_DIR).join(format!("{}.hlsl", shader_sources::AMD_39F0));
    if !hand_39f0_src.is_file() {
        failed.push(format!("{}: missing (the AMD 39f0 hand program's source)", hand_39f0_src.display()));
    } else {
        let from = modified(&hand_39f0_src);
        for (dir, size) in [(hand_39f0_out.clone(), 1_000_000), (hand_39f0_out.join("heap-2097152"), 2_097_152)] {
            std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            let to = dir.join(format!("{}.dxil", shader_sources::AMD_39F0));
            if !modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include) {
                jobs.push((hand_39f0_src.clone(), to, "cs_6_6", Some(size), "-O3", None));
            }
        }
    }
    // 2026-12-28 (translator plan phase 3). The AMD-only hand programs (`shaders/amd-hand`,
    // `<hash>.<stage>.hlsl` with optional `.views` / `.interface` beside them and `.hlsli` parts,
    // which `shader_inputs` counts as includes): each compiled as 39f0's, for both heaps, no define,
    // into `amd-hand/` and its `heap-2097152/`, with its sidecars copied beside both builds; never
    // into the folder itself, which only an AMD card with `CMAC_AMD_HAND` reads (`cmac-gpu`
    // `shader_replace`). An output whose source is gone is removed, so no old build is taken. An
    // empty folder (or none) builds nothing.
    let hand_out = out.join(shader_sources::AMD_HAND_DIR);
    let hand_dirs = [(hand_out.clone(), 1_000_000), (hand_out.join("heap-2097152"), 2_097_152)];
    let hand_sources = shader_sources::hand_sources(&shaders.join(shader_sources::AMD_HAND_DIR));
    for (name, why) in &hand_sources.bad {
        failed.push(format!("{}: {why}", shaders.join(shader_sources::AMD_HAND_DIR).join(name).display()));
    }
    for (dir, size) in &hand_dirs {
        std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        for stale in shader_sources::hand_stale(dir, &hand_sources.outputs) {
            let _ = std::fs::remove_file(dir.join(stale));
        }
        for (stem, profile) in &hand_sources.programs {
            let src = shaders.join(shader_sources::AMD_HAND_DIR).join(format!("{stem}.hlsl"));
            let from = modified(&src);
            let to = dir.join(format!("{stem}.dxil"));
            if !modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include) {
                jobs.push((src, to, *profile, Some(*size), "-O3", None));
            }
        }
        for sidecar in &hand_sources.sidecars {
            let (src, to) = (shaders.join(shader_sources::AMD_HAND_DIR).join(sidecar), dir.join(sidecar));
            if std::fs::read(&src).ok() != std::fs::read(&to).ok()
                && let Err(e) = std::fs::copy(&src, &to)
            {
                failed.push(format!("{}: {e}", to.display()));
            }
        }
    }
    // 2026-12-22. The native ray tracing triangles (`cmac-gpu` `rt/native.rs`; from LARP More Better
    // v0.8.1, GPL-3.0-or-later): the six replacements that read a hit's triangle, each compiled once
    // more from its source with the driver's answer in place of our copy (`build_support/
    // native_triangles.rs`), and the program of the card's self test. In a folder of their own; the
    // outputs beside the others are what they were. A source it cannot rewrite is said and left out,
    // and the layer then copies the positions as before.
    println!("cargo:rerun-if-changed=build_support/native_triangles.rs");
    let native_out = out.join("native-triangles");
    let native_wide = native_out.join("heap-2097152");
    std::fs::create_dir_all(&native_wide).unwrap_or_else(|e| panic!("{}: {e}", native_wide.display()));
    let native_from = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("native-triangles");
    std::fs::create_dir_all(&native_from).unwrap_or_else(|e| panic!("{}: {e}", native_from.display()));
    let native_include =
        include.max(modified(&Path::new(env!("CARGO_MANIFEST_DIR")).join("build_support").join("native_triangles.rs")));
    let native_probe = shaders.join("native-triangles-probe.compute.hlsl");
    let mut native_sources = vec![(native_probe.clone(), modified(&native_probe), native_out.join("0000000000000098.compute.dxil"), None)];
    for name in native_triangles::PROGRAMS {
        let source = sources.join(format!("{name}.hlsl"));
        let outputs = [(&native_out, 1_000_000), (&native_wide, 2_097_152)].map(|(dir, size)| (dir.join(format!("{name}.dxil")), size));
        let rewritten = std::fs::read_to_string(&source).map_err(|e| e.to_string()).and_then(|text| native_triangles::rewrite(&text));
        match rewritten {
            Ok(text) => {
                let path = native_from.join(format!("{name}.hlsl"));
                std::fs::write(&path, text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                for (to, size) in outputs {
                    native_sources.push((path.clone(), modified(&source), to, Some(size)));
                }
            }
            Err(why) => {
                println!("cargo:warning=native ray tracing triangles left out: {}: {why}", source.display());
                for (to, _) in outputs {
                    let _ = std::fs::remove_file(to);
                }
            }
        }
    }
    for (path, from, to, size) in &native_sources {
        if !modified(to).is_some_and(|made| Some(made) >= *from && Some(made) >= native_include) {
            jobs.push((path.clone(), to.clone(), "cs_6_6", *size, "-O3", None));
        }
    }
    if !jobs.is_empty() {
        // Every job runs in the pool (see `parallel_jobs`), largest first, so
        // the longest compiles never start last and run alone.
        jobs.sort_by_cached_key(|(from, ..)| std::cmp::Reverse(std::fs::metadata(from).map_or(0, |m| m.len())));
        let workers = parallel_jobs().min(jobs.len());
        let next = AtomicUsize::new(0);
        let compile_failed = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&(ref from, ref to, profile, heap_size, opt_flag, variant_define)) = jobs.get(index) else {
                            break;
                        };
                        // (the variant's own define, if any, 2026-12-10; an AMD build's copy in
                        // `OUT_DIR` finds its includes in the sources' folder, 2026-12-22)
                        let includes = (!from.starts_with(&shaders)).then_some(sources.as_path());
                        if let Err(e) =
                            compile(&compiler, from, to, profile, heap_size, opt_flag, variant_define.as_slice(), includes)
                        {
                            compile_failed.lock().unwrap().push((index, e));
                        }
                    }
                });
            }
        });
        let mut compile_failed = compile_failed.into_inner().unwrap();
        compile_failed.sort_by_key(|(index, _)| *index);
        failed.extend(compile_failed.into_iter().map(|(_, e)| e));
    }
    // 2026-12-26 (speed plan p05-s3). The hand program makes its float locals `precise` so that dxc
    // adds no fast-math flags, and dxc then marks each FMad that feeds them with `!dx.precise`, which
    // AMD's compiler lowers as a multiply and an add (two roundings) where the translation's unmarked
    // FMads become one fused multiply-add (one rounding). So both outputs have that mark taken off
    // their FMads, and off nothing else, with the container's sizes and hashes written again
    // (`build_support/fmad_unmark.rs`). Run on every build, not only after a compile, so that an
    // output compiled before this step is put right too; an output with no marked FMad is not written.
    println!("cargo:rerun-if-changed=build_support/fmad_unmark.rs");
    if hand_39f0_src.is_file() {
        for dir in [hand_39f0_out.clone(), hand_39f0_out.join("heap-2097152")] {
            let to = dir.join(format!("{}.dxil", shader_sources::AMD_39F0));
            if to.is_file()
                && let Err(e) = fmad_unmark::unmark_file(&to)
            {
                failed.push(e);
            }
        }
    }
    // 2026-12-28 (translator plan phase 3). The hand programs' builds likewise (an output with no marked
    // FMad is not written): their FMads fuse as the translation's do.
    for (dir, _) in &hand_dirs {
        for (stem, _) in &hand_sources.programs {
            let to = dir.join(format!("{stem}.dxil"));
            if to.is_file()
                && let Err(e) = fmad_unmark::unmark_file(&to)
            {
                failed.push(e);
            }
        }
    }
    // 2026-12-28 (the to-do list's X16). The composite's own two builds once more, with dxc's
    // precise mark taken off their FMads and off nothing else (the same step), into `amd-fma-7c64/`
    // and its `heap-2097152/`, never into the folder itself: only an AMD card with
    // `CMAC_AMD_COMPOSITE_FMA` reads them (`cmac-gpu` `shader_replace`), so every other output and
    // NVIDIA's `user-zero/` build stay what they were. Its source writes `precise` on 15 of its mads,
    // and dxc carries the mark back onto 170 of its 177 FMads; RGA gfx1100: 1,230 -> 1,060 VALU.
    if failed.is_empty() {
        let name = format!("{}.dxil", shader_sources::AMD_FMA_7C64);
        let fused = out.join(shader_sources::AMD_FMA_7C64_DIR);
        for (from, to) in [(out.clone(), fused.clone()), (out.join("heap-2097152"), fused.join("heap-2097152"))] {
            if let Err(e) = fused_copy(&from.join(&name), &to.join(&name)) {
                failed.push(e);
            }
        }
    }
    assert!(failed.is_empty(), "replacement shaders:\n{}", failed.join("\n"));
}

/// 2026-12-28 (X16). `to` = `from` with its FMads unmarked (`fmad_unmark`), written only when its
/// bytes differ from what is there (so the watched folder settles); with no `from`, any old `to` is
/// removed, so an AMD card never takes a build of a source that is gone. A rewrite that leaves a
/// marked FMad, or changes the count of FMads or of other marks, is an error.
fn fused_copy(from: &Path, to: &Path) -> Result<(), String> {
    let Ok(data) = std::fs::read(from) else {
        return match std::fs::remove_file(to) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", to.display())),
            _ => Ok(()),
        };
    };
    let (out, counts) = fmad_unmark::unmark_fmad(&data, true).map_err(|e| format!("{}: {e}", from.display()))?;
    let after = fmad_unmark::count(&out).map_err(|e| format!("{} (after): {e}", to.display()))?;
    if after.fmad_precise != 0 || after.fmad != counts.fmad || after.precise + counts.unmarked != counts.precise {
        return Err(format!("{}: the rewrite left {after:?} from {counts:?}", to.display()));
    }
    if std::fs::read(to).is_ok_and(|have| have == out) {
        return Ok(());
    }
    let dir = to.parent().expect("a file in a folder");
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let part = to.with_extension("dxil.part");
    std::fs::write(&part, &out).map_err(|e| format!("{}: {e}", part.display()))?;
    std::fs::rename(&part, to).map_err(|e| format!("{}: {e}", to.display()))
}
