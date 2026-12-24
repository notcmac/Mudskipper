//! Short-lived working set for ordinary zlib requests. Changing the camera can
//! repeatedly request the same compressed blocks, even when the file data is
//! already in the OS cache. BCPack uses the separate persistent store.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) bc10254, v0.6.2 ("Smoother camera zoom": "the game now
//! reuses recently decoded textures"; vodka measured the slowest frame of each zoom falling from a median of
//! 62.8 ms to 45.1 ms), ported 2026-12-12 as it is. Plain zlib requests of 4 KiB to 4 MiB (no BCPack) are
//! served from decoded bytes kept in RAM: a file's by its open (a new open has a new generation) and the
//! range read, a memory source's by the hash of its bytes, so a source overwritten between reads is never
//! answered from the old bytes. The budget follows the installed RAM (768 MiB at 48 GiB or more, 512 MiB at
//! 24 GiB or more, 192 MiB at 15 GiB or more, none below); `CMAC_INFLATE_CACHE_MB=<n>` sets it (at most
//! 2048), `0` turns the cache off. `CMAC_INFLATE_STATS=1` logs the hits every 1,024 requests.
//!
//! Since 2026-12-22 the buffers the cache evicts are decoded into again ([`Spares`]; vodka v0.9.0,
//! skuza-oss/vodka, GPL-3.0-or-later, eaee8e6 and 105418f, `crates/larp-hle/src/modules/dstorage/inflate_cache.rs`).
use super::{HRESULT, MEMORY_SOURCE, Request, ZLIB};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

const SHARDS: usize = 16;
const MIB: usize = 1 << 20;
const MAX_ENTRIES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Source {
    File { generation: u64, offset: u64, bytes: u32 },
    Memory([u8; 32]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    source: Source,
    size: u32,
}

#[derive(Default)]
struct Shard {
    used: usize,
    order: VecDeque<Key>,
    data: HashMap<Key, (Arc<Vec<u8>>, bool)>,
}

impl Shard {
    fn get(&mut self, key: &Key) -> Option<Arc<Vec<u8>>> {
        let (value, used) = self.data.get_mut(key)?;
        *used = true;
        Some(value.clone())
    }

    // Second chance for frequently zoomed assets. A scan of unrelated world
    // data should evict cold entries first. One order entry per live key.
    /// The entries evicted are handed back, for the caller to free after the
    /// shard's lock is gone (vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later,
    /// d494eb0, #2826: decoded data evicted outside locks).
    #[must_use]
    fn insert(&mut self, key: Key, value: Arc<Vec<u8>>, budget: usize) -> Vec<Arc<Vec<u8>>> {
        let mut evicted = Vec::new();
        let cost = value.capacity();
        if cost > budget || self.data.contains_key(&key) {
            return evicted;
        }
        while self.used + cost > budget || self.order.len() >= MAX_ENTRIES {
            let Some(old) = self.order.pop_front() else {
                return evicted;
            };
            if let Some((_, referenced)) = self.data.get_mut(&old)
                && std::mem::take(referenced)
            {
                self.order.push_back(old);
                continue;
            }
            if let Some((old, _)) = self.data.remove(&old) {
                self.used -= old.capacity();
                evicted.push(old);
            }
        }
        self.order.push_back(key);
        self.used += cost;
        self.data.insert(key, (value, false));
        evicted
    }
}

/// The most a worker keeps in evicted buffers for its next outputs, beside
/// the working set: 16 of the usual 64 KiB. Larger buffers are freed. With the
/// most workers the scheduler starts by itself (24), 24 MiB in all.
const SPARE_BYTES: usize = MIB;
const SPARE_COUNT: usize = 64;

/// Buffers the cache evicted, for this worker's next outputs. A full cache
/// evicts about what it takes in, so the outputs then come from memory that is
/// already resident instead of faulting in a fresh allocation page by page
/// (vodka v0.9.0, eaee8e6; `CMAC_DSTORAGE_SPARES`, on unless `0`).
struct Spares {
    idle: Vec<Vec<u8>>,
    bytes: usize,
}

/// Times the decoded blocks were given back under pressure. Buffers that
/// were in use before the last one are freed, not kept (vodka v0.9.0, 105418f).
static RELEASES: AtomicU64 = AtomicU64::new(0);

/// Every worker's buffers, so that pressure also reaches those of a worker
/// that is parked. A worker that ended takes its own along.
static WORKER_SPARES: Mutex<Vec<Weak<Mutex<Spares>>>> = Mutex::new(Vec::new());

impl Spares {
    const fn new() -> Self {
        Self { idle: Vec::new(), bytes: 0 }
    }

    /// The smallest buffer that holds `size`, if it wastes no more than an
    /// eighth of it: the cache is charged for whole buffers. Empty, and its
    /// old bytes are never exposed.
    fn take(&mut self, size: usize) -> Option<Vec<u8>> {
        let (i, _) = self
            .idle
            .iter()
            .enumerate()
            .filter(|(_, data)| (size..=size + size / 8).contains(&data.capacity()))
            .min_by_key(|(_, data)| data.capacity())?;
        let data = self.idle.remove(i);
        self.bytes -= data.capacity();
        Some(data)
    }

    /// Keeps `data`, unless it is too large, in place of the oldest ones:
    /// sizes no longer asked for must not hold the room.
    fn put(&mut self, mut data: Vec<u8>) {
        let capacity = data.capacity();
        if !(1..=SPARE_BYTES).contains(&capacity) {
            return;
        }
        while self.bytes + capacity > SPARE_BYTES || self.idle.len() == SPARE_COUNT {
            self.bytes -= self.idle.remove(0).capacity();
        }
        data.clear();
        self.bytes += capacity;
        self.idle.push(data);
    }
}

thread_local! {
    static SPARES: Arc<Mutex<Spares>> = {
        let spares = Arc::new(Mutex::new(Spares::new()));
        let mut workers = WORKER_SPARES.lock().unwrap_or_else(|e| e.into_inner());
        workers.retain(|worker| worker.strong_count() != 0);
        workers.push(Arc::downgrade(&spares));
        spares
    };
}

fn lock_spares(spares: &Mutex<Spares>) -> MutexGuard<'_, Spares> {
    spares.lock().unwrap_or_else(|e| e.into_inner())
}

fn take_spare(size: usize, limit: usize) -> Option<Vec<u8>> {
    if !super::policy().reuse {
        return None;
    }
    let data = SPARES.with(|spares| lock_spares(spares).take(size))?;
    // Never spend an output the cache would refuse for its slack.
    (data.capacity() <= limit).then_some(data)
}

/// Keeps `buffers` for this worker, unless memory was given back since
/// `releases` was read. The count is raised before any worker's buffers are
/// cleared, so these are either seen here to be late or cleared after.
fn keep_spares(releases: u64, buffers: impl Iterator<Item = Vec<u8>>) {
    if !super::policy().reuse {
        return;
    }
    SPARES.with(|spares| {
        let mut spares = lock_spares(spares);
        if RELEASES.load(Relaxed) == releases {
            buffers.for_each(|data| spares.put(data));
        }
    });
}

/// Puts `decoded` in the cache; what it evicts goes to this worker's
/// [`Spares`], outside the shard's lock. A buffer still being copied is freed
/// by its last owner instead.
fn remember(key: Key, decoded: &Arc<Vec<u8>>, limit: usize) {
    let releases = RELEASES.load(Relaxed);
    let evicted = {
        let mut shard = shard(&key).lock().unwrap_or_else(|e| e.into_inner());
        if cmac_gpu::blackbox::storage::active() {
            // (Phase 0: whether anything new is kept, event 480's bit 1.)
            let had = shard.data.contains_key(&key);
            let evicted = shard.insert(key, decoded.clone(), limit);
            if !had && shard.data.contains_key(&key) {
                RAM_KEPT.fetch_add(1, Relaxed);
            }
            evicted
        } else {
            shard.insert(key, decoded.clone(), limit)
        }
    };
    if !evicted.is_empty() {
        keep_spares(releases, evicted.into_iter().filter_map(Arc::into_inner));
    }
}

fn budget_mb(ram: Option<u64>) -> usize {
    match ram {
        Some(48..) => 768,
        Some(24..) => 512,
        Some(15..) => 192,
        _ => 0,
    }
}

/// The budget of one shard, in bytes (`CMAC_INFLATE_CACHE_MB`, else by the installed RAM), read once.
fn budget() -> usize {
    static BYTES: OnceLock<usize> = OnceLock::new();
    *BYTES.get_or_init(|| {
        // (trimmed here, 2026-12-12: a cmd line's `set X=0 && ...` keeps the space)
        let mb = std::env::var("CMAC_INFLATE_CACHE_MB")
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or_else(|| budget_mb(super::total_ram_gib()))
            .min(2048);
        tracing::info!(mb, "dstorage: decoded zlib working set (CMAC_INFLATE_CACHE_MB; vodka 0.6.2)");
        mb * MIB / SHARDS
    })
}

static CACHE: OnceLock<[Mutex<Shard>; SHARDS]> = OnceLock::new();

/// Gives back the decoded blocks kept here, under memory pressure (copies in
/// flight own their own references). Each shard is dropped outside its
/// lock. From vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later), d494eb0 (#2826).
#[cold]
pub(super) fn release_decoded() {
    RELEASES.fetch_add(1, Relaxed);
    for worker in WORKER_SPARES.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if let Some(spares) = worker.upgrade() {
            let old = std::mem::replace(&mut *lock_spares(&spares), Spares::new());
            drop(old);
        }
    }
    if let Some(shards) = CACHE.get() {
        for shard in shards {
            let mut guard = shard.lock().unwrap_or_else(|e| e.into_inner());
            let old = std::mem::take(&mut *guard);
            drop(guard);
            drop(old);
        }
    }
}

/// Room for a decode's output of the request's destination size, empty
/// ([`inflate_fresh`] fills it); when the
/// allocation fails, the decoded blocks kept here are given back and it is
/// tried once more, else the request fails with `E_OUTOFMEMORY` instead of
/// aborting the process (vodka 0.8.1, d494eb0, #2826).
fn allocate_output(
    request: &Request,
    mut reserve: impl FnMut(&mut Vec<u8>, usize) -> Result<(), std::collections::TryReserveError>,
    release: impl FnOnce(),
) -> Result<Vec<u8>, HRESULT> {
    let size = request.destination_size as usize;
    let mut data = Vec::new();
    if reserve(&mut data, size).is_err() {
        release();
        reserve(&mut data, size).map_err(|_| super::fail(request, super::E_OUTOFMEMORY, "allocating zlib output"))?;
    }
    Ok(data)
}

/// Inflates `source` into the empty `data`, which has room for `size` bytes,
/// and leaves `data` as long as what was decoded. The memory is not zeroed
/// first: libdeflate writes it, and only what it says it wrote and checked is
/// taken over (vodka v0.9.0, eaee8e6's `inflate_uninit`). A stream it refuses,
/// or one zlib-rs is asked for, is decoded as before into zeroed memory by
/// [`super::inflate_or_partial`], which has the last word on it; `data` is
/// then `size` long, with the count of its bytes that were decoded.
fn inflate_fresh(source: &[u8], data: &mut Vec<u8>, size: usize) -> Result<(), (HRESULT, usize)> {
    debug_assert!(data.is_empty() && data.capacity() >= size);
    if super::policy().reuse && super::use_libdeflate() {
        let written = {
            let _zone = cmac_tracy::zone!("dstorage: inflate");
            let out = &mut data.spare_capacity_mut()[..size];
            super::stats::timed(super::Phase::Inflate, || {
                super::DECOMPRESSOR.with_borrow_mut(|slot| slot.as_mut().and_then(|d| d.zlib_uninit(source, out).ok()))
            })
        };
        if let Some(written) = written {
            assert!(written <= size);
            // SAFETY: libdeflate verified the stream and initialized this
            // prefix of the reserved storage. The unused tail stays unseen.
            unsafe { data.set_len(written) };
            return Ok(());
        }
    }
    data.resize(size, 0);
    let written = super::inflate_or_partial(source, data)?;
    data.truncate(written);
    Ok(())
}

fn shard(key: &Key) -> &'static Mutex<Shard> {
    let shards = CACHE.get_or_init(|| std::array::from_fn(|_| Mutex::default()));
    let seed = match key.source {
        Source::File { generation, offset, .. } => offset ^ generation.wrapping_mul(0x9e37_79b9_7f4a_7c15),
        Source::Memory(bytes) => u64::from_le_bytes(bytes[..8].try_into().unwrap_or_default()),
    };
    &shards[(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 60) as usize]
}

// ---- the learning plan's Phase 0 (2026-12-23): the cache's counts in every build, monotonic,
// counted only where the streaming is measured (`cmac_gpu::blackbox::storage::active`, AMD
// only); event 480 and the minute's work line diff them against their own last copies.

static RAM_HITS: AtomicU64 = AtomicU64::new(0);
static RAM_MISSES: AtomicU64 = AtomicU64::new(0);
static RAM_HIT_BYTES: AtomicU64 = AtomicU64::new(0);
/// Decodes kept (new keys put in a shard).
static RAM_KEPT: AtomicU64 = AtomicU64::new(0);

/// How [`serve`] answered its last request on this thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    /// Decoded here.
    Decoded,
    /// From the decoded bytes kept in RAM.
    Ram,
    /// From the decoded-result store.
    Stored,
}

thread_local! {
    static ANSWER: std::cell::Cell<Answer> = const { std::cell::Cell::new(Answer::Decoded) };
}

/// How this thread's last [`serve`] answered (back to `Decoded` after).
pub(super) fn take_answer() -> Answer {
    ANSWER.replace(Answer::Decoded)
}

/// The cache's counts since the start, and the bytes it holds now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct RamSnap {
    pub(super) hits: u64,
    pub(super) misses: u64,
    pub(super) hit_bytes: u64,
    pub(super) kept: u64,
    pub(super) held_bytes: u64,
}

/// [`RamSnap`] now: sixteen short shard locks for the bytes held (read every ten seconds on
/// the black box's thread, never on a worker).
pub(super) fn ram_snap() -> RamSnap {
    let held_bytes = CACHE
        .get()
        .map_or(0, |shards| shards.iter().map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).used as u64).sum());
    RamSnap {
        hits: RAM_HITS.load(Relaxed),
        misses: RAM_MISSES.load(Relaxed),
        hit_bytes: RAM_HIT_BYTES.load(Relaxed),
        kept: RAM_KEPT.load(Relaxed),
        held_bytes,
    }
}

fn count(hit: bool, size: usize, memory: bool) {
    if cmac_gpu::blackbox::storage::active() {
        if hit {
            RAM_HITS.fetch_add(1, Relaxed);
            RAM_HIT_BYTES.fetch_add(size as u64, Relaxed);
        } else {
            RAM_MISSES.fetch_add(1, Relaxed);
        }
    }
    static REPORT: OnceLock<bool> = OnceLock::new();
    if !*REPORT.get_or_init(|| std::env::var("CMAC_INFLATE_STATS").is_ok_and(|v| v.trim() == "1")) {
        return;
    }
    static REQUESTS: AtomicU64 = AtomicU64::new(0);
    static MEMORY: AtomicU64 = AtomicU64::new(0);
    static HITS: AtomicU64 = AtomicU64::new(0);
    static BYTES: AtomicU64 = AtomicU64::new(0);
    if hit {
        HITS.fetch_add(1, Relaxed);
        BYTES.fetch_add(size as u64, Relaxed);
    }
    if memory {
        MEMORY.fetch_add(1, Relaxed);
    }
    let requests = REQUESTS.fetch_add(1, Relaxed) + 1;
    if requests.is_multiple_of(1024) {
        tracing::info!(
            requests,
            memory = MEMORY.load(Relaxed),
            hits = HITS.load(Relaxed),
            reused_mb = BYTES.load(Relaxed) >> 20,
            "dstorage: zlib reuse"
        );
    }
}

/// File reads are stable for the life of the open, read-only, FILE_SHARE_READ
/// handle. A new open always receives a fresh generation, even at the same
/// path and object address. Memory sources can be overwritten between reads.
/// `None`: not a request the cache serves (decoded as before).
///
/// A failure comes with the bytes that were decoded before it, for the
/// caller to leave in the destination; it is not remembered. (From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) PR #856, 2b7b4d6 by kstaff123, vodka
/// issue #827: the title faulted on a destination left unwritten;
/// 2026-12-12, round 8.)
pub(super) fn serve(request: &Request) -> Option<Result<Arc<Vec<u8>>, (HRESULT, Vec<u8>)>> {
    serve_with_limit(request, super::reclaim::limit(budget()))
}

fn serve_with_limit(
    request: &Request,
    limit: usize,
) -> Option<Result<Arc<Vec<u8>>, (HRESULT, Vec<u8>)>> {
    if request.options != ZLIB && request.options != (ZLIB | MEMORY_SOURCE) {
        return None;
    }
    let size = request.destination_size;
    if !(4096..=4 * 1024 * 1024).contains(&size)
        || size as usize > limit
        || request.source_size == 0
        || request.source.is_null()
    {
        return None;
    }
    let memory = request.options & MEMORY_SOURCE != 0;
    let source = if memory {
        // SAFETY: request validation and lifetime are the same as read_source.
        let bytes = unsafe { std::slice::from_raw_parts(request.source.cast::<u8>(), request.source_size as usize) };
        Source::Memory(*blake3::hash(bytes).as_bytes())
    } else {
        // SAFETY: a file object we created; `QueuedRequest` holds a reference on
        // it until the request finishes.
        let file = unsafe { &*request.source.cast::<super::Instance<super::File>>() };
        Source::File { generation: file.state.generation, offset: request.offset, bytes: request.source_size }
    };
    let key = Key { source, size };
    let bucket = shard(&key);
    let hit = bucket.lock().unwrap_or_else(|e| e.into_inner()).get(&key);
    count(hit.is_some(), size as usize, memory);
    if let Some(data) = hit {
        ANSWER.set(Answer::Ram);
        return Some(Ok(data));
    }
    ANSWER.set(Answer::Decoded);
    // The persistent store next (a file source of 16 KiB or more): a hit is
    // the stored decode, kept here as well, with no read of the archive and
    // no inflate (vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later, 2475487:
    // the RAM cache is probed before the persistent store).
    let wanted = if memory { None } else { super::store::wanted(request, super::file_id(request)) };
    if let Some(stored) = wanted.as_ref().and_then(|w| w.get()) {
        let bytes = stored.bytes();
        let mut data = take_spare(size as usize, limit).unwrap_or_default();
        data.extend_from_slice(&bytes[..bytes.len().min(size as usize)]);
        let decoded = Arc::new(data);
        drop(stored);
        remember(key, &decoded, limit);
        ANSWER.set(Answer::Stored);
        return Some(Ok(decoded));
    }
    // No lock held during I/O, decoding or copying to the title. Cache only
    // successful results, and never remember uninitialised destination tails.
    Some((|| {
        let compressed = super::unpacked_source(request, 0).map_err(|hr| (hr, Vec::new()))?;
        let mut data = match take_spare(size as usize, limit) {
            Some(data) => data,
            None => allocate_output(request, Vec::try_reserve_exact, release_decoded).map_err(|hr| (hr, Vec::new()))?,
        };
        // (vodka PR #856: a failure keeps what was decoded, for the
        // destination; 2026-12-12, round 8.)
        if let Err((hr, n)) = inflate_fresh(&compressed, &mut data, size as usize) {
            // (2026-12-22, from vodka 8824de0: a file's record that does not decode is read again,
            // past the Windows file cache, and decoded again before the request fails. A retry
            // that fails leaves `data` as the first decode left it.)
            match recover(request, &compressed, &mut data) {
                Ok(recovered) => data.truncate(recovered),
                Err(why) => {
                    data.truncate(n);
                    return Err((super::fail(request, hr, &format!("zlib ({why})")), data));
                }
            }
        }
        // A successful decode goes to the persistent store's writer too.
        if let Some(wanted) = wanted
            && let Some(kept) = wanted.keep(&data)
        {
            wanted.put(kept);
        }

        let decoded = Arc::new(data);
        remember(key, &decoded, limit);
        Ok(decoded)
    })())
}

// The archive retry: a plain zlib record of a file that did not decode is read again and decoded
// again before its request fails. From vodka (skuza-oss/vodka, GPL-3.0-or-later) 8824de0, adapted
// there from @faisalkindi (recompdev/tequila#8, ceca52de, GPL-3.0-or-later), with `retry_archive`
// as vodka 2c10381 has it, cut down to this tree (a trailer cut short is `inflate_cut_short`'s
// here); ported 2026-12-22. Before, the first bad read was final: the title got `INVALID_DATA`
// and went on without the texture, model or sound.

/// The largest record, packed or decoded, the archive retry reads and decodes again.
const MAX_RECORD_BYTES: usize = 4 * MIB;

// A second buffered read can see the same bad file-cache page. Reopen the
// same file object for direct I/O only after a failed decode.
#[cold]
fn reopen_uncached(file: &std::fs::File) -> Option<std::fs::File> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_SHARE_READ, ReOpenFile};
    const GENERIC_READ: u32 = 0x8000_0000;

    // SAFETY: the request keeps the original handle live throughout the retry.
    let handle = unsafe { ReOpenFile(file.as_raw_handle(), GENERIC_READ, FILE_SHARE_READ, FILE_FLAG_NO_BUFFERING) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: ReOpenFile returned a new handle owned exclusively by this File.
    Some(unsafe { std::fs::File::from_raw_handle(handle) })
}

// Align the offset, transfer length and buffer for 512-byte and 4 KiB
// sectors. Volumes that reject this alignment take the buffered fallback.
#[cold]
fn read_aligned(reader: &std::fs::File, out: &mut [u8], offset: u64) -> Option<()> {
    use std::os::windows::fs::FileExt;

    const ALIGN: usize = 4096;
    if out.is_empty() || out.len() > MAX_RECORD_BYTES {
        return None;
    }
    let skip = (offset % ALIGN as u64) as usize;
    let start = offset - skip as u64;
    let end = skip.checked_add(out.len())?;
    let span = end.checked_next_multiple_of(ALIGN)?;
    if start.checked_add(span as u64)? > i64::MAX as u64 {
        return None;
    }

    let size = span.checked_add(ALIGN - 1)?;
    let mut bytes = Vec::<u8>::new();
    bytes.try_reserve_exact(size).ok()?;
    bytes.resize(size, 0);
    let pad = bytes.as_ptr().align_offset(ALIGN);
    let aligned = bytes.get_mut(pad..pad.checked_add(span)?)?;
    // EOF may cut off padding, but never publish a partial record.
    if reader.seek_read(aligned, start).ok()? < end {
        return None;
    }
    out.copy_from_slice(&aligned[skip..end]);
    Some(())
}

#[cold]
fn read_retry(file: &std::fs::File, out: &mut [u8], offset: u64) -> Result<(), (usize, HRESULT)> {
    if let Some(reader) = reopen_uncached(file)
        && read_aligned(&reader, out, offset).is_some()
    {
        return Ok(());
    }
    super::read_exact_at(file, out, offset)
}

/// Failed plain file reads only. Never extend a borrowed memory span.
#[cold]
pub(super) fn recover(request: &Request, source: &[u8], out: &mut [u8]) -> Result<usize, &'static str> {
    if request.options != ZLIB {
        return Err("no archive retry for a memory source");
    }
    if request.source.is_null() {
        return Err("no file for archive retry");
    }
    // SAFETY: a file object we created; `QueuedRequest` holds a reference on
    // it until the request finishes.
    let state = &unsafe { &*request.source.cast::<super::Instance<super::File>>() }.state;
    retry_archive(source, out, request.offset, |buf, at| read_retry(&state.file, buf, at))
}

// #820: distinguish transient reads from a reproducibly invalid stream.
// Bypass the pool of reopened handles. Only a stream that decodes whole
// and passes its checksum can turn a failed request into a successful one.
#[cold]
fn retry_archive(
    source: &[u8],
    output: &mut [u8],
    offset: u64,
    mut read: impl FnMut(&mut [u8], u64) -> Result<(), (usize, HRESULT)>,
) -> Result<usize, &'static str> {
    // Uncached requests can have much larger destinations. Bound both
    // scratch buffers before rereading, even for a tiny compressed record.
    if source.is_empty() || source.len() > MAX_RECORD_BYTES || output.len() > MAX_RECORD_BYTES {
        return Err("record size outside archive retry limits");
    }
    let mut fresh = Vec::new();
    fresh.try_reserve_exact(source.len()).map_err(|_| "no memory for retry")?;
    fresh.resize(source.len(), 0);
    // An I/O error can itself be ERROR_INVALID_DATA. Never interpret it as
    // a decoder failure.
    read(fresh.as_mut_slice(), offset).map_err(|(done, hr)| {
        tracing::warn!(
            offset,
            requested = source.len(),
            read = done,
            retry_hr = format_args!("{:#010x}", hr as u32),
            "dstorage: archive retry read failed"
        );
        "archive retry read failed"
    })?;
    let changed = source != fresh.as_slice();
    // Leave the first decoder's partial writes intact if the retry fails.
    let mut decoded = Vec::new();
    decoded.try_reserve_exact(output.len()).map_err(|_| "no memory for retry")?;
    decoded.resize(output.len(), 0);
    // The other decoder than the one that refused it by default (zlib-rs), with this tree's rule
    // for a trailer cut short.
    let result = super::inflate_with(false, &fresh, &mut decoded);
    tracing::warn!(
        offset,
        requested = source.len(),
        digest = %blake3::hash(&fresh),
        changed,
        written = ?result.as_ref().ok(),
        recovered = result.is_ok(),
        "dstorage: retried archive read with zlib-rs"
    );
    let n = result.map_err(|_| {
        if changed {
            "the record read again differs and is refused too"
        } else if source.iter().all(|&byte| byte == 0) {
            "archive record was all zeros on both reads"
        } else {
            "the record read again is the same"
        }
    })?;
    output[..n].copy_from_slice(&decoded[..n]);
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(i: u64) -> Key {
        Key { source: Source::File { generation: i, offset: 0, bytes: 4 }, size: 8 }
    }
    #[test]
    fn clock_keeps_hot_entries_and_active_copies_survive_eviction() {
        let mut cache = Shard::default();
        for i in 0..2 {
            let _ = cache.insert(key(i), Arc::new(vec![i as u8; 8]), 16);
        }
        let hold = cache.get(&key(0)).unwrap();
        let _ = cache.insert(key(2), Arc::new(vec![2; 8]), 16);
        assert!(cache.get(&key(1)).is_none());
        assert!(cache.get(&key(0)).is_some());
        for i in 3..9 {
            let _ = cache.insert(key(i), Arc::new(vec![i as u8; 8]), 16);
        }
        assert_eq!(hold.as_slice(), &[0; 8]);
        assert_eq!(cache.used, 16);
    }
    #[test]
    fn concurrent_misses_cannot_double_charge_or_override_a_value() {
        let mut cache = Shard::default();
        for _ in 0..4 {
            let _ = cache.insert(key(1), Arc::new(vec![3; 8]), 8);
        }
        assert_eq!((cache.used, cache.order.len()), (8, 1));
        assert!(cache.get(&key(2)).is_none());
        assert!(cache.get(&Key { size: 7, ..key(1) }).is_none());
        let _ = cache.insert(key(3), Arc::new(vec![0; 9]), 8);
        assert!(cache.get(&key(1)).is_some());
        assert_eq!(budget_mb(Some(8)), 0);
    }

    #[test]
    fn repeated_decode_matches_bytes_and_never_reuses_a_mutated_memory_source() {
        // Two equal-size compressed streams at the same address, shorter than
        // the destination. A cache hit must not change either written length.
        let mut src: [u8; 28] = [
            120, 156, 237, 193, 1, 13, 0, 0, 0, 194, 160, 108, 239, 95, 202, 30, 14, 40, 0, 0, 0, 160, 115, 3, 255,
            173, 16, 61,
        ];
        let mut req = Request {
            options: ZLIB | MEMORY_SOURCE,
            source: src.as_ptr().cast(),
            offset: 0,
            source_size: src.len() as u32,
            destination_size: 8192,
            intermediate_size: 0,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        assert!(serve_with_limit(&req, 0).is_none());
        let first = serve_with_limit(&req, MIB).unwrap().unwrap();
        // (Phase 0's one `Served`: the first is decoded, the second from RAM; a take resets.)
        assert_eq!(take_answer(), Answer::Decoded);
        let again = serve_with_limit(&req, MIB).unwrap().unwrap();
        assert_eq!(take_answer(), Answer::Ram);
        assert_eq!(take_answer(), Answer::Decoded);
        assert!(Arc::ptr_eq(&first, &again));
        assert_eq!(first.as_slice(), &[0x41; 4096]);
        src.copy_from_slice(&[
            120, 156, 237, 193, 1, 13, 0, 0, 0, 194, 160, 110, 239, 31, 202, 30, 14, 40, 0, 0, 0, 160, 115, 3, 15, 60,
            32, 61,
        ]);
        req.source = src.as_ptr().cast();
        let changed = serve_with_limit(&req, MIB).unwrap().unwrap();
        assert_eq!(changed.as_slice(), &[0x42; 4096]);
        req.options |= super::super::BCPACK;
        assert!(serve_with_limit(&req, MIB).is_none());
    }

    // vodka PR #856's tests (2b7b4d6, kstaff123, vodka issue #827;
    // 2026-12-12, round 8).
    fn memory_request(source: &[u8], destination_size: u32) -> Request {
        Request {
            options: ZLIB | MEMORY_SOURCE,
            source: source.as_ptr().cast(),
            offset: 0,
            source_size: source.len() as u32,
            destination_size,
            intermediate_size: 0,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            tag: 0,
            name: std::ptr::null(),
        }
    }

    #[test]
    fn a_block_cut_inside_its_checksum_trailer_is_served_whole_and_reused() {
        use super::super::inflate_tests::{payload, zlib_stream};
        let data = payload();
        let stream = zlib_stream(&data);
        for cut in 1..=4 {
            let source = &stream[..stream.len() - cut];
            let req = memory_request(source, data.len() as u32);
            let first = serve_with_limit(&req, MIB).unwrap().unwrap();
            assert!(first.as_slice() == data, "cut={cut}");
            let again = serve_with_limit(&req, MIB).unwrap().unwrap();
            assert!(Arc::ptr_eq(&first, &again), "cut={cut}");
        }
    }

    #[test]
    fn a_failed_block_comes_with_what_was_decoded_and_is_not_remembered() {
        use super::super::inflate_tests::{payload, zlib_stream};
        let data = payload();
        let stream = zlib_stream(&data);
        // The deflate data itself ends early: half the stream.
        let source = &stream[..stream.len() / 2];
        let req = memory_request(source, data.len() as u32);
        for _ in 0..2 {
            let (hr, decoded) = serve_with_limit(&req, MIB).unwrap().unwrap_err();
            assert_eq!(hr, super::super::INVALID_DATA);
            assert!(!decoded.is_empty() && decoded.len() < data.len());
            assert!(decoded == data[..decoded.len()]);
        }
        // A whole trailer that does not match: every byte decoded, refused.
        let mut wrong = stream.clone();
        *wrong.last_mut().unwrap() ^= 1;
        let req = memory_request(&wrong, data.len() as u32);
        let (hr, decoded) = serve_with_limit(&req, MIB).unwrap().unwrap_err();
        assert_eq!(hr, super::super::INVALID_DATA);
        assert!(decoded == data);
    }

    /// vodka 0.8.1 (d494eb0, #2826): one release and one retry, then OOM.
    #[test]
    fn allocation_releases_once_and_retries_once_or_returns_oom() {
        let source = [0u8; 4];
        let request = memory_request(&source, 4096);
        for fail_again in [false, true] {
            let mut attempts = 0;
            let releases = std::cell::Cell::new(0);
            let result = allocate_output(
                &request,
                |data, size| {
                    assert_eq!(releases.get(), attempts);
                    attempts += 1;
                    let fail = attempts == 1 || fail_again;
                    data.try_reserve_exact(if fail { usize::MAX } else { size })
                },
                || releases.set(releases.get() + 1),
            );
            assert_eq!((attempts, releases.get()), (2, 1));
            if fail_again {
                assert_eq!(result.unwrap_err(), super::super::E_OUTOFMEMORY);
            } else {
                let data = result.unwrap();
                assert!(data.is_empty() && data.capacity() >= 4096);
            }
        }
        let evicted = {
            let mut cache = Shard::default();
            let _ = cache.insert(key(1), Arc::new(vec![1; 8]), 8);
            cache.insert(key(2), Arc::new(vec![2; 8]), 8)
        };
        assert_eq!(evicted.len(), 1);
        assert_eq!(Arc::strong_count(&evicted[0]), 1);
    }

    // The spare buffers' tests: from vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later) eaee8e6 and
    // 105418f, cut down to this tree's shape of the cache (2026-12-22).

    #[test]
    fn spare_buffers_fit_closely_and_stay_within_one_workers_bound() {
        let mut spares = Spares::new();
        let buffer = |capacity| {
            let data = vec![0xa5; capacity];
            assert_eq!(data.capacity(), capacity);
            data
        };
        for capacity in [73728, 65536, 73729] {
            spares.put(buffer(capacity));
        }
        // The closest first, then up to an eighth more, never less or more.
        assert_eq!(spares.take(65536).map(|d| (d.len(), d.capacity())), Some((0, 65536)));
        assert_eq!(spares.take(65536).map(|d| d.capacity()), Some(73728));
        assert_eq!(spares.take(65536), None);
        assert_eq!(spares.take(73730), None);
        assert_eq!(spares.bytes, 73729);

        // Too large for the bound: dropped, and what is kept stays.
        spares.put(buffer(SPARE_BYTES + 1));
        spares.put(Vec::new());
        assert_eq!((spares.idle.len(), spares.bytes), (1, 73729));
        // The oldest make room, by bytes and by count.
        for capacity in [4096, SPARE_BYTES - 4096, 8192] {
            spares.put(buffer(capacity));
        }
        assert_eq!((spares.idle.len(), spares.bytes), (1, 8192));
        for _ in 0..2 * SPARE_COUNT {
            spares.put(buffer(4096));
        }
        assert_eq!((spares.idle.len(), spares.bytes), (SPARE_COUNT, SPARE_COUNT * 4096));
    }

    #[test]
    fn a_spare_the_cache_would_refuse_is_not_spent_on_an_output() {
        SPARES.with(|spares| lock_spares(spares).put(Vec::with_capacity(9000)));
        assert!(take_spare(8192, 8999).is_none());
    }

    fn spare_bytes() -> (usize, usize) {
        SPARES.with(|spares| {
            let spares = lock_spares(spares);
            assert_eq!(spares.bytes, spares.idle.iter().map(Vec::capacity).sum::<usize>());
            (spares.idle.len(), spares.bytes)
        })
    }

    /// Whether this is the test's own process, where the process-wide cache is
    /// its alone. Otherwise runs it there: clearing or filling the cache must
    /// not race the other tests.
    fn alone(child: &str) -> bool {
        if std::env::var_os(child).is_some() {
            return true;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
            .env(child, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed;"),
            "{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        false
    }

    #[test]
    fn evicted_outputs_are_reused_without_changing_what_is_decoded() {
        if !alone("INFLATE_CACHE_TEST_SPARES") {
            return;
        }
        let size = 65536;
        // Distinct full streams, then a short one, which must not show the
        // longer output that was in its buffer.
        let payload = |i: usize| -> Vec<u8> {
            (0..if i % 3 == 2 { size / 2 } else { size }).map(|at| (at * 7 + at / 251 + i) as u8).collect()
        };
        let mut reused = 0;
        for i in 0..96 {
            let expected = payload(i);
            let stream = super::super::inflate_tests::zlib_stream(&expected);
            // One entry a shard: each insert into a used shard evicts one.
            let spare = SPARES.with(|spares| lock_spares(spares).idle.first().map(|data| data.as_ptr()));
            let request = memory_request(&stream, size as u32);
            let data = serve_with_limit(&request, size).unwrap().unwrap();
            assert_eq!(*data, expected);
            assert_eq!(data.capacity(), size);
            if let Some(spare) = spare {
                assert_eq!(data.as_ptr(), spare);
                reused += 1;
            }
            drop(data);
            // What this worker holds besides the cache is at most one eviction.
            assert!(spare_bytes().0 <= 1);
        }
        // Only the output after a shard's first has nothing to reuse.
        assert!(reused >= 95 - SHARDS, "{reused}");

        // A refused stream in a buffer used before: what was decoded of it
        // and nothing of what the buffer held.
        keep_spares(RELEASES.load(Relaxed), std::iter::once(vec![0xee; size]));
        let expected = payload(0);
        let stream = super::super::inflate_tests::zlib_stream(&expected);
        let request = memory_request(&stream[..stream.len() / 2], size as u32);
        let (hr, decoded) = serve_with_limit(&request, size).unwrap().unwrap_err();
        assert_eq!(hr, super::super::INVALID_DATA);
        assert!(!decoded.is_empty() && decoded.len() < size);
        assert!(decoded == expected[..decoded.len()]);

        // Pressure leaves nothing behind on this worker.
        keep_spares(RELEASES.load(Relaxed), std::iter::once(vec![0xee; size]));
        assert_ne!(spare_bytes(), (0, 0));
        release_decoded();
        assert_eq!(spare_bytes(), (0, 0));
    }

    #[test]
    fn pressure_frees_the_buffers_of_parked_workers_at_once() {
        if !alone("INFLATE_CACHE_TEST_PARKED") {
            return;
        }
        let size = 65536;
        let held = || -> usize {
            WORKER_SPARES.lock().unwrap().iter().filter_map(Weak::upgrade).map(|s| lock_spares(&s).bytes).sum()
        };
        let (parked, resume) = (std::sync::Barrier::new(4), std::sync::Barrier::new(4));
        std::thread::scope(|scope| {
            let workers = [0, 1, 2u8].map(|i| {
                let (parked, resume) = (&parked, &resume);
                scope.spawn(move || {
                    let releases = RELEASES.load(Relaxed);
                    keep_spares(releases, (0..=i).map(|_| Vec::with_capacity(size)));
                    assert_eq!(spare_bytes().0, usize::from(i) + 1);
                    parked.wait();
                    resume.wait();
                    // Awake again: nothing old to reuse, and what was in use
                    // across the release is not kept either.
                    assert!(take_spare(size, size).is_none());
                    keep_spares(releases, std::iter::once(Vec::with_capacity(size)));
                    assert_eq!(spare_bytes(), (0, 0));
                    // New ones are.
                    keep_spares(RELEASES.load(Relaxed), std::iter::once(Vec::with_capacity(size)));
                    assert_eq!(spare_bytes(), (1, size));
                })
            });
            parked.wait();
            let before = held();
            release_decoded();
            let after = held();
            // Let the workers go before a failure here could leave them waiting.
            resume.wait();
            assert_eq!((before, after), (6 * size, 0), "freed while every worker was parked");
            // The scope alone does not wait for thread-local destructors.
            for worker in workers {
                worker.join().unwrap();
            }
        });
        // Workers that ended leave nothing.
        assert_eq!(held(), 0);
    }

    #[test]
    fn a_buffer_still_being_copied_is_never_reused() {
        if !alone("INFLATE_CACHE_TEST_SHARED") {
            return;
        }
        let size = 8192;
        let mut held = Vec::new();
        for i in 0..64u8 {
            let stream = super::super::inflate_tests::zlib_stream(&vec![i; size]);
            held.push(serve_with_limit(&memory_request(&stream, size as u32), size).unwrap().unwrap());
            assert_eq!(spare_bytes(), (0, 0));
        }
        for (i, data) in held.iter().enumerate() {
            assert_eq!(data.as_slice(), vec![i as u8; size]);
        }
    }

    #[test]
    fn source_ranges_and_output_limits_distinguish_entries() {
        let original = key(1);
        let mut other = original;
        if let Source::File { ref mut offset, .. } = other.source {
            *offset = 65536;
        }
        assert_ne!(original, other);
        if let Source::File { ref mut offset, ref mut bytes, .. } = other.source {
            *offset = 0;
            *bytes += 1;
        }
        assert_ne!(original, other);
        assert_ne!(original, key(2));
    }

    // The archive retry's tests. The two reads' own: from vodka (skuza-oss/vodka, GPL-3.0-or-later)
    // 8824de0; the others are written for this tree's shape of it (2026-12-22).
    #[test]
    fn aligned_retry_requires_the_record_but_not_sector_padding_at_eof() {
        let path = std::env::temp_dir().join(format!("cmac-aligned-{}.rpf", std::process::id()));
        let bytes: Vec<u8> = (0..4133).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        // Exercise the same range calculations even without direct I/O support.
        let file = std::fs::File::open(&path).unwrap();
        for at in [0, 4093, 4096, 4097] {
            let mut buf = vec![0; bytes.len() - at];
            assert_eq!(read_aligned(&file, &mut buf, at as u64), Some(()));
            assert_eq!(buf, bytes[at..]);
        }
        let eof = bytes.len() as u64;
        for at in [eof - 1, eof, eof + 1, i64::MAX as u64 - 16, u64::MAX] {
            let mut buf = [0xa5; 16];
            assert_eq!(read_aligned(&file, &mut buf, at), None);
            assert_eq!(buf, [0xa5; 16]);
        }
        assert_eq!(read_aligned(&file, &mut [], 0), None);
        assert_eq!(read_aligned(&file, &mut vec![0; MAX_RECORD_BYTES + 1], 4095), None);
        // A short direct read falls back to the original reader's byte count.
        let mut buf = [0xa5; 2];
        assert_eq!(read_retry(&file, &mut buf, eof - 1), Err((1, super::super::END_OF_FILE)));
        assert_eq!(buf, [bytes[bytes.len() - 1], 0xa5]);
        drop(file);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn denied_direct_reopen_retries_on_the_original_handle() {
        use std::os::windows::fs::OpenOptionsExt;

        let path = std::env::temp_dir().join(format!("cmac-buffered-{}.rpf", std::process::id()));
        std::fs::write(&path, b"prefix-record").unwrap();
        let file = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        assert!(reopen_uncached(&file).is_none());
        let mut buf = [0; 6];
        assert_eq!(read_retry(&file, &mut buf, 7), Ok(()));
        assert_eq!(&buf, b"record");
        drop(file);
        std::fs::remove_file(path).unwrap();
    }

    /// Only a record that reads back different and decodes whole turns a failure into a success;
    /// everything else leaves the output as the first decode left it.
    #[test]
    fn only_a_reread_that_decodes_whole_recovers_the_record() {
        use super::super::inflate_tests::{payload, zlib_stream};
        let data = payload();
        let record = zlib_stream(&data);
        let mut bad = record.clone();
        *bad.last_mut().unwrap() ^= 1;

        // Read back right: served whole, from where the request said.
        let mut out = vec![0xa5; data.len()];
        let n = retry_archive(&bad, &mut out, 123, |buf, at| {
            assert_eq!(at, 123);
            buf.copy_from_slice(&record);
            Ok(())
        });
        assert_eq!(n, Ok(data.len()));
        assert!(out == data);

        // Read back the same, or as zeros, or not at all: refused, and nothing written.
        let zeros = vec![0u8; record.len()];
        for (first, again, why) in [
            (&bad, Some(&bad), "the record read again is the same"),
            (&bad, Some(&zeros), "the record read again differs and is refused too"),
            (&zeros, Some(&zeros), "archive record was all zeros on both reads"),
            (&bad, None, "archive retry read failed"),
        ] {
            let mut out = vec![0xa5; data.len()];
            let result = retry_archive(first, &mut out, 0, |buf, _| match again {
                Some(bytes) => {
                    buf.copy_from_slice(bytes);
                    Ok(())
                }
                None => Err((8, super::super::INVALID_DATA)),
            });
            assert_eq!(result, Err(why));
            assert!(out.iter().all(|&byte| byte == 0xa5), "{why}");
        }

        // Nothing is read again for a record outside the limits.
        let mut small = [0u8; 4];
        let mut oversized = vec![0u8; MAX_RECORD_BYTES + 1];
        for result in [
            retry_archive(&[], &mut small, 0, |_, _| panic!("unexpected reread")),
            retry_archive(&small, &mut oversized, 0, |_, _| panic!("unexpected reread")),
            retry_archive(&oversized, &mut small, 0, |_, _| panic!("unexpected reread")),
        ] {
            assert_eq!(result, Err("record size outside archive retry limits"));
        }
        // A memory source is the title's own bytes: there is nothing to read again.
        let request = memory_request(&bad, data.len() as u32);
        assert_eq!(recover(&request, &bad, &mut out), Err("no archive retry for a memory source"));
    }

    /// A file request as the title makes one for a plain zlib record at `offset` of `file`.
    fn file_request(file: *mut std::ffi::c_void, offset: u64, source_size: usize, destination_size: usize) -> Request {
        Request {
            options: ZLIB,
            source: file.cast_const(),
            offset,
            source_size: source_size as u32,
            destination_size: destination_size as u32,
            intermediate_size: 0,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            tag: 0,
            name: std::ptr::null(),
        }
    }

    /// The whole road: a worker's own handle hands back a damaged record (here: a handle of another
    /// file, as a bad page of the Windows file cache would), the record is read again from the file
    /// itself, decoded, served and remembered. Without the retry the request failed with `INVALID_DATA`.
    #[test]
    fn a_record_read_wrong_is_read_again_from_the_file_and_served() {
        use super::super::inflate_tests::{payload, zlib_stream};
        use super::super::{FILE_VTABLE, File, Instance, Object, release};
        let data = payload();
        let record = zlib_stream(&data);
        let mut bad = record.clone();
        *bad.last_mut().unwrap() ^= 1;
        // Not on a sector's start, so the direct read has a prefix to skip.
        let prefix = vec![0x42u8; 4093];
        let path = std::env::temp_dir().join(format!("cmac-inflate-retry-{}.rpf", std::process::id()));
        let wrong = path.with_extension("first");
        std::fs::write(&path, [prefix.as_slice(), record.as_slice()].concat()).unwrap();
        std::fs::write(&wrong, [prefix.as_slice(), bad.as_slice()].concat()).unwrap();

        let state = File::new(std::fs::File::open(&path).unwrap(), Some(false), None);
        state.readers.lock().unwrap().push(std::fs::File::open(&wrong).unwrap());
        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
        let request = file_request(file, prefix.len() as u64, record.len(), data.len());
        let first = serve_with_limit(&request, MIB).unwrap().unwrap();
        assert!(first.as_slice() == data);
        let again = serve_with_limit(&request, MIB).unwrap().unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        release::<File>(file.cast());
        std::fs::remove_file(&wrong).unwrap();
        std::fs::remove_file(&path).unwrap();
    }

    /// The same for a record the working set does not serve (here: under 4 KiB), which is decoded
    /// into its destination: the bytes handed in are wrong, the file's are right.
    #[test]
    fn a_small_record_read_wrong_is_read_again_into_its_destination() {
        use super::super::inflate_tests::zlib_stream;
        use super::super::{FILE_VTABLE, File, Instance, Object, release};
        let data = vec![0x33u8; 2048];
        let record = zlib_stream(&data);
        let mut bad = record.clone();
        *bad.last_mut().unwrap() ^= 1;
        let path = std::env::temp_dir().join(format!("cmac-inflate-small-{}.rpf", std::process::id()));
        std::fs::write(&path, &record).unwrap();
        let state = File::new(std::fs::File::open(&path).unwrap(), Some(true), None);
        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
        let request = file_request(file, 0, record.len(), data.len());
        assert!(serve_with_limit(&request, MIB).is_none());
        let mut out = vec![0xa5; data.len()];
        assert_eq!(super::super::unpack(&request, 0, None, &bad, &mut out), Ok(data.len()));
        assert!(out == data);
        release::<File>(file.cast());
        std::fs::remove_file(&path).unwrap();
    }

    /// A record that is damaged in the file itself fails as before, with what was decoded.
    #[test]
    fn a_record_damaged_in_the_file_still_fails_with_what_was_decoded() {
        use super::super::inflate_tests::{payload, zlib_stream};
        use super::super::{FILE_VTABLE, File, Instance, Object, release};
        let data = payload();
        let mut bad = zlib_stream(&data);
        *bad.last_mut().unwrap() ^= 1;
        let path = std::env::temp_dir().join(format!("cmac-inflate-damaged-{}.rpf", std::process::id()));
        std::fs::write(&path, &bad).unwrap();
        let state = File::new(std::fs::File::open(&path).unwrap(), Some(true), None);
        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
        let request = file_request(file, 0, bad.len(), data.len());
        for _ in 0..2 {
            let (hr, decoded) = serve_with_limit(&request, MIB).unwrap().unwrap_err();
            assert_eq!(hr, super::super::INVALID_DATA);
            assert!(decoded == data);
        }
        release::<File>(file.cast());
        std::fs::remove_file(&path).unwrap();
    }
}
