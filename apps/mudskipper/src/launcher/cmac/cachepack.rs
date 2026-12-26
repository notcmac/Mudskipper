//! 2026-12-22. A cache pack: the player's own translated shaders and compiled
//! pipelines in one file, for a reinstall or a second PC. The engine makes
//! and reads it (`nvidia/cmac/crates/cmac-gpu/src/cachepack.rs`, the file's
//! layout from LARP More Better v0.8.1, GPL-3.0-or-later) in its preparation
//! stage `pack`, without the game; this is the launcher's side of it, behind
//! the two buttons in Settings > Advanced. Nothing is read or written unless
//! one of them is pressed, and Play is never given either switch.

use super::{BTreeMap, Choices, Cmac, HWND, Path, PathBuf, Result, preparation};
use crate::launcher::{self, Progress, window};
use anyhow::Context as _;
use mudskipper_core::i18n::{format as tf, text as t};
use std::io::Write as _;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Whether the engine of this tree has packs (`build.rs` looks for its module):
/// the buttons stand only where they do something.
pub(in crate::launcher) const OFFERED: bool = cfg!(cache_packs) || cfg!(test);

const WRITE: &str = "CMAC_CACHE_PACK_WRITE";
const READ: &str = "CMAC_CACHE_PACK_READ";
/// Kept free beside a pack's own size.
const SPARE: u64 = 256 << 20;

/// The file the next job is for ([`choose`]).
#[allow(clippy::incompatible_msrv)] // the pinned toolchain (rust-toolchain.toml, 1.98.1) has `PathBuf::new` as const
static FILE: Mutex<PathBuf> = Mutex::new(PathBuf::new());

pub(in crate::launcher) fn choose(file: PathBuf) {
    *FILE.lock().unwrap_or_else(|e| e.into_inner()) = file;
}

/// A name for a new pack in `dir` that no file there has.
pub(in crate::launcher) fn new_in(dir: &Path) -> PathBuf {
    let stamp = launcher::local_stamp(std::time::SystemTime::now());
    free_name(dir, stamp.get(..10).unwrap_or(&stamp))
}

fn free_name(dir: &Path, day: &str) -> PathBuf {
    let mut path = dir.join(format!("Mudskipper cache {day}.cmacpack"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("Mudskipper cache {day} ({n}).cmacpack"));
        n += 1;
    }
    path
}

/// Saves the cache into the chosen file (`saves`), or reads the chosen file
/// into the cache: the engine's stage `pack`, its progress in the bar, its
/// own reason where it did not.
pub(in crate::launcher) fn run(cmac: &Cmac, c: &Choices, game: &Path, home: &Path, log_path: &Path, window: HWND, saves: bool) -> Result<u32> {
    let file = FILE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    // A pack saved holds what the shader pass under way is making; a pack
    // read is there to spare it, so that one ends first and begins again after.
    let free = if saves { preparation::wait_for_ready(c) } else { preparation::leave_early() };
    if !free {
        return Ok(launcher::CANCELLED_CODE);
    }
    let own = cmac.own(home);
    let shown = |percent: usize| {
        let progress = Progress {
            step: 1,
            steps: 1,
            title: t(if saves { "launcher.job.pack_save" } else { "launcher.job.pack_use" }).to_owned(),
            done: percent,
            total: if percent > 0 { 100 } else { 0 },
            detail: file.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        };
        window::progress(window, Some(progress));
    };
    shown(0);
    if saves {
        room(&file, &own)?;
    }
    std::fs::create_dir_all(own.join("cache"))?;
    let (mut env, _, _): (BTreeMap<String, String>, _, _) = super::cmac_env(c, cmac, home, &launcher::fidelityfx(home)?);
    env.retain(|name, _| name != WRITE && name != READ);
    let mut out = std::fs::File::create(log_path)?;
    let console = launcher::console::follow(log_path);
    writeln!(out, "{}", window::found().line)?;
    let mut cmd = super::engine_command(cmac, c, game, &own, &env, false);
    cmd.env("CMAC_PRELOAD", "1")
        .env("CMAC_PRELOAD_STAGE", "pack")
        .env(if saves { WRITE } else { READ }, &file)
        .stdout(out.try_clone()?)
        .stderr(out.try_clone()?);
    let mut child = cmd.spawn().context("CMAC's engine could not be started")?;
    // (Stop ends it, and so does the end of this launcher.)
    let guard = launcher::benchmark::tool::Tree::of(&child);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if launcher::CANCELLED.load(Ordering::Acquire) {
            let _ = child.kill();
        }
        let from = out.metadata().map_or(0, |m| m.len().saturating_sub(4096));
        if let Some(percent) = percent(&super::said_since(log_path, from)) {
            shown(percent);
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    drop((guard, console));
    window::progress(window, None);
    let told = told(&super::said_since(log_path, 0), status.success());
    if saves && told.is_err() {
        // What a writing that was ended leaves beside the pack: never a pack.
        let mut part = file.clone().into_os_string();
        part.push(format!(".part-{}", child.id()));
        let _ = std::fs::remove_file(part);
    }
    if launcher::CANCELLED.load(Ordering::Acquire) {
        return Ok(launcher::CANCELLED_CODE);
    }
    let said = match told.map_err(anyhow::Error::msg)? {
        Told::Written => tf("launcher.pack.saved", &[&file.file_name().unwrap_or_default().to_string_lossy()]),
        Told::Read => t("launcher.pack.used").to_owned(),
        Told::Part => t("launcher.pack.part").to_owned(),
        Told::Before => t("launcher.pack.before").to_owned(),
    };
    window::toast(window, &said);
    Ok(0)
}

/// Why no pack can be saved as `file` from the engine's folder `own`: a place
/// inside that folder, nothing made yet, or too little room for it.
fn room(file: &Path, own: &Path) -> Result<()> {
    let dir = file.parent().unwrap_or(file);
    if let (Ok(dir), Ok(own)) = (dir.canonicalize(), own.canonicalize()) {
        anyhow::ensure!(!dir.starts_with(own), "{}", t("launcher.pack.inside"));
    }
    let cache = own.join("cache");
    let blobs = super::newest_blob_folder(&cache.join("pipelines"));
    let size = bytes_under(&cache.join("shaders")) + blobs.map_or(0, |dir| bytes_under(&dir));
    anyhow::ensure!(size > 0, "{}", t("launcher.pack.empty"));
    let need = size + SPARE;
    if let Some(free) = free_in(dir).filter(|free| *free < need) {
        let gb = |bytes: u64| format!("{:.1}", bytes as f64 / (1u64 << 30) as f64);
        anyhow::bail!("{}", tf("launcher.pack.room", &[&gb(need), &gb(free)]));
    }
    Ok(())
}

fn bytes_under(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?, e.path())))
        .map(|(m, path)| if m.is_dir() { bytes_under(&path) } else { m.len() })
        .sum()
}

/// The bytes free for the player in the folder `dir`.
fn free_in(dir: &Path) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let dir = launcher::wide(&dir.to_string_lossy());
    let mut free = 0u64;
    // SAFETY: a NUL-terminated path; Windows fills the one count asked for.
    let ok = unsafe { GetDiskFreeSpaceExW(dir.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

/// The last `PROGRESS pack <percent> 100` in what the engine `said`.
fn percent(said: &str) -> Option<usize> {
    said.lines().rev().find_map(|line| line.trim().strip_prefix("PROGRESS pack ")?.split_whitespace().next()?.parse().ok())
}

/// What became of the pack.
#[derive(Debug, PartialEq, Eq)]
enum Told {
    Written,
    Read,
    /// Read, but its pipelines are another card's or driver's.
    Part,
    /// Read into this cache before: nothing to do.
    Before,
}

/// What the engine `said` of the pack (its lines `pack           cache pack
/// ...`), else its own reason why not. `well`: it ended with exit code 0.
fn told(said: &str, well: bool) -> std::result::Result<Told, String> {
    let mut told = None;
    for line in said.lines().filter_map(|line| line.trim().strip_prefix("pack ")).map(str::trim_start) {
        if let Some(why) = line.strip_prefix("cache pack NOT USED: ").or_else(|| line.strip_prefix("cache pack NOT WRITTEN: ")) {
            // (`<file>: <why>`; no file's name on Windows has a colon and a space.)
            return Err(why.split_once(": ").map_or(why, |(_, why)| why).to_owned());
        }
        if line.starts_with("cache pack written: ") {
            told = Some(Told::Written);
        } else if line.contains("compiled pipelines are NOT used: ") {
            told = Some(Told::Part);
        } else if line.contains(" was read into this cache before") {
            told = Some(Told::Before);
        } else if line.starts_with("cache pack read: ") && told.is_none() {
            told = Some(Told::Read);
        }
    }
    told.filter(|_| well).ok_or_else(|| "The engine did not finish it. What it wrote is on the Console page.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engines_lines_are_told_apart() {
        let read = "PROGRESS pack 40 100\npack           cache pack read: C:\\a.cmacpack: 9 translations written (0 were there)\npack: done\n";
        assert_eq!(told(read, true), Ok(Told::Read));
        assert_eq!(percent(read), Some(40));
        let part = "pack           cache pack: its 7 compiled pipelines are NOT used: another driver. They are compiled on this PC";
        assert_eq!(told(&format!("{part}\n{read}"), true), Ok(Told::Part));
        assert_eq!(told(&format!("{read}{part}"), true), Ok(Told::Part));
        assert_eq!(told("pack           cache pack: C:\\a.cmacpack was read into this cache before; nothing to do", true), Ok(Told::Before));
        assert_eq!(told("pack           cache pack written: C:\\a.cmacpack: 9 translations", true), Ok(Told::Written));
        assert_eq!(told("pack           cache pack NOT USED: C:\\a.cmacpack: it is not a cmac cache pack", false), Err("it is not a cmac cache pack".to_owned()));
        assert_eq!(told("pack           cache pack NOT WRITTEN: C:\\a.cmacpack: the disk is full", false), Err("the disk is full".to_owned()));
        // An engine without packs, and one that was ended, said nothing of it.
        assert!(told("", true).is_err() && told(read, false).is_err());
    }

    #[test]
    fn a_new_pack_never_takes_a_files_name() {
        let dir = tempfile::tempdir().unwrap();
        let first = free_name(dir.path(), "2026-12-22");
        assert!(first.ends_with("Mudskipper cache 2026-12-22.cmacpack"));
        std::fs::write(&first, b"x").unwrap();
        assert!(free_name(dir.path(), "2026-12-22").ends_with("Mudskipper cache 2026-12-22 (2).cmacpack"));
    }
}
