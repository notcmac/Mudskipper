//! Waste hunt item 4 (2026-12-29): the argument clamps of a title group with no barrier in it,
//! recorded at the group's first clamp, on an AMD card, behind `CMAC_AMD_CLAMP_AHEAD` (off by
//! default).
//!
//! Why [measured, WH1 Performance capture]: an indirect dispatch executed in parts
//! (`crate::indirect::bound_split`) is clamped just before it runs, and the clamp's wait
//! (`crate::barriers::groups::clamp_after`) drains the card on AMD, whatever buffer it names. A
//! clamp right after one of the title's barriers costs 2-4 us; a clamp in the middle of a group the
//! title made with no barrier drains the work the console overlaps. The worst is the screen probes'
//! rays (`f22a76fcb967ee59`) waiting for the tail of the rays before them (6d7f, 3592, 741447eb):
//! 130.5 us of barrier time, 61.8 us of it under 154 waves. The same pattern stands at 940c, b968,
//! c418 and 6f22. It came with `CMAC_SPLIT_REFLECTIONS` (12-25).
//!
//! What: a group is the stretch of a host list between two of the title's barriers or syncs (and
//! any wait of the layer's that is not a clamp's: [`Epochs`]). At its first clamp, the records the
//! group's later clamps clamped the last two times it ran ([`Learned`], by the first clamp's
//! program and record address) are clamped too, each by the stock clamp pass into a scratch place
//! of its own, before the one wait. A later clamp of the group takes its place there only if the
//! record is the very one clamped ahead ([`Key`]: the host list and its refreshes, the barrier
//! count, the host copy, its buffer and the offset): no clamp pass and no wait of its own. Any other
//! clamp is made as today.
//!
//! Why the picture is the same [read in code]:
//! - (Corrected 2026-12-29 by review: "no barrier, no sync, no copy, no refresh between" alone left
//!   out the title's own shader writes; the guard below covers them.)
//! - The same clamp shader with the same constants (`crate::indirect::bound_split`'s spec and
//!   `IN_PARTS`) reads the same record bytes, so it writes the same parts. The record's bytes at the
//!   group's first clamp are those at the later one: no barrier of the title's, no pipeline sync
//!   (0x418 or 0x420), no wait of the layer's other than a clamp's, no copy into a buffer and no
//!   refresh (`HostList::refresh_key`) is recorded between, or the key is not the same. A write of
//!   the record inside the group would be a race on the console too (nothing orders it before the
//!   fetch there); today's clamp reads it with nothing of the title's ordering it either.
//! - The title's own shaders end no group, so a guard ([`Writer`], 2026-12-29 review): a record is
//!   clamped ahead only if no bind of a program that may write buffers (a stage that stores, or a
//!   replaced one: `crate::draw`'s "may write", as for `data_written`) and no work of ours that
//!   sets its own state (`State::host_compute_lost`, `State::forget_binds`) came since the barrier
//!   count last moved; and any such bind or work after the group's first clamp, the first
//!   dispatch's own bind too, drops the clamps ahead still waiting (the hoist's
//!   `bound_run(.., can_extend = !writes_buffers, ..)` the same way). Today a later clamp reads its
//!   record after the first clamp's wait (a full drain on AMD) has drained a writer recorded before
//!   the first clamp, and after any writer recorded between the two; a clamp ahead reads it before
//!   both, so it could read other bytes (a race, or always the bytes from before). With the guard a clamp
//!   ahead is taken only where nothing of the title's or ours that may write buffers is recorded
//!   between the last barrier and the later clamp, so the bytes it reads are those today's clamp
//!   reads. The window line and event count what the guard held and dropped, dry too.
//! - Only host copies that are memory the card owns (`Shadow::owned`: not a buffer object's copy,
//!   not the fed heap) are clamped ahead: their bytes are only what the card wrote. The copy is
//!   held by the list (`HostList::hold_copy`) as the later clamp's refresh holds it.
//! - The budget is charged by the same records; a record clamped ahead and not taken is charged
//!   once more. That changes a record only in a list that spends all of its budget (2^27 work
//!   items, a bound against garbage records), which the frame line counts ("runs spent all of it").
//! - Without the wait, the group's dispatches overlap as the title made them: the state before
//!   12-25, when these programs ran unclamped in one group (the list, item 4 evidence).
//!
//! The 0x418 question [read in code]: cmac records nothing for the title's cache sync (vt+0x418,
//! `crate::list` `sync_cache`), so a dropped sync between two dispatches would show as no barrier.
//! Here a 0x418 ends the group like a barrier ([`title_sync`]), so a clamp after one is made as
//! today, and the window line counts the clamps ahead it dropped (`by 0x418`).
//!
//! `CMAC_AMD_CLAMP_AHEAD_DRY=1` with the switch on: nothing is recorded ahead; the groups, the
//! learning and the keys are kept, and the line counts what would have been taken. No command
//! changes.
//!
//! Off (the default, and always on a card that is not AMD's): `crate::draw` calls
//! `crate::indirect::bound_split` as before; the hooks read [`SWITCH`] once (one atomic load) and
//! count nothing.
//!
//! Black box: `amd.clamp_ahead` (709), once a window of [`super::WINDOW_FRAMES`] frames, and
//! `amd.clamp_ahead_pair` (710), once for each of the first [`PAIRS_SAID`] pairs learned. Log lines
//! (tag `CLAMP_AHEAD`).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::super::Switch;
use crate::host::HostList;
use crate::shadow::Shadow;

/// The switch.
pub static SWITCH: Switch = Switch::new("CMAC_AMD_CLAMP_AHEAD");
/// With [`SWITCH`] on: count only, record nothing ahead.
pub static DRY: Switch = Switch::new("CMAC_AMD_CLAMP_AHEAD_DRY");

/// `amd.clamp_ahead`.
pub const CODE_CLAMP_AHEAD: u16 = 709;
/// `amd.clamp_ahead_pair`.
pub const CODE_CLAMP_AHEAD_PAIR: u16 = 710;

/// The later clamps of a group clamped ahead at most.
pub const LANES: usize = 4;
/// The groups' first clamps the learning keeps.
const LEARNED: usize = 64;
/// The pairs learned that are said (line and event).
pub const PAIRS_SAID: u64 = 32;
/// The bytes of a dispatch record (`crate::indirect::bound_split`'s spec).
const RECORD: u64 = 12;

/// Whether the lane runs: the switch on an AMD card.
#[inline]
pub fn on() -> bool {
    SWITCH.on()
}

fn dry() -> bool {
    DRY.on()
}

// ---------------------------------------------------------------------------------------------
// The barrier count

/// A host list's counts for the lane (`HostList::clamp_ahead`): what may order or change memory
/// (the title's barriers and syncs, the layer's waits but a clamp's), and the title's cache syncs
/// alone. Moved only with the switch on.
#[derive(Debug, Default)]
pub(crate) struct Epochs {
    barriers: AtomicU64,
    caches: AtomicU64,
}

/// A barrier was recorded on `list` (`HostList::noted_barrier`).
#[inline]
pub(crate) fn noted(list: &HostList) {
    if on() {
        list.clamp_ahead.barriers.fetch_add(1, Relaxed);
    }
}

/// The title's barrier call or pipeline sync on `list` (`crate::list`'s `barrier`,
/// `barrier_groups`, `sync_cache`), whatever it records: `cache` for a 0x418.
#[inline]
pub(crate) fn title_sync(list: &HostList, cache: bool) {
    if on() {
        list.clamp_ahead.barriers.fetch_add(1, Relaxed);
        if cache {
            list.clamp_ahead.caches.fetch_add(1, Relaxed);
        }
    }
}

/// Before the wait behind a clamp (`crate::barriers::groups::clamp_after`): the count as it is.
#[inline]
pub(crate) fn ours_begin(list: &HostList) -> Option<u64> {
    on().then(|| list.clamp_ahead.barriers.load(Relaxed))
}

/// After it: the count put back, so a clamp's wait does not end its group. (The list is recorded
/// by one thread at a time: nothing else moved it meanwhile.)
#[inline]
pub(crate) fn ours_end(list: &HostList, before: Option<u64>) {
    if let Some(before) = before {
        list.clamp_ahead.barriers.store(before, Relaxed);
    }
}

fn epochs(list: &HostList) -> (u64, u64) {
    (list.clamp_ahead.barriers.load(Relaxed), list.clamp_ahead.caches.load(Relaxed))
}

// ---------------------------------------------------------------------------------------------
// Keys, groups and the learning (pure)

/// Only the very record clamped ahead may take its place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Key {
    /// The host list's number and its refreshes (`HostList::refresh_key`).
    pub(crate) refresh: (u64, u64),
    /// [`Epochs`]' barriers.
    pub(crate) barriers: u64,
    /// The host copy (`Shadow::id`), its buffer and the record's offset in it.
    pub(crate) shadow: u64,
    pub(crate) resource: usize,
    pub(crate) offset: u64,
}

/// A clamp's place in a frame: its program and its record's title address.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Place {
    pub(crate) program: u64,
    pub(crate) address: u64,
}

/// Why a group ended (for its clamps ahead not taken).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum End {
    /// A 0x418 cache sync of the title's.
    Cache,
    /// Another barrier or sync of the title's, or a wait of the layer's.
    Barrier,
    /// Another host list (a reset, a cut) or no later clamp asked.
    List,
}

/// Why a group ended (pure): the list's number and counts then against the group's.
pub(crate) fn end_of(group: (u64, u64, u64), now: (u64, u64, u64)) -> End {
    let ((list, _, caches), (list_now, _, caches_now)) = (group, now);
    if list != list_now {
        End::List
    } else if caches != caches_now {
        End::Cache
    } else {
        End::Barrier
    }
}

/// A group of one host list's recording, from its first clamp on.
pub(crate) struct Group<T> {
    /// The host list's number, [`Epochs`]' counts after the first clamp.
    list: u64,
    barriers: u64,
    caches: u64,
    /// The first clamp, and the later clamps in their order (for the learning).
    first: Place,
    later: Vec<(Place, Weak<Shadow>)>,
    /// The clamps ahead not yet taken: their keys and what a taker gets.
    lanes: Vec<(Key, T)>,
    /// A bind was seen since the first clamp (the first is the first dispatch's own).
    bound: bool,
}

impl<T> Group<T> {
    pub(crate) fn new(list: u64, (barriers, caches): (u64, u64), first: Place, lanes: Vec<(Key, T)>) -> Self {
        Self { list, barriers, caches, first, later: Vec::new(), lanes, bound: false }
    }

    /// A bind in the group: whether it is the first dispatch's own (the first since the first
    /// clamp), and the clamps ahead it drops (all those waiting where it `writes`).
    pub(crate) fn bound(&mut self, writes: bool) -> (bool, usize) {
        let own = !self.bound;
        self.bound = true;
        (own, if writes { self.drop_lanes() } else { 0 })
    }

    /// Every clamp ahead waiting dropped: how many.
    pub(crate) fn drop_lanes(&mut self) -> usize {
        let n = self.lanes.len();
        self.lanes.clear();
        n
    }

    /// Whether a clamp in `list` with the counts `barriers` is in this group.
    pub(crate) fn holds(&self, list: u64, barriers: u64) -> bool {
        self.list == list && self.barriers == barriers
    }

    /// A later clamp of the group: noted for the learning, and its clamp ahead taken out if there is
    /// one of the very same `key`.
    pub(crate) fn later(&mut self, place: Place, copy: Weak<Shadow>, key: Key) -> Option<T> {
        if self.later.len() < LANES {
            self.later.push((place, copy));
        }
        let at = self.lanes.iter().position(|(k, _)| *k == key)?;
        Some(self.lanes.swap_remove(at).1)
    }

    /// Clamps ahead not taken.
    pub(crate) fn waiting(&self) -> usize {
        self.lanes.len()
    }
}

/// The last thing recorded that may write buffers without a barrier of its own, for the guard.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Writer {
    /// None in this recording.
    #[default]
    None,
    /// A bind of the title's that may write buffers, with the host list's number and the barrier
    /// count then.
    At { list: u64, barriers: u64 },
    /// Work of ours, recorded where the list is not at hand: as if at the next count seen (later
    /// than it was, so it holds more back, never less).
    Unplaced,
}

impl Writer {
    /// As of the host list `list` with the barrier count `barriers`: an unplaced writer put there.
    pub(crate) fn placed(self, list: u64, barriers: u64) -> Self {
        match self {
            Self::Unplaced => Self::At { list, barriers },
            w => w,
        }
    }

    /// Whether a group beginning on `list` with the count `barriers` records no clamp ahead: a
    /// writer since the count last moved.
    pub(crate) fn holds_back(self, list: u64, barriers: u64) -> bool {
        match self {
            Self::None => false,
            Self::At { list: l, barriers: b } => l == list && b == barriers,
            Self::Unplaced => true,
        }
    }
}

/// One group start's learned later clamps.
struct Entry {
    first: Place,
    later: Vec<(Place, Weak<Shadow>)>,
    /// The same later places were seen the last two times.
    stable: bool,
    /// When last seen (the learning's own count).
    seen: u64,
}

/// What the groups' later clamps were, by their first clamp: a few dozen entries, the least
/// recently seen replaced. A later place is predicted only once seen the same twice in a row.
#[derive(Default)]
pub(crate) struct Learned {
    entries: Vec<Entry>,
    clock: u64,
}

fn same_places(a: &[(Place, Weak<Shadow>)], b: &[(Place, Weak<Shadow>)]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.0 == y.0)
}

impl Learned {
    /// A group that began with `first` had `later` clamps after it. Whether this made the entry
    /// stable just now (a pair learned).
    pub(crate) fn observe(&mut self, first: Place, later: Vec<(Place, Weak<Shadow>)>) -> bool {
        self.clock += 1;
        let clock = self.clock;
        if let Some(e) = self.entries.iter_mut().find(|e| e.first == first) {
            let was = e.stable;
            e.stable = !later.is_empty() && same_places(&e.later, &later);
            e.later = later;
            e.seen = clock;
            return e.stable && !was;
        }
        if later.is_empty() {
            return false;
        }
        let entry = Entry { first, later, stable: false, seen: clock };
        if self.entries.len() < LEARNED {
            self.entries.push(entry);
        } else if let Some(oldest) = self.entries.iter_mut().min_by_key(|e| e.seen) {
            *oldest = entry;
        }
        false
    }

    /// The later clamps predicted for a group beginning with `first`: those of a stable entry.
    pub(crate) fn predict(&self, first: Place) -> Vec<(Place, Weak<Shadow>)> {
        self.entries.iter().find(|e| e.first == first && e.stable).map(|e| e.later.clone()).unwrap_or_default()
    }

    /// The later programs of `first`'s entry (for the pair's line).
    fn later_programs(&self, first: Place) -> Vec<u64> {
        self.entries.iter().find(|e| e.first == first).map(|e| e.later.iter().map(|l| l.0.program).collect()).unwrap_or_default()
    }

    pub(crate) fn stable(&self) -> usize {
        self.entries.iter().filter(|e| e.stable).count()
    }
}

static LEARNING: Mutex<Option<Learned>> = Mutex::new(None);

fn learning<R>(f: impl FnOnce(&mut Learned) -> R) -> R {
    let mut learned = LEARNING.lock().unwrap_or_else(|e| e.into_inner());
    f(learned.get_or_insert_with(Learned::default))
}

// ---------------------------------------------------------------------------------------------
// The recording's state and the clamp

/// A clamp ahead's scratch place (none in the dry count).
type Slot = Option<(ID3D12Resource, u64)>;

/// A title recording's group (`crate::draw`'s `State`, cleared with it). Untouched while the switch
/// is off.
#[derive(Default)]
pub(crate) struct Ahead {
    group: Option<Group<Slot>>,
    /// The guard's last writer.
    writer: Writer,
}

// SAFETY: the slots' D3D12 resources are free-threaded; the state is used by the recording thread
// of its list alone, as `crate::indirect::hoist::ClampRun` is.
unsafe impl Send for Ahead {}

impl Ahead {
    pub(crate) fn clear(&mut self) {
        if let Some(group) = self.group.take() {
            ended(group, End::List);
        }
        self.writer = Writer::None;
    }

    /// Work of ours set its own state on the host list and may write buffers
    /// (`State::host_compute_lost`, `State::forget_binds`): the clamps ahead waiting dropped, and the
    /// next group's held back until the barrier count moves. Off: one load, nothing kept.
    pub(crate) fn ours(&mut self) {
        if !on() {
            return;
        }
        if let Some(group) = &mut self.group {
            BY_OURS.fetch_add(group.drop_lanes() as u64, Relaxed);
        }
        self.writer = Writer::Unplaced;
    }
}

/// A bind of the title's on `list`, with the switch on (`crate::draw`'s `bind_variant`): `writes`
/// if its program may write buffers. Such a bind drops the group's clamps ahead still waiting and
/// holds the next group's back until the barrier count moves.
pub(crate) fn bind(list: &HostList, ahead: &mut Ahead, writes: bool) {
    let (id, barriers) = (list.refresh_key().0, epochs(list).0);
    ahead.writer = if writes { Writer::At { list: id, barriers } } else { ahead.writer.placed(id, barriers) };
    if let Some(group) = &mut ahead.group
        && group.holds(id, barriers)
    {
        let (own, dropped) = group.bound(writes);
        if dropped > 0 {
            (if own { &BY_OWN } else { &BY_LATER }).fetch_add(dropped as u64, Relaxed);
        }
    }
}

/// The dispatch's record, as `crate::draw` found it: its program (the first stage's hash), its
/// title address, its host copy, and the offset of the record in the copy's buffer.
pub(crate) struct Here<'a> {
    pub(crate) program: u64,
    pub(crate) address: u64,
    pub(crate) copy: &'a Arc<Shadow>,
    pub(crate) offset: u64,
}

fn raw(resource: &ID3D12Resource) -> usize {
    resource.as_raw() as usize
}

/// A program's hash as a number (its first 16 hex digits; 0 if it is not hex).
pub(crate) fn program_of(hash: &str) -> u64 {
    hash.get(..16).and_then(|h| u64::from_str_radix(h, 16).ok()).unwrap_or(0)
}

/// The record the later clamp of a learned place would clamp, if its copy is still alive, the card's
/// own memory, and holds the record: the copy, and the record's offset in its buffer.
fn ahead_record(place: Place, copy: &Weak<Shadow>) -> Option<(Arc<Shadow>, u64)> {
    let copy = copy.upgrade()?;
    if !copy.owned() || copy.left(place.address) < RECORD {
        return None;
    }
    let offset = copy.offset_in(place.address)?;
    Some((copy, offset))
}

/// The clamp of a dispatch executed in parts, with the switch on (`crate::draw`, in place of
/// `crate::indirect::bound_split`): its scratch buffer and the place of its parts in it, or `None`
/// where `bound_split` gives none.
pub(crate) fn bound(list: &HostList, ahead: &mut Ahead, here: Here<'_>) -> Option<(ID3D12Resource, u64)> {
    let src = (&here.copy.buffer, here.offset);
    let place = Place { program: here.program, address: here.address };
    let (barriers, caches) = epochs(list);
    let refresh = list.refresh_key();
    let key = Key { refresh, barriers, shadow: here.copy.id(), resource: raw(src.0), offset: src.1 };
    ahead.writer = ahead.writer.placed(refresh.0, barriers);
    if let Some(group) = &mut ahead.group
        && group.holds(refresh.0, barriers)
    {
        let had = group.waiting();
        match group.later(place, Arc::downgrade(here.copy), key) {
            Some(Some(slot)) => {
                TAKEN.fetch_add(1, Relaxed);
                return Some(slot);
            }
            Some(None) => {
                DRY_TAKEN.fetch_add(1, Relaxed);
            }
            None if had > 0 => {
                OTHER.fetch_add(1, Relaxed);
            }
            None => {}
        }
        return crate::indirect::bound_split(list, src);
    }
    // A new group: the one before ends.
    if let Some(group) = ahead.group.take() {
        let why = end_of((group.list, group.barriers, group.caches), (refresh.0, barriers, caches));
        ended(group, why);
    }
    tick();
    let mut lanes: Vec<(Arc<Shadow>, u64)> = Vec::new();
    for (later, copy) in learning(|l| l.predict(place)) {
        let Some((copy, offset)) = ahead_record(later, &copy) else { continue };
        let at = (raw(&copy.buffer), offset);
        if at == (key.resource, key.offset) || lanes.iter().any(|(c, o)| (raw(&c.buffer), *o) == at) {
            continue;
        }
        lanes.push((copy, offset));
    }
    // The guard: a bind that may write buffers (or work of ours) since the barrier count last moved
    // may still be writing a later record; none is clamped ahead (counted, dry too).
    if !lanes.is_empty() && ahead.writer.holds_back(refresh.0, barriers) {
        HELD.fetch_add(lanes.len() as u64, Relaxed);
        lanes.clear();
    }
    let (first, slots): (_, Vec<Slot>) = if lanes.is_empty() || dry() {
        (crate::indirect::bound_split(list, src)?, vec![None; lanes.len()])
    } else {
        // The later clamp's refresh of a copy the card owns only holds it (`Shadow::owned_use`).
        for (copy, _) in &lanes {
            list.hold_copy(copy);
        }
        let records: Vec<_> = lanes.iter().map(|(c, o)| (&c.buffer, *o)).collect();
        let (first, slots) = crate::indirect::bound_split_ahead(list, src, &records)?;
        (first, slots)
    };
    // (As of after the first clamp and its wait, which move neither count.)
    let (refresh, now) = (list.refresh_key(), epochs(list));
    let dry = dry();
    let mut taken = Vec::new();
    for ((copy, offset), slot) in lanes.into_iter().zip(slots) {
        if slot.is_none() && !dry {
            continue;
        }
        let key = Key { refresh, barriers: now.0, shadow: copy.id(), resource: raw(&copy.buffer), offset };
        taken.push((key, slot));
    }
    if !taken.is_empty() {
        GROUPS.fetch_add(1, Relaxed);
        let counter = if dry { &DRY_RECORDED } else { &RECORDED };
        counter.fetch_add(taken.len() as u64, Relaxed);
    }
    ahead.group = Some(Group::new(refresh.0, now, place, taken));
    Some(first)
}

/// A group ended for `why`: its clamps ahead not taken are counted, and what it clamped learned.
fn ended(group: Group<Slot>, why: End) {
    let waiting = group.waiting() as u64;
    if waiting > 0 {
        let counter = match why {
            End::Cache => &BY_CACHE,
            End::Barrier => &BY_BARRIER,
            End::List => &BY_LIST,
        };
        counter.fetch_add(waiting, Relaxed);
    }
    let first = group.first;
    let (learned, later) = learning(|l| {
        let learned = l.observe(first, group.later);
        (learned, if learned { l.later_programs(first) } else { Vec::new() })
    });
    if learned {
        pair(first, &later);
    }
}

// ---------------------------------------------------------------------------------------------
// Counts, the line and the events

static RECORDED: AtomicU64 = AtomicU64::new(0);
static TAKEN: AtomicU64 = AtomicU64::new(0);
static DRY_RECORDED: AtomicU64 = AtomicU64::new(0);
static DRY_TAKEN: AtomicU64 = AtomicU64::new(0);
static BY_CACHE: AtomicU64 = AtomicU64::new(0);
static BY_BARRIER: AtomicU64 = AtomicU64::new(0);
static BY_LIST: AtomicU64 = AtomicU64::new(0);
/// Clamps in a group with clamps ahead waiting whose record none of them was.
static OTHER: AtomicU64 = AtomicU64::new(0);
/// Groups with a clamp ahead.
static GROUPS: AtomicU64 = AtomicU64::new(0);
/// The guard: clamps ahead not recorded (a writer since the barrier count last moved), and those
/// dropped after the first clamp by the first dispatch's own bind, by a later bind of the title's
/// and by work of ours.
static HELD: AtomicU64 = AtomicU64::new(0);
static BY_OWN: AtomicU64 = AtomicU64::new(0);
static BY_LATER: AtomicU64 = AtomicU64::new(0);
static BY_OURS: AtomicU64 = AtomicU64::new(0);
/// Pairs learned so far.
static PAIRS: AtomicU64 = AtomicU64::new(0);

/// A window's counts: ahead recorded (or, dry, kept), taken (or would be), dropped by a 0x418, by
/// another barrier, by the list's end, other clamps, groups with a clamp ahead; the guard's (the
/// same, dry or not): not recorded, dropped by the first dispatch's own bind, by a later bind, by
/// work of ours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Window {
    pub(crate) ahead: u64,
    pub(crate) taken: u64,
    pub(crate) by_cache: u64,
    pub(crate) by_barrier: u64,
    pub(crate) by_list: u64,
    pub(crate) other: u64,
    pub(crate) groups: u64,
    pub(crate) held: u64,
    pub(crate) by_own: u64,
    pub(crate) by_later: u64,
    pub(crate) by_ours: u64,
}

fn take_window(dry: bool) -> Window {
    let t = |c: &AtomicU64| c.swap(0, Relaxed);
    let (ahead, taken) = if dry { (t(&DRY_RECORDED), t(&DRY_TAKEN)) } else { (t(&RECORDED), t(&TAKEN)) };
    Window {
        ahead,
        taken,
        by_cache: t(&BY_CACHE),
        by_barrier: t(&BY_BARRIER),
        by_list: t(&BY_LIST),
        other: t(&OTHER),
        groups: t(&GROUPS),
        held: t(&HELD),
        by_own: t(&BY_OWN),
        by_later: t(&BY_LATER),
        by_ours: t(&BY_OURS),
    }
}

/// The window's first frame + 1.
static WINDOW_AT: AtomicU64 = AtomicU64::new(0);

fn tick() {
    let now = crate::frame::current();
    let at = WINDOW_AT.load(Relaxed);
    if at == 0 {
        let _ = WINDOW_AT.compare_exchange(0, now + 1, Relaxed, Relaxed);
        return;
    }
    let frames = now.saturating_sub(at - 1);
    if frames >= super::WINDOW_FRAMES && WINDOW_AT.compare_exchange(at, now + 1, Relaxed, Relaxed).is_ok() {
        let dry = dry();
        let window = take_window(dry);
        let stable = learning(|l| l.stable()) as u64;
        report(frames, dry, window, stable);
    }
}

/// The window's line.
pub(crate) fn line(frames: u64, dry: bool, w: Window, stable: u64) -> String {
    let f = frames.max(1) as f64;
    let a = |n: u64| n as f64 / f;
    format!(
        "clamp ahead (waste hunt 4, CMAC_AMD_CLAMP_AHEAD{}): a frame {:.1} clamps ahead in {:.1} groups, {:.1} {} \
         (a clamp pass and its wait fewer each); not taken: {:.1} by a 0x418 cache sync, {:.1} by another barrier or sync, \
         {:.1} at the list's end or never asked; {:.1} other clamps in groups with clamps ahead; the shader-write \
         guard: {:.1} not {} (a bind that may write buffers, or work of ours, since the last barrier), dropped after \
         the first clamp {:.1} by the first dispatch's own bind, {:.1} by a later bind that may write buffers, {:.1} \
         by work of ours; {stable} group starts learned; over {frames} frames",
        if dry { ", dry: nothing recorded ahead" } else { "" },
        a(w.ahead),
        a(w.groups),
        a(w.taken),
        if dry { "would be taken" } else { "taken" },
        a(w.by_cache),
        a(w.by_barrier),
        a(w.by_list),
        a(w.other),
        a(w.held),
        if dry { "kept" } else { "recorded" },
        a(w.by_own),
        a(w.by_later),
        a(w.by_ours),
    )
}

/// The window's event: `aux` (frames, at most 0x3FFF, | dry << 14) and `p` (the 16-bit counts
/// saturate at 0xFFFF).
pub(crate) fn event(frames: u64, dry: bool, w: Window, stable: u64) -> (u16, [u64; 4]) {
    use mudskipper_blackbox::payload::{pack_u16x4, pack_u32x2};
    let aux = frames.min(0x3FFF) as u16 | u16::from(dry) << 14;
    (
        aux,
        [
            pack_u32x2(w.ahead, w.taken),
            pack_u16x4(w.by_cache, w.by_barrier, w.by_list, w.other),
            pack_u16x4(w.held, w.by_own, w.by_later, w.by_ours),
            pack_u32x2(w.groups, stable),
        ],
    )
}

fn report(frames: u64, dry: bool, w: Window, stable: u64) {
    crate::overlay::record::logged("CLAMP_AHEAD", line(frames, dry, w, stable));
    if mudskipper_blackbox::running() {
        let (aux, p) = event(frames, dry, w, stable);
        super::super::event(CODE_CLAMP_AHEAD, aux, p);
    }
}

/// The pair's event (pure): `aux` its number; the first program, the first later one, the later
/// clamps and the record's address.
pub(crate) fn pair_event(n: u64, first: Place, later: &[u64]) -> (u16, [u64; 4]) {
    (n.min(0x7FFF) as u16, [first.program, later.first().copied().unwrap_or(0), later.len() as u64, first.address])
}

fn pair(first: Place, later: &[u64]) {
    let n = PAIRS.fetch_add(1, Relaxed);
    if n >= PAIRS_SAID {
        return;
    }
    let names: Vec<String> = later.iter().map(|p| format!("{p:016x}")).collect();
    crate::overlay::record::logged(
        "CLAMP_AHEAD",
        format!(
            "clamp ahead (CMAC_AMD_CLAMP_AHEAD): a group beginning with {:016x} clamps {} later the same way twice: {} \
             from now on clamped at its start",
            first.program,
            later.len(),
            names.join(", ")
        ),
    );
    if mudskipper_blackbox::running() {
        let (aux, p) = pair_event(n, first, later);
        super::super::event(CODE_CLAMP_AHEAD_PAIR, aux, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(refresh: (u64, u64), barriers: u64, shadow: u64, resource: usize, offset: u64) -> Key {
        Key { refresh, barriers, shadow, resource, offset }
    }

    fn place(program: u64, address: u64) -> Place {
        Place { program, address }
    }

    #[test]
    fn off_another_card_and_unset_nothing_is_counted() {
        super::super::super::test_card(false, || assert!(!on()));
        super::super::super::test_card(true, || assert!(!on(), "unset: off on an AMD card too"));
    }

    #[test]
    fn only_the_very_record_clamped_ahead_is_taken() {
        let k = key((7, 2), 5, 11, 0x1000, 48);
        let mut g: Group<u32> = Group::new(7, (5, 1), place(1, 0x100), vec![(k, 42)]);
        assert!(g.holds(7, 5));
        // Another list, or a barrier since: not this group.
        assert!(!g.holds(8, 5) && !g.holds(7, 6));
        for other in [
            key((7, 3), 5, 11, 0x1000, 48), // a refresh or a copy since
            key((8, 2), 5, 11, 0x1000, 48), // another host list
            key((7, 2), 6, 11, 0x1000, 48), // a barrier or sync since
            key((7, 2), 5, 12, 0x1000, 48), // another host copy of the address
            key((7, 2), 5, 11, 0x2000, 48), // another buffer
            key((7, 2), 5, 11, 0x1000, 60), // another record
        ] {
            assert_eq!(g.later(place(2, 0x200), Weak::new(), other), None, "{other:?}");
        }
        assert_eq!(g.later(place(2, 0x200), Weak::new(), k), Some(42));
        // Taken once only.
        assert_eq!(g.later(place(2, 0x200), Weak::new(), k), None);
        assert_eq!(g.waiting(), 0);
    }

    // The review's case: [barrier] W (may write B's record) -> A (first clamp) -> B. W is the last
    // writer at the barrier count A's group begins with: nothing is clamped ahead.
    #[test]
    fn a_writer_since_the_last_barrier_holds_the_group_back() {
        let w = Writer::None.placed(7, 5);
        assert_eq!(w, Writer::None);
        assert!(!w.holds_back(7, 5), "no writer");
        let w = Writer::At { list: 7, barriers: 5 };
        assert!(w.holds_back(7, 5), "a bind that may write buffers since the count last moved");
        assert!(!w.holds_back(7, 6), "a barrier since: it is ordered before the group");
        assert!(!w.holds_back(8, 5), "another host list");
        // Work of ours with no list at hand: put at the next count seen, so held back there.
        assert!(Writer::Unplaced.holds_back(7, 9));
        assert_eq!(Writer::Unplaced.placed(7, 9), Writer::At { list: 7, barriers: 9 });
        assert_eq!(w.placed(7, 9), w, "a placed writer stays where it was");
    }

    // [barrier] A (first clamp) -> W (may write B's record) -> B, and A itself may write: the bind
    // drops every clamp ahead still waiting, so B clamps as today, after W.
    #[test]
    fn a_bind_that_may_write_buffers_drops_the_clamps_ahead() {
        let k = |offset| key((7, 2), 5, 11, 0x1000, offset);
        let lanes = || vec![(k(12), 1u32), (k(24), 2u32)];
        // The first dispatch's own bind, of a program that may write.
        let mut g: Group<u32> = Group::new(7, (5, 1), place(1, 0x100), lanes());
        assert_eq!(g.bound(true), (true, 2));
        assert_eq!((g.waiting(), g.later(place(2, 0x200), Weak::new(), k(12))), (0, None));
        // A first dispatch that does not write, then a writer between A and B.
        let mut g: Group<u32> = Group::new(7, (5, 1), place(1, 0x100), lanes());
        assert_eq!(g.bound(false), (true, 0));
        assert_eq!(g.later(place(2, 0x200), Weak::new(), k(12)), Some(1), "B before any writer: taken");
        assert_eq!(g.bound(false), (false, 0));
        assert_eq!(g.bound(true), (false, 1), "W: the clamp ahead still waiting dropped");
        assert_eq!(g.later(place(3, 0x300), Weak::new(), k(24)), None, "C clamps as today");
        // Work of ours.
        let mut g: Group<u32> = Group::new(7, (5, 1), place(1, 0x100), lanes());
        assert_eq!((g.drop_lanes(), g.waiting()), (2, 0));
    }

    #[test]
    fn a_group_ends_by_its_cause() {
        assert_eq!(end_of((1, 4, 0), (2, 4, 0)), End::List);
        assert_eq!(end_of((1, 4, 0), (1, 5, 1)), End::Cache);
        assert_eq!(end_of((1, 4, 0), (1, 5, 0)), End::Barrier);
    }

    #[test]
    fn a_later_place_is_predicted_only_once_seen_the_same_twice_in_a_row() {
        let mut l = Learned::default();
        let first = place(0x6d7f, 0x1000);
        let seen = |ps: &[(u64, u64)]| ps.iter().map(|&(p, a)| (place(p, a), Weak::new())).collect::<Vec<_>>();
        assert!(!l.observe(first, seen(&[(0x3592, 0x2000), (0xf22a, 0x3000)])));
        assert!(l.predict(first).is_empty(), "once is not enough");
        assert!(l.observe(first, seen(&[(0x3592, 0x2000), (0xf22a, 0x3000)])), "learned now");
        let p: Vec<_> = l.predict(first).into_iter().map(|x| x.0).collect();
        assert_eq!(p, [place(0x3592, 0x2000), place(0xf22a, 0x3000)]);
        assert!(!l.observe(first, seen(&[(0x3592, 0x2000), (0xf22a, 0x3000)])), "said once");
        // Another frame clamps another record: no prediction until it repeats.
        assert!(!l.observe(first, seen(&[(0x3592, 0x2000), (0xf22a, 0x3010)])));
        assert!(l.predict(first).is_empty());
        // No later clamp: nothing predicted.
        assert!(!l.observe(first, seen(&[])));
        assert!(l.predict(first).is_empty() && l.stable() == 0);
        // Another start knows nothing.
        assert!(l.predict(place(0x6d7f, 0x1010)).is_empty());
    }

    #[test]
    fn the_learning_keeps_a_bounded_table() {
        let mut l = Learned::default();
        for i in 0..(LEARNED as u64 * 3) {
            l.observe(place(i, i), vec![(place(i + 1, i + 1), Weak::new())]);
        }
        assert_eq!(l.entries.len(), LEARNED);
    }

    #[test]
    fn programs_are_their_hashes() {
        assert_eq!(program_of("f22a76fcb967ee59"), 0xf22a_76fc_b967_ee59);
        assert_eq!(program_of("short"), 0);
        assert_eq!(program_of("zz2a76fcb967ee59"), 0);
    }

    #[test]
    fn the_window_line_and_event() {
        let w = Window {
            ahead: 600,
            taken: 590,
            by_cache: 3,
            by_barrier: 4,
            by_list: 3,
            other: 1,
            groups: 300,
            held: 900,
            by_own: 1200,
            by_later: 6,
            by_ours: 0x1_0000,
        };
        let text = line(300, false, w, 5);
        assert!(text.contains("2.0 clamps ahead in 1.0 groups, 2.0 taken"), "{text}");
        assert!(text.contains("0.0 by a 0x418") && text.contains("5 group starts"), "{text}");
        assert!(text.contains("3.0 not recorded") && text.contains("4.0 by the first dispatch's own bind"), "{text}");
        let dry_text = line(300, true, w, 5);
        assert!(dry_text.contains("would be taken") && dry_text.contains("3.0 not kept"), "{dry_text}");
        let (aux, p) = event(300, true, w, 5);
        assert_eq!(aux, 300 | 1 << 14);
        assert_eq!(p[0], 600 | 590 << 32);
        assert_eq!(p[1], 3 | 4 << 16 | 3 << 32 | 1 << 48);
        // (16 bits each, saturating.)
        assert_eq!(p[2], 900 | 1200 << 16 | 6 << 32 | 0xFFFF << 48);
        assert_eq!(p[3], 300 | 5 << 32);
        let (aux, p) = pair_event(2, place(0x6d7f, 0xabc), &[0x3592, 0xf22a]);
        assert_eq!((aux, p), (2, [0x6d7f, 0x3592, 2, 0xabc]));
    }

    #[test]
    fn codes_are_the_reserved_ones() {
        for code in [CODE_CLAMP_AHEAD, CODE_CLAMP_AHEAD_PAIR] {
            assert!(super::super::super::plan_code(code), "{code}");
        }
        assert_eq!((CODE_CLAMP_AHEAD, CODE_CLAMP_AHEAD_PAIR), (709, 710));
    }
}
