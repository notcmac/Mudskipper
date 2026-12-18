//! Cmac's files built into this program (`build.rs` packs them from cmac's
//! build tree: `cmac.exe`, `SDL3.dll`, `D3D12\D3D12Core.dll` and the
//! replacement shaders), so that `mudskipper.exe` alone is enough on an
//! NVIDIA card. A PC given only the launcher had no `cmac` folder beside it:
//! Mudskipper played in cmac's place and overfilled the card's 8 GB, 3 frames
//! a second (play log of an RTX 4060, 2026-12-06). They are unpacked under
//! `%LOCALAPPDATA%\mudskipper\cmac-engine\<hash>` the first time they are
//! needed, and a launcher with other files unpacks its own beside them and
//! clears the older ones.
//!
//! NVIDIA's DLSS files are carried the same way (2026-12-06: a launcher sent
//! on its own gave an NVIDIA card FSR in DLSS's place), unpacked under
//! `%LOCALAPPDATA%\mudskipper\dlss-files\<hash>` where the PC has none
//! (`launcher::provide_dlss`).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};

/// The pack `build.rs` wrote: `CMACPACK`, the number of files (u32), then for
/// each its path with `/` (u16 length, UTF-8) and its bytes (u64 length).
static PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cmac-pack.bin"));
// (LarpCity's official AMD release's pack, `AMD_PACK`, went with CMAC for AMD on
// 2026-12-11, the user: "for amd, remove cmac+ ... keep mudskipper".)
/// NVIDIA's DLSS files, in the same format (`build.rs`'s `dlss_pack`).
static DLSS_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/dlss-pack.bin"));
/// AMD's FidelityFX files, in the same format (`build.rs`'s `fsr_pack`,
/// 2026-12-08; they were four `include_bytes!` in `launcher.rs`).
static FSR_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fsr-pack.bin"));
/// The replacement shaders of Mudskipper's own host ray tracing, in the same
/// format (`build.rs`'s `rt_pack`, 2026-12-14): every file of the
/// `shader-replace` folder the build compiled, by its path under it. Empty
/// where the build had none (`MUD_RT_PACK=0`, or no dxc).
static RT_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rt-pack.bin"));
/// The packs by the name `mudskipper.exe packs` gives them, with the folder
/// under `%LOCALAPPDATA%\mudskipper` each is unpacked into.
const PACKS: [(&str, &[u8], &str); 4] = [
    ("cmac", PACK, "cmac-engine"),
    ("dlss", DLSS_PACK, "dlss-files"),
    ("fsr", FSR_PACK, "fidelityfx-files"),
    ("rt", RT_PACK, "shader-replace"),
];
const MAGIC: &[u8; 8] = b"CMACPACK";
/// A compressed pack (`build.rs`'s `write_pack`, 2026-12-08): `MUDPACKZ`,
/// the plain pack's length (u64), the LZMA2 dictionary size (u32), then the
/// plain pack in LZMA2. Packs with files are built this way, which took the
/// exe from 214 MB to about a third of that.
const PACKED: &[u8; 8] = b"MUDPACKZ";
/// The same with the x86 branch filter before LZMA2 (2026-12-11, `build.rs`'s
/// `compressed`; the user: "try keep exe as small as possible"): `MUDPACKX`.
const PACKED_X86: &[u8; 8] = b"MUDPACKX";
/// Written last in an unpacked folder: its files are all there.
const DONE: &str = "unpacked.txt";

/// A pack's folder name: the first 16 hex digits of its hash.
fn name_of(pack: &'static [u8], cell: &'static OnceLock<String>) -> &'static str {
    cell.get_or_init(|| blake3::hash(pack).to_hex().as_str()[..16].to_owned())
}

/// Cmac's program unpacked from this one into `home\cmac-engine`; `None`
/// where this launcher was built without cmac's files.
pub(in crate::launcher) fn unpacked(home: &Path) -> Result<Option<PathBuf>> {
    static NAME: OnceLock<String> = OnceLock::new();
    Ok(unpack(PACK, name_of(PACK, &NAME), &home.join("cmac-engine"))?.map(|dir| dir.join("cmac.exe")))
}


/// The folder of NVIDIA's DLSS files unpacked from this program into
/// `home\dlss-files`; `None` where it was built without them.
pub(in crate::launcher) fn dlss_unpacked(home: &Path) -> Result<Option<PathBuf>> {
    static NAME: OnceLock<String> = OnceLock::new();
    unpack(DLSS_PACK, name_of(DLSS_PACK, &NAME), &home.join("dlss-files"))
}

/// The folder of AMD's FidelityFX files unpacked from this program into
/// `home\fidelityfx-files` (2026-12-08; written to `home\fidelityfx-2.4.0`
/// on every start before, and compared byte by byte).
pub(in crate::launcher) fn fsr_unpacked(home: &Path) -> Result<Option<PathBuf>> {
    static NAME: OnceLock<String> = OnceLock::new();
    unpack(FSR_PACK, name_of(FSR_PACK, &NAME), &home.join("fidelityfx-files"))
}

/// The folder of host ray tracing's replacement shaders unpacked from this
/// program into `home\shader-replace` (2026-12-14); `None` where it was
/// built without them. A run asks for it only when it reads them
/// (`mudskipper_gpu::rt::replace::carried_by`, set in `main`).
pub(in crate::launcher) fn rt_unpacked(home: &Path) -> Result<Option<PathBuf>> {
    static NAME: OnceLock<String> = OnceLock::new();
    unpack(RT_PACK, name_of(RT_PACK, &NAME), &home.join(PACKS[3].2))
}

/// VISE's stock kit, in the same format (`build.rs`'s `vise_pack`,
/// 2026-12-18). Not one of [`PACKS`]: it is not unpacked into a folder of
/// its own, which would clear the player's plugins and scripts, but copied
/// file by file where none is yet (`window::mods_page::vise_kit`).
static VISE_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vise-pack.bin"));

/// Whether this program carries VISE's kit, without unpacking it.
pub(in crate::launcher) fn carries_vise() -> bool {
    holds_files(VISE_PACK)
}

/// VISE's kit as carried: each file's path under the VISE folder (with `/`)
/// and its bytes; empty where this program was built without it.
pub(in crate::launcher) fn vise_files() -> Result<Vec<(String, Vec<u8>)>> {
    let plain = plain(VISE_PACK).context("the vise pack")?;
    Ok(entries(&plain)?.into_iter().map(|(parts, bytes)| (parts.join("/"), bytes.to_vec())).collect())
}

/// Whether `pack` holds files, without unpacking it.
fn holds_files(pack: &[u8]) -> bool {
    is_compressed(pack) || entries(pack).is_ok_and(|files| !files.is_empty())
}

/// For cmac's files, NVIDIA's DLSS files, AMD's FidelityFX files and host
/// ray tracing's replacement shaders (2026-12-14) in turn: whether this
/// program carries them, and the folder under `home` they were unpacked
/// into, once they have been. Read only: nothing is unpacked here, so it can
/// be asked beside a run that is unpacking (2026-12-10, the launcher rework:
/// the Runtimes page says "Built in" for what rides in the exe,
/// `launcher::runtimes`). (An AMD card's own cmac, 2026-12-11, went with
/// CMAC for AMD the same day.)
pub(in crate::launcher) fn carried(home: &Path) -> [(bool, Option<PathBuf>); 4] {
    PACKS.map(|(_, pack, root)| {
        let has = holds_files(pack);
        let unpacked = || std::fs::read_dir(home.join(root)).ok()?.flatten().map(|e| e.path()).find(|dir| dir.join(DONE).is_file());
        (has, if has { unpacked() } else { None })
    })
}

/// What one of this program's packs holds (`mudskipper.exe packs`,
/// 2026-12-14).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::launcher) struct Listed {
    /// `cmac`, `dlss`, `fsr` or `rt`.
    pub(in crate::launcher) name: &'static str,
    pub(in crate::launcher) files: usize,
    /// Its files' bytes together.
    pub(in crate::launcher) bytes: u64,
    /// What it takes in this program.
    pub(in crate::launcher) packed: u64,
}

/// What each of this program's packs holds, read through (a compressed one
/// unpacked in memory, so a few seconds); names only, never what a file holds.
pub(in crate::launcher) fn listing() -> Result<Vec<Listed>> {
    PACKS.iter().map(|&(name, pack, _)| listed(name, pack)).collect()
}

fn listed(name: &'static str, pack: &[u8]) -> Result<Listed> {
    let plain = plain(pack).with_context(|| format!("the {name} pack"))?;
    let files = entries(&plain).with_context(|| format!("the {name} pack"))?;
    Ok(Listed { name, files: files.len(), bytes: files.iter().map(|(_, b)| b.len() as u64).sum(), packed: pack.len() as u64 })
}

/// The names of the packs this program carries files in, without unpacking
/// any (the launcher's first log line, 2026-12-14).
pub(in crate::launcher) fn inside() -> Vec<&'static str> {
    PACKS.iter().filter(|(_, pack, _)| holds_files(pack)).map(|(name, ..)| *name).collect()
}

/// Ready Check (2026-12-18, the launcher revamp): the pack `name` (`cmac`,
/// `dlss`, `fsr` or `rt`) by its index in [`PACKS`], or `None`.
fn pack_of(name: &str) -> Option<usize> {
    PACKS.iter().position(|(n, ..)| *n == name)
}

/// Ready Check (2026-12-18): each file of the pack `name` given to `each`
/// with its path (`/` between parts) and bytes, read through (a compressed
/// one unpacked in memory first, so a few seconds). Nothing is written.
pub(in crate::launcher) fn visit(name: &str, each: &mut dyn FnMut(&str, &[u8])) -> Result<()> {
    let at = pack_of(name).with_context(|| format!("no pack named {name}"))?;
    let pack = PACKS[at].1;
    if !holds_files(pack) {
        return Ok(());
    }
    let plain = plain(pack)?;
    for (parts, bytes) in entries(&plain)? {
        each(&parts.join("/"), bytes);
    }
    Ok(())
}

/// How an unpacked folder of a pack compares with the pack (Ready Check's
/// "Shader replacements", 2026-12-18, after vodka 0.7.7's shader audit,
/// `pcsetup/shaders.rs`, GPL-3.0-or-later): under the path `under` (`""`:
/// all), the files changed, missing and not the pack's (`foreign`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::launcher) struct Audit {
    pub(in crate::launcher) folder: PathBuf,
    pub(in crate::launcher) files: usize,
    pub(in crate::launcher) changed: Vec<String>,
    pub(in crate::launcher) missing: Vec<String>,
    pub(in crate::launcher) foreign: Vec<String>,
}

impl Audit {
    /// Whether the folder is the pack's, file for file.
    #[cfg(test)]
    fn whole(&self) -> bool {
        self.changed.is_empty() && self.missing.is_empty() && self.foreign.is_empty()
    }
}

/// The pack `name`'s files under `under` by their path, each with its
/// blake3 hash: read through once a run (a few seconds), then kept.
fn expected(name: &'static str, under: &str) -> Result<Vec<(String, [u8; 32])>> {
    static KEPT: std::sync::Mutex<Vec<(String, Vec<(String, [u8; 32])>)>> = std::sync::Mutex::new(Vec::new());
    let key = format!("{name}:{under}");
    if let Some((_, files)) = KEPT.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| *k == key) {
        return Ok(files.clone());
    }
    let mut files = Vec::new();
    visit(name, &mut |path, bytes| {
        if let Some(rest) = if under.is_empty() { Some(path) } else { path.strip_prefix(under).and_then(|r| r.strip_prefix('/')) } {
            files.push((rest.to_owned(), *blake3::hash(bytes).as_bytes()));
        }
    })?;
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).push((key, files.clone()));
    Ok(files)
}

/// `folder` (an unpacked pack's `under` folder) against `files`, the pack's
/// paths and hashes there. Read only.
fn compare(folder: &Path, files: &[(String, [u8; 32])]) -> Audit {
    let mut audit = Audit { folder: folder.to_path_buf(), files: files.len(), ..Audit::default() };
    for (path, hash) in files {
        let on_disk = path.split('/').fold(folder.to_path_buf(), |p, s| p.join(s));
        match std::fs::read(&on_disk) {
            Ok(bytes) if blake3::hash(&bytes).as_bytes() == hash => {}
            Ok(_) => audit.changed.push(path.clone()),
            Err(_) => audit.missing.push(path.clone()),
        }
    }
    for entry in walkdir::WalkDir::new(folder).into_iter().flatten().filter(|e| e.file_type().is_file()) {
        let Ok(rest) = entry.path().strip_prefix(folder) else { continue };
        let path = rest.to_string_lossy().replace('\\', "/");
        if path != DONE && !files.iter().any(|(p, _)| p.eq_ignore_ascii_case(&path)) {
            audit.foreign.push(path);
        }
    }
    audit
}

/// Ready Check's look at the replacement shaders the engine reads
/// (2026-12-18): cmac's (`shader-replace` in its unpacked folder) where
/// `cmac`, else host ray tracing's (the `rt` pack). `Ok(None)` where this
/// program carries none, or they are not unpacked yet (the first Play
/// unpacks them whole).
pub(in crate::launcher) fn audit_shaders(home: &Path, cmac: bool) -> Result<Option<Audit>> {
    let (name, at, under) = if cmac { ("cmac", 0, "shader-replace") } else { ("rt", 3, "") };
    let Some(dir) = carried(home)[at].1.clone() else { return Ok(None) };
    let folder = if under.is_empty() { dir } else { dir.join(under) };
    let files = expected(name, under)?;
    if files.is_empty() {
        return Ok(None);
    }
    Ok(Some(compare(&folder, &files)))
}

/// Ready Check's Restore and Repair (2026-12-18): the pack `name` written out
/// again whole from this program, its unpacked folder replaced only once
/// the new one is complete ([`unpack`]'s own way). The folder it is in.
pub(in crate::launcher) fn restore(home: &Path, name: &str) -> Result<Option<PathBuf>> {
    let at = pack_of(name).with_context(|| format!("no pack named {name}"))?;
    if let Some(dir) = carried(home)[at].1.clone() {
        // Without its mark the folder is written again, beside it first.
        std::fs::remove_file(dir.join(DONE)).with_context(|| format!("restoring {}", dir.display()))?;
    }
    match at {
        0 => unpacked(home).map(|exe| exe.and_then(|e| e.parent().map(Path::to_path_buf))),
        1 => dlss_unpacked(home),
        2 => fsr_unpacked(home),
        _ => rt_unpacked(home),
    }
}

/// Whether `pack` is a compressed one, either kind (2026-12-11: `MUDPACKX`
/// joined `MUDPACKZ`). A compressed pack always holds files (`build.rs`).
fn is_compressed(pack: &[u8]) -> bool {
    pack.starts_with(PACKED) || pack.starts_with(PACKED_X86)
}

/// The plain pack of `pack`: itself, or unpacked where it is compressed
/// (2026-12-08).
fn plain(pack: &[u8]) -> Result<std::borrow::Cow<'_, [u8]>> {
    use std::io::Read as _;
    let x86 = pack.starts_with(PACKED_X86);
    let Some(mut at) = pack.strip_prefix(PACKED.as_slice()).or_else(|| pack.strip_prefix(PACKED_X86.as_slice())) else {
        return Ok(std::borrow::Cow::Borrowed(pack));
    };
    let len = u64::from_le_bytes(take(&mut at, 8)?.try_into()?);
    let dict = u32::from_le_bytes(take(&mut at, 4)?.try_into()?);
    // This program's own packs are a few hundred MB at most.
    if len > 1 << 31 {
        bail!("mudskipper.exe's packed files say {len} bytes");
    }
    let mut out = Vec::with_capacity(usize::try_from(len)?);
    let mut lzma = lzma_rust2::Lzma2Reader::new(at, dict, None);
    // The x86 branch filter undone after LZMA2 where it was used (2026-12-11).
    let read = if x86 { lzma_rust2::filter::bcj::BcjReader::new_x86(lzma, 0).read_to_end(&mut out) } else { lzma.read_to_end(&mut out) };
    read.context("unpacking mudskipper.exe's packed files")?;
    if out.len() as u64 != len {
        bail!("mudskipper.exe's packed files are cut short ({} of {len} bytes)", out.len());
    }
    Ok(std::borrow::Cow::Owned(out))
}

fn take<'a>(at: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    if at.len() < n {
        bail!("cmac's pack is cut short");
    }
    let (head, rest) = at.split_at(n);
    *at = rest;
    Ok(head)
}

/// The files of `pack`: each one's path parts and bytes.
fn entries(pack: &[u8]) -> Result<Vec<(Vec<&str>, &[u8])>> {
    let mut at = pack.strip_prefix(MAGIC.as_slice()).context("not cmac's pack")?;
    let count = u32::from_le_bytes(take(&mut at, 4)?.try_into()?);
    let mut files = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let len = u16::from_le_bytes(take(&mut at, 2)?.try_into()?);
        let name = std::str::from_utf8(take(&mut at, usize::from(len))?).context("a name in cmac's pack")?;
        let parts: Vec<&str> = name.split('/').collect();
        if parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains(['\\', ':'])) {
            bail!("a name in cmac's pack is not a plain path: {name}");
        }
        let size = u64::from_le_bytes(take(&mut at, 8)?.try_into()?);
        let bytes = take(&mut at, usize::try_from(size)?)?;
        files.push((parts, bytes));
    }
    Ok(files)
}

/// Unpacks `pack` into `root\name` (through a folder of its own, renamed
/// when complete) unless it is there already; that folder.
fn unpack(pack: &[u8], name: &str, root: &Path) -> Result<Option<PathBuf>> {
    // A plain pack is read first (an empty one is no folder, a bad one an
    // error); a compressed one always has files (`build.rs`), and is only
    // unpacked when its folder is not there yet (2026-12-08).
    if !is_compressed(pack) && entries(pack)?.is_empty() {
        return Ok(None);
    }
    let dir = root.join(name);
    if dir.join(DONE).is_file() {
        return Ok(Some(dir));
    }
    let plain = plain(pack)?;
    let files = entries(&plain)?;
    if files.is_empty() {
        return Ok(None);
    }
    let part = root.join(format!("{name}.part-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&part);
    for (parts, bytes) in &files {
        let to = parts.iter().fold(part.clone(), |p, s| p.join(s));
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("making {}", parent.display()))?;
        }
        std::fs::write(&to, bytes).with_context(|| format!("writing {}", to.display()))?;
    }
    std::fs::write(part.join(DONE), format!("{} files, unpacked from mudskipper.exe\r\n", files.len()))?;
    // An earlier start that did not finish.
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = std::fs::rename(&part, &dir) {
        let _ = std::fs::remove_dir_all(&part);
        if !dir.join(DONE).is_file() {
            return Err(e).with_context(|| format!("moving the unpacked files to {}", dir.display()));
        }
    }
    // Other launchers' files: given back where nothing holds them.
    if let Ok(read) = std::fs::read_dir(root) {
        for entry in read.flatten() {
            let other = entry.file_name().to_string_lossy().into_owned();
            // (Not another process's unpacking of the same pack, 2026-12-14:
            // the shader jobs and a play run may both unpack the ray tracing
            // shaders at their first start.)
            if other != name && !other.starts_with(&format!("{name}.part-")) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    Ok(Some(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&(files.len() as u32).to_le_bytes());
        for (name, bytes) in files {
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        out
    }

    #[test]
    fn a_pack_is_unpacked_once_and_older_ones_are_cleared() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("cmac-engine");
        let old = root.join("0000000000000000");
        std::fs::create_dir_all(&old).unwrap();
        let p = pack(&[("cmac.exe", b"MZ"), ("D3D12/D3D12Core.dll", b"core"), ("shader-replace/a.compute.dxil", b"dxil")]);
        let dir = unpack(&p, "1111222233334444", &root).unwrap().unwrap();
        assert_eq!(dir, root.join("1111222233334444"));
        let exe = dir.join("cmac.exe");
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ");
        assert_eq!(std::fs::read(root.join("1111222233334444").join("D3D12").join("D3D12Core.dll")).unwrap(), b"core");
        assert!(root.join("1111222233334444").join("shader-replace").join("a.compute.dxil").is_file());
        assert!(!old.exists(), "an older launcher's files are cleared");
        // A second time: kept as it is.
        std::fs::write(&exe, b"kept").unwrap();
        assert_eq!(unpack(&p, "1111222233334444", &root).unwrap().unwrap(), dir);
        assert_eq!(std::fs::read(&exe).unwrap(), b"kept");
    }

    #[test]
    fn this_launchers_dlss_pack_reads() {
        // Unpacked first where compressed (2026-12-08).
        let plain = plain(DLSS_PACK).unwrap();
        let files = entries(&plain).unwrap();
        if !files.is_empty() {
            let names: Vec<String> = files.iter().map(|(p, _)| p.join("/")).collect();
            assert!(names.iter().any(|n| n.eq_ignore_ascii_case("nvngx_dlss.dll")), "the DLSS model in the pack");
        }
    }

    include!("../../vise_pins.rs");

    /// VISE's kit (2026-12-18): where carried, the runtime, both stock
    /// plugins as pinned, its settings and its licence.
    #[test]
    fn this_launchers_vise_pack_reads() {
        let files = vise_files().unwrap();
        assert_eq!(carries_vise(), !files.is_empty());
        if files.is_empty() {
            return;
        }
        let digest = |name: &str| files.iter().find(|(n, _)| n == name).map(|(_, b)| blake3::hash(b).to_hex().to_string());
        assert_eq!(digest(VISE_CORE.0).as_deref(), Some(VISE_CORE.1));
        for (name, pin) in VISE_PLUGINS {
            assert_eq!(digest(&format!("plugins/{name}")).as_deref(), Some(pin), "{name}");
        }
        assert!(digest("vise.ini").is_some() && digest("notices/VISE.txt").is_some());
    }

    #[test]
    fn an_empty_pack_is_none_and_a_bad_one_an_error() {
        let home = tempfile::tempdir().unwrap();
        assert!(unpack(&pack(&[]), "x", home.path()).unwrap().is_none());
        assert!(unpack(&pack(&[("../evil.exe", b"x")]), "x", home.path()).is_err());
        assert!(unpack(&pack(&[("cmac.exe", b"MZ")])[..20], "x", home.path()).is_err());
        assert!(unpack(b"nonsense", "x", home.path()).is_err());
    }

    /// AMD's files are always in this program, compressed, and unpack whole
    /// into their own folder (2026-12-08).
    #[test]
    fn this_launchers_fsr_pack_reads_and_unpacks() {
        // Through the x86 branch filter since 2026-12-11 (`MUDPACKX`).
        assert!(FSR_PACK.starts_with(PACKED_X86), "AMD's files are compressed");
        let plain = plain(FSR_PACK).unwrap();
        let files = entries(&plain).unwrap();
        let names: Vec<String> = files.iter().map(|(p, _)| p.join("/")).collect();
        for needed in ["LICENSE.txt", "amd_fidelityfx_loader_dx12.dll", "amd_fidelityfx_upscaler_dx12.dll", "amd_fidelityfx_framegeneration_dx12.dll"] {
            assert!(names.iter().any(|n| n == needed), "{needed} in the pack");
        }
        let upscaler = files.iter().find(|(p, _)| p.join("/") == "amd_fidelityfx_upscaler_dx12.dll").unwrap().1;
        let home = tempfile::tempdir().unwrap();
        let dir = fsr_unpacked(home.path()).unwrap().unwrap();
        assert_eq!(std::fs::read(dir.join("amd_fidelityfx_upscaler_dx12.dll")).unwrap(), upscaler);
        assert!(dir.join(DONE).is_file());
    }

    /// A compressed pack cut short or holding nothing is an error, not a
    /// half-written folder (2026-12-08).
    #[test]
    fn a_bad_compressed_pack_is_an_error() {
        let home = tempfile::tempdir().unwrap();
        let mut short = PACKED.to_vec();
        short.extend_from_slice(&[1, 2, 3]);
        assert!(unpack(&short, "x", home.path()).is_err());
        let mut empty = PACKED.to_vec();
        empty.extend_from_slice(&10u64.to_le_bytes());
        empty.extend_from_slice(&(1u32 << 20).to_le_bytes());
        assert!(unpack(&empty, "y", home.path()).is_err());
        assert!(!home.path().join("x").join(DONE).exists() && !home.path().join("y").join(DONE).exists());
    }

    /// Host ray tracing's replacement shaders (2026-12-14): where this build
    /// carries them, they are compiled shaders and their sidecars by their
    /// names, and they unpack whole into a folder `rt::replace` reads.
    #[test]
    fn this_launchers_rt_pack_reads_and_unpacks() {
        if !holds_files(RT_PACK) {
            eprintln!("skipped: this build carries no ray tracing shaders (MUD_RT_PACK=0, or none were compiled)");
            assert!(!inside().contains(&"rt"));
            return;
        }
        assert!(RT_PACK.starts_with(PACKED_X86), "the shaders are compressed");
        assert!(inside().contains(&"rt"));
        let plain = plain(RT_PACK).unwrap();
        let files = entries(&plain).unwrap();
        let names: Vec<String> = files.iter().map(|(p, _)| p.join("/")).collect();
        // Each one `<16 hex digits>.<stage>.<kind>`, at the top or in a build's folder.
        let named = |n: &str| {
            let file = n.rsplit('/').next().unwrap_or(n);
            let (hash, rest) = file.split_once('.').unwrap_or_default();
            hash.len() == 16
                && hash.bytes().all(|b| b.is_ascii_hexdigit())
                && [".dxil", ".views", ".interface", ".dxc-errors.txt"].iter().any(|k| rest.ends_with(k))
        };
        assert!(names.iter().all(|n| named(n)), "only replacement files: {:?}", names.iter().find(|n| !named(n)));
        assert!(names.iter().any(|n| !n.contains('/') && n.ends_with(".dxil")), "compiled shaders at the top");
        let home = tempfile::tempdir().unwrap();
        let dir = rt_unpacked(home.path()).unwrap().unwrap();
        assert_eq!(dir.parent(), Some(home.path().join("shader-replace").as_path()));
        assert!(dir.join(DONE).is_file());
        let (first, bytes) = files.iter().find(|(p, _)| p.len() == 1 && p[0].ends_with(".dxil")).unwrap();
        assert_eq!(std::fs::read(dir.join(first[0])).unwrap(), *bytes);
        // Read as `carried` says: there, and unpacked into that folder.
        assert_eq!(carried(home.path())[3], (true, Some(dir)));
    }

    /// `mudskipper.exe packs` lists the four packs in their order, by name;
    /// AMD's FidelityFX files are always among them (2026-12-14).
    #[test]
    fn every_pack_is_listed_by_name() {
        let listed = listing().unwrap();
        let names: Vec<&str> = listed.iter().map(|l| l.name).collect();
        assert_eq!(names, ["cmac", "dlss", "fsr", "rt"]);
        let fsr = &listed[2];
        assert_eq!(fsr.files, 4);
        assert!(fsr.bytes > fsr.packed, "compressed");
        assert!(inside().contains(&"fsr"));
        for l in &listed {
            assert_eq!(l.files > 0, inside().contains(&l.name), "{}", l.name);
        }
    }

    /// Another process's unpacking of the same pack is not cleared as an
    /// older launcher's files (2026-12-14).
    #[test]
    fn another_unpacking_of_the_same_pack_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("shader-replace");
        let theirs = root.join("1111222233334444.part-99999");
        let old = root.join("0000000000000000");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::create_dir_all(&old).unwrap();
        let p = pack(&[("0123456789abcdef.compute.dxil", b"dxil"), ("wide/0123456789abcdef.compute.dxil", b"wide")]);
        let dir = unpack(&p, "1111222233334444", &root).unwrap().unwrap();
        assert_eq!(std::fs::read(dir.join("wide").join("0123456789abcdef.compute.dxil")).unwrap(), b"wide");
        assert!(theirs.is_dir(), "the other process's folder stays");
        assert!(!old.exists(), "an older launcher's files are cleared");
    }

    /// Ready Check's shader audit (2026-12-18): a changed, a missing and a
    /// foreign file are each told; the mark of a whole folder is not foreign.
    #[test]
    fn an_unpacked_folder_is_compared_with_its_pack() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("x");
        std::fs::create_dir_all(dir.join("wide")).unwrap();
        let files = vec![
            ("a.compute.dxil".to_owned(), *blake3::hash(b"a").as_bytes()),
            ("wide/b.compute.dxil".to_owned(), *blake3::hash(b"b").as_bytes()),
            ("c.pixel.dxil".to_owned(), *blake3::hash(b"c").as_bytes()),
        ];
        std::fs::write(dir.join("a.compute.dxil"), b"a").unwrap();
        std::fs::write(dir.join("wide").join("b.compute.dxil"), b"changed").unwrap();
        std::fs::write(dir.join("mine.compute.dxil"), b"x").unwrap();
        std::fs::write(dir.join(DONE), b"1").unwrap();
        let audit = compare(&dir, &files);
        assert_eq!((audit.changed, audit.missing, audit.foreign), (vec!["wide/b.compute.dxil".to_owned()], vec!["c.pixel.dxil".to_owned()], vec!["mine.compute.dxil".to_owned()]));
        std::fs::write(dir.join("wide").join("b.compute.dxil"), b"b").unwrap();
        std::fs::write(dir.join("c.pixel.dxil"), b"c").unwrap();
        std::fs::remove_file(dir.join("mine.compute.dxil")).unwrap();
        assert!(compare(&dir, &files).whole());
    }

    #[test]
    fn this_launchers_pack_reads() {
        // Unpacked first where compressed (2026-12-08).
        let plain = plain(PACK).unwrap();
        let files = entries(&plain).unwrap();
        if !files.is_empty() {
            let names: Vec<String> = files.iter().map(|(p, _)| p.join("/")).collect();
            for needed in ["cmac.exe", "D3D12/D3D12Core.dll"] {
                assert!(names.iter().any(|n| n == needed), "{needed} in the pack");
            }
            assert!(names.iter().any(|n| n.starts_with("shader-replace/")), "shaders in the pack");
            promoted_programs_are_packed_compiled(&files);
        }
    }

    /// 2026-12-18. Every promoted program of `nvidia/cmac/shaders/promoted`
    /// is in the pack compiled, with its `.promoted` beside it, and no shader
    /// source is (an earlier build carried the `.hlsl` files, and cmac loaded
    /// none of them). `build.rs` refuses such a pack too (`check_promoted`).
    fn promoted_programs_are_packed_compiled(files: &[(Vec<&str>, &[u8])]) {
        let names: Vec<String> = files.iter().map(|(p, _)| p.join("/")).collect();
        assert!(!names.iter().any(|n| n.ends_with(".hlsl") || n.ends_with(".hlsli")), "a shader source in the pack");
        let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../nvidia/cmac/shaders/promoted");
        let mut declared = 0;
        for source in std::fs::read_dir(&sources).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()) {
            let Some(stem) = source.strip_suffix(".hlsl") else { continue };
            declared += 1;
            let program = files.iter().find(|(p, _)| p.join("/") == format!("shader-replace/promoted/{stem}.dxil"));
            assert!(program.is_some_and(|(_, b)| b.starts_with(b"DXBC")), "{stem}.dxil compiled in the pack");
            assert!(names.contains(&format!("shader-replace/promoted/{stem}.promoted")), "{stem}.promoted in the pack");
        }
        assert!(declared > 0, "no promoted program in {}", sources.display());
        let packed = names.iter().filter(|n| n.starts_with("shader-replace/promoted/")).count();
        assert_eq!(packed, 2 * declared, "only the promoted programs and their declarations: {names:?}");
    }
}
