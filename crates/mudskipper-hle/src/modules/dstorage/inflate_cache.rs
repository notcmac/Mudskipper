//! `MUD_INFLATE_CACHE_MB=<mb>` (unset: 384; `0` or `off`: off; at most
//! [`MOST_MB`]; on by default since 2026-12-13 (the user's stutter drive:
//! 'yea i tested and its really good'; the user: make them default)): the
//! title's plain zlib reads of 4 KiB to 4 MiB (no BCPack: that is the store's,
//! `MUD_DSTORAGE_STORE`) are kept decoded in RAM, and a read asked again is
//! written from there with no file read and no inflate. Changing the camera
//! asks for the same compressed blocks over and over, even with the file in
//! the host's cache.
//!
//! Ported 2026-12-13 from the CMAC Engine's `CMAC_INFLATE_CACHE_MB`
//! (`nvidia/cmac/crates/cmac-hle/src/modules/dstorage/inflate_cache.rs`,
//! GPL-3.0), itself from vodka (skuza-oss/vodka, GPL-3.0-or-later) bc10254,
//! v0.6.2 ("Smoother camera zoom": the slowest frame of each zoom fell from a
//! median of 62.8 ms to 45.1 ms there). As there: 16 shards, each its share
//! of the budget, evicted by second chance (an entry used since it was last
//! passed over gets another round); a file's read is known by its open (a new
//! open has a new number, [`next_generation`]: files are opened read-only and
//! shared for reading only, so their bytes cannot change while open) and the
//! range read, a memory source's by the BLAKE3 hash of its bytes, so a source
//! changed between two reads is never answered with the old bytes; the
//! destination's size is in the key too. Only whole successful decodes are
//! kept; a failed one fails as before and is not remembered.
//!
//! Here, unlike there: 384 MB unless set (off unless set until 2026-12-13: the
//! RAM aim, `MUD_RAM_AIM_MB`, keeps the process near 19 GB since 2026-12-13
//! evening, 17 GB before, and it peaked at 18.7 GB in the fast drive; at
//! 17 GB the aim held this cache shut in the 20:02 drive); page-list
//! destinations are served too (the decoded bytes do not depend on where they
//! go); over the RAM aim ([`aim_policy`]) nothing new is kept, and past 1 GiB
//! over the cache shrinks to half, past 2 GiB to nothing. Every 10 s while on,
//! a line: hits and misses, MB served, MB held, evictions, the decodes not
//! kept for the aim, and the worker time saved (each hit's bytes at the
//! misses' measured cost a byte).
use super::{MEMORY_SOURCE, PAGE_DESTINATION, Request, ZLIB};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

const SHARDS: usize = 16;
const MIB: usize = 1 << 20;
/// Entries a shard holds at most.
const MAX_ENTRIES: usize = 4096;
/// The most the budget may be (MB), for the RAM target.
const MOST_MB: usize = 1024;
/// The destination sizes kept.
const SMALLEST: u32 = 4096;
const LARGEST: u32 = 4 << 20;

/// A number for a new open of a file (never 0).
pub(super) fn next_generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Relaxed)
}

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
    data: HashMap<Key, (Arc<[u8]>, bool)>,
}

impl Shard {
    fn get(&mut self, key: &Key) -> Option<Arc<[u8]>> {
        let (value, used) = self.data.get_mut(key)?;
        *used = true;
        Some(value.clone())
    }

    /// Keeps `value` under `key` within `budget` bytes; the entries evicted.
    /// Second chance: an entry used since it was last passed over goes to
    /// the back once, so a sweep of unrelated reads evicts cold ones first.
    /// One order entry per live key; a key held already keeps its value.
    fn insert(&mut self, key: Key, value: Arc<[u8]>, budget: usize) -> u64 {
        let cost = value.len();
        if cost > budget || self.data.contains_key(&key) {
            return 0;
        }
        let mut evicted = 0;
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
                self.used -= old.len();
                evicted += 1;
            }
        }
        self.order.push_back(key);
        self.used += cost;
        self.data.insert(key, (value, false));
        evicted
    }

    /// Evicts the oldest entries, used or not, until it holds at most
    /// `budget` bytes (over the RAM aim); the entries evicted.
    fn trim(&mut self, budget: usize) -> u64 {
        let mut evicted = 0;
        while self.used > budget {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            if let Some((old, _)) = self.data.remove(&old) {
                self.used -= old.len();
                evicted += 1;
            }
        }
        evicted
    }
}

/// `MUD_INFLATE_CACHE_MB`'s budget in MB for the variable's text: `0` or
/// `off`, off; unset, empty or not a number, [`DEFAULT_MB`]; at most
/// [`MOST_MB`]. On by default since 2026-12-13 (the user's stutter drive:
/// 'yea i tested and its really good'; the user: make them default); off
/// unless set before. Pure.
fn budget_mb_of(value: Option<&str>) -> usize {
    match value.map(str::trim) {
        Some("off") => 0,
        Some(v) => v.parse::<usize>().unwrap_or(DEFAULT_MB).min(MOST_MB),
        None => DEFAULT_MB,
    }
}

/// The budget (MB) with `MUD_INFLATE_CACHE_MB` unset: what the user's
/// stutter drive of 2026-12-13 ran with.
const DEFAULT_MB: usize = 384;

/// The budget of one shard in bytes, read once (0: off).
fn shard_budget() -> usize {
    static BYTES: OnceLock<usize> = OnceLock::new();
    *BYTES.get_or_init(|| {
        let mb = budget_mb_of(std::env::var("MUD_INFLATE_CACHE_MB").ok().as_deref());
        if mb > 0 {
            tracing::info!(
                mb,
                "dstorage: decoded zlib reads of 4 KiB to 4 MiB kept in RAM, none kept over the RAM aim (MUD_INFLATE_CACHE_MB; from the CMAC Engine and vodka 0.6.2)"
            );
        }
        mb * MIB / SHARDS
    })
}

/// The RAM aim's level now (`MUD_RAM_AIM_MB`).
fn aim_level() -> u8 {
    #[cfg(windows)]
    return mudskipper_gpu::ram_aim_level();
    #[cfg(not(windows))]
    0
}

/// At the RAM aim's `level`, with a shard budget of `budget` bytes: whether
/// new decodes are kept, and how much a shard may hold. Under the aim, all
/// of it; over it nothing new; more than 1 GiB over, half; more than 2 GiB,
/// nothing.
fn aim_policy(level: u8, budget: usize) -> (bool, usize) {
    match level {
        0 => (true, budget),
        1 => (false, budget),
        2 => (false, budget / 2),
        _ => (false, 0),
    }
}

fn shards() -> &'static [Mutex<Shard>; SHARDS] {
    static CACHE: OnceLock<[Mutex<Shard>; SHARDS]> = OnceLock::new();
    CACHE.get_or_init(|| std::array::from_fn(|_| Mutex::default()))
}

fn shard_of(key: &Key) -> usize {
    let seed = match key.source {
        Source::File { generation, offset, .. } => offset ^ generation.wrapping_mul(0x9e37_79b9_7f4a_7c15),
        Source::Memory(bytes) => u64::from_le_bytes(bytes[..8].try_into().unwrap_or_default()),
    };
    (seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 60) as usize
}

fn lock(shard: &Mutex<Shard>) -> std::sync::MutexGuard<'_, Shard> {
    shard.lock().unwrap_or_else(|e| e.into_inner())
}

/// Since the start: hits, misses, bytes served, entries evicted, decodes not
/// kept over the aim, the misses' nanoseconds and decoded bytes; and the
/// bytes held now.
static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static SERVED: AtomicU64 = AtomicU64::new(0);
static EVICTED: AtomicU64 = AtomicU64::new(0);
static NOT_KEPT: AtomicU64 = AtomicU64::new(0);
static MISS_NS: AtomicU64 = AtomicU64::new(0);
static MISS_BYTES: AtomicU64 = AtomicU64::new(0);
static HELD: AtomicU64 = AtomicU64::new(0);

/// Runs `f` on shard `at`, keeping [`HELD`] and [`EVICTED`] up to date.
fn with_shard<R>(at: usize, f: impl FnOnce(&mut Shard) -> (R, u64)) -> R {
    let mut shard = lock(&shards()[at]);
    let before = shard.used;
    let (out, evicted) = f(&mut shard);
    let after = shard.used;
    drop(shard);
    if after >= before {
        HELD.fetch_add((after - before) as u64, Relaxed);
    } else {
        HELD.fetch_sub((before - after) as u64, Relaxed);
    }
    if evicted > 0 {
        EVICTED.fetch_add(evicted, Relaxed);
    }
    out
}

/// What [`find`] found.
pub(super) enum Found {
    /// The decoded bytes (at most the destination's size).
    Hit(Arc<[u8]>),
    /// Not held: decode as before, hand the bytes to [`Miss::keep`] and, once
    /// the request has succeeded, call [`Miss::done`].
    Miss(Miss),
}

/// A read not held ([`Found::Miss`]).
pub(super) struct Miss {
    key: Key,
    at: usize,
    budget: usize,
    admit: bool,
    started: std::time::Instant,
    copy: Option<Arc<[u8]>>,
}

impl Miss {
    /// The decoded bytes, as written to the destination (the first time a
    /// destination is written, if more than once).
    pub(super) fn keep(&mut self, decoded: &[u8]) {
        if self.admit && self.copy.is_none() {
            self.copy = Some(Arc::from(decoded));
        }
    }

    /// The request succeeded: its bytes are kept (if [`Miss::keep`] had them).
    pub(super) fn done(self) {
        let Some(copy) = self.copy else {
            return;
        };
        MISS_NS.fetch_add(self.started.elapsed().as_nanos() as u64, Relaxed);
        MISS_BYTES.fetch_add(copy.len() as u64, Relaxed);
        let (key, budget) = (self.key, self.budget);
        with_shard(self.at, |shard| ((), shard.insert(key, copy, budget)));
    }
}

/// The request's key, if it is one the cache serves (plain zlib, from a file
/// or memory, to an address or pages, of 4 KiB to 4 MiB).
fn key_of(request: &Request) -> Option<Key> {
    let options = request.options & !(MEMORY_SOURCE | PAGE_DESTINATION);
    let size = request.destination_size;
    if options != ZLIB || !(SMALLEST..=LARGEST).contains(&size) || request.source_size == 0 || request.source.is_null() {
        return None;
    }
    let source = if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `source_size` bytes until completion.
        let bytes = unsafe { std::slice::from_raw_parts(request.source.cast::<u8>(), request.source_size as usize) };
        Source::Memory(*blake3::hash(bytes).as_bytes())
    } else {
        // SAFETY: a file object we created; the title keeps it open until the
        // request completes.
        let file = unsafe { &*request.source.cast::<super::Instance<super::File>>() };
        Source::File { generation: file.state.generation, offset: request.offset, bytes: request.source_size }
    };
    Some(Key { source, size })
}

/// The decoded bytes of `request` if held; `None` with the cache off or for
/// a request it does not serve.
pub(super) fn find(request: &Request) -> Option<Found> {
    #[cfg(test)]
    let budget = match TEST_BUDGET.get() {
        0 => shard_budget(),
        forced => forced,
    };
    #[cfg(not(test))]
    let budget = shard_budget();
    if budget == 0 {
        return None;
    }
    say();
    find_with(request, budget, aim_level())
}

#[cfg(test)]
thread_local! {
    /// Tests: a shard budget on this thread alone (0: the switch's).
    pub(super) static TEST_BUDGET: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn find_with(request: &Request, budget: usize, level: u8) -> Option<Found> {
    if request.destination_size as usize > budget {
        return None;
    }
    let key = key_of(request)?;
    let at = shard_of(&key);
    let (admit, keep) = aim_policy(level, budget);
    let hit = with_shard(at, |shard| {
        let evicted = if shard.used > keep { shard.trim(keep) } else { 0 };
        (shard.get(&key), evicted)
    });
    if let Some(bytes) = hit {
        HITS.fetch_add(1, Relaxed);
        SERVED.fetch_add(bytes.len() as u64, Relaxed);
        return Some(Found::Hit(bytes));
    }
    MISSES.fetch_add(1, Relaxed);
    if !admit {
        NOT_KEPT.fetch_add(1, Relaxed);
    }
    Some(Found::Miss(Miss { key, at, budget, admit, started: std::time::Instant::now(), copy: None }))
}

/// Every 10 s while on: the line, over the last 10 s but for what is held.
/// Over the aim, every shard is trimmed to its share too (those no request
/// touches would keep their bytes otherwise).
fn say() {
    static SAID_S: AtomicU64 = AtomicU64::new(0);
    static LAST: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
    let now = super::counts::now_us() / 1_000_000;
    let said = SAID_S.load(Relaxed);
    if said == 0 {
        let _ = SAID_S.compare_exchange(0, now.max(1), Relaxed, Relaxed);
        return;
    }
    if now < said + 10 || SAID_S.compare_exchange(said, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let level = aim_level();
    let (_, keep) = aim_policy(level, shard_budget());
    for at in 0..SHARDS {
        with_shard(at, |shard| ((), if shard.used > keep { shard.trim(keep) } else { 0 }));
    }
    let totals = [&HITS, &MISSES, &SERVED, &EVICTED, &NOT_KEPT, &MISS_BYTES].map(|a| a.load(Relaxed));
    let d: [u64; 6] = std::array::from_fn(|i| totals[i].saturating_sub(LAST[i].swap(totals[i], Relaxed)));
    let [hits, misses, served, evicted, not_kept, _] = d;
    // (The misses' cost a byte since the start: a file read and an inflate.)
    let ns_a_byte = MISS_NS.load(Relaxed) as f64 / totals[5].max(1) as f64;
    tracing::info!(
        hits,
        misses,
        served_mb = served >> 20,
        held_mb = HELD.load(Relaxed) >> 20,
        budget_mb = (shard_budget() * SHARDS) >> 20,
        evicted,
        not_kept_over_ram_aim = not_kept,
        ram_aim_level = level,
        saved_ms_estimate = format_args!("{:.0}", served as f64 * ns_a_byte / 1e6),
        "dstorage: decoded zlib reads kept in RAM, last 10 s (MUD_INFLATE_CACHE_MB)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(i: u64) -> Key {
        Key { source: Source::File { generation: i, offset: 0, bytes: 4 }, size: 8 }
    }

    fn bytes(fill: u8, n: usize) -> Arc<[u8]> {
        Arc::from(vec![fill; n])
    }

    /// Second chance: a used entry survives a sweep that evicts the unused;
    /// a copy handed out stays whole after its entry is evicted.
    #[test]
    fn second_chance_keeps_hot_entries_and_handed_out_copies_survive() {
        let mut cache = Shard::default();
        for i in 0..2 {
            cache.insert(key(i), bytes(i as u8, 8), 16);
        }
        let hold = cache.get(&key(0)).unwrap();
        assert_eq!(cache.insert(key(2), bytes(2, 8), 16), 1);
        assert!(cache.get(&key(1)).is_none(), "the unused one went");
        assert!(cache.get(&key(0)).is_some(), "the used one stayed");
        for i in 3..9 {
            cache.insert(key(i), bytes(i as u8, 8), 16);
        }
        assert_eq!(&hold[..], &[0; 8]);
        assert_eq!(cache.used, 16);
        assert_eq!(cache.order.len(), cache.data.len());
    }

    /// A key held keeps its first value and is charged once; a value larger
    /// than the budget is not kept.
    #[test]
    fn a_key_is_kept_once_and_nothing_over_the_budget() {
        let mut cache = Shard::default();
        for _ in 0..4 {
            cache.insert(key(1), bytes(3, 8), 8);
        }
        assert_eq!((cache.used, cache.order.len()), (8, 1));
        cache.insert(key(3), bytes(0, 9), 8);
        assert!(cache.get(&key(3)).is_none());
        assert_eq!(&cache.get(&key(1)).unwrap()[..], &[3; 8]);
    }

    /// Over the RAM aim: nothing new kept; trimmed to half, then to nothing.
    #[test]
    fn the_ram_aim_stops_admission_and_shrinks_the_cache() {
        assert_eq!(aim_policy(0, 100), (true, 100));
        assert_eq!(aim_policy(1, 100), (false, 100));
        assert_eq!(aim_policy(2, 100), (false, 50));
        assert_eq!(aim_policy(3, 100), (false, 0));
        let mut cache = Shard::default();
        for i in 0..4 {
            cache.insert(key(i), bytes(0, 8), 32);
        }
        cache.get(&key(0));
        assert_eq!(cache.trim(16), 2);
        assert_eq!(cache.used, 16);
        assert!(cache.get(&key(0)).is_none(), "trimmed oldest first, used or not");
        assert_eq!(cache.trim(0), 2);
        assert_eq!((cache.used, cache.data.len(), cache.order.len()), (0, 0, 0));
    }

    #[test]
    fn the_switch_reads_as_meant() {
        assert_eq!(budget_mb_of(Some("off")), 0);
        assert_eq!(budget_mb_of(Some(" off ")), 0);
        assert_eq!(budget_mb_of(Some("0")), 0);
        assert_eq!(budget_mb_of(Some(" 384 ")), 384);
        assert_eq!(budget_mb_of(Some("128")), 128);
        assert_eq!(budget_mb_of(Some("99999")), MOST_MB);
    }

    /// On by default since 2026-12-13: unset (or empty, or not a number),
    /// 384 MB.
    #[test]
    fn the_cache_is_on_by_default_at_384_mb() {
        assert_eq!(budget_mb_of(None), 384);
        assert_eq!(budget_mb_of(Some("")), 384);
        assert_eq!(budget_mb_of(Some("yes")), 384);
        assert_eq!(DEFAULT_MB, 384);
    }

    /// Keys differ by the open, the range and the destination's size.
    #[test]
    fn opens_ranges_and_sizes_are_different_keys() {
        let file = |generation, offset, bytes| Key { source: Source::File { generation, offset, bytes }, size: 8192 };
        let one = file(1, 0, 100);
        assert_ne!(one, file(2, 0, 100), "another open of the same file");
        assert_ne!(one, file(1, 65536, 100));
        assert_ne!(one, file(1, 0, 101));
        assert_ne!(one, Key { size: 4096, ..one });
        assert_ne!(next_generation(), next_generation());
    }

    fn memory_request(source: &[u8], destination_size: u32) -> Request {
        Request {
            options: ZLIB | MEMORY_SOURCE,
            destination: std::ptr::null_mut(),
            page_offset: 0,
            destination_size,
            source: source.as_ptr().cast(),
            offset: 0,
            source_size: source.len() as u32,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        }
    }

    fn zlib(data: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; zlib_rs::compress_bound(data.len())];
        let (packed, rc) = zlib_rs::compress_slice(&mut buf, data, zlib_rs::DeflateConfig::new(6));
        assert_eq!(rc, zlib_rs::ReturnCode::Ok);
        packed.to_vec()
    }

    /// A memory source is known by its bytes: the same bytes again hit, the
    /// same address with other bytes misses (never the stale answer); a miss
    /// not handed its bytes, or failed, keeps nothing; BCPack, raw and sizes
    /// out of range are not served.
    #[test]
    fn a_memory_source_changed_in_place_is_never_answered_from_the_old_bytes() {
        let budget = MIB;
        let mut source = zlib(&[0x41; 8192]);
        let other = zlib(&[0x42; 8192]);
        // Same length, so the address and size alone would not tell them apart.
        source.resize(source.len().max(other.len()), 0);
        let mut other = other;
        other.resize(source.len(), 0);
        let request = memory_request(&source, 8192);
        let Some(Found::Miss(mut miss)) = find_with(&request, budget, 0) else { panic!("first: a miss") };
        let mut out = vec![0; 8192];
        let n = super::super::inflate(&source, &mut out).unwrap();
        miss.keep(&out[..n]);
        miss.keep(&[9; 3]); // a second write of the destination: the first kept
        miss.done();
        let Some(Found::Hit(hit)) = find_with(&request, budget, 0) else { panic!("again: a hit") };
        assert_eq!(&hit[..], &[0x41; 8192][..]);
        // The same buffer, other bytes.
        source.copy_from_slice(&other);
        let request = memory_request(&source, 8192);
        let Some(Found::Miss(miss)) = find_with(&request, budget, 0) else { panic!("changed: a miss") };
        drop(miss); // failed: nothing kept
        assert!(matches!(find_with(&request, budget, 0), Some(Found::Miss(_))));
        // Over the aim: a miss is not kept.
        let Some(Found::Miss(mut miss)) = find_with(&request, budget, 1) else { panic!() };
        miss.keep(&[0x42; 8192]);
        miss.done();
        assert!(matches!(find_with(&request, budget, 0), Some(Found::Miss(_))));
        // Not served.
        for (options, size) in [(ZLIB | MEMORY_SOURCE | (7 << 1), 8192), (MEMORY_SOURCE, 8192), (ZLIB | MEMORY_SOURCE, 4095)] {
            let mut r = memory_request(&source, size);
            r.options = options;
            assert!(find_with(&r, budget, 0).is_none(), "{options:#x} {size}");
        }
        let r = memory_request(&source, LARGEST + 1);
        assert!(find_with(&r, usize::MAX, 0).is_none());
        assert!(find_with(&memory_request(&source, 8192), 4096, 0).is_none(), "larger than a shard");
    }

    /// Through the request path: the second read of the same bytes is
    /// written from RAM, byte for byte; the source changed in place is
    /// decoded anew; a bad stream fails both times and is never kept.
    #[test]
    fn requests_are_served_from_ram_and_never_stale() {
        TEST_BUDGET.set(MIB);
        let plain: Vec<u8> = (0..20_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut source = zlib(&plain);
        let run = |source: &[u8]| {
            let mut out = vec![0u8; plain.len()];
            let mut r = memory_request(source, out.len() as u32);
            r.destination = out.as_mut_ptr().cast();
            (super::super::execute(&r), out)
        };
        let hits = HITS.load(Relaxed);
        assert_eq!(run(&source), (Ok(()), plain.clone()));
        assert_eq!(run(&source), (Ok(()), plain.clone()));
        assert!(HITS.load(Relaxed) > hits, "the second from RAM");
        let other: Vec<u8> = plain.iter().map(|b| b ^ 0x55).collect();
        let packed = zlib(&other);
        if packed.len() == source.len() {
            source.copy_from_slice(&packed);
        } else {
            source = packed;
        }
        assert_eq!(run(&source), (Ok(()), other.clone()));
        let mut bad = source.clone();
        *bad.last_mut().unwrap() ^= 1;
        for _ in 0..2 {
            assert_eq!(run(&bad).0, Err(super::super::INVALID_DATA));
        }
        TEST_BUDGET.set(0);
    }

    /// A file's reads are known by its open: a new open of the same file
    /// never finds the reads of the one before.
    #[test]
    fn a_file_read_is_known_by_its_open() {
        let path = std::env::temp_dir().join(format!("mud-inflate-cache-{}.bin", std::process::id()));
        std::fs::write(&path, zlib(&[7; 8192])).unwrap();
        let open = || super::super::Instance {
            base: super::super::Object::new("dstorage file", &super::super::FILE_VTABLE),
            refs: std::sync::atomic::AtomicU32::new(1),
            state: super::super::File {
                files: super::super::Files::open_for_test(path.to_str().unwrap(), super::super::Io::One),
                id: None,
                kept: OnceLock::new(),
                generation: next_generation(),
                traced: None,
            },
        };
        let (first, second) = (open(), open());
        let request = |file: &super::super::Instance<super::super::File>| Request {
            options: ZLIB,
            destination: std::ptr::null_mut(),
            page_offset: 0,
            destination_size: 8192,
            source: std::ptr::from_ref(file).cast(),
            offset: 0,
            source_size: 64,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        let Some(Found::Miss(mut miss)) = find_with(&request(&first), MIB, 0) else { panic!() };
        miss.keep(&[7; 8192]);
        miss.done();
        assert!(matches!(find_with(&request(&first), MIB, 0), Some(Found::Hit(_))));
        assert!(matches!(find_with(&request(&second), MIB, 0), Some(Found::Miss(_))));
        let mut moved = request(&first);
        moved.offset = 1;
        assert!(matches!(find_with(&moved, MIB, 0), Some(Found::Miss(_))));
        drop((first, second));
        let _ = std::fs::remove_file(&path);
    }
}
