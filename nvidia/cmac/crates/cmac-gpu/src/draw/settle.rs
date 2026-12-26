//! A list that met the frame's pass over the view heap while it ran closes behind it.
//!
//! Ported 2026-12-22 from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit
//! 82a3657, GPL-3.0-or-later), `crates/larp-gpu/src/draw.rs`: `HeapPassGate` and
//! `State::settle_before_close` (`LARP_HEAP_PASS_DEFER_WAIT`, on there), with the calls at the
//! closes in `list.rs`. `CMAC_HEAP_PASS_SETTLE` here, on unless `0`; off, such a list closes
//! whenever it is done, as before.
//!
//! Programs that pick buffers from the view heap by an index of their own read slots that one
//! pass a frame makes ready (`State::heap_buffers`). The first list of a frame that needs them
//! runs the pass; every other list goes on recording at once. That stays so. But such a list
//! could close, and run on the card, while the pass was still writing slots: its draws then read
//! a slot that showed the buffer of a frame before, or none. Here a list notes that the pass of
//! its frame had not finished, and its close waits for the pass to finish.
//!
//! **What is remembered:** the number of the pass the list waits for (`State::heap_pass_owed`,
//! 0: none), from the meeting to the list's close. It is taken (made 0) by the close itself,
//! and by `State::clear` at the list's reset. A pass of a later frame that finished counts too:
//! it made ready what the earlier one would have.
//!
//! **Why this cannot stop the game.** The pass holds [`WHOLE_PASS`] from its start until it has
//! published [`COMPLETED`]; it waits for no list's close. A thread that has claimed the pass and
//! not taken the lock yet is waited for by giving way, [`LONGEST`] at most: if it never comes (it
//! ended in a panic), the list closes as before, and that is said once.

use std::sync::atomic::{AtomicU64, Ordering::Acquire};
use std::sync::{Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

use super::State;

/// The last pass that finished: its frame plus one (`super::HeapPass`).
pub(super) static COMPLETED: AtomicU64 = AtomicU64::new(0);
/// Held by a pass while it runs.
pub(super) static WHOLE_PASS: Mutex<()> = Mutex::new(());

/// How long a close waits for a pass that nobody runs.
const LONGEST: Duration = Duration::from_millis(20);

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::on(&ON, "CMAC_HEAP_PASS_SETTLE", "a list closes only once the frame's pass over the view heap is done")
}

/// What a list that owed `owed` owes once it met the pass of `frame`, claimed by another list.
pub(super) fn met(owed: u64, frame: u64) -> u64 {
    let stamp = frame.saturating_add(1);
    if on() && COMPLETED.load(Acquire) < stamp { owed.max(stamp) } else { owed }
}

/// Waits until pass `owed` or a later one has finished, `longest` at most where none runs.
fn wait(completed: &AtomicU64, running: &Mutex<()>, owed: u64, longest: Duration) -> bool {
    let started = Instant::now();
    loop {
        if completed.load(Acquire) >= owed {
            return true;
        }
        // (A pass that runs holds it until it has published.)
        drop(running.lock().unwrap_or_else(|e| e.into_inner()));
        if completed.load(Acquire) >= owed {
            return true;
        }
        if started.elapsed() >= longest {
            return false;
        }
        std::thread::yield_now();
    }
}

impl State {
    /// Before a host list of this state closes: behind the pass it met, if that still runs.
    pub(crate) fn settle_before_close(&mut self) {
        let owed = std::mem::take(&mut self.heap_pass_owed);
        if owed == 0 || COMPLETED.load(Acquire) >= owed {
            return;
        }
        // sc-streaming-08 step 1: noted (Doing::HeapPassSettle) and timed with the AMD counters on; None otherwise.
        let _settle = crate::amd_speed::texture_upload::heap_pass_settle(owed);
        let _zone = cmac_tracy::zone!("list: close behind the heap pass");
        if !wait(&COMPLETED, &WHOLE_PASS, owed, LONGEST) {
            crate::amd_speed::texture_upload::heap_pass_settle_gave_up();
            static SAID: Once = Once::new();
            SAID.call_once(|| {
                tracing::warn!("draw: a list closed without the frame's pass over the view heap, which nobody finished (said once)")
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_close_waits_for_the_running_pass() {
        let (completed, running) = (AtomicU64::new(3), Mutex::new(()));
        let ready = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let pass = running.lock().unwrap();
            let closing = scope.spawn(|| {
                ready.wait();
                assert!(wait(&completed, &running, 4, Duration::from_secs(60)));
                assert_eq!(completed.load(Acquire), 4);
            });
            ready.wait();
            assert!(!closing.is_finished());
            completed.store(4, std::sync::atomic::Ordering::Release);
            drop(pass);
        });
    }

    #[test]
    fn a_pass_nobody_finishes_does_not_hold_the_list() {
        let (completed, running) = (AtomicU64::new(3), Mutex::new(()));
        assert!(!wait(&completed, &running, 4, Duration::from_millis(1)));
        assert!(wait(&completed, &running, 3, Duration::ZERO));
        assert!(wait(&completed, &running, 2, Duration::ZERO));
    }
}
