//! p04-s3 of the AMD speed plan: the copy out of a depth texture's colour twin into the depth
//! texture (`crate::host`'s `twin_out`) left out where nothing reads the depth texture,
//! `CMAC_AMD_TWIN_OUT_SKIP` (off by default; on only on an AMD card, vendor 0x1002,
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
//! today); any other use or entry in that time rejects it for the run. Armed, the copy out is left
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
//! not W0-only) and the black box's [`EVENT`] every 5 s window with a slot or a copy out not taken.
//! Off (unset, or any other card, NVIDIA's included) no slot is ever made, [`LIVE`] stays 0, and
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

/// Slots at most (tripped and rejected ones keep theirs, so a texture is not learned again).
pub(crate) const MOST: usize = 4;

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
}

impl State {
    /// A slot made at a copy out (copied as today).
    pub(crate) const fn made() -> Self {
        State { mode: Mode::Learning(0), window: false, owed: false, written: false, discarded: false }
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
pub(crate) fn step(s: State, ev: Ev) -> (State, Act, bool) {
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
            // (The title drops the contents: nothing owed to give.)
            Ev::Other { discard: true } => (State { mode: Mode::Tripped, owed: false, ..s }, Act::None, false),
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
}

impl Slot {
    fn active(&self) -> bool {
        matches!(self.state.mode, Mode::Learning(_) | Mode::Armed)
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
    let (state, act, inexact) = step(slot.state, ev);
    slot.state = state;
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
    let fit = qualify(
        whole,
        twin.through.is_some() || twin.has_plane(),
        crate::twingate::idle(twin),
        depth.pooled(),
        size,
        slots.len() < MOST,
    );
    if let Err(why) = fit {
        NOT[why as usize].fetch_add(1, Relaxed);
        return false;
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
            let ev = if slot.pending.take().is_some() { Ev::Other { discard: false } } else { ev };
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
    let ev = if slot.pending.take().is_some() { Ev::Other { discard: false } } else { Ev::Use { uav: wanted == UNORDERED_ACCESS } };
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
/// textures go, tripped and rejected ones too (so a texture made after a resolution change finds
/// room), whether or not a slot is active.
pub(crate) fn frame() {
    if !on() {
        return;
    }
    FRAMES.fetch_add(1, Relaxed);
    let mut slots = slots();
    if slots.is_empty() {
        return;
    }
    let before = slots.len();
    slots.retain(|s| s.depth.strong_count() > 0);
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
}

/// The line (tag TWINOUT).
pub(crate) fn line(c: &Counts) -> String {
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

/// Every second (through `rt_post_window`): every 5 s with a slot or a copy out not taken, the
/// line and the event. Off it returns at once.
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
    for slot in slots().iter() {
        let at = match slot.state.mode {
            Mode::Learning(_) => 0,
            Mode::Armed => 1,
            Mode::Tripped => 2,
            Mode::Rejected => 3,
        };
        states[at] += 1;
    }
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
    };
    if states == [0; 4] && c.not == [0; 6] {
        return;
    }
    crate::overlay::record::logged("TWINOUT", line(&c));
    if mudskipper_blackbox::running() {
        super::super::event(EVENT, aux(&c), words(&c));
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
        // (CMAC_AMD_TWIN_OUT_SKIP is never set in the tests: off on either card.)
        for amd in [false, true] {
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
        for ev in [
            Ev::Use { uav: false },
            Ev::Other { discard: false },
            Ev::Other { discard: true },
            Ev::OutUnseen,
        ] {
            let (s, _) = run(half, &[ev]);
            assert_eq!(s.mode, Mode::Rejected, "{ev:?}");
        }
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
        // A discard of the whole texture: nothing owed to give.
        let (s, acts) = run(owed, &[Ev::Other { discard: true }]);
        assert_eq!((s.mode, acts[0]), (Mode::Tripped, (Act::None, false)));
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
        // and no late copy before it (nothing owed is kept).
        let owed = run(armed(), &FRAME).0;
        let ev = classify([UAV, U], true).unwrap();
        let (s, acts) = run(owed, &[Ev::Open { discard: false }, Ev::Use { uav: true }, ev]);
        assert_eq!((s.mode, acts[2]), (Mode::Tripped, (Act::None, false)));
        let (s, acts) = run(owed, &[Ev::Open { discard: false }, ev]);
        assert_eq!((s.mode, acts[1]), (Mode::Tripped, (Act::None, false)));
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
        };
        let l = line(&c);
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
}
