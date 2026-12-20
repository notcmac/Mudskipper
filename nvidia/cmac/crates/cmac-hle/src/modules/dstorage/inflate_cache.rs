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
use super::{HRESULT, MEMORY_SOURCE, Request, ZLIB};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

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
fn release_decoded() {
    if let Some(shards) = CACHE.get() {
        for shard in shards {
            let mut guard = shard.lock().unwrap_or_else(|e| e.into_inner());
            let old = std::mem::take(&mut *guard);
            drop(guard);
            drop(old);
        }
    }
}

/// A decode's output of the request's destination size; when the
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
    data.resize(size, 0);
    Ok(data)
}

fn shard(key: &Key) -> &'static Mutex<Shard> {
    let shards = CACHE.get_or_init(|| std::array::from_fn(|_| Mutex::default()));
    let seed = match key.source {
        Source::File { generation, offset, .. } => offset ^ generation.wrapping_mul(0x9e37_79b9_7f4a_7c15),
        Source::Memory(bytes) => u64::from_le_bytes(bytes[..8].try_into().unwrap_or_default()),
    };
    &shards[(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 60) as usize]
}

fn count(hit: bool, size: usize, memory: bool) {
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
    serve_with_limit(request, budget())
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
        return Some(Ok(data));
    }
    // The persistent store next (a file source of 16 KiB or more): a hit is
    // the stored decode, kept here as well, with no read of the archive and
    // no inflate (vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later, 2475487:
    // the RAM cache is probed before the persistent store).
    let wanted = if memory { None } else { super::store::wanted(request, super::file_id(request)) };
    if let Some(stored) = wanted.as_ref().and_then(|w| w.get()) {
        let bytes = stored.bytes();
        let decoded = Arc::new(bytes[..bytes.len().min(size as usize)].to_vec());
        drop(stored);
        let evicted = bucket.lock().unwrap_or_else(|e| e.into_inner()).insert(key, decoded.clone(), limit);
        drop(evicted);
        return Some(Ok(decoded));
    }
    // No lock held during I/O, decoding or copying to the title. Cache only
    // successful results, and never remember uninitialised destination tails.
    Some((|| {
        let compressed = super::unpacked_source(request, 0).map_err(|hr| (hr, Vec::new()))?;
        let mut data = allocate_output(request, Vec::try_reserve_exact, release_decoded).map_err(|hr| (hr, Vec::new()))?;
        // (vodka PR #856: a failure keeps what was decoded, for the
        // destination; 2026-12-12, round 8.)
        let n = match super::inflate_or_partial(&compressed, &mut data) {
            Ok(n) => n,
            Err((hr, n)) => {
                data.truncate(n);
                return Err((super::fail(request, hr, "zlib"), data));
            }
        };
        data.truncate(n);
        // A successful decode goes to the persistent store's writer too.
        if let Some(wanted) = wanted
            && let Some(kept) = wanted.keep(&data)
        {
            wanted.put(kept);
        }

        let decoded = Arc::new(data);
        let evicted = bucket.lock().unwrap_or_else(|e| e.into_inner()).insert(key, decoded.clone(), limit);
        drop(evicted);
        Ok(decoded)
    })())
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
        let again = serve_with_limit(&req, MIB).unwrap().unwrap();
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
                assert_eq!(result.unwrap(), vec![0; 4096]);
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
}
