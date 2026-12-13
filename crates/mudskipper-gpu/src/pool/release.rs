//! Blocks the pools give back to the system, let go on a thread of their own
//! ("mudskipper-releaser", 2026-12-13), never under a pool's lock nor on the
//! thread that gave them back.
//!
//! A block of textures is a heap of the card's memory; letting one go took
//! about 3 ms in the driver. `Pool::reclaim_at` let every empty block past
//! those kept go at once, under the pool's lock, on whatever thread called it
//! (the sweep, or a list thread taking a piece): in the user's fast drive of
//! 2026-12-13 42 blocks at once made a 135 ms frame, 35 a 113 ms one (the
//! line waited 97 ms for lists being translated, their threads at the pool's
//! lock), 10 one of 54-58 ms; every give-back of 10 blocks or more hitched.
//! Now the pool hands those blocks here (at most [`super::RELEASE_PACE`]
//! every [`super::PACE_MS`], `Pool::reclaim_at`), and this thread drops them
//! one at a time. What may be let go is decided as before (the pieces came
//! free once the card was done with them, `Rest::ready`): letting go later
//! is only later.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};

/// Something to let go: a block's memory (`ID3D12Heap`, a staging buffer).
type Thing = Box<dyn Send>;

/// What waits to be let go, and the releaser's wake-up.
static QUEUE: (Mutex<VecDeque<Thing>>, Condvar) = (Mutex::new(VecDeque::new()), Condvar::new());

/// Since the start: blocks handed over, blocks let go on the releaser,
/// the longest letting go (µs), all of them (µs), blocks let go where they
/// were handed over (no releaser thread).
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The releaser runs; false until [`later`] first starts it, and if it could
/// not be started.
static RUNNING: AtomicBool = AtomicBool::new(false);

fn queue() -> std::sync::MutexGuard<'static, VecDeque<Thing>> {
    QUEUE.0.lock().unwrap_or_else(|e| e.into_inner())
}

/// Lets `things` go on the releaser thread, in order, after anything handed
/// over before. Never waits for the letting go; if the thread cannot be
/// made, lets them go here (as before).
pub(crate) fn later<T: Send + 'static>(things: Vec<T>) {
    if things.is_empty() {
        return;
    }
    let n = things.len() as u64;
    COUNTS[0].fetch_add(n, Ordering::Relaxed);
    if !started() {
        COUNTS[4].fetch_add(n, Ordering::Relaxed);
        drop(things);
        return;
    }
    {
        let mut queue = queue();
        queue.extend(things.into_iter().map(|t| Box::new(t) as Thing));
    }
    QUEUE.1.notify_one();
}

/// Starts the releaser once; whether it runs.
fn started() -> bool {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| match std::thread::Builder::new().name("mudskipper-releaser".into()).spawn(releaser) {
        Ok(_) => RUNNING.store(true, Ordering::Release),
        Err(e) => tracing::warn!(error = %e, "no thread to let empty pool blocks go: they go where they are given back"),
    });
    RUNNING.load(Ordering::Acquire)
}

/// The releaser's loop: one thing at a time, timed; a line at most every
/// [`LINE_MS`] once some were let go.
fn releaser() {
    let mut said = std::time::Instant::now();
    let mut since_said = 0u64;
    loop {
        let thing = {
            let mut queue = queue();
            loop {
                if let Some(thing) = queue.pop_front() {
                    break thing;
                }
                queue = QUEUE.1.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        let t = std::time::Instant::now();
        drop(thing);
        let us = t.elapsed().as_micros() as u64;
        note(us);
        since_said += 1;
        if said.elapsed().as_millis() as u64 >= LINE_MS && queue().is_empty() {
            tracing::info!("{}", line(counts(), since_said));
            said = std::time::Instant::now();
            since_said = 0;
        }
    }
}

/// One thing let go on the releaser in `us` microseconds.
fn note(us: u64) {
    COUNTS[1].fetch_add(1, Ordering::Relaxed);
    COUNTS[2].fetch_max(us, Ordering::Relaxed);
    COUNTS[3].fetch_add(us, Ordering::Relaxed);
}

/// The releaser's line comes at most this often.
const LINE_MS: u64 = 5_000;

/// [`COUNTS`] now: handed over, let go on the releaser, the longest (µs),
/// all of them (µs), let go where handed over.
pub(crate) fn counts() -> [u64; 5] {
    COUNTS.each_ref().map(|c| c.load(Ordering::Relaxed))
}

/// The releaser's line: `counts` ([`counts`]), `recent` let go since the
/// last line. Pure.
fn line(counts: [u64; 5], recent: u64) -> String {
    let [queued, released, longest, all, here] = counts;
    format!(
        "empty pool blocks given back to the system on the releaser thread (2026-12-13; at most {} every {} ms, never under \
         the pool's lock): {recent} since the last line; since the start {queued} handed over, {released} let go there \
         ({:.1} ms in all, the longest {:.1} ms), {} waiting, {here} let go where given back (no releaser)",
        super::RELEASE_PACE,
        super::PACE_MS,
        all as f64 / 1e3,
        longest as f64 / 1e3,
        queued.saturating_sub(released).saturating_sub(here),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Says on which thread it was dropped.
    struct Probe(std::sync::mpsc::Sender<(std::thread::ThreadId, Option<String>)>);

    impl Drop for Probe {
        fn drop(&mut self) {
            let me = std::thread::current();
            let _ = self.0.send((me.id(), me.name().map(str::to_owned)));
        }
    }

    #[test]
    fn things_are_let_go_on_the_releaser_not_here_and_counted() {
        let (to, from) = std::sync::mpsc::channel();
        let before = counts();
        later(vec![Probe(to.clone()), Probe(to)]);
        let here = std::thread::current().id();
        for _ in 0..2 {
            let (id, name) = from.recv_timeout(std::time::Duration::from_secs(10)).expect("let go within 10 s");
            assert_ne!(id, here, "not on the thread that handed it over");
            assert_eq!(name.as_deref(), Some("mudskipper-releaser"));
        }
        let after = counts();
        assert!(after[0] >= before[0] + 2, "handed over: {before:?} -> {after:?}");
        // (The count follows the drop: wait for it, other tests may hand some too.)
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while counts()[1] < before[1] + 2 && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(counts()[1] >= before[1] + 2);
    }

    #[test]
    fn nothing_handed_over_is_nothing() {
        later(Vec::<u32>::new());
    }

    #[test]
    fn the_line_says_what_waits() {
        let text = line([10, 6, 3_200, 18_000, 1], 4);
        assert!(text.contains("4 since the last line"), "{text}");
        assert!(text.contains("10 handed over, 6 let go there (18.0 ms in all, the longest 3.2 ms), 3 waiting, 1 let go"), "{text}");
    }
}
