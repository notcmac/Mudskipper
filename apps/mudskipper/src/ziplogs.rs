//! `mudskipper zip-logs`: the newest logs, recordings and settings in one
//! `.zip` for a bug report, with the Windows user and computer names taken
//! out of every file. Ported from larp (cnf-amd 2026.12.05-amd-4.2,
//! `apps/larp/src/ziplogs.rs`, GPL-3.0-or-later), for Mudskipper's user
//! folder (`%LOCALAPPDATA%\mudskipper`).
//!
//! In the zip: `support.txt` (the last run in numbers and fixed words only,
//! with its Observe markers: `crate::support`, 2026-12-06),
//! `logs/launcher-output.txt`, the newest three play logs, the
//! newest two recordings (F2), the launcher's and the overlay's settings
//! (`launcher.txt`, `overlay.txt`) and each title's `crashes.log`. Each
//! file is cut to its last 32 MiB. Crash dumps are left out (they hold
//! memory, names and paths that cannot be taken out); their folder is
//! named so they can be sent apart when asked for. The zip is written to
//! the user folder; nothing is sent anywhere.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

/// The most of one file the zip takes (its end: what came last).
const MOST: usize = 32 << 20;

/// `text` with the Windows user name (in paths and alone) and the
/// computer name replaced.
fn sanitize_text(input: &str, user: Option<&str>, computer: Option<&str>) -> String {
    let mut out = input.to_owned();
    if let Some(user) = user.filter(|u| u.len() >= 2) {
        for (from, to) in [
            (format!("C:\\Users\\{user}"), "C:\\Users\\<user>".to_owned()),
            (format!("c:\\users\\{user}"), "c:\\users\\<user>".to_owned()),
            (format!("C:/Users/{user}"), "C:/Users/<user>".to_owned()),
            (format!("c:/users/{user}"), "c:/users/<user>".to_owned()),
            (format!("\\\\Users\\\\{user}"), "\\\\Users\\\\<user>".to_owned()),
        ] {
            out = out.replace(&from, &to);
        }
        out = replace_word(&out, user, "<user>");
    }
    if let Some(computer) = computer.filter(|c| c.len() >= 3) {
        out = replace_word(&out, computer, "<computer>");
    }
    out
}

/// Replaces `word` wherever it stands, in any case.
fn replace_word(text: &str, word: &str, with: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let wanted = word.to_ascii_lowercase();
    if wanted.is_empty() || !lower.contains(&wanted) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    // ASCII lower-casing keeps every byte offset, and a UTF-8 match starts
    // and ends on character boundaries.
    while let Some(found) = lower[at..].find(&wanted) {
        let start = at + found;
        out.push_str(&text[at..start]);
        out.push_str(with);
        at = start + wanted.len();
    }
    out.push_str(&text[at..]);
    out
}

fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        std::array::from_fn(|i| (0..8).fold(i as u32, |c, _| if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 }))
    });
    !data.iter().fold(0xFFFF_FFFFu32, |c, &b| table[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8))
}

/// Writes an uncompressed (stored) ZIP of `(name, bytes)` entries.
fn write_zip(dest: &Path, entries: &[(String, Vec<u8>)]) -> Result<()> {
    let mut f = std::io::BufWriter::new(fs::File::create(dest).with_context(|| format!("creating {}", dest.display()))?);
    let mut central = Vec::new();
    let mut offset = 0u32;
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let size = u32::try_from(data.len()).context("a file over 4 GiB")?;
        let mut local = Vec::with_capacity(30 + name_bytes.len());
        local.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes()); // version needed
        local.extend_from_slice(&0x0800u16.to_le_bytes()); // flags: UTF-8 names
        local.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        local.extend_from_slice(&0u16.to_le_bytes()); // time
        local.extend_from_slice(&0x21u16.to_le_bytes()); // date: 1980-01-01
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes()); // extra
        local.extend_from_slice(name_bytes);
        f.write_all(&local)?;
        f.write_all(data)?;
        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // made by
        central.extend_from_slice(&20u16.to_le_bytes()); // needed
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0x21u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
        central.extend_from_slice(&0u32.to_le_bytes()); // external attributes
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
        offset = offset
            .checked_add((local.len() + data.len()) as u32)
            .context("the zip would pass 4 GiB")?;
    }
    let count = entries.len() as u16;
    f.write_all(&central)?;
    f.write_all(&0x0605_4B50u32.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    f.write_all(&count.to_le_bytes())?;
    f.write_all(&count.to_le_bytes())?;
    f.write_all(&(central.len() as u32).to_le_bytes())?;
    f.write_all(&offset.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    f.flush()?;
    Ok(())
}

/// The files in `dir` whose names start with `prefix`, newest first.
fn newest(dir: &Path, prefix: &str, count: usize) -> Vec<PathBuf> {
    let Ok(read) = fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<(SystemTime, PathBuf)> = read
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .filter(|(_, p)| p.is_file())
        .collect();
    // Newest first (by key, as CI's clippy asks, 2026-12-06).
    found.sort_by_key(|e| std::cmp::Reverse(e.0));
    found.into_iter().take(count).map(|(_, p)| p).collect()
}

/// A text file's last [`MOST`] bytes, cleaned.
fn cleaned(path: &Path, user: Option<&str>, computer: Option<&str>) -> Option<Vec<u8>> {
    let bytes = fs::read(path).ok()?;
    let tail = &bytes[bytes.len().saturating_sub(MOST)..];
    let mut text = String::from_utf8_lossy(tail).into_owned();
    if tail.len() < bytes.len() {
        text.insert_str(0, &format!("[zip-logs: the first {} bytes were left out]\n", bytes.len() - tail.len()));
    }
    Some(sanitize_text(&text, user, computer).into_bytes())
}

/// The cleaned files of the user folder `home` for a zip (named as in it),
/// and the crash dump folders left out. (Split from [`run`] on 2026-12-06 so
/// that [`bug_report`] takes the same files.)
fn collect(home: &Path, user: Option<&str>, computer: Option<&str>) -> (Vec<(String, Vec<u8>)>, Vec<PathBuf>) {
    let mut wanted: Vec<(String, PathBuf)> = Vec::new();
    let logs = home.join("logs");
    wanted.push(("logs/launcher-output.txt".into(), logs.join("launcher-output.txt")));
    for p in newest(&logs, "play-", 3) {
        wanted.push((format!("logs/{}", p.file_name().unwrap_or_default().to_string_lossy()), p));
    }
    // The new AMD engine's own frame logs (MUD_AMD_ENGINE=new, 2026-12-08):
    // a normal run is a test run without F2.
    for p in newest(&logs, "frames-", 3) {
        wanted.push((format!("logs/{}", p.file_name().unwrap_or_default().to_string_lossy()), p));
    }
    for p in newest(&home.join("recordings"), "recording-", 2) {
        wanted.push((format!("recordings/{}", p.file_name().unwrap_or_default().to_string_lossy()), p));
    }
    // With MUD_SETTINGS_STORE=1 the settings are in the one store (2026-12-07,
    // plan UI-2); each is left out when it is not there.
    for name in ["launcher.txt", "overlay.txt", "settings.ini"] {
        wanted.push((name.into(), home.join(name)));
    }
    let mut dumps = Vec::new();
    if let Ok(read) = fs::read_dir(home.join("data")) {
        for title in read.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            let id = title.file_name().unwrap_or_default().to_string_lossy().into_owned();
            wanted.push((format!("data/{id}/crashes.log"), title.join("crashes.log")));
            if title.join("dumps").is_dir() {
                dumps.push(title.join("dumps"));
            }
        }
    }
    let entries =
        wanted.into_iter().filter(|(_, p)| p.is_file()).filter_map(|(name, p)| Some((name, cleaned(&p, user, computer)?))).collect();
    (entries, dumps)
}

pub fn run() -> Result<()> {
    let home = mudskipper_core::config::user_dir().context("no LOCALAPPDATA")?;
    let user = std::env::var("USERNAME").ok();
    let computer = std::env::var("COMPUTERNAME").ok();
    let (user, computer) = (user.as_deref(), computer.as_deref());
    let logs = home.join("logs");
    let (mut entries, dumps) = collect(&home, user, computer);
    // The last run's sanitised report, numbers and fixed words only, with
    // the Observe markers (the master plan's S3.7, 2026-12-06).
    if let Some(report) = crate::support::of_last_run(&logs) {
        entries.insert(0, ("support.txt".into(), report.into_bytes()));
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let zip = home.join(format!("mudskipper-logs-{stamp}.zip"));
    write_zip(&zip, &entries)?;
    for (name, _) in &entries {
        println!("in the zip: {name}");
    }
    if entries.is_empty() {
        println!("No logs found yet.");
    }
    for dir in &dumps {
        println!("crash dumps (not in the zip; they hold names and paths): {}", sanitize_text(&dir.display().to_string(), user, computer));
    }
    let kb = fs::metadata(&zip).map_or(0, |m| m.len()).div_ceil(1024);
    println!("Logs zipped ({kb} KB, Windows user and computer names taken out): {}", zip.display());
    Ok(())
}

/// The launcher's "SEND A BUG REPORT" (the master plan's S3.7, added
/// 2026-12-06): [`run`]'s files, `support.txt` and what `mudskipper doctor`
/// printed (`doctor`, cleaned as the rest), all in one folder named as the
/// bug reports' are (`<date>_<card>`, the card the game runs on, `card`), so
/// the zip unpacks straight into a `bug_reports\new` folder. Written to the
/// user folder (the zip's path is returned); nothing is sent anywhere. Crash
/// dumps are left out, as by [`run`].
pub fn bug_report(card: &str, doctor: &str) -> Result<PathBuf> {
    let home = mudskipper_core::config::user_dir().context("no LOCALAPPDATA")?;
    let user = std::env::var("USERNAME").ok();
    let computer = std::env::var("COMPUTERNAME").ok();
    let (user, computer) = (user.as_deref(), computer.as_deref());
    let (mut entries, _dumps) = collect(&home, user, computer);
    if let Some(report) = crate::support::of_last_run(&home.join("logs")) {
        entries.insert(0, ("support.txt".into(), report.into_bytes()));
    }
    if !doctor.trim().is_empty() {
        entries.insert(0, ("doctor.txt".into(), sanitize_text(doctor, user, computer).into_bytes()));
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let folder = format!("{}_{}", date(now), topic(card));
    let entries: Vec<(String, Vec<u8>)> = entries.into_iter().map(|(name, bytes)| (format!("{folder}/{name}"), bytes)).collect();
    let zip = home.join(format!("bug-report-{folder}-{now}.zip"));
    fs::create_dir_all(&home)?;
    write_zip(&zip, &entries)?;
    Ok(zip)
}

/// The UTC date of `secs` after 1970, as `YYYY-MM-DD` (the bug reports'
/// folders; days to a civil date, H. Hinnant's method).
fn date(secs: u64) -> String {
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// A card's name as the bug reports' folders give it (`rx9070xt`,
/// `rtx4060`): its model, without the maker's words.
fn topic(card: &str) -> String {
    const MAKERS: [&str; 8] = ["nvidia", "geforce", "amd", "radeon", "intel", "r", "tm", "graphics"];
    let lower = card.to_ascii_lowercase();
    let model: String = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty() && !MAKERS.contains(w))
        .collect::<Vec<_>>()
        .concat()
        .chars()
        .take(24)
        .collect();
    if model.is_empty() { "unknown-card".to_owned() } else { model }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bug report's folder: `<date>_<card>`, as `bug_reports\reviewed`'s
    /// (S3.7, 2026-12-06).
    #[test]
    fn a_bug_report_is_named_by_its_date_and_card() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_796_583_730), "2026-12-06");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(topic("AMD Radeon RX 9070 XT"), "rx9070xt");
        assert_eq!(topic("NVIDIA GeForce RTX 4060"), "rtx4060");
        assert_eq!(topic("NVIDIA GeForce RTX 5070 Ti"), "rtx5070ti");
        assert_eq!(topic("Intel(R) Arc(TM) A770 Graphics"), "arca770");
        assert_eq!(topic(""), "unknown-card");
    }

    #[test]
    fn the_crc_is_the_zip_one() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn user_and_computer_names_are_taken_out() {
        let text = "C:\\Users\\Pat\\AppData c:/users/Pat/x user=PAT on DESKTOP-1A host desktop-1a, Ünï Pat";
        let clean = sanitize_text(text, Some("Pat"), Some("DESKTOP-1A"));
        assert!(!clean.to_ascii_lowercase().contains("pat"), "{clean}");
        assert!(!clean.to_ascii_lowercase().contains("desktop-1a"), "{clean}");
        assert!(clean.contains("C:\\Users\\<user>\\AppData"));
        assert!(clean.contains("Ünï <user>"));
        // Too short to take out safely.
        assert_eq!(sanitize_text("a b", Some("a"), Some("b")), "a b");
    }

    #[test]
    fn the_zip_names_each_file_and_ends_with_its_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.zip");
        let entries = vec![("a.txt".to_owned(), b"one".to_vec()), ("logs/b.log".to_owned(), b"two!".to_vec())];
        write_zip(&path, &entries).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], &0x0403_4B50u32.to_le_bytes());
        let end = &bytes[bytes.len() - 22..];
        assert_eq!(&end[..4], &0x0605_4B50u32.to_le_bytes());
        assert_eq!(u16::from_le_bytes([end[10], end[11]]), 2);
        let directory = u32::from_le_bytes(end[16..20].try_into().unwrap()) as usize;
        assert_eq!(&bytes[directory..directory + 4], &0x0201_4B50u32.to_le_bytes());
        // The first file's bytes follow its header and name.
        assert_eq!(&bytes[30 + 5..30 + 5 + 3], b"one");
    }
}
