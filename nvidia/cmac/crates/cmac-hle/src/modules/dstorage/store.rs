//! The decoded-result store: the bytes a BCPack request with a file source
//! decoded to, kept across runs so that the same request again is a read
//! of the store and a copy, with no inflate and no BCPack decode. Plain zlib
//! requests of 16 KiB or more were kept as well, under their own 8 GiB cap
//! (vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later, 2475487). Since
//! 2026-12-22 those a former run stored are still served and no more are
//! written ([`ZlibStore`]; vodka v0.9.0, fd610c0 and 8bb6d89, its #4993).
//!
//! An entry is keyed by what decides its bytes: the file as the title
//! opened it (its path, size and modification time), the source offset and
//! size, the size between the zlib and BCPack stages (with zlib), the
//! options' decoding bits and the destination size. A request from a
//! memory source is never served, and a decode that failed is never
//! stored.
//!
//! Two files in `dstorage` of the cache: `data.bin`, records appended one
//! after another (magic, path length, key, path, decoded bytes), and
//! `index.bin`, one fixed record per entry (key, where its data record
//! starts, its lengths, the decoded bytes' CRC-32, the record's own CRC-32),
//! written after the data record. Both start with the store's identity: a
//! magic and the BLAKE3 of the store's format, the BCPack decoder's source
//! and tables, and this module's sources; another identity empties both.
//! At the start the index is read whole: a record whose CRC fails or that
//! points past the data is ignored, a torn record at the end and data no
//! record names (a run killed while writing) are cut off. A hit reads the
//! record and checks its magic, key, path and CRC before it is served; one
//! that fails is dropped from the index and decoded again.
//!
//! Entries are written by one thread from a queue of at most 256 MiB of
//! decoded bytes; a result that does not fit is not stored (counted). The
//! store stops taking entries at `CMAC_DSTORAGE_CACHE_GB` of data
//! (256 by default), or sooner when storing more would leave its drive
//! with less than [`KEEP_FREE`] free ([`Room`]).
//!
//! With the learning library on (the learning plan's A1, 2026-12-23; one gate,
//! `cmac_gpu::new_work::on_before_host(Part::Library)`, read at
//! `dstorage::use_cache`), the store learns which entries each run uses
//! ([`library`]'s `use.bin`), counts its cap (40 GB by default) on live bytes
//! and, past it, drops the coldest entries (tombstone index records, which an
//! older engine reads as bad and skips) instead of stopping, and gives their
//! disk space back. With it off the two files are written exactly as before.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::os::windows::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use super::scratch::{RETAIN_CAP as SCRATCH_RETAIN_CAP, Scratch};
use super::{BCPACK, MEMORY_SOURCE, Request, ZLIB};

/// The learning library (A1): a child of this module so that it shares the store's own types.
#[path = "library.rs"]
mod library;
pub(crate) use library::add_status_hook;

/// `CMAC_DSTORAGE_CACHE_CHECK=1`, diagnostics builds: a hit is decoded
/// as well and the two compared.
pub(crate) fn check() -> bool {
    static CHECK: OnceLock<bool> = OnceLock::new();
    cfg!(feature = "diagnostics")
        // LarpCity #5850 (RedactedMule, b44b6c9ed): the value is read with the spaces around it gone
        // (cmd keeps one after `set X=1 && ...`) (2026-12-12).
        && *CHECK.get_or_init(|| std::env::var_os("CMAC_DSTORAGE_CACHE_CHECK").is_some_and(|v| v.to_str().is_some_and(|s| s.trim() == "1")))
}

const MAGIC: &[u8; 16] = b"cmac dstorage\0\0\0";
/// The layout of the two files.
const FORMAT: u32 = 1;
/// Magic and identity.
const HEADER: u64 = 48;
const KEY: usize = 48;
/// Key, data offset, path length, decoded length, decoded CRC, own CRC.
const INDEX_RECORD: usize = KEY + 8 + 4 + 4 + 4 + 4;
const RECORD_MAGIC: u32 = u32::from_le_bytes(*b"LDSR");
/// Magic, path length, key.
const RECORD_HEAD: usize = 4 + 4 + KEY;
/// Decoded bytes waiting for the writer.
const QUEUE_BYTES: u64 = 256 << 20;
const DEFAULT_CAP_GB: u64 = 256;
/// Plain zlib requests (no BCPack) can be kept too, from this destination size
/// up, under their own cap of [`DEFAULT_ZLIB_CAP_MB`] (`CMAC_DSTORAGE_ZLIB_CAP_MB`;
/// which of them are served and written: [`ZlibStore`]). Smaller reads cost more
/// to look up and read back than to inflate. From vodka 0.8.1
/// (skuza-oss/vodka, GPL-3.0-or-later), 2475487 "persist plain-ZLIB
/// dstorage store with 8 GiB cap".
const ZLIB_STORE_MIN_BYTES: u32 = 16 * 1024;
const DEFAULT_ZLIB_CAP_MB: u64 = 8192;
/// What the store leaves free on its drive: the rest of the cache, the
/// logs and a page file on the same drive need room too, and a full drive
/// fails far from the store (#5223).
const KEEP_FREE: u64 = 10 << 30;
/// Bytes stored between two looks at the drive's free space.
const LOOK_EVERY: u64 = 256 << 20;
/// Payloads up to this size are merged with their record header into one write.
const WRITE_MERGE_MAX: usize = 16 << 10;
/// Records read per chunk when loading `index.bin` at startup (~64 KiB).
const INDEX_CHUNK_RECORDS: usize = 910;

const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;

/// Not opened yet, being read, serving, or failed to open (nothing served
/// or stored).
const OFF: u8 = 0;
const LOADING: u8 = 1;
const READY: u8 = 2;
const FAILED: u8 = 3;
static STATE: AtomicU8 = AtomicU8::new(OFF);
/// Cleared when a write fails or the cap is reached: nothing more is stored.
static WRITING: AtomicBool = AtomicBool::new(true);
static FULL: AtomicBool = AtomicBool::new(false);
/// What set [`FULL`] first was the drive's reserve, not the cap (898 tells them apart).
static DRIVE_FULL: AtomicBool = AtomicBool::new(false);
/// The plain zlib entries' cap reached (BCPack entries still go in).
static FULL_ZLIB: AtomicBool = AtomicBool::new(false);
/// Bytes of the data file held by plain zlib records.
static ZLIB_BYTES: AtomicU64 = AtomicU64::new(0);
static PENDING: AtomicU64 = AtomicU64::new(0);

// Counts since the start, monotonic (the last two are the store's size, gauges): each reader
// diffs against its own last copy (the diagnostics report, the black box's event 898, the
// minute's work line; the learning plan's Phase 0, 2026-12-23: the report used to empty them).
static HITS: AtomicU64 = AtomicU64::new(0);
static HIT_BYTES: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static BAD: AtomicU64 = AtomicU64::new(0);
static MEMORY: AtomicU64 = AtomicU64::new(0);
static UNREADY: AtomicU64 = AtomicU64::new(0);
static UNKNOWN_FILE: AtomicU64 = AtomicU64::new(0);
static STORED: AtomicU64 = AtomicU64::new(0);
static STORED_BYTES: AtomicU64 = AtomicU64::new(0);
static DUPLICATES: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static OVER_CAP: AtomicU64 = AtomicU64::new(0);
static CHECKED: AtomicU64 = AtomicU64::new(0);
static DIFFERENT: AtomicU64 = AtomicU64::new(0);
static ENTRIES: AtomicU64 = AtomicU64::new(0);
static DATA_END: AtomicU64 = AtomicU64::new(0);
/// The store was emptied at this start because another identity made it.
static IDENTITY_CHANGED: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct KeyHasher(u64);

impl Hasher for KeyHasher {
    #[inline]
    fn finish(&self) -> u64 {
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}

type IndexMap = HashMap<Key, Loc, BuildHasherDefault<KeyHasher>>;
type ShortMap = HashMap<u64, Key, BuildHasherDefault<KeyHasher>>;

/// The index in memory: by key, where the entry is; and, with the library on, the short key
/// ([`short_key`]) to the whole key, kept in step (the learning plan's A3 and A4 hold short
/// keys and read records by the whole one). Reads go through `Deref` to the map; every change
/// goes through [`Index::insert`] and [`Index::remove`] so that the two never drift.
#[derive(Default)]
struct Index {
    map: IndexMap,
    short: Option<ShortMap>,
}

impl std::ops::Deref for Index {
    type Target = IndexMap;
    fn deref(&self) -> &IndexMap {
        &self.map
    }
}

impl Index {
    fn new(map: IndexMap, short_keys: bool) -> Self {
        let short = short_keys.then(|| map.keys().map(|k| (short_key(k), *k)).collect());
        Self { map, short }
    }

    fn insert(&mut self, key: Key, loc: Loc) -> Option<Loc> {
        if let Some(short) = &mut self.short {
            // A short key two keys share (about one in 2^64 a pair) names the later one.
            short.insert(short_key(&key), key);
        }
        self.map.insert(key, loc)
    }

    fn remove(&mut self, key: &Key) -> Option<Loc> {
        let old = self.map.remove(key);
        if old.is_some()
            && let Some(short) = &mut self.short
        {
            let s = short_key(key);
            if short.get(&s) == Some(key) {
                short.remove(&s);
            }
        }
        old
    }

    fn key_of(&self, short: u64) -> Option<Key> {
        self.short.as_ref()?.get(&short).copied()
    }
}

struct Store {
    data: PathBuf,
    cap: u64,
    /// The plain zlib records' own cap ([`DEFAULT_ZLIB_CAP_MB`]).
    zlib_cap: u64,
    /// By the exact 48-byte request key: where the entry's data record is.
    index: RwLock<Index>,
    queue: Mutex<VecDeque<Entry>>,
    wake: Condvar,
    /// The learning library is on in this run: [`load`] makes [`Store::library`].
    library_on: bool,
    library: OnceLock<library::Library>,
}

impl Store {
    fn new(dir: &Path, cap: u64) -> Self {
        Self {
            data: dir.join("data.bin"),
            cap,
            zlib_cap: DEFAULT_ZLIB_CAP_MB << 20,
            index: RwLock::new(Index::default()),
            queue: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
            library_on: false,
            library: OnceLock::new(),
        }
    }

    /// A store with the learning library on.
    fn with_library(dir: &Path, cap: u64) -> Self {
        Self { library_on: true, ..Self::new(dir, cap) }
    }

    fn library(&self) -> Option<&library::Library> {
        self.library.get()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Loc {
    offset: u64,
    path_len: u32,
    len: u32,
    crc: u32,
    /// The index record's number in `index.bin` (the library's `use.bin` record).
    slot: u32,
}

impl Loc {
    fn record_len(&self) -> u64 {
        // In u64, not usize: a corrupt index record's `path_len` and `len`
        // must not wrap the sum (and thus the bounds check) on 32-bit.
        RECORD_HEAD as u64 + u64::from(self.path_len) + u64::from(self.len)
    }
}

struct Entry {
    key: Key,
    path: Box<str>,
    bytes: Kept,
}

static STORE: OnceLock<Store> = OnceLock::new();

fn parse_cap_bytes(raw: Option<&str>) -> u64 {
    raw.and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_CAP_GB)
        .saturating_mul(1 << 30)
}

/// `CMAC_DSTORAGE_CACHE_GB` (the one override), by whether the library is on: its default is
/// 40 GB with the library ([`library::DEFAULT_CAP_GB`]), 256 without ([`parse_cap_bytes`]).
fn parse_cap_bytes_for(raw: Option<&str>, library: bool) -> u64 {
    if !library {
        return parse_cap_bytes(raw);
    }
    raw.and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(library::DEFAULT_CAP_GB)
        .saturating_mul(1 << 30)
}

fn parse_zlib_cap_bytes(raw: Option<&str>) -> u64 {
    raw.and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_ZLIB_CAP_MB)
        .saturating_mul(1 << 20)
}

/// What the store does with plain zlib requests (`CMAC_DSTORAGE_STORE_ZLIB`).
///
/// They were written to the disk while the player drove, up to 8 GiB of them,
/// to save the inflate of a block at its next use: vodka took that
/// writing out of play in v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later, fd610c0
/// and 8bb6d89, its #4993), for every PC. There the entries of earlier runs
/// are no longer read either. Here they still are, unless told not to: they
/// are on the player's disk already, a hit saves the inflate and costs no
/// write (ours, 2026-12-22).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ZlibStore {
    /// `0`: neither served nor written.
    Off,
    /// The default: what a former run stored is served, nothing is written.
    Read,
    /// `1`: served and written, as before 2026-12-22.
    Write,
}

impl ZlibStore {
    fn by(value: Option<&str>) -> Self {
        match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("0" | "off" | "false" | "no") => Self::Off,
            Some("1" | "on" | "true" | "yes") => Self::Write,
            _ => Self::Read,
        }
    }

    /// Whether a plain zlib request is looked up, the store holding `held`
    /// bytes of them: one that holds none is not asked.
    fn serves(self, held: u64) -> bool {
        match self {
            Self::Off => false,
            Self::Read => held != 0,
            Self::Write => true,
        }
    }

    /// Whether an entry of this kind (`plain_zlib`, else BCPack) is written.
    fn writes(self, plain_zlib: bool) -> bool {
        !plain_zlib || self == Self::Write
    }
}

/// `CMAC_DSTORAGE_STORE_ZLIB`, read once.
fn zlib_store() -> ZlibStore {
    static MODE: OnceLock<ZlibStore> = OnceLock::new();
    *MODE.get_or_init(|| ZlibStore::by(std::env::var("CMAC_DSTORAGE_STORE_ZLIB").ok().as_deref()))
}

/// Disables further writes and drops any queued entries under `store.queue`'s
/// lock so no racing producer can push an entry after the queue is cleared.
fn stop_writing_with(store: &Store, writing: &AtomicBool) {
    let mut queue = store.queue.lock().unwrap_or_else(|e| e.into_inner());
    writing.store(false, Release);
    queue.clear();
}

/// Marks store startup as failed, disables writes, and drains any entries
/// queued while `STATE == LOADING` so their decoded buffers are not leaked
/// for the rest of the process lifetime.
fn fail_open_with(store: &Store, state: &AtomicU8, writing: &AtomicBool) {
    state.store(FAILED, Release);
    stop_writing_with(store, writing);
}

/// Enqueues `entry` if writing is still enabled under `store.queue`'s lock.
/// Returns `false` (dropping `entry` immediately) once `stop_writing_with`
/// has disabled writes.
fn enqueue_entry(store: &Store, writing: &AtomicBool, entry: Entry) -> bool {
    let mut queue = store.queue.lock().unwrap_or_else(|e| e.into_inner());
    if !writing.load(Acquire) {
        return false;
    }
    queue.push_back(entry);
    drop(queue);
    store.wake.notify_one();
    true
}

/// Keeps decoded results in `dir` (a folder of the cache) across runs. The
/// store is read on a thread of its own; until it is, nothing is served.
/// `library`: the learning library is on in this run (its one gate, read by the caller).
pub(crate) fn open(dir: PathBuf, library: bool) {
    let cap = parse_cap_bytes_for(std::env::var("CMAC_DSTORAGE_CACHE_GB").ok().as_deref(), library);
    let mut store = if library { Store::with_library(&dir, cap) } else { Store::new(&dir, cap) };
    store.zlib_cap = parse_zlib_cap_bytes(std::env::var("CMAC_DSTORAGE_ZLIB_CAP_MB").ok().as_deref());
    if STORE.set(store).is_err() {
        return;
    }
    tracing::info!(
        library,
        cap_gb = cap >> 30,
        plain_zlib = ?zlib_store(),
        yields_to_reads = super::policy().store_yield,
        "dstorage store: the learning library (CMAC_LIBRARY; cap CMAC_DSTORAGE_CACHE_GB, 40 with the library, 256 \
         without); plain zlib results (CMAC_DSTORAGE_STORE_ZLIB: 0 off, unset read only, 1 written too); \
         writing waits while reads are under way (CMAC_DSTORAGE_STORE_YIELD)"
    );
    STATE.store(LOADING, Release);
    let started = std::thread::Builder::new()
        .name("dstorage store".into())
        .spawn(move || {
            let Some(store) = STORE.get() else { return };
            match load(store, &dir) {
                Ok(files) => {
                    STATE.store(READY, Release);
                    write(store, files);
                }
                Err(error) => {
                    fail_open_with(store, &STATE, &WRITING);
                    tracing::warn!(dir = %dir.display(), %error, "dstorage store: cannot be opened; nothing is stored or served");
                }
            }
        });
    if started.is_err() {
        if let Some(store) = STORE.get() {
            fail_open_with(store, &STATE, &WRITING);
        } else {
            STATE.store(FAILED, Release);
            WRITING.store(false, Release);
        }
    }
}

/// The store's identity: its format and the decoder (its source and
/// tables), which fix an entry's bytes. A change to what a key means or
/// to the stages before the decoder (`super::unpacked_source`) raises
/// [`FORMAT`].
fn identity() -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&FORMAT.to_le_bytes());
    for part in cmac_formats::bcpack::IDENTITY {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    // the A/B switch changes what the decoder writes for BC7
    hash.update(&[u8::from(cmac_formats::bcpack::old_bc7_reading())]);
    // So does `CMAC_BC7_ROTATION_FIX=1` (`cmac_formats::bcpack` `rotation_fix`,
    // read the same way here so that the decoder's source, part of the
    // identity, stays as it was): with it on, another store, so that entries
    // decoded without it are not served (Mudskipper's same fix,
    // `mudskipper-hle` `dstorage\store.rs`). Off, the identity is as before.
    if std::env::var_os("CMAC_BC7_ROTATION_FIX").is_some_and(|v| v == "1") {
        hash.update(b"CMAC_BC7_ROTATION_FIX=1");
    }
    *hash.finalize().as_bytes()
}

/// The open data and index files and where each ends.
struct Files {
    data: std::fs::File,
    index: std::fs::File,
    data_end: u64,
    index_end: u64,
}

/// How far the data may grow and still leave [`KEEP_FREE`] on the drive,
/// as of the last look at its free space; looked at again once
/// [`LOOK_EVERY`] more is stored. A drive whose free space cannot be
/// asked takes nothing more.
struct Room {
    /// Where the data may end.
    limit: u64,
    /// Where the data ends when the free space is looked at again.
    look_at: u64,
}

impl Room {
    /// Nothing looked at yet: the first entry looks.
    fn new() -> Self {
        Self { limit: 0, look_at: 0 }
    }

    /// Whether `len` more bytes after `end` leave the drive [`KEEP_FREE`],
    /// with `free` asked when it is time to look.
    fn allows(&mut self, end: u64, len: u64, free: impl FnOnce() -> Option<u64>) -> bool {
        let after = end.saturating_add(len);
        if after > self.look_at {
            self.limit = free().map_or(end, |free| end.saturating_add(free.saturating_sub(KEEP_FREE)));
            self.look_at = end.saturating_add(LOOK_EVERY);
        }
        after <= self.limit
    }
}

fn read_all_at(file: &std::fs::File, mut out: &mut [u8], mut at: u64) -> std::io::Result<()> {
    while !out.is_empty() {
        match file.seek_read(out, at)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            n => {
                out = &mut out[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}

fn write_all_at(file: &std::fs::File, mut bytes: &[u8], mut at: u64) -> std::io::Result<()> {
    while !bytes.is_empty() {
        match file.seek_write(bytes, at)? {
            0 => return Err(std::io::ErrorKind::WriteZero.into()),
            n => {
                bytes = &bytes[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}

/// One index record: the key, where its data record starts, its lengths, the decoded bytes'
/// CRC-32 and the record's own CRC-32 (a tombstone: [`library::TOMBSTONE`] and zero lengths).
fn index_record(key: &Key, loc: &Loc) -> [u8; INDEX_RECORD] {
    let mut record = [0u8; INDEX_RECORD];
    record[..KEY].copy_from_slice(&key.0);
    record[KEY..KEY + 8].copy_from_slice(&loc.offset.to_le_bytes());
    record[KEY + 8..KEY + 12].copy_from_slice(&loc.path_len.to_le_bytes());
    record[KEY + 12..KEY + 16].copy_from_slice(&loc.len.to_le_bytes());
    record[KEY + 16..KEY + 20].copy_from_slice(&loc.crc.to_le_bytes());
    let own = zlib_rs::crc32::crc32(0, &record[..INDEX_RECORD - 4]);
    record[INDEX_RECORD - 4..].copy_from_slice(&own.to_le_bytes());
    record
}

/// An index record read back (`slot` its number), or `None` when its own CRC fails.
fn parse_index_record(record: &[u8], slot: u32) -> Option<(Key, Loc)> {
    let word = |off: usize| u32::from_le_bytes(record[off..off + 4].try_into().unwrap_or_default());
    if record.len() != INDEX_RECORD || zlib_rs::crc32::crc32(0, &record[..INDEX_RECORD - 4]) != word(INDEX_RECORD - 4) {
        return None;
    }
    let loc = Loc {
        offset: u64::from_le_bytes(record[KEY..KEY + 8].try_into().unwrap_or_default()),
        path_len: word(KEY + 8),
        len: word(KEY + 12),
        crc: word(KEY + 16),
        slot,
    };
    Some((Key(record[..KEY].try_into().unwrap_or([0; KEY])), loc))
}

/// The magic and identity both files start with.
fn file_header(identity: &[u8; 32]) -> [u8; HEADER as usize] {
    let mut header = [0u8; HEADER as usize];
    header[..16].copy_from_slice(MAGIC);
    header[16..].copy_from_slice(identity);
    header
}

/// Opens the two files (emptied if another identity made them) and reads
/// the index. A compaction the library finished in an earlier run is put in
/// place first ([`library::recover`]); with the library on, its learning is
/// read too ([`library::Library::open`]).
fn load(store: &Store, dir: &Path) -> std::io::Result<Files> {
    let identity = identity();
    let recovered = library::recover(dir, &identity);
    if recovered == library::Recovered::HalfSwapped {
        // (Review of waves 0-2: opened now, the old index would cut the new data.)
        if store.library_on {
            library::report_half_swap();
        }
        return Err(std::io::Error::other("a compaction is half in place; the store opens at the next start"));
    }
    let open = |name: &str| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            // A second process does not write the same store.
            .share_mode(FILE_SHARE_READ)
            .open(dir.join(name))
    };
    let (data, index) = (open("data.bin")?, open("index.bin")?);
    let header = file_header(&identity);
    let ours = |file: &std::fs::File| {
        let mut found = [0u8; HEADER as usize];
        read_all_at(file, &mut found, 0).is_ok() && found == header
    };
    if !(ours(&data) && ours(&index)) {
        let had = data.metadata()?.len();
        data.set_len(0)?;
        index.set_len(0)?;
        write_all_at(&data, &header, 0)?;
        write_all_at(&index, &header, 0)?;
        // The library's own files belong to the old identity too.
        library::forget_files(dir);
        IDENTITY_CHANGED.store(had > 0, Relaxed);
        tracing::info!(
            dir = %dir.display(),
            emptied_mb = had >> 20,
            "dstorage store: new (another decoder, format or none before)"
        );
        let files = Files {
            data,
            index,
            data_end: HEADER,
            index_end: HEADER,
        };
        let map = IndexMap::default();
        if store.library_on {
            let opened = library::Library::open(library::Opened {
                dir,
                identity,
                slots: 0,
                first_record: None,
                map: &map,
                data: &files.data,
                data_end: HEADER,
                recovered,
                emptied: (had > 0).then_some(had),
                cut: 0,
            });
            let _ = store.library.set(opened);
        }
        *store.index.write().unwrap_or_else(|e| e.into_inner()) = Index::new(map, store.library_on);
        return Ok(files);
    }
    let data_len = data.metadata()?.len();
    let index_len = index.metadata()?.len();
    let whole = (index_len - HEADER) as usize / INDEX_RECORD;
    let mut map = IndexMap::with_capacity_and_hasher(whole, Default::default());
    let (mut data_end, mut bad) = (HEADER, 0u64);
    let (mut tombstones, mut superseded) = (0u64, 0u64);
    let mut zlib_bytes = 0u64;
    let mut first_record: Option<[u8; INDEX_RECORD]> = None;
    let mut chunk = vec![0u8; INDEX_CHUNK_RECORDS.min(whole.max(1)) * INDEX_RECORD];
    let mut remaining = whole;
    let mut at = HEADER;
    let mut slot = 0u32;
    while remaining > 0 {
        let take = remaining.min(INDEX_CHUNK_RECORDS);
        let bytes = take * INDEX_RECORD;
        read_all_at(&index, &mut chunk[..bytes], at)?;
        for record in chunk[..bytes].chunks_exact(INDEX_RECORD) {
            let this = slot;
            slot = slot.saturating_add(1);
            if first_record.is_none() {
                first_record = record.try_into().ok();
            }
            let Some((key, loc)) = parse_index_record(record, this) else {
                bad += 1;
                continue;
            };
            // A tombstone (the library dropped the key): the key's earlier record is no
            // longer served. Read in both modes; only the library writes them.
            if loc.offset == library::TOMBSTONE {
                tombstones += 1;
                map.remove(&key);
                continue;
            }
            if loc.offset < HEADER || loc.offset.saturating_add(loc.record_len()) > data_len {
                bad += 1;
                continue;
            }
            if key.plain_zlib() {
                zlib_bytes = zlib_bytes.saturating_add(loc.record_len());
            }
            // A later record of a key (one stored again after a bad read) wins.
            if map.insert(key, loc).is_some() {
                superseded += 1;
            }
            data_end = data_end.max(loc.offset + loc.record_len());
        }
        remaining -= take;
        at += bytes as u64;
    }
    let index_end = HEADER + (whole * INDEX_RECORD) as u64;
    if index_len > index_end {
        index.set_len(index_end)?;
    }
    if data_len > data_end {
        data.set_len(data_end)?;
    }
    ENTRIES.store(map.len() as u64, Relaxed);
    DATA_END.store(data_end, Relaxed);
    ZLIB_BYTES.store(zlib_bytes, Relaxed);
    tracing::info!(
        dir = %dir.display(),
        entries = map.len(),
        mb = data_end >> 20,
        cap_gb = store.cap >> 30,
        zlib_mb = zlib_bytes >> 20,
        zlib_cap_mb = store.zlib_cap >> 20,
        bad_records = bad,
        tombstones,
        superseded,
        torn_index_bytes = index_len - index_end,
        unindexed_data_bytes = data_len - data_end,
        "dstorage store: read"
    );
    if store.library_on {
        let opened = library::Library::open(library::Opened {
            dir,
            identity,
            slots: whole as u32,
            first_record,
            map: &map,
            data: &data,
            data_end,
            recovered,
            emptied: None,
            cut: (index_len - index_end) + (data_len - data_end),
        });
        let _ = store.library.set(opened);
    }
    *store.index.write().unwrap_or_else(|e| e.into_inner()) = Index::new(map, store.library_on);
    Ok(Files {
        data,
        index,
        data_end,
        index_end,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteOutcome {
    Stored,
    Duplicate,
    OverCap,
    OverZlibCap,
    Oversized,
    /// Storing it would leave the drive with less than [`KEEP_FREE`].
    DriveFull,
}

/// Records grouped in the writer's buffer before one data write (vodka 0.8.1,
/// skuza-oss/vodka, GPL-3.0-or-later, d494eb0, #2826 by @fantastic-candy). A
/// single header and its merged payload can exceed it.
const WRITE_GROUP_BYTES: usize = 256 << 10;
/// Most entries and payload bytes taken from the queue for one index write.
const WRITE_BATCH_MAX: usize = 32;
const WRITE_BATCH_BYTES: usize = 16 << 20;

/// Appends one entry to `files` and publishes it into `store.index` (one
/// batch of one; tests and callers that write a single entry).
#[cfg_attr(not(test), allow(dead_code))]
fn append_entry(
    store: &Store,
    files: &mut Files,
    entry: &Entry,
    write_buf: &mut Vec<u8>,
) -> std::io::Result<WriteOutcome> {
    let mut outcomes = Vec::with_capacity(1);
    append_batch_with(
        store,
        files,
        std::slice::from_ref(entry),
        |_, _| true,
        write_buf,
        &mut Vec::new(),
        &mut outcomes,
        write_all_at,
    )?;
    Ok(outcomes.first().copied().unwrap_or(WriteOutcome::Duplicate))
}

/// Appends `batch` to `files` in order: the data records of adjacent entries
/// grouped into writes of up to [`WRITE_GROUP_BYTES`] (a large payload
/// written from its own bytes, not copied), then one index write for them
/// all, and only then publishes them into `store.index`. `room` says whether
/// a record of `len` bytes may go at `end` (the drive's free space). Each
/// entry's outcome is pushed to `outcomes`. A failed write publishes nothing:
/// at the next start, index records past the data are cut off. Ported from
/// vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later), d494eb0 (#2826).
#[allow(clippy::too_many_arguments)]
fn append_batch_with(
    store: &Store,
    files: &mut Files,
    batch: &[Entry],
    mut room: impl FnMut(u64, u64) -> bool,
    write_buf: &mut Vec<u8>,
    index_buf: &mut Vec<u8>,
    outcomes: &mut Vec<WriteOutcome>,
    write_at: impl Fn(&std::fs::File, &[u8], u64) -> std::io::Result<()>,
) -> std::io::Result<()> {
    // The buffered bytes are the contiguous run ending at `end`.
    let flush = |buf: &mut Vec<u8>, end: u64| -> std::io::Result<()> {
        if !buf.is_empty() {
            write_at(&files.data, buf, end - buf.len() as u64)?;
            buf.clear();
        }
        Ok(())
    };
    write_buf.clear();
    index_buf.clear();
    let mut next_end = files.data_end;
    let mut zlib_bytes = ZLIB_BYTES.load(Relaxed);
    // With the library on, each cap counts live bytes (dead records' bytes stay in the file).
    let lib = store.library();
    let (mut live_bcpack, mut live_zlib) =
        lib.map_or((0, 0), |lib| (lib.live_bcpack.load(Relaxed), lib.live_zlib.load(Relaxed)));
    let first_slot = ((files.index_end - HEADER) / INDEX_RECORD as u64) as u32;
    let mut committed: Vec<(Key, Loc)> = Vec::with_capacity(batch.len());
    for entry in batch {
        let duplicate = committed.iter().any(|(key, _)| *key == entry.key)
            || store.index.read().unwrap_or_else(|e| e.into_inner()).contains_key(&entry.key);
        if duplicate {
            outcomes.push(WriteOutcome::Duplicate);
            continue;
        }
        let bytes = &entry.bytes.0;
        let (Ok(path_len), Ok(len)) = (u32::try_from(entry.path.len()), u32::try_from(bytes.len())) else {
            outcomes.push(WriteOutcome::Oversized);
            continue;
        };
        let loc = Loc {
            offset: next_end,
            path_len,
            len,
            crc: zlib_rs::crc32::crc32(0, bytes),
            slot: first_slot.saturating_add(committed.len() as u32),
        };
        // Each kind under its own cap: plain zlib under `zlib_cap`, BCPack (the
        // rest of the data) under `cap` (vodka 0.8.1, 2475487).
        let plain_zlib = entry.key.plain_zlib();
        let (held_zlib, held_bcpack) = match lib {
            Some(_) => (live_zlib, live_bcpack),
            None => (zlib_bytes, next_end.saturating_sub(zlib_bytes)),
        };
        if plain_zlib {
            if held_zlib.saturating_add(loc.record_len()) > store.zlib_cap {
                outcomes.push(WriteOutcome::OverZlibCap);
                continue;
            }
        } else if held_bcpack.saturating_add(loc.record_len()) > store.cap {
            outcomes.push(WriteOutcome::OverCap);
            continue;
        }
        if !room(next_end, loc.record_len()) {
            outcomes.push(WriteOutcome::DriveFull);
            continue;
        }
        let head_len = RECORD_HEAD + entry.path.len();
        let merge = bytes.len() <= WRITE_MERGE_MAX;
        let buffered = if merge { head_len + bytes.len() } else { head_len };
        if write_buf.len() + buffered > WRITE_GROUP_BYTES {
            flush(write_buf, loc.offset)?;
        }
        write_buf.reserve(buffered);
        write_buf.extend_from_slice(&RECORD_MAGIC.to_le_bytes());
        write_buf.extend_from_slice(&loc.path_len.to_le_bytes());
        write_buf.extend_from_slice(&entry.key.0);
        write_buf.extend_from_slice(entry.path.as_bytes());
        if merge {
            write_buf.extend_from_slice(bytes);
        } else {
            // Through the header, then the large payload from its own bytes.
            let payload_at = loc.offset + head_len as u64;
            flush(write_buf, payload_at)?;
            write_at(&files.data, bytes, payload_at)?;
        }
        index_buf.extend_from_slice(&index_record(&entry.key, &loc));
        next_end += loc.record_len();
        if plain_zlib {
            zlib_bytes += loc.record_len();
            live_zlib += loc.record_len();
        } else {
            live_bcpack += loc.record_len();
        }
        committed.push((entry.key, loc));
        outcomes.push(WriteOutcome::Stored);
    }
    flush(write_buf, next_end)?;
    if write_buf.capacity() > SCRATCH_RETAIN_CAP {
        *write_buf = Vec::new();
    }
    if committed.is_empty() {
        return Ok(());
    }
    write_at(&files.index, index_buf, files.index_end)?;
    if index_buf.capacity() > SCRATCH_RETAIN_CAP {
        *index_buf = Vec::new();
    }
    files.data_end = next_end;
    files.index_end += (committed.len() * INDEX_RECORD) as u64;
    ZLIB_BYTES.store(zlib_bytes, Relaxed);
    let stored = committed.len() as u64;
    let stored_bytes: u64 = committed.iter().map(|(_, loc)| u64::from(loc.len)).sum();
    // The library learns them before a hit can (their use records exist first).
    if let Some(lib) = lib {
        lib.stored(&committed);
    }
    let entries = {
        let mut index = store.index.write().unwrap_or_else(|e| e.into_inner());
        for (key, loc) in committed {
            index.insert(key, loc);
        }
        if let Some(lib) = lib {
            // Under the lock: a compaction's snapshot sees the map and these together.
            lib.publish(files);
        }
        index.len()
    };
    STORED.fetch_add(stored, Relaxed);
    STORED_BYTES.fetch_add(stored_bytes, Relaxed);
    ENTRIES.store(entries as u64, Relaxed);
    DATA_END.store(files.data_end, Relaxed);
    Ok(())
}

/// Moves up to [`WRITE_BATCH_MAX`] entries (and about [`WRITE_BATCH_BYTES`])
/// from the front of `queue` into `batch`; at least one if there is one.
fn take_batch(queue: &mut VecDeque<Entry>, batch: &mut Vec<Entry>) {
    let mut bytes = 0usize;
    while batch.len() < WRITE_BATCH_MAX {
        let Some(front) = queue.front() else { break };
        let len = front.bytes.0.len();
        if !batch.is_empty() && bytes + len > WRITE_BATCH_BYTES {
            break;
        }
        bytes += len;
        batch.extend(queue.pop_front());
    }
}

/// Decoded bytes the writer lets wait for a quiet moment.
const YIELD_BYTES: u64 = 32 << 20;
/// The longest it lets them wait, and how often it looks.
const YIELD_MOST: Duration = Duration::from_secs(1);
const YIELD_LOOK: Duration = Duration::from_millis(5);

/// Whether the writer waits on, `held` after it had something to write
/// (`CMAC_DSTORAGE_STORE_YIELD`, on unless `0`; ours, 2026-12-22): while the
/// title's reads are under way (`busy`), so that new streets stream in with
/// the disk, the memory and the processor to themselves and what they
/// decoded is written after them. Bounded both ways, so that nothing is
/// refused that was stored before: a load, which decodes far more than
/// [`YIELD_BYTES`], is written at full speed. Entries that still wait when
/// the game is ended are not in the store, as before: they are decoded
/// again the next time, and stored then.
fn yields(busy: bool, waiting: u64, held: Duration) -> bool {
    busy && waiting < YIELD_BYTES && held < YIELD_MOST
}

/// The writer: appends the queued entries not already stored in batches,
/// data records first, then their index records, then makes them visible.
/// Stops cleanly after any write error so late-enqueued entries do not
/// overwrite or spam logs.
fn write(store: &Store, mut files: Files) {
    let mut write_buf = Vec::new();
    let mut index_buf = Vec::new();
    let mut outcomes = Vec::with_capacity(WRITE_BATCH_MAX);
    let mut batch: Vec<Entry> = Vec::with_capacity(WRITE_BATCH_MAX);
    let mut room = Room::new();
    let dir = store.data.parent().map(Path::to_path_buf).unwrap_or_default();
    // The library's upkeep between batches (its learning flushed, the status file, a
    // compaction looked at); with the library off the writer waits exactly as before.
    let lib = store.library();
    let mut ticker = library::Ticker::new();
    loop {
        let mut ticked = false;
        {
            let mut queue = store.queue.lock().unwrap_or_else(|e| e.into_inner());
            let mut held = !super::policy().store_yield;
            loop {
                if !WRITING.load(Acquire) {
                    queue.clear();
                    drop(queue);
                    if let Some(lib) = lib {
                        library::tick(store, lib, &files, &dir, &mut ticker, true);
                    }
                    return;
                }
                if queue.is_empty() {
                    match lib {
                        None => queue = store.wake.wait(queue).unwrap_or_else(|e| e.into_inner()),
                        Some(_) => {
                            let (q, waited) = store.wake.wait_timeout(queue, library::TICK).unwrap_or_else(|e| e.into_inner());
                            queue = q;
                            if waited.timed_out() && queue.is_empty() {
                                ticked = true;
                                break;
                            }
                        }
                    }
                    continue;
                }
                if !held {
                    held = true;
                    drop(queue);
                    let began = Instant::now();
                    while yields(super::reads_under_way(), PENDING.load(Relaxed), began.elapsed()) {
                        std::thread::sleep(YIELD_LOOK);
                    }
                    queue = store.queue.lock().unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                take_batch(&mut queue, &mut batch);
                break;
            }
        }
        if let Some(lib) = lib {
            library::tick(store, lib, &files, &dir, &mut ticker, false);
        }
        if ticked {
            continue;
        }
        outcomes.clear();
        // With the library on: past a cap (or short of the drive's reserve), the coldest
        // entries make room first.
        if let Some(lib) = lib
            && let Err(error) = library::make_room(store, lib, &mut files, &batch, &mut room, &dir)
        {
            tracing::warn!(%error, "dstorage store: making room failed; nothing more is stored in this run");
            batch.clear();
            stop_writing_with(store, &WRITING);
            return;
        }
        let result = append_batch_with(
            store,
            &mut files,
            &batch,
            |end, len| room.allows(end, len, || crate::modules::storage::disk_free(&dir)),
            &mut write_buf,
            &mut index_buf,
            &mut outcomes,
            write_all_at,
        );
        batch.clear();
        if let Err(error) = result {
            tracing::warn!(%error, "dstorage store: a write failed; nothing more is stored in this run");
            stop_writing_with(store, &WRITING);
            return;
        }
        for outcome in outcomes.drain(..) {
            match outcome {
                WriteOutcome::Stored => {}
                WriteOutcome::Duplicate => {
                    DUPLICATES.fetch_add(1, Relaxed);
                }
                WriteOutcome::DriveFull => {
                    if !FULL.swap(true, Relaxed) {
                        DRIVE_FULL.store(true, Relaxed);
                        tracing::warn!(
                            dir = %dir.display(),
                            gb = files.data_end >> 30,
                            keep_free_gb = KEEP_FREE >> 30,
                            "dstorage store: its drive is nearly full; nothing more is stored"
                        );
                    }
                    OVER_CAP.fetch_add(1, Relaxed);
                }
                WriteOutcome::OverCap => {
                    if !FULL.swap(true, Relaxed) {
                        if lib.is_some() {
                            tracing::info!(
                                cap_gb = store.cap >> 30,
                                "dstorage store: the library is full of this run's data; raise its size \
                                 (CMAC_DSTORAGE_CACHE_GB); nothing more is stored in this run"
                            );
                        } else {
                            tracing::debug!(
                                cap_gb = store.cap >> 30,
                                "dstorage store: full (CMAC_DSTORAGE_CACHE_GB); nothing more is stored"
                            );
                        }
                    }
                    OVER_CAP.fetch_add(1, Relaxed);
                }
                WriteOutcome::OverZlibCap => {
                    if !FULL_ZLIB.swap(true, Relaxed) {
                        tracing::debug!(
                            cap_mb = store.zlib_cap >> 20,
                            "dstorage store: plain zlib entries at their cap (CMAC_DSTORAGE_ZLIB_CAP_MB); BCPack goes on"
                        );
                    }
                    OVER_CAP.fetch_add(1, Relaxed);
                }
                WriteOutcome::Oversized => {
                    DROPPED.fetch_add(1, Relaxed);
                }
            }
        }
    }
}

/// A file the title opened, as the store tells it apart: its path as the
/// title gave it (lower case), its size and its modification time. A file
/// an add-on data pack serves in the game's place (2026-12-19) has the
/// pack's file's own path added (`<title path>|addon=<host path>`), so its
/// decoded results never meet the game's file's, whatever their sizes and
/// times; the game's own files keep their names and their stored results.
pub(crate) struct FileId {
    path: Box<str>,
    path_hash: u64,
    size: u64,
    time: u64,
}

impl FileId {
    /// `addon`: the host file a pack serves for `path`, if one does.
    pub(crate) fn of(path: &str, addon: Option<&str>, file: &std::fs::File) -> Option<FileId> {
        let meta = file.metadata().ok()?;
        let path: Box<str> = name_of(path, addon).into();
        Some(FileId {
            path_hash: fnv(path.as_bytes()),
            path,
            size: meta.file_size(),
            time: meta.last_write_time(),
        })
    }
}

/// The store's name for the title's `path`: lower case, with the pack's
/// file where an add-on data pack serves it.
fn name_of(path: &str, addon: Option<&str>) -> String {
    match addon {
        Some(host) => format!("{}|addon={}", path.to_lowercase(), host.to_lowercase()),
        None => path.to_lowercase(),
    }
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// What decides a request's decoded bytes (or, for a record another part of the library
/// keys itself, [`Key::raw`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Key([u8; KEY]);

/// A key's short form, the 64 bits the index hashes it to: stable across runs and builds
/// (fixed constants, [`KeyHasher`]), so the area map (A3) can keep it in its file. The
/// library maps it back to the whole key ([`key_of_short`]).
pub(crate) fn short_key(key: &Key) -> u64 {
    let mut hasher = KeyHasher::default();
    key.hash(&mut hasher);
    hasher.finish()
}

impl Hash for Key {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        for chunk in self.0.chunks_exact(8) {
            state.write_u64(u64::from_le_bytes(chunk.try_into().unwrap_or_default()));
        }
    }
}

impl Key {
    /// A key another part of the library made for a record of its own (the PC-layout
    /// copy, A2: its own hash and mark in bytes 44-48, never a request's options).
    #[allow(dead_code)] // A2's (wave 4)
    pub(crate) const fn raw(bytes: [u8; KEY]) -> Key {
        Key(bytes)
    }

    #[allow(dead_code)] // A2's (wave 4)
    pub(crate) const fn bytes(&self) -> &[u8; KEY] {
        &self.0
    }

    /// A plain zlib entry's key: its last word holds only ZLIB (vodka 0.8.1).
    fn plain_zlib(&self) -> bool {
        u32::from_le_bytes(self.0[44..48].try_into().unwrap_or_default()) == ZLIB as u32
    }

    pub(super) fn of(file: &FileId, request: &Request) -> Key {
        let mut key = [0u8; KEY];
        let decoding = request.options & (ZLIB | BCPACK);
        // The size between the stages only with both (a plain zlib request's
        // is not part of its bytes); BCPack keys are as before.
        let intermediate = if decoding & ZLIB != 0 && decoding & BCPACK != 0 { request.intermediate_size } else { 0 };
        let words = [file.path_hash, file.size, file.time, request.offset];
        for (i, w) in words.iter().enumerate() {
            key[i * 8..i * 8 + 8].copy_from_slice(&w.to_le_bytes());
        }
        let small = [request.source_size, intermediate, request.destination_size, decoding as u32];
        for (i, w) in small.iter().enumerate() {
            key[32 + i * 4..36 + i * 4].copy_from_slice(&w.to_le_bytes());
        }
        Key(key)
    }
}

/// A request the store could serve or keep.
pub(crate) struct Wanted<'a> {
    key: Key,
    file: &'a FileId,
}

/// The store's interest in a request: a BCPack request (with or without
/// zlib), or a plain zlib one of at least [`ZLIB_STORE_MIN_BYTES`], from a
/// file the store can tell apart, while the store is open. (Plain zlib was
/// left out before; vodka 0.8.1 keeps it under its own cap, 2475487.)
pub(crate) fn wanted<'a>(request: &Request, file: Option<&'a FileId>) -> Option<Wanted<'a>> {
    let bcpack = request.options & BCPACK != 0;
    let plain_zlib = !bcpack
        && request.options & ZLIB != 0
        && request.destination_size >= ZLIB_STORE_MIN_BYTES
        && zlib_store().serves(ZLIB_BYTES.load(Relaxed));
    if !bcpack && !plain_zlib {
        return None;
    }
    match STATE.load(Acquire) {
        LOADING | READY => {}
        _ => return None,
    }
    if request.options & MEMORY_SOURCE != 0 {
        MEMORY.fetch_add(1, Relaxed);
        return None;
    }
    let Some(file) = file else {
        UNKNOWN_FILE.fetch_add(1, Relaxed);
        return None;
    };
    Some(Wanted {
        key: Key::of(file, request),
        file,
    })
}

/// Per-thread reader handle for cache hits. (The buffer a hit is read into is
/// the worker's one for archive reads too, [`Scratch`]; 2026-12-22.)
struct Reader {
    open: Option<(PathBuf, std::fs::File)>,
}

impl Reader {
    const fn new() -> Self {
        Self { open: None }
    }

    fn file_for(&mut self, path: &Path) -> Option<&std::fs::File> {
        let matches = self.open.as_ref().is_some_and(|(p, _)| p == path);
        if !matches {
            self.open = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(path)
                .ok()
                .map(|file| (path.to_path_buf(), file));
        }
        self.open.as_ref().map(|(_, file)| file)
    }
}

thread_local! {
    static READER: RefCell<Reader> = const { RefCell::new(Reader::new()) };
}

/// A stored result read back: the thread-local scratch buffer returned on
/// drop, and the slice of decoded bytes inside it.
pub(crate) struct Stored {
    record: Scratch,
    start: usize,
}

impl Stored {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.record[self.start..]
    }
}

/// Why a stored result was not served: this thread has no handle on the
/// data file or no memory to read into, or the record did not check (dropped
/// from the index); for [`read_owned`] also: the store is not ready, or does
/// not hold the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unread {
    NoReader,
    Bad,
    NotReady,
    Missing,
}

/// Whether `record` (read at `loc`) is the entry of `key` it should be: its magic, path
/// length, key, path (when `path` is given) and the decoded bytes' CRC. Every way the store
/// serves a record checks it here (a hit, [`read_owned`], a compaction's copy).
fn record_checks(record: &[u8], loc: &Loc, key: &Key, path: Option<&[u8]>) -> bool {
    let start = RECORD_HEAD + loc.path_len as usize;
    record.len() >= start
        && record[..4] == RECORD_MAGIC.to_le_bytes()
        && record[4..8] == loc.path_len.to_le_bytes()
        && record[8..RECORD_HEAD] == key.0
        && path.is_none_or(|path| record[RECORD_HEAD..start] == *path)
        && zlib_rs::crc32::crc32(0, &record[start..]) == loc.crc
}

/// A record read by key into memory of its own, checked ([`read_owned`]).
pub(crate) struct Owned {
    record: Vec<u8>,
    start: usize,
}

impl Owned {
    #[allow(dead_code)] // A2's (wave 4; A4 takes the parts, `into_parts`)
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.record[self.start..]
    }

    /// The whole record, for a caller that keeps it as it is.
    pub(crate) fn into_parts(self) -> (Vec<u8>, usize) {
        (self.record, self.start)
    }
}

/// The library's one read-by-key helper (A2 and A4 call this and nothing else): the record
/// of `key`, read into memory of its own and checked as a hit is ([`record_checks`]; `path`
/// `None` for a record keyed by its own hash). A record that does not check is dropped from
/// the index, as a hit's is. It does not count as a use ([`note_used`] does).
pub(crate) fn read_owned(key: &Key, path: Option<&[u8]>) -> Result<Owned, Unread> {
    if STATE.load(Acquire) != READY {
        return Err(Unread::NotReady);
    }
    let store = STORE.get().ok_or(Unread::NotReady)?;
    read_owned_from(store, key, path)
}

fn read_owned_from(store: &Store, key: &Key, path: Option<&[u8]>) -> Result<Owned, Unread> {
    let loc = store.index.read().unwrap_or_else(|e| e.into_inner()).get(key).copied().ok_or(Unread::Missing)?;
    let mut record = Vec::new();
    record.try_reserve_exact(loc.record_len() as usize).map_err(|_| Unread::NoReader)?;
    record.resize(loc.record_len() as usize, 0);
    let read = READER.with(|cell| {
        let mut reader = cell.borrow_mut();
        let file = reader.file_for(&store.data).ok_or(Unread::NoReader)?;
        read_all_at(file, &mut record, loc.offset).map_err(|_| Unread::Bad)
    });
    match read {
        Ok(()) if record_checks(&record, &loc, key, path) => {
            let start = RECORD_HEAD + loc.path_len as usize;
            Ok(Owned { record, start })
        }
        Err(Unread::NoReader) => Err(Unread::NoReader),
        _ => {
            drop_bad(store, key, &loc);
            Err(Unread::Bad)
        }
    }
}

/// A record that did not check leaves the index (if the index still names it there).
fn drop_bad(store: &Store, key: &Key, loc: &Loc) {
    BAD.fetch_add(1, Relaxed);
    let mut index = store.index.write().unwrap_or_else(|e| e.into_inner());
    if index.get(key) == Some(loc) {
        index.remove(key);
        drop(index);
        if let Some(lib) = store.library() {
            lib.forget(key, loc);
        }
    } else if let Some(lib) = store.library() {
        // Read under a place the library had just dropped (its space given back): a miss,
        // not damage.
        lib.bad_after_evict.fetch_add(1, Relaxed);
    }
}

/// Whether the store holds `key` (ready and in the index).
#[allow(dead_code)] // A2's (wave 4)
pub(crate) fn contains(key: &Key) -> bool {
    STATE.load(Acquire) == READY
        && STORE.get().is_some_and(|store| store.index.read().unwrap_or_else(|e| e.into_inner()).contains_key(key))
}

/// The whole key of a short key ([`short_key`]), while the library is on.
pub(crate) fn key_of_short(short: u64) -> Option<Key> {
    STORE.get()?.index.read().unwrap_or_else(|e| e.into_inner()).key_of(short)
}

/// Counts a use of `key` for the library (a record served from elsewhere, A4's warm set).
pub(crate) fn note_used(key: &Key) {
    let Some(store) = STORE.get() else { return };
    let Some(lib) = store.library() else { return };
    if let Some(loc) = store.index.read().unwrap_or_else(|e| e.into_inner()).get(key) {
        lib.touch(loc.slot);
    }
}

/// Hands `bytes` to the writer under a key of the caller's own ([`Key::raw`]) and `path`
/// (empty for a record keyed by its own hash), as [`Wanted::keep`] and [`Wanted::put`] do
/// for a request: `false` when the store takes nothing now (full, not writing, its queue
/// full, or the key already held).
#[allow(dead_code)] // A2's (wave 4)
pub(crate) fn put_raw(key: Key, path: &str, bytes: &[u8]) -> bool {
    let Some(store) = STORE.get() else { return false };
    if !WRITING.load(Acquire) || STATE.load(Acquire) == FAILED || FULL.load(Relaxed) {
        return false;
    }
    if store.index.read().unwrap_or_else(|e| e.into_inner()).contains_key(&key) {
        return false;
    }
    let n = bytes.len() as u64;
    if PENDING.fetch_add(n, Relaxed) + n > QUEUE_BYTES {
        PENDING.fetch_sub(n, Relaxed);
        DROPPED.fetch_add(1, Relaxed);
        return false;
    }
    enqueue_entry(store, &WRITING, Entry { key, path: path.into(), bytes: Kept(bytes.to_vec()) })
}

/// Decoded bytes held for the writer; their room in its queue is given
/// back when they are dropped.
pub(crate) struct Kept(Vec<u8>);

impl Drop for Kept {
    fn drop(&mut self) {
        PENDING.fetch_sub(self.0.len() as u64, Relaxed);
    }
}

impl Wanted<'_> {
    /// The stored result, checked, if there is one.
    pub(crate) fn get(&self) -> Option<Stored> {
        if STATE.load(Acquire) != READY {
            UNREADY.fetch_add(1, Relaxed);
            return None;
        }
        let store = STORE.get()?;
        self.get_from(store)
    }

    fn get_from(&self, store: &Store) -> Option<Stored> {
        let found = {
            let index = store.index.read().unwrap_or_else(|e| e.into_inner());
            let found = index.get(&self.key).copied();
            // The use counted under the index's lock, so an eviction (which checks under its
            // write lock) never drops an entry found in this run (review of waves 0-2).
            if let (Some(loc), Some(lib)) = (found, store.library()) {
                lib.touch(loc.slot);
            }
            found
        };
        let Some(loc) = found else {
            MISSES.fetch_add(1, Relaxed);
            return None;
        };
        match self.read(store, loc) {
            Ok(stored) => {
                HITS.fetch_add(1, Relaxed);
                HIT_BYTES.fetch_add(u64::from(loc.len), Relaxed);
                Some(stored)
            }
            Err(Unread::Bad) => {
                drop_bad(store, &self.key, &loc);
                None
            }
            Err(Unread::NoReader | Unread::NotReady | Unread::Missing) => {
                UNREADY.fetch_add(1, Relaxed);
                None
            }
        }
    }

    /// Reads and checks the record at `loc`, through this thread's own
    /// handle on the data file and reusable scratch buffer.
    fn read(&self, store: &Store, loc: Loc) -> Result<Stored, Unread> {
        let need = loc.record_len() as usize;
        let record = READER.with(|cell| {
            let mut reader = cell.borrow_mut();
            let file = reader.file_for(&store.data).ok_or(Unread::NoReader)?;
            let mut record = Scratch::stored(need).map_err(|_| Unread::NoReader)?;
            read_all_at(file, &mut record, loc.offset).map_err(|_| Unread::Bad)?;
            Ok(record)
        })?;
        if record_checks(&record[..], &loc, &self.key, Some(self.file.path.as_bytes())) {
            Ok(Stored { record, start: RECORD_HEAD + loc.path_len as usize })
        } else {
            Err(Unread::Bad)
        }
    }

    /// This request's key: for the library's other parts (A3 records its short form at
    /// enqueue, [`short_key`]).
    pub(crate) fn key(&self) -> &Key {
        &self.key
    }

    /// Whether a record read by key ([`Owned::into_parts`]: `record`, its bytes from `start`)
    /// names this request's file, as a hit's check does (A4's warm set, at serve time).
    pub(crate) fn names(&self, record: &[u8], start: usize) -> bool {
        record.get(RECORD_HEAD..start) == Some(self.file.path.as_bytes())
    }

    /// A copy of `bytes` for the writer, if its queue has room for them.
    pub(crate) fn keep(&self, bytes: &[u8]) -> Option<Kept> {
        if !zlib_store().writes(self.key.plain_zlib()) || !WRITING.load(Acquire) || STATE.load(Acquire) == FAILED {
            return None;
        }
        if if self.key.plain_zlib() { FULL_ZLIB.load(Relaxed) } else { FULL.load(Relaxed) } {
            OVER_CAP.fetch_add(1, Relaxed);
            return None;
        }
        let n = bytes.len() as u64;
        if PENDING.fetch_add(n, Relaxed) + n > QUEUE_BYTES {
            PENDING.fetch_sub(n, Relaxed);
            DROPPED.fetch_add(1, Relaxed);
            return None;
        }
        Some(Kept(bytes.to_vec()))
    }

    /// Hands a request's decoded bytes (its decode and destination done) to
    /// the writer.
    pub(crate) fn put(self, bytes: Kept) {
        let Some(store) = STORE.get() else { return };
        let entry = Entry {
            key: self.key,
            path: self.file.path.clone(),
            bytes,
        };
        let _ = enqueue_entry(store, &WRITING, entry);
    }

    /// The check's result: the stored bytes against a decode of the same
    /// request (`None`: the decode failed). The first mismatches are said.
    pub(crate) fn checked(&self, request: &Request, stored: &[u8], decoded: Option<&[u8]>) {
        CHECKED.fetch_add(1, Relaxed);
        if decoded == Some(stored) {
            return;
        }
        let n = DIFFERENT.fetch_add(1, Relaxed) + 1;
        if n <= 8 || n.is_power_of_two() {
            let first = decoded.map(|d| d.iter().zip(stored).position(|(a, b)| a != b));
            tracing::warn!(
                mismatches = n,
                path = &*self.file.path,
                offset = request.offset,
                source_size = request.source_size,
                destination_size = request.destination_size,
                options = format_args!("{:#x}", request.options),
                stored = stored.len(),
                decoded = ?decoded.map(<[u8]>::len),
                first_difference = ?first,
                "dstorage store: a stored result differs from its decode"
            );
        }
    }
}

/// The store now, for the black box (event 898) and the minute's work line: the monotonic
/// counts and the gauges (relaxed loads).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StoreSnap {
    pub(crate) hits: u64,
    pub(crate) hit_bytes: u64,
    pub(crate) misses: u64,
    pub(crate) bad: u64,
    pub(crate) unready: u64,
    pub(crate) unknown_file: u64,
    pub(crate) stored: u64,
    pub(crate) stored_bytes: u64,
    pub(crate) dropped: u64,
    pub(crate) over_cap: u64,
    pub(crate) entries: u64,
    pub(crate) data_end: u64,
    /// 0 off, 1 being read, 2 ready, 3 failed.
    pub(crate) state: u8,
    pub(crate) full: bool,
    /// `full` came from the drive's reserve, not the cap.
    pub(crate) drive_full: bool,
    pub(crate) writing: bool,
    /// The learning library (A1): on in this run, the live bytes, its run counter, the last
    /// two runs' hit ‰ ([`library::Library`]); the store emptied at this start for another
    /// identity.
    pub(crate) library: bool,
    pub(crate) live_bytes: u64,
    pub(crate) run: u64,
    pub(crate) hit_last: u64,
    pub(crate) hit_before: u64,
    pub(crate) identity_changed: bool,
}

pub(crate) fn snap() -> StoreSnap {
    let lib = STORE.get().and_then(Store::library);
    StoreSnap {
        hits: HITS.load(Relaxed),
        hit_bytes: HIT_BYTES.load(Relaxed),
        misses: MISSES.load(Relaxed),
        bad: BAD.load(Relaxed),
        unready: UNREADY.load(Relaxed),
        unknown_file: UNKNOWN_FILE.load(Relaxed),
        stored: STORED.load(Relaxed),
        stored_bytes: STORED_BYTES.load(Relaxed),
        dropped: DROPPED.load(Relaxed),
        over_cap: OVER_CAP.load(Relaxed),
        entries: ENTRIES.load(Relaxed),
        data_end: DATA_END.load(Relaxed),
        state: STATE.load(Acquire),
        full: FULL.load(Relaxed),
        drive_full: DRIVE_FULL.load(Relaxed),
        writing: WRITING.load(Acquire),
        library: lib.is_some(),
        live_bytes: lib.map_or(0, library::Library::live_bytes),
        run: lib.map_or(0, |lib| u64::from(lib.run_number())),
        hit_last: lib.map_or(0, |lib| u64::from(lib.hit_history().0)),
        hit_before: lib.map_or(0, |lib| u64::from(lib.hit_history().1)),
        identity_changed: IDENTITY_CHANGED.load(Relaxed),
    }
}

/// This run's store hits in ‰ of its lookups (0 before any).
fn hit_permille() -> u16 {
    let (hits, misses) = (HITS.load(Relaxed), MISSES.load(Relaxed));
    (hits * 1000).checked_div(hits + misses).map_or(0, |p| p.min(1000) as u16)
}

/// The library's last words at the end of a run (before the black box stops): its learning
/// flushed (skipped if the writer holds the file; it flushed at most ten seconds ago) and the
/// status file written. Nothing with the library off.
pub(crate) fn at_exit() {
    if let Some(store) = STORE.get()
        && let Some(lib) = store.library()
    {
        library::at_exit(store, lib);
    }
}

/// The store's line of the diagnostics report: the counts since its last line (its own copy).
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    static COUNTED: [&AtomicU64; 14] = [
        &HITS, &HIT_BYTES, &MISSES, &BAD, &MEMORY, &UNREADY, &UNKNOWN_FILE, &STORED, &STORED_BYTES, &DUPLICATES,
        &DROPPED, &OVER_CAP, &CHECKED, &DIFFERENT,
    ];
    static LAST: std::sync::Mutex<[u64; 14]> = std::sync::Mutex::new([0; 14]);
    let counts = COUNTED.map(|a| a.load(Relaxed));
    let last = std::mem::replace(&mut *LAST.lock().unwrap_or_else(|e| e.into_inner()), counts);
    let take = |a: &AtomicU64| {
        let i = COUNTED.iter().position(|b| std::ptr::eq(*b, a)).unwrap_or(0);
        counts[i].saturating_sub(last[i])
    };
    let state = match STATE.load(Acquire) {
        OFF => "off",
        LOADING => "being read",
        READY if FULL.load(Relaxed) => "full",
        READY if !WRITING.load(Acquire) => "on, not writing",
        READY => "on",
        _ => "failed",
    };
    let mb = |b: u64| b as f64 / 1e6;
    tracing::debug!(
        "dstorage store ({state}): BCPack requests served {} ({:.1} MB), not found {}, bad entries {}, \
         not looked up: memory source {}, store not read yet {}, file not known {}; stored {} ({:.1} MB), \
         already stored {}, not stored: writer's queue full {}, over the cap {}; in the store {} entries, \
         {:.2} GB; checked {}, different {}",
        take(&HITS),
        mb(take(&HIT_BYTES)),
        take(&MISSES),
        take(&BAD),
        take(&MEMORY),
        take(&UNREADY),
        take(&UNKNOWN_FILE),
        take(&STORED),
        mb(take(&STORED_BYTES)),
        take(&DUPLICATES),
        take(&DROPPED),
        take(&OVER_CAP),
        ENTRIES.load(Relaxed),
        DATA_END.load(Relaxed) as f64 / 1e9,
        take(&CHECKED),
        take(&DIFFERENT),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    #[test]
    fn the_store_leaves_its_drive_keep_free() {
        // 12 GB free with 3 GB stored: 2 GB more may go, the rest stays free.
        let mut room = Room::new();
        assert!(room.allows(3 * GB, GB, || Some(12 * GB)));
        assert!(room.allows(3 * GB + (64 << 20), 128 << 20, || unreachable!("looked again too soon")));
        let mut room = Room::new();
        assert!(!room.allows(3 * GB, 2 * GB + 1, || Some(12 * GB)));
        // Already short of KEEP_FREE: nothing more.
        let mut room = Room::new();
        assert!(!room.allows(0, 1, || Some(KEEP_FREE - 1)));
    }

    #[test]
    fn free_space_is_looked_at_again_after_look_every() {
        let mut room = Room::new();
        let mut looks = 0;
        let mut free = |gb: u64| {
            looks += 1;
            Some(gb * GB)
        };
        assert!(room.allows(0, 1 << 20, || free(100)));
        // Within LOOK_EVERY of the last look: the limit then still holds.
        assert!(room.allows(LOOK_EVERY - (1 << 20), 1 << 20, || free(0)));
        // Past it: the drive has filled up from elsewhere since.
        assert!(!room.allows(LOOK_EVERY, 1 << 20, || free(KEEP_FREE / GB)));
        assert_eq!(looks, 2);
    }

    #[test]
    fn a_drive_whose_free_space_is_unknown_takes_nothing_more() {
        let mut room = Room::new();
        assert!(!room.allows(5 * GB, 1, || None));
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let n = NEXT.fetch_add(1, Relaxed);
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let dir = std::env::temp_dir().join(format!(
                "cmac-dstorage-store-{label}-{}-{stamp}-{n}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = READER.try_with(|cell| {
                if let Ok(mut reader) = cell.try_borrow_mut()
                    && reader.open.as_ref().is_some_and(|(p, _)| p.starts_with(&self.0))
                {
                    reader.open = None;
                }
            });
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fake_file(path: &str) -> FileId {
        let lower: Box<str> = path.to_lowercase().into();
        FileId {
            path_hash: fnv(lower.as_bytes()),
            path: lower,
            size: 123_456,
            time: 789_012,
        }
    }

    fn fake_key(file: &FileId, offset: u64, len: u32) -> Key {
        let req = Request {
            options: BCPACK,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            destination_size: len,
            source: std::ptr::null(),
            offset,
            source_size: len / 2,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        Key::of(file, &req)
    }

    fn make_entry(file: &FileId, offset: u64, payload: Vec<u8>) -> Entry {
        let key = fake_key(file, offset, payload.len() as u32);
        PENDING.fetch_add(payload.len() as u64, Relaxed);
        Entry {
            key,
            path: file.path.clone(),
            bytes: Kept(payload),
        }
    }

    /// A pack's file of the same size and time as the game's (a hard link,
    /// a copy with its time kept) has keys of its own; the game's file keeps
    /// the name it always had, so its stored results stay valid.
    #[test]
    fn a_file_a_pack_serves_never_shares_the_game_files_keys() {
        let path = std::env::temp_dir().join(format!("store-fileid-{}.bin", std::process::id()));
        std::fs::write(&path, b"same bytes").unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let stock = FileId::of(r"G:\Data\Packs.rpf", None, &file).unwrap();
        let pack_a = FileId::of(r"G:\Data\Packs.rpf", Some(r"C:\U\addons\a\data\packs.rpf"), &file).unwrap();
        let pack_b = FileId::of(r"G:\Data\Packs.rpf", Some(r"C:\U\addons\b\data\packs.rpf"), &file).unwrap();
        assert_eq!(&*stock.path, r"g:\data\packs.rpf", "the game's file keeps its name");
        assert_eq!((stock.size, stock.time), (pack_a.size, pack_a.time));
        for (i, a) in [&stock, &pack_a, &pack_b].into_iter().enumerate() {
            for b in [&stock, &pack_a, &pack_b].into_iter().skip(i + 1) {
                assert_ne!(a.path_hash, b.path_hash);
                assert!(fake_key(a, 4096, 1024) != fake_key(b, 4096, 1024));
            }
        }
        drop(file);
        let _ = std::fs::remove_file(path);
    }

    /// vodka 0.8.1 (2475487): a plain zlib key is told apart from a BCPack
    /// one and leaves the size between the stages out; BCPack keys keep it.
    #[test]
    fn plain_zlib_key_is_distinct_from_bcpack_and_ignores_intermediate_size() {
        let file = fake_file(r"G:\Data\Zlib.rpf");
        let request = |options: u64, intermediate_size: u32| Request {
            options,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            destination_size: 64 << 10,
            source: std::ptr::null(),
            offset: 4096,
            source_size: 32 << 10,
            intermediate_size,
            tag: 0,
            name: std::ptr::null(),
        };
        let zlib = Key::of(&file, &request(ZLIB, 1));
        assert!(zlib.plain_zlib());
        assert!(zlib == Key::of(&file, &request(ZLIB, 2)));
        let both = Key::of(&file, &request(ZLIB | BCPACK, 1));
        assert!(!both.plain_zlib() && !Key::of(&file, &request(BCPACK, 0)).plain_zlib());
        assert!(both != Key::of(&file, &request(ZLIB | BCPACK, 2)));
        assert!(zlib != both);
        assert_eq!(parse_zlib_cap_bytes(None), 8192 << 20);
        assert_eq!(parse_zlib_cap_bytes(Some(" 16 ")), 16 << 20);
    }

    /// vodka v0.9.0 (fd610c0, #4993): plain zlib results are not written to
    /// the disk by default. Those a former run stored are still served.
    #[test]
    fn plain_zlib_is_read_but_not_written_unless_asked_for() {
        for value in [None, Some(""), Some("read"), Some("2")] {
            assert_eq!(ZlibStore::by(value), ZlibStore::Read, "{value:?}");
        }
        for value in ["0", " off ", "FALSE", "no"] {
            assert_eq!(ZlibStore::by(Some(value)), ZlibStore::Off, "{value}");
        }
        for value in ["1", " ON", "true", "yes "] {
            assert_eq!(ZlibStore::by(Some(value)), ZlibStore::Write, "{value}");
        }
        assert!(ZlibStore::Read.serves(1) && !ZlibStore::Read.serves(0));
        assert!(ZlibStore::Write.serves(0) && !ZlibStore::Off.serves(1));
        // BCPack results are written whatever the plain zlib ones are.
        for mode in [ZlibStore::Off, ZlibStore::Read, ZlibStore::Write] {
            assert!(mode.writes(false));
            assert_eq!(mode.writes(true), mode == ZlibStore::Write);
        }
    }

    /// The writer waits for the title's reads, but never so long that a load
    /// fills its queue, nor for ever.
    #[test]
    fn the_writer_yields_to_reads_within_its_two_bounds() {
        assert!(yields(true, 0, Duration::ZERO));
        assert!(yields(true, YIELD_BYTES - 1, YIELD_MOST - YIELD_LOOK));
        assert!(!yields(false, 0, Duration::ZERO));
        assert!(!yields(true, YIELD_BYTES, Duration::ZERO));
        assert!(!yields(true, 0, YIELD_MOST));
        assert!(YIELD_BYTES < QUEUE_BYTES / 4);
    }

    #[test]
    fn cap_parsing_saturates_without_overflow() {
        assert_eq!(parse_cap_bytes(None), DEFAULT_CAP_GB << 30);
        assert_eq!(parse_cap_bytes(Some("0")), 0);
        assert_eq!(parse_cap_bytes(Some(" 64 ")), 64 << 30);
        assert_eq!(parse_cap_bytes(Some("not-a-number")), DEFAULT_CAP_GB << 30);
        assert_eq!(parse_cap_bytes(Some("18446744073709551615")), u64::MAX);
    }

    /// vodka 0.8.1 (d494eb0, #2826): a batch groups its data writes and its
    /// index records into one write, and reads back as single writes do.
    #[test]
    fn a_batch_groups_its_writes_and_reads_back_as_single_writes() {
        let dir = TempDir::new("batch");
        let single_dir = TempDir::new("batch-single");
        let store = Store::new(&dir.0, 64 << 20);
        let single = Store::new(&single_dir.0, 64 << 20);
        let mut files = load(&store, &dir.0).expect("load");
        let mut single_files = load(&single, &single_dir.0).expect("load single");
        let file = fake_file("G:\\data\\batch.rpf");
        let sizes = [WRITE_MERGE_MAX, WRITE_MERGE_MAX, WRITE_MERGE_MAX, WRITE_MERGE_MAX, WRITE_MERGE_MAX + 1, 17, 99];
        let batch: Vec<Entry> =
            sizes.iter().enumerate().map(|(i, &len)| make_entry(&file, i as u64 * 0x1000, vec![i as u8; len])).collect();
        let writes = RefCell::new(Vec::new());
        let mut outcomes = Vec::new();
        append_batch_with(&store, &mut files, &batch, |_, _| true, &mut Vec::new(), &mut Vec::new(), &mut outcomes, |f, b, at| {
            writes.borrow_mut().push((at, b.len()));
            write_all_at(f, b, at)
        })
        .expect("batch");
        assert!(outcomes.iter().all(|o| *o == WriteOutcome::Stored));
        // Fewer writes than two a record, and one index write at the end.
        assert!(writes.borrow().len() < sizes.len());
        assert_eq!(writes.borrow().last().map(|w| w.1), Some(sizes.len() * INDEX_RECORD));
        let mut buf = Vec::new();
        for entry in &batch {
            assert_eq!(append_entry(&single, &mut single_files, entry, &mut buf).expect("single"), WriteOutcome::Stored);
        }
        assert_eq!((files.data_end, files.index_end), (single_files.data_end, single_files.index_end));
        let mut again = Vec::new();
        append_batch_with(&store, &mut files, &batch[..2], |_, _| true, &mut Vec::new(), &mut Vec::new(), &mut again, write_all_at)
            .expect("again");
        assert_eq!(again, [WriteOutcome::Duplicate; 2]);
        drop(files);
        drop(single_files);
        for name in ["data.bin", "index.bin"] {
            assert!(std::fs::read(dir.0.join(name)).unwrap() == std::fs::read(single_dir.0.join(name)).unwrap(), "{name}");
        }
        READER.with(|c| c.borrow_mut().open = None);
        let reloaded = Store::new(&dir.0, 64 << 20);
        let _files = load(&reloaded, &dir.0).expect("reload");
        for entry in &batch {
            let hit = Wanted { key: entry.key, file: &file };
            assert_eq!(hit.get_from(&reloaded).expect("hit").bytes(), entry.bytes.0.as_slice());
        }
        let mut queue: VecDeque<Entry> = (0..33).map(|i| make_entry(&file, 0x10_0000 + i, vec![1])).collect();
        let mut taken = Vec::new();
        take_batch(&mut queue, &mut taken);
        assert_eq!((taken.len(), queue.len()), (32, 1));
    }

    #[test]
    fn roundtrip_write_reload_and_read_small_and_large_entries() {
        let dir = TempDir::new("roundtrip");
        let store = Store::new(&dir.0, 64 << 20);
        let mut files = load(&store, &dir.0).expect("load new store");
        let file = fake_file("G:\\data\\textures.pak");

        let small: Vec<u8> = (0..4096u32).map(|i| (i.wrapping_mul(31) & 0xff) as u8).collect();
        let large: Vec<u8> = (0..(WRITE_MERGE_MAX + 8192))
            .map(|i| ((i * 17 + 3) & 0xff) as u8)
            .collect();

        let e_small = make_entry(&file, 0x1000, small.clone());
        let e_large = make_entry(&file, 0x2000, large.clone());
        let mut write_buf = Vec::new();
        assert!(matches!(
            append_entry(&store, &mut files, &e_small, &mut write_buf).expect("write small"),
            WriteOutcome::Stored
        ));
        assert!(matches!(
            append_entry(&store, &mut files, &e_small, &mut write_buf).expect("dup small"),
            WriteOutcome::Duplicate
        ));
        assert!(matches!(
            append_entry(&store, &mut files, &e_large, &mut write_buf).expect("write large"),
            WriteOutcome::Stored
        ));

        let w_small = Wanted { key: e_small.key, file: &file };
        let w_large = Wanted { key: e_large.key, file: &file };
        assert_eq!(w_small.get_from(&store).expect("hit small").bytes(), small.as_slice());
        assert_eq!(w_large.get_from(&store).expect("hit large").bytes(), large.as_slice());

        // Append torn trailing bytes to both files and verify reload truncates cleanly.
        write_all_at(&files.index, &[0xAB; 13], files.index_end).expect("torn index");
        write_all_at(&files.data, &[0xCD; 77], files.data_end).expect("unindexed data");
        let expected_index_end = files.index_end;
        let expected_data_end = files.data_end;
        drop(files);
        READER.with(|c| c.borrow_mut().open = None);

        let reloaded = Store::new(&dir.0, 64 << 20);
        let reloaded_files = load(&reloaded, &dir.0).expect("reload store");
        assert_eq!(reloaded_files.index_end, expected_index_end);
        assert_eq!(reloaded_files.data_end, expected_data_end);
        assert_eq!(w_small.get_from(&reloaded).expect("reloaded small").bytes(), small.as_slice());
        assert_eq!(w_large.get_from(&reloaded).expect("reloaded large").bytes(), large.as_slice());
    }

    #[test]
    fn reader_scratch_buffer_reused_and_outlier_not_retained() {
        let dir = TempDir::new("scratch");
        let store = Store::new(&dir.0, 64 << 20);
        let mut files = load(&store, &dir.0).expect("load store");
        let file = fake_file("G:\\data\\mips.pak");

        let normal = vec![0x5Au8; 256 << 10];
        let outlier = vec![0xA5u8; SCRATCH_RETAIN_CAP + 4096];
        let e_normal = make_entry(&file, 0x100, normal.clone());
        let e_outlier = make_entry(&file, 0x200, outlier.clone());
        let mut write_buf = Vec::new();
        append_entry(&store, &mut files, &e_normal, &mut write_buf).expect("write normal");
        append_entry(&store, &mut files, &e_outlier, &mut write_buf).expect("write outlier");


        let w_normal = Wanted { key: e_normal.key, file: &file };
        let first_ptr = {
            let s = w_normal.get_from(&store).expect("first read");
            assert_eq!(s.bytes(), normal.as_slice());
            s.record.as_ptr() as usize
        };
        let second_ptr = {
            let s = w_normal.get_from(&store).expect("second read");
            assert_eq!(s.bytes(), normal.as_slice());
            s.record.as_ptr() as usize
        };
        assert_eq!(first_ptr, second_ptr, "steady-state cache hits must reuse the scratch buffer");

        let w_outlier = Wanted { key: e_outlier.key, file: &file };
        {
            let s = w_outlier.get_from(&store).expect("outlier read");
            assert_eq!(s.bytes(), outlier.as_slice());
            assert!(s.record.len() > SCRATCH_RETAIN_CAP);
        }
        // An oversized record does not displace the normal buffer, which the
        // next archive read of this worker takes as well.
        assert_eq!(Scratch::stored(4096).unwrap().as_ptr() as usize, first_ptr);
    }

    #[test]
    fn reader_recovers_after_transient_open_failure() {
        let dir = TempDir::new("recover");
        let store = Store::new(&dir.0, 16 << 20);
        let file = fake_file("G:\\data\\transient.pak");
        let payload = vec![0x33u8; 4096];
        let entry = make_entry(&file, 0x400, payload.clone());
        let wanted = Wanted { key: entry.key, file: &file };

        // Before `data.bin` exists, `read` returns `NoReader` without permanently
        // poisoning the thread-local reader handle.
        let dummy_loc = Loc {
            offset: HEADER,
            path_len: file.path.len() as u32,
            len: payload.len() as u32,
            crc: zlib_rs::crc32::crc32(0, &payload),
            slot: 0,
        };
        assert!(matches!(wanted.read(&store, dummy_loc), Err(Unread::NoReader)));

        // Once the store is created, the same thread immediately succeeds.
        let mut files = load(&store, &dir.0).expect("load store");
        let mut write_buf = Vec::new();
        append_entry(&store, &mut files, &entry, &mut write_buf).expect("write entry");
        let stored = wanted.get_from(&store).expect("reader must recover and hit");
        assert_eq!(stored.bytes(), payload.as_slice());
    }

    #[test]
    fn corrupt_record_evicted_without_affecting_other_keys() {
        let dir = TempDir::new("corrupt");
        let store = Store::new(&dir.0, 16 << 20);
        let mut files = load(&store, &dir.0).expect("load store");
        let file = fake_file("G:\\data\\crc.pak");

        let a = vec![0x11u8; 1024];
        let b = vec![0x22u8; 1024];
        let e_a = make_entry(&file, 0x10, a);
        let e_b = make_entry(&file, 0x20, b.clone());
        let mut write_buf = Vec::new();
        append_entry(&store, &mut files, &e_a, &mut write_buf).expect("write a");
        append_entry(&store, &mut files, &e_b, &mut write_buf).expect("write b");

        // Flip one byte inside `a`'s payload.
        let loc_a = store.index.read().unwrap()[&e_a.key];
        let payload_at = loc_a.offset + (RECORD_HEAD + loc_a.path_len as usize) as u64;
        write_all_at(&files.data, &[0xFF], payload_at).expect("corrupt a");

        let w_a = Wanted { key: e_a.key, file: &file };
        let w_b = Wanted { key: e_b.key, file: &file };
        assert!(w_a.get_from(&store).is_none());
        assert!(!store.index.read().unwrap().contains_key(&e_a.key));
        assert_eq!(w_b.get_from(&store).expect("b intact").bytes(), b.as_slice());
    }

    #[test]
    fn record_len_sums_in_u64_so_corrupt_lengths_cannot_wrap_the_bounds_check() {
        // A corrupt index record with valid own-CRC but u32::MAX lengths.
        let loc = Loc {
            offset: HEADER,
            path_len: u32::MAX,
            len: u32::MAX,
            crc: 0,
            slot: 0,
        };
        // The pre-fix sum in usize wrapped on 32-bit (56 + u32::MAX + u32::MAX
        // is 54 mod 2^32), making `offset + record_len()` fit inside a small
        // data file.
        assert_eq!(loc.record_len(), RECORD_HEAD as u64 + 2 * u64::from(u32::MAX));
        assert!(loc.offset.saturating_add(loc.record_len()) > 1024);

        // End to end: load() must reject the record regardless of pointer width.
        let dir = TempDir::new("record-len-u64");
        let store = Store::new(&dir.0, 16 << 20);
        let mut files = load(&store, &dir.0).expect("load store");
        // (2026-12-11, round 3 upstream sync: upstream #3517, turnip, ed1373a7;
        // any file name does, so none of the title's archive kind is named.)
        let file = fake_file("G:\\data\\wrap.bin");
        let payload = vec![0x7Eu8; 256];
        let entry = make_entry(&file, 0x100, payload.clone());
        let mut write_buf = Vec::new();
        append_entry(&store, &mut files, &entry, &mut write_buf).expect("write entry");
        drop(files);
        READER.with(|c| c.borrow_mut().open = None);

        // Rewrite the single index record with the corrupt lengths, keeping a
        // valid own-CRC over record[..INDEX_RECORD - 4].
        let mut record = vec![0u8; INDEX_RECORD];
        read_all_at(&OpenOptions::new().read(true).open(dir.0.join("index.bin")).expect("open index"), &mut record, HEADER).expect("read record");
        record[KEY + 8..KEY + 12].copy_from_slice(&u32::MAX.to_le_bytes());
        record[KEY + 12..KEY + 16].copy_from_slice(&u32::MAX.to_le_bytes());
        let own = zlib_rs::crc32::crc32(0, &record[..INDEX_RECORD - 4]);
        record[INDEX_RECORD - 4..].copy_from_slice(&own.to_le_bytes());
        write_all_at(&OpenOptions::new().write(true).open(dir.0.join("index.bin")).expect("open index"), &record, HEADER).expect("write record");

        let reloaded = Store::new(&dir.0, 16 << 20);
        let files = load(&reloaded, &dir.0).expect("reload store");
        // The corrupt record is rejected: the index holds no entry at all.
        assert!(reloaded.index.read().unwrap().is_empty());
        // The only record was rejected, so the data was cut back to the
        // header: a wrapped `data_end` would have left bytes past it.
        assert_eq!(files.data_end, HEADER);
    }

    #[test]
    fn streaming_index_load_spans_multiple_chunks() {
        let dir = TempDir::new("chunks");
        let count = INDEX_CHUNK_RECORDS + 37;
        let store = Store::new(&dir.0, 64 << 20);
        let mut files = load(&store, &dir.0).expect("load store");
        let file = fake_file("G:\\data\\many.pak");
        let mut write_buf = Vec::new();
        let mut keys = Vec::with_capacity(count);
        for i in 0..count {
            let payload = vec![(i & 0xff) as u8; 64];
            let entry = make_entry(&file, (i as u64) * 64, payload);
            keys.push(entry.key);
            append_entry(&store, &mut files, &entry, &mut write_buf).expect("write");
        }
        drop(files);
        READER.with(|c| c.borrow_mut().open = None);

        let reloaded = Store::new(&dir.0, 64 << 20);
        let _files = load(&reloaded, &dir.0).expect("reload store");
        assert_eq!(reloaded.index.read().unwrap().len(), count);
        for &idx in &[0, INDEX_CHUNK_RECORDS - 1, INDEX_CHUNK_RECORDS, count - 1] {
            let w = Wanted { key: keys[idx], file: &file };
            let got = w.get_from(&reloaded).expect("entry present");
            assert_eq!(got.bytes(), vec![(idx & 0xff) as u8; 64].as_slice());
        }
    }

    #[test]
    #[ignore = "benchmark"]
    fn benchmark_read_and_write_throughput() {
        use std::time::Instant;

        let dir = TempDir::new("bench");
        let store = Store::new(&dir.0, 256 << 20);
        let mut files = load(&store, &dir.0).expect("load store");
        let file = fake_file("G:\\data\\bench.pak");

        // 1. Read benchmark: 512 KiB entry, 1,000 hits (512 MiB total).
        let payload_len = 512 << 10;
        let payload: Vec<u8> = (0..payload_len).map(|i| ((i * 73 + 11) & 0xff) as u8).collect();
        let entry = make_entry(&file, 0x1000, payload);
        let mut write_buf = Vec::new();
        append_entry(&store, &mut files, &entry, &mut write_buf).expect("seed");
        let loc = store.index.read().unwrap()[&entry.key];
        let wanted = Wanted { key: entry.key, file: &file };
        let iters = 1000usize;

        // Baseline read (old implementation: fresh `vec![0u8; need]` every hit).
        let reader_file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&store.data)
            .expect("open data");
        let start = RECORD_HEAD + loc.path_len as usize;
        let need = loc.record_len() as usize;
        let t0 = Instant::now();
        let mut sink = 0u64;
        for _ in 0..iters {
            let mut record = vec![0u8; need];
            read_all_at(&reader_file, &mut record, loc.offset).unwrap();
            assert_eq!(zlib_rs::crc32::crc32(0, &record[start..]), loc.crc);
            sink = sink.wrapping_add(u64::from(record[start]));
        }
        let old_read = t0.elapsed();

        // Optimized read (reused thread-local scratch buffer).
        let _ = wanted.get_from(&store).expect("warmup");
        let t1 = Instant::now();
        for _ in 0..iters {
            let s = wanted.get_from(&store).expect("hit");
            sink = sink.wrapping_add(u64::from(s.bytes()[0]));
        }
        let new_read = t1.elapsed();

        // 1b. Concurrent read benchmark: 8 worker threads x 250 hits x 512 KiB (1000 MiB total).
        let threads = 8usize;
        let per_thread = 250usize;
        let t_mt_old = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    let f = OpenOptions::new()
                        .read(true)
                        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                        .open(&store.data)
                        .expect("open data");
                    let mut local = 0u64;
                    for _ in 0..per_thread {
                        let mut record = vec![0u8; need];
                        read_all_at(&f, &mut record, loc.offset).unwrap();
                        assert_eq!(zlib_rs::crc32::crc32(0, &record[start..]), loc.crc);
                        local = local.wrapping_add(u64::from(record[start]));
                    }
                    std::hint::black_box(local);
                });
            }
        });
        let old_mt_read = t_mt_old.elapsed();

        let t_mt_new = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    let w = Wanted { key: entry.key, file: &file };
                    let mut local = 0u64;
                    for _ in 0..per_thread {
                        let st = w.get_from(&store).expect("hit");
                        local = local.wrapping_add(u64::from(st.bytes()[0]));
                    }
                    std::hint::black_box(local);
                });
            }
        });
        let new_mt_read = t_mt_new.elapsed();

        // 2. Fair write benchmark (including index insert in both): 500 x 64 KiB + 1000 x 4 KiB.
        let run_write_bench = |label: &str, count: usize, bytes_len: usize| {
            let chunk = vec![0x42u8; bytes_len];
            let dir_old = TempDir::new(&format!("bench-old-{label}"));
            let store_old = Store::new(&dir_old.0, 256 << 20);
            let mut files_old = load(&store_old, &dir_old.0).expect("load old");
            let mut old_index: HashMap<u64, Loc> = HashMap::new();
            let t2 = Instant::now();
            for i in 0..count {
                let key = fake_key(&file, (i as u64 + 1) * 0x10000, chunk.len() as u32);
                let h = fnv(&key.0);
                let loc = Loc {
                    offset: files_old.data_end,
                    path_len: file.path.len() as u32,
                    len: chunk.len() as u32,
                    crc: zlib_rs::crc32::crc32(0, &chunk),
                    slot: 0,
                };
                let mut head = Vec::with_capacity(RECORD_HEAD + file.path.len());
                head.extend_from_slice(&RECORD_MAGIC.to_le_bytes());
                head.extend_from_slice(&loc.path_len.to_le_bytes());
                head.extend_from_slice(&key.0);
                head.extend_from_slice(file.path.as_bytes());
                let mut rec = Vec::with_capacity(INDEX_RECORD);
                rec.extend_from_slice(&key.0);
                rec.extend_from_slice(&loc.offset.to_le_bytes());
                for w in [loc.path_len, loc.len, loc.crc] {
                    rec.extend_from_slice(&w.to_le_bytes());
                }
                rec.extend_from_slice(&zlib_rs::crc32::crc32(0, &rec).to_le_bytes());
                write_all_at(&files_old.data, &head, loc.offset).unwrap();
                write_all_at(&files_old.data, &chunk, loc.offset + head.len() as u64).unwrap();
                write_all_at(&files_old.index, &rec, files_old.index_end).unwrap();
                files_old.data_end += loc.record_len();
                files_old.index_end += INDEX_RECORD as u64;
                old_index.insert(h, loc);
            }
            let old_write = t2.elapsed();

            let dir_new = TempDir::new(&format!("bench-new-{label}"));
            let store_new = Store::new(&dir_new.0, 256 << 20);
            let mut files_new = load(&store_new, &dir_new.0).expect("load new");
            let entries_new: Vec<Entry> = (0..count)
                .map(|i| make_entry(&file, (i as u64 + 1) * 0x10000, chunk.clone()))
                .collect();
            let mut wbuf = Vec::new();
            let t3 = Instant::now();
            for e in &entries_new {
                append_entry(&store_new, &mut files_new, e, &mut wbuf).unwrap();
            }
            let new_write = t3.elapsed();
            let mb = (count * bytes_len) as f64 / (1024.0 * 1024.0);
            eprintln!(
                "write {label} ({mb:.1} MiB): old={:.2} ms ({:.0} MiB/s) -> new={:.2} ms ({:.0} MiB/s), speedup={:.2}x",
                old_write.as_secs_f64() * 1e3,
                mb / old_write.as_secs_f64(),
                new_write.as_secs_f64() * 1e3,
                mb / new_write.as_secs_f64(),
                old_write.as_secs_f64() / new_write.as_secs_f64(),
            );
        };

        let read_mb = (iters * payload_len) as f64 / (1024.0 * 1024.0);
        let mt_read_mb = (threads * per_thread * payload_len) as f64 / (1024.0 * 1024.0);
        eprintln!(
            "sink={sink}\n\
             read 1T ({read_mb:.0} MiB): old={:.2} ms ({:.0} MiB/s) -> new={:.2} ms ({:.0} MiB/s), speedup={:.2}x\n\
             read 8T ({mt_read_mb:.0} MiB): old={:.2} ms ({:.0} MiB/s) -> new={:.2} ms ({:.0} MiB/s), speedup={:.2}x",
            old_read.as_secs_f64() * 1e3,
            read_mb / old_read.as_secs_f64(),
            new_read.as_secs_f64() * 1e3,
            read_mb / new_read.as_secs_f64(),
            old_read.as_secs_f64() / new_read.as_secs_f64(),
            old_mt_read.as_secs_f64() * 1e3,
            mt_read_mb / old_mt_read.as_secs_f64(),
            new_mt_read.as_secs_f64() * 1e3,
            mt_read_mb / new_mt_read.as_secs_f64(),
            old_mt_read.as_secs_f64() / new_mt_read.as_secs_f64(),
        );
        run_write_bench("4K", 1000, 4 << 10);
        run_write_bench("64K", 500, 64 << 10);
    }

    /// Review A's A1-9: the library's cost on the store's hot paths, off against on (a hit's
    /// `touch`, a batch's `stored` and `publish`), with a third store that is off but has its
    /// `data.bin` made sparse as the library makes it, to part the two costs. Each store is in
    /// the temp folder (all reads come from the file cache); nine rounds, each starting with
    /// another mode; the median of each kept.
    /// `cargo test -p cmac-hle --lib benchmark_library_off_vs_on -- --ignored --nocapture`
    ///
    /// Measured 2026-12-23 on the owner's PC (C:, NTFS; test profile, so `cmac-hle` at
    /// opt-level 0; about 20 other compiler processes were running, so single runs are noisy).
    /// Five runs, each a median of nine rounds; "sparse" and "on" against "off":
    ///
    /// | case                   | off (ms)     | off + sparse     | on               |
    /// |------------------------|--------------|------------------|------------------|
    /// | hit 4 KiB, 1 thread    | 71 - 137     | +13% to +60%     | +13% to +115%    |
    /// | hit 4 KiB, 8 threads   | 54 - 151     | -37% to +9%      | -26% to +40%     |
    /// | hit 512 KiB, 1 thread  | 103 - 146    | +8% to +37%      | +14% to +24%     |
    /// | write 4 KiB, b256      | 15 - 33      | -27% to +21%     | -25% to +15%     |
    /// | write 64 KiB, b64      | 40 - 86      | -54% to -25%     | -47% to -18%     |
    ///
    /// Read: the learning itself (`touch`, `stored`) is inside the noise ("on" against
    /// "off + sparse": no case apart in a steady direction). The sparse flag is what costs:
    /// cached reads of a sparse file were slower in every 1-thread run (about 1 µs a 4 KiB hit
    /// here), and appends to it faster (why is UNVERIFIED). The game's hits come
    /// mostly from the drive, not the cache, where this was not measured.
    ///
    /// So `data.bin` is now made sparse only at its first punch (review of waves 0-2), and
    /// "on" here is a library store that has not punched yet. Again five runs (same PC, same
    /// profile, other compiles running), 2026-12-23 evening:
    ///
    /// | case                   | off (ms)     | off + sparse     | on (not sparse)  |
    /// |------------------------|--------------|------------------|------------------|
    /// | hit 4 KiB, 1 thread    | 87 - 104     | +15% to +87%     | +5% to +13%      |
    /// | hit 4 KiB, 8 threads   | 57 - 169     | -24% to +22%     | -18% to +38%     |
    /// | hit 512 KiB, 1 thread  | 137 - 157    | +0% to +22%      | -10% to +7%      |
    /// | write 4 KiB, b256      | 20 - 22      | -15% to +0%      | -1% to +41%      |
    /// | write 64 KiB, b64      | 40 - 45      | -19% to -14%     | -2% to +9%       |
    ///
    /// The 1-thread hits' cost fell from +13%..+115% to +5%..+13% (the learning's own share);
    /// the sparse file's faster appends went with it. Once the cap is reached and space is
    /// given back, the file is sparse and pays as "off + sparse" does.
    #[test]
    #[ignore = "benchmark"]
    fn benchmark_library_off_vs_on() {
        use std::time::Instant;
        const ROUNDS: usize = 9;
        const SMALL: usize = 4 << 10;
        const SMALL_KEYS: usize = 4096;
        const LARGE: usize = 512 << 10;
        const LARGE_KEYS: usize = 64;
        const THREADS: usize = 8;

        struct Mode {
            _temp: TempDir,
            store: Store,
            files: Files,
            written: u64,
        }
        let file = fake_file("G:\\data\\bench-lib.pak");
        // 0: the library off; 1: off, its data.bin made sparse as the library makes it (to
        // part the sparse file's cost from the learning's); 2: the library on.
        let open = |mode: usize| {
            let (temp, dir) = library_dir(["bench-lib-off", "bench-lib-sparse", "bench-lib-on"][mode]);
            let (store, files) = if mode == 2 { open_library(&dir, 64 * GB) } else {
                let store = Store::new(&dir, 64 * GB);
                let files = load(&store, &dir).expect("load");
                if mode == 1 {
                    assert!(library::test_access::set_sparse(&files.data), "a sparse file on this drive");
                }
                (store, files)
            };
            Mode { _temp: temp, store, files, written: 0 }
        };
        let mut modes = [open(0), open(1), open(2)];
        // The hit sets: 4 KiB records (the hot path's share is largest) and 512 KiB ones.
        for m in &mut modes {
            store_all(&m.store, &mut m.files, &entries(&file, SMALL_KEYS, SMALL, 0));
            store_all(&m.store, &mut m.files, &entries(&file, LARGE_KEYS, LARGE, 1 << 40));
        }
        let small: Vec<Key> = (0..SMALL_KEYS).map(|i| fake_key(&file, i as u64 * 0x1_0000, SMALL as u32)).collect();
        let large: Vec<Key> = (0..LARGE_KEYS).map(|i| fake_key(&file, (1 << 40) + i as u64 * 0x1_0000, LARGE as u32)).collect();
        let hits = |store: &Store, keys: &[Key], n: usize| -> Duration {
            let t = Instant::now();
            let mut sink = 0u64;
            for i in 0..n {
                let w = Wanted { key: keys[i % keys.len()], file: &file };
                sink = sink.wrapping_add(u64::from(w.get_from(store).expect("hit").bytes()[0]));
            }
            std::hint::black_box(sink);
            t.elapsed()
        };
        let hits_mt = |store: &Store, keys: &[Key], per: usize| -> Duration {
            let t = Instant::now();
            std::thread::scope(|s| {
                for k in 0..THREADS {
                    let file = &file;
                    s.spawn(move || {
                        let mut sink = 0u64;
                        for i in 0..per {
                            let w = Wanted { key: keys[(i + k * 997) % keys.len()], file };
                            sink = sink.wrapping_add(u64::from(w.get_from(store).expect("hit").bytes()[0]));
                        }
                        std::hint::black_box(sink);
                        READER.with(|c| c.borrow_mut().open = None);
                    });
                }
            });
            t.elapsed()
        };
        // Writes as the writer does them: batches through `append_batch_with`.
        let write = |m: &mut Mode, n: usize, len: usize, batch: usize| -> Duration {
            let base = (2u64 << 40) + m.written * 0x1_0000;
            m.written += n as u64;
            let all = entries(&file, n, len, base);
            let (mut wbuf, mut ibuf, mut out) = (Vec::new(), Vec::new(), Vec::new());
            let t = Instant::now();
            for chunk in all.chunks(batch) {
                out.clear();
                append_batch_with(&m.store, &mut m.files, chunk, |_, _| true, &mut wbuf, &mut ibuf, &mut out, write_all_at).expect("write");
                assert!(out.iter().all(|o| *o == WriteOutcome::Stored));
            }
            t.elapsed()
        };
        // Warm both (the first hits make this run's use records).
        for m in &modes {
            hits(&m.store, &small, SMALL_KEYS);
            hits(&m.store, &large, LARGE_KEYS);
        }
        let names = ["hit 4K 1T x20000", "hit 4K 8T x8x5000", "hit 512K 1T x1000", "write 4K b256 x4096", "write 64K b64 x1024"];
        let mut times: [[Vec<f64>; 5]; 3] = Default::default();
        for round in 0..ROUNDS {
            // Each round starts with another mode, so no mode always runs first.
            for k in 0..modes.len() {
                let i = (k + round) % modes.len();
                let m = &mut modes[i];
                let t = [
                    hits(&m.store, &small, 20_000),
                    hits_mt(&m.store, &small, 5_000),
                    hits(&m.store, &large, 1_000),
                    write(m, 4096, SMALL, 256),
                    write(m, 1024, 64 << 10, 64),
                ];
                for (j, d) in t.into_iter().enumerate() {
                    times[i][j].push(d.as_secs_f64() * 1e3);
                }
            }
        }
        let median = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        for (j, name) in names.iter().enumerate() {
            let [off, sparse, on] = [0, 1, 2].map(|i| median(&mut times[i][j]));
            eprintln!(
                "{name}: off={off:.2} ms off+sparse={sparse:.2} ms ({:+.1}%) on={on:.2} ms ({:+.1}%)",
                (sparse / off - 1.0) * 100.0,
                (on / off - 1.0) * 100.0
            );
        }
        let [off, sparse, on] = modes;
        drop((off.files, off.store, sparse.files, sparse.store));
        close(on.store, on.files);
    }

    #[test]
    fn failed_open_drains_queued_entries_and_rejects_late_puts() {
        let dir = TempDir::new("failed-open");
        let store = Store::new(&dir.0, 64 << 20);
        let state = AtomicU8::new(LOADING);
        let writing = AtomicBool::new(true);
        let file = fake_file("G:\\data\\stream.pak");

        for i in 0..3u64 {
            let entry = make_entry(&file, i * 0x1000, vec![0xAB; 4096]);
            assert!(enqueue_entry(&store, &writing, entry));
        }
        assert_eq!(store.queue.lock().unwrap().len(), 3);

        fail_open_with(&store, &state, &writing);
        assert_eq!(state.load(Acquire), FAILED);
        assert!(!writing.load(Acquire));
        assert!(store.queue.lock().unwrap().is_empty());

        // A worker that already passed `keep()` before open failed must not
        // leave an orphaned entry behind in `store.queue`.
        let late = make_entry(&file, 0x9000, vec![0xCD; 8192]);
        assert!(!enqueue_entry(&store, &writing, late));
        assert!(store.queue.lock().unwrap().is_empty());
    }

    #[test]
    fn concurrent_enqueue_and_fail_open_never_leaves_orphaned_entries() {
        let dir = TempDir::new("failed-open-race");
        let store = Store::new(&dir.0, 64 << 20);
        let state = AtomicU8::new(LOADING);
        let writing = AtomicBool::new(true);
        let file = fake_file("G:\\data\\race.pak");

        std::thread::scope(|s| {
            for t in 0..4u64 {
                let store = &store;
                let writing = &writing;
                let file = &file;
                s.spawn(move || {
                    for i in 0..64u64 {
                        let entry = make_entry(file, (t << 16) + i, vec![t as u8; 512]);
                        let _ = enqueue_entry(store, writing, entry);
                    }
                });
            }
            s.spawn(|| {
                std::thread::yield_now();
                fail_open_with(&store, &state, &writing);
            });
        });

        assert_eq!(state.load(Acquire), FAILED);
        assert!(!writing.load(Acquire));
        assert!(store.queue.lock().unwrap().is_empty());
    }

    // ---- the learning library (the learning plan's A1, 2026-12-23)

    use library::test_access;
    use library::{Candidate, Recovered, UseRecord};

    /// A library store in `<temp>\dstorage` (so the library's cache folder is the test's own).
    fn library_dir(label: &str) -> (TempDir, PathBuf) {
        let temp = TempDir::new(label);
        let dir = temp.0.join("dstorage");
        std::fs::create_dir_all(&dir).expect("create store dir");
        (temp, dir)
    }

    fn open_library(dir: &Path, cap: u64) -> (Store, Files) {
        READER.with(|c| c.borrow_mut().open = None);
        let store = Store::with_library(dir, cap);
        let files = load(&store, dir).expect("load library store");
        (store, files)
    }

    /// Ends a "run": the learning flushed, the files let go.
    fn close(store: Store, files: Files) {
        if let Some(lib) = store.library() {
            lib.flush(0);
        }
        drop(files);
        drop(store);
        READER.with(|c| c.borrow_mut().open = None);
    }

    fn store_all(store: &Store, files: &mut Files, entries: &[Entry]) {
        let mut buf = Vec::new();
        for e in entries {
            assert_eq!(append_entry(store, files, e, &mut buf).expect("store"), WriteOutcome::Stored);
        }
    }

    fn entries(file: &FileId, n: usize, len: usize, base: u64) -> Vec<Entry> {
        (0..n).map(|i| make_entry(file, base + i as u64 * 0x1_0000, vec![(i & 0xff) as u8 ^ 0x5a; len])).collect()
    }

    #[test]
    fn use_record_round_trip() {
        for r in [
            UseRecord { last_run: 1, runs_used: 1, ..UseRecord::default() },
            UseRecord { last_run: u32::MAX, first_cell: 0x8000_8000, last_cell: u32::MAX, runs_used: 255, flags: 7 },
        ] {
            let mut b = r.encode();
            assert_eq!(UseRecord::decode(&b), Some(r));
            b[3] ^= 0x10;
            assert_eq!(UseRecord::decode(&b), None, "one flipped bit fails its check");
        }
        assert_eq!(UseRecord::decode(&[0; 16]), None, "an empty record reads as none");
    }

    #[test]
    fn the_cap_default_depends_on_the_library() {
        assert_eq!(parse_cap_bytes_for(None, true), 40 << 30);
        assert_eq!(parse_cap_bytes_for(None, false), 256 << 30);
        assert_eq!(parse_cap_bytes_for(Some(" 80 "), true), 80 << 30);
        assert_eq!(parse_cap_bytes_for(Some("x"), true), 40 << 30);
        assert_eq!(parse_cap_bytes_for(Some("18446744073709551615"), true), u64::MAX);
        assert_eq!(parse_cap_bytes_for(Some("0"), true), 0);
    }

    #[test]
    fn the_run_counts_only_on_first_use() {
        let (_t, dir) = library_dir("lib-run");
        let file = fake_file("G:\\data\\run.pak");
        let (store, files) = open_library(&dir, 64 << 20);
        close(store, files);
        let (store, files) = open_library(&dir, 64 << 20);
        assert_eq!(test_access::header_run(store.library().unwrap()), 0, "a run with no use does not count");
        close(store, files);
        let (store, mut files) = open_library(&dir, 64 << 20);
        let batch = entries(&file, 2, 1024, 0);
        store_all(&store, &mut files, &batch);
        close(store, files);
        let (store, files) = open_library(&dir, 64 << 20);
        let lib = store.library().unwrap();
        assert_eq!(test_access::header_run(lib), 1);
        // A hit counts the run too.
        let hit = Wanted { key: batch[0].key, file: &file };
        assert!(hit.get_from(&store).is_some());
        assert_eq!(lib.run_number(), 2);
        close(store, files);
        let (store, files) = open_library(&dir, 64 << 20);
        let lib = store.library().unwrap();
        assert_eq!(test_access::header_run(lib), 2);
        let slot0 = store.index.read().unwrap()[&batch[0].key].slot;
        let slot1 = store.index.read().unwrap()[&batch[1].key].slot;
        assert_eq!(test_access::use_record(lib, slot0).runs_used, 2, "stored in run 1, used in run 2");
        assert_eq!(test_access::use_record(lib, slot0).last_run, 2);
        assert_eq!(test_access::use_record(lib, slot1).last_run, 1);
        close(store, files);
    }

    #[test]
    fn use_bin_torn_tail_is_cut_and_reads_neutral() {
        let (_t, dir) = library_dir("lib-torn");
        let file = fake_file("G:\\data\\torn.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let batch = entries(&file, 3, 512, 0);
        store_all(&store, &mut files, &batch);
        close(store, files);
        // Run 2 uses all three (each then used in two runs).
        let (store, files) = open_library(&dir, 64 << 20);
        for e in &batch {
            assert!(Wanted { key: e.key, file: &file }.get_from(&store).is_some());
        }
        close(store, files);
        let use_bin = test_access::use_bin(&dir);
        // Cut 9 bytes into slot 2's record (a write torn there).
        let f = OpenOptions::new().write(true).open(&use_bin).unwrap();
        f.set_len(64 + 2 * 16 + 9).unwrap();
        drop(f);
        let (store, files) = open_library(&dir, 64 << 20);
        assert_eq!(std::fs::metadata(&use_bin).unwrap().len(), 64 + 2 * 16, "whole records only");
        let lib = store.library().unwrap();
        assert_eq!(test_access::use_record(lib, 0), UseRecord { last_run: 2, runs_used: 2, ..UseRecord::default() });
        // The cut slot reads neutral: used one run ago, in one run.
        assert_eq!(test_access::use_record(lib, 2), UseRecord { last_run: 2, runs_used: 1, ..UseRecord::default() });
        close(store, files);
    }

    #[test]
    fn use_bin_of_another_index_is_rewritten() {
        let (_t, dir) = library_dir("lib-anchor");
        let file = fake_file("G:\\data\\anchor.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        store_all(&store, &mut files, &entries(&file, 2, 512, 0));
        close(store, files);
        // Another first index record (its key changed, its own CRC kept good).
        let idx = OpenOptions::new().read(true).write(true).open(dir.join("index.bin")).unwrap();
        let mut record = [0u8; INDEX_RECORD];
        read_all_at(&idx, &mut record, HEADER).unwrap();
        record[0] ^= 1;
        let own = zlib_rs::crc32::crc32(0, &record[..INDEX_RECORD - 4]);
        record[INDEX_RECORD - 4..].copy_from_slice(&own.to_le_bytes());
        write_all_at(&idx, &record, HEADER).unwrap();
        drop(idx);
        let (store, files) = open_library(&dir, 64 << 20);
        let lib = store.library().unwrap();
        assert_eq!(test_access::header_run(lib), 0, "use.bin rewritten for the new index");
        assert_eq!(test_access::use_record(lib, 1), UseRecord { last_run: 0, runs_used: 1, ..UseRecord::default() });
        assert_eq!(std::fs::metadata(test_access::use_bin(&dir)).unwrap().len(), 64);
        close(store, files);
    }

    fn candidate(byte: u8, offset: u64, last_run: u32, runs_used: u8) -> Candidate {
        Candidate {
            key: Key([byte; KEY]),
            loc: Loc { offset, path_len: 0, len: 1000, crc: 0, slot: 0 },
            used: UseRecord { last_run, runs_used, ..UseRecord::default() },
        }
    }

    #[test]
    fn eviction_order_is_coldest_then_fewest_runs_then_oldest() {
        let run = 10;
        let mut c = vec![
            candidate(1, 500, 9, 1),  // used last run
            candidate(2, 400, 3, 9),  // 7 runs ago, often
            candidate(3, 300, 3, 2),  // 7 runs ago, twice
            candidate(4, 200, 10, 1), // this run: never dropped
            candidate(5, 100, 3, 2),  // as 3, older record
            candidate(6, 100, 3, 2),  // as 5, larger key
        ];
        let n = library::pick_victims(run, &mut c, u64::MAX);
        let order: Vec<u8> = c[..n].iter().map(|c| c.key.0[0]).collect();
        assert_eq!(order, [5, 6, 3, 2, 1]);
        // Just enough for the bytes asked.
        let mut c = vec![candidate(1, 0, 1, 1), candidate(2, 1, 2, 1), candidate(3, 2, 3, 1)];
        let one = candidate(0, 0, 0, 0).loc.record_len();
        assert_eq!(library::pick_victims(run, &mut c, one + 1), 2);
        assert_eq!(library::pick_victims(run, &mut c, 0), 0);
    }

    #[test]
    fn entries_used_this_run_are_never_evicted() {
        let (_t, dir) = library_dir("lib-used");
        let file = fake_file("G:\\data\\used.pak");
        let cap = 1 << 20;
        let (store, mut files) = open_library(&dir, cap);
        let old = entries(&file, 14, 64 << 10, 0);
        store_all(&store, &mut files, &old);
        close(store, files);
        let (store, mut files) = open_library(&dir, cap);
        let lib = store.library().unwrap();
        for e in &old {
            assert!(Wanted { key: e.key, file: &file }.get_from(&store).is_some());
        }
        let more = entries(&file, 4, 64 << 10, 0x100_0000);
        library::make_room(&store, lib, &mut files, &more, &mut Room::new(), &dir).expect("room");
        assert_eq!(store.index.read().unwrap().len(), old.len(), "all used this run: nothing dropped");
        let mut out = Vec::new();
        append_batch_with(&store, &mut files, &more, |_, _| true, &mut Vec::new(), &mut Vec::new(), &mut out, write_all_at).unwrap();
        assert!(out.contains(&WriteOutcome::OverCap), "then the cap refuses, as without the library");
        close(store, files);
    }

    #[test]
    fn the_cap_counts_live_bytes_with_hysteresis_and_tombstones_survive_a_reload() {
        let (_t, dir) = library_dir("lib-cap");
        let file = fake_file("G:\\data\\cap.pak");
        let cap = 1 << 20;
        let (store, mut files) = open_library(&dir, cap);
        let old = entries(&file, 15, 64 << 10, 0);
        store_all(&store, &mut files, &old);
        close(store, files);
        let (store, mut files) = open_library(&dir, cap);
        let lib = store.library().unwrap();
        // The newest three were used again in this run.
        for e in &old[12..] {
            assert!(Wanted { key: e.key, file: &file }.get_from(&store).is_some());
        }
        let more = entries(&file, 2, 64 << 10, 0x100_0000);
        library::make_room(&store, lib, &mut files, &more, &mut Room::new(), &dir).expect("room");
        let mut out = Vec::new();
        append_batch_with(&store, &mut files, &more, |_, _| true, &mut Vec::new(), &mut Vec::new(), &mut out, write_all_at).unwrap();
        assert_eq!(out, [WriteOutcome::Stored; 2]);
        assert!(lib.live_bytes() <= cap * 9 / 10 + 2 * (64 << 10) + 2 * 200, "down to 90% of the cap less the batch");
        let index = store.index.read().unwrap();
        for e in &old[12..] {
            assert!(index.contains_key(&e.key), "used this run: kept");
        }
        assert!(!index.contains_key(&old[0].key), "the oldest unused went first");
        let gone: Vec<Key> = old[..12].iter().map(|e| e.key).filter(|k| !index.contains_key(k)).collect();
        assert!(!gone.is_empty());
        // The short-key map follows the index.
        assert_eq!(index.key_of(short_key(&gone[0])), None);
        assert_eq!(index.key_of(short_key(&more[0].key)), Some(more[0].key));
        drop(index);
        assert!(test_access::dead_bytes(lib) > 0);
        close(store, files);
        let (store, files) = open_library(&dir, cap);
        for k in &gone {
            assert!(Wanted { key: *k, file: &file }.get_from(&store).is_none(), "a tombstone keeps it out after a reload");
        }
        for e in &old[12..] {
            assert!(Wanted { key: e.key, file: &file }.get_from(&store).is_some());
        }
        close(store, files);
    }

    #[test]
    fn a_dropped_key_stored_again_counts_as_thrash_and_wins_after_a_reload() {
        let (_t, dir) = library_dir("lib-thrash");
        let file = fake_file("G:\\data\\thrash.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let old = entries(&file, 3, 4096, 0);
        store_all(&store, &mut files, &old);
        close(store, files);
        let (store, mut files) = open_library(&dir, 64 << 20);
        let lib = store.library().unwrap();
        let e = library::evict(&store, lib, &mut files, false, 1).expect("evict");
        assert_eq!(e.entries, 1);
        let i = old.iter().position(|e| !store.index.read().unwrap().contains_key(&e.key)).expect("one dropped");
        let gone = &old[i];
        // The same request decoded again (its key from the same file, offset and size).
        let same = make_entry(&file, i as u64 * 0x1_0000, gone.bytes.0.clone());
        assert!(same.key == gone.key);
        store_all(&store, &mut files, std::slice::from_ref(&same));
        assert_eq!(test_access::thrash(lib), 1);
        assert_eq!(store.index.read().unwrap().key_of(short_key(&gone.key)), Some(gone.key));
        close(store, files);
        let (store, files) = open_library(&dir, 64 << 20);
        assert_eq!(Wanted { key: gone.key, file: &file }.get_from(&store).expect("stored again wins").bytes(), gone.bytes.0.as_slice());
        close(store, files);
    }

    /// An older engine's load (v2.2.1: own CRC, then the bounds) reads a tombstone as a bad
    /// record and keeps the key's earlier record, whose hit then checks as before.
    #[test]
    fn a_v221_style_load_ignores_a_tombstone() {
        let (_t, dir) = library_dir("lib-v221");
        let file = fake_file("G:\\data\\v221.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let old = entries(&file, 2, 4096, 0);
        store_all(&store, &mut files, &old);
        close(store, files);
        let (store, mut files) = open_library(&dir, 64 << 20);
        let lib = store.library().unwrap();
        assert_eq!(library::evict(&store, lib, &mut files, false, u64::MAX).expect("evict").entries, 2);
        let data_len = files.data_end;
        close(store, files);
        let index = std::fs::read(dir.join("index.bin")).unwrap();
        let mut old_map: HashMap<[u8; KEY], u64> = HashMap::new();
        let mut bad = 0;
        for (i, r) in index[HEADER as usize..].chunks_exact(INDEX_RECORD).enumerate() {
            let (key, loc) = parse_index_record(r, i as u32).expect("own CRC good");
            if loc.offset < HEADER || loc.offset.saturating_add(loc.record_len()) > data_len {
                bad += 1;
                continue;
            }
            old_map.insert(key.0, loc.offset);
        }
        assert_eq!(bad, 2, "both tombstones are bad to the old rule");
        assert_eq!(old_map.len(), 2, "and the earlier records stay");
        let (store, files) = open_library(&dir, 64 << 20);
        assert!(store.index.read().unwrap().is_empty(), "the new rule drops them");
        close(store, files);
    }

    #[test]
    fn punch_ranges_free_only_whole_blocks_of_merged_dead_records() {
        const U: u64 = 64 << 10;
        let mut dead = vec![(U + 10, 2 * U - 5), (2 * U - 5, 3 * U + 7), (10 * U, 10 * U + 100), (5 * U, 7 * U)];
        assert_eq!(library::punch_ranges(&mut dead), [(2 * U, 3 * U), (5 * U, 7 * U)]);
        assert!(library::punch_ranges(&mut []).is_empty());
    }

    /// On a drive with sparse files, a dropped entry's blocks go back to the drive and a read
    /// under its old place misses safely (its CRC fails); without them, no punching happens.
    #[test]
    fn punched_blocks_are_freed_and_their_hit_misses_safely() {
        let (_t, dir) = library_dir("lib-punch");
        let file = fake_file("G:\\data\\punch.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let old = entries(&file, 4, 512 << 10, 0);
        store_all(&store, &mut files, &old);
        close(store, files);
        let (store, mut files) = open_library(&dir, 64 << 20);
        let lib = store.library().unwrap();
        let stale = store.index.read().unwrap()[&old[0].key];
        let before = test_access::allocated(&store.data).expect("allocated before");
        let e = library::evict(&store, lib, &mut files, false, 3 << 20).expect("evict");
        assert_eq!(e.entries, 4);
        let after = test_access::allocated(&store.data).expect("allocated after");
        // Which branch ran is printed (`--nocapture`): the drive's own allocation, not our count.
        eprintln!("punch branch: sparse={}; allocated {before} -> {after} bytes; punched {}", lib.sparse.load(Relaxed), e.punched);
        if lib.sparse.load(Relaxed) {
            assert!(e.punched >= 3 * (512 << 10), "whole blocks given back: {}", e.punched);
            // NTFS reports a fresh file's allocation unrounded; its 64 KiB units hold it.
            // Measured on this PC (C:, NTFS, 2026-12-23): 2,097,492 -> 131,072 bytes, 2,031,616 punched.
            assert!(
                after + e.punched <= before.next_multiple_of(64 << 10),
                "the drive kept {after} of {before} after {} punched",
                e.punched
            );
            let wanted = Wanted { key: old[0].key, file: &file };
            assert!(matches!(wanted.read(&store, stale), Err(Unread::Bad)), "zeros fail the CRC");
        } else {
            assert_eq!(e.punched, 0, "no sparse files on this drive: nothing punched");
            assert!(after >= before, "nothing given back without sparse files");
        }
        close(store, files);
    }

    #[test]
    fn read_owned_checks_as_a_hit_and_drops_a_bad_record() {
        let (_t, dir) = library_dir("lib-owned");
        let file = fake_file("G:\\data\\owned.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let batch = entries(&file, 2, 3000, 0);
        store_all(&store, &mut files, &batch);
        let got = read_owned_from(&store, &batch[0].key, Some(file.path.as_bytes())).expect("read");
        assert_eq!(got.bytes(), batch[0].bytes.0.as_slice());
        assert_eq!(read_owned_from(&store, &batch[0].key, None).expect("no path").bytes(), batch[0].bytes.0.as_slice());
        assert_eq!(read_owned_from(&store, &Key([7; KEY]), None).err(), Some(Unread::Missing));
        assert_eq!(read_owned_from(&store, &batch[1].key, Some(b"g:\\other.pak")).err(), Some(Unread::Bad));
        assert!(!store.index.read().unwrap().contains_key(&batch[1].key), "a record that does not check leaves the index");
        assert_eq!(store.index.read().unwrap().key_of(short_key(&batch[1].key)), None);
        close(store, files);
    }

    /// The library writes the same `data.bin` and `index.bin` bytes as the store without it,
    /// and without it makes none of its own files.
    #[test]
    fn off_mode_writes_the_same_bytes_and_no_library_file() {
        let (_t_off, off) = library_dir("lib-off");
        let (_t_on, on) = library_dir("lib-on");
        let file = fake_file("G:\\data\\same.pak");
        let batch = entries(&file, 5, 20_000, 0);
        let plain = Store::new(&off, 64 << 20);
        let mut plain_files = load(&plain, &off).expect("load off");
        store_all(&plain, &mut plain_files, &batch);
        assert!(plain.library().is_none());
        assert!(plain.index.read().unwrap().key_of(short_key(&batch[0].key)).is_none(), "no short-key map without the library");
        drop(plain_files);
        let (store, mut files) = open_library(&on, 64 << 20);
        store_all(&store, &mut files, &batch);
        close(store, files);
        for name in ["data.bin", "index.bin"] {
            assert!(std::fs::read(off.join(name)).unwrap() == std::fs::read(on.join(name)).unwrap(), "{name}");
        }
        assert!(!test_access::use_bin(&off).exists());
        assert_eq!(test_access::journal_files(&off), [false; 4]);
        assert!(!off.parent().unwrap().join(library::STATUS_FILE).exists());
        assert!(test_access::use_bin(&on).exists());
    }

    fn compact_now(store: &Store, dir: &Path) -> library::Compacted {
        library::compact_with(store, store.library().unwrap(), dir, |_| {}).expect("compact")
    }

    #[test]
    fn compaction_keeps_every_live_record_and_drops_the_dead() {
        let (_t, dir) = library_dir("lib-compact");
        let file = fake_file("G:\\data\\compact.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let all = entries(&file, 100, 2000, 0);
        store_all(&store, &mut files, &all);
        close(store, files);
        let (store, mut files) = open_library(&dir, 64 << 20);
        let lib = store.library().unwrap();
        let record_len = store.index.read().unwrap()[&all[0].key].record_len();
        let e = library::evict(&store, lib, &mut files, false, 40 * record_len).expect("evict");
        assert_eq!(e.entries, 40);
        let kept: Vec<&Entry> = all.iter().filter(|e| store.index.read().unwrap().contains_key(&e.key)).collect();
        let before = std::fs::metadata(dir.join("data.bin")).unwrap().len();
        let done = compact_now(&store, &dir);
        assert_eq!((done.records as usize, done.skipped_bad), (kept.len(), 0));
        assert_eq!(test_access::journal_files(&dir), [true; 4]);
        close(store, files);
        assert!(matches!(library::recover(&dir, &identity()), Recovered::Swapped { carried: 0, dropped_tail: false }));
        assert_eq!(test_access::journal_files(&dir), [false; 4]);
        assert!(std::fs::metadata(dir.join("data.bin")).unwrap().len() < before);
        let (store, files) = open_library(&dir, 64 << 20);
        assert_eq!(store.index.read().unwrap().len(), kept.len());
        for e in &kept {
            assert_eq!(Wanted { key: e.key, file: &file }.get_from(&store).expect("kept").bytes(), e.bytes.0.as_slice());
        }
        assert!(test_access::header_run(store.library().unwrap()) >= 1, "the uses came along (use.bin of the new index)");
        close(store, files);
    }

    #[test]
    fn compaction_skips_a_record_damaged_meanwhile() {
        let (_t, dir) = library_dir("lib-compact-bad");
        let file = fake_file("G:\\data\\damaged.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let all = entries(&file, 5, 2000, 0);
        store_all(&store, &mut files, &all);
        let loc = store.index.read().unwrap()[&all[2].key];
        write_all_at(&files.data, &[0xEE], loc.offset + loc.record_len() - 1).unwrap();
        let done = compact_now(&store, &dir);
        assert_eq!((done.records, done.skipped_bad), (4, 1));
        close(store, files);
    }

    #[test]
    fn killed_during_the_copy_loses_nothing() {
        let (_t, dir) = library_dir("lib-kill-copy");
        let file = fake_file("G:\\data\\kill.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        store_all(&store, &mut files, &entries(&file, 5, 2000, 0));
        compact_now(&store, &dir);
        close(store, files);
        let data = std::fs::read(dir.join("data.bin")).unwrap();
        let index = std::fs::read(dir.join("index.bin")).unwrap();
        // Killed before the journal: the .next files are there, the journal is not.
        std::fs::remove_file(dir.join("compact.journal")).unwrap();
        assert_eq!(library::recover(&dir, &identity()), Recovered::Discarded);
        assert_eq!(test_access::journal_files(&dir), [false; 4]);
        assert!(std::fs::read(dir.join("data.bin")).unwrap() == data);
        assert!(std::fs::read(dir.join("index.bin")).unwrap() == index);
        assert_eq!(library::recover(&dir, &identity()), Recovered::Nothing);
    }

    #[test]
    fn killed_between_renames_or_during_the_carry_finishes_at_the_start() {
        for between in [true, false] {
            let (_t, dir) = library_dir("lib-kill-rename");
            let file = fake_file("G:\\data\\rename.pak");
            let (store, mut files) = open_library(&dir, 64 << 20);
            let all = entries(&file, 6, 3000, 0);
            store_all(&store, &mut files, &all);
            compact_now(&store, &dir);
            close(store, files);
            if between {
                test_access::rename_one(&dir);
            } else {
                // A half-done carry left bytes past the journal's lengths.
                let f = OpenOptions::new().write(true).open(dir.join("data.next.bin")).unwrap();
                write_all_at(&f, &[0xAB; 333], f.metadata().unwrap().len()).unwrap();
            }
            assert!(matches!(library::recover(&dir, &identity()), Recovered::Swapped { .. }), "between={between}");
            assert_eq!(test_access::journal_files(&dir), [false; 4]);
            let (store, files) = open_library(&dir, 64 << 20);
            for e in &all {
                assert_eq!(Wanted { key: e.key, file: &file }.get_from(&store).expect("hit").bytes(), e.bytes.0.as_slice());
            }
            close(store, files);
        }
    }

    #[test]
    fn what_is_stored_after_the_snapshot_is_carried() {
        let (_t, dir) = library_dir("lib-tail");
        let file = fake_file("G:\\data\\tail.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let first = entries(&file, 5, 2500, 0);
        store_all(&store, &mut files, &first);
        let later = entries(&file, 10, 1500, 0x100_0000);
        let mut once = false;
        let done = library::compact_with(&store, store.library().unwrap(), &dir, |_| {
            if !once {
                once = true;
                store_all(&store, &mut files, &later);
            }
        })
        .expect("compact");
        assert_eq!(done.records, 5);
        close(store, files);
        assert_eq!(library::recover(&dir, &identity()), Recovered::Swapped { carried: 10, dropped_tail: false });
        let (store, files) = open_library(&dir, 64 << 20);
        for e in first.iter().chain(&later) {
            assert_eq!(Wanted { key: e.key, file: &file }.get_from(&store).expect("hit").bytes(), e.bytes.0.as_slice());
        }
        close(store, files);
    }

    #[test]
    fn compaction_is_due_only_for_much_dead_space_or_a_dead_index() {
        const G: u64 = 1 << 30;
        assert!(!library::compaction_due(false, 40 * G, 2 * G, 0, 0, 1000));
        assert!(library::compaction_due(false, 40 * G, 11 * G, 0, 0, 1000));
        assert!(!library::compaction_due(true, 40 * G, 30 * G, 50 * G, 0, 1000));
        assert!(library::compaction_due(true, 40 * G, 30 * G, 52 * G, 0, 1000));
        assert!(!library::compaction_due(true, G, 0, G, 16_384, 100));
        assert!(library::compaction_due(true, G, 0, G, 16_385, 100), "an index mostly of dead records");
        assert!(!library::compaction_due(true, G, 0, G, 20_000, 30_000));
    }

    #[test]
    fn the_status_file_and_the_reset_marker() {
        let text = library::status_text("amd", 47_210, 19_757_940_736, 40 << 30, &vec![("areas", "312".into()), ("tune_done", "7\n".into())], "2026-12-23T12:00:00Z");
        assert_eq!(
            text,
            "version=1\nmaker=amd\nlibrary=on\nlibrary_entries=47210\nlibrary_bytes=19757940736\nlibrary_cap_bytes=42949672960\n\
             areas=312\ntune_done=7\nwritten=2026-12-23T12:00:00Z\n"
        );
        let at = |s: u64| std::time::UNIX_EPOCH + Duration::from_secs(s);
        assert_eq!(library::utc_stamp(at(0)), "1970-01-01T00:00:00Z");
        assert_eq!(library::utc_stamp(at(1_709_164_800)), "2024-02-29T00:00:00Z");
        assert_eq!(library::utc_stamp(at(1_798_027_200 + 3_723)), "2026-12-23T13:02:03Z");
        let marks = library::parse_reset_marks("library 2026-12-23T12:00:00Z 19757940736\nnoise\ntuning 2026-12-23T12:01:00Z\n", 0);
        assert_eq!(marks.len(), 2);
        assert_eq!((marks[0].what, marks[0].mib, marks[0].by), (mudskipper_blackbox::payload::learning::RESET_LIBRARY, 18_842, 1));
        assert_eq!(marks[1].what, mudskipper_blackbox::payload::learning::RESET_TUNING);
        // The engine takes the marker at the start (event 905) and removes it.
        let (temp, dir) = library_dir("lib-reset");
        std::fs::write(temp.0.join(library::RESET_MARK), "library 2026-12-23T12:00:00Z 1024\n").unwrap();
        let (store, files) = open_library(&dir, 64 << 20);
        assert!(!temp.0.join(library::RESET_MARK).exists());
        close(store, files);
    }

    /// 905's `age_days`: how long before this start the reset was, from the launcher's
    /// seconds or a stamp; a time that cannot be read, or one ahead, is 0.
    #[test]
    fn a_reset_marks_age_is_read_from_its_time() {
        const NOON: u64 = 1_798_027_200; // 2026-12-23T12:00:00Z
        assert_eq!(library::parse_mark_time("2026-12-23T12:00:00Z"), Some(NOON));
        assert_eq!(library::parse_mark_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(library::parse_mark_time("2024-02-29T00:00:00Z"), Some(1_709_164_800));
        assert_eq!(library::parse_mark_time("1798027200"), Some(NOON));
        for bad in ["2026-13-01T00:00:00Z", "2026-12-23 12:00:00", "", "soon", "2026-12-23T25:00:00Z"] {
            assert_eq!(library::parse_mark_time(bad), None, "{bad}");
        }
        // Round trip with the status file's stamp.
        for s in [0, 86_399, 951_782_400, NOON + 3_723] {
            let stamp = library::utc_stamp(std::time::UNIX_EPOCH + Duration::from_secs(s));
            assert_eq!(library::parse_mark_time(&stamp), Some(s), "{stamp}");
        }
        let now = NOON + 30 * 86_400 + 5;
        let marks = library::parse_reset_marks(
            &format!("library {NOON} 1048576\ntuning 2026-12-23T12:00:00Z\nlibrary garbage 0\ntuning {}\n", now + 86_400 * 3),
            now,
        );
        let ages: Vec<u64> = marks.iter().map(|m| m.age_days).collect();
        assert_eq!(ages, [30, 30, 0, 0]);
        assert_eq!(marks[0].mib, 1);
    }

    /// The write-through rename replaces its target; one that cannot run leaves both.
    #[test]
    fn rename_durable_replaces_and_reports_the_write_through() {
        let temp = TempDir::new("rename-durable");
        let (a, b) = (temp.0.join("a.tmp"), temp.0.join("b.bin"));
        std::fs::write(&a, b"new").unwrap();
        std::fs::write(&b, b"old").unwrap();
        let through = library::rename_durable(&a, &b).expect("rename");
        eprintln!("rename_durable on {}: write_through={through}", temp.0.display());
        assert!(through, "MoveFileExW takes the write-through flag on this drive");
        assert_eq!(std::fs::read(&b).unwrap(), b"new");
        assert!(!a.exists());
        assert!(library::rename_durable(&a, &b).is_err(), "nothing to move");
        assert_eq!(std::fs::read(&b).unwrap(), b"new");
    }

    /// Review of waves 0-2: a rename that fails after data.bin went in keeps the store shut
    /// (opened, the old index would cut the new data); the next start finishes the swap.
    #[test]
    fn a_half_done_swap_keeps_the_store_shut_until_it_finishes() {
        let (_t, dir) = library_dir("lib-half-swap");
        let file = fake_file("G:\\data\\half.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let all = entries(&file, 6, 3000, 0);
        store_all(&store, &mut files, &all);
        compact_now(&store, &dir);
        close(store, files);
        // Another program holds index.bin (no delete sharing): it cannot be replaced, but the
        // store could open it.
        let held = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(dir.join("index.bin")).unwrap();
        assert_eq!(library::recover(&dir, &identity()), Recovered::HalfSwapped);
        assert_eq!(test_access::journal_files(&dir), [false, true, true, true], "data.bin went in alone");
        READER.with(|c| c.borrow_mut().open = None);
        let shut = Store::with_library(&dir, 64 << 20);
        assert!(load(&shut, &dir).is_err(), "the store stays shut while the swap is half done");
        drop(shut);
        drop(held);
        assert!(matches!(library::recover(&dir, &identity()), Recovered::Swapped { .. }));
        let (store, files) = open_library(&dir, 64 << 20);
        for e in &all {
            assert_eq!(Wanted { key: e.key, file: &file }.get_from(&store).expect("hit").bytes(), e.bytes.0.as_slice());
        }
        close(store, files);
    }

    /// Review of waves 0-2: past the carry's limit only the records beyond it are dropped,
    /// not the whole tail.
    #[test]
    fn a_long_tail_is_carried_up_to_its_limit() {
        let (_t, dir) = library_dir("lib-tail-limit");
        let file = fake_file("G:\\data\\tail-limit.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let first = entries(&file, 3, 2500, 0);
        store_all(&store, &mut files, &first);
        let later = entries(&file, 10, 1500, 0x100_0000);
        let mut once = false;
        library::compact_with(&store, store.library().unwrap(), &dir, |_| {
            if !once {
                once = true;
                store_all(&store, &mut files, &later);
            }
        })
        .expect("compact");
        let one = store.index.read().unwrap()[&later[0].key].record_len();
        close(store, files);
        assert_eq!(
            library::recover_with(&dir, &identity(), 4 * one + one / 2),
            Recovered::Swapped { carried: 4, dropped_tail: true }
        );
        let (store, files) = open_library(&dir, 64 << 20);
        for e in first.iter().chain(&later[..4]) {
            assert_eq!(Wanted { key: e.key, file: &file }.get_from(&store).expect("hit").bytes(), e.bytes.0.as_slice());
        }
        for e in &later[4..] {
            assert!(Wanted { key: e.key, file: &file }.get_from(&store).is_none(), "past the limit");
        }
        close(store, files);
    }

    /// Review of waves 0-2: a use after a compaction's snapshot comes along at the swap.
    #[test]
    fn uses_after_the_snapshot_are_carried() {
        let (_t, dir) = library_dir("lib-tail-uses");
        let file = fake_file("G:\\data\\tail-uses.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let all = entries(&file, 4, 2000, 0);
        store_all(&store, &mut files, &all);
        close(store, files);
        // Run 2: the compaction's snapshot, then a hit.
        let (store, files) = open_library(&dir, 64 << 20);
        compact_now(&store, &dir);
        assert!(Wanted { key: all[2].key, file: &file }.get_from(&store).is_some());
        close(store, files);
        assert!(matches!(library::recover(&dir, &identity()), Recovered::Swapped { .. }));
        let (store, files) = open_library(&dir, 64 << 20);
        let lib = store.library().unwrap();
        assert_eq!(test_access::header_run(lib), 2, "run 2 counted");
        let slot = store.index.read().unwrap()[&all[2].key].slot;
        assert_eq!(test_access::use_record(lib, slot), UseRecord { last_run: 2, runs_used: 2, ..UseRecord::default() });
        let other = store.index.read().unwrap()[&all[1].key].slot;
        assert_eq!(test_access::use_record(lib, other).last_run, 1, "unused since run 1");
        close(store, files);
    }

    /// Review of waves 0-2: a hit on a picked victim before the keys leave the map keeps it
    /// (the plan: used in this run, never dropped), with no tombstone.
    #[test]
    fn a_victim_hit_while_an_eviction_runs_is_kept() {
        let (_t, dir) = library_dir("lib-evict-race");
        let file = fake_file("G:\\data\\race.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let old = entries(&file, 6, 4096, 0);
        store_all(&store, &mut files, &old);
        close(store, files);
        let (store, mut files) = open_library(&dir, 64 << 20);
        let lib = store.library().unwrap();
        let e = library::evict_with(&store, lib, &mut files, false, u64::MAX, || {
            assert!(Wanted { key: old[0].key, file: &file }.get_from(&store).is_some());
        })
        .expect("evict");
        assert_eq!(e.entries, 5);
        assert!(store.index.read().unwrap().contains_key(&old[0].key));
        assert_eq!(test_access::thrash(lib), 0);
        close(store, files);
        let (store, files) = open_library(&dir, 64 << 20);
        assert!(Wanted { key: old[0].key, file: &file }.get_from(&store).is_some(), "no tombstone was written for it");
        assert!(Wanted { key: old[1].key, file: &file }.get_from(&store).is_none());
        close(store, files);
    }

    /// Review of waves 0-2 (the plan's A1-9): a first use takes no lock; the flush finds it.
    #[test]
    fn a_first_use_takes_no_lock_and_is_still_written() {
        let (_t, dir) = library_dir("lib-first-use");
        let file = fake_file("G:\\data\\first.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let old = entries(&file, 3, 1024, 0);
        store_all(&store, &mut files, &old);
        close(store, files);
        let (store, files) = open_library(&dir, 64 << 20);
        let lib = store.library().unwrap();
        assert!(Wanted { key: old[1].key, file: &file }.get_from(&store).is_some());
        assert_eq!(test_access::dirty_queued(lib), 0, "nothing pushed on the locked list");
        close(store, files);
        let (store, files) = open_library(&dir, 64 << 20);
        let lib = store.library().unwrap();
        let slot = store.index.read().unwrap()[&old[1].key].slot;
        assert_eq!(test_access::use_record(lib, slot), UseRecord { last_run: 2, runs_used: 2, ..UseRecord::default() });
        close(store, files);
    }

    /// Review of waves 0-2: the writer's minute and the end of the run write the status file
    /// one at a time, each whole.
    #[test]
    fn status_writes_never_meet() {
        let temp = TempDir::new("status-race");
        std::thread::scope(|s| {
            for t in 0..8 {
                let cache = &temp.0;
                s.spawn(move || {
                    for i in 0..40 {
                        let text = format!("version=1\nwriter={t}\nround={i}\nwritten=x\n");
                        assert!(test_access::put_status(cache, &text), "writer {t} round {i}");
                    }
                });
            }
        });
        let text = std::fs::read_to_string(temp.0.join(library::STATUS_FILE)).unwrap();
        assert!(text.starts_with("version=1\nwriter=") && text.ends_with("written=x\n") && text.lines().count() == 4, "{text}");
        assert!(!temp.0.join(format!("{}.tmp", library::STATUS_FILE)).exists());
    }

    /// Review of waves 0-2 (A1-hard's benchmark): data.bin is made sparse at its first punch,
    /// not at the start (a sparse file's cached reads cost more).
    #[test]
    fn data_bin_turns_sparse_only_at_the_first_punch() {
        let (_t, dir) = library_dir("lib-lazy-sparse");
        let file = fake_file("G:\\data\\lazy.pak");
        let (store, mut files) = open_library(&dir, 64 << 20);
        let old = entries(&file, 4, 256 << 10, 0);
        store_all(&store, &mut files, &old);
        assert!(!test_access::is_sparse(&files.data), "not sparse before anything is dropped");
        close(store, files);
        let (store, mut files) = open_library(&dir, 64 << 20);
        let lib = store.library().unwrap();
        assert!(!test_access::is_sparse(&files.data));
        let e = library::evict(&store, lib, &mut files, false, u64::MAX).expect("evict");
        eprintln!("lazy sparse: can={} punched={}", lib.sparse.load(Relaxed), e.punched);
        if lib.sparse.load(Relaxed) {
            assert!(test_access::is_sparse(&files.data) && e.punched > 0, "made sparse for the punch");
        }
        close(store, files);
        let (store, files) = open_library(&dir, 64 << 20);
        assert_eq!(test_access::is_sparse(&files.data), store.library().unwrap().sparse.load(Relaxed), "kept sparse");
        close(store, files);
    }

    /// The compaction's thread is lowered to background mode (CPU and I/O), here on a
    /// thread of the test's own.
    #[test]
    fn the_compaction_thread_is_lowered() {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_LOWEST};
        let (lowered, priority) = std::thread::spawn(|| {
            let lowered = library::lower_this_thread();
            // SAFETY: the calling thread's pseudo handle.
            (lowered, unsafe { GetThreadPriority(GetCurrentThread()) })
        })
        .join()
        .unwrap();
        eprintln!("compaction thread: {lowered:?}, GetThreadPriority={priority}");
        assert_eq!(lowered, library::Lowered::Background);
        assert!(priority <= THREAD_PRIORITY_LOWEST, "below normal after lowering: {priority}");
    }
}
