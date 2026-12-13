//! The console's audio DSP (`chad.dll`): streams that convolve blocks of
//! float samples with an impulse response (reverb), or run other block
//! transforms, on a coprocessor.
//!
//! A title connects once with a memory block for the DSP, activates
//! streams, and submits one command per block (an output scale ramp, an
//! input and an output buffer). Activation hands back a status block whose
//! second word is the ticket of the last completed command and whose fourth
//! is its result; the title checks it one block later and treats a late
//! command as an overrun. Commands complete when submitted here.
//!
//! Convolution streams are convolved here ([`convolve`]): the title runs
//! them in place on a submix's blocks and puts the result back, so a
//! convolution left silent silences everything that goes through it, not
//! only reverb: the effects an `audImpulseResponseSound` loads into a
//! submix (message 0x578, the title's `FUN_14007cf90`), such as the
//! speakers of the world's TVs and of phones. Responses are in the DSP's
//! frequency-domain blocks, with a reduction table at the end of each
//! channel ([`convolve`] tells how they are read back into taps); a stereo
//! response (option 8) has the stream's response length per channel, one
//! channel after the other. A command's two scales are a ramp over the
//! block's frames applied to every channel; stereo blocks are interleaved
//! unless the stream was activated deinterleaved (option 2).
//! `MUD_DSP_CONVOLUTION`: `auto`, the default (blocks, else a guess,
//! else dry); `samples` to convolve any response as plain samples; `dry` to
//! pass blocks through unconvolved; `0` for silence, as before the DSP was
//! emulated. Responses are cut at `MUD_DSP_IR_S`
//! seconds (6), since a block is convolved on the title's mixer thread (a
//! 6 s stereo response takes about 0.6 ms per 1024-frame block, 21 ms of
//! sound, in a release build).
//!
//! Other block transforms (mono streams without a response) are not
//! computed: their outputs are silence.
//!
//! `MUD_DSP_ASYNC=1` (2026-12-12; off unless set; `MUD_AB` can switch it):
//! as the console's DSP does, a command is only taken when submitted (its
//! input copied), and a worker of ours convolves it, writes its output and
//! then completes its ticket. The title checks the ticket at its next block,
//! 21 ms later (title+0x43b2a40: the output of the block before is what it
//! plays, and a command not yet complete is an overrun, a silent block), so
//! what it plays is the same, bit for bit, as long as a worker finishes
//! within that block, as the console's DSP must. Each stream's blocks go to
//! one worker, in order. Convolution took 4 to 5 % of the title's mixer
//! thread, at "time critical", in drives (play-1797011524).
// shortcut: other transforms output zeros; the title's only one (four
// channels of 1024 floats, `FUN_1443b3980`) never reads its output back
// into a mix.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

mod convolve;

use std::cell::UnsafeCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use convolve::{Convolver, Layout, Ramp};

use super::xasync::E_INVALIDARG;
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleModule, hle_export};

/// What convolution streams do (`MUD_DSP_CONVOLUTION`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Convolve responses whose layout is recognised; others pass dry.
    Auto,
    /// Convolve every response as samples.
    Samples,
    /// Pass blocks through.
    Dry,
    Silent,
}

fn parse_mode(value: Option<&str>) -> Mode {
    match value.map(str::trim) {
        None | Some("" | "auto" | "1") => Mode::Auto,
        Some("samples" | "time") => Mode::Samples,
        Some("dry") => Mode::Dry,
        Some("0" | "silent") => Mode::Silent,
        Some(other) => {
            tracing::warn!(
                value = other,
                "MUD_DSP_CONVOLUTION: expected auto, samples, dry or 0"
            );
            Mode::Auto
        }
    }
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse_mode(std::env::var("MUD_DSP_CONVOLUTION").ok().as_deref());
        tracing::info!(?mode, max_ir_s = max_ir_seconds(), "audio DSP convolution");
        mode
    })
}

/// Longest response kept, in seconds (`MUD_DSP_IR_S`).
fn max_ir_seconds() -> f32 {
    static S: OnceLock<f32> = OnceLock::new();
    *S.get_or_init(|| {
        std::env::var("MUD_DSP_IR_S")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|s| *s > 0.0)
            .unwrap_or(6.0)
    })
}

/// The DSP runs at 48 kHz.
const RATE: f32 = 48_000.0;

/// Activations logged at info level; later ones go to the debug log.
static ACTIVATIONS: AtomicU32 = AtomicU32::new(0);
const LOGGED_ACTIVATIONS: u32 = 48;

const E_POINTER: HRESULT = 0x8000_4003_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;

const CONVOLUTION: u32 = 1;
/// Option bits that need a stereo stream, and one convolution refuses.
const STEREO_OPTIONS: u32 = 2 | 8;
/// Stereo blocks are one channel after the other (else interleaved).
const DEINTERLEAVED: u32 = 2;
/// The response has two channels (the title's `FUN_14003b770` sets it for
/// responses whose asset has two).
const STEREO_RESPONSE: u32 = 8;
const NOT_FOR_CONVOLUTION: u32 = 4;

pub struct Dsp {
    max_streams: u32,
    active: Mutex<u32>,
}

/// What activation describes.
#[repr(C, packed)]
pub struct StreamDesc {
    kind: u32,
    options: u32,
    frames: u32,
    channels: u32,
    ir_floats: u32,
    ir: *const f32,
}

/// The status block a stream's owner polls.
#[repr(C)]
pub struct Status {
    submitted: u32,
    completed: u32,
    reserved: u32,
    result: HRESULT,
}

pub struct Stream {
    dsp: *mut Dsp,
    frames: u32,
    channels: u32,
    /// Stereo blocks interleaved (activated without option 2).
    interleaved: bool,
    /// Its status block and what its blocks go through, shared with a
    /// convolution worker while blocks of it are under way (`MUD_DSP_ASYNC`).
    shared: Arc<Shared>,
    /// Its activation number: the worker its blocks go to.
    id: u32,
    /// When its last command came, for the audio timing line
    /// (`super::audio::timing`): a block late is the title's mix late.
    last_command: Option<Instant>,
}

/// A stream's part that its blocks under way share (`MUD_DSP_ASYNC`): the
/// status block, at the address the title was given; what the blocks go
/// through; and how many of its blocks a worker has not completed yet.
struct Shared {
    status: UnsafeCell<Status>,
    engine: Mutex<Engine>,
    pending: AtomicU32,
}

// SAFETY: the status block's words are only written with volatile stores
// (`submitted` and `result` by the title's thread, `completed` by the thread
// that completes the block, the blocks of a stream one after the other) and
// read by the title; the rest is behind the mutex.
unsafe impl Sync for Shared {}

impl Shared {
    fn engine(&self) -> MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The ticket of the last submission.
    fn last_submitted(&self) -> u32 {
        // SAFETY: a word of our status block, which lives as long as `self`.
        unsafe { std::ptr::read_volatile(&raw const (*self.status.get()).submitted) }
    }

    /// A submission of `ticket`: its words of the status block.
    fn submitted(&self, ticket: u32) {
        // SAFETY: words of our status block, which lives as long as `self`.
        unsafe {
            std::ptr::write_volatile(&raw mut (*self.status.get()).submitted, ticket);
            std::ptr::write_volatile(&raw mut (*self.status.get()).result, S_OK);
        }
    }

    /// `ticket` is done: the status block says so.
    fn completed(&self, ticket: u32) {
        // SAFETY: a word of our status block, which lives as long as `self`.
        unsafe { std::ptr::write_volatile(&raw mut (*self.status.get()).completed, ticket) };
    }
}

/// What a stream's blocks go through.
struct Engine {
    work: Work,
    flow: Flow,
    /// Reusable per-block scratch buffers (avoids heap allocations in `XDspSubmitCommand`).
    in_scratch: Vec<f32>,
    out_scratch: Vec<f32>,
    /// The stream was deactivated: its blocks still queued write nothing.
    gone: bool,
}

impl Engine {
    /// One block: `in_scratch` (one channel after the other; `has_input`)
    /// through the stream's work, scaled by `ramp`, into the title's `output`
    /// (interleaved with `interleaved`).
    fn block(&mut self, frames: usize, channels: usize, interleaved: bool, has_input: bool, ramp: Ramp, output: &mut [f32]) {
        self.out_scratch.resize(frames * channels, 0.0);
        match (&mut self.work, has_input) {
            (Work::Convolve(conv), true) => {
                conv.process(&self.in_scratch, &mut self.out_scratch, ramp);
            }
            (Work::Dry, true) => {
                for ch in 0..channels {
                    let base = ch * frames;
                    let inp = &self.in_scratch[base..base + frames];
                    let out = &mut self.out_scratch[base..base + frames];
                    for (i, (o, &v)) in out.iter_mut().zip(inp).enumerate() {
                        *o = v * ramp.at(i, frames);
                    }
                }
            }
            _ => {
                self.out_scratch.fill(0.0);
            }
        }
        if interleaved {
            let (left, right) = self.out_scratch.split_at(frames);
            for (i, pair) in output.chunks_exact_mut(2).enumerate() {
                pair[0] = left[i];
                pair[1] = right[i];
            }
        } else {
            output.copy_from_slice(&self.out_scratch);
        }
        if !matches!(self.work, Work::Silence) && has_input {
            self.flow.note(&self.in_scratch, &self.out_scratch);
        }
    }
}

/// The title's input block `raw`, one channel after the other, into `into`.
fn take_input(raw: &[f32], frames: usize, interleaved: bool, into: &mut Vec<f32>) {
    into.resize(raw.len(), 0.0);
    if interleaved {
        let (left, right) = into.split_at_mut(frames);
        for (i, pair) in raw.chunks_exact(2).enumerate() {
            left[i] = pair[0];
            right[i] = pair[1];
        }
    } else {
        into.copy_from_slice(raw);
    }
}

/// Whether blocks are convolved by workers of ours (`MUD_DSP_ASYNC=1`; off
/// unless set; `MUD_AB` can switch it): on or off for the run, or `MUD_AB`'s
/// word and the switch's bit.
fn async_bit() -> &'static Result<bool, (usize, u32)> {
    static BIT: OnceLock<Result<bool, (usize, u32)>> = OnceLock::new();
    BIT.get_or_init(|| {
        #[cfg(windows)]
        let ab = crate::ab_bit_word("MUD_DSP_ASYNC");
        #[cfg(not(windows))]
        let ab: Option<(usize, u32)> = None;
        let bit = match ab {
            Some(word) => Err(word),
            // (on by default since 2026-12-12 (the user's drive F: the crackle gone); `0` turns it off.)
            // (The tests drive the streams step by step: off there unless set.)
            None => Ok({
                let set = std::env::var_os("MUD_DSP_ASYNC");
                if cfg!(test) { set.is_some_and(|v| v != "0") } else { set.is_none_or(|v| v != "0") }
            }),
        };
        if bit != Ok(false) {
            tracing::info!(
                workers = DSP_WORKERS,
                ab = bit.is_err(),
                "audio DSP: blocks convolved by workers of ours, completed before the title's next block (MUD_DSP_ASYNC)"
            );
        }
        bit
    })
}

/// [`async_bit`] now.
fn async_now() -> bool {
    match async_bit() {
        Ok(on) => *on,
        Err((word, bit)) => {
            // SAFETY: `MUD_AB`'s word of the switches on now
            // (`mudskipper_gpu::ab_bit_word`), a static of the process.
            let word = unsafe { &*(*word as *const AtomicU32) };
            word.load(Ordering::Relaxed) >> bit & 1 != 0
        }
    }
}

/// The convolution workers (`MUD_DSP_ASYNC`): each stream's blocks go to one
/// of them, in order.
const DSP_WORKERS: usize = 2;

/// A block for a worker: its stream's shared part, its input (one channel
/// after the other), its ramp, the title's output (an address; 0: none) and
/// the block's shape, its ticket, and when it was submitted.
struct Job {
    shared: Arc<Shared>,
    input: Vec<f32>,
    has_input: bool,
    ramp: Ramp,
    output: usize,
    frames: usize,
    channels: usize,
    interleaved: bool,
    ticket: u32,
    submitted: Instant,
}

struct Lane {
    jobs: Mutex<VecDeque<Job>>,
    ready: Condvar,
    /// Its worker started (else its blocks are convolved where submitted).
    running: AtomicBool,
}

/// The workers' lanes, the workers started the first time.
fn lanes() -> &'static [Lane] {
    static LANES: OnceLock<Box<[Lane]>> = OnceLock::new();
    static STARTED: std::sync::Once = std::sync::Once::new();
    let lanes: &'static [Lane] = LANES.get_or_init(|| {
        (0..DSP_WORKERS)
            .map(|_| Lane { jobs: Mutex::new(VecDeque::new()), ready: Condvar::new(), running: AtomicBool::new(false) })
            .collect()
    });
    STARTED.call_once(|| {
        for (n, lane) in lanes.iter().enumerate() {
            let spawned = std::thread::Builder::new().name(format!("mudskipper audio convolver {n}")).spawn(move || {
                #[cfg(windows)]
                let placed = super::audio::worker::beside_title_audio();
                #[cfg(not(windows))]
                let placed = false;
                tracing::info!(worker = n, placed, "audio DSP: a convolution worker started, denormals flushed (MUD_DSP_ASYNC)");
                convolve_lane(lane);
            });
            match spawned {
                Ok(_) => lane.running.store(true, Ordering::Release),
                Err(e) => tracing::error!(%e, "audio DSP: a convolution worker did not start; its streams are convolved where submitted"),
            }
        }
    });
    lanes
}

/// Hands a block to its stream's worker (`lane`: the stream's number).
fn send(job: Job, lane: usize) {
    let lane = &lanes()[lane % DSP_WORKERS];
    if !lane.running.load(Ordering::Acquire) {
        convolve_job(job);
        return;
    }
    lane.jobs.lock().unwrap_or_else(|e| e.into_inner()).push_back(job);
    lane.ready.notify_one();
}

/// A worker: its lane's blocks one after the other.
fn convolve_lane(lane: &'static Lane) {
    loop {
        let job = {
            let mut jobs = lane.jobs.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(job) = jobs.pop_front() {
                    break job;
                }
                jobs = lane.ready.wait(jobs).unwrap_or_else(|e| e.into_inner());
            }
        };
        convolve_job(job);
    }
}

/// Convolves a block, writes its output, then completes its ticket.
fn convolve_job(mut job: Job) {
    let start = Instant::now();
    {
        let mut engine = job.shared.engine();
        if !engine.gone && job.output != 0 {
            if job.has_input {
                std::mem::swap(&mut engine.in_scratch, &mut job.input);
            }
            // SAFETY: the title's output buffer for this block, which it
            // leaves to the DSP until it finds the ticket complete; the
            // stream is still active (`gone` is set under this lock).
            let output = unsafe { std::slice::from_raw_parts_mut(job.output as *mut f32, job.frames * job.channels) };
            engine.block(job.frames, job.channels, job.interleaved, job.has_input, job.ramp, output);
        }
    }
    // The output written before the ticket the title checks.
    std::sync::atomic::fence(Ordering::Release);
    job.shared.completed(job.ticket);
    job.shared.pending.fetch_sub(1, Ordering::AcqRel);
    let period = Duration::from_secs_f32(job.frames as f32 / RATE);
    super::audio::timing::dsp_work(start, job.submitted, period);
}

/// What a stream's commands do with their blocks.
#[derive(Clone)]
enum Work {
    Silence,
    Dry,
    Convolve(Box<Convolver>),
}

/// Whether a response made ready for a stream is kept for the next stream
/// activated with the same response (`MUD_DSP_IR_CACHE=1`; off unless set;
/// 2026-12-12, the crackling sound). Making one ready (its layout found, its
/// partitions' spectra computed) took 1 to 5 ms of the title's mixer thread,
/// at "time critical", at every activation (`dsp_start_max_ms`,
/// play-1797033689), and the title activates its reverbs again and again
/// with the same few responses. A kept one is copied (the same spectra, bit
/// for bit, and a fresh stream state), after its bytes are hashed.
fn ir_cache_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        // (on by default since 2026-12-12 (the user's drive F: the crackle gone); `0` turns it off.)
        // (The tests drive the streams step by step: off there unless set.)
        let set = std::env::var_os("MUD_DSP_IR_CACHE");
        let on = if cfg!(test) { set.is_some_and(|v| v != "0") } else { set.is_none_or(|v| v != "0") };
        if on {
            tracing::info!(kept_mb = KEPT_BYTES >> 20, "audio DSP: responses made ready kept for streams that use them again (MUD_DSP_IR_CACHE)");
        }
        on
    })
}

/// A response's identity for [`ir_cache_on`]: its bytes' hash, and the shape
/// of the stream it was made ready for. (The convolution mode and the longest
/// response kept are the process's.)
#[derive(Clone, Copy, PartialEq, Eq)]
struct IrKey {
    hash: [u8; 32],
    floats: usize,
    ir_channels: usize,
    frames: u32,
    channels: u32,
}

/// A response made ready: its analysis, what the stream does with it, and
/// about how many bytes that holds.
struct Prepared {
    key: IrKey,
    analysis: convolve::Analysis,
    work: Work,
    bytes: usize,
}

/// The responses kept, the oldest first, at most [`KEPT_BYTES`] of them.
static PREPARED: Mutex<Vec<Prepared>> = Mutex::new(Vec::new());
const KEPT_BYTES: usize = 48 << 20;

/// The key of `ir` for a stream of `frames` and `channels`.
fn ir_key(ir: &[f32], ir_channels: usize, frames: u32, channels: u32) -> IrKey {
    // SAFETY: the floats' own bytes, as many as they hold.
    let bytes = unsafe { std::slice::from_raw_parts(ir.as_ptr().cast::<u8>(), std::mem::size_of_val(ir)) };
    IrKey { hash: *blake3::hash(bytes).as_bytes(), floats: ir.len(), ir_channels, frames, channels }
}

/// A kept response's analysis and a copy of its work, if `key`'s is kept.
fn prepared(key: &IrKey) -> Option<(convolve::Analysis, Work)> {
    let kept = PREPARED.lock().unwrap_or_else(|e| e.into_inner());
    kept.iter().find(|p| p.key == *key).map(|p| (p.analysis, p.work.clone()))
}

/// Keeps a response made ready, letting the oldest go past [`KEPT_BYTES`].
fn keep(key: IrKey, analysis: convolve::Analysis, work: &Work) {
    let bytes = match work {
        Work::Convolve(c) => c.bytes(),
        Work::Silence | Work::Dry => 0,
    };
    if bytes > KEPT_BYTES {
        return;
    }
    let mut kept = PREPARED.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|p| p.key != key);
    while kept.iter().map(|p| p.bytes).sum::<usize>() + bytes > KEPT_BYTES && !kept.is_empty() {
        kept.remove(0);
    }
    kept.push(Prepared { key, analysis, work: work.clone(), bytes });
}

/// What went through a stream, for the log.
#[derive(Default)]
struct Flow {
    /// Its activation number.
    id: u32,
    blocks: u64,
    /// Blocks with any sound in.
    heard: u64,
    peak_in: f32,
    peak_out: f32,
}

impl Flow {
    fn note(&mut self, input: &[f32], output: &[f32]) {
        let peak = |s: &[f32]| s.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let (pin, pout) = (peak(input), peak(output));
        self.blocks += 1;
        if pin > 0.0 {
            self.heard += 1;
            if self.heard == 1 && self.id < LOGGED_ACTIVATIONS {
                tracing::info!(
                    stream = self.id,
                    peak_in = pin,
                    peak_out = pout,
                    "audio DSP stream: first block with sound"
                );
            }
        }
        self.peak_in = self.peak_in.max(pin);
        self.peak_out = self.peak_out.max(pout);
    }
}

/// What a convolution stream does with `ir`, logged.
fn convolution_work(desc: &StreamDesc, id: u32) -> Work {
    let (options, frames, channels, ir_floats, ir) = (
        desc.options,
        desc.frames,
        desc.channels,
        desc.ir_floats,
        desc.ir,
    );
    let ir_channels = if options & STEREO_RESPONSE != 0 { 2 } else { 1 };
    let ir: &[f32] = if ir.is_null() || ir_floats == 0 {
        &[]
    } else {
        // SAFETY: the title's response: `ir_floats` floats per channel, a
        // stereo response's channels one after the other.
        unsafe { std::slice::from_raw_parts(ir, ir_floats as usize * ir_channels) }
    };
    let p = frames as usize;
    let mode = mode();
    // `MUD_DSP_IR_CACHE`: a response made ready before, copied.
    let key = (ir_cache_on() && !ir.is_empty()).then(|| ir_key(ir, ir_channels, frames, channels));
    let (analysis, work, kept) = match key.as_ref().and_then(prepared) {
        Some((analysis, work)) => (analysis, work, true),
        None => {
            let (analysis, work) = make_ready(ir, ir_channels, p, channels as usize, mode);
            if let Some(key) = key {
                keep(key, analysis, &work);
            }
            (analysis, work, false)
        }
    };
    let (what, partitions) = match &work {
        Work::Silence => ("silence", 0),
        Work::Dry => ("dry", 0),
        Work::Convolve(c) => ("convolved", c.partitions()),
    };
    let head: Vec<f32> = ir.iter().take(6).copied().collect();
    macro_rules! log {
        ($level:ident) => {
            tracing::$level!(
                stream = id,
                options,
                frames,
                channels,
                ir_channels,
                ir_floats,
                finite = analysis.finite,
                peak = analysis.peak,
                peak_at = analysis.peak_at,
                ?head,
                layout = ?analysis.layout,
                blocks = ?analysis.blocks,
                partitions,
                ir_ms = partitions as f32 * p as f32 / RATE * 1000.0,
                what,
                kept,
                "audio DSP convolution stream"
            )
        };
    }
    if id < LOGGED_ACTIVATIONS {
        log!(info);
    } else {
        log!(debug);
    }
    if mode == Mode::Auto && analysis.layout.is_none() && id < LOGGED_ACTIVATIONS {
        tracing::warn!(
            stream = id,
            finite = analysis.finite,
            blocks = ?analysis.blocks,
            "audio DSP: impulse response layout not recognised; this stream passes its sound \
             through unconvolved (MUD_DSP_CONVOLUTION=samples to try it as samples)"
        );
    }
    work
}

/// `ir` made ready for a stream of `p`-frame blocks of `channels` channels:
/// its analysis, and what the stream does with it in `mode`.
fn make_ready(ir: &[f32], ir_channels: usize, p: usize, channels: usize, mode: Mode) -> (convolve::Analysis, Work) {
    let analysis = convolve::analyse(ir, ir_channels, p);
    let layout = match mode {
        Mode::Auto => analysis.layout,
        Mode::Samples => Some(match analysis.layout {
            Some(Layout::Samples { planar }) => Layout::Samples { planar },
            _ => Layout::Samples { planar: false },
        }),
        Mode::Dry | Mode::Silent => None,
    };
    let max_taps = (max_ir_seconds() * RATE) as usize;
    let work = match (mode, layout) {
        (Mode::Silent, _) => Work::Silence,
        (_, Some(layout)) if !ir.is_empty() => {
            Work::Convolve(Box::new(Convolver::new(ir, ir_channels, layout, p, channels, max_taps)))
        }
        // Unrecognised: the sound goes through unconvolved rather than
        // silencing everything on the submix.
        _ => Work::Dry,
    };
    (analysis, work)
}

/// One block of work.
#[repr(C)]
pub struct Command {
    /// The output scale at the first frame and the one it ramps towards.
    begin: f32,
    end: f32,
    input: *const f32,
    output: *mut f32,
    reserved: u64,
}

pub extern "system" fn XDspConnectWithMaximumStreamLimit(
    base: *mut c_void,
    base_length: u32,
    ir_seconds: u32,
    max_streams: u32,
    max_channels: u32,
    out: *mut *mut Dsp,
) -> HRESULT {
    if base.is_null()
        || !(0x1_0000..=0x1F40_0000).contains(&base_length)
        || ir_seconds > 0x80
        || max_streams > 0x100
        || max_channels > 2
    {
        return E_INVALIDARG;
    }
    if out.is_null() {
        return E_POINTER;
    }
    tracing::info!(
        base_length,
        ir_seconds,
        max_streams,
        max_channels,
        "audio DSP connected"
    );
    let dsp = Box::new(Dsp {
        max_streams,
        active: Mutex::new(0),
    });
    // SAFETY: checked non-null.
    unsafe { out.write(Box::into_raw(dsp)) };
    S_OK
}

pub extern "system" fn XDspDisconnect(dsp: *mut Dsp) -> HRESULT {
    if dsp.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: made by `XDspConnectWithMaximumStreamLimit`; disconnected
    // once, after its streams.
    drop(unsafe { Box::from_raw(dsp) });
    S_OK
}

fn valid(desc: &StreamDesc) -> bool {
    let (kind, options, frames, channels) = (desc.kind, desc.options, desc.frames, desc.channels);
    let shape = if kind == CONVOLUTION {
        (1..=2).contains(&channels)
            && matches!(frames, 0x200 | 0x400)
            && options & NOT_FOR_CONVOLUTION == 0
    } else {
        channels == 1 && matches!(frames, 0x200 | 0x400 | 0x800)
    };
    shape && (options & STEREO_OPTIONS == 0 || channels == 2)
}

pub extern "system" fn XDspActivate(
    dsp: *mut Dsp,
    desc: *const StreamDesc,
    status: *mut *const Status,
    stream: *mut *mut Stream,
) -> HRESULT {
    if status.is_null() || stream.is_null() {
        return E_POINTER;
    }
    if dsp.is_null() || desc.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null; the title passes its description.
    let desc = unsafe { &*desc };
    if !valid(desc) {
        return E_INVALIDARG;
    }
    let (kind, options, frames, channels) = (desc.kind, desc.options, desc.frames, desc.channels);
    tracing::debug!(
        kind,
        options,
        frames,
        channels,
        "audio DSP stream activated"
    );
    {
        // SAFETY: a connection from `XDspConnectWithMaximumStreamLimit`.
        let dsp = unsafe { &*dsp };
        let mut active = dsp.active.lock().unwrap_or_else(|e| e.into_inner());
        if *active >= dsp.max_streams {
            return E_OUTOFMEMORY;
        }
        *active += 1;
    }
    // For the audio timing line: a response made ready on the title's thread.
    let start = Instant::now();
    let id = ACTIVATIONS.fetch_add(1, Ordering::Relaxed);
    let work = if kind == CONVOLUTION {
        convolution_work(desc, id)
    } else {
        Work::Silence
    };
    let samples = desc.frames as usize * desc.channels as usize;
    let new = Box::new(Stream {
        dsp,
        frames: desc.frames,
        channels: desc.channels,
        interleaved: desc.channels == 2 && options & DEINTERLEAVED == 0,
        shared: Arc::new(Shared {
            status: UnsafeCell::new(Status {
                submitted: 0,
                completed: 0,
                reserved: 0,
                result: S_OK,
            }),
            engine: Mutex::new(Engine {
                work,
                flow: Flow {
                    id,
                    ..Flow::default()
                },
                in_scratch: vec![0.0f32; samples],
                out_scratch: vec![0.0f32; samples],
                gone: false,
            }),
            pending: AtomicU32::new(0),
        }),
        id,
        last_command: None,
    });
    // SAFETY: checked non-null.
    unsafe {
        status.write(new.shared.status.get().cast_const());
        stream.write(Box::into_raw(new));
    }
    super::audio::timing::dsp_start(start);
    S_OK
}

pub extern "system" fn XDspDeactivate(stream: *mut Stream) -> HRESULT {
    if stream.is_null() {
        return E_INVALIDARG;
    }
    let start = Instant::now();
    // SAFETY: made by `XDspActivate`; deactivated once.
    let stream = unsafe { Box::from_raw(stream) };
    {
        // After the block a worker may be convolving; those still queued
        // then write nothing (`MUD_DSP_ASYNC`).
        let mut engine = stream.shared.engine();
        engine.gone = true;
        let flow = &engine.flow;
        if !matches!(engine.work, Work::Silence) && flow.id < LOGGED_ACTIVATIONS {
            tracing::info!(
                stream = flow.id,
                blocks = flow.blocks,
                with_sound = flow.heard,
                peak_in = flow.peak_in,
                peak_out = flow.peak_out,
                "audio DSP stream deactivated"
            );
        }
    }
    // SAFETY: the connection outlives its streams.
    let dsp = unsafe { &*stream.dsp };
    *dsp.active.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
    drop(stream);
    super::audio::timing::dsp_start(start);
    S_OK
}

/// Takes the command: its output block is the input convolved (or passed
/// through, or silence; see the module comment), made at once, or with
/// `MUD_DSP_ASYNC` by a worker before the title's next block.
pub extern "system" fn XDspSubmitCommand(
    stream: *mut Stream,
    command: *const Command,
    ticket: *mut u32,
) -> HRESULT {
    if stream.is_null() || command.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a stream from `XDspActivate`, the title's command.
    let (stream, command) = unsafe { (&mut *stream, &*command) };
    // (Blocks of the stream still with a worker: this one follows them.)
    let asynchronous = async_now() || stream.shared.pending.load(Ordering::Acquire) > 0;
    submit(stream, command, ticket, asynchronous);
    S_OK
}

/// [`XDspSubmitCommand`]'s work, the block made at once or by a worker
/// (`asynchronous`).
fn submit(stream: &mut Stream, command: &Command, ticket: *mut u32, asynchronous: bool) {
    // For the audio timing line: what this took of the title's mixer, and
    // how long after the stream's command before it it came.
    let start = Instant::now();
    let gap = stream.last_command.replace(start).map(|t| start.saturating_duration_since(t));
    let (frames, channels, interleaved) = (stream.frames as usize, stream.channels as usize, stream.interleaved);
    let samples = frames * channels;
    let has_input = !command.input.is_null();
    let ramp = Ramp {
        begin: command.begin,
        end: command.end,
    };
    let shared = &stream.shared;
    let next = shared.last_submitted().wrapping_add(1);
    if asynchronous {
        let mut input = Vec::new();
        if has_input {
            // SAFETY: the title's input block, as `submit`'s at once below.
            let raw_in = unsafe { std::slice::from_raw_parts(command.input, samples) };
            take_input(raw_in, frames, interleaved, &mut input);
        }
        shared.pending.fetch_add(1, Ordering::AcqRel);
        shared.submitted(next);
        let job = Job {
            shared: Arc::clone(shared),
            input,
            has_input,
            ramp,
            output: command.output as usize,
            frames,
            channels,
            interleaved,
            ticket: next,
            submitted: start,
        };
        send(job, stream.id as usize);
    } else {
        if !command.output.is_null() {
            let mut engine = shared.engine();
            if has_input {
                // SAFETY: the title's input buffer holds one block of the
                // stream; copied into `in_scratch` first since `input` may
                // alias `output`.
                let raw_in = unsafe { std::slice::from_raw_parts(command.input, samples) };
                take_input(raw_in, frames, interleaved, &mut engine.in_scratch);
            }
            // SAFETY: the title's output buffer holds one block of the
            // stream, one channel after the other when deinterleaved (the
            // title's `FUN_1443b2a40` reads it back that way), else
            // interleaved.
            let output = unsafe { std::slice::from_raw_parts_mut(command.output, samples) };
            engine.block(frames, channels, interleaved, has_input, ramp, output);
        }
        shared.submitted(next);
        shared.completed(next);
    }
    if !ticket.is_null() {
        // SAFETY: optional out parameter.
        unsafe { ticket.write(next) };
    }
    let period = Duration::from_secs_f32(stream.frames as f32 / RATE);
    super::audio::timing::dsp(start, gap, period);
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "dsp",
        dlls: &["chad.dll"],
        exports: vec![
            hle_export!(XDspConnectWithMaximumStreamLimit),
            hle_export!(XDspDisconnect),
            hle_export!(XDspActivate),
            hle_export!(XDspDeactivate),
            hle_export!(XDspSubmitCommand),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_DSP_ASYNC`: blocks a worker convolves (in place, interleaved
    /// stereo, a ramp, a response over several partitions) are the blocks
    /// made at once, bit for bit; each ticket completes once its output is
    /// written, in order; and a stream deactivated with a block queued is let
    /// go without the block writing.
    #[test]
    fn blocks_convolved_by_a_worker_are_the_same_bit_for_bit() {
        let mut base = vec![0u8; 0x10_0000];
        let mut dsp = std::ptr::null_mut();
        assert_eq!(XDspConnectWithMaximumStreamLimit(base.as_mut_ptr().cast(), 0x10_0000, 24, 8, 2, &mut dsp), S_OK);
        let p = 0x200usize;
        let ir: Vec<f32> = (0..3 * p + 17).map(|i| ((i * 7919) % 101) as f32 / 400.0 * (-(i as f32) / 600.0).exp()).collect();
        let desc = StreamDesc { kind: CONVOLUTION, options: 0, frames: p as u32, channels: 2, ir_floats: ir.len() as u32, ir: ir.as_ptr() };
        let activate = || {
            let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
            assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
            (status, stream)
        };
        let ((_, now), (status, later)) = (activate(), activate());
        // SAFETY: a stream just activated.
        assert!(matches!(unsafe { &*later }.shared.engine().work, Work::Convolve(_)), "convolved, not passed through");
        let signal = |n: usize| -> Vec<f32> { (0..2 * p).map(|j| (((j + 31 * n) * 2_654_435_761) % 1000) as f32 / 1000.0 - 0.5).collect() };
        for n in 0..6 {
            let (mut a, mut b) = (signal(n), signal(n));
            let ramp = (1.0 - n as f32 / 10.0, 1.0 - (n + 1) as f32 / 10.0);
            let command = |block: &mut Vec<f32>| Command { begin: ramp.0, end: ramp.1, input: block.as_ptr(), output: block.as_mut_ptr(), reserved: 0 };
            let (mut ta, mut tb) = (0, 0);
            // SAFETY: streams just activated, the commands' blocks alive.
            unsafe {
                submit(&mut *now, &command(&mut a), &mut ta, false);
                submit(&mut *later, &command(&mut b), &mut tb, true);
            }
            assert_eq!(ta, tb, "the same tickets");
            let since = Instant::now();
            // SAFETY: the stream's status block.
            while unsafe { std::ptr::read_volatile(&raw const (*status).completed) } != tb {
                assert!(since.elapsed() < Duration::from_secs(5), "the worker completes the block");
                std::thread::yield_now();
            }
            assert_eq!(a.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), b.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), "block {n}");
        }
        // A block queued, then the stream deactivated: nothing written after.
        let mut c = signal(9);
        let before = c.clone();
        // SAFETY: as above.
        unsafe { (&*later).shared.engine().gone = true };
        let command = Command { begin: 1.0, end: 1.0, input: c.as_ptr(), output: c.as_mut_ptr(), reserved: 0 };
        // SAFETY: as above.
        unsafe { submit(&mut *later, &command, std::ptr::null_mut(), true) };
        // SAFETY: as above.
        while unsafe { (&*later).shared.pending.load(Ordering::Acquire) } != 0 {
            std::thread::yield_now();
        }
        assert_eq!(c, before, "a deactivated stream's block writes nothing");
        assert_eq!(XDspDeactivate(now), S_OK);
        assert_eq!(XDspDeactivate(later), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }

    /// `MUD_DSP_IR_CACHE`: a response made ready is found again by its bytes
    /// and the stream's shape, and only so.
    #[test]
    fn a_kept_response_is_found_by_its_bytes_and_shape() {
        let mut ir = vec![0f32; 0x800];
        ir[3] = 0.5;
        let key = ir_key(&ir, 1, 0x400, 2);
        let (analysis, work) = make_ready(&ir, 1, 0x400, 2, Mode::Samples);
        keep(key, analysis, &work);
        let (_, again) = prepared(&key).expect("kept");
        match (&work, &again) {
            (Work::Convolve(a), Work::Convolve(b)) => {
                assert_eq!(a.partitions(), b.partitions());
                assert_eq!(a.bytes(), b.bytes());
            }
            _ => panic!("convolved"),
        }
        assert!(prepared(&ir_key(&ir, 1, 0x200, 2)).is_none(), "another block size");
        assert!(prepared(&ir_key(&ir, 1, 0x400, 1)).is_none(), "another stream width");
        ir[4] = 0.25;
        assert!(prepared(&ir_key(&ir, 1, 0x400, 2)).is_none(), "other bytes");
    }

    #[test]
    fn convolution_stream_as_the_title_drives_it() {
        let mut base = vec![0u8; 0x10_0000];
        let mut dsp = std::ptr::null_mut();
        assert_eq!(
            XDspConnectWithMaximumStreamLimit(
                base.as_mut_ptr().cast(),
                0x10_0000,
                24,
                0x80,
                1,
                &mut dsp
            ),
            S_OK
        );
        let ir = vec![0f32; 0x800];
        // Stereo convolution with option 2, as the title asks for.
        let desc = StreamDesc {
            kind: CONVOLUTION,
            options: 2,
            frames: 0x400,
            channels: 2,
            ir_floats: 0x800,
            ir: ir.as_ptr(),
        };
        let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
        assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
        let mut output = vec![1f32; 0x800];
        let input = vec![0.5f32; 0x800];
        let command = Command {
            begin: 1.0,
            end: 1.0,
            input: input.as_ptr(),
            output: output.as_mut_ptr(),
            reserved: 0,
        };
        let mut ticket = 0;
        assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
        // SAFETY: the stream's status block.
        let (completed, result) = unsafe { ((*status).completed, (*status).result) };
        assert_eq!((completed, result), (ticket, S_OK));
        assert!(output.iter().all(|&s| s == 0.0));
        assert_eq!(XDspDeactivate(stream), S_OK);

        // A response that delays by 3 samples and halves, given in place
        // (input and output the same block, as the title's submix does).
        let mut ir = vec![0f32; 0x800];
        ir[3] = 0.5;
        let desc = StreamDesc {
            ir: ir.as_ptr(),
            ..desc
        };
        assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
        let mut block: Vec<f32> = (0..0x800).map(|i| (i % 7) as f32 / 7.0).collect();
        let original = block.clone();
        let command = Command {
            begin: 1.0,
            end: 1.0,
            input: block.as_ptr(),
            output: block.as_mut_ptr(),
            reserved: 0,
        };
        assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
        for channel in 0..2 {
            let (got, sent) = (
                &block[channel * 0x400..][..0x400],
                &original[channel * 0x400..][..0x400],
            );
            assert!(got[..3].iter().all(|v| v.abs() < 1e-5));
            for i in 3..0x400 {
                assert!((got[i] - 0.5 * sent[i - 3]).abs() < 1e-4);
            }
        }
        assert_eq!(XDspDeactivate(stream), S_OK);

        // Mono streams refuse stereo options; transforms are mono only.
        let bad = StreamDesc {
            channels: 1,
            ..desc
        };
        assert_eq!(
            XDspActivate(dsp, &bad, &mut status, &mut stream),
            E_INVALIDARG
        );
        let transform = StreamDesc {
            kind: 2,
            options: 0,
            channels: 1,
            ir_floats: 0,
            ir: std::ptr::null(),
            ..desc
        };
        assert_eq!(
            XDspActivate(dsp, &transform, &mut status, &mut stream),
            S_OK
        );
        assert_eq!(XDspDeactivate(stream), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }

    /// A stereo response in the DSP's blocks (the left channel passes, the
    /// right delays by 2 and halves), on an interleaved stereo stream, with
    /// a fade over the block.
    #[test]
    fn interleaved_stereo_with_a_stereo_response_and_a_ramp() {
        let mut base = vec![0u8; 0x10_0000];
        let mut dsp = std::ptr::null_mut();
        assert_eq!(
            XDspConnectWithMaximumStreamLimit(
                base.as_mut_ptr().cast(),
                0x10_0000,
                24,
                8,
                2,
                &mut dsp
            ),
            S_OK
        );
        let p = 0x200usize;
        let blocks = 4;
        let per = blocks * 2 * p;
        let mut ir = vec![0f32; 2 * per];
        let tau = 2.0 * std::f64::consts::PI;
        for (c, (delay, gain)) in [(0usize, 1.0f64), (2, 0.5)].into_iter().enumerate() {
            for b in 0..p {
                // Block 0: the partition in its second half; block 1: first.
                for (k, at) in [(0usize, p + delay), (1, delay)] {
                    let a = -tau * (at * b) as f64 / (2 * p) as f64;
                    ir[c * per + k * 2 * p + 2 * b] = (gain * a.cos()) as f32;
                    ir[c * per + k * 2 * p + 2 * b + 1] =
                        if b == 0 { 0.0 } else { (gain * a.sin()) as f32 };
                }
            }
        }
        let desc = StreamDesc {
            kind: CONVOLUTION,
            options: STEREO_RESPONSE,
            frames: p as u32,
            channels: 2,
            ir_floats: per as u32,
            ir: ir.as_ptr(),
        };
        let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
        assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
        let left = |j: usize| 0.25 + (j % 5) as f32 / 10.0;
        let right = |j: usize| (j % 7) as f32 / 7.0 - 0.5;
        let mut block: Vec<f32> = (0..p).flat_map(|j| [left(j), right(j)]).collect();
        let command = Command {
            begin: 1.0,
            end: 0.0,
            input: block.as_ptr(),
            output: block.as_mut_ptr(),
            reserved: 0,
        };
        let mut ticket = 0;
        assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
        for j in 0..p {
            let scale = 1.0 - j as f32 / p as f32;
            let want_r = if j >= 2 { 0.5 * right(j - 2) } else { 0.0 };
            assert!((block[2 * j] - left(j) * scale).abs() < 1e-3, "left {j}");
            assert!(
                (block[2 * j + 1] - want_r * scale).abs() < 1e-3,
                "right {j}"
            );
        }
        assert_eq!(XDspDeactivate(stream), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }
}
