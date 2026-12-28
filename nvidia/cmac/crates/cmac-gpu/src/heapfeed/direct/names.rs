//! What the lists on the card read of the fed heap, so that no write in place
//! changes bytes under them (`CMAC_REBAR_FED_HEAP`; ours, 2026-12-22).
//!
//! More Better v0.8.1 writes in place whatever is announced. Vodka v0.9.0
//! holds a stripe back only from the submission that saw its newest write
//! first: a later one that reads the same bytes and still runs is not known to
//! it. Here every list notes the ranges its binds read ([`ListNames`]), and at
//! its cut a submission hands its lists' ranges over ([`Named::publish`]). A
//! range that a submission still on the card names goes up as the queued copy
//! it has always been.
//!
//! A list that is not cut yet needs no look: a write in place decided before
//! a submission's cut and a copy queued then both reach that submission and
//! every later one, and no earlier one. So such a list reads the same bytes
//! either way.
//!
//! Names are kept per [`GRAIN`] bytes in blocks of a stripe each. A bind that
//! may read more than [`WIDEST`] bytes (a view of a whole pool or of the heap
//! read by an index, a root view with no size, the buffers a shader picks from
//! the view heap) says nothing of what is read: it names its range as a whole,
//! for every write but those into the transient pool, whose pages the title
//! writes again only once the card is past the submission that released them
//! (as `crate::fillclose` relies on).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Bytes of a block: a stripe.
const BLOCK: usize = super::SPAN;
/// Bytes a bit of a block stands for: what a constant view is on.
const GRAIN: usize = 256;
const WORDS: usize = BLOCK / GRAIN / 64;
/// The bytes of the widest range named grain by grain.
const WIDEST: usize = 1 << 20;

type Bits = [u64; WORDS];

/// The grains `[from, to)` of one block meets (`from < to <= BLOCK`).
fn grains(from: usize, to: usize) -> Bits {
    let (first, last) = (from / GRAIN, (to - 1) / GRAIN);
    std::array::from_fn(|word| {
        let (a, b) = (first.max(word * 64), last.min(word * 64 + 63));
        if a > b { 0 } else { (u64::MAX >> (63 - (b - a))) << (a - word * 64) }
    })
}

/// The blocks heap offsets `[from, to)` (`from < to`) meet, each with its grains.
fn blocks(from: usize, to: usize) -> impl Iterator<Item = (usize, Bits)> {
    (from / BLOCK..=(to - 1) / BLOCK).map(move |block| {
        let at = block * BLOCK;
        (block, grains(from.max(at) - at, to.min(at + BLOCK) - at))
    })
}

/// The hull of two ranges.
fn hull(of: Option<(usize, usize)>, (from, to): (usize, usize)) -> (usize, usize) {
    of.map_or((from, to), |(a, b)| (a.min(from), b.max(to)))
}

#[derive(Default)]
struct Names {
    /// Per block of the heap its place in `named` plus one (0: none). Made at
    /// the list's first name, kept over its resets.
    places: Vec<u16>,
    named: Vec<(u32, Bits)>,
    /// The hull of what is named as a whole.
    wide: Option<(usize, usize)>,
    /// The newest range noted: draws ask for one range again and again.
    last: (usize, usize),
}

/// The ranges of the fed heap one list's binds read since its last reset.
#[derive(Default)]
pub(crate) struct ListNames(Mutex<Names>);

impl ListNames {
    fn names(&self) -> std::sync::MutexGuard<'_, Names> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The list reads heap offsets `[from, to)` of a heap of `heap` blocks;
    /// `whole`: some of them, nobody knows which.
    pub(super) fn note(&self, heap: usize, range: (usize, usize), whole: bool) {
        self.names().add(heap, range, whole);
    }

    /// [`ListNames::note`] of each of `ranges`, under one hold.
    pub(super) fn note_all(&self, heap: usize, ranges: impl Iterator<Item = (usize, usize)>) {
        let mut names = self.names();
        ranges.for_each(|range| names.add(heap, range, false));
    }

    /// The list is reset: nothing it named is read by it any more.
    pub(crate) fn clear(&self) {
        let mut names = self.names();
        let Names { places, named, wide, last } = &mut *names;
        for (block, _) in named.drain(..) {
            places[block as usize] = 0;
        }
        (*wide, *last) = (None, (0, 0));
    }
}

impl Names {
    fn add(&mut self, heap: usize, (from, to): (usize, usize), whole: bool) {
        let to = to.min(heap * BLOCK);
        if from >= to {
            return;
        }
        let Names { places, named, wide, last } = self;
        if whole || to - from > WIDEST {
            *wide = Some(hull(*wide, (from, to)));
            return;
        }
        if *last == (from, to) {
            return;
        }
        *last = (from, to);
        if places.is_empty() {
            places.resize(heap, 0);
        }
        for (block, bits) in blocks(from, to) {
            let place = match places[block] {
                0 if named.len() >= usize::from(u16::MAX) => {
                    *wide = Some(hull(*wide, (from, to)));
                    return;
                }
                0 => {
                    named.push((block as u32, [0; WORDS]));
                    places[block] = named.len() as u16;
                    named.len() - 1
                }
                place => usize::from(place) - 1,
            };
            for (all, more) in named[place].1.iter_mut().zip(bits) {
                *all |= more;
            }
        }
    }
}

/// Of two sets of names, last added to by submissions `last`: the one that
/// takes the names of submission `number`, and whether it is emptied first (its
/// own submissions have all finished). Else they join the newer one, whose
/// older names stand a while longer than they have to.
fn takes(last: [u64; 2], number: u64, finished: u64) -> (usize, bool) {
    let newer = usize::from(last[1] > last[0]);
    let older = 1 - newer;
    if last[newer] != number && last[older] <= finished { (older, true) } else { (newer, false) }
}

#[derive(Default)]
struct Grains {
    last: AtomicU64,
    bits: [AtomicU64; WORDS],
}

#[derive(Default)]
struct Hull {
    last: AtomicU64,
    from: AtomicU64,
    to: AtomicU64,
}

/// What the submissions on the card read of the heap.
pub(super) struct Named {
    blocks: Box<[[Grains; 2]]>,
    wide: [Hull; 2],
}

impl Named {
    pub(super) fn new(heap: usize) -> Named {
        Named { blocks: (0..heap).map(|_| Default::default()).collect(), wide: Default::default() }
    }

    /// Submission `number` runs `lists`. Under the submission lock, behind its
    /// cut with the writers before it done: no writer looks at the names then
    /// (`super::EXECUTED`), and whoever sees that window over sees these.
    pub(super) fn publish<'a>(&self, number: u64, finished: u64, lists: impl Iterator<Item = &'a ListNames>) {
        let mut wide = None;
        for list in lists {
            let names = list.names();
            if let Some(range) = names.wide {
                wide = Some(hull(wide, range));
            }
            for (block, bits) in &names.named {
                let Some(sets) = self.blocks.get(*block as usize) else { continue };
                let (at, emptied) = takes([0, 1].map(|i: usize| sets[i].last.load(Relaxed)), number, finished);
                let set = &sets[at];
                for (all, &more) in set.bits.iter().zip(bits) {
                    let kept = if emptied { 0 } else { all.load(Relaxed) };
                    all.store(kept | more, Relaxed);
                }
                set.last.store(number, Relaxed);
            }
        }
        if let Some(range) = wide {
            let (at, emptied) = takes([0, 1].map(|i: usize| self.wide[i].last.load(Relaxed)), number, finished);
            let set = &self.wide[at];
            let kept = (!emptied).then(|| (set.from.load(Relaxed) as usize, set.to.load(Relaxed) as usize));
            let (from, to) = hull(kept, range);
            set.from.store(from as u64, Relaxed);
            set.to.store(to as u64, Relaxed);
            set.last.store(number, Relaxed);
        }
    }

    /// Whether a submission past `finished` reads any of heap offsets
    /// `[from, to)` (`from < to`). `transient`: they lie in the transient pool,
    /// where what is named as a whole does not count.
    pub(super) fn busy(&self, from: usize, to: usize, finished: u64, transient: bool) -> bool {
        let wide = !transient
            && self.wide.iter().any(|set| {
                set.last.load(Relaxed) > finished
                    && (set.from.load(Relaxed) as usize) < to
                    && from < set.to.load(Relaxed) as usize
            });
        wide || blocks(from, to).any(|(block, bits)| {
            self.blocks.get(block).is_some_and(|sets| {
                sets.iter().any(|set| {
                    set.last.load(Relaxed) > finished && set.bits.iter().zip(bits).any(|(all, of)| all.load(Relaxed) & of != 0)
                })
            })
        })
    }
}

/// The hull of the heap's bytes that shaders which pick buffers from the view
/// heap may read, as the newest pass over that heap found it or an older one
/// did (`draw.rs`, `heap_buffers`: one pass a frame, for all its lists).
static PICKED: Mutex<Option<(usize, usize)>> = Mutex::new(None);

/// A pass found views of heap offsets `range`.
pub(super) fn picks(range: (usize, usize)) {
    let mut picked = PICKED.lock().unwrap_or_else(|e| e.into_inner());
    *picked = Some(hull(*picked, range));
}

/// What [`picks`] was told.
pub(super) fn picked() -> Option<(usize, usize)> {
    *PICKED.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::{BLOCK, GRAIN, ListNames, Named, WIDEST, grains};

    #[test]
    fn grains_are_the_ones_a_range_meets() {
        assert_eq!(grains(0, 1), [1, 0, 0, 0]);
        assert_eq!(grains(0, BLOCK), [u64::MAX; 4]);
        assert_eq!(grains(GRAIN - 1, GRAIN + 1), [3, 0, 0, 0]);
        assert_eq!(grains(63 * GRAIN, 65 * GRAIN), [1 << 63, 1, 0, 0]);
        assert_eq!(grains(BLOCK - 1, BLOCK), [0, 0, 0, 1 << 63]);
    }

    #[test]
    fn a_range_is_busy_until_the_last_submission_that_names_it_finished() {
        let named = Named::new(4);
        let list = ListNames::default();
        list.note(4, (BLOCK - 10, BLOCK + 10), false);
        // Submissions 5, 6 and 7 all read it.
        for number in 5..=7 {
            named.publish(number, 4, std::iter::once(&list));
        }
        for finished in 4..7 {
            assert!(named.busy(BLOCK - 1, BLOCK, finished, false));
            assert!(named.busy(BLOCK, BLOCK + 1, finished, true));
            assert!(!named.busy(BLOCK + GRAIN, BLOCK + 2 * GRAIN, finished, false));
        }
        assert!(!named.busy(0, 4 * BLOCK, 7, false));
        // Reset, the list names nothing.
        list.clear();
        named.publish(8, 7, std::iter::once(&list));
        assert!(!named.busy(0, 4 * BLOCK, 7, false));
    }

    #[test]
    fn names_of_finished_submissions_go() {
        let named = Named::new(1);
        let (old, new) = (ListNames::default(), ListNames::default());
        old.note(1, (0, 8), false);
        new.note(1, (GRAIN, GRAIN + 8), false);
        named.publish(1, 0, std::iter::once(&old));
        named.publish(2, 0, std::iter::once(&new));
        assert!(named.busy(0, 8, 0, false) && !named.busy(0, 8, 1, false));
        // 1 finished: its set takes 3's names, and has 1's no more.
        named.publish(3, 1, std::iter::once(&new));
        assert!(!named.busy(0, 8, 1, false) && named.busy(GRAIN, GRAIN + 1, 2, false));
    }

    #[test]
    fn a_wide_read_holds_all_but_the_transient_pool() {
        let named = Named::new(64);
        let list = ListNames::default();
        list.note(64, (BLOCK, BLOCK + WIDEST + 1), false);
        list.note(64, (40 * BLOCK, usize::MAX), true);
        named.publish(3, 2, std::iter::once(&list));
        assert!(named.busy(2 * BLOCK, 2 * BLOCK + 8, 2, false));
        assert!(named.busy(64 * BLOCK - 1, 64 * BLOCK, 2, false));
        assert!(!named.busy(0, BLOCK, 2, false));
        assert!(!named.busy(2 * BLOCK, 2 * BLOCK + 8, 2, true));
        assert!(!named.busy(2 * BLOCK, 2 * BLOCK + 8, 3, false));
    }
}
