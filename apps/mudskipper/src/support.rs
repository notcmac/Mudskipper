//! `support.txt`: a sanitised report of the last run for a bug report, the
//! master plan's S3.7 (added 2026-12-06 evening). Ported from SmokinDoinkV1
//! (`scripts/support-log.ps1` and `Observe.ps1`, GPL-3.0-or-later): fixed
//! wording and bounded numbers only, never a line of the log, so no user
//! name, path or anything else a log holds can leave in it. Both engines'
//! once-a-few-seconds stats lines are read: Mudskipper's and larp's share
//! their shape (`fps, … ms/frame … draws/frame … dropped … without a host
//! pipeline (… being made)`).
//!
//! Observe markers: `mudskipper observe <what>`, while the game runs, keeps
//! the time and one of [`OBSERVATIONS`] in `logs\observations.txt`; the
//! report gives each one that falls inside the run as seconds into it.
//!
//! Opt-in: made only when the player asks for the logs (`zip-logs`), and put
//! in that zip; nothing is sent anywhere.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};

/// What a player can mark (SmokinDoinkV1's nine, and four of the faults
/// open on this project's two engines: hitches, flicker, colour banding and
/// wrong water).
pub const OBSERVATIONS: [&str; 13] = [
    "scene_visible",
    "scene_blank",
    "face_corrupt",
    "face_clear",
    "geometry_stretched",
    "texture_corrupt",
    "reflection_cloudy",
    "reflection_clear",
    "dialogue_animation_visible",
    "hitch",
    "flicker",
    "colour_banding",
    "water_wrong",
];

/// The markers' file in the logs folder.
pub const OBSERVATIONS_FILE: &str = "observations.txt";

/// The most stats rows and markers kept (an hour at one row each five
/// seconds is 720).
const MOST_ROWS: usize = 4_000;

/// `line` without its terminal colour codes (`ESC [ … m`).
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Days from 1970-01-01 to a date (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The Unix second of a line's leading stamp (`2026-12-06T19:02:10.8Z`).
fn stamp(line: &str) -> Option<i64> {
    let s = line.get(..20)?;
    let b = s.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let days = days_from_civil(n(0..4)?, n(5..7)?, n(8..10)?);
    Some(days * 86_400 + n(11..13)? * 3_600 + n(14..16)? * 60 + n(17..19)?)
}

/// The number that ends just before `end` in `text` (a word of its own).
fn number_before(text: &str, end: usize) -> Option<f64> {
    let word = text.get(..end)?.rsplit([' ', '(']).next()?;
    word.parse::<f64>().ok().filter(|v| v.is_finite() && (0.0..1e9).contains(v))
}

/// A stats line's frames a second, ms a frame, draws a frame, draws dropped
/// without a host pipeline and pipelines being made.
fn stats(line: &str) -> Option<[f64; 5]> {
    let fps_at = line.find(" fps, ")?;
    let ms_at = fps_at + line[fps_at..].find(" ms/frame")?;
    let draws_at = line.find(" draws/frame")?;
    const WITHOUT: &str = " without a host pipeline (";
    let without_at = line.find(WITHOUT)?;
    let after = &line[without_at + WITHOUT.len()..];
    let making_end = after.find(" being made)")?;
    Some([
        number_before(line, fps_at)?,
        number_before(line, ms_at)?,
        number_before(line, draws_at)?,
        number_before(line, without_at)?,
        number_before(after, making_end)?,
    ])
}

/// The report for the run whose output is `log`, with the markers kept in
/// `observations` (`<Unix second>,<what>` a line).
pub fn report(log: &str, observations: &str) -> String {
    let keys = ["warnings", "errors", "device_removed", "pipeline_failures", "panics", "out_of_memory"];
    let mut totals = [0usize; 6];
    let mut frames: Vec<String> = Vec::new();
    let (mut first, mut last) = (None::<i64>, None::<i64>);
    let (mut mudskipper, mut larp) = (false, false);
    for raw in log.lines() {
        let line = plain(raw);
        if let Some(at) = stamp(&line) {
            first = first.or(Some(at));
            last = Some(at);
        }
        let level = line.split_whitespace().nth(1).unwrap_or_default();
        totals[0] += usize::from(level == "WARN");
        totals[1] += usize::from(level == "ERROR");
        totals[2] += usize::from(["DXGI_ERROR_DEVICE_REMOVED", "DXGI_ERROR_DEVICE_HUNG", "DXGI_ERROR_DEVICE_RESET"].iter().any(|e| line.contains(e)));
        totals[3] += usize::from(
            line.contains("host pipeline") && ["failed", "could not", "not implemented"].iter().any(|w| line.contains(w)),
        );
        totals[4] += usize::from(line.contains("panicked at"));
        let lower = line.to_ascii_lowercase();
        totals[5] += usize::from(
            lower.contains("out of memory") || lower.contains("0x8007000e") || (lower.contains("memory allocation") && lower.contains("failed")),
        );
        mudskipper |= line.contains("mudskipper_gpu::");
        larp |= line.contains("larp_gpu::");
        if let Some([fps, ms, draws, dropped, making]) = stats(&line)
            && frames.len() < MOST_ROWS
        {
            let seconds = match (first, stamp(&line)) {
                (Some(first), Some(at)) => (at - first).max(0),
                _ => 0,
            };
            frames.push(format!("{seconds},{fps:.1},{ms:.1},{draws:.0},{dropped:.0},{making:.0}"));
        }
    }
    let engine = match (mudskipper, larp) {
        (true, false) => "mudskipper",
        (false, true) => "larp",
        (true, true) => "both",
        (false, false) => "unknown",
    };
    let mut out = vec!["Mudskipper support report".to_owned(), format!("engine={engine}")];
    out.push(format!("run_s={}", match (first, last) {
        (Some(first), Some(last)) => (last - first).max(0).to_string(),
        _ => "unavailable".to_owned(),
    }));
    for (key, total) in keys.iter().zip(totals) {
        out.push(format!("{key}={total}"));
    }
    out.push("elapsed_s,render_fps,frame_ms,draws,missing_pipeline_draws,pipelines_building".to_owned());
    out.extend(frames);
    out.push("elapsed_s,observation".to_owned());
    // Markers inside the run (a minute's grace at its end) only: an earlier
    // run's are left out.
    if let (Some(first), Some(last)) = (first, last) {
        for line in observations.lines().take(MOST_ROWS) {
            let Some((at, what)) = line.trim().split_once(',') else { continue };
            let Some(at) = at.parse::<i64>().ok().filter(|&at| at >= first && at <= last + 60) else { continue };
            if let Some(what) = OBSERVATIONS.iter().find(|&&o| o == what) {
                out.push(format!("{},{what}", at - first));
            }
        }
    }
    out.join("\n") + "\n"
}

/// `mudskipper observe <what>`: keeps the time and `what` in the markers'
/// file, its newest 200 lines only.
pub fn observe(what: &str) -> Result<()> {
    let Some(what) = OBSERVATIONS.iter().find(|&&o| o.eq_ignore_ascii_case(what.trim())) else {
        anyhow::bail!("not one of the observations: {}", OBSERVATIONS.join(", "));
    };
    let logs = mudskipper_core::config::user_dir().context("no LOCALAPPDATA")?.join("logs");
    std::fs::create_dir_all(&logs)?;
    let path = logs.join(OBSERVATIONS_FILE);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    let lines: Vec<&str> = kept.lines().collect();
    let mut file = std::fs::File::create(&path)?;
    for line in &lines[lines.len().saturating_sub(199)..] {
        writeln!(file, "{line}")?;
    }
    writeln!(file, "{now},{what}")?;
    println!("marked: {what}");
    Ok(())
}

/// The report for the last run in the logs folder `logs` (for `zip-logs`).
pub fn of_last_run(logs: &Path) -> Option<String> {
    let log = std::fs::read(logs.join("launcher-output.txt")).ok()?;
    let observations = std::fs::read_to_string(logs.join(OBSERVATIONS_FILE)).unwrap_or_default();
    Some(report(&String::from_utf8_lossy(&log), &observations))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_are_unix_seconds() {
        assert_eq!(stamp("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(stamp("2026-12-06T19:02:10.824574Z INFO"), Some(1_796_583_730));
        assert_eq!(stamp("not a stamp at all here"), None);
    }

    #[test]
    fn the_report_keeps_numbers_and_fixed_words_only() {
        let log = "\u{1b}[2m2026-12-06T19:02:10.824574Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[2mlarp_gpu::host\u{1b}[0m: 306.4 fps, \
                   3.3 ms/frame (0.1 ms preparing: copies 0.0 ms 0.0 MB; 0.0 ms on the GPU; 0.0 ms copying back 0.0 MB), 1 \
                   draws/frame; dropped per frame: 0 without a host pipeline (919 being made), 0 indirect executions\n\
                   2026-12-06T19:02:12Z  WARN larp_gpu::host: C:\\Users\\Pat\\secret.txt could not be opened\n\
                   2026-12-06T19:02:15Z  INFO mudskipper_gpu::host: 59.9 fps, 16.7 ms/frame (2.0 preparing: copies 0.1 ms \
                   0.2 MB, textures 0.3 ms 1.0 MB; 12.0 on the GPU; 0.0 copying back 0.0 MB), 2400 draws/frame, dropped 3 \
                   without a host pipeline (12 being made) and 0 indirect\n\
                   2026-12-06T19:02:20Z ERROR larp_gpu::host: DXGI_ERROR_DEVICE_REMOVED\n";
        let marks = "1796583700,hitch\n1796583735,flicker\n1796583736,rm -rf\n1796583736,Pat's desktop\n";
        let r = report(log, marks);
        assert!(r.starts_with("Mudskipper support report\nengine=both\nrun_s=10\n"), "{r}");
        assert!(r.contains("warnings=1\nerrors=1\ndevice_removed=1\n"), "{r}");
        assert!(r.contains("\n0,306.4,3.3,1,0,919\n5,59.9,16.7,2400,3,12\n"), "{r}");
        // A marker before the run, and ones not on the list, are left out.
        assert!(r.ends_with("elapsed_s,observation\n5,flicker\n"), "{r}");
        // Nothing of the log's own text.
        for word in ["Pat", "secret", "Users", "rm -rf", "opened"] {
            assert!(!r.contains(word), "{word} in {r}");
        }
    }

    #[test]
    fn an_empty_log_says_so() {
        let r = report("", "");
        assert!(r.contains("engine=unknown\nrun_s=unavailable\n"), "{r}");
    }
}
