//! A pipeline the driver may never be done with holds no frame.
//!
//! A wait for a worker ends after `CMAC_PIPELINE_WAIT_MOST_S` (15 s, `super::make`). Until
//! 2026-12-28 every later draw with that pipeline waited again within its frame's budget, half a
//! second and more, for as long as the driver was at it: a game at two frames a second. Now the
//! draws wait so for [`HOPE`] more, and after that not at all while a worker still makes it. They
//! go without it, and with it again from the frame it is there.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How long draws still wait, each within its frame's budget, after a wait was given up.
const HOPE: Duration = Duration::from_secs(15);

/// Milliseconds since the first question, and never 0.
fn clock() -> u64 {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// When a wait for a pipeline was first given up. 0: none was.
pub(super) struct GivenUp(AtomicU64);

impl GivenUp {
    pub(super) const fn not() -> GivenUp {
        GivenUp(AtomicU64::new(0))
    }

    /// A wait for it ended without it. (The first one counts.)
    pub(super) fn now(&self) {
        let _ = self.0.compare_exchange(0, clock(), Ordering::Relaxed, Ordering::Relaxed);
    }

    /// Whether one ever did.
    pub(super) fn yet(&self) -> bool {
        self.0.load(Ordering::Relaxed) != 0
    }

    /// Whether no draw waits any more: one gave up longer than [`HOPE`] ago and a worker is at it
    /// still (`being_made`). What only stands in the queue is waited for as before: its turn comes.
    pub(super) fn hopeless(&self, being_made: bool) -> bool {
        self.hopeless_at(clock(), being_made)
    }

    fn hopeless_at(&self, now: u64, being_made: bool) -> bool {
        let at = self.0.load(Ordering::Relaxed);
        at != 0 && being_made && now.saturating_sub(at) >= HOPE.as_millis() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pipeline_is_hopeless_only_long_after_a_wait_was_given_up() {
        let hope = HOPE.as_millis() as u64;
        let p = GivenUp::not();
        assert!(!p.yet() && !p.hopeless_at(u64::MAX, true), "nobody gave up on it");
        p.now();
        let at = p.0.load(Ordering::Relaxed);
        assert!(p.yet() && at != 0);
        assert!(!p.hopeless(true), "it only just happened");
        assert!(!p.hopeless_at(at + hope - 1, true));
        assert!(p.hopeless_at(at + hope, true));
        assert!(!p.hopeless_at(at + hope, false), "nobody makes it: its turn in the queue comes");
    }

    /// Later waits do not push the end of the waiting further away.
    #[test]
    fn the_first_time_counts() {
        let p = GivenUp::not();
        p.0.store(7, Ordering::Relaxed);
        p.now();
        assert_eq!(p.0.load(Ordering::Relaxed), 7);
    }
}
