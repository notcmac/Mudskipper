//! The saves the next Play starts with (2026-12-12, the to-do list: "have an
//! option to pick your save in settings before you play - make it a check
//! that you click (one for fresh game) or one for (import game)").
//!
//! Two switches under Settings > Game & tools > Saves, one at a time, each for
//! the next Play only (the launcher turns it off again as that Play starts):
//!
//! - **Fresh game** ([`set_aside`]): the saves of the engine about to play are
//!   moved out of its data folder, so the game starts as on a new console.
//! - **Import a save** ([`import`]): a folder picked when the switch is turned
//!   on is copied in as the engine's saves; any it had are moved out first.
//!
//! Nothing is deleted: saves moved out go to
//! `%LOCALAPPDATA%\mudskipper\save-backups\set-aside\<engine>\<local date_time>\<title>\saves`
//! (beside the backups `super::backup` makes before every Play, but in a
//! folder of its own that their pruning never reaches), or, where that is on
//! another drive than the data folder, beside them as `saves set aside
//! <date_time>`. To go back, quit the game and move a folder back as `saves`.
//! Both engines, the same way (the user's parity rule).

use std::path::{Path, PathBuf};

use super::backup;

/// Where [`set_aside`] moves saves to under the launcher's `home`.
fn aside_root(home: &Path, engine: &str) -> PathBuf {
    home.join("save-backups").join("set-aside").join(engine)
}

/// Moves `saves` (a title's `saves` folder) out of the way, to `to`, or where
/// that cannot be (another drive), beside it; where it went.
fn move_out(saves: &Path, to: &Path, stamp: &str) -> Result<PathBuf, String> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    if std::fs::rename(saves, to).is_ok() {
        return Ok(to.to_path_buf());
    }
    // (A move across drives is a copy and a delete: not done. Beside it is
    // the same drive.)
    let beside = saves.with_file_name(format!("saves set aside {stamp}"));
    std::fs::rename(saves, &beside).map_err(|e| format!("{} could not be moved aside: {e}", saves.display()))?;
    Ok(beside)
}

/// Fresh game: every title's saves in `data` (the data folder of `engine`,
/// `mudskipper` or the NVIDIA engine's) moved out ([`move_out`]) under
/// `home`, named `stamp`. What was done, for the run's output.
pub(super) fn set_aside(engine: &str, data: &Path, home: &Path, stamp: &str) -> Result<String, String> {
    let saves = backup::saves_of(data);
    if saves.is_empty() {
        return Ok(format!("{engine}: fresh game (there were no saves)"));
    }
    let root = aside_root(home, engine).join(stamp);
    let mut went = Vec::new();
    for (title, from) in &saves {
        went.push(move_out(from, &root.join(title).join("saves"), stamp)?);
    }
    Ok(format!("{engine}: fresh game, {} title(s)' saves moved to {}", went.len(), went[0].parent().and_then(Path::parent).unwrap_or(&root).display()))
}

/// The titles' saves in a folder picked to import: a backup's folder or a data
/// folder (`<title>\saves` inside), a title's folder (`saves` inside), or a
/// `saves` folder itself (its title is the folder it is in).
pub(super) fn sources(from: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !from.is_dir() {
        return Err(format!("{} is not a folder", from.display()));
    }
    let inside = backup::saves_of(from);
    if !inside.is_empty() {
        return Ok(inside);
    }
    if from.join("saves").is_dir() && !name(from).is_empty() {
        return Ok(vec![(name(from), from.join("saves"))]);
    }
    if name(from).eq_ignore_ascii_case("saves")
        && let Some(title) = from.parent().map(name).filter(|t| !t.is_empty())
    {
        return Ok(vec![(title, from.to_path_buf())]);
    }
    Err(format!("no saves in {}: pick a backup's folder, a title's folder or a saves folder", from.display()))
}

/// Import a save: the saves in `from` ([`sources`]) copied into `data` (the
/// data folder of `engine`) as each title's saves, any there moved out first
/// ([`move_out`]) under `home`, named `stamp`. Where a copy fails, what was
/// copied of it is removed and the saves moved out go back. What was done.
pub(super) fn import(engine: &str, from: &Path, data: &Path, home: &Path, stamp: &str) -> Result<String, String> {
    let titles = sources(from)?;
    let root = aside_root(home, engine).join(stamp);
    let mut files = 0;
    for (title, source) in &titles {
        let target = data.join(title).join("saves");
        // (Picking the saves the game uses already would move them out
        // and copy nothing.)
        if same_place(source, &target) {
            return Err(format!("{} are already the saves this engine plays with", source.display()));
        }
        let aside = if target.is_dir() { Some(move_out(&target, &root.join(title).join("saves"), stamp)?) } else { None };
        match backup::copy_tree(source, &target) {
            Ok(n) => files += n,
            Err(e) => {
                // Only our own part copy is removed; the player's saves come back.
                let _ = std::fs::remove_dir_all(&target);
                if let Some(aside) = aside {
                    let _ = std::fs::rename(aside, &target);
                }
                return Err(format!("{} could not be copied: {e}", source.display()));
            }
        }
    }
    Ok(format!("{engine}: imported {files} file(s) of {} title(s) from {}", titles.len(), from.display()))
}

/// Whether `a` and `b` are the same folder (or `a` is inside `b`).
fn same_place(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a.starts_with(b),
        _ => false,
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
    fn a_fresh_game_moves_the_saves_out_and_deletes_nothing() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        save(&data, "7952987A", "u/v1/0", b"progress");
        std::fs::create_dir_all(data.join("00000000").join("storage")).unwrap();
        let done = set_aside("mudskipper", &data, home.path(), "2026-12-12_12-00-00").unwrap();
        assert!(done.contains("fresh game, 1 title(s)"), "{done}");
        assert!(!data.join("7952987A").join("saves").exists(), "the game starts with none");
        let kept = home.path().join("save-backups/set-aside/mudskipper/2026-12-12_12-00-00/7952987A/saves/u/v1/0");
        assert_eq!(std::fs::read(kept).unwrap(), b"progress");
        assert!(data.join("00000000").join("storage").is_dir(), "the rest is left alone");
        // None left: nothing to do.
        assert!(set_aside("mudskipper", &data, home.path(), "2026-12-12_12-01-00").unwrap().contains("no saves"));
    }

    #[test]
    fn the_set_aside_saves_are_not_pruned_with_the_backups() {
        // (The backups' pruning keeps the newest 10 of `save-backups\<engine>`:
        // the set-aside folder is not one of those roots.)
        let home = tempfile::tempdir().unwrap();
        assert!(!aside_root(home.path(), "mudskipper").starts_with(home.path().join("save-backups").join("mudskipper")));
    }

    #[test]
    fn an_import_takes_a_backup_a_title_or_a_saves_folder() {
        let home = tempfile::tempdir().unwrap();
        // A backup's folder: `<title>\saves` inside.
        let backup = home.path().join("save-backups/mudskipper/2026-12-10_10-00-00");
        save(&backup, "7952987A", "u/v1/0", b"old");
        assert_eq!(sources(&backup).unwrap(), vec![("7952987A".to_owned(), backup.join("7952987A/saves"))]);
        // A title's folder.
        assert_eq!(sources(&backup.join("7952987A")).unwrap(), vec![("7952987A".to_owned(), backup.join("7952987A/saves"))]);
        // A saves folder: its title is the folder it is in.
        assert_eq!(sources(&backup.join("7952987A/saves")).unwrap(), vec![("7952987A".to_owned(), backup.join("7952987A/saves"))]);
        // Anything else is said.
        assert!(sources(home.path()).unwrap_err().contains("no saves"));
        assert!(sources(&home.path().join("missing")).unwrap_err().contains("not a folder"));
    }

    #[test]
    fn an_import_moves_the_saves_there_out_then_copies() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("nvidia-data");
        save(&data, "7952987A", "u/v1/0", b"mine");
        let friend = home.path().join("friend");
        save(&friend, "7952987A", "u/v2/0", b"theirs");
        let done = import("cmac", &friend, &data, home.path(), "2026-12-12_12-00-00").unwrap();
        assert!(done.contains("imported 1 file(s) of 1 title(s)"), "{done}");
        assert_eq!(std::fs::read(data.join("7952987A/saves/u/v2/0")).unwrap(), b"theirs");
        assert!(!data.join("7952987A/saves/u/v1/0").exists(), "only the imported saves are played");
        let kept = home.path().join("save-backups/set-aside/cmac/2026-12-12_12-00-00/7952987A/saves/u/v1/0");
        assert_eq!(std::fs::read(kept).unwrap(), b"mine", "the old saves are kept");
        assert_eq!(std::fs::read(friend.join("7952987A/saves/u/v2/0")).unwrap(), b"theirs", "the source is left as it was");
    }

    #[test]
    fn the_saves_played_already_are_not_imported_onto_themselves() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        save(&data, "7952987A", "u/v1/0", b"mine");
        assert!(import("mudskipper", &data, &data, home.path(), "s").unwrap_err().contains("already the saves"));
        assert_eq!(std::fs::read(data.join("7952987A/saves/u/v1/0")).unwrap(), b"mine");
    }
}
