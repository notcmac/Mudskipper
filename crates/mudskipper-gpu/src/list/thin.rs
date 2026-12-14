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
    /// The title thread that began the recording and how many recordings it
    /// had begun before ([`began_mark`]; 0: none yet), for
    /// [`submitted_together`].
    began: u64,
    /// `MUD_THIN_SPLIT` stage 1 ([`super::split`]): the segments of this
    /// recording before `recording`, in order; the light pass over its calls;
    /// the type and title list of its recordings.
    earlier: Vec<Arc<Recording>>,
    light: Option<Box<super::split::Light>>,
    kind: u32,
    title: usize,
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
        let earlier = std::mem::take(&mut self.earlier);
        for recording in earlier.into_iter().chain(self.recording.take()) {
            if !self.submitted {
                recording.abandoned.store(true, Release);
            }
        }
        self.light = None;
        self.words.clear();
    }

    /// Begins a recording of title list `title`, with `pipeline` bound.
    pub(super) fn begin(&mut self, kind: u32, pipeline: This, title: usize) {
        self.leave();
        let recording = Arc::new(Recording::with_title(kind, title));
        live(&recording);
        self.recording = Some(recording);
        // (`MUD_THIN_SPLIT`: every recording, as long as any may be split.
        // Run 1 of 2026-12-10 split none when only lists long the time before
        // were looked at: the title takes its list objects from a pool, so the
        // heaviest pass seldom lands on the one that was heavy last.)
        (self.kind, self.title) = (kind, title);
        if super::split::splitting() {
            self.light = Some(Box::default());
        }
        self.closed = false;
        self.submitted = false;
        self.here = false;
        self.began = began_mark();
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
        // (`MUD_THIN_SPLIT`: no more segments after a bake's bind; those
        // before it are what was written of this list before.)
        self.light = None;
        // (`MUD_BAKE_HURRY`: what is waited for goes ahead of what is not,
        // and what no thread of ours has begun is translated here.)
        let hurry = bake_hurry();
        if hurry {
            hurry_bake(self.earlier.iter());
        }
        for earlier in &self.earlier {
            if hurry {
                help_bake(earlier);
            }
            earlier.caught_up();
        }
        let began = std::time::Instant::now();
        if in_order() >= 2 {
            let live: Vec<Arc<Recording>> = held(&LIVE).iter().filter_map(std::sync::Weak::upgrade).collect();
            let others: Vec<&Arc<Recording>> = live.iter().filter(|r| !Arc::ptr_eq(r, &recording)).collect();
            if hurry {
                hurry_bake(others.iter().copied().chain([&recording]));
            }
            for other in others {
                if hurry {
                    help_bake(other);
                }
                other.caught_up();
            }
        } else if hurry {
            hurry_bake([&recording].into_iter());
        }
        if hurry {
            help_bake(&recording);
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
        if self.light.is_some() {
            self.split_before(op);
        }
        let at = self.words.len();
        self.words.push(op | (args.len() as u64) << 16);
        self.words.extend_from_slice(args);
        if self.light.is_some() {
            self.light_after(at);
        }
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
        if self.light.is_some() {
            self.split_before(op);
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
        if self.light.is_some() {
            self.light_after(at);
        }
        if self.here {
            self.run_here();
        } else if self.words.len() >= CHUNK {
            self.hand_over();
        }
    }

    /// `MUD_THIN_SPLIT` stage 1: before call `op` is written down, whether
    /// the list is split here ([`super::split::Light::split_here`]), and then
    /// it is ([`Self::split`]). Not while calls are translated at the call.
    fn split_before(&mut self, op: u64) {
        let Some(light) = self.light.as_deref_mut() else { return };
        if light.split_here(split_kind(op)) && !self.here {
            self.split();
        }
    }

    /// The call written down at `at` of the words, on the light pass.
    fn light_after(&mut self, at: usize) {
        let Some(light) = self.light.as_deref_mut() else { return };
        let op = self.words[at] & 0xffff;
        if !is_state_op(op) {
            return;
        }
        // (Its cost on the title's thread: one call in 64 timed by the time
        // stamp counter, the counter's own cost taken off, kept with the light
        // pass until it goes. Timed by `Instant`, two system clock reads of
        // some 30-40 ns each, it read 2.3 ms a frame, most of it the timing.)
        light.calls += 1;
        let started = (light.calls % 64 == 0).then(tsc);
        let w = &self.words[at + 1..];
        light_one(op, light, w);
        if op == TARGETS {
            // (Their records, by value: the words move on. Kept in one buffer.)
            let targets = light.targets.get_or_insert_with(Vec::new);
            targets.clear();
            targets.extend_from_slice(w);
        }
        if let Some(started) = started {
            let cycles = tsc().saturating_sub(started).saturating_sub(tsc_pair());
            if let Some(rate) = cycles_per_us() {
                light.ns += (64.0 * cycles as f64 * 1000.0 / rate) as u64;
            }
        }
    }

    /// `MUD_THIN_SPLIT` stage 1: the list is split here. The segment written
    /// so far ends ([`CLOSE`]) and goes to our threads; a new one begins with
    /// what the title has set ([`SEGMENT`], then its render targets by their
    /// records), and the calls go on in it. Each segment is a recording of
    /// its own, translated by whichever thread takes it, on a list of ours of
    /// its own; the title's submission takes them in order ([`submitted`]),
    /// as it would lists submitted one after another.
    fn split(&mut self) {
        let Some(light) = self.light.as_deref() else { return };
        let (title, targets) = (light.title.clone(), light.targets.clone());
        self.put_raw(CLOSE, &[]);
        self.hand_over();
        let next = Arc::new(Recording::with_title(self.kind, self.title));
        live(&next);
        if let Some(previous) = self.recording.replace(next) {
            self.earlier.push(previous);
        }
        let boxed: *mut crate::draw::title::TitleState = Box::into_raw(Box::new(title));
        self.put_raw(SEGMENT, &[boxed as u64]);
        if let Some(targets) = targets {
            self.put_raw(TARGETS, &targets);
        }
        super::split::segment_begun();
    }

    /// Words of a call of ours, written down as they are (no split point,
    /// no light pass, not handed over).
    fn put_raw(&mut self, op: u64, args: &[u64]) {
        self.words.push(op | (args.len() as u64) << 16);
        self.words.extend_from_slice(args);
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
        // (A test that looks at the words keeps them from the threads.)
        #[cfg(test)]
        let schedule = schedule && !tests::KEEP_HERE.get();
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

/// Whether the recordings a bake's bind waits for ([`in_order`]) are hurried
/// (`MUD_BAKE_HURRY=1`; off by default; with `MUD_AB` naming it, on and off
/// while the title runs; the fps plan's 1.2, 2026-12-14): those that wait
/// for a thread of ours go ahead of every recording not submitted
/// ([`hurry_bake`]: behind the submitted ones, which the line stands at),
/// and the title's thread translates itself each it comes to that no thread
/// has begun ([`help_bake`]), up to what was handed over when it came: the
/// same calls in the same order, on its thread instead of one of ours, as
/// the bake's own calls already are. In heavy traffic (the drives of
/// 2026-12-13) the title stood 49-56 ms a second at these binds (94-189 ms in
/// the heaviest seconds), the most of its lead-in to its first submission.
fn bake_hurry() -> bool {
    match bake_hurry_bit() {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// Whether [`bake_hurry`] is on or `MUD_AB` may turn it on.
fn bake_hurry_armed() -> bool {
    !matches!(bake_hurry_bit(), Ok(false))
}

fn bake_hurry_bit() -> &'static Result<bool, u32> {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    BIT.get_or_init(|| {
        let bit = match crate::ab::bit("MUD_BAKE_HURRY") {
            Some(bit) => Err(bit),
            None => Ok(crate::switch::on("MUD_BAKE_HURRY")),
        };
        if bit != Ok(false) {
            tracing::info!(
                ab = bit.is_err(),
                "the lists a bake's bind waits for are hurried, and those no thread has begun are translated by the waiting thread (MUD_BAKE_HURRY)"
            );
        }
        bit
    })
}

/// Since the last line ([`bake_hurry`]): recordings moved ahead, those the
/// title's thread translated itself, and the microseconds that took.
static BAKE_HELP: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// [`bake_hurry`]: of `waited`, those waiting among [`READY`] go to the end
/// of [`URGENT`], in this order.
fn hurry_bake<'a>(waited: impl Iterator<Item = &'a Arc<Recording>>) {
    let wanted: std::collections::HashSet<usize> = waited.map(|r| Arc::as_ptr(r) as usize).collect();
    if wanted.is_empty() {
        return;
    }
    let mut ready = held(&READY);
    if ready.is_empty() {
        return;
    }
    let moved = move_ahead(&mut ready, &mut held(&URGENT), &wanted);
    BAKE_HELP[0].fetch_add(moved, Relaxed);
}

/// [`hurry_bake`]'s move: of `ready`, those `wanted` names (by address) go to
/// the end of `urgent`, in their order; how many.
fn move_ahead(ready: &mut VecDeque<Arc<Recording>>, urgent: &mut VecDeque<Arc<Recording>>, wanted: &std::collections::HashSet<usize>) -> u64 {
    let mut moved = 0;
    ready.retain(|r| {
        if wanted.contains(&(Arc::as_ptr(r) as usize)) {
            urgent.push_back(r.clone());
            moved += 1;
            false
        } else {
            true
        }
    });
    moved
}

/// Takes `recording` out of the recordings that wait for a thread of ours
/// ([`URGENT`], [`READY`]): whether it was there (then nobody translates it
/// but the caller, until it gives it back).
fn take_waiting(recording: &Arc<Recording>) -> bool {
    let mut ready = held(&READY);
    let mut urgent = held(&URGENT);
    if let Some(at) = urgent.iter().position(|r| Arc::ptr_eq(r, recording)) {
        urgent.remove(at);
        return true;
    }
    drop(urgent);
    if let Some(at) = ready.iter().position(|r| Arc::ptr_eq(r, recording)) {
        ready.remove(at);
        return true;
    }
    false
}

/// [`bake_hurry`]: if no thread of ours has begun `recording`, the calling
/// thread translates what was handed over of it by now; what comes after
/// goes back to our threads ([`Recording::run_until`]).
fn help_bake(recording: &Arc<Recording>) {
    let target = held(&recording.inner).handed;
    if !take_waiting(recording) {
        return;
    }
    recording.picked();
    let began = std::time::Instant::now();
    // (As on our threads: the line is not drained inside, it may stand at
    // this list; a panic ends the run rather than unwind into the title.)
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::queue::no_drain_while(|| recording.run_until(target));
    }));
    if ran.is_err() {
        crate::host::fail(format_args!("a title thread translating lists for a bake (MUD_BAKE_HURRY) panicked"));
    }
    BAKE_HELP[1].fetch_add(1, Relaxed);
    BAKE_HELP[2].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
}

/// A recording given back to our threads ([`Recording::run_until`]): among
/// [`URGENT`] if submitted (and `MUD_THIN_URGENT` on), else [`READY`].
fn give_to_threads(recording: &Arc<Recording>) {
    // (A test that keeps its words keeps this too.)
    #[cfg(test)]
    if tests::KEEP_HERE.get() {
        tests::GIVEN.with(|g| g.borrow_mut().push(recording.clone()));
        return;
    }
    recording.queued_at.store(micros_now(), Relaxed);
    let mut ready = held(&READY);
    if recording.submitted_at.load(Relaxed) != 0 && urgent_on() {
        held(&URGENT).push_back(recording.clone());
    } else {
        ready.push_back(recording.clone());
    }
    drop(ready);
    WORK.notify_one();
}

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

/// A recording begun (or a segment of one, `MUD_THIN_SPLIT`) goes among
/// [`LIVE`].
fn live(recording: &Arc<Recording>) {
    // (A test's recordings that keep their words are never translated: a bake
    // elsewhere would wait for them for good.)
    #[cfg(test)]
    if tests::KEEP_HERE.get() {
        return;
    }
    let mut live = held(&LIVE);
    if live.len() >= 256 && live.len().is_power_of_two() {
        live.retain(|r| r.strong_count() > 0);
    }
    live.push(Arc::downgrade(recording));
}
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
    /// Of that: the processor cycles its threads ran for it ([`thread_cycles`]).
    cycles: AtomicU64,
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
static LONGEST: Mutex<Longest> = Mutex::new(Longest { busy: 0, calls: 0, span: 0, work: 0, waited: 0, cycles: 0, kind: 0 });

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
    cycles: u64,
    kind: u32,
}
static LONG_LISTS: AtomicU64 = AtomicU64::new(0);
const LONG_LIST_US: u64 = 8_000;

/// Since the last line, of all translating: the processor cycles the
/// threads ran for it ([`thread_cycles`]), and the microseconds of the
/// stretches begun or ended on a slow core (`crate::cores::on_slow_core`).
/// Against the time translating, what of it a thread was not running (it
/// waited, or the system put it aside) and what ran on the slow cores
/// (2026-12-10: 2.5 times the time a call with host ray tracing, at fewer
/// processors busy).
static ON_CPU: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryThreadCycleTime(thread: *mut std::ffi::c_void, cycles: *mut u64) -> i32;
}

/// The processor cycles the calling thread ran for so far.
fn thread_cycles() -> u64 {
    let mut cycles = 0;
    // SAFETY: the calling thread's own handle; a number to write.
    unsafe { QueryThreadCycleTime(windows_sys::Win32::System::Threading::GetCurrentThread(), &mut cycles) };
    cycles
}

/// The processor clock's cycles a microsecond, as counted since the first
/// call (`None` before a millisecond has gone by): what [`thread_cycles`]
/// counts in.
/// The time stamp counter.
fn tsc() -> u64 {
    // SAFETY: reads the processor's time stamp counter.
    unsafe { std::arch::x86_64::_rdtsc() }
}

/// What reading [`tsc`] twice costs, in its cycles: the least of a few
/// tries, read once.
fn tsc_pair() -> u64 {
    static PAIR: OnceLock<u64> = OnceLock::new();
    *PAIR.get_or_init(|| {
        (0..256)
            .map(|_| {
                let a = tsc();
                tsc().saturating_sub(a)
            })
            .min()
            .unwrap_or(0)
    })
}

fn cycles_per_us() -> Option<f64> {
    static FIRST: OnceLock<(std::time::Instant, u64)> = OnceLock::new();
    // SAFETY: reads the processor's time stamp counter.
    let now = || unsafe { std::arch::x86_64::_rdtsc() };
    let (at, first) = *FIRST.get_or_init(|| (std::time::Instant::now(), now()));
    let us = at.elapsed().as_secs_f64() * 1e6;
    (us >= 1000.0).then(|| now().saturating_sub(first) as f64 / us)
}

/// The line's words for [`ON_CPU`] over `us_translating` microseconds and
/// for the longest list (`longest_cycles` of `longest_us`), at `rate`
/// cycles a microsecond; empty without a rate or time.
fn on_cpu_words(cycles: u64, slow_us: u64, us_translating: f64, longest_cycles: u64, longest_us: u64, rate: Option<f64>) -> String {
    let Some(rate) = rate.filter(|&r| r > 0.0) else { return String::new() };
    if us_translating <= 0.0 {
        return String::new();
    }
    let share = |us: f64, of: f64| if of > 0.0 { 100.0 * us / of } else { 0.0 };
    format!(
        "; of the time translating, running {:.0}% (the rest waiting, or put aside by the system), stretches on the slow cores {:.0}%; \
         the longest list running {:.1} ms of its {:.1}",
        share(cycles as f64 / rate, us_translating),
        share(slow_us as f64, us_translating),
        longest_cycles as f64 / rate / 1000.0,
        longest_us as f64 / 1000.0,
    )
}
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
    /// With `MUD_THIN_SPLIT`: its light pass ([`super::split`]; the tests
    /// translate without it).
    #[cfg_attr(test, allow(dead_code))]
    light: Option<Box<super::split::Light>>,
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
            cycles: AtomicU64::new(0),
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
                cycles: self.cycles.load(Relaxed),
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
            // (`MUD_CORE_PLAN=2`: a step above its priority while the
            // submitting thread waits for this list.)
            crate::cores::translating(self.submitted_at.load(Relaxed) != 0);
            self.translate_on(back, chunk, true);
        }
    }

    /// [`Recording::run`] on a thread not ours, taken out of those waiting for
    /// ours ([`help_bake`]): until `target` streams handed over are
    /// translated; what is handed over beyond goes back to our threads
    /// ([`give_to_threads`]), as the list may still be being recorded. The
    /// thread's own priority and cores are left as they are.
    fn run_until(self: &Arc<Self>, target: u64) {
        loop {
            let (chunk, back) = {
                let mut inner = held(&self.inner);
                if inner.translated >= target && !inner.chunks.is_empty() {
                    // (Still scheduled: nobody else gives it to them.)
                    drop(inner);
                    give_to_threads(self);
                    return;
                }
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
        let (cycles, slow) = (thread_cycles(), crate::cores::on_slow_core());
        // (`MUD_THIN_SPLIT`: the recording's light pass goes along, [`super::split`].)
        #[cfg(not(test))]
        let mut light = super::split::verify_on().then(|| held(&self.inner).light.take().unwrap_or_default());
        #[cfg(not(test))]
        let (calls, closed, work) = translate(back, &chunk, || self.abandoned.load(Acquire), light.as_deref_mut());
        #[cfg(test)]
        let (calls, closed, work) = tests::translate(back, &chunk);
        self.work.fetch_add(work, Relaxed);
        self.waited.fetch_add(WAITED.get().saturating_sub(waited), Relaxed);
        let us = began.elapsed().as_micros() as u64;
        let cycles = thread_cycles().saturating_sub(cycles);
        self.cycles.fetch_add(cycles, Relaxed);
        ON_CPU[0].fetch_add(cycles, Relaxed);
        if slow || crate::cores::on_slow_core() {
            ON_CPU[1].fetch_add(us, Relaxed);
        }
        STATS[0].fetch_add(calls, Relaxed);
        STATS[1].fetch_add(us, Relaxed);
        self.busy.fetch_add(us, Relaxed);
        self.calls.fetch_add(calls, Relaxed);
        let mut inner = held(&self.inner);
        #[cfg(not(test))]
        if let Some(light) = light {
            inner.light = Some(light);
        }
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
            // (The clock the line counts cycles by, from now on.)
            let _ = cycles_per_us();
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
            // (`MUD_THIN_SPLIT`: its segments, in order, as lists one after
            // another.)
            let recordings: Vec<Arc<Recording>> = front.earlier.iter().cloned().chain(front.recording.clone()).collect();
            for r in recordings.iter().filter(|r| !r.done()) {
                r.submitted_at.store(micros_now(), Relaxed);
                hurry(r);
            }
            (!recordings.is_empty()).then_some(recordings)
        })
        .flatten()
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
    let on_cpu = on_cpu_words(
        (ON_CPU[0].swap(0, Relaxed) as f64 / frames) as u64,
        (ON_CPU[1].swap(0, Relaxed) as f64 / frames) as u64,
        s[1],
        longest.cycles,
        longest.busy,
        cycles_per_us(),
    );
    let (costs, side_ms) = costs_line(frames);
    let memo = crate::draw::memo_line(frames);
    let clamps = crate::draw::batch_passes_line(frames);
    *held(&SHOWN) = Some(detail(&longest, queued[1], side_ms, frames));
    pairs_line(frames);
    // (`MUD_THIN_PROFILE=1`: the overlay's tables in the log as well, so a
    // run without the overlay open says where the threads' time went.)
    if profiling()
        && let Some(text) = held(&SHOWN).as_ref().and_then(profile_text)
    {
        tracing::info!("{text}");
    }
    if profiling()
        && let Some(text) = slow_calls_text()
    {
        tracing::info!("{text}");
    }
    tracing::info!(
        "list calls translated by threads of ours per frame (MUD_THIN): {:.0} in {:.1} ms (all threads), {:.1} lists, {:.1} pieces; left in the middle {:.2}; \
         submitted before translated: {:.1} lists, {:.1} ms late in all, the latest {:.1} ms, moved ahead (MUD_THIN_URGENT) {:.1}; \
         of them waiting for a thread {:.1} ms in all, the longest {:.1} ms; the longest list since the last line {:.1} ms translating ({} calls, {} of them draws and dispatches, {:.1} ms waiting for locks, a {} list; {:.1} ms from its first words translated to its end){on_cpu}, \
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
    if bake_hurry_armed() {
        let h = BAKE_HELP.each_ref().map(|a| a.swap(0, Relaxed));
        let bakes = bakes_so_far();
        tracing::info!(
            "the lists bakes' binds waited for (MUD_BAKE_HURRY {}), per frame: {:.1} moved ahead, {:.1} translated by the waiting \
             thread in {:.2} ms; since the start {} bake draws translated at the call, the title waited {:.1} ms at their binds",
            if bake_hurry() { "on" } else { "off" },
            h[0] as f64 / frames,
            h[1] as f64 / frames,
            h[2] as f64 / 1000.0 / frames,
            bakes[0],
            bakes[1] as f64 / 1000.0,
        );
    }
}

/// The log's words for what `MUD_THIN_PROFILE=1` timed ([`Detail::calls`],
/// [`Detail::stages`]), per frame: every kind of call, the most time first,
/// with its count, ms and microseconds a call; then the stages in order.
/// `None` when nothing was timed.
fn profile_text(d: &Detail) -> Option<String> {
    if d.calls.is_empty() && d.stages.is_empty() {
        return None;
    }
    let each = |n: f64, ms: f64| if n > 0.0 { ms * 1000.0 / n } else { 0.0 };
    let calls: Vec<String> =
        d.calls.iter().map(|&(name, n, ms)| format!("{name} {n:.0} in {ms:.2} ms ({:.2} us)", each(n, ms))).collect();
    let stages: Vec<String> =
        d.stages.iter().map(|&(name, n, ms)| format!("{name} {n:.0} in {ms:.2} ms ({:.2} us)", each(n, ms))).collect();
    Some(format!(
        "list calls translated by threads of ours, timed (MUD_THIN_PROFILE=1), per frame: by kind, the most time first: {}; \
         stages: {}; lists' changes that made their memos stale {:.0}",
        if calls.is_empty() { "none".to_owned() } else { calls.join(", ") },
        if stages.is_empty() { "none".to_owned() } else { stages.join(", ") },
        d.list_changes
    ))
}

/// Whether the title's lists submitted in one call are counted by how
/// they were recorded (`MUD_LIST_PAIRS=1`; off by default; measurement
/// only): would a later list's translation run on in the host list of the
/// one before it ([`submitted_together`])?
fn pairs_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_LIST_PAIRS"))
}

/// The calling title thread's mark for a recording it begins now: its
/// number (from 1, in the order threads first began one) and how many it
/// began before, `number << 40 | count`.
fn began_mark() -> u64 {
    static THREADS: AtomicU64 = AtomicU64::new(0);
    std::thread_local! {
        static MARK: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
    }
    MARK.with(|mark| {
        let (mut thread, count) = mark.get();
        if thread == 0 {
            thread = THREADS.fetch_add(1, Relaxed) + 1;
        }
        mark.set((thread, count + 1));
        thread << 40 | count & ((1 << 40) - 1)
    })
}

/// Of two lists submitted one after the other (their [`began_mark`]s):
/// whether one title thread recorded both, and whether it began the later
/// right after the earlier (no other recording of its between).
fn paired(before: u64, after: u64) -> (bool, bool) {
    let thread = |m: u64| m >> 40;
    let same = before != 0 && after != 0 && thread(before) == thread(after);
    (same, same && after == before + 1)
}

/// Since the last line ([`pairs_on`]): the title's calls that submit lists,
/// the lists, the pairs submitted one after the other in one call, of them
/// those one title thread recorded, and of those the ones it recorded back
/// to back.
static PAIRS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The title submits `lists` in one call ([`pairs_on`]): counted by how
/// they were recorded. A later list recorded right after the one before it,
/// on the same thread, is what a translation running on in that list's
/// host list could take (2026-12-10, the merge of lists asked about).
pub(crate) fn submitted_together(lists: &[This]) {
    if !pairs_on() || !on() {
        return;
    }
    let marks: Vec<u64> = lists
        .iter()
        .filter(|l| !l.is_null())
        // SAFETY: the title passes its lists, closed; a word read.
        .map(|&l| unsafe { (*l.cast::<List>()).thin.began })
        .collect();
    let (mut same, mut back) = (0, 0);
    for pair in marks.windows(2) {
        let (s, b) = paired(pair[0], pair[1]);
        same += u64::from(s);
        back += u64::from(b);
    }
    for (count, n) in PAIRS.iter().zip([1, marks.len() as u64, marks.len().saturating_sub(1) as u64, same, back]) {
        count.fetch_add(n, Relaxed);
    }
}

/// [`PAIRS`] for the log, per frame; nothing with [`pairs_on`] off.
fn pairs_line(frames: f64) {
    if !pairs_on() {
        return;
    }
    let n: Vec<f64> = PAIRS.iter().map(|c| c.swap(0, Relaxed) as f64 / frames).collect();
    tracing::info!(
        "the title's lists submitted together, per frame (MUD_LIST_PAIRS): {:.1} calls with {:.1} lists, {:.1} pairs one after the other          in a call, of them {:.1} recorded by one title thread and {:.1} back to back on it (the thread began no other list between:          what a later list's translation running on in the list before it could take)",
        n[0],
        n[1],
        n[2],
        n[3],
        n[4]
    );
}

#[inline]
fn front<'a>(this: This) -> &'a mut Front {
    // SAFETY: the title passes one of our lists; a list is recorded by one
    // thread at a time.
    unsafe { &mut (*this.cast_mut().cast::<List>()).thin }
}

/// A call of ours made where it stands among a title list's calls, on the
/// list of ours they go to ([`host_call`]).
pub(crate) type HostCall = Box<dyn FnOnce(This) + Send>;

/// Puts `call` among the calls of title list `this` at its current place:
/// it is made on the list of ours when our threads translate the calls up
/// to it, in their order, and the title's thread goes on at once (host ray
/// tracing's builds, `crate::rt::builds`, `MUD_RT_BUILDS_IN_STREAM`). Given
/// back where `this` is not written down for our threads (a list of ours
/// already, or closed): the caller then makes it at once
/// ([`for_external`]). A recording never run lets it go unmade.
pub(crate) fn host_call(this: This, call: HostCall) -> Result<(), HostCall> {
    if this.is_null() || super::host_list(this).is_some() {
        return Err(call);
    }
    let front = front(this);
    if front.closed || front.recording.is_none() {
        return Err(call);
    }
    let boxed: *mut HostCall = Box::into_raw(Box::new(call));
    front.put(HOST_CALL, &[boxed as u64]);
    Ok(())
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
const AFTER_NAMES: [&str; 19] = [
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
    "HOST_CALL",
    "SEGMENT",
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
const HOST_CALL: u64 = after(17);
/// `MUD_THIN_SPLIT` stage 1: a segment of a title list begins on this list
/// of ours, with what the title had set ([`Front::split`]).
const SEGMENT: u64 = after(18);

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
fn translate(
    list: This,
    stream: &[u64],
    left: impl Fn() -> bool,
    mut light: Option<&mut super::split::Light>,
) -> (u64, bool, u64) {
    let (mut i, mut calls, mut closed, mut work) = (0, 0, false, 0);
    let (mut light_calls, mut light_ns) = (0u64, 0u64);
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
        if op == HOST_CALL {
            // SAFETY: made by `host_call`, named once; let go of unmade where
            // the recording is not run.
            let call = *unsafe { Box::from_raw(w[0] as *mut HostCall) };
            if !skip {
                let slow = profile.then(SlowCall::start);
                // (`MUD_LOCK_HOLDS`: a call of 20 ms or more said, with what
                // the system found this thread doing.)
                let _watched = crate::lockholds::call(op_name(op as usize));
                call(list);
                if let Some(slow) = slow {
                    slow.end(op);
                }
            }
            continue;
        }
        if op == SEGMENT {
            // SAFETY: made by `Front::split`, named once.
            let title = *unsafe { Box::from_raw(w[0] as *mut crate::draw::title::TitleState) };
            if !skip {
                super::begin_segment(list, &title);
            }
            continue;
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
        // (`MUD_THIN_SPLIT=verify`: at a place the list would be split, the
        // light pass against the translator's state.)
        if let Some(light) = light.as_deref_mut()
            && light.split_here(split_kind(op))
            && let Some(real) = super::title_of(list)
        {
            super::split::compare(&real, &light.title, calls);
        }
        let began = profile.then(SlowCall::start);
        let watched = crate::lockholds::call(op_name(op as usize));
        closed |= run_one(op, list, w);
        drop(watched);
        if let Some(light) = light.as_deref_mut()
            && is_state_op(op)
        {
            let started = std::time::Instant::now();
            light_one(op, light, w);
            light_calls += 1;
            light_ns += started.elapsed().as_nanos() as u64;
        }
        if let Some(began) = began {
            let t = &mut times[(op as usize).min(OPS - 1)];
            t[0] += 1;
            t[1] += began.end(op);
        }
    }
    if light_calls > 0 {
        super::split::light_cost(light_calls, light_ns);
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

/// A call timed with [`profiling`]: when it began, the thread's cycles and
/// the processor it was on then, to tell a call that ran long from one that
/// stood, and one put aside on a fast core from one that waited
/// ([`SLOW_CALLS`]).
struct SlowCall(std::time::Instant, u64, u32);

/// The processor the calling thread runs on now.
fn processor() -> u32 {
    // SAFETY: a plain query of the calling thread's processor.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessorNumber() }
}

impl SlowCall {
    fn start() -> SlowCall {
        SlowCall(std::time::Instant::now(), thread_cycles(), processor())
    }

    /// The call of code `op` is done: its nanoseconds; noted if it took
    /// [`SLOW_CALL_US`] or more. The lists it opened are taken either way
    /// ([`OPENS_HERE`]).
    fn end(self, op: u64) -> u64 {
        let ns = self.0.elapsed().as_nanos() as u64;
        let opens = OPENS_HERE.take();
        if opens.opened > 0 {
            note_opens(opens);
        }
        if ns >= SLOW_CALL_US * 1000 {
            let ran = cycles_per_us().map_or(0, |rate| (thread_cycles().saturating_sub(self.1) as f64 / rate) as u64);
            let fast = !crate::cores::on_slow_core_number(self.2);
            note_slow_call(op, ns / 1000, ran, fast, processor() != self.2, opens);
        }
        ns
    }
}

/// Lists a call opened ([`list_opened`]): a reset the title put off, done
/// at the list's first use (`crate::host::HostList::ensure_open`): an
/// allocator from the pool or one made new for want of one
/// (`MUD_ALLOCATOR_POOL`, [`allocator_made`]), reset, and the list reset
/// onto it. With [`profiling`] only.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Opens {
    opened: u64,
    /// Of them on an allocator made new.
    made: u64,
    /// The nanoseconds of the openings.
    ns: u64,
}

std::thread_local! {
    /// [`Opens`] of the call this thread is making ([`SlowCall::end`] takes them).
    static OPENS_HERE: std::cell::Cell<Opens> = const { std::cell::Cell::new(Opens { opened: 0, made: 0, ns: 0 }) };
}

/// A list was opened on this thread, in `ns` ([`Opens`]; with [`profiling`]).
pub(crate) fn list_opened(ns: u64) {
    OPENS_HERE.with(|here| {
        let mut opens = here.get();
        opens.opened += 1;
        opens.ns += ns;
        here.set(opens);
    });
}

/// The list being opened on this thread takes an allocator made new
/// ([`Opens`]; with [`profiling`]).
pub(crate) fn allocator_made() {
    OPENS_HERE.with(|here| {
        let mut opens = here.get();
        opens.made += 1;
        here.set(opens);
    });
}

/// Since the last line, of all calls timed ([`profiling`]): lists opened,
/// of them on an allocator made new, their nanoseconds, the longest opening's.
static OPENS_ALL: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn note_opens(opens: Opens) {
    OPENS_ALL[0].fetch_add(opens.opened, Relaxed);
    OPENS_ALL[1].fetch_add(opens.made, Relaxed);
    OPENS_ALL[2].fetch_add(opens.ns, Relaxed);
    OPENS_ALL[3].fetch_max(opens.ns, Relaxed);
}

/// A call this long or longer is noted ([`SLOW_CALLS`]).
const SLOW_CALL_US: u64 = 4000;

/// The calls of one code of [`SLOW_CALL_US`] or more ([`SLOW_CALLS`]).
#[derive(Clone, Copy, Default)]
struct SlowKind {
    op: u64,
    n: u64,
    us: u64,
    /// Of `us`, the microseconds their thread ran (the rest it stood: a
    /// wait, a page fault, or put aside by the system).
    ran: u64,
    /// How many began on a fast core.
    fast: u64,
    /// How many ended on another processor than they began on.
    moved: u64,
    /// The lists they opened ([`Opens`]).
    opens: Opens,
    /// How many opened one.
    opening: u64,
}

/// Since the last line, with [`profiling`]: the calls of [`SLOW_CALL_US`] or
/// more by code.
static SLOW_CALLS: Mutex<Vec<SlowKind>> = Mutex::new(Vec::new());

fn note_slow_call(op: u64, us: u64, ran: u64, fast: bool, moved: bool, opens: Opens) {
    let mut slow = held(&SLOW_CALLS);
    let at = match slow.iter().position(|s| s.op == op) {
        Some(at) => at,
        None => {
            slow.push(SlowKind { op, ..SlowKind::default() });
            slow.len() - 1
        }
    };
    let s = &mut slow[at];
    s.n += 1;
    s.us += us;
    s.ran += ran;
    s.fast += u64::from(fast);
    s.moved += u64::from(moved);
    s.opening += u64::from(opens.opened > 0);
    s.opens.opened += opens.opened;
    s.opens.made += opens.made;
    s.opens.ns += opens.ns;
}

/// The log's words for [`SLOW_CALLS`] and [`OPENS_ALL`] (taken), the most
/// time first; `None` with neither a slow call nor a list opened.
fn slow_calls_text() -> Option<String> {
    let mut slow = std::mem::take(&mut *held(&SLOW_CALLS));
    let all: Vec<u64> = OPENS_ALL.iter().map(|a| a.swap(0, Relaxed)).collect();
    if slow.is_empty() && all[0] == 0 {
        return None;
    }
    slow.sort_by_key(|s| std::cmp::Reverse(s.us));
    let mut words: Vec<String> = slow
        .iter()
        .map(|s| {
            format!(
                "{} {} in {:.1} ms, running {:.1} ms, {} begun on a fast core, {} ended on another processor, {} opening a list \
                 ({} opened, {} on an allocator made new, {:.1} ms opening)",
                op_name(s.op as usize),
                s.n,
                s.us as f64 / 1000.0,
                s.ran as f64 / 1000.0,
                s.fast,
                s.moved,
                s.opening,
                s.opens.opened,
                s.opens.made,
                s.opens.ns as f64 / 1e6
            )
        })
        .collect();
    if words.is_empty() {
        words.push("none".to_owned());
    }
    Some(format!(
        "list calls of {} ms or more on our threads since the last line (MUD_THIN_PROFILE=1), by kind, the most time first: {}; \
         lists opened by all calls (a reset put off, MUD_ALLOCATOR_POOL): {} ({} on an allocator made new) in {:.1} ms, the longest {:.2} ms",
        SLOW_CALL_US / 1000,
        words.join(", "),
        all[0],
        all[1],
        all[2] as f64 / 1e6,
        all[3] as f64 / 1e6
    ))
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

/// The calls that set what the title's draws and dispatches use, which the
/// light pass of `MUD_THIN_SPLIT` keeps ([`light_one`]).
const STATE_OPS: [u64; 20] = [
    RESET,
    Plain::TOPOLOGY as u64,
    Plain::STENCIL_REF as u64,
    Plain::DEPTH_BOUNDS as u64,
    Plain::COMPUTE_TABLE as u64,
    Plain::GRAPHICS_TABLE as u64,
    Plain::COMPUTE_CONSTANT as u64,
    Plain::GRAPHICS_CONSTANT as u64,
    Plain::COMPUTE_VIEW as u64,
    Plain::GRAPHICS_VIEW as u64,
    Plain::SET_PIPELINE as u64,
    VIEWPORTS,
    SCISSORS,
    BLEND_FACTOR,
    HEAPS,
    COMPUTE_CONSTANTS,
    GRAPHICS_CONSTANTS,
    INDEX_BUFFER,
    VERTEX_BUFFERS,
    TARGETS,
];

/// Whether `op` is one of [`STATE_OPS`].
fn is_state_op(op: u64) -> bool {
    op_class(op) & OP_STATE != 0
}

/// What `op` is to the split policy of `MUD_THIN_SPLIT`: a list may be
/// split before a pipeline, targets, heaps or barriers are set.
fn split_kind(op: u64) -> super::split::Kind {
    if op_class(op) & OP_BOUNDARY != 0 { super::split::Kind::Boundary } else { super::split::Kind::Other }
}

/// [`OP_CLASS`]'s bits: one of [`STATE_OPS`]; a split point may come before it.
const OP_STATE: u8 = 1;
const OP_BOUNDARY: u8 = 2;

/// Each call code's bits (every call written down asks: one look, not a
/// search of the lists; the light pass of 2026-12-10 cost the title's
/// threads 2.35 ms a frame).
const OP_CLASS: [u8; OPS] = {
    let mut class = [0u8; OPS];
    let mut i = 0;
    while i < STATE_OPS.len() {
        class[STATE_OPS[i] as usize] |= OP_STATE;
        i += 1;
    }
    let boundaries = [Plain::SET_PIPELINE as u64, TARGETS, HEAPS, BARRIER, BARRIER_GROUPS];
    let mut i = 0;
    while i < boundaries.len() {
        class[boundaries[i] as usize] |= OP_BOUNDARY;
        i += 1;
    }
    class
};

fn op_class(op: u64) -> u8 {
    OP_CLASS.get(op as usize).copied().unwrap_or(0)
}

/// `count` items at `items` (none for null or no count), as `crate::list`'s
/// state calls take them.
fn items_at<'a, T>(items: *const T, count: usize) -> &'a [T] {
    if items.is_null() || count == 0 {
        return &[];
    }
    // SAFETY: the stream holds `count` of them there (`at`, `at_or`).
    unsafe { std::slice::from_raw_parts(items, count) }
}

/// The light pass of `MUD_THIN_SPLIT` ([`super::split`]): `op` of a stream,
/// if it is one of [`STATE_OPS`], on `light`'s [`crate::draw::title::TitleState`],
/// read from its words as [`run_one`] and [`run_plain`] read them.
fn light_one(op: u64, light: &mut super::split::Light, w: &[u64]) {
    let word = |k: usize| w.get(k).copied().unwrap_or(0);
    let n = word(0) as usize;
    if op == RESET {
        light.reset(word(0) as This);
        return;
    }
    let t = &mut light.title;
    match op {
        o if o == Plain::TOPOLOGY as u64 => t.set_topology(u32::unword(word(0))),
        o if o == Plain::STENCIL_REF as u64 => t.set_stencil_ref(u32::unword(word(0))),
        o if o == Plain::DEPTH_BOUNDS as u64 => t.set_depth_bounds(f32::unword(word(0)), f32::unword(word(1))),
        o if o == Plain::COMPUTE_TABLE as u64 => t.set_table(true, u32::unword(word(0)), word(1)),
        o if o == Plain::GRAPHICS_TABLE as u64 => t.set_table(false, u32::unword(word(0)), word(1)),
        o if o == Plain::COMPUTE_CONSTANT as u64 => {
            t.set_constants(true, u32::unword(word(0)), &[u32::unword(word(1))], u32::unword(word(2)));
        }
        o if o == Plain::GRAPHICS_CONSTANT as u64 => {
            t.set_constants(false, u32::unword(word(0)), &[u32::unword(word(1))], u32::unword(word(2)));
        }
        o if o == Plain::COMPUTE_VIEW as u64 => t.set_view(true, u32::unword(word(0)), word(1)),
        o if o == Plain::GRAPHICS_VIEW as u64 => t.set_view(false, u32::unword(word(0)), word(1)),
        o if o == Plain::SET_PIPELINE as u64 => t.set_pipeline(word(0) as This),
        VIEWPORTS => t.set_viewports(items_at(at::<D3D12_VIEWPORT>(w, 1, n), n)),
        SCISSORS => t.set_scissors(items_at(at::<RECT>(w, 1, n), n)),
        // SAFETY: four floats in the stream, or null.
        BLEND_FACTOR => t.set_blend_factor(unsafe { at::<[f32; 4]>(w, 1, n).as_ref() }),
        HEAPS => t.set_heaps(items_at(at::<This>(w, 1, n), n), |h| crate::descriptor::heap(h).samplers()),
        COMPUTE_CONSTANTS | GRAPHICS_CONSTANTS => {
            let count = word(1) as usize;
            let values = items_at(at::<u32>(w, 2, count), count);
            t.set_constants(op == COMPUTE_CONSTANTS, word(0) as u32, values, (word(0) >> 32) as u32);
        }
        // SAFETY: a view in the stream, or null.
        INDEX_BUFFER => t.set_index_buffer(unsafe { at::<IndexView>(w, 1, n).as_ref() }),
        VERTEX_BUFFERS => {
            let (start, count) = (word(0) as u32, (word(0) >> 32) as u32);
            if word(1) != 0 {
                t.set_vertex_buffers(start, items_at(at_or::<VertexView>(w, 2), count as usize));
            } else {
                t.clear_vertex_buffers(start, count);
            }
        }
        TARGETS => {
            // (As `run_one` names them: the records' places in the stream.)
            let mut handles = [0u64; 8];
            let place = |k: usize| w[3 + k * RECORD..].as_ptr() as u64;
            for (k, h) in handles.iter_mut().enumerate().take(n) {
                if word(1) >> k & 1 != 0 {
                    *h = place(k);
                }
            }
            let depth = if word(2) != 0 { place(n) } else { 0 };
            t.set_targets(&handles[..n.min(8)], depth);
        }
        _ => {}
    }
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

    #[test]
    fn slow_calls_are_said_by_kind_with_the_time_they_ran() {
        let _ = slow_calls_text();
        let opened = Opens { opened: 1, made: 1, ns: 3_000_000 };
        note_slow_call(HOST_CALL, 9000, 1000, true, true, opened);
        note_slow_call(HOST_CALL, 5000, 0, false, false, Opens::default());
        note_slow_call(CLOSE, 4500, 4400, true, false, Opens::default());
        note_opens(opened);
        note_opens(Opens { opened: 2, made: 0, ns: 500_000 });
        let text = slow_calls_text().expect("noted");
        assert!(
            text.contains(
                "HOST_CALL 2 in 14.0 ms, running 1.0 ms, 1 begun on a fast core, 1 ended on another processor, 1 opening a list \
                 (1 opened, 1 on an allocator made new, 3.0 ms opening), CLOSE 1 in 4.5 ms, running 4.4 ms, 1 begun"
            ),
            "{text}"
        );
        assert!(text.ends_with("lists opened by all calls (a reset put off, MUD_ALLOCATOR_POOL): 3 (1 on an allocator made new) in 3.5 ms, the longest 3.00 ms"), "{text}");
        assert_eq!(slow_calls_text(), None, "taken");
        note_opens(Opens { opened: 1, made: 0, ns: 1_000 });
        let text = slow_calls_text().expect("an opening");
        assert!(text.contains("the most time first: none; lists opened by all calls (a reset put off, MUD_ALLOCATOR_POOL): 1 (0 on"), "{text}");
    }

    /// Words of one call as [`Front::put_with`] makes them: its arguments,
    /// then the bytes of `blob` (none: the call's own word left out).
    fn call_words(args: &[u64], blob: &[u8]) -> Vec<u64> {
        let mut w = args.to_vec();
        let from = w.len();
        w.resize(from + blob.len().div_ceil(8), 0);
        // SAFETY: the words just made hold the bytes.
        unsafe { std::ptr::copy_nonoverlapping(blob.as_ptr(), w.as_mut_ptr().add(from).cast(), blob.len()) };
        w
    }

    fn bytes_of_slice<T>(items: &[T]) -> &[u8] {
        // SAFETY: plain data, read as bytes.
        unsafe { std::slice::from_raw_parts(items.as_ptr().cast(), std::mem::size_of_val(items)) }
    }

    #[test]
    fn the_light_pass_reads_the_state_calls_as_the_translator_does() {
        use crate::draw::title::TitleState;
        let mut light = super::super::split::Light::default();
        let mut want = TitleState::default();
        let pipeline = 0x7000 as This;
        light_one(RESET, &mut light, &[pipeline as u64]);
        want.reset(pipeline);
        // Plain calls: their arguments in order.
        light_one(Plain::GRAPHICS_TABLE as u64, &mut light, &[3, 0xabc0]);
        want.set_table(false, 3, 0xabc0);
        light_one(Plain::COMPUTE_CONSTANT as u64, &mut light, &[1, 77, 4]);
        want.set_constants(true, 1, &[77], 4);
        light_one(Plain::GRAPHICS_VIEW as u64, &mut light, &[2, 0xd000_0000]);
        want.set_view(false, 2, 0xd000_0000);
        light_one(Plain::DEPTH_BOUNDS as u64, &mut light, &[u64::from(0.25f32.to_bits()), u64::from(0.75f32.to_bits())]);
        want.set_depth_bounds(0.25, 0.75);
        light_one(Plain::TOPOLOGY as u64, &mut light, &[4]);
        want.set_topology(4);
        light_one(Plain::SET_PIPELINE as u64, &mut light, &[0x8000]);
        want.set_pipeline(0x8000 as This);
        // Calls with arrays: a count, then the items' bytes.
        let values = [5u32, 6, 7];
        light_one(GRAPHICS_CONSTANTS, &mut light, &call_words(&[2 | 1 << 32, 3], bytes_of_slice(&values)));
        want.set_constants(false, 2, &values, 1);
        let views = [VertexView::default(); 2];
        light_one(VERTEX_BUFFERS, &mut light, &call_words(&[1 | 2 << 32, 1], bytes_of_slice(&views)));
        want.set_vertex_buffers(1, &views);
        // (Start 0, one buffer: the count in the high half.)
        light_one(VERTEX_BUFFERS, &mut light, &call_words(&[1 << 32, 0], &[]));
        want.clear_vertex_buffers(0, 1);
        let viewports = [D3D12_VIEWPORT { Width: 2560.0, Height: 1440.0, MaxDepth: 1.0, ..Default::default() }];
        light_one(VIEWPORTS, &mut light, &call_words(&[1], bytes_of_slice(&viewports)));
        want.set_viewports(&viewports);
        let rects = [RECT { left: 0, top: 0, right: 2560, bottom: 1440 }];
        light_one(SCISSORS, &mut light, &call_words(&[1], bytes_of_slice(&rects)));
        want.set_scissors(&rects);
        light_one(BLEND_FACTOR, &mut light, &call_words(&[4], bytes_of_slice(&[0.5f32; 4])));
        want.set_blend_factor(Some(&[0.5; 4]));
        // Draws and the rest leave it as it is.
        light_one(Plain::DRAW as u64, &mut light, &[3, 1, 0, 0]);
        assert!(light.title.differs(&want).is_empty(), "{:?}", light.title.differs(&want));
        // Targets: the records' places in the stream, as the translator names them.
        let w = call_words(&[2, 0b01, 1], &[0u8; 3 * RECORD * 8]);
        light_one(TARGETS, &mut light, &w);
        want.set_targets(&[w[3..].as_ptr() as u64, 0], w[3 + 2 * RECORD..].as_ptr() as u64);
        assert!(light.title.differs(&want).is_empty(), "{:?}", light.title.differs(&want));
        assert_eq!(split_kind(TARGETS), super::super::split::Kind::Boundary);
        assert_eq!(split_kind(Plain::DRAW as u64), super::super::split::Kind::Other);
        assert!(is_state_op(HEAPS) && !is_state_op(Plain::DRAW as u64));
    }

    /// The calls of `recording` handed over: each its code and its words.
    fn calls_of(recording: &Recording) -> Vec<(u64, Vec<u64>)> {
        let inner = held(&recording.inner);
        let mut calls = Vec::new();
        for chunk in inner.kept.iter().chain(inner.chunks.iter()) {
            let mut i = 0;
            while i < chunk.len() {
                let (op, len) = (chunk[i] & 0xffff, (chunk[i] >> 16) as usize);
                calls.push((op, chunk[i + 1..i + 1 + len].to_vec()));
                i += 1 + len;
            }
        }
        calls
    }

    /// `MUD_THIN_SPLIT` stage 1: a long list is split at boundaries past the
    /// split size into segments that together are its calls; each later one
    /// begins with what the title had set there and its targets' records;
    /// each earlier one ends closed.
    #[test]
    fn a_long_list_is_split_into_segments_that_together_are_its_calls() {
        KEEP_HERE.set(true);
        let n = super::super::split::every();
        let mut f = Front::default();
        f.recording = Some(Arc::new(Recording::new(0)));
        f.light = Some(Box::default());
        let pipeline = Plain::SET_PIPELINE as u64;
        f.put(RESET, &[0x7000]);
        // One render target and a depth target, by their records.
        let records = vec![7u8; 2 * RECORD * 8];
        f.put_with(TARGETS, &[1, 1, 1], &[records.as_slice()]);
        let mut want: Vec<(u64, Vec<u64>)> = vec![(RESET, vec![0x7000]), (TARGETS, [vec![1, 1, 1], vec![0x0707_0707_0707_0707; 2 * RECORD]].concat())];
        // Every tenth call binds a pipeline (a boundary), the rest draw.
        let total = 2 * n + 100;
        for call in 0..total {
            let (op, args) = if call % 10 == 0 { (pipeline, vec![0x8000 + call]) } else { (Plain::DRAW as u64, vec![3, 1, 0, 0]) };
            f.put(op, &args);
            want.push((op, args));
        }
        f.close();
        want.push((CLOSE, vec![]));
        let segments: Vec<Arc<Recording>> = f.earlier.iter().cloned().chain(f.recording.clone()).collect();
        assert_eq!(segments.len(), 3, "two split points in {total} calls at {n}");
        let mut got: Vec<(u64, Vec<u64>)> = Vec::new();
        for (k, segment) in segments.iter().enumerate() {
            let mut calls = calls_of(segment);
            if k > 0 {
                // What the title had set: the pipeline bound last, and the targets again.
                let (op, w) = calls.remove(0);
                assert_eq!(op, SEGMENT);
                // SAFETY: made by `Front::split`; the test translates nothing.
                let title = *unsafe { Box::from_raw(w[0] as *mut crate::draw::title::TitleState) };
                let (op, w) = calls.remove(0);
                assert_eq!((op, w.clone()), want[1].clone(), "the targets' records by value");
                // The split is before a pipeline's bind: the one bound before it stands.
                let next = calls.first().map(|c| c.1[0]).expect("the segment's first call of the title's");
                assert_eq!(calls[0].0, pipeline);
                assert_eq!(title.pipeline() as u64, next - 10, "the pipeline bound before the split point");
            }
            if k + 1 < segments.len() {
                assert_eq!(calls.pop().map(|c| c.0), Some(CLOSE), "an earlier segment ends closed");
                assert!(calls.len() as u64 > n, "a segment is longer than the split size");
            }
            got.extend(calls);
        }
        assert_eq!(got, want, "the segments together are the list's calls");
        KEEP_HERE.set(false);
    }

    /// Run 1 of 2026-12-10 split nothing: only lists long the time before
    /// were looked at, and the title takes its list objects from a pool. Now
    /// every recording begun while splitting is on (through `begin`, as the
    /// title's reset does) is split on its own length, whatever the list
    /// recorded before.
    #[test]
    fn a_recording_begun_while_splitting_is_split_on_its_own_length() {
        KEEP_HERE.set(true);
        super::super::split::SPLIT_HERE.set(true);
        let n = super::super::split::every();
        let mut f = Front::default();
        // A short recording first: nothing to split.
        f.begin(0, std::ptr::null(), 0);
        assert!(f.light.is_some(), "the light pass runs from the reset on");
        for _ in 0..10 {
            f.put(Plain::SET_PIPELINE as u64, &[1]);
        }
        f.close();
        assert!(f.earlier.is_empty());
        // Then a long one on the same list: split twice.
        f.begin(0, std::ptr::null(), 0);
        for call in 0..2 * n + 100 {
            let op = if call % 10 == 0 { Plain::SET_PIPELINE } else { Plain::DRAW };
            f.put(op as u64, &[0x10 + call]);
        }
        f.close();
        assert_eq!(f.earlier.len(), 2, "two split points");
        let segments: Vec<Arc<Recording>> = f.earlier.iter().cloned().chain(f.recording.clone()).collect();
        for segment in &segments[1..] {
            let calls = calls_of(segment);
            assert_eq!(calls[0].0, SEGMENT);
            // SAFETY: made by `Front::split`; nothing translates it here.
            let title = *unsafe { Box::from_raw(calls[0].1[0] as *mut crate::draw::title::TitleState) };
            // The pipeline bound last before the split point.
            assert_eq!(calls[1].0, Plain::SET_PIPELINE as u64);
            assert_eq!(title.pipeline() as u64, calls[1].1[0] - 10);
        }
        // Splitting off: a recording begun now is written down whole.
        super::super::split::SPLIT_HERE.set(false);
        f.begin(0, std::ptr::null(), 0);
        assert!(f.light.is_none());
        for _ in 0..3 * n {
            f.put(Plain::SET_PIPELINE as u64, &[1]);
        }
        f.close();
        assert!(f.earlier.is_empty());
        KEEP_HERE.set(false);
    }

    #[test]
    fn a_list_without_a_light_pass_is_not_split() {
        KEEP_HERE.set(true);
        let mut f = Front::default();
        f.recording = Some(Arc::new(Recording::new(0)));
        // No light pass: written down as before, whatever its length.
        for _ in 0..3 * super::super::split::every() {
            f.put(Plain::SET_PIPELINE as u64, &[1]);
        }
        f.close();
        assert!(f.earlier.is_empty());
        KEEP_HERE.set(false);
    }

    #[test]
    fn a_call_takes_the_lists_it_opened() {
        let _ = OPENS_HERE.take();
        list_opened(2_000);
        allocator_made();
        list_opened(1_000);
        assert_eq!(OPENS_HERE.take(), Opens { opened: 2, made: 1, ns: 3_000 });
        assert_eq!(OPENS_HERE.take(), Opens::default(), "taken");
    }

    #[test]
    fn lists_are_paired_by_the_thread_that_recorded_them() {
        let (a, b) = (1u64 << 40 | 7, 1u64 << 40 | 8);
        assert_eq!(paired(a, b), (true, true), "back to back on one thread");
        assert_eq!(paired(a, 1 << 40 | 9), (true, false), "another between");
        assert_eq!(paired(a, 2 << 40 | 8), (false, false), "another thread");
        assert_eq!(paired(0, b), (false, false), "not known");
        // Marks of one thread go up by one; threads are numbered from 1.
        let (first, next) = (began_mark(), began_mark());
        assert_eq!((next >> 40, next), (first >> 40, first + 1));
        assert!(first >> 40 >= 1);
        let other = std::thread::spawn(began_mark).join().unwrap();
        assert_ne!(other >> 40, first >> 40);
    }

    #[test]
    fn the_profile_goes_into_the_log_with_the_time_a_call() {
        assert_eq!(profile_text(&Detail::default()), None);
        let d = Detail {
            calls: vec![("DRAW_INDEXED", 4000.0, 60.0), ("BARRIER", 2000.0, 4.0)],
            stages: vec![("draw state · descriptor tables", 5000.0, 25.0)],
            list_changes: 12.0,
            ..Detail::default()
        };
        let text = profile_text(&d).expect("something timed");
        assert!(text.contains("DRAW_INDEXED 4000 in 60.00 ms (15.00 us), BARRIER 2000 in 4.00 ms (2.00 us)"), "{text}");
        assert!(text.contains("stages: draw state · descriptor tables 5000 in 25.00 ms (5.00 us)"), "{text}");
        assert!(text.ends_with("stale 12"), "{text}");
    }

    /// What the tests' translation saw: the value of each `TOPOLOGY` call,
    /// and whether the title's thread translated it.
    static LOG: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());
    thread_local! { static TITLE: Cell<bool> = const { Cell::new(false) }; }
    thread_local! {
        /// Words handed over stay with their recordings, for the test to
        /// look at ([`Front::hand_over`]).
        pub(super) static KEEP_HERE: Cell<bool> = const { Cell::new(false) };
        /// Recordings given back to our threads ([`give_to_threads`]) while
        /// [`KEEP_HERE`] is on.
        pub(super) static GIVEN: std::cell::RefCell<Vec<Arc<Recording>>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// `MUD_BAKE_HURRY`: what a bake's bind waits for goes ahead of the
    /// rest, in its order; one taken out of the waiting is the taker's
    /// alone; it is translated up to what was handed over when the bind came,
    /// and what came after goes back to our threads.
    #[test]
    fn a_bake_hurries_what_it_waits_for_and_translates_what_no_thread_began() {
        let recordings: Vec<Arc<Recording>> = (0..4).map(|_| Arc::new(Recording::new(0))).collect();
        let mut ready: VecDeque<Arc<Recording>> = recordings.iter().cloned().collect();
        let mut urgent: VecDeque<Arc<Recording>> = VecDeque::new();
        let wanted: std::collections::HashSet<usize> = [3, 1].iter().map(|&i| Arc::as_ptr(&recordings[i]) as usize).collect();
        assert_eq!(move_ahead(&mut ready, &mut urgent, &wanted), 2);
        let at = |q: &VecDeque<Arc<Recording>>| q.iter().map(|r| recordings.iter().position(|x| Arc::ptr_eq(x, r)).unwrap()).collect::<Vec<_>>();
        assert_eq!(at(&urgent), [1, 3], "in their order");
        assert_eq!(at(&ready), [0, 2]);
        // (Not among `READY`, which another test's thread takes from.)
        KEEP_HERE.set(true);
        let r = Arc::new(Recording::new(0));
        {
            let mut inner = held(&r.inner);
            // A call that is neither a close nor what the other tests log,
            // twice; then the close (a list of ours left open is closed when
            // it goes).
            for words in [vec![0x7777], vec![0x7777], vec![CLOSE]] {
                inner.chunks.push_back(words);
                inner.handed += 1;
            }
            inner.scheduled = true;
        }
        held(&URGENT).push_back(r.clone());
        assert!(take_waiting(&r));
        assert!(!take_waiting(&r), "taken once");
        r.run_until(2);
        assert_eq!(held(&r.inner).translated, 2);
        let given = GIVEN.take();
        assert_eq!(given.len(), 1, "the rest goes back to our threads");
        assert!(Arc::ptr_eq(&given[0], &r));
        assert!(held(&r.inner).scheduled, "still theirs to run");
        r.run_until(3);
        let inner = held(&r.inner);
        assert_eq!((inner.translated, inner.chunks.len(), inner.scheduled), (3, 0, false));
        drop(inner);
        assert!(r.done());
        assert!(GIVEN.take().is_empty());
        KEEP_HERE.set(false);
    }

    /// [`super::translate`] in the tests: no list is made, the calls are
    /// written into [`LOG`].
    pub(super) fn translate(_list: This, stream: &[u64]) -> (u64, bool, u64) {
        // (The real one, which the tests leave out.)
        let _ = |list: This, s: &[u64]| super::translate(list, s, || false, None);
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
        let longest = Longest { busy: 29_400, calls: 2_100, span: 0, work: 612, waited: 3_100, cycles: 0, kind: 0 };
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
