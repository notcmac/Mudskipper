//! The last session's card on Home (2026-12-18, the launcher revamp): when
//! the game was last played from here, for how long, its average frame rate
//! and its slowest 5%, read from that run's own output in the launcher's
//! logs folder (`run-<date>_<time>-play.txt`). Both engines write the same
//! stats line there every five seconds (`crate::support::stats`: "X fps, Y
//! ms/frame ..."), so the numbers are the engine's own, averaged over five
//! seconds each: the slowest 5% is of those five-second averages, never
//! called a "1% low", which would need each frame's time (only the NVIDIA
//! engine logs that). A run too short to say anything (under half a minute
//! of readings) shows no card; the slowest 5% needs two minutes.
//!
//! Read off the window's thread, once as the window opens and after each
//! Play; the card draws what was read. The same read keeps the run's peak
//! memory for the memory bar's `Last run` badge (vodka 0.8.0's launcher,
//! 2026-12-19): both engines say a `peak memory:` line when it grows
//! (`peakmem` in each), so the launcher asks nothing during play.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

/// What the card shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Session {
    /// The run's local date and time, `YYYY-MM-DD HH:MM`.
    pub(super) began: String,
    /// From its first line to its last, in seconds.
    pub(super) seconds: i64,
    /// The mean of its five-second frame rates.
    pub(super) average: f64,
    /// The 5th percentile of them, where there are enough.
    pub(super) low: Option<f64>,
}

/// The fewest readings for a card (half a minute), and for the slowest 5%
/// (two minutes).
const LEAST: usize = 6;
const LEAST_LOW: usize = 24;

static LAST: Mutex<Option<Session>> = Mutex::new(None);

/// The most memory the last run held, in MB: the card's own, then the PC's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Peak {
    pub(super) card_mb: u64,
    pub(super) pc_mb: u64,
}

static PEAK: Mutex<Option<Peak>> = Mutex::new(None);

/// The last run's peak memory as last read; `None` where it said none.
pub(super) fn peak() -> Option<Peak> {
    *PEAK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The last `peak memory:` line's figures in a run's output `log`.
pub(super) fn peak_of(log: &str) -> Option<Peak> {
    let number = |s: &str, after: &str| -> Option<u64> {
        let rest = &s[s.find(after)? + after.len()..];
        rest[..rest.find(' ')?].parse().ok()
    };
    log.lines().rev().find_map(|raw| {
        let line = raw.get(raw.find("peak memory: ")?..)?;
        Some(Peak { card_mb: number(line, "the card's own ")?, pc_mb: number(line, "the PC's ")? })
    })
}

/// The last session as last read; `None` where there is none to show.
pub(super) fn last() -> Option<Session> {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Reads the newest Play's output off the window's thread, then paints.
pub(super) fn look(window: HWND) {
    let target = window as usize;
    std::thread::spawn(move || {
        let Ok(home) = super::super::home() else { return };
        let text = newest_play(&home.join("logs"))
            .and_then(|path| Some((String::from_utf8_lossy(&std::fs::read(&path).ok()?).into_owned(), began_of(&path)?)));
        let found = text.as_ref().and_then(|(text, began)| of_log(text, began));
        *PEAK.lock().unwrap_or_else(|e| e.into_inner()) = text.as_ref().and_then(|(text, _)| peak_of(text));
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = found;
        // SAFETY: a message to our window (gone: not delivered).
        unsafe { PostMessageW(target as HWND, super::REFRESH, 0, 0) };
    });
}

/// The newest `run-*-play*.txt` in `logs`, by the date and time in its name.
fn newest_play(logs: &Path) -> Option<PathBuf> {
    std::fs::read_dir(logs)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("run-") && n.ends_with(".txt") && n.contains("-play")))
        .max()
}

/// `YYYY-MM-DD HH:MM` from a run's file name (`run-2026-12-18_21-14-05-play.txt`).
fn began_of(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let stamp = name.strip_prefix("run-")?.get(..16)?;
    let b = stamp.as_bytes();
    (b[4] == b'-' && b[10] == b'_' && b[13] == b'-').then(|| format!("{} {}:{}", &stamp[..10], &stamp[11..13], &stamp[14..16]))
}

/// The session in a run's output `log`, begun at `began`.
pub(super) fn of_log(log: &str, began: &str) -> Option<Session> {
    let (mut first, mut last) = (None::<i64>, None::<i64>);
    let mut rates = Vec::new();
    for raw in log.lines() {
        let line = crate::support::plain(raw);
        if let Some(at) = crate::support::stamp(&line) {
            first = first.or(Some(at));
            last = Some(at);
        }
        if let Some([fps, ..]) = crate::support::stats(&line)
            && fps > 0.0
        {
            rates.push(fps);
        }
    }
    if rates.len() < LEAST {
        return None;
    }
    let average = rates.iter().sum::<f64>() / rates.len() as f64;
    let low = (rates.len() >= LEAST_LOW).then(|| {
        rates.sort_by(f64::total_cmp);
        rates[(rates.len() - 1) * 5 / 100]
    });
    Some(Session { began: began.to_owned(), seconds: (last? - first?).max(0), average, low })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(at: i64, fps: f64) -> String {
        format!(
            "2026-12-18T21:{:02}:{:02}Z  INFO cmac_gpu::host: {fps:.1} fps, 7.0 ms/frame (0.1 preparing), 3000 draws/frame; dropped per frame: 0 without a host pipeline (0 being made)",
            at / 60,
            at % 60
        )
    }

    #[test]
    fn the_card_says_what_the_engine_logged() {
        let mut log = String::from("2026-12-18T21:00:00Z  INFO mudskipper: starting\n");
        for n in 1..=40 {
            log.push_str(&reading(n * 5, if n == 3 || n == 4 { 30.0 } else { 120.0 }));
            log.push('\n');
        }
        let s = of_log(&log, "2026-12-18 21:00").expect("a card");
        assert_eq!(s.seconds, 200);
        assert!((s.average - (38.0 * 120.0 + 60.0) / 40.0).abs() < 1e-9);
        assert_eq!(s.low, Some(30.0), "the slowest 5% of 40 readings");
        // Too short: no card; short: no slowest 5%.
        assert_eq!(of_log(&reading(5, 60.0), "x"), None);
        let short: String = (1..=8).map(|n| reading(n * 5, 60.0) + "\n").collect();
        assert_eq!(of_log(&short, "x").and_then(|s| s.low), None);
        assert_eq!(began_of(Path::new("run-2026-12-18_21-14-05-play-2.txt")).as_deref(), Some("2026-12-18 21:14"));
        assert_eq!(began_of(Path::new("run-1765-play.txt")), None);
    }

    #[test]
    fn the_badge_takes_the_last_peak_line() {
        let log = "2026-12-19T20:00:05Z  INFO cmac_gpu::peakmem: peak memory: the card's own 6100 MB, the PC's 4000 MB (the most in use so far)
2026-12-19T20:01:05Z  INFO mudskipper_gpu::peakmem: peak memory: the card's own 9800 MB, the PC's 6150 MB (the most in use so far)
2026-12-19T20:02:00Z  INFO cmac_gpu::host: 60.0 fps";
        assert_eq!(peak_of(log), Some(Peak { card_mb: 9800, pc_mb: 6150 }));
        assert_eq!(peak_of("no such line"), None);
        assert_eq!(peak_of("peak memory: the card's own lots"), None);
    }
}
