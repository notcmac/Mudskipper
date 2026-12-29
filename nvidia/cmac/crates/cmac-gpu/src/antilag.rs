//! AMD Radeon Anti-Lag 2 (the F1 menu's option, or `CMAC_ANTILAG2=1`; off
//! by default): asks the AMD driver (`amdxc64.dll`,
//! `AmdExtD3DCreateInterface`) to pace each frame's game tick right before
//! the title reads input.
//!
//! It needs no `is_amd()` gate: it does nothing until asked, and on a card of another
//! make the driver's extension is not there (said once, as below).
//!
//! The SDK asks for its `Update` immediately before the application reads
//! the frame's input, which for this title is the start of a game tick on
//! its update thread (`apps/cmac` `hooks::ingame_ticking`, before
//! `reflex::tick_begin`). The submit thread runs the frame a tick or two
//! after the update that read the input, so a call there would pace the
//! wrong frame; the update thread is where Reflex sleeps for the same
//! reason ([`crate::reflex`]). Outside the game (menus, the loading screen)
//! no tick runs and the driver is not called: the last mode it was given
//! stands until the next tick.
//!
//! - Off by default: nothing is looked for, loaded or called until the
//!   option is asked for ([`set`], from the settings at start or from the
//!   menu while the title runs). The ask reaches the driver at the next
//!   game tick; turning it off gives the driver `MODE_OFF` at that tick,
//!   once, and then nothing more (the interface stays, unused).
//! - Automatically off while frame generation runs (Anti-Lag 2 and
//!   generated frames both pace the queue): the driver is told off once as
//!   soon as [`crate::dlssfg`] or Streamline's DLSS-G generates, and on
//!   again once it stops.
//! - A silent no-op, logged once, when the AMD driver extension is
//!   unavailable: a card of another make (`amdxc64.dll` not loaded) or a
//!   driver that does not export `AmdExtD3DCreateInterface`/refuses the
//!   interface. The tick path then costs one atomically-loaded flag.
//!
//! Windows only; on other targets the module is empty (the caller is the
//! Windows-only title hook in `apps/cmac`).

#![cfg(windows)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::core::{GUID, HRESULT, Interface};

/// `IAmdExtAntiLagApi` (`44085fbe-e839-40c5-bf38-0ebc5ab4d0a6`).
const IID_ANTI_LAG: GUID = GUID::from_u128(0x44085fbe_e839_40c5_bf38_0ebc5ab4d0a6);

/// SDK `APIData_v1`: 32 bytes.
#[repr(C)]
struct ApiDataV1 {
    size: u32,
    version: u32,
    /// [`MODE_ON`] or [`MODE_OFF`].
    mode: u32,
    control: *const u8,
    control_len: u32,
    max_fps: u32,
}
const _: () = assert!(std::mem::size_of::<ApiDataV1>() == 32);

/// The SDK's modes (`ffx_antilag2_dx12.h`: 0 quiet, 1 on, 2 off).
const MODE_ON: u32 = 1;
const MODE_OFF: u32 = 2;

impl ApiDataV1 {
    fn mode(mode: u32) -> ApiDataV1 {
        ApiDataV1 { size: 32, version: 1, mode, control: std::ptr::null(), control_len: 0, max_fps: 0 }
    }
}

/// `IUnknown` + `Update`.
#[repr(C)]
struct Vtbl {
    _query: usize,
    _add_ref: usize,
    release: unsafe extern "system" fn(this: *mut c_void) -> u32,
    update: unsafe extern "system" fn(this: *mut c_void, data: *mut c_void) -> HRESULT,
}

struct Api(*mut c_void);
// SAFETY: driver interface is invoked serially at tick_start(), matching SDK rules.
unsafe impl Send for Api {}
// SAFETY: shared through the OnceLock; every call on it (`update`) is made
// with GIVING held, so no two overlap.
unsafe impl Sync for Api {}

impl Api {
    /// The SDK's `Update`: the mode (and no frame cap), once per frame.
    fn update(&self, mode: u32) -> HRESULT {
        let mut data = ApiDataV1::mode(mode);
        // SAFETY: live interface returned by AmdExtD3DCreateInterface; first word is its vtable;
        // `data` lives through the call.
        unsafe {
            let vtbl = *(self.0 as *const *const Vtbl);
            ((*vtbl).update)(self.0, (&raw mut data).cast())
        }
    }
}

impl Api {
    /// The SDK's `Update` with data of another version (`APIData_v2`: [`ApiDataV2`]).
    fn update_raw(&self, data: *mut c_void) -> HRESULT {
        // SAFETY: as [`Api::update`]; `data` is the caller's, live through the call.
        unsafe {
            let vtbl = *(self.0 as *const *const Vtbl);
            ((*vtbl).update)(self.0, data)
        }
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        // SAFETY: `Api` owns the one reference AmdExtD3DCreateInterface handed
        // out; releasing it once here frees an interface `create()` refused.
        unsafe {
            let vtbl = *(self.0 as *const *const Vtbl);
            ((*vtbl).release)(self.0);
        }
    }
}

/// What the layer's settings ask for: off until they give a value (the
/// file, `CMAC_ANTILAG2`, or the F10 menu, through `cmac_hle::settings`).
static WANTED: AtomicBool = AtomicBool::new(false);
/// The mode last given to the driver ([`MODE_ON`] or [`MODE_OFF`]),
/// [`NONE`] before the first tick that gave one.
static GIVEN: AtomicU32 = AtomicU32::new(NONE);
/// The ask the driver was last given [`GIVEN`] for: whether the layer was
/// asked for Anti-Lag 2 at that call, which tells a change of the option
/// from one of frame generation in the log.
static ASKED: AtomicBool = AtomicBool::new(false);
const NONE: u32 = u32::MAX;
/// Serializes the driver's calls (the SDK's are not to overlap).
static GIVING: Mutex<()> = Mutex::new(());

/// Asks for Anti-Lag 2 (`on`) or for it off, from any thread at any time:
/// the settings do this at start and the menu while the title runs. The
/// driver hears it at the next game tick; while off, nothing is loaded.
pub fn set(on: bool) {
    WANTED.store(on, Relaxed);
}

/// For the settings menu: how Anti-Lag 2 stands now. Empty while it runs;
/// otherwise why it cannot, or where the last change went.
pub fn status() -> String {
    if !wanted() {
        return String::new();
    }
    // The driver's absence first: frame generation stopping would not help.
    if let Some(Err(why)) = API.get() {
        return cmac_core::i18n::format("status.not_there", &[why]);
    }
    if fg_enabled() {
        return cmac_core::i18n::text("status.antilag2_frame_generation").to_owned();
    }
    match API.get() {
        Some(Ok(_)) if GIVEN.load(Relaxed) == MODE_ON => String::new(),
        _ => cmac_core::i18n::text("status.antilag2_next_tick").to_owned(),
    }
}

pub(crate) fn should_run(wanted: bool, fg_enabled: bool) -> bool {
    wanted && !fg_enabled
}

fn wanted() -> bool {
    WANTED.load(Relaxed)
}

/// Whether frames are being generated: the same condition `crate::dlssfg`
/// takes its generation gate by, so Anti-Lag yields exactly while a
/// generated frame is pacing the queue.
///
/// - cmac's own NGX/FSR path: a count was taken at a present
///   (`generated_each() != 0`);
/// - Streamline's DLSS-G: it owns the frame generation and a count is asked
///   for (`slfg::live() && dlssfg::asked_count() != 0`), since that backend
///   generates at each present without a count of ours.
fn fg_enabled() -> bool {
    // (GDFG with its marks asked for keeps Anti-Lag 2 on, as the AMD engine did: [`gdfg_keeps_on`].
    // Mud-Vision keeps it on too: [`mudvision_keeps_on`], false whenever Mud-Vision is off.)
    fg_holds(crate::dlssfg::generated_each() != 0, gdfg_keeps_on() || mudvision_keeps_on())
        || (crate::slfg::live() && crate::dlssfg::asked_count() != 0)
        // Intel's XeSS frame generation swap chain presents and paces with its own latency
        // library.
        || crate::xefg::presents()
}

/// dlssfg's own generation (GDFG or NGX) holds Anti-Lag 2 off (pure): it generates and nothing keeps
/// Anti-Lag 2 on beside it (GDFG's marks, or Mud-Vision).
fn fg_holds(generating: bool, kept_on: bool) -> bool {
    generating && !kept_on
}

/// The driver's interface, or why there is none; looked for at the first
/// tick that asks for it, and never while the option is off.
static API: OnceLock<Result<Api, String>> = OnceLock::new();

/// The driver's interface: `make` allows the first call to create it.
fn api(make: bool) -> Option<&'static Api> {
    let loaded = if make {
        API.get_or_init(|| {
            let made = crate::host::host()
                .map(|h| h.device.clone())
                .ok_or_else(|| "no host device".to_owned())
                .and_then(|device| create(&device));
            match &made {
                Ok(_) => tracing::info!("Anti-Lag 2 active"),
                Err(why) => tracing::info!("Anti-Lag 2 requested but unavailable: {why}"),
            }
            made
        })
    } else {
        API.get()?
    };
    loaded.as_ref().ok()
}

fn create(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) -> Result<Api, String> {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows::core::s;
    type Create = unsafe extern "system" fn(
        outer: *mut c_void,
        riid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT;
    // SAFETY: queries already-loaded AMD D3D12 user-mode driver DLL.
    let module = unsafe { GetModuleHandleA(s!("amdxc64.dll")) }
        .map_err(|_| "amdxc64.dll not loaded".to_owned())?;
    // SAFETY: resolves documented AMD extension factory export.
    let proc = unsafe { GetProcAddress(module, s!("AmdExtD3DCreateInterface")) }
        .ok_or_else(|| "driver does not export AmdExtD3DCreateInterface".to_owned())?;
    // SAFETY: matches AMD Anti-Lag 2 SDK factory signature.
    let create_fn: Create = unsafe { std::mem::transmute(proc) };
    let mut out = std::ptr::null_mut();
    // SAFETY: host D3D12 device passed as outer IUnknown; out is local stack storage.
    let hr = unsafe { create_fn(device.as_raw(), &IID_ANTI_LAG, &mut out) };
    if hr.is_err() || out.is_null() {
        return Err(format!("driver returned no IAmdExtAntiLagApi ({hr:?})"));
    }
    let api = Api(out);
    let hr = api.update(MODE_ON);
    if hr.is_err() {
        return Err(format!("driver refused Anti-Lag 2 initialization ({hr:?})"));
    }
    Ok(api)
}

/// One game tick's start, on the title's update thread, before the tick
/// reads the pad: on while no frame is generated, told off once when
/// generation starts. The mode is given at every tick, as the SDK asks.
///
/// Outside the game there is no tick, so the driver is not called there;
/// the last mode it was given stands. Turning the option off (the menu) is
/// given at the next tick, once, and then nothing.
pub fn tick_start() {
    // Mud-Vision's tick times and 1017 window: one atomic load while Mud-Vision is off.
    if crate::gdfg::mudvision::on() {
        mudvision_tick();
    }
    let wanted = wanted();
    // Off, and the driver is not on (never told, or already told off):
    // nothing to load or take back. This is all a tick costs without the
    // option, before and after it was ever on.
    if !wanted && GIVEN.load(Relaxed) != MODE_ON {
        return;
    }
    let run = should_run(wanted, fg_enabled());
    let mode = if run { MODE_ON } else { MODE_OFF };
    let _one = GIVING.lock().unwrap_or_else(PoisonError::into_inner);
    let given = GIVEN.load(Relaxed);
    // Off, and the driver already knows (or was never told): nothing more
    // to say.
    if !run && given != MODE_ON {
        return;
    }
    // Only a tick that runs Anti-Lag 2 may create the interface: frame
    // generation starting or the option going off uses the one there is.
    let fresh = run && API.get().is_none();
    let Some(api) = api(run) else {
        return;
    };
    // An interface made at this tick was given MODE_ON by `create`: that was
    // this tick's Update, and a second would count as another frame.
    let hr = if fresh { HRESULT(0) } else { timed(false, || api.update(mode)) };
    if hr.is_err() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!(?hr, run, "Anti-Lag 2: the driver refused a tick's update (said once)"));
    } else if given != NONE && run != (given == MODE_ON) {
        if wanted != ASKED.load(Relaxed) {
            tracing::info!("Anti-Lag 2 {}", if run { "on" } else { "off" });
        } else {
            tracing::info!("Anti-Lag 2: frame generation {}", if run { "stopped, on again" } else { "started, off" });
        }
    }
    ASKED.store(wanted, Relaxed);
    GIVEN.store(mode, Relaxed);
    drop(_one);
    update_window(mode == MODE_ON);
}

// ---- Lane gdfg2 (2026-12-22): frame generation's marks with GDFG, ported from Mudskipper's AMD engine ----

/// The header's `APIData_v2`: frame generation's marks (the flags below),
/// the frame's index always 0 as the header gives it (the AMD engine's).
#[repr(C)]
struct ApiDataV2 {
    size: u32,
    version: u32,
    flags: u32,
    frame: u64,
    reserved: [u64; 19],
}
const _: () = assert!(std::mem::size_of::<ApiDataV2>() == 176 && std::mem::offset_of!(ApiDataV2, frame) == 16);

/// `APIData_v2::Flags`: `signalFgFrameType`, `isInterpolatedFrame` and
/// `signalEndOfFrameIdx`.
const SIGNAL_FG_FRAME_TYPE: u32 = 1 << 2;
const IS_INTERPOLATED: u32 = 1 << 3;
const SIGNAL_END_OF_FRAME: u32 = 1 << 5;

impl ApiDataV2 {
    fn new(flags: u32) -> ApiDataV2 {
        ApiDataV2 { size: std::mem::size_of::<ApiDataV2>() as u32, version: 2, flags, frame: 0, reserved: [0; 19] }
    }
}

/// `CMAC_GDFG_ANTILAG_MARKS=1` (or the AMD engine's `MUD_ANTILAG_FG_MARKS=1`; off by default): with
/// Anti-Lag 2 asked for and GDFG generating, Anti-Lag 2 stays on (as it did with the AMD engine's own frame
/// generation) and the driver is given the header's two frame generation marks, which it asks for while
/// frames are generated: `MarkEndOfFrameRendering` once the title's frame is submitted, at its present
/// ([`gdfg_end_of_rendering`]), and `SetFrameGenFrameType` just before each of our presents, generated
/// or real ([`gdfg_frame_type`]). Other generators: as before (Anti-Lag 2 off while they generate).
pub(crate) fn gdfg_marks() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = |name: &str| std::env::var(name).ok().is_some_and(|v| matches!(v.trim(), "1" | "on"));
        let on = asked("CMAC_GDFG_ANTILAG_MARKS") || asked("MUD_ANTILAG_FG_MARKS");
        if on {
            tracing::info!("Anti-Lag 2: on with GDFG, with frame generation's marks (CMAC_GDFG_ANTILAG_MARKS)");
        }
        if mudskipper_blackbox::running() {
            mudskipper_blackbox::setting("gdfg.antilag_marks", if on { "1" } else { "0" });
        }
        on
    })
}

/// GDFG generates and its marks are asked for: Anti-Lag 2 does not yield to it.
fn gdfg_keeps_on() -> bool {
    gdfg_marks() && crate::dlssfg::running() == Some(crate::dlssfg::Generator::Gdfg)
}

/// Marks sent since the last [`gdfg_marks_window`]: frame ends, generated frames' types, real frames'
/// types, and those the driver refused.
static MARKS: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];
const MARK_END: usize = 0;
const MARK_GENERATED: usize = 1;
const MARK_REAL: usize = 2;
const MARK_REFUSED: usize = 3;

/// The marks counted since the last call, if any were (for the black box's `gdfg_marks`).
pub(crate) fn gdfg_marks_window() -> Option<[u64; 4]> {
    let counts = MARKS.each_ref().map(|m| m.swap(0, Relaxed));
    counts.iter().any(|&n| n != 0).then_some(counts)
}

/// Sends the mark `flags`, counted as `kind`, where Anti-Lag 2 runs now (the driver last given
/// [`MODE_ON`]). A refusal is counted and said once (a driver without the header's version 2 data).
fn mark(flags: u32, kind: usize) {
    // Under Mud-Vision its own marks are given ([`mudvision_mark`]): never both for one present.
    if !gdfg_keeps_on() || crate::gdfg::mudvision::on() {
        return;
    }
    let _one = GIVING.lock().unwrap_or_else(PoisonError::into_inner);
    if GIVEN.load(Relaxed) != MODE_ON {
        return;
    }
    let Some(api) = api(false) else { return };
    let mut data = ApiDataV2::new(flags);
    let hr = timed(true, || api.update_raw((&raw mut data).cast()));
    // S_OK and S_FALSE are both success.
    if hr.0 == 0 || hr.0 == 1 {
        MARKS[kind].fetch_add(1, Relaxed);
    } else {
        MARKS[MARK_REFUSED].fetch_add(1, Relaxed);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!(?hr, flags, "Anti-Lag 2: the driver refused a frame generation mark (GDFG; said once)"));
    }
}

/// The title's frame is submitted and about to be presented through GDFG.
pub(crate) fn gdfg_end_of_rendering() {
    mark(SIGNAL_END_OF_FRAME, MARK_END);
}

/// One of our presents is about to be made: of a generated picture (`true`) or the title's own.
pub(crate) fn gdfg_frame_type(generated: bool) {
    mark(SIGNAL_FG_FRAME_TYPE | if generated { IS_INTERPOLATED } else { 0 }, if generated { MARK_GENERATED } else { MARK_REAL });
}

// ---- Mud-Vision (lane L18, interfaces §1.13): Anti-Lag 2 beside the AMD-only slides ----
//
// Under Mud-Vision (`gdfg::mudvision::on()`, AMD only, off by default) Anti-Lag 2 does not yield to frame
// generation: Mud-Vision adds no hold of the title's frame. `CMAC_AMD_MUDVISION_ANTILAG` picks the variant:
// - `plain` (default): no frame generation marks at all;
// - `marks`: `MarkEndOfFrameRendering` at N's present ([`mudvision_end_of_rendering`]) and
//   `SetFrameGenFrameType` before each of our presents, slides as interpolated ([`mudvision_frame_type`]).
// Every 5 s the black box's `mudvision_antilag` (1017). GDFG's own rule and its 873 `gdfg_marks` are unchanged;
// with Mud-Vision off nothing here runs (each entry is one atomic load).

use crate::gdfg::mudvision::switches::AntiLag as MvAntiLag;

/// Whether Mud-Vision keeps Anti-Lag 2 on (pure): in both variants, whenever it runs.
fn mudvision_keeps_on_for(on: bool, _variant: MvAntiLag) -> bool {
    on
}

/// Whether Mud-Vision gives the driver frame generation marks (pure): the `marks` variant only.
fn mudvision_marks_for(on: bool, variant: MvAntiLag) -> bool {
    on && variant == MvAntiLag::Marks
}

/// Mud-Vision runs: Anti-Lag 2 does not yield to it (both variants).
fn mudvision_keeps_on() -> bool {
    let on = crate::gdfg::mudvision::on();
    on && mudvision_keeps_on_for(on, crate::gdfg::mudvision::config().antilag)
}

/// Mud-Vision runs with `CMAC_AMD_MUDVISION_ANTILAG=marks`.
fn mudvision_marks() -> bool {
    let on = crate::gdfg::mudvision::on();
    on && mudvision_marks_for(on, crate::gdfg::mudvision::config().antilag)
}

/// Mud-Vision's marks since the last 1017 window: frame ends, slides' types, real frames' types, refused
/// (indexed as [`MARKS`]).
static MV_MARKS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Ticks under Mud-Vision since the last window: all of them, and those begun with the driver on.
static MV_TICKS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// The last two tick starts' QPC under Mud-Vision (0: none yet): the earlier, the later.
static MV_TICK_QPC: TickPair = TickPair::new();

/// Two tick times written by one thread (the update thread) and read whole by another (the present side):
/// a sequence lock. The writer makes the count odd, writes both, makes it even; a reader takes the pair only
/// when the count was even and unchanged around its reads, so it never sees the later time of one tick with the
/// earlier of another (review 4: a torn pair spans two tick intervals).
struct TickPair {
    seq: AtomicU64,
    times: [AtomicI64; 2],
}

impl TickPair {
    const fn new() -> Self {
        Self { seq: AtomicU64::new(0), times: [AtomicI64::new(0), AtomicI64::new(0)] }
    }

    /// The one writer: `now` becomes the later time, the later one before it the earlier.
    fn push(&self, now: i64) {
        use std::sync::atomic::{Ordering::Release, fence};
        let s = self.seq.load(Relaxed);
        self.seq.store(s.wrapping_add(1), Relaxed);
        fence(Release);
        let before = self.times[1].load(Relaxed);
        self.times[0].store(before, Relaxed);
        self.times[1].store(now, Relaxed);
        self.seq.store(s.wrapping_add(2), Release);
    }

    /// Both times of one write (earlier, later); None while a write is under way after a few tries.
    fn read(&self) -> Option<(i64, i64)> {
        use std::sync::atomic::{Ordering::Acquire, fence};
        for _ in 0..8 {
            let s1 = self.seq.load(Acquire);
            if s1 % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let pair = (self.times[0].load(Relaxed), self.times[1].load(Relaxed));
            fence(Acquire);
            if self.seq.load(Relaxed) == s1 {
                return Some(pair);
            }
        }
        None
    }
}
/// The last 1017 window's end, ms since [`since_start_ms`]'s start (0: none yet).
static MV_WINDOW_AT: AtomicU64 = AtomicU64::new(0);

/// As [`mark`], for Mud-Vision: sent only where Anti-Lag 2 runs now and the `marks` variant is asked.
fn mudvision_mark(flags: u32, kind: usize) {
    if !mudvision_marks() {
        return;
    }
    let _one = GIVING.lock().unwrap_or_else(PoisonError::into_inner);
    if GIVEN.load(Relaxed) != MODE_ON {
        return;
    }
    let Some(api) = api(false) else { return };
    let mut data = ApiDataV2::new(flags);
    let hr = timed(true, || api.update_raw((&raw mut data).cast()));
    // S_OK and S_FALSE are both success.
    if hr.0 == 0 || hr.0 == 1 {
        MV_MARKS[kind].fetch_add(1, Relaxed);
    } else {
        MV_MARKS[MARK_REFUSED].fetch_add(1, Relaxed);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(?hr, flags, "Anti-Lag 2: the driver refused a frame generation mark (Mud-Vision; said once)")
        });
    }
}

/// N is submitted and about to be presented under Mud-Vision. `marks`: `MarkEndOfFrameRendering`; `plain`:
/// nothing.
pub(crate) fn mudvision_end_of_rendering() {
    mudvision_mark(SIGNAL_END_OF_FRAME, MARK_END);
}

/// One of Mud-Vision's presents is about to be made: a slide (`true`, marked interpolated) or the title's own
/// frame. `marks`: `SetFrameGenFrameType`; `plain`: nothing.
pub(crate) fn mudvision_frame_type(slide: bool) {
    let (flags, kind) = if slide {
        (SIGNAL_FG_FRAME_TYPE | IS_INTERPOLATED, MARK_GENERATED)
    } else {
        (SIGNAL_FG_FRAME_TYPE, MARK_REAL)
    };
    mudvision_mark(flags, kind);
}

/// The last two tick starts' QPC times (earlier, later) while Mud-Vision runs; `None` until two were seen.
/// The sim step's tick source (`mudvision::simstep`). Nothing is stored while Mud-Vision is off.
pub(crate) fn tick_times() -> Option<(i64, i64)> {
    let (earlier, later) = MV_TICK_QPC.read()?;
    tick_pair(earlier, later)
}

/// Both stored and in order (pure).
fn tick_pair(earlier: i64, later: i64) -> Option<(i64, i64)> {
    (earlier > 0 && later >= earlier).then_some((earlier, later))
}

fn qpc() -> i64 {
    let mut count = 0;
    // SAFETY: a valid out pointer.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut count) };
    count
}

/// A tick's start under Mud-Vision (the update thread): its QPC, the tick counts, the 1017 window when due.
fn mudvision_tick() {
    let now = qpc();
    MV_TICK_QPC.push(now);
    MV_TICKS[0].fetch_add(1, Relaxed);
    if GIVEN.load(Relaxed) == MODE_ON {
        MV_TICKS[1].fetch_add(1, Relaxed);
    }
    let ms = since_start_ms();
    let at = MV_WINDOW_AT.load(Relaxed);
    if at == 0 {
        let _ = MV_WINDOW_AT.compare_exchange(0, ms, Relaxed, Relaxed);
        return;
    }
    if ms.saturating_sub(at) < WINDOW_MS || MV_WINDOW_AT.compare_exchange(at, ms, Relaxed, Relaxed).is_err() {
        return;
    }
    let marks = MV_MARKS.each_ref().map(|m| m.swap(0, Relaxed));
    let ticks = MV_TICKS.each_ref().map(|t| t.swap(0, Relaxed));
    let variant = crate::gdfg::mudvision::config().antilag;
    let (aux, p) = mudvision_window(variant, marks, ticks);
    tracing::debug!(
        ?variant,
        ends = marks[MARK_END],
        slides = marks[MARK_GENERATED],
        real = marks[MARK_REAL],
        refused = marks[MARK_REFUSED],
        frames_on = ticks[1],
        frames = ticks[0],
        "Mud-Vision Anti-Lag 2 window"
    );
    crate::gdfg::mudvision::events::emit(crate::gdfg::mudvision::events::ANTILAG, aux, p);
}

/// 1017's aux and words (pure): aux the variant (0 plain, 1 marks); marks sent, refused, frames begun with
/// Anti-Lag 2 on, frames.
fn mudvision_window(variant: MvAntiLag, marks: [u64; 4], ticks: [u64; 2]) -> (u16, [u64; 4]) {
    let aux = u16::from(variant == MvAntiLag::Marks);
    let sent = marks[MARK_END] + marks[MARK_GENERATED] + marks[MARK_REAL];
    (aux, [sent, marks[MARK_REFUSED], ticks[1], ticks[0]])
}

#[cfg(test)]
mod mudvision_tests {
    use super::MvAntiLag::{Marks, Plain};
    use super::{TickPair, fg_holds, mudvision_keeps_on_for, mudvision_marks_for, mudvision_window, should_run, tick_pair};

    /// `should_run(wanted, fg_holds(generating, gdfg_keeps || mv_keeps))` over every case.
    fn runs(wanted: bool, generating: bool, gdfg_keeps: bool, mv_on: bool, variant: super::MvAntiLag) -> bool {
        should_run(wanted, fg_holds(generating, gdfg_keeps || mudvision_keeps_on_for(mv_on, variant)))
    }

    #[test]
    fn should_run_table_keeps_gdfgs_rule_with_mud_vision_off() {
        // Mud-Vision off: exactly today's rule, `wanted && !(generating && !gdfg_keeps)`, either variant.
        for variant in [Plain, Marks] {
            for wanted in [false, true] {
                for generating in [false, true] {
                    for gdfg_keeps in [false, true] {
                        let today = wanted && !(generating && !gdfg_keeps);
                        assert_eq!(runs(wanted, generating, gdfg_keeps, false, variant), today);
                    }
                }
            }
        }
    }

    #[test]
    fn mud_vision_keeps_anti_lag_on_in_both_variants_only_when_asked() {
        for variant in [Plain, Marks] {
            for gdfg_keeps in [false, true] {
                assert!(runs(true, true, gdfg_keeps, true, variant));
                assert!(runs(true, false, gdfg_keeps, true, variant));
                // Never on unless the option is asked for.
                assert!(!runs(false, true, gdfg_keeps, true, variant));
            }
        }
    }

    #[test]
    fn marks_only_in_the_marks_variant() {
        assert!(mudvision_marks_for(true, Marks));
        assert!(!mudvision_marks_for(true, Plain));
        assert!(!mudvision_marks_for(false, Marks));
        assert!(!mudvision_marks_for(false, Plain));
    }

    #[test]
    fn tick_times_need_two_ordered_ticks() {
        assert_eq!(tick_pair(0, 0), None);
        assert_eq!(tick_pair(0, 100), None);
        assert_eq!(tick_pair(100, 90), None);
        assert_eq!(tick_pair(100, 250), Some((100, 250)));
    }

    /// Review 4: the pair is read whole, never the later time of one write with the earlier of another.
    #[test]
    fn tick_pair_is_never_torn() {
        let pair = TickPair::new();
        assert_eq!(pair.read(), Some((0, 0)));
        pair.push(100);
        pair.push(117);
        assert_eq!(pair.read(), Some((100, 117)));
        // A writer pushing evenly spaced ticks while a reader reads: every pair read is one step apart.
        static SHARED: TickPair = TickPair::new();
        SHARED.push(1_000);
        SHARED.push(1_010);
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut t = 1_010i64;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    t += 10;
                    SHARED.push(t);
                }
            })
        };
        let mut read = 0;
        for _ in 0..200_000 {
            if let Some((a, b)) = SHARED.read()
                && a > 0
            {
                assert_eq!(b - a, 10, "a torn pair: ({a}, {b})");
                read += 1;
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        writer.join().unwrap();
        assert!(read > 0);
    }

    #[test]
    fn the_1017_window_packs_variant_marks_and_frames() {
        assert_eq!(mudvision_window(Plain, [0; 4], [300, 300]), (0, [0, 0, 300, 300]));
        assert_eq!(mudvision_window(Marks, [10, 20, 10, 2], [10, 9]), (1, [40, 2, 9, 10]));
    }

    #[test]
    fn mud_vision_is_off_by_default() {
        // The skeleton and every non-AMD card: nothing kept on, no marks, no tick stored.
        assert!(!super::mudvision_keeps_on());
        assert!(!super::mudvision_marks());
        assert_eq!(super::tick_times(), None);
    }
}

// ---- Lane idle2-pacing (2026-12-23, idle-2 plan item 10): the driver's Update time ----
//
// Each `Update` given to the driver (the tick's and GDFG's marks) is timed: its time is the
// driver's sleep before the game tick. Every window of about 5 s with calls in it, a line
// ("Anti-Lag 2 update: ...") and the black box's `antilag_update` (955). Only where Anti-Lag 2 is
// given to the driver, which needs AMD's driver extension: nothing changes on another card.

/// Calls, µs in them, the longest µs, calls of 1 ms or more, since the last window.
static UPDATES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// GDFG's marks were among the calls since the last window.
static MARKS_TIMED: AtomicBool = AtomicBool::new(false);
/// The last window's end, ms since [`since_start_ms`]'s start (0: none yet).
static WINDOW_AT: AtomicU64 = AtomicU64::new(0);
const WINDOW_MS: u64 = 5000;

fn since_start_ms() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

/// `call`, timed into [`UPDATES`] (`mark`: one of GDFG's marks).
fn timed(mark: bool, call: impl FnOnce() -> HRESULT) -> HRESULT {
    let began = std::time::Instant::now();
    let hr = call();
    note_update(began.elapsed().as_micros() as u64, mark);
    hr
}

fn note_update(us: u64, mark: bool) {
    UPDATES[0].fetch_add(1, Relaxed);
    UPDATES[1].fetch_add(us, Relaxed);
    UPDATES[2].fetch_max(us, Relaxed);
    if us >= 1000 {
        UPDATES[3].fetch_add(1, Relaxed);
    }
    if mark {
        MARKS_TIMED.store(true, Relaxed);
    }
}

/// The window's line and black box event when one is due (after a tick's update).
fn update_window(on: bool) {
    let now = since_start_ms();
    let at = WINDOW_AT.load(Relaxed);
    if at == 0 {
        // (The first window starts at the first tick.)
        let _ = WINDOW_AT.compare_exchange(0, now, Relaxed, Relaxed);
        return;
    }
    if now.saturating_sub(at) < WINDOW_MS || WINDOW_AT.compare_exchange(at, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let [calls, us, longest, over] = UPDATES.each_ref().map(|c| c.swap(0, Relaxed));
    let marks = MARKS_TIMED.swap(false, Relaxed);
    if calls == 0 {
        return;
    }
    let seconds = (now - at) as f64 / 1000.0;
    tracing::info!(
        calls,
        update_us = us,
        longest_us = longest,
        over_1ms = over,
        "Anti-Lag 2 update: {calls} driver updates in {seconds:.1} s, {:.3} ms a call on average (the driver's sleep \
         before the tick), the longest {:.2} ms, {over} of 1 ms or more{}",
        us as f64 / calls as f64 / 1000.0,
        longest as f64 / 1000.0,
        if marks { "; GDFG's marks among them" } else { "" },
    );
    if mudskipper_blackbox::running() {
        crate::blackbox::note_antilag_update([calls, us, longest, over], antilag_aux(on, marks, now - at));
    }
}

/// `antilag_update`'s `aux`: bit 0 the mode on, bit 1 GDFG's marks, the window's seconds above (at most 0x1fff).
fn antilag_aux(on: bool, marks: bool, window_ms: u64) -> u16 {
    u16::from(on) | (u16::from(marks) << 1) | (((window_ms / 1000).min(0x1fff) as u16) << 2)
}

#[cfg(test)]
mod update_tests {
    #[test]
    fn the_window_aux_packs_mode_marks_and_seconds() {
        assert_eq!(super::antilag_aux(true, false, 5_200), 1 | (5 << 2));
        assert_eq!(super::antilag_aux(false, true, 999), 2);
        assert_eq!(super::antilag_aux(true, true, u64::MAX) >> 2, 0x1fff);
    }
}

#[cfg(test)]
mod tests {
    use super::{set, should_run, wanted};

    #[test]
    fn the_marks_are_the_headers_v2() {
        let data = super::ApiDataV2::new(super::SIGNAL_FG_FRAME_TYPE | super::IS_INTERPOLATED);
        assert_eq!((data.size, data.version, data.flags, data.frame), (176, 2, 12, 0));
        assert_eq!(super::SIGNAL_END_OF_FRAME, 32);
    }

    #[test]
    fn antilag2_starts_off_is_asked_and_yields_to_framegen() {
        // Off until the settings ask; asking loads nothing.
        assert!(!wanted());
        set(true);
        assert!(wanted());
        set(false);
        assert!(!wanted());

        assert!(!should_run(false, false));
        assert!(!should_run(false, true));
        assert!(should_run(true, false));
        assert!(!should_run(true, true));
    }
}
