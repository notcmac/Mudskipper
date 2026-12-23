//! The submission's side of the translation scheduler: whom a submitting
//! thread waits for, what it translates itself meanwhile, and which of its
//! lists may go to the card before the rest is translated.
//!
//! Ported 2026-12-22 from vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later,
//! efb4938), crates/larp-gpu/src/list/thin.rs: `Prefix`, `claim_pending`,
//! `publish_cut` and the drain of `submitted_prefix` (86f9bf3 steal-smallest
//! and the ordered prefix flush; 914f82d and cfa5027, which took two rules of
//! 823ce57 back; 5f461e6 the queue's side). SPDX-License-Identifier:
//! GPL-3.0-or-later.
//!
//! What may be sent early is one group only: the lists before the first one
//! that was cut at a wait for a memory value (`crate::list::cut`). A
//! submission sends exactly that group by itself anyway
//! (`crate::queue::submit_cut`); here it goes as soon as it is translated and
//! the wait behind it is known. Nothing is ever sent up to an arbitrary gap: a
//! list not translated yet could hold a setup sync, a read-back or a
//! preparation that the lists before it must be sent together with.

use super::{Arc, Recording, This, VecDeque, held};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};

/// Whose rules the threads that translate, and a submission that waits for
/// them, go by.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::list) enum Rules {
    /// vodka v0.9.0's: this module, [`super::boost`], the early pick of
    /// [`super::demand`] and the count on processors of two kinds of core.
    Vodka,
    /// CMAC's of 2026-12-20, as test build 2 had them.
    Cmac,
}

/// What a run with `CMAC_THIN_SCHEDULER` unset goes by. vodka ships its rules
/// on; ours are one word away.
const DEFAULT_RULES: Rules = Rules::Vodka;

fn rules_from(asked: Option<&str>) -> (Rules, bool) {
    match asked.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") => (DEFAULT_RULES, true),
        Some("vodka") => (Rules::Vodka, true),
        Some("cmac") => (Rules::Cmac, true),
        Some(_) => (DEFAULT_RULES, false),
    }
}

/// `CMAC_THIN_SCHEDULER` (2026-12-22, the review of this port; read once):
/// `vodka` (as unset), or `cmac` for CMAC's own rules of 2026-12-20, exactly as
/// test build 2 had them: the submitting thread takes the first queued list of
/// its submission at once and then the smallest one queued, whatever the
/// translators do; it sleeps on the list with the most work left; nothing is
/// sent before the whole submission is translated; a translator raises its own
/// priority between chunks; the oldest list is begun first; translators are
/// counted on the frame threads' processors. With `cmac` the single switches
/// of vodka's rules (`CMAC_THIN_FIRST_GAP`, `CMAC_THIN_STEAL_SMALLEST`,
/// `CMAC_THIN_PREFIX_FLUSH`, `CMAC_THIN_DONATE`, `CMAC_THIN_PRIORITY_HOLD`,
/// `CMAC_THIN_TAIL_BOOST`, `CMAC_THIN_EARLY_LARGE`, `CMAC_THIN_HYBRID`,
/// `CMAC_THIN_CAP_16T`, `CMAC_THIN_ADAPTIVE_SHED`,
/// `CMAC_SUBMIT_AHEAD_TRANSLATE`) are not read: all are off.
pub(in crate::list) fn rules() -> Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    *RULES.get_or_init(|| {
        let asked = std::env::var("CMAC_THIN_SCHEDULER").ok();
        let (rules, known) = rules_from(asked.as_deref());
        if !known {
            tracing::warn!(asked = asked.as_deref(), "CMAC_THIN_SCHEDULER takes vodka or cmac: the default is used");
        }
        tracing::info!(
            ?rules,
            set = asked.is_some(),
            "deferred lists: the rules of the threads that translate (CMAC_THIN_SCHEDULER: vodka, v0.9.0's; cmac, ours of 2026-12-20 as in test build 2)"
        );
        rules
    })
}

/// vodka's rules are in force ([`rules`]).
pub(in crate::list) fn vodka() -> bool {
    rules() == Rules::Vodka
}

/// `CMAC_THIN_FIRST_GAP` (on unless `0`): a submitting thread sleeps on the
/// first list in the title's order that is not translated yet, while a group
/// can still be sent early, else on the first of those it waits for. `0`: on
/// the one with the most work left, as test build 2 did (vodka 823ce57, which
/// vodka took back in cfa5027: 42.45 against 40.83 frames a second there).
pub(super) fn first_gap() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    vodka() && crate::perf_flags::env_bool(&ON, "CMAC_THIN_FIRST_GAP", "a submission sleeps on its first unfinished list")
}

/// `CMAC_THIN_STEAL_SMALLEST` (on unless `0`; vodka's
/// `LARP_THIN_STEAL_SMALLEST`): the lists a submission waits for are the
/// translators' first. The submitting thread takes one only once every
/// translator has work, and then the smallest. `0`, as in vodka: it takes the
/// first one at once, and later the first one still queued. (That is not test
/// build 2's rule, which took the first at once and then the smallest queued:
/// `CMAC_THIN_SCHEDULER=cmac` gives that one, [`claim_smallest_queued`].)
pub(super) fn steal_smallest() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    vodka() && crate::perf_flags::env_bool(&ON, "CMAC_THIN_STEAL_SMALLEST", "translators pick first, a submission steals the smallest")
}

/// `CMAC_THIN_PREFIX_FLUSH` (on unless `0`; vodka's
/// `LARP_THIN_PREFIX_FLUSH`): the group before the first memory wait of a
/// submission is sent as soon as it is translated.
pub(in crate::list) fn prefix_flush() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    vodka() && crate::perf_flags::env_bool(&ON, "CMAC_THIN_PREFIX_FLUSH", "the lists before a memory wait are sent before the rest is translated")
}

/// Translators with work in hand, and translators there are. A thread that
/// could not be started, or that ended, must not keep a submission from
/// draining the queue itself.
pub(super) static ACTIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);
pub(super) static LIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);

/// One of a count for as long as it lives.
pub(super) struct Counted {
    count: &'static AtomicUsize,
    counted: bool,
}

impl Counted {
    pub(super) fn new(count: &'static AtomicUsize) -> Self {
        count.fetch_add(1, AcqRel);
        Self { count, counted: true }
    }

    /// Lets go of its place now if more than `limit` have one: whether it did
    /// ([`super::reserve`]).
    pub(super) fn yield_excess(&mut self, limit: usize) -> bool {
        if self.counted && self.count.fetch_update(AcqRel, Acquire, |n| (n > limit).then(|| n - 1)).is_ok() {
            self.counted = false;
            return true;
        }
        false
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        if self.counted {
            self.count.fetch_sub(1, Release);
        }
    }
}

/// Groups sent early since the start, their lists, and the microseconds
/// between their sending and the end of the rest's translation. That is a
/// lead of the group's own, not time saved in a frame.
static EARLY: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

pub(super) fn sent_early(lists: usize, lead: std::time::Duration) {
    for (counter, n) in EARLY.iter().zip([1, lists as u64, lead.as_micros() as u64]) {
        counter.fetch_add(n, Relaxed);
    }
}

pub(super) fn early_counts() -> [u64; 3] {
    EARLY.each_ref().map(|n| n.load(Relaxed))
}

/// Takes a queued recording of this submission, for the submitting thread to
/// translate: with `smallest` the smallest, and none while a translator is
/// still free to take it (`active` of `workers` have work). Only a live entry
/// of the queue is taken: a running one can have become the smallest of
/// `pending` meanwhile.
pub(super) fn claim_pending(
    ready: &mut VecDeque<Arc<Recording>>,
    pending: &[Arc<Recording>],
    smallest: bool,
    active: usize,
    workers: usize,
) -> Option<Arc<Recording>> {
    if ready.is_empty() || smallest && active < workers {
        return None;
    }
    // The smallest is usually still queued. That spares a search of the queue
    // for every larger one while its lock is held.
    if smallest
        && let Some(lightest) = pending.iter().min_by_key(|r| r.remaining_work())
        && let Some(pos) = ready.iter().position(|r| Arc::ptr_eq(r, lightest))
    {
        return ready.remove(pos);
    }
    let mut best = None;
    for rec in pending {
        let size = if smallest { rec.remaining_work() } else { 0 };
        if best.is_some_and(|(_, weight)| size >= weight) {
            continue;
        }
        if let Some(pos) = ready.iter().position(|r| Arc::ptr_eq(r, rec)) {
            best = Some((pos, size));
            if size == 0 {
                break;
            }
        }
    }
    ready.remove(best?.0)
}

/// CMAC's rule of 2026-12-20 for the same ([`Rules::Cmac`]), word for word as
/// test build 2 had it in `submitted`: of this submission's queued recordings
/// the one with the least work left, whether or not a translator is free to
/// take it. (After vodka 823ce57 and 86f9bf3; vodka took the "whether or not"
/// back in 914f82d.)
pub(super) fn claim_smallest_queued(
    ready: &mut VecDeque<Arc<Recording>>,
    pending: &[Arc<Recording>],
) -> Option<Arc<Recording>> {
    let pos = ready
        .iter()
        .enumerate()
        .filter(|(_, r)| pending.iter().any(|p| Arc::ptr_eq(p, r)))
        .min_by_key(|(_, r)| r.remaining_work())
        .map(|(pos, _)| pos);
    pos.and_then(|pos| ready.remove(pos))
}

/// The recording a submitting thread sleeps on, and whether it is the gap a
/// group could still be sent up to. `slots`: the submission in the title's
/// order, translated and named up to `next`; `can_send`: no group was sent
/// yet; `pending`: what is left, in the order of the work.
pub(super) fn sleep_target<'a>(
    slots: &'a [Option<Arc<Recording>>],
    next: usize,
    can_send: bool,
    pending: &'a [Arc<Recording>],
    first_gap: bool,
) -> (&'a Arc<Recording>, bool) {
    if !first_gap {
        let largest = pending.iter().max_by_key(|r| r.remaining_work());
        return (largest.expect("a batch waits only with work pending"), false);
    }
    match slots.get(next).and_then(Option::as_ref).filter(|_| can_send) {
        Some(gap) => (gap, true),
        None => (&pending[0], false),
    }
}

/// How far the lists of a submission are translated and named, in the title's
/// order: only finished slots, compacted in place. A list not written down
/// keeps its place (a null one too); a recording with no list of ours gives
/// none. Never past a gap, even if later lists are finished.
#[derive(Default)]
pub(super) struct Prefix {
    pub(super) next: usize,
    pub(super) written: usize,
}

impl Prefix {
    /// Goes on to the first gap, or with `check_cut` to the first list with a
    /// wait for a memory value: whether it stands at such a list.
    pub(super) fn advance(&mut self, slots: &[Option<Arc<Recording>>], out: &mut [This], check_cut: bool) -> bool {
        while self.next < slots.len() {
            let list = match &slots[self.next] {
                None => out[self.next],
                Some(rec) => {
                    if !rec.done() {
                        return check_cut && rec.cut.load(Acquire);
                    }
                    let back = rec.back();
                    if back.is_null() {
                        self.next += 1;
                        continue;
                    }
                    back
                }
            };
            if check_cut && crate::list::cut_list(list) {
                return true;
            }
            out[self.written] = list;
            self.written += 1;
            self.next += 1;
        }
        false
    }
}

impl Recording {
    /// The translation has just made a wait for a memory value in the list of
    /// ours: the list is cut there for good, so the lists before it are a
    /// group of their own. The submitter may go by this word, never by the
    /// list itself, which is still being recorded into.
    pub(super) fn publish_cut(&self) {
        // Under the lock a sleeper checks the word under before it sleeps.
        let inner = held(&self.inner);
        self.cut.store(true, Release);
        let wake = self.waiters.load(Acquire) != 0;
        drop(inner);
        if wake {
            self.moved.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::upload_tests::{closed_list, front_of};
    use super::super::{submitted, submitted_prefix};
    use super::*;
    use crate::list::List;

    fn job(words: u64) -> Arc<Recording> {
        let r = Arc::new(Recording::new(0));
        r.handed.store(words, Release);
        r
    }

    fn finish(rec: &Recording) {
        let inner = held(&rec.inner);
        rec.done.store(true, Release);
        let wake = rec.waiters.load(Acquire) != 0;
        drop(inner);
        if wake {
            rec.moved.notify_all();
        }
    }

    fn list_ptr(list: &List) -> This {
        std::ptr::from_ref(list).cast()
    }

    // From vodka v0.9.0's scheduler tests.
    #[test]
    fn submitted_keeps_direct_and_duplicate_slots_after_a_missing_back() {
        let direct = closed_list();
        let direct_ptr = list_ptr(&direct);
        let back = closed_list();
        let back_ptr = list_ptr(&back);
        let finished = |ptr: This| {
            let recording = job(0);
            // The fixture owns the list: only its pointer is published, so it
            // stays out of the pool a dropped recording gives its list to.
            recording.back_ptr.store(ptr as usize, Release);
            recording.done.store(true, Release);
            front_of(recording)
        };
        let missing = finished(std::ptr::null());
        let translated = finished(back_ptr);
        let (gap, front) = (list_ptr(&missing), list_ptr(&translated));
        assert_eq!(
            submitted(&[gap, direct_ptr, front, gap, std::ptr::null(), front], false),
            [direct_ptr, back_ptr, std::ptr::null(), back_ptr]
        );
        assert!(submitted(&[gap], false).is_empty());
    }

    // From vodka v0.9.0's scheduler tests.
    #[test]
    fn the_group_waits_for_the_first_gap_and_the_tail_is_finished_once() {
        let backs: Vec<_> = (0..4).map(|_| closed_list()).collect();
        let ptr = |i: usize| list_ptr(&backs[i]);
        let records: Vec<_> = (0..5).map(|_| job(0)).collect();
        let fronts: Vec<_> = records.iter().map(|rec| front_of(rec.clone())).collect();
        let front = |i: usize| list_ptr(&fronts[i]);
        // No list of ours for slot 0 or slot 4. Slot 3 is finished before
        // slot 1, and slot 2 says it was cut but may not be looked at.
        finish(&records[0]);
        for i in 1..4 {
            records[i].back_ptr.store(ptr(i) as usize, Release);
        }
        let lists = [front(0), ptr(0), front(1), front(2), front(3), front(4), std::ptr::null()];
        let (sent, sent_rx) = std::sync::mpsc::channel();
        let mut executed: Vec<This> = Vec::new();
        let all = std::thread::scope(|scope| {
            let jobs = &records;
            let worker = scope.spawn(move || {
                finish(&jobs[3]);
                jobs[2].publish_cut();
                finish(&jobs[1]);
                let flushed = sent_rx.recv_timeout(std::time::Duration::from_secs(3));
                finish(&jobs[4]);
                finish(&jobs[2]);
                flushed.unwrap();
            });
            let all = submitted_prefix(
                &lists,
                false,
                Some(&mut |group: &[This]| {
                    assert_eq!(group, [ptr(0), ptr(1)]);
                    assert!(!records[2].done());
                    executed.extend_from_slice(group);
                    sent.send(()).unwrap();
                }),
            );
            worker.join().unwrap();
            all
        });
        assert_eq!(executed.len(), 2, "sent once");
        executed.extend_from_slice(&all[executed.len()..]);
        assert_eq!(executed, [ptr(0), ptr(1), ptr(2), ptr(3), std::ptr::null()]);
        assert_eq!(all, executed);
    }

    // From vodka v0.9.0's scheduler tests.
    #[test]
    fn a_group_never_crosses_an_unknown_list_or_a_missing_back() {
        let list = closed_list();
        let ptr = list_ptr(&list);
        let missing = job(0);
        let gap = job(0);
        let later = job(0);
        later.publish_cut();
        finish(&later);
        let slots = [None, Some(missing.clone()), Some(gap.clone()), Some(later), None];
        let mut out = [ptr, std::ptr::null(), std::ptr::null(), std::ptr::null(), ptr];
        let mut cursor = Prefix::default();
        assert!(!cursor.advance(&slots, &mut out, true));
        assert_eq!((cursor.next, cursor.written), (1, 1));
        finish(&missing);
        assert!(!cursor.advance(&slots, &mut out, true));
        assert_eq!((cursor.next, cursor.written), (2, 1));
        gap.back_ptr.store(ptr as usize, Release);
        finish(&gap);
        assert!(!cursor.advance(&slots, &mut out, true));
        assert_eq!(&out[..cursor.written], &[ptr, ptr, ptr]);
    }

    /// The rule for a finished list: the group ends before one with a wait,
    /// written down or not, and the last look goes past it.
    #[test]
    fn a_group_ends_before_a_finished_list_with_a_wait() {
        let plain = closed_list();
        let mut waits = closed_list();
        waits.gate.push(crate::list::ValueWait::for_test(0, 3, 1, None));
        let (plain_ptr, waits_ptr) = (list_ptr(&plain), list_ptr(&waits));
        for written_down in [false, true] {
            let slot = |ptr: This| {
                written_down.then(|| {
                    let rec = job(0);
                    rec.back_ptr.store(ptr as usize, Release);
                    finish(&rec);
                    rec
                })
            };
            let slots = [slot(plain_ptr), slot(waits_ptr), slot(plain_ptr)];
            let mut out = [plain_ptr, waits_ptr, plain_ptr];
            let mut cursor = Prefix::default();
            assert!(cursor.advance(&slots, &mut out, true));
            assert_eq!((cursor.next, cursor.written), (1, 1));
            assert_eq!(out[0], plain_ptr);
            // Asked again, it stands at the same list.
            assert!(cursor.advance(&slots, &mut out, true));
            assert_eq!((cursor.next, cursor.written), (1, 1));
            assert!(!cursor.advance(&slots, &mut out, false));
            assert_eq!(out, [plain_ptr, waits_ptr, plain_ptr]);
        }
    }

    /// Without a memory wait nothing is sent early, however many lists are
    /// finished before the last: that group is the whole submission.
    #[test]
    fn nothing_is_sent_early_without_a_memory_wait() {
        let backs: Vec<_> = (0..3).map(|_| closed_list()).collect();
        let records: Vec<_> = (0..3).map(|_| job(0)).collect();
        for (rec, back) in records.iter().zip(&backs) {
            rec.back_ptr.store(list_ptr(back) as usize, Release);
        }
        let fronts: Vec<_> = records.iter().map(|rec| front_of(rec.clone())).collect();
        let lists: Vec<This> = fronts.iter().map(|f| list_ptr(f)).collect();
        finish(&records[0]);
        finish(&records[1]);
        let all = std::thread::scope(|scope| {
            let last = &records[2];
            scope.spawn(move || {
                while last.waiters.load(Acquire) == 0 {
                    std::thread::yield_now();
                }
                finish(last);
            });
            submitted_prefix(&lists, false, Some(&mut |_: &[This]| panic!("no wait, no early group")))
        });
        assert_eq!(all, backs.iter().map(|b| list_ptr(b)).collect::<Vec<_>>());
    }

    /// A wait in the first list leaves nothing before it: no empty group is
    /// sent, and the whole submission is still named in order.
    #[test]
    fn no_empty_group_is_sent_before_a_first_list_with_a_wait() {
        let backs: Vec<_> = (0..2).map(|_| closed_list()).collect();
        let records: Vec<_> = (0..2).map(|_| job(0)).collect();
        for (rec, back) in records.iter().zip(&backs) {
            rec.back_ptr.store(list_ptr(back) as usize, Release);
        }
        let fronts: Vec<_> = records.iter().map(|rec| front_of(rec.clone())).collect();
        let lists: Vec<This> = fronts.iter().map(|f| list_ptr(f)).collect();
        records[0].publish_cut();
        let all = std::thread::scope(|scope| {
            let jobs = &records;
            scope.spawn(move || {
                while jobs.iter().all(|r| r.waiters.load(Acquire) == 0) {
                    std::thread::yield_now();
                }
                finish(&jobs[1]);
                finish(&jobs[0]);
            });
            submitted_prefix(&lists, false, Some(&mut |_: &[This]| panic!("nothing stands before the wait")))
        });
        assert_eq!(all, backs.iter().map(|b| list_ptr(b)).collect::<Vec<_>>());
    }

    /// `CMAC_THIN_THREADS`: the early group goes once, in order and before the
    /// rest is translated with one translator as with eight. The one that has
    /// the list with the wait keeps it until the group was sent, so with all of
    /// them at work the submitting thread has to take the queued lists itself.
    #[test]
    fn the_early_group_goes_in_order_with_one_translator_as_with_eight() {
        const LISTS: usize = 12;
        const CUT: usize = 5;
        for translators in [1, 2, 3, 4, 8] {
            let mut backs: Vec<_> = (0..LISTS).map(|_| closed_list()).collect();
            backs[CUT].gate.push(crate::list::ValueWait::for_test(0, 3, 1, None));
            let records: Vec<_> = (0..LISTS as u64).map(|i| job(1 + i * 7 % 10)).collect();
            for (rec, back) in records.iter().zip(&backs) {
                rec.back_ptr.store(list_ptr(back) as usize, Release);
                held(&rec.inner).scheduled = true;
            }
            let fronts: Vec<_> = records.iter().map(|rec| front_of(rec.clone())).collect();
            let lists: Vec<This> = fronts.iter().map(|f| list_ptr(f)).collect();
            let expected: Vec<This> = backs.iter().map(|b| list_ptr(b)).collect();
            // Everything but the list with the wait is queued.
            let queued = |i: &usize| *i != CUT;
            held(&super::super::READY).queue.extend((0..LISTS).filter(queued).map(|i| records[i].clone()));
            let at_work: Vec<_> = (0..LISTS).map(|i| std::sync::atomic::AtomicBool::new(!queued(&i))).collect();
            let (sent, sent_rx) = std::sync::mpsc::channel();
            let ready = std::sync::Barrier::new(translators + 1);
            let mut groups = 0;
            let all = std::thread::scope(|scope| {
                let (records, at_work, ready) = (&records, &at_work, &ready);
                scope.spawn(move || {
                    let _live = Counted::new(&LIVE_WORKERS);
                    let _active = Counted::new(&ACTIVE_WORKERS);
                    ready.wait();
                    records[CUT].publish_cut();
                    let flushed = sent_rx.recv_timeout(std::time::Duration::from_secs(10));
                    finish(&records[CUT]);
                    flushed.expect("the group before the wait was not sent in time");
                });
                for _ in 1..translators {
                    scope.spawn(move || {
                        let _live = Counted::new(&LIVE_WORKERS);
                        ready.wait();
                        loop {
                            let mut queue = held(&super::super::READY);
                            let ours = |r: &Arc<Recording>| records.iter().position(|o| Arc::ptr_eq(o, r));
                            let Some((pos, i)) = queue.queue.iter().enumerate().find_map(|(p, r)| Some((p, ours(r)?)))
                            else {
                                break;
                            };
                            queue.queue.remove(pos);
                            at_work[i].store(true, Release);
                            let _active = Counted::new(&ACTIVE_WORKERS);
                            drop(queue);
                            std::thread::sleep(std::time::Duration::from_micros(200 * records[i].remaining_work()));
                            finish(&records[i]);
                        }
                    });
                }
                // These recordings have no calls to translate: one the submitting
                // thread took for itself is ended for it.
                scope.spawn(move || {
                    while !records.iter().all(|r| r.done()) {
                        let queue = held(&super::super::READY);
                        let taken: Vec<_> = (0..LISTS)
                            .filter(|&i| !at_work[i].load(Acquire) && !queue.queue.iter().any(|r| Arc::ptr_eq(r, &records[i])))
                            .collect();
                        drop(queue);
                        taken.into_iter().filter(|&i| !records[i].done()).for_each(|i| finish(&records[i]));
                        std::thread::yield_now();
                    }
                });
                ready.wait();
                submitted_prefix(
                    &lists,
                    false,
                    Some(&mut |group: &[This]| {
                        groups += 1;
                        assert_eq!(group, &expected[..CUT], "{translators} translators");
                        assert!(!records[CUT].done());
                        sent.send(()).unwrap();
                    }),
                )
            });
            assert_eq!(groups, 1, "{translators} translators");
            assert_eq!(all, expected, "{translators} translators");
        }
    }

    /// vodka cfa5027: the first gap while a group can be sent, else the first
    /// pending one. The rule it took back stays behind the switch.
    #[test]
    fn a_submission_sleeps_on_its_first_gap_and_not_on_the_largest() {
        let [small, big, tail] = [10, 500, 20].map(job);
        let slots = [None, Some(small.clone()), Some(big.clone()), Some(tail.clone())];
        // In the order of the work: the largest first.
        let pending = [big.clone(), tail.clone(), small.clone()];
        let on = |next, can_send, first_gap| {
            let (target, gap) = sleep_target(&slots, next, can_send, &pending, first_gap);
            (Arc::as_ptr(target), gap)
        };
        assert_eq!(on(1, true, true), (Arc::as_ptr(&small), true));
        assert_eq!(on(3, true, true), (Arc::as_ptr(&tail), true));
        assert_eq!(on(1, false, true), (Arc::as_ptr(&big), false));
        // Past the end, or at a list not written down: the first pending one.
        assert_eq!(on(4, true, true), (Arc::as_ptr(&big), false));
        assert_eq!(on(0, true, true), (Arc::as_ptr(&big), false));
        big.translated.store(499, Release);
        assert_eq!(on(1, true, false), (Arc::as_ptr(&tail), false));
    }

    // From vodka v0.9.0's scheduler tests.
    #[test]
    fn translators_pick_first_and_a_submission_takes_the_smallest() {
        let [a, b, c, other] = [30, 5, 5, 1].map(job);
        let pending = [a.clone(), b.clone(), c.clone()];
        let queue = || VecDeque::from([other.clone(), a.clone(), c.clone(), b.clone()]);
        let mut ready = queue();
        // A translator is still free.
        assert!(claim_pending(&mut ready, &pending, true, 7, 8).is_none());
        assert_eq!(ready.len(), 4);
        let took = |ready: &mut VecDeque<_>, smallest| claim_pending(ready, &pending, smallest, 8, 8).unwrap();
        assert!(Arc::ptr_eq(&took(&mut ready, true), &b), "ties go to the first pending");
        assert!(Arc::ptr_eq(&took(&mut ready, true), &c));
        assert!(Arc::ptr_eq(&took(&mut ready, true), &a));
        assert!(claim_pending(&mut ready, &pending, true, 8, 8).is_none(), "never another submission's");
        assert!(Arc::ptr_eq(&ready[0], &other));
        // A running one does not hide the smallest that is queued.
        let mut ready = VecDeque::from([a.clone(), c.clone()]);
        b.translated.store(4, Release);
        assert!(Arc::ptr_eq(&took(&mut ready, true), &c));
        // No translator at all: the submission drains the queue itself.
        let mut ready = VecDeque::from([a.clone()]);
        assert!(claim_pending(&mut ready, &pending, true, 0, 0).is_some());
        // Off: the first pending one, at once.
        let mut ready = queue();
        assert!(Arc::ptr_eq(&claim_pending(&mut ready, &pending, false, 0, 8).unwrap(), &a));
    }

    // From vodka v0.9.0's scheduler tests.
    #[test]
    fn simultaneous_translator_and_smallest_steals_have_one_owner_each() {
        let jobs: Vec<_> = (1..=64).map(job).collect();
        let ready = std::sync::Mutex::new(VecDeque::from(jobs.clone()));
        let taken = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for steals in [true, false, true, false] {
                let (jobs, ready, taken) = (&jobs, &ready, &taken);
                scope.spawn(move || {
                    loop {
                        let mut queue = held(ready);
                        let got = if steals {
                            claim_pending(&mut queue, jobs, true, 1, 1)
                        } else {
                            queue.pop_front()
                        };
                        drop(queue);
                        let Some(got) = got else { break };
                        held(taken).push(Arc::as_ptr(&got) as usize);
                    }
                });
            }
        });
        let mut taken = taken.into_inner().unwrap();
        taken.sort_unstable();
        taken.dedup();
        assert_eq!(taken.len(), jobs.len());
    }

    /// `CMAC_THIN_SCHEDULER` (the review of the port, 2026-12-22): unset is
    /// the default, `cmac` is ours of 2026-12-20, and a word it does not know
    /// changes nothing and is said.
    #[test]
    fn the_scheduler_switch_names_whose_rules_run() {
        for unset in [None, Some(""), Some("  ")] {
            assert_eq!(rules_from(unset), (DEFAULT_RULES, true), "{unset:?}");
        }
        assert_eq!(rules_from(Some("vodka")), (Rules::Vodka, true));
        assert_eq!(rules_from(Some(" CMAC\r")), (Rules::Cmac, true));
        for unknown in ["0", "1", "off", "build2"] {
            assert_eq!(rules_from(Some(unknown)), (DEFAULT_RULES, false), "{unknown}");
        }
    }

    /// Test build 2's rule for the submitting thread (`CMAC_THIN_SCHEDULER=cmac`),
    /// beside the two of vodka's it must not be taken for: the smallest of the
    /// submission's queued lists, with every translator free (vodka's rule:
    /// none), and not the first in the order of the work (vodka's own switch
    /// off: in Play that is the largest).
    #[test]
    fn our_rule_of_december_20_takes_the_smallest_queued_whatever_the_translators_do() {
        let [a, b, c, other] = [30, 5, 7, 1].map(job);
        // In the order of the work as Play has it: the largest first.
        let pending = [a.clone(), c.clone(), b.clone()];
        let queue = || VecDeque::from([other.clone(), a.clone(), c.clone(), b.clone()]);
        assert!(claim_pending(&mut queue(), &pending, true, 0, 8).is_none(), "vodka's rule waits for a free translator");
        assert!(Arc::ptr_eq(&claim_pending(&mut queue(), &pending, false, 0, 8).unwrap(), &a), "vodka's switch off");
        let mut ready = queue();
        for expected in [&b, &c, &a] {
            assert!(Arc::ptr_eq(&claim_smallest_queued(&mut ready, &pending).unwrap(), expected));
        }
        assert!(claim_smallest_queued(&mut ready, &pending).is_none(), "never another submission's");
        assert!(ready.len() == 1 && Arc::ptr_eq(&ready[0], &other));
        // One a translator has is not in the queue: the smallest that is.
        let mut ready = VecDeque::from([a.clone(), c.clone()]);
        assert!(Arc::ptr_eq(&claim_smallest_queued(&mut ready, &pending).unwrap(), &c));
        // Of two alike the one nearer the queue's front, as test build 2's
        // `min_by_key` over the queue had it.
        let twin = job(7);
        let mut ready = VecDeque::from([twin.clone(), c.clone()]);
        assert!(Arc::ptr_eq(&claim_smallest_queued(&mut ready, &[c.clone(), twin.clone()]).unwrap(), &twin));
    }

    const OURS_IN_A_PROCESS: &str = "with_our_rules_a_submission_never_waits_for_a_translator_to_come";

    /// Run by the test below in a process of its own with
    /// `CMAC_THIN_SCHEDULER=cmac`; nothing without it. A translator is there,
    /// has no work and never comes for the queue: under vodka's rule the
    /// submitting thread leaves its queued lists to it, under ours of
    /// 2026-12-20 it takes them itself at once, and every single switch of
    /// vodka's rules is off.
    #[test]
    fn with_our_rules_a_submission_never_waits_for_a_translator_to_come() {
        if std::env::var("CMAC_THIN_SCHEDULER").as_deref() != Ok("cmac") {
            return;
        }
        assert_eq!(rules(), Rules::Cmac);
        assert!(!vodka() && !first_gap() && !steal_smallest() && !prefix_flush());
        assert!(!super::super::boost::donates() && super::super::boost::tail().is_none());
        assert!(!crate::list::thin_vodka_rules() && !crate::list::thin_prefix_flush());
        let _live = Counted::new(&LIVE_WORKERS);
        let backs: Vec<_> = (0..3).map(|_| closed_list()).collect();
        let records: Vec<_> = [30, 7, 5].into_iter().map(job).collect();
        for (rec, back) in records.iter().zip(&backs) {
            rec.back_ptr.store(list_ptr(back) as usize, Release);
            held(&rec.inner).scheduled = true;
        }
        let fronts: Vec<_> = records.iter().map(|rec| front_of(rec.clone())).collect();
        let lists: Vec<This> = fronts.iter().map(|f| list_ptr(f)).collect();
        held(&super::super::READY).queue.extend(records.iter().cloned());
        let all = std::thread::scope(|scope| {
            let records = &records;
            // These recordings have no calls to translate: one the submitting
            // thread took from the queue is ended for it.
            scope.spawn(move || {
                while !records.iter().all(|r| r.done()) {
                    let queue = held(&super::super::READY);
                    let taken: Vec<_> =
                        records.iter().filter(|r| !queue.queue.iter().any(|q| Arc::ptr_eq(q, r))).cloned().collect();
                    drop(queue);
                    taken.iter().filter(|r| !r.done()).for_each(|r| finish(r));
                    std::thread::yield_now();
                }
            });
            submitted(&lists, false)
        });
        assert_eq!(all, backs.iter().map(|b| list_ptr(b)).collect::<Vec<_>>());
        assert_eq!(ACTIVE_WORKERS.load(Acquire), 0, "no translator took one");
        println!("{OURS_RAN}");
    }

    /// What the test above says once it has run to its end under our rules.
    const OURS_RAN: &str = "ours of 2026-12-20: the submitting thread took its queued lists itself";

    /// `CMAC_THIN_SCHEDULER` is read once in a process, so the test above
    /// runs in one of its own. If the submitting thread waited there for the
    /// translator that never comes, this one says so after a minute.
    #[test]
    fn our_rules_of_december_20_come_back_with_one_switch() {
        let name = format!("list::thin::send::tests::{OURS_IN_A_PROCESS}");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name, "--test-threads", "1", "--nocapture"])
            .env("CMAC_THIN_SCHEDULER", "cmac")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let began = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            if began.elapsed() > std::time::Duration::from_secs(60) {
                let _ = child.kill();
                panic!("with CMAC_THIN_SCHEDULER=cmac a submission waited for a translator that never came");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let out = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed") && said.contains(OURS_RAN), "{said}");
    }
}
