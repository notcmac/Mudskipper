//! The test scripts' tools (2026-12-22, one engine for both card makers):
//! what `claude-tools\test-run.ps1` and the chain scripts drive and read on
//! Mudskipper's AMD engine, here under `CMAC_` names (the launcher hands the
//! typed `MUD_` names on as these, `apps/mudskipper` `launcher/cmac/twins.rs`),
//! with the same log lines. Ported from Mudskipper's AMD engine
//! (`mudskipper-gpu` `overlay/record.rs` `auto_start`/`stop_file`,
//! `mudskipper-hle` `title_stream.rs`'s probe line).
//!
//! - `CMAC_REC_AUTO=1` (twin of `MUD_REC_AUTO`): the F2 recording starts by
//!   itself at the first frames of the world ([`WORLD_FRAMES`] in a row of
//!   [`WORLD_DRAWS`] draws or more) and runs till the game ends, F2 or the
//!   stop file. The stop file, `%LOCALAPPDATA%\mudskipper\rec-stop`, is
//!   looked for once a second while it waits and while a recording runs:
//!   found, the recording stops as F2 would (its summary and pictures are
//!   written) and the file is removed; found before the world, none starts.
//!   One older than the run (left by an earlier one) is only removed.
//! - `CMAC_VIEW_PROBE=1` (twin of the AMD engine's `MUD_TITLE_STREAM_PROBE`
//!   line, which the launcher maps here), and on by itself with the scripted
//!   keys (`CMAC_KEYS`, a test run): every 5 s a line "view: field of view
//!   <vertical degrees>; ...", the title's own as its upscaler dispatch
//!   gives it (49.55 the normal third person camera, 37.77 the spawn camera).
//!
//! Unset, a frame costs two loads of a `OnceLock`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant, SystemTime};

/// A frame of the world: this many draws or more ...
const WORLD_DRAWS: u64 = 2_000;
/// ... in this many frames in a row (the AMD engine's numbers).
const WORLD_FRAMES: u32 = 8;
/// The view line, this often.
const VIEW_EVERY: Duration = Duration::from_secs(5);

/// The frames in a row of the world after one of `draws` draws, `run`
/// before it. Pure.
fn world_run(run: u32, draws: u64) -> u32 {
    if draws >= WORLD_DRAWS { run.saturating_add(1) } else { 0 }
}

/// Whether a switch is on: set and not `0`/`off`/`false`/`no`/empty.
fn on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "" | "0" | "off" | "false" | "no"))
}

/// `CMAC_REC_AUTO=1` (read once).
fn auto_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("CMAC_REC_AUTO").is_ok_and(|v| v.trim() == "1"))
}

/// The view line: `CMAC_VIEW_PROBE`, or a run with scripted keys.
fn view_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let keys = std::env::var("CMAC_KEYS").is_ok_and(|v| !v.trim().is_empty());
        let asked = std::env::var_os("CMAC_VIEW_PROBE").is_some();
        let on = if asked { on("CMAC_VIEW_PROBE") } else { keys };
        if on {
            tracing::info!(
                "view: the title's field of view logged every {} s (CMAC_VIEW_PROBE{})",
                VIEW_EVERY.as_secs(),
                if asked { "" } else { ", on with the scripted keys" }
            );
        }
        on
    })
}

/// The title's vertical field of view at its last upscaler dispatch, `f32`
/// bits of degrees (0: none yet).
static FOV: AtomicU32 = AtomicU32::new(0);
/// Its render size then, `w << 32 | h`.
static RENDER: AtomicU64 = AtomicU64::new(0);

/// The title's upscaler dispatch (`dlssfg::dispatched`): its field of view,
/// radians, and render size. One store each, only with the view line on.
pub(crate) fn dispatched(fov_radians: f32, render: [u32; 2]) {
    if !view_on() {
        return;
    }
    FOV.store(fov_radians.to_degrees().to_bits(), Relaxed);
    RENDER.store((u64::from(render[0]) << 32) | u64::from(render[1]), Relaxed);
}

/// One of the title's frames reached the present (`overlay::record::frame`,
/// before the recording's own count).
pub(crate) fn frame() {
    if auto_on() {
        auto_frame();
    }
    if view_on() {
        view_frame();
    }
}

/// The view line, every [`VIEW_EVERY`].
fn view_frame() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let Ok(mut last) = LAST.try_lock() else { return };
    let now = Instant::now();
    if last.is_some_and(|t| now.duration_since(t) < VIEW_EVERY) {
        return;
    }
    *last = Some(now);
    drop(last);
    let bits = FOV.load(Relaxed);
    if bits == 0 {
        return;
    }
    let render = RENDER.load(Relaxed);
    tracing::info!(
        "view: field of view {:.2}; the title's vertical degrees at its upscaler dispatch, render {}x{}",
        f32::from_bits(bits),
        render >> 32,
        render & 0xffff_ffff
    );
}

/// `CMAC_REC_AUTO`'s side of a frame: the wait for the world, then the stop
/// file while recording.
fn auto_frame() {
    static DONE: AtomicBool = AtomicBool::new(false);
    static SINCE: std::sync::OnceLock<SystemTime> = std::sync::OnceLock::new();
    static DRAWN: AtomicU64 = AtomicU64::new(u64::MAX);
    static RUN: AtomicU32 = AtomicU32::new(0);
    let since = *SINCE.get_or_init(SystemTime::now);
    if DONE.load(Relaxed) {
        // Started (or ended): the stop file stops the recording running.
        if crate::overlay::record::recording() && stop_file().is_some() {
            tracing::info!("recording: the stop file was found");
            crate::overlay::record::stop();
        }
        return;
    }
    // (One started by F2 meanwhile is the one it would have started.)
    if crate::overlay::record::recording() {
        DONE.store(true, Relaxed);
        return;
    }
    if let Some(made) = stop_file() {
        if made < since {
            tracing::info!("recording: a stop file left by an earlier run was removed (CMAC_REC_AUTO=1 still waits for the world)");
        } else {
            DONE.store(true, Relaxed);
            tracing::info!(
                "recording: the stop file was found with no recording running: nothing to stop, and none starts \
                 after it (CMAC_REC_AUTO=1, the world not shown yet)"
            );
            return;
        }
    }
    let drawn = crate::draw::drawn();
    let before = DRAWN.swap(drawn, Relaxed);
    if before == u64::MAX {
        return;
    }
    let run = world_run(RUN.load(Relaxed), drawn.saturating_sub(before));
    RUN.store(run, Relaxed);
    if run < WORLD_FRAMES || DONE.swap(true, Relaxed) {
        return;
    }
    tracing::info!(draws = drawn.saturating_sub(before), "recording: the world is shown, CMAC_REC_AUTO=1 starts one");
    mudskipper_blackbox::setting("rec_auto", "started at the world");
    crate::overlay::record::start();
}

/// The stop file, `%LOCALAPPDATA%\mudskipper\rec-stop` (beside the
/// recordings' folder), looked for at most once a second, then removed.
/// Found: when it was written (now if that cannot be read).
fn stop_file() -> Option<SystemTime> {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let Ok(mut last) = LAST.try_lock() else { return None };
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return None;
        }
        *last = Some(Instant::now());
    }
    let file = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("mudskipper").join("rec-stop");
    let made = std::fs::metadata(&file).ok()?.modified().unwrap_or_else(|_| SystemTime::now());
    let _ = std::fs::remove_file(&file);
    Some(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The world is frames of 2,000 draws or more in a row; a loading
    /// screen's frame between starts the count again.
    #[test]
    fn the_world_is_frames_of_many_draws_in_a_row() {
        let mut run = 0;
        for draws in [40, 2_500, 3_000, 150, 6_000] {
            run = world_run(run, draws);
        }
        assert_eq!(run, 1);
        for _ in 1..WORLD_FRAMES {
            run = world_run(run, WORLD_DRAWS);
        }
        assert_eq!(run, WORLD_FRAMES);
        assert_eq!(world_run(run, WORLD_DRAWS - 1), 0);
        assert_eq!(world_run(u32::MAX, 9_000), u32::MAX);
    }

    /// The line the test script reads: `field of view ([0-9.]+);`.
    #[test]
    fn the_view_line_reads_as_the_scripts_pattern() {
        let line = format!("view: field of view {:.2}; the title's", 0.8648_f32.to_degrees());
        let at = line.find("field of view ").unwrap() + "field of view ".len();
        let rest = &line[at..];
        let number = &rest[..rest.find(';').unwrap()];
        assert_eq!(number, "49.55");
    }
}
