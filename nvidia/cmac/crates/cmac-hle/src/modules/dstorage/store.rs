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

struct Store {
    data: PathBuf,
    cap: u64,
    /// The plain zlib records' own cap ([`DEFAULT_ZLIB_CAP_MB`]).
    zlib_cap: u64,
    /// By the exact 48-byte request key: where the entry's data record is.
    index: RwLock<IndexMap>,
    queue: Mutex<VecDeque<Entry>>,
    wake: Condvar,
}

impl Store {
    fn new(dir: &Path, cap: u64) -> Self {
        Self {
            data: dir.join("data.bin"),
            cap,
            zlib_cap: DEFAULT_ZLIB_CAP_MB << 20,
            index: RwLock::new(IndexMap::default()),
            queue: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Loc {
    offset: u64,
    path_len: u32,
    len: u32,
    crc: u32,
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
pub(crate) fn open(dir: PathBuf) {
    let cap = parse_cap_bytes(std::env::var("CMAC_DSTORAGE_CACHE_GB").ok().as_deref());
    let mut store = Store::new(&dir, cap);
    store.zlib_cap = parse_zlib_cap_bytes(std::env::var("CMAC_DSTORAGE_ZLIB_CAP_MB").ok().as_deref());
    if STORE.set(store).is_err() {
        return;
    }
    tracing::info!(
        plain_zlib = ?zlib_store(),
        yields_to_reads = super::policy().store_yield,
        "dstorage store: plain zlib results (CMAC_DSTORAGE_STORE_ZLIB: 0 off, unset read only, 1 written too); \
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

/// Opens the two files (emptied if another identity made them) and reads
/// the index.
fn load(store: &Store, dir: &Path) -> std::io::Result<Files> {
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
    let mut header = [0u8; HEADER as usize];
    header[..16].copy_from_slice(MAGIC);
    header[16..].copy_from_slice(&identity());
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
        tracing::info!(
            dir = %dir.display(),
            emptied_mb = had >> 20,
            "dstorage store: new (another decoder, format or none before)"
        );
        return Ok(Files {
            data,
            index,
            data_end: HEADER,
            index_end: HEADER,
        });
    }
    let data_len = data.metadata()?.len();
    let index_len = index.metadata()?.len();
    let whole = (index_len - HEADER) as usize / INDEX_RECORD;
    let mut map = IndexMap::with_capacity_and_hasher(whole, Default::default());
    let (mut data_end, mut bad) = (HEADER, 0u64);
    let mut zlib_bytes = 0u64;
    let mut chunk = vec![0u8; INDEX_CHUNK_RECORDS.min(whole.max(1)) * INDEX_RECORD];
    let mut remaining = whole;
    let mut at = HEADER;
    while remaining > 0 {
        let take = remaining.min(INDEX_CHUNK_RECORDS);
        let bytes = take * INDEX_RECORD;
        read_all_at(&index, &mut chunk[..bytes], at)?;
        for record in chunk[..bytes].chunks_exact(INDEX_RECORD) {
            let word = |off: usize| u32::from_le_bytes(record[off..off + 4].try_into().unwrap_or_default());
            let own = word(INDEX_RECORD - 4);
            let loc = Loc {
                offset: u64::from_le_bytes(record[KEY..KEY + 8].try_into().unwrap_or_default()),
                path_len: word(KEY + 8),
                len: word(KEY + 12),
                crc: word(KEY + 16),
            };
            if zlib_rs::crc32::crc32(0, &record[..INDEX_RECORD - 4]) != own
                || loc.offset < HEADER
                || loc.offset.saturating_add(loc.record_len()) > data_len
            {
                bad += 1;
                continue;
            }
            let key = Key(record[..KEY].try_into().unwrap_or([0; KEY]));
            if key.plain_zlib() {
                zlib_bytes = zlib_bytes.saturating_add(loc.record_len());
            }
            // A later record of a key (one stored again after a bad read) wins.
            map.insert(key, loc);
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
        torn_index_bytes = index_len - index_end,
        unindexed_data_bytes = data_len - data_end,
        "dstorage store: read"
    );
    *store.index.write().unwrap_or_else(|e| e.into_inner()) = map;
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
        };
        // Each kind under its own cap: plain zlib under `zlib_cap`, BCPack (the
        // rest of the data) under `cap` (vodka 0.8.1, 2475487).
        let plain_zlib = entry.key.plain_zlib();
        if plain_zlib {
            if zlib_bytes.saturating_add(loc.record_len()) > store.zlib_cap {
                outcomes.push(WriteOutcome::OverZlibCap);
                continue;
            }
        } else if next_end.saturating_sub(zlib_bytes).saturating_add(loc.record_len()) > store.cap {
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
        let mut record = [0u8; INDEX_RECORD];
        record[..KEY].copy_from_slice(&entry.key.0);
        record[KEY..KEY + 8].copy_from_slice(&loc.offset.to_le_bytes());
        record[KEY + 8..KEY + 12].copy_from_slice(&loc.path_len.to_le_bytes());
        record[KEY + 12..KEY + 16].copy_from_slice(&loc.len.to_le_bytes());
        record[KEY + 16..KEY + 20].copy_from_slice(&loc.crc.to_le_bytes());
        let own = zlib_rs::crc32::crc32(0, &record[..INDEX_RECORD - 4]);
        record[INDEX_RECORD - 4..].copy_from_slice(&own.to_le_bytes());
        index_buf.extend_from_slice(&record);
        next_end += loc.record_len();
        if plain_zlib {
            zlib_bytes += loc.record_len();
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
    let entries = {
        let mut index = store.index.write().unwrap_or_else(|e| e.into_inner());
        index.extend(committed);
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
    loop {
        {
            let mut queue = store.queue.lock().unwrap_or_else(|e| e.into_inner());
            let mut held = !super::policy().store_yield;
            loop {
                if !WRITING.load(Acquire) {
                    queue.clear();
                    return;
                }
                if queue.is_empty() {
                    queue = store.wake.wait(queue).unwrap_or_else(|e| e.into_inner());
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
        outcomes.clear();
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
                        tracing::debug!(
                            cap_gb = store.cap >> 30,
                            "dstorage store: full (CMAC_DSTORAGE_CACHE_GB); nothing more is stored"
                        );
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

/// What decides a request's decoded bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key([u8; KEY]);

impl Hash for Key {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        for chunk in self.0.chunks_exact(8) {
            state.write_u64(u64::from_le_bytes(chunk.try_into().unwrap_or_default()));
        }
    }
}

impl Key {
    /// A plain zlib entry's key: its last word holds only ZLIB (vodka 0.8.1).
    fn plain_zlib(&self) -> bool {
        u32::from_le_bytes(self.0[44..48].try_into().unwrap_or_default()) == ZLIB as u32
    }

    fn of(file: &FileId, request: &Request) -> Key {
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
/// from the index).
enum Unread {
    NoReader,
    Bad,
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
        let Some(loc) = store.index.read().unwrap_or_else(|e| e.into_inner()).get(&self.key).copied() else {
            MISSES.fetch_add(1, Relaxed);
            return None;
        };
        match self.read(store, loc) {
            Ok(stored) => {
                HITS.fetch_add(1, Relaxed);
                HIT_BYTES.fetch_add(u64::from(loc.len), Relaxed);
                Some(stored)
            }
            Err(Unread::NoReader) => {
                UNREADY.fetch_add(1, Relaxed);
                None
            }
            Err(Unread::Bad) => {
                BAD.fetch_add(1, Relaxed);
                let mut index = store.index.write().unwrap_or_else(|e| e.into_inner());
                if index.get(&self.key) == Some(&loc) {
                    index.remove(&self.key);
                }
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
        let start = RECORD_HEAD + loc.path_len as usize;
        let slice = &record[..];
        let ok = slice[..4] == RECORD_MAGIC.to_le_bytes()
            && slice[4..8] == loc.path_len.to_le_bytes()
            && slice[8..RECORD_HEAD] == self.key.0
            && slice[RECORD_HEAD..start] == *self.file.path.as_bytes()
            && zlib_rs::crc32::crc32(0, &slice[start..]) == loc.crc;
        if ok {
            Ok(Stored { record, start })
        } else {
            Err(Unread::Bad)
        }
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
    pub(crate) writing: bool,
}

pub(crate) fn snap() -> StoreSnap {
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
        writing: WRITING.load(Acquire),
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
}
