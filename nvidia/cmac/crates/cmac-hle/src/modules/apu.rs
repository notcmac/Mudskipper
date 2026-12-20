//! The console's audio decoder (`xapu.dll`): Opus packets in, float PCM out,
//! and its sample-rate converter (Opus decoded then converted, or float PCM
//! converted), driven by a pitch that ramps toward a target.
//!
//! A title connects once for one kind of processing, gets a block of memory
//! for its packets and output, and then queues per-stream commands
//! (activate, process, reset, deactivate) and dequeues one result per
//! command. The order of results is the order of commands.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6afd6b4, LarpCity #3858
//! (2026-12-10): with `CMAC_AUDIO_ASYNC` (on unless `0`) each command is
//! decoded on one of 1 to 4 `cmac-apu` threads of their own (above the
//! render and translator threads), not on the title's real-time mixer
//! thread, so a slow packet no longer makes the mixer miss its deadline
//! (crackle). A stream's commands all go to the same thread, in order; a
//! result is dequeued once it is done, and the title polls for it as it
//! does on the console. `CMAC_AUDIO_ASYNC=0`: decoded when queued, as before.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::alloc::Layout;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
// (vodka 6afd6b4, 2026-12-10: the result slots and the worker threads.)
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};

use opus_pure::OpusDecoder;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};

use super::xasync::E_INVALIDARG;
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleModule, hle_export};

/// A command that panicked on a worker (vodka 6afd6b4, 2026-12-10).
const E_FAIL: HRESULT = 0x8000_4005_u32 as i32;
const E_NOTIMPL: HRESULT = 0x8000_4001_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;
const QUEUE_FULL: HRESULT = 0x8AC8_1000_u32 as i32;
/// No result yet, which titles poll for.
pub(crate) const PENDING_RESULTS: HRESULT = 0x8AC8_1001_u32 as i32;
const INVALID_COMMAND: HRESULT = 0x8AC8_1002_u32 as i32;
const INVALID_STREAM: HRESULT = 0x8AC8_1003_u32 as i32;
const ALREADY_ACTIVE: HRESULT = 0x8AC8_1005_u32 as i32;
const BAD_PACKET: HRESULT = 0x8AC8_1008_u32 as i32;

/// Processing kinds (`XApuProcessType`).
const DECODE_OPUS: u32 = 1;
const DECODE_CONVERT_OPUS: u32 = 2;
const CONVERT_PCM: u32 = 3;

const ACTIVATE: u32 = 1;
const DEACTIVATE: u32 = 2;
const PROCESS: u32 = 3;
const NOTIFY: u32 = 4;
const RESET: u32 = 5;

/// Command options: signal the connection's event when the result is ready;
/// give out converted frames without waiting for a whole output; (with a
/// reset) reset the decoder only.
const SIGNAL: u32 = 1;
const FLUSH: u32 = 2;
const RESET_DECODER: u32 = 4;
/// Connect options.
const DEINTERLEAVED_INPUT: u32 = 2;
const DEINTERLEAVED_OUTPUT: u32 = 4;
const RESULT_EVENT: u32 = 8;

/// The longest Opus packet duration at 48 kHz (120 ms).
const MAX_FRAMES: usize = 5760;

#[repr(C)]
pub struct ConnectInput {
    process: u32,
    streams: u32,
    commands_per_stream: u32,
    memory: u32,
    frames_per_output: u32,
    options: u32,
}

#[repr(C)]
pub struct ConnectOutput {
    memory: *mut c_void,
    result_event: HANDLE,
}

/// What every command starts with, and what its result echoes.
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct CommandId {
    kind: u32,
    stream: u32,
    sequence: u32,
    options: u32,
    context: u64,
}

#[repr(C, packed)]
struct Activate {
    id: CommandId,
    channels: u32,
    init_length: u32,
    init: *const c_void,
    start_pitch: f32,
    processing_length: u32,
    processing: *mut c_void,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Process {
    id: CommandId,
    pitch_ramp: f32,
    target_pitch: f32,
    first_frame: u32,
    frame_count: u32,
    input_length: u32,
    input: *const u8,
    output_length: u32,
    output: *mut u8,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct ApuResult {
    id: CommandId,
    state: u32,
    state_data: u64,
    usec: u64,
    error: HRESULT,
    frames: u32,
    output_length: u32,
    output: *mut u8,
    pitch: f32,
    input_length: u32,
    input: *const u8,
}

// SAFETY: the raw pointers are title addresses carried through, never
// dereferenced after the result is made.
unsafe impl Send for ApuResult {}

pub struct Connection {
    memory: *mut u8,
    layout: Layout,
    per_stream: u32,
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6afd6b4, LarpCity #3858:
    // whether this connection's commands run on the `cmac-apu` threads
    // (`CMAC_AUDIO_ASYNC`), and the part of it those threads share: its
    // streams, its event and the counts disconnecting waits for (2026-12-10).
    asynchronous: bool,
    shared: Arc<Shared>,
    state: Mutex<State>,
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 682324b, from the Bandaid
/// LarpCity fork: an Opus decoder, libopus 1.5.2 (`third-party/opus-1.5.2`,
/// faster) unless `CMAC_OPUS=pure` asks for opus-pure as before (2026-12-10).
enum Decoder {
    Lib(cmac_opus::Decoder),
    /// (Boxed: opus-pure's decoder is 10 KB, libopus's a pointer.)
    Pure(Box<OpusDecoder>),
}

/// Whether Opus packets are decoded with libopus (`CMAC_OPUS`, on unless
/// `pure`, `opus-pure` or `0`; vodka 682324b, 2026-12-10). Read once.
fn use_libopus() -> bool {
    static USE: OnceLock<bool> = OnceLock::new();
    *USE.get_or_init(|| {
        let on = !matches!(std::env::var("CMAC_OPUS").as_deref().map(str::trim), Ok("pure" | "opus-pure" | "0"));
        tracing::info!(libopus = on, "audio decoder: Opus packets decoded with libopus 1.5.2 (CMAC_OPUS=pure: opus-pure)");
        on
    })
}

impl Decoder {
    fn new(rate: u32, channels: usize) -> Option<Decoder> {
        if use_libopus() {
            cmac_opus::Decoder::new(rate, channels).ok().map(Decoder::Lib)
        } else {
            OpusDecoder::new(rate as i32, channels).ok().map(|d| Decoder::Pure(Box::new(d)))
        }
    }

    fn channels(&self) -> usize {
        match self {
            Decoder::Lib(d) => d.channels(),
            Decoder::Pure(d) => d.channels(),
        }
    }

    fn reset_state(&mut self) {
        match self {
            Decoder::Lib(d) => {
                let _ = d.reset_state();
            }
            Decoder::Pure(d) => {
                let _ = d.reset_state();
            }
        }
    }

    /// The frames per channel decoded into `pcm`, or `None` for a packet
    /// that did not decode.
    fn decode(&mut self, packet: &[u8], max_frames: usize, pcm: &mut [f32]) -> Option<usize> {
        match self {
            Decoder::Lib(d) => d.decode(packet, max_frames, pcm).ok(),
            Decoder::Pure(d) => d.decode(packet, max_frames, pcm).ok(),
        }
    }
}

/// What a connection's commands share with the threads that run them (vodka
/// 6afd6b4, LarpCity #3858, 2026-12-10).
struct Shared {
    /// The result event (a `HANDLE`, kept as a number to cross threads); 0
    /// without one.
    event: usize,
    options: u32,
    /// `XApuProcessType`, and the frames of each converted output.
    process: u32,
    chunk: usize,
    streams: Vec<Mutex<Option<Stream>>>,
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) b766927, from GIMZZY
    /// v3.0.0: decoders of deactivated streams, reused by the next
    /// activation of their channel count instead of made anew on the title's
    /// thread (2026-12-10).
    spare: Mutex<Vec<Decoder>>,
    /// Commands queued and not yet run: disconnecting waits for them.
    in_flight: AtomicU32,
    /// Signalled results done and not yet dequeued (LarpCity `#3858`).
    owed: AtomicU32,
}

impl Shared {
    /// The key of the connection's lines in the voice log: this block's
    /// address, one per connection (vodka 6afd6b4, 2026-12-10).
    #[cfg(feature = "diagnostics")]
    fn key(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }
}

struct State {
    /// Results not yet dequeued, per stream.
    queued: Vec<u32>,
    /// From vodka 6afd6b4 (2026-12-10): each result in its own slot, done
    /// once the command has run (at once without `CMAC_AUDIO_ASYNC`).
    results: VecDeque<Arc<Slot>>,
    /// Dequeued slots, filled again by a later command when nothing else holds them
    /// (tequila, recompdev/tequila, GPL-3.0, 7850bca, 2026-12-20).
    free: Vec<Arc<Slot>>,
    commands: u32,
    dequeued: u32,
}

/// One command's result, filled by the thread that runs it (vodka 6afd6b4,
/// 2026-12-10).
struct Slot {
    signal: bool,
    done: AtomicBool,
    result: Mutex<ApuResult>,
}

impl Slot {
    fn is_done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }
}

/// A command as queued (vodka 6afd6b4, 2026-12-10).
enum Command {
    Activate { channels: u32, start_pitch: f32 },
    Deactivate,
    Reset { decoder_only: bool },
    Notify,
    Process(Process),
}

/// A command on its way to a `cmac-apu` thread (vodka 6afd6b4, 2026-12-10).
struct Job {
    shared: Arc<Shared>,
    stream: usize,
    signal: bool,
    /// Wake the title for results owed (asynchronous runs only).
    wake_owed: bool,
    command: Command,
    slot: Arc<Slot>,
}

// SAFETY: `Process` carries title buffer addresses in connection memory,
// which lives until disconnecting has seen `shared.in_flight` reach zero.
unsafe impl Send for Job {}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6afd6b4, LarpCity #3858:
/// whether Opus decoding and the DSP's convolutions (`dsp.rs`) run on their
/// own threads (`CMAC_AUDIO_ASYNC`, on unless `0`; tests run them where they
/// are queued). Read once (2026-12-10).
pub(crate) fn asynchronous() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !cfg!(test) && std::env::var("CMAC_AUDIO_ASYNC").map_or(true, |v| v.trim() != "0");
        tracing::info!(on, "audio: Opus decoding and DSP convolution on threads of their own (CMAC_AUDIO_ASYNC)");
        on
    })
}

/// Worker threads for `cpus` processors: one per `per`, 1 to `most` (vodka
/// 6afd6b4, 2026-12-10).
pub(crate) fn threads_for(cpus: usize, per: usize, most: usize) -> usize {
    (cpus / per).clamp(1, most)
}

/// The `cmac-apu` threads: one per four processors, 1 to 4.
fn threads() -> usize {
    threads_for(std::thread::available_parallelism().map_or(4, |n| n.get()), 4, 4)
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6afd6b4, 43d60e8 and
/// f57e5a4 (v0.5.1): an audio worker runs at `THREAD_PRIORITY_HIGHEST` on
/// every processor, so the render and translator threads never preempt it
/// (v0.5.0 had lowered it on 12 threads or fewer, and audio crackled), with
/// denormal floats flushed to zero (`CMAC_DENORMALS`) (2026-12-10).
pub(crate) fn raise_audio_worker() {
    super::placement::console_float_mode();
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
    // SAFETY: this thread's own pseudo handle.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
}

/// The `cmac-apu` threads' queues, started on the first asynchronous
/// command; empty if none would start, and the commands then run where they
/// are queued (vodka 6afd6b4; a refused start is logged, not a panic on the
/// title's thread, 2026-12-10).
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
            let spawned = std::thread::Builder::new().name(format!("cmac-apu-{i}")).spawn(move || {
                raise_audio_worker();
                while let Ok(job) = rx.recv() {
                    run(job);
                }
            });
            match spawned {
                Ok(_) => workers.push(tx),
                Err(error) => tracing::warn!(%error, "audio decoder: a cmac-apu thread did not start"),
            }
        }
        tracing::info!(threads = workers.len(), "audio decoder: cmac-apu threads (CMAC_AUDIO_ASYNC)");
        workers
    })
}

thread_local! {
    /// Each thread's Opus decode scratch (vodka 6afd6b4, 2026-12-10).
    static PCM: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
}

/// Runs one command and publishes its result (vodka 6afd6b4, LarpCity #3858,
/// 2026-12-10): a command that panics deactivates its stream and fails.
fn run(job: Job) {
    let Job { shared, stream, signal, wake_owed, command, slot } = job;
    let before = *slot.result.lock().unwrap_or_else(|e| e.into_inner());
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute(&shared, stream, command, before)));
    let result = ran.unwrap_or_else(|_| {
        tracing::error!(stream, "audio decoder: a command panicked; its stream is deactivated");
        *shared.streams[stream].lock().unwrap_or_else(|e| e.into_inner()) = None;
        ApuResult { error: E_FAIL, ..before }
    });
    report(&result.id, shared.process, &result);
    *slot.result.lock().unwrap_or_else(|e| e.into_inner()) = result;
    if signal {
        shared.owed.fetch_add(1, Ordering::AcqRel);
    }
    slot.done.store(true, Ordering::Release);
    // A signalled result can be done behind one that is not (another
    // stream's thread): the title's wait then ends on a result it cannot
    // take yet, so each later completion wakes it again while one is owed.
    if shared.event != 0 && (signal || (wake_owed && shared.owed.load(Ordering::Acquire) != 0)) {
        // SAFETY: our event, closed only once `in_flight` reaches zero.
        unsafe { SetEvent(shared.event as HANDLE) };
    }
    shared.in_flight.fetch_sub(1, Ordering::AcqRel);
}

/// One command on its stream (what `XApuEnqueueCommand` did inline before
/// vodka 6afd6b4; 2026-12-10).
fn execute(shared: &Shared, stream: usize, command: Command, before: ApuResult) -> ApuResult {
    let mut result = before;
    // Each command takes the stream's lock for itself, so a Deactivate gives
    // its decoder back with it released and a notification takes none
    // (tequila, recompdev/tequila, GPL-3.0, 7850bca, 2026-12-20).
    let lock_stream = || shared.streams[stream].lock().unwrap_or_else(|e| e.into_inner());
    match command {
        Command::Activate { channels, start_pitch } => {
            let mut slot = lock_stream();
            tracing::debug!(stream, channels, process = shared.process, "audio stream activated");
            result.error = if slot.is_some() {
                ALREADY_ACTIVE
            } else {
                match Stream::new(shared.process, channels, start_pitch, &shared.spare) {
                    Some(s) => {
                        *slot = Some(s);
                        S_OK
                    }
                    None => {
                        tracing::warn!(stream, channels, process = shared.process, "audio decoder: a stream of these channels is not taken");
                        E_INVALIDARG
                    }
                }
            };
        }
        Command::Deactivate => {
            // The decoder goes back to the pool (GIMZZY v3.0.0, vodka b766927).
            // The stream's lock is let go before the spare decoders' is taken.
            let old = lock_stream().take();
            if let Some(Stream { decoder: Some(d), .. }) = old {
                let mut spare = shared.spare.lock().unwrap_or_else(|e| e.into_inner());
                if spare.len() < shared.streams.len() * 2 {
                    spare.push(d);
                }
            }
            #[cfg(feature = "diagnostics")]
            opus_log(shared.key(), stream, None);
        }
        Command::Reset { decoder_only } => {
            if let Some(s) = lock_stream().as_mut() {
                s.reset(decoder_only);
            }
        }
        Command::Notify => {}
        Command::Process(command) => {
            let mut slot = lock_stream();
            PCM.with_borrow_mut(|pcm| match slot.as_mut() {
                Some(Stream { decoder: Some(d), converter: None }) => process(d, shared.options, &command, pcm, &mut result),
                Some(s) => s.convert(shared.options, shared.chunk, &command, pcm, &mut result),
                None => result.error = INVALID_STREAM,
            });
            #[cfg(feature = "diagnostics")]
            opus_log(shared.key(), stream, Some(result.frames));
        }
    }
    result
}

fn lock(c: &Connection) -> std::sync::MutexGuard<'_, State> {
    c.state.lock().unwrap_or_else(|e| e.into_inner())
}

pub extern "system" fn XApuConnect(
    input: *const ConnectInput,
    output: *mut ConnectOutput,
    handle: *mut *mut Connection,
) -> HRESULT {
    connect(input, output, handle, asynchronous())
}

/// [`XApuConnect`], its commands run on the `cmac-apu` threads or where
/// they are queued (vodka 6afd6b4; apart so a test can ask for either,
/// 2026-12-10).
fn connect(
    input: *const ConnectInput,
    output: *mut ConnectOutput,
    handle: *mut *mut Connection,
    asynchronous: bool,
) -> HRESULT {
    if input.is_null() || output.is_null() || handle.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null.
    let input = unsafe { &*input };
    if !(1..=500).contains(&input.streams)
        || !(1..=16).contains(&input.commands_per_stream)
        || input.memory == 0
    {
        return E_INVALIDARG;
    }
    // Converted outputs come in one of these sizes; decoding alone has none.
    match (input.process, input.frames_per_output) {
        (DECODE_OPUS, 0) => {}
        (DECODE_CONVERT_OPUS | CONVERT_PCM, 256 | 480 | 512 | 960 | 1024) => {}
        (DECODE_OPUS | DECODE_CONVERT_OPUS | CONVERT_PCM, _) => return E_INVALIDARG,
        (process, _) => {
            tracing::warn!(process, "audio decoder: unknown processing kind");
            return E_NOTIMPL;
        }
    }
    let Ok(layout) = Layout::from_size_align(input.memory as usize, 16) else {
        return E_INVALIDARG;
    };
    // SAFETY: non-zero size.
    let memory = unsafe { std::alloc::alloc_zeroed(layout) };
    if memory.is_null() {
        return E_OUTOFMEMORY;
    }
    let event = if input.options & RESULT_EVENT != 0 {
        // SAFETY: plain auto-reset event, no name.
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if event.is_null() {
            // SAFETY: allocated above with `layout`.
            unsafe { std::alloc::dealloc(memory, layout) };
            return E_OUTOFMEMORY;
        }
        event
    } else {
        std::ptr::null_mut()
    };
    let streams = input.streams as usize;
    tracing::info!(
        streams,
        memory = input.memory,
        options = input.options,
        asynchronous,
        "audio decoder connected"
    );
    let connection = Box::new(Connection {
        memory,
        layout,
        per_stream: input.commands_per_stream,
        asynchronous,
        shared: Arc::new(Shared {
            event: event as usize,
            options: input.options,
            process: input.process,
            chunk: input.frames_per_output as usize,
            streams: (0..streams).map(|_| Mutex::new(None)).collect(),
            // Each stream may leave a mono and a stereo decoder (GIMZZY
            // v3.0.0, vodka b766927, 2026-12-10).
            spare: Mutex::new(Vec::with_capacity(streams * 2)),
            in_flight: AtomicU32::new(0),
            owed: AtomicU32::new(0),
        }),
        state: Mutex::new(State {
            queued: vec![0; streams],
            // Room for every result the title may have queued at once
            // (GIMZZY v3.0.0, vodka b766927, 2026-12-10).
            results: VecDeque::with_capacity(streams * input.commands_per_stream as usize),
            free: Vec::with_capacity(streams * input.commands_per_stream as usize),
            commands: 0,
            dequeued: 0,
        }),
    });
    let raw = Box::into_raw(connection);
    // SAFETY: checked non-null.
    unsafe {
        output.write(ConnectOutput {
            memory: memory.cast(),
            result_event: event,
        });
        handle.write(raw);
    }
    S_OK
}

pub extern "system" fn XApuDisconnect(handle: *mut Connection) -> HRESULT {
    if handle.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: made by `XApuConnect`; disconnected once.
    let connection = unsafe { Box::from_raw(handle) };
    // Commands still running on the `cmac-apu` threads use the memory and
    // the event (vodka 6afd6b4, 2026-12-10).
    super::dsp::wait_until_none(&connection.shared.in_flight, "audio decoder: disconnect");
    if connection.shared.event != 0 {
        // SAFETY: our event.
        unsafe { CloseHandle(connection.shared.event as HANDLE) };
    }
    // SAFETY: allocated in `XApuConnect` with this layout.
    unsafe { std::alloc::dealloc(connection.memory, connection.layout) };
    S_OK
}

pub extern "system" fn XApuEnqueueCommand(
    handle: *mut Connection,
    command: *const CommandId,
    total: *mut u32,
) -> HRESULT {
    if handle.is_null() || command.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a connection from `XApuConnect`; every command starts with an id.
    let (connection, id) = unsafe { (&*handle, command.read_unaligned()) };
    let stream = id.stream as usize;
    if stream >= connection.shared.streams.len() {
        return INVALID_STREAM;
    }
    // The command is read now: the title may reuse its own copy once this
    // returns (vodka 6afd6b4, 2026-12-10).
    let parsed = match id.kind {
        ACTIVATE => {
            // SAFETY: an activate command is this struct.
            let activate = unsafe { command.cast::<Activate>().read_unaligned() };
            Some(Command::Activate { channels: activate.channels, start_pitch: activate.start_pitch })
        }
        DEACTIVATE => Some(Command::Deactivate),
        RESET => Some(Command::Reset { decoder_only: id.options & RESET_DECODER != 0 }),
        NOTIFY => Some(Command::Notify),
        // SAFETY: a process command is this struct.
        PROCESS => Some(Command::Process(unsafe { command.cast::<Process>().read_unaligned() })),
        _ => None,
    };
    let signal = id.options & SIGNAL != 0;
    let fresh = Slot {
        signal,
        done: AtomicBool::new(false),
        result: Mutex::new(ApuResult {
            id,
            state: 0,
            state_data: 0,
            usec: 0,
            error: S_OK,
            frames: 0,
            output_length: 0,
            output: std::ptr::null_mut(),
            pitch: 1.0,
            input_length: 0,
            input: std::ptr::null(),
        }),
    };
    let (commands, parsed, idle, slot) = {
        let mut state = lock(connection);
        if state.queued[stream] >= connection.per_stream {
            return QUEUE_FULL;
        }
        let Some(parsed) = parsed else {
            return INVALID_COMMAND;
        };
        // Every earlier command of this stream dequeued, so run.
        let idle = state.queued[stream] == 0;
        state.queued[stream] += 1;
        state.commands = state.commands.wrapping_add(1);
        // A dequeued slot is filled again only where no late worker still holds it (Arc::get_mut),
        // so a command allocates nothing in the steady state (tequila 7850bca).
        let slot = if let Some(mut slot) = state.free.pop()
            && let Some(old) = Arc::get_mut(&mut slot)
        {
            *old = fresh;
            slot
        } else {
            Arc::new(fresh)
        };
        state.results.push_back(Arc::clone(&slot));
        (state.commands, parsed, idle, slot)
    };
    // A notification on a stream with nothing outstanding needs no stream
    // state and passes no decode: it runs here, without a worker's wake
    // (tequila, recompdev/tequila, GPL-3.0, 7850bca). The connection's
    // result queue still keeps the order across streams.
    let inline_notify = idle && matches!(parsed, Command::Notify);
    if !total.is_null() {
        // SAFETY: optional out parameter.
        unsafe { total.write(commands) };
    }
    connection.shared.in_flight.fetch_add(1, Ordering::AcqRel);
    let job = Job {
        shared: Arc::clone(&connection.shared),
        stream,
        signal,
        wake_owed: connection.asynchronous,
        command: parsed,
        slot,
    };
    let workers = if connection.asynchronous && !inline_notify { workers() } else { &[] };
    if workers.is_empty() {
        run(job);
    } else {
        // A stream's commands all go to one thread, so they run in order.
        let sent = workers[stream % workers.len()].send(job);
        if let Err(back) = sent {
            run(back.0);
        }
    }
    S_OK
}

/// The first commands of each outcome are logged (CodeFloe #243: music silent while voices and
/// effects play, with nothing in the log): the first packet decoded, and the first 16 refused
/// with what they were.
fn report(id: &CommandId, process: u32, result: &ApuResult) {
    static DECODED: AtomicBool = AtomicBool::new(false);
    static REFUSED: AtomicU32 = AtomicU32::new(0);
    let (kind, stream, error) = (id.kind, id.stream, result.error);
    let (frames, bytes, input) = (result.frames, result.input_length, result.input);
    if error == S_OK {
        if kind == PROCESS && frames > 0 && !DECODED.swap(true, Ordering::Relaxed) {
            tracing::info!(process, frames, bytes, "audio decoder: first packet decoded");
        }
        return;
    }
    if REFUSED.fetch_add(1, Ordering::Relaxed) >= 16 {
        return;
    }
    let head: Vec<u8> = if input.is_null() || bytes == 0 {
        Vec::new()
    } else {
        // SAFETY: the title's input in its connection memory, as decoded above.
        unsafe { std::slice::from_raw_parts(input, (bytes as usize).min(8)) }.to_vec()
    };
    tracing::warn!(
        kind,
        stream,
        process,
        error = format_args!("{error:#x}"),
        bytes,
        head = format_args!("{head:02x?}"),
        "audio decoder: command refused (the first 16 are logged)"
    );
}

/// An active stream: its Opus decoder (decoding kinds) and its converter
/// (converting kinds).
struct Stream {
    decoder: Option<Decoder>,
    converter: Option<Converter>,
}

impl Stream {
    /// A stream of `channels` for `process`; its decoder from the pool of
    /// deactivated streams' when one of its channels is there (GIMZZY
    /// v3.0.0, vodka b766927, 2026-12-10).
    fn new(process: u32, channels: u32, start_pitch: f32, spare: &Mutex<Vec<Decoder>>) -> Option<Stream> {
        if !(1..=2).contains(&channels) {
            return None;
        }
        let channels = channels as usize;
        let decoder = match process {
            CONVERT_PCM => None,
            _ => {
                let reused = {
                    let mut spare = spare.lock().unwrap_or_else(|e| e.into_inner());
                    spare.iter().rposition(|d| d.channels() == channels).map(|at| spare.swap_remove(at))
                };
                Some(match reused {
                    Some(mut d) => {
                        d.reset_state();
                        d
                    }
                    None => Decoder::new(48_000, channels)?,
                })
            }
        };
        let converter = (process != DECODE_OPUS).then(|| Converter::new(channels, start_pitch));
        Some(Stream { decoder, converter })
    }

    /// Back to as activated: the decoder and the converter, or with
    /// `XApuCommandOptions::Decoder` the decoder only.
    fn reset(&mut self, decoder_only: bool) {
        if let Some(d) = &mut self.decoder {
            d.reset_state();
        }
        if let Some(c) = &mut self.converter
            && !decoder_only
        {
            c.reset();
        }
    }

    /// One command of a converting kind: its frames (an Opus packet decoded,
    /// from `first_frame` on and at most `frame_count`, or the title's float
    /// PCM) go into the converter, and a whole output of converted frames
    /// comes out once there is one (all there is, with `Flush`).
    // (The connection's options and output size passed in, not the
    // connection: it runs on a `cmac-apu` thread, vodka 6afd6b4, 2026-12-10.)
    fn convert(
        &mut self,
        options: u32,
        chunk: usize,
        command: &Process,
        pcm: &mut Vec<f32>,
        result: &mut ApuResult,
    ) {
        let Some(converter) = &mut self.converter else {
            result.error = INVALID_STREAM;
            return;
        };
        let channels = converter.channels;
        let (input, input_length) = (command.input, command.input_length);
        let (output, output_length) = (command.output, command.output_length);
        (result.input, result.input_length, result.output) = (input, input_length, output);
        if output.is_null() || (input_length > 0 && input.is_null()) {
            result.error = E_INVALIDARG;
            return;
        }
        let mut silent_used = None;
        if input_length > 0 {
            // SAFETY: non-null `input` in the title's connection memory with `input_length > 0`.
            let bytes = unsafe { std::slice::from_raw_parts(input, input_length as usize) };
            match &mut self.decoder {
                Some(decoder) => {
                    let Some(kept) = decode_into_scratch(
                        decoder,
                        bytes,
                        pcm,
                        command.first_frame,
                        command.frame_count as usize,
                    ) else {
                        result.error = BAD_PACKET;
                        return;
                    };
                    converter.input.extend_from_slice(kept);
                }
                None => {
                    let chunks = bytes.as_chunks::<4>().0;
                    let count = chunks.len() / channels;
                    if count != 0
                        && converter.can_append_silence(command.target_pitch)
                        && bytes[..count * channels * 4].iter().all(|&byte| byte == 0)
                    {
                        // A unity-rate all-zero run has exactly one frame of
                        // lookahead, even across commands: kept as a count of
                        // zero frames until given out or flushed, with no
                        // conversion (tequila, recompdev/tequila, GPL-3.0,
                        // 7850bca, 2026-12-20).
                        let used = converter.input_frames() + count - 1;
                        converter.input.clear();
                        converter.input_head = 0;
                        converter.input.resize(channels, 0.0);
                        converter.silent_frames += used;
                        silent_used = Some(used);
                    } else if options & DEINTERLEAVED_INPUT != 0 && channels == 2 {
                        converter.input.reserve(count * channels);
                        for i in 0..count {
                            converter.input.push(f32::from_le_bytes(chunks[i]));
                            converter.input.push(f32::from_le_bytes(chunks[count + i]));
                        }
                    } else {
                        converter.input.extend(
                            chunks[..count * channels]
                                .iter()
                                .map(|b| f32::from_le_bytes(*b)),
                        );
                    }
                }
            }
        }
        let used_here = silent_used.unwrap_or_else(|| {
            let total_input_frames = converter.input_frames();
            converter.run(command.target_pitch, command.pitch_ramp).min(total_input_frames)
        });

        let deinterleaved = options & DEINTERLEAVED_OUTPUT != 0 && channels == 2;
        let ready = converter.silent_frames + converter.output.len() / channels;
        let flush = command.id.options & FLUSH != 0;
        let mut give = if ready >= chunk { chunk } else if flush { ready } else { 0 };
        // Room: a deinterleaved output has its second channel at `chunk`.
        let room = output_length as usize / 4;
        give = give.min(if deinterleaved { room.saturating_sub(chunk).min(chunk) } else { room / channels });
        // SAFETY: inside the title's output buffer of `output_length` bytes
        // (checked against `room` above), written as bytes: it need not be
        // aligned.
        let write = |at: usize, v: f32| unsafe { output.add(at * 4).cast::<[u8; 4]>().write_unaligned(v.to_le_bytes()) };
        // The zero frames kept come first (tequila 7850bca).
        let zeros = give.min(converter.silent_frames);
        converter.silent_frames -= zeros;
        if zeros != 0 {
            // SAFETY: the same room as `write`. Any gap before the second
            // channel of a short deinterleaved flush is left untouched.
            unsafe {
                if deinterleaved {
                    output.write_bytes(0, zeros * 4);
                    output.add(chunk * 4).write_bytes(0, zeros * 4);
                } else {
                    output.write_bytes(0, zeros * channels * 4);
                }
            }
        }
        let rest = give - zeros;
        if deinterleaved {
            let mut out = converter.output.drain(..rest * 2);
            for i in 0..rest {
                if let (Some(l), Some(r)) = (out.next(), out.next()) {
                    write(zeros + i, l);
                    write(chunk + zeros + i, r);
                }
            }
        } else {
            for (i, sample) in converter.output.drain(..rest * channels).enumerate() {
                write(zeros * channels + i, sample);
            }
        }
        let left = ready - give;
        result.frames = give as u32;
        result.output_length = match (give, deinterleaved) {
            (0, _) => 0,
            (_, true) => ((chunk + give) * 4) as u32,
            _ => (give * channels * 4) as u32,
        };
        result.pitch = converter.pitch;
        result.state = (u32::from(give > 0) * OUTPUT_READY)
            | if left >= chunk { MORE_OUTPUT_AVAILABLE } else { NEED_MORE_INPUT };
        // As u16s: converted frames kept, input frames converted by this
        // command, an internal value, input frames kept unconverted.
        let kept = converter.input_frames() as u64;
        result.state_data = (left as u64).min(0xffff) | (used_here as u64).min(0xffff) << 16 | kept.min(0xffff) << 48;
    }
}

/// `XApuStateOptions`.
const OUTPUT_READY: u32 = 1;
const NEED_MORE_INPUT: u32 = 2;
const MORE_OUTPUT_AVAILABLE: u32 = 4;

/// The pitches the converter takes (1/8 to 8/1).
const PITCHES: std::ops::RangeInclusive<f32> = 0.125..=8.0;

/// A stream's sample-rate converter: `pitch` input frames per output frame,
/// read between neighbouring input frames (linear), the pitch moving toward
/// each command's target by its ramp rate per output frame.
struct Converter {
    channels: usize,
    start_pitch: f32,
    pitch: f32,
    /// Input frames not used up yet (interleaved, starting at `input_head`),
    /// and where in them the next output frame is read.
    input: Vec<f32>,
    input_head: usize,
    pos: f64,
    /// Converted frames not given out yet (interleaved).
    output: VecDeque<f32>,
    /// Zero frames kept before any in `output` (tequila 7850bca's silent
    /// PCM shortcut, 2026-12-20).
    silent_frames: usize,
}

impl Converter {
    fn new(channels: usize, start_pitch: f32) -> Converter {
        let start_pitch = if start_pitch.is_finite() { start_pitch.clamp(*PITCHES.start(), *PITCHES.end()) } else { 1.0 };
        Converter {
            channels,
            start_pitch,
            pitch: start_pitch,
            input: Vec::with_capacity(channels),
            input_head: 0,
            pos: 0.0,
            output: VecDeque::new(),
            silent_frames: 0,
        }
    }

    fn reset(&mut self) {
        self.pitch = self.start_pitch;
        self.input.clear();
        self.input_head = 0;
        self.pos = 0.0;
        self.output.clear();
        self.silent_frames = 0;
    }

    /// Whether zero input may be kept as a count ([`Self::silent_frames`]):
    /// at pitch 1 staying 1, with no position between frames, no converted
    /// frame waiting, and only positive zeros not yet converted (tequila
    /// 7850bca).
    fn can_append_silence(&self, target: f32) -> bool {
        self.pitch == 1.0
            && target == 1.0
            && self.pos == 0.0
            && self.output.is_empty()
            && self.input[self.input_head..].iter().all(|v| v.to_bits() == 0)
    }

    fn input_frames(&self) -> usize {
        (self.input.len() - self.input_head) / self.channels
    }

    /// Converts as far as the input reaches (an output frame needs the
    /// input frame after its position); the input frames used up.
    // shortcut: linear interpolation, not the hardware's filter.
    fn run(&mut self, target: f32, ramp: f32) -> usize {
        let channels = self.channels;
        let active = &self.input[self.input_head..];
        let frames = active.len() / channels;
        let target = if target.is_finite() { target.clamp(*PITCHES.start(), *PITCHES.end()) } else { self.pitch };
        let ramp = ramp.abs();
        // From LarpCity (larpcity/larp, GPL-3.0-or-later) #2903 (HolyRoses, 96932eb17): a span at
        // unity pitch with no phase is appended whole, off the per-frame loop; the same samples
        // (2026-12-12).
        // The zero-phase 1:1 span needs no per-frame pitch/cursor updates.
        // Keep its iterator expansion out of the general loop's codegen.
        if self.pitch == 1.0 && target == 1.0 && ramp == 0.0 && self.pos.to_bits() == 0 && frames > 1 {
            let used = frames - 1;
            Self::append_unity(&mut self.output, active, used * channels, channels);
            self.input_head += used * channels;
            self.compact_input();
            return used;
        }
        while (self.pos as usize) + 1 < frames {
            let i = self.pos as usize;
            let t = (self.pos - i as f64) as f32;
            for c in 0..channels {
                let (a, b) = (active[i * channels + c], active[(i + 1) * channels + c]);
                self.output.push_back(a + (b - a) * t);
            }
            self.pos += f64::from(self.pitch);
            // No ramp: straight to the target.
            self.pitch = if ramp == 0.0 {
                target
            } else if self.pitch < target {
                (self.pitch + ramp).min(target)
            } else {
                (self.pitch - ramp).max(target)
            };
        }
        let used = (self.pos as usize).min(frames);
        self.input_head += used * channels;
        self.pos -= used as f64;
        self.compact_input();
        used
    }

    /// Retain the original interpolation expression, including its NaN and
    /// signed-zero behavior, while appending a whole span at once.
    #[inline(never)]
    fn append_unity(output: &mut VecDeque<f32>, active: &[f32], samples: usize, channels: usize) {
        output.extend(
            active[..samples]
                .iter()
                .zip(&active[channels..])
                .map(|(&a, &b)| a + (b - a) * 0.0),
        );
    }

    /// Reclaims consumed prefix without shifting on every command: clears
    /// immediately when empty, or compacts once at least half of `input` has
    /// been consumed.
    fn compact_input(&mut self) {
        if self.input_head == 0 {
            return;
        }
        let remaining = self.input.len() - self.input_head;
        if remaining == 0 {
            self.input.clear();
            self.input_head = 0;
        } else if self.input_head * 2 >= self.input.len() {
            self.input.copy_within(self.input_head.., 0);
            self.input.truncate(remaining);
            self.input_head = 0;
        }
    }
}

/// `CMAC_VOICE_LOG=<ms>`: every `ms`, a line per active stream with the
/// frames decoded for it since it was activated (`None`: deactivated).
// (The connection's address as a number: a `cmac-apu` thread logs it, vodka
// 6afd6b4, 2026-12-10.)
#[cfg(feature = "diagnostics")]
fn opus_log(connection: usize, stream: usize, frames: Option<u32>) {
    use std::collections::BTreeMap;
    use std::time::Instant;
    type Log = (Option<Instant>, BTreeMap<(usize, usize), u64>);
    static LOG: Mutex<Log> = Mutex::new((None, BTreeMap::new()));
    let Some(ms) = super::audio::voice_log_ms() else {
        return;
    };
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let key = (connection, stream);
    let Some(frames) = frames else {
        log.1.remove(&key);
        return;
    };
    *log.1.entry(key).or_default() += u64::from(frames);
    if log.0.is_some_and(|t| t.elapsed().as_millis() < ms) {
        return;
    }
    log.0 = Some(Instant::now());
    for (&(connection, stream), &frames) in &log.1 {
        tracing::info!(
            connection = format_args!("{connection:#x}"),
            stream,
            frames,
            "Opus stream position"
        );
    }
}

/// Decodes one Opus packet into `pcm`, returning the requested frame slice
/// (`first_frame..`, at most `max_frames` frames), or `None` on a bad packet.
// (Either decoder, libopus or opus-pure: vodka 682324b, 2026-12-10.)
fn decode_into_scratch<'a>(
    decoder: &mut Decoder,
    packet: &[u8],
    pcm: &'a mut Vec<f32>,
    first_frame: u32,
    max_frames: usize,
) -> Option<&'a [f32]> {
    let channels = decoder.channels();
    let needed = MAX_FRAMES * channels;
    if pcm.len() < needed {
        pcm.resize(needed, 0.0);
    }
    let decoded = decoder.decode(packet, MAX_FRAMES, &mut pcm[..needed])?;
    let first = (first_frame as usize).min(decoded);
    let count = (decoded - first).min(max_frames);
    Some(&pcm[first * channels..(first + count) * channels])
}

/// Decodes one packet into the command's output buffer, keeping the frames
/// from `first_frame` on, at most `frame_count` of them.
// (Either decoder, libopus or opus-pure: vodka 682324b, 2026-12-10.)
fn process(
    decoder: &mut Decoder,
    options: u32,
    command: &Process,
    pcm: &mut Vec<f32>,
    result: &mut ApuResult,
) {
    let channels = decoder.channels();
    let (input, input_length) = (command.input, command.input_length);
    let (output, output_length) = (command.output, command.output_length);
    result.input = input;
    result.input_length = input_length;
    result.output = output;
    if input.is_null() || output.is_null() || input_length == 0 {
        result.error = E_INVALIDARG;
        return;
    }
    // SAFETY: the title's packet in its connection memory.
    let packet = unsafe { std::slice::from_raw_parts(input, input_length as usize) };
    let max_frames = (command.frame_count as usize).min(output_length as usize / (4 * channels));
    let Some(kept) = decode_into_scratch(decoder, packet, pcm, command.first_frame, max_frames) else {
        result.error = BAD_PACKET;
        return;
    };
    let frames = kept.len() / channels;
    let bytes = kept.len() * 4;
    if bytes > 0 {
        // SAFETY: `output` is non-null and holds at least `bytes <= output_length` bytes;
        // writing raw bytes avoids requiring 4-byte alignment on the title's `*mut u8`.
        let out = unsafe { std::slice::from_raw_parts_mut(output, bytes) };
        if options & DEINTERLEAVED_OUTPUT != 0 && channels == 2 {
            let (left, right) = out.split_at_mut(frames * 4);
            let (left, _) = left.as_chunks_mut::<4>();
            let (right, _) = right.as_chunks_mut::<4>();
            for (i, frame) in kept.as_chunks::<2>().0.iter().enumerate() {
                left[i] = frame[0].to_le_bytes();
                right[i] = frame[1].to_le_bytes();
            }
        } else {
            for (dst, &sample) in out.as_chunks_mut::<4>().0.iter_mut().zip(kept) {
                *dst = sample.to_le_bytes();
            }
        }
    }
    result.frames = frames as u32;
    result.output_length = bytes as u32;
}

pub extern "system" fn XApuDequeueResult(handle: *mut Connection, out: *mut ApuResult) -> HRESULT {
    if handle.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a connection from `XApuConnect`.
    let connection = unsafe { &*handle };
    let mut state = lock(connection);
    // The oldest result, once its command has run (on a `cmac-apu` thread
    // it may not have yet: the title polls again, as on the console; vodka
    // 6afd6b4, LarpCity #3858, 2026-12-10).
    if !state.results.front().is_some_and(|s| s.is_done()) {
        return PENDING_RESULTS;
    }
    let slot = state.results.pop_front().expect("checked front");
    if slot.signal {
        connection.shared.owed.fetch_sub(1, Ordering::AcqRel);
    }
    let result = *slot.result.lock().unwrap_or_else(|e| e.into_inner());
    let stream = result.id.stream as usize;
    state.queued[stream] -= 1;
    state.dequeued = state.dequeued.wrapping_add(1);
    state.free.push(slot);
    drop(state);
    // SAFETY: the title passes room for one result.
    unsafe { out.write_unaligned(result) };
    S_OK
}

pub extern "system" fn XApuGetResultCount(handle: *mut Connection, total: *mut u32) -> u32 {
    if handle.is_null() {
        return 0;
    }
    // SAFETY: a connection from `XApuConnect`.
    let state = lock(unsafe { &*handle });
    if !total.is_null() {
        // SAFETY: optional out parameter.
        unsafe { total.write(state.dequeued) };
    }
    // The results that can be dequeued now: the done ones at the front
    // (vodka 6afd6b4, 2026-12-10).
    state.results.iter().take_while(|s| s.is_done()).count() as u32
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "apu",
        dlls: &["xapu.dll"],
        exports: vec![
            hle_export!(XApuConnect),
            hle_export!(XApuDisconnect),
            hle_export!(XApuEnqueueCommand),
            hle_export!(XApuDequeueResult),
            hle_export!(XApuGetResultCount),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opus_pure::{Application, OpusEncoder};

    fn id(kind: u32, stream: u32) -> CommandId {
        CommandId {
            kind,
            stream,
            sequence: 7,
            options: 0,
            context: 0x1234,
        }
    }

    fn reference_run(converter: &mut Converter, target: f32, ramp: f32) -> usize {
        let channels = converter.channels;
        let active = &converter.input[converter.input_head..];
        let frames = active.len() / channels;
        let target = if target.is_finite() { target.clamp(*PITCHES.start(), *PITCHES.end()) } else { converter.pitch };
        let ramp = ramp.abs();
        while (converter.pos as usize) + 1 < frames {
            let i = converter.pos as usize;
            let t = (converter.pos - i as f64) as f32;
            for c in 0..channels {
                let (a, b) = (active[i * channels + c], active[(i + 1) * channels + c]);
                converter.output.push_back(a + (b - a) * t);
            }
            converter.pos += f64::from(converter.pitch);
            // No ramp: straight to the target.
            converter.pitch = if ramp == 0.0 {
                target
            } else if converter.pitch < target {
                (converter.pitch + ramp).min(target)
            } else {
                (converter.pitch - ramp).max(target)
            };
        }
        let used = (converter.pos as usize).min(frames);
        converter.input_head += used * channels;
        converter.pos -= used as f64;
        converter.compact_input();
        used
    }


    /// Preserve every output bit and retained cursor across unity/pitched
    /// transitions, short commands, queue wrapping and unusual float inputs.
    #[test]
    fn unity_span_matches_general_conversion_and_retained_state() {
        for channels in [1, 2] {
            for phase in [0.0f64, -0.0, 0.5, 1.25, 7.0] {
                for start_pitch in [0.125, 0.5, 1.0, 8.0] {
                    let mut got = Converter::new(channels, start_pitch);
                    let mut expected = Converter::new(channels, start_pitch);
                    got.pos = phase;
                    expected.pos = phase;
                    let values = [0.0, -0.0, f32::from_bits(1), -f32::from_bits(1),
                        0.25, -0.75, f32::MAX, -f32::MAX, f32::INFINITY,
                        f32::NEG_INFINITY, f32::from_bits(0x7fc01234),
                        f32::from_bits(0x7f801234)];
                    for step in 0..32 {
                        let frames = [0, 1, 2, 256, 960, 1024, 3, 0][step % 8];
                        let input = (0..frames * channels).map(|i| values[(i + step) % values.len()]);
                        got.input.extend(input.clone());
                        expected.input.extend(input);
                        let (target, ramp) = match step % 8 {
                            0..=3 => (1.0, 0.0),
                            4 => (0.5, 0.0),
                            5 => (1.0, 0.125),
                            6 => (f32::NAN, 0.0),
                            _ => (1.0, f32::NAN),
                        };
                        assert_eq!(got.run(target, ramp), reference_run(&mut expected, target, ramp));
                        assert_eq!(got.pitch.to_bits(), expected.pitch.to_bits());
                        assert_eq!(got.pos.to_bits(), expected.pos.to_bits());
                        assert_eq!(got.input_frames(), expected.input_frames());
                        assert!(got.input[got.input_head..].iter().zip(&expected.input[expected.input_head..])
                            .all(|(a,b)| a.to_bits() == b.to_bits()));
                        assert_eq!(got.output.len(), expected.output.len());
                        assert!(got.output.iter().zip(&expected.output).all(|(a,b)| a.to_bits() == b.to_bits()),
                            "channels={channels} phase={phase:?} start_pitch={start_pitch} step={step}");
                        let take = if step % 3 == 0 { got.output.len() / 2 } else { got.output.len() };
                        got.output.drain(..take);
                        expected.output.drain(..take);
                        if step % 13 == 12 {
                            got.reset();
                            expected.reset();
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_converter_follows_its_pitch() {
        // Pitch 1: the input as it is (behind by the one frame it needs).
        let mut c = Converter::new(1, 1.0);
        c.input.extend((0..100).map(|i| i as f32));
        assert_eq!(c.run(1.0, 0.0), 99);
        assert_eq!(c.output.iter().copied().collect::<Vec<_>>(), (0..99).map(|i| i as f32).collect::<Vec<_>>());
        // Pitch 2: every other frame; half as many.
        let mut c = Converter::new(2, 2.0);
        c.input.extend((0..200).flat_map(|i| [i as f32, -(i as f32)]));
        c.run(2.0, 0.0);
        assert_eq!(c.output.len() / 2, 100);
        assert_eq!((c.output[2], c.output[3]), (2.0, -2.0));
        // Pitch 0.5: between frames, twice as many.
        let mut c = Converter::new(1, 0.5);
        c.input.extend([0.0, 1.0, 2.0]);
        c.run(0.5, 0.0);
        assert_eq!(c.output.iter().copied().collect::<Vec<_>>(), [0.0, 0.5, 1.0, 1.5]);
        // A ramp moves the pitch by its rate per output frame, up to the target.
        let mut c = Converter::new(1, 1.0);
        c.input.extend(std::iter::repeat_n(0.0, 50));
        c.run(1.5, 0.01);
        assert!((c.pitch - 1.4).abs() < 0.02 || c.pitch == 1.5, "{}", c.pitch);
        c.input.extend(std::iter::repeat_n(0.0, 500));
        c.run(1.5, 0.01);
        assert_eq!(c.pitch, 1.5);
        // Pitches outside 1/8 to 8 are taken to the nearest.
        assert_eq!(Converter::new(1, 20.0).pitch, 8.0);
    }

    fn connect(process: u32, chunk: u32, options: u32) -> (*mut Connection, *mut u8) {
        let input = ConnectInput { process, streams: 2, commands_per_stream: 4, memory: 0x4_0000, frames_per_output: chunk, options };
        let mut output = ConnectOutput { memory: std::ptr::null_mut(), result_event: std::ptr::null_mut() };
        let mut handle = std::ptr::null_mut();
        assert_eq!(XApuConnect(&input, &mut output, &mut handle), S_OK);
        (handle, output.memory.cast())
    }

    fn run(handle: *mut Connection, command: *const CommandId) -> ApuResult {
        assert_eq!(XApuEnqueueCommand(handle, command, std::ptr::null_mut()), S_OK);
        let mut result = std::mem::MaybeUninit::<ApuResult>::zeroed();
        assert_eq!(XApuDequeueResult(handle, result.as_mut_ptr()), S_OK);
        // SAFETY: written above.
        unsafe { result.assume_init() }
    }

    fn activate(stream: u32, channels: u32, pitch: f32) -> Activate {
        Activate {
            id: id(ACTIVATE, stream),
            channels,
            init_length: 0,
            init: std::ptr::null(),
            start_pitch: pitch,
            processing_length: 0,
            processing: std::ptr::null_mut(),
        }
    }

    /// A dequeued result's slot is filled again by the next command, unless
    /// something still holds it (tequila 7850bca, 2026-12-20).
    #[test]
    fn dequeued_slots_are_reused_only_when_unshared() {
        let (handle, _) = connect(DECODE_OPUS, 0, 0);
        // SAFETY: the test owns the connection until it disconnects.
        let connection = unsafe { &*handle };
        let last = || Arc::as_ptr(lock(connection).results.back().expect("a queued result"));
        let notify = |sequence| CommandId { sequence, ..id(NOTIFY, 0) };
        let first = notify(0);
        assert_eq!(XApuEnqueueCommand(handle, &first, std::ptr::null_mut()), S_OK);
        let at = last();
        let mut out = std::mem::MaybeUninit::<ApuResult>::zeroed();
        assert_eq!(XApuDequeueResult(handle, out.as_mut_ptr()), S_OK);
        let second = notify(1);
        assert_eq!(XApuEnqueueCommand(handle, &second, std::ptr::null_mut()), S_OK);
        assert_eq!(last(), at);
        // Held elsewhere (a worker still finishing): a fresh slot instead.
        let held = Arc::clone(lock(connection).results.back().unwrap());
        assert_eq!(XApuDequeueResult(handle, out.as_mut_ptr()), S_OK);
        // SAFETY: written by the dequeue.
        let id = unsafe { out.assume_init() }.id;
        assert_eq!({ id.sequence }, 1);
        let third = notify(2);
        assert_eq!(XApuEnqueueCommand(handle, &third, std::ptr::null_mut()), S_OK);
        assert_ne!(last(), Arc::as_ptr(&held));
        assert_eq!(XApuDequeueResult(handle, out.as_mut_ptr()), S_OK);
        // SAFETY: written by the dequeue.
        let id = unsafe { out.assume_init() }.id;
        assert_eq!({ id.sequence }, 2);
        assert_eq!(XApuDisconnect(handle), S_OK);
    }

    // From tequila (recompdev/tequila, GPL-3.0) 7850bca.
    #[test]
    fn silent_pcm_keeps_lookahead_and_drains_before_audible_input_without_growing_buffers() {
        for options in [0, DEINTERLEAVED_OUTPUT] {
            let (handle, base) = connect(CONVERT_PCM, 256, options);
            let start = activate(0, 2, 1.0);
            let error = run(handle, (&raw const start).cast()).error;
            assert_eq!(error, S_OK);
            let mut cmd = Process {
                id: id(PROCESS, 0),
                pitch_ramp: 0.0,
                target_pitch: 1.0,
                first_frame: 0,
                frame_count: 256,
                input_length: 256 * 8,
                input: base,
                output_length: 256 * 8,
                output: base.wrapping_add(0x10001),
            };
            let buffers = || {
                // SAFETY: the test connection is live while commands run.
                let slot = unsafe { &*handle }.shared.streams[0].lock().unwrap();
                let c = slot.as_ref().unwrap().converter.as_ref().unwrap();
                (c.input.capacity(), c.output.capacity())
            };
            let capacity = buffers();
            for i in 0..8 {
                let r = run(handle, (&raw const cmd).cast());
                let (frames, data) = (r.frames, r.state_data);
                assert_eq!(frames, if i == 0 { 0 } else { 256 });
                assert_eq!((data & 0xffff, data >> 48), (255, 1));
                assert_eq!(buffers(), capacity);
            }
            // One zero lookahead follows the queued 255. The next flush
            // should then expose exactly the first two new stereo frames.
            let samples = [1.0_f32, -1.0, 2.0, -2.0, 3.0, -3.0];
            // SAFETY: both spans fit in the connection's memory.
            unsafe { std::ptr::copy_nonoverlapping(samples.as_ptr().cast::<u8>(), base, 24) };
            cmd.input_length = 24;
            let r = run(handle, (&raw const cmd).cast());
            let frames = r.frames;
            assert_eq!(frames, 256);
            // SAFETY: the title output is unaligned but holds 512 floats.
            let output = cmd.output;
            let sample = |i: usize| unsafe { output.add(i * 4).cast::<f32>().read_unaligned() };
            assert!((0..512).all(|i| sample(i) == 0.0));
            cmd.id.options = FLUSH;
            cmd.input_length = 0;
            let frames = run(handle, (&raw const cmd).cast()).frames;
            assert_eq!(frames, 2);
            if options == 0 {
                assert_eq!([sample(0), sample(1), sample(2), sample(3)], samples[..4]);
            } else {
                assert_eq!([sample(0), sample(1), sample(256), sample(257)], [1.0, 2.0, -1.0, -2.0]);
            }
            assert_eq!(XApuDisconnect(handle), S_OK);
        }
    }

    /// Float PCM converted at pitch 1 comes out in whole outputs of the
    /// connection's size, the rest kept; `Flush` gives out what there is.
    #[test]
    fn pcm_converts_in_whole_outputs() {
        // A converting kind needs an output size; decoding alone has none.
        let bad = ConnectInput { process: CONVERT_PCM, streams: 1, commands_per_stream: 1, memory: 0x1000, frames_per_output: 300, options: 0 };
        let mut out = ConnectOutput { memory: std::ptr::null_mut(), result_event: std::ptr::null_mut() };
        let mut h = std::ptr::null_mut();
        assert_eq!(XApuConnect(&bad, &mut out, &mut h), E_INVALIDARG);

        for deinterleaved in [false, true] {
            let options = if deinterleaved { DEINTERLEAVED_OUTPUT } else { 0 };
            let (handle, base) = connect(CONVERT_PCM, 256, options);
            let start = activate(0, 2, 1.0);
            let error = run(handle, (&raw const start).cast()).error;
            assert_eq!(error, S_OK);
            // 200 stereo frames: left counts up, right down.
            let frames = 200usize;
            let samples: Vec<f32> = (0..frames).flat_map(|i| [i as f32, -(i as f32)]).collect();
            // SAFETY: inside the connection memory.
            unsafe { std::ptr::copy_nonoverlapping(samples.as_ptr().cast::<u8>(), base, samples.len() * 4) };
            let mut command = Process {
                id: id(PROCESS, 0),
                pitch_ramp: 0.0,
                target_pitch: 1.0,
                first_frame: 0,
                frame_count: frames as u32,
                input_length: (samples.len() * 4) as u32,
                input: base,
                output_length: 256 * 2 * 4,
                output: base.wrapping_add(0x1_0000),
            };
            // 199 converted: less than an output, kept.
            let first = run(handle, (&raw const command).cast());
            let (error, given, state, data) = (first.error, first.frames, first.state, first.state_data);
            assert_eq!((error, given, state & NEED_MORE_INPUT), (S_OK, 0, NEED_MORE_INPUT));
            assert_eq!(data & 0xffff, 199, "converted and kept");
            // 399 converted: one output of 256 frames, 143 kept.
            let second = run(handle, (&raw const command).cast());
            let (given, state, data) = (second.frames, second.state, second.state_data);
            assert_eq!((given, state & OUTPUT_READY), (256, OUTPUT_READY));
            assert_eq!(data & 0xffff, 143);
            // SAFETY: the output just written.
            let pcm = unsafe { std::slice::from_raw_parts(base.wrapping_add(0x1_0000).cast::<f32>(), 512) };
            let frame = |i: usize| if deinterleaved { (pcm[i], pcm[256 + i]) } else { (pcm[2 * i], pcm[2 * i + 1]) };
            for i in [0, 1, 199, 200, 255] {
                assert_eq!(frame(i), ((i % 200) as f32, -((i % 200) as f32)), "frame {i}");
            }
            // Flush: the 143 kept (and what this command adds) at once.
            command.id.options = FLUSH;
            command.input_length = 0;
            let flushed = run(handle, (&raw const command).cast());
            let given = flushed.frames;
            assert_eq!(given, 143);
            assert_eq!(XApuDisconnect(handle), S_OK);
        }
    }

    /// Opus decoded and converted at pitch 2: half the frames, in outputs.
    #[test]
    fn decoded_opus_converts_at_its_pitch() {
        let tone: Vec<f32> = (0..960).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5).collect();
        let mut encoder = OpusEncoder::new(48_000, 1, Application::Audio).unwrap();
        let mut packet = [0u8; 1500];
        let n = encoder.encode(&tone, 960, &mut packet).unwrap();
        let (handle, base) = connect(DECODE_CONVERT_OPUS, 480, 0);
        let start = activate(1, 1, 2.0);
        let error = run(handle, (&raw const start).cast()).error;
        assert_eq!(error, S_OK);
        // SAFETY: inside the connection memory.
        unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), base, n) };
        let command = Process {
            id: id(PROCESS, 1),
            pitch_ramp: 0.0,
            target_pitch: 2.0,
            first_frame: 0,
            frame_count: u32::MAX,
            input_length: n as u32,
            input: base,
            output_length: 480 * 4,
            output: base.wrapping_add(0x1_0000),
        };
        // 960 frames at pitch 2: 480 out, one whole output.
        let result = run(handle, (&raw const command).cast());
        let (error, frames, pitch) = (result.error, result.frames, result.pitch);
        assert_eq!((error, frames, pitch), (S_OK, 480, 2.0));
        assert_eq!(XApuDisconnect(handle), S_OK);
    }

    #[test]
    fn decode_convert_opus_drains_and_flushes_empty_input_without_plc() {
        let tone: Vec<f32> = (0..960)
            .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5)
            .collect();
        let mut encoder = OpusEncoder::new(48_000, 1, Application::Audio).unwrap();
        let mut packet = [0u8; 1500];
        let n = encoder.encode(&tone, 960, &mut packet).unwrap();

        let (handle, base) = connect(DECODE_CONVERT_OPUS, 256, 0);
        let start = activate(1, 1, 1.0);
        let error = run(handle, (&raw const start).cast()).error;
        assert_eq!(error, S_OK);
        // SAFETY: inside the connection memory.
        unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), base, n) };
        let mut command = Process {
            id: id(PROCESS, 1),
            pitch_ramp: 0.0,
            target_pitch: 1.0,
            first_frame: 0,
            frame_count: u32::MAX,
            input_length: n as u32,
            input: base,
            output_length: 256 * 4,
            output: base.wrapping_add(0x1_0000),
        };
        // First call decodes 960 frames: emits 256, keeps 703 (1 frame held for interpolation).
        let first = run(handle, (&raw const command).cast());
        let (error, frames, state, kept_after_first) = (
            first.error,
            first.frames,
            first.state,
            (first.state_data & 0xffff) as u32,
        );
        assert_eq!((error, frames), (S_OK, 256));
        assert_ne!(state & MORE_OUTPUT_AVAILABLE, 0);
        assert!(kept_after_first >= 512, "expected multiple buffered chunks, got {kept_after_first}");

        // Drain with null input and `input_length == 0` must succeed without `E_INVALIDARG` or PLC.
        command.input = std::ptr::null();
        command.input_length = 0;
        let drain_null = run(handle, (&raw const command).cast());
        let (error, frames, kept_after_second) = (
            drain_null.error,
            drain_null.frames,
            (drain_null.state_data & 0xffff) as u32,
        );
        assert_eq!((error, frames), (S_OK, 256));
        assert_eq!(kept_after_second, kept_after_first - 256);

        // Drain with non-null input and `input_length == 0` must NOT invoke Opus PLC.
        command.input = base;
        let drain_empty = run(handle, (&raw const command).cast());
        let (error, frames, kept_after_third) = (
            drain_empty.error,
            drain_empty.frames,
            (drain_empty.state_data & 0xffff) as u32,
        );
        assert_eq!((error, frames), (S_OK, 256));
        assert_eq!(kept_after_third, kept_after_second - 256);

        // FLUSH with null empty input drains the exact tail and leaves 0 buffered frames.
        command.id.options = FLUSH;
        command.input = std::ptr::null();
        let flushed = run(handle, (&raw const command).cast());
        let (error, frames, left) = (
            flushed.error,
            flushed.frames,
            (flushed.state_data & 0xffff) as u32,
        );
        assert_eq!((error, frames, left), (S_OK, kept_after_third, 0));

        // Non-zero length with null input is still rejected.
        command.id.options = 0;
        command.input_length = 4;
        let bad = run(handle, (&raw const command).cast());
        assert_eq!({ bad.error }, E_INVALIDARG);

        assert_eq!(XApuDisconnect(handle), S_OK);
    }

    #[test]
    fn decodes_opus_as_the_title_drives_it() {
        assert_eq!(size_of::<ApuResult>(), 0x50);
        // 256 mono/stereo streams, two commands each, as the title connects.
        let input = ConnectInput {
            process: DECODE_OPUS,
            streams: 256,
            commands_per_stream: 2,
            memory: 0x10_4000,
            frames_per_output: 0,
            options: 1,
        };
        let mut output = ConnectOutput {
            memory: std::ptr::null_mut(),
            result_event: std::ptr::null_mut(),
        };
        let mut handle = std::ptr::null_mut();
        assert_eq!(XApuConnect(&input, &mut output, &mut handle), S_OK);
        let base = output.memory.cast::<u8>();

        let activate = Activate {
            id: id(ACTIVATE, 3),
            channels: 2,
            init_length: 0,
            init: std::ptr::null(),
            start_pitch: 1.0,
            processing_length: 0,
            processing: std::ptr::null_mut(),
        };
        assert_eq!(
            XApuEnqueueCommand(handle, (&raw const activate).cast(), std::ptr::null_mut()),
            S_OK
        );

        // A 20 ms stereo packet of a 440 Hz tone.
        let tone: Vec<f32> = (0..960 * 2)
            .map(|i| ((i / 2) as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5)
            .collect();
        let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
        let mut packet = [0u8; 1500];
        let n = encoder.encode(&tone, 960, &mut packet).unwrap();
        // SAFETY: inside the connection memory.
        unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), base, n) };
        let process = Process {
            id: id(PROCESS, 3),
            pitch_ramp: 0.0,
            target_pitch: 1.0,
            first_frame: 0,
            frame_count: 960,
            input_length: n as u32,
            input: base,
            output_length: 0xf00 * 2,
            output: base.wrapping_add(0x14000),
        };
        let mut total = 0;
        assert_eq!(
            XApuEnqueueCommand(handle, (&raw const process).cast(), &mut total),
            S_OK
        );
        assert_eq!(total, 2);
        // Two results queued for stream 3: its queue is full.
        assert_eq!(
            XApuEnqueueCommand(handle, (&raw const process).cast(), &mut total),
            QUEUE_FULL
        );
        assert_eq!(XApuGetResultCount(handle, std::ptr::null_mut()), 2);

        let mut result = std::mem::MaybeUninit::<ApuResult>::zeroed();
        assert_eq!(XApuDequeueResult(handle, result.as_mut_ptr()), S_OK);
        // SAFETY: written above.
        let first = unsafe { result.assume_init() };
        let (kind, error, context) = (first.id.kind, first.error, first.id.context);
        assert_eq!((kind, error, context), (ACTIVATE, S_OK, 0x1234));
        assert_eq!(XApuDequeueResult(handle, result.as_mut_ptr()), S_OK);
        // SAFETY: written above.
        let decoded = unsafe { result.assume_init() };
        let (kind, error, frames, length) = (
            decoded.id.kind,
            decoded.error,
            decoded.frames,
            decoded.output_length,
        );
        assert_eq!((kind, error, frames, length), (PROCESS, S_OK, 960, 960 * 8));
        // SAFETY: the decoder wrote 960 stereo frames there.
        let pcm =
            unsafe { std::slice::from_raw_parts(base.wrapping_add(0x14000).cast::<f32>(), 1920) };
        let energy: f32 = pcm.iter().map(|s| s * s).sum::<f32>() / 1920.0;
        assert!(energy > 0.01, "decoded a tone, energy {energy}");
        assert_eq!(
            XApuDequeueResult(handle, result.as_mut_ptr()),
            PENDING_RESULTS
        );
        let mut dequeued = 0;
        assert_eq!(XApuGetResultCount(handle, &mut dequeued), 0);
        assert_eq!(dequeued, 2);

        // A process on a stream that was never activated fails in its result.
        let mut stray = process;
        stray.id.stream = 4;
        assert_eq!(
            XApuEnqueueCommand(handle, (&raw const stray).cast(), &mut total),
            S_OK
        );
        assert_eq!(XApuDequeueResult(handle, result.as_mut_ptr()), S_OK);
        // SAFETY: written above.
        let error = unsafe { result.assume_init() }.error;
        assert_eq!(error, INVALID_STREAM);
        assert_eq!(XApuDisconnect(handle), S_OK);
    }

    #[test]
    fn decodes_into_unaligned_output_interleaved_and_deinterleaved() {
        let tone: Vec<f32> = (0..960 * 2)
            .map(|i| {
                let phase = (i / 2) as f32 * std::f32::consts::TAU / 48_000.0;
                if i % 2 == 0 {
                    (phase * 440.0).sin() * 0.5
                } else {
                    (phase * 880.0).sin() * 0.25
                }
            })
            .collect();
        let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
        let mut packet = [0u8; 1500];
        let n = encoder.encode(&tone, 960, &mut packet).unwrap();

        for (options, deinterleaved) in [(0u32, false), (DEINTERLEAVED_OUTPUT, true)] {
            let input = ConnectInput {
                process: DECODE_OPUS,
                streams: 4,
                commands_per_stream: 4,
                memory: 0x4_0000,
                frames_per_output: 0,
                options,
            };
            let mut output = ConnectOutput {
                memory: std::ptr::null_mut(),
                result_event: std::ptr::null_mut(),
            };
            let mut handle = std::ptr::null_mut();
            assert_eq!(XApuConnect(&input, &mut output, &mut handle), S_OK);
            let base = output.memory.cast::<u8>();

            // Invalid channel counts fail cleanly without activating the stream.
            for bad_channels in [0u32, 3, u32::MAX] {
                let bad = Activate {
                    id: id(ACTIVATE, 0),
                    channels: bad_channels,
                    init_length: 0,
                    init: std::ptr::null(),
                    start_pitch: 1.0,
                    processing_length: 0,
                    processing: std::ptr::null_mut(),
                };
                assert_eq!(
                    XApuEnqueueCommand(handle, (&raw const bad).cast(), std::ptr::null_mut()),
                    S_OK
                );
                let mut res = std::mem::MaybeUninit::<ApuResult>::zeroed();
                assert_eq!(XApuDequeueResult(handle, res.as_mut_ptr()), S_OK);
                // SAFETY: written by `XApuDequeueResult`.
                let err = unsafe { res.assume_init() }.error;
                assert_eq!(err, E_INVALIDARG, "channels={bad_channels}");
            }

            // Activate two identical stereo decoders so aligned and unaligned outputs match bit-for-bit.
            for stream in [0u32, 1] {
                let activate = Activate {
                    id: id(ACTIVATE, stream),
                    channels: 2,
                    init_length: 0,
                    init: std::ptr::null(),
                    start_pitch: 1.0,
                    processing_length: 0,
                    processing: std::ptr::null_mut(),
                };
                assert_eq!(
                    XApuEnqueueCommand(handle, (&raw const activate).cast(), std::ptr::null_mut()),
                    S_OK
                );
                let mut res = std::mem::MaybeUninit::<ApuResult>::zeroed();
                assert_eq!(XApuDequeueResult(handle, res.as_mut_ptr()), S_OK);
                // SAFETY: written by `XApuDequeueResult`.
                let err = unsafe { res.assume_init() }.error;
                assert_eq!(err, S_OK);
            }

            // SAFETY: inside the connection memory.
            unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), base, n) };
            let aligned_out = base.wrapping_add(0x10000);
            let unaligned_out = base.wrapping_add(0x20001); // 1 mod 4: misaligned for f32

            for (stream, out_ptr, frame_count) in [
                (0u32, aligned_out, 960u32),
                (1u32, unaligned_out, 960u32),
                (1u32, base.wrapping_add(0x30003), 0u32), // zero frames at misaligned ptr
            ] {
                let proc_cmd = Process {
                    id: id(PROCESS, stream),
                    pitch_ramp: 0.0,
                    target_pitch: 1.0,
                    first_frame: 0,
                    frame_count,
                    input_length: n as u32,
                    input: base,
                    output_length: 960 * 8,
                    output: out_ptr,
                };
                assert_eq!(
                    XApuEnqueueCommand(handle, (&raw const proc_cmd).cast(), std::ptr::null_mut()),
                    S_OK
                );
                let mut res = std::mem::MaybeUninit::<ApuResult>::zeroed();
                assert_eq!(XApuDequeueResult(handle, res.as_mut_ptr()), S_OK);
                // SAFETY: written by `XApuDequeueResult`.
                let decoded = unsafe { res.assume_init() };
                let (err, frames, len) = (decoded.error, decoded.frames, decoded.output_length);
                assert_eq!((err, frames, len), (S_OK, frame_count, frame_count * 8));
            }

            // SAFETY: both output regions are inside connection memory and hold 960 * 8 bytes.
            let (aligned_bytes, unaligned_bytes) = unsafe {
                (
                    std::slice::from_raw_parts(aligned_out, 960 * 8),
                    std::slice::from_raw_parts(unaligned_out, 960 * 8),
                )
            };
            assert_eq!(
                unaligned_bytes, aligned_bytes,
                "unaligned output must match aligned output (deinterleaved={deinterleaved})"
            );
            let samples: Vec<f32> = unaligned_bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect();
            let energy: f32 = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
            assert!(
                energy > 0.01,
                "expected decoded tone (deinterleaved={deinterleaved}), energy={energy}"
            );
            assert_eq!(XApuDisconnect(handle), S_OK);
        }
    }

    #[test]
    fn converter_compacts_input_lazily_and_reuses_capacity() {
        let mut conv = Converter::new(2, 1.0);
        for f in 0..8 {
            conv.input.push(f as f32);
            conv.input.push(-(f as f32));
        }
        let cap_before = conv.input.capacity();
        // Advance halfway: input_head < len / 2 until consumed >= len / 2.
        let used = conv.run(1.0, 0.0);
        assert_eq!(used, 7);
        assert_eq!(conv.input_head, 0, ">= half consumed should trigger compaction");
        assert_eq!(conv.input_frames(), 1);
        assert_eq!(&conv.input, &[7.0, -7.0]);
        assert_eq!(conv.input.capacity(), cap_before);

        // Append lots so remaining keeps input_head < half, then check output consistency.
        for f in 8..20 {
            conv.input.push(f as f32);
            conv.input.push(-(f as f32));
        }
        conv.input_head = 0;
        // Consume only 2 of 13 frames by temporarily checking compact_input threshold directly.
        conv.input_head = 4; // 4 < 26 / 2
        conv.compact_input();
        assert_eq!(conv.input_head, 4, "prefix under half stays unshifted");
        assert_eq!(conv.input_frames(), 11);

        conv.reset();
        assert_eq!(conv.input_head, 0);
        assert_eq!(conv.input_frames(), 0);
        assert!(conv.output.is_empty());
    }

    #[test]
    fn decode_into_scratch_reuses_buffer_without_shrinking() {
        let tone: Vec<f32> = (0..960)
            .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5)
            .collect();
        let mut encoder = OpusEncoder::new(48_000, 1, Application::Audio).unwrap();
        let mut packet = [0u8; 1500];
        let n = encoder.encode(&tone, 960, &mut packet).unwrap();

        // (Wrapped as the decoder kind it is: vodka 682324b, 2026-12-10.)
        let mut decoder = Decoder::Pure(Box::new(OpusDecoder::new(48_000, 1).unwrap()));
        let mut scratch = Vec::new();
        let first_len = decode_into_scratch(&mut decoder, &packet[..n], &mut scratch, 0, 960)
            .expect("first decode")
            .len();
        assert_eq!(first_len, 960);
        let cap = scratch.capacity();
        let ptr = scratch.as_ptr();
        assert!(cap >= MAX_FRAMES);

        let second = decode_into_scratch(&mut decoder, &packet[..n], &mut scratch, 10, 100)
            .expect("second decode");
        assert_eq!(second.len(), 100);
        assert_eq!(scratch.capacity(), cap);
        assert_eq!(scratch.as_ptr(), ptr, "scratch buffer should be reused in place");
    }

    /// A 20 ms stereo packet of two tones, and the tone itself.
    fn stereo_packet() -> (Vec<u8>, Vec<f32>) {
        let tone: Vec<f32> = (0..960 * 2)
            .map(|i| {
                let phase = (i / 2) as f32 * std::f32::consts::TAU / 48_000.0;
                if i % 2 == 0 { (phase * 440.0).sin() * 0.5 } else { (phase * 660.0).sin() * 0.25 }
            })
            .collect();
        let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
        let mut packet = [0u8; 1500];
        let n = encoder.encode(&tone, 960, &mut packet).unwrap();
        (packet[..n].to_vec(), tone)
    }

    /// The vendored libopus 1.5.2 (vodka 682324b, from the Bandaid LarpCity fork,
    /// 2026-12-10) decodes a packet as opus-pure does: both are the
    /// reference decoder, so the same frames and nearly the same samples.
    #[test]
    fn libopus_decodes_as_opus_pure_does() {
        let (packet, _) = stereo_packet();
        let mut lib = Decoder::Lib(cmac_opus::Decoder::new(48_000, 2).expect("libopus decoder"));
        let mut pure = Decoder::Pure(Box::new(OpusDecoder::new(48_000, 2).unwrap()));
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for _ in 0..3 {
            let from_lib = decode_into_scratch(&mut lib, &packet, &mut a, 0, MAX_FRAMES).expect("libopus").to_vec();
            let from_pure = decode_into_scratch(&mut pure, &packet, &mut b, 0, MAX_FRAMES).expect("opus-pure").to_vec();
            assert_eq!(from_lib.len(), 960 * 2);
            assert_eq!(from_lib.len(), from_pure.len());
            let worst = from_lib.iter().zip(&from_pure).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
            assert!(worst < 1e-2, "libopus and opus-pure differ by {worst}");
        }
        // A packet that is not Opus fails in both, as a bad packet.
        assert!(decode_into_scratch(&mut lib, &[0xff; 3], &mut a, 0, MAX_FRAMES).is_none());
        // A reset decoder decodes the packet again as a new one does.
        lib.reset_state();
        let again = decode_into_scratch(&mut lib, &packet, &mut a, 0, MAX_FRAMES).map(<[f32]>::len);
        assert_eq!(again, Some(960 * 2));
    }

    /// A deactivated stream's decoder is the next activation's of its
    /// channels (GIMZZY v3.0.0, vodka b766927, 2026-12-10).
    #[test]
    fn deactivated_decoders_are_reused() {
        let (handle, _) = connect(DECODE_OPUS, 0, 0);
        // SAFETY: just connected.
        let shared = unsafe { Arc::clone(&(*handle).shared) };
        let start = activate(0, 2, 1.0);
        assert_eq!({ run(handle, (&raw const start).cast()).error }, S_OK);
        let stop = id(DEACTIVATE, 0);
        assert_eq!({ run(handle, (&raw const stop).cast()).error }, S_OK);
        assert_eq!(shared.spare.lock().unwrap().len(), 1, "the decoder went to the pool");
        // A mono stream does not take the stereo decoder; a stereo one does.
        let mono = activate(1, 1, 1.0);
        assert_eq!({ run(handle, (&raw const mono).cast()).error }, S_OK);
        assert_eq!(shared.spare.lock().unwrap().len(), 1);
        assert_eq!({ run(handle, (&raw const start).cast()).error }, S_OK);
        assert!(shared.spare.lock().unwrap().is_empty(), "the stereo stream took it");
        assert_eq!(XApuDisconnect(handle), S_OK);
    }

    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6afd6b4, LarpCity
    /// #3858 (2026-12-10): with the commands on the `cmac-apu` threads, the
    /// results come in the order of the commands once each is done, the
    /// event is signalled, and disconnecting waits for what is still running.
    #[test]
    fn asynchronous_commands_complete_in_order() {
        let input = ConnectInput {
            process: DECODE_OPUS,
            streams: 4,
            commands_per_stream: 8,
            memory: 0x4_0000,
            frames_per_output: 0,
            options: RESULT_EVENT | DEINTERLEAVED_OUTPUT,
        };
        let mut output = ConnectOutput { memory: std::ptr::null_mut(), result_event: std::ptr::null_mut() };
        let mut handle = std::ptr::null_mut();
        assert_eq!(super::connect(&input, &mut output, &mut handle, true), S_OK);
        assert!(!output.result_event.is_null());
        let base = output.memory.cast::<u8>();
        let (packet, tone) = stereo_packet();
        // SAFETY: inside the connection memory.
        unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), base, packet.len()) };
        let mut expected = Vec::new();
        for stream in 0..4u32 {
            let start = activate(stream, 2, 1.0);
            assert_eq!(XApuEnqueueCommand(handle, (&raw const start).cast(), std::ptr::null_mut()), S_OK);
            expected.push((ACTIVATE, stream));
        }
        for round in 0..3usize {
            for stream in 0..4u32 {
                let mut command = Process {
                    id: id(PROCESS, stream),
                    pitch_ramp: 0.0,
                    target_pitch: 1.0,
                    first_frame: 0,
                    frame_count: 960,
                    input_length: packet.len() as u32,
                    input: base,
                    output_length: 960 * 8,
                    output: base.wrapping_add(0x1_0000 + (round * 4 + stream as usize) * 960 * 8),
                };
                command.id.options = SIGNAL;
                command.id.sequence = round as u32;
                assert_eq!(XApuEnqueueCommand(handle, (&raw const command).cast(), std::ptr::null_mut()), S_OK);
                expected.push((PROCESS, stream));
            }
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut got = Vec::new();
        while got.len() < expected.len() {
            assert!(std::time::Instant::now() < deadline, "results still pending after 10 s");
            let mut result = std::mem::MaybeUninit::<ApuResult>::zeroed();
            match XApuDequeueResult(handle, result.as_mut_ptr()) {
                PENDING_RESULTS => std::thread::yield_now(),
                hr => {
                    assert_eq!(hr, S_OK);
                    // SAFETY: written above.
                    let result = unsafe { result.assume_init() };
                    let (kind, stream, error, frames) = (result.id.kind, result.id.stream, result.error, result.frames);
                    assert_eq!(error, S_OK, "{kind} on stream {stream}");
                    if kind == PROCESS {
                        assert_eq!(frames, 960);
                    }
                    got.push((kind, stream));
                }
            }
        }
        assert_eq!(got, expected, "results in the order of their commands");
        // SAFETY: a connection from `connect`.
        assert_eq!(unsafe { &*handle }.shared.owed.load(Ordering::Acquire), 0);
        // Every output holds the tone (deinterleaved: the left channel first).
        for n in 0..12usize {
            // SAFETY: the decoder wrote 960 stereo frames there.
            let pcm = unsafe { std::slice::from_raw_parts(base.wrapping_add(0x1_0000 + n * 960 * 8).cast::<f32>(), 1920) };
            let energy: f32 = pcm[..960].iter().map(|s| s * s).sum::<f32>() / 960.0;
            let want: f32 = tone.iter().step_by(2).map(|s| s * s).sum::<f32>() / 960.0;
            // (Opus's own delay leaves the first few ms of a stream silent.)
            assert!(energy > want * 0.25, "output {n}: energy {energy}, the tone's {want}");
        }
        // Queued and not waited for: disconnecting waits for them to run.
        for stream in 0..4u32 {
            let reset = id(RESET, stream);
            assert_eq!(XApuEnqueueCommand(handle, (&raw const reset).cast(), std::ptr::null_mut()), S_OK);
        }
        assert_eq!(XApuDisconnect(handle), S_OK);
    }
}

/// Sizes and offsets as the console lays them out.
#[cfg(test)]
mod abi {
    use super::*;

    #[test]
    fn layouts_match_the_console() {
        assert_layout!(ConnectInput, 24, {
            process: 0, streams: 4, commands_per_stream: 8, memory: 12, frames_per_output: 16, options: 20,
        });
        assert_layout!(ConnectOutput, 16, { memory: 0, result_event: 8 });
        assert_layout!(CommandId, 24, { kind: 0, stream: 4, sequence: 8, options: 12, context: 16 });
        assert_layout!(Activate, 56, {
            id: 0, channels: 24, init_length: 28, init: 32, start_pitch: 40, processing_length: 44,
            processing: 48,
        });
        assert_layout!(Process, 64, {
            id: 0, pitch_ramp: 24, target_pitch: 28, first_frame: 32, frame_count: 36,
            input_length: 40, input: 44, output_length: 52, output: 56,
        });
        assert_layout!(ApuResult, 80, {
            id: 0, state: 24, state_data: 28, usec: 36, error: 44, frames: 48, output_length: 52,
            output: 56, pitch: 64, input_length: 68, input: 72,
        });
    }
}
