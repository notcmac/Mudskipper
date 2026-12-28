//! sc-barriers-10 (F0023 + F0163), `CMAC_AMD_COUNTER_SHARDS` (AMD cards only, off by default):
//! the counters every recording thread adds to on every draw, dispatch and title barrier call,
//! kept per thread instead of in one shared cache line.
//!
//! Today [read in code] the layer's barrier tally (`crate::barriers::tally`, one static array of
//! relaxed atomics: `texture_entries` on every title barrier call on every card, `barrier_call` and
//! the copy marks on AMD cards) and `crate::draw`'s `DRAWN` / `DISPATCHED` (one relaxed add a draw
//! or dispatch) are `lock`-prefixed adds to lines every recording thread writes, so the line moves
//! between the threads' cores at every add. With the switch on each thread adds to its own shard
//! (a plain load and store of an atomic only that thread writes: no `lock`, no line moving), and a
//! reader sums the shared counter and every shard. The totals are exact at every read (one writer a
//! shard, so no add is lost), so no flush is needed: the plan's "flushed every 256 events and at
//! list close" (drawstat's pattern, `descriptor/host.rs` `drawstat`) is corrected to summing at
//! the read, which needs no hook at list close and is never behind.
//!
//! A thread's shard goes back to a pool when the thread ends and the next new thread takes it, so
//! the shards stay as many as the threads alive at once; their counts stay summed. A thread that
//! adds after its thread-local storage is gone adds to the shared counter.
//!
//! Every 5 s with the layer's `barriers ours over` line, while on:
//! `counter shards: threads T (P pooled), draws D, dispatches X, tally adds A, a frame over N frames`
//! and the black box's `counter_shards` (796). Off (unset, or any card but AMD's) the counters are
//! the plain shared adds of before: no shard is made, nothing summed, no line, no event.

use crate::amd_speed::{self, Switch};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_COUNTER_SHARDS";

/// `counter_shards`: p0 threads with a shard (low 32) | of them pooled, their thread ended (high
/// 32); p1 draws a frame ×10 (low 32) | dispatches a frame ×10 (high 32); p2 barrier tally adds a
/// frame ×10; p3 the window's frames. aux 0.
pub const BB_COUNTER_SHARDS: u16 = 796;

static SHARDS: Switch = Switch::new(SWITCH);

/// Whether the switch is on (asked and an AMD card): one atomic load once the host is made.
#[inline]
pub(crate) fn on() -> bool {
    SHARDS.on()
}

/// The barrier tally's slots a shard holds (`crate::barriers::tally` asserts its own fit).
pub(crate) const TALLY_SLOTS: usize = 64;
/// `crate::draw`'s draws and dispatches, and the tally's adds (for the line).
pub(crate) const DRAWN: usize = TALLY_SLOTS;
pub(crate) const DISPATCHED: usize = TALLY_SLOTS + 1;
const ADDS: usize = TALLY_SLOTS + 2;
const N: usize = TALLY_SLOTS + 3;

/// One thread's counts: written by that thread alone, read by any. Two cache lines' alignment so
/// no two threads' shards share a line.
#[repr(align(128))]
pub(crate) struct Shard([AtomicU64; N]);

impl Shard {
    const fn new() -> Self {
        Self([const { AtomicU64::new(0) }; N])
    }

    /// The owning thread's add: no other thread writes this shard, so a load and a store lose none.
    #[inline]
    fn bump(&self, slot: usize, n: u64) {
        let c = &self.0[slot];
        c.store(c.load(Relaxed).wrapping_add(n), Relaxed);
    }
}

/// Every shard made (they live as long as the process), and those whose thread ended.
static ALL: Mutex<Vec<&'static Shard>> = Mutex::new(Vec::new());
static FREE: Mutex<Vec<&'static Shard>> = Mutex::new(Vec::new());
/// Set once the first shard is made: until then a read sums nothing and takes no lock.
static ANY: AtomicBool = AtomicBool::new(false);

/// The thread's shard; given back to the pool when the thread ends.
struct Mine(&'static Shard);

impl Mine {
    fn take() -> Mine {
        if let Some(s) = FREE.lock().unwrap_or_else(|e| e.into_inner()).pop() {
            return Mine(s);
        }
        let s: &'static Shard = Box::leak(Box::new(Shard::new()));
        ALL.lock().unwrap_or_else(|e| e.into_inner()).push(s);
        ANY.store(true, Relaxed);
        Mine(s)
    }
}

impl Drop for Mine {
    fn drop(&mut self) {
        FREE.lock().unwrap_or_else(|e| e.into_inner()).push(self.0);
    }
}

thread_local! {
    static MINE: Mine = Mine::take();
}

/// Adds `n` to `slot` of this thread's shard, or to `plain` when the thread's storage is gone.
#[inline]
fn shard_add(plain: &AtomicU64, slot: usize, n: u64) {
    if MINE.try_with(|m| m.0.bump(slot, n)).is_err() {
        plain.fetch_add(n, Relaxed);
    }
}

/// One add, `on` the caller's reading of [`on`]: off, the plain shared add of before.
#[inline]
// (`drawn`, `dispatched`, `read`: `crate::draw`'s, through the hook in hooks/barrier-tally.md.)
#[allow(dead_code)]
pub(crate) fn add_in(on: bool, plain: &AtomicU64, slot: usize, n: u64) {
    if on {
        shard_add(plain, slot, n);
    } else {
        plain.fetch_add(n, Relaxed);
    }
}

/// The barrier tally's add of `n` to its `slot` (`plain`: its shared counter).
#[inline]
pub(crate) fn tally(plain: &AtomicU64, slot: usize, n: u64) {
    if on() {
        debug_assert!(slot < TALLY_SLOTS);
        shard_add(plain, slot, n);
        shard_add(plain, ADDS, 1);
    } else {
        plain.fetch_add(n, Relaxed);
    }
}

/// `crate::draw`'s draw: `DRAWN` (`plain`) plus one.
#[inline]
#[allow(dead_code)]
pub(crate) fn drawn(plain: &AtomicU64) {
    add_in(on(), plain, DRAWN, 1);
}

/// `crate::draw`'s dispatch: `DISPATCHED` (`plain`) plus one.
#[inline]
#[allow(dead_code)]
pub(crate) fn dispatched(plain: &AtomicU64) {
    add_in(on(), plain, DISPATCHED, 1);
}

/// Every shard's count of `slot` (0, and no lock, while no shard was made).
#[allow(dead_code)]
pub(crate) fn sum(slot: usize) -> u64 {
    if !ANY.load(Relaxed) {
        return 0;
    }
    ALL.lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .fold(0u64, |t, s| t.wrapping_add(s.0[slot].load(Relaxed)))
}

/// A reading of a sharded counter: the shared one and every shard's.
#[inline]
#[allow(dead_code)]
pub(crate) fn read(plain: &AtomicU64, slot: usize) -> u64 {
    plain.load(Relaxed).wrapping_add(sum(slot))
}

fn sums() -> [u64; N] {
    let mut v = [0u64; N];
    if !ANY.load(Relaxed) {
        return v;
    }
    for s in ALL.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        for (t, c) in v.iter_mut().zip(&s.0) {
            *t = t.wrapping_add(c.load(Relaxed));
        }
    }
    v
}

/// The sums at the barrier tally's last window and at this module's.
static TALLY_TAKEN: Mutex<[u64; TALLY_SLOTS]> = Mutex::new([0; TALLY_SLOTS]);
static WINDOW_TAKEN: Mutex<[u64; 3]> = Mutex::new([0; 3]);

/// The barrier tally's window (`counts`: its shared counters, swapped to 0): adds what the shards
/// counted since the last one. Nothing while no shard was made.
pub(crate) fn take_tally(counts: &mut [u64]) {
    if !ANY.load(Relaxed) {
        return;
    }
    let now = sums();
    let mut last = TALLY_TAKEN.lock().unwrap_or_else(|e| e.into_inner());
    for (i, c) in counts.iter_mut().enumerate().take(TALLY_SLOTS) {
        *c = c.wrapping_add(now[i].wrapping_sub(last[i]));
        last[i] = now[i];
    }
}

fn x10(n: u64, frames: u64) -> u64 {
    let f = frames.max(1);
    (n * 10 + f / 2) / f
}

/// One window's counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) threads: u64,
    pub(crate) pooled: u64,
    pub(crate) draws: u64,
    pub(crate) dispatches: u64,
    pub(crate) adds: u64,
}

impl Counts {
    /// The log line, a frame.
    pub(crate) fn line(&self, frames: u64) -> String {
        let a = |n: u64| x10(n, frames) as f64 / 10.0;
        format!(
            "counter shards: threads {} ({} pooled), draws {:.1}, dispatches {:.1}, tally adds {:.1}, a frame over \
             {frames} frames (per-thread counts summed at each read, exact; {SWITCH})",
            self.threads,
            self.pooled,
            a(self.draws),
            a(self.dispatches),
            a(self.adds),
        )
    }

    /// `counter_shards` (796)'s four words.
    pub(crate) fn words(&self, frames: u64) -> [u64; 4] {
        use mudskipper_blackbox::payload::pack_u32x2;
        [
            pack_u32x2(self.threads, self.pooled),
            pack_u32x2(x10(self.draws, frames), x10(self.dispatches, frames)),
            x10(self.adds, frames),
            frames,
        ]
    }
}

/// The 5 s window (`frames`, not 0): the line and the event, while on.
pub(crate) fn window(frames: u64) {
    if !on() {
        return;
    }
    let now = sums();
    let mut last = WINDOW_TAKEN.lock().unwrap_or_else(|e| e.into_inner());
    let d = |k: usize, slot: usize| now[slot].wrapping_sub(last[k]);
    let counts = Counts {
        threads: ALL.lock().unwrap_or_else(|e| e.into_inner()).len() as u64,
        pooled: FREE.lock().unwrap_or_else(|e| e.into_inner()).len() as u64,
        draws: d(0, DRAWN),
        dispatches: d(1, DISPATCHED),
        adds: d(2, ADDS),
    };
    *last = [now[DRAWN], now[DISPATCHED], now[ADDS]];
    drop(last);
    tracing::info!("{}", counts.line(frames));
    if mudskipper_blackbox::running() {
        amd_speed::event(BB_COUNTER_SHARDS, 0, counts.words(frames));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shards are process-wide: the tests that add to them take turns.
    static TURN: Mutex<()> = Mutex::new(());

    /// Off (another card, or the switch unset): the plain shared add of before, and the reading is
    /// the plain counter's, with nothing summed into it.
    #[test]
    fn off_amd_the_plain_add_is_kept() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        amd_speed::test_card(false, || {
            assert!(!on());
            let plain = AtomicU64::new(7);
            let before = sum(DRAWN);
            drawn(&plain);
            dispatched(&plain);
            add_in(false, &plain, DRAWN, 3);
            tally(&plain, 2, 4);
            assert_eq!(plain.load(Relaxed), 7 + 1 + 1 + 3 + 4);
            assert_eq!(sum(DRAWN), before);
            // (Shards that tests made are not this counter's: off, a read sums none.)
            let mut counts = [5u64; 3];
            if !ANY.load(Relaxed) {
                take_tally(&mut counts);
                assert_eq!(counts, [5; 3]);
            }
        });
        // (The switch is not set in tests: off on an AMD card too.)
        amd_speed::test_card(true, || assert!(!on()));
    }

    /// Both forms count the same totals: many threads adding through the shards (and threads that
    /// end, their shards pooled and taken again) read the same as the plain shared adds.
    #[test]
    fn totals_match_both_forms() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let plain = AtomicU64::new(0);
        let sharded = AtomicU64::new(0);
        let base = read(&sharded, DISPATCHED);
        // (The tally's window starts here.)
        take_tally(&mut [0u64; TALLY_SLOTS]);
        for round in 0..3u64 {
            std::thread::scope(|s| {
                for t in 0..8u64 {
                    let (plain, sharded) = (&plain, &sharded);
                    s.spawn(move || {
                        for i in 0..1000u64 {
                            let n = (i + t + round) % 3;
                            add_in(false, plain, DISPATCHED, n);
                            add_in(true, sharded, DISPATCHED, n);
                        }
                    });
                }
            });
        }
        assert_eq!(read(&sharded, DISPATCHED) - base, plain.load(Relaxed));
        assert_eq!(sharded.load(Relaxed), 0, "every add went to a shard");
        // A thread that ended gives its shard back, and the next new thread takes it.
        std::thread::spawn(|| add_in(true, &AtomicU64::new(0), DRAWN, 0)).join().unwrap();
        let made = ALL.lock().unwrap().len();
        std::thread::spawn(|| add_in(true, &AtomicU64::new(0), DRAWN, 0)).join().unwrap();
        assert_eq!(ALL.lock().unwrap().len(), made, "pooled shards are taken again");
        // The tally's window: what the shards counted since the last, added to its shared counts.
        std::thread::spawn(|| {
            let p = AtomicU64::new(0);
            add_in(true, &p, 5, 11);
            add_in(true, &p, 6, 2);
        })
        .join()
        .unwrap();
        let mut counts = [1u64; TALLY_SLOTS];
        take_tally(&mut counts);
        assert_eq!((counts[5], counts[6], counts[4]), (12, 3, 1));
        let mut again = [0u64; TALLY_SLOTS];
        take_tally(&mut again);
        assert_eq!(again, [0; TALLY_SLOTS], "a count is taken once");
    }

    #[test]
    fn a_window_counts_a_frame_by_ten_and_packs_two_to_a_word() {
        let c = Counts { threads: 12, pooled: 2, draws: 500_000, dispatches: 25_000, adds: 80_000 };
        let w = c.words(100);
        assert_eq!(w[0], 12 | 2 << 32);
        assert_eq!(w[1], 50_000 | 2_500 << 32);
        assert_eq!(w[2], 8_000);
        assert_eq!(w[3], 100);
        let line = c.line(100);
        assert!(
            line.starts_with("counter shards: threads 12 (2 pooled), draws 5000.0, dispatches 250.0, tally adds 800.0, a frame over 100 frames"),
            "{line}"
        );
        assert!(amd_speed::plan_code(BB_COUNTER_SHARDS));
    }

    #[test]
    fn the_tally_fits_a_shard() {
        const { assert!(crate::barriers::tally::SLOTS_USED <= TALLY_SLOTS) };
    }
}
