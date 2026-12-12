//! The saves, backed up before every Play (2026-12-10, from the survey of
//! other launchers: MiniXS-Launcher, ember and VIctory-Launcher keep a copy
//! of the saves before each start).
//!
//! Each engine keeps its own saves: Mudskipper's under its data folder
//! (`MUD_DATA_DIR`, else `%LOCALAPPDATA%\mudskipper\data`), cmac's under
//! `%LOCALAPPDATA%\mudskipper\cmac\data` (`launcher::cmac`). Before a Play,
//! every title's `saves` folder of the engine that plays is copied to
//! `%LOCALAPPDATA%\mudskipper\save-backups\<engine>\<local date_time>\<title>\saves`,
//! unless nothing changed since that engine's newest backup (same files,
//! sizes and times). The newest [`KEPT`] backups of each engine are kept.
//! The saves are only read. `MUD_SAVE_BACKUP=0` turns it off.
//!
//! To restore one, quit the game and copy a backup's `<title>\saves` folder
//! over the engine's own.

use std::path::{Path, PathBuf};

/// How many backups of each engine are kept.
pub(super) const KEPT: usize = 10;

/// The file in a backup that holds its fingerprint ([`fingerprint`]).
const MARK: &str = "fingerprint.txt";

/// Whether backups are made: on unless `MUD_SAVE_BACKUP` is `0`, `off`,
/// `false` or `no` in the launcher's settings or the environment.
pub(super) fn enabled(settings: &std::collections::BTreeMap<String, String>) -> bool {
    let value = settings.get("MUD_SAVE_BACKUP").cloned().or_else(|| std::env::var("MUD_SAVE_BACKUP").ok());
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// Backs up `data`'s saves for `engine` (a folder name: `mudskipper` or
/// `cmac`) under `home`, named `stamp`. What was done, for the log; `None`
/// when there were no saves.
pub(super) fn before_play(engine: &str, data: &Path, home: &Path, stamp: &str) -> Option<String> {
    let saves = saves_of(data);
    if saves.is_empty() {
        return None;
    }
    let print = fingerprint(data, &saves);
    let root = home.join("save-backups").join(engine);
    if newest(&root).is_some_and(|last| std::fs::read_to_string(last.join(MARK)).is_ok_and(|s| s.trim() == print)) {
        return Some(format!("{engine}: unchanged since the newest backup"));
    }
    let to = root.join(stamp);
    let mut files = 0;
    for (title, from) in &saves {
        match copy_tree(from, &to.join(title).join("saves")) {
            Ok(n) => files += n,
            Err(e) => {
                // A part copy is not a backup: removed, so the next Play tries again.
                let _ = std::fs::remove_dir_all(&to);
                return Some(format!("{engine}: not backed up ({e})"));
            }
        }
    }
    if let Err(e) = std::fs::write(to.join(MARK), &print) {
        let _ = std::fs::remove_dir_all(&to);
        return Some(format!("{engine}: not backed up ({e})"));
    }
    prune(&root, KEPT);
    Some(format!("{engine}: {files} files to {}", to.display()))
}

/// Each title's `saves` folder under `data`: (title folder name, path),
/// sorted by name. (Also the saves choice's, `super::saves`, 2026-12-12.)
pub(super) fn saves_of(data: &Path) -> Vec<(String, PathBuf)> {
    let mut saves: Vec<(String, PathBuf)> = std::fs::read_dir(data)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("saves").is_dir())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().join("saves")))
        .collect();
    saves.sort();
    saves
}

/// The saves' files (path under `data`, size, time written), hashed
/// (64-bit FNV-1a, the same on every build): equal when nothing changed.
fn fingerprint(data: &Path, saves: &[(String, PathBuf)]) -> String {
    let mut lines = Vec::new();
    for (_, dir) in saves {
        list(dir, &mut |path, meta| {
            let at = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            let name = path.strip_prefix(data).unwrap_or(path).to_string_lossy().replace('\\', "/");
            lines.push(format!("{name}\t{}\t{at}", meta.len()));
        });
    }
    lines.sort();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in lines.join("\n").bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x} {} files", lines.len())
}

fn list(dir: &Path, each: &mut dyn FnMut(&Path, &std::fs::Metadata)) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            list(&path, each);
        } else {
            each(&path, &meta);
        }
    }
}

/// Copies the folder `from` into `to` (made where missing), files and
/// folders; how many files. (Also the saves choice's import, 2026-12-12.)
pub(super) fn copy_tree(from: &Path, to: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(to)?;
    let mut n = 0;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            n += copy_tree(&path, &to.join(entry.file_name()))?;
        } else {
            std::fs::copy(&path, to.join(entry.file_name()))?;
            n += 1;
        }
    }
    Ok(n)
}

/// The backups under `root`, oldest first (their names sort by date and time).
fn backups(root: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join(MARK).is_file())
        .collect();
    all.sort();
    all
}

fn newest(root: &Path) -> Option<PathBuf> {
    backups(root).pop()
}

/// Removes all but the newest `keep` backups under `root`.
fn prune(root: &Path, keep: usize) {
    let all = backups(root);
    for old in &all[..all.len().saturating_sub(keep)] {
        let _ = std::fs::remove_dir_all(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save(data: &Path, title: &str, file: &str, bytes: &[u8]) {
        let path = data.join(title).join("saves").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn saves_are_copied_once_until_they_change() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        save(&data, "7952987A", "u/v1/0", b"progress");
        // A title without saves, and storage, are left alone.
        std::fs::create_dir_all(data.join("00000000").join("storage")).unwrap();

        let done = before_play("mudskipper", &data, home.path(), "2026-12-10_10-00-00").unwrap();
        assert!(done.contains("1 files"), "{done}");
        let copy = home.path().join("save-backups/mudskipper/2026-12-10_10-00-00/7952987A/saves/u/v1/0");
        assert_eq!(std::fs::read(&copy).unwrap(), b"progress");
        assert!(!home.path().join("save-backups/mudskipper/2026-12-10_10-00-00/00000000").exists());

        // Nothing changed: no second copy.
        let again = before_play("mudskipper", &data, home.path(), "2026-12-10_11-00-00").unwrap();
        assert!(again.contains("unchanged"), "{again}");
        assert!(!home.path().join("save-backups/mudskipper/2026-12-10_11-00-00").exists());

        // A new save: a new backup, the old one kept.
        save(&data, "7952987A", "u/v2/0", b"more progress");
        before_play("mudskipper", &data, home.path(), "2026-12-10_12-00-00").unwrap();
        assert!(home.path().join("save-backups/mudskipper/2026-12-10_12-00-00/7952987A/saves/u/v2/0").is_file());
        assert!(copy.is_file());
        // The saves themselves are untouched.
        assert_eq!(std::fs::read(data.join("7952987A/saves/u/v1/0")).unwrap(), b"progress");
    }

    #[test]
    fn no_saves_no_backup() {
        let home = tempfile::tempdir().unwrap();
        assert!(before_play("cmac", &home.path().join("cmac/data"), home.path(), "x").is_none());
        assert!(!home.path().join("save-backups").exists());
    }

    #[test]
    fn only_the_newest_are_kept() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        for i in 0..KEPT + 3 {
            save(&data, "7952987A", "0", format!("save {i}").as_bytes());
            // A different size each time, so the fingerprint differs even
            // where the file system's times are coarse.
            save(&data, "7952987A", "pad", &vec![0; i]);
            before_play("cmac", &data, home.path(), &format!("2026-12-10_10-00-{i:02}")).unwrap();
        }
        let left = backups(&home.path().join("save-backups/cmac"));
        assert_eq!(left.len(), KEPT);
        assert!(left[0].ends_with("2026-12-10_10-00-03"), "{left:?}");
    }

    #[test]
    fn the_switch_turns_it_off() {
        let mut settings = std::collections::BTreeMap::new();
        assert!(enabled(&settings) || std::env::var_os("MUD_SAVE_BACKUP").is_some());
        settings.insert("MUD_SAVE_BACKUP".to_owned(), "0".to_owned());
        assert!(!enabled(&settings));
        settings.insert("MUD_SAVE_BACKUP".to_owned(), " Off ".to_owned());
        assert!(!enabled(&settings));
        settings.insert("MUD_SAVE_BACKUP".to_owned(), "1".to_owned());
        assert!(enabled(&settings));
    }
}
