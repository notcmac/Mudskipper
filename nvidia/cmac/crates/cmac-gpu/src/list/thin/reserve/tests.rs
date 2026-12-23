//! From vodka v0.9.0's scheduler tests (skuza-oss/vodka, GPL-3.0-or-later,
//! efb4938), crates/larp-gpu/src/list/thin.rs, 2026-12-22.
//! SPDX-License-Identifier: GPL-3.0-or-later.

use super::*;
use std::collections::VecDeque;
use std::sync::{Condvar, mpsc};
use std::time::{Duration, Instant};

/// No sleep of a pool here ends by itself: an entry left behind with translators
/// asleep shows as this running out.
const LONG: Duration = Duration::from_secs(30);
/// Long enough for what must not happen to have happened.
const SHORT: Duration = Duration::from_millis(120);

fn leaked(n: usize) -> &'static AtomicUsize {
    Box::leak(Box::new(AtomicUsize::new(n)))
}

fn reserve(max: usize, active: usize, live: usize) -> Reserve {
    Reserve { max, phase: None, adaptive: None, active: leaked(active), live: leaked(live) }
}

fn room(now: usize) -> Room {
    Room { now, burst: false }
}

/// A recording of `chunks` chunks as the queue holds it; each chunk is its
/// number. (Too large for the streams kept to use again, which other tests take
/// theirs from.)
fn job(chunks: u64) -> Arc<Recording> {
    let recording = Arc::new(Recording::new(0));
    let mut inner = held(&recording.inner);
    inner.chunks.extend((0..chunks).map(|i| {
        let mut words = Vec::with_capacity(16 * super::super::CHUNK + 1);
        words.push(i);
        words
    }));
    inner.scheduled = true;
    drop(inner);
    recording
}

fn id(recording: &Arc<Recording>) -> usize {
    Arc::as_ptr(recording) as usize
}

fn ids(queue: &VecDeque<Arc<Recording>>) -> Vec<usize> {
    queue.iter().map(id).collect()
}

fn queue(entries: impl IntoIterator<Item = Arc<Recording>>) -> early::Ready {
    let mut ready = early::Ready::new();
    ready.queue.extend(entries);
    ready
}

/// Each of the two ways a recording is asked for.
fn asked() -> [Arc<Recording>; 2] {
    let asked: [Arc<Recording>; 2] = std::array::from_fn(|_| job(1));
    asked[0].required.store(true, Release);
    asked[1].waiters.store(1, Release);
    asked
}

fn shed() -> &'static AdaptiveShed {
    Box::leak(Box::new(AdaptiveShed::default()))
}

#[test]
fn the_limit_is_off_unless_a_count_is_asked_for_and_needs_the_marks() {
    let never = [
        None, Some(""), Some("0"), Some(" 0 "), Some("off"), Some("on"), Some("true"), Some("-1"), Some("4.5"),
        Some("four"), Some("4 6"), Some("99999999999999999999999999"),
    ];
    for asked in never {
        assert_eq!(background_max_from(asked, true), 0, "{asked:?}");
        assert_eq!(background_max_from(asked, false), 0, "{asked:?}");
    }
    for (asked, max) in [("1", 1), ("4", 4), (" 6 ", 6), ("64", 64)] {
        assert_eq!(background_max_from(Some(asked), true), max);
        assert_eq!(background_max_from(Some(asked), false), 0, "no recording is marked for its submission");
    }
    let ours = Reserve::ours();
    assert!(std::ptr::eq(ours.active, &send::ACTIVE_WORKERS) && std::ptr::eq(ours.live, &send::LIVE_WORKERS));
}

#[test]
fn working_ahead_has_the_least_of_the_translators_there_are_and_the_limit() {
    for live in [0, 1, 4, 6] {
        for max in [1, 4, 6, 8] {
            for n in [6, 2, 1] {
                let cap = reserve(max, 0, live);
                assert!(cap.on() && cap.constrained());
                assert_eq!(cap.limit(n, 0), live.min(n).min(max));
                for active in 0..=live + 1 {
                    cap.active.store(active, Release);
                    assert_eq!(cap.room(n), room(live.min(n).min(max).saturating_sub(active)));
                }
                // Off: as many as were asked for, whoever lives.
                let off = Reserve { max: 0, ..cap };
                assert!(!off.on() && !off.constrained());
                assert_eq!(off.limit(n, 0), n);
            }
        }
    }
}

#[test]
fn places_are_withheld_from_those_there_are_also_with_a_phase_and_a_submission() {
    let shed = shed();
    let bus = Backlog::default();
    let phase = Box::leak(Box::new(Phase { recording: AtomicUsize::new(1), submitting: leaked(0) }));
    let cap = Reserve { adaptive: Some(shed), ..reserve(0, 0, 6) };
    assert_eq!(cap.room(6), room(6));
    assert!(cap.on() && !cap.constrained());
    bus.publish(16, 0);
    shed.sample(&bus, 0);
    shed.sample(&bus, 8);
    assert!(cap.constrained());
    assert_eq!(cap.room(6), Room { now: 5, burst: true });
    shed.sample(&bus, 32);
    for n in [1, 2, 3, 6, 8, 12, super::super::MOST_THREADS] {
        for live in 0..=n {
            cap.live.store(live, Release);
            let available = if live == 0 { 0 } else { live.saturating_sub(2).max(1) };
            assert_eq!(cap.room(n).now, available);
        }
    }
    cap.live.store(6, Release);
    let wave = Reserve { max: 2, phase: Some(phase), ..cap };
    assert_eq!(wave.room(6).now, 2);
    phase.submitting.store(1, Release);
    assert_eq!(wave.room(6).now, 4);
    cap.active.store(4, Release);
    for demanded in asked() {
        let mut ready = queue([job(1), demanded.clone()]);
        assert!(Arc::ptr_eq(&look_of(&mut ready, 0, wave, 6, true, true).taken.unwrap(), &demanded));
        let left = look_of(&mut ready, 0, wave, 6, true, true);
        assert!(left.taken.is_none() && left.capped && left.timed);
    }
    let mut place = send::Counted::new(cap.active);
    let ready = Mutex::new(early::Ready::new());
    let limit = || wave.limit(6, wave.withheld());
    for demanded in asked() {
        assert!(!demanded.yields_to(&mut place, &ready, wave, limit));
    }
    assert!(job(2).yields_to(&mut place, &ready, wave, limit));
    assert_eq!(cap.active.load(Acquire), 4);
    assert_eq!(held(&ready).queue.len(), 1);
}

#[test]
fn with_no_place_withheld_wakes_and_picks_are_as_without_the_switch() {
    let shed = shed();
    let cap = Reserve { adaptive: Some(shed), ..reserve(0, 0, 6) };
    let mut ready = queue((0..5).map(|_| job(1)));
    assert!(!look_of(&mut ready, 3, cap, 6, false, true).more);
    shed.recovered.store(true, Release);
    assert!(look_of(&mut ready, 3, cap, 6, false, true).more);
    shed.wake_recovered(|| {});
    let found = look_of(&mut ready, 3, cap, 6, false, true);
    assert!(found.taken.is_some() && !found.more && !found.capped && !found.timed);
}

#[test]
fn a_recovery_with_the_queue_held_cancels_a_yield_against_the_old_limit() {
    let shed = shed();
    let bus = Backlog::default();
    let ready = Mutex::new(early::Ready::new());
    let cap = Reserve { adaptive: Some(shed), ..reserve(0, 5, 6) };
    let mut place = send::Counted::new(cap.active);
    bus.publish(4, 0);
    shed.sample(&bus, 0);
    shed.sample(&bus, 8);
    bus.publish(0, 0);
    shed.sample(&bus, 9);
    let limit = || {
        if ready.try_lock().is_err() {
            shed.sample(&bus, 59);
        }
        cap.limit(6, cap.withheld())
    };
    assert!(!job(2).yields_to(&mut place, &ready, cap, limit));
    assert!(held(&ready).queue.is_empty());
    assert_eq!(cap.active.load(Acquire), 6);
    assert!(!cap.constrained());
}

#[test]
fn the_phase_keeps_the_fixed_limit_until_the_hook_is_placed() {
    // The settings read once and the hook placed once are another process's.
    const CHILD: &str = "TEST_CMAC_BACKGROUND_PHASE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(CHILD, "1")
            .env("CMAC_REV9", "demand")
            .env("CMAC_THIN_BACKGROUND_MAX", "2")
            .env("CMAC_THIN_BACKGROUND_PHASE", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    assert!(demand::start());
    let live = leaked(5);
    let limit = || Reserve { live, ..Reserve::ours() }.limit(6, 0);
    assert!(background_phase_requested());
    assert!(enter_recording_task().is_none());
    assert_eq!(limit(), 2);

    enable_background_phase();
    assert_eq!(limit(), 5);
    let recording = enter_recording_task().unwrap();
    assert_eq!(limit(), 2);
    drop(recording);
    assert_eq!(limit(), 5);
}

#[test]
fn only_recording_without_a_submission_applies_the_phases_limit() {
    let phase = Box::leak(Box::new(Phase { recording: AtomicUsize::new(0), submitting: leaked(0) }));
    let fixed = reserve(2, 0, 5);
    let dynamic = Reserve { phase: Some(phase), ..fixed };
    for (recording, submitting, expected) in [(0, 0, 5), (2, 0, 2), (1, 1, 5), (0, 1, 5)] {
        phase.recording.store(recording, Release);
        phase.submitting.store(submitting, Release);
        assert_eq!(dynamic.room(6).now, expected);
        assert_eq!(fixed.room(6).now, 2);
    }
}

#[test]
fn a_translator_looks_at_the_phase_again_with_the_queue_held() {
    for submission in [false, true] {
        let phase = Box::leak(Box::new(Phase { recording: AtomicUsize::new(1), submitting: leaked(0) }));
        let cap = Reserve { phase: Some(phase), ..reserve(1, 1, 4) };
        let ready = Mutex::new(early::Ready::new());
        let mut place = send::Counted::new(cap.active);
        // The change comes between the first look at the limit and the second,
        // which alone holds the queue.
        let limit = || {
            if ready.try_lock().is_err() {
                if submission {
                    phase.submitting.store(1, Release);
                } else {
                    phase.recording.store(0, Release);
                }
            }
            cap.limit(4, 0)
        };
        assert!(!job(2).yields_to(&mut place, &ready, cap, limit));
        assert!(!phase.active());
        assert!(held(&ready).queue.is_empty());
        assert_eq!(cap.active.load(Acquire), 2);
    }
}

#[test]
fn what_is_asked_for_is_taken_past_the_limit_and_the_rest_waits_for_room() {
    // Six translators, four of them at work, a limit of four: no room.
    let cap = reserve(4, 4, 6);
    let [a, b] = [job(1), job(1)];
    let mut ready = queue([a.clone(), b.clone()]);
    for submitting in [false, true] {
        let found = look_of(&mut ready, 2, cap, 6, submitting, true);
        assert!(found.taken.is_none() && found.capped && !found.more);
        assert!(!found.timed, "the limit alone ends with an event: no time limit");
    }
    assert_eq!(ids(&ready.queue), [id(&a), id(&b)]);
    // An empty queue keeps nobody from anything.
    let found = look_of(&mut early::Ready::new(), 2, cap, 6, false, true);
    assert!(found.taken.is_none() && !found.capped && !found.timed && !found.more);
    // Each way of being asked for, with no submission waiting, behind the others.
    for asked in asked() {
        ready.queue.push_back(asked.clone());
        let found = look_of(&mut ready, 2, cap, 6, false, true);
        assert!(Arc::ptr_eq(&found.taken.unwrap(), &asked));
        assert!(!found.capped && !found.timed && !found.more);
        assert_eq!(ids(&ready.queue), [id(&a), id(&b)]);
    }
    // A waiting submission's first, the largest of them first; then the oldest
    // of the others asked for; those nothing asks for stay.
    let [required, waited] = asked();
    let heavy = job(1);
    heavy.required.store(true, Release);
    heavy.pending_words.store(900, Release);
    required.pending_words.store(9, Release);
    let order = |submitting: bool| {
        let mut ready = queue([&a, &waited, &required, &b, &heavy].map(Arc::clone));
        let taken: Vec<_> = std::iter::from_fn(|| look_of(&mut ready, 0, cap, 6, submitting, true).taken)
            .map(|r| id(&r))
            .collect();
        assert_eq!(ids(&ready.queue), [id(&a), id(&b)]);
        taken
    };
    assert_eq!(order(true), [&heavy, &required, &waited].map(id));
    assert_eq!(order(false), [&waited, &required, &heavy].map(id));

    // Room for one: the oldest, and no other translator is told.
    cap.active.store(3, Release);
    let mut ready = queue([a.clone(), b.clone()]);
    let found = look_of(&mut ready, 2, cap, 6, false, true);
    assert!(Arc::ptr_eq(&found.taken.unwrap(), &a) && !found.capped && !found.more);
    // (The caller counts itself from here on.)
    cap.active.store(4, Release);
    assert!(look_of(&mut ready, 2, cap, 6, true, true).taken.is_none());

    // Room for more than this one takes: a sleeping one is told.
    cap.active.store(1, Release);
    let mut ready = queue([a.clone(), b.clone()]);
    assert!(look_of(&mut ready, 2, cap, 6, false, true).more);
    cap.active.store(2, Release);
    assert!(!look_of(&mut ready, 2, cap, 6, false, true).more, "the last entry");
    let mut ready = queue([a.clone(), b.clone()]);
    assert!(!look_of(&mut ready, 0, cap, 6, false, true).more, "nobody sleeps");
    // More asked for than this one takes: one is told whatever the room.
    cap.active.store(6, Release);
    let [required, waited] = asked();
    let mut ready = queue([a.clone(), required, waited]);
    assert!(look_of(&mut ready, 1, cap, 6, false, true).more);
    assert!(!look_of(&mut ready, 1, cap, 6, false, true).more, "only work ahead is left");
    assert_eq!(ids(&ready.queue), [id(&a)]);
}

#[test]
fn a_sleeping_translator_is_woken_only_for_an_entry_one_may_take() {
    let ahead: [Arc<Recording>; 3] = std::array::from_fn(|_| job(1));
    let mut ready = early::Ready::new();
    assert_eq!(takers(&ready, 2, || unreachable!()), 0, "nothing queued");
    ready.queue.extend(ahead.iter().cloned());
    assert_eq!(takers(&ready, 0, || unreachable!()), 0, "nobody sleeps");
    assert_eq!(takers(&ready, 2, || room(0)), 0);
    assert_eq!(takers(&ready, 2, || room(1)), 1);
    assert_eq!(takers(&ready, 2, || room(5)), 2, "no more than sleep");
    // In a backlog of the streaming one more, for what is left: it is to see
    // the backlog's end.
    assert_eq!(takers(&ready, 2, || Room { now: 0, burst: true }), 1);
    assert_eq!(takers(&ready, 6, || Room { now: 1, burst: true }), 2);
    assert_eq!(takers(&ready, 6, || Room { now: 3, burst: true }), 3, "nothing is left");
    let [required, waited] = asked();
    ready.queue.push_back(required);
    assert_eq!(takers(&ready, 2, || room(0)), 1);
    ready.queue.push_front(waited);
    assert_eq!(takers(&ready, 2, || room(0)), 2);
    assert_eq!(takers(&ready, 6, || room(2)), 4);
    assert_eq!(takers(&ready, 6, || Room { now: 0, burst: true }), 3);
    ready.queue.retain(|r| r.demanded());
    assert_eq!(takers(&ready, 6, || unreachable!()), 2, "the room is not asked for what is asked for");

    // One entry queued: told for one asked for, or while there is room.
    let cap = reserve(4, 4, 6);
    let ready = Mutex::new(early::Ready::new());
    assert!(!give_to(&ahead[0], &ready, || 2, cap, || cap.room(6)), "no room");
    cap.active.store(3, Release);
    assert!(give_to(&ahead[1], &ready, || 2, cap, || cap.room(6)));
    assert!(give_to(&ahead[2], &ready, || 2, cap, || Room { now: 0, burst: true }), "to see the backlog's end");
    cap.active.store(6, Release);
    let [required, waited] = asked();
    for asked in [&waited, &required] {
        assert!(give_to(asked, &ready, || 2, cap, || unreachable!()));
    }
    assert_eq!(ids(&held(&ready).queue), [&ahead[0], &ahead[1], &ahead[2], &waited, &required].map(id));
    assert!(!give_to(&job(1), &ready, || 0, cap, || unreachable!()), "nobody sleeps");
    // Off: one is told whatever the entry.
    let off = Reserve { max: 0, ..cap };
    assert!(give_to(&job(1), &ready, || 2, off, || unreachable!()));
}

#[test]
fn a_translator_over_the_limit_gives_back_only_what_nothing_asks_for() {
    let ready = Mutex::new(early::Ready::new());
    // Four translators, a limit of two; this one and one more work ahead.
    let cap = reserve(2, 1, 4);
    let limit = || cap.limit(4, 0);
    let recording = job(3);
    let mut place = send::Counted::new(cap.active);
    assert!(!recording.yields_to(&mut place, &ready, cap, limit), "within the limit");
    // Two more took what a submission asked for.
    cap.active.store(4, Release);
    for asked in asked() {
        assert!(!asked.yields_to(&mut place, &ready, cap, limit));
    }
    {
        let _taken = held(&ready);
        assert!(!recording.yields_to(&mut place, &ready, cap, limit), "the queue is only tried");
    }
    assert_eq!(cap.active.load(Acquire), 4);
    assert!(held(&ready).queue.is_empty());
    assert!(recording.yields_to(&mut place, &ready, cap, limit));
    assert_eq!(cap.active.load(Acquire), 3);
    assert_eq!(ids(&held(&ready).queue), [id(&recording)]);
    assert!(held(&recording.inner).scheduled, "whoever takes it goes on with it");
    // Not given back twice, nor its place twice.
    let other = job(2);
    assert!(!other.yields_to(&mut place, &ready, cap, limit));
    drop(place);
    assert_eq!(cap.active.load(Acquire), 3);
    // The other one too, and then no more: two are left.
    cap.active.store(2, Release);
    let mut place = send::Counted::new(cap.active);
    assert!(other.yields_to(&mut place, &ready, cap, limit));
    cap.active.store(1, Release);
    let mut place = send::Counted::new(cap.active);
    assert!(!job(2).yields_to(&mut place, &ready, cap, limit));
    assert_eq!(ids(&held(&ready).queue), [id(&recording), id(&other)]);
    // Without a limit: never.
    let off = reserve(0, 5, 6);
    let mut place = send::Counted::new(off.active);
    assert!(!job(2).yields_to(&mut place, &ready, off, || unreachable!()));
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Event {
    /// A translator began this chunk of a recording.
    Chunk(usize, u64),
    Done(usize),
}

/// Where a chunk's translation stands still until the test lets it go on.
struct Gate {
    /// The chunks still let through (none: all).
    passes: Mutex<Option<usize>>,
    moved: Condvar,
}

impl Gate {
    fn new(shut: bool) -> Self {
        Gate { passes: Mutex::new(shut.then_some(0)), moved: Condvar::new() }
    }

    fn pass(&self) {
        let mut passes = held(&self.passes);
        loop {
            match *passes {
                None => return,
                Some(0) => passes = self.moved.wait(passes).unwrap_or_else(|e| e.into_inner()),
                Some(left) => {
                    *passes = Some(left - 1);
                    return;
                }
            }
        }
    }

    fn let_through(&self, chunks: usize) {
        let mut passes = held(&self.passes);
        *passes = Some(passes.unwrap_or(0) + chunks);
        drop(passes);
        self.moved.notify_all();
    }

    fn open(&self) {
        *held(&self.passes) = None;
        self.moved.notify_all();
    }

    fn shut(&self) {
        *held(&self.passes) = Some(0);
    }
}

/// Translating threads as [`super::super::start`] makes them, with a queue and
/// counts of their own. They look at it with [`look_of`], are given entries with
/// [`give_to`] and give them back with [`Recording::yields_to`]; a chunk's
/// translation is a stop at a gate.
struct Pool {
    queue: Mutex<early::Ready>,
    /// Changed with the queue's lock held.
    idle: AtomicUsize,
    work: Condvar,
    reserve: Reserve,
    /// The translators asked for.
    n: usize,
    submitting: &'static AtomicUsize,
    stop: AtomicBool,
    /// For chunks of recordings worked ahead, and of those asked for.
    gates: [Gate; 2],
    /// Translators inside a chunk nothing asks for, and the most there were.
    ahead: AtomicUsize,
    most: AtomicUsize,
    yields: AtomicUsize,
    /// Sleeps with a time limit.
    timed: AtomicUsize,
    events: mpsc::Sender<Event>,
}

/// Ends the pool's threads when the test is through with them, or fails.
struct Ending<'a>(&'a Pool);

impl Drop for Ending<'_> {
    fn drop(&mut self) {
        let pool = self.0;
        pool.stop.store(true, Release);
        pool.gates.iter().for_each(Gate::open);
        drop(held(&pool.queue));
        pool.work.notify_all();
    }
}

impl Pool {
    fn new(n: usize, max: usize, shut: bool) -> (Self, mpsc::Receiver<Event>) {
        let (events, seen) = mpsc::channel();
        let pool = Pool {
            queue: Mutex::new(early::Ready::new()),
            idle: AtomicUsize::new(0),
            work: Condvar::new(),
            reserve: reserve(max, 0, 0),
            n,
            submitting: leaked(0),
            stop: AtomicBool::new(false),
            gates: [Gate::new(shut), Gate::new(shut)],
            ahead: AtomicUsize::new(0),
            most: AtomicUsize::new(0),
            yields: AtomicUsize::new(0),
            timed: AtomicUsize::new(0),
            events,
        };
        (pool, seen)
    }

    fn idle(&self) -> usize {
        self.idle.load(Acquire)
    }

    fn active(&self) -> usize {
        self.reserve.active.load(Acquire)
    }

    fn at_least(&self, what: &str, count: &AtomicUsize, least: usize) {
        let until = Instant::now() + LONG;
        while count.load(Acquire) < least {
            assert!(Instant::now() < until, "never came: {what}");
            std::thread::yield_now();
        }
    }

    /// A translating thread.
    fn worker(&self) {
        self.reserve.live.fetch_add(1, AcqRel);
        loop {
            let (recording, mut place) = {
                let mut ready = held(&self.queue);
                loop {
                    let submitting = self.submitting.load(Acquire) != 0;
                    let found = look_of(&mut ready, self.idle(), self.reserve, self.n, submitting, true);
                    if let Some(recording) = found.taken {
                        if found.more {
                            self.work.notify_one();
                        }
                        break (recording, send::Counted::new(self.reserve.active));
                    }
                    if self.stop.load(Acquire) {
                        self.reserve.live.fetch_sub(1, Release);
                        return;
                    }
                    self.idle.fetch_add(1, AcqRel);
                    ready = if found.timed {
                        self.timed.fetch_add(1, AcqRel);
                        self.work.wait_timeout(ready, Duration::from_millis(20)).unwrap_or_else(|e| e.into_inner()).0
                    } else {
                        self.work.wait(ready).unwrap_or_else(|e| e.into_inner())
                    };
                    self.idle.fetch_sub(1, AcqRel);
                }
            };
            self.run(&recording, &mut place);
        }
    }

    /// [`Recording::run`]'s way through the chunks.
    fn run(&self, recording: &Arc<Recording>, place: &mut send::Counted) {
        let id = id(recording);
        let mut prev: Option<Vec<u64>> = None;
        loop {
            let chunk = {
                let mut inner = held(&recording.inner);
                if let Some(done) = prev.take() {
                    inner.kept.push(done);
                    recording.translated.fetch_add(1, Release);
                    if inner.chunks.is_empty() {
                        inner.scheduled = false;
                        recording.done.store(true, Release);
                        drop(inner);
                        recording.moved.notify_all();
                        let _ = self.events.send(Event::Done(id));
                        return;
                    }
                    if recording.yields_to(place, &self.queue, self.reserve, || self.reserve.limit(self.n, 0)) {
                        self.yields.fetch_add(1, AcqRel);
                        return;
                    }
                }
                inner.chunks.pop_front().expect("a queued recording has a chunk to translate")
            };
            let ahead = !recording.demanded();
            if ahead {
                let now = self.ahead.fetch_add(1, AcqRel) + 1;
                self.most.fetch_max(now, AcqRel);
            }
            let _ = self.events.send(Event::Chunk(id, chunk[0]));
            self.gates[usize::from(!ahead)].pass();
            if ahead {
                self.ahead.fetch_sub(1, AcqRel);
            }
            prev = Some(chunk);
        }
    }

    fn give(&self, recording: &Arc<Recording>) {
        if give_to(recording, &self.queue, || self.idle(), self.reserve, || self.reserve.room(self.n)) {
            self.work.notify_one();
        }
    }

    fn wake_takers(&self) {
        let wake = takers(&held(&self.queue), self.idle(), || self.reserve.room(self.n));
        for _ in 0..wake {
            self.work.notify_one();
        }
    }

    fn settle(&self, what: &str, settled: impl Fn(usize, usize) -> bool) {
        let until = Instant::now() + LONG;
        loop {
            let ready = held(&self.queue);
            if settled(ready.queue.len(), self.idle()) {
                return;
            }
            drop(ready);
            assert!(Instant::now() < until, "never came: {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// All is translated: every thread sleeps, with no place taken.
    fn rests(&self, workers: usize) {
        self.settle("every translator asleep at an empty queue", |queued, idle| queued == 0 && idle == workers);
        assert_eq!(self.active(), 0);
        assert_eq!(self.ahead.load(Acquire), 0);
    }
}

fn next(seen: &mpsc::Receiver<Event>) -> Event {
    seen.recv_timeout(LONG).expect("work was left behind with translators asleep")
}

/// Nothing happens: no translator began or ended anything.
fn nothing(seen: &mpsc::Receiver<Event>) {
    assert_eq!(seen.recv_timeout(SHORT).ok(), None);
}

/// Each of `want` comes, in any order, and nothing else meanwhile.
fn expect(seen: &mpsc::Receiver<Event>, want: impl IntoIterator<Item = Event>) {
    let mut want: Vec<Event> = want.into_iter().collect();
    while !want.is_empty() {
        let event = next(seen);
        let Some(at) = want.iter().position(|w| *w == event) else {
            panic!("{event:?} came while waiting for {want:?}")
        };
        want.swap_remove(at);
    }
}

/// What is left of `recordings` of `chunks` chunks, `begun` of them stopped
/// inside their first chunk and the others still queued.
fn rest(recordings: &[Arc<Recording>], begun: usize, chunks: u64) -> Vec<Event> {
    let mut events = Vec::new();
    for (i, recording) in recordings.iter().enumerate() {
        events.extend((u64::from(i < begun)..chunks).map(|chunk| Event::Chunk(id(recording), chunk)));
        events.push(Event::Done(id(recording)));
    }
    events
}

#[test]
fn the_end_of_recording_and_a_submission_wake_sleepers_with_nothing_queued() {
    // The last task's end alone, a submission alone, and both at once.
    for (exit, submit) in [(true, false), (false, true), (true, true)] {
        let (mut pool, seen) = Pool::new(4, 1, true);
        let phase = Box::leak(Box::new(Phase { recording: AtomicUsize::new(0), submitting: pool.submitting }));
        pool.reserve.phase = Some(phase);
        let pool = &pool;
        std::thread::scope(|scope| {
            let _ending = Ending(pool);
            for _ in 0..4 {
                scope.spawn(move || pool.worker());
            }
            pool.rests(4);
            let wave = phase.enter(|| pool.wake_takers());
            let nested = phase.enter(|| panic!("only the last task's end wakes anyone"));
            let jobs = [job(1), job(1), job(1), job(1)];
            jobs.iter().for_each(|r| pool.give(r));
            assert_eq!(next(&seen), Event::Chunk(id(&jobs[0]), 0));
            drop(nested);
            pool.settle("three sleepers behind the limit", |queued, idle| idle == 3 && queued == 3);
            assert_eq!(pool.active(), 1);

            let mut wave = Some(wave);
            let barrier = std::sync::Barrier::new(2);
            std::thread::scope(|race| {
                race.spawn(|| {
                    barrier.wait();
                    if submit {
                        pool.submitting.fetch_add(1, AcqRel);
                        jobs[3].required.store(true, Release);
                        pool.wake_takers();
                    }
                });
                barrier.wait();
                if exit {
                    drop(wave.take());
                }
            });
            // The first one still stands. All three sleepers must begin, also
            // where only one entry became asked for.
            expect(&seen, jobs[1..].iter().map(|r| Event::Chunk(id(r), 0)));
            assert_eq!(pool.active(), 4);
            assert_eq!(pool.timed.load(Acquire), 0);
            pool.submitting.store(0, Release);
            drop(wave);
            pool.gates.iter().for_each(Gate::open);
            expect(&seen, rest(&jobs, 4, 1));
            pool.rests(4);
        });
    }
}

#[test]
fn pools_of_one_four_and_six_keep_to_the_limit_and_leave_nothing_behind() {
    for workers in [1, 4, 6] {
        for max in [1, 4, 6, 8] {
            let limit = workers.min(max);
            let (pool, seen) = Pool::new(6, max, true);
            let pool = &pool;
            std::thread::scope(|scope| {
                let _ending = Ending(pool);
                for _ in 0..workers {
                    scope.spawn(move || pool.worker());
                }
                // From an empty queue with everyone asleep to a full one and
                // back, three times.
                for round in 0..3 {
                    pool.rests(workers);
                    let recordings: Vec<_> = (0..limit + 3).map(|_| job(2)).collect();
                    recordings.iter().for_each(|r| pool.give(r));
                    // The oldest begin, as many as the limit allows.
                    expect(&seen, recordings[..limit].iter().map(|r| Event::Chunk(id(r), 0)));
                    pool.settle("the rest waits", |queued, idle| queued == 3 && idle == workers - limit);
                    assert_eq!(pool.active(), limit);
                    if round == 0 {
                        nothing(&seen);
                    }
                    // Each place let go of goes to the next, with no one told.
                    pool.gates[0].open();
                    expect(&seen, rest(&recordings, limit, 2));
                    pool.rests(workers);
                    pool.gates[0].shut();
                }
            });
            assert_eq!(pool.most.load(Acquire), limit, "{workers} translators, a limit of {max}");
            assert_eq!(pool.timed.load(Acquire), 0, "no sleep under the limit has a time limit");
            assert_eq!(pool.reserve.live.load(Acquire), 0);
        }
    }
}

#[test]
fn sleepers_under_the_limit_are_told_at_once_of_what_is_asked_for() {
    // A thread waits for the oldest queued one, with no submission at all; a
    // waiting submission marks one; one marks two.
    for (submits, targets) in [(false, vec![4]), (true, vec![6]), (true, vec![5, 7])] {
        let (pool, seen) = Pool::new(6, 4, true);
        let pool = &pool;
        std::thread::scope(|scope| {
            let _ending = Ending(pool);
            for _ in 0..6 {
                scope.spawn(move || pool.worker());
            }
            pool.rests(6);
            let recordings: Vec<_> = (0..8).map(|_| job(2)).collect();
            recordings.iter().for_each(|r| pool.give(r));
            expect(&seen, recordings[..4].iter().map(|r| Event::Chunk(id(r), 0)));
            pool.settle("two sleep at a full queue", |queued, idle| queued == 4 && idle == 2);
            nothing(&seen);
            pool.submitting.store(usize::from(submits), Release);
            for &t in &targets {
                if submits {
                    recordings[t].required.store(true, Release);
                } else {
                    recordings[t].waiters.fetch_add(1, AcqRel);
                }
            }
            pool.wake_takers();
            // Taken past the limit, by threads that slept with no time limit.
            expect(&seen, targets.iter().map(|&t| Event::Chunk(id(&recordings[t]), 0)));
            let left = 4 - targets.len();
            pool.settle("only what is asked for left the queue", |queued, idle| {
                queued == left && idle == 2 - targets.len()
            });
            assert_eq!(pool.active(), 4 + targets.len());
            nothing(&seen);
            // It ends: its thread finds no room again and sleeps.
            pool.gates[1].open();
            expect(&seen, targets.iter().flat_map(|&t| [Event::Chunk(id(&recordings[t]), 1), Event::Done(id(&recordings[t]))]));
            pool.settle("the others still wait", |queued, idle| queued == left && idle == 2);
            assert_eq!(pool.active(), 4);
            nothing(&seen);
            pool.submitting.store(0, Release);
            pool.gates[0].open();
            let others: Vec<_> =
                recordings.iter().enumerate().filter(|(i, _)| !targets.contains(i)).map(|(_, r)| r.clone()).collect();
            expect(&seen, rest(&others, 4, 2));
            pool.rests(6);
        });
        assert_eq!(pool.most.load(Acquire), 4);
        assert_eq!(pool.timed.load(Acquire), 0);
    }
}

#[test]
fn a_place_let_go_of_goes_to_the_oldest_entry_with_no_one_told() {
    let (pool, seen) = Pool::new(6, 2, true);
    let pool = &pool;
    std::thread::scope(|scope| {
        let _ending = Ending(pool);
        for _ in 0..6 {
            scope.spawn(move || pool.worker());
        }
        pool.rests(6);
        let recordings: Vec<_> = (0..7).map(|_| job(1)).collect();
        recordings.iter().for_each(|r| pool.give(r));
        expect(&seen, recordings[..2].iter().map(|r| Event::Chunk(id(r), 0)));
        pool.settle("four sleep at a full queue", |queued, idle| queued == 5 && idle == 4);
        let mut running = vec![id(&recordings[0]), id(&recordings[1])];
        for next_up in 2..9 {
            // One ends, and nobody queues or tells anything.
            pool.gates[0].let_through(1);
            let Event::Done(ended) = next(&seen) else { panic!("a recording ends first") };
            let at = running.iter().position(|&r| r == ended).expect("one that ran");
            running.swap_remove(at);
            if let Some(recording) = recordings.get(next_up) {
                assert_eq!(next(&seen), Event::Chunk(id(recording), 0));
                running.push(id(recording));
                assert_eq!(pool.active(), 2);
            }
        }
        assert!(running.is_empty());
        pool.rests(6);
    });
    assert_eq!(pool.most.load(Acquire), 2);
    assert_eq!(pool.timed.load(Acquire), 0);
}

#[test]
fn at_a_chunk_boundary_work_ahead_makes_way_and_is_gone_on_with_in_order() {
    let (pool, seen) = Pool::new(4, 2, true);
    let pool = &pool;
    let ahead = [job(3), job(3)];
    // The chunks of each a translator began, in the order they came.
    let chunks: Mutex<[Vec<u64>; 2]> = Mutex::default();
    let began = |event: Event| match event {
        Event::Chunk(recording, chunk) => {
            let at = ahead.iter().position(|r| id(r) == recording).expect("one worked ahead");
            held(&chunks)[at].push(chunk);
        }
        Event::Done(recording) => assert!(ahead.iter().any(|r| id(r) == recording)),
    };
    std::thread::scope(|scope| {
        let _ending = Ending(pool);
        for _ in 0..4 {
            scope.spawn(move || pool.worker());
        }
        pool.rests(4);
        ahead.iter().for_each(|r| pool.give(r));
        (0..2).for_each(|_| began(next(&seen)));
        pool.settle("two sleep", |queued, idle| queued == 0 && idle == 2);
        // A submission's recordings come: taken past the limit.
        pool.submitting.fetch_add(1, AcqRel);
        let required = [job(1), job(1)];
        required.iter().for_each(|r| r.required.store(true, Release));
        required.iter().for_each(|r| pool.give(r));
        expect(&seen, required.iter().map(|r| Event::Chunk(id(r), 0)));
        pool.settle("everyone at work", |queued, idle| queued == 0 && idle == 0);
        assert_eq!(pool.active(), 4);
        // Each of those worked ahead is given back at its next chunk boundary,
        // submission or not, and its translator sleeps.
        for gave in 1..=2 {
            pool.gates[0].let_through(1);
            pool.at_least("given back", &pool.yields, gave);
            pool.settle("its translator sleeps", |queued, idle| queued == gave && idle == gave);
            assert_eq!(pool.active(), 4 - gave);
        }
        for recording in &ahead {
            assert!(held(&recording.inner).scheduled && !recording.done());
            assert_eq!(recording.translated.load(Acquire), 1);
        }
        nothing(&seen);
        // Those that end the submission's go on with those given back, each
        // where it stopped.
        pool.gates[1].open();
        for _ in 0..4 {
            match next(&seen) {
                Event::Done(recording) if required.iter().any(|r| id(r) == recording) => {}
                event => began(event),
            }
        }
        pool.submitting.fetch_sub(1, AcqRel);
        pool.settle("two at work again", |queued, idle| queued == 0 && idle == 2);
        assert_eq!(pool.active(), 2);
        assert_eq!(*held(&chunks), [[0, 1], [0, 1]]);
        pool.gates[0].open();
        (0..4).for_each(|_| began(next(&seen)));
        pool.rests(4);
    });
    assert_eq!(*held(&chunks), [[0, 1, 2], [0, 1, 2]], "each chunk once, in order");
    assert!(ahead.iter().all(|r| r.done() && r.translated.load(Acquire) == 3));
    assert_eq!(pool.yields.load(Acquire), 2);
    assert_eq!(pool.most.load(Acquire), 2);
    assert_eq!(pool.timed.load(Acquire), 0);
}

/// Submissions begin and end while the title records on: none of their
/// recordings, and none of the others, is left behind.
#[test]
fn submissions_beginning_and_ending_leave_nothing_behind_under_the_limit() {
    const RECORDINGS: usize = 600;
    let (pool, seen) = Pool::new(6, 4, false);
    let pool = &pool;
    let recorded: Mutex<Vec<Arc<Recording>>> = Mutex::new(Vec::new());
    let recording = AtomicBool::new(true);
    let submissions = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let _ending = Ending(pool);
        for _ in 0..6 {
            scope.spawn(move || pool.worker());
        }
        // The title's recording threads.
        scope.spawn(|| {
            for i in 0..RECORDINGS {
                let job = job(1 + (i % 3) as u64);
                held(&recorded).push(job.clone());
                pool.give(&job);
                spin::spin_until((i % 7) as u32 * 4, || false);
                // A submission for every hundred at the least, however the
                // threads are scheduled: it takes what came since.
                if (i + 1) % 100 == 0 {
                    pool.at_least("a submission began", &submissions, (i + 1) / 100);
                }
            }
            recording.store(false, Release);
        });
        // Its submitting thread: what was recorded since the last time.
        scope.spawn(|| {
            let until = Instant::now() + LONG;
            loop {
                let last = !recording.load(Acquire);
                let batch = std::mem::take(&mut *held(&recorded));
                if !batch.is_empty() {
                    submissions.fetch_add(1, AcqRel);
                    pool.submitting.fetch_add(1, AcqRel);
                    batch.iter().filter(|r| !r.done()).for_each(|r| r.required.store(true, Release));
                    pool.wake_takers();
                    for job in &batch {
                        loop {
                            let inner = held(&job.inner);
                            if job.done() {
                                break;
                            }
                            assert!(Instant::now() < until, "a submission's recording was left behind");
                            job.wait_for_change(inner, true, 5);
                        }
                    }
                    pool.submitting.fetch_sub(1, AcqRel);
                }
                if last {
                    return;
                }
                spin::spin_until(40, || false);
            }
        });
        let mut done = 0;
        while done < RECORDINGS {
            done += usize::from(matches!(next(&seen), Event::Done(_)));
        }
        pool.rests(6);
    });
    assert!(submissions.load(Acquire) >= RECORDINGS / 100);
    assert!(pool.most.load(Acquire) <= 4);
    assert_eq!(pool.timed.load(Acquire), 0);
    assert_eq!(pool.submitting.load(Acquire), 0);
}

#[test]
fn places_are_withheld_after_a_lasting_backlog_and_come_back_one_at_a_time() {
    for (waiting, age, detiles) in [(4, 0u64, 0), (1, 12, 0), (0, 0, 8)] {
        let shed = AdaptiveShed::default();
        let bus = Backlog::default();
        let check = |ms: u64, slots: usize| {
            shed.sample(&bus, age + ms);
            assert_eq!(shed.slots(), slots, "reads={waiting} age={age} pictures={detiles} at {ms}");
        };
        let pressure = |on| {
            bus.publish(if on { waiting } else { 0 }, 0);
            bus.detiles.store(if on { detiles } else { 0 }, Release);
        };
        pressure(true);
        check(0, 0);
        check(7, 0);
        pressure(false);
        check(8, 0);
        pressure(true);
        check(9, 0);
        check(16, 0);
        check(17, 1);
        check(40, 1);
        check(41, 2);
        pressure(false);
        check(50, 2);
        check(99, 2);
        pressure(true);
        check(100, 2);
        pressure(false);
        check(101, 2);
        shed.wake_recovered(|| panic!("a short lull frees no place"));
        check(151, 1);
        let mut wakes = 0;
        shed.wake_recovered(|| wakes += 1);
        shed.wake_recovered(|| wakes += 1);
        assert_eq!(wakes, 1);
        check(200, 1);
        check(201, 0);
        shed.wake_recovered(|| wakes += 1);
        assert_eq!(wakes, 2);
    }
}

#[test]
fn looks_that_race_at_an_old_read_take_one_step_only() {
    let bus = Backlog::default();
    let shed = AdaptiveShed::default();
    bus.publish(1, 1);
    shed.sample(&bus, 12);
    shed.sample(&bus, 13);
    assert_eq!(shed.slots(), 0);
    let race = |now, expected| {
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| shed.sample(&bus, now));
            }
        });
        assert_eq!(shed.slots(), expected);
    };
    race(100, 1);
    race(124, 2);
    assert_eq!(shed.steps(), [1, 1]);
    bus.publish(0, 0);
    shed.sample(&bus, 125);
    race(500, 1);
    race(550, 0);
}

#[test]
fn looks_that_race_begin_the_recovery_from_the_time_read_last() {
    let bus = Backlog::default();
    let shed = AdaptiveShed::default();
    bus.publish(4, 0);
    shed.sample(&bus, 0);
    let mut preempted = false;
    shed.sample_with(&bus, || {
        if !std::mem::replace(&mut preempted, true) {
            // Between reading the state and seeing no backlog, another look
            // withheld a place and the reads were done.
            shed.sample(&bus, 8);
            bus.publish(0, 0);
            2
        } else {
            25
        }
    });
    shed.sample(&bus, 74);
    assert_eq!(shed.slots(), 1);
    shed.sample(&bus, 75);
    assert_eq!(shed.slots(), 0);
}
