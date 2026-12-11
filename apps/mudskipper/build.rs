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
    // AMD's FidelityFX files join them as a pack (2026-12-08), and the three
    // are compressed side by side (`write_pack`): the exe went from 214 MB to
    // about a third of that.
    std::thread::scope(|s| {
        s.spawn(larp_pack);
        s.spawn(larp_amd_pack);
        s.spawn(dlss_pack);
        s.spawn(fsr_pack);
    });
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
    // Every file under the folder, its subfolders' too (2026-12-07): larp's
    // build puts variants in `heap-2097152`, `nvidia-od` and
    // `nvidia-od/heap-2097152`. Only the top level was packed, so on an
    // NVIDIA card of driver 616-620 larp skipped its shadow-cascade fix
    // ("nvidia-od sidecar missing": the blocky shadows the user saw), and its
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

/// Larp's official AMD release packed into `OUT_DIR/larp-amd-pack.bin`
/// (2026-12-11): the engine Larp+ runs on an AMD card. The user: "larp+ amd IS
/// LARP AMD", "keep the larp+ thing the same and all thast just change the
/// engine it uses in the background". A tester's RX 9070 XT lost the device on
/// our NVIDIA-built larp twice. The files are larp's own Windows AMD package
/// (`larp-v<version>-windows-amd-FULL.zip` from its releases,
/// git.larpcity.xyz/larpcity/larp, GPL-3.0-or-later), unpacked into
/// `amd/larp-amd` at the repository's root (kept out of git, as `dlss`).
/// `MUD_LARP_AMD_DIR` names another folder; `MUD_LARP_AMD_PACK=0` leaves it out.
/// From its `bin` folder every file but NVIDIA's DLSS files (`bin\dlss`, of no
/// use on an AMD card) and its PowerShell scripts (the launcher starts larp as
/// its `launch.ps1` does, `src/launcher/larp.rs` `play_amd`), at the pack's
/// top; and its `BUILD.txt` and `LICENSE.txt`. Without `bin\larp.exe` there the
/// pack is empty, and an AMD card plays Mudskipper's engine.
fn larp_amd_pack() {
    println!("cargo:rerun-if-env-changed=MUD_LARP_AMD_PACK");
    println!("cargo:rerun-if-env-changed=MUD_LARP_AMD_DIR");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("larp-amd-pack.bin");
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let root = std::env::var_os("MUD_LARP_AMD_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| here.join("..").join("..").join("amd").join("larp-amd"), PathBuf::from);
    let bin = root.join("bin");
    let off = std::env::var("MUD_LARP_AMD_PACK").is_ok_and(|v| v.trim() == "0");
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut folders = vec![bin.clone()];
    while let Some(folder) = folders.pop() {
        println!("cargo:rerun-if-changed={}", folder.display());
        for path in std::fs::read_dir(&folder).into_iter().flatten().filter_map(Result::ok).map(|e| e.path()) {
            let name = path.strip_prefix(&bin).expect("listed under the folder").components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
            // Left out to keep the exe small (2026-12-11, the user: "its 116mb
            // ... can you compress the exe"): `fsr` (the very files of the
            // launcher's own FSR pack, `fsr_pack`, byte for byte: larp is
            // pointed there), `shader-replace/nvidia-od` (NVIDIA drivers
            // only) and `D3D12/d3d12SDKLayers.dll` (Direct3D's debug layer).
            let lower = name.to_ascii_lowercase();
            if path.is_dir() {
                if !matches!(lower.as_str(), "dlss" | "fsr" | "shader-replace/nvidia-od") {
                    folders.push(path);
                }
            } else if path.is_file() && !lower.ends_with(".ps1") && lower != "d3d12/d3d12sdklayers.dll" {
                println!("cargo:rerun-if-changed={}", path.display());
                files.push((name, path));
            }
        }
    }
    for extra in ["BUILD.txt", "LICENSE.txt"] {
        let path = root.join(extra);
        println!("cargo:rerun-if-changed={}", path.display());
        if path.is_file() {
            files.push((extra.to_owned(), path));
        }
    }
    // Larp+ for AMD (2026-12-11): the same AMD release built from its source
    // in `amd/larp` with our F1, F3, F11 menus and keys added (the user: "keep
    // the larp amd engine ... then port over all the custom changes to f1
    // menu, f2, f3, f4, f5, the mod menu"). Where its release build is there,
    // its `larp.exe` takes the place of the package's; the package gives the
    // rest, its replacement shaders too (the same sources; the package's were
    // compiled by larp's own release compiler, `amd/larp-port-notes.md`).
    // `MUD_LARP_AMD_OFFICIAL=1` packs the package's own `larp.exe` instead.
    println!("cargo:rerun-if-env-changed=MUD_LARP_AMD_OFFICIAL");
    let ours_exe = here.join("..").join("..").join("amd").join("larp").join("target").join("release").join("larp.exe");
    println!("cargo:rerun-if-changed={}", ours_exe.display());
    let official_only = std::env::var("MUD_LARP_AMD_OFFICIAL").is_ok_and(|v| v.trim() == "1");
    if !official_only && ours_exe.is_file() {
        files.retain(|(name, _)| name != "larp.exe");
        files.push(("larp.exe".to_owned(), ours_exe.clone()));
        // SDL3, which larp loads for DualShock and DualSense pads where XInput
        // sees none (2026-12-11, the tester's log: "SDL3.dll not loaded"): the
        // AMD package has none; NVIDIA's larp build makes it, the same library.
        let sdl = here.join("..").join("..").join("nvidia").join("larp").join("target").join("release").join("SDL3.dll");
        println!("cargo:rerun-if-changed={}", sdl.display());
        if sdl.is_file() && !files.iter().any(|(name, _)| name.eq_ignore_ascii_case("SDL3.dll")) {
            files.push(("SDL3.dll".to_owned(), sdl));
        }
        // Says which it is in the launcher's log (`launcher::larp::play_amd`).
        let note = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("larp-plus-amd.txt");
        std::fs::write(&note, "Larp+ for AMD: larp's official AMD release, built from its source with our F1, F3 and F11 menus and keys (amd/larp)\n").expect("writing the note");
        files.push(("LARP-PLUS.txt".to_owned(), note));
    }
    files.sort();
    if off || !bin.join("larp.exe").is_file() {
        if !off {
            println!(
                "cargo:warning=larp's official AMD package is not in {}: mudskipper.exe is built without it (an AMD card with Larp+ chosen then plays Mudskipper's engine)",
                root.display()
            );
        }
        files.clear();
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

/// AMD's FidelityFX files (MIT licence, `bin/fidelityfx-2.4.0`) packed into
/// `OUT_DIR/fsr-pack.bin` (2026-12-08). They were four `include_bytes!` in
/// `src/launcher.rs`, 83 MB carried uncompressed; as a pack they are
/// compressed like the others and unpacked once (`launcher::fidelityfx`).
fn fsr_pack() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("fsr-pack.bin");
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dir = here.join("..").join("..").join("bin").join("fidelityfx-2.4.0");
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
/// 2026-12-08 was LZMA2 alone, which the launcher still reads); `LARPPACK`
/// is a plain one.
const PACKED: &[u8; 8] = b"MUDPACKX";

/// Writes a pack of `files` (their names in the pack, their paths here) to
/// `out`. The format: `LARPPACK`, the number of files (u32), then for each
/// its path with `/` (u16 length, UTF-8) and its bytes (u64 length);
/// little-endian. Shared by larp's pack and the DLSS pack (2026-12-06).
///
/// A pack with files is written compressed (2026-12-08, the user: "can we
/// dramatically lower" the 219 MB exe, keeping the DLSS and AMD files):
/// `MUDPACKX`, the plain pack's length (u64), the LZMA2 dictionary size
/// (u32), then the plain pack through the x86 branch filter in LZMA2 (preset 9). The launcher unpacks it
/// the first time it needs it, as before (`src/launcher/larp/pack.rs`). An
/// empty pack stays plain.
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
    // The x86 branch filter first (2026-12-11, the user: "try keep exe as
    // small as possible"): calls and jumps in the packed programs and DLLs
    // (larp, DLSS, FSR, Direct3D's) are made position-free, so LZMA2 finds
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
/// with room for an older larp build); the rest are only build output.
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
