//! The player's saves while CMAC Windows plays: CMAC's folder is where they live, whichever engine plays. Before a start they are copied to this
//! engine's data and a mark is set; afterwards they come back and the mark goes. A mark that is still there at a later start (the PC went off, the
//! launcher was closed) says that the newest saves are here, and they are brought back before anything else plays.
//!
//! A folder is only ever replaced by a whole one: the copy is made beside it, then the two change places.

use std::path::{Path, PathBuf};

use super::{PROGRAM, TITLE};
use crate::launcher::cmac::copy_tree;

/// The folders of a title that are the player's.
const PARTS: [&str; 2] = ["saves", "storage"];
/// In the engine's folder while the saves are with it.
const MARK: &str = "has-the-saves.txt";

/// Whether the engine's game is running: Windows lets nobody write a program that is.
pub(super) fn plays(own: &Path) -> bool {
    const SHARING_VIOLATION: i32 = 32;
    std::fs::OpenOptions::new().write(true).open(own.join("program").join(PROGRAM)).is_err_and(|e| e.raw_os_error() == Some(SHARING_VIOLATION))
}

/// Copies CMAC's saves (`theirs`: its data folder) to this engine. What was done, for the log.
pub(super) fn lend(theirs: &Path, own: &Path) -> Result<String, String> {
    if own.join(MARK).is_file() {
        return Err("those of an earlier start are still there".to_owned());
    }
    let (from, to) = (theirs.join(TITLE), own.join("data").join(TITLE));
    let mut files = 0;
    for part in PARTS {
        recover(&from.join(part));
        files += replace(&from.join(part), &to.join(part)).map_err(|e| format!("{part}: {e}"))?;
    }
    std::fs::write(own.join(MARK), "The newest saves are in this folder's data until they are copied back to CMAC's.\r\n").map_err(|e| e.to_string())?;
    Ok(format!("CMAC's, {files} files: they go back to it when the game ends"))
}

/// Brings the saves back to CMAC, if they are here. What was done.
pub(super) fn bring_back(own: &Path, theirs: &Path) -> Result<Option<String>, String> {
    let mark = own.join(MARK);
    if !mark.is_file() {
        return Ok(None);
    }
    if plays(own) {
        return Err("the game is still running".to_owned());
    }
    let (from, to) = (own.join("data").join(TITLE), theirs.join(TITLE));
    let mut files = 0;
    for part in PARTS {
        recover(&to.join(part));
        // (Nothing here where CMAC has something: nothing was saved, and never may an empty folder take the place of saves.)
        if count(&from.join(part)) == 0 && count(&to.join(part)) > 0 {
            continue;
        }
        files += replace(&from.join(part), &to.join(part)).map_err(|e| format!("{part}: {e}"))?;
    }
    std::fs::remove_file(&mark).map_err(|e| e.to_string())?;
    Ok(Some(format!("back with CMAC, {files} files")))
}

/// `to` becomes a copy of `from`; how many files. (Nothing at `from`: an empty folder.)
fn replace(from: &Path, to: &Path) -> std::io::Result<usize> {
    let (new, old) = (beside(to, "new"), beside(to, "old"));
    for left in [&new, &old] {
        if left.exists() {
            std::fs::remove_dir_all(left)?;
        }
    }
    let files = if from.is_dir() {
        copy_tree(from, &new)?
    } else {
        std::fs::create_dir_all(&new)?;
        0
    };
    if to.exists() {
        std::fs::rename(to, &old)?;
    }
    if let Err(e) = std::fs::rename(&new, to) {
        // (What was there goes back to its place.)
        let _ = std::fs::rename(&old, to);
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(files)
}

/// A folder that lost its name between the two steps of [`replace`] gets it back.
fn recover(folder: &Path) {
    let old = beside(folder, "old");
    if !folder.exists() && old.is_dir() {
        let _ = std::fs::rename(old, folder);
    }
}

fn beside(folder: &Path, what: &str) -> PathBuf {
    let mut name = folder.as_os_str().to_owned();
    name.push(".");
    name.push(what);
    PathBuf::from(name)
}

fn count(folder: &Path) -> usize {
    walkdir::WalkDir::new(folder).into_iter().flatten().filter(|e| e.file_type().is_file()).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(folder: &Path, name: &str, text: &str) {
        let to = name.split('/').fold(folder.to_path_buf(), |p, s| p.join(s));
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }

    fn read(folder: &Path, name: &str) -> Option<String> {
        std::fs::read_to_string(name.split('/').fold(folder.to_path_buf(), |p, s| p.join(s))).ok()
    }

    #[test]
    fn they_go_there_and_come_back_with_what_was_played() {
        let home = tempfile::tempdir().unwrap();
        let (theirs, own) = (home.path().join("cmac"), home.path().join("cmac-windows"));
        put(&theirs, "7952987A/saves/u/slot/0", "before");
        put(&theirs, "7952987A/settings.ini", "hdr = on");
        assert!(lend(&theirs, &own).unwrap().contains("1 files"));
        assert_eq!(read(&own, "data/7952987A/saves/u/slot/0").as_deref(), Some("before"));
        assert_eq!(read(&own, "data/7952987A/settings.ini"), None, "only the saves are the player's here");
        // (A second start while they are there would lose what was played.)
        assert!(lend(&theirs, &own).is_err());
        put(&own, "data/7952987A/saves/u/slot/0", "after");
        put(&own, "data/7952987A/saves/u/slot2/0", "new");
        assert!(bring_back(&own, &theirs).unwrap().unwrap().contains("2 files"));
        assert_eq!(read(&theirs, "7952987A/saves/u/slot/0").as_deref(), Some("after"));
        assert_eq!(read(&theirs, "7952987A/saves/u/slot2/0").as_deref(), Some("new"));
        assert_eq!(read(&theirs, "7952987A/settings.ini").as_deref(), Some("hdr = on"));
        assert_eq!(bring_back(&own, &theirs), Ok(None), "once");
        assert!(!theirs.join(TITLE).join("saves.old").exists() && !theirs.join(TITLE).join("saves.new").exists());
    }

    #[test]
    fn an_empty_folder_never_takes_the_place_of_saves() {
        let home = tempfile::tempdir().unwrap();
        let (theirs, own) = (home.path().join("cmac"), home.path().join("cmac-windows"));
        put(&theirs, "7952987A/saves/u/slot/0", "mine");
        lend(&theirs, &own).unwrap();
        std::fs::remove_dir_all(own.join("data").join(TITLE).join("saves")).unwrap();
        bring_back(&own, &theirs).unwrap();
        assert_eq!(read(&theirs, "7952987A/saves/u/slot/0").as_deref(), Some("mine"));
    }

    #[test]
    fn a_change_of_places_that_was_cut_short_loses_nothing() {
        let home = tempfile::tempdir().unwrap();
        let (theirs, own) = (home.path().join("cmac"), home.path().join("cmac-windows"));
        put(&theirs, "7952987A/saves.old/u/slot/0", "mine");
        lend(&theirs, &own).unwrap();
        assert_eq!(read(&theirs, "7952987A/saves/u/slot/0").as_deref(), Some("mine"));
        assert_eq!(read(&own, "data/7952987A/saves/u/slot/0").as_deref(), Some("mine"));
    }

    #[test]
    fn a_first_game_has_none_to_lend() {
        let home = tempfile::tempdir().unwrap();
        let (theirs, own) = (home.path().join("cmac"), home.path().join("cmac-windows"));
        lend(&theirs, &own).unwrap();
        put(&own, "data/7952987A/saves/u/slot/0", "first");
        bring_back(&own, &theirs).unwrap();
        assert_eq!(read(&theirs, "7952987A/saves/u/slot/0").as_deref(), Some("first"));
    }
}
