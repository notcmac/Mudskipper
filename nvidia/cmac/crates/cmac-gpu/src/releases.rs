//! Last references to host memory, let go away from the frame's threads and
//! away from the creations of others.
//!
//! Ported 2026-12-22. The gate below ([`making`], [`turn`]) is ours.
//!
//! The last reference to a buffer, a texture or a heap is the driver's destroy path:
//! unmap, free the address, destroy the allocation. No lock of theirs was held; the two
//! calls only must not meet. So:
//!
//! - what may be the last reference goes on a thread of its own ([`release_later`],
//!   [`release_each`], and `crate::host`'s reaper), never on the thread that
//!   lands, submits or records;
//! - it lets go one object at a time, so that a creation that begins meanwhile
//!   waits for one at most; and with `CMAC_RELEASE_GATE=1` (ours, off by default)
//!   that thread looks before each object whether a creation is under way
//!   ([`making`]) and holds the object back until none is and none began for a
//!   moment, at most for a set time ([`Timing`]);
//! - what is held back is bounded ([`RELEASE_PENDING_MOST`] and one larger heap):
//!   the memory of the card does not grow by waiting. What has no room is let go
//!   by its caller, as before.
//!
//! `CMAC_RELEASE_LATER=0`: everything is let go by its caller, as before.
//! `CMAC_RELEASE_GATE=1`: the release threads wait for creations. Off unless asked for
//! (review, 2026-12-22): the wait is ours, another port's release thread has none, and
//! nobody has seen it in the game. While creations follow each other without a pause it
//! holds each batch of the reaper back for up to 20 ms, and a reaper that falls behind
//! hands its batches back to the landing thread.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::panic::Location;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// `CMAC_RELEASE_LATER` (on; `0` or `off`: released by the caller, as before).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_RELEASE_LATER", "last references to host memory go on the release thread")
}

/// `CMAC_RELEASE_GATE=1` (or `on`): a release waits for a creation under way. Off unless
/// asked for, which has no such wait ([`gate_asked`]).
fn gate_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = gate_asked(std::env::var("CMAC_RELEASE_GATE").ok().as_deref());
        tracing::info!(on, "perf: releases wait until no creation is under way (CMAC_RELEASE_GATE)");
        on
    })
}

/// Whether `CMAC_RELEASE_GATE`'s value asks for the wait: `1` or `on` alone.
fn gate_asked(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("on"))
}

// ---------------------------------------------------------------------------
// The gate.

/// How long a release waits for the creations. The two waits bound what the
/// gate can add to the time an object's memory is held.
#[derive(Clone, Copy)]
struct Timing {
    /// No creation may have ended later than this before a release begins: a
    /// recording thread that made one buffer often makes the next at once.
    quiet: Duration,
    /// The longest a batch waits in all while little waits behind it.
    calm: Duration,
    /// The same while more than half of the backlog's bound waits behind it.
    behind: Duration,
}

/// Not measured in play: a frame at 50 fps for the first, so that a burst of
/// creations in one frame is let pass, and a moment for the second.
const TIMING: Timing = Timing {
    quiet: Duration::from_micros(200),
    calm: Duration::from_millis(20),
    behind: Duration::from_millis(2),
};

/// Between two looks at the gate.
const LOOK: Duration = Duration::from_micros(250);

/// The creations of host memory under way now, on any thread.
pub(crate) struct Gate {
    making: AtomicU32,
    /// When the last one ended, in microseconds since [`Gate::now`]'s start.
    ended: AtomicU64,
}

/// A creation under way ([`making`]), until dropped.
#[must_use]
pub(crate) struct Making<'a> {
    gate: &'a Gate,
    from: Instant,
    /// Who makes it, for the log.
    at: &'static Location<'static>,
}

impl Drop for Making<'_> {
    fn drop(&mut self) {
        self.gate.ended.store(Gate::now(), Ordering::Relaxed);
        self.gate.making.fetch_sub(1, Ordering::Release);
        let took = self.from.elapsed();
        if took >= SLOW {
            slow_making(took, self.at);
        }
    }
}

/// A creation that took as long as a release the log names ([`Release::end`]). 2026-12-28: the
/// two wait for the same lock of the driver's, and which one held it is seen only with both
/// there: the one that began first.
#[cold]
fn slow_making(took: Duration, at: &Location) {
    static SAID: AtomicU32 = AtomicU32::new(0);
    if SAID.fetch_add(1, Ordering::Relaxed) >= SLOW_SAID {
        return;
    }
    let file = at.file().rsplit(['/', '\\']).next().unwrap_or("?");
    tracing::warn!(ms = took.as_secs_f64() * 1e3, file, line = at.line(), "a slow creation of host memory");
}

impl Gate {
    const fn new() -> Self {
        Self { making: AtomicU32::new(0), ended: AtomicU64::new(0) }
    }

    /// Microseconds, from 1 (0 is "none ended yet").
    fn now() -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1_000_000
    }

    #[track_caller]
    fn making(&self) -> Making<'_> {
        self.making.fetch_add(1, Ordering::AcqRel);
        Making { gate: self, from: Instant::now(), at: Location::caller() }
    }

    /// No creation under way, and none ended within `quiet`.
    fn clear(&self, quiet: Duration) -> bool {
        self.making.load(Ordering::Acquire) == 0
            && Self::now().saturating_sub(self.ended.load(Ordering::Relaxed)) >= quiet.as_micros() as u64
    }

    /// Waits until the gate is clear, at most until `until`. Whether it was.
    fn wait(&self, quiet: Duration, until: Instant) -> bool {
        if self.clear(quiet) {
            return true;
        }
        let from = Instant::now();
        let clear = loop {
            let now = Instant::now();
            if now >= until {
                break false;
            }
            std::thread::sleep(LOOK.min(until - now));
            if self.clear(quiet) {
                break true;
            }
        };
        COUNTS.waits.fetch_add(1, Ordering::Relaxed);
        if !clear {
            COUNTS.beside.fetch_add(1, Ordering::Relaxed);
        }
        COUNTS.waited_us.fetch_add(from.elapsed().as_micros() as u64, Ordering::Relaxed);
        clear
    }
}

static GATE: Gate = Gate::new();

/// Around each creation of a buffer, a texture or a heap: while it lives, the
/// release threads hold their objects back ([`Timing`]). Two atomic counts and
/// two clock reads; it never waits.
#[track_caller]
pub(crate) fn making() -> Making<'static> {
    GATE.making()
}

/// Until when a batch of the reaper's (`crate::host`) may wait for creations in
/// all, with `backlog` bytes of `most` waiting.
pub(crate) fn patience(backlog: u64, most: u64) -> Instant {
    Instant::now() + if backlog > most / 2 { TIMING.behind } else { TIMING.calm }
}

/// Before each release on a release thread: waits while a creation is under
/// way, at most until `until`.
pub(crate) fn turn(until: Instant) {
    if on() && gate_on() {
        GATE.wait(TIMING.quiet, until);
    }
}

// ---------------------------------------------------------------------------
// What was done, for the report.

struct Counts {
    /// Batches taken by the release thread, and those let go by their caller
    /// because it was behind.
    later: AtomicU64,
    inline: AtomicU64,
    /// Times a release was held back for creations, times the wait ran out,
    /// and the time held back.
    waits: AtomicU64,
    beside: AtomicU64,
    waited_us: AtomicU64,
    /// The longest release of one object on a release thread.
    longest_us: AtomicU64,
    /// The most bytes that waited.
    peak: AtomicU64,
}

static COUNTS: Counts = Counts {
    later: AtomicU64::new(0),
    inline: AtomicU64::new(0),
    waits: AtomicU64::new(0),
    beside: AtomicU64::new(0),
    waited_us: AtomicU64::new(0),
    longest_us: AtomicU64::new(0),
    peak: AtomicU64::new(0),
};

/// A release of one object that took this long is named in the log.
const SLOW: Duration = Duration::from_millis(20);
/// The most such lines in a run.
const SLOW_SAID: u32 = 200;

/// One release under way, for its time and, where it is slow, its name
/// (2026-12-24: in a session of 2026-12-23 three releases of 148 to 161 ms fell
/// in the frames of 150 to 255 ms beside a load, and nothing said of what).
pub(crate) struct Release {
    from: Instant,
    /// The bytes of the streamed textures' heaps: fewer behind it, and the
    /// last texture of a heap took the heap with it.
    heaps: Option<u64>,
    /// The creations under way when it began.
    making: u32,
}

impl Release {
    pub(crate) fn begin() -> Self {
        Self {
            heaps: crate::texheap::bytes().map(|[heaps, _]| heaps),
            making: GATE.making.load(Ordering::Relaxed),
            from: Instant::now(),
        }
    }

    /// It is over: `what` was let go, of a batch of `batch` bytes.
    pub(crate) fn end(self, what: &'static str, batch: u64) {
        let took = self.from.elapsed();
        COUNTS.longest_us.fetch_max(took.as_micros() as u64, Ordering::Relaxed);
        if took < SLOW {
            return;
        }
        static SAID: AtomicU32 = AtomicU32::new(0);
        if SAID.fetch_add(1, Ordering::Relaxed) >= SLOW_SAID {
            return;
        }
        let now = crate::texheap::bytes().map(|[heaps, _]| heaps);
        let heaps_gone = self.heaps.zip(now).map_or(0, |(before, now)| before.saturating_sub(now));
        tracing::warn!(
            ms = took.as_secs_f64() * 1e3,
            what,
            batch_kib = batch >> 10,
            texture_heaps_gone_mb = heaps_gone >> 20,
            making_at_start = self.making,
            making_at_end = GATE.making.load(Ordering::Relaxed),
            "a slow release of host memory: threads that make some meanwhile wait for it"
        );
    }
}

/// Once a second from the sweep: a line a minute, if anything was released.
pub(crate) fn report(now_ms: u64) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let next = NEXT.load(Ordering::Relaxed);
    if now_ms < next || NEXT.compare_exchange(next, now_ms + 60_000, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let taken = |c: &AtomicU64| c.swap(0, Ordering::Relaxed);
    let (later, inline) = (taken(&COUNTS.later), taken(&COUNTS.inline));
    let (waits, beside, waited_us) = (taken(&COUNTS.waits), taken(&COUNTS.beside), taken(&COUNTS.waited_us));
    let (longest_us, peak) = (taken(&COUNTS.longest_us), taken(&COUNTS.peak));
    if later + inline + waits + longest_us == 0 {
        return;
    }
    tracing::info!(
        batches = later,
        by_callers = inline,
        held_back = waits,
        beside_creation = beside,
        held_back_ms = waited_us / 1000,
        longest_us,
        peak_kib = peak >> 10,
        "releases of host memory in the last minute"
    );
}

// ---------------------------------------------------------------------------
// The release thread.

/// Set once the run ends on a host failure (`crate::host`): a removed or hung
/// device. The process is about to end, and a release into that device gains
/// nothing and may not come back, so from then on what was to be released is
/// left alone.
static HOST_FAILING: AtomicBool = AtomicBool::new(false);

/// The host failed: nothing is released from now on.
pub(crate) fn stop() {
    HOST_FAILING.store(true, Ordering::Release);
}

/// The most bytes that wait for the release thread, but for one larger batch
/// (a heap of 128 MiB), which may wait beside them. Past it a release is made
/// by its caller, as before the thread existed: a release thread that falls
/// behind (the driver's destroy can take tens of milliseconds) must not become
/// a place where memory piles up unseen.
const RELEASE_PENDING_MOST: u64 = 64 << 20;
/// The most batches that wait for it, whatever their bytes.
const RELEASE_PENDING_BATCHES: usize = 256;

/// Something to let go piece by piece.
trait Gone: Send {
    /// Lets one object go; false once none is left.
    fn release_one(&mut self) -> bool;

    /// What it holds, for the log.
    fn what(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
}

impl<T: Send> Gone for Vec<T> {
    fn release_one(&mut self) -> bool {
        self.pop().is_some()
    }
}

/// One object of [`release_each`].
struct One<T>(Option<T>);

impl<T: Send> Gone for One<T> {
    fn release_one(&mut self) -> bool {
        self.0.take().is_some()
    }
}

/// One object with a name of its own for the log ([`release_named`]).
struct Named<T>(Option<T>, &'static str);

impl<T: Send> Gone for Named<T> {
    fn release_one(&mut self) -> bool {
        self.0.take().is_some()
    }

    fn what(&self) -> &'static str {
        self.1
    }
}

#[derive(Default)]
struct Waiting {
    batches: VecDeque<(Box<dyn Gone>, u64, bool)>,
    /// The bytes waiting or being released now, without the larger batch.
    bytes: u64,
    /// The larger batch's, 0 if none waits.
    large: u64,
}

struct Shared {
    waiting: Mutex<Waiting>,
    arrived: Condvar,
    most: u64,
    batches: usize,
    gate: Option<&'static Gate>,
    timing: Timing,
    stopped: &'static AtomicBool,
}

impl Shared {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The oldest batch, once there is one; its bytes stay counted until
    /// [`Shared::done`].
    fn next(&self) -> (Box<dyn Gone>, u64, bool, u64) {
        let mut waiting = self.waiting();
        loop {
            if let Some((gone, bytes, large)) = waiting.batches.pop_front() {
                let behind = if large { waiting.bytes } else { waiting.bytes - bytes };
                return (gone, bytes, large, behind);
            }
            waiting = self.arrived.wait(waiting).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn done(&self, bytes: u64, large: bool) {
        let mut waiting = self.waiting();
        if large {
            waiting.large = 0;
        } else {
            waiting.bytes -= bytes;
        }
    }

    fn work(&self) {
        loop {
            let (mut gone, bytes, large, behind) = self.next();
            let until =
                Instant::now() + if behind > self.most / 2 { self.timing.behind } else { self.timing.calm };
            loop {
                if self.stopped.load(Ordering::Acquire) {
                    std::mem::forget(gone);
                    break;
                }
                if let Some(gate) = self.gate {
                    gate.wait(self.timing.quiet, until);
                }
                let release = Release::begin();
                let released = gone.release_one();
                release.end(gone.what(), bytes);
                if !released {
                    break;
                }
            }
            self.done(bytes, large);
        }
    }
}

/// The release thread and what waits for it ([`release_later`]).
struct ReleaseQueue(Arc<Shared>);

impl ReleaseQueue {
    fn idle(
        most: u64,
        batches: usize,
        gate: Option<&'static Gate>,
        timing: Timing,
        stopped: &'static AtomicBool,
    ) -> Self {
        let waiting = Mutex::new(Waiting { batches: VecDeque::with_capacity(batches), bytes: 0, large: 0 });
        Self(Arc::new(Shared { waiting, arrived: Condvar::new(), most, batches, gate, timing, stopped }))
    }

    /// Starts the thread. At the ordinary priority: it holds the driver's lock
    /// while it releases, and a thread of a lower one could be put aside with
    /// that lock held while the frame's threads wait for it.
    fn start(self) -> Option<Self> {
        let shared = self.0.clone();
        std::thread::Builder::new()
            .name("cmac-release".into())
            .spawn(move || shared.work())
            .inspect_err(|e| tracing::warn!(error = %e, "could not start the release thread"))
            .ok()?;
        Some(self)
    }

    /// Takes `gone`, `bytes` of host memory, for the release thread. Hands it
    /// back where the backlog has no room for it, in bytes or in batches: the
    /// caller releases it. Never waits.
    fn offer<G: Gone + 'static>(&self, gone: G, bytes: u64) -> Option<G> {
        let shared = &self.0;
        if shared.stopped.load(Ordering::Acquire) {
            std::mem::forget(gone);
            return None;
        }
        let mut waiting = shared.waiting();
        let large = bytes > shared.most;
        let room = if large {
            waiting.large == 0
        } else {
            waiting.bytes.checked_add(bytes).is_some_and(|sum| sum <= shared.most)
        };
        if !room || waiting.batches.len() >= shared.batches {
            return Some(gone);
        }
        if large {
            waiting.large = bytes;
        } else {
            waiting.bytes += bytes;
        }
        COUNTS.peak.fetch_max(waiting.bytes + waiting.large, Ordering::Relaxed);
        waiting.batches.push_back((Box::new(gone), bytes, large));
        drop(waiting);
        shared.arrived.notify_one();
        None
    }
}

// A sweep runs under the submission lock, and clearing a list can drop RT
// temporaries under its recording lock. If the bounded thread refuses a
// batch, keep it on this thread only until the outermost such lock is gone.
thread_local! {
    static RELEASE_FALLBACK: RefCell<Option<Vec<Box<dyn Gone>>>> = const { RefCell::new(None) };
}

/// Entered before an enclosing submission or list lock is taken, so that it
/// ends after the lock: what the release thread refused meanwhile is let go
/// there, by this thread, with that lock gone.
pub(crate) struct ReleaseScope {
    outer: bool,
    _local: std::marker::PhantomData<*const ()>,
}

impl ReleaseScope {
    pub(crate) fn enter() -> Self {
        let outer = RELEASE_FALLBACK
            .try_with(|slot| {
                let mut slot = slot.borrow_mut();
                if slot.is_some() {
                    return false;
                }
                *slot = Some(Vec::new());
                true
            })
            .unwrap_or(false);
        Self { outer, _local: std::marker::PhantomData }
    }
}

impl Drop for ReleaseScope {
    fn drop(&mut self) {
        if self.outer {
            // Released outside the borrow too: a destructor may come back here.
            let Ok(batches) = RELEASE_FALLBACK.try_with(RefCell::take) else { return };
            if HOST_FAILING.load(Ordering::Acquire) {
                std::mem::forget(batches);
            } else {
                drop(batches);
            }
        }
    }
}

/// Lets `gone` go on the release thread: host objects whose last reference
/// this may be, holding `bytes` of host memory. The caller drops its pool
/// locks first, enters a [`ReleaseScope`] before an enclosing submission or
/// list lock, and has made sure no submission uses them any more
/// (`crate::host::retire_release` waits for that first). It never waits here.
pub(crate) fn release_later<T: Send + 'static>(gone: Vec<T>, bytes: u64) {
    if gone.is_empty() {
        return;
    }
    if on() {
        release_batches(release_queue(), [(gone, bytes)]);
    }
}

/// [`release_later`] of independent allocations one by one, so that one with no
/// room does not send the rest of a sweep back to its caller.
pub(crate) fn release_each<T: Send + 'static>(gone: Vec<T>, size: impl Fn(&T) -> u64) {
    if gone.is_empty() {
        return;
    }
    if on() {
        release_batches(
            release_queue(),
            gone.into_iter().map(|item| {
                let bytes = size(&item);
                (One(Some(item)), bytes)
            }),
        );
    }
}

/// [`release_each`] of one.
pub(crate) fn release_one<T: Send + 'static>(gone: T, bytes: u64) {
    if on() {
        release_batches(release_queue(), [(One(Some(gone)), bytes)]);
    }
}

/// [`release_one`] of an object the log is to call `what` if it takes long.
pub(crate) fn release_named<T: Send + 'static>(gone: T, bytes: u64, what: &'static str) {
    if on() {
        release_batches(release_queue(), [(Named(Some(gone), what), bytes)]);
    }
}

fn release_queue() -> Option<&'static ReleaseQueue> {
    static QUEUE: OnceLock<Option<ReleaseQueue>> = OnceLock::new();
    QUEUE
        .get_or_init(|| {
            let gate = gate_on().then_some(&GATE);
            ReleaseQueue::idle(RELEASE_PENDING_MOST, RELEASE_PENDING_BATCHES, gate, TIMING, &HOST_FAILING).start()
        })
        .as_ref()
}

fn release_batches<G: Gone + 'static>(queue: Option<&ReleaseQueue>, batches: impl IntoIterator<Item = (G, u64)>) {
    for (gone, bytes) in batches {
        let back = match queue {
            Some(queue) => match queue.offer(gone, bytes) {
                None => {
                    COUNTS.later.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                Some(back) => back,
            },
            None => gone,
        };
        if HOST_FAILING.load(Ordering::Acquire) {
            std::mem::forget(back);
            continue;
        }
        COUNTS.inline.fetch_add(1, Ordering::Relaxed);
        let mut back = Some(back);
        let _ = RELEASE_FALLBACK.try_with(|slot| {
            if let Some(batches) = slot.borrow_mut().as_mut()
                && let Some(back) = back.take()
            {
                batches.push(Box::new(back));
            }
        });
        drop(back);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread::ThreadId;

    const WAIT: Duration = Duration::from_secs(5);

    fn leaked<T>(value: T) -> &'static T {
        Box::leak(Box::new(value))
    }

    fn held(queue: &ReleaseQueue) -> u64 {
        let waiting = queue.0.waiting();
        waiting.bytes + waiting.large
    }

    fn idle(most: u64, batches: usize) -> ReleaseQueue {
        ReleaseQueue::idle(most, batches, None, TIMING, leaked(AtomicBool::new(false)))
    }

    struct Quick(mpsc::Sender<ThreadId>);
    impl Drop for Quick {
        fn drop(&mut self) {
            let _ = self.0.send(std::thread::current().id());
        }
    }

    #[test]
    fn a_release_waits_while_a_creation_is_under_way_and_goes_when_it_ends() {
        let gate = leaked(Gate::new());
        let timing = Timing { quiet: Duration::from_micros(200), calm: WAIT, behind: WAIT };
        let queue = ReleaseQueue::idle(100, 4, Some(gate), timing, leaked(AtomicBool::new(false))).start().unwrap();
        let (tx, released) = mpsc::channel();
        let making = gate.making();
        let second = gate.making();
        assert!(queue.offer(vec![Quick(tx)], 10).is_none());
        assert!(released.recv_timeout(Duration::from_millis(50)).is_err(), "released beside a creation");
        drop(making);
        assert!(released.recv_timeout(Duration::from_millis(50)).is_err(), "one creation is still under way");
        assert_eq!(held(&queue), 10);
        drop(second);
        assert_ne!(released.recv_timeout(WAIT).unwrap(), std::thread::current().id());
    }

    #[test]
    fn creations_without_end_hold_a_batch_back_for_a_set_time_only() {
        let gate = leaked(Gate::new());
        let calm = Duration::from_millis(30);
        let timing = Timing { quiet: Duration::from_micros(200), calm, behind: Duration::from_millis(1) };
        let queue = ReleaseQueue::idle(100, 4, Some(gate), timing, leaked(AtomicBool::new(false))).start().unwrap();
        let _making = gate.making();
        let (tx, released) = mpsc::channel();
        let from = Instant::now();
        // The whole batch shares one wait: ten objects do not wait ten times.
        assert!(queue.offer((0..10).map(|_| Quick(tx.clone())).collect::<Vec<_>>(), 10).is_none());
        released.recv_timeout(WAIT).unwrap();
        assert!(from.elapsed() >= calm, "went before its wait was over: {:?}", from.elapsed());
        let first = Instant::now();
        for _ in 1..10 {
            released.recv_timeout(WAIT).unwrap();
        }
        assert!(first.elapsed() < calm * 5, "each object waited anew: {:?}", first.elapsed());
    }

    #[test]
    fn the_wait_for_creations_is_off_unless_asked_for() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("2"), Some("yes"), Some("true")] {
            assert!(!gate_asked(off), "{off:?}");
        }
        for on in ["1", " 1 ", "on", "ON"] {
            assert!(gate_asked(Some(on)), "{on:?}");
        }
    }

    /// Without the wait a release goes at once on the release thread, a creation under
    /// way or not.
    #[test]
    fn without_the_gate_a_release_does_not_wait_for_a_creation() {
        let gate = leaked(Gate::new());
        let timing = Timing { quiet: WAIT, calm: WAIT, behind: WAIT };
        let queue = ReleaseQueue::idle(100, 4, None, timing, leaked(AtomicBool::new(false))).start().unwrap();
        let _making = gate.making();
        let (tx, released) = mpsc::channel();
        let from = Instant::now();
        assert!(queue.offer(vec![Quick(tx.clone()), Quick(tx)], 10).is_none());
        for _ in 0..2 {
            assert_ne!(released.recv_timeout(WAIT).unwrap(), std::thread::current().id());
        }
        assert!(from.elapsed() < WAIT, "waited for a creation: {:?}", from.elapsed());
    }

    #[test]
    fn a_creation_that_just_ended_keeps_the_gate_shut_for_the_quiet_time() {
        let gate = Gate::new();
        assert!(gate.clear(Duration::from_millis(100)), "no creation yet");
        drop(gate.making());
        assert!(!gate.clear(WAIT));
        assert!(gate.clear(Duration::ZERO));
        assert!(!gate.wait(WAIT, Instant::now() + Duration::from_millis(2)));
    }

    /// What is held back is bounded: with the release thread stuck behind a
    /// creation, batches offered without end never hold more than the bound and
    /// one larger heap, and the rest goes to its caller at once.
    #[test]
    fn what_is_held_back_never_passes_the_bound_and_one_larger_heap() {
        let gate = leaked(Gate::new());
        let timing = Timing { quiet: Duration::ZERO, calm: WAIT, behind: WAIT };
        let queue = ReleaseQueue::idle(RELEASE_PENDING_MOST, RELEASE_PENDING_BATCHES, Some(gate), timing, leaked(AtomicBool::new(false)))
            .start()
            .unwrap();
        let making = gate.making();
        let alive = Arc::new(());
        let (mut back, mut most) = (0, 0);
        for i in 0..2000u64 {
            let bytes = if i % 50 == 0 { 128 << 20 } else { (i % 7 + 1) << 20 };
            back += usize::from(queue.offer(vec![alive.clone()], bytes).is_some());
            most = most.max(held(&queue));
        }
        assert!(most <= RELEASE_PENDING_MOST + (128 << 20), "{} MiB held", most >> 20);
        assert!(most > RELEASE_PENDING_MOST, "the larger heap waits beside the others");
        assert!(back > 1900, "only {back} went back");
        // Nothing is lost: the creation ends, and all that waited is gone.
        drop(making);
        let until = Instant::now() + WAIT;
        while Arc::strong_count(&alive) != 1 || held(&queue) != 0 {
            assert!(Instant::now() < until, "{} left", Arc::strong_count(&alive) - 1);
            std::thread::yield_now();
        }
    }

    // The rest are another port's (`host.rs` of v0.9.0), for this queue.

    #[test]
    fn release_later_lets_go_on_the_release_thread() {
        struct Probe(mpsc::Sender<(ThreadId, Option<String>)>);
        impl Drop for Probe {
            fn drop(&mut self) {
                let thread = std::thread::current();
                let _ = self.0.send((thread.id(), thread.name().map(str::to_owned)));
            }
        }
        let (tx, rx) = mpsc::channel();
        release_later(vec![Probe(tx.clone()), Probe(tx.clone())], 2);
        release_each(vec![Probe(tx.clone())], |_| 1);
        release_one(Probe(tx), 1);
        for _ in 0..4 {
            let (id, name) = rx.recv_timeout(WAIT).unwrap();
            assert_ne!(id, std::thread::current().id());
            assert_eq!(name.as_deref(), Some("cmac-release"));
        }
        // Nothing to release starts nothing and blocks nothing.
        release_later(Vec::<Probe>::new(), 0);
    }

    #[test]
    fn the_release_backlog_is_bounded_in_bytes_and_batches_and_never_blocks_its_caller() {
        /// Says when its release starts, then holds the release thread until
        /// the test lets it go.
        struct Slow(mpsc::Sender<()>, mpsc::Receiver<()>, mpsc::Sender<ThreadId>);
        impl Drop for Slow {
            fn drop(&mut self) {
                let _ = self.0.send(());
                let _ = self.1.recv();
                let _ = self.2.send(std::thread::current().id());
            }
        }
        let here = std::thread::current().id();
        let queue = idle(100, 1).start().unwrap();
        let (started, starts) = mpsc::channel();
        let (go, wait) = mpsc::channel();
        let (tx, released) = mpsc::channel();
        assert!(queue.offer(vec![Slow(started, wait, tx.clone())], 60).is_none());
        starts.recv_timeout(WAIT).unwrap();
        // Charged until its release is over.
        assert_eq!(held(&queue), 60);
        // No room in bytes: handed back at once, for the caller to release.
        let back = queue.offer(vec![Quick(tx.clone())], 60).expect("past the byte bound");
        assert_eq!(held(&queue), 60);
        drop(back);
        assert_eq!(released.recv_timeout(WAIT).unwrap(), here);
        // Room in bytes, and the one place in the line.
        assert!(queue.offer(vec![Quick(tx.clone())], 40).is_none());
        assert_eq!(held(&queue), 100);
        // No place in the line, whatever its bytes: handed back, not counted.
        let back = queue.offer(vec![Quick(tx.clone())], 0).expect("past the batch bound");
        assert_eq!((back.len(), held(&queue)), (1, 100));
        drop(back);
        assert_eq!(released.recv_timeout(WAIT).unwrap(), here);
        // The thread catches up: both batches go there, and the room is back.
        go.send(()).unwrap();
        assert_ne!(released.recv_timeout(WAIT).unwrap(), here);
        assert_ne!(released.recv_timeout(WAIT).unwrap(), here);
        let until = Instant::now() + WAIT;
        while held(&queue) != 0 {
            assert!(Instant::now() < until, "the backlog's count never came back");
            std::thread::yield_now();
        }
        assert!(queue.offer(vec![Quick(tx)], 100).is_none());
        assert_ne!(released.recv_timeout(WAIT).unwrap(), here);
    }

    #[test]
    fn one_oversized_heap_waits_at_a_time_and_leaves_the_room_of_the_others() {
        let queue = idle(RELEASE_PENDING_MOST, 4);
        let large = 128 << 20;
        assert!(queue.offer(vec![1], large).is_none());
        assert_eq!(queue.offer(vec![2], large), Some(vec![2]));
        assert!(queue.offer(vec![3], 1).is_none());
        assert_eq!(held(&queue), large + 1);
        // Done, the next may wait.
        let (_, bytes, is_large, behind) = queue.0.next();
        assert_eq!((bytes, is_large, behind), (large, true, 1));
        queue.0.done(bytes, is_large);
        assert!(queue.offer(vec![2], large).is_none());
    }

    #[test]
    fn a_large_trim_queues_individual_items_that_fit_even_after_a_refusal() {
        let queue = idle(RELEASE_PENDING_MOST, 4);
        release_batches(Some(&queue), [(vec![1], 48 << 20), (vec![2], 32 << 20), (vec![3], 16 << 20)]);
        assert_eq!(held(&queue), RELEASE_PENDING_MOST);
        let queued: Vec<_> = queue.0.waiting().batches.iter().map(|b| b.1).collect();
        assert_eq!(queued, [48 << 20, 16 << 20]);
    }

    #[test]
    fn release_later_overflow_waits_for_the_outer_lock_and_allows_reentry() {
        struct Probe(Arc<Mutex<()>>, Arc<AtomicBool>);
        impl Drop for Probe {
            fn drop(&mut self) {
                assert!(self.0.try_lock().is_ok());
                let _nested = ReleaseScope::enter();
                self.1.store(true, Ordering::Release);
            }
        }
        let lock = Arc::new(Mutex::new(()));
        let done = Arc::new(AtomicBool::new(false));
        {
            let _outer = ReleaseScope::enter();
            let _held = lock.lock().unwrap();
            {
                let _inner = ReleaseScope::enter();
                // No room for a batch at all.
                let queue = idle(1, 0);
                release_batches(Some(&queue), [(vec![Probe(lock.clone(), done.clone())], 1)]);
            }
            assert!(!done.load(Ordering::Acquire));
        }
        assert!(done.load(Ordering::Acquire));
    }

    #[test]
    fn a_failing_host_releases_nothing_and_holds_nobody_up() {
        let stopped = leaked(AtomicBool::new(false));
        let queue = ReleaseQueue::idle(100, 4, None, TIMING, stopped).start().unwrap();
        stopped.store(true, Ordering::Release);
        let object = Arc::new(());
        // Neither handed back for the caller to release nor queued.
        assert!(queue.offer(vec![object.clone()], 10).is_none());
        assert_eq!(Arc::strong_count(&object), 2);
        assert_eq!(held(&queue), 0);
    }
}
