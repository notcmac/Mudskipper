//! Reading session files back (2026-12-18): for the report, the detectors and
//! the tests.
//!
//! [`Session::open`] loads every part of a session that is still on disk;
//! [`chunks`] walks one file's chunks. A file cut short (the game killed
//! mid-write) reads up to its last whole chunk and sets
//! [`Session::truncated`]; a damaged chunk in the middle is skipped and
//! counted in [`Session::bad_chunks`].

use crate::schema::{Col, EventKind, EventRec, FrameRec, StrId};
use crate::store::{self, Bytes, ChunkKind, Header, Stats};
use std::collections::HashMap;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// One chunk of a file, decompressed.
#[derive(Debug)]
pub struct Chunk {
    /// The kind's code ([`ChunkKind::from_code`]; unknown codes come through).
    pub kind: u16,
    /// Its place in the file (the chunk header's first byte).
    pub offset: usize,
    /// The raw bytes, or `None` if they did not decompress.
    pub raw: Option<Vec<u8>>,
}

/// The chunks of a file's bytes after its header (`at`: [`Header::decode`]'s end).
pub struct Chunks<'a> {
    bytes: &'a [u8],
    at: usize,
    /// The file ended inside a chunk.
    pub truncated: bool,
}

/// Walks the chunks of `bytes` (a whole file).
pub fn chunks(bytes: &[u8]) -> io::Result<Chunks<'_>> {
    let (_, at) = Header::decode(bytes)?;
    Ok(Chunks { bytes, at, truncated: false })
}

impl Iterator for Chunks<'_> {
    type Item = Chunk;
    fn next(&mut self) -> Option<Chunk> {
        let rest = self.bytes.get(self.at..)?;
        if rest.is_empty() {
            return None;
        }
        if rest.len() < 12 {
            self.truncated = true;
            self.at = self.bytes.len();
            return None;
        }
        let len = u32::from_le_bytes(rest[0..4].try_into().unwrap()) as usize;
        let kind = u16::from_le_bytes(rest[4..6].try_into().unwrap());
        let raw_len = u32::from_le_bytes(rest[8..12].try_into().unwrap()) as usize;
        let Some(packed) = rest.get(12..12 + len) else {
            self.truncated = true;
            self.at = self.bytes.len();
            return None;
        };
        let offset = self.at;
        self.at += 12 + len;
        Some(Chunk { kind, offset, raw: store::decompress(packed, raw_len) })
    }
}

/// A fact about the session, set while it ran ([`crate::set_meta`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetaEntry {
    pub us: u64,
    pub key: String,
    pub value: String,
}

/// A whole session (all its parts still on disk), in memory.
#[derive(Debug, Default)]
pub struct Session {
    /// The first part's header (the oldest part still on disk).
    pub header: Header,
    /// The part files read, oldest first.
    pub parts: Vec<PathBuf>,
    frames: Vec<FrameRec>,
    events: Vec<EventRec>,
    strings: HashMap<u32, String>,
    notes: HashMap<u64, String>,
    /// Facts set while running, in order (the header's are at us 0).
    pub meta: Vec<MetaEntry>,
    /// The recorder's last counts.
    pub stats: Stats,
    /// The last part ended inside a chunk.
    pub truncated: bool,
    /// Chunks that did not decode (skipped).
    pub bad_chunks: u64,
    /// Columns in the files that this build does not know (their values are left out).
    pub unknown_columns: Vec<String>,
}

impl Session {
    /// Every part of `path`'s session still on disk (`path` may be any part).
    pub fn open(path: &Path) -> io::Result<Session> {
        // (A bare file name's parent is "": the current folder. read_dir("")
        // failed with "path not found", 2026-12-18.)
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let Some((session, _)) = store::parse_part_name(name) else {
            return Session::open_parts(&[path.to_owned()]);
        };
        let mut parts: Vec<(u32, PathBuf)> = std::fs::read_dir(dir)?
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().into_string().ok()?;
                let (s, p) = store::parse_part_name(&n)?;
                (s == session).then(|| (p, e.path()))
            })
            .collect();
        parts.sort();
        if parts.is_empty() {
            parts.push((0, path.to_owned()));
        }
        Session::open_parts(&parts.into_iter().map(|p| p.1).collect::<Vec<_>>())
    }

    /// Exactly these files, in this order.
    pub fn open_parts(paths: &[PathBuf]) -> io::Result<Session> {
        let mut s = Session::default();
        for (i, p) in paths.iter().enumerate() {
            let bytes = std::fs::read(p)?;
            s.add_file(&bytes, i == 0)?;
            s.parts.push(p.clone());
        }
        s.finish();
        Ok(s)
    }

    /// A session from one file's bytes.
    pub fn from_bytes(bytes: &[u8]) -> io::Result<Session> {
        let mut s = Session::default();
        s.add_file(bytes, true)?;
        s.finish();
        Ok(s)
    }

    fn add_file(&mut self, bytes: &[u8], first: bool) -> io::Result<()> {
        let (header, _) = Header::decode(bytes)?;
        // This file's columns → this build's.
        let map: Vec<Option<Col>> = header.columns.iter().map(|c| Col::from_name(&c.name)).collect();
        for (c, m) in header.columns.iter().zip(&map) {
            if m.is_none() && !self.unknown_columns.contains(&c.name) {
                self.unknown_columns.push(c.name.clone());
            }
        }
        if first {
            for (k, v) in &header.meta {
                self.meta.push(MetaEntry { us: 0, key: k.clone(), value: v.clone() });
            }
            self.header = header;
        }
        let mut it = chunks(bytes)?;
        for chunk in it.by_ref() {
            let Some(raw) = chunk.raw else {
                self.bad_chunks += 1;
                continue;
            };
            if self.add_chunk(chunk.kind, &raw, &map).is_none() {
                self.bad_chunks += 1;
            }
        }
        self.truncated |= it.truncated;
        Ok(())
    }

    fn add_chunk(&mut self, kind: u16, raw: &[u8], map: &[Option<Col>]) -> Option<()> {
        match ChunkKind::from_code(kind) {
            Some(ChunkKind::Frames) => {
                let (rows, cols, v) = store::decode_columns(raw)?;
                for r in 0..rows {
                    let mut f = FrameRec::ZERO;
                    for c in 0..cols {
                        if let Some(Some(col)) = map.get(c) {
                            f.set(*col, v[r * cols + c]);
                        }
                    }
                    self.frames.push(f);
                }
            }
            Some(ChunkKind::Events) => self.events.extend(store::decode_events(raw)?),
            Some(ChunkKind::Strings) => {
                let mut b = Bytes::new(raw);
                while !b.done() {
                    let id = b.u32()?;
                    self.strings.insert(id, b.str32()?);
                }
            }
            Some(ChunkKind::Notes) => {
                let mut b = Bytes::new(raw);
                while !b.done() {
                    let id = b.u64()?;
                    self.notes.insert(id, b.str32()?);
                }
            }
            Some(ChunkKind::Meta) => {
                let mut b = Bytes::new(raw);
                while !b.done() {
                    let us = b.u64()?;
                    let key = b.str32()?;
                    let value = b.str32()?;
                    self.meta.push(MetaEntry { us, key, value });
                }
            }
            Some(ChunkKind::Stats) => self.stats = store::decode_stats(raw)?,
            None => {}
        }
        Some(())
    }

    fn finish(&mut self) {
        // Frames come from one thread in order; events from many, a few
        // microseconds out of order at most.
        self.frames.sort_by_key(|f| (f.time_us(), f.frame()));
        // (Screens of the title's UI only, flagged LOADING as the engine
        // does since 2026-12-18: older sessions get the same here.)
        crate::schema::ui_only::mark(&mut self.frames);
        self.events.sort_by_key(|e| (e.us, e.id));
        self.meta.sort_by_key(|m| m.us);
    }

    pub fn frames(&self) -> &[FrameRec] {
        &self.frames
    }

    /// The frames to fill in place (`crate::upgrade`: older sessions' memory
    /// columns from their log).
    pub(crate) fn frames_mut(&mut self) -> &mut [FrameRec] {
        &mut self.frames
    }

    #[cfg(test)]
    pub(crate) fn frames_vec_mut(&mut self) -> &mut Vec<FrameRec> {
        &mut self.frames
    }

    /// An empty session of `schema` that began at `started_unix_ms` (tests).
    #[cfg(test)]
    pub(crate) fn empty_for_tests(schema: u32, started_unix_ms: u64) -> Session {
        let mut s = Session::default();
        s.header.schema = schema;
        s.header.started_unix_ms = started_unix_ms;
        s
    }

    pub fn events(&self) -> &[EventRec] {
        &self.events
    }

    /// Frames whose [`Col::TimeUs`] is in `us`.
    pub fn frames_between(&self, us: Range<u64>) -> &[FrameRec] {
        let a = self.frames.partition_point(|f| f.time_us() < us.start);
        let b = self.frames.partition_point(|f| f.time_us() < us.end);
        &self.frames[a..b.max(a)]
    }

    /// Events whose time is in `us`.
    pub fn events_between(&self, us: Range<u64>) -> &[EventRec] {
        let a = self.events.partition_point(|e| e.us < us.start);
        let b = self.events.partition_point(|e| e.us < us.end);
        &self.events[a..b.max(a)]
    }

    /// Events of one kind, in time order.
    pub fn events_of(&self, kind: EventKind) -> impl Iterator<Item = &EventRec> + '_ {
        self.events.iter().filter(move |e| e.kind == kind as u16)
    }

    /// The event with this id.
    pub fn event(&self, id: u64) -> Option<&EventRec> {
        self.events.iter().find(|e| e.id == id)
    }

    /// The frame record with this frame number.
    pub fn frame(&self, frame: u64) -> Option<&FrameRec> {
        self.frames.iter().find(|f| f.frame() == frame)
    }

    /// An interned string.
    pub fn string(&self, id: StrId) -> Option<&str> {
        self.strings.get(&id.0).map(String::as_str)
    }

    /// An event's note.
    pub fn note(&self, event_id: u64) -> Option<&str> {
        self.notes.get(&event_id).map(String::as_str)
    }

    /// The last value set for a meta key (header or while running).
    pub fn meta_value(&self, key: &str) -> Option<&str> {
        self.meta.iter().rev().find(|m| m.key == key).map(|m| m.value.as_str())
    }

    /// First to last frame's time.
    pub fn time_range_us(&self) -> Range<u64> {
        match (self.frames.first(), self.frames.last()) {
            (Some(a), Some(b)) => a.time_us()..b.time_us() + 1,
            _ => 0..0,
        }
    }
}

/// The newest session in `dir` (by modified time): a path for [`Session::open`].
pub fn latest(dir: &Path) -> io::Result<Option<PathBuf>> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for e in std::fs::read_dir(dir)?.flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "bb") {
            continue;
        }
        let t = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().is_none_or(|b| t > b.0) {
            best = Some((t, p));
        }
    }
    Ok(best.map(|b| b.1))
}
