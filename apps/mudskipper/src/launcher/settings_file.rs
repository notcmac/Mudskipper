//! The launcher's own settings files (`launcher.txt`, `overlay.txt`), read and
//! written so that a damaged or a held one is never lost (2026-12-22).
//!
//! The behaviour is another port's, written anew here for this launcher's `key=value`
//! files. Until then ([`super::read`]) a file with one wrong letter, or one another
//! program held open for a moment, was read as no file at all: every choice was the
//! default's again, and the next click wrote that over the player's file.
//!
//! * A file held open is asked for again for half a second. One that stays
//!   shut is not written over as it is: once it opens, it is kept as `.bak`
//!   first.
//! * A damaged file is kept as `.bak`, byte for byte, and its lines that can
//!   still be read are used.
//! * A file is written beside itself first and then put in its own place
//!   whole, so a PC that goes off in the middle leaves the old one.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// How often a held file is asked for, and how long between.
const TRIES: u32 = 20;
const PAUSE: Duration = Duration::from_millis(25);
/// How many kept copies of one file there may be: `.bak`, `.bak.1`, ...
const COPIES: usize = 10;

/// The files that could not be opened and were not written since: what they
/// hold is not what the launcher shows.
static SHUT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// What a file gave.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Found {
    pub(super) text: String,
    /// What the player should know of it, in plain words.
    pub(super) said: Option<String>,
}

/// `path` read; nothing where there is no such file.
pub(super) fn read(path: &Path) -> Found {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let bytes = match patiently(|| std::fs::read(path)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Found { text: String::new(), said: None },
        Err(e) => {
            let mut shut = SHUT.lock().unwrap_or_else(|e| e.into_inner());
            if !shut.iter().any(|p| p == path) {
                shut.push(path.to_owned());
            }
            return Found { text: String::new(), said: Some(format!("{name} could not be opened, so its settings are the defaults for now: {e}")) };
        }
    };
    match decode(&bytes) {
        (text, true) => Found { text, said: None },
        (text, false) => {
            let kept = match keep_copy(path, &bytes) {
                Ok(copy) => format!("the file as it was is kept as {}", copy.file_name().unwrap_or_default().to_string_lossy()),
                Err(e) => format!("no copy of it could be kept: {e}"),
            };
            Found { said: Some(format!("{name} was damaged: what could still be read of it is used, the rest are the defaults ({kept}).")), text }
        }
    }
}

/// `path`'s text to change some of its lines and [`write`] it again: nothing where there is no
/// such file, and an error where it cannot be opened, for it must not be written over then. A
/// damaged one is kept as `.bak` first.
pub(super) fn to_change(path: &Path) -> std::io::Result<String> {
    let bytes = match patiently(|| std::fs::read(path)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e),
    };
    let (text, whole) = decode(&bytes);
    if !whole {
        keep_copy(path, &bytes)?;
    }
    Ok(text)
}

/// Writes `text` as `path`: whole or not at all. Nothing is written where the
/// file holds just that.
pub(super) fn write(path: &Path, text: &str) -> std::io::Result<()> {
    write_by(path, text, |file| {
        std::io::Write::write_all(file, text.as_bytes())?;
        file.sync_all()
    })
}

/// [`write`] for one of many changes of a file in a row: Windows brings it to the disk when it
/// likes, and [`settle`] after the last one at once. (Waiting for the disk at every row of a
/// preset would hold a start up.)
pub(super) fn write_of_many(path: &Path, text: &str) -> std::io::Result<()> {
    write_by(path, text, |file| std::io::Write::write_all(file, text.as_bytes()))
}

/// Waits until what `path` holds is on the disk.
pub(super) fn settle(path: &Path) -> std::io::Result<()> {
    std::fs::File::options().write(true).open(path)?.sync_all()
}

/// [`write`], the new file filled by `fill`.
fn write_by(path: &Path, text: &str, fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>) -> std::io::Result<()> {
    let old = match patiently(|| std::fs::read(path)) {
        Ok(old) => Some(old),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        // (Still shut: what it holds is not known, so it stays.)
        Err(e) => return Err(e),
    };
    let was_shut = SHUT.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|p| p == path);
    if let Some(old) = old {
        if old == text.as_bytes() {
            opened(path);
            return Ok(());
        }
        // (The player's own lock on it: waiting does not open it.)
        if std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) {
            return Err(std::io::Error::from(ErrorKind::PermissionDenied));
        }
        if was_shut {
            keep_copy(path, &old)?;
        }
    }
    let mut staged = path.as_os_str().to_owned();
    staged.push(".new");
    let staged = PathBuf::from(staged);
    let whole = match std::fs::File::create(&staged) {
        Ok(mut file) => {
            let filled = fill(&mut file);
            drop(file);
            if let Err(e) = filled {
                // (A full disk, 2026-12-30: the old file would be cut to nothing by the way below.)
                let _ = std::fs::remove_file(&staged);
                return Err(e);
            }
            patiently(|| std::fs::rename(&staged, path))
        }
        Err(e) => Err(e),
    };
    if let Err(e) = whole {
        let _ = std::fs::remove_file(&staged);
        // A folder that lets no file be made or put in another's place:
        // written into the file itself, as before. (For nothing else, 2026-12-31: that cuts the
        // old file to nothing first, and on a full disk it stays so.)
        if e.kind() != ErrorKind::PermissionDenied && !e.raw_os_error().is_some_and(|code| HELD.contains(&code)) {
            return Err(e);
        }
        std::fs::write(path, text)?;
    }
    opened(path);
    Ok(())
}

fn opened(path: &Path) {
    SHUT.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| p != path);
}

/// Windows' "in use by another program", "a part of it is locked" and
/// "access denied" (what a rename over a file held open gives).
const HELD: [i32; 3] = [32, 33, 5];

/// `what` done again for half a second while another program holds the file.
pub(super) fn patiently<T>(what: impl Fn() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut tries = 1;
    loop {
        match what() {
            Err(e) if tries < TRIES && e.raw_os_error().is_some_and(|code| HELD.contains(&code)) => {
                tries += 1;
                std::thread::sleep(PAUSE);
            }
            done => return done,
        }
    }
}

/// The text `bytes` are, and whether all of it could be read. Of a damaged
/// one, the lines that are whole.
fn decode(bytes: &[u8]) -> (String, bool) {
    let wide = |of: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|pair| of([pair[0], pair[1]])).collect();
        String::from_utf16_lossy(&units)
    };
    let text = if bytes.starts_with(&[0xFF, 0xFE]) {
        // (Saved by hand from an editor as "Unicode".)
        wide(u16::from_le_bytes)
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        wide(u16::from_be_bytes)
    } else {
        String::from_utf8_lossy(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)).into_owned()
    };
    let broken = |line: &str| line.contains(['\0', char::REPLACEMENT_CHARACTER]);
    if !broken(&text) {
        return (text, true);
    }
    (text.lines().filter(|line| !broken(line)).map(|line| format!("{line}\n")).collect(), false)
}

/// `bytes`, what `path` holds, kept beside it as `.bak`, `.bak.1`, ...: the
/// first that is free. Not twice: a copy that holds the same is it.
fn keep_copy(path: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    for n in 0..COPIES {
        let mut copy = path.as_os_str().to_owned();
        copy.push(if n == 0 { ".bak".to_owned() } else { format!(".bak.{n}") });
        let copy = PathBuf::from(copy);
        match std::fs::File::options().write(true).create_new(true).open(&copy) {
            Ok(mut file) => {
                let written = std::io::Write::write_all(&mut file, bytes).and_then(|()| file.sync_all());
                drop(file);
                if let Err(e) = written {
                    // (Our own unfinished copy, made just now.)
                    let _ = std::fs::remove_file(&copy);
                    return Err(e);
                }
                return Ok(copy);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                if std::fs::read(&copy).is_ok_and(|kept| kept == bytes) {
                    return Ok(copy);
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(ErrorKind::AlreadyExists, "there are too many kept copies already"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_whole_file_is_read_and_written_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher.txt");
        assert_eq!(read(&path), Found { text: String::new(), said: None }, "no file is no fault");
        write(&path, "exe=C:\\a\nlog=1\n").unwrap();
        assert_eq!(read(&path), Found { text: "exe=C:\\a\nlog=1\n".into(), said: None });
        write(&path, "log=0\n").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"log=0\n");
        assert_eq!(files(dir.path()), ["launcher.txt"], "nothing is left beside it");
        // Saved by hand from an editor, with a mark or as "Unicode".
        std::fs::write(&path, b"\xEF\xBB\xBFlog=1\r\n").unwrap();
        assert_eq!(read(&path).text, "log=1\r\n");
        let wide: Vec<u8> = "\u{feff}exe=C:\\\u{e9}\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        std::fs::write(&path, wide).unwrap();
        assert_eq!(read(&path), Found { text: "exe=C:\\\u{e9}\n".into(), said: None });
    }

    #[test]
    fn a_damaged_file_is_kept_and_its_whole_lines_used() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher.txt");
        let bad = b"log=1\nexe=C:\\\xE9\ndlss=0\n\0\0\0\0";
        std::fs::write(&path, bad).unwrap();
        let found = read(&path);
        assert_eq!(found.text, "log=1\ndlss=0\n");
        assert!(found.said.unwrap().contains("launcher.txt.bak"));
        // Read again before anything is written: one copy is enough.
        read(&path);
        assert_eq!(files(dir.path()), ["launcher.txt", "launcher.txt.bak"]);
        write(&path, "log=1\n").unwrap();
        assert_eq!(std::fs::read(dir.path().join("launcher.txt.bak")).unwrap(), bad, "byte for byte");
        // Damaged otherwise later: the first copy stays as it is.
        std::fs::write(&path, b"\0\0").unwrap();
        assert_eq!(read(&path).text, "");
        assert_eq!(files(dir.path()), ["launcher.txt", "launcher.txt.bak", "launcher.txt.bak.1"]);
        assert_eq!(std::fs::read(dir.path().join("launcher.txt.bak")).unwrap(), bad);
    }

    #[test]
    fn a_file_held_open_is_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("overlay.txt");
        std::fs::write(&path, "fsr_profile=quality\n").unwrap();
        // Held by another program that lets nobody read.
        let held = std::fs::File::options().read(true).share_mode(0).open(&path).unwrap();
        let found = read(&path);
        assert_eq!(found.text, "");
        assert!(found.said.unwrap().contains("could not be opened"));
        assert!(write(&path, "fsr_profile=native\n").is_err(), "not written over");
        drop(held);
        assert_eq!(std::fs::read(&path).unwrap(), b"fsr_profile=quality\n");
        // It opens now, but the launcher shows the defaults: a copy first.
        write(&path, "fsr_profile=native\n").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"fsr_profile=native\n");
        assert_eq!(std::fs::read(dir.path().join("overlay.txt.bak")).unwrap(), b"fsr_profile=quality\n");
        write(&path, "fsr_profile=quality\n").unwrap();
        assert_eq!(files(dir.path()), ["overlay.txt", "overlay.txt.bak"], "only the once");
    }

    #[test]
    fn a_full_disk_leaves_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mudprofile");
        std::fs::write(&path, "old\n").unwrap();
        let full = write_by(&path, "new\n", |_| Err(std::io::Error::from(ErrorKind::StorageFull)));
        assert_eq!(full.unwrap_err().kind(), ErrorKind::StorageFull);
        assert_eq!(std::fs::read(&path).unwrap(), b"old\n");
        assert_eq!(files(dir.path()), ["a.mudprofile"]);
        // The new file cannot even be made (here: its name is too long): the old one is left alone
        // too. Where the folder lets no other file be put there it is written into as it is.
        let long = dir.path().join("b".repeat(253));
        std::fs::write(&long, "old\n").unwrap();
        assert!(write(&long, "new\n").is_err());
        assert_eq!(std::fs::read(&long).unwrap(), b"old\n");
        std::fs::create_dir(dir.path().join("a.mudprofile.new")).unwrap();
        write(&path, "new\n").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new\n");
    }

    #[test]
    fn a_file_to_change_is_whole_or_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.ini");
        assert_eq!(to_change(&path).unwrap(), "", "no file yet");
        std::fs::write(&path, b"a = 1\nb = \xFF\n").unwrap();
        assert_eq!(to_change(&path).unwrap(), "a = 1\n");
        assert_eq!(files(dir.path()), ["settings.ini", "settings.ini.bak"]);
        let held = std::fs::File::options().read(true).share_mode(0).open(&path).unwrap();
        assert!(to_change(&path).is_err());
        drop(held);
    }

    #[test]
    fn a_file_held_for_a_moment_is_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher.txt");
        std::fs::write(&path, "log=1\n").unwrap();
        let held = std::fs::File::options().read(true).share_mode(0).open(&path).unwrap();
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(held);
        });
        assert_eq!(read(&path), Found { text: "log=1\n".into(), said: None });
        letting_go.join().unwrap();
    }
}
