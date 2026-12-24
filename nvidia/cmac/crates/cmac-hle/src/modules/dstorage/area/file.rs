//! `area.bin`, the area map's file in the store's folder (A3, 2026-12-23): pure on bytes.
//!
//! Little endian. A 64-byte header (magic, format, cell size in cm, key kind, runs, the game
//! build's first 16 hash bytes, cells, keys, body bytes, the body's CRC-32), then the cells
//! sorted by id: `cell u32 | visits f32 | dwell_s f32 | last_run u32 | nkeys u16 | nnext u8 |
//! flags u8 | bytes_total u64` (28 B), its keys most-used first (`key u64 | bytes u32 |
//! count_x16 u16 | 0 u16`, 16 B) and its next cells (`cell u32 | count_x16 u16 | 0 u16`, 8 B).
//! Every length is checked against the body: a bad file is a reason and an empty map, never a
//! panic. Written as `area.bin.new` and renamed over `area.bin`, so a run killed mid-save keeps
//! the old file whole.
//!
//! Privacy: the cells are where the player has been. This file never leaves the cache folder
//! (the cache pack packs shaders and pipelines only, zip-logs nothing from the cache).

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

use super::{AreaMap, CellRec, KeyRec, KEYS_PER_CELL_MAX, NEXT_MAX};

pub(super) const NAME: &str = "area.bin";
const NEW: &str = "area.bin.new";
const MAGIC: &[u8; 16] = b"cmac area map\0\0\0";
const FORMAT: u32 = 1;
/// The store's short key (its `KeyHasher` over the 48-byte key, `store::short_key`), v1. A
/// change to what a key means raises it.
const KEY_KIND: u32 = 1;
pub(super) const HEADER: usize = 64;
const CELL_HEAD: usize = 28;
const KEY_REC: usize = 16;
const NEXT_REC: usize = 8;
/// The file's cap; past it the least-visited cells are left out.
pub(super) const FILE_MAX: usize = 128 << 20;

fn cell_cm() -> u32 {
    (cmac_gpu::whereabouts::CELL_M * 100.0) as u32
}

/// The build's identity in the header: the first 16 bytes of the title's hash (hex).
pub(super) fn build_id(hex: &str) -> [u8; 16] {
    let mut id = [0u8; 16];
    for (i, b) in id.iter_mut().enumerate() {
        *b = hex.get(i * 2..i * 2 + 2).and_then(|h| u8::from_str_radix(h, 16).ok()).unwrap_or(0);
    }
    id
}

fn x16(v: f32) -> u16 {
    (v * 16.0).round().clamp(0.0, 65_535.0) as u16
}

/// The bytes of one cell's record.
fn cell_len(rec: &CellRec) -> usize {
    CELL_HEAD + rec.keys.len().min(KEYS_PER_CELL_MAX) * KEY_REC + rec.next.len().min(NEXT_MAX) * NEXT_REC
}

/// The map as `area.bin`'s bytes, deterministic for a map; past `max` bytes the least-visited
/// cells are left out (`true` in the second place then). Pure.
pub(super) fn encode(map: &AreaMap, build: &[u8; 16], max: usize) -> (Vec<u8>, bool) {
    let mut cells: Vec<(&u32, &CellRec)> = map.cells.iter().collect();
    // Keep the most visited under the cap.
    cells.sort_by(|a, b| b.1.visits.total_cmp(&a.1.visits).then(b.1.dwell_s.total_cmp(&a.1.dwell_s)).then(a.0.cmp(b.0)));
    let (mut size, mut kept) = (HEADER, 0);
    for (_, rec) in &cells {
        if size + cell_len(rec) > max {
            break;
        }
        size += cell_len(rec);
        kept += 1;
    }
    let capped = kept < cells.len();
    cells.truncate(kept);
    cells.sort_by_key(|c| *c.0);
    let mut body = Vec::with_capacity(size - HEADER);
    let mut keys_total = 0u32;
    for &(&id, rec) in &cells {
        let mut keys: Vec<(&u64, &KeyRec)> = rec.keys.iter().collect();
        keys.sort_by(|a, b| b.1.count.total_cmp(&a.1.count).then(a.0.cmp(b.0)));
        keys.truncate(KEYS_PER_CELL_MAX);
        let mut next = rec.next.clone();
        next.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        next.truncate(NEXT_MAX);
        let bytes_total: u64 = keys.iter().map(|(_, k)| u64::from(k.bytes)).sum();
        body.extend_from_slice(&id.to_le_bytes());
        body.extend_from_slice(&rec.visits.to_le_bytes());
        body.extend_from_slice(&rec.dwell_s.to_le_bytes());
        body.extend_from_slice(&rec.last_run.to_le_bytes());
        body.extend_from_slice(&(keys.len() as u16).to_le_bytes());
        body.push(next.len() as u8);
        body.push(0);
        body.extend_from_slice(&bytes_total.to_le_bytes());
        for (key, k) in &keys {
            body.extend_from_slice(&key.to_le_bytes());
            body.extend_from_slice(&k.bytes.to_le_bytes());
            body.extend_from_slice(&x16(k.count).to_le_bytes());
            body.extend_from_slice(&[0, 0]);
        }
        for (cell, n) in &next {
            body.extend_from_slice(&cell.to_le_bytes());
            body.extend_from_slice(&x16(*n).to_le_bytes());
            body.extend_from_slice(&[0, 0]);
        }
        keys_total += keys.len() as u32;
    }
    let mut out = Vec::with_capacity(HEADER + body.len());
    out.extend_from_slice(MAGIC);
    for w in [FORMAT, cell_cm(), KEY_KIND, map.runs] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out.extend_from_slice(build);
    for w in [cells.len() as u32, keys_total, body.len() as u32, zlib_rs::crc32::crc32(0, &body)] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out.extend_from_slice(&body);
    (out, capped)
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// `area.bin`'s bytes as a map, or why it was not taken. Pure; never panics.
pub(super) fn decode(b: &[u8], build: &[u8; 16]) -> Result<AreaMap, &'static str> {
    if b.len() < HEADER || b[..16] != *MAGIC {
        return Err("not an area map");
    }
    let word = |at| u32_at(b, at).unwrap_or(0);
    if word(16) != FORMAT {
        return Err("another format");
    }
    if word(20) != cell_cm() {
        return Err("another cell size");
    }
    if word(24) != KEY_KIND {
        return Err("another key kind");
    }
    if b[32..48] != *build {
        return Err("another game build");
    }
    let (cells, body_len, crc) = (word(48) as usize, word(56) as usize, word(60));
    let body = b.get(HEADER..HEADER + body_len).ok_or("cut short")?;
    if b.len() != HEADER + body_len {
        return Err("cut short");
    }
    if zlib_rs::crc32::crc32(0, body) != crc {
        return Err("damaged (CRC)");
    }
    let mut map = AreaMap { runs: word(28), ..AreaMap::default() };
    let mut at = 0;
    for _ in 0..cells {
        let bad = "damaged (lengths)";
        let id = u32_at(body, at).ok_or(bad)?;
        let visits = f32::from_bits(u32_at(body, at + 4).ok_or(bad)?);
        let dwell_s = f32::from_bits(u32_at(body, at + 8).ok_or(bad)?);
        let last_run = u32_at(body, at + 12).ok_or(bad)?;
        let nkeys = usize::from(u16_at(body, at + 16).ok_or(bad)?);
        let nnext = usize::from(*body.get(at + 18).ok_or(bad)?);
        at += CELL_HEAD;
        let mut keys = HashMap::with_capacity(nkeys);
        for _ in 0..nkeys {
            let key = u64_at(body, at).ok_or(bad)?;
            let bytes = u32_at(body, at + 8).ok_or(bad)?;
            let count = f32::from(u16_at(body, at + 12).ok_or(bad)?) / 16.0;
            keys.insert(key, KeyRec { count, bytes, last_visit: 0 });
            at += KEY_REC;
        }
        let mut next = Vec::with_capacity(nnext);
        for _ in 0..nnext {
            next.push((u32_at(body, at).ok_or(bad)?, f32::from(u16_at(body, at + 4).ok_or(bad)?) / 16.0));
            at += NEXT_REC;
        }
        if !visits.is_finite() || !dwell_s.is_finite() {
            return Err(bad);
        }
        map.total_keys += keys.len();
        map.cells.insert(id, CellRec { visits, dwell_s, last_run, keys, next, ..CellRec::default() });
    }
    if at != body.len() {
        return Err("damaged (lengths)");
    }
    Ok(map)
}

/// Reads `dir`'s map (a leftover `area.bin.new` is removed first): the map, whether it came
/// from the file, and the reason it started fresh (none for a missing file).
pub(super) fn load(dir: &Path, build: &[u8; 16]) -> (AreaMap, bool, Option<&'static str>) {
    let _ = std::fs::remove_file(dir.join(NEW));
    match std::fs::read(dir.join(NAME)) {
        Ok(bytes) => match decode(&bytes, build) {
            Ok(map) => (map, true, None),
            Err(why) => (AreaMap::default(), false, Some(why)),
        },
        Err(_) => (AreaMap::default(), false, None),
    }
}

/// Writes `bytes` as `dir`'s map: `.new`, flushed, renamed over `area.bin`.
pub(super) fn save(dir: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let new = dir.join(NEW);
    let written = std::fs::File::create(&new).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    if let Err(e) = written.and_then(|()| std::fs::rename(&new, dir.join(NAME))) {
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }
    Ok(())
}
