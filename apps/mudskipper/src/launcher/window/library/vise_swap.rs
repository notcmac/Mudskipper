//! VISE's own program files changed for the version this launcher carries, and
//! back again (2026-12-24). The kit is put in place only where VISE's runtime
//! is missing (`library::vise_kit`), so a folder with an older one kept it for
//! good. Only when the player asks: they may have put another version there.
//!
//! The idea is the Jinx launcher's (`9cd1ceb`, see CREDITS.md); the code is
//! Mudskipper's own. Nothing is downloaded: the files are the ones in this
//! program, and one that is not the version we tested (`vise_pins.rs`) is
//! refused. `vise.ini`, the menu's settings, the profiles, the scripts and the
//! player's own plugins are never touched. What is replaced is kept in the
//! VISE folder's `previous\<date and time>`, which is the way back.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::{VISE_CORE, VISE_PLUGINS, digest_is, fresh, move_all, tidy, under};

const PREVIOUS: &str = "previous";
const PLUGINS: &str = "plugins/";
const PARKED: &str = "plugins/.disabled/";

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
    swap(dir, stamp, &files, stock)
}

/// The newest folder of replaced files, where there is one.
pub(super) fn previous(dir: &Path, stock: &[(String, String)]) -> Option<PathBuf> {
    fs::read_dir(dir.join(PREVIOUS)).into_iter().flatten().flatten().map(|e| e.path()).filter(|kept| !kept_in(kept, stock).is_empty()).max()
}

/// The stock files in a folder of replaced ones.
fn kept_in(kept: &Path, stock: &[(String, String)]) -> Vec<String> {
    stock.iter().flat_map(|(name, _)| places(name)).filter(|at| under(kept, at).is_file()).collect()
}

/// Puts the files the last update replaced back.
pub(super) fn put_back(dir: &Path, stamp: &str, stock: &[(String, String)]) -> Result<()> {
    let kept = previous(dir, stock).context("no earlier VISE files are kept")?;
    let names = kept_in(&kept, stock);
    let mut files = Vec::new();
    for at in &names {
        let from = under(&kept, at);
        let bytes = fs::read(&from).with_context(|| format!("reading {}", from.display()))?;
        files.push((where_now(dir, at), bytes));
    }
    swap(dir, stamp, &files, stock)?;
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
fn swap(dir: &Path, stamp: &str, files: &[(String, Vec<u8>)], stock: &[(String, String)]) -> Result<()> {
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
    }
    clear_empty(dir, &kept, stock);
    done
}

/// Removes a folder of replaced files, and the one they are all in, where
/// nothing is left in it.
fn clear_empty(dir: &Path, kept: &Path, stock: &[(String, String)]) {
    let names: Vec<String> = stock.iter().flat_map(|(name, _)| places(name)).collect();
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
        let more = [("vise.ini", "the kit's"), ("profiles/a.json", "the kit's"), ("notices/VISE.txt", "a licence")];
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
        assert_eq!(previous(dir, &stock), None);

        update(dir, "2026-12-24_10-00-00", &kit, &stock).unwrap();
        assert_eq!(text(dir, "vise_core.dll").unwrap(), "new vise_core.dll");
        assert_eq!(text(dir, LUAU_OFF).unwrap(), format!("new {LUAU}"), "a parked plugin stays parked");
        assert_eq!(text(dir, LUAU), None);
        // The player's own files stay, and nothing but the notices is added.
        assert_eq!((text(dir, "vise.ini").unwrap().as_str(), text(dir, "plugins/mine.asi").unwrap().as_str()), ("my settings", "mine"));
        assert!(text(dir, "profiles/a.json").is_none() && text(dir, "notices/VISE.txt").is_some());
        let kept = previous(dir, &stock).unwrap();
        assert_eq!((text(&kept, "vise_core.dll").unwrap().as_str(), text(&kept, MENU).unwrap().as_str()), ("old core", "old menu"));

        // Back, with the menu turned off in between: it comes back off.
        fs::rename(under(dir, MENU), under(dir, "plugins/.disabled/vise-menu.asi")).unwrap();
        put_back(dir, "2026-12-24_10-05-00", &stock).unwrap();
        assert_eq!(text(dir, "vise_core.dll").unwrap(), "old core");
        assert_eq!(text(dir, "plugins/.disabled/vise-menu.asi").unwrap(), "old menu");
        assert_eq!((text(dir, MENU), text(dir, LUAU_OFF).unwrap().as_str()), (None, "old luau"));
        assert!(!dir.join(PREVIOUS).exists(), "the launcher's own version is not kept twice");
        assert!(put_back(dir, "2026-12-24_10-06-00", &stock).is_err());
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
