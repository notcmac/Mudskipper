//! `CMAC_BUFFER_AHEAD=0|report|1` (default `1` ON; `0`/`off` disables).
//!
//! Ported from LARP More Better v0.8.1 (GPL-3.0-or-later), commit 82a3657,
//! `crates/larp-gpu/src/bufahead.rs`; 2026-12-22. Names `LARP_X` are
//! `CMAC_X` here, the defaults are More Better's.
//!
//! A buffer's host copy is normally created lazily on its first draw-time
//! fetch (`crate::shadow::find` / `found`), which can stall recording threads.
//! The title writes the buffer view's record before drawing with it
//! (`descriptor::host::HostHeap::make_from`, `By::Write`). When `CMAC_BUFFER_AHEAD=1`,
//! the written buffer range is handed to a below-normal-priority background
//! worker (`cmac-bufahead`) that pre-creates the host copy via
//! `crate::shadow::find_ahead` ahead of the draw, bounded per-frame (`CMAC_BUFFER_AHEAD_FRAME_MB`,
//! `CMAC_BUFFER_AHEAD_FRAME_N`) and by idle budget (`CMAC_BUFFER_AHEAD_IDLE_MB`).
//!
//! **What differs from More Better** (this tree's fit):
//! - Nothing is made ahead while memory is short: the card's use at or over
//!   the layer's target (`crate::cardmem::last_figures`), or the PC's commit under
//!   its floor (`crate::commit::pressed`). The draw then makes what it needs,
//!   as before; a copy made ahead that no draw comes for would be memory a
//!   texture could have ([`C::SkipPressure`]).
//! - What waits unused (`CMAC_BUFFER_AHEAD_IDLE_MB`) is counted in the bytes
//!   of the copies made, not of the views written: the cap then bounds the
//!   memory made ahead and not yet used, to itself and one copy more.
//! - A hard total (`CMAC_BUFFER_AHEAD_TOTAL_MB`, 256): More Better forgets a
//!   copy made ahead once it has aged unused, so what was made and never
//!   drawn had no bound over hours of play. Here such a copy stays counted
//!   until a draw uses it or it is gone ([`Held`]); at the total the oldest
//!   are given back first (windows outside buffers, as the sweep lets them
//!   go: `crate::shadow::let_go_ahead`), and nothing is made ahead while the
//!   count is not under the total. The worker's own asks no longer mark a
//!   window as used (`crate::shadow` `loose`), so one that only it asks for
//!   goes idle.
//! - The worker is below normal priority while it waits, as More Better's,
//!   but at normal priority while it makes one copy ([`priority`]).
//! - More Better's counters are written and never read. Here they are said
//!   with the session watch's minute line ([`minute`]), with the bytes of
//!   copies made ahead that no draw used.

use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use crate::shadow::Shadow;

/// 0 off (`0`/`off`), 1 report, 2 on (`1`, default ON).
fn mode() -> u8 {
    static M: OnceLock<u8> = OnceLock::new();
    *M.get_or_init(|| {
        let m = mode_of(std::env::var("CMAC_BUFFER_AHEAD").ok().as_deref());
        if m != 0 {
            tracing::info!(
                "CMAC_BUFFER_AHEAD={}: buffer view writes pre-create host copies on background worker (frame cap {} MB / {}, idle cap {} MB, never drawn {} MB at most)",
                if m == 2 { "1" } else { "report" },
                frame_mb(),
                frame_n(),
                idle_mb(),
                total_mb()
            );
        } else {
            tracing::info!("CMAC_BUFFER_AHEAD=0: host copies of buffers are made at their first draw, as before");
        }
        m
    })
}

fn mode_of(value: Option<&str>) -> u8 {
    match value.unwrap_or_default().trim() {
        "0" | "off" => 0,
        "report" => 1,
        "" | "1" | "on" => 2,
        other => {
            tracing::warn!(value = other, "CMAC_BUFFER_AHEAD: 0, report, or 1; anything else is off");
            0
        }
    }
}

#[inline]
pub(crate) fn on() -> bool {
    mode() != 0
}

/// Whether copies are made ahead (`CMAC_BUFFER_AHEAD=1`, the default), and
/// not only counted: with it `crate::shadow`'s `loose` makes a window's
/// buffer with the windows' lock let go, as More Better's does, so that the
/// worker here never holds that lock through a host call.
#[inline]
pub(crate) fn making() -> bool {
    mode() == 2
}

fn env_u64(var: &str, default: u64) -> u64 {
    std::env::var(var).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}
fn lead_ms() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| env_u64("CMAC_BUFFER_AHEAD_LEAD_MS", 5))
}
fn frame_mb() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| env_u64("CMAC_BUFFER_AHEAD_FRAME_MB", 32))
}
fn frame_n() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| env_u64("CMAC_BUFFER_AHEAD_FRAME_N", 32))
}
fn idle_mb() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| env_u64("CMAC_BUFFER_AHEAD_IDLE_MB", 128))
}
/// `CMAC_BUFFER_AHEAD_TOTAL_MB` (this tree's, 256): the hard total of copies
/// made ahead that no draw has used, waiting or aged ([`Held`]). With it
/// reached the oldest are given back, and nothing is made ahead until the
/// count is under it again: it is never passed by more than one copy. 256 MiB
/// is a sixtieth of a 16 GB card and under a hundredth of a 32 GB PC.
fn total_mb() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| env_u64("CMAC_BUFFER_AHEAD_TOTAL_MB", 256))
}

const REHAND_MS: u64 = 2_000;
const MOST_NOTED: usize = 32_768;
const MOST_QUEUED: usize = 4_096;
const AGE_FRAMES: u64 = 300;

#[derive(Clone, Copy)]
enum C {
    Handed,
    HandedMb,
    QueueDrops,
    NotedCleared,
    Made,
    MadeBytes,
    MadeNs,
    FoundMade,
    FoundNs,
    NoCopy,
    SkipFrame,
    SkipIdle,
    Used,
    NeverAged,
    NeverLetGo,
    SlowFetch,
    SlowFetchNs,
    Covered,
    SlowNotFinished,
    SlowSkipped,
    SlowOtherRange,
    SlowOtherCopy,
    SlowNotHanded,
    OtherCopyAlive,
    /// (This tree's.) Not made because memory was short.
    SkipPressure,
    /// (This tree's.) The bytes of copies made ahead that aged unused, or
    /// were let go unused.
    NeverBytes,
    /// (This tree's, the hard total.) Not made because the copies no draw
    /// has used were at the total; copies given back for it and their
    /// bytes; copies found in use when asked back; aged copies that went by
    /// themselves.
    SkipTotal,
    GivenBack,
    GivenBackBytes,
    UsedOther,
    AgedGone,
}
const N: usize = C::AgedGone as usize + 1;
static CN: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static LEAD: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
static MADE_LONGEST: AtomicU64 = AtomicU64::new(0);

#[inline]
fn add(c: C, n: u64) {
    CN[c as usize].fetch_add(n, Relaxed);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Queued,
    Making,
    Made(usize),
    Found(usize),
    NoCopy,
    Skipped,
}

struct Note {
    end: u64,
    first: Instant,
    state: State,
}

static NOTED: Mutex<BTreeMap<u64, Note>> = Mutex::new(BTreeMap::new());

/// What giving back one copy made ahead came to (`crate::shadow::let_go_ahead`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LetGo {
    /// Given back: out of its table and retired.
    Gone,
    /// Something holds it or asked for it: in use, so no longer one that no
    /// draw came for.
    InUse,
    /// Not one that is given back (the copy of a buffer the title
    /// registered): it stays, and stays counted.
    Kept,
    /// Gone already by itself.
    Dead,
}

/// One copy made ahead that no draw has used yet.
struct Entry<T> {
    copy: T,
    bytes: u64,
    /// The frame it was made in, and its place in the order of making.
    frame: u64,
    seq: u64,
    /// Not used for [`AGE_FRAMES`]: no longer "waiting", still held.
    aged: bool,
    /// [`LetGo::Kept`] was the answer once: not asked again.
    kept: bool,
}

/// The copies made ahead that no draw has used yet, and their bytes: all of
/// them (`bytes`, what the hard total `CMAC_BUFFER_AHEAD_TOTAL_MB` bounds) and
/// those not yet aged (`waiting`, what `CMAC_BUFFER_AHEAD_IDLE_MB` bounds, as
/// More Better's count). This tree's: More Better forgets a copy when it ages,
/// so that what was made ahead and never drawn had no bound over a long
/// session. A copy leaves the count when a draw uses it, when it is gone, or
/// when it is given back ([`make_room`]).
struct Held<T> {
    by_id: BTreeMap<usize, Entry<T>>,
    /// Oldest first.
    by_age: BTreeMap<u64, usize>,
    /// Those of `by_age` that may be asked back ([`make_room`]): aged and not
    /// kept. Its own table, so that the look for them never walks the kept.
    back: BTreeMap<u64, usize>,
    next: u64,
    bytes: u64,
    waiting: u64,
    /// Every copy made before this number has aged (they age in the order
    /// they were made in), so [`Held::age`] begins there.
    aged_to: u64,
    /// Where [`Held::age`]'s next look for gone copies begins.
    look_from: usize,
    /// [`FILTER`] for [`HELD`]; none for a table of a test.
    filter: Option<&'static Filter>,
}

/// The most copies held at once, whatever their bytes: with tiny copies the
/// table itself stays small (a few megabytes).
const HELD_MOST: usize = 65_536;
/// The most copies one [`Held::age`] looks at for being gone. The look is
/// under the lock a draw's fetch may take ([`fetch_end`]), and the table
/// lasts a session: it is walked a part at a time, never whole.
const LOOK_MOST: usize = 256;

/// Which copies may be in [`HELD`], for a draw's fetch to ask without the
/// lock ([`fetch_end`]): how many copies held fall in each of 65,536 places,
/// by their number. Changed with the table, under its lock; read without. A
/// fetch whose copy's place holds none takes no lock, which is most fetches
/// of a long session, when what is held are copies no draw comes for.
struct Filter([AtomicU32; 1 << 16]);

impl Filter {
    fn place(id: usize) -> usize {
        // (A copy's number is its address: the low bits say nothing.)
        ((id as u64 >> 4).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 48) as usize
    }

    fn may_hold(&self, id: usize) -> bool {
        self.0[Self::place(id)].load(Relaxed) != 0
    }
}

static FILTER: Filter = Filter([const { AtomicU32::new(0) }; 1 << 16]);

impl<T> Held<T> {
    const fn new(filter: Option<&'static Filter>) -> Self {
        Held {
            by_id: BTreeMap::new(),
            by_age: BTreeMap::new(),
            back: BTreeMap::new(),
            next: 0,
            bytes: 0,
            waiting: 0,
            aged_to: 0,
            look_from: 0,
            filter,
        }
    }

    /// At the hard total of `cap` bytes, or at [`HELD_MOST`] copies.
    fn full(&self, cap: u64) -> bool {
        self.bytes >= cap || self.by_id.len() >= HELD_MOST
    }

    /// A copy of `bytes` made ahead in `frame`.
    fn made(&mut self, id: usize, copy: T, bytes: u64, frame: u64) {
        self.take(id);
        let seq = self.next;
        self.next += 1;
        self.by_age.insert(seq, id);
        self.by_id.insert(id, Entry { copy, bytes, frame, seq, aged: false, kept: false });
        self.bytes += bytes;
        self.waiting += bytes;
        if let Some(f) = self.filter {
            f.0[Filter::place(id)].fetch_add(1, Relaxed);
        }
    }

    /// Out of the count: used by a draw, gone, or given back.
    fn take(&mut self, id: usize) -> Option<Entry<T>> {
        let e = self.by_id.remove(&id)?;
        self.by_age.remove(&e.seq);
        self.back.remove(&e.seq);
        self.bytes -= e.bytes;
        if !e.aged {
            self.waiting -= e.bytes;
        }
        if let Some(f) = self.filter {
            f.0[Filter::place(id)].fetch_sub(1, Relaxed);
        }
        Some(e)
    }

    /// [`LetGo::Kept`] was the answer for `id`, made as number `seq`: it
    /// stays counted and is not asked again.
    fn keep(&mut self, id: usize, seq: u64) {
        if let Some(e) = self.by_id.get_mut(&id).filter(|e| e.seq == seq) {
            e.kept = true;
            self.back.remove(&seq);
        }
    }

    /// [`Held::take`] if `id` is still the copy made as number `seq`.
    fn take_if(&mut self, id: usize, seq: u64) -> Option<Entry<T>> {
        if self.by_id.get(&id).is_some_and(|e| e.seq == seq) { self.take(id) } else { None }
    }

    /// At `frame`: of the next `most` copies of the table (it is walked a
    /// part at each call, from where the last call ended) those that are gone
    /// (`alive` says no) leave the count, and the copies not used for
    /// [`AGE_FRAMES`] are aged. Returns the gone that were still waiting and
    /// their bytes, the newly aged and their bytes, and the gone that had
    /// aged.
    fn age(&mut self, frame: u64, most: usize, mut alive: impl FnMut(&T) -> bool) -> [u64; 5] {
        let mut out = [0; 5];
        let mut gone = Vec::new();
        if most != 0 {
            let (mut looked, mut last) = (0, 0);
            for (&id, e) in self.by_id.range(self.look_from..).take(most) {
                (looked, last) = (looked + 1, id);
                if !alive(&e.copy) {
                    gone.push(id);
                }
            }
            // (The table's end reached: from its start again.)
            self.look_from = if looked == most { last.wrapping_add(1) } else { 0 };
        }
        for id in gone {
            if let Some(e) = self.take(id) {
                if e.aged {
                    out[4] += 1;
                } else {
                    out[0] += 1;
                    out[1] += e.bytes;
                }
            }
        }
        // In the order of making, which is the order of their frames: up to the first that
        // is not old enough.
        let mut aged_to = self.aged_to;
        for (&seq, id) in self.by_age.range(self.aged_to..) {
            let Some(e) = self.by_id.get_mut(id) else { continue };
            if frame.saturating_sub(e.frame) <= AGE_FRAMES {
                break;
            }
            e.aged = true;
            self.waiting -= e.bytes;
            self.back.insert(seq, *id);
            out[2] += 1;
            out[3] += e.bytes;
            aged_to = seq + 1;
        }
        self.aged_to = aged_to;
        out
    }

    /// The aged copies that may be given back, oldest first, `most` at most.
    fn oldest(&self, most: usize) -> Vec<(usize, u64, T)>
    where
        T: Clone,
    {
        self.back.iter().take(most).filter_map(|(&seq, &id)| Some((id, seq, self.by_id.get(&id)?.copy.clone()))).collect()
    }
}

/// The most copies one look gives back ([`make_room`]): never a burst.
const GIVE_BACK_MOST: usize = 16;

/// With the copies held at or over `cap` bytes: the oldest that no draw came
/// for are given back first (`let_go`, called with no lock held), until the
/// count is under `cap` or [`GIVE_BACK_MOST`] were asked. Returns the copies
/// given back and their bytes, those found in use, and those gone already.
/// One that is kept stays counted and is not asked again.
fn make_room<T: Clone>(held: &Mutex<Held<T>>, cap: u64, mut let_go: impl FnMut(T) -> LetGo) -> [u64; 4] {
    let mut out = [0; 4];
    let lock = || held.lock().unwrap_or_else(|e| e.into_inner());
    let oldest = {
        let h = lock();
        if !h.full(cap) {
            return out;
        }
        h.oldest(GIVE_BACK_MOST)
    };
    for (id, seq, copy) in oldest {
        if !lock().full(cap) {
            break;
        }
        let came_to = let_go(copy);
        let mut h = lock();
        if came_to == LetGo::Kept {
            h.keep(id, seq);
            continue;
        }
        let Some(e) = h.take_if(id, seq) else { continue };
        match came_to {
            LetGo::Gone => {
                out[0] += 1;
                out[1] += e.bytes;
            }
            LetGo::InUse => out[2] += 1,
            _ => out[3] += 1,
        }
    }
    out
}

static HELD: Mutex<Held<Weak<Shadow>>> = Mutex::new(Held::new(Some(&FILTER)));
/// [`Held::waiting`] and [`Held::bytes`] of [`HELD`] as last changed, for the
/// worker's checks and the minute line.
static IDLE_BYTES: AtomicU64 = AtomicU64::new(0);
static HELD_BYTES: AtomicU64 = AtomicU64::new(0);

fn held() -> std::sync::MutexGuard<'static, Held<Weak<Shadow>>> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

/// (Under [`HELD`]'s lock, after a change.)
fn publish<T>(h: &Held<T>) {
    IDLE_BYTES.store(h.waiting, Relaxed);
    HELD_BYTES.store(h.bytes, Relaxed);
}

static QUEUE: Mutex<VecDeque<(u64, u64)>> = Mutex::new(VecDeque::new());
static WAKE: Condvar = Condvar::new();

thread_local! {
    static DRAWING: Cell<bool> = const { Cell::new(false) };
    static CREATED: Cell<bool> = const { Cell::new(false) };
}

#[inline]
pub(crate) fn creating() {
    CREATED.set(true);
}

pub(crate) struct Drawing;

#[inline]
pub(crate) fn drawing() -> Option<Drawing> {
    if !on() {
        return None;
    }
    DRAWING.set(true);
    Some(Drawing)
}

impl Drop for Drawing {
    fn drop(&mut self) {
        DRAWING.set(false);
    }
}

/// Whether a range noted `since` ago with end `noted_end` is handed again
/// when `[address, address + len)` is written.
fn handed_already(noted_end: u64, since_ms: u128, address: u64, len: u64) -> bool {
    noted_end == address.saturating_add(len) && since_ms < u128::from(REHAND_MS)
}

#[inline(never)]
pub(crate) fn written(address: u64, len: u64) {
    if address == 0 || len == 0 {
        return;
    }
    let now = Instant::now();
    {
        let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = noted.get(&address)
            && handed_already(n.end, now.saturating_duration_since(n.first).as_millis(), address, len)
        {
            return;
        }
        if noted.len() >= MOST_NOTED {
            noted.clear();
            add(C::NotedCleared, 1);
        }
        noted.insert(address, Note { end: address.saturating_add(len), first: now, state: State::Queued });
    }
    add(C::Handed, 1);
    add(C::HandedMb, len);
    if mode() != 2 {
        return;
    }
    start_worker();
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if q.len() >= MOST_QUEUED {
        add(C::QueueDrops, 1);
        return;
    }
    q.push_back((address, len));
    drop(q);
    WAKE.notify_one();
}

fn set_state(address: u64, state: State) {
    if let Some(n) = NOTED.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&address) {
        n.state = state;
    }
}

fn start_worker() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let spawned = std::thread::Builder::new().name("cmac-bufahead".into()).spawn(worker);
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "CMAC_BUFFER_AHEAD: worker failed to start");
        }
    });
}

/// Whether memory is short, so that nothing is made ahead (this tree's; the
/// module comment). The card's figures as last looked at: this thread never
/// asks the system for them, nor resets what a look resets.
fn memory_short() -> bool {
    crate::commit::pressed() || crate::cardmem::last_figures().is_some_and(|f| f.used >= f.target())
}

/// Whether one more copy of `len` bytes is over a frame's caps.
fn over_frame_caps(frame_bytes: u64, frame_count: u64, len: u64, cap_mb: u64, cap_n: u64) -> bool {
    frame_bytes.saturating_add(len) > cap_mb << 20 || frame_count >= cap_n
}

/// The worker's priority. More Better's worker is below normal throughout,
/// to stay below the recording threads. Here it is below normal while it
/// waits and sorts, and normal while it makes one copy (this tree's,
/// 2026-12-22): making a copy takes the table's write lock and a maker's
/// turn (`crate::copyslab`), which every recording thread's ask waits for,
/// and this tree runs the processor near 90%; a thread below normal that is
/// put off the processor while it holds them would hold up the frame it is
/// there to spare. The work is the same a recording thread would do at
/// normal priority in the draw.
fn priority(making: bool) {
    // SAFETY: plain call on our own thread.
    unsafe {
        use windows::Win32::System::Threading::*;
        let _ = SetThreadPriority(
            GetCurrentThread(),
            if making { THREAD_PRIORITY_NORMAL } else { THREAD_PRIORITY_BELOW_NORMAL },
        );
    }
}

fn worker() {
    priority(false);
    let mut frame = 0u64;
    let (mut frame_bytes, mut frame_count) = (0u64, 0u64);
    // (sc-streaming-18, `CMAC_AMD_BUFAHEAD_CARRY` on an AMD card: the views a frame's caps
    // refused, made first in a later frame. Empty with the switch off, so the loop is as before.)
    let mut carry = crate::amd_speed::texture_upload::Carry::new();
    loop {
        let carrying = !carry.is_empty();
        let item = {
            let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(item) = q.pop_front() {
                    break Some(item);
                }
                // (With views carried, one short wait, so that a new frame's budget is used.)
                let wait = if carrying { crate::amd_speed::texture_upload::CARRY_WAIT_MS } else { 500 };
                q = WAKE.wait_timeout(q, Duration::from_millis(wait)).map(|r| r.0).unwrap_or_else(|e| e.into_inner().0);
                if carrying {
                    break q.pop_front();
                }
            }
        };
        let now_frame = crate::frame::current();
        if now_frame != frame {
            (frame, frame_bytes, frame_count) = (now_frame, 0, 0);
        }
        if carrying {
            make_carried(&mut carry, now_frame, &mut frame_bytes, &mut frame_count);
        }
        let Some((address, len)) = item else { continue };
        age(now_frame);
        if over_frame_caps(frame_bytes, frame_count, len, frame_mb(), frame_n()) {
            if carried(&mut carry, address, len) {
                continue;
            }
            add(C::SkipFrame, 1);
            set_state(address, State::Skipped);
            continue;
        }
        make_one(address, len, now_frame, &mut frame_bytes, &mut frame_count);
    }
}

/// sc-streaming-18: a view the frame's caps refused, carried to a later frame when
/// `CMAC_AMD_BUFAHEAD_CARRY` is on (AMD cards only) and its note is still the queued one. False
/// (dropped as before) with the switch off, with no such note, or with the carry at its most.
fn carried(carry: &mut crate::amd_speed::texture_upload::Carry, address: u64, len: u64) -> bool {
    use crate::amd_speed::texture_upload as tu;
    if !tu::BUFAHEAD_CARRY.on() {
        return false;
    }
    let first = tu::carry_lock(&NOTED)
        .get(&address)
        .filter(|n| n.state == State::Queued && n.end == address.saturating_add(len))
        .map(|n| n.first);
    let Some(first) = first else { return false };
    if !carry.push(tu::Carried { address, len, first }) {
        tu::carry_count(tu::CarryCount::Full);
        return false;
    }
    tu::carry_count(tu::CarryCount::Carried);
    tu::carry_now(carry.len());
    true
}

/// sc-streaming-18: the carried views, oldest first, in this frame's budget; past it, the oldest
/// is let through once every `LET_THROUGH_MS` when written that long ago. Those written again,
/// made, cleared or too old are dropped.
fn make_carried(carry: &mut crate::amd_speed::texture_upload::Carry, now_frame: u64, frame_bytes: &mut u64, frame_count: &mut u64) {
    use crate::amd_speed::texture_upload as tu;
    while let Some(c) = carry.front() {
        let now = Instant::now();
        let note = tu::carry_lock(&NOTED).get(&c.address).map(|n| (n.end, n.first, n.state == State::Queued));
        if !tu::carried_still_wanted(note, &c, now) {
            carry.pop();
            tu::carry_count(tu::CarryCount::Stale);
            continue;
        }
        age(now_frame);
        if over_frame_caps(*frame_bytes, *frame_count, c.len, frame_mb(), frame_n()) {
            if !carry.may_let_through(now) {
                break;
            }
            tu::carry_count(tu::CarryCount::LetThrough);
        }
        carry.pop();
        tu::carry_count(tu::CarryCount::Made);
        make_one(c.address, c.len, now_frame, frame_bytes, frame_count);
    }
    tu::carry_now(carry.len());
}

/// One view within the frame's caps: the idle cap, the hard total and memory checked, then its
/// copy made (or found made).
fn make_one(address: u64, len: u64, now_frame: u64, frame_bytes: &mut u64, frame_count: &mut u64) {
    {
        if IDLE_BYTES.load(Relaxed) > idle_mb() << 20 {
            add(C::SkipIdle, 1);
            set_state(address, State::Skipped);
            return;
        }
        // The hard total (this tree's): at it, the oldest that no draw came for are given
        // back first, and nothing is made while the count is not under it.
        let total = total_mb() << 20;
        let (full, any_back) = {
            let h = held();
            (h.full(total), !h.back.is_empty())
        };
        if full {
            // (At normal priority while copies are asked back, as while one is made
            // ([`priority`]): `let_go_ahead` takes the windows' lock, which every thread's ask
            // for a window takes. Not touched with none to ask back.)
            if any_back {
                priority(true);
            }
            let [back, bytes, in_use, dead] =
                make_room(&HELD, total, |copy: Weak<Shadow>| copy.upgrade().map_or(LetGo::Dead, crate::shadow::let_go_ahead));
            if any_back {
                priority(false);
            }
            add(C::GivenBack, back);
            add(C::GivenBackBytes, bytes);
            add(C::UsedOther, in_use);
            add(C::AgedGone, dead);
            let h = held();
            publish(&h);
            if h.full(total) {
                drop(h);
                add(C::SkipTotal, 1);
                set_state(address, State::Skipped);
                return;
            }
        }
        if memory_short() {
            add(C::SkipPressure, 1);
            set_state(address, State::Skipped);
            return;
        }
        set_state(address, State::Making);
        let began = Instant::now();
        CREATED.set(false);
        priority(true);
        let copy = crate::shadow::find_ahead(address, len);
        priority(false);
        let made = CREATED.get();
        let ns = began.elapsed().as_nanos() as u64;
        let Some(copy) = copy else {
            add(C::NoCopy, 1);
            set_state(address, State::NoCopy);
            return;
        };
        let id = Arc::as_ptr(&copy) as usize;
        if made {
            // What was made, for the count of what waits unused and its cap: the copy's own
            // bytes (this tree's; More Better counts the written view's). A view of a hundred
            // bytes makes the copy of its whole buffer, or a window of 4 MiB. A frame's caps
            // count the views' bytes, as More Better's.
            let bytes = copy.span().1.max(len);
            add(C::Made, 1);
            add(C::MadeBytes, bytes);
            add(C::MadeNs, ns);
            MADE_LONGEST.fetch_max(ns, Relaxed);
            *frame_bytes = frame_bytes.saturating_add(len);
            *frame_count += 1;
            {
                let mut h = held();
                h.made(id, Arc::downgrade(&copy), bytes, now_frame);
                publish(&h);
            }
            set_state(address, State::Made(id));
        } else {
            add(C::FoundMade, 1);
            add(C::FoundNs, ns);
            set_state(address, State::Found(id));
        }
    }
}

fn age(frame: u64) {
    // The look for gone copies once a frame (and at every 64th call, for a title whose
    // frames do not count); the aging at every call, which walks nothing with none to age.
    static LAST: [AtomicU64; 2] = [AtomicU64::new(u64::MAX), AtomicU64::new(0)];
    let new_frame = LAST[0].swap(frame, Relaxed) != frame;
    let most = if new_frame || LAST[1].fetch_add(1, Relaxed) % 64 == 63 { LOOK_MOST } else { 0 };
    let mut h = held();
    if h.by_id.is_empty() {
        return;
    }
    let [gone, gone_bytes, aged, aged_bytes, aged_gone] = h.age(frame, most, |copy| copy.strong_count() > 0);
    publish(&h);
    drop(h);
    add(C::NeverLetGo, gone);
    add(C::NeverAged, aged);
    add(C::NeverBytes, gone_bytes + aged_bytes);
    add(C::AgedGone, aged_gone);
}

#[inline]
pub(crate) fn fetch_begin() -> Option<Instant> {
    (on() && DRAWING.get()).then(Instant::now)
}

pub(crate) fn fetch_end(began: Option<Instant>, address: u64, len: u64, copy: usize) {
    let Some(began) = began else { return };
    let ns = began.elapsed().as_nanos() as u64;
    // (Only for a copy that may be held: most draws' fetches take no lock here, also late
    // in a session when copies that no draw comes for are held the whole time. [`FILTER`].)
    if copy != 0 && FILTER.may_hold(copy) {
        let mut h = held();
        if h.take(copy).is_some() {
            publish(&h);
            drop(h);
            add(C::Used, 1);
        }
    }
    if ns < 1_000_000 {
        return;
    }
    add(C::SlowFetch, 1);
    add(C::SlowFetchNs, ns);
    let noted = NOTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .range(..=address)
        .next_back()
        .filter(|(_, n)| n.end > address)
        .map(|(&start, n)| (start, n.end, n.first, n.state));
    let Some((start, end, first, state)) = noted else {
        LEAD[0].fetch_add(1, Relaxed);
        add(C::SlowNotHanded, 1);
        return;
    };
    let lead = began.saturating_duration_since(first).as_secs_f64() * 1e3;
    LEAD[lead_bucket(lead)].fetch_add(1, Relaxed);
    if lead >= lead_ms() as f64 {
        add(C::Covered, 1);
    }
    if mode() != 2 {
        return;
    }
    if (start, end) != (address, address.saturating_add(len)) {
        add(C::SlowOtherRange, 1);
        return;
    }
    match state {
        State::Queued | State::Making => add(C::SlowNotFinished, 1),
        State::Skipped => add(C::SlowSkipped, 1),
        State::Made(id) | State::Found(id) if id != copy => {
            add(C::SlowOtherCopy, 1);
            let alive = held().by_id.get(&id).is_some_and(|a| a.copy.strong_count() > 0);
            if alive {
                add(C::OtherCopyAlive, 1);
            }
        }
        _ => {}
    }
}

/// The place in [`LEAD`] of a slow fetch whose range was written `lead` ms
/// before it: under 1, 5, 20, 100 ms, or more (0 is "never handed").
fn lead_bucket(lead: f64) -> usize {
    match lead {
        l if l < 1.0 => 1,
        l if l < 5.0 => 2,
        l if l < 20.0 => 3,
        l if l < 100.0 => 4,
        _ => 5,
    }
}

/// For the session watch's minute line (`crate::madeahead::minute`), all
/// since the start: what was handed, made and used, what waits unused, what
/// was refused and why, and the draws that still waited a millisecond or
/// more for a copy. `None` while off or while nothing was handed.
pub(crate) fn minute() -> Option<String> {
    let c = |c: C| CN[c as usize].load(Relaxed);
    if !on() || c(C::Handed) == 0 {
        return None;
    }
    let mb = |bytes: u64| bytes as f64 / 1048576.0;
    let made = c(C::Made);
    let lead: Vec<u64> = LEAD.iter().map(|l| l.load(Relaxed)).collect();
    let mut line = format!(
        "buffers made ahead (CMAC_BUFFER_AHEAD): handed {} ({:.0} MB); made ahead {made} ({:.0} MB, {:.2} ms each, longest {:.1} ms), \
         {} found made, {} no copy; used by a draw {}, waiting unused now {:.1} MB of {} MB, never used {} aged + {} let go ({:.0} MB); \
         held now and never drawn {:.1} MB of {} MB at most (CMAC_BUFFER_AHEAD_TOTAL_MB), for it {} given back ({:.0} MB), {} found in \
         use, {} gone by themselves; refused: {} frame cap, {} idle cap, {} at the total, {} memory short, {} queue full; draws that \
         waited 1 ms or more for a copy {} ({:.0} ms in all): {} never handed, {} not finished, {} skipped, {} another range, {} another \
         copy; their lead under 1/5/20/100 ms and over: {}/{}/{}/{}/{}",
        c(C::Handed),
        mb(c(C::HandedMb)),
        mb(c(C::MadeBytes)),
        c(C::MadeNs) as f64 / 1e6 / made.max(1) as f64,
        MADE_LONGEST.load(Relaxed) as f64 / 1e6,
        c(C::FoundMade),
        c(C::NoCopy),
        c(C::Used),
        mb(IDLE_BYTES.load(Relaxed)),
        idle_mb(),
        c(C::NeverAged),
        c(C::NeverLetGo),
        mb(c(C::NeverBytes)),
        mb(HELD_BYTES.load(Relaxed)),
        total_mb(),
        c(C::GivenBack),
        mb(c(C::GivenBackBytes)),
        c(C::UsedOther),
        c(C::AgedGone),
        c(C::SkipFrame),
        c(C::SkipIdle),
        c(C::SkipTotal),
        c(C::SkipPressure),
        c(C::QueueDrops),
        c(C::SlowFetch),
        c(C::SlowFetchNs) as f64 / 1e6,
        c(C::SlowNotHanded),
        c(C::SlowNotFinished),
        c(C::SlowSkipped),
        c(C::SlowOtherRange),
        c(C::SlowOtherCopy),
        lead[1],
        lead[2],
        lead[3],
        lead[4],
        lead[5],
    );
    // (sc-streaming-18: the carry's clause and black-box event, only with `CMAC_AMD_BUFAHEAD_CARRY` on.)
    if let Some(carry) = crate::amd_speed::texture_upload::carry_minute() {
        line.push_str("; ");
        line.push_str(&carry);
    }
    Some(line)
}

// More Better's file has no tests; these are this tree's.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_on_and_only_0_or_off_or_report_change_it() {
        assert_eq!(mode_of(None), 2);
        assert_eq!(mode_of(Some("")), 2);
        assert_eq!(mode_of(Some(" 1 ")), 2);
        assert_eq!(mode_of(Some("on")), 2);
        assert_eq!(mode_of(Some("report")), 1);
        assert_eq!(mode_of(Some("0")), 0);
        assert_eq!(mode_of(Some("off")), 0);
        // Anything else is off, as More Better has it.
        assert_eq!(mode_of(Some("2")), 0);
    }

    #[test]
    fn a_frame_takes_32_mb_or_32_copies_at_most() {
        assert!(!over_frame_caps(0, 0, 32 << 20, 32, 32));
        assert!(over_frame_caps(1, 0, 32 << 20, 32, 32));
        assert!(!over_frame_caps(0, 31, 1, 32, 32));
        assert!(over_frame_caps(0, 32, 1, 32, 32));
        assert!(over_frame_caps(u64::MAX, 0, 1, 32, 32), "no overflow");
    }

    #[test]
    fn a_range_is_handed_again_after_two_seconds_or_with_another_length() {
        assert!(handed_already(0x2000, 0, 0x1000, 0x1000));
        assert!(handed_already(0x2000, 1_999, 0x1000, 0x1000));
        assert!(!handed_already(0x2000, 2_000, 0x1000, 0x1000));
        assert!(!handed_already(0x2000, 0, 0x1000, 0x800));
    }

    #[test]
    fn slow_fetches_are_counted_by_their_lead() {
        assert_eq!([0.0, 0.99, 1.0, 4.9, 5.0, 19.0, 20.0, 99.0, 100.0, 1e9].map(lead_bucket), [1, 1, 2, 2, 3, 3, 4, 4, 5, 5]);
    }

    /// What is made ahead and not used leaves the waiting count when it ages
    /// and stays in the total; it leaves both when its copy goes or a draw
    /// uses it.
    #[test]
    fn copies_made_ahead_age_out_of_the_waiting_count_and_stay_in_the_total() {
        let mut h: Held<bool> = Held::new(None);
        h.made(1, true, 4096, 1_000);
        h.made(2, true, 8192, 1_000);
        h.made(3, false, 100, 1_000);
        assert_eq!((h.bytes, h.waiting), (12_388, 12_388));
        // The third's copy is gone: out of both, counted as let go while waiting.
        assert_eq!(h.age(1_000, LOOK_MOST, |alive| *alive), [1, 100, 0, 0, 0]);
        assert_eq!((h.bytes, h.waiting), (12_288, 12_288));
        // Not yet at `AGE_FRAMES`, then past it; aged, they may be asked back.
        assert_eq!(h.age(1_000 + AGE_FRAMES, LOOK_MOST, |alive| *alive), [0; 5]);
        assert!(h.back.is_empty());
        assert_eq!(h.age(1_001 + AGE_FRAMES, LOOK_MOST, |alive| *alive), [0, 0, 2, 12_288, 0]);
        assert_eq!((h.bytes, h.waiting, h.back.len()), (12_288, 0, 2));
        // A draw uses an aged one after all; the other is made again under the same number.
        assert!(h.take(1).is_some_and(|e| e.aged));
        assert_eq!((h.bytes, h.waiting, h.back.len()), (8192, 0, 1));
        h.made(2, true, 16_384, 2_000);
        assert_eq!((h.bytes, h.waiting, h.by_id.len(), h.by_age.len(), h.back.len()), (16_384, 16_384, 1, 1, 0));
        // And it ages in its turn.
        assert_eq!(h.age(2_301, 0, |alive| *alive), [0, 0, 1, 16_384, 0]);
        assert_eq!((h.bytes, h.waiting, h.back.len()), (16_384, 0, 1));
    }

    /// The look for gone copies walks the table a part at each call and
    /// begins again at its end, so that every copy is looked at whatever the
    /// table's size, and no call walks more than its part; with no part asked
    /// for nothing is looked at. The count of copies is bounded beside the
    /// bytes.
    #[test]
    fn gone_copies_are_looked_for_a_part_of_the_table_at_a_time() {
        let mut h: Held<bool> = Held::new(None);
        for id in 1..=10 {
            h.made(id, id % 2 == 0, 1, 0);
        }
        let mut looks = 0;
        let mut look = |h: &mut Held<bool>, most| {
            let before = looks;
            let out = h.age(0, most, |alive| {
                looks += 1;
                *alive
            });
            (out[0], looks - before)
        };
        // Nothing looked at with no part asked for.
        assert_eq!(look(&mut h, 0), (0, 0));
        // Four at a time: 1..=4, 5..=8, 9..=10 (the end), then from the start again.
        assert_eq!(look(&mut h, 4), (2, 4));
        assert_eq!(look(&mut h, 4), (2, 4));
        assert_eq!(look(&mut h, 4), (1, 2));
        assert_eq!(h.by_id.keys().copied().collect::<Vec<_>>(), [2, 4, 6, 8, 10]);
        assert_eq!(look(&mut h, 4), (0, 4));
        assert_eq!(look(&mut h, 4), (0, 1));
        assert_eq!((h.bytes, h.waiting), (5, 5));
        // The count of copies has its own most.
        assert!(!h.full(6) && h.full(5));
        for id in 100..100 + HELD_MOST {
            h.made(id, true, 0, 0);
        }
        assert!(h.full(u64::MAX));
    }

    /// A draw's fetch asks the table only for a copy whose place holds one
    /// ([`Filter`]): the places are counted with the table.
    #[test]
    fn the_filter_counts_with_the_table() {
        static F: Filter = Filter([const { AtomicU32::new(0) }; 1 << 16]);
        let held = |f: &Filter| f.0.iter().map(|n| u64::from(n.load(Relaxed))).sum::<u64>();
        let mut h: Held<bool> = Held::new(Some(&F));
        // (Numbers as copies' addresses are: sixteen bytes apart at least.)
        let id = |i: usize| 0x1_4000_0000 + i * 0x140;
        for i in 0..1_000 {
            h.made(id(i), i % 3 != 0, 64, 0);
            assert!(F.may_hold(id(i)));
        }
        assert_eq!(held(&F), 1_000);
        // Made again under the same number: counted once.
        h.made(id(7), true, 64, 0);
        assert_eq!(held(&F), 1_000);
        // Gone, used and given back all leave it.
        while h.age(0, LOOK_MOST, |alive| *alive)[0] != 0 {}
        assert_eq!(held(&F), h.by_id.len() as u64);
        assert!(h.take(id(1)).is_some() && h.take(id(1)).is_none());
        assert_eq!(held(&F), h.by_id.len() as u64);
        let ids: Vec<usize> = h.by_id.keys().copied().collect();
        for id in ids {
            h.take(id);
        }
        assert_eq!(held(&F), 0);
        assert!((0..1_000).all(|i| !F.may_hold(id(i))));
        // The places spread: a thousand copies fall in nearly a thousand places.
        let places: std::collections::BTreeSet<usize> = (0..1_000).map(|i| Filter::place(id(i))).collect();
        assert!(places.len() > 900, "{} places", places.len());
    }

    /// The oldest that no draw came for go first, a copy that is kept is not
    /// asked twice, and one in use leaves the count without being given back.
    #[test]
    fn at_the_total_the_oldest_never_drawn_copies_are_given_back_first() {
        let held = Mutex::new(Held::<u32>::new(None));
        {
            let mut h = held.lock().unwrap();
            for id in 1..=6u32 {
                h.made(id as usize, id, 100, 0);
            }
            h.age(AGE_FRAMES + 1, LOOK_MOST, |_| true);
            // One made just now: waiting, never asked back.
            h.made(7, 7, 100, AGE_FRAMES + 1);
        }
        // Under the total: nothing is asked.
        assert_eq!(make_room(&held, 701, |_| panic!("asked under the total")), [0; 4]);
        // At it, room for two is wanted: 1 is kept, 2 is in use, 3 and 4 go; 5 and 6 are not asked.
        let mut asked = Vec::new();
        let out = make_room(&held, 500, |id| {
            asked.push(id);
            match id {
                1 => LetGo::Kept,
                2 => LetGo::InUse,
                _ => LetGo::Gone,
            }
        });
        assert_eq!(asked, [1, 2, 3, 4]);
        assert_eq!(out, [2, 200, 1, 0]);
        let h = held.lock().unwrap();
        assert_eq!(h.bytes, 400);
        assert_eq!(h.by_id.keys().copied().collect::<Vec<_>>(), [1, 5, 6, 7]);
        // The kept one is not offered again; the new one is not aged.
        assert_eq!(h.oldest(16).iter().map(|o| o.0).collect::<Vec<_>>(), [5, 6]);
    }

    /// A long run of making ahead with no draw at all, as the worker does it
    /// (nothing made while the count is at the total, the oldest asked back
    /// first), with copies that are kept, in use and gone among them: the
    /// bytes held never pass the total by more than the one copy last made,
    /// the counts stay those of the copies held, and when everything can go
    /// the count comes back under the total.
    #[test]
    fn a_long_run_of_making_ahead_without_drawing_never_passes_the_total() {
        const TOTAL: u64 = 256 << 20;
        const LARGEST: u64 = 16 << 20;
        let held = Mutex::new(Held::<u32>::new(None));
        let mut seed = 0x0123_4567_89ab_cdefu64;
        let mut random = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let (mut made, mut refused, mut back, mut most) = (0u64, 0u64, 0u64, 0u64);
        let mut frame = 0u64;
        for step in 0..200_000u32 {
            frame += random(3);
            // The worker's look at each copy handed to it.
            // (Now and then a copy goes by itself: its buffer was freed, or the sweep took its window.)
            // (Its look for them once in a while, a part of the table at a time, as in play.)
            let part = if step % 3 == 0 { 0 } else { 32 };
            held.lock().unwrap().age(frame, part, |_| random(400) != 0);
            let at_total = held.lock().unwrap().bytes >= TOTAL;
            if at_total {
                let out = make_room(&held, TOTAL, |copy| match copy % 10 {
                    // Copies of registered buffers stay; some windows are in use; some are gone.
                    0..=3 => LetGo::Kept,
                    4 => LetGo::InUse,
                    5 => LetGo::Dead,
                    _ => LetGo::Gone,
                });
                back += out[0];
            }
            let mut h = held.lock().unwrap();
            if h.bytes >= TOTAL {
                refused += 1;
            } else {
                // A window of 4 MiB mostly, else a buffer of 64 KiB to 16 MiB.
                let bytes = if random(4) != 0 { 4 << 20 } else { (1 + random(LARGEST >> 16)) << 16 };
                h.made(step as usize + 1, step, bytes, frame);
                made += 1;
            }
            assert!(h.bytes < TOTAL + LARGEST, "{} MB held at step {step}", h.bytes >> 20);
            most = most.max(h.bytes);
            if step % 251 == 0 {
                assert_eq!(h.by_id.len(), h.by_age.len());
                assert_eq!(h.bytes, h.by_id.values().map(|e| e.bytes).sum::<u64>());
                assert_eq!(h.waiting, h.by_id.values().filter(|e| !e.aged).map(|e| e.bytes).sum::<u64>());
                assert!(h.by_age.iter().all(|(seq, id)| h.by_id.get(id).is_some_and(|e| e.seq == *seq)));
                // They age in the order of making, and what may be asked back is the aged and not kept.
                assert!(h.by_id.values().all(|e| e.aged == (e.seq < h.aged_to)));
                let back: Vec<(u64, usize)> = h.by_age.iter().map(|(&seq, &id)| (seq, id)).filter(|(_, id)| h.by_id[id].aged && !h.by_id[id].kept).collect();
                assert_eq!(h.back.iter().map(|(&seq, &id)| (seq, id)).collect::<Vec<_>>(), back);
            }
        }
        // The total was reached, copies were given back for it, and making went on after.
        assert!(most >= TOTAL && back > 0 && made > 1_000 && refused > 0, "{most} {back} {made} {refused}");
        // With every copy gone, the count is empty again: the look goes on from where it
        // stopped to the table's end, and the next begins at its start.
        for _ in 0..2 {
            held.lock().unwrap().age(frame, usize::MAX, |_| false);
        }
        let h = held.lock().unwrap();
        assert_eq!((h.bytes, h.waiting, h.by_id.len(), h.by_age.len(), h.back.len()), (0, 0, 0, 0, 0));
    }

    /// sc-streaming-18 off (another card, or `CMAC_AMD_BUFAHEAD_CARRY` not set): a view the frame's
    /// caps refuse is not carried, even with its note queued, so the worker drops it as before
    /// (`C::SkipFrame`, `State::Skipped`) and its loop never takes the short wait.
    #[test]
    fn with_the_carry_off_a_refused_view_is_dropped_as_before() {
        let address = 0x7f00_1234_0000u64;
        NOTED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(address, Note { end: address + 0x100, first: Instant::now(), state: State::Queued });
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                let mut carry = crate::amd_speed::texture_upload::Carry::new();
                assert!(!carried(&mut carry, address, 0x100));
                assert!(carry.is_empty());
            });
        }
        NOTED.lock().unwrap_or_else(|e| e.into_inner()).remove(&address);
    }
}
