//! The audio timing line (2026-12-11, the crackling sound in heavy scenes).
//!
//! The title mixes on its own thread, at "time critical", and leaves no trace
//! of a late mix in the log. What it waits on here are ours: its coprocessor
//! commands (`super::submit`, which takes the XMA voices' locks), the rings
//! our XMA decoding thread fills, the DSP's convolution
//! (`super::super::dsp::XDspSubmitCommand`, done on its thread) and the
//! audio decoder's Opus packets (`super::super::apu::XApuEnqueueCommand`,
//! the same). Each notes what it took here, in counters a thread of ours
//! reads and clears every [`WINDOW`]. The line is logged when something was
//! slow ([`worth_logging`]), and once for the first window with audio, as a
//! baseline. Always on, info level: no switch.
//!
//! A late mix shows as:
//! - `command_max_ms`/`slow_commands`: a command of the title's that took a
//!   millisecond or more (waiting for a lock held by our decoding thread);
//! - `decoder_wake_max_ms`/`late_wakes`: how long after a command asked for
//!   it our decoding thread began to fill rings (4 ms or more is late: the
//!   thread was not given a processor);
//! - `emptied_takes`: the title took every block a voice's ring had while
//!   its input had not ended, so the ring ran dry or nearly;
//! - `dsp_late_blocks`/`dsp_gap_max_ms`: a convolution stream's block came
//!   half a block or more after its time (the title's mixer was late), and
//!   the longest such gap;
//! - `dsp_ms`, `apu_ms` and their longest calls: what convolution and Opus
//!   decoding took of the title's threads.
//!
//! And which of the title's threads made the calls (`cmd_threads`,
//! `dsp_threads`, `apu_threads`; 2026-12-11, after the walks found the mix
//! late with the frame rate low): for each, its id, its priority (Windows'
//! numbers: 15 time critical, 2 highest, 1 above normal, 0 normal), its
//! calls, how many of them it made on a slow core, and their time.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// How often the counters are read.
const WINDOW: Duration = Duration::from_secs(5);
/// A command or a call this long or longer is slow.
const SLOW_CALL_US: u64 = 1_000;
/// A decoding pass begun this long or longer after a command asked for it
/// is late; a pass this long is slow (the debug line's old mark).
const LATE_WAKE_US: u64 = 4_000;
const SLOW_PASS_US: u64 = 4_000;
/// Convolution this long in a window (5 % of it) is worth a line.
const DSP_BUSY_US: u64 = WINDOW.as_micros() as u64 / 20;

/// The counters of the current window (all microseconds or counts).
#[derive(Default)]
struct Counters {
    commands: AtomicU64,
    command_us_max: AtomicU64,
    slow_commands: AtomicU64,
    takes: AtomicU64,
    emptied_takes: AtomicU64,
    passes: AtomicU64,
    pass_us_max: AtomicU64,
    voices_max: AtomicU64,
    wake_us_max: AtomicU64,
    late_wakes: AtomicU64,
    dsp_blocks: AtomicU64,
    dsp_us: AtomicU64,
    dsp_us_max: AtomicU64,
    dsp_late_blocks: AtomicU64,
    dsp_gap_us_max: AtomicU64,
    apu_commands: AtomicU64,
    apu_us: AtomicU64,
    apu_us_max: AtomicU64,
    /// With `MUD_APU_ASYNC`: the decoding threads' time on the commands, the
    /// longest, and the title's asks for a result not decoded yet.
    apu_work_us: AtomicU64,
    apu_work_us_max: AtomicU64,
    apu_pending: AtomicU64,
    /// With `MUD_DSP_ASYNC`: the convolution workers' time on blocks, the
    /// longest, and the blocks they finished a period or more after their
    /// submission (the title then found them late: silence, as on the console).
    dsp_work_us: AtomicU64,
    dsp_work_us_max: AtomicU64,
    dsp_work_late: AtomicU64,
    /// DSP streams activated or deactivated (a response made ready), their
    /// time and the longest.
    dsp_starts: AtomicU64,
    dsp_start_us: AtomicU64,
    dsp_start_us_max: AtomicU64,
    /// Who made the coprocessor commands, the DSP's and the audio
    /// decoder's calls, and the DSP's activations.
    cmd_threads: Callers,
    dsp_threads: Callers,
    apu_threads: Callers,
    dsp_start_threads: Callers,
}

/// Threads noted for one kind of call, a window.
const CALLERS: usize = 4;

/// The threads that made one kind of call in a window: the first
/// [`CALLERS`], then a count of the calls of any others.
#[derive(Default)]
struct Callers {
    slots: [Caller; CALLERS],
    others: AtomicU64,
}

#[derive(Default)]
struct Caller {
    /// The thread's id; 0: free.
    id: AtomicU32,
    priority: AtomicI32,
    calls: AtomicU64,
    /// Calls made on a slow core.
    slow: AtomicU64,
    us: AtomicU64,
}

/// The calling thread's id and whether it runs on a slow core now.
#[cfg(windows)]
fn this_thread() -> (u32, bool) {
    // SAFETY: a plain query of the calling thread.
    let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    (id, mudskipper_gpu::thread_on_slow_core())
}

#[cfg(not(windows))]
fn this_thread() -> (u32, bool) {
    (1, false)
}

/// The calling thread's priority (Windows' numbers).
#[cfg(windows)]
fn this_priority() -> i32 {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
    // SAFETY: a plain query of the calling thread.
    unsafe { GetThreadPriority(GetCurrentThread()) }
}

#[cfg(not(windows))]
fn this_priority() -> i32 {
    0
}

impl Callers {
    /// A call of the calling thread's that took `us`.
    fn note(&self, us: u64) {
        let (id, slow) = this_thread();
        for slot in &self.slots {
            let mut have = slot.id.load(Relaxed);
            if have == 0 {
                match slot.id.compare_exchange(0, id, Relaxed, Relaxed) {
                    Ok(_) => {
                        slot.priority.store(this_priority(), Relaxed);
                        have = id;
                    }
                    Err(now) => have = now,
                }
            }
            if have == id {
                slot.calls.fetch_add(1, Relaxed);
                slot.slow.fetch_add(u64::from(slow), Relaxed);
                slot.us.fetch_add(us, Relaxed);
                return;
            }
        }
        self.others.fetch_add(1, Relaxed);
    }

    /// The window's threads, as the line says them, the slots cleared.
    fn take(&self) -> String {
        let mut out = Vec::new();
        for slot in &self.slots {
            let calls = slot.calls.swap(0, Relaxed);
            let (slow, us) = (slot.slow.swap(0, Relaxed), slot.us.swap(0, Relaxed));
            let priority = slot.priority.load(Relaxed);
            let id = slot.id.swap(0, Relaxed);
            if id != 0 && calls > 0 {
                out.push(format!("{id} p{priority} {calls} calls ({slow} on slow cores) {:.1} ms", ms(us)));
            }
        }
        let others = self.others.swap(0, Relaxed);
        if others > 0 {
            out.push(format!("{others} calls of other threads"));
        }
        if out.is_empty() { "none".to_owned() } else { out.join("; ") }
    }
}

static COUNTERS: OnceLock<Counters> = OnceLock::new();

fn counters() -> &'static Counters {
    let c = COUNTERS.get_or_init(Counters::default);
    start_reporter();
    c
}

/// When the oldest command not yet served by a decoding pass asked for one
/// ([`now_us`]; 0: none waits).
static WOKEN_AT: AtomicU64 = AtomicU64::new(0);

/// Microseconds since the first call, never 0.
fn now_us() -> u64 {
    static BASE: OnceLock<Instant> = OnceLock::new();
    BASE.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

fn us(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

/// A coprocessor command of the title's, begun at `start`, is done.
pub(crate) fn command(start: Instant) {
    let c = counters();
    let took = us(start.elapsed());
    c.commands.fetch_add(1, Relaxed);
    c.command_us_max.fetch_max(took, Relaxed);
    if took >= SLOW_CALL_US {
        c.slow_commands.fetch_add(1, Relaxed);
    }
    c.cmd_threads.note(took);
    #[cfg(windows)]
    stall::called();
}

/// The title took blocks of a voice's ring; `emptied`: all it had, while
/// the voice's input had not ended.
pub(crate) fn take(emptied: bool) {
    let c = counters();
    c.takes.fetch_add(1, Relaxed);
    if emptied {
        c.emptied_takes.fetch_add(1, Relaxed);
    }
}

/// A command asked the decoding thread for a pass.
pub(crate) fn woken() {
    if WOKEN_AT.load(Relaxed) == 0 {
        let _ = WOKEN_AT.compare_exchange(0, now_us(), Relaxed, Relaxed);
    }
}

/// A decoding pass begins: how long the oldest command waited for it is
/// noted. The pass's start, for [`pass_end`].
pub(crate) fn pass_start() -> Instant {
    let at = WOKEN_AT.swap(0, Relaxed);
    if at != 0 {
        let waited = now_us().saturating_sub(at);
        let c = counters();
        c.wake_us_max.fetch_max(waited, Relaxed);
        if waited >= LATE_WAKE_US {
            c.late_wakes.fetch_add(1, Relaxed);
        }
    }
    Instant::now()
}

/// A decoding pass begun at `start` is done; `voices` were enabled.
pub(crate) fn pass_end(start: Instant, voices: u64) {
    if voices == 0 {
        return;
    }
    let c = counters();
    c.passes.fetch_add(1, Relaxed);
    c.pass_us_max.fetch_max(us(start.elapsed()), Relaxed);
    c.voices_max.fetch_max(voices, Relaxed);
}

/// Whether a convolution stream's block came `gap` after the one before it
/// late: half a block or more after its time, but less than eight blocks
/// (a longer gap is a stream the title left alone for a while).
fn late_gap(gap: Duration, period: Duration) -> bool {
    gap * 2 >= period * 3 && gap < period * 8
}

/// A DSP command begun at `start` is done; `gap`: since the stream's command
/// before it, whose blocks last `period`.
pub(crate) fn dsp(start: Instant, gap: Option<Duration>, period: Duration) {
    let c = counters();
    let took = us(start.elapsed());
    c.dsp_blocks.fetch_add(1, Relaxed);
    c.dsp_us.fetch_add(took, Relaxed);
    c.dsp_us_max.fetch_max(took, Relaxed);
    c.dsp_threads.note(took);
    if let Some(gap) = gap
        && late_gap(gap, period)
    {
        c.dsp_late_blocks.fetch_add(1, Relaxed);
        c.dsp_gap_us_max.fetch_max(us(gap), Relaxed);
    }
    #[cfg(windows)]
    stall::called();
}

/// A convolution worker's block begun at `start` is done (`MUD_DSP_ASYNC`);
/// the title submitted it at `submitted`, and checks it a `period` later.
pub(crate) fn dsp_work(start: Instant, submitted: Instant, period: Duration) {
    let c = counters();
    let took = us(start.elapsed());
    c.dsp_work_us.fetch_add(took, Relaxed);
    c.dsp_work_us_max.fetch_max(took, Relaxed);
    if submitted.elapsed() >= period {
        c.dsp_work_late.fetch_add(1, Relaxed);
    }
}

/// A DSP stream's activation or deactivation begun at `start` is done.
pub(crate) fn dsp_start(start: Instant) {
    let c = counters();
    let took = us(start.elapsed());
    c.dsp_starts.fetch_add(1, Relaxed);
    c.dsp_start_us.fetch_add(took, Relaxed);
    c.dsp_start_us_max.fetch_max(took, Relaxed);
    c.dsp_start_threads.note(took);
}

/// An audio decoder command begun at `start` is done (queued, with
/// `MUD_APU_ASYNC`).
pub(crate) fn apu(start: Instant) {
    let c = counters();
    let took = us(start.elapsed());
    c.apu_commands.fetch_add(1, Relaxed);
    c.apu_us.fetch_add(took, Relaxed);
    c.apu_us_max.fetch_max(took, Relaxed);
    c.apu_threads.note(took);
    #[cfg(windows)]
    stall::called();
}

/// A decoding thread's command begun at `start` is done (`MUD_APU_ASYNC`).
pub(crate) fn apu_work(start: Instant) {
    let c = counters();
    let took = us(start.elapsed());
    c.apu_work_us.fetch_add(took, Relaxed);
    c.apu_work_us_max.fetch_max(took, Relaxed);
}

/// The title asked for a result its command's decoding had not made yet.
pub(crate) fn apu_pending() {
    counters().apu_pending.fetch_add(1, Relaxed);
}

/// One window's figures.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Report {
    commands: u64,
    command_us_max: u64,
    slow_commands: u64,
    takes: u64,
    emptied_takes: u64,
    passes: u64,
    pass_us_max: u64,
    voices_max: u64,
    wake_us_max: u64,
    late_wakes: u64,
    dsp_blocks: u64,
    dsp_us: u64,
    dsp_us_max: u64,
    dsp_late_blocks: u64,
    dsp_gap_us_max: u64,
    apu_commands: u64,
    apu_us: u64,
    apu_us_max: u64,
    apu_work_us: u64,
    apu_work_us_max: u64,
    apu_pending: u64,
    dsp_work_us: u64,
    dsp_work_us_max: u64,
    dsp_work_late: u64,
    dsp_starts: u64,
    dsp_start_us: u64,
    dsp_start_us_max: u64,
}

impl Counters {
    /// The window's figures, the counters cleared.
    fn take_report(&self) -> Report {
        let t = |a: &AtomicU64| a.swap(0, Relaxed);
        Report {
            commands: t(&self.commands),
            command_us_max: t(&self.command_us_max),
            slow_commands: t(&self.slow_commands),
            takes: t(&self.takes),
            emptied_takes: t(&self.emptied_takes),
            passes: t(&self.passes),
            pass_us_max: t(&self.pass_us_max),
            voices_max: t(&self.voices_max),
            wake_us_max: t(&self.wake_us_max),
            late_wakes: t(&self.late_wakes),
            dsp_blocks: t(&self.dsp_blocks),
            dsp_us: t(&self.dsp_us),
            dsp_us_max: t(&self.dsp_us_max),
            dsp_late_blocks: t(&self.dsp_late_blocks),
            dsp_gap_us_max: t(&self.dsp_gap_us_max),
            apu_commands: t(&self.apu_commands),
            apu_us: t(&self.apu_us),
            apu_us_max: t(&self.apu_us_max),
            apu_work_us: t(&self.apu_work_us),
            apu_work_us_max: t(&self.apu_work_us_max),
            apu_pending: t(&self.apu_pending),
            dsp_work_us: t(&self.dsp_work_us),
            dsp_work_us_max: t(&self.dsp_work_us_max),
            dsp_work_late: t(&self.dsp_work_late),
            dsp_starts: t(&self.dsp_starts),
            dsp_start_us: t(&self.dsp_start_us),
            dsp_start_us_max: t(&self.dsp_start_us_max),
        }
    }
}

impl Report {
    fn any_audio(&self) -> bool {
        self.commands + self.passes + self.dsp_blocks + self.apu_commands > 0
    }
}

/// Whether a window's line is logged: something in it was slow or late, or
/// it is the first with audio (`first`).
fn worth_logging(r: &Report, first: bool) -> bool {
    if !r.any_audio() {
        return false;
    }
    first
        || r.slow_commands > 0
        || r.late_wakes > 0
        || r.pass_us_max >= SLOW_PASS_US
        || r.emptied_takes > 0
        || r.dsp_late_blocks > 0
        || r.dsp_us_max >= SLOW_CALL_US
        || r.dsp_us >= DSP_BUSY_US
        || r.apu_us_max >= SLOW_CALL_US
        || r.dsp_start_us_max >= SLOW_CALL_US
        || r.dsp_work_late > 0
}

fn ms(us: u64) -> f32 {
    us as f32 / 1000.0
}

/// The window's calling threads, as the line says them.
struct Threads {
    cmd: String,
    dsp: String,
    apu: String,
    dsp_start: String,
}

fn log(r: &Report, threads: &Threads) {
    tracing::info!(
        cmd_threads = %threads.cmd,
        dsp_threads = %threads.dsp,
        apu_threads = %threads.apu,
        dsp_start_threads = %threads.dsp_start,
        dsp_starts = r.dsp_starts,
        dsp_start_ms = ms(r.dsp_start_us),
        dsp_start_max_ms = ms(r.dsp_start_us_max),
        apu_work_ms = ms(r.apu_work_us),
        apu_work_max_ms = ms(r.apu_work_us_max),
        apu_pending = r.apu_pending,
        dsp_work_ms = ms(r.dsp_work_us),
        dsp_work_max_ms = ms(r.dsp_work_us_max),
        dsp_work_late = r.dsp_work_late,
        commands = r.commands,
        command_max_ms = ms(r.command_us_max),
        slow_commands = r.slow_commands,
        takes = r.takes,
        emptied_takes = r.emptied_takes,
        passes = r.passes,
        voices = r.voices_max,
        decoder_wake_max_ms = ms(r.wake_us_max),
        late_wakes = r.late_wakes,
        decoder_pass_max_ms = ms(r.pass_us_max),
        dsp_blocks = r.dsp_blocks,
        dsp_ms = ms(r.dsp_us),
        dsp_call_max_ms = ms(r.dsp_us_max),
        dsp_late_blocks = r.dsp_late_blocks,
        dsp_gap_max_ms = ms(r.dsp_gap_us_max),
        apu_commands = r.apu_commands,
        apu_ms = ms(r.apu_us),
        apu_call_max_ms = ms(r.apu_us_max),
        schedule = if super::new_schedule() { "rounds" } else { "as before (MUD_XMA_SCHEDULE=0)" },
        "audio timing, last 5 s (logged when something was slow or late, and once at the start)"
    );
}

/// Where the title's mixer is when it stops (`MUD_AUDIO_STALLS`: on unless
/// `0` in diagnostics builds; in release builds on when set and not `0`).
///
/// At menu exits the mixer (the thread that makes the title's audio calls of
/// ours, "time critical") stopped for 130 to 160 ms at a time, outside every
/// call of ours (drive of 2026-12-11, play-1797011524). When it has made no
/// audio call for [`STALL_US`], a thread of ours reads its stack (the loader's
/// unwinder, `module+rva`, the thread suspended only while it is read) and
/// logs it, with the title's audio device flags of the moment
/// (`super::probe`), and once more at [`AGAIN_US`] if it is still there; at
/// most [`PER_WINDOW`] stops a window (a menu with no sound is one long stop,
/// read twice).
///
/// (Until 2026-12-12 diagnostics builds alone had it, and the user's runs
/// are release builds: it never printed. The switch also starts
/// `super::probe`.)
#[cfg(windows)]
pub(crate) fn stalls_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let value = std::env::var_os("MUD_AUDIO_STALLS");
        let on = if cfg!(feature = "diagnostics") {
            value.is_none_or(|v| v != "0")
        } else {
            value.is_some_and(|v| v != "0")
        };
        if on {
            tracing::info!("audio: the title's mixer's stops read, and its device's flags each second (MUD_AUDIO_STALLS)");
        }
        on
    })
}

#[cfg(windows)]
mod stall {
    use super::{AtomicBool, AtomicU32, AtomicU64, Relaxed, WINDOW, now_us};

    /// When the mixer's last audio call came ([`now_us`]; 0: none yet), and
    /// its thread.
    static LAST_AT: AtomicU64 = AtomicU64::new(0);
    static MIXER: AtomicU32 = AtomicU32::new(0);
    pub(super) const STALL_US: u64 = 40_000;
    pub(super) const AGAIN_US: u64 = 100_000;
    pub(super) const PER_WINDOW: u32 = 6;

    /// The mixer made an audio call.
    pub(super) fn called() {
        if !super::stalls_on() {
            return;
        }
        // SAFETY: a plain query of the calling thread.
        let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        MIXER.store(id, Relaxed);
        LAST_AT.store(now_us(), Relaxed);
        start();
    }

    fn start() {
        static STARTED: AtomicBool = AtomicBool::new(false);
        if STARTED.load(Relaxed) || STARTED.swap(true, Relaxed) {
            return;
        }
        let spawned = std::thread::Builder::new().name("mudskipper audio stall watch".into()).spawn(watch);
        if let Err(e) = spawned {
            tracing::warn!(%e, "audio stall watch: its thread did not start");
        }
    }

    /// Which reading of a stop is due after `quiet` microseconds without a
    /// call, given `samples` already read of it: the first at [`STALL_US`],
    /// the second at [`AGAIN_US`], then none.
    pub(super) fn due(quiet: u64, samples: u32) -> bool {
        match samples {
            0 => quiet >= STALL_US,
            1 => quiet >= AGAIN_US,
            _ => false,
        }
    }

    fn watch() {
        // The stop read (the last call's time it follows), how often, and
        // the window's stops.
        let (mut stop, mut samples, mut stops) = (0u64, 0u32, 0u32);
        let mut window = std::time::Instant::now();
        loop {
            std::thread::sleep(std::time::Duration::from_millis(5));
            if window.elapsed() >= WINDOW {
                (window, stops) = (std::time::Instant::now(), 0);
            }
            let last = LAST_AT.load(Relaxed);
            if last == 0 {
                continue;
            }
            if last != stop {
                (stop, samples) = (last, 0);
            }
            let quiet = now_us().saturating_sub(last);
            if !due(quiet, samples) || (samples == 0 && stops >= PER_WINDOW) {
                continue;
            }
            stops += u32::from(samples == 0);
            samples += 1;
            let thread = MIXER.load(Relaxed);
            let (frames, priority) = mudskipper_loader::stack_of(thread);
            tracing::info!(
                thread,
                priority,
                quiet_ms = quiet as f32 / 1000.0,
                frames = %frames.join(" < "),
                device = %super::super::probe::latest(),
                "audio: the title's mixer has made no audio call for a while; where it is now (MUD_AUDIO_STALLS)"
            );
        }
    }
}

/// Starts the thread that reads the counters, once.
fn start_reporter() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.load(Relaxed) || STARTED.swap(true, Relaxed) {
        return;
    }
    // The title's audio device flags each second (`MUD_AUDIO_STALLS`).
    #[cfg(windows)]
    if stalls_on() {
        super::probe::start();
    }
    let spawned = std::thread::Builder::new()
        .name("mudskipper audio timing".into())
        .spawn(|| {
            let mut first = true;
            loop {
                std::thread::sleep(WINDOW);
                let Some(c) = COUNTERS.get() else {
                    continue;
                };
                let r = c.take_report();
                let threads = Threads {
                    cmd: c.cmd_threads.take(),
                    dsp: c.dsp_threads.take(),
                    apu: c.apu_threads.take(),
                    dsp_start: c.dsp_start_threads.take(),
                };
                if worth_logging(&r, first) {
                    log(&r, &threads);
                }
                first &= !r.any_audio();
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(%e, "audio timing line: its thread did not start");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_window_is_logged_only_as_the_first() {
        let quiet = Report {
            commands: 900,
            command_us_max: 80,
            takes: 600,
            passes: 400,
            pass_us_max: 900,
            voices_max: 20,
            wake_us_max: 300,
            dsp_blocks: 2_000,
            dsp_us: 100_000,
            dsp_us_max: 200,
            apu_commands: 50,
            apu_us: 4_000,
            apu_us_max: 150,
            ..Report::default()
        };
        assert!(worth_logging(&quiet, true));
        assert!(!worth_logging(&quiet, false));
        assert!(!worth_logging(&Report::default(), true), "no audio, no line");
    }

    #[test]
    fn anything_slow_or_late_is_logged() {
        let base = Report { commands: 1, ..Report::default() };
        let cases = [
            Report { slow_commands: 1, ..base },
            Report { late_wakes: 1, ..base },
            Report { pass_us_max: SLOW_PASS_US, ..base },
            Report { emptied_takes: 1, ..base },
            Report { dsp_late_blocks: 1, ..base },
            Report { dsp_us_max: SLOW_CALL_US, ..base },
            Report { dsp_us: DSP_BUSY_US, ..base },
            Report { apu_us_max: SLOW_CALL_US, ..base },
        ];
        for r in cases {
            assert!(worth_logging(&r, false), "{r:?}");
        }
    }

    /// Each thread gets a slot of its own while there are slots, then its
    /// calls are counted as others'; taking the line clears them.
    #[test]
    fn callers_are_told_apart_and_cleared() {
        let callers = Callers::default();
        callers.note(1000);
        callers.note(500);
        let (me, _) = this_thread();
        // Five threads at once (an id is not used again while its thread
        // lives): three get the slots left, two are others.
        let gate = std::sync::Barrier::new(5);
        std::thread::scope(|s| {
            for _ in 0..5 {
                s.spawn(|| {
                    gate.wait();
                    callers.note(10);
                    gate.wait();
                });
            }
        });
        let line = callers.take();
        assert!(line.starts_with(&format!("{me} p")), "{line}");
        assert!(line.contains(" 2 calls (") && line.contains("1.5 ms"), "{line}");
        assert!(line.ends_with("2 calls of other threads"), "{line}");
        assert_eq!(callers.take(), "none", "cleared");
    }

    /// A stop of the mixer is read at 40 ms without a call, again at 100 ms,
    /// then not again.
    #[cfg(windows)]
    #[test]
    fn a_stop_is_read_at_40_ms_then_at_100_ms() {
        use super::stall::{AGAIN_US, STALL_US, due};
        assert!(!due(STALL_US - 1, 0));
        assert!(due(STALL_US, 0));
        assert!(!due(AGAIN_US - 1, 1));
        assert!(due(AGAIN_US, 1));
        assert!(!due(10 * AGAIN_US, 2));
    }

    #[test]
    fn a_dsp_block_is_late_from_half_a_block_to_eight() {
        let period = Duration::from_micros(21_333);
        assert!(!late_gap(Duration::from_micros(21_333), period));
        assert!(!late_gap(Duration::from_micros(31_000), period));
        assert!(late_gap(Duration::from_micros(32_000), period));
        assert!(late_gap(Duration::from_millis(150), period));
        assert!(!late_gap(Duration::from_millis(171), period), "a stream left alone");
    }
}
