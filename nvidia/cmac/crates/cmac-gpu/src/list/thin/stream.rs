//! What the streaming asks of the threads that translate: how many of them may
//! be raised while the title's own reading and unpacking threads have a
//! backlog, on a small processor.
//!
//! Ported 2026-12-22 from vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later,
//! efb4938), crates/larp-gpu/src/list/thin.rs: `StreamPressure`,
//! `DetileQueued`, `update_dstorage_pressure`, `boost_cap`, `boost_limit` and
//! `can_shed` (86f9bf3, on by default since c4a8763).
//! SPDX-License-Identifier: GPL-3.0-or-later.
//!
//! Not ported: `LARP_THIN_STREAM_YIELD`, vodka's older form (off there), in
//! which the title's threads translate while the streaming is behind. Vodka's
//! own measurement on six cores: 3 to 4% fewer frames a second and about 400 MB
//! more card memory.

use super::reserve;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};
use std::time::Instant;

/// `CMAC_THIN_BOOST_CAP_STREAMING` (on unless `0`; vodka's
/// `LARP_THIN_BOOST_CAP_STREAMING`): while the streaming has a backlog, on a
/// processor of at most 12 logical processors with no slower cores beside
/// them, one or two translators fewer may be raised above the title's threads.
fn boost_cap_streaming() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_THIN_BOOST_CAP_STREAMING", "fewer raised translators while streaming is behind")
}

/// The streaming's backlog, as those that queue its work publish it.
#[derive(Default)]
#[repr(align(64))]
pub(super) struct Backlog {
    /// The oldest waiting read's time in ms, and how many wait (at most 16).
    reads: AtomicU64,
    /// Pictures waiting to be unpacked.
    pub(super) detiles: AtomicUsize,
    /// Bit 0: behind. Above it, in ms: when it counts as caught up (0: not
    /// known yet).
    state: AtomicU64,
}

#[cfg(not(test))]
fn backlog() -> &'static Backlog {
    static BACKLOG: Backlog =
        Backlog { reads: AtomicU64::new(0), detiles: AtomicUsize::new(0), state: AtomicU64::new(0) };
    &BACKLOG
}

/// Tests that queue work run beside each other: each has its own, and what it
/// queued takes the count with it to whatever thread lets go of it.
#[cfg(test)]
fn backlog() -> std::sync::Arc<Backlog> {
    thread_local! {
        static BACKLOG: std::sync::Arc<Backlog> = std::sync::Arc::default();
    }
    BACKLOG.with(std::sync::Arc::clone)
}

fn ms(at: Instant) -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    at.saturating_duration_since(*START.get_or_init(|| at)).as_millis() as u64
}

impl Backlog {
    pub(super) fn publish(&self, waiting: usize, oldest: u64) {
        self.reads.store(if waiting == 0 { 0 } else { oldest << 5 | waiting.min(16) as u64 }, Release);
    }

    /// Reads waiting (at most 16), the oldest one's age in ms, and pictures to
    /// unpack.
    pub(super) fn backlog(&self, now: u64) -> (u64, u64, usize) {
        let reads = self.reads.load(Acquire);
        let waiting = reads & 31;
        (waiting, if waiting != 0 { now.saturating_sub(reads >> 5) } else { 0 }, self.detiles.load(Acquire))
    }

    pub(super) fn nothing_waits(&self) -> bool {
        self.reads.load(Acquire) == 0 && self.detiles.load(Acquire) < 8
    }

    fn quiet(&self) -> bool {
        self.state.load(Acquire) == 0 && self.nothing_waits()
    }

    /// Whether the streaming is behind now. Looked at by readers too, not only
    /// when something is queued: a stalled read ages with no event, and nothing
    /// follows the last one. Once behind, it is for 50 ms at least.
    fn behind(&self, now: u64) -> bool {
        let mut old = self.state.load(Acquire);
        loop {
            let (waiting, age, detiles) = self.backlog(now);
            let deadline = old >> 1;
            let new = if age >= 15 || waiting >= 8 || detiles >= 12 {
                1
            } else if old != 0 && deadline == 0 {
                (now + 50) << 1 | 1
            } else if old != 0 && now < deadline {
                old
            } else {
                0
            };
            if new == old {
                return new != 0;
            }
            match self.state.compare_exchange_weak(old, new, AcqRel, Acquire) {
                Ok(_) => return new != 0,
                Err(actual) => old = actual,
            }
        }
    }
}

/// For the storage module, with its scheduler locked: how many reads wait and
/// since when the oldest does. Takes no lock and makes nothing.
pub fn update_dstorage_pressure(waiting: usize, oldest: Option<Instant>) {
    let shed = reserve::adaptive_shed();
    if shed.is_some() || boost_cap_streaming() {
        backlog().publish(waiting, oldest.map_or(0, ms));
        if let Some(shed) = shed {
            observe(shed);
        }
    }
}

/// `shed` looks at the backlog now.
pub(super) fn observe(shed: &reserve::AdaptiveShed) {
    shed.observe(&backlog(), || ms(Instant::now()));
}

/// Kept with a picture that waits to be unpacked, from its queueing until a
/// worker takes it or its queue goes. One refused or unpacked at once has none.
// (Its user is `texevents`: 2026-12-22.)
pub(crate) struct DetileQueued {
    #[cfg(test)]
    of: std::sync::Arc<Backlog>,
}

impl DetileQueued {
    pub(crate) fn new() -> Self {
        let of = backlog();
        of.detiles.fetch_add(1, AcqRel);
        Self {
            #[cfg(test)]
            of,
        }
    }
}

impl Drop for DetileQueued {
    fn drop(&mut self) {
        #[cfg(test)]
        let of = &self.of;
        #[cfg(not(test))]
        let of = backlog();
        of.detiles.fetch_sub(1, AcqRel);
    }
}

/// Whether a processor is small enough for the limit: up to 12 logical
/// processors for the frame's threads, none of slower cores beside them.
fn small(logical: usize, background: usize) -> bool {
    background == 0 && logical <= 12
}

/// How many of `n` translators may be raised at once while the streaming is
/// behind. One of two still: the one a submission sleeps on needs a place.
fn boost_cap(logical: usize, n: usize) -> usize {
    (logical / 2).saturating_sub(2).max(2).min(n.saturating_sub(1).max(1))
}

/// How many of the `n` translators may be raised now. While the streaming is
/// behind, one place is kept for the list a submission really sleeps on
/// (`blocked`).
pub(super) fn boost_limit(n: usize, blocked: bool) -> usize {
    let bus = backlog();
    if bus.quiet() {
        return n;
    }
    let logical = crate::frame_logical();
    if !small(logical, crate::background_logical()) || !boost_cap_streaming() || !bus.behind(ms(Instant::now())) {
        return n;
    }
    boost_cap(logical, n) - usize::from(!blocked)
}

#[cfg(test)]
mod tests {
    use super::*;

    // From vodka v0.9.0's `translator_pool_and_streaming_boosts_follow_worker_affinity`.
    #[test]
    fn one_or_two_translators_fewer_may_be_raised_while_streaming_is_behind() {
        for (logical, n, cap) in [(12, 6, 4), (8, 3, 2), (8, 2, 1), (6, 2, 1), (4, 1, 1), (10, 5, 3)] {
            assert_eq!(boost_cap(logical, n), cap, "{logical} processors, {n} translators");
        }
        assert!(small(12, 0));
        assert!(!small(16, 0));
        assert!(!small(12, 4), "slower cores take the streaming's work");
    }

    // From vodka v0.9.0's `streaming_cap_reserves_a_donor_without_shedding_or_parking`.
    #[test]
    fn a_backlog_counts_from_its_age_or_depth_and_ends_after_50_quiet_ms() {
        for (waiting, age, detiles) in [(1, 15, 0), (8, 0, 0), (0, 0, 12)] {
            let bus = Backlog::default();
            assert!(bus.quiet());
            assert!(!bus.behind(0));
            bus.publish(waiting, 100);
            bus.detiles.store(detiles, Release);
            if age != 0 {
                assert!(!bus.behind(100 + age - 1));
            }
            assert!(bus.behind(100 + age));
            bus.publish(0, 0);
            bus.detiles.store(0, Release);
            // The first quiet look starts the 50 ms.
            assert!(bus.behind(200));
            assert!(bus.behind(249));
            assert!(!bus.behind(250));
            assert!(bus.quiet());
        }
        // Behind again within them: the wait starts anew.
        let bus = Backlog::default();
        bus.publish(8, 0);
        assert!(bus.behind(10));
        bus.publish(0, 0);
        assert!(bus.behind(20));
        bus.publish(9, 0);
        assert!(bus.behind(60));
        bus.publish(0, 0);
        assert!(bus.behind(80));
        assert!(bus.behind(129));
        assert!(!bus.behind(130));
    }

    // From vodka v0.9.0's `detile_markers_balance_on_another_thread_without_sharing_test_pressure`.
    #[test]
    fn queued_pictures_are_counted_until_whoever_has_them_lets_go() {
        let markers: Vec<_> = (0..9).map(|_| DetileQueued::new()).collect();
        let bus = backlog();
        assert_eq!(bus.detiles.load(Acquire), 9);
        assert!(!bus.quiet());
        std::thread::spawn(move || {
            assert_eq!(backlog().detiles.load(Acquire), 0, "another test's own");
            drop(markers);
        })
        .join()
        .unwrap();
        assert_eq!(bus.detiles.load(Acquire), 0);
    }
}
