//! A limit on translating ahead: how many translators may work on lists that no
//! submission has asked for yet. The fixed limit is off unless asked for, the one
//! that follows the streaming's backlog is on unless `0`; both only with
//! `CMAC_REV9`'s `demand` (which marks a submission's lists as asked for).
//!
//! Ported 2026-12-22 from vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later,
//! efb4938), crates/larp-gpu/src/list/thin.rs: `Reserve`, `Room`, `Look`,
//! `look`, `Phase` and `AdaptiveShed` (3dc4401, 5f33dae, 3db3959, 4cfa97b).
//! SPDX-License-Identifier: GPL-3.0-or-later.
//!
//! A translator kept from the queue by the limit sleeps with no time limit, so
//! each change that lets a sleeping one take an entry tells one, under the
//! queue's lock:
//! - an entry is queued that is asked for, or any while there is room
//!   ([`give`]);
//! - queued recordings become asked for: a submission marks its own and puts
//!   them first ([`wake_takers`], [`takers`]);
//! - the title's last recording task ends, or a submission begins ([`Phase`]);
//! - a translator lets go of its place: it looks at the queue itself right
//!   after, and wakes one more if more can be taken ([`Look::more`]).
//!
//! A backlog of the streaming can end with no new work: the next frame wakes
//! the takers ([`frame`]), and a sleeper kept away by it looks again before long
//! ([`Look::timed`]).

use super::stream::Backlog;
use super::{IDLE, Mutex, READY, Recording, WORK, demand, early, held, send, spin};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Arc, OnceLock};

/// `CMAC_THIN_BACKGROUND_MAX` (unset or 0: off; vodka's
/// `LARP_THIN_BACKGROUND_MAX`): the most translators at work while one of them
/// begins, or goes on with, a recording nothing asks for yet: the title still
/// records it, or has closed it and not submitted it. Each of those takes a
/// processor from the title's own threads. Every translator is still there for
/// what is asked for, whatever the limit.
pub(super) fn background_max() -> usize {
    static MAX: OnceLock<usize> = OnceLock::new();
    *MAX.get_or_init(|| background_max_from(std::env::var("CMAC_THIN_BACKGROUND_MAX").ok().as_deref(), crate::rev9::demand()))
}

fn background_max_from(asked: Option<&str>, marked: bool) -> usize {
    let max = asked.and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
    if marked { max } else { 0 }
}

/// `CMAC_THIN_BACKGROUND_PHASE=1` (off unless set; vodka's
/// `LARP_THIN_BACKGROUND_PHASE`): the limit holds only while the title's
/// threads record and no submission waits. Until the hook that tells is placed,
/// it always holds.
pub(super) struct Phase {
    recording: AtomicUsize,
    submitting: &'static AtomicUsize,
}

impl Phase {
    fn active(&self) -> bool {
        self.recording.load(Acquire) != 0 && self.submitting.load(Acquire) == 0
    }

    fn enter<F: Fn()>(&self, wake: F) -> RecordingTask<'_, F> {
        self.recording.fetch_add(1, AcqRel);
        RecordingTask { phase: self, wake }
    }
}

struct RecordingTask<'a, F: Fn()> {
    phase: &'a Phase,
    wake: F,
}

impl<F: Fn()> Drop for RecordingTask<'_, F> {
    fn drop(&mut self) {
        // Said first. Whoever went to sleep under the limit held the queue
        // until it slept, so this count cannot miss it.
        if self.phase.recording.fetch_sub(1, AcqRel) == 1 {
            (self.wake)();
        }
    }
}

static PHASE: OnceLock<Phase> = OnceLock::new();

/// Whether the limit needs the hook on the title's recording tasks.
pub fn background_phase_requested() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    background_max() != 0 && *ASKED.get_or_init(|| super::rev3::enabled("CMAC_THIN_BACKGROUND_PHASE"))
}

/// Called once that hook is placed, before the title or a translator runs.
pub fn enable_background_phase() {
    PHASE.get_or_init(|| Phase { recording: AtomicUsize::new(0), submitting: &early::SUBMITTING });
}

/// Held for as long as a recording task of the title's runs. Without
/// `CMAC_THIN_BACKGROUND_PHASE` nothing is counted or looked at.
#[must_use]
pub fn enter_recording_task() -> Option<impl Drop> {
    PHASE.get().map(|phase| phase.enter(wake_takers))
}

/// `CMAC_THIN_ADAPTIVE_SHED` (on unless `0`, and not with
/// `CMAC_THIN_SCHEDULER=cmac`; off in vodka, its `LARP_THIN_ADAPTIVE_SHED`): while the streaming has a backlog, one and then
/// two translators fewer translate ahead. On a processor of any size.
pub(super) fn adaptive_shed() -> Option<&'static AdaptiveShed> {
    static SHED: OnceLock<Option<AdaptiveShed>> = OnceLock::new();
    SHED.get_or_init(|| {
        (crate::rev9::demand() && send::vodka() && cmac_core::switch::on_unless_off("CMAC_THIN_ADAPTIVE_SHED"))
            .then(AdaptiveShed::default)
    })
    .as_ref()
}

#[derive(Default)]
pub(super) struct AdaptiveShed {
    /// The low two bits: places withheld. Bit 2: rising. Above: the next step,
    /// in ms.
    state: AtomicU64,
    recovered: AtomicBool,
    /// How often a first and a second place were withheld.
    steps: [AtomicU64; 2],
}

impl AdaptiveShed {
    const FIRST_MS: u64 = 8;
    const SECOND_MS: u64 = 24;
    const RECOVER_MS: u64 = 50;
    const RISING: u64 = 4;

    fn slots(&self) -> usize {
        (self.state.load(Acquire) & 3) as usize
    }

    pub(super) fn steps(&self) -> [u64; 2] {
        self.steps.each_ref().map(|n| n.load(Relaxed))
    }

    pub(super) fn observe(&self, bus: &Backlog, clock: impl FnMut() -> u64) {
        if self.state.load(Acquire) == 0 && bus.nothing_waits() {
            return;
        }
        self.sample_with(bus, clock);
    }

    #[cfg(test)]
    fn sample(&self, bus: &Backlog, now: u64) {
        self.sample_with(bus, || now);
    }

    /// A change of direction always starts a new wait, and one look takes one
    /// step at most, also after the looking thread was off its processor.
    fn sample_with(&self, bus: &Backlog, mut clock: impl FnMut() -> u64) {
        let mut old = self.state.load(Acquire);
        loop {
            // Read again each time: another's step can end while this thread
            // is off its processor, and its wait must not begin in the past.
            let now = clock();
            let (waiting, age, detiles) = bus.backlog(now);
            let busy = waiting >= 4 || age >= 12 || detiles >= 8;
            let slots = old & 3;
            let deadline = old >> 3;
            let next = if busy != (old & Self::RISING != 0) {
                slots
            } else if deadline == 0 || now < deadline {
                return;
            } else if busy {
                slots + 1
            } else {
                slots - 1
            };
            let new = match (busy, next) {
                (false, 0) => 0,
                (false, _) => ((now + Self::RECOVER_MS) << 3) | next,
                (true, 0) => ((now + Self::FIRST_MS) << 3) | Self::RISING,
                (true, 1) => ((now + Self::SECOND_MS) << 3) | Self::RISING | 1,
                (true, _) => Self::RISING | 2,
            };
            match self.state.compare_exchange_weak(old, new, AcqRel, Acquire) {
                Ok(_) => {
                    if next < slots {
                        self.recovered.store(true, Release);
                    } else if next > slots {
                        self.steps[slots as usize].fetch_add(1, Relaxed);
                    }
                    return;
                }
                Err(actual) => old = actual,
            }
        }
    }

    fn wake_recovered(&self, wake: impl FnOnce()) {
        if self.recovered.load(Acquire) && self.recovered.swap(false, AcqRel) {
            wake();
        }
    }
}

/// At each presented frame: those that publish the streaming's backlog hold
/// locks of its own. Sleepers are counted anew here, outside those, also with
/// no new list.
pub(super) fn frame() {
    if let Some(shed) = adaptive_shed() {
        super::stream::observe(shed);
        shed.wake_recovered(wake_takers);
    }
}

/// The limit and the counts it is held against. Off, nothing here is asked and
/// every path is as without it.
#[derive(Clone, Copy)]
pub(super) struct Reserve {
    /// [`background_max`] (0: no limit).
    max: usize,
    phase: Option<&'static Phase>,
    adaptive: Option<&'static AdaptiveShed>,
    /// Translators at work, and those there are (a test's own in a test).
    active: &'static AtomicUsize,
    live: &'static AtomicUsize,
}

/// What translating ahead may have now ([`Reserve::room`]).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Room {
    /// How many more translators may begin it.
    now: usize,
    /// A backlog of the streaming lowers the limit, and its end raises it again
    /// with nothing told.
    burst: bool,
}

impl Room {
    /// Whether a sleeping translator is told of a recording nothing asks for:
    /// it may take it, or it is to look again when the backlog may have ended.
    fn takes(self) -> bool {
        self.now != 0 || self.burst
    }
}

/// How many translators were asked for.
fn asked_for() -> usize {
    super::lanes() - 1
}

impl Reserve {
    pub(super) fn ours() -> Self {
        let marked = demand::enabled();
        Reserve {
            max: if marked { background_max() } else { 0 },
            phase: PHASE.get(),
            adaptive: if marked { adaptive_shed() } else { None },
            active: &send::ACTIVE_WORKERS,
            live: &send::LIVE_WORKERS,
        }
    }

    pub(super) fn on(&self) -> bool {
        self.max != 0 || self.adaptive.is_some()
    }

    /// With no fixed limit and no place withheld nobody sleeps because of it.
    pub(super) fn constrained(&self) -> bool {
        self.max != 0 || self.adaptive.is_some_and(|shed| shed.slots() != 0)
    }

    fn withheld(&self) -> usize {
        self.adaptive.map_or(0, AdaptiveShed::slots)
    }

    /// The translators at work above which translating ahead neither begins nor
    /// goes on, of `n` asked for.
    fn limit(&self, n: usize, withheld: usize) -> usize {
        if !self.on() {
            return n;
        }
        let live = self.live.load(Acquire);
        // Taken from those there are, never from a tighter limit asked for, and
        // one is always left.
        let available = n.min(live).min(live.saturating_sub(withheld).max(1));
        if self.max == 0 || self.phase.is_some_and(|phase| !phase.active()) {
            available
        } else {
            available.min(self.max)
        }
    }

    fn room(&self, n: usize) -> Room {
        let withheld = self.withheld();
        Room { now: self.limit(n, withheld).saturating_sub(self.active.load(Acquire)), burst: withheld != 0 }
    }
}

/// What a translator with nothing in hand finds in the queue.
pub(super) struct Look {
    pub(super) taken: Option<Arc<Recording>>,
    /// Entries wait that it may not take now.
    pub(super) capped: bool,
    /// What keeps it from them can end with nothing told: it looks again before
    /// long.
    pub(super) timed: bool,
    /// Another sleeping translator is to look at the queue too.
    pub(super) more: bool,
}

/// A translator's look at the queue, with the queue's lock held; `idle`:
/// translators asleep.
pub(super) fn look(ready: &mut early::Ready, idle: usize, reserve: Reserve, submitting: bool, by_size: bool) -> Look {
    look_of(ready, idle, reserve, asked_for(), submitting, by_size)
}

fn look_of(
    ready: &mut early::Ready,
    idle: usize,
    reserve: Reserve,
    n: usize,
    submitting: bool,
    by_size: bool,
) -> Look {
    if ready.queue.is_empty() {
        return Look { taken: None, capped: false, timed: false, more: false };
    }
    if !reserve.constrained() {
        let taken = demand::pick(ready, submitting, by_size);
        // A sleeper with a time limit can see the recovery before the frame
        // does; once that has counted, all takers are awake.
        let more = idle != 0
            && !ready.queue.is_empty()
            && reserve.adaptive.is_some_and(|shed| shed.recovered.load(Acquire))
            && reserve.room(n).now > 1;
        return Look { taken, capped: false, timed: false, more };
    }
    let room = reserve.room(n);
    // What is asked for goes first, whatever the limit: a waiting submission's
    // in the order it has without one, then the oldest of the others.
    let urgent = if submitting { demand::required(ready, by_size) } else { None };
    let asked = urgent.or_else(|| {
        let oldest = ready.queue.iter().position(|r| r.demanded())?;
        ready.queue.remove(oldest)
    });
    // (This one is counted once it has taken an entry: one place less.)
    let left = Room { now: room.now.saturating_sub(1), ..room };
    let (taken, more) = match asked {
        Some(r) => (Some(r), takers(ready, idle, || left) != 0),
        None if room.now != 0 => {
            let next = if submitting { ready.queue.pop_front() } else { demand::pick(ready, false, by_size) };
            (next, idle != 0 && !ready.queue.is_empty() && left.takes())
        }
        None => (None, false),
    };
    let capped = taken.is_none();
    Look { taken, capped, timed: capped && room.burst, more }
}

/// The sleeping translators to wake for what is queued now, one for each entry
/// one may take: all that are asked for, and of the others as many as there is
/// room for. Counted anew from the queue each time, so a wake left out before is
/// made up for here. In a backlog of the streaming one more, for what is left.
fn takers(ready: &early::Ready, idle: usize, room: impl FnOnce() -> Room) -> usize {
    if idle == 0 || ready.queue.is_empty() {
        return 0;
    }
    let demanded = ready.queue.iter().filter(|r| r.demanded()).count();
    let ahead = ready.queue.len() - demanded;
    if ahead == 0 {
        return demanded.min(idle);
    }
    let room = room();
    let left = ahead.saturating_sub(room.now);
    (demanded + ahead.min(room.now) + usize::from(room.burst && left != 0)).min(idle)
}

/// [`takers`] of ours, with the queue's lock held.
pub(super) fn takers_now(ready: &early::Ready, reserve: Reserve) -> usize {
    takers(ready, IDLE.load(Relaxed) as usize, || reserve.room(asked_for()))
}

/// Wakes the sleeping translators that may take an entry now: for whoever made
/// queued recordings asked for without queueing them.
pub(super) fn wake_takers() {
    let reserve = Reserve::ours();
    let wake = takers_now(&held(&READY), reserve);
    for _ in 0..wake {
        WORK.notify_one();
    }
}

/// Whether what is queued wakes one translator, whatever it is: no limit and no
/// spin.
pub(super) fn plain() -> bool {
    spin::spin_us() == 0 && !Reserve::ours().on()
}

/// Queues `recording`, which no thread has: whether a sleeping translator is to
/// be woken for it.
pub(super) fn give(recording: &Arc<Recording>) -> bool {
    let reserve = Reserve::ours();
    give_to(recording, &READY, || IDLE.load(Relaxed) as usize, reserve, || reserve.room(asked_for()))
}

fn give_to(
    recording: &Arc<Recording>,
    queue: &Mutex<early::Ready>,
    idle: impl FnOnce() -> usize,
    reserve: Reserve,
    room: impl FnOnce() -> Room,
) -> bool {
    let mut ready = held(queue);
    ready.queue.push_back(recording.clone());
    spin::given(&ready, idle()) && (!reserve.constrained() || recording.demanded() || room().takes())
}

impl Recording {
    /// Whether anything asks for it: a submission, or a thread that waits.
    fn demanded(&self) -> bool {
        self.required.load(Acquire) || self.waiters.load(Acquire) != 0
    }

    /// A translator at a chunk boundary of this recording, which has more to
    /// translate and nobody to tell: whether it gave the recording back to the
    /// queue, for more are at work than may translate ahead. It stays scheduled,
    /// and whoever takes it goes on where this one stopped. Never one that is
    /// asked for.
    ///
    /// Called with the recording's own lock held, so the queue is only tried.
    /// Nobody is told: after this as many are at work as may be, and each of
    /// them looks at the queue when it ends.
    pub(super) fn yields_excess(self: &Arc<Self>, active: &mut send::Counted, reserve: Reserve) -> bool {
        self.yields_to(active, &READY, reserve, || reserve.limit(asked_for(), reserve.withheld()))
    }

    fn yields_to(
        self: &Arc<Self>,
        active: &mut send::Counted,
        queue: &Mutex<early::Ready>,
        reserve: Reserve,
        limit: impl Fn() -> usize,
    ) -> bool {
        if !reserve.constrained() || self.demanded() || reserve.active.load(Acquire) <= limit() {
            return false;
        }
        let Ok(mut ready) = queue.try_lock() else { return false };
        // Looked at again with the queue held: whoever comes to ask for it says
        // so first and looks at the queue after, so either it is seen here or
        // the recording is found there. The limit too: the takers may have been
        // woken against a new one already.
        if self.demanded() || !active.yield_excess(limit()) {
            return false;
        }
        ready.queue.push_back(self.clone());
        true
    }
}

#[cfg(test)]
mod tests;
