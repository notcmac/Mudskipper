//! The executable's own resources: Mudskipper's icon (`assets/mudskipper.ico`,
//! the project's logo; docs/asset-policy.md) and a version block, compiled by
//! the Windows SDK's `rc.exe` and linked into `mudskipper.exe`. Explorer, the
//! taskbar and the windows (the launcher's and the game's) show the icon.
//! Without `rc.exe` the build goes on without them, said once.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/mudskipper.ico");
    // Kept in the Mudskipper(1) merge (2026-12-06), which had taken larp's
    // pack out: friends get only `mudskipper.exe`, so larp and DLSS ride in it.
    larp_pack();
    dlss_pack();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // The Agility SDK's two exports (`src/agility.rs`, `MUD_AGILITY`), which
    // Direct3D 12 reads when `d3d12.dll` is loaded; and `d3d12.dll` loaded at
    // its first use instead of before `main`, so that `main` sets them first.
    // The version is 0 unless `MUD_AGILITY=1`: Windows' own runtime as before.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        for arg in ["/EXPORT:D3D12SDKVersion,DATA", "/EXPORT:D3D12SDKPath,DATA", "/DELAYLOAD:d3d12.dll", "delayimp.lib"] {
            println!("cargo:rustc-link-arg-bins={arg}");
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

/// Larp's files packed into `OUT_DIR/larp-pack.bin` for the launcher to carry
/// (`src/launcher/larp/pack.rs`), so that `mudskipper.exe` alone plays larp on
/// an NVIDIA card: `larp.exe`, `SDL3.dll` and `D3D12\D3D12Core.dll` from larp's
/// release build (`nvidia/larp/target/release`) and its replacement shaders
/// (`nvidia/larp/target/shader-replace`). Build larp first. Where they are not
/// there, or `MUD_LARP_PACK=0`, the pack is empty and the launcher looks for
/// larp's folder beside it only.
///
/// The format: `LARPPACK`, the number of files (u32), then for each its path
/// with `/` (u16 length, UTF-8) and its bytes (u64 length); little-endian.
fn larp_pack() {
    println!("cargo:rerun-if-env-changed=MUD_LARP_PACK");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("larp-pack.bin");
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let target = here.join("..").join("..").join("nvidia").join("larp").join("target");
    let release = target.join("release");
    let shaders = target.join("shader-replace");
    let mut files: Vec<(String, PathBuf)> = vec![
        ("larp.exe".into(), release.join("larp.exe")),
        ("SDL3.dll".into(), release.join("SDL3.dll")),
        ("D3D12/D3D12Core.dll".into(), release.join("D3D12").join("D3D12Core.dll")),
    ];
    for (_, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    println!("cargo:rerun-if-changed={}", shaders.display());
    let off = std::env::var("MUD_LARP_PACK").is_ok_and(|v| v.trim() == "0");
    let mut listed: Vec<PathBuf> = std::fs::read_dir(&shaders)
        .map(|d| d.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    listed.sort();
    let complete = files.iter().all(|(_, p)| p.is_file()) && !listed.is_empty();
    if off || !complete {
        if !off {
            println!(
                "cargo:warning=larp's release build or its shader-replace folder is not under {}: mudskipper.exe is built without larp's files (NVIDIA cards then need the larp folder beside it)",
                target.display()
            );
        }
        files.clear();
        listed.clear();
    }
    for path in listed {
        let name = path.file_name().expect("a file's name").to_string_lossy().into_owned();
        files.push((format!("shader-replace/{name}"), path));
    }
    write_pack(&out, &files);
}

/// NVIDIA's DLSS files packed into `OUT_DIR/dlss-pack.bin` (added
/// 2026-12-06): a launcher sent on its own had no `dlss` folder beside it,
/// so an NVIDIA card got FSR in DLSS's place. Every file of the folder
/// `MUD_DLSS_PACK_DIR` names, else of `dlss` at the repository's root (kept
/// out of git: `.gitignore`; the asset policy refuses them too): the DLSS
/// models (`nvngx_dlss.dll`, `nvngx_dlssg.dll`), Streamline's DLLs and their
/// licence texts, which NVIDIA's licence has shipped with them. Without
/// `nvngx_dlss.dll` there, or with `MUD_DLSS_PACK=0`, the pack is empty and
/// the launcher uses a `dlss` folder beside it only. The launcher unpacks it
/// where a PC needs it (`src/launcher/larp/pack.rs`, `launcher::provide_dlss`).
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
    let complete = listed.iter().any(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("nvngx_dlss.dll")));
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

/// Writes a pack of `files` (their names in the pack, their paths here) to
/// `out`. The format: `LARPPACK`, the number of files (u32), then for each
/// its path with `/` (u16 length, UTF-8) and its bytes (u64 length);
/// little-endian. Shared by larp's pack and the DLSS pack (2026-12-06).
fn write_pack(out: &std::path::Path, files: &[(String, PathBuf)]) {
    let mut pack = Vec::new();
    pack.extend_from_slice(b"LARPPACK");
    pack.extend_from_slice(&(files.len() as u32).to_le_bytes());
    for (name, path) in files {
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
        pack.extend_from_slice(&(name.len() as u16).to_le_bytes());
        pack.extend_from_slice(name.as_bytes());
        pack.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        pack.extend_from_slice(&bytes);
    }
    // Written only when it differs, so an unchanged pack does not rebuild the launcher.
    if std::fs::read(out).ok().as_deref() != Some(pack.as_slice()) {
        std::fs::write(out, &pack).unwrap_or_else(|e| panic!("writing {}: {e}", out.display()));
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
