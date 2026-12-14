//! Command allocators and command lists.
//!
//! The title's inlined code writes packets into a list only while its put
//! pointer is below a limit, and calls the list's method otherwise. Our
//! lists keep the pointer and every limit at zero, so every command reaches
//! the table as a call.
//!
//! Each list records onto a host command list as its methods are called
//! (decision 0007); draw state lives in `crate::draw`. Methods not
//! written yet log once with their caller, so a run lists what to do next.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::mem::offset_of;

use crate::object::{
    self, ALLOCATOR, E_INVALIDARG, HRESULT, Iid, LIST, Object, S_OK, Table, This, guid,
};
use crate::queue::Written;
use crate::resource::PAGEABLE_IIDS;

#[cfg(windows)]
pub(crate) mod thin;
/// One title list translated on several threads: stage 0, its check
/// (`MUD_THIN_SPLIT=verify`).
#[cfg(windows)]
pub(crate) mod split;
pub(crate) mod groups;
pub(crate) mod syncs;

const ALLOCATOR_IIDS: [Iid; 4] = [
    guid(
        0x6102dee4,
        0xaf59,
        0x4b09,
        [0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0, 0x9b, 0x24],
    ),
    PAGEABLE_IIDS[0],
    PAGEABLE_IIDS[1],
    PAGEABLE_IIDS[2],
];

/// The list interfaces up to `ID3D12GraphicsCommandList6` (the table has
/// all their slots): those whose ids are the same as on PC, the console's
/// own List5 and List6 (the title asks for List6), then the
/// device child's.
const LIST_IIDS: [Iid; 10] = [
    guid(
        0x7116d91c,
        0xe7e4,
        0x47ce,
        [0xb8, 0xc6, 0xec, 0x81, 0x68, 0xf4, 0x37, 0xe5],
    ),
    guid(
        0x5b160d0f,
        0xac1b,
        0x4185,
        [0x8b, 0xa8, 0xb3, 0xae, 0x42, 0xa5, 0xa4, 0x55],
    ),
    guid(
        0x553103fb,
        0x1fe7,
        0x4557,
        [0xbb, 0x38, 0x94, 0x6d, 0x7d, 0x0e, 0x7c, 0xa7],
    ),
    guid(
        0x38c3e585,
        0xff17,
        0x412c,
        [0x91, 0x50, 0x4f, 0xc6, 0xf9, 0xd7, 0x2a, 0x28],
    ),
    guid(
        0x6fda83a7,
        0xb84c,
        0x4e38,
        [0x9a, 0xc8, 0xc7, 0xbd, 0x22, 0x01, 0x6b, 0x3d],
    ),
    guid(
        0x8754318e,
        0xd3a9,
        0x4541,
        [0x98, 0xcf, 0x64, 0x5b, 0x50, 0xdc, 0x48, 0x74],
    ),
    guid(
        0x55050859,
        0x4024,
        0x474c,
        [0x98, 0xcf, 0x64, 0x5b, 0x51, 0xdc, 0x48, 0x74],
    ),
    guid(
        0xc3827890,
        0x4024,
        0x474c,
        [0x98, 0xcf, 0x64, 0x5b, 0x51, 0xdc, 0x48, 0x74],
    ),
    PAGEABLE_IIDS[1],
    PAGEABLE_IIDS[2],
];

#[repr(C)]
struct Allocator {
    object: Object,
    kind: u32,
}

/// The layout the title's inlined code reads.
#[repr(C)]
struct List {
    object: Object,
    kind: u32,
    /// The put pointer, then the plain, draw, API and unbiased API limits:
    /// all zero, so every inline check fails.
    put: [u64; 5],
    reserved: [u32; 64],
    /// State the inline code keeps for building packets; unused by us.
    graphics_root_headers: [u32; 128],
    compute_root_headers: [u32; 128],
    pipeline_shadow: [u32; 8],
    /// Newer titles' lists are larger: the title's state flush
    /// (title+0x32786) copies a pipeline's 32 bytes to +0x544..+0x564 and
    /// tests +0x548, so its layout runs past 0x560. Its size is unknown;
    /// this keeps our fields clear of whatever the title writes there.
    newer: [u32; 256],
    /// Ours, after the console layout: memory handed out by
    /// [`allocate_upload`], kept until the list is reset; the host list the
    /// calls record into (decision 0007), and the draw state the title set.
    uploads: std::sync::Mutex<Vec<Upload>>,
    #[cfg(windows)]
    host: Option<crate::host::HostList>,
    #[cfg(windows)]
    state: std::sync::Mutex<crate::draw::State>,
    /// The parts of the recording before `host`, in order, each closed: the
    /// list is cut at its waits for memory values ([`cut`]).
    #[cfg(windows)]
    earlier: Vec<Part>,
    /// The waits recorded before the first work of `host`: the queue stands
    /// at them before it runs `host`.
    #[cfg(windows)]
    gate: Vec<ValueWait>,
    /// With `MUD_THIN=1`, of a list the title has: what it wrote down
    /// ([`thin`]; then there is no `host`).
    #[cfg(windows)]
    thin: thin::Front,
}

/// One part of a title list cut at its waits: the waits the queue stands
/// at, then the host list that runs once they are met.
#[cfg(windows)]
struct Part {
    waits: Vec<ValueWait>,
    host: crate::host::HostList,
}
const _: () = assert!(offset_of!(List, put) == 0x18);
const _: () = assert!(offset_of!(List, pipeline_shadow) + 32 == 0x560);

/// Runs `f` with the host list and draw state of a title list, if there
/// is a host GPU.
#[cfg(windows)]
pub(crate) fn with_state(this: This, f: impl FnOnce(&crate::host::HostList, &mut crate::draw::State)) {
    with_state_of(this, true, f);
}

/// [`with_state`]; `open`: a reset put off is done first
/// (`crate::host::HostList::ensure_open`), as for anything recorded.
#[cfg(windows)]
fn with_state_of(this: This, open: bool, f: impl FnOnce(&crate::host::HostList, &mut crate::draw::State)) {
    let Some(list) = (if open { host_list(this) } else { host_list_unopened(this) }) else { return };
    #[cfg(feature = "diagnostics")]
    let started = std::time::Instant::now();
    // SAFETY: the title passes one of our lists.
    let state = unsafe { &(*this.cast::<List>()).state };
    f(list, &mut state.lock().unwrap_or_else(|e| e.into_inner()));
    #[cfg(feature = "diagnostics")]
    crate::copystat::recorded(started);
}

/// `MUD_THIN_SPLIT` stage 1 ([`thin`]): list `this`, of ours, begins a
/// segment of a title list split where the title had set `title`: it is reset
/// with the pipeline bound there, as at the title's reset, takes on the
/// rest ([`crate::draw::State::adopt`]) and puts what goes straight onto a
/// host list on its own ([`crate::draw::State::replay`]), as after a cut at a
/// wait. Its render targets follow in its stream.
#[cfg(windows)]
pub(crate) fn begin_segment(this: This, title: &crate::draw::title::TitleState) {
    // (Only whether there is an allocator is looked at, as in `thin`.)
    let allocator: This = std::ptr::NonNull::<u64>::dangling().as_ptr().cast_const().cast();
    let _ = reset(this, allocator, title.pipeline());
    with_state(this, |host, state| {
        state.adopt(title);
        state.replay(host);
    });
}

/// What the title has set in list `this` (`MUD_THIN_SPLIT`'s check,
/// [`split`]); none without a host list. Its host list is not opened.
#[cfg(windows)]
pub(crate) fn title_of(this: This) -> Option<crate::draw::title::TitleState> {
    let mut title = None;
    with_state_of(this, false, |_, state| title = Some(state.title()));
    title
}

/// The submission of `lists` has run: each gives its descriptor tables'
/// slots back ([`crate::draw::State::tables_done`]). A list cut at waits
/// keeps them: its state goes with its last part.
#[cfg(windows)]
pub(crate) fn tables_done(lists: &[This]) {
    for &this in lists {
        if this.is_null() {
            continue;
        }
        // SAFETY: the title passes our lists.
        let list = unsafe { &*this.cast::<List>() };
        if list.earlier.is_empty() {
            list.state.lock().unwrap_or_else(|e| e.into_inner()).tables_done();
        }
    }
}

/// The host list behind a title list, if there is a host GPU.
#[cfg(windows)]
pub(crate) fn host_list<'a>(this: This) -> Option<&'a crate::host::HostList> {
    let host = host_list_unopened(this)?;
    // (A reset the title put off is done now, `MUD_ALLOCATOR_POOL`.)
    host.ensure_open();
    Some(host)
}

/// [`host_list`] as it is: a reset put off stays put off.
#[cfg(windows)]
fn host_list_unopened<'a>(this: This) -> Option<&'a crate::host::HostList> {
    if this.is_null() {
        return None;
    }
    // SAFETY: the title passes one of our lists.
    unsafe { (*this.cast::<List>()).host.as_ref() }
}

/// The host side of a submitted list, taken from it: a queue that waits
/// for a fence runs it later, and the title may reset the list meanwhile.
/// With it go the upload memory and the dynamic descriptor slots its
/// commands name, kept until it has run.
///
/// (Behind a pointer: it is kilobytes, and goes from one vector to the next
/// on its way through the line of submissions, each grown as it came. The
/// growing was a fifth of what the submitting thread spent in the heap.)
#[cfg(windows)]
pub(crate) struct Detached(Box<Taken>);

#[cfg(windows)]
struct Taken {
    host: crate::host::HostList,
    _uploads: Vec<Upload>,
    _state: crate::draw::State,
}

#[cfg(windows)]
impl Detached {
    pub(crate) fn host(&self) -> &crate::host::HostList {
        &self.0.host
    }

    /// Releases this list's dynamic descriptor slots once its GPU submission
    /// has completed, without waiting for the full `bury_lag` (64 submissions)
    /// allocator delay: preventing dynamic slot exhaustion at ~10k draws/frame.
    pub(crate) fn release_tables(&mut self) {
        self.0._state.tables_done();
        // (`MUD_MEMO_AT_LANDING`: its map of table entries gone through too.)
        if memo_at_landing() {
            self.0._state.memo_done();
        }
        // (Its allocator too, with `MUD_ALLOCATOR_POOL`: it has run.)
        self.0.host.landed();
    }
}

/// A host list that has run and waits to be used again, and the bytes of
/// upload memory it keeps.
#[cfg(windows)]
struct Idle(crate::host::HostList, u64);

// SAFETY: D3D12 objects are free-threaded, and an idle list is touched by
// nobody until it is taken out again.
#[cfg(windows)]
unsafe impl Send for Idle {}

/// Host lists that have run, reset and ready to record: the host side of
/// a list a queue held, or of a part of a list cut at a wait, is taken
/// from the title's list at its submission, and the title's list needs
/// another. Each was made new and thrown away after its run: a hundred a
/// frame in gameplay, each two command allocators and two lists, and for
/// four in ten a budget and an argument buffer (run 61: "104 host lists
/// made 21.2 ms" a frame, and the graphics kernel's time to free them).
#[cfg(windows)]
static IDLE: std::sync::Mutex<(Vec<Idle>, u64)> = std::sync::Mutex::new((Vec::new(), 0));

/// [`IDLE`] for compute lists (`MUD_COMPUTE_QUEUE`), kept apart: a list
/// records only into a host list of its own type.
#[cfg(windows)]
static IDLE_COMPUTE: std::sync::Mutex<(Vec<Idle>, u64)> = std::sync::Mutex::new((Vec::new(), 0));

/// For the line of RAM by owner (`crate::ram`): host lists idle (drawing,
/// compute), each with its allocator.
#[cfg(windows)]
pub(crate) fn idle_counts() -> [u64; 2] {
    [&IDLE, &IDLE_COMPUTE].map(|idle| idle.lock().unwrap_or_else(|e| e.into_inner()).0.len() as u64)
}

/// The idle host lists of type `kind`.
#[cfg(windows)]
fn idle_of(kind: crate::host::cq::Kind) -> &'static std::sync::Mutex<(Vec<Idle>, u64)> {
    if kind == crate::host::cq::DRAWING { &IDLE } else { &IDLE_COMPUTE }
}

/// The most host lists kept idle (128 were too few: flights land several at
/// a time, so lists were thrown away and others made in the same frame, with
/// their preludes and buffers, 12 % of the submitting thread in the opening,
/// profile cpu-1), and the most upload memory they may keep
/// between them (a list keeps scratch chunks over a reset only while lists
/// do not share them, `MUD_SCRATCH_POOL=0`).
#[cfg(windows)]
const IDLE_MOST: (usize, u64) = (512, 256 << 20);

/// Whether host lists that have run are used again (on by default;
/// `MUD_LIST_POOL=0`: each is made new and thrown away, as before).
#[cfg(windows)]
fn pools() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_LIST_POOL").is_none_or(|v| v != "0"))
}

/// A host list of type `kind` open for recording: one that has run, as a
/// title's list is after its reset, or a new one.
#[cfg(windows)]
fn fresh_list(kind: crate::host::cq::Kind) -> Option<crate::host::HostList> {
    let idle = {
        let mut idle = idle_of(kind).lock().unwrap_or_else(|e| e.into_inner());
        let taken = idle.0.pop();
        if let Some(Idle(_, bytes)) = &taken {
            idle.1 -= bytes;
        }
        taken
    };
    match idle {
        Some(Idle(list, _)) => {
            // (`MUD_IDLE_LAZY`: kept without an allocator; one now.)
            list.ensure_open();
            Some(list)
        }
        None => crate::host::host().and_then(|h| crate::host::cq::making_as(kind, || h.new_list()).ok()),
    }
}

/// Whether a list's map of the table entries its draws went through goes
/// when its flight lands (`MUD_MEMO_AT_LANDING`: on by default since
/// 2026-12-10; `0`: at its reset after the bury lag, 64 flights, as before):
/// such a map holds up to 1.9 MB (`crate::draw` `EntriesReady`), and in M8
/// (2026-12-10) 1,956 lists waited out that lag; the process heap held 3,102
/// MB. In the user's drives with host ray tracing on (Test 4 without it,
/// play-1796880311; Test 5 with it and three more, play-1796882112) the
/// heaps and the rest nothing names went from 25,822 to 24,045 MB and the
/// working set from 22.8 to 19.6 GB.
#[cfg(windows)]
fn memo_at_landing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_MEMO_AT_LANDING").is_none_or(|v| v != "0"))
}

/// Whether host lists that have run wait for their next use without an
/// allocator (`MUD_IDLE_LAZY`: on by default since 2026-12-10; `0`: off; with
/// `MUD_ALLOCATOR_POOL`): reset as the title's reset is
/// ([`crate::host::HostList::reset_lazily`]) and opened on one from the pool
/// when taken ([`fresh_list`]). In M8 (2026-12-10) 243 lists waited ready to
/// record, each holding an allocator (at least 1 MB of the PC's memory the
/// card reads). In the user's drives (Test 4 without it, play-1796880311;
/// Test 5 with it, play-1796882112) the allocators went from 1,017 to 787,
/// and those made new from 262,214 to 5,756 (the idle lists no longer held
/// the pool's).
#[cfg(windows)]
fn idle_lazy() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_IDLE_LAZY").is_none_or(|v| v != "0"))
}

/// Whether the title's reset leaves a list given back and untouched since
/// as it is (`MUD_LIST_REUSE=1`; off unless set since the 2026-12-06
/// evening merge, plan rule 1: on by default only after an A/B on an AMD
/// and an NVIDIA card; `crate::host::HostList::reset_again`).
/// A host list given back is reset then (below), and the title's reset of the
/// list it is handed reset it again: what it keeps cleared twice and the
/// list closed and opened twice.
#[cfg(windows)]
pub(crate) fn reuse() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
        let on = std::env::var_os("MUD_LIST_REUSE").is_none_or(|v| v != "0");
        if on {
            tracing::info!("host lists given back are not reset again at the title's reset (MUD_LIST_REUSE)");
        }
        on
    })
}

/// Title resets that left their host list as it was ([`reuse`]).
#[cfg(windows)]
static REUSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The host sides of lists whose submission has run (submissions are
/// waited for; `ran` names the ones it ran, by their place in `lists`):
/// what they held is let go, as before, and the host lists are reset and
/// kept for [`fresh_list`].
#[cfg(windows)]
pub(crate) fn recycle(lists: Vec<Detached>, ran: &[usize]) {
    recycle_as(lists, ran, false);
}

/// `MUD_LAND_EARLY=1` (off by default; read once): the host lists of a
/// landed flight are reset and kept for reuse (or let go past the idle
/// pool's cap) [`EARLY_FLIGHTS`] flights after it landed, not after the bury
/// lag (64 flights: `crate::host`'s `bury_lag`), and the descriptor slots
/// and upload memory their commands named wait out that lag as anything let
/// go does (`crate::host::retire`).
///
/// Why: with the allocators and the scratch memory given back at the landing
/// (`MUD_ALLOCATOR_POOL`, `MUD_SCRATCH_AT_LANDING`) the lists waiting out the
/// lag hold no command memory of their own, but each is a host list alive (a
/// D3D12 list, its prelude's place, its budgets and stamps): in drive C of
/// 2026-12-11 (play-1797030984) 1,637 to 1,797 of 2,888 to 3,017 host lists
/// alive waited so, and new ones were made for the title's next lists
/// meanwhile. What the card ran is done when its flight lands; what the
/// lists' commands named keeps the lag.
#[cfg(windows)]
pub(crate) fn land_early() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("MUD_LAND_EARLY").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!(
                "host lists of landed flights reset and kept for reuse two flights after their landing, what their commands named                  kept for the bury lag (MUD_LAND_EARLY)"
            );
        }
        on
    })
}

/// How many flights after its landing a flight's host lists are reset with
/// [`land_early`].
#[cfg(windows)]
pub(crate) const EARLY_FLIGHTS: usize = 2;

/// [`recycle`] of lists that landed [`EARLY_FLIGHTS`] flights ago
/// ([`land_early`]): what their commands named waits out the bury lag.
#[cfg(windows)]
pub(crate) fn recycle_early(lists: Vec<Detached>, ran: &[usize]) {
    recycle_as(lists, ran, true);
}

/// [`recycle`]; `early`: the descriptor slots and upload memory the lists'
/// commands named are retired (`crate::host::retire`), not dropped now.
#[cfg(windows)]
fn recycle_as(lists: Vec<Detached>, ran: &[usize], early: bool) {
    if !pools() {
        if early {
            crate::host::retire(lists);
        }
        return;
    }
    for (i, Detached(taken)) in lists.into_iter().enumerate() {
        let Taken { host, _uploads, _state } = *taken;
        // The descriptor slots and the upload memory its commands named.
        if early {
            crate::host::retire((_state, _uploads));
        } else {
            drop(_state);
            drop(_uploads);
        }
        let pool = idle_of(host.kind());
        if !ran.contains(&i) || pool.lock().unwrap_or_else(|e| e.into_inner()).0.len() >= IDLE_MOST.0 {
            continue;
        }
        // As the title's reset does: what the list kept for its commands
        // goes, its allocators stay (`MUD_IDLE_LAZY`: its allocator goes
        // back until it is taken).
        if idle_lazy() {
            host.reset_lazily();
        } else {
            host.reset();
            host.recycled();
        }
        host.set_phase(crate::host::ListPhase::Idle);
        let bytes = host.scratch_kept();
        let mut idle = pool.lock().unwrap_or_else(|e| e.into_inner());
        if idle.0.len() < IDLE_MOST.0 && idle.1 + bytes <= IDLE_MOST.1 {
            idle.0.push(Idle(host, bytes));
            idle.1 += bytes;
        }
    }
}

/// A wait for a memory value recorded into list `this`, with waits cut
/// into lists (`crate::queue::cuts`). On the console the queue runs the
/// list up to the wait, stands there until the value is in memory, and
/// runs on; the list's bottom-of-pipe writes before the wait are done by
/// then, and other queues may be waiting for exactly those. So the
/// recording is cut here: the host list so far is closed and kept as a
/// part of its own ([`Part`]), the title's calls record into a new host
/// list from here on, and the wait stands before that one. A submission
/// then gives the queue the parts in order ([`detach_parts`]).
///
/// A wait before any work (the first call after a reset, or a wait right
/// after another) cuts nothing: it joins the waits before the current
/// host list.
/// shortcut: a bottom-of-pipe write is done when its part has run, not at
/// its place in the part: a queue waiting for it starts later than on the
/// console, never earlier, and nothing can wait for itself that way (a
/// part has no wait after its first work).
#[cfg(windows)]
fn cut(this: This, wait: ValueWait) {
    if this.is_null() {
        return;
    }
    // SAFETY: the title passes one of our lists; a list is recorded by one
    // thread at a time and is not submitted while it records.
    let list = unsafe { &mut *this.cast_mut().cast::<List>() };
    let Some(current) = list.host.as_ref() else {
        return;
    };
    if current.untouched() {
        list.gate.push(wait);
        return;
    }
    // (Of the list's type, but a drawing list behind a compute list that
    // touched a depth texture: `drawing_next`.)
    let to_drawing = current.compute() && crate::host::cq::marked(current, false);
    let Some(fresh) = fresh_list(if to_drawing { crate::host::cq::DRAWING } else { current.kind() }) else {
        // shortcut: without a new host list the wait stands before the part
        // it was recorded in.
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!("no host list for the part after a wait: the wait moves to the part's start"));
        list.gate.push(wait);
        return;
    };
    if to_drawing {
        current.hand_twins(&fresh);
        crate::host::cq::split();
    }
    current.close();
    static CUTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if CUTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 4 {
        tracing::info!(parts = list.earlier.len() + 2, "a list is cut at a wait for a memory value");
    }
    if let Some(done) = list.host.replace(fresh) {
        let waits = std::mem::replace(&mut list.gate, vec![wait]);
        done.set_phase(crate::host::ListPhase::Closed);
        list.earlier.push(Part { waits, host: done });
    }
    // What the title set so far, on the new host list.
    if let Some(host) = list.host.as_ref() {
        list.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replay(host);
    }
}

/// Whether list `this` recorded a wait for a memory value (with waits cut
/// into lists).
#[cfg(windows)]
pub(crate) fn cut_list(this: This) -> bool {
    if this.is_null() {
        return false;
    }
    // SAFETY: one of our lists, closed and submitted: nothing records
    // into it.
    let list = unsafe { &*this.cast::<List>() };
    !list.earlier.is_empty() || !list.gate.is_empty()
}

/// Visits every closed [`crate::host::HostList`] of `lists` in submission
/// order without detaching them, pairing each with its part index (`0` for the
/// front part before any internal memory-value wait, `>= 1` for parts behind a
/// wait). Used by R2 submission-time planning (`crate::host::prep`).
#[cfg(windows)]
pub(crate) fn for_each_host_part(lists: &[This], mut f: impl FnMut(&crate::host::HostList, usize)) {
    let mut part = 0usize;
    let mut seen: Vec<This> = Vec::with_capacity(lists.len());
    for &this in lists {
        if this.is_null() || seen.contains(&this) {
            continue;
        }
        seen.push(this);
        // SAFETY: one of our lists, closed and translated (`Recording::done`),
        // not yet detached (`SubmissionPrep::before_unfold` serializes detach).
        let list = unsafe { &*this.cast::<List>() };
        for earlier in &list.earlier {
            if !earlier.waits.is_empty() {
                part += 1;
            }
            f(&earlier.host, part);
        }
        if !list.gate.is_empty() {
            part += 1;
        }
        if let Some(host) = &list.host {
            f(host, part);
        }
    }
}

/// Host lists that began behind a wait for a memory value ([`detach_parts`])
/// since the card's costs last took them (`crate::host::costs`).
static BEHIND_WAITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// [`BEHIND_WAITS`], emptied.
pub(crate) fn behind_waits_taken() -> u64 {
    BEHIND_WAITS.swap(0, std::sync::atomic::Ordering::Relaxed)
}

/// What a queue is given for submitted lists that were cut at their waits:
/// the waits it stands at, the host lists it runs once they are met, and
/// the order those run in.
#[cfg(windows)]
pub(crate) type Parts = Vec<(Vec<ValueWait>, Vec<Detached>, Vec<usize>)>;

/// Takes the host sides of the submitted `lists`, part by part ([`cut`]),
/// and leaves each list a new, closed host list for its next reset, as
/// [`detach`] does. What comes back is in the order the queue runs it: a
/// new entry starts at every part that has waits; host lists without
/// waits join the entry before them. The list's upload memory and draw
/// state (its dynamic descriptor slots) go with its last part, which runs
/// last.
/// shortcut: a list the submission names a second time runs again only if
/// it has one part and that part is in the entry being filled; otherwise
/// the second naming is dropped (logged once).
#[cfg(windows)]
pub(crate) fn detach_parts(lists: &[This]) -> Parts {
    let mut parts: Parts = vec![(Vec::new(), Vec::new(), Vec::new())];
    // The lists taken: where its one host list is (entry, place), or none
    // for a list of several parts.
    let mut seen: Vec<(This, Option<(usize, usize)>)> = Vec::new();
    for &this in lists {
        if this.is_null() {
            continue;
        }
        if let Some(&(_, at)) = seen.iter().find(|(t, _)| *t == this) {
            match at {
                Some((entry, place)) if entry + 1 == parts.len() => parts[entry].2.push(place),
                _ => {
                    static ONCE: std::sync::Once = std::sync::Once::new();
                    ONCE.call_once(|| {
                        tracing::warn!("a list named twice by a submission that waits for memory values runs once")
                    });
                }
            }
            continue;
        }
        // SAFETY: one of our lists, closed and submitted: nothing records
        // into it until the title resets it.
        let list = unsafe { &mut *this.cast_mut().cast::<List>() };
        if nothing_since(list) {
            continue;
        }
        let Some(fresh) = fresh_list(next_kind(this, list)) else {
            continue;
        };
        // A new host list is open; the title's next call on its list is a
        // reset, which wants it closed.
        hand_over(&fresh);
        let Some(host) = list.host.replace(fresh) else {
            continue;
        };
        host.set_phase(crate::host::ListPhase::Sent);
        let earlier = std::mem::take(&mut list.earlier);
        for part in &earlier {
            part.host.set_phase(crate::host::ListPhase::Sent);
        }
        let gate = std::mem::take(&mut list.gate);
        let uploads = std::mem::take(&mut *list.uploads.lock().unwrap_or_else(|e| e.into_inner()));
        let state = std::mem::take(&mut *list.state.lock().unwrap_or_else(|e| e.into_inner()));
        let single = earlier.is_empty() && gate.is_empty();
        let mut pieces: Vec<(Vec<ValueWait>, Detached)> = earlier
            .into_iter()
            .map(|part| {
                (
                    part.waits,
                    Detached(Box::new(Taken {
                        host: part.host,
                        _uploads: Vec::new(),
                        _state: Default::default(),
                    })),
                )
            })
            .collect();
        pieces.push((
            gate,
            Detached(Box::new(Taken {
                host,
                _uploads: uploads,
                _state: state,
            })),
        ));
        let mut last = None;
        for (waits, detached) in pieces {
            if !waits.is_empty() {
                BEHIND_WAITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                parts.push((waits, Vec::new(), Vec::new()));
            }
            let entry = parts.len() - 1;
            let (_, taken, order) = &mut parts[entry];
            let place = taken.len();
            order.push(place);
            taken.push(detached);
            last = Some((entry, place));
        }
        seen.push((this, if single { last } else { None }));
    }
    // (The first entry is empty if the first list begins with a wait.)
    parts.retain(|(_, taken, _)| !taken.is_empty());
    parts
}

/// The type of host list submitted title list `list` (`this`) records into
/// next: by its trial (`crate::host::cq::next_type`), its host lists so far
/// (all its parts) clean if none touched a depth texture.
#[cfg(windows)]
fn next_kind(this: This, list: &List) -> crate::host::cq::Kind {
    if crate::host::cq::stage() == 0 {
        return crate::host::cq::DRAWING;
    }
    let mut clean = true;
    for host in list.earlier.iter().map(|p| &p.host).chain(list.host.as_ref()) {
        // (Every mark taken, the list's last ones too.)
        clean &= !crate::host::cq::marked(host, true);
    }
    crate::host::cq::next_type(crate::host::cq::title_of(this as usize), list.kind, clean)
}

/// With `MUD_COMPUTE_QUEUE`: thin list back list `back` (closed, its host
/// list unused) is given to a recording of title list `title`: it is
/// noted as that list's, and its host list is made one of the type that
/// list records into if it is not.
#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
fn fit_back(back: This, title: usize) {
    if crate::host::cq::stage() == 0 {
        return;
    }
    crate::host::cq::assign(back as usize, title);
    // SAFETY: a list of ours nobody uses.
    let list = unsafe { &mut *back.cast_mut().cast::<List>() };
    let want = crate::host::cq::wanted(title, list.kind);
    if list.host.as_ref().is_none_or(|host| host.kind() == want) {
        return;
    }
    let Some(fresh) = fresh_list(want) else {
        return;
    };
    // (Closed, as a back list's is; the one it had never ran since its
    // reset, and goes.)
    fresh.close();
    list.host = Some(fresh);
}

/// With `MUD_COMPUTE_QUEUE`, before the title's dispatch, copy or close on
/// list `this`: a copy of a depth texture (`depth`) marks the list; a
/// compute list that is marked (it touched a depth texture) is cut here,
/// and the title's calls go on in a drawing list that runs right behind it
/// and takes on its twins (`crate::host::HostList::hand_twins`), as at a
/// wait with nothing to wait for. Not inside a call that holds the host
/// list.
#[cfg(windows)]
fn drawing_next(this: This, depth: &[This]) {
    if crate::host::cq::stage() == 0 || this.is_null() {
        return;
    }
    // SAFETY: the title passes one of our lists; a list is recorded by one
    // thread at a time and is not submitted while it records; no reference
    // to its host list is held here.
    let list = unsafe { &mut *this.cast_mut().cast::<List>() };
    let Some(current) = list.host.as_ref() else {
        return;
    };
    if depth.iter().any(|&r| !r.is_null() && crate::host::cq::is_depth(r)) {
        crate::host::cq::mark(current);
    }
    if !current.compute() || !crate::host::cq::marked(current, false) {
        return;
    }
    let Some(fresh) = fresh_list(crate::host::cq::DRAWING) else {
        return;
    };
    current.hand_twins(&fresh);
    current.close();
    crate::host::cq::split();
    if let Some(done) = list.host.replace(fresh) {
        let waits = std::mem::take(&mut list.gate);
        done.set_phase(crate::host::ListPhase::Closed);
        list.earlier.push(Part { waits, host: done });
    }
    if let Some(host) = list.host.as_ref() {
        list.state.lock().unwrap_or_else(|e| e.into_inner()).replay(host);
    }
}

/// Whether the host list title list `list` holds was handed it at its last
/// submission and recorded nothing since (no reset): with
/// `MUD_ALLOCATOR_POOL` it gave its allocator back
/// (`crate::host::cmdpool`), and its submission again runs nothing, as the
/// empty list it held would have done.
#[cfg(windows)]
fn nothing_since(list: &List) -> bool {
    list.host.as_ref().is_some_and(|h| !h.has_allocator()) && list.earlier.is_empty()
}

/// A host list handed to a title list at its submission: closed, and with
/// `MUD_ALLOCATOR_POOL` its allocator given back until the title's next
/// reset (it has run nothing and is not sent before that reset).
#[cfg(windows)]
fn hand_over(fresh: &crate::host::HostList) {
    fresh.close();
    fresh.give_allocator();
    fresh.set_phase(crate::host::ListPhase::Handed);
}

/// `MUD_HAND_LAZY=1` (off by default; `MUD_AB` can pick it; 2026-12-11):
/// an idle host list handed to a title list at its submission ([`detach`])
/// that waits closed and without an allocator, its reset put off
/// (`MUD_IDLE_LAZY`, [`crate::host::HostList::opening_put_off`]), is handed
/// as it is, which is what [`hand_over`] leaves: closed, no allocator. Not
/// opened on an allocator from the pool only to be closed at once and the
/// allocator given back. The title's next call on its list is its reset,
/// which puts the opening off again ([`crate::host::HostList::reset_lazily`])
/// until the first use, as before. In a walk of 2026-12-11
/// (play-1796966342) the unfolding of translated submissions, which makes
/// these hand-overs for some 200 lists a frame, took the line's thread
/// 1.4-2.0 ms a frame. A list that is open, or new, is handed over as
/// before. Not on by default: in an A/B walk (play-1796967556) and an A/B
/// standing (play-1796968404) of 2026-12-11 the choosing fell by 0.85-1.0
/// ms in every phase on, but the line's work as a whole did not follow
/// (+1.17 and -0.16 ms): in some phases on the rest of it rose, for no
/// cause found.
#[cfg(windows)]
pub(crate) fn hand_lazily() -> bool {
    static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit("MUD_HAND_LAZY") {
        Some(bit) => Err(bit),
        None => Ok(crate::switch::on("MUD_HAND_LAZY")),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// Host lists handed over ([`detach`]) since the last line: as they waited
/// ([`hand_lazily`]), and opened and closed to be handed.
#[cfg(windows)]
pub(crate) static HANDED: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// A host list of `kind` to hand to a title list at its submission: an idle
/// one as it waits if it waits closed and its opening put off, and
/// [`hand_lazily`] is on (`true`); else one opened (an idle one, or new),
/// which [`hand_over`] closes (`false`).
#[cfg(windows)]
fn list_to_hand(kind: crate::host::cq::Kind) -> Option<(crate::host::HostList, bool)> {
    if !hand_lazily() {
        return fresh_list(kind).map(|list| (list, false));
    }
    let idle = {
        let mut idle = idle_of(kind).lock().unwrap_or_else(|e| e.into_inner());
        let taken = idle.0.pop();
        if let Some(Idle(_, bytes)) = &taken {
            idle.1 -= bytes;
        }
        taken
    };
    match idle {
        Some(Idle(list, _)) if list.opening_put_off() => Some((list, true)),
        Some(Idle(list, _)) => {
            list.ensure_open();
            Some((list, false))
        }
        None => crate::host::host().and_then(|h| crate::host::cq::making_as(kind, || h.new_list()).ok()).map(|list| (list, false)),
    }
}

/// Takes the host sides of submitted lists (each once, however often the
/// submission names it) and leaves each list a new, closed host list for
/// its next reset: what was taken, and which of them run in what order.
#[cfg(windows)]
pub(crate) fn detach(lists: &[This]) -> (Vec<Detached>, Vec<usize>) {
    let mut taken: Vec<(This, Detached)> = Vec::new();
    let mut order = Vec::new();
    for &this in lists {
        if this.is_null() {
            continue;
        }
        if let Some(i) = taken.iter().position(|(t, _)| *t == this) {
            order.push(i);
            continue;
        }
        // SAFETY: one of our lists, closed and submitted.
        if nothing_since(unsafe { &*this.cast::<List>() }) {
            continue;
        }
        // SAFETY: one of our lists, closed and submitted.
        let Some((fresh, as_it_waits)) = list_to_hand(next_kind(this, unsafe { &*this.cast::<List>() })) else {
            continue;
        };
        // A new host list is open; the title's next call on its list is a
        // reset, which wants it closed. (One that waits closed, its opening
        // put off, is handed as it is: `MUD_HAND_LAZY`.)
        if as_it_waits {
            fresh.set_phase(crate::host::ListPhase::Handed);
        } else {
            hand_over(&fresh);
        }
        HANDED[usize::from(!as_it_waits)].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let list = this.cast_mut().cast::<List>();
        // SAFETY: one of our lists, closed and submitted: nothing records
        // into it until the title resets it.
        let (host, uploads, state) = unsafe {
            let Some(host) = (*list).host.replace(fresh) else {
                continue;
            };
            host.set_phase(crate::host::ListPhase::Sent);
            let uploads =
                std::mem::take(&mut *(*list).uploads.lock().unwrap_or_else(|e| e.into_inner()));
            let state =
                std::mem::take(&mut *(*list).state.lock().unwrap_or_else(|e| e.into_inner()));
            (host, uploads, state)
        };
        order.push(taken.len());
        taken.push((
            this,
            Detached(Box::new(Taken {
                host,
                _uploads: uploads,
                _state: state,
            })),
        ));
    }
    (taken.into_iter().map(|(_, d)| d).collect(), order)
}

pub(crate) extern "system" fn create_allocator(
    _: This,
    kind: u32,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    let allocator = Box::new(Allocator {
        object: Object::new(&ALLOCATOR_FUNCTIONS),
        kind,
    });
    object::hand_out(ALLOCATOR, allocator, iid, &ALLOCATOR_IIDS, out)
}

/// Lists start open, as in D3D12.
pub(crate) extern "system" fn create_list(
    _: This,
    _nodes: u32,
    kind: u32,
    allocator: This,
    pipeline: This,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    new_list(kind, allocator, pipeline, iid, out)
}

/// The console's list creation: type, flags, node mask and barrier batch
/// size in a description.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct ListDesc {
    kind: u32,
    flags: u32,
    nodes: u32,
    barrier_batch: u32,
}

pub(crate) extern "system" fn create_list_x(
    _: This,
    desc: *const ListDesc,
    allocator: This,
    pipeline: This,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    tracing::debug!(?desc, "console command list");
    new_list(desc.kind, allocator, pipeline, iid, out)
}

/// `pipeline` is the list's initial pipeline (null: none), bound until the
/// title sets another, as after a reset.
fn new_list(
    kind: u32,
    allocator: This,
    pipeline: This,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    if allocator.is_null() {
        return E_INVALIDARG;
    }
    tracing::debug!(kind, "command list");
    #[cfg(windows)]
    if thin::on() {
        let mut list = boxed(kind, pipeline, true);
        let title = std::ptr::from_ref::<List>(&list) as usize;
        list.thin.begin(kind, pipeline, title);
        return object::hand_out(LIST, list, iid, &LIST_IIDS, out);
    }
    object::hand_out(LIST, boxed(kind, pipeline, false), iid, &LIST_IIDS, out)
}

/// A list; with `thin` one whose calls are written down (it has no host list).
fn boxed(kind: u32, pipeline: This, thin: bool) -> Box<List> {
    #[cfg(not(windows))]
    let _ = thin;
    let list = Box::new(List {
        object: match (crate::device::newer(), thin) {
            (true, false) => Object::new(&NEWER_LIST_FUNCTIONS),
            (false, false) => Object::new(&LIST_FUNCTIONS),
            #[cfg(windows)]
            (true, true) => Object::new(&NEWER_THIN_FUNCTIONS),
            #[cfg(windows)]
            (false, true) => Object::new(&THIN_FUNCTIONS),
            #[cfg(not(windows))]
            _ => Object::new(&LIST_FUNCTIONS),
        },
        kind,
        put: [0; 5],
        reserved: [0; 64],
        graphics_root_headers: [0; 128],
        compute_root_headers: [0; 128],
        pipeline_shadow: [0; 8],
        newer: [0; 256],
        uploads: Default::default(),
        #[cfg(windows)]
        host: crate::host::host().filter(|_| !thin).and_then(|h| match h.new_list() {
            Ok(list) => Some(list),
            Err(e) => {
                tracing::warn!(error = %e, "no host command list");
                None
            }
        }),
        #[cfg(windows)]
        state: {
            let mut state = crate::draw::State::default();
            state.set_pipeline(pipeline);
            std::sync::Mutex::new(state)
        },
        #[cfg(windows)]
        earlier: Vec::new(),
        #[cfg(windows)]
        gate: Vec::new(),
        #[cfg(windows)]
        thin: Default::default(),
    });
    #[cfg(not(windows))]
    let _ = pipeline;
    list
}

extern "system" fn allocator_query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    let found = object::is(iid, &ALLOCATOR_IIDS).then_some(this);
    object::answer(ALLOCATOR, iid, found, out)
}
extern "system" fn allocator_release(this: This) -> u32 {
    object::release_boxed::<Allocator>(this)
}
/// Nothing is recorded, so there is nothing to free.
extern "system" fn allocator_reset(_: This) -> HRESULT {
    S_OK
}

extern "system" fn list_query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(LIST, iid, object::is(iid, &LIST_IIDS).then_some(this), out)
}
extern "system" fn list_release(this: This) -> u32 {
    let left = object::release_boxed::<List>(this);
    #[cfg(windows)]
    if left == 0 {
        crate::host::cq::forget(this as usize);
    }
    left
}
extern "system" fn list_type(this: This) -> u32 {
    // SAFETY: `this` is one of our lists.
    unsafe { (*this.cast::<List>()).kind }
}
extern "system" fn close(this: This) -> HRESULT {
    let _called = crate::timeline::span("the title's Close");
    #[cfg(windows)]
    drawing_next(this, &[]);
    #[cfg(windows)]
    if let Some(host) = host_list(this) {
        host.close();
        host.set_phase(crate::host::ListPhase::Closed);
    }
    S_OK
}
extern "system" fn reset(this: This, allocator: This, pipeline: This) -> HRESULT {
    if allocator.is_null() {
        return E_INVALIDARG;
    }
    let _called = crate::timeline::span("the title's list Reset");
    // A wait recorded and never submitted goes with the recording.
    VALUE_WAITS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|&(list, _)| list != this as usize);
    // Every submission of the list has run (submissions are waited for).
    // SAFETY: the title passes one of our lists.
    let uploads = unsafe { &(*this.cast::<List>()).uploads };
    uploads.lock().unwrap_or_else(|e| e.into_inner()).clear();
    // The parts of a recording that was cut and never submitted go with it
    // (a submission takes the parts it runs).
    #[cfg(windows)]
    {
        // SAFETY: the title passes one of our lists, and neither records
        // into it nor submits it during its reset.
        let list = unsafe { &mut *this.cast_mut().cast::<List>() };
        list.earlier.clear();
        list.gate.clear();
    }
    // (Not opened first: with `MUD_ALLOCATOR_POOL` the reset is put off to
    // the list's first use, `crate::host::HostList::reset_lazily`.)
    #[cfg(windows)]
    with_state_of(this, false, |host, state| {
        // (A list reset when it was given back, untouched since: as it is,
        // `MUD_LIST_REUSE`.)
        if host.reset_again() {
            host.reset_lazily();
            host.set_phase(if host.has_allocator() { crate::host::ListPhase::Open } else { crate::host::ListPhase::Handed });
        } else {
            if REUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
                tracing::info!("the first title reset that left its host list as it was (MUD_LIST_REUSE)");
            }
        }
        state.reset(pipeline);
    });
    crate::pipeline::bound(pipeline);
    #[cfg(not(windows))]
    let _ = this;
    S_OK
}

/// A resource barrier as titles pass it: type, flags, then a resource and
/// either a subresource and two states (transition) or a second resource
/// (aliasing). The same layout as the host's.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Barrier {
    kind: u32,
    flags: u32,
    first: This,
    second: u64,
    last: u64,
}

/// The barrier on host resources, or `None` if it names a resource the host
/// GPU does not have (buffers so far).
#[cfg(windows)]
fn host_barrier(list: &crate::host::HostList, b: &Barrier) -> Option<Barrier> {
    use windows::core::Interface;
    let host = |r: This| crate::resource::host_resource(r).map(|h| h.as_raw().cast_const().cast());
    match b.kind {
        0 => {
            // A split barrier's first half: its second half transitions.
            const BEGIN_ONLY: u32 = 1;
            if b.flags & BEGIN_ONLY != 0 {
                return None;
            }
            // shortcut: whole resources, from the state the list tracked
            // (`HostList::transition`); subresources are not told apart.
            let wanted = list.for_queue(crate::host::texture_state(b.last as u32));
            let (texture, before) = list.transition(b.first, wanted)?;
            Some(Barrier {
                kind: 0,
                flags: 0,
                first: texture.as_raw().cast_const().cast(),
                second: 0xffff_ffff | (u64::from(before) << 32),
                last: u64::from(crate::host::legal_state(texture, wanted)),
            })
        }
        1 => Some(Barrier {
            first: if b.first.is_null() {
                b.first
            } else {
                host(b.first)?
            },
            second: if b.second == 0 {
                0
            } else {
                host(b.second as This)? as u64
            },
            ..*b
        }),
        2 => Some(Barrier {
            first: if b.first.is_null() {
                b.first
            } else {
                // A depth texture's unordered access is its colour twin's
                // (the host gives the depth texture none): the barrier is
                // on the texture shaders write.
                match crate::resource::twin_resource(b.first) {
                    // (Held by the list: `MUD_LAZY_TWINS` lets an unused
                    // twin go once nothing holds it.)
                    Some(twin) => {
                        list.keep(twin);
                        twin.as_raw().cast_const().cast()
                    }
                    // (`MUD_LAZY_TWINS`: a depth texture with no twin yet,
                    // whose views may be made at the submission: on every
                    // resource, as the host's depth texture has no
                    // unordered access to name.)
                    None if crate::resource::depth_and_unordered(b.first) => std::ptr::null(),
                    None => host(b.first)?,
                }
            },
            ..*b
        }),
        _ => None,
    }
}

/// An unordered access barrier on every resource: earlier shader writes
/// finish before later work reads or writes.
const UAV_BARRIER: Barrier = Barrier {
    kind: 2,
    flags: 0,
    first: std::ptr::null(),
    second: 0,
    last: 0,
};

/// Returns the console's barrier "actions" (none).
extern "system" fn barrier(this: This, count: u32, barriers: *const Barrier) -> u32 {
    #[cfg(windows)]
    if let Some(list) = host_list(this)
        && !barriers.is_null()
    {
        if count > 0 {
            with_state(this, |_, state| state.synced());
            list.note_between(crate::host::costs::BETWEEN_BARRIERS);
        }
        // SAFETY: the title passes `count` barriers.
        let barriers = unsafe { std::slice::from_raw_parts(barriers, count as usize) };
        let mut host: Vec<Barrier> = barriers
            .iter()
            .filter_map(|b| host_barrier(list, b))
            .collect();
        // Buffers have host copies, not resources the barrier can name:
        // a barrier on one waits for every shader write before it.
        if barriers.iter().any(|b| {
            b.kind != 1 && !b.first.is_null() && crate::resource::buffer_bytes(b.first).is_some()
        }) {
            host.push(UAV_BARRIER);
            #[cfg(feature = "diagnostics")]
            crate::copystat::add(crate::copystat::C::WaitsForBuffers, 1);
        }
        if count > 0 {
            list.note_barrier(legacy_kind(&host));
        }
        if !host.is_empty() {
            use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_BARRIER;
            const _: () = assert!(size_of::<Barrier>() == size_of::<D3D12_RESOURCE_BARRIER>());
            // SAFETY: the same layout; borrowed resource pointers, never
            // released through this slice.
            let host = unsafe {
                std::slice::from_raw_parts(
                    host.as_ptr().cast::<D3D12_RESOURCE_BARRIER>(),
                    host.len(),
                )
            };
            // SAFETY: an open list and live resources.
            unsafe { list.list.barriers(host) };
        }
    }
    0
}

/// What the host barriers made of a call's legacy barriers come to
/// (`crate::host::costs::BARRIER_KINDS`), the most severe.
#[cfg(windows)]
fn legacy_kind(host: &[Barrier]) -> u8 {
    use crate::host::costs::*;
    host.iter()
        .map(|b| match b.kind {
            0 => BARRIER_TRANSITIONS,
            1 => BARRIER_ALIASING,
            _ if b.first.is_null() => BARRIER_BUFFER,
            _ => BARRIER_UAV,
        })
        .max()
        .unwrap_or(BARRIER_NOTHING)
}

/// Moves a title texture's host copy to `state` in the list, if needed.
#[cfg(windows)]
pub(crate) fn ensure_state(list: &crate::host::HostList, resource: This, state: u32) {
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES as State;
    // (Diagnostics, `MUD_POOL_READ_FIRST`: a state that writes is a write.)
    #[cfg(feature = "diagnostics")]
    crate::poolread::state(resource, state);
    // (In a compute list, as it may name it: `crate::host::cq`.)
    let state = list.for_queue(state);
    if let Some((texture, before)) = list.transition(resource, state) {
        let state = crate::host::legal_state(texture, state);
        let barrier = crate::host::transition(texture, State(before as i32), State(state as i32));
        list.note_between(crate::host::costs::BETWEEN_OURS);
        list.note_state(before, state);
        crate::host::costs::note_state_change(before, state);
        // SAFETY: an open list and a live texture (the list's states hold
        // it).
        unsafe { list.list.barriers(&[barrier]) };
    }
}

#[cfg(windows)]
const COPY_DEST: u32 = 0x400;
#[cfg(windows)]
const COPY_SOURCE: u32 = 0x800;

/// `MUD_WRITE_WATCH=<address>[,<address>...]` (hexadecimal, diagnostics; off unless set): each
/// of the title's list commands that writes memory over one of these addresses is logged with
/// what it is, its destination and its source: buffer, texture and resource copies, copies by
/// address (`CopyMemory`), the 32- and 64-bit writes by address, and render-target clears
/// (the first 200, then every 1,000th). For a texture `len` is what its record says it spans,
/// or 64 KiB from its start. To find what writes memory that a texture reads zeros from (the
/// black ambient volumes of Test 31: 0xd57a20000 to 0xd57b30000).
#[cfg(windows)]
pub(crate) fn write_watch(what: &str, start: u64, len: u64, source: u64) {
    // (`MUD_VOLUME_WRITERS`, diagnostics: every such command, watched or not.)
    #[cfg(feature = "diagnostics")]
    crate::volwrite::command(what, start, len);
    static WATCH: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();
    let watch = WATCH.get_or_init(|| {
        std::env::var("MUD_WRITE_WATCH")
            .unwrap_or_default()
            .split(',')
            .filter_map(|a| u64::from_str_radix(a.trim().trim_start_matches("0x"), 16).ok())
            .collect()
    });
    if watch.is_empty() {
        return;
    }
    let end = start.saturating_add(len.max(1));
    let Some(&hit) = watch.iter().find(|&&a| a >= start && a < end) else {
        return;
    };
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    if n <= 200 || n.is_multiple_of(1000) {
        tracing::warn!(
            what,
            watched = format_args!("{hit:#x}"),
            start = format_args!("{start:#x}"),
            len,
            source = format_args!("{source:#x}"),
            gpu_only_destination = crate::watch::gpu_only(start as usize, end as usize),
            gpu_only_source = (source != 0) && crate::watch::gpu_only(source as usize, source.saturating_add(len.max(1)) as usize),
            n,
            "the title writes a watched address (MUD_WRITE_WATCH)"
        );
    }
}

/// [`write_watch`]'s span of title resource `this`: a buffer's bytes, else 64 KiB from its start.
/// With `small` among `MUD_WRITE_WATCH`'s words, a write into a texture of at most 4 x 4
/// texels is logged here whatever its address (the title's default textures, whose addresses
/// may differ between launches).
#[cfg(windows)]
fn watch_span(this: This, write: Option<&str>) -> Option<(u64, u64)> {
    if let Some((data, size)) = crate::resource::buffer_bytes(this) {
        return Some((data as u64, size));
    }
    let start = crate::resource::memory_of(this)?;
    static SMALL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let small = *SMALL.get_or_init(|| {
        std::env::var("MUD_WRITE_WATCH").is_ok_and(|v| v.split(',').any(|w| w.trim() == "small"))
    });
    if small && let Some(what) = write && let Some((_, desc)) = crate::resource::texture_memory(this) {
        let [width, height, format, levels] = desc.shape();
        if width <= 4 && height <= 4 {
            static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if n <= 200 || n.is_multiple_of(1000) {
                tracing::warn!(
                    what,
                    start = format_args!("{start:#x}"),
                    width,
                    height,
                    format,
                    levels,
                    n,
                    "the title writes a small texture (MUD_WRITE_WATCH=small)"
                );
            }
            return Some((start, 64 << 10));
        }
    }
    Some((start, 64 << 10))
}

/// `len` bytes at `offset` of a title buffer, if they are inside it.
#[cfg(windows)]
fn buffer_range(buffer: This, offset: u64, len: u64) -> Option<*mut u8> {
    let (data, size) = crate::resource::buffer_bytes(buffer)?;
    let end = offset.checked_add(len)?;
    if end > size {
        tracing::warn!(offset, len, size, "copy outside its buffer");
        return None;
    }
    // SAFETY: inside the buffer, checked above.
    Some(unsafe { data.add(offset as usize) })
}

/// A copy of title memory that `list` records: on the card at its place in
/// the list ([`crate::host::HostList::place_copy`]), or at submission.
#[cfg(windows)]
fn buffer_copy(this: This, list: &crate::host::HostList, to: *mut u8, from: *const u8, len: usize) {
    if len == 0 {
        return;
    }
    crate::bake::copied_into(to as usize, len);
    // A compacted size host ray tracing promised (`MUD_RT_HOST`; one atomic
    // otherwise).
    if crate::rt::builds::size_copied(list, to as u64, from as u64, len) {
        return;
    }
    if list.place_copy(to as usize, from as usize, len) {
        with_state(this, |_, state| state.copied());
    } else {
        list.defer_copy(to, from, len);
    }
}

/// Buffer to buffer: both are host memory, copied at submission.
extern "system" fn copy_buffer_region(
    this: This,
    dst: This,
    dst_offset: u64,
    src: This,
    src_offset: u64,
    len: u64,
) {
    #[cfg(windows)]
    if let Some(list) = host_list(this)
        && let Some(to) = buffer_range(dst, dst_offset, len)
        && let Some(from) = buffer_range(src, src_offset, len)
    {
        write_watch("CopyBufferRegion", to as u64, len, from as u64);
        buffer_copy(this, list, to, from, len as usize);
    }
    #[cfg(not(windows))]
    let _ = (this, dst, dst_offset, src, src_offset, len);
}

/// Whether one of two resources is a target in a stand-in format and the
/// other is not ([`crate::resource::target_format`]): their texels differ
/// in size, so the host cannot copy between them (logged once).
#[cfg(windows)]
fn unlike(dst: This, src: This) -> bool {
    let unlike = crate::resource::stands_in(dst) != crate::resource::stands_in(src);
    if unlike {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(?dst, ?src, "copy between a stand-in target and title-format texels skipped")
        });
    }
    unlike
}

/// Copies left out because both sides were one host texture
/// ([`copy_resource`], [`copy_texture_region`]), since the start.
#[cfg(windows)]
pub(crate) static SELF_COPIES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

extern "system" fn copy_resource(this: This, dst: This, src: This) {
    #[cfg(windows)]
    {
        drawing_next(this, &[dst, src]);
        if let Some((start, len)) = watch_span(dst, Some("CopyResource")) {
            write_watch("CopyResource", start, len, watch_span(src, None).map_or(0, |s| s.0));
        }
        let Some(list) = host_list(this) else {
            return;
        };
        if let (Some(to), Some(from)) = (
            crate::resource::host_resource(dst),
            crate::resource::host_resource(src),
        ) {
            if unlike(dst, src) {
                return;
            }
            // Two title textures over the same memory have one host
            // texture between them: the copy would be of that texture onto
            // itself, which the host does not allow, and it would change
            // nothing. It was recorded all the same, with the texture left
            // in the source state as the copy's destination (run 205's
            // debug layer: "CopyResource with its destination in the
            // COPY_SOURCE state", 37 times, a 2560x1440 depth texture).
            // Only the two state changes and the copy are left out: what
            // is noted of the textures stays as it was. After
            // triippywhale 6e502b3b.
            let same = windows::core::Interface::as_raw(to) == windows::core::Interface::as_raw(from);
            // A source the title fills itself is uploaded first (upstream
            // PR #671): a copy read whatever the host texture held.
            if crate::texture::title_written(from) {
                crate::texture::upload(list, src, from);
            }
            // Depth textures shaders also write: what they wrote, first.
            list.twin_use(dst, false, true);
            list.twin_use(src, false, false);
            // A destination made level by level gets its levels' memory
            // ahead of this list (`crate::tiles`).
            crate::texture::card_writes(list, dst, to, None);
            crate::texture::host_written(dst);
            if same {
                SELF_COPIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| {
                    tracing::info!(
                        ?dst,
                        ?src,
                        "a copy between two title textures that share one host texture is left out: the first one"
                    );
                });
                return;
            }
            // (`MUD_COPY_BACK`: what the copy writes, into the texture's
            // title memory too once the list has run.)
            if crate::texback::copy_back(dst) {
                list.texture_back(dst);
            }
            ensure_state(list, dst, COPY_DEST);
            ensure_state(list, src, COPY_SOURCE);
            #[cfg(feature = "diagnostics")]
            list.note_op(|| format!("copy resource {src:?} to {dst:?}"));
            list.note_between(crate::host::costs::BETWEEN_COPIES);
            // SAFETY: an open list and live textures.
            unsafe { list.list.CopyResource(to, from) };
        } else if let (Some((to, a)), Some((from, b))) = (
            crate::resource::buffer_bytes(dst),
            crate::resource::buffer_bytes(src),
        ) {
            buffer_copy(this, list, to, from, a.min(b) as usize);
        }
    }
    #[cfg(not(windows))]
    let _ = (this, dst, src);
}

extern "system" fn copy_resource_x(this: This, dst: This, src: This, _flags: u32) {
    copy_resource(this, dst, src);
}

/// A copy location as titles pass it, laid out as the host's: a resource,
/// then a subresource index (type 0) or a placed footprint (type 1).
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct CopyLocation {
    resource: This,
    kind: u32,
    footprint: crate::resource::PlacedFootprint,
}

/// Texture to texture on the GPU; buffer to texture through an upload
/// buffer filled at submission. Texture to buffer (read back) is not done
/// yet.
extern "system" fn copy_texture_region(
    this: This,
    dst: *const CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: *const CopyLocation,
    source_box: *const [u32; 6],
) {
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Direct3D12::{D3D12_BOX, D3D12_TEXTURE_COPY_LOCATION};
        use windows::core::Interface;
        const FOOTPRINT: u32 = 1;
        // SAFETY: the title passes both locations (null is tolerated).
        if let (Some(d), Some(s)) = (unsafe { dst.as_ref() }, unsafe { src.as_ref() }) {
            drawing_next(this, &[d.resource, s.resource]);
            // (`MUD_WRITE_WATCH`: a buffer destination at its footprint's offset.)
            if let Some((start, len)) = watch_span(d.resource, Some("CopyTextureRegion")) {
                let (start, len) = if d.kind == FOOTPRINT && crate::resource::buffer_bytes(d.resource).is_some() {
                    (start + d.footprint.offset, d.footprint.bytes().unwrap_or(len))
                } else {
                    (start, len)
                };
                write_watch("CopyTextureRegion", start, len, watch_span(s.resource, None).map_or(0, |w| w.0));
            }
        }
        // SAFETY: as above.
        let (Some(list), Some(&dst), Some(&src)) =
            (host_list(this), unsafe { dst.as_ref() }, unsafe {
                src.as_ref()
            })
        else {
            return;
        };
        let Some(to) = crate::resource::host_resource(dst.resource) else {
            // Texture to buffer: a read back. The list copies the texels
            // into a host buffer of ours; once it has run they go to the
            // title's buffer (`HostList::defer_read_back`).
            // The title reads two tiny float targets back every frame (5x1
            // and 1x1 RGBA32F, 80 and 16 bytes: run 90), and read a buffer
            // nobody wrote. `MUD_READ_BACK=0` leaves them unmade, as
            // before.
            static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            let made = read_back(list, dst, x, y, z, src, source_box);
            if n <= 16 || n.is_multiple_of(4096) || made.is_err() {
                static REFUSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                if made.is_err() && REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 16 {
                    return;
                }
                let source = crate::resource::host_resource(src.resource).map(|r| {
                    // SAFETY: a live resource.
                    let d = unsafe { r.GetDesc() };
                    format!("{}x{} f{} mips {}", d.Width, d.Height, d.Format.0, d.MipLevels)
                });
                tracing::info!(
                    copies = n,
                    made = ?made,
                    source = ?source,
                    source_kind = src.kind,
                    destination_kind = dst.kind,
                    destination_offset = dst.footprint.offset,
                    destination_bytes = ?dst.footprint.bytes(),
                    "a texture to buffer copy (a read back)"
                );
            }
            return;
        };
        if unlike(dst.resource, src.resource) {
            return;
        }
        let mut from = src;
        // Both sides are the same subresource of one host texture (set below).
        let mut same = false;
        let _upload; // keeps the source alive while this call records it
        #[cfg(feature = "diagnostics")]
        let mut read = None;
        if src.kind == FOOTPRINT {
            let (Some(host), Some(bytes)) = (crate::host::host(), src.footprint.bytes()) else {
                return;
            };
            let Some(data) = buffer_range(src.resource, src.footprint.offset, bytes) else {
                return;
            };
            let buffer = match list.place_source(data as usize, bytes as usize) {
                // What shaders wrote to it, at this place of the list.
                Some(buffer) => buffer,
                None => {
                    let Some((buffer, staging)) = list.upload(host, bytes) else {
                        return;
                    };
                    // The list owns this mapped D3D12 upload buffer. Wine can
                    // report its address as MEM_FREE, so use the host-upload
                    // path.
                    list.defer_fill_buffer(&buffer, staging, data, bytes as usize);
                    buffer
                }
            };
            from.resource = buffer.as_raw().cast_const().cast();
            from.footprint.offset = 0;
            #[cfg(feature = "diagnostics")]
            {
                // SAFETY: a live buffer.
                read = Some((unsafe { buffer.GetGPUVirtualAddress() }, bytes));
            }
            _upload = buffer;
        } else {
            let Some(texture) = crate::resource::host_resource(src.resource) else {
                return;
            };
            // The same subresource of one host texture on both sides (two
            // title textures over one memory): not a copy the host allows.
            // The states and the copy are left out below; the rest is
            // noted as before.
            same = texture.as_raw() == to.as_raw()
                && src.kind != FOOTPRINT
                && dst.kind != FOOTPRINT
                && src.footprint.offset as u32 == dst.footprint.offset as u32;
            list.twin_use(src.resource, false, false);
            if crate::texture::title_written(texture) {
                crate::texture::upload(list, src.resource, texture);
            }
            if !same {
                ensure_state(list, src.resource, COPY_SOURCE);
            }
            from.resource = texture.as_raw().cast_const().cast();
        }
        // A depth texture shaders also write: what they wrote, first (the
        // source above too).
        list.twin_use(dst.resource, false, true);
        // The first copy into a texture of the title's: what it does not
        // write is zeros, as in a texture that was an allocation of its own
        // (`MUD_COPY_OVER_TITLE=title`: what title memory holds, which
        // may be another texture's: specks on the waitress's forehead were
        // left in run n04). (The host
        // copy is cut from a block and held whatever lay there, and no
        // upload is made once a copy wrote it: the atlas the title copies
        // its baked decorations into, a 2048x2048 BC3 texture of which a
        // bake writes 256x256 at most, was drawn over a character's face
        // with other textures' bytes wherever nothing was baked, runs n01 and
        // textures-1.)
        static OVER: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
        let over = *OVER.get_or_init(|| match std::env::var("MUD_COPY_OVER_TITLE").as_deref() {
            Ok("0") => 0,
            Ok("title") => 1,
            _ => 2,
        });
        if over != 0 && crate::texture::title_written(to) && !crate::texture::host_wrote(dst.resource as usize) {
            // One a list uploaded, or a draw sampled, holds the title's.
            if over == 2 && !list.used(dst.resource as usize) && !crate::texture::is_staged(dst.resource) {
                if let Some(host) = crate::host::host() {
                    ensure_state(list, dst.resource, COPY_DEST);
                    let _ = list.first_use(dst.resource as usize);
                    crate::texture::zeros(list, host, to);
                }
            } else {
                crate::texture::upload(list, dst.resource, to);
            }
            // (Done before the title's copy writes over it.)
            if list.used(dst.resource as usize) {
                ensure_state(list, dst.resource, COPY_SOURCE);
            }
        }
        // A destination made level by level gets the level's memory ahead
        // of this list (`crate::tiles`): the title's bake copies each level
        // of its result into a block-compressed texture of that kind, and
        // a copy into a level without memory is dropped.
        crate::texture::card_writes(list, dst.resource, to, Some(dst.footprint.offset as u32));
        crate::texture::host_written(dst.resource);
        if same {
            SELF_COPIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        // (`MUD_COPY_BACK`: what the copy writes, into the texture's title
        // memory too once the list has run.)
        if crate::texback::copy_back(dst.resource) {
            list.texture_back(dst.resource);
        }
        ensure_state(list, dst.resource, COPY_DEST);
        let mut to_location = dst;
        to_location.resource = to.as_raw().cast_const().cast();
        let host_box = (!source_box.is_null()).then(|| source_box.cast::<D3D12_BOX>());
        #[cfg(feature = "diagnostics")]
        {
            let text = || {
                // SAFETY: a live texture; the box is the title's or null.
                let (d, b) = unsafe { (to.GetDesc(), host_box.map(|b| *b)) };
                format!(
                    "copy to {:?} {}x{} f{} sub/kind {} at {x},{y},{z} from {:?} kind {} footprint {:?} box {b:?}",
                    dst.resource,
                    d.Width,
                    d.Height,
                    d.Format.0,
                    dst.kind,
                    src.resource,
                    src.kind,
                    (src.kind == FOOTPRINT).then_some(src.footprint)
                )
            };
            match read {
                Some(range) => list.note_read(text, range),
                None => list.note_op(text),
            }
        }
        const _: () =
            assert!(size_of::<CopyLocation>() == size_of::<D3D12_TEXTURE_COPY_LOCATION>());
        list.note_between(crate::host::costs::BETWEEN_COPIES);
        // SAFETY: an open list; both locations in the host's layout, naming
        // live resources; the box is the title's (same layout).
        unsafe {
            list.list.CopyTextureRegion(
                (&raw const to_location).cast(),
                x,
                y,
                z,
                (&raw const from).cast(),
                host_box,
            )
        };
    }
    #[cfg(not(windows))]
    let _ = (this, dst, x, y, z, src, source_box);
}

/// Records a texture to buffer copy (a read back) of [`copy_texture_region`]
/// into `list`, or says why not.
#[cfg(windows)]
#[allow(clippy::too_many_arguments)] // the method's own arguments
fn read_back(
    list: &crate::host::HostList,
    dst: CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: CopyLocation,
    source_box: *const [u32; 6],
) -> Result<(), &'static str> {
    use windows::Win32::Graphics::Direct3D12::D3D12_BOX;
    use windows::core::Interface;
    const FOOTPRINT: u32 = 1;
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("MUD_READ_BACK").is_none_or(|v| v != "0")) {
        return Err("switched off");
    }
    if dst.kind != FOOTPRINT || src.kind == FOOTPRINT {
        return Err("not a texture subresource into a placed footprint");
    }
    if (x, y, z) != (0, 0, 0) {
        return Err("a destination corner other than the footprint's");
    }
    let host = crate::host::host().ok_or("no host")?;
    let (footprint, [size, row, rows, pitch]) = dst.footprint.host_rows().ok_or("an unknown format")?;
    // The title's buffer holds every row at its own pitch.
    let bytes = pitch * (rows - 1) + row;
    let data = buffer_range(dst.resource, dst.footprint.offset, bytes).ok_or("a destination outside its buffer")?;
    let texture = crate::resource::host_resource(src.resource).ok_or("no host texture")?;
    let buffer = host.read_back_pooled(size).ok_or("no read-back buffer")?;
    // As a texture source of any copy: what shaders wrote to a depth twin
    // and what the title wrote itself first, then the state.
    list.twin_use(src.resource, false, false);
    if crate::texture::title_written(texture) {
        crate::texture::upload(list, src.resource, texture);
    }
    ensure_state(list, src.resource, COPY_SOURCE);
    let mut from = src;
    from.resource = texture.as_raw().cast_const().cast();
    let mut to = dst;
    to.resource = buffer.as_raw().cast_const().cast();
    to.footprint = footprint;
    let host_box = (!source_box.is_null()).then(|| source_box.cast::<D3D12_BOX>());
    #[cfg(feature = "diagnostics")]
    list.note_op(|| {
        format!(
            "read back of {:?} sub {} into buffer {:?}+{:#x}: {rows} rows of {row} bytes",
            src.resource, src.footprint.offset as u32, dst.resource, dst.footprint.offset
        )
    });
    list.note_between(crate::host::costs::BETWEEN_COPIES);
    // SAFETY: an open list; both locations in the host's layout (asserted
    // in `copy_texture_region`), naming a live texture and our buffer, which
    // the list keeps until it is reset; the box is the title's.
    unsafe {
        list.list
            .CopyTextureRegion((&raw const to).cast(), 0, 0, 0, (&raw const from).cast(), host_box)
    };
    list.defer_read_back(buffer, data, [row as usize, rows as usize, pitch as usize]);
    Ok(())
}

#[allow(clippy::too_many_arguments)] // the method's own arguments
extern "system" fn copy_texture_region_x(
    this: This,
    dst: *const CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: *const CopyLocation,
    source_box: *const [u32; 6],
    _flags: u32,
) {
    copy_texture_region(this, dst, x, y, z, src, source_box);
}

extern "system" fn resolve(
    this: This,
    dst: This,
    dst_sub: u32,
    src: This,
    src_sub: u32,
    format: u32,
) {
    #[cfg(windows)]
    if let Some(list) = host_list(this)
        && let (Some(to), Some(from)) = (
            crate::resource::host_resource(dst),
            crate::resource::host_resource(src),
        )
    {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_RESOLVE_MODE_AVERAGE, ID3D12GraphicsCommandList1,
        };
        use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
        use windows::core::Interface;
        const RESOLVE_DEST: u32 = 0x1000;
        const RESOLVE_SOURCE: u32 = 0x2000;
        if unlike(dst, src) {
            return;
        }
        // Depth textures shaders also write: what they wrote, first.
        list.twin_use(dst, false, true);
        list.twin_use(src, false, false);
        // As for a copy (`crate::tiles`).
        crate::texture::card_writes(list, dst, to, Some(dst_sub));
        ensure_state(list, dst, RESOLVE_DEST);
        ensure_state(list, src, RESOLVE_SOURCE);
        crate::texture::host_written(dst);
        #[cfg(feature = "diagnostics")]
        list.note_op(|| format!("resolve {src:?} to {dst:?} format {format}"));
        list.note_between(crate::host::costs::BETWEEN_COPIES);
        // SAFETY: an open list and live textures; the region is inside both.
        unsafe {
            let (a, b) = (to.GetDesc(), from.GetDesc());
            let format = if crate::resource::stands_in(dst) { a.Format } else { DXGI_FORMAT(format as i32) };
            if (a.Width, a.Height) == (b.Width, b.Height) {
                list.list
                    .ResolveSubresource(to, dst_sub, from, src_sub, format);
            } else if let Ok(list1) = list.list.cast::<ID3D12GraphicsCommandList1>() {
                // The console clips a larger source to the destination.
                let rect = RECT {
                    left: 0,
                    top: 0,
                    right: a.Width.min(b.Width) as i32,
                    bottom: a.Height.min(b.Height) as i32,
                };
                list1.ResolveSubresourceRegion(
                    to,
                    dst_sub,
                    0,
                    0,
                    from,
                    src_sub,
                    Some(&rect),
                    format,
                    D3D12_RESOLVE_MODE_AVERAGE,
                );
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (this, dst, dst_sub, src, src_sub, format);
}

#[repr(C)]
pub(crate) struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

extern "system" fn clear_rtv(
    this: This,
    handle: u64,
    color: *const [f32; 4],
    count: u32,
    rects: *const Rect,
) {
    #[cfg(windows)]
    {
        let (Some(list), Some(record)) = (host_list(this), crate::descriptor::rtv_record(handle))
        else {
            return;
        };
        if let Some((start, len)) = watch_span(record.resource, Some("ClearRenderTargetView")) {
            write_watch("ClearRenderTargetView", start, len, 0);
        }
        let (Some(texture), Some(host)) = (
            crate::resource::host_resource(record.resource),
            crate::host::host(),
        ) else {
            return;
        };
        // SAFETY: the title passes four floats (null is tolerated).
        let Some(color) = (unsafe { color.as_ref() }) else {
            return;
        };
        let rects = (count > 0 && !rects.is_null()).then(|| {
            // SAFETY: the title passes `count` rectangles, laid out as the host's.
            unsafe { std::slice::from_raw_parts(rects.cast(), count as usize) }
        });
        const RENDER_TARGET: u32 = 0x4;
        let rtv = host.rtv(Some(texture), record.desc().as_ref());
        // SAFETY: an open list, a fresh view of a live texture.
        unsafe {
            if let Some((_, before)) = list.transition(record.resource, RENDER_TARGET) {
                use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES as State;
                list.list.ResourceBarrier(&[crate::host::transition(
                    texture,
                    State(before as i32),
                    State(RENDER_TARGET as i32),
                )]);
            }
            list.note_between(crate::host::costs::BETWEEN_CLEARS);
            list.list.ClearRenderTargetView(rtv, color, rects);
        }
    }
    #[cfg(not(windows))]
    let _ = (this, handle, color, count, rects);
}

/// `ClearDepthStencilView(handle, flags, depth, stencil, count, rects)`;
/// flags: 1 depth, 2 stencil.
extern "system" fn clear_dsv(
    this: This,
    handle: u64,
    flags: u32,
    depth: f32,
    stencil: u8,
    count: u32,
    rects: *const Rect,
) {
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Direct3D12::D3D12_CLEAR_FLAGS;
        let (Some(list), Some(record)) = (host_list(this), crate::descriptor::dsv_record(handle))
        else {
            return;
        };
        let (Some(texture), Some(host)) = (
            crate::resource::host_resource(record.resource),
            crate::host::host(),
        ) else {
            return;
        };
        let rects = (count > 0 && !rects.is_null()).then(|| {
            // SAFETY: the title passes `count` rectangles, laid out as the host's.
            unsafe { std::slice::from_raw_parts(rects.cast(), count as usize) }
        });
        const DEPTH_WRITE: u32 = 0x10;
        // A depth texture shaders also write: what they wrote, first (the
        // clear may be of one slice or of some rectangles).
        list.twin_use(record.resource, false, true);
        ensure_state(list, record.resource, DEPTH_WRITE);
        if crate::resource::depth_and_unordered(record.resource) {
            crate::resource::DEPTH_UNORDERED[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let view = record.depth_desc();
        let dsv = host.dsv(texture, view.as_ref());
        list.note_between(crate::host::costs::BETWEEN_CLEARS);
        // SAFETY: an open list, a fresh view of a live texture.
        unsafe {
            list.list
                .ClearDepthStencilView(dsv, D3D12_CLEAR_FLAGS(flags as i32 & 3), depth, stencil, rects)
        };
        // Its twins and the clear (R4: counted; `MUD_PLANE_TWIN_CLEAR`: the
        // depth plane's twin cleared too).
        list.depth_cleared(record.resource, flags, depth, view.as_ref(), rects.unwrap_or(&[]));
    }
    #[cfg(not(windows))]
    let _ = (this, handle, flags, depth, stencil, count, rects);
}

/// `CopyMemoryToMemoryX(destination, source, size, flags)`: GPU addresses
/// are title memory, copied at submission like buffer copies (if mapped).
extern "system" fn copy_memory(this: This, dst: u64, src: u64, len: u64, _flags: u32) {
    #[cfg(windows)]
    write_watch("CopyMemory", dst, len, src);
    #[cfg(windows)]
    if let Some(list) = host_list(this)
        && dst != 0
        && src != 0
    {
        let len = len as usize;
        crate::bake::copied_into(dst as usize, len);
        if list.place_copy(dst as usize, src as usize, len) {
            with_state(this, |_, state| state.copied());
            return;
        }
        list.defer(move || {
            if crate::texture::committed(src as *const u8, len)
                && crate::texture::committed(dst as *const u8, len)
            {
                // SAFETY: both ranges are committed title memory.
                unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, len) };
            }
        });
    }
    #[cfg(not(windows))]
    let _ = (this, dst, src, len);
}

/// `DriverHintX(feature, value)`: no hints for the host.
extern "system" fn driver_hint(_: This, _feature: u64, _value: u64) -> u64 {
    0
}

/// `DispatchX(x, y, z, flags)`: a dispatch with console flags, of which the
/// host follows one: the counts are threads, not groups (`draw.rs`
/// `THREAD_DIMENSIONS`; the ray-tracing structure builder dispatches this way).
extern "system" fn dispatch_x(this: This, x: u32, y: u32, z: u32, flags: u32) {
    count_dispatch();
    #[cfg(windows)]
    drawing_next(this, &[]);
    #[cfg(windows)]
    with_state(this, |list, s| s.dispatch(list, x, y, z, flags));
    #[cfg(not(windows))]
    let _ = (this, x, y, z, flags);
}

/// `BeginQuery`/`EndQuery(heap, type, index)`: queries are answered when
/// resolved. Counted by type: the first of each is logged, so a run says
/// whether the title asks queries it never resolves through
/// `ResolveQueryData` (and reads some other way, which nothing answers).
extern "system" fn query_mark(_: This, _heap: This, kind: u32, index: u32) {
    use std::sync::atomic::Ordering::Relaxed;
    static MARKS: [std::sync::atomic::AtomicU64; 16] = [const { std::sync::atomic::AtomicU64::new(0) }; 16];
    let n = MARKS[kind.min(15) as usize].fetch_add(1, Relaxed);
    if n == 0 || n == 999 || n == 99_999 {
        tracing::info!(kind, index, marks = n + 1, "queries: begun or ended, of this type (resolves are counted apart)");
    }
}

/// `ResolveQueryData(heap, type, first, count, buffer, offset)`: writes
/// each query's result into the buffer once the list has run. Timestamps
/// (type 2) are the GPU clock then; occlusion counts (0) say a million
/// samples passed and binary occlusion (1) visible, so nothing is culled
/// by a query.
/// shortcut: no query runs on the host GPU; results are plausible values,
/// not measured ones (time spans come out as the submission's length).
///
/// The answers that do not depend on when the list ran (all but timestamps)
/// are also written at once, when the resolve is recorded
/// ([`early_answers`]): written only once the list has run, a title that
/// reads its results a frame or two later (light coronas and glows faded by
/// how much of them passed the depth test) can read the slot before the
/// card behind it has got there, and find what stood there (zero, if it
/// clears its slots). The census ([`query_census`]) says what the title
/// asks for.
extern "system" fn resolve_queries(
    this: This,
    _heap: This,
    kind: u32,
    _first: u32,
    count: u32,
    buffer: This,
    offset: u64,
) {
    const OCCLUSION: u32 = 0;
    const BINARY: u32 = 1;
    const TIMESTAMP: u32 = 2;
    const PIPELINE_STATISTICS: u32 = 3;
    let Some((data, size)) = crate::resource::buffer_bytes(buffer) else {
        query_census(kind, count, None, 0, 0);
        return;
    };
    let (what, bytes) = match kind {
        OCCLUSION => (Written::Value(1 << 20), 8),
        BINARY => (Written::Value(1), 8),
        TIMESTAMP => (Written::GpuTimestamp, 8),
        PIPELINE_STATISTICS => (Written::Value(0), 88),
        _ => (Written::Value(0), 16),
    };
    if offset.checked_add(u64::from(count) * bytes).is_none_or(|end| end > size) {
        query_census(kind, count, None, 0, 0);
        return;
    }
    let early = !matches!(what, Written::GpuTimestamp) && early_answers();
    let (mut zero, mut other) = (0u32, 0u32);
    for i in 0..u64::from(count) {
        // Wider results are written as 8-byte pieces.
        for piece in 0..bytes / 8 {
            // SAFETY: inside the buffer, checked above.
            let at = unsafe { data.add((offset + i * bytes + piece * 8) as usize) };
            let what = if piece == 0 { what } else { Written::Value(0) };
            if piece == 0 && let Written::Value(answer) = what {
                // SAFETY: as above; title memory the title resolves into.
                let held = unsafe { at.cast::<u64>().read_unaligned() };
                if held == 0 && answer != 0 {
                    zero += 1;
                } else if held != answer {
                    other += 1;
                }
            }
            if early {
                what.write(at, 8);
            }
            defer_write(this, at as u64, what, 8);
        }
    }
    query_census(kind, count, Some(data as u64 + offset), zero, other);
}

/// Whether the answers of queries that do not depend on time are written
/// when the resolve is recorded as well as once the list has run
/// (`MUD_QUERY_EARLY=0`: only then, as before).
fn early_answers() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_QUERY_EARLY").is_none_or(|v| v != "0"))
}

/// Since the start, by query type (0-14; 15: any other): resolves, queries,
/// resolves dropped (the buffer is not title memory, or too small: the title
/// reads whatever stood there), queries whose slot held zero before the
/// answer, queries whose slot held another value than the answer.
static QUERIES: [[std::sync::atomic::AtomicU64; 5]; 16] =
    [const { [const { std::sync::atomic::AtomicU64::new(0) }; 5] }; 16];

/// Counts a resolve of `count` queries of type `kind` into title memory at
/// `at` (`None`: dropped), `zero` of whose slots held zero and `other`
/// another value than the answer. The first resolve of each type is logged
/// with its place, and the census at every power of two of resolves.
fn query_census(kind: u32, count: u32, at: Option<u64>, zero: u32, other: u32) {
    use std::sync::atomic::Ordering::Relaxed;
    static ALL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let row = &QUERIES[kind.min(15) as usize];
    let first = row[0].fetch_add(1, Relaxed) == 0;
    row[1].fetch_add(u64::from(count), Relaxed);
    row[2].fetch_add(u64::from(at.is_none()), Relaxed);
    row[3].fetch_add(u64::from(zero), Relaxed);
    row[4].fetch_add(u64::from(other), Relaxed);
    if first {
        tracing::info!(
            kind,
            count,
            at = format_args!("{:#x}", at.unwrap_or(0)),
            dropped = at.is_none(),
            early = early_answers(),
            "queries: the title resolves queries of this type (0 occlusion, 1 binary occlusion, 2 timestamps, 3 pipeline statistics; MUD_QUERY_EARLY)"
        );
    }
    let n = ALL.fetch_add(1, Relaxed) + 1;
    if n.is_power_of_two() && n >= 16 {
        let rows: Vec<String> = QUERIES
            .iter()
            .enumerate()
            .filter(|(_, r)| r[0].load(Relaxed) > 0)
            .map(|(k, r)| {
                let [calls, queries, dropped, zero, other] = r.each_ref().map(|c| c.load(Relaxed));
                format!("type {k}: {calls} resolves of {queries} queries, {dropped} dropped, slots found zero {zero}, another value {other}")
            })
            .collect();
        tracing::info!(
            "queries resolved since the start (answers written when recorded too: {}; a slot found zero again and again is one the title clears after reading it): {}",
            early_answers(),
            rows.join("; ")
        );
    }
}

/// IUnknown 3, object 4, device child 1, allocator 2.
static ALLOCATOR_FUNCTIONS: Table<24> = {
    let mut f = object::d3d12_object(object::missing_table::<ALLOCATOR, 24>());
    f[0] = allocator_query as *const ();
    f[2] = allocator_release as *const ();
    f[7] = object::parent_device as *const (); // 0x38
    f[8] = allocator_reset as *const (); // 0x40
    f[9] = object::ignore as *const (); // 0x48 allocation callback
    Table(f)
};

extern "system" fn set_pipeline(this: This, pipeline: This) {
    crate::pipeline::bound(pipeline);
    #[cfg(windows)]
    with_state(this, |_, state| state.set_pipeline(pipeline));
    #[cfg(not(windows))]
    let _ = this;
}

/// Pipeline syncs: waits for earlier work and cache flushes, at the top or
/// bottom of the pipe `(flags, control, address, size)`. The host orders
/// nothing between dispatches by itself: what shaders wrote is waited for
/// here as at the title's barriers (the ray-tracing structure builder has
/// no other wait between its stages). What each sync waits for is read from
/// its flags ([`syncs`]): cache operations alone wait for nothing.
/// (Arguments may be what earlier shaders wrote from here on:
/// `State::synced`.)
extern "system" fn sync(this: This, flags: u32, control: u32, address: u64, size: u64) {
    #[cfg(feature = "diagnostics")]
    {
        // The shapes of the title's calls, each once.
        static SEEN: std::sync::Mutex<Vec<(u32, u32, bool)>> = std::sync::Mutex::new(Vec::new());
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let shape = (flags, control, address == 0);
        if seen.len() < 64 && !seen.contains(&shape) {
            seen.push(shape);
            tracing::info!(
                flags = format_args!("{flags:#x}"),
                control = format_args!("{control:#x}"),
                address = format_args!("{address:#x}"),
                size = format_args!("{size:#x}"),
                "a pipeline sync"
            );
        }
    }
    #[cfg(windows)]
    {
        let plan = syncs::plan(flags, syncs::cache_only());
        syncs::count(plan);
        if plan == syncs::Plan::Nothing {
            return;
        }
        if !syncs::batch_pfp() || syncs::holds_parser(flags, control) {
            with_state(this, |_, state| state.synced());
        } else {
            with_state(this, |_, state| state.waited_without_parser());
        }
        if plan == syncs::Plan::Arguments {
            return;
        }
        if let Some(list) = host_list(this) {
            use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_BARRIER;
            #[cfg(feature = "diagnostics")]
            crate::copystat::add(crate::copystat::C::WaitsForGroups, 1);
            // SAFETY: the same layout; no resource named.
            let barrier = unsafe { std::mem::transmute::<Barrier, D3D12_RESOURCE_BARRIER>(UAV_BARRIER) };
            // SAFETY: an open list.
            unsafe { list.list.barriers(&[barrier]) };
        }
    }
    let _ = (this, flags, control, address, size);
}

/// Reset with console flags `(allocator, pipeline, flags)`; the flags only
/// tune the console's command memory.
extern "system" fn reset_x(this: This, allocator: This, pipeline: This, _flags: u32) -> HRESULT {
    reset(this, allocator, pipeline)
}

#[cfg(windows)]
use crate::upload::Upload;

/// The memory of [`allocate_upload`] where no host GPU reads it by address.
#[cfg(not(windows))]
struct Upload(Vec<u8>);

#[cfg(not(windows))]
impl Upload {
    fn new(len: usize) -> Option<Upload> {
        Some(Upload(vec![0; len]))
    }
    fn start(&mut self) -> *mut u8 {
        self.0.as_mut_ptr()
    }
}

/// Newer lists' 0x4a0 `(size, alignment) -> pointer`: memory the list
/// owns until it is reset, which the CPU writes and the GPU reads at the
/// same address; null on failure. The title's BVH builder puts
/// its instance descriptions there (and wrote through our old
/// `E_NOTIMPL` as a pointer). Both arguments are 32-bit in the gen9 header
/// (`AllocateFromCommandAllocatorX`): the upper halves of their registers
/// are not the caller's to set, so they are not read.
extern "system" fn allocate_upload(this: This, size: u32, alignment: u32) -> *mut u8 {
    let align = (alignment as usize).max(16);
    let Some(len) = (size as usize).checked_add(align) else {
        return std::ptr::null_mut();
    };
    if this.is_null() || !align.is_power_of_two() {
        return std::ptr::null_mut();
    }
    let Some(mut block) = Upload::new(len) else {
        return std::ptr::null_mut();
    };
    let start = block.start();
    // SAFETY: the offset is below `align`, so `size` bytes fit after it.
    let at = unsafe { start.add(start.align_offset(align)) };
    // SAFETY: the title passes one of our lists.
    let uploads = unsafe { &(*this.cast::<List>()).uploads };
    uploads.lock().unwrap_or_else(|e| e.into_inner()).push(block);
    at
}

/// Draw state the host has no use for (root signatures: ours come with
/// the pipeline; depth order hints): any arguments, nothing returned.
extern "system" fn ignored_state(_: This) {}

/// The title's shading-rate calls so far ([`shading_rate`]), by the base
/// rate asked (1x1, 1x2, 2x1, 2x2, 2x4, 4x2, 4x4, another), then those with
/// a combiner other than pass-through (a rate from the primitives or from a
/// rate image).
static SHADING_RATES: [std::sync::atomic::AtomicU64; 9] = [const { std::sync::atomic::AtomicU64::new(0) }; 9];

/// `RSSetShadingRate`: counted, not set (every draw is shaded at the full
/// rate, as before). Whether the title asks for coarser shading at all
/// decides docs/gpu-plan.md's C1 (step 0.5).
extern "system" fn shading_rate(_: This, base: u32, combiners: *const u32) {
    use std::sync::atomic::Ordering::Relaxed;
    let at = match base {
        0x0 => 0,
        0x1 => 1,
        0x4 => 2,
        0x5 => 3,
        0x6 => 4,
        0x9 => 5,
        0xa => 6,
        _ => 7,
    };
    SHADING_RATES[at].fetch_add(1, Relaxed);
    // SAFETY: D3D12's combiners: none, or two values.
    if !combiners.is_null() && unsafe { std::slice::from_raw_parts(combiners, 2) }.iter().any(|&c| c != 0) {
        SHADING_RATES[8].fetch_add(1, Relaxed);
    }
}

/// [`SHADING_RATES`] so far (the recording takes the second's).
pub(crate) fn shading_rates_so_far() -> [u64; 9] {
    SHADING_RATES.each_ref().map(|n| n.load(std::sync::atomic::Ordering::Relaxed))
}

/// The title's draw state (decision 0007, step 3), kept for its draws or
/// set on the host list at once. Without a host GPU these do nothing.
#[cfg(windows)]
mod state {
    use super::{This, with_state};
    use crate::draw::{IndexView, VertexView};
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

    /// `count` items at `items`, or none.
    fn items<'a, T>(items: *const T, count: u32) -> &'a [T] {
        if items.is_null() || count == 0 {
            return &[];
        }
        // SAFETY: the title passes `count` items.
        unsafe { std::slice::from_raw_parts(items, count as usize) }
    }

    pub(super) extern "system" fn topology(this: This, topology: u32) {
        with_state(this, |list, s| s.set_topology(list, topology));
    }
    pub(super) extern "system" fn viewports(
        this: This,
        count: u32,
        viewports: *const D3D12_VIEWPORT,
    ) {
        // (Through the draw state, which keeps them for the host list
        // that continues this one after a cut: `State::replay`.)
        with_state(this, |list, s| s.set_viewports(list, items(viewports, count)));
    }
    pub(super) extern "system" fn scissors(this: This, count: u32, rects: *const RECT) {
        with_state(this, |list, s| s.set_scissors(list, items(rects, count)));
    }
    pub(super) extern "system" fn blend_factor(this: This, factor: *const [f32; 4]) {
        with_state(this, |list, s| {
            // SAFETY: the title passes four floats or null.
            s.set_blend_factor(list, unsafe { factor.as_ref() })
        });
    }
    pub(super) extern "system" fn stencil_ref(this: This, reference: u32) {
        with_state(this, |list, s| s.set_stencil_ref(list, reference));
    }
    pub(super) extern "system" fn depth_bounds(this: This, min: f32, max: f32) {
        with_state(this, |list, s| s.set_depth_bounds(list, min, max));
    }
    pub(super) extern "system" fn heaps(this: This, count: u32, heaps: *const This) {
        with_state(this, |_, s| s.set_heaps(items(heaps, count)));
    }
    pub(super) extern "system" fn compute_table(this: This, slot: u32, handle: u64) {
        with_state(this, |_, s| s.set_table(true, slot, handle));
    }
    pub(super) extern "system" fn graphics_table(this: This, slot: u32, handle: u64) {
        with_state(this, |_, s| s.set_table(false, slot, handle));
    }
    pub(super) extern "system" fn compute_constant(this: This, slot: u32, value: u32, offset: u32) {
        with_state(this, |_, s| s.set_constants(true, slot, &[value], offset));
    }
    pub(super) extern "system" fn graphics_constant(
        this: This,
        slot: u32,
        value: u32,
        offset: u32,
    ) {
        with_state(this, |_, s| s.set_constants(false, slot, &[value], offset));
    }
    pub(super) extern "system" fn compute_constants(
        this: This,
        slot: u32,
        count: u32,
        values: *const u32,
        offset: u32,
    ) {
        with_state(this, |_, s| {
            s.set_constants(true, slot, items(values, count), offset)
        });
    }
    pub(super) extern "system" fn graphics_constants(
        this: This,
        slot: u32,
        count: u32,
        values: *const u32,
        offset: u32,
    ) {
        with_state(this, |_, s| {
            s.set_constants(false, slot, items(values, count), offset)
        });
    }
    /// Root constant buffer, shader resource and unordered access views.
    pub(super) extern "system" fn compute_view(this: This, slot: u32, address: u64) {
        with_state(this, |_, s| s.set_view(true, slot, address));
    }
    pub(super) extern "system" fn graphics_view(this: This, slot: u32, address: u64) {
        with_state(this, |_, s| s.set_view(false, slot, address));
    }
    pub(super) extern "system" fn index_buffer(this: This, view: *const IndexView) {
        // SAFETY: the title passes a view or null.
        with_state(this, |_, s| s.set_index_buffer(unsafe { view.as_ref() }));
    }
    pub(super) extern "system" fn vertex_buffers(
        this: This,
        start: u32,
        count: u32,
        views: *const VertexView,
    ) {
        with_state(this, |_, s| {
            if views.is_null() {
                s.clear_vertex_buffers(start, count);
            } else {
                s.set_vertex_buffers(start, items(views, count));
            }
        });
    }
    /// `(count, handles, one range, depth)`: with one range, the handles
    /// follow the first at the render target view size (128 bytes).
    pub(super) extern "system" fn targets(
        this: This,
        count: u32,
        handles: *const u64,
        one_range: i32,
        depth: *const u64,
    ) {
        let handles: Vec<u64> = if one_range != 0 && !handles.is_null() {
            // SAFETY: the title passes the first handle.
            let first = unsafe { *handles };
            (0..u64::from(count)).map(|i| first + 128 * i).collect()
        } else {
            items(handles, count).to_vec()
        };
        // SAFETY: the title passes a handle or null.
        let depth = unsafe { depth.as_ref() }.copied().unwrap_or(0);
        with_state(this, |list, s| s.set_targets(list, &handles, depth));
    }
    pub(super) extern "system" fn draw(
        this: This,
        vertices: u32,
        instances: u32,
        first: u32,
        first_instance: u32,
    ) {
        super::count_draw();
        with_state(this, |list, s| {
            s.draw(list, vertices, instances, first, first_instance)
        });
    }
    pub(super) extern "system" fn dispatch(this: This, x: u32, y: u32, z: u32) {
        super::count_dispatch();
        super::drawing_next(this, &[]);
        with_state(this, |list, s| s.dispatch(list, x, y, z, 0));
    }
    /// `DispatchMesh(x, y, z)` (the PC method of List6); the title's mesh
    /// programs take `x` groups only.
    pub(super) extern "system" fn dispatch_mesh(this: This, x: u32, y: u32, z: u32) {
        super::count_draw();
        if y * z != 1 {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!(x, y, z, "a mesh dispatch with y or z groups"));
        }
        with_state(this, |list, s| s.dispatch_mesh(list, x));
    }
    /// `DispatchMeshX(x, flags, indirect arguments, payload)`.
    /// shortcut: dispatches whose group count is in GPU memory (indirect)
    /// are dropped; make them ExecuteIndirect when the title uses them.
    pub(super) extern "system" fn dispatch_mesh_x(
        this: This,
        x: u32,
        _flags: u64,
        indirect: u64,
        _payload: u64,
    ) {
        super::count_draw();
        if indirect != 0 {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!("indirect mesh dispatches dropped"));
            return;
        }
        with_state(this, |list, s| s.dispatch_mesh(list, x));
    }
    pub(super) extern "system" fn draw_indexed(
        this: This,
        indices: u32,
        instances: u32,
        first: u32,
        base: i32,
        first_instance: u32,
    ) {
        super::count_draw();
        with_state(this, |list, s| {
            s.draw_indexed(list, indices, instances, first, base, first_instance)
        });
    }
}

/// Without a host GPU every draw state call is ignored.
#[cfg(not(windows))]
mod state {
    pub(super) use super::dispatch;
    pub(super) use super::draw;
    pub(super) use super::draw as draw_indexed;
    pub(super) use super::draw as dispatch_mesh;
    pub(super) use super::draw as dispatch_mesh_x;
    pub(super) use super::ignored_state as blend_factor;
    pub(super) use super::ignored_state as compute_constant;
    pub(super) use super::ignored_state as compute_constants;
    pub(super) use super::ignored_state as compute_table;
    pub(super) use super::ignored_state as compute_view;
    pub(super) use super::ignored_state as graphics_constant;
    pub(super) use super::ignored_state as graphics_constants;
    pub(super) use super::ignored_state as graphics_table;
    pub(super) use super::ignored_state as graphics_view;
    pub(super) use super::ignored_state as heaps;
    pub(super) use super::ignored_state as index_buffer;
    pub(super) use super::ignored_state as scissors;
    pub(super) use super::ignored_state as stencil_ref;
    pub(super) use super::ignored_state as depth_bounds;
    pub(super) use super::ignored_state as targets;
    pub(super) use super::ignored_state as topology;
    pub(super) use super::ignored_state as vertex_buffers;
    pub(super) use super::ignored_state as viewports;
}

fn count_draw() {
    // (Not while [`quiet_counters`]: by default outside diagnostics builds.)
    if !quiet_counters() {
        DRAWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    // Placed in the frame by the millisecond (MUD_FRAME_WAITS, R2-B1,
    // 2026-12-06; one load when off).
    crate::framewaits::happened(crate::framewaits::Then::Draw);
}

/// `MUD_QUIET_COUNTERS` (the master plan's A7f, added 2026-12-06; off
/// unless set until 2026-12-10): the title's draws and
/// dispatches are not counted as they are recorded. Each count was an
/// atomic add on one cache line shared by every recording thread, for every
/// draw, read only by the log's "frame presented" line ([`take_counts`],
/// which then says 0). Larp counts them only in diagnostics builds (its
/// `list.rs` `count_draw`, from cnf-amd). The host's own counts of what it
/// ran (`crate::draw::drawn`, the stats line, the recorder) are not these.
///
/// On by default since 2026-12-10 outside diagnostics builds, as larp has it
/// (the user: "turn on all reccomened switches ... more fps"); `0` counts
/// them, `1` leaves them uncounted in a diagnostics build too.
pub(crate) fn quiet_counters() -> bool {
    static QUIET: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *QUIET.get_or_init(|| {
        let on = quiet_by(std::env::var_os("MUD_QUIET_COUNTERS").as_deref(), cfg!(feature = "diagnostics"));
        if on {
            tracing::info!("the title's draws and dispatches are not counted as recorded (MUD_QUIET_COUNTERS)");
        }
        on
    })
}

/// [`quiet_counters`] from the switch's value and whether this is a
/// diagnostics build: unset, quiet except in a diagnostics build. The value
/// is trimmed, as cmd's `set MUD_QUIET_COUNTERS=0 && ...` keeps the space.
fn quiet_by(value: Option<&std::ffi::OsStr>, diagnostics: bool) -> bool {
    match value {
        None => !diagnostics,
        Some(v) => v.to_string_lossy().trim() != "0",
    }
}

/// Draws of the kinds the host does not run yet (indirect, mesh), and
/// dispatches, counted per frame for the log.
/// shortcut: dropped until their shaders translate (decision 0007).
#[cfg(not(windows))]
extern "system" fn draw(_: This) {
    count_draw();
}

/// `ExecuteIndirect(signature, max count, arguments, offset, count buffer,
/// offset)`. The title's signatures (title+0x2479466, 2026-11-24)
/// hold one argument each: draw (stride 16), indexed draw (20), dispatch
/// (12), mesh dispatch (12), and the console's single-pass dispatch, type
/// 105 (stride 12: the three group counts; its flags live in the
/// signature, the title passes none), run as a plain dispatch. They run
/// through the host's indirect execution (`State::execute_indirect`).
/// shortcut: signatures that change root arguments are dropped (logged
/// once per signature).
extern "system" fn execute_indirect(
    this: This,
    signature: This,
    max: u32,
    arguments: This,
    offset: u64,
    count: This,
    count_offset: u64,
) {
    count_draw();
    let Some((stride, args)) = crate::signature::layout(signature) else {
        return;
    };
    let address = crate::resource::buffer_bytes(arguments).map(|(p, _)| p as u64 + offset);
    let counter = crate::resource::buffer_bytes(count).map(|(p, _)| p as u64 + count_offset);
    let mut ran = false;
    #[cfg(windows)]
    if let ([[kind, ..]], Some(address)) = (args, address)
        && (count.is_null() || counter.is_some())
    {
        const DISPATCH: u32 = 2;
        const DISPATCH_SINGLE: u32 = 105;
        let kind = if *kind == DISPATCH_SINGLE { DISPATCH } else { *kind };
        drawing_next(this, &[]);
        with_state(this, |list, s| {
            ran = s.execute_indirect(list, (kind, stride, max), address, counter);
        });
    } else {
        #[cfg(all(windows, feature = "diagnostics"))]
        crate::pipeline::note_why(format!(
            "indirect signature {args:?}: arguments in a buffer {}, count in a buffer {}",
            address.is_some(),
            count.is_null() || counter.is_some()
        ));
    }
    if ran {
        return;
    }
    INDIRECT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    static SEEN: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&(signature as usize)) {
        seen.push(signature as usize);
        tracing::info!(
            stride,
            ?args,
            max,
            address = ?address.map(|a| format!("{a:#x}")),
            counted = !count.is_null(),
            "indirect execution dropped (first time for this signature)"
        );
    }
}

/// Indirect executions dropped since the last call.
pub(crate) fn take_indirect() -> u64 {
    INDIRECT.swap(0, std::sync::atomic::Ordering::Relaxed)
}
static INDIRECT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn count_dispatch() {
    // (As [`count_draw`]: not while [`quiet_counters`], A7f 2026-12-06.)
    if !quiet_counters() {
        DISPATCHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    // (MUD_FRAME_WAITS, as in [`count_draw`].)
    crate::framewaits::happened(crate::framewaits::Then::Draw);
}
#[cfg(not(windows))]
extern "system" fn dispatch(_: This) {
    count_dispatch();
}
static DRAWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static DISPATCHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Draws (any kind, mesh and indirect included) and compute dispatches
/// recorded since the last call.
pub(crate) fn take_counts() -> (u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (DRAWS.swap(0, Relaxed), DISPATCHES.swap(0, Relaxed))
}

/// A GPU wait for a memory value: the list's commands after it run when
/// the 32 or 64 bits at `address` compare as asked with `reference`; a
/// 32-bit wait compares the value's bits under `mask`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ValueWait {
    address: u64,
    comparison: u32,
    reference: u64,
    wide: bool,
    mask: u32,
}

impl ValueWait {
    /// Whether the memory holds what is waited for now.
    /// shortcut: the comparison codes are taken to be the comparison
    /// functions' (1 never .. 8 always, value against reference); one not
    /// known counts as met, and so does memory that is not mapped.
    ///
    /// The value is read through the kernel, which reports memory that is
    /// not there instead of faulting (as the copies of title memory are
    /// read, `crate::host::copy_mapped`). Asking Windows first whether the
    /// memory is committed (`VirtualQuery`) walks the page tables to the
    /// end of the region: the title keeps these values in a 1.1 GB
    /// allocation (0xd00000000), where one question took about 8 ms, and a
    /// queue asks at every submission and every signal, for each queue that
    /// stands at a wait (the title has five queues). That was
    /// 1.0-2.2 s of every cutscene frame on the thread that submits (runs
    /// 36-49: "between its submissions ... kernel"; 47 of 110 looks at
    /// that thread in run 49 found it in this question).
    /// `MUD_WAIT_ASK=1` asks first, as before.
    pub(crate) fn met(&self) -> bool {
        #[cfg(all(windows, feature = "diagnostics"))]
        let started = std::time::Instant::now();
        let met = self.holds();
        #[cfg(all(windows, feature = "diagnostics"))]
        {
            use crate::copystat::{C, add};
            add(C::WaitChecks, 1);
            add(C::WaitCheckNs, started.elapsed().as_nanos() as u64);
        }
        met
    }

    fn holds(&self) -> bool {
        let bytes = if self.wide { 8 } else { 4 };
        if self.address == 0 {
            return true;
        }
        static ASK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *ASK.get_or_init(|| std::env::var_os("MUD_WAIT_ASK").is_some_and(|v| v == "1"))
            && !crate::texture::committed(self.address as *const u8, bytes)
        {
            return true;
        }
        // The low `bytes` bytes; the rest stays zero.
        let mut raw = [0u8; 8];
        if !crate::host::read_into(self.address as *const u8, &mut raw[..bytes]) {
            return true;
        }
        self.holds_for(u64::from_le_bytes(raw))
    }

    /// Where the value waited for is: address and bytes.
    #[cfg(windows)]
    pub(crate) fn place(&self) -> (usize, usize) {
        (self.address as usize, if self.wide { 8 } else { 4 })
    }

    /// Whether the wait is met with `value` at its address (its low half
    /// for a 32-bit wait).
    pub(crate) fn holds_for(&self, value: u64) -> bool {
        let (value, reference) = if self.wide {
            (value, self.reference)
        } else {
            (value & u64::from(self.mask), self.reference & 0xFFFF_FFFF)
        };
        match self.comparison {
            1 => false,
            2 => value < reference,
            3 => value == reference,
            4 => value <= reference,
            5 => value > reference,
            6 => value != reference,
            7 => value >= reference,
            _ => true,
        }
    }
}

/// The waits lists recorded since their last reset, by list.
static VALUE_WAITS: std::sync::Mutex<Vec<(usize, ValueWait)>> = std::sync::Mutex::new(Vec::new());

/// The waits of the submitted `lists` that are not met yet (taken from
/// them): what the console's GPU would stop at. The title orders work
/// between its queues this way (the title: the compute queue's
/// lighting passes wait for a value the graphics queue's depth pass writes
/// at the bottom of the pipe; run at once, they read a cleared depth
/// buffer and nothing was lit).
/// shortcut: a wait holds its whole list (and submission) back, not only
/// the commands after it.
pub(crate) fn unmet_waits(lists: &[This]) -> Vec<ValueWait> {
    let mut waits = VALUE_WAITS.lock().unwrap_or_else(|e| e.into_inner());
    let mut unmet = Vec::new();
    waits.retain(|&(list, wait)| {
        if !lists.iter().any(|&l| l as usize == list) {
            return true;
        }
        if !wait.met() {
            unmet.push(wait);
        }
        false
    });
    unmet
}

/// The waits each of the submitted `lists` recorded (taken from them),
/// met or not, at the list's first place in the submission.
#[cfg(windows)]
pub(crate) fn waits_by_list(lists: &[This]) -> Vec<Vec<ValueWait>> {
    let mut waits = VALUE_WAITS.lock().unwrap_or_else(|e| e.into_inner());
    let mut by = vec![Vec::new(); lists.len()];
    waits.retain(|&(list, wait)| {
        match lists.iter().position(|&l| l as usize == list) {
            Some(i) => {
                by[i].push(wait);
                false
            }
            None => true,
        }
    });
    by
}

fn wait_for(this: This, address: u64, comparison: u32, reference: u64, wide: bool, mask: u32) {
    let wait = ValueWait {
        address,
        comparison,
        reference,
        wide,
        mask,
    };
    static SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if SEEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 12 {
        tracing::info!(
            address = format_args!("{address:#x}"),
            comparison,
            reference,
            wide,
            met = wait.met(),
            "a list waits for a memory value"
        );
    }
    #[cfg(all(windows, feature = "diagnostics"))]
    if let Some(host) = host_list(this) {
        crate::capture::op(std::ptr::from_ref(host) as usize, || {
            format!(
                "WAIT VALUE at {address:#x} comparison {comparison} reference {reference:#x} wide {wide} met {}",
                wait.met()
            )
        });
    }
    #[cfg(windows)]
    if crate::flash::noting() {
        crate::flash::waited(wait.met());
    }
    // The list is cut here, and the wait stands before what follows.
    #[cfg(windows)]
    if crate::queue::cuts() {
        cut(this, wait);
        return;
    }
    VALUE_WAITS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((this as usize, wait));
}
/// `(address, comparison, reference, mask, flags)`: the 32 bits at
/// `address`, under `mask`, against `reference` (GDK gen9 header).
/// `MUD_WAIT_MASK=0` compares all 32 bits, as before. A mask of 0,
/// which would compare nothing (and wait forever on an equal), is taken
/// as all 32 bits too: a caller built against a layout without the mask
/// would pass its flags (usually 0) there.
extern "system" fn wait_value(
    this: This,
    address: u64,
    comparison: u32,
    reference: u32,
    mask: u32,
    _flags: u32,
) {
    static MASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let masked = *MASKED
        .get_or_init(|| std::env::var("MUD_WAIT_MASK").map_or(true, |v| v.trim() != "0"));
    let mask = if masked && mask != 0 { mask } else { u32::MAX };
    if mask != u32::MAX {
        static NOTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if NOTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 4 {
            tracing::info!(
                address = format_args!("{address:#x}"),
                comparison,
                reference,
                mask = format_args!("{mask:#x}"),
                "a list waits for a memory value under a mask (MUD_WAIT_MASK=0 ignores masks)"
            );
        }
    }
    wait_for(this, address, comparison, u64::from(reference), false, mask);
}
/// `(address, comparison, reference, flags)`: no mask on 64-bit waits.
extern "system" fn wait_value64(this: This, address: u64, comparison: u32, reference: u64) {
    wait_for(this, address, comparison, reference, true, u32::MAX);
}

/// The enhanced barriers `(group count, groups)`: buffer, texture and
/// global barriers with layouts instead of states ([`groups`] reads them).
/// Every host use of a title texture (clears, copies) moves its host copy
/// to the state it needs first, so only their ordering matters: one barrier
/// on every shader write (the title's buffer barriers order compute
/// passes), or with `MUD_PRECISE_BARRIERS=1` the barriers the groups
/// ask for ([`precise`]).
extern "system" fn barrier_groups(this: This, count: u32, groups: *const u8) {
    // Diagnostics: counted, and left out under `MUD_BARRIER_TEST=groups`.
    #[cfg(all(windows, feature = "diagnostics"))]
    if count > 0 {
        crate::copystat::add(crate::copystat::C::WaitsForGroups, 1);
        if crate::copystat::barrier_test() & 1 != 0 {
            return;
        }
    }
    #[cfg(windows)]
    if count > 0
        && let Some(list) = host_list(this)
    {
        list.note_between(crate::host::costs::BETWEEN_BARRIERS);
        use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_BARRIER;
        // Pool textures taken into use, first (`MUD_ALIAS_SHARE`).
        if crate::poolheap::on()
            // SAFETY: as below.
            && let Some(items) = unsafe { groups::items(count, groups.cast()) }
        {
            crate::poolheap::fresh(list, &items);
        }
        // (Diagnostics, `MUD_POOL_READ_FIRST`: pool textures taken from the
        // undefined layout, after the discard's own moves above.)
        #[cfg(feature = "diagnostics")]
        if crate::poolread::on()
            // SAFETY: as below.
            && let Some(items) = unsafe { groups::items(count, groups.cast()) }
        {
            crate::poolread::fresh(&items);
        }
        // SAFETY: the title's groups for this call, or ones carried
        // (`thin::rebuild`), or null.
        if !syncs::batch_pfp() || syncs::groups_hold_parser(unsafe { groups::items(count, groups.cast()) }.as_deref()) {
            with_state(this, |_, state| state.synced());
        } else {
            with_state(this, |_, state| state.waited_without_parser());
        }
        // (Not in a compute list, whose barriers may not name the drawing
        // stages: the drain, as without the switch.)
        if groups::on() && !list.compute() {
            if precise(list, count, groups.cast()) {
                return;
            }
        } else {
            list.note_barrier(if groups::on() {
                crate::host::costs::BARRIER_COMPUTE_DRAIN
            } else {
                crate::host::costs::BARRIER_OFF_DRAIN
            });
        }
        groups::drained();
        // SAFETY: the same layout; no resource named.
        let barrier = unsafe { std::mem::transmute::<Barrier, D3D12_RESOURCE_BARRIER>(UAV_BARRIER) };
        // SAFETY: an open list.
        unsafe { list.list.barriers(&[barrier]) };
    }
    #[cfg(not(windows))]
    let _ = (this, count, groups);
}

/// Whether the host takes enhanced barriers
/// (`D3D12_FEATURE_DATA_D3D12_OPTIONS12::EnhancedBarriersSupported`).
#[cfg(windows)]
fn enhanced() -> bool {
    use windows::Win32::Graphics::Direct3D12::*;
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let Some(host) = crate::host::host() else { return false };
        let mut o = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
        // SAFETY: a feature structure of its size.
        let known = unsafe {
            host.device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS12,
                (&raw mut o).cast(),
                size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS12>() as u32,
            )
        };
        let on = known.is_ok() && o.EnhancedBarriersSupported.as_bool();
        tracing::info!(enhanced = on, "the title's barrier groups are made precise (MUD_PRECISE_BARRIERS)");
        on
    })
}

/// What a title texture is on the host, for barriers on it
/// ([`groups::Texture`]); nothing is made here.
#[cfg(windows)]
fn texture_kind(resource: This) -> groups::Texture {
    if resource.is_null() || !crate::resource::is_resource(resource) {
        return groups::Texture::Missing;
    }
    if crate::resource::made_copy(resource).is_none() {
        return groups::Texture::Missing;
    }
    if crate::resource::twin(resource).is_some() {
        return groups::Texture::Twin;
    }
    if crate::resource::alias_of(resource).is_some() {
        return groups::Texture::Alias;
    }
    groups::Texture::Plain
}

/// Records the barriers `count` groups at `groups` ask for, if they can be
/// made precise (counted either way); `false`: the caller drains.
#[cfg(windows)]
fn precise(list: &crate::host::HostList, count: u32, groups: *const groups::Group) -> bool {
    use windows::Win32::Graphics::Direct3D12::*;
    let mut target_writes = false;
    // SAFETY: the title's groups for this call, or ones carried
    // (`thin::rebuild`), or null.
    let items = unsafe { groups::items(count, groups) };
    let targets_on = groups::targets() && enhanced();
    // (`MUD_DEPTH_PRECISE`, 2026-12-14: depth writes before become moves of
    // the depth textures' host copies, `groups::depth`; the rest is planned
    // as before. `depth`: the moves, and whether the call drained without.)
    let (items, depth) = match items {
        Some(all) if groups::depth::on() => {
            let (moves, rest) = groups::depth::split(&all, texture_kind);
            if rest.len() == all.len() {
                (Some(all), None)
            } else {
                let drained = matches!(groups::plan_with(&all, enhanced(), targets_on, texture_kind), groups::Plan::Drain(_));
                (Some(rest), Some((moves, drained)))
            }
        }
        other => (other, None),
    };
    if let Some((moves, _)) = &depth {
        for &(resource, state) in moves {
            ensure_state(list, resource, state);
        }
    }
    let plan = match &items {
        Some(items) if targets_on => {
            let plan = groups::plan_with(items, true, true, texture_kind);
            // (Counted: what would have been a drain for a target.)
            target_writes = matches!(plan, groups::Plan::Global(_))
                && groups::plan(items, true, texture_kind) == groups::Plan::Drain(groups::Why::Target);
            plan
        }
        Some(items) => groups::plan(items, enhanced(), texture_kind),
        None => groups::Plan::Drain(groups::Why::Uncarried),
    };
    let plan = match plan {
        // (Made valid by the plan; never recorded otherwise: a barrier the
        // runtime refuses fails the list's close.)
        groups::Plan::Global(s) if !groups::scopes_valid(&s) => groups::Plan::Drain(groups::Why::Invalid),
        groups::Plan::Global(s) => {
            let barrier = D3D12_GLOBAL_BARRIER {
                SyncBefore: D3D12_BARRIER_SYNC(s.sync_before as i32),
                SyncAfter: D3D12_BARRIER_SYNC(s.sync_after as i32),
                AccessBefore: D3D12_BARRIER_ACCESS(s.access_before as i32),
                AccessAfter: D3D12_BARRIER_ACCESS(s.access_after as i32),
            };
            // SAFETY: an open list.
            if unsafe { list.list.global(&barrier) } {
                groups::Plan::Global(s)
            } else {
                groups::Plan::Drain(groups::Why::NoList7)
            }
        }
        groups::Plan::Uav(textures) => {
            let host: Option<Vec<Barrier>> = textures
                .iter()
                .map(|&t| {
                    let copy = crate::resource::made_copy(t)?;
                    Some(Barrier {
                        first: windows::core::Interface::as_raw(&copy.texture).cast_const().cast(),
                        ..UAV_BARRIER
                    })
                })
                .collect();
            match host {
                Some(host) => {
                    const _: () = assert!(size_of::<Barrier>() == size_of::<D3D12_RESOURCE_BARRIER>());
                    // SAFETY: the same layout; borrowed pointers of host
                    // copies the title's textures hold until the list has
                    // run (as `host_barrier`'s).
                    let host = unsafe {
                        std::slice::from_raw_parts(host.as_ptr().cast::<D3D12_RESOURCE_BARRIER>(), host.len())
                    };
                    // SAFETY: an open list and live textures.
                    unsafe { list.list.barriers(host) };
                    groups::Plan::Uav(textures)
                }
                None => groups::Plan::Drain(groups::Why::Unresolved),
            }
        }
        plan => plan,
    };
    groups::count(count, &plan);
    // (Measuring: what the game asked and what we wait for, 9a.)
    if let (groups::Plan::Global(ours), Some(items)) = (&plan, &items)
        && crate::host::costs::on()
    {
        list.note_global(groups::asked(items, targets_on), *ours);
    }
    list.note_barrier(match &plan {
        groups::Plan::Nothing => crate::host::costs::BARRIER_NOTHING,
        groups::Plan::Uav(_) => crate::host::costs::BARRIER_PRECISE_UAV,
        groups::Plan::Global(_) => crate::host::costs::BARRIER_PRECISE_GLOBAL,
        groups::Plan::Drain(why) => {
            crate::host::costs::BARRIER_DRAINS + groups::Why::ALL.iter().position(|w| w == why).unwrap_or(0) as u8
        }
    });
    if target_writes && matches!(plan, groups::Plan::Global(_)) {
        groups::targets_made_global(count);
    }
    if let Some((moves, drained)) = &depth {
        groups::depth::note(moves.len(), *drained && !matches!(plan, groups::Plan::Drain(_)));
    }
    !matches!(plan, groups::Plan::Drain(_))
}

/// The bottom-of-pipe value writes `(address, value, flush, flags)`, 32 and
/// 64 bits: done when the list has run, as the GPU would. The flags are the
/// gen9 header's bottom-of-pipe write flags (`d3d12_xs.h`,
/// `D3D12XBOX_WRITE_VALUE_BOP_FLAGS`): 1 writes the GPU timestamp instead of
/// the value, 2 the system timestamp, in both widths (the 32-bit form keeps
/// the low half).
extern "system" fn write32(this: This, address: u64, value: u32, _flush: u32, flags: u32) {
    #[cfg(windows)]
    write_watch("WriteValue32", address, 4, 0);
    let what = if timestamps32() {
        bop_written(u64::from(value), flags)
    } else {
        Written::Value(u64::from(value))
    };
    defer_write(this, address, what, 4);
    if let Written::Value(value) = what {
        value_written(this, address, value);
    }
}
extern "system" fn write64(this: This, address: u64, value: u64, _flush: u32, flags: u32) {
    #[cfg(windows)]
    write_watch("WriteValue64", address, 8, 0);
    let what = bop_written(value, flags);
    defer_write(this, address, what, 8);
    if let Written::Value(value) = what {
        value_written(this, address, value);
    }
}

/// What a bottom-of-pipe write with `flags` stores.
fn bop_written(value: u64, flags: u32) -> Written {
    const GPU_TIMESTAMP: u32 = 1;
    const SYSTEM_TIMESTAMP: u32 = 2;
    match flags {
        GPU_TIMESTAMP => Written::GpuTimestamp,
        SYSTEM_TIMESTAMP => Written::SystemTimestamp,
        _ => Written::Value(value),
    }
}

/// Whether 32-bit bottom-of-pipe writes honour the timestamp flags as the
/// 64-bit ones do (`MUD_WRITE32_TIMESTAMPS`, on; `0`: they store the
/// value argument, as before, whatever the flags say).
fn timestamps32() -> bool {
    #[cfg(windows)]
    {
        crate::toggled!("MUD_WRITE32_TIMESTAMPS")
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// The title wrote a value at the bottom of the pipe (not a timestamp, not
/// a query result): listed (diagnostics), and with `MUD_CUT_WRITES=1`
/// the host list is cut right behind it, so that the value is stored when
/// the card has run the list up to there, as on the console, and not when
/// the whole list has run. Lists of other queues wait for these values
/// (the title: the compute list that builds the depth pyramid
/// waits for one, and the meshlet culling of the same frame reads that
/// pyramid). Off by default: every such write then ends a host list, and
/// each part is a submission of its own.
fn value_written(this: This, address: u64, value: u64) {
    #[cfg(windows)]
    {
        if address == 0 || this.is_null() {
            return;
        }
        #[cfg(not(feature = "diagnostics"))]
        let _ = value;
        #[cfg(feature = "diagnostics")]
        if let Some(host) = host_list(this) {
            crate::capture::op(std::ptr::from_ref(host) as usize, || {
                format!("WRITE VALUE at {address:#x} value {value:#x}")
            });
        }
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*ON.get_or_init(|| std::env::var_os("MUD_CUT_WRITES").is_some_and(|v| v == "1"))
            || !crate::queue::cuts()
        {
            return;
        }
        // SAFETY: the title passes one of our lists; a list is recorded by
        // one thread at a time and is not submitted while it records.
        let list = unsafe { &mut *this.cast_mut().cast::<List>() };
        let Some(current) = list.host.as_ref() else {
            return;
        };
        let Some(fresh) = fresh_list(current.kind()) else {
            return;
        };
        current.close();
        if let Some(done) = list.host.replace(fresh) {
            // The part so far keeps its waits; nothing stands before the
            // next one but this part itself.
            let waits = std::mem::take(&mut list.gate);
            done.set_phase(crate::host::ListPhase::Closed);
            list.earlier.push(Part { waits, host: done });
        }
        if let Some(host) = list.host.as_ref() {
            list.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .replay(host);
        }
    }
    #[cfg(not(windows))]
    let _ = (this, address, value);
}

fn defer_write(this: This, address: u64, what: Written, bytes: usize) {
    if address == 0 {
        return;
    }
    #[cfg(windows)]
    if let Some(list) = host_list(this) {
        list.defer_write(address as *mut u8, what, bytes);
        return;
    }
    let _ = this;
    // Without a host GPU nothing runs later: write now.
    what.write(address as *mut u8, bytes);
}

/// The list methods by their slot in older titles' lists (the 2020-era
/// layout): IUnknown 3, object 4, device child 1, list 1, graphics list 96
/// (59 as on PC, then console ones), then versions 1-6 (6 + 1 + 1 + 11 + 3
/// + 13): 140 slots.
const METHODS: [(usize, *const ()); 52] = [
    (0, list_query as *const ()),
    (2, list_release as *const ()),
    (7, object::parent_device as *const ()),      // 0x38
    (8, list_type as *const ()),                  // 0x40
    (9, close as *const ()),                      // 0x48
    (10, reset as *const ()),                     // 0x50
    (12, state::draw as *const ()),               // 0x60 instanced
    (13, state::draw_indexed as *const ()),       // 0x68 indexed
    (14, state::dispatch as *const ()),           // 0x70
    (15, copy_buffer_region as *const ()),        // 0x78
    (16, copy_texture_region as *const ()),       // 0x80
    (17, copy_resource as *const ()),             // 0x88
    (19, resolve as *const ()),                   // 0x98
    (20, state::topology as *const ()),           // 0xa0
    (21, state::viewports as *const ()),          // 0xa8
    (22, state::scissors as *const ()),           // 0xb0
    (23, state::blend_factor as *const ()),       // 0xb8
    (24, state::stencil_ref as *const ()),        // 0xc0
    (25, set_pipeline as *const ()),              // 0xc8
    (26, barrier as *const ()),                   // 0xd0
    (32, state::heaps as *const ()),              // 0x100
    (33, ignored_state as *const ()),             // 0x108 compute root signature
    (34, ignored_state as *const ()),             // 0x110 graphics root signature
    (35, state::compute_table as *const ()),      // 0x118
    (36, state::graphics_table as *const ()),     // 0x120
    (37, state::compute_constant as *const ()),   // 0x128
    (38, state::graphics_constant as *const ()),  // 0x130
    (39, state::compute_constants as *const ()),  // 0x138
    (40, state::graphics_constants as *const ()), // 0x140
    (41, state::compute_view as *const ()),       // 0x148 CBV
    (42, state::graphics_view as *const ()),      // 0x150 CBV
    (43, state::compute_view as *const ()),       // 0x158 SRV
    (44, state::graphics_view as *const ()),      // 0x160 SRV
    (45, state::compute_view as *const ()),       // 0x168 UAV
    (46, state::graphics_view as *const ()),      // 0x170 UAV
    (47, state::index_buffer as *const ()),       // 0x178
    (48, state::vertex_buffers as *const ()),     // 0x180
    (50, state::targets as *const ()),            // 0x190
    (51, clear_dsv as *const ()),                 // 0x198
    (52, clear_rtv as *const ()),                 // 0x1a0
    (59, execute_indirect as *const ()),          // 0x1d8 indirect
    (60, copy_memory as *const ()),               // 0x1e0
    (68, state::depth_bounds as *const ()),       // 0x220 depth bounds
    (69, write32 as *const ()),                   // 0x228
    (70, write64 as *const ()),                   // 0x230
    (71, wait_value as *const ()),                // 0x238, 32 bits
    (72, wait_value64 as *const ()),              // 0x240, 64 bits
    (73, ignored_state as *const ()),             // 0x248 pixel shader depth order
    (83, copy_texture_region_x as *const ()),     // 0x298
    (84, copy_resource_x as *const ()),           // 0x2a0
    (124, shading_rate as *const ()),             // 0x3e0 shading rate (counted)
    (127, state::dispatch_mesh as *const ()),     // 0x3f8 mesh dispatch
];
/// The rest of [`METHODS`], kept apart only to stay readable.
const MORE_METHODS: [(usize, *const ()); 9] = [
    (28, query_mark as *const ()),             // 0xe0 BeginQuery
    (29, query_mark as *const ()),             // 0xe8 EndQuery
    (30, resolve_queries as *const ()),        // 0xf0
    (78, dispatch_x as *const ()),             // 0x270
    (98, state::dispatch_mesh_x as *const ()), // 0x310
    (99, driver_hint as *const ()),            // 0x318
    // Pipeline syncs at the top and bottom of the pipe, 0x408 and 0x410.
    (129, sync as *const ()),
    (130, sync as *const ()),
    (137, reset_x as *const ()), // 0x448
];

/// Newer titles' lists have two more methods in the console part of the
/// base list, after the clears (0x198/0x1a0 as before) and before
/// ExecuteIndirect, which moved from 0x1d8 to 0x1e8: every slot from 0x1d8
/// on is two later (taken here as starting exactly at 0x1d8). Inferred from
/// The title's call shapes: ExecuteIndirect 0x1e8, bottom-of-pipe
/// writes 0x238/0x240, waits 0x248/0x250, depth bounds 0x230, shading rate
/// 0x3f0/0x400, syncs 0x418/0x420, ResetX 0x458 (asserts on failure).
const fn newer_slot(slot: usize) -> usize {
    if slot >= 59 { slot + 2 } else { slot }
}

/// Methods only newer titles' lists have. 0x490: the enhanced barrier
/// `(group count, groups)`, with 16-byte groups `(type, count, barriers)`
/// and 40-byte buffer barriers (title+0x95e0 builds them; the PC's layouts,
/// [`groups`]). 0x470 `(u64)`,
/// called from the title's state flush with its result unused.
/// shortcut: 0x470's purpose is unknown; ignored until a title shows it
/// matters.
const NEWER_METHODS: [(usize, *const ()); 3] = [
    (142, ignored_state as *const ()),
    (146, barrier_groups as *const ()),
    (148, allocate_upload as *const ()),
];

const fn list_table(newer: bool) -> [*const (); 160] {
    let mut f = object::d3d12_object(object::missing_table::<LIST, 160>());
    let mut i = 0;
    while i < METHODS.len() + MORE_METHODS.len() {
        let (slot, method) = if i < METHODS.len() {
            METHODS[i]
        } else {
            MORE_METHODS[i - METHODS.len()]
        };
        f[if newer { newer_slot(slot) } else { slot }] = method;
        i += 1;
    }
    let mut i = 0;
    while newer && i < NEWER_METHODS.len() {
        f[NEWER_METHODS[i].0] = NEWER_METHODS[i].1;
        i += 1;
    }
    f
}

/// Every slot up to the limit exists and logs, for the methods newer
/// titles add.
static LIST_FUNCTIONS: Table<160> = Table(list_table(false));
static NEWER_LIST_FUNCTIONS: Table<160> = Table(list_table(true));
/// Of lists whose calls are written down.
#[cfg(windows)]
static THIN_FUNCTIONS: Table<160> = Table(thin::table(false));
#[cfg(windows)]
static NEWER_THIN_FUNCTIONS: Table<160> = Table(thin::table(true));

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::slot;

    /// The draw counters are quiet unless asked for or in a diagnostics build
    /// (2026-12-10).
    #[test]
    fn the_draw_counters_are_quiet_by_default_outside_diagnostics() {
        use std::ffi::OsStr;
        assert!(quiet_by(None, false));
        assert!(!quiet_by(None, true));
        assert!(!quiet_by(Some(OsStr::new("0")), false));
        assert!(!quiet_by(Some(OsStr::new("0 ")), false));
        assert!(quiet_by(Some(OsStr::new("1")), true));
    }

    /// A 32-bit wait compares the bits under its mask; 64-bit ones have none.
    #[test]
    fn value_waits_compare_under_their_mask() {
        let wait = ValueWait {
            address: 0,
            comparison: 3,
            reference: 0x5,
            wide: false,
            mask: 0xff,
        };
        assert!(wait.holds_for(0xab05));
        assert!(!wait.holds_for(0xab06));
        let ge = ValueWait {
            comparison: 7,
            reference: 0x10,
            mask: 0xffff,
            ..wait
        };
        // The high half is someone else's; it does not make the value larger.
        assert!(!ge.holds_for(0x7fff_0001));
        assert!(ge.holds_for(0x0000_0011));
        let wide = ValueWait {
            wide: true,
            mask: u32::MAX,
            reference: 0x1_0000_0000,
            ..ge
        };
        assert!(wide.holds_for(0x1_0000_0000));
    }

    #[test]
    fn every_inline_command_falls_back_to_the_table() {
        let null = std::ptr::null();
        let mut allocator = null;
        assert_eq!(
            create_allocator(null, 0, &ALLOCATOR_IIDS[0], &mut allocator),
            S_OK
        );
        let mut list = null;
        let hr = create_list(null, 0, 0, allocator, null, &LIST_IIDS[1], &mut list);
        assert_eq!(hr, S_OK);
        // What the title's inline draw checks: put < draw limit.
        // SAFETY: the list is 0x560 bytes.
        let (put, draw_limit, api_limit) = unsafe {
            let at = |o: usize| list.cast::<u8>().add(o).cast::<u64>().read();
            (at(0x18), at(0x28), at(0x30))
        };
        assert!(put >= draw_limit && put >= api_limit);
        // The console's ID3D12GraphicsCommandList6, as the title asks.
        let mut same = null;
        assert_eq!(list_query(list, &LIST_IIDS[7], &mut same), S_OK);
        assert_eq!(same, list);
        assert_eq!(slot::<extern "system" fn(This) -> u32>(list, 0x10)(list), 1);
        assert_eq!(slot::<extern "system" fn(This) -> u32>(list, 0x40)(list), 0);
        assert_eq!(
            slot::<extern "system" fn(This) -> HRESULT>(list, 0x48)(list),
            S_OK
        );
        // List-owned upload memory: aligned, writable, gone at reset.
        let p = allocate_upload(list, 40, 0x100);
        assert!(!p.is_null() && (p as usize).is_multiple_of(0x100));
        // SAFETY: 40 bytes were handed out.
        unsafe { p.write_bytes(0xab, 40) };
        assert!(allocate_upload(list, 8, 0x30).is_null(), "not a power of two");
        // The arguments are 32-bit: what the caller leaves in the upper
        // halves of the registers is not read.
        #[cfg(target_arch = "x86_64")]
        {
            type Wide = extern "system" fn(This, u64, u64) -> *mut u8;
            // SAFETY: the same calling convention; on x86-64 the 32-bit
            // arguments are the low halves of the registers passed.
            let wide: Wide = unsafe { std::mem::transmute(allocate_upload as *const ()) };
            let p = wide(list, 0xdead_beef_0000_0028, 0x1234_5678_0000_0100);
            assert!(!p.is_null() && (p as usize).is_multiple_of(0x100));
        }
        assert_eq!(reset(list, allocator, null), S_OK);
        // SAFETY: the list is ours.
        assert!(unsafe { &(*list.cast::<List>()).uploads }.lock().unwrap().is_empty());
        let release = |o: This| slot::<extern "system" fn(This) -> u32>(o, 0x10)(o);
        assert_eq!(release(list), 0);
        assert_eq!(release(allocator), 0);
    }

    /// Bottom-of-pipe writes with a timestamp flag store a timestamp in
    /// both widths, not the value argument; without a flag, the value.
    #[test]
    fn bottom_of_pipe_writes_honour_the_timestamp_flags() {
        const SENTINEL: u32 = 0x5eed_f00d;
        let null = std::ptr::null();
        let mut word = 0u32;
        write32(null, (&raw mut word) as u64, SENTINEL, 0, 0);
        assert_eq!(word, SENTINEL);
        for flags in [1, 2] {
            word = 0;
            write32(null, (&raw mut word) as u64, SENTINEL, 0, flags);
            assert_ne!(word, SENTINEL, "flags {flags}");
        }
        let mut wide = 0u64;
        write64(null, (&raw mut wide) as u64, u64::from(SENTINEL), 0, 2);
        assert_ne!(wide, u64::from(SENTINEL));
        // Unknown flags store the value.
        assert!(matches!(bop_written(7, 3), Written::Value(7)));
    }

    /// An offset near `u64::MAX` must not overflow and write outside the
    /// query destination buffer.
    #[test]
    fn resolve_queries_rejects_overflowing_offset() {
        let null = std::ptr::null();
        let mut allocator = null;
        assert_eq!(
            create_allocator(null, 0, &ALLOCATOR_IIDS[0], &mut allocator),
            S_OK
        );
        let mut list = null;
        assert_eq!(
            create_list(null, 0, 0, allocator, null, &LIST_IIDS[1], &mut list),
            S_OK
        );
        let buffer = crate::resource::test_buffer(64);
        // Used to overflow `offset + count * 8` (panic in debug, wrap in release).
        resolve_queries(list, null, 0, 0, 2, buffer, u64::MAX - 8);
        let release = |o: This| slot::<extern "system" fn(This) -> u32>(o, 0x10)(o);
        for object in [buffer, list, allocator] {
            assert_eq!(release(object), 0);
        }
    }
}
