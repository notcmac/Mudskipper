//! When the first-run setup runs, and where it goes on (2026-12-22).
//!
//! "The first time ever" is decided by a file the setup writes itself
//! ([`FILE`], in the launcher's folder), never by guessing from what else is
//! there. The rules, all in [`start`]:
//!
//! - No marker and no settings kept: a new PC. The setup opens, and the
//!   marker says "under way" from the first moment, so a launcher closed on
//!   the first screen opens there again.
//! - "Under way": the setup opens at the step it was left at.
//! - "Done" or "offered": nothing.
//! - No marker, but settings kept by a launcher before this one: a player who
//!   knows the launcher. They are offered the setup once, on Home, and never
//!   made to go through it.
//!
//! Written whole or not at all (a new file moved over the old one): a PC that
//! loses its power half way does not lose the step.

use std::path::Path;

use super::Step;

/// The marker's file. A later setup that has to be gone through again by
/// everyone would take another name.
pub(super) const FILE: &str = "setup-v1.txt";

/// What the marker says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kept {
    /// Begun and not finished: the step it is at, and the furthest it was.
    UnderWay { step: Step, far: Step },
    /// Finished.
    Done,
    /// Offered to a player who had settings before; not run.
    Offered,
}

/// What the launcher does as it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Start {
    /// The setup, at `step`.
    Setup { step: Step, far: Step },
    /// The one offer, on Home.
    Offer,
    Nothing,
}

/// The marker's text for `kept`.
pub(super) fn text(kept: Kept) -> String {
    match kept {
        // (By the steps' names: a step added later moves none of them.)
        Kept::UnderWay { step, far } => format!("state=under-way\nstep={}\nfar={}\n", step.id(), far.id()),
        Kept::Done => "state=done\n".to_owned(),
        Kept::Offered => "state=offered\n".to_owned(),
    }
}

/// What the marker's `text` says; `None` where it is no marker.
pub(super) fn parse(text: &str) -> Option<Kept> {
    let get = |key: &str| text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim()));
    match get("state")? {
        "done" => Some(Kept::Done),
        "offered" => Some(Kept::Offered),
        "under-way" => {
            // (A step this launcher does not know: from the start again.)
            let step = get("step").and_then(Step::of).unwrap_or(Step::ALL[0]);
            let far = get("far").and_then(Step::of).unwrap_or(step);
            Some(Kept::UnderWay { step, far: if far.index() < step.index() { step } else { far } })
        }
        _ => None,
    }
}

/// What to do at a start with the marker's text (`None`: no file) and
/// whether the launcher kept settings before (`settings`). A marker that
/// cannot be read counts as none.
pub(super) fn start(marker: Option<&str>, settings: bool) -> Start {
    match marker.and_then(parse) {
        Some(Kept::UnderWay { step, far }) => Start::Setup { step, far },
        Some(Kept::Done | Kept::Offered) => Start::Nothing,
        None if settings => Start::Offer,
        None => Start::Setup { step: Step::ALL[0], far: Step::ALL[0] },
    }
}

/// What only a launcher that was used leaves in its folder: its settings, the
/// profile in use and Custom's settings, Ready Check seen, the first Play's
/// note, a session played, a check's fixes declined. None of them is written
/// as the launcher starts (before [`start`] is asked), and none by the
/// installer.
const USED: [&str; 8] =
    ["launcher.txt", "overlay.txt", "profile-in-use.txt", "custom.mudprofile", "ready-check-v2.txt", "first-run-warned.txt", "sessions.txt", "checks-declined.txt"];

/// Whether a launcher was used in the folder `root` before: one of [`USED`]
/// with anything in it, or a saved profile.
///
/// Beside reading the settings themselves (2026-12-22, the merge's review): a
/// settings file that another program holds for a moment, or one that cannot
/// be read as text, reads as no settings at all, and a player of years would
/// have been made to go through the setup. A file is asked for its size here,
/// never opened, so one that is held still counts.
pub(super) fn used_before(root: &Path) -> bool {
    let holds = |name: &&str| std::fs::metadata(root.join(name)).is_ok_and(|m| m.is_file() && m.len() > 0);
    USED.iter().any(holds) || std::fs::read_dir(root.join("profiles")).is_ok_and(|mut files| files.next().is_some())
}

/// Keeps `kept` in the folder `root`, whole or not at all.
pub(super) fn keep(root: &Path, kept: Kept) -> std::io::Result<()> {
    std::fs::create_dir_all(root)?;
    let new = root.join(format!("{FILE}.new"));
    std::fs::write(&new, text(kept))?;
    std::fs::rename(&new, root.join(FILE))
}

/// The marker's text in `root`, where there is one.
pub(super) fn read(root: &Path) -> Option<String> {
    std::fs::read_to_string(root.join(FILE)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new PC goes through it; one that had settings is offered it and
    /// never made to; finished or offered, it does not come back.
    #[test]
    fn only_a_new_pc_is_made_to_go_through_it() {
        let first = Step::ALL[0];
        assert_eq!(start(None, false), Start::Setup { step: first, far: first });
        assert_eq!(start(None, true), Start::Offer);
        for settings in [false, true] {
            assert_eq!(start(Some(&text(Kept::Done)), settings), Start::Nothing);
            assert_eq!(start(Some(&text(Kept::Offered)), settings), Start::Nothing);
        }
        // (Not a marker: as if there were none.)
        assert_eq!(start(Some(""), true), Start::Offer);
        assert_eq!(start(Some("state=what\n"), false), Start::Setup { step: first, far: first });
    }

    /// Closed half way, it goes on at the same step, with settings kept
    /// meanwhile or not (closing the launcher keeps them).
    #[test]
    fn closed_half_way_it_goes_on_at_the_same_step() {
        for step in Step::ALL {
            for far in Step::ALL.into_iter().filter(|f| f.index() >= step.index()) {
                let kept = Kept::UnderWay { step, far };
                assert_eq!(parse(&text(kept)), Some(kept));
                for settings in [false, true] {
                    assert_eq!(start(Some(&text(kept)), settings), Start::Setup { step, far });
                }
            }
        }
        // A step of another launcher's: from the start, never past the end.
        assert_eq!(parse("state=under-way\nstep=later\nfar=later\n"), Some(Kept::UnderWay { step: Step::ALL[0], far: Step::ALL[0] }));
        // The furthest step is never before the one it is at.
        assert_eq!(parse("state=under-way\nstep=pad\nfar=game\n"), Some(Kept::UnderWay { step: Step::Pad, far: Step::Pad }));
    }

    /// A player who used the launcher before is known by more than the one
    /// settings file being readable: any file a used launcher leaves counts,
    /// also while another program holds it. A new PC's folder, empty or with
    /// only what a start makes, does not.
    #[test]
    fn a_launcher_used_before_is_known_also_where_its_settings_cannot_be_read() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        assert!(!used_before(&dir.join("not-there")), "no folder at all");
        assert!(!used_before(dir), "an empty folder");
        // What a first start makes before the setup: folders, logs, the engine's files.
        for made in ["logs", "cmac", "profiles", "shader-replace"] {
            std::fs::create_dir_all(dir.join(made)).unwrap();
        }
        std::fs::write(dir.join("logs").join("launcher.log"), "a line\n").unwrap();
        std::fs::write(dir.join(format!("{FILE}.new")), "state=under-way\n").unwrap();
        std::fs::write(dir.join("launcher.txt"), "").unwrap();
        assert!(!used_before(dir), "nothing a player left");
        assert_eq!(start(None, used_before(dir)), Start::Setup { step: Step::ALL[0], far: Step::ALL[0] });

        // Each of them alone is enough.
        for name in USED {
            let file = dir.join(name);
            std::fs::write(&file, "x\n").unwrap();
            assert!(used_before(dir), "{name}");
            std::fs::remove_file(&file).unwrap();
            assert!(!used_before(dir), "{name} gone");
        }
        // The settings held by another program that lets nobody read them:
        // they read as nothing, and the player is still known.
        let settings = dir.join("launcher.txt");
        std::fs::write(&settings, "exe=C:\\Games\\game.exe\n").unwrap();
        let held = std::fs::File::options().read(true).share_mode(0).open(&settings).unwrap();
        assert!(std::fs::read_to_string(&settings).is_err(), "held");
        assert!(used_before(dir));
        assert_eq!(start(None, used_before(dir)), Start::Offer, "offered, never made to");
        drop(held);
        std::fs::remove_file(&settings).unwrap();
        // A saved profile alone.
        std::fs::write(dir.join("profiles").join("Mudskipper-1.mudprofile"), "Mudskipper graphics 2\n").unwrap();
        assert!(used_before(dir));
    }

    /// The file is written over whole, and read back.
    #[test]
    fn the_marker_is_kept_and_read_back() {
        let root = std::env::temp_dir().join(format!("mudskipper-setup-marker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(read(&root), None);
        let half = Kept::UnderWay { step: Step::Parts, far: Step::Shaders };
        keep(&root, half).unwrap();
        assert_eq!(read(&root).as_deref().and_then(parse), Some(half));
        keep(&root, Kept::Done).unwrap();
        assert_eq!(read(&root).as_deref().and_then(parse), Some(Kept::Done));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1, "no half-written file left behind");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
