//! Session files (2026-12-18): their header, chunks and encodings, the writer
//! and the rotation of parts.
//!
//! A file:
//!
//! ```text
//! MAGIC (8 bytes "MUDBBOX1") | u32 schema | u32 header_len | header text (UTF-8)
//! chunk*: u32 len | u16 kind | u16 flags (0) | u32 raw_len | zlib(raw) (len bytes)
//! ```
//!
//! All numbers little-endian. The header text is lines `<key> <value>` (see
//! [`Header`]), among them the column table and the event-kind table, so a
//! file says what it holds. The `mud-bb` thread writes one chunk of each kind
//! that has news about once a second. Frames and events are columnar: for each
//! column, each row's difference from the row before (wrapping, zigzag) as a
//! LEB128 varint; zlib does the rest.

use crate::schema::{self, COLS, COUNTERS, EventKind, EventRec, FrameRec, Kind, Unit};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

/// The kinds of chunks.
#[repr(u16)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkKind {
    /// Frame records, columnar: u32 rows, u32 cols, then the columns.
    Frames = 1,
    /// Event records, columnar (11 columns: id, us, frame, kind, aux, text, thread, p0..p3).
    Events = 2,
    /// Interned strings: (u32 id, u32 len, bytes)*.
    Strings = 3,
    /// Event notes: (u64 event id, u32 len, bytes)*.
    Notes = 4,
    /// Session facts set while running: (u64 us, u32 len, key, u32 len, value)*.
    Meta = 5,
    /// The recorder's own counts ([`Stats`]): u32 n, then n u64.
    Stats = 6,
}

impl ChunkKind {
    pub fn from_code(c: u16) -> Option<ChunkKind> {
        Some(match c {
            1 => ChunkKind::Frames,
            2 => ChunkKind::Events,
            3 => ChunkKind::Strings,
            4 => ChunkKind::Notes,
            5 => ChunkKind::Meta,
            6 => ChunkKind::Stats,
            _ => return None,
        })
    }
}

/// Columns of an events chunk.
pub const EVENT_COLS: usize = 11;

/// A chunk's raw (uncompressed) size is never above this (a corrupt length is refused).
pub const MAX_RAW: usize = 256 << 20;

/// One column as a file names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnInfo {
    pub name: String,
    pub unit: Option<Unit>,
    pub kind: Option<Kind>,
}

/// A session file's header.
///
/// Text lines: `schema <n>`, `build <text>`, `session <stem>`, `part <n>`,
/// `started_unix_ms <n>`, `switch <NAME>=<value>`, `pc <key>=<value>`,
/// `meta <key>=<value>`, `col <name> <unit> <kind>` (in column order),
/// `event <code> <name> <f0>,<f1>,<f2>,<f3>`. Unknown keys are kept in
/// [`Header::other`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Header {
    pub schema: u32,
    pub build: String,
    /// The session's name: the file name without `.bb` and part number.
    pub session: String,
    /// 0 for the first file of the session, then 1, 2 …
    pub part: u32,
    pub started_unix_ms: u64,
    /// Switches set for the run (`MUD_*`, `CMAC_*`), name and value.
    pub switches: Vec<(String, String)>,
    /// The PC: CPU, card, driver, memory …
    pub pc: Vec<(String, String)>,
    /// Session facts at the time this part began ([`crate::set_meta`]).
    pub meta: Vec<(String, String)>,
    pub columns: Vec<ColumnInfo>,
    pub event_kinds: Vec<(u16, String)>,
    pub other: Vec<(String, String)>,
}

fn one_line(s: &str) -> String {
    s.replace(['\r', '\n'], " ")
}

impl Header {
    /// A header for this build's schema.
    pub fn new(build: &str, session: &str, part: u32, started_unix_ms: u64) -> Header {
        Header {
            schema: schema::SCHEMA_VERSION,
            build: build.to_owned(),
            session: session.to_owned(),
            part,
            started_unix_ms,
            columns: COUNTERS
                .iter()
                .map(|c| ColumnInfo { name: c.name.to_owned(), unit: Some(c.unit), kind: Some(c.kind) })
                .collect(),
            event_kinds: EventKind::ALL.iter().map(|k| (*k as u16, k.name().to_owned())).collect(),
            ..Header::default()
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut t = String::new();
        let mut line = |k: &str, v: &str| {
            t.push_str(k);
            t.push(' ');
            t.push_str(&one_line(v));
            t.push('\n');
        };
        line("schema", &self.schema.to_string());
        line("build", &self.build);
        line("session", &self.session);
        line("part", &self.part.to_string());
        line("started_unix_ms", &self.started_unix_ms.to_string());
        for (k, v) in &self.switches {
            line("switch", &format!("{}={v}", k.replace('=', "_")));
        }
        for (k, v) in &self.pc {
            line("pc", &format!("{}={v}", k.replace('=', "_")));
        }
        for (k, v) in &self.meta {
            line("meta", &format!("{}={v}", k.replace('=', "_")));
        }
        for c in &self.columns {
            let unit = c.unit.map_or("?", Unit::name);
            let kind = c.kind.map_or("?", Kind::name);
            line("col", &format!("{} {unit} {kind}", c.name));
        }
        for (code, name) in &self.event_kinds {
            let fields = EventKind::from_code(*code).map(|k| k.fields().join(",")).unwrap_or_default();
            line("event", &format!("{code} {name} {fields}"));
        }
        for (k, v) in &self.other {
            line(k, v);
        }
        let mut out = Vec::with_capacity(16 + t.len());
        out.extend_from_slice(&schema::MAGIC);
        out.extend_from_slice(&self.schema.to_le_bytes());
        out.extend_from_slice(&(t.len() as u32).to_le_bytes());
        out.extend_from_slice(t.as_bytes());
        out
    }

    /// The header at the start of `bytes`, and where the chunks begin.
    pub fn decode(bytes: &[u8]) -> io::Result<(Header, usize)> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("black box file: {what}"));
        if bytes.len() < 16 || bytes[..8] != schema::MAGIC {
            return Err(bad("not a session file"));
        }
        let schema = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let text = bytes.get(16..16 + len).ok_or_else(|| bad("header cut short"))?;
        let text = std::str::from_utf8(text).map_err(|_| bad("header not UTF-8"))?;
        let mut h = Header { schema, ..Header::default() };
        let kv = |v: &str| {
            let (k, v) = v.split_once('=').unwrap_or((v, ""));
            (k.to_owned(), v.to_owned())
        };
        for l in text.lines() {
            let (k, v) = l.split_once(' ').unwrap_or((l, ""));
            match k {
                "schema" => {}
                "build" => h.build = v.to_owned(),
                "session" => h.session = v.to_owned(),
                "part" => h.part = v.parse().unwrap_or(0),
                "started_unix_ms" => h.started_unix_ms = v.parse().unwrap_or(0),
                "switch" => h.switches.push(kv(v)),
                "pc" => h.pc.push(kv(v)),
                "meta" => h.meta.push(kv(v)),
                "col" => {
                    let mut it = v.split(' ');
                    let name = it.next().unwrap_or_default().to_owned();
                    let unit = it.next().and_then(Unit::from_name);
                    let kind = it.next().and_then(Kind::from_name);
                    h.columns.push(ColumnInfo { name, unit, kind });
                }
                "event" => {
                    let mut it = v.split(' ');
                    if let (Some(code), Some(name)) = (it.next().and_then(|c| c.parse().ok()), it.next()) {
                        h.event_kinds.push((code, name.to_owned()));
                    }
                }
                _ => h.other.push((k.to_owned(), v.to_owned())),
            }
        }
        Ok((h, 16 + len))
    }
}

/// The recorder's own counts, written as a [`ChunkKind::Stats`] chunk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub frames: u64,
    pub events: u64,
    /// Overwritten in the ring before the writer read them.
    pub frames_lost: u64,
    pub events_lost: u64,
    pub notes_lost: u64,
    /// Strings not interned (table full).
    pub strings_dropped: u64,
    /// Bytes written to disk this session (all parts).
    pub bytes_written: u64,
    /// Parts written this session.
    pub parts: u64,
    /// Parts (of any session) deleted to keep the folder under its cap.
    pub files_deleted: u64,
    /// Times the writer asked the system to put the file on the disk itself
    /// (`MUD_BB_SYNC`, rewrite step A5, 2026-12-19: so a PC freeze keeps
    /// all but the last second); 0 in older files.
    pub syncs: u64,
    /// The longest of those, µs (on the `mud-bb` thread, never a frame's).
    pub sync_max_us: u64,
    /// Those that took 50 ms or more ([`SLOW_SYNC_US`]).
    pub syncs_slow: u64,
}

/// A disk sync this long or longer counts in [`Stats::syncs_slow`].
pub const SLOW_SYNC_US: u64 = 50_000;

impl Stats {
    fn words(&self) -> [u64; 12] {
        [
            self.frames,
            self.events,
            self.frames_lost,
            self.events_lost,
            self.notes_lost,
            self.strings_dropped,
            self.bytes_written,
            self.parts,
            self.files_deleted,
            self.syncs,
            self.sync_max_us,
            self.syncs_slow,
        ]
    }

    fn from_words(w: &[u64]) -> Stats {
        let g = |i: usize| w.get(i).copied().unwrap_or(0);
        Stats {
            frames: g(0),
            events: g(1),
            frames_lost: g(2),
            events_lost: g(3),
            notes_lost: g(4),
            strings_dropped: g(5),
            bytes_written: g(6),
            parts: g(7),
            files_deleted: g(8),
            syncs: g(9),
            sync_max_us: g(10),
            syncs_slow: g(11),
        }
    }
}

// ---- encodings ----

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn get_varint(b: &[u8], at: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*at)?;
        *at += 1;
        v |= ((byte & 0x7F) as u64) << shift;
        if byte < 0x80 {
            return Some(v);
        }
    }
    None
}

fn zigzag(d: u64) -> u64 {
    let d = d as i64;
    ((d << 1) ^ (d >> 63)) as u64
}

fn unzigzag(z: u64) -> u64 {
    ((z >> 1) as i64 ^ -((z & 1) as i64)) as u64
}

/// `rows` × `cols` values (`get(row, col)`), columnar and delta-encoded.
pub fn encode_columns(rows: usize, cols: usize, get: impl Fn(usize, usize) -> u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + rows * cols * 2);
    out.extend_from_slice(&(rows as u32).to_le_bytes());
    out.extend_from_slice(&(cols as u32).to_le_bytes());
    for c in 0..cols {
        let mut prev = 0u64;
        for r in 0..rows {
            let v = get(r, c);
            put_varint(&mut out, zigzag(v.wrapping_sub(prev)));
            prev = v;
        }
    }
    out
}

/// [`encode_columns`]'s values back: (rows, cols, values row by row).
pub fn decode_columns(raw: &[u8]) -> Option<(usize, usize, Vec<u64>)> {
    let rows = u32::from_le_bytes(raw.get(0..4)?.try_into().ok()?) as usize;
    let cols = u32::from_le_bytes(raw.get(4..8)?.try_into().ok()?) as usize;
    // Every value takes a byte at least.
    if rows.checked_mul(cols)? > raw.len() {
        return None;
    }
    let mut vals = vec![0u64; rows * cols];
    let mut at = 8;
    for c in 0..cols {
        let mut prev = 0u64;
        for r in 0..rows {
            prev = prev.wrapping_add(unzigzag(get_varint(raw, &mut at)?));
            vals[r * cols + c] = prev;
        }
    }
    Some((rows, cols, vals))
}

pub fn encode_frames(frames: &[FrameRec]) -> Vec<u8> {
    encode_columns(frames.len(), COLS, |r, c| frames[r].v[c])
}

pub fn encode_events(events: &[EventRec]) -> Vec<u8> {
    encode_columns(events.len(), EVENT_COLS, |r, c| {
        let e = &events[r];
        match c {
            0 => e.id,
            1 => e.us,
            2 => e.frame as u64,
            3 => e.kind as u64,
            4 => e.aux as u64,
            5 => e.text as u64,
            6 => e.thread as u64,
            k => e.p[k - 7],
        }
    })
}

pub fn decode_events(raw: &[u8]) -> Option<Vec<EventRec>> {
    let (rows, cols, v) = decode_columns(raw)?;
    let g = |r: usize, c: usize| if c < cols { v[r * cols + c] } else { 0 };
    Some(
        (0..rows)
            .map(|r| EventRec {
                id: g(r, 0),
                us: g(r, 1),
                frame: g(r, 2) as u32,
                kind: g(r, 3) as u16,
                aux: g(r, 4) as u16,
                text: g(r, 5) as u32,
                thread: g(r, 6) as u32,
                p: [g(r, 7), g(r, 8), g(r, 9), g(r, 10)],
            })
            .collect(),
    )
}

fn put_bytes32(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(b);
}

pub fn encode_strings<'a>(strings: impl IntoIterator<Item = (u32, &'a str)>) -> Vec<u8> {
    let mut out = Vec::new();
    for (id, s) in strings {
        out.extend_from_slice(&id.to_le_bytes());
        put_bytes32(&mut out, s.as_bytes());
    }
    out
}

pub fn encode_notes<'a>(notes: impl IntoIterator<Item = (u64, &'a str)>) -> Vec<u8> {
    let mut out = Vec::new();
    for (id, s) in notes {
        out.extend_from_slice(&id.to_le_bytes());
        put_bytes32(&mut out, s.as_bytes());
    }
    out
}

pub fn encode_meta<'a>(meta: impl IntoIterator<Item = (u64, &'a str, &'a str)>) -> Vec<u8> {
    let mut out = Vec::new();
    for (us, k, v) in meta {
        out.extend_from_slice(&us.to_le_bytes());
        put_bytes32(&mut out, k.as_bytes());
        put_bytes32(&mut out, v.as_bytes());
    }
    out
}

pub fn encode_stats(s: &Stats) -> Vec<u8> {
    let w = s.words();
    let mut out = Vec::with_capacity(4 + w.len() * 8);
    out.extend_from_slice(&(w.len() as u32).to_le_bytes());
    for x in w {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

pub(crate) struct Bytes<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Bytes<'a> {
    pub(crate) fn new(b: &'a [u8]) -> Self {
        Bytes { b, at: 0 }
    }
    pub(crate) fn done(&self) -> bool {
        self.at >= self.b.len()
    }
    pub(crate) fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(s)
    }
    pub(crate) fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    pub(crate) fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    pub(crate) fn str32(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        Some(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

pub fn decode_stats(raw: &[u8]) -> Option<Stats> {
    let mut b = Bytes::new(raw);
    let n = b.u32()? as usize;
    let w: Option<Vec<u64>> = (0..n).map(|_| b.u64()).collect();
    Some(Stats::from_words(&w?))
}

// ---- zlib ----

/// Level 4: about as small as 6 for these columns, at half the time.
const ZLIB_LEVEL: i32 = 4;

pub fn compress(raw: &[u8]) -> Vec<u8> {
    let mut buf = vec![0u8; zlib_rs::compress_bound(raw.len())];
    let (packed, rc) = zlib_rs::compress_slice(&mut buf, raw, zlib_rs::DeflateConfig::new(ZLIB_LEVEL));
    debug_assert_eq!(rc, zlib_rs::ReturnCode::Ok);
    let n = packed.len();
    buf.truncate(n);
    buf
}

pub fn decompress(packed: &[u8], raw_len: usize) -> Option<Vec<u8>> {
    if raw_len > MAX_RAW {
        return None;
    }
    // A byte more: zlib-rs cannot tell an empty stream from a full buffer at no room.
    let mut out = vec![0u8; raw_len + 1];
    let (got, rc) = zlib_rs::decompress_slice(&mut out, packed, zlib_rs::InflateConfig::default());
    if rc != zlib_rs::ReturnCode::Ok || got.len() != raw_len {
        return None;
    }
    out.truncate(raw_len);
    Some(out)
}

// ---- the writer ----

/// Writes one session file (one part).
pub struct SessionWriter {
    file: BufWriter<File>,
    path: PathBuf,
    bytes: u64,
}

impl SessionWriter {
    /// Creates `path` (replacing it) and writes `header`.
    pub fn create(path: &Path, header: &Header) -> io::Result<SessionWriter> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = BufWriter::with_capacity(256 << 10, File::create(path)?);
        let h = header.encode();
        file.write_all(&h)?;
        Ok(SessionWriter { file, path: path.to_owned(), bytes: h.len() as u64 })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Bytes written to this file so far.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// One chunk of `raw` (compressed here).
    pub fn write_chunk(&mut self, kind: ChunkKind, raw: &[u8]) -> io::Result<()> {
        let packed = compress(raw);
        let mut head = [0u8; 12];
        head[0..4].copy_from_slice(&(packed.len() as u32).to_le_bytes());
        head[4..6].copy_from_slice(&(kind as u16).to_le_bytes());
        head[8..12].copy_from_slice(&(raw.len() as u32).to_le_bytes());
        self.file.write_all(&head)?;
        self.file.write_all(&packed)?;
        self.bytes += 12 + packed.len() as u64;
        Ok(())
    }

    pub fn write_frames(&mut self, frames: &[FrameRec]) -> io::Result<()> {
        if frames.is_empty() {
            return Ok(());
        }
        self.write_chunk(ChunkKind::Frames, &encode_frames(frames))
    }

    pub fn write_events(&mut self, events: &[EventRec]) -> io::Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        self.write_chunk(ChunkKind::Events, &encode_events(events))
    }

    pub fn write_strings<'a>(&mut self, strings: impl IntoIterator<Item = (u32, &'a str)>) -> io::Result<()> {
        let raw = encode_strings(strings);
        if raw.is_empty() {
            return Ok(());
        }
        self.write_chunk(ChunkKind::Strings, &raw)
    }

    pub fn write_notes<'a>(&mut self, notes: impl IntoIterator<Item = (u64, &'a str)>) -> io::Result<()> {
        let raw = encode_notes(notes);
        if raw.is_empty() {
            return Ok(());
        }
        self.write_chunk(ChunkKind::Notes, &raw)
    }

    pub fn write_meta<'a>(&mut self, meta: impl IntoIterator<Item = (u64, &'a str, &'a str)>) -> io::Result<()> {
        let raw = encode_meta(meta);
        if raw.is_empty() {
            return Ok(());
        }
        self.write_chunk(ChunkKind::Meta, &raw)
    }

    pub fn write_stats(&mut self, stats: &Stats) -> io::Result<()> {
        self.write_chunk(ChunkKind::Stats, &encode_stats(stats))
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }

    /// [`flush`](Self::flush), then has the system put the file's data and
    /// length on the disk itself (`FlushFileBuffers`): a flush alone leaves
    /// them in the system's cache, which a kill of the process keeps but a
    /// PC freeze or power loss does not. Append-only, so only the new tail
    /// and the length go out.
    pub fn sync(&mut self) -> io::Result<()> {
        self.file.flush()?;
        self.file.get_ref().sync_data()
    }
}

// ---- names and rotation ----

/// The default folder: `%LOCALAPPDATA%\mudskipper\blackbox`.
pub fn default_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("mudskipper").join("blackbox")
}

/// A part's file name: `<session>.bb` for part 0, `<session>.p<N>.bb` after.
pub fn part_file_name(session: &str, part: u32) -> String {
    if part == 0 { format!("{session}.bb") } else { format!("{session}.p{part}.bb") }
}

/// The session name and part number of a part's file name.
pub fn parse_part_name(file_name: &str) -> Option<(String, u32)> {
    let stem = file_name.strip_suffix(".bb")?;
    if let Some((session, p)) = stem.rsplit_once(".p")
        && let Ok(n) = p.parse::<u32>()
    {
        return Some((session.to_owned(), n));
    }
    Some((stem.to_owned(), 0))
}

/// A new session's name, `session-<unix seconds>` (as the run logs'
/// `play-<unix seconds>.log`), with `-2`, `-3` … if that is taken in `dir`.
pub fn new_session_name(dir: &Path, unix_secs: u64) -> String {
    let base = format!("session-{unix_secs}");
    let mut name = base.clone();
    let mut n = 2;
    while dir.join(part_file_name(&name, 0)).exists() {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

/// Deletes the oldest `.bb` files of `dir` (by modified time) until they
/// take `cap` bytes or less; never `keep`. With a session's last one go its
/// page and its case folder (2026-12-31). Gives the files deleted.
pub fn enforce_disk_cap(dir: &Path, cap: u64, keep: Option<&Path>) -> io::Result<u64> {
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    let mut parts: BTreeMap<String, u32> = BTreeMap::new();
    let session_of = |path: &Path| parse_part_name(&path.file_name()?.to_string_lossy()).map(|(session, _)| session).filter(|s| !s.is_empty());
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|x| x != "bb") {
            continue;
        }
        let md = entry.metadata()?;
        if !md.is_file() {
            continue;
        }
        if let Some(session) = session_of(&path) {
            *parts.entry(session).or_default() += 1;
        }
        files.push((md.modified().unwrap_or(std::time::UNIX_EPOCH), md.len(), path));
    }
    files.sort();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    let mut deleted = 0;
    for (_, len, path) in files {
        if total <= cap {
            break;
        }
        if keep.is_some_and(|k| k == path) {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
            deleted += 1;
            if let Some(session) = session_of(&path)
                && let Some(left) = parts.get_mut(&session)
            {
                *left -= 1;
                if *left == 0 {
                    let _ = std::fs::remove_file(dir.join(format!("{session}.html")));
                    let _ = std::fs::remove_dir_all(dir.join(format!("{session}.cases")));
                }
            }
        }
    }
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::Col;

    #[test]
    fn varints_and_zigzag() {
        for v in [0u64, 1, 127, 128, 300, u64::MAX, u64::MAX - 1, 1 << 63] {
            let mut b = Vec::new();
            put_varint(&mut b, v);
            let mut at = 0;
            assert_eq!(get_varint(&b, &mut at), Some(v));
            assert_eq!(at, b.len());
            assert_eq!(unzigzag(zigzag(v)), v);
        }
        assert_eq!(zigzag(u64::MAX), 1); // -1
        assert_eq!(zigzag(1), 2);
    }

    #[test]
    fn columns_round_trip_and_delta_is_small() {
        let frames: Vec<FrameRec> = (0..600u64)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, 1000 + i);
                f.set(Col::TimeUs, i * 16_667);
                f.set(Col::FrameUs, 16_000 + (i % 7) * 100);
                f.set(Col::VramBudget, 20 << 30);
                f.set(Col::Flags, if i % 50 == 0 { 1 } else { 0 });
                f
            })
            .collect();
        let raw = encode_frames(&frames);
        // Constant and stepping columns take one byte a row; far below 8.
        assert!(raw.len() < frames.len() * COLS * 2, "raw {} bytes", raw.len());
        let (rows, cols, v) = decode_columns(&raw).unwrap();
        assert_eq!((rows, cols), (600, COLS));
        for (r, f) in frames.iter().enumerate() {
            assert_eq!(&v[r * cols..(r + 1) * cols], &f.v[..]);
        }
        let packed = compress(&raw);
        assert!(packed.len() < raw.len() / 4, "{} of {}", packed.len(), raw.len());
        assert_eq!(decompress(&packed, raw.len()).unwrap(), raw);
    }

    #[test]
    fn events_round_trip() {
        let events: Vec<EventRec> = (1..100u64)
            .map(|i| EventRec {
                id: i,
                us: i * 37,
                frame: (i / 3) as u32,
                kind: (i % 19 + 1) as u16,
                aux: i as u16,
                text: 0,
                thread: 1234,
                p: [i, u64::MAX - i, 0x7ff6_0000_0000 + i * 4096, 0],
            })
            .collect();
        assert_eq!(decode_events(&encode_events(&events)).unwrap(), events);
    }

    #[test]
    fn header_round_trip() {
        let mut h = Header::new("1.5.4 test", "session-1", 2, 1_797_556_551_000);
        h.switches.push(("MUD_X".into(), "1".into()));
        h.pc.push(("card".into(), "a card\nwith a line".into()));
        h.meta.push(("k".into(), "v=w".into()));
        let bytes = h.encode();
        let (back, end) = Header::decode(&bytes).unwrap();
        assert_eq!(end, bytes.len());
        assert_eq!(back.pc[0].1, "a card with a line");
        assert_eq!(back.meta[0], ("k".into(), "v=w".into()));
        assert_eq!(back.columns.len(), COLS);
        assert_eq!(back.event_kinds.len(), EventKind::ALL.len());
        assert_eq!((back.build.as_str(), back.part, back.schema), ("1.5.4 test", 2, schema::SCHEMA_VERSION));
        assert!(Header::decode(b"not a file at all").is_err());
    }

    /// A session's page and case folder go with its last part, and with no other one.
    #[test]
    fn a_page_goes_with_its_session() {
        let dir = tempfile::tempdir().unwrap();
        let of = |name: &str| dir.path().join(name);
        let old = |name: &str, day: u64| {
            let file = File::create(of(name)).unwrap();
            file.set_len(100).unwrap();
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(day * 86_400)).unwrap();
        };
        for (name, day) in [("session-1.bb", 1), ("session-1.p1.bb", 2), ("session-2.bb", 3), ("session-2.p1.bb", 4), ("session-10.bb", 5)] {
            old(name, day);
        }
        for session in ["session-1", "session-2", "session-10"] {
            std::fs::create_dir_all(of(&format!("{session}.cases")).join("case-1")).unwrap();
            std::fs::write(of(&format!("{session}.cases")).join("case-1").join("case.md"), "# a case").unwrap();
            std::fs::write(of(&format!("{session}.html")), "a page").unwrap();
        }
        for other in ["session-1.txt", "session-1b.html", "notes.html", ".html"] {
            std::fs::write(of(other), "not its own").unwrap();
        }
        let names = || {
            let mut all: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            all.sort();
            all
        };
        let before = names();
        // One of its two parts goes: the rest stays.
        assert_eq!(enforce_disk_cap(dir.path(), 400, None).unwrap(), 1);
        assert_eq!(names(), before.iter().filter(|n| *n != "session-1.bb").cloned().collect::<Vec<_>>());
        // Its last one, and one of the next session's.
        assert_eq!(enforce_disk_cap(dir.path(), 200, None).unwrap(), 2);
        let gone = ["session-1.bb", "session-1.p1.bb", "session-1.html", "session-1.cases", "session-2.bb"];
        assert_eq!(names(), before.iter().filter(|n| !gone.contains(&n.as_str())).cloned().collect::<Vec<_>>());
    }

    #[test]
    fn part_names() {
        assert_eq!(part_file_name("session-5", 0), "session-5.bb");
        assert_eq!(part_file_name("session-5", 3), "session-5.p3.bb");
        assert_eq!(parse_part_name("session-5.p3.bb"), Some(("session-5".into(), 3)));
        assert_eq!(parse_part_name("session-5-2.bb"), Some(("session-5-2".into(), 0)));
        assert_eq!(parse_part_name("x.txt"), None);
    }
}
