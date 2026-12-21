//! The console's audio DSP (`chad.dll`): streams that convolve blocks of
//! float samples with an impulse response (reverb), or run other block
//! transforms, on a coprocessor.
//!
//! A title connects once with a memory block for the DSP, activates
//! streams, and submits one command per block (gains, an input and an
//! output buffer). Activation hands back a status block whose second word is
//! the ticket of the last completed command and whose fourth is its result;
//! the title checks it one block later and treats a late command as an
//! overrun. Commands complete when submitted here.
//!
//! Mono 1024-sample convolution streams are computed on the CPU using
//! partitioned frequency-domain convolution ([`convolution`]) with a 1024-point
//! real-to-complex and complex-to-real FFT ([`fft`]). The other convolution
//! streams (stereo, such as the speakers of the world's TVs and of phones,
//! and 512-frame ones) go through Mudskipper's convolver ([`convolve`]; its
//! blocks recognised, else the sound passes through unconvolved):
//! `CMAC_DSP_STEREO=0` leaves them silent, as before. Other stream kinds
//! output silence.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6afd6b4, LarpCity #3858
//! (2026-12-10): with `CMAC_AUDIO_ASYNC` (on unless `0`, shared with the
//! Opus decoder) a convolution block is computed on one of 1 or 2 `cmac-dsp`
//! threads of their own, not on the title's real-time mixer thread: its
//! input is copied when it is submitted and its ticket completes when the
//! output is written, which the title checks one block later as on the
//! console. At most two blocks of a stream are under way at once.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::cell::UnsafeCell;
use std::ffi::c_void;
// (vodka 6afd6b4, 2026-12-10: the counts and queues of the `cmac-dsp` threads.)
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};

mod convolution;
mod fft;

use convolution::ConvolutionState;

use super::xasync::E_INVALIDARG;
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleModule, hle_export};

// (Mudskipper's analysis fields and counts for its log: not all read here.)
#[allow(dead_code)]
mod convolve;

use convolve::{Convolver, Layout, Ramp};

/// A block whose convolution panicked (vodka 6afd6b4, 2026-12-10).
const E_FAIL: HRESULT = 0x8000_4005_u32 as i32;
const E_POINTER: HRESULT = 0x8000_4003_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;

const CONVOLUTION: u32 = 1;
/// Option bits that need a stereo stream, and one convolution refuses.
const STEREO_OPTIONS: u32 = 2 | 8;
const NOT_FOR_CONVOLUTION: u32 = 4;
/// Stereo blocks are one channel after the other (else interleaved).
const DEINTERLEAVED: u32 = 2;
/// The response has two channels.
const STEREO_RESPONSE: u32 = 8;
/// The DSP runs at 48 kHz.
const RATE: f32 = 48_000.0;
/// Longest response kept for [`Other`] streams: a block is convolved on the
/// title's mixer thread (a 6 s stereo response takes about 0.6 ms per
/// 1024-frame block).
const MAX_IR_SECONDS: f32 = 6.0;

/// Whether the convolution streams cmac's mono path leaves are convolved
/// (`CMAC_DSP_STEREO=1`; Mudskipper(1) had it on unless `0`, off unless set
/// since the 2026-12-06 evening merge, plan rule 1).
fn other_streams() -> bool {
    // The tests check the convolver itself, as they did while the switch was
    // on by default (until the 2026-12-06 evening merge, plan rule 1).
    if cfg!(test) {
        return true;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    *ON.get_or_init(|| std::env::var_os("CMAC_DSP_STEREO").is_none_or(|v| v != "0"))
}

/// A convolution stream cmac's mono path does not take, through
/// Mudskipper's convolver.
struct Other {
    /// `None`: its response's layout was not recognised; the sound passes
    /// through unconvolved.
    convolver: Option<Box<Convolver>>,
    interleaved: bool,
    inputs: Vec<f32>,
    outputs: Vec<f32>,
}

impl Other {
    fn from_desc(desc: &StreamDesc) -> Option<Other> {
        let (kind, options, frames, channels, ir_floats, ir) =
            (desc.kind, desc.options, desc.frames, desc.channels, desc.ir_floats, desc.ir);
        // (Without a response: silence, as before.)
        if kind != CONVOLUTION || ir.is_null() || ir_floats == 0 || !other_streams() {
            return None;
        }
        let ir_channels = if options & STEREO_RESPONSE != 0 { 2 } else { 1 };
        // SAFETY: the title's response: `ir_floats` floats per channel, a
        // stereo response's channels one after the other.
        let ir = unsafe { std::slice::from_raw_parts(ir, ir_floats as usize * ir_channels) };
        let p = frames as usize;
        let layout: Option<Layout> = convolve::analyse(ir, ir_channels, p).layout;
        let convolver = layout.map(|layout| {
            Box::new(Convolver::new(ir, ir_channels, layout, p, channels as usize, (MAX_IR_SECONDS * RATE) as usize))
        });
        tracing::debug!(
            options,
            frames,
            channels,
            ir_channels,
            convolved = convolver.is_some(),
            "audio DSP stream: Mudskipper's convolver (CMAC_DSP_STEREO)"
        );
        let samples = frames as usize * channels as usize;
        Some(Other {
            convolver,
            interleaved: channels == 2 && options & DEINTERLEAVED == 0,
            inputs: vec![0.0; samples],
            outputs: vec![0.0; samples],
        })
    }

    /// A block's input, `frames` frames, kept before the output is written
    /// (the title may convolve in place).
    fn take(&mut self, input: &[f32], frames: usize) {
        if self.interleaved {
            let (left, right) = self.inputs.split_at_mut(frames);
            for (i, pair) in input.chunks_exact(2).enumerate() {
                left[i] = pair[0];
                right[i] = pair[1];
            }
        } else {
            self.inputs.copy_from_slice(input);
        }
    }

    /// The block [`Self::take`] kept, into `output` (`frames` frames of
    /// `channels` channels).
    fn give(&mut self, output: &mut [f32], frames: usize, channels: usize, ramp: Ramp) {
        match self.convolver.as_mut() {
            Some(c) => c.process(&self.inputs, &mut self.outputs, ramp),
            None => {
                for ch in 0..channels {
                    let at = ch * frames;
                    for i in 0..frames {
                        self.outputs[at + i] = self.inputs[at + i] * ramp.at(i, frames);
                    }
                }
            }
        }
        if self.interleaved {
            let (left, right) = self.outputs.split_at(frames);
            for (i, pair) in output.chunks_exact_mut(2).enumerate() {
                pair[0] = left[i];
                pair[1] = right[i];
            }
        } else {
            output.copy_from_slice(&self.outputs);
        }
    }
}

const BLOCK_SIZE: usize = 1024;

/// Whether the CPU convolution reverb is enabled. Read once so the audio
/// command path does not query the process environment for every block.
fn reverb_enabled_value(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

fn reverb_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        let enabled = reverb_enabled_value(std::env::var("CMAC_DSP_REVERB").ok().as_deref());
        if !enabled {
            tracing::info!("audio DSP: CPU convolution reverb disabled; passing dry input through");
        }
        enabled
    })
}

/// Dry bypass for a convolution stream, preserving the DSP command's gain ramp.
fn dry_passthrough(input: &[f32], output: &mut [f32], gains: [f32; 2]) {
    let gain_step = (gains[1] - gains[0]) / (BLOCK_SIZE as f32);
    for i in 0..BLOCK_SIZE {
        output[i] = input[i] * (gains[0] + gain_step * i as f32);
    }
}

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
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6afd6b4, LarpCity #3858
    // (2026-12-10): the status is written by the `cmac-dsp` thread that
    // completes a block (so in a cell); the stream's number picks that
    // thread; its blocks under way there, and its convolutions under a lock
    // the one thread running a block holds, with spare input copies.
    status: Box<UnsafeCell<Status>>,
    id: u32,
    asynchronous: bool,
    in_flight: AtomicU32,
    work: Mutex<Work>,
    spare: Mutex<Vec<Vec<f32>>>,
}

/// A stream's convolution: the mono path's, or the other convolution
/// streams' (`Other`); neither for a stream whose output is silence.
// (Apart from the stream so a `cmac-dsp` thread can hold it: vodka 6afd6b4,
// 2026-12-10.)
struct Work {
    convolution: Option<ConvolutionState>,
    /// The convolution streams the mono path does not take.
    other: Option<Other>,
}

// A `cmac-dsp` thread works on a stream's convolutions (vodka 6afd6b4,
// 2026-12-10): they must be safe to move there.
const _: fn() = || {
    fn send<T: Send>() {}
    send::<Work>();
};

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6afd6b4, LarpCity #3858:
/// blocks of one stream under way at once; a third waits on the title's
/// thread until the first is done (2026-12-10).
const MAX_IN_FLIGHT: u32 = 2;
/// Input copies a stream keeps for its next blocks.
const SPARE_KEPT: usize = 2;
/// Blocks submitted while one of their stream's was under way, and waits
/// for room, for the log (said a few times, then once).
static LATE: AtomicU64 = AtomicU64::new(0);
static FULL: AtomicU64 = AtomicU64::new(0);

/// Waits (spinning, then yielding) until a stream has room for another
/// block under way (vodka 6afd6b4, 2026-12-10).
fn wait_for_room(s: &Stream) {
    let mut spins = 0u32;
    while s.in_flight.load(Ordering::Acquire) >= MAX_IN_FLIGHT {
        spins += 1;
        if spins < 64 {
            std::hint::spin_loop();
        } else {
            std::thread::yield_now();
        }
    }
    if spins > 0 && FULL.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::warn!("audio DSP: a block waited for room, {MAX_IN_FLIGHT} of its stream's blocks still under way (said once)");
    }
}

/// The `cmac-dsp` threads: one per eight processors, 1 or 2 (vodka 6afd6b4,
/// 2026-12-10).
fn threads() -> usize {
    super::apu::threads_for(std::thread::available_parallelism().map_or(2, |n| n.get()), 8, 2)
}

/// Waits until `count` (commands or blocks under way on the audio threads)
/// is zero, saying so if that takes over 5 s (vodka 6afd6b4, 2026-12-10).
pub(crate) fn wait_until_none(count: &AtomicU32, what: &str) {
    let since = std::time::Instant::now();
    let mut said = false;
    while count.load(Ordering::Acquire) != 0 {
        if !said && since.elapsed() > std::time::Duration::from_secs(5) {
            said = true;
            tracing::error!(what, left = count.load(Ordering::Relaxed), "audio: still waiting after 5 s for its threads to finish");
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// One block on its way to a `cmac-dsp` thread (vodka 6afd6b4, 2026-12-10).
struct Job {
    stream: *const Stream,
    /// The block's input copied when submitted (asynchronous runs), or the
    /// title's own input read in place (where it is submitted).
    input: Option<Vec<f32>>,
    title_input: *const f32,
    gains: [f32; 2],
    output: *mut f32,
    ticket: u32,
    /// Counted in the stream's `in_flight` (sent to a `cmac-dsp` thread).
    counted: bool,
}

// SAFETY: a stream outlives its blocks (deactivating waits for `in_flight`
// to reach zero), and `output` is the title's buffer for this block, which
// it reads once the ticket completes.
unsafe impl Send for Job {}

/// The `cmac-dsp` threads' queues, started on the first asynchronous block;
/// empty if none would start, and blocks then run where they are submitted
/// (vodka 6afd6b4; a refused start is logged, 2026-12-10).
// A Sender is already multi-producer: the APU holds its connection lock
// through dispatch and DSP has one submitter per stream, so the queues need
// no lock of their own (vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later,
// apu/workers.rs; 2026-12-20).
fn workers() -> &'static [Sender<Job>] {
    static WORKERS: OnceLock<Vec<Sender<Job>>> = OnceLock::new();
    WORKERS.get_or_init(|| {
        let mut workers = Vec::new();
        for i in 0..threads() {
            let (tx, rx) = channel::<Job>();
            let spawned = std::thread::Builder::new().name(format!("cmac-dsp-{i}")).spawn(move || {
                // HIGHEST on every processor, denormals flushed (vodka
                // f57e5a4 v0.5.1 and 43d60e8).
                super::apu::raise_audio_worker();
                while let Ok(job) = rx.recv() {
                    run(job);
                }
            });
            match spawned {
                Ok(_) => workers.push(tx),
                Err(error) => tracing::warn!(%error, "audio DSP: a cmac-dsp thread did not start"),
            }
        }
        tracing::info!(threads = workers.len(), "audio DSP: cmac-dsp threads (CMAC_AUDIO_ASYNC)");
        workers
    })
}

/// One block of work.
#[repr(C)]
pub struct Command {
    gains: [f32; 2],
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
    tracing::debug!(
        base_length,
        ir_seconds,
        max_streams,
        max_channels,
        "audio DSP: connected"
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
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6afd6b4 (2026-12-10): a
    // connection with streams still active is kept (they point at it, and
    // their deactivation counts on it), not freed under them.
    // SAFETY: made by `XDspConnectWithMaximumStreamLimit`, not yet freed.
    let active = *unsafe { &*dsp }.active.lock().unwrap_or_else(|e| e.into_inner());
    if active != 0 {
        tracing::warn!(active, "audio DSP: disconnected with streams still active; the connection is kept for them");
        return S_OK;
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
    activate(dsp, desc, status, stream, super::apu::asynchronous())
}

/// [`XDspActivate`], the stream's blocks computed on the `cmac-dsp` threads
/// or where they are submitted (vodka 6afd6b4; apart so a test can ask for
/// either, 2026-12-10).
fn activate(
    dsp: *mut Dsp,
    desc: *const StreamDesc,
    status: *mut *const Status,
    stream: *mut *mut Stream,
    asynchronous: bool,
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
    tracing::trace!(
        kind,
        options,
        frames,
        channels,
        "audio DSP stream: activated"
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
    let convolution = ConvolutionState::from_desc(desc);
    let other = if convolution.is_none() { Other::from_desc(desc) } else { None };
    // Only a stream with a convolution to compute goes to the `cmac-dsp`
    // threads; a silent one completes at once (vodka 6afd6b4, 2026-12-10).
    let asynchronous = asynchronous && (convolution.is_some() || other.is_some());
    static IDS: AtomicU32 = AtomicU32::new(0);
    let new = Box::new(Stream {
        dsp,
        frames: desc.frames,
        channels: desc.channels,
        status: Box::new(UnsafeCell::new(Status {
            submitted: 0,
            completed: 0,
            reserved: 0,
            result: S_OK,
        })),
        id: IDS.fetch_add(1, Ordering::Relaxed),
        asynchronous,
        in_flight: AtomicU32::new(0),
        work: Mutex::new(Work { convolution, other }),
        spare: Mutex::new(Vec::new()),
    });
    // SAFETY: checked non-null.
    unsafe {
        status.write(new.status.get().cast_const());
        stream.write(Box::into_raw(new));
    }
    S_OK
}

pub extern "system" fn XDspDeactivate(stream: *mut Stream) -> HRESULT {
    if stream.is_null() {
        return E_INVALIDARG;
    }
    // Its blocks still under way on a `cmac-dsp` thread finish first (vodka
    // 6afd6b4, 2026-12-10).
    // SAFETY: made by `XDspActivate`, not yet deactivated.
    wait_until_none(unsafe { &(*stream).in_flight }, "audio DSP: deactivate");
    // SAFETY: made by `XDspActivate`; deactivated once.
    let stream = unsafe { Box::from_raw(stream) };
    // SAFETY: the connection outlives its streams.
    let dsp = unsafe { &*stream.dsp };
    *dsp.active.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
    S_OK
}

/// Submits one block: a convolution stream's is computed on a `cmac-dsp`
/// thread (`CMAC_AUDIO_ASYNC`, vodka 6afd6b4, LarpCity #3858, 2026-12-10)
/// or here, mono 1024-sample ones by cmac's convolution and the others by
/// Mudskipper's; unsupported modes write silence. The ticket completes once
/// the output is written.
pub extern "system" fn XDspSubmitCommand(
    stream: *mut Stream,
    command: *const Command,
    ticket: *mut u32,
) -> HRESULT {
    if stream.is_null() || command.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a stream from `XDspActivate`, the title's command.
    let (s, command) = unsafe { (&*stream, &*command) };
    let status = s.status.get();
    // SAFETY: only the submitting thread writes `submitted`.
    let next = unsafe { std::ptr::read_volatile(&raw const (*status).submitted) }.wrapping_add(1);
    if s.asynchronous {
        wait_for_room(s);
    }
    // The input is copied now: the title may reuse it (or convolve in
    // place) before a `cmac-dsp` thread gets to the block.
    let input = (s.asynchronous && !command.output.is_null() && !command.input.is_null()).then(|| {
        let samples = (s.frames * s.channels) as usize;
        // SAFETY: the title's input block of the stream (`frames` frames of
        // `channels` channels).
        let raw = unsafe { std::slice::from_raw_parts(command.input, samples) };
        let mut block = s.spare.lock().unwrap_or_else(|e| e.into_inner()).pop().unwrap_or_default();
        block.clear();
        block.extend_from_slice(raw);
        block
    });
    let workers = if s.asynchronous { workers() } else { &[] };
    let job = Job {
        stream: s,
        input,
        title_input: command.input,
        gains: command.gains,
        output: command.output,
        ticket: next,
        counted: !workers.is_empty(),
    };
    // SAFETY: the status block is read by title code on other threads.
    unsafe { std::ptr::write_volatile(&raw mut (*status).submitted, next) };
    if !ticket.is_null() {
        // SAFETY: optional out parameter.
        unsafe { ticket.write(next) };
    }
    if workers.is_empty() {
        run(job);
    } else {
        let before = s.in_flight.fetch_add(1, Ordering::AcqRel);
        if before != 0 && LATE.fetch_add(1, Ordering::Relaxed) < 5 {
            tracing::debug!(ticket = next, "audio DSP: a block submitted while its stream's last one was still under way");
        }
        let sent = workers[s.id as usize % workers.len()].send(job);
        if let Err(back) = sent {
            run(back.0);
        }
    }
    S_OK
}

/// Computes one block and completes its ticket (what `XDspSubmitCommand`
/// did inline before vodka 6afd6b4; 2026-12-10). A convolution that panics
/// leaves its block silent, fails it and turns the stream's convolution off.
fn run(job: Job) {
    let Job { stream, input, title_input, gains, output, ticket, counted } = job;
    // SAFETY: a stream outlives its blocks (deactivating waits for them).
    let s = unsafe { &*stream };
    let (frames, channels) = (s.frames as usize, s.channels as usize);
    let samples = frames * channels;
    let mut result = S_OK;
    if !output.is_null() {
        let mut work = s.work.lock().unwrap_or_else(|e| e.into_inner());
        let work = &mut *work;
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // The copy made when it was submitted, or the title's own input
            // where it is submitted (as before).
            let given = |len: usize| -> Option<&[f32]> {
                match input.as_deref() {
                    Some(copied) => Some(&copied[..len.min(copied.len())]),
                    // SAFETY: the title's input block, live while it is
                    // submitted here.
                    None if !title_input.is_null() => Some(unsafe { std::slice::from_raw_parts(title_input, len) }),
                    None => None,
                }
            };
            if let Some(conv) = work.convolution.as_mut()
                && let Some(input) = given(BLOCK_SIZE)
            {
                // SAFETY: mono 1024-sample convolution stream; the title's
                // output holds one `BLOCK_SIZE` block.
                let output = unsafe { std::slice::from_raw_parts_mut(output, BLOCK_SIZE) };
                if reverb_enabled() {
                    conv.process(input, output, gains);
                } else {
                    dry_passthrough(input, output, gains);
                }
            } else if let Some(other) = work.other.as_mut()
                && let Some(input) = given(samples)
            {
                // Kept before the output (it may be the same block) is written.
                other.take(input, frames);
                // SAFETY: the title's output block, `frames` frames of
                // `channels` channels.
                let output = unsafe { std::slice::from_raw_parts_mut(output, samples) };
                other.give(output, frames, channels, Ramp { begin: gains[0], end: gains[1] });
            } else {
                // SAFETY: the title's output buffer holds one block of the stream.
                unsafe { std::ptr::write_bytes(output, 0, samples) };
            }
        }));
        if ran.is_err() {
            tracing::error!("audio DSP: a convolution panicked; its block is silent and the stream's convolution off");
            // SAFETY: as above.
            unsafe { std::ptr::write_bytes(output, 0, samples) };
            (work.convolution, work.other) = (None, None);
            result = E_FAIL;
        }
    }
    if let Some(block) = input {
        let mut spare = s.spare.lock().unwrap_or_else(|e| e.into_inner());
        if spare.len() < SPARE_KEPT {
            spare.push(block);
        }
    }
    let status = s.status.get();
    // SAFETY: the status block is read by title code on other threads; the
    // release fence makes the output samples visible before `completed`.
    unsafe {
        std::ptr::write_volatile(&raw mut (*status).result, result);
        fence(Ordering::Release);
        std::ptr::write_volatile(&raw mut (*status).completed, ticket);
    }
    if counted {
        s.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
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
pub(super) fn test_desc(kind: u32, frames: u32, channels: u32, ir: &[f32]) -> StreamDesc {
    StreamDesc {
        kind,
        options: 0,
        frames,
        channels,
        ir_floats: ir.len() as u32,
        ir: if ir.is_empty() {
            std::ptr::null()
        } else {
            ir.as_ptr()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::fft::{FFT_SIZE, IFFT_SCALE};
    use super::*;

    #[test]
    fn reverb_switch_defaults_on_and_accepts_off_values() {
        assert!(reverb_enabled_value(None));
        assert!(reverb_enabled_value(Some("1")));
        assert!(reverb_enabled_value(Some("true")));
        assert!(!reverb_enabled_value(Some("0")));
        assert!(!reverb_enabled_value(Some("off")));
        assert!(!reverb_enabled_value(Some(" false ")));
    }

    #[test]
    fn dry_bypass_preserves_input_and_gain_ramp() {
        let input = vec![1.0f32; BLOCK_SIZE];
        let mut output = vec![0.0f32; BLOCK_SIZE];
        dry_passthrough(&input, &mut output, [0.25, 0.75]);
        assert!((output[0] - 0.25).abs() < 1e-6);
        assert!((output[BLOCK_SIZE - 1] - (0.25 + 0.5 * 1023.0 / 1024.0)).abs() < 1e-6);
    }

    #[test]
    fn unsupported_modes_output_silence_and_publish_completion() {
        let mut dsp_mem = vec![0u8; 0x1_0000];
        let mut dsp = std::ptr::null_mut();
        let hr = XDspConnectWithMaximumStreamLimit(
            dsp_mem.as_mut_ptr().cast(),
            dsp_mem.len() as u32,
            1,
            4,
            2,
            &mut dsp,
        );
        assert_eq!(hr, S_OK);
        assert!(!dsp.is_null());

        // Upstream's convolution cases left out (the R5-3 merge, 2026-12-07):
        // here those streams go through Mudskipper's convolver (`Other`,
        // `CMAC_DSP_STEREO`, on by default at the user's word), whose own
        // tests check them; only the mode no path takes must be silent.
        // (One case left, so a block, not a loop over one item, as clippy's
        // single_element_loop asks; 2026-12-08.)
        {
            let (kind, frames, channels, ir) = (2, BLOCK_SIZE as u32, 1, &[][..]);
            let desc = test_desc(kind, frames, channels, ir);
            let mut status_ptr = std::ptr::null();
            let mut stream = std::ptr::null_mut();
            assert_eq!(XDspActivate(dsp, &desc, &mut status_ptr, &mut stream), S_OK);
            assert!(!status_ptr.is_null());
            assert!(!stream.is_null());

            let samples = (frames * channels) as usize;
            let input = vec![1.0f32; samples];
            let mut output = vec![1.0f32; samples + 16];
            let cmd = Command {
                gains: [1.0, 1.0],
                input: input.as_ptr(),
                output: output.as_mut_ptr(),
                reserved: 0,
            };
            let mut ticket = 0u32;
            assert_eq!(XDspSubmitCommand(stream, &cmd, &mut ticket), S_OK);
            assert_eq!(ticket, 1);
            assert!(output[..samples].iter().all(|&s| s == 0.0));
            assert!(output[samples..].iter().all(|&s| s == 1.0));

            // SAFETY: `status_ptr` points to the stream's live status block until deactivation.
            let status = unsafe { &*status_ptr };
            assert_eq!(status.submitted, 1);
            assert_eq!(status.completed, 1);
            assert_eq!(status.result, S_OK);

            assert_eq!(XDspDeactivate(stream), S_OK);
        }

        assert_eq!(XDspDisconnect(dsp), S_OK);
    }
    /// From Mudskipper: a stereo response in the DSP's blocks (the left
    /// channel passes, the right delays by 2 and halves), on an interleaved
    /// stereo stream convolved in place, with a fade over the block.
    #[test]
    fn interleaved_stereo_with_a_stereo_response_and_a_ramp() {
        let mut base = vec![0u8; 0x10_0000];
        let mut dsp = std::ptr::null_mut();
        assert_eq!(XDspConnectWithMaximumStreamLimit(base.as_mut_ptr().cast(), 0x10_0000, 24, 8, 2, &mut dsp), S_OK);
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
                    ir[c * per + k * 2 * p + 2 * b + 1] = if b == 0 { 0.0 } else { (gain * a.sin()) as f32 };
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
        let command = Command { gains: [1.0, 0.0], input: block.as_ptr(), output: block.as_mut_ptr(), reserved: 0 };
        let mut ticket = 0;
        assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
        for j in 0..p {
            let scale = 1.0 - j as f32 / p as f32;
            let want_r = if j >= 2 { 0.5 * right(j - 2) } else { 0.0 };
            assert!((block[2 * j] - left(j) * scale).abs() < 1e-3, "left {j}");
            assert!((block[2 * j + 1] - want_r * scale).abs() < 1e-3, "right {j}");
        }
        assert_eq!(XDspDeactivate(stream), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }

    #[test]
    fn active_mono_convolution_runs_through_submit_command() {
        let mut dsp_mem = vec![0u8; 0x1_0000];
        let mut dsp = std::ptr::null_mut();
        assert_eq!(
            XDspConnectWithMaximumStreamLimit(
                dsp_mem.as_mut_ptr().cast(),
                dsp_mem.len() as u32,
                1,
                4,
                2,
                &mut dsp,
            ),
            S_OK
        );

        let mut ir = vec![0.0f32; FFT_SIZE];
        ir[2 * 4] = 1.0;
        let desc = test_desc(CONVOLUTION, BLOCK_SIZE as u32, 1, &ir);
        let mut status_ptr = std::ptr::null();
        let mut stream = std::ptr::null_mut();
        assert_eq!(XDspActivate(dsp, &desc, &mut status_ptr, &mut stream), S_OK);

        let mut input = vec![0.0f32; BLOCK_SIZE];
        input[0] = 1.0;
        let mut output = vec![0.0f32; BLOCK_SIZE];
        let cmd = Command {
            gains: [0.25, 0.75],
            input: input.as_ptr(),
            output: output.as_mut_ptr(),
            reserved: 0,
        };
        let mut ticket = 0u32;
        assert_eq!(XDspSubmitCommand(stream, &cmd, &mut ticket), S_OK);
        assert_eq!(ticket, 1);

        // SAFETY: `status_ptr` points to the stream's live status block until deactivation.
        let status = unsafe { &*status_ptr };
        assert_eq!(
            (status.submitted, status.completed, status.result),
            (1, 1, S_OK)
        );

        for (i, &sample) in output.iter().enumerate() {
            let n = (BLOCK_SIZE + i) as f32;
            let gain = 0.25 + 0.5 * (i as f32 / BLOCK_SIZE as f32);
            let expected = 2.0
                * (2.0 * std::f32::consts::PI * 4.0 * n / FFT_SIZE as f32).cos()
                * IFFT_SCALE
                * gain;
            assert!(
                (sample - expected).abs() < 1e-5,
                "sample {i}: {sample} vs {expected}"
            );
        }

        assert_eq!(XDspDeactivate(stream), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }

    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6afd6b4, LarpCity
    /// #3858 (2026-12-10): blocks computed on the `cmac-dsp` threads give
    /// what they give where they are submitted, in order, each ticket
    /// completing once its output is written; the input is copied when the
    /// block is submitted, so the title may convolve in place or reuse it.
    #[test]
    fn asynchronous_blocks_match_the_ones_computed_in_place() {
        let mut dsp_mem = vec![0u8; 0x1_0000];
        let mut dsp = std::ptr::null_mut();
        assert_eq!(XDspConnectWithMaximumStreamLimit(dsp_mem.as_mut_ptr().cast(), 0x1_0000, 1, 4, 2, &mut dsp), S_OK);
        let mut ir = vec![0.0f32; FFT_SIZE];
        ir[2 * 4] = 1.0;
        ir[2 * 9 + 1] = 0.5;
        let desc = test_desc(CONVOLUTION, BLOCK_SIZE as u32, 1, &ir);
        let mut streams = [(std::ptr::null(), std::ptr::null_mut()); 2];
        for (asynchronous, (status, stream)) in [false, true].into_iter().zip(streams.iter_mut()) {
            assert_eq!(activate(dsp, &desc, status, stream, asynchronous), S_OK);
        }
        let block = |n: usize| -> Vec<f32> { (0..BLOCK_SIZE).map(|i| (((n * BLOCK_SIZE + i) % 37) as f32 - 18.0) / 40.0).collect() };
        for n in 0..6 {
            let mut outputs = [vec![0.0f32; BLOCK_SIZE], block(n)];
            let mut tickets = [0u32; 2];
            for (k, (_, stream)) in streams.iter().enumerate() {
                let input = block(n);
                // The second stream convolves in place, the first apart.
                let input_ptr = if k == 1 { outputs[1].as_ptr() } else { input.as_ptr() };
                let cmd = Command { gains: [0.5, 1.0], input: input_ptr, output: outputs[k].as_mut_ptr(), reserved: 0 };
                assert_eq!(XDspSubmitCommand(*stream, &cmd, &mut tickets[k]), S_OK);
            }
            assert_eq!(tickets, [n as u32 + 1; 2]);
            let status = streams[1].0;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            // SAFETY: the stream's live status block, which the `cmac-dsp`
            // thread writes: read as the title reads it.
            while unsafe { std::ptr::read_volatile(&raw const (*status).completed) } != tickets[1] {
                assert!(std::time::Instant::now() < deadline, "block {n} not completed after 10 s");
                std::thread::yield_now();
            }
            fence(Ordering::Acquire);
            // SAFETY: as above; written before `completed`.
            assert_eq!(unsafe { std::ptr::read_volatile(&raw const (*status).result) }, S_OK);
            // (The `cmac-dsp` thread flushes denormals to zero: a tolerance.)
            for (i, (a, b)) in outputs[0].iter().zip(&outputs[1]).enumerate() {
                assert!((a - b).abs() < 1e-5, "block {n} sample {i}: {a} where computed, {b} on the thread");
            }
        }
        for (_, stream) in streams {
            assert_eq!(XDspDeactivate(stream), S_OK);
        }
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }

    /// A connection disconnected before its streams are deactivated is kept
    /// for them (vodka 6afd6b4, 2026-12-10).
    #[test]
    fn disconnecting_before_deactivating_keeps_the_connection() {
        let mut dsp_mem = vec![0u8; 0x1_0000];
        let mut dsp = std::ptr::null_mut();
        assert_eq!(XDspConnectWithMaximumStreamLimit(dsp_mem.as_mut_ptr().cast(), 0x1_0000, 1, 4, 2, &mut dsp), S_OK);
        let desc = test_desc(2, BLOCK_SIZE as u32, 1, &[]);
        let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
        assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
        // Still there: the stream's deactivation counts on it.
        assert_eq!(XDspDeactivate(stream), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }
}

/// Sizes and offsets matching GDK `xdspaudio.h`.
#[cfg(test)]
mod abi {
    use super::*;

    #[test]
    fn layouts_match_the_console() {
        assert_layout!(StreamDesc, 28, {
            kind: 0,
            options: 4,
            frames: 8,
            channels: 12,
            ir_floats: 16,
            ir: 20,
        });
        assert_layout!(Status, 16, {
            submitted: 0,
            completed: 4,
            reserved: 8,
            result: 12,
        });
        assert_layout!(Command, 32, {
            gains: 0,
            input: 8,
            output: 16,
            reserved: 24,
        });
    }
}
