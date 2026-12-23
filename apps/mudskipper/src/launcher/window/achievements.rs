//! The achievements' card on Home, at the extras' right end above PLAY
//! (2026-12-22, the owner: "take ideas from its Home-screen trophies summary
//! beside Play (count, score, percentage) for a Mudskipper-style start-screen
//! summary"; "its" is LARP More Better's launcher, v0.8.1, GPL-3.0-or-later,
//! `gui/achievements_view.rs` `paint_home_trophy_pill`), and what it and the
//! Achievements page (`page_achievements`) are filled from. The look, the
//! words and the code here are ours.
//!
//! This file reads and counts; `page_home` draws the card.
//!
//! **What there is to read.** The NVIDIA engine keeps what the game reports
//! of its achievements while it plays, in two files in the title's data
//! folder: `achievements.txt` (a number and a percentage each, from LarpCity
//! #3313) and, since 2026-12-22, `achievements-seen.txt`, which also says
//! whether one was already complete when it was first seen or when it
//! unlocked. `mudskipper_menu::achievements` reads both, for the game and for
//! here. The AMD engine keeps nothing.
//!
//! **What the card says.**
//!
//! - How many of the game's achievements are complete, their score and their
//!   share, as "recorded on this PC". The total and the scores are from the
//!   table in `mudskipper_menu::achievements`, ported from LARP More Better
//!   (credited there and in CREDITS.md). (Until that table came, the same
//!   day, the card said two counts alone.)
//! - It is not an account of everything the player has earned: what was
//!   earned on the AMD engine or on another PC is not in it unless the game
//!   reports it again. So the card's words say whose record it is.
//! - No file, an empty one, one that cannot be read, one too large or one
//!   with no line understood: "Nothing recorded yet", quietly.
//! - The AMD engine plays: that it records none.
//!
//! **Only ever read.** Nothing here writes, mends, moves or removes a file
//! (`the_store_is_only_ever_read`), so nothing here can mark an achievement
//! as earned.
//!
//! Read off the window's thread, once as the window opens, after each Play
//! and as the page is opened; the card and the page draw what was read.

use std::path::Path;
use std::sync::{Arc, Mutex};

use mudskipper_core::i18n::{format as tf, text as t};
use mudskipper_menu::achievements::{self as shared, Store, Totals};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use super::super::choices::Choices;

/// What the NVIDIA engine's data folder `data` has recorded: the store of
/// the title written last (two titles' are never added together), or `None`
/// where there is none to read or it holds nothing above 0 %.
pub(super) fn recorded(data: &Path) -> Option<Store> {
    let store = shared::read(&shared::newest(data)?).store;
    (!store.is_empty()).then_some(store)
}

/// What the card says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shown {
    /// Not looked yet (the window is opening): the title alone.
    NotYet,
    /// The AMD engine plays the next run: it records none.
    NotRecorded,
    /// The NVIDIA engine plays and nothing is recorded.
    Nothing,
    /// The NVIDIA engine plays: what its store adds up to.
    Counts(Totals),
}

impl Shown {
    /// The card for the engine that plays (`nvidia`: the NVIDIA engine) and
    /// what the last look found (`None` before the first; then the store, if
    /// any). The AMD engine's card never shows the NVIDIA engine's count:
    /// each engine has its own saves.
    pub(super) fn of(nvidia: bool, looked: Option<Option<Totals>>) -> Shown {
        match (nvidia, looked) {
            (false, _) => Shown::NotRecorded,
            (true, None) => Shown::NotYet,
            (true, Some(None)) => Shown::Nothing,
            (true, Some(Some(sums))) => Shown::Counts(sums),
        }
    }

    /// The card's words beside its title and under it. A count always has
    /// "recorded on this PC" beside the title: the numbers are this PC's
    /// record, not all the player has earned.
    pub(super) fn words(self) -> (Option<&'static str>, String) {
        match self {
            Shown::NotYet => (None, String::new()),
            Shown::NotRecorded => (None, t("launcher.home.achievements.amd").to_owned()),
            Shown::Nothing => (None, t("launcher.home.achievements.none").to_owned()),
            Shown::Counts(sums) => {
                let said = tf("achievements.summary", &[&sums.complete, &sums.total, &sums.score]);
                (Some(t("launcher.home.achievements.where")), format!("{said}  \u{b7}  {}%", sums.percent()))
            }
        }
    }
}

/// What the last look found: `None` before the first, then the store, if
/// any.
static LOOKED: Mutex<Option<Option<Arc<Store>>>> = Mutex::new(None);

/// The card for the choices `c`, as last read. Safe in `draw`: no file is
/// touched here.
pub(super) fn shown(c: &Choices) -> Shown {
    let looked = LOOKED.lock().unwrap_or_else(|e| e.into_inner());
    Shown::of(super::super::cmac::chosen(c), looked.as_ref().map(|found| found.as_deref().map(shared::totals)))
}

/// The store as last read, an empty one where there is none. Safe in `draw`.
/// (No player's store is read in tests: the pictures show the sample.)
pub(super) fn store() -> Arc<Store> {
    #[cfg(test)]
    return Arc::new(shared::sample());
    #[cfg(not(test))]
    LOOKED.lock().unwrap_or_else(|e| e.into_inner()).clone().flatten().unwrap_or_default()
}

/// Reads the NVIDIA engine's store off the window's thread, then paints.
/// The engine's data folder is where the launcher puts it for every Play
/// (`cmac::cmac_env`'s `CMAC_DATA_DIR`): `cmac\data` in the launcher's own
/// folder.
pub(super) fn look(window: HWND) {
    let target = window as usize;
    std::thread::spawn(move || {
        let found = super::super::home().ok().and_then(|home| recorded(&home.join("cmac").join("data"))).map(Arc::new);
        *LOOKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
        // SAFETY: a message to our window (gone: not delivered).
        unsafe { PostMessageW(target as HWND, super::REFRESH, 0, 0) };
    });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use mudskipper_menu::achievements::{How, PLAIN};

    use super::*;

    /// The older file as the engine writes it: its comment line, then a
    /// number, a tab and a percentage on each line. (Made up here: no
    /// player's file.)
    fn written(lines: &[(u32, u8)]) -> String {
        let mut text = String::from("# cmac achievement progress: <id>\\t<percent>, the highest the title reported\n");
        for (id, percent) in lines {
            text.push_str(&format!("{id}\t{percent}\n"));
        }
        text
    }

    /// A title's folder `name` in a data folder, with `bytes` as its older
    /// file.
    fn title(data: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let dir = data.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(PLAIN);
        std::fs::write(&file, bytes).unwrap();
        file
    }

    /// How many are complete and how many under way.
    fn counts(data: &Path) -> Option<(u32, u32)> {
        recorded(data).map(|s| shared::totals(&s)).map(|t| (t.complete, t.started))
    }

    #[test]
    fn no_file_an_empty_one_and_a_damaged_one_are_nothing_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("cmac").join("data");
        assert_eq!(recorded(&data), None, "no data folder");
        std::fs::create_dir_all(data.join("0A1B2C3D")).unwrap();
        assert_eq!(recorded(&data), None, "a title with no store");
        let file = title(&data, "0A1B2C3D", b"");
        for (bytes, what) in [
            (&b""[..], "an empty store"),
            (written(&[]).as_bytes(), "its comment line alone"),
            (written(&[(4, 0)]).as_bytes(), "nothing above 0 %"),
            (&[0u8, 159, 146, 150, 255, 13, 10, 0, 1, 2], "not text"),
            (&b"what\tis this\n1\t2\t3\n"[..], "no line understood"),
        ] {
            std::fs::write(&file, bytes).unwrap();
            assert_eq!(recorded(&data), None, "{what}");
        }
        // A folder of the store's name is no store.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(recorded(&data), None);
        std::fs::remove_dir(&file).unwrap();
        // And a good one counts.
        std::fs::write(&file, written(&[(1, 100), (9, 30), (12, 100), (20, 100), (31, 5)])).unwrap();
        // (9, 31 and the crown, which three complete ones bring under way.)
        assert_eq!(counts(&data), Some((3, 3)));
        // One far too large is not read.
        std::fs::write(&file, "1\t100\n".repeat(1 << 20)).unwrap();
        assert_eq!(recorded(&data), None, "6 MB");
    }

    /// The older file alone: what is complete in it was so before anything
    /// here first saw it, and no time is claimed. With the engine's own store
    /// beside it, its times.
    #[test]
    fn a_time_is_shown_only_where_the_engine_saw_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = title(dir.path(), "0A1B2C3D", written(&[(1, 100), (2, 60)]).as_bytes());
        let old = recorded(dir.path()).unwrap();
        assert_eq!((old.of(1).how, old.of(2).how), (How::Before, How::Open));
        shared::write(file.parent().unwrap(), &shared::sample()).unwrap();
        let new = recorded(dir.path()).unwrap();
        assert!(matches!(new.of(37).how, How::Unlocked(_)));
        assert_eq!((new.of(1).how, new.of(2).how), (How::Before, How::Before), "the higher of the two files");
    }

    /// With two titles' stores the one written last is shown, never their
    /// sum; a title's other files are not looked at.
    #[test]
    fn the_store_written_last_is_the_one_counted() {
        let dir = tempfile::tempdir().unwrap();
        let day = std::time::Duration::from_secs(86_400);
        let now = std::time::SystemTime::now();
        let set = |file: &Path, at: std::time::SystemTime| std::fs::File::options().write(true).open(file).unwrap().set_modified(at).unwrap();
        let old = title(dir.path(), "0A1B2C3D", written(&[(1, 100), (2, 100), (3, 40)]).as_bytes());
        let new = title(dir.path(), "4E5F6A7B", written(&[(1, 100), (8, 12)]).as_bytes());
        std::fs::write(dir.path().join("4E5F6A7B").join("settings.ini"), "[picture]\n").unwrap();
        std::fs::write(dir.path().join("not-a-title.txt"), written(&[(5, 100)])).unwrap();
        set(&old, now - 2 * day);
        set(&new, now - day);
        assert_eq!(counts(dir.path()), Some((1, 2)));
        set(&old, now);
        assert_eq!(counts(dir.path()), Some((2, 2)));
        // The newest one damaged: nothing recorded. The other game's count
        // is not shown in its place.
        std::fs::write(&new, "no line understood\n").unwrap();
        set(&new, now + day);
        assert_eq!(recorded(dir.path()), None);
    }

    /// Every folder under `dir`, and every file with its bytes and the time
    /// it was written (asked of the file itself: a folder's list can be a
    /// moment behind), sorted.
    fn everything(dir: &Path) -> Vec<(PathBuf, Option<(Vec<u8>, std::time::SystemTime)>)> {
        let mut all = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                all.push((path.clone(), None));
                all.extend(everything(&path));
            } else {
                let written = std::fs::metadata(&path).unwrap().modified().unwrap();
                all.push((path.clone(), Some((std::fs::read(&path).unwrap(), written))));
            }
        }
        all.sort();
        all
    }

    /// Reading leaves the data folder as it was, to the byte and the time:
    /// no store is made where there is none, a damaged one is not mended,
    /// and no achievement is marked as earned. The code of the card and of
    /// the page has no call that could.
    #[test]
    fn the_store_is_only_ever_read() {
        let dir = tempfile::tempdir().unwrap();
        title(dir.path(), "4E5F6A7B", b"damaged\tline\n7\t100\textra\n");
        std::fs::write(dir.path().join("4E5F6A7B").join(shared::FILE), "mudskipper-achievements 1\ntorn").unwrap();
        std::fs::create_dir_all(dir.path().join("8C9D0E1F")).unwrap();
        let before = everything(dir.path());
        for _ in 0..3 {
            assert_eq!(recorded(dir.path()), None);
        }
        assert_eq!(everything(dir.path()), before, "nothing made, nothing mended");
        // (Written after the damaged one: the newer of the two.)
        let good = title(dir.path(), "0A1B2C3D", written(&[(1, 100), (2, 60)]).as_bytes());
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(&good).unwrap().set_modified(later).unwrap();
        let before = everything(dir.path());
        for _ in 0..3 {
            assert_eq!(counts(dir.path()), Some((1, 2)));
        }
        assert_eq!(everything(dir.path()), before, "nothing changed");

        for source in [include_str!("achievements.rs"), include_str!("page_achievements.rs")] {
            let (code, _) = source.split_once("mod tests").unwrap_or((source, ""));
            let code: String = code.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
            for writes in ["shared::write", "std::fs", "OpenOptions", ".write(", "rename", "Command"] {
                assert!(!code.contains(writes), "the code holds {writes:?}");
            }
        }
    }

    #[test]
    fn the_card_says_which_engine_and_what_was_found() {
        let sums = Totals { complete: 12, total: 54, started: 5, score: 140, score_total: 1000 };
        // The AMD engine: that it records none, whatever the NVIDIA engine's store holds.
        for looked in [None, Some(None), Some(Some(sums))] {
            assert_eq!(Shown::of(false, looked), Shown::NotRecorded);
        }
        assert_eq!(Shown::of(true, None), Shown::NotYet);
        assert_eq!(Shown::of(true, Some(None)), Shown::Nothing);
        assert_eq!(Shown::of(true, Some(Some(sums))), Shown::Counts(sums));

        assert_eq!(Shown::NotYet.words(), (None, String::new()));
        assert_eq!(Shown::NotRecorded.words(), (None, "Not recorded on the AMD engine".to_owned()));
        assert_eq!(Shown::Nothing.words(), (None, "Nothing recorded yet".to_owned()));
        let said = "12 of 54  \u{b7}  140 G  \u{b7}  22%";
        assert_eq!(Shown::Counts(sums).words(), (Some("recorded on this PC"), said.to_owned()), "whose record it is, always");
    }

    /// The texts of the card, the page and the game's list are in all nine
    /// languages, each with the places its numbers go to; so are a name and a
    /// description for every achievement of the table.
    #[test]
    fn every_language_has_the_texts() {
        use mudskipper_core::i18n;
        let tags: Vec<&str> = i18n::languages().map(|(tag, _)| tag).collect();
        assert_eq!(tags.len(), 9);
        let ours = |key: &str| ["achievements.", "launcher.home.achievements.", "launcher.achievements.", "launcher.nav.achievements", "menu.tool.achievements."].iter().any(|p| key.starts_with(p));
        let english = i18n::messages("en").expect("a catalog");
        let keys: Vec<(&str, &str)> = english.iter().filter(|(k, _)| ours(k)).copied().collect();
        assert!(keys.len() > 50, "{}", keys.len());
        for tag in tags {
            let messages = i18n::messages(tag).expect("a catalog");
            let find = |key: &str| messages.iter().find(|(k, _)| *k == key).map(|(_, text)| *text).unwrap_or_else(|| panic!("{tag}: no text for {key}"));
            for (key, text) in &keys {
                let said = find(key);
                assert!(!said.trim().is_empty(), "{tag}: {key} is empty");
                for place in ["{0}", "{1}", "{2}", "{3}"] {
                    assert_eq!(said.contains(place), text.contains(place), "{tag}: {key}: {said}");
                }
            }
            for id in shared::TABLE.iter().map(|e| e.id).chain([shared::CROWN]) {
                for part in ["name", "about"] {
                    assert!(find(&format!("achievement.{id}.{part}")).len() > 3, "{tag}: {id} {part}");
                }
            }
        }
    }
}
