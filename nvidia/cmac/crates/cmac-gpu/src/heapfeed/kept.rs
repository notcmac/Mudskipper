//! The parts of its graphics heap that the title's processor alone writes, for
//! `CMAC_HEAP_SAME` (`crate::same`). Ours, 2026-12-25.
//!
//! The title gives its culling programs one view of the whole heap to write. By
//! that view alone nothing of the heap could ever be left out. But the title
//! itself says where its processor writes, by what it writes back out of the
//! processor's caches at every frame:
//! - its transient pool: the pages its processor fills with a frame's commands and
//!   constants, written back as each is handed over;
//! - its permanent pool, whole. What a program wrote there never lasted here;
//! - frame heaps 1 to 3 from the bottom up to the bottom cursor. What is
//!   allocated from the top down, the records of the draws that culling counts
//!   into among it, is not part of that.
//!
//! So what [`crate::same::keeps_off_the_processors`] programs may write is all of
//! the heap but the two pools and, of each buffer of those heaps, what lies below
//! the lowest top cursor there ever was. A cursor that goes lower takes memory from
//! that part for good. The flip tells of it: behind the last announcement of the
//! frame that allocated it, ahead of the first one of the next frame that has the
//! buffer again.

use std::sync::Mutex;

struct Part {
    from: usize,
    /// The processor alone writes `[from, to)`.
    to: usize,
    end: usize,
}

struct Kept {
    parts: Vec<Part>,
    /// The rest was given to the card ([`Kept::others`]).
    given: bool,
    /// The parts are not what they were: none is the processor's alone.
    lost: bool,
    /// The part that was not where it had been, for the log.
    moved: Option<(usize, usize, usize)>,
}

static KEPT: Mutex<Kept> = Mutex::new(Kept::new());

impl Kept {
    const fn new() -> Kept {
        Kept { parts: Vec::new(), given: false, lost: false, moved: None }
    }

    /// Of the part `[from, end)` the processor alone writes `[from, to)`. What the
    /// card may write from now on and could not before, once the rest is given.
    fn told(&mut self, from: usize, to: usize, end: usize) -> Option<(usize, usize)> {
        if self.lost || from >= end {
            return None;
        }
        let to = to.clamp(from, end);
        match self.parts.iter_mut().find(|part| part.from < end && from < part.end) {
            Some(part) if part.from == from && part.end == end => {
                let was = part.to;
                part.to = was.min(to);
                (self.given && to < was).then_some((to, was))
            }
            Some(part) => {
                self.moved = Some((part.from, part.to, part.end));
                self.lost = true;
                self.parts.clear();
                self.given.then_some((0, usize::MAX))
            }
            // (One that is first heard of later was given with the rest.)
            None if self.given => None,
            None => {
                self.parts.push(Part { from, to, end });
                None
            }
        }
    }

    /// All of `[0, len)` but the processor's parts: the card's to write from now
    /// on. Nothing when that was said before.
    fn others(&mut self, len: usize) -> Vec<(usize, usize)> {
        if std::mem::replace(&mut self.given, true) {
            return Vec::new();
        }
        self.parts.sort_unstable_by_key(|part| part.from);
        let mut others = Vec::new();
        let mut at = 0;
        for part in &self.parts {
            others.push((at, part.from));
            at = part.to;
        }
        others.push((at, len));
        others.retain(|&(from, to)| from < to);
        others
    }
}

/// Heap offsets `[from, to)` are written by the processor alone, and of `[to, end)`
/// that is not said. At each flip.
pub(super) fn told(from: usize, to: usize, end: usize) {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let part = (from, to, end);
    let mut new = 0;
    if let Some((from, to)) = kept.told(from, to, end) {
        new = super::direct::card_writes(from, to);
        if new >= super::lost::LEAST && kept.moved.is_none() {
            super::lost::lowered(from, new);
        }
    }
    if let Some(was) = kept.moved.take() {
        super::lost::moved(was, part, new);
    }
}

/// A program that keeps off the processor's parts may write the rest of the heap,
/// `len` bytes in all. How many bytes of it that was not known of.
pub(super) fn card_writes(len: usize) -> usize {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    kept.others(len).into_iter().map(|(from, to)| super::direct::card_writes(from, to)).sum()
}

/// The parts: from, to and end.
pub(super) fn parts() -> Vec<(usize, usize, usize)> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).parts.iter().map(|part| (part.from, part.to, part.end)).collect()
}

#[cfg(test)]
mod tests {
    use super::Kept;

    #[test]
    fn a_program_that_keeps_off_the_processors_parts_may_write_the_rest() {
        let mut kept = Kept::new();
        assert_eq!(kept.told(700, 800, 800), None);
        assert_eq!(kept.told(100, 180, 200), None);
        assert_eq!(kept.told(200, 300, 300), None);
        assert_eq!(kept.told(100, 170, 200), None, "nothing was given yet");
        assert_eq!(kept.others(1000), [(0, 100), (170, 200), (300, 700), (800, 1000)]);
        assert!(kept.others(1000).is_empty());
        // The top cursor goes lower, and up again.
        assert_eq!(kept.told(100, 150, 200), Some((150, 170)));
        assert_eq!(kept.told(100, 190, 200), None);
        assert_eq!(kept.told(100, 150, 200), None);
        assert_eq!(kept.told(100, 20, 200), Some((100, 150)));
        // Heard of too late: it stays the card's.
        assert_eq!(kept.told(400, 500, 500), None);
        assert_eq!(kept.parts.len(), 3);
        // A part that moved: nothing is the processor's alone any more.
        assert_eq!(kept.moved, None);
        assert_eq!(kept.told(250, 350, 350), Some((0, usize::MAX)));
        assert_eq!(kept.moved.take(), Some((200, 300, 300)), "the part it lies over, for the log");
        assert_eq!(kept.told(700, 800, 800), None);
        assert!(kept.parts.is_empty() && kept.lost && kept.moved.is_none());
    }

    /// The state long play ends in, and `CMAC_HEAP_SAME_LOSE`: the processor's part, which
    /// was left out, goes over for good once a program is given all of the heap.
    #[test]
    fn once_all_of_the_heap_was_given_nothing_is_left_out() {
        use crate::same::{BLOCK, Counts, Looked, Same};
        static COUNTS: Counts = Counts::new();
        let len = 64 * BLOCK;
        let (title, mut card) = (vec![7u8; len], vec![0u8; len]);
        let (at, map) = (title.as_ptr() as usize, card.as_mut_ptr() as usize);
        // SAFETY: the test's own memory, read on the thread that wrote it.
        let same = Same::new(len, 0, |from, into, len| unsafe { std::ptr::copy_nonoverlapping(from as *const u8, into, len) }, &COUNTS);
        let changed = || same.changed(0, len, Looked::at(&same, at, (0, len)).hashes());
        same.write(at, map, &[(0, len)]);
        assert!(changed().is_empty(), "nobody was given anything");
        let mut kept = Kept::new();
        kept.told(8 * BLOCK, 40 * BLOCK, 48 * BLOCK);
        let new: usize = kept.others(len).into_iter().map(|(from, to)| same.card_writes(from, to)).sum();
        assert_eq!(new, 32);
        assert_eq!(changed()[..], [(0, 8 * BLOCK), (40 * BLOCK, len)]);
        // One that is not known to keep off.
        assert_eq!(same.card_writes(0, len), 32);
        for _ in 0..3 {
            assert_eq!(changed()[..], [(0, len)]);
            same.write(at, map, &[(0, len)]);
        }
        // Whoever comes after it adds nothing: the line that is written names the first.
        assert!(kept.others(len).is_empty());
        assert_eq!(same.card_writes(3 * BLOCK, usize::MAX), 0);
    }

    #[test]
    fn with_no_part_known_the_whole_heap_is_the_cards() {
        let mut kept = Kept::new();
        assert_eq!(kept.told(5, 9, 5), None);
        assert_eq!(kept.others(1000), [(0, 1000)]);
        let mut moved = Kept::new();
        moved.told(0, 10, 10);
        assert_eq!(moved.told(0, 10, 20), None, "nothing was given yet");
        assert_eq!(moved.others(1000), [(0, 1000)]);
    }
}