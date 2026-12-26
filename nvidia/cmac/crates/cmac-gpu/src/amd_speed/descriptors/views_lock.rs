//! sc-streaming-09 (2026-12-26): the views' table lock (`crate::descriptor` `VIEWS`).
//!
//! Step 1, the metric: with `CMAC_AMD_W0_COUNTERS` (or [`VIEWS_LOCKFREE`]) on an AMD card, every
//! take of the table's lock at `view_at` (a record's table entry read back), `words_for` (a view
//! named by a new table entry) and `forget` (a resource released) is tried first; a take that finds
//! the lock held is timed until it gets it. The waits go into a log2 histogram, and how long
//! `forget` holds the lock is kept as its longest. Once a second at most while the lock is taken, a
//! black-box event (code 847 `amd.views_lock`) and, at the first second and each power of two of
//! them, the log line "VIEWS lock: wait µs p99, forget hold max".
//!
//! Step 2, the lock-free read path: `CMAC_AMD_VIEWS_LOCKFREE` on an AMD card keeps a copy of each
//! table entry (its view and generation) in append-only pages ([`Mirror`]), written by the table's
//! writers under the table's lock right where they change an entry, each behind its own sequence
//! number (odd while it is written). `view_at` reads an entry there with no lock and checks the
//! sequence number again after: a read that met a write, or an entry not copied (past
//! [`MIRRORED`]), takes the lock as before. Writers keep the mutex; the copy is written at the same
//! points as the table, so a read sees the entry as some take of the lock would have (unit tests
//! `the_mirror_answers_as_the_locked_table` and `concurrent_reads_never_see_a_torn_view`). Each
//! change of an entry is written to the copy before `forget` counts its end (`ENDED_COUNT`), so a
//! reader that saw the count sees the new generation, as with the lock. Off by default and on every
//! other card: no copy is made and every read takes the lock exactly as before (NVIDIA keeps it).
//!
//! Whether the copy is used is latched at the first ask ([`lockfree`]) for the whole process, so
//! no entry is changed while the copy is not kept and then read from it.

use crate::descriptor::View;
use std::cell::Cell;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};
use std::time::{Duration, Instant};

/// sc-streaming-09's black-box codes: `amd.views_lock` (the metric) and `amd.views_lockfree`.
pub const VIEWS_LOCK_CODE: u16 = 847;
pub const VIEWS_LOCKFREE_CODE: u16 = 848;

/// The switch's name. Read through [`lockfree`] (latched once).
pub const VIEWS_LOCKFREE: &str = "CMAC_AMD_VIEWS_LOCKFREE";

/// Whether the lock-free read path (and so the copy) is used: `CMAC_AMD_VIEWS_LOCKFREE` on an AMD
/// card, asked once and kept.
#[inline]
pub fn lockfree() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| super::super::switch(VIEWS_LOCKFREE))
}

/// Whether the lock takes are timed: the W0 counters, or the lock-free path (whose event needs them).
#[inline]
fn timed() -> bool {
    super::super::w0::on() || lockfree()
}

/// Where the lock is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Site {
    ViewAt = 0,
    WordsFor = 1,
    Forget = 2,
}

/// Buckets of the wait histogram: 0 is a take that found the lock free; bucket `b` (1..) holds
/// waits of under `2^b` ns and at least `2^(b-1)`.
const BUCKETS: usize = 40;

/// The current second's counts.
pub(crate) struct Counts {
    takes: [AtomicU64; 3],
    contended: [AtomicU64; 3],
    wait_ns: AtomicU64,
    waits: [AtomicU64; BUCKETS],
    hold_max_ns: AtomicU64,
    reads: AtomicU64,
    ended: AtomicU64,
    fallbacks: AtomicU64,
    written: AtomicU64,
}

impl Counts {
    pub(crate) const fn new() -> Self {
        Self {
            takes: [const { AtomicU64::new(0) }; 3],
            contended: [const { AtomicU64::new(0) }; 3],
            wait_ns: AtomicU64::new(0),
            waits: [const { AtomicU64::new(0) }; BUCKETS],
            hold_max_ns: AtomicU64::new(0),
            reads: AtomicU64::new(0),
            ended: AtomicU64::new(0),
            fallbacks: AtomicU64::new(0),
            written: AtomicU64::new(0),
        }
    }

    /// A take at `site` that found the lock held, counted before it waits.
    fn contended(&self, site: Site) {
        self.contended[site as usize].fetch_add(1, Ordering::Relaxed);
    }

    /// A take at `site` had the lock: at once (`None`) or after `wait`.
    fn waited(&self, site: Site, wait: Option<Duration>) {
        self.takes[site as usize].fetch_add(1, Ordering::Relaxed);
        let bucket = match wait {
            None => 0,
            Some(d) => {
                let ns = super::nanos(d);
                self.wait_ns.fetch_add(ns, Ordering::Relaxed);
                bucket_of(ns)
            }
        };
        self.waits[bucket].fetch_add(1, Ordering::Relaxed);
    }
}

static COUNTS: Counts = Counts::new();

/// The bucket of a wait of `ns` nanoseconds (a contended take: never bucket 0).
fn bucket_of(ns: u64) -> usize {
    ((64 - ns.leading_zeros()) as usize).clamp(1, BUCKETS - 1)
}

/// The wait (ns, the bucket's upper end; 0 for the free bucket) at quantile `q` of `waits`.
pub(crate) fn quantile(waits: &[u64; BUCKETS], q: f64) -> u64 {
    let all: u64 = waits.iter().sum();
    if all == 0 {
        return 0;
    }
    let want = ((all as f64 * q).ceil() as u64).clamp(1, all);
    let mut seen = 0;
    for (b, &n) in waits.iter().enumerate() {
        seen += n;
        if seen >= want {
            return if b == 0 { 0 } else { 1u64 << b.min(63) };
        }
    }
    1u64 << (BUCKETS - 1)
}

/// Takes `m`'s lock. With `timed` false (the off path): `lock()`, as before. With it true:
/// `try_lock()` first, and a held lock is timed until it is had.
pub(crate) fn lock_on<'a, T>(
    m: &'a Mutex<T>,
    site: Site,
    timed: bool,
    counts: &Counts,
) -> MutexGuard<'a, T> {
    if !timed {
        return m.lock().unwrap_or_else(PoisonError::into_inner);
    }
    match m.try_lock() {
        Ok(g) => {
            counts.waited(site, None);
            g
        }
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
        Err(TryLockError::WouldBlock) => {
            counts.contended(site);
            let started = Instant::now();
            let g = m.lock().unwrap_or_else(PoisonError::into_inner);
            counts.waited(site, Some(started.elapsed()));
            g
        }
    }
}

/// For `crate::descriptor`: takes the views' table lock at `site`, timed while [`timed`]. Off,
/// exactly `m.lock().unwrap_or_else(into_inner)`.
#[inline]
pub(crate) fn lock<T>(m: &Mutex<T>, site: Site) -> MutexGuard<'_, T> {
    let timed = timed();
    let g = lock_on(m, site, timed, &COUNTS);
    if timed {
        second(&COUNTS);
    }
    g
}

/// How long `forget` holds the lock: made right after the take, dropped before the guard is.
pub(crate) struct Held(Option<Instant>);

impl Held {
    #[inline]
    pub(crate) fn start() -> Self {
        Self(timed().then(Instant::now))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(started) = self.0 {
            COUNTS
                .hold_max_ns
                .fetch_max(super::nanos(started.elapsed()), Ordering::Relaxed);
        }
    }
}

/// Words of a view in the copy: its kind and flag, then its fields (31 at most, a placed view's).
const WORDS: usize = 32;
const PAGE: usize = 1 << 12;
const PAGES: usize = 1 << 10;
/// Entries the copy keeps (4,194,304); a read of an entry past them takes the lock.
pub(crate) const MIRRORED: usize = PAGE * PAGES;

/// One entry's copy.
struct Slot {
    /// Odd while the entry is written; changed twice a write.
    seq: AtomicU32,
    /// The entry's generation (0: never written).
    generation: AtomicU32,
    words: [AtomicU32; WORDS],
}

impl Slot {
    fn new() -> Self {
        Self {
            seq: AtomicU32::new(0),
            generation: AtomicU32::new(0),
            words: [const { AtomicU32::new(0) }; WORDS],
        }
    }
}

/// What a read of the copy found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Read {
    /// The entry's view, at the generation asked.
    View(View),
    /// The entry is at another generation: no view (as the table answers).
    Ended,
    /// Not copied, or met a write: ask the table under its lock.
    Locked,
}

/// The table's entries copied in append-only pages, read with no lock.
pub(crate) struct Mirror {
    pages: [OnceLock<Box<[Slot]>>; PAGES],
}

impl Mirror {
    pub(crate) const fn new() -> Self {
        Self {
            pages: [const { OnceLock::new() }; PAGES],
        }
    }

    fn slot(&self, i: usize) -> Option<&Slot> {
        self.pages.get(i / PAGE)?.get().map(|page| &page[i % PAGE])
    }

    fn slot_made(&self, i: usize) -> Option<&Slot> {
        let page = self.pages.get(i / PAGE)?;
        Some(&page.get_or_init(|| (0..PAGE).map(|_| Slot::new()).collect())[i % PAGE])
    }

    /// Copies entry `i` (`view` at `generation`). Only ever called by the table's writers, under
    /// its lock, so one writer at a time. False past [`MIRRORED`] (never read then either).
    pub(crate) fn write(&self, i: u32, view: &View, generation: u32) -> bool {
        if i as usize >= MIRRORED {
            return false;
        }
        let Some(slot) = self.slot_made(i as usize) else {
            return false;
        };
        let words = encode(view);
        let s = slot.seq.load(Ordering::Relaxed);
        slot.seq.store(s.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        slot.generation.store(generation, Ordering::Relaxed);
        for (w, &v) in slot.words.iter().zip(&words) {
            w.store(v, Ordering::Relaxed);
        }
        slot.seq.store(s.wrapping_add(2), Ordering::Release);
        true
    }

    /// Entry `i` at `generation`, with no lock.
    pub(crate) fn read(&self, i: u32, generation: u32) -> Read {
        let Some(slot) = self.slot(i as usize) else {
            return Read::Locked;
        };
        let s1 = slot.seq.load(Ordering::Acquire);
        if s1 & 1 == 1 {
            return Read::Locked;
        }
        let current = slot.generation.load(Ordering::Relaxed);
        let mut words = [0u32; WORDS];
        if current == generation {
            for (v, w) in words.iter_mut().zip(&slot.words) {
                *v = w.load(Ordering::Relaxed);
            }
        }
        fence(Ordering::Acquire);
        if slot.seq.load(Ordering::Relaxed) != s1 || current == 0 {
            return Read::Locked;
        }
        if current != generation {
            return Read::Ended;
        }
        decode(&words).map_or(Read::Locked, Read::View)
    }
}

static MIRROR: Mirror = Mirror::new();

/// For `crate::descriptor`'s table writers, under its lock, after entry `i` changed to `view` at
/// `generation`: copies it while [`lockfree`]. Off: nothing.
#[inline]
pub(crate) fn mirror(i: u32, view: &View, generation: u32) {
    if lockfree() && MIRROR.write(i, view, generation) {
        COUNTS.written.fetch_add(1, Ordering::Relaxed);
    }
}

/// Reads counted on the thread, added to [`COUNTS`] every [`READS_BATCH`] (no shared write each read).
const READS_BATCH: u64 = 256;
thread_local! {
    static READS: Cell<[u64; 3]> = const { Cell::new([0; 3]) };
}

fn count_read(kind: usize) {
    READS.with(|c| {
        let mut n = c.get();
        n[kind] += 1;
        if n.iter().sum::<u64>() >= READS_BATCH {
            COUNTS.reads.fetch_add(n[0], Ordering::Relaxed);
            COUNTS.ended.fetch_add(n[1], Ordering::Relaxed);
            COUNTS.fallbacks.fetch_add(n[2], Ordering::Relaxed);
            n = [0; 3];
        }
        c.set(n);
    });
}

/// For `crate::descriptor` `view_at`, before the lock: with [`lockfree`] on, the table entry `i`
/// at `generation` from the copy (`Some(None)`: no view), or `None` to take the lock. Off: `None`.
#[inline]
pub(crate) fn read(i: u32, generation: u32) -> Option<Option<View>> {
    if !lockfree() {
        return None;
    }
    match MIRROR.read(i, generation) {
        Read::View(v) => {
            count_read(0);
            Some(Some(v))
        }
        Read::Ended => {
            count_read(1);
            Some(None)
        }
        Read::Locked => {
            count_read(2);
            None
        }
    }
}

const SHADER: u32 = 1;
const UNORDERED: u32 = 2;
const SAMPLER: u32 = 3;
const CONSOLE_SAMPLER: u32 = 4;
const PLACED: u32 = 5;
const CONSTANT: u32 = 6;
const FLAG: u32 = 1 << 8;

fn put_u64(words: &mut [u32], at: usize, v: u64) {
    words[at] = v as u32;
    words[at + 1] = (v >> 32) as u32;
}

fn get_u64(words: &[u32], at: usize) -> u64 {
    u64::from(words[at]) | u64::from(words[at + 1]) << 32
}

/// A view as the copy's words: kind (and a flag) first, then its fields.
pub(crate) fn encode(view: &View) -> [u32; WORDS] {
    let mut w = [0u32; WORDS];
    match view {
        View::Constant(address, size) => {
            w[0] = CONSTANT;
            put_u64(&mut w, 1, *address);
            w[3] = *size;
        }
        View::Shader(r, desc) => {
            w[0] = SHADER | if desc.is_some() { FLAG } else { 0 };
            put_u64(&mut w, 1, *r as u64);
            if let Some(d) = desc {
                w[3..13].copy_from_slice(d);
            }
        }
        View::Unordered(r, counter, desc) => {
            w[0] = UNORDERED | if desc.is_some() { FLAG } else { 0 };
            put_u64(&mut w, 1, *r as u64);
            put_u64(&mut w, 3, *counter as u64);
            if let Some(d) = desc {
                w[5..15].copy_from_slice(d);
            }
        }
        View::Sampler(s) => {
            w[0] = SAMPLER;
            w[1..14].copy_from_slice(s);
        }
        View::ConsoleSampler(s) => {
            w[0] = CONSOLE_SAMPLER;
            w[1..28].copy_from_slice(s);
        }
        View::Placed(unordered, resource, desc) => {
            w[0] = PLACED | if *unordered { FLAG } else { 0 };
            w[1..15].copy_from_slice(resource);
            w[15..31].copy_from_slice(desc);
        }
    }
    w
}

/// The view [`encode`] made `words` of (`None`: words no view makes).
pub(crate) fn decode(w: &[u32; WORDS]) -> Option<View> {
    let flag = w[0] & FLAG != 0;
    let words = |at: usize| -> [u32; 10] { w[at..at + 10].try_into().expect("10 words") };
    Some(match w[0] & 0xff {
        CONSTANT => View::Constant(get_u64(w, 1), w[3]),
        SHADER => View::Shader(get_u64(w, 1) as usize, flag.then(|| words(3))),
        UNORDERED => View::Unordered(
            get_u64(w, 1) as usize,
            get_u64(w, 3) as usize,
            flag.then(|| words(5)),
        ),
        SAMPLER => View::Sampler(w[1..14].try_into().ok()?),
        CONSOLE_SAMPLER => View::ConsoleSampler(w[1..28].try_into().ok()?),
        PLACED => View::Placed(flag, w[1..15].try_into().ok()?, w[15..31].try_into().ok()?),
        _ => return None,
    })
}

/// When the current second began ([`super::view_clock`]; 0: none) and the seconds reported.
static SINCE_MS: AtomicU64 = AtomicU64::new(0);
static SECONDS: AtomicU64 = AtomicU64::new(0);

/// One second's report, taken from `counts`.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Second {
    takes: [u64; 3],
    contended: [u64; 3],
    wait_us: u64,
    p99_ns: u64,
    p999_ns: u64,
    hold_max_ns: u64,
    reads: u64,
    ended: u64,
    fallbacks: u64,
    written: u64,
}

pub(crate) fn take(counts: &Counts) -> Second {
    let swap = |a: &AtomicU64| a.swap(0, Ordering::Relaxed);
    let waits: [u64; BUCKETS] = std::array::from_fn(|b| swap(&counts.waits[b]));
    Second {
        takes: counts.takes.each_ref().map(swap),
        contended: counts.contended.each_ref().map(swap),
        wait_us: swap(&counts.wait_ns) / 1000,
        p99_ns: quantile(&waits, 0.99),
        p999_ns: quantile(&waits, 0.999),
        hold_max_ns: swap(&counts.hold_max_ns),
        reads: swap(&counts.reads),
        ended: swap(&counts.ended),
        fallbacks: swap(&counts.fallbacks),
        written: swap(&counts.written),
    }
}

fn second(counts: &Counts) {
    let now = super::view_clock();
    let since = SINCE_MS.load(Ordering::Relaxed);
    if since == 0 {
        let _ = SINCE_MS.compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
        return;
    }
    if !super::second_over(since, now)
        || SINCE_MS
            .compare_exchange(since, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let s = take(counts);
    let on = lockfree();
    let seconds = SECONDS.fetch_add(1, Ordering::Relaxed) + 1;
    let pack = mudskipper_blackbox::payload::pack_u32x2;
    let takes: u64 = s.takes.iter().sum();
    let contended: u64 = s.contended.iter().sum();
    super::super::event(
        VIEWS_LOCK_CODE,
        u16::from(on),
        [
            pack(takes, contended),
            pack(s.p99_ns, s.p999_ns),
            s.wait_us,
            s.hold_max_ns,
        ],
    );
    if on {
        super::super::event(
            VIEWS_LOCKFREE_CODE,
            0,
            [s.reads, s.ended, s.fallbacks, s.written],
        );
    }
    if seconds.is_power_of_two() {
        let p99_us = s.p99_ns as f64 / 1000.0;
        let hold_us = s.hold_max_ns as f64 / 1000.0;
        tracing::info!(
            takes,
            contended,
            wait_us = s.wait_us,
            p99_ns = s.p99_ns,
            p999_ns = s.p999_ns,
            hold_max_ns = s.hold_max_ns,
            reads = s.reads,
            fallbacks = s.fallbacks,
            seconds,
            lockfree = on,
            "VIEWS lock: wait µs p99 {p99_us:.1}, forget hold max {hold_us:.1} µs (p99.9 {:.1} µs, wait total \
             {} µs; takes {takes}, contended {contended}: view_at {}/{}, words_for {}/{}, forget {}/{}; lock-free \
             reads {}, no view {}, to the lock {}, entries copied {}; over {:.1} s; {VIEWS_LOCKFREE} {}, said at \
             powers of two)",
            s.p999_ns as f64 / 1000.0,
            s.wait_us,
            s.contended[0],
            s.takes[0],
            s.contended[1],
            s.takes[1],
            s.contended[2],
            s.takes[2],
            s.reads,
            s.ended,
            s.fallbacks,
            s.written,
            (now - since) as f64 / 1000.0,
            if on { "on" } else { "off" },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    fn views() -> Vec<View> {
        let d: [u32; 10] = std::array::from_fn(|i| 0xA0 + i as u32);
        vec![
            View::Constant(0x0000_7fff_1234_5600, 0x1_0000),
            View::Shader(0xdead_beef_0000, None),
            View::Shader(0xdead_beef_0040, Some(d)),
            View::Unordered(0x1000, 0, None),
            View::Unordered(0x1000, 0x2000, Some(d)),
            View::Sampler(std::array::from_fn(|i| 0x50 + i as u32)),
            View::ConsoleSampler(std::array::from_fn(|i| 0x60 + i as u32)),
            View::Placed(
                false,
                std::array::from_fn(|i| i as u32 + 1),
                std::array::from_fn(|i| !(i as u32)),
            ),
            View::Placed(true, [u32::MAX; 14], [u32::MAX; 16]),
        ]
    }

    #[test]
    fn every_kind_of_view_comes_back_as_it_went_in() {
        for v in views() {
            assert_eq!(decode(&encode(&v)), Some(v.clone()), "{v:?}");
        }
        assert_eq!(decode(&[0; WORDS]), None, "no view is all zeros");
    }

    /// The off path (switches unset in the tests, or another card than AMD's): no copy is made,
    /// every read goes to the lock, and the lock is taken as before with nothing counted.
    #[test]
    fn off_nothing_is_copied_counted_or_read_without_the_lock() {
        assert!(!lockfree(), "unset in the tests");
        assert!(!timed());
        assert!(
            !crate::amd_speed::on_for(true, false),
            "set, on another card: off"
        );
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || assert!(!lockfree()));
        }
        let v = View::Shader(0x1000, None);
        mirror(3, &v, 1);
        assert!(MIRROR.slot(3).is_none(), "no page made off");
        assert_eq!(read(3, 1), None, "every read takes the lock off");
        let m = Mutex::new(5u32);
        {
            let g = lock(&m, Site::ViewAt);
            assert_eq!(*g, 5);
        }
        drop(Held::start());
        assert_eq!(
            COUNTS.takes[0].load(Ordering::Relaxed),
            0,
            "nothing counted off"
        );
        assert_eq!(COUNTS.hold_max_ns.load(Ordering::Relaxed), 0);
        assert_eq!(COUNTS.written.load(Ordering::Relaxed), 0);
        assert_eq!(
            SINCE_MS.load(Ordering::Relaxed),
            0,
            "no second begun, so no event or line"
        );
    }

    #[test]
    fn the_codes_are_the_lanes() {
        for code in [VIEWS_LOCK_CODE, VIEWS_LOCKFREE_CODE] {
            assert!(crate::amd_speed::plan_code(code));
            assert_eq!(
                mudskipper_blackbox::schema::reserved_events::speed_plan_lane(code),
                mudskipper_blackbox::schema::reserved_events::speed_plan_lane(841)
            );
        }
    }

    #[test]
    fn quantiles_come_from_the_buckets() {
        let mut w = [0u64; BUCKETS];
        assert_eq!(quantile(&w, 0.99), 0, "no takes");
        w[0] = 990;
        w[bucket_of(3_000)] = 9;
        w[bucket_of(1_000_000)] = 1;
        assert_eq!(quantile(&w, 0.99), 0, "99 of 100 takes found it free");
        assert_eq!(quantile(&w, 0.995), 4096, "3 µs falls under 4,096 ns");
        assert_eq!(quantile(&w, 0.9999), 1 << 20);
        assert_eq!(bucket_of(0), 1, "a contended take is never the free bucket");
        assert_eq!(bucket_of(u64::MAX), BUCKETS - 1);
    }

    #[test]
    fn a_held_lock_is_timed_and_a_free_one_is_not() {
        let counts = Counts::new();
        let m = Arc::new(Mutex::new(0u32));
        drop(lock_on(&m, Site::Forget, true, &counts));
        let g = m.lock().unwrap();
        let theirs: Arc<Counts> = Arc::new(Counts::new());
        let waiter = {
            let (m, theirs) = (Arc::clone(&m), Arc::clone(&theirs));
            std::thread::spawn(move || *lock_on(&m, Site::ViewAt, true, &theirs) += 1)
        };
        // Held until the waiter has found it held (counted before it waits): no timing assumed.
        while theirs.contended[0].load(Ordering::Relaxed) == 0 {
            std::thread::yield_now();
        }
        drop(g);
        waiter.join().unwrap();
        assert_eq!(*m.lock().unwrap(), 1);
        let s = take(&theirs);
        assert_eq!((s.takes[0], s.contended[0]), (1, 1));
        assert!(
            s.p99_ns >= 2,
            "the wait is in a contended bucket, never the free one"
        );
        let s = take(&counts);
        assert_eq!((s.takes[2], s.contended[2], s.p99_ns), (1, 0, 0));
        assert_eq!(take(&counts), Second::default(), "taken whole, all reset");
    }

    /// A model of the table's writes (`crate::descriptor` `Views`: a new entry at generation 1, a
    /// free that moves the generation on, a reuse that keeps the generation and changes the view),
    /// copied as the table's writers copy them. The oracle: the copy answers every (entry,
    /// generation) exactly as the table under its lock does.
    #[test]
    fn the_mirror_answers_as_the_locked_table() {
        let mirror = Box::new(Mirror::new());
        let all = views();
        let mut list: Vec<(View, u32)> = Vec::new();
        let mut free: Vec<u32> = Vec::new();
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut rand = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        // Past one page, so a second page is made.
        for step in 0..20_000 {
            match rand(3) {
                0 | 1 => {
                    let v = all[rand(all.len())].clone();
                    let i = match free.pop() {
                        Some(i) => {
                            list[i as usize].0 = v;
                            i
                        }
                        None => {
                            list.push((v, 1));
                            list.len() as u32 - 1
                        }
                    };
                    let (v, g) = &list[i as usize];
                    assert!(mirror.write(i, v, *g));
                }
                _ if !list.is_empty() => {
                    let i = rand(list.len()) as u32;
                    if !free.contains(&i) {
                        let g = &mut list[i as usize].1;
                        *g = ((*g + 1) & ((1 << 30) - 1)).max(1);
                        free.push(i);
                        let (v, g) = &list[i as usize];
                        assert!(mirror.write(i, v, *g));
                    }
                }
                _ => {}
            }
            let i = rand(list.len() + 2) as u32;
            let g = list.get(i as usize).map_or(1, |e| e.1) + rand(3) as u32 - 1;
            let locked = list
                .get(i as usize)
                .and_then(|(v, current)| (*current == g).then(|| v.clone()));
            let unlocked = match mirror.read(i, g) {
                Read::View(v) => Some(v),
                Read::Ended => None,
                Read::Locked => {
                    assert!(
                        i as usize >= list.len(),
                        "step {step}: every entry made is copied"
                    );
                    None
                }
            };
            assert_eq!(unlocked, locked, "step {step}: entry {i} at generation {g}");
        }
        assert!(list.len() > PAGE, "two pages used ({})", list.len());
        assert_eq!(
            mirror.read(MIRRORED as u32, 1),
            Read::Locked,
            "past the copy: the lock"
        );
        assert!(!mirror.write(MIRRORED as u32, &all[0], 1));
    }

    /// Readers with no lock while a writer changes entries under its lock: every view read is one
    /// the entry held at that generation at some time (never a torn mix of two).
    #[test]
    fn concurrent_reads_never_see_a_torn_view() {
        const ENTRIES: u32 = 8;
        let mirror: &'static Mirror = Box::leak(Box::new(Mirror::new()));
        let all = views();
        let history: Arc<Mutex<BTreeMap<(u32, u32), BTreeSet<View>>>> = Arc::default();
        let done = Arc::new(AtomicBool::new(false));
        let table = Arc::new(Mutex::new(Vec::<(View, u32)>::new()));
        {
            let mut t = table.lock().unwrap();
            for i in 0..ENTRIES {
                let v = all[i as usize % all.len()].clone();
                history
                    .lock()
                    .unwrap()
                    .entry((i, 1))
                    .or_default()
                    .insert(v.clone());
                mirror.write(i, &v, 1);
                t.push((v, 1));
            }
        }
        let readers: Vec<_> = (0..3)
            .map(|_| {
                let (history, done) = (Arc::clone(&history), Arc::clone(&done));
                std::thread::spawn(move || {
                    let mut seen = 0u64;
                    while !done.load(Ordering::Relaxed) {
                        for i in 0..ENTRIES {
                            for g in 1..6 {
                                if let Read::View(v) = mirror.read(i, g) {
                                    let h = history.lock().unwrap();
                                    assert!(
                                        h.get(&(i, g)).is_some_and(|s| s.contains(&v)),
                                        "{i} {g}: {v:?}"
                                    );
                                    seen += 1;
                                }
                            }
                        }
                    }
                    seen
                })
            })
            .collect();
        for step in 0..20_000usize {
            let mut t = table.lock().unwrap();
            let i = (step % ENTRIES as usize) as u32;
            let e = &mut t[i as usize];
            if step % 2 == 0 {
                e.0 = all[(step / 3) % all.len()].clone();
            } else {
                e.1 = e.1 % 5 + 1;
            }
            // Noted before the copy changes, as a read may see it the moment it does.
            history
                .lock()
                .unwrap()
                .entry((i, e.1))
                .or_default()
                .insert(e.0.clone());
            mirror.write(i, &e.0, e.1);
        }
        done.store(true, Ordering::Relaxed);
        let seen: u64 = readers.into_iter().map(|r| r.join().unwrap()).sum();
        assert!(seen > 0, "the readers read");
    }
}
