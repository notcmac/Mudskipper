//! The per-slot texture events, coalesced (2026-12-18). The first real run
//! (session-1797564062, 8 min) recorded 9.9 million events: 5.0 M
//! StandInBegin, 3.4 M StandInEnd and 1.0 M SlotShownOther, because every
//! re-give of a stand-in, every census and every keep decision was an event
//! (7,000 distinct slots a second began a stand-in, most of them new slots
//! gray for a frame or two while their texture uploads). Here a slot's
//! events follow its STATE:
//!
//! - StandInBegin when a slot ENTERS a stand-in; given again while it waits:
//!   counted, no event. Recorded at once when it had shown a texture until
//!   then ([`payload::stand_in::HAD_TEXTURE`], something visible went gray)
//!   or it is the fill-complete hold, at most [`BEGIN_CAP`] a second; a new
//!   slot's routine gray frames are only counted, unless they last
//!   [`LONG_US`]: then a late StandInBegin ([`payload::stand_in::LATE`], `p1`
//!   = how long before this event it began) at the census that sees it
//!   still gray, or an End carrying its length when it leaves.
//! - StandInEnd when it LEAVES: always for a recorded begin (so begins and
//!   ends pair), for an unrecorded one only past [`LONG_US`] (at most
//!   [`LONG_CAP`] a second).
//! - SlotShownOther: once per slot per [`SHOWN_EVERY_S`] seconds, at most
//!   [`SHOWN_CAP`] a second.
//! - Everything seen (recorded or not) is counted and written once a second
//!   as one [`EventKind::SlotTally`] (the second before), so detectors keep
//!   the totals.
//!
//! The state is a fixed table of [`SLOTS`] atomic words a kind, allocated on
//! the first use (slot indices past it share words: a slot index is a
//! descriptor heap's, at most about a million). No lock, no allocation per
//! call.

use crate::Recorder;
use crate::payload::{self, pack_u32x2};
use crate::schema::{EventId, EventKind, StrId};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

/// Slots in the state table (a power of two).
pub const SLOTS: usize = 1 << 20;
/// A routine stand-in this long or longer is recorded (the stand-in
/// detector's own threshold is 2 s: `detect::texture::STAND_IN_LONG_US`).
pub const LONG_US: u64 = 2_000_000;
/// Recorded StandInBegins a second at most (their ends are not capped).
pub const BEGIN_CAP: u64 = 600;
/// Long routine stand-ins recorded a second at most (late begins and ends).
pub const LONG_CAP: u64 = 200;
/// SlotShownOther events a second at most.
pub const SHOWN_CAP: u64 = 300;
/// A slot's SlotShownOther is recorded again after this many seconds.
pub const SHOWN_EVERY_S: u64 = 60;

// The state word of a slot: open, recorded, had a texture, the stand-in
// (4 bits), the reason (8 bits) and when it began (µs, 44 bits).
const OPEN: u64 = 1 << 63;
const RECORDED: u64 = 1 << 62;
const HAD: u64 = 1 << 61;
const KIND_SHIFT: u32 = 56;
const REASON_SHIFT: u32 = 48;
const US_MASK: u64 = (1 << 44) - 1;

/// The counts of one second ([`EventKind::SlotTally`]'s words): stand-ins
/// begun (seen, recorded), ended (seen, recorded), slots shown another
/// texture (seen, recorded), given again while open, and held back by the
/// caps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub begins: u64,
    pub begins_recorded: u64,
    pub ends: u64,
    pub ends_recorded: u64,
    pub shown: u64,
    pub shown_recorded: u64,
    pub repeats: u64,
    pub capped: u64,
}

impl Tally {
    /// The SlotTally payload.
    pub fn payload(&self) -> [u64; 4] {
        [
            pack_u32x2(self.begins, self.begins_recorded),
            pack_u32x2(self.ends, self.ends_recorded),
            pack_u32x2(self.shown, self.shown_recorded),
            pack_u32x2(self.repeats, self.capped),
        ]
    }

    /// Read back from a SlotTally event's payload.
    pub fn from_payload(p: [u64; 4]) -> Tally {
        let [b, br] = payload::unpack_u32x2(p[0]);
        let [e, er] = payload::unpack_u32x2(p[1]);
        let [s, sr] = payload::unpack_u32x2(p[2]);
        let [r, c] = payload::unpack_u32x2(p[3]);
        Tally { begins: b, begins_recorded: br, ends: e, ends_recorded: er, shown: s, shown_recorded: sr, repeats: r, capped: c }
    }

    pub fn add(&mut self, o: &Tally) {
        self.begins += o.begins;
        self.begins_recorded += o.begins_recorded;
        self.ends += o.ends;
        self.ends_recorded += o.ends_recorded;
        self.shown += o.shown;
        self.shown_recorded += o.shown_recorded;
        self.repeats += o.repeats;
        self.capped += o.capped;
    }

    pub fn is_empty(&self) -> bool {
        *self == Tally::default()
    }
}

/// The sum of the SlotTally events of `events`.
pub fn tally_of<'a>(events: impl IntoIterator<Item = &'a crate::EventRec>) -> Tally {
    let mut t = Tally::default();
    for e in events.into_iter().filter(|e| e.kind == EventKind::SlotTally as u16) {
        t.add(&Tally::from_payload(e.p));
    }
    t
}

const C_BEGINS: usize = 0;
const C_BEGINS_REC: usize = 1;
const C_ENDS: usize = 2;
const C_ENDS_REC: usize = 3;
const C_SHOWN: usize = 4;
const C_SHOWN_REC: usize = 5;
const C_REPEATS: usize = 6;
const C_CAPPED: usize = 7;
// The caps' use this second.
const U_BEGIN: usize = 8;
const U_LONG: usize = 9;
const U_SHOWN: usize = 10;
const COUNTERS: usize = 11;

/// The coalescer: one per recorder (the global one: [`global`]).
pub struct SlotEvents {
    state: Box<[AtomicU64]>,
    /// The second (+1) a slot's SlotShownOther was last recorded.
    shown: Box<[AtomicU32]>,
    second: AtomicU64,
    counts: [AtomicU64; COUNTERS],
    begins_total: AtomicU64,
    /// Added to the clock (tests move time on with it).
    skew: AtomicU64,
}

impl Default for SlotEvents {
    fn default() -> Self {
        SlotEvents::new()
    }
}

impl SlotEvents {
    pub fn new() -> SlotEvents {
        SlotEvents {
            state: (0..SLOTS).map(|_| AtomicU64::new(0)).collect(),
            shown: (0..SLOTS).map(|_| AtomicU32::new(0)).collect(),
            second: AtomicU64::new(0),
            counts: [const { AtomicU64::new(0) }; COUNTERS],
            begins_total: AtomicU64::new(0),
            skew: AtomicU64::new(0),
        }
    }

    /// Stand-ins begun (slots entering one) since the start: the frame
    /// record's `stand_in_begins` column takes its differences.
    pub fn begins_total(&self) -> u64 {
        self.begins_total.load(Relaxed)
    }

    /// The recorder's clock (plus the tests' skew).
    fn now(&self, rec: &Recorder) -> u64 {
        rec.now_us() + self.skew.load(Relaxed)
    }

    fn word(&self, slot: u32) -> &AtomicU64 {
        &self.state[slot as usize & (SLOTS - 1)]
    }

    fn count(&self, c: usize) {
        self.counts[c].fetch_add(1, Relaxed);
    }

    /// One of the cap `u` (of `cap` a second) taken; false (and counted as
    /// capped) when used up.
    fn take(&self, u: usize, cap: u64) -> bool {
        if self.counts[u].fetch_add(1, Relaxed) < cap {
            true
        } else {
            self.count(C_CAPPED);
            false
        }
    }

    /// At a new second: the tally of the one before (an event when anything
    /// was seen), the caps reset. One caller wins the turn.
    fn roll(&self, rec: &Recorder, now_us: u64) {
        let sec = now_us / 1_000_000;
        let was = self.second.load(Relaxed);
        if sec != was && self.second.compare_exchange(was, sec, Relaxed, Relaxed).is_ok() {
            self.flush(rec);
        }
    }

    /// The counts so far as one SlotTally event (none if nothing was seen);
    /// the counts and caps start again.
    pub fn flush(&self, rec: &Recorder) -> Option<EventId> {
        let take = |c: usize| self.counts[c].swap(0, Relaxed);
        let t = Tally {
            begins: take(C_BEGINS),
            begins_recorded: take(C_BEGINS_REC),
            ends: take(C_ENDS),
            ends_recorded: take(C_ENDS_REC),
            shown: take(C_SHOWN),
            shown_recorded: take(C_SHOWN_REC),
            repeats: take(C_REPEATS),
            capped: take(C_CAPPED),
        };
        for u in [U_BEGIN, U_LONG, U_SHOWN] {
            self.counts[u].store(0, Relaxed);
        }
        (!t.is_empty()).then(|| rec.event_raw(EventKind::SlotTally as u16, 0, StrId::NONE, t.payload(), None))
    }

    /// Slot `slot` given stand-in `kind` ([`payload::stand_in`] GRAY, NULL or
    /// HELD) at memory `at` (0: not known), for `reason`; `had`: it showed a
    /// texture until then; `fmt_dim`: the view's format and dimension
    /// ([`payload::stand_in::pack_reason`]; 0: not known), kept in `p3`
    /// above the reason. An event only when the slot enters the state (and
    /// is worth one now).
    pub fn given(&self, rec: &Recorder, slot: u32, (kind, at, had): (u64, u64, bool), reason: u64, fmt_dim: u64) -> EventId {
        let now = self.now(rec);
        self.roll(rec, now);
        let w = self.word(slot);
        let cur = w.load(Relaxed);
        if cur & OPEN != 0 {
            self.count(C_REPEATS);
            return EventId(0);
        }
        self.count(C_BEGINS);
        self.begins_total.fetch_add(1, Relaxed);
        let worth = had || kind == payload::stand_in::HELD;
        let record = worth && self.take(U_BEGIN, BEGIN_CAP);
        let new = OPEN
            | if record { RECORDED } else { 0 }
            | if had { HAD } else { 0 }
            | (kind & 0xF) << KIND_SHIFT
            | (reason & 0xFF) << REASON_SHIFT
            | (now & US_MASK);
        if w.compare_exchange(cur, new, Relaxed, Relaxed).is_err() {
            // (Another thread gave it at the same moment: theirs counts.)
            self.count(C_REPEATS);
            return EventId(0);
        }
        if !record {
            return EventId(0);
        }
        self.count(C_BEGINS_REC);
        let aux = if had { payload::stand_in::HAD_TEXTURE } else { 0 };
        rec.event_raw(EventKind::StandInBegin as u16, aux, StrId::NONE, [u64::from(slot), at, kind, payload::stand_in::pack_reason(reason, fmt_dim)], None)
    }

    /// The census saw slot `slot` still showing its stand-in: a routine one
    /// open [`LONG_US`] or longer gets its (late) begin now.
    pub fn still(&self, rec: &Recorder, slot: u32) -> EventId {
        let w = self.word(slot);
        let cur = w.load(Relaxed);
        if cur & OPEN == 0 || cur & RECORDED != 0 {
            return EventId(0);
        }
        let now = self.now(rec);
        let age = (now & US_MASK).wrapping_sub(cur & US_MASK) & US_MASK;
        if age < LONG_US || !self.take(U_LONG, LONG_CAP) || w.compare_exchange(cur, cur | RECORDED, Relaxed, Relaxed).is_err() {
            return EventId(0);
        }
        self.count(C_BEGINS_REC);
        let kind = cur >> KIND_SHIFT & 0xF;
        let reason = cur >> REASON_SHIFT & 0xFF;
        let aux = payload::stand_in::LATE | if cur & HAD != 0 { payload::stand_in::HAD_TEXTURE } else { 0 };
        rec.event_raw(EventKind::StandInBegin as u16, aux, StrId::NONE, [u64::from(slot), age, kind, reason], None)
    }

    /// Slot `slot` left its stand-in (`at`: memory, `frames` held if known,
    /// `aux`: the End's aux). An End when its begin was recorded, or it was
    /// held [`LONG_US`] or longer; `held_us` from the begin seen here.
    pub fn left(&self, rec: &Recorder, slot: u32, at: u64, frames: u64, aux: u16) -> EventId {
        let now = self.now(rec);
        self.roll(rec, now);
        let cur = self.word(slot).swap(0, Relaxed);
        if cur & OPEN == 0 {
            // (Never seen entering: given before the black box ran, or the
            // census forgot it twice.)
            return EventId(0);
        }
        self.count(C_ENDS);
        let held = (now & US_MASK).wrapping_sub(cur & US_MASK) & US_MASK;
        let record = cur & RECORDED != 0 || (held >= LONG_US && self.take(U_LONG, LONG_CAP));
        if !record {
            return EventId(0);
        }
        self.count(C_ENDS_REC);
        rec.event_raw(EventKind::StandInEnd as u16, aux, StrId::NONE, [u64::from(slot), at, frames, held.max(1)], None)
    }

    /// Slot `slot` written with a view of `asked` goes on showing `shown`
    /// (`kin`: [`payload::kin`]).
    pub fn shown_other(&self, rec: &Recorder, slot: u32, asked: u64, shown: u64, kin: u64) -> EventId {
        let now = self.now(rec);
        self.roll(rec, now);
        self.count(C_SHOWN);
        let sec = (now / 1_000_000) as u32 + 1;
        let last = &self.shown[slot as usize & (SLOTS - 1)];
        let was = last.load(Relaxed);
        if was != 0 && u64::from(sec.wrapping_sub(was)) < SHOWN_EVERY_S {
            self.count(C_REPEATS);
            return EventId(0);
        }
        if !self.take(U_SHOWN, SHOWN_CAP) || last.compare_exchange(was, sec, Relaxed, Relaxed).is_err() {
            return EventId(0);
        }
        self.count(C_SHOWN_REC);
        rec.event_raw(EventKind::SlotShownOther as u16, 0, StrId::NONE, [u64::from(slot), asked, shown, kin], None)
    }
}

/// The global black box's coalescer, made on the first use while it runs ([`global`]).
static G: OnceLock<SlotEvents> = OnceLock::new();

/// The AMD speed plan's exit flush (sc-diagnostics-08, 2026-12-26): set only by the AMD engine
/// (`CMAC_AMD_BB_EXIT_SLOTS` on a 0x1002 card). Unset (every other card, and the default), the
/// stop's flush is today's, byte for byte.
static EXIT_LAZY: AtomicBool = AtomicBool::new(false);

/// The global black box's coalescer (allocated on the first use while it runs).
pub fn global() -> Option<&'static SlotEvents> {
    crate::recorder()?;
    Some(G.get_or_init(SlotEvents::new))
}

/// Whether the global coalescer has been made (a slot event used it this run).
pub fn global_set_up() -> bool {
    G.get().is_some()
}

/// The AMD engine asks the stop's flush not to make the coalescer just to flush zero counts (its
/// [`SLOTS`] words of each kind, about 12 MB, touched once at exit). Unset: [`flush_global`] is
/// today's.
pub fn set_exit_lazy(on: bool) {
    EXIT_LAZY.store(on, Relaxed);
}

/// Whether [`set_exit_lazy`] asked for the lazy exit flush.
pub fn exit_lazy() -> bool {
    EXIT_LAZY.load(Relaxed)
}

/// What the stop's flush does ([`exit_flush`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitFlush {
    /// Today's path: make the coalescer if it is not made, then flush it.
    Make,
    /// Lazy, and the coalescer was made: flush it.
    Flush,
    /// Lazy, and it was never made: no counts to flush, nothing made.
    Skip,
}

/// The stop's flush, chosen (pure): `lazy` comes only from [`set_exit_lazy`].
pub const fn exit_flush(lazy: bool, set_up: bool) -> ExitFlush {
    match (lazy, set_up) {
        (false, _) => ExitFlush::Make,
        (true, true) => ExitFlush::Flush,
        (true, false) => ExitFlush::Skip,
    }
}

/// [`SlotEvents::given`] on the global black box (a no-op while it is off).
pub fn stand_in_given(slot: u32, (kind, at, had): (u64, u64, bool), reason: u64, fmt_dim: u64) -> EventId {
    match (crate::recorder(), global()) {
        (Some(r), Some(g)) => g.given(r, slot, (kind, at, had), reason, fmt_dim),
        _ => EventId(0),
    }
}

/// [`SlotEvents::still`] on the global black box.
pub fn stand_in_still(slot: u32) -> EventId {
    match (crate::recorder(), global()) {
        (Some(r), Some(g)) => g.still(r, slot),
        _ => EventId(0),
    }
}

/// [`SlotEvents::left`] on the global black box.
pub fn stand_in_left(slot: u32, at: u64, frames: u64, aux: u16) -> EventId {
    match (crate::recorder(), global()) {
        (Some(r), Some(g)) => g.left(r, slot, at, frames, aux),
        _ => EventId(0),
    }
}

/// [`SlotEvents::shown_other`] on the global black box.
pub fn shown_other(slot: u32, asked: u64, shown: u64, kin: u64) -> EventId {
    match (crate::recorder(), global()) {
        (Some(r), Some(g)) => g.shown_other(r, slot, asked, shown, kin),
        _ => EventId(0),
    }
}

/// Writes the global tally of the current second (at the stop). With [`set_exit_lazy`] (the AMD
/// engine's switch) a coalescer never made is not made here: it would hold no counts and flush no
/// event, so the session is the same without the 12 MB it would touch.
pub fn flush_global() {
    match exit_flush(exit_lazy(), global_set_up()) {
        ExitFlush::Make => {
            if let (Some(r), Some(g)) = (crate::recorder(), global()) {
                g.flush(r);
            }
        }
        ExitFlush::Flush => {
            if let (Some(r), Some(g)) = (crate::recorder(), G.get()) {
                g.flush(r);
            }
        }
        ExitFlush::Skip => {}
    }
}

#[cfg(test)]
#[path = "slots_tests.rs"]
mod tests;
