//! Key bindings read again while playing (`CMAC_CONTROLS_WATCH=1`, or the
//! AMD engine's name `MUD_CONTROLS_WATCH=1`; off by default, 2026-12-22): a
//! thread looks at `controls.ini` (and `bindings.ini` with
//! `CMAC_BINDINGS_INI`) every 500 ms and, once a change has stayed the same
//! for 300 ms (a save is never read half written), reads both again and puts
//! the keys in place for the next poll. F1's own saves are remembered and not
//! read back as an edit. A file that went away keeps the keys it gave.
//!
//! Each read is black box event 668 `controls_reloaded` (source 1), as at
//! the start (source 0) and an F1 profile choice (source 2).
//!
//! Ported from larp-more-better v0.8.1 (GPL-3.0), `gameinput/mouse.rs`:
//! `BindingWatch` (the settle), `spawn_binding_watcher` (the 500 ms look),
//! `reload_from_disk_texts`; by way of the AMD engine's `controls_watch.rs`
//! (lane p3-kbm-b2: the time-and-length stamp, own writes remembered).

use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// How often the files are looked at (REF: 500 ms).
const LOOK: Duration = Duration::from_millis(500);
/// How long a change must stay the same before it is read (REF: 300 ms).
const SETTLE: Duration = Duration::from_millis(300);

/// `CMAC_CONTROLS_WATCH` (or `MUD_CONTROLS_WATCH`).
pub(super) fn on() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| {
        cmac_core::switch::on("CMAC_CONTROLS_WATCH") || cmac_core::switch::on("MUD_CONTROLS_WATCH")
    });
    *ON
}

/// What a look at a file sees: its time and length (none: not there).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
}

pub(super) fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some(Stamp { modified: m.modified().ok(), len: m.len() })
}

/// The files this process wrote and how each looked then.
static OWN: Mutex<Vec<(PathBuf, Option<Stamp>)>> = Mutex::new(Vec::new());

/// Remembers `path` as this process just wrote it (F1's saves).
pub(super) fn note_own_write(path: &Path) {
    let mut own = OWN.lock().unwrap_or_else(PoisonError::into_inner);
    own.retain(|(p, _)| p != path);
    own.push((path.to_owned(), stamp(path)));
}

fn own_write(path: &Path, disk: Option<Stamp>) -> bool {
    OWN.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|(p, s)| p == path && *s == disk)
}

/// The settle (REF `BindingWatch`): a change is taken once two looks
/// [`SETTLE`] apart saw the same file.
#[derive(Clone, Copy, Debug)]
pub(super) struct Settle {
    applied: Option<Stamp>,
    pending: Option<(Option<Stamp>, Instant)>,
}

impl Settle {
    pub(super) fn new(applied: Option<Stamp>) -> Settle {
        Settle { applied, pending: None }
    }

    /// The file as it is now counts as read (own writes).
    pub(super) fn baseline(&mut self, disk: Option<Stamp>) {
        self.applied = disk;
        self.pending = None;
    }

    /// One look at `now`; whether to read the file again.
    pub(super) fn look(&mut self, disk: Option<Stamp>, now: Instant) -> bool {
        if disk == self.applied {
            self.pending = None;
            return false;
        }
        match self.pending {
            Some((seen, since)) if seen == disk => {
                if now.duration_since(since) >= SETTLE {
                    self.baseline(disk);
                    true
                } else {
                    false
                }
            }
            _ => {
                self.pending = Some((disk, now));
                false
            }
        }
    }
}

/// Starts the watcher once (with the switch on): `controls` is the
/// `controls.ini` the store reads and saves, `bindings` the `bindings.ini`
/// it read (none: looked for again on each read).
pub(super) fn start(controls: &Path, bindings: Option<&Path>) {
    if !on() {
        return;
    }
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let controls = controls.to_owned();
        let bindings = bindings.map(Path::to_owned);
        tracing::info!(
            file = %controls.display(),
            bindings = ?bindings.as_ref().map(|p| p.display().to_string()),
            "controls.ini: read again when it changes (CMAC_CONTROLS_WATCH)"
        );
        let spawned = std::thread::Builder::new()
            .name("cmac-controls-watch".into())
            .spawn(move || watch(&controls, bindings.as_deref()));
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "controls.ini: the watcher did not start");
        }
    });
}

fn watch(controls: &Path, bindings: Option<&Path>) {
    let mut c_settle = Settle::new(stamp(controls));
    let mut b_settle = Settle::new(bindings.and_then(stamp));
    loop {
        std::thread::sleep(LOOK);
        let now = Instant::now();
        let c_disk = stamp(controls);
        let c_changed = if own_write(controls, c_disk) {
            c_settle.baseline(c_disk);
            false
        } else {
            c_settle.look(c_disk, now)
        };
        let b_changed = bindings.is_some_and(|b| b_settle.look(stamp(b), now));
        if !(c_changed || b_changed) {
            continue;
        }
        let Some(text) = super::read_controls(controls) else {
            tracing::warn!(file = %controls.display(), "controls.ini: changed but not read; the keys stay");
            continue;
        };
        let b = match bindings {
            Some(p) => super::read_controls(p).map(|t| (p.to_owned(), t)),
            None => super::bindings_ini::find(&crate::runtime::title().settings_file()),
        };
        super::reload(controls.to_owned(), text, b.as_ref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(len: u64) -> Option<Stamp> {
        Some(Stamp { modified: None, len })
    }

    #[test]
    fn settle_waits_300ms() {
        let t0 = Instant::now();
        let mut s = Settle::new(at(10));
        assert!(!s.look(at(10), t0));
        assert!(!s.look(at(11), t0));
        assert!(!s.look(at(12), t0 + Duration::from_millis(200)));
        assert!(!s.look(at(12), t0 + Duration::from_millis(400)));
        assert!(s.look(at(12), t0 + Duration::from_millis(500)));
        assert!(!s.look(at(12), t0 + Duration::from_millis(1000)));
        assert!(!s.look(None, t0 + Duration::from_millis(1100)));
        assert!(s.look(None, t0 + Duration::from_millis(1400)));
    }

    #[test]
    fn own_write_not_reread() {
        let dir = std::env::temp_dir().join(format!("cmac-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("controls.ini");
        std::fs::write(&path, "sprint = Shift\n").unwrap();
        let mut s = Settle::new(stamp(&path));
        std::fs::write(&path, "sprint = Shift\njump = Space\n").unwrap();
        note_own_write(&path);
        let disk = stamp(&path);
        assert!(own_write(&path, disk));
        s.baseline(disk);
        let t0 = Instant::now();
        assert!(!s.look(disk, t0 + SETTLE * 2));
        std::fs::write(&path, "sprint = Shift\njump = Space, B\n").unwrap();
        let disk = stamp(&path);
        assert!(!own_write(&path, disk));
        assert!(!s.look(disk, t0));
        assert!(s.look(disk, t0 + SETTLE));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
