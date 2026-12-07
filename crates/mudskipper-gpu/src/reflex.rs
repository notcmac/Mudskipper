//! Reflex (NVIDIA's low latency mode) for Mudskipper on an NVIDIA card
//! (`MUD_REFLEX=on` or `=boost`; off unless set). Added 2026-12-07 for the
//! master plan's U8, ported from larp's `larp-gpu` `reflex.rs` (cnf-amd,
//! GPL-3.0-or-later; there `LARP_REFLEX`, on by default on an RTX card)
//! without its Streamline branch: Mudskipper's frame generation is NGX's
//! (`crate::nv::dlssg`), which does not need Streamline's Reflex. AMD's
//! counterpart in Mudskipper is Anti-Lag 2 (`MUD_ANTILAG`, `crate::antilag`).
//!
//! The driver holds the title's update thread at the start of a game tick
//! until the card can take the frame that tick makes, so the frame's input
//! is read as late as it can be and no frame waits in the queue behind
//! another.
//!
//! The driver needs two things from an application: a call in which it may
//! sleep, just before a frame's simulation reads its input, and markers that
//! say where a frame's simulation, its submission and its present begin and
//! end, each with the frame's number. The title has neither (a console has
//! no such driver), so the layer gives both from what it knows of the
//! title's frame:
//!
//! - The sleep and the simulation's markers stand around the title's
//!   in-game tick (the app's `reflex_hooks`), on its update thread.
//! - The submission begins where the title's submit thread begins a frame
//!   (the origin event, [`crate::frame`]) and ends at its present; the
//!   present's markers stand around the layer's present of it.
//!
//! A frame's number is given at its tick and has to stand on its present,
//! which another thread makes a tick or two later. It goes there with the
//! frame, by the three places where the title hands a frame on:
//!
//! - The update thread flips the frame heaps once in the tick ([`frame_built`]).
//! - The render thread begins a frame by posting its token item to the
//!   submit thread ([`frame_posted`]).
//! - The submit thread runs that item as the origin event and takes the
//!   queue's oldest number; the present that follows carries it.
//!
//! The calls are NVAPI's (`nvapi64.dll`). With the mode off NVAPI is not
//! loaded at all, and each of the places above is one load of an atomic.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use windows::core::Interface;

/// NVAPI's functions, by their numbers for `nvapi_QueryInterface`.
const INITIALIZE: u32 = 0x0150_E828;
const SET_SLEEP_MODE: u32 = 0xAC1C_A9E0;
const SLEEP: u32 = 0x852C_D1D2;
const SET_LATENCY_MARKER: u32 = 0xD998_4C05;

/// `NV_SET_SLEEP_MODE_PARAMS_V1`.
#[repr(C)]
struct SleepMode {
    version: u32,
    low_latency: u8,
    boost: u8,
    /// The shortest frame the driver's sleep allows, 0 for no limit.
    minimum_interval_us: u32,
    use_markers: u8,
    use_min_queue_time: u8,
    reserved: [u8; 30],
}

/// `NV_LATENCY_MARKER_PARAMS_V1`.
#[repr(C)]
struct Marker {
    version: u32,
    frame: u64,
    kind: u32,
    reserved0: u64,
    reserved: [u8; 56],
}

const _: () = assert!(size_of::<SleepMode>() == 44 && size_of::<Marker>() == 88);

/// A structure's version word: its size, and version 1 above it.
const fn version<T>() -> u32 {
    size_of::<T>() as u32 | 1 << 16
}

/// `NV_LATENCY_MARKER_TYPE`.
#[derive(Clone, Copy)]
#[repr(u32)]
enum Kind {
    SimulationStart = 0,
    SimulationEnd = 1,
    SubmitStart = 2,
    SubmitEnd = 3,
    PresentStart = 4,
    PresentEnd = 5,
}

struct Api {
    /// The host device (it lives as long as the process), as NVAPI takes it.
    device: usize,
    set_sleep_mode: unsafe extern "C" fn(*mut c_void, *mut SleepMode) -> i32,
    sleep: unsafe extern "C" fn(*mut c_void) -> i32,
    marker: unsafe extern "C" fn(*mut c_void, *mut Marker) -> i32,
}

/// What the driver's low latency mode is asked to be.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Mode {
    Off = 0,
    On = 1,
    /// On, and the card held at its highest clock.
    Boost = 2,
}

/// `MUD_REFLEX`'s text as a mode: `on`/`1`, `boost`/`2`, anything else off.
fn parse(value: Option<&str>) -> Mode {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "on") => Mode::On,
        Some("2" | "boost") => Mode::Boost,
        _ => Mode::Off,
    }
}

/// The mode `MUD_REFLEX` asks for at the start.
fn from_start() -> Mode {
    static START: OnceLock<Mode> = OnceLock::new();
    *START.get_or_init(|| parse(std::env::var("MUD_REFLEX").ok().as_deref()))
}

/// Whether `MUD_REFLEX` asks for the mode (the app places the title's hooks
/// only then).
pub fn wanted() -> bool {
    from_start() != Mode::Off
}

/// NVAPI's calls, or why there are none; looked for when the mode is first
/// asked to be on.
static API: OnceLock<Result<Api, String>> = OnceLock::new();
/// The mode asked for by [`set`] (`NONE`: as `MUD_REFLEX` says), the one
/// last given to the driver (`NONE` before the first), and whether the
/// driver has the mode on.
static WANTED: AtomicU8 = AtomicU8::new(NONE);
static GIVEN: AtomicU8 = AtomicU8::new(NONE);
static ACTIVE: AtomicBool = AtomicBool::new(false);
const NONE: u8 = u8::MAX;

/// Asks for `mode`, from any thread at any time.
pub fn set(mode: Mode) {
    WANTED.store(mode as u8, Relaxed);
}

/// The mode asked for now.
fn wanted_now() -> u8 {
    match WANTED.load(Relaxed) {
        NONE => from_start() as u8,
        wanted => wanted,
    }
}

/// The calls while the mode is on. A change of what is asked for is given
/// to the driver first.
fn api() -> Option<&'static Api> {
    let wanted = wanted_now();
    if GIVEN.load(Relaxed) != wanted {
        give(wanted);
    }
    if ACTIVE.load(Relaxed) { API.get()?.as_ref().ok() } else { None }
}

/// Gives the mode asked for to the driver: one thread at a time.
#[cold]
fn give(wanted: u8) {
    static GIVING: Mutex<()> = Mutex::new(());
    let _one = GIVING.lock().unwrap_or_else(PoisonError::into_inner);
    if GIVEN.load(Relaxed) == wanted {
        return;
    }
    let on = wanted != Mode::Off as u8;
    // Off with NVAPI never loaded: nothing to tell the driver.
    let api = if on { Some(API.get_or_init(load)) } else { API.get() };
    let active = match api {
        None => false,
        Some(Err(why)) => {
            if on {
                tracing::info!("Reflex (MUD_REFLEX): not available: {why}");
            }
            false
        }
        Some(Ok(api)) => {
            let boost = wanted == Mode::Boost as u8;
            let mut mode = SleepMode {
                version: version::<SleepMode>(),
                low_latency: u8::from(on),
                boost: u8::from(boost),
                minimum_interval_us: 0,
                use_markers: 1,
                use_min_queue_time: 0,
                reserved: [0; 30],
            };
            // SAFETY: the host device and a structure of the version it
            // names. The mode is the device's: a swap chain made later
            // takes it.
            let status = unsafe { (api.set_sleep_mode)(api.device as *mut c_void, &mut mode) };
            if status != 0 {
                tracing::warn!(status, "Reflex (MUD_REFLEX): NvAPI_D3D_SetSleepMode refused the low latency mode (status -3: the driver has none)");
                false
            } else if on {
                tracing::info!(
                    boost,
                    "Reflex (MUD_REFLEX): low latency mode on; the update thread sleeps before each game tick for as long as the driver says"
                );
                true
            } else {
                tracing::info!("Reflex (MUD_REFLEX): low latency mode off");
                false
            }
        }
    };
    ACTIVE.store(active, Relaxed);
    GIVEN.store(wanted, Relaxed);
}

fn load() -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let host = crate::host::host().ok_or("no host device")?;
    let name: Vec<u16> = "nvapi64.dll\0".encode_utf16().collect();
    // SAFETY: a terminated name.
    let module = unsafe { LoadLibraryW(name.as_ptr()) };
    if module.is_null() {
        return Err("no nvapi64.dll: the card's driver is not NVIDIA's".into());
    }
    // SAFETY: a loaded module and a terminated name.
    let query = unsafe { GetProcAddress(module, c"nvapi_QueryInterface".as_ptr().cast()) }
        .ok_or("nvapi64.dll has no nvapi_QueryInterface")?;
    // SAFETY: NVAPI's one export, which takes a function's number and
    // returns the function or null.
    let query: unsafe extern "C" fn(u32) -> *mut c_void = unsafe { std::mem::transmute(query) };
    let find = |id: u32, name: &str| {
        // SAFETY: as above.
        let f = unsafe { query(id) };
        if f.is_null() { Err(format!("NVAPI has no {name}")) } else { Ok(f) }
    };
    // SAFETY: each is NVAPI's function of that number, with its signature
    // from NVAPI's header.
    let (initialize, set_sleep_mode, sleep, marker) = unsafe {
        (
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> i32>(find(INITIALIZE, "NvAPI_Initialize")?),
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut SleepMode) -> i32>(find(
                SET_SLEEP_MODE,
                "NvAPI_D3D_SetSleepMode",
            )?),
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void) -> i32>(find(SLEEP, "NvAPI_D3D_Sleep")?),
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut Marker) -> i32>(find(
                SET_LATENCY_MARKER,
                "NvAPI_D3D_SetLatencyMarker",
            )?),
        )
    };
    // SAFETY: NVAPI's initialisation, which takes nothing.
    let status = unsafe { initialize() };
    if status != 0 {
        return Err(format!("NvAPI_Initialize: status {status}"));
    }
    Ok(Api { device: host.device.as_raw() as usize, set_sleep_mode, sleep, marker })
}

/// The counter the frames' numbers come from (the first is 1).
static LAST: AtomicU64 = AtomicU64::new(0);

fn number() -> u64 {
    LAST.fetch_add(1, Relaxed) + 1
}

/// The frame of the tick being run (only the update thread ticks), and the
/// last one whose heaps flipped.
static TICK: AtomicU64 = AtomicU64::new(0);
static FLIPPED: AtomicU64 = AtomicU64::new(0);

/// The frame the update thread has built and the render thread has not
/// begun, 0 for none.
static BUILT: AtomicU64 = AtomicU64::new(0);

/// A frame's number, and whether a tick gave it.
type Frame = (u64, bool);

/// Frames whose token item the render thread has posted and the submit
/// thread has not run, oldest first, and the frame the submit thread is in.
#[derive(Default)]
struct Submitting {
    posted: VecDeque<Frame>,
    current: Option<Frame>,
}

/// The render thread ends a frame only when the submit thread has made the
/// present before last (one present is in flight), so more posted frames
/// than this are of items that did not come to the origin event.
const POSTED: usize = 4;

fn submitting() -> std::sync::MutexGuard<'static, Submitting> {
    static SUBMITTING: OnceLock<Mutex<Submitting>> = OnceLock::new();
    SUBMITTING.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner)
}

/// Since the last line: sleeps, their microseconds and the longest; presents
/// that carried a tick's number and those that carried their own; built
/// frames the render thread did not begin and posted ones the submit thread
/// did not; calls NVAPI refused.
static SLEEPS: AtomicU64 = AtomicU64::new(0);
static SLEPT_US: AtomicU64 = AtomicU64::new(0);
static LONGEST_US: AtomicU64 = AtomicU64::new(0);
static OF_A_TICK: AtomicU64 = AtomicU64::new(0);
static OF_THEIR_OWN: AtomicU64 = AtomicU64::new(0);
static NOT_BEGUN: AtomicU64 = AtomicU64::new(0);
static NOT_RUN: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

fn mark(api: &Api, frame: u64, kind: Kind) {
    let mut marker = Marker { version: version::<Marker>(), frame, kind: kind as u32, reserved0: 0, reserved: [0; 56] };
    // SAFETY: the host device and a structure of the version it names.
    if unsafe { (api.marker)(api.device as *mut c_void, &mut marker) } != 0 {
        REFUSED.fetch_add(1, Relaxed);
    }
}

/// The title's update thread is about to run a game tick: the driver's
/// sleep, then the simulation of a new frame begins.
pub fn tick_begin() {
    let Some(api) = api() else { return };
    let frame = number();
    {
        let _span = crate::timeline::span("Reflex: the driver's sleep before the game tick");
        let before = Instant::now();
        // SAFETY: the host device.
        if unsafe { (api.sleep)(api.device as *mut c_void) } != 0 {
            REFUSED.fetch_add(1, Relaxed);
        }
        let slept = before.elapsed().as_micros() as u64;
        SLEEPS.fetch_add(1, Relaxed);
        SLEPT_US.fetch_add(slept, Relaxed);
        LONGEST_US.fetch_max(slept, Relaxed);
    }
    TICK.store(frame, Relaxed);
    mark(api, frame, Kind::SimulationStart);
}

/// The game tick [`tick_begin`] opened has returned.
pub fn tick_end() {
    let frame = TICK.swap(0, Relaxed);
    if frame != 0
        && let Some(api) = api()
    {
        mark(api, frame, Kind::SimulationEnd);
    }
}

/// The update thread flips the frame heaps: the tick it is in has a frame
/// for the render thread. Outside a tick (the title's start and end) and at
/// a tick's second flip, nothing.
pub fn frame_built() {
    let frame = TICK.load(Relaxed);
    if frame != 0 && FLIPPED.swap(frame, Relaxed) != frame && BUILT.swap(frame, Relaxed) != 0 {
        NOT_BEGUN.fetch_add(1, Relaxed);
    }
}

/// The render thread posts a frame's token item, with the token the frame's
/// record has: 0 for a new frame, whose item the submit thread runs as the
/// origin event. A record that has its token is shown again with no origin
/// event; its present takes a number of its own.
pub fn frame_posted(token: u64) {
    let built = BUILT.swap(0, Relaxed);
    if token != 0 {
        NOT_BEGUN.fetch_add(u64::from(built != 0), Relaxed);
        return;
    }
    if !ACTIVE.load(Relaxed) {
        return;
    }
    let frame = if built != 0 { (built, true) } else { (number(), false) };
    let mut submitting = submitting();
    submitting.posted.push_back(frame);
    while submitting.posted.len() > POSTED {
        submitting.posted.pop_front();
        NOT_RUN.fetch_add(1, Relaxed);
    }
}

/// The title's submit thread begins a frame at the origin event: the oldest
/// posted one, or with none posted one of its own.
pub(crate) fn submit_begin() {
    let Some(api) = api() else { return };
    let frame = {
        let mut submitting = submitting();
        let frame = submitting.posted.pop_front().unwrap_or_else(|| (number(), false));
        submitting.current = Some(frame);
        frame.0
    };
    mark(api, frame, Kind::SubmitStart);
}

/// The title presents: the frame its submission ends and its present
/// begins with, for [`present_end`]; 0 without the mode.
pub(crate) fn present_begin() -> u64 {
    let Some(api) = api() else { return 0 };
    let (frame, ticked) = submitting().current.take().unwrap_or_else(|| (number(), false));
    if ticked { &OF_A_TICK } else { &OF_THEIR_OWN }.fetch_add(1, Relaxed);
    mark(api, frame, Kind::SubmitEnd);
    mark(api, frame, Kind::PresentStart);
    frame
}

/// The present [`present_begin`] opened has been made.
pub(crate) fn present_end(frame: u64) {
    if frame != 0
        && let Some(api) = api()
    {
        mark(api, frame, Kind::PresentEnd);
    }
}

/// The log's line of what was counted since the last, while the mode is on.
pub(crate) fn line() {
    if !ACTIVE.load(Relaxed) {
        return;
    }
    let sleeps = SLEEPS.swap(0, Relaxed);
    let slept = SLEPT_US.swap(0, Relaxed);
    tracing::debug!(
        "Reflex (MUD_REFLEX) since the last line: {} sleeps before a game tick, {:.1} ms on average, the longest {:.1} ms; presents with a tick's frame number {} and with one of their own {}; built frames the render thread did not begin {} and posted ones the submit thread did not {}; calls refused {}",
        sleeps,
        slept as f64 / 1e3 / sleeps.max(1) as f64,
        LONGEST_US.swap(0, Relaxed) as f64 / 1e3,
        OF_A_TICK.swap(0, Relaxed),
        OF_THEIR_OWN.swap(0, Relaxed),
        NOT_BEGUN.swap(0, Relaxed),
        NOT_RUN.swap(0, Relaxed),
        REFUSED.swap(0, Relaxed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_REFLEX` (U8, 2026-12-07): off unless asked; `on`/`1` and
    /// `boost`/`2` in any case.
    #[test]
    fn the_mode_is_read_from_its_switch() {
        assert_eq!(parse(None), Mode::Off);
        assert_eq!(parse(Some("0")), Mode::Off);
        assert_eq!(parse(Some("off")), Mode::Off);
        assert_eq!(parse(Some("x")), Mode::Off);
        assert_eq!(parse(Some("1")), Mode::On);
        assert_eq!(parse(Some(" On ")), Mode::On);
        assert_eq!(parse(Some("boost")), Mode::Boost);
        assert_eq!(parse(Some("2")), Mode::Boost);
    }
}
