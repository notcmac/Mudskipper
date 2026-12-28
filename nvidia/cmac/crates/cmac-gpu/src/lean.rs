//! What the recording threads write to memory of one another at every bind, left out
//! (`CMAC_LEAN_BINDS`, on unless `0`; ours, 2026-12-26).
//!
//! A count that eight threads add to is one line of memory that all of them write: each
//! addition waits until the line has come over from the processor core that had it last.
//! Taken of the engine at work on four cores, 8 in 100 of the recording threads' time went
//! into such instructions: counters that only the log reads, and the counts of host copies
//! that every list uses and nobody lets go. The rule is Darner Native's ("recorders share no
//! counters", `native/docs/PC_RENDER.md` of darner-native, GPL-3.0-or-later; there one shared
//! counter had cost a third of the frame). No code of it is here.
//!
//! What it switches: the counters below kept per thread ([`Tally`]), the large buffers of
//! streamed geometry lent without a lock or a count (`crate::pieces::lent`), and a bundle's
//! views copied by one call (`crate::descriptor::host`, `copy_views`).

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

/// `CMAC_LEAN_BINDS`: read once, said once. (`CMAC_TURNS=heavybinds` takes it back by turns.)
#[inline]
pub(crate) fn binds() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = cmac_core::switch::on_unless_off("CMAC_LEAN_BINDS");
        tracing::info!(on, "perf: binds write no memory that other recording threads write (CMAC_LEAN_BINDS)");
        on
    });
    on && !crate::turns::on(crate::turns::Way::HeavyBinds)
}

const LANES: usize = 32;

/// (Two lines each: a processor fetches them in pairs.)
#[repr(align(128))]
struct Lane(AtomicU64);

/// A count many threads add to at every draw and few read.
pub(crate) struct Tally([Lane; LANES]);

impl Tally {
    pub(crate) const fn new() -> Tally {
        Tally([const { Lane(AtomicU64::new(0)) }; LANES])
    }

    /// Adds `n`. What this thread's part of the count was before.
    #[inline]
    pub(crate) fn add(&self, n: u64) -> u64 {
        let lane = if binds() { lane() } else { 0 };
        self.0[lane].0.fetch_add(n, Relaxed)
    }

    /// All that was added.
    pub(crate) fn sum(&self) -> u64 {
        self.0.iter().fold(0, |all, lane| all.wrapping_add(lane.0.load(Relaxed)))
    }

    /// All that was added since the last take.
    #[cfg(any(test, feature = "diagnostics"))]
    pub(crate) fn take(&self) -> u64 {
        self.0.iter().fold(0, |all, lane| all.wrapping_add(lane.0.swap(0, Relaxed)))
    }
}

/// The lane of this thread: its own, up to [`LANES`] threads that count.
#[inline]
fn lane() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local! {
        static MINE: Cell<usize> = const { Cell::new(usize::MAX) };
    }
    MINE.with(|mine| {
        if mine.get() == usize::MAX {
            mine.set(NEXT.fetch_add(1, Relaxed) % LANES);
        }
        mine.get()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tally_holds_what_every_thread_added() {
        static ALL: Tally = Tally::new();
        std::thread::scope(|scope| {
            for _ in 0..LANES + 5 {
                scope.spawn(|| (0..1000).for_each(|_| _ = ALL.add(3)));
            }
        });
        let all = (LANES as u64 + 5) * 3000;
        assert_eq!((ALL.sum(), ALL.take(), ALL.sum()), (all, all, 0));
    }

    #[test]
    fn a_thread_is_told_its_own_part() {
        static ALL: Tally = Tally::new();
        assert_eq!((ALL.add(2), ALL.add(5)), (0, 2));
    }
}
