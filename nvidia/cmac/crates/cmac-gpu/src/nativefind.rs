//! Which host copy answers for an address, kept until something changes at that address
//! (`CMAC_NATIVE_FINDS`; 2026-12-28): the second part of the native path (`crate::nativefill`).
//!
//! A draw names its buffers by the title's addresses. The table of title buffers
//! (`crate::shadow`) says which host copy each is, under a lock all recording threads share. A
//! draw state keeps the last answers (`crate::draw`'s `Memo`), but one count stood for the whole
//! address space: a buffer made or let go anywhere, on any thread, and every list forgot every
//! answer, set its vertex and index buffers again and went back to the table.
//!
//! Here the changes are counted by where they are: one count for each 2 MiB of addresses, and one
//! for changes of many of them at once ([`Changes`]). An answer keeps the sum of the two counts of
//! its address. Counts only grow, so the sum is the same only while both are, and then nothing
//! that could give another answer has happened.
//!
//! Why the address alone is enough: every change is told with the whole range of the buffer it is
//! about (`crate::descriptor::stage::changed`), and a buffer can take over or give up an ask only
//! if it holds all of the ask, its first byte too.
//!
//! Three things keep their answers so:
//! - a draw state's memo, whose answers outlive changes elsewhere;
//! - its vertex and index buffers, which are set again only when one of theirs changed;
//! - each thread, for the lists that come after ([`Answers`]): a list begins with an empty memo,
//!   and its first draws mostly ask what the list before asked. These hold no copy alive, so a
//!   copy that is let go is let go as before, and only registered buffers' copies are among them:
//!   a window over loose memory may go without a change being told.
//!
//! The switch: `1` keeps them; `check` asks the table all the same, compares, and uses the table's
//! answer; `0` is as before. Unset, it is on with `CMAC_NATIVE` and off without.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::{Arc, OnceLock, Weak};

use crate::nativefill::{Mode, mode_of, native};
use crate::shadow::Shadow;

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = mode_of(std::env::var("CMAC_NATIVE_FINDS").ok().as_deref(), native);
        tracing::info!(?mode, "native: buffers' copies kept by where they lie (CMAC_NATIVE_FINDS)");
        mode
    })
}

/// Whether the draw states keep their answers through changes elsewhere now.
/// (`CMAC_TURNS=findsanew` takes that away by turns.)
#[inline]
pub(crate) fn on() -> bool {
    mode() == Mode::On && !crate::turns::on(crate::turns::Way::FindsAnew)
}

/// Whether the threads' answers are asked now: to be used, or to be compared.
#[inline]
fn asked() -> bool {
    mode() != Mode::Off && !crate::turns::on(crate::turns::Way::FindsAnew)
}

/// Whether the table is asked beside them ([`compared`]).
#[inline]
pub(crate) fn checking() -> bool {
    mode() == Mode::Check
}

/// Addresses of one count: 2 MiB.
const REGION: u32 = 21;
/// Counts; regions this many apart share one, which only forgets more than it must.
const REGIONS: usize = 2048;
/// A change of this many regions or more is counted once, for every address.
const WIDE: u64 = 64;

/// The changes told, counted by where they are.
struct Changes {
    regions: [AtomicU64; REGIONS],
    everywhere: AtomicU64,
}

impl Changes {
    const fn new() -> Self {
        Self { regions: [const { AtomicU64::new(0) }; REGIONS], everywhere: AtomicU64::new(0) }
    }

    fn told(&self, start: u64, end: u64) {
        if end <= start {
            return;
        }
        let (first, last) = (start >> REGION, (end - 1) >> REGION);
        if last - first >= WIDE {
            self.everywhere.fetch_add(1, SeqCst);
            return;
        }
        for region in first..=last {
            self.regions[region as usize % REGIONS].fetch_add(1, SeqCst);
        }
    }

    /// The same as before: no change told since then could give an ask that begins at `address`
    /// another answer.
    #[inline]
    fn stamp(&self, address: u64) -> u64 {
        let region = &self.regions[(address >> REGION) as usize % REGIONS];
        region.load(SeqCst).wrapping_add(self.everywhere.load(SeqCst))
    }
}

static CHANGES: Changes = Changes::new();

/// The copy that answers in `[start, end)` may be another from now on. Told by
/// `crate::descriptor::stage` before the count of all changes moves: who sees that count sees
/// this one.
pub(crate) fn told(start: u64, end: u64) {
    // (Whatever the turn: what was kept in the turn before must not outlive a change.)
    if mode() == Mode::Off {
        return;
    }
    CHANGES.told(start, end);
    TOLD.fetch_add(1, Relaxed);
}

/// What an answer for an ask that begins at `address` is kept with: read before the ask.
#[inline]
pub(crate) fn stamp(address: u64) -> u64 {
    CHANGES.stamp(address)
}

/// Answers a thread keeps, one a place.
const PLACES: usize = 256;

/// One answer: every ask `[address, end)` with `from <= address < until` and `end <= self.end` is
/// answered by `copy` while the stamp of the region is `stamp`.
struct Answer<T> {
    from: u64,
    until: u64,
    end: u64,
    stamp: u64,
    /// Whether the table's lookup notes the use of a copy like this one.
    noted: bool,
    copy: Weak<T>,
}

impl<T> Answer<T> {
    fn none() -> Self {
        Self { from: 0, until: 0, end: 0, stamp: 0, noted: false, copy: Weak::new() }
    }
}

/// A thread's answers. They hold no copy: one that was let go answers no more.
struct Answers<T>(Vec<Answer<T>>);

impl<T> Answers<T> {
    fn place(address: u64) -> usize {
        const _: () = assert!(PLACES.is_power_of_two());
        ((address >> 8).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - PLACES.trailing_zeros())) as usize
    }

    fn find(&self, address: u64, end: u64, stamp: u64) -> Option<(Arc<T>, bool)> {
        let kept = self.0.get(Self::place(address))?;
        if address < kept.from || address >= kept.until || end > kept.end || kept.stamp != stamp {
            return None;
        }
        Some((kept.copy.upgrade()?, kept.noted))
    }

    /// Keeps the answer of an ask at `address`, for asks of its own region alone: the stamp is
    /// that region's.
    fn keep(&mut self, address: u64, mut answer: Answer<T>) {
        if self.0.is_empty() {
            self.0.resize_with(PLACES, Answer::none);
        }
        let region = address >> REGION << REGION;
        answer.from = answer.from.max(region);
        answer.until = answer.until.min(region.saturating_add(1 << REGION));
        self.0[Self::place(address)] = answer;
    }
}

thread_local! {
    static ANSWERS: RefCell<Answers<Shadow>> = const { RefCell::new(Answers(Vec::new())) };
}

/// An answer this thread kept.
pub(crate) struct Near {
    pub(crate) copy: Arc<Shadow>,
    /// The table's lookup would have noted its use.
    pub(crate) noted: bool,
    stamp: u64,
}

/// The copy the table gives for `[address, end)`, if this thread kept it and nothing changed
/// there since.
#[inline]
pub(crate) fn find(address: u64, end: u64) -> Option<Near> {
    if !asked() {
        return None;
    }
    let stamp = stamp(address);
    let found = ANSWERS.with_borrow(|answers| answers.find(address, end, stamp));
    count(found.is_some());
    found.map(|(copy, noted)| Near { copy, noted, stamp })
}

/// The table's answer for an ask at `address`, which stands for all asks from `span.0` up to
/// `span.1` that end by `span.2`. `stamp` is [`stamp`] as it was before the table's entry was
/// read.
pub(crate) fn keep(address: u64, span: (u64, u64, u64), stamp: u64, copy: &Arc<Shadow>, noted: bool) {
    if !asked() {
        return;
    }
    let (from, until, end) = span;
    let answer = Answer { from, until, end, stamp, noted, copy: Arc::downgrade(copy) };
    ANSWERS.with_borrow_mut(|answers| answers.keep(address, answer));
}

/// `check`: the table was asked beside the thread's answer, and gave `fresh`.
pub(crate) fn compared(address: u64, end: u64, near: &Near, fresh: Option<&Arc<Shadow>>) {
    COMPARED.fetch_add(1, Relaxed);
    if fresh.is_some_and(|fresh| Arc::ptr_eq(fresh, &near.copy)) {
        return;
    }
    // (A change told since: the two asks were of different moments.)
    if stamp(address) != near.stamp {
        return;
    }
    OTHER.fetch_add(1, Relaxed);
    static SAID: AtomicU32 = AtomicU32::new(0);
    if SAID.fetch_add(1, Relaxed) < 20 {
        let of = |copy: &Arc<Shadow>| {
            let (start, bytes) = copy.span();
            format!("copy {} of {start:#x}+{bytes:#x}", copy.id())
        };
        tracing::warn!(
            ask = format_args!("{address:#x}..{end:#x}"),
            kept = of(&near.copy),
            table = fresh.map_or_else(|| "none".to_owned(), of),
            "native finds: a kept answer is not the table's, and no change was told there (the first 20 are said)"
        );
    }
}

/// Asks of the table, those a thread's answer met, and changes told, since the start.
static ASKED: AtomicU64 = AtomicU64::new(0);
static MET: AtomicU64 = AtomicU64::new(0);
static TOLD: AtomicU64 = AtomicU64::new(0);
/// Of `check`: answers compared, and those that were others.
static COMPARED: AtomicU64 = AtomicU64::new(0);
static OTHER: AtomicU64 = AtomicU64::new(0);

/// The asks a thread counts before it adds them to the run's.
const SAID_EVERY: u32 = 1 << 12;

fn count(met: bool) {
    thread_local! {
        static MINE: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    }
    let (asks, mets) = MINE.get();
    let (asks, mets) = (asks + 1, mets + u32::from(met));
    if asks < SAID_EVERY {
        MINE.set((asks, mets));
        return;
    }
    MINE.set((0, 0));
    let met = MET.fetch_add(u64::from(mets), Relaxed) + u64::from(mets);
    let before = ASKED.fetch_add(u64::from(asks), Relaxed);
    let asked = before + u64::from(asks);
    if before == 0 || asked.leading_zeros() != before.leading_zeros() {
        tracing::info!(
            asked,
            met,
            changes = TOLD.load(Relaxed),
            compared = COMPARED.load(Relaxed),
            other = OTHER.load(Relaxed),
            "native finds: so far"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;
    const AT: u64 = 0x12_3400_0000;

    #[test]
    fn a_change_moves_the_stamps_of_its_own_addresses() {
        let changes = Box::new(Changes::new());
        let stamps = || [AT, AT + 2 * MIB, AT + 4 * MIB].map(|at| changes.stamp(at));
        let before = stamps();
        // Inside the first region.
        changes.told(AT + 64, AT + 128);
        let one = stamps();
        assert_ne!(one[0], before[0]);
        assert_eq!(one[1..], before[1..]);
        // From the first into the second; its end is no byte of the third.
        changes.told(AT + MIB, AT + 4 * MIB);
        let two = stamps();
        assert!(two[0] != one[0] && two[1] != one[1]);
        assert_eq!(two[2], one[2]);
        // Of nothing.
        changes.told(AT, AT);
        assert_eq!(stamps(), two);
    }

    #[test]
    fn a_wide_change_moves_every_stamp() {
        let changes = Box::new(Changes::new());
        let far = [0, AT, u64::MAX];
        let before = far.map(|at| changes.stamp(at));
        changes.told(AT, AT + 2 * MIB * WIDE + 1);
        assert!(far.iter().zip(before).all(|(&at, was)| changes.stamp(at) != was));
        // One region fewer is told region by region.
        let changes = Box::new(Changes::new());
        changes.told(AT, AT + 2 * MIB * WIDE);
        assert_eq!(changes.stamp(AT - 1), 0);
        assert!((0..WIDE).all(|n| changes.stamp(AT + n * 2 * MIB) == 1));
        assert_eq!(changes.stamp(AT + WIDE * 2 * MIB), 0);
    }

    fn answer(from: u64, until: u64, end: u64, stamp: u64, copy: &Arc<u32>) -> Answer<u32> {
        Answer { from, until, end, stamp, noted: true, copy: Arc::downgrade(copy) }
    }

    #[test]
    fn an_answer_stands_for_its_span_and_its_stamp() {
        let copy = Arc::new(7u32);
        let mut answers = Answers(Vec::new());
        assert!(answers.find(AT, AT + 16, 3).is_none(), "nothing kept yet");
        answers.keep(AT + 0x40, answer(AT, AT + 0x80, AT + 0x1000, 3, &copy));
        let same = |at: u64, end: u64, stamp: u64| answers.find(at, end, stamp).is_some_and(|(c, noted)| noted && Arc::ptr_eq(&c, &copy));
        assert!(same(AT + 0x40, AT + 0x50, 3));
        // Another ask of the same buffer, of other bytes.
        assert!(same(AT + 0x10, AT + 0x1000, 3));
        // Past the buffer's end; where the next buffer begins; after a change.
        assert!(!same(AT + 0x40, AT + 0x1001, 3));
        assert!(!same(AT + 0x80, AT + 0x90, 3));
        assert!(!same(AT + 0x40, AT + 0x50, 4));
    }

    #[test]
    fn an_answer_is_of_its_own_region_alone() {
        let copy = Arc::new(7u32);
        let mut answers = Answers(Vec::new());
        // A buffer of 8 MiB, asked about in its second region.
        let at = AT + 2 * MIB + 0x100;
        answers.keep(at, answer(AT, u64::MAX, AT + 8 * MIB, 5, &copy));
        let kept = &answers.0[Answers::<u32>::place(at)];
        assert_eq!((kept.from, kept.until, kept.end), (AT + 2 * MIB, AT + 4 * MIB, AT + 8 * MIB));
        // (An ask may end in another region: the change that matters holds its first byte.)
        assert!(answers.find(at, AT + 7 * MIB, 5).is_some());
    }

    #[test]
    fn an_answer_holds_no_copy_alive() {
        let copy = Arc::new(7u32);
        let mut answers = Answers(Vec::new());
        answers.keep(AT, answer(AT, AT + 16, AT + 16, 0, &copy));
        assert_eq!(Arc::strong_count(&copy), 1);
        assert!(answers.find(AT, AT + 16, 0).is_some());
        drop(copy);
        assert!(answers.find(AT, AT + 16, 0).is_none(), "let go: the table is asked again");
    }
}
