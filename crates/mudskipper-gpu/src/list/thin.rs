//! List calls that only write down their arguments (`MUD_THIN=1`); what
//! they mean is worked out by threads of ours, beside the title's.
//!
//! Why: the title makes 45,000 to 60,000 list calls a frame. Each was
//! translated inside the call, 3.5 us of it, 160 to 190 ms of processor time a
//! frame on the title's five recording threads; its own code between the calls
//! is a tenth of that. Nothing else of the title's frame could go on
//! meanwhile: recording took 55 of 65 ms, and behind it the card stood idle
//! for half the frame (timeline waits-3). On the console such a call writes a
//! few words into the list's memory and the card reads them when the list
//! runs. So it is here now: a call appends its arguments (and copies of what
//! they point at) to a stream of words; threads of ours run the stream, call
//! by call and in order, through the list methods there were before, on a list
//! of ours ([`Recording::back`]) that the title never sees. They begin while
//! the title still records (every [`CHUNK`] words are handed over), several
//! lists at a time. A submission goes into the line of submissions
//! (`crate::queue::behind`) as it was made, by the recordings' names; the
//! thread that serves the line goes on with it when they are translated.
//!
//! What may be looked at later than before, and why that is all right: all
//! that the card of the console looks at when the list runs (descriptor heaps,
//! constants, upload memory, indirect arguments): it must stay as it is until
//! the list has run, and no fence behind the list is set before. What D3D12
//! reads at the call is copied at the call: the arrays and structures passed,
//! and the render target and depth views, whose slots may be written again
//! right after. Objects named (pipelines, resources) must live until the list
//! has run; a recording the title resets or releases without submitting it is
//! not run any further.

use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use crate::descriptor::RtvRecord;
use crate::draw::{IndexView, VertexView};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

/// Words after which a stream is handed to the translating threads.
const CHUNK: usize = 1024;

/// Whether list calls are only written down (`MUD_THIN=1`; needs the line
/// of submissions, which it turns on).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        wanted() && crate::host::host().is_some() && crate::queue::line_on() && {
            start();
            true
        }
    })
}

/// How a list that binds a pipeline of the title's decoration bake is
/// translated (from foxhound; `MUD_THIN_BAKE`, 2 when unset; live in F1,
/// `crate::live::THIN_BAKE`): 0 (or the F1 switch off), by our threads like
/// any other, as before; 1, at the title's calls from that bind on, until it
/// binds another pipeline, once what was written of the list before is
/// translated; 2, as 1, and once all that any list handed over before is
/// translated as well.
///
/// Why: the pass ahead of a bake draw (`crate::draw` `State::early_textures`)
/// uploads into the bake's list every texture slot due at that moment, and a
/// slot that is not due any more was taken by a list recorded, and so
/// submitted, before. That holds when each call is translated at the call.
/// Translated later and several lists at a time, a list recorded after the
/// bake's (and submitted after it) could take a slot first: the bake then
/// sampled a texture whose upload had not run, blocks of coloured noise baked
/// into clothes for the whole scene (foxhound, the start of a new game). A
/// frame has a handful of bake draws. Mudskipper's own protection of bakes
/// (`MUD_BAKE_TEXTURES_MS`, `MUD_BAKE_EXACT`) stays as it is: this
/// only keeps their order.
fn in_order() -> u8 {
    static MODE: OnceLock<u8> = OnceLock::new();
    if !crate::live::THIN_BAKE.get() {
        return 0;
    }
    *MODE.get_or_init(|| match std::env::var("MUD_THIN_BAKE").ok().as_deref().map(str::trim) {
        Some("1") => 1,
        _ => 2,
    })
}

/// Whether a draw with `pipeline` bound is translated at the call
/// ([`in_order`]).
fn bakes(pipeline: This) -> bool {
    #[cfg(not(test))]
    let bakes = |p| crate::draw::bake_pipeline(p);
    #[cfg(test)]
    let bakes = |p| {
        let _ = crate::draw::bake_pipeline;
        p == tests::BAKE
    };
    in_order() > 0 && !pipeline.is_null() && bakes(pipeline)
}

/// Since the start: bake draws translated at the call ([`in_order`]), and
/// the microseconds the title waited for what came before them.
static BAKE_HERE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// [`BAKE_HERE`] as it stands (the recording takes it every second).
pub(crate) fn bakes_so_far() -> [u64; 2] {
    BAKE_HERE.each_ref().map(|a| a.load(Relaxed))
}

/// Whether it is asked for.
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_THIN").is_some_and(|v| v == "1"))
}

/// What a title list keeps: the recording being written and the words of it
/// not handed over yet.
#[derive(Default)]
pub(super) struct Front {
    recording: Option<Arc<Recording>>,
    words: Vec<u64>,
    closed: bool,
    submitted: bool,
    /// Calls are translated here, at the call ([`in_order`]).
    here: bool,
}

impl Drop for Front {
    fn drop(&mut self) {
        self.leave();
    }
}

impl Front {
    /// Lets go of the recording there is: one never submitted is not run any
    /// further.
    fn leave(&mut self) {
        if let Some(recording) = self.recording.take()
            && !self.submitted
        {
            recording.abandoned.store(true, Release);
        }
        self.words.clear();
    }

    /// Begins a recording of title list `title`, with `pipeline` bound.
    pub(super) fn begin(&mut self, kind: u32, pipeline: This, title: usize) {
        self.leave();
        let recording = Arc::new(Recording::with_title(kind, title));
        {
            let mut live = held(&LIVE);
            if live.len() >= 256 && live.len().is_power_of_two() {
                live.retain(|r| r.strong_count() > 0);
            }
            live.push(Arc::downgrade(&recording));
        }
        self.recording = Some(recording);
        self.closed = false;
        self.submitted = false;
        self.here = false;
        self.bound(bakes(pipeline));
        self.put(RESET, &[pipeline as u64]);
    }

    /// A pipeline is bound: whether one of the bake's ([`in_order`]). From
    /// one on calls are translated at the call, once what is due before is
    /// translated; from another one on they are written down again.
    fn bound(&mut self, bakes: bool) {
        if bakes == self.here || self.closed {
            return;
        }
        if !bakes {
            self.here = false;
            return;
        }
        let Some(recording) = self.recording.clone() else { return };
        self.hand_over();
        let began = std::time::Instant::now();
        if in_order() >= 2 {
            let live: Vec<Arc<Recording>> = held(&LIVE).iter().filter_map(std::sync::Weak::upgrade).collect();
            for other in live.iter().filter(|r| !Arc::ptr_eq(r, &recording)) {
                other.caught_up();
            }
        }
        recording.caught_up();
        BAKE_HERE[1].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
        self.here = true;
    }

    /// Translates what was written just now, here ([`Self::here`]).
    fn run_here(&mut self) {
        let Some(recording) = &self.recording else { return };
        let words = std::mem::take(&mut self.words);
        let draw = words.first().is_some_and(|&w| {
            let op = w & 0xffff;
            // (The decoration projection is a mesh program.)
            [
                Plain::DRAW as u64,
                Plain::DRAW_INDEXED as u64,
                Plain::EXECUTE_INDIRECT as u64,
                Plain::DISPATCH_MESH as u64,
                Plain::DISPATCH_MESH_X as u64,
            ]
            .contains(&op)
        });
        BAKE_HERE[0].fetch_add(u64::from(draw), Relaxed);
        recording.translate_one(words);
    }

    #[inline]
    fn put(&mut self, op: u64, args: &[u64]) {
        if self.closed || self.recording.is_none() {
            return;
        }
        self.words.push(op | (args.len() as u64) << 16);
        self.words.extend_from_slice(args);
        if self.here {
            self.run_here();
        } else if self.words.len() >= CHUNK {
            self.hand_over();
        }
    }

    /// [`Self::put`] of some words and then the bytes of some things.
    fn put_with(&mut self, op: u64, args: &[u64], blobs: &[&[u8]]) {
        if self.closed || self.recording.is_none() {
            return;
        }
        let at = self.words.len();
        self.words.push(0);
        self.words.extend_from_slice(args);
        for blob in blobs {
            let from = self.words.len();
            self.words.resize(from + blob.len().div_ceil(8), 0);
            // SAFETY: the words just made hold the bytes; plain data.
            unsafe {
                std::ptr::copy_nonoverlapping(blob.as_ptr(), self.words.as_mut_ptr().add(from).cast(), blob.len())
            };
        }
        let len = (self.words.len() - at - 1) as u64;
        self.words[at] = op | len << 16;
        if self.here {
            self.run_here();
        } else if self.words.len() >= CHUNK {
            self.hand_over();
        }
    }

    fn hand_over(&mut self) {
        let Some(recording) = &self.recording else { return };
        if self.words.is_empty() {
            return;
        }
        let fresh = held(&WORDS).pop().unwrap_or_else(|| Vec::with_capacity(CHUNK + 256));
        let words = std::mem::replace(&mut self.words, fresh);
        CHUNKS.fetch_add(1, Relaxed);
        let schedule = {
            let mut inner = held(&recording.inner);
            inner.chunks.push_back(words);
            inner.handed += 1;
            !std::mem::replace(&mut inner.scheduled, true)
        };
        if schedule {
            recording.queued_at.store(micros_now(), Relaxed);
            held(&READY).push_back(recording.clone());
            WORK.notify_one();
        }
    }

    fn close(&mut self) {
        if self.closed {
            return;
        }
        self.put(CLOSE, &[]);
        self.closed = true;
        self.hand_over();
    }
}

/// Streams' memory to use again.
static WORDS: Mutex<Vec<Vec<u64>>> = Mutex::new(Vec::new());
/// Recordings with words to translate.
static READY: Mutex<VecDeque<Arc<Recording>>> = Mutex::new(VecDeque::new());
/// Recordings the title submitted that wait to be translated, in the order
/// it submitted them: taken before any in [`READY`] (`MUD_THIN_URGENT`,
/// on; `0`: in the order their words came, as before). The submitting thread
/// stands at the first of them; a list still being recorded can wait. (Kept
/// under [`READY`]'s lock.)
static URGENT: Mutex<VecDeque<Arc<Recording>>> = Mutex::new(VecDeque::new());

fn urgent_on() -> bool {
    crate::toggled!("MUD_THIN_URGENT")
}

/// The title submitted `recording`: if it waits among [`READY`], it is
/// translated before them.
fn hurry(recording: &Arc<Recording>) {
    if !urgent_on() {
        return;
    }
    let mut ready = held(&READY);
    if let Some(at) = ready.iter().position(|r| Arc::ptr_eq(r, recording))
        && let Some(r) = ready.remove(at)
    {
        held(&URGENT).push_back(r);
        HURRIED.fetch_add(1, Relaxed);
    }
}

/// Recordings moved ahead since the last line ([`hurry`]).
static HURRIED: AtomicU64 = AtomicU64::new(0);

std::thread_local! {
    /// This thread translates lists (one of [`start`]'s).
    static TRANSLATOR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Its number from 1 among them ([`lane`]); 0 on every other thread.
    static LANE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// This thread's number among those that translate lists, from 1; 0 for any
/// other thread.
#[inline]
pub(crate) fn lane() -> usize {
    LANE.get()
}

/// What a translating thread spends its time on besides translating, for the
/// line ([`timed`]): making a texture's host copy, making a buffer's (or a
/// window's), taking staging for an upload, waiting for new memory to be
/// mapped (inside the others), waiting for the buffer maps' locks; and the
/// locks it waited for ([`locked`]): a shard of a heap's queue of textures
/// picked by index, a slot's (`Made`), the map of placed textures, the
/// runtime's changes of mapping (a texture copied back); and read-back
/// buffers made by the driver (it waits for the card's paging there).
#[derive(Clone, Copy)]
pub(crate) enum Cost {
    Texture,
    Buffer,
    Staging,
    Mapped,
    Lock,
    TextureQueue,
    Slot,
    Placed,
    Mapping,
    ReadBack,
    Windows,
}

/// Per [`Cost`]: since the last line, times and microseconds, and the
/// longest.
static COSTS: [[AtomicU64; 3]; 11] = [const { [const { AtomicU64::new(0) }; 3] }; 11];

/// `m` locked, the wait timed as `cost` on a translating thread when it is
/// taken by another ([`timed`]; nothing is timed when it is free).
#[inline]
pub(crate) fn locked<T>(m: &Mutex<T>, cost: Cost) -> std::sync::MutexGuard<'_, T> {
    match m.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            let _wait = timed(cost);
            held(m)
        }
    }
}

/// Times the scope it lives in, on a translating thread only.
pub(crate) struct Timed(Option<(Cost, std::time::Instant)>);

impl Drop for Timed {
    fn drop(&mut self) {
        if let Some((cost, since)) = self.0 {
            let us = since.elapsed().as_micros() as u64;
            let c = &COSTS[cost as usize];
            c[0].fetch_add(1, Relaxed);
            c[1].fetch_add(us, Relaxed);
            c[2].fetch_max(us, Relaxed);
            if matches!(cost, Cost::Lock | Cost::TextureQueue | Cost::Slot | Cost::Placed | Cost::Mapping | Cost::Windows) {
                WAITED.set(WAITED.get() + us);
            }
        }
    }
}

std::thread_local! {
    /// Microseconds this translating thread waited for the locks [`Timed`]
    /// times, since it began: what of a list's time went to them
    /// ([`LONGEST`]).
    static WAITED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// [`Timed`] for `cost`.
#[inline]
pub(crate) fn timed(cost: Cost) -> Timed {
    Timed(TRANSLATOR.get().then(|| (cost, std::time::Instant::now())))
}

/// Whether this thread translates lists.
#[inline]
pub(crate) fn translating() -> bool {
    TRANSLATOR.get()
}

/// Tests: this thread is taken for one that translates lists.
#[cfg(test)]
pub(crate) fn translate_here(on: bool) {
    TRANSLATOR.set(on);
}

/// The costs' part of the line, per frame; and for the overlay, each
/// cost's milliseconds per frame (as [`SIDE_NAMES`]).
fn costs_line(frames: f64) -> (String, [f64; 11]) {
    const NAMES: [&str; 11] = [
        "textures made",
        "buffers made",
        "staging",
        "mapped waits (inside those)",
        "title buffers map lock waits (shadow BUFFERS)",
        "texture queue lock waits",
        "slot lock waits",
        "placed textures lock waits",
        "mapping lock waits",
        "read-back buffers made",
        "windows map lock waits (shadow LOOSE)",
    ];
    let mut out = String::new();
    let mut ms = [0.0; 11];
    for ((name, c), ms) in NAMES.iter().zip(&COSTS).zip(&mut ms) {
        let (n, us, most) = (c[0].swap(0, Relaxed), c[1].swap(0, Relaxed), c[2].swap(0, Relaxed));
        *ms = us as f64 / 1000.0 / frames;
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(&format!(
            "{name} {:.1} in {:.2} ms (longest {:.1} ms)",
            n as f64 / frames,
            us as f64 / 1000.0 / frames,
            most as f64 / 1000.0
        ));
    }
    (out, ms)
}

/// [`Cost`]'s names for the overlay.
const SIDE_NAMES: [&str; 11] = [
    "textures made",
    "buffers made",
    "staging",
    "mapped waits",
    "buffer map locks",
    "texture queue locks",
    "slot locks",
    "placed texture locks",
    "mapping locks",
    "read-backs made",
    "window map locks",
];

/// What the translating threads did per frame, as the last line had it,
/// for the overlay ([`shown`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Detail {
    /// The slowest list since the line before: ms translating, calls, of
    /// them draws and dispatches, ms waiting for locks, its kind.
    pub(crate) slowest: (f64, u64, u64, f64, &'static str),
    /// Of the lists submitted before they were translated: ms they waited
    /// for a free thread (what more threads would take away).
    pub(crate) waited_for_thread_ms: f64,
    /// Work besides translating, the most first: name and ms (the waits
    /// for mapped memory, inside the making of textures and buffers, left
    /// out).
    pub(crate) side: Vec<(&'static str, f64)>,
    /// With `MUD_THIN_PROFILE=1`: by kind of call, the most time
    /// first: name, calls and ms.
    pub(crate) calls: Vec<(&'static str, f64, f64)>,
    /// With `MUD_THIN_PROFILE=1`: the stages ([`Part`]), in order:
    /// name, times and ms.
    pub(crate) stages: Vec<(&'static str, f64, f64)>,
    /// Per-draw work found done already, and all of it, per frame: table
    /// entries, vertex buffers, index buffers, root views, root arguments
    /// (`MUD_DRAW_MEMO`).
    pub(crate) memo: [(f64, f64); 5],
    /// With `MUD_THIN_PROFILE=1`: lists' changes per frame that made
    /// their memos stale (`HostList::changed_something`).
    pub(crate) list_changes: f64,
    /// Clamp passes per frame by why the batch before ended (a new list,
    /// stores, a copy, a wait, full), and of them those without the full
    /// wait (`crate::draw::BatchEnd`).
    pub(crate) clamp_passes: [f64; crate::draw::BATCH_ENDS + 1],
}

static SHOWN: Mutex<Option<Detail>> = Mutex::new(None);

/// [`Detail`] as the last line had it; none before the first.
pub(crate) fn shown() -> Option<Detail> {
    held(&SHOWN).clone()
}

/// [`Detail`] of what the line took.
fn detail(longest: &Longest, queued_us: u64, side_ms: [f64; 11], frames: f64) -> Detail {
    let mut side: Vec<(&'static str, f64)> =
        SIDE_NAMES.iter().copied().zip(side_ms).enumerate().filter(|&(i, (_, ms))| i != Cost::Mapped as usize && ms > 0.0).map(|(_, c)| c).collect();
    side.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut calls: Vec<(&'static str, f64, f64)> = PROFILE
        .iter()
        .enumerate()
        .map(|(op, p)| (op, p[0].swap(0, Relaxed), p[1].swap(0, Relaxed)))
        .filter(|&(_, n, _)| n > 0)
        .map(|(op, n, ns)| (op_name(op), n as f64 / frames, ns as f64 / 1e6 / frames))
        .collect();
    calls.sort_by(|a, b| b.2.total_cmp(&a.2));
    let stages: Vec<(&'static str, f64, f64)> = PARTS
        .iter()
        .zip(PART_NAMES)
        .map(|(p, name)| (name, p[0].swap(0, Relaxed), p[1].swap(0, Relaxed)))
        .filter(|&(_, n, _)| n > 0)
        .map(|(name, n, ns)| (name, n as f64 / frames, ns as f64 / 1e6 / frames))
        .collect();
    Detail {
        slowest: (
            longest.busy as f64 / 1000.0,
            longest.calls,
            longest.work,
            longest.waited as f64 / 1000.0,
            match longest.kind {
                0 => "direct",
                2 => "compute",
                3 => "copy",
                _ => "other",
            },
        ),
        waited_for_thread_ms: queued_us as f64 / 1000.0 / frames,
        side,
        calls,
        stages,
        memo: crate::draw::memo_shown(),
        clamp_passes: crate::draw::batch_passes_shown(),
        list_changes: crate::host::LIST_CHANGES.swap(0, Relaxed) as f64 / frames,
    }
}
static WORK: Condvar = Condvar::new();
/// How long a translating thread waits for work before it lets go of what it
/// holds and waits again.
const IDLE: std::time::Duration = std::time::Duration::from_millis(250);
/// Lists of ours nobody uses, closed.
static BACKS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// The recordings begun, for [`Front::bound`] (some are gone).
static LIVE: Mutex<Vec<std::sync::Weak<Recording>>> = Mutex::new(Vec::new());
/// Since the last line of the log: streams handed over; calls translated and
/// the microseconds that took (all threads), recordings translated, and
/// recordings let go of in the middle.
static CHUNKS: AtomicU64 = AtomicU64::new(0);
static STATS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Since the last line: recordings the title submitted before they were
/// translated, the microseconds they were late in all, the most of one: what
/// the submitting thread can have stood waiting for us (the card's line
/// counts it as the title not having submitted).
static LATE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// For the overlay: [`STATS`] and [`LATE`] as they stand (the line takes
/// them every second); `None` when the line is not made.
pub(crate) fn peek() -> Option<([u64; 4], [u64; 3])> {
    (wanted() && on()).then(|| (STATS.each_ref().map(|s| s.load(Relaxed)), LATE.each_ref().map(|s| s.load(Relaxed))))
}
/// The clock of [`Recording::submitted_at`].
static EPOCH: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(std::time::Instant::now);

fn micros_now() -> u64 {
    (EPOCH.elapsed().as_micros() as u64).max(1)
}

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One recording of a title list: what was written of it and not translated
/// yet, and the list of ours it goes to.
pub(crate) struct Recording {
    kind: u32,
    /// The title list it is of (0 in the tests): its trial for the compute
    /// queue (`crate::host::cq`).
    title: usize,
    inner: Mutex<Inner>,
    /// Translated to its end.
    done: AtomicBool,
    moved: Condvar,
    abandoned: AtomicBool,
    /// When the title submitted it ([`micros_now`]; 0: not yet).
    submitted_at: AtomicU64,
    /// When it last went among the recordings waiting for a thread
    /// ([`micros_now`]; 0: never), for [`QUEUED`].
    queued_at: AtomicU64,
    /// Microseconds its translation took so far, calls translated, and when
    /// its first words began to be translated (0: not yet): [`LONGEST`].
    busy: AtomicU64,
    calls: AtomicU64,
    began: AtomicU64,
    /// Of that: draws, dispatches and indirect executions translated, and
    /// microseconds its threads waited for locks meanwhile ([`WAITED`]).
    work: AtomicU64,
    waited: AtomicU64,
    /// Claimed once by an R2 `SubmissionPrep` (prevents background inspection
    /// if the same recording is ever submitted twice without reset).
    prep_claimed: AtomicBool,
}

/// Since the last line, of the recordings translated to their end: the one
/// that took longest to translate (microseconds on its threads, its calls,
/// microseconds from its first words translated to its end), and how many
/// took over [`LONG_LIST_US`]. A recording is translated by one thread at a
/// time, in order: such a list is what the submitting thread waits for
/// while the other threads have nothing to do.
static LONGEST: Mutex<Longest> = Mutex::new(Longest { busy: 0, calls: 0, span: 0, work: 0, waited: 0, kind: 0 });

/// What [`LONGEST`] keeps of a recording: microseconds translating, calls,
/// microseconds from its first words to its end, draws and dispatches,
/// microseconds waited for locks, and the kind of list (0 direct, 2 compute,
/// 3 copy).
#[derive(Clone, Copy, Default)]
struct Longest {
    busy: u64,
    calls: u64,
    span: u64,
    work: u64,
    waited: u64,
    kind: u32,
}
static LONG_LISTS: AtomicU64 = AtomicU64::new(0);
const LONG_LIST_US: u64 = 8_000;
/// Since the last line: submitted recordings that waited for a thread
/// (among [`READY`] or [`URGENT`] after their submission), the microseconds
/// they waited in all, the most of one. Waits here are what more threads
/// would take away; the rest of the lateness is translation itself.
static QUEUED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

#[derive(Default)]
struct Inner {
    chunks: VecDeque<Vec<u64>>,
    /// Streams translated (commands may name places in them until the end).
    kept: Vec<Vec<u64>>,
    /// It is among [`READY`] or being translated.
    scheduled: bool,
    /// The title needs the open back list for a synchronous host API call.
    waiting_for_back: bool,
    /// The list of ours (0: none yet).
    back: usize,
    /// That list was closed by the stream.
    closed: bool,
    /// Callbacks invoked once `closed` becomes true (used by R2 / M4 to detect
    /// the exact instant all recordings of a submission finish translating).
    on_done: Vec<Box<dyn FnOnce() + Send>>,
    /// Streams handed over, and of them translated (in order).
    handed: u64,
    translated: u64,
    /// Threads waiting in [`Recording::caught_up`].
    waiters: u32,
}

impl Recording {
    #[cfg(test)]
    fn new(kind: u32) -> Self {
        Self::with_title(kind, 0)
    }

    fn with_title(kind: u32, title: usize) -> Self {
        Recording {
            kind,
            title,
            inner: Mutex::default(),
            done: AtomicBool::new(false),
            moved: Condvar::new(),
            abandoned: AtomicBool::new(false),
            submitted_at: AtomicU64::new(0),
            queued_at: AtomicU64::new(0),
            busy: AtomicU64::new(0),
            calls: AtomicU64::new(0),
            began: AtomicU64::new(0),
            work: AtomicU64::new(0),
            waited: AtomicU64::new(0),
            prep_claimed: AtomicBool::new(false),
        }
    }

    /// Claims exclusive R2 background-planning ownership of this recording's
    /// backing list (returns `false` if already claimed by an earlier submit).
    pub(crate) fn claim_prep(&self) -> bool {
        !self.prep_claimed.swap(true, AcqRel)
    }

    /// Registers `f` to run once this recording finishes translating (or runs
    /// `f` immediately on the calling thread if it is already translated).
    pub(crate) fn on_done(&self, f: impl FnOnce() + Send + 'static) {
        if self.done.load(Acquire) {
            f();
            return;
        }
        let mut inner = held(&self.inner);
        if self.done.load(Acquire) {
            drop(inner);
            f();
            return;
        }
        inner.on_done.push(Box::new(f));
    }

    /// A thread took it to translate: how long it stood waiting for one
    /// after it was submitted ([`QUEUED`]).
    fn picked(&self) {
        let submitted = self.submitted_at.load(Relaxed);
        if submitted == 0 {
            return;
        }
        let since = submitted.max(self.queued_at.load(Relaxed));
        let waited = micros_now().saturating_sub(since);
        QUEUED[0].fetch_add(1, Relaxed);
        QUEUED[1].fetch_add(waited, Relaxed);
        QUEUED[2].fetch_max(waited, Relaxed);
    }

    /// Translated to its end: noted for [`LONGEST`].
    fn finished(&self) {
        let busy = self.busy.load(Relaxed);
        if busy > LONG_LIST_US {
            LONG_LISTS.fetch_add(1, Relaxed);
        }
        let span = micros_now().saturating_sub(self.began.load(Relaxed));
        let mut longest = held(&LONGEST);
        if busy > longest.busy {
            *longest = Longest {
                busy,
                calls: self.calls.load(Relaxed),
                span,
                work: self.work.load(Relaxed),
                waited: self.waited.load(Relaxed),
                kind: self.kind,
            };
        }
    }

    pub(crate) fn done(&self) -> bool {
        self.done.load(Acquire)
    }

    /// Waits until it is translated.
    pub(crate) fn wait(&self) {
        let mut inner = held(&self.inner);
        while !self.done() {
            inner = self.moved.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// The list of ours it went to (null: it was never begun).
    pub(crate) fn back(&self) -> This {
        held(&self.inner).back as This
    }

    /// Translates what there is.
    fn run(&self) {
        loop {
            let (chunk, back) = {
                let mut inner = held(&self.inner);
                let Some(chunk) = inner.chunks.pop_front() else {
                    inner.scheduled = false;
                    if inner.waiting_for_back {
                        self.moved.notify_all();
                    }
                    return;
                };
                if inner.back == 0 {
                    inner.back = back_list(self.kind, self.title) as usize;
                }
                (chunk, inner.back as This)
            };
            self.translate_on(back, chunk, true);
        }
    }

    /// Waits until all that was handed over of it by now is translated.
    fn caught_up(&self) {
        let mut inner = held(&self.inner);
        let target = inner.handed;
        inner.waiters += 1;
        while inner.translated < target {
            inner = self.moved.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
        inner.waiters -= 1;
    }

    /// Translates `words` here: nothing of it is handed over nor being
    /// translated elsewhere ([`Front::here`]).
    fn translate_one(&self, words: Vec<u64>) {
        let back = {
            let mut inner = held(&self.inner);
            if inner.back == 0 {
                inner.back = back_list(self.kind, self.title) as usize;
            }
            inner.back as This
        };
        self.translate_on(back, words, false);
    }

    /// Translates a stream on `back`, counted (`handed`: one that was handed
    /// over to our threads, not one translated at the call).
    fn translate_on(&self, back: This, chunk: Vec<u64>, handed: bool) {
        let began = std::time::Instant::now();
        if self.began.load(Relaxed) == 0 {
            self.began.store(micros_now(), Relaxed);
        }
        let waited = WAITED.get();
        #[cfg(not(test))]
        let (calls, closed, work) = translate(back, &chunk, || self.abandoned.load(Acquire));
        #[cfg(test)]
        let (calls, closed, work) = tests::translate(back, &chunk);
        self.work.fetch_add(work, Relaxed);
        self.waited.fetch_add(WAITED.get().saturating_sub(waited), Relaxed);
        let us = began.elapsed().as_micros() as u64;
        STATS[0].fetch_add(calls, Relaxed);
        STATS[1].fetch_add(us, Relaxed);
        self.busy.fetch_add(us, Relaxed);
        self.calls.fetch_add(calls, Relaxed);
        let mut inner = held(&self.inner);
        inner.kept.push(chunk);
        if handed {
            inner.translated += 1;
            if inner.waiters > 0 {
                self.moved.notify_all();
            }
        }
        if closed {
            inner.closed = true;
            let kept = std::mem::take(&mut inner.kept);
            let callbacks = std::mem::take(&mut inner.on_done);
            self.done.store(true, Release);
            self.moved.notify_all();
            drop(inner);
            for cb in callbacks {
                cb();
            }
            give_back(kept);
            STATS[2].fetch_add(1, Relaxed);
            self.finished();
            let at = self.submitted_at.load(Relaxed);
            if at != 0 {
                let late = micros_now().saturating_sub(at);
                LATE[0].fetch_add(1, Relaxed);
                LATE[1].fetch_add(late, Relaxed);
                LATE[2].fetch_max(late, Relaxed);
            }
            // (Not in the tests, which have no line.)
            #[cfg(test)]
            let _ = crate::queue::line_moved;
            #[cfg(not(test))]
            crate::queue::line_moved();
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let inner = self.inner.get_mut().unwrap_or_else(|e| e.into_inner());
        give_back(inner.chunks.drain(..).chain(std::mem::take(&mut inner.kept)).collect());
        if inner.back != 0 {
            if !inner.closed {
                // Left in the middle.
                STATS[3].fetch_add(1, Relaxed);
                super::close(inner.back as This);
            }
            held(&BACKS).push(inner.back);
        }
    }
}

fn give_back(streams: Vec<Vec<u64>>) {
    let mut words = held(&WORDS);
    for mut s in streams {
        if words.len() < 1024 && s.capacity() <= 16 * CHUNK {
            s.clear();
            words.push(s);
        }
    }
}

/// A list of ours, closed (in the tests: none).
#[cfg(test)]
fn back_list(_kind: u32, _title: usize) -> This {
    std::ptr::NonNull::<u64>::dangling().as_ptr().cast_const().cast()
}

/// A list of ours, closed, for a recording of title list `title`: its host
/// list of the type that list records into (`super::fit_back`).
#[cfg(not(test))]
fn back_list(kind: u32, title: usize) -> This {
    if let Some(back) = held(&BACKS).pop() {
        // SAFETY: a list of ours nobody uses.
        unsafe { (*(back as *mut List)).kind = kind };
        super::fit_back(back as This, title);
        return back as This;
    }
    let list: This = Box::into_raw(super::boxed(kind, std::ptr::null(), false)).cast_const().cast();
    super::close(list);
    super::fit_back(list, title);
    list
}

/// How many translator threads `MUD_THIN_THREADS` asks for, on a PC of
/// `logical` logical processors: a number, 1 to 32; `auto`, half the
/// logical processors between 4 and 16 (16 on a 32-thread CPU, as the Fast
/// set names; 4-8 on a 6- or 8-core one); not set or not read, 8, as before.
fn thread_count(value: Option<&str>, logical: usize) -> usize {
    match value.map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("auto") => (logical / 2).clamp(4, 16),
        v => v.and_then(|v| v.parse().ok()).unwrap_or(8usize).clamp(1, 32),
    }
}

fn start() {
    let logical = std::thread::available_parallelism().map_or(8, std::num::NonZeroUsize::get);
    let threads = thread_count(std::env::var("MUD_THIN_THREADS").ok().as_deref(), logical);
    for i in 0..threads {
        let worker = move || {
            crate::cores::translates();
            crate::queue::no_drain_here();
            TRANSLATOR.set(true);
            LANE.set(i + 1);
            loop {
                let recording = {
                    let mut ready = held(&READY);
                    loop {
                        // Submitted ones first ([`URGENT`], under the same lock).
                        if let Some(r) = held(&URGENT).pop_front() {
                            break r;
                        }
                        match ready.pop_front() {
                            Some(r) => break r,
                            None => {
                                let (r, waited) = WORK.wait_timeout(ready, IDLE).unwrap_or_else(|e| e.into_inner());
                                ready = r;
                                // Nothing to do for a while: the copies this
                                // thread holds (`crate::shadow::let_go_held`)
                                // must not keep windows from going.
                                if waited.timed_out() {
                                    drop(ready);
                                    crate::shadow::let_go_held();
                                    ready = held(&READY);
                                }
                            }
                        }
                    }
                };
                recording.picked();
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| recording.run())).is_err() {
                    crate::host::fail(format_args!("a thread that translates lists panicked"));
                }
            }
        };
        if let Err(e) = std::thread::Builder::new().name(format!("mudskipper-list-{i}")).spawn(worker) {
            tracing::warn!(error = %e, "a thread less to translate lists");
        }
    }
    tracing::info!(threads, "list calls are written down and translated by threads of ours (MUD_THIN=1)");
}

/// The recordings of submitted lists, in order (one that was not begun is left
/// out).
pub(crate) fn submitted(lists: &[This]) -> Arc<[Arc<Recording>]> {
    lists
        .iter()
        .filter(|l| !l.is_null())
        .filter_map(|&l| {
            // SAFETY: the title passes its lists, which nobody records into now.
            let front = unsafe { &mut (*l.cast_mut().cast::<List>()).thin };
            front.close();
            front.submitted = true;
            let recording = front.recording.clone();
            if let Some(r) = &recording
                && !r.done()
            {
                r.submitted_at.store(micros_now(), Relaxed);
                hurry(r);
            }
            recording
        })
        .collect()
}

/// For the frame-rate line.
pub(crate) fn line(frames: f64) {
    if !wanted() || !on() {
        return;
    }
    let s: Vec<f64> = STATS.iter().map(|s| s.swap(0, Relaxed) as f64 / frames).collect();
    let late = [LATE[0].swap(0, Relaxed), LATE[1].swap(0, Relaxed), LATE[2].swap(0, Relaxed)];
    let queued = [QUEUED[0].swap(0, Relaxed), QUEUED[1].swap(0, Relaxed), QUEUED[2].swap(0, Relaxed)];
    let longest = std::mem::take(&mut *held(&LONGEST));
    let (costs, side_ms) = costs_line(frames);
    let memo = crate::draw::memo_line(frames);
    let clamps = crate::draw::batch_passes_line(frames);
    *held(&SHOWN) = Some(detail(&longest, queued[1], side_ms, frames));
    tracing::info!(
        "list calls translated by threads of ours per frame (MUD_THIN): {:.0} in {:.1} ms (all threads), {:.1} lists, {:.1} pieces; left in the middle {:.2}; \
         submitted before translated: {:.1} lists, {:.1} ms late in all, the latest {:.1} ms, moved ahead (MUD_THIN_URGENT) {:.1}; \
         of them waiting for a thread {:.1} ms in all, the longest {:.1} ms; the longest list since the last line {:.1} ms translating ({} calls, {} of them draws and dispatches, {:.1} ms waiting for locks, a {} list; {:.1} ms from its first words translated to its end), \
         {:.2} lists over {} ms a frame; per-draw work found done (MUD_DRAW_MEMO): {}; \
         on these threads (all of them, per frame): {}; {}; read backs given a buffer let go of before {} of {} since the start (MUD_READ_BACK_POOL), \
         copies of textures back asked for during a change of mapping, not waited for, {} (MUD_TEXBACK_NOWAIT); \
         since the start: textures' mapped bytes answered from what the thread kept {} of {} (MUD_MAPPED_CACHE), \
         lists' maps of table entries taken from those of lists gone {}, kept {} (MUD_MEMO_ROOMS); \
         big blocks taken from those kept {}, made {}, kept {}, given back {} (MUD_BIG_KEEP)",
        s[0],
        s[1] / 1000.0,
        s[2],
        CHUNKS.swap(0, Relaxed) as f64 / frames,
        s[3],
        late[0] as f64 / frames,
        late[1] as f64 / 1000.0 / frames,
        late[2] as f64 / 1000.0,
        HURRIED.swap(0, Relaxed) as f64 / frames,
        queued[1] as f64 / 1000.0 / frames,
        queued[2] as f64 / 1000.0,
        longest.busy as f64 / 1000.0,
        longest.calls,
        longest.work,
        longest.waited as f64 / 1000.0,
        match longest.kind {
            0 => "direct",
            2 => "compute",
            3 => "copy",
            _ => "other",
        },
        longest.span as f64 / 1000.0,
        LONG_LISTS.swap(0, Relaxed) as f64 / frames,
        LONG_LIST_US / 1000,
        format_args!(
            "{memo}; clamp passes {:.1} (after a new list {:.1}, stores {:.1}, a copy {:.1}, a wait {:.1}, a full table {:.1}; without the full wait {:.1}, MUD_CLAMP_SKIP_WAIT)",
            clamps[..crate::draw::BATCH_ENDS].iter().sum::<f64>(),
            clamps[0],
            clamps[1],
            clamps[2],
            clamps[3],
            clamps[4],
            clamps[5]
        ),
        costs,
        crate::shadow::held_line(frames),
        crate::host::READ_BACK_COUNTS[0].load(Relaxed),
        crate::host::READ_BACK_COUNTS[0].load(Relaxed) + crate::host::READ_BACK_COUNTS[1].load(Relaxed),
        crate::texback::AMID_CHANGE.load(Relaxed),
        crate::texture::MAPPED_CACHE[0].load(Relaxed),
        crate::texture::MAPPED_CACHE[0].load(Relaxed) + crate::texture::MAPPED_CACHE[1].load(Relaxed),
        crate::draw::ROOM_COUNTS[0].load(Relaxed),
        crate::draw::ROOM_COUNTS[1].load(Relaxed),
        crate::bigalloc::KEPT_COUNTS[0].load(Relaxed),
        crate::bigalloc::KEPT_COUNTS[1].load(Relaxed),
        crate::bigalloc::KEPT_COUNTS[2].load(Relaxed),
        crate::bigalloc::KEPT_COUNTS[3].load(Relaxed)
    );
}

#[inline]
fn front<'a>(this: This) -> &'a mut Front {
    // SAFETY: the title passes one of our lists; a list is recorded by one
    // thread at a time.
    unsafe { &mut (*this.cast_mut().cast::<List>()).thin }
}

/// Lets a host API record at the current position of the title's open list.
/// The caller is the sole writer of this list until its API call returns.
/// Only preceding chunks of this recording have to finish translation.
pub(crate) fn for_external(this: This) -> Option<This> {
    if this.is_null() {
        return None;
    }
    if super::host_list(this).is_some() {
        return Some(this);
    }
    let front = front(this);
    if front.closed {
        return None;
    }
    front.hand_over();
    let recording = front.recording.as_ref()?;
    let mut inner = held(&recording.inner);
    if inner.scheduled {
        inner.waiting_for_back = true;
        inner = recording.moved.wait_while(inner, |i| i.scheduled).unwrap_or_else(|e| e.into_inner());
        inner.waiting_for_back = false;
    }
    (inner.back != 0).then_some(inner.back as This)
}

/// An argument as a word.
trait Word: Copy {
    fn word(self) -> u64;
    fn unword(w: u64) -> Self;
}
macro_rules! words {
    ($($t:ty),*) => { $(impl Word for $t {
        #[inline]
        fn word(self) -> u64 { self as u64 }
        #[inline]
        fn unword(w: u64) -> Self { w as $t }
    })* };
}
words!(u8, u32, i32, u64, This);
impl Word for f32 {
    #[inline]
    fn word(self) -> u64 {
        u64::from(self.to_bits())
    }
    #[inline]
    fn unword(w: u64) -> Self {
        f32::from_bits(w as u32)
    }
}

/// The methods whose arguments are all plain values: the one the title calls,
/// and the call made of it later.
macro_rules! plain {
    ($($op:ident $name:ident = $was:path, ($($a:ident: $t:ty),*);)*) => {
        #[allow(clippy::upper_case_acronyms, non_camel_case_types)]
        #[repr(u64)]
        enum Plain { $($op),* , END }
        /// [`Plain`]'s names, in its order ([`op_name`]).
        const PLAIN_NAMES: &[&str] = &[$(stringify!($op)),*];
        $(extern "system" fn $name(this: This $(, $a: $t)*) {
            front(this).put(Plain::$op as u64, &[$(Word::word($a)),*]);
        })*
        /// Whether `op` was one of them; done on `list`.
        #[inline]
        fn run_plain(op: u64, list: This, w: &[u64]) -> bool {
            match op {
                $(n if n == Plain::$op as u64 => {
                    let mut words = w.iter();
                    $(let $a: $t = Word::unword(words.next().copied().unwrap_or(0));)*
                    let _ = words;
                    $was(list $(, $a)*);
                })*
                _ => return false,
            }
            true
        }
    };
}

plain! {
    TOPOLOGY topology = state::topology, (v: u32);
    STENCIL_REF stencil_ref = state::stencil_ref, (v: u32);
    DEPTH_BOUNDS depth_bounds = state::depth_bounds, (min: f32, max: f32);
    COMPUTE_TABLE compute_table = state::compute_table, (slot: u32, handle: u64);
    GRAPHICS_TABLE graphics_table = state::graphics_table, (slot: u32, handle: u64);
    COMPUTE_CONSTANT compute_constant = state::compute_constant, (slot: u32, value: u32, offset: u32);
    GRAPHICS_CONSTANT graphics_constant = state::graphics_constant, (slot: u32, value: u32, offset: u32);
    COMPUTE_VIEW compute_view = state::compute_view, (slot: u32, address: u64);
    GRAPHICS_VIEW graphics_view = state::graphics_view, (slot: u32, address: u64);
    SET_PIPELINE put_pipeline = super::set_pipeline, (pipeline: This);
    DRAW draw = state::draw, (vertices: u32, instances: u32, first: u32, first_instance: u32);
    DRAW_INDEXED draw_indexed = state::draw_indexed, (indices: u32, instances: u32, first: u32, base: i32, first_instance: u32);
    DISPATCH dispatch = state::dispatch, (x: u32, y: u32, z: u32);
    DISPATCH_X dispatch_x = super::dispatch_x, (x: u32, y: u32, z: u32, flags: u32);
    DISPATCH_MESH dispatch_mesh = state::dispatch_mesh, (x: u32, y: u32, z: u32);
    DISPATCH_MESH_X dispatch_mesh_x = state::dispatch_mesh_x, (x: u32, flags: u64, indirect: u64, payload: u64);
    COPY_BUFFER copy_buffer_region = super::copy_buffer_region, (dst: This, dst_offset: u64, src: This, src_offset: u64, len: u64);
    COPY_RESOURCE copy_resource = super::copy_resource, (dst: This, src: This);
    COPY_RESOURCE_X copy_resource_x = super::copy_resource_x, (dst: This, src: This, flags: u32);
    COPY_MEMORY copy_memory = super::copy_memory, (dst: u64, src: u64, len: u64, flags: u32);
    RESOLVE resolve = super::resolve, (dst: This, dst_sub: u32, src: This, src_sub: u32, format: u32);
    RESOLVE_QUERIES resolve_queries = super::resolve_queries, (heap: This, kind: u32, first: u32, count: u32, buffer: This, offset: u64);
    EXECUTE_INDIRECT execute_indirect = super::execute_indirect, (signature: This, max: u32, arguments: This, offset: u64, count: This, count_offset: u64);
    WRITE32 write32 = super::write32, (address: u64, value: u32, flush: u32, flags: u32);
    WRITE64 write64 = super::write64, (address: u64, value: u64, flush: u32, flags: u32);
    WAIT_VALUE wait_value = super::wait_value, (address: u64, comparison: u32, reference: u32, mask: u32, flags: u32);
    WAIT_VALUE64 wait_value64 = super::wait_value64, (address: u64, comparison: u32, reference: u64);
    SYNC sync = super::sync, (flags: u32, control: u32, address: u64, size: u64);
}

const fn after(n: u64) -> u64 {
    Plain::END as u64 + n
}

/// The calls after [`Plain`]'s, in their order (`after(0)`..).
const AFTER_NAMES: [&str; 17] = [
    "RESET",
    "CLOSE",
    "UPLOAD",
    "BARRIER",
    "BARRIER_GROUPS",
    "VIEWPORTS",
    "SCISSORS",
    "BLEND_FACTOR",
    "HEAPS",
    "COMPUTE_CONSTANTS",
    "GRAPHICS_CONSTANTS",
    "INDEX_BUFFER",
    "VERTEX_BUFFERS",
    "TARGETS",
    "CLEAR_RTV",
    "CLEAR_DSV",
    "COPY_TEXTURE",
];

/// Call codes there are ([`PROFILE`]).
const OPS: usize = Plain::END as usize + AFTER_NAMES.len();

/// A call code's name.
fn op_name(op: usize) -> &'static str {
    match op.checked_sub(Plain::END as usize) {
        None => PLAIN_NAMES.get(op).copied().unwrap_or("?"),
        Some(after) => AFTER_NAMES.get(after).copied().unwrap_or("?"),
    }
}

/// Whether each call a translating thread makes is timed, by its code
/// (`MUD_THIN_PROFILE=1`; off: two clock reads a call, 40,000 calls a
/// frame). For the overlay ([`shown`]): where the threads' time goes.
fn profiling() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_THIN_PROFILE").is_some_and(|v| v == "1"))
}

/// [`profiling`], for the counts others keep for it.
#[inline]
pub(crate) fn profiling_on() -> bool {
    profiling()
}

/// Per call code ([`OPS`]), since the last line: calls timed and their
/// nanoseconds ([`profiling`]).
static PROFILE: [[AtomicU64; 2]; OPS] = [const { [const { AtomicU64::new(0) }; 2] }; OPS];

/// The stages timed with [`profiling`]. Of an indirect execution
/// (`State::execute_indirect`): finding the pipeline, the title buffers of
/// its arguments and count and the host signature; bringing the arguments
/// up to date and clamping them (in a batch, a window or alone); the
/// draw's or dispatch's state; the host call; what follows it. Of the
/// state every draw and dispatch binds (`State::bind`, `prepare_with`):
/// the textures picked by index made ahead; heaps, root signature and
/// pipeline; per shader stage its descriptor tables (their slots made),
/// title memory by address, its user data and its root views; and for
/// draws the vertex and index buffers and targets. Of the descriptor
/// tables (`State::tables`): constant buffers in place and entries read
/// directly; a table's key from its records; a table made before in the
/// list, left as it is or its entries made readable again; one made
/// afresh (from a template or slot by slot). Of each entry read directly
/// (`State::table_entry`): its slot found and its record read; the memo
/// asked and found nothing done (or not asked); the memo found it done and
/// the slot noted; the host slot made (of which the views created, of every
/// draw's slots); what it shows made readable (of which the textures
/// uploaded at a draw's first use, of every draw's).
#[derive(Clone, Copy)]
pub(crate) enum Part {
    Lookups,
    Clamp,
    Prepare,
    Record,
    After,
    EarlyTextures,
    Heaps,
    Tables,
    Memory,
    UserData,
    RootViews,
    Inputs,
    TablesDirect,
    TablesKeys,
    TablesSkipped,
    TablesChecked,
    TablesMade,
    EntryFind,
    EntryCheck,
    EntryDone,
    EntrySlot,
    SlotViews,
    EntryMade,
    Uploads,
}

/// [`Part`]s there are.
const PARTS_N: usize = 24;

const PART_NAMES: [&str; PARTS_N] = [
    "EXECUTE_INDIRECT · lookups",
    "EXECUTE_INDIRECT · refresh and clamp",
    "EXECUTE_INDIRECT · draw state",
    "EXECUTE_INDIRECT · host call",
    "EXECUTE_INDIRECT · after",
    "draw state · early textures",
    "draw state · heaps, root, pipeline",
    "draw state · descriptor tables",
    "draw state · title memory",
    "draw state · user data",
    "draw state · root views",
    "draw state · vertex, index, targets",
    "tables · constants, direct entries",
    "tables · fingerprint",
    "tables · same, skipped",
    "tables · same, entries checked",
    "tables · built",
    "direct entries · find the slot",
    "direct entries · memo, not done",
    "direct entries · memo, done",
    "direct entries · slot made",
    "slot made · of it, views created (all draws)",
    "direct entries · made readable",
    "made readable · of it, texture uploads (all draws)",
];

std::thread_local! {
    /// [`Part`]s timed on this thread since its last stream ([`translate`]
    /// adds them to [`PARTS`]).
    static PARTS_HERE: std::cell::Cell<[[u64; 2]; PARTS_N]> = const { std::cell::Cell::new([[0; 2]; PARTS_N]) };
}

/// Per [`Part`], since the last line: times and nanoseconds.
static PARTS: [[AtomicU64; 2]; PARTS_N] = [const { [const { AtomicU64::new(0) }; 2] }; PARTS_N];

/// Times [`Part`]s one after the other ([`profiling`]; nothing
/// otherwise).
pub(crate) struct Parts(Option<std::time::Instant>);

impl Parts {
    #[inline]
    pub(crate) fn start() -> Parts {
        Parts(profiling().then(std::time::Instant::now))
    }

    /// `part` ended now; the next begins.
    #[inline]
    pub(crate) fn mark(&mut self, part: Part) {
        if let Some(since) = &mut self.0 {
            let now = std::time::Instant::now();
            let ns = now.duration_since(*since).as_nanos() as u64;
            *since = now;
            PARTS_HERE.with(|here| {
                let mut parts = here.get();
                parts[part as usize][0] += 1;
                parts[part as usize][1] += ns;
                here.set(parts);
            });
        }
    }
}
const RESET: u64 = after(0);
const CLOSE: u64 = after(1);
const UPLOAD: u64 = after(2);
const BARRIER: u64 = after(3);
const BARRIER_GROUPS: u64 = after(4);
const VIEWPORTS: u64 = after(5);
const SCISSORS: u64 = after(6);
const BLEND_FACTOR: u64 = after(7);
const HEAPS: u64 = after(8);
const COMPUTE_CONSTANTS: u64 = after(9);
const GRAPHICS_CONSTANTS: u64 = after(10);
const INDEX_BUFFER: u64 = after(11);
const VERTEX_BUFFERS: u64 = after(12);
const TARGETS: u64 = after(13);
const CLEAR_RTV: u64 = after(14);
const CLEAR_DSV: u64 = after(15);
const COPY_TEXTURE: u64 = after(16);

/// The bytes of `count` things at `items` (none if null).
fn bytes_of<'a, T>(items: *const T, count: usize) -> &'a [u8] {
    if items.is_null() || count == 0 {
        return &[];
    }
    // SAFETY: the title passes `count` items.
    unsafe { std::slice::from_raw_parts(items.cast(), count * size_of::<T>()) }
}

/// Where the things are in a stream (null for none).
fn at<T>(w: &[u64], from: usize, count: usize) -> *const T {
    if count == 0 || from >= w.len() { std::ptr::null() } else { w[from..].as_ptr().cast() }
}

/// [`at`] where an empty array is not null.
fn at_or<T>(w: &[u64], from: usize) -> *const T {
    // SAFETY: at most one past the end.
    unsafe { w.as_ptr().add(from.min(w.len())).cast() }
}

/// A view's record as it is now (zeros for no view), so that its slot may be
/// written again: the copy stands for the handle.
fn record(handle: u64) -> [u64; RECORD] {
    let mut words = [0u64; RECORD];
    if handle != 0 {
        // SAFETY: a descriptor slot the title passes (they are larger).
        unsafe {
            std::ptr::copy_nonoverlapping(handle as *const u8, words.as_mut_ptr().cast(), size_of::<RtvRecord>())
        };
    }
    words
}
const RECORD: usize = size_of::<RtvRecord>().div_ceil(8);

extern "system" fn list_close(this: This) -> HRESULT {
    front(this).close();
    S_OK
}
extern "system" fn set_pipeline(this: This, pipeline: This) {
    // Before it is written down: the bind is the first call translated at
    // the call, or the first written down again ([`in_order`]).
    front(this).bound(bakes(pipeline));
    put_pipeline(this, pipeline);
}
extern "system" fn list_reset(this: This, allocator: This, pipeline: This) -> HRESULT {
    if allocator.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: the title passes one of our lists.
    let kind = unsafe { (*this.cast::<List>()).kind };
    front(this).begin(kind, pipeline, this as usize);
    S_OK
}
extern "system" fn list_reset_x(this: This, allocator: This, pipeline: This, _flags: u32) -> HRESULT {
    list_reset(this, allocator, pipeline)
}
/// As [`super::allocate_upload`]: 32-bit size and alignment.
extern "system" fn allocate_upload(this: This, size: u32, alignment: u32) -> *mut u8 {
    let align = (alignment as usize).max(16);
    let Some(len) = (size as usize).checked_add(align) else {
        return std::ptr::null_mut();
    };
    if this.is_null() || !align.is_power_of_two() {
        return std::ptr::null_mut();
    }
    let front = front(this);
    if front.closed || front.recording.is_none() {
        return std::ptr::null_mut();
    }
    let Some(mut block) = Upload::new(len) else {
        return std::ptr::null_mut();
    };
    let start = block.start();
    // SAFETY: the offset is below `align`, so `size` bytes fit after it.
    let place = unsafe { start.add(start.align_offset(align)) };
    front.put(UPLOAD, &[Box::into_raw(Box::new(block)) as u64]);
    place
}
extern "system" fn barrier(this: This, count: u32, barriers: *const Barrier) -> u32 {
    if !barriers.is_null() {
        front(this).put_with(BARRIER, &[u64::from(count)], &[bytes_of(barriers, count as usize)]);
    }
    0
}
/// `(count, carried)`, and with `MUD_PRECISE_BARRIERS=1` the groups and
/// their barriers ([`super::groups::blobs`]); without them the translator
/// drains.
extern "system" fn barrier_groups(this: This, count: u32, groups: *const u8) {
    // SAFETY: the title passes `count` groups, or null. (Carried too for
    // the alias pool's textures taken into use, `MUD_ALIAS_SHARE`.)
    let blobs = if super::groups::on() || crate::poolheap::on() { unsafe { super::groups::blobs(count, groups.cast()) } } else { None };
    match blobs {
        Some(blobs) => front(this).put_with(BARRIER_GROUPS, &[u64::from(count), 1], &blobs),
        None => front(this).put(BARRIER_GROUPS, &[u64::from(count), 0]),
    }
}
extern "system" fn viewports(this: This, count: u32, items: *const D3D12_VIEWPORT) {
    let count = if items.is_null() { 0 } else { count };
    front(this).put_with(VIEWPORTS, &[u64::from(count)], &[bytes_of(items, count as usize)]);
}
extern "system" fn scissors(this: This, count: u32, items: *const RECT) {
    let count = if items.is_null() { 0 } else { count };
    front(this).put_with(SCISSORS, &[u64::from(count)], &[bytes_of(items, count as usize)]);
}
extern "system" fn blend_factor(this: This, factor: *const [f32; 4]) {
    let given = !factor.is_null();
    front(this).put_with(BLEND_FACTOR, &[u64::from(given)], &[bytes_of(factor, usize::from(given))]);
}
extern "system" fn heaps(this: This, count: u32, items: *const This) {
    let count = if items.is_null() { 0 } else { count };
    front(this).put_with(HEAPS, &[u64::from(count)], &[bytes_of(items, count as usize)]);
}
fn constants(this: This, op: u64, slot: u32, count: u32, values: *const u32, offset: u32) {
    let count = if values.is_null() { 0 } else { count };
    front(this).put_with(
        op,
        &[u64::from(slot) | u64::from(offset) << 32, u64::from(count)],
        &[bytes_of(values, count as usize)],
    );
}
extern "system" fn compute_constants(this: This, slot: u32, count: u32, values: *const u32, offset: u32) {
    constants(this, COMPUTE_CONSTANTS, slot, count, values, offset);
}
extern "system" fn graphics_constants(this: This, slot: u32, count: u32, values: *const u32, offset: u32) {
    constants(this, GRAPHICS_CONSTANTS, slot, count, values, offset);
}
extern "system" fn index_buffer(this: This, view: *const IndexView) {
    let given = !view.is_null();
    front(this).put_with(INDEX_BUFFER, &[u64::from(given)], &[bytes_of(view, usize::from(given))]);
}
extern "system" fn vertex_buffers(this: This, start: u32, count: u32, views: *const VertexView) {
    let given = !views.is_null();
    front(this).put_with(
        VERTEX_BUFFERS,
        &[u64::from(start) | u64::from(count) << 32, u64::from(given)],
        &[bytes_of(views, count as usize)],
    );
}
extern "system" fn targets(this: This, count: u32, handles: *const u64, one_range: i32, depth: *const u64) {
    let count = if handles.is_null() { 0 } else { (count as usize).min(8) };
    // SAFETY: the title passes a handle or null.
    let depth = unsafe { depth.as_ref() }.copied().unwrap_or(0);
    let mut records = [0u64; RECORD * 9];
    let mut present = 0u64;
    for i in 0..count {
        // SAFETY: the title passes `count` handles, or the first of a range
        // of views of 128 bytes.
        let handle = unsafe { if one_range != 0 { *handles + 128 * i as u64 } else { *handles.add(i) } };
        present |= u64::from(handle != 0) << i;
        records[i * RECORD..(i + 1) * RECORD].copy_from_slice(&record(handle));
    }
    records[count * RECORD..(count + 1) * RECORD].copy_from_slice(&record(depth));
    let records = &records[..(count + 1) * RECORD];
    front(this).put_with(
        TARGETS,
        &[count as u64, present, u64::from(depth != 0)],
        &[bytes_of(records.as_ptr(), records.len())],
    );
}
extern "system" fn clear_rtv(this: This, handle: u64, color: *const [f32; 4], count: u32, rects: *const Rect) {
    if handle == 0 || color.is_null() {
        return;
    }
    let count = if rects.is_null() { 0 } else { count };
    let view = record(handle);
    front(this).put_with(
        CLEAR_RTV,
        &[u64::from(count)],
        &[bytes_of(view.as_ptr(), RECORD), bytes_of(color, 1), bytes_of(rects, count as usize)],
    );
}
extern "system" fn clear_dsv(
    this: This,
    handle: u64,
    flags: u32,
    depth: f32,
    stencil: u8,
    count: u32,
    rects: *const Rect,
) {
    if handle == 0 {
        return;
    }
    let count = if rects.is_null() { 0 } else { count };
    let view = record(handle);
    front(this).put_with(
        CLEAR_DSV,
        &[u64::from(count), u64::from(flags) | u64::from(stencil) << 32, Word::word(depth)],
        &[bytes_of(view.as_ptr(), RECORD), bytes_of(rects, count as usize)],
    );
}
extern "system" fn copy_texture_region(
    this: This,
    dst: *const CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: *const CopyLocation,
    source_box: *const [u32; 6],
) {
    if dst.is_null() || src.is_null() {
        return;
    }
    let boxed = !source_box.is_null();
    front(this).put_with(
        COPY_TEXTURE,
        &[u64::from(x) | u64::from(y) << 32, u64::from(z) | u64::from(boxed) << 32],
        &[bytes_of(dst, 1), bytes_of(src, 1), bytes_of(source_box, usize::from(boxed))],
    );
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

/// Makes the calls of a stream on `list`: how many, whether the last one
/// closed it, and how many of them drew or dispatched. Once `left` says so only what must not be lost is done.
fn translate(list: This, stream: &[u64], left: impl Fn() -> bool) -> (u64, bool, u64) {
    let (mut i, mut calls, mut closed, mut work) = (0, 0, false, 0);
    let mut skip = left();
    let profile = profiling();
    let mut times = [[0u64; 2]; OPS];
    while i < stream.len() {
        let (op, len) = (stream[i] & 0xffff, (stream[i] >> 16) as usize);
        let w = &stream[i + 1..i + 1 + len];
        i += 1 + len;
        calls += 1;
        if calls % 64 == 0 {
            skip = left();
        }
        if op == UPLOAD {
            // SAFETY: made by `allocate_upload`, named once.
            let block = *unsafe { Box::from_raw(w[0] as *mut Upload) };
            // SAFETY: a list of ours.
            let uploads = unsafe { &(*list.cast::<List>()).uploads };
            held(uploads).push(block);
            continue;
        }
        if skip && op != CLOSE && op != RESET {
            continue;
        }
        work += u64::from(WORK_OPS.contains(&op));
        let began = profile.then(std::time::Instant::now);
        closed |= run_one(op, list, w);
        if let Some(began) = began {
            let t = &mut times[(op as usize).min(OPS - 1)];
            t[0] += 1;
            t[1] += began.elapsed().as_nanos() as u64;
        }
    }
    if profile {
        for (sum, t) in PROFILE.iter().zip(times).filter(|(_, t)| t[0] > 0) {
            sum[0].fetch_add(t[0], Relaxed);
            sum[1].fetch_add(t[1], Relaxed);
        }
        for (sum, t) in PARTS.iter().zip(PARTS_HERE.take()).filter(|(_, t)| t[0] > 0) {
            sum[0].fetch_add(t[0], Relaxed);
            sum[1].fetch_add(t[1], Relaxed);
        }
    }
    (calls, closed, work)
}

/// One call of a stream, made on `list`: whether it closed the list.
fn run_one(op: u64, list: This, w: &[u64]) -> bool {
    if run_plain(op, list, w) {
        return false;
    }
    let n = w.first().map_or(0, |&n| n as usize);
    match op {
        RESET => {
            // (Only whether there is an allocator is looked at.)
            let allocator: This = std::ptr::NonNull::<u64>::dangling().as_ptr().cast_const().cast();
            super::reset(list, allocator, w[0] as This);
        }
        CLOSE => {
            super::close(list);
            return true;
        }
        BARRIER => {
            super::barrier(list, n as u32, at_or(w, 1));
        }
        BARRIER_GROUPS => {
            let carried = w.get(1) == Some(&1);
            let groups = if carried { super::groups::rebuild(n as u32, &w[2..]) } else { None };
            let at = groups.as_ref().map_or(std::ptr::null(), |g| g.as_ptr().cast());
            super::barrier_groups(list, n as u32, at);
        }
        VIEWPORTS => state::viewports(list, n as u32, at(w, 1, n)),
        SCISSORS => state::scissors(list, n as u32, at(w, 1, n)),
        BLEND_FACTOR => state::blend_factor(list, at(w, 1, n)),
        HEAPS => state::heaps(list, n as u32, at(w, 1, n)),
        COMPUTE_CONSTANTS => {
            state::compute_constants(list, w[0] as u32, w[1] as u32, at(w, 2, w[1] as usize), (w[0] >> 32) as u32)
        }
        GRAPHICS_CONSTANTS => {
            state::graphics_constants(list, w[0] as u32, w[1] as u32, at(w, 2, w[1] as usize), (w[0] >> 32) as u32)
        }
        INDEX_BUFFER => state::index_buffer(list, at(w, 1, n)),
        VERTEX_BUFFERS => {
            let views = if w[1] != 0 { at_or(w, 2) } else { std::ptr::null() };
            state::vertex_buffers(list, w[0] as u32, (w[0] >> 32) as u32, views);
        }
        TARGETS => {
            let mut handles = [0u64; 8];
            let place = |k: usize| w[3 + k * RECORD..].as_ptr() as u64;
            for (k, h) in handles.iter_mut().enumerate().take(n) {
                if w[1] >> k & 1 != 0 {
                    *h = place(k);
                }
            }
            let depth = if w[2] != 0 { place(n) } else { 0 };
            state::targets(list, n as u32, handles.as_ptr(), 0, &depth);
        }
        CLEAR_RTV => {
            super::clear_rtv(
                list,
                w[1..].as_ptr() as u64,
                at_or(w, 1 + RECORD),
                n as u32,
                at(w, 1 + RECORD + 2, n),
            );
        }
        CLEAR_DSV => {
            super::clear_dsv(
                list,
                w[3..].as_ptr() as u64,
                w[1] as u32,
                Word::unword(w[2]),
                (w[1] >> 32) as u8,
                n as u32,
                at(w, 3 + RECORD, n),
            );
        }
        COPY_TEXTURE => {
            let step = size_of::<CopyLocation>().div_ceil(8);
            let boxed = (w[1] >> 32) as usize;
            super::copy_texture_region(
                list,
                at_or(w, 2),
                w[0] as u32,
                (w[0] >> 32) as u32,
                w[1] as u32,
                at_or(w, 2 + step),
                at(w, 2 + 2 * step, boxed),
            );
        }
        _ => {}
    }
    false
}

/// The calls that draw or dispatch ([`translate`]'s count of them).
const WORK_OPS: [u64; 7] = [
    Plain::DRAW as u64,
    Plain::DRAW_INDEXED as u64,
    Plain::DISPATCH as u64,
    Plain::DISPATCH_X as u64,
    Plain::DISPATCH_MESH as u64,
    Plain::DISPATCH_MESH_X as u64,
    Plain::EXECUTE_INDIRECT as u64,
];

/// The table of a list whose calls are written down: that of the others with
/// the methods that record replaced (slots as in [`super::METHODS`]).
pub(super) const fn table(newer: bool) -> [*const (); 160] {
    let mut f = super::list_table(newer);
    let mut i = 0;
    while i < MINE.len() {
        let (slot, method) = MINE[i];
        f[if newer { newer_slot(slot) } else { slot }] = method;
        i += 1;
    }
    if newer {
        f[146] = barrier_groups as *const ();
        f[148] = allocate_upload as *const ();
    }
    f
}

const MINE: [(usize, *const ()); 50] = [
    (9, list_close as *const ()),
    (10, list_reset as *const ()),
    (12, draw as *const ()),
    (13, draw_indexed as *const ()),
    (14, dispatch as *const ()),
    (15, copy_buffer_region as *const ()),
    (16, copy_texture_region as *const ()),
    (17, copy_resource as *const ()),
    (19, resolve as *const ()),
    (20, topology as *const ()),
    (21, viewports as *const ()),
    (22, scissors as *const ()),
    (23, blend_factor as *const ()),
    (24, stencil_ref as *const ()),
    (25, set_pipeline as *const ()),
    (26, barrier as *const ()),
    (30, resolve_queries as *const ()),
    (32, heaps as *const ()),
    (35, compute_table as *const ()),
    (36, graphics_table as *const ()),
    (37, compute_constant as *const ()),
    (38, graphics_constant as *const ()),
    (39, compute_constants as *const ()),
    (40, graphics_constants as *const ()),
    (41, compute_view as *const ()),
    (42, graphics_view as *const ()),
    (43, compute_view as *const ()),
    (44, graphics_view as *const ()),
    (45, compute_view as *const ()),
    (46, graphics_view as *const ()),
    (47, index_buffer as *const ()),
    (48, vertex_buffers as *const ()),
    (50, targets as *const ()),
    (51, clear_dsv as *const ()),
    (52, clear_rtv as *const ()),
    (59, execute_indirect as *const ()),
    (60, copy_memory as *const ()),
    (68, depth_bounds as *const ()),
    (69, write32 as *const ()),
    (70, write64 as *const ()),
    (71, wait_value as *const ()),
    (72, wait_value64 as *const ()),
    (78, dispatch_x as *const ()),
    (83, copy_texture_region_x as *const ()),
    (84, copy_resource_x as *const ()),
    (98, dispatch_mesh_x as *const ()),
    (127, dispatch_mesh as *const ()),
    (129, sync as *const ()),
    (130, sync as *const ()),
    (137, list_reset_x as *const ()),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// The pipeline the tests take for one of the bake's.
    pub(super) const BAKE: This = 0x1000 as This;

    /// What the tests' translation saw: the value of each `TOPOLOGY` call,
    /// and whether the title's thread translated it.
    static LOG: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());
    thread_local! { static TITLE: Cell<bool> = const { Cell::new(false) }; }

    /// [`super::translate`] in the tests: no list is made, the calls are
    /// written into [`LOG`].
    pub(super) fn translate(_list: This, stream: &[u64]) -> (u64, bool, u64) {
        // (The real one, which the tests leave out.)
        let _ = |list: This, s: &[u64]| super::translate(list, s, || false);
        let (mut i, mut calls, mut closed) = (0, 0, false);
        while i < stream.len() {
            let (op, len) = (stream[i] & 0xffff, (stream[i] >> 16) as usize);
            let w = &stream[i + 1..i + 1 + len];
            i += 1 + len;
            calls += 1;
            if op == CLOSE {
                closed = true;
            } else if op == Plain::TOPOLOGY as u64 {
                held(&LOG).push((w[0], TITLE.get()));
            }
        }
        (calls, closed, 0)
    }

    /// A list that binds a pipeline of the bake is translated at the
    /// title's calls from there on, after what it and other lists handed
    /// over before, and written down again once it binds another; the
    /// other lists are not (foxhound's test).
    #[test]
    fn a_bake_is_translated_at_the_call_after_what_came_before() {
        TITLE.set(true);
        let stop = Arc::new(AtomicBool::new(false));
        // A slow thread of ours.
        let worker = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                loop {
                    let next = {
                        let ready = held(&READY);
                        let (mut ready, _) = WORK
                            .wait_timeout_while(ready, std::time::Duration::from_millis(10), |r| r.is_empty())
                            .unwrap_or_else(|e| e.into_inner());
                        ready.pop_front()
                    };
                    match next {
                        Some(r) => {
                            std::thread::sleep(std::time::Duration::from_millis(20));
                            r.run();
                        }
                        None if stop.load(Acquire) => break,
                        None => {}
                    }
                }
            })
        };
        let topology = Plain::TOPOLOGY as u64;
        let (mut a, mut b) = (Front::default(), Front::default());
        a.begin(0, std::ptr::null(), 0);
        b.begin(0, std::ptr::null(), 0);
        b.put(topology, &[1]);
        b.hand_over();
        a.put(topology, &[2]);
        assert!(held(&LOG).is_empty());
        a.bound(bakes(BAKE));
        {
            let mut log = held(&LOG).clone();
            log.sort();
            assert_eq!(log, [(1, false), (2, false)]);
        }
        a.put(topology, &[3]);
        assert_eq!(held(&LOG).last(), Some(&(3, true)));
        b.put(topology, &[4]);
        a.bound(bakes(std::ptr::null()));
        a.put(topology, &[5]);
        assert_eq!(held(&LOG).len(), 3);
        a.close();
        b.close();
        a.recording.as_ref().unwrap().wait();
        b.recording.as_ref().unwrap().wait();
        let log = held(&LOG).clone();
        assert_eq!(log.len(), 5);
        assert!(log[3..].contains(&(4, false)) && log[3..].contains(&(5, false)));
        stop.store(true, Release);
        worker.join().unwrap();
    }

    /// Every method of the tables that records is written down too: what is
    /// left in both tables alike records nothing.
    #[test]
    fn auto_translator_threads_are_half_the_processors_from_4_to_16() {
        assert_eq!(thread_count(Some("auto"), 32), 16);
        assert_eq!(thread_count(Some(" AUTO "), 64), 16);
        assert_eq!(thread_count(Some("auto"), 16), 8);
        assert_eq!(thread_count(Some("auto"), 12), 6);
        assert_eq!(thread_count(Some("auto"), 4), 4);
        assert_eq!(thread_count(Some("auto"), 1), 4);
        // A number wins; nothing or a bad value: 8, as before.
        assert_eq!(thread_count(Some("16"), 8), 16);
        assert_eq!(thread_count(Some("99"), 8), 32);
        assert_eq!(thread_count(Some("0"), 8), 1);
        assert_eq!(thread_count(None, 32), 8);
        assert_eq!(thread_count(Some("many"), 32), 8);
    }

    #[test]
    fn every_recording_method_is_written_down() {
        const NOTHING: [usize; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 28, 29, 33, 34, 73, 99, 124];
        let mine: Vec<usize> = MINE.iter().map(|m| m.0).collect();
        for (slot, _) in METHODS.iter().chain(MORE_METHODS.iter()) {
            assert!(mine.contains(slot) != NOTHING.contains(slot), "slot {slot}");
        }
        for &slot in &mine {
            assert!(
                METHODS.iter().chain(MORE_METHODS.iter()).any(|m| m.0 == slot),
                "slot {slot} is written down and not there"
            );
        }
    }

    /// Every call code has its own name, in the order of the codes.
    #[test]
    fn every_call_code_has_a_name() {
        let names: Vec<&str> = (0..OPS).map(op_name).collect();
        assert!(!names.contains(&"?"));
        assert_eq!(names.iter().collect::<std::collections::HashSet<_>>().len(), OPS);
        assert_eq!(op_name(Plain::DRAW_INDEXED as usize), "DRAW_INDEXED");
        assert_eq!(op_name(Plain::SYNC as usize), "SYNC");
        assert_eq!(op_name(RESET as usize), "RESET");
        assert_eq!(op_name(BARRIER as usize), "BARRIER");
        assert_eq!(op_name(COPY_TEXTURE as usize), "COPY_TEXTURE");
        assert_eq!(op_name(OPS), "?");
    }

    /// The stages of an indirect execution are timed one after the other,
    /// each from where the last ended, only when profiling.
    #[test]
    fn indirect_stages_follow_each_other() {
        PARTS_HERE.set([[0; 2]; PARTS_N]);
        let mut parts = Parts(Some(std::time::Instant::now()));
        std::thread::sleep(std::time::Duration::from_millis(2));
        parts.mark(Part::Lookups);
        parts.mark(Part::Clamp);
        parts.mark(Part::Clamp);
        let here = PARTS_HERE.take();
        assert_eq!([here[0][0], here[1][0], here[2][0]], [1, 2, 0]);
        assert!(here[0][1] >= 2_000_000 && here[1][1] < here[0][1], "{here:?}");
        // Not profiling: nothing.
        let mut off = Parts(None);
        off.mark(Part::Prepare);
        assert_eq!(PARTS_HERE.take(), [[0; 2]; PARTS_N]);
    }

    /// Every stage has its own name.
    #[test]
    fn every_stage_has_a_name() {
        assert_eq!(Part::Uploads as usize + 1, PARTS_N);
        assert_eq!(PART_NAMES.iter().collect::<std::collections::HashSet<_>>().len(), PARTS_N);
        assert_eq!(PART_NAMES[Part::Tables as usize], "draw state · descriptor tables");
    }

    /// The overlay's detail: the side work largest first without the
    /// mapped waits counted inside others, the calls by time.
    #[test]
    fn the_detail_ranks_what_took_longest() {
        let longest = Longest { busy: 29_400, calls: 2_100, span: 0, work: 612, waited: 3_100, kind: 0 };
        let mut side = [0.0; 11];
        side[Cost::Texture as usize] = 4.0;
        side[Cost::Buffer as usize] = 2.0;
        side[Cost::Mapped as usize] = 9.0;
        side[Cost::Slot as usize] = 3.0;
        let d = detail(&longest, 6_000, side, 2.0);
        assert_eq!(d.slowest, (29.4, 2_100, 612, 3.1, "direct"));
        assert_eq!(d.waited_for_thread_ms, 3.0);
        assert_eq!(d.side, vec![("textures made", 4.0), ("slot locks", 3.0), ("buffers made", 2.0)]);
    }

    /// Arguments come out of a stream as they went in.
    #[test]
    fn a_stream_gives_back_what_was_written() {
        let mut f = Front::default();
        f.recording = Some(Arc::new(Recording::new(0)));
        f.put(Plain::DRAW_INDEXED as u64, &[3, 1, 0, Word::word(-7i32), 5]);
        let viewport = [1.0f32, 2.0, 3.0, 4.0, 0.0, 1.0];
        f.put_with(VIEWPORTS, &[1], &[bytes_of(viewport.as_ptr(), 6)]);
        f.put_with(COMPUTE_CONSTANTS, &[4 | 2 << 32, 3], &[bytes_of([7u32, 8, 9].as_ptr(), 3)]);
        let s = std::mem::take(&mut f.words);
        assert_eq!((s[0] & 0xffff, s[0] >> 16), (Plain::DRAW_INDEXED as u64, 5));
        assert_eq!(<i32 as Word>::unword(s[4]), -7);
        let w = &s[6..];
        assert_eq!((w[0] & 0xffff, w[0] >> 16, w[1]), (VIEWPORTS, 4, 1));
        // SAFETY: what was written just now.
        assert_eq!(unsafe { *at::<[f32; 6]>(&w[1..], 1, 1) }, viewport);
        let w = &w[5..];
        assert_eq!((w[0] & 0xffff, w[0] >> 16), (COMPUTE_CONSTANTS, 4));
        // SAFETY: as above.
        assert_eq!(unsafe { *at::<[u32; 3]>(&w[1..], 2, 3) }, [7, 8, 9]);
        assert!(at::<u32>(&w[1..], 2, 0).is_null());
    }

    /// A view's record is the one at the call, also if its slot is written
    /// again right after.
    #[test]
    fn a_target_is_the_one_at_the_call() {
        let mut slot = [0x5256_5476u64, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let kept = record(slot.as_ptr() as u64);
        slot[1] = 99;
        assert_eq!(slot[1], 99);
        assert_eq!(kept[1], 2);
        assert_eq!(record(0), [0; RECORD]);
    }

    /// R2 / M4: `Recording::on_done` invokes immediately if already done, or
    /// once translation completes; `claim_prep` succeeds at most once.
    #[test]
    fn recording_on_done_and_claim_prep() {
        let rec = Arc::new(Recording::new(0));
        assert!(rec.claim_prep());
        assert!(!rec.claim_prep(), "second claim on the same recording must fail");

        let fired = Arc::new(AtomicU64::new(0));
        let f1 = fired.clone();
        rec.on_done(move || {
            f1.fetch_add(1, Relaxed);
        });
        assert_eq!(fired.load(Relaxed), 0);

        // Simulate translation completion.
        let callbacks = {
            let mut inner = held(&rec.inner);
            inner.closed = true;
            rec.done.store(true, Release);
            std::mem::take(&mut inner.on_done)
        };
        for cb in callbacks {
            cb();
        }
        assert_eq!(fired.load(Relaxed), 1);

        // Registering after completion fires immediately on the caller thread.
        let f2 = fired.clone();
        rec.on_done(move || {
            f2.fetch_add(10, Relaxed);
        });
        assert_eq!(fired.load(Relaxed), 11);
    }
}
