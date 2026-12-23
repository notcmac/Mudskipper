//! Where a list notes the copies it holds, so that [`super::HostList::hold_copy`] of one of
//! them returns without the list's lock: 32 sets of two places, from 8 places of one.
//!
//! Ported 2026-12-22 from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit
//! 82a3657, GPL-3.0-or-later), `crates/larp-gpu/src/host.rs`: `HELD_LATELY`,
//! `HELD_LATELY_LEGACY`, `held_lately_64` and the places of `HostList::hold_copy`
//! (`LARP_HELD_LATELY_64`, on there). `CMAC_HELD_LATELY_64` here, on unless `0`; off, a
//! copy has the one place of before, `(copy >> 6) % 8`, and the other 56 stay empty.
//!
//! A list asks for the same few copies again and again: a table's entries once per list and
//! view, but root views, vertex buffers and the heap pass at their every use. With 8 places
//! of one, two copies that fall on one place put each other out at every ask, and every ask
//! then takes the list's lock.
//!
//! What a place says: "this list holds this copy". It is written only after the list's
//! `copies_held` has the copy, under that lock, and every place is emptied in
//! `HostList::clear` under the same lock right behind the one statement that empties
//! `copies_held` (`Deferred::clear`). Nothing else takes a copy out of a list's hold, so a
//! place never outlives what it says; the copy's address cannot be another copy's meanwhile,
//! since the list's hold keeps the copy alive.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Places of a list's `held_lately`.
pub(super) const PLACES: usize = 64;
/// The places used with the switch off: those of before 2026-12-22.
const LEGACY: usize = 8;

/// `CMAC_HELD_LATELY_64`: read once, said once.
fn wide() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::on(&ON, "CMAC_HELD_LATELY_64", "a list notes the copies it holds in 32 sets of two places")
}

/// The place of `copy`, and with `wide` the second place of its set.
#[inline(always)]
fn places(copy: usize, wide: bool) -> (usize, Option<usize>) {
    if wide {
        let set = ((copy as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58) as usize & !1;
        (set, Some(set + 1))
    } else {
        // (A copy is its own line of memory at least: the bits above 6.)
        ((copy >> 6) % LEGACY, None)
    }
}

/// Whether `copy` is at one of its places: the list holds it.
#[inline]
pub(super) fn held(lately: &[AtomicUsize; PLACES], copy: usize) -> bool {
    held_as(lately, copy, wide())
}

#[inline(always)]
fn held_as(lately: &[AtomicUsize; PLACES], copy: usize, wide: bool) -> bool {
    let (first, second) = places(copy, wide);
    lately[first].load(Relaxed) == copy || second.is_some_and(|second| lately[second].load(Relaxed) == copy)
}

/// Notes `copy`, which the list holds now, at its place. Called with the list's `deferred`
/// locked, behind the hold. With two places the copy noted there before moves to the second.
#[inline]
pub(super) fn note(lately: &[AtomicUsize; PLACES], copy: usize) {
    note_as(lately, copy, wide());
}

#[inline(always)]
fn note_as(lately: &[AtomicUsize; PLACES], copy: usize, wide: bool) {
    let (first, second) = places(copy, wide);
    if let Some(second) = second {
        let before = lately[first].load(Relaxed);
        if before != copy {
            lately[second].store(before, Relaxed);
        }
    }
    lately[first].store(copy, Relaxed);
}

/// The list holds nothing any more ([`super::HostList::clear`], with `deferred` locked): every
/// place in use is empty again.
#[inline]
pub(super) fn empty(lately: &[AtomicUsize; PLACES]) {
    empty_as(lately, wide());
}

#[inline(always)]
fn empty_as(lately: &[AtomicUsize; PLACES], wide: bool) {
    // (Which places are in use does not change in a run: `wide` is read once.)
    for place in &lately[..if wide { PLACES } else { LEGACY }] {
        place.store(0, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty() -> [AtomicUsize; PLACES] {
        std::array::from_fn(|_| AtomicUsize::new(0))
    }

    /// Copies (addresses on 64 bytes, as host copies are at least) that fall in one set.
    fn of_one_set(n: usize) -> Vec<usize> {
        let set = places(0x1_0000, true).0;
        (1..).map(|i| 0x1_0000 + i * 64).filter(|&c| places(c, true).0 == set).take(n).collect()
    }

    #[test]
    fn off_a_copy_has_the_one_place_of_before() {
        for copy in (0..4096usize).map(|i| 0x7ff6_1234_0000 + i * 8) {
            assert_eq!(places(copy, false), ((copy >> 6) % 8, None), "{copy:#x}");
        }
    }

    #[test]
    fn on_the_places_are_a_pair_inside_the_array() {
        let mut sets = [false; PLACES / 2];
        for copy in (0..65536usize).map(|i| 0x1f0_0000_0040 + i * 64) {
            let (first, second) = places(copy, true);
            assert!(first.is_multiple_of(2) && first + 1 < PLACES, "{copy:#x}: {first}");
            assert_eq!(second, Some(first + 1));
            sets[first / 2] = true;
        }
        assert!(sets.iter().all(|&s| s), "every set is used");
    }

    #[test]
    fn nothing_is_held_before_it_is_noted_and_what_is_noted_is_held() {
        for wide in [false, true] {
            let lately = empty();
            let copy = 0x2000_0040;
            assert!(!held_as(&lately, copy, wide));
            note_as(&lately, copy, wide);
            assert!(held_as(&lately, copy, wide));
            // Another copy is not held for that.
            assert!(!held_as(&lately, copy + 64, wide));
        }
    }

    #[test]
    fn on_two_copies_of_one_set_are_both_held_and_a_third_puts_the_older_out() {
        let lately = empty();
        let c = of_one_set(3);
        note_as(&lately, c[0], true);
        note_as(&lately, c[1], true);
        assert!(held_as(&lately, c[0], true) && held_as(&lately, c[1], true));
        note_as(&lately, c[2], true);
        assert!(!held_as(&lately, c[0], true), "the older of the two went");
        assert!(held_as(&lately, c[1], true) && held_as(&lately, c[2], true));
        // Only the set's two places were written.
        let written = lately.iter().filter(|p| p.load(Relaxed) != 0).count();
        assert_eq!(written, 2);
    }

    #[test]
    fn off_two_copies_of_one_place_put_each_other_out_as_before() {
        let lately = empty();
        let (a, b) = (0x4000usize, 0x4000 + 8 * 64);
        assert_eq!(places(a, false), places(b, false));
        note_as(&lately, a, false);
        note_as(&lately, b, false);
        assert!(!held_as(&lately, a, false) && held_as(&lately, b, false));
        // And nothing past the first eight places is ever written.
        for copy in (0..4096usize).map(|i| 0x9000 + i * 64) {
            note_as(&lately, copy, false);
        }
        assert!(lately[8..].iter().all(|p| p.load(Relaxed) == 0));
    }

    #[test]
    fn emptied_places_hold_nothing() {
        for wide in [false, true] {
            let lately = empty();
            let copies = of_one_set(2);
            for &c in &copies {
                note_as(&lately, c, wide);
            }
            empty_as(&lately, wide);
            assert!(copies.iter().all(|&c| !held_as(&lately, c, wide)));
            assert!(lately.iter().all(|p| p.load(Relaxed) == 0), "none is left behind");
        }
    }
}
