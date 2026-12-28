//! List calls that only write down their arguments (`CMAC_DEFER_LISTS=1`);
//! what they mean is worked out by threads of ours, beside the title's.
//!
//! Why: the title's render workers spend most of their time inside our
//! translation of its list calls. An xperf at a heavy spot (12/07,
//! cmac-r4-720p): six recording threads about 55% busy each, 72% of their
//! time inside cmac and the driver below it, 28% in the title's own code;
//! the title's submitting thread hands them a phase of work and waits for
//! all of them (66% of its time), so the frame is that loop, while the rest
//! of a 36-thread processor sits idle. On the console such a call writes a
//! few words into the list's memory and the card reads them when the list
//! runs. So it is here now: a call appends its arguments (and copies of what
//! they point at) to a stream of words; threads of ours run the stream, call
//! by call and in order, through the list methods there were before, on a
//! list of ours ([`Recording::back`]) the title never sees. They begin while
//! the title still records (every [`CHUNK`] words are handed over), many
//! lists at a time. A submission waits until its lists are translated
//! (`crate::queue` takes the lists of ours in their place).
//!
//! The design is ReVictory's thin lists (`victory_gpu::list::thin`), made
//! for cmac's lists without its line of submissions: the title's submitting
//! thread waits at its submission, and translates the list itself if no
//! thread of ours has begun it.
//!
//! What may be looked at later than before, and why that is all right: all
//! that the console's card looks at when the list runs (descriptor heaps,
//! tables, constants, upload memory, indirect arguments) must stay as it is
//! until the list has run. What D3D12 reads at the call is copied at the
//! call: the arrays and structures passed, and the render target, depth and
//! clear views, whose slots may be written again right after. What the
//! title's thread told us just before the call (a table it filled,
//! `crate::tablefill::noted`; a root view's size, `crate::rootsize`) is
//! taken at the call. A rewrite of a global block's table, once a frame,
//! first waits until what was handed over before it is translated
//! ([`drain`]): the rewrite puts a null entry there for a moment.
//!
//! A method not written down here still works: its function reaches the
//! list through `with_state` / `host_list`, which wait until the stream so
//! far is translated and give it the list of ours ([`for_external`]).
//!
//! `CMAC_DEFER_LISTS=auto`: lists are written down, and whether threads of
//! ours or the title's own translate them is tried and chosen while the
//! title runs ([`adapt`]).
//!
//! Translating threads: half the logical processors, from 2 to 8
//! ([`threads`]; `CMAC_THIN_THREADS` sets another count).
//!
//! Where this file is from (ported 2026-12-10): larpcity/larp #3863 by Jonas
//! G. Morsch, with the lock per persistent table by happyrain01 (its branch
//! `split/defer`, 679812f4, merged three ways from 9b3d8db9 into this tree),
//! as vodka carries it (skuza-oss/vodka, GPL-3.0-or-later, by skuza: a6ec222
//! the port, 8d16ed3 the per-thread stream pool, 2d1dc51 the one lock a chunk,
//! 225e47f the thread count, 9ac7af7 the batch of a submission taken at once,
//! 9ce1d88 the objects kept alive until a recording is translated).
//!
//! Off unless asked for here (`CMAC_DEFER_LISTS=1`, or `auto`). vodka has it
//! on since 6d08b4d; larpcity/larp keeps it off and calls it experimental
//! until the title's writes to two persistent tables outside a rewrite are
//! shown harmless. That cannot be settled without the title, so this tree
//! follows upstream until it has been played with the switch on.
//!
//! 2026-12-11 (round 5, the vodka speed gap): on by default on an NVIDIA
//! card, as vodka (skuza-oss/vodka, GPL-3.0-or-later, by skuza-oss) has had
//! it since 6d08b4d and still has at v0.5.5 (8c65543, `thin.rs` unchanged
//! since v0.5.2), where it measured 6.8% more frames a second in a busy area, the card at full use;
//! three vodka releases have shipped with it on since 0.5.2's crash fix,
//! which this tree has. Off on an AMD card, as larpcity/larp's AMD release
//! does not have it (`crate::hwinfo::on_unless_amd`'s rule). `0`/`off`/
//! `false`/`no` turns it off on any card, `1`/`auto` on.
//!
//! 2026-12-25 (the cut plan): on by default on an AMD card as well, measured
//! there with `CMAC_CONTAINER_INDEX` and `CMAC_LIGHT_ROLE_AT_MAKE` ([`asked_for`]).

use super::*;
use crate::amd_speed::submission::thin_reuse;
// 2026-12-15: isolate the wait, scheduling and caller translation intervals.
use crate::rev3::{self, Metric};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use crate::draw::{IndexView, VertexView};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

/// Words after which a stream is handed to the translating threads (384:
/// the best of 128, 384, 1024 and 4096 at a heavy spot).
const CHUNK: usize = 384;

fn chunk() -> usize {
    CHUNK
}

/// Translating threads with a lock of their own of each table ([`LOCKS`]);
/// more share the last.
// 2026-12-15: bound trace lanes to the same worker limit, plus the caller.
pub(super) const MOST_THREADS: usize = 32;

/// What `CMAC_DEFER_LISTS` asks for: whether list calls are written down, and
/// whether who translates them is tried while the title runs (`auto`).
///
/// vodka (6d08b4d) has it on unless `0`, `off`, `false` or `no`;
/// larpcity/larp #3863 has it off unless `1` or `auto`. Off here on
/// 2026-12-10 (see the top of this file). Since 2026-12-11 (round 5, the
/// vodka speed gap) as `crate::hwinfo::on_unless_amd` reads a switch: unset
/// or blank, on unless the card is AMD's (`amd`, asked only then); `0`,
/// `off`, `false` or `no` off; `auto` on and tried; anything else on, as
/// vodka.
///
/// 2026-12-25 (the cut plan): on by default on an AMD card too, so unset is on
/// on every card. Six Benchmark flights on an RX 7900 XTX with
/// `CMAC_CONTAINER_INDEX` and `CMAC_LIGHT_ROLE_AT_MAKE` (on by default there
/// since the same day; without them a compute pipeline's first dispatch read
/// its container from disk on a translating thread, 10-28 ms, the waits that
/// had lowered its 0.1% low): +0.3-0.7 fps against the three default flights,
/// 1% low 35.3/35.7 against 34.2-34.5, 0.1% low 30.4/32.5 against 26.6-27.4;
/// pictures the same within noise (picdiff against a second default launch).
fn asked_for(value: Option<&str>) -> (bool, bool) {
    let value = value.map(|v| v.trim().to_ascii_lowercase());
    let auto = value.as_deref() == Some("auto");
    let off = matches!(value.as_deref(), Some("0" | "off" | "false" | "no"));
    (auto || !off, auto)
}

/// Whether list calls are only written down (`CMAC_DEFER_LISTS=1` or `auto`,
/// with a host device).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var("CMAC_DEFER_LISTS").ok().map(|v| v.trim().to_ascii_lowercase());
        // (2026-12-11, round 5: on by default except on an AMD card, as vodka
        // on NVIDIA; 2026-12-25: on by default on every card, see `asked_for`.)
        let (enabled, auto) = asked_for(asked.as_deref());
        tracing::info!(on = enabled, auto, set = asked.is_some(), "CMAC_DEFER_LISTS: on by default (on an AMD card since 2026-12-25)");
        crate::blackbox::note_speed_switch("defer_lists", enabled);
        if !enabled {
            return false;
        }
        // Asked for but no host device yet: said, so a tester does not take a run without it
        // for one with it (jfm1894 on #3863; every caller today comes after the device).
        if crate::host::host().is_none() {
            tracing::warn!(asked = asked.as_deref(), "CMAC_DEFER_LISTS asked for before the host device was made: off for this run");
            return false;
        }
        let _ = AUTO.set(auto);
        start();
        true
    })
}

mod adapt;
// Rev 8, 2026-12-15: bounded selection outside a blocking submission.
mod early;
// Rev 9, 2026-12-16: opt-in demand-only queue selection and handoff.
mod demand;
// 2026-12-22: whom a submission waits for, and what it sends before the rest
// is translated (vodka v0.9.0).
mod send;
pub(super) use send::prefix_flush;
pub(super) use send::vodka as vodka_rules;
// 2026-12-22: who raises a translator's priority, and how many may be raised
// while the streaming is behind (vodka v0.9.0).
mod boost;
mod stream;
// 2026-12-22, both off unless asked for: how many may translate ahead, and a
// short look for the next step before sleeping (vodka v0.9.0).
mod reserve;
mod spin;
// 2026-12-22: title recordings that share a host list (`CMAC_CARRIERS`, vodka v0.9.0).
#[path = "carrier.rs"]
mod carriers;
pub(crate) use carriers::{Placing, Turn, turn};
pub(super) use carriers::counts as carrier_counts;
pub use reserve::{background_phase_requested, enable_background_phase, enter_recording_task};
pub(crate) use boost::inline_compile;
pub(crate) use stream::DetileQueued;
pub use stream::update_dstorage_pressure;

/// `CMAC_DEFER_LISTS=auto` ([`adapt`]).
static AUTO: OnceLock<bool> = OnceLock::new();
/// Whether threads of ours translate what is handed over now (always with
/// `CMAC_DEFER_LISTS=1`; as [`adapt`] decides with `auto`).
static DEFERRING: AtomicBool = AtomicBool::new(true);
static ADAPT: Mutex<Option<adapt::Adapt>> = Mutex::new(None);

/// 2026-12-17. Isolate required closure from turning every worker off.
fn translate_here(defer: bool, rewriting: bool, urgent: bool) -> bool {
    static INLINE: OnceLock<bool> = OnceLock::new();
    let asked = urgent && *INLINE.get_or_init(|| std::env::var("CMAC_REQUIRED_INLINE").as_deref() == Ok("1"));
    inline_allowed(defer, rewriting, asked)
}
fn inline_allowed(defer: bool, rewriting: bool, asked: bool) -> bool {
    !rewriting && (!defer || asked)
}

#[test]
fn never_translate_required_work_while_rewriting() {
    for defer in [true, false] {
        assert!(!inline_allowed(defer, true, true));
        assert!(inline_allowed(defer, false, true));
        assert_eq!(inline_allowed(defer, false, false), !defer);
    }
}

fn deferring() -> bool {
    DEFERRING.load(Relaxed)
}

/// A frame the title presented (`crate::host`'s meter): with
/// `CMAC_DEFER_LISTS=auto`, tells [`adapt`], which may switch who translates.
pub(crate) fn frame(now: std::time::Instant) {
    // Rev 8, 2026-12-15: verify how often the trial actually changed a pick.
    early::report();
    reserve::frame();
    if !AUTO.get().copied().unwrap_or(false) {
        return;
    }
    let mut adapt = held(&ADAPT);
    let adapt = adapt.get_or_insert_with(|| {
        tracing::info!("deferred lists (auto): trying threads of ours and the title's own in turn");
        adapt::Adapt::new(now)
    });
    let verdict = adapt.frame(now, crate::draw::drawn());
    DEFERRING.store(adapt.defer(), Relaxed);
    if let Some(v) = verdict {
        tracing::info!(
            ours = v.defer,
            pairs = v.pairs,
            ours_better_in = v.wins,
            score_ours_over_titles = format_args!("{:.3}", v.ratio),
            "deferred lists (auto): {} translate for the next {} s",
            if v.defer { "threads of ours" } else { "the title's threads" },
            v.pause().as_secs(),
        );
    }
}

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Calls COM `IUnknown::AddRef` (vtable slot 1) on a non-null object pointer.
///
/// # Safety
/// `ptr` must be null or point to a live COM `Object` whose vtable slot 1 is `AddRef`.
#[inline]
unsafe fn com_add_ref(ptr: This) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: every console/host COM object starts with a vtable pointer whose
    // slot 1 is `extern "system" fn(This) -> u32` (`AddRef`).
    let vtable = unsafe { (*ptr).table() };
    let add_ref: extern "system" fn(This) -> u32 = unsafe { std::mem::transmute(*vtable.add(1)) };
    add_ref(ptr);
}

/// Calls COM `IUnknown::Release` (vtable slot 2) on a non-null object pointer.
///
/// # Safety
/// `ptr` must match a prior [`com_add_ref`] call on a live COM `Object`.
#[inline]
unsafe fn com_release(ptr: This) {
    if ptr.is_null() {
        return;
    }
    let vtable = unsafe { (*ptr).table() };
    let release: extern "system" fn(This) -> u32 = unsafe { std::mem::transmute(*vtable.add(2)) };
    release(ptr);
}

fn release_refs(refs: Vec<usize>) {
    for ptr in refs {
        // SAFETY: every entry came from `Front::retain`, which called `com_add_ref`.
        unsafe { com_release(ptr as This) };
    }
}

/// 2026-12-15: non-consecutive binds of the same PSO, heap and resources
/// otherwise take the same COM reference repeatedly, once per alternating
/// bind. Keep only a hint here. The actual references are still owned by
/// the front or the recording through CLOSE, even after a hash collision.
#[derive(Default)]
struct Pins {
    recent: [usize; 16],
    hits: u64,
    retained: u64,
    chunks: u64,
}

/// 2026-12-15: ordinary chunks reuse at most 2 KiB of pointer scratch per
/// active front. A burst of larger inline barriers cannot raise that limit.
const KEEP_REFS: usize = 256;
static PIN_TOTALS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

impl Pins {
    /// Mix alignment and page bits. A match always compares the entire
    /// nonzero pointer, never the hash. A miss can only take another pin.
    #[inline]
    fn slot(addr: usize) -> usize {
        ((addr >> 4) ^ (addr >> 12) ^ (addr >> 20)) & 15
    }

    /// 2026-12-15: the hint has exactly one recording's lifetime. Reset it
    /// on abandonment too, before any of the unsubmitted pins are released.
    fn reset(&mut self) {
        if crate::rev5::trace() {
            for (counter, value) in PIN_TOTALS.iter().zip([self.hits, self.retained, self.chunks]) {
                if value != 0 {
                    counter.fetch_add(value, Relaxed);
                }
            }
        }
        *self = Self::default();
    }
}

/// 2026-12-15: report how much redundant work the local cache avoided.
/// A front contributes when reset or dropped. No logging on the producer.
pub(super) fn report_pins(frame: u64) {
    if crate::rev5::recording() && crate::rev5::trace() {
        let [reused, retained, chunks] = PIN_TOTALS.each_ref().map(|n| n.swap(0, Relaxed));
        tracing::info!(frame, reused, retained, chunks, "NVIDIA deferred recording pins since last report");
    }
}

/// 2026-12-15: move ownership into the recording, retaining an empty
/// producer vector for the next chunk. The control still gives it away.
#[inline]
fn move_pins(from: &mut Vec<usize>, to: &mut Vec<usize>, pins: Option<&mut Pins>) {
    move_refs(from, to, pins, thin_reuse::on());
}

/// [`move_pins`] with sc-barriers-06's switch read (`CMAC_AMD_THIN_REUSE`, AMD only): on, the
/// front keeps its bounded empty storage without the pins experiment too. Off: as before.
#[inline]
fn move_refs(from: &mut Vec<usize>, to: &mut Vec<usize>, pins: Option<&mut Pins>, reuse: bool) {
    if from.is_empty() {
        return;
    }
    let keep = from.capacity() <= KEEP_REFS;
    if let Some(pins) = pins
        && keep
    {
        to.append(from);
        pins.chunks += 1;
    } else if reuse && keep {
        to.append(from);
        thin_reuse::chunk_kept();
    } else {
        to.extend(std::mem::take(from));
    }
}

/// What a title list keeps: the recording being written and its words not
/// handed over yet.
#[derive(Default)]
pub(super) struct Front {
    recording: Option<Arc<Recording>>,
    /// Beer RR (`crate::rrraw`): the bound pipeline is one whose dispatches
    /// show a surface the guides read. Never set while it is off.
    captures_surfaces: bool,
    /// Beer RR's boot mode was on when the recording began (kept here so that
    /// a bind does not read the recording the translators write to).
    keyed: bool,
    /// Beer RR: an evaluate waits in `words` for the lists before this one;
    /// nothing is handed over until the submission releases it.
    deferred_rr: bool,
    words: Vec<u64>,
    /// COM objects (`Pipeline`, `Resource`, `Heap`, `Signature`, ...) referenced
    /// by `words` that have been `AddRef`d on the title thread and will move
    /// into [`Recording`]'s `inner.refs` at [`Self::hand_over`].
    refs: Vec<usize>,
    /// Last object retained for this recording (avoids redundant atomics on
    /// repeated binds of the same PSO/heap).
    last_ref: usize,
    /// 2026-12-15: only the recording experiment allocates the extra slots.
    pins: Option<Box<Pins>>,
    closed: bool,
    submitted: bool,
    /// Blocks [`allocate_upload`] handed out while nothing was recorded (the
    /// list closed): kept until the next reset, as without the deferral.
    unrecorded: Vec<Vec<u8>>,
    /// 2026-12-22: the title's render phase last written into this
    /// recording's stream ([`PHASE`]; 0, 0: none, as a recording begins).
    /// Looked at only while lists take timestamps (`crate::cardzones::phased`).
    phase_said: [u64; 2],
}

impl Drop for Front {
    fn drop(&mut self) {
        self.leave();
    }
}

impl Front {
    /// Pins a COM object pointer (`Pipeline`, `Resource`, `Heap`, `Signature`, ...)
    /// until this recording finishes translating or drops, preventing UAF on
    /// `cmac-list-*` translator threads if the title frees the object early.
    #[inline]
    fn retain(&mut self, ptr: This) {
        if self.closed || self.recording.is_none() || ptr.is_null() {
            return;
        }
        let addr = ptr as usize;
        if addr == self.last_ref {
            return;
        }
        // 2026-12-15: the previous reference survives hand-over in inner.refs.
        // A hit still records the bind, only the redundant AddRef goes away.
        if let Some(pins) = &mut self.pins
            && pins.recent[Pins::slot(addr)] == addr
        {
            pins.hits += 1;
            self.last_ref = addr;
            return;
        }
        // SAFETY: title is actively passing this COM pointer into a list call.
        unsafe { com_add_ref(ptr) };
        // sc-barriers-06 counter: a pin that allocates (AMD + CMAC_AMD_W0_COUNTERS only).
        if self.refs.len() == self.refs.capacity() {
            thin_reuse::regrow();
        }
        self.refs.push(addr);
        // 2026-12-15: publish the pointer only after taking a real pin.
        if let Some(pins) = &mut self.pins {
            pins.recent[Pins::slot(addr)] = addr;
            pins.retained += 1;
        }
        self.last_ref = addr;
    }

    /// Lets go of the recording there is: one never submitted is not run
    /// any further (its calls are passed over).
    fn leave(&mut self) {
        // 2026-12-15: clear all pin hints before dropping either owner,
        // even if an abandoned list is immediately reset and recorded again.
        self.last_ref = 0;
        if let Some(pins) = &mut self.pins {
            pins.reset();
        }
        if let Some(recording) = self.recording.take()
            && !self.submitted
        {
            recording.abandoned.store(true, Release);
        }
        self.words.clear();
        // 2026-12-15: keep only bounded empty storage between recordings.
        // sc-barriers-06: CMAC_AMD_THIN_REUSE (AMD only) keeps it without the pins experiment.
        if !self.refs.is_empty() || (self.pins.is_none() && !thin_reuse::on()) || self.refs.capacity() > KEEP_REFS {
            release_refs(std::mem::take(&mut self.refs));
        }
    }

    /// Begins a recording, with `pipeline` bound.
    pub(super) fn begin(&mut self, kind: u32, pipeline: This) {
        self.leave();
        let recording = Arc::new(Recording::new(kind));
        self.keyed = recording.surfaces.is_some();
        self.captures_surfaces = self.keyed && crate::pipeline::captures_rr_surfaces(pipeline);
        self.deferred_rr = false;
        self.recording = Some(recording);
        self.unrecorded.clear();
        self.closed = false;
        self.submitted = false;
        self.phase_said = [0, 0];
        // 2026-12-15: allocate once per participating front, never per bind.
        if self.pins.is_none() && crate::rev5::recording() {
            self.pins = Some(Box::default());
        }
        self.retain(pipeline);
        // 2026-12-15: offer the initial PSO while the title and front still own it.
        if !pipeline.is_null() && crate::rev5::pso() {
            crate::pipeline::hint(pipeline);
        }
        self.put(RESET, &[pipeline as u64]);
    }

    #[inline]
    fn put(&mut self, op: u64, args: &[u64]) {
        if self.closed || self.recording.is_none() {
            return;
        }
        // (`op` is a constant at each call: only a pipeline's bind and the
        // three dispatches have anything here.)
        if op == Plain::SET_PIPELINE as u64 && self.keyed {
            self.captures_surfaces = crate::pipeline::captures_rr_surfaces(args[0] as This);
        }
        let captures = (op == Plain::DISPATCH as u64 || op == Plain::DISPATCH_X as u64 || op == Plain::EXECUTE_INDIRECT as u64)
            && self.captures_surfaces;
        if captures && let Some(recording) = &self.recording {
            // Told before the chunk can be translated.
            recording.surface_producer.store(true, Release);
        }
        if carriers::breaks(op, args) && let Some(recording) = &self.recording {
            recording.carry.alone();
        }
        self.words.push(op | (args.len() as u64) << 16);
        self.words.extend_from_slice(args);
        if captures || self.words.len() >= chunk() {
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
        if self.words.len() >= chunk() {
            self.hand_over();
        }
    }

    fn hand_over(&mut self) {
        let Some(recording) = &self.recording else { return };
        if self.words.is_empty() || self.deferred_rr {
            return;
        }
        let fresh = take_word_buf();
        let words = std::mem::replace(&mut self.words, fresh);
        recording.carry.handed(words.len());
        // 2026-12-15: learn only from the first chunk, excluding command data.
        if recording.handed.fetch_add(1, Release) == 0 {
            recording.watch.identify(recording.kind, &words);
        }
        let schedule = {
            let mut inner = held(&recording.inner);
            // 2026-12-16: adapt vodka v0.7.5's untranslated-word estimate.
            // Both producer and consumer update it under this same lock.
            if demand::enabled() {
                let pending = recording.pending_words.load(Relaxed);
                recording.pending_words.store(pending.saturating_add(words.len() as u64), Relaxed);
            }
            inner.chunks.push_back(words);
            // 2026-12-15: publish owned references under the same queue lock.
            move_pins(&mut self.refs, &mut inner.refs, self.pins.as_deref_mut());
            !std::mem::replace(&mut inner.scheduled, true)
        };
        if !schedule {
            // A thread (of ours, or the title's) is on it and takes this
            // chunk too, in order.
            return;
        }
        // Not deferring: translated here, at once, as without the deferral
        // ([`adapt`]). Not while this thread rewrites a global table: the
        // translation would wait for the rewrite it is inside.
        // 2026-12-17. The last, newly owned chunk of an already
        // submitted list can run here. Never steal an existing owner
        // or translate inside a table rewrite. Keep the queue for other lists.
        let urgent = self.closed && recording.required.load(Acquire);
        if translate_here(deferring(), REWRITING.get(), urgent) {
            recording.clone().run_guarded();
            return;
        }
        // 2026-12-15: queue residence starts at publication, outside the hot chunk path.
        if rev3::timing() {
            recording.queued_at.store(rev3::micros(), Release);
        }
        // 2026-12-15: distinguish repeated queue turns from active translation.
        recording.watch.queued();
        if reserve::plain() {
            held(&READY).queue.push_back(recording.clone());
            WORK.notify_one();
        } else if reserve::give(recording) {
            WORK.notify_one();
        }
    }

    fn close(&mut self) {
        if self.closed {
            return;
        }
        self.put(CLOSE, &[]);
        self.closed = true;
        if !self.hold() {
            self.hand_over();
        }
    }

    /// 2026-12-22. Before a draw or dispatch is written down, while lists
    /// take timestamps: the render phase the title records on this thread
    /// (`crate::cardzones::title_records`), written into the stream when it
    /// is another than the last one written ([`PHASE`]). The marks of the
    /// card's time are taken where the stream is translated, on a thread
    /// that knows no phase of the title's.
    #[inline(never)]
    fn say_phase(&mut self) {
        let now = crate::cardzones::phase_words();
        if now != self.phase_said {
            self.phase_said = now;
            self.put(PHASE, &now);
        }
    }
}

/// 2026-12-22. [`Front::say_phase`] for the list `this`, if lists take
/// timestamps in this run; one byte looked at otherwise.
#[inline(always)]
fn in_phase(this: This) {
    if crate::cardzones::phased() {
        front(this).say_phase();
    }
}

// 2026-12-22. The methods that record work, each with the title's render
// phase said first ([`in_phase`]); the list's table has these in place of
// the plain ones ([`MINE`]).
extern "system" fn draw_in_phase(this: This, vertices: u32, instances: u32, first: u32, first_instance: u32) {
    in_phase(this);
    draw(this, vertices, instances, first, first_instance);
}
extern "system" fn draw_indexed_in_phase(this: This, indices: u32, instances: u32, first: u32, base: i32, first_instance: u32) {
    in_phase(this);
    draw_indexed(this, indices, instances, first, base, first_instance);
}
extern "system" fn dispatch_in_phase(this: This, x: u32, y: u32, z: u32) {
    in_phase(this);
    dispatch(this, x, y, z);
}
extern "system" fn dispatch_x_in_phase(this: This, x: u32, y: u32, z: u32, flags: u32) {
    in_phase(this);
    dispatch_x(this, x, y, z, flags);
}
extern "system" fn dispatch_mesh_in_phase(this: This, x: u32, y: u32, z: u32) {
    in_phase(this);
    dispatch_mesh(this, x, y, z);
}
extern "system" fn dispatch_mesh_x_in_phase(this: This, x: u32, flags: u64, indirect: u64, payload: u64) {
    in_phase(this);
    dispatch_mesh_x(this, x, flags, indirect, payload);
}
extern "system" fn execute_indirect_in_phase(
    this: This,
    signature: This,
    max: u32,
    arguments: This,
    offset: u64,
    count: This,
    count_offset: u64,
) {
    in_phase(this);
    execute_indirect(this, signature, max, arguments, offset, count, count_offset);
}

/// Streams' memory to use again.
static WORDS: Mutex<Pool> = Mutex::new(Pool::new());

/// The most bytes of streams [`WORDS`] keeps: a stream is usually made with
/// `chunk() + 256` words (5 KiB), so 1,024 of them are 5 MiB. Without a
/// ceiling in bytes, 1,024 streams grown to `16 * CHUNK` words would be kept
/// for good (48 MiB).
const POOL_BYTES: usize = 8 << 20;

/// Streams kept to use again, at most 1,024 and [`POOL_BYTES`].
struct Pool {
    streams: Vec<Vec<u64>>,
    bytes: usize,
}

impl Pool {
    const fn new() -> Self {
        Pool { streams: Vec::new(), bytes: 0 }
    }

    fn take(&mut self) -> Option<Vec<u64>> {
        let s = self.streams.pop()?;
        self.bytes -= s.capacity() * 8;
        Some(s)
    }

    /// Keeps `s` if it fits; else it is freed.
    fn keep(&mut self, mut s: Vec<u64>) {
        let bytes = s.capacity() * 8;
        if self.streams.len() < 1024 && s.capacity() <= 16 * CHUNK && self.bytes + bytes <= POOL_BYTES {
            s.clear();
            self.bytes += bytes;
            self.streams.push(s);
        }
    }
}

/// Thread-local word-buffer cache so recording & translator threads recycle
/// 384-word chunks without hitting the global `WORDS` mutex on every hand-over.
const TLS_WORDS_MAX: usize = 8;
const TLS_WORDS_BATCH: usize = 4;

thread_local! {
    static TLS_WORDS: std::cell::RefCell<Vec<Vec<u64>>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn take_word_buf() -> Vec<u64> {
    if let Ok(Some(buf)) = TLS_WORDS.try_with(|c| c.borrow_mut().pop()) {
        return buf;
    }
    let mut pulled = [const { None }; TLS_WORDS_BATCH];
    let mut n = 0;
    {
        let mut pool = held(&WORDS);
        while n < TLS_WORDS_BATCH {
            if let Some(s) = pool.take() {
                pulled[n] = Some(s);
                n += 1;
            } else {
                break;
            }
        }
    }
    if n == 0 {
        return Vec::with_capacity(chunk() + 256);
    }
    let first = pulled[0].take().unwrap();
    if n > 1 {
        let _ = TLS_WORDS.try_with(|c| {
            let mut local = c.borrow_mut();
            for slot in &mut pulled[1..n] {
                if let Some(s) = slot.take() {
                    local.push(s);
                }
            }
        });
    }
    first
}

/// 2026-12-15: workers often have a full local cache when a long recording
/// closes. Reuse its vector for the shared overflow, avoiding allocation and
/// growth under pressure. Keep the original stream order and both size caps.
fn recycle_streams(
    mut streams: Vec<Vec<u64>>,
    local: &mut Vec<Vec<u64>>,
    reuse: bool,
) -> Vec<Vec<u64>> {
    if reuse {
        if local.len() < TLS_WORDS_MAX {
            streams.retain_mut(|s| {
                if s.capacity() <= 16 * CHUNK && local.len() < TLS_WORDS_MAX {
                    s.clear();
                    local.push(std::mem::take(s));
                    false
                } else {
                    true
                }
            });
        }
        return streams;
    }
    let mut spill = Vec::new();
    for mut s in streams {
        if s.capacity() <= 16 * CHUNK && local.len() < TLS_WORDS_MAX {
            s.clear();
            local.push(s);
        } else {
            spill.push(s);
        }
    }
    spill
}

fn give_back(streams: Vec<Vec<u64>>) {
    if streams.is_empty() {
        return;
    }
    // 2026-12-15: unavailable thread storage at shutdown drops the streams.
    let Ok(spill) = TLS_WORDS.try_with(|c| {
        recycle_streams(streams, &mut c.borrow_mut(), crate::rev5::recording())
    }) else {
        return;
    };
    if !spill.is_empty() {
        let mut words = held(&WORDS);
        for s in spill {
            words.keep(s);
        }
    }
}

/// Rev 8, 2026-12-15: keep the FIFO turn under the same queue lock,
/// shared by every worker. Caller claims always use the selected recording.
static READY: Mutex<early::Ready> = Mutex::new(early::Ready::new());
static WORK: Condvar = Condvar::new();
// 2026-12-15: advisory only. A stale idle count must never prevent caller progress.
static IDLE: AtomicU64 = AtomicU64::new(0);


/// Lists of ours no recording uses.
static BACKS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

use crate::rrraw::guides::surfaces::{self, FrameKey};

/// What records an evaluate of Beer RR on the list of ours it is given
/// ([`defer_rr_evaluate`]).
type RrEvaluate = Box<dyn FnOnce(This) + Send>;

/// A title list's calls, handed over in chunks, and the list of ours they
/// are made on.
pub(crate) struct Recording {
    kind: u32,
    // Beer RR's water and glass surfaces (larp-more-better v0.8.1, 82a3657,
    // GPL-3.0-or-later, `list/thin.rs`; 2026-12-22): translators run ahead
    // and out of order, so what a list's dispatches show stays with its
    // recording until the submission puts it under the frame it runs in.
    /// The frame it began in; none while Beer RR's boot mode is off.
    surfaces: Option<FrameKey>,
    captures: Option<Arc<Mutex<surfaces::Held>>>,
    /// One of its dispatches shows a surface.
    surface_producer: AtomicBool,
    /// For a list with an evaluate: the frame it was submitted in, and the
    /// layouts the lists before it leave that frame's surfaces in.
    rr_prefix: std::sync::OnceLock<(FrameKey, Arc<surfaces::PrefixLayouts>)>,
    /// The evaluates the stream's [`RR_EVALUATE`] calls stand for, in order.
    /// (LMB has each in the stream as a pointer; here a recording let go of
    /// frees them with itself.)
    evaluates: Mutex<VecDeque<RrEvaluate>>,
    inner: Mutex<Inner>,
    /// Translated to its end.
    done: AtomicBool,
    /// Number of threads currently waiting on [`Self::moved`]; avoids calling
    /// `Condvar::notify_all()` on every chunk when no submitter is waiting.
    waiters: std::sync::atomic::AtomicU32,
    /// The list of ours was cut at a wait for a memory value
    /// ([`Self::publish_cut`], 2026-12-22).
    cut: AtomicBool,
    /// Mirror of `inner.back` for lock-free reads once created.
    back_ptr: std::sync::atomic::AtomicUsize,
    /// Told when chunks are translated and when it is done.
    moved: Condvar,
    abandoned: AtomicBool,
    /// The translator that has it, for whoever has to wait for it
    /// ([`boost`], 2026-12-22; 0: none, or one that no one may raise).
    owner: AtomicU64,
    /// Chunks handed over, and translated.
    handed: AtomicU64,
    translated: AtomicU64,
    // Rev 9, 2026-12-16: advisory only, never a completion predicate.
    pending_words: AtomicU64,
    // 2026-12-15: submissions close a recording permanently. Workers can see
    // newly urgent work between chunks without foreign thread handles.
    required: AtomicBool,
    queued_at: AtomicU64,
    // 2026-12-15: local cost of earlier chunks in this recording, reset on each list.
    chunk_cost_us: AtomicU64,
    /// 2026-12-15: closing time and optional per-worker trace for this recording.
    watch: finisher::Watch,
    /// 2026-12-22: the title's render phase as of the last word translated
    /// ([`PHASE`]): the thread that translates the next chunk takes it up.
    /// Touched only while lists take timestamps.
    phase: Mutex<Option<&'static str>>,
    /// 2026-12-22: which others it shares its list of ours with ([`carriers`]).
    carry: carriers::Carry,
}

#[derive(Default)]
struct Inner {
    chunks: VecDeque<Vec<u64>>,
    /// Streams translated (commands may name places in them until the end).
    kept: Vec<Vec<u64>>,
    /// COM objects (`This`) pinned via `AddRef` for the duration of this
    /// recording; released after `CLOSE` finishes translating or on `Drop`.
    refs: Vec<usize>,
    /// It is among [`READY`] or being translated.
    scheduled: bool,
    /// The list of ours (0: none yet).
    back: usize,
    // 2026-12-16: vodka v0.7.5 distinguishes external calls that need
    // intermediate progress from submissions which need only CLOSE.
    progress_waiters: usize,
    /// That list was closed by the stream.
    closed: bool,
    /// 2026-12-22: the recordings before and behind it in its list ([`carriers`]).
    links: carriers::Links,
}

impl Recording {
    /// Words handed over and not translated yet, else chunks (advisory).
    fn remaining_work(&self) -> u64 {
        let words = self.pending_words.load(Relaxed);
        let left = if words != 0 { words } else { self.handed.load(Relaxed).saturating_sub(self.translated.load(Relaxed)) };
        left + self.carry.chain_words()
    }

    fn new(kind: u32) -> Self {
        Self::with_surface_key(kind, surfaces::render_key())
    }

    fn with_surface_key(kind: u32, surfaces: Option<FrameKey>) -> Self {
        Recording {
            kind,
            surfaces,
            captures: surfaces.map(|_| Arc::default()),
            surface_producer: AtomicBool::new(false),
            rr_prefix: std::sync::OnceLock::new(),
            evaluates: Mutex::default(),
            inner: Mutex::default(),
            done: AtomicBool::new(false),
            waiters: std::sync::atomic::AtomicU32::new(0),
            cut: AtomicBool::new(false),
            back_ptr: std::sync::atomic::AtomicUsize::new(0),
            moved: Condvar::new(),
            abandoned: AtomicBool::new(false),
            owner: AtomicU64::new(0),
            handed: AtomicU64::new(0),
            translated: AtomicU64::new(0),
            pending_words: AtomicU64::new(0),
            required: AtomicBool::new(false),
            queued_at: AtomicU64::new(0),
            chunk_cost_us: AtomicU64::new(0),
            // 2026-12-15: never inherit a previous front's priority or timings.
            watch: finisher::Watch::new(),
            phase: Mutex::new(None),
            carry: Default::default(),
        }
    }

    /// [`translate`], and with Beer RR on under this recording's frame.
    #[inline]
    fn translate_chunk(&self, back: This, chunk: &[u64]) -> (u64, bool) {
        if self.surfaces.is_none() {
            return translate(back, chunk, self);
        }
        let run = || {
            surfaces::translating(self.surfaces, self.captures.clone(), || {
                translate(back, chunk, self)
            })
        };
        match self.rr_prefix.get() {
            Some((key, layouts)) => surfaces::submitted(*key, layouts.clone(), run),
            None => run(),
        }
    }

    fn done(&self) -> bool {
        self.done.load(Acquire)
    }

    /// The list of ours it went to (null: none yet).
    fn back(&self) -> This {
        let p = self.back_ptr.load(Acquire);
        if p != 0 {
            return p as This;
        }
        held(&self.inner).back as This
    }

    /// Takes it out of [`READY`] if no thread has taken it yet: the caller
    /// translates it ([`Self::run`]).
    fn claim(self: &Arc<Self>) -> bool {
        let mut ready = held(&READY);
        match ready.queue.iter().position(|r| Arc::ptr_eq(r, self)) {
            Some(i) => {
                ready.queue.remove(i);
                true
            }
            None => {
                drop(ready);
                self.claim_held()
            }
        }
    }

    /// Waits until the chunks handed over so far are translated (and with
    /// `whole`, until it is done); translates it here if no thread of ours
    /// has taken it.
    fn wait(self: &Arc<Self>, whole: bool) {
        // (`CMAC_THIN_HITCH_MS`, a measurement: this caller's wait, 2026-12-18.)
        if crate::thinhitch::on() {
            let since = std::time::Instant::now();
            self.wait_untimed(whole);
            let us = since.elapsed().as_micros() as u64;
            if us >= 50 {
                crate::thinhitch::external_waited(us);
            }
            return;
        }
        self.wait_untimed(whole);
    }

    fn wait_untimed(self: &Arc<Self>, whole: bool) {
        let target = self.handed.load(Acquire);
        loop {
            let finished = if whole { self.done() } else { self.translated.load(Acquire) >= target };
            if finished {
                return;
            }
            if self.claim() {
                self.run_guarded();
                continue;
            }
            if self.run_before() {
                continue;
            }
            let inner = held(&self.inner);
            let finished = if whole { self.done() } else { self.translated.load(Acquire) >= target };
            if finished {
                return;
            }
            // (Timed: a chunk handed after the check is told too, but a
            // claim of ours races the thread that takes it.)
            self.wait_for_change(inner, whole, 2);
        }
    }

    // Rev 9, 2026-12-16: adapted from vodka v0.7.5 list/thin.rs
    // wait_for_change (GPL-3.0-or-later). Register while holding the same
    // lock as the progress check and publication, including on timeout.
    fn wait_for_change(&self, mut inner: std::sync::MutexGuard<'_, Inner>, whole: bool, ms: u64) -> bool {
        if !whole {
            inner.progress_waiters += 1;
        }
        self.waiters.fetch_add(1, AcqRel);
        // 2026-12-22: said as a waiter first, so that the next chunk does not
        // lower the translator again at once (vodka v0.9.0).
        if boost::donates() {
            boost::raise_owner(self, true);
        }
        let (mut inner, result) = self.moved.wait_timeout(inner, std::time::Duration::from_millis(ms))
            .unwrap_or_else(|e| e.into_inner());
        self.waiters.fetch_sub(1, Release);
        if !whole {
            inner.progress_waiters -= 1;
        }
        !result.timed_out()
    }

    fn run_guarded(self: &Arc<Self>) {
        // 2026-12-15: inline translation never touches the submitting thread's
        // priority. Separate that CPU work from time asleep on another worker.
        // 2026-12-16: an inline owner always finishes its own recording.
        // 2026-12-22: and those chained behind it in its list ([`carriers`]).
        let mut next = self.translate_guarded(false, Metric::StealUs, None);
        while let Some(recording) = next {
            next = recording.translate_guarded(false, Metric::StealUs, None);
        }
    }

    /// `worker`: this thread is a translator, with its place among those at work.
    fn translate_guarded(
        self: &Arc<Self>,
        boost: bool,
        metric: Metric,
        worker: Option<&mut send::Counted>,
    ) -> Option<Arc<Self>> {
        let began = rev3::start();
        if began.is_some() {
            let at = self.queued_at.swap(0, Acquire);
            if at != 0 {
                rev3::add(Metric::QueueUs, rev3::micros().saturating_sub(at));
            }
        }
        let next = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(boost, worker)))
            .unwrap_or_else(|_| crate::host::fail(format_args!("a thread that translates lists panicked")));
        rev3::elapsed(metric, began);
        next
    }

    /// Keep a demand boost local to one recording, including unwind and
    /// abandonment, so background work cannot inherit it (2026-12-15).
    fn run(self: &Arc<Self>, boost_on_demand: bool, mut worker: Option<&mut send::Counted>) -> Option<Arc<Self>> {
        let mut boost = DemandBoost(false);
        // 2026-12-22: a translator others can raise ([`boost`]), else one that
        // raises itself between chunks.
        let owner = (boost_on_demand && boost::donates()).then(|| boost::Owner::begin(self, SHARD.get()));
        let trial = demand::enabled();
        // 2026-12-15: sample at a bounded cadence, not at every recorded draw.
        // 2026-12-15: isolate adaptive ordering from GPU submission splitting.
        let adaptive = crate::rev4::adaptive() || crate::rev5::order();
        let mut turn = self.watch.start(SHARD.get());
        let mut prev: Option<(Vec<u64>, bool)> = None;
        let mut back: This = std::ptr::null();
        loop {
            let (chunk, wake_done) = {
                let mut inner = held(&self.inner);
                if let Some((done_chunk, closed)) = prev.take() {
                    // 2026-12-16: publish the committed chunk before a
                    // possible change of worker. References stay in inner.
                    if trial {
                        let words = self.pending_words.load(Relaxed);
                        self.pending_words.store(words.saturating_sub(done_chunk.len() as u64), Relaxed);
                    }
                    inner.kept.push(done_chunk);
                    self.translated.fetch_add(1, Release);
                    let waiting = self.waiters.load(Acquire);
                    let wake = if trial {
                        demand::needs_wake(closed, inner.progress_waiters, waiting)
                    } else {
                        waiting != 0
                    };
                    if closed {
                        inner.closed = true;
                        let kept = std::mem::take(&mut inner.kept);
                        let next_chunk = inner.chunks.pop_front();
                        let refs = if next_chunk.is_none() {
                            inner.scheduled = false;
                            std::mem::take(&mut inner.refs)
                        } else {
                            Vec::new()
                        };
                        // 2026-12-15: publish the final turn before waking a waiter.
                        drop(turn.take());
                        self.watch.publish();
                        // 2026-12-22: its list goes to the recording placed behind it
                        // before it is known as done: a submission names a list once
                        // all of it is translated ([`carriers`]).
                        let mut wake = wake;
                        let mut chained = None;
                        if let Some((next, head)) = inner.links.take_next() {
                            drop(inner);
                            self.pass_carrier(&next, head, back);
                            inner = held(&self.inner);
                            // (Whoever began to wait meanwhile.)
                            wake |= self.waiters.load(Acquire) != 0;
                            chained = Some(next);
                        }
                        self.done.store(true, Release);
                        drop(inner);
                        // 2026-12-15: vodka v0.7.5 list/thin.rs (GPL-3.0-or-later).
                        // Publish and unlock first. The same worker keeps all references
                        // through CLOSE and handles cleanup before leaving this function.
                        // Rev 9, 2026-12-16: a waiting caller can use the
                        // published closed list during this owner's cleanup.
                        let early = wake && (trial || crate::rev4::wake_early());
                        if early {
                            self.moved.notify_all();
                        }
                        let cleanup = rev3::start();
                        give_back(kept);
                        if !refs.is_empty() {
                            release_refs(refs);
                        }
                        rev3::elapsed(Metric::CleanupUs, cleanup);
                        if wake && !early {
                            self.moved.notify_all();
                        }
                        if chained.is_some() {
                            // (A placed recording is closed: nothing follows its CLOSE.)
                            return chained;
                        }
                        // 2026-12-16: no exchange after CLOSE, even if a
                        // trailing chunk was already taken by this owner.
                        (next_chunk?, false)
                    } else {
                        // 2026-12-22: work nobody asks for makes way at a
                        // chunk boundary, under a limit ([`reserve`]; off).
                        if let Some(place) = worker.as_deref_mut()
                            && waiting == 0 && !inner.chunks.is_empty()
                            && self.yields_excess(place, reserve::Reserve::ours())
                        {
                            drop(turn.take());
                            if rev3::timing() {
                                self.queued_at.store(rev3::micros(), Release);
                            }
                            self.watch.queued();
                            return None;
                        }
                        // Rev 9, 2026-12-16: vodka v0.7.5 list/thin.rs
                        // worker handoff. Never block on READY while holding
                        // inner. The next owner sees scheduled=true and the
                        // remaining chunks untouched. Only workers may yield.
                        if trial && worker.is_some() && waiting == 0 && !inner.chunks.is_empty()
                            && early::submitting() && !self.required.load(Acquire)
                            && let Ok(mut ready) = READY.try_lock()
                            && let Some(next) = demand::handoff(&mut ready, self, largest_first())
                        {
                            drop(turn.take());
                            if rev3::timing() {
                                self.queued_at.store(rev3::micros(), Release);
                            }
                            self.watch.queued();
                            return Some(next);
                        }
                        let next_chunk = inner.chunks.pop_front();
                        if next_chunk.is_none() {
                            // 2026-12-15: exclude idle gaps while the title writes more.
                            drop(turn.take());
                            inner.scheduled = false;
                            drop(inner);
                            if wake {
                                self.moved.notify_all();
                            }
                            return None;
                        }
                        (next_chunk.unwrap(), wake)
                    }
                } else {
                    let Some(chunk) = inner.chunks.pop_front() else {
                        // 2026-12-15: another owner may resume after the unlock.
                        drop(turn.take());
                        inner.scheduled = false;
                        let wake = self.waiters.load(Acquire) != 0;
                        drop(inner);
                        if wake {
                            self.moved.notify_all();
                        }
                        return None;
                    };
                    if inner.back == 0 && let Some(b) = self.carried_back(&inner) {
                        // Behind another recording in its list, which this one names
                        // and does not own ([`carriers`]).
                        self.back_ptr.store(b, Release);
                        back = b as This;
                    } else {
                        if inner.back == 0 {
                            let b = back_list(self.kind) as usize;
                            inner.back = b;
                            self.back_ptr.store(b, Release);
                        }
                        back = inner.back as This;
                    }
                    (chunk, false)
                }
            };
            if wake_done {
                self.moved.notify_all();
            }
            // 2026-12-15: check urgency after dropping the recording lock,
            // including lists already in translation when the caller arrived.
            if let Some(owner) = &owner {
                owner.at_chunk(self);
            } else if boost_on_demand && !boost.0 && (self.required.load(Acquire) || self.waiters.load(Acquire) != 0) {
                boost.0 = set_priority(true);
                if boost.0 {
                    rev3::add(Metric::Boosts, 1);
                }
            }
            // (A global table is read under [`reading`], at each draw.)
            // 2026-12-15: a vector of copy calls can cost much less than the same
            // word count of draws. Sample the first chunk and one in eight thereafter.
            let started = (adaptive && self.translated.load(Relaxed).is_multiple_of(8))
                .then(std::time::Instant::now);
            // 2026-12-22. While lists take timestamps: this thread's marks are under the
            // render phase the title recorded the chunk in (the recording's, as of its
            // last chunk and the phase words of this one), and the thread's own phase is
            // put back behind the chunk (the title's thread translates its own lists too).
            let phased = crate::cardzones::phased();
            let own_phase = if phased { crate::cardzones::title_records(*held(&self.phase)) } else { None };
            // (Merged 2026-12-22: the chunk goes through Beer RR's `translate_chunk`, inside the phase kept around it.)
            let (_calls, closed) = self.translate_chunk(back, &chunk);
            if phased {
                *held(&self.phase) = crate::cardzones::title_records(own_phase);
            }
            if let Some(started) = started {
                let elapsed = started.elapsed().as_micros() as u64;
                let old = self.chunk_cost_us.load(Relaxed);
                self.chunk_cost_us.store(smoothed_cost(old, elapsed), Relaxed);
            }
            prev = Some((chunk, closed));
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let inner = self.inner.get_mut().unwrap_or_else(|e| e.into_inner());
        carriers::let_go(inner);
        give_back(inner.chunks.drain(..).chain(std::mem::take(&mut inner.kept)).collect());
        if inner.back != 0 {
            if !inner.closed {
                // Left in the middle.
                super::close(inner.back as This);
            }
            const BACKS_MOST: usize = 256;
            let keep = {
                let mut backs = held(&BACKS);
                (backs.len() < BACKS_MOST).then(|| backs.push(inner.back)).is_some()
            };
            if !keep {
                // SAFETY: `back_list` made it with `Box::into_raw`; nobody uses it.
                unsafe { drop(Box::from_raw(inner.back as *mut List)) };
            }
        }
        let refs = std::mem::take(&mut inner.refs);
        if !refs.is_empty() {
            release_refs(refs);
        }
    }
}

/// A list of ours, closed (opened by its stream's first call, a reset).
fn back_list(kind: u32) -> This {
    if let Some(back) = held(&BACKS).pop() {
        // SAFETY: a list of ours nobody uses.
        unsafe { (*(back as *mut List)).kind = kind };
        return back as This;
    }
    Box::into_raw(super::back_list_boxed(kind)).cast_const().cast()
}

thread_local! {
    /// This thread is one of ours that translates.
    static TRANSLATOR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// 2026-12-17. Hybrid and six-core trial, respecting an explicit count.
mod cores16;

fn threads() -> usize {
    if let Ok(raw) = std::env::var("CMAC_THIN_THREADS")
        && let Ok(n) = raw.trim().parse::<usize>()
        && n >= 1
    {
        return n.min(MOST_THREADS);
    }
    if let Some(n) = cores16::count(std::thread::available_parallelism().map_or(8, |n| n.get())) { return n.min(MOST_THREADS); }
    // 2026-12-19: counted on the frame threads' processors, after vodka
    // 0.7.7's `threads_for` (skuza-oss/vodka, GPL-3.0-or-later): 2 on six
    // logical processors or fewer, 3 on eight, half above (at most 8). Ours
    // gave half of every logical processor the PC has, whatever the
    // process's affinity: 8 on four cores and eight threads of a larger
    // processor, crowding the title's own threads.
    // 2026-12-22, vodka v0.9.0 (6c64949): they are not bound to the frame
    // threads' processors, so the slower cores left beside those count too.
    threads_for(translator_logical(), cap_16t())
}

/// The processors the translators run on: the frame threads' where
/// `CMAC_THIN_CORES` binds them there, with the slower cores beside those
/// otherwise. A processor of four fast cores keeps its own count: vodka's rule
/// gives it 2 whatever is beside them (ours: [`threads_for`]).
/// `CMAC_THIN_HYBRID=0`: the frame threads' alone, as before (on unless `0`;
/// vodka has no switch for it). So too with `CMAC_THIN_SCHEDULER=cmac`
/// ([`send::rules`]).
fn translator_logical() -> usize {
    static HYBRID: OnceLock<bool> = OnceLock::new();
    let frame = crate::frame_logical();
    if !send::vodka()
        || thin_cores_fast(std::env::var("CMAC_THIN_CORES").ok().as_deref())
        || (1..=4).contains(&crate::frame_physical())
        || !crate::perf_flags::env_bool(
            &HYBRID,
            "CMAC_THIN_HYBRID",
            "list translators are counted on the slower cores beside the frame threads' too",
        )
    {
        return frame;
    }
    unbound_logical(frame, crate::background_logical(), std::thread::available_parallelism().map_or(frame, |n| n.get()))
}

/// The processors of threads bound to none: `frame`, and with slower cores
/// left over ([`crate::background_logical`]) those as well. From vodka
/// v0.9.0's `WorkerCpus` (GPL-3.0-or-later, efb4938). An even processor counts
/// as before.
fn unbound_logical(frame: usize, background: usize, available: usize) -> usize {
    if background == 0 { frame } else { frame.saturating_add(background).min(available) }
}

/// `CMAC_THIN_CAP_16T=1` (off unless set, and not with `CMAC_THIN_SCHEDULER=cmac`: a lower
/// number in place of the one in use; off in vodka too, its `LARP_THIN_CAP_16T`,
/// amazedturnip's #3633): at most six translators on 14 to 16 processors, which
/// leaves room beside the title's 7 or 8 recording threads.
fn cap_16t() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| send::vodka() && cmac_core::switch::on("CMAC_THIN_CAP_16T"))
}

/// The translators for `logical` frame processors. Vodka 0.7.7 gives 2 to
/// four cores of eight threads; on those (an affinity of four cores and
/// eight threads, the city sweep, 2026-12-19) 3 scored 41.1 fps, 1% low
/// 31.3, 0.1% low 29.8, where vodka scored 39.7, 31.0 and 29.4, 2 gave
/// 37.2, 27.5 and 26.2, and 4 gave 41.6, 26.3 and 21.4.
fn threads_for(logical: usize, cap_16t: bool) -> usize {
    if logical <= 6 {
        return 2;
    }
    if logical <= 8 {
        return 3;
    }
    (logical / 2).min(if cap_16t && logical <= 16 { 6 } else { 8 }).min(MOST_THREADS)
}

#[cfg(test)]
mod frame_threads_tests {
    use super::{threads_for, unbound_logical};

    /// 2026-12-19: half the logical processors above eight (6 on six cores
    /// and twelve threads: the 6C/12T A/B of vodka 225e47f measured 43.0 fps
    /// with 6 against 40.8 with 10), 3 on eight, 2 on six or fewer.
    #[test]
    fn translators_follow_the_frame_processors() {
        assert_eq!(threads_for(16, false), 8);
        assert_eq!(threads_for(32, false), 8);
        assert_eq!(threads_for(12, false), 6);
        assert_eq!(threads_for(8, false), 3);
        assert_eq!(threads_for(6, false), 2);
        assert_eq!(threads_for(4, false), 2);
    }

    /// From vodka v0.9.0's `translator_pool_and_streaming_boosts_follow_worker_affinity`
    /// and `frame_pool_sizing_honours_physical_cores_and_overrides`.
    #[test]
    fn slower_cores_beside_the_frames_count_and_the_16t_cap_leaves_room() {
        // The frame threads' processors, the slower ones, the process's.
        for (frame, background, available, logical, workers) in [
            (8, 16, 24, 24, 8), (8, 16, 12, 12, 6), (12, 8, 20, 20, 8), (16, 8, 24, 24, 8),
            // An even processor, and one half of which the frames are bound to.
            (12, 0, 12, 12, 6), (16, 0, 16, 16, 8), (8, 0, 16, 8, 3),
        ] {
            assert_eq!(unbound_logical(frame, background, available), logical);
            assert_eq!(threads_for(logical, false), workers);
        }
        for (logical, capped) in [(6, 2), (8, 3), (10, 5), (12, 6), (14, 6), (15, 6), (16, 6), (17, 8), (24, 8), (32, 8)] {
            assert_eq!(threads_for(logical, true), capped, "{logical}");
        }
    }
}

/// The translator threads' priority: above normal, and out of Windows 11's
/// power throttling, unless `CMAC_THIN_PRIORITY` is `0`, `normal` or `off`
/// (vodka 360e65a, GPL-3.0-or-later, after recompdev/tequila b1bafc74;
/// 2026-12-11).
fn thin_priority_on(value: Option<&str>) -> bool {
    !matches!(value.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("0" | "normal" | "off"))
}

// 2026-12-15: adapt vodka 24c529a / a99e7d9 (GPL-3.0-or-later) priority
// and required-list experiments. CMAC keeps its current default. No remote
// handles or out-of-thread boosts: the owner checks between ordered chunks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Policy {
    Above,
    Normal,
    NormalUnthrottled,
    Demand,
}

fn policy(value: Option<&str>) -> Policy {
    match value.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("demand") => Policy::Demand,
        Some("normal-unthrottled") => Policy::NormalUnthrottled,
        _ if thin_priority_on(value) => Policy::Above,
        _ => Policy::Normal,
    }
}

fn priority_mode() -> Policy {
    static MODE: OnceLock<Policy> = OnceLock::new();
    *MODE.get_or_init(|| policy(std::env::var("CMAC_THIN_PRIORITY").ok().as_deref()))
}

fn set_priority(above: bool) -> bool {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_NORMAL,
    };
    let level = if above { THREAD_PRIORITY_ABOVE_NORMAL } else { THREAD_PRIORITY_NORMAL };
    // SAFETY: this is always the calling worker. No handle escapes this call.
    let ok = unsafe { SetThreadPriority(GetCurrentThread(), level) }.is_ok();
    if !ok {
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| tracing::warn!(above, "translator thread priority request failed"));
    }
    ok
}

struct DemandBoost(bool);

impl Drop for DemandBoost {
    fn drop(&mut self) {
        if self.0 && !set_priority(false) && !set_priority(false) {
            tracing::warn!("translator could not return to normal priority");
        }
    }
}

fn largest_first() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| rev3::enabled("CMAC_THIN_LARGEST"))
}

/// 2026-12-15: Kovak 0.8.0, following Tequila 0.2.0 (GPL-3.0-or-later).
/// Use one stable snapshot of outstanding chunks per closed
/// recording. Sort only the submission's private work list, outside READY.
/// The original slots still define the command list order observed by the GPU.
fn order_pending(pending: &mut [Arc<Recording>], largest: bool, adaptive: bool) {
    if (largest || adaptive) && pending.len() > 1 {
        // Rev 9, 2026-12-16: use a single word estimate per pending job as
        // in vodka v0.7.5. A small final chunk must not outweigh a full one.
        if demand::enabled() && !adaptive {
            pending.sort_by_cached_key(|r| std::cmp::Reverse(demand::work(r)));
            return;
        }
        pending.sort_by_cached_key(|r| {
            let count = r.handed.load(Acquire).saturating_sub(r.translated.load(Acquire));
            if !adaptive {
                return std::cmp::Reverse(count);
            }
            let cost = r.chunk_cost_us.load(Relaxed);
            // 2026-12-15: keep stable chunk order for cold lists. Winsorize
            // measurements so one in-driver stall cannot dominate future jobs.
            std::cmp::Reverse(count.saturating_mul(if cost == 0 { 8 } else { cost }))
        });
    }
}

fn smoothed_cost(previous: u64, elapsed: u64) -> u64 {
    let us = elapsed.clamp(1, 128);
    if previous == 0 { us } else { (previous * 3 + us + 2) / 4 }
}

/// The translator threads bound where the title's frame threads are
/// (`crate::host::frame_thread`) with `CMAC_THIN_CORES` `1`, `fast` or
/// `pcores`; on every processor otherwise (vodka 360e65a; 2026-12-11).
fn thin_cores_fast(value: Option<&str>) -> bool {
    matches!(value.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("1" | "fast" | "pcores"))
}

#[cfg(test)]
#[test]
fn translator_priority_is_raised_and_binding_asked_for() {
    // 2026-12-11 (vodka 360e65a).
    assert!(thin_priority_on(None));
    assert!(thin_priority_on(Some("1")));
    assert!(!thin_priority_on(Some(" OFF ")));
    assert!(!thin_priority_on(Some("normal")));
    assert!(!thin_priority_on(Some("0")));
    assert!(!thin_cores_fast(None));
    assert!(thin_cores_fast(Some("PCores")));
    assert!(!thin_cores_fast(Some("0")));
}

// 2026-12-15: compare power policy independently and keep ties FIFO.
#[test]
fn scheduling_controls_and_batch_order_are_independent() {
    assert_eq!(policy(None), Policy::Above);
    assert_eq!(policy(Some("normal")), Policy::Normal);
    assert_eq!(policy(Some(" Normal-Unthrottled ")), Policy::NormalUnthrottled);
    assert_eq!(policy(Some("demand")), Policy::Demand);
    let list = |kind, handed, translated| {
        let rec = Arc::new(Recording::new(kind));
        rec.handed.store(handed, Release);
        rec.translated.store(translated, Release);
        rec
    };
    let slots = [list(0, 3, 2), list(1, 9, 3), list(2, 6, 0), list(3, 0, 1)];
    let mut pending = slots.clone();
    order_pending(&mut pending, false, false);
    assert_eq!(pending.each_ref().map(|r| r.kind), [0, 1, 2, 3]);
    order_pending(&mut pending, true, false);
    assert_eq!(pending.each_ref().map(|r| r.kind), [1, 2, 0, 3]);
    assert_eq!(slots.each_ref().map(|r| r.kind), [0, 1, 2, 3]);

    // 2026-12-15: one already running, two unrelated, all slots unchanged.
    let mut queue = VecDeque::from([list(5, 1, 0), slots[0].clone(), slots[2].clone(), list(6, 1, 0)]);
    assert_eq!(promote_ready(&mut queue, &pending, false).unwrap().kind, 2);
    assert_eq!(queue.iter().map(|r| r.kind).collect::<Vec<_>>(), [0, 5, 6]);
    assert!(promote_ready(&mut queue, &pending[..2], false).is_none());
    assert_eq!(queue.iter().map(|r| r.kind).collect::<Vec<_>>(), [0, 5, 6]);
}

/// 2026-12-15: limit lookahead to six candidates and preserve all current
/// submission requests. A worker owes the head three turns after each hint.
/// Only independent, already queued work can move; never touch a list's chunks.
fn hinted_position(
    candidates: impl Iterator<Item = (bool, bool)>,
    cooldown: &mut u8,
) -> usize {
    if *cooldown != 0 {
        *cooldown -= 1;
        return 0;
    }
    for (i, (required, predicted)) in candidates.take(6).enumerate() {
        if required {
            break;
        }
        if predicted {
            if i != 0 {
                *cooldown = 3;
            }
            return i;
        }
    }
    0
}

/// 2026-12-15: only the opt-in worker uses the repeated-delay hint. The
/// baseline retains pop_front and a submitting thread can always steal work.
fn take_ready(ready: &mut VecDeque<Arc<Recording>>, cooldown: &mut u8) -> Option<Arc<Recording>> {
    if ready.len() > 1 && (crate::rev5::priority() || crate::rev5::predict()) {
        let frame = crate::rev5::frame();
        let candidates = ready.iter().map(|r| (r.required.load(Acquire), r.watch.predicted(frame)));
        let i = hinted_position(candidates, cooldown);
        if i != 0 {
            // 2026-12-15: in shadow mode count opportunities but leave FIFO intact.
            ready[i].watch.nominated();
            if crate::rev5::priority() {
                finisher::PROMOTED.fetch_add(1, Relaxed);
                return ready.remove(i);
            }
        }
    }
    ready.pop_front()
}

/// 2026-12-15: bounded hints cannot jump an already demanded job or repeatedly
/// take a turn from the oldest recording, including when every worker is busy.
#[test]
fn worker_lookahead_respects_demand_fifo_and_has_a_fairness_limit() {
    let cold = (false, false);
    let hot = (false, true);
    let required = (true, false);
    let mut budget = 0;
    for entries in [[required, hot, cold], [cold, required, hot], [hot, cold, hot]] {
        assert_eq!(hinted_position(entries.into_iter(), &mut budget), 0);
    }
    // 2026-12-15: even with interleaved promotions, every worker owes a
    // FIFO turn. No more than one initial bypass per available worker.
    let mut turns = [0; MOST_THREADS];
    for turn in &mut turns {
        assert_eq!(hinted_position([cold, hot].into_iter(), turn), 1);
    }
    for turn in &mut turns {
        assert_eq!(hinted_position([cold, hot].into_iter(), turn), 0);
    }
    let far = [cold, cold, cold, cold, cold, cold, hot];
    assert_eq!(hinted_position(far.into_iter(), &mut budget), 0);
    for expected in [2, 0, 0, 0, 2] {
        assert_eq!(hinted_position([cold, cold, hot].into_iter(), &mut budget), expected);
    }
}

fn start() {
    let n = threads();
    // (`CMAC_THIN_HITCH_MS`, a measurement: the names its lines say, 2026-12-18.)
    if crate::thinhitch::on() {
        crate::thinhitch::names(call_names());
    }
    // (`CMAC_CONTAINER_INDEX`: its index made ahead of play, 2026-12-18.)
    crate::pipeline::container_index_early();
    // Rev 9, 2026-12-16: decide before starting any worker. Only one
    // scheduler can select work, even if the earlier profile is inherited.
    let required_first = demand::start();
    let by_size = largest_first();
    // Rev 8, 2026-12-15: never combine this pick with predictive ordering,
    // a forced worker layout, or the smaller default worker profile.
    // 2026-12-22: with the demand order, vodka v0.9.0's rule instead.
    let early_large = early::start(n);
    let early_demand = demand::start_early(by_size);
    // Vodka 360e65a (skuza-oss/vodka, GPL-3.0-or-later), its adaptation of
    // recompdev/tequila's scheduling (2026-12-11): the threads translating
    // the title's lists are frame work, so they run above normal and are not
    // throttled when the window loses focus.
    // 2026-12-15: exclude EcoQoS changes from the demand comparison.
    let mode = priority_mode();
    let fast_cores = thin_cores_fast(std::env::var("CMAC_THIN_CORES").ok().as_deref());
    for i in 0..n {
        let worker = move || {
            TRANSLATOR.set(true);
            SHARD.set(i.min(MOST_THREADS - 1));
            // (Counted from here, not from the start of the thread: 2026-12-22.)
            let _live = send::Counted::new(&send::LIVE_WORKERS);
            if fast_cores {
                crate::host::frame_thread();
            }
            let power_ok = mode == Policy::Normal || crate::host::disable_thread_power_throttling();
            if !power_ok {
                tracing::warn!(worker = i, "translator power request failed");
            }
            if mode != Policy::Normal {
                let _ = set_priority(mode == Policy::Above);
            }
            // 2026-12-22: known to those who may raise it ([`boost`]).
            let donor = boost::donates().then(|| boost::Worker::register(SHARD.get()));
            // 2026-12-15: a single worker cannot keep bypassing the oldest job.
            let mut cooldown = 0;
            // 2026-12-22, both off unless asked for ([`reserve`], [`spin`]).
            let limited = required_first && reserve::Reserve::ours().on();
            let spin_most = spin::spin_us();
            let mut spinner = spin::Spin::new(spin_most);
            // The last recording was left open: the title has more to come.
            let mut expecting = false;
            loop {
                // Raised, but without a place among those while it sleeps.
                let mut asleep_raised = false;
                // 2026-12-22: at work from the pick on, under the same lock.
                let (recording, mut active, more) = {
                    let mut ready = held(&READY);
                    let mut settled = false;
                    loop {
                        let (mut capped, mut timed, mut more) = (false, false, false);
                        // 2026-12-15: under READY, read counters only. A
                        // submitting caller still promotes and steals normally.
                        let picked = if limited {
                            let idle = IDLE.load(Relaxed) as usize;
                            let ours = reserve::Reserve::ours();
                            let look = reserve::look(&mut ready, idle, ours, early::submitting(), by_size);
                            (capped, timed, more) = (look.capped, look.timed, look.more);
                            look.taken
                        } else if required_first {
                            demand::pick(&mut ready, early::submitting(), by_size)
                        } else if early_large {
                            ready.pick(early::submitting)
                        } else {
                            take_ready(&mut ready.queue, &mut cooldown)
                        };
                        if let Some(r) = picked {
                            break (r, send::Counted::new(&send::ACTIVE_WORKERS), more);
                        }
                        // 2026-12-22: only one about to sleep does this, and it
                        // looks at the queue once more behind it.
                        if !settled && let Some(donor) = donor.as_ref().filter(|d| d.raised()) {
                            drop(ready);
                            asleep_raised = donor.sleeps();
                            settled = true;
                            ready = held(&READY);
                            continue;
                        }
                        // Once per recording.
                        if std::mem::take(&mut expecting) && !capped {
                            let raised = donor.as_ref().is_some_and(boost::Worker::raised);
                            let (again, spun) = spin::between_recordings(&READY, ready, &mut spinner, spin_most, raised);
                            ready = again;
                            if spun {
                                continue;
                            }
                        }
                        // 2026-12-15: count only sleepers on the translator queue.
                        // 2026-12-16: count sleepers under READY for the
                        // batch wake, just as for adaptive caller steals.
                        let count_idle =
                            required_first || spin_most != 0 || crate::rev4::adaptive() || crate::rev5::order();
                        if count_idle { IDLE.fetch_add(1, Relaxed); }
                        ready = if timed {
                            // (What keeps it away can end with nothing told.)
                            WORK.wait_timeout(ready, std::time::Duration::from_millis(20))
                                .unwrap_or_else(|e| e.into_inner()).0
                        } else {
                            WORK.wait(ready).unwrap_or_else(|e| e.into_inner())
                        };
                        if count_idle { IDLE.fetch_sub(1, Relaxed); }
                    }
                };
                // 2026-12-16: finish or swap with one actual queued
                // demand. No rescan, spinning or recursive translation.
                if more {
                    WORK.notify_one();
                }
                if asleep_raised && let Some(donor) = &donor {
                    donor.woken();
                }
                let mut next = Some(recording);
                while let Some(recording) = next {
                    if let Some(donor) = &donor {
                        donor.takes(&recording);
                    }
                    next = recording.translate_guarded(mode == Policy::Demand, Metric::WorkerUs, Some(&mut active));
                    expecting = spin_most != 0 && next.is_none() && !recording.done()
                        && !recording.abandoned.load(Acquire);
                }
            }
        };
        // A pipeline a draw waits for can be made on this thread (`make_here`): translation and the
        // driver's compile on its stack, which overflowed the 2 MiB default (vodka pull request #905,
        // bc3e152 by rinsrevenge, its issue #481; 8 MiB unless `CMAC_WORKER_STACK_MB`, 2026-12-12).
        let mut thread = std::thread::Builder::new().name(format!("cmac-list-{i}"));
        if let Some(stack) = crate::pipeline::worker_stack_size() {
            thread = thread.stack_size(stack);
        }
        if let Err(e) = thread.spawn(worker) {
            tracing::warn!(error = %e, "deferred lists: a thread less to translate them");
        }
    }
    tracing::info!(
        threads = n,
        priority = ?mode,
        largest_first = by_size,
        early_large = early_large || early_demand,
        required_first,
        cap_16t = cap_16t(),
        background_max = reserve::background_max(),
        background_phase = reserve::background_phase_requested(),
        adaptive_shed = reserve::adaptive_shed().is_some(),
        spin_us = spin::spin_us(),
        // 2026-12-15: confirm effective controls in the play log.
        adaptive_submit = crate::rev4::adaptive(),
        // 2026-12-15: identify isolated ordering, shadow and active worker trials.
        adaptive_order = crate::rev4::adaptive() || crate::rev5::order(),
        predict_last = crate::rev5::predict(),
        priority_hint = crate::rev5::priority(),
        inline_groups = crate::rev5::packets(),
        // 2026-12-15: distinguish the recording and sampler experiments in logs.
        recording_cache = crate::rev5::recording(),
        sampler_lookup = crate::rev5::samplers(),
        wake_early = crate::rev4::wake_early(),
        // 2026-12-22: vodka v0.9.0's rules for the submitting thread, or ours
        // of 2026-12-20 (`CMAC_THIN_SCHEDULER=cmac`: all six false).
        scheduler = ?send::rules(),
        donate = boost::donates(),
        priority_hold = boost::donates() && boost::holds(),
        tail_boost = boost::tail().is_some(),
        first_gap = send::first_gap(),
        steal_smallest = send::steal_smallest(),
        prefix_flush = send::prefix_flush(),
        scoped_rt = crate::rev4::scoped_rt(),
        work_trace = rev3::timing(),
        cores = if fast_cores { "fast" } else { "all" },
        "deferred lists: list calls are written down and translated by threads of ours (CMAC_DEFER_LISTS=1, or auto: as tried)"
    );
}

/// The front of a title list whose calls are written down.
fn front<'a>(this: This) -> &'a mut Front {
    // SAFETY: the title passes one of our lists; a list is recorded by one
    // thread at a time.
    unsafe { &mut (*this.cast_mut().cast::<List>()).thin }
}

/// Whether `this` is a title list whose calls are written down.
pub(crate) fn is_front(this: This) -> bool {
    if this.is_null() {
        return false;
    }
    // SAFETY: an object whose first field is its function table.
    let table = unsafe { this.cast::<*const ()>().read() };
    table == super::THIN_FUNCTIONS.0.as_ptr().cast() || table == super::NEWER_THIN_FUNCTIONS.0.as_ptr().cast()
}

/// The list of ours to use for `this` now, for a call made outside the
/// stream (a method not written down, an upscaler's or a ray tracing
/// build's recording): what was handed over before is translated first, so
/// the call takes its place in order. `this` itself if it is not a title
/// list written down; null if it has no recording.
pub(crate) fn for_external(this: This) -> This {
    if !is_front(this) {
        return this;
    }
    let front = front(this);
    if front.deferred_rr {
        // (As in LMB: the call lands before the evaluate that still waits.)
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!("Beer RR: a call outside the written-down stream followed a deferred evaluate in its list; it is recorded before it (said once)");
        }
    }
    front.hand_over();
    let Some(recording) = front.recording.clone() else {
        return std::ptr::null();
    };
    // 2026-12-22: what is recorded outside the stream may leave the list of ours in a
    // state of its own, or key what it records by that list ([`carriers`]).
    recording.carry.alone();
    recording.wait(false);
    recording.back()
}

/// Beer RR: keeps an evaluate, and all the title records after it in the
/// list, back until the list's submission has translated the lists before it:
/// they hold the passes whose surfaces the evaluate reads. `run` is given the
/// list of ours to record on; `resources` are kept alive until then. False,
/// and nothing kept, for a list that is not open or not written down: the
/// caller records at once. (larp-more-better v0.8.1, 82a3657,
/// GPL-3.0-or-later, `list/thin.rs`; 2026-12-22.)
#[allow(dead_code)]
pub(crate) fn defer_rr_evaluate(this: This, resources: &[This], run: impl FnOnce(This) + Send + 'static) -> bool {
    is_front(this) && defer_rr_on_front(front(this), resources, Box::new(run))
}

fn defer_rr_on_front(front: &mut Front, resources: &[This], run: RrEvaluate) -> bool {
    if front.closed {
        return false;
    }
    let Some(recording) = front.recording.clone() else { return false };
    recording.carry.alone();
    front.hand_over();
    front.deferred_rr = true;
    for &resource in resources {
        front.retain(resource);
    }
    held(&recording.evaluates).push_back(run);
    front.put(RR_EVALUATE, &[]);
    true
}

fn release_rr_tail(front: &mut Front) {
    front.deferred_rr = false;
    front.hand_over();
}

fn publish_surfaces(recording: &Recording, sequence: u64) {
    if recording.surface_producer.load(Acquire)
        && let (Some(key), Some(captures)) = (recording.surfaces, recording.captures.as_ref())
    {
        surfaces::publish(key.submitted(sequence), captures);
    }
}

fn finish_rr_prefix(slots: &[Option<Arc<Recording>>], sequence: u64) {
    for producer in slots.iter().flatten() {
        producer.wait(true);
        producer.wait_group();
        publish_surfaces(producer, sequence);
    }
}

fn overlay_rr_prefix_layouts(back: This, layouts: &mut surfaces::PrefixLayouts) {
    for host in super::host_lists_of(back) {
        host.raw_surface_prefix_layouts(layouts);
    }
}

/// Runs the evaluates a submission's fronts kept back, each after the lists
/// before it: `tails` has each one's place in `slots` and its title list. How
/// many of the slots have been put under the submission's frame.
fn run_rr_tails(
    tails: Vec<(usize, This)>,
    slots: &[Option<Arc<Recording>>],
    out: &[This],
    graphics: bool,
    sequence: u64,
) -> usize {
    let mut published = 0;
    for (index, title_list) in tails {
        if graphics {
            finish_rr_prefix(&slots[published..index], sequence);
            if let Some(recording) = &slots[index]
                && let Some(key) = recording.surfaces
            {
                let key = key.submitted(sequence);
                let mut layouts = surfaces::prefix_views(key);
                if !layouts.is_empty() {
                    for (slot, &list) in slots[..index].iter().zip(out) {
                        let back = slot.as_ref().map_or(list, |recording| recording.back());
                        overlay_rr_prefix_layouts(back, &mut layouts);
                    }
                }
                let _ = recording.rr_prefix.set((key, Arc::new(layouts)));
            }
        }
        release_rr_tail(front(title_list));
        if graphics {
            finish_rr_prefix(&slots[index..=index], sequence);
        }
        published = index + 1;
    }
    published
}

/// The list a submission of `this` will name in its place ([`submitted`]):
/// the list of ours of its recording so far (no wait), else `this`.
pub(crate) fn submitted_as(this: This) -> This {
    if !is_front(this) {
        return this;
    }
    match &front(this).recording {
        Some(recording) => recording.back(),
        None => this,
    }
}

// 2026-12-15: extend the promoted prefix in batch order. Reverse scans
// regressed at 64+ queued lists. Consecutive hits now cost one comparison
// each. A displaced Arc reuses its slot and unrelated entries stay ordered.
fn promote_ready(ready: &mut VecDeque<Arc<Recording>>, pending: &[Arc<Recording>], idle: bool) -> Option<Arc<Recording>> {
    let moved = promote(ready, pending);
    // 2026-12-15: leave the expensive head for an idle translator. Take a short
    // job on the submitting thread. If nobody wakes, normal stealing still drains
    // this same batch. Never move an unrelated job into the caller's slot.
    if idle && moved > 1 {
        WORK.notify_one();
        ready.remove(moved - 1)
    } else if moved > 0 {
        ready.pop_front()
    } else {
        None
    }
}

/// Puts the queued recordings of a submission first, in its order of work:
/// how many there were.
fn promote(ready: &mut VecDeque<Arc<Recording>>, pending: &[Arc<Recording>]) -> usize {
    if pending.len() >= BURST_PROMOTE { promote_burst(ready, pending) } else { promote_scan(ready, pending) }
}

/// From this many lists in a submission the promotion is one pass over
/// [`READY`] ([`promote_burst`]) instead of a search per list.
const BURST_PROMOTE: usize = 16;

/// [`promote_ready`]'s order in one pass: each queued, unfinished recording
/// of the batch is ranked by its first place in `pending`, the hits go to
/// the front in that order and every other entry keeps its order behind
/// them. The same result as [`promote_scan`], without its search of the
/// queue for every list of a large batch. From vodka 0.8.1 (skuza-oss/vodka,
/// GPL-3.0-or-later), f226c2b (#2737, burst promotion).
fn promote_burst(ready: &mut VecDeque<Arc<Recording>>, pending: &[Arc<Recording>]) -> usize {
    let mut ranks = crate::host::FastMap::default();
    ranks.reserve(pending.len());
    for (rank, rec) in pending.iter().enumerate() {
        ranks.entry(Arc::as_ptr(rec) as usize).or_insert(rank);
    }
    let mut slots: Vec<Option<Arc<Recording>>> = vec![None; pending.len()];
    let mut rest = VecDeque::with_capacity(ready.len());
    for rec in ready.drain(..) {
        match ranks.get(&(Arc::as_ptr(&rec) as usize)) {
            Some(&rank) if !rec.done() && slots[rank].is_none() => slots[rank] = Some(rec),
            _ => rest.push_back(rec),
        }
    }
    ready.extend(slots.into_iter().flatten());
    let moved = ready.len();
    ready.append(&mut rest);
    moved
}

/// [`promote_ready`]'s order for a small batch: a search per list.
fn promote_scan(ready: &mut VecDeque<Arc<Recording>>, pending: &[Arc<Recording>]) -> usize {
    let mut moved = 0;
    for rec in pending {
        if moved == ready.len() {
            break;
        }
        if rec.done() {
            continue;
        }
        let Some(pos) = ready.iter().skip(moved).position(|r| Arc::ptr_eq(r, rec)) else { continue };
        if pos != 0 {
            let item = ready.remove(moved + pos).expect("position inside READY");
            ready.insert(moved, item);
        }
        moved += 1;
    }
    moved
}

/// vodka 0.8.1 (f226c2b, #2737): the one-pass promotion orders the queue as
/// the search per list does, duplicates and finished lists included.
#[test]
fn burst_promotion_matches_the_scan() {
    let mut seed = 17usize;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed >> 12
    };
    for n in [0, 1, 15, 16, 17, 64] {
        let jobs: Vec<_> = (0..70)
            .map(|i| {
                let r = Arc::new(Recording::new(if i % 5 == 0 { 2 } else { 0 }));
                if i % 7 == 0 {
                    r.done.store(true, Release);
                }
                r
            })
            .collect();
        let pending: Vec<_> = (0..n).map(|_| jobs[random() % 60].clone()).collect();
        let mut queued = VecDeque::from(jobs[8..].to_vec());
        queued.rotate_left(random() % 60);
        let (mut a, mut b) = (queued.clone(), queued);
        assert_eq!(promote_burst(&mut a, &pending), promote_scan(&mut b, &pending));
        assert!(a.iter().map(Arc::as_ptr).eq(b.iter().map(Arc::as_ptr)));
    }
}

// 2026-12-15: equal-sized chunks, unequal observed costs, no unrelated work stolen.
#[test]
fn predicted_work_respects_slots_and_still_makes_progress() {
    assert_eq!(smoothed_cost(0, 0), 1);
    assert_eq!(smoothed_cost(0, u64::MAX), 128);
    assert_eq!(smoothed_cost(8, 24), 12);
    let list = |kind, count, us| {
        let rec = Arc::new(Recording::new(kind));
        rec.handed.store(count, Release);
        rec.chunk_cost_us.store(us, Relaxed);
        rec
    };
    let slots = [list(0, 4, 1), list(1, 2, 20), list(2, 4, 1)];
    let mut pending = slots.clone();
    order_pending(&mut pending, true, true);
    assert_eq!(pending.each_ref().map(|r| r.kind), [1, 0, 2]);
    assert_eq!(slots.each_ref().map(|r| r.kind), [0, 1, 2]);
    let mut ready = VecDeque::from([list(9, 8, 1), slots[0].clone(), slots[1].clone(), slots[2].clone()]);
    for expected in [2, 0, 1] {
        assert_eq!(promote_ready(&mut ready, &pending, true).unwrap().kind, expected);
    }
    assert!(promote_ready(&mut ready, &pending, true).is_none());
    assert_eq!(ready[0].kind, 9);
}

/// The lists of ours for the title lists of a submission, in order, each
/// translated to its end (lists not written down as they are).
///
/// Batch-aware submission drain (VODKA Wave 8): closes and marks every front
/// list in the batch upfront, promotes still-queued recordings of this
/// blocking submission to the front of [`READY`] ahead of next-frame lists,
/// and lets the submitting thread steal & translate any queued recording in
/// the batch before ever sleeping on a condvar.
///
/// `graphics`: the submission is the direct queue's. Beer RR (`crate::rrraw`)
/// takes the water and glass surfaces of such lists for the frame.
#[cfg(test)]
pub(crate) fn submitted(lists: &[This], graphics: bool) -> Vec<This> {
    submitted_prefix(lists, graphics, None)
}

/// [`submitted`]; `send` is given the lists before the first one cut at a wait
/// for a memory value as soon as they are translated and that wait is known:
/// once at most, never none of them, and what it is given are the first of
/// what comes back. From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later,
/// efb4938), 2026-12-22; its parts are in [`send`].
#[cfg(test)]
pub(crate) fn submitted_prefix(lists: &[This], graphics: bool, send: Option<&mut dyn FnMut(&[This])>) -> Vec<This> {
    submitted_held(lists, graphics, send).0
}

/// [`submitted_prefix`], and the submission's hold on its recordings, to keep until
/// the queue has taken their lists of ours ([`Placing`], 2026-12-22).
pub(crate) fn submitted_held(
    lists: &[This],
    graphics: bool,
    send: Option<&mut dyn FnMut(&[This])>,
) -> (Vec<This>, Placing) {
    let mut batch = close_batch(lists, true, graphics);
    let out = finish(&mut batch, send, true);
    (out, Placing(batch))
}

/// [`submitted`] in two halves, for a submission another thread waits for
/// (`CMAC_SUBMIT_AHEAD_TRANSLATE`, `crate::queue`): the title's lists are closed
/// and their recordings taken, and the title may reset or release the lists at
/// once. None, with nothing touched, if one of them is recorded directly (its
/// host side can only be taken now) or if there is no translator to wait for.
/// From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later, efb4938; f20dbcb),
/// 2026-12-22.
pub(crate) fn defer(lists: &[This], graphics: bool) -> Option<Box<dyn crate::queue::Translation>> {
    if send::LIVE_WORKERS.load(Acquire) == 0 || !deferrable(lists) {
        return None;
    }
    Some(Box::new(close_batch(lists, false, graphics)))
}

fn deferrable(lists: &[This]) -> bool {
    !lists.is_empty() && lists.iter().all(|&l| l.is_null() || is_front(l))
}

/// The recordings of one submission in its order, closed and owned: what is
/// left to do needs nothing of the title's lists. The lists of ours that
/// [`finish`] names live as long as this does.
struct Batch {
    out: Vec<This>,
    slots: Vec<Option<Arc<Recording>>>,
    pending: Vec<Arc<Recording>>,
    submitting: Option<early::Submission>,
    /// Whoever closed it goes on to wait for it.
    urgent: bool,
    /// The title's lists in it, and when their closing began.
    lists: usize,
    began: std::time::Instant,
    /// Beer RR (merged 2026-12-22): whether the submission is the direct queue's, the frame its
    /// surfaces are for, and how many of the slots [`run_rr_tails`] has published already.
    graphics: bool,
    sequence: u64,
    published: usize,
    /// 2026-12-22: which of its recordings share lists ([`carriers`]).
    placed: carriers::Placed,
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.placed.release(&self.slots);
    }
}

// SAFETY: `out` alone is not Send by itself. It holds null or lists of ours that
// `slots` keep alive, and in a batch that changes threads ([`deferrable`]) no
// list of the title's. One thread has the batch at a time.
unsafe impl Send for Batch {}

impl crate::queue::Translation for Batch {
    fn finish(&mut self, send: Option<&mut dyn FnMut(&[This])>) -> Vec<This> {
        finish(self, send, false)
    }
}

/// Closes the title's `lists`. `urgent`: the caller goes on to wait for them
/// now, so their translation goes ahead of all other from here on; else
/// [`finish`] says so, once the batch is the next to be sent. `graphics` as in
/// [`submitted`].
fn close_batch(lists: &[This], urgent: bool, graphics: bool) -> Batch {
    // Rev 8, 2026-12-15: suspend speculative starts before close publishes
    // work. Nested and concurrent submissions release their own guard.
    let mut submitting = if urgent { early::enter() } else { None };
    let trial = demand::enabled();
    let began = std::time::Instant::now();
    let mut out = Vec::with_capacity(lists.len());
    let mut slots: Vec<Option<Arc<Recording>>> = Vec::with_capacity(lists.len());
    let mut pending: Vec<Arc<Recording>> = Vec::new();
    let mut rr_tails = Vec::new();
    // Rev 9, 2026-12-16: vodka v0.7.5 list/thin.rs submitted. Point
    // workers at the full unfinished batch before closing the first list.
    // Only the submitting thread accesses the fronts, as in the loop below.
    if trial && urgent {
        for &l in lists {
            if is_front(l) && let Some(r) = &front(l).recording && !r.done() {
                submitting.get_or_insert_with(early::begin);
                r.required.store(true, Release);
            }
        }
        // 2026-12-22: under a limit those of them that are queued stood behind
        // it, with translators asleep ([`reserve`]; off).
        if submitting.is_some() && reserve::Reserve::ours().constrained() {
            reserve::wake_takers();
        }
    }
    for &l in lists {
        if !is_front(l) {
            out.push(l);
            slots.push(None);
            continue;
        }
        let front = front(l);
        front.close();
        front.submitted = true;
        if front.deferred_rr {
            rr_tails.push((slots.len(), l));
        }
        if let Some(recording) = front.recording.clone() {
            if !recording.done() {
                // 2026-12-15: also signal an already-running translator.
                if urgent {
                    recording.required.store(true, Release);
                }
                pending.push(recording.clone());
            }
            out.push(std::ptr::null());
            slots.push(Some(recording));
        }
    }
    // 2026-12-22: its order is known from here, so which of its recordings share lists. Ahead
    // of the evaluates, which wait for the lists before them: a list with one shares with none.
    let placed = carriers::place(&slots);
    // Beer RR's kept evaluates (merged 2026-12-22): here, where the title's lists are still the
    // caller's, each after the lists before it. A list with one is closed and handed over only by
    // this: left out, its recording never ends and [`finish`] waits for it for ever.
    let sequence = crate::queue::presented() + 1;
    let published = if rr_tails.is_empty() { 0 } else { run_rr_tails(rr_tails, &slots, &out, graphics, sequence) };
    Batch { out, slots, pending, submitting, urgent, lists: lists.len(), began, graphics, sequence, published, placed }
}

/// Waits until the whole batch is translated: the lists of ours, in the order
/// of the submission; `send` as in [`submitted_prefix`]. `steal`: this thread
/// may translate queued lists itself, which needs a stack a pipeline can be made
/// on (`crate::pipeline::worker_stack_size`).
fn finish(batch: &mut Batch, mut send: Option<&mut dyn FnMut(&[This])>, steal: bool) -> Vec<This> {
    let trial = demand::enabled();
    // The hitch line's wait for translators (`CMAC_HITCH_MS`; vodka
    // 360e65a, 2026-12-11).
    let thin_t0 = if batch.urgent { batch.began } else { std::time::Instant::now() };
    let mut submitting = batch.submitting.take();
    let mut out = std::mem::take(&mut batch.out);
    let mut pending = std::mem::take(&mut batch.pending);
    let slots = &batch.slots;
    let placed = &mut batch.placed;
    let count = batch.lists;
    let (graphics, sequence, published) = (batch.graphics, batch.sequence, batch.published);
    if !batch.urgent {
        // It is the next to be sent from here on: what [`close_batch`] left out.
        submitting = early::enter();
        for r in pending.iter().filter(|r| !r.done()) {
            if trial {
                submitting.get_or_insert_with(early::begin);
            }
            r.required.store(true, Release);
        }
        if submitting.is_some() && reserve::Reserve::ours().constrained() {
            reserve::wake_takers();
        }
    }
    // 2026-12-15: sample the same pending set before any list is promoted.
    // Neither shadow scoring nor worker hints ever reorder the output slots.
    let mut batch = None;
    // `CMAC_THIN_HITCH_MS` (a measurement, `crate::thinhitch`; none unless
    // set): what this wait is made of (2026-12-18).
    let mut hitch = (!pending.is_empty() && crate::thinhitch::on()).then(|| {
        let (at_us, watched) = crate::thinhitch::submission_begins();
        let s = crate::thinhitch::Submission {
            at_us,
            lists: count as u32,
            pending: pending.len() as u32,
            ..Default::default()
        };
        (s, watched)
    });
    let mut prefix = send::Prefix::default();
    // The lists sent early, when, and how long the sending took.
    let mut sent_early: Option<(usize, std::time::Instant)> = None;
    let mut send_us = 0;
    if !pending.is_empty() || placed.waiting() {
        batch = finisher::Batch::begin();
        if let Some(sample) = &mut batch
            && (crate::rev5::predict() || crate::rev5::trace())
        {
            for r in &pending {
                let count = r.handed.load(Acquire).saturating_sub(r.translated.load(Acquire));
                sample.consider(&r.watch, count);
            }
        }
        // Promote every queued recording in this blocking submission to the
        // front of `READY` (preserving batch order) and immediately claim one
        // for this thread if available.
        // 2026-12-15: sample changing work sizes before taking the shared lock.
        let adaptive = crate::rev4::adaptive() || crate::rev5::order();
        order_pending(&mut pending, largest_first(), adaptive);
        // 2026-12-22: those that have one of them already go up at once, also
        // in the middle of a chunk ([`boost`]).
        let donates = boost::donates();
        if donates {
            pending.iter().for_each(|r| boost::raise_owner(r, false));
        }
        // 2026-12-22: the translators pick first (vodka v0.9.0). The adaptive
        // trial keeps the turn it gives this thread.
        // With `CMAC_THIN_SCHEDULER=cmac` test build 2's rule to the letter:
        // the first queued list at once (the branch below it had already),
        // then the smallest queued one whatever the translators do.
        let ours = steal && !send::vodka();
        let smallest = !ours && (!steal || send::steal_smallest() && !adaptive);
        let (first_claimed, wake) = {
            let began = rev3::start();
            let mut ready = held(&READY);
            let (first, promoted) = if smallest {
                (None, promote(&mut ready.queue, &pending) != 0)
            } else {
                let first = promote_ready(&mut ready.queue, &pending, adaptive && IDLE.load(Relaxed) != 0);
                let promoted = first.is_some();
                (first, promoted)
            };
            // 2026-12-16: count only demanded work left after our steal.
            // Wake at most that many sleepers, after releasing the queue.
            let limit = reserve::Reserve::ours();
            let wake = if trial && promoted && limit.constrained() {
                let n = reserve::takers_now(&ready, limit);
                ready.demand.wakes += n as u64;
                n
            } else if trial && promoted {
                let n = ready.queue.iter().take(IDLE.load(Relaxed) as usize)
                    .take_while(|r| r.required.load(Acquire)).count();
                ready.demand.wakes += n as u64;
                n
            } else {
                0
            };
            drop(ready);
            rev3::elapsed(Metric::LockUs, began);
            (first, wake)
        };
        for _ in 0..wake {
            WORK.notify_one();
        }
        let first_claimed = first_claimed.or_else(|| if steal { placed.few_words(&pending) } else { None });
        if let Some(rec) = first_claimed {
            let since = hitch.is_some().then(std::time::Instant::now);
            rec.run_guarded();
            if let (Some((s, _)), Some(since)) = (&mut hitch, since) {
                s.inline_us += since.elapsed().as_micros() as u64;
                s.inline_lists += 1;
            }
        }
        // Drain all remaining incomplete recordings: prefer stealing any
        // queued item in this batch over sleeping on an in-flight item.
        // Rev 9, 2026-12-16: once all are running they cannot yield while
        // required. Retry the claim scan on timeout as a fallback.
        let mut check_ready = steal;
        loop {
            // 2026-12-15: actual close time, independent of retirement order.
            pending.retain(|r| {
                if !r.done() {
                    return true;
                }
                if let Some(sample) = &mut batch {
                    sample.completed(&r.watch, r.handed.load(Relaxed));
                }
                false
            });
            placed.settle(slots);
            if pending.is_empty() && !placed.waiting() {
                break;
            }
            // 2026-12-22: only the group before a real memory wait does not
            // depend on the lists still being translated. Any other gap could
            // hide a setup sync, a read-back or a preparation (vodka v0.9.0).
            // (Not while a recording of the submission is another one's to finish: sending
            // takes the queue's order, which that one needs to have its lists taken.)
            if send.is_some() && !placed.waiting() && prefix.advance_placed(slots, placed, &mut out, true) {
                let flush = send.take().expect("checked above");
                if prefix.written != 0 {
                    placed.seal_all(slots, prefix.next);
                    let start = std::time::Instant::now();
                    flush(&out[..prefix.written]);
                    let sent = std::time::Instant::now();
                    send_us = (sent - start).as_micros() as u64;
                    sent_early = Some((prefix.written, sent));
                }
            }
            let claimed = if check_ready {
                let began = rev3::start();
                let mut ready = held(&READY);
                // Again after a list is done, while translators still wake;
                // with nothing queued only after a wait that timed out.
                check_ready = !trial || smallest && !ready.queue.is_empty();
                let found = if ours {
                    send::claim_smallest_queued(&mut ready.queue, &pending)
                } else {
                    send::claim_pending(
                        &mut ready.queue,
                        &pending,
                        smallest,
                        send::ACTIVE_WORKERS.load(Acquire),
                        send::LIVE_WORKERS.load(Acquire),
                    )
                };
                drop(ready);
                rev3::elapsed(Metric::LockUs, began);
                found
            } else {
                None
            };
            if let Some(rec) = claimed {
                check_ready = true;
                let since = hitch.is_some().then(std::time::Instant::now);
                rec.run_guarded();
                if let (Some((s, _)), Some(since)) = (&mut hitch, since) {
                    s.inline_us += since.elapsed().as_micros() as u64;
                    s.inline_lists += 1;
                }
                continue;
            }
            if placed.seal_one() {
                continue;
            }
            if pending.is_empty() {
                placed.wait_for_others(slots);
                continue;
            }
            // All remaining recordings are actively running on `cmac-list-*`
            // threads, or about to be taken by one. 2026-12-22: sleep on the
            // first gap again. The largest (2026-12-20, vodka 0.8.1's 823ce57)
            // kept a submission from the queue for longer; vodka took it back
            // in cfa5027.
            if donates {
                pending.iter().for_each(|r| boost::raise_owner(r, false));
            }
            let can_send = send.is_some() && !placed.stands_at_done(slots, prefix.next);
            let (target, gap) = send::sleep_target(slots, prefix.next, can_send, &pending, send::first_gap());
            // (A list in its last chunk: its end may be nearer than a wake; off
            // unless `CMAC_THIN_SPIN_US`.)
            if spin::spin_us() != 0 && target.handed.load(Acquire) <= target.translated.load(Acquire) + 1 {
                spin::before_submission_sleeps(|| target.done() || gap && target.cut.load(Acquire));
            }
            let inner = held(&target.inner);
            if !target.done() && !(gap && target.cut.load(Acquire)) {
                let candidate = boost::tail().map(|tail| (tail, target.owner.load(Acquire)));
                // 2026-12-15: distinguish sleeping from stolen translation.
                // 2026-12-15: attribute the wait to this batch, excluding inline work.
                let sleep = (rev3::timing() || crate::rev5::trace() || crate::rev5::predict())
                    .then(std::time::Instant::now);
                // 2026-12-16: the trial wakes on CLOSE, with the same
                // bounded five-millisecond fallback as vodka v0.7.5.
                let asleep = hitch.is_some().then(std::time::Instant::now);
                let woken = target.wait_for_change(inner, true, if trial { 5 } else { 1 });
                if !woken {
                    check_ready = steal;
                    // 2026-12-22: the same translator for the whole of it.
                    if let Some((tail, token)) = candidate {
                        tail.timed_out(target, token, gap);
                    }
                }
                if let (Some((s, _)), Some(asleep)) = (&mut hitch, asleep) {
                    s.asleep_us += asleep.elapsed().as_micros() as u64;
                    s.sleeps += 1;
                    if !woken {
                        s.timeouts += 1;
                        s.done_at_timeout += u32::from(target.done());
                    }
                }
                if let Some(sleep) = sleep {
                    let us = sleep.elapsed().as_micros() as u64;
                    rev3::add(Metric::SleepUs, us);
                    if let Some(sample) = &mut batch {
                        sample.slept(us);
                    }
                }
            }
        }
    }
    // Beer RR: the surfaces of the lists behind the last evaluate, or of a
    // submission without one, are for a later submission's.
    if graphics {
        for producer in slots[published..].iter().flatten() {
            publish_surfaces(producer, sequence);
        }
    }
    // Rev 8, 2026-12-15: all requested work is complete at this point.
    drop(submitting);
    // 2026-12-15: compact the original output buffer in place. The write
    // cursor never overtakes the read cursor. Preserve direct lists and skip
    // unavailable backs exactly as before, independent of translation order.
    // 2026-12-22: goes on where the group sent early ended.
    placed.seal_all(slots, slots.len());
    prefix.advance_placed(slots, placed, &mut out, false);
    debug_assert_eq!(prefix.next, slots.len());
    out.truncate(prefix.written);
    if let Some((lists, sent)) = sent_early {
        send::sent_early(lists, sent.elapsed());
    }
    // 2026-12-15: CPU handoff only. The queue retains its full dependency checks.
    if let Some(sample) = batch {
        sample.finish();
    }
    // 2026-12-15: re-use the existing timer for submission pressure.
    // 2026-12-22: without the sending of the early group.
    let elapsed = (thin_t0.elapsed().as_micros() as u64).saturating_sub(send_us);
    // 2026-12-16: compare drain pressure without another clock read.
    if trial {
        demand::SUBMISSION_US.fetch_add(elapsed, Relaxed);
    }
    crate::rev4::submission(elapsed);
    crate::host::note_hitch_us(crate::host::HITCH_THIN_WAIT, elapsed);
    if let Some((mut s, watched)) = hitch {
        s.waited_us = elapsed;
        crate::thinhitch::submission_ends(watched, s);
    }
    out
}

/// Before the title rewrites a global block's table (once a frame): while the
/// returned guard lives, each persistent table this thread writes is kept from
/// the draws being translated, from its first write on ([`table_writing`]).
/// The caller lets one rewrite run at a time (the front end's lock): a rewrite
/// takes tables' locks in the order it writes them. (Waiting first for
/// everything handed over to be translated cost the title's threads ~119 ms a
/// frame at a heavy spot.)
pub(crate) fn drain() -> Option<Rewriting> {
    on().then(Rewriting::begin)
}

/// The title's persistent tables: 62 global blocks, two frame halves each. A
/// set of them is a `u128`; more tables would share locks.
const TABLES: usize = 128;

/// Per persistent table, a lock per translating thread (and one for the
/// others), each on its own cache line: a draw being translated reads a table
/// under its thread's ([`reading`]); a rewrite takes them all. With one lock
/// for all tables every draw stayed out of any rewrite: in a trace of a heavy
/// spot, seven or eight of eight translating threads stood at it a quarter of
/// the time a submission waited for them. A draw holds one table's lock at a
/// time and waits for no other, so a rewrite may take them in any order.
#[repr(align(64))]
struct Shard(std::sync::RwLock<()>);
const SHARDS: usize = MOST_THREADS + 1;
static LOCKS: [[Shard; SHARDS]; TABLES] = [const { [const { Shard(std::sync::RwLock::new(())) }; SHARDS] }; TABLES];

/// The locks a table has in use: one for each translating thread and one for
/// the others.
fn lanes() -> usize {
    static LANES: OnceLock<usize> = OnceLock::new();
    *LANES.get_or_init(|| threads().min(MOST_THREADS) + 1)
}

thread_local! {
    /// This thread's lock of each table.
    static SHARD: std::cell::Cell<usize> = const { std::cell::Cell::new(MOST_THREADS) };
    /// A rewrite is under way on this thread (what it hands over then goes to
    /// threads of ours, whatever [`adapt`] says), the tables it has locked,
    /// and their locks.
    static REWRITING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LOCKED: std::cell::Cell<u128> = const { std::cell::Cell::new(0) };
    static HELD: std::cell::RefCell<Vec<std::sync::RwLockWriteGuard<'static, ()>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// A rewrite of a global table under way on this thread (not `Send`: the locks
/// it takes are the thread's).
pub(crate) struct Rewriting {
    _thread: std::marker::PhantomData<*const ()>,
    /// (Goes last, once every lock is let go of; vodka v0.9.0, 2026-12-22.)
    _tail: Option<boost::TailWriter<'static>>,
}

impl Rewriting {
    fn begin() -> Self {
        REWRITING.set(true);
        Rewriting { _thread: std::marker::PhantomData, _tail: boost::tail().map(boost::TailBoost::writer) }
    }
}

impl Drop for Rewriting {
    fn drop(&mut self) {
        REWRITING.set(false);
        LOCKED.set(0);
        HELD.with_borrow_mut(Vec::clear);
        // (`CMAC_THIN_HITCH_MS`, a measurement: how long the rewrite kept its tables, 2026-12-18.)
        if crate::thinhitch::on() {
            crate::thinhitch::rewrite_ended();
        }
        if let Some(previous) = WRITER_WAS.take() {
            writer_priority_set(windows::Win32::System::Threading::THREAD_PRIORITY(previous));
        }
    }
}

thread_local! {
    /// This thread's priority before a rewrite raised it ([`writer_raised`]).
    static WRITER_WAS: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
}

/// `CMAC_THIN_WRITER_PRIORITY` (`1` on, `0` off, read once; 2026-12-18. Since
/// 2026-12-22 on by default where a blocked submission raises translators,
/// [`boost::donates`], as vodka has it with its demand priority):
/// a title thread rewriting a persistent table runs above normal from its
/// first table lock to the rewrite's end, then at what it had. The threads
/// that translate run above normal by default (`CMAC_THIN_PRIORITY`), and
/// every draw of the table stands at the lock the rewriting thread holds:
/// if that thread, at normal priority, loses its processor to them or to
/// anything else, they all wait for it to be scheduled again. From vodka
/// v0.7.7 (skuza-oss/vodka, GPL-3.0-or-later), list/thin.rs `elevate_writer`
/// and `set_rewrite_priority`, which does this whenever its translating
/// threads may be raised. Scheduling only: no call, order or byte differs.
fn writer_priority() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = match std::env::var("CMAC_THIN_WRITER_PRIORITY") {
            Ok(asked) if !asked.trim().is_empty() => matches!(asked.trim(), "1" | "on" | "true"),
            _ => boost::donates(),
        };
        if on {
            tracing::info!("deferred lists: a thread rewriting a persistent table runs above normal meanwhile (CMAC_THIN_WRITER_PRIORITY)");
        }
        on
    })
}

fn writer_priority_set(level: windows::Win32::System::Threading::THREAD_PRIORITY) -> bool {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority};
    // SAFETY: the calling thread's own pseudo handle; nothing escapes the call.
    unsafe { SetThreadPriority(GetCurrentThread(), level) }.is_ok()
}

/// Raises this thread for the rewrite it begins, keeping what it had.
fn writer_raised() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_HIGHEST,
    };
    // 2026-12-22: as high as the translator that may stand at its lock.
    let level = if boost::tail().is_some_and(boost::TailBoost::writer_needs_highest) {
        THREAD_PRIORITY_HIGHEST
    } else {
        THREAD_PRIORITY_ABOVE_NORMAL
    };
    // SAFETY: a query of the calling thread; a failure reads as i32::MAX, above any level.
    let before = unsafe { GetThreadPriority(GetCurrentThread()) };
    if before < level.0 && writer_priority_set(level) {
        WRITER_WAS.set(Some(before));
    }
}

/// Whether this thread is rewriting a global table.
pub(crate) fn rewriting() -> bool {
    REWRITING.get()
}

/// Persistent table `i` is about to be written on this thread: in a rewrite,
/// no draw reads it until the rewrite ends.
pub(crate) fn table_writing(i: u32) {
    if i as usize >= TABLES {
        // Tables past the locks' count share them (more waiting, no lock missed): said once.
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::info!(table = i, locks = TABLES, "deferred lists: a table past the lock count; it shares a lock"));
    }
    let table = i as usize % TABLES;
    if !REWRITING.get() || LOCKED.get() >> table & 1 != 0 {
        return;
    }
    if LOCKED.get() == 0 && writer_priority() {
        writer_raised();
    }
    // (`CMAC_THIN_HITCH_MS`, a measurement: the wait for the locks, 2026-12-18.)
    let timed = crate::thinhitch::on().then(std::time::Instant::now);
    HELD.with_borrow_mut(|held| {
        // (Room first: nothing is allocated with a table half locked.)
        held.reserve(lanes());
        held.extend(LOCKS[table][..lanes()].iter().map(|s| s.0.write().unwrap_or_else(|e| e.into_inner())));
    });
    if let Some(since) = timed {
        crate::thinhitch::rewrite_locked(since);
    }
    LOCKED.set(LOCKED.get() | 1 << table);
}

/// Around a draw's reading of persistent table `i` (`crate::draw`), with
/// calls written down: not while it is rewritten.
pub(crate) fn reading(i: u32) -> Option<std::sync::RwLockReadGuard<'static, ()>> {
    if !on() {
        return None;
    }
    let lane = SHARD.get().min(lanes() - 1);
    // (`CMAC_THIN_HITCH_MS`, a measurement: the wait for the lock, 2026-12-18.)
    if crate::thinhitch::on() {
        let since = std::time::Instant::now();
        let guard = LOCKS[i as usize % TABLES][lane].0.read().unwrap_or_else(|e| e.into_inner());
        crate::thinhitch::table_waited(since);
        return Some(guard);
    }
    Some(LOCKS[i as usize % TABLES][lane].0.read().unwrap_or_else(|e| e.into_inner()))
}

// ---------------------------------------------------------------------------
// The words of a call.

/// An argument as a word.
trait Word: Copy {
    fn word(self) -> u64;
    fn unword(w: u64) -> Self;
    /// Retain any COM object pointer carried by this argument.
    #[inline]
    fn retain(self, _front: &mut Front) {}
}
macro_rules! words {
    ($($t:ty),*) => { $(impl Word for $t {
        #[inline]
        fn word(self) -> u64 { self as u64 }
        #[inline]
        fn unword(w: u64) -> Self { w as $t }
    })* };
}
words!(u8, u32, i32, u64);
impl Word for This {
    #[inline]
    fn word(self) -> u64 {
        self as u64
    }
    #[inline]
    fn unword(w: u64) -> Self {
        w as This
    }
    #[inline]
    fn retain(self, front: &mut Front) {
        front.retain(self);
    }
}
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

/// The methods whose arguments are all plain values: the one the title
/// calls, and the call made of it later.
macro_rules! plain {
    ($($op:ident $name:ident = $was:path, ($($a:ident: $t:ty),*);)*) => {
        #[allow(clippy::upper_case_acronyms, non_camel_case_types)]
        #[repr(u64)]
        enum Plain { $($op),* , END }
        /// Their names, by number (the thin hitch measurement's lines, 2026-12-18).
        const PLAIN_NAMES: &[&str] = &[$(stringify!($op)),*];
        $(extern "system" fn $name(this: This $(, $a: $t)*) {
            // (Speed plan p09-a0, CMAC_AMD_W0_COUNTERS on AMD: the title's copies and resolves say their phase first.)
            if matches!(Plain::$op, Plain::COPY_BUFFER | Plain::COPY_RESOURCE | Plain::COPY_RESOURCE_X | Plain::RESOLVE)
                && crate::amd_speed::twin_frame::census::phase_all()
            {
                in_phase(this);
            }
            let f = front(this);
            $(Word::retain($a, f);)*
            f.put(Plain::$op as u64, &[$(Word::word($a)),*]);
        })*
        /// Whether `op` was one of them; made on `list`.
        #[inline]
        fn run_plain(op: u64, list: This, w: &[u64]) -> bool {
            match op {
                $(n if n == Plain::$op as u64 => {
                    let mut words = w.iter();
                    $(let $a: $t = Word::unword(words.next().copied().unwrap_or(0));)*
                    let _ = words;
                    let _ = $was(list $(, $a)*);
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
    QUAD_MASK quad_mask = state::quad_mask, (mask: u64);
    COMPUTE_CONSTANT compute_constant = state::compute_constant, (slot: u32, value: u32, offset: u32);
    GRAPHICS_CONSTANT graphics_constant = state::graphics_constant, (slot: u32, value: u32, offset: u32);
    COMPUTE_VIEW compute_view = state::compute_view, (slot: u32, address: u64);
    GRAPHICS_VIEW graphics_view = state::graphics_view, (slot: u32, address: u64);
    // 2026-12-15: a recorded bind can prepare an immutable PSO before playback.
    SET_PIPELINE record_pipeline = super::set_pipeline, (pipeline: This);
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
    BEGIN_QUERY begin_query = super::begin_query, (heap: This, kind: u32, index: u32);
    END_QUERY end_query = super::end_query, (heap: This, kind: u32, index: u32);
    RESOLVE_QUERIES resolve_queries = super::resolve_queries, (heap: This, kind: u32, first: u32, count: u32, buffer: This, offset: u64);
    EXECUTE_INDIRECT execute_indirect = super::execute_indirect, (signature: This, max: u32, arguments: This, offset: u64, count: This, count_offset: u64);
    WRITE32 write32 = super::write32, (address: u64, value: u32, flush: u32, flags: u32);
    WRITE64 write64 = super::write64, (address: u64, value: u64, flush: u32, flags: u32);
    WAIT_VALUE wait_value = super::wait_value, (address: u64, comparison: u32, reference: u32, mask: u32, flags: u32);
    WAIT_VALUE64 wait_value64 = super::wait_value64, (address: u64, comparison: u32, reference: u64, flags: u32);
    SYNC_CACHE sync_cache = super::sync_cache, (flags: u32, control: u32, address: u64, size: u64);
    SYNC_WAIT sync_wait = super::sync_wait, (flags: u32, control: u32, address: u64, size: u64);
}

/// 2026-12-15: give the pipeline worker a head start on deferred draws. The
/// bind and stream layout are identical, and a closed front never offers a hint.
extern "system" fn set_pipeline(this: This, pipeline: This) {
    if !pipeline.is_null() && crate::rev5::pso() {
        let f = front(this);
        if !f.closed && f.recording.is_some() {
            f.retain(pipeline);
            crate::pipeline::hint(pipeline);
            f.put(Plain::SET_PIPELINE as u64, &[pipeline as u64]);
            return;
        }
    }
    record_pipeline(this, pipeline);
}

const fn after(n: u64) -> u64 {
    Plain::END as u64 + n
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
const TABLE: u64 = after(17);
const ROOT_VIEW: u64 = after(18);
/// A copy into a hair colour table with the title's bytes in the words after it, read at the
/// title's call (2026-12-21, vodka 2d2073b; there in a box of its own).
const COPY_TEXTURE_SNAPSHOT: u64 = after(19);
/// 2026-12-22. The render phase the title records what follows in: the two words of
/// `crate::cardzones::phase_words`. Written only while lists take timestamps
/// (`CMAC_CARD_PASS_TIMES`, `CMAC_CARD_TIMES`, a profiler's build); makes no call on the list.
const PHASE: u64 = after(20);
/// An evaluate of Beer RR, run on the list of ours ([`defer_rr_evaluate`]; larp-more-better v0.8.1).
/// (21 at the merge of 2026-12-22: its own tree had it at 20, where the phase word above is.)
const RR_EVALUATE: u64 = after(21);
// (UAV clears and discards: vodka records them where the list has them. Not in this line: its
// list table leaves those methods unimplemented, so they are not written down.)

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

/// A render target or depth view's record: as large as `RtvRecord` (the
/// title's view slots are 128 bytes apart).
const RECORD: usize = size_of::<crate::descriptor::RtvRecord>().div_ceil(8);
fn record(handle: u64) -> [u64; RECORD] {
    let mut words = [0u64; RECORD];
    if handle != 0 {
        // SAFETY: a view slot the title passes (larger than a record).
        unsafe {
            std::ptr::copy_nonoverlapping(
                handle as *const u8,
                words.as_mut_ptr().cast(),
                size_of::<crate::descriptor::RtvRecord>(),
            )
        };
    }
    words
}

// ---------------------------------------------------------------------------
// The methods that write their calls down.

extern "system" fn list_close(this: This) -> HRESULT {
    front(this).close();
    S_OK
}
extern "system" fn list_reset(this: This, allocator: This, pipeline: This) -> HRESULT {
    if allocator.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: the title passes one of our lists.
    let kind = unsafe { (*this.cast::<List>()).kind };
    front(this).begin(kind, pipeline);
    S_OK
}
extern "system" fn list_reset_x(this: This, allocator: This, pipeline: This, _flags: u32) -> HRESULT {
    list_reset(this, allocator, pipeline)
}

/// A block handed out by [`allocate_upload`]: ours until the list of ours
/// takes it (its stream's `UPLOAD`).
struct Upload(Vec<u8>, u64, u64);

/// As [`super::allocate_upload`]: the block is made now (the title writes
/// it at once); the list of ours keeps it and its state is told its range
/// in order.
extern "system" fn allocate_upload(this: This, size: u32, alignment: u32) -> *mut u8 {
    let (size, align) = (u64::from(size), (alignment as usize).max(16));
    let Some(len) = usize::try_from(size).ok().and_then(|s| s.checked_add(align)) else {
        return std::ptr::null_mut();
    };
    if this.is_null() || !align.is_power_of_two() {
        return std::ptr::null_mut();
    }
    let f = front(this);
    let mut block = vec![0u8; len];
    let start = block.as_mut_ptr();
    // SAFETY: the offset is below `align`, so `size` bytes fit after it.
    let place = unsafe { start.add(start.align_offset(align)) };
    if f.closed || f.recording.is_none() {
        // Not null: without the deferral a block is handed out whatever the
        // list's state, and the title reads through what it is given.
        f.unrecorded.push(block);
        return place;
    }
    // (Moving the vector keeps its heap block where it is.)
    let upload = Box::new(Upload(block, place as u64, size));
    f.put(UPLOAD, &[Box::into_raw(upload) as u64]);
    place
}

extern "system" fn barrier(this: This, count: u32, barriers: *const Barrier) -> u32 {
    // (Speed plan p09-a0, CMAC_AMD_W0_COUNTERS on AMD: the phase said first. Off: one load.)
    if crate::amd_speed::twin_frame::census::phase_all() {
        in_phase(this);
    }
    if !barriers.is_null() {
        let f = front(this);
        // SAFETY: the title passes `count` barriers.
        let slice = unsafe { std::slice::from_raw_parts(barriers, count as usize) };
        for b in slice {
            f.retain(b.first);
            if b.kind == 1 {
                f.retain(b.second as This);
            }
        }
        f.put_with(BARRIER, &[u64::from(count)], &[bytes_of(barriers, count as usize)]);
    }
    0
}

/// `D3D12_BARRIER_GROUP` as the title builds it (`crate::barriers`): its
/// records' size by kind (global, texture, buffer).
#[repr(C)]
#[derive(Clone, Copy)]
struct Group {
    kind: u32,
    count: u32,
    records: *const u8,
}
const _: () = assert!(size_of::<Group>() == 16);
fn group_record_size(kind: u32) -> Option<usize> {
    match kind {
        0 => Some(16),
        1 => Some(64),
        2 => Some(40),
        _ => None,
    }
}
/// The most groups and records a call has (as `crate::barriers` reads them).
const MOST_GROUPS: u32 = 256;
const MOST_RECORDS: u32 = 1024;

/// The groups and their records copied: `(count, carried)`, then per group
/// its kind and count, then the records. Not carried (a group of a kind
/// unknown, too many): null groups, which `crate::barriers` takes as a full
/// barrier.
extern "system" fn barrier_groups(this: This, count: u32, groups: *const u8) {
    // (Speed plan p09-a0, CMAC_AMD_W0_COUNTERS on AMD: the phase said first. Off: one load.)
    if crate::amd_speed::twin_frame::census::phase_all() {
        in_phase(this);
    }
    let carried = !groups.is_null() && count > 0 && count <= MOST_GROUPS && {
        // SAFETY: the title passes `count` groups.
        let gs = unsafe { std::slice::from_raw_parts(groups.cast::<Group>(), count as usize) };
        gs.iter().all(|g| {
            group_record_size(g.kind).is_some() && (g.count == 0 || (!g.records.is_null() && g.count <= MOST_RECORDS))
        })
    };
    if !carried {
        front(this).put(BARRIER_GROUPS, &[u64::from(count), 0]);
        return;
    }
    // SAFETY: as above.
    let gs = unsafe { std::slice::from_raw_parts(groups.cast::<Group>(), count as usize) };
    // 2026-12-15: Kovak ce270e9, GPL-3.0-or-later. Four inline groups avoid
    // transient allocations while larger packets still fit up to MOST_GROUPS.
    // sc-barriers-06: CMAC_AMD_THIN_REUSE (AMD only) takes the same byte-equal stack packet.
    write_groups(front(this), gs, crate::rev5::packets() || thin_reuse::on());
}

/// 2026-12-15: only the temporary headers change. Copy bytes and pin every
/// resource through the original stream, including when a packet spills.
fn write_groups(f: &mut Front, gs: &[Group], packets: bool) {
    let n = gs.len();
    let head = |g: &Group| u64::from(g.kind) | u64::from(g.count) << 32;
    let mut payload = |g: &Group| {
        let size = group_record_size(g.kind).unwrap_or(0);
        let bytes = bytes_of(g.records, size * g.count as usize);
        // Retain every `ID3D12Resource*` referenced by texture (offset 24, stride 64)
        // or buffer (offset 16, stride 40) barrier records.
        let res_off = match g.kind {
            1 => Some(24usize),
            2 => Some(16usize),
            _ => None,
        };
        if let Some(off) = res_off
            && size >= off + size_of::<usize>()
        {
            for rec in bytes.chunks_exact(size) {
                let raw = usize::from_ne_bytes(rec[off..off + size_of::<usize>()].try_into().unwrap());
                f.retain(raw as This);
            }
        }
        bytes
    };
    if packets && n <= 4 {
        thin_reuse::packet();
        let mut args = [n as u64, 1, 0, 0, 0, 0];
        let mut blobs = [&[][..]; 4];
        for (i, g) in gs.iter().enumerate() {
            args[i + 2] = head(g);
            blobs[i] = payload(g);
        }
        f.put_with(BARRIER_GROUPS, &args[..n + 2], &blobs[..n]);
    } else {
        // 2026-12-15: retain the ordinary allocation path as the control.
        let mut heads = Vec::with_capacity(n);
        let mut blobs = Vec::with_capacity(n);
        for g in gs {
            heads.push(head(g));
            blobs.push(payload(g));
        }
        let mut args = vec![n as u64, 1];
        args.extend_from_slice(&heads);
        f.put_with(BARRIER_GROUPS, &args, &blobs);
    }
}

/// 2026-12-15: Kovak ce270e9, GPL-3.0-or-later. Temporary groups borrow the
/// aligned payload for this call only, on both sides of the inline boundary.
fn with_groups(w: &[u64], n: usize, packets: bool, use_groups: impl FnOnce(&[Group])) {
    const EMPTY: Group = Group { kind: 0, count: 0, records: std::ptr::null() };
    let mut from = 2 + n;
    let decoded = w[2..2 + n].iter().map(|&head| {
        let (kind, count) = (head as u32, (head >> 32) as u32);
        let bytes = group_record_size(kind).unwrap_or(0) * count as usize;
        let records = at(w, from, bytes);
        from += bytes.div_ceil(8);
        Group { kind, count, records }
    });
    if packets && n <= 4 {
        let mut groups = [EMPTY; 4];
        for (place, group) in groups.iter_mut().zip(decoded) {
            *place = group;
        }
        use_groups(&groups[..n]);
    } else {
        let groups: Vec<_> = decoded.collect();
        use_groups(&groups);
    }
}

/// 2026-12-15: verify both sides of the four-group boundary, including the
/// deliberately empty payload. The mock records have null resource fields.
#[test]
fn inline_barrier_packets_match_the_reference_stream_and_records() {
    let records = [[9_u64, 0, 0, 0, 0, 0, 0, 0]; 5];
    let all: [Group; 5] = std::array::from_fn(|i| Group {
        kind: (i % 3) as u32, count: u32::from(i != 3), records: records[i].as_ptr().cast(),
    });
    for n in 1..=all.len() {
        let encode = |packets| {
            let mut f = Front::default();
            f.begin(0, std::ptr::null());
            f.words.clear();
            write_groups(&mut f, &all[..n], packets);
            std::mem::take(&mut f.words)
        };
        let packet = encode(true);
        assert_eq!(packet, encode(false));
        assert_eq!(packet[0] & 0xffff, BARRIER_GROUPS);
        assert_eq!(&packet[1..3], &[n as u64, 1]);
        for packets in [false, true] {
            with_groups(&packet[1..], n, packets, |decoded| {
                assert_eq!(decoded.len(), n);
                for (g, expected) in decoded.iter().zip(&all) {
                    assert_eq!((g.kind, g.count), (expected.kind, expected.count));
                    let size = group_record_size(g.kind).unwrap() * g.count as usize;
                    assert_eq!(bytes_of(g.records, size), bytes_of(expected.records, size));
                }
            });
        }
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
    let f = front(this);
    if count > 0 {
        // SAFETY: the title passes `count` descriptor heap pointers.
        for &heap in unsafe { std::slice::from_raw_parts(items, count as usize) } {
            f.retain(heap);
        }
    }
    f.put_with(HEAPS, &[u64::from(count)], &[bytes_of(items, count as usize)]);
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

/// A table bound: with the layout of the fill this thread made just before
/// (`crate::tablefill::noted`, taken now: it is this thread's).
fn bind_table(this: This, compute: bool, slot: u32, handle: u64) {
    let noted = crate::tablefill::noted(handle);
    let words = [u64::from(compute) | u64::from(noted.is_some()) << 1 | u64::from(slot) << 32, handle, noted.unwrap_or(0)];
    if noted.is_none() {
        front(this).put(TABLE, &words);
        return;
    }
    // (And what the thread found the table to hold, `crate::tabletold`: behind the three words, the
    // count it stands under, the table's size and its lines.)
    crate::tabletold::taken(handle, |told| match told {
        Some(told) => front(this).put_with(
            TABLE,
            &[words[0], words[1], words[2], told.moved, u64::from(told.count)],
            &[crate::tabletold::as_bytes(&told.lines)],
        ),
        None => front(this).put(TABLE, &words),
    });
}
extern "system" fn compute_table(this: This, slot: u32, handle: u64) {
    bind_table(this, true, slot, handle);
}
extern "system" fn graphics_table(this: This, slot: u32, handle: u64) {
    bind_table(this, false, slot, handle);
}

/// A root shader resource or unordered access view: with the size the
/// engine's setter stored on this thread (`crate::rootsize`, taken now).
fn root_view(this: This, compute: bool, uav: bool, slot: u32, address: u64) {
    let size = state::root_size(compute, uav, slot, address);
    front(this).put(ROOT_VIEW, &[u64::from(compute) | u64::from(slot) << 32, address, size]);
}
extern "system" fn compute_srv(this: This, slot: u32, address: u64) {
    root_view(this, true, false, slot, address);
}
extern "system" fn graphics_srv(this: This, slot: u32, address: u64) {
    root_view(this, false, false, slot, address);
}
extern "system" fn compute_uav(this: This, slot: u32, address: u64) {
    root_view(this, true, true, slot, address);
}
extern "system" fn graphics_uav(this: This, slot: u32, address: u64) {
    root_view(this, false, true, slot, address);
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
        &[bytes_of(views, if given { count as usize } else { 0 })],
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
        // of views 128 bytes apart.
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
    // (Speed plan p09-a0, CMAC_AMD_W0_COUNTERS on AMD: the phase said first. Off: one load.)
    if crate::amd_speed::twin_frame::census::phase_all() {
        in_phase(this);
    }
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
    // (Speed plan p09-a0, CMAC_AMD_W0_COUNTERS on AMD: the phase said first. Off: one load.)
    if crate::amd_speed::twin_frame::census::phase_all() {
        in_phase(this);
    }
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
    // (Speed plan p09-a0, CMAC_AMD_W0_COUNTERS on AMD: the phase said first. Off: one load.)
    if crate::amd_speed::twin_frame::census::phase_all() {
        in_phase(this);
    }
    if dst.is_null() || src.is_null() {
        return;
    }
    let f = front(this);
    // SAFETY: checked non-null; the title passes copy locations.
    unsafe {
        f.retain((*dst).resource);
        f.retain((*src).resource);
    }
    let boxed = !source_box.is_null();
    // SAFETY: checked non-null; the title passes copy locations.
    if let Some(taken) = unsafe { super::snapshot_hair_footprint(&*dst, &*src) } {
        f.put_with(
            COPY_TEXTURE_SNAPSHOT,
            &[u64::from(x) | u64::from(y) << 32, u64::from(z) | u64::from(boxed) << 32, taken.len() as u64],
            &[bytes_of(dst, 1), bytes_of(src, 1), bytes_of(source_box, usize::from(boxed)), &taken],
        );
        return;
    }
    f.put_with(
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

// ---------------------------------------------------------------------------
// The calls made of the words.

/// Makes the calls of a stream on `list`: how many, and whether the last
/// one closed it. A recording let go of passes its calls over (all but
/// its reset and close, and the upload blocks it took).
fn translate(list: This, stream: &[u64], recording: &Recording) -> (u64, bool) {
    let (mut i, mut calls, mut closed) = (0, 0, false);
    let abandoned = &recording.abandoned;
    let mut skip = abandoned.load(Acquire);
    // `CMAC_THIN_HITCH_MS` (a measurement, `crate::thinhitch`; none unless
    // set): each call's time by kind, and the chunk's by thread and list
    // (2026-12-18).
    let mut timed = crate::thinhitch::on().then(crate::thinhitch::Chunk::begin);
    while i < stream.len() {
        let (op, len) = (stream[i] & 0xffff, (stream[i] >> 16) as usize);
        let w = &stream[i + 1..(i + 1 + len).min(stream.len())];
        i += 1 + len;
        calls += 1;
        if let Some(timed) = &mut timed {
            timed.op(op);
        }
        if calls % 64 == 0 {
            skip = abandoned.load(Acquire);
        }
        if op == UPLOAD {
            // SAFETY: made by `allocate_upload`, named once.
            let Upload(block, place, size) = *unsafe { Box::from_raw(w[0] as *mut Upload) };
            // SAFETY: a list of ours, which this thread translates.
            let back = unsafe { &mut *list.cast_mut().cast::<List>() };
            back.uploads.lock().unwrap_or_else(|e| e.into_inner()).push(block);
            if back.host.is_some() && !skip {
                back.state.lock().unwrap_or_else(|e| e.into_inner()).upload_block(place, size);
            }
            continue;
        }
        if op == RR_EVALUATE {
            let run = held(&recording.evaluates).pop_front();
            // The abandon check may be a chunk old, and an evaluate is the dearest call there is.
            if !abandoned.load(Acquire)
                && let Some(run) = run
            {
                run(list);
            }
            continue;
        }
        if skip && op != CLOSE && op != RESET {
            continue;
        }
        if run_plain(op, list, w) {
            // 2026-12-22: the lists before this one are a group of their own
            // from here on (vodka v0.9.0). Looked at after the call: without a
            // host list there is no wait.
            if (op == Plain::WAIT_VALUE as u64 || op == Plain::WAIT_VALUE64 as u64)
                && send::prefix_flush()
                && !recording.cut.load(Relaxed)
                // SAFETY: a list of ours, which this thread translates; the
                // call on it has returned.
                && super::waits_in(unsafe { &*list.cast::<List>() })
            {
                recording.publish_cut();
            }
            continue;
        }
        let n = w.first().map_or(0, |&n| n as usize);
        match op {
            RESET => {
                if recording.reset_carried(list, w[0] as This) {
                    continue;
                }
                // (Only whether there is an allocator is looked at.)
                let allocator: This = std::ptr::NonNull::<u64>::dangling().as_ptr().cast_const().cast();
                super::reset(list, allocator, w[0] as This);
            }
            CLOSE => {
                if !recording.close_carried(list) {
                    super::close(list);
                }
                closed = true;
            }
            BARRIER => {
                super::barrier(list, n as u32, at_or(w, 1));
            }
            BARRIER_GROUPS => {
                let carried = w.get(1) == Some(&1);
                if !carried {
                    super::barrier_groups(list, n as u32, std::ptr::null());
                    continue;
                }
                // 2026-12-15: decode the same packet without allocating small groups.
                with_groups(w, n, crate::rev5::packets() || crate::amd_speed::submission::thin_reuse::on(), |groups| {
                    super::barrier_groups(list, n as u32, groups.as_ptr().cast());
                });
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
            TABLE => {
                let (compute, noted, slot) = (w[0] & 1 != 0, w[0] & 2 != 0, (w[0] >> 32) as u32);
                let (handle, layout) = (w[1], noted.then_some(w[2]));
                let told = (w.len() > 5).then(|| (w[3], w[4] as u32, crate::tabletold::in_words(&w[5..])));
                with_state(list, |_, s| s.set_table_told(compute, slot, handle, layout, told));
            }
            ROOT_VIEW => {
                let (compute, slot) = (w[0] & 1 != 0, (w[0] >> 32) as u32);
                let (address, size) = (w[1], w[2]);
                with_state(list, |_, s| s.set_view(compute, slot, address, size));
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
                super::clear_rtv(list, w[1..].as_ptr() as u64, at_or(w, 1 + RECORD), n as u32, at(w, 1 + RECORD + 2, n));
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
            COPY_TEXTURE_SNAPSHOT => {
                let step = size_of::<CopyLocation>().div_ceil(8);
                let boxed = (w[1] >> 32) as usize;
                let from = 3 + 2 * step + boxed * size_of::<[u32; 6]>().div_ceil(8);
                let len = w[2] as usize;
                // SAFETY: the words after the box hold the bytes (`copy_texture_region`).
                let taken = w
                    .get(from..from + len.div_ceil(8))
                    .map(|words| unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), len) });
                super::copy_texture_region_snapshot(
                    list,
                    at_or(w, 3),
                    w[0] as u32,
                    (w[0] >> 32) as u32,
                    w[1] as u32,
                    at_or(w, 3 + step),
                    at(w, 3 + 2 * step, boxed),
                    taken,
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
            PHASE => {
                if let [at, len] = *w {
                    crate::cardzones::phase_told([at, len]);
                }
            }
            _ => {}
        }
    }
    if let Some(timed) = timed {
        timed.end(SHARD.get(), list as usize);
    }
    (calls, closed)
}

/// The kinds of call by their number in a stream, for the thin hitch
/// measurement's lines (`CMAC_THIN_HITCH_MS`, 2026-12-18).
fn call_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = PLAIN_NAMES.to_vec();
    names.extend([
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
        "TABLE",
        "ROOT_VIEW",
        "COPY_TEXTURE_SNAPSHOT",
        "PHASE",
        "RR_EVALUATE",
    ]);
    names
}

#[test]
fn the_calls_names_stand_at_their_numbers() {
    // 2026-12-18.
    let names = call_names();
    assert_eq!(names[Plain::DRAW_INDEXED as usize], "DRAW_INDEXED");
    assert_eq!(names[Plain::SYNC_WAIT as usize], "SYNC_WAIT");
    assert_eq!(names[RESET as usize], "RESET");
    assert_eq!(names[TABLE as usize], "TABLE");
    assert_eq!(names[ROOT_VIEW as usize], "ROOT_VIEW");
    assert_eq!(names[COPY_TEXTURE_SNAPSHOT as usize], "COPY_TEXTURE_SNAPSHOT");
    assert_eq!(names[PHASE as usize], "PHASE");
    assert_eq!(names[RR_EVALUATE as usize], "RR_EVALUATE");
    assert_eq!(names.len(), RR_EVALUATE as usize + 1);
    assert!(names.len() <= crate::thinhitch::OPS);
}

/// The table of a list whose calls are written down: that of the others
/// with the methods that record replaced (slots as in [`super::METHODS`]).
pub(super) const fn table(newer: bool) -> [*const (); 160] {
    let mut f = super::list_table(newer);
    let mut i = 0;
    while i < MINE.len() {
        let (slot, method) = MINE[i];
        f[if newer { newer_slot(slot) } else { slot }] = method;
        i += 1;
    }
    if newer {
        f[142] = quad_mask as *const ();
        f[146] = barrier_groups as *const ();
        f[148] = allocate_upload as *const ();
    }
    f
}

const MINE: [(usize, *const ()); 56] = [
    (9, list_close as *const ()),
    (10, list_reset as *const ()),
    // (2026-12-22: the seven that record work say the title's render phase first, while lists
    // take timestamps; `in_phase`.)
    (12, draw_in_phase as *const ()),
    (13, draw_indexed_in_phase as *const ()),
    (14, dispatch_in_phase as *const ()),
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
    (28, begin_query as *const ()),
    (29, end_query as *const ()),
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
    (43, compute_srv as *const ()),
    (44, graphics_srv as *const ()),
    (45, compute_uav as *const ()),
    (46, graphics_uav as *const ()),
    (47, index_buffer as *const ()),
    (48, vertex_buffers as *const ()),
    (50, targets as *const ()),
    (51, clear_dsv as *const ()),
    (52, clear_rtv as *const ()),
    (59, execute_indirect_in_phase as *const ()),
    (60, copy_memory as *const ()),
    (68, depth_bounds as *const ()),
    (69, write32 as *const ()),
    (70, write64 as *const ()),
    (71, wait_value as *const ()),
    (72, wait_value64 as *const ()),
    (78, dispatch_x_in_phase as *const ()),
    (83, copy_texture_region_x as *const ()),
    (84, copy_resource_x as *const ()),
    (98, dispatch_mesh_x_in_phase as *const ()),
    (127, dispatch_mesh_in_phase as *const ()),
    (129, sync_cache as *const ()),
    (130, sync_wait as *const ()),
    (137, list_reset_x as *const ()),
    // (Kept as they are, written here so the table says so: they do not
    // touch the list.)
    (33, super::ignored_state as *const ()),
    (34, super::ignored_state as *const ()),
    (73, super::ignored_state as *const ()),
    (124, super::ignored_state as *const ()),
];

#[cfg(test)]
mod pool_tests {
    use super::*;

    /// 2026-12-15: retain the same local buffers in the same order, even
    /// across an oversized stream and a nearly full per-thread cache.
    #[test]
    fn recycling_reuses_the_spill_vector_without_reordering_streams() {
        let run = |start, reuse| {
            let mut local = vec![Vec::new(); start];
            let streams: Vec<_> = (0..12).map(|k| {
                let mut words = Vec::with_capacity(if k == 1 { 16 * CHUNK + 1 } else { k + 1 });
                words.push(k as u64);
                words
            }).collect();
            let previous = streams.as_ptr();
            let spill = recycle_streams(streams, &mut local, reuse);
            if reuse {
                assert_eq!(spill.as_ptr(), previous);
            }
            assert!(local.iter().all(Vec::is_empty));
            let capacities: Vec<_> = local.iter().map(Vec::capacity).collect();
            (capacities, spill)
        };
        for start in [0, TLS_WORDS_MAX - 1, TLS_WORDS_MAX] {
            assert_eq!(run(start, true), run(start, false));
        }
    }

    /// 2026-12-15: ownership transfers once. Unusually large packets do
    /// not leave their allocations attached to every front in the pool.
    #[test]
    fn pin_transfer_preserves_order_and_caps_the_empty_scratch() {
        let mut to = vec![1];
        let mut from = Vec::with_capacity(8);
        let capacity = from.capacity();
        let mut pins = Pins::default();
        for i in [2, 4] {
            from.extend([i, i + 1]);
            move_pins(&mut from, &mut to, Some(&mut pins));
            assert!(from.is_empty());
            assert_eq!(from.capacity(), capacity);
        }
        from.reserve(KEEP_REFS + 1);
        from.push(6);
        move_pins(&mut from, &mut to, Some(&mut pins));
        assert_eq!(from.capacity(), 0);
        assert_eq!(to, [1, 2, 3, 4, 5, 6]);
        assert_eq!(pins.chunks, 2);
    }

    /// sc-barriers-06 (2026-12-26): without the pins experiment, the switch off (every card but
    /// AMD's, and AMD's unless CMAC_AMD_THIN_REUSE is set) gives the storage away as before; on,
    /// the front keeps it up to KEEP_REFS. The pins moved, and their order, are the same.
    #[test]
    fn thin_reuse_off_gives_the_scratch_away_as_before() {
        let run = |reuse: bool| {
            let mut to = vec![1];
            let mut from = Vec::with_capacity(8);
            let mut kept = Vec::new();
            for i in [2, 4] {
                from.extend([i, i + 1]);
                move_refs(&mut from, &mut to, None, reuse);
                assert!(from.is_empty());
                kept.push(from.capacity());
            }
            from.reserve(KEEP_REFS + 1);
            from.push(6);
            move_refs(&mut from, &mut to, None, reuse);
            kept.push(from.capacity());
            (to, kept)
        };
        let (off, off_kept) = run(false);
        let (on, on_kept) = run(true);
        assert_eq!(off, [1, 2, 3, 4, 5, 6]);
        assert_eq!(on, off);
        assert_eq!(off_kept, [0, 0, 0]);
        assert!(on_kept[0] >= 8 && on_kept[1] >= 8, "{on_kept:?}");
        assert_eq!(on_kept[2], 0, "storage over KEEP_REFS is still given away");
        // Off on a card that is not AMD's: move_pins takes the old path.
        crate::amd_speed::test_card(false, || {
            assert!(!thin_reuse::on());
            let mut to = Vec::new();
            let mut from = Vec::with_capacity(8);
            from.push(7);
            move_pins(&mut from, &mut to, None);
            assert_eq!((to, from.capacity()), (vec![7], 0));
        });
    }

    #[test]
    fn the_pool_keeps_at_most_its_bytes() {
        let mut pool = Pool::new();
        // 1,024 streams grown to the most a stream may be kept at: 48 MiB
        // without the ceiling.
        for _ in 0..1024 {
            pool.keep(Vec::with_capacity(16 * CHUNK));
        }
        assert!(pool.bytes <= POOL_BYTES, "{} bytes kept", pool.bytes);
        assert_eq!(pool.bytes, pool.streams.iter().map(|s| s.capacity() * 8).sum::<usize>());
        // Bigger than a stream is kept at: freed.
        let before = pool.streams.len();
        let mut pool2 = Pool::new();
        pool2.keep(Vec::with_capacity(16 * CHUNK + 1));
        assert!(pool2.streams.is_empty() && pool2.bytes == 0);
        // Taking gives the bytes back, and room for another.
        let s = pool.take().expect("a stream kept");
        assert!(s.is_empty());
        assert_eq!(pool.streams.len(), before - 1);
        assert_eq!(pool.bytes, pool.streams.iter().map(|s| s.capacity() * 8).sum::<usize>());
        pool.keep(s);
        assert_eq!(pool.streams.len(), before);
        assert!(pool.bytes <= POOL_BYTES);
    }

    #[test]
    fn streams_of_the_usual_size_are_kept_as_before() {
        let mut pool = Pool::new();
        for _ in 0..2000 {
            pool.keep(Vec::with_capacity(chunk() + 256));
        }
        // The count, not the bytes, is what stops them (5 MiB < 8 MiB).
        assert_eq!(pool.streams.len(), 1024);
        assert!(pool.bytes <= POOL_BYTES);
        while pool.take().is_some() {}
        assert_eq!(pool.bytes, 0);
    }
}

#[cfg(test)]
mod table_tests {
    use super::*;

    /// Methods of the list table that a list written down may keep as they
    /// are: they do not touch the list's host side, or only for PIX (a
    /// front list has no host list, so its markers are logged only).
    // (The five PIX methods are larpcity/larp #3863's; vodka's list table has
    // none of them. Kept here, 2026-12-10: this tree's table has them.)
    fn kept_as_is() -> [*const (); 11] {
        [
            super::super::list_query as *const (),
            super::super::list_release as *const (),
            object::parent_device as *const (),
            super::super::list_type as *const (),
            super::super::ignored_state as *const (),
            super::super::driver_hint as *const (),
            super::super::set_marker as *const (),
            super::super::begin_event as *const (),
            super::super::end_event as *const (),
            super::super::insert_gpu_marker as *const (),
            super::super::insert_timing_marker as *const (),
        ]
    }

    /// Every method the list table implements is written down by a list
    /// whose calls are written down, or is one of [`kept_as_is`]: a method
    /// added to the table later and not written down would reach the front
    /// list, which has no host list, and its call would be lost.
    #[test]
    fn every_implemented_list_method_is_written_down_or_kept_on_purpose() {
        let missing = object::d3d12_object(object::missing_table::<LIST, 160>());
        let kept = kept_as_is();
        for newer in [false, true] {
            let plain = super::super::list_table(newer);
            let thin = table(newer);
            for slot in 0..160 {
                if plain[slot] == missing[slot] {
                    assert_eq!(thin[slot], missing[slot], "slot {slot} (newer {newer}) is new in the thin table only");
                    continue;
                }
                if kept.contains(&plain[slot]) {
                    continue;
                }
                assert_ne!(
                    thin[slot], plain[slot],
                    "slot {slot} (newer {newer}): implemented by the list table but not written down (thin::MINE)"
                );
            }
        }
    }
}

#[cfg(test)]
mod table_lock_tests {
    use super::*;

    /// No lock of table `i` is held for writing.
    fn free(i: usize) -> bool {
        LOCKS[i][..lanes()].iter().all(|s| s.0.try_read().is_ok())
    }

    #[test]
    fn a_rewrite_keeps_draws_from_the_tables_it_writes_and_no_others() {
        // Outside a rewrite nothing is taken.
        table_writing(6);
        assert!(free(6));
        let rewrite = Rewriting::begin();
        assert!(free(6) && free(9));
        table_writing(6);
        table_writing(6);
        assert!(!free(6) && free(9));
        // A second table of the same rewrite (a block's setter binding another).
        table_writing(9);
        assert!(!free(6) && !free(9));
        drop(rewrite);
        assert!(free(6) && free(9) && !rewriting());
    }
}

#[cfg(test)]
mod upload_tests {
    use super::super::*;

    /// 2026-12-15: a hit across chunk hand-over must still be held by the
    /// recording after its title reference is released. Use non-owning mock
    /// headers to inspect counts after reset without touching freed memory.
    #[test]
    fn alternating_pins_survive_handover_and_never_cross_reset() {
        static TABLE: Table<3> = Table([
            std::ptr::null(), object::add_ref as *const (), object::release as *const (),
        ]);
        let objects: [Object; 33] = std::array::from_fn(|_| Object::new(&TABLE));
        let items = objects.each_ref().map(std::ptr::from_ref);
        let slot = |p: This| super::Pins::slot(p as usize);
        let (a, collision) = items.iter().enumerate().find_map(|(i, &p)| {
            items[..i].iter().find(|&&q| slot(p) == slot(q)).map(|&q| (p, q))
        }).unwrap();
        let b = *items.iter().find(|&&p| slot(p) != slot(a)).unwrap();
        for p in [a, b, collision] {
            assert_eq!(object::add_ref(p), 1);
        }
        let mut list = closed_list();
        list.thin.begin(0, std::ptr::null());
        list.thin.pins = Some(Box::default());
        let bind = |list: &mut List, p| super::record_pipeline(std::ptr::from_mut(list).cast_const().cast(), p);
        for p in [a, b] {
            bind(&mut list, p);
        }
        let r = list.thin.recording.as_ref().unwrap().clone();
        super::move_pins(&mut list.thin.refs, &mut super::held(&r.inner).refs, list.thin.pins.as_deref_mut());
        let previous = list.thin.words.len();
        for p in [a, b] {
            bind(&mut list, p);
        }
        assert_eq!(list.thin.words.len(), previous + 4, "both binds must still be recorded");
        assert!(list.thin.refs.is_empty());
        assert_eq!(list.thin.pins.as_ref().unwrap().hits, 2);
        for p in [collision, a] {
            bind(&mut list, p);
        }
        assert_eq!(list.thin.refs, [collision as usize, a as usize]);
        list.thin.leave();
        assert_eq!(object::release(a), 1);
        assert_eq!(object::release(b), 1);
        assert_eq!(object::release(collision), 0);
        drop(r);
        assert_eq!(object::add_ref(a), 1);
        assert_eq!(object::add_ref(b), 1);
        list.thin.begin(0, std::ptr::null());
        list.thin.retain(a);
        assert_eq!(list.thin.refs, [a as usize]);
        list.thin.leave();
        assert_eq!(object::release(a), 0);
        assert_eq!(object::release(b), 0);
    }

    /// A title list whose calls are written down, with `recording`.
    pub(super) fn front_of(recording: std::sync::Arc<super::Recording>) -> Box<List> {
        let mut list = closed_list();
        list.object = Object::new(&THIN_FUNCTIONS);
        list.thin.recording = Some(recording);
        list
    }

    pub(super) fn closed_list() -> Box<List> {
        let mut list = Box::new(List {
            object: Object::new(&NEWER_LIST_FUNCTIONS),
            kind: 0,
            put: [0; 5],
            reserved: [0; 64],
            graphics_root_headers: [0; 128],
            compute_root_headers: [0; 128],
            pipeline_shadow: [0; 8],
            newer: [0; 256],
            uploads: Default::default(),
            host: None,
            state: Default::default(),
            earlier: Vec::new(),
            gate: Vec::new(),
            taken: std::sync::atomic::AtomicBool::new(false),
            worked: std::sync::atomic::AtomicBool::new(false),
            syncs: std::sync::atomic::AtomicU32::new(0),
            open_events: std::sync::Mutex::new(OpenEvents::default()),
            thin: thin::Front::default(),
        });
        list.thin.closed = true;
        list
    }

    /// What the switch asks for (2026-12-10: off unless asked for in this
    /// tree, as larpcity/larp #3863; vodka 6d08b4d has it on unless refused).
    /// 2026-12-11 (round 5, the vodka speed gap): unset is on for an NVIDIA
    /// card and off for an AMD one; a value wins on either card. 2026-12-25:
    /// unset is on for every card.
    #[test]
    fn the_switch_is_on_unless_refused() {
        use super::asked_for;
        for unset in [None, Some(""), Some("  ")] {
            assert_eq!(asked_for(unset), (true, false), "{unset:?}");
        }
        for off in [Some("0"), Some("off"), Some(" OFF "), Some("false"), Some("no")] {
            assert_eq!(asked_for(off), (false, false), "{off:?}");
        }
        for on in ["1", "on", "ON", " true ", "yes", "2", "maybe"] {
            assert_eq!(asked_for(Some(on)), (true, false), "{on:?}");
        }
        for auto in ["auto", " AUTO\t"] {
            assert_eq!(asked_for(Some(auto)), (true, true), "{auto:?}");
        }
    }

    /// A list closed (or never recorded) still gets a block, aligned and
    /// kept until its next reset, as without the deferral: the title reads
    /// through the pointer it is given.
    #[test]
    fn a_closed_list_still_gets_an_upload_block() {
        let list = closed_list();
        let this: This = (&*list as *const List).cast();
        let place = super::allocate_upload(this, 100, 256);
        assert!(!place.is_null());
        assert_eq!(place as usize % 256, 0);
        // SAFETY: 100 bytes were handed out.
        unsafe { std::ptr::write_bytes(place, 0xab, 100) };
        assert_eq!(list.thin.unrecorded.len(), 1);
        assert!(list.thin.words.is_empty(), "nothing is written down on a closed list");
    }

    #[test]
    fn deferred_recording_pins_com_objects_until_drop() {
        use std::sync::atomic::{AtomicBool, Ordering};
        #[repr(C)]
        struct Dummy {
            object: Object,
            dropped: *const AtomicBool,
        }
        impl Drop for Dummy {
            fn drop(&mut self) {
                unsafe { (*self.dropped).store(true, Ordering::SeqCst) };
            }
        }
        extern "system" fn dummy_release(this: This) -> u32 {
            object::release_boxed::<Dummy>(this)
        }
        static DUMMY_TABLE: Table<8> = {
            let mut f = object::missing_table::<{ object::PIPELINE }, 8>();
            f[2] = dummy_release as *const ();
            Table(f)
        };

        let dropped = AtomicBool::new(false);
        let dummy = Box::into_raw(Box::new(Dummy {
            object: Object::new(&DUMMY_TABLE),
            dropped: &dropped,
        }))
        .cast_const()
        .cast::<Object>();
        object::add_ref(dummy); // title's initial ref = 1

        let mut list = closed_list();
        let this: This = (&*list as *const List).cast();
        // Closed list must not retain.
        list.thin.retain(dummy);
        assert!(list.thin.refs.is_empty());

        // Begin a recording and bind `dummy` as pipeline.
        list.thin.begin(0, dummy);
        // Repeated consecutive bind is deduplicated (still 1 retained ref).
        super::set_pipeline(this, dummy);
        assert_eq!(list.thin.refs.len(), 1);

        // Simulate title releasing its own reference while the deferred recording is still live!
        assert_eq!(dummy_release(dummy), 1);
        assert!(!dropped.load(Ordering::SeqCst), "recording must keep COM object alive");

        // Leaving/dropping the recording must release the pinned ref and free `Dummy`.
        list.thin.leave();
        assert!(dropped.load(Ordering::SeqCst), "pinned COM object must be released when recording ends");
    }
}

/// Beer RR's evaluate and surfaces across the lists of a submission: the first
/// two from larp-more-better v0.8.1 (82a3657, GPL-3.0-or-later), 2026-12-22.
#[cfg(test)]
mod rrraw_tests {
    use super::super::{Made, Part, boxed};
    use super::*;

    fn begun(key: Option<FrameKey>) -> Box<List> {
        let mut list = boxed(0, std::ptr::null(), Made::Front);
        list.thin.begin(0, std::ptr::null());
        list.thin.recording = Some(Arc::new(Recording::with_surface_key(0, key)));
        list.thin.keyed = key.is_some();
        list
    }

    fn this(list: &List) -> This {
        std::ptr::from_ref(list).cast()
    }

    #[test]
    fn rrraw_surface_evaluate_recorded_first_consumes_producer_submitted_first() {
        let key = FrameKey::Boot { generation: crate::rrraw::state::boot_generation(), sequence: 70_017 };
        let evaluate_key = key.submitted(70_019);
        let evaluation = begun(Some(evaluate_key));
        let ran = Arc::new(AtomicBool::new(false));
        let evaluated = ran.clone();
        let evaluation_ptr = this(&evaluation);
        assert!(defer_rr_evaluate(evaluation_ptr, &[], move |_| {
            let submitted = surfaces::capture_key().unwrap();
            assert_ne!(submitted, evaluate_key);
            assert!(surfaces::test_has_owners(submitted), "evaluate must see the submitted producer");
            evaluated.store(true, Release);
        }));
        front(evaluation_ptr).close();
        assert!(!ran.load(Acquire), "recording must not run or wait for the evaluate");

        // Establish the producer only after the evaluate and its close have
        // returned. Submit in dependency order, independent of recording order.
        let producer = begun(Some(key));
        let producer_ptr = this(&producer);
        let f = front(producer_ptr);
        let recording = f.recording.as_ref().unwrap();
        recording.surface_producer.store(true, Release);
        held(&recording.evaluates).push_back(Box::new(move |_| surfaces::test_capture_owners(key)));
        f.put(RR_EVALUATE, &[]);
        f.hand_over();
        assert!(!surfaces::test_has_owners(key), "only submitted producer captures are visible globally");
        let back = submitted(&[producer_ptr, evaluation_ptr], true);
        assert_eq!(back.len(), 2);
        assert_eq!(back[0], submitted_as(producer_ptr));
        assert_eq!(back[1], submitted_as(evaluation_ptr));
        assert!(ran.load(Acquire));
    }

    #[test]
    fn rrraw_prefix_scans_earlier_host_parts_in_recording_order() {
        use crate::barriers::{ACCESS_SHADER_RESOURCE, LAYOUT_COMMON, LAYOUT_UNORDERED_ACCESS};
        let shader_resource = windows::Win32::Graphics::Direct3D12::D3D12_BARRIER_LAYOUT_SHADER_RESOURCE.0 as u32;
        let host = crate::host::host().unwrap();
        let copy = surfaces::test_owners_copy();
        let record = |before, after| {
            let list = host.new_list().unwrap();
            let [mut barrier, _] = crate::barriers::around(&copy.texture, [0; 6], before, ACCESS_SHADER_RESOURCE);
            barrier.layout[1] = after;
            list.stated(&copy, &barrier, false, false);
            list.close();
            list
        };
        let mut predecessor = boxed(0, std::ptr::null(), Made::Back);
        predecessor.earlier.push(Part { waits: vec![], host: record(LAYOUT_COMMON, LAYOUT_UNORDERED_ACCESS) });
        predecessor.earlier.push(Part { waits: vec![], host: record(LAYOUT_UNORDERED_ACCESS, shader_resource) });
        let tail = host.new_list().unwrap();
        tail.close();
        predecessor.host = Some(tail);
        let mut layouts = vec![(copy.clone(), None)];
        overlay_rr_prefix_layouts(this(&predecessor), &mut layouts);
        assert_eq!(layouts[0].1, Some(shader_resource));
    }

    /// (CMAC's own.) The title may reset or free a list it never submits.
    #[test]
    fn rrraw_evaluate_of_a_list_never_submitted_is_freed_and_not_run() {
        let ran = Arc::new(AtomicBool::new(false));
        let list = begun(Some(FrameKey::Boot { generation: 0, sequence: 70_031 }));
        let evaluated = ran.clone();
        assert!(defer_rr_evaluate(this(&list), &[], move |_| evaluated.store(true, Release)));
        assert_eq!(Arc::strong_count(&ran), 2);
        let recording = front(this(&list)).recording.clone().unwrap();
        front(this(&list)).begin(0, std::ptr::null());
        // (What a translator does with the chunk before the evaluate; the tests have none.)
        assert!(recording.claim());
        recording.run_guarded();
        drop(recording);
        assert_eq!(Arc::strong_count(&ran), 1, "the evaluate went with its recording");
        assert!(!front(this(&list)).deferred_rr);
        assert!(!ran.load(Acquire));
        front(this(&list)).close();
        assert!(!defer_rr_evaluate(this(&list), &[], |_| panic!("a closed list keeps nothing")));
    }

    /// (CMAC's own.) With Beer RR off a recording has no frame, keeps no
    /// surfaces, and its dispatches wait for a full chunk as they always did.
    #[test]
    fn rrraw_off_leaves_the_stream_as_it_was() {
        let recording = Recording::with_surface_key(0, None);
        assert!(recording.captures.is_none() && recording.rr_prefix.get().is_none());
        let list = begun(None);
        let f = front(this(&list));
        f.words.clear();
        f.put(Plain::SET_PIPELINE as u64, &[0]);
        f.put(Plain::DISPATCH as u64, &[1, 1, 1]);
        assert!(!f.captures_surfaces && !f.deferred_rr);
        let words = [Plain::SET_PIPELINE as u64 | 1 << 16, 0, Plain::DISPATCH as u64 | 3 << 16, 1, 1, 1];
        assert_eq!(f.words, words, "nothing is handed over early and nothing is added");
        assert!(!f.recording.as_ref().unwrap().surface_producer.load(Acquire));
    }
}

/// Submissions another thread waits for ([`defer`]). From vodka v0.9.0
/// (skuza-oss/vodka, GPL-3.0-or-later, efb4938; f20dbcb, 08a579b), 2026-12-22.
#[cfg(test)]
mod deferred_batch_tests {
    use super::upload_tests::{closed_list, front_of};
    use super::*;
    use crate::queue::Translation;

    fn job() -> Arc<Recording> {
        Arc::new(Recording::new(0))
    }

    /// Translated to its end, with whatever list of ours it has.
    fn end(rec: &Recording) {
        rec.done.store(true, Release);
        drop(held(&rec.inner));
        rec.moved.notify_all();
    }

    /// Whether `came` within ten seconds. Never panics itself: a test ends what
    /// its threads wait for first, or their scope would never be left.
    fn within_bound(came: impl Fn() -> bool) -> bool {
        (0..50_000).any(|_| spin::spin_until(200, &came))
    }

    /// The title's call is over and its lists are recorded again, and what was
    /// submitted is still translated, whole and in order, on another thread.
    #[test]
    fn deferred_batch_outlives_the_title_lists_and_keeps_their_order() {
        let backs: Vec<_> = (0..3).map(|_| closed_list()).collect();
        let back = |i: usize| (&raw const *backs[i]).cast::<Object>() as usize;
        let records: Vec<_> = (0..4).map(|_| job()).collect();
        // Nothing recorded in slot 1: it has no list of ours.
        end(&records[1]);
        for (rec, i) in [(0, 0), (2, 1), (3, 2)] {
            records[rec].back_ptr.store(back(i), Release);
        }
        let mut fronts: Vec<_> = records.iter().map(|r| front_of(r.clone())).collect();
        let lists: Vec<This> = fronts.iter().map(|f| (&raw const **f).cast()).collect();
        let lists = [lists[0], lists[1], std::ptr::null(), lists[2], lists[3], lists[0]];
        assert!(deferrable(&lists));
        // No translator runs here: a close that waited would hang.
        let mut batch = close_batch(&lists, false, false);
        assert!(records.iter().all(|r| !r.required.load(Acquire)), "urgent only once it is next in line");
        // The title resets one list and releases the others at once.
        fronts[0].thin.begin(0, std::ptr::null());
        fronts.truncate(1);
        assert!(records.iter().all(|r| !r.abandoned.load(Acquire)), "submitted: it must still run");
        let jobs = records.clone();
        drop(records);
        std::thread::scope(|scope| {
            let layer = scope.spawn(move || {
                let got: Vec<usize> = Translation::finish(&mut batch, None).iter().map(|&l| l as usize).collect();
                (got, batch)
            });
            // Finished out of order.
            let waited = [3, 0, 2].map(|i| {
                let urgent = within_bound(|| jobs[i].required.load(Acquire));
                let waiting = !layer.is_finished();
                end(&jobs[i]);
                (urgent, waiting)
            });
            let (got, batch) = layer.join().unwrap();
            assert_eq!(waited, [(true, true); 3]);
            assert_eq!(got, [back(0), 0, back(1), back(2), back(0)]);
            // The lists of ours live as long as the batch, also when nobody else
            // has their recordings any more.
            let weak: Vec<_> = jobs.iter().map(Arc::downgrade).collect();
            drop(jobs);
            assert!(weak.iter().all(|w| w.strong_count() != 0));
            drop(batch);
            assert!(weak.iter().all(|w| w.strong_count() == 0), "and no longer");
        });
    }

    #[test]
    fn deferred_batch_is_refused_whole_for_a_directly_recorded_list() {
        let direct = closed_list();
        let direct: This = (&raw const *direct).cast();
        let rec = job();
        let list = front_of(rec.clone());
        let list_ptr: This = (&raw const *list).cast();
        assert!(deferrable(&[list_ptr, std::ptr::null()]));
        assert!(!deferrable(&[list_ptr, direct]));
        assert!(!deferrable(&[]));
        assert!(defer(&[list_ptr, direct], false).is_none());
        assert!(!list.thin.submitted, "left for the title's thread as it was");
        assert!(!rec.required.load(Acquire));
    }

    /// `cmac-submit-ahead`'s stack is not made for pipeline creation.
    #[test]
    fn deferred_batch_never_translates_on_the_waiting_thread() {
        let rec = job();
        let list = front_of(rec.clone());
        let mut batch = close_batch(&[(&raw const *list).cast()], false, false);
        held(&rec.inner).scheduled = true;
        held(&READY).queue.push_back(rec.clone());
        std::thread::scope(|scope| {
            let layer = scope.spawn(move || Translation::finish(&mut batch, None).len());
            // It sleeps, is timed out and sleeps again, several times over.
            let slept = (0..4).all(|_| {
                within_bound(|| rec.waiters.load(Acquire) != 0) && within_bound(|| rec.waiters.load(Acquire) == 0)
            });
            let queued = rec.claim();
            held(&rec.inner).scheduled = false;
            end(&rec);
            assert_eq!(layer.join().unwrap(), 0);
            assert!(slept);
            assert!(queued, "still queued for a translator");
        });
    }

    /// Two submissions of one list with no reset between: both name the same list
    /// of ours, so the second is seen as the repeat it is.
    #[test]
    fn deferred_batches_of_one_recording_name_the_same_list() {
        let back = closed_list();
        let back: This = (&raw const *back).cast();
        let rec = job();
        rec.back_ptr.store(back as usize, Release);
        let list = front_of(rec.clone());
        let lists = [(&raw const *list).cast()];
        let (mut a, mut b) = (close_batch(&lists, false, false), close_batch(&lists, false, false));
        end(&rec);
        assert_eq!(Translation::finish(&mut a, None), [back]);
        drop(a);
        assert_eq!(Translation::finish(&mut b, None), [back]);
    }
}
