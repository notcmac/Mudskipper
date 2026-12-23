//! `CMAC_THIN_SPIN_US`: a short look for the next step before a translator or
//! a submission sleeps. Off unless set.
//!
//! Ported 2026-12-22 from vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later,
//! efb4938), crates/larp-gpu/src/list/thin.rs: `Spin`, `spin_until`,
//! `may_spin` and `ReadyQueue::given`. SPDX-License-Identifier:
//! GPL-3.0-or-later.

use super::{early, held};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::*};

/// Translators that may spin at once: the title records on up to six threads
/// or more, and each spinner takes a processor one of them could have.
pub(super) const SPINNERS_MOST: usize = 2;

/// `CMAC_THIN_SPIN_US` (off unless set, at most 200; vodka's
/// `LARP_THIN_SPIN_US`): the longest a translator (after a list that is still
/// being recorded) or a submission (before a list about to end) watches for the
/// next step before it sleeps. It trades processor time for wakes, which only a
/// run on the machine can price.
pub(super) fn spin_us() -> u32 {
    static US: OnceLock<u32> = OnceLock::new();
    *US.get_or_init(|| spin_us_from(std::env::var("CMAC_THIN_SPIN_US").ok().as_deref()))
}

fn spin_us_from(asked: Option<&str>) -> u32 {
    asked.and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0).min(200)
}

/// One thread's spin before it sleeps, sized by whether the last ones paid:
/// doubled (to the limit) when the awaited step came in time, halved when it
/// did not. Once too short to matter it rests, and only one chance in
/// [`Spin::REST`] is tried, so that a thread with nothing to do sleeps.
pub(super) struct Spin {
    us: u32,
    rest: u32,
}

impl Spin {
    const LEAST: u32 = 8;
    const REST: u32 = 16;

    pub(super) const fn new(most: u32) -> Self {
        Self { us: most, rest: 0 }
    }

    /// How long to spin now (0: sleep at once).
    pub(super) fn next(&mut self, most: u32) -> u32 {
        if self.rest > 1 {
            self.rest -= 1;
            return 0;
        }
        if self.rest == 1 {
            self.rest = 0;
            self.us = Self::LEAST;
        }
        self.us.min(most)
    }

    pub(super) fn ended(&mut self, came: bool, most: u32) {
        SPINS[usize::from(!came)].fetch_add(1, Relaxed);
        if came {
            self.us = (self.us * 2).min(most);
        } else {
            self.us /= 2;
            if self.us < Self::LEAST {
                self.rest = Self::REST;
            }
        }
    }
}

/// Watches `came` for at most `us` microseconds: whether it was seen.
pub(super) fn spin_until(us: u32, came: impl Fn() -> bool) -> bool {
    let start = std::time::Instant::now();
    let most = std::time::Duration::from_micros(us.into());
    loop {
        for _ in 0..32 {
            if came() {
                return true;
            }
            std::hint::spin_loop();
        }
        if start.elapsed() >= most {
            return came();
        }
    }
}

/// Spins that saw what they waited for, and those that did not.
static SPINS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Those, for the log line; none with the switch off.
pub(super) fn counts() -> Option<[u64; 2]> {
    (spin_us() != 0).then(|| SPINS.each_ref().map(|n| n.load(Relaxed)))
}

/// Moves when an entry is queued while a translator spins.
static GIVEN: AtomicU64 = AtomicU64::new(0);

/// A submission's spin before it sleeps on a list in its last chunk: `came` is
/// what it would be woken for.
pub(super) fn before_submission_sleeps(came: impl Fn() -> bool) {
    thread_local! {
        static SPIN: std::cell::RefCell<Option<Spin>> = const { std::cell::RefCell::new(None) };
    }
    let most = spin_us();
    SPIN.with_borrow_mut(|spin| {
        let spin = spin.get_or_insert_with(|| Spin::new(most));
        let us = spin.next(most);
        if us != 0 {
            spin.ended(spin_until(us, came), most);
        }
    });
}

/// An entry was just queued: whether one of `idle` sleeping translators has to
/// be woken for it. Not while a spinning one is there for every entry: each
/// leaves its spin under this lock and takes an entry before it could sleep, so
/// none is left behind, also when its time runs out right now.
pub(super) fn given(ready: &early::Ready, idle: usize) -> bool {
    if ready.spinning != 0 {
        GIVEN.fetch_add(1, Release);
    }
    idle != 0 && ready.queue.len() > ready.spinning
}

/// A translator's spin between recordings, with the queue let go of meanwhile;
/// `None` if it is to sleep. `raised`: it has more than normal priority, at
/// which it never spins.
pub(super) fn between_recordings<'a>(
    queue: &'a std::sync::Mutex<early::Ready>,
    mut ready: std::sync::MutexGuard<'a, early::Ready>,
    spin: &mut Spin,
    most: u32,
    raised: bool,
) -> (std::sync::MutexGuard<'a, early::Ready>, bool) {
    if raised || ready.spinning >= SPINNERS_MOST {
        return (ready, false);
    }
    let us = spin.next(most);
    if us == 0 {
        return (ready, false);
    }
    ready.spinning += 1;
    let seen = GIVEN.load(Acquire);
    drop(ready);
    let came = spin_until(us, || GIVEN.load(Acquire) != seen);
    spin.ended(came, most);
    let mut ready = held(queue);
    ready.spinning -= 1;
    (ready, true)
}

// From vodka v0.9.0's scheduler tests.
#[cfg(test)]
mod tests {
    use super::super::Recording;
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Condvar, Mutex};

    #[test]
    fn spin_is_off_unless_asked_for_and_bounded() {
        for asked in [None, Some(""), Some("0"), Some("off"), Some("-5")] {
            assert_eq!(spin_us_from(asked), 0);
        }
        assert_eq!(spin_us_from(Some(" 50 ")), 50);
        assert_eq!(spin_us_from(Some("100000")), 200);
        assert_eq!(Spin::new(0).next(0), 0);
    }

    #[test]
    fn spin_grows_on_success_and_an_idle_thread_almost_never_spins() {
        let mut spin = Spin::new(64);
        assert_eq!(spin.next(64), 64);
        spin.ended(false, 64);
        assert_eq!(spin.next(64), 32);
        spin.ended(true, 64);
        assert_eq!(spin.next(64), 64);
        spin.ended(true, 64);
        assert_eq!(spin.next(64), 64, "never past the limit");
        // Nothing ever comes: what it burns over many sleeps stays small.
        let mut burnt = 0;
        for _ in 0..1600 {
            let us = spin.next(64);
            if us != 0 {
                burnt += us;
                spin.ended(false, 64);
            }
        }
        assert!(burnt <= 64 + 32 + 16 + 8 + 100 * Spin::LEAST, "{burnt} us");
        // One success after a rest and it grows again.
        assert!((0..100).any(|_| spin.next(64) != 0));
        spin.ended(true, 64);
        assert_eq!(spin.next(64), 2 * Spin::LEAST);
    }

    #[test]
    fn spin_never_runs_at_a_raised_priority_or_with_two_others_at_it() {
        let queue = Mutex::new(early::Ready::new());
        let mut spin = Spin::new(1);
        let mut tried = |raised, spinning| {
            let mut ready = held(&queue);
            ready.spinning = spinning;
            let (ready, spun) = between_recordings(&queue, ready, &mut spin, 1, raised);
            assert_eq!(ready.spinning, spinning);
            spun
        };
        assert!(!tried(true, 0));
        assert!(!tried(false, SPINNERS_MOST));
        assert!(tried(false, 0));
    }

    #[test]
    fn spin_ends_when_the_step_comes_or_its_time_is_up() {
        let calls = std::cell::Cell::new(0);
        assert!(spin_until(1_000_000, || {
            calls.set(calls.get() + 1);
            calls.get() == 40
        }));
        assert_eq!(calls.get(), 40);
        assert!(!spin_until(20, || false));
    }

    fn job() -> Arc<Recording> {
        Arc::new(Recording::new(0))
    }

    #[test]
    fn spin_takes_the_wake_only_while_a_spinner_is_there_for_every_entry() {
        let mut ready = early::Ready::new();
        ready.queue.push_back(job());
        assert!(!given(&ready, 0), "nobody sleeps");
        assert!(given(&ready, 2), "no spinner: wake a sleeper");
        ready.spinning = 1;
        let before = GIVEN.load(Acquire);
        assert!(!given(&ready, 2), "the spinner takes the one entry");
        assert_ne!(GIVEN.load(Acquire), before, "and is told");
        ready.queue.push_back(job());
        assert!(given(&ready, 2), "a second entry needs a sleeper");
    }

    /// The race a skipped wake must survive: a spin's time runs out as an entry
    /// is queued. The threads really sleep here, and only a wake that [`given`]
    /// asks for ends it: a stranded entry times out.
    #[test]
    fn spin_that_times_out_never_strands_an_entry() {
        const ENTRIES: usize = 3_000;
        let queue = Mutex::new((early::Ready::new(), 0usize));
        // (One lock for the queue and the sleepers' count, as READY covers both.)
        let work = Condvar::new();
        let stop = AtomicBool::new(false);
        let (taken, took) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            for _ in 0..3 {
                let (queue, work, stop, taken) = (&queue, &work, &stop, taken.clone());
                scope.spawn(move || {
                    let mut expecting = false;
                    let mut ready = held(queue);
                    loop {
                        if ready.0.queue.pop_front().is_some() {
                            taken.send(()).unwrap();
                            expecting = true;
                            continue;
                        }
                        if stop.load(Acquire) {
                            return;
                        }
                        if std::mem::take(&mut expecting) && ready.0.spinning < SPINNERS_MOST {
                            ready.0.spinning += 1;
                            let seen = GIVEN.load(Acquire);
                            drop(ready);
                            spin_until(2, || GIVEN.load(Acquire) != seen);
                            ready = held(queue);
                            ready.0.spinning -= 1;
                            continue;
                        }
                        ready.1 += 1;
                        ready = work.wait(ready).unwrap();
                        ready.1 -= 1;
                    }
                });
            }
            let mut stranded = 0;
            for i in 0..ENTRIES {
                let wake = {
                    let mut ready = held(&queue);
                    ready.0.queue.push_back(job());
                    given(&ready.0, ready.1)
                };
                if wake {
                    work.notify_one();
                }
                // One at a time, so that nobody but the waker's choice helps; a
                // varying pause walks the push across the spin's end.
                if took.recv_timeout(std::time::Duration::from_secs(5)).is_err() {
                    stranded += 1;
                    break;
                }
                spin_until((i % 5) as u32, || false);
            }
            stop.store(true, Release);
            drop(held(&queue));
            work.notify_all();
            assert_eq!(stranded, 0);
        });
        let ready = held(&queue);
        assert_eq!((ready.0.spinning, ready.1), (0, 0));
    }
}
