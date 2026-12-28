//! VISE's own program files changed for the version this launcher carries, and
//! back again (2026-12-24). The kit is put in place only where VISE's runtime
//! is missing (`library::vise_kit`), so a folder with an older one kept it for
//! good. When the player asks: they may have put another version there. By itself
//! only where the one there is the one an earlier launcher put there (2026-12-28,
//! [`ours_before`]).
//!
//! Nothing is downloaded: the files are the ones in this program, and one that is not the
//! version we tested (`vise_pins.rs`) is refused. The menu's settings, the player's
//! scripts and their own plugins are never touched; VISE's script library and its tables of
//! the game go along with it ([`goes_along`]). What is replaced is kept in the VISE folder's
//! `previous\<date and time>`, which is the way back.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::{VISE_BEFORE, VISE_CORE, VISE_PLUGINS, digest_is, fresh, move_all, tidy, under};

const PREVIOUS: &str = "previous";
const PLUGINS: &str = "plugins/";
const PARKED: &str = "plugins/.disabled/";
/// The folders of VISE's that are of one version with its program files.
const ALONG: [&str; 2] = ["scripts/lib", "profiles"];
/// Names the version the player went back from: it is not put in by itself again.
const STAY: &str = "stay-on-previous.txt";

/// VISE's own program files: the path of each under its folder, and the digest
/// of the version we tested.
pub(super) fn stock() -> Vec<(String, String)> {
    let plugins = VISE_PLUGINS.iter().map(|(name, pin)| (format!("{PLUGINS}{name}"), (*pin).to_owned()));
    std::iter::once((VISE_CORE.0.to_owned(), VISE_CORE.1.to_owned())).chain(plugins).collect()
}

/// Where a stock file can be: in its place, and a plugin also parked.
fn places(name: &str) -> Vec<String> {
    let parked = name.strip_prefix(PLUGINS).map(|file| format!("{PARKED}{file}"));
    std::iter::once(name.to_owned()).chain(parked).collect()
}

/// Whether `name` is in one of the [`ALONG`] folders.
fn goes_along(name: &str) -> bool {
    ALONG.iter().any(|folder| name.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/')))
}

/// Whether the VISE in `dir` is the one an earlier launcher put there, every part that is there,
/// and the player did not go back to it.
pub(super) fn ours_before(dir: &Path) -> bool {
    let old = |name: &str| VISE_BEFORE.iter().find(|(n, _)| *n == name).map(|(_, pin)| *pin);
    let stayed = fs::read_to_string(dir.join(STAY)).is_ok_and(|pin| pin.trim() == VISE_CORE.1);
    !stayed
        && old(VISE_CORE.0).is_some_and(|pin| digest_is(&dir.join(VISE_CORE.0), pin))
        && VISE_PLUGINS.iter().all(|(name, _)| {
            places(&format!("{PLUGINS}{name}")).iter().map(|at| under(dir, at)).filter(|path| path.is_file()).all(|path| old(name).is_some_and(|pin| digest_is(&path, pin)))
        })
}

/// Notes that the player went back from this launcher's version, or (`false`) chose it again.
pub(super) fn stay(dir: &Path, on_previous: bool) {
    let file = dir.join(STAY);
    let done = if on_previous { fs::write(&file, VISE_CORE.1) } else { fs::remove_file(&file) };
    if let Err(e) = done.or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }) {
        tracing::warn!(error = %e, file = %file.display(), "VISE: which version to stay on could not be noted");
    }
}

/// Puts the `kit`'s version of each of the `stock` files in place where
/// another is, on or parked. A plugin the player removed stays removed.
pub(super) fn update(dir: &Path, stamp: &str, kit: &[(String, Vec<u8>)], stock: &[(String, String)]) -> Result<()> {
    let mut files = Vec::new();
    for (name, pin) in stock {
        let bytes = kit.iter().find(|(n, _)| n == name).map(|(_, bytes)| bytes).with_context(|| format!("this launcher carries no {name}"))?;
        ensure!(blake3::hash(bytes).to_hex().as_str() == pin, "the {name} in this launcher is not the version it was tested with");
        for at in places(name) {
            let path = under(dir, &at);
            if path.is_file() && !digest_is(&path, pin) {
                files.push((at, bytes.clone()));
            }
        }
    }
    // Its licence notices belong beside it.
    files.extend(kit.iter().filter(|(name, _)| name.starts_with("notices/") && !under(dir, name).exists()).cloned());
    let other = |(name, bytes): &&(String, Vec<u8>)| goes_along(name) && fs::read(under(dir, name)).map_or(true, |have| have != *bytes);
    files.extend(kit.iter().filter(other).cloned());
    swap(dir, stamp, &files, kit, stock)
}

/// The newest folder of replaced files, where there is one.
pub(super) fn previous(dir: &Path, stock: &[(String, String)]) -> Option<PathBuf> {
    fs::read_dir(dir.join(PREVIOUS)).into_iter().flatten().flatten().map(|e| e.path()).filter(|kept| !kept_in(kept, stock).is_empty()).max()
}

/// The stock files in a folder of replaced ones.
fn kept_in(kept: &Path, stock: &[(String, String)]) -> Vec<String> {
    stock.iter().flat_map(|(name, _)| places(name)).filter(|at| under(kept, at).is_file()).collect()
}

/// The files of the [`ALONG`] folders in a folder of replaced ones.
fn along_in(kept: &Path) -> Vec<String> {
    let files = |folder: &&str| {
        let found = fs::read_dir(under(kept, folder)).into_iter().flatten().flatten().filter(|e| e.path().is_file());
        found.map(|e| format!("{folder}/{}", e.file_name().to_string_lossy())).collect::<Vec<_>>()
    };
    ALONG.iter().flat_map(files).collect()
}

/// Puts the files the last update replaced back. `kit`: the ones this launcher carries.
pub(super) fn put_back(dir: &Path, stamp: &str, kit: &[(String, Vec<u8>)], stock: &[(String, String)]) -> Result<()> {
    let kept = previous(dir, stock).context("no earlier VISE files are kept")?;
    let names: Vec<String> = kept_in(&kept, stock).into_iter().chain(along_in(&kept)).collect();
    let mut files = Vec::new();
    for at in &names {
        let from = under(&kept, at);
        let bytes = fs::read(&from).with_context(|| format!("reading {}", from.display()))?;
        files.push((where_now(dir, at), bytes));
    }
    swap(dir, stamp, &files, kit, stock)?;
    // In their place again: the copies are not needed.
    for at in &names {
        let _ = fs::remove_file(under(&kept, at));
    }
    clear_empty(dir, &kept, stock);
    Ok(())
}

/// Where the file kept as `at` is now: a plugin turned on or off since goes
/// where it is, so that it is not there twice.
fn where_now(dir: &Path, at: &str) -> String {
    let other = match (at.strip_prefix(PARKED), at.strip_prefix(PLUGINS)) {
        (Some(file), _) => format!("{PLUGINS}{file}"),
        (None, Some(file)) => format!("{PARKED}{file}"),
        (None, None) => return at.to_owned(),
    };
    if !under(dir, at).exists() && under(dir, &other).exists() { other } else { at.to_owned() }
}

/// Puts `files` (each its path under `dir` and its bytes) in place, all of
/// them or none. What one replaces is moved to `previous\<stamp>`, but for the
/// launcher's own version, which it carries anyway.
fn swap(dir: &Path, stamp: &str, files: &[(String, Vec<u8>)], kit: &[(String, Vec<u8>)], stock: &[(String, String)]) -> Result<()> {
    let kept = fresh(&dir.join(PREVIOUS), stamp, "");
    let part = |to: &Path| {
        let mut name = to.as_os_str().to_owned();
        name.push(".part");
        PathBuf::from(name)
    };
    // Written beside their places first: a full disk changes nothing.
    let written = files.iter().try_for_each(|(name, bytes)| {
        let to = under(dir, name);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).with_context(|| format!("making {}", parent.display()))?;
        }
        fs::write(part(&to), bytes).with_context(|| format!("writing {}", to.display()))
    });
    let done = written.and_then(|()| {
        let mut moves = Vec::new();
        for (name, _) in files {
            let (to, old) = (under(dir, name), under(&kept, name));
            if to.exists() {
                if let Some(parent) = old.parent() {
                    fs::create_dir_all(parent).with_context(|| format!("making {}", parent.display()))?;
                }
                moves.push((to.clone(), old));
            }
            moves.push((part(&to), to));
        }
        move_all(&moves)
    });
    if done.is_err() {
        for (name, _) in files {
            let _ = fs::remove_file(part(&under(dir, name)));
        }
    } else {
        for (name, pin) in stock {
            for old in places(name).iter().map(|at| under(&kept, at)).filter(|old| digest_is(old, pin)) {
                let _ = fs::remove_file(old);
            }
        }
        for (old, bytes) in kit.iter().filter(|(name, _)| goes_along(name)).map(|(name, bytes)| (under(&kept, name), bytes)) {
            if fs::read(&old).is_ok_and(|have| have == *bytes) {
                let _ = fs::remove_file(old);
            }
        }
    }
    clear_empty(dir, &kept, stock);
    done
}

/// Removes a folder of replaced files, and the one they are all in, where
/// nothing is left in it.
fn clear_empty(dir: &Path, kept: &Path, stock: &[(String, String)]) {
    let along = ALONG.iter().map(|folder| format!("{folder}/x"));
    let names: Vec<String> = stock.iter().flat_map(|(name, _)| places(name)).chain(along).collect();
    tidy(kept, names.iter().map(String::as_str));
    let _ = fs::remove_dir(kept);
    let _ = fs::remove_dir(dir.join(PREVIOUS));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(bytes: &[u8]) -> String {
        blake3::hash(bytes).to_hex().to_string()
    }

    /// A kit of our own and its digests: the real one is not in the repository.
    fn kit() -> (Vec<(String, Vec<u8>)>, Vec<(String, String)>) {
        let files: Vec<(String, Vec<u8>)> = stock().into_iter().map(|(name, _)| (name.clone(), format!("new {name}").into_bytes())).collect();
        let pins = files.iter().map(|(name, bytes)| (name.clone(), pin(bytes))).collect();
        let more = [("vise.ini", "the kit's"), ("profiles/a.json", "the kit's"), ("scripts/lib/ui_kit.luau", "new kit"), ("scripts/lib/more.luau", "new more"), ("notices/VISE.txt", "a licence")];
        (files.into_iter().chain(more.map(|(name, text)| (name.to_owned(), text.as_bytes().to_vec()))).collect(), pins)
    }

    fn put(dir: &Path, name: &str, text: &str) {
        let to = under(dir, name);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(to, text).unwrap();
    }

    fn text(dir: &Path, name: &str) -> Option<String> {
        fs::read_to_string(under(dir, name)).ok()
    }

    const MENU: &str = "plugins/vise-menu.asi";
    const LUAU: &str = "plugins/vise-luau.asi";
    const LUAU_OFF: &str = "plugins/.disabled/vise-luau.asi";

    #[test]
    fn vise_is_updated_and_put_back() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let (kit, stock) = kit();
        put(dir, "vise_core.dll", "old core");
        put(dir, MENU, "old menu");
        put(dir, LUAU_OFF, "old luau");
        put(dir, "plugins/mine.asi", "mine");
        put(dir, "vise.ini", "my settings");
        put(dir, "scripts/mine.luau", "mine");
        put(dir, "scripts/lib/mine.luau", "mine");
        put(dir, "scripts/lib/ui_kit.luau", "old kit");
        assert_eq!(previous(dir, &stock), None);

        update(dir, "2026-12-24_10-00-00", &kit, &stock).unwrap();
        assert_eq!(text(dir, "vise_core.dll").unwrap(), "new vise_core.dll");
        assert_eq!(text(dir, LUAU_OFF).unwrap(), format!("new {LUAU}"), "a parked plugin stays parked");
        assert_eq!(text(dir, LUAU), None);
        // The player's own files stay, and nothing but the notices and what goes along is added.
        assert_eq!((text(dir, "vise.ini").unwrap().as_str(), text(dir, "plugins/mine.asi").unwrap().as_str()), ("my settings", "mine"));
        assert_eq!((text(dir, "scripts/mine.luau").unwrap().as_str(), text(dir, "scripts/lib/mine.luau").unwrap().as_str()), ("mine", "mine"));
        assert!(text(dir, "profiles/a.json").is_some() && text(dir, "notices/VISE.txt").is_some());
        assert_eq!((text(dir, "scripts/lib/ui_kit.luau").unwrap().as_str(), text(dir, "scripts/lib/more.luau").unwrap().as_str()), ("new kit", "new more"));
        let kept = previous(dir, &stock).unwrap();
        assert_eq!((text(&kept, "vise_core.dll").unwrap().as_str(), text(&kept, MENU).unwrap().as_str()), ("old core", "old menu"));

        // Back, with the menu turned off in between: it comes back off.
        fs::rename(under(dir, MENU), under(dir, "plugins/.disabled/vise-menu.asi")).unwrap();
        put_back(dir, "2026-12-24_10-05-00", &kit, &stock).unwrap();
        assert_eq!((text(dir, "vise_core.dll").unwrap().as_str(), text(dir, "scripts/lib/ui_kit.luau").unwrap().as_str()), ("old core", "old kit"));
        assert_eq!(text(dir, "plugins/.disabled/vise-menu.asi").unwrap(), "old menu");
        assert_eq!((text(dir, MENU), text(dir, LUAU_OFF).unwrap().as_str()), (None, "old luau"));
        assert!(!dir.join(PREVIOUS).exists(), "the launcher's own version is not kept twice");
        assert!(put_back(dir, "2026-12-24_10-06-00", &kit, &stock).is_err());
    }

    #[test]
    fn a_kit_that_is_not_the_tested_version_changes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let (mut files, stock) = kit();
        put(dir, "vise_core.dll", "old core");
        files[1].1 = b"another".to_vec();
        assert!(update(dir, "a", &files, &stock).is_err());
        files.remove(1);
        assert!(update(dir, "a", &files, &stock).is_err());
        assert_eq!(text(dir, "vise_core.dll").unwrap(), "old core");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    }

    /// Only what an earlier launcher put there goes on by itself, and not once the player went back.
    #[test]
    fn another_version_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        assert!(!ours_before(dir));
        put(dir, "vise_core.dll", "the player's own");
        assert!(!ours_before(dir));
        assert!(VISE_BEFORE.iter().all(|(name, pin)| stock().iter().any(|(n, new)| n.ends_with(name) && new != pin)));
        stay(dir, true);
        assert_eq!(text(dir, STAY).unwrap(), VISE_CORE.1);
        stay(dir, false);
        stay(dir, false);
        assert_eq!(text(dir, STAY), None);
    }

    /// The real earlier version, where a folder with it is named: `MUD_VISE_BEFORE_DIR`.
    #[test]
    #[ignore = "needs the earlier VISE"]
    fn the_earlier_version_is_known() {
        let from = PathBuf::from(std::env::var_os("MUD_VISE_BEFORE_DIR").expect("MUD_VISE_BEFORE_DIR"));
        let root = tempfile::tempdir().unwrap();
        for name in ["vise_core.dll", MENU, LUAU] {
            let to = under(root.path(), name);
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::copy(under(&from, name), to).unwrap();
        }
        assert!(ours_before(root.path()));
        fs::rename(under(root.path(), LUAU), under(root.path(), "plugins/luau-elsewhere.txt")).unwrap();
        assert!(ours_before(root.path()), "a removed plugin does not count");
        stay(root.path(), true);
        assert!(!ours_before(root.path()));
        stay(root.path(), false);
        put(root.path(), MENU, "the player's own");
        assert!(!ours_before(root.path()));
    }

    /// The digests of a VISE folder, for `vise_pins.rs`: `MUD_VISE_PACK_DIR`.
    #[test]
    #[ignore = "prints the pins of a new VISE"]
    fn the_pins_of_a_folder() {
        let dir = PathBuf::from(std::env::var_os("MUD_VISE_PACK_DIR").expect("MUD_VISE_PACK_DIR"));
        for (name, _) in stock() {
            println!("{name} {}", pin(&fs::read(under(&dir, &name)).unwrap()));
        }
    }

    /// A plugin the player took out is not brought back.
    #[test]
    fn a_removed_plugin_stays_removed() {
        let root = tempfile::tempdir().unwrap();
        let (kit, stock) = kit();
        put(root.path(), "vise_core.dll", "old core");
        update(root.path(), "a", &kit, &stock).unwrap();
        assert!(!root.path().join("plugins").exists());
    }
}
