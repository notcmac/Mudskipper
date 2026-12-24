//! The loading ahead's warm set (the learning plan's A4, 2026-12-23): store records read ahead
//! into RAM by the `cmac-library` thread ([`super::prefetch`]), served by `execute` before the
//! disk store is asked.
//!
//! - **Exact:** an entry holds a store record read through the store's one read-by-key helper
//!   (`store::read_owned`: magic, key and CRC checked). At serve time the key must equal the
//!   request's (all 48 bytes), the record's path the request's file, and the bytes' CRC the one
//!   taken when read; any difference drops the entry (counted) and the disk store answers, so a
//!   warm hit writes exactly the bytes a store hit would.
//! - **Never waits:** a key being read ahead right now is not waited for (counted as raced,
//!   "landed late"); the store answers.
//! - **Room:** a budget by the PC's RAM ([`super::prefetch::tier_bytes`]); past it, served entries
//!   go first, then those of cells no longer wanted (waste), then the lowest scores, down to 90%.
//!   A new entry worth less than what it would push out is refused. Emptied while the PC is
//!   short of memory (`reclaim`, with the in-memory zlib cache).
//!
//! Off (the default; the library or the loading ahead off, NVIDIA's default): [`take`] is one
//! relaxed load, and nothing is made.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use super::stats::Served;
use super::store::{self, Key, Stored, Wanted};

const SHARDS: usize = 8;

/// One record read ahead.
pub(super) struct WarmEntry {
    key: Key,
    record: Vec<u8>,
    start: usize,
    crc: u32,
    pub(super) cell: u32,
    read_at: Instant,
}

impl WarmEntry {
    /// `record` as `store::read_owned` gave it (`Owned::into_parts`).
    pub(super) fn new(key: Key, (record, start): (Vec<u8>, usize), cell: u32, read_at: Instant) -> WarmEntry {
        let start = start.min(record.len());
        let crc = zlib_rs::crc32::crc32(0, &record[start..]);
        WarmEntry { key, record, start, crc, cell, read_at }
    }

    pub(super) fn bytes(&self) -> &[u8] {
        &self.record[self.start..]
    }

    fn checks(&self, wanted: &Wanted<'_>) -> bool {
        self.key == *wanted.key() && wanted.names(&self.record, self.start) && self.crc_ok()
    }

    /// The bytes still have the CRC they were read with (RAM held for seconds in a process that
    /// has seen writes past buffers before).
    fn crc_ok(&self) -> bool {
        zlib_rs::crc32::crc32(0, self.bytes()) == self.crc
    }
}

struct Slot {
    entry: Arc<WarmEntry>,
    score: f32,
    /// Since when its cell is not wanted (none: wanted).
    unwanted: Option<Instant>,
    served: Option<Instant>,
}

#[derive(Default)]
struct Shard {
    /// By the store's short key; the whole key is compared on use.
    map: HashMap<u64, Slot>,
}

/// The counts, from the workers (hits, raced, store hits not warm) and the thread (the rest).
#[derive(Default)]
pub(super) struct Counts {
    pub(super) warm_hits: AtomicU64,
    pub(super) warm_hit_bytes: AtomicU64,
    /// Store hits that were not warm (A4 had not read them).
    pub(super) store_not_warm: AtomicU64,
    /// Asked while being read ahead ("landed late").
    pub(super) raced: AtomicU64,
    /// Failed their check when served, or when read ahead.
    pub(super) bad: AtomicU64,
    pub(super) read: AtomicU64,
    pub(super) read_bytes: AtomicU64,
    /// Dropped never used ("unused"), and their bytes (the waste).
    pub(super) unused: AtomicU64,
    pub(super) waste_bytes: AtomicU64,
    /// Dropped after use.
    pub(super) used: AtomicU64,
    /// Given back while memory was short.
    pub(super) released_bytes: AtomicU64,
    /// Refused for want of room (worth less than what was there).
    pub(super) refused: AtomicU64,
    /// The ms between read and serve, summed over the hits ("landed early" by how much).
    pub(super) lead_ms: AtomicU64,
}

pub(super) struct Warm {
    shards: [Mutex<Shard>; SHARDS],
    /// The short key being read ahead now (0: none; one read at a time).
    in_flight: AtomicU64,
    budget: AtomicUsize,
    held: AtomicUsize,
    pub(super) counts: Counts,
}

static WARM_ON: AtomicBool = AtomicBool::new(false);
static WARM: OnceLock<Warm> = OnceLock::new();

/// The warm set, on, with `budget` bytes (the library thread, once).
pub(super) fn turn_on(budget: usize) -> &'static Warm {
    let warm = WARM.get_or_init(|| Warm::new(budget));
    WARM_ON.store(true, Relaxed);
    warm
}

fn shard_of(short: u64) -> usize {
    (short >> 61) as usize % SHARDS
}

impl Warm {
    pub(super) fn new(budget: usize) -> Warm {
        Warm {
            shards: std::array::from_fn(|_| Mutex::new(Shard::default())),
            in_flight: AtomicU64::new(0),
            budget: AtomicUsize::new(budget),
            held: AtomicUsize::new(0),
            counts: Counts::default(),
        }
    }

    fn shard(&self, short: u64) -> MutexGuard<'_, Shard> {
        self.shards[shard_of(short)].lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn held(&self) -> usize {
        self.held.load(Relaxed)
    }

    pub(super) fn budget(&self) -> usize {
        self.budget.load(Relaxed)
    }

    pub(super) fn contains(&self, short: u64) -> bool {
        self.shard(short).map.contains_key(&short)
    }

    pub(super) fn reading(&self, short: u64) {
        self.in_flight.store(short, Relaxed);
    }

    pub(super) fn read_done(&self) {
        self.in_flight.store(0, Relaxed);
    }

    /// The entry for `wanted` if it is warm and checks: marked served and counted. A key being
    /// read ahead now is not waited for (raced).
    pub(super) fn take(&self, wanted: &Wanted<'_>, now: Instant) -> Option<Arc<WarmEntry>> {
        let short = store::short_key(wanted.key());
        if short != 0 && self.in_flight.load(Relaxed) == short {
            self.counts.raced.fetch_add(1, Relaxed);
            return None;
        }
        let entry = {
            let mut shard = self.shard(short);
            let slot = shard.map.get_mut(&short)?;
            if slot.entry.key != *wanted.key() {
                return None;
            }
            if !slot.entry.checks(wanted) {
                let gone = shard.map.remove(&short)?;
                self.held.fetch_sub(gone.entry.record.len(), Relaxed);
                self.counts.bad.fetch_add(1, Relaxed);
                return None;
            }
            if slot.served.is_none() {
                slot.served = Some(now);
                self.counts.lead_ms.fetch_add(now.saturating_duration_since(slot.entry.read_at).as_millis() as u64, Relaxed);
            }
            slot.entry.clone()
        };
        self.counts.warm_hits.fetch_add(1, Relaxed);
        self.counts.warm_hit_bytes.fetch_add(entry.bytes().len() as u64, Relaxed);
        Some(entry)
    }

    /// Adds an entry with `score`, making room first (down to 90% of the budget when full);
    /// false when refused (no room, or worth less than what it would push out).
    pub(super) fn insert(&self, short: u64, entry: WarmEntry, score: f32) -> bool {
        let size = entry.record.len();
        let budget = self.budget();
        if size > budget / 4 {
            self.counts.refused.fetch_add(1, Relaxed);
            return false;
        }
        if self.held() + size > budget && !self.make_room(size, score) {
            self.counts.refused.fetch_add(1, Relaxed);
            return false;
        }
        let mut shard = self.shard(short);
        let old = shard.map.insert(short, Slot { entry: Arc::new(entry), score, unwanted: None, served: None });
        self.held.fetch_add(size, Relaxed);
        if let Some(old) = old {
            self.held.fetch_sub(old.entry.record.len(), Relaxed);
        }
        self.counts.read.fetch_add(1, Relaxed);
        self.counts.read_bytes.fetch_add(size as u64, Relaxed);
        true
    }

    /// Drops down to 90% of the budget less `size`: served first, then unwanted, then the
    /// lowest scores; false if that would push out an unserved entry worth more than `score`.
    fn make_room(&self, size: usize, score: f32) -> bool {
        let target = (self.budget() / 10 * 9).saturating_sub(size);
        // (class: 0 served, 1 unwanted, 2 wanted; score; when read; short key)
        let mut all: Vec<(u8, f32, Instant, u64, usize)> = Vec::new();
        for shard in &self.shards {
            let shard = shard.lock().unwrap_or_else(|e| e.into_inner());
            for (short, s) in &shard.map {
                let class = if s.served.is_some() { 0 } else if s.unwanted.is_some() { 1 } else { 2 };
                all.push((class, s.score, s.entry.read_at, *short, s.entry.record.len()));
            }
        }
        all.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)).then(a.3.cmp(&b.3)));
        let mut held = self.held();
        let mut go = Vec::new();
        for (class, s, _, short, len) in all {
            if held <= target {
                break;
            }
            if class == 2 && s >= score {
                return false;
            }
            go.push(short);
            held = held.saturating_sub(len);
        }
        if held > target && held + size > self.budget() {
            return false;
        }
        for short in go {
            self.drop_one(short);
        }
        true
    }

    fn drop_one(&self, short: u64) {
        let gone = self.shard(short).map.remove(&short);
        if let Some(slot) = gone {
            self.held.fetch_sub(slot.entry.record.len(), Relaxed);
            self.count_drop(&slot);
        }
    }

    fn count_drop(&self, slot: &Slot) {
        if slot.served.is_some() {
            self.counts.used.fetch_add(1, Relaxed);
        } else {
            self.counts.unused.fetch_add(1, Relaxed);
            self.counts.waste_bytes.fetch_add(slot.entry.record.len() as u64, Relaxed);
        }
    }

    /// Each tick: scores by the cells wanted now (`score` none: not wanted); unserved entries
    /// whose cell has not been wanted for `stale` go (waste), served ones older than `served`
    /// go (used).
    pub(super) fn sweep(&self, now: Instant, score: &dyn Fn(u32) -> Option<f32>, stale: std::time::Duration, served: std::time::Duration) {
        for shard in &self.shards {
            let mut shard = shard.lock().unwrap_or_else(|e| e.into_inner());
            let mut freed = 0;
            shard.map.retain(|_, s| {
                match score(s.entry.cell) {
                    Some(v) => {
                        s.score = v;
                        s.unwanted = None;
                    }
                    None => {
                        s.score = 0.0;
                        s.unwanted.get_or_insert(now);
                    }
                }
                let keep = match (s.served, s.unwanted) {
                    (Some(at), _) => now.saturating_duration_since(at) < served,
                    (None, Some(at)) => now.saturating_duration_since(at) < stale,
                    (None, None) => true,
                };
                if !keep {
                    freed += s.entry.record.len();
                    self.count_drop(s);
                }
                keep
            });
            self.held.fetch_sub(freed, Relaxed);
        }
    }

    /// Empties the set (memory short; the run's end).
    pub(super) fn release(&self) {
        for shard in &self.shards {
            let gone = std::mem::take(&mut shard.lock().unwrap_or_else(|e| e.into_inner()).map);
            let bytes: usize = gone.values().map(|s| s.entry.record.len()).sum();
            self.held.fetch_sub(bytes, Relaxed);
            self.counts.released_bytes.fetch_add(bytes as u64, Relaxed);
            // (Freed outside the lock.)
            drop(gone);
        }
    }
}

/// What `execute` writes from: a warm entry or the disk store's record.
pub(super) enum Hit {
    Warm(Arc<WarmEntry>),
    Disk(Stored),
}

impl Hit {
    pub(super) fn bytes(&self) -> &[u8] {
        match self {
            Hit::Warm(e) => e.bytes(),
            Hit::Disk(s) => s.bytes(),
        }
    }

    pub(super) fn served(&self) -> Served {
        match self {
            Hit::Warm(_) => Served::Warm,
            Hit::Disk(_) => Served::Stored,
        }
    }
}

/// `execute`'s lookup (a worker): the warm entry for `wanted`, else the disk store's record.
/// With the loading ahead off, one relaxed load before the store as before.
pub(super) fn hit(wanted: &Wanted<'_>) -> Option<Hit> {
    if !WARM_ON.load(Relaxed) {
        return wanted.get().map(Hit::Disk);
    }
    let warm = WARM.get()?;
    if let Some(entry) = warm.take(wanted, Instant::now()) {
        // A use for the library's learning, as a store hit is.
        store::note_used(wanted.key());
        return Some(Hit::Warm(entry));
    }
    let stored = wanted.get()?;
    warm.counts.store_not_warm.fetch_add(1, Relaxed);
    Some(Hit::Disk(stored))
}

/// Memory is short (`reclaim`): the warm set given back with the zlib cache.
pub(super) fn release() {
    if let Some(warm) = WARM.get() {
        warm.release();
    }
}

/// The warm set while on.
pub(super) fn on() -> Option<&'static Warm> {
    WARM_ON.load(Relaxed).then(|| WARM.get()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn key(n: u8) -> Key {
        let mut b = [0u8; 48];
        b[0] = n;
        b[47] = 0xaa;
        Key::raw(b)
    }

    fn entry(n: u8, len: usize, cell: u32, at: Instant) -> (u64, WarmEntry) {
        let k = key(n);
        (store::short_key(&k), WarmEntry::new(k, (vec![n; len], 8), cell, at))
    }

    #[test]
    fn entries_hold_the_records_bytes_and_their_crc() {
        let (_, e) = entry(3, 100, 1, Instant::now());
        assert_eq!(e.bytes(), &[3u8; 92][..]);
        assert_eq!(e.crc, zlib_rs::crc32::crc32(0, &[3u8; 92]));
        assert!(e.crc_ok());
    }

    /// A byte changed in RAM after the read fails the serve-time check (the entry is then
    /// dropped and the disk store answers).
    #[test]
    fn a_changed_byte_fails_the_serve_time_check() {
        let (_, mut e) = entry(4, 64, 1, Instant::now());
        e.record[40] ^= 1;
        assert!(!e.crc_ok());
    }

    #[test]
    fn room_goes_served_first_then_unwanted_then_lowest_score_and_a_worse_entry_is_refused() {
        let t = Instant::now();
        let warm = Warm::new(800);
        for (n, score) in [(1, 0.9), (2, 0.5), (3, 0.7), (4, 0.8)] {
            let (s, e) = entry(n, 200, u32::from(n), t);
            assert!(warm.insert(s, e, score));
        }
        assert_eq!(warm.held(), 800);
        // 1 served, 3's cell no longer wanted.
        warm.shard(store::short_key(&key(1))).map.get_mut(&store::short_key(&key(1))).unwrap().served = Some(t);
        warm.sweep(t, &|c| (c != 3).then_some([0.0, 0.9, 0.5, 0.0, 0.8][c as usize]), Duration::from_secs(30), Duration::from_secs(10));
        // Full: down to 90% less 200 = 520: drop 1 (served), then 3 (unwanted).
        let (s, e) = entry(5, 200, 5, t);
        assert!(warm.insert(s, e, 0.6));
        assert!(!warm.contains(store::short_key(&key(1))) && !warm.contains(store::short_key(&key(3))));
        assert!(warm.contains(store::short_key(&key(2))));
        assert_eq!((warm.counts.used.load(Relaxed), warm.counts.unused.load(Relaxed)), (1, 1));
        assert_eq!(warm.counts.waste_bytes.load(Relaxed), 200, "waste is only the unserved drop");
        // Full of wanted entries worth more than 0.1: refused.
        let (s, e) = entry(6, 200, 6, t);
        assert!(warm.insert(s, e, 0.95), "room left");
        let (s, e) = entry(7, 200, 7, t);
        assert!(!warm.insert(s, e, 0.1), "every wanted entry is worth more");
        assert_eq!(warm.counts.refused.load(Relaxed), 1);
        assert!(warm.contains(store::short_key(&key(2))), "nothing went for the refused one");
        let (s, e) = entry(8, 300, 8, t);
        assert!(!warm.insert(s, e, 1.0), "over a quarter of the budget");
    }

    #[test]
    fn sweep_drops_stale_unwanted_as_waste_and_old_served_as_used() {
        let t = Instant::now();
        let warm = Warm::new(1 << 20);
        for n in 1..=3 {
            let (s, e) = entry(n, 100, u32::from(n), t);
            warm.insert(s, e, 0.5);
        }
        warm.shard(store::short_key(&key(3))).map.get_mut(&store::short_key(&key(3))).unwrap().served = Some(t);
        let wanted = |c: u32| (c == 1).then_some(1.0);
        warm.sweep(t, &wanted, Duration::from_secs(30), Duration::from_secs(10));
        assert_eq!(warm.held(), 300, "nothing old enough yet");
        warm.sweep(t + Duration::from_secs(31), &wanted, Duration::from_secs(30), Duration::from_secs(10));
        assert_eq!(warm.held(), 100);
        assert_eq!((warm.counts.unused.load(Relaxed), warm.counts.used.load(Relaxed)), (1, 1));
        warm.release();
        assert_eq!((warm.held(), warm.counts.released_bytes.load(Relaxed)), (0, 100));
    }

    #[test]
    fn off_serves_nothing_warm() {
        assert!(on().is_none());
    }
}
