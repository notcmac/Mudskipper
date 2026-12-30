//! `mudskipper zip-logs`: the newest logs, recordings and settings in one `.zip` for a
//! bug report, each file without what says who sent it (`crate::launcher::redact`).
//!
//! In the zip: `support.txt` (the last run in numbers and fixed words only,
//! with its Observe markers: `crate::support`, 2026-12-06),
//! `logs/launcher-output.txt`, the newest three play logs (and, since
//! 2026-12-22, the newest three plays' own outputs, `run-*-play.txt`), the
//! newest two recordings (F2), the launcher's and the overlay's settings
//! (`launcher.txt`, `overlay.txt`) and each title's `crashes.log`. Each
//! file is cut to its last 32 MiB. Crash dumps are left out (they hold
//! memory, names and paths that cannot be taken out); their folder is
//! named so they can be sent apart when asked for. The zip is written to
//! the user folder; nothing is sent anywhere.
//!
//! Since 2026-12-11 every file is deflated (zlib-rs, already
//! the workspace's), and the launcher's bug report goes to the Desktop and
//! keeps under [`BUG_REPORT_BUDGET`] by taking less of each file's end.

use std::borrow::Cow;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

use crate::launcher::redact::Redactor;

/// The most of one file the zip takes (its end: what came last).
const MOST: usize = 32 << 20;

/// How big a bug report's zip may grow (2026-12-11): small enough for Discord's and most mail's
/// attachments. Where the files deflate to more, each is cut to a shorter
/// end ([`BUG_REPORT_TAILS`]) until it fits.
const BUG_REPORT_BUDGET: usize = 8 << 20;

/// The ends of each file a bug report tries, the longest first
/// (2026-12-11): the last is taken whatever its size.
const BUG_REPORT_TAILS: [usize; 6] = [16 << 20, 8 << 20, 4 << 20, 2 << 20, 1 << 20, 512 << 10];

/// Words the logs have of their own, which name no person: the launcher, its
/// NVIDIA engine, and the accounts Windows or a shop sets up. A user or a
/// computer called so is taken out only as a profile's folder
/// (`C:\Users\<name>`), never where the word stands alone (2026-12-22,
/// [`replace_word`]).
const NOT_A_NAME: [&str; 9] = ["mudskipper", "cmac", "user", "admin", "administrator", "owner", "guest", "default", "public"];

/// Replaces `word`, a Windows user's or a computer's name, where it stands
/// as a word of its own, in any case, and where it is a profile's folder
/// (`Users\<name>`, on any drive, in any case, with `\`, `/` or the doubled
/// `\\` a JSON text has).
///
/// Since 2026-12-22. Until then it was replaced wherever its letters stood,
/// inside other words too, which damaged the logs a bug report zips: where
/// the Windows user is called as the NVIDIA engine is, 2,507 of the
/// 2,876 replacements in one play log were module and switch names
/// (`<user>_gpu::host`, `<user>_SHADER_TRANSLATOR`), and a player called Max
/// had `<user>imum`. Now a match is the name only where no letter, digit or
/// `_` stands beside it and it is no part of a module's path (`::`), and a
/// word of [`NOT_A_NAME`] only as a profile's folder. A name that is also a
/// plain word ("max 4096") is still replaced where it stands alone: the two
/// cannot be told apart, and the name must not stay.
pub(crate) fn replace_word<'a>(text: &'a str, word: &str, with: &str) -> Cow<'a, str> {
    let wanted: Vec<char> = word.chars().map(small).collect();
    let Some(&first) = wanted.first() else { return Cow::Borrowed(text) };
    let own = NOT_A_NAME.iter().any(|own| own.eq_ignore_ascii_case(word));
    let in_a_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::new();
    // (`at`: copied up to here; `from`: looked at up to here.)
    let (mut at, mut from) = (0, 0);
    while let Some(found) = text[from..].find(|c| small(c) == first) {
        let start = from + found;
        // From the match's second character on, where it is not the name.
        from = start + text[start..].chars().next().map_or(1, char::len_utf8);
        let mut rest = text[start..].chars();
        if !wanted.iter().all(|&c| rest.next().is_some_and(|other| small(other) == c)) {
            continue;
        }
        let (before, after) = (&text[..start], rest.as_str());
        // (`%20Pat` is a space and Pat.)
        let sign = before.len().checked_sub(3).and_then(|n| before.get(n..)).is_some_and(|s| s.starts_with('%') && s[1..].bytes().all(|b| b.is_ascii_hexdigit()));
        let whole = (sign || !before.ends_with(in_a_word)) && !after.starts_with(in_a_word);
        let folders = before.trim_end_matches(['\\', '/']);
        let profile = folders.len() < before.len() && folders.len().checked_sub(5).and_then(|n| folders.get(n..)).is_some_and(|f| f.eq_ignore_ascii_case("users"));
        let alone = !own && !before.ends_with("::") && !after.starts_with("::");
        if whole && (profile || alone) {
            out.push_str(&text[at..start]);
            out.push_str(with);
            at = text.len() - after.len();
            from = at;
        }
    }
    if at == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[at..]);
    Cow::Owned(out)
}

/// `c` as a small letter, one for one, in any alphabet (Windows does not tell
/// a name's cases apart): both of the Turkish letters i are an i.
fn small(c: char) -> char {
    match c {
        'A'..='Z' => c.to_ascii_lowercase(),
        '\0'..='\u{7f}' => c,
        'ı' | 'İ' => 'i',
        'ς' => 'σ',
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

/// A zip's checksum of `data` (the Mods page's ZIP mods are read by it too,
/// `launcher::addons::read_zip`, 2026-12-24).
pub(crate) fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        std::array::from_fn(|i| (0..8).fold(i as u32, |c, _| if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 }))
    });
    !data.iter().fold(0xFFFF_FFFFu32, |c, &b| table[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8))
}

/// One file as the zip holds it (2026-12-11: deflated where that makes it
/// smaller, else stored as before).
struct Packed {
    name: String,
    crc: u32,
    /// Its own size.
    size: u32,
    /// 8: deflated; 0: stored.
    method: u16,
    /// What the zip holds of it.
    data: Vec<u8>,
}

/// `data` deflated (raw deflate, as a zip's method 8 holds it; zlib-rs at
/// level 6, the usual balance of size and time, 2026-12-11), or `None` where
/// that does not make it smaller.
fn deflate(data: &[u8]) -> Option<Vec<u8>> {
    if data.is_empty() {
        return None;
    }
    let mut out = vec![0u8; zlib_rs::compress_bound(data.len())];
    // A negative window: no zlib header or checksum, the zip has its own.
    let config = zlib_rs::DeflateConfig { window_bits: -15, ..zlib_rs::DeflateConfig::new(6) };
    let (packed, rc) = zlib_rs::compress_slice(&mut out, data, config);
    (rc == zlib_rs::ReturnCode::Ok && packed.len() < data.len()).then(|| packed.to_vec())
}

/// The `(name, bytes)` entries as the zip holds them.
fn pack(entries: Vec<(String, Vec<u8>)>) -> Result<Vec<Packed>> {
    entries
        .into_iter()
        .map(|(name, bytes)| {
            let crc = crc32(&bytes);
            let size = u32::try_from(bytes.len()).context("a file over 4 GiB")?;
            Ok(match deflate(&bytes) {
                Some(data) => Packed { name, crc, size, method: 8, data },
                None => Packed { name, crc, size, method: 0, data: bytes },
            })
        })
        .collect()
}

/// About how big the zip of `packed` is: its files and their headers twice
/// (the local one and the directory's).
fn zip_size(packed: &[Packed]) -> usize {
    packed.iter().map(|p| p.data.len() + 2 * (46 + p.name.len())).sum::<usize>() + 22
}

/// Writes a ZIP of `(name, bytes)` entries, each deflated where that makes
/// it smaller (stored only until 2026-12-11).
pub(crate) fn write_zip(dest: &Path, entries: Vec<(String, Vec<u8>)>) -> Result<()> {
    write_packed(dest, &pack(entries)?)
}

/// Writes a ZIP of files already packed ([`pack`]).
fn write_packed(dest: &Path, entries: &[Packed]) -> Result<()> {
    let mut f = std::io::BufWriter::new(fs::File::create(dest).with_context(|| format!("creating {}", dest.display()))?);
    let mut central = Vec::new();
    let mut offset = 0u32;
    for Packed { name, crc, size, method, data } in entries {
        let name_bytes = name.as_bytes();
        let (crc, size, method) = (*crc, *size, *method);
        let packed = u32::try_from(data.len()).context("a file over 4 GiB")?;
        let mut local = Vec::with_capacity(30 + name_bytes.len());
        local.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes()); // version needed
        local.extend_from_slice(&0x0800u16.to_le_bytes()); // flags: UTF-8 names
        local.extend_from_slice(&method.to_le_bytes()); // method: deflated or stored (2026-12-11)
        local.extend_from_slice(&0u16.to_le_bytes()); // time
        local.extend_from_slice(&0x21u16.to_le_bytes()); // date: 1980-01-01
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&packed.to_le_bytes()); // its size in the zip
        local.extend_from_slice(&size.to_le_bytes()); // its own size
        local.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes()); // extra
        local.extend_from_slice(name_bytes);
        f.write_all(&local)?;
        f.write_all(data)?;
        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // made by
        central.extend_from_slice(&20u16.to_le_bytes()); // needed
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0x21u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&packed.to_le_bytes());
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

/// The newest three plays' outputs in the logs folder `logs`
/// (`run-<date>_<time>-play.txt`, a second one of the same second
/// `-play-2.txt`: `crate::launcher::start_output`), the newest first, without
/// `taken`: the output the zip has already, also where that is the same file
/// under its second name, `launcher-output.txt` (2026-12-22, [`collect`]).
fn plays(logs: &Path, taken: &Path) -> Vec<PathBuf> {
    // (Two names of one file have one length and one time of writing.)
    let of = |p: &Path| fs::metadata(p).ok().map(|m| (m.len(), m.modified().ok()));
    let taken_is = of(taken);
    newest(logs, "run-", usize::MAX)
        .into_iter()
        .filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            name.ends_with("-play.txt") || name.contains("-play-")
        })
        .filter(|p| p.as_path() != taken && (taken_is.is_none() || of(p.as_path()) != taken_is))
        .take(3)
        .collect()
}

/// A text file's last `most` bytes ([`MOST`], or less for a bug report,
/// 2026-12-11), cleaned line by line as they are read.
fn cleaned(path: &Path, most: usize, redactor: &Redactor) -> Option<Vec<u8>> {
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let left_out = len.saturating_sub(most as u64);
    file.seek(SeekFrom::Start(left_out)).ok()?;
    // (No further than this: the game may write into it at the same time.)
    let mut file = BufReader::with_capacity(1 << 16, file.take(len - left_out));
    let (mut out, mut line) = (Vec::new(), Vec::new());
    if left_out > 0 {
        // The line that was cut goes whole: half a folder is known by nobody.
        let half = file.read_until(b'\n', &mut line).ok()?;
        out.extend_from_slice(format!("[zip-logs: the first {} bytes were left out]\n", left_out + half as u64).as_bytes());
        line.clear();
    }
    while file.read_until(b'\n', &mut line).ok()? > 0 {
        out.extend_from_slice(redactor.text(&String::from_utf8_lossy(&line)).as_bytes());
        line.clear();
    }
    Some(out)
}

/// The end of the cleaned `text`, at most `most` bytes from a line's
/// beginning on: a bug report tries shorter ends until it fits.
fn end_of(text: &[u8], most: usize) -> Vec<u8> {
    if text.len() <= most {
        return text.to_vec();
    }
    let end = &text[text.len() - most..];
    let whole = end.iter().position(|b| *b == b'\n').map_or(end.len(), |at| at + 1);
    [b"[zip-logs: only its end is here]\n", &end[whole..]].concat()
}

/// What stands in front of the logs in every zip: the last run in numbers and
/// fixed words only (the master plan's S3.7, 2026-12-06), and what the short
/// names of the folders are.
fn in_front(logs: &Path, redactor: &Redactor) -> Vec<(String, Vec<u8>)> {
    let report = crate::support::of_last_run(logs).map(|report| ("support.txt".to_owned(), redactor.text(&report).into_bytes()));
    report.into_iter().chain([("folders.txt".to_owned(), redactor.folders_told().into_bytes())]).collect()
}

/// The cleaned files of the user folder `home` for a zip (named as in it),
/// and the crash dump folders left out. (Split from [`run`] on 2026-12-06 so
/// that [`bug_report`] takes the same files.) Each file is cut to its last
/// `most` bytes (2026-12-11: a bug report tries shorter ends until it fits).
fn collect(home: &Path, most: usize, redactor: &Redactor) -> (Vec<(String, Vec<u8>)>, Vec<PathBuf>) {
    let mut wanted: Vec<(String, PathBuf)> = Vec::new();
    let logs = home.join("logs");
    // The newest run's output under its old name (2026-12-12: each run has a
    // file of its own, `crate::launcher::latest_output`).
    wanted.push(("logs/launcher-output.txt".into(), crate::launcher::latest_output(&logs)));
    for p in newest(&logs, "play-", 3) {
        wanted.push((format!("logs/{}", p.file_name().unwrap_or_default().to_string_lossy()), p));
    }
    // 2026-12-22. The newest three plays' own outputs too ([`plays`]). The
    // NVIDIA engine writes no `play-*.log`: a play's whole log is its run's
    // output, and the newest output above is a shader or preparation pass's
    // as soon as one has started after the game (one starts by itself when
    // the launcher comes back), so the play that crashed was not in the zip.
    for p in plays(&logs, &crate::launcher::latest_output(&logs)) {
        wanted.push((format!("logs/{}", p.file_name().unwrap_or_default().to_string_lossy()), p));
    }
    for p in newest(&home.join("recordings"), "recording-", 2) {
        wanted.push((format!("recordings/{}", p.file_name().unwrap_or_default().to_string_lossy()), p));
    }
    // With MUD_SETTINGS_STORE=1 the settings are in the one store (2026-12-07,
    // plan UI-2); each is left out when it is not there.
    // (And the last failure with the choices it had, `launcher::diagnostics`,
    // 2026-12-22.)
    for name in ["launcher.txt", "overlay.txt", "settings.ini", "last-failure.txt"] {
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
    // 2026-12-22. The NVIDIA engine's crash log too: it keeps its titles in
    // `cmac\data` (where `launcher::crash` reads it for the crash box), which
    // was not looked in here, so its crashes were in no bug report.
    if let Ok(read) = fs::read_dir(home.join("cmac").join("data")) {
        for title in read.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            let id = title.file_name().unwrap_or_default().to_string_lossy().into_owned();
            wanted.push((format!("cmac/data/{id}/crashes.log"), title.join("crashes.log")));
            if title.join("dumps").is_dir() {
                dumps.push(title.join("dumps"));
            }
        }
    }
    let entries =
        wanted.into_iter().filter(|(_, p)| p.is_file()).filter_map(|(name, p)| Some((name, cleaned(&p, most, redactor)?))).collect();
    (entries, dumps)
}

pub fn run() -> Result<()> {
    let home = mudskipper_core::config::user_dir().context("no LOCALAPPDATA")?;
    let redactor = crate::launcher::redact::this_pc();
    let logs = home.join("logs");
    let (mut entries, dumps) = collect(&home, MOST, &redactor);
    entries.splice(0..0, in_front(&logs, &redactor));
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let zip = home.join(format!("mudskipper-logs-{stamp}.zip"));
    // (The names first: the zip takes the entries, 2026-12-11.)
    let names: Vec<String> = entries.iter().map(|(name, _)| name.clone()).collect();
    write_zip(&zip, entries)?;
    for name in &names {
        println!("in the zip: {name}");
    }
    if names.iter().all(|name| name == "folders.txt") {
        println!("No logs found yet.");
    }
    for dir in &dumps {
        println!("crash dumps (not in the zip; they hold names and paths): {}", redactor.line(&dir.display().to_string()));
    }
    let kb = fs::metadata(&zip).map_or(0, |m| m.len()).div_ceil(1024);
    println!("Logs zipped ({kb} KB, without names, private folders and addresses): {}", zip.display());
    Ok(())
}

/// The launcher's "SEND A BUG REPORT" (the master plan's S3.7, added
/// 2026-12-06): [`run`]'s files, `support.txt` and what `mudskipper doctor`
/// printed (`doctor`, cleaned as the rest), all in one folder named as the
/// bug reports' are (`<date>_<card>`, the card the game runs on, `card`), so
/// the zip unpacks straight into a `bug_reports\new` folder. Written to the
/// Desktop since 2026-12-11 (the user folder before, and still where Windows names no
/// Desktop), deflated and kept under [`BUG_REPORT_BUDGET`] (the zip's path
/// is returned); nothing is sent anywhere. Crash dumps are left out, as by
/// [`run`].
///
/// Since 2026-12-26 `said` is what goes in front of the logs, each as (file,
/// text): the player's own words, the diagnostics, what `mudskipper doctor`
/// printed. An empty one is left out.
pub fn bug_report(card: &str, said: &[(&str, &str)]) -> Result<PathBuf> {
    let home = mudskipper_core::config::user_dir().context("no LOCALAPPDATA")?;
    let redactor = crate::launcher::redact::this_pc();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let folder = format!("{}_{}", date(now), topic(card));
    // The longest end of each file that keeps the zip under the budget
    // (2026-12-11): a play log of a long session is mostly its last minutes
    // that matter, and its start is said to be left out.
    // (Cleaned once, 2026-12-30: again for every shorter end took its time.)
    let (cleaned, _dumps) = collect(&home, BUG_REPORT_TAILS[0], &redactor);
    let mut packed = Vec::new();
    for (n, &most) in BUG_REPORT_TAILS.iter().enumerate() {
        let logs = cleaned.iter().map(|(name, text)| (name.clone(), end_of(text, most)));
        let entries = first_files(said, &redactor).into_iter().chain(in_front(&home.join("logs"), &redactor)).chain(logs);
        packed = pack(entries.map(|(name, bytes)| (format!("{folder}/{name}"), bytes)).collect())?;
        if zip_size(&packed) <= BUG_REPORT_BUDGET || n + 1 == BUG_REPORT_TAILS.len() {
            break;
        }
    }
    let place = desktop().filter(|d| d.is_dir()).unwrap_or_else(|| home.clone());
    fs::create_dir_all(&place)?;
    let zip = place.join(format!("bug-report-{folder}-{now}.zip"));
    write_packed(&zip, &packed)?;
    Ok(zip)
}

/// The files of [`bug_report`]'s `said`, cleaned, in their order.
fn first_files(said: &[(&str, &str)], redactor: &Redactor) -> Vec<(String, Vec<u8>)> {
    said.iter().filter(|(_, text)| !text.trim().is_empty()).map(|(name, text)| ((*name).to_owned(), redactor.text(text).into_bytes())).collect()
}

/// This user's Desktop as Windows names it (the known folder: where
/// OneDrive keeps it too), else `%USERPROFILE%\Desktop`; `None` where neither
/// is known (2026-12-11, for [`bug_report`]).
fn desktop() -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath};
    let mut path: *mut u16 = std::ptr::null_mut();
    // SAFETY: a known folder's GUID, no flags, this user (no token), and an
    // out pointer Windows fills with a string we free below.
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, 0, std::ptr::null_mut(), &mut path) };
    let known = (hr >= 0 && !path.is_null()).then(|| {
        // SAFETY: Windows gave a NUL-terminated wide string.
        let wide = unsafe {
            let len = (0..).take_while(|&i| *path.add(i) != 0).count();
            std::slice::from_raw_parts(path, len)
        };
        PathBuf::from(String::from_utf16_lossy(wide))
    });
    if !path.is_null() {
        // SAFETY: freed once, as SHGetKnownFolderPath asks (also on failure).
        unsafe { CoTaskMemFree(path.cast()) };
    }
    known.or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Desktop")))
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

    /// A PC whose user and computer are called so.
    fn known(user: &str, computer: &str) -> Redactor {
        Redactor::new(Vec::new(), vec![(user.to_owned(), "<user>"), (computer.to_owned(), "<computer>")])
    }

    /// The names alone taken out of `text`.
    fn sanitized(text: &str, user: Option<&str>, computer: Option<&str>) -> String {
        let text = replace_word(text, user.unwrap_or(""), "<user>");
        replace_word(&text, computer.unwrap_or(""), "<computer>").into_owned()
    }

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

    /// 2026-12-26. The player's own words stand first, their name is taken
    /// out of them too, and nothing written leaves no empty file.
    #[test]
    fn what_the_player_says_goes_first() {
        let files = first_files(&[("what-happened.txt", "Pat here: black windows"), ("diagnostics.txt", " \n"), ("doctor.txt", "ok")], &known("Pat", ""));
        assert_eq!(files, vec![("what-happened.txt".to_owned(), b"<user> here: black windows".to_vec()), ("doctor.txt".to_owned(), b"ok".to_vec())]);
        assert!(first_files(&[("what-happened.txt", "")], &known("", "")).is_empty());
    }

    #[test]
    fn the_crc_is_the_zip_one() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn user_and_computer_names_are_taken_out() {
        let text = "C:\\Users\\Pat\\AppData c:/users/Pat/x user=PAT on DESKTOP-1A host desktop-1a, Ünï Pat";
        let clean = sanitized(text, Some("Pat"), Some("DESKTOP-1A"));
        assert!(!clean.to_ascii_lowercase().contains("pat"), "{clean}");
        assert!(!clean.to_ascii_lowercase().contains("desktop-1a"), "{clean}");
        assert!(clean.contains("C:\\Users\\<user>\\AppData"));
        assert!(clean.contains("Ünï <user>"));
    }

    /// 2026-12-22. The name goes and nothing else does: until then it was
    /// replaced inside other words too ([`replace_word`]).
    #[test]
    fn a_name_is_taken_out_without_damaging_other_words() {
        // A play log's line on a PC whose Windows user is called as the
        // launcher is. Its own folder came out as "<user>\cmac\cache" before.
        let line = "2026-12-22T00:25:19.120Z  INFO cmac_gpu::host: CMAC keeps its cache in C:\\Users\\Mudskipper\\AppData\\Local\\mudskipper\\cmac\\cache (CMAC_SHADER_TRANSLATOR=vodka077)";
        assert_eq!(
            sanitized(line, Some("Mudskipper"), None),
            "2026-12-22T00:25:19.120Z  INFO cmac_gpu::host: CMAC keeps its cache in C:\\Users\\<user>\\AppData\\Local\\mudskipper\\cmac\\cache (CMAC_SHADER_TRANSLATOR=vodka077)"
        );
        // A name inside a longer word stays that word ("<user>imum" before);
        // alone it goes, in any case.
        assert_eq!(
            sanitized("the maximum is max_slots, Max's PC: D:\\Games\\MAX\\saves", Some("Max"), None),
            "the maximum is max_slots, <user>'s PC: D:\\Games\\<user>\\saves"
        );
        // A module's path is the log's own, whatever the player is called.
        assert_eq!(sanitized("WARN cmac_gpu::page: full", Some("Page"), None), "WARN cmac_gpu::page: full");
        // A profile's folder on any drive, in any case, with any separator;
        // another account's longer name is not cut ("<user>rick" before).
        assert_eq!(
            sanitized("d:/users/pat/x E:\\\\Users\\\\PAT\\\\y C:\\Users\\Patrick\\z", Some("Pat"), None),
            "d:/users/<user>/x E:\\\\Users\\\\<user>\\\\y C:\\Users\\Patrick\\z"
        );
        // An account Windows names itself: only its folder is taken out.
        assert_eq!(sanitized("user settings in C:\\Users\\User\\AppData", Some("User"), None), "user settings in C:\\Users\\<user>\\AppData");
        // The computer's name as a word of its own, as before.
        assert_eq!(sanitized("on TOWER, in the towers", None, Some("Tower")), "on <computer>, in the towers");
    }

    /// 2026-12-22. A play that crashed is in the report after a later job
    /// too, with the NVIDIA engine's crash log; the newest play is not there
    /// twice where it is the newest output as well.
    #[test]
    fn a_crashed_play_and_its_crash_log_are_in_the_report() {
        let home = tempfile::tempdir().unwrap();
        let logs = home.path().join("logs");
        fs::create_dir_all(&logs).unwrap();
        let play = logs.join("run-2026-12-22_01-14-32-play.txt");
        fs::write(&play, "the game crashed here").unwrap();
        // (The play is the older of the two, whatever the clock gave the writes.)
        let earlier = SystemTime::now() - std::time::Duration::from_secs(1500);
        fs::File::options().write(true).open(&play).unwrap().set_modified(earlier).unwrap();
        let shaders = logs.join("run-2026-12-22_01-40-05-shaders.txt");
        fs::write(&shaders, "a shader pass, after the crash").unwrap();
        let title = home.path().join("cmac").join("data").join("0000ABCD");
        fs::create_dir_all(&title).unwrap();
        fs::write(title.join("crashes.log"), "unhandled exception").unwrap();
        let text_of = |entries: &[(String, Vec<u8>)], name: &str| {
            entries.iter().find(|(n, _)| n == name).map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
        };
        let (entries, _) = collect(home.path(), MOST, &known("", ""));
        assert_eq!(text_of(&entries, "logs/launcher-output.txt").as_deref(), Some("a shader pass, after the crash"));
        assert_eq!(text_of(&entries, "logs/run-2026-12-22_01-14-32-play.txt").as_deref(), Some("the game crashed here"));
        assert_eq!(text_of(&entries, "cmac/data/0000ABCD/crashes.log").as_deref(), Some("unhandled exception"));
        fs::remove_file(&shaders).unwrap();
        let (entries, _) = collect(home.path(), MOST, &known("", ""));
        assert_eq!(text_of(&entries, "logs/launcher-output.txt").as_deref(), Some("the game crashed here"));
        assert_eq!(text_of(&entries, "logs/run-2026-12-22_01-14-32-play.txt"), None);
    }

    /// 2026-12-30. Every spelling and case, also outside the English letters.
    #[test]
    fn a_name_is_found_in_every_spelling() {
        let redactor = known("Zo\u{eb} \u{130}nce", "");
        for text in ["Zo\u{eb} \u{130}nce", "ZO\u{cb} \u{131}NCE", "zo\u{eb} ince", "Zo%C3%AB%20%C4%B0nce", "zo%c3%ab%20%c4%b0nce", "Zo\u{eb}%20\u{130}nce", "Zo\\u00eb \\u0130nce", "ZO\u{cb}+\u{130}NCE"] {
            assert_eq!(redactor.line(&format!("for {text}: one")), "for <user>: one", "{text}");
            assert_eq!(redactor.line(&format!("in Users\\{text}\\x")), "in Users\\<user>\\x", "{text}");
        }
    }

    /// 2026-12-30. A made-up user folder whose every file says a private
    /// thing: the zip's files say none, and say still what they are for.
    #[test]
    fn no_file_of_a_report_says_who_sent_it() {
        let home = tempfile::tempdir().unwrap();
        let put = |name: &str, text: &str| {
            let to = home.path().join(name);
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::write(to, text).unwrap();
        };
        put("launcher.txt", "exe=E:\\Zo\u{eb}s Games\\My Copy\\game.exe\nimport_from=D:\\Old Saves of Anna\nextra=CMAC_NOTE=F:\\Secret Place\\x; CMAC_VSYNC=1\nquality=high\n");
        put("overlay.txt", "folder=D:\\Secret Place\\pictures\nfps=1\n");
        put("last-failure.txt", "ended with exit code 0xC0000005\n");
        put("logs/run-2026-12-30_10-00-00-play.txt", "\u{1b}[2m2026-12-30T10:00:00.120Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[2mcmac::mods\u{1b}[0m: mod loaded \u{1b}[3mpath\u{1b}[0m\u{1b}[2m=\u{1b}[0mD:\\Secret Place\\one.dll \u{1b}[3msize\u{1b}[0m\u{1b}[2m=\u{1b}[0m12\n");
        put("recordings/recording-1.txt", "sent by ZO\u{cb} from 192.168.0.7\n");
        put("cmac/data/0000ABCD/crashes.log", "at C:\\Users\\Pat\\Desktop\\Secret Place\\two.asi+0x1f20\n");
        let redactor = Redactor::new(vec![("E:\\Zo\u{eb}s Games\\My Copy".into(), "<game>")], vec![("Zo\u{eb}".into(), "<user>")]);
        let (entries, _) = collect(home.path(), MOST, &redactor);
        let all: Vec<(String, String)> = entries.into_iter().map(|(name, text)| (name, String::from_utf8(text).unwrap())).collect();
        assert_eq!(all.len(), 6);
        for (name, text) in &all {
            for private in ["secret", "zo\u{eb}", "anna", "my copy", "192.168"] {
                assert!(!text.to_lowercase().contains(private), "{name}: {text}");
            }
        }
        let of = |name: &str| all.iter().find(|(n, _)| n.ends_with(name)).map_or("", |(_, text)| text);
        assert_eq!(of("launcher.txt"), "exe=<game>\\game.exe\nimport_from=D:\\<path with spaces>\nextra=CMAC_NOTE=F:\\<path with spaces>; CMAC_VSYNC=1\nquality=high\n");
        assert_eq!(of("launcher-output.txt"), "2026-12-30T10:00:00.120Z  INFO cmac::mods: mod loaded path=D:\\<path with spaces>\\one.dll size=12\n");
        assert_eq!(of("crashes.log"), "at C:\\<path with spaces>\\two.asi+0x1f20\n");
    }

    /// 2026-12-30. Only the end of a long file, from a line's beginning on.
    #[test]
    fn a_cut_line_goes_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.log");
        fs::write(&path, "one D:\\Secret Place\\x.dll\ntwo\nthree\n").unwrap();
        // (From the middle of the folder's name on.)
        assert_eq!(cleaned(&path, 22, &known("", "")).unwrap(), b"[zip-logs: the first 26 bytes were left out]\ntwo\nthree\n");
        assert_eq!(end_of(b"one\ntwo\nthree\n", 9), b"[zip-logs: only its end is here]\nthree\n");
        assert_eq!(end_of(b"one\n", 4), b"one\n");
    }

    #[test]
    fn the_zip_names_each_file_and_ends_with_its_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.zip");
        let entries = vec![("a.txt".to_owned(), b"one".to_vec()), ("logs/b.log".to_owned(), b"two!".to_vec())];
        write_zip(&path, entries).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], &0x0403_4B50u32.to_le_bytes());
        let end = &bytes[bytes.len() - 22..];
        assert_eq!(&end[..4], &0x0605_4B50u32.to_le_bytes());
        assert_eq!(u16::from_le_bytes([end[10], end[11]]), 2);
        let directory = u32::from_le_bytes(end[16..20].try_into().unwrap()) as usize;
        assert_eq!(&bytes[directory..directory + 4], &0x0201_4B50u32.to_le_bytes());
        // The first file's bytes follow its header and name (too short to
        // deflate smaller: stored).
        assert_eq!(&bytes[30 + 5..30 + 5 + 3], b"one");
        assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 0);
    }

    /// A log deflates (method 8) to far less, and inflates back to itself
    /// (2026-12-11).
    #[test]
    fn a_log_is_deflated_and_comes_back_whole() {
        let log: Vec<u8> = (0..20_000).flat_map(|n| format!("2026-12-11T23:{:02}:00Z INFO frames: 60.0 fps, line {n}\n", n % 60).into_bytes()).collect();
        let packed = pack(vec![("logs/play.log".to_owned(), log.clone())]).unwrap();
        assert_eq!((packed[0].method, packed[0].size as usize, packed[0].crc), (8, log.len(), crc32(&log)));
        assert!(packed[0].data.len() * 5 < log.len(), "{} of {}", packed[0].data.len(), log.len());
        let mut back = vec![0u8; log.len()];
        let (out, rc) = zlib_rs::decompress_slice(&mut back, &packed[0].data, zlib_rs::InflateConfig { window_bits: -15 });
        assert_eq!(rc, zlib_rs::ReturnCode::Ok);
        assert_eq!(out, &log[..]);
        // The zip says both sizes: the deflated one, then its own.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.zip");
        write_packed(&path, &packed).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 8);
        assert_eq!(u32::from_le_bytes(bytes[18..22].try_into().unwrap()) as usize, packed[0].data.len());
        assert_eq!(u32::from_le_bytes(bytes[22..26].try_into().unwrap()) as usize, log.len());
        assert!(zip_size(&packed) >= bytes.len() - 64 && zip_size(&packed) <= bytes.len() + 128);
    }

    /// A bug report's ends get shorter, the longest first, and the budget is
    /// far below the 32 MiB a file could take before.
    #[test]
    fn a_bug_reports_ends_shrink_to_its_budget() {
        assert!(BUG_REPORT_TAILS.windows(2).all(|w| w[0] > w[1]));
        assert!(BUG_REPORT_BUDGET < MOST && BUG_REPORT_TAILS[0] <= MOST);
    }
}
