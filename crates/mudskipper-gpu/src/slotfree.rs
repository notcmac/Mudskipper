//! The title's freed view slots go back to its pool only when no list in
//! flight can name them (`MUD_SLOT_HOLD=1`, read once; off by default).
//! Ported from larp (`larp-gpu` `slotfree.rs`, the detour in `apps/larp`
//! `hooks.rs`, GPL-3.0-or-later), engine exchange §3.8.
//!
//! The title gives a view slot back with `desc_view_pool_free`, a lock-free
//! push onto a list that is last in, first out, with no frame count and no
//! fence: the slot freed last is the next one handed out. Two of its paths
//! free a slot while frames in flight still pick it by the index in their
//! data (a material's parameter change, the mip record's release). On the
//! console that shows nothing: at most one frame is in flight. Here a list
//! sent before the free can run after the slot holds another view, and draw
//! with the wrong texture for a frame.
//!
//! So the push waits: [`defer`] (from the detour, on the title's thread)
//! queues the slot, and it is pushed ([`send`], at each later free and each
//! submission) once [`FRAMES`] frames have begun since and every submission
//! started by then has finished (larp's rule: the count rises by three
//! before every list that can name the slot is submitted). Until the push
//! the pool does not have the slot, so no view can be written in it, and its
//! record and host slot keep showing what they showed. (Larp also clears
//! the record's first word and holds its own texture registry's slot; this
//! engine has neither to tell: its host slot is made from the record, which
//! nothing writes until the push.)
//!
//! The pool has no count of its own and `desc_view_pool_alloc` returns 0
//! from an empty list, untested by its callers. More than [`LIMIT`] slots
//! waiting is taken as a fault of this module's: the oldest are pushed
//! early, said once.
//!
//! What the push calls is the title's function as it was, a
//! compare-and-exchange loop on the pool's globals, on any thread.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// Frames the submit thread must have begun since a free before its stamp
/// is taken.
const FRAMES: u64 = 3;

/// Slots waiting at most. The pool holds 327,680; a driven run frees up to
/// some 2,800 a frame (larp).
const LIMIT: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Waiting {
    slot: u64,
    /// The frame of the free.
    frame: u64,
    /// The last submission started when [`FRAMES`] frames had begun since
    /// the free; 0 until then.
    stamp: u64,
}

static QUEUE: Mutex<VecDeque<Waiting>> = Mutex::new(VecDeque::new());

/// `desc_view_pool_free` as it was, as an address; 0 until the detour is
/// placed.
static PUSH: AtomicUsize = AtomicUsize::new(0);
static HELD: AtomicU64 = AtomicU64::new(0);
static EARLY_SAID: AtomicBool = AtomicBool::new(false);

/// Whether the free is to be detoured (`MUD_SLOT_HOLD=1`, as the module's
/// doc says). Mudskipper(1) had it on unless `0`; off unless set since the
/// 2026-12-06 evening merge (plan rule 1: a detour in the title's code on
/// every run waits for its A/B on an AMD and an NVIDIA card).
pub fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    *ON.get_or_init(|| std::env::var_os("MUD_SLOT_HOLD").is_none_or(|v| v != "0"))
}

/// The detour is placed: `push` is `desc_view_pool_free` as it was.
pub fn placed(push: usize) {
    PUSH.store(push, Relaxed);
}

/// The title freed the view slot at `slot` (its record's address): it goes
/// back to the title's pool when no list in flight can name it. The slots
/// that can go back now do.
pub fn defer(slot: u64) {
    let frame = crate::frame::current();
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back(Waiting { slot, frame, stamp: 0 });
    if HELD.fetch_add(1, Relaxed) == 0 {
        tracing::info!("freed view slots: the first held back until no list in flight can name it (MUD_SLOT_HOLD)");
    }
    send();
}

/// Stamps the waiting slots whose frames are over at `frame` with the last
/// submission `started`, and takes those whose stamp `finished` has reached
/// (or the oldest past [`LIMIT`]): the slots to push, and how many of them
/// went early.
fn ready(q: &mut VecDeque<Waiting>, frame: u64, (started, finished): (u64, u64)) -> (Vec<u64>, u64) {
    // Oldest first, so the frames and the stamps rise along the queue.
    for w in q.iter_mut() {
        if w.stamp != 0 {
            continue;
        }
        if frame < w.frame + FRAMES {
            break;
        }
        w.stamp = started.max(1);
    }
    let (mut slots, mut early) = (Vec::new(), 0);
    while let Some(w) = q.front() {
        let waits = w.stamp == 0 || finished < w.stamp;
        let over = q.len() > LIMIT;
        if waits && !over {
            break;
        }
        early += u64::from(waits);
        slots.push(w.slot);
        q.pop_front();
    }
    (slots, early)
}

/// Pushes the slots whose wait is over; from [`defer`] and each submission.
pub(crate) fn send() {
    let push = PUSH.load(Relaxed);
    if push == 0 {
        return;
    }
    let (slots, early) = {
        let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if q.is_empty() {
            return;
        }
        ready(&mut q, crate::frame::current(), crate::host::submissions())
    };
    if early > 0 && !EARLY_SAID.swap(true, Relaxed) {
        tracing::warn!(
            "freed view slots: more than {LIMIT} wait to go back to the title's pool; the oldest go back before their \
             lists have finished (MUD_SLOT_HOLD; said once)"
        );
    }
    // SAFETY: `desc_view_pool_free(slot)` as it was, for a slot the title
    // freed and nothing has taken since; a compare-and-exchange loop on the
    // pool's list, on any thread.
    let push: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(push) };
    for slot in slots {
        push(slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(frees: &[(u64, u64)]) -> VecDeque<Waiting> {
        frees.iter().map(|&(slot, frame)| Waiting { slot, frame, stamp: 0 }).collect()
    }

    #[test]
    fn a_slot_goes_back_three_frames_on_once_the_submissions_then_have_finished() {
        let mut q = queue(&[(0xa0, 10), (0xc0, 11)]);
        assert_eq!(ready(&mut q, 12, (50, 50)), (vec![], 0), "too soon");
        assert_eq!(ready(&mut q, 13, (55, 52)), (vec![], 0), "frame 10's stamped 55, not finished");
        assert_eq!(q[0].stamp, 55);
        assert_eq!(q[1].stamp, 0);
        assert_eq!(ready(&mut q, 14, (58, 55)), (vec![0xa0], 0));
        assert_eq!(q[0].stamp, 58, "stamped when its own frames were over");
        assert_eq!(ready(&mut q, 14, (60, 58)), (vec![0xc0], 0));
        assert!(q.is_empty());
    }

    #[test]
    fn past_the_limit_the_oldest_go_back_early() {
        let mut q: VecDeque<Waiting> = (0..=LIMIT as u64).map(|i| Waiting { slot: i, frame: 1, stamp: 0 }).collect();
        let (slots, early) = ready(&mut q, 1, (1, 0));
        assert_eq!((slots, early), (vec![0], 1));
        assert_eq!(q.len(), LIMIT);
    }
}
