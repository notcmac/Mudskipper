//! Three savings at the staged views.
//!
//! Ported 2026-12-22 from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit
//! 82a3657, GPL-3.0-or-later), `crates/larp-gpu/src/descriptor/stage.rs`: `KeptView`,
//! `Mine::kept` and `Mine::keep` (`LARP_W4_PLACED_SRV_CACHE`, on there), `entry_turn` and
//! `busy_entry` (`LARP_ENTRY_BUSY_DIRECT`, on there) and the coarser `touch`
//! (`LARP_STAGE_FAST`, on there). Each is on here unless its switch is `0`; off, the path is
//! the one before.
//!
//! **`CMAC_PLACED_SRV_CACHE`.** The title makes the same buffer view of its per-frame memory
//! again and again within a frame, on the same thread: each made a host view in a new slot. A
//! thread keeps where each view it made in its set lies ([`KeptViews`]) and gives the same slot
//! to the next record of an equal view. What makes such an answer wrong, and where it is thrown
//! away:
//!
//! | What happens | Why the answer is not given |
//! |---|---|
//! | the thread begins another set (a new frame, or the set is full) | the set's serial is compared; a serial is never given twice |
//! | a host copy the view reads changes (`changed`), also while the view is made | that takes the slot from its set (`Heap::owner` = 0), and the owner is compared with the serial: the same look that every bind of a record carrying the slot makes |
//! | another view falls on the same place of the store | the view itself is compared, word by word, with the one in the set |
//!
//! So the second record carries exactly what a copy of the first would carry, and every later
//! change reaches both the same way.
//!
//! **`CMAC_ENTRY_BUSY_DIRECT`.** A bind that finds a table entry's view being made by another
//! thread waited for that thread's lock. It now looks some 96 times whether the view is there,
//! and then makes a view in a slot of its own list, as a bind does that finds no staging slot
//! free. Nothing is remembered.
//!
//! **`CMAC_STAGE_FAST`.** The frame a kept view was last used in is written at the first use and
//! then every 4th frame, not every frame: every recording thread writes these words. A view in
//! use must never look idle, so the sweep lets a view go 3 frames later than before
//! ([`idle_frames`]): a use at frame `n` wrote a frame of `n - 3` at least. (More Better writes
//! every 8th frame and keeps the sweep's 4: a view in use can be let go there and is then made
//! again.)

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Acquire, Ordering::Relaxed};

use super::{Carried, Entry, Framed, Got, Heap, IDLE_FRAMES, Kept, KeyHasher, Mine, View, kept_answering};

fn placed_srv_cache() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::on(&ON, "CMAC_PLACED_SRV_CACHE", "a view of per-frame memory made again within a frame is given the slot it has")
}

fn entry_busy_direct() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::on(&ON, "CMAC_ENTRY_BUSY_DIRECT", "a bind does not wait for another thread's making of a view")
}

fn stage_fast() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::on(&ON, "CMAC_STAGE_FAST", "a kept view's last use is written every 4th frame")
}

/// Frames between two writes of a view's last use.
const STEP: u64 = 4;

/// Whether a use at frame `now` is written over `was`.
#[inline]
pub(super) fn writes_use(was: u64, now: u64) -> bool {
    was != now && (!stage_fast() || step_over(was, now))
}

fn step_over(was: u64, now: u64) -> bool {
    was == 0 || now.wrapping_sub(was) >= STEP
}

/// Frames after its last written use at which a kept view is let go.
#[inline]
pub(super) fn idle_frames() -> u64 {
    if stage_fast() { IDLE_FRAMES + STEP - 1 } else { IDLE_FRAMES }
}

/// Places for views of a thread's set.
const PLACES: usize = 1 << 11;

#[derive(Clone, Copy, Default)]
struct Place {
    /// The hash of the view; the set it lies in (0: nothing kept), its slot and its place there.
    key: u64,
    serial: u64,
    slot: u32,
    position: u32,
}

/// Where the views a thread made in its set lie. Never emptied: a place of another set's serial
/// answers nothing.
#[derive(Default)]
pub(super) struct KeptViews(Option<Box<[Place]>>);

fn key_of(view: &View) -> Option<u64> {
    let View::Placed(unordered, resource, desc) = view else { return None };
    let mut h = KeyHasher::default();
    use std::hash::Hasher;
    h.write_u64(u64::from(*unordered));
    for pair in resource.chunks_exact(2).chain(desc.chunks_exact(2)) {
        h.write_u64(u64::from(pair[0]) | u64::from(pair[1]) << 32);
    }
    Some(h.finish())
}

fn place_of(key: u64) -> usize {
    (key >> 40) as usize % PLACES
}

impl Mine {
    /// The slot this thread's set has for a view equal to `view`, still the set's.
    pub(super) fn kept_view(&self, heap: &Heap, view: &View) -> Option<Carried> {
        if !placed_srv_cache() {
            return None;
        }
        let key = key_of(view)?;
        let serial = self.set.serial;
        let at = self.kept.0.as_deref()?[place_of(key)];
        if at.key != key || at.serial != serial || heap.owner.get(at.slot as usize)?.load(Acquire) != serial {
            return None;
        }
        let inner = self.set.inner.lock().unwrap_or_else(|e| e.into_inner());
        let framed = inner.framed.get(at.position as usize)?;
        (framed.slot == at.slot && framed.view == *view).then(|| Carried {
            index: framed.index,
            slot: at.slot,
            serial,
            position: at.position,
        })
    }

    /// `framed`, at `position` in this thread's set, was made for `view`.
    pub(super) fn keep_view(&mut self, view: &View, framed: &Framed, position: u32) {
        if !placed_srv_cache() {
            return;
        }
        let Some(key) = key_of(view) else { return };
        let serial = self.set.serial;
        let places = self.kept.0.get_or_insert_with(|| vec![Place::default(); PLACES].into_boxed_slice());
        places[place_of(key)] = Place { key, serial, slot: framed.slot, position };
    }
}

/// Looks before a bind gives up on an entry another thread is making.
const SPINS: usize = 96;

/// A bind's turn at an entry's view.
pub(super) enum Turn<'a> {
    /// The entry's lock: the view is there, or the caller makes it.
    Held(std::sync::MutexGuard<'a, Option<std::sync::Arc<Kept>>>),
    /// Made by another thread meanwhile.
    Answered(*const Kept),
    /// Still being made.
    Busy,
}

/// For a live list's look, as [`kept_answering`].
pub(super) fn turn(e: &Entry, generation: u32, words: Option<u64>) -> Turn<'_> {
    if !entry_busy_direct() {
        return Turn::Held(e.kept.lock().unwrap_or_else(|e| e.into_inner()));
    }
    for spin in 0..SPINS {
        match e.kept.try_lock() {
            Ok(held) => return Turn::Held(held),
            Err(std::sync::TryLockError::Poisoned(held)) => return Turn::Held(held.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {}
        }
        if let Some(kept) = kept_answering(e, e.key.load(Acquire), generation, words) {
            return Turn::Answered(kept);
        }
        if spin == SPINS / 2 {
            std::thread::yield_now();
        } else {
            std::hint::spin_loop();
        }
    }
    Turn::Busy
}

/// What a bind that gave up on an entry gets: a view of its own list's, of `view` (the entry's
/// record's, none if its resource is gone).
pub(super) fn busy(view: Option<View>) -> Got {
    static TIMES: AtomicU64 = AtomicU64::new(0);
    let n = TIMES.fetch_add(1, Relaxed) + 1;
    if n >= 1024 && n.is_power_of_two() {
        tracing::debug!(times = n, "staged views: binds that did not wait for another thread's making (said at powers of two)");
    }
    match view {
        Some(view) if super::is_other(&view) => Got::Other(view),
        Some(view) => {
            super::count(super::N::Direct);
            Got::Direct(view)
        }
        None => Got::Gone,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_in_use_never_looks_idle() {
        // Used every frame: the written frame is at most STEP - 1 behind.
        let mut written = 0;
        for now in 10..200u64 {
            if step_over(written, now) {
                written = now;
            }
            assert!(now - written < STEP);
            assert!(written + IDLE_FRAMES + STEP > now + IDLE_FRAMES);
        }
    }

    #[test]
    fn a_views_words_give_its_key() {
        let view = |at: u32| View::Placed(false, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, at], [0; 16]);
        assert_eq!(key_of(&view(1)), key_of(&view(1)));
        assert_ne!(key_of(&view(1)), key_of(&view(2)));
    }
}
