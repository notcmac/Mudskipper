//! `support.txt`: a sanitised report of the last run for a bug report, the
//! master plan's S3.7 (added 2026-12-06 evening). Ported from SmokinDoinkV1
//! (`scripts/support-log.ps1` and `Observe.ps1`, GPL-3.0-or-later): fixed
//! wording and bounded numbers only, never a line of the log, so no user
//! name, path or anything else a log holds can leave in it. Both engines'
//! once-a-few-seconds stats lines are read: Mudskipper's and cmac's share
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
pub(crate) fn plain(line: &str) -> String {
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
pub(crate) fn stamp(line: &str) -> Option<i64> {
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
pub(crate) fn stats(line: &str) -> Option<[f64; 5]> {
    let fps_at = line.find(" fps, ")?;
    let ms_at = fps_at + line[fps_at..].find(" ms/frame")?;
    let draws_at = line.find(" draws/frame")?;
    const WITHOUT: &str = " without a host pipeline (";
    let without_at = line.find(WITHOUT)?;
    let after = &line[without_at + WITHOUT.len()..];
    // "(N being made)" or, since the left-out count joined it, "(N being
    // made, M left out so far)": the 7 Dec AMD report's fps table was empty
    // because only the first was read (Round 5 R5-1.7, 2026-12-07).
    let making_end = after.find(" being made")?;
    Some([
        number_before(line, fps_at)?,
        number_before(line, ms_at)?,
        number_before(line, draws_at)?,
        number_before(line, without_at)?,
        number_before(after, making_end)?,
    ])
}

/// Whether a log line tells of a real out-of-memory error: `E_OUTOFMEMORY`
/// (`0x8007000E`), an allocation or `VirtualAlloc` that failed, or the
/// pager's commit refused. Not every line with the words "out of memory":
/// the 7 Dec AMD report counted 576, all of them a per-frame status line
/// (`MUD_COPIES_IN_PLACE`) and none an error (Round 5 R5-1.7, 2026-12-07).
fn out_of_memory(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("e_outofmemory")
        || lower.contains("0x8007000e")
        || (lower.contains("memory allocation") && lower.contains("failed"))
        || (lower.contains("virtualalloc") && lower.contains("failed"))
        || lower.contains("refused to commit")
}

/// What a log line shows of the run, in the words a player marks with
/// (Round 5 R5-1.7, 2026-12-07: the observations table was empty, as no
/// player marks while playing): a hang dump is a `hitch`, a texture found
/// changed since its upload a `flicker` (R5-1.4's warning; Mudskipper's,
/// cmac has no such look).
fn seen_in_log(line: &str) -> Option<&'static str> {
    if line.contains("no frame begun for") {
        Some("hitch")
    } else if line.contains("was found changed since its upload") {
        Some("flicker")
    } else {
        None
    }
}

/// The report for the run whose output is `log`, with the markers kept in
/// `observations` (`<Unix second>,<what>` a line).
pub fn report(log: &str, observations: &str) -> String {
    let keys = ["warnings", "errors", "device_removed", "pipeline_failures", "panics", "out_of_memory"];
    let mut totals = [0usize; 6];
    let mut frames: Vec<String> = Vec::new();
    // What the log shows, by Unix second: one of a kind a second (R5-1.7).
    let mut seen: Vec<(i64, &'static str)> = Vec::new();
    let (mut first, mut last) = (None::<i64>, None::<i64>);
    let (mut mudskipper, mut cmac) = (false, false);
    for raw in log.lines() {
        let line = plain(raw);
        let at = stamp(&line);
        if let Some(at) = at {
            first = first.or(Some(at));
            last = Some(at);
        }
        if let (Some(at), Some(what)) = (at, seen_in_log(&line))
            && seen.len() < MOST_ROWS
            && !seen.contains(&(at, what))
        {
            seen.push((at, what));
        }
        let level = line.split_whitespace().nth(1).unwrap_or_default();
        totals[0] += usize::from(level == "WARN");
        totals[1] += usize::from(level == "ERROR");
        totals[2] += usize::from(["DXGI_ERROR_DEVICE_REMOVED", "DXGI_ERROR_DEVICE_HUNG", "DXGI_ERROR_DEVICE_RESET"].iter().any(|e| line.contains(e)));
        totals[3] += usize::from(
            line.contains("host pipeline") && ["failed", "could not", "not implemented"].iter().any(|w| line.contains(w)),
        );
        totals[4] += usize::from(line.contains("panicked at"));
        totals[5] += usize::from(out_of_memory(&line));
        mudskipper |= line.contains("mudskipper_gpu::");
        cmac |= line.contains("cmac_gpu::");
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
    let engine = match (mudskipper, cmac) {
        (true, false) => "mudskipper",
        (false, true) => "cmac",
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
    // Who said it: the player's marker, or the log (R5-1.7, 2026-12-07).
    out.push("elapsed_s,observation,from".to_owned());
    // Markers inside the run (a minute's grace at its end) only: an earlier
    // run's are left out. With what the log shows, in time order.
    if let (Some(first), Some(last)) = (first, last) {
        let mut rows: Vec<(i64, &str, &str)> = Vec::new();
        for line in observations.lines().take(MOST_ROWS) {
            let Some((at, what)) = line.trim().split_once(',') else { continue };
            let Some(at) = at.parse::<i64>().ok().filter(|&at| at >= first && at <= last + 60) else { continue };
            if let Some(what) = OBSERVATIONS.iter().find(|&&o| o == what) {
                rows.push((at - first, what, "player"));
            }
        }
        rows.extend(seen.iter().map(|&(at, what)| ((at - first).max(0), what, "log")));
        rows.sort_by_key(|&(at, _, from)| (at, from));
        out.extend(rows.into_iter().map(|(at, what, from)| format!("{at},{what},{from}")));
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
    // The newest run's own output (2026-12-12, `crate::launcher::latest_output`).
    let log = std::fs::read(crate::launcher::latest_output(logs)).ok()?;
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
        let log = "\u{1b}[2m2026-12-06T19:02:10.824574Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[2mcmac_gpu::host\u{1b}[0m: 306.4 fps, \
                   3.3 ms/frame (0.1 ms preparing: copies 0.0 ms 0.0 MB; 0.0 ms on the GPU; 0.0 ms copying back 0.0 MB), 1 \
                   draws/frame; dropped per frame: 0 without a host pipeline (919 being made), 0 indirect executions\n\
                   2026-12-06T19:02:12Z  WARN cmac_gpu::host: C:\\Users\\Pat\\secret.txt could not be opened\n\
                   2026-12-06T19:02:15Z  INFO mudskipper_gpu::host: 59.9 fps, 16.7 ms/frame (2.0 preparing: copies 0.1 ms \
                   0.2 MB, textures 0.3 ms 1.0 MB; 12.0 on the GPU; 0.0 copying back 0.0 MB), 2400 draws/frame, dropped 3 \
                   without a host pipeline (12 being made) and 0 indirect\n\
                   2026-12-06T19:02:20Z ERROR cmac_gpu::host: DXGI_ERROR_DEVICE_REMOVED\n";
        let marks = "1796583700,hitch\n1796583735,flicker\n1796583736,rm -rf\n1796583736,Pat's desktop\n";
        let r = report(log, marks);
        assert!(r.starts_with("Mudskipper support report\nengine=both\nrun_s=10\n"), "{r}");
        assert!(r.contains("warnings=1\nerrors=1\ndevice_removed=1\n"), "{r}");
        assert!(r.contains("\n0,306.4,3.3,1,0,919\n5,59.9,16.7,2400,3,12\n"), "{r}");
        // A marker before the run, and ones not on the list, are left out.
        assert!(r.ends_with("elapsed_s,observation,from\n5,flicker,player\n"), "{r}");
        // Nothing of the log's own text.
        for word in ["Pat", "secret", "Users", "rm -rf", "opened"] {
            assert!(!r.contains(word), "{word} in {r}");
        }
    }

    /// The 7 Dec AMD report (Round 5 R5-1.7, 2026-12-07): its stats lines
    /// say "(N being made, M left out so far)", its per-frame status lines
    /// hold the words "out of memory" without being errors, and its hang
    /// dumps and changed textures were in no table. (Numbers made up; the
    /// lines' shape is the run's.)
    #[test]
    fn the_7_dec_report_has_its_rows_and_counts_only_real_out_of_memory() {
        let log = "2026-12-07T19:58:37.9Z  INFO mudskipper_gpu::host: 164.9 fps, 6.1 ms/frame (0.0 preparing), 3 \
                   draws/frame, dropped 2 without a host pipeline (7 being made, 1 left out so far) and 0 indirect\n\
                   2026-12-07T19:58:38Z  INFO mudskipper_gpu::host: title buffer copies at their place in the lists, \
                   per frame (MUD_COPIES_IN_PLACE): 1.0 of 2.0 KB, 0.5 of them out of memory in place\n\
                   2026-12-07T19:58:39Z  WARN mudskipper_gpu::draw: a texture picked by index was found changed since \
                   its upload by a look at its bytes\n\
                   2026-12-07T19:58:39Z  WARN mudskipper_gpu::draw: a texture picked by index was found changed since \
                   its upload by a look at its bytes\n\
                   2026-12-07T19:58:40Z ERROR mudskipper_gpu::host: CreateHeap failed: (0x8007000E)\n\
                   2026-12-07T19:58:41Z ERROR mudskipper: memory allocation of 1048576 bytes failed\n\
                   2026-12-07T19:58:42Z  WARN mudskipper_hle::pager: pager (MUD_PAGER): the host refused to commit \
                   pages of the arena; the hand-out is refused\n\
                   2026-12-07T19:59:02Z  WARN mudskipper_loader::minidump: Mudskipper: no frame begun for 20 s (still \
                   frame 16808): every thread's stack in a file\n";
        let r = report(log, "");
        assert!(r.contains("\n0,164.9,6.1,3,2,7\n"), "{r}");
        assert!(r.contains("out_of_memory=3\n"), "{r}");
        // The two changed textures in one second are one row.
        assert!(r.ends_with("elapsed_s,observation,from\n2,flicker,log\n25,hitch,log\n"), "{r}");
        assert!(!out_of_memory("per frame (MUD_COPIES_IN_PLACE): 0.5 of them out of memory in place"));
        assert!(out_of_memory("E_OUTOFMEMORY") && out_of_memory("VirtualAlloc for import stubs failed: 8"));
    }

    #[test]
    fn an_empty_log_says_so() {
        let r = report("", "");
        assert!(r.contains("engine=unknown\nrun_s=unavailable\n"), "{r}");
    }
}
