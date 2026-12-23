//! Saves kept under title 00000000, copied to the title's own folder
//! (2026-12-22).
//!
//! A run that did not find the game's manifest (named `.txt`, saved as
//! UTF-16: `cmac_hle::runtime::manifest`) had title id 0 and kept its saves
//! there. Once the manifest is found the title is another one and the
//! progress seems lost. From vodka v0.9.0 (skuza-oss/vodka,
//! GPL-3.0-or-later) 14ba971 and 76573e1, `apps/larp/src/run/legacy.rs`,
//! written anew here with the same rules:
//!
//! * Copies only. What is under 00000000 is read, never changed, moved or
//!   deleted, and a folder that has a save already is not written to.
//! * The saves of service configuration zero go under the title's own
//!   (`00000000-0000-0000-0000-0000<title id>`), where the title looks,
//!   also where the player copied the folder over by hand.
//! * Links and junctions are not followed.
//!
//! Our own: it is done once for each folder ([`mark`]), so saves the player
//! took away on purpose do not come back; and a copy that was cut short goes
//! on at the next start, as long as nothing was played in between.
//!
//! How nothing that is there can be lost (the review of 2026-12-22; before it
//! each file was written as `<name>.part` with a truncating create and put in
//! place with `fs::rename`, which on Windows REPLACES a file that is there):
//!
//! * The copy is made in a new folder of our own beside its place
//!   ([`stage`]), each file with `create_new`, and put in place with a rename
//!   that fails where something is there already ([`moved`]). No call in this
//!   file can replace, truncate or delete a file it did not make itself in the
//!   same call, the note aside (a test reads this source for it).
//! * A folder that is missing at its place comes whole or not at all: one
//!   rename. So the title never finds a save's version half copied, which it
//!   would take for a damaged save and refuse to save over
//!   (`cmac_hle` `xgamesave.rs` `current`).
//! * A copy keeps the time its original was written: the title tells the
//!   newest save by it (`xgamesave.rs` `report`, the manifest's time).
//! * A copy cut short leaves its folder (`...-from-00000000.part`) beside the
//!   saves; it is never used again and never removed, and the next start
//!   makes a new one.
//!
//! `CMAC_ZERO_SAVES=0` turns it off.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write as _};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

const ZERO: &str = "00000000";
const ZERO_CONFIG: &str = "00000000-0000-0000-0000-000000000000";
/// What the names of our own files and folders beside a copy have in them: the
/// note `<name>-from-00000000.txt` ([`mark`]) and the folder a copy is made in,
/// `<name>-from-00000000.part` ([`stage`]). No save has a dot in its name.
const OURS: &str = "-from-00000000.";
const PART: &str = "part";
/// Windows' answers while another program (an antivirus, the indexer) holds a
/// file just written, and how long each is waited for before the next try:
/// as `xgamesave.rs` waits (`TRANSIENT_FS_BACKOFFS_MS`).
const HELD: [i32; 3] = [5, 32, 33];
const HELD_WAITS_MS: [u64; 8] = [10, 20, 30, 40, 50, 50, 50, 50];
/// The files beside the saves that go with them where the title has none.
const BESIDE: [&str; 4] = ["settings.ini", "menu_style.ini", "achievements.txt", "playtime.txt"];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Missing,
    File,
    Folder,
    /// A link, a junction or anything else that is not simply there.
    Other,
}

fn kind(path: &Path) -> io::Result<Kind> {
    const REPARSE_POINT: u32 = 0x400;
    Ok(match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Kind::Missing,
        Err(e) => return Err(e),
        Ok(meta) if meta.file_attributes() & REPARSE_POINT != 0 => Kind::Other,
        Ok(meta) if meta.is_file() => Kind::File,
        Ok(meta) if meta.is_dir() => Kind::Folder,
        Ok(_) => Kind::Other,
    })
}

/// Whether `path` is one of our own beside a copy: its note or the folder it
/// is made in ([`OURS`]).
fn is_ours(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n.to_string_lossy().contains(OURS))
}

/// Whether there is a file anywhere in the folder `dir` (none where there is
/// no such folder), our own notes and folders aside.
fn has_files(dir: &Path) -> io::Result<bool> {
    if kind(dir)? != Kind::Folder {
        return Ok(false);
    }
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if is_ours(&path) {
            continue;
        }
        match kind(&path)? {
            Kind::File => return Ok(true),
            Kind::Folder if has_files(&path)? => return Ok(true),
            _ => {}
        }
    }
    Ok(false)
}

/// How many files there are in the folder `dir` and the folders in it.
fn files_in(dir: &Path) -> io::Result<usize> {
    let mut files = 0;
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        files += match kind(&path)? {
            Kind::File => 1,
            Kind::Folder => files_in(&path)?,
            _ => 0,
        };
    }
    Ok(files)
}

/// Whether every file in `to` is one of `from`'s and as long: nothing else was
/// written there.
fn only_copies(from: &Path, to: &Path) -> io::Result<bool> {
    for entry in fs::read_dir(to)? {
        let entry = entry?;
        let (path, name) = (entry.path(), entry.file_name());
        let same = match kind(&path)? {
            Kind::Folder => kind(&from.join(&name))? == Kind::Folder && only_copies(&from.join(&name), &path)?,
            Kind::File => kind(&from.join(&name))? == Kind::File && fs::metadata(from.join(&name))?.len() == fs::metadata(&path)?.len(),
            _ => false,
        };
        if !same {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `op`, tried again for about 300 ms while Windows says that another program
/// holds the file ([`HELD`]).
fn patiently<T>(mut op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut waits = HELD_WAITS_MS.into_iter();
    loop {
        match op() {
            Err(e) if e.raw_os_error().is_some_and(|code| HELD.contains(&code)) => match waits.next() {
                Some(ms) => std::thread::sleep(std::time::Duration::from_millis(ms)),
                None => return Err(e),
            },
            done => return done,
        }
    }
}

/// `path` as Windows takes it whatever its length: whole, with `\\?\` before it.
fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let whole: Vec<u16> = std::path::absolute(path)?.as_os_str().encode_wide().collect();
    let begins = |with: &str| whole.starts_with(&with.encode_utf16().collect::<Vec<u16>>());
    // (A share: `\\server\share\...` is `\\?\UNC\server\share\...`.)
    let (before, from) = if begins(r"\\?\") {
        ("", 0)
    } else if begins(r"\\") {
        (r"\\?\UNC", 1)
    } else {
        (r"\\?\", 0)
    };
    Ok(before.encode_utf16().chain(whole[from..].iter().copied()).chain([0]).collect())
}

/// The file or folder `from` put at `to` in one step, in the same folder or
/// the one beside it; false, and nothing done, where something is at `to`
/// already. Never over what is there: Windows' move WITHOUT its "replace
/// existing" (`std::fs::rename` asks for it, and takes a file's place).
fn moved(from: &Path, to: &Path) -> io::Result<bool> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    /// ERROR_FILE_EXISTS and ERROR_ALREADY_EXISTS.
    const THERE: [i32; 2] = [80, 183];
    let (from, to) = (wide(from)?, wide(to)?);
    patiently(|| {
        // SAFETY: two paths that end in 0 and outlive the call. The flags are
        // 0: no MOVEFILE_REPLACE_EXISTING, no copy to another drive.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } != 0 {
            return Ok(true);
        }
        match io::Error::last_os_error() {
            e if e.raw_os_error().is_some_and(|code| THERE.contains(&code)) => Ok(false),
            e => Err(e),
        }
    })
}

/// One file copied to `to`, a new file in a folder of our own ([`stage`]):
/// never over one that is there. It keeps the time `from` was written.
fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    let mut read = patiently(|| File::open(from))?;
    let mut out = File::create_new(to)?;
    io::copy(&mut read, &mut out)?;
    // (Where the time cannot be kept the copy is as good; the title then
    // takes it for written now.)
    if let Ok(written) = read.metadata().and_then(|meta| meta.modified()) {
        let _ = out.set_modified(written);
    }
    out.sync_all()
}

/// What the folder `from` has and the folder `to` has not, copied into `made`,
/// a new and empty folder of our own ([`stage`]); `to` is only looked at.
/// Links and junctions are left out. Stops at the first file that cannot be
/// copied.
fn copy_tree(from: &Path, made: &Path, to: &Path) -> io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (path, target, there) = (entry.path(), made.join(entry.file_name()), to.join(entry.file_name()));
        match (kind(&path)?, kind(&there)?) {
            (Kind::Folder, Kind::Missing | Kind::Folder) => {
                fs::create_dir(&target)?;
                copy_tree(&path, &target, &there)?;
            }
            (Kind::File, Kind::Missing) => copy_file(&path, &target)?,
            _ => {}
        }
    }
    Ok(())
}

/// What is in the folder `made` (a whole copy, [`copy_tree`]) put at `to`:
/// the folder itself where `to` is missing, else each thing in it that `to`
/// has not, a folder that is there gone into. What `to` has already stays as
/// it is, and ours stays in `made`. How many files came to `to`.
fn move_in(made: &Path, to: &Path) -> io::Result<usize> {
    if kind(to)? == Kind::Missing {
        let files = files_in(made)?;
        if moved(made, to)? {
            return Ok(files);
        }
    }
    // (There, or there since a moment ago: only what it has not goes in.)
    if kind(to)? != Kind::Folder {
        return Ok(0);
    }
    let mut came = 0;
    for entry in fs::read_dir(made)? {
        let entry = entry?;
        let (path, target) = (entry.path(), to.join(entry.file_name()));
        came += match (kind(&path)?, kind(&target)?) {
            (Kind::File, Kind::Missing) => usize::from(moved(&path, &target)?),
            (Kind::Folder, Kind::Missing | Kind::Folder) => move_in(&path, &target)?,
            _ => 0,
        };
    }
    // (Only where it is empty now: Windows removes no folder with something
    // in it.)
    let _ = fs::remove_dir(made);
    Ok(came)
}

/// The note that the copy to `to` was begun or done, beside `to`.
fn mark(to: &Path) -> PathBuf {
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    to.with_file_name(format!("{name}{OURS}txt"))
}

/// A new, empty folder of our own beside `to`, to make its copy in:
/// `<name>-from-00000000.part`, with a number where a copy cut short left one.
fn stage(to: &Path) -> io::Result<PathBuf> {
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    for n in 0..100 {
        let number = if n == 0 { String::new() } else { n.to_string() };
        let dir = to.with_file_name(format!("{name}{OURS}{PART}{number}"));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(ErrorKind::AlreadyExists, format!("too many copies begun and cut short beside {}", to.display())))
}

/// The note `mark` written, and on the disk before the copy goes on: a copy
/// without its note would never be gone on with. (Our own file: the one that
/// is written over.)
fn note(mark: &Path, text: &str) -> io::Result<()> {
    let mut file = File::create(mark)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// Whether a note's text says that its copy was begun and not finished. (One
/// cut short as it was written is empty: begun.)
fn says_begun(text: &str) -> bool {
    !text.starts_with("done")
}

/// Whether the copy to `to` was begun and not finished.
fn begun(to: &Path) -> bool {
    fs::read_to_string(mark(to)).is_ok_and(|text| says_begun(&text))
}

/// Whether a copy to a folder in `dir` was begun and not finished.
fn begun_in(dir: &Path) -> bool {
    let notes = fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path());
    notes.filter(|path| is_ours(path) && path.extension().is_some_and(|e| e == "txt")).any(|note| fs::read_to_string(note).is_ok_and(|text| says_begun(&text)))
}

/// The files of `from` copied to `to`, where `to` has none and it was not
/// done before; how many.
fn bring(from: &Path, to: &Path) -> anyhow::Result<usize> {
    let mark = mark(to);
    let begun = match fs::read_to_string(&mark) {
        Ok(text) if says_begun(&text) => true,
        Ok(_) => return Ok(0),
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    if !has_files(from)? || !matches!(kind(to)?, Kind::Missing | Kind::Folder) {
        return Ok(0);
    }
    if has_files(to)? && !(begun && only_copies(from, to)?) {
        if begun {
            tracing::warn!(to = %to.display(), "saves of title {ZERO}: the copy begun before was not finished, and the game has saved since: left as it is");
        }
        return Ok(0);
    }
    cmac_core::ensure_outside_repo(to)?;
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    note(&mark, "begun\n")?;
    let made = stage(to)?;
    copy_tree(from, &made, to)?;
    let copied = move_in(&made, to)?;
    note(&mark, &format!("done: copied from {}\n", from.display()))?;
    Ok(copied)
}

/// The file `from` copied to `to`, where nothing is there; whether it was.
fn bring_file(from: &Path, to: &Path) -> io::Result<bool> {
    let made = stage(to)?;
    let whole = made.join(to.file_name().unwrap_or_default());
    copy_file(from, &whole)?;
    let came = moved(&whole, to)?;
    let _ = fs::remove_dir(&made);
    Ok(came)
}

/// The folders in `dir`, by name.
fn folders(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    if kind(dir)? == Kind::Folder {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if kind(&path)? == Kind::Folder {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// [`recover`] for the title `id` under the data folder `data`: how many
/// files were copied.
fn recovered(data: &Path, id: u32) -> anyhow::Result<usize> {
    let (zero, own) = (data.join(ZERO), data.join(format!("{id:08X}")));
    let config = format!("00000000-0000-0000-0000-0000{id:08x}");
    let is_zero = |path: &Path| path.file_name().is_some_and(|n| n.eq_ignore_ascii_case(ZERO_CONFIG));
    if id == 0 || !matches!(kind(&own)?, Kind::Missing | Kind::Folder) {
        return Ok(0);
    }
    let mut copied = 0;
    // (Where the title has a save already, nothing is brought from 00000000:
    // it was played since. A copy begun before goes on.)
    let going_on = folders(&own.join("saves"))?.iter().any(|user| begun_in(user));
    let fresh = going_on || !has_files(&own.join("saves"))?;
    if fresh {
        for user in folders(&zero.join("saves"))? {
            for from in folders(&user)? {
                let name = if is_zero(&from) { config.clone().into() } else { from.file_name().unwrap_or_default().to_owned() };
                copied += bring(&from, &own.join("saves").join(user.file_name().unwrap_or_default()).join(name))?;
            }
        }
    }
    if copied > 0 || begun(&own.join("storage")) {
        copied += bring(&zero.join("storage"), &own.join("storage"))?;
        for name in BESIDE {
            let (from, to) = (zero.join(name), own.join(name));
            if kind(&from)? == Kind::File && kind(&to)? == Kind::Missing {
                copied += usize::from(bring_file(&from, &to)?);
            }
        }
    }
    // The folder of 00000000 copied over by hand: its saves are under
    // configuration zero in the title's own folder.
    for user in folders(&own.join("saves"))? {
        for from in folders(&user)?.iter().filter(|from| is_zero(from)) {
            copied += bring(from, &user.join(&config))?;
        }
    }
    Ok(copied)
}

/// The saves kept under title 00000000 copied to the title `id`'s own folder
/// under `data`, before the title starts. A failure is said and stops
/// nothing: the originals are where they were.
pub(super) fn recover(data: &Path, id: u32) {
    if !cmac_core::switch::on_unless_off("CMAC_ZERO_SAVES") {
        tracing::info!("saves of title {ZERO}: not looked for (CMAC_ZERO_SAVES=0)");
        return;
    }
    match recovered(data, id) {
        Ok(0) => {}
        Ok(files) => {
            println!("saves          {files} files copied from title {ZERO} to {id:08X}; the originals stay");
            tracing::warn!("saves of title {ZERO}: {files} files copied to {id:08X}, the originals stay (CMAC_ZERO_SAVES=0: never)");
        }
        Err(e) => {
            println!("saves          those of title {ZERO} could not all be copied to {id:08X} ({e:#}); the originals stay");
            tracing::warn!("saves of title {ZERO} could not all be copied to {id:08X}: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: u32 = 0x7952_987A;
    const USER: &str = "0009000000000001";
    const CONFIG: &str = "00000000-0000-0000-0000-00007952987a";

    /// A data folder of a test's own, gone with it.
    struct Data(PathBuf);

    impl Data {
        fn new(name: &str) -> Data {
            let dir = std::env::temp_dir().join(format!("cmac-zero-saves-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Data(dir)
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn read(&self, path: &str) -> Option<String> {
            fs::read_to_string(self.0.join(path)).ok()
        }

        /// Every file under `path` with its bytes and the time it was written.
        fn all(&self, path: &str) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
            fn list(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>, std::time::SystemTime)>) {
                for entry in fs::read_dir(dir).unwrap().map(Result::unwrap) {
                    if entry.path().is_dir() {
                        list(&entry.path(), out);
                    } else {
                        out.push((entry.path(), fs::read(entry.path()).unwrap(), entry.metadata().unwrap().modified().unwrap()));
                    }
                }
            }
            let mut out = Vec::new();
            list(&self.0.join(path), &mut out);
            out.sort();
            out
        }
    }

    impl Drop for Data {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn zero(slot: &str) -> String {
        format!("00000000/saves/{USER}/{ZERO_CONFIG}/{slot}")
    }
    fn own(slot: &str) -> String {
        format!("7952987A/saves/{USER}/{CONFIG}/{slot}")
    }

    #[test]
    fn saves_under_zero_are_copied_and_the_originals_are_untouched() {
        let d = Data::new("copied");
        d.write(&zero("SARC0001/v1/0"), "story");
        d.write(&zero("SARC0002/v3/1"), "auto");
        d.write("00000000/storage/profile", "stats");
        d.write("00000000/settings.ini", "language=de");
        // The title's folder as an earlier start leaves it: folders alone.
        fs::create_dir_all(d.0.join("7952987A/storage")).unwrap();
        fs::create_dir_all(d.0.join(own("")).parent().unwrap()).unwrap();
        // A save written long ago: the title tells the newest by the time.
        let long_ago = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        File::options().write(true).open(d.0.join(zero("SARC0001/v1/0"))).unwrap().set_modified(long_ago).unwrap();
        let before = d.all("00000000");
        assert_eq!(recovered(&d.0, ID).unwrap(), 4);
        assert_eq!(d.read(&own("SARC0001/v1/0")).as_deref(), Some("story"));
        assert_eq!(d.read(&own("SARC0002/v3/1")).as_deref(), Some("auto"));
        assert_eq!(d.read("7952987A/storage/profile").as_deref(), Some("stats"));
        assert_eq!(d.read("7952987A/settings.ini").as_deref(), Some("language=de"));
        assert!(!d.0.join(format!("7952987A/saves/{USER}/{ZERO_CONFIG}")).exists(), "under the title's own configuration");
        assert_eq!(d.all("00000000"), before, "the originals: every byte and time as before");
        // Each copy has its original's time.
        let times = |of: Vec<(PathBuf, Vec<u8>, std::time::SystemTime)>| of.into_iter().map(|(_, bytes, time)| (bytes, time)).collect::<Vec<_>>();
        assert_eq!(times(d.all(&own(""))), times(d.all(&zero(""))));
        assert_eq!(fs::metadata(d.0.join(own("SARC0001/v1/0"))).unwrap().modified().unwrap(), long_ago);
        // None of the folders the copies were made in is left.
        for made in [format!("saves/{USER}/{CONFIG}"), "storage".to_owned(), "settings.ini".to_owned()] {
            assert!(!d.0.join(format!("7952987A/{made}{OURS}{PART}")).exists(), "{made}");
        }
        // Once only: saves taken away on purpose do not come back.
        fs::remove_dir_all(d.0.join(own(""))).unwrap();
        assert!(!has_files(&d.0.join("7952987A/saves")).unwrap(), "the note is no save");
        assert_eq!(recovered(&d.0, ID).unwrap(), 0);
        assert_eq!(d.all("00000000"), before);
    }

    #[test]
    fn a_title_with_a_save_of_its_own_is_left_alone() {
        let d = Data::new("own");
        d.write(&zero("SARC0001/v1/0"), "old");
        d.write(&own("SARC0009/v1/0"), "played since");
        d.write("00000000/settings.ini", "language=de");
        let (before, zero_before) = (d.all("7952987A"), d.all("00000000"));
        assert_eq!(recovered(&d.0, ID).unwrap(), 0);
        assert_eq!((d.all("7952987A"), d.all("00000000")), (before, zero_before));
        // A title without an id of its own, and nothing to bring.
        assert_eq!(recovered(&d.0, 0).unwrap(), 0);
        assert_eq!(recovered(&d.0.join("none"), ID).unwrap(), 0);
        assert!(!d.0.join("none").exists());
    }

    /// vodka 76573e1: the folder copied by hand into the title's.
    #[test]
    fn saves_copied_over_by_hand_reach_the_titles_configuration() {
        let d = Data::new("hand");
        let hand = |slot: &str| format!("7952987A/saves/{USER}/{ZERO_CONFIG}/{slot}");
        d.write(&hand("SARC0002/v1/0"), "by hand");
        assert_eq!(recovered(&d.0, ID).unwrap(), 1);
        assert_eq!(d.read(&own("SARC0002/v1/0")).as_deref(), Some("by hand"));
        assert_eq!(d.read(&hand("SARC0002/v1/0")).as_deref(), Some("by hand"));
        // Never over what is there by then.
        d.write(&hand("SARC0003/v1/0"), "extra");
        assert_eq!(recovered(&d.0, ID).unwrap(), 0);
        assert_eq!(d.read(&own("SARC0003/v1/0")), None);
    }

    #[test]
    fn a_copy_cut_short_goes_on_unless_the_game_saved_since() {
        for played in [false, true] {
            let d = Data::new(if played { "played" } else { "cut" });
            d.write(&zero("SARC0001/v1/0"), "story");
            d.write(&zero("SARC0002/v1/0"), "auto");
            // As a stop in the middle leaves it: one save in its place, the
            // other half made in the folder beside, the note.
            d.write(&own("SARC0001/v1/0"), "story");
            let part = format!("7952987A/saves/{USER}/{CONFIG}{OURS}{PART}");
            d.write(&format!("{part}/SARC0002/v1/0"), "au");
            d.write(&format!("7952987A/saves/{USER}/{CONFIG}{OURS}txt"), "begun\n");
            if played {
                d.write(&own("SARC0001/v2/0"), "a newer one");
            }
            let (before, left, had) = (d.all("00000000"), d.all(&part), d.all(&own("")));
            assert_eq!(recovered(&d.0, ID).unwrap(), usize::from(!played));
            assert_eq!(d.read(&own("SARC0002/v1/0")).as_deref(), (!played).then_some("auto"));
            assert_eq!(d.all(&own(""))[..had.len()], had[..], "what was there: every byte and time as before");
            assert_eq!(d.all("00000000"), before);
            assert_eq!(d.all(&part), left, "what the copy cut short left is not used and not removed");
            // The folder this copy was made in is gone again, empty.
            assert!(!d.0.join(format!("{part}1")).exists());
            assert_eq!(recovered(&d.0, ID).unwrap(), 0);
        }
    }

    /// The top finding of the review of 2026-12-22: `fs::rename` put a copy in
    /// place and would have taken the place of a file that was there.
    #[test]
    fn nothing_that_is_there_is_ever_replaced() {
        let d = Data::new("replace");
        d.write("made/save", "an old copy");
        d.write("there/save", "the newer one");
        fs::create_dir(d.0.join("empty")).unwrap();
        let (made, there) = (d.0.join("made/save"), d.0.join("there/save"));
        let before = d.all("there");
        assert!(!moved(&made, &there).unwrap(), "a file is not put over a file");
        assert!(!moved(&d.0.join("made"), &d.0.join("there")).unwrap(), "nor a folder over a folder");
        assert!(!moved(&d.0.join("made"), &d.0.join("empty")).unwrap(), "nor over an empty one");
        assert!(!moved(&made, &d.0.join("empty")).unwrap(), "nor a file over a folder");
        assert!(!moved(&d.0.join("made"), &there).unwrap(), "nor a folder over a file");
        assert_eq!(copy_file(&made, &there).unwrap_err().kind(), ErrorKind::AlreadyExists, "nor is a copy written into one");
        assert_eq!(d.all("there"), before, "every byte and time as before");
        assert_eq!(d.read("made/save").as_deref(), Some("an old copy"), "and ours stays where it was");
        assert!(d.0.join("empty").is_dir());
        // Where nothing is, it goes; also with a path longer than Windows' 260.
        let long = format!("there/{0}/{0}", "n".repeat(180));
        fs::create_dir_all(d.0.join(&long)).unwrap();
        assert!(moved(&made, &d.0.join(&long).join("save")).unwrap());
        assert_eq!(d.read(&format!("{long}/save")).as_deref(), Some("an old copy"));
        assert!(moved(&d.0.join("made"), &d.0.join(&long).join("folder")).unwrap());
        assert!(d.0.join(&long).join("folder").is_dir() && !d.0.join("made").exists());
    }

    /// A save of the same name that is newer (the title wrote it between a
    /// copy cut short and this start) stays, and so does everything in it.
    #[test]
    fn a_newer_save_of_the_same_name_stays() {
        let d = Data::new("newer");
        d.write(&zero("SARC0001/v1/0"), "old!!");
        d.write(&zero("SARC0001/v1/1"), "more");
        d.write(&zero("SARC0001/v1/manifest"), "names");
        d.write(&zero("SARC0002/v1/0"), "auto");
        // As long as the old one, so that it passes for a copy of it.
        d.write(&own("SARC0001/v1/0"), "newer");
        d.write(&own("SARC0001/v1/manifest"), "names");
        d.write(&format!("7952987A/saves/{USER}/{CONFIG}{OURS}txt"), "begun\n");
        let (before, had) = (d.all("00000000"), d.all(&own("SARC0001/v1")));
        assert_eq!(recovered(&d.0, ID).unwrap(), 2, "what it had not: the other save, and the one blob");
        assert_eq!(d.read(&own("SARC0001/v1/0")).as_deref(), Some("newer"));
        let now = d.all(&own("SARC0001/v1"));
        assert!(had.iter().all(|file| now.contains(file)), "every byte and time as before");
        assert_eq!(d.read(&own("SARC0002/v1/0")).as_deref(), Some("auto"));
        assert_eq!(d.all("00000000"), before);
    }

    /// A copy that cannot be finished (here: another program holds a file;
    /// the same for a full disk) puts nothing in the saves' place: the title
    /// finds no save's version half copied. The next start makes it whole.
    #[test]
    fn a_copy_that_fails_half_way_leaves_no_half_save() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let d = Data::new("held");
        d.write(&zero("SARC0001/v1/0"), "story");
        d.write(&zero("SARC0001/v1/manifest"), "names");
        d.write(&zero("SARC0002/v1/0"), "auto");
        d.write(&zero("SARC0002/v1/manifest"), "names");
        let before = d.all("00000000");
        let held = File::options().read(true).share_mode(0).open(d.0.join(zero("SARC0002/v1/manifest"))).unwrap();
        assert!(recovered(&d.0, ID).is_err());
        assert!(!d.0.join(own("")).exists(), "nothing is in the saves' place");
        assert!(!has_files(&d.0.join("7952987A")).unwrap());
        assert_eq!(d.read(&format!("7952987A/saves/{USER}/{CONFIG}{OURS}txt")).as_deref(), Some("begun\n"));
        drop(held);
        assert_eq!(recovered(&d.0, ID).unwrap(), 4);
        assert_eq!(d.all(&own("")).len(), 4);
        assert_eq!(d.read(&own("SARC0002/v1/manifest")).as_deref(), Some("names"));
        assert_eq!(d.all("00000000"), before);
    }

    /// A note cut short as it was written (empty) is a copy begun, not one
    /// done: the saves still come.
    #[test]
    fn an_empty_note_is_a_copy_begun() {
        let d = Data::new("note");
        d.write(&zero("SARC0001/v1/0"), "story");
        d.write(&format!("7952987A/saves/{USER}/{CONFIG}{OURS}txt"), "");
        assert_eq!(recovered(&d.0, ID).unwrap(), 1);
        assert_eq!(d.read(&own("SARC0001/v1/0")).as_deref(), Some("story"));
        assert!(d.read(&format!("7952987A/saves/{USER}/{CONFIG}{OURS}txt")).is_some_and(|text| text.starts_with("done")));
    }

    /// This file's own code, its comments and tests aside: no call that can
    /// replace, truncate or delete what it did not make. The one `File::create`
    /// writes the note; the one `remove_dir` takes only an empty folder.
    #[test]
    fn this_file_has_no_call_that_replaces_truncates_or_deletes() {
        let source = include_str!("zero_saves.rs");
        let code: String = source.split("#[cfg(test)]").next().unwrap().lines().filter(|line| !line.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
        for never in ["fs::rename", "fs::copy", "fs::write", "remove_file", "remove_dir_all", "OpenOptions", "File::options", "set_len", "hard_link"] {
            assert!(!code.contains(never), "{never}");
        }
        assert_eq!(code.matches("File::create(").count(), 1, "the note alone");
        assert!(code.contains("fn note(mark: &Path, text: &str) -> io::Result<()> {\n    let mut file = File::create(mark)?;"));
        assert_eq!(code.matches("MoveFileExW(").count(), 2, "declared once, called once");
        assert!(code.contains("MoveFileExW(from.as_ptr(), to.as_ptr(), 0)"), "without MOVEFILE_REPLACE_EXISTING");
    }

    #[test]
    fn a_junction_is_not_followed() {
        let d = Data::new("junction");
        d.write("elsewhere/SARC0001/v1/0", "another's");
        fs::create_dir_all(d.0.join(format!("00000000/saves/{USER}"))).unwrap();
        let link = d.0.join(format!("00000000/saves/{USER}/{ZERO_CONFIG}"));
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(d.0.join("elsewhere")).output();
        if !made.is_ok_and(|o| o.status.success()) {
            return; // (No junctions on this drive.)
        }
        assert_eq!(recovered(&d.0, ID).unwrap(), 0);
        // The link itself first, so that nothing goes through it.
        fs::remove_dir(&link).unwrap();
        assert_eq!(d.read("elsewhere/SARC0001/v1/0").as_deref(), Some("another's"));
    }
}
