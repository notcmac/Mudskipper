//! Larp's files built into this program (`build.rs` packs them from larp's
//! build tree: `larp.exe`, `SDL3.dll`, `D3D12\D3D12Core.dll` and the
//! replacement shaders), so that `mudskipper.exe` alone is enough on an
//! NVIDIA card. A PC given only the launcher had no `larp` folder beside it:
//! Mudskipper played in larp's place and overfilled the card's 8 GB, 3 frames
//! a second (play log of an RTX 4060, 2026-12-06). They are unpacked under
//! `%LOCALAPPDATA%\mudskipper\larp-engine\<hash>` the first time they are
//! needed, and a launcher with other files unpacks its own beside them and
//! clears the older ones.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};

/// The pack `build.rs` wrote: `LARPPACK`, the number of files (u32), then for
/// each its path with `/` (u16 length, UTF-8) and its bytes (u64 length).
static PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/larp-pack.bin"));
const MAGIC: &[u8; 8] = b"LARPPACK";
/// Written last in an unpacked folder: its files are all there.
const DONE: &str = "unpacked.txt";

/// Larp's program unpacked from this one into `home\larp-engine`; `None`
/// where this launcher was built without larp's files.
pub(in crate::launcher) fn unpacked(home: &Path) -> Result<Option<PathBuf>> {
    static NAME: OnceLock<String> = OnceLock::new();
    let name = NAME.get_or_init(|| blake3::hash(PACK).to_hex().as_str()[..16].to_owned());
    unpack(PACK, name, &home.join("larp-engine"))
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
/// when complete) unless it is there already; its `larp.exe`.
fn unpack(pack: &[u8], name: &str, root: &Path) -> Result<Option<PathBuf>> {
    let files = entries(pack)?;
    if files.is_empty() {
        return Ok(None);
    }
    let dir = root.join(name);
    if dir.join(DONE).is_file() {
        return Ok(Some(dir.join("larp.exe")));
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
    std::fs::write(part.join(DONE), format!("{} files of larp's, unpacked from mudskipper.exe\r\n", files.len()))?;
    // An earlier start that did not finish.
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = std::fs::rename(&part, &dir) {
        let _ = std::fs::remove_dir_all(&part);
        if !dir.join(DONE).is_file() {
            return Err(e).with_context(|| format!("moving larp's files to {}", dir.display()));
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
    Ok(Some(dir.join("larp.exe")))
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
        let exe = unpack(&p, "1111222233334444", &root).unwrap().unwrap();
        assert_eq!(exe, root.join("1111222233334444").join("larp.exe"));
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ");
        assert_eq!(std::fs::read(root.join("1111222233334444").join("D3D12").join("D3D12Core.dll")).unwrap(), b"core");
        assert!(root.join("1111222233334444").join("shader-replace").join("a.compute.dxil").is_file());
        assert!(!old.exists(), "an older launcher's files are cleared");
        // A second time: kept as it is.
        std::fs::write(&exe, b"kept").unwrap();
        assert_eq!(unpack(&p, "1111222233334444", &root).unwrap().unwrap(), exe);
        assert_eq!(std::fs::read(&exe).unwrap(), b"kept");
    }

    #[test]
    fn an_empty_pack_is_none_and_a_bad_one_an_error() {
        let home = tempfile::tempdir().unwrap();
        assert!(unpack(&pack(&[]), "x", home.path()).unwrap().is_none());
        assert!(unpack(&pack(&[("../evil.exe", b"x")]), "x", home.path()).is_err());
        assert!(unpack(&pack(&[("larp.exe", b"MZ")])[..20], "x", home.path()).is_err());
        assert!(unpack(b"nonsense", "x", home.path()).is_err());
    }

    #[test]
    fn this_launchers_pack_reads() {
        let files = entries(PACK).unwrap();
        if !files.is_empty() {
            let names: Vec<String> = files.iter().map(|(p, _)| p.join("/")).collect();
            for needed in ["larp.exe", "D3D12/D3D12Core.dll"] {
                assert!(names.iter().any(|n| n == needed), "{needed} in the pack");
            }
            assert!(names.iter().any(|n| n.starts_with("shader-replace/")), "shaders in the pack");
        }
    }
}
