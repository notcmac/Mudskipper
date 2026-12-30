//! The executable's own resources: Mudskipper's icon (`assets/mudskipper.ico`,
//! the project's logo; docs/asset-policy.md) and a version block, compiled by
//! the Windows SDK's `rc.exe` and linked into `mudskipper.exe`. Explorer, the
//! taskbar and the windows (the launcher's and the game's) show the icon.
//! Without `rc.exe` the build goes on without them, said once.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    // 2026-12-17. The launcher and Play must inherit the desktop token.
    // Only the explicit Ready Check helper requests elevation.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTUAC:level='asInvoker' uiAccess='false'");
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/mudskipper.ico");
    // Whether this tree's cmac reads and writes cache packs (2026-12-22): the
    // launcher's two buttons for them stand only then (`launcher/cmac/cachepack.rs`).
    println!("cargo:rustc-check-cfg=cfg(cache_packs)");
    let engine = "../../nvidia/cmac/crates/cmac-gpu/src/lib.rs";
    println!("cargo:rerun-if-changed={engine}");
    if std::fs::read_to_string(engine).is_ok_and(|text| text.contains("mod cachepack;")) {
        println!("cargo:rustc-cfg=cache_packs");
    }
    // Kept in the Mudskipper(1) merge (2026-12-06), which had taken cmac's
    // pack out: players may get only `mudskipper.exe`, so cmac and DLSS ride in it.
    // AMD's FidelityFX files join them as a pack (2026-12-08), and the three
    // are compressed side by side (`write_pack`): the exe went from 214 MB to
    // about a third of that.
    std::thread::scope(|s| {
        s.spawn(cmac_pack);
        // (cmac_amd_pack went with CMAC for AMD, 2026-12-11.)
        s.spawn(dlss_pack);
        s.spawn(fsr_pack);
        // (The AMD engine's ray tracing shader pack, `rt_pack` of
        // 2026-12-14, went with that engine on 2026-12-22: cmac carries its own.)
        // VISE's stock kit joins them (2026-12-18): the mod menu ready to use.
        s.spawn(vise_pack);
        // Intel's XeSS files (2026-12-29): XeSS frame generation on AMD and Intel cards
        // without Ready Check's download.
        s.spawn(xess_pack);
        // Microsoft's Visual C++ runtime, for a Windows without it.
        s.spawn(vcrt_pack);
    });
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // (The Agility SDK's exports for the AMD engine's in-process run went with
    // that engine on 2026-12-22.)
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
        // An 8 MB stack for the main thread (2026-12-13), not Windows' 1 MB
        // default: the debug build with every feature (CI's diagnostics tests)
        // overflowed it in `main` before a command ran.
        // Only reserved address space: the stack's pages are committed as it
        // grows, so the RAM in use stays the same.
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
        // The AVX2 check before Windows' C runtime start (`mud_entry`,
        // `src/main.rs`, 2026-12-19).
        if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
            println!("cargo:rustc-link-arg-bins=/ENTRY:mud_entry");
        }
        // The DLLs a mod's proxy replaces, loaded at their first use, after the launcher
        // limits its loads to System32: imported by name, they were loaded from beside
        // the exe before any code of ours ran.
        for dll in ["winmm.dll", "dxgi.dll", "d3dcompiler_47.dll", "winhttp.dll", "dwmapi.dll", "msimg32.dll", "hid.dll"] {
            println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}");
        }
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon = here.join("assets").join("mudskipper.ico");
    if !icon.is_file() {
        println!("cargo:warning={} is missing: mudskipper.exe is built without its icon", icon.display());
        return;
    }
    let Some(rc) = rc_exe() else {
        println!("cargo:warning=rc.exe (Windows SDK) was not found: mudskipper.exe is built without its icon");
        return;
    };
    let script = out.join("mudskipper.rc");
    std::fs::write(&script, resource_script(&icon)).expect("writing the resource script");
    let res = out.join("mudskipper.res");
    let compiled = Command::new(&rc).arg("/nologo").arg("/fo").arg(&res).arg(&script).status();
    match compiled {
        Ok(status) if status.success() => println!("cargo:rustc-link-arg-bins={}", res.display()),
        Ok(status) => println!("cargo:warning={} failed ({status}): mudskipper.exe is built without its icon", rc.display()),
        Err(e) => println!("cargo:warning={} could not run ({e}): mudskipper.exe is built without its icon", rc.display()),
    }
}

/// Cmac's files packed into `OUT_DIR/cmac-pack.bin` for the launcher to carry
/// (`src/launcher/cmac/pack.rs`), so that `mudskipper.exe` alone plays cmac on
/// an NVIDIA card: `cmac.exe`, `SDL3.dll` and `D3D12\D3D12Core.dll` from cmac's
/// release build (`nvidia/cmac/target/release`) and its replacement shaders
/// (`nvidia/cmac/target/shader-replace`). Build cmac first. Where they are not
/// there, or `MUD_CMAC_PACK=0`, the pack is empty and the launcher looks for
/// cmac's folder beside it only. With `MUD_CMAC_PACK_DEBUG_LAYER=1` (a test
/// build's, off by default; 2026-12-27) `D3D12\d3d12SDKLayers.dll` too where
/// cmac's build placed it (`CMAC_RUNTIME_DEBUG_LAYER=1`); the list is in
/// `src/cmac_pack_list.rs`.
///
/// The format: `CMACPACK`, the number of files (u32), then for each its path
/// with `/` (u16 length, UTF-8) and its bytes (u64 length); little-endian.
fn cmac_pack() {
    println!("cargo:rerun-if-env-changed=MUD_CMAC_PACK");
    println!("cargo:rerun-if-env-changed=MUD_CMAC_PACK_DEBUG_LAYER");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("cmac-pack.bin");
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let target = here.join("..").join("..").join("nvidia").join("cmac").join("target");
    let release = target.join("release");
    let shaders = target.join("shader-replace");
    let in_release = |name: &str| name.split('/').fold(release.clone(), |path, part| path.join(part));
    let mut files: Vec<(String, PathBuf)> = CMAC_NEEDED.iter().map(|&name| (name.to_owned(), in_release(name))).collect();
    for (_, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    // 2026-12-27 (np-narrow): the debug layer, for a test build that asks (`cmac_pack_list.rs`).
    let debug_layer = in_release(CMAC_DEBUG_LAYER);
    let debug_layer_asked = cmac_pack_debug_layer_asked(std::env::var("MUD_CMAC_PACK_DEBUG_LAYER").ok().as_deref());
    // Watched only when asked (np-narrow review, 2026-12-27): a missing watched file is always
    // stale to cargo, so every build (each release's: the layer is not there) ran this again.
    if debug_layer_asked {
        println!("cargo:rerun-if-changed={}", debug_layer.display());
    }
    // Its pinned SHA-256 checked wherever it came from (CMAC_RUNTIME_DIR, by hand): another SDK
    // version's layer beside the pinned `D3D12Core.dll` is said and left out.
    let debug_layer_good = debug_layer_asked && debug_layer.is_file() && {
        let got = file_sha256(&debug_layer);
        let good = cmac_debug_layer_hash_ok(got.as_deref().ok());
        if !good {
            println!(
                "cargo:warning=MUD_CMAC_PACK_DEBUG_LAYER: {} is not the pinned layer (SHA-256 {}, not {CMAC_DEBUG_LAYER_SHA256}): not packed",
                debug_layer.display(),
                got.unwrap_or_else(|e| e)
            );
        }
        good
    };
    let debug_layer_files = cmac_release_files(debug_layer_asked, debug_layer_good);
    let debug_layer_packed = debug_layer_files.contains(&CMAC_DEBUG_LAYER);
    println!("cargo:rerun-if-changed={}", shaders.display());
    let off = std::env::var("MUD_CMAC_PACK").is_ok_and(|v| v.trim() == "0");
    // Every file under the folder, its subfolders' too (2026-12-07): cmac's
    // build puts variants in `heap-2097152`, `nvidia-od` and
    // `nvidia-od/heap-2097152`. Only the top level was packed, so on an
    // NVIDIA card of driver 616-620 cmac skipped its shadow-cascade fix
    // ("nvidia-od sidecar missing": blocky shadows), and its
    // view heap stayed at 1,000,000 views ("missing_wide_variants=86").
    let mut listed: Vec<PathBuf> = Vec::new();
    let mut folders = vec![shaders.clone()];
    while let Some(folder) = folders.pop() {
        println!("cargo:rerun-if-changed={}", folder.display());
        for path in std::fs::read_dir(&folder).into_iter().flatten().filter_map(Result::ok).map(|e| e.path()) {
            if path.is_dir() {
                folders.push(path);
            } else if path.is_file() {
                listed.push(path);
            }
        }
    }
    listed.sort();
    let complete = files.iter().all(|(_, p)| p.is_file()) && !listed.is_empty();
    // 2026-12-20. A cmac release build with `cmac.exe` but without its runtime
    // files or shaders (they were copied in by hand before cmac's build
    // script fetched them) gave a launcher without cmac, and NVIDIA cards
    // played Mudskipper's engine with only this warning said. A release
    // launcher now stops there; with no `cmac.exe` at all it is built
    // without cmac as before (the CI runner's Mudskipper-only build).
    if !off && !complete && files[0].1.is_file() && std::env::var("PROFILE").as_deref() == Ok("release") {
        let missing: Vec<String> = files
            .iter()
            .filter(|(_, p)| !p.is_file())
            .map(|(name, _)| name.clone())
            .chain(listed.is_empty().then(|| "shader-replace/*".to_owned()))
            .collect();
        panic!(
            "{} has cmac.exe but not {}: rebuild cmac (cargo build --release in nvidia/cmac), or set MUD_CMAC_PACK=0 to build without cmac",
            target.display(),
            missing.join(", ")
        );
    }
    if off || !complete {
        if !off {
            println!(
                "cargo:warning=cmac's release build or its shader-replace folder is not under {}: mudskipper.exe is built without cmac's files (NVIDIA cards then need the cmac folder beside it)",
                target.display()
            );
        }
        files.clear();
        listed.clear();
    }
    // (Outside `complete`: never needed, and only with the cmac files it goes with.)
    if debug_layer_packed && !files.is_empty() {
        println!(
            "cargo:warning=MUD_CMAC_PACK_DEBUG_LAYER: {CMAC_DEBUG_LAYER} is packed with cmac (a test build's launcher, not a release's)"
        );
        files.push((CMAC_DEBUG_LAYER.to_owned(), debug_layer));
    }
    if !listed.is_empty() {
        check_promoted(&here.join("..").join("..").join("nvidia").join("cmac").join("shaders").join("promoted"), &shaders, &listed);
    }
    for path in listed {
        // Its path under the folder, with `/` (the pack's separator; the
        // unpacker makes the subfolders, 2026-12-07).
        let name = path
            .strip_prefix(&shaders)
            .expect("listed under the folder")
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        files.push((format!("shader-replace/{name}"), path));
    }
    write_pack(&out, &files);
}

/// 2026-12-18. The promoted programs (`nvidia/cmac/shaders/promoted`, which
/// cmac's build compiles into `shader-replace/promoted`) go into the pack
/// compiled: for each source `<hash>.<stage>.hlsl` its `.dxil` (a DXBC
/// container) and its `.promoted` beside it, and no source anywhere in the
/// pack. An earlier build carried the `.hlsl` files instead, and cmac loaded
/// none of them without a word (it now says `loaded=N declared=N`). The
/// build stops here rather than pack that again.
fn check_promoted(sources: &std::path::Path, shaders: &std::path::Path, listed: &[PathBuf]) {
    println!("cargo:rerun-if-changed={}", sources.display());
    let mut wrong = Vec::new();
    for path in listed {
        if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("hlsl") || x.eq_ignore_ascii_case("hlsli")) {
            wrong.push(format!("{}: a shader source, not a compiled program", path.display()));
        }
    }
    let compiled = shaders.join("promoted");
    let mut names: Vec<PathBuf> = std::fs::read_dir(sources).into_iter().flatten().filter_map(Result::ok).map(|e| e.path()).collect();
    names.sort();
    for source in names {
        let (Some(stem), Some(kind)) = (source.file_stem().and_then(|s| s.to_str()), source.extension().and_then(|e| e.to_str())) else {
            continue;
        };
        let wanted = match kind {
            "hlsl" => compiled.join(format!("{stem}.dxil")),
            "promoted" => compiled.join(format!("{stem}.promoted")),
            _ => continue,
        };
        if !listed.contains(&wanted) {
            wrong.push(format!("{} (from {}) is not in the pack", wanted.display(), source.display()));
        } else if kind == "hlsl" && !std::fs::read(&wanted).is_ok_and(|b| b.starts_with(b"DXBC")) {
            wrong.push(format!("{}: not a compiled program (no DXBC container)", wanted.display()));
        }
    }
    assert!(
        wrong.is_empty(),
        "cmac's promoted programs are not packed compiled (build cmac in nvidia/cmac first; its build compiles them):\n{}",
        wrong.join("\n")
    );
}

// (An AMD card plays Mudskipper's engine alone.)
/// NVIDIA's DLSS files packed into `OUT_DIR/dlss-pack.bin` (added
/// 2026-12-06): a launcher sent on its own had no `dlss` folder beside it,
/// so an NVIDIA card got FSR in DLSS's place. Every file of the folder
/// `MUD_DLSS_PACK_DIR` names, else of `dlss` at the repository's root (kept
/// out of git: `.gitignore`; the asset policy refuses them too): the DLSS
/// models (`nvngx_dlss.dll`, `nvngx_dlssg.dll`), Streamline's DLLs and their
/// licence texts, which NVIDIA's licence has shipped with them. A release
/// build stops where one of [`DLSS_FILES`] is missing. In another profile
/// without `nvngx_dlss.dll`, or with `MUD_DLSS_PACK=0`, the pack is empty and
/// the launcher uses a `dlss` folder beside it only. The launcher unpacks it
/// where a PC needs it (`src/launcher/cmac/pack.rs`, `launcher::provide_dlss`).
fn dlss_pack() {
    println!("cargo:rerun-if-env-changed=MUD_DLSS_PACK");
    println!("cargo:rerun-if-env-changed=MUD_DLSS_PACK_DIR");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("dlss-pack.bin");
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dir = std::env::var_os("MUD_DLSS_PACK_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| here.join("..").join("..").join("dlss"));
    println!("cargo:rerun-if-changed={}", dir.display());
    let off = std::env::var("MUD_DLSS_PACK").is_ok_and(|v| v.trim() == "0");
    let mut listed: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|d| d.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    listed.sort();
    for path in &listed {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let has = |name: &str| listed.iter().any(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)));
    let missing: Vec<&str> = DLSS_FILES.into_iter().filter(|name| !has(name)).collect();
    if !off && !missing.is_empty() {
        stop_a_release("NVIDIA's DLSS files", &dir, &missing.join(", "), "MUD_DLSS_PACK");
    }
    let complete = has("nvngx_dlss.dll");
    if off || !complete {
        if !off {
            println!(
                "cargo:warning=no nvngx_dlss.dll in {}: mudskipper.exe is built without NVIDIA's DLSS files (a PC without a dlss folder beside it gets FSR)",
                dir.display()
            );
        }
        listed.clear();
    }
    let files: Vec<(String, PathBuf)> = listed
        .into_iter()
        .map(|p| (p.file_name().expect("a file's name").to_string_lossy().into_owned(), p))
        .collect();
    write_pack(&out, &files);
}

/// What the `dlss` folder of a release holds: the three models, Streamline's
/// DLLs and the licence texts NVIDIA has shipped with them.
const DLSS_FILES: [&str; 13] = [
    "nvngx_dlss.dll",
    "nvngx_dlssd.dll",
    "nvngx_dlssg.dll",
    "sl.common.dll",
    "sl.dlss.dll",
    "sl.dlss_g.dll",
    "sl.interposer.dll",
    "sl.pcl.dll",
    "sl.reflex.dll",
    "nvngx_dlss.license.txt",
    "streamline.license.txt",
    "reflex.license.txt",
    "nis.license.txt",
];

/// Stops a release build that would leave `what` out of mudskipper.exe
/// (2026-12-23). Git ignores the `dlss` and `VISE` folders, so a fresh clone
/// has neither, and a warning was all that said so: 2.2.1 went out without
/// the mod menu and with 3 of the 13 DLSS files. `switch`=0 builds without
/// them on purpose; other profiles only warn.
fn stop_a_release(what: &str, dir: &std::path::Path, problem: &str, switch: &str) {
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        panic!(
            "{what} are not all in {}: {problem}. Git does not carry this folder: copy it from a tree that has it, or set {switch}=0 to build a launcher without them (not for a release)",
            dir.display()
        );
    }
}

include!("src/vise_pins.rs");
include!("src/cmac_pack_list.rs");

/// A file's SHA-256, lowercase hex, by Windows PowerShell's `Get-FileHash` (no crate for it here;
/// cmac's build checks its downloads the same way). Only for a test build's debug layer
/// (`MUD_CMAC_PACK_DEBUG_LAYER`, np-narrow review, 2026-12-27); the text of what went wrong else.
fn file_sha256(path: &std::path::Path) -> Result<String, String> {
    let run = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "(Get-FileHash -Algorithm SHA256 -LiteralPath $env:MUD_HASH_FILE).Hash",
        ])
        .env("MUD_HASH_FILE", path)
        .output()
        .map_err(|e| format!("powershell.exe did not start ({e})"))?;
    if !run.status.success() {
        return Err(format!("Get-FileHash failed: {}", String::from_utf8_lossy(&run.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&run.stdout).trim().to_ascii_lowercase())
}

/// VISE's stock kit (VISE 1.2.0, MIT; carried since 2026-12-18) packed into
/// `OUT_DIR/vise-pack.bin`, so the mod menu ships ready to use with both
/// engines. Read from the folder `MUD_VISE_PACK_DIR` names, else `VISE` at
/// the repository's root (kept out of git like `dlss`: `.gitignore`, and the
/// asset policy refuses binaries): `vise_core.dll`, `vise.ini`,
/// `plugins\vise-menu.asi`, `plugins\vise-luau.asi`, `profiles\*.json`, its
/// script library in `scripts\lib` (the names in `src/vise_pins.rs`) and the
/// licence notices in `notices\*.txt` (`VISE.txt` at least). The three
/// binaries are compared with the pinned digests (`src/vise_pins.rs`): another
/// version is packed with a warning. A missing file stops a release build
/// (`stop_a_release`). In another
/// profile, or with `MUD_VISE_PACK=0`, the pack stays empty and the launcher
/// then uses a `VISE` folder beside it only
/// (`src/launcher/window/library.rs`, `vise_kit`).
fn vise_pack() {
    println!("cargo:rerun-if-env-changed=MUD_VISE_PACK");
    println!("cargo:rerun-if-env-changed=MUD_VISE_PACK_DIR");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("vise-pack.bin");
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dir = std::env::var_os("MUD_VISE_PACK_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| here.join("..").join("..").join("VISE"));
    println!("cargo:rerun-if-changed={}", dir.display());
    if std::env::var("MUD_VISE_PACK").is_ok_and(|v| v.trim() == "0") {
        write_pack(&out, &[]);
        return;
    }
    let matches = |path: &std::path::Path, digest: &str| std::fs::read(path).is_ok_and(|b| blake3::hash(&b).to_hex().as_str() == digest);
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut problem = None;
    for (name, digest) in std::iter::once(VISE_CORE).chain(VISE_PLUGINS.iter().map(|(n, d)| (*n, *d))) {
        let relative = if name == VISE_CORE.0 { name.to_owned() } else { format!("plugins/{name}") };
        let path = dir.join(&relative);
        println!("cargo:rerun-if-changed={}", path.display());
        if !path.is_file() {
            problem.get_or_insert(format!("{relative} is missing"));
        } else if !matches(&path, digest) {
            println!("cargo:warning={relative} is not VISE 1.2.0's, the version we tested: packed all the same");
        }
        files.push((relative, path));
    }
    let ini = dir.join("vise.ini");
    println!("cargo:rerun-if-changed={}", ini.display());
    if ini.is_file() {
        files.push(("vise.ini".into(), ini));
    } else {
        problem.get_or_insert("vise.ini is missing".into());
    }
    // Its script library (2026-12-28: left out until then, and the mods that use it did not start).
    for name in VISE_LIB {
        let path = dir.join("scripts").join("lib").join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        if !path.is_file() {
            problem.get_or_insert(format!("scripts/lib/{name} is missing"));
        }
        files.push((format!("scripts/lib/{name}"), path));
    }
    for (folder, kind) in [("profiles", "json"), ("notices", "txt")] {
        let mut listed: Vec<PathBuf> = std::fs::read_dir(dir.join(folder))
            .map(|d| d.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case(kind))).collect())
            .unwrap_or_default();
        listed.sort();
        for path in listed {
            println!("cargo:rerun-if-changed={}", path.display());
            let name = path.file_name().expect("a file's name").to_string_lossy().into_owned();
            files.push((format!("{folder}/{name}"), path));
        }
    }
    if !files.iter().any(|(name, _)| name.eq_ignore_ascii_case("notices/VISE.txt")) {
        problem.get_or_insert("notices\\VISE.txt (its licence) is missing".into());
    }
    if let Some(problem) = problem {
        stop_a_release("The files of VISE, the mod menu,", &dir, &problem, "MUD_VISE_PACK");
        println!("cargo:warning=VISE's kit in {}: {problem}: mudskipper.exe is built without VISE (a VISE folder beside it still works)", dir.display());
        files.clear();
    }
    write_pack(&out, &files);
}

/// Intel's XeSS 3.0.2 files packed into `OUT_DIR/xess-pack.bin` (2026-12-29): XeSS frame
/// generation on an AMD or Intel card without Ready Check's download. Read from the folder
/// `MUD_XESS_PACK_DIR` names, else `xess` at the repository's root (kept out of git like
/// `dlss`: `.gitignore`): Intel's unmodified `libxess.dll`, `libxess_fg.dll`, `libxell.dll`
/// and its `LICENSE.txt` (the Intel Simplified Software License, which ships with them).
/// Each is compared with the digest Ready Check pins (`src/launcher/addons.rs`, the `xess`
/// package): another file stops a release build, as a missing one does (`stop_a_release`).
/// In another profile, or with `MUD_XESS_PACK=0`, the pack stays empty and the launcher
/// uses Ready Check's copy only (`launcher::cmac::xess_folder`).
fn xess_pack() {
    println!("cargo:rerun-if-env-changed=MUD_XESS_PACK");
    println!("cargo:rerun-if-env-changed=MUD_XESS_PACK_DIR");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("xess-pack.bin");
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dir = std::env::var_os("MUD_XESS_PACK_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| here.join("..").join("..").join("xess"));
    println!("cargo:rerun-if-changed={}", dir.display());
    if std::env::var("MUD_XESS_PACK").is_ok_and(|v| v.trim() == "0") {
        write_pack(&out, &[]);
        return;
    }
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut problem = None;
    for (name, sha256) in XESS_FILES {
        let path = dir.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        if !path.is_file() {
            problem.get_or_insert(format!("{name} is missing"));
        } else {
            match file_sha256(&path) {
                Ok(got) if got == sha256 => {}
                Ok(_) => {
                    problem.get_or_insert(format!("{name} is not XeSS 3.0.2's (its SHA-256 is not Ready Check's pin)"));
                }
                Err(e) => {
                    problem.get_or_insert(format!("{name} could not be checked ({e})"));
                }
            }
        }
        files.push((name.to_owned(), path));
    }
    if let Some(problem) = problem {
        stop_a_release("Intel's XeSS files", &dir, &problem, "MUD_XESS_PACK");
        println!("cargo:warning=Intel's XeSS files in {}: {problem}: mudskipper.exe is built without them (Ready Check's XeSS still works)", dir.display());
        files.clear();
    }
    write_pack(&out, &files);
}

/// What the `xess` folder of a release holds, each with its SHA-256: the same files and
/// digests as Ready Check's `xess` package (`src/launcher/addons.rs`; a launcher test keeps
/// the two the same, `the_packed_xess_files_are_ready_checks`).
const XESS_FILES: [(&str, &str); 4] = [
    ("libxess.dll", "251659dd84a3e84de67c886a4186e01f3eca49b00641906fe38bb6b807e5d5b7"),
    ("libxess_fg.dll", "ec5e0c65e075570c6ede72618bb666d0be0c2e10b2ea9762c0fe8cb8e375ab27"),
    ("libxell.dll", "d2030dcd694fda8f2ec7e044b13e6db8f0b56d4ba9113a5efad334e3f3ded8c7"),
    ("LICENSE.txt", "784be42c39a4a4d03cf85d88e15e59d75828fca773ce45b8dbfffbd7eaf208df"),
];

/// Microsoft's Visual C++ runtime packed into `OUT_DIR/vcrt-pack.bin`: `cmac.exe` and AMD's,
/// NVIDIA's and Intel's files import it, and a Windows without it did not start the engine.
/// The three DLLs come from the folder `MUD_VCRT_PACK_DIR` names, else from the redistributable
/// files of the newest Visual Studio here ([`vc_redist`]), which Microsoft lets ship beside a
/// program; never from Git. Without them, or with `MUD_VCRT_PACK=0`, the pack is empty and the
/// player installs Microsoft's own package. The launcher puts them beside `cmac.exe` only where
/// Windows lacks them (`launcher/cmac/pack.rs`, `vcrt_beside`).
fn vcrt_pack() {
    println!("cargo:rerun-if-env-changed=MUD_VCRT_PACK");
    println!("cargo:rerun-if-env-changed=MUD_VCRT_PACK_DIR");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("vcrt-pack.bin");
    if std::env::var("MUD_VCRT_PACK").is_ok_and(|v| v.trim() == "0") {
        write_pack(&out, &[]);
        return;
    }
    let named = std::env::var_os("MUD_VCRT_PACK_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    let files: Vec<(String, PathBuf)> = named
        .or_else(vc_redist)
        .filter(|dir| VCRT_FILES.iter().all(|name| dir.join(name).is_file()))
        .map(|dir| VCRT_FILES.iter().map(|name| ((*name).to_owned(), dir.join(name))).collect())
        .unwrap_or_default();
    for (_, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    if files.is_empty() {
        println!(
            "cargo:warning=no {} in Visual Studio's redistributable files (or MUD_VCRT_PACK_DIR): mudskipper.exe is built without Microsoft's Visual C++ runtime (the engine does not start on a Windows that lacks it)",
            VCRT_FILES.join(", ")
        );
    }
    write_pack(&out, &files);
}

/// The Visual C++ runtime's files the engine and the DLLs it loads import.
const VCRT_FILES: [&str; 3] = ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"];

/// The x64 runtime's folder of the newest Visual Studio or Build Tools on this PC:
/// `<Program Files>\Microsoft Visual Studio\<year>\<edition>\VC\Redist\MSVC\<version>\x64\Microsoft.VC<toolset>.CRT`.
fn vc_redist() -> Option<PathBuf> {
    let under = |dir: PathBuf| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let name = |path: &std::path::Path| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    ["ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .flat_map(|files| under(PathBuf::from(files).join("Microsoft Visual Studio")))
        .flat_map(under)
        .flat_map(|edition| under(edition.join("VC").join("Redist").join("MSVC")))
        .flat_map(|version| {
            // ("14.44.35112"; the folder `v143` beside it holds no DLLs.)
            let number: Vec<u32> = name(&version).split('.').filter_map(|n| n.parse().ok()).collect();
            under(version.join("x64")).into_iter().map(move |crt| (number.clone(), crt))
        })
        .filter(|(_, crt)| name(crt).starts_with("Microsoft.VC") && name(crt).ends_with(".CRT"))
        .max()
        .map(|(_, crt)| crt)
}

/// AMD's FidelityFX files (MIT licence, `bin/fidelityfx-2.4.0`) packed into
/// `OUT_DIR/fsr-pack.bin` (2026-12-08). They were four `include_bytes!` in
/// `src/launcher.rs`, 83 MB carried uncompressed; as a pack they are
/// compressed like the others and unpacked once (`launcher::fidelityfx`).
fn fsr_pack() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("fsr-pack.bin");
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dir = here.join("bin").join("fidelityfx-2.4.0");
    let files: Vec<(String, PathBuf)> = [
        "LICENSE.txt",
        "amd_fidelityfx_loader_dx12.dll",
        "amd_fidelityfx_upscaler_dx12.dll",
        "amd_fidelityfx_framegeneration_dx12.dll",
    ]
    .into_iter()
    .map(|name| (name.to_owned(), dir.join(name)))
    .collect();
    for (_, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
        // As `include_bytes!` was: the build stops without them.
        assert!(path.is_file(), "{} is missing (AMD's FidelityFX files)", path.display());
    }
    write_pack(&out, &files);
}

/// A compressed pack begins with this (2026-12-11; `MUDPACKZ` from
/// 2026-12-08 was LZMA2 alone, which the launcher still reads); `CMACPACK`
/// is a plain one.
const PACKED: &[u8; 8] = b"MUDPACKX";

/// Writes a pack of `files` (their names in the pack, their paths here) to
/// `out`. The format: `CMACPACK`, the number of files (u32), then for each
/// its path with `/` (u16 length, UTF-8) and its bytes (u64 length);
/// little-endian. Shared by cmac's pack and the DLSS pack (2026-12-06).
///
/// A pack with files is written compressed (2026-12-08, for a much
/// smaller exe than 219 MB with the DLSS and AMD files kept):
/// `MUDPACKX`, the plain pack's length (u64), the LZMA2 dictionary size
/// (u32), then the plain pack through the x86 branch filter in LZMA2 (preset 9). The launcher unpacks it
/// the first time it needs it, as before (`src/launcher/cmac/pack.rs`). An
/// empty pack stays plain.
fn write_pack(out: &std::path::Path, files: &[(String, PathBuf)]) {
    let mut pack = Vec::new();
    pack.extend_from_slice(b"CMACPACK");
    pack.extend_from_slice(&(files.len() as u32).to_le_bytes());
    for (name, path) in files {
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
        pack.extend_from_slice(&(name.len() as u16).to_le_bytes());
        pack.extend_from_slice(name.as_bytes());
        pack.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        pack.extend_from_slice(&bytes);
    }
    let pack = if files.is_empty() { pack } else { compressed(&pack) };
    // Written only when it differs, so an unchanged pack does not rebuild the launcher.
    if std::fs::read(out).ok().as_deref() != Some(pack.as_slice()) {
        std::fs::write(out, &pack).unwrap_or_else(|e| panic!("writing {}: {e}", out.display()));
    }
}

/// `plain` compressed as `write_pack` says (2026-12-08). Preset 9 takes a
/// while on the ~190 MB of files, so the result is kept by the plain pack's
/// hash in `target/pack-cache`: every build profile, and a build whose
/// files have not changed, takes it from there. The newest few are kept.
fn compressed(plain: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let key = blake3::hash(plain).to_hex();
    let cache = cache_dir().map(|dir| dir.join(format!("{}.lzma2", &key.as_str()[..32])));
    if let Some(path) = &cache
        && let Ok(bytes) = std::fs::read(path)
        && bytes.starts_with(PACKED)
    {
        // Used now: the newest, so the trim below keeps it.
        let _ = std::fs::File::options().write(true).open(path).and_then(|f| f.set_modified(std::time::SystemTime::now()));
        return bytes;
    }
    let mut options = lzma_rust2::Lzma2Options::with_preset(9);
    // No bigger than the pack (a smaller dictionary is less memory to unpack
    // it), and not over preset 9's 64 MiB.
    let dict = u32::try_from(plain.len()).unwrap_or(u32::MAX).clamp(1 << 20, 64 << 20);
    options.lzma_options.dict_size = dict;
    let mut head = PACKED.to_vec();
    head.extend_from_slice(&(plain.len() as u64).to_le_bytes());
    head.extend_from_slice(&dict.to_le_bytes());
    // The x86 branch filter first (2026-12-11, to keep the exe as
    // small as possible): calls and jumps in the packed programs and DLLs
    // (cmac, DLSS, FSR, Direct3D's) are made position-free, so LZMA2 finds
    // more repeats in them; `MUDPACKX`. The launcher undoes it as it unpacks.
    let lzma = lzma_rust2::Lzma2Writer::new(head, options);
    let mut writer = lzma_rust2::filter::bcj::BcjWriter::new_x86(lzma, 0);
    writer.write_all(plain).expect("compressing a pack");
    let packed = writer.finish().expect("compressing a pack").finish().expect("compressing a pack");
    if let Some(path) = &cache {
        let fresh = path.with_extension(format!("part-{}", std::process::id()));
        if std::fs::write(&fresh, &packed).is_ok() && std::fs::rename(&fresh, path).is_err() {
            let _ = std::fs::remove_file(&fresh);
        }
        trim_cache(path.parent().expect("the cache folder"));
    }
    packed
}

/// `target/pack-cache` (OUT_DIR is `target/<profile>/build/<package>/out`),
/// made if need be; `None` where it cannot be.
fn cache_dir() -> Option<PathBuf> {
    let out = PathBuf::from(std::env::var_os("OUT_DIR")?);
    let dir = out.ancestors().nth(4)?.join("pack-cache");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Keeps the eight newest packs in the cache (each pack's latest version,
/// with room for an older cmac build); the rest are only build output.
fn trim_cache(dir: &std::path::Path) {
    let mut kept: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "lzma2"))
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    // Newest first.
    kept.sort_by_key(|k| std::cmp::Reverse(k.0));
    for (_, old) in kept.into_iter().skip(8) {
        let _ = std::fs::remove_file(old);
    }
}

/// The resource script: the icon as resource 1, and the package's version.
fn resource_script(icon: &std::path::Path) -> String {
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let (major, minor, patch) = (number("CARGO_PKG_VERSION_MAJOR"), number("CARGO_PKG_VERSION_MINOR"), number("CARGO_PKG_VERSION_PATCH"));
    let icon = icon.display().to_string().replace('\\', "\\\\");
    format!(
        "1 ICON \"{icon}\"\n\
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
               VALUE \"FileDescription\", \"Mudskipper\"\n\
               VALUE \"FileVersion\", \"{version}\"\n\
               VALUE \"InternalName\", \"mudskipper\"\n\
               VALUE \"OriginalFilename\", \"mudskipper.exe\"\n\
               VALUE \"ProductName\", \"Mudskipper\"\n\
               VALUE \"ProductVersion\", \"{version}\"\n\
             END\n\
           END\n\
           BLOCK \"VarFileInfo\"\n\
           BEGIN\n\
             VALUE \"Translation\", 0x409, 1200\n\
           END\n\
         END\n"
    )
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
