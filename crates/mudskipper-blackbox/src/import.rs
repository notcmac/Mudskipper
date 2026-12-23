//! The importer of old run logs (2026-12-18): a `play-*.log` (the tracing
//! log, ANSI colours stripped) and the F2 recording `recording-*.txt` of
//! the same run made into a black box session, so the detectors and the
//! report work on runs from before the black box.
//!
//! What maps where:
//! - Frame records come from the recording's per-frame lines (frame, card,
//!   submit ms, draws and skips, the Present call, the line's work and
//!   waits, shaders, uploads, slots gray/black/held, storage faults, the
//!   title's threads and calls, pager commits). Without a recording, one
//!   record per 5 s `fps` line of the log stands for those seconds (meta
//!   `import.frames_from = log`).
//! - Gauges logged every few seconds (VRAM budget / in use / ours / blocks /
//!   holes, RAM as the private working set, DirectStorage waiting) are carried forward
//!   onto every later frame; the log's values win over the recording's
//!   coarser ones where both have them. Counts per interval (DirectStorage
//!   requests and bytes, ray-tracing builds and MB) land on the first frame
//!   at or after their line.
//! - Events: LATE FIND, MARKED FIND, REUPLOAD TRACE / SETTLED, STALL, the
//!   budget changes, MARK lines, the recording's HITCH lines (flagged on
//!   their frame) and every other WARN/ERROR line as a `LogEvent`. Per-frame
//!   counts of late finds, marked finds, re-uploads (and of them differing
//!   when settled) and stall time come from those events.
//!
//! Clocks: the log is stamped in UTC with dates, the recording with the
//! time of day from its start date. The recording's clock is put on the
//! log's by the marks both have (F4); without one, both are taken as one
//! clock. Frame numbers are the log's (the process's presents): the
//! recording counts from 1 at its start, and the offset comes from the
//! marks (or the budget changes, which name their frame).

use crate::schema::{Col, EventKind, EventRec, FrameRec, StrId, flags, pack_fmt_w_h};
use crate::store::{self, Header, SessionWriter, Stats};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const MB: f64 = (1u64 << 20) as f64;
const GIB: f64 = (1u64 << 30) as f64;

/// Where imported sessions go by default: `%LOCALAPPDATA%\mudskipper\blackbox\imported`.
pub fn imported_dir() -> PathBuf {
    store::default_dir().join("imported")
}

/// Imports `log` and (if given) its F2 `recording` into a session file.
/// `out` is a folder (the file is named `imported-<log stem>.bb` in it) or a
/// `.bb` file path. Gives the file written.
pub fn from_logs(log: &Path, recording: Option<&Path>, out: &Path) -> io::Result<PathBuf> {
    let mut imp = Importer::new();
    imp.source_log = Some(log.display().to_string());
    for_each_line(log, |l| imp.log_line(l))?;
    if let Some(r) = recording {
        imp.source_recording = Some(r.display().to_string());
        for_each_line(r, |l| imp.recording_line(l))?;
    }
    let stem = log.file_stem().and_then(|s| s.to_str()).unwrap_or("log");
    let session = format!("imported-{stem}");
    let path = if out.extension().is_some_and(|e| e == "bb") {
        out.to_owned()
    } else {
        out.join(store::part_file_name(&session, 0))
    };
    imp.write(&path, &session)?;
    Ok(path)
}

/// `mudskipper report --import <log>`: finds the log's recording
/// ([`find_recording`]) and imports both into [`imported_dir`].
pub fn import_default(log: &Path) -> io::Result<PathBuf> {
    let rec = find_recording(log)?;
    from_logs(log, rec.as_deref(), &imported_dir())
}

/// The F2 recording made during `log`'s run, if any: a
/// `recording-YYYY-MM-DD-HHMMSS.txt` in the `recordings` folder beside the
/// log's `logs` folder (or `%LOCALAPPDATA%\mudskipper\recordings`) that
/// began between the log's first and last line; of several, the largest.
pub fn find_recording(log: &Path) -> io::Result<Option<PathBuf>> {
    let (Some(first), Some(last)) = (first_log_time(log)?, last_log_time(log)?) else {
        return Ok(None);
    };
    let mut dirs = Vec::new();
    if let Some(p) = log.parent().and_then(Path::parent) {
        dirs.push(p.join("recordings"));
    }
    dirs.push(
        store::default_dir()
            .parent()
            .map(|p| p.join("recordings"))
            .unwrap_or_default(),
    );
    let mut best: Option<(u64, PathBuf)> = None;
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(t) = recording_name_time(&name) else {
                continue;
            };
            // (The name's time is the PC's clock; a minute of slack.)
            if t + 60_000_000 < first || t > last {
                continue;
            }
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            if best.as_ref().is_none_or(|b| len > b.0) {
                best = Some((len, e.path()));
            }
        }
        if best.is_some() {
            break;
        }
    }
    Ok(best.map(|b| b.1))
}

/// `recording-2026-12-18-011617.txt` → its start (unix µs).
fn recording_name_time(name: &str) -> Option<i64> {
    let s = name.strip_prefix("recording-")?.strip_suffix(".txt")?;
    let b = s.as_bytes();
    if b.len() != 17 || b[4] != b'-' || b[7] != b'-' || b[10] != b'-' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let days = days_from_civil(n(0..4)?, n(5..7)?, n(8..10)?);
    Some(((days * 86_400) + n(11..13)? * 3600 + n(13..15)? * 60 + n(15..17)?) * 1_000_000)
}

/// A run log's first and last line times (unix µs), if it has dated lines.
pub fn log_span(log: &Path) -> io::Result<Option<(i64, i64)>> {
    Ok(first_log_time(log)?.zip(last_log_time(log)?))
}

/// A run log's memory gauges by time (unix µs, column, value), in time
/// order: the VRAM ledger's owners and unknown, ours (the system's count
/// less the unknown), the RAM lines' commit and commit less the card's own
/// memory. For sessions recorded before schema 3 ([`crate::upgrade`]).
pub fn memory_from_log(log: &Path) -> io::Result<Vec<(i64, Col, u64)>> {
    let mut s = Samples::default();
    for_each_line(log, |line| {
        if line.contains("by owner")
            && let Some(l) = parse_log_line(line)
        {
            memory_line(&mut s, l.unix_us, l.msg);
        }
    })?;
    let mut out: Vec<(i64, Col, u64)> = s
        .gauges
        .into_iter()
        .filter_map(|(c, v)| Col::from_index(c).map(|col| (col, v)))
        .flat_map(|(col, v)| v.into_iter().map(move |(us, x)| (us, col, x)))
        .collect();
    out.sort_by_key(|e| e.0);
    Ok(out)
}

fn first_log_time(log: &Path) -> io::Result<Option<i64>> {
    let mut r = BufReader::new(std::fs::File::open(log)?);
    let mut buf = Vec::new();
    for _ in 0..64 {
        buf.clear();
        if r.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        if let Some(l) = parse_log_line(&String::from_utf8_lossy(&buf)) {
            return Ok(Some(l.unix_us));
        }
    }
    Ok(None)
}

fn last_log_time(log: &Path) -> io::Result<Option<i64>> {
    let mut f = std::fs::File::open(log)?;
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(256 << 10)))?;
    let mut tail = Vec::new();
    f.read_to_end(&mut tail)?;
    let text = String::from_utf8_lossy(&tail);
    Ok(text
        .lines()
        .rev()
        .find_map(|l| parse_log_line(&strip_ansi(l)).map(|p| p.unix_us)))
}

fn for_each_line(path: &Path, mut f: impl FnMut(&str)) -> io::Result<()> {
    let mut r = BufReader::with_capacity(1 << 20, std::fs::File::open(path)?);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if r.read_until(b'\n', &mut buf)? == 0 {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&buf);
        let line = strip_ansi(text.trim_end_matches(['\r', '\n']));
        f(&line);
    }
}

/// `s` without ANSI escape sequences (`ESC [ ... letter`).
pub fn strip_ansi(s: &str) -> Cow<'_, str> {
    if !s.contains('\x1b') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        if it.peek() == Some(&'[') {
            it.next();
            for d in it.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        }
    }
    Cow::Owned(out)
}

// ---- time ----

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `HH:MM:SS.fff…` → microseconds into the day.
fn parse_tod(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 8 || b[2] != b':' || b[5] != b':' {
        return None;
    }
    let h: i64 = s.get(0..2)?.parse().ok()?;
    let m: i64 = s.get(3..5)?.parse().ok()?;
    let sec: i64 = s.get(6..8)?.parse().ok()?;
    let mut us = 0i64;
    if b.len() > 9 && b[8] == b'.' {
        let frac = s.get(9..)?;
        let digits: String = frac
            .chars()
            .take_while(char::is_ascii_digit)
            .take(6)
            .collect();
        if digits.is_empty() {
            return None;
        }
        us = digits.parse::<i64>().ok()? * 10i64.pow(6 - digits.len() as u32);
    }
    Some(((h * 60 + m) * 60 + sec) * 1_000_000 + us)
}

/// `YYYY-MM-DD` → days since the epoch.
fn parse_date(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    Some(days_from_civil(
        s.get(0..4)?.parse().ok()?,
        s.get(5..7)?.parse().ok()?,
        s.get(8..10)?.parse().ok()?,
    ))
}

struct LogLine<'a> {
    unix_us: i64,
    level: &'a str,
    target: &'a str,
    msg: &'a str,
}

/// `2026-12-17T04:08:05.527824Z  INFO target: message`.
fn parse_log_line(line: &str) -> Option<LogLine<'_>> {
    let (ts, rest) = line.split_once(' ')?;
    let (date, time) = ts.split_once('T')?;
    let unix_us = parse_date(date)? * 86_400_000_000 + parse_tod(time.trim_end_matches('Z'))?;
    let rest = rest.trim_start();
    let (level, rest) = rest.split_once(' ')?;
    if !matches!(level, "ERROR" | "WARN" | "INFO" | "DEBUG" | "TRACE") {
        return None;
    }
    let rest = rest.trim_start();
    let (target, msg) = rest.split_once(": ").unwrap_or(("", rest));
    Some(LogLine {
        unix_us,
        level,
        target,
        msg,
    })
}

fn level_code(level: &str) -> u64 {
    match level {
        "ERROR" => 1,
        "WARN" => 2,
        "INFO" => 3,
        "DEBUG" => 4,
        _ => 5,
    }
}

// ---- small text helpers ----

/// The number right after the first `needle` (spaces and a `+` skipped).
fn num_after(s: &str, needle: &str) -> Option<f64> {
    let at = s.find(needle)? + needle.len();
    lead_num(&s[at..])
}

fn lead_num(s: &str) -> Option<f64> {
    let s = s.trim_start_matches([' ', '+']);
    let end = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .unwrap_or(s.len());
    s[..end].trim_end_matches('.').parse().ok()
}

/// The number right before the first `needle`.
fn num_before(s: &str, needle: &str) -> Option<f64> {
    let at = s.find(needle)?;
    let head = &s[..at];
    let start = head
        .rfind(|c: char| !(c.is_ascii_digit() || c == '.'))
        .map_or(0, |i| i + 1);
    head[start..].parse().ok()
}

/// A `key=value` field's value (quotes taken off); the key must begin a word.
fn kv<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("{key}=");
    let mut from = 0;
    while let Some(i) = s[from..].find(&pat) {
        let at = from + i;
        if at == 0 || s.as_bytes()[at - 1] == b' ' {
            let v = &s[at + pat.len()..];
            if let Some(q) = v.strip_prefix('"') {
                return Some(&q[..q.find('"').unwrap_or(q.len())]);
            }
            return Some(&v[..v.find(' ').unwrap_or(v.len())]);
        }
        from = at + pat.len();
    }
    None
}

/// A field's number: decimal, or hexadecimal with `0x`.
fn kv_num(s: &str, key: &str) -> Option<u64> {
    let v = kv(s, key)?;
    match v.strip_prefix("0x") {
        Some(h) => u64::from_str_radix(h, 16).ok(),
        None => v.parse().ok().or_else(|| lead_num(v).map(|f| f as u64)),
    }
}

fn yes(s: &str, key: &str) -> bool {
    kv(s, key) == Some("yes")
}

fn us_of_ms(ms: f64) -> u64 {
    (ms * 1000.0).round().max(0.0) as u64
}

fn bytes_of_mb(mb: f64) -> u64 {
    (mb * MB).round().max(0.0) as u64
}

/// A hash of the line's fixed text (digit runs and hex numbers as one `#`).
fn shape_hash(msg: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut in_num = false;
    let b = msg.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let numeric =
            c.is_ascii_digit() || (in_num && (c.is_ascii_hexdigit() || c == b'x' || c == b'.'));
        if numeric {
            if !in_num {
                h = (h ^ u64::from(b'#')).wrapping_mul(0x100_0000_01b3);
            }
            in_num = true;
        } else {
            in_num = false;
            h = (h ^ u64::from(c)).wrapping_mul(0x100_0000_01b3);
        }
        i += 1;
    }
    h
}

/// A DXGI format's number from the name the logs give (`format 72` for
/// those without one); 0 where unknown.
fn format_code(name: &str) -> u32 {
    if let Some(n) = name.strip_prefix("format ") {
        return n.trim().parse().unwrap_or(0);
    }
    const NAMES: &[(&str, u32)] = &[
        ("R32G32B32A32_FLOAT", 2),
        ("R32G32B32A32_UINT", 3),
        ("R16G16B16A16_FLOAT", 10),
        ("R16G16B16A16_UNORM", 11),
        ("R16G16B16A16_UINT", 12),
        ("R16G16B16A16_SNORM", 13),
        ("R32G32_FLOAT", 16),
        ("R32G32_UINT", 17),
        ("R32G8X24_TYPELESS", 19),
        ("D32_FLOAT_S8X24_UINT", 20),
        ("R32_FLOAT_X8X24_TYPELESS", 21),
        ("R10G10B10A2_TYPELESS", 23),
        ("R10G10B10A2_UNORM", 24),
        ("R10G10B10A2_UINT", 25),
        ("R11G11B10_FLOAT", 26),
        ("R8G8B8A8_TYPELESS", 27),
        ("R8G8B8A8_UNORM", 28),
        ("R8G8B8A8_UNORM_SRGB", 29),
        ("R8G8B8A8_UINT", 30),
        ("R8G8B8A8_SNORM", 31),
        ("R16G16_TYPELESS", 33),
        ("R16G16_FLOAT", 34),
        ("R16G16_UNORM", 35),
        ("R16G16_UINT", 36),
        ("R16G16_SNORM", 37),
        ("R32_TYPELESS", 39),
        ("D32_FLOAT", 40),
        ("R32_FLOAT", 41),
        ("R32_UINT", 42),
        ("R24G8_TYPELESS", 44),
        ("D24_UNORM_S8_UINT", 45),
        ("R8G8_TYPELESS", 48),
        ("R8G8_UNORM", 49),
        ("R8G8_UINT", 50),
        ("R8G8_SNORM", 51),
        ("R16_TYPELESS", 53),
        ("R16_FLOAT", 54),
        ("D16_UNORM", 55),
        ("R16_UNORM", 56),
        ("R16_UINT", 57),
        ("R8_TYPELESS", 60),
        ("R8_UNORM", 61),
        ("R8_UINT", 62),
        ("R9G9B9E5_SHAREDEXP", 67),
        ("BC1_UNORM", 71),
        ("BC1_UNORM_SRGB", 72),
        ("BC2_UNORM", 74),
        ("BC3_UNORM", 77),
        ("BC3_UNORM_SRGB", 78),
        ("BC4_UNORM", 80),
        ("BC4_SNORM", 81),
        ("BC5_UNORM", 83),
        ("BC5_SNORM", 84),
        ("B8G8R8A8_UNORM", 87),
        ("B8G8R8A8_UNORM_SRGB", 91),
        ("BC6H_UF16", 95),
        ("BC6H_SF16", 96),
        ("BC7_UNORM", 98),
        ("BC7_UNORM_SRGB", 99),
    ];
    NAMES.iter().find(|n| n.0 == name).map_or(0, |n| n.1)
}

/// A find line's `format=` and `size=` as [`pack_fmt_w_h`] (0 if not known).
fn log_shape(m: &str) -> u64 {
    let (w, h) = size_of(kv(m, "size").unwrap_or(""));
    if w == 0 || h == 0 {
        return 0;
    }
    pack_fmt_w_h(format_code(kv(m, "format").unwrap_or("")), w, h)
}

/// A find line's `writer=` ("ds 38f ago, notice 3f ago", "guard 1f ago",
/// "none known") as [`crate::payload::WRITER_NAMES`] bits and the frames
/// since the latest writer (2026-12-18).
fn log_writers(m: &str) -> (u8, Option<u64>) {
    let Some(at) = m.find(" writer=") else { return (0, None) };
    let rest = &m[at + " writer=".len()..];
    let rest = rest.strip_prefix('"').map_or(rest, |q| &q[..q.find('"').unwrap_or(q.len())]);
    // Up to the next ` key=`.
    let end = rest
        .find('=')
        .and_then(|eq| rest[..eq].rfind(' '))
        .unwrap_or(rest.len());
    let mut bits = 0u8;
    let mut ago: Option<u64> = None;
    for part in rest[..end].split(',') {
        let mut words = part.split_whitespace();
        let Some(name) = words.next() else { continue };
        if let Some(i) = crate::payload::WRITER_NAMES.iter().position(|w| *w == name) {
            bits |= 1 << i;
        }
        if let Some(f) = words.next().and_then(|w| w.strip_suffix('f')).and_then(|n| n.parse::<u64>().ok()) {
            ago = Some(ago.map_or(f, |a| a.min(f)));
        }
    }
    (bits, ago)
}

/// `WxH` → (w, h).
fn size_of(s: &str) -> (u32, u32) {
    let Some((w, h)) = s.split_once('x') else {
        return (0, 0);
    };
    (w.parse().unwrap_or(0), h.parse().unwrap_or(0))
}

// ---- the importer ----

/// Gauges and counts by time from one source.
#[derive(Default)]
struct Samples {
    /// Column → (unix µs, value), in line order.
    gauges: BTreeMap<usize, Vec<(i64, u64)>>,
    /// (unix µs, column, value) to add onto the frame at or after.
    deltas: Vec<(i64, usize, u64)>,
    /// The highest private commit seen (bytes; no column holds it).
    ram_commit_max: u64,
}

impl Samples {
    fn gauge(&mut self, us: i64, c: Col, v: u64) {
        self.gauges.entry(c as usize).or_default().push((us, v));
    }

    fn delta(&mut self, us: i64, c: Col, v: u64) {
        self.deltas.push((us, c as usize, v));
    }
}

/// An event before ids, strings and session times are given.
struct Pending {
    unix_us: i64,
    /// On the recording's clock (moved onto the log's at the end).
    from_recording: bool,
    kind: u16,
    aux: u16,
    text: Option<String>,
    p: [u64; 4],
    note: Option<String>,
    /// A frame number the line itself named (the log's numbering), or the
    /// recording's numbering (`from_recording`).
    frame: Option<u64>,
}

struct RecFrame {
    unix_us: i64,
    n: u64,
    rec: FrameRec,
}

/// The importer's state: feed it lines ([`Importer::log_line`],
/// [`Importer::recording_line`]), then [`Importer::write`].
#[derive(Default)]
pub struct Importer {
    pub source_log: Option<String>,
    pub source_recording: Option<String>,
    log_first_us: Option<i64>,
    log_last_us: i64,
    log_lines: u64,
    log: Samples,
    rec: Samples,
    events: Vec<Pending>,
    /// (unix µs, frame) the log named: marks and budget changes.
    anchors: Vec<(i64, u64)>,
    /// Log marks: (unix µs, n, frame).
    log_marks: Vec<(i64, u64, u64)>,
    /// Log `fps` lines: (unix µs, fps, ms a frame, draws a frame).
    fps_lines: Vec<(i64, f64, f64, f64)>,
    pc: Vec<(String, String)>,
    switches: Vec<(String, String)>,
    // The recording.
    rec_day: Option<i64>,
    rec_last_tod: i64,
    rec_lines: u64,
    frames: Vec<RecFrame>,
    /// Recording marks: (unix µs on its clock, n, the last frame before it).
    rec_marks: Vec<(i64, u64, u64)>,
    /// Recording hitches: (recording frame).
    rec_hitches: Vec<u64>,
}

/// What [`Importer::write`] made.
#[derive(Clone, Debug, Default)]
pub struct Imported {
    pub frames: usize,
    pub events: usize,
    pub clock_offset_us: i64,
    pub frame_offset: i64,
}

impl Importer {
    pub fn new() -> Importer {
        Importer::default()
    }

    /// One line of a `play-*.log` (ANSI already stripped).
    pub fn log_line(&mut self, line: &str) {
        let Some(l) = parse_log_line(line) else {
            return;
        };
        let us = l.unix_us;
        self.log_first_us.get_or_insert(us);
        self.log_last_us = self.log_last_us.max(us);
        self.log_lines += 1;
        let m = l.msg;
        if l.level == "WARN" || l.level == "ERROR" {
            if self.typed_event(us, m) {
                return;
            }
            self.events.push(Pending {
                unix_us: us,
                from_recording: false,
                kind: EventKind::LogEvent as u16,
                aux: 0,
                text: Some(l.target.to_owned()),
                p: [level_code(l.level), shape_hash(m), 0, 0],
                note: Some(m.to_owned()),
                frame: None,
            });
            return;
        }
        if self.typed_event(us, m) {
            return;
        }
        if m.starts_with("the PC as found") {
            if let Some(v) = kv(m, "found") {
                self.pc.push(("found".into(), v.to_owned()));
            }
            return;
        }
        if m.starts_with("the system changed the budget of the card's memory from ") {
            // the system changed the budget of the card's memory from A MB to B MB (frame N);
            // at the last look U MB of the card's and S MB of the PC's shared memory were in use
            let old = num_after(m, "memory from ").map(bytes_of_mb).unwrap_or(0);
            let new = num_after(m, " MB to ").map(bytes_of_mb).unwrap_or(0);
            let used = num_after(m, "at the last look ")
                .map(bytes_of_mb)
                .unwrap_or(0);
            let frame = num_after(m, "(frame ").map(|f| f as u64);
            if let Some(f) = frame {
                self.anchors.push((us, f));
            }
            self.log.gauge(us, Col::VramBudget, new);
            if used > 0 {
                self.log.gauge(us, Col::VramInUse, used);
            }
            self.events.push(Pending {
                unix_us: us,
                from_recording: false,
                kind: EventKind::BudgetChange as u16,
                aux: 0,
                text: None,
                p: [old, new, used, 0],
                note: None,
                frame,
            });
            return;
        }
        if let Some(rest) = m.strip_prefix("MARK ")
            && m.contains("in the recording")
        {
            let n = kv_num(m, "mark")
                .or_else(|| lead_num(rest).map(|f| f as u64))
                .unwrap_or(0);
            let frame = kv_num(m, "frame");
            if let Some(f) = frame {
                self.anchors.push((us, f));
                self.log_marks.push((us, n, f));
            }
            let label = m
                .find('(')
                .and_then(|a| m[a + 1..].find(')').map(|b| &m[a + 1..a + 1 + b]))
                .unwrap_or("");
            self.events.push(Pending {
                unix_us: us,
                from_recording: false,
                kind: EventKind::Mark as u16,
                aux: 0,
                text: None,
                p: [n, 0, 0, 0],
                note: Some(label.to_owned()),
                frame,
            });
            return;
        }
        if m.contains(" fps, ") && m.contains(" ms/frame") {
            if let (Some(fps), Some(ms)) = (lead_num(m), num_after(m, "fps, ")) {
                let draws = num_before(m, " draws/frame").unwrap_or(0.0);
                self.fps_lines.push((us, fps, ms, draws));
            }
            return;
        }
        if m.starts_with("dstorage: last ") {
            let secs = num_after(m, "dstorage: last ").unwrap_or(5.0);
            if let Some(n) = kv_num(m, "requests") {
                self.log.delta(us, Col::DsServed, n);
            }
            if let Some(mbs) = kv(m, "mb_per_s").and_then(|v| v.parse::<f64>().ok()) {
                self.log.delta(us, Col::DsBytes, bytes_of_mb(mbs * secs));
            }
            if let Some(w) = kv_num(m, "waiting").or_else(|| kv_num(m, "running")) {
                self.log.gauge(us, Col::DsQueued, w);
            }
            return;
        }
        memory_line(&mut self.log, us, m);
    }

    /// LATE FIND, MARKED FIND, REUPLOAD TRACE / SETTLED, STALL; true if `m` was one.
    fn typed_event(&mut self, us: i64, m: &str) -> bool {
        use crate::payload::{self as pl, sat16};
        let mut aux = 0u16;
        let (kind, p) = if m.starts_with("LATE FIND") {
            // As the game's own LateFind (2026-12-18): frames = (after the
            // upload, stale least, stale most, since the writer), the
            // shape, aux = writers, the look, kept in the unsteady ring.
            let after = kv_num(m, "frames_after_upload").unwrap_or(0);
            let (least, most) = kv(m, "stale_frames")
                .and_then(|s| s.split_once(".."))
                .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
                .unwrap_or((after, after));
            let check = match kv(m, "check") {
                Some("past") => pl::CHECK_UNSTEADY,
                _ => num_after(m, "check=schedule step ").map_or(0, |k| k as u8),
            };
            let (bits, ago) = log_writers(m);
            aux = pl::late_aux(bits, check, kv(m, "kept_unsteady") == Some("true"));
            let p = [
                kv_num(m, "slot").unwrap_or(0),
                kv_num(m, "address").unwrap_or(0),
                pl::pack_u16x4(after, least, most, ago.map_or(pl::NONE16, sat16)),
                log_shape(m),
            ];
            (EventKind::LateFind, p)
        } else if m.starts_with("MARKED FIND") {
            let (bits, ago) = log_writers(m);
            aux = pl::marked_aux(bits, 0);
            let p = [
                kv_num(m, "slot").unwrap_or(0),
                kv_num(m, "address").unwrap_or(0),
                pl::pack_u16x4(kv_num(m, "frames_after_upload").unwrap_or(0), ago.map_or(pl::NONE16, sat16), 0, 0),
                log_shape(m),
            ];
            (EventKind::MarkedFind, p)
        } else if m.starts_with("REUPLOAD TRACE") {
            let (w, h) = size_of(kv(m, "size").unwrap_or(""));
            let fmt = format_code(kv(m, "format").unwrap_or(""));
            let p = [
                kv_num(m, "slot").unwrap_or(0),
                kv_num(m, "address").unwrap_or(0),
                kv_num(m, "bytes").unwrap_or(0),
                pack_fmt_w_h(fmt, w, h),
            ];
            (EventKind::Reupload, p)
        } else if m.starts_with("REUPLOAD SETTLED") {
            let p = [
                kv_num(m, "slot").unwrap_or(0),
                kv_num(m, "address").unwrap_or(0),
                u64::from(yes(m, "differs")),
                kv_num(m, "frames_after_upload").unwrap_or(0),
            ];
            (EventKind::ReuploadSettled, p)
        } else if m.starts_with("STALL") {
            let ms = kv_num(m, "ms")
                .map(|v| v as f64)
                .or_else(|| num_after(m, " woke "))
                .unwrap_or(0.0);
            (EventKind::Stall, [us_of_ms(ms), 0, 0, 0])
        } else {
            return false;
        };
        // The fields only (the prose before them is the same every time).
        let note = m
            .find('=')
            .and_then(|eq| m[..eq].rfind(' ').map(|sp| &m[sp + 1..]))
            .unwrap_or(m);
        self.events.push(Pending {
            unix_us: us,
            from_recording: false,
            kind: kind as u16,
            aux,
            text: None,
            p,
            note: Some(note.to_owned()),
            frame: None,
        });
        true
    }

    /// One line of an F2 `recording-*.txt`.
    pub fn recording_line(&mut self, line: &str) {
        if self.rec_day.is_none() {
            if let Some(at) = line.find("started ") {
                self.rec_day = parse_date(&line[at + 8..]);
                self.rec_last_tod = line.get(at + 19..).and_then(parse_tod).unwrap_or(0);
            }
            return;
        }
        if let Some(sys) = line.strip_prefix("System: ") {
            for part in sys.split(" · ") {
                let (k, v) = part.split_once(' ').unwrap_or((part, ""));
                self.pc.push((k.to_ascii_lowercase(), v.to_owned()));
            }
            return;
        }
        if let Some(sw) = line.strip_prefix("Switches given at launch: ") {
            for part in sw.split(" · ") {
                if let Some((k, v)) = part.split_once('=') {
                    self.switches
                        .push((k.trim().to_owned(), v.trim().to_owned()));
                }
            }
            return;
        }
        // "HH:MM:SS.mmm +MM:SS.s  body"
        let Some((tod_s, rest)) = line.split_once(' ') else {
            return;
        };
        let Some(tod) = parse_tod(tod_s) else { return };
        let Some((_, body)) = rest.split_once(' ') else {
            return;
        };
        let body = body.trim_start();
        let day = self.rec_day.unwrap_or(0);
        if tod + 12 * 3_600_000_000 < self.rec_last_tod {
            self.rec_day = Some(day + 1);
        }
        self.rec_last_tod = tod;
        let us = self.rec_day.unwrap_or(0) * 86_400_000_000 + tod;
        self.rec_lines += 1;

        if let Some(f) = body.strip_prefix("frame ") {
            if let Some(rec) = frame_line(f) {
                let n = rec.frame();
                self.frames.push(RecFrame {
                    unix_us: us,
                    n,
                    rec,
                });
            }
        } else if let Some(h) = body.strip_prefix("HITCH frame ") {
            let n = lead_num(h).unwrap_or(0.0) as u64;
            let ms = h
                .split_once(' ')
                .and_then(|(_, r)| lead_num(r))
                .unwrap_or(0.0);
            let typical = num_after(h, "(typical ").unwrap_or(0.0);
            let around = h.split_once("| around it: ").map(|x| x.1).unwrap_or("");
            self.rec_hitches.push(n);
            self.events.push(Pending {
                unix_us: us,
                from_recording: true,
                kind: EventKind::Hitch as u16,
                aux: 0,
                text: None,
                p: [us_of_ms(ms), us_of_ms(typical), 0, 0],
                note: (!around.is_empty()).then(|| around.to_owned()),
                frame: Some(n),
            });
        } else if let Some(mk) = body.strip_prefix("MARK ") {
            let n = lead_num(mk).unwrap_or(0.0) as u64;
            let before = self.frames.last().map_or(0, |f| f.n);
            self.rec_marks.push((us, n, before));
            let label = mk
                .rfind('(')
                .map(|a| mk[a + 1..].trim_end_matches(')'))
                .unwrap_or("");
            self.events.push(Pending {
                unix_us: us,
                from_recording: true,
                kind: EventKind::Mark as u16,
                aux: 0,
                text: None,
                p: [n, 0, 0, 0],
                note: Some(label.to_owned()),
                frame: None,
            });
        } else if let Some(s) = body.strip_prefix("SETTING ") {
            let (name, value) = s.split_once(':').unwrap_or((s, ""));
            self.events.push(Pending {
                unix_us: us,
                from_recording: true,
                kind: EventKind::Setting as u16,
                aux: 0,
                text: Some(name.trim().to_owned()),
                p: [0; 4],
                note: Some(value.trim().to_owned()),
                frame: None,
            });
        } else if body.contains(" fps | ") {
            // "… | VRAM 11.4/23.2 GiB (…) | … | windows refused for room: N, …"
            if let Some(v) = body.split(" | ").find_map(|s| s.strip_prefix("VRAM ")) {
                let (used, rest) = v.split_once('/').unwrap_or(("", ""));
                if let (Ok(u), Some(b)) = (used.trim().parse::<f64>(), lead_num(rest)) {
                    self.rec.gauge(us, Col::VramInUse, (u * GIB) as u64);
                    self.rec.gauge(us, Col::VramBudget, (b * GIB) as u64);
                }
            }
            if let Some(n) = num_after(body, "windows refused for room: ") {
                self.rec.gauge(us, Col::VramOnBus, n as u64);
            }
        } else {
            memory_line(&mut self.rec, us, body);
        }
    }

    /// Writes the session to `path`.
    pub fn write(mut self, path: &Path, session: &str) -> io::Result<Imported> {
        let start_us = self
            .log_first_us
            .or_else(|| self.frames.first().map(|f| f.unix_us))
            .unwrap_or(0);

        // The recording's clock onto the log's, by the marks both have.
        let mut clock: Vec<i64> = Vec::new();
        let mut frame_off: Vec<i64> = Vec::new();
        for &(rus, n, before) in &self.rec_marks {
            if let Some(&(lus, _, lf)) = self.log_marks.iter().find(|m| m.1 == n) {
                clock.push(lus - rus);
                frame_off.push(lf as i64 - before as i64);
            }
        }
        let clock_offset = median(&mut clock).unwrap_or(0);
        if frame_off.is_empty() && !self.frames.is_empty() {
            // The budget changes name their frame: the recording's frame then.
            for &(aus, af) in &self.anchors {
                let at = aus - clock_offset;
                let i = self.frames.partition_point(|f| f.unix_us <= at);
                if i > 0 && i < self.frames.len() {
                    frame_off.push(af as i64 - self.frames[i - 1].n as i64);
                }
            }
        }
        let frame_offset = median(&mut frame_off).unwrap_or(0);

        // Frame records.
        let frames_from_log = self.frames.is_empty();
        let mut frames: Vec<(i64, FrameRec)> = if frames_from_log {
            self.frames_from_fps_lines()
        } else {
            self.frames
                .iter()
                .map(|f| {
                    let mut r = f.rec;
                    r.set(Col::Frame, (f.n as i64 + frame_offset).max(0) as u64);
                    (f.unix_us + clock_offset, r)
                })
                .collect()
        };
        frames.sort_by_key(|f| f.0);
        for (us, r) in &mut frames {
            r.set(Col::TimeUs, (*us - start_us).max(1) as u64);
        }
        let times: Vec<i64> = frames.iter().map(|f| f.0).collect();

        // Gauges carried forward: the log's where it has the column, else the recording's.
        let cols: Vec<usize> = self
            .log
            .gauges
            .keys()
            .chain(self.rec.gauges.keys())
            .copied()
            .collect();
        for c in cols {
            let series = match self.log.gauges.get(&c) {
                Some(s) if !s.is_empty() => s.clone(),
                _ => self
                    .rec
                    .gauges
                    .get(&c)
                    .map(|s| s.iter().map(|(t, v)| (t + clock_offset, *v)).collect())
                    .unwrap_or_default(),
            };
            let mut series = series;
            series.sort_by_key(|s| s.0);
            let mut k = 0;
            let mut cur: Option<u64> = None;
            for (us, r) in &mut frames {
                while k < series.len() && series[k].0 <= *us {
                    cur = Some(series[k].1);
                    k += 1;
                }
                if let Some(v) = cur {
                    r.v[c] = v;
                }
            }
        }
        // Counts onto the frame at or after their line.
        let rec_deltas: Vec<(i64, usize, u64)> = {
            let log_cols: Vec<usize> = self.log.deltas.iter().map(|d| d.1).collect();
            self.rec
                .deltas
                .iter()
                .filter(|d| !log_cols.contains(&d.1))
                .map(|d| (d.0 + clock_offset, d.1, d.2))
                .collect()
        };
        for (us, c, v) in self.log.deltas.iter().copied().chain(rec_deltas) {
            if frames.is_empty() {
                break;
            }
            let i = times.partition_point(|t| *t < us).min(frames.len() - 1);
            frames[i].1.v[c] = frames[i].1.v[c].saturating_add(v);
        }

        // Events: onto the log's clock, frames given, counted into frames.
        let rec_mark_ns: Vec<u64> = self.log_marks.iter().map(|m| m.1).collect();
        let mut events = std::mem::take(&mut self.events);
        events.retain(|e| {
            !(e.from_recording && e.kind == EventKind::Mark as u16 && rec_mark_ns.contains(&e.p[0]))
        });
        for e in &mut events {
            if e.from_recording {
                e.unix_us += clock_offset;
                if let Some(f) = e.frame.as_mut() {
                    *f = (*f as i64 + frame_offset).max(0) as u64;
                }
            }
        }
        events.sort_by_key(|e| e.unix_us);
        let hitch_frames: std::collections::HashSet<u64> = self
            .rec_hitches
            .iter()
            .map(|&n| (n as i64 + frame_offset).max(0) as u64)
            .collect();
        for e in &events {
            let i = times.partition_point(|t| *t < e.unix_us);
            if let Some((_, r)) = frames.get_mut(i) {
                r.add(Col::Events, 1);
                match EventKind::from_code(e.kind) {
                    Some(EventKind::LateFind) => r.add(Col::LateFinds, 1),
                    Some(EventKind::MarkedFind) => r.add(Col::MarkedFinds, 1),
                    Some(EventKind::Reupload) => r.add(Col::Reuploads, 1),
                    Some(EventKind::ReuploadSettled) => r.add(Col::ReuploadsDiffer, e.p[2]),
                    Some(EventKind::Stall) => r.add(Col::StallUs, e.p[0]),
                    Some(EventKind::Mark) => r.set(Col::Flags, r.get(Col::Flags) | flags::MARK),
                    _ => {}
                }
            }
        }
        if !hitch_frames.is_empty() {
            for (_, r) in &mut frames {
                if hitch_frames.contains(&r.frame()) {
                    r.set(Col::Flags, r.get(Col::Flags) | flags::HITCH);
                }
            }
        }

        // Ids, strings, notes.
        let mut strings: Vec<String> = Vec::new();
        let mut string_ids: HashMap<String, u32> = HashMap::new();
        let mut notes: Vec<(u64, String)> = Vec::new();
        let mut recs: Vec<EventRec> = Vec::with_capacity(events.len());
        for (i, e) in events.into_iter().enumerate() {
            let id = i as u64 + 1;
            let text = match e.text {
                Some(t) => {
                    let t = cut(&t, crate::MAX_STRING_LEN).to_owned();
                    let next = strings.len() as u32 + 1;
                    let id = *string_ids.entry(t.clone()).or_insert_with(|| {
                        strings.push(t);
                        next
                    });
                    StrId(id)
                }
                None => StrId::NONE,
            };
            let frame = e.frame.unwrap_or_else(|| {
                let i = times.partition_point(|t| *t <= e.unix_us);
                if i > 0 {
                    frames[i - 1].1.frame()
                } else {
                    frames.first().map_or(0, |f| f.1.frame().saturating_sub(1))
                }
            });
            let mut aux = e.aux;
            if let Some(n) = e.note {
                aux |= crate::AUX_NOTE;
                notes.push((id, cut(&n, crate::MAX_NOTE_LEN).to_owned()));
            }
            recs.push(EventRec {
                id,
                us: (e.unix_us - start_us).max(0) as u64,
                frame: frame as u32,
                kind: e.kind,
                aux,
                text: text.0,
                thread: 0,
                p: e.p,
            });
        }

        // The file.
        let mut h = Header::new("imported", session, 0, (start_us / 1000).max(0) as u64);
        h.switches = std::mem::take(&mut self.switches);
        h.pc = std::mem::take(&mut self.pc);
        let mut meta: Vec<(String, String)> = vec![
            ("import.from".into(), "old logs".into()),
            (
                "import.frames_from".into(),
                if frames_from_log {
                    "log".into()
                } else {
                    "recording".into()
                },
            ),
            ("import.clock_offset_us".into(), clock_offset.to_string()),
            ("import.frame_offset".into(), frame_offset.to_string()),
            ("import.log_lines".into(), self.log_lines.to_string()),
            ("import.recording_lines".into(), self.rec_lines.to_string()),
            (
                "import.ram".into(),
                "private working set (ram_private); the private commit (ram_commit) and it less the card's own memory (ram_commit_less_card)".into(),
            ),
        ];
        let commit = self.log.ram_commit_max.max(self.rec.ram_commit_max);
        if commit > 0 {
            meta.push(("import.ram_commit_peak_mb".into(), (commit >> 20).to_string()));
        }
        if let Some(l) = &self.source_log {
            meta.push(("import.log".into(), l.clone()));
        }
        if let Some(r) = &self.source_recording {
            meta.push(("import.recording".into(), r.clone()));
        }
        h.meta = meta;
        let mut w = SessionWriter::create(path, &h)?;
        w.write_strings(
            strings
                .iter()
                .enumerate()
                .map(|(i, s)| (i as u32 + 1, s.as_str())),
        )?;
        let frame_recs: Vec<FrameRec> = frames.iter().map(|f| f.1).collect();
        for c in frame_recs.chunks(8192) {
            w.write_frames(c)?;
        }
        for c in recs.chunks(16384) {
            w.write_events(c)?;
        }
        for c in notes.chunks(16384) {
            w.write_notes(c.iter().map(|(id, n)| (*id, n.as_str())))?;
        }
        let stats = Stats {
            frames: frame_recs.len() as u64,
            events: recs.len() as u64,
            parts: 1,
            ..Stats::default()
        };
        w.write_stats(&stats)?;
        w.flush()?;
        Ok(Imported {
            frames: frame_recs.len(),
            events: recs.len(),
            clock_offset_us: clock_offset,
            frame_offset,
        })
    }

    /// Without a recording: a record per log `fps` line, standing for the
    /// seconds since the line before; frame numbers counted from the rates
    /// and put on the log's marks and budget changes where it names them.
    fn frames_from_fps_lines(&self) -> Vec<(i64, FrameRec)> {
        let mut out = Vec::new();
        let mut count = 0f64;
        let mut prev: Option<i64> = None;
        let mut est: Vec<(i64, f64)> = Vec::new();
        for &(us, fps, ms, draws) in &self.fps_lines {
            let secs = prev.map_or(5.0, |p| (us - p) as f64 / 1e6);
            prev = Some(us);
            count += fps * secs;
            est.push((us, count));
            let mut r = FrameRec::ZERO;
            r.set(Col::FrameUs, us_of_ms(ms));
            r.set(Col::Draws, draws.round() as u64);
            out.push((us, r));
        }
        let mut offs: Vec<i64> = self
            .anchors
            .iter()
            .filter_map(|&(aus, af)| {
                let i = est.partition_point(|e| e.0 <= aus);
                let (t0, c0) = if i == 0 {
                    (self.log_first_us.unwrap_or(aus), 0.0)
                } else {
                    est[i - 1]
                };
                let fps = self
                    .fps_lines
                    .get(i.min(self.fps_lines.len().saturating_sub(1)))?
                    .1;
                Some(af as i64 - (c0 + fps * (aus - t0) as f64 / 1e6).round() as i64)
            })
            .collect();
        let off = median(&mut offs).unwrap_or(0);
        for ((_, r), (_, c)) in out.iter_mut().zip(&est) {
            r.set(Col::Frame, (c.round() as i64 + off).max(0) as u64);
        }
        out
    }
}

fn median(v: &mut [i64]) -> Option<i64> {
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    Some(v[v.len() / 2])
}

fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// The VRAM ledger line's owners (the GPU crate's `vram::OWNERS`, each
/// followed by its MB) and their schema-3 columns.
const LEDGER_OWNERS: &[(&str, Col)] = &[
    ("): texture blocks ", Col::VramOwnBlocks),
    ("; tiles for levels on demand ", Col::VramOwnTiles),
    ("; textures the title fills with memory of their own ", Col::VramOwnTitleTextures),
    ("; render targets and depth with memory of their own ", Col::VramOwnTargets),
    ("; the alias pool's heaps ", Col::VramOwnAlias),
    ("; textures shaders write ", Col::VramOwnShaderWritten),
    ("; copies in the card's memory ", Col::VramOwnCopies),
    ("; the compare's hash buffers ", Col::VramOwnHashes),
    ("; windows the CPU writes through the bus ", Col::VramOwnWindows),
    ("; the 32-bit graphics heap's twin ", Col::VramOwnTwin),
    ("; other buffers the CPU writes on the card (rings, sends, uploads) ", Col::VramOwnCpuWritten),
    ("; descriptor heaps ", Col::VramOwnDescriptors),
    ("; ray tracing structures ", Col::VramOwnRt),
    ("; other objects of ours ", Col::VramOwnOther),
    ("; swap chain and upscaler, measured around their making ", Col::VramOwnSwap),
];

/// The memory lines both files have: the VRAM policy, the VRAM ledger, RAM
/// by owner, the host's ray-tracing builds.
fn memory_line(s: &mut Samples, us: i64, m: &str) {
    if m.starts_with("video memory policy (MUD_VRAM_POLICY): budget ") {
        if let Some(b) = num_after(m, "): budget ") {
            s.gauge(us, Col::VramBudget, bytes_of_mb(b));
        }
        if let Some(u) = num_after(m, ", in use ") {
            s.gauge(us, Col::VramInUse, bytes_of_mb(u));
        }
    } else if m.starts_with("VRAM by owner (MUD_VRAM_LEDGER") {
        if let Some(o) = num_after(m, "the system counts ") {
            // What the ledger notes by owner: the system's count less its
            // "unknown (the driver, …)" rest (2026-12-18).
            let unknown = m
                .find("; unknown (")
                .and_then(|at| num_after(&m[at..], ") "))
                .unwrap_or(0.0);
            s.gauge(us, Col::VramOurs, bytes_of_mb((o - unknown).max(0.0)));
            s.gauge(us, Col::VramUnknown, bytes_of_mb(unknown));
        }
        // The owners (schema 3), as the line names them.
        for (name, col) in LEDGER_OWNERS {
            if let Some(mb) = num_after(m, name) {
                s.gauge(us, *col, bytes_of_mb(mb));
            }
        }
        if let Some(pc) = num_after(m, "The PC's memory shared with the card: the system counts ") {
            s.gauge(us, Col::VramPcShared, bytes_of_mb(pc));
        }
        if let Some(b) = num_after(m, "MB of ours in use, budget ") {
            s.gauge(us, Col::VramBudget, bytes_of_mb(b));
        }
        if let Some(n) = m
            .find("texture blocks ")
            .and_then(|at| num_after(&m[at..], "MB ("))
        {
            s.gauge(us, Col::VramBlocks, n as u64);
        }
        if let Some(h) = num_after(m, ", holes ") {
            s.gauge(us, Col::VramHoles, bytes_of_mb(h));
        }
    } else if m.starts_with("PAGER (MUD_PAGER) ") {
        // (Lane ram-4c: the title's level pool by its own counter, the
        // arena committed.)
        for (col, mb) in title_pool_of(m) {
            s.gauge(us, col, bytes_of_mb(mb));
        }
    } else if m.starts_with("RAM by owner: ") {
        // RAM is the private working set (Task Manager's figure, as the
        // game's black box records it), not the private commit: on this
        // driver the commit holds the card's own memory and the bus
        // mappings too (30-40 GB). The schema has no commit column: its
        // peak goes to the meta (`import.ram_commit_peak_mb`; 2026-12-18).
        if let Some(p) = num_before(m, " MB of it private") {
            s.gauge(us, Col::RamPrivate, bytes_of_mb(p));
        } else if let Some(w) = num_after(m, "working set ") {
            s.gauge(us, Col::RamPrivate, bytes_of_mb(w));
        }
        if let Some(c) = num_after(m, "the process's private commit ") {
            s.ram_commit_max = s.ram_commit_max.max(bytes_of_mb(c));
            s.gauge(us, Col::RamCommit, bytes_of_mb(c));
        }
        // The goal's RAM (schema 3): the private commit less the card's own
        // memory in use, as the line says it.
        if let Some(c) = num_after(m, "The private commit less the card's own memory ") {
            s.gauge(us, Col::RamCommitLessCard, bytes_of_mb(c));
        }
        // (Lane ram-4b: the owners, as the game's black box records them.)
        for (col, mb) in ram_owners_of(m) {
            s.gauge(us, col, bytes_of_mb(mb));
        }
    } else if let Some(b) = m
        .strip_prefix("host built: ")
        .or_else(|| m.strip_prefix("RT host built: "))
    {
        // bottoms B (+U updated), tops T (+V updated), …, X MB;
        let n = num_after(b, "bottoms ").unwrap_or(0.0)
            + num_after(b, "(+").unwrap_or(0.0)
            + num_after(b, "tops ").unwrap_or(0.0)
            + b.find("tops ")
                .and_then(|at| num_after(&b[at..], "(+"))
                .unwrap_or(0.0);
        s.delta(us, Col::RtBuilds, n as u64);
        let head = b.split(';').next().unwrap_or("");
        if let Some(mb) = num_before(head, " MB") {
            s.delta(us, Col::RtBuildBytes, bytes_of_mb(mb));
        }
    }
}

/// A recording's frame line after `frame `: "N X ms | card … | present … |
/// line … | waits | the rest".
fn frame_line(f: &str) -> Option<FrameRec> {
    let mut r = FrameRec::ZERO;
    let n = lead_num(f)? as u64;
    let segs: Vec<&str> = f.split(" | ").collect();
    let ms = segs[0].split_once(' ').and_then(|x| lead_num(x.1))?;
    r.set(Col::Frame, n);
    r.set(Col::FrameUs, us_of_ms(ms));
    let seg = |i: usize| segs.get(i).copied().unwrap_or("");
    let ms_of = |s: &str, needle: &str| num_after(s, needle).map(us_of_ms).unwrap_or(0);

    // card X ms · submit X ms · draws N[, M skipped][, K builder dispatches left out (RT off)]
    let s1 = seg(1);
    r.set(Col::CardUs, ms_of(s1, "card "));
    r.set(Col::SubmitUs, ms_of(s1, "submit "));
    r.set(Col::Draws, num_after(s1, "draws ").unwrap_or(0.0) as u64);
    let skipped = num_before(s1, " skipped").unwrap_or(0.0) as u64;
    r.set(
        Col::SkipBuilderOff,
        num_before(s1, " builder dispatches left out").unwrap_or(0.0) as u64,
    );

    // shown X ms after · Present X ms · game held X ms
    r.set(Col::PresentCallUs, ms_of(seg(2), "Present "));

    // line worked X ms · chose and joined · stood at …
    let s3 = seg(3);
    r.set(Col::LineWorkUs, ms_of(s3, "line worked "));
    r.add(Col::WaitTitleUs, ms_of(s3, "stood at nothing "));
    r.add(
        Col::WaitOtherUs,
        ms_of(s3, "stood at lists being translated "),
    );
    r.add(Col::WaitFenceUs, ms_of(s3, "stood at a fence "));
    r.add(Col::WaitFenceUs, ms_of(s3, "stood at a value in memory "));
    r.add(Col::WaitOtherUs, ms_of(s3, "stood at something else "));

    // waited for the submission lock X ms · waited for the card: why X ms …
    for w in seg(4).split(" · ") {
        let Some(what) = w.strip_prefix("waited for ") else {
            continue;
        };
        let us = num_before(what, " ms").map(us_of_ms).unwrap_or(0);
        let col = if what.starts_with("the submission lock") {
            Col::WaitLockUs
        } else if what.starts_with("the card: lists in the air") {
            Col::WaitQueueUs
        } else if what.starts_with("the card") {
            Col::WaitFenceUs
        } else {
            Col::WaitOtherUs
        };
        r.add(col, us);
    }

    let rest = if segs.len() > 5 {
        segs[5..].join(" | ")
    } else {
        String::new()
    };
    let rest = rest.as_str();
    if let Some(made) = num_before(rest, " shaders made") {
        r.set(Col::ShadersMade, made as u64);
        let at = rest.find(" shaders made").unwrap_or(0);
        let tail = &rest[at..];
        let tail = &tail[..tail.find(" · ").unwrap_or(tail.len())];
        r.set(
            Col::ShadersCompiled,
            num_before(tail, " compiled (").unwrap_or(0.0) as u64,
        );
        r.set(Col::CompileUs, ms_of(tail, " compiled ("));
    }
    if let Some(n) = num_before(rest, " textures uploaded (") {
        r.set(Col::Uploads, n as u64);
        r.set(
            Col::UploadBytes,
            num_after(rest, " textures uploaded (")
                .map(bytes_of_mb)
                .unwrap_or(0),
        );
    }
    // why skipped: 3 being made, 85 unbound
    let mut said = 0;
    if let Some(at) = rest.find("why skipped: ") {
        let part = &rest[at + 13..];
        let part = &part[..part.find(" · ").unwrap_or(part.len())];
        for p in part.split(", ") {
            let Some((n, why)) = p.split_once(' ') else {
                continue;
            };
            let n: u64 = n.parse().unwrap_or(0);
            said += n;
            let col = match why {
                "builder off" => Col::SkipBuilderOff,
                "being made" => Col::SkipBeingMade,
                "refused" => Col::SkipRefused,
                "unbound" => Col::SkipUnbound,
                _ => Col::SkipOther,
            };
            r.add(col, n);
        }
    }
    r.add(Col::SkipOther, skipped.saturating_sub(said));
    // slots blanked: N gray where a texture was (…), N gray where nothing was, N black (null views)
    if let Some(at) = rest.find("slots blanked: ") {
        let part = &rest[at..];
        let part = &part[..part.find(" · ").unwrap_or(part.len())];
        r.set(
            Col::SlotsGray,
            (num_before(part, " gray where a texture was").unwrap_or(0.0)
                + num_before(part, " gray where nothing was").unwrap_or(0.0)
                + num_before(part, " let go for want of room").unwrap_or(0.0)) as u64,
        );
        r.set(
            Col::SlotsBlanked,
            num_before(part, " black (null views)").unwrap_or(0.0) as u64,
        );
    }
    // N slots waited for new textures: …, N stand-in, …, N stand-in for another size
    if let Some(n) = num_before(rest, " slots waited for new textures") {
        r.set(Col::SlotsHeld, n as u64);
        let at = rest.find(" slots waited for new textures").unwrap_or(0);
        let part = &rest[at..];
        let part = &part[..part.find(" · ").unwrap_or(part.len())];
        let stand: u64 = part
            .split([':', ','])
            .filter(|p| {
                p.trim_start()
                    .split_once(' ')
                    .is_some_and(|x| x.1.starts_with("stand-in"))
            })
            .filter_map(|p| lead_num(p.trim_start()))
            .map(|f| f as u64)
            .sum();
        r.set(Col::StandIns, stand);
    }
    // storage requests: 2 failed, 1 short
    if let Some(at) = rest.find("storage requests: ") {
        let part = &rest[at + 18..];
        let part = &part[..part.find(" · ").unwrap_or(part.len())];
        let n: f64 = part.split(", ").filter_map(lead_num).sum();
        r.set(Col::StorageFaults, n as u64);
    }
    r.set(Col::TitleCallUs, ms_of(rest, "the title in our calls "));
    // game threads in the frame's N ms, ms on and off the processor: main X on, Y off, wait+render X on, Y off, our line …
    if let Some(at) = rest.find("ms on and off the processor: ") {
        let part = &rest[at + 29..];
        let part = &part[..part.find(" | ").unwrap_or(part.len())];
        for p in part.split(", ") {
            if let Some(on) = p.strip_suffix(" on") {
                let (name, n) = on.rsplit_once(' ').unwrap_or(("", on));
                let us = n.parse::<f64>().map(us_of_ms).unwrap_or(0);
                if name.split('+').any(|w| w == "main") {
                    r.set(Col::TitleMainCpuUs, us);
                }
                if name.split('+').any(|w| w == "render") {
                    r.set(Col::TitleRenderCpuUs, us);
                }
            }
        }
    }
    // its time off the processor X ms, not in a wait seen Y (ready, given no processor)
    r.set(Col::TitleOffCpuUs, ms_of(rest, "not in a wait seen "));
    r.set(
        Col::PagerCommits,
        num_after(rest, "pager: ").unwrap_or(0.0) as u64,
    );
    r.add(Col::WaitMemoryUs, ms_of(rest, "memory sweep's full wait "));
    if rest.ends_with("HITCH") || rest.contains(" · HITCH") || rest.contains("| HITCH") {
        r.set(Col::Flags, r.get(Col::Flags) | flags::HITCH);
    }
    Some(r)
}

#[cfg(test)]
#[path = "import_tests.rs"]
mod tests;

/// The title's level pool by its own counter and the arena committed, as
/// a `PAGER (MUD_PAGER)` line tells them (lane ram-4c), in MB.
fn title_pool_of(m: &str) -> Vec<(Col, f64)> {
    [(Col::RamTitlePoolUsed, num_before(m, " MB by the title's")), (Col::RamArenaCommitted, num_after(m, "arena committed "))]
        .into_iter()
        .filter_map(|(c, v)| Some((c, v?)))
        .collect()
}

/// The RAM owners a `RAM by owner` line tells (lane ram-4b, 2026-12-18), in
/// MB, by their `lane_ram_*` column: those the line has.
fn ram_owners_of(m: &str) -> Vec<(Col, f64)> {
    let mut out = Vec::new();
    let mut put = |col: Col, v: Option<f64>| {
        if let Some(v) = v {
            out.push((col, v));
        }
    };
    put(Col::RamTitleTexPool, num_after(m, "the pager's arena) "));
    let other: Vec<f64> = ["its GPU reaches, write-combined ", "its GPU reaches, other ", "its CPU's alone "]
        .iter()
        .filter_map(|n| num_after(m, n))
        .collect();
    put(Col::RamTitleOther, (!other.is_empty()).then(|| other.iter().sum()));
    put(Col::RamImages, num_after(m, " Images "));
    put(Col::RamMimalloc, num_after(m, "in mimalloc (MUD_MIMALLOC) "));
    put(Col::RamBigBlocks, num_after(m, "translations' maps) "));
    put(Col::RamBigKept, num_before(m, " MB of them kept for reuse"));
    put(Col::RamD3d12Pc, num_after(m, "our D3D12 buffers in the PC's memory "));
    put(Col::RamCommand, num_after(m, " allocators, at least "));
    put(Col::RamStaging, num_after(m, "staging blocks of textures "));
    put(Col::RamCardMapped, num_after(m, "(resizable BAR) "));
    put(Col::RamUnknown, num_after(m, "come to the blocks): "));
    out
}
