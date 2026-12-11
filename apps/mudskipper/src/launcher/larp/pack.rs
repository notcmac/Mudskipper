//! Larp's files built into this program (`build.rs` packs them from larp's
//! build tree: `larp.exe`, `SDL3.dll`, `D3D12\D3D12Core.dll` and the
//! replacement shaders), so that `mudskipper.exe` alone is enough on an
//! NVIDIA card. A PC given only the launcher had no `larp` folder beside it:
//! Mudskipper played in larp's place and overfilled the card's 8 GB, 3 frames
//! a second (play log of an RTX 4060, 2026-12-06). They are unpacked under
//! `%LOCALAPPDATA%\mudskipper\larp-engine\<hash>` the first time they are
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

/// The pack `build.rs` wrote: `LARPPACK`, the number of files (u32), then for
/// each its path with `/` (u16 length, UTF-8) and its bytes (u64 length).
static PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/larp-pack.bin"));
/// Larp's official AMD release, in the same format (`build.rs`'s
/// `larp_amd_pack`, 2026-12-11): the engine Larp+ runs on an AMD card.
static AMD_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/larp-amd-pack.bin"));
/// NVIDIA's DLSS files, in the same format (`build.rs`'s `dlss_pack`).
static DLSS_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/dlss-pack.bin"));
/// AMD's FidelityFX files, in the same format (`build.rs`'s `fsr_pack`,
/// 2026-12-08; they were four `include_bytes!` in `launcher.rs`).
static FSR_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fsr-pack.bin"));
const MAGIC: &[u8; 8] = b"LARPPACK";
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

/// Larp's program unpacked from this one into `home\larp-engine`; `None`
/// where this launcher was built without larp's files.
pub(in crate::launcher) fn unpacked(home: &Path) -> Result<Option<PathBuf>> {
    static NAME: OnceLock<String> = OnceLock::new();
    Ok(unpack(PACK, name_of(PACK, &NAME), &home.join("larp-engine"))?.map(|dir| dir.join("larp.exe")))
}

/// Larp's official AMD release unpacked from this one into
/// `home\larp-amd-engine` (2026-12-11); `None` where this launcher was built
/// without it.
pub(in crate::launcher) fn amd_unpacked(home: &Path) -> Result<Option<PathBuf>> {
    static NAME: OnceLock<String> = OnceLock::new();
    Ok(unpack(AMD_PACK, name_of(AMD_PACK, &NAME), &home.join("larp-amd-engine"))?.map(|dir| dir.join("larp.exe")))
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

/// For larp's files, NVIDIA's DLSS files and AMD's FidelityFX files in turn:
/// whether this program carries them, and the folder under `home` they were
/// unpacked into, once they have been. Read only: nothing is unpacked here,
/// so it can be asked beside a run that is unpacking (2026-12-10, the
/// launcher rework: the Runtimes page says "Built in" for what rides in the
/// exe, `launcher::runtimes`).
///
/// On an AMD card (`amd`) larp's are larp's official AMD release's
/// (2026-12-11, `amd_unpacked`): what Larp+ plays there.
pub(in crate::launcher) fn carried(home: &Path, amd: bool) -> [(bool, Option<PathBuf>); 3] {
    let larp = if amd { (AMD_PACK, "larp-amd-engine") } else { (PACK, "larp-engine") };
    [larp, (DLSS_PACK, "dlss-files"), (FSR_PACK, "fidelityfx-files")].map(|(pack, root)| {
        let has = is_compressed(pack) || entries(pack).is_ok_and(|files| !files.is_empty());
        let unpacked = || std::fs::read_dir(home.join(root)).ok()?.flatten().map(|e| e.path()).find(|dir| dir.join(DONE).is_file());
        (has, if has { unpacked() } else { None })
    })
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
        bail!("larp's pack is cut short");
    }
    let (head, rest) = at.split_at(n);
    *at = rest;
    Ok(head)
}

/// The files of `pack`: each one's path parts and bytes.
fn entries(pack: &[u8]) -> Result<Vec<(Vec<&str>, &[u8])>> {
    let mut at = pack.strip_prefix(MAGIC.as_slice()).context("not larp's pack")?;
    let count = u32::from_le_bytes(take(&mut at, 4)?.try_into()?);
    let mut files = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let len = u16::from_le_bytes(take(&mut at, 2)?.try_into()?);
        let name = std::str::from_utf8(take(&mut at, usize::from(len))?).context("a name in larp's pack")?;
        let parts: Vec<&str> = name.split('/').collect();
        if parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains(['\\', ':'])) {
            bail!("a name in larp's pack is not a plain path: {name}");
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
            if entry.file_name().to_string_lossy() != name {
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
        let root = home.path().join("larp-engine");
        let old = root.join("0000000000000000");
        std::fs::create_dir_all(&old).unwrap();
        let p = pack(&[("larp.exe", b"MZ"), ("D3D12/D3D12Core.dll", b"core"), ("shader-replace/a.compute.dxil", b"dxil")]);
        let dir = unpack(&p, "1111222233334444", &root).unwrap().unwrap();
        assert_eq!(dir, root.join("1111222233334444"));
        let exe = dir.join("larp.exe");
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

    #[test]
    fn an_empty_pack_is_none_and_a_bad_one_an_error() {
        let home = tempfile::tempdir().unwrap();
        assert!(unpack(&pack(&[]), "x", home.path()).unwrap().is_none());
        assert!(unpack(&pack(&[("../evil.exe", b"x")]), "x", home.path()).is_err());
        assert!(unpack(&pack(&[("larp.exe", b"MZ")])[..20], "x", home.path()).is_err());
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

    #[test]
    fn this_launchers_pack_reads() {
        // Unpacked first where compressed (2026-12-08).
        let plain = plain(PACK).unwrap();
        let files = entries(&plain).unwrap();
        if !files.is_empty() {
            let names: Vec<String> = files.iter().map(|(p, _)| p.join("/")).collect();
            for needed in ["larp.exe", "D3D12/D3D12Core.dll"] {
                assert!(names.iter().any(|n| n == needed), "{needed} in the pack");
            }
            assert!(names.iter().any(|n| n.starts_with("shader-replace/")), "shaders in the pack");
        }
    }

    /// Larp's AMD release reads back whole through the x86 filter, with what
    /// it needs beside it and without what it does not (2026-12-11).
    #[test]
    fn this_launchers_amd_pack_reads() {
        let plain = plain(AMD_PACK).unwrap();
        let files = entries(&plain).unwrap();
        if !files.is_empty() {
            assert!(AMD_PACK.starts_with(PACKED_X86));
            let names: Vec<String> = files.iter().map(|(p, _)| p.join("/")).collect();
            for needed in ["larp.exe", "D3D12/D3D12Core.dll", "LICENSE.txt"] {
                assert!(names.iter().any(|n| n == needed), "{needed} in the pack");
            }
            assert!(names.iter().any(|n| n.starts_with("shader-replace/")), "shaders in the pack");
            assert!(!names.iter().any(|n| n.starts_with("fsr/") || n.starts_with("dlss/") || n.contains("nvidia-od") || n.ends_with(".ps1")), "{names:?}");
            let exe = files.iter().find(|(p, _)| p.join("/") == "larp.exe").unwrap().1;
            assert!(exe.starts_with(b"MZ"), "larp.exe whole");
        }
    }
}
