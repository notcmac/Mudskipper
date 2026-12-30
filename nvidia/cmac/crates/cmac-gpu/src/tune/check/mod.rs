//! B3: the exactness check on the card (the learning plan's §5 B3; design-b3, review B §4). For
//! real game inputs it proves a variant writes exactly the bytes the game's own pipeline writes.
//!
//! - [`sites`]: which programs can be checked at all, from the program's own code (no key moves).
//! - [`record`]: what one check records into a list (V-then-O, the arena, the compare, the ring).
//! - here: the one-load gate on the dispatch path ([`wants`]), which occurrence of the frame is
//!   checked, the session's card objects, the checks in flight and their results ([`poll`]), the
//!   coverage and verdict rules ([`Tally`]), and the black box (867 `tuning_check`, 878
//!   `tuning_check_cost`).
//!
//! No call site yet: the dispatch path's (`draw.rs`, `draw/check.rs`'s `check_begin` and
//! `check_finish`) comes with the integration lane, the scene clock and the frame hook with B6/B8.
//! Until then nothing arms the gate, and [`wants`] is one relaxed load of a 0 on every card.
//!
//! No new switch: the check runs only inside a tuning session (`CMAC_TUNE`, B8's gate; on
//! NVIDIA only with `CMAC_TUNE` or `CMAC_NVIDIA_NEW_WORK` there). [`arm`] refuses unless
//! `crate::tune::on()`.
//!
//! - [`draws`]: the draw form (the plan's §5b, B3g): its own gate and rotation, armed only in
//!   "Tune my PC", its refusals; its checks share this module's session, tallies and events
//!   (867 with the draw bit, 878's draw lanes).
//!
//! Cache: NONE. Not in the translator; it moves no key on either card maker.

pub(crate) mod draws;
pub(crate) mod record;
pub(crate) mod sites;

#[cfg(test)]
mod hardware_test;

use mudskipper_blackbox::{self as bb, payload::learning::{TuningCheck, TuningCheckCost}};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// Why a program, a sample or a variant is not checked: its code in event 867 (`aux` bits 2-5;
/// 0 none). Some refuse one sample only ([`Unchecked::refuses_a_sample`]); the rest are a
/// program's or a variant's verdict.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[repr(u8)]
pub(crate) enum Unchecked {
    /// Code that does not decode, or an indirect jump.
    NotDecoded = 1,
    /// A store or atomic by raw address (flat, global, scalar memory).
    ByAddress = 2,
    /// A buffer or image atomic, an append or consume, GDS or GWS: order-dependent.
    Atomics = 3,
    /// A store through a descriptor whose place the bind cannot name (a computed table offset, a
    /// descriptor per lane, one loaded from memory).
    ComputedEntry = 4,
    /// A store through a view picked from the heap by an index the shader computes.
    HeapPicked = 5,
    /// The layer's own counters among the writes (`SLOT_RT_COUNTS`). `SLOT_FAULTS` is allowed.
    LayerSlots = 6,
    /// A UAV with a counter (append/consume).
    Counter = 7,
    /// A texture output not known to be in the unordered-access layout (a sample).
    Layout = 8,
    /// The outputs past the arena's budget, the largest a root view's (a sample).
    TooBigRoot = 9,
    /// The same, the largest through a table (a sample).
    TooBigTable = 10,
    /// The variant's root signature is not the original's object (a sample).
    Root = 11,
    /// The original differed from itself in the twin check: never tuned.
    Nondeterministic = 12,
    /// Too many checks never came back (over 5%).
    Lost = 13,
    /// The arena could not be made, or the card's memory is tight (a sample).
    Arena = 14,
    /// Anything else refused in v1: a replaced program, a placed texture view, multisampling, no
    /// footprint (a sample).
    Other = 15,
}

impl Unchecked {
    pub(crate) const ALL: [Unchecked; 15] = [
        Unchecked::NotDecoded,
        Unchecked::ByAddress,
        Unchecked::Atomics,
        Unchecked::ComputedEntry,
        Unchecked::HeapPicked,
        Unchecked::LayerSlots,
        Unchecked::Counter,
        Unchecked::Layout,
        Unchecked::TooBigRoot,
        Unchecked::TooBigTable,
        Unchecked::Root,
        Unchecked::Nondeterministic,
        Unchecked::Lost,
        Unchecked::Arena,
        Unchecked::Other,
    ];

    /// Its code (4 bits).
    pub(crate) const fn code(self) -> u8 {
        self as u8
    }

    /// Refuses this one sample only (the next may pass); the others are verdicts.
    // (For the cost event's split; no caller in wave 3.)
    #[allow(dead_code)]
    pub(crate) const fn refuses_a_sample(self) -> bool {
        matches!(
            self,
            Unchecked::Layout | Unchecked::TooBigRoot | Unchecked::TooBigTable | Unchecked::Root | Unchecked::Arena | Unchecked::Other
        )
    }

    pub(crate) const fn words(self) -> &'static str {
        match self {
            Unchecked::NotDecoded => "code not decoded",
            Unchecked::ByAddress => "stores by address",
            Unchecked::Atomics => "order-dependent atomics",
            Unchecked::ComputedEntry => "stores through a computed entry",
            Unchecked::HeapPicked => "stores through views picked from the heap",
            Unchecked::LayerSlots => "the layer's counters among the writes",
            Unchecked::Counter => "a view with a counter",
            Unchecked::Layout => "a texture output in another layout",
            Unchecked::TooBigRoot => "too big (a root view)",
            Unchecked::TooBigTable => "too big (a table)",
            Unchecked::Root => "another root signature",
            Unchecked::Nondeterministic => "differs from itself",
            Unchecked::Lost => "checks lost",
            Unchecked::Arena => "no arena",
            Unchecked::Other => "refused in v1",
        }
    }
}

/// At most one check every this many frames (quiet play and "Tune my PC" alike in v1).
pub(crate) const EVERY: u64 = 30;
/// A duel's tripwire: one check every this many frames (the plan's §2.4).
pub(crate) const EVERY_TRIPWIRE: u64 = 120;
/// One arena region's bytes (a third of the arena).
pub(crate) const BUDGET: u64 = 192 << 20;
/// A check whose result has not come back this many frames after it started is lost.
pub(crate) const LOST_AFTER: u64 = 16;
/// Coverage for a proof: compares, scenes, runs.
pub(crate) const PROVED_COMPARES: u32 = 200;
pub(crate) const PROVED_SCENES: u32 = 3;
pub(crate) const PROVED_RUNS: u32 = 2;
/// The twin check: compares (more with group-memory atomics), scenes.
pub(crate) const TWIN_COMPARES: u32 = 20;
pub(crate) const TWIN_COMPARES_LDS: u32 = 40;
pub(crate) const TWIN_SCENES: u32 = 2;
/// Lost checks above this share (‰), after at least [`LOST_MIN_TRIES`], stop the checking.
pub(crate) const LOST_MOST_PERMILLE: u64 = 50;
pub(crate) const LOST_MIN_TRIES: u32 = 20;

// ---- The gate on the dispatch path ----

/// The pipeline under check: its host pipeline's `pso` address, or 0. Set only by [`arm`].
static ARMED: AtomicUsize = AtomicUsize::new(0);
/// Which occurrence of the armed pipeline's frame is checked next (the cold path only).
static ROTATION: Mutex<Rotation> = Mutex::new(Rotation::new(EVERY));

/// Whether a pipeline may be armed: only with the tuning's machinery on in this run (off on
/// every card until its gate, and on NVIDIA until a tester turns it on).
pub(crate) const fn may_arm(tuning_on: bool, pso: usize) -> bool {
    tuning_on && pso != 0
}

/// B6 (through the integration lane): check pipeline `pso` (its `pso.as_raw()` address), one
/// check every `every` frames ([`EVERY`], or [`EVERY_TRIPWIRE`] in a duel). Refused, and
/// nothing changes, unless the tuning's machinery is on.
pub(crate) fn arm(pso: usize, every: u64) -> bool {
    if !may_arm(crate::tune::on(), pso) {
        return false;
    }
    *ROTATION.lock().unwrap_or_else(|e| e.into_inner()) = Rotation::new(every);
    ARMED.store(pso, Relaxed);
    true
}

/// Whether the p05-s3 twin may arm (2026-12-26, `crate::amd_speed::shader_replace::p05s3_twin`):
/// its switch on (`CMAC_AMD_P05S3_TWIN`, an AMD card's), the tuning's machinery off (the twin
/// stands aside: one gate, one armed pipeline), and a pipeline.
pub(crate) const fn may_arm_twin(twin_on: bool, tuning_on: bool, pso: usize) -> bool {
    twin_on && !tuning_on && pso != 0
}

/// [`arm`] for the p05-s3 twin, its own path (not through `CMAC_TUNE`, held on AMD cards): check
/// pipeline `pso` one dispatch every `every` frames. Refused, and nothing changes, unless
/// [`may_arm_twin`]. Off (every card without the switch) it is never called.
pub(crate) fn arm_twin(pso: usize, every: u64) -> bool {
    // (Translator plan phase 3: or the hand twin, `CMAC_AMD_HAND_TWIN`, which stands aside for the p05-s3 one.)
    let twin_on = crate::amd_speed::shader_replace::p05s3_twin::on() || crate::amd_speed::shader_replace::hand_twin::on();
    if !may_arm_twin(twin_on, crate::tune::on(), pso) {
        return false;
    }
    *ROTATION.lock().unwrap_or_else(|e| e.into_inner()) = Rotation::new(every);
    ARMED.store(pso, Relaxed);
    true
}

/// [`arm`] for two forms of a program by turns on an NVIDIA card (`crate::pipeline::nvidia_turns`, 2026-12-30), likewise
/// a path of its own: refused while the tuning runs.
pub(crate) fn arm_turns(pso: usize, every: u64) -> bool {
    if !may_arm_twin(crate::pipeline::nvidia_turns::ready(), crate::tune::on(), pso) {
        return false;
    }
    *ROTATION.lock().unwrap_or_else(|e| e.into_inner()) = Rotation::new(every);
    ARMED.store(pso, Relaxed);
    true
}

/// Nothing is checked any more (the session ended, the program's checks are done).
pub(crate) fn disarm() {
    ARMED.store(0, Relaxed);
}

/// On the dispatch path, for each dispatch of pipeline `pso`: whether to check this one. One
/// relaxed load and a compare when nothing is armed (every card, every run outside a session).
/// A `true` must be followed by [`begun`] or [`refused`].
#[inline]
pub(crate) fn wants(pso: usize) -> bool {
    let armed = ARMED.load(Relaxed);
    armed != 0 && armed == pso && due()
}

#[cold]
#[inline(never)]
fn due() -> bool {
    ROTATION.lock().unwrap_or_else(|e| e.into_inner()).arrive(crate::queue::presented())
}

/// Which dispatch of the frame a check takes. A program may run several times a frame on other
/// inputs: the check takes occurrence `k = checks % occurrences last frame`, so over time every
/// occurrence is covered ([`Rotation::covered`] tells how many, review B §4.8).
#[derive(Clone, Debug)]
pub(crate) struct Rotation {
    every: u64,
    frame: u64,
    /// Occurrences so far this frame, and in the last frame that had any.
    seen_now: u32,
    seen_last: u32,
    /// Checks started (each moves `k` on).
    checks: u32,
    /// The frame of the last check started (`u64::MAX`: none).
    last: u64,
    /// A check started and not yet ended ([`begun`] then [`poll`], or [`refused`]).
    busy: bool,
    /// Occurrences checked, a bit each for the first 64.
    covered: u64,
}

impl Rotation {
    pub(crate) const fn new(every: u64) -> Self {
        Rotation { every, frame: 0, seen_now: 0, seen_last: 0, checks: 0, last: u64::MAX, busy: false, covered: 0 }
    }

    /// One occurrence of the armed pipeline in frame `frame`: whether it is the one to check.
    pub(crate) fn arrive(&mut self, frame: u64) -> bool {
        if frame != self.frame {
            if self.seen_now != 0 {
                self.seen_last = self.seen_now;
            }
            self.seen_now = 0;
            self.frame = frame;
        }
        let k = self.seen_now;
        self.seen_now = self.seen_now.saturating_add(1);
        let spaced = self.last == u64::MAX || frame.saturating_sub(self.last) >= self.every;
        if self.busy || !spaced {
            return false;
        }
        let want = self.checks % self.seen_last.max(1);
        if k != want {
            return false;
        }
        self.checks += 1;
        self.last = frame;
        self.busy = true;
        if k < 64 {
            self.covered |= 1 << k;
        }
        true
    }

    /// The check ended (came back, was lost or refused): the next may start.
    pub(crate) fn ended(&mut self) {
        self.busy = false;
    }

    /// Occurrences covered so far, and seen in a frame.
    pub(crate) fn covered(&self) -> (u32, u32) {
        (self.covered.count_ones(), self.seen_last.max(self.seen_now))
    }
}

// ---- Coverage and verdicts ----

/// What one check found.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Outcome {
    /// Every word of every output equal.
    Equal,
    /// Some differed: the first place (packed, [`record::Spot::packed`]).
    Different { first: u64 },
    /// Never came back within [`LOST_AFTER`] frames.
    Lost,
}

/// Where a tally stands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Standing {
    Checking,
    /// The twin check passed: variants of the program may be checked.
    TwinPassed,
    /// 200 compares over 3 scenes in this run (a duel may run, a choice may not).
    CheckedThisRun,
    /// And over 2 runs.
    Passed,
    /// One difference: bad until its code or the driver changes.
    Different,
    /// Not checked any more, and why (the twin differed, too many lost).
    Unchecked(Unchecked),
}

/// One program's twin check, or one variant's checks, in this run (`runs_before` from the file).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    /// The program against itself (V = O).
    pub(crate) twin: bool,
    /// The program uses group-memory atomics: the twin check needs [`TWIN_COMPARES_LDS`].
    pub(crate) lds_atomics: bool,
    pub(crate) matched: u32,
    pub(crate) differed: u32,
    pub(crate) lost: u32,
    /// Scenes seen (distinct ids, the first 16).
    scenes: Vec<u32>,
    /// Runs before this one that reached [`Standing::CheckedThisRun`] (B5's file).
    pub(crate) runs_before: u32,
    /// The first difference's place (packed).
    pub(crate) first: Option<u64>,
    /// A pixel program's checks (draws), and whether one was of an indirect draw (event 867).
    pub(crate) draw: bool,
    pub(crate) indirect: bool,
    /// A replacement variant's checks (the p05-s3 twin's hand build; event 867 bit 7). False for
    /// every tuning variant (v1 makes no replacement variant).
    pub(crate) replacement: bool,
}

impl Tally {
    pub(crate) fn twin(lds_atomics: bool) -> Self {
        Tally { twin: true, lds_atomics, ..Tally::default() }
    }

    pub(crate) fn variant(runs_before: u32) -> Self {
        Tally { runs_before, ..Tally::default() }
    }

    /// One check's outcome, in scene `scene` (B8's scene clock).
    pub(crate) fn record(&mut self, outcome: Outcome, scene: u32) {
        match outcome {
            Outcome::Equal => self.matched += 1,
            Outcome::Different { first } => {
                self.differed += 1;
                self.first.get_or_insert(first);
            }
            Outcome::Lost => {
                self.lost += 1;
                return;
            }
        }
        if !self.scenes.contains(&scene) && self.scenes.len() < 16 {
            self.scenes.push(scene);
        }
    }

    pub(crate) fn scenes(&self) -> u32 {
        self.scenes.len() as u32
    }

    /// Where it stands. One difference is final; a lost share over 5% stops it.
    pub(crate) fn standing(&self) -> Standing {
        if self.differed > 0 {
            return if self.twin { Standing::Unchecked(Unchecked::Nondeterministic) } else { Standing::Different };
        }
        let tries = self.matched + self.lost;
        if tries >= LOST_MIN_TRIES && u64::from(self.lost) * 1000 > u64::from(tries) * LOST_MOST_PERMILLE {
            return Standing::Unchecked(Unchecked::Lost);
        }
        if self.twin {
            let need = if self.lds_atomics { TWIN_COMPARES_LDS } else { TWIN_COMPARES };
            return if self.matched >= need && self.scenes() >= TWIN_SCENES { Standing::TwinPassed } else { Standing::Checking };
        }
        if self.matched >= PROVED_COMPARES && self.scenes() >= PROVED_SCENES {
            return if self.runs_before + 1 >= PROVED_RUNS { Standing::Passed } else { Standing::CheckedThisRun };
        }
        Standing::Checking
    }

    /// The variant's verdict in F4's state machine (none for a twin).
    #[cfg_attr(not(test), allow(dead_code))] // (Its callers are tests; wave 3.)
    pub(crate) fn verdict(&self) -> Option<crate::tune::Verdict> {
        use crate::tune::Verdict as V;
        if self.twin {
            return None;
        }
        Some(match self.standing() {
            Standing::Checking | Standing::TwinPassed => V::Checking,
            Standing::CheckedThisRun => V::CheckedThisRun,
            Standing::Passed => V::Passed,
            Standing::Different => V::BadDifferent,
            Standing::Unchecked(_) => V::BadRefused,
        })
    }

    /// Event 867's verdict code: 0 checking, 1 proved, 2 different, 3 not checkable.
    pub(crate) fn verdict_code(&self) -> u8 {
        match self.standing() {
            Standing::Checking => 0,
            Standing::TwinPassed | Standing::CheckedThisRun | Standing::Passed => 1,
            Standing::Different => 2,
            Standing::Unchecked(_) => 3,
        }
    }
}

// ---- The session's card objects and the checks in flight ----

/// The card objects of a tuning session: made at its first check, released at its end.
pub(crate) struct Session {
    pub(crate) arena: record::Arena,
    pub(crate) ring: record::Ring,
    pub(crate) compare: record::ComparePass,
    /// The variant's own faults buffer (`SLOT_FAULTS`): its "page seen empty" marks go here, never
    /// to the engine's, which acts on them in later frames. Never read.
    pub(crate) faults: windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    /// The next check's seq (never 0, so a zeroed slot is never taken for a result).
    seq: u32,
    /// The card is not AMD's (event 867's bit).
    pub(crate) nvidia: bool,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

/// Opens the session's card objects on `device` (once; again after [`close`]). `memory_tight`:
/// B2's memory check said the card's budget is tight, so nothing is made.
pub(crate) fn open(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device, nvidia: bool, memory_tight: bool) -> Result<(), Unchecked> {
    let mut s = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    // (A session [`close`] ended waits for its checks in flight: nothing new starts on it.)
    if CLOSING.load(Relaxed) {
        return Err(Unchecked::Arena);
    }
    if s.is_some() {
        return Ok(());
    }
    if memory_tight {
        return Err(Unchecked::Arena);
    }
    let made = (|| -> windows::core::Result<Session> {
        Ok(Session {
            arena: record::Arena::new(device, BUDGET)?,
            ring: record::Ring::new(device)?,
            compare: record::ComparePass::new(device)?,
            faults: record::buffer(device, u64::from(cmac_shader::emit::MEMORY_FAULTS) * 4, windows::Win32::Graphics::Direct3D12::D3D12_HEAP_TYPE_DEFAULT, true)?,
            seq: 1,
            nvidia,
        })
    })();
    match made {
        Ok(made) => {
            *s = Some(made);
            Ok(())
        }
        Err(e) => {
            tracing::warn!(error = %e, "tuning check: the arena could not be made");
            Err(Unchecked::Arena)
        }
    }
}

/// Ends the session: nothing is armed or started any more, and the card objects go once no
/// list that used them can still run: no check half-recorded, none in flight ([`poll`] reads
/// them; B6 keeps polling after a close), and every lost one that was sent done on the card.
/// D3D12 lists hold no references, so freeing earlier would let the card copy into freed memory.
pub(crate) fn close() {
    disarm();
    // (2026-12-27, C10 RB4: a session shorter than the tuning's minute printed no read-back tally, and
    // a Benchmark flight never reaches the black box's stop; say it once here too. Off: nothing.
    // A release right now says it itself (RB5), so it is said here only when the release waits.)
    CLOSING.store(true, Relaxed);
    if !release_if_done() {
        crate::amd_speed::readback::say();
        // (Event 878 now too, as before the wait: the release may come after the run's last poll.)
        cost_event();
    }
}

/// A [`close`]d session is ending: [`open`] refuses until its objects went.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// Checks whose first half is recorded and second not yet ([`with_session`] to [`finish_session`]).
static OPEN_HALVES: AtomicU32 = AtomicU32::new(0);
/// The submissions of checks given up as lost that the card has not finished yet.
static LINGER: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

/// Releases a closing session's card objects if nothing can use them any more (true: now).
fn release_if_done() -> bool {
    // (Under the session's lock, so no first half starts between the checks and the release.)
    let mut s = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if !CLOSING.load(Relaxed) || OPEN_HALVES.load(Relaxed) != 0 {
        return false;
    }
    if !PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
        return false;
    }
    let mut linger = LINGER.lock().unwrap_or_else(|e| e.into_inner());
    // (A removed device runs nothing more: its `u64::MAX` lets the objects go.)
    linger.retain(|&(queue, value)| {
        let done = crate::host::capture_completed(queue);
        done != u64::MAX && done < value
    });
    if !linger.is_empty() {
        return false;
    }
    drop(linger);
    *s = None;
    CLOSING.store(false, Relaxed);
    drop(s);
    cost_event();
    // (RB5: checks still in flight at the close land after its tally line; say the final one. Off: nothing.)
    crate::amd_speed::readback::say();
    true
}

/// The session's objects for a check's first half, with the check's seq and ring index: `f`
/// gets them. The check is then open until [`finish_session`] (a close waits for it). `None`
/// with no session, or one closing.
pub(crate) fn with_session<R>(f: impl FnOnce(&Session, u32) -> R) -> Option<R> {
    let mut s = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if CLOSING.load(Relaxed) {
        return None;
    }
    let session = s.as_mut()?;
    let seq = next_seq(&mut session.seq);
    OPEN_HALVES.fetch_add(1, Relaxed);
    Some(f(session, seq))
}

/// The session's objects for the second half of the check [`with_session`] began (its seq
/// stays: one seq, one ring place a check). Always called once after a first half.
pub(crate) fn finish_session<R>(f: impl FnOnce(&Session) -> R) -> Option<R> {
    let got = SESSION.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(f);
    OPEN_HALVES.fetch_sub(1, Relaxed);
    got
}

/// Takes the next seq from `seq` (never 0, so a zeroed slot is never taken for a result).
fn next_seq(seq: &mut u32) -> u32 {
    let now = *seq;
    *seq = seq.wrapping_add(1).max(1);
    now
}

/// A check recorded and not yet read back.
#[derive(Clone, Debug)]
pub(crate) struct Pending {
    pub(crate) seq: u32,
    /// The ring index ([`record::Ring::first_slot`]).
    pub(crate) check: u32,
    pub(crate) frame: u64,
    /// The program (container hash) and the variant ([`crate::tune::VariantId::pack`]; 0 and
    /// `twin` for the twin check).
    pub(crate) program: u64,
    pub(crate) variant: u64,
    pub(crate) twin: bool,
    pub(crate) lds_atomics: bool,
    /// A draw's check ([`draws`]), and of an indirect draw.
    pub(crate) draw: bool,
    pub(crate) indirect: bool,
    /// Where its outputs lie, for the first difference's place; which are buffers.
    pub(crate) plan: record::Plan,
    pub(crate) buffers: u8,
    /// Which are read back by the title's CPU (risk-2, `crate::amd_speed::readback`; 0 while off).
    pub(crate) readback: u8,
    /// The signal its list's queue was told to make behind it ([`signalled`]); `None` until the
    /// list is sent. Its ring slots are read only once the card reached it: D3D12 promises
    /// neither the order nor the wholeness of a copy's writes before its fence.
    pub(crate) fence: Option<(usize, u64)>,
}

static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

/// The list holding check `seq` was sent, with `fence` behind it (the list's `after_signal`).
pub(crate) fn signalled(seq: u32, fence: crate::host::QueueFence) {
    if let Some(p) = PENDING.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|p| p.seq == seq) {
        p.fence = Some((fence.queue, fence.value));
    }
}

/// Whether a check's results may be read: its list's signal was reached (`reached`).
fn readable(fence: Option<(usize, u64)>, reached: impl FnOnce(crate::host::QueueFence) -> bool) -> bool {
    fence.is_some_and(|(queue, value)| reached(crate::host::QueueFence { queue, value }))
}
/// The tallies of this run, by (program, variant).
static TALLIES: Mutex<Option<HashMap<(u64, u64), Tally>>> = Mutex::new(None);

/// The check the gate gave is recorded (`check_finish`): its result is read at [`poll`].
pub(crate) fn begun(p: Pending, moved: record::Moved) {
    CHECKS.fetch_add(1, Relaxed);
    COPIES.fetch_add(u64::from(moved.copies), Relaxed);
    BYTES.fetch_add(moved.bytes, Relaxed);
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).push(p);
}

/// The check the gate gave was refused before anything was recorded: counted by reason.
pub(crate) fn refused(why: Unchecked) {
    REFUSED[usize::from(why.code()) & 15].fetch_add(1, Relaxed);
    ROTATION.lock().unwrap_or_else(|e| e.into_inner()).ended();
}

/// Once a frame (B6's frame hook, with B4's read of its stamps): reads the checks in flight,
/// adds each to its tally, and writes the black box. `scene`: B8's scene clock. Returns the
/// tallies that reached a new standing, for B5 to keep.
pub(crate) fn poll(frame: u64, scene: u32) -> Vec<(u64, u64, Standing)> {
    let mut changed = Vec::new();
    let mut ended = false;
    let mut ended_draw = false;
    let done: Vec<(Pending, Outcome)> = {
        let s = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        let mut done = Vec::new();
        pending.retain(|p| {
            let landed = readable(p.fence, crate::host::QueueFence::is_complete);
            let got = s.as_ref().filter(|_| landed).and_then(|s| record::results(&s.ring, p.check, p.seq, p.plan.outs));
            // (p05-s3: the twin's window line names the first differing output; one compare a
            // check that came back, nothing more without the twin.)
            // (risk-2, `CMAC_AMD_READBACK_WRITERS` (AMD): whether a read-back output was compared and
            // differed; off, one load.)
            if let Some(results) = &got
                && crate::amd_speed::readback::on()
            {
                let differed = crate::amd_speed::readback::readback_differed(p.readback, results.iter().map(|r| r.differing != 0));
                crate::amd_speed::readback::checked(p.program, p.readback, differed);
            }
            if let Some(results) = &got
                && p.program == crate::amd_speed::shader_replace::p05s3_twin::PROGRAM
            {
                crate::amd_speed::shader_replace::p05s3_twin::results(p.twin, results);
            }
            // (Translator plan phase 3: the hand twin's program likewise; one load without it.)
            if let Some(results) = &got
                && crate::amd_speed::shader_replace::hand_twin::ready()
                && crate::amd_speed::shader_replace::hand_twin::program() == Some(p.program)
            {
                crate::amd_speed::shader_replace::hand_twin::results(p.twin, results);
            }
            if got.is_none()
                && !landed
                && let Some(f) = p.fence
                && (frame.saturating_sub(p.frame) > LOST_AFTER || s.is_none())
            {
                // (Given up as lost while the card may still run it: a close waits for it.)
                LINGER.lock().unwrap_or_else(|e| e.into_inner()).push(f);
            }
            let outcome = match got {
                Some(results) => match results.iter().enumerate().find(|(_, r)| r.differing != 0) {
                    None => Outcome::Equal,
                    Some((o, r)) => {
                        let spot = r.first.and_then(|w| record::locate(&p.plan, o as u8, w)).unwrap_or_default();
                        Outcome::Different { first: spot.packed(p.buffers & (1 << o) != 0) }
                    }
                },
                None if frame.saturating_sub(p.frame) > LOST_AFTER || s.is_none() => Outcome::Lost,
                None => return true,
            };
            done.push((p.clone(), outcome));
            false
        });
        done
    };
    release_if_done();
    if done.is_empty() {
        minute(frame);
        return changed;
    }
    let nvidia = SESSION.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.nvidia);
    let (covered, seen) = ROTATION.lock().unwrap_or_else(|e| e.into_inner()).covered();
    let mut tallies = TALLIES.lock().unwrap_or_else(|e| e.into_inner());
    let tallies = tallies.get_or_insert_with(HashMap::new);
    for (p, outcome) in done {
        if p.draw {
            ended_draw = true;
        } else {
            ended = true;
        }
        if outcome == Outcome::Lost {
            LOST.fetch_add(1, Relaxed);
        }
        let key = (p.program, if p.twin { 0 } else { p.variant });
        let t = tallies.entry(key).or_insert_with(|| if p.twin { Tally::twin(p.lds_atomics) } else { Tally::variant(0) });
        // (A twin tally [`carry`] made does not know the atomics yet.)
        t.lds_atomics |= p.twin && p.lds_atomics;
        t.draw |= p.draw;
        t.indirect |= p.indirect;
        t.replacement |= !p.twin && crate::tune::VariantId::unpack(p.variant).replacement != 0;
        let before = t.standing();
        t.record(outcome, scene);
        let now = t.standing();
        if now != before {
            changed.push((key.0, key.1, now));
            check_event(key.0, t, nvidia, covered, seen);
        } else if due_event(key.0) {
            check_event(key.0, t, nvidia, covered, seen);
        }
        if matches!(now, Standing::Different | Standing::Unchecked(_)) {
            if p.draw { draws::disarm() } else { disarm() }
        }
    }
    if ended {
        ROTATION.lock().unwrap_or_else(|e| e.into_inner()).ended();
    }
    if ended_draw {
        draws::ended();
    }
    minute(frame);
    changed
}

/// A tally of this run, for B5's file and B4's gate.
pub(crate) fn tally(program: u64, variant: u64) -> Option<Tally> {
    TALLIES.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&(program, variant)).cloned()
}

/// B5 at the session's start: the runs a variant already reached `CheckedThisRun` in. No twin
/// result is carried (no design keeps one in the file): the twin check runs again each run, and
/// `variant` 0 (the twin's key, as [`poll`] files it) gets a twin tally, never a variant's, so
/// the original's differences stay "differs from itself".
// (No caller in wave 3: B5's own coverage judges the runs; the tally's is this run's.)
#[allow(dead_code)]
pub(crate) fn carry(program: u64, variant: u64, runs_before: u32) {
    let mut tallies = TALLIES.lock().unwrap_or_else(|e| e.into_inner());
    tallies.get_or_insert_with(HashMap::new).entry((program, variant)).or_insert_with(|| carried(variant, runs_before));
}

/// [`carry`]'s new tally for `variant`.
fn carried(variant: u64, runs_before: u32) -> Tally {
    if variant == 0 { Tally::twin(false) } else { Tally::variant(runs_before) }
}

// ---- The black box: 867 `tuning_check`, 878 `tuning_check_cost` ----

static CHECKS: AtomicU64 = AtomicU64::new(0);
static COPIES: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static LOST: AtomicU64 = AtomicU64::new(0);
static REFUSED: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
/// The last 867 of a program (program, `bb::now_us`), and the last 878 (`now_us`).
static LAST_867: Mutex<(u64, u64)> = Mutex::new((0, 0));
static LAST_878: AtomicU64 = AtomicU64::new(0);
/// 867 at most every 10 s for the program under check (and at each change of standing).
const CHECK_EVENT_GAP_US: u64 = 10_000_000;
const COST_EVENT_GAP_US: u64 = 60_000_000;

fn due_event(program: u64) -> bool {
    let now = bb::now_us();
    let mut last = LAST_867.lock().unwrap_or_else(|e| e.into_inner());
    if last.0 != program || now.saturating_sub(last.1) >= CHECK_EVENT_GAP_US {
        *last = (program, now);
        return true;
    }
    false
}

/// The 867 of tally `t` (not on a card whose tuning is off: nothing is armed there).
pub(crate) fn check_event(program: u64, t: &Tally, nvidia: bool, covered: u32, seen: u32) {
    let unchecked = match t.standing() {
        Standing::Unchecked(u) => u.code(),
        _ => 0,
    };
    let e = TuningCheck {
        verdict: t.verdict_code(),
        unchecked,
        nvidia,
        draw: t.draw,
        indirect: t.indirect,
        replacement: t.replacement,
        program,
        matched: u64::from(t.matched),
        differed: u64::from(t.differed),
        // (Card times of a check: UNVERIFIED until B4's stamps time it; 0 for now.)
        check_us: 0,
        restore_us: 0,
        scenes: u64::from(t.scenes()),
        runs: u64::from(t.runs_before + 1),
        covered: u64::from(covered),
        seen: u64::from(seen),
    };
    tracing::info!(
        program = format_args!("{program:016x}"),
        twin = t.twin,
        matched = t.matched,
        differed = t.differed,
        lost = t.lost,
        "tuning check: {:?}",
        t.standing()
    );
    if !bb::running() {
        return;
    }
    let (aux, p) = e.event();
    let note = format!(
        "{}{}{}{}; first difference {}",
        if t.draw { if t.indirect { "draws (indirect); " } else { "draws; " } } else { "" },
        if t.twin { "twin; " } else { "" },
        if t.replacement { "replacement; " } else { "" },
        match t.standing() {
            Standing::Unchecked(u) => u.words(),
            s => standing_words(s),
        },
        t.first.map_or_else(|| "none".to_owned(), |f| format!("{f:#x}")),
    );
    bb::event_raw(TuningCheck::KIND as u16, aux, bb::StrId::NONE, p, Some(&note));
}

/// The 867 of a program the classifier refused (B6, when it puts a program on the hot list).
pub(crate) fn not_checkable_event(program: u64, why: Unchecked, nvidia: bool) {
    tracing::info!(program = format_args!("{program:016x}"), "tuning check: not checkable ({})", why.words());
    if !bb::running() {
        return;
    }
    let e = TuningCheck { verdict: 3, unchecked: why.code(), nvidia, program, ..TuningCheck::default() };
    let (aux, p) = e.event();
    bb::event_raw(TuningCheck::KIND as u16, aux, bb::StrId::NONE, p, Some(why.words()));
}

fn standing_words(s: Standing) -> &'static str {
    match s {
        Standing::Checking => "checking",
        Standing::TwinPassed => "the twin check passed",
        Standing::CheckedThisRun => "checked in this run",
        Standing::Passed => "proved",
        Standing::Different => "different",
        Standing::Unchecked(_) => "not checkable",
    }
}

/// 878 once a minute while a session is open.
fn minute(_frame: u64) {
    if SESSION.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
        return;
    }
    let now = bb::now_us();
    let last = LAST_878.load(Relaxed);
    if last == 0 {
        LAST_878.store(now.max(1), Relaxed);
        return;
    }
    if now.saturating_sub(last) >= COST_EVENT_GAP_US && LAST_878.compare_exchange(last, now.max(1), Relaxed, Relaxed).is_ok() {
        cost_event();
        // (risk-2: the read-back lines and metas with the cost event; off, one load.)
        crate::amd_speed::readback::say();
    }
}

/// The counts for event 878.
pub(crate) fn cost() -> TuningCheckCost {
    let r = |u: Unchecked| REFUSED[usize::from(u.code())].load(Relaxed);
    let d = draws::refusals();
    TuningCheckCost {
        checks: CHECKS.load(Relaxed),
        copies: COPIES.load(Relaxed),
        refused_layout: r(Unchecked::Layout),
        too_big_root: r(Unchecked::TooBigRoot),
        too_big_table: r(Unchecked::TooBigTable),
        refused_arena: r(Unchecked::Arena),
        mib_copied: BYTES.load(Relaxed) >> 20,
        lost: LOST.load(Relaxed),
        draw_msaa: d[draws::Refusal::Msaa as usize],
        draw_depth_write: d[draws::Refusal::DepthWrite as usize],
        draw_open_query: d[draws::Refusal::OpenQuery as usize],
        draw_twin_state: d[draws::Refusal::TwinState as usize],
        draw_expanded_rects: d[draws::Refusal::ExpandedRects as usize],
        draw_args_written: d[draws::Refusal::ArgsWritten as usize],
        draw_other: d[draws::Refusal::Other as usize],
        draw_checks: draws::checks(),
    }
}

/// Event 878 with the run's counts so far; the other refusals in its note.
pub(crate) fn cost_event() {
    let quiet = CHECKS.load(Relaxed) == 0 && REFUSED.iter().all(|r| r.load(Relaxed) == 0) && draws::refusals().iter().all(|&n| n == 0);
    if !bb::running() || quiet && draws::arms() == 0 {
        return;
    }
    let (aux, p) = cost().event();
    // (2026-12-24: the pixel programs' run so far, which 878's words have no room for: in its note
    // and the meta `shader.tune.draws.run`, so a standing run proves what the session did.)
    let pixel = draws::run_line(crate::tune::siblings::draws_listed());
    if let Some(line) = &pixel {
        bb::set_meta("shader.tune.draws.run", line);
        tracing::info!("self-tuning pixel programs so far: {line}");
    }
    let others: Vec<String> = Unchecked::ALL
        .iter()
        .filter(|u| !matches!(u, Unchecked::Layout | Unchecked::TooBigRoot | Unchecked::TooBigTable | Unchecked::Arena))
        .filter_map(|u| {
            let n = REFUSED[usize::from(u.code())].load(Relaxed);
            (n > 0).then(|| format!("{} {n}", u.words()))
        })
        .chain(pixel)
        .collect();
    bb::event_raw(TuningCheckCost::KIND as u16, aux, bb::StrId::NONE, p, Some(&others.join(", ")));
}

/// The checks refused before anything was recorded, by [`Unchecked::code`], so far in the run
/// (p05-s3: the twin's window line names them).
pub(crate) fn refusals() -> [u64; 16] {
    std::array::from_fn(|i| REFUSED[i].load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// p05-s3 (u-twin §2 fix 4): the twin arms by its own switch, never with the tuning on (one
    /// gate), never a null pipeline; the tuning's own rule is unchanged.
    #[test]
    fn the_twin_arms_only_by_its_switch_and_stands_aside_for_the_tuning() {
        assert!(may_arm_twin(true, false, 0x1234));
        assert!(!may_arm_twin(false, false, 0x1234), "switch off");
        assert!(!may_arm_twin(true, true, 0x1234), "the tuning owns the gate");
        assert!(!may_arm_twin(true, false, 0));
        assert!(may_arm(true, 0x1234) && !may_arm(false, 0x1234));
        // Off (the default, and every card that is not AMD's) the twin's arm refuses.
        if !crate::amd_speed::shader_replace::p05s3_twin::on() && !crate::amd_speed::shader_replace::hand_twin::on() {
            assert!(!arm_twin(0x1234, 10));
            assert_ne!(ARMED.load(Relaxed), 0x1234);
        }
        // A replacement variant's tally says so; a tuning variant's and the twin's do not.
        assert!(!Tally::variant(0).replacement && !Tally::twin(true).replacement);
        assert_eq!(refusals().len(), 16);
    }

    /// Design-b3 §11, test 1: nothing armed is false for any pipeline, with no lock taken.
    #[test]
    fn wants_is_one_load_and_false_when_unarmed() {
        if ARMED.load(Relaxed) == 0 {
            for pso in [0usize, 1, 0xdead_beef, usize::MAX] {
                assert!(!wants(pso));
            }
        }
        assert!(!may_arm(true, 0));
    }

    /// Test 2: k = checks % occurrences last frame covers every occurrence, one check every
    /// `every` frames, none while one is in flight.
    #[test]
    fn occurrence_rotates_over_a_frames_dispatches() {
        let mut r = Rotation::new(3);
        let mut picked = Vec::new();
        for frame in 1..=40u64 {
            for k in 0..4u32 {
                if r.arrive(frame) {
                    picked.push((frame, k));
                    r.ended();
                }
            }
        }
        // The first frame knows no count yet (k 0); then every 3 frames, k = checks % 4.
        assert_eq!(&picked[..5], &[(1, 0), (4, 1), (7, 2), (10, 3), (13, 0)]);
        assert_eq!(r.covered(), (4, 4));
        // In flight: nothing else starts.
        let mut r = Rotation::new(1);
        assert!(r.arrive(1));
        assert!(!r.arrive(2) && !r.arrive(3));
        r.ended();
        assert!(r.arrive(4) || r.arrive(4));
    }

    /// Test 3: 200 compares over 3 scenes in this run, then 2 runs; one difference is final.
    #[test]
    fn verdict_needs_200_compares_3_scenes_2_runs_and_one_difference_is_forever() {
        let mut t = Tally::variant(0);
        for i in 0..PROVED_COMPARES {
            t.record(Outcome::Equal, i % 2);
        }
        assert_eq!(t.standing(), Standing::Checking, "2 scenes are not enough");
        t.record(Outcome::Equal, 7);
        assert_eq!(t.standing(), Standing::CheckedThisRun);
        assert_eq!(t.verdict(), Some(crate::tune::Verdict::CheckedThisRun));
        let mut second = Tally::variant(1);
        for i in 0..PROVED_COMPARES {
            second.record(Outcome::Equal, i % 3);
        }
        assert_eq!((second.standing(), second.verdict_code()), (Standing::Passed, 1));
        second.record(Outcome::Different { first: 0x55 }, 0);
        for _ in 0..1000 {
            second.record(Outcome::Equal, 9);
        }
        assert_eq!((second.standing(), second.first, second.verdict_code()), (Standing::Different, Some(0x55), 2));
        assert_eq!(second.verdict(), Some(crate::tune::Verdict::BadDifferent));
        // The twin check: 20 (40 with group-memory atomics) over 2 scenes; a difference is
        // "differs from itself".
        let mut twin = Tally::twin(true);
        for i in 0..TWIN_COMPARES {
            twin.record(Outcome::Equal, i % 2);
        }
        assert_eq!(twin.standing(), Standing::Checking);
        for _ in 0..TWIN_COMPARES {
            twin.record(Outcome::Equal, 1);
        }
        assert_eq!((twin.standing(), twin.verdict()), (Standing::TwinPassed, None));
        twin.record(Outcome::Different { first: 1 }, 0);
        assert_eq!(twin.standing(), Standing::Unchecked(Unchecked::Nondeterministic));
    }

    /// Test 4: a lost check is no pass; over 5% lost stops the checking.
    #[test]
    fn a_lost_check_is_no_pass_and_over_5_percent_stops_checking() {
        let mut t = Tally::variant(5);
        for i in 0..PROVED_COMPARES - 1 {
            t.record(Outcome::Equal, i % 3);
        }
        for _ in 0..10 {
            t.record(Outcome::Lost, 0);
        }
        assert_eq!(t.matched, PROVED_COMPARES - 1);
        assert_eq!(t.standing(), Standing::Checking, "10 of 209 lost is under 5%, and lost is no pass");
        for _ in 0..2 {
            t.record(Outcome::Lost, 0);
        }
        assert_eq!(t.standing(), Standing::Unchecked(Unchecked::Lost));
        assert_eq!(t.verdict(), Some(crate::tune::Verdict::BadRefused));
    }

    /// Test 9 (the gate half): with the tuning's machinery off, as on a card that is not AMD's
    /// with every NVIDIA switch off, nothing arms and the gate stays a load of 0.
    #[test]
    fn nvidia_off_never_arms() {
        assert!(!may_arm(false, 0x1234));
        if !crate::tune::on() {
            assert!(!arm(0x1234, EVERY));
            assert!(!wants(0x1234));
        }
    }

    #[test]
    fn the_unchecked_codes_fit_four_bits_and_are_distinct() {
        let mut seen = 0u16;
        for u in Unchecked::ALL {
            assert!((1..16).contains(&u.code()));
            assert_eq!(seen & 1 << u.code(), 0);
            seen |= 1 << u.code();
            assert!(!u.words().is_empty());
        }
        // The event's field holds it as written.
        let e = TuningCheck { verdict: 3, unchecked: Unchecked::Other.code(), program: 7, ..TuningCheck::default() };
        let (aux, p) = e.event();
        let rec = bb::EventRec { kind: TuningCheck::KIND as u16, aux, p, ..bb::EventRec::default() };
        assert_eq!(TuningCheck::of(&rec).unchecked, 15);
    }

    /// Review [b3] mod.rs:545: `carry` for the twin's key makes a twin tally, so a difference
    /// of the original from itself stays "differs from itself", never "different".
    #[test]
    fn a_carried_twin_key_is_a_twin_tally() {
        let mut t = carried(0, 1);
        assert!(t.twin);
        t.record(Outcome::Different { first: 1 }, 0);
        assert_eq!(t.standing(), Standing::Unchecked(Unchecked::Nondeterministic));
        assert_eq!(t.verdict(), None);
        let v = carried(5, 1);
        assert!(!v.twin && v.runs_before == 1);
    }

    /// Review [b3] check.rs:261: one seq a check, so consecutive checks use every ring place.
    #[test]
    fn consecutive_checks_use_every_ring_place() {
        let mut seq = 1;
        let places: std::collections::BTreeSet<u32> = (0..record::RING_CHECKS).map(|_| next_seq(&mut seq) % record::RING_CHECKS).collect();
        assert_eq!(places.len(), record::RING_CHECKS as usize);
        let mut seq = u32::MAX;
        assert_eq!((next_seq(&mut seq), next_seq(&mut seq)), (u32::MAX, 1));
    }

    /// Review [b3] record.rs:365: a check's slots are read only after its list's signal was
    /// reached; never before the list was sent.
    #[test]
    fn results_wait_for_the_lists_fence() {
        let f = (0, 9);
        assert!(!readable(None, |_| true));
        assert!(!readable(Some(f), |f| f.reached(|_| 8)));
        assert!(readable(Some(f), |f| f.reached(|_| 9)));
        // (A removed device's u64::MAX is no flight's end.)
        assert!(!readable(Some(f), |f| f.reached(|_| u64::MAX)));
    }

    /// Review [b3] mod.rs:425: a close waits for a check half-recorded before the session's
    /// objects go, and no new check starts on a closing session.
    #[test]
    fn a_close_waits_for_a_half_recorded_check() {
        OPEN_HALVES.fetch_add(1, Relaxed);
        CLOSING.store(true, Relaxed);
        assert!(!release_if_done());
        assert!(CLOSING.load(Relaxed), "released with a check half-recorded");
        assert!(with_session(|_, _| ()).is_none());
        // The second half comes (with no session in the tests: nothing to record on).
        assert!(finish_session(|_| ()).is_none());
        assert!(release_if_done());
        assert!(!CLOSING.load(Relaxed));
    }
}
