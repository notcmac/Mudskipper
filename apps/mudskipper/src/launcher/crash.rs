//! What a failed run most likely died of, in plain words with its fix, in
//! the display language (2026-12-10).
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) 3de473b and 570d8d6,
//! skuza: its launcher's `read_recent_crash_tail` (the engine's
//! `crashes.log` when it was written in the last 120 seconds, its last 24
//! lines) and its table of exit codes: 0xC0000005 (by the module it names),
//! 0x887A0005/6, 0xC0000409 (a panic or memory), 0x80000003, "os error 1455"
//! (the page file) and exit 78 (a card without hardware ray tracing). Told
//! generically, without the game's file names; vodka's watchdog offsets are
//! `doctor`'s already ([`doctor::explain`](super::doctor::explain)), whose
//! findings that name a place stay first.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::choices::Maker;

/// A cause and its fix: catalog keys (`launcher.crash.*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cause {
    pub(super) issue: &'static str,
    pub(super) fix: &'static str,
}

const fn cause(issue: &'static str, fix: &'static str) -> Cause {
    Cause { issue, fix }
}

const PAGE_FILE: Cause = cause("launcher.crash.page_file.cause", "launcher.crash.page_file.fix");
const UNSUPPORTED_CARD: Cause = cause("launcher.crash.unsupported_card.cause", "launcher.crash.unsupported_card.fix");
const NVIDIA_DRIVER: Cause = cause("launcher.crash.nvidia_driver.cause", "launcher.crash.nvidia_driver.fix");
const AMD_COMPILER: Cause = cause("launcher.crash.amd_compiler.cause", "launcher.crash.amd_compiler.fix");
const ACCESS_VIOLATION: Cause = cause("launcher.crash.access_violation.cause", "launcher.crash.access_violation.fix");
const DEVICE_LOST: Cause = cause("launcher.crash.device_lost.cause", "launcher.crash.device_lost.fix");
const DEVICE_LOST_NVIDIA: Cause = cause("launcher.crash.device_lost.cause", "launcher.crash.device_lost_nvidia.fix");
const OUT_OF_MEMORY: Cause = cause("launcher.crash.out_of_memory.cause", "launcher.crash.out_of_memory.fix");
const PANIC: Cause = cause("launcher.crash.panic.cause", "launcher.crash.panic.fix");
const STOPPED: Cause = cause("launcher.crash.stopped.cause", "launcher.crash.stopped.fix");

/// Larp's exit code where the card has no hardware ray tracing
/// (`EXIT_UNSUPPORTED_GPU`, larp-gpu's host; vodka's table has it too).
const UNSUPPORTED_CARD_EXIT: u32 = 78;

/// How recent the engine's crash log must be to be this run's (vodka's 120 s).
const RECENT: Duration = Duration::from_secs(120);
/// The crash log's last lines read (vodka's 24).
const TAIL_LINES: usize = 24;

/// `doctor`'s findings that only name a kind of failure, which the table
/// here tells better (in the display language, by the exit code); its
/// others name a place or a file and stay first.
pub(super) fn general(key: &str) -> bool {
    matches!(key, "igpu" | "driver" | "page_file" | "crash")
}

/// The likely cause of a run that ended with `code`, from the code and
/// `text` (the end of the run's output and the engine's crash log), on a PC
/// whose card is `maker`'s; `None` where neither says.
pub(super) fn cause_of(code: u32, text: &str, maker: Maker) -> Option<Cause> {
    let lower = text.to_ascii_lowercase();
    let has = |needle: &str| lower.contains(needle);
    // Out of commit, whatever the code (vodka 570d8d6: the shader compiler's
    // "LLVM ERROR: out of memory" and Windows' error 1455).
    if has("os error 1455") || has("paging file is too small") || has("llvm error: out of memory") {
        return Some(PAGE_FILE);
    }
    let device_lost = || if maker == Maker::NvidiaRtx { DEVICE_LOST_NVIDIA } else { DEVICE_LOST };
    match code {
        UNSUPPORTED_CARD_EXIT => Some(UNSUPPORTED_CARD),
        // By the module the crash log names: NVIDIA's driver or its
        // Streamline (frame generation), AMD's shader compiler.
        0xC000_0005 if has("nvwgf2um") || has("sl.interposer") || has("nvngx") => Some(NVIDIA_DRIVER),
        0xC000_0005 if has("amdxc64") => Some(AMD_COMPILER),
        0xC000_0005 => Some(ACCESS_VIOLATION),
        0x887A_0005 | 0x887A_0006 => Some(device_lost()),
        // A Rust panic ends with this code too (vodka: "internal error").
        0xC000_0409 if has("panicked at") || has("internal error") => Some(PANIC),
        0xC000_0409 => Some(OUT_OF_MEMORY),
        0x8000_0003 => Some(STOPPED),
        // Another code (a wrapper's): what the text names.
        _ if has("0x887a0005") || has("0x887a0006") || has("dxgi_error_device_removed") || has("dxgi_error_device_hung") => Some(device_lost()),
        _ => None,
    }
}

/// The last lines of the newest `crashes.log` in the engines' data folders
/// under `home` (larp's `larp\data\<title>`, Mudskipper's `data\<title>`:
/// every title's folder is looked in, none is named) written within
/// [`RECENT`] of `now`; `None` where there is none.
pub(super) fn recent_crash_tail(home: &Path, now: SystemTime) -> Option<String> {
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    for data in [home.join("larp").join("data"), home.join("data")] {
        let Ok(titles) = std::fs::read_dir(&data) else { continue };
        for title in titles.flatten() {
            let log = title.path().join("crashes.log");
            let Ok(written) = std::fs::metadata(&log).and_then(|m| m.modified()) else { continue };
            if now.duration_since(written).unwrap_or_default() > RECENT {
                continue;
            }
            if newest.as_ref().is_none_or(|(at, _)| written > *at) {
                newest = Some((written, log));
            }
        }
    }
    let (_, log) = newest?;
    let text = super::doctor::tail(&log, 64 << 10);
    let lines: Vec<&str> = text.lines().collect();
    Some(lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vodka's table (3de473b, 570d8d6), told by code and by what the crash
    /// log names.
    #[test]
    fn each_code_has_its_cause() {
        let nv = Maker::NvidiaRtx;
        assert_eq!(cause_of(1, "Error: The paging file is too small for this operation to complete. (os error 1455)", nv), Some(PAGE_FILE));
        assert_eq!(cause_of(0xC000_0409, "LLVM ERROR: out of memory", Maker::Amd), Some(PAGE_FILE));
        assert_eq!(cause_of(78, "", nv), Some(UNSUPPORTED_CARD));
        assert_eq!(cause_of(0xC000_0005, "exception at nvwgf2umx.dll+0x1234", nv), Some(NVIDIA_DRIVER));
        assert_eq!(cause_of(0xC000_0005, "in sl.interposer.dll", nv), Some(NVIDIA_DRIVER));
        assert_eq!(cause_of(0xC000_0005, "amdxc64.dll+0x99", Maker::Amd), Some(AMD_COMPILER));
        assert_eq!(cause_of(0xC000_0005, "", nv), Some(ACCESS_VIOLATION));
        assert_eq!(cause_of(0x887A_0005, "", nv), Some(DEVICE_LOST_NVIDIA));
        assert_eq!(cause_of(0x887A_0006, "", Maker::Amd), Some(DEVICE_LOST));
        assert_eq!(cause_of(1, "present failed: DXGI_ERROR_DEVICE_REMOVED", Maker::Other), Some(DEVICE_LOST));
        assert_eq!(cause_of(0xC000_0409, "thread 'main' panicked at src/x.rs:1:1", nv), Some(PANIC));
        assert_eq!(cause_of(0xC000_0409, "", nv), Some(OUT_OF_MEMORY));
        assert_eq!(cause_of(0x8000_0003, "", nv), Some(STOPPED));
        assert_eq!(cause_of(1, "nothing known", nv), None);
        // The doctor's general findings give way; its others stay first.
        assert!(general("driver") && general("crash") && !general("files") && !general("watchdog"));
    }

    /// The newest crash log of the last two minutes, from either engine's
    /// folder, its last lines; an older one is not this run's.
    #[test]
    fn the_recent_crash_log_is_read() {
        let home = tempfile::tempdir().unwrap();
        let larp = home.path().join("larp").join("data").join("0000ABCD");
        let own = home.path().join("data").join("0000ABCD");
        std::fs::create_dir_all(&larp).unwrap();
        std::fs::create_dir_all(&own).unwrap();
        let now = SystemTime::now();
        assert_eq!(recent_crash_tail(home.path(), now), None);
        let lines: Vec<String> = (0..40).map(|n| format!("line {n}")).collect();
        std::fs::write(larp.join("crashes.log"), lines.join("\n")).unwrap();
        let tail = recent_crash_tail(home.path(), now).unwrap();
        assert_eq!(tail.lines().count(), TAIL_LINES);
        assert!(tail.starts_with("line 16") && tail.ends_with("line 39"));
        // Three minutes on, it is no longer this run's.
        assert_eq!(recent_crash_tail(home.path(), now + Duration::from_secs(180)), None);
        // Mudskipper's own engine's, written later, is the newer.
        let old = std::fs::File::options().write(true).open(larp.join("crashes.log")).unwrap();
        old.set_modified(now - Duration::from_secs(30)).unwrap();
        std::fs::write(own.join("crashes.log"), "own engine").unwrap();
        assert_eq!(recent_crash_tail(home.path(), now).as_deref(), Some("own engine"));
    }
}
