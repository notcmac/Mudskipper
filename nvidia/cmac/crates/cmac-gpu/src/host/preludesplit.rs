//! `CMAC_ASYNC_PRELUDE_SPLIT`, off unless `1`: the layer's sends ahead of a graphics submission
//! are signalled apart from the title's lists while the title uses its compute queues.
//!
//! Ported 2026-12-22 from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit
//! 82a3657, GPL-3.0-or-later), `crates/larp-gpu/src/queues.rs` (`split_async_prelude`) and
//! `host.rs` (`cut_after_prelude`, `submission_marks`; `LARP_ASYNC_PRELUDE_SPLIT`, on there).
//!
//! With `CMAC_FOLD_SENDS` those sends (uploads into textures, readback objects' bytes) are the
//! first lists of the title's own call, and the value that tells they have run is the one behind
//! the first group of the title's lists. Every compute submission goes behind that value, so it
//! waited for draws it needs nothing of. While a compute submission was made in the last
//! [`RECENT`] frames, the sends end a group of their own: the same lists in the same order
//! behind the same waits, with one more signal between the sends and the title's first list.
//!
//! What is remembered is the frame of the last compute submission. If it is wrong (it is read
//! without a lock) the submission is only sent the other way, which is right as well.
//!
//! The price: one more `ExecuteCommandLists` for such a submission, which is what folding saves
//! (some 37 us of the card each, `crate::foldsends`), so it gives back a part of what
//! `CMAC_FOLD_SENDS`, on already, saves: one or the other, and off by default. Which of the two
//! weighs more here is not measured; without compute work nothing changes.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Frames after a compute submission in which the sends are signalled apart.
const RECENT: u64 = 4;

/// The frame of the last compute submission; `u64::MAX`: none yet.
static LAST_COMPUTE: AtomicU64 = AtomicU64::new(u64::MAX);

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::asked(&ON, "CMAC_ASYNC_PRELUDE_SPLIT", "the sends ahead of a submission are signalled apart while compute runs")
}

/// A submission is prepared for host queue `queue`.
#[inline]
pub(crate) fn submitted(queue: usize) {
    if queue == crate::queues::COMPUTE {
        LAST_COMPUTE.store(crate::frame::current(), Relaxed);
    }
}

fn recent(frame: u64, last: u64) -> bool {
    frame.checked_sub(last).is_some_and(|age| age <= RECENT)
}

/// The first `held` of a submission's `lists` lists are the layer's sends, which end behind a
/// signal that is owed (`owed`): with compute work about, they end a group (`ends`,
/// `Host::send_groups`). Whether they do: the first mark is then theirs ([`title_marks`]).
pub(super) fn cut(ends: &mut Vec<usize>, held: usize, lists: usize, owed: bool) -> bool {
    let cut = owed && held > 0 && lists > held && on() && recent(crate::frame::current(), LAST_COMPUTE.load(Relaxed));
    if cut {
        ends.insert(0, held);
    }
    cut
}

/// The marks behind the groups of the title's own lists, of all the marks of a submission: a
/// title's write counts from its own group's.
pub(super) fn title_marks(mut marks: Vec<u64>, cut: bool) -> Vec<u64> {
    if cut && !marks.is_empty() {
        marks.remove(0);
    }
    marks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_counts_as_running_for_four_frames() {
        assert!(!recent(10, u64::MAX), "none yet");
        assert!(recent(10, 10) && recent(14, 10));
        assert!(!recent(15, 10));
        assert!(!recent(9, 10), "a frame count read late");
    }

    #[test]
    fn the_titles_groups_keep_their_marks() {
        assert_eq!(title_marks(vec![41, 42], true), [42]);
        assert_eq!(title_marks(vec![41, 42], false), [41, 42]);
        assert_eq!(title_marks(vec![], true), [0u64; 0]);
    }

    #[test]
    fn no_cut_where_nothing_waits_for_the_sends() {
        let mut ends = vec![5];
        assert!(!cut(&mut ends, 0, 4, true));
        assert!(!cut(&mut ends, 2, 2, true));
        assert!(!cut(&mut ends, 2, 4, false));
        assert_eq!(ends, [5]);
    }
}