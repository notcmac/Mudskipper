//! Mods installed from a ZIP file (2026-12-24), and since 2026-12-25 from a
//! folder or a single file in the same way: what is in it is shown first
//! ([`plan`]), then its files are put into a mods folder ([`install`]), and the
//! mod is switched ([`set`]) or taken out ([`remove`]) as a whole later.
//! `MUD_MOD_INSTALLER=0` turns it off (`library::installer_on`).
//!
//! Its rules:
//!
//! - Nothing that is in the folder already is written over: a file of the same
//!   name, on or parked, refuses the whole ZIP.
//! - All of it or nothing: what was written is taken back where a file fails.
//! - Removed is moved: the files go to `removed-mods` in the launcher's folder.
//!
//! Which files are a mod's is kept in a record, `zip-mods\<name>.txt` in the
//! launcher's folder: a line that says what it is, then a path in each line.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use mudskipper_core::i18n::{format as tf, text as t};

use super::super::super::settings_file;
use super::{PARKED, RUNTIMES, VISE_CORE, fresh, is64, mod_name, move_all, tidy, under};

/// The Marketplace's installs (2026-12-28).
pub(in crate::launcher) mod shop;

const RECORDS: &str = "zip-mods";
const REMOVED: &str = "removed-mods";

/// What a ZIP installs, shown before anything is written.
#[derive(Debug, Default)]
pub(super) struct Plan {
    pub(super) name: String,
    /// The files that load with the game.
    pub(super) loads: Vec<String>,
    /// Every file with its path under the mods folder (`/` between its parts),
    /// those that load last.
    pub(super) files: Vec<(String, Vec<u8>)>,
    /// The files that stay in the ZIP.
    pub(super) left_out: Vec<String>,
}

/// A mod installed from a ZIP, as it is on disk now.
#[derive(Clone, Debug, Default)]
pub(super) struct Zipped {
    pub(super) name: String,
    pub(super) record: PathBuf,
    pub(super) files: Vec<String>,
    /// Any of its files loads.
    pub(super) on: bool,
}

fn file_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The folder of `path` with its `/`, or nothing.
fn folder_of(path: &str) -> &str {
    &path[..path.rfind('/').map_or(0, |at| at + 1)]
}

fn depth_of(path: &str) -> usize {
    path.matches('/').count()
}

/// Whether the engine loads `path`: a DLL or ASI at the top of the folder.
fn loads(path: &str) -> bool {
    !path.contains('/') && mod_name(path).is_some_and(|(_, on)| on)
}

fn runtime(file: &str) -> bool {
    RUNTIMES.contains(&file.to_ascii_lowercase().as_str())
}

/// Programs and scripts of Windows': no part of a mod the engine loads.
fn program(path: &str) -> bool {
    let ext = path.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).unwrap_or_default();
    ["exe", "com", "scr", "bat", "cmd", "ps1", "vbs", "msi", "lnk"].contains(&ext.as_str())
}

/// A text for the reader (a readme, a licence, a list of changes). It stays in
/// the ZIP: the next mod has one of the same name.
fn reading(file: &str) -> bool {
    let lower = file.to_ascii_lowercase();
    let (stem, ext) = lower.rsplit_once('.').unwrap_or((lower.as_str(), ""));
    ["", "txt", "md", "rtf", "pdf", "html", "url"].contains(&ext)
        && ["readme", "read me", "license", "licence", "changelog", "changes", "credits", "install"].iter().any(|word| stem.starts_with(word))
}

/// Whether `path` stays in its folder and each of its parts is a name Windows
/// takes as it stands (no drive, no `..`, no device such as `NUL`).
fn plain(path: &str) -> bool {
    path.len() <= 200
        && path.split('/').all(|part| {
            let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
            let port = stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit());
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !part.chars().any(|c| c.is_control() || "<>:\"|?*\\".contains(c))
                && !port
                && !["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
        })
}

/// The most a mod's folder may hold ([`read_folder`]): as much as a ZIP may.
const MAX_FILES: usize = 4_000;
const MAX_BYTES: u64 = 2 << 30;

/// Every file under the folder `dir` with its bytes, as `addons::read_zip` gives
/// a ZIP's (2026-12-25). A link is not followed.
pub(super) fn read_folder(dir: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    use std::os::windows::fs::MetadataExt as _;
    let (mut files, mut left) = (Vec::new(), MAX_BYTES);
    let mut todo = vec![(dir.to_path_buf(), String::new())];
    while let Some((folder, rel)) = todo.pop() {
        for entry in fs::read_dir(&folder).with_context(|| format!("reading {}", folder.display()))? {
            let entry = entry?;
            let meta = fs::symlink_metadata(entry.path())?;
            if meta.file_attributes() & 0x400 != 0 {
                continue;
            }
            let name = format!("{rel}{}", entry.file_name().to_string_lossy());
            if meta.is_dir() {
                todo.push((entry.path(), format!("{name}/")));
                continue;
            }
            ensure!(files.len() < MAX_FILES, "{}", t("launcher.mods.import.large"));
            left = left.checked_sub(meta.len()).with_context(|| t("launcher.mods.import.large"))?;
            files.push((name, fs::read(entry.path()).with_context(|| format!("reading {}", entry.path().display()))?));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// The name a mod goes by: its ZIP's, its folder's or its file's.
pub(super) fn name_of(zip: &Path) -> String {
    let stem = zip.file_stem().unwrap_or_default().to_string_lossy();
    let short: String = stem.chars().take(60).collect();
    let name = short.trim().trim_end_matches(['.', ' ']);
    if plain(name) { name.to_owned() } else { "mod".to_owned() }
}

/// What the ZIP's `files` install as the mod `name`. The mod is what stands in
/// the folder of the DLL or ASI nearest to the ZIP's top (many ZIPs have a
/// folder around everything), with all that is under it.
pub(super) fn plan(name: &str, mut files: Vec<(String, Vec<u8>)>) -> Result<Plan> {
    // (A Mac's own notes about each file.)
    files.retain(|(path, _)| !path.starts_with("__MACOSX/"));
    if let Some((bad, _)) = files.iter().find(|(path, _)| !plain(path)) {
        bail!("{}", tf("launcher.mods.zip.bad_name", &[bad]));
    }
    // (A ZIP of VISE itself is no mod: its plugins belong beside its runtime.)
    let vise = files.iter().any(|(path, _)| file_of(path).eq_ignore_ascii_case(VISE_CORE.0));
    let mods: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).filter(|path| !vise && loads(file_of(path)) && !runtime(file_of(path))).collect();
    let Some(top) = mods.iter().map(|path| depth_of(path)).min() else { bail!("{}", t("launcher.mods.zip.none")) };
    let mut folders: Vec<&str> = mods.iter().filter(|path| depth_of(path) == top).map(|path| folder_of(path)).collect();
    folders.sort_unstable();
    folders.dedup();
    ensure!(folders.len() == 1, "{}", t("launcher.mods.zip.many"));
    let base = folders[0].to_owned();

    let mut plan = Plan { name: name.to_owned(), ..Plan::default() };
    let mut seen = HashSet::new();
    for (path, bytes) in files {
        if !path.starts_with(&base) {
            plan.left_out.push(path);
            continue;
        }
        let rel = path[base.len()..].to_owned();
        let at_top = !rel.contains('/');
        let parked = mod_name(&rel).is_some_and(|(_, on)| !on);
        if program(&rel) || (at_top && (runtime(&rel) || reading(&rel) || parked)) {
            plan.left_out.push(path);
            continue;
        }
        ensure!(seen.insert(rel.to_lowercase()), "{rel} is in the ZIP twice");
        if loads(&rel) {
            ensure!(!bytes.is_empty(), "{}", tf("launcher.mods.warn.empty", &[&rel]));
            ensure!(is64(&bytes[..bytes.len().min(4096)]), "{}", tf("launcher.mods.warn.not64", &[&rel]));
            plan.loads.push(rel.clone());
        }
        plan.files.push((rel, bytes));
    }
    plan.files.sort_by_key(|(rel, _)| loads(rel));
    Ok(plan)
}

/// Where the file `rel` is in `mods` now: as it loads, or parked.
fn placed(mods: &Path, rel: &str) -> Option<PathBuf> {
    let parked = PARKED.iter().filter(|_| loads(rel)).map(|end| under(mods, &format!("{rel}{end}")));
    std::iter::once(under(mods, rel)).chain(parked).find(|path| path.exists())
}

/// Where VISE's file `rel` stands under `root` while it is off.
fn parked(root: &Path, rel: &str) -> PathBuf {
    under(&under(root, folder_of(rel).trim_end_matches('/')).join(".disabled"), file_of(rel))
}

/// Refuses `plan` where one of its files is in `mods` already.
pub(super) fn check_free(plan: &Plan, mods: &Path) -> Result<()> {
    match plan.files.iter().find_map(|(rel, _)| placed(mods, rel)) {
        Some(at) => bail!("{}", tf("launcher.mods.zip.taken", &[&at.display()])),
        None => Ok(()),
    }
}

/// Puts `plan`'s files into `mods`, all of them or none, with their record
/// under `home`, which it returns.
pub(super) fn install(plan: &Plan, home: &Path, mods: &Path) -> Result<PathBuf> {
    check_free(plan, mods)?;
    let records = home.join(RECORDS);
    for dir in [&records, mods] {
        fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
    }
    // A mod whose files were all deleted by hand: its record may name the
    // same files as this one's.
    for old in record_files(&records).into_iter().filter(|path| gone(path, mods)) {
        let _ = fs::remove_file(old);
    }
    // The record first: an install that is cut off can still be removed.
    let record = fresh(&records, &plan.name, ".txt");
    settings_file::write(&record, &record_text(plan)).with_context(|| format!("writing {}", record.display()))?;
    let mut made = Vec::new();
    let done = plan.files.iter().try_for_each(|(rel, bytes)| write_new(&under(mods, rel), bytes, &mut made));
    if done.is_err() {
        for path in &made {
            let _ = fs::remove_file(path);
        }
        tidy(mods, plan.files.iter().map(|(rel, _)| rel.as_str()));
        let _ = fs::remove_file(&record);
    }
    done.map(|()| record)
}

/// Writes a file that is not there yet; `made` has it from the moment it is.
fn write_new(to: &Path, bytes: &[u8], made: &mut Vec<PathBuf>) -> Result<()> {
    use std::io::Write as _;
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).with_context(|| format!("making {}", parent.display()))?;
    }
    let mut file = fs::File::create_new(to).with_context(|| format!("writing {}", to.display()))?;
    made.push(to.to_path_buf());
    file.write_all(bytes).with_context(|| format!("writing {}", to.display()))
}

fn record_files(records: &Path) -> Vec<PathBuf> {
    fs::read_dir(records).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "txt")).collect()
}

/// The record of the mod `plan` installs.
fn record_text(plan: &Plan) -> String {
    let mut text = String::from("The files of a mod the launcher installed from a ZIP, in its mods folder.\n");
    for (rel, _) in &plan.files {
        text.push_str(rel);
        text.push('\n');
    }
    text
}

/// The files a record names; `None` where it cannot be read.
fn named(record: &Path) -> Option<Vec<String>> {
    Some(fs::read_to_string(record).ok()?.lines().skip(1).filter(|line| plain(line)).map(str::to_owned).collect())
}

/// Whether none of a record's files is there any more, on or off. Not said of
/// a record that cannot be read.
fn gone(record: &Path, mods: &Path) -> bool {
    named(record).is_some_and(|files| !files.iter().any(|rel| placed(mods, rel).is_some() || parked(mods, rel).exists()))
}

/// The mod of a record; `None` where none of its files is there any more.
fn read(record: &Path, mods: &Path) -> Option<Zipped> {
    let files = named(record)?;
    files.iter().any(|rel| placed(mods, rel).is_some()).then(|| Zipped {
        name: record.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
        record: record.to_path_buf(),
        on: files.iter().any(|rel| loads(rel) && under(mods, rel).is_file()),
        files,
    })
}

/// The mods installed from a ZIP that are still in `mods`, by name.
pub(super) fn list(home: &Path, mods: &Path) -> Vec<Zipped> {
    let mut all: Vec<Zipped> = record_files(&home.join(RECORDS)).iter().filter_map(|record| read(record, mods)).collect();
    all.sort_by_key(|m| m.name.to_lowercase());
    all
}

/// The whole mod on or off: each of its files that loads, all of them or none.
pub(super) fn set(m: &Zipped, mods: &Path, on: bool) -> Result<()> {
    let mut moves = Vec::new();
    for rel in m.files.iter().filter(|rel| loads(rel)) {
        let Some(now) = placed(mods, rel) else { continue };
        let live = under(mods, rel);
        if on && now != live {
            moves.push((now, live));
        } else if !on && now == live {
            moves.push((now, under(mods, &format!("{rel}{}", PARKED[0]))));
        }
    }
    move_all(&moves)
}

/// Takes the whole mod out of `mods`: moved, never deleted, into a folder of
/// its own under `home`, which it returns.
pub(super) fn remove(m: &Zipped, home: &Path, mods: &Path, stamp: &str) -> Result<PathBuf> {
    let aside = fresh(&home.join(REMOVED), &format!("{stamp} {}", m.name), "");
    let mut moves = Vec::new();
    for rel in &m.files {
        let Some(now) = placed(mods, rel) else { continue };
        let to = under(&aside, rel);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).with_context(|| format!("making {}", parent.display()))?;
        }
        moves.push((now, to));
    }
    let rels = || m.files.iter().map(String::as_str);
    if let Err(e) = move_all(&moves) {
        tidy(&aside, rels());
        let _ = fs::remove_dir(&aside);
        return Err(e);
    }
    tidy(mods, rels());
    // (A record left behind names no file that is there: it is not shown.)
    let _ = fs::remove_file(&m.record);
    Ok(aside)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 64-bit DLL's first bytes, then `mark`.
    fn dll(mark: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 0x100];
        b[..2].copy_from_slice(b"MZ");
        b[0x3c] = 0x80;
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        b[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        b.extend_from_slice(mark);
        b
    }

    fn files(list: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
        list.iter().map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec())).collect()
    }

    fn names(plan: &Plan) -> Vec<&str> {
        plan.files.iter().map(|(rel, _)| rel.as_str()).collect()
    }

    #[test]
    fn a_zip_is_installed_switched_and_removed_as_a_whole() {
        let root = tempfile::tempdir().unwrap();
        let (home, mods) = (root.path().join("mudskipper"), root.path().join("cmac").join("mods"));
        fs::create_dir_all(&mods).unwrap();
        fs::write(mods.join("mine.asi"), dll(b"mine")).unwrap();
        let zip = root.path().join("Better Lamps 1.2.zip");
        let one = dll(b"one");
        crate::ziplogs::write_zip(
            &zip,
            files(&[
                ("Lamps/lamps.asi", &one),
                ("Lamps/lamps.ini", b"bright=1"),
                ("Lamps/data/lamps.dat", b"data"),
                ("Lamps/README.txt", b"read me"),
                ("Lamps/setup.exe", b"MZ"),
                ("about.txt", b"outside"),
                ("__MACOSX/Lamps/._lamps.asi", b"a Mac's"),
            ]),
        )
        .unwrap();
        let p = plan(&name_of(&zip), crate::launcher::addons::read_zip(&zip).unwrap()).unwrap();
        assert_eq!((p.name.as_str(), p.loads.as_slice()), ("Better Lamps 1.2", &["lamps.asi".to_owned()][..]));
        assert_eq!(names(&p), ["lamps.ini", "data/lamps.dat", "lamps.asi"], "what loads comes last");
        assert_eq!(p.left_out, ["Lamps/README.txt", "Lamps/setup.exe", "about.txt"]);
        assert_eq!(fs::read_dir(&mods).unwrap().count(), 1, "nothing is written before the answer");

        install(&p, &home, &mods).unwrap();
        assert_eq!(fs::read(mods.join("lamps.asi")).unwrap(), one);
        assert_eq!(fs::read(mods.join("data").join("lamps.dat")).unwrap(), b"data");
        let m = list(&home, &mods).remove(0);
        assert!(m.on && m.name == "Better Lamps 1.2");
        // The same ZIP again: refused, nothing changed.
        fs::write(mods.join("lamps.ini"), b"bright=9").unwrap();
        assert!(install(&p, &home, &mods).is_err());
        assert_eq!(list(&home, &mods).len(), 1);

        // Off and on: only what loads is renamed.
        set(&m, &mods, false).unwrap();
        assert!(mods.join("lamps.asi.disabled").is_file() && !mods.join("lamps.asi").exists() && mods.join("lamps.ini").is_file());
        assert!(!list(&home, &mods)[0].on);
        assert!(check_free(&p, &mods).is_err(), "a parked file is in the way too");
        set(&m, &mods, true).unwrap();
        assert!(list(&home, &mods)[0].on);

        // Removed while off: the player's own settings are kept aside.
        set(&m, &mods, false).unwrap();
        let aside = remove(&m, &home, &mods, "2026-12-24_10-00-00").unwrap();
        assert_eq!(fs::read(aside.join("lamps.ini")).unwrap(), b"bright=9");
        assert_eq!(fs::read(aside.join("lamps.asi")).unwrap(), one);
        assert_eq!(fs::read_dir(&mods).unwrap().count(), 1, "its folder went too");
        assert!(mods.join("mine.asi").is_file(), "another's mod stays");
        assert!(list(&home, &mods).is_empty());
        install(&p, &home, &mods).unwrap();
        assert_eq!(fs::read(mods.join("lamps.ini")).unwrap(), b"bright=1");
    }

    #[test]
    fn a_zip_that_is_no_mod_is_refused() {
        let good = dll(b"");
        let refused = |list: &[(&str, &[u8])]| plan("x", files(list)).unwrap_err().to_string();
        assert_eq!(refused(&[("notes.txt", b"x")]), t("launcher.mods.zip.none"));
        assert_eq!(refused(&[("vise_core.dll", &good), ("plugins/a.asi", &good)]), t("launcher.mods.zip.none"));
        assert_eq!(refused(&[("x64/a.dll", &good), ("x86/a.dll", &good)]), t("launcher.mods.zip.many"));
        assert_eq!(refused(&[("a.dll", b"")]), tf("launcher.mods.warn.empty", &[&"a.dll"]));
        assert_eq!(refused(&[("a.dll", b"no program")]), tf("launcher.mods.warn.not64", &[&"a.dll"]));
        assert!(refused(&[("a.dll", &good), ("A.DLL", &good)]).contains("twice"));
        for bad in ["../a.dll", "/a.dll", "C:/a.dll", "a/../../b.dll", "a//b.dll", "nul.dll", "COM1", "a.dll.", "a?.dll", ""] {
            assert_eq!(refused(&[("ok.dll", &good), (bad, &good)]), tf("launcher.mods.zip.bad_name", &[&bad]), "{bad}");
        }
        // A runtime's own file and a parked one stay in the ZIP.
        let p = plan("x", files(&[("a.asi", &good), ("SL.interposer.dll", &good), ("b.asi.disabled", &good)])).unwrap();
        assert_eq!((names(&p), p.left_out.len()), (vec!["a.asi"], 2));
    }

    /// A file that cannot be written takes back what was.
    #[test]
    fn an_install_that_fails_leaves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let (home, mods) = (root.path().join("home"), root.path().join("mods"));
        fs::create_dir_all(&mods).unwrap();
        // A file where the mod needs a folder.
        fs::write(mods.join("data"), b"mine").unwrap();
        let good = dll(b"");
        let p = plan("x", files(&[("sub/a.ini", b"x"), ("data/b.dat", b"x"), ("a.asi", &good)])).unwrap();
        assert!(install(&p, &home, &mods).is_err());
        assert_eq!(fs::read_dir(&mods).unwrap().count(), 1);
        assert_eq!(fs::read(mods.join("data")).unwrap(), b"mine");
        assert!(list(&home, &mods).is_empty() && record_files(&home.join(RECORDS)).is_empty());
    }

    /// A record changed by hand reaches nothing outside the mods folder, and
    /// one whose files are gone makes room.
    #[test]
    fn a_record_stays_in_its_folder() {
        let root = tempfile::tempdir().unwrap();
        let (home, mods) = (root.path().join("home"), root.path().join("mods"));
        fs::create_dir_all(home.join(RECORDS)).unwrap();
        fs::write(root.path().join("save.dat"), b"mine").unwrap();
        fs::write(home.join(RECORDS).join("x.txt"), "head\n../save.dat\ngone.asi\n").unwrap();
        assert!(list(&home, &mods).is_empty());
        let good = dll(b"");
        install(&plan("x", files(&[("gone.asi", &good)])).unwrap(), &home, &mods).unwrap();
        assert_eq!(list(&home, &mods).iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["x"]);
        assert!(root.path().join("save.dat").is_file());
    }
}
