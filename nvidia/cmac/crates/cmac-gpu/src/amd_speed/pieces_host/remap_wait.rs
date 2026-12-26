//! sc-streaming-11 (PLAN.md F0087): a change of title memory's mapping that waits for reads in
//! place, measured, and (`CMAC_AMD_REMAP_WAIT_UNLOCKED`, AMD cards only, off by default) waited
//! for with the mapping table let go.
//!
//! Today [read in code]: `cmac_hle` `XMemMapPhysicalPages` takes its mapping table (`PHYSICAL`),
//! computes the bytes the change reaches, and calls [`crate::watch::title_memory_remapping`] with
//! the table still held. That call waits until no read of those bytes in place is under way. Every
//! other mapping call (and the alias pool's `mapped_pages`, which only tries the lock) waits behind
//! it. The per-frame figure is the debug line "changes of title memory's mapping per frame: ...
//! ms of them waiting for reads in place" (`host.rs`, `tracing::debug!`, not a diagnostics line);
//! an average, so it hides a spike frame.
//!
//! **Measured first** (the plan's gate, `CMAC_AMD_W0_COUNTERS` on an AMD card): each wait for the
//! readers is timed ([`timed`]), and so is each take of the table by a mapping call ([`table`]).
//! At most once a second, when a change was counted: the line [`line`] ("mapping changes: N,
//! waited for reads in place X ms, max Y ms, ...") and the black box's meta `amd.remap_wait` (the
//! same text). The lane's codes 764-771 are all used, so no event code: a spare is asked for in
//! the lane's hook file. Fix only if the wait is over 0.1 ms in spike frames (the `over 0.1 ms`
//! count and the max say it).
//!
//! **With the switch on** ([`change`]), the order is the one the call site's comment names: under
//! the table, compute the range (and whether there is anything to change); let the table go; wait
//! for the readers holding nothing; take the table again and compute the range again. If it lies
//! inside the range waited for, go on with both held (unmap and map as before). If not, let the
//! change go and wait again over the union of the two. If there is nothing to change any more,
//! let the change go and return what the plan said. The lock order becomes the spans' wait before
//! the table, never the table and then the wait. Safety kept: the unmap and the maps still run
//! with the table held and a change held over every byte they touch (the range is computed under
//! the table that is held while they run, and the change covers it), exactly the old invariant.
//!
//! Off (and on every other card, so NVIDIA keeps today's order): the call site takes its old path;
//! [`timed`] and [`table`] are the plain call and the plain lock after one atomic load; no clock
//! read, no line, no meta.

use std::sync::MutexGuard;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use crate::watch::Remapping;

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_REMAP_WAIT_UNLOCKED";

/// The black box's meta key (the plan row's `amd.remap_wait`).
pub const META: &str = "amd.remap_wait";

/// The black box's code for the second's counts (the registry's spare 714, `amd.remap_wait`).
pub const EV_REMAP_WAIT: u16 = 714;

/// A wait for the readers this long or longer is a "long" one (the plan's 0.1 ms gate).
pub const LONG_US: u64 = 100;

static ON: super::super::Switch = super::super::Switch::new(SWITCH);

/// Whether a mapping call waits for the readers with its table let go ([`change`]). Off: one
/// atomic load once the host is made.
#[inline]
pub fn unlocked() -> bool {
    ON.on()
}

/// Whether the plan's counters count these waits.
#[inline]
fn counting() -> bool {
    super::super::w0::on()
}

/// What the mapping call's plan says under its table: nothing to change (with what to return), or
/// a change of the bytes `[from, to)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<R> {
    Done(R),
    Change { from: usize, to: usize },
}

/// Whether `now` lies inside `waited` (both `[from, to)`): the change held covers it.
pub const fn covers(waited: (usize, usize), now: (usize, usize)) -> bool {
    now.0 >= waited.0 && now.1 <= waited.1
}

/// The union of two ranges `[from, to)` (the one waited for again).
pub const fn union(a: (usize, usize), b: (usize, usize)) -> (usize, usize) {
    (if a.0 < b.0 { a.0 } else { b.0 }, if a.1 > b.1 { a.1 } else { b.1 })
}

/// The change of `[at, at + len)` ([`crate::watch::title_memory_remapping`]), its wait for the
/// readers timed while counted. Off: the plain call.
pub fn timed(at: usize, len: usize) -> Remapping {
    if !counting() {
        return crate::watch::title_memory_remapping(at, len);
    }
    let since = Instant::now();
    let held = crate::watch::title_memory_remapping(at, len);
    COUNTS.waited(since.elapsed().as_micros() as u64);
    held
}

/// A mapping call's take of its table (`lock`), timed while counted. Off: the plain lock.
pub fn table<'a, T>(lock: impl FnOnce() -> MutexGuard<'a, T>) -> MutexGuard<'a, T> {
    if !counting() {
        return lock();
    }
    let since = Instant::now();
    let guard = lock();
    COUNTS.table(since.elapsed().as_micros() as u64);
    guard
}

/// With the switch on: the change a mapping call makes, with its wait for the readers made while
/// its table is let go (module docs). `guard` is the table, taken; `relock` takes it again; `plan`
/// says under the table what to change. Returns the table, held, and the change held over the
/// range the last plan named, or what the plan said when there is nothing to change. The plan runs
/// at least once and again after each wait.
pub fn change<'a, T, R>(
    guard: MutexGuard<'a, T>,
    mut relock: impl FnMut() -> MutexGuard<'a, T>,
    mut plan: impl FnMut(&T) -> Step<R>,
) -> (MutexGuard<'a, T>, Result<Remapping, R>) {
    let mut want = match plan(&guard) {
        Step::Done(r) => return (guard, Err(r)),
        Step::Change { from, to } => (from, to),
    };
    note_on();
    let mut guard = guard;
    loop {
        drop(guard);
        let held = timed(want.0, want.1 - want.0);
        guard = table(&mut relock);
        match plan(&guard) {
            Step::Done(r) => {
                COUNTS.rechecked(Recheck::Nothing);
                drop(held);
                return (guard, Err(r));
            }
            Step::Change { from, to } if covers(want, (from, to)) => {
                return (guard, Ok(held));
            }
            Step::Change { from, to } => {
                COUNTS.rechecked(Recheck::Widened);
                drop(held);
                want = union(want, (from, to));
            }
        }
    }
}

/// Once, the first time the switch changes a mapping call's order: the log line and the meta.
fn note_on() {
    static SAID: AtomicBool = AtomicBool::new(false);
    if SAID.swap(true, Relaxed) {
        return;
    }
    let text = format!(
        "title memory's mapping changes wait for reads in place with the mapping table let go, then take it again and \
         recheck ({SWITCH}; sc-streaming-11)"
    );
    tracing::info!("{text}");
    if mudskipper_blackbox::running() && !counting() {
        mudskipper_blackbox::set_meta(META, &text);
    }
}

#[derive(Clone, Copy)]
enum Recheck {
    /// The plan found nothing to change any more after the wait.
    Nothing,
    /// The range moved out of the one waited for: waited again over the union.
    Widened,
}

/// What the counters hold.
pub struct Counts {
    /// Changes, their wait for the readers µs, the longest µs, the waits of [`LONG_US`] or more.
    changes: AtomicU64,
    wait_us: AtomicU64,
    wait_max_us: AtomicU64,
    long: AtomicU64,
    /// Takes of the table that waited 1 µs or more, their µs, the longest µs.
    table_n: AtomicU64,
    table_us: AtomicU64,
    table_max_us: AtomicU64,
    /// Rechecks after the wait: nothing to change, widened.
    nothing: AtomicU64,
    widened: AtomicU64,
    /// When the last line was said (ms on [`crate::host::now_ms`]); 0 = not yet.
    last_ms: AtomicU64,
}

/// One second's counts, taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub changes: u64,
    pub wait_us: u64,
    pub wait_max_us: u64,
    pub long: u64,
    pub table_n: u64,
    pub table_us: u64,
    pub table_max_us: u64,
    pub nothing: u64,
    pub widened: u64,
    pub interval_ms: u64,
}

impl Counts {
    pub(crate) const fn new() -> Self {
        Self {
            changes: AtomicU64::new(0),
            wait_us: AtomicU64::new(0),
            wait_max_us: AtomicU64::new(0),
            long: AtomicU64::new(0),
            table_n: AtomicU64::new(0),
            table_us: AtomicU64::new(0),
            table_max_us: AtomicU64::new(0),
            nothing: AtomicU64::new(0),
            widened: AtomicU64::new(0),
            last_ms: AtomicU64::new(0),
        }
    }

    fn waited(&self, us: u64) {
        self.changes.fetch_add(1, Relaxed);
        self.wait_us.fetch_add(us, Relaxed);
        self.wait_max_us.fetch_max(us, Relaxed);
        if us >= LONG_US {
            self.long.fetch_add(1, Relaxed);
        }
    }

    fn table(&self, us: u64) {
        if us == 0 {
            return;
        }
        self.table_n.fetch_add(1, Relaxed);
        self.table_us.fetch_add(us, Relaxed);
        self.table_max_us.fetch_max(us, Relaxed);
    }

    fn rechecked(&self, r: Recheck) {
        if !counting() {
            return;
        }
        match r {
            Recheck::Nothing => self.nothing.fetch_add(1, Relaxed),
            Recheck::Widened => self.widened.fetch_add(1, Relaxed),
        };
    }

    /// The counts, emptied, if a change was counted and a second has gone since the last take
    /// (the first take is due at once).
    fn take_if_due(&self, now_ms: u64) -> Option<Taken> {
        if self.changes.load(Relaxed) == 0 {
            return None;
        }
        let last = self.last_ms.load(Relaxed);
        if last != 0 && now_ms < last + 1000 {
            return None;
        }
        if self.last_ms.compare_exchange(last, now_ms.max(1), Relaxed, Relaxed).is_err() {
            return None;
        }
        Some(Taken {
            changes: self.changes.swap(0, Relaxed),
            wait_us: self.wait_us.swap(0, Relaxed),
            wait_max_us: self.wait_max_us.swap(0, Relaxed),
            long: self.long.swap(0, Relaxed),
            table_n: self.table_n.swap(0, Relaxed),
            table_us: self.table_us.swap(0, Relaxed),
            table_max_us: self.table_max_us.swap(0, Relaxed),
            nothing: self.nothing.swap(0, Relaxed),
            widened: self.widened.swap(0, Relaxed),
            interval_ms: if last == 0 { 0 } else { now_ms - last },
        })
    }
}

static COUNTS: Counts = Counts::new();

/// The plan row's log line for one second's counts.
pub fn line(on: bool, t: &Taken) -> String {
    let ms = |us: u64| us as f64 / 1000.0;
    format!(
        "mapping changes: {}, waited for reads in place {:.3} ms, max {:.3} ms ({} of {LONG_US} µs or more); mapping \
         table waits {}, {:.3} ms, max {:.3} ms; after the wait {} found nothing to change, {} waited again wider; over \
         {} ms (table let go for the wait: {}; {SWITCH}, CMAC_AMD_W0_COUNTERS; sc-streaming-11)",
        t.changes,
        ms(t.wait_us),
        ms(t.wait_max_us),
        t.long,
        t.table_n,
        ms(t.table_us),
        ms(t.table_max_us),
        t.nothing,
        t.widened,
        t.interval_ms,
        if on { "on" } else { "off" },
    )
}

/// Hook (`XMemMapPhysicalPages`, before it takes its table): the line and the meta, at most once a
/// second, when a change was counted. Off: one atomic load.
pub fn say() {
    if !counting() {
        return;
    }
    let Some(t) = COUNTS.take_if_due(crate::host::now_ms()) else { return };
    let text = line(unlocked(), &t);
    tracing::info!(changes = t.changes, wait_max_us = t.wait_max_us, long = t.long, "{text}");
    if mudskipper_blackbox::running() {
        mudskipper_blackbox::set_meta(META, &text);
        // The registry's spare 714 (`amd.remap_wait`, named at the hook pass): aux bit 0 the table
        // let go for the wait, bit 1 counted.
        let pack = mudskipper_blackbox::payload::pack_u32x2;
        super::super::event(
            EV_REMAP_WAIT,
            u16::from(unlocked()) | 2,
            [
                pack(t.changes, t.wait_us),
                pack(t.wait_max_us, t.long),
                pack(t.table_n, t.table_us),
                pack(t.nothing, t.widened),
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::Duration;

    /// Far from the watch's own tests' bytes.
    const BASE: usize = 0x7b6b_0000_0000;

    #[test]
    fn off_or_on_another_card_the_order_is_todays() {
        assert!(!crate::amd_speed::test_card(false, unlocked));
        assert!(!crate::amd_speed::on_for(true, false));
        assert!(!crate::amd_speed::on_for(false, true));
        assert!(SWITCH.starts_with(crate::amd_speed::PREFIX));
        // Another card: the counters are off, so `timed` and `table` are the plain call and lock,
        // and nothing is counted.
        let before = COUNTS.changes.load(SeqCst) + COUNTS.table_n.load(SeqCst);
        let m = Mutex::new(7u32);
        crate::amd_speed::test_card(false, || {
            assert_eq!(*table(|| m.lock().unwrap()), 7);
            drop(timed(BASE + 0x4000_0000, 4096));
            say();
        });
        assert_eq!(COUNTS.changes.load(SeqCst) + COUNTS.table_n.load(SeqCst), before);
    }

    #[test]
    fn ranges() {
        assert!(covers((0, 10), (0, 10)));
        assert!(covers((0, 10), (2, 8)));
        assert!(!covers((0, 10), (2, 11)));
        assert!(!covers((4, 10), (2, 8)));
        assert_eq!(union((4, 10), (2, 8)), (2, 10));
        assert_eq!(union((0, 4), (8, 12)), (0, 12));
    }

    #[test]
    fn nothing_to_change_takes_no_change_and_keeps_the_table() {
        let m = Mutex::new(());
        let mut calls = 0;
        let (g, r) = change(m.lock().unwrap(), || m.lock().unwrap(), |_| {
            calls += 1;
            Step::<u8>::Done(5)
        });
        assert_eq!(r.err(), Some(5));
        assert_eq!(calls, 1);
        assert!(m.try_lock().is_err(), "the table is not held on return");
        drop(g);
    }

    /// The race test: while the change waits for a reader, the table is free for another mapping
    /// call; once `change` returns, the table is held and no read of the bytes begins.
    #[test]
    fn the_wait_lets_the_table_go_and_returns_holding_both() {
        let at = BASE;
        let table = Mutex::new((at, at + 4096));
        let reader = crate::watch::title_memory_reading(at + 1024, 64);
        let got_table = AtomicBool::new(false);
        let released = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let mapper = scope.spawn(|| {
                let (g, r) = change(table.lock().unwrap(), || table.lock().unwrap(), |&(from, to)| {
                    Step::<()>::Change { from, to }
                });
                let held = r.ok().expect("a change");
                assert!(released.load(SeqCst), "the change began under a read over its bytes");
                assert!(crate::watch::title_memory_reading_now(at + 1024, 16).is_none(), "a read began under the change");
                drop(g);
                drop(held);
            });
            // Another mapping call takes the table while the change waits for the reader.
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                std::thread::sleep(Duration::from_millis(20));
                if let Ok(g) = table.try_lock() {
                    got_table.store(true, SeqCst);
                    drop(g);
                    break;
                }
                assert!(Instant::now() < deadline, "the table stayed held across the wait");
            }
            assert!(got_table.load(SeqCst));
            released.store(true, SeqCst);
            drop(reader);
            mapper.join().unwrap();
        });
        assert!(crate::watch::title_memory_reading_now(at + 1024, 16).is_some());
    }

    /// The range moved while the table was let go: the change waits again over the union and
    /// returns holding all of it.
    #[test]
    fn a_range_that_moved_is_waited_for_again_over_the_union() {
        let at = BASE + 0x100_0000;
        let table = Mutex::new((at, at + 4096));
        let plans = std::sync::atomic::AtomicUsize::new(0);
        // Two readers on threads of their own (one read per thread): one over the first range, one
        // over the range it moves to. Each ends when told.
        let end = [AtomicBool::new(false), AtomicBool::new(false)];
        let begun = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for (k, place) in [at + 16, at + 0x1_0000].into_iter().enumerate() {
                let (end, begun) = (&end, &begun);
                scope.spawn(move || {
                    let r = crate::watch::title_memory_reading(place, 64);
                    begun.fetch_add(1, SeqCst);
                    while !end[k].load(SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    drop(r);
                });
            }
            while begun.load(SeqCst) < 2 {
                std::thread::sleep(Duration::from_millis(5));
            }
            let mapper = scope.spawn(|| {
                let (g, r) = change(table.lock().unwrap(), || table.lock().unwrap(), |&(from, to)| {
                    plans.fetch_add(1, SeqCst);
                    Step::<()>::Change { from, to }
                });
                let held = r.ok().expect("a change");
                assert!(end[1].load(SeqCst), "the change began under the second read");
                // Held over both the first range and the new one.
                assert!(crate::watch::title_memory_reading_now(at + 16, 16).is_none());
                assert!(crate::watch::title_memory_reading_now(at + 0x1_0000, 16).is_none());
                assert_eq!(*g, (at + 0x1_0000, at + 0x2_0000));
                drop(g);
                drop(held);
            });
            // While the change waits for the first reader, another call moves the range out of it,
            // onto the second reader's bytes; then the readers end, the first one first.
            std::thread::sleep(Duration::from_millis(50));
            *table.lock().unwrap() = (at + 0x1_0000, at + 0x2_0000);
            end[0].store(true, SeqCst);
            std::thread::sleep(Duration::from_millis(50));
            end[1].store(true, SeqCst);
            mapper.join().unwrap();
        });
        assert!(plans.load(SeqCst) >= 2, "the plan was not run again after the wait");
        assert!(crate::watch::title_memory_reading_now(at + 0x1_0000, 16).is_some());
    }

    #[test]
    fn counts_and_line() {
        let counts = Counts::new();
        assert_eq!(counts.take_if_due(5_000), None, "nothing counted, no line");
        counts.waited(40);
        counts.waited(250);
        counts.table(0);
        counts.table(300);
        let t = counts.take_if_due(5_000).unwrap();
        assert_eq!((t.changes, t.wait_us, t.wait_max_us, t.long), (2, 290, 250, 1));
        assert_eq!((t.table_n, t.table_us, t.table_max_us, t.interval_ms), (1, 300, 300, 0));
        counts.waited(10);
        assert_eq!(counts.take_if_due(5_500), None, "not a second yet");
        let t = counts.take_if_due(6_000).unwrap();
        assert_eq!((t.changes, t.interval_ms), (1, 1000));
        let l = line(false, &t);
        assert!(l.starts_with("mapping changes: 1, waited for reads in place 0.010 ms, max 0.010 ms"), "{l}");
        assert!(l.contains("table let go for the wait: off"), "{l}");
    }
}
