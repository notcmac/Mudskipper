//! The title's compute on a compute queue of the card's own
//! (`MUD_COMPUTE_QUEUE`; off by default: every list on the one drawing
//! queue, as before). docs: the combined GPU plan, system 3 (C1/G5).
//!
//! **Verdict on walks (2026-12-11): kept off.** With the game's async
//! compute on (`MUD_RECORD_THREADS=5`, which it needs, with
//! `MUD_COMPUTE_QUEUE=2`), five walks in the user's FSR mode ran 36-38 fps
//! against 46-48 without (AQ0-AQ1b: play-1796994280, -4542, -4800 with
//! `MUD_JOIN_QUEUES=1`, -5055, -5307). The game then submits about 4 times
//! as often (33-38 submissions a frame against 8-9), and our line, already
//! the limit in walks, pays per submission:
//! - line worked 19.7-19.8 ms a frame against 15.9-17.1;
//! - choosing 2.7-2.9 ms against 1.5;
//! - the lists' steps 8.4 ms against 6.2-6.7;
//! - the write-watch asking 5.4-5.6 ms against 4.2-4.4;
//! - the twin's syncs (one per title submit) 18-20 a frame against 7-8,
//!   with our side's wait for its copier 4.1-4.5 ms against 2.1-2.6;
//! - the line stood idle 0.1 ms a frame (saturated) against 0.5-1.6.
//!
//! The card's time rose too, 18.9-19.3 ms against 16.9-17.4. Joining the
//! queues' passes (`MUD_JOIN_QUEUES`) did not win it back. The compute
//! queue alone (without `MUD_RECORD_THREADS=5`) has nothing to move: with
//! more recording threads the game's async compute is off.
//!
//! The title has a compute queue of its own (`queue.rs`, `{COMPUTE, pipe
//! 1}`), and today all of its work goes to our one drawing queue in the
//! line's order. With the switch on, the lists of the title's compute lists
//! are compute lists of the card's ([`list_type`]), and a call's lists go to
//! the queue of their type in their order ([`execute`]): each stretch of
//! compute lists waits on the card for the drawing queue's work ahead of it.
//!
//! A title list goes there only after a trial ([`next_type`]): its first
//! [`TRIAL`] recordings are drawing lists as before, and only a list that
//! touched no depth texture in them (a copy of one, or shaders writing one
//! through its colour twin: the twin goes back into the depth texture with
//! a copy and a draw, which only the drawing queue does) is a compute list
//! from then on. One that does so later all the same ([`mark`]) is cut there
//! (`list.rs`, `drawing_next`): what it recorded so far stays a compute
//! list, the title's calls go on in a drawing list that runs right behind
//! it and is handed the twins ([`HostList::hand_twins`]), and the list stays
//! a drawing list for good. In a compute list the states only the drawing
//! queue knows are left out ([`compute_state`]: a shader resource is read
//! there as a non-pixel one).
//!
//! Stage 1 (`=1`): the drawing queue waits for each stretch before anything
//! after it, whoever sends that, so the card runs everything in the one
//! queue's order exactly and the pictures are the same. It checks the
//! compute lists and the hand-offs; it saves nothing yet. The host fence
//! and everything that waits on it stay as they are: it is signalled on the
//! drawing queue, behind the waits.
//!
//! Stage 2 (`=2`): the overlap. A stretch of compute lists still waits for
//! the drawing queue's work ahead of it, so it never runs ahead of earlier
//! drawing; but the drawing queue waits for the compute queue only where
//! something ties the two ([`plan_send`]): a texture both use, a copy in
//! the card's memory both use (ours: what is sent up, the compare), one of
//! the title's waits met by work still on the card ([`met_in_air`]), what
//! our card steps read that compute work still on the card may write, the
//! switches that count on one order (all of it), and in
//! one submission a list behind its compute lists that is not free of them
//! ([`execute`]). The title's own waits for values and fences are kept as
//! before: the host fence is signalled on a third queue that waits for both
//! ([`signal`]), so "the fence at v" still means every submission up to v
//! ran, for the line, the pools and every reuse that waits on it.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;

use super::{Host, HostList, TwinUse};

/// The stage (`MUD_COMPUTE_QUEUE`): 0 off, 1 the compute queue in the one
/// queue's order, 2 the compute queue beside the drawing queue.
pub(crate) fn stage() -> u8 {
    static STAGE: OnceLock<u8> = OnceLock::new();
    *STAGE.get_or_init(|| stage_of(std::env::var("MUD_COMPUTE_QUEUE").ok().as_deref()))
}

fn stage_of(value: Option<&str>) -> u8 {
    match value.map(str::trim) {
        Some("1") => 1,
        Some("2") => 2,
        _ => 0,
    }
}

/// The compute queue, and the fences between it and the drawing queue.
struct Cq {
    queue: ID3D12CommandQueue,
    /// With stage 2: a compute queue with no work of its own that signals
    /// the host fence behind both ([`signal`]).
    join: ID3D12CommandQueue,
    /// Signalled on the drawing queue ahead of a stretch of compute lists.
    ahead: ID3D12Fence,
    /// Signalled on the compute queue behind a stretch.
    done: ID3D12Fence,
    /// The fences' values; held while a call's lists go to the queues, so
    /// that nothing goes to the drawing queue between a stretch's hand-offs
    /// ([`excluded`]).
    values: Mutex<Values>,
}

// SAFETY: D3D12 queues and fences are free-threaded.
unsafe impl Send for Cq {}
// SAFETY: as `Send`.
unsafe impl Sync for Cq {}

static CQ: OnceLock<Option<Cq>> = OnceLock::new();

/// The compute queue, made on first use if the switch is on (and none if it
/// could not be: then every list stays a drawing list).
fn made(device: &ID3D12Device) -> Option<&'static Cq> {
    if stage() == 0 {
        return None;
    }
    CQ.get_or_init(|| {
        // SAFETY: plain object creation.
        let made = unsafe {
            (|| -> windows::core::Result<Cq> {
                Ok(Cq {
                    queue: device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_COMPUTE,
                        Priority: D3D12_COMMAND_QUEUE_PRIORITY_NORMAL.0,
                        ..Default::default()
                    })?,
                    join: device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_COMPUTE,
                        Priority: D3D12_COMMAND_QUEUE_PRIORITY_NORMAL.0,
                        ..Default::default()
                    })?,
                    ahead: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                    done: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                    values: Mutex::default(),
                })
            })()
        };
        match made {
            Ok(cq) => {
                super::loss::watch("the compute queue (its done fence)", &cq.done);
                tracing::info!(stage = stage(), "the title's compute lists go to a compute queue of the card's (MUD_COMPUTE_QUEUE)");
                Some(cq)
            }
            Err(e) => {
                tracing::warn!(error = %e, "no compute queue: the title's compute stays on the drawing queue (MUD_COMPUTE_QUEUE)");
                None
            }
        }
    })
    .as_ref()
}

/// A type of host list.
pub(crate) type Kind = D3D12_COMMAND_LIST_TYPE;

/// Drawing lists' type: every host list's with the switch off.
pub(crate) const DRAWING: Kind = D3D12_COMMAND_LIST_TYPE_DIRECT;

/// The recordings a title compute list makes as a drawing list first.
const TRIAL: u8 = 3;

/// A title list's trial: its clean recordings so far, or `None` once one
/// touched a depth texture (a drawing list for good).
static TRIALS: Mutex<Option<HashMap<usize, Option<u8>>>> = Mutex::new(None);

/// Where a title list's trial stands after a recording of it, `clean` or
/// not.
fn tried(was: Option<Option<u8>>, clean: bool) -> Option<u8> {
    match was {
        Some(None) => None,
        _ if !clean => None,
        Some(Some(n)) => Some(n.saturating_add(1)),
        None => Some(1),
    }
}

/// Whether a list with that trial is a compute list.
fn passed(trial: Option<u8>) -> bool {
    trial.is_some_and(|n| n >= TRIAL)
}

/// Whether title compute lists may be compute lists here: the switch on
/// and the queue made. (With `MUD_PRECISE_BARRIERS` a compute list's
/// barrier groups are drained as without it: `list.rs`.)
fn eligible() -> bool {
    stage() > 0 && crate::host::host().and_then(|h| made(&h.device)).is_some()
}

/// The type of host list title list `this` of `kind` (0 drawing, 2
/// compute) records into next, its last recording taken: `clean` if that
/// touched no depth texture ([`mark`]).
pub(crate) fn next_type(this: usize, kind: u32, clean: bool) -> D3D12_COMMAND_LIST_TYPE {
    if kind != 2 || !eligible() {
        return D3D12_COMMAND_LIST_TYPE_DIRECT;
    }
    let mut trials = TRIALS.lock().unwrap_or_else(|e| e.into_inner());
    let trials = trials.get_or_insert_with(HashMap::new);
    let was = trials.get(&this).copied();
    let now = tried(was, clean);
    trials.insert(this, now);
    if was.is_some_and(passed) && now.is_none() {
        COUNTS[KEPT_OFF].fetch_add(1, Relaxed);
    }
    if passed(now) { D3D12_COMMAND_LIST_TYPE_COMPUTE } else { D3D12_COMMAND_LIST_TYPE_DIRECT }
}

/// The type title list `title` of `kind` records into now, by its trial
/// so far (for a thin list's back list: `list.rs`, `fit_back`).
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn wanted(title: usize, kind: u32) -> D3D12_COMMAND_LIST_TYPE {
    if kind != 2 || !eligible() {
        return D3D12_COMMAND_LIST_TYPE_DIRECT;
    }
    let trials = TRIALS.lock().unwrap_or_else(|e| e.into_inner());
    let trial = trials.as_ref().and_then(|t| t.get(&title).copied()).flatten();
    if passed(trial) { D3D12_COMMAND_LIST_TYPE_COMPUTE } else { D3D12_COMMAND_LIST_TYPE_DIRECT }
}

/// Thin lists' back lists (`list/thin.rs`) by the title list whose
/// recording each holds now: a back list's trial is that list's.
static BACKS: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);

/// Back list `back` holds a recording of title list `title`.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn assign(back: usize, title: usize) {
    BACKS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(back, title);
}

/// The title list whose trial list `list` goes by: the one a back list
/// holds a recording of, else itself.
pub(crate) fn title_of(list: usize) -> usize {
    if stage() == 0 {
        return list;
    }
    BACKS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|b| b.get(&list).copied()).unwrap_or(list)
}

/// Title list `this` is let go: its trial with it (an address used again
/// is another list).
pub(crate) fn forget(this: usize) {
    if stage() > 0
        && let Some(trials) = TRIALS.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
    {
        trials.remove(&this);
    }
}

/// Host lists (by their card list) that touched a depth texture since they
/// were taken: [`mark`].
static MARKS: Mutex<Option<HashSet<usize>>> = Mutex::new(None);
/// How many [`MARKS`] holds, read without the lock.
static MARKED: AtomicUsize = AtomicUsize::new(0);

fn key(host: &HostList) -> usize {
    windows::core::Interface::as_raw(&*host.list) as usize
}

/// `host` touched a depth texture (a copy of one, or shaders writing one
/// through its twin): its title list fails its trial, and a compute list is
/// cut before the title's next dispatch, copy or close.
pub(crate) fn mark(host: &HostList) {
    if stage() == 0 {
        return;
    }
    let mut marks = MARKS.lock().unwrap_or_else(|e| e.into_inner());
    let marks = marks.get_or_insert_with(HashSet::new);
    marks.insert(key(host));
    MARKED.store(marks.len(), Relaxed);
}

/// Whether `host` was marked ([`mark`]); with `take`, no more.
pub(crate) fn marked(host: &HostList, take: bool) -> bool {
    if MARKED.load(Relaxed) == 0 {
        return false;
    }
    let mut marks = MARKS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(marks) = marks.as_mut() else { return false };
    let was = if take { marks.remove(&key(host)) } else { marks.contains(&key(host)) };
    MARKED.store(marks.len(), Relaxed);
    was
}

/// Whether title resource `resource` has a depth texture as its host copy.
pub(crate) fn is_depth(resource: crate::object::This) -> bool {
    const ALLOW_DEPTH_STENCIL: u32 = 0x2;
    crate::resource::host_copy_with(resource, |t| t.flags() & ALLOW_DEPTH_STENCIL != 0) == Some(true)
}

// This thread's host lists are made of this type ([`making_as`]).
thread_local! {
    static MAKING: Cell<D3D12_COMMAND_LIST_TYPE> = const { Cell::new(D3D12_COMMAND_LIST_TYPE_DIRECT) };
}

/// The type `Host::make_list` makes a list of on this thread: drawing,
/// unless [`making_as`] says otherwise.
pub(super) fn making() -> D3D12_COMMAND_LIST_TYPE {
    MAKING.get()
}

/// `make` with this thread's host lists made of type `kind`.
pub(crate) fn making_as<T>(kind: D3D12_COMMAND_LIST_TYPE, make: impl FnOnce() -> T) -> T {
    let was = MAKING.replace(kind);
    let made = make();
    MAKING.set(was);
    made
}

/// A host texture state as a compute list may name it: without the states
/// only the drawing queue knows (index buffer, render target, depth, pixel
/// shader resource, stream out, resolve, shading rate). A read that was
/// only of those is a non-pixel shader read; a write, the common state.
pub(crate) fn compute_state(state: u32) -> u32 {
    const DRAWING: u32 = 0x2 | 0x4 | 0x10 | 0x20 | 0x80 | 0x100 | 0x1000 | 0x2000 | 0x100_0000;
    const READS: u32 = 0x2 | 0x20 | 0x80 | 0x2000;
    const NON_PIXEL_SHADER_RESOURCE: u32 = 0x40;
    match state & !DRAWING {
        0 if state & READS != 0 => NON_PIXEL_SHADER_RESOURCE,
        left => left,
    }
}

impl HostList {
    /// Whether this is a compute list (`MUD_COMPUTE_QUEUE`).
    pub(crate) fn compute(&self) -> bool {
        // SAFETY: a plain query.
        stage() > 0 && unsafe { self.list.GetType() } == D3D12_COMMAND_LIST_TYPE_COMPUTE
    }

    /// The type of this list.
    pub(crate) fn kind(&self) -> D3D12_COMMAND_LIST_TYPE {
        // SAFETY: a plain query.
        unsafe { self.list.GetType() }
    }

    /// `state` as this list may name it ([`compute_state`] in a compute
    /// list).
    pub(crate) fn for_queue(&self, state: u32) -> u32 {
        if self.compute() { compute_state(state) } else { state }
    }

    /// The list that runs right behind this one takes on its twins: what
    /// shaders wrote to them goes into the depth textures there. The sides
    /// are as this list leaves them, with nothing to bring up to date ahead
    /// of that list.
    pub(crate) fn hand_twins(&self, to: &HostList) {
        let twins = self.twins.lock().unwrap_or_else(|e| e.into_inner());
        let mut theirs = to.twins.lock().unwrap_or_else(|e| e.into_inner());
        for (at, u) in twins.iter() {
            theirs.insert(
                *at,
                TwinUse {
                    depth: u.depth.clone(),
                    twin: u.twin.clone(),
                    needs: [false; 2],
                    behind: u.behind,
                    writing: false,
                    late: u.late,
                },
            );
        }
        drop(theirs);
        to.changed_something();
    }
}

/// In a compute list: what only the drawing queue can do is not recorded
/// (counted; the cut before the title's next call should have left the
/// list before it). `true`: leave it out.
pub(super) fn refuse(host: &HostList) -> bool {
    let refused = host.compute();
    if refused {
        COUNTS[REFUSED].fetch_add(1, Relaxed);
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!("a compute list was asked for a depth copy or pass: left out (MUD_COMPUTE_QUEUE)"));
    }
    refused
}

/// A compute list cut where it touched a depth texture (`list.rs`).
pub(crate) fn split() {
    COUNTS[SPLITS].fetch_add(1, Relaxed);
}

/// Title compute lists that passed their trial and touched a depth texture
/// afterwards; compute lists cut so; depth work left out of one.
const KEPT_OFF: usize = 0;
const SPLITS: usize = 1;
const REFUSED: usize = 2;
static COUNTS: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// The fences' last values, and with stage 2 what the drawing queue
/// waited for.
#[derive(Default)]
pub(super) struct Values {
    /// The last values given `ahead` and `done`.
    ahead: u64,
    done: u64,
    /// The `done` value the drawing queue last waited for (stage 2).
    waited: u64,
    /// The submission whose lists go now, and whether a stretch of its
    /// compute lists went since the drawing queue last waited for them.
    value: u64,
    since: bool,
    /// Its need from [`plan_send`] not given yet: up to which submission
    /// the drawing queue waits for the compute queue, and why.
    need: Option<(u64, usize)>,
    /// Its lists that need not wait for its compute lists ahead of them;
    /// its preludes and title lists (for the recording).
    free: Vec<usize>,
    preludes: Vec<usize>,
    titles: Vec<usize>,
    checks: Vec<usize>,
    /// The `done` value behind each recent submission's compute lists, in
    /// order; and that of the last one let go from there.
    sent: VecDeque<(u64, u64)>,
    floor: u64,
}

impl Values {
    /// The `done` value behind the compute lists of every submission up to
    /// `upto` (`u64::MAX`: all so far).
    fn behind(&self, upto: u64) -> u64 {
        if upto == u64::MAX {
            return self.done;
        }
        self.sent.iter().rev().find(|(value, _)| *value <= upto).map_or(self.floor, |(_, done)| *done)
    }

    /// Submission `value`'s compute lists so far end at `done`.
    fn note(&mut self, value: u64, done: u64) {
        match self.sent.back_mut() {
            Some(last) if last.0 == value => last.1 = done,
            _ => self.sent.push_back((value, done)),
        }
        while self.sent.len() > 1024 {
            if let Some((_, done)) = self.sent.pop_front() {
                self.floor = done;
            }
        }
    }
}

fn values(cq: &Cq) -> MutexGuard<'_, Values> {
    cq.values.lock().unwrap_or_else(|e| e.into_inner())
}

/// Held while something goes to the drawing queue that must not come
/// between a stretch of compute lists and the drawing queue's wait for it
/// (a fetch of pieces, which runs behind exactly what is on the queue).
/// Stage 1 only: with stage 2 that waits as it needs ([`fetch`]).
pub(super) fn excluded() -> Option<MutexGuard<'static, Values>> {
    if stage() >= 2 {
        return None;
    }
    CQ.get()?.as_ref().map(values)
}

/// Stretches of compute lists sent, and their lists.
static SENT: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Why the drawing queue waited for the compute queue (stage 2): a list
/// of the same submission behind its compute lists; a texture or a copy
/// in the card's memory a compute submission in the air uses too; one of
/// the title's waits met by work still on the card; everything before
/// (our own steps, a submission sent without a plan, the order of the
/// title's compute queue); a fetch of pieces. And the stretches of
/// drawing lists that went with none while compute lists could still run.
/// Then of those in one submission, those at a state list and at a title
/// list; of those for everything, those without a plan and for the order
/// of the title's compute queue (the rest for our own steps or a switch).
const WITHIN: usize = 0;
const TEXTURES: usize = 1;
const MEMORY: usize = 2;
const MET: usize = 3;
const ALL: usize = 4;
const FETCH: usize = 5;
const BESIDE: usize = 6;
const AT_PRELUDE: usize = 7;
const AT_TITLE: usize = 8;
const NO_PLAN: usize = 9;
const ORDER: usize = 10;
/// Of those in one submission, at our compare after the lists; and waits
/// for our card steps' reads (`card_steps`).
const AT_CHECK: usize = 11;
const STEPS: usize = 12;
static WAITS: [AtomicU64; 13] = [const { AtomicU64::new(0) }; 13];

/// Counts a wait for `why` ([`NO_PLAN`] and [`ORDER`] are [`ALL`] too).
fn waited(why: usize) {
    WAITS[why].fetch_add(1, Relaxed);
    if matches!(why, NO_PLAN | ORDER) {
        WAITS[ALL].fetch_add(1, Relaxed);
    }
}

/// So far (for the recording): stretches of compute lists sent, their
/// lists, title lists kept off the compute queue after their trial, compute
/// lists cut at a depth texture, depth work left out of one; then the
/// drawing queue's waits by why (stage 2), its stretches beside compute
/// lists without a wait, and the parts of the waits ([`AT_PRELUDE`]).
pub(crate) fn sent() -> [u64; 18] {
    let mut out = [0; 18];
    out[0] = SENT[0].load(Relaxed);
    out[1] = SENT[1].load(Relaxed);
    for (o, c) in out[2..5].iter_mut().zip(&COUNTS) {
        *o = c.load(Relaxed);
    }
    for (o, w) in out[5..].iter_mut().zip(&WAITS) {
        *o = w.load(Relaxed);
    }
    out
}

fn is_compute(list: &Option<ID3D12CommandList>) -> bool {
    // SAFETY: a plain query of a live list.
    list.as_ref().is_some_and(|l| unsafe { l.GetType() } == D3D12_COMMAND_LIST_TYPE_COMPUTE)
}

fn raw(list: &Option<ID3D12CommandList>) -> usize {
    list.as_ref().map_or(0, |l| windows::core::Interface::as_raw(l) as usize)
}

/// Where each stretch of lists of one type ends, and whether it is of
/// compute lists.
fn stretches(compute: &[bool]) -> Vec<(usize, bool)> {
    let mut out: Vec<(usize, bool)> = Vec::new();
    for (i, &c) in compute.iter().enumerate() {
        match out.last_mut() {
            Some((end, was)) if *was == c => *end = i + 1,
            _ => out.push((i + 1, c)),
        }
    }
    out
}

/// What a submission's lists use that a compute submission still on the
/// card may use too (stage 2), gathered as its lists are prepared
/// (`Host::submit`).
#[derive(Default)]
pub(super) struct Shape {
    /// Host textures (`Arc` addresses) its lists and their preludes name.
    textures: Vec<usize>,
    /// Those of its compute lists so far.
    of_compute: HashSet<usize>,
    /// Preludes that name none of those of the compute lists ahead.
    free: Vec<usize>,
    /// Every prelude, and the title lists (for the recording).
    preludes: Vec<usize>,
    titles: Vec<usize>,
    /// Whether it has compute lists, drawing lists, and whether its last
    /// is a compute list.
    compute: bool,
    drawing: bool,
    tail: bool,
}

impl Shape {
    /// Run `list` with `prelude` ahead of it, which brings up `uploads`.
    pub(super) fn run(&mut self, list: &HostList, uploads: &[(crate::texture::PreludeUpload, bool)], prelude: Option<&ID3D12CommandList>) {
        if stage() < 2 {
            return;
        }
        let mut textures: Vec<usize> = list.states.lock().unwrap_or_else(|e| e.into_inner()).keys().copied().collect();
        for u in list.twins.lock().unwrap_or_else(|e| e.into_inner()).values() {
            textures.push(std::sync::Arc::as_ptr(&u.depth) as usize);
            textures.push(std::sync::Arc::as_ptr(&u.twin.colour) as usize);
        }
        textures.extend(uploads.iter().map(|(u, _)| std::sync::Arc::as_ptr(&u.copy) as usize));
        if let Some(p) = prelude {
            let p = windows::core::Interface::as_raw(p) as usize;
            self.preludes.push(p);
            if !textures.iter().any(|t| self.of_compute.contains(t)) {
                self.free.push(p);
            }
        }
        if let Ok(l) = windows::core::Interface::cast::<ID3D12CommandList>(&*list.list) {
            self.titles.push(windows::core::Interface::as_raw(&l) as usize);
        }
        let compute = list.compute();
        if compute {
            self.of_compute.extend(textures.iter().copied());
        }
        self.compute |= compute;
        self.drawing |= !compute;
        self.tail = compute;
        self.textures.extend(textures);
    }

    /// Whether its last list is a compute list: the compare after it is one
    /// too (`Host::card_before`).
    pub(super) fn tail(&self) -> bool {
        self.tail
    }
}

/// What compute submissions that may still be on the card use: each
/// texture and copy in the card's memory by the newest that uses it; and
/// each planned submission's need ([`plan_send`]): up to which submission,
/// why, and its free lists.
#[derive(Default)]
struct Plans {
    textures: HashMap<usize, u64>,
    shadows: HashMap<usize, u64>,
    /// What they may write: submission, host copy (by address), from, to.
    writes: Vec<(u64, usize, usize, usize)>,
    /// The newest submission some of whose writes `writes` let go.
    writes_cut: u64,
    needs: HashMap<u64, Need>,
    /// Plans since the last that let go of what landed.
    since_trim: u32,
}

/// A planned submission's need: up to which submission, why, its free
/// lists, its preludes, title lists and compare lists.
type Need = (u64, usize, Vec<usize>, Vec<usize>, Vec<usize>, Vec<usize>);

/// The newest submission between `landed` and `value` (both apart) that
/// uses one of `keys`, in `by`.
fn newest(by: &HashMap<usize, u64>, keys: &[usize], landed: u64, value: u64) -> u64 {
    keys.iter().filter_map(|k| by.get(k).copied()).filter(|&v| v > landed && v < value).max().unwrap_or(0)
}

static PLANS: Mutex<Option<Plans>> = Mutex::new(None);

/// The newest submission one of the title's waits was met behind while it
/// was still on the card ([`met_in_air`]).
static MET_BEHIND: AtomicU64 = AtomicU64::new(0);

/// One of the title's waits is met by a write of a submission still on
/// the card, up to `target`: what goes to the card from now on runs behind
/// those, on either queue.
pub(crate) fn met_in_air(target: u64) {
    if stage() >= 2 {
        MET_BEHIND.fetch_max(target, Relaxed);
    }
}

/// The copies in the card's memory a submission's own steps there use.
fn shadows_of(card: Option<&super::CardPlan>) -> Vec<usize> {
    card.map(|c| {
        c._synced
            .iter()
            .map(|s| std::sync::Arc::as_ptr(s) as usize)
            .chain(c.ranges.iter().map(|r| std::sync::Arc::as_ptr(&r.shadow) as usize))
            .collect()
    })
    .unwrap_or_default()
}

/// What submission `value` waits for on the card ahead of its first
/// drawing list (stage 2): the compute submissions still on the card that
/// use a texture or a copy in the card's memory it uses, that may write
/// what its card steps read (`own`: `card_steps`, whose list runs first
/// and reads what the flights wrote), and those any of the title's waits
/// was met behind; all of them for the switches that count on one order.
/// `written`: what its lists' shaders may write, declared and picked.
pub(super) fn plan_send(
    host: &Host,
    value: u64,
    shape: Shape,
    card: Option<&super::CardPlan>,
    own: Option<&[(usize, usize, usize)]>,
    written: (&[super::Declared], &[crate::picked::Range]),
) {
    if stage() < 2 || !matches!(CQ.get(), Some(Some(_))) {
        return;
    }
    let shadows = shadows_of(card);
    // SAFETY: a plain query.
    let landed = unsafe { host.fence.GetCompletedValue() };
    let mut plans = PLANS.lock().unwrap_or_else(|e| e.into_inner());
    let plans = plans.get_or_insert_with(Plans::default);
    plans.since_trim += 1;
    if plans.since_trim >= 256 {
        plans.since_trim = 0;
        plans.textures.retain(|_, v| *v > landed);
        plans.shadows.retain(|_, v| *v > landed);
        plans.needs.retain(|v, _| *v > landed);
        plans.writes.retain(|w| w.0 > landed);
    }
    // (A part of the title's compute queue on the drawing queue: behind
    // that queue's earlier lists.)
    let one_order = super::upcheck::on() || super::upq::on();
    let title_order = shape.drawing && super::spans::title_kind_now() != 0;
    let (mut upto, mut why) = (0, BESIDE);
    if one_order || title_order {
        (upto, why) = (u64::MAX, if one_order { ALL } else { ORDER });
    } else {
        let met = MET_BEHIND.load(Relaxed);
        if met > landed && met < value {
            (upto, why) = (met, MET);
        }
        let textures = newest(&plans.textures, &shape.textures, landed, value);
        if textures > upto {
            (upto, why) = (textures, TEXTURES);
        }
        let memory = newest(&plans.shadows, &shadows, landed, value);
        if memory > upto {
            (upto, why) = (memory, MEMORY);
        }
        if let Some(reads) = own {
            let steps = plans
                .writes
                .iter()
                .rev()
                .filter(|w| w.0 > landed && w.0 < value && w.0 > upto)
                .find(|w| reads.iter().any(|r| r.0 == w.1 && r.1 < w.3 && w.2 < r.2))
                .map_or(0, |w| w.0);
            let steps = if plans.writes_cut > landed && plans.writes_cut < value { steps.max(plans.writes_cut) } else { steps };
            if steps > upto {
                (upto, why) = (steps, STEPS);
            }
        }
    }
    let checks: Vec<usize> = card.iter().flat_map(|c| c.probe.iter().chain(&c.check)).map(|l| windows::core::Interface::as_raw(l) as usize).collect();
    plans.needs.insert(value, (upto, why, shape.free, shape.preludes, shape.titles, checks));
    if shape.compute {
        for t in shape.textures {
            plans.textures.insert(t, value);
        }
        for s in shadows {
            plans.shadows.insert(s, value);
        }
        let (declared, picked) = written;
        for (shadow, ranges) in declared {
            let s = std::sync::Arc::as_ptr(shadow) as usize;
            plans.writes.extend(ranges.iter().map(|&(from, to)| (value, s, from, to)));
        }
        for (shadow, at, len) in picked {
            plans.writes.push((value, std::sync::Arc::as_ptr(shadow) as usize, *at, at + len));
        }
        // (A bound on what is kept: past it, the oldest go, and with them
        // what waits for them: a card-steps submission then waits for all.)
        if plans.writes.len() > 1 << 16 {
            let cut = plans.writes[(1 << 15) - 1].0;
            plans.writes.drain(..1 << 15);
            plans.writes_cut = plans.writes_cut.max(cut);
        }
    }
}

/// `ExecuteCommandLists` on the drawing queue for `lists` of submission
/// `value`, with any compute lists among them on the compute queue in
/// their place.
///
/// Stage 1: the drawing queue waits behind each stretch of compute lists.
/// Stage 2: a stretch of compute lists waits for the drawing queue's work
/// ahead of it as before, but the drawing queue waits for the compute
/// queue only where the submission's plan says ([`plan_send`]: ahead of
/// its first drawing list), and behind its own compute lists for a list
/// that is not free of them (a prelude that names none of their textures
/// is).
///
/// # Safety
/// As `ExecuteCommandLists`'s: closed lists.
pub(super) unsafe fn execute(host: &Host, lists: &[Option<ID3D12CommandList>], value: u64) {
    // (`MUD_GI_BARRIERS=3`, a test: what was sent before finishes first.)
    crate::gibarrier::drain(&host.queue, &host.device);
    // (While the card's costs are measured: when the call of a list awaited
    // there is made, `costs::await_call`.)
    super::costs::called(&host.queue, lists);
    // Renderer port 1 on twins in the card's memory (`MUD_PORT_TWIN`, an
    // NVIDIA card's settings; nothing otherwise): what the title's CPU wrote
    // there goes up first; with `MUD_TWIN_SNAPSHOT` as a list of copies in
    // front of the call's lists.
    let snapshot = crate::port::twin::sync(value);
    let with_snapshot: Vec<Option<ID3D12CommandList>>;
    let lists = match snapshot {
        Some(list) => {
            with_snapshot = std::iter::once(Some(list)).chain(lists.iter().cloned()).collect();
            &with_snapshot[..]
        }
        None => lists,
    };
    // Host ray tracing's structure memory mapped ahead of the lists that
    // build into it (`MUD_RT_HOST`; one atomic otherwise).
    crate::rt::builds::sent(&host.queue);
    let Some(Some(cq)) = CQ.get() else {
        // SAFETY: the caller's.
        return unsafe { host.queue.ExecuteCommandLists(lists) };
    };
    let overlap = stage() >= 2;
    let need = if overlap { PLANS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|p| p.needs.remove(&value)) } else { None };
    // (Drawing lists alone too: none goes between a stretch's hand-offs.)
    let mut v = values(cq);
    if overlap && v.value != value {
        let (upto, why, free, preludes, titles, checks) =
            need.unwrap_or((u64::MAX, NO_PLAN, Vec::new(), Vec::new(), Vec::new(), Vec::new()));
        v.value = value;
        v.since = false;
        v.need = Some((upto, why));
        v.free = free;
        v.preludes = preludes;
        v.titles = titles;
        v.checks = checks;
    }
    let kinds: Vec<bool> = lists.iter().map(is_compute).collect();
    let mut from = 0;
    for (to, compute) in stretches(&kinds) {
        let part = &lists[from..to];
        from = to;
        if !compute {
            if overlap {
                let (mut target, mut why) = (0, BESIDE);
                if let Some((upto, w)) = v.need.take() {
                    (target, why) = (v.behind(upto), w);
                }
                if let Some(at) = part.iter().map(raw).find(|l| !v.free.contains(l)).filter(|_| v.since) {
                    (target, why) = (v.done, WITHIN);
                    v.since = false;
                    if v.preludes.contains(&at) {
                        WAITS[AT_PRELUDE].fetch_add(1, Relaxed);
                    } else if v.titles.contains(&at) {
                        WAITS[AT_TITLE].fetch_add(1, Relaxed);
                    } else if v.checks.contains(&at) {
                        WAITS[AT_CHECK].fetch_add(1, Relaxed);
                    }
                }
                if target > v.waited {
                    // SAFETY: our fence; its value was signalled already.
                    if let Err(e) = unsafe { host.queue.Wait(&cq.done, target) } {
                        tracing::warn!(error = %e, "the drawing queue could not wait for the compute queue (MUD_COMPUTE_QUEUE)");
                    }
                    v.waited = target;
                    waited(why);
                } else if v.done > v.waited {
                    WAITS[BESIDE].fetch_add(1, Relaxed);
                }
            }
            // SAFETY: the caller's.
            unsafe { host.queue.ExecuteCommandLists(part) };
            continue;
        }
        v.ahead += 1;
        v.done += 1;
        let (ahead, done) = (v.ahead, v.done);
        // SAFETY: the caller's; the fences are ours. Each value is signalled
        // right after the wait for it is given, so no wait stands forever.
        let handed = unsafe {
            (|| -> windows::core::Result<()> {
                host.queue.Signal(&cq.ahead, ahead)?;
                cq.queue.Wait(&cq.ahead, ahead)?;
                cq.queue.ExecuteCommandLists(part);
                cq.queue.Signal(&cq.done, done)?;
                if !overlap {
                    host.queue.Wait(&cq.done, done)?;
                }
                Ok(())
            })()
        };
        if let Err(e) = handed {
            tracing::warn!(error = %e, "a stretch of compute lists was not handed between the queues (MUD_COMPUTE_QUEUE)");
        }
        if overlap {
            v.since = true;
            v.note(value, done);
        }
        SENT[0].fetch_add(1, Relaxed);
        SENT[1].fetch_add(part.len() as u64, Relaxed);
    }
}

/// The type of the joint at each of `cuts` in `lists` (`super::joints`):
/// that of the list before it with stage 2, so that a joint behind a
/// compute list waits on the compute queue; drawing otherwise.
pub(super) fn joint_types(lists: &[Option<ID3D12CommandList>], cuts: &[usize]) -> Vec<Kind> {
    cuts.iter()
        .map(|&to| match to.checked_sub(1).and_then(|i| lists.get(i)) {
            Some(list) if stage() >= 2 && is_compute(list) => D3D12_COMMAND_LIST_TYPE_COMPUTE,
            _ => DRAWING,
        })
        .collect()
}

/// Signals the host fence with `value` behind everything sent so far: with
/// stage 2 on a queue of its own that waits for both queues' work, so that
/// the fence at `value` still says every submission up to it ran.
///
/// # Safety
/// As `Signal`'s.
pub(super) unsafe fn signal(host: &Host, value: u64) -> windows::core::Result<()> {
    // (For a lost device's report: the host fence's last value signalled.)
    super::loss::signalled(&host.fence, value);
    let Some(Some(cq)) = CQ.get().filter(|_| stage() >= 2) else {
        // (A compare held for it: on its own queue, which signals the
        // fence, `MUD_COMPARE_QUEUE`.)
        // SAFETY: the caller's.
        if let Some(signalled) = unsafe { super::compare_queue::signal(&host.queue, &host.fence, value) } {
            return signalled;
        }
        // SAFETY: the caller's.
        return unsafe { host.queue.Signal(&host.fence, value) };
    };
    let mut v = values(cq);
    v.ahead += 1;
    let (ahead, done) = (v.ahead, v.done);
    // SAFETY: our queues and fences; each value waited for is signalled
    // (`ahead` right here, `done` already).
    unsafe {
        host.queue.Signal(&cq.ahead, ahead)?;
        cq.join.Wait(&cq.ahead, ahead)?;
        cq.join.Wait(&cq.done, done)?;
        cq.join.Signal(&host.fence, value)
    }
}

/// `ExecuteCommandLists` on the drawing queue for lists of ours that read
/// or write `shadows` (copies in the card's memory; `None`: any), behind
/// what was sent before them: with stage 2 behind the compute submissions
/// on the card that use those.
///
/// # Safety
/// As `ExecuteCommandLists`'s: closed lists.
pub(super) unsafe fn fetch(host: &Host, lists: &[Option<ID3D12CommandList>], shadows: Option<&[usize]>) {
    let Some(Some(cq)) = CQ.get().filter(|_| stage() >= 2) else {
        // SAFETY: the caller's.
        return unsafe { host.queue.ExecuteCommandLists(lists) };
    };
    let upto = match shadows {
        None => u64::MAX,
        Some(shadows) => {
            // SAFETY: a plain query.
            let landed = unsafe { host.fence.GetCompletedValue() };
            let plans = PLANS.lock().unwrap_or_else(|e| e.into_inner());
            plans.as_ref().map_or(0, |p| newest(&p.shadows, shadows, landed, u64::MAX))
        }
    };
    let mut v = values(cq);
    let target = if upto == 0 { 0 } else { v.behind(upto) };
    if target > v.waited {
        // SAFETY: our fence; its value was signalled already.
        if let Err(e) = unsafe { host.queue.Wait(&cq.done, target) } {
            tracing::warn!(error = %e, "the drawing queue could not wait for the compute queue (MUD_COMPUTE_QUEUE)");
        }
        v.waited = target;
        waited(FETCH);
    }
    // SAFETY: the caller's.
    unsafe { host.queue.ExecuteCommandLists(lists) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Off unless `1` or `2`.
    #[test]
    fn the_stage_is_read_from_the_switch() {
        assert_eq!(stage_of(None), 0);
        assert_eq!(stage_of(Some("0")), 0);
        assert_eq!(stage_of(Some("1")), 1);
        assert_eq!(stage_of(Some(" 1 ")), 1);
        assert_eq!(stage_of(Some("2")), 2);
        assert_eq!(stage_of(Some("3")), 0);
    }

    /// A list is a compute list after its trial's clean recordings, and a
    /// drawing list for good once one touched a depth texture.
    #[test]
    fn a_list_passes_its_trial_clean_or_never() {
        let mut t = None;
        for _ in 0..TRIAL - 1 {
            t = Some(tried(t, true));
            assert!(!passed(t.unwrap()));
        }
        t = Some(tried(t, true));
        assert!(passed(t.unwrap()));
        t = Some(tried(t, false));
        assert_eq!(t, Some(None));
        assert!(!passed(tried(t, true)));
        assert_eq!(tried(None, false), None);
    }

    /// Only the drawing queue's states are left out; a read of those alone
    /// is a non-pixel shader read.
    #[test]
    fn compute_lists_name_only_compute_states() {
        assert_eq!(compute_state(0x40 | 0x80), 0x40);
        assert_eq!(compute_state(0x80), 0x40);
        assert_eq!(compute_state(0x20 | 0x40 | 0x80), 0x40);
        assert_eq!(compute_state(0x20), 0x40);
        assert_eq!(compute_state(0x8), 0x8);
        assert_eq!(compute_state(0x400), 0x400);
        assert_eq!(compute_state(0x800 | 0x80), 0x800);
        assert_eq!(compute_state(0x4), 0);
        assert_eq!(compute_state(0x10), 0);
        assert_eq!(compute_state(0), 0);
        assert_eq!(compute_state(0x200 | 0x1), 0x200 | 0x1);
    }

    /// The drawing queue waits for the `done` value behind the compute
    /// lists of the newest submission up to the one asked, and for all of
    /// them for `u64::MAX`; for one let go from the record, for at least
    /// what it was behind.
    #[test]
    fn a_wait_is_for_the_compute_lists_up_to_a_submission() {
        let mut v = Values::default();
        assert_eq!(v.behind(5), 0);
        v.done = 2;
        v.note(3, 1);
        v.note(3, 2);
        v.done = 3;
        v.note(7, 3);
        assert_eq!(v.sent, VecDeque::from([(3, 2), (7, 3)]));
        assert_eq!(v.behind(2), 0);
        assert_eq!(v.behind(3), 2);
        assert_eq!(v.behind(6), 2);
        assert_eq!(v.behind(7), 3);
        assert_eq!(v.behind(u64::MAX), 3);
        for n in 0..1100 {
            v.done += 1;
            v.note(10 + n, v.done);
        }
        assert_eq!(v.sent.len(), 1024);
        assert!(v.floor > 3);
        assert_eq!(v.behind(7), v.floor);
    }

    /// A submission waits for the newest compute submission still on the
    /// card that uses what it uses, never for itself or a later one.
    #[test]
    fn a_submission_waits_for_the_newest_that_shares() {
        let by: HashMap<usize, u64> = HashMap::from([(1, 4), (2, 7), (3, 9)]);
        assert_eq!(newest(&by, &[1, 2], 0, 10), 7);
        assert_eq!(newest(&by, &[1, 2, 3], 0, 9), 7);
        assert_eq!(newest(&by, &[1, 2], 7, 10), 0);
        assert_eq!(newest(&by, &[5], 0, 10), 0);
        assert_eq!(newest(&by, &[1, 3], 0, u64::MAX), 9);
    }

    /// Lists of one type go together, in their order; every list is in
    /// exactly one stretch.
    #[test]
    fn lists_go_in_stretches_of_one_type() {
        assert_eq!(stretches(&[]), vec![]);
        assert_eq!(stretches(&[false, false]), vec![(2, false)]);
        assert_eq!(
            stretches(&[false, true, true, false, true]),
            vec![(1, false), (3, true), (4, false), (5, true)]
        );
        assert_eq!(stretches(&[true]), vec![(1, true)]);
    }
}
