//! Reflex (NVIDIA's low latency mode): the driver holds the title's update
//! thread at the start of a game tick until the card can take the frame that
//! tick makes, so the frame's input is read as late as it can be and no
//! frame waits in the queue behind another.
//!
//! The driver needs two things from an application: a call in which it may
//! sleep, just before a frame's simulation reads its input, and markers that
//! say where a frame's simulation, its submission and its present begin and
//! end, each with the frame's number. The title has neither (a console has
//! no such driver), so the layer gives both from what it knows of the
//! title's frame:
//!
//! - The sleep and the simulation's markers stand around the title's
//!   in-game tick (`cmac_game::hooks::Hooks::ingame_tick`), on its update
//!   thread: the tick runs the job graph that reads the pads, updates the
//!   game, then waits for the render thread and builds the frame's draws.
//! - The submission begins where the title's submit thread begins a frame
//!   (the origin event, [`crate::frame`]) and ends at its present; the
//!   present's markers stand around the layer's present of it. With frame
//!   generation that is where the frame is handed over: the driver puts the
//!   number on the swap chain's next present, whichever picture that shows.
//!
//! A frame's number is given at its tick and has to stand on its present,
//! which another thread makes a tick or two later. It goes there with the
//! frame, by the three places where the title hands a frame on:
//!
//! - The update thread flips the frame heaps once in the tick, when the
//!   render thread has finished the frame before and before it is let into
//!   this one ([`frame_built`]): the tick's number waits there for the
//!   render thread. A number still waiting from an earlier flip is of a
//!   frame the render thread never began.
//! - The render thread begins a frame by posting its token item to the
//!   submit thread ([`frame_posted`], `Hooks::post_frame_token`): the
//!   number joins a queue in the items' order, or with no number waiting
//!   (a frame no tick built: the loading screen) a new one does.
//! - The submit thread runs that item as the origin event and takes the
//!   queue's oldest number; the present that follows carries it.
//!
//! A tick that builds no frame (a change of the game's state) marks a
//! simulation whose number no present takes.
//!
//! The calls are NVAPI's (`nvapi64.dll`): the driver's own on Windows, and
//! under Proton dxvk-nvapi's, which hands them to vkd3d-proton's low latency
//! device (`VK_NV_low_latency2`). dxvk-nvapi numbers the frames anew in the
//! order it first sees each; vkd3d-proton takes the number 0 as none,
//! expects the presents' numbers to rise, and gives each submission the
//! lowest number of a simulation start above the last present's end. Numbers
//! from one counter, first marked at their ticks and presented in the ticks'
//! order, meet all of it; where frames of ticks and frames of none mix (into
//! and out of the loading screen) a present can come out of order, and
//! vkd3d-proton then leaves it without a number.
//!
//! The mode is asked for ([`set`]: off, on, or on with boost, which also
//! holds the card at its highest clock whatever the load) by the layer's
//! settings, at the start and from its menu while the title runs. What is
//! asked for is given to the driver by the title's thread that next comes
//! to a tick, an origin event or a present, so NVAPI is first called where
//! the host device is sure to be there, and is not loaded at all while the
//! mode stays off.
//!
//! 2026-12-22, from vodka v0.9.0's `reflex.rs` (skuza-oss/vodka, e71f45a,
//! GPL-3.0-or-later): the simulation ends at the tick's first heap flip, with
//! the tick's return only where there was none ([`sim_end_at_flip`]); the
//! submission ends before a wait of ours and the present's markers stand tight
//! around the swap chain's call ([`tight_present`], off unless set); and
//! Streamline's sleep can be left out or given a limit ([`sl_sleep_now`],
//! [`limit_now`]).

// 2026-12-15: adapt LarpCity #6897 (4499cc0, GPL-3.0-or-later).
// Separate driver samples from the normal and scored Reflex paths.
mod samples;
// 2026-12-20. The CPU-bound sleep policy (vodka 0.8.1, CMAC_REFLEX_CPU_SLEEP).
mod cpubound;
// 2026-12-22. No marker after an off, and no end without its start (vodka v0.9.0, CMAC_REFLEX_PAIRED_MARKS).
mod activation;
// 2026-12-24. Our own wait in place of the driver's sleep (after COROQ 1.4.2, CMAC_TICK_PACE).
mod own;
pub(crate) use own::stands_in as own_wait;
pub(crate) use cpubound::{Load, frame_load};
pub(crate) use samples::FrameTiming;
#[cfg(test)]
pub(crate) use samples::{Cursor, latency_line_for_test};

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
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

impl SleepMode {
    fn new(on: bool, boost: bool) -> Self {
        Self {
            version: version::<Self>(),
            low_latency: u8::from(on),
            boost: u8::from(boost),
            minimum_interval_us: 0,
            use_markers: 1,
            use_min_queue_time: 0,
            reserved: [0; 30],
        }
    }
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
    /// Through Streamline (`crate::slfg`, whose frame generation needs its
    /// Reflex): the NVAPI fields are not used.
    streamline: bool,
    /// The host device (it lives as long as the process), as NVAPI takes it.
    device: usize,
    set_sleep_mode: unsafe extern "C" fn(*mut c_void, *mut SleepMode) -> i32,
    sleep: unsafe extern "C" fn(*mut c_void) -> i32,
    marker: unsafe extern "C" fn(*mut c_void, *mut Marker) -> i32,
    // 2026-12-15: optional V1 report query. Older drivers can omit it.
    get_latency: Option<samples::GetLatency>,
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

/// NVAPI's calls, or why there are none; looked for when the mode is first
/// asked to be on.
static API: OnceLock<Result<Api, String>> = OnceLock::new();
/// The mode asked for, the one last given to the driver (`NONE` before the
/// first), and whether the driver has the mode on.
static WANTED: AtomicU8 = AtomicU8::new(Mode::On as u8);
static GIVEN: AtomicU8 = AtomicU8::new(NONE);
static ACTIVE: AtomicBool = AtomicBool::new(false);
const NONE: u8 = u8::MAX;

// 2026-12-24. The boost by itself, from recompdev/tequila v0.6.0 (520ac57, GPL-3.0-or-later).
/// Whether the card is to be kept awake whatever the mode
/// ([`crate::cardawake`]), and whether the driver was last told so.
static LIFT: AtomicBool = AtomicBool::new(false);
static GIVEN_LIFT: AtomicBool = AtomicBool::new(false);

/// Asks that the card stay at its highest performance state whatever the load,
/// or no longer. The driver hears of it as it does of the mode, at the title's
/// next tick or present ([`give_lift`]).
pub(crate) fn lift(awake: bool) {
    LIFT.store(awake, Relaxed);
}

/// One thread at a time gives the driver a mode ([`give`], [`give_lift`]).
static GIVING: Mutex<()> = Mutex::new(());

/// Asks for `mode`, from any thread at any time.
pub fn set(mode: Mode) {
    WANTED.store(mode as u8, Relaxed);
}

/// The mode asked for ([`set`]), as asked (the timed test,
/// `crate::overlay::script`, puts it back so).
pub fn asked() -> Mode {
    match WANTED.load(Relaxed) {
        0 => Mode::Off,
        2 => Mode::Boost,
        _ => Mode::On,
    }
}

/// For the settings menu: how the mode stands now.
pub fn status() -> String {
    let wanted = wanted_now();
    if GIVEN.load(Relaxed) != wanted {
        return cmac_core::i18n::text("status.reflex_next_frame").to_owned();
    }
    match API.get() {
        Some(Err(why)) if wanted != Mode::Off as u8 => cmac_core::i18n::format("status.not_there", &[why]),
        _ if wanted != Mode::Off as u8 && !ACTIVE.load(Relaxed) => {
            cmac_core::i18n::text("status.reflex_refused").to_owned()
        }
        _ => String::new(),
    }
}

/// The calls while the mode is on. A change of what is asked for is given
/// to the driver first.
/// The mode asked for; at least on while Streamline generates frames,
/// which needs Reflex.
fn wanted_now() -> u8 {
    let (now, paused) = effective_now();
    if paused && WANTED.load(Relaxed) != Mode::Off as u8 {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::info!("Reflex: paused while XeSS frame generation uses Intel XeLL (CMAC_REFLEX_WITH_XEFG=1 keeps both)");
        }
    }
    now
}

/// The mode given to the driver for `wanted`, and whether Reflex is paused for XeLL: `reserved` while Intel's swap
/// chain owns (or is starting to own) latency, `force` from `CMAC_REFLEX_WITH_XEFG=1`, `promote` while Streamline's
/// frame generation needs Reflex. From vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later) 0e53bc9: once XeSS FG falls
/// back to the plain chain, Reflex takes the latest request again.
fn effective(wanted: u8, reserved: bool, force: bool, promote: bool) -> (u8, bool) {
    if reserved && !force {
        (Mode::Off as u8, true)
    } else if wanted == Mode::Off as u8 && promote {
        (Mode::On as u8, false)
    } else {
        (wanted, false)
    }
}

fn effective_now() -> (u8, bool) {
    // (Our own wait stands in, [`own`]: the driver's mode is off meanwhile.)
    if own::stands_in() {
        return (Mode::Off as u8, false);
    }
    let wanted = WANTED.load(Relaxed);
    let promote = wanted == Mode::Off as u8 && crate::slfg::live() && crate::dlssfg::asked_count() != 0;
    effective(wanted, crate::xefg::reserves_latency(), reflex_with_xefg(), promote)
}

/// `CMAC_REFLEX_WITH_XEFG=1`: Reflex is not paused while XeSS frame generation runs ([`wanted_now`]). From vodka
/// 79a6612 (2026-12-11).
fn reflex_with_xefg() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CMAC_REFLEX_WITH_XEFG").is_some_and(|v| v == "1"))
}

/// Whether what stands with the driver is another than what is asked for: the
/// mode, or Streamline's limit ([`limit_now`], 0 unless `CMAC_SL_REFLEX_LIMIT`
/// is set).
fn stale(wanted: u8) -> bool {
    GIVEN.load(Relaxed) != wanted || GIVEN_LIMIT.load(Relaxed) != limit_now(wanted)
}

fn api() -> Option<&'static Api> {
    let wanted = wanted_now();
    if stale(wanted) {
        give(wanted);
    }
    if LIFT.load(Relaxed) != GIVEN_LIFT.load(Relaxed) && GIVEN.load(Relaxed) != NONE {
        give_lift();
    }
    if ACTIVE.load(Relaxed) { API.get()?.as_ref().ok() } else { None }
}

/// Gives the mode asked for to the driver: one thread at a time.
#[cold]
fn give(wanted: u8) {
    let _one = GIVING.lock().unwrap_or_else(PoisonError::into_inner);
    if !stale(wanted) {
        return;
    }
    let on = wanted != Mode::Off as u8;
    // Taken first: a limit that changes meanwhile is given again.
    let limit_us = limit_now(wanted);
    GIVEN_LIMIT.store(limit_us, Relaxed);
    // Off with NVAPI never loaded: nothing to tell the driver.
    let api = if on { Some(API.get_or_init(load)) } else { API.get() };
    // (No marker goes to the driver while it is given the mode, [`activation`].)
    let pairs = activation::changing();
    let active = match api {
        None => false,
        Some(Err(why)) => {
            if on {
                tracing::info!("Reflex: not available: {why}");
            }
            false
        }
        Some(Ok(api)) => {
            let boost = wanted == Mode::Boost as u8;
            let status = give_mode(api, on, boost);
            if status != 0 {
                tracing::warn!(status, limit_us, "Reflex: NvAPI_D3D_SetSleepMode refused the low latency mode (status -3: the driver has none)");
                false
            } else if on {
                tracing::info!(
                    boost,
                    limit_us,
                    "Reflex: low latency mode on; the update thread sleeps before each game tick for as long as the driver says"
                );
                true
            } else {
                tracing::info!("Reflex: low latency mode off");
                false
            }
        }
    };
    // 2026-12-20. Every mode given starts a new generation for the
    // CPU-bound policy, with its pause lifted (vodka 0.8.1).
    cpubound::given(LAST.load(Relaxed));
    if pairs.is_some_and(|mut pairs| pairs.change(active, LAST.load(Relaxed))) {
        // Nothing on its way is of the time that begins now.
        for frame in [&TICK, &FLIPPED, &BUILT, &PRESENTING] {
            frame.store(0, Relaxed);
        }
        *submitting() = Submitting::default();
    }
    ACTIVE.store(active, Relaxed);
    GIVEN.store(wanted, Relaxed);
    // The mode just given has taken the lift away.
    GIVEN_LIFT.store(false, Relaxed);
}

/// Tells the driver of [`lift`]: the boost of the mode as it was last given,
/// and nothing else of it. No activation, frame or verdict changes. Where the
/// mode is Streamline's it goes through Streamline; where our own wait has the
/// ticks, or the mode is off, to the driver itself, whose boost does not need
/// its low latency mode.
#[cold]
fn give_lift() {
    let _one = GIVING.lock().unwrap_or_else(PoisonError::into_inner);
    let lift = LIFT.load(Relaxed);
    if GIVEN_LIFT.swap(lift, Relaxed) == lift || crate::xefg::reserves_latency() {
        return;
    }
    let mode = GIVEN.load(Relaxed);
    let boost = lift || mode == Mode::Boost as u8;
    let active = ACTIVE.load(Relaxed);
    let streamline = crate::slfg::reflex_ready();
    let status = if streamline && active {
        Ok(crate::slfg::reflex_set(u32::from(if boost { Mode::Boost as u8 } else { mode }), GIVEN_LIMIT.load(Relaxed)))
    } else {
        driver_mode(!streamline && active && !cpubound::paused(), boost)
    };
    tracing::info!(awake = lift, ?status, "the card's clocks: kept up while the title draws next to nothing (CMAC_CARD_AWAKE)");
}

/// Gives the driver itself its low latency mode `on`, with `boost`: its
/// status, or why there is no such call. Also where Streamline has the mode.
fn driver_mode(on: bool, boost: bool) -> Result<i32, String> {
    let host = crate::host::host().ok_or("no host device")?;
    let query = interface()?;
    // SAFETY: NVAPI's export, which takes a function's number and returns the
    // function or null.
    let set = unsafe { query(SET_SLEEP_MODE) };
    if set.is_null() {
        return Err("NVAPI has no NvAPI_D3D_SetSleepMode".into());
    }
    // SAFETY: the function of that number, with its signature from NVAPI's header.
    let set: unsafe extern "C" fn(*mut c_void, *mut SleepMode) -> i32 = unsafe { std::mem::transmute(set) };
    let mut mode = SleepMode::new(on, boost);
    // SAFETY: the host device and a structure of the version it names.
    Ok(unsafe { set(host.device.as_raw(), &mut mode) })
}

/// Gives the driver its low latency mode `on`, with `boost`: its status.
/// The mode is the device's: a swap chain made later takes it.
fn give_mode(api: &Api, on: bool, boost: bool) -> i32 {
    if api.streamline {
        return crate::slfg::reflex_set(u32::from(on) + u32::from(boost), GIVEN_LIMIT.load(Relaxed));
    }
    let mut mode = SleepMode::new(on, boost);
    // SAFETY: the host device and a structure of the version it names.
    unsafe { (api.set_sleep_mode)(api.device as *mut c_void, &mut mode) }
}

// Streamline's sleep and its limit, from vodka v0.9.0 (12b4397, 2f8e90c),
// 2026-12-22.

/// The limit last given to Streamline, in microseconds (0: none).
static GIVEN_LIMIT: AtomicU32 = AtomicU32::new(0);

/// `CMAC_SL_REFLEX_LIMIT`: the shortest frame Streamline's Reflex allows. Off
/// unless set, as in vodka.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Limit {
    Off,
    /// The title's frame-rate cap.
    Base,
    /// The cap over the frames shown to each of the title's.
    Output,
    Fixed(u32),
}

fn parse_limit(value: &str) -> Limit {
    match value.trim() {
        "" | "0" | "off" => Limit::Off,
        "base" => Limit::Base,
        "output" => Limit::Output,
        other => match other.parse::<u32>() {
            Ok(us @ 1_000..=200_000) => Limit::Fixed(us),
            _ => {
                tracing::warn!(value, "Reflex: CMAC_SL_REFLEX_LIMIT is not off, base, output or 1000 to 200000 microseconds; no limit");
                Limit::Off
            }
        },
    }
}

fn sl_limit_us(limit: Limit, on: bool, interval_us: u32, generated_each: u32) -> u32 {
    // (An interval of a microsecond is this tree's "uncapped", `crate::frame::cap`.)
    if !on || (interval_us <= 1 && !matches!(limit, Limit::Fixed(_))) {
        return 0;
    }
    match limit {
        Limit::Off => 0,
        Limit::Base => interval_us,
        Limit::Output => interval_us.div_ceil(generated_each.saturating_add(1)),
        Limit::Fixed(us) => us,
    }
}

/// The limit as things stand; 0 without Streamline's Reflex.
fn limit_now(wanted: u8) -> u32 {
    static LIMIT: OnceLock<Limit> = OnceLock::new();
    let limit = *LIMIT.get_or_init(|| {
        let limit = parse_limit(&std::env::var("CMAC_SL_REFLEX_LIMIT").unwrap_or_default());
        if limit != Limit::Off {
            tracing::info!(?limit, "Reflex: Streamline's frame limit (CMAC_SL_REFLEX_LIMIT)");
        }
        limit
    });
    if limit == Limit::Off || !crate::slfg::reflex_ready() {
        return 0;
    }
    sl_limit_us(limit, wanted != Mode::Off as u8, crate::frame::interval_us(), crate::slfg::generated_each())
}

/// `CMAC_SL_REFLEX_SLEEP`: when `slReflexSleep` is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlSleep {
    /// Always, but for DLSS-G that runs through an unlocker (the MFG Unlocker
    /// or the DLSS INT8 one) with no limit set. vodka measured on an RTX 4090
    /// at 2x 17 to 20 stutters a lap without the sleep and 3.5 to 4 with it,
    /// and on an RTX 3070 with an unlocker steadier frames without it. The
    /// markers are given in every case.
    Auto,
    Always,
    Off,
}

fn parse_sl_sleep(value: &str) -> SlSleep {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => SlSleep::Auto,
        "1" | "on" | "true" | "always" => SlSleep::Always,
        "0" | "off" | "false" => SlSleep::Off,
        _ => {
            tracing::warn!(value, "Reflex: CMAC_SL_REFLEX_SLEEP is not auto, 1 or 0; auto");
            SlSleep::Auto
        }
    }
}

const fn should_sl_sleep(policy: SlSleep, generating: bool, unlocker: bool, limited: bool) -> bool {
    match policy {
        SlSleep::Auto => !(generating && unlocker) || limited,
        SlSleep::Always => true,
        SlSleep::Off => false,
    }
}

fn sl_sleep_now() -> bool {
    static POLICY: OnceLock<SlSleep> = OnceLock::new();
    let policy = *POLICY.get_or_init(|| {
        let policy = parse_sl_sleep(&std::env::var("CMAC_SL_REFLEX_SLEEP").unwrap_or_default());
        tracing::info!(?policy, "Reflex: Streamline's sleep before each game tick (CMAC_SL_REFLEX_SLEEP); auto leaves it out only under an unlocker");
        policy
    });
    should_sl_sleep(
        policy,
        crate::slfg::generated_each() != 0,
        crate::streamline::dlss_fg_unlocker_active(),
        GIVEN_LIMIT.load(Relaxed) != 0,
    )
}

/// `CMAC_REFLEX_SIM_END` (on; `0`: at the tick's return, as before
/// 2026-12-22): where a frame's simulation ends. After the first heap flip
/// the tick waits for the render thread, which is no simulation: the driver
/// took that wait for the title's own work.
fn sim_end_at_flip() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_REFLEX_SIM_END", "Reflex: the simulation ends at the tick's first heap flip")
}

/// `CMAC_REFLEX_TIGHT_PRESENT`, on unless `0`, as in vodka (it changes what the
/// driver paces by; no drive was measured with it here): the
/// submission ends before the first blocking wait of the frame clock, and the
/// present's markers stand tight around the swap chain's call, also with
/// Streamline. Not where the layer's own frame generation presents: its
/// markers stay where they were.
fn tight_present() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on_unless_off("CMAC_REFLEX_TIGHT_PRESENT");
        if on {
            tracing::info!("Reflex: the submission ends before our waits and the present's markers stand tight around it (CMAC_REFLEX_TIGHT_PRESENT)");
        }
        on
    })
}

/// NVAPI's `nvapi_QueryInterface`.
pub(crate) type Query = unsafe extern "C" fn(u32) -> *mut c_void;

/// NVAPI (`nvapi64.dll`), loaded and initialised: its query export, for
/// other callers (DLSS 5's driver check, `crate::dlss::nr`). `Err` where
/// the library or its driver is not there. From vodka 0.7.7, 2026-12-19.
pub(crate) fn interface() -> Result<Query, String> {
    static QUERY: OnceLock<Result<Query, String>> = OnceLock::new();
    QUERY
        .get_or_init(|| {
            use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
            let name: Vec<u16> = "nvapi64.dll\0".encode_utf16().collect();
            // SAFETY: a terminated name.
            let module = unsafe { LoadLibraryW(name.as_ptr()) };
            if module.is_null() {
                return Err("no nvapi64.dll: the card's driver is not NVIDIA's".into());
            }
            // SAFETY: a loaded module and a terminated name.
            let query = unsafe { GetProcAddress(module, c"nvapi_QueryInterface".as_ptr().cast()) }
                .ok_or("nvapi64.dll has no nvapi_QueryInterface")?;
            // SAFETY: the export is of that signature.
            let query: Query = unsafe { std::mem::transmute(query) };
            // SAFETY: as above.
            let initialize = unsafe { query(INITIALIZE) };
            if initialize.is_null() {
                return Err("NVAPI has no NvAPI_Initialize".into());
            }
            // SAFETY: NVAPI's initialisation, which takes nothing.
            let status = unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> i32>(initialize)() };
            if status != 0 {
                return Err(format!("NvAPI_Initialize: status {status}"));
            }
            Ok(query)
        })
        .clone()
}

fn load() -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let host = crate::host::host().ok_or("no host device")?;
    if crate::slfg::reflex_ready() {
        unsafe extern "C" fn unused_mode(_: *mut c_void, _: *mut SleepMode) -> i32 {
            -1
        }
        unsafe extern "C" fn unused_sleep(_: *mut c_void) -> i32 {
            -1
        }
        unsafe extern "C" fn unused_marker(_: *mut c_void, _: *mut Marker) -> i32 {
            -1
        }
        tracing::info!("Reflex: through Streamline (its frame generation needs Streamline's Reflex and PCL markers)");
        return Ok(Api { streamline: true, device: 0, set_sleep_mode: unused_mode, sleep: unused_sleep, marker: unused_marker, get_latency: None });
    }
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
    // 2026-12-15: LarpCity #6897. Missing telemetry must never turn off Reflex.
    // 2026-12-22: also for the automatic sleep policy, which goes by these
    // reports (`cpubound`): it had none outside a trial run.
    let get_latency = if crate::rev5::driver() || cpubound::policy() == cpubound::CpuSleep::Auto {
        find(0x1A58_7F9C, "NvAPI_D3D_GetLatency").ok().map(|f| {
            // SAFETY: the documented NVAPI function number and V1 signature.
            unsafe { std::mem::transmute::<*mut c_void, samples::GetLatency>(f) }
        })
    } else {
        None
    };
    Ok(Api { streamline: false, device: host.device.as_raw() as usize, set_sleep_mode, sleep, marker, get_latency })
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
    /// The frame whose submission ended before a wait of ours
    /// ([`submit_end_before_pace`]), and the thread that submits: a wait of
    /// another thread ends nothing.
    paced: Option<Frame>,
    thread: Option<std::thread::ThreadId>,
}

impl Submitting {
    /// The submit thread begins the oldest posted frame, or one of its own.
    fn begin(&mut self, number: impl FnOnce() -> u64) -> u64 {
        let frame = self.posted.pop_front().unwrap_or_else(|| (number(), false));
        self.paced = None;
        self.thread = Some(std::thread::current().id());
        self.current = Some(frame);
        frame.0
    }

    /// The frame whose submission ends before this thread's wait, once.
    fn end_before_pace(&mut self) -> Option<u64> {
        if self.thread != Some(std::thread::current().id()) {
            return None;
        }
        let current = self.current.take()?;
        self.paced = Some(current);
        Some(current.0)
    }

    /// The frame about to be presented, and whether its submission has yet to
    /// be marked as ended.
    fn present(&mut self, number: impl FnOnce() -> u64) -> (Frame, bool) {
        match (self.paced.take(), self.current.take()) {
            (Some(paced), _) => (paced, false),
            (None, Some(current)) => (current, true),
            (None, None) => ((number(), false), true),
        }
    }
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
/// Ticks since the last line that went without the sleep ([cpubound]).
static UNSLEPT: AtomicU64 = AtomicU64::new(0);

fn mark(api: &Api, frame: u64, kind: Kind) {
    let Some(_pairs) = activation::admit(frame, kind) else { return };
    // 2026-12-15: use the same Reflex ID for cross-thread CPU timing.
    crate::rev5::phase(frame, kind as usize);
    if matches!(kind, Kind::PresentStart) {
        cpubound::presented(frame);
    }
    if api.streamline {
        if crate::slfg::pcl_marker(frame, kind as u32) != 0 {
            REFUSED.fetch_add(1, Relaxed);
        }
        return;
    }
    let mut marker = Marker { version: version::<Marker>(), frame, kind: kind as u32, reserved0: 0, reserved: [0; 56] };
    // SAFETY: the host device and a structure of the version it names.
    if unsafe { (api.marker)(api.device as *mut c_void, &mut marker) } != 0 {
        REFUSED.fetch_add(1, Relaxed);
    }
}

fn parse_sleep_enabled(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// Whether [`tick_begin`] invokes the driver's pre-tick sleep (`CMAC_REFLEX_SLEEP`,
/// default `1`). Setting `CMAC_REFLEX_SLEEP=0` keeps Reflex initialized and all
/// Streamline PCL frame markers active (required by DLSS Frame Generation) while
/// allowing one queued frame ahead so copy-queue work can overlap with graphics
/// work instead of waiting behind the pre-tick sleep.
fn sleep_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_sleep_enabled(std::env::var("CMAC_REFLEX_SLEEP").ok().as_deref());
        if !on {
            tracing::info!(
                "Reflex: pre-tick CPU sleep disabled (CMAC_REFLEX_SLEEP=0); Streamline Reflex & PCL markers remain active for frame generation"
            );
        }
        on
    })
}

/// The title's update thread is about to run a game tick: the driver's
/// sleep, then the simulation of a new frame begins.
pub fn tick_begin() {
    // 2026-12-24. Our own wait, where it stands in for the driver's sleep.
    own::before_tick();
    let Some(api) = api() else {
        // (`CMAC_FRAME_TRACE`, a measurement: the tick's line and its time since the one before;
        // nothing without it or `CMAC_THIN_HITCH_MS`. 2026-12-18.)
        crate::frametrace::tick();
        return;
    };
    let frame = number();
    // 2026-12-20. Through NVAPI, the CPU-bound policy may pause the
    // driver's mode and skip its sleep (`CMAC_REFLEX_CPU_SLEEP`, vodka 0.8.1).
    // (2026-12-22: Streamline's has a policy of its own, `sl_sleep_now`.)
    let paced = if api.streamline { sl_sleep_now() } else { cpubound::pace(api) };
    if sleep_enabled() && !paced {
        UNSLEPT.fetch_add(1, Relaxed);
    }
    if sleep_enabled() && paced {
        let _zone = cmac_tracy::zone!("Reflex: the driver's sleep before the game tick");
        let before = Instant::now();
        let refused = if api.streamline {
            crate::slfg::reflex_sleep(frame) != 0
        } else {
            // SAFETY: the host device.
            unsafe { (api.sleep)(api.device as *mut c_void) != 0 }
        };
        if refused {
            REFUSED.fetch_add(1, Relaxed);
        }
        let us = before.elapsed().as_micros() as u64;
        // The hitch line (`CMAC_HITCH_MS`; vodka 360e65a, 2026-12-11).
        crate::host::note_hitch_us(crate::host::HITCH_REFLEX, us);
        slept(us);
    }
    // (As above, after the driver's sleep: 2026-12-18.)
    crate::frametrace::tick();
    TICK.store(frame, Relaxed);
    mark(api, frame, Kind::SimulationStart);
}

/// Counts a sleep before a game tick of `us` microseconds, for [`line`].
fn slept(us: u64) {
    SLEEPS.fetch_add(1, Relaxed);
    SLEPT_US.fetch_add(us, Relaxed);
    LONGEST_US.fetch_max(us, Relaxed);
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
    if frame != 0 && FLIPPED.swap(frame, Relaxed) != frame {
        // (The tick's number is taken, so that its return marks no second end.)
        if sim_end_at_flip()
            && TICK.swap(0, Relaxed) == frame
            && let Some(api) = api()
        {
            mark(api, frame, Kind::SimulationEnd);
        }
        crate::rev5::phase(frame, 6);
        if BUILT.swap(frame, Relaxed) != 0 {
            NOT_BEGUN.fetch_add(1, Relaxed);
        }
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
    crate::rev5::phase(frame.0, 7);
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
    let frame = submitting().begin(number);
    mark(api, frame, Kind::SubmitStart);
}

/// The submit thread is about to wait for the frame clock ([`crate::frame`]):
/// its frame's submission ends here, before the wait and not after it
/// ([`tight_present`]).
pub(crate) fn submit_end_before_pace() {
    if !tight_present() || layer_presents() {
        return;
    }
    let Some(api) = api() else { return };
    let ended = submitting().end_before_pace();
    if let Some(frame) = ended {
        mark(api, frame, Kind::SubmitEnd);
    }
}

/// Whether the layer's own frame generation makes the presents, on a thread
/// of its own (`crate::dlssfg`).
fn layer_presents() -> bool {
    crate::dlssfg::generated_each() != 0
}

// 2026-12-15: adapted from LarpCity #6864 (1d24bd6, GPL-3.0-or-later).
// Move the native trial's boundaries past composition. A skipped picture ends
// submission without claiming a present. Keep the existing frame-generation
// callbacks, tick rate and normal markers exactly where they were.
pub(crate) struct Presentation {
    frame: u64,
    deferred: bool,
    completed: bool,
    /// The submission's end is still to be marked (`deferred` only).
    submitting: bool,
}

impl Presentation {
    pub(crate) fn display<T>(&mut self, call: impl FnOnce() -> T) -> T {
        if self.deferred && !self.completed {
            if let Some(api) = api() {
                if self.submitting {
                    mark(api, self.frame, Kind::SubmitEnd);
                }
                mark(api, self.frame, Kind::PresentStart);
            }
            let shown = call();
            present_end(self.frame);
            self.completed = true;
            shown
        } else {
            call()
        }
    }

    pub(crate) fn finish(self) {
        if !self.deferred {
            present_end(self.frame);
        } else if !self.completed && self.submitting && let Some(api) = api() {
            mark(api, self.frame, Kind::SubmitEnd);
        }
    }
}

pub(crate) fn present_begin() -> Presentation {
    let Some(api) = api() else { return Presentation { frame: 0, deferred: false, completed: false, submitting: false } };
    let ((frame, ticked), submitting) = submitting().present(number);
    if ticked { &OF_A_TICK } else { &OF_THEIR_OWN }.fetch_add(1, Relaxed);
    // 2026-12-15: allow the same native boundaries without taking any
    // timing samples during a measured run. Keep generation on its own path.
    let deferred = (crate::rev5::markers() || crate::rev5::boundaries())
        && crate::dlssfg::asked_count() == 0
        && !crate::slfg::live() && !crate::xefg::on();
    // (2026-12-22, vodka v0.9.0: the submission ends here at the latest, and
    // the present's start waits for the swap chain's call, [`tight_present`].)
    let tight = tight_present() && !layer_presents();
    if submitting && (tight || !deferred) {
        mark(api, frame, Kind::SubmitEnd);
    }
    if !tight && !deferred {
        mark(api, frame, Kind::PresentStart);
    }
    PRESENTING.store(frame, Relaxed);
    Presentation { frame, deferred: deferred || tight, completed: false, submitting: submitting && deferred && !tight }
}

/// The number of the frame being presented (0: none, Reflex inactive), for
/// Streamline's tags of it (`crate::slfg`).
static PRESENTING: AtomicU64 = AtomicU64::new(0);

pub(crate) fn presenting() -> u64 {
    if ACTIVE.load(Relaxed) { PRESENTING.load(Relaxed) } else { 0 }
}

/// The present [`present_begin`] opened has been made.
pub(crate) fn present_end(frame: u64) {
    if frame != 0
        && let Some(api) = api()
    {
        mark(api, frame, Kind::PresentEnd);
    }
}

/// The log's lines of what was counted since the last, while the mode is
/// on, right after the frame line (`crate::host`'s meter): the sleeps for a
/// release build too, indented as that line's continuation, where there
/// were any (none with `CMAC_REFLEX_SLEEP=0` or without a game tick).
pub(crate) fn line() {
    // Taken while the mode is off too: sleeps from before it went off are
    // not of the time since the last line once it is on again.
    let sleeps = SLEEPS.swap(0, Relaxed);
    let slept = SLEPT_US.swap(0, Relaxed);
    let longest = LONGEST_US.swap(0, Relaxed);
    let unslept = UNSLEPT.swap(0, Relaxed);
    own::line();
    if !ACTIVE.load(Relaxed) {
        return;
    }
    cpubound::auto_line(unslept);
    // 2026-12-15: sample from the periodic meter in diagnostic trials only.
    if crate::rev5::driver() && let Some(s) = samples::latency_since_line() {
        tracing::info!("Rev 6 Reflex driver intervals {s}");
    }
    if sleeps != 0 {
        tracing::info!(
            "  Reflex: {} sleeps before a game tick since the last line, {:.1} ms on average, the longest {:.1} ms",
            sleeps,
            slept as f64 / 1e3 / sleeps as f64,
            longest as f64 / 1e3,
        );
    }
    tracing::debug!(
        "Reflex since the last line: {} sleeps before a game tick, {:.1} ms on average, the longest {:.1} ms; presents with a tick's frame number {} and with one of their own {}; built frames the render thread did not begin {} and posted ones the submit thread did not {}; calls refused {}",
        sleeps,
        slept as f64 / 1e3 / sleeps.max(1) as f64,
        longest as f64 / 1e3,
        OF_A_TICK.swap(0, Relaxed),
        OF_THEIR_OWN.swap(0, Relaxed),
        NOT_BEGUN.swap(0, Relaxed),
        NOT_RUN.swap(0, Relaxed),
        REFUSED.swap(0, Relaxed),
    );
}

/// For tests of [`line`] through the frame meter (`crate::host`'s
/// `meter_tests`, under their lock: the mode and the counts are
/// process-wide).
#[cfg(test)]
pub(crate) mod testing {
    use super::{ACTIVE, LONGEST_US, Relaxed, SLEEPS, SLEPT_US};

    /// The mode on, as if the driver had taken it, until dropped; then off
    /// with no sleeps counted.
    pub(crate) struct On;

    impl On {
        pub(crate) fn new() -> Self {
            ACTIVE.store(true, Relaxed);
            On
        }
    }

    impl Drop for On {
        fn drop(&mut self) {
            ACTIVE.store(false, Relaxed);
            for count in [&SLEEPS, &SLEPT_US, &LONGEST_US] {
                count.store(0, Relaxed);
            }
        }
    }

    /// A sleep before a game tick of `us` microseconds, counted as
    /// `tick_begin` counts the driver's.
    pub(crate) fn slept(us: u64) {
        super::slept(us);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fallback_applies_latest_request_and_keeps_streamline_promotion() {
        use super::{Mode, effective};
        for mode in [Mode::Off, Mode::On, Mode::Boost] {
            let wanted = mode as u8;
            assert_eq!(effective(wanted, true, false, false), (Mode::Off as u8, true));
            assert_eq!(effective(wanted, true, true, false), (wanted, false));
            for force in [false, true] {
                assert_eq!(effective(wanted, false, force, false), (wanted, false));
                assert_eq!(effective(wanted, false, force, true), (wanted.max(Mode::On as u8), false));
            }
        }
    }

    use super::parse_sleep_enabled;

    // From vodka v0.9.0's tests, 2026-12-22.
    #[test]
    fn the_streamline_limit_follows_the_cap_and_only_where_one_is_set() {
        use super::{Limit, parse_limit, sl_limit_us};
        for limit in [Limit::Off, Limit::Base, Limit::Output, Limit::Fixed(12_000)] {
            assert_eq!(sl_limit_us(limit, false, 33_333, 1), 0);
        }
        for limit in [Limit::Off, Limit::Base, Limit::Output] {
            assert_eq!(sl_limit_us(limit, true, 0, 1), 0);
            // Uncapped here is a tick every microsecond: no limit.
            assert_eq!(sl_limit_us(limit, true, 1, 1), 0);
        }
        assert_eq!(sl_limit_us(Limit::Off, true, 33_333, 1), 0);
        assert_eq!(sl_limit_us(Limit::Base, true, 33_333, 1), 33_333);
        assert_eq!(sl_limit_us(Limit::Fixed(12_000), true, 33_333, 1), 12_000);
        assert_eq!(sl_limit_us(Limit::Output, true, 33_333, 0), 33_333);
        assert_eq!(sl_limit_us(Limit::Output, true, 33_333, 1), 16_667);
        assert_eq!(sl_limit_us(Limit::Output, true, 33_333, 3), 8_334);
        for (value, limit) in [
            ("", Limit::Off),
            (" off ", Limit::Off),
            ("0", Limit::Off),
            ("base", Limit::Base),
            ("output", Limit::Output),
            ("8333", Limit::Fixed(8_333)),
            ("999", Limit::Off),
            ("200001", Limit::Off),
            ("fast", Limit::Off),
        ] {
            assert_eq!(parse_limit(value), limit, "{value}");
        }
    }

    #[test]
    fn the_streamline_sleep_is_left_out_only_under_an_unlocker_unless_asked_for() {
        use super::{SlSleep, parse_sl_sleep, should_sl_sleep};
        for (value, policy) in [
            ("", SlSleep::Auto),
            ("auto", SlSleep::Auto),
            ("sometimes", SlSleep::Auto),
            ("1", SlSleep::Always),
            (" Always ", SlSleep::Always),
            ("0", SlSleep::Off),
            ("OFF", SlSleep::Off),
        ] {
            assert_eq!(parse_sl_sleep(value), policy, "{value}");
        }
        for (generating, unlocker) in [(false, false), (true, false), (false, true), (true, true)] {
            assert_eq!(should_sl_sleep(SlSleep::Auto, generating, unlocker, false), !(generating && unlocker));
            assert!(should_sl_sleep(SlSleep::Auto, generating, unlocker, true));
            assert!(should_sl_sleep(SlSleep::Always, generating, unlocker, false));
            assert!(!should_sl_sleep(SlSleep::Off, generating, unlocker, true));
        }
    }

    #[test]
    fn a_wait_ends_the_submission_once_and_only_on_the_thread_that_submits() {
        use super::Submitting;
        let mut s = Submitting::default();
        s.posted.push_back((7, true));
        assert_eq!(s.begin(|| unreachable!()), 7);
        std::thread::scope(|scope| {
            let s = &mut s;
            scope.spawn(move || assert_eq!(s.end_before_pace(), None));
        });
        assert_eq!(s.end_before_pace(), Some(7));
        assert_eq!(s.end_before_pace(), None);
        // The present carries the frame, its submission marked already.
        assert_eq!(s.present(|| unreachable!()), ((7, true), false));
        // The next has no wait: the present ends its submission.
        assert_eq!(s.begin(|| 8), 8);
        assert_eq!(s.present(|| unreachable!()), ((8, false), true));
        // A frame that ended before a wait and was never presented is not the next one's.
        assert_eq!(s.begin(|| 9), 9);
        assert_eq!(s.end_before_pace(), Some(9));
        assert_eq!(s.begin(|| 10), 10);
        assert_eq!(s.present(|| unreachable!()), ((10, false), true));
        // A present with no origin event takes a number of its own.
        assert_eq!(s.present(|| 11), ((11, false), true));
    }

    #[test]
    fn reflex_sleep_defaults_on_and_honors_disable_values() {
        assert!(parse_sleep_enabled(None));
        assert!(parse_sleep_enabled(Some("")));
        assert!(parse_sleep_enabled(Some("1")));
        assert!(parse_sleep_enabled(Some("true")));
        assert!(!parse_sleep_enabled(Some("0")));
        assert!(!parse_sleep_enabled(Some("off")));
        assert!(!parse_sleep_enabled(Some("FALSE")));
        assert!(!parse_sleep_enabled(Some(" no ")));
    }
}
