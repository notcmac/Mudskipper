//! Mip levels kept on the card after the pager takes their memory back
//! (`MUD_PAGER_CARD_CACHE=1`; off by default; Stage 5b of the engine
//! exchange, from larp's on-card texture store).
//!
//! **What larp does.** Larp holds a streamed texture's levels on the card
//! under a handle, never in title memory, and indexes every complete such
//! texture by what names its content (its mip file, the texture's index in
//! it, its first level: `larp_gpu::mips` `Store`). When the title lets the
//! handle go the texture is kept, and when the same levels are asked for
//! again, at whatever address, the kept texture is shown: no read, no
//! detiling, no upload, no card copy.
//!
//! **What is done here.** In Mudskipper the levels live in the pager's arena
//! as title memory (`MUD_PAGER`, `mudskipper_hle::pager`), and the host copy
//! of a texture placed there belongs to the title texture at that address
//! and description (`crate::resource`'s placed textures, kept for the run).
//! When the title streams a texture out and back in, the levels come back at
//! another address of the arena, the texture there is another one of ours,
//! and its host copy was made, detiled and uploaded anew while the old copy
//! stayed on the card for minutes under the old address, holding the same
//! texels.
//!
//! With the switch:
//! - **Kept.** When the pager gives a range of the arena back ([`released`],
//!   told by `crate::arena::set` before the decommit), the host copies of the
//!   placed textures whose memory starts in it are taken from them at the
//!   next submission ([`sweep`]) and kept here, by their description, the
//!   title level their level 0 is, and what they were last filled from: the
//!   first level and the digest of the title memory of the levels from it on
//!   (`HostTexture::holds`, the digest `crate::texture::unchanged` compares).
//!   Only copies whose fill is told by that digest, that are not made level
//!   by level (`crate::tiles`), not prefilled from the store of larger levels
//!   (`crate::texstore`), not written by the host, and with no upload of
//!   their own still on its way on the copy queue (`MUD_UPLOAD_AHEAD`).
//! - **Taken back.** Where a host copy is made for a placed texture in the
//!   arena ([`crate::resource`] `hosted_with`), the kept copies of the same
//!   description and first host level are asked: one whose digest is that of
//!   the memory there now, and whose fill covers the levels the texture's
//!   views show, becomes the new texture's host copy as it is. The heap
//!   texture pass then finds it holding the very bytes there
//!   (`crate::texture::unchanged`) and shows the slot at once, with no
//!   staging, detiling or upload. Two copies are not kept of one texture.
//! - **The limit.** Kept copies are the card's memory: while the card's use
//!   is under the sweep's line (`crate::vram::target_percent`) less a reserve
//!   ([`RESERVE_PERCENT`]), they stay; past it the longest kept go first
//!   ([`to_drop`]), and never more than a quarter of the budget is kept. A
//!   dropped copy is retired (freed once the submissions running now have
//!   finished).
//!
//! **Left out of larp's design**, which rests on what Mudskipper does not
//! have: handles in place of title memory (the title's nine other mip
//! functions, its view writers and the descriptor records replaced), the
//! reads of a found texture skipped (here the title's read still lands in the
//! arena, and is what the digest is taken of), the texture events of larp's
//! registry (`texevents`: uploads queued at the view's making, by device
//! method 0x230; here the heap texture pass's queue of written slots, upload
//! ahead and show-after serve that), streamed buffers as pieces of reserved
//! buffers (`pieces`, `sparse`: the title's buffer creation and its readers
//! rewritten) and placed textures cut from pooled heaps (`texheap`: here the
//! texture pool, `crate::pool`, `MUD_TEXTURE_POOL`, already does it).
//!
//! It needs the pager (`MUD_PAGER=1`, on by default again since 2026-12-07 at the user's word, as in the previous build; off from the 2026-12-06 evening merge, plan rule 1): without it there
//! is no arena, nothing is kept and the console says so once.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// Points of the budget under the sweep's line that the kept copies leave
/// free: they go before the sweep starts letting go of copies in use.
pub(crate) const RESERVE_PERCENT: u64 = 3;

/// Released ranges waiting for the next sweep, at most: past it the oldest
/// are forgotten (their copies are then not kept, as without the switch).
const RELEASED_MOST: usize = 1 << 16;

/// Whether the switch is on and the pager's arena can exist (read once).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if !crate::switch::on("MUD_PAGER_CARD_CACHE") {
            return false;
        }
        // The pager is on only with `MUD_PAGER=1` since the 2026-12-06
        // evening merge (plan rule 1), so anything else means it is off.
        // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
        if std::env::var("MUD_PAGER").is_ok_and(|v| v.trim() == "0") {
            tracing::info!(
                "card cache (MUD_PAGER_CARD_CACHE): does nothing: it keeps the pager's mip levels on the card, and the \
                 pager is off (MUD_PAGER=0)"
            );
            return false;
        }
        tracing::info!(
            "card cache (MUD_PAGER_CARD_CACHE): on: host copies of textures whose arena memory the pager takes back \
             are kept on the card, and shown again for the same levels at another address"
        );
        true
    })
}

/// Ranges of the arena given back since the last sweep.
static RELEASED: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
/// Whether [`RELEASED`] may hold anything (one load per submission without).
static ANY_RELEASED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The pager gives `[at, at + len)` of its arena back (before the decommit).
/// Cheap: noted for the next [`sweep`].
pub(crate) fn released(at: usize, len: usize) {
    if len == 0 || !on() {
        return;
    }
    let mut released = RELEASED.lock().unwrap_or_else(|e| e.into_inner());
    if released.len() >= RELEASED_MOST {
        let n = released.len() + 1 - RELEASED_MOST;
        released.drain(..n);
        COUNTS[FORGOTTEN].fetch_add(n as u64, Relaxed);
    }
    released.push((at as u64, (at + len) as u64));
    ANY_RELEASED.store(true, Relaxed);
}

/// Merges sorted ranges that meet or touch.
fn merged(mut ranges: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for (from, to) in ranges {
        match out.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => out.push((from, to)),
        }
    }
    out
}

/// What names a kept copy's place: the title texture's description (as
/// words) and the title level the copy's level 0 is.
pub(crate) type Key = ([u32; 14], u32);

/// A kept copy: from which title level on it was filled, the digest of the
/// title memory it was filled from, its bytes on the card, and when it was
/// kept (an order number).
struct Entry<T> {
    from: u32,
    digest: u128,
    bytes: u64,
    seq: u64,
    copy: T,
}

/// The kept copies by [`Key`], with the order they were kept in.
struct Store<T> {
    by_key: HashMap<Key, Vec<Entry<T>>>,
    order: BTreeMap<u64, Key>,
    bytes: u64,
    next: u64,
}

impl<T> Store<T> {
    fn new() -> Self {
        Store { by_key: HashMap::new(), order: BTreeMap::new(), bytes: 0, next: 0 }
    }

    fn count(&self) -> usize {
        self.order.len()
    }

    /// Keeps `copy`. One with the same key and digest already kept is given
    /// back (two are not kept of one texture).
    fn keep(&mut self, key: Key, from: u32, digest: u128, bytes: u64, copy: T) -> Option<T> {
        let seq = self.next;
        self.next += 1;
        let entries = self.by_key.entry(key).or_default();
        let old = entries.iter().position(|e| e.digest == digest && e.from == from).map(|i| entries.swap_remove(i));
        entries.push(Entry { from, digest, bytes, seq, copy });
        self.order.insert(seq, key);
        self.bytes += bytes;
        old.map(|old| {
            self.order.remove(&old.seq);
            self.bytes -= old.bytes;
            old.copy
        })
    }

    /// The first levels and digests of the copies kept of `key`, the latest
    /// kept first.
    fn candidates(&self, key: &Key) -> Vec<(u32, u128)> {
        let mut out: Vec<(u64, u32, u128)> =
            self.by_key.get(key).map_or_else(Vec::new, |e| e.iter().map(|e| (e.seq, e.from, e.digest)).collect());
        // Newest first (by key, as CI's clippy asks, 2026-12-06).
        out.sort_unstable_by_key(|e| std::cmp::Reverse(e.0));
        out.into_iter().map(|(_, from, digest)| (from, digest)).collect()
    }

    /// The kept copy of `key` for which `matches(from, digest)` holds, taken
    /// out.
    fn take(&mut self, key: &Key, matches: impl Fn(u32, u128) -> bool) -> Option<T> {
        let entries = self.by_key.get_mut(key)?;
        let i = entries.iter().position(|e| matches(e.from, e.digest))?;
        let e = entries.swap_remove(i);
        if entries.is_empty() {
            self.by_key.remove(key);
        }
        self.order.remove(&e.seq);
        self.bytes -= e.bytes;
        Some(e.copy)
    }

    /// The longest kept copies taken out until `at_least` bytes were (or
    /// none is left).
    fn drop_oldest(&mut self, at_least: u64) -> Vec<T> {
        let mut out = Vec::new();
        let mut dropped = 0;
        while dropped < at_least
            && let Some((seq, key)) = self.order.pop_first()
        {
            let Some(entries) = self.by_key.get_mut(&key) else { continue };
            let Some(i) = entries.iter().position(|e| e.seq == seq) else { continue };
            let e = entries.swap_remove(i);
            if entries.is_empty() {
                self.by_key.remove(&key);
            }
            self.bytes -= e.bytes;
            dropped += e.bytes;
            out.push(e.copy);
        }
        out
    }
}

/// The bytes of kept copies to drop with the card's budget `budget`, its use
/// `used` (which holds the kept copies' `kept` bytes) and the sweep's line at
/// `percent` of the budget: what brings the use under the line less
/// [`RESERVE_PERCENT`] points, and what is kept past a quarter of the budget;
/// with no budget known, what is past 512 MiB.
pub(crate) fn to_drop(budget: Option<u64>, used: u64, kept: u64, percent: u64) -> u64 {
    let Some(budget) = budget.filter(|&b| b > 0) else {
        return kept.saturating_sub(512 << 20);
    };
    let line = budget / 100 * percent.saturating_sub(RESERVE_PERCENT);
    let over_line = used.saturating_sub(line);
    let over_share = kept.saturating_sub(budget / 4);
    over_line.max(over_share).min(kept)
}

/// The counts for the line ([`line`]): since the last line.
const KEPT: usize = 0;
const KEPT_BYTES: usize = 1;
const TAKEN: usize = 2;
const TAKEN_BYTES: usize = 3;
const DROPPED: usize = 4;
const DROPPED_BYTES: usize = 5;
const RANGES: usize = 6;
const OTHER: usize = 7;
const NOT_KEPT: usize = 8;
const FORGOTTEN: usize = 9;
const SAME_TWICE: usize = 10;
const COUNTS_N: usize = 11;
static COUNTS: [AtomicU64; COUNTS_N] = [const { AtomicU64::new(0) }; COUNTS_N];

/// Kept copies now, and their bytes, for the line (and whether to look).
static NOW: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

#[cfg(windows)]
type Kept = std::sync::Arc<crate::resource::HostTexture>;

#[cfg(windows)]
static STORE: OnceLock<Mutex<Store<Kept>>> = OnceLock::new();

#[cfg(windows)]
fn store() -> std::sync::MutexGuard<'static, Store<Kept>> {
    STORE.get_or_init(|| Mutex::new(Store::new())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Once per submission, before it starts (`crate::resource::let_go_idle`):
/// the copies of the textures in the ranges given back are kept, and what
/// the card's room asks for is dropped. Nothing with the switch off.
#[cfg(windows)]
pub(crate) fn sweep() {
    if !on() {
        return;
    }
    if ANY_RELEASED.swap(false, Relaxed) {
        let ranges = std::mem::take(&mut *RELEASED.lock().unwrap_or_else(|e| e.into_inner()));
        let ranges = merged(ranges);
        COUNTS[RANGES].fetch_add(ranges.len() as u64, Relaxed);
        let mut taken = Vec::new();
        for (from, to) in ranges {
            crate::resource::take_released(from, to, &mut taken);
        }
        if !taken.is_empty() {
            let mut gone = Vec::new();
            {
                let mut store = store();
                for t in taken {
                    COUNTS[KEPT].fetch_add(1, Relaxed);
                    COUNTS[KEPT_BYTES].fetch_add(t.bytes, Relaxed);
                    if let Some(old) = store.keep(t.key, t.from, t.digest, t.bytes, t.copy) {
                        COUNTS[SAME_TWICE].fetch_add(1, Relaxed);
                        gone.push(old);
                    }
                }
                NOW[0].store(store.count() as u64, Relaxed);
                NOW[1].store(store.bytes, Relaxed);
            }
            for old in gone {
                crate::host::retire(old);
            }
        }
    }
    if NOW[0].load(Relaxed) > 0 {
        trim();
    }
    line();
}

/// Drops what the card's room asks for ([`to_drop`]).
#[cfg(windows)]
fn trim() {
    let memory = crate::host::host().and_then(|h| h.video_memory());
    let kept = NOW[1].load(Relaxed);
    let percent = if crate::vram::on() { crate::vram::target_percent() } else { 90 };
    let bytes = to_drop(memory.map(|[budget, ..]| budget), memory.map_or(0, |[_, used, ..]| used), kept, percent);
    if bytes == 0 {
        return;
    }
    let gone = {
        let mut store = store();
        let gone = store.drop_oldest(bytes);
        NOW[0].store(store.count() as u64, Relaxed);
        NOW[1].store(store.bytes, Relaxed);
        gone
    };
    for copy in gone {
        COUNTS[DROPPED].fetch_add(1, Relaxed);
        COUNTS[DROPPED_BYTES].fetch_add(copy.host_bytes(), Relaxed);
        crate::host::retire(copy);
    }
}

/// A copy taken from a placed texture whose memory the pager took back
/// (`crate::resource::take_released`), for the store.
#[cfg(windows)]
pub(crate) struct Taken {
    pub(crate) key: Key,
    pub(crate) from: u32,
    pub(crate) digest: u128,
    pub(crate) bytes: u64,
    pub(crate) copy: Kept,
}

/// A copy that could not be kept (its fill not told by a digest, made level
/// by level, written by the host, ...): counted.
#[cfg(windows)]
pub(crate) fn not_kept() {
    COUNTS[NOT_KEPT].fetch_add(1, Relaxed);
}

/// Whether anything is kept (one load).
#[cfg(windows)]
#[inline]
pub(crate) fn any() -> bool {
    NOW[0].load(Relaxed) > 0
}

/// The kept copy of `key` filled from the bytes now at `memory` (the levels
/// from its fill's first level on, laid out from the start of the memory, as
/// `layout` places them), whose fill covers the title levels from `shown`
/// on; taken out. `None` when nothing kept matches.
#[cfg(windows)]
pub(crate) fn take(
    key: &Key,
    memory: *const u8,
    layout: &mudskipper_formats::texture::Layout,
    shown: u32,
) -> Option<Kept> {
    if !on() || !any() {
        return None;
    }
    // What is kept of `key` (a look under the lock), then the memory here
    // read with no lock held, once for each first level a kept fill has.
    let kept = store().candidates(key);
    let mut here: Vec<(u32, Option<u128>)> = Vec::new();
    let mut other = 0u64;
    let mut wanted = None;
    for (from, digest) in kept {
        if from > shown.max(key.1) {
            continue;
        }
        let at = match here.iter().find(|h| h.0 == from) {
            Some(h) => h.1,
            None => {
                let size = layout.bytes_from(from) as usize;
                let d = (size > 0)
                    .then(|| {
                        let mut read = vec![0u8; size];
                        (crate::host::read_there(memory, &mut read) == size).then(|| crate::texture::digest(&read).0)
                    })
                    .flatten();
                here.push((from, d));
                d
            }
        };
        if at == Some(digest) {
            wanted = Some((from, digest));
            break;
        }
        other += 1;
    }
    COUNTS[OTHER].fetch_add(other, Relaxed);
    let (from, digest) = wanted?;
    let mut store = store();
    // (Dropped or taken by another thread meanwhile: none.)
    let found = store.take(key, |f, d| f == from && d == digest);
    NOW[0].store(store.count() as u64, Relaxed);
    NOW[1].store(store.bytes, Relaxed);
    drop(store);
    if let Some(copy) = &found {
        COUNTS[TAKEN].fetch_add(1, Relaxed);
        COUNTS[TAKEN_BYTES].fetch_add(copy.host_bytes(), Relaxed);
    }
    found
}

/// Every 10 s, with the switch on: a `CARD CACHE` line to the log and the F2
/// recording.
#[cfg(windows)]
fn line() {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    static LAST: AtomicU64 = AtomicU64::new(0);
    let ms = START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64;
    let last = LAST.load(Relaxed);
    if ms < last + 10_000 || LAST.compare_exchange(last, ms, Relaxed, Relaxed).is_err() {
        return;
    }
    let secs = ((ms - last) as f64 / 1000.0).max(0.001);
    let c: [u64; COUNTS_N] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let text = format!(
        "CARD CACHE (MUD_PAGER_CARD_CACHE) in {secs:.0} s: kept {} copies ({:.1} MB) from {} ranges the pager gave back \
         ({} not keepable, {} ranges forgotten, {} kept twice); taken back {} ({:.1} MB) for the same levels at another \
         address, {} kept ones looked at held other bytes; dropped for room {} ({:.1} MB); kept now {} ({:.1} MB)",
        c[KEPT],
        mb(c[KEPT_BYTES]),
        c[RANGES],
        c[NOT_KEPT],
        c[FORGOTTEN],
        c[SAME_TWICE],
        c[TAKEN],
        mb(c[TAKEN_BYTES]),
        c[OTHER],
        c[DROPPED],
        mb(c[DROPPED_BYTES]),
        NOW[0].load(Relaxed),
        mb(NOW[1].load(Relaxed)),
    );
    tracing::info!("{text}");
    crate::overlay::recording_line(&text);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u32, base: u32) -> Key {
        let mut words = [0u32; 14];
        words[0] = n;
        (words, base)
    }

    #[test]
    fn ranges_that_meet_or_touch_are_one() {
        assert_eq!(merged(vec![(30, 40), (0, 10), (10, 20), (35, 50), (60, 61)]), vec![(0, 20), (30, 50), (60, 61)]);
        assert!(merged(Vec::new()).is_empty());
    }

    #[test]
    fn a_copy_is_taken_back_by_its_key_and_digest_only() {
        let mut s: Store<u32> = Store::new();
        assert!(s.keep(key(1, 0), 0, 0xaa, 100, 7).is_none());
        assert!(s.keep(key(1, 2), 2, 0xaa, 50, 8).is_none());
        assert_eq!((s.count(), s.bytes), (2, 150));
        // Another description, another first level, another digest: none.
        assert_eq!(s.take(&key(2, 0), |_, d| d == 0xaa), None);
        assert_eq!(s.take(&key(1, 1), |_, d| d == 0xaa), None);
        assert_eq!(s.take(&key(1, 0), |_, d| d == 0xbb), None);
        assert_eq!(s.take(&key(1, 0), |f, d| f == 0 && d == 0xaa), Some(7));
        assert_eq!((s.count(), s.bytes), (1, 50));
        // Taken once only.
        assert_eq!(s.take(&key(1, 0), |_, d| d == 0xaa), None);
        assert_eq!(s.take(&key(1, 2), |_, _| true), Some(8));
        assert_eq!((s.count(), s.bytes), (0, 0));
        assert!(s.by_key.is_empty() && s.order.is_empty());
    }

    #[test]
    fn the_latest_kept_are_asked_first() {
        let mut s: Store<u32> = Store::new();
        s.keep(key(1, 0), 0, 0xa, 1, 1);
        s.keep(key(1, 0), 1, 0xb, 1, 2);
        s.keep(key(2, 0), 0, 0xc, 1, 3);
        assert_eq!(s.candidates(&key(1, 0)), vec![(1, 0xb), (0, 0xa)]);
        assert!(s.candidates(&key(3, 0)).is_empty());
    }

    #[test]
    fn the_same_texture_is_not_kept_twice() {
        let mut s: Store<u32> = Store::new();
        assert_eq!(s.keep(key(1, 0), 0, 0xaa, 100, 1), None);
        assert_eq!(s.keep(key(1, 0), 0, 0xaa, 100, 2), Some(1));
        assert_eq!((s.count(), s.bytes), (1, 100));
        assert_eq!(s.take(&key(1, 0), |_, _| true), Some(2));
    }

    #[test]
    fn the_longest_kept_go_first() {
        let mut s: Store<u32> = Store::new();
        for i in 0..5u32 {
            s.keep(key(i % 2, 0), 0, u128::from(i), 10, i);
        }
        assert_eq!(s.drop_oldest(15), vec![0, 1]);
        assert_eq!((s.count(), s.bytes), (3, 30));
        assert_eq!(s.drop_oldest(0), Vec::<u32>::new());
        assert_eq!(s.drop_oldest(u64::MAX), vec![2, 3, 4]);
        assert!(s.by_key.is_empty() && s.order.is_empty() && s.bytes == 0);
    }

    #[test]
    fn kept_copies_leave_room_under_the_sweeps_line() {
        const G: u64 = 1 << 30;
        // 20 GiB budget, the line at 87 %: kept while the use is under 84 %.
        let budget = Some(20 * G);
        assert_eq!(to_drop(budget, 10 * G, 2 * G, 87), 0);
        let line = 20 * G / 100 * 84;
        assert_eq!(to_drop(budget, line + 100, 2 * G, 87), 100);
        // Never more than what is kept.
        assert_eq!(to_drop(budget, 19 * G, G / 2, 87), G / 2);
        // A quarter of the budget at most.
        assert_eq!(to_drop(budget, 6 * G, 6 * G, 87), G);
        // No budget known: 512 MiB.
        assert_eq!(to_drop(None, 0, G, 87), G / 2);
        assert_eq!(to_drop(Some(0), 0, 100, 87), 0);
    }
}
