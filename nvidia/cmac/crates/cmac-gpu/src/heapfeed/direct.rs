//! `CMAC_HEAP_DIRECT` (off unless `1`, `on`, `true` or `auto`): the fed heap's
//! card buffer in card memory the CPU maps (GPU_UPLOAD,
//! `Host::uav_buffer_in_heap`), and an announcement written into it in place
//! where that is as safe as the queued copy it replaces.
//!
//! With that switch at `0` this is another port's, and off unless asked for.
//!
//! Ours: only the shards' way is taken in, so it does nothing with
//! `CMAC_OPT_FEED_UNLOCKED=0` or under the check of diagnostics builds. The heap's first
//! fill goes up as a queued copy, as it always has. And the layer's own submissions,
//! which are numbered with the title's (`Host::execute_own`), are cut too: else a write
//! between two of the title's would be marked as first seen by one of ours, and its
//! stripe be free again while the title's still reads it.
//!
//! The queued copy (`Feed::queue`) puts the bytes up on the copy queue just
//! ahead of the next submission, and every submission waits for the copy
//! queue (`Host::behind_copies`): much of the graphics queue's idle a frame
//! is that wait. Written in place, the bytes need no copy and no wait.
//!
//! The cut. A queued copy goes with the first host submission that takes the feed's
//! copies after it was queued (`heapfeed::send`, inside `Host::submit`, under the
//! submission lock). Since submit-ahead the title's `ExecuteCommandLists` usually returns
//! before that: its calls wait in submit-ahead's line or on a queue held at a wait for a
//! memory value, and `Host::submit` runs later on the submit thread. So the moment that
//! decides which submission sees a queued copy is the host submission's cut, not the
//! title's call. Writes in place are numbered by the same moment: [`cut`] is called in
//! every `Host::submit` just ahead of its last take of the feed's copies, under the
//! submission lock, and it waits for the bytes of every write in place decided before it.
//! A write in place decided before submission `n`'s cut is seen by `n` whole, exactly as
//! a copy queued then would be.
//!
//! Per [`SPAN`]-byte stripe of the heap, or per smaller piece of one
//! (`CMAC_HEAP_MARK_KIB`, ours, 2026-12-26: with whole stripes the title's many
//! small announcements keep each other's stripe waiting for a copy, and next to
//! nothing went in place), two marks, each a host submission number:
//! - `COPY`: the submission whose cut took the newest queued copy into the
//!   stripe, or [`PENDING`] while that copy waits for a cut. Its copy has run
//!   once that submission has finished (`crate::host::finished`). Until then
//!   a write in place could be overwritten by that older copy, so the stripe
//!   is queued.
//! - `DIRECT`: the first submission that can see the stripe's newest write
//!   in place: the one after the newest cut when the write was decided. While
//!   that submission is cut and not finished, a write in place could change
//!   bytes it reads, so the stripe is queued instead, as today: its copy goes
//!   with the next cut.
//!
//! Title submissions waiting in submit-ahead's line (or held at a memory
//! wait) are not counted as in flight, on purpose: none of them is cut yet,
//! so a write in place before their cut reaches each of them whole, and the
//! queued copy that would replace it would be taken by the very same cut and
//! reach the same submission.
//!
//! Needs GPU upload heaps: Windows 11 24H2 or later with a large BAR (on
//! older releases the runtime has none, and the heap is fed through the copy
//! queue whatever the switch says).
//!
//! Announcements go through the shards ([`Marks::place`]). No lock is shared
//! by announcements of different stripes but their shard's, and that only
//! where one is queued:
//! - A range is decided once, whole: in place only where every stripe of it
//!   may be written, else as one copy. Decided stripe by stripe, a record over
//!   a stripe's bound could reach submission `n` in one half and `n + 1` in
//!   the other.
//! - The `order` locks of the range's stripes, taken from the lowest up, are
//!   held from the decision until the bytes are in the card buffer and
//!   drained, or until the queued copy is marked and numbered. So of two
//!   announcements of the same bytes the second one reads title memory after
//!   the first has landed or been queued, and the card ends with the newer
//!   bytes whichever way each one went.
//! - A writer enters the epoch on its shard's own counter ([`Lane`]), checks
//!   that the epoch did not move meanwhile, and only then reads the cut. A cut
//!   moves the number first and the epoch next, and waits for the counters of
//!   the epoch it ended. So each writer is either waited for, or it sees the
//!   cut and queues its bytes.
//! - A pending mark names the take that will carry its copy
//!   (`heapfeed::GENERATION`, which moves with every shard held). A take marks
//!   its stripes with the shards let go again, and leaves alone a mark that
//!   names a later take.
//!
//! The lock order is the stripes from the lowest up, then a shard. A take
//! holds the shards and never asks for a stripe. A cut asks for one stripe at a
//! time, for its small writes, with no shard held.
//!
//! The write-combining drain after bytes land uses an `SFENCE` on x86-64
//! (cheaper than a full `SeqCst` fence); other architectures keep the
//! `SeqCst` fence.

use std::sync::atomic::{
    AtomicU64, AtomicUsize, Ordering::AcqRel, Ordering::Acquire, Ordering::Relaxed, Ordering::Release,
    Ordering::SeqCst,
};
use std::sync::{Mutex, MutexGuard, OnceLock};

mod names;
mod rebar;

pub(crate) use names::ListNames;
use rebar::Small;

pub(super) use crate::same::{Looked, Runs, Same};

/// Bytes of a stripe: the heap's title range is cut into stripes of this
/// size from address 0.
const SPAN: usize = 64 << 10;

/// `CMAC_HEAP_MARK_KIB`: KiBs of the heap that share one pair of marks
/// ([`Mark`]): 4, 8, 16, 32 or 64 (a whole stripe). The stripes' locks stay as
/// they are. Not under 4: a copy may bridge a gap of 2 KiB ([`bridge`]).
fn mark_bytes() -> usize {
    static BYTES: OnceLock<usize> = OnceLock::new();
    *BYTES.get_or_init(|| {
        let bytes = mark_asked(std::env::var("CMAC_HEAP_MARK_KIB").ok().as_deref());
        tracing::info!(kib = bytes >> 10, "the graphics heap's marks for writes in place (CMAC_HEAP_MARK_KIB)");
        bytes
    })
}

fn mark_asked(value: Option<&str>) -> usize {
    let kib = value.and_then(|v| v.trim().parse::<usize>().ok()).filter(|kib| [4, 8, 16, 32, 64].contains(kib));
    kib.map_or(SPAN, |kib| kib << 10)
}

/// `CMAC_REBAR_FED_HEAP` ([`rebar`]) or else `CMAC_HEAP_DIRECT`, where
/// announcements go through the shards. Read once.
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if rebar::on() {
            let on = super::sharded();
            tracing::info!(on, "the title's graphics heap written straight into the card's memory (CMAC_REBAR_FED_HEAP): {}", rebar::words());
            return on;
        }
        let asked = requested(std::env::var("CMAC_HEAP_DIRECT").ok().as_deref());
        let on = asked && super::sharded();
        if asked {
            tracing::info!(on, "the fed graphics heap written in place in card memory the CPU maps (CMAC_HEAP_DIRECT)");
        }
        on
    })
}

fn requested(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        let v = v.trim();
        v == "1"
            || v.eq_ignore_ascii_case("auto")
            || v.eq_ignore_ascii_case("on")
            || v.eq_ignore_ascii_case("true")
    })
}

/// Set in a stripe's `COPY` mark while its newest queued copy waits for a
/// cut, above every submission's number. The bits below name the take that
/// will carry the copy ([`pending`]).
const PENDING: u64 = 1 << 63;

/// The mark of a copy queued for take `generation`.
fn pending(generation: usize) -> u64 {
    PENDING | generation as u64
}

/// Whether a write in place is safe for a stripe whose marks are `copy` and
/// `direct`, with submissions up to `cut` cut and up to `finished` done.
pub(crate) fn may_write(copy: u64, direct: u64, finished: u64, cut: u64) -> bool {
    let copy_landed = copy <= finished;
    let seen_in_flight = direct > finished && direct <= cut;
    copy_landed && !seen_in_flight
}

/// Why a range may not be written in place ([`Marks::check`]), in the order
/// of a lane's counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    InPlace,
    /// A queued copy into a stripe has not run (or not been cut).
    CopyPending,
    /// A submission in flight is the first to see a stripe's newest write in place.
    InFlight,
    /// A list of a submission in flight reads bytes of the range ([`names`]).
    Named,
}

/// One stripe: the order of what is decided for it.
#[repr(align(64))]
struct Stripe {
    /// Held by [`Marks::put`] for each range that lies in the stripe, with
    /// the small writes that have yet to go over.
    order: Mutex<Small>,
}

/// The marks of [`Marks::fine`] bytes of a stripe.
pub(super) struct Mark {
    copy: AtomicU64,
    direct: AtomicU64,
}

impl Mark {
    fn check(&self, finished: u64, cut: u64) -> Verdict {
        let (c, d) = (self.copy.load(Acquire), self.direct.load(Acquire));
        if may_write(c, d, finished, cut) {
            Verdict::InPlace
        } else if c > finished {
            Verdict::CopyPending
        } else {
            Verdict::InFlight
        }
    }

    /// A copy into these bytes was queued for take `generation`. Under the
    /// lock that the take holds too (the queue's shard, or the feed).
    pub(super) fn queued(&self, generation: usize) {
        self.copy.store(pending(generation), Release);
    }

    /// Take `taken` carried a copy into these bytes for submission `number`.
    /// A copy queued since then waits for a later take and keeps its mark.
    fn sent(&self, number: u64, taken: usize) {
        let _ = self.copy.fetch_update(AcqRel, Acquire, |mark| {
            (mark & PENDING != 0 && mark <= pending(taken)).then_some(number)
        });
    }

    /// Take `taken` carried a copy into these bytes that had no upload memory:
    /// its mark waits on, for the next take, which carries it again.
    fn lost(&self, taken: usize) {
        let _ = self.copy.fetch_update(AcqRel, Acquire, |mark| {
            (mark & PENDING != 0 && mark <= pending(taken)).then_some(pending(taken + 1))
        });
    }
}

/// One shard's writers in place, by the parity of their epoch, and its part
/// of the counts ([`Verdict`]: ranges, bytes), on cache lines of its own.
#[repr(align(128))]
struct Lane {
    writing: [AtomicUsize; 2],
    counts: [AtomicU64; 8],
}

impl Lane {
    /// Enters the epoch. Until the guard goes, a cut that ends this epoch
    /// waits; one that ended it before has its number in place already.
    fn enter(&self, epoch: &AtomicU64) -> Writing<'_> {
        loop {
            if let Some(entered) = self.enter_as(epoch, epoch.load(SeqCst)) {
                return entered;
            }
        }
    }

    /// `None` if the epoch is no longer `now`, as read before. Counted under
    /// it all the same, a writer could pass that cut's execute and still be
    /// writing at the next cut, which waits for the other parity.
    fn enter_as(&self, epoch: &AtomicU64, now: u64) -> Option<Writing<'_>> {
        let writing = &self.writing[(now & 1) as usize];
        writing.fetch_add(1, SeqCst);
        let entered = Writing(writing);
        (epoch.load(SeqCst) == now).then_some(entered)
    }

    fn count(&self, verdict: Verdict, bytes: usize) {
        let at = 2 * verdict as usize;
        self.counts[at].fetch_add(1, Relaxed);
        self.counts[at + 1].fetch_add(bytes as u64, Relaxed);
    }
}

/// A writer in its epoch. Its bytes are drained to the card before it leaves.
struct Writing<'a>(&'a AtomicUsize);

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        // (`CMAC_HEAPFEED_FAST`: the subtract below drains them itself.)
        if !rebar::fast() {
            drain();
        }
        super::WRITER_WAITERS.finish(self.0, crate::fence::wake_address);
    }
}

/// The numbers a write in place is decided by ([`CUT`], [`EXECUTED`]).
struct Clock<'a> {
    cut: &'a AtomicU64,
    executed: &'a AtomicU64,
}

static CLOCK: Clock<'static> = Clock { cut: &CUT, executed: &EXECUTED };

/// The marks of every stripe of the heap, and the writers in place.
struct Marks {
    stripes: Box<[Stripe]>,
    /// One for each `fine` bytes of the heap, a stripe or an even part of one.
    marks: Box<[Mark]>,
    fine: usize,
    /// Where the CPU maps the heap's first byte.
    map: usize,
    /// Moved on by each cut ([`Marks::cut`]).
    epoch: AtomicU64,
    lanes: [Lane; rebar::LANES],
    /// Whether small writes are gathered in their stripe, and a bit for each
    /// stripe that got one since the newest cut.
    gathers: bool,
    gathered: Box<[AtomicU64]>,
    /// What the lists on the card read (`CMAC_REBAR_FED_HEAP`), and the
    /// heap's first title address.
    named: Option<names::Named>,
    title: usize,
    /// What the card holds of the heap (`CMAC_HEAP_SAME`).
    same: Option<Same>,
    /// The CPU maps none of it: every write is queued as a copy, and this is here
    /// for `same` alone ([`start_queued`]).
    queues: bool,
    /// `CMAC_AMD_HEAP_SAME` ([`super::amdsame`]): the AMD way of `queues`, with its check.
    amd: bool,
}

/// The widest gap between two queued writes that a copy may bridge with
/// title memory. Only the bytes of the writes themselves are marked, so
/// with writes in place no bytes of a whole [`Mark`] may lie in a gap.
pub(super) fn bridge(gap: u64) -> u64 {
    if in_use() { gap.min(mark_bytes() as u64 - 1) } else { gap }
}

impl Marks {
    /// For a heap of `heap_len` bytes mapped at `map` whose first fill is
    /// queued: every stripe waits for its cut. `fine`: the bytes of a [`Mark`].
    fn new(heap_len: usize, map: usize, fine: usize) -> Marks {
        assert!(fine > 0 && SPAN.is_multiple_of(fine));
        let stripe = |_| Stripe { order: Mutex::default() };
        let stripes: Box<[Stripe]> = (0..heap_len.div_ceil(SPAN)).map(stripe).collect();
        let mark = |_| Mark { copy: AtomicU64::new(PENDING), direct: AtomicU64::new(0) };
        Marks {
            gathered: (0..stripes.len().div_ceil(64)).map(|_| AtomicU64::new(0)).collect(),
            marks: (0..stripes.len() * (SPAN / fine)).map(mark).collect(),
            fine,
            stripes,
            map,
            epoch: AtomicU64::new(0),
            lanes: std::array::from_fn(|_| Lane {
                writing: [const { AtomicUsize::new(0) }; 2],
                counts: [const { AtomicU64::new(0) }; 8],
            }),
            gathers: false,
            named: None,
            title: 0,
            same: None,
            queues: false,
            amd: false,
        }
    }

    /// For a heap the CPU does not map: its first fill is queued, and so is every
    /// write, but for what the card holds.
    fn queueing(mut self, title: usize, same: Same) -> Marks {
        (self.title, self.same, self.queues) = (title, Some(same), true);
        self
    }

    /// `CMAC_REBAR_FED_HEAP`'s, for a heap from title address `title`, whose
    /// first fill is there already if `filled`.
    fn rebar(mut self, title: usize, filled: bool) -> Marks {
        self.gathers = rebar::coalesce();
        self.named = Some(names::Named::new(self.stripes.len())); // (A block of names is a stripe.)
        self.title = title;
        self.same = rebar::same().then(|| Same::new(self.stripes.len() * SPAN, rebar::same_join(), super::take, &SAME_COUNTS));
        if filled {
            for mark in &mut self.marks {
                *mark.copy.get_mut() = 0;
            }
        }
        self
    }

    /// The stripes `[from, to)` (`from < to`) lies in.
    fn stripes(&self, from: usize, to: usize) -> &[Stripe] {
        let len = self.stripes.len();
        &self.stripes[(from / SPAN).min(len)..((to - 1) / SPAN + 1).min(len)]
    }

    /// The marks of heap offsets `[from, to)` (`from < to`).
    fn marks(&self, from: usize, to: usize) -> &[Mark] {
        let len = self.marks.len();
        &self.marks[(from / self.fine).min(len)..((to - 1) / self.fine + 1).min(len)]
    }

    /// Heap offsets `[from, to)` (`from < to`) against submissions cut up to
    /// `cut` and finished up to `finished`.
    fn check(&self, from: usize, to: usize, finished: u64, cut: u64) -> Verdict {
        if to > self.stripes.len() * SPAN {
            return Verdict::CopyPending;
        }
        let mut verdict = Verdict::InPlace;
        for mark in self.marks(from, to) {
            match mark.check(finished, cut) {
                Verdict::InPlace => {}
                Verdict::CopyPending => return Verdict::CopyPending,
                Verdict::InFlight | Verdict::Named => verdict = Verdict::InFlight,
            }
        }
        verdict
    }

    /// `[from, to)` written in place with submissions up to `cut` cut: the
    /// next one is the first to see it.
    fn wrote(&self, from: usize, to: usize, cut: u64) {
        for mark in self.marks(from, to) {
            mark.direct.fetch_max(cut + 1, AcqRel);
        }
    }

    /// `[from, to)` queued for a copy: pending until take `generation`. (The
    /// feed marks them itself, with their stripes' order held.)
    #[cfg(test)]
    fn queued(&self, from: usize, to: usize, generation: usize) {
        for mark in self.marks(from, to) {
            mark.queued(generation);
        }
    }

    /// Take `taken` took the queued copies into `[at, at + len)` of `ranges`
    /// for submission `number`: every copy queued for it, so bytes whose
    /// mark names no later take have their newest copy among them.
    fn sent(&self, ranges: impl Iterator<Item = (u64, u64)>, number: u64, taken: usize) {
        for (at, len) in ranges.filter(|&(_, len)| len > 0) {
            for mark in self.marks(at as usize, (at + len) as usize) {
                mark.sent(number, taken);
            }
        }
    }

    /// The copies of `[at, at + len)` of `ranges` that take `taken` carried
    /// had no upload memory ([`Mark::lost`]). Ahead of [`Marks::sent`].
    fn lost(&self, ranges: &[(u64, u64)], taken: usize) {
        for &(at, len) in ranges {
            for mark in self.marks(at as usize, (at + len) as usize) {
                mark.lost(taken);
            }
        }
    }

    /// Whether a submission past `finished` reads any of `[from, to)`
    /// (`from < to`), as far as its lists said ([`names`]).
    fn read_now(&self, from: usize, to: usize, finished: u64) -> bool {
        let Some(named) = &self.named else { return false };
        let [first, last] = [0, 1].map(|i: usize| super::TRANSIENT[i].load(Relaxed) as usize);
        let transient = first <= self.title + from && self.title + to <= last;
        named.busy(from, to, finished, transient)
    }

    /// [`Marks::put`] where every write counts.
    #[cfg(test)]
    fn place<R>(
        &self,
        lane: usize,
        clock: &Clock,
        finished: impl FnOnce() -> u64,
        range: (usize, usize),
        write: impl FnOnce(*mut u8) -> R,
        queue: impl FnOnce(&[Mark]) -> R,
    ) -> R {
        self.put(lane, clock, finished, range, write, queue, |_| true)
    }

    /// Puts heap offsets `[from, to)` on the card, all of it one way: `write`
    /// takes title memory into the memory it is given (the mapping, or where
    /// small writes are gathered), and `wrote` tells from its result whether it
    /// did; or, where a write in place is not safe now in every part of the
    /// range, `queue` queues one copy of it all and marks what it is given
    /// ([`Mark::queued`]). Either runs under the locks of the range's stripes
    /// and must not announce anything itself; its result is returned.
    ///
    /// Bytes gathered in those stripes are older: they go over first, and are
    /// drained, before a queued copy, which may run at once, and before a write
    /// of the same bytes. One gathered is never older than the newest cut,
    /// which takes all of them over ([`Marks::land`]), so what let it in place
    /// still stands when it goes over.
    #[allow(clippy::too_many_arguments)]
    fn put<R>(
        &self,
        lane: usize,
        clock: &Clock,
        finished: impl FnOnce() -> u64,
        (from, to): (usize, usize),
        write: impl FnOnce(*mut u8) -> R,
        queue: impl FnOnce(&[Mark]) -> R,
        wrote: impl FnOnce(&R) -> bool,
    ) -> R {
        debug_assert!(from < to && to <= self.stripes.len() * SPAN);
        let stripes = self.stripes(from, to);
        let lane = &self.lanes[lane];
        // From the lowest up, as every other range does: no deadlock.
        let mut order: smallvec::SmallVec<[MutexGuard<'_, Small>; 4]> =
            stripes.iter().map(|stripe| stripe.order.lock().unwrap_or_else(|e| e.into_inner())).collect();
        if let Some(same) = &self.same {
            same.forget(from, to);
        }
        // Entered behind the stripes' locks, so a cut waits for copies under
        // way and not for those that still wait for their turn.
        let writing = lane.enter(&self.epoch);
        let cut = clock.cut.load(Acquire);
        // Between a cut and its execute nothing goes in place ([`EXECUTED`]).
        let verdict = if self.queues || clock.executed.load(Acquire) != cut {
            Verdict::InFlight
        } else {
            let finished = finished();
            match self.check(from, to, finished, cut) {
                Verdict::InPlace if self.read_now(from, to, finished) => Verdict::Named,
                verdict => verdict,
            }
        };
        lane.count(verdict, to - from);
        if verdict == Verdict::InPlace {
            self.wrote(from, to, cut);
            if let [small] = &mut order[..]
                && self.gathers
                && to - from < rebar::SMALL
            {
                let put = small.keep((from, to), self.map, write, wrote);
                // Before the epoch is left: the cut that ends it finds the bit.
                let (word, bit) = (&self.gathered[from / SPAN / 64], 1 << (from / SPAN % 64));
                if word.load(Relaxed) & bit == 0 {
                    word.fetch_or(bit, AcqRel);
                }
                return put;
            }
            for small in order.iter_mut().filter(|small| small.meets(from, to)) {
                small.land(self.map);
                drain();
            }
            return write((self.map + from) as *mut u8);
        }
        drop(writing);
        for small in order.iter_mut().filter(|small| small.any()) {
            small.land(self.map);
            drain();
        }
        queue(self.marks(from, to))
    }

    /// [`Marks::put`] of an announcement that was looked at ([`same`]): only the
    /// runs of `[from, to)` that the card does not hold go over, all of them one
    /// way, decided for them alone. `write` writes them in place, the heap mapped
    /// at the address it is given; `queue` queues them and, before it lets the
    /// shard go, marks them for the take it is given last ([`Mark::queued`]).
    /// `nothing`: there are none.
    #[allow(clippy::too_many_arguments)]
    fn put_changed<R>(
        &self,
        same: &Same,
        lane: usize,
        clock: &Clock,
        finished: impl FnOnce() -> u64,
        (from, to): (usize, usize),
        hashes: &[u64],
        nothing: R,
        write: impl FnOnce(&Same, &[(usize, usize)], usize) -> R,
        queue: impl FnOnce(&Same, &Runs, &dyn Fn(usize)) -> R,
    ) -> R {
        debug_assert!(from < to && to <= self.stripes.len() * SPAN);
        let stripes = self.stripes(from, to);
        let lane = &self.lanes[lane];
        // (As in [`Marks::put`], from here on.)
        let mut order: smallvec::SmallVec<[MutexGuard<'_, Small>; 4]> =
            stripes.iter().map(|stripe| stripe.order.lock().unwrap_or_else(|e| e.into_inner())).collect();
        let runs = if self.amd {
            // (`CMAC_AMD_HEAP_SAME`: its compare timed, and with its check all goes over.)
            let at = std::time::Instant::now();
            let runs = same.changed(from, to, hashes);
            let ns = at.elapsed().as_nanos() as u64 + LOOK_NS.with(|ns| ns.take());
            super::amdsame::decide(same, self.title, (from, to), hashes, runs, ns)
        } else {
            same.changed(from, to, hashes)
        };
        if runs.is_empty() {
            return nothing;
        }
        let writing = lane.enter(&self.epoch);
        let cut = clock.cut.load(Acquire);
        let verdict = if self.queues || clock.executed.load(Acquire) != cut {
            Verdict::InFlight
        } else {
            let finished = finished();
            let of = |&(a, b): &(usize, usize)| match self.check(a, b, finished, cut) {
                Verdict::InPlace if self.read_now(a, b, finished) => Verdict::Named,
                verdict => verdict,
            };
            runs.iter().map(of).find(|&verdict| verdict != Verdict::InPlace).unwrap_or(Verdict::InPlace)
        };
        lane.count(verdict, runs.iter().map(|&(a, b)| b - a).sum());
        if verdict == Verdict::InPlace {
            for &(a, b) in &runs {
                self.wrote(a, b, cut);
            }
        } else {
            drop(writing);
        }
        for small in order.iter_mut().filter(|small| small.any()) {
            small.land(self.map);
            drain();
        }
        if verdict == Verdict::InPlace {
            // (`writing` was not let go: the cut that ends its epoch waits.)
            return write(same, &runs, self.map);
        }
        queue(same, &runs, &|generation| {
            for &(a, b) in &runs {
                for mark in self.marks(a, b) {
                    mark.queued(generation);
                }
            }
        })
    }

    /// Every small write gathered so far goes over. Behind a cut, once its
    /// writers are done: none is gathered again before its window is over
    /// ([`EXECUTED`]).
    fn land(&self) {
        let mut landed = false;
        for (at, word) in self.gathered.iter().enumerate() {
            if word.load(Relaxed) == 0 {
                continue;
            }
            let mut bits = word.swap(0, AcqRel);
            while bits != 0 {
                let stripe = &self.stripes[at * 64 + bits.trailing_zeros() as usize];
                bits &= bits - 1;
                stripe.order.lock().unwrap_or_else(|e| e.into_inner()).land(self.map);
                landed = true;
            }
        }
        if landed {
            drain();
        }
    }

    /// Ends the epoch, behind the new number of [`Clock::cut`]: the parity
    /// of the writers to wait for ([`Marks::writers`]).
    fn cut(&self) -> usize {
        (self.epoch.fetch_add(1, SeqCst) & 1) as usize
    }

    fn writers(&self, parity: usize) -> impl Iterator<Item = &AtomicUsize> + Clone {
        self.lanes.iter().map(move |lane| &lane.writing[parity])
    }
}

static MARKS: OnceLock<Marks> = OnceLock::new();

/// The newest host submission past its cut ([`cut`]).
static CUT: AtomicU64 = AtomicU64::new(0);

/// The newest host submission whose lists were handed to the card ([`executed`]). A write
/// in place decided while `CUT > EXECUTED` would be marked `CUT + 1` ("first seen by the
/// next one") yet land in card memory ahead of this one's reads, and tear across them;
/// while the window is open every write falls back to its queued copy instead. Where the
/// lists say what they read ([`names`]), the window is over once this one's ranges are
/// known: from then on a write that would tear across its reads is queued for that, and
/// any other goes in place.
static EXECUTED: AtomicU64 = AtomicU64::new(0);

/// Whether writes in place are in use (the heap is in card memory the CPU
/// maps and its first fill is there or queued): one load.
pub(super) fn in_use() -> bool {
    MARKS.get().is_some()
}

/// Where the CPU maps `buffer`, the heap's card buffer, for good, if writes in
/// place are wanted; where it cannot, that is said once and the heap is fed
/// through the copy queue.
pub(super) fn map(buffer: &windows::Win32::Graphics::Direct3D12::ID3D12Resource) -> Option<usize> {
    use windows::Win32::Graphics::Direct3D12::{D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_GPU_UPLOAD, D3D12_RANGE};
    if !wanted() {
        return None;
    }
    let switch = if rebar::on() { "CMAC_REBAR_FED_HEAP" } else { "CMAC_HEAP_DIRECT" };
    let mut heap = D3D12_HEAP_PROPERTIES::default();
    // SAFETY: a plain query of a live resource.
    let asked = unsafe { buffer.GetHeapProperties(Some(&mut heap), None) };
    if asked.is_err() || heap.Type != D3D12_HEAP_TYPE_GPU_UPLOAD {
        tracing::info!(
            "{switch}: this card or this Windows gives no card memory the CPU maps for the title's graphics heap; it is fed through \
             the copy queue as before"
        );
        return None;
    }
    let read = D3D12_RANGE::default();
    let mut data: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: a live buffer in a CPU-visible heap, mapped for good; nothing is
    // read back (the range is empty).
    if unsafe { buffer.Map(0, Some(&raw const read), Some(&mut data)) }.is_err() || data.is_null() {
        tracing::warn!("{switch}: the heap could not be mapped; it is fed through the copy queue");
        return None;
    }
    Some(data as usize)
}

/// The heap's first fill, `len` bytes of title memory at `title`, written in place at
/// `map`, under the feed's lock and before any list knows the heap; false where it is to
/// be queued as a copy.
pub(super) fn fill(map: usize, title: usize, len: usize) -> bool {
    if !rebar::on() {
        return false;
    }
    for at in (0..len).step_by(16 * SPAN) {
        super::take(title + at, (map + at) as *mut u8, (len - at).min(16 * SPAN));
    }
    drain();
    true
}

/// The heap's `len` bytes from title address `title`, mapped at `map`, are
/// written in place from here on. Their first fill is there already if
/// `filled`, else it is queued and every stripe waits for its cut. Before the
/// heap's range is published.
pub(super) fn start(map: usize, title: usize, len: usize, filled: bool) {
    let marks = Marks::new(len, map, mark_bytes());
    let _ = MARKS.set(if rebar::on() { marks.rebar(title, filled) } else { marks });
}

/// [`start`] of a heap the CPU does not map, whose first fill is queued: every
/// write stays a queued copy, of what the card does not hold (`CMAC_HEAP_SAME`).
/// Nothing with that off. Ours, 2026-12-25: a card without a large BAR has the
/// slower bus as a rule, and all of these copies go over it.
pub(super) fn start_queued(title: usize, len: usize) {
    if wanted() && rebar::on() && rebar::same() {
        let same = Same::new(len.next_multiple_of(SPAN), rebar::same_join(), super::take, &SAME_COUNTS);
        let _ = MARKS.set(Marks::new(len, 0, mark_bytes()).queueing(title, same));
    } else if !wanted() && super::amdsame::start(len.next_multiple_of(SPAN), super::sharded()) {
        // `CMAC_AMD_HEAP_SAME` (AMD only, 2026-12-29): the same queued way, with the heap
        // where it is (`wanted()` stays false: no memory the CPU maps, no writes in place,
        // no cut). (`MARKS` is set once: `fill` makes one heap for the run.)
        let same = Same::new(len.next_multiple_of(SPAN), rebar::same_join(), super::take, &SAME_COUNTS);
        let mut marks = Marks::new(len, 0, mark_bytes()).queueing(title, same);
        marks.amd = true;
        let _ = MARKS.set(marks);
    }
}

thread_local! {
    /// `CMAC_AMD_HEAP_SAME`: what this thread's newest [`look`] took, for its compare's count.
    static LOOK_NS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Whether any of it is written in place ([`start`]).
pub(super) fn in_place() -> bool {
    MARKS.get().is_some_and(|marks| !marks.queues)
}

/// [`Marks::put`] for the thread of shard `shard`, the heap made and in use.
pub(super) fn place<R>(
    shard: usize,
    range: (usize, usize),
    write: impl FnOnce(*mut u8) -> R,
    queue: impl FnOnce(&[Mark]) -> R,
    wrote: impl FnOnce(&R) -> bool,
) -> R {
    let marks = MARKS.get().expect("the heap is written in place");
    if marks.amd {
        super::amdsame::small(range.1 - range.0);
    }
    marks.put(rebar::lane(shard), &CLOCK, crate::host::finished, range, write, queue, wrote)
}

/// The hashes of an announcement of heap offsets `range`, for [`place_changed`];
/// `None` where it goes over whole (`CMAC_HEAP_SAME` off, or too short).
pub(super) fn look((from, to): (usize, usize)) -> Option<Looked> {
    let marks = MARKS.get().filter(|_| to - from >= crate::same::LEAST)?;
    if marks.amd {
        // (Off for the run: nothing is compared any more; the forget way sends it whole.)
        if super::amdsame::off() {
            return None;
        }
        let at = std::time::Instant::now();
        let looked = Looked::at(marks.same.as_ref()?, marks.title, (from, to));
        LOOK_NS.with(|ns| ns.set(at.elapsed().as_nanos() as u64));
        return Some(looked);
    }
    Some(Looked::at(marks.same.as_ref()?, marks.title, (from, to)))
}

/// [`Marks::put_changed`] for the thread of shard `shard`, after [`look`] at the
/// same `range`.
pub(super) fn place_changed<R>(
    shard: usize,
    range: (usize, usize),
    looked: &Looked,
    nothing: R,
    write: impl FnOnce(&Same, &[(usize, usize)], usize) -> R,
    queue: impl FnOnce(&Same, &Runs, &dyn Fn(usize)) -> R,
) -> R {
    let marks = MARKS.get().expect("the heap is written in place");
    let same = marks.same.as_ref().expect("the range was looked at");
    marks.put_changed(same, rebar::lane(shard), &CLOCK, crate::host::finished, range, looked.hashes(), nothing, write, queue)
}

/// Title memory of heap offsets `[from, to)` is about to go over on no
/// announcement's behalf ([`Same::forget`]).
pub(super) fn forget(from: usize, to: usize) {
    if let Some(same) = MARKS.get().and_then(|marks| marks.same.as_ref()) {
        same.forget(from, to);
    }
}

/// The bytes of a queued announcement's `runs`, now ([`Same::take`]).
pub(super) fn take_changed(ticket: u64, runs: &Runs, into: *mut u8) {
    take_changed_in(MARKS.get().expect("the heap is written in place"), ticket, runs, into);
}

/// [`take_changed`] of `marks`.
fn take_changed_in(marks: &Marks, ticket: u64, runs: &Runs, into: *mut u8) {
    let same = marks.same.as_ref().expect("the range was looked at");
    if marks.amd {
        // (`CMAC_AMD_HEAP_SAME`: its check's shadow is kept in the same step as the hash.)
        return super::amdsame::take(same, marks.title, ticket, runs, into);
    }
    same.take(marks.title, ticket, runs, into);
}

/// The card may write heap offsets `[from, to)` from now on ([`Same::card_writes`]):
/// how many bytes of them that was not known of. 0 with `CMAC_HEAP_SAME` off.
pub(super) fn card_writes(from: usize, to: usize) -> usize {
    MARKS.get().and_then(|marks| marks.same.as_ref()).map_or(0, |same| same.card_writes(from, to) * crate::same::BLOCK)
}

/// Whether [`card_writes`] was told of all of `[from, to)`, or need not be.
pub(super) fn writes_told(from: usize, to: usize) -> bool {
    MARKS.get().and_then(|marks| marks.same.as_ref()).is_none_or(|same| same.told(from, to))
}

/// [`Same::sent_anyway`] of the heap.
pub(super) fn sent_anyway() -> Vec<(usize, usize, u64)> {
    MARKS.get().and_then(|marks| marks.same.as_ref()).map(|same| same.sent_anyway()).unwrap_or_default()
}

/// [`Same::known`] of the heap, with `CMAC_HEAP_SAME`.
pub(super) fn known() -> Option<Vec<u64>> {
    Some(MARKS.get()?.same.as_ref()?.known())
}

/// Host submission `number`, of the lists that noted `lists`, is cut, under the
/// submission lock and ahead of its last take of the queued copies: a write in
/// place decided from here on is first seen by the next one, the bytes of
/// those decided before are waited for, and what its lists read is known to
/// every write decided once this is over. Until then all are queued
/// ([`EXECUTED`]). The number moves whether or not the heap is made yet, so the
/// first writes in place are marked right.
pub(super) fn cut<'a>(number: u64, lists: impl Iterator<Item = &'a ListNames>) {
    CUT.fetch_max(number, SeqCst);
    if let Some(marks) = MARKS.get() {
        use crate::submitzones::parts::{Part, timed};
        let parity = marks.cut();
        timed(Part::CutWriters, || super::wait_for_writers(marks.writers(parity)));
        timed(Part::CutLand, || marks.land());
        if let Some(named) = &marks.named {
            timed(Part::CutNames, || named.publish(number, crate::host::finished(), lists));
            executed(number);
        }
    }
}

/// A list that noted `list` reads heap offsets `[from, to)`; `whole`: of the
/// buffers a shader picks from the view heap, any of them ([`names`]).
pub(super) fn reads(list: &ListNames, range: (usize, usize), whole: bool) {
    let Some(marks) = MARKS.get().filter(|marks| marks.named.is_some()) else { return };
    if whole {
        names::picks(range);
    }
    list.note(marks.stripes.len(), range, whole);
}

/// [`reads`] of several ranges, none of them picked from the view heap.
pub(super) fn reads_all(list: &ListNames, ranges: impl Iterator<Item = (usize, usize)>) {
    let Some(marks) = MARKS.get().filter(|marks| marks.named.is_some()) else { return };
    list.note_all(marks.stripes.len(), ranges);
}

/// A list whose shaders pick buffers from the view heap, for which the frame's
/// pass over it is made already: it reads what that pass found.
pub(super) fn picked(list: &ListNames) {
    if let Some(range) = names::picked() {
        reads(list, range, true);
    }
}

/// Submission `number`'s lists were handed to the card: the window that
/// [`cut`] opened closes. `fetch_max`, so that a late call never moves it back.
pub(super) fn executed(number: u64) {
    EXECUTED.fetch_max(number, Release);
}

/// Submission `number`'s take `taken` of the queued copies (heap-relative
/// offsets): `ranges` have upload memory and go with it, `lost` had none. No
/// lock needed: a copy queued behind the take has a later take's mark.
pub(super) fn sent(ranges: impl Iterator<Item = (u64, u64)>, lost: &[(u64, u64)], number: u64, taken: usize) {
    if let Some(m) = MARKS.get() {
        m.lost(lost, taken);
        m.sent(ranges, number, taken);
    }
}

/// Drains the processor's write-combining buffers: an `SFENCE` on x86-64
/// (cheaper than a full `SeqCst` fence, and enough: only the CPU's stores
/// must land before the card is told), a `SeqCst` fence elsewhere.
fn drain() {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: `SFENCE` only orders the CPU's own stores; no memory is
    // touched.
    unsafe {
        std::arch::x86_64::_mm_sfence()
    };
    #[cfg(not(target_arch = "x86_64"))]
    std::sync::atomic::fence(SeqCst);
}

/// The meter's line (`heapfeed::line`), when in use.
pub(super) fn line(frames: f64) {
    let Some(marks) = MARKS.get() else { return };
    let mut c = [0u64; 8];
    for lane in &marks.lanes {
        for (sum, n) in c.iter_mut().zip(&lane.counts) {
            *sum += n.swap(0, Relaxed);
        }
    }
    let all = c[0] + c[2] + c[4] + c[6];
    // (`CMAC_AMD_HEAP_SAME` writes nothing in place: its own line says what went, `amdsame`.)
    if !marks.amd {
        tracing::info!(
            "the fed graphics heap written in place ({}) per frame: {:.0} ranges ({:.2} MB); \
             queued instead, a copy into the stripe still pending {:.1} ({:.3} MB), \
             the stripe seen by a submission in flight {:.1} ({:.3} MB), \
             read by a list on the card {:.1} ({:.3} MB); {:.2} % in place",
            if marks.named.is_some() { "CMAC_REBAR_FED_HEAP" } else { "CMAC_HEAP_DIRECT" },
            c[0] as f64 / frames,
            c[1] as f64 / 1e6 / frames,
            c[2] as f64 / frames,
            c[3] as f64 / 1e6 / frames,
            c[4] as f64 / frames,
            c[5] as f64 / 1e6 / frames,
            c[6] as f64 / frames,
            c[7] as f64 / 1e6 / frames,
            if all == 0 { 0.0 } else { 100.0 * c[0] as f64 / all as f64 },
        );
    }
    if let Some(same) = &marks.same
        && let Some(words) = SAME_COUNTS.words(frames)
    {
        let (card, all) = same.cards();
        tracing::info!(
            "the title's graphics heap, only what the card does not hold sent (CMAC_HEAP_SAME), announcements per frame: {words} \
             ({:.1} of {:.1} MB of the heap)",
            card as f64 / 1e6,
            all as f64 / 1e6,
        );
    }
}

/// The counts of `CMAC_HEAP_SAME`.
static SAME_COUNTS: crate::same::Counts = crate::same::Counts::new();
const _: () = assert!(SPAN.is_multiple_of(crate::same::BLOCK));

#[cfg(test)]
mod tests {
    use super::{Marks, PENDING, SPAN, Verdict, mark_asked, may_write};

    #[test]
    fn the_size_of_a_mark_is_a_stripe_or_an_even_part_of_one() {
        assert_eq!(mark_asked(None), SPAN);
        assert_eq!(mark_asked(Some(" 4 ")), 4 << 10);
        assert_eq!(mark_asked(Some("16")), 16 << 10);
        // Under what a copy may bridge, no even part, or no number.
        for value in ["0", "2", "5", "128", "on", ""] {
            assert_eq!(mark_asked(Some(value)), SPAN, "{value}");
        }
    }

    /// With marks for 4 KiB a copy that waits holds its own 4 KiB, not the
    /// stripe's other announcements.
    #[test]
    fn a_copy_holds_no_more_than_the_bytes_of_its_marks() {
        const FINE: usize = 4 << 10;
        let m = Marks::new(2 * SPAN, 0, FINE);
        m.sent([(0, 2 * SPAN as u64)].into_iter(), 1, 0);
        m.queued(FINE + 5, 2 * FINE + 1, 3);
        assert_eq!(m.check(0, FINE, 5, 5), Verdict::InPlace);
        assert_eq!(m.check(FINE, FINE + 4, 5, 5), Verdict::CopyPending);
        assert_eq!(m.check(2 * FINE + 8, 2 * FINE + 12, 5, 5), Verdict::CopyPending);
        assert_eq!(m.check(3 * FINE, SPAN + 4, 5, 5), Verdict::InPlace);
        // A range over both is held by either.
        assert_eq!(m.check(0, FINE + 1, 5, 5), Verdict::CopyPending);
        m.wrote(3 * FINE, 3 * FINE + 4, 5);
        assert_eq!(m.check(3 * FINE, 4 * FINE, 5, 6), Verdict::InFlight);
        assert_eq!(m.check(4 * FINE, 5 * FINE, 5, 6), Verdict::InPlace);
        // Past the heap: not in place.
        assert_eq!(m.check(2 * SPAN, 2 * SPAN + 1, 5, 5), Verdict::CopyPending);
    }

    #[test]
    fn a_pending_copy_keeps_the_stripe_queued() {
        // Copy cut by submission 10; 9 finished: not yet run.
        assert!(!may_write(10, 0, 9, 9));
        assert!(!may_write(10, 0, 9, 12));
        // 10 finished: the copy has run.
        assert!(may_write(10, 0, 10, 12));
        // Not cut yet: never landed, whatever has finished.
        assert!(!may_write(PENDING, 0, PENDING - 1, PENDING - 1));
    }

    #[test]
    fn a_submission_in_flight_that_sees_the_stripe_keeps_it_queued() {
        // Written in place for submission 7, which is cut (7) and not finished (6).
        assert!(!may_write(0, 7, 6, 7));
        // Not yet cut (waiting in submit-ahead's line, say): more writes for it are fine.
        assert!(may_write(0, 7, 6, 6));
        // Finished: fine.
        assert!(may_write(0, 7, 7, 9));
    }

    #[test]
    fn untouched_stripes_are_written_in_place() {
        assert!(may_write(0, 0, 0, 0));
        assert!(may_write(3, 2, 5, 8));
    }

    #[test]
    fn a_copy_not_cut_yet_holds_past_finished_submissions() {
        let m = Marks::new(4 * SPAN, 0, SPAN);
        m.sent([(0, 4 * SPAN as u64)].into_iter(), 10, 0);
        m.queued(SPAN + 5, SPAN + 9, 0);
        assert_eq!(m.check(SPAN, SPAN + 16, 11, 11), Verdict::CopyPending);
        assert_eq!(m.check(0, 16, 11, 11), Verdict::InPlace);
        m.sent([((SPAN + 5) as u64, 4)].into_iter(), 12, 0);
        assert_eq!(m.check(SPAN, SPAN + 16, 11, 12), Verdict::CopyPending);
        assert_eq!(m.check(SPAN, SPAN + 16, 12, 12), Verdict::InPlace);
        // A range over two stripes is held by either.
        assert_eq!(m.check(SPAN - 4, SPAN + 4, 11, 12), Verdict::CopyPending);
    }

    #[test]
    fn the_first_fill_holds_every_stripe_until_it_has_run() {
        let m = Marks::new(3 * SPAN + 1, 0, SPAN);
        assert_eq!(m.check(0, 1, 50, 50), Verdict::CopyPending);
        assert_eq!(m.check(3 * SPAN, 3 * SPAN + 1, 50, 50), Verdict::CopyPending);
        m.sent([(0, (3 * SPAN + 1) as u64)].into_iter(), 51, 0);
        assert_eq!(m.check(0, 3 * SPAN + 1, 50, 51), Verdict::CopyPending);
        assert_eq!(m.check(0, 3 * SPAN + 1, 51, 51), Verdict::InPlace);
        // Past the heap: not in place.
        assert_eq!(m.check(4 * SPAN, 4 * SPAN + 1, 51, 51), Verdict::CopyPending);
    }

    #[test]
    fn a_write_in_place_holds_its_stripe_while_its_first_viewer_runs() {
        let m = Marks::new(2 * SPAN, 0, SPAN);
        m.sent([(0, 2 * SPAN as u64)].into_iter(), 1, 0);
        // Written with submissions cut up to 7: 8 sees it first.
        m.wrote(10, 20, 7);
        // 8 not cut (its call waits in submit-ahead's line): still in place.
        assert_eq!(m.check(0, 30, 7, 7), Verdict::InPlace);
        // 8 cut and running: queued.
        assert_eq!(m.check(0, 30, 7, 8), Verdict::InFlight);
        // The other stripe is free.
        assert_eq!(m.check(SPAN, SPAN + 30, 7, 8), Verdict::InPlace);
        // 8 finished.
        assert_eq!(m.check(0, 30, 8, 9), Verdict::InPlace);
        // A copy queued meanwhile wins over the in-flight reason.
        m.wrote(10, 20, 9);
        m.queued(0, 4, 0);
        assert_eq!(m.check(0, 30, 9, 10), Verdict::CopyPending);
    }

    #[test]
    fn the_first_viewer_is_the_queued_copys_submission_under_submit_ahead() {
        let m = Marks::new(SPAN, 0, SPAN);
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let (mut cut, mut calls) = (0u64, 0u64);
        let mut line: std::collections::VecDeque<u64> = std::collections::VecDeque::new();
        let mut waiting: Vec<(u64, Option<u64>)> = Vec::new();
        let mut seen_by_waiting_call = 0;
        for _ in 0..20_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            match x % 7 {
                0 | 1 => {
                    calls += 1;
                    line.push_back(calls);
                }
                2..=4 if !line.is_empty() || x.is_multiple_of(5) => {
                    let call = line.pop_front();
                    cut += 1;
                    for (marked, oldest) in waiting.drain(..) {
                        assert_eq!(marked, cut, "the queued copy would go with cut {cut}");
                        if oldest.is_some() {
                            assert_eq!(call, oldest, "a call made before the write gets its bytes");
                            seen_by_waiting_call += 1;
                        }
                    }
                }
                _ => {
                    m.wrote(0, 8, cut);
                    waiting.push((m.marks[0].direct.load(std::sync::atomic::Ordering::Relaxed), line.front().copied()));
                }
            }
        }
        assert!(seen_by_waiting_call > 0);
    }

    #[test]
    fn direct_is_opt_in_by_default() {
        assert!(!super::requested(None));
        for value in ["auto", "1", "on", " TRUE "] {
            assert!(super::requested(Some(value)), "{value}");
        }
        for value in ["0", "off", " false ", "OFF", "unknown"] {
            assert!(!super::requested(Some(value)), "{value}");
        }
    }
}

/// The shards' writes in place ([`Marks::place`]) with the submit thread, the
/// copy queue and the card modelled around them.
#[cfg(test)]
mod sharded_tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    use super::super::{Event, Shard, wait_for_writers};
    use super::{Clock, Mark, Marks, PENDING, SPAN, Verdict, pending};

    #[test]
    fn a_take_leaves_the_mark_of_a_copy_queued_behind_it() {
        let marks = Marks::new(SPAN, 0, SPAN);
        let copy = &marks.marks[0].copy;
        marks.queued(0, 8, 3);
        // Take 3 has let the shards go, and not marked its stripes yet, when
        // another copy is queued: that one goes with take 4.
        marks.queued(8, 16, 4);
        marks.sent([(0, 8)].into_iter(), 20, 3);
        assert_eq!(copy.load(Ordering::Relaxed), pending(4));
        assert_eq!(marks.check(0, 8, 20, 20), Verdict::CopyPending);
        marks.sent([(8, 8)].into_iter(), 21, 4);
        assert_eq!(copy.load(Ordering::Relaxed), 21);
        assert_eq!(marks.check(0, 8, 20, 21), Verdict::CopyPending);
        assert_eq!(marks.check(0, 8, 21, 21), Verdict::InPlace);
        // A second range of the same take, and the first fill's mark.
        marks.sent([(0, 8)].into_iter(), 30, 9);
        assert_eq!(copy.load(Ordering::Relaxed), 21);
        copy.store(PENDING, Ordering::Relaxed);
        marks.sent([(0, 8)].into_iter(), 31, 9);
        assert_eq!(copy.load(Ordering::Relaxed), 31);
    }

    /// Where the CPU maps nothing every write is a queued copy, and of an
    /// announcement that was looked at only what the card does not hold.
    #[test]
    fn a_heap_the_cpu_does_not_map_is_queued_but_for_what_the_card_holds() {
        use crate::same::{BLOCK, Counts, Looked, Same};
        fn read(from: usize, into: *mut u8, len: usize) {
            // SAFETY: the test's own bytes, both of `len`.
            unsafe { std::ptr::copy_nonoverlapping(from as *const u8, into, len) }
        }
        static COUNTS: Counts = Counts::new();
        let mut title = vec![1u8; 2 * SPAN];
        let mut card = vec![0u8; 2 * SPAN];
        let at = title.as_ptr() as usize;
        let marks = Marks::new(2 * SPAN, 0, SPAN).queueing(at, Same::new(2 * SPAN, 0, read, &COUNTS));
        // (No copy in flight: a mapped heap would be written in place.)
        marks.sent([(0, 2 * SPAN as u64)].into_iter(), 0, 0);
        let (cut, executed) = (AtomicU64::new(0), AtomicU64::new(0));
        let clock = Clock { cut: &cut, executed: &executed };
        let same = marks.same.as_ref().unwrap();
        let announce = |range: (usize, usize), card: &mut Vec<u8>| {
            let looked = Looked::at(same, at, range);
            let mut went = Vec::new();
            marks.put_changed(
                same,
                0,
                &clock,
                || 0,
                range,
                looked.hashes(),
                (),
                |_, _, _| panic!("written in place"),
                |same, runs, mark| {
                    let mut upload = vec![0u8; runs.iter().map(|&(a, b)| b - a).sum()];
                    same.take(at, same.queued(runs), runs, upload.as_mut_ptr());
                    let mut from = 0;
                    for &(a, b) in runs {
                        card[a..b].copy_from_slice(&upload[from..from + (b - a)]);
                        from += b - a;
                    }
                    went.extend_from_slice(runs);
                    mark(0);
                },
            );
            went
        };
        assert_eq!(announce((0, 2 * SPAN), &mut card), [(0, 2 * SPAN)], "nothing is known at first");
        assert_eq!(announce((0, 2 * SPAN), &mut card), []);
        title[SPAN + 3 * BLOCK + 5] = 2;
        assert_eq!(announce((0, 2 * SPAN), &mut card), [(SPAN + 3 * BLOCK, SPAN + 4 * BLOCK)]);
        assert!(card == title);
        // A small one is not looked at: queued, and its block not known any more.
        title[9] = 3;
        marks.place(0, &clock, || 0, (8, 12), |_| panic!("written in place"), |stripes| assert_eq!(stripes.len(), 1));
        card[8..12].copy_from_slice(&title[8..12]);
        assert_eq!(announce((0, SPAN), &mut card), [(0, BLOCK)]);
        assert!(card == title);
    }

    /// `CMAC_AMD_HEAP_SAME`'s way (2026-12-29), the order that goes wrong without
    /// `Marks::put`'s forget: a large copy is queued, a small write of its block is snapshotted
    /// (a later number), the title writes the byte again, and only then are the large copy's
    /// bytes taken (the newest). The card ends with the small write's older byte, so the large
    /// copy's hash must not go in; the next announcement of the newest byte has to go over.
    #[test]
    fn a_small_write_behind_a_queued_copy_keeps_its_block_unknown() {
        use crate::same::{Counts, LEAST, Looked, Same};
        fn read(from: usize, into: *mut u8, len: usize) {
            // SAFETY: the test's own bytes, both of `len`.
            unsafe { std::ptr::copy_nonoverlapping(from as *const u8, into, len) }
        }
        static COUNTS: Counts = Counts::new();
        let len = 2 * SPAN;
        let mut title = vec![1u8; len];
        let at = title.as_mut_ptr() as usize;
        // SAFETY: the title bytes above, written while no reference to them is held.
        let poke = |i: usize, v: u8| unsafe { *(at as *mut u8).add(i) = v };
        let mut marks = Marks::new(len, 0, SPAN).queueing(at, Same::new(len, 0, read, &COUNTS));
        marks.amd = true;
        let (cut, executed) = (AtomicU64::new(0), AtomicU64::new(0));
        let clock = Clock { cut: &cut, executed: &executed };
        let same = marks.same.as_ref().unwrap();
        // (Number, card offset, bytes) of the copies, and the large ones' bytes still to take.
        let copies = std::cell::RefCell::new(Vec::<(usize, usize, Vec<u8>)>::new());
        let queue = |range: (usize, usize)| {
            let looked = Looked::at(same, at, range);
            marks.put_changed(same, 0, &clock, || 0, range, looked.hashes(), None, |_, _, _| panic!("in place"), |same, runs, mark| {
                mark(0);
                Some((same.queued(runs), runs.clone()))
            })
        };
        let take = |n: usize, (ticket, runs): (u64, crate::same::Runs)| {
            for &(a, b) in &runs {
                let mut piece = vec![0u8; b - a];
                same.take(at, ticket, &[(a, b)], piece.as_mut_ptr());
                copies.borrow_mut().push((n, a, piece));
            }
        };
        let range = (0, LEAST);
        take(0, queue((0, len)).unwrap());
        assert!(queue((0, len)).is_none(), "all known");
        // The large copy, number 1; its bytes not taken yet.
        poke(3, 2);
        let large = queue(range).unwrap();
        // The small write, number 2, snapshotted at once.
        poke(5, 3);
        marks.place(0, &clock, || 0, (5, 6), |_| panic!("in place"), |_| copies.borrow_mut().push((2, 5, vec![3])));
        // The title writes the byte again; the large copy's bytes are taken now.
        poke(5, 4);
        take(1, large);
        // Its announcement: the card would hold 3 there, so the block goes over (number 3).
        match queue(range) {
            Some(queued) => take(3, queued),
            None => panic!("the block was taken for one the card holds"),
        }
        let mut card = vec![0u8; len];
        let mut copies = copies.into_inner();
        copies.sort_by_key(|c| c.0);
        for (_, a, bytes) in &copies {
            card[*a..*a + bytes.len()].copy_from_slice(bytes);
        }
        assert_eq!((card[3], card[5]), (2, 4));
        assert!(card == title);
    }

    /// `CMAC_AMD_HEAP_SAME`'s way (2026-12-29): title threads write and announce overlapping
    /// ranges at once, large ones looked at and small ones snapshotted, each numbered under the
    /// stripes' locks and its bytes taken after them, as the shards do; the card runs the copies
    /// in number order. One last announcement of all of it, of which the unchanged blocks are
    /// left out, then leaves the card holding title memory byte for byte.
    #[test]
    fn concurrent_announcements_on_the_amd_way_leave_out_only_what_the_card_holds() {
        use crate::same::{BLOCK, Counts, LEAST, Looked, Runs, Same};
        use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
        use super::take_changed_in;
        fn read(from: usize, into: *mut u8, len: usize) {
            // SAFETY: the test's title bytes (atomics of one byte, written one by one).
            unsafe { std::ptr::copy_nonoverlapping(from as *const u8, into, len) }
        }
        static COUNTS: Counts = Counts::new();
        const LEN: usize = 4 * SPAN;
        for round in 0..3u64 {
            let title: Box<[AtomicU8]> = (0..LEN).map(|_| AtomicU8::new(0)).collect();
            let at = title.as_ptr() as usize;
            let mut marks = Marks::new(LEN, 0, SPAN).queueing(at, Same::new(LEN, 0, read, &COUNTS));
            marks.amd = true;
            let (cut, executed) = (AtomicU64::new(0), AtomicU64::new(0));
            let clock = Clock { cut: &cut, executed: &executed };
            let seq = AtomicU64::new(0);
            // (number, card offset, bytes) of every copy.
            let copies: Mutex<Vec<(u64, usize, Vec<u8>)>> = Mutex::new(Vec::new());
            let announce = |from: usize, to: usize| {
                if to - from >= LEAST {
                    let looked = Looked::at(marks.same.as_ref().unwrap(), at, (from, to));
                    let queued: Option<(u64, u64, Runs)> = marks.put_changed(
                        marks.same.as_ref().unwrap(),
                        0,
                        &clock,
                        || 0,
                        (from, to),
                        looked.hashes(),
                        None,
                        |_, _, _| panic!("written in place"),
                        |same, runs, mark| {
                            mark(0);
                            Some((seq.fetch_add(1, SeqCst), same.queued(runs), runs.clone()))
                        },
                    );
                    // The bytes taken with no lock held, as `PendingRuns::take` does.
                    if let Some((n, ticket, runs)) = queued {
                        // (A window for the others, as a thread held off its core would leave.)
                        std::thread::yield_now();
                        let mut piece = vec![0u8; runs.iter().map(|&(a, b)| b - a).sum()];
                        take_changed_in(&marks, ticket, &runs, piece.as_mut_ptr());
                        let mut off = 0;
                        let mut copies = copies.lock().unwrap();
                        for &(a, b) in &runs {
                            copies.push((n, a, piece[off..off + b - a].to_vec()));
                            off += b - a;
                        }
                    }
                } else {
                    marks.place(0, &clock, || 0, (from, to), |_| panic!("written in place"), |_| {
                        // A shard's snapshot: numbered, and its bytes read, under the locks.
                        let mut bytes = vec![0u8; to - from];
                        read(at + from, bytes.as_mut_ptr(), to - from);
                        copies.lock().unwrap().push((seq.fetch_add(1, SeqCst), from, bytes));
                    });
                }
            };
            std::thread::scope(|s| {
                for thread in 0..8u64 {
                    let (title, announce) = (&title, &announce);
                    s.spawn(move || {
                        let mut x = 0x9e37_79b9_7f4a_7c15 ^ (thread + 1) * 0x1234_5678 ^ round;
                        let mut next = move || {
                            x ^= x << 13;
                            x ^= x >> 7;
                            x ^= x << 17;
                            x
                        };
                        for _ in 0..3000 {
                            // A small part of the heap, so that ranges meet often.
                            let from = next() as usize % (SPAN + SPAN / 2);
                            let len = if next() % 3 == 0 { 1 + next() as usize % 64 } else { LEAST + next() as usize % (3 * SPAN / 4) };
                            let to = (from + len).min(LEN);
                            // Few values, so blocks often get their old bytes back.
                            let value = (next() % 3) as u8;
                            let (a, b) = (from + next() as usize % (to - from), to.min(from + 1 + next() as usize % 300));
                            for byte in &title[a.min(b)..b] {
                                byte.store(value, SeqCst);
                            }
                            announce(from, to);
                        }
                    });
                }
            });
            // Every title write was announced; the last announcement leaves out what is unchanged.
            let before = copies.lock().unwrap().len();
            announce(0, LEN);
            // Once more, nothing changed: all of it is known and nothing goes.
            let once = copies.lock().unwrap().len();
            announce(0, LEN);
            let mut card = vec![0u8; LEN];
            let mut copies = copies.into_inner().unwrap();
            let sent_last: usize = copies[before..].iter().map(|c| c.2.len()).sum();
            assert_eq!(copies.len(), once, "round {round}: an unchanged heap went over again");
            copies.sort_by_key(|c| c.0);
            for (_, a, bytes) in &copies {
                card[*a..*a + bytes.len()].copy_from_slice(bytes);
            }
            let title: Vec<u8> = title.iter().map(|b| b.load(SeqCst)).collect();
            let wrong = card.iter().zip(&title).position(|(c, t)| c != t);
            assert_eq!(wrong, None, "round {round}: the card differs at byte {wrong:?} (block {:?})", wrong.map(|w| w / BLOCK));
            // (Some of the first one was known already, as the threads' last sends left it.)
            assert!(sent_last < LEN, "the last announcement sent {sent_last} of {LEN} bytes");
        }
    }

    #[test]
    fn a_writer_held_up_across_a_cut_enters_the_epoch_behind_it() {
        let marks = idle(1, 0);
        let lane = &marks.lanes[0];
        let count = |parity: usize| lane.writing[parity].load(Ordering::SeqCst);
        let read = marks.epoch.load(Ordering::SeqCst);
        assert_eq!(marks.cut(), 0);
        assert!(lane.enter_as(&marks.epoch, read).is_none());
        assert_eq!((count(0), count(1)), (0, 0));
        let writing = lane.enter(&marks.epoch);
        assert_eq!((count(0), count(1)), (0, 1));
        // The next cut ends the epoch it is counted in.
        assert_eq!(marks.cut(), 1);
        assert_eq!(marks.writers(1).map(|w| w.load(Ordering::SeqCst)).sum::<usize>(), 1);
        drop(writing);
        assert_eq!((count(0), count(1)), (0, 0));
    }

    /// A heap of `stripes` stripes with no copy in flight.
    fn idle(stripes: usize, map: usize) -> Marks {
        idle_with(stripes, map, SPAN)
    }

    fn idle_with(stripes: usize, map: usize, fine: usize) -> Marks {
        let marks = Marks::new(stripes * SPAN, map, fine);
        marks.sent([(0, (stripes * SPAN) as u64)].into_iter(), 0, 0);
        marks
    }

    /// One writer is held inside its stripe: every other stripe is written
    /// and queued meanwhile, from the same shard too, the stripe itself is
    /// not, and a cut waits for the bytes, but not for writers behind it.
    #[test]
    fn disjoint_stripes_never_wait_for_each_other_and_a_cut_waits_for_bytes() {
        let marks = idle(3, 0);
        let (cut, executed) = (AtomicU64::new(0), AtomicU64::new(0));
        let clock = Clock { cut: &cut, executed: &executed };
        let long = Duration::from_secs(20);
        let place = |lane, stripe: usize, write: &dyn Fn()| {
            let at = stripe * SPAN;
            let write = |_| {
                write();
                None
            };
            marks.place(lane, &clock, || 0, (at, at + 8), write, |_| Some(()))
        };
        std::thread::scope(|s| {
            let (entered, inside) = mpsc::channel();
            let (release, released) = mpsc::channel::<()>();
            let place = &place;
            s.spawn(move || {
                let wrote = place(0, 0, &|| {
                    entered.send(()).unwrap();
                    let _ = released.recv_timeout(long);
                });
                assert_eq!(wrote, None);
            });
            inside.recv_timeout(long).unwrap();
            // Another stripe, from the same shard and from another.
            let (done, others) = mpsc::channel();
            s.spawn(move || {
                for lane in [0, 1] {
                    done.send(place(lane, 1, &|| ())).unwrap();
                }
            });
            assert_eq!(others.recv_timeout(long), Ok(None));
            assert_eq!(others.recv_timeout(long), Ok(None));
            // The stripe itself.
            let (same_done, same) = mpsc::channel();
            s.spawn(move || same_done.send(place(1, 0, &|| ())).unwrap());
            assert!(same.recv_timeout(Duration::from_millis(30)).is_err(), "two writers in one stripe");
            // Submission 1's cut.
            cut.store(1, Ordering::SeqCst);
            let parity = marks.cut();
            let (cut_done, waited) = mpsc::channel();
            let marks = &marks;
            s.spawn(move || {
                wait_for_writers(marks.writers(parity));
                cut_done.send(()).unwrap();
            });
            assert!(waited.recv_timeout(Duration::from_millis(30)).is_err(), "cut before the bytes landed");
            // Behind the cut, ahead of its execute: queued, with no wait.
            assert_eq!(place(1, 2, &|| panic!("written ahead of the execute")), Some(()));
            release.send(()).unwrap();
            waited.recv_timeout(long).unwrap();
            // The waiter of stripe 0 decides behind the cut.
            assert_eq!(same.recv_timeout(long), Ok(Some(())));
            executed.store(1, Ordering::SeqCst);
            // Submission 1 is the first to see stripes 0 and 1, not 2.
            assert_eq!(place(0, 0, &|| panic!("written under submission 1")), Some(()));
            assert_eq!(place(0, 1, &|| panic!("written under submission 1")), Some(()));
            assert_eq!(place(0, 2, &|| ()), None);
        });
    }

    /// A range over a stripe's bound with one stripe free and the other not
    /// goes one way, whole, whichever of them is busy and why: no submission
    /// sees half of it.
    #[test]
    fn a_range_over_mixed_stripes_goes_up_whole_or_not_at_all() {
        #[derive(Debug, PartialEq)]
        enum Way {
            InPlace(usize),
            Queued(usize),
        }
        const CUT: u64 = 7;
        let (from, to) = (SPAN - 8, 2 * SPAN + 8);
        let clock = Clock { cut: &AtomicU64::new(CUT), executed: &AtomicU64::new(CUT) };
        for busy in 0..3 {
            for behind_copy in [true, false] {
                let marks = idle(4, 0x1000);
                let word = |s: usize| {
                    [&marks.marks[s].copy, &marks.marks[s].direct].map(|mark| mark.load(Ordering::Relaxed))
                };
                let at = busy * SPAN + 16;
                if behind_copy {
                    marks.queued(at, at + 8, 3);
                    marks.sent([(at as u64, 8)].into_iter(), CUT, 3);
                } else {
                    marks.wrote(at, at + 8, CUT - 1);
                }
                let before: [[u64; 2]; 4] = std::array::from_fn(word);
                let place = |finished: u64| {
                    let queue = |of: &[Mark]| {
                        let held = marks.stripes(from, to).iter().all(|stripe| stripe.order.try_lock().is_err());
                        assert!(held, "all of them are held");
                        of.iter().for_each(|mark| mark.queued(4));
                        Way::Queued(of.len())
                    };
                    marks.place(0, &clock, || finished, (from, to), |dst| Way::InPlace(dst as usize), queue)
                };
                // Submission 7 is in flight: one copy, and nothing in place.
                assert_eq!(place(CUT - 1), Way::Queued(3), "stripe {busy} is busy");
                for s in 0..3 {
                    assert_eq!(word(s), [pending(4), before[s][1]], "stripe {s}, stripe {busy} is busy");
                }
                assert_eq!(word(3), before[3]);
                // Its copy waits for a take: still one way. Then all in place.
                assert_eq!(place(CUT), Way::Queued(3));
                marks.sent([(from as u64, (to - from) as u64)].into_iter(), CUT, 4);
                assert_eq!(place(CUT), Way::InPlace(0x1000 + from));
                for s in 0..3 {
                    assert_eq!(word(s), [CUT, CUT + 1]);
                }
            }
        }
    }

    /// Ranges over the same stripes, from either side, take the stripes' locks
    /// in one order.
    #[test]
    fn ranges_of_many_stripes_never_deadlock() {
        let marks = idle(6, 0);
        let clock = Clock { cut: &AtomicU64::new(0), executed: &AtomicU64::new(0) };
        let inside: [AtomicUsize; 6] = Default::default();
        let (done, all) = mpsc::channel();
        std::thread::scope(|s| {
            for t in 0..THREADS {
                let (marks, clock, inside, done) = (&marks, &clock, &inside, done.clone());
                s.spawn(move || {
                    let mut x = 0x9E37_79B9_7F4A_7C15u64.wrapping_mul(t as u64 + 1);
                    for _ in 0..4_000 {
                        let first = next(&mut x) % 6;
                        let last = first + next(&mut x) % (6 - first);
                        let write = |_| {
                            for count in &inside[first..=last] {
                                assert_eq!(count.fetch_add(1, Ordering::Relaxed), 0, "two writers in a stripe");
                            }
                            for count in &inside[first..=last] {
                                count.fetch_sub(1, Ordering::Relaxed);
                            }
                        };
                        let range = (first * SPAN + 8, last * SPAN + 16);
                        marks.place(t, clock, || 0, range, write, |_| panic!("no stripe is busy"));
                    }
                    done.send(()).unwrap();
                });
            }
            for _ in 0..THREADS {
                if all.recv_timeout(Duration::from_secs(60)).is_err() {
                    eprintln!("the writers are stuck");
                    std::process::abort();
                }
            }
        });
    }

    #[test]
    fn a_copy_without_upload_memory_leaves_its_stripes_pending() {
        let marks = idle(3, 0);
        let copy = |s: usize| marks.marks[s].copy.load(Ordering::Relaxed);
        // Take 5 carried copies into every stripe. Those into stripe 1, and
        // one of the two into stripe 2, had no upload memory.
        marks.queued(0, 3 * SPAN, 5);
        marks.lost(&[(SPAN as u64 + 8, 64), (2 * SPAN as u64, 8)], 5);
        marks.sent([(0, 64), (2 * SPAN as u64 + 64, 8)].into_iter(), 9, 5);
        assert_eq!([0, 1, 2].map(copy), [9, pending(6), pending(6)]);
        assert_eq!(marks.check(0, 8, 9, 9), Verdict::InPlace);
        assert_eq!(marks.check(SPAN, SPAN + 8, 9, 9), Verdict::CopyPending);
        // The next copy into it that goes up clears the mark.
        marks.sent([(SPAN as u64, 8)].into_iter(), 10, 6);
        assert_eq!(copy(1), 10);
        // A copy queued behind the take keeps its own mark.
        marks.queued(0, 8, 8);
        marks.lost(&[(0, 8)], 6);
        assert_eq!(copy(0), pending(8));
    }

    const THREADS: usize = 4;
    const STRIPES: usize = 12;
    const WORDS: usize = SPAN / 8;
    /// Words on either side of a stripe's bound that are announced.
    const NEAR: usize = 48;
    /// Words on either side of every second bound that make up one record: one
    /// thread writes them, all to one value, and announces them at once.
    const HALF: usize = 2;

    /// The bounds with a record, and the thread it belongs to.
    fn record(bound: usize) -> Option<usize> {
        bound.is_multiple_of(2).then_some(bound / 2 % THREADS)
    }

    fn next(x: &mut u64) -> usize {
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        (*x >> 8) as usize
    }

    /// Copies taken by a submission, in the order of their numbers.
    type Copies = Vec<(u64, usize, Vec<u8>)>;

    struct World {
        title: Vec<AtomicU64>,
        card: Vec<AtomicU64>,
        /// Per word, the newest value whose announcement has returned.
        stated: Vec<AtomicU64>,
        marks: Marks,
        cut: AtomicU64,
        executed: AtomicU64,
        finished: AtomicU64,
        generation: AtomicUsize,
        shards: [Mutex<Shard>; THREADS],
        /// The copy queue: what it has not run, and how often it ran.
        copies: Mutex<(VecDeque<(u64, Copies)>, u64)>,
    }

    /// What the card is given with a submission.
    struct Sent {
        number: u64,
        stated: Vec<u64>,
        /// The marks whose bytes it is the first to see written in place.
        first: Vec<usize>,
    }

    /// The words the announcements touch.
    fn hot() -> impl Iterator<Item = usize> {
        (1..STRIPES).flat_map(|b| b * WORDS - NEAR..b * WORDS + NEAR)
    }

    impl World {
        fn new(fine: usize) -> World {
            let words = || (0..STRIPES * WORDS).map(|_| AtomicU64::new(0)).collect::<Vec<_>>();
            let card = words();
            let map = card.as_ptr() as usize;
            World {
                title: words(),
                card,
                stated: words(),
                marks: idle_with(STRIPES, map, fine),
                cut: AtomicU64::new(0),
                executed: AtomicU64::new(0),
                finished: AtomicU64::new(0),
                generation: AtomicUsize::new(0),
                shards: std::array::from_fn(|_| Mutex::new(Shard::new())),
                copies: Mutex::default(),
            }
        }

        fn clock(&self) -> Clock<'_> {
            Clock { cut: &self.cut, executed: &self.executed }
        }

        fn card(&self) -> Vec<u64> {
            hot().map(|w| self.card[w].load(Ordering::Acquire)).collect()
        }

        /// As `written_in_place` does it, the bytes taken word by word since
        /// other threads write them meanwhile.
        fn announce(&self, thread: usize, from: usize, words: usize, pause: bool) {
            let wait = || {
                if pause {
                    std::thread::yield_now();
                }
            };
            let title = self.title.as_ptr() as usize;
            let (at, end) = (from * 8, (from + words) * 8);
            let words = from..from + words;
            let put = || {
                self.marks.place(
                    thread,
                    &self.clock(),
                    || self.finished.load(Ordering::Acquire),
                    (at, end),
                    |dst| {
                        assert_eq!(dst as usize, self.card.as_ptr() as usize + at);
                        let taken: Vec<u64> = words.clone().map(|w| self.title[w].load(Ordering::Relaxed)).collect();
                        for (w, v) in words.clone().zip(taken) {
                            wait();
                            self.card[w].store(v, Ordering::Relaxed);
                        }
                        true
                    },
                    |marks| {
                        let mut shard = self.shards[thread].lock().unwrap();
                        let snapshot = |scratch: &mut Vec<u8>| {
                            let off = scratch.len();
                            for w in words.clone() {
                                scratch.extend_from_slice(&self.title[w].load(Ordering::Relaxed).to_ne_bytes());
                            }
                            off
                        };
                        if !shard.snapshot_with(thread, title, title + at, end - at, Event::WriteBack, snapshot) {
                            return false;
                        }
                        wait();
                        for mark in marks {
                            mark.queued(self.generation.load(Ordering::Relaxed));
                        }
                        true
                    },
                )
            };
            // False: the scratch is full until the next take. Decided anew, as
            // where upload memory has to be made first.
            while !put() {
                std::thread::yield_now();
            }
        }

        /// As `take_all` and `direct::sent` do it.
        fn take(&self, number: u64, pause: bool) {
            let mut copies = Copies::new();
            let mut held = self.shards.each_ref().map(|shard| shard.lock().unwrap());
            let taken = self.generation.fetch_add(1, Ordering::Relaxed);
            for shard in &mut held {
                let scratch = std::mem::take(&mut shard.scratch);
                copies.extend(shard.pending_small.drain(..).map(|w| {
                    let from = w.scratch_off as usize;
                    (w.seq, w.at as usize, scratch[from..from + usize::from(w.len)].to_vec())
                }));
            }
            drop(held);
            if pause {
                std::thread::yield_now();
            }
            self.marks.sent(copies.iter().map(|c| (c.1 as u64, c.2.len() as u64)), number, taken);
            copies.sort_unstable_by_key(|c| c.0);
            self.copies.lock().unwrap().0.push_back((number, copies));
        }

        /// The copy queue runs what it was sent up to submission `number`.
        fn run_copies(&self, number: u64) {
            let mut queue = self.copies.lock().unwrap();
            while queue.0.front().is_some_and(|c| c.0 <= number) {
                let (_, copies) = queue.0.pop_front().unwrap();
                queue.1 += 1;
                for (_, at, bytes) in copies {
                    for (i, word) in bytes.chunks_exact(8).enumerate() {
                        self.card[at / 8 + i].store(u64::from_ne_bytes(word.try_into().unwrap()), Ordering::Release);
                    }
                }
            }
        }

        fn submit(&self, number: u64, x: &mut u64, queue: &mpsc::SyncSender<Sent>) -> Result<(), String> {
            let stated = hot().map(|w| self.stated[w].load(Ordering::Acquire)).collect();
            if next(x).is_multiple_of(3) {
                self.take(number, false);
            }
            self.take(number, next(x).is_multiple_of(2));
            // The copy queue may run at once, beside the submissions in
            // flight and ahead of this one's cut.
            if next(x).is_multiple_of(2) {
                self.run_copies(number);
            }
            self.cut.store(number, Ordering::SeqCst);
            let parity = self.marks.cut();
            wait_for_writers(self.marks.writers(parity));
            let marks = &self.marks.marks;
            let first = (0..marks.len()).filter(|&m| marks[m].direct.load(Ordering::Acquire) == number).collect();
            // What this submission sees: its copies have run, nothing else is
            // written until it is executed.
            let mut torn = None;
            if next(x).is_multiple_of(2) {
                self.run_copies(number);
                for bound in (1..STRIPES).filter(|&b| record(b).is_some()) {
                    let words = bound * WORDS - HALF..bound * WORDS + HALF;
                    let seen: Vec<u64> = words.map(|w| self.card[w].load(Ordering::Acquire)).collect();
                    if seen.iter().any(|&v| v != seen[0]) {
                        torn = Some(format!("{number} sees half a record over bound {bound}: {seen:?}"));
                    }
                }
            }
            // From the cut to the execute nothing but the copy queue writes.
            let quiet = {
                let copies = self.copies.lock().unwrap();
                let before = self.card();
                std::thread::yield_now();
                let after = self.card();
                drop(copies);
                before == after
            };
            self.executed.store(number, Ordering::SeqCst);
            queue.send(Sent { number, stated, first }).unwrap();
            if let Some(torn) = torn {
                return Err(torn);
            }
            if quiet { Ok(()) } else { Err(format!("written in place between the cut and the execute of {number}")) }
        }

        /// The card runs a submission: every announcement that returned before
        /// it was submitted is there, nothing ever goes back to older bytes,
        /// and what it is the first to see in place stays as it is.
        fn run(&self, sent: &Sent, seen: &mut Vec<u64>) -> Result<(), String> {
            self.run_copies(sent.number);
            let ran = self.copies.lock().unwrap().1;
            let start = self.card();
            let n = sent.number;
            for (i, w) in hot().enumerate() {
                if start[i] < sent.stated[i] {
                    return Err(format!("{n}: word {w} is {}, {} was stated before it", start[i], sent.stated[i]));
                }
                if start[i] < seen[i] {
                    return Err(format!("{n}: word {w} went back from {} to {}", seen[i], start[i]));
                }
            }
            std::thread::yield_now();
            let end = self.card();
            // A later submission's copies may run beside this one.
            if self.copies.lock().unwrap().1 == ran {
                for (i, w) in hot().enumerate().filter(|(_, w)| sent.first.contains(&(w * 8 / self.marks.fine))) {
                    if start[i] != end[i] {
                        return Err(format!("{n}: word {w} was written in place while it ran"));
                    }
                }
            }
            *seen = end;
            self.finished.store(n, Ordering::Release);
            Ok(())
        }
    }

    /// Threads write title words and announce them through shards of their
    /// own, over the same bytes and over bytes of their own, within a stripe
    /// and across two, while submissions are cut, run and finish. No submission
    /// sees half of a record that lies over a stripe's bound.
    #[test]
    fn concurrent_announcements_keep_the_last_writer_and_every_cut() {
        announced_from_every_side(SPAN);
    }

    /// The same with marks for 4 KiB (`CMAC_HEAP_MARK_KIB=4`).
    #[test]
    fn concurrent_announcements_keep_them_with_fine_marks() {
        announced_from_every_side(4 << 10);
    }

    fn announced_from_every_side(fine: usize) {
        const SUBMISSIONS: u64 = 6_000;
        /// Announcements a thread may make more at each cut and at each
        /// finish, so neither side runs dry and every moment has some. Those
        /// behind a cut are queued, and hold their stripes for a while.
        const PACE: [u64; 2] = [1, 14];
        let world = World::new(fine);
        let left = AtomicUsize::new(THREADS);
        let stop = AtomicBool::new(false);
        // Told once every thread is done: a panic would leave others waiting.
        let errors = Mutex::new(Vec::new());
        let check = |result: Result<(), String>| {
            if let Err(e) = result {
                stop.store(true, Ordering::Relaxed);
                errors.lock().unwrap().push(e);
            }
        };
        let mut number = 0;
        std::thread::scope(|s| {
            for t in 0..THREADS {
                let (world, left, stop) = (&world, &left, &stop);
                s.spawn(move || {
                    let mut x = 0x9E37_79B9_7F4A_7C15u64.wrapping_mul(t as u64 + 1);
                    let mut made = 0;
                    while !stop.load(Ordering::Relaxed) {
                        let moments = [&world.cut, &world.finished].map(|n| n.load(Ordering::Relaxed));
                        if made > PACE[0] * moments[0] + PACE[1] * moments[1] {
                            std::thread::yield_now();
                            continue;
                        }
                        made += 1;
                        let pause = next(&mut x).is_multiple_of(16);
                        let at = 1 + next(&mut x) % (STRIPES - 1);
                        let bound = at * WORDS;
                        if record(at) == Some(t) && next(&mut x).is_multiple_of(2) {
                            let words = bound - HALF..bound + HALF;
                            let value = world.title[words.start].load(Ordering::Relaxed) + 1;
                            for w in words.clone() {
                                world.title[w].store(value, Ordering::Release);
                            }
                            world.announce(t, words.start, 2 * HALF, pause);
                            for w in words {
                                world.stated[w].fetch_max(value, Ordering::AcqRel);
                            }
                            continue;
                        }
                        let (from, words) = if record(at).is_some() {
                            // Beside the record, in either of its stripes.
                            let most = NEAR - HALF;
                            let from = next(&mut x) % most;
                            let side = [bound - NEAR, bound + HALF][next(&mut x) % 2];
                            (side + from, 1 + next(&mut x) % (most - from))
                        } else if next(&mut x).is_multiple_of(3) {
                            // Bytes of this thread's, beside the others'.
                            (bound + t * (NEAR / THREADS), 1 + next(&mut x) % (NEAR / THREADS))
                        } else {
                            let from = bound - NEAR + next(&mut x) % (2 * NEAR - 1);
                            (from, 1 + next(&mut x) % (bound + NEAR - from))
                        };
                        let written = from + next(&mut x) % words;
                        let value = world.title[written].fetch_add(1, Ordering::AcqRel) + 1;
                        world.announce(t, from, words, pause);
                        world.stated[written].fetch_max(value, Ordering::AcqRel);
                    }
                    left.fetch_sub(1, Ordering::Release);
                });
            }
            let (queue, card) = mpsc::sync_channel::<Sent>(1);
            let (world, check) = (&world, &check);
            s.spawn(move || {
                let mut seen = world.card();
                for sent in card {
                    let ran = world.run(&sent, &mut seen);
                    if ran.is_err() {
                        world.finished.store(sent.number, Ordering::Release);
                    }
                    check(ran);
                }
            });
            let mut x = 0x2545_F491_4F6C_DD1Du64;
            loop {
                let last = left.load(Ordering::Acquire) == 0;
                number += 1;
                check(world.submit(number, &mut x, &queue));
                if last {
                    break;
                }
                if number == SUBMISSIONS {
                    stop.store(true, Ordering::Relaxed);
                }
                // Also with the card idle, where the next writes go in place.
                if next(&mut x).is_multiple_of(2) {
                    while world.finished.load(Ordering::Acquire) < number {
                        std::thread::yield_now();
                    }
                    for _ in 0..next(&mut x) % 4 {
                        std::thread::yield_now();
                    }
                }
            }
        });
        let errors = errors.into_inner().unwrap();
        assert!(errors.is_empty(), "{} failures, the first: {}", errors.len(), errors[0]);
        for w in hot() {
            let (card, title) = (world.card[w].load(Ordering::Relaxed), world.title[w].load(Ordering::Relaxed));
            assert_eq!(card, title, "word {w}");
        }
        // Every way was taken, with submissions going on.
        let counts: [u64; 3] = std::array::from_fn(|v| {
            world.marks.lanes.iter().map(|l| l.counts[2 * v].load(Ordering::Relaxed)).sum()
        });
        assert!(counts.iter().all(|&n| n > 1_000), "{counts:?} over {number} submissions");
        println!("in place, behind a copy, seen in flight: {counts:?} over {number} submissions");
    }
}
