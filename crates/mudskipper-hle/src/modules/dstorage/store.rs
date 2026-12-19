//! The decoded-result store (`MUD_DSTORAGE_STORE=1`): the bytes a BCPack
//! request with a file source decoded to, kept across runs, so that the
//! same request again is a read of the store and a copy, with no inflate
//! and no BCPack decode. Ported from larp (cnf-amd 2026.12.05-amd-4.2,
//! `larp-hle/src/modules/dstorage/store.rs`, GPL-3.0-or-later); the
//! differences: off unless asked for, its own folder
//! (`%LOCALAPPDATA%\mudskipper\dstorage-store`), a cap set at each start
//! from the disk's free space (`MUD_DSTORAGE_STORE_GB`, [`auto_cap`]), a writer below normal priority, and a STORE
//! line in the recording (F2) every ten seconds instead of the debug report.
//!
//! An entry is keyed by what decides its bytes: the file as the title
//! opened it (its path, size and modification time), the source offset and
//! size, the size between the zlib and BCPack stages (with zlib), the
//! options' decoding bits and the destination size. A request from a
//! memory source is never served, and a decode that failed is never
//! stored.
//!
//! Two files: `data.bin`, records appended one after another (magic, path
//! length, key, path, decoded bytes), and `index.bin`, one fixed record per
//! entry (key, where its data record starts, its lengths, the decoded
//! bytes' CRC-32, the record's own CRC-32), written after the data record.
//! Both start with the store's identity: a magic and the BLAKE3 of the
//! store's format, the BCPack decoder's sources and tables, and this file;
//! another identity empties both. At the start the index is read whole: a
//! record whose CRC fails or that points past the data is ignored, a torn
//! record at the end and data no record names (a run killed while writing)
//! are cut off. A hit reads the record and checks its magic, key, path and
//! CRC before it is served; one that fails is dropped from the index and
//! decoded again.
//!
//! Entries are written by one thread from a queue of at most 256 MiB of
//! decoded bytes; a result that does not fit is not stored (counted). The
//! store stops taking entries at its cap.

use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::os::windows::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, OnceLock, RwLock};

use super::{BCPACK, MEMORY_SOURCE, Request, ZLIB};

/// `MUD_DSTORAGE_STORE=1`: keep decoded results across runs. Off: every
/// request is decoded, as before.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_DSTORAGE_STORE").is_ok_and(|v| v.trim() == "1"))
}

/// `MUD_DSTORAGE_STORE_CHECK=1`, diagnostics builds: a hit is decoded as
/// well and the two compared.
#[cfg(feature = "diagnostics")]
pub(super) fn check() -> bool {
    static CHECK: OnceLock<bool> = OnceLock::new();
    *CHECK.get_or_init(|| std::env::var("MUD_DSTORAGE_STORE_CHECK").is_ok_and(|v| v.trim() == "1"))
}

const MAGIC: &[u8; 16] = b"mud dstorage\0\0\0\0";
/// The layout of the two files, and what a key means.
const FORMAT: u32 = 1;
/// Magic and identity.
const HEADER: u64 = 48;
const KEY: usize = 48;
/// Key, data offset, path length, decoded length, decoded CRC, own CRC.
const INDEX_RECORD: usize = KEY + 8 + 4 + 4 + 4 + 4;
const RECORD_MAGIC: u32 = u32::from_le_bytes(*b"MDSR");
/// Magic, path length, key.
const RECORD_HEAD: usize = 4 + 4 + KEY;
/// Decoded bytes waiting for the writer.
const QUEUE_BYTES: u64 = 256 << 20;
/// The most the store's cap grows to by itself ([`auto_cap`]).
const MOST_CAP_GB: u64 = 32;
/// The cap where the disk's free space cannot be read.
const FALLBACK_CAP_GB: u64 = 8;
/// How often the STORE line is written while recording.
const LINE_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;

/// Not opened yet, being read, serving, or failed to open (nothing served
/// or stored).
const OFF: u8 = 0;
const LOADING: u8 = 1;
const READY: u8 = 2;
const FAILED: u8 = 3;
static STATE: AtomicU8 = AtomicU8::new(OFF);
/// Cleared when a write fails: nothing more is stored.
static WRITING: AtomicBool = AtomicBool::new(true);
static FULL: AtomicBool = AtomicBool::new(false);
static PENDING: AtomicU64 = AtomicU64::new(0);

// Counts since the last STORE line (the last two are the store's size).
static HITS: AtomicU64 = AtomicU64::new(0);
static HIT_BYTES: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static BAD: AtomicU64 = AtomicU64::new(0);
static UNREADY: AtomicU64 = AtomicU64::new(0);
static STORED: AtomicU64 = AtomicU64::new(0);
static STORED_BYTES: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static OVER_CAP: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "diagnostics")]
static CHECKED: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "diagnostics")]
static DIFFERENT: AtomicU64 = AtomicU64::new(0);
static ENTRIES: AtomicU64 = AtomicU64::new(0);
static DATA_END: AtomicU64 = AtomicU64::new(0);

struct Store {
    data: PathBuf,
    cap: u64,
    /// By the hash of the key: where the entry's data record is.
    index: RwLock<HashMap<u64, Loc>>,
    queue: Mutex<VecDeque<Entry>>,
    wake: Condvar,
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
        (RECORD_HEAD + self.path_len as usize + self.len as usize) as u64
    }
}

struct Entry {
    key: Key,
    path: Box<str>,
    bytes: Kept,
}

static STORE: OnceLock<Store> = OnceLock::new();

/// Opens the store, once, if it is asked for (the first file the title
/// opens calls this). It is read on a thread of its own; until it is,
/// nothing is served.
pub(super) fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        if !on() {
            return;
        }
        let Some(dir) = mudskipper_core::config::user_dir().map(|d| d.join("dstorage-store")) else {
            tracing::warn!("dstorage store: no user folder; nothing is stored or served");
            return;
        };
        if let Err(error) = std::fs::create_dir_all(&dir) {
            tracing::warn!(dir = %dir.display(), %error, "dstorage store: no folder; nothing is stored or served");
            return;
        }
        open(dir.clone(), cap(&dir));
    });
}

/// The most the store holds: `MUD_DSTORAGE_STORE_GB` where it is a number
/// of GB; unset (or `auto`), set anew at each start from the disk's free
/// space ([`auto_cap`]).
fn cap(dir: &Path) -> u64 {
    if let Some(gb) = std::env::var("MUD_DSTORAGE_STORE_GB").ok().and_then(|v| v.trim().parse::<u64>().ok()) {
        return gb.min(1 << 20) << 30;
    }
    let used = ["data.bin", "index.bin"].iter().filter_map(|f| std::fs::metadata(dir.join(f)).ok()).map(|m| m.len()).sum();
    let cap = match free_bytes(dir) {
        Some(free) => auto_cap(free, used),
        None => auto_cap_without_free(used),
    };
    tracing::info!(
        cap_gb = format!("{:.1}", cap as f64 / (1u64 << 30) as f64),
        used_gb = format!("{:.2}", used as f64 / (1u64 << 30) as f64),
        "dstorage store: its cap this run, from the disk's free space (MUD_DSTORAGE_STORE_GB to fix it)"
    );
    cap
}

/// The cap for a disk with `free` bytes free and a store of `used` bytes:
/// a tenth of what the store could have (the free space and its own
/// files), at most 32 GB, and never below what it holds already (it is
/// never cut: an entry past the cap would be lost, and the files are only
/// ever appended to). A disk filling up stops the store growing; one with
/// room again lets it grow at the next start.
fn auto_cap(free: u64, used: u64) -> u64 {
    ((free + used) / 10).min(MOST_CAP_GB << 30).max(used)
}

/// The cap where the free space cannot be read: 8 GB, or what the store
/// holds already.
fn auto_cap_without_free(used: u64) -> u64 {
    (FALLBACK_CAP_GB << 30).max(used)
}

/// The bytes free to this user on the disk of `dir`.
fn free_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free = 0u64;
    // SAFETY: a NUL-terminated path and an out-parameter of ours; the
    // others may be null.
    let done = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    (done != 0).then_some(free)
}

fn open(dir: PathBuf, cap: u64) {
    let store = Store {
        data: dir.join("data.bin"),
        cap,
        index: RwLock::new(HashMap::new()),
        queue: Mutex::new(VecDeque::new()),
        wake: Condvar::new(),
    };
    if STORE.set(store).is_err() {
        return;
    }
    STATE.store(LOADING, Relaxed);
    let started = std::thread::Builder::new().name("dstorage store".into()).spawn(move || {
        below_normal();
        let Some(store) = STORE.get() else { return };
        match load(store, &dir) {
            Ok(files) => {
                STATE.store(READY, Relaxed);
                write(store, files);
            }
            Err(error) => {
                STATE.store(FAILED, Relaxed);
                tracing::warn!(dir = %dir.display(), %error, "dstorage store: cannot be opened; nothing is stored or served");
            }
        }
    });
    if started.is_err() {
        STATE.store(FAILED, Relaxed);
    }
}

/// The writer runs below normal priority: it must not take time from the
/// game's threads or ours.
fn below_normal() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    // SAFETY: the pseudo handle of this thread.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

/// The store's identity: its format, the decoder (its sources and tables)
/// and this file, which fix an entry's bytes. A change to what a key means
/// or to the stages before the decoder raises [`FORMAT`].
fn identity() -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&FORMAT.to_le_bytes());
    for part in mudskipper_formats::bcpack::IDENTITY.iter().chain([&include_bytes!("store.rs")[..]].iter()) {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    // A decoder switch away from its default changes what the decoder
    // writes (`MUD_BC7_ROTATION_ANY_MODE`): another store, so that entries
    // decoded the other way are not served.
    let switches = mudskipper_formats::bcpack::switches();
    if switches != 0 {
        hash.update(&[0xb7, switches]);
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
            cap_gb = store.cap >> 30,
            "dstorage store: new (another decoder, format or none before)"
        );
        DATA_END.store(HEADER, Relaxed);
        return Ok(Files { data, index, data_end: HEADER, index_end: HEADER });
    }
    let data_len = data.metadata()?.len();
    let index_len = index.metadata()?.len();
    let whole = (index_len - HEADER) as usize / INDEX_RECORD;
    let mut records = vec![0u8; whole * INDEX_RECORD];
    read_all_at(&index, &mut records, HEADER)?;
    let mut map = HashMap::with_capacity(whole);
    let (mut data_end, mut bad) = (HEADER, 0u64);
    for record in records.chunks_exact(INDEX_RECORD) {
        let word = |at: usize| u32::from_le_bytes(record[at..at + 4].try_into().unwrap_or_default());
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
        // A later record of a key (one stored again after a bad read) wins.
        map.insert(key.hash(), loc);
        data_end = data_end.max(loc.offset + loc.record_len());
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
    tracing::info!(
        dir = %dir.display(),
        entries = map.len(),
        mb = data_end >> 20,
        cap_gb = store.cap >> 30,
        bad_records = bad,
        torn_index_bytes = index_len - index_end,
        unindexed_data_bytes = data_len - data_end,
        "dstorage store: read"
    );
    *store.index.write().unwrap_or_else(|e| e.into_inner()) = map;
    Ok(Files { data, index, data_end, index_end })
}

/// The writer: appends each queued entry not already stored, data record
/// first, then its index record, then makes it visible. Every ten seconds
/// it writes the STORE line into the recording, if one is being made.
fn write(store: &Store, mut files: Files) {
    let mut said = std::time::Instant::now();
    loop {
        let entry = {
            let mut queue = store.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if said.elapsed() >= LINE_EVERY {
                    said = std::time::Instant::now();
                    line();
                }
                match queue.pop_front() {
                    Some(entry) => break entry,
                    None => {
                        queue = store.wake.wait_timeout(queue, LINE_EVERY).unwrap_or_else(|e| e.into_inner()).0;
                    }
                }
            }
        };
        let hash = entry.key.hash();
        if store.index.read().unwrap_or_else(|e| e.into_inner()).contains_key(&hash) {
            continue;
        }
        let bytes = &entry.bytes.0;
        let loc = Loc {
            offset: files.data_end,
            path_len: entry.path.len() as u32,
            len: bytes.len() as u32,
            crc: zlib_rs::crc32::crc32(0, bytes),
        };
        if files.data_end + loc.record_len() > store.cap {
            if !FULL.swap(true, Relaxed) {
                tracing::info!(cap_gb = store.cap >> 30, "dstorage store: full (MUD_DSTORAGE_STORE_GB); nothing more is stored");
            }
            OVER_CAP.fetch_add(1, Relaxed);
            continue;
        }
        let mut head = Vec::with_capacity(RECORD_HEAD + entry.path.len());
        head.extend_from_slice(&RECORD_MAGIC.to_le_bytes());
        head.extend_from_slice(&loc.path_len.to_le_bytes());
        head.extend_from_slice(&entry.key.0);
        head.extend_from_slice(entry.path.as_bytes());
        let mut record = Vec::with_capacity(INDEX_RECORD);
        record.extend_from_slice(&entry.key.0);
        record.extend_from_slice(&loc.offset.to_le_bytes());
        for word in [loc.path_len, loc.len, loc.crc] {
            record.extend_from_slice(&word.to_le_bytes());
        }
        record.extend_from_slice(&zlib_rs::crc32::crc32(0, &record).to_le_bytes());
        let written = write_all_at(&files.data, &head, loc.offset)
            .and_then(|()| write_all_at(&files.data, bytes, loc.offset + head.len() as u64))
            .and_then(|()| write_all_at(&files.index, &record, files.index_end));
        if let Err(error) = written {
            WRITING.store(false, Relaxed);
            tracing::warn!(%error, "dstorage store: a write failed; nothing more is stored in this run");
            store.queue.lock().unwrap_or_else(|e| e.into_inner()).clear();
            continue;
        }
        files.data_end += loc.record_len();
        files.index_end += INDEX_RECORD as u64;
        let entries = {
            let mut index = store.index.write().unwrap_or_else(|e| e.into_inner());
            index.insert(hash, loc);
            index.len()
        };
        STORED.fetch_add(1, Relaxed);
        STORED_BYTES.fetch_add(u64::from(loc.len), Relaxed);
        ENTRIES.store(entries as u64, Relaxed);
        DATA_END.store(files.data_end, Relaxed);
    }
}

/// The STORE line of the recording: the counts since the line before.
fn line() {
    let take = |a: &AtomicU64| a.swap(0, Relaxed);
    let state = match STATE.load(Relaxed) {
        READY if FULL.load(Relaxed) => "full",
        READY if !WRITING.load(Relaxed) => "on, not writing",
        READY => "on",
        LOADING => "being read",
        _ => "failed",
    };
    let mb = |b: u64| b as f64 / 1e6;
    #[cfg(feature = "diagnostics")]
    let checked = format!(", checked {}, different {}", take(&CHECKED), take(&DIFFERENT));
    #[cfg(not(feature = "diagnostics"))]
    let checked = String::new();
    mudskipper_gpu::overlay::recording_line(&format!(
        "STORE ({state}): served {} ({:.1} MB), not found {}, bad {}, not read yet {}; stored {} ({:.1} MB), \
         not stored: queue full {}, over the cap {}; holds {} entries, {:.2} GB{checked}",
        take(&HITS),
        mb(take(&HIT_BYTES)),
        take(&MISSES),
        take(&BAD),
        take(&UNREADY),
        take(&STORED),
        mb(take(&STORED_BYTES)),
        take(&DROPPED),
        take(&OVER_CAP),
        ENTRIES.load(Relaxed),
        DATA_END.load(Relaxed) as f64 / 1e9,
    ));
}

/// A file the title opened, as the store tells it apart: its path as the
/// title gave it (lower case), its size and its modification time. A file
/// an add-on data pack serves in the game's place (2026-12-19) has the
/// pack's file's own path added (`<title path>|addon=<host path>`), so its
/// decoded results never meet the game's file's, whatever their sizes and
/// times; the game's own files keep their names and their stored results.
pub(super) struct FileId {
    path: Box<str>,
    path_hash: u64,
    size: u64,
    time: u64,
}

impl FileId {
    /// `None` while the store is off. `addon`: the host file a pack serves
    /// for `path`, if one does.
    pub(super) fn of(path: &str, addon: Option<&str>, file: &std::fs::File) -> Option<FileId> {
        if !on() {
            return None;
        }
        let meta = file.metadata().ok()?;
        let path: Box<str> = name_of(path, addon).into();
        Some(FileId { path_hash: fnv(path.as_bytes()), path, size: meta.file_size(), time: meta.last_write_time() })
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

impl Key {
    fn of(file: &FileId, request: &Request) -> Key {
        let mut key = [0u8; KEY];
        let decoding = request.options & (ZLIB | BCPACK);
        let intermediate = if decoding & ZLIB != 0 { request.intermediate_size } else { 0 };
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

    fn hash(&self) -> u64 {
        fnv(&self.0)
    }
}

/// A request the store could serve or keep.
pub(super) struct Wanted<'a> {
    key: Key,
    file: &'a FileId,
}

/// The store's interest in a request: a BCPack request (with or without
/// zlib) from a file the store can tell apart, while the store is open.
/// zlib alone is not stored: its inflate is a small part of the requests'
/// time, and a hit would read more bytes than the source it saves.
pub(super) fn wanted<'a>(request: &Request, file: Option<&'a FileId>) -> Option<Wanted<'a>> {
    if request.options & BCPACK == 0 || request.options & MEMORY_SOURCE != 0 {
        return None;
    }
    match STATE.load(Relaxed) {
        LOADING | READY => {}
        _ => return None,
    }
    let file = file?;
    Some(Wanted { key: Key::of(file, request), file })
}

/// A stored result read back: the data record, the decoded bytes at its end.
pub(super) struct Stored {
    record: Vec<u8>,
    start: usize,
}

impl Stored {
    pub(super) fn bytes(&self) -> &[u8] {
        &self.record[self.start..]
    }
}

/// Why a stored result was not served: this thread has no handle on the
/// data file, or the record did not check (dropped from the index).
enum Unread {
    NoReader,
    Bad,
}

/// Decoded bytes held for the writer; their room in its queue is given
/// back when they are dropped.
pub(super) struct Kept(Vec<u8>);

impl Drop for Kept {
    fn drop(&mut self) {
        PENDING.fetch_sub(self.0.len() as u64, Relaxed);
    }
}

impl Wanted<'_> {
    /// The stored result, checked, if there is one.
    pub(super) fn get(&self) -> Option<Stored> {
        if STATE.load(Relaxed) != READY {
            UNREADY.fetch_add(1, Relaxed);
            return None;
        }
        let store = STORE.get()?;
        let hash = self.key.hash();
        let Some(loc) = store.index.read().unwrap_or_else(|e| e.into_inner()).get(&hash).copied() else {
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
                if index.get(&hash) == Some(&loc) {
                    index.remove(&hash);
                }
                None
            }
        }
    }

    /// Reads and checks the record at `loc`, through this thread's own
    /// handle on the data file.
    fn read(&self, store: &Store, loc: Loc) -> Result<Stored, Unread> {
        thread_local! {
            static READER: std::cell::OnceCell<Option<std::fs::File>> = const { std::cell::OnceCell::new() };
        }
        let mut record = vec![0u8; loc.record_len() as usize];
        let read = READER.with(|reader| {
            let file = reader.get_or_init(|| {
                OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(&store.data).ok()
            });
            file.as_ref().map(|f| read_all_at(f, &mut record, loc.offset).is_ok())
        });
        let Some(read) = read else {
            return Err(Unread::NoReader);
        };
        let start = RECORD_HEAD + loc.path_len as usize;
        let ok = read
            && record[..4] == RECORD_MAGIC.to_le_bytes()
            && record[4..8] == loc.path_len.to_le_bytes()
            && record[8..RECORD_HEAD] == self.key.0
            && record[RECORD_HEAD..start] == *self.file.path.as_bytes()
            && zlib_rs::crc32::crc32(0, &record[start..]) == loc.crc;
        if ok { Ok(Stored { record, start }) } else { Err(Unread::Bad) }
    }

    /// A copy of `bytes` for the writer, if its queue has room for them.
    pub(super) fn keep(&self, bytes: &[u8]) -> Option<Kept> {
        if !WRITING.load(Relaxed) || STATE.load(Relaxed) == FAILED {
            return None;
        }
        if FULL.load(Relaxed) {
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
    pub(super) fn put(self, bytes: Kept) {
        let Some(store) = STORE.get() else { return };
        let entry = Entry { key: self.key, path: self.file.path.clone(), bytes };
        store.queue.lock().unwrap_or_else(|e| e.into_inner()).push_back(entry);
        store.wake.notify_one();
    }

    /// The check's result: the stored bytes against a decode of the same
    /// request (`None`: the decode failed). The first mismatches are said.
    #[cfg(feature = "diagnostics")]
    pub(super) fn checked(&self, request: &Request, stored: &[u8], decoded: Option<&[u8]>) {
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

#[cfg(test)]
mod tests {
    /// A pack's file has a name (and so keys) of its own, whatever its size
    /// and time; the game's own file keeps the name it always had.
    #[test]
    fn a_file_a_pack_serves_never_shares_the_game_files_name() {
        let stock = super::name_of(r"G:\Data\Packs.rpf", None);
        let a = super::name_of(r"G:\Data\Packs.rpf", Some(r"C:\U\addons\a\data\packs.rpf"));
        let b = super::name_of(r"G:\Data\Packs.rpf", Some(r"C:\U\addons\b\data\packs.rpf"));
        assert_eq!(stock, r"g:\data\packs.rpf");
        assert!(stock != a && a != b && stock != b);
        assert!(super::fnv(stock.as_bytes()) != super::fnv(a.as_bytes()));
    }

    /// The cap: a tenth of the free space and the store's own, at most
    /// 32 GB, never below what the store holds.
    #[test]
    fn the_cap_follows_the_free_space_and_never_cuts_the_store() {
        const GB: u64 = 1 << 30;
        use super::{auto_cap, auto_cap_without_free};
        // Room: a tenth, up to 32 GB.
        assert_eq!(auto_cap(100 * GB, 0), 10 * GB);
        assert_eq!(auto_cap(80 * GB, 0), 8 * GB);
        assert_eq!(auto_cap(1000 * GB, 0), 32 * GB);
        // The store's own files count as room it may keep.
        assert_eq!(auto_cap(90 * GB, 10 * GB), 10 * GB);
        // A disk filling up: the cap shrinks, but never below the store.
        assert_eq!(auto_cap(5 * GB, 6 * GB), 6 * GB);
        assert_eq!(auto_cap(0, 3 * GB), 3 * GB);
        // A store over 32 GB (an older fixed cap) is kept as it is.
        assert_eq!(auto_cap(1000 * GB, 40 * GB), 40 * GB);
        // Free space unknown: 8 GB, or the store.
        assert_eq!(auto_cap_without_free(0), 8 * GB);
        assert_eq!(auto_cap_without_free(12 * GB), 12 * GB);
    }

    use super::*;

    fn request(options: u64, offset: u64) -> Request {
        Request {
            options,
            destination: std::ptr::null_mut(),
            page_offset: 0,
            destination_size: 4096,
            source: std::ptr::null(),
            offset,
            source_size: 1000,
            intermediate_size: 2000,
            tag: 0,
            name: std::ptr::null(),
        }
    }

    fn file(path: &str, time: u64) -> FileId {
        let path: Box<str> = path.to_lowercase().into();
        FileId { path_hash: fnv(path.as_bytes()), path, size: 1 << 20, time }
    }

    #[test]
    fn a_key_changes_with_what_decides_the_bytes() {
        let a = file("D:\\Pack.bin", 7);
        let base = Key::of(&a, &request(ZLIB | (7 << 1), 64));
        assert!(base == Key::of(&file("d:\\pack.BIN", 7), &request(ZLIB | (7 << 1), 64)), "the path's case does not count");
        assert!(base != Key::of(&a, &request(ZLIB | (7 << 1), 128)), "offset");
        assert!(base != Key::of(&a, &request(7 << 1, 64)), "zlib");
        assert!(base != Key::of(&a, &request(ZLIB | (3 << 1), 64)), "BC format");
        assert!(base != Key::of(&file("D:\\Pack.bin", 8), &request(ZLIB | (7 << 1), 64)), "the file's time");
        // Bits that do not decide the bytes (the destination kind) do not count.
        let paged = Key::of(&a, &request(ZLIB | (7 << 1) | super::super::PAGE_DESTINATION, 64));
        assert!(base == paged);
    }

    #[test]
    fn the_identity_covers_the_decoder() {
        assert_eq!(identity(), identity());
        assert!(mudskipper_formats::bcpack::IDENTITY.iter().all(|part| !part.is_empty()));
    }

    #[test]
    fn records_written_are_read_back_and_a_torn_end_is_cut() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            data: dir.path().join("data.bin"),
            cap: 1 << 30,
            index: RwLock::new(HashMap::new()),
            queue: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
        };
        let mut files = load(&store, dir.path()).unwrap();
        assert_eq!(files.data_end, HEADER);
        // One record as the writer makes it.
        let f = file("d:\\a.bin", 1);
        let key = Key::of(&f, &request(7 << 1, 0));
        let bytes = vec![5u8; 300];
        let loc = Loc { offset: files.data_end, path_len: f.path.len() as u32, len: 300, crc: zlib_rs::crc32::crc32(0, &bytes) };
        let mut head = Vec::new();
        head.extend_from_slice(&RECORD_MAGIC.to_le_bytes());
        head.extend_from_slice(&loc.path_len.to_le_bytes());
        head.extend_from_slice(&key.0);
        head.extend_from_slice(f.path.as_bytes());
        let mut record = Vec::new();
        record.extend_from_slice(&key.0);
        record.extend_from_slice(&loc.offset.to_le_bytes());
        for word in [loc.path_len, loc.len, loc.crc] {
            record.extend_from_slice(&word.to_le_bytes());
        }
        record.extend_from_slice(&zlib_rs::crc32::crc32(0, &record).to_le_bytes());
        write_all_at(&files.data, &head, loc.offset).unwrap();
        write_all_at(&files.data, &bytes, loc.offset + head.len() as u64).unwrap();
        write_all_at(&files.index, &record, files.index_end).unwrap();
        // A torn index record after it, and data nothing names.
        write_all_at(&files.index, &[1, 2, 3], files.index_end + INDEX_RECORD as u64).unwrap();
        write_all_at(&files.data, &[9; 50], loc.offset + loc.record_len()).unwrap();
        files.data_end += loc.record_len();
        drop(files);
        let files = load(&store, dir.path()).unwrap();
        assert_eq!(files.data_end, HEADER + loc.record_len());
        assert_eq!(files.index_end, HEADER + INDEX_RECORD as u64);
        assert!(store.index.read().unwrap().get(&key.hash()) == Some(&loc));
        let wanted = Wanted { key, file: &f };
        let read = wanted.read(&store, loc).ok().unwrap();
        assert_eq!(read.bytes(), &bytes[..]);
        // Another path under the same key does not check.
        let other = file("d:\\b.bin", 1);
        assert!(Wanted { key, file: &other }.read(&store, loc).is_err());
    }
}
