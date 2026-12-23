//! The graphics driver's own cache of CMAC's compiled pipelines, cleared once
//! it has grown far past what the engine still uses.
//!
//! NVIDIA's driver keeps every pipeline a program ever compiled in two files
//! of `%LOCALAPPDATA%\NVIDIA\DXCache`, one pair a program name, and reads the
//! pair whole whenever that program opens the card. It drops nothing before
//! its size cap (100 GB where the player raised it), so each new build of the
//! engine adds a set of its own and the old ones stay. On the owner's PC on
//! 2026-12-23 the pair was 48 GB: a program named `cmac.exe` that did nothing
//! but open the card took 30 s and filled the PC's memory (19.6 GB held, 0.5
//! GB left free), the same program under another name 0.2 s. Every start of
//! the engine paid that, with the launcher's bar standing.
//!
//! The engine keeps each pipeline itself (`cache\pipelines\blobs-...`), and a
//! pipeline is made from that copy without the driver's: 24 pipelines the
//! driver compiles in 2,077 ms each took 33 ms each from their copies with
//! its cache empty, and 26 ms with it full (measured the same day). So once
//! the launcher's passes have every listed pipeline on disk, the pair can go.
//!
//! Which files are the engine's own is said by the engine: it writes the
//! names of those the driver mapped into it to [`FILES`]
//! (`cmac-gpu/src/drivercache.rs`). No other program's are touched.

use std::io::Write;
use std::path::{Path, PathBuf};

/// The engine's list, in its pipelines folder: a file name a line.
const FILES: &str = "driver-cache-files.txt";
/// The program the pair was last cleared for, beside it: once for each, so a
/// set that is large by itself is not cleared at every Play.
const CLEARED: &str = "driver-cache-cleared.txt";
/// The size from which the pair is cleared. A whole set of one build is
/// about 2 GB of pipelines.
const LIMIT: u64 = 8 << 30;

/// The files named in the engine's list `text`: names of the driver's form
/// alone (sixteen hexadecimal digits and `.nvph`), so nothing outside its
/// folder can be meant.
fn named(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|name| {
            name.strip_suffix(".nvph").is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .collect()
}

/// The files of `folder` that belong to `names`: those named, and the other
/// half of each one's pair. The driver tells a program by the last eight
/// digits of a name and maps the halves one after the other, so the engine's
/// list can hold one alone: on the owner's PC on 2026-12-23 it did, the
/// 32 GB half went, the 16 GB one stayed and the next start still took 31 s.
fn pairs(folder: &Path, names: &[&str]) -> Vec<(PathBuf, u64)> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut files: Vec<(PathBuf, u64)> = entries
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            // (Names of the driver's form alone: [`named`], whose sixteen
            // digits are ASCII, so the cut at eight is between two of them.)
            !named(&name).is_empty() && names.iter().any(|n| n[8..].eq_ignore_ascii_case(&name[8..]))
        })
        .filter_map(|e| e.metadata().ok().filter(|m| m.is_file()).map(|m| (e.path(), m.len())))
        .collect();
    files.sort();
    files
}

/// Clears the pair in `folder` that the engine's list in `pipelines` names,
/// where it is over [`LIMIT`] and was not cleared for `program` before; the
/// bytes given back.
fn clear(folder: &Path, pipelines: &Path, program: &str) -> std::io::Result<Option<u64>> {
    let Ok(text) = std::fs::read_to_string(pipelines.join(FILES)) else { return Ok(None) };
    let files = pairs(folder, &named(&text));
    let size = files.iter().map(|f| f.1).sum::<u64>();
    let stamp = pipelines.join(CLEARED);
    if size < LIMIT || std::fs::read_to_string(&stamp).is_ok_and(|was| was.trim() == program) {
        return Ok(None);
    }
    // (One still open in another run of the engine is refused by Windows, and
    // the rest stay with it.)
    for (path, _) in &files {
        std::fs::remove_file(path)?;
    }
    std::fs::write(stamp, program)?;
    Ok(Some(size))
}

/// Clears the driver's cache of the engine `exe` where it has outgrown its
/// use ([`clear`]), said in the run's output. Called where every listed
/// pipeline is known to be on disk. `MUD_DRIVER_CACHE_TIDY=0` leaves it.
pub(super) fn tidy(exe: &Path, pipelines: &Path, out: &mut std::fs::File) {
    if std::env::var("MUD_DRIVER_CACHE_TIDY").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    let Some(local) = std::env::var_os("LOCALAPPDATA") else { return };
    let folder = PathBuf::from(local).join("NVIDIA").join("DXCache");
    // (Each engine is unpacked into a folder named by its own bytes.)
    let program = exe.parent().and_then(Path::file_name).unwrap_or(exe.as_os_str()).to_string_lossy();
    let _ = match clear(&folder, pipelines, &program) {
        Ok(None) => Ok(()),
        Ok(Some(size)) => writeln!(
            out,
            "driver cache   {} GB of old compiled pipelines cleared from the driver's own cache: every one CMAC uses is in its own store",
            size >> 30
        ),
        Err(e) => writeln!(out, "driver cache   could not be cleared ({e}): left as it is"),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_drivers_own_names_are_taken() {
        let text = "33cba91c6334c561.nvph\n0002A91C6334C561.nvph\r\n..\\33cba91c6334c561.nvph\nC:\\a.nvph\nnotes.txt\n33cba91c6334c56.nvph\n\n";
        assert_eq!(named(text), ["33cba91c6334c561.nvph", "0002A91C6334C561.nvph"]);
    }

    #[test]
    fn a_large_pair_goes_once_for_each_program_and_nothing_else_does() {
        let root = std::env::temp_dir().join(format!("mud-driver-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (folder, pipelines) = (root.join("DXCache"), root.join("pipelines"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&pipelines).unwrap();
        // (Sparse, so nothing of it is written to the disk.)
        let file = |name: &str, size: u64| {
            let path = folder.join(name);
            let f = std::fs::File::create(&path).unwrap();
            let _ = std::process::Command::new("fsutil").args(["sparse", "setflag"]).arg(&path).output();
            f.set_len(size).unwrap();
        };
        let (a, b, other) = ("33cba91c6334c561.nvph", "0002a91c6334c561.nvph", "33cba91c4c067f6b.nvph");
        file(a, LIMIT / 2);
        file(b, 1 << 20);
        file(other, 1 << 20);
        // No list yet: nothing is known to be the engine's.
        assert_eq!(clear(&folder, &pipelines, "one").unwrap(), None);
        // (The engine saw one of the pair alone, as on the owner's PC: both go.)
        std::fs::write(pipelines.join(FILES), format!("{a}\n")).unwrap();
        // Under the limit: kept.
        assert_eq!(clear(&folder, &pipelines, "one").unwrap(), None);
        file(a, LIMIT);
        assert_eq!(clear(&folder, &pipelines, "one").unwrap(), Some(LIMIT + (1 << 20)));
        assert!(!folder.join(a).exists() && !folder.join(b).exists() && folder.join(other).exists());
        // Grown again under the same program: left; another program's Play clears it.
        file(a, LIMIT);
        assert_eq!(clear(&folder, &pipelines, "one").unwrap(), None);
        assert_eq!(clear(&folder, &pipelines, "two").unwrap(), Some(LIMIT));
        std::fs::remove_dir_all(&root).unwrap();
    }
}