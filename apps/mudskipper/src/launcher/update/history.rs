//! An earlier version put back (2026-12-22): a way out where an update turns
//! out worse on somebody's PC.
//!
//! From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later),
//! `launcher/src-tauri/src/updater/history.rs`, written anew on this
//! launcher's updater: only finished releases older than this one with a
//! checksum list are offered, newest first; which one it is is looked up
//! again when it is installed; nothing goes further back than the first
//! version that can use what this one keeps ([`FIRST`]).
//!
//! It is put in place as an update is: downloaded from GitHub alone, checked
//! against its `SHA256SUMS.txt` (and its signature where this launcher has
//! one), and the launcher there now stays beside it as `.old`. The saves are
//! not touched. The settings files are copied beside themselves first
//! (`launcher.txt.2.1.3`), as an older launcher drops the settings it does
//! not know. The older launcher offers the newer version again; nothing is
//! installed without the player's Yes.
//!
//! The window's part is Settings > Launcher > Earlier version
//! (`window::earlier_pressed`): the versions one at a time with their notes,
//! each with the question.

use super::*;

/// The first version that can be put back: the first public one, and the
/// first that looks for the NVIDIA engine's saves where they are now
/// (`legacy::migrate`). An earlier one would start without them.
const FIRST: &str = "1.4.2";
/// The launcher's settings files in its folder under `%LOCALAPPDATA%`.
const SETTINGS: [&str; 2] = ["launcher.txt", "overlay.txt"];

/// What is known of the earlier versions.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::launcher) enum Earlier {
    #[default]
    NotAsked,
    Looking,
    /// Newest first; none where there is nothing older.
    Known(Vec<Release>),
    Failed,
}

static EARLIER: Mutex<Earlier> = Mutex::new(Earlier::NotAsked);

pub(in crate::launcher) fn earlier() -> Earlier {
    EARLIER.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Asks GitHub for the earlier versions on a thread of its own, unless that is
/// under way or known; `window` paints again when they are here.
pub(in crate::launcher) fn look(window: HWND) {
    {
        let mut now = EARLIER.lock().unwrap_or_else(|e| e.into_inner());
        if !LIVE || matches!(*now, Earlier::Looking | Earlier::Known(_)) {
            return;
        }
        *now = Earlier::Looking;
    }
    let target = window as usize;
    std::thread::spawn(move || {
        let found = match releases_of(100) {
            Ok(list) => Earlier::Known(older(&list, CURRENT)),
            Err(e) => {
                tracing::info!(error = %format!("{e:#}"), "updates: the earlier versions could not be listed");
                Earlier::Failed
            }
        };
        *EARLIER.lock().unwrap_or_else(|e| e.into_inner()) = found;
        // SAFETY: a message to our window (gone: not delivered).
        unsafe { PostMessageW(target as HWND, crate::launcher::window::REFRESH, 0, 0) };
    });
}

/// Puts the earlier version `release` in this program's place, as
/// [`install_soon`] does a newer one: the window hears of it the same way.
/// The player said Yes first.
pub(in crate::launcher) fn install_soon(window: HWND, release: Release) {
    let before = match seen() {
        Seen::Checking | Seen::Downloading => Seen::NotYet,
        seen => seen,
    };
    install_with(window, release, before, false, install);
}

/// Whether `version` may be put in the place of `current`.
fn allowed_back(version: &Version, current: &Version) -> bool {
    version.pre.is_empty() && Version::parse(FIRST).is_some_and(|first| *version >= first) && version < current
}

/// The releases of `list` that can be put in the place of `current`, newest
/// first, each once.
fn older(list: &json::Json, current: &str) -> Vec<Release> {
    let Some(current) = Version::parse(current) else { return Vec::new() };
    let mut found: Vec<(Version, Release)> = Vec::new();
    for (version, release) in list.items().iter().filter_map(published) {
        if !release.test_build && release.checkable() && allowed_back(&version, &current) && !found.iter().any(|(v, _)| *v == version) {
            found.push((version, release));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, release)| release).collect()
}

fn install(release: &Release, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
    let me = own_place()?;
    // (The list may be old, or a release withdrawn since.)
    let now = older(&releases_of(100)?, CURRENT).into_iter().find(|r| r.version == release.version);
    let release = now.with_context(|| format!("version {} is not offered any more; nothing was changed", release.version))?;
    install_at(&me, CURRENT, &release, crate::launcher::home().ok().as_deref(), progress)
}

/// [`install`] over the launcher `me` of version `current`, whose settings
/// are in `home`.
fn install_at(me: &Path, current: &str, release: &Release, home: Option<&Path>, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
    let allowed = matches!((Version::parse(&release.version), Version::parse(current)), (Some(v), Some(c)) if allowed_back(&v, &c));
    ensure!(allowed, "{} is not an earlier version than {current} that can be put back (from {FIRST} on); nothing was changed", release.version);
    ensure!(!trial_blocks(release, trial_override()), "a trial is active: public release {} is not installed over it; nothing was changed", release.version);
    if let Some(home) = home {
        keep_settings(home, current)?;
    }
    put_in_place(me, release, progress)
}

/// The settings files in `home` copied beside themselves, named for the
/// version `current` that wrote them.
fn keep_settings(home: &Path, current: &str) -> Result<()> {
    for name in SETTINGS {
        let file = home.join(name);
        if file.is_file() {
            let bytes = std::fs::read(&file).with_context(|| format!("reading {name} to keep a copy of it; nothing was changed"))?;
            kept_beside(&file, current, &bytes).with_context(|| format!("keeping a copy of {name}; nothing was changed"))?;
        }
    }
    Ok(())
}

/// `bytes` in a new file beside `file`, named for the version `current`
/// (`launcher.txt.2.1.3`), or with a number after it where a file of that
/// name is there from an earlier time (`launcher.txt.2.1.3-2`): a copy kept
/// before is never written over (the review of 2026-12-22; `fs::copy`
/// replaced it). One that holds the same bytes already is the copy.
fn kept_beside(file: &Path, current: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    for n in 1..=99u32 {
        let to = with_suffix(file, &if n == 1 { format!(".{current}") } else { format!(".{current}-{n}") });
        if std::fs::read(&to).is_ok_and(|there| there == bytes) {
            return Ok(to);
        }
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&to) {
            Ok(mut made) => {
                std::io::Write::write_all(&mut made, bytes)?;
                made.sync_all()?;
                return Ok(to);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "ninety-nine copies of it are kept already"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, draft: bool, prerelease: bool, assets: &[&str]) -> String {
        let assets: Vec<String> = assets
            .iter()
            .map(|n| format!(r#"{{"name":"{n}","size":7,"browser_download_url":"https://github.com/o/r/releases/download/{tag}/{n}"}}"#))
            .collect();
        format!(r#"{{"tag_name":"{tag}","draft":{draft},"prerelease":{prerelease},"html_url":"https://github.com/o/r/releases/tag/{tag}","body":"","assets":[{}]}}"#, assets.join(","))
    }

    const WHOLE: [&str; 2] = ["mudskipper.exe", "SHA256SUMS.txt"];

    /// vodka's `history_excludes_incomplete_drafts_and_duplicates_and_sorts_numerically`.
    #[test]
    fn only_finished_older_versions_that_can_be_checked_are_offered() {
        let list = [
            release("v2.1.3", false, false, &WHOLE),
            release("v2.1.2", false, false, &WHOLE),
            release("v1.5.4", false, false, &WHOLE),
            release("v2.1.2", false, false, &WHOLE),
            release("v2.1.10", false, false, &WHOLE),
            release("v2.1.1", true, false, &WHOLE),
            release("v2.1.0", false, true, &WHOLE),
            release("v2.0.0-rc.1", false, false, &WHOLE),
            release("v2.0.0", false, false, &["mudskipper.exe"]),
            release("v1.9.0", false, false, &["SHA256SUMS.txt"]),
            release("v1.4.2", false, false, &WHOLE),
            release("v1.4.1", false, false, &WHOLE),
            release("screenshots", false, false, &WHOLE),
        ];
        let list = json::parse(&format!("[{}]", list.join(","))).unwrap();
        let versions = |current: &str| older(&list, current).into_iter().map(|r| r.version).collect::<Vec<_>>();
        assert_eq!(versions("2.1.3"), ["2.1.2", "1.5.4", "1.4.2"]);
        assert_eq!(versions("2.2.0"), ["2.1.10", "2.1.3", "2.1.2", "1.5.4", "1.4.2"], "10 after 3");
        // A test build goes back to the release before it.
        assert_eq!(versions("2.1.3-rc.1")[0], "2.1.2");
        assert!(versions("1.4.2").is_empty() && versions("junk").is_empty());
    }

    #[test]
    fn nothing_but_an_earlier_version_is_put_back() {
        let of = |tag: &str| published(&json::parse(&release(tag, false, false, &WHOLE)).unwrap()).unwrap().1;
        let dir = tempfile::tempdir().unwrap();
        let me = dir.path().join("mudskipper.exe");
        std::fs::write(&me, b"this one").unwrap();
        for tag in ["v2.1.3", "v2.2.0", "v1.4.1", "v2.1.2-rc.1"] {
            // (Refused before anything is asked of GitHub.)
            let refused = install_at(&me, "2.1.3", &of(tag), Some(dir.path()), &mut |_, _| panic!("downloaded")).unwrap_err();
            assert!(refused.to_string().contains("nothing was changed"), "{refused}");
        }
        assert_eq!(std::fs::read(&me).unwrap(), b"this one");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn the_settings_are_kept_beside_themselves() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("launcher.txt"), "exe=C:\\g\n").unwrap();
        keep_settings(home.path(), "2.1.3").unwrap();
        assert_eq!(std::fs::read_to_string(home.path().join("launcher.txt.2.1.3")).unwrap(), "exe=C:\\g\n");
        assert!(home.path().join("launcher.txt").is_file() && !home.path().join("overlay.txt.2.1.3").exists());
        // Gone back a second time from the same version: the first copy is
        // not written over (the review of 2026-12-22), the new one is beside it.
        std::fs::write(home.path().join("launcher.txt"), "exe=D:\\other\n").unwrap();
        keep_settings(home.path(), "2.1.3").unwrap();
        assert_eq!(std::fs::read_to_string(home.path().join("launcher.txt.2.1.3")).unwrap(), "exe=C:\\g\n");
        assert_eq!(std::fs::read_to_string(home.path().join("launcher.txt.2.1.3-2")).unwrap(), "exe=D:\\other\n");
        // The same settings again: the copy that is there is the copy.
        keep_settings(home.path(), "2.1.3").unwrap();
        assert!(!home.path().join("launcher.txt.2.1.3-3").exists());
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 3);
    }
}
