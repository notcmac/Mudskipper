//! What the game's own threads did in each frame, for the F2 recording's
//! frame lines (added 2026-12-13, the drive's stutter review).
//!
//! Why: the largest class of stutter in the user's drive of 2026-12-13 (18
//! of 24 big hitches, two thirds of the small ones) was the game's own
//! frame coming late while our line stood idle: the game's present came
//! +9 ms, rising past +20 ms, after the one before, and our calls were only
//! about 1.2 ms of it. Whether the game's threads were working (their own
//! code, longer) or off the processor (waiting, or put aside by the
//! system's scheduler) the lines could not tell. Now each frame line says:
//!
//! - each tracked thread's processor time in the frame
//!   (`QueryThreadCycleTime`, its cycles at the processor's time-stamp
//!   rate, calibrated against the clock: [`hz_of`]) beside the frame's wall
//!   clock, and the difference as its time off the processor (waiting or
//!   not given a processor; the system keeps no cheap count of a thread's
//!   context switches: that needs a walk of every process, so it is left
//!   out);
//! - the HLE pager's commits and decommits in the frame and the time inside
//!   them (`mudskipper_hle`'s pager counts them: [`pager_changed`]; in heavy
//!   driving 2,700-3,200 a second, 72-83 ms a second inside them).
//!
//! The threads, by what they do, as the engine names the title's threads
//! elsewhere (the render thread ends a frame, the main thread makes the
//! job list):
//! - **main**: the thread the title's entry runs on (the loader's
//!   title-main thread; the title sets its float mode and asks for the
//!   process's boost there, title+0x221ef40);
//! - **wait**: the title thread that waits for the frame's origin event
//!   (`crate::frame::wait`);
//! - **render**: the title thread that calls the present (`crate::queue`).
//!
//! - **our line**: our thread that prepares and sends the title's
//!   submissions (`crate::queue`'s `mudskipper-submit`; 2026-12-13, stutter
//!   round 2: a frame of 128 ms whose line worked 138 ms with about 25 ms of
//!   it in its measured parts, the rest unexplained: on the processor or off
//!   it, now said).
//!
//! Threads that are one thread are said once, with their roles joined.
//!
//! **All the title's threads** (2026-12-13, stutter round 2): the main
//! thread was off the processor 99 % of even 100+ ms frames in the drive of
//! 20:02, so the title's frame work runs on its own worker threads. Every
//! thread the title makes is registered as it is made ([`title_thread`]:
//! `mudskipper_hle`'s `CreateThread` hook, and its `SetThreadPriority` for
//! threads made otherwise), and each frame line says of them: how many,
//! how many ran (0.05 ms or more on the processor), their processor time in
//! all (and as processors' worth of the frame), the busiest three's time on
//! (the busiest's off too), and the time off the processor of those that
//! ran, on average. Which of them were ready but not given a processor the
//! system tells only through a walk of every process's threads
//! (`NtQuerySystemInformation`, milliseconds), so it is left out.
//!
//! Cost: one `QueryThreadCycleTime` per tracked thread per frame shown
//! while F2 records (about a microsecond each: the test below measures it),
//! and a thread id compare at each frame wait and present; always on while
//! recording, so no switch. Of the title's threads, those that ran in the
//! last [`IDLE_SAMPLES`] readings are read every frame, the others (waiting
//! for good, most of them) every [`IDLE_EVERY`]th frame, a quarter of them
//! each frame: with about 100 threads some 0.03-0.06 ms a frame instead of
//! 0.14 (the line says how many were read and how long that took). A
//! thread idle that long that wakes has its time counted in the frame it is
//! read in, at most three frames late.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// The pager's counts since the start: commits, decommits, nanoseconds in
/// them ([`pager_changed`]).
static PAGER: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The HLE pager committed (`kind` 0) or decommitted (1) `n` runs, or
/// spent `n` nanoseconds in such calls (2) (`mudskipper_hle`'s
/// `xmem::pager`, 2026-12-13).
pub fn pager_changed(kind: usize, n: u64) {
    if let Some(c) = PAGER.get(kind) {
        c.fetch_add(n, Relaxed);
    }
}

/// The roles a tracked thread can have, in the order they are said.
const ROLES: [&str; N_ROLES] = ["main", "wait", "render", "our line"];
const N_ROLES: usize = 4;
const MAIN: usize = 0;
const WAIT: usize = 1;
const RENDER: usize = 2;
const LINE: usize = 3;

/// Each role's thread id (0: not seen yet).
static IDS: [AtomicU64; N_ROLES] = [const { AtomicU64::new(0) }; N_ROLES];

/// A role's thread: its id and a handle of ours that may query it.
#[derive(Clone, Copy, Default)]
struct Tracked {
    id: u32,
    handle: usize,
}

/// The handles behind [`IDS`] (opened when an id changes, closed when
/// replaced).
static HANDLES: Mutex<[Tracked; N_ROLES]> = Mutex::new([Tracked { id: 0, handle: 0 }; N_ROLES]);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title's entry runs on `thread` (a handle of the caller's, which
/// may close it later: ours is opened from its id).
#[cfg(windows)]
pub(crate) fn main_thread(thread: usize) {
    // SAFETY: a handle the caller holds open now.
    let id = unsafe { windows_sys::Win32::System::Threading::GetThreadId(thread as _) };
    if id != 0 {
        track(MAIN, id);
        title_thread(id);
    }
}

/// The calling thread, ours, prepares and sends the title's submissions
/// (`crate::queue`'s line; 2026-12-13).
#[cfg(windows)]
pub(crate) fn line_here() {
    track_here(LINE);
}

/// The calling thread, the title's, waits for the frame's origin
/// (`crate::frame::wait`).
#[cfg(windows)]
pub(crate) fn waits_here() {
    track_here(WAIT);
}

/// The calling thread, the title's, presents (`crate::queue`).
#[cfg(windows)]
pub(crate) fn presents_here() {
    track_here(RENDER);
}

#[cfg(windows)]
fn track_here(role: usize) {
    // SAFETY: plain query of the calling thread.
    let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    if IDS[role].load(Relaxed) != u64::from(id) {
        track(role, id);
    }
}

#[cfg(windows)]
fn track(role: usize, id: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
    // (The rate's calibration begins with the first thread seen, long
    // before a recording's first frame.)
    CALIBRATION.get_or_init(|| (Instant::now(), stamp()));
    let mut handles = lock(&HANDLES);
    if handles[role].id == id {
        return;
    }
    // SAFETY: plain open of a thread of this process by its id.
    let handle = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id) } as usize;
    if handles[role].handle != 0 {
        // SAFETY: our own handle, replaced.
        unsafe { CloseHandle(handles[role].handle as _) };
    }
    handles[role] = Tracked { id, handle };
    IDS[role].store(u64::from(id), Relaxed);
    // (Said for the first changes only: a role that moves between threads
    // every frame would fill the log.)
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Relaxed) < 12 {
        tracing::info!(role = ROLES[role], thread = id, "recording: the {} thread is tracked for its time on the processor", ROLES[role]);
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryThreadCycleTime(thread: *mut std::ffi::c_void, cycles: *mut u64) -> i32;
}

/// A thread's cycles so far (`QueryThreadCycleTime`), `None` if it cannot
/// be asked (ended, or no handle).
#[cfg(windows)]
fn cycles(handle: usize) -> Option<u64> {
    if handle == 0 {
        return None;
    }
    let mut c = 0u64;
    // SAFETY: a handle of ours with the query right; one word filled in.
    (unsafe { QueryThreadCycleTime(handle as _, &mut c) } != 0).then_some(c)
}

/// The processor's time-stamp counter.
#[cfg(target_arch = "x86_64")]
fn stamp() -> u64 {
    // SAFETY: reads the time-stamp counter; no state changes.
    #[allow(unused_unsafe)]
    unsafe {
        core::arch::x86_64::_rdtsc()
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn stamp() -> u64 {
    0
}

/// The rate thread cycles count at (the time-stamp counter's, which
/// `QueryThreadCycleTime` reads), from `ticks` counted over `seconds`;
/// `None` until 50 ms have passed or for a rate no processor has. Pure.
pub(crate) fn hz_of(ticks: u64, seconds: f64) -> Option<f64> {
    if seconds < 0.05 {
        return None;
    }
    let hz = ticks as f64 / seconds;
    (1e8..1e11).contains(&hz).then_some(hz)
}

/// `cycles` at `hz` in milliseconds. Pure.
pub(crate) fn ms_of(cycles: u64, hz: f64) -> f64 {
    if hz > 0.0 { cycles as f64 * 1e3 / hz } else { 0.0 }
}

/// The last frame's readings: when, the stamp, each role's thread and
/// cycles, the pager's counts.
struct Before {
    at: Instant,
    cycles: [(u32, Option<u64>); N_ROLES],
    pager: [u64; 3],
}

static BEFORE: Mutex<Option<Before>> = Mutex::new(None);
/// The calibration's start: the clock and the stamp, taken once.
static CALIBRATION: std::sync::OnceLock<(Instant, u64)> = std::sync::OnceLock::new();

/// One tracked thread's part of a frame: its roles, its processor time.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Part {
    pub(crate) roles: String,
    pub(crate) cpu_ms: f64,
}

/// The frame's text from its parts: the wall clock, each thread's
/// processor time and the rest of the wall clock as its time off the
/// processor, and the pager's changes. Pure.
pub(crate) fn text_of(wall_ms: f64, parts: &[Part], title: Option<&str>, pager: [u64; 3]) -> String {
    let threads: Vec<String> = parts
        .iter()
        .map(|p| format!("{} {:.1} on, {:.1} off", p.roles, p.cpu_ms, (wall_ms - p.cpu_ms).max(0.0)))
        .collect();
    let threads = if threads.is_empty() { "none seen yet".to_owned() } else { threads.join(", ") };
    let title = title.map(|t| format!(" | {t}")).unwrap_or_default();
    format!(
        "game threads in the frame's {wall_ms:.1} ms, ms on and off the processor: {threads}{title} | pager: {} commits, {} decommits, {:.2} ms in them",
        pager[0],
        pager[1],
        pager[2] as f64 / 1e6
    )
}

/// The parts of a frame: the tracked threads (`now` against `before`, by
/// role, each id once with its roles joined), at `hz`. Pure.
fn parts_of(before: &[(u32, Option<u64>); N_ROLES], now: &[(u32, Option<u64>); N_ROLES], hz: f64) -> Vec<Part> {
    let mut parts: Vec<(u32, Part)> = Vec::new();
    for role in 0..ROLES.len() {
        let (id, Some(c)) = now[role] else { continue };
        let (was_id, Some(was)) = before[role] else { continue };
        if id == 0 || id != was_id {
            continue;
        }
        if let Some((_, p)) = parts.iter_mut().find(|(i, _)| *i == id) {
            p.roles = format!("{}+{}", p.roles, ROLES[role]);
            continue;
        }
        parts.push((id, Part { roles: ROLES[role].to_owned(), cpu_ms: ms_of(c.saturating_sub(was), hz) }));
    }
    parts.into_iter().map(|(_, p)| p).collect()
}

/// For the frame line just written (`crate::overlay::record`): what the
/// game's threads and the pager did since the frame before; `None` for the
/// first frame, after a gap of over a second (a recording's start), or
/// before the rate is known.
pub(crate) fn frame_text() -> Option<String> {
    let at = Instant::now();
    let (start, start_stamp) = *CALIBRATION.get_or_init(|| (at, stamp()));
    let hz = hz_of(stamp().wrapping_sub(start_stamp), at.duration_since(start).as_secs_f64());
    let handles = *lock(&HANDLES);
    #[cfg(windows)]
    let cycles: [(u32, Option<u64>); N_ROLES] = std::array::from_fn(|r| (handles[r].id, cycles(handles[r].handle)));
    #[cfg(not(windows))]
    let cycles: [(u32, Option<u64>); N_ROLES] = std::array::from_fn(|r| (handles[r].id, None));
    // (The title's threads: read every frame, so their counts stay current
    // even for a frame that says nothing.)
    let title = sample_titles();
    let pager: [u64; 3] = std::array::from_fn(|i| PAGER[i].load(Relaxed));
    let before = lock(&BEFORE).replace(Before { at, cycles, pager });
    // (What the busiest of the title's threads waited on, `crate::titlewaits`;
    // 2026-12-14: read every frame, so the next one begins, even one that
    // says nothing.)
    // (Not after a gap: a recording's first frame says nothing.)
    let wall_ms = before.as_ref().map_or(f64::INFINITY, |b| at.duration_since(b.at).as_secs_f64() * 1e3);
    let busiest = hz.filter(|_| wall_ms <= 1e3).and_then(|hz| title.busiest().map(|(id, c)| (id, ms_of(c, hz))));
    let roles = busiest.and_then(|(id, _)| roles_of(id));
    let waits = crate::titlewaits::frame(busiest.map(|(id, on_ms)| crate::titlewaits::Busiest {
        id,
        on_ms,
        off_ms: (wall_ms - on_ms).max(0.0),
        role: roles.as_deref(),
    }));
    let before = before?;
    let wall = at.duration_since(before.at);
    if wall.as_secs_f64() > 1.0 {
        return None;
    }
    let hz = hz?;
    let parts = parts_of(&before.cycles, &cycles, hz);
    let changed: [u64; 3] = std::array::from_fn(|i| pager[i].saturating_sub(before.pager[i]));
    let wall_ms = wall.as_secs_f64() * 1e3;
    let title = (title.registered > 0).then(|| {
        let on: Vec<f64> = title.cycles.iter().map(|&c| ms_of(c, hz)).collect();
        let text = titles_text(&titles_of(&on, wall_ms), title.registered, title.read, title.read_ms);
        match waits {
            Some(waits) => format!("{text} | {waits}"),
            None => text,
        }
    });
    Some(text_of(wall_ms, &parts, title.as_deref(), changed))
}

/// How often a title thread that did not run in [`IDLE_SAMPLES`] readings
/// in a row is read: every so many frames.
const IDLE_EVERY: u64 = 4;
/// Readings in a row without a change after which a title thread counts as
/// idle ([`IDLE_EVERY`]).
const IDLE_SAMPLES: u32 = 16;
/// A title thread that ran this many milliseconds or more in a frame ran.
const RAN_MS: f64 = 0.05;
/// The most title threads kept (handles held): past it, new ones are not.
const TITLE_MOST: usize = 1024;

/// A thread the title made ([`title_thread`]): its id, a handle of ours that
/// may query it and wait for its end, its cycles when last read, and how
/// many readings in a row found them unchanged.
struct TitleThread {
    id: u32,
    handle: usize,
    last: Option<u64>,
    idle: u32,
}

/// The title's threads ([`title_thread`]).
static TITLE: Mutex<Vec<TitleThread>> = Mutex::new(Vec::new());
/// Frames the title's threads were read in ([`sample_titles`]).
static SAMPLES: AtomicU64 = AtomicU64::new(0);

/// The title made thread `id`, or set something of it (`mudskipper_hle`'s
/// `CreateThread` and `SetThreadPriority` hooks; 2026-12-13): tracked for
/// the frame lines from now on. Cheap (an open of the thread the first
/// time, a look through the list after). Ended threads are let go as more
/// come.
pub fn title_thread(id: u32) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenThread, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SYNCHRONIZE};
        if id == 0 {
            return;
        }
        let mut title = lock(&TITLE);
        if let Some(i) = title.iter().position(|t| t.id == id) {
            // (Ids are used again: one whose thread ended is the new one's.)
            if !ended(title[i].handle) {
                return;
            }
            // SAFETY: our own handle, replaced.
            unsafe { CloseHandle(title[i].handle as _) };
            title.swap_remove(i);
        }
        if title.len() >= 64 && title.len().is_multiple_of(32) {
            let_ended_go(&mut title);
        }
        if title.len() >= TITLE_MOST {
            return;
        }
        // SAFETY: plain open of a thread of this process by its id.
        let handle = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION | THREAD_SYNCHRONIZE, 0, id) } as usize;
        if handle != 0 {
            title.push(TitleThread { id, handle, last: None, idle: 0 });
        }
    }
    #[cfg(not(windows))]
    let _ = id;
}

/// The title set something of the thread behind `thread` (a handle, maybe
/// the calling thread's pseudo handle): [`title_thread`] by its id.
pub fn title_thread_of(thread: *mut std::ffi::c_void) {
    #[cfg(windows)]
    {
        // SAFETY: a plain query of the title's handle.
        let id = unsafe { windows_sys::Win32::System::Threading::GetThreadId(thread as _) };
        // (Already known: the look alone, no open.)
        if id != 0 && !lock(&TITLE).iter().any(|t| t.id == id) {
            title_thread(id);
        }
    }
    #[cfg(not(windows))]
    let _ = thread;
}

/// Whether the thread behind our `handle` ended.
#[cfg(windows)]
fn ended(handle: usize) -> bool {
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    // SAFETY: a handle of ours with the right to wait.
    unsafe { WaitForSingleObject(handle as _, 0) == WAIT_OBJECT_0 }
}

/// The ended threads of `title` let go (their handles closed).
#[cfg(windows)]
fn let_ended_go(title: &mut Vec<TitleThread>) {
    title.retain(|t| {
        let over = ended(t.handle);
        if over {
            // SAFETY: our own handle.
            unsafe { windows_sys::Win32::Foundation::CloseHandle(t.handle as _) };
        }
        !over
    });
}

/// A frame's reading of the title's threads ([`sample_titles`]): the
/// cycles of each thread read with a reading before it, how many are
/// tracked, how many were read, and how long the reading took.
struct TitleSample {
    cycles: Vec<u64>,
    /// The thread of each of [`Self::cycles`] (2026-12-14: the busiest's
    /// waits, `crate::titlewaits`).
    ids: Vec<u32>,
    registered: usize,
    read: usize,
    read_ms: f64,
}

/// Reads the title's threads' cycles ([`IDLE_EVERY`] for idle ones) and
/// keeps them for the next frame; every 256th frame those that ended go.
fn sample_titles() -> TitleSample {
    let began = Instant::now();
    let frame = SAMPLES.fetch_add(1, Relaxed);
    let mut title = lock(&TITLE);
    #[cfg(windows)]
    if frame % 256 == 255 {
        let_ended_go(&mut title);
    }
    let mut out = Vec::with_capacity(title.len());
    let mut ids = Vec::with_capacity(title.len());
    let mut read = 0;
    for (i, t) in title.iter_mut().enumerate() {
        if !due(t.idle, i as u64, frame) {
            continue;
        }
        #[cfg(windows)]
        let now = cycles(t.handle);
        #[cfg(not(windows))]
        let now: Option<u64> = None;
        read += 1;
        let Some(now) = now else { continue };
        if let Some(was) = t.last {
            let ran = now.saturating_sub(was);
            t.idle = if ran == 0 { t.idle.saturating_add(1) } else { 0 };
            out.push(ran);
            ids.push(t.id);
        }
        t.last = Some(now);
    }
    let registered = title.len();
    drop(title);
    TitleSample { cycles: out, ids, registered, read, read_ms: began.elapsed().as_secs_f64() * 1e3 }
}

impl TitleSample {
    /// The thread that ran longest, and its cycles.
    fn busiest(&self) -> Option<(u32, u64)> {
        self.cycles.iter().zip(&self.ids).max_by_key(|(c, _)| **c).map(|(&c, &id)| (id, c))
    }
}

/// The roles of thread `id` among the tracked ones, joined (`None`: none).
fn roles_of(id: u32) -> Option<String> {
    let roles: Vec<&str> = (0..N_ROLES).filter(|&r| IDS[r].load(Relaxed) == u64::from(id)).map(|r| ROLES[r]).collect();
    (!roles.is_empty()).then(|| roles.join("+"))
}

/// Whether a title thread `idle` readings without a change, `i`th in the
/// list, is read in `frame`: always unless idle for [`IDLE_SAMPLES`], then
/// every [`IDLE_EVERY`]th frame, a share of them each frame. Pure.
fn due(idle: u32, i: u64, frame: u64) -> bool {
    idle < IDLE_SAMPLES || (i + frame).is_multiple_of(IDLE_EVERY)
}

/// The title's threads in a frame of `wall_ms` ([`titles_of`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Titles {
    /// Of the threads read with a reading before it, those that ran [`RAN_MS`] or more.
    pub(crate) ran: usize,
    /// Their processor time in all (ms).
    pub(crate) on_ms: f64,
    /// The three busiest's processor time (ms), the busiest first.
    pub(crate) busiest: Vec<f64>,
    /// The busiest's time off the processor (ms).
    pub(crate) busiest_off: f64,
    /// Of those that ran, the time off the processor on average (ms).
    pub(crate) ran_off_mean: f64,
    /// The frame's wall clock (ms).
    pub(crate) wall_ms: f64,
}

/// The title's threads from each one's processor time `on` (ms) in a frame
/// of `wall_ms`. Pure.
pub(crate) fn titles_of(on: &[f64], wall_ms: f64) -> Titles {
    let mut sorted: Vec<f64> = on.to_vec();
    sorted.sort_by(|a, b| b.total_cmp(a));
    let ran: Vec<f64> = sorted.iter().copied().filter(|&ms| ms >= RAN_MS).collect();
    let off = |ms: f64| (wall_ms - ms).max(0.0);
    Titles {
        ran: ran.len(),
        on_ms: on.iter().sum(),
        busiest: sorted.iter().copied().take(3).collect(),
        busiest_off: sorted.first().map_or(0.0, |&ms| off(ms)),
        ran_off_mean: if ran.is_empty() { 0.0 } else { ran.iter().map(|&ms| off(ms)).sum::<f64>() / ran.len() as f64 },
        wall_ms,
    }
}

/// The frame line's part of the title's threads: `registered` tracked,
/// `read` of them read in `read_ms`. Pure.
pub(crate) fn titles_text(t: &Titles, registered: usize, read: usize, read_ms: f64) -> String {
    let busiest = match t.busiest.as_slice() {
        [] => "none".to_owned(),
        [first, rest @ ..] => {
            let rest: Vec<String> = rest.iter().map(|ms| format!("{ms:.1}")).collect();
            let rest = if rest.is_empty() { String::new() } else { format!(" (then {} on)", rest.join(", ")) };
            format!("{first:.1} on, {:.1} off{rest}", t.busiest_off)
        }
    };
    format!(
        "the title's threads {registered} ({} read in {:.2} ms): {} ran, {:.1} ms on the processor in all ({:.1} processors' worth); the busiest {busiest}; those that ran off {:.1} ms on average",
        read,
        read_ms,
        t.ran,
        t.on_ms,
        if t.wall_ms > 0.0 { t.on_ms / t.wall_ms } else { 0.0 },
        t.ran_off_mean,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_waits_for_50_ms_and_a_real_processor() {
        assert_eq!(hz_of(1_000_000, 0.01), None);
        assert_eq!(hz_of(3_200_000_000, 1.0), Some(3.2e9));
        assert_eq!(hz_of(160_000_000, 0.05), Some(3.2e9));
        assert_eq!(hz_of(10, 1.0), None, "no processor counts 10 a second");
        assert!((ms_of(3_200_000, 3.2e9) - 1.0).abs() < 1e-9);
        assert_eq!(ms_of(5, 0.0), 0.0);
    }

    #[test]
    fn one_thread_of_two_roles_is_said_once() {
        let hz = 1e9;
        let before = [(7, Some(0)), (9, Some(0)), (9, Some(1_000_000)), (11, Some(0))];
        let now = [(7, Some(2_000_000)), (9, Some(5_000_000)), (9, Some(5_000_000)), (11, Some(30_000_000))];
        let parts = parts_of(&before, &now, hz);
        assert_eq!(
            parts,
            vec![
                Part { roles: "main".into(), cpu_ms: 2.0 },
                Part { roles: "wait+render".into(), cpu_ms: 5.0 },
                Part { roles: "our line".into(), cpu_ms: 30.0 }
            ]
        );
        // A role whose thread changed, or one not seen before, is left out.
        let now = [(8, Some(2_000_000)), (9, None), (0, None), (11, None)];
        assert!(parts_of(&before, &now, hz).is_empty());
    }

    #[test]
    fn the_text_says_on_off_and_the_pager() {
        let parts = [Part { roles: "main".into(), cpu_ms: 3.25 }, Part { roles: "wait+render".into(), cpu_ms: 20.0 }];
        let text = text_of(18.0, &parts, None, [52, 48, 1_320_000]);
        assert_eq!(
            text,
            "game threads in the frame's 18.0 ms, ms on and off the processor: main 3.2 on, 14.8 off, wait+render 20.0 on, \
             0.0 off | pager: 52 commits, 48 decommits, 1.32 ms in them"
        );
        assert!(text_of(10.0, &[], None, [0; 3]).contains("none seen yet"));
        // The title's threads go between the tracked ones and the pager.
        let text = text_of(10.0, &[], Some("the title's threads 3"), [0; 3]);
        assert!(text.contains("none seen yet | the title's threads 3 | pager:"), "{text}");
    }

    /// The title's threads in a frame: how many ran, their time in all and
    /// as processors' worth, the busiest three, the off time of those that
    /// ran (2026-12-13).
    #[test]
    fn the_title_s_threads_are_summed_and_the_busiest_said() {
        let t = titles_of(&[0.0, 12.0, 0.01, 30.0, 5.0, 3.0], 100.0);
        assert_eq!(t.ran, 4, "0.01 ms is not running");
        assert!((t.on_ms - 50.01).abs() < 1e-9);
        assert_eq!(t.busiest, vec![30.0, 12.0, 5.0]);
        assert!((t.busiest_off - 70.0).abs() < 1e-9);
        // (70 + 88 + 95 + 97) / 4
        assert!((t.ran_off_mean - 87.5).abs() < 1e-9);
        assert_eq!(
            titles_text(&t, 90, 31, 0.042),
            "the title's threads 90 (31 read in 0.04 ms): 4 ran, 50.0 ms on the processor in all (0.5 processors' worth); \
             the busiest 30.0 on, 70.0 off (then 12.0, 5.0 on); those that ran off 87.5 ms on average"
        );
        // None ran, or one only.
        let none = titles_of(&[], 20.0);
        assert_eq!((none.ran, none.on_ms, none.ran_off_mean), (0, 0.0, 0.0));
        assert!(titles_text(&none, 0, 0, 0.0).contains("the busiest none"));
        let one = titles_of(&[25.0], 20.0);
        assert!(titles_text(&one, 1, 1, 0.0).contains("the busiest 25.0 on, 0.0 off;"), "{}", titles_text(&one, 1, 1, 0.0));
    }

    /// The busiest thread of a frame's reading is named by its id
    /// (2026-12-14, `crate::titlewaits`).
    #[test]
    fn the_busiest_is_named_by_its_id() {
        let sample = TitleSample { cycles: vec![5, 90, 30], ids: vec![11, 12, 13], registered: 3, read: 3, read_ms: 0.0 };
        assert_eq!(sample.busiest(), Some((12, 90)));
        let none = TitleSample { cycles: vec![], ids: vec![], registered: 0, read: 0, read_ms: 0.0 };
        assert_eq!(none.busiest(), None);
    }

    /// Idle title threads are read every fourth frame, a share each frame;
    /// the others every frame.
    #[test]
    fn idle_title_threads_are_read_every_fourth_frame() {
        for frame in 0..8 {
            assert!(due(0, 5, frame) && due(IDLE_SAMPLES - 1, 5, frame));
        }
        let read: Vec<u64> = (0..8).filter(|&frame| due(IDLE_SAMPLES, 5, frame)).collect();
        assert_eq!(read, vec![3, 7]);
        // Of four idle threads, one a frame.
        for frame in 0..8 {
            assert_eq!((0..4).filter(|&i| due(IDLE_SAMPLES + 3, i, frame)).count(), 1);
        }
    }

    /// A thread of ours registered as the title's is read, its time counted,
    /// and let go once it ended.
    #[cfg(windows)]
    #[test]
    fn a_registered_thread_is_read_and_let_go_when_it_ends() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            // SAFETY: plain query of the calling thread.
            tx.send(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }).unwrap();
            let began = Instant::now();
            let mut x = 0u64;
            while began.elapsed().as_millis() < 20 {
                x = std::hint::black_box(x.wrapping_add(1));
            }
            stop_rx.recv().ok();
        });
        let id = rx.recv().unwrap();
        title_thread(id);
        title_thread(id);
        assert_eq!(lock(&TITLE).iter().filter(|t| t.id == id).count(), 1, "registered once");
        sample_titles();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let s = sample_titles();
        assert!(s.registered >= 1 && s.read >= 1);
        stop_tx.send(()).unwrap();
        worker.join().unwrap();
        // (Ended: let go at the next look.)
        let mut title = lock(&TITLE);
        let_ended_go(&mut title);
        assert!(!title.iter().any(|t| t.id == id));
    }

    #[test]
    fn pager_counts_add_up() {
        let before: [u64; 3] = std::array::from_fn(|i| PAGER[i].load(Relaxed));
        pager_changed(0, 2);
        pager_changed(1, 1);
        pager_changed(2, 500);
        pager_changed(9, 1);
        let after: [u64; 3] = std::array::from_fn(|i| PAGER[i].load(Relaxed));
        assert!(after[0] >= before[0] + 2 && after[1] > before[1] && after[2] >= before[2] + 500);
    }

    /// The cost of a frame's readings: `QueryThreadCycleTime` of another
    /// thread (measured 2026-12-13: printed with `--nocapture`).
    #[cfg(windows)]
    #[test]
    fn a_thread_s_cycles_are_cheap_to_read() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static STOP: AtomicBool = AtomicBool::new(false);
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            // SAFETY: plain query of the calling thread.
            tx.send(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }).unwrap();
            let mut x = 0u64;
            while !STOP.load(Ordering::Relaxed) {
                x = std::hint::black_box(x.wrapping_add(1));
            }
        });
        let id = rx.recv().unwrap();
        use windows_sys::Win32::System::Threading::{OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
        // SAFETY: a thread of this process by its id.
        let handle = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id) } as usize;
        assert_ne!(handle, 0);
        let first = cycles(handle).expect("cycles of a live thread");
        let began = Instant::now();
        let n = 2_000;
        let mut last = first;
        for _ in 0..n {
            last = cycles(handle).unwrap();
        }
        let us = began.elapsed().as_secs_f64() * 1e6 / f64::from(n);
        println!("QueryThreadCycleTime of another thread: {us:.2} us a call");
        assert!(last >= first);
        assert!(us < 50.0, "{us} us a call");
        STOP.store(true, Ordering::Relaxed);
        worker.join().unwrap();
        // SAFETY: our own handle.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(handle as _) };
    }
}
