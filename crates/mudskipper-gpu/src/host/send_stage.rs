//! The send stage (`MUD_SEND_STAGE=1`; off by default; does nothing
//! without [`super::late`]): the end of a submission sent ahead goes to a
//! thread of its own ("mudskipper-send"), strictly in the order the
//! submissions were prepared.
//!
//! The thread that prepares submissions ("mudskipper-submit") was the frame's
//! limit: 30-38 ms of work a frame in busy scenes while the title waited
//! 13-26 ms at each present and the card stood idle 22-35 ms. The last part
//! of each submission, the wait for the heaps' records (`SyncedHeaps`), the
//! slots that waited for a texture's host copy, `ExecuteCommandLists` per
//! part and the fence's signal, and the landed lists' reset, does not need
//! the submission lock: here it runs beside the preparing of the next
//! submission.
//!
//! What stays with the preparing thread, in order, and why that is enough:
//!
//! - The submission's fence value is given there (`*submitted += 1`) and its
//!   flight joins the line (`LINE`) there, before the next submission is
//!   looked at: that one's `late_blocked`, card-step and stale checks see
//!   what this one declared. The relay and the settling thread wait for a
//!   value with `SetEventOnCompletion`, which is fine for a value not
//!   signalled yet, and every value given out is handed here and signalled
//!   (a job is never dropped; a failed signal ends the run).
//! - Everything else that goes to the drawing queue first waits until what
//!   was handed here is on it ([`drain`]): a settle (and so every
//!   submission waited for, a present waited for, the sweep, a resize), the
//!   sends to copies in the card's memory (`Host::card_before`, so
//!   `QUEUE_ORDER` keeps its meaning: what it numbers goes to the queue
//!   under it, behind every earlier submission), a present sent ahead
//!   (`Host::execute_own` returns only once its copy is on the queue, so
//!   DXGI's Present follows every earlier `ExecuteCommandLists`).
//! - A step of the next submission that writes a heap's title memory first
//!   waits for the round of the heaps' records handed here
//!   ([`before_heap_write`]): that round must not see records written for a
//!   later submission.
//! - The relay's fetch on the drawing queue says which flights it ran behind
//!   by the last value really signalled ([`sent_fence`]), not by the line.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::ID3D12CommandList;

/// Whether the send stage is on: `MUD_SEND_STAGE=1`, submissions are
/// sent ahead ([`super::late`]) and its thread could be started.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if !std::env::var_os("MUD_SEND_STAGE").is_some_and(|v| v == "1") {
            return false;
        }
        if !super::late() {
            tracing::info!("MUD_SEND_STAGE=1 does nothing: submissions are not sent ahead (MUD_LATE_WAIT, MUD_RELAY)");
            return false;
        }
        match std::thread::Builder::new().name("mudskipper-send".into()).spawn(worker) {
            Ok(_) => {
                tracing::info!(
                    "the end of each submission (the wait for the heaps' records, the lists sent, the landed lists reset) is done by a thread of its own (MUD_SEND_STAGE=1)"
                );
                true
            }
            Err(e) => {
                tracing::warn!(error = %e, "no thread for the send stage: submissions are sent by the preparing thread (MUD_SEND_STAGE=1)");
                false
            }
        }
    })
}

/// What is left of a submission once it is prepared.
pub(super) struct Job {
    /// The round of the heaps' records the lists need; waited for first.
    pub(super) heaps: crate::descriptor::SyncedHeaps,
    /// `crate::port_journal::on()` when it was begun.
    pub(super) heaps_on: bool,
    /// The textures made since the last submission, whose waiting slots are
    /// made before the lists run (`crate::descriptor::take_made_late`).
    pub(super) made: Vec<usize>,
    pub(super) lists: Vec<Option<ID3D12CommandList>>,
    /// Where a part begins in `lists`: each goes in a call of its own.
    pub(super) cuts: Vec<usize>,
    /// The value signalled on the host's fence behind them.
    pub(super) value: u64,
    /// The number of the send to copies in the card's memory whose list is
    /// among `lists` and held until it is on the queue
    /// (`super::SYNCS_HELD`, with `MUD_SYNC_IN_JOB`).
    pub(super) held: Option<u64>,
    /// For the timeline.
    #[cfg(feature = "diagnostics")]
    pub(super) stamp: Option<usize>,
}

// SAFETY: D3D12 lists (free-threaded), closed, which nothing records into
// until their submission has run; the rest is plain data.
unsafe impl Send for Job {}

struct Sends {
    jobs: VecDeque<Job>,
    /// Jobs handed so far, and of them done (sent, signalled).
    given: u64,
    done: u64,
}

static SENDS: Mutex<Sends> = Mutex::new(Sends {
    jobs: VecDeque::new(),
    given: 0,
    done: 0,
});
/// Told when a job is handed.
static MORE: Condvar = Condvar::new();
/// Told when a job is done.
static DONE: Condvar = Condvar::new();

/// The last value signalled on the host's fence by this thread (on the
/// queue: everything before it is too).
static SENT_FENCE: AtomicU64 = AtomicU64::new(0);

/// The round of the heaps' records of the last job handed (0: none).
static HANDED_ROUND: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static SENDER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Since the last frame line: jobs; nanoseconds of the thread waiting for
/// the heaps' records, making waiting slots, sending, resetting landed
/// lists; the preparing thread's waits for the jobs before ([`drain`]) and
/// their nanoseconds; its waits for the round handed before a step writes a
/// heap's memory ([`before_heap_write`]) and their nanoseconds.
static STATS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

fn sends() -> std::sync::MutexGuard<'static, Sends> {
    SENDS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Hands the end of a submission to the thread; called under the
/// submission lock, so jobs come in the order of their fence values.
pub(super) fn hand(job: Job) {
    if let Some(round) = job.heaps.round() {
        HANDED_ROUND.fetch_max(round, Ordering::AcqRel);
    }
    let mut s = sends();
    s.jobs.push_back(job);
    s.given += 1;
    drop(s);
    MORE.notify_one();
}

/// Waits until every job handed so far is on the queue. Nothing if the
/// stage is off, or on its own thread.
pub(super) fn drain() {
    if !on() || SENDER.get() {
        return;
    }
    let mut s = sends();
    if s.done == s.given {
        return;
    }
    let target = s.given;
    let began = std::time::Instant::now();
    let _waiting = crate::timeline::span("waiting for the send stage");
    // (`MUD_LINE_WAITS`: the line's thread waiting for its helpers.)
    let _helpers = crate::linewaits::helpers();
    // (A job held for the next one, `MUD_JOIN_SUBMITS`, goes now: none
    // comes while this thread waits here.)
    DRAINING.fetch_add(1, Ordering::AcqRel);
    MORE.notify_all();
    while s.done < target {
        s = DONE.wait(s).unwrap_or_else(|e| e.into_inner());
    }
    DRAINING.fetch_sub(1, Ordering::AcqRel);
    drop(s);
    STATS[5].fetch_add(1, Ordering::Relaxed);
    STATS[6].fetch_add(began.elapsed().as_nanos() as u64, Ordering::Relaxed);
}

/// A step of the submission being prepared is about to write title memory
/// of a heap of descriptors (or may): the round handed with the submission
/// before it reads the title's records, and must not see these.
pub(super) fn before_heap_write() {
    if !on() {
        return;
    }
    let round = HANDED_ROUND.load(Ordering::Acquire);
    let began = std::time::Instant::now();
    if crate::descriptor::wait_round(round) {
        STATS[7].fetch_add(1, Ordering::Relaxed);
        STATS[8].fetch_add(began.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
}

/// The last value of the host's fence known to be on the drawing queue.
pub(super) fn sent_fence() -> u64 {
    SENT_FENCE.load(Ordering::Acquire)
}

fn worker() {
    crate::cores::keep_on_fast_cores("mudskipper-send");
    SENDER.set(true);
    let Some(host) = super::host() else {
        return;
    };
    loop {
        let job = {
            let mut s = sends();
            loop {
                if let Some(job) = s.jobs.pop_front() {
                    break job;
                }
                s = MORE.wait(s).unwrap_or_else(|e| e.into_inner());
            }
        };
        let value = job.value;
        // (`MUD_JOIN_SUBMITS`: the next one with it, in one call, if it is
        // here already and may be.)
        // (The card two or more of ours behind: this one held up to `HOLD`
        // for the next, which then goes with it if nothing stands behind
        // this one by then.)
        let next = if may_join(&job) {
            let held = std::time::Instant::now();
            JOIN_COUNTS[1].fetch_add(1, Ordering::Relaxed);
            let next = next_within(HOLD);
            JOIN_COUNTS[4].fetch_add(held.elapsed().as_micros() as u64, Ordering::Relaxed);
            if next.is_none() {
                JOIN_COUNTS[2].fetch_add(1, Ordering::Relaxed);
            }
            next
        } else {
            None
        };
        let jobs = 1 + u64::from(next.is_some());
        let sent = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match next {
            Some(next) if super::joinable_after(job.value) => {
                JOIN_COUNTS[0].fetch_add(1, Ordering::Relaxed);
                send_joined(host, job, next);
            }
            Some(next) => {
                JOIN_COUNTS[3].fetch_add(1, Ordering::Relaxed);
                send(host, job);
                send(host, next);
            }
            None => send(host, job),
        }));
        if sent.is_err() {
            super::fail(format_args!("the send stage panicked sending the submission of fence value {value} (MUD_SEND_STAGE=1)"));
        }
        let mut s = sends();
        s.done += jobs;
        drop(s);
        DONE.notify_all();
        let landing = std::time::Instant::now();
        let _landing = crate::timeline::span("send stage: landed lists reset and given back");
        super::land();
        STATS[4].fetch_add(landing.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
}

fn send(host: &super::Host, job: Job) {
    let Job {
        heaps,
        heaps_on,
        made,
        lists,
        cuts,
        value,
        held,
        #[cfg(feature = "diagnostics")]
        stamp,
    } = job;
    STATS[0].fetch_add(1, Ordering::Relaxed);
    let mut stage = crate::timeline::span("send stage: waiting for the heaps' records");
    let began = std::time::Instant::now();
    drop(heaps);
    let waited = began.elapsed().as_nanos() as u64;
    crate::port_journal::heaps_waited(waited, heaps_on);
    STATS[1].fetch_add(waited, Ordering::Relaxed);
    stage.next("send stage: slots that waited for a texture");
    let making = std::time::Instant::now();
    crate::descriptor::make_waiting_of(made);
    STATS[2].fetch_add(making.elapsed().as_nanos() as u64, Ordering::Relaxed);
    stage.next("send stage: sending");
    let sending_began = std::time::Instant::now();
    #[cfg(feature = "diagnostics")]
    let sending = crate::timeline::ticks();
    // SAFETY: closed lists; the fence is ours, and its values are given in
    // the order the jobs come.
    let signalled = unsafe {
        host.send_parts_held(&lists, cuts, value, held);
        super::cq::signal(host, value)
    };
    if let Err(e) = signalled {
        super::fail(format_args!("a submission sent ahead could not be followed by a signal ({e})"));
    }
    SENT_FENCE.store(value, Ordering::Release);
    super::awake::sent(&host.device);
    #[cfg(feature = "diagnostics")]
    crate::timeline::sent(sending, value, stamp);
    host.card_sent();
    STATS[3].fetch_add(sending_began.elapsed().as_nanos() as u64, Ordering::Relaxed);
}

/// `MUD_JOIN_SUBMITS=1` (off by default; `MUD_AB` can pick it, release
/// builds too): two submissions handed here one after the other go to the
/// queue in one call, a joint between them (a full wait, as a call's end;
/// `MUD_JOIN_SEND`), signalled once with the later's value, which says the
/// earlier ran too. The card stands about 0.2 ms at each call of ours even
/// with the call queued in time (the 17:50 standing run of 2026-12-10: 0.60
/// of the 0.84 ms before the changed bytes sent up, 3.0 such calls a frame;
/// the same in C1's gaps before the game's lists), so fewer calls when the
/// card is behind give it that time. Joined only:
/// - when the card has two or more of our submissions queued already (when
///   it does not, the earlier would wait for the later to be prepared);
/// - with the earlier held up to [`HOLD`] (2 ms) for the later to be handed,
///   not at all while a thread waits in [`drain`] (run 2 of 2026-12-10
///   joined next to nothing taking only a later handed already: this stage
///   takes each job as it comes, and the next comes milliseconds after);
/// - with nothing standing behind the earlier in the line (no fence of the
///   title's signalled behind it, no bottom-of-pipe write of its a wait may
///   look for: `super::joinable_after`), so nothing waits for it alone;
///   a title wait goes to the queue only after draining this stage, so none
///   lies between two jobs here;
/// - with `MUD_JOIN_SEND` on (the joints) and without the compute queue's
///   stage 2 (its plans are per submission).
///
/// Left off: in run 3 of 2026-12-10 (play-1796929273, standing) it never
/// joined: 0.25-0.75 jobs a frame were held, every one in vain at once, a
/// thread already waiting in [`drain`] (the next submission's preparing
/// drains this stage before it hands anything), and the card was seldom two
/// of ours behind; frames 24.84 ms against 24.68.
fn join_submits() -> bool {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit("MUD_JOIN_SUBMITS") {
        Some(bit) => Err(bit),
        None => Ok(std::env::var_os("MUD_JOIN_SUBMITS").is_some_and(|v| v == "1")),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// Since the last frame line ([`join_submits`]): pairs sent in one call.
static JOINED: AtomicU64 = AtomicU64::new(0);

/// Threads waiting in [`drain`] now: a job held for the next one goes at
/// once ([`next_within`]).
static DRAINING: AtomicU64 = AtomicU64::new(0);

/// The longest a job is held for the next one ([`join_submits`]).
const HOLD: std::time::Duration = std::time::Duration::from_millis(2);

/// Since the start ([`join_submits`]): pairs sent in one call, jobs held for
/// the next one, of them those it did not come for in time (or a drain
/// came), those it came for that could not go with them (something stood
/// behind the first meanwhile), and the microseconds held.
static JOIN_COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The next job handed, waited for up to `hold` (none: the time is up, or a
/// thread waits in [`drain`]).
fn next_within(hold: std::time::Duration) -> Option<Job> {
    let began = std::time::Instant::now();
    let mut s = sends();
    loop {
        if let Some(job) = s.jobs.pop_front() {
            return Some(job);
        }
        let waited = began.elapsed();
        if waited >= hold || DRAINING.load(Ordering::Acquire) > 0 {
            return None;
        }
        s = MORE.wait_timeout(s, hold - waited).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// Every ten seconds (from `crate::pool::room`), with [`join_submits`]:
/// [`JOIN_COUNTS`] since the last line, per frame.
pub(super) fn join_tick() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    static BEFORE: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
    static FRAME: AtomicU64 = AtomicU64::new(0);
    if !on() || !join_submits() {
        return;
    }
    let now = crate::host::now_ms();
    let last = LAST.load(Ordering::Relaxed);
    if now < last + 10_000 || LAST.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let s: [u64; 5] = std::array::from_fn(|i| {
        let v = JOIN_COUNTS[i].load(Ordering::Relaxed);
        v - BEFORE[i].swap(v, Ordering::Relaxed)
    });
    let frame = crate::frame::current();
    let frames = frame.saturating_sub(FRAME.swap(frame, Ordering::Relaxed)).max(1) as f64;
    tracing::info!(
        "two submissions in one call (MUD_JOIN_SUBMITS), per frame: {:.2} sent so; {:.2} held for the next (up to {} ms), {:.2} of them \
         in vain (it did not come, or a drain did), {:.2} with something behind the first by then; {:.3} ms held",
        s[0] as f64 / frames,
        s[1] as f64 / frames,
        HOLD.as_millis(),
        s[2] as f64 / frames,
        s[3] as f64 / frames,
        s[4] as f64 / 1000.0 / frames,
    );
}

/// Whether the card has `queued` of our submissions or more on it: sent
/// (`sent`, the last value signalled here) and not finished (`finished`).
fn card_behind(sent: u64, finished: u64, queued: u64) -> bool {
    sent.saturating_sub(finished) >= queued
}

/// Whether job `a` may go in one call with the next ([`join_submits`]).
fn may_join(a: &Job) -> bool {
    join_submits()
        && super::join_send()
        && super::cq::stage() < 2
        && card_behind(SENT_FENCE.load(Ordering::Acquire), super::submissions().1, 2)
        && super::joinable_after(a.value)
}

/// [`send`] of `a` and `b` in one call ([`join_submits`]).
fn send_joined(host: &super::Host, a: Job, b: Job) {
    STATS[0].fetch_add(2, Ordering::Relaxed);
    let began = std::time::Instant::now();
    let (heaps_on, heaps_on_b) = (a.heaps_on, b.heaps_on);
    drop(a.heaps);
    drop(b.heaps);
    let waited = began.elapsed().as_nanos() as u64;
    crate::port_journal::heaps_waited(waited, heaps_on || heaps_on_b);
    STATS[1].fetch_add(waited, Ordering::Relaxed);
    let making = std::time::Instant::now();
    crate::descriptor::make_waiting_of(a.made);
    crate::descriptor::make_waiting_of(b.made);
    STATS[2].fetch_add(making.elapsed().as_nanos() as u64, Ordering::Relaxed);
    let sending_began = std::time::Instant::now();
    #[cfg(feature = "diagnostics")]
    let sending = crate::timeline::ticks();
    let (lists, cuts) = joined_parts(a.lists, a.cuts, b.lists, b.cuts);
    let value = b.value;
    // SAFETY: closed lists; the fence is ours, and its values are given in
    // the order the jobs come (`a`'s is never signalled alone: `value`
    // says it ran).
    let signalled = unsafe {
        host.send_parts_joined(&lists, cuts, value, [a.held, b.held]);
        super::cq::signal(host, value)
    };
    if let Err(e) = signalled {
        super::fail(format_args!("a submission sent ahead could not be followed by a signal ({e})"));
    }
    SENT_FENCE.store(value, Ordering::Release);
    super::awake::sent(&host.device);
    #[cfg(feature = "diagnostics")]
    {
        crate::timeline::sent(sending, a.value, a.stamp);
        crate::timeline::sent(sending, value, b.stamp);
    }
    host.card_sent();
    JOINED.fetch_add(1, Ordering::Relaxed);
    STATS[3].fetch_add(sending_began.elapsed().as_nanos() as u64, Ordering::Relaxed);
}

/// Two jobs' lists as one: `b`'s behind `a`'s, its cuts moved past them,
/// and a cut between the two.
fn joined_parts(
    a: Vec<Option<ID3D12CommandList>>,
    a_cuts: Vec<usize>,
    b: Vec<Option<ID3D12CommandList>>,
    b_cuts: Vec<usize>,
) -> (Vec<Option<ID3D12CommandList>>, Vec<usize>) {
    let n = a.len();
    let mut cuts = a_cuts;
    cuts.push(n);
    cuts.extend(b_cuts.into_iter().map(|c| c + n));
    let mut lists = a;
    lists.extend(b);
    (lists, cuts)
}

/// For the split of the preparing on the frame line: empty when the stage
/// is off (the line stays as it was).
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(super) fn split_text(frames: f64) -> String {
    if !on() {
        return String::new();
    }
    let s: Vec<f64> = STATS.iter().map(|n| n.swap(0, Ordering::Relaxed) as f64).collect();
    let ms = |i: usize| s[i] / 1e6 / frames;
    format!(
        "; the send stage (MUD_SEND_STAGE=1), a thread of its own: {:.1} submissions, {:.1} ms waiting for the heaps' records, \
         {:.1} making slots that waited for a texture, {:.1} sending the lists, {:.1} resetting landed lists; the submitting thread waited \
         for it {:.1} times ({:.1} ms), and for its round of the heaps' records before a step wrote a heap {:.1} times ({:.1} ms); \
         two submissions in one call (MUD_JOIN_SUBMITS) {:.2}",
        s[0] / frames,
        ms(1),
        ms(2),
        ms(3),
        ms(4),
        s[5] / frames,
        ms(6),
        s[7] / frames,
        ms(8),
        JOINED.swap(0, Ordering::Relaxed) as f64 / frames,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_JOIN_SUBMITS`: the later's lists behind the earlier's, a cut
    /// between them (a joint: a call's end), its own cuts moved along.
    #[test]
    fn two_submissions_join_with_a_cut_between() {
        let none = |n: usize| vec![None::<ID3D12CommandList>; n];
        let (lists, cuts) = joined_parts(none(3), vec![2], none(4), vec![1, 3]);
        assert_eq!(lists.len(), 7);
        assert_eq!(cuts, vec![2, 3, 4, 6]);
        // An earlier with no lists left: the cut at 0 is dropped later
        // (`lean::cuts`), nothing to wait for.
        let (lists, cuts) = joined_parts(none(0), vec![], none(2), vec![]);
        assert_eq!((lists.len(), cuts), (2, vec![0]));
    }

    /// A job held for the next one: none comes, so the hold ends with its
    /// time; and at once while a thread waits in `drain` (nothing comes then).
    #[test]
    fn a_held_job_waits_no_longer_than_its_hold() {
        let began = std::time::Instant::now();
        assert!(next_within(std::time::Duration::from_millis(3)).is_none());
        assert!(began.elapsed() >= std::time::Duration::from_millis(3));
        DRAINING.fetch_add(1, Ordering::AcqRel);
        let began = std::time::Instant::now();
        assert!(next_within(std::time::Duration::from_secs(5)).is_none());
        DRAINING.fetch_sub(1, Ordering::AcqRel);
        assert!(began.elapsed() < std::time::Duration::from_secs(1), "not held while a drain waits");
    }

    /// Joined only with the card behind: two or more of ours on it.
    #[test]
    fn joined_only_when_the_card_is_behind() {
        assert!(card_behind(10, 8, 2));
        assert!(card_behind(10, 7, 2));
        assert!(!card_behind(10, 9, 2));
        assert!(!card_behind(10, 10, 2));
        // (A finished count past the sent one, after a settle: not behind.)
        assert!(!card_behind(10, 12, 2));
    }
}
