//! Submissions prepared and sent by a thread of ours, in order, instead of by
//! the thread of the title that submits them (`MUD_ASYNC_SUBMIT=1`).
//!
//! The idea and the argument are fxceless/victory-fork's, commit f85101b6
//! (GPL-3.0-or-later, as this): a profile had the title's render thread inside
//! `queue::execute` for 202 of 292 ms of a frame while its recording threads
//! and the card stood idle, and the title does nothing with the result of that
//! work: it only has to be done before the lists run, in order. (Here, at
//! 77-79 ms a frame: 58 ms of it in the submit calls, the card idle for 37 ms
//! behind them.) What differs from that commit: one line for all queues, kept
//! in the order of the title's calls; the present stands in it too; nobody but
//! our thread runs what is in it.
//!
//! With the switch a submission's lists are taken from the title's lists (as
//! they are for every flight, `crate::list::detach`) and put in the [`Lane`],
//! with what they wait for, the queues' fence waits and signals, and the
//! presents. [`Lane::serve`], on a thread of ours, takes from it whatever is
//! free to run, the oldest first; within a queue the order is the title's,
//! always. What tells the title that work is done (fence values,
//! bottom-of-pipe writes) is told by the flights as before, when the card has
//! run them: later than the title's call by more than before, never earlier.
//!
//! What the title may do between its submit call and the moment our thread
//! prepares the lists, and why that is all right:
//!
//! - Reset or release the lists and allocators: their host sides, upload
//!   memory and draw state were taken out of them.
//! - Write upload memory, descriptors, constants for later lists: those of
//!   lists submitted are the card's to read until a fence behind them is
//!   reached, on the console as here; no fence behind them is reached before
//!   the lists have run ([`signal`] goes into the line behind them).
//! - Signal, wait, present on the queue: in the line behind them.
//! - Write a fence or a value in memory by the CPU: at once; our thread looks
//!   at what it stands at again ([`wake`], and every millisecond).
//! - Map pages (`CopyPageMappingsBatchX`): at once, as before, where the lists
//!   on the card may be reading them too; the bytes of uploads were read when
//!   the lists were recorded.
//! - Ask for something that has to see earlier submissions done (a read-back,
//!   a fence waited for without an event): [`drain`] first.
//! - Release a texture or a view's memory: what is retired waits for what is
//!   in the line too ([`queued`]).
//!
//! The line is bounded: a present returns when it was sent itself (by
//! default since 2026-12-11; the one before it with `MUD_SUBMIT_FRAMES=1`,
//! [`frames_most`]), and a submission when at most [`runs_most`] are in the
//! line.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use super::This;

mod early;
mod oncpu;

/// One thing in the line: what it stands at, if it does, and what it does.
pub(super) trait Work: Send {
    /// What has to be met before it goes.
    type Ask;
    fn ask(&self) -> Option<Self::Ask>;
    fn met(ask: &Self::Ask) -> bool;
    /// Whether it is a present: everything before it goes first, met or not.
    fn shows(&self) -> bool;
    /// Whether it is a submission.
    fn runs(&self) -> bool;
    /// Whether it stands for other work, which takes its place in the line
    /// once it is free to go ([`Work::unfold`]).
    fn folded(&self) -> bool {
        false
    }
    fn unfold(self) -> Vec<Self>
    where
        Self: Sized,
    {
        vec![self]
    }
    /// Told just before [`Work::unfold`], with the line's lock not held: what
    /// this stands for is let go of by whoever looks at it ahead of its turn
    /// (`crate::host::prep`), which may take until that is done.
    fn before_unfold(&self) {}
    /// Waits until a folded one is free to go.
    fn settle(_: &Self::Ask) {}
    /// Takes `next`, what its queue was given behind it, along to be done with
    /// it; or gives it back. Whether it is a submission that was taken.
    fn take_along(&mut self, next: Self) -> Result<bool, Self>
    where
        Self: Sized,
    {
        Err(next)
    }
    /// Taking along behind a submission ended before [`Work::take_along`]
    /// was asked: its queue had nothing more in the line (`untranslated`
    /// false), or what came next was lists still being translated.
    fn along_ended(_untranslated: bool) {}
    /// Whether this, refused by [`Work::take_along`], is a wait that work of
    /// another queue already in the line may meet ([`Work::meets`]): the
    /// line then looks for it ([`Lane::borrow_plan`]).
    fn borrows(&self) -> bool {
        false
    }
    /// Whether this submission, done before the wait `wait`, meets it.
    fn meets(&self, _wait: &Self) -> bool {
        false
    }
    /// Whether the other queue's entries up to the one that meets a refused
    /// wait are taken along before it (`MUD_JOIN_BORROW`); without it
    /// the line only says what it found ([`Work::borrow_seen`]).
    fn borrow_on() -> bool {
        false
    }
    /// A wait of `queue` ended a taking along; `writer`: the other queue
    /// whose `count`-th entry in the line meets it, if one does.
    fn borrow_seen(_queue: usize, _wait: &Self, _writer: Option<(usize, usize)>) {}
    /// [`Work::take_along`] is asked for another queue's entries
    /// (`on`), or no longer: what it refuses meanwhile is not what ended
    /// the taking along.
    fn borrowing(_on: bool) {}
    /// What came of taking another queue's entries along for a refused wait:
    /// whether the wait was taken after them.
    fn borrow_done(_taken: bool) {}
    /// Whether, once the queue a taking along takes from has nothing more
    /// in the line, the oldest first entry of another queue that is free to
    /// run (not a present) is taken along, and the taking goes on with that
    /// queue (`MUD_JOIN_QUEUES`): what the line would do next anyway, in the
    /// same pass ([`Lane::other_head`]).
    fn join_queues() -> bool {
        false
    }
    /// A taking along went on with another queue's entry.
    fn queue_joined() {}
    /// Does it. `forced`: its wait was not met.
    fn go(self, forced: bool);
    /// Renderer port #7 (`crate::port_journal`, from renderer patch #4): a mark taken when an entry is
    /// put in the line (by the thread that puts it, before the line's lock):
    /// the round of the heaps' records begun after that. 0: none.
    fn mark_now() -> u64 {
        0
    }
    /// A mark taken when a wait goes or is taken along (on our thread): a
    /// round that begins after.
    fn mark_later() -> u64 {
        0
    }
    /// Whether what its queue has behind this wait may have been written
    /// only just before the wait was met (by the CPU, which writes, then
    /// meets the wait): it was met in memory. A wait met by a bottom-of-pipe
    /// write of a flight or of the submission it is taken along with is the
    /// card's order, not the CPU's.
    fn raises(&self) -> bool {
        true
    }
    /// Told just before [`Work::go`] of a submission: the highest mark of
    /// what it is made of and of the waits its queue went past.
    fn marked(&mut self, _mark: u64) {}
    /// R2 submission prep: called when `queue` passes a wait that may have
    /// been met by the CPU in memory (`raises() == true`), bumping that
    /// queue's wait floor so earlier submit-time asks on `queue` are re-asked.
    fn prep_wait_passed(_queue: usize) {}
    /// What the line stands at while this is the first entry of its queue
    /// and nothing is free to run, for [`STOOD`]: one of the `STOOD_*`
    /// numbers.
    fn stands(&self) -> usize {
        STOOD_OTHER
    }
    /// `MUD_PRESENT_EARLY`'s guard (2026-12-14), of a present: whether the
    /// title may be let go before it is sent, as far as the console's flip
    /// rule goes (our card has run the frame before); `None`: not known.
    fn early_safe(&self) -> Option<bool> {
        Some(true)
    }
}

/// Since the last frame-rate line: microseconds our thread stood with
/// nothing to do, by what the queues' first entries stood at, the lowest
/// number of theirs (nothing in the line: the title had not submitted). The
/// card's line (`crate::host`) counts all of it as the title not having
/// submitted; this says how much of it was the translation of lists.
static STOOD: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
const STOOD_EMPTY: usize = 0;
const STOOD_LISTS: usize = 1;
const STOOD_FENCE: usize = 2;
const STOOD_VALUE: usize = 3;
const STOOD_OTHER: usize = 4;

/// So far, not emptied at the frame-rate line (for each frame's line of the
/// recording, `crate::overlay::record`), in microseconds: what [`STOOD`]
/// counts, by its numbers; then what our thread worked (`STATS[BUSY]`), what
/// threads of the title waited for drains (`STATS[DRAINING]`), and what our
/// thread spent choosing the next entry and taking others along with it
/// ([`Lane::step`] before [`Work::go`]; any wait for a value it met there in).
static SO_FAR: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
const SO_FAR_WORKED: usize = 5;
const SO_FAR_DRAINED: usize = 6;
const SO_FAR_CHOOSING: usize = 7;

/// [`SO_FAR`]: microseconds our thread stood at nothing (empty), lists
/// being translated, a fence, a value in memory, something else; worked;
/// the title waited for drains; our thread chose and took along.
pub(super) fn so_far() -> [u64; 8] {
    SO_FAR.each_ref().map(|v| v.load(Relaxed))
}

/// [`SO_FAR`]'s choosing: from `since` until now.
fn chose(since: Instant) {
    let took = since.elapsed();
    SO_FAR[SO_FAR_CHOOSING].fetch_add(took.as_micros() as u64, Relaxed);
    CHOOSING[CHOOSE_ALL].fetch_add(took.as_nanos() as u64, Relaxed);
}

/// The choosing ([`Lane::step`] before [`Work::go`]) by part since the last
/// frame-rate line, in nanoseconds (2026-12-11, for the line thread's
/// split): the queues' first entries looked at, entries unfolded (and their
/// early work let go), entries taken along (their checks), the marks and
/// floors of what goes, and all of it.
static CHOOSING: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
const CHOOSE_HEADS: usize = 0;
const CHOOSE_UNFOLD: usize = 1;
const CHOOSE_ALONG: usize = 2;
const CHOOSE_MARKS: usize = 3;
const CHOOSE_ALL: usize = 4;

/// Adds the time since `since` to [`CHOOSING`]'s part `part`.
fn choosing_part(part: usize, since: Instant) {
    CHOOSING[part].fetch_add(since.elapsed().as_nanos() as u64, Relaxed);
}

struct Entry<W> {
    number: u64,
    queue: usize,
    what: W,
    /// [`Work::mark_now`] when it was put in the line.
    mark: u64,
}

struct State<W> {
    /// In the order of the title's calls, whatever queue they were made on.
    items: VecDeque<Entry<W>>,
    /// The number the next entry gets.
    next: u64,
    /// The queue whose entry is being done now (it is no longer in `items`;
    /// what that queue is given stays behind it all the same).
    running: Option<usize>,
    /// Times a look at the line was asked for, and the last of them that a
    /// whole look has followed.
    asked: u64,
    served: u64,
    /// Presents and submissions in the line or being done.
    presents: usize,
    runs: usize,
    /// Per queue, the highest [`Work::mark_later`] of the waits it went past:
    /// what is behind a wait may have been written only before the wait was
    /// met, not before it was put in the line.
    floors: Vec<(usize, u64)>,
    /// Presents (their numbers) whose title thread was let go before they
    /// were sent (`MUD_PRESENT_EARLY`, [`Lane::wait_presents_early`]), and
    /// when: the time until each is sent is what the title gained.
    early: VecDeque<(u64, Instant)>,
}

impl<W> State<W> {
    fn floor(&self, queue: usize) -> u64 {
        self.floors.iter().find(|f| f.0 == queue).map_or(0, |f| f.1)
    }

    fn raise(&mut self, queue: usize, mark: u64) {
        match self.floors.iter_mut().find(|f| f.0 == queue) {
            Some(f) => f.1 = f.1.max(mark),
            None => self.floors.push((queue, mark)),
        }
    }
}

/// See the module's text.
pub(super) struct Lane<W: Work> {
    state: Mutex<State<W>>,
    /// Something to look at.
    work: Condvar,
    /// Something was done, or a look at the line ended.
    moved: Condvar,
}

impl<W: Work> Lane<W> {
    pub(super) const fn new() -> Self {
        Lane {
            state: Mutex::new(State {
                items: VecDeque::new(),
                next: 0,
                running: None,
                asked: 0,
                served: 0,
                presents: 0,
                runs: 0,
                floors: Vec::new(),
                early: VecDeque::new(),
            }),
            work: Condvar::new(),
            moved: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State<W>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn put(state: &mut State<W>, queue: usize, what: W, mark: u64) {
        state.presents += usize::from(what.shows());
        state.runs += usize::from(what.runs());
        let number = state.next;
        state.next += 1;
        state.items.push_back(Entry { number, queue, what, mark });
    }

    /// Whether `queue` currently has a wait (fence or memory value) queued in
    /// the line ahead of a newly arriving submission.
    pub(super) fn has_wait(&self, queue: usize) -> bool {
        self.lock()
            .items
            .iter()
            .any(|e| e.queue == queue && e.what.ask().is_some() && !e.what.folded())
    }

    /// Adds to the end of the line, and has it looked at.
    pub(super) fn push(&self, queue: usize, what: impl IntoIterator<Item = W>) {
        let what: Vec<W> = what.into_iter().collect();
        let mark = if what.iter().any(W::runs) { W::mark_now() } else { 0 };
        let mut state = self.lock();
        for what in what {
            Self::put(&mut state, queue, what, mark);
        }
        state.asked += 1;
        drop(state);
        self.work.notify_one();
    }

    /// Adds `what` if `queue` has anything in the line or being done (or
    /// `always`); else does `now`, with nothing of the queue's able to come
    /// in between.
    pub(super) fn push_behind(&self, queue: usize, always: bool, what: W, now: impl FnOnce()) {
        let mut state = self.lock();
        if always || state.running == Some(queue) || state.items.iter().any(|e| e.queue == queue) {
            Self::put(&mut state, queue, what, 0);
        } else {
            now();
        }
        state.asked += 1;
        drop(state);
        self.work.notify_one();
    }

    /// Has the line looked at: something an entry stands at may have moved.
    pub(super) fn wake(&self) {
        let mut state = self.lock();
        if state.items.is_empty() {
            return;
        }
        state.asked += 1;
        drop(state);
        self.work.notify_one();
    }

    /// Waits until everything in the line that is free to run has been done
    /// (what comes in after this call may not be).
    pub(super) fn drain(&self) {
        let folded: Vec<W::Ask> =
            self.lock().items.iter().filter(|e| e.what.folded()).filter_map(|e| e.what.ask()).collect();
        folded.iter().for_each(W::settle);
        let mut state = self.lock();
        if state.items.is_empty() && state.running.is_none() {
            return;
        }
        state.asked += 1;
        let ticket = state.asked;
        self.work.notify_one();
        while state.served < ticket {
            state = self.moved.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Waits until at most `most` presents are in the line.
    pub(super) fn wait_presents(&self, most: usize) {
        let mut state = self.lock();
        while state.presents > most {
            state = self.moved.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// [`Lane::wait_presents`], but returns once the one present over `most`
    /// is near being sent (`MUD_PRESENT_EARLY`, C1 of the CPU sweep): the
    /// line has begun the last submission before it, or what is left before
    /// it is at most `budget_us` of work at `per_run_us` a submission (0: not
    /// measured yet, only the first), and nothing before it stands at a wait
    /// not met. The title's restart after its present then overlaps the
    /// line's last work; what it gives the line next goes behind, in order.
    /// Whether it returned early.
    pub(super) fn wait_presents_early(&self, most: usize, budget_us: u64, per_run_us: impl Fn() -> u64) -> bool {
        let mut state = self.lock();
        // (`early::guard`: counted once a present.)
        let (mut held, mut older) = (false, false);
        let let_go = loop {
            if state.presents <= most {
                break false;
            }
            if state.presents == most + 1 {
                let Some(at) = state.items.iter().position(|e| e.what.shows()) else {
                    // Being sent now.
                    break false;
                };
                let present = state.items[at].number;
                if state.presents > 1 {
                    // (2026-12-14) An earlier frame of the title's is still
                    // in the line: the title is not let go before it is
                    // sent (its next frame may take that frame's memory).
                    older = true;
                } else {
                    let (mut runs, mut unmet) = (0usize, false);
                    for e in state.items.iter().filter(|e| e.number < present) {
                        if e.what.folded() || e.what.runs() {
                            runs += 1;
                        } else if let Some(ask) = e.what.ask() {
                            unmet |= !W::met(&ask);
                        }
                    }
                    if early_enough(runs, state.running.is_some(), unmet, per_run_us(), budget_us) {
                        match state.items[at].what.early_safe() {
                            Some(false) => held = true,
                            safe => {
                                if safe.is_none() {
                                    early::guard(early::G_UNCHECKED);
                                }
                                if state.early.len() >= 8 {
                                    state.early.pop_front();
                                }
                                state.early.push_back((present, Instant::now()));
                                break true;
                            }
                        }
                    }
                }
            }
            // (What is before the present moves without a word while a
            // submission is prepared: looked at again every millisecond.)
            state = self.moved.wait_timeout(state, Duration::from_millis(1)).unwrap_or_else(|e| e.into_inner()).0;
        };
        drop(state);
        if held {
            early::guard(early::G_HELD);
        }
        if older {
            early::guard(early::G_OLDER);
        }
        let_go
    }

    /// Whether a present whose title thread was let go early
    /// ([`Lane::wait_presents_early`]) is still in the line.
    fn early_unsent(&self) -> bool {
        !self.lock().early.is_empty()
    }

    /// Waits until at most `most` submissions are in the line, or what is
    /// left of it stands at something.
    pub(super) fn wait_runs(&self, most: usize) {
        let mut state = self.lock();
        while state.runs > most && state.served < state.asked {
            state = self.moved.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Looks at the line for as long as the process runs.
    fn serve(&self) -> ! {
        loop {
            let (asked, limit) = {
                let mut state = self.lock();
                // What it stands at, if it stands: of the queues' first
                // entries, lists being translated before a fence, before a
                // value in memory, before the rest.
                let standing = (state.asked == state.served).then(|| {
                    let mut seen: Vec<usize> = Vec::new();
                    let mut why = if state.items.is_empty() { STOOD_EMPTY } else { STOOD_OTHER };
                    for e in &state.items {
                        if !seen.contains(&e.queue) {
                            seen.push(e.queue);
                            why = why.min(e.what.stands());
                        }
                    }
                    (why, Instant::now())
                });
                while state.asked == state.served {
                    if state.items.is_empty() {
                        state = self.work.wait(state).unwrap_or_else(|e| e.into_inner());
                    } else {
                        // It stands at something the CPU may write without
                        // a call of ours.
                        let (back, out) =
                            self.work.wait_timeout(state, Duration::from_millis(1)).unwrap_or_else(|e| e.into_inner());
                        state = back;
                        if out.timed_out() {
                            break;
                        }
                    }
                }
                if let Some((why, since)) = standing {
                    let stood = since.elapsed().as_micros() as u64;
                    STOOD[why].fetch_add(stood, Relaxed);
                    SO_FAR[why].fetch_add(stood, Relaxed);
                    // (`MUD_PRESENT_EARLY`'s lead-in, 2026-12-14: the line's
                    // stand at nothing, and whether it was given work.)
                    if why == STOOD_EMPTY {
                        early::line_stood(since, !state.items.is_empty());
                    }
                }
                (state.asked, state.next)
            };
            self.look(limit);
            let mut state = self.lock();
            state.served = state.served.max(asked);
            drop(state);
            self.moved.notify_all();
        }
    }

    /// Does what is free to run of the entries before number `limit`.
    pub(super) fn look(&self, limit: u64) {
        // The twins' copies the title's submissions handed over as they were
        // made (`MUD_TWIN_ASIDE`) are done before anything of those is
        // prepared or sent (one look without). With `MUD_TWIN_SETTLE_LATE`
        // only before they are sent (`crate::port::twin::sync`); with
        // `MUD_TWIN_SETTLE_OWN` a submission's own before it is prepared and
        // sent (`crate::port::twin::settle_for`).
        if !crate::port::twin::settle_late() && !crate::port::twin::settle_own() {
            crate::port::twin::settle();
        }
        while self.step(limit) {}
    }

    /// The parts of `entry`, which stands for them, in place `at`.
    fn unfold(state: &mut State<W>, at: usize, entry: Entry<W>) {
        let (number, queue, runs, mark) = (entry.number, entry.queue, usize::from(entry.what.runs()), entry.mark);
        let parts = entry.what.unfold();
        state.runs -= runs;
        state.runs += parts.iter().filter(|p| p.runs()).count();
        for (i, what) in parts.into_iter().enumerate() {
            state.items.insert(at + i, Entry { number, queue, what, mark });
        }
    }

    /// Puts `entry` back at its place: before the first entry that came
    /// after it, or that is behind it in its own queue (parts of one
    /// submission share its number).
    fn reinsert(state: &mut State<W>, entry: Entry<W>) {
        let at = state
            .items
            .iter()
            .position(|e| e.number > entry.number || (e.number == entry.number && e.queue == entry.queue))
            .unwrap_or(state.items.len());
        state.items.insert(at, entry);
    }

    /// For `wait`, which `queue` stands at: another queue whose entries in
    /// the line, from its first, meet it with a submission
    /// ([`Work::meets`]); that queue and how many of its entries, up to and
    /// with that submission. Only entries before `limit` and before the
    /// first present in the line (a frame's work stays before its present),
    /// none still being translated, at most [`BORROW_DEPTH`] of a queue.
    /// [`Work::join_queues`]: the place among `state`'s entries before
    /// `limit` of the oldest first entry of a queue other than `queue` that
    /// is free to run and is not a present; none if there is none.
    fn other_head(state: &State<W>, queue: usize, limit: u64) -> Option<usize> {
        let mut seen: Vec<usize> = vec![queue];
        for (at, e) in state.items.iter().enumerate().take_while(|(_, e)| e.number < limit) {
            if seen.contains(&e.queue) {
                continue;
            }
            seen.push(e.queue);
            let free = e.what.ask().is_none_or(|ask| W::met(&ask));
            if free && !e.what.shows() {
                return Some(at);
            }
        }
        None
    }

    fn borrow_plan(state: &State<W>, queue: usize, wait: &W, limit: u64) -> Option<(usize, usize)> {
        let present = state.items.iter().take_while(|e| e.number < limit).find(|e| e.what.shows()).map_or(limit, |e| e.number);
        // Per other queue: entries walked, and whether its walk stopped.
        let mut walked: Vec<(usize, usize, bool)> = Vec::new();
        for e in state.items.iter().take_while(|e| e.number < present) {
            if e.queue == queue {
                continue;
            }
            let at = match walked.iter().position(|w| w.0 == e.queue) {
                Some(at) => at,
                None => {
                    walked.push((e.queue, 0, false));
                    walked.len() - 1
                }
            };
            let w = &mut walked[at];
            if w.2 {
                continue;
            }
            if e.what.folded() || w.1 >= BORROW_DEPTH {
                w.2 = true;
                continue;
            }
            w.1 += 1;
            if e.what.runs() && e.what.meets(wait) {
                return Some((e.queue, w.1));
            }
        }
        None
    }

    /// `wait`, of `queue`, was refused by `taking` ([`Work::take_along`]):
    /// says what of another queue in the line would meet it, and with
    /// [`Work::borrow_on`] takes that queue's entries along up to it (each
    /// as [`Work::take_along`] allows, in their queue's order), then the wait
    /// again. `Ok`: the wait was taken; `Err`: it was not (it is given
    /// back; what was taken of the other queue stays taken, in its order).
    /// `runs` and `mark` grow by what was taken.
    fn borrow(&self, taking: &mut W, queue: usize, wait: W, limit: u64, runs: &mut usize, mark: &mut u64) -> Result<(), W> {
        let plan = Self::borrow_plan(&self.lock(), queue, &wait, limit);
        W::borrow_seen(queue, &wait, plan);
        let Some((other, count)) = plan.filter(|_| W::borrow_on()) else {
            return Err(wait);
        };
        W::borrowing(true);
        let mut all = true;
        for _ in 0..count {
            let next = {
                let mut state = self.lock();
                let at = state.items.iter().position(|e| e.queue == other && e.number < limit);
                at.and_then(|at| state.items.remove(at))
            };
            let Some(Entry { number, queue: theirs_queue, what, mark: theirs }) = next else {
                all = false;
                break;
            };
            if what.folded() {
                Self::reinsert(&mut self.lock(), Entry { number, queue: theirs_queue, what, mark: theirs });
                all = false;
                break;
            }
            let waits = what.ask().is_some() && what.raises();
            match taking.take_along(what) {
                Ok(run) => {
                    *runs += usize::from(run);
                    *mark = (*mark).max(theirs);
                    if waits {
                        let later = W::mark_later();
                        self.lock().raise(theirs_queue, later);
                        W::prep_wait_passed(theirs_queue);
                    }
                }
                Err(what) => {
                    Self::reinsert(&mut self.lock(), Entry { number, queue: theirs_queue, what, mark: theirs });
                    all = false;
                    break;
                }
            }
        }
        let back = if all {
            match taking.take_along(wait) {
                Ok(run) => {
                    *runs += usize::from(run);
                    W::borrowing(false);
                    W::borrow_done(true);
                    return Ok(());
                }
                Err(wait) => wait,
            }
        } else {
            wait
        };
        W::borrowing(false);
        W::borrow_done(false);
        Err(back)
    }

    /// Does one entry: the oldest that is the first of its queue and free to
    /// run. Whether there was one. Only one thread calls this.
    fn step(&self, limit: u64) -> bool {
        // (Counted as choosing, for the recording, until the entry goes.)
        let choosing = Instant::now();
        // Each queue's first entry, oldest first.
        let mut heads: Vec<(u64, usize, Option<W::Ask>, bool)> = Vec::new();
        // Whether one of them stands for others not known yet.
        let mut folded = false;
        {
            let state = self.lock();
            for e in state.items.iter().take_while(|e| e.number < limit) {
                if !heads.iter().any(|h| h.1 == e.queue) {
                    heads.push((e.number, e.queue, e.what.ask(), e.what.shows()));
                    folded |= e.what.folded();
                }
            }
        }
        let Some(&(first, ..)) = heads.first() else {
            return false;
        };
        let ready = heads.iter().find(|(number, _, ask, shows)| match ask {
            Some(ask) => W::met(ask),
            // A present comes behind everything given before it.
            None => !shows || *number == first || !super::forces(),
        });
        choosing_part(CHOOSE_HEADS, choosing);
        let (number, forced) = match ready {
            Some(head) => (head.0, false),
            None => {
                // Nothing is free to run. With a present in the line the
                // oldest goes on regardless: a wait is not kept across
                // frames (`super::present`). (Not while there is work whose
                // parts are not known: it may be what is waited for.)
                if folded {
                    chose(choosing);
                    return false;
                }
                let state = self.lock();
                if !super::forces() || !state.items.iter().any(|e| e.number < limit && e.what.shows()) {
                    drop(state);
                    chose(choosing);
                    return false;
                }
                (first, true)
            }
        };
        let mut entry = {
            let mut state = self.lock();
            let Some(at) = state.items.iter().position(|e| e.number == number) else {
                return false;
            };
            let Some(entry) = state.items.remove(at) else {
                return false;
            };
            state.running = Some(entry.queue);
            entry
        };
        let (shows, mut runs) = (entry.what.shows(), usize::from(entry.what.runs()));
        // The highest mark of what it is made of (renderer port #7).
        let mut mark = entry.mark;
        if entry.what.ask().is_some() && !entry.what.folded() && entry.what.raises() {
            // A wait that goes: what its queue has behind it was written
            // before it was met, which is now at the latest.
            let marking = Instant::now();
            let later = W::mark_later();
            self.lock().raise(entry.queue, later);
            W::prep_wait_passed(entry.queue);
            choosing_part(CHOOSE_MARKS, marking);
        }
        if entry.what.folded() {
            // Its parts take its place: behind everything before it, before
            // everything after it (they share its number; the first of them
            // is found first).
            let unfolding = Instant::now();
            entry.what.before_unfold();
            let mut state = self.lock();
            state.running = None;
            let at = state.items.iter().position(|e| e.number > entry.number).unwrap_or(state.items.len());
            Self::unfold(&mut state, at, entry);
            drop(state);
            choosing_part(CHOOSE_UNFOLD, unfolding);
            self.moved.notify_all();
            chose(choosing);
            return true;
        }
        // What follows it in its queue, if that can go with it. (Nobody else
        // takes anything out, and what comes in goes to the end.) With
        // `MUD_JOIN_QUEUES`, once that queue has nothing more, another
        // queue's free first entry, and then what follows that one.
        let mut along = entry.queue;
        while runs > 0 && !forced {
            let next = {
                let mut state = self.lock();
                let at = state.items.iter().position(|e| e.queue == along && e.number < limit).or_else(|| {
                    if W::join_queues() { Self::other_head(&state, along, limit) } else { None }
                });
                at.and_then(|at| Some((at, state.items.remove(at)?)))
            };
            let Some((at, next)) = next else {
                W::along_ended(false);
                break;
            };
            if next.queue != along {
                along = next.queue;
                W::queue_joined();
            }
            // (Back where it was: parts of one submission share a number.)
            if next.what.folded() {
                let unfolding = Instant::now();
                let free = next.what.ask().is_none_or(|ask| W::met(&ask));
                if free {
                    next.what.before_unfold();
                }
                let mut state = self.lock();
                if free {
                    Self::unfold(&mut state, at, next);
                    drop(state);
                    choosing_part(CHOOSE_UNFOLD, unfolding);
                    continue;
                }
                state.items.insert(at, next);
                drop(state);
                W::along_ended(true);
                break;
            }
            let Entry { number, queue, what, mark: theirs } = next;
            let waits = what.ask().is_some() && what.raises();
            let taking = Instant::now();
            let taken = entry.what.take_along(what);
            choosing_part(CHOOSE_ALONG, taking);
            match taken {
                Ok(run) => {
                    runs += usize::from(run);
                    mark = mark.max(theirs);
                    if waits {
                        let marking = Instant::now();
                        let later = W::mark_later();
                        self.lock().raise(queue, later);
                        W::prep_wait_passed(queue);
                        choosing_part(CHOOSE_MARKS, marking);
                    }
                }
                Err(what) if what.borrows() => {
                    // A wait: another queue's work in the line may meet it.
                    let borrowing = Instant::now();
                    let borrowed = self.borrow(&mut entry.what, queue, what, limit, &mut runs, &mut mark);
                    choosing_part(CHOOSE_ALONG, borrowing);
                    match borrowed {
                        Ok(()) => {
                            mark = mark.max(theirs);
                            if waits {
                                let later = W::mark_later();
                                self.lock().raise(queue, later);
                                W::prep_wait_passed(queue);
                            }
                        }
                        Err(what) => {
                            // (Entries may have been taken out meanwhile.)
                            Self::reinsert(&mut self.lock(), Entry { number, queue, what, mark: theirs });
                            break;
                        }
                    }
                }
                Err(what) => {
                    self.lock().items.insert(at, Entry { number, queue, what, mark: theirs });
                    break;
                }
            }
        }
        if runs > 0 {
            let marking = Instant::now();
            let floor = self.lock().floor(entry.queue);
            entry.what.marked(mark.max(floor));
            choosing_part(CHOOSE_MARKS, marking);
        }
        chose(choosing);
        let number = entry.number;
        entry.what.go(forced);
        if early::armed() {
            // (`MUD_PRESENT_EARLY`: what a submission takes the line, and
            // what its present does.)
            let took = choosing.elapsed().as_micros() as u64;
            if runs > 0 {
                per_run_seen(took / runs as u64);
                early::line_ran(took);
            } else if shows {
                early::present_took(took);
            }
        }
        {
            let mut state = self.lock();
            state.running = None;
            state.presents -= usize::from(shows);
            state.runs -= runs;
            if shows && let Some(at) = state.early.iter().position(|e| e.0 == number) {
                let gained = state.early.remove(at).map_or(0, |e| e.1.elapsed().as_micros() as u64);
                early_sent(gained);
            }
        }
        self.moved.notify_all();
        true
    }
}

type Recordings = std::sync::Arc<[std::sync::Arc<crate::list::thin::Recording>]>;

/// What the title's queues put in the line.
enum Job {
    /// The queue waits for the fence (its address) to reach the value.
    Wait(usize, u64),
    /// A part of a submission waits for a memory value.
    Value(crate::list::ValueWait),
    /// A submission, or a part of one: the lists' host sides and the order
    /// they run in.
    Run(usize, Vec<crate::list::Detached>, Vec<usize>),
    /// A submission whose lists are being translated ([`crate::list::thin`]):
    /// the parts of it are known when they are; carries its R2 / M4 prep handle,
    /// and with `MUD_UNFOLD_EARLY` the parts if they were made ahead of its
    /// turn ([`early::Unfolded`]).
    Lists(usize, Recordings, std::sync::Arc<crate::host::prep::SubmissionPrep>, Option<std::sync::Arc<early::Unfolded<Job>>>),
    /// Parts taken along with a submission ([`crate::host::joins`]): where they
    /// begin in the order, and the signals given behind them.
    Joined(usize, Vec<crate::list::Detached>, Vec<usize>, Vec<usize>, Vec<(usize, u64)>),
    /// A signal of the queue's.
    Signal(usize, u64),
    /// A frame is shown: the base texture (and optional overlay plane) and the states their lists leave them in.
    Present(
        Option<(std::sync::Arc<crate::resource::HostTexture>, u32)>,
        Option<(std::sync::Arc<crate::resource::HostTexture>, u32)>,
        super::Shown,
    ),
}

// SAFETY: D3D12 objects are free-threaded; a job is touched by whoever put it
// in the line and then, once it is taken out, by our thread alone (the flights
// it becomes are handed to other threads the same way).
unsafe impl Send for Job {}

enum Ask {
    Wait(usize, u64),
    Value(crate::list::ValueWait),
    Lists(Recordings),
}

impl Work for Job {
    type Ask = Ask;

    fn ask(&self) -> Option<Ask> {
        match self {
            &Job::Wait(fence, value) => Some(Ask::Wait(fence, value)),
            Job::Value(wait) => Some(Ask::Value(*wait)),
            Job::Lists(_, lists, ..) => Some(Ask::Lists(lists.clone())),
            _ => None,
        }
    }

    fn folded(&self) -> bool {
        matches!(self, Job::Lists(..))
    }

    fn unfold(self) -> Vec<Self> {
        let Job::Lists(queue, recordings, prep, made) = self else {
            return vec![self];
        };
        // (`MUD_UNFOLD_EARLY`: made by the thread that ended the translation;
        // claimed in `before_unfold`, so this never waits.)
        let jobs = match made.as_deref().and_then(early::Unfolded::take) {
            Some(jobs) => {
                early::UNFOLDS[early::U_TAKEN].fetch_add(1, Relaxed);
                jobs
            }
            None => {
                if made.is_some() {
                    early::UNFOLDS[early::U_LINE].fetch_add(1, Relaxed);
                }
                let lists: Vec<This> = recordings.iter().map(|r| r.back()).collect();
                jobs_of(queue as This, &lists, Some(prep))
            }
        };
        // It stood for one submission not begun.
        let runs = jobs.iter().filter(|j| j.runs()).count() as u64;
        QUEUED.fetch_add(runs, Relaxed);
        QUEUED.fetch_sub(1, Relaxed);
        STATS[RUNS].fetch_add(runs, Relaxed);
        jobs
    }

    fn before_unfold(&self) {
        if let Job::Lists(_, _, prep, made) = self {
            // (Not under the line's lock: a thread may be making the parts.)
            if let Some(made) = made {
                made.claim();
            }
            prep.before_unfold();
        }
    }

    fn settle(ask: &Ask) {
        if let Ask::Lists(recordings) = ask {
            recordings.iter().for_each(|r| r.wait());
        }
    }

    fn mark_now() -> u64 {
        if crate::port_journal::on() { crate::descriptor::round_after_now() } else { 0 }
    }

    fn mark_later() -> u64 {
        // (Asked for now: the round runs while the lane does what is before
        // the part behind the wait.)
        if crate::port_journal::on() { crate::descriptor::round_after_now() } else { 0 }
    }

    fn raises(&self) -> bool {
        // (Without either switch no mark/floor is checked: the memory is not read.)
        if !crate::port_journal::on() && !crate::host::prep::on() {
            return true;
        }
        match self {
            Job::Value(wait) => wait.met(),
            _ => true,
        }
    }

    fn marked(&mut self, mark: u64) {
        crate::port_journal::set_mark(mark);
    }

    fn prep_wait_passed(queue: usize) {
        crate::host::prep::raise_queue_floor(queue);
    }

    fn stands(&self) -> usize {
        match self {
            Job::Lists(..) => STOOD_LISTS,
            Job::Wait(..) => STOOD_FENCE,
            Job::Value(..) => STOOD_VALUE,
            _ => STOOD_OTHER,
        }
    }

    fn met(ask: &Ask) -> bool {
        match ask {
            &Ask::Wait(fence, value) => crate::fence::completed(fence as This) >= value,
            Ask::Value(wait) => super::value_met(wait),
            Ask::Lists(recordings) => recordings.iter().all(|r| r.done()),
        }
    }

    fn shows(&self) -> bool {
        matches!(self, Job::Present(..))
    }

    fn early_safe(&self) -> Option<bool> {
        // The title's next frame may take the per-frame blocks of the frame
        // before this one: our card has to have run that frame's present.
        match self {
            Job::Present(_, _, shown) if shown.frame > 1 => crate::frame::flip::card_ran(shown.frame - 1),
            _ => Some(true),
        }
    }

    fn runs(&self) -> bool {
        matches!(self, Job::Run(..) | Job::Joined(..) | Job::Lists(..))
    }

    fn along_ended(untranslated: bool) {
        if crate::host::joins().0 >= 2 {
            JOIN_ENDS[if untranslated { END_UNTRANSLATED } else { END_EMPTY }].fetch_add(1, Relaxed);
        }
    }

    fn borrows(&self) -> bool {
        matches!(self, Job::Value(_))
    }

    fn meets(&self, wait: &Job) -> bool {
        let Job::Value(wait) = wait else {
            return false;
        };
        let (lists, order) = match self {
            Job::Run(_, lists, order) | Job::Joined(_, lists, order, ..) => (lists, order),
            _ => return false,
        };
        // The last of its lists that writes there decides, as for the
        // lists of the submission the wait is taken along with.
        order.iter().rev().any(|&i| crate::host::will_meet(lists[i].host(), wait))
    }

    fn borrow_on() -> bool {
        borrow_on()
    }

    fn borrow_seen(queue: usize, wait: &Job, writer: Option<(usize, usize)>) {
        let Job::Value(wait) = wait else {
            return;
        };
        BORROW[B_SEEN].fetch_add(1, Relaxed);
        if let Some((_, count)) = writer {
            BORROW[B_FOUND].fetch_add(1, Relaxed);
            BORROW[B_ENTRIES].fetch_add(count as u64, Relaxed);
        }
        static SAID: AtomicU64 = AtomicU64::new(0);
        if SAID.fetch_add(1, Relaxed) < 24 {
            let kind = |q: usize| super::queue(q as This).kind;
            match writer {
                Some((other, count)) => tracing::info!(
                    ?wait,
                    queue = format_args!("{queue:#x}"),
                    kind = kind(queue),
                    writer = format_args!("{other:#x}"),
                    writer_kind = kind(other),
                    entries = count,
                    "a wait for a memory value ended a pass; another queue's part already in the line writes it (MUD_JOIN_BORROW=1 takes it along)"
                ),
                None => tracing::info!(
                    ?wait,
                    queue = format_args!("{queue:#x}"),
                    kind = kind(queue),
                    "a wait for a memory value ended a pass; nothing in the line writes it"
                ),
            }
        }
    }

    fn borrowing(on: bool) {
        BORROWING.set(on);
        if on {
            BORROW_STOPPED_AT.set(usize::MAX);
        }
    }

    fn join_queues() -> bool {
        join_queues()
    }

    fn queue_joined() {
        ACROSS.fetch_add(1, Relaxed);
    }

    fn borrow_done(taken: bool) {
        if taken {
            BORROW[B_TAKEN].fetch_add(1, Relaxed);
            // It did not end the pass after all. (The line may have taken
            // the count meanwhile.)
            let _ = JOIN_ENDS[END_VALUE].fetch_update(Relaxed, Relaxed, |n| Some(n.saturating_sub(1)));
        } else {
            BORROW[B_STOPPED].fetch_add(1, Relaxed);
            if let Some(stop) = BORROW_STOPS.get(BORROW_STOPPED_AT.get()) {
                stop.fetch_add(1, Relaxed);
            }
        }
    }

    fn take_along(&mut self, next: Job) -> Result<bool, Job> {
        let (most, most_lists) = crate::host::joins();
        if most < 2 {
            return Err(next);
        }
        // Nothing but waits and signals that a submission may follow.
        let (count, lists, signals) = match self {
            Job::Run(_, lists, order) => (1, (&*lists, &*order), &[][..]),
            Job::Joined(_, lists, order, parts, signals) => (1 + parts.len(), (&*lists, &*order), &signals[..]),
            _ => return Err(next),
        };
        let hosts = || lists.1.iter().map(|&i| lists.0[i].host());
        let refused = |why: usize, next: Job| {
            if BORROWING.get() {
                // (Another queue's entries for a wait: the wait ended it.)
                BORROW_STOPPED_AT.set(why);
            } else {
                JOIN_ENDS[why].fetch_add(1, Relaxed);
            }
            Err(next)
        };
        match &next {
            Job::Value(wait) => {
                let met = wait.met()
                    || crate::host::late_met_known(wait) == Some(true)
                    || hosts().any(|list| crate::host::will_meet(list, wait));
                if !met {
                    return refused(END_VALUE, next);
                }
            }
            &Job::Wait(fence, value) => {
                if crate::fence::completed(fence as This) < value && !signals.iter().any(|&(f, v)| f == fence && v >= value) {
                    return refused(END_FENCE, next);
                }
            }
            Job::Signal(..) => {}
            Job::Run(_, more, order) => {
                let runs: Vec<&crate::host::HostList> = order.iter().map(|&i| more[i].host()).collect();
                if count >= most {
                    return refused(END_PARTS, next);
                }
                if lists.1.len() + runs.len() > most_lists {
                    return refused(END_LISTS, next);
                }
                match crate::host::joinable(hosts(), &runs) {
                    Ok(()) => {}
                    Err(crate::host::JoinRefused::CpuStep) => return refused(END_CPU_STEP, next),
                    Err(crate::host::JoinRefused::Reads) => return refused(END_READS, next),
                }
            }
            Job::Present(..) => return refused(END_PRESENT, next),
            Job::Joined(..) | Job::Lists(..) => return refused(END_OTHER, next),
        }
        let taken = std::mem::replace(self, Job::Wait(0, 0));
        let (queue, mut lists, mut order, mut parts, mut signals) = match taken {
            Job::Run(queue, lists, order) => {
                JOIN_MIXED.set(false);
                (queue, lists, order, Vec::new(), Vec::new())
            }
            Job::Joined(queue, lists, order, parts, signals) => (queue, lists, order, parts, signals),
            other => {
                *self = other;
                return Err(next);
            }
        };
        let run = matches!(next, Job::Run(..));
        match next {
            Job::Run(other, more, then) => {
                if other != queue {
                    JOIN_MIXED.set(true);
                }
                parts.push(order.len());
                order.extend(then.into_iter().map(|i| i + lists.len()));
                lists.extend(more);
                STATS[JOINED].fetch_add(1, Relaxed);
            }
            Job::Signal(fence, value) => signals.push((fence, value)),
            _ => {}
        }
        *self = Job::Joined(queue, lists, order, parts, signals);
        Ok(run)
    }

    fn go(self, forced: bool) {
        let began = Instant::now();
        // (What it ran of it, and `MUD_LANE_CRITICAL`: `oncpu`.)
        let on_cpu = oncpu::Go::begin(match &self {
            Job::Run(..) | Job::Joined(..) => oncpu::Kind::Submission,
            Job::Present(..) => oncpu::Kind::Present,
            _ => oncpu::Kind::Other,
        });
        let _doing = crate::timeline::span(match self {
            Job::Run(..) => "the line: a submission",
            Job::Joined(..) => "the line: submissions joined",
            Job::Present(..) => "the line: a present",
            Job::Signal(..) => "the line: a signal",
            _ => "the line: a wait that is met",
        });
        if forced {
            STATS[FORCED].fetch_add(1, Relaxed);
            #[cfg(feature = "diagnostics")]
            crate::copystat::add(crate::copystat::C::Forced, 1);
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!("a queue still stood at a wait at a present: it was not met"));
        }
        match self {
            // (A folded one is unfolded, never done.)
            Job::Wait(..) | Job::Value(..) | Job::Lists(..) => {}
            Job::Run(queue, lists, order) => {
                crate::host::title_queue_kind(super::queue(queue as This).kind);
                #[cfg(feature = "diagnostics")]
                crate::capture::op(queue, || format!("RUN submission of {} lists (its thread's)", order.len()));
                match crate::host::host() {
                    Some(host) => host.execute_late(lists, order),
                    None => drop(lists),
                }
                QUEUED.fetch_sub(1, Relaxed);
            }
            Job::Joined(queue, lists, order, parts, signals) => {
                crate::host::title_queue_kind(if JOIN_MIXED.take() { 1 } else { super::queue(queue as This).kind });
                #[cfg(feature = "diagnostics")]
                crate::capture::op(queue, || {
                    format!("RUN {} parts of submissions in one, {} lists (its thread's)", 1 + parts.len(), order.len())
                });
                match crate::host::host() {
                    Some(host) => host.execute_parts(lists, order, &parts),
                    None => drop(lists),
                }
                // (A part that had no list is one all the same.)
                QUEUED.fetch_sub(1 + parts.len() as u64, Relaxed);
                for (fence, value) in signals {
                    if !crate::host::late_signal(fence, value) {
                        crate::fence::set(fence as This, value);
                    }
                }
            }
            Job::Signal(fence, value) => {
                if !crate::host::late_signal(fence, value) {
                    crate::fence::set(fence as This, value);
                }
            }
            Job::Present(texture, overlay, shown) => {
                if let Some((texture, state)) = texture {
                    // (Where its lists were not translated when the title
                    // presented: the state they left it in.)
                    let state = if state == u32::MAX { texture.state.load(Relaxed) } else { state };
                    let over = overlay.as_ref().map(|(ov, ov_state)| {
                        let st = if *ov_state == u32::MAX { ov.state.load(Relaxed) } else { *ov_state };
                        (&ov.texture, st)
                    });
                    super::show_planes(&texture.texture, state, over, shown);
                }
                QUEUED.fetch_sub(1, Relaxed);
            }
        }
        // (The mark was this submission's alone.)
        crate::port_journal::set_mark(0);
        let worked = began.elapsed().as_micros() as u64;
        STATS[BUSY].fetch_add(worked, Relaxed);
        SO_FAR[SO_FAR_WORKED].fetch_add(worked, Relaxed);
        on_cpu.end(worked);
    }
}

static LANE: Lane<Job> = Lane::new();

thread_local! {
    /// Whether the parts joined into the submission being made came from more
    /// than one of the title's queues (the card's stamps, `MUD_CARD_SPANS`).
    static JOIN_MIXED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Submissions and presents in the line that have not been given to the host
/// yet.
static QUEUED: AtomicU64 = AtomicU64::new(0);

/// Since the last frame-rate line: submissions put in the line, presents, the
/// times they found things in it (the sum of their numbers) and the most; what
/// threads of the title waited, in microseconds, for room in the line, at a
/// present, and for a drain, and the drains; what our thread worked; waits
/// not met at a present.
static STATS: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];
const RUNS: usize = 0;
const PRESENTS: usize = 1;
const DEPTH: usize = 2;
const DEEPEST: usize = 3;
const ROOM: usize = 4;
const AT_PRESENT: usize = 5;
const DRAINING: usize = 6;
const DRAINS: usize = 7;
const BUSY: usize = 8;
const FORCED: usize = 9;
/// Parts prepared together with the one before them.
const JOINED: usize = 10;

/// Since the last frame-rate line, with [`crate::host::joins`]: what ended
/// the taking along behind a submission (each prepared pass ends at one).
/// Every pass of the preparing thread asks the write watch, flushes its
/// refreshes, snapshots and sends once: 17.6 passes a frame for 38
/// submissions in the runs of 2026-11-27.
static JOIN_ENDS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
/// Its queue had nothing more in the line.
const END_EMPTY: usize = 0;
/// Lists still being translated came next.
const END_UNTRANSLATED: usize = 1;
/// A wait for a memory value not met, nor met by the parts taken.
const END_VALUE: usize = 2;
/// A fence wait not met, nor signalled by the parts taken.
const END_FENCE: usize = 3;
/// `MUD_JOIN_PARTS` parts taken.
const END_PARTS: usize = 4;
/// `MUD_JOIN_LISTS` lists taken.
const END_LISTS: usize = 5;
/// The next part has a title buffer copy or a step of ours on the CPU.
const END_CPU_STEP: usize = 6;
/// The next part reads on the CPU what those taken write.
const END_READS: usize = 7;
/// A present.
const END_PRESENT: usize = 8;
/// Anything else.
const END_OTHER: usize = 9;

/// Since the last frame-rate line: waits for memory values that ended a
/// taking along ([`Work::borrow_seen`]), those another queue's part already
/// in the line writes, the entries of that queue up to it (their sum), and
/// with `MUD_JOIN_BORROW=1` those taken along after them and those
/// where taking them stopped.
static BORROW: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
const B_SEEN: usize = 0;
const B_FOUND: usize = 1;
const B_ENTRIES: usize = 2;
const B_TAKEN: usize = 3;
const B_STOPPED: usize = 4;
/// Of `B_STOPPED`, by what stopped it (the `END_*` numbers).
static BORROW_STOPS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// The most entries of another queue looked at, and taken, for one wait.
const BORROW_DEPTH: usize = 8;

thread_local! {
    /// Another queue's entries are being taken along for a wait
    /// ([`Work::borrowing`]), and what [`Work::take_along`] last refused
    /// meanwhile.
    static BORROWING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BORROW_STOPPED_AT: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

/// Whether a wait for a memory value that ends a taking along takes in the
/// other queue's parts already in the line that write it
/// (`MUD_JOIN_BORROW=1`; off by default). On the console the waiting
/// queue stalls until the other queue's bottom-of-pipe write
/// (`WriteValueBottomOfPipeX`) lands; here every title queue goes to the
/// one host queue in the line's order, so doing the writer's part first and
/// then what is behind the wait is one of the orders the console allows.
///
/// An F1 switch (`crate::live::JOIN_BORROW`), read at each wait refused.
fn borrow_on() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_JOIN_BORROW") {
        return on;
    }
    crate::live::JOIN_BORROW.get()
}

/// Whether a taking along goes on with another queue's free first entry once
/// its own queue has nothing more in the line (`MUD_JOIN_QUEUES=1`; off by
/// default; A/B-able; fps survey, 2026-12-10). With the title's async
/// compute on (B3: `MUD_RECORD_THREADS=5`, `MUD_COMPUTE_QUEUE=2`) it makes
/// 35-37 submissions a frame against 8.7, and passes ended 8 times a frame
/// with nothing more in their queue: each pass asks the write watch, syncs
/// the twin and flushes its refreshes once, and the line's thread worked
/// 16.5 ms a frame against 13.4. The entry taken is what the line would do
/// next anyway (free to run, not a present), now in the same pass; the
/// joining's own limits and refusals stand ([`Job::take_along`]).
fn join_queues() -> bool {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit("MUD_JOIN_QUEUES") {
        Some(bit) => Err(bit),
        None => Ok(crate::switch::on("MUD_JOIN_QUEUES")),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// Since the last frame-rate line: takings along that went on with another
/// queue's entry ([`join_queues`]).
static ACROSS: AtomicU64 = AtomicU64::new(0);

/// How many submissions may be in the line when a submit call returns
/// (`MUD_SUBMIT_DEPTH`; 64: about two frames of the title's).
fn runs_most() -> usize {
    static MOST: OnceLock<usize> = OnceLock::new();
    *MOST.get_or_init(|| number("MUD_SUBMIT_DEPTH").unwrap_or(64).max(1))
}

/// How many presents may be in the line when a present call returns
/// (`MUD_SUBMIT_FRAMES`; 0 by default since 2026-12-11: this one is sent;
/// 1, as before: the frame before is sent, this one may not be). Two walk
/// pairs of 2026-12-11 (either order, frame generation off, about 10,000
/// draws): 0 gave +3 to +5% fps, the line thread -0.7 to -1.0 ms a frame
/// (the title's threads and the line overlap less), the 1% lows as good or
/// better (28.9 against 25.0); standing with frame generation, the input
/// 2.6 ms sooner on screen. The title waits at its present for its frame
/// to be sent instead of at its next one.
fn frames_most() -> usize {
    static MOST: OnceLock<usize> = OnceLock::new();
    *MOST.get_or_init(|| number("MUD_SUBMIT_FRAMES").unwrap_or(0))
}

/// `MUD_PRESENT_EARLY` (`auto` on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good);
/// `0` or `off` turns it off; C1 of the CPU sweep, 2026-12-12): the
/// title's present returns a little before its frame is sent
/// ([`Lane::wait_presents_early`]): once the line has begun the frame's last
/// submission, or has at most this much of its work left before the
/// present. `1`: 2 ms; another number: that many ms (at most 8); `auto`
/// (2026-12-14): sized to the title's lead-in, 2-8 ms (the line's stand at
/// nothing after a release, `early::LeadIn`); `MUD_AB` can flip it
/// ([`early`]). The title's restart after its present then overlaps the
/// line's last work (the line is the CPU's critical path). Its next frame's
/// input may be read up to that much sooner: the frame-rate line says how
/// much it gained.
pub(super) fn present_early_armed() -> bool {
    early::armed()
}

/// For a frame's line of the F2 recording: what `MUD_PRESENT_EARLY` did in
/// the frame (none while it is not armed).
pub(super) fn present_early_frame_text() -> Option<String> {
    early::frame_text()
}

/// Whether the title may be let go at its present with `runs` submissions
/// (or parts of them) still before it in the line, `running` one being done
/// now, `unmet` a wait before it not met: not past a wait; at once if only
/// what is being done is left (the frame's last submission has begun);
/// else if what is left is at most `budget_us` at `per_run_us` each (half of
/// one for what is being done), once that is known.
fn early_enough(runs: usize, running: bool, unmet: bool, per_run_us: u64, budget_us: u64) -> bool {
    if unmet {
        return false;
    }
    if runs == 0 {
        return true;
    }
    per_run_us > 0 && (runs as u64).saturating_mul(per_run_us).saturating_add(if running { per_run_us / 2 } else { 0 }) <= budget_us
}

/// What a submission took the line's thread lately, in microseconds (an
/// average of 1/8 weight a sample; 0: none yet).
static PER_RUN_US: AtomicU64 = AtomicU64::new(0);

fn per_run_seen(us: u64) {
    let old = PER_RUN_US.load(Relaxed);
    let new = if old == 0 { us } else { (old * 7 + us) / 8 };
    PER_RUN_US.store(new.max(1), Relaxed);
}

/// Since the last frame-rate line: presents let go early, the microseconds
/// from then until each was sent (what the title gained), the longest; and
/// presents in all ([`STATS`] counts them too, but is emptied elsewhere).
static EARLY: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn early_sent(gained_us: u64) {
    EARLY[1].fetch_add(gained_us, Relaxed);
    EARLY[2].fetch_max(gained_us, Relaxed);
    early::sent(gained_us);
}

/// For the frame-rate line: what `MUD_PRESENT_EARLY` did.
fn early_line(frames: f64) {
    if !early::armed() {
        return;
    }
    let budget = early::budget_now().unwrap_or(0);
    let e = EARLY.each_ref().map(|n| n.swap(0, Relaxed) as f64);
    tracing::info!(
        "the title's present let go before its frame was sent (MUD_PRESENT_EARLY, {:.1} ms now): {:.0} of {:.0} presents ({:.1} a \
         frame), the title {:.2} ms sooner on average (the longest {:.2} ms; its next frame's input read up to that much \
         sooner), {:.2} ms a frame in all; a submission takes the line {:.2} ms lately",
        budget as f64 / 1000.0,
        e[0],
        e[3],
        e[0] / frames.max(1e-9),
        e[1] / 1000.0 / e[0].max(1.0),
        e[2] / 1000.0,
        e[1] / 1000.0 / frames.max(1e-9),
        PER_RUN_US.load(Relaxed) as f64 / 1000.0,
    );
}

fn number(name: &str) -> Option<usize> {
    std::env::var(name).ok()?.trim().parse().ok()
}

thread_local! {
    /// This is the thread that does what is in the line.
    static OURS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether submissions are prepared by a thread of ours
/// (`MUD_ASYNC_SUBMIT=1`; needs flights with the present sent ahead, as
/// the relay has them, and lists cut at their waits).
pub(super) fn on() -> bool {
    // Diagnostics: on and off while the title runs (`crate::ab`).
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_ASYNC_SUBMIT") {
        return on && started();
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        (std::env::var_os("MUD_ASYNC_SUBMIT").is_some_and(|v| v == "1") || crate::list::thin::wanted()) && started()
    })
}

/// The line is about to be left for the way without it: everything in it is
/// done first. (At a present, by the title's thread that submits.)
#[cfg(feature = "diagnostics")]
pub(super) fn leave() {
    LANE.wait_presents(0);
    LANE.drain();
}

/// Starts the thread, once: whether there is one.
fn started() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if !crate::host::late_free_present() || !super::cuts() {
            tracing::warn!("MUD_ASYNC_SUBMIT=1 needs the relay and lists cut at their waits: submissions are prepared by the thread that makes them");
            return false;
        }
        let worker = || {
            use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
            // SAFETY: this thread's own priority.
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
            crate::cores::keep_on_fast_cores("mudskipper-submit");
            // (Its time on and off the processor in the F2 recording's frame
            // lines, `crate::threadcpu`; 2026-12-13.)
            crate::threadcpu::line_here();
            OURS.set(true);
            let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| LANE.serve()));
            if ended.is_err() {
                // Nothing would ever be sent again, and the title's thread
                // would stand at its next present for good.
                crate::host::fail(format_args!("the thread that prepares and sends submissions panicked"));
            }
        };
        match std::thread::Builder::new().name("mudskipper-submit".into()).spawn(worker) {
            Ok(_) => {
                tracing::info!(
                    frames = frames_most(),
                    runs = runs_most(),
                    "submissions are prepared and sent by a thread of ours, not by the thread that submits (MUD_ASYNC_SUBMIT=1)"
                );
                true
            }
            Err(e) => {
                tracing::warn!(error = %e, "no thread to prepare submissions: the threads that make them do");
                false
            }
        }
    })
}

/// Submissions in the line that the host has not begun
/// (`crate::host::retire` waits for them too).
pub(super) fn queued() -> u64 {
    QUEUED.load(Relaxed)
}

/// Whether anything stands in the line besides the entry being done now:
/// a submission, a signal, a wait or a present of the title's
/// (`crate::host::pace`: a present is held only while nothing does).
pub(super) fn waiting() -> bool {
    !LANE.lock().items.is_empty()
}

/// Something a queue may stand at moved.
pub(super) fn wake() {
    LANE.wake();
}

/// This thread does work the line waits for.
pub(super) fn no_drain_here() {
    OURS.set(true);
}

/// Does `work`, which the line may wait for, as [`no_drain_here`]'s
/// threads do: no drain inside it (`MUD_BAKE_HURRY`, 2026-12-14: a title
/// thread translating lists the line may stand at).
pub(super) fn no_drain_while<R>(work: impl FnOnce() -> R) -> R {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            OURS.set(self.0);
        }
    }
    let _back = Back(OURS.replace(true));
    work()
}

/// Before something that has to see the submissions made so far sent: they
/// are, as far as they are free to run. Not on our own thread, which is
/// inside one of them.
pub(super) fn drain() {
    if OURS.get() {
        return;
    }
    let began = Instant::now();
    LANE.drain();
    let drained = began.elapsed().as_micros() as u64;
    STATS[DRAINING].fetch_add(drained, Relaxed);
    SO_FAR[SO_FAR_DRAINED].fetch_add(drained, Relaxed);
    STATS[DRAINS].fetch_add(1, Relaxed);
}

/// Monotonic submission sequence for R2 prep FIFO ordering.
static PREP_SEQ: AtomicU64 = AtomicU64::new(1);

/// A submission of `lists` to queue `this`.
pub(super) fn submit(this: This, lists: &[This]) {
    let queue = this as usize;
    // (`MUD_PRESENT_EARLY`: the title's lead-in since its present ends.)
    early::submitted();
    let seq = PREP_SEQ.fetch_add(1, Relaxed);
    let behind_wait = LANE.has_wait(queue);
    if crate::list::thin::on() {
        // (For the recording: what in the title's call took its time,
        // `crate::titlecalls::Part`.)
        use crate::titlecalls::{Part, part_span};
        let recordings = {
            let _handing = part_span(Part::ExHandOver);
            crate::list::thin::submitted(lists)
        };
        if recordings.is_empty() {
            return;
        }
        let readying = part_span(Part::ExPrep);
        let claimable = recordings.iter().all(|r| r.claim_prep());
        let prep = crate::host::prep::SubmissionPrep::for_recordings(
            seq,
            queue,
            claimable.then(|| recordings.clone()),
            behind_wait,
        );
        let left = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(recordings.len()));
        // (`MUD_UNFOLD_EARLY`: the parts made by the thread that ends the
        // last list's translation. The recordings are the entry's: weak here.)
        let made = early::unfold_armed().then(|| std::sync::Arc::new(early::Unfolded::new()));
        let weak = std::sync::Arc::downgrade(&recordings);
        for r in recordings.iter() {
            let left = left.clone();
            let prep = prep.clone();
            let made = made.clone();
            let weak = weak.clone();
            r.on_done(move || {
                if left.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) == 1 {
                    prep.mark_ready();
                    if let Some(made) = made {
                        unfold_now(queue, &weak, &prep, &made);
                    }
                }
            });
        }
        drop(readying);
        let before = QUEUED.fetch_add(1, Relaxed);
        STATS[DEPTH].fetch_add(before, Relaxed);
        STATS[DEEPEST].fetch_max(before + 1, Relaxed);
        {
            let _pushing = part_span(Part::ExPush);
            LANE.push(queue, [Job::Lists(queue, recordings, prep, made)]);
        }
        room(before + 1);
        return;
    }
    let jobs = jobs_of(this, lists, None);
    // Attach R2 / M4 prep to the un-waited front `Job::Run` (if any).
    if let Some(Job::Run(_, taken, _)) = jobs.first() {
        let prep = crate::host::prep::SubmissionPrep::for_detached(seq, queue, taken, behind_wait);
        for d in taken {
            d.host().set_prep(prep.clone(), 0);
        }
    }
    let runs = jobs.iter().filter(|j| j.runs()).count() as u64;
    let before = QUEUED.fetch_add(runs, Relaxed);
    STATS[RUNS].fetch_add(runs, Relaxed);
    STATS[DEPTH].fetch_add(before, Relaxed);
    STATS[DEEPEST].fetch_max(before + runs, Relaxed);
    LANE.push(queue, jobs);
    room(before + runs);
}

/// Waits for room in the line, with `queued` submissions in it.
fn room(queued: u64) {
    if queued > runs_most() as u64 {
        let began = Instant::now();
        let _waiting = crate::timeline::span("a submission waits for room in the line");
        LANE.wait_runs(runs_most());
        STATS[ROOM].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
        crate::titlecalls::part(crate::titlecalls::Part::ExRoom, began.elapsed());
    }
}

/// `MUD_UNFOLD_EARLY` (2026-12-14): the last list of a submission to `queue`
/// was translated just now, on this thread; its parts ([`jobs_of`]) are made
/// here unless the line came first ([`early::Unfolded`]). Only on a thread
/// that translates lists (not a title thread that found them translated at
/// its submit call, nor one translating them itself), not with
/// `MUD_SUBMIT_PREP` on (its planning reads the lists until their turn) nor
/// with `MUD_COMPUTE_QUEUE` on (the type of the host list each title list
/// gets next is decided in the order of the submissions). The lists taken
/// are the recordings' lists of ours, which nothing of the title's touches;
/// the parts wait in the submission's entry for its turn.
fn unfold_now(
    queue: usize,
    recordings: &std::sync::Weak<[std::sync::Arc<crate::list::thin::Recording>]>,
    prep: &std::sync::Arc<crate::host::prep::SubmissionPrep>,
    made: &early::Unfolded<Job>,
) {
    if !early::unfold_on() {
        return;
    }
    let why_not = if !crate::list::thin::translating() {
        Some(early::U_NOT_TRANSLATOR)
    } else if crate::host::prep::on() {
        Some(early::U_PREP)
    } else if crate::host::cq::stage() != 0 {
        Some(early::U_QUEUES)
    } else {
        None
    };
    if let Some(why) = why_not {
        early::UNFOLDS[why].fetch_add(1, Relaxed);
        return;
    }
    let Some(recordings) = recordings.upgrade() else {
        return;
    };
    let began = Instant::now();
    let done = made.make(|| {
        prep.before_unfold();
        let lists: Vec<This> = recordings.iter().map(|r| r.back()).collect();
        jobs_of(queue as This, &lists, Some(prep.clone()))
    });
    if done {
        early::UNFOLDS[early::U_MADE].fetch_add(1, Relaxed);
        early::UNFOLDS[early::U_MADE_US].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
    }
}

/// What a submission of `lists` is in the line.
fn jobs_of(this: This, lists: &[This], prep: Option<std::sync::Arc<crate::host::prep::SubmissionPrep>>) -> Vec<Job> {
    let queue = this as usize;
    // In one piece up to the first list that waits for a memory value, as
    // `super::submit_cut` runs them; the rest part by part.
    let first = lists.iter().position(|&l| crate::list::cut_list(l)).unwrap_or(lists.len());
    #[cfg(feature = "diagnostics")]
    crate::capture::op(queue, || {
        let named: Vec<String> = lists
            .iter()
            .map(|&l| match crate::list::host_list(l) {
                Some(h) => format!("{:#x}", std::ptr::from_ref(h) as usize),
                None => format!("title {l:?}"),
            })
            .collect();
        format!(
            "SUBMIT queue kind {} lists {named:?} to the line (the first {first} in one piece)",
            super::queue(this).kind
        )
    });
    let mut jobs: Vec<Job> = Vec::new();
    let mut part_idx = 0usize;
    if first > 0 {
        let (taken, order) = crate::list::detach(&lists[..first]);
        if let Some(prep) = &prep {
            for d in &taken {
                d.host().set_prep(prep.clone(), part_idx);
            }
        }
        jobs.push(Job::Run(queue, taken, order));
    }
    if first < lists.len() {
        for (waits, taken, order) in crate::list::detach_parts(&lists[first..]) {
            if !waits.is_empty() {
                part_idx += 1;
            }
            if let Some(prep) = &prep {
                for d in &taken {
                    d.host().set_prep(prep.clone(), part_idx);
                }
            }
            jobs.extend(waits.into_iter().map(Job::Value));
            jobs.push(Job::Run(queue, taken, order));
        }
    }
    jobs
}

/// A signal of queue `this`: behind what it has in the line; if that is
/// nothing, behind the flights in the air, or now.
pub(super) fn signal(this: This, fence: This, value: u64) {
    let fence = fence as usize;
    LANE.push_behind(this as usize, false, Job::Signal(fence, value), || {
        if !crate::host::late_signal(fence, value) {
            crate::fence::set(fence as This, value);
        }
    });
}

/// Queue `this` waits for `fence`: nothing if it has nothing in the line and
/// the fence is there already.
pub(super) fn wait(this: This, fence: This, value: u64) {
    let always = crate::fence::completed(fence) < value;
    LANE.push_behind(this as usize, always, Job::Wait(fence as usize, value), || {});
}

/// A present on queue `this` of `texture`, in the state the lists recorded so
/// far leave it in.
pub(super) fn present(
    this: This,
    texture: Option<(std::sync::Arc<crate::resource::HostTexture>, u32)>,
    overlay: Option<(std::sync::Arc<crate::resource::HostTexture>, u32)>,
    shown: super::Shown,
) {
    QUEUED.fetch_add(1, Relaxed);
    STATS[PRESENTS].fetch_add(1, Relaxed);
    // (`MUD_PRESENT_EARLY`'s guard: the frame the title was let go early
    // from should be sent before it presents again.)
    if early::armed() && LANE.early_unsent() {
        early::guard(early::G_OUTRAN);
    }
    LANE.push(this as usize, [Job::Present(texture, overlay, shown)]);
    let began = Instant::now();
    let _waiting = crate::timeline::span("a present waits for the one before it to be sent");
    let let_go = match early::budget_now() {
        Some(budget) => {
            EARLY[3].fetch_add(1, Relaxed);
            let early = LANE.wait_presents_early(frames_most(), budget, || PER_RUN_US.load(Relaxed));
            if early {
                EARLY[0].fetch_add(1, Relaxed);
            }
            early.then_some(budget)
        }
        None => {
            LANE.wait_presents(frames_most());
            None
        }
    };
    // (The title's lead-in to its next frame's work begins: let go early by
    // the budget, or once its frame was sent.)
    early::released(let_go);
    let waited = began.elapsed().as_micros() as u64;
    // (`MUD_INPUT_LATE`, `crate::lowlag`: one load when off.)
    crate::lowlag::title_waited(waited);
    STATS[AT_PRESENT].fetch_add(waited, Relaxed);
    HELD_AT_PRESENTS.fetch_add(waited, Relaxed);
}

/// The microseconds the title's threads have waited at presents for the
/// line so far (not emptied at the frame-rate line, as `STATS` is: for each
/// frame's line of the recording, `crate::overlay::record`).
static HELD_AT_PRESENTS: AtomicU64 = AtomicU64::new(0);

/// [`HELD_AT_PRESENTS`].
pub(super) fn held_at_presents() -> u64 {
    HELD_AT_PRESENTS.load(Relaxed)
}

/// For the frame-rate line.
pub(super) fn line(frames: f64) {
    let s: Vec<f64> = STATS.iter().map(|s| s.swap(0, Relaxed) as f64).collect();
    let ms = |i: usize| s[i] / 1000.0 / frames;
    tracing::info!(
        "submissions prepared by a thread of ours, per frame (MUD_ASYNC_SUBMIT): {:.1} in {:.1} presents, {:.1} in the line \
         when one was added (at most {:.0}); that thread worked {:.1} ms; threads of the title waited {:.1} ms for room in the \
         line, {:.1} ms at presents, {:.1} ms in {:.1} drains; waits not met at a present {:.2}; {:.1} of the \
         submissions were prepared together with the one before them (MUD_JOIN_PARTS)",
        s[RUNS] / frames,
        s[PRESENTS] / frames,
        s[DEPTH] / s[RUNS].max(1.0),
        s[DEEPEST],
        ms(BUSY),
        ms(ROOM),
        ms(AT_PRESENT),
        ms(DRAINING),
        s[DRAINS] / frames,
        s[FORCED] / frames,
        s[JOINED] / frames
    );
    early_line(frames);
    early::line(frames);
    if let Some(text) = oncpu::text(frames) {
        tracing::info!("{text}");
    }
    // (The lists' steps by part: `crate::host::lists_steps_line`.)
    crate::host::lists_steps_line(frames);
    let c: Vec<f64> = CHOOSING.iter().map(|n| n.swap(0, Relaxed) as f64 / 1e6 / frames.max(1e-9)).collect();
    let parts = c[CHOOSE_HEADS] + c[CHOOSE_UNFOLD] + c[CHOOSE_ALONG] + c[CHOOSE_MARKS];
    tracing::info!(
        "the line's thread choosing per frame: {:.2} ms; of it the queues' first entries looked at {:.2}, entries unfolded (their \
         early work let go first) {:.2}, entries taken along (their checks) {:.2}, the marks and floors of what goes {:.2}, the \
         rest {:.2}; host lists handed to the title's lists {:.1} as they waited (MUD_HAND_LAZY {}), {:.1} opened and closed for it; {}",
        c[CHOOSE_ALL],
        c[CHOOSE_HEADS],
        c[CHOOSE_UNFOLD],
        c[CHOOSE_ALONG],
        c[CHOOSE_MARKS],
        (c[CHOOSE_ALL] - parts).max(0.0),
        crate::list::HANDED[0].swap(0, Relaxed) as f64 / frames.max(1e-9),
        if crate::list::hand_lazily() { "on" } else { "off" },
        crate::list::HANDED[1].swap(0, Relaxed) as f64 / frames.max(1e-9),
        crate::host::card_steps::card_steps_split_text(frames),
    );
    let across = ACROSS.swap(0, Relaxed);
    if join_queues() || crate::ab::bit("MUD_JOIN_QUEUES").is_some() {
        tracing::info!(
            "passes that went on with another queue's entries once theirs had nothing more (MUD_JOIN_QUEUES {}): {:.1} a frame",
            if join_queues() { "on" } else { "off" },
            across as f64 / frames.max(1e-9),
        );
    }
    if crate::host::joins().0 >= 2 {
        let e: Vec<f64> = JOIN_ENDS.iter().map(|s| s.swap(0, Relaxed) as f64 / frames).collect();
        let (most, most_lists) = crate::host::joins();
        tracing::info!(
            "what ended the parts prepared together, per frame: nothing more of the queue in the line {:.1}, lists not \
             translated yet {:.1}, a wait for a memory value not met {:.1}, a fence wait not met {:.1}, {most} parts \
             (MUD_JOIN_PARTS) {:.1}, {most_lists} lists (MUD_JOIN_LISTS) {:.1}, a buffer copy or a step of ours on the CPU \
             {:.1}, CPU reads of what the parts before write {:.1}, a present {:.1}, other {:.1}",
            e[END_EMPTY],
            e[END_UNTRANSLATED],
            e[END_VALUE],
            e[END_FENCE],
            e[END_PARTS],
            e[END_LISTS],
            e[END_CPU_STEP],
            e[END_READS],
            e[END_PRESENT],
            e[END_OTHER],
        );
        let b: Vec<f64> = BORROW.iter().map(|s| s.swap(0, Relaxed) as f64).collect();
        let stops: Vec<f64> = BORROW_STOPS.iter().map(|s| s.swap(0, Relaxed) as f64 / frames).collect();
        tracing::info!(
            "waits for memory values that ended a pass, per frame: {:.1}; of them written by another queue's part already in \
             the line {:.1} ({:.1} of its entries up to it on average); taken along after those entries (MUD_JOIN_BORROW=1) \
             {:.1}, stopped {:.1} (by a wait not met {:.1}, a fence {:.1}, {most} parts {:.1}, {most_lists} lists {:.1}, a step \
             on the CPU {:.1}, CPU reads {:.1})",
            b[B_SEEN] / frames,
            b[B_FOUND] / frames,
            b[B_ENTRIES] / b[B_FOUND].max(1.0),
            b[B_TAKEN] / frames,
            b[B_STOPPED] / frames,
            stops[END_VALUE],
            stops[END_FENCE],
            stops[END_PARTS],
            stops[END_LISTS],
            stops[END_CPU_STEP],
            stops[END_READS],
        );
        let r = crate::host::join_reads_take().map(|n| n as f64 / frames);
        tracing::info!(
            "parts not prepared with those before them for a step of theirs on the CPU that reads what those write, per frame, \
             by the step: a fill of upload memory {:.1}, a texture's upload {:.1}, a buffer copy {:.1}, a copy at its place \
             {:.1}, what a copy at its place writes {:.1}",
            r[0],
            r[1],
            r[2],
            r[3],
            r[4]
        );
    }
    let stood: Vec<f64> = STOOD.iter().map(|s| s.swap(0, Relaxed) as f64 / 1000.0 / frames).collect();
    tracing::info!(
        "the line's thread stood with nothing free to run, per frame: {:.1} ms with nothing in the line (the title had not \
         submitted), {:.1} ms at lists not yet translated (MUD_THIN), {:.1} ms at a queue's fence, {:.1} ms at a value in \
         memory, {:.1} ms at something else",
        stood[STOOD_EMPTY],
        stood[STOOD_LISTS],
        stood[STOOD_FENCE],
        stood[STOOD_VALUE],
        stood[STOOD_OTHER]
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    type Log = Arc<Mutex<Vec<String>>>;

    /// A job of a test: what it stands at, and what it does.
    enum T {
        /// Stands until the fence has the value.
        Wait(usize, u64),
        Run(&'static str, Log),
        /// Runs once the gate is open: a submission that takes long.
        Slow(&'static str, Log, Arc<(Mutex<bool>, Condvar)>),
        Signal(usize, u64, Log),
        Present(&'static str, Log),
        /// Takes others of its kind, waits that are met, and signals along.
        Group(Vec<&'static str>, Log, Vec<(usize, u64)>),
        /// A wait for a memory value: met in a group that has a part of that
        /// name (it writes it); free to go alone otherwise.
        Value(&'static str),
        /// Stands for a group of that name; the line it is in.
        Folded(&'static str, Log, Arc<Lane<T>>),
        /// Stands for a group of that name, whose parts may have been made
        /// ahead of its turn (`MUD_UNFOLD_EARLY`); else the line makes them,
        /// named so.
        Early(&'static str, Log, Arc<early::Unfolded<T>>),
    }

    impl Work for T {
        type Ask = (usize, u64);
        fn ask(&self) -> Option<(usize, u64)> {
            match self {
                &T::Wait(fence, value) => Some((fence, value)),
                _ => None,
            }
        }
        fn met(ask: &(usize, u64)) -> bool {
            crate::fence::completed(ask.0 as This) >= ask.1
        }
        fn shows(&self) -> bool {
            matches!(self, T::Present(..))
        }
        fn runs(&self) -> bool {
            matches!(self, T::Run(..) | T::Slow(..) | T::Group(..) | T::Folded(..) | T::Early(..))
        }
        fn folded(&self) -> bool {
            matches!(self, T::Folded(..) | T::Early(..))
        }
        fn unfold(self) -> Vec<T> {
            match self {
                T::Folded(name, log, _) => vec![T::Group(vec![name], log, Vec::new())],
                T::Early(name, log, made) => {
                    made.take().unwrap_or_else(|| vec![T::Group(vec![if name == "a" { "a by the line" } else { name }], log, Vec::new())])
                }
                other => vec![other],
            }
        }
        fn before_unfold(&self) {
            if let T::Folded(name, log, lane) = self {
                let free = lane.state.try_lock().is_ok();
                log.lock().unwrap().push(format!("{name} {}", if free { "free" } else { "under the line's lock" }));
            }
            if let T::Early(_, _, made) = self {
                made.claim();
            }
        }
        fn early_safe(&self) -> Option<bool> {
            CARD_RAN.get()
        }
        fn take_along(&mut self, next: T) -> Result<bool, T> {
            let T::Group(names, _, signals) = self else {
                return Err(next);
            };
            match next {
                T::Group(more, ..) if names.len() < 3 => {
                    names.extend(more);
                    Ok(true)
                }
                T::Wait(f, v) if crate::fence::completed(f as This) >= v || signals.contains(&(f, v)) => Ok(false),
                T::Signal(f, v, _) => {
                    signals.push((f, v));
                    Ok(false)
                }
                T::Value(label) if names.contains(&label) => Ok(false),
                other => Err(other),
            }
        }
        fn borrows(&self) -> bool {
            matches!(self, T::Value(_))
        }
        fn meets(&self, wait: &T) -> bool {
            matches!((self, wait), (T::Group(names, ..), T::Value(label)) if names.contains(label))
        }
        fn borrow_on() -> bool {
            BORROW_HERE.get()
        }
        fn join_queues() -> bool {
            QUEUES_HERE.get()
        }
        fn borrow_seen(queue: usize, _wait: &T, writer: Option<(usize, usize)>) {
            SEEN.with(|s| s.borrow_mut().push((queue, writer)));
        }
        fn borrow_done(taken: bool) {
            DONE.with(|d| d.borrow_mut().push(taken));
        }
        fn go(self, forced: bool) {
            match self {
                T::Value(_) | T::Folded(..) | T::Early(..) => {}
                T::Wait(..) => {
                    if forced {
                        FORCED_HERE.with(|f| f.set(f.get() + 1));
                    }
                }
                T::Run(name, log) | T::Present(name, log) => log.lock().unwrap().push(name.into()),
                T::Slow(name, log, gate) => {
                    let mut open = gate.0.lock().unwrap();
                    while !*open {
                        open = gate.1.wait(open).unwrap();
                    }
                    log.lock().unwrap().push(name.into());
                }
                T::Signal(fence, value, log) => {
                    log.lock().unwrap().push(format!("signal {value}"));
                    crate::fence::set(fence as This, value);
                }
                T::Group(names, log, signals) => {
                    log.lock().unwrap().push(names.join("+"));
                    for (fence, value) in signals {
                        crate::fence::set(fence as This, value);
                    }
                }
            }
        }
        fn mark_now() -> u64 {
            NOW.get()
        }
        fn mark_later() -> u64 {
            LATER.get()
        }
        fn marked(&mut self, mark: u64) {
            let name = match self {
                T::Run(name, _) | T::Slow(name, ..) => name.to_string(),
                T::Group(names, ..) => names.join("+"),
                _ => "?".into(),
            };
            MARKS.with(|m| m.borrow_mut().push((name, mark)));
        }
        fn prep_wait_passed(queue: usize) {
            PREP_FLOORS.with(|p| p.borrow_mut().push(queue));
        }
    }

    thread_local! {
        static FORCED_HERE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        /// What [`Work::mark_now`] and [`Work::mark_later`] give in a test.
        static NOW: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        static LATER: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// The marks submissions were done with, by name.
        static MARKS: std::cell::RefCell<Vec<(String, u64)>> = const { std::cell::RefCell::new(Vec::new()) };
        /// Queues that passed a `raises()` wait (`Work::prep_wait_passed`).
        static PREP_FLOORS: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
        /// [`Work::borrow_on`] in a test, and what the line said of the
        /// waits that ended a taking along and of the borrowings.
        static BORROW_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static QUEUES_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static SEEN: std::cell::RefCell<Vec<(usize, Option<(usize, usize)>)>> = const { std::cell::RefCell::new(Vec::new()) };
        static DONE: std::cell::RefCell<Vec<bool>> = const { std::cell::RefCell::new(Vec::new()) };
        /// What [`Work::early_safe`] says of a present in a test.
        static CARD_RAN: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(Some(true)) };
    }

    /// `MUD_UNFOLD_EARLY`: parts made ahead of their submission's turn, the
    /// later submission's first, are done in the title's order all the same;
    /// a submission whose parts nobody made early is unfolded by the line.
    #[test]
    fn parts_made_early_keep_the_titles_order() {
        let log: Log = Default::default();
        let part = |name| T::Group(vec![name], log.clone(), Vec::new());
        let (a, b) = (Arc::new(early::Unfolded::new()), Arc::new(early::Unfolded::new()));
        let lane = Lane::new();
        lane.push(1, [T::Early("a", log.clone(), a.clone())]);
        lane.push(2, [T::Run("other queue", log.clone())]);
        lane.push(1, [T::Early("b", log.clone(), b.clone()), part("c")]);
        // b's translation ended first: its parts are made now, a's not.
        assert!(b.make(|| vec![part("b made early")]));
        look(&lane);
        assert_eq!(*log.lock().unwrap(), ["a by the line+b made early+c", "other queue"]);
        assert!(!a.make(|| panic!("the line made a's")), "the line came first");
        let state = lane.lock();
        assert_eq!((state.runs, state.items.len()), (0, 0));
    }

    /// `MUD_PRESENT_EARLY`'s guard: never let go early while an earlier frame
    /// is in the line, nor while the card has not run the frame before; let go
    /// as without the switch once the present is sent.
    #[test]
    fn an_early_present_is_held_for_an_earlier_frame_and_the_card() {
        let log: Log = Default::default();
        // Two frames in the line (`MUD_SUBMIT_FRAMES=1`): not early, even
        // with nothing before the newer present.
        let lane = Lane::new();
        lane.push(1, [T::Present("frame 1", log.clone())]);
        lane.push(1, [T::Present("frame 2", log.clone())]);
        let lane: &'static Lane<T> = Box::leak(Box::new(lane));
        let opener = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(20));
            let limit = lane.lock().next;
            // (Only the first goes: the second is the one waited for, and
            // stays.)
            lane.step(limit);
        });
        assert!(!lane.wait_presents_early(1, 8000, || 1), "returned as without the switch");
        opener.join().unwrap();
        assert!(lane.lock().early.is_empty());
        // The card has not run the frame before: held until the present is
        // sent.
        CARD_RAN.set(Some(false));
        let lane: &'static Lane<T> = Box::leak(Box::new(Lane::new()));
        lane.push(1, [T::Present("held", log.clone())]);
        let sender = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(20));
            look(lane);
        });
        assert!(!lane.wait_presents_early(0, 8000, || 1));
        sender.join().unwrap();
        // Not known: let go.
        CARD_RAN.set(None);
        let lane = Lane::new();
        lane.push(1, [T::Present("unknown", log.clone())]);
        assert!(lane.wait_presents_early(0, 8000, || 1));
        CARD_RAN.set(Some(true));
    }

    /// What is prepared ahead is waited for before its parts take its place,
    /// alone in the line or behind a submission that takes it along, and not
    /// under the line's lock: what that waits for may wait for a thread that
    /// wants it.
    #[test]
    fn who_waits_for_a_folded_one_does_not_hold_the_line() {
        let log: Log = Default::default();
        let lane = Arc::new(Lane::new());
        lane.push(1, [T::Folded("a", log.clone(), lane.clone()), T::Folded("b", log.clone(), lane.clone())]);
        look(&lane);
        assert_eq!(*log.lock().unwrap(), ["a free", "b free", "a+b"]);
    }

    /// A wait for a memory value that ends a taking along: the line finds
    /// the other queue's part that writes it, and with the switch takes that
    /// queue's entries along up to it, then the wait and what follows; the
    /// other queue's order is kept, a frame's present is not passed, and
    /// what cannot be taken stays at its place.
    #[test]
    fn a_wait_takes_in_the_other_queues_part_that_writes_it() {
        let log: Log = Default::default();
        let part = |name| T::Group(vec![name], log.clone(), Vec::new());
        let fill = |lane: &Lane<T>| {
            lane.push(1, [part("a"), T::Value("wX"), part("b")]);
            lane.push(2, [part("c"), part("wX"), part("d")]);
        };
        // Without the switch: said, not taken.
        BORROW_HERE.set(false);
        let lane = Lane::new();
        fill(&lane);
        look(&lane);
        assert_eq!(SEEN.take(), [(1, Some((2, 2)))]);
        assert!(DONE.take().is_empty());
        assert_eq!(*log.lock().unwrap(), ["a", "b", "c+wX+d"]);
        log.lock().unwrap().clear();
        // With it: the other queue's entries up to the writer, the wait, then
        // the rest of the queue (three parts at most in a group here).
        BORROW_HERE.set(true);
        let lane = Lane::new();
        fill(&lane);
        look(&lane);
        assert_eq!(SEEN.take(), [(1, Some((2, 2)))]);
        assert_eq!(DONE.take(), [true]);
        assert_eq!(*log.lock().unwrap(), ["a+c+wX", "b", "d"]);
        let state = lane.lock();
        assert_eq!((state.runs, state.items.len()), (0, 0));
        drop(state);
        log.lock().unwrap().clear();
        // Nothing writes it: said, and the queue goes on alone.
        let lane = Lane::new();
        lane.push(1, [part("a"), T::Value("wY"), part("b")]);
        lane.push(2, [part("c")]);
        look(&lane);
        assert_eq!(SEEN.take(), [(1, None)]);
        assert!(DONE.take().is_empty());
        assert_eq!(*log.lock().unwrap(), ["a", "b", "c"]);
        log.lock().unwrap().clear();
        // The writer is behind a present: not looked at.
        let lane = Lane::new();
        lane.push(1, [part("a"), T::Value("wX"), part("b")]);
        lane.push(2, [T::Present("present", log.clone()), part("wX")]);
        look(&lane);
        assert_eq!(SEEN.take(), [(1, None)]);
        assert_eq!(*log.lock().unwrap(), ["a", "b", "present", "wX"]);
        log.lock().unwrap().clear();
        // The other queue stands at a fence before the writer: taking stops
        // there, the wait is not taken, every entry stays at its place.
        let f = fence();
        let lane = Lane::new();
        lane.push(1, [part("a"), T::Value("wX"), part("b")]);
        lane.push(2, [T::Wait(f, 9), part("wX")]);
        let limit = lane.lock().next;
        lane.look(limit);
        assert_eq!(SEEN.take(), [(1, Some((2, 2)))]);
        assert_eq!(DONE.take(), [false]);
        assert_eq!(*log.lock().unwrap(), ["a", "b"]);
        crate::fence::set(f as This, 9);
        look(&lane);
        assert_eq!(*log.lock().unwrap(), ["a", "b", "wX"]);
        let state = lane.lock();
        assert_eq!((state.runs, state.items.len()), (0, 0));
        drop(state);
        log.lock().unwrap().clear();
        // Taken part way (the group is full before the writer): what was
        // taken stays taken, the rest at its place, in the queue's order.
        let lane = Lane::new();
        lane.push(1, [part("a"), part("a2"), T::Value("wX"), part("b")]);
        lane.push(2, [part("c"), part("wX")]);
        look(&lane);
        assert_eq!(DONE.take(), [false]);
        SEEN.take();
        assert_eq!(*log.lock().unwrap(), ["a+a2+c", "b", "wX"]);
        BORROW_HERE.set(false);
    }

    /// Renderer port #7: a submission is done with the mark taken when it
    /// was put in the line, or, behind a wait of its queue, at least the one
    /// taken when that wait went (what is behind a wait may be written only
    /// before it is met); one taken along with others, the highest of all.
    #[test]
    fn a_submission_needs_what_was_written_before_it_and_its_queues_waits() {
        let lane = Lane::new();
        let log: Log = Default::default();
        let f = fence();
        let run = |name| T::Run(name, log.clone());
        NOW.set(5);
        lane.push(1, [run("a")]);
        NOW.set(6);
        lane.push(1, [T::Wait(f, 1), run("b")]);
        look(&lane);
        assert_eq!(MARKS.take(), [("a".to_string(), 5)], "b stands at its wait");
        // The wait is met later; what b reads may have been written just
        // before that.
        LATER.set(9);
        crate::fence::set(f as This, 1);
        look(&lane);
        assert_eq!(MARKS.take(), [("b".to_string(), 9)]);
        // Another queue went past no wait; this one did, for good.
        NOW.set(7);
        lane.push(2, [run("c")]);
        NOW.set(3);
        lane.push(1, [run("d")]);
        look(&lane);
        assert_eq!(MARKS.take(), [("c".to_string(), 7), ("d".to_string(), 9)]);
        // Taken along: a met wait between two parts raises them both.
        let part = |name| T::Group(vec![name], log.clone(), Vec::new());
        NOW.set(10);
        LATER.set(12);
        lane.push(3, [part("x"), T::Wait(f, 1), part("y")]);
        look(&lane);
        assert_eq!(MARKS.take(), [("x+y".to_string(), 12)]);
        // A present is no submission: it is told no mark.
        lane.push(3, [T::Present("present", log.clone())]);
        look(&lane);
        assert!(MARKS.take().is_empty());
        assert_eq!(*log.lock().unwrap(), ["a", "b", "c", "d", "x+y", "present"]);
    }

    fn fence() -> usize {
        let mut f = std::ptr::null();
        assert_eq!(crate::fence::create(std::ptr::null(), 0, 0, &crate::fence::FENCE_IIDS[0], &mut f), super::super::S_OK);
        f as usize
    }

    fn value(f: usize) -> u64 {
        crate::fence::completed(f as This)
    }

    fn look(lane: &Lane<T>) {
        let limit = lane.lock().next;
        lane.look(limit);
    }

    /// A queue's order is kept, a wait for another queue's signal holds only
    /// what is behind it on its own queue, and the oldest goes first.
    #[test]
    fn queues_keep_their_order_and_wait_for_each_others_fences() {
        let lane = Lane::new();
        let log: Log = Default::default();
        let f = fence();
        let run = |name| T::Run(name, log.clone());
        // The compute queue waits for what the graphics queue signals later.
        lane.push(2, [T::Wait(f, 1), run("compute")]);
        lane.push(1, [run("draw 1")]);
        lane.push_behind(1, false, T::Signal(f, 1, log.clone()), || panic!("the queue is not empty"));
        lane.push(1, [run("draw 2")]);
        look(&lane);
        assert_eq!(*log.lock().unwrap(), ["draw 1", "signal 1", "compute", "draw 2"]);
        assert_eq!(value(f), 1);
        // Nothing in the line: a signal is at once.
        let mut done = false;
        lane.push_behind(1, false, T::Signal(f, 2, log.clone()), || done = true);
        assert!(done);
    }

    /// A submission takes what follows it in its queue along, up to what it
    /// cannot take, which stays at its place; the counts come out even.
    /// `MUD_JOIN_QUEUES`: once its queue has nothing more, a pass goes on
    /// with another queue's first entry that is free to run, never a present
    /// nor one that waits; without the switch each queue has its own passes.
    #[test]
    fn with_join_queues_a_pass_goes_on_with_another_queues_free_entries() {
        let log: Log = Default::default();
        let part = |name| T::Group(vec![name], log.clone(), Vec::new());
        let f = fence();
        let run = |lane: &Lane<T>| {
            look(lane);
            std::mem::take(&mut *log.lock().unwrap())
        };
        // Without it: one pass a queue.
        QUEUES_HERE.set(false);
        let lane = Lane::new();
        lane.push(1, [part("a")]);
        lane.push(2, [part("c"), part("d")]);
        assert_eq!(run(&lane), ["a", "c+d"]);
        // With it: queue 1's pass goes on with queue 2's entries (three
        // parts at most in a group here).
        QUEUES_HERE.set(true);
        let lane = Lane::new();
        lane.push(1, [part("a")]);
        lane.push(2, [part("c"), part("d"), part("e")]);
        assert_eq!(run(&lane), ["a+c+d", "e"]);
        // Not a queue whose first entry waits for what is not met; the pass
        // ends, and that queue goes when its wait is met.
        let lane = Lane::new();
        lane.push(1, [part("a")]);
        lane.push(2, [T::Wait(f, 5), part("held")]);
        assert_eq!(run(&lane), ["a"]);
        crate::fence::set(f as This, 5);
        assert_eq!(run(&lane), ["held"]);
        // Nor a present: it comes behind everything before it.
        let lane = Lane::new();
        lane.push(1, [part("a")]);
        lane.push(2, [T::Present("present", log.clone()), part("after")]);
        assert_eq!(run(&lane), ["a", "present", "after"]);
        let state = lane.lock();
        assert_eq!((state.presents, state.runs, state.items.len()), (0, 0, 0));
        drop(state);
        QUEUES_HERE.set(false);
    }

    #[test]
    fn submissions_take_those_behind_them_along() {
        let lane = Lane::new();
        let log: Log = Default::default();
        let f = fence();
        let part = |name| T::Group(vec![name], log.clone(), Vec::new());
        lane.push(1, [part("a"), T::Wait(f, 0), part("b")]);
        lane.push(2, [part("other queue"), T::Wait(f, 1), part("behind a's signal")]);
        lane.push(1, [T::Signal(f, 1, log.clone()), T::Wait(f, 1), part("c"), part("d")]);
        lane.push(1, [T::Wait(f, 9), part("held"), T::Present("present", log.clone()), part("next frame")]);
        // What came after the look was asked for is not touched.
        let limit = lane.lock().next;
        lane.push(1, [part("later")]);
        lane.look(limit);
        assert_eq!(
            *log.lock().unwrap(),
            ["a+b+c", "other queue+behind a's signal", "d", "held", "present", "next frame"],
            "{:?}",
            lane.lock().items.len()
        );
        look(&lane);
        assert_eq!(log.lock().unwrap().last().unwrap(), "later");
        let state = lane.lock();
        assert_eq!((state.presents, state.runs, state.items.len()), (0, 0, 0));
    }

    /// A wait that nothing meets holds its queue until a present, which
    /// comes behind everything given before it and before what comes after.
    #[test]
    fn a_present_goes_behind_everything_before_it_met_or_not() {
        let lane = Lane::new();
        let log: Log = Default::default();
        let f = fence();
        let run = |name| T::Run(name, log.clone());
        lane.push(2, [T::Wait(f, 9), run("held")]);
        lane.push(1, [run("draw")]);
        look(&lane);
        assert_eq!(*log.lock().unwrap(), ["draw"], "the wait holds its queue and no other");
        lane.push(1, [T::Present("present", log.clone())]);
        lane.push(1, [run("next frame")]);
        lane.push(2, [T::Wait(f, 10), run("held again")]);
        look(&lane);
        assert_eq!(*log.lock().unwrap(), ["draw", "held", "present", "next frame"]);
        assert_eq!(FORCED_HERE.get(), 1);
        // The second wait is met by a signal of the CPU.
        crate::fence::set(f as This, 10);
        look(&lane);
        assert_eq!(log.lock().unwrap().last().unwrap(), "held again");
        assert_eq!(FORCED_HERE.get(), 1);
        let state = lane.lock();
        assert_eq!((state.presents, state.runs, state.items.len()), (0, 0, 0));
    }

    /// `MUD_PRESENT_EARLY`: the switch's text, and when the title is let go.
    #[test]
    fn an_early_present_waits_for_the_last_submission_or_the_budget() {
        // (The switch's text: `early`'s tests.)
        // Only what is being done is left: the frame's last submission began.
        assert!(early_enough(0, true, false, 9000, 2000));
        assert!(early_enough(0, false, false, 0, 2000));
        // Never past a wait not met.
        assert!(!early_enough(0, true, true, 100, 2000));
        // Submissions left: by their cost, once it is known.
        assert!(!early_enough(1, false, false, 0, 2000), "not measured yet");
        assert!(early_enough(1, false, false, 1500, 2000));
        assert!(!early_enough(1, true, false, 1500, 2000), "half of the one being done counts too");
        assert!(!early_enough(3, false, false, 1000, 2000));
    }

    /// With the thread: the title is let go while the frame's last
    /// submission is being prepared, not before; what it gives next goes
    /// behind it and the present, and the gain is told when the present is
    /// sent.
    #[test]
    fn an_early_present_lets_the_title_go_during_the_last_submission() {
        let lane: &'static Lane<T> = Box::leak(Box::new(Lane::new()));
        std::thread::spawn(|| lane.serve());
        let log: Log = Default::default();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        lane.push(1, [T::Run("first", log.clone()), T::Slow("last", log.clone(), gate.clone())]);
        lane.push(1, [T::Present("present", log.clone())]);
        // 5 ms a submission against 2 ms allowed: only once the last began.
        assert!(lane.wait_presents_early(0, 2000, || 5000));
        assert_eq!(*log.lock().unwrap(), ["first"]);
        assert_eq!(lane.lock().early.len(), 1);
        lane.push(1, [T::Run("next frame", log.clone())]);
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
        lane.drain();
        assert_eq!(*log.lock().unwrap(), ["first", "last", "present", "next frame"]);
        assert!(lane.lock().early.is_empty(), "told when the present was sent");
        // Nothing before the present: as without the switch.
        lane.push(1, [T::Present("present 2", log.clone())]);
        while lane.lock().presents > 0 {
            std::thread::yield_now();
        }
        assert!(!lane.wait_presents_early(0, 2000, || 5000));
    }

    /// With the thread: a fence behind a submission is not reached before the
    /// submission has been done, presents hold the title back a frame later,
    /// and a drain comes back when everything was done.
    #[test]
    fn the_title_goes_on_and_is_told_in_order() {
        let lane: &'static Lane<T> = Box::leak(Box::new(Lane::new()));
        std::thread::spawn(|| lane.serve());
        let log: Log = Default::default();
        let f = fence();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        lane.push(1, [T::Slow("slow", log.clone(), gate.clone())]);
        lane.push_behind(1, false, T::Signal(f, 1, log.clone()), || panic!("behind the submission"));
        lane.push(1, [T::Present("present 1", log.clone())]);
        // One present may be in the line: this returns with it there.
        lane.wait_presents(1);
        assert_eq!(value(f), 0);
        assert!(log.lock().unwrap().is_empty());
        // A fence behind a submission being done (no longer in the line).
        while lane.lock().running.is_none() {
            std::thread::yield_now();
        }
        lane.push(1, [T::Run("second", log.clone())]);
        lane.push(1, [T::Present("present 2", log.clone())]);
        let opener = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                *gate.0.lock().unwrap() = true;
                gate.1.notify_all();
            })
        };
        lane.wait_presents(1);
        assert!(value(f) == 1, "the first frame was done");
        lane.drain();
        assert_eq!(*log.lock().unwrap(), ["slow", "signal 1", "present 1", "second", "present 2"]);
        opener.join().unwrap();
        // A wait the CPU meets without telling anybody; a drain does not
        // stand at it.
        lane.push(1, [T::Wait(f, 5), T::Run("after the wait", log.clone())]);
        lane.drain();
        assert_eq!(log.lock().unwrap().len(), 5);
        lane.wait_runs(0);
        crate::fence::set(f as This, 5);
        while log.lock().unwrap().len() < 6 {
            std::thread::yield_now();
        }
    }

    /// R2 wait-floor and `has_wait`: a queued wait is visible per queue, and
    /// passing a `raises()` wait notifies `prep_wait_passed` for that queue alone.
    #[test]
    fn r2_wait_floor_raises_per_queue_and_has_wait_tracks_queued_waits() {
        PREP_FLOORS.take();
        let lane = Lane::new();
        let log: Log = Default::default();
        let f = fence();
        let run = |name| T::Run(name, log.clone());
        assert!(!lane.has_wait(1));
        lane.push(1, [T::Wait(f, 1), run("behind_wait")]);
        lane.push(2, [run("other_queue")]);
        assert!(lane.has_wait(1));
        assert!(!lane.has_wait(2));
        look(&lane);
        assert!(lane.has_wait(1), "wait is still unmet");
        assert!(PREP_FLOORS.take().is_empty());
        assert_eq!(*log.lock().unwrap(), ["other_queue"]);

        crate::fence::set(f as This, 1);
        look(&lane);
        assert!(!lane.has_wait(1));
        assert_eq!(PREP_FLOORS.take(), [1]);
        assert_eq!(*log.lock().unwrap(), ["other_queue", "behind_wait"]);
    }
}
