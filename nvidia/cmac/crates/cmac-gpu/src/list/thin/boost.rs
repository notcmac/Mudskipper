//! The priority of the threads that translate, with
//! `CMAC_THIN_PRIORITY=demand` (what the launcher's Play sets): they run at
//! normal priority, and whoever is blocked on a list lifts the thread that has
//! it, also in the middle of a chunk and also while that thread is not running.
//! Before this the thread looked at that itself, between chunks: one the
//! system had taken off its processor could not.
//!
//! Ported 2026-12-22 from vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later,
//! efb4938), crates/larp-gpu/src/list/thin.rs: `WorkerSlot`, `OwnerGuard`,
//! `boost_owner`, `reserve_boost`, `demotion_due` (vodka's demand mode),
//! `priority_hold` (f7f5f00) and `TailBoost` (9dfe76a, on by default since
//! c4a8763). SPDX-License-Identifier: GPL-3.0-or-later.
//!
//! Nothing here changes what is translated, its order or what the card gets.

use super::{Mutex, OnceLock, Policy, READY, Recording, early, held};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};

/// `CMAC_THIN_DONATE` (on unless `0`; only with `CMAC_THIN_PRIORITY=demand`,
/// where vodka always does it): a thread blocked on a list raises the
/// translator that has it. `0`: the translator raises itself between chunks, as
/// test build 2 did, and the two switches below do nothing. Off with
/// `CMAC_THIN_SCHEDULER=cmac` ([`super::send::rules`]).
pub(super) fn donates() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    super::send::vodka()
        && super::priority_mode() == Policy::Demand
        && crate::perf_flags::env_bool(&ON, "CMAC_THIN_DONATE", "a blocked submission raises the translator it waits for")
}

/// `CMAC_THIN_PRIORITY_HOLD` (on unless `0`; vodka's
/// `LARP_THIN_PRIORITY_HOLD`): a raised translator is not lowered where that
/// only hurts. On a busy processor the system takes a thread off its core the
/// moment it is lowered, so:
/// - not between taking a recording and saying whose it is: a submission that
///   needs it could not raise the thread again, and would wait behind the
///   title's threads for it;
/// - not just before sleeping: the thread would be neither asleep nor at work,
///   and a submission would count and wake one too few;
/// - not while a list a submission waits for is queued ([`demotion_due`]).
///
/// It is lowered once it has other work in hand, where it can be raised again.
pub(super) fn holds() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_THIN_PRIORITY_HOLD", "a raised translator is lowered only with other work in hand")
}

/// `CMAC_THIN_TAIL_BOOST` (on unless `0`; vodka's `LARP_THIN_TAIL_BOOST`): the
/// one translator a submission has slept on for 5 ms goes one step higher.
pub(super) fn tail() -> Option<&'static TailBoost> {
    static ON: OnceLock<bool> = OnceLock::new();
    static TAIL: OnceLock<TailBoost> = OnceLock::new();
    (donates() && crate::perf_flags::env_bool(&ON, "CMAC_THIN_TAIL_BOOST", "one more step for the translator a submission slept on for 5 ms"))
        .then(|| TAIL.get_or_init(TailBoost::default))
}

/// Which translator has a recording: its slot and that slot's epoch in one word
/// (0: none).
pub(super) fn pack_owner(slot: usize, epoch: u64) -> u64 {
    if slot >= 255 { 0 } else { slot as u64 + 1 | epoch << 8 }
}

fn unpack_owner(packed: u64) -> Option<(usize, u64)> {
    let tag = (packed & 0xff) as usize;
    (tag != 0).then(|| (tag - 1, packed >> 8))
}

/// A handle of this thread that other threads can use; 0 if there is none.
fn duplicate_current_thread_handle() -> usize {
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentThread, THREAD_SET_INFORMATION};
    for (access, options) in [(THREAD_SET_INFORMATION, 0), (0, DUPLICATE_SAME_ACCESS)] {
        let mut handle: HANDLE = std::ptr::null_mut();
        // SAFETY: the pseudo handles are of this process and thread. The slot
        // owns the duplicate until its registration goes.
        let ok = unsafe {
            let process = GetCurrentProcess();
            DuplicateHandle(process, GetCurrentThread(), process, &raw mut handle, access, 0, options)
        };
        if ok != 0 {
            return handle as usize;
        }
    }
    0
}

fn set_level(handle: usize, is_self: bool, level: i32) -> bool {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority};
    let target: HANDLE = if handle != 0 {
        handle as HANDLE
    } else if is_self {
        // SAFETY: a pseudo handle, used at once on this thread.
        unsafe { GetCurrentThread() }
    } else {
        return false;
    };
    // SAFETY: this thread's pseudo handle or a live translator's (its slot is
    // locked, and only an unlocked slot closes it).
    unsafe { SetThreadPriority(target, level) != 0 }
}

fn set_priority(handle: usize, is_self: bool, above: bool) -> bool {
    use windows_sys::Win32::System::Threading::{THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_NORMAL};
    set_level(handle, is_self, if above { THREAD_PRIORITY_ABOVE_NORMAL } else { THREAD_PRIORITY_NORMAL })
}

/// Others raise a translator to it; only the translator itself comes back.
pub(super) fn set_tail_priority(handle: usize, raise: bool) -> bool {
    use windows_sys::Win32::System::Threading::{THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_HIGHEST};
    set_level(handle, !raise, if raise { THREAD_PRIORITY_HIGHEST } else { THREAD_PRIORITY_ABOVE_NORMAL })
}

struct Ctrl {
    handle: usize,
    boosted: bool,
    compiling: bool,
    tail: Option<TailPermit>,
}

/// A translator as those who may raise it see it. `epoch` is odd while it has a
/// recording: a raise names the one it means, and comes to nothing if the
/// translator is past it (both sides `SeqCst`: a translator that ends the
/// recording sees the raise, or the raise sees the end).
#[repr(align(64))]
pub(super) struct WorkerSlot {
    epoch: AtomicU64,
    boosted: AtomicBool,
    ctrl: Mutex<Ctrl>,
}

static SLOTS: [WorkerSlot; super::MOST_THREADS] = [const { WorkerSlot::new() }; super::MOST_THREADS];
/// Raised translators that run (one asleep has given its place up).
static BOOSTED: AtomicUsize = AtomicUsize::new(0);

/// How many translators may be raised now.
fn limit(blocked: bool) -> usize {
    super::stream::boost_limit(super::lanes() - 1, blocked)
}

impl WorkerSlot {
    const fn new() -> Self {
        Self {
            epoch: AtomicU64::new(0),
            boosted: AtomicBool::new(false),
            ctrl: Mutex::new(Ctrl { handle: 0, boosted: false, compiling: false, tail: None }),
        }
    }

    pub(super) fn is_boosted(&self) -> bool {
        self.boosted.load(SeqCst)
    }

    fn begin_recording(&self) -> u64 {
        self.epoch.fetch_add(1, SeqCst) + 1
    }

    fn end_recording(&self) {
        self.epoch.fetch_add(1, SeqCst);
    }

    fn boost_if_epoch(&self, epoch: u64, is_self: bool, blocked: bool) -> bool {
        self.boost_if_epoch_with(epoch, is_self, |handle, own, above| {
            reserve_boost(&BOOSTED, limit(blocked), || set_priority(handle, own, above))
        })
    }

    fn boost_if_epoch_with(&self, epoch: u64, is_self: bool, set: impl FnOnce(usize, bool, bool) -> bool) -> bool {
        if epoch & 1 == 0 || self.epoch.load(Acquire) != epoch || self.boosted.load(Acquire) {
            return false;
        }
        let mut ctrl = held(&self.ctrl);
        if ctrl.boosted || self.epoch.load(SeqCst) != epoch {
            return false;
        }
        // Said before the epoch is looked at again: a translator that ends the
        // recording after that sees it, and lowers itself once this lock goes.
        self.boosted.store(true, SeqCst);
        if self.epoch.load(SeqCst) != epoch || !set(ctrl.handle, is_self, true) {
            self.boosted.store(false, Release);
            return false;
        }
        ctrl.boosted = true;
        true
    }

    /// The translator is about to sleep: it keeps its raised priority, which
    /// costs nothing asleep, and gives up its place among the raised ones that
    /// run. Whether it had one ([`Self::woken`] takes it back). Between
    /// recordings: no new raise can begin, and one under way has been said
    /// already and is waited for at `ctrl`.
    fn sleeps_raised(&self, count: &AtomicUsize) -> bool {
        if !self.is_boosted() || !held(&self.ctrl).boosted {
            return false;
        }
        count.fetch_sub(1, AcqRel);
        true
    }

    /// Counted again without asking for room: it is raised and runs. With too
    /// many, the next chunk boundary lowers one ([`Self::demote_excess`]).
    fn woken(&self, count: &AtomicUsize) {
        count.fetch_add(1, AcqRel);
    }

    fn ensure_normal(&self) -> bool {
        self.ensure_normal_with(|handle, own, above| {
            let lowered = set_priority(handle, own, above);
            if lowered {
                BOOSTED.fetch_sub(1, AcqRel);
            }
            lowered
        })
    }

    fn demote_excess(&self, count: &AtomicUsize, limit: usize, set: impl FnMut(usize, bool, bool) -> bool) {
        // The place is given up first: a failed call still owns its raise.
        if count.fetch_update(AcqRel, Acquire, |n| (n > limit).then(|| n - 1)).is_ok() && !self.ensure_normal_with(set) {
            count.fetch_add(1, AcqRel);
        }
    }

    /// Back to normal, by the translator itself: whether it was raised and is
    /// not any more.
    fn ensure_normal_with(&self, mut set: impl FnMut(usize, bool, bool) -> bool) -> bool {
        if !self.is_boosted() {
            return false;
        }
        let mut ctrl = held(&self.ctrl);
        if !ctrl.boosted {
            self.boosted.store(false, Release);
            return false;
        }
        if !set(ctrl.handle, true, false) && !(ctrl.handle != 0 && set(0, true, false)) {
            // It stays noted for a later try. The thread goes to sleep all the
            // same, also if the system keeps refusing.
            drop(ctrl);
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!("deferred lists: a translator's priority could not be lowered"));
            return false;
        }
        // (The further step goes with it.)
        ctrl.tail = None;
        ctrl.boosted = false;
        self.boosted.store(false, Release);
        true
    }

    fn compiles_with(
        &self,
        set: impl FnMut(usize, bool) -> bool,
        normal: impl FnOnce() -> bool,
    ) -> Option<InlineCompile<'_>> {
        let mut ctrl = held(&self.ctrl);
        if ctrl.compiling {
            // One inside another: the outer one covers it.
            return None;
        }
        ctrl.compiling = true;
        let guard = InlineCompile(self);
        Self::lower_tail(ctrl, set, normal);
        Some(guard)
    }

    fn lower_tail(
        mut ctrl: std::sync::MutexGuard<'_, Ctrl>,
        mut set: impl FnMut(usize, bool) -> bool,
        normal: impl FnOnce() -> bool,
    ) {
        if ctrl.tail.is_none() {
            return;
        }
        // One step down keeps the ordinary raise and its place.
        if set(ctrl.handle, false) || set(0, false) {
            ctrl.tail = None;
            return;
        }
        drop(ctrl);
        // This one gives up the place and the further step itself.
        normal();
    }
}

fn reserve_boost(count: &AtomicUsize, limit: usize, apply: impl FnOnce() -> bool) -> bool {
    if count.fetch_update(AcqRel, Acquire, |n| (n < limit).then_some(n + 1)).is_err() {
        return false;
    }
    if apply() {
        return true;
    }
    count.fetch_sub(1, AcqRel);
    false
}

/// Whether a raised translator is to be lowered: nobody waits for what it has
/// and, with [`holds`], no list a submission waits for is queued either (it
/// takes that at its next chunk boundary and would be raised again at once).
fn demotion_due(required: bool, waiting: bool, hold: bool, urgent: impl FnOnce() -> bool) -> bool {
    !required && !waiting && !(hold && urgent())
}

/// Whether a blocked submission's list still waits for a translator.
fn urgent_queued() -> bool {
    early::submitting() && held(&READY).queue.iter().any(|r| r.required.load(Acquire))
}

/// Raises the translator that has `rec`, if one has. `blocked`: this thread is
/// about to sleep on it.
pub(super) fn raise_owner(rec: &Recording, blocked: bool) {
    if let Some((slot, epoch)) = unpack_owner(rec.owner.load(Acquire))
        && let Some(worker) = SLOTS.get(slot)
    {
        worker.boost_if_epoch(epoch, false, blocked);
    }
}

/// A translating thread's own side, for as long as the thread lives.
pub(super) struct Worker(&'static WorkerSlot);

impl Worker {
    /// This thread, the translator `slot`.
    pub(super) fn register(slot: usize) -> Self {
        let worker = &SLOTS[slot];
        let mut ctrl = held(&worker.ctrl);
        debug_assert_eq!(ctrl.handle, 0);
        ctrl.handle = duplicate_current_thread_handle();
        drop(ctrl);
        Worker(worker)
    }

    pub(super) fn raised(&self) -> bool {
        self.0.is_boosted()
    }

    /// Before it sleeps, with no lock held: whether it stays raised
    /// ([`Self::woken`] is then told when it has work again).
    pub(super) fn sleeps(&self) -> bool {
        if holds() {
            return self.0.sleeps_raised(&BOOSTED);
        }
        self.0.ensure_normal();
        false
    }

    pub(super) fn woken(&self) {
        self.0.woken(&BOOSTED);
    }

    /// Before it begins `rec`: without [`holds`], normal again unless `rec` is
    /// waited for.
    pub(super) fn takes(&self, rec: &Recording) {
        if !holds() && self.0.is_boosted() && !rec.required.load(Acquire) {
            self.0.ensure_normal();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // With the slot locked: no one can be about to use it.
        let handle = std::mem::take(&mut held(&self.0.ctrl).handle);
        if handle != 0 {
            // SAFETY: the one duplicate, taken from the slot.
            unsafe { windows_sys::Win32::Foundation::CloseHandle(handle as _) };
        }
    }
}

/// A recording while the translator `slot` has it.
pub(super) struct Owner<'a> {
    owner: &'a AtomicU64,
    worker: &'a WorkerSlot,
    token: u64,
    epoch: u64,
}

impl<'a> Owner<'a> {
    pub(super) fn begin(rec: &'a Recording, slot: usize) -> Self {
        let owner = Self::of(rec, &SLOTS, slot);
        if rec.required.load(Acquire) {
            owner.worker.boost_if_epoch(owner.epoch, true, false);
        }
        owner
    }

    fn of(rec: &'a Recording, slots: &'a [WorkerSlot], slot: usize) -> Self {
        let worker = &slots[slot];
        let epoch = worker.begin_recording();
        let token = pack_owner(slot, epoch);
        rec.owner.store(token, Release);
        Owner { owner: &rec.owner, worker, token, epoch }
    }

    /// Before each chunk: raised while somebody waits for the recording,
    /// lowered when nobody does, and lowered with too many raised.
    pub(super) fn at_chunk(&self, rec: &Recording) {
        let required = rec.required.load(Acquire);
        let waiting = rec.waiters.load(Acquire) != 0;
        if self.worker.is_boosted() {
            if demotion_due(required, waiting, holds(), urgent_queued) {
                self.worker.ensure_normal();
            } else {
                self.worker.demote_excess(&BOOSTED, limit(waiting), set_priority);
            }
        } else if (required || waiting) && self.worker.boost_if_epoch(self.epoch, true, waiting) {
            crate::rev3::add(super::Metric::Boosts, 1);
        }
    }
}

impl Drop for Owner<'_> {
    fn drop(&mut self) {
        // (Another translator may have it already.)
        let _ = self.owner.compare_exchange(self.token, 0, Release, Relaxed);
        self.worker.end_recording();
        if let Some(tail) = tail() {
            tail.finish(self.worker, self.token, set_tail_priority, || self.worker.ensure_normal());
        }
    }
}

/// One raised translator at a time may go one step higher, once a submission
/// has slept on the recording it has for a whole 5 ms. It comes back when the
/// recording ends, for a pipeline made on it, and when it is lowered.
#[derive(Default)]
pub(super) struct TailBoost {
    owner: Arc<AtomicU64>,
    grants: AtomicU64,
    writers: AtomicUsize,
}

/// The one step, with the translator that has it (under its slot's lock). Kept
/// through a failed call, so that a second translator never gets it as well.
struct TailPermit(Arc<AtomicU64>);

impl Drop for TailPermit {
    fn drop(&mut self) {
        self.0.store(0, Release);
    }
}

/// A rewrite of a global table: it may hold locks the raised translator needs
/// for its next draw, so no translator goes higher meanwhile.
pub(super) struct TailWriter<'a>(&'a TailBoost);

impl Drop for TailWriter<'_> {
    fn drop(&mut self) {
        self.0.writers.fetch_sub(1, Release);
    }
}

struct InlineCompile<'a>(&'a WorkerSlot);

impl Drop for InlineCompile<'_> {
    fn drop(&mut self) {
        held(&self.0.ctrl).compiling = false;
    }
}

/// Around a pipeline made on this thread: a translator is not one step higher
/// than the others while the driver compiles on it.
pub(crate) fn inline_compile() -> Option<impl Drop> {
    let worker = SLOTS.get(super::SHARD.get())?;
    tail()?;
    worker.compiles_with(set_tail_priority, || worker.ensure_normal())
}

impl TailBoost {
    /// How often it was given since the start.
    pub(super) fn grants(&self) -> u64 {
        self.grants.load(Relaxed)
    }

    pub(super) fn writer(&self) -> TailWriter<'_> {
        self.writers.fetch_add(1, SeqCst);
        TailWriter(self)
    }

    /// Whether a translator is at the higher step: a rewrite that begins now
    /// has to match it before it takes a lock. (With `writers` counted first,
    /// the rewrite keeps the step from being given, or sees that it was.)
    pub(super) fn writer_needs_highest(&self) -> bool {
        self.owner.load(SeqCst) != 0
    }

    /// A submission slept on `rec` for 5 ms, with `token` its owner before:
    /// whether that translator went one step higher. `prefix`: what the
    /// submission waited for may be a wait in the list instead of its end.
    pub(super) fn timed_out(&self, rec: &Recording, token: u64, prefix: bool) -> bool {
        self.timed_out_with(rec, token, prefix, &SLOTS, set_tail_priority)
    }

    fn timed_out_with(
        &self,
        rec: &Recording,
        token: u64,
        prefix: bool,
        slots: &[WorkerSlot],
        set: impl FnOnce(usize, bool) -> bool,
    ) -> bool {
        let Some((slot, epoch)) = unpack_owner(token) else { return false };
        let Some(worker) = slots.get(slot) else { return false };
        if epoch & 1 == 0
            || self.owner.load(Relaxed) != 0
            || self.writers.load(Relaxed) != 0
            || !rec.required.load(Acquire)
        {
            return false;
        }
        // (Never waits here for a translator to let go of its slot.)
        let Ok(mut ctrl) = worker.ctrl.try_lock() else { return false };
        if !ctrl.boosted
            || ctrl.compiling
            || ctrl.handle == 0
            || rec.owner.load(Acquire) != token
            || rec.done()
            || prefix && rec.cut.load(Acquire)
            || self.owner.compare_exchange(0, token, SeqCst, Relaxed).is_err()
        {
            return false;
        }
        // Said before the epoch is looked at, as in `boost_if_epoch_with`: the
        // translator is past the recording already, or sees this when it ends
        // it and takes the slot's lock before it goes on.
        if worker.epoch.load(SeqCst) != epoch || self.writers.load(SeqCst) != 0 || !set(ctrl.handle, true) {
            self.owner.store(0, Release);
            return false;
        }
        ctrl.tail = Some(TailPermit(self.owner.clone()));
        self.grants.fetch_add(1, Relaxed);
        true
    }

    /// The translator is done with the recording of `token`. It may have been
    /// lowered already; the step itself never counts as a place.
    fn finish(
        &self,
        worker: &WorkerSlot,
        token: u64,
        set: impl FnMut(usize, bool) -> bool,
        normal: impl FnOnce() -> bool,
    ) {
        if self.owner.load(SeqCst) != token {
            return;
        }
        let ctrl = held(&worker.ctrl);
        if self.owner.load(Acquire) != token {
            return;
        }
        WorkerSlot::lower_tail(ctrl, set, normal);
    }
}

// From vodka v0.9.0's scheduler tests.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_owner_that_ends_does_not_clear_the_next_one() {
        let slots = [WorkerSlot::new(), WorkerSlot::new()];
        let rec = Recording::new(0);
        let outgoing = Owner::of(&rec, &slots, 0);
        assert_eq!(rec.owner.load(Acquire), outgoing.token);
        let incoming = Owner::of(&rec, &slots, 1);
        let successor = incoming.token;
        drop(outgoing);
        assert_eq!(rec.owner.load(Acquire), successor);
        assert_eq!(slots[0].epoch.load(Acquire), 2);
        assert_eq!(slots[1].epoch.load(Acquire), 1);
        drop(incoming);
        assert_eq!(rec.owner.load(Acquire), 0);
        assert_eq!(slots[1].epoch.load(Acquire), 2);
        assert_eq!(pack_owner(255, 1), 0);
        assert_eq!(unpack_owner(pack_owner(254, 7)), Some((254, 7)));
        assert_eq!(unpack_owner(0), None);
    }

    fn tail_candidate(slots: &[WorkerSlot], index: usize) -> (Recording, u64) {
        let worker = &slots[index];
        held(&worker.ctrl).handle = 10 + index;
        let epoch = worker.begin_recording();
        assert!(worker.boost_if_epoch_with(epoch, false, |_, _, _| true));
        let rec = Recording::new(0);
        let token = pack_owner(index, epoch);
        rec.required.store(true, Release);
        rec.owner.store(token, Release);
        (rec, token)
    }

    #[test]
    fn a_timeout_needs_the_same_live_raised_translator_and_an_unfinished_gap() {
        let tail = TailBoost::default();
        let slots = [WorkerSlot::new()];
        let worker = &slots[0];
        let (rec, token) = tail_candidate(&slots, 0);
        let reject = |t| assert!(!tail.timed_out_with(&rec, t, true, &slots, |_, _| unreachable!()));
        reject(0);
        reject(pack_owner(0, 2));
        reject(pack_owner(1, 1));
        rec.required.store(false, Release);
        reject(token);
        rec.required.store(true, Release);
        rec.owner.store(0, Release);
        reject(token);
        rec.owner.store(token, Release);
        rec.done.store(true, Release);
        reject(token);
        rec.done.store(false, Release);
        rec.cut.store(true, Release);
        reject(token);
        rec.cut.store(false, Release);
        held(&worker.ctrl).handle = 0;
        reject(token);
        held(&worker.ctrl).handle = 10;
        {
            let _busy = held(&worker.ctrl);
            reject(token);
        }
        assert!(!tail.timed_out_with(&rec, token, false, &slots, |_, _| false));
        assert_eq!(tail.owner.load(Acquire), 0);
        assert_eq!(tail.grants(), 0);
        worker.end_recording();
        let next = worker.begin_recording();
        reject(token); // the old recording still names it
        assert_eq!(tail.owner.load(Acquire), 0);
        assert!(worker.ensure_normal_with(|_, _, _| true));
        let new_token = pack_owner(0, next);
        rec.owner.store(new_token, Release);
        reject(new_token); // not raised: nothing to go higher from
        worker.end_recording();
    }

    #[test]
    fn a_table_rewrite_blocks_new_steps_and_matches_one_there_is() {
        let tail = TailBoost::default();
        let slots = [WorkerSlot::new()];
        let (rec, token) = tail_candidate(&slots, 0);
        let writer = tail.writer();
        assert!(!tail.writer_needs_highest());
        assert!(!tail.timed_out_with(&rec, token, false, &slots, |_, _| unreachable!()));
        assert_eq!(tail.owner.load(Acquire), 0);
        drop(writer);
        assert!(tail.timed_out_with(&rec, token, false, &slots, |_, up| up));
        assert_eq!(tail.grants(), 1);
        let writer = tail.writer();
        assert!(tail.writer_needs_highest());
        slots[0].end_recording();
        tail.finish(&slots[0], token, |_, up| !up, || unreachable!());
        assert!(!tail.writer_needs_highest());
        let next = pack_owner(0, slots[0].begin_recording());
        rec.owner.store(next, Release);
        assert!(!tail.timed_out_with(&rec, next, false, &slots, |_, _| unreachable!()));
        drop(writer);
        assert_eq!(tail.writers.load(Acquire), 0);
        assert_eq!(tail.owner.load(Acquire), 0);
        slots[0].end_recording();
    }

    #[test]
    fn the_step_is_one_translators_and_does_not_follow_a_successor_or_undo_a_lowering() {
        let tail = TailBoost::default();
        let slots = [WorkerSlot::new(), WorkerSlot::new()];
        let candidates = [tail_candidate(&slots, 0), tail_candidate(&slots, 1)];
        let gate = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let (gate, tail, workers) = (&gate, &tail, &slots[..]);
            for (rec, token) in &candidates {
                scope.spawn(move || {
                    gate.wait();
                    tail.timed_out_with(rec, *token, false, workers, |handle, raise| {
                        assert!(raise);
                        assert_eq!(handle, 10 + unpack_owner(*token).unwrap().0);
                        true
                    });
                });
            }
        });
        let winner = tail.owner.load(Acquire);
        let (index, _) = unpack_owner(winner).unwrap();
        let other = 1 - index;
        assert_eq!(tail.grants(), 1);
        assert!(!tail.timed_out_with(&candidates[index].0, winner, false, &slots, |_, _| unreachable!()));
        slots[index].end_recording();
        let mut attempts = Vec::new();
        tail.finish(
            &slots[index],
            winner,
            |handle, raise| {
                assert!(!raise);
                attempts.push(handle);
                handle == 0
            },
            || unreachable!(),
        );
        assert_eq!(attempts, [10 + index, 0]);
        assert!(slots[index].is_boosted(), "the ordinary raise stays");
        assert_eq!(tail.owner.load(Acquire), 0);
        let (rec, token) = &candidates[other];
        assert!(tail.timed_out_with(rec, *token, false, &slots, |_, raise| raise));
        assert_eq!(tail.owner.load(Acquire), *token);
        tail.finish(&slots[index], winner, |_, _| unreachable!(), || unreachable!());
        assert!(slots[other].ensure_normal_with(|_, _, above| !above));
        slots[other].end_recording();
        tail.finish(&slots[other], *token, |_, _| unreachable!(), || unreachable!());
        assert_eq!(tail.owner.load(Acquire), 0);
        assert!(!slots[other].is_boosted());
    }

    #[test]
    fn a_pipeline_made_on_a_translator_drops_the_step_and_blocks_it_until_made() {
        let tail = TailBoost::default();
        let slots = [WorkerSlot::new()];
        let worker = &slots[0];
        let (rec, token) = tail_candidate(&slots, 0);
        let raise = || tail.timed_out_with(&rec, token, false, &slots, |_, up| up);
        {
            let _guard = worker.compiles_with(|_, _| unreachable!(), || unreachable!()).unwrap();
            assert!(!raise());
        }
        assert!(raise());
        {
            let _guard = worker
                .compiles_with(
                    |handle, up| {
                        assert_eq!((handle, up), (10, false));
                        true
                    },
                    || unreachable!(),
                )
                .unwrap();
            assert!(worker.is_boosted());
            assert!(!tail.writer_needs_highest());
            assert!(worker.compiles_with(|_, _| unreachable!(), || unreachable!()).is_none());
            assert!(!raise());
        }
        assert!(raise());
        worker.end_recording();
        tail.finish(worker, token, |_, up| !up, || unreachable!());
        assert!(!tail.writer_needs_highest());
    }

    #[test]
    fn a_lowering_for_the_streaming_gives_the_step_back_before_the_recording_ends() {
        let tail = TailBoost::default();
        let slots = [WorkerSlot::new(), WorkerSlot::new()];
        let (rec, token) = tail_candidate(&slots, 0);
        let (next, other) = tail_candidate(&slots, 1);
        let count = AtomicUsize::new(2);
        assert!(tail.timed_out_with(&rec, token, false, &slots, |_, up| up));
        slots[0].demote_excess(&count, 1, |_, _, _| false);
        assert!(tail.writer_needs_highest());
        assert_eq!(count.load(Acquire), 2);
        slots[0].demote_excess(&count, 1, |_, _, above| !above);
        assert!(!tail.writer_needs_highest());
        assert_eq!(count.load(Acquire), 1);
        assert!(!slots[0].is_boosted());
        assert!(tail.timed_out_with(&next, other, false, &slots, |_, up| up));
        slots[0].end_recording();
        tail.finish(&slots[0], token, |_, _| unreachable!(), || unreachable!());
        assert_eq!(tail.owner.load(Acquire), other);
        slots[1].end_recording();
        tail.finish(&slots[1], other, |_, up| !up, || unreachable!());
    }

    #[test]
    fn the_end_waits_out_a_step_under_way_and_reports_failed_lowerings() {
        use std::sync::mpsc;
        use std::time::Duration;
        for (succeeds, restored) in [(true, true), (true, false), (false, false)] {
            let tail = TailBoost::default();
            let slots = [WorkerSlot::new()];
            let (rec, token) = tail_candidate(&slots, 0);
            let (entered, started) = mpsc::channel();
            let (resume, paused) = mpsc::channel();
            let limit = Duration::from_secs(5);
            std::thread::scope(|scope| {
                let raise = move |handle, up| {
                    assert_eq!((handle, up), (10, true));
                    entered.send(()).unwrap();
                    paused.recv_timeout(limit).unwrap();
                    succeeds
                };
                let request = scope.spawn(|| tail.timed_out_with(&rec, token, false, &slots, raise));
                started.recv_timeout(limit).unwrap();
                let writer = tail.writer();
                assert!(tail.writer_needs_highest(), "a raise in the system already counts");
                slots[0].end_recording();
                let finish = scope.spawn(|| {
                    tail.finish(&slots[0], token, |_, _| false, || {
                        assert!(succeeds);
                        slots[0].ensure_normal_with(|_, _, _| restored)
                    });
                });
                resume.send(()).unwrap();
                assert_eq!(request.join().unwrap(), succeeds);
                finish.join().unwrap();
                drop(writer);
            });
            assert_eq!(tail.owner.load(Acquire), if succeeds && !restored { token } else { 0 });
            assert_eq!(tail.grants(), u64::from(succeeds));
            assert_eq!(slots[0].is_boosted(), !restored || !succeeds);
            if succeeds && !restored {
                // A later recording has another epoch, but the slot still owns
                // the step it could not give back.
                slots[0].begin_recording();
                assert!(slots[0].ensure_normal_with(|_, _, above| !above));
                assert!(!tail.writer_needs_highest());
                slots[0].end_recording();
            }
        }
    }

    #[test]
    fn a_raise_takes_the_recording_it_names_and_is_taken_back_cleanly() {
        use std::sync::atomic::AtomicI32;
        let slot = WorkerSlot::new();
        held(&slot.ctrl).handle = 0x1234;
        let level = AtomicI32::new(0);
        let calls = AtomicU64::new(0);
        let set = |handle: usize, is_self: bool, above: bool| {
            if handle == 0 && !is_self {
                return false;
            }
            calls.fetch_add(1, Relaxed);
            level.store(i32::from(above), Relaxed);
            true
        };
        // Between recordings: refused.
        assert!(!slot.boost_if_epoch_with(0, false, set));
        assert!(!slot.is_boosted());
        assert_eq!(calls.load(Relaxed), 0);
        // With one: once.
        let first = slot.begin_recording();
        assert_eq!(first, 1);
        assert!(slot.boost_if_epoch_with(first, false, set));
        assert!(slot.is_boosted());
        assert_eq!((level.load(Relaxed), calls.load(Relaxed)), (1, 1));
        assert!(!slot.boost_if_epoch_with(first, true, set));
        assert_eq!(calls.load(Relaxed), 1);
        slot.end_recording();
        assert!(slot.ensure_normal_with(set));
        assert!(!slot.is_boosted());
        assert_eq!((level.load(Relaxed), calls.load(Relaxed)), (0, 2));
        assert!(!slot.ensure_normal_with(set));
        assert_eq!(calls.load(Relaxed), 2);
        // The next one: a raise meant for the first does nothing.
        let next = slot.begin_recording();
        assert_eq!(next, 3);
        assert!(!slot.boost_if_epoch_with(first, false, set));
        assert!(!slot.is_boosted());
        assert_eq!(calls.load(Relaxed), 2);
        // Without a handle others cannot raise it, but it can itself.
        held(&slot.ctrl).handle = 0;
        assert!(!slot.boost_if_epoch_with(next, false, set));
        assert!(!slot.is_boosted());
        assert!(slot.boost_if_epoch_with(next, true, set));
        assert!(slot.is_boosted());
        slot.end_recording();
        assert!(slot.ensure_normal_with(set));
        assert_eq!(level.load(Relaxed), 0);
    }

    #[test]
    fn a_failed_lowering_is_tried_twice_at_most_and_again_later() {
        for handle in [0, 0x1234] {
            let slot = WorkerSlot::new();
            held(&slot.ctrl).handle = handle;
            let epoch = slot.begin_recording();
            assert!(slot.boost_if_epoch_with(epoch, true, |_, _, _| true));
            slot.end_recording();
            let mut calls = Vec::new();
            assert!(!slot.ensure_normal_with(|handle, is_self, above| {
                calls.push((handle, is_self, above));
                false
            }));
            if handle == 0 {
                assert_eq!(calls, [(0, true, false)]);
            } else {
                assert_eq!(calls, [(handle, true, false), (0, true, false)]);
            }
            assert!(slot.is_boosted());
            assert!(held(&slot.ctrl).boosted);
            assert!(slot.ensure_normal_with(|handle, _, _| handle == 0));
            assert!(!slot.is_boosted());
            assert!(!held(&slot.ctrl).boosted);
        }
    }

    #[test]
    fn a_translator_never_stays_raised_when_a_raise_races_its_end() {
        use std::sync::atomic::AtomicI32;
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Release);
            }
        }
        let slot = WorkerSlot::new();
        held(&slot.ctrl).handle = 0x5678;
        let level = AtomicI32::new(0);
        let set = |_: usize, _: bool, above: bool| {
            level.store(i32::from(above), Release);
            true
        };
        let owner = AtomicU64::new(0);
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(Acquire) {
                    if let Some((_, epoch)) = unpack_owner(owner.load(Acquire)) {
                        slot.boost_if_epoch_with(epoch, false, set);
                    }
                    std::hint::spin_loop();
                }
            });
            // Before the scope waits for the thread, also on a failed assertion.
            let stop = Stop(&done);
            for _ in 0..4_000 {
                let epoch = slot.begin_recording();
                owner.store(pack_owner(0, epoch), Release);
                std::hint::spin_loop();
                owner.store(0, Release);
                slot.end_recording();
                slot.ensure_normal_with(set);
                // (A late raise can say so for a moment before it sees the
                // epoch: only what the lock covers counts.)
                let ctrl = held(&slot.ctrl);
                assert!(!ctrl.boosted);
                assert_eq!(level.load(Acquire), 0);
            }
            drop(stop);
        });
        assert!(!slot.is_boosted());
        assert_eq!(level.load(Acquire), 0);
    }

    #[test]
    fn a_translator_is_lowered_only_with_nothing_waited_for_in_hand_or_queued() {
        for hold in [false, true] {
            for urgent in [false, true] {
                // Waited for: never, and the queue is not looked at.
                assert!(!demotion_due(true, false, hold, || unreachable!()));
                assert!(!demotion_due(false, true, hold, || unreachable!()));
                assert_eq!(demotion_due(false, false, hold, || urgent), !(hold && urgent));
            }
        }
        assert!(demotion_due(false, false, false, || unreachable!()));
    }

    #[test]
    fn a_translator_sleeps_and_wakes_raised_without_a_call_or_a_place() {
        let slot = WorkerSlot::new();
        let count = AtomicUsize::new(0);
        assert!(!slot.sleeps_raised(&count), "at normal priority it has no place to give up");
        assert_eq!(count.load(Relaxed), 0);
        let epoch = slot.begin_recording();
        assert!(slot.boost_if_epoch_with(epoch, true, |_, _, _| reserve_boost(&count, 1, || true)));
        slot.end_recording();
        assert_eq!(count.load(Relaxed), 1);
        assert!(slot.sleeps_raised(&count));
        // Asleep it is still raised, and the one place is another's to take.
        assert!(slot.is_boosted());
        assert!(reserve_boost(&count, 1, || true));
        assert!(!reserve_boost(&count, 1, || unreachable!()));
        assert!(!reserve_boost(&count, 2, || false));
        // Awake with the limit met: one too many, until a chunk boundary lowers
        // exactly one.
        slot.woken(&count);
        assert_eq!(count.load(Relaxed), 2);
        let mut lowered = 0;
        for _ in 0..2 {
            slot.demote_excess(&count, 1, |_, _, above| {
                assert!(!above);
                lowered += 1;
                true
            });
        }
        assert_eq!((lowered, count.load(Relaxed), slot.is_boosted()), (1, 1, false));
        assert!(!slot.sleeps_raised(&count));
    }

    #[test]
    fn a_translator_waits_for_a_raise_under_way_before_it_sleeps() {
        let slot = WorkerSlot::new();
        let count = AtomicUsize::new(0);
        let epoch = slot.begin_recording();
        let (inside, entered) = std::sync::mpsc::channel();
        let (go, proceed) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let (slot, count) = (&slot, &count);
            scope.spawn(move || {
                assert!(slot.boost_if_epoch_with(epoch, false, |_, _, _| {
                    inside.send(()).unwrap();
                    proceed.recv().unwrap();
                    reserve_boost(count, 1, || true)
                }));
            });
            entered.recv().unwrap();
            // The raise is past its look at the epoch; the recording ends now.
            slot.end_recording();
            let sleeper = scope.spawn(move || slot.sleeps_raised(count));
            go.send(()).unwrap();
            assert!(sleeper.join().unwrap(), "the late raise is seen");
        });
        assert_eq!(count.load(Relaxed), 0);
        assert!(slot.is_boosted());
        assert!(!slot.boost_if_epoch_with(epoch, false, |_, _, _| unreachable!()));
    }

    /// The real calls, on this process's own threads: a translator that is not
    /// running is raised by another thread, stays raised asleep, and comes back
    /// to normal by itself.
    #[test]
    fn another_thread_raises_a_registered_translator_for_real() {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
        let slot: &'static WorkerSlot = Box::leak(Box::new(WorkerSlot::new()));
        let (tell, told) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            // SAFETY: a query of this thread.
            let level = || unsafe { GetThreadPriority(GetCurrentThread()) };
            held(&slot.ctrl).handle = duplicate_current_thread_handle();
            let registered = Worker(slot);
            assert_ne!(held(&slot.ctrl).handle, 0);
            let epoch = slot.begin_recording();
            tell.send(epoch).unwrap();
            wait.recv().unwrap();
            assert_eq!(level(), 1);
            slot.end_recording();
            assert!(slot.ensure_normal_with(set_priority));
            assert_eq!(level(), 0);
            drop(registered);
            assert_eq!(held(&slot.ctrl).handle, 0);
        });
        let epoch = told.recv().unwrap();
        assert!(slot.boost_if_epoch_with(epoch, false, set_priority));
        go.send(()).unwrap();
        worker.join().unwrap();
    }
}
