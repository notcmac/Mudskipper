//! The AMD speed plan's sc-barriers-19 (cache-async lane): the Benchmark page's flights start
//! from pipelines whose blobs are all on disk, on an AMD card with `CMAC_AMD_BENCH_DRAIN` typed
//! in Extra. Nothing otherwise: off, and on every other card, a flight starts as it does today.
//!
//! Why [read in code]: a flight is the scene tool's own start of the game (`benchmark::tool::fly`,
//! [`super::play_command`]); Play's preparation passes ([`super::preload`]) never run before it.
//! After a cold rebuild the warm-up flight makes the pipelines in the game, and the scene tool
//! ends the game at the end of the flight without the engine's end (`blobs::end`, its 2 s wait),
//! so the blobs still in the writer's queue are lost and the next flight makes them again
//! without one. The scene tool is not ours, so its end cannot wait; the runner instead runs
//! the passes Play runs ([`super::warm`]), which end with the engine's `finish_preload`: the
//! writer's queue written and acknowledged before the first flight. Where the passes made
//! everything before for this engine and driver, they end at once ("none to make").
//!
//! Wait-only: no switch of the game's is changed, and the flights' own start is today's.
//!
//! Its black box: the engine's `amd.blob_queue` (744) and the line "blob writer: queued Q,
//! written W, left at end L" (`cmac-gpu` `amd_speed::cache_async`, with `CMAC_AMD_W0_COUNTERS`
//! typed too); the runner's own line [`line`] goes to the launcher's log and to
//! `prepare-before-flights.txt` in the variant's folder.

use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Result;
use windows_sys::Win32::Foundation::HWND;

use super::super::choices::Choices;
use super::Cmac;

/// The switch, typed in Extra (the Benchmark page's choices). The plan's proposed name.
pub(in crate::launcher) const SWITCH: &str = "CMAC_AMD_BENCH_DRAIN";

/// AMD's PCI vendor id.
const AMD: u32 = 0x1002;

/// The variant folder's file with the passes' output and the runner's line.
pub(in crate::launcher) const FILE: &str = "prepare-before-flights.txt";

/// Whether the switch is on: typed in `extra` with an on word (`1`, `on`, `true`, `yes`) and the
/// card's vendor 0x1002. Off by default and on every other card. Pure.
pub(in crate::launcher) fn on(extra: &str, vendor: Option<u32>) -> bool {
    vendor == Some(AMD) && super::typed(extra).get(SWITCH).is_some_and(|v| word_on(v))
}

/// The on words (the engine's `cmac_core::switch` reads the same as on).
pub(super) fn word_on(value: &str) -> bool {
    ["1", "on", "true", "yes"].iter().any(|w| value.trim().eq_ignore_ascii_case(w))
}

/// Before a variant's flights: with the switch on (AMD), the passes Play runs, into `dir`'s
/// [`FILE`], and the runner's line; `None` with the switch off or another card, where nothing
/// at all is done (no file, no pass, no log line).
pub(in crate::launcher) fn before_flights(
    cmac: &Cmac,
    c: &Choices,
    game: &Path,
    home: &Path,
    dir: &Path,
    window: HWND,
    vendor: Option<u32>,
) -> Option<Result<String>> {
    if !on(&c.extra, vendor) {
        return None;
    }
    Some(drain(cmac, c, game, home, dir, window))
}

/// The pipelines folder the passes write for `c`: the cache folder Play's env holds (a typed
/// `CMAC_CACHE_DIR`, else `home\cmac\cache`; [`super::learning::cache_folder`]) and its
/// `pipelines`. Until 2026-12-27 it was always `home\cmac\cache`, so with a cache typed the
/// line counted a folder the passes never wrote. Pure.
pub(super) fn counted(c: &Choices, home: &Path) -> std::path::PathBuf {
    super::learning::cache_folder(c, home).0.join("pipelines")
}

fn drain(cmac: &Cmac, c: &Choices, game: &Path, home: &Path, dir: &Path, window: HWND) -> Result<String> {
    let pipelines = counted(c, home);
    let before = super::blob_count(&pipelines);
    let began = Instant::now();
    let log = dir.join(FILE);
    let code = super::warm(cmac, c, game, home, &log, window)?;
    let said = line(Drained { code, blobs_before: before, blobs_after: super::blob_count(&pipelines), took: began.elapsed() });
    tracing::info!("{said}");
    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(&log) {
        let _ = writeln!(file, "{said}");
    }
    Ok(said)
}

/// What the passes before the flights came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::launcher) struct Drained {
    /// [`super::warm`]'s code: 0 done, else called off.
    pub code: u32,
    pub blobs_before: u64,
    pub blobs_after: u64,
    pub took: Duration,
}

/// The runner's line the plan row names (its part of "blob writer: ..."; the engine says the
/// queue's own counts).
pub(in crate::launcher) fn line(d: Drained) -> String {
    let how = if d.code == 0 { "the writer's queue written and acknowledged".to_owned() } else { format!("called off (code {})", d.code) };
    format!(
        "blob writer: drained before the flights ({SWITCH}): {how}; blobs on disk {} -> {}, {:.1} s",
        d.blobs_before,
        d.blobs_after,
        d.took.as_secs_f64()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_unless_an_amd_card_and_asked() {
        for vendor in [Some(0x10DE), Some(0x8086), Some(0x1414), None] {
            assert!(!on("CMAC_AMD_BENCH_DRAIN=1", vendor), "{vendor:?}: another card is never drained");
        }
        assert!(!on("", Some(AMD)), "unset: off on AMD too");
        assert!(!on("CMAC_AMD_BENCH_DRAIN=0", Some(AMD)));
        assert!(!on("CMAC_AMD_BENCH_DRAIN=off", Some(AMD)));
        assert!(on("CMAC_AMD_BENCH_DRAIN=1", Some(AMD)));
        assert!(on("CMAC_FRAME_RATE=uncapped; cmac_amd_bench_drain = on", Some(AMD)));
    }

    #[test]
    fn the_off_path_does_nothing_at_all() {
        // Off (another card, or unset): `None` before anything is read, made or started; the
        // engine path and folders here do not exist, so any pass or file would show.
        let cmac = Cmac { exe: "no-such-engine.exe".into(), shaders: "no-such-shaders".into() };
        let dir = std::env::temp_dir().join("mudskipper-bench-drain-off-test");
        let _ = std::fs::remove_dir_all(&dir);
        for (extra, vendor) in [("CMAC_AMD_BENCH_DRAIN=1", Some(0x10DE)), ("CMAC_AMD_BENCH_DRAIN=1", Some(0x8086)), ("", Some(AMD))] {
            let c = Choices { extra: extra.to_owned(), ..Choices::default() };
            let went = before_flights(&cmac, &c, Path::new("no-such-game"), &dir, &dir, std::ptr::null_mut(), vendor);
            assert!(went.is_none());
        }
        assert!(!dir.exists(), "the off path made no folder or file");
    }

    #[test]
    fn the_line() {
        let d = Drained { code: 0, blobs_before: 10, blobs_after: 90, took: Duration::from_millis(2500) };
        assert_eq!(
            line(d),
            "blob writer: drained before the flights (CMAC_AMD_BENCH_DRAIN): the writer's queue written and acknowledged; blobs on disk 10 -> 90, 2.5 s"
        );
        assert!(line(Drained { code: 7, ..d }).contains("called off (code 7)"));
    }

    #[test]
    fn the_blobs_are_counted_where_the_passes_write() {
        let home = Path::new("C:\\home");
        let c = Choices::default();
        assert_eq!(counted(&c, home), home.join("cmac").join("cache").join("pipelines"), "nothing typed: today's");
        let typed = Choices { extra: "CMAC_AMD_BENCH_DRAIN=1;CMAC_CACHE_DIR=D:\\stagec\\cc-dr-1".to_owned(), ..Choices::default() };
        assert_eq!(counted(&typed, home), Path::new("D:\\stagec\\cc-dr-1").join("pipelines"));
    }
}
