//! `CMAC_DSTORAGE_LATE_FIRST` (off unless `1`): a read that has waited too long
//! ([`super::urgent_read`]) is brought at the priority the title's own threads have.
//!
//! The workers run at the normal priority and the title's threads two steps above it, so on
//! a processor the title keeps full a late texture waits for the title to let go, on any
//! number of threads. The starvation guard ([`super::starvation_guard`]) raises one worker
//! by one step, up to 12 threads, and leaves it below the title. With this switch any worker
//! that takes a late read stands level with the title until the read has landed, then goes
//! back. Never more than [`seats`] of them at a time: raised workers take their time from the
//! title. Where no read is late nothing is raised.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

/// `THREAD_PRIORITY_HIGHEST`: what the title gives its threads.
const TITLE: i32 = 2;

/// The most workers raised at a time, on a processor with room for them.
const SEATS: usize = 4;

/// Workers raised now.
static TAKEN: AtomicUsize = AtomicUsize::new(0);
/// Late reads brought raised, late reads that found every seat taken, and the longest wait
/// of a raised one in microseconds: since the line was last said.
static RAISED: AtomicU64 = AtomicU64::new(0);
static NO_SEAT: AtomicU64 = AtomicU64::new(0);
static LONGEST_US: AtomicU64 = AtomicU64::new(0);

/// How many workers may be raised at a time on `threads` processor threads: a quarter of
/// them, one at least and [`SEATS`] at most.
fn seats(threads: usize) -> usize {
    (threads / 4).clamp(1, SEATS)
}

/// The priority and the seats, `None` with the switch off. Read once, said once.
fn asked() -> Option<(i32, usize)> {
    static ASKED: OnceLock<Option<(i32, usize)>> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let threads = std::thread::available_parallelism().map_or(8, |n| n.get());
        let on = super::topology::opt_in(std::env::var("CMAC_DSTORAGE_LATE_FIRST").ok().as_deref());
        let asked = on.then(|| (crate::modules::placement::capped_title_priority(TITLE), seats(threads)));
        tracing::info!(
            on,
            priority = asked.map_or(0, |a| a.0),
            workers = asked.map_or(0, |a| a.1),
            "DirectStorage: late reads brought at the title's own priority (CMAC_DSTORAGE_LATE_FIRST; off unless 1)"
        );
        asked
    })
}

/// Takes one of `seats` places of `taken`, if one is free.
fn sit(taken: &AtomicUsize, seats: usize) -> bool {
    taken.fetch_update(Relaxed, Relaxed, |n| (n < seats).then_some(n + 1)).is_ok()
}

/// A worker's raise, for as long as it is held.
pub(super) struct Raised {
    base: i32,
}

impl Drop for Raised {
    fn drop(&mut self) {
        super::set_priority(self.base);
        TAKEN.fetch_sub(1, Relaxed);
    }
}

/// Raises this worker, whose own priority is `base`, for a read of `class` that waited `age`
/// if the read is late, the switch is on and a place is free.
pub(super) fn raise(class: usize, age: Duration, base: i32) -> Option<Raised> {
    let (priority, seats) = asked()?;
    if priority <= base || !super::urgent_read(class, age) {
        return None;
    }
    if !sit(&TAKEN, seats) {
        NO_SEAT.fetch_add(1, Relaxed);
        return None;
    }
    if !super::set_priority(priority) {
        TAKEN.fetch_sub(1, Relaxed);
        return None;
    }
    RAISED.fetch_add(1, Relaxed);
    LONGEST_US.fetch_max(u64::try_from(age.as_micros()).unwrap_or(u64::MAX), Relaxed);
    Some(Raised { base })
}

/// With the minute's line of the streaming: what was brought raised since the last one.
pub(super) fn say() {
    let raised = RAISED.swap(0, Relaxed);
    let no_seat = NO_SEAT.swap(0, Relaxed);
    let longest = LONGEST_US.swap(0, Relaxed);
    if raised + no_seat > 0 {
        tracing::info!(
            raised,
            no_seat,
            longest_wait_ms = longest / 1000,
            "DirectStorage: late reads of the last minute brought at the title's priority"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quarter_of_the_processor_at_most_four() {
        for (threads, most) in [(1, 1), (4, 1), (8, 2), (12, 3), (16, 4), (32, 4)] {
            assert_eq!(seats(threads), most, "{threads} threads");
        }
    }

    #[test]
    fn a_place_is_taken_only_while_one_is_free() {
        let taken = AtomicUsize::new(0);
        assert!(sit(&taken, 2) && sit(&taken, 2));
        assert!(!sit(&taken, 2), "both are taken");
        taken.fetch_sub(1, Relaxed);
        assert!(sit(&taken, 2), "one was given back");
    }

    #[test]
    fn nothing_is_raised_unless_asked() {
        assert!(raise(3, Duration::from_secs(1), 0).is_none());
    }
}
