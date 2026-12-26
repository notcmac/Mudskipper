//! Which title recordings share a host list (a carrier, `crate::host`'s
//! `carrying`), decided where their order is first known: when their submission
//! arrives ([`place`]).
//!
//! Ported 2026-12-22 from vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later,
//! efb4938), crates/larp-gpu/src/list/thin.rs (`mod carriers`, `Batch::place`,
//! `Order`, `Placing`, `Placed`, `close_as`, `pass_carrier`) and list.rs
//! (`reset_segment`, `close_segment`, `close_tail`, `carrier_goes_on`): 7e212c8,
//! 73c7d8b, 7ab2025, 7ffd323, c52887f, c859a81, 08a579b, 0fb3445 in their final
//! form. SPDX-License-Identifier: GPL-3.0-or-later.
//!
//! A recording no thread of ours has begun when its submission comes is *free*:
//! it goes behind the one before it in the submission, into the same list of
//! ours, as long as that one is free too or was translated before and left its
//! list open for it ([`Close::Tail`]). So that most are free, a recording of less
//! than a chunk is not handed to the threads when the title closes it but held
//! for its submission ([`Limits::small_words`]); a larger one starts as before,
//! while the title still records, and the wait for it stays short. A run of free
//! recordings is one job for one thread, the next run another's.
//!
//! Never placed with another: a recording a thread is at, one the submission
//! names twice (the host runs its list again), and one *alone* ([`Carry::alone`]):
//! with a wait for a memory value, a bottom-of-pipe write a queue may wait for or
//! a wait for earlier work ([`breaks`]), with an evaluate of Ray Reconstruction
//! kept for its submission, or with anything recorded outside the written-down
//! stream (`super::for_external`: an upscaler's evaluate, a ray tracing build).
//! Their host lists end fence groups, are held by the queue, are taken again, or
//! are left in a state of their own. One of those met only at translation (a slot
//! first named by a wait in between) parts the carrier there ([`goes_on`]).
//!
//! A group sent before the rest of its submission (`super::send`) ends at a list
//! with a wait for a memory value, and such a recording is always alone: no list
//! of the group is one a later recording goes on in. A list is named to the queue
//! only once every recording placed in it is translated
//! ([`send::Prefix::advance_placed`]).
//!
//! What is kept for the card's use of a list belongs to the list of ours it was
//! recorded on: its uploads, its draw state (dynamic descriptor slots, views,
//! copies) and its host list (resources, scratch memory, the allocator). All of
//! it leaves with that list at the submission (`crate::list::detach`) and is let
//! go of when the flight has landed, for all its recordings at once.
//!
//! A recording is placed by one submission ([`Carry::placer`]). Another that
//! names it meanwhile (the title submits a list again while the first submission
//! is still being translated) changes nothing of it and does not look at its list
//! of ours, which a thread may be translating into. It waits until the first is
//! through with the whole list the recording is in, then names that list as any
//! submission names a list taken before. So that such waits never form a ring,
//! submissions place one at a time and in the order they are finished in
//! ([`Turn`]), and a submission is through with its recordings only when the
//! queue has taken their lists ([`Placing`]), not when they are translated.

use std::sync::Weak;

use super::*;
use crate::amd_speed::submission::carrier_limit::{self as limit_stop, Stop as LimitStop, Stops as LimitStops};
use crate::amd_speed::submission::carrier_raise as limit_raise;
use crate::amd_speed::submission::fold_lists;

pub(super) fn on() -> bool {
    crate::host::carrying::on()
}

/// What is held for its submission, and how much one host list takes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Limits {
    /// `CMAC_CARRIER_SMALL_WORDS`: a recording of at most so many words when the
    /// title closes it, none of them handed over yet, is held for its submission.
    /// At most a chunk (a longer one was handed over at its first chunk); 0 holds
    /// none.
    small_words: usize,
    /// `CMAC_CARRIER_MAX_WORDS`: the words of title recordings one host list
    /// takes. A host list's command memory is its allocator's until that is
    /// reset: no list grows past what a large title list asks for.
    max_words: u64,
    /// `CMAC_CARRIER_MAX_SEGMENTS`: the title recordings one host list takes (1:
    /// each has its own).
    max_segments: u32,
    /// `CMAC_CARRIER_RUN_WORDS`: the words below which a run of free recordings
    /// is not shared out among several threads: each part is another host list.
    run_words: u64,
}

impl Limits {
    const DEFAULT: Limits = Limits { small_words: CHUNK, max_words: 8192, max_segments: 32, run_words: 1536 };

    /// The three limits p11-s3 raises, as its module keeps them.
    const fn raise_part(&self) -> limit_raise::Raise {
        limit_raise::Raise { max_words: self.max_words, max_segments: self.max_segments, run_words: self.run_words }
    }

    /// These, or p11-s3's raised ones where `raise` (off: these as they are).
    const fn raised(self, raise: bool) -> Self {
        let r = limit_raise::defaults(raise, self.raise_part());
        Limits { small_words: self.small_words, max_words: r.max_words, max_segments: r.max_segments, run_words: r.run_words }
    }

    /// The limits asked for, from the defaults, or from p11-s3's raised ones where `raise`
    /// (`CMAC_AMD_CARRIER_LIMITS` on an AMD card only). A limit set by its own variable keeps
    /// that value either way.
    fn from_with(asked: impl Fn(&str) -> Option<String>, raise: bool) -> Self {
        let number = |name: &str| asked(name).and_then(|v| v.trim().parse::<u64>().ok());
        let d = Self::DEFAULT.raised(raise);
        Limits {
            small_words: number("CMAC_CARRIER_SMALL_WORDS").map_or(d.small_words, |n| n.min(CHUNK as u64) as usize),
            max_words: number("CMAC_CARRIER_MAX_WORDS").map_or(d.max_words, |n| n.clamp(CHUNK as u64, 1 << 20)),
            max_segments: number("CMAC_CARRIER_MAX_SEGMENTS").map_or(d.max_segments, |n| n.clamp(1, 1024) as u32),
            run_words: number("CMAC_CARRIER_RUN_WORDS").map_or(d.run_words, |n| n.max(1)),
        }
    }
}

fn limits() -> &'static Limits {
    static LIMITS: OnceLock<Limits> = OnceLock::new();
    LIMITS.get_or_init(|| {
        // p11-s3 (`CMAC_AMD_CARRIER_LIMITS`, AMD 0x1002 only, read only with carriers on): off,
        // as on every other card, the limits are the defaults as before.
        let raise = on() && limit_raise::on();
        let limits = Limits::from_with(|name| std::env::var(name).ok(), raise);
        limit_raise::note(raise, limits.raise_part(), Limits::DEFAULT.raise_part(), |name| {
            std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok()).is_some()
        });
        if on() {
            tracing::info!(
                small_words = limits.small_words,
                max_words = limits.max_words,
                max_segments = limits.max_segments,
                run_words = limits.run_words,
                "carriers: recordings of up to small_words are held for their submission; a host list takes up to \
                 max_segments of them and max_words (CMAC_CARRIER_SMALL_WORDS, CMAC_CARRIER_MAX_WORDS, \
                 CMAC_CARRIER_MAX_SEGMENTS, CMAC_CARRIER_RUN_WORDS)"
            );
        }
        limits
    })
}

/// Why the submission placed now goes the old way, a host list for each
/// recording: what can come and go while the title runs.
fn refused_now() -> Option<&'static str> {
    if !deferring() {
        Some("the title's own threads translate its lists now")
    } else if send::LIVE_WORKERS.load(Acquire) == 0 {
        Some("no thread of ours translates lists")
    } else if crate::pix::capturing() {
        Some("a PIX capture looks at each title list")
    } else {
        None
    }
}

const HELD: usize = 0;
const JOINED: usize = 1;
const TAILS: usize = 2;
const PARTED: usize = 3;
const UNUSED: usize = 4;
/// Since the last asking: recordings held for their submission, those placed
/// behind another in its list, those of them behind one translated before, those
/// parted from their carrier at translation, and lists left open that nothing
/// followed in.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

fn count(which: usize, n: u64) {
    COUNTS[which].fetch_add(n, Relaxed);
}

pub(in crate::list) fn counts() -> [u64; 5] {
    COUNTS.each_ref().map(|c| c.swap(0, Relaxed))
}

/// What a recording keeps for all this ([`Recording::carry`]).
#[derive(Default)]
pub(super) struct Carry {
    /// Its words, all told, handed over so far.
    handed_words: AtomicU64,
    /// The words of the recordings chained behind it (none but at the head of a
    /// run: one thread takes the whole of it).
    chain_words: AtomicU64,
    /// It shares its list of ours with no other ([`Carry::alone`]).
    solo: AtomicBool,
    /// Its submission has come.
    planned: AtomicBool,
    /// Another recording follows in its list.
    continues: AtomicBool,
    /// It was translated into the list of a recording before it.
    appended: AtomicBool,
    /// The number of the submission that placed it and is not through with it
    /// (0: none).
    placer: AtomicU64,
}

impl Carry {
    pub(super) fn handed(&self, words: usize) {
        self.handed_words.fetch_add(words as u64, Relaxed);
    }

    pub(super) fn chain_words(&self) -> u64 {
        self.chain_words.load(Relaxed)
    }

    /// The recording goes into a list of ours of its own.
    pub(super) fn alone(&self) {
        self.solo.store(true, Relaxed);
    }
}

/// Whom a recording is chained to, under its lock ([`Inner::links`]).
#[derive(Default)]
pub(super) struct Links {
    /// Closed with all its words here and no thread told: whoever needs it first
    /// takes it ([`Front::hold`]).
    held: bool,
    /// The recording that follows it in its list, for the same thread.
    next: Option<Arc<Recording>>,
    /// The recording before it in its run.
    before: Weak<Recording>,
    /// The recording whose list of ours it is in, which owns that list. Kept as
    /// long as this one: a later submission may name the list by this recording.
    carrier: Option<Arc<Recording>>,
    /// The last recording placed in its list.
    group_last: Weak<Recording>,
}

impl Links {
    /// The recording that follows, and the one whose list both are in (none: the
    /// asked one's).
    pub(super) fn take_next(&mut self) -> Option<(Arc<Recording>, Option<Arc<Recording>>)> {
        self.next.take().map(|next| (next, self.carrier.clone()))
    }
}

/// Whether a call written down keeps its recording out of a carrier: a wait for a
/// memory value (the list is cut there and the queue holds what follows), a wait
/// for earlier work (a submission that names the list again runs the wait again),
/// and a bottom-of-pipe write of a value that a wait has named (its host list ends
/// there, with a fence signal behind it). The clocks and the values no queue waits
/// for count when their flight has run and end nothing.
#[inline]
pub(super) fn breaks(op: u64, args: &[u64]) -> bool {
    breaks_if(op, args, waited)
}

#[inline]
fn breaks_if(op: u64, args: &[u64], waited: impl FnOnce(u64, usize) -> bool) -> bool {
    const CLOCKS: std::ops::RangeInclusive<u64> = 1..=2;
    if op == Plain::WAIT_VALUE as u64 || op == Plain::WAIT_VALUE64 as u64 || op == Plain::SYNC_WAIT as u64 {
        true
    } else if op == Plain::WRITE32 as u64 {
        waited(args[0], 4)
    } else if op == Plain::WRITE64 as u64 {
        // (address, value, flush, flags)
        !CLOCKS.contains(&(args[3] & 0xffff_ffff)) && waited(args[0], 8)
    } else {
        false
    }
}

/// [`breaks_if`]'s `waited`, as `crate::list::write_value` asks it at translation.
/// Asked only where recordings are placed: without carriers a value write takes no
/// lock at the title's call, as before.
#[cold]
fn waited(address: u64, bytes: usize) -> bool {
    address != 0 && on() && crate::host::late() && crate::list::waited(address, bytes)
}

impl Front {
    /// At the title's close, `CLOSE` written down: whether the recording is small
    /// enough to be kept whole for its submission, which places it, and is now. As
    /// a hand-over, with no thread told ([`Front::hand_over`]).
    pub(super) fn hold(&mut self) -> bool {
        if !on() || !deferring() || self.deferred_rr || self.words.is_empty() || self.words.len() > limits().small_words {
            return false;
        }
        let Some(recording) = &self.recording else { return false };
        // (Handed over at a chunk, at a surface of Beer RR's, or for a call made
        // outside the stream: a thread may be at it.)
        if recording.handed.load(Acquire) != 0 {
            return false;
        }
        let words = std::mem::replace(&mut self.words, take_word_buf());
        recording.watch.identify(recording.kind, &words);
        recording.carry.handed(words.len());
        let mut inner = held(&recording.inner);
        if demand::enabled() {
            recording.pending_words.fetch_add(words.len() as u64, Relaxed);
        }
        inner.chunks.push_back(words);
        move_pins(&mut self.refs, &mut inner.refs, self.pins.as_deref_mut());
        inner.links.held = true;
        recording.handed.fetch_add(1, Release);
        drop(inner);
        count(HELD, 1);
        true
    }
}

/// How a recording's `CLOSE` ends its list of ours ([`Recording::close_as`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Close {
    /// The list is closed, as the title's close did (`crate::list::close`).
    Whole,
    /// Another recording follows in the list, which stays open.
    Segment,
    /// The recording's submission has not come: the list may stay open for the
    /// recordings after it there.
    Tail,
}

impl Recording {
    /// Takes it if it is held for its submission ([`Front::hold`]): no thread has
    /// it, and the first to need it translates it whole.
    pub(super) fn claim_held(&self) -> bool {
        if !on() {
            return false;
        }
        let mut inner = held(&self.inner);
        let was = std::mem::take(&mut inner.links.held);
        inner.scheduled |= was;
        was
    }

    /// For a thread that waits for a recording placed behind others: if the run
    /// it is in is queued with no thread at it, translates the run here. Whether
    /// it did.
    pub(super) fn run_before(&self) -> bool {
        if !on() {
            return false;
        }
        let mut at = held(&self.inner).links.before.upgrade();
        while let Some(rec) = at {
            if rec.done() {
                // The thread that was at it goes on with the one behind it.
                return false;
            }
            if rec.claim() {
                rec.run_guarded();
                return true;
            }
            at = held(&rec.inner).links.before.upgrade();
        }
        false
    }

    /// Whether every recording placed in its list of ours is translated: the list
    /// is whole, and no thread translates into it.
    fn group_done(&self) -> bool {
        let last = held(&self.inner).links.group_last.upgrade();
        last.is_none_or(|last| last.done())
    }

    /// Waits until [`Recording::group_done`] (the recording itself is done).
    pub(super) fn wait_group(&self) {
        if on() {
            let last = held(&self.inner).links.group_last.upgrade();
            if let Some(last) = last {
                last.wait(true);
            }
        }
    }

    /// The submission numbered `placer` is through with it: another may place it.
    /// Tells who waits for that ([`Placed::waits`]).
    fn release_placement(&self, placer: u64) {
        // (With the lock a waiter checks under before it sleeps.)
        let inner = held(&self.inner);
        let released = self.carry.placer.compare_exchange(placer, 0, AcqRel, Acquire).is_ok();
        let wake = released && self.waiters.load(Acquire) != 0;
        drop(inner);
        if wake {
            self.moved.notify_all();
        }
    }

    /// The list of ours of the recording it was placed behind, for it to go on in;
    /// none: it opens one of its own.
    pub(super) fn carried_back(&self, inner: &Inner) -> Option<usize> {
        let head = inner.links.carrier.as_ref()?;
        self.carry.appended.store(true, Release);
        Some(head.back() as usize)
    }

    fn close_as(&self) -> Close {
        let carry = &self.carry;
        if carry.continues.load(Acquire) {
            Close::Segment
        } else if !on()
            || !deferring()
            || carry.planned.load(Acquire)
            || carry.solo.load(Relaxed)
            || self.abandoned.load(Relaxed)
        {
            Close::Whole
        } else if limits().max_segments < 2 || carry.handed_words.load(Relaxed) >= limits().max_words {
            // p11-s3 counter: no list left open for the next submission, at a limit (AMD only).
            limit_stop::closed_whole_at_limit();
            Close::Whole
        } else {
            Close::Tail
        }
    }

    /// Its stream's `RESET` on its list of ours, if it goes on behind another
    /// recording there: whether it does.
    pub(super) fn reset_carried(&self, back: This, pipeline: This) -> bool {
        let carried = self.carry.appended.load(Acquire);
        if carried {
            reset_segment(back, pipeline);
        }
        carried
    }

    /// Its stream's `CLOSE` on its list of ours, if that is not to be closed as
    /// ever: whether it was seen to here.
    pub(super) fn close_carried(&self, back: This) -> bool {
        match self.close_as() {
            Close::Whole => return false,
            Close::Segment => close_segment(back),
            Close::Tail => close_tail(back),
        }
        true
    }

    /// This recording ended in `back` with that list left open, and `next` follows
    /// it there. If the list is still a carrier (nothing in the recording cut it or
    /// ended it at a write, which the placing did not see: a slot a wait named only
    /// since), `next` takes it. Else it is closed here, as the recording's own, and
    /// `next` opens another. `head`: the recording whose list it is (none: this
    /// one's).
    pub(super) fn pass_carrier(self: &Arc<Self>, next: &Arc<Recording>, head: Option<Arc<Recording>>, back: This) {
        if goes_on(back) {
            held(&next.inner).links.carrier = Some(head.unwrap_or_else(|| self.clone()));
        } else {
            crate::list::close(back);
            count(PARTED, 1);
        }
    }
}

/// At the end of a recording's life: the blocks its words name, if it was held for
/// a submission that never came (no thread took them), and its list of ours, if
/// that was left open for recordings that never came.
pub(super) fn let_go(inner: &mut Inner) {
    if inner.links.held {
        for chunk in &inner.chunks {
            let mut i = 0;
            while i < chunk.len() {
                let (op, len) = (chunk[i] & 0xffff, (chunk[i] >> 16) as usize);
                if op == UPLOAD {
                    // SAFETY: made by `allocate_upload`, named once, and translated by no thread.
                    drop(unsafe { Box::from_raw(chunk[i + 1] as *mut Upload) });
                }
                i += 1 + len;
            }
        }
    }
    if inner.back != 0 && inner.closed {
        close_left_open(inner.back as This);
    }
}

// The list of ours.

/// The one translator's hold of a list of ours, or a submission's of one that is
/// translated to its end.
///
/// # Safety
/// `this` is a list of ours, and no thread records into it but the caller.
unsafe fn ours<'a>(this: This) -> &'a mut List {
    // SAFETY: the caller's.
    unsafe { &mut *this.cast_mut().cast::<List>() }
}

/// Whether the recordings are in one host list no submission has taken, with no
/// wait for a memory value before or in it, no part ended at a bottom-of-pipe
/// write and no wait for earlier work: what another title recording may follow in.
/// A list cut into parts, held at a wait or run again by a repeat is the queue's to
/// order, list by list.
fn whole(list: &List) -> bool {
    !list.taken.load(Relaxed) && list.earlier.is_empty() && list.gate.is_empty() && list.syncs.load(Relaxed) == 0
}

/// `crate::list::reset` of the list of ours `this` for a title recording that
/// follows another one in the same open host list: the host list is not reset and
/// keeps what it holds, the title's state is as after its reset
/// (`crate::draw::State::begin_segment`). The upload blocks of the recordings
/// before stay with the list, and so does what frame generation noted for it: its
/// commands name them.
fn reset_segment(this: This, pipeline: This) {
    let _zone = cmac_tracy::zone!("list: reset");
    // SAFETY: the one translator of the carrier, between two recordings.
    let list = unsafe { ours(this) };
    debug_assert!(whole(list));
    list.open_events.get_mut().unwrap_or_else(|e| e.into_inner()).clear();
    if let Some(host) = list.host.as_ref() {
        crate::descriptor::host::clear_list_memo(std::ptr::from_ref(host) as usize);
        host.begin_segment();
        crate::cardzones::own(host, crate::cardzones::START);
        list.state.get_mut().unwrap_or_else(|e| e.into_inner()).begin_segment(host, pipeline);
    }
}

/// `crate::list::close` of the list of ours `this` where another title recording
/// follows in the same host list, which stays open.
fn close_segment(this: This) {
    let _zone = cmac_tracy::zone!("list: close");
    // SAFETY: the one translator of the carrier, at a recording's end.
    let list = unsafe { ours(this) };
    if let Some(host) = list.host.as_ref() {
        crate::descriptor::host::clear_list_memo(std::ptr::from_ref(host) as usize);
        crate::list::settle(list);
        host.end_segment();
    }
}

/// `crate::list::close` of the list of ours `this` for a recording translated
/// before its submission came: its host list may stay open for the recordings that
/// follow it there.
fn close_tail(this: This) {
    let _zone = cmac_tracy::zone!("list: close");
    // SAFETY: the one translator of the recording, at its end.
    let list = unsafe { ours(this) };
    if let Some(host) = list.host.as_ref() {
        crate::descriptor::host::clear_list_memo(std::ptr::from_ref(host) as usize);
        crate::list::settle(list);
        host.close_tail(whole(list));
    }
}

/// Whether the recording just ended in the list of ours `this`
/// ([`close_segment`]) left it as a carrier is: one open host list, with no part
/// cut off and no wait.
fn goes_on(this: This) -> bool {
    // SAFETY: the one translator of the carrier, between two recordings.
    let list = unsafe { ours(this) };
    whole(list) && list.host.as_ref().is_some_and(|host| host.carries_on())
}

/// Whether the list of ours `this`, translated to its end, was left open for the
/// recordings after it and may take one.
fn tail_open(this: This) -> bool {
    // SAFETY: a list of ours no thread translates into; the submission that placed it looks.
    let list = unsafe { &*this.cast::<List>() };
    whole(list) && list.host.as_ref().is_some_and(|host| host.tail_open())
}

/// Takes the open end of the list of ours `this` for the recording that follows it
/// in its submission. False, with nothing done, if it cannot be had any more.
fn claim_tail(this: This) -> bool {
    // SAFETY: as [`tail_open`].
    let list = unsafe { &*this.cast::<List>() };
    whole(list) && list.host.as_ref().is_some_and(|host| host.claim_tail())
}

/// Closes the host list of the list of ours `this` if it was left open. Whether it
/// was.
fn close_left_open(this: This) -> bool {
    // SAFETY: as [`tail_open`].
    let list = unsafe { &*this.cast::<List>() };
    list.host.as_ref().is_some_and(|host| host.close_left_open())
}

// Placing.

/// A slot of a submission, as the placing sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Slot {
    /// It names a list by itself: one recorded directly, a recording a thread of
    /// ours is at or has finished and closed, one named twice, one that is alone.
    Alone,
    /// A recording that holds nothing: no list of ours, and it parts nothing.
    Empty,
    /// A recording translated before, its list of `kind` left open with `words` in
    /// it.
    Tail { words: u64, kind: u32 },
    /// A recording of `words`, for a list of `kind`, that no thread has begun.
    Free { words: u64, kind: u32 },
}

/// Free recordings that go into one host list, in the submission's order: the
/// slots of them, and the slot of the open list they go on in (none: the first of
/// them opens one).
#[derive(Debug, PartialEq)]
struct Run {
    onto: Option<usize>,
    slots: Vec<usize>,
}

/// Places the free recordings of a submission. Each is in one run, the runs and
/// the slots of each in the submission's order, and a run's slots have only empty
/// ones between them. `parts`: the threads that may each take a run. `stops`: where
/// to say why each free one went or did not go behind another (the p11-s3 counter,
/// `CMAC_AMD_W0_COUNTERS` on AMD only; none: nothing is looked at for it).
fn plan(slots: &[Slot], limits: &Limits, parts: u64, stops: Option<&mut LimitStops>) -> Vec<Run> {
    // p11-s4 (`CMAC_AMD_FOLD_BARRIER_LISTS`, AMD 0x1002 only): off, as on every other card, the
    // placing is as before.
    plan_with(slots, limits, parts, stops, fold_lists::on())
}

/// [`plan`], with p11-s4's fold (`fold`): a free recording of at most
/// [`fold_lists::TINY_WORDS`] that only the threads' share would part from the run before it goes
/// behind that run instead. The kind, `max_words` and `max_segments` still bind, and the order of
/// the recordings is the submission's either way.
fn plan_with(slots: &[Slot], limits: &Limits, parts: u64, mut stops: Option<&mut LimitStops>, fold: bool) -> Vec<Run> {
    let free: u64 = slots.iter().map(|s| if let Slot::Free { words, .. } = s { *words } else { 0 }).sum();
    // The words one thread translates into a list before the next recording begins
    // another, for another thread.
    let share = free / parts.max(1);
    let target = share.max(limits.run_words).min(limits.max_words);
    let mut runs: Vec<Run> = Vec::new();
    // The run being filled: its kind, the words it translates, and the words and
    // recordings of its host list.
    let mut open: Option<(u32, u64, u64, u32)> = None;
    // The open list just before: its slot, kind and words.
    let mut tail: Option<(usize, u32, u64)> = None;
    for (i, slot) in slots.iter().enumerate() {
        match *slot {
            Slot::Empty => {}
            Slot::Alone => (open, tail) = (None, None),
            Slot::Tail { words, kind } => (open, tail) = (None, Some((i, kind, words))),
            Slot::Free { words, kind } => {
                let tail = tail.take();
                if let Some((run_kind, run_words, list_words, list_segments)) = &mut open
                    && *run_kind == kind
                    && (*run_words + words <= target || fold_lists::joins(fold, words))
                    && *list_words + words <= limits.max_words
                    && *list_segments < limits.max_segments
                {
                    if *run_words + words > target {
                        // (p11-s4: only the fold took it.)
                        fold_lists::folded();
                    }
                    *run_words += words;
                    *list_words += words;
                    *list_segments += 1;
                    runs.last_mut().expect("an open run").slots.push(i);
                    if let Some(stops) = stops.as_deref_mut() {
                        stops.note(LimitStop::Folded);
                    }
                    continue;
                }
                let onto = tail.filter(|&(_, tail_kind, tail_words)| {
                    tail_kind == kind && tail_words + words <= limits.max_words && limits.max_segments > 1
                });
                if let Some(stops) = stops.as_deref_mut() {
                    stops.note(match (&open, tail) {
                        (Some((run_kind, run_words, list_words, list_segments)), _) => limit_stop::why_not_run(
                            *run_kind == kind,
                            *run_words,
                            *list_words,
                            *list_segments,
                            words,
                            target,
                            limits.max_words,
                            limits.max_segments,
                            limits.run_words,
                            share,
                        ),
                        (None, Some((_, tail_kind, tail_words))) => limit_stop::why_not_tail(
                            tail_kind == kind,
                            tail_words,
                            words,
                            limits.max_words,
                            limits.max_segments,
                        ),
                        (None, None) => LimitStop::First,
                    });
                }
                let (list_words, list_segments) = onto.map_or((words, 1), |(_, _, tail_words)| (tail_words + words, 2));
                open = Some((kind, words, list_words, list_segments));
                runs.push(Run { onto: onto.map(|(slot, ..)| slot), slots: vec![i] });
            }
        }
    }
    runs
}

/// One submission places its recordings at a time ([`Turn`]).
static PLACING: Mutex<()> = Mutex::new(());

thread_local! {
    /// This thread has the turn: what it calls meanwhile takes none.
    static HAS_TURN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The turn to place a submission's recordings, and with it the submission's place
/// among the others.
///
/// A submission may have to wait for one that placed a recording of its first
/// ([`Placed::waits`]). Two that took a recording each of the other's would wait
/// for each other for good, and so would one that is finished ahead of the one it
/// waits for. So a submission takes all of its recordings in one turn (whoever is
/// second finds them all taken, and waits only for a submission placed before it),
/// and where submissions are finished one after the other on another thread
/// (`crate::submitahead`'s line) the turn is kept until the submission is in that
/// line: the line's order is the order of the turns. Where the submitting thread
/// finishes it itself, the turn ends with the placing.
///
/// Nothing is held without carriers (nothing is placed).
pub(crate) struct Turn(Option<std::sync::MutexGuard<'static, ()>>);

/// The next turn ([`Turn`]).
pub(crate) fn turn() -> Turn {
    if !on() || HAS_TURN.get() {
        return Turn(None);
    }
    let guard = held(&PLACING);
    HAS_TURN.set(true);
    Turn(Some(guard))
}

impl Drop for Turn {
    fn drop(&mut self) {
        if self.0.is_some() {
            HAS_TURN.set(false);
        }
    }
}

/// A submission's hold on the recordings it placed ([`Carry::placer`]). Whoever
/// submits keeps it until the queue has taken the recordings' lists of ours, and
/// lets go only then: translated is not taken.
pub(crate) struct Placing(pub(super) Batch);

impl Placing {
    /// Lets go before the lists are taken, for a caller that must first wait for
    /// the submissions ahead of it (which may name these lists themselves, and
    /// would wait for this hold): no list of ours is left open behind it.
    pub(crate) fn release_closed(self) {
        if self.0.placed.placer != 0 {
            self.0.placed.seal_all(&self.0.slots, self.0.slots.len());
        }
    }
}

/// What [`place`] made of a submission's slots.
#[derive(Default)]
pub(super) struct Placed {
    /// Something was placed. Else every recording is in a list of its own, nothing
    /// below holds anything and none of it is looked at.
    on: bool,
    /// The submission's number as the one that places its recordings
    /// ([`Carry::placer`]; 0: it places none, or is through with them).
    placer: u64,
    /// By slot: its recording was placed behind another one, in that one's list of
    /// ours (which it took, unless the carrier was parted before it:
    /// [`Carry::appended`]).
    follows: Vec<bool>,
    /// Recordings translated before whose lists were left open and that nothing
    /// follows in: closed before the queue has them.
    seal: Vec<Arc<Recording>>,
    /// The words of the recordings no thread had begun.
    free_words: u64,
    /// Slots whose recording is another submission's to place, with that one's
    /// number, or is in a list an earlier one left unfinished ([`NOBODY`]): not
    /// named, and its list not looked at, until it is [`settled`].
    waits: Vec<(usize, u64)>,
}

/// In [`Placed::waits`]: no submission is waited for, only the list.
const NOBODY: u64 = u64::MAX;

/// The numbers of the submissions that place recordings.
static PLACERS: AtomicU64 = AtomicU64::new(1);

/// Whether the submission numbered `placer` is through with `rec` and the list of
/// ours it is in is whole: translated to its last recording, with no thread at it.
/// Only then may another submission name or look at that list.
fn settled(rec: &Recording, placer: u64) -> bool {
    rec.carry.placer.load(Acquire) != placer && rec.done() && rec.group_done()
}

/// [`settled`] with `rec`'s lock held, so that a submission that lets go of it
/// meanwhile tells the caller ([`Recording::release_placement`]).
fn settled_unlocked(rec: &Recording, inner: &Inner, placer: u64) -> bool {
    rec.carry.placer.load(Acquire) != placer
        && rec.done()
        && inner.links.group_last.upgrade().is_none_or(|last| last.done())
}

/// Closes the list of ours of `rec` if it was left open for recordings after it and
/// none came. Only `rec`'s own list: one that a recording before it owns is that one's
/// to close.
fn seal(rec: &Recording) {
    let own = held(&rec.inner).back;
    if own != 0 && close_left_open(own as This) {
        count(UNUSED, 1);
    }
}

impl Placed {
    /// The submission is through with its recordings: its lists were taken by the
    /// queue, or it was let go of.
    pub(super) fn release(&mut self, slots: &[Option<Arc<Recording>>]) {
        let through = std::mem::take(&mut self.placer);
        if through != 0 {
            for rec in slots.iter().flatten() {
                rec.release_placement(through);
            }
        }
    }

    fn follows(&self, slot: usize) -> bool {
        self.follows.get(slot).is_some_and(|&follows| follows)
    }

    /// Whether the recording at `slot` is still waited for ([`Self::waits`]).
    fn waits_at(&self, slot: usize) -> bool {
        self.waits.iter().any(|&(waited, _)| waited == slot)
    }

    /// Whether a recording of the submission is still another one's to finish.
    pub(super) fn waiting(&self) -> bool {
        !self.waits.is_empty()
    }

    /// Lets go of the slots whose recordings are [`settled`].
    pub(super) fn settle(&mut self, slots: &[Option<Arc<Recording>>]) {
        if !self.waits.is_empty() {
            self.waits.retain(|&(slot, placer)| slots[slot].as_ref().is_some_and(|rec| !settled(rec, placer)));
        }
    }

    /// Whether the submission stands at a slot that is translated and waits for the
    /// rest of its list, or for another submission: not for itself, so it is not
    /// what a thread sleeps on.
    pub(super) fn stands_at_done(&self, slots: &[Option<Arc<Recording>>], next: usize) -> bool {
        self.on && slots.get(next).and_then(Option::as_ref).is_some_and(|rec| rec.done())
    }

    /// The recordings that came held, less than a chunk between them, are
    /// translated by the submitting thread, sooner than a thread of ours wakes for
    /// them: the queued one of them.
    pub(super) fn few_words(&self, pending: &[Arc<Recording>]) -> Option<Arc<Recording>> {
        if !(1..=CHUNK as u64).contains(&self.free_words) {
            return None;
        }
        send::claim_pending(&mut held(&READY).queue, pending, false, 0, 0)
    }

    /// Closes one list left open that nothing follows in, while the threads
    /// translate, in place of a wait. Whether there was one.
    pub(super) fn seal_one(&mut self) -> bool {
        let Some(rec) = self.seal.pop() else { return false };
        seal(&rec);
        true
    }

    /// Before the lists of `slots` go to the queue, those before slot `to`: none of
    /// them goes open. Those left open for recordings that did not come, and any
    /// a thread left open as the submission arrived.
    /// (Only the recordings it placed: another's are another's to close, and its
    /// queue may be taking their lists now.)
    pub(super) fn seal_all(&self, slots: &[Option<Arc<Recording>>], to: usize) {
        if !self.on {
            return;
        }
        for rec in slots[..to].iter().flatten() {
            if rec.carry.placer.load(Acquire) == self.placer {
                seal(rec);
            }
        }
    }

    /// All of the submission's own are translated and what is left is another
    /// submission's to finish: sleeps until that one lets go, or for a moment.
    pub(super) fn wait_for_others(&self, slots: &[Option<Arc<Recording>>]) {
        if let Some(&(slot, placer)) = self.waits.first()
            && let Some(rec) = &slots[slot]
        {
            let inner = held(&rec.inner);
            if !settled_unlocked(rec, &inner, placer) {
                rec.wait_for_change(inner, true, 2);
            }
        }
    }
}

impl send::Prefix {
    /// [`send::Prefix::advance`] for a submission whose recordings were placed: a
    /// list several share is named once, by its first, and only when every
    /// recording placed in it is translated (it is whole, and closed, only then)
    /// and the submission that placed it is through.
    pub(super) fn advance_placed(
        &mut self,
        slots: &[Option<Arc<Recording>>],
        placed: &Placed,
        out: &mut [This],
        check_cut: bool,
    ) -> bool {
        if !placed.on {
            return self.advance(slots, out, check_cut);
        }
        while self.next < slots.len() {
            let list = match &slots[self.next] {
                None => out[self.next],
                Some(rec) => {
                    if !rec.done() {
                        return check_cut && rec.cut.load(Acquire);
                    }
                    if placed.follows(self.next) && rec.carry.appended.load(Acquire) {
                        self.next += 1;
                        continue;
                    }
                    if placed.waits_at(self.next) || !rec.group_done() {
                        return false;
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

/// Places the recordings of a submission, closed and in its order, that no thread
/// has begun: those held for it and those still queued. Each run of them is
/// chained, its first queued for one thread, and goes into one list of ours: that
/// of the recording just before the run if it was translated before and left its
/// list open, else one the run's first opens.
///
/// The submission places only the recordings it is the first to name: one another
/// submission placed and is not through with is left exactly as it is, its list of
/// ours not looked at, and waited for ([`Placed::waits`]). It takes them all in its
/// turn ([`Turn`]): no other submission takes one in between.
pub(super) fn place(slots: &[Option<Arc<Recording>>]) -> Placed {
    if !on() {
        return Placed::default();
    }
    let _turn = turn();
    let mut limits = *limits();
    let refused = refused_now();
    if let Some(why) = refused {
        // A list for each recording: what was held is queued by itself, and a list
        // left open is closed.
        limits.max_segments = 1;
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::info!("carriers: a submission goes with a host list for each title recording: {why} (said once)")
        });
    }
    // (This thread too.)
    let parts = send::LIVE_WORKERS.load(Acquire) as u64 + 1;
    // p11-s3 counter (AMD only, `CMAC_AMD_W0_COUNTERS`): none off, and the placing is as before.
    let mut stops = LimitStops::if_on(refused.is_some());
    let (placed, firsts) =
        place_in(slots, PLACERS.fetch_add(1, Relaxed), &limits, parts, &READY, tail_open, claim_tail, stops.as_mut());
    if let Some(stops) = stops {
        stops.commit(limits.max_words, limits.max_segments, limits.run_words);
    }
    enqueue(firsts);
    placed
}

/// [`place`], without the queueing: what it made of the slots, and the recordings
/// to queue, each with those chained behind it. `stops`: [`plan`]'s.
#[allow(clippy::too_many_arguments)]
fn place_in(
    slots: &[Option<Arc<Recording>>],
    placer: u64,
    limits: &Limits,
    parts: u64,
    queue: &Mutex<early::Ready>,
    tail_open: impl Fn(This) -> bool,
    claim_tail: impl Fn(This) -> bool,
    stops: Option<&mut LimitStops>,
) -> (Placed, Vec<Arc<Recording>>) {
    let key = |rec: &Arc<Recording>| Arc::as_ptr(rec) as usize;
    let mut placed = Placed { on: true, placer, follows: vec![false; slots.len()], ..Placed::default() };
    // This submission's to place, and how often it names each: one named twice is
    // run twice.
    let mut named = crate::host::FastMap::<usize, u32>::default();
    for (slot, rec) in slots.iter().enumerate() {
        let Some(rec) = rec else { continue };
        match rec.carry.placer.compare_exchange(0, placer, AcqRel, Acquire) {
            Ok(_) => {
                // The submission has come: a recording still being translated
                // closes its list, with no recording to wait for behind it.
                rec.carry.planned.store(true, Release);
                named.insert(key(rec), 1);
            }
            Err(mine) if mine == placer => *named.entry(key(rec)).or_default() += 1,
            // Another submission's, until that one is through.
            Err(other) => placed.waits.push((slot, other)),
        }
    }
    // Those queued and not begun are taken back from the threads.
    let mut queued = crate::host::FastSet::<usize>::default();
    held(queue).queue.retain(|rec| {
        let mine = named.contains_key(&key(rec)) && !rec.done();
        if mine {
            queued.insert(key(rec));
        }
        !mine
    });
    // Taken, and to be translated each by itself.
    let mut alone: Vec<Arc<Recording>> = Vec::new();
    let mut kinds = Vec::with_capacity(slots.len());
    for (slot, rec) in slots.iter().enumerate() {
        let Some(rec) = rec else {
            kinds.push(Slot::Alone);
            continue;
        };
        let Some(&times) = named.get(&key(rec)) else {
            kinds.push(Slot::Alone);
            continue;
        };
        let solo = times > 1 || rec.carry.solo.load(Relaxed);
        let words = rec.carry.handed_words.load(Relaxed);
        if rec.done() {
            let back = rec.back();
            kinds.push(if back.is_null() {
                Slot::Empty
            } else if !rec.group_done() {
                // In a list whose submission let go of it unfinished: a thread may
                // still be at that list.
                placed.waits.push((slot, NOBODY));
                Slot::Alone
            } else if !solo && held(&rec.inner).back != 0 && tail_open(back) {
                Slot::Tail { words, kind: rec.kind }
            } else {
                Slot::Alone
            });
            continue;
        }
        let (taken, fresh) = {
            let mut inner = held(&rec.inner);
            let was_held = std::mem::take(&mut inner.links.held);
            inner.scheduled |= was_held;
            // Not begun: no list of ours yet, nothing translated.
            let fresh = inner.back == 0 && inner.kept.is_empty() && rec.translated.load(Acquire) == 0;
            (was_held || queued.remove(&key(rec)), fresh)
        };
        kinds.push(if !taken {
            // A thread of ours is at it (or this is its second naming).
            Slot::Alone
        } else if solo || !fresh || rec.abandoned.load(Relaxed) {
            alone.push(rec.clone());
            Slot::Alone
        } else {
            Slot::Free { words, kind: rec.kind }
        });
    }
    let mut firsts = Vec::new();
    let mut followed = crate::host::FastSet::<usize>::default();
    for run in plan(&kinds, limits, parts, stops) {
        let recs: Vec<&Arc<Recording>> = run.slots.iter().filter_map(|&i| slots[i].as_ref()).collect();
        let Some(&last) = recs.last() else { continue };
        // The open list before the run, if it is still to be had.
        let onto = run.onto.filter(|&tail| slots[tail].as_ref().is_some_and(|head| claim_tail(head.back())));
        let head = onto.and_then(|tail| slots[tail].as_ref());
        if let Some(head) = head {
            // Its list is open again until the run's last is translated.
            held(&head.inner).links.group_last = Arc::downgrade(last);
        }
        let mut after: u64 = recs.iter().map(|rec| rec.carry.handed_words.load(Relaxed)).sum();
        placed.free_words += after;
        for (j, rec) in recs.iter().enumerate() {
            after -= rec.carry.handed_words.load(Relaxed);
            rec.carry.chain_words.store(after, Relaxed);
            rec.carry.continues.store(j + 1 < recs.len(), Release);
            let mut inner = held(&rec.inner);
            inner.links.next = recs.get(j + 1).map(|&next| next.clone());
            inner.links.group_last = Arc::downgrade(last);
            if j == 0 {
                inner.links.carrier = head.cloned();
            } else {
                inner.links.before = Arc::downgrade(recs[j - 1]);
            }
        }
        for (j, &slot) in run.slots.iter().enumerate() {
            placed.follows[slot] = j != 0 || onto.is_some();
        }
        if let Some(tail) = onto {
            followed.insert(tail);
            count(TAILS, 1);
        }
        count(JOINED, (recs.len() - usize::from(onto.is_none())) as u64);
        firsts.push(recs[0].clone());
    }
    for (slot, kind) in kinds.iter().enumerate() {
        if matches!(kind, Slot::Tail { .. }) && !followed.contains(&slot) {
            placed.seal.extend(slots[slot].clone());
        }
    }
    firsts.extend(alone);
    (placed, firsts)
}

/// Queues recordings no thread has, each with those chained behind it, as
/// [`Front::hand_over`] does.
fn enqueue(recordings: Vec<Arc<Recording>>) {
    let plain = reserve::plain();
    for recording in recordings {
        if rev3::timing() {
            recording.queued_at.store(rev3::micros(), Release);
        }
        recording.watch.queued();
        if plain {
            held(&READY).queue.push_back(recording);
            WORK.notify_one();
        } else if reserve::give(&recording) {
            WORK.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn free(words: u64) -> Slot {
        Slot::Free { words, kind: 0 }
    }

    fn run(onto: Option<usize>, slots: &[usize]) -> Run {
        Run { onto, slots: slots.to_vec() }
    }

    #[test]
    fn runs_are_parted_by_what_stands_alone_and_by_the_kind() {
        let slots = [free(10), free(10), Slot::Alone, free(10), Slot::Empty, free(10), Slot::Free { words: 10, kind: 2 }];
        assert_eq!(
            plan(&slots, &Limits::DEFAULT, 1, None),
            [run(None, &[0, 1]), run(None, &[3, 5]), run(None, &[6])]
        );
    }

    #[test]
    fn a_run_goes_on_in_the_open_list_just_before_it() {
        let tail = |kind| Slot::Tail { words: 100, kind };
        assert_eq!(plan(&[tail(0), free(10), free(10)], &Limits::DEFAULT, 1, None), [run(Some(0), &[1, 2])]);
        assert_eq!(plan(&[tail(2), free(10)], &Limits::DEFAULT, 1, None), [run(None, &[1])]);
        assert_eq!(plan(&[tail(0), Slot::Alone, free(10)], &Limits::DEFAULT, 1, None), [run(None, &[2])]);
        let one_each = Limits { max_segments: 1, ..Limits::DEFAULT };
        assert_eq!(plan(&[tail(0), free(10), free(10)], &one_each, 1, None), [run(None, &[1]), run(None, &[2])]);
    }

    /// p11-s4 (`CMAC_AMD_FOLD_BARRIER_LISTS`): off (as on NVIDIA, where the switch is never on)
    /// the placing is exactly as before; on, a tiny recording that only the threads' share would
    /// part goes behind the run before it, and nothing else moves.
    #[test]
    fn the_fold_off_places_as_before_and_on_takes_only_tiny_ones_over_the_share() {
        let limits = Limits { run_words: 1000, ..Limits::DEFAULT };
        // A run near its share, then a barrier-sized recording, then one that stands alone: off,
        // the tiny one is a host list of its own.
        let slots = [free(990), free(20), Slot::Alone, free(10)];
        let before = [run(None, &[0]), run(None, &[1]), run(None, &[3])];
        assert_eq!(plan_with(&slots, &limits, 2, None, false), before);
        crate::amd_speed::test_card(false, || {
            assert!(!fold_lists::on());
            assert_eq!(plan(&slots, &limits, 2, None), before);
        });
        assert_eq!(plan_with(&slots, &limits, 2, None, true), [run(None, &[0, 1]), run(None, &[3])]);
        // Larger than tiny: parted as before.
        let big = [free(990), free(fold_lists::TINY_WORDS + 1), Slot::Alone];
        assert_eq!(plan_with(&big, &limits, 2, None, true), [run(None, &[0]), run(None, &[1])]);
        // The kind, max_words and max_segments still bind.
        let kinds = [free(990), Slot::Free { words: 20, kind: 2 }];
        assert_eq!(plan_with(&kinds, &limits, 2, None, true), [run(None, &[0]), run(None, &[1])]);
        let tight = Limits { run_words: 1000, max_words: 1000, ..Limits::DEFAULT };
        assert_eq!(plan_with(&slots, &tight, 2, None, true), before);
        let one = Limits { run_words: 1000, max_segments: 1, ..Limits::DEFAULT };
        assert_eq!(plan_with(&slots, &one, 2, None, true), before);
        // Under the share nothing changes: the same runs with the fold on or off.
        let small = [free(10); 7];
        assert_eq!(plan_with(&small, &Limits::DEFAULT, 1, None, true), plan_with(&small, &Limits::DEFAULT, 1, None, false));
    }

    #[test]
    fn a_list_takes_no_more_than_its_limits() {
        let limits = Limits { max_words: 1000, max_segments: 3, run_words: 1000, ..Limits::DEFAULT };
        let runs = plan(&[free(10); 7], &limits, 1, None);
        assert_eq!(runs.iter().map(|r| r.slots.len()).collect::<Vec<_>>(), [3, 3, 1]);
        let runs = plan(&[free(600), free(600), free(300)], &limits, 1, None);
        assert_eq!(runs, [run(None, &[0]), run(None, &[1, 2])]);
    }

    /// p11-s3 (`CMAC_AMD_CARRIER_LIMITS`): off (as on NVIDIA, where the switch is never on) the
    /// limits are the stock ones, whatever is set; on they are raised, but one set by hand keeps
    /// its own value, and the placing then folds more.
    #[test]
    fn the_amd_switch_raises_only_the_unset_limits_and_off_nothing_moves() {
        let none = |_: &str| None;
        assert_eq!(Limits::from_with(none, false), Limits::DEFAULT);
        let segs = |n: &str| (n == "CMAC_CARRIER_MAX_SEGMENTS").then(|| "48".to_string());
        assert_eq!(Limits::from_with(segs, false), Limits { max_segments: 48, ..Limits::DEFAULT });
        let raised = Limits::from_with(none, true);
        let r = limit_raise::RAISED;
        assert_eq!(raised, Limits { max_words: r.max_words, max_segments: r.max_segments, run_words: r.run_words, ..Limits::DEFAULT });
        assert_eq!(Limits::from_with(segs, true).max_segments, 48);
        assert_eq!(Limits::from_with(segs, true).max_words, r.max_words);
        crate::amd_speed::test_card(false, || {
            assert!(!limit_raise::on());
            assert_eq!(Limits::from_with(none, limit_raise::on()), Limits::DEFAULT);
        });
        // 40 recordings of 10 words: 32 then 8 a list stock, all 40 in one raised.
        assert_eq!(plan(&[free(10); 40], &Limits::DEFAULT, 1, None).len(), 2);
        assert_eq!(plan(&[free(10); 40], &raised, 1, None).len(), 1);
    }

    /// p11-s3 counter: what the placing says of each free recording, and that saying it
    /// changes no run (off, as on NVIDIA, no stops are passed at all).
    #[test]
    fn the_stops_say_which_limit_parted_each_and_change_no_run() {
        let limits = Limits { max_words: 1000, max_segments: 3, run_words: 1000, ..Limits::DEFAULT };
        let tail = |words, kind| Slot::Tail { words, kind };
        let cases: [&[Slot]; 4] = [
            &[free(10); 7],
            &[free(600), free(600), free(300)],
            &[tail(900, 0), free(200), Slot::Alone, free(10), Slot::Free { words: 10, kind: 2 }],
            &[tail(100, 0), free(10), free(10), Slot::Empty, free(10)],
        ];
        let mut all = Vec::new();
        for slots in cases {
            let mut stops = LimitStops::default();
            assert_eq!(plan(slots, &limits, 1, Some(&mut stops)), plan(slots, &limits, 1, None));
            all.push(stops);
        }
        let got = |s: &LimitStops| {
            [LimitStop::Folded, LimitStop::First, LimitStop::Kind, LimitStop::MaxSegments, LimitStop::MaxWords]
                .map(|w| s.get(w))
        };
        // Seven of 10: 3 a list (MAX_SEGMENTS) parts the 4th and the 7th.
        assert_eq!(got(&all[0]), [4, 1, 0, 2, 0]);
        // 600 + 600 passes the target and MAX_WORDS 1000 together; 600 + 300 fits.
        assert_eq!(got(&all[1]), [1, 1, 0, 0, 0]);
        assert_eq!(all[1].get(LimitStop::Several), 1);
        // 900 left open + 200 > 1000 (MAX_WORDS); after the alone one, a first; then another kind.
        assert_eq!(got(&all[2]), [0, 1, 1, 0, 1]);
        // Onto the open list, then one more (3 a list with the tail's).
        assert_eq!(got(&all[3]), [2, 0, 0, 1, 0]);
    }

    #[test]
    fn waits_and_awaited_writes_keep_a_recording_alone() {
        let named = |address: u64, _: usize| address == 0x40;
        assert!(breaks_if(Plain::WAIT_VALUE as u64, &[0; 5], named));
        assert!(breaks_if(Plain::WAIT_VALUE64 as u64, &[0; 4], named));
        assert!(breaks_if(Plain::SYNC_WAIT as u64, &[0; 4], named));
        assert!(!breaks_if(Plain::SYNC_CACHE as u64, &[0; 4], named));
        assert!(breaks_if(Plain::WRITE32 as u64, &[0x40, 1, 0, 0], named));
        assert!(!breaks_if(Plain::WRITE32 as u64, &[0x80, 1, 0, 0], named));
        assert!(breaks_if(Plain::WRITE64 as u64, &[0x40, 1, 0, 0], named));
        assert!(!breaks_if(Plain::WRITE64 as u64, &[0x40, 1, 0, 1], named), "a clock ends nothing");
        assert!(!breaks_if(DRAW_OP, &[3, 1, 0, 0], named));
    }

    const DRAW_OP: u64 = Plain::DRAW as u64;

    fn closed(words: u64) -> Arc<Recording> {
        let rec = Arc::new(Recording::new(0));
        rec.handed.store(1, Release);
        rec.carry.handed(words as usize);
        held(&rec.inner).links.held = true;
        rec
    }

    /// Held recordings of one submission are one job, in the submission's order; one
    /// that is alone parts them; and another submission that names one of them waits.
    #[test]
    fn a_submission_chains_what_was_held_for_it() {
        let recs: Vec<_> = (0..5).map(|_| closed(20)).collect();
        recs[2].carry.alone();
        let slots: Vec<_> = recs.iter().cloned().map(Some).collect();
        let queue = Mutex::new(early::Ready::new());
        let (mut placed, firsts) = place_in(&slots, 7, &Limits::DEFAULT, 1, &queue, |_| false, |_| false, None);
        let at = |rec: &Arc<Recording>| recs.iter().position(|r| Arc::ptr_eq(r, rec)).unwrap();
        assert_eq!(firsts.iter().map(at).collect::<Vec<_>>(), [0, 3, 2]);
        assert_eq!(placed.follows, [false, true, false, false, true]);
        assert_eq!((recs[0].close_as_test(), recs[1].close_as_test()), (Close::Segment, Close::Whole));
        assert_eq!(recs[0].carry.chain_words(), 20);
        let next = held(&recs[0].inner).links.take_next().unwrap().0;
        assert!(Arc::ptr_eq(&next, &recs[1]));
        assert!(!recs[0].group_done());

        let again = [Some(recs[1].clone())];
        let (second, firsts) = place_in(&again, 8, &Limits::DEFAULT, 1, &queue, |_| false, |_| false, None);
        assert!(firsts.is_empty() && second.waiting());
        assert_eq!(second.waits, [(0, 7)]);
        recs[1].done.store(true, Release);
        assert!(!settled(&recs[1], 7), "translated is not taken");
        placed.release(&slots);
        assert!(settled(&recs[1], 7));
    }

    impl Recording {
        /// [`Recording::close_as`] without the switch, which a test does not read.
        fn close_as_test(&self) -> Close {
            if self.carry.continues.load(Acquire) { Close::Segment } else { Close::Whole }
        }
    }
}
