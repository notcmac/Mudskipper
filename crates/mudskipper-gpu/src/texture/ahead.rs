//! First uploads of textures picked by index on a copy queue of their own
//! (`MUD_UPLOAD_AHEAD`): read, detiled and copied by threads of ours as
//! soon as the texture pass has made them, and the slots that wait for them
//! shown when the copy has run. Recorded into the pass's list, as every other
//! upload is, the copy ran with the frame that needs it, so a slot that shows
//! its texture only after its upload ([`crate::descriptor::host::show_after`])
//! was black or grey in that frame, and in the next.
//!
//! Only a texture that no list has used is taken: made in the last second,
//! in the common state, and never asked for an upload before
//! ([`crate::resource::HostTexture::ahead`]). It stays in the common state
//! (a copy queue's copies leave it there), from which the card's shaders read
//! it as any texture.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::Staging;
use crate::object::This;
use crate::resource::HostTexture;

/// [`HostTexture::ahead`]: no upload was asked for yet; one is on its way
/// here; it has run; one was recorded into a list.
pub(crate) const NONE: u8 = 0;
const PENDING: u8 = 1;
const DONE: u8 = 2;
pub(crate) const LISTED: u8 = 3;

/// Bytes of title memory on their way at most: past it uploads go into the
/// lists, as before.
const MOST: u64 = 96 << 20;
/// Bytes and textures of one submission at most.
const BATCH: (u64, usize) = (16 << 20, 64);

/// Whether it is on (`MUD_UPLOAD_AHEAD`; off).
pub(crate) fn on() -> bool {
    #[cfg(windows)]
    if let Some(on) = crate::ab::pick("MUD_UPLOAD_AHEAD") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_UPLOAD_AHEAD").is_some_and(|v| v != "0"))
}

/// An upload on its way.
pub(crate) struct Job {
    staging: Arc<Staging>,
    copy: Arc<HostTexture>,
    asked: std::time::Instant,
    /// What to do when it has run; `None`: it has.
    then: Mutex<Option<Vec<Box<dyn FnOnce() + Send>>>>,
}

impl Job {
    /// The serial of the host copy it uploads into.
    pub(crate) fn serial(&self) -> u64 {
        self.copy.serial
    }

    /// The host copy it uploads into, not held.
    pub(crate) fn copy_weak(&self) -> std::sync::Weak<HostTexture> {
        Arc::downgrade(&self.copy)
    }

    /// Calls `f` when the copy has run: now if it has.
    pub(crate) fn then(&self, f: impl FnOnce() + Send + 'static) {
        let mut then = self.then.lock().unwrap_or_else(|e| e.into_inner());
        match then.as_mut() {
            Some(then) => then.push(Box::new(f)),
            None => {
                drop(then);
                f();
            }
        }
    }
}

/// What a texture asked for here gets.
pub(crate) enum Taken {
    /// A job of its own, to be [`send`] once what follows it is added.
    New(Arc<Job>),
    /// One already on its way, or that has run.
    Known(Arc<Job>),
}

static QUEUE: (Mutex<VecDeque<Arc<Job>>>, Condvar) = (Mutex::new(VecDeque::new()), Condvar::new());
/// Those on their way, by host copy ([`HostTexture::serial`]).
static ON_THEIR_WAY: Mutex<Vec<(u64, Arc<Job>)>> = Mutex::new(Vec::new());
static LANDED: Condvar = Condvar::new();
static BYTES: AtomicU64 = AtomicU64::new(0);
/// Since the start: uploads, bytes, microseconds from the asking until the
/// copy had run, the longest; askings turned down; waits of lists.
static STATS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Whether `copy`'s first upload is on its way here (taken, its copy not run
/// yet).
pub(crate) fn on_its_way(copy: &HostTexture) -> bool {
    copy.ahead.load(Relaxed) == PENDING
}

/// Takes the first upload of `resource`'s levels from `first` on, `there` of
/// whose bytes are mapped (`u64::MAX`: not known). `None`: the list's.
pub(crate) fn take(resource: This, first: u32, there: u64) -> Option<Taken> {
    if on() { claim(resource, first, there) } else { None }
}

/// [`take`] whatever `MUD_UPLOAD_AHEAD` says, its mapped bytes not known:
/// the uploads of listed level moves sent ahead
/// (`crate::descriptor::host`'s `level_pre`, `MUD_LEVEL_MOVE_KEEP=2`).
pub(crate) fn take_now(resource: This, first: u32) -> Option<Taken> {
    claim(resource, first, u64::MAX)
}

fn claim(resource: This, first: u32, there: u64) -> Option<Taken> {
    workers()?;
    let turned_down = |why: Turned| {
        STATS[4].fetch_add(1, Relaxed);
        TURNED[why as usize].fetch_add(1, Relaxed);
        None
    };
    let copy = crate::resource::host_copy(resource)?;
    if copy.ahead.load(Relaxed) == PENDING {
        let way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
        return way.iter().find(|(serial, _)| *serial == copy.serial).map(|(_, job)| Taken::Known(job.clone()));
    }
    // (`MUD_RESIDENCY=1`: less on its way with 32 GiB of RAM or less,
    // none while commit is short.)
    if busy() {
        TURNED_BUSY.fetch_add(1, Relaxed);
        return turned_down(Turned::Busy);
    }
    if !crate::residency::allow_staging_growth(false) {
        return turned_down(Turned::Commit);
    }
    if copy.flags() & 0x7 != 0
        || copy.state.load(Relaxed) != 0
        || copy.tiled.is_some()
        || super::host_wrote(resource as usize)
        || crate::resource::alias_of(resource).is_some()
    {
        return turned_down(Turned::Hosts);
    }
    if copy.grown.load(Relaxed) {
        return turned_down(Turned::Grown);
    }
    if copy.holds.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        return turned_down(Turned::Filled);
    }
    if !crate::pool::fresh(&copy.texture) {
        return turned_down(Turned::Used);
    }
    if copy.ahead.compare_exchange(NONE, PENDING, Relaxed, Relaxed).is_err() {
        return turned_down(Turned::Before);
    }
    super::PICKING.set(Some(there));
    let staging = super::staging(resource, &copy, first);
    super::PICKING.set(None);
    let why = match &staging {
        None => Some(Turned::NoStaging),
        Some(s) if s.on_demand => Some(Turned::OnDemand),
        Some(s) if s.first != s.level0 => Some(Turned::Levels),
        Some(s) if s.uploaded.load(Relaxed) || !s.once.load(Relaxed) => Some(Turned::Staged),
        Some(_) => None,
    };
    if let Some(why) = why {
        copy.ahead.store(LISTED, Relaxed);
        return turned_down(why);
    }
    let staging = staging?;
    if super::no_wait() && super::fill_unlocked() {
        staging.expected.store(if there == u64::MAX { super::mapped_bytes(staging.memory, staging.read) } else { there }, Relaxed);
    }
    let job = Arc::new(Job { staging, copy, asked: std::time::Instant::now(), then: Mutex::new(Some(Vec::new())) });
    BYTES.fetch_add(job.staging.read as u64, Relaxed);
    ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner()).push((job.copy.serial, job.clone()));
    Some(Taken::New(job))
}

/// Sends a job of [`take`] on its way.
pub(crate) fn send(job: &Arc<Job>) {
    *OUT.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    QUEUE.0.lock().unwrap_or_else(|e| e.into_inner()).push_back(job.clone());
    QUEUE.1.notify_one();
}

/// Jobs sent and not finished yet, what waits for them called included.
static OUT: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());

/// The bytes on their way at most ([`MOST`]; [`inflight_mb`] if set).
fn most() -> u64 {
    match inflight_mb() {
        Some(mb) => mb << 20,
        None if crate::residency::limited_host_ram() => 32 << 20,
        None => MOST,
    }
}

/// The MB on their way here at most (`MUD_AHEAD_INFLIGHT_MB`; unset: 96, or
/// 32 with little RAM, as before; with `MUD_AB` naming it in diagnostics
/// builds, 192 in its phase). In the frames of a burst the copy queue turned
/// down 13-15 written slots a frame (about one a frame otherwise), which
/// went to the lists and showed after them (release runs of 2026-12-10).
fn inflight_mb() -> Option<u64> {
    #[cfg(windows)]
    if let Some(on) = crate::ab::pick("MUD_AHEAD_INFLIGHT_MB") {
        return on.then_some(192);
    }
    static MB: OnceLock<Option<u64>> = OnceLock::new();
    *MB.get_or_init(|| inflight_of(std::env::var("MUD_AHEAD_INFLIGHT_MB").ok().as_deref()))
}

/// [`inflight_mb`] of the switch's value: a number of MB above 0.
fn inflight_of(value: Option<&str>) -> Option<u64> {
    value.and_then(|v| v.trim().parse::<u64>().ok()).filter(|&mb| mb > 0)
}

/// [`worker_count`] of the switch's value: 1 to 8, else 2.
fn workers_of(value: Option<&str>) -> usize {
    value.and_then(|v| v.trim().parse::<usize>().ok()).map_or(2, |n| n.clamp(1, 8))
}

/// The threads that read, detile and copy here (`MUD_AHEAD_WORKERS`, 1 to 8;
/// unset: 2, as before). Each takes up to 16 MB or 64 textures, copies them
/// and waits for the copy before the next; more of them drain a burst's
/// bytes sooner. Read when they start: not A/B-able within a run.
fn worker_count() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| workers_of(std::env::var("MUD_AHEAD_WORKERS").ok().as_deref()))
}

/// Since the start: textures turned down for the bytes on their way
/// ([`busy`]), apart from the other turn-downs ([`STATS`]).
pub(crate) static TURNED_BUSY: AtomicU64 = AtomicU64::new(0);

/// Why the copy queue turned a texture down ([`claim`]), in the order it
/// looks; such a slot goes back to the lists and shows after one of them
/// ("to a list, turned down", 102,000 in the user's drive of 2026-12-10,
/// the second cause of slots flashing gray).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Turned {
    /// Its bytes on their way at the most ([`busy`]).
    Busy,
    /// Commit short (`crate::residency`).
    Commit,
    /// A copy the host writes or makes otherwise: render target, depth or
    /// unordered access flags, a state of its own, made tile by tile,
    /// written by the host, or an alias.
    Hosts,
    /// Made again with more levels (`grown`).
    Grown,
    /// Already filled: it holds what an upload put there.
    Filled,
    /// Not fresh: a list used it already.
    Used,
    /// Turned down or taken here before (only its first upload comes here).
    Before,
    /// No staging buffer.
    NoStaging,
    /// Levels on demand (`crate::tiles`).
    OnDemand,
    /// Its upload starts at a later level than the copy's first
    /// (`MUD_KEEP_LEVELS`: the levels before come from the copy it
    /// replaced, on the card).
    Levels,
    /// Staged by a list already, or not one of the pass's own.
    Staged,
}

const TURNED_KINDS: usize = 11;
const TURNED_NAMES: [&str; TURNED_KINDS] = [
    "bytes on their way",
    "commit short",
    "the host's copy",
    "made again with more levels",
    "already filled",
    "used by a list",
    "turned down or taken before",
    "no staging buffer",
    "levels on demand",
    "its first levels from the old copy",
    "staged by a list",
];

/// Since the start: turn-downs by [`Turned`].
static TURNED: [AtomicU64; TURNED_KINDS] = [const { AtomicU64::new(0) }; TURNED_KINDS];

/// [`TURNED`] as text, the most first.
fn turned_text(counts: &[u64; TURNED_KINDS]) -> String {
    let mut by: Vec<(u64, &str)> = counts.iter().copied().zip(TURNED_NAMES).filter(|&(n, _)| n > 0).collect();
    by.sort_by_key(|&(n, _)| std::cmp::Reverse(n));
    if by.is_empty() {
        return "none".into();
    }
    by.iter().map(|(n, name)| format!("{name} {n}")).collect::<Vec<_>>().join(", ")
}

/// Whether [`take`] turns down every texture now for the bytes on their way.
pub(crate) fn busy() -> bool {
    BYTES.load(Relaxed) >= most()
}

/// Waits until [`busy`] is not, or until `until`; whether it is not.
pub(crate) fn wait_room(until: std::time::Instant) -> bool {
    let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
    while busy() {
        let now = std::time::Instant::now();
        if now >= until {
            return false;
        }
        let wait = (until - now).min(std::time::Duration::from_millis(5));
        way = LANDED.wait_timeout(way, wait).unwrap_or_else(|e| e.into_inner()).0;
    }
    true
}

/// How long the submissions of a frame wait in all for uploads on their way,
/// in microseconds (`MUD_TEXTURES_LAND_US`, 1,000; 0: not at all, as
/// before): [`land`].
pub(crate) fn land_us() -> u64 {
    static US: OnceLock<u64> = OnceLock::new();
    *US.get_or_init(|| std::env::var("MUD_TEXTURES_LAND_US").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(1_000))
}

/// How long the submissions of a frame may wait in all for uploads on their
/// way when a slot of a data texture was given the null view since the last
/// submission ([`data_due`]), in microseconds (`MUD_DATA_LAND_US`, 3,000;
/// 0: [`land_us`] alone, as before). Those formats have no fair stand-in
/// (`gray_fits` in `descriptor::host`): heights, blend masks and normals read
/// as zeros, the black road patches that came and went. Their bytes are in
/// memory by then, only their upload has not run: waiting for it shows the
/// real texture, nothing made up. The card is what the frame waits for, so
/// our submitting thread has the time.
pub(crate) fn data_land_us() -> u64 {
    static US: OnceLock<u64> = OnceLock::new();
    *US.get_or_init(|| std::env::var("MUD_DATA_LAND_US").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(3_000))
}

/// A slot of a data texture was given the null view ([`data_land_us`]).
static DATA_DUE: AtomicBool = AtomicBool::new(false);

/// As [`data_land_us`], for a slot that showed a texture and was given the
/// gray stand-in instead while its new texture's upload was on its way
/// ([`standin_due`]; `MUD_STANDIN_LAND_US`, 3,000; 0: as before). Gray
/// where a road's colour was is the lighter, flatter patch that flashes.
/// (Both on by default since 2026-12-03: at the road spot, fewer flashes,
/// the frame rate as before.)
pub(crate) fn standin_land_us() -> u64 {
    static US: OnceLock<u64> = OnceLock::new();
    *US.get_or_init(|| std::env::var("MUD_STANDIN_LAND_US").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(3_000))
}

/// A slot that showed a texture was given the gray stand-in ([`standin_land_us`]).
static STANDIN_DUE: AtomicBool = AtomicBool::new(false);

/// Called where a slot that showed a texture is given the gray stand-in:
/// the next submission may wait longer for the uploads on their way
/// ([`land`]).
pub(crate) fn standin_due() {
    if standin_land_us() != 0 {
        STANDIN_DUE.store(true, Relaxed);
    }
}

/// Called where a slot of a data texture is given the null view: the next
/// submission may wait longer for the uploads on their way ([`land`]).
pub(crate) fn data_due() {
    if data_land_us() != 0 {
        DATA_DUE.store(true, Relaxed);
    }
}

/// A frame's microseconds of waiting for uploads: `land`'s, or with a data
/// texture's slot null since the last submission (`due`) `data`'s if longer.
fn land_most(land: u64, data: u64, due: bool) -> u64 {
    if due { land.max(data) } else { land }
}

/// Since the start: submissions that waited longer for a data texture's
/// slot or a stand-in's ([`data_land_us`], [`standin_land_us`]), the
/// microseconds, and those of them by whose end everything on its way was
/// there.
pub(crate) static DATA_LANDED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Since the start: submissions that waited ([`land`]), the microseconds, and
/// those of them by whose end everything on its way was there.
pub(crate) static LANDED_FOR: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Microseconds of a frame's `most` that are left after `spent` of frame
/// `of`, at frame `frame`.
fn land_left(most: u64, frame: u64, of: u64, spent: u64) -> u64 {
    if frame == of { most.saturating_sub(spent) } else { most }
}

/// One budget a frame, in microseconds, for all the submitting thread's
/// waits for textures here (`MUD_LAND_BUDGET_US`; unset or 0: none, each wait
/// with its own budget as before; with `MUD_AB` naming it in diagnostics
/// builds, on and off phase by phase, on = its value or 3,000): the slots
/// just written ([`written_land_us`]), the uploads on their way
/// ([`land_us`]), and longer for a data texture's or a stand-in's slot
/// ([`data_land_us`], [`standin_land_us`]). Each still within its own
/// budget, and all of them together within this one. Apart they came to
/// 6-9 ms of the submitting thread in a frame of a burst of new textures
/// (2026-12-10, standing still: 19 of 197 slow frames waited over 5 ms),
/// and most of what they waited for was not there in time anyway.
pub(crate) fn land_budget_us() -> u64 {
    static US: OnceLock<u64> = OnceLock::new();
    let us = *US.get_or_init(|| std::env::var("MUD_LAND_BUDGET_US").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0));
    #[cfg(windows)]
    {
        static BIT: OnceLock<Option<u32>> = OnceLock::new();
        if let Some(bit) = *BIT.get_or_init(|| crate::ab::bit("MUD_LAND_BUDGET_US")) {
            return if crate::ab::on(bit) { if us > 0 { us } else { 3000 } } else { 0 };
        }
    }
    us
}

/// [`land_budget_us`]'s frame and the microseconds spent in it.
static LAND_SHARED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Microseconds a wait for textures may take in this frame (`frame`) of
/// its own `left`: that, within what [`land_budget_us`] leaves.
fn land_shared_left(left: u64, frame: u64) -> u64 {
    let most = land_budget_us();
    if most == 0 {
        return left;
    }
    left.min(land_left(most, frame, LAND_SHARED[0].load(Relaxed), LAND_SHARED[1].load(Relaxed)))
}

/// A wait for textures took `took` microseconds of frame `frame`
/// ([`land_budget_us`]).
fn land_shared_spent(took: u64, frame: u64) {
    if land_budget_us() == 0 {
        return;
    }
    if LAND_SHARED[0].swap(frame, Relaxed) == frame {
        LAND_SHARED[1].fetch_add(took, Relaxed);
    } else {
        LAND_SHARED[1].store(took, Relaxed);
    }
}

/// How long the submissions of a frame may wait in all for the textures of
/// slots the title wrote just before them, in microseconds
/// (`MUD_WRITTEN_LAND_US`; unset or 0: not at all, as before): [`land`].
///
/// A slot written with the view of a texture the card has no copy of yet
/// shows the gray stand-in (one of a data or integer format a null view)
/// until the texture pass beside the lists has made the texture and its
/// upload here has run. That pass was asked for once the round of the heaps'
/// records was through, while the submission that reads the slot went to the
/// card: [`land`] found nothing on its way yet to wait for. In the recording
/// of 2026-12-09 (rec-1796843617) 9,483 slots went gray in 140 frames, and
/// those seen shown again were so 3.5 frames later in the mean; on the
/// console a slot shows its texture from the next draw on. With it, each
/// round that wrote such slots takes a ticket ([`written_ask`]), the pass
/// goes over those slots first, in a piece of their own
/// (`crate::draw::aside_texture_pass`), and the submission waits for that
/// piece and the uploads it sent here, within this many microseconds a
/// frame. What is not there by then (memory not mapped or only in part, no
/// room on the card, an upload a list makes) shows the stand-in as before.
pub(crate) fn written_land_us() -> u64 {
    static US: OnceLock<u64> = OnceLock::new();
    // 3,000 µs a frame by default since 2026-12-09 (`=0` off): measured
    // while driving at native 1440p, 124k of 339k waiting slots showed their
    // texture at their submission, at no measurable frame cost (+0.04 ms).
    let us = *US.get_or_init(|| std::env::var("MUD_WRITTEN_LAND_US").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(3000));
    // Diagnostics builds: `MUD_AB` naming it turns it on (its own value,
    // else 3,000 µs) and off phase by phase, to measure both in one run.
    #[cfg(windows)]
    {
        static BIT: OnceLock<Option<u32>> = OnceLock::new();
        if let Some(bit) = *BIT.get_or_init(|| crate::ab::bit("MUD_WRITTEN_LAND_US")) {
            return if crate::ab::on(bit) { if us > 0 { us } else { 3000 } } else { 0 };
        }
    }
    us
}

/// A slot given the stand-in or a null view as the title wrote it, its
/// texture waiting ([`written_land_us`]): its heap (the address), the slot,
/// where its record lies, the record.
pub(crate) type WrittenSlot = (usize, u32, u64, u64);

/// The most slots kept for the tickets not served or counted yet, for the
/// pass and for the count each.
pub(crate) const WRITTEN_MOST: usize = 1 << 14;

/// The tickets of rounds that wrote slots whose textures wait
/// ([`written_land_us`]).
struct Tickets {
    /// The last ticket given.
    asked: u64,
    /// The last whose slots a piece of the pass took.
    taken: u64,
    /// The last whose slots that piece has gone over.
    served: u64,
    /// The slots of the tickets after `taken`, for the pass: heap and slot.
    pass: Vec<(usize, u32)>,
    /// The slots asked for since the last count, for [`land`].
    count: Vec<WrittenSlot>,
}

impl Tickets {
    const fn new() -> Tickets {
        Tickets { asked: 0, taken: 0, served: 0, pass: Vec::new(), count: Vec::new() }
    }

    /// A ticket for `slots`.
    fn ask(&mut self, slots: Vec<WrittenSlot>) -> u64 {
        self.asked += 1;
        for slot in slots {
            if self.pass.len() < WRITTEN_MOST {
                self.pass.push((slot.0, slot.1));
            }
            if self.count.len() < WRITTEN_MOST {
                self.count.push(slot);
            }
        }
        self.asked
    }

    /// For a piece of the pass: the last ticket, with the slots of those
    /// asked since the last piece took any.
    fn take(&mut self) -> Option<(u64, Vec<(usize, u32)>)> {
        if self.asked <= self.taken {
            return None;
        }
        self.taken = self.asked;
        Some((self.asked, std::mem::take(&mut self.pass)))
    }

    /// The pass went over the slots of every ticket up to `ticket`: whether
    /// that is news.
    fn serve(&mut self, ticket: u64) -> bool {
        let news = ticket > self.served;
        if news {
            self.served = ticket;
        }
        news
    }

    /// For a submission: the ticket it waits for, and the slots to count;
    /// `None` if nothing was asked since the last.
    fn due(&mut self) -> Option<(u64, Vec<WrittenSlot>)> {
        if self.served >= self.asked && self.count.is_empty() {
            return None;
        }
        Some((self.asked, std::mem::take(&mut self.count)))
    }
}

static TICKETS: (Mutex<Tickets>, Condvar) = (Mutex::new(Tickets::new()), Condvar::new());

/// Whether a ticket waits that no piece of the pass has taken yet (read
/// without the lock by the pass, for each slot it goes over).
static TICKET_WAITS: AtomicBool = AtomicBool::new(false);

/// A round of the heaps' records wrote `slots`, whose textures wait, and
/// asks the pass beside the lists for them: their ticket.
pub(crate) fn written_ask(slots: Vec<WrittenSlot>) -> u64 {
    let mut tickets = TICKETS.0.lock().unwrap_or_else(|e| e.into_inner());
    let ticket = tickets.ask(slots);
    TICKET_WAITS.store(true, Relaxed);
    ticket
}

/// For a piece of the pass beside the lists: the last ticket and the slots
/// of those not taken yet (heap and slot), to go over first.
pub(crate) fn written_for_pass() -> Option<(u64, Vec<(usize, u32)>)> {
    if !TICKET_WAITS.load(Relaxed) {
        return None;
    }
    let mut tickets = TICKETS.0.lock().unwrap_or_else(|e| e.into_inner());
    TICKET_WAITS.store(false, Relaxed);
    tickets.take()
}

/// Whether a ticket waits that no piece of the pass has taken yet: the
/// piece going on ends, and the next goes over its slots first.
pub(crate) fn written_waits() -> bool {
    TICKET_WAITS.load(Relaxed)
}

/// The pass went over the slots of every ticket up to `ticket` (0: none).
pub(crate) fn written_served(ticket: u64) {
    if ticket == 0 {
        return;
    }
    if TICKETS.0.lock().unwrap_or_else(|e| e.into_inner()).serve(ticket) {
        TICKETS.1.notify_all();
    }
}

/// Waits until the pass went over the slots of `ticket`, or until `until`;
/// whether it has.
fn wait_served(ticket: u64, until: std::time::Instant) -> bool {
    let mut tickets = TICKETS.0.lock().unwrap_or_else(|e| e.into_inner());
    while tickets.served < ticket {
        let now = std::time::Instant::now();
        if now >= until {
            return false;
        }
        tickets = TICKETS.1.wait_timeout(tickets, until - now).unwrap_or_else(|e| e.into_inner()).0;
    }
    true
}

/// Since the start ([`written_land_us`]): slots written whose texture
/// waited that showed it when the next submission went, that did not (the
/// stand-in or a null view, as before), that the title wrote again
/// meanwhile (or of another heap); submissions that waited for them, and
/// the microseconds.
pub(crate) static WRITTEN_LANDED: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Why a slot written whose texture waited did not show it when the next
/// submission went ([`written_land_us`]): what the pass's piece over it
/// found ([`written_why`]), or that it found nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// Its memory is not mapped.
    Away = 0,
    /// Mapped in part: the pass waits for all its levels
    /// (`MUD_WHOLE_LEVELS_MS`).
    Whole,
    /// Mapped in part, no more of it than at its last upload; or bytes are
    /// coming into it.
    Partly,
    /// The card has no room for it.
    NoRoom,
    /// Handed back to the lists though its copy holds these bytes: a list
    /// uploaded it lately, and the slot shows it after a list of its own.
    HandedSame,
    /// Handed back to the lists to upload: a texture a list used already
    /// (the copy queue here takes only new ones).
    HandedOld,
    /// Handed back to the lists to upload: a new texture the copy queue here
    /// turned down (levels on demand, a copy filled already, its bytes on
    /// their way at the most).
    Handed,
    /// Its upload went here, and had not landed when the submission went.
    Ahead,
    /// Made from the copy it had, and held until the lists sent before it
    /// have run (`MUD_SHOW_NEW_LATER`).
    Lists,
    /// The piece over the slots ended before it: its time was over, or a
    /// list wanted the pass.
    NotReached,
    /// The piece over the slots ended before it as the frame's bytes for
    /// uploads or the pass's time were spent (`crate::draw`'s stage budget).
    Spent,
    /// Not in the queue of textures picked by index, or due later.
    NotDue,
    /// The pass had not gone over the slots by the end of the frame's wait.
    WaitOver,
    /// Anything else (a texture the host renders to, no texture's view any
    /// more, commit refused).
    Other,
}

/// How many [`Why`]s there are.
pub(crate) const WHYS: usize = 14;

/// What they are called, for the recording and the log, in [`Why`]'s order.
pub(crate) const WHY_NAMES: [&str; WHYS] = [
    "not mapped",
    "waits for its levels",
    "partly mapped",
    "no room",
    "to a list, its copy holds it",
    "to a list, used by one",
    "to a list, turned down",
    "upload on its way",
    "held for lists before",
    "not reached",
    "the frame's bytes or time spent",
    "not due",
    "wait over",
    "other",
];

/// Since the start: the slots of [`WRITTEN_LANDED`] that did not show their
/// texture, by [`Why`].
pub(crate) static WRITTEN_WHY: [AtomicU64; WHYS] = [const { AtomicU64::new(0) }; WHYS];

/// What the pass's piece over written slots found of each (heap, slot), for
/// the count of those that did not show their texture.
static WHY_OF: std::sync::LazyLock<Mutex<std::collections::HashMap<(usize, u32), Why>>> =
    std::sync::LazyLock::new(Mutex::default);

/// The pass's piece over written slots ([`written_for_pass`]) found `why` of
/// slot `index` of heap `heap` (`None`: nothing yet, forget what was found
/// before).
pub(crate) fn written_why(heap: usize, index: u32, why: Option<Why>) {
    let mut of = WHY_OF.lock().unwrap_or_else(|e| e.into_inner());
    match why {
        Some(why) => {
            // (Bounded: what nothing counted is let go.)
            if of.len() >= 1 << 16 {
                of.clear();
            }
            of.insert((heap, index), why);
        }
        None => {
            of.remove(&(heap, index));
        }
    }
}

/// [`written_why`] for slots the piece did not get to: `why` unless the
/// piece found something of the slot already.
pub(crate) fn written_why_unset(heap: usize, slots: &[u32], why: Why) {
    let mut of = WHY_OF.lock().unwrap_or_else(|e| e.into_inner());
    if of.len() + slots.len() >= 1 << 16 {
        return;
    }
    for &index in slots {
        of.entry((heap, index)).or_insert(why);
    }
}

/// [`land`]'s part for the slots just written ([`written_land_us`], `most`
/// microseconds a frame): the piece of the pass that goes over them, then
/// the uploads on their way, which make their slots as they land
/// (`crate::descriptor::host::flip_now`); then how many show their texture,
/// and why the others do not.
fn land_written(most: u64) {
    let Some((ticket, mut slots)) = TICKETS.0.lock().unwrap_or_else(|e| e.into_inner()).due() else {
        return;
    };
    static SPENT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let frame = crate::frame::current();
    let left = land_shared_left(land_left(most, frame, SPENT[0].load(Relaxed), SPENT[1].load(Relaxed)), frame);
    let served = if left > 0 {
        let began = std::time::Instant::now();
        let until = began + std::time::Duration::from_micros(left);
        let served = {
            let _waits = crate::timeline::span("a submission waits for the textures of slots just written");
            let served = wait_served(ticket, until);
            if served {
                wait_idle(until);
            }
            served
        };
        let took = began.elapsed().as_micros() as u64;
        if SPENT[0].swap(frame, Relaxed) == frame {
            SPENT[1].fetch_add(took, Relaxed);
        } else {
            SPENT[1].store(took, Relaxed);
        }
        land_shared_spent(took, frame);
        WRITTEN_LANDED[3].fetch_add(1, Relaxed);
        WRITTEN_LANDED[4].fetch_add(took, Relaxed);
        served
    } else {
        TICKETS.0.lock().unwrap_or_else(|e| e.into_inner()).served >= ticket
    };
    let mut whys = [0u64; WHYS];
    let counted = {
        let mut of = WHY_OF.lock().unwrap_or_else(|e| e.into_inner());
        crate::descriptor::host::written_shown(&mut slots, |heap, index, shown| {
            let found = of.remove(&(heap, index));
            if !shown {
                let why = found.unwrap_or(if served { Why::NotReached } else { Why::WaitOver });
                whys[why as usize] += 1;
            }
        })
    };
    for (n, by) in WRITTEN_LANDED.iter().zip(counted) {
        n.fetch_add(by, Relaxed);
    }
    for (n, by) in WRITTEN_WHY.iter().zip(whys) {
        if by > 0 {
            n.fetch_add(by, Relaxed);
        }
    }
}

/// Since the start, while the recording runs: submissions looked at as they
/// went to the card, the slots that showed the gray stand-in then (their
/// title record a texture's view that is no table's: what the submission's
/// shaders find there if they pick it), and of them those that had shown a
/// texture before. The honest count of gray sent, where
/// `crate::descriptor::host::blanked` counts the slots made gray.
pub(crate) static GRAY_SENT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// A submission goes to the card: its gray slots counted ([`GRAY_SENT`]),
/// while the recording runs.
fn gray_sent() {
    if !crate::overlay::record::recording() {
        return;
    }
    let [gray, had] = crate::descriptor::host::gray_at_send();
    GRAY_SENT[0].fetch_add(1, Relaxed);
    GRAY_SENT[1].fetch_add(gray, Relaxed);
    GRAY_SENT[2].fetch_add(had, Relaxed);
}

/// Called before a submission is handed to the card: the uploads on their
/// way land first, for as long as the frame's share lasts ([`land_us`]), so
/// the slots that wait for them show their texture when the submission's
/// draws read them. An upload takes 0.3 ms from its asking in the mean, and
/// the passes ask for them while the lists are recorded, so most are there
/// by now; those still on their way are the slots that show the stand-in for
/// a frame. (401,523 of the 415,000 slots shown after their upload in
/// play-20261128-164643-fast-softpages showed it meanwhile, 0.48 frames in
/// the mean.) With [`written_land_us`] it first waits for the textures of
/// the slots written just before ([`land_written`]).
pub(crate) fn land() {
    let written = written_land_us();
    if written != 0 {
        land_written(written);
    }
    land_uploads();
    // (After the waits: what the submission reads as it goes.)
    gray_sent();
}

/// [`land`]'s wait for the uploads on their way.
fn land_uploads() {
    let data = DATA_DUE.swap(false, Relaxed);
    let gray = STANDIN_DUE.swap(false, Relaxed);
    let due = data || gray;
    let most = land_most(land_most(land_us(), data_land_us(), data), standin_land_us(), gray);
    if most == 0 || *OUT.0.lock().unwrap_or_else(|e| e.into_inner()) == 0 {
        return;
    }
    static SPENT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let frame = crate::frame::current();
    let left = land_shared_left(land_left(most, frame, SPENT[0].load(Relaxed), SPENT[1].load(Relaxed)), frame);
    if left == 0 {
        return;
    }
    let began = std::time::Instant::now();
    let _waits = crate::timeline::span("a submission waits for textures on their way");
    let there = wait_idle(began + std::time::Duration::from_micros(left));
    let took = began.elapsed().as_micros() as u64;
    if SPENT[0].swap(frame, Relaxed) == frame {
        SPENT[1].fetch_add(took, Relaxed);
    } else {
        SPENT[1].store(took, Relaxed);
    }
    land_shared_spent(took, frame);
    LANDED_FOR[0].fetch_add(1, Relaxed);
    LANDED_FOR[1].fetch_add(took, Relaxed);
    LANDED_FOR[2].fetch_add(u64::from(there), Relaxed);
    if due {
        DATA_LANDED[0].fetch_add(1, Relaxed);
        DATA_LANDED[1].fetch_add(took, Relaxed);
        DATA_LANDED[2].fetch_add(u64::from(there), Relaxed);
    }
}

/// Waits until every job sent has run and called what waited for it, or
/// until `until`; whether they have.
pub(crate) fn wait_idle(until: std::time::Instant) -> bool {
    let mut out = OUT.0.lock().unwrap_or_else(|e| e.into_inner());
    while *out > 0 {
        let now = std::time::Instant::now();
        if now >= until {
            return false;
        }
        out = OUT.1.wait_timeout(out, until - now).unwrap_or_else(|e| e.into_inner()).0;
    }
    true
}

/// A list is about to record an upload into `copy`: one on its way here runs
/// first, and no other is taken after it.
pub(crate) fn listed(copy: &HostTexture) {
    if copy.ahead.compare_exchange(NONE, LISTED, Relaxed, Relaxed) != Err(PENDING) {
        return;
    }
    STATS[5].fetch_add(1, Relaxed);
    let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
    let started = std::time::Instant::now();
    while way.iter().any(|(serial, _)| *serial == copy.serial) && started.elapsed().as_millis() < 1000 {
        way = LANDED.wait_timeout(way, std::time::Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// The copy queue and its threads, made on first use.
/// Whether the two threads that read, detile and copy the uploads here are
/// kept on the fast cores (`MUD_AHEAD_PCORES=1`; off by default; read when
/// they start, so not A/B-able within a run). The title's threads run on the
/// slow cores (`MUD_TITLE_SLOW_CORES`), and nothing keeps these off them:
/// in a burst they read and detile 16 MB at a time beside the title's own
/// work (2026-12-10: hitches with the title's present 45-108 ms late came
/// with 200-413 MB uploaded in the frame).
fn pcores() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_AHEAD_PCORES"))
}

fn workers() -> Option<&'static ID3D12CommandQueue> {
    /// Free-threaded.
    struct Queue(ID3D12CommandQueue);
    // SAFETY: a command queue is free-threaded.
    unsafe impl Send for Queue {}
    // SAFETY: as above.
    unsafe impl Sync for Queue {}
    static WORKERS: OnceLock<Option<Queue>> = OnceLock::new();
    WORKERS
        .get_or_init(|| {
            let host = crate::host::host()?;
            // SAFETY: plain object creation.
            let queue: ID3D12CommandQueue = unsafe {
                host.device
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_COPY,
                        ..Default::default()
                    })
                    .ok()?
            };
            for n in 0..worker_count() {
                let worker = Worker::new(&host.device, queue.clone()).ok()?;
                std::thread::Builder::new()
                    .name(format!("uploads ahead {n}"))
                    .spawn(move || {
                        if pcores() {
                            crate::cores::keep_on_fast_cores("uploads ahead");
                        }
                        worker.work()
                    })
                    .ok()?;
            }
            Some(Queue(queue))
        })
        .as_ref()
        .map(|q| &q.0)
}

struct Worker {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
}

// SAFETY: a worker's objects are its thread's own; the queue is free-threaded.
unsafe impl Send for Worker {}

impl Worker {
    fn new(device: &ID3D12Device, queue: ID3D12CommandQueue) -> windows::core::Result<Worker> {
        // SAFETY: plain object creation.
        unsafe {
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)?;
            list.Close()?;
            Ok(Worker { queue, allocator, list, fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)? })
        }
    }

    fn work(self) {
        let mut value = 0;
        loop {
            let mut jobs = Vec::new();
            {
                let mut queue = QUEUE.0.lock().unwrap_or_else(|e| e.into_inner());
                while queue.is_empty() {
                    queue = QUEUE.1.wait(queue).unwrap_or_else(|e| e.into_inner());
                }
                let mut bytes = 0;
                while bytes < BATCH.0 && jobs.len() < BATCH.1
                    && let Some(job) = queue.pop_front()
                {
                    bytes += job.staging.read as u64;
                    jobs.push(job);
                }
            }
            value += 1;
            // (Not read early meanwhile: the copy reads the buffers,
            // `refresh_early`.)
            jobs.iter().for_each(|job| early_hold(&job.staging, true));
            if let Err(e) = self.copy(&jobs, value) {
                tracing::warn!(error = %e, "uploads ahead did not run");
            }
            jobs.iter().for_each(|job| early_hold(&job.staging, false));
            finish(jobs);
        }
    }

    fn copy(&self, jobs: &[Arc<Job>], value: u64) -> windows::core::Result<()> {
        for job in jobs {
            job.staging.refresh();
        }
        // SAFETY: this worker's allocator and list, whose last submission has
        // run; the jobs hold what the list names until after the wait.
        unsafe {
            self.allocator.Reset()?;
            self.list.Reset(&self.allocator, None)?;
            for job in jobs {
                job.record(&self.list);
            }
            self.list.Close()?;
            self.queue.ExecuteCommandLists(&[Some(self.list.cast()?)]);
            self.queue.Signal(&self.fence, value)?;
            // (Without an event: this waits.)
            self.fence.SetEventOnCompletion(value, windows::Win32::Foundation::HANDLE::default())?;
        }
        Ok(())
    }
}

impl Job {
    /// # Safety
    /// `list` is an open copy list, and the job lives until it has run.
    unsafe fn record(&self, list: &ID3D12GraphicsCommandList) {
        let (s, texture) = (&self.staging, &self.copy.texture);
        for (i, footprint) in s.footprints.iter().enumerate() {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: a borrowed pointer the location never releases.
                pResource: unsafe { std::mem::transmute_copy(texture) },
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: s.first - s.level0 + i as u32 },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: as above.
                pResource: unsafe { std::mem::transmute_copy(&s.buffer) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: s.base + footprint.Offset, ..*footprint },
                },
            };
            // SAFETY: the caller's.
            unsafe { list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
        }
    }
}

/// The jobs' copies have run.
fn finish(jobs: Vec<Arc<Job>>) {
    for job in &jobs {
        // (For the recording's lines: uploads on the copy queue.)
        crate::draw::note_upload_bytes(false, job.staging.read as u64);
        job.staging.uploaded.store(true, Relaxed);
        job.staging.dirty.store(false, Relaxed);
        job.staging.note_held();
        job.staging.note_filled(&job.copy, 0);
        // (Diagnostics, `MUD_BLANK_READS=1`: filled from zeros, or not.)
        #[cfg(feature = "diagnostics")]
        if crate::descriptor::host::blank_reads_on() || crate::volwrite::on() || crate::volwrite::dump_tiny_on() {
            let (memory, read) = job.staging.memory();
            let zero = crate::draw::zero_sample(memory as u64, read as u64);
            // (Or its largest level alone: a sharper level not landed.)
            let largest = !zero && crate::draw::zero_largest(memory as u64, read as u64);
            crate::descriptor::host::copy_filled(&job.copy.texture, zero || largest);
            crate::volwrite::upload(&job.copy.texture, memory, read, zero, largest);
            crate::volwrite::tiny(memory, read, job.staging.layout(), zero);
        }
        job.copy.ahead.store(DONE, Relaxed);
        BYTES.fetch_sub(job.staging.read as u64, Relaxed);
    }
    {
        let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
        way.retain(|(serial, _)| !jobs.iter().any(|job| job.copy.serial == *serial));
        LANDED.notify_all();
    }
    for job in &jobs {
        let us = job.asked.elapsed().as_micros() as u64;
        let n = STATS[0].fetch_add(1, Relaxed) + 1;
        let bytes = STATS[1].fetch_add(job.staging.read as u64, Relaxed) + job.staging.read as u64;
        let all = STATS[2].fetch_add(us, Relaxed) + us;
        let most = STATS[3].fetch_max(us, Relaxed).max(us);
        if n == 1 || n.is_multiple_of(5000) {
            tracing::info!(
                "textures uploaded ahead of the lists (MUD_UPLOAD_AHEAD=1), since the start: {n}, {} MB, {:.1} ms from the asking until they were there, the longest {:.0}; {} turned down (of them {} for the bytes on their way, at most {} MB, MUD_AHEAD_INFLIGHT_MB; {} threads, MUD_AHEAD_WORKERS), {} waited for by lists; turned down by why: {}",
                bytes >> 20,
                all as f64 / n as f64 / 1e3,
                most as f64 / 1e3,
                STATS[4].load(Relaxed),
                TURNED_BUSY.load(Relaxed),
                self::most() >> 20,
                worker_count(),
                STATS[5].load(Relaxed),
                turned_text(&TURNED.each_ref().map(|n| n.load(Relaxed)))
            );
        }
        let then = job.then.lock().unwrap_or_else(|e| e.into_inner()).take();
        for f in then.into_iter().flatten() {
            f();
        }
    }
    crate::descriptor::host::flip_now();
    let mut out = OUT.0.lock().unwrap_or_else(|e| e.into_inner());
    *out = out.saturating_sub(jobs.len() as u64);
    OUT.1.notify_all();
}

/// Whether `resource`'s host copy was filled here: no list still brings what
/// it shows.
pub(crate) fn there(resource: This) -> bool {
    crate::resource::made_copy(resource).is_some_and(|copy| copy.ahead.load(Relaxed) == DONE)
}

/// Whether an upload of `copy`'s is on its way on the copy queue and has not
/// run (`crate::cardcache`: such a copy is not kept).
pub(crate) fn pending(copy: &HostTexture) -> bool {
    copy.ahead.load(Relaxed) == PENDING
}

/// The state of [`HostTexture::ahead`] of a new host copy.
pub(crate) fn fresh() -> AtomicU8 {
    AtomicU8::new(NONE)
}

// ---------------------------------------------------------------------------
// Textures read and detiled early (`MUD_REFRESH_EARLY`).

/// Whether a list's texture upload is read and detiled by threads of ours as
/// soon as the list records it (`HostList::defer_texture`), so that the
/// refresh at its submission finds it done and reads again only what the
/// write journal, or a write of ours into title memory since
/// (`crate::watch::our_any_writes_clean`: flights landed, title copies,
/// remaps, kernel reads, the card's writes in place, our steps), says changed
/// (`MUD_REFRESH_EARLY=1`; off by default; with `MUD_AB` naming it in
/// diagnostics builds, on and off phase by phase).
///
/// The submitting thread read and detiled a burst's textures at submission:
/// 5-18 ms in the quarter seconds of hitches (release run M0, 2026-12-10:
/// "472 textures (22.6 MB), refreshed at submission 17.7 ms").
///
/// What it does not take: a texture the texture pass picked by index for one
/// upload (read at its submission and never again: `Staging::once`); a
/// staging buffer whose last upload's submission has not run, or that an
/// upload ahead on the copy queue holds (the card may still be reading it).
/// What it changes: our writes into title memory are noted for the whole
/// run (`crate::watch`), as with `MUD_SUBMIT_PREP`.
pub(crate) fn refresh_early() -> bool {
    if !refresh_early_wanted() {
        return false;
    }
    #[cfg(windows)]
    if let Some(on) = crate::ab::pick("MUD_REFRESH_EARLY") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_REFRESH_EARLY"))
}

/// Whether [`refresh_early`] is on or may come on in this run (`MUD_AB`
/// names it): our own writes into title memory are then noted all the time
/// (`crate::watch`), as the check at submission needs them from the early
/// read on. The same answer for the whole run.
pub(crate) fn refresh_early_wanted() -> bool {
    static WANTED: OnceLock<bool> = OnceLock::new();
    *WANTED.get_or_init(|| {
        #[cfg(windows)]
        if crate::ab::bit("MUD_REFRESH_EARLY").is_some() {
            return true;
        }
        crate::switch::on("MUD_REFRESH_EARLY")
    })
}

/// Threads that read early, and the textures waiting at most.
const EARLY_THREADS: usize = 3;
const EARLY_QUEUED_MOST: usize = 8192;
/// Staging buffers known here at most ([`Known`]); past it nothing is
/// read early until submissions have run.
const EARLY_KNOWN_MOST: usize = 1 << 15;

/// Since the start ([`refresh_early`]): textures asked for; read early (the
/// refresh ran: of them some found nothing new); µs of those reads; bytes
/// of title memory read; at submission, early reads taken as they were;
/// early reads read again there (a write of ours since); asked for and not
/// read early (picked for one upload, the card still reading the buffer,
/// the queue or the table full).
pub(crate) static EARLY: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// What is known of a staging buffer here, by its address.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Known {
    /// The generation of our writes (`crate::watch::our_write_gen`) before
    /// an early read not yet checked at a submission.
    early: Option<u64>,
    /// The card may read it until the submission of this number has run
    /// (`crate::host::submissions`).
    busy_until: u64,
    /// Uploads ahead on the copy queue holding it now.
    held: u32,
}

/// What a refresh does ([`refresh_turn`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Turn {
    Go,
    /// Read whole again: what was read early may be stale.
    Again,
    /// Not now (only an early read).
    Skip,
}

/// The rule of [`refresh_turn`]: `early`, whether the read is one of ours
/// ahead of the submission; `once`, a texture picked for one upload;
/// `finished`, the last submission that has run; `after`, the number the
/// submission refreshing now gets at most; `clean(before)`, whether none of
/// our writes touched the texture's memory since generation `before`; `now`,
/// the generation now; `room`, whether a buffer not known yet may be noted.
#[allow(clippy::too_many_arguments)]
fn turn_of(
    known: &mut Known,
    early: bool,
    once: bool,
    finished: u64,
    after: u64,
    clean: impl Fn(u64) -> bool,
    now: u64,
    room: bool,
) -> Turn {
    // (An earlier early read is checked whoever reads now.)
    let stale = known.early.is_some_and(|before| !clean(before));
    if early {
        if once || known.busy_until > finished || known.held > 0 || (!room && *known == Known::default()) {
            return Turn::Skip;
        }
        known.early = Some(now);
        return if stale { Turn::Again } else { Turn::Go };
    }
    // The submission's own read: the card reads the buffer until it has run.
    known.busy_until = known.busy_until.max(after);
    if known.early.take().is_some() {
        EARLY[if stale { 5 } else { 4 }].fetch_add(1, Relaxed);
    }
    if stale { Turn::Again } else { Turn::Go }
}

fn known() -> std::sync::MutexGuard<'static, std::collections::HashMap<usize, Known>> {
    static KNOWN: std::sync::LazyLock<Mutex<std::collections::HashMap<usize, Known>>> = std::sync::LazyLock::new(Default::default);
    KNOWN.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    /// Whether this thread is one of ours that read early.
    static READING_EARLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Called by `Staging::refresh_timed` with the buffer's lock held, before it
/// looks at title memory: `true` if it is to do nothing now (an early read
/// that may not run); `last` is forgotten in part if what an early read put
/// may be stale, so that this read reads it whole.
pub(super) fn refresh_turn(staging: &Staging, last: &mut super::Last) -> bool {
    if !refresh_early_wanted() {
        return false;
    }
    let early = READING_EARLY.with(std::cell::Cell::get);
    let (start, len) = (staging.memory as usize, staging.read);
    let once = staging.once.load(Relaxed);
    // (Taken before the table: nothing else is locked under it. The
    // generation is the one before this read looks at title memory.)
    let (started, finished) = crate::host::submissions();
    let after = started + crate::queue::queued() + 1;
    let now = crate::watch::our_write_gen();
    let turn = {
        let mut table = known();
        let room = table.len() < EARLY_KNOWN_MOST || {
            table.retain(|_, k| k.early.is_some() || k.held > 0 || k.busy_until > finished);
            table.len() < EARLY_KNOWN_MOST
        };
        let key = std::ptr::from_ref(staging) as usize;
        let mut k = table.get(&key).copied().unwrap_or_default();
        let turn = turn_of(&mut k, early, once, finished, after, |before| crate::watch::our_any_writes_clean(start, start + len, before), now, room);
        if turn != Turn::Skip || k != Known::default() {
            table.insert(key, k);
        }
        turn
    };
    match turn {
        Turn::Go => false,
        Turn::Skip => {
            EARLY[6].fetch_add(1, Relaxed);
            true
        }
        Turn::Again => {
            // Read whole: the journal's answer and the hash no longer say
            // what the buffer holds. (How hot a guarded texture is stays.)
            last.hash = None;
            last.asked = 0;
            last.partial = None;
            false
        }
    }
}

/// An upload ahead holds `staging` from its refresh until its copy has run.
fn early_hold(staging: &Staging, hold: bool) {
    if !refresh_early_wanted() {
        return;
    }
    let key = std::ptr::from_ref(staging) as usize;
    let mut table = known();
    let k = table.entry(key).or_default();
    k.held = if hold { k.held + 1 } else { k.held.saturating_sub(1) };
}

/// The queue of textures to read early, and those in it.
fn early_queue() -> &'static (Mutex<(VecDeque<Arc<Staging>>, std::collections::HashSet<usize>)>, Condvar) {
    static QUEUE: std::sync::LazyLock<(Mutex<(VecDeque<Arc<Staging>>, std::collections::HashSet<usize>)>, Condvar)> =
        std::sync::LazyLock::new(|| (Mutex::new((VecDeque::new(), Default::default())), Condvar::new()));
    &QUEUE
}

/// A list recorded an upload of `staging` (`HostList::defer_texture`): read
/// early by our threads ([`refresh_early`]).
pub(crate) fn refresh_early_ask(staging: &Arc<Staging>) {
    if !refresh_early() {
        return;
    }
    EARLY[0].fetch_add(1, Relaxed);
    if staging.once.load(Relaxed) {
        EARLY[6].fetch_add(1, Relaxed);
        return;
    }
    let (queue, ready) = early_queue();
    {
        let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
        if queue.0.len() >= EARLY_QUEUED_MOST {
            EARLY[6].fetch_add(1, Relaxed);
            return;
        }
        if !queue.1.insert(Arc::as_ptr(staging) as usize) {
            return;
        }
        queue.0.push_back(staging.clone());
    }
    early_threads();
    ready.notify_one();
}

/// The threads that read early, started on first use (on the fast cores:
/// the title's run on the slow ones).
fn early_threads() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        for n in 0..EARLY_THREADS {
            let _ = std::thread::Builder::new().name(format!("textures early {n}")).spawn(|| {
                crate::cores::keep_on_fast_cores("textures early");
                READING_EARLY.with(|r| r.set(true));
                early_work();
            });
        }
    });
}

fn early_work() {
    let (queue, ready) = early_queue();
    loop {
        let staging = {
            let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(staging) = queue.0.pop_front() {
                    queue.1.remove(&(Arc::as_ptr(&staging) as usize));
                    break staging;
                }
                queue = ready.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        // (Switched off meanwhile, by a phase of `MUD_AB`: left to the
        // submission.)
        if !refresh_early() {
            continue;
        }
        let started = std::time::Instant::now();
        // (Not `refresh`: that counts as the submitting thread's preparing.)
        let read = staging.refresh_now();
        EARLY[1].fetch_add(1, Relaxed);
        EARLY[2].fetch_add(started.elapsed().as_micros() as u64, Relaxed);
        EARLY[3].fetch_add(read as u64, Relaxed);
    }
}

/// [`EARLY`] so far, for the recording.
pub(crate) fn early_so_far() -> [u64; 7] {
    std::array::from_fn(|i| EARLY[i].load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The copy queue's turn-downs are said by why, the most first, those
    /// with none left out.
    #[test]
    fn turn_downs_are_said_by_why() {
        let mut counts = [0u64; TURNED_KINDS];
        assert_eq!(turned_text(&counts), "none");
        counts[Turned::Filled as usize] = 40;
        counts[Turned::Levels as usize] = 900;
        counts[Turned::Busy as usize] = 3;
        assert_eq!(turned_text(&counts), "its first levels from the old copy 900, already filled 40, bytes on their way 3");
        assert_eq!(TURNED_NAMES.len(), Turned::Staged as usize + 1);
    }

    /// The copy queue's switches: MB on their way (unset or 0: as before) and
    /// threads (1 to 8; unset or not a number: 2).
    #[test]
    fn the_copy_queue_switches_read_as_meant() {
        assert_eq!(inflight_of(None), None);
        assert_eq!(inflight_of(Some("0")), None);
        assert_eq!(inflight_of(Some(" 256 ")), Some(256));
        assert_eq!(inflight_of(Some("lots")), None);
        assert_eq!(workers_of(None), 2);
        assert_eq!(workers_of(Some("4")), 4);
        assert_eq!(workers_of(Some("0")), 1);
        assert_eq!(workers_of(Some("32")), 8);
        assert_eq!(workers_of(Some("x")), 2);
    }

    /// An early read is taken at the submission unless a write of ours came
    /// since; one is not made of a buffer the card may be reading, held by an
    /// upload ahead, or picked for one upload; the submission's read keeps
    /// the buffer from early reads until it has run.
    #[test]
    fn early_reads_are_checked_at_the_submission() {
        let clean = |_| true;
        let written = |_| false;
        // Read early, then at the submission: taken as it was.
        let mut k = Known::default();
        assert_eq!(turn_of(&mut k, true, false, 10, 12, clean, 5, true), Turn::Go);
        assert_eq!(k.early, Some(5));
        assert_eq!(turn_of(&mut k, false, false, 10, 12, clean, 6, true), Turn::Go);
        assert_eq!((k.early, k.busy_until), (None, 12));
        // The card may read it until submission 12 has run: not early.
        assert_eq!(turn_of(&mut k, true, false, 11, 13, clean, 7, true), Turn::Skip);
        assert_eq!(k.early, None);
        // Once it has: early again; a write of ours since, and the
        // submission reads it whole.
        assert_eq!(turn_of(&mut k, true, false, 12, 13, clean, 8, true), Turn::Go);
        assert_eq!(turn_of(&mut k, false, false, 12, 13, written, 9, true), Turn::Again);
        assert_eq!(k.early, None);
        // A second early read after a write of ours since the first: whole.
        let mut k = Known::default();
        assert_eq!(turn_of(&mut k, true, false, 0, 1, clean, 1, true), Turn::Go);
        assert_eq!(turn_of(&mut k, true, false, 0, 1, written, 2, true), Turn::Again);
        assert_eq!(k.early, Some(2));
        // Picked for one upload, held by an upload ahead, or no room: never early.
        let mut k = Known::default();
        assert_eq!(turn_of(&mut k, true, true, 0, 1, clean, 1, true), Turn::Skip);
        let mut k = Known { held: 1, ..Known::default() };
        assert_eq!(turn_of(&mut k, true, false, 0, 1, clean, 1, true), Turn::Skip);
        let mut k = Known::default();
        assert_eq!(turn_of(&mut k, true, false, 0, 1, clean, 1, false), Turn::Skip);
        // A submission's read of a buffer never read early: as before.
        let mut k = Known::default();
        assert_eq!(turn_of(&mut k, false, false, 0, 4, written, 1, true), Turn::Go);
        assert_eq!(k.busy_until, 4);
    }

    /// A round that wrote slots whose textures wait takes a ticket; the pass
    /// takes the slots of every ticket not taken yet at once; a submission
    /// waits for the last ticket asked and counts the slots asked since the
    /// last count, once.
    #[test]
    fn written_slots_are_served_by_ticket_and_counted_once() {
        let mut tickets = Tickets::new();
        assert_eq!(tickets.take(), None);
        assert_eq!(tickets.due(), None, "nothing asked: no wait");
        assert_eq!(tickets.ask(vec![(1, 10, 100, 7), (1, 11, 101, 8)]), 1);
        assert_eq!(tickets.ask(vec![(1, 12, 102, 9)]), 2);
        assert_eq!(tickets.take(), Some((2, vec![(1, 10), (1, 11), (1, 12)])));
        assert_eq!(tickets.take(), None, "taken once");
        // A submission before the pass went over them waits for ticket 2.
        let (ticket, slots) = tickets.due().unwrap();
        assert_eq!((ticket, slots.len()), (2, 3));
        // The next has none to count, and waits for the same ticket until
        // it is served.
        assert_eq!(tickets.due(), Some((2, Vec::new())));
        assert!(tickets.serve(2));
        assert!(!tickets.serve(1), "an older ticket is no news");
        assert_eq!(tickets.due(), None);
        // Bounded, whatever comes.
        let many: Vec<WrittenSlot> = (0..WRITTEN_MOST as u32 + 5).map(|i| (1, i, 0, 1)).collect();
        assert_eq!(tickets.ask(many), 3);
        assert_eq!(tickets.take().unwrap().1.len(), WRITTEN_MOST);
        assert_eq!(tickets.due().unwrap().1.len(), WRITTEN_MOST);
    }

    #[test]
    fn the_submissions_of_a_frame_share_one_wait() {
        assert_eq!(land_left(1_000, 7, 6, 900), 1_000);
        assert_eq!(land_left(1_000, 7, 7, 900), 100);
        assert_eq!(land_left(1_000, 7, 7, 1_300), 0);
        assert_eq!(land_left(0, 7, 6, 0), 0);
        // A data texture's slot null: the longer of the two; else as before.
        assert_eq!(land_most(1_000, 3_000, true), 3_000);
        assert_eq!(land_most(1_000, 3_000, false), 1_000);
        assert_eq!(land_most(1_000, 0, true), 1_000);
        assert_eq!(land_most(0, 2_000, true), 2_000);
    }

    /// The texels of a placed texture arrive by the copy queue, all levels of
    /// them, and what waits for them is called then; a second asking finds the
    /// first on its way, and a later one is the list's.
    #[test]
    fn a_placed_texture_is_filled_ahead_of_the_lists() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let Some(host) = crate::host::host() else { return };
        // 256x256 BC7, nine levels.
        let desc = [3u32, 0, 0, 0, 256, 0, 256, 0x9_0001, 98, 1, 0, 0x105, 0, 0];
        let whole = crate::resource::placed_bytes(&desc).unwrap() as usize;
        // SAFETY: memory of our own that stays.
        let at = unsafe { VirtualAlloc(std::ptr::null(), whole, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) }.cast::<u8>();
        // SAFETY: as above.
        unsafe { (0..whole).for_each(|i| at.add(i).write((i * 13 + i / 509) as u8)) };
        let texture = crate::resource::texture_at(at as u64, &desc).unwrap();
        crate::resource::want_level(texture, 0);
        let copy = crate::resource::host_copy(texture).unwrap();
        if !crate::pool::fresh(&copy.texture) {
            return;
        }
        assert!(!there(texture));
        let Some(Taken::New(job)) = claim(texture, 0, u64::MAX) else { panic!("not taken") };
        let (told, heard) = std::sync::mpsc::channel();
        let also = told.clone();
        let Some(Taken::Known(same)) = claim(texture, 0, u64::MAX) else { panic!("not known") };
        assert!(Arc::ptr_eq(&job, &same));
        job.then(move || told.send(1).unwrap());
        same.then(move || also.send(2).unwrap());
        send(&job);
        let wait = std::time::Duration::from_secs(20);
        assert_eq!((heard.recv_timeout(wait), heard.recv_timeout(wait)), (Ok(1), Ok(2)));
        assert!(there(texture) && claim(texture, 0, u64::MAX).is_none());
        // Level 0 as the card has it, and as the layout says.
        let layout = crate::resource::texture_memory(texture)
            .and_then(|(_, d)| crate::resource::texture_layout(&d).map(|t| t.planes[0].layout.clone()))
            .unwrap();
        let (pitch, rows) = (1024usize, 64usize);
        let mut expected = vec![0u8; pitch * rows];
        // SAFETY: the memory above.
        let tiled = unsafe { std::slice::from_raw_parts(at, whole) };
        layout.detile(tiled, 0, 0, &mut expected, pitch, pitch * rows).unwrap();
        let back = host.read_back_buffer((pitch * rows) as u64).unwrap();
        let list = host.new_list().unwrap();
        list.close();
        list.reset();
        let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: 0,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(98),
                Width: 256,
                Height: 256,
                Depth: 1,
                RowPitch: pitch as u32,
            },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(&back) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        // SAFETY: an open list, live resources; the mapping spans the buffer.
        unsafe {
            list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            list.close();
            host.execute(&[&list]);
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).unwrap();
            let seen = std::slice::from_raw_parts(data.cast::<u8>(), pitch * rows);
            assert!(seen == expected.as_slice(), "level 0's blocks");
            back.Unmap(0, None);
        }
    }
}
