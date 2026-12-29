//! p04-s3 of the AMD speed plan: the copy out of a depth texture's colour twin into the depth
//! texture (`crate::host`'s `twin_out`) left out where nothing reads the depth texture,
//! `CMAC_AMD_TWIN_OUT_SKIP` (an AMD default since 2026-12-28, the phase 3 bundle, `=0` off; on
//! another card only as a trial typed by hand,
//! [`super::super::Switch`]). It replaces the plan row's proposed `CMAC_AMD_TWIN_REDIRECT`: C1 found
//! no reads to redirect (`research/speed-plan/exec/r2-p04s3-design.md`).
//!
//! Today [read in code]: a title barrier that takes a one-plane depth texture out of unordered
//! access records, right ahead of it, one `CopyResource` from its colour twin into it. For the 4K
//! depth texture of phase 15 (3840x2160, format 39) that is 33 MB a frame, 0.043 ms [measured, the
//! W0s2 CARD_TIMES twin row], and C1 counted no use of the texture but the twin's unordered access
//! (shader reads, copy sources, depth binds, other writes all 0 in 135 windows [measured,
//! `CMAC_TWIN_READERS`]). Every reader of the host depth texture there can be passes
//! `HostList::uses` or a title barrier entry [read in code: FSR/DLSS inputs, frame-gen input copies,
//! alias views, next-frame reads; CPU read-backs refuse depth textures].
//!
//! With the switch on, a depth texture is given a slot ([`MOST`]) at its first copy out when it
//! qualifies ([`qualify`]: the whole texture, one plane and no stencil, a twin a shader can reach,
//! outside the alias pool, at least 1920x1080). A slot learns first ([`LEARN`] copies out in a row
//! with only unordered access inside windows and only the window's own barrier entries, copied as
//! today); any other use or entry in that time rejects it for the run. Rejected and tripped slots
//! go on a done list that takes no room: tripped ones stay while their texture lives (a trip may be
//! inexact, so a texture trips at most once), rejected ones at most [`DONE_MOST`], the oldest
//! dropped first ([`trim`]; learning again copies as today: exact). A learning slot with no pure
//! copy out for [`IDLE`] frames is let go, and a full room gives the smallest learning slot up to a
//! bigger texture ([`room`]): a learning slot copies as today, so both are exact (2026-12-27, after
//! C5's 4 slots made at the load sat learning and the 3840x2160 copy out got no slot). An armed
//! slot is never let go: it is owed after its first skip, and only a reader point can give the
//! copy late; 4 armed textures gone quiet but alive would hold the room (not seen yet; the line's
//! per-slot part shows it). The TWINOUT line
//! says each slot and the window's rejects and trips by cause ([`Why`]). Armed, the copy out is left
//! out ([`at_out`]): the depth texture then lags the twin ("owed"). Every point a reader can show
//! up at looks for an owed slot first and records the copy late, ahead of the reader, with the
//! depth texture taken from the layout it is in to the copy's and back ([`Late`]):
//! - a use of the depth texture that is not unordered access inside a window, or unordered access
//!   outside one ([`at_use`], `HostList::uses`, before anything of the use is recorded);
//! - a title barrier entry on the depth texture that is not the window's own ([`entry`], in
//!   `crate::barriers`'s `title_groups` ahead of the call's barriers);
//! - a copy into the twin while it is owed ([`at_in`]): left out, the twin holds those bytes
//!   already (the copy would move the stale depth texture into it); a copy in that trips the slot
//!   (a range, another twin) gets the owed copy out recorded ahead of it.
//!
//! A discard (2026-12-28, order 66 roadmap row C1, T05-P2 as corrected by follow-up 2): a title
//! entry from or into UNDEFINED that is not the window's own opening (`Ev::Other { discard: true }`,
//! also the exit UAV -> UNDEFINED inside a window, which records no copy out today) keeps the
//! slot's mode (learning keeps its count, armed stays armed), closes the window and clears the owed
//! copy: the title dropped the contents, so nothing owed is kept. Before, a learning slot was
//! rejected and an armed one tripped on it, and the 3840x2160 slot never armed (C6: `rejected (a
//! discard)`). Counted for the flights ([`DiscardCounts`], [`DISCARD_EVENT`]): each discard's
//! title layout pair and whether a window was open, the cause of the next reject or trip after one,
//! and "use after a cleared discard" ([`use_after_cleared`]): any use but unordered access, or any
//! entry but one from UNDEFINED into unordered access, after a discard cleared an owed copy and
//! before the next copy out. It must read 0: else the title reads contents it declared undefined,
//! where with the switch off the host texture would still hold the copied bytes (a picture risk).
//!
//! A title entry behind a late copy that waits for nothing is made to wait for all, so its layout
//! change follows the copy ("widened"); no late copy is recorded from UNDEFINED (dropped contents,
//! nothing owed; counted).
//!
//! Each of them trips the slot: copied as today for the rest of the run. Two cases cannot be made
//! exact and are counted ("inexact"): a read inside a window after a write of the twin, and a read
//! after a discard; and a use on another list while the list of the slot's last entry is still
//! open ("raced"). Both must read 0 in the flights.
//!
//! Counted ([`window`]): the line `twin copy out skipped N ...` (tag TWINOUT, with the switch alone,
//! not W0-only) and the black box's [`EVENT`] every 5 s window with any count ([`worth_saying`]).
//! Off (`=0`, or another card with no trial typed) no slot is ever made, [`LIVE`] stays 0, and
//! every hook returns at one relaxed load with nothing: no lock, no allocation, no count, no log.
//! The recorded commands are today's; no shader, translation or cache key is touched.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};

use crate::resource::{HostTexture, Twin};

/// The switch.
pub(crate) const SWITCH: &str = "CMAC_AMD_TWIN_OUT_SKIP";

static SKIP: super::super::Switch = super::super::Switch::new(SWITCH);

/// The black box's `amd.twin_out_skipped` (927, the lane's overflow), one a 5 s window with a slot
/// or a copy out not taken: `aux` entries widened << 8 | owed copies out from UNDEFINED (each at
/// most 0xFF, [`aux`]); words: pack32(copies out left out, copies in left out);
/// pack32(late copies at a use, at a title barrier); pack32(discards, inexact);
/// pack16(learning << 8 | armed, tripped << 8 | rejected, raced, the window's frames).
pub(crate) const EVENT: u16 = 927;

/// The black box's `amd.twin_out_slots` (739, the registry's spare, 2026-12-27), with [`EVENT`]:
/// why the slots did not arm ([`slot_words`]).
pub(crate) const SLOTS_EVENT: u16 = 739;

/// Active slots (learning or armed) at most. Tripped and rejected ones are kept apart, on the done
/// list ([`DONE_MOST`]), so a texture is not learned again, and they take no room (2026-12-27: in
/// the C5 flights 4 slots made at the load held the room for good, and the 3840x2160 copy out got
/// "no slot" every frame).
pub(crate) const MOST: usize = 4;

/// Rejected slots kept at most; past it the oldest goes (its texture may be learned again: a
/// learning slot copies as today, so that is exact). Tripped slots are never dropped here: a trip
/// can be inexact, so a texture trips at most once a run; they go only with their texture.
pub(crate) const DONE_MOST: usize = 16;

/// Frames a learning slot may go with no pure copy out before it is let go (it copies as today, so
/// letting go is exact; the texture is given a slot again at its next copy out) [estimate: 2 s at
/// 60 fps; C5's 4 slots made at the load saw none for minutes].
pub(crate) const IDLE: u64 = 120;

/// Copies out in a row a slot sees with nothing but the window's own uses before it skips
/// [estimate: a second at 60 fps].
pub(crate) const LEARN: u32 = 60;

/// The smallest texture given a slot.
pub(crate) const MIN_SIZE: (u64, u32) = (1920, 1080);

/// Legacy state of a use through an unordered access view.
const UNORDERED_ACCESS: u32 = 0x8;

/// A host barrier side: layout, access, sync.
pub(crate) type Side = (u32, u32, u32);

/// Whether the switch is on (asked and an AMD card). One atomic load once the host device is made.
#[inline]
pub(crate) fn on() -> bool {
    SKIP.on()
}

// ---- the pure parts ----

/// What a slot does now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Copies out as today; the count of pure copies out in a row.
    Learning(u32),
    /// Copies out are left out.
    Armed,
    /// Armed once, then a reader or an entry it does not know: as today for the run.
    Tripped,
    /// A reader or an entry it does not know while learning: as today for the run.
    Rejected,
}

/// A slot's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct State {
    pub(crate) mode: Mode,
    /// The depth texture is in unordered access (between the entry into it and the copy out).
    pub(crate) window: bool,
    /// The depth texture lags the twin: a copy out was left out (Armed only).
    pub(crate) owed: bool,
    /// Unordered access in this window (the twin may hold other bytes than at its start).
    pub(crate) written: bool,
    /// This window opened with a discard.
    pub(crate) discarded: bool,
    /// A discard (`Ev::Other { discard: true }`) cleared an owed copy out, and no copy out came
    /// since: the host depth texture is older than it would be with the switch off
    /// ([`use_after_cleared`]).
    pub(crate) cleared: bool,
}

impl State {
    /// A slot made at a copy out (copied as today).
    pub(crate) const fn made() -> Self {
        State { mode: Mode::Learning(0), window: false, owed: false, written: false, discarded: false, cleared: false }
    }
}

/// What a slot sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ev {
    /// `twin_out` of the whole twin, its entry seen on the same list.
    Out,
    /// `twin_out` with no entry seen for it, or of a range, or of another twin.
    OutUnseen,
    /// p04-a1 left out both the copy in and this copy out (`twin_skip::at_out` skip).
    OutElsewhere,
    /// An entry into unordered access; `discard`: from UNDEFINED.
    Open { discard: bool },
    /// An entry from unordered access to unordered access.
    Keep,
    /// Any other entry; `discard`: from UNDEFINED (the title drops the contents).
    Other { discard: bool },
    /// A copy out's own entry with no `twin_out` behind it before the next event: stepped exactly
    /// as `Other { discard: false }`, told apart for [`Why`] only.
    Orphan,
    /// A use through `HostList::uses`; `uav`: unordered access alone.
    Use { uav: bool },
    /// `twin_in`: the copy into the twin behind an entry into unordered access.
    In,
}

/// What the caller does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    /// Nothing: on as today.
    None,
    /// At a copy out: today's copy.
    Copy,
    /// At a copy out: nothing recorded.
    Skip,
    /// At a copy in: nothing recorded (the twin holds those bytes).
    LeaveIn,
    /// The owed copy out, recorded now, ahead of what comes.
    Late,
}

/// A slot's next state for `ev`, what to do, and whether the result is not exact. Pure.
///
/// A discard that is not the window's own opening (`Ev::Other { discard: true }`) keeps a learning
/// or armed slot's mode, closes the window and clears the owed copy (2026-12-28, roadmap row C1):
/// the title dropped the contents. A copy out (`Out`, `OutUnseen`) ends [`State::cleared`].
pub(crate) fn step(s: State, ev: Ev) -> (State, Act, bool) {
    let (mut next, act, inexact) = step_mode(s, ev);
    if matches!(ev, Ev::Out | Ev::OutUnseen) {
        next.cleared = false;
    }
    (next, act, inexact)
}

/// Whether `ev` on a slot in state `s` is a use after a cleared discard: [`State::cleared`], and a
/// use that is not unordered access, a copy in, or an entry other than from UNDEFINED into
/// unordered access (a keep inside a window is the window's own). Must never be true in a flight.
/// Pure.
pub(crate) fn use_after_cleared(s: State, ev: Ev) -> bool {
    s.cleared
        && match ev {
            Ev::Out | Ev::OutUnseen | Ev::OutElsewhere => false,
            Ev::Open { discard: true } | Ev::Use { uav: true } => false,
            Ev::Keep => !s.window,
            Ev::Open { discard: false } | Ev::Other { .. } | Ev::Orphan | Ev::Use { uav: false } | Ev::In => true,
        }
}

fn step_mode(s: State, ev: Ev) -> (State, Act, bool) {
    let closed = State { window: false, written: false, discarded: false, ..s };
    match s.mode {
        Mode::Tripped | Mode::Rejected => {
            let act = if matches!(ev, Ev::Out | Ev::OutUnseen) { Act::Copy } else { Act::None };
            (s, act, false)
        }
        Mode::Learning(n) => {
            let reject = |act| (State { mode: Mode::Rejected, owed: false, ..s }, act, false);
            match ev {
                Ev::Out | Ev::OutElsewhere if s.window => {
                    let mode = if n + 1 >= LEARN { Mode::Armed } else { Mode::Learning(n + 1) };
                    let act = if ev == Ev::Out { Act::Copy } else { Act::None };
                    (State { mode, ..closed }, act, false)
                }
                Ev::Out | Ev::OutUnseen => reject(Act::Copy),
                Ev::OutElsewhere => reject(Act::None),
                Ev::Open { discard } if !s.window => {
                    (State { window: true, written: false, discarded: discard, ..s }, Act::None, false)
                }
                Ev::Keep if s.window => (s, Act::None, false),
                Ev::Use { uav: true } if s.window => (State { written: true, ..s }, Act::None, false),
                Ev::In => (s, Act::None, false),
                // (The title drops the contents: the count is kept, the window closes; a learning
                // slot copies as today, so nothing is owed.)
                Ev::Other { discard: true } => (State { owed: false, ..closed }, Act::None, false),
                _ => reject(Act::None),
            }
        }
        Mode::Armed => match ev {
            Ev::Out if s.window => (State { owed: true, ..closed }, Act::Skip, false),
            // (The copy out as today gives the depth texture the twin's bytes: exact.)
            Ev::Out | Ev::OutUnseen => (State { mode: Mode::Tripped, owed: false, ..closed }, Act::Copy, false),
            // (p04-a1 left the pair out: the bytes are where they were, owed or not.)
            Ev::OutElsewhere if s.window => (closed, Act::None, false),
            Ev::Open { discard } if !s.window => {
                (State { window: true, written: false, discarded: discard, ..s }, Act::None, false)
            }
            Ev::Keep if s.window => (s, Act::None, false),
            Ev::Use { uav: true } if s.window => (State { written: true, ..s }, Act::None, false),
            Ev::In => {
                let act = if s.window && s.owed && !s.written { Act::LeaveIn } else { Act::None };
                (s, act, false)
            }
            // (The title drops the contents: nothing owed to give. Stays armed, the window closes;
            // a use before the next copy out is counted, `use_after_cleared`.)
            Ev::Other { discard: true } => {
                (State { owed: false, cleared: s.owed || s.cleared, ..closed }, Act::None, false)
            }
            _ => trip(s),
        },
    }
}

/// An armed slot trips: the owed copy recorded now where the twin still holds its bytes.
fn trip(s: State) -> (State, Act, bool) {
    let tripped = State { mode: Mode::Tripped, owed: false, ..s };
    if !s.owed {
        // (The depth texture holds what it holds today.)
        return (tripped, Act::None, false);
    }
    if s.window && s.written {
        // (The twin was written since: the bytes the copy out would have given are gone.)
        return (tripped, Act::None, true);
    }
    (tripped, Act::Late, s.window && s.discarded)
}

/// Why a slot was rejected (learning) or tripped (armed): the event that did it, in the order of
/// the counts ([`Counts::rejects`], [`Counts::trips`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// A copy out of the whole twin with no window open.
    OutNoWindow,
    /// A copy out with no entry seen for it on its list, or of a range, or of another twin.
    OutUnseen,
    /// p04-a1 left the pair out with no window open.
    ElsewhereNoWindow,
    /// An entry into unordered access while a window is open.
    SecondOpen,
    /// An entry from unordered access to unordered access with no window open.
    KeepNoWindow,
    /// A use through unordered access with no window open.
    UavNoWindow,
    /// A use that is not unordered access alone (a read, a copy, a depth bind).
    Read,
    /// Any other title entry, a range, or a copy in of a range or another twin.
    Entry,
    /// A copy out's own entry with no copy out behind it.
    Orphan,
    /// An entry from or into UNDEFINED (the title drops the contents). Not given since
    /// 2026-12-28: a discard keeps the slot's mode ([`step`]); kept for the counts' order.
    Discard,
}

impl Why {
    pub(crate) const ALL: [Why; 10] = [
        Why::OutNoWindow,
        Why::OutUnseen,
        Why::ElsewhereNoWindow,
        Why::SecondOpen,
        Why::KeepNoWindow,
        Why::UavNoWindow,
        Why::Read,
        Why::Entry,
        Why::Orphan,
        Why::Discard,
    ];

    /// For the TWINOUT line.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Why::OutNoWindow => "out with no window",
            Why::OutUnseen => "out unseen",
            Why::ElsewhereNoWindow => "pair left out with no window",
            Why::SecondOpen => "second open",
            Why::KeepNoWindow => "keep with no window",
            Why::UavNoWindow => "unordered access with no window",
            Why::Read => "a read",
            Why::Entry => "an entry",
            Why::Orphan => "out's entry with no out",
            Why::Discard => "a discard",
        }
    }
}

/// Why `ev` on a slot in state `s` ends its learning or trips it: the cause [`step`] acted on. Only
/// asked where `step` moved the slot to `Rejected` or `Tripped`. Pure.
pub(crate) fn why(s: State, ev: Ev) -> Why {
    match ev {
        Ev::Out if !s.window => Why::OutNoWindow,
        Ev::Out | Ev::OutUnseen => Why::OutUnseen,
        Ev::OutElsewhere => Why::ElsewhereNoWindow,
        Ev::Open { .. } => Why::SecondOpen,
        Ev::Keep => Why::KeepNoWindow,
        Ev::Use { uav: true } => Why::UavNoWindow,
        Ev::Use { uav: false } => Why::Read,
        Ev::Other { discard: false } | Ev::In => Why::Entry,
        Ev::Orphan => Why::Orphan,
        Ev::Other { discard: true } => Why::Discard,
    }
}

/// Where a texture that qualifies goes when the active slots are full or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Room {
    /// Below [`MOST`] active slots: a new slot.
    Free,
    /// Full; the learning slot at this index of all the slots (the smallest, smaller than the new
    /// texture; the first of equals) is let go for it (a learning slot copies as today: exact).
    Give(usize),
    /// Full of armed slots or of learning ones at least as big.
    Full,
}

/// The room decision for a texture of `pixels`, from every slot's mode and pixels in order (done
/// slots take no room and are never given up; armed ones are never given up). No allocation. Pure.
pub(crate) fn room(slots: impl IntoIterator<Item = (Mode, u64)>, pixels: u64) -> Room {
    let mut active = 0;
    let mut smallest: Option<(u64, usize)> = None;
    for (i, (mode, p)) in slots.into_iter().enumerate() {
        match mode {
            Mode::Learning(_) => {
                active += 1;
                if smallest.is_none_or(|(s, _)| p < s) {
                    smallest = Some((p, i));
                }
            }
            Mode::Armed => active += 1,
            Mode::Tripped | Mode::Rejected => {}
        }
    }
    if active < MOST {
        return Room::Free;
    }
    match smallest {
        Some((p, i)) if p < pixels => Room::Give(i),
        _ => Room::Full,
    }
}

/// Which slots the done-list trim keeps, from every slot's mode in order (the order they were
/// made): past [`DONE_MOST`] rejected slots the oldest rejected ones go; active and tripped slots
/// always stay (a tripped texture is never learned again while it lives). Pure.
pub(crate) fn trim(modes: &[Mode]) -> Vec<bool> {
    let rejected = modes.iter().filter(|m| **m == Mode::Rejected).count();
    let mut over = rejected.saturating_sub(DONE_MOST);
    modes
        .iter()
        .map(|m| {
            if over > 0 && *m == Mode::Rejected {
                over -= 1;
                return false;
            }
            true
        })
        .collect()
}

/// Whether a step from mode `was` to `now` restarts a slot's idle clock ([`let_go`]): a pure copy
/// out while learning, or arming. Pure.
pub(crate) const fn since_moves(was: Mode, now: Mode) -> bool {
    match (was, now) {
        (Mode::Learning(n), Mode::Learning(m)) => m > n,
        (Mode::Learning(_), Mode::Armed) => true,
        _ => false,
    }
}

/// Whether a learning slot whose last pure copy out (or making) was at frame `since` is let go at
/// frame `now`. Armed, tripped and rejected slots never are here. Pure.
pub(crate) const fn let_go(mode: Mode, since: u64, now: u64) -> bool {
    matches!(mode, Mode::Learning(_)) && now.saturating_sub(since) > IDLE
}

/// A title barrier entry on a slot's depth texture, from its title layouts and whether it names
/// the whole texture: the event, or `None` for the copy out's own entry (seen at `twin_out`). Pure.
pub(crate) fn classify(layout: [u32; 2], whole: bool) -> Option<Ev> {
    use crate::barriers::{LAYOUT_UNDEFINED as U, LAYOUT_UNORDERED_ACCESS as UAV};
    let [from, to] = layout;
    if !whole {
        return Some(Ev::Other { discard: false });
    }
    Some(match (from, to) {
        (UAV, UAV) => Ev::Keep,
        (U, UAV) => Ev::Open { discard: true },
        (_, UAV) => Ev::Open { discard: false },
        (UAV, t) if t != U => return None,
        // (From or into UNDEFINED: the title drops the contents, nothing owed is kept.)
        (f, t) => Ev::Other { discard: f == U || t == U },
    })
}

/// Why a copy out was not given a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotTaken {
    Range,
    Plane,
    Idle,
    Pooled,
    Small,
    Room,
}

/// Whether a copy out's texture is given a slot. Pure.
pub(crate) fn qualify(whole: bool, stencil_or_plane: bool, idle: bool, pooled: bool, size: (u64, u32), room: bool) -> Result<(), NotTaken> {
    if !whole {
        Err(NotTaken::Range)
    } else if stencil_or_plane {
        Err(NotTaken::Plane)
    } else if idle {
        Err(NotTaken::Idle)
    } else if pooled {
        Err(NotTaken::Pooled)
    } else if size.0 < MIN_SIZE.0 || size.1 < MIN_SIZE.1 {
        Err(NotTaken::Small)
    } else if !room {
        Err(NotTaken::Room)
    } else {
        Ok(())
    }
}

/// Whether `at_out` goes past its first load: a slot live, or the switch on to make one. Pure.
pub(crate) const fn out_looks(live: usize, on: bool) -> bool {
    live != 0 || on
}

// ---- the slots ----

/// A copy out owed, to record now ([`crate::host`]'s `twin_out_late`): the depth texture taken
/// from `before` (the layout it is in) to the copy's and back around today's copy out.
pub(crate) struct Late {
    pub(crate) depth: Arc<HostTexture>,
    pub(crate) twin: Arc<Twin>,
    pub(crate) before: Side,
}

struct Slot {
    /// The depth texture's host texture (raw).
    key: usize,
    depth: Weak<HostTexture>,
    twin: Weak<Twin>,
    state: State,
    /// Where the depth texture is after the last entry seen.
    cur: Side,
    /// The copy out's entry seen in `title_groups`, for `twin_out` next: its list, before side.
    pending: Option<(usize, Side)>,
    /// The list of the last entry, and whether it is still open.
    last_list: usize,
    last_open: bool,
    /// The depth texture's width and height (for the line, and the room's [`room`]).
    size: (u64, u32),
    /// The frame ([`FRAME_NO`]) of the slot's making or its last pure copy out ([`let_go`]).
    since: u64,
    /// Why it was rejected or tripped.
    why: Option<Why>,
    /// A discard was kept since the slot's last reject or trip: the next one is counted in
    /// [`AFTER_REJECTS`] / [`AFTER_TRIPS`].
    after_discard: bool,
}

impl Slot {
    fn active(&self) -> bool {
        matches!(self.state.mode, Mode::Learning(_) | Mode::Armed)
    }

    fn pixels(&self) -> u64 {
        self.size.0 * u64::from(self.size.1)
    }

    fn is(&self, depth: &Arc<HostTexture>) -> bool {
        Weak::as_ptr(&self.depth) == Arc::as_ptr(depth)
    }
}

static SLOTS: Mutex<Vec<Slot>> = Mutex::new(Vec::new());

/// Active slots (learning or armed): every hook's first load, 0 whenever the switch is off.
static LIVE: AtomicUsize = AtomicUsize::new(0);

/// The active slots' depth textures (0 for none): a use of another returns without the lock.
static KEYS: [AtomicUsize; MOST] = [const { AtomicUsize::new(0) }; MOST];

/// The lists of the active slots' last entries while open (0 for none), for the close.
static OPEN: [AtomicUsize; MOST] = [const { AtomicUsize::new(0) }; MOST];

static SKIPPED: AtomicU64 = AtomicU64::new(0);
static ARMED_OUTS: AtomicU64 = AtomicU64::new(0);
static INS_LEFT: AtomicU64 = AtomicU64::new(0);
static LATE_USE: AtomicU64 = AtomicU64::new(0);
static LATE_BARRIER: AtomicU64 = AtomicU64::new(0);
static DISCARDS: AtomicU64 = AtomicU64::new(0);
static INEXACT: AtomicU64 = AtomicU64::new(0);
static RACED: AtomicU64 = AtomicU64::new(0);
/// Title entries behind a late copy out that waited for nothing, made to wait for all.
static WIDENED: AtomicU64 = AtomicU64::new(0);
/// Owed copies out not recorded because the depth texture was in UNDEFINED (dropped contents).
static UNDEFINED: AtomicU64 = AtomicU64::new(0);
static NOT: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
static FRAMES: AtomicU64 = AtomicU64::new(0);
/// Frames since the switch came on, never reset (the learning slots' idle clock).
static FRAME_NO: AtomicU64 = AtomicU64::new(0);
/// The window's rejects and trips by [`Why`].
static REJECTS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
static TRIPS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
/// Learning slots let go idle ([`let_go`]), given up to a bigger texture ([`Room::Give`]), and done
/// slots dropped past [`DONE_MOST`].
static LET_GO: AtomicU64 = AtomicU64::new(0);
static GIVEN: AtomicU64 = AtomicU64::new(0);
static DONE_DROPPED: AtomicU64 = AtomicU64::new(0);
/// Discards kept ([`step`], 2026-12-28): with no window open, inside one; of them, the ones that
/// cleared an owed copy out.
static KEPT_OUTSIDE: AtomicU64 = AtomicU64::new(0);
static KEPT_INSIDE: AtomicU64 = AtomicU64::new(0);
static KEPT_CLEARED: AtomicU64 = AtomicU64::new(0);
/// Uses after a cleared discard ([`use_after_cleared`]): must read 0.
static USE_AFTER: AtomicU64 = AtomicU64::new(0);
/// The cause of the first reject or trip after a kept discard, by [`Why`].
static AFTER_REJECTS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
static AFTER_TRIPS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// Distinct discard layout pairs kept a window at most; more are counted in
/// [`DiscardCounts::pairs_other`].
pub(crate) const PAIRS_MOST: usize = 6;

/// A discard's title layouts (from, to), whether a window was open, and its count (0: empty).
pub(crate) type Pair = (u32, u32, bool, u64);

/// The window's discard layout pairs and the ones past [`PAIRS_MOST`] (only reached with a slot
/// active, at a discard: rare).
static PAIRS: Mutex<([Pair; PAIRS_MOST], u64)> = Mutex::new(([(0, 0, false, 0); PAIRS_MOST], 0));

/// Counts one discard of title layouts `layout`, `inside` a window or not, in `pairs` (past
/// [`PAIRS_MOST`] distinct ones, in `other`). Pure.
pub(crate) fn add_pair(pairs: &mut [Pair; PAIRS_MOST], other: &mut u64, layout: [u32; 2], inside: bool) {
    let [from, to] = layout;
    if let Some(p) = pairs.iter_mut().find(|p| p.3 != 0 && (p.0, p.1, p.2) == (from, to, inside)) {
        p.3 += 1;
    } else if let Some(p) = pairs.iter_mut().find(|p| p.3 == 0) {
        *p = (from, to, inside, 1);
    } else {
        *other += 1;
    }
}

fn slots() -> std::sync::MutexGuard<'static, Vec<Slot>> {
    SLOTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// After a change of the slots (their lock held): the quick look's keys, open lists and count.
fn mirror(slots: &[Slot]) {
    let mut active = slots.iter().filter(|s| s.active());
    let mut live = 0;
    for (key, open) in KEYS.iter().zip(&OPEN) {
        match active.next() {
            Some(s) => {
                live += 1;
                key.store(s.key, Relaxed);
                open.store(if s.last_open { s.last_list } else { 0 }, Relaxed);
            }
            None => {
                key.store(0, Relaxed);
                open.store(0, Relaxed);
            }
        }
    }
    LIVE.store(live, Relaxed);
}

fn raw(depth: &HostTexture) -> usize {
    windows::core::Interface::as_raw(&depth.texture) as usize
}

/// Whether any slot is active (`crate::barriers`'s `Read::texture` keeps the entries of twinned
/// textures for [`entry`] only then). One relaxed load.
#[inline]
pub(crate) fn live() -> bool {
    LIVE.load(Relaxed) != 0
}

/// Whether `depth` has an active slot: the count first, then the keys, with no lock.
#[inline]
fn looked(depth: &HostTexture) -> bool {
    LIVE.load(Relaxed) != 0 && {
        let key = raw(depth);
        KEYS.iter().any(|k| k.load(Relaxed) == key)
    }
}

/// Whether an owed copy out can be recorded from host side `before`: not from UNDEFINED (the
/// contents are dropped there, nothing is owed, and a barrier back into UNDEFINED is invalid).
/// Pure.
pub(crate) fn late_from(before: Side) -> bool {
    before.0 != crate::barriers::LAYOUT_UNDEFINED
}

/// The owed copy out for `act` (a `Late` from [`step`]), from `before`: `None` when not owed, its
/// twin freed, or `before` is UNDEFINED (counted in [`UNDEFINED`]; an entry from UNDEFINED into
/// unordered access is counted in the discards by [`stepped`] already).
fn late_of(slot: &Slot, act: Act, depth: &Arc<HostTexture>, before: Side) -> Option<Late> {
    if act != Act::Late {
        return None;
    }
    if !late_from(before) {
        UNDEFINED.fetch_add(1, Relaxed);
        return None;
    }
    slot.twin.upgrade().map(|twin| Late { depth: depth.clone(), twin, before })
}

/// `crate::barriers`'s `Read::out_skip_entries`: a title entry behind a late copy out that waited
/// for nothing was made to wait for all. Only reached with a slot active.
pub(crate) fn widened() {
    WIDENED.fetch_add(1, Relaxed);
}

/// A slot's step, counted: a trip on another list than the still open one of the last entry is
/// raced, and the inexact ones.
fn stepped(slot: &mut Slot, list: usize, ev: Ev) -> Act {
    let was = slot.state.mode;
    let before = slot.state;
    USE_AFTER.fetch_add(u64::from(use_after_cleared(before, ev)), Relaxed);
    let (state, act, inexact) = step(slot.state, ev);
    slot.state = state;
    if matches!(ev, Ev::Other { discard: true }) && matches!(state.mode, Mode::Learning(_) | Mode::Armed) {
        slot.after_discard = true;
        let at = if before.window { &KEPT_INSIDE } else { &KEPT_OUTSIDE };
        at.fetch_add(1, Relaxed);
        KEPT_CLEARED.fetch_add(u64::from(before.owed), Relaxed);
    }
    if since_moves(was, state.mode) {
        slot.since = FRAME_NO.load(Relaxed);
    }
    match (was, state.mode) {
        (Mode::Learning(_), Mode::Rejected) => {
            let cause = why(before, ev);
            slot.why = Some(cause);
            REJECTS[cause as usize].fetch_add(1, Relaxed);
            if std::mem::take(&mut slot.after_discard) {
                AFTER_REJECTS[cause as usize].fetch_add(1, Relaxed);
            }
        }
        (Mode::Armed, Mode::Tripped) => {
            let cause = why(before, ev);
            slot.why = Some(cause);
            TRIPS[cause as usize].fetch_add(1, Relaxed);
            if std::mem::take(&mut slot.after_discard) {
                AFTER_TRIPS[cause as usize].fetch_add(1, Relaxed);
            }
        }
        _ => {}
    }
    if was == Mode::Armed && state.mode == Mode::Tripped {
        let raced = slot.last_open && slot.last_list != list && !matches!(ev, Ev::Out | Ev::OutUnseen | Ev::OutElsewhere);
        RACED.fetch_add(u64::from(raced), Relaxed);
        INEXACT.fetch_add(u64::from(inexact), Relaxed);
    }
    if was == Mode::Armed && matches!(ev, Ev::Open { discard: true }) {
        DISCARDS.fetch_add(1, Relaxed);
    }
    act
}

/// `crate::host`'s `twin_out` (hook request), behind p04-a1's match: true when the copy out of
/// `sub` of `twin` into `depth` on list `list` is left out (record nothing, return). Off it answers
/// false at its first loads.
#[inline]
pub(crate) fn at_out(list: usize, depth: &Arc<HostTexture>, twin: &Arc<Twin>, sub: [u32; 6]) -> bool {
    if !out_looks(LIVE.load(Relaxed), on()) {
        return false;
    }
    out_slow(list, depth, twin, sub)
}

#[cold]
fn out_slow(list: usize, depth: &Arc<HostTexture>, twin: &Arc<Twin>, sub: [u32; 6]) -> bool {
    let whole = sub == crate::barriers::WHOLE;
    let mut slots = slots();
    let key = raw(depth);
    // (A texture freed since: its slot goes, and a new one at its address may be taken.)
    let had = slots.len();
    slots.retain(|s| s.key != key || s.is(depth));
    if slots.len() != had {
        mirror(&slots);
    }
    if let Some(slot) = slots.iter_mut().find(|s| s.is(depth)) {
        let seen = slot.pending.take();
        let ev = if whole && Weak::as_ptr(&slot.twin) == Arc::as_ptr(twin) && seen.is_some_and(|(l, _)| l == list) {
            Ev::Out
        } else {
            Ev::OutUnseen
        };
        let armed = slot.state.mode == Mode::Armed;
        let act = stepped(slot, list, ev);
        ARMED_OUTS.fetch_add(u64::from(armed), Relaxed);
        slot.last_list = list;
        slot.last_open = true;
        mirror(&slots);
        if act == Act::Skip {
            SKIPPED.fetch_add(1, Relaxed);
            drop(slots);
            // (`CMAC_TWIN_READERS`, a measurement: the uses after it are counted as after a copy out.)
            if crate::twinreaders::on() {
                crate::twinreaders::out(depth, twin);
            }
            return true;
        }
        return false;
    }
    if !on() {
        return false;
    }
    let size = if whole && twin.through.is_none() && !twin.has_plane() {
        // SAFETY: a plain query of a live texture.
        let d = unsafe { depth.texture.GetDesc() };
        (d.Width, d.Height)
    } else {
        (0, 0)
    };
    // (The cheap checks first; the room is last in `qualify`'s order, so asking it only past them
    // counts the same.)
    let plane = twin.through.is_some() || twin.has_plane();
    let mut fit = qualify(whole, plane, crate::twingate::idle(twin), depth.pooled(), size, true);
    // (The room counts the active slots alone; done ones are kept apart. A learning slot of a
    // smaller texture is given up for a bigger one: it copies as today, so that is exact.)
    let mut space = Room::Free;
    if fit.is_ok() {
        space = room(slots.iter().map(|s| (s.state.mode, s.pixels())), size.0 * u64::from(size.1));
        if space == Room::Full {
            fit = Err(NotTaken::Room);
        }
    }
    if let Err(why) = fit {
        NOT[why as usize].fetch_add(1, Relaxed);
        return false;
    }
    if let Room::Give(at) = space {
        slots.remove(at);
        GIVEN.fetch_add(1, Relaxed);
    }
    slots.push(Slot {
        key,
        depth: Arc::downgrade(depth),
        twin: Arc::downgrade(twin),
        state: State::made(),
        cur: (crate::barriers::LAYOUT_COMMON, crate::barriers::ACCESS_COMMON, crate::barriers::SYNC_ALL),
        pending: None,
        last_list: list,
        last_open: true,
        size,
        since: FRAME_NO.load(Relaxed),
        why: None,
        after_discard: false,
    });
    mirror(&slots);
    false
}

/// `crate::host`'s `twin_out`, in p04-a1's arm that leaves the pair out: the slot sees its copy
/// out handled. `Some` owed copy to record now where the slot trips. One load with no slot.
#[inline]
pub(crate) fn out_elsewhere(list: usize, depth: &Arc<HostTexture>) -> Option<Late> {
    if !looked(depth) {
        return None;
    }
    let mut slots = slots();
    let slot = slots.iter_mut().find(|s| s.is(depth))?;
    let before = slot.pending.take().map_or(slot.cur, |(_, b)| b);
    let act = stepped(slot, list, Ev::OutElsewhere);
    let late = late_of(slot, act, depth, before);
    mirror(&slots);
    LATE_BARRIER.fetch_add(u64::from(late.is_some()), Relaxed);
    late
}

/// `crate::host`'s `twin_in` (hook request), first thing, ahead of p04-a1's `defer`: true when the
/// copy of `depth` into `twin` is left out (the twin holds the bytes owed to the depth texture);
/// else `Some` owed copy out where the slot trips here (a range, or another twin), to record
/// ahead of the copy in, so the copy in does not move the stale depth texture into the twin
/// (counted with the late copies at a title barrier). One load with no slot.
#[inline]
pub(crate) fn at_in(list: usize, depth: &Arc<HostTexture>, twin: &Arc<Twin>, sub: [u32; 6]) -> (bool, Option<Late>) {
    if !looked(depth) {
        return (false, None);
    }
    let mut slots = slots();
    let Some(slot) = slots.iter_mut().find(|s| s.is(depth)) else { return (false, None) };
    let ev = if sub == crate::barriers::WHOLE && Weak::as_ptr(&slot.twin) == Arc::as_ptr(twin) {
        Ev::In
    } else {
        Ev::Other { discard: false }
    };
    let act = stepped(slot, list, ev);
    let before = slot.cur;
    let late = late_of(slot, act, depth, before);
    mirror(&slots);
    let left = act == Act::LeaveIn;
    INS_LEFT.fetch_add(u64::from(left), Relaxed);
    LATE_BARRIER.fetch_add(u64::from(late.is_some()), Relaxed);
    (left, late)
}

/// `crate::barriers`'s `Read::out_skip_entries` (in `title_groups`, ahead of the copies out and
/// the call's barriers): one title entry on a twinned depth texture, its title layouts, its host
/// sides and whether it names the whole texture. `Some` owed copy to record now, ahead of the
/// call's barriers (the depth texture in `before`). One load with no slot.
pub(crate) fn entry(list: usize, depth: &Arc<HostTexture>, layout: [u32; 2], before: Side, after: Side, whole: bool) -> Option<Late> {
    if !looked(depth) {
        return None;
    }
    let mut slots = slots();
    let slot = slots.iter_mut().find(|s| s.is(depth))?;
    let late = match classify(layout, whole) {
        None => {
            // (The copy out's own entry: `twin_out` steps the slot next.)
            slot.pending = Some((list, before));
            None
        }
        Some(ev) => {
            // (A copy out's entry with no `twin_out` behind it: the slot does not know the bytes.)
            let ev = if slot.pending.take().is_some() { Ev::Orphan } else { ev };
            if ev == (Ev::Other { discard: true }) {
                let mut pairs = PAIRS.lock().unwrap_or_else(|e| e.into_inner());
                let (pairs, other) = &mut *pairs;
                add_pair(pairs, other, layout, slot.state.window);
            }
            let act = stepped(slot, list, ev);
            late_of(slot, act, depth, before)
        }
    };
    slot.cur = after;
    slot.last_list = list;
    slot.last_open = true;
    mirror(&slots);
    LATE_BARRIER.fetch_add(u64::from(late.is_some()), Relaxed);
    late
}

/// `crate::host`'s `HostList::uses` (hook request), behind p04-a1's held copies: a use of host
/// texture `copy` on `list` asking legacy state `wanted`. `Some` owed copy to record now, ahead of
/// the use. One load with no slot, and a scan of [`MOST`] keys with one.
#[inline]
pub(crate) fn at_use(list: usize, copy: &Arc<HostTexture>, wanted: u32) -> Option<Late> {
    if !looked(copy) {
        return None;
    }
    use_slow(list, copy, wanted)
}

#[cold]
fn use_slow(list: usize, copy: &Arc<HostTexture>, wanted: u32) -> Option<Late> {
    let mut slots = slots();
    let slot = slots.iter_mut().find(|s| s.is(copy))?;
    let ev = if slot.pending.take().is_some() { Ev::Orphan } else { Ev::Use { uav: wanted == UNORDERED_ACCESS } };
    let act = stepped(slot, list, ev);
    let before = slot.cur;
    let late = late_of(slot, act, copy, before);
    mirror(&slots);
    LATE_USE.fetch_add(u64::from(late.is_some()), Relaxed);
    late
}

/// `crate::host`'s `HostList::prepare_close` and `close_native` (hook requests): the list `list`
/// closes; a slot whose last entry it holds is no longer raced. One load with no slot.
#[inline]
pub(crate) fn at_close(list: usize) {
    if LIVE.load(Relaxed) == 0 || !OPEN.iter().any(|o| o.load(Relaxed) == list) {
        return;
    }
    let mut slots = slots();
    for slot in slots.iter_mut().filter(|s| s.last_list == list) {
        slot.last_open = false;
    }
    mirror(&slots);
}

/// A title present (through `rt_post_frame`): counted while the switch is on; slots of freed
/// textures go, learning slots idle past [`IDLE`] frames are let go (exact: they copy as today),
/// and the rejected slots are kept to [`DONE_MOST`] (oldest first, [`trim`]; tripped ones stay
/// while their texture lives), whether or not a slot is active.
pub(crate) fn frame() {
    if !on() {
        return;
    }
    FRAMES.fetch_add(1, Relaxed);
    let now = FRAME_NO.fetch_add(1, Relaxed) + 1;
    let mut slots = slots();
    if slots.is_empty() {
        return;
    }
    let before = slots.len();
    slots.retain(|s| {
        if s.depth.strong_count() == 0 {
            return false;
        }
        let idle = let_go(s.state.mode, s.since, now);
        LET_GO.fetch_add(u64::from(idle), Relaxed);
        !idle
    });
    // (The oldest first: the slots are in the order they were made. The modes are gathered only
    // past the limit.)
    if slots.iter().filter(|s| s.state.mode == Mode::Rejected).count() > DONE_MOST {
        let modes: Vec<Mode> = slots.iter().map(|s| s.state.mode).collect();
        let mut keep = trim(&modes).into_iter();
        let had = slots.len();
        slots.retain(|_| keep.next().unwrap_or(true));
        DONE_DROPPED.fetch_add((had - slots.len()) as u64, Relaxed);
    }
    if slots.len() != before {
        mirror(&slots);
    }
}

/// The window's counts, taken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub skipped: u64,
    pub armed_outs: u64,
    pub ins_left: u64,
    pub late_use: u64,
    pub late_barrier: u64,
    pub discards: u64,
    pub inexact: u64,
    pub raced: u64,
    /// Title entries behind a late copy out made to wait (sync NONE to ALL).
    pub widened: u64,
    /// Owed copies out not recorded from UNDEFINED (the contents were dropped).
    pub undefined: u64,
    /// Slots now: learning, armed, tripped, rejected.
    pub slots: [u64; 4],
    /// Not taken: range, stencil/plane, idle, pooled, small, no slot ([`NotTaken`]'s order).
    pub not: [u64; 6],
    pub frames: u64,
    /// The window's rejects and trips by cause ([`Why::ALL`]'s order).
    pub rejects: [u64; 10],
    pub trips: [u64; 10],
    /// Learning slots let go idle, given up to a bigger texture; done slots dropped.
    pub let_go: u64,
    pub given: u64,
    pub done_dropped: u64,
    /// Done slots now (tripped or rejected).
    pub done: u64,
    /// Of the learning slots now: the most pure copies out in a row, the most frames idle.
    pub learnt_most: u64,
    pub idle_most: u64,
    /// The window's discards kept, their layout pairs, what came after (2026-12-28).
    pub discard: DiscardCounts,
}

/// The window's kept discards ([`step`], 2026-12-28; roadmap row C1's counters).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DiscardCounts {
    /// Discards kept inside a window (the exit UAV -> UNDEFINED), outside one.
    pub inside: u64,
    pub outside: u64,
    /// Of them, the ones that cleared an owed copy out (armed slots).
    pub cleared: u64,
    /// Uses after a cleared discard ([`use_after_cleared`]): must read 0.
    pub use_after: u64,
    /// The cause of the first reject or trip after a kept discard ([`Why::ALL`]'s order).
    pub after_rejects: [u64; 10],
    pub after_trips: [u64; 10],
    /// Each discard's title layouts, window open, count ([`add_pair`]), and the ones past them.
    pub pairs: [Pair; PAIRS_MOST],
    pub pairs_other: u64,
}

/// [`DiscardCounts`]'s black-box event `amd.twin_out_discards` (928, the twin-frame lane's
/// overflow), one a 5 s window with a kept discard or a use after a cleared one.
pub(crate) const DISCARD_EVENT: u16 = 928;

/// A title layout for the line: the four the slot tells apart by name, else its number.
fn layout_name(l: u32) -> String {
    use crate::barriers::{LAYOUT_COMMON, LAYOUT_SHADER_RESOURCE, LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS};
    match l {
        LAYOUT_UNDEFINED => "UNDEFINED".into(),
        LAYOUT_UNORDERED_ACCESS => "UAV".into(),
        LAYOUT_COMMON => "COMMON".into(),
        LAYOUT_SHADER_RESOURCE => "SHADER_RESOURCE".into(),
        n => format!("layout {n}"),
    }
}

/// The discard part of the line.
fn discard_line(d: &DiscardCounts) -> String {
    let pairs: Vec<String> = d
        .pairs
        .iter()
        .filter(|p| p.3 != 0)
        .map(|&(from, to, inside, n)| {
            format!("{}->{} {} {n}", layout_name(from), layout_name(to), if inside { "inside" } else { "outside" })
        })
        .collect();
    format!(
        "discards kept: inside a window {}, outside {}, clearing an owed copy {}; discard pairs: {}{}; next after a \
         discard: rejects {}, trips {}; use after a cleared discard {} (should be 0)",
        d.inside,
        d.outside,
        d.cleared,
        if pairs.is_empty() { "none".into() } else { pairs.join(", ") },
        if d.pairs_other != 0 { format!(", other {}", d.pairs_other) } else { String::new() },
        by_cause(&d.after_rejects),
        by_cause(&d.after_trips),
        d.use_after,
    )
}

/// The causes with any count as bits in [`Why::ALL`]'s order.
fn cause_bits(n: &[u64; 10]) -> u64 {
    n.iter().enumerate().filter(|&(_, &n)| n != 0).fold(0, |b, (i, _)| b | (1 << i))
}

/// [`DISCARD_EVENT`]'s words: pack32(kept inside, kept outside); pack32(clearing an owed copy, pairs
/// past [`PAIRS_MOST`]); pack32(the most counted pair's from, to); pack16(its count, 1 when inside
/// a window, the next rejects' causes as bits, the next trips' causes as bits).
pub(crate) fn discard_words(d: &DiscardCounts) -> [u64; 4] {
    use crate::cutdiag::{pack16, pack32};
    let top = d.pairs.iter().copied().filter(|p| p.3 != 0).max_by_key(|p| p.3).unwrap_or((0, 0, false, 0));
    [
        pack32(d.inside, d.outside),
        pack32(d.cleared, d.pairs_other),
        pack32(u64::from(top.0), u64::from(top.1)),
        pack16([top.3, u64::from(top.2), cause_bits(&d.after_rejects), cause_bits(&d.after_trips)]),
    ]
}

/// [`DISCARD_EVENT`]'s `aux`: the uses after a cleared discard, at most 0x7FFF.
pub(crate) fn discard_aux(d: &DiscardCounts) -> u16 {
    d.use_after.min(0x7FFF) as u16
}

/// One slot as the line says it: its size, mode, cause and frames since its last pure copy out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Said {
    pub size: (u64, u32),
    pub mode: Mode,
    pub why: Option<Why>,
    pub idle: u64,
}

/// A slot's part of the line: `3840x2160 learning 12/60 idle 3`, `2224x1248 rejected (a read)`.
fn said(s: &Said) -> String {
    let (w, h) = s.size;
    let cause = s.why.map_or("?", Why::name);
    match s.mode {
        Mode::Learning(n) => format!("{w}x{h} learning {n}/{LEARN} idle {}", s.idle),
        Mode::Armed => format!("{w}x{h} armed"),
        Mode::Tripped => format!("{w}x{h} tripped ({cause})"),
        Mode::Rejected => format!("{w}x{h} rejected ({cause})"),
    }
}

/// The by-cause counts with any, for the line: `a read 3, out unseen 1`, or `none`.
fn by_cause(n: &[u64; 10]) -> String {
    let parts: Vec<String> = Why::ALL.iter().zip(n).filter(|&(_, &n)| n != 0).map(|(w, n)| format!("{} {n}", w.name())).collect();
    if parts.is_empty() { "none".into() } else { parts.join(", ") }
}

/// The line (tag TWINOUT): the counts, then why the slots did not arm, and each slot.
pub(crate) fn line(c: &Counts, slots: &[Said]) -> String {
    let each: Vec<String> = slots.iter().map(said).collect();
    format!(
        "{}; rejects by cause: {}; trips by cause: {}; learning let go idle {}, given to a bigger texture {}; done \
         slots {}, dropped {}; {}; per slot: {}",
        counts_line(c),
        by_cause(&c.rejects),
        by_cause(&c.trips),
        c.let_go,
        c.given,
        c.done,
        c.done_dropped,
        discard_line(&c.discard),
        if each.is_empty() { "none".into() } else { each.join(", ") },
    )
}

/// The counts part of the line, as before 2026-12-27.
fn counts_line(c: &Counts) -> String {
    let f = c.frames.max(1) as f64;
    let [learning, armed, tripped, rejected] = c.slots;
    let [range, plane, idle, pooled, small, room] = c.not;
    format!(
        "twin copy out skipped {} (p04-s3, CMAC_AMD_TWIN_OUT_SKIP) over {} frames ({:.2} a frame): of {} outs of armed \
         twins; copies in left out {}; late copies at a use {}, at a barrier {}; discards {}; inexact {}, raced {} \
         (both should be 0); entries widened {}, owed from undefined {}; slots learning {}, armed {}, tripped {}, \
         rejected {}; not taken: range {}, stencil/plane {}, pooled {}, idle {}, small {}, no slot {}",
        c.skipped,
        c.frames,
        c.skipped as f64 / f,
        c.armed_outs,
        c.ins_left,
        c.late_use,
        c.late_barrier,
        c.discards,
        c.inexact,
        c.raced,
        c.widened,
        c.undefined,
        learning,
        armed,
        tripped,
        rejected,
        range,
        plane,
        pooled,
        idle,
        small,
        room,
    )
}

/// The event's words.
pub(crate) fn words(c: &Counts) -> [u64; 4] {
    use crate::cutdiag::{pack16, pack32};
    let [learning, armed, tripped, rejected] = c.slots.map(|n| n.min(0xFF));
    [
        pack32(c.skipped, c.ins_left),
        pack32(c.late_use, c.late_barrier),
        pack32(c.discards, c.inexact),
        pack16([(learning << 8) | armed, (tripped << 8) | rejected, c.raced, c.frames]),
    ]
}

/// The event's `aux`: entries widened << 8 | owed copies out from UNDEFINED, each at most 0xFF.
pub(crate) fn aux(c: &Counts) -> u16 {
    ((c.widened.min(0xFF) << 8) | c.undefined.min(0xFF)) as u16
}

/// [`SLOTS_EVENT`]'s words: rejects by cause 0-3, 4-7, (8, 9, let go idle, given), (trips, done
/// dropped, most learnt, most idle), each 16 bits saturated.
pub(crate) fn slot_words(c: &Counts) -> [u64; 4] {
    use crate::cutdiag::pack16;
    let r = c.rejects;
    [
        pack16([r[0], r[1], r[2], r[3]]),
        pack16([r[4], r[5], r[6], r[7]]),
        pack16([r[8], r[9], c.let_go, c.given]),
        pack16([c.trips.iter().sum(), c.done_dropped, c.learnt_most, c.idle_most]),
    ]
}

/// [`SLOTS_EVENT`]'s `aux`: the done slots now, at most 0xFF.
pub(crate) fn slot_aux(c: &Counts) -> u16 {
    c.done.min(0xFF) as u16
}

/// Whether a window's counts are said: any count but the frames is not 0 (a slot now, a copy out
/// not taken, or a slot rejected, tripped, let go or dropped in the window, even when no slot is
/// left; the counts were taken already, so a window not said loses them). Pure.
pub(crate) fn worth_saying(c: &Counts) -> bool {
    *c != Counts { frames: c.frames, ..Counts::default() }
}

/// Every second (through `rt_post_window`): every 5 s with any count ([`worth_saying`]), the line
/// and the event. Off it returns at once.
pub(crate) fn window() {
    if !on() {
        return;
    }
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let now = std::time::Instant::now();
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        match *last {
            Some(l) if now.duration_since(l) < std::time::Duration::from_secs(5) => return,
            _ => *last = Some(now),
        }
    }
    let mut states = [0u64; 4];
    let now = FRAME_NO.load(Relaxed);
    let (mut learnt_most, mut idle_most) = (0u64, 0u64);
    let said: Vec<Said> = slots()
        .iter()
        .map(|slot| {
            let at = match slot.state.mode {
                Mode::Learning(n) => {
                    learnt_most = learnt_most.max(u64::from(n));
                    idle_most = idle_most.max(now.saturating_sub(slot.since));
                    0
                }
                Mode::Armed => 1,
                Mode::Tripped => 2,
                Mode::Rejected => 3,
            };
            states[at] += 1;
            Said { size: slot.size, mode: slot.state.mode, why: slot.why, idle: now.saturating_sub(slot.since) }
        })
        .collect();
    let c = Counts {
        skipped: SKIPPED.swap(0, Relaxed),
        armed_outs: ARMED_OUTS.swap(0, Relaxed),
        ins_left: INS_LEFT.swap(0, Relaxed),
        late_use: LATE_USE.swap(0, Relaxed),
        late_barrier: LATE_BARRIER.swap(0, Relaxed),
        discards: DISCARDS.swap(0, Relaxed),
        inexact: INEXACT.swap(0, Relaxed),
        raced: RACED.swap(0, Relaxed),
        widened: WIDENED.swap(0, Relaxed),
        undefined: UNDEFINED.swap(0, Relaxed),
        slots: states,
        not: NOT.each_ref().map(|n| n.swap(0, Relaxed)),
        frames: FRAMES.swap(0, Relaxed),
        rejects: REJECTS.each_ref().map(|n| n.swap(0, Relaxed)),
        trips: TRIPS.each_ref().map(|n| n.swap(0, Relaxed)),
        let_go: LET_GO.swap(0, Relaxed),
        given: GIVEN.swap(0, Relaxed),
        done_dropped: DONE_DROPPED.swap(0, Relaxed),
        done: states[2] + states[3],
        learnt_most,
        idle_most,
        discard: {
            let (pairs, pairs_other) = std::mem::take(&mut *PAIRS.lock().unwrap_or_else(|e| e.into_inner()));
            DiscardCounts {
                inside: KEPT_INSIDE.swap(0, Relaxed),
                outside: KEPT_OUTSIDE.swap(0, Relaxed),
                cleared: KEPT_CLEARED.swap(0, Relaxed),
                use_after: USE_AFTER.swap(0, Relaxed),
                after_rejects: AFTER_REJECTS.each_ref().map(|n| n.swap(0, Relaxed)),
                after_trips: AFTER_TRIPS.each_ref().map(|n| n.swap(0, Relaxed)),
                pairs,
                pairs_other,
            }
        },
    };
    if !worth_saying(&c) {
        return;
    }
    crate::overlay::record::logged("TWINOUT", line(&c, &said));
    if mudskipper_blackbox::running() {
        super::super::event(EVENT, aux(&c), words(&c));
        super::super::event(SLOTS_EVENT, slot_aux(&c), slot_words(&c));
        if c.discard != DiscardCounts::default() {
            super::super::event(DISCARD_EVENT, discard_aux(&c.discard), discard_words(&c.discard));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::barriers::{LAYOUT_COMMON as C, LAYOUT_SHADER_RESOURCE as SR, LAYOUT_UNDEFINED as U, LAYOUT_UNORDERED_ACCESS as UAV};

    fn run(mut s: State, evs: &[Ev]) -> (State, Vec<(Act, bool)>) {
        let mut out = Vec::new();
        for &ev in evs {
            let (next, act, inexact) = step(s, ev);
            s = next;
            out.push((act, inexact));
        }
        (s, out)
    }

    /// A frame of the measured pattern: a discard into unordered access, one dispatch, the copy out.
    const FRAME: [Ev; 3] = [Ev::Open { discard: true }, Ev::Use { uav: true }, Ev::Out];

    fn armed() -> State {
        let mut s = State::made();
        for _ in 0..LEARN {
            s = run(s, &FRAME).0;
        }
        s
    }

    #[test]
    fn off_or_another_card_no_slot_is_made_and_every_hook_returns_at_once() {
        // (CMAC_AMD_TWIN_OUT_SKIP is never set in the tests. Since 2026-12-28 it is an AMD default
        // (the phase 3 bundle): unset, on on an AMD card, off on any other.)
        crate::amd_speed::test_card(true, || assert!(on(), "unset: the AMD defaults table's"));
        assert!(crate::amd_speed::AMD_DEFAULT_ON.contains(&SWITCH));
        {
            let amd = false;
            crate::amd_speed::test_card(amd, || {
                assert!(!on());
                assert!(!live());
                assert_eq!(LIVE.load(Relaxed), 0);
                assert!(!out_looks(LIVE.load(Relaxed), on()), "at_out goes no further than its loads");
                assert!(KEYS.iter().chain(&OPEN).all(|k| k.load(Relaxed) == 0), "no key for the quick look");
                at_close(1);
                frame();
                window();
                assert_eq!(FRAMES.load(Relaxed), 0);
                assert!(slots().is_empty());
            });
        }
        assert!(!crate::amd_speed::on_for(true, false));
        assert!(!crate::amd_speed::on_for(false, true));
        assert!(out_looks(0, true) && out_looks(1, false));
    }

    #[test]
    fn a_slot_copies_while_it_learns_and_skips_once_armed() {
        let mut s = State::made();
        for n in 0..LEARN {
            let (next, acts) = run(s, &FRAME);
            assert_eq!(acts[2], (Act::Copy, false), "frame {n} copies as today");
            s = next;
        }
        assert_eq!(s.mode, Mode::Armed);
        let (s, acts) = run(s, &FRAME);
        assert_eq!(acts, vec![(Act::None, false), (Act::None, false), (Act::Skip, false)]);
        assert!(s.owed && !s.window);
        // Frame after frame, the same.
        let (s, acts) = run(s, &FRAME);
        assert_eq!(acts[2], (Act::Skip, false));
        assert_eq!(s.mode, Mode::Armed);
    }

    #[test]
    fn learning_rejects_any_reader_or_entry_it_does_not_know() {
        let half = run(State::made(), &FRAME).0;
        for ev in [Ev::Use { uav: false }, Ev::Other { discard: false }, Ev::OutUnseen] {
            let (s, _) = run(half, &[ev]);
            assert_eq!(s.mode, Mode::Rejected, "{ev:?}");
        }
        // A discard keeps learning (2026-12-28, roadmap row C1).
        assert_eq!(run(half, &[Ev::Other { discard: true }]).0.mode, Mode::Learning(1));
        // Unordered access outside a window, a copy out with no window, a window opened twice.
        assert_eq!(run(half, &[Ev::Use { uav: true }]).0.mode, Mode::Rejected);
        assert_eq!(run(half, &[Ev::Out]).0.mode, Mode::Rejected);
        assert_eq!(run(half, &[Ev::Open { discard: false }, Ev::Open { discard: true }]).0.mode, Mode::Rejected);
        // A rejected slot copies at every copy out and never skips.
        let (s, acts) = run(run(half, &[Ev::Use { uav: false }]).0, &FRAME);
        assert_eq!(s.mode, Mode::Rejected);
        assert_eq!(acts[2], (Act::Copy, false));
        // A read inside a window rejects too (the twin pattern is unordered access alone).
        assert_eq!(run(half, &[Ev::Open { discard: true }, Ev::Use { uav: false }]).0.mode, Mode::Rejected);
        // A copy in while learning is today's.
        assert_eq!(run(half, &[Ev::Open { discard: false }, Ev::In]).1[1], (Act::None, false));
    }

    #[test]
    fn a_reader_of_an_owed_depth_texture_gets_the_copy_late_and_trips_the_slot() {
        let owed = run(armed(), &FRAME).0;
        assert!(owed.owed);
        for ev in [Ev::Use { uav: false }, Ev::Use { uav: true }, Ev::Other { discard: false }, Ev::OutElsewhere] {
            let (s, acts) = run(owed, &[ev]);
            assert_eq!(acts[0], (Act::Late, false), "{ev:?}: exact, outside a window");
            assert_eq!(s.mode, Mode::Tripped);
            assert!(!s.owed);
            // Tripped, as today for the run.
            let (s, acts) = run(s, &FRAME);
            assert_eq!(acts[2], (Act::Copy, false));
            assert_eq!(s.mode, Mode::Tripped);
        }
        // A discard of the whole texture: nothing owed to give; stays armed (2026-12-28).
        let (s, acts) = run(owed, &[Ev::Other { discard: true }]);
        assert_eq!((s.mode, acts[0]), (Mode::Armed, (Act::None, false)));
        assert!(!s.owed && s.cleared);
        // An unexpected copy out: today's copy, exact.
        let (s, acts) = run(owed, &[Ev::OutUnseen]);
        assert_eq!((s.mode, acts[0]), (Mode::Tripped, (Act::Copy, false)));
    }

    #[test]
    fn inside_a_window_a_read_is_exact_only_before_any_write() {
        let owed = run(armed(), &FRAME).0;
        // Opened from a defined layout: the copy in is left out, the twin holds the bytes owed.
        let (s, acts) = run(owed, &[Ev::Open { discard: false }, Ev::In]);
        assert_eq!(acts[1], (Act::LeaveIn, false));
        assert!(s.owed && s.window);
        assert_eq!(run(s, &[Ev::Use { uav: false }]).1[0], (Act::Late, false), "before a write: exact");
        assert_eq!(run(s, &[Ev::Use { uav: true }, Ev::Use { uav: false }]).1[1], (Act::None, true), "after a write: inexact");
        // Opened with a discard: a read before a write gets the copy, counted inexact.
        let (s, _) = run(owed, &[Ev::Open { discard: true }]);
        assert_eq!(run(s, &[Ev::Use { uav: false }]).1[0], (Act::Late, true));
        // Not owed (the arming copy out was today's): the depth texture holds today's bytes.
        let (s, acts) = run(armed(), &[Ev::Open { discard: false }, Ev::In, Ev::Use { uav: true }, Ev::Use { uav: false }]);
        assert_eq!(acts[1], (Act::None, false), "nothing owed: the copy in as today");
        assert_eq!((s.mode, acts[3]), (Mode::Tripped, (Act::None, false)));
    }

    #[test]
    fn p04_a1_leaving_the_pair_out_keeps_the_slot_in_step() {
        // Learning: counted as a copy out of the window.
        let s = run(State::made(), &[Ev::Open { discard: false }, Ev::In, Ev::OutElsewhere]).0;
        assert_eq!(s.mode, Mode::Learning(1));
        // Armed and not owed: the bytes stay where they were.
        let (s, acts) = run(armed(), &[Ev::Open { discard: false }, Ev::In, Ev::OutElsewhere]);
        assert_eq!(acts[2], (Act::None, false));
        assert!(!s.owed && !s.window && s.mode == Mode::Armed);
        // A copy in of an owed twin is left out here, ahead of p04-a1's `defer`, which then holds nothing.
        let owed = run(armed(), &FRAME).0;
        assert_eq!(run(owed, &[Ev::Open { discard: false }, Ev::In]).1[1].0, Act::LeaveIn);
    }

    #[test]
    fn entries_are_told_apart_by_their_title_layouts() {
        assert_eq!(classify([UAV, UAV], true), Some(Ev::Keep));
        assert_eq!(classify([U, UAV], true), Some(Ev::Open { discard: true }));
        assert_eq!(classify([SR, UAV], true), Some(Ev::Open { discard: false }));
        assert_eq!(classify([UAV, SR], true), None, "the copy out's own");
        assert_eq!(classify([UAV, C], true), None, "the copy out's own");
        assert_eq!(classify([UAV, U], true), Some(Ev::Other { discard: true }), "no copy out today: a discard");
        assert_eq!(classify([SR, C], true), Some(Ev::Other { discard: false }));
        assert_eq!(classify([U, SR], true), Some(Ev::Other { discard: true }));
        assert_eq!(classify([U, UAV], false), Some(Ev::Other { discard: false }), "a range");
        assert_eq!(classify([UAV, SR], false), Some(Ev::Other { discard: false }), "a range");
        // Out of unordered access into UNDEFINED inside a written window: a discard, not inexact,
        // and no late copy before it (nothing owed is kept); the slot stays armed, the window
        // closes (2026-12-28, roadmap row C1).
        let owed = run(armed(), &FRAME).0;
        let ev = classify([UAV, U], true).unwrap();
        let (s, acts) = run(owed, &[Ev::Open { discard: false }, Ev::Use { uav: true }, ev]);
        assert_eq!((s.mode, acts[2]), (Mode::Armed, (Act::None, false)));
        assert!(!s.window && !s.owed && s.cleared);
        let (s, acts) = run(owed, &[Ev::Open { discard: false }, ev]);
        assert_eq!((s.mode, acts[1]), (Mode::Armed, (Act::None, false)));
    }

    /// Roadmap row C1 (T05-P2 as corrected by follow-up 2's gates): a discard keeps the mode,
    /// closes the window and clears owed, inside a window or outside one.
    #[test]
    fn a_discard_keeps_the_mode_closes_the_window_and_clears_owed() {
        let discard_out = classify([UAV, U], true).unwrap();
        let discard_in = classify([C, U], true).unwrap();
        // A discard outside a window while learning, then the measured pattern: armed after LEARN.
        let mut s = run(State::made(), &FRAME).0;
        s = run(s, &[discard_in]).0;
        assert_eq!(s.mode, Mode::Learning(1), "the count is kept");
        for _ in 1..LEARN {
            s = run(s, &FRAME).0;
        }
        assert_eq!(s.mode, Mode::Armed);
        assert!(!s.cleared, "learning owes nothing, so nothing is cleared");
        // The exit UAV -> UNDEFINED inside a written window while learning: still learning, window closed.
        let half = run(State::made(), &FRAME).0;
        let (s, acts) = run(half, &[Ev::Open { discard: true }, Ev::Use { uav: true }, discard_out]);
        assert_eq!(s.mode, Mode::Learning(1));
        assert!(!s.window && !s.written && !s.discarded && !s.owed);
        assert_eq!(acts[2], (Act::None, false));
        // Then the next frame counts on.
        assert_eq!(run(s, &FRAME).0.mode, Mode::Learning(2));
        // The same while armed and owed: still armed, owed cleared, no Late, not inexact.
        let owed = run(armed(), &FRAME).0;
        assert!(owed.owed);
        let (s, acts) = run(owed, &[Ev::Open { discard: true }, Ev::Use { uav: true }, discard_out]);
        assert_eq!(s.mode, Mode::Armed);
        assert!(!s.owed && !s.window && s.cleared);
        assert!(acts.iter().all(|a| *a == (Act::None, false)), "{acts:?}");
        // And the next frame skips again; the copy out ends `cleared`.
        let (s2, acts) = run(s, &FRAME);
        assert_eq!(acts[2], (Act::Skip, false));
        assert!(s2.owed && !s2.cleared && s2.mode == Mode::Armed);
        // A read before the discard while owed: still trips with a Late.
        let (s, acts) = run(owed, &[Ev::Use { uav: false }, discard_in]);
        assert_eq!((s.mode, acts[0]), (Mode::Tripped, (Act::Late, false)));
        // A read after the discard: no Late (nothing owed is kept), and it is a use after a cleared
        // discard (the counter that must read 0).
        let cleared = run(owed, &[discard_in]).0;
        assert!(use_after_cleared(cleared, Ev::Use { uav: false }));
        let (s, act, inexact) = step(cleared, Ev::Use { uav: false });
        assert_eq!((s.mode, act, inexact), (Mode::Tripped, Act::None, false));
        // Every other unknown event still rejects or trips.
        assert_eq!(run(half, &[Ev::Other { discard: false }]).0.mode, Mode::Rejected);
        assert_eq!(run(owed, &[Ev::Other { discard: false }]).0.mode, Mode::Tripped);
    }

    /// "Use after a cleared discard": any use but unordered access, or any entry but one from
    /// UNDEFINED into unordered access, between a discard that cleared owed and the next copy out.
    #[test]
    fn a_use_after_a_cleared_discard_is_counted_until_the_next_copy_out() {
        let owed = run(armed(), &FRAME).0;
        let cleared = run(owed, &[classify([UAV, U], true).unwrap()]).0;
        assert!(cleared.cleared);
        // The measured pattern is never counted.
        let mut s = cleared;
        for ev in FRAME {
            assert!(!use_after_cleared(s, ev), "{ev:?}");
            s = step(s, ev).0;
        }
        assert!(!s.cleared, "the copy out ends it");
        // Inside a window opened from UNDEFINED, a keep is the window's own.
        let open = run(cleared, &[Ev::Open { discard: true }]).0;
        assert!(open.cleared && !use_after_cleared(open, Ev::Keep));
        assert!(use_after_cleared(cleared, Ev::Keep), "a keep with no window");
        for ev in [
            Ev::Use { uav: false },
            Ev::In,
            Ev::Open { discard: false },
            Ev::Other { discard: false },
            Ev::Other { discard: true },
            Ev::Orphan,
        ] {
            assert!(use_after_cleared(cleared, ev), "{ev:?}");
            assert!(!use_after_cleared(owed, ev), "{ev:?}: not after a cleared discard");
        }
        // A slot not owed at its discard (learning, or armed after a today's copy) is not cleared.
        assert!(!run(armed(), &[Ev::Other { discard: true }]).0.cleared);
        // A trip after the clear keeps counting until the next copy out.
        let tripped = run(cleared, &[Ev::Use { uav: false }]).0;
        assert!(tripped.mode == Mode::Tripped && tripped.cleared);
        assert!(use_after_cleared(tripped, Ev::Use { uav: false }));
        let (t2, act, _) = step(tripped, Ev::Out);
        assert_eq!(act, Act::Copy);
        assert!(!t2.cleared);
        // OutElsewhere is not a use, and moves no bytes into the depth texture: not counted, and
        // the clear stays.
        assert!(!use_after_cleared(cleared, Ev::OutElsewhere));
        let open = run(cleared, &[Ev::Open { discard: false }]).0;
        assert!(step(open, Ev::OutElsewhere).0.cleared);
    }

    #[test]
    fn discard_pairs_and_their_words() {
        let mut pairs = [(0, 0, false, 0); PAIRS_MOST];
        let mut other = 0;
        add_pair(&mut pairs, &mut other, [UAV, U], true);
        add_pair(&mut pairs, &mut other, [UAV, U], true);
        add_pair(&mut pairs, &mut other, [UAV, U], false);
        add_pair(&mut pairs, &mut other, [C, U], false);
        assert_eq!(pairs[0], (UAV, U, true, 2));
        assert_eq!(pairs[1], (UAV, U, false, 1));
        assert_eq!(pairs[2], (C, U, false, 1));
        for n in 0..10 {
            add_pair(&mut pairs, &mut other, [100 + n, U], false);
        }
        assert_eq!(other, 10 - (PAIRS_MOST as u64 - 3));
        let mut after_rejects = [0u64; 10];
        after_rejects[Why::Read as usize] = 1;
        let mut after_trips = [0u64; 10];
        after_trips[Why::Entry as usize] = 2;
        let d = DiscardCounts { inside: 2, outside: 2, cleared: 1, use_after: 0, after_rejects, after_trips, pairs, pairs_other: other };
        let w = discard_words(&d);
        assert_eq!(w[0], crate::cutdiag::pack32(2, 2));
        assert_eq!(w[1], crate::cutdiag::pack32(1, other));
        assert_eq!(w[2], crate::cutdiag::pack32(u64::from(UAV), u64::from(U)));
        assert_eq!(w[3], crate::cutdiag::pack16([2, 1, 1 << Why::Read as usize, 1 << Why::Entry as usize]));
        assert_eq!(discard_aux(&d), 0);
        assert_eq!(discard_aux(&DiscardCounts { use_after: 1 << 20, ..d }), 0x7FFF);
        assert!(super::super::super::plan_code(DISCARD_EVENT));
        assert!(![EVENT, SLOTS_EVENT].contains(&DISCARD_EVENT));
        let c = Counts { discard: d, ..Counts::default() };
        assert!(worth_saying(&c));
        let l = line(&c, &[]);
        assert!(l.contains("discards kept: inside a window 2, outside 2, clearing an owed copy 1"), "{l}");
        assert!(l.contains("UAV->UNDEFINED inside 2, UAV->UNDEFINED outside 1, COMMON->UNDEFINED outside 1"), "{l}");
        assert!(l.contains("next after a discard: rejects a read 1, trips an entry 2"), "{l}");
        assert!(l.contains("use after a cleared discard 0 (should be 0)"), "{l}");
        let l = line(&Counts::default(), &[]);
        assert!(l.contains("discard pairs: none; next after a discard: rejects none, trips none"), "{l}");
    }

    #[test]
    fn a_copy_in_that_trips_an_owed_slot_gets_the_copy_out_first() {
        // (`at_in` passes a range or another twin as `Other`: the owed copy out is `Late`, which
        // `twin_in` records ahead of the copy in.)
        let owed = run(armed(), &FRAME).0;
        let (s, acts) = run(owed, &[Ev::Open { discard: false }, Ev::Other { discard: false }]);
        assert_eq!((s.mode, acts[1]), (Mode::Tripped, (Act::Late, false)));
    }

    #[test]
    fn no_late_copy_is_recorded_from_undefined() {
        use crate::barriers::SYNC_NONE;
        const NO_ACCESS: u32 = 0x8000_0000;
        assert!(!late_from((U, NO_ACCESS, SYNC_NONE)));
        assert!(late_from((UAV, crate::barriers::ACCESS_UNORDERED_ACCESS, crate::barriers::SYNC_ALL)));
        assert!(late_from((C, NO_ACCESS, SYNC_NONE)));
        // The title sequence that gives one: a second entry from UNDEFINED into unordered access
        // while a window is open and owed, not written.
        let owed = run(armed(), &FRAME).0;
        let (_, acts) = run(owed, &[Ev::Open { discard: false }, classify([U, UAV], true).unwrap()]);
        assert_eq!(acts[1].0, Act::Late, "the step asks for it; `late_of` records none from UNDEFINED");
    }

    #[test]
    fn only_a_whole_one_plane_reachable_unpooled_big_twin_with_room_is_taken() {
        let big = (3840, 2160);
        assert_eq!(qualify(true, false, false, false, big, true), Ok(()));
        assert_eq!(qualify(true, false, false, false, MIN_SIZE, true), Ok(()));
        assert_eq!(qualify(false, false, false, false, big, true), Err(NotTaken::Range));
        assert_eq!(qualify(true, true, false, false, big, true), Err(NotTaken::Plane));
        assert_eq!(qualify(true, false, true, false, big, true), Err(NotTaken::Idle));
        assert_eq!(qualify(true, false, false, true, big, true), Err(NotTaken::Pooled));
        assert_eq!(qualify(true, false, false, false, (2224, 1248), true), Ok(()));
        assert_eq!(qualify(true, false, false, false, (1280, 720), true), Err(NotTaken::Small));
        assert_eq!(qualify(true, false, false, false, (3840, 1000), true), Err(NotTaken::Small));
        assert_eq!(qualify(true, false, false, false, big, false), Err(NotTaken::Room));
    }

    #[test]
    fn the_line_and_words_say_the_counts() {
        let c = Counts {
            skipped: 300,
            armed_outs: 300,
            ins_left: 2,
            late_use: 1,
            late_barrier: 0,
            discards: 298,
            inexact: 0,
            raced: 0,
            widened: 1,
            undefined: 0,
            slots: [0, 1, 0, 1],
            not: [0, 900, 0, 0, 3, 0],
            frames: 300,
            ..Counts::default()
        };
        let l = line(&c, &[]);
        assert!(l.starts_with("twin copy out skipped 300 (p04-s3, CMAC_AMD_TWIN_OUT_SKIP) over 300 frames (1.00 a frame)"), "{l}");
        assert!(l.contains("slots learning 0, armed 1, tripped 0, rejected 1"), "{l}");
        assert!(l.contains("not taken: range 0, stencil/plane 900, pooled 0, idle 0, small 3, no slot 0"), "{l}");
        assert!(l.contains("entries widened 1, owed from undefined 0;"), "{l}");
        assert_eq!(aux(&c), 1 << 8);
        assert_eq!(aux(&Counts { widened: 999, undefined: 3, ..c }), 0xFF03);
        let w = words(&c);
        assert_eq!(w[0], crate::cutdiag::pack32(300, 2));
        assert_eq!(w[1], crate::cutdiag::pack32(1, 0));
        assert_eq!(w[2], crate::cutdiag::pack32(298, 0));
        assert_eq!(w[3], crate::cutdiag::pack16([1, 1, 0, 300]));
        assert!(super::super::super::plan_code(EVENT));
        // `NotTaken`'s order is the counts' order.
        assert_eq!([NotTaken::Range, NotTaken::Plane, NotTaken::Idle, NotTaken::Pooled, NotTaken::Small, NotTaken::Room].map(|n| n as usize), [0, 1, 2, 3, 4, 5]);
    }

    /// Each reject and trip of [`step`] names the event that did it ([`why`]); `Orphan` steps as
    /// `Other { discard: false }` did before it (2026-12-27).
    #[test]
    fn every_reject_and_trip_has_its_cause() {
        let half = run(State::made(), &FRAME).0;
        let open = run(half, &[Ev::Open { discard: false }]).0;
        let cases: [(State, Ev, Why); 9] = [
            (half, Ev::Out, Why::OutNoWindow),
            (half, Ev::OutUnseen, Why::OutUnseen),
            (open, Ev::OutUnseen, Why::OutUnseen),
            (half, Ev::OutElsewhere, Why::ElsewhereNoWindow),
            (open, Ev::Open { discard: true }, Why::SecondOpen),
            (half, Ev::Keep, Why::KeepNoWindow),
            (half, Ev::Use { uav: true }, Why::UavNoWindow),
            (open, Ev::Use { uav: false }, Why::Read),
            (open, Ev::Orphan, Why::Orphan),
        ];
        for (s, ev, cause) in cases {
            let (next, _, _) = step(s, ev);
            assert_eq!(next.mode, Mode::Rejected, "{ev:?}");
            assert_eq!(why(s, ev), cause, "{ev:?}");
        }
        // A discard no longer rejects (2026-12-28); its cause keeps its name and place.
        assert_eq!(step(half, Ev::Other { discard: true }).0.mode, Mode::Learning(1));
        assert_eq!(why(half, Ev::Other { discard: true }), Why::Discard);
        assert_eq!(why(half, Ev::Other { discard: false }), Why::Entry);
        // Orphan is Other { discard: false } in every mode.
        let owed = run(armed(), &FRAME).0;
        for s in [half, open, armed(), owed, run(owed, &[Ev::Open { discard: false }]).0] {
            assert_eq!(step(s, Ev::Orphan), step(s, Ev::Other { discard: false }), "{s:?}");
        }
        // A trip: a read of an owed depth texture.
        let (s, act, _) = step(owed, Ev::Use { uav: false });
        assert_eq!((s.mode, act, why(owed, Ev::Use { uav: false })), (Mode::Tripped, Act::Late, Why::Read));
        // `Why::ALL` is the counts' order.
        assert!(Why::ALL.iter().enumerate().all(|(i, w)| *w as usize == i));
    }

    /// The room counts active slots only; when full, the smallest learning slot smaller than the
    /// new texture is given up; armed slots never are (2026-12-27: the 3840x2160 copy out found no
    /// room behind 4 slots made at the load).
    #[test]
    fn a_bigger_texture_takes_a_smaller_learning_slot_and_never_an_armed_one() {
        let k4 = 3840 * 2160;
        let small = 1920 * 1080;
        let l = |p| (Mode::Learning(5), p);
        let armed = (Mode::Armed, k4);
        assert_eq!(room([], k4), Room::Free);
        assert_eq!(room([l(small); MOST - 1], k4), Room::Free);
        assert_eq!(room([l(k4), l(small), l(2224 * 1248), l(small)], k4), Room::Give(1), "the first smallest");
        assert_eq!(room([l(k4); MOST], k4), Room::Full, "never for one as big");
        assert_eq!(room([armed; MOST], k4), Room::Full, "armed slots stay");
        assert_eq!(room([armed, armed, armed, l(small)], k4), Room::Give(3));
        assert_eq!(room([armed, armed, armed, l(small)], small), Room::Full);
        // Done slots take no room and are never given up; the index is the slot's among all.
        let tripped = (Mode::Tripped, 1);
        let rejected = (Mode::Rejected, 1);
        assert_eq!(room([tripped, rejected, l(k4), l(k4), l(k4)], k4), Room::Free, "3 active");
        assert_eq!(
            room([tripped, armed, rejected, l(k4), rejected, l(small), armed], k4),
            Room::Give(5),
            "the slot index past the done ones"
        );
        assert_eq!(room([rejected, armed, armed, armed, armed], k4), Room::Full, "a done slot is never given up");
    }

    /// The trim drops only the oldest rejected slots past [`DONE_MOST`]; a tripped slot (a trip
    /// may be inexact) and active ones always stay (review of a07d5e79, finding 1).
    #[test]
    fn the_trim_drops_the_oldest_rejected_slots_and_never_a_tripped_one() {
        let r = Mode::Rejected;
        let t = Mode::Tripped;
        assert!(trim(&[r; DONE_MOST]).iter().all(|k| *k), "at the limit all stay");
        assert!(trim(&[t; DONE_MOST * 3]).iter().all(|k| *k), "tripped slots are never dropped");
        let mut modes = vec![t, Mode::Learning(2), r, Mode::Armed, r];
        modes.extend([r; DONE_MOST]);
        modes.push(t);
        let keep = trim(&modes);
        assert_eq!(keep.iter().filter(|k| !**k).count(), 2);
        assert_eq!(&keep[..6], &[true, true, false, true, false, true], "the two oldest rejected go");
        assert!(keep[6..].iter().all(|k| *k));
        for (m, k) in modes.iter().zip(&keep) {
            if *m != r {
                assert!(*k, "{m:?} stays");
            }
        }
        assert_eq!(modes.iter().zip(&keep).filter(|(m, k)| **m == r && **k).count(), DONE_MOST);
    }

    /// The idle clock restarts only on a pure copy out while learning or on arming.
    #[test]
    fn the_idle_clock_restarts_only_on_progress_or_arming() {
        assert!(since_moves(Mode::Learning(3), Mode::Learning(4)));
        assert!(since_moves(Mode::Learning(LEARN - 1), Mode::Armed));
        assert!(!since_moves(Mode::Learning(3), Mode::Learning(3)), "a window opened or written");
        assert!(!since_moves(Mode::Learning(3), Mode::Rejected));
        assert!(!since_moves(Mode::Armed, Mode::Armed));
        assert!(!since_moves(Mode::Armed, Mode::Tripped));
        assert!(!since_moves(Mode::Rejected, Mode::Rejected));
        // In the step: a window's open and write do not move it, the copy out does.
        let (s, act, _) = step(State::made(), Ev::Open { discard: true });
        assert!(!since_moves(State::made().mode, s.mode) && act == Act::None);
        let (s2, _, _) = step(s, Ev::Use { uav: true });
        assert!(!since_moves(s.mode, s2.mode));
        let (s3, _, _) = step(s2, Ev::Out);
        assert!(since_moves(s2.mode, s3.mode));
    }

    /// A window is said whenever any count but the frames is not 0, also when its slots were
    /// rejected or tripped and then freed (review of a07d5e79, finding 4).
    #[test]
    fn a_window_with_any_count_is_said() {
        assert!(!worth_saying(&Counts::default()));
        assert!(!worth_saying(&Counts { frames: 300, ..Counts::default() }));
        let mut rejects = [0u64; 10];
        rejects[Why::Read as usize] = 1;
        assert!(worth_saying(&Counts { frames: 300, rejects, ..Counts::default() }));
        let mut trips = [0u64; 10];
        trips[Why::Entry as usize] = 1;
        assert!(worth_saying(&Counts { trips, ..Counts::default() }));
        assert!(worth_saying(&Counts { done_dropped: 1, ..Counts::default() }));
        assert!(worth_saying(&Counts { inexact: 1, ..Counts::default() }));
        assert!(worth_saying(&Counts { slots: [0, 1, 0, 0], ..Counts::default() }));
        assert!(worth_saying(&Counts { not: [0, 0, 0, 0, 0, 1], ..Counts::default() }));
    }

    /// A learning slot with no pure copy out for more than [`IDLE`] frames is let go; armed slots
    /// (which may owe a copy) and done ones never are.
    #[test]
    fn only_an_idle_learning_slot_is_let_go() {
        assert!(!let_go(Mode::Learning(3), 10, 10 + IDLE));
        assert!(let_go(Mode::Learning(3), 10, 11 + IDLE));
        assert!(let_go(Mode::Learning(0), 0, u64::MAX));
        assert!(!let_go(Mode::Learning(0), 50, 10), "a clock behind the slot is not idle");
        for mode in [Mode::Armed, Mode::Tripped, Mode::Rejected] {
            assert!(!let_go(mode, 0, u64::MAX), "{mode:?}");
        }
        // A learning slot never owes: letting it go leaves the depth texture as today.
        let mut s = State::made();
        for _ in 0..LEARN - 1 {
            s = run(s, &FRAME).0;
            assert!(!s.owed && matches!(s.mode, Mode::Learning(_)));
        }
        assert!(DONE_MOST >= MOST);
    }

    #[test]
    fn the_slot_event_words_say_the_causes() {
        let mut rejects = [0u64; 10];
        rejects[Why::Read as usize] = 3;
        rejects[Why::Orphan as usize] = 2;
        rejects[Why::Discard as usize] = 70_000;
        let mut trips = [0u64; 10];
        trips[Why::Entry as usize] = 4;
        trips[Why::Read as usize] = 1;
        let c = Counts { rejects, trips, let_go: 5, given: 1, done_dropped: 2, done: 300, learnt_most: 59, idle_most: 7, ..Counts::default() };
        let w = slot_words(&c);
        assert_eq!(w[0], crate::cutdiag::pack16([0, 0, 0, 0]));
        assert_eq!(w[1], crate::cutdiag::pack16([0, 0, 3, 0]));
        assert_eq!(w[2], crate::cutdiag::pack16([2, 0xFFFF, 5, 1]));
        assert_eq!(w[3], crate::cutdiag::pack16([5, 2, 59, 7]));
        assert_eq!(slot_aux(&c), 0xFF);
        assert!(super::super::super::plan_code(SLOTS_EVENT));
        assert_ne!(SLOTS_EVENT, EVENT);
        // Every cause has a name of its own.
        let names: std::collections::HashSet<&str> = Why::ALL.iter().map(|w| w.name()).collect();
        assert_eq!(names.len(), Why::ALL.len());
    }
}
