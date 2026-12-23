//! The pipelines the memory guard kept back at the start, made later
//! (2026-12-22).
//!
//! At a start the pipelines earlier runs drew, the quad mask variants and
//! the world load's are made and kept (`Pending::make`), unless the guard is
//! paused ([`super::drawn_paused`]: under 2 GiB of free memory or 4 GiB of
//! commit headroom). Paused, they were passed over for their blobs like the
//! rest, and nothing made them when the memory was back: each was made at
//! its first draw, on the thread that drew. On a 32 GB PC (2026-12-22) the
//! driver's shader cache had the free memory at 257 MB half a minute into
//! the start; at least 3,266 of the 4,993 pipelines drawn before were not
//! kept, and the world's first frame took 1,047 ms with 336 pipelines made
//! from their blobs in it. In 26 runs of 21 and 22 December every hitch
//! line whose wait for a pipeline was a fifth of the frame or more fell in
//! the 17 runs the guard paused in at the start (2 to 25 a run); the 9 it
//! did not pause in had none.
//!
//! Here a worker hands each one it kept back to a list ([`note`]), and one
//! thread ([`run`]) makes them when the memory is back:
//!
//! - **Memory.** None is made unless 2.5 GiB of memory are free and 6 GiB
//!   of commit headroom, the lines the guard resumes at ([`room`], a reading
//!   at most [`MEMORY_EVERY`] old; one Windows did not give counts as none),
//!   nor while the guard is paused. The making itself asks the guard again
//!   (`Pending::make`), and one it refuses goes back on the list. At 257 MB
//!   free nothing is made; the list holds a pointer and a key for each, some
//!   130 KB for 3,266. Made, each holds what it would have held from the
//!   start (about 123 KB on average: 11.7 GB for 95,000, [`super`]).
//! - **The title first.** It is outside the workers' queue: a draw that
//!   needs one of them queues and makes it as before ([`super::ready`]), and
//!   this thread then finds it made ([`take`]). One a draw asks for while
//!   this thread makes it is waited for as a worker's is, this thread raised
//!   to normal priority meanwhile ([`super::boost_maker`]).
//! - **Cost.** No work on the title's threads. One pipeline at a time, on
//!   one thread below normal priority. Once the title plays ([`in_play`]) it
//!   makes none at all as built ([`IN_PLAY`] is off: the owner's rule is no
//!   pipeline work while playing). With that on, it would make none while a
//!   pipeline of the title's is queued or waited for
//!   ([`title_busy`]), none for [`AFTER_SLOW_MS`] after a slow frame
//!   ([`slow_frame`]), and rests three times as long as each took
//!   ([`rest_after`]): at most a quarter of one thread. Before that (the
//!   menu, the world's load) it does not rest: no frame is played then.
//!
//! Vodka's depth-only tier ([`super::keeps_shadow_caster`]) is not made
//! later: some 18,000 pipelines, kept only with 4 GiB free.

use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{MAKING, NOT_QUEUED, Pending, PipelineKey};

/// This thread's place among the workers a waiting thread raises
/// ([`super::boost_maker`]): the last one, past every worker's (they are at
/// most 32).
const SLOT: usize = super::BOOSTABLE - 1;

/// How old the memory reading a pipeline is made on may be.
const MEMORY_EVERY: Duration = Duration::from_millis(50);
/// How long the thread sleeps with nothing to make, or no memory for it.
const IDLE: Duration = Duration::from_millis(250);
/// How long it sleeps while the title's own pipelines or a slow frame hold
/// it back.
const HELD_BACK: Duration = Duration::from_millis(20);
/// How long the list has been empty when its end is said ([`run`]).
const SETTLED: Duration = Duration::from_secs(2);
/// How often the counts are said while any is left and some are made; with
/// none made since the last time, twice as long each time, up to
/// [`TELL_MOST`].
const TELL_EVERY: Duration = Duration::from_secs(10);
const TELL_MOST: Duration = Duration::from_secs(600);

/// Whether the thread goes on once the title plays ([`in_play`]). Off: the
/// owner's rule of 2026-12-17 is no pipeline work of any kind while playing,
/// so the thread works from the memory's return to the world's first frame,
/// and what is left then is made at its first draw, as before. The pacing
/// below is what it would keep to in play; `true` turns it on.
const IN_PLAY: bool = false;

/// A frame this long is under load whatever the pace was (20 a second).
const SLOW_FRAME_US: u64 = 50_000;
/// Nothing is made for this long after a slow frame.
const AFTER_SLOW_MS: u64 = 250;
/// The least and the most rest after a pipeline in play ([`rest_after`]).
const REST_LEAST: Duration = Duration::from_millis(4);
const REST_MOST: Duration = Duration::from_secs(1);

/// The pipelines kept back: those still to make, in the order the start
/// came to them, and the key of every one noted (none twice in a run).
struct Kept {
    left: VecDeque<Arc<Pending>>,
    noted: BTreeSet<PipelineKey>,
}

impl Kept {
    const fn new() -> Self {
        Self { left: VecDeque::new(), noted: BTreeSet::new() }
    }

    /// Adds `p`, once a run: whether it was new.
    fn add(&mut self, p: &Arc<Pending>) -> bool {
        if !self.noted.insert(p.key) {
            return false;
        }
        self.left.push_back(p.clone());
        true
    }
}

static KEPT: Mutex<Kept> = Mutex::new(Kept::new());

/// Pipelines kept back so far, and those of them still to make (what
/// [`frame`] looks at each frame).
static KEPT_BACK: AtomicU64 = AtomicU64::new(0);
static LEFT: AtomicU64 = AtomicU64::new(0);

/// The frame time smoothed over eight frames, in microseconds (0: none
/// yet), and when the last slow frame was ([`now_ms`]; 0: never).
static SMOOTHED_US: AtomicU64 = AtomicU64::new(0);
static SLOW_AT_MS: AtomicU64 = AtomicU64::new(0);

/// Called by a worker with the pipeline it is done with: one the guard kept
/// back goes on the list. Two loads a pipeline in a run the guard never
/// paused in.
pub(super) fn note(p: &Arc<Pending>) {
    if !(super::DRAWN_COMMIT_LOW.load(Ordering::Relaxed) || super::DRAWN_COMMIT_WARNED.load(Ordering::Relaxed)) {
        return;
    }
    if !released(p) || !wanted(p) || !title_run() {
        return;
    }
    {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if !kept.add(p) {
            return;
        }
        KEPT_BACK.fetch_add(1, Ordering::Relaxed);
        LEFT.store(kept.left.len() as u64, Ordering::Relaxed);
    }
    start();
}

/// Whether `p` stands as a worker leaves one it passed over or released
/// ([`Pending::release_if_unasked`]): not made, not queued, and no draw has
/// asked for it.
fn released(p: &Pending) -> bool {
    p.made.get().is_none()
        && p.warmed.load(Ordering::Relaxed)
        && p.queue_state.load(Ordering::Relaxed) == NOT_QUEUED
        && p.asked.load(Ordering::Relaxed) == u64::MAX
}

/// Whether the start keeps `p` once made when the guard lets it
/// ([`wanted_for`]).
pub(super) fn wanted(p: &Pending) -> bool {
    wanted_for(p.computes(), p.base.is_some(), p.world.load(Ordering::Relaxed), || {
        super::keep_drawn_pipelines_enabled() && super::drawn_before(p.key)
    })
}

/// [`wanted`] for a compute pipeline or not, a quad mask variant, one of the
/// world's load, and one earlier runs drew (`drawn`, asked last): the three
/// the guard stands over (`Pending::make`). Released though wanted, the
/// guard kept it back.
fn wanted_for(compute: bool, quad: bool, world: bool, drawn: impl FnOnce() -> bool) -> bool {
    !compute && (quad || world || drawn())
}

/// Whether a title runs: not a preload run, which leaves when its pipelines
/// are made, nor the launcher's preparation.
fn title_run() -> bool {
    static PRELOAD: OnceLock<bool> = OnceLock::new();
    !*PRELOAD.get_or_init(|| super::preload_asked(std::env::var("CMAC_PRELOAD").ok().as_deref()))
        && !super::BEFORE_TITLE.load(Ordering::Relaxed)
        && !super::preparing()
}

/// Starts the thread, at the first pipeline kept back: a run the guard does
/// not pause in has none.
fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let mut builder = std::thread::Builder::new().name("cmac-pipelines-kept".into());
        if let Some(stack) = super::worker_stack() {
            builder = builder.stack_size(stack);
        }
        match builder.spawn(run) {
            Ok(_) => tracing::info!(
                free_physical_mib = ?super::avail_phys_bytes().map(|n| n >> 20),
                "pipelines kept back: the memory guard passes over ones the start would keep; they are made \
                 in the background once 2.5 GiB of memory are free"
            ),
            Err(e) => tracing::warn!(
                error = %e,
                "pipelines kept back: no thread to make them later, each is made at its first draw"
            ),
        }
    });
}

/// Called at each presented frame with the time since the one before
/// ([`super::frame_presented`]): a slow one holds the making back
/// ([`calm`]). One load while nothing is left to make.
pub(super) fn frame(interval: Duration) {
    if LEFT.load(Ordering::Relaxed) == 0 {
        return;
    }
    let us = u64::try_from(interval.as_micros()).unwrap_or(u64::MAX);
    let smoothed = SMOOTHED_US.load(Ordering::Relaxed);
    if slow_frame(us, smoothed) {
        SLOW_AT_MS.store(now_ms(), Ordering::Relaxed);
    }
    SMOOTHED_US.store(smooth(smoothed, us), Ordering::Relaxed);
}

/// Milliseconds since this was first asked, from 1.
fn now_ms() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    u64::try_from(EPOCH.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX - 1) + 1
}

/// Whether a frame of `us` microseconds is under load: [`SLOW_FRAME_US`] or
/// more, or twice the smoothed time (`smoothed_us`, 0: none yet) and 8 ms
/// over it: a frame dropped at 60 a second is, light and heavy frames in
/// turn (5 and 15 ms) are not, or nothing would ever be made beside them.
fn slow_frame(us: u64, smoothed_us: u64) -> bool {
    us >= SLOW_FRAME_US || (smoothed_us != 0 && us >= smoothed_us * 2 && us >= smoothed_us + 8_000)
}

/// The smoothed frame time after a frame of `us` microseconds: an eighth of
/// the way to it, a slow frame counted as [`SLOW_FRAME_US`] at most.
fn smooth(smoothed_us: u64, us: u64) -> u64 {
    let us = us.min(SLOW_FRAME_US);
    if smoothed_us == 0 { us } else { (smoothed_us * 7 + us) / 8 }
}

/// Whether no frame was slow in the last [`AFTER_SLOW_MS`] (`slow_at_ms`,
/// 0: none ever).
fn calm(now_ms: u64, slow_at_ms: u64) -> bool {
    slow_at_ms == 0 || now_ms.saturating_sub(slow_at_ms) >= AFTER_SLOW_MS
}

/// Whether the title plays: its render phases are built, or, where their
/// wait is not placed (`phases_hooked`; they are never said to be built
/// then), the startup compile is over.
pub(super) fn in_play(phases_done: bool, phases_hooked: bool, holding: bool) -> bool {
    phases_done || (!phases_hooked && !holding)
}

/// Whether a pipeline of the title's own is queued, being made or waited
/// for: those go first. (Not the listed ones made at a pace in play, as in
/// [`super::wait_until_all_made`].)
fn title_busy() -> bool {
    super::WAITING.load(Ordering::Relaxed).saturating_sub(super::LISTED_LEFT.load(Ordering::Relaxed)) != 0
        || super::IN_WAIT.load(Ordering::Relaxed) != 0
}

/// Whether there is memory to make one with: the lines the guard itself
/// resumes at ([`super::drawn_paused`]), 2.5 GiB free and 6 GiB of commit
/// headroom, so the half GiB between its pause and its resume is never
/// made into; a reading Windows did not give is no room (to the guard it is
/// not low).
fn room(physical: Option<u64>, commit: Option<u64>) -> bool {
    physical.is_some_and(|n| n >= super::DRAWN_PHYS_RESUME_BYTES)
        && commit.is_some_and(|n| n >= super::DRAWN_RESUME_COMMIT_HEADROOM_BYTES)
}

/// [`room`] now, read again once the last reading (`last`) is
/// [`MEMORY_EVERY`] old. With room and the guard still paused, the guard's
/// own reading is taken again (it is up to 30 s old, the progress thread's):
/// a pipeline made now is kept only once it has resumed.
fn memory_fine(last: &mut Option<(Instant, bool)>) -> bool {
    if let Some((at, fine)) = *last
        && at.elapsed() < MEMORY_EVERY
    {
        return fine;
    }
    let mut fine = room(super::avail_phys_bytes(), super::commit_headroom_now());
    if fine && super::DRAWN_COMMIT_LOW.load(Ordering::Relaxed) {
        super::refresh_drawn_commit_guard();
        fine = !super::DRAWN_COMMIT_LOW.load(Ordering::Relaxed);
    }
    *last = Some((Instant::now(), fine));
    fine
}

/// The rest after a pipeline that took `took` to make, in play: three times
/// as long, [`REST_LEAST`] at least and [`REST_MOST`] at most.
fn rest_after(took: Duration) -> Duration {
    took.saturating_mul(3).clamp(REST_LEAST, REST_MOST)
}

/// The next one of the list, in the thread's hand until [`put_down`]; none
/// while the fence is at work ([`fence`]: the list is its own then). Hand and
/// list change under the one lock, so the fence sees both as they stand.
fn next() -> Option<Arc<Pending>> {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if FENCE.load(Ordering::Relaxed) {
        return None;
    }
    let p = kept.left.pop_front();
    LEFT.store(kept.left.len() as u64, Ordering::Relaxed);
    IN_HAND.store(u64::from(p.is_some()), Ordering::Relaxed);
    p
}

/// The thread is done with the one [`next`] gave it; `back`: it goes back on
/// the list (the guard paused meanwhile).
fn put_down(back: Option<Arc<Pending>>) {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = back {
        kept.left.push_back(p);
        LEFT.store(kept.left.len() as u64, Ordering::Relaxed);
    }
    IN_HAND.store(0, Ordering::Relaxed);
}

// The render phases' fence (2026-12-22).
//
// The thread above makes one pipeline at a time, below normal priority, and
// stops for good once the title plays ([`IN_PLAY`] is off). In the owner's
// last run the guard resumed 8.7 s before the render phases were built: what
// was not made by then was made at its first draw, on the thread that drew
// (22 of 22 runs with a paused guard had such waits in their first minute, the
// 11 without a pause none). So the title's thread, which already stands at
// the fence until every queued pipeline is made (`super::wait_until_all_made`),
// stands there until these are made too: it takes the list, hands its
// pipelines to the workers once the memory is back (all of them work then, as
// in the start pass), and goes on at a time limit whatever is left.

/// The fence is at work: the list is its own ([`next`]).
static FENCE: AtomicBool = AtomicBool::new(false);
/// Whether the thread has a pipeline in hand ([`next`], [`put_down`]).
static IN_HAND: AtomicU64 = AtomicU64::new(0);
/// Pipelines the fence has taken off the list and not seen dealt with yet.
static AT_FENCE: AtomicU64 = AtomicU64::new(0);
/// Pipelines the thread has made so far (its tally, for the fence's line).
static MADE_LATER: AtomicU64 = AtomicU64::new(0);
/// Pipelines the workers made for the fence (for the thread's lines).
static MADE_AT_FENCE: AtomicU64 = AtomicU64::new(0);

/// Between the fence's looks at its pipelines.
const FENCE_STEP: Duration = Duration::from_millis(20);
/// The most of them with the workers at a time: should the guard pause again,
/// no more than these are passed over once more and have to be handed again.
const FENCE_BATCH: usize = 256;
/// How often one is handed to the workers at most: one that another rule
/// releases each time (not the guard) is left to its first draw, as before.
const FENCE_TRIES: u8 = 8;
/// How long the fence waits, past its limit, for the ones the workers still
/// have: nothing of it is made in play unless a worker hangs.
const FENCE_TAIL: Duration = Duration::from_secs(30);

/// Pipelines kept back that still wait for memory before the world shows: on
/// the list or with the fence (`super::memory_wanted`).
pub(super) fn waiting() -> u64 {
    LEFT.load(Ordering::Relaxed) + AT_FENCE.load(Ordering::Relaxed)
}

/// What the fence did, for its line (`super::wait_until_all_made`).
pub(super) struct Fence {
    /// Kept back since the start, and made by the thread before the fence.
    pub kept_back: u64,
    pub made_before: u64,
    /// Still to make when the title came to the fence.
    pub waited_for: u64,
    pub made: u64,
    /// The host refused them or they are left out: not made, not tried again.
    pub refused: u64,
    pub left: u64,
    pub why: &'static str,
    pub waited: Duration,
}

/// What the fence does next ([`fence_step`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Done,
    /// No memory to make them with: the trimmer is taking the driver's cache out.
    Wait,
    /// Hands the next ones to the workers.
    Hand,
    Stop(&'static str),
}

/// [`Step`] with `open` pipelines not dealt with, the thread holding one or
/// not, memory to make them with or not ([`memory_fine`]), `elapsed` of `limit`.
fn fence_step(open: usize, in_hand: bool, memory_fine: bool, elapsed: Duration, limit: Duration) -> Step {
    if open == 0 && !in_hand {
        Step::Done
    } else if elapsed >= limit {
        Step::Stop(if memory_fine { "the time limit" } else { "the time limit, the memory still short" })
    } else if memory_fine {
        Step::Hand
    } else {
        Step::Wait
    }
}

/// Whether the fence still waits for `p`, handed `tries` times: not made or
/// refused, and not released again as often as it may be handed.
fn open(p: &Pending, tries: u8) -> bool {
    p.made.get().is_none() && !(tries >= FENCE_TRIES && released(p))
}

/// Whether `p` is with the workers (or a draw asked for it): neither dealt
/// with nor standing released.
fn in_flight(p: &Pending) -> bool {
    p.made.get().is_none() && !released(p)
}

/// Hands the next released ones of `set` to `queue`, [`FENCE_BATCH`] in
/// flight at most, each [`FENCE_TRIES`] times at most.
fn hand(set: &mut [(Arc<Pending>, u8)], mut queue: impl FnMut(&Arc<Pending>)) {
    let mut room = FENCE_BATCH.saturating_sub(set.iter().filter(|(p, _)| in_flight(p)).count());
    for (p, tries) in set.iter_mut() {
        if room == 0 {
            break;
        }
        if *tries < FENCE_TRIES && released(p) {
            *tries += 1;
            room -= 1;
            queue(p);
        }
    }
}

/// The fence's wait: until every pipeline `snapshot` adds to its set is dealt
/// with (it returns whether the thread holds one), handing them to `queue`
/// while `memory` says there is room, `rest` between looks, at most `limit` by
/// `elapsed`. Returns the set and why it ended.
fn fence_wait(
    limit: Duration,
    mut elapsed: impl FnMut() -> Duration,
    mut snapshot: impl FnMut(&mut Vec<(Arc<Pending>, u8)>) -> bool,
    mut memory: impl FnMut() -> bool,
    mut queue: impl FnMut(&Arc<Pending>),
    mut rest: impl FnMut(),
) -> (Vec<(Arc<Pending>, u8)>, &'static str) {
    let mut set = Vec::new();
    loop {
        let in_hand = snapshot(&mut set);
        let left = set.iter().filter(|(p, tries)| open(p, *tries)).count();
        AT_FENCE.store(left as u64, Ordering::Relaxed);
        match fence_step(left, in_hand, memory(), elapsed(), limit) {
            Step::Done => return (set, DEALT_WITH),
            Step::Stop(why) => return (set, why),
            Step::Wait => {}
            Step::Hand => hand(&mut set, &mut queue),
        }
        rest();
    }
}

/// Called on the title's thread at the render phases' fence, the workers'
/// queue empty and the world not shown yet: waits until the pipelines the
/// guard kept back are made, `limit` at most (zero: no wait), and tells what
/// it did. What is left then stays on the list, made at its first draw as
/// before.
pub(super) fn fence(limit: Duration) -> Fence {
    let began = Instant::now();
    let kept_back = KEPT_BACK.load(Ordering::Relaxed);
    let made_before = MADE_LATER.load(Ordering::Relaxed);
    let (set, why) = if limit.is_zero() {
        (Vec::new(), "the wait is off (CMAC_KEPT_BACK_WAIT_S=0)")
    } else {
        let mut memory = None;
        let (set, why) = fence_wait(
            limit,
            || began.elapsed(),
            |set| {
                let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
                FENCE.store(true, Ordering::Relaxed);
                set.extend(kept.left.drain(..).map(|p| (p, 0)));
                LEFT.store(0, Ordering::Relaxed);
                IN_HAND.load(Ordering::Relaxed) != 0
            },
            || memory_fine(&mut memory),
            |p| super::start(p, super::QUEUED, false),
            || std::thread::sleep(FENCE_STEP),
        );
        // The ones the workers still have are made before the world shows too.
        let tail = Instant::now();
        while set.iter().any(|(p, _)| in_flight(p)) && tail.elapsed() < FENCE_TAIL {
            std::thread::sleep(FENCE_STEP);
        }
        (set, why)
    };
    let waited_for = set.len() as u64 + LEFT.load(Ordering::Relaxed);
    let made = set.iter().filter(|(p, _)| p.made.get().is_some_and(Option::is_some)).count() as u64;
    let refused = set.iter().filter(|(p, _)| p.made.get().is_some_and(Option::is_none)).count() as u64;
    {
        // What is left goes back on the list (the thread's counts go on from it).
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        kept.left.extend(set.into_iter().map(|(p, _)| p).filter(|p| released(p)));
        LEFT.store(kept.left.len() as u64, Ordering::Relaxed);
        AT_FENCE.store(0, Ordering::Relaxed);
        FENCE.store(false, Ordering::Relaxed);
    }
    MADE_AT_FENCE.fetch_add(made, Ordering::Relaxed);
    let left = waited_for - made - refused;
    Fence {
        kept_back,
        made_before,
        waited_for,
        made,
        refused,
        left,
        why: fence_why(waited_for, left, why),
        waited: began.elapsed(),
    }
}

/// The fence's reason in its line: `why` its wait ended, but that none was
/// left when the title came to it, or that the wait ended with some given up
/// ([`FENCE_TRIES`]).
fn fence_why(waited_for: u64, left: u64, why: &'static str) -> &'static str {
    if waited_for == 0 {
        "none was left to make"
    } else if left != 0 && why == DEALT_WITH {
        "the ones left were released again each time they were made"
    } else {
        why
    }
}

/// [`fence_wait`]'s reason when nothing is left to wait for.
const DEALT_WITH: &str = "every one is dealt with";

/// Takes `p` for this thread to make, marked as a worker's is
/// ([`super::Queue::mark_taken`]) under the queue's lock, if it still stands
/// as released ([`released`]): whether it did. One a draw asked for
/// meanwhile is the queue's, or made.
fn take(p: &Pending) -> bool {
    let _queue = super::QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if !released(p) {
        return false;
    }
    p.queue_state.store(MAKING, Ordering::Relaxed);
    p.maker.store(super::worker_id(SLOT), Ordering::Release);
    true
}

/// How a making here ended ([`outcome`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// Made and kept.
    Made,
    /// The host refused it, or it is left out: not tried again.
    Refused,
    /// The guard paused meanwhile and it was released again: back on the
    /// list.
    KeptBack,
    /// Released again with the guard not paused (another rule's doing), or
    /// tried too often: left to its first draw, as before.
    Dropped,
}

/// [`Outcome`] for what `Pending::made` holds after the making (`None`:
/// released unmade; whether a pipeline), the guard paused or not, and
/// whether it may go back on the list.
fn outcome(made: Option<bool>, guard_low: bool, may_retry: bool) -> Outcome {
    match made {
        Some(true) => Outcome::Made,
        Some(false) => Outcome::Refused,
        None if guard_low && may_retry => Outcome::KeptBack,
        None => Outcome::Dropped,
    }
}

/// What the thread has done so far, for its lines.
#[derive(Default)]
struct Tally {
    made: u64,
    made_in_play: u64,
    asked_first: u64,
    refused: u64,
    dropped: u64,
    tries: u64,
    making: Duration,
    longest: Duration,
}

/// The thread: makes the pipelines of the list one at a time (the module's
/// words say when), and says how far it is every [`TELL_EVERY`] while any
/// is left, and once the list has been empty for [`SETTLED`].
fn run() {
    super::register_worker(SLOT);
    // Its blobs wait for room in the writer's queue, as a worker's do.
    super::super::blobs::waits_for_room();
    let (lock, mark) = (&super::PRIORITY_LOCKS[SLOT], &super::BOOSTED[SLOT]);
    let mut raised: Option<bool> = None;
    let began = Instant::now();
    let mut tally = Tally::default();
    let mut memory: Option<(Instant, bool)> = None;
    // When the counts were last said, how many were made then, and when
    // they are said next ([`TELL_EVERY`]).
    let mut told = Instant::now();
    let mut told_made = 0;
    let mut tell_every = TELL_EVERY;
    // When the list was found empty, when the last one was dealt with, and
    // the count the end was last said for.
    let mut empty_since: Option<Instant> = None;
    let mut last = began;
    let mut said_for = 0;
    let mut rest = Duration::ZERO;
    loop {
        std::thread::sleep(rest);
        // (Those left first: the count is then at least theirs.)
        let left = LEFT.load(Ordering::Relaxed);
        let kept_back = KEPT_BACK.load(Ordering::Relaxed);
        if left == 0 && FENCE.load(Ordering::Relaxed) {
            // The fence has them: the end is not said while it works.
            empty_since = None;
            rest = IDLE;
            continue;
        }
        if left == 0 {
            let since = *empty_since.get_or_insert_with(Instant::now);
            if kept_back != said_for && since.elapsed() >= SETTLED {
                said_for = kept_back;
                tracing::info!(
                    kept_back,
                    made_at_the_fence = MADE_AT_FENCE.load(Ordering::Relaxed),
                    made_later = tally.made,
                    made_later_in_play = tally.made_in_play,
                    asked_for_first = tally.asked_first,
                    not_kept = tally.refused + tally.dropped,
                    making_ms = tally.making.as_millis() as u64,
                    longest_ms = tally.longest.as_millis() as u64,
                    s = format_args!("{:.1}", last.duration_since(began).as_secs_f64()),
                    "pipelines kept back: every one is dealt with (s: from the first kept back to the last made)"
                );
            }
            rest = IDLE;
            continue;
        }
        empty_since = None;
        let playing = in_play(
            super::PHASES_DONE.load(Ordering::Relaxed),
            super::PHASES_HOOKED.load(Ordering::Relaxed),
            super::startup_active(),
        );
        let held_by = if FENCE.load(Ordering::Relaxed) {
            // The fence has the list, and the workers make its pipelines (2026-12-22).
            Some(("the render phases' fence", HELD_BACK))
        } else if playing && !IN_PLAY {
            Some(("the title playing", IDLE))
        } else if playing && title_busy() {
            Some(("the title's own pipelines", HELD_BACK))
        } else if playing && !calm(now_ms(), SLOW_AT_MS.load(Ordering::Relaxed)) {
            Some(("a slow frame", HELD_BACK))
        } else if !memory_fine(&mut memory) {
            Some(("memory", IDLE))
        } else {
            None
        };
        if told.elapsed() >= tell_every {
            tell_every = if tally.made == told_made { (tell_every * 2).min(TELL_MOST) } else { TELL_EVERY };
            told = Instant::now();
            told_made = tally.made;
            tracing::info!(
                kept_back,
                made_at_the_fence = MADE_AT_FENCE.load(Ordering::Relaxed),
                made_later = tally.made,
                made_later_in_play = tally.made_in_play,
                asked_for_first = tally.asked_first,
                not_kept = tally.refused + tally.dropped,
                left,
                waits_for = held_by.map_or("nothing", |(what, _)| what),
                free_physical_mib = ?super::avail_phys_bytes().map(|n| n >> 20),
                "pipelines kept back: being made in the background (every 10 s while some are made, less often while they wait)"
            );
        }
        if let Some((_, wait)) = held_by {
            rest = wait;
            continue;
        }
        rest = Duration::ZERO;
        let Some(p) = next() else {
            continue;
        };
        last = Instant::now();
        if !take(&p) {
            // A draw asked for it first: queued, being made or made.
            tally.asked_first += 1;
            put_down(None);
            continue;
        }
        // Below the title's threads, as a worker in play; raised by a thread
        // that waits for this very pipeline, and set back after it.
        raised = super::set_own_priority(lock, mark, raised, false, |normal| {
            super::set_own_thread_priority(normal);
        });
        let at = Instant::now();
        {
            // Cleared however the making ends, as a worker's.
            let _making = super::Making::new(&p.maker, super::worker_id(SLOT));
            p.make_caught();
        }
        raised = super::after_made(lock, mark, raised);
        let took = at.elapsed();
        last = Instant::now();
        tally.tries += 1;
        tally.making += took;
        tally.longest = tally.longest.max(took);
        let guard_low = super::DRAWN_COMMIT_LOW.load(Ordering::Relaxed);
        // (Each goes back four times at most, counted over all of them: a
        // guard that pauses and resumes for good cannot keep this going.)
        let may_retry = tally.tries < kept_back.saturating_mul(4);
        let made = p.made.get().map(Option::is_some);
        let mut back = None;
        match outcome(made, guard_low, may_retry) {
            Outcome::Made => {
                tally.made += 1;
                tally.made_in_play += u64::from(playing);
                MADE_LATER.fetch_add(1, Ordering::Relaxed);
            }
            Outcome::Refused => tally.refused += 1,
            Outcome::Dropped => tally.dropped += 1,
            Outcome::KeptBack => {
                back = Some(p);
                // The memory is read again before the next.
                memory = None;
            }
        }
        put_down(back);
        if playing {
            rest = rest_after(took);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{REQUESTED, Shader};
    use super::*;

    const GIB: u64 = 1 << 30;

    fn of(name: &str) -> Arc<Pending> {
        Arc::new(Pending::new(vec![Arc::new(Shader::for_test("vertex", name))], None))
    }

    #[test]
    fn nothing_is_made_under_the_guards_resume_line_or_on_a_reading_not_given() {
        // 2026-12-22: 257 MB free with 41 GB of commit headroom.
        assert!(!room(Some(257 << 20), Some(41 * GIB)));
        assert!(!room(Some(2 * GIB + GIB / 4), Some(41 * GIB)), "between the guard's pause and its resume");
        assert!(!room(Some(2 * GIB + GIB / 2 - 1), Some(41 * GIB)));
        // (2,561 MB: where the guard resumed in that run.)
        assert!(room(Some(2561 << 20), Some(41 * GIB)));
        assert!(room(Some(2 * GIB + GIB / 2), Some(6 * GIB)));
        assert!(!room(Some(8 * GIB), Some(6 * GIB - 1)), "the commit headroom counts too");
        assert!(!room(None, Some(41 * GIB)));
        assert!(!room(Some(8 * GIB), None));
    }

    #[test]
    fn only_what_the_guard_stands_over_is_made_later() {
        assert!(wanted_for(false, false, false, || true), "one earlier runs drew");
        assert!(wanted_for(false, true, false, || panic!("not asked")), "a quad mask variant");
        assert!(wanted_for(false, false, true, || panic!("not asked")), "one of the world's load");
        assert!(!wanted_for(false, false, false, || false), "one nothing ever drew is left to its first draw");
        assert!(!wanted_for(true, true, true, || panic!("not asked")), "compute pipelines are always kept");
    }

    #[test]
    fn a_pipeline_is_noted_once_and_taken_only_while_no_draw_asked_for_it() {
        let p = of("kept-back");
        assert!(!released(&p), "not passed over yet");
        p.warmed.store(true, Ordering::Relaxed);
        assert!(released(&p));
        let mut kept = Kept::new();
        assert!(kept.add(&p));
        assert!(!kept.add(&p), "once a run");
        assert_eq!(kept.left.len(), 1);
        assert!(take(&p));
        assert_eq!(p.queue_state.load(Ordering::Relaxed), MAKING);
        assert_eq!(p.maker.load(Ordering::Acquire), super::super::worker_id(SLOT));
        // (A thread that waits for it raises this one: `boost_maker`.)
        assert_eq!(super::super::boost_target(p.maker.load(Ordering::Acquire), false), Some(SLOT));
        assert!(!take(&p), "taken once");
        // A draw asked for it first: the queue's, as before.
        let asked = of("asked-for");
        asked.warmed.store(true, Ordering::Relaxed);
        asked.asked.store(7, Ordering::Relaxed);
        assert!(!take(&asked));
        assert_eq!(asked.queue_state.load(Ordering::Relaxed), NOT_QUEUED);
        assert_eq!(asked.maker.load(Ordering::Acquire), 0);
        let queued = of("queued");
        queued.warmed.store(true, Ordering::Relaxed);
        queued.queue_state.store(REQUESTED, Ordering::Relaxed);
        assert!(!take(&queued));
        assert_eq!(queued.queue_state.load(Ordering::Relaxed), REQUESTED);
    }

    #[test]
    fn a_slow_frame_holds_the_making_back_for_a_quarter_of_a_second() {
        assert!(slow_frame(50_000, 16_000), "20 a second, whatever the pace");
        assert!(slow_frame(33_400, 16_700), "a frame dropped at 60 a second");
        assert!(!slow_frame(25_000, 16_000), "half as long again is not");
        assert!(!slow_frame(15_000, 10_000), "light and heavy frames in turn");
        assert!(!slow_frame(9_000, 4_000), "twice as long, but only 5 ms over");
        assert!(!slow_frame(16_000, 0), "no pace yet");
        assert_eq!(smooth(0, 16_000), 16_000);
        assert_eq!(smooth(16_000, 16_000), 16_000);
        assert_eq!(smooth(16_000, 5_000_000), (16_000 * 7 + SLOW_FRAME_US) / 8, "a hitch moves the pace little");
        assert_eq!(smooth(0, 5_000_000), SLOW_FRAME_US);
        assert!(calm(1, 0), "no slow frame ever");
        assert!(!calm(1_000, 900));
        assert!(!calm(1_149, 900));
        assert!(calm(1_150, 900));
    }

    #[test]
    fn it_is_paced_only_once_the_title_plays() {
        assert!(in_play(true, true, false));
        assert!(!in_play(false, true, false), "the menu after the hold, the world's load");
        assert!(!in_play(false, true, true), "the startup compile");
        assert!(!in_play(false, false, true));
        assert!(in_play(false, false, false), "no render-phase wait placed: from the hold's end");
        assert_eq!(rest_after(Duration::from_millis(1)), REST_LEAST);
        assert_eq!(rest_after(Duration::from_millis(10)), Duration::from_millis(30));
        assert_eq!(rest_after(Duration::from_secs(2)), REST_MOST);
    }

    /// The fence's wait with a clock of its own ([`FENCE_STEP`] a look) over
    /// `n` pipelines kept back, the memory fine from `fine_from` on; `queue` is
    /// what the workers' queue does with one handed, `worked` what the workers
    /// have done by the next look. Returns the set, why it ended, how long it
    /// took and how many were handed.
    fn wait_over(
        n: usize,
        limit: Duration,
        fine_from: Duration,
        queue: impl Fn(&Arc<Pending>),
        worked: impl Fn(&[Arc<Pending>]),
    ) -> (Vec<(Arc<Pending>, u8)>, &'static str, Duration, u32) {
        use std::cell::Cell;
        let kept: Vec<_> = (0..n).map(|i| of(&format!("fence-{n}-{i}"))).collect();
        for p in &kept {
            p.warmed.store(true, Ordering::Relaxed);
            assert!(released(p));
        }
        let (clock, taken, handed) = (Cell::new(Duration::ZERO), Cell::new(false), Cell::new(0u32));
        let (set, why) = fence_wait(
            limit,
            || clock.get(),
            |set| {
                if !taken.replace(true) {
                    set.extend(kept.iter().cloned().map(|p| (p, 0)));
                }
                false
            },
            || clock.get() >= fine_from,
            |p| {
                handed.set(handed.get() + 1);
                queue(p);
            },
            || {
                clock.set(clock.get() + FENCE_STEP);
                worked(&kept);
            },
        );
        AT_FENCE.store(0, Ordering::Relaxed);
        (set, why, clock.get(), handed.get())
    }

    /// As a worker leaves one it made (here: refused by the host, the one
    /// ending a test can give it).
    fn dealt_with(p: &Pending) {
        let _ = p.made.set(None);
    }

    #[test]
    fn the_fence_waits_for_the_kept_back_set_and_stops_at_its_time_limit() {
        let limit = Duration::from_secs(60);
        assert_eq!(fence_step(0, false, false, Duration::ZERO, limit), Step::Done, "none kept back: no wait");
        assert_eq!(fence_step(0, true, false, Duration::ZERO, limit), Step::Wait, "the thread still makes one");
        assert_eq!(fence_step(3, false, false, Duration::from_secs(59), limit), Step::Wait);
        assert_eq!(fence_step(3, false, true, Duration::from_secs(59), limit), Step::Hand);
        assert_eq!(fence_step(3, false, true, limit, limit), Step::Stop("the time limit"));
        assert_eq!(fence_step(3, false, false, limit, limit), Step::Stop("the time limit, the memory still short"));

        // The memory never comes back: nothing is made into it, and the title
        // goes on at the limit with all of them left, as before this change.
        let (set, why, took, handed) = wait_over(3, limit, Duration::MAX, |_| panic!("no memory"), |_| ());
        assert_eq!((why, took, handed), ("the time limit, the memory still short", limit, 0));
        assert!(set.iter().all(|(p, _)| released(p)));
        assert_eq!(fence_why(3, 3, why), why);

        // The memory is back after 2 s (the trimmer): each is handed to the
        // workers once, and the wait ends when they are done, long before the limit.
        let (set, why, took, handed) = wait_over(
            3,
            limit,
            Duration::from_secs(2),
            |p| p.queue_state.store(super::super::QUEUED, Ordering::Relaxed),
            |kept| kept.iter().filter(|p| in_flight(p)).for_each(|p| dealt_with(p)),
        );
        assert_eq!((why, handed), (DEALT_WITH, 3));
        assert_eq!(took, Duration::from_secs(2) + FENCE_STEP, "one look after the memory's return");
        assert!(set.iter().all(|(p, tries)| p.made.get().is_some() && *tries == 1));

        // The workers never finish (a hang): the limit ends the wait all the same.
        let (set, why, took, handed) =
            wait_over(2, limit, Duration::ZERO, |p| p.queue_state.store(MAKING, Ordering::Relaxed), |_| ());
        assert_eq!((why, took, handed), ("the time limit", limit, 2));
        assert!(set.iter().all(|(p, _)| in_flight(p)));
    }

    #[test]
    fn the_fence_hands_a_batch_at_a_time_and_gives_one_up_that_is_released_each_time() {
        let limit = Duration::from_secs(60);
        // 300 kept back: 256 with the workers at most, the rest as those are done.
        let most = std::cell::Cell::new(0usize);
        let (set, why, _, handed) = wait_over(
            300,
            limit,
            Duration::ZERO,
            |p| p.queue_state.store(super::super::QUEUED, Ordering::Relaxed),
            |kept| {
                most.set(most.get().max(kept.iter().filter(|p| in_flight(p)).count()));
                kept.iter().filter(|p| in_flight(p)).for_each(|p| dealt_with(p));
            },
        );
        assert_eq!((why, handed, most.get()), (DEALT_WITH, 300, FENCE_BATCH));
        assert_eq!(set.len(), 300);
        // One the guard (or another rule) releases again each time it is made:
        // handed eight times, then left to its first draw; the wait does not go
        // on to the limit for it.
        let (set, why, took, handed) = wait_over(1, limit, Duration::ZERO, |p| assert!(released(p)), |_| ());
        assert_eq!((why, handed), (DEALT_WITH, u32::from(FENCE_TRIES)));
        assert_eq!(took, FENCE_STEP * u32::from(FENCE_TRIES));
        assert!(released(&set[0].0) && !open(&set[0].0, set[0].1));
        assert_eq!(fence_why(1, 1, why), "the ones left were released again each time they were made");
        assert_eq!(fence_why(0, 0, why), "none was left to make");
        assert_eq!(fence_why(5, 0, why), DEALT_WITH);
    }

    #[test]
    fn one_the_guard_refuses_again_goes_back_and_one_left_out_does_not() {
        assert_eq!(outcome(Some(true), false, true), Outcome::Made);
        assert_eq!(outcome(Some(true), true, false), Outcome::Made);
        assert_eq!(outcome(Some(false), true, true), Outcome::Refused);
        assert_eq!(outcome(None, true, true), Outcome::KeptBack);
        assert_eq!(outcome(None, true, false), Outcome::Dropped, "tried too often");
        assert_eq!(outcome(None, false, true), Outcome::Dropped, "another rule released it");
    }
}
