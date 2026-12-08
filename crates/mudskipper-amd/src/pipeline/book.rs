//! What makes host pipelines quick from the second run on (stage 7 of the
//! 2026-12-08 rebuild), kept in `pipelines-amd` beside the shader cache:
//!
//! - **The drawn book** (`drawn.txt`, `MUD_PIPELINE_DRAWN`, on): the keys
//!   of the title pipelines draws and dispatches used, this run and every
//!   earlier one. The title creates some 84,000 pipelines while it loads
//!   and draws with a few thousand; at creation, those in the book go to
//!   the workers (the warm-up), the rest are made by the first draw that
//!   needs one. Making all of them in the running title ended it inside
//!   AMD's compiler in the old engine (`MUD_EARLY_ALL=1` still asks for
//!   it, as there). A key is known at creation: the shaders' hashes and
//!   the graphics state.
//! - **Pipeline files** (`blobs/`, `MUD_PIPELINE_FILES`, on): each host
//!   pipeline's compiled form (`GetCachedBlob`), one file each, named by a
//!   hash of everything its description holds, created from those bytes
//!   the next time (`CachedPSO`). One file per pipeline, never a mapped
//!   library: the old engine's mapped library read as zeros after a save,
//!   and AMD's driver, handed a pipeline of zeros, removed the device.
//! - **The AMD guard**: a file carries the card's vendor and device ids,
//!   the driver's version, its length and a BLAKE3 of its bytes; one that
//!   does not match in every way is deleted and never handed to the
//!   driver. One the driver refuses anyway is deleted too, and the
//!   pipeline compiled and written again.
//!
//! Draws never drop for a pipeline being made: they wait for it (counted,
//! with the time, before and after the warm-up). "Warm": nothing from the
//! book is left to make and none was asked for in the last 300 presents.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use windows::Win32::Graphics::Direct3D12::{D3D12_CACHED_PIPELINE_STATE, ID3D12PipelineState};

/// The folder beside the shader cache's.
const FOLDER: &str = "pipelines-amd";
const DRAWN_FILE: &str = "drawn.txt";
const BLOBS: &str = "blobs";
/// The most keys the book holds.
const DRAWN_MAX: usize = 100_000;
/// The most bytes waiting to be written: beyond them a file is not kept
/// (a later run makes it again).
const QUEUED_MAX: u64 = 256 << 20;
/// Presents between saves of the book (when it changed).
const SAVE_EVERY: u64 = 600;
/// Presents without a booked pipeline asked for before the engine is warm.
const WARM_AFTER: u64 = 300;

/// The title pipeline key: 16 bytes of BLAKE3.
pub(crate) type Key = [u8; 16];

fn switch(name: &str, default: bool) -> bool {
    match std::env::var_os(name) {
        Some(v) if v == "0" => false,
        Some(v) if v == "1" => true,
        _ => default,
    }
}

fn drawn_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| switch("MUD_PIPELINE_DRAWN", true))
}

fn files_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| switch("MUD_PIPELINE_FILES", true))
}

fn early_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| switch("MUD_EARLY_ALL", false))
}

/// The folder, once the cache folder is known.
fn folder() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| crate::shader_cache::folder().map(|d| d.with_file_name(FOLDER))).as_deref()
}

/// How many workers make pipelines: `asked` (`MUD_PIPELINE_WORKERS`, 1 to
/// 64, the old engine's switch: the launcher asks 4 on small cards), else
/// two thirds of the logical processors, 2 to 16, as the old engine.
fn worker_count(asked: Option<usize>, processors: usize) -> usize {
    asked.map_or((processors * 2 / 3).clamp(2, 16), |n| n.clamp(1, 64))
}

pub(crate) fn workers() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        let n = worker_count(
            std::env::var("MUD_PIPELINE_WORKERS").ok().and_then(|v| v.trim().parse().ok()),
            std::thread::available_parallelism().map_or(2, |n| n.get()),
        );
        tracing::info!(workers = n, "pipeline workers (the new AMD engine)");
        n
    })
}

// ------------------------------------------------------------ counters

/// Booked pipelines handed to the workers, and those made.
static QUEUED: AtomicU64 = AtomicU64::new(0);
static EARLY_MADE: AtomicU64 = AtomicU64::new(0);
/// Keys in the book when it was read.
static LISTED: AtomicU64 = AtomicU64::new(0);
/// Files: created from, refused by the driver, refused by the guard,
/// written, not written.
static FROM_FILE: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
static GUARDED: AtomicU64 = AtomicU64::new(0);
static WRITTEN: AtomicU64 = AtomicU64::new(0);
static NOT_WRITTEN: AtomicU64 = AtomicU64::new(0);
static WRITING: AtomicU64 = AtomicU64::new(0);
/// Pipelines compiled, and from files: count, microseconds, the longest.
static COMPILED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static LOADED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Draws that waited for their pipeline, before and after the warm-up.
static WAITS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static WAITS_WARM: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

static PRESENTS: AtomicU64 = AtomicU64::new(0);
static LAST_ASKED: AtomicU64 = AtomicU64::new(0);
/// The present the engine became warm at (0: not yet).
static WARM_AT: AtomicU64 = AtomicU64::new(0);

fn add(to: &[AtomicU64; 3], took: Duration) {
    let us = took.as_micros() as u64;
    to[0].fetch_add(1, Relaxed);
    to[1].fetch_add(us, Relaxed);
    to[2].fetch_max(us, Relaxed);
}

fn warm() -> bool {
    WARM_AT.load(Relaxed) != 0
}

/// A booked pipeline went to the workers.
pub(crate) fn queued() {
    QUEUED.fetch_add(1, Relaxed);
    LAST_ASKED.store(PRESENTS.load(Relaxed), Relaxed);
}

/// A worker made a booked pipeline.
pub(crate) fn early_made() {
    EARLY_MADE.fetch_add(1, Relaxed);
}

/// A draw or dispatch waited `took` for its pipeline.
pub(crate) fn waited(took: Duration) {
    add(if warm() { &WAITS_WARM } else { &WAITS }, took);
}

// ------------------------------------------------------------ the book

struct Drawn {
    keys: HashSet<Key>,
    changed: bool,
}

static DRAWN: Mutex<Option<Drawn>> = Mutex::new(None);

fn parse_keys(text: &str) -> HashSet<Key> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.len() != 32 {
                return None;
            }
            let mut key = [0u8; 16];
            for (at, b) in key.iter_mut().enumerate() {
                *b = u8::from_str_radix(l.get(2 * at..2 * at + 2)?, 16).ok()?;
            }
            Some(key)
        })
        .collect()
}

fn hex(key: &[u8]) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

fn drawn() -> MutexGuard<'static, Option<Drawn>> {
    let mut drawn = DRAWN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if drawn.is_none() {
        let text = folder().and_then(|d| std::fs::read_to_string(d.join(DRAWN_FILE)).ok()).unwrap_or_default();
        let keys = parse_keys(&text);
        tracing::info!(pipelines = keys.len(), "title pipelines drawn with in earlier runs (made early)");
        LISTED.store(keys.len() as u64, Relaxed);
        *drawn = Some(Drawn { keys, changed: false });
    }
    drawn
}

/// Whether the title pipeline `key` is made at creation.
pub(crate) fn wanted_early(key: &Key) -> bool {
    early_all() || (drawn_on() && drawn().as_ref().is_some_and(|d| d.keys.contains(key)))
}

/// A draw or dispatch used the title pipeline `key` (once per pipeline).
pub(crate) fn note_drawn(key: &Key) {
    if !drawn_on() {
        return;
    }
    if let Some(d) = drawn().as_mut()
        && d.keys.len() < DRAWN_MAX
        && d.keys.insert(*key)
    {
        d.changed = true;
    }
}

/// Once a present: the warm-up's end, and the book saved now and then.
pub(crate) fn presented() {
    let n = PRESENTS.fetch_add(1, Relaxed) + 1;
    if !warm() && QUEUED.load(Relaxed) <= EARLY_MADE.load(Relaxed) && n - LAST_ASKED.load(Relaxed) >= WARM_AFTER {
        WARM_AT.store(n, Relaxed);
        tracing::info!(present = n, made = EARLY_MADE.load(Relaxed), "pipelines warm: every booked pipeline is made");
    }
    if n.is_multiple_of(SAVE_EVERY) {
        save();
    }
}

/// Writes the book if it changed (on the writer's thread).
pub(crate) fn save() {
    let Some(dir) = folder() else { return };
    let text = {
        let mut drawn = DRAWN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(d) = drawn.as_mut().filter(|d| d.changed) else { return };
        d.changed = false;
        let mut keys: Vec<String> = d.keys.iter().map(|k| hex(k)).collect();
        keys.sort_unstable();
        keys.join("\n") + "\n"
    };
    write_later(dir.join(DRAWN_FILE), text.into_bytes());
}

// ------------------------------------------------------------ files

const MAGIC: &[u8; 8] = b"MUDPSO01";
const HEAD: usize = 8 + 4 + 4 + 8 + 8 + 32;

/// What a file must match: vendor, device, driver.
pub(super) type Card = (u32, u32, u64);

pub(super) fn card() -> Card {
    crate::host::host().map_or((0, 0, 0), |h| (h.vendor, h.device_id, h.driver))
}

pub(super) fn encode(card: Card, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEAD + bytes.len());
    out.extend(MAGIC);
    out.extend(card.0.to_le_bytes());
    out.extend(card.1.to_le_bytes());
    out.extend(card.2.to_le_bytes());
    out.extend((bytes.len() as u64).to_le_bytes());
    out.extend(blake3::hash(bytes).as_bytes());
    out.extend(bytes);
    out
}

/// The pipeline's bytes in `file`, if it is whole and of this card and
/// driver.
pub(super) fn decode(card: Card, file: &[u8]) -> Option<&[u8]> {
    let (head, bytes) = file.split_at_checked(HEAD)?;
    let u32_at = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().expect("4 bytes"));
    let u64_at = |at: usize| u64::from_le_bytes(head[at..at + 8].try_into().expect("8 bytes"));
    let whole = &head[..8] == MAGIC
        && (u32_at(8), u32_at(12), u64_at(16)) == card
        && u64_at(24) == bytes.len() as u64
        && !bytes.is_empty()
        && blake3::hash(bytes).as_bytes() == &head[32..64];
    whole.then_some(bytes)
}

fn path(dir: &Path, name: &str) -> PathBuf {
    dir.join(BLOBS).join(name).with_extension("bin")
}

/// The host pipeline `name`: from its file if there is a good one, else
/// compiled by `make` and its compiled form kept. `make` is given the
/// cached bytes to start from (empty: none).
pub(crate) fn create(
    name: &str,
    make: impl Fn(D3D12_CACHED_PIPELINE_STATE) -> windows::core::Result<ID3D12PipelineState>,
) -> windows::core::Result<ID3D12PipelineState> {
    let dir = folder().filter(|_| files_on());
    if let Some(dir) = dir
        && let Ok(file) = std::fs::read(path(dir, name))
    {
        let began = std::time::Instant::now();
        match decode(card(), &file) {
            Some(bytes) => match make(D3D12_CACHED_PIPELINE_STATE { pCachedBlob: bytes.as_ptr().cast(), CachedBlobSizeInBytes: bytes.len() }) {
                Ok(pso) => {
                    FROM_FILE.fetch_add(1, Relaxed);
                    add(&LOADED, began.elapsed());
                    return Ok(pso);
                }
                Err(e) => {
                    tracing::debug!(name, error = %e, "the driver refused a kept pipeline; compiled again");
                    REFUSED.fetch_add(1, Relaxed);
                    let _ = std::fs::remove_file(path(dir, name));
                }
            },
            None => {
                GUARDED.fetch_add(1, Relaxed);
                let _ = std::fs::remove_file(path(dir, name));
            }
        }
    }
    let began = std::time::Instant::now();
    let pso = make(D3D12_CACHED_PIPELINE_STATE::default())?;
    add(&COMPILED, began.elapsed());
    if let Some(dir) = dir {
        // SAFETY: a live pipeline; its blob's bytes are copied while held.
        if let Ok(blob) = unsafe { pso.GetCachedBlob() } {
            // SAFETY: the blob's own bytes, for its life.
            let bytes = unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) };
            if !bytes.is_empty() {
                write_later(path(dir, name), encode(card(), bytes));
            }
        }
    }
    Ok(pso)
}

// ------------------------------------------------------------ the writer

type Job = (PathBuf, Vec<u8>);

fn writer() -> Option<&'static Mutex<SyncSender<Job>>> {
    static WRITER: OnceLock<Option<Mutex<SyncSender<Job>>>> = OnceLock::new();
    WRITER
        .get_or_init(|| {
            let (send, jobs) = sync_channel(4096);
            std::thread::Builder::new().name("mudskipper-amd pipeline files".into()).spawn(move || write_all(jobs)).ok()?;
            Some(Mutex::new(send))
        })
        .as_ref()
}

/// Writes `bytes` to `path` on the writer's thread (a temporary file
/// renamed over: a file is whole or absent).
fn write_later(path: PathBuf, bytes: Vec<u8>) {
    let len = bytes.len() as u64;
    if WRITING.fetch_add(len, Relaxed) + len > QUEUED_MAX {
        WRITING.fetch_sub(len, Relaxed);
        NOT_WRITTEN.fetch_add(1, Relaxed);
        return;
    }
    let sent = writer().is_some_and(|w| w.lock().unwrap_or_else(std::sync::PoisonError::into_inner).try_send((path, bytes)).is_ok());
    if !sent {
        WRITING.fetch_sub(len, Relaxed);
        NOT_WRITTEN.fetch_add(1, Relaxed);
    }
}

fn write_all(jobs: Receiver<Job>) {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    // SAFETY: the current thread's own handle.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    for (path, bytes) in jobs {
        WRITING.fetch_sub(bytes.len() as u64, Relaxed);
        match write_one(&path, &bytes) {
            Ok(()) => WRITTEN.fetch_add(1, Relaxed),
            Err(e) => {
                tracing::debug!(path = %path.display(), error = %e, "a pipeline file not written");
                NOT_WRITTEN.fetch_add(1, Relaxed)
            }
        };
    }
}

fn write_one(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

// ------------------------------------------------------------ the line

/// The ENGINE line's pipeline part.
pub(crate) fn line() -> String {
    let get = |c: &[AtomicU64; 3]| c.each_ref().map(|v| v.load(Relaxed));
    let timed = |c: &[AtomicU64; 3]| {
        let [n, us, max] = get(c);
        format!("{n} ({:.1} ms each, longest {:.0} ms)", us as f64 / 1e3 / n.max(1) as f64, max as f64 / 1e3)
    };
    let warm = match WARM_AT.load(Relaxed) {
        0 => "not warm yet".to_owned(),
        at => format!("warm at present {at}"),
    };
    format!(
        "pipeline workers {}, booked {} (made early {}/{}), {warm}, compiled {}, from files {}, files refused by the driver {} / by the guard {}, written {} (not {}), draws waited {} before warm, {} after",
        workers(),
        LISTED.load(Relaxed),
        EARLY_MADE.load(Relaxed),
        QUEUED.load(Relaxed),
        timed(&COMPILED),
        timed(&LOADED),
        REFUSED.load(Relaxed),
        GUARDED.load(Relaxed),
        WRITTEN.load(Relaxed),
        NOT_WRITTEN.load(Relaxed),
        timed(&WAITS),
        timed(&WAITS_WARM),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_reads_back_only_on_its_own_card_and_driver() {
        let card = (0x1002, 0x744c, 0x1f_0000_1234);
        let file = encode(card, b"compiled pipeline");
        assert_eq!(decode(card, &file), Some(&b"compiled pipeline"[..]));
        assert_eq!(decode((0x1002, 0x744c, 0x1f_0000_1235), &file), None, "another driver");
        assert_eq!(decode((0x10de, 0x744c, card.2), &file), None, "another vendor");
        assert_eq!(decode(card, &file[..file.len() - 1]), None, "cut short");
        let mut zeros = file.clone();
        zeros[HEAD..].fill(0);
        assert_eq!(decode(card, &zeros), None, "pages read as zeros");
        assert_eq!(decode(card, &vec![0; file.len()]), None, "all zeros");
        assert_eq!(decode(card, &encode(card, b"")), None, "empty");
    }

    #[test]
    fn keys_read_back_from_the_book() {
        let a = [0xab; 16];
        let b = [0x01; 16];
        let text = format!("{}\n{}\nnot a key\n{}zz\n", hex(&a), hex(&b), &hex(&a)[..30]);
        let keys = parse_keys(&text);
        assert_eq!(keys.len(), 2);
        assert!(keys.contains(&a) && keys.contains(&b));
    }

    #[test]
    fn workers_follow_the_switch_or_two_thirds() {
        assert_eq!(worker_count(Some(4), 32), 4);
        assert_eq!(worker_count(Some(0), 32), 1);
        assert_eq!(worker_count(None, 24), 16);
        assert_eq!(worker_count(None, 12), 8);
        assert_eq!(worker_count(None, 2), 2);
    }
}
