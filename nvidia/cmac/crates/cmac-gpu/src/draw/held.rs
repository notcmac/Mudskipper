//! A host copy the bind path was given for an address, without a count taken where the copy
//! is the fed heap's.
//!
//! Ported 2026-12-22 from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit
//! 82a3657, GPL-3.0-or-later), `crates/larp-gpu/src/draw.rs`: `Held`, `MemoCopy` and
//! `Memo::find_held` (`LARP_DRAW_BORROW_FED`, on there). `CMAC_DRAW_BORROW_FED` here, on
//! unless `0`; off, [`Memo::find_held`] is [`Memo::find`] and nothing else.
//!
//! [`Memo::find`] answers bytes of the fed heap with the heap's one copy, and hands out a
//! clone of its `Arc`: one count up and, when the caller is done, one count down, both on the
//! one line of memory every recording thread's every constant view of the frame heaps writes
//! too. The copy is `crate::heapfeed`'s `FED`, made once and never let go ("the feed holds it
//! for the run"), and `crate::heapfeed::copy_holding` returns it as a `&'static`: a caller that
//! only reads the copy can use that reference, with no count.
//!
//! Nothing has to end such an answer: it is the same object `find` would clone, borrowed from
//! a static that is never replaced. (Were the fed heap ever made a second time,
//! `copy_holding` could not return `&'static` any more, and this file would not compile.)
//!
//! Different from More Better, which borrows only where its `shadow::found` picked the fed
//! copy itself: here `find` answers every address of the fed heap with that copy already
//! (`crate::descriptor::host::fed_bytes`), so the borrow stands for exactly the answers `find`
//! gives ahead of its slots.

use std::sync::{Arc, OnceLock};

use super::{Asker, Memo};
use crate::shadow::Shadow;

/// An answer of [`Memo::find_held`]: the fed heap's copy lent, or a copy counted as
/// [`Memo::find`] hands it out. Reads as the `Arc` either way.
pub(super) enum HeldOf<T: 'static> {
    Fed(&'static Arc<T>),
    Shared(Arc<T>),
}

pub(super) type Held = HeldOf<Shadow>;

impl<T> std::ops::Deref for HeldOf<T> {
    type Target = Arc<T>;

    #[inline(always)]
    fn deref(&self) -> &Arc<T> {
        match self {
            Self::Fed(copy) => copy,
            Self::Shared(copy) => copy,
        }
    }
}

/// `CMAC_DRAW_BORROW_FED`: read once, said once.
fn borrow_fed() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::on(&ON, "CMAC_DRAW_BORROW_FED", "draws borrow the fed heap's copy without counting it")
}

/// With `borrow`, what `fed` lends; else, and where it lends nothing, what `find` gives.
#[cfg_attr(all(feature = "diagnostics", not(test)), allow(dead_code))]
#[inline(always)]
fn held_of<T>(
    borrow: bool,
    fed: impl FnOnce() -> Option<&'static Arc<T>>,
    find: impl FnOnce() -> Option<Arc<T>>,
) -> Option<HeldOf<T>> {
    if borrow && let Some(fed) = fed() {
        return Some(HeldOf::Fed(fed));
    }
    find().map(HeldOf::Shared)
}

impl Memo {
    /// [`Memo::find`] for a caller that only reads the copy while it binds: bytes of the fed
    /// heap are answered with the heap's copy lent, no count taken.
    #[track_caller]
    #[inline]
    pub(super) fn find_held(&mut self, address: u64, len: u64, asker: Asker) -> Option<Held> {
        // Diagnostics builds: `find` counts every answer and compares it with a fresh one, so
        // it is asked first, and the borrow stands in only for the very copy it gave.
        #[cfg(feature = "diagnostics")]
        {
            let found = self.find(address, len, asker)?;
            if borrow_fed()
                && let Some(fed) = crate::heapfeed::copy_holding(address, len)
                && Arc::ptr_eq(fed, &found)
            {
                return Some(HeldOf::Fed(fed));
            }
            Some(HeldOf::Shared(found))
        }
        #[cfg(not(feature = "diagnostics"))]
        held_of(
            borrow_fed(),
            || {
                // (2026-12-26: and a large buffer of streamed geometry, which stands as long,
                // `crate::pieces::lent`.)
                crate::heapfeed::copy_holding(address, len).or_else(|| crate::pieces::lent(address, len))
            },
            || self.find(address, len, asker),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fed() -> &'static Arc<u32> {
        Box::leak(Box::new(Arc::new(7)))
    }

    #[test]
    fn on_the_fed_copy_is_lent_with_no_count_and_find_is_not_asked() {
        let fed = fed();
        let held = held_of(true, || Some(fed), || panic!("the fed heap's bytes need no find")).unwrap();
        assert!(matches!(held, HeldOf::Fed(_)));
        assert!(Arc::ptr_eq(&held, fed), "the same copy find would clone");
        assert_eq!(Arc::strong_count(fed), 1, "no count was taken");
        drop(held);
        assert_eq!(Arc::strong_count(fed), 1);
    }

    #[test]
    fn off_find_answers_and_its_count_is_held_as_before() {
        let fed = fed();
        // (`find` itself answers the fed heap's bytes with a clone of the copy.)
        let held = held_of(false, || panic!("nothing is borrowed with the switch off"), || Some(fed.clone())).unwrap();
        assert!(matches!(held, HeldOf::Shared(_)));
        assert!(Arc::ptr_eq(&held, fed));
        assert_eq!(Arc::strong_count(fed), 2, "counted while the caller has it");
        drop(held);
        assert_eq!(Arc::strong_count(fed), 1);
    }

    #[test]
    fn outside_the_fed_heap_find_answers_whatever_the_switch() {
        for borrow in [false, true] {
            let other = Arc::new(3u32);
            let held = held_of(borrow, || None, || Some(other.clone())).unwrap();
            assert!(matches!(held, HeldOf::Shared(_)));
            assert!(Arc::ptr_eq(&held, &other));
            assert!(held_of::<u32>(borrow, || None, || None).is_none(), "no copy: none, as find says");
        }
    }

    #[test]
    fn an_answer_reads_as_the_copy_either_way() {
        let fed = fed();
        let lent: HeldOf<u32> = HeldOf::Fed(fed);
        let shared: HeldOf<u32> = HeldOf::Shared(fed.clone());
        // (Through the `Arc`, as the bind path's callers do: `shadow.fed()`, `&shadow`.)
        let read = |copy: &Arc<u32>| **copy;
        assert_eq!((read(&lent), read(&shared)), (7, 7));
        assert_eq!((**lent, **shared), (7, 7));
    }
}
