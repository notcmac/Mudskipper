//! What the Marketplace installs (2026-12-28, `launcher::market`): the same
//! all-or-nothing install as a ZIP's, with nothing asked. Where a mod belongs
//! is seen from what is in it:
//!
//! - a DLL or ASI goes to the launcher's mods folder, as a ZIP's does;
//! - Luau scripts, and plugins that are made for VISE, go to VISE's folders,
//!   which is put in place and switched on for them.
//!
//! An update takes the old one out and puts the new one in, and where that
//! fails the old one stands as it did.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::SystemTime;

use anyhow::{Context, Result, bail, ensure};
use mudskipper_core::i18n::{format as tf, text as t};

use super::super::super::super::{local_stamp, settings_file};
use super::super::{VISE_CORE, VISE_LIB, config, fresh, is64, move_all, own_mods, tidy, toggle, under, vise_ready, vise_state};
#[cfg(test)]
use super::check_free;
use super::{
    Plan, Zipped, depth_of, file_of, folder_of, install, list, loads, named, parked, plain, plan, program, read, reading, record_files, record_text, remove, runtime, set,
};

/// Which folder a mod went to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::launcher) enum Place {
    Mods,
    Vise,
}

impl Place {
    pub(in crate::launcher) fn word(self) -> &'static str {
        match self {
            Place::Mods => "mods",
            Place::Vise => "vise",
        }
    }

    pub(in crate::launcher) fn of(word: &str) -> Option<Place> {
        [Place::Mods, Place::Vise].into_iter().find(|p| p.word() == word)
    }
}

/// A mod put in: where, under which name its record is, and whether VISE was
/// off and is on now for it.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::launcher) struct Put {
    pub(in crate::launcher) place: Place,
    pub(in crate::launcher) name: String,
    pub(in crate::launcher) vise_on: bool,
}

/// The two folders of a [`Place`]: where its records are kept, and where the
/// mods stand.
struct At {
    home: PathBuf,
    root: PathBuf,
}

fn at(place: Place) -> Result<At> {
    // (A test's own folder, and never the player's.)
    #[cfg(test)]
    if let Some(dir) = crate::launcher::market::trial() {
        return Ok(At { root: dir.join(place.word()), home: dir.join(format!("home-{}", place.word())) });
    }
    let config = config().context("the launcher's folder is not known")?;
    Ok(match place {
        Place::Mods => At { root: own_mods(&config).context("the mods folder is not known")?, home: config },
        // (Records of its own: `install` drops those with no file in the mods folder.)
        Place::Vise => At { root: crate::mods::vise_dir().context("the VISE folder is not known")?, home: config.join("vise-mods") },
    })
}

/// VISE's folders for scripts and for plugins, as paths under its own.
struct Dirs {
    scripts: String,
    plugins: String,
}

fn dirs(root: &Path) -> Dirs {
    let vise = vise_state(Some(root.to_path_buf()), false);
    let under_root = |dir: &Path, name: &str| dir.strip_prefix(root).map_or_else(|_| name.to_owned(), |p| p.to_string_lossy().replace('\\', "/"));
    Dirs { scripts: under_root(&vise.scripts_dir, "scripts"), plugins: under_root(&vise.plugins_dir, "plugins") }
}

fn ends(path: &str, end: &str) -> bool {
    path.len() >= end.len() && path.is_char_boundary(path.len() - end.len()) && path[path.len() - end.len()..].eq_ignore_ascii_case(end)
}

/// What VISE calls in a plugin to start it. In the mods folder nobody does: the plugin is loaded
/// there and stays silent.
const VISE_START: &[u8] = b"vise_plugin_init";

/// Whether the DLL or ASI `bytes` is made for VISE: it has the function VISE starts a plugin by,
/// or names VISE's runtime. (2026-12-29: Open Carry has the first alone, and went to the mods
/// folder.)
fn for_vise(bytes: &[u8]) -> bool {
    let name = VISE_CORE.0.as_bytes();
    bytes.windows(VISE_START.len()).any(|part| part == VISE_START) || bytes.windows(name.len()).any(|part| part.eq_ignore_ascii_case(name))
}

/// What stands before the first folder of `path` that VISE knows.
fn before_known(path: &str) -> Option<&str> {
    let mut from = 0;
    for part in path.split('/') {
        let end = from + part.len();
        if end < path.len() && ["scripts", "plugins"].iter().any(|name| part.eq_ignore_ascii_case(name)) {
            return Some(&path[..from]);
        }
        from = end + 1;
    }
    None
}

/// Where the mod `title` belongs, and what of its `files` goes there.
fn sort(title: &str, mut files: Vec<(String, Vec<u8>)>, to: &Dirs) -> Result<(Place, Plan)> {
    files.retain(|(path, _)| !path.starts_with("__MACOSX/"));
    let native = |path: &str| loads(file_of(path)) && !runtime(file_of(path));
    let whole = files.iter().any(|(path, _)| file_of(path).eq_ignore_ascii_case(VISE_CORE.0));
    let natives: Vec<&(String, Vec<u8>)> = files.iter().filter(|(path, _)| native(path)).collect();
    let scripts: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).filter(|path| ends(path, ".luau")).collect();
    let beside = !scripts.is_empty() && natives.iter().all(|(path, _)| before_known(path).is_some());
    if whole || !(beside || natives.iter().any(|(_, bytes)| for_vise(bytes))) {
        // (Lua of another loader's: VISE runs Luau alone.)
        ensure!(!natives.is_empty() || !files.iter().any(|(path, _)| ends(path, ".lua")), "{}", t("launcher.market.lua"));
        return Ok((Place::Mods, plan(title, files)?));
    }
    if let Some((bad, _)) = files.iter().find(|(path, _)| !plain(path)) {
        bail!("{}", tf("launcher.mods.zip.bad_name", &[bad]));
    }
    // What the mod is made of, and the folder of the ZIP it all stands in.
    let parts: Vec<&str> = natives.iter().map(|(path, _)| path.as_str()).chain(scripts.iter().copied()).collect();
    let known = parts.iter().filter_map(|path| before_known(path)).min_by_key(|base| base.len()).map(str::to_owned);
    let base = known.clone().unwrap_or_else(|| parts.iter().min_by_key(|path| depth_of(path)).map(|path| folder_of(path)).unwrap_or_default().to_owned());
    let has_scripts = !scripts.is_empty();
    let mut made = Plan { name: title.to_owned(), ..Plan::default() };
    for (path, bytes) in files {
        let rel = path.strip_prefix(&base).filter(|rel| !program(rel) && !runtime(file_of(rel))).map(str::to_owned);
        let place = rel.and_then(|rel| {
            let (first, rest) = rel.split_once('/').map_or(("", rel.as_str()), |(first, rest)| (first, rest));
            let first = first.to_ascii_lowercase();
            match first.as_str() {
                "scripts" if known.is_some() => Some(format!("{}/{rest}", to.scripts)),
                "plugins" if known.is_some() => Some(format!("{}/{rest}", to.plugins)),
                "packages" if known.is_some() => Some(format!("packages/{rest}")),
                "" if reading(&rel) => None,
                "" if native(&rel) => Some(format!("{}/{rel}", to.plugins)),
                // (A script in a folder beside `scripts` is no part of the mod: an installer's, an example.)
                _ if (first.is_empty() && ends(&rel, ".luau")) || (known.is_none() && has_scripts) => Some(format!("{}/{rel}", to.scripts)),
                _ if known.is_none() => Some(format!("{}/{rel}", to.plugins)),
                _ => None,
            }
        });
        // (VISE's own library, where a mod brings it along: the one VISE has stays.)
        let Some(place) = place.filter(|place| !of_vise(place, to)) else {
            made.left_out.push(path);
            continue;
        };
        if native(&place) {
            ensure!(!bytes.is_empty(), "{}", tf("launcher.mods.warn.empty", &[&place]));
            ensure!(is64(&bytes[..bytes.len().min(4096)]), "{}", tf("launcher.mods.warn.not64", &[&place]));
            made.loads.push(place.clone());
        }
        ensure!(!made.files.iter().any(|(other, _)| other.eq_ignore_ascii_case(&place)), "{place} is in the ZIP twice");
        made.files.push((place, bytes));
    }
    ensure!(!made.files.is_empty(), "{}", t("launcher.mods.zip.none"));
    Ok((Place::Vise, made))
}

/// Whether `place` is a file of VISE's own script library.
fn of_vise(place: &str, to: &Dirs) -> bool {
    let (dir, file) = (folder_of(place).trim_end_matches('/'), file_of(place));
    dir.eq_ignore_ascii_case(&format!("{}/lib", to.scripts)) && VISE_LIB.iter().any(|name| name.eq_ignore_ascii_case(file))
}

/// Each of VISE's `files` that is off, on again; whether one was.
fn wake(root: &Path, files: &[String]) -> Result<bool> {
    let moves: Vec<_> = files.iter().map(|rel| (parked(root, rel), under(root, rel))).filter(|(off, on)| off.is_file() && !on.exists()).collect();
    move_all(&moves)?;
    Ok(!moves.is_empty())
}

/// VISE's scripts and plugins among `files` off, as the Mods page does it.
fn rest(root: &Path, files: &[String], to: &Dirs) -> Result<()> {
    let own = |rel: &&String| [&to.scripts, &to.plugins].iter().any(|dir| folder_of(rel).trim_end_matches('/') == dir.as_str()) && (ends(rel, ".luau") || ends(rel, ".asi"));
    let moves: Vec<_> = files.iter().filter(own).map(|rel| (under(root, rel), parked(root, rel))).filter(|(on, _)| on.is_file()).collect();
    for (_, off) in &moves {
        fs::create_dir_all(off.parent().context("no folder")?)?;
    }
    move_all(&moves)
}

fn find(at: &At, name: &str) -> Option<Zipped> {
    let found = list(&at.home, &at.root).into_iter().find(|m| m.name == name);
    // (All of a VISE mod's files may be off: they stand elsewhere then.)
    found.or_else(|| {
        let record = at.home.join(super::RECORDS).join(format!("{name}.txt"));
        let files = named(&record)?;
        files.iter().any(|rel| parked(&at.root, rel).is_file()).then(|| Zipped { name: name.to_owned(), record, files, on: false })
    })
}

/// The mod `plan` installs where it stands in VISE's folders already, switched off and in no
/// record: launchers before 2026-12-30 lost the record of such a mod. Only where every file of it
/// that is there is the same, byte for byte: anything else may be the player's own.
fn lost(at: &At, plan: &Plan) -> Option<Zipped> {
    let records = at.home.join(super::RECORDS);
    let mut off = false;
    for (rel, bytes) in &plan.files {
        let (on, aside) = (under(&at.root, rel), parked(&at.root, rel));
        off |= aside.is_file();
        let other = |path: &Path| path.exists() && !fs::read(path).is_ok_and(|have| have == *bytes);
        if other(&on) || other(&aside) || (on.exists() && aside.exists()) {
            return None;
        }
    }
    let ours = |files: Vec<String>| files.iter().any(|name| plan.files.iter().any(|(rel, _)| rel.eq_ignore_ascii_case(name)));
    if !off || record_files(&records).iter().any(|record| named(record).is_none_or(ours)) {
        return None;
    }
    let files = plan.files.iter().map(|(rel, _)| rel.clone()).collect();
    Some(Zipped { name: plan.name.clone(), record: fresh(&records, &plan.name, ".txt"), files, on: false })
}

/// Takes `m` out; gives the folder its files are kept in.
fn out(at: &At, m: &Zipped, place: Place) -> Result<PathBuf> {
    if place == Place::Vise {
        wake(&at.root, &m.files)?;
    }
    remove(m, &at.home, &at.root, &local_stamp(SystemTime::now()))
}

/// Puts what [`out`] took back where it stood.
fn back(at: &At, m: &Zipped, record: &str, aside: &Path) -> Result<()> {
    let moves: Vec<_> = m.files.iter().map(|rel| (under(aside, rel), under(&at.root, rel))).filter(|(from, _)| from.is_file()).collect();
    for (_, to) in &moves {
        fs::create_dir_all(to.parent().context("no folder")?)?;
    }
    move_all(&moves)?;
    settings_file::write(&m.record, record).with_context(|| format!("writing {}", m.record.display()))?;
    tidy(aside, m.files.iter().map(String::as_str));
    let _ = fs::remove_dir(aside);
    Ok(())
}

/// The mod put in at `at` in the place of `old`, off where that was off.
fn swap(at: &At, place: Place, plan: &Plan, old: Option<&Zipped>, to: &Dirs) -> Result<String> {
    // (One that was [`lost`] is on afterwards: to the player this is a new install.)
    let found = if old.is_none() && place == Place::Vise { lost(at, plan) } else { None };
    let old = old.or(found.as_ref());
    if let Some((rel, _)) = plan.files.iter().find(|(rel, _)| place == Place::Vise && old.is_none_or(|m| !m.files.contains(rel)) && parked(&at.root, rel).exists()) {
        bail!("{}", tf("launcher.mods.zip.taken", &[&parked(&at.root, rel).display()]));
    }
    let Some(old) = old else {
        let record = install(plan, &at.home, &at.root)?;
        return Ok(record.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    };
    let was_off = if place == Place::Vise { old.files.iter().any(|rel| parked(&at.root, rel).is_file()) } else { !old.on };
    let kept = if found.is_some() { record_text(plan) } else { fs::read_to_string(&old.record).unwrap_or_default() };
    let aside = out(at, old, place)?;
    let off = |files: &[String]| match place {
        Place::Vise => rest(&at.root, files, to),
        Place::Mods => set(&Zipped { files: files.to_vec(), ..old.clone() }, &at.root, false),
    };
    match install(plan, &at.home, &at.root) {
        Ok(record) => {
            if was_off && found.is_none() && let Some(m) = read(&record, &at.root) {
                off(&m.files)?;
            }
            Ok(record.file_stem().unwrap_or_default().to_string_lossy().into_owned())
        }
        Err(e) => {
            back(at, old, &kept, &aside).with_context(|| format!("the version before is in {}", aside.display()))?;
            if was_off {
                off(&old.files)?;
            }
            Err(e)
        }
    }
}

/// Installs `files` as the mod `title`, in the place of the one `old` names
/// where it is still there.
pub(in crate::launcher) fn put(title: &str, files: Vec<(String, Vec<u8>)>, old: Option<(Place, &str)>) -> Result<Put> {
    let (place, plan) = look(title, files)?;
    put_in(place, &plan, old)
}

fn vise_dirs() -> Dirs {
    at(Place::Vise).map_or_else(|_| Dirs { scripts: "scripts".into(), plugins: "plugins".into() }, |v| dirs(&v.root))
}

/// Where `files` belong as the mod `title`, and what of them goes there: for the question before
/// [`put_in`].
pub(in crate::launcher::window::library) fn look(title: &str, files: Vec<(String, Vec<u8>)>) -> Result<(Place, Plan)> {
    sort(&name_for(title), files, &vise_dirs())
}

/// Held while a mod is put in or taken out: two at once took each other's records and files.
static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// [`TURN`] where nothing is being put in or taken out just now; never waits.
pub(in crate::launcher) fn idle() -> Option<MutexGuard<'static, ()>> {
    match TURN.try_lock() {
        Ok(turn) => Some(turn),
        Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// Installs what [`look`] gave, as [`put`] does.
pub(in crate::launcher::window::library) fn put_in(place: Place, plan: &Plan, old: Option<(Place, &str)>) -> Result<Put> {
    let _turn = turn();
    let to = vise_dirs();
    let mut vise_on = false;
    if place == Place::Vise {
        vise_ready();
        let vise = at(Place::Vise)?;
        ensure!(vise.root.join(VISE_CORE.0).is_file(), "{}", t("launcher.market.no_vise"));
        let off = vise.root.join("disabled");
        if off.exists() {
            toggle(&off)?;
            vise_on = true;
        }
    }
    let here = at(place)?;
    let same = old.filter(|(was, _)| *was == place).and_then(|(_, name)| find(&here, name));
    let name = swap(&here, place, plan, same.as_ref(), &to)?;
    if place == Place::Vise {
        // (The version before may have brought VISE's own library along, and taken it with it.)
        vise_ready();
    }
    // (A new version that belongs elsewhere: the old one goes once the new one is in.)
    if let Some((was, old)) = old.filter(|(was, _)| *was != place) {
        take_out(was, old)?;
    }
    Ok(Put { place, name, vise_on })
}

/// Every file under `dir` with its bytes: an archive Windows unpacked.
pub(in crate::launcher) fn folder(dir: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    super::read_folder(dir)
}

/// Whether the mod `name` is still there: on, or off.
pub(in crate::launcher) fn there(place: Place, name: &str) -> Option<bool> {
    find(&at(place).ok()?, name).map(|m| m.on || (place == Place::Vise && m.files.iter().any(|rel| at(place).is_ok_and(|a| under(&a.root, rel).is_file()))))
}

/// Takes the mod `name` out: its files are moved to the folder of removed
/// mods, not deleted.
pub(in crate::launcher) fn take(place: Place, name: &str) -> Result<()> {
    let _turn = turn();
    take_out(place, name)
}

fn take_out(place: Place, name: &str) -> Result<()> {
    let here = at(place)?;
    match find(&here, name) {
        Some(m) => out(&here, &m, place).map(drop),
        None => Ok(()),
    }
}

/// A title as the name of a record and a folder.
fn name_for(title: &str) -> String {
    let clean: String = title.chars().map(|c| if c.is_control() || "<>:\"|?*\\/".contains(c) { ' ' } else { c }).collect();
    let short: String = clean.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
    let name = short.trim().trim_end_matches(['.', ' ']);
    if plain(name) { name.to_owned() } else { "mod".to_owned() }
}

/// (For the page's own check that a plan would fit, tests only.)
#[cfg(test)]
fn free(plan: &Plan, root: &Path) -> bool {
    check_free(plan, root).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dll(mark: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 256];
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

    fn to() -> Dirs {
        Dirs { scripts: "scripts".into(), plugins: "plugins".into() }
    }

    fn sorted(list: &[(&str, &[u8])]) -> (Place, Vec<String>) {
        let (place, plan) = sort("A mod", files(list), &to()).unwrap();
        (place, plan.files.into_iter().map(|(rel, _)| rel).collect())
    }

    #[test]
    fn a_mod_goes_where_it_belongs() {
        let (plain_dll, vise_dll) = (dll(b""), dll(b"..VISE_core.dll.."));
        assert_eq!(sorted(&[("Lamps/lamps.asi", &plain_dll), ("Lamps/lamps.ini", b"x")]), (Place::Mods, vec!["lamps.ini".into(), "lamps.asi".into()]));
        // A lone script, and one with a folder of its own around it.
        assert_eq!(sorted(&[("camp.luau", b"x")]), (Place::Vise, vec!["scripts/camp.luau".into()]));
        let loose: [(&str, &[u8]); 4] = [("Camp/camp.luau", b"x"), ("Camp/data/tents.json", b"{}"), ("Camp/README.md", b"r"), ("Camp/setup.exe", b"MZ")];
        assert_eq!(sorted(&loose), (Place::Vise, vec!["scripts/camp.luau".into(), "scripts/data/tents.json".into()]));
        // A plugin for VISE, loose and in the game's own folders.
        assert_eq!(sorted(&[("menu.asi", &vise_dll), ("menu.ini", b"i")]), (Place::Vise, vec!["plugins/menu.asi".into(), "plugins/menu.ini".into()]));
        // One that does not name VISE's runtime, as Open Carry's ZIP is.
        let started = dll(b"..vise_plugin_init..");
        let carry: [(&str, &[u8]); 4] = [("plugins/open_carry.asi", &started), ("CHANGELOG.md", b"c"), ("NOTICES.txt", b"n"), ("README.md", b"r")];
        assert_eq!(sorted(&carry), (Place::Vise, vec!["plugins/open_carry.asi".into()]));
        assert_eq!(sorted(&[("open_carry.asi", &started)]), (Place::Vise, vec!["plugins/open_carry.asi".into()]));
        let whole: [(&str, &[u8]); 5] = [("Mod/Scripts/a.luau", b"a"), ("Mod/plugins/b.asi", &plain_dll), ("Mod/packages/c.luau", b"c"), ("Mod/notes.docx", b"n"), ("other/d.txt", b"d")];
        assert_eq!(sorted(&whole), (Place::Vise, vec!["scripts/a.luau".into(), "plugins/b.asi".into(), "packages/c.luau".into()]));
        // An installer's own script stays out, and so does VISE's library where a mod brings it along.
        let more: [(&str, &[u8]); 5] =
            [("Mod/scripts/a.luau", b"a"), ("Mod/scripts/lib/a_data.luau", b"d"), ("Mod/scripts/lib/ui_kit.luau", b"k"), ("Mod/installer/keys.luau", b"k"), ("Mod/install.bat", b"i")];
        assert_eq!(sorted(&more), (Place::Vise, vec!["scripts/a.luau".into(), "scripts/lib/a_data.luau".into()]));
        assert!(sort("Kit", files(&[("scripts/lib/ui_kit.luau", b"k")]), &to()).is_err());
        // A mod with scripts of its own beside its ASI stays one mod.
        assert_eq!(sorted(&[("x.asi", &plain_dll), ("scripts/y.luau", b"y")]).0, Place::Mods);
    }

    #[test]
    fn what_cannot_run_here_is_refused() {
        for list in [&[("a.lua", &b"x"[..])][..], &[("readme.txt", b"x")], &[("scripts/con.luau", b"x")], &[("vise_core.dll", b"x"), ("a.luau", b"x")]] {
            assert!(sort("A mod", files(list), &to()).is_err(), "{:?}", list[0].0);
        }
    }

    fn place_in(dir: &Path) -> At {
        At { home: dir.join("home"), root: dir.join("root") }
    }

    fn planned(list: &[(&str, &[u8])]) -> (Place, Plan) {
        sort("Camp", files(list), &to()).unwrap()
    }

    #[test]
    fn an_update_takes_the_place_of_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let here = place_in(dir.path());
        let (place, one) = planned(&[("camp.luau", b"one"), ("old.luau", b"old")]);
        let name = swap(&here, place, &one, None, &to()).unwrap();
        assert!(!free(&one, &here.root));
        rest(&here.root, &["scripts/camp.luau".into()], &to()).unwrap();
        // Off before, off after; what the new one lacks is gone from the folder and kept aside.
        let old = find(&here, &name).unwrap();
        let (place, two) = planned(&[("camp.luau", b"two")]);
        let name = swap(&here, place, &two, Some(&old), &to()).unwrap();
        assert_eq!(fs::read(here.root.join("scripts/.disabled/camp.luau")).unwrap(), b"two");
        assert!(!here.root.join("scripts/old.luau").exists() && !here.root.join("scripts/camp.luau").exists());
        // And out, though it is off.
        let m = find(&here, &name).unwrap();
        let aside = out(&here, &m, Place::Vise).unwrap();
        assert_eq!(fs::read(aside.join("scripts/camp.luau")).unwrap(), b"two");
        assert!(find(&here, &name).is_none());
    }

    #[test]
    fn an_update_that_fails_leaves_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let here = place_in(dir.path());
        let (place, one) = planned(&[("camp.luau", b"one")]);
        let name = swap(&here, place, &one, None, &to()).unwrap();
        // The new one brings a file the player has already.
        fs::write(here.root.join("scripts/mine.luau"), b"mine").unwrap();
        let old = find(&here, &name).unwrap();
        let (place, two) = planned(&[("camp.luau", b"two"), ("mine.luau", b"theirs")]);
        assert!(swap(&here, place, &two, Some(&old), &to()).is_err());
        assert_eq!(fs::read(here.root.join("scripts/camp.luau")).unwrap(), b"one");
        assert_eq!(fs::read(here.root.join("scripts/mine.luau")).unwrap(), b"mine");
        assert_eq!(find(&here, &name).unwrap().files, old.files);
    }

    /// Another mod put in (and one updated) leaves the record of a mod that is wholly off, and one
    /// that cannot be read.
    #[test]
    fn a_mod_that_is_off_keeps_its_record() {
        let dir = tempfile::tempdir().unwrap();
        let here = place_in(dir.path());
        let named = |title: &str, file: &str, bytes: &[u8]| sort(title, files(&[(file, bytes)]), &to()).unwrap().1;
        let camp = swap(&here, Place::Vise, &named("Camp", "camp.luau", b"camp"), None, &to()).unwrap();
        rest(&here.root, &["scripts/camp.luau".into()], &to()).unwrap();
        let broken = here.home.join(super::super::RECORDS).join("broken.txt");
        fs::write(&broken, b"head\nscripts/\xff.luau\n").unwrap();

        let rain = swap(&here, Place::Vise, &named("Rain", "rain.luau", b"one"), None, &to()).unwrap();
        let old = find(&here, &rain).unwrap();
        swap(&here, Place::Vise, &named("Rain", "rain.luau", b"two"), Some(&old), &to()).unwrap();
        assert!(broken.is_file());
        let m = find(&here, &camp).expect("still known");
        // So it can be updated, and taken out.
        swap(&here, Place::Vise, &named("Camp", "camp.luau", b"new"), Some(&m), &to()).unwrap();
        assert_eq!(fs::read(here.root.join("scripts/.disabled/camp.luau")).unwrap(), b"new");
        out(&here, &find(&here, &camp).unwrap(), Place::Vise).unwrap();
        assert!(!here.root.join("scripts/.disabled/camp.luau").exists());
    }

    /// A mod whose record an earlier launcher lost is taken up again where the same mod is
    /// installed anew; a file that is not the same stays the player's.
    #[test]
    fn a_lost_record_is_found_again_only_for_the_same_files() {
        let dir = tempfile::tempdir().unwrap();
        let here = place_in(dir.path());
        let off = here.root.join("scripts/.disabled/camp.luau");
        fs::create_dir_all(off.parent().unwrap()).unwrap();
        fs::write(&off, b"mine").unwrap();
        let (place, plan) = planned(&[("camp.luau", b"camp"), ("more.luau", b"more")]);
        assert!(swap(&here, place, &plan, None, &to()).is_err());
        assert_eq!(fs::read(&off).unwrap(), b"mine");

        fs::write(&off, b"camp").unwrap();
        let name = swap(&here, place, &plan, None, &to()).unwrap();
        assert!(!off.exists() && find(&here, &name).unwrap().files.len() == 2);
        assert_eq!(fs::read(here.root.join("scripts/camp.luau")).unwrap(), b"camp");
        // One that has its record is another mod's, the same or not.
        rest(&here.root, &["scripts/camp.luau".into(), "scripts/more.luau".into()], &to()).unwrap();
        assert!(swap(&here, place, &plan, None, &to()).is_err() && off.is_file());
        assert!(find(&here, &name).is_some());
    }

    #[test]
    fn a_title_makes_a_name() {
        assert_eq!(name_for("Camp: Tents / Fire..."), "Camp Tents Fire");
        assert_eq!(name_for("CON"), "mod");
        assert_eq!(name_for("///"), "mod");
    }
}
