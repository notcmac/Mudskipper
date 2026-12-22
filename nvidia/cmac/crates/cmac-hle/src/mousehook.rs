//! Direct 1:1 mouse camera (`CMAC_MOUSE_CAMERA=direct`, default on when MnK is
//! active), for build 1.0.2.1 (RVAs from the preferred base `0x140000000`). Set
//! `CMAC_MOUSE_CAMERA=stick` (or `0`/`off`) to restore emulated right-stick
//! camera control (`gameinput::mouse`).
//!
//! Ported from Darner (`crates/darner-hle/src/mousehook.rs`, GPL-3.0,
//! TrustNo1, the Darner repository): the look hook and the radial
//! wheel check.
//!
//! Hooks `look_pull` (`0x140e4e3d0`), the one consumer that fills the
//! `LookInputBlock` `(dHeading, dPitch)` radian deltas for both of the
//! title's look cameras. When it returns, the raw mouse motion since the last
//! call, times the sensitivity and the title's own zoom scale (`[block +
//! 0x30]`, `[block + 0x34]`), is added to the deltas `[block + 0x00]`
//! (heading) and `[block + 0x04]` (pitch): no stick, no dead zone, no
//! smoothing, no acceleration. While the weapon / radio wheel is open, or
//! the title has not asked for the camera lately (menus, the map), the mouse
//! goes to the right stick as before. Nothing is hooked unless the hook's
//! prologue matches that build's bytes.
//!
//! 2026-12-22 (one engine, lane inputa): the camera brought up to
//! larp-more-better v0.8.1's (GPL-3.0) behind `CMAC_MOUSE_PORT=1` (off by
//! default until the user's feel check): its motion smoother
//! (`CMAC_MOUSE_CAMERA_SMOOTH`, [`smooth`]), the fading (words left out) hold,
//! the 350 ms live window and the same-tick share of a second camera; and the
//! camera gives way at once to the title's menus and pause (read every poll,
//! [`poll_yield`]). Always: no motion on the camera with keyboard and mouse
//! off (larp-more-better's `mnk_enabled` check). The black box gets the
//! camera's setup (event 660), the raw input thread (661), the look counters
//! and drops (662, 664; [`stats`], ported from Mudskipper's AMD engine) and
//! each give-way (665).

mod smooth;
mod stats;

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use cmac_loader::callhook::{self, Regs};
use mudskipper_blackbox::payload::pack_u32x2;
use mudskipper_blackbox::schema::yield_bits;

use crate::modules::gameinput::mouse;
use smooth::{Feel, MotionSmoother, SmoothMode};

const PREFERRED: usize = 0x1_4000_0000;
const LOOK_PULL: usize = 0x00e4_e3d0;
const LOOK_PULL_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];

const ENGINE_TIME_MS: usize = 0x0abb_ef40;
const UI_FRONTEND_ACTIVE: usize = 0x0984_8c01;
const USER_PAUSE: usize = 0x0abb_e2e0;
const MENU_PAUSE: usize = 0x0abb_e2e1;
const SYS_PAUSE: usize = 0x0744_6278;
// 2026-12-18: controller gameplay checks from vodka 0.7.7, larp-hle
// mouselook.rs (vodka 6a4f304, GPL-3.0-or-later). Only the exact image
// below has these offsets. No mouse detour is needed to read the HUD.
const PAD_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const EXTRA_PAUSE: usize = 0x0745_3ed0;
const UI_MODAL_MGR: usize = 0x09e2_4df8;
static PAD_SCREENS: AtomicUsize = AtomicUsize::new(0);
const LOCAL_PLAYER: usize = 0x0ab5_6e38;
const UI_HUD_MGR: usize = 0x0999_abd8;
const HUD_STD_STATE_VFN: usize = 0x04df_8430;

/// The weapon / equipment / radio wheel.
const HUD_QUICK_SELECT: u32 = crate::namehash::joaat("hud_quick_select");
const HUD_PAUSE_MENU: u32 = crate::namehash::joaat("pause_menu");
const HUD_SHOP_MENU: u32 = crate::namehash::joaat("shop_menu");

/// Radians per mouse count at `sensitivity = 1.0` (Darner's default).
const DEFAULT_CAMERA_SENS: f32 = 0.0015;
/// Maximum age of the cached radial-wheel hint before falling back to a live HUD check.
const RADIAL_HINT_MAX_AGE_US: u64 = 50_000;

/// The image, once the look hook is in (0: not hooked).
static BASE: AtomicUsize = AtomicUsize::new(0);
static AFTER: AtomicUsize = AtomicUsize::new(0);
/// Cached radial-wheel flag refreshed on the 8 ms poll so `look_returned` avoids
/// walking the HUD table on the camera thread.
static RADIAL_WHEEL_CACHED: AtomicBool = AtomicBool::new(false);
static RADIAL_WHEEL_CACHED_US: AtomicU64 = AtomicU64::new(0);
/// Mouse counts not yet given to the camera, as one pair (2026-12-11: was two counters, see
/// [`AtomicPair`]).
static CAM: AtomicPair = AtomicPair::new();

/// Two `i32` mouse counts packed into one `AtomicU64`, so `(dx, dy)` are added and taken as one:
/// with the raw input thread (`CMAC_MOUSE_RAW_THREAD`) adding while the camera takes, two
/// counters could hand a report's `dx` to one frame and its `dy` to the next (a diagonal that
/// tears). From vodka (skuza-oss/vodka, GPL-3.0-or-later) 79a6612 (`mouselook.rs`); ported
/// 2026-12-11.
struct AtomicPair(AtomicU64);

impl AtomicPair {
    const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    fn pack(dx: i32, dy: i32) -> u64 {
        u64::from(dx as u32) | (u64::from(dy as u32) << 32)
    }

    fn unpack(bits: u64) -> (i32, i32) {
        (bits as u32 as i32, (bits >> 32) as u32 as i32)
    }

    fn add(&self, dx: i32, dy: i32) {
        if dx == 0 && dy == 0 {
            return;
        }
        let mut cur = self.0.load(Ordering::Relaxed);
        loop {
            let (cx, cy) = Self::unpack(cur);
            let next = Self::pack(cx.wrapping_add(dx), cy.wrapping_add(dy));
            match self.0.compare_exchange_weak(cur, next, Ordering::Release, Ordering::Relaxed) {
                Ok(_) => return,
                Err(actual) => cur = actual,
            }
        }
    }

    fn take(&self) -> (i32, i32) {
        Self::unpack(self.0.swap(0, Ordering::AcqRel))
    }

    #[cfg(test)]
    fn clear(&self) {
        self.0.store(0, Ordering::Relaxed);
    }
}
/// When the title last asked for the camera (µs since [`START`]; 0: never).
static LAST_LOOK_US: AtomicU64 = AtomicU64::new(0);
/// The title's own look function ran with the camera's look turned off on the block itself (`[block + 0x34c]`
/// zero, or a zero look scale at `+0x20/+0x24` or `+0x30/+0x34`): a camera-locked interaction or minigame
/// (a hijack, a lock to pick) that still asks for the camera every frame. The mouse then goes to the right
/// stick ([`camera_live`]) and none of its motion is put on the camera. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 8c65543 (its `mouselook.rs`, `LOOK_LOCKED_BY_BLOCK`); ported 2026-12-11 to this tree's
/// Darner look hook (the same function, title+0xe4e3d0).
static LOOK_LOCKED_BY_BLOCK: AtomicBool = AtomicBool::new(false);

/// The last hand-out, for the second camera (the tick added 2026-12-11, vodka 79a6612), with the
/// smoother's carry and the black box's look counters (2026-12-22, lane inputa).
struct Latch {
    block: usize,
    us: u64,
    tick: u32,
    ex: f32,
    ey: f32,
    hold: f32,
    smoother: MotionSmoother,
    stats: stats::Window,
}

static BLEND_LATCH: LazyLock<Mutex<Latch>> = LazyLock::new(|| {
    Mutex::new(Latch { block: 0, us: 0, tick: 0, ex: 0.0, ey: 0.0, hold: 0.0, smoother: MotionSmoother::new(), stats: stats::Window::default() })
});
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// `CMAC_MOUSE_PORT=1` (off by default; twin of the AMD engine's `MUD_MOUSE_PORT`): the direct
/// camera at larp-more-better v0.8.1's values (its smoother, hold, 350 ms live window, same-tick
/// share, the raw input thread at the highest priority on every card) and the give-way to the
/// title's menus and pause read every poll.
pub(crate) fn port_on() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| cmac_core::switch::on("CMAC_MOUSE_PORT"));
    *ON
}

/// The look calls' timing: this engine's own, or larp-more-better's with [`port_on`].
static FEEL: LazyLock<Feel> = LazyLock::new(|| if port_on() { smooth::PORT_FEEL } else { smooth::CMAC_FEEL });
/// `CMAC_MOUSE_CAMERA_SMOOTH` where set, else `auto` with [`port_on`], else off (this engine's own).
static SMOOTH_MODE: LazyLock<SmoothMode> = LazyLock::new(|| {
    let default = if port_on() { SmoothMode::Auto } else { SmoothMode::Off };
    SmoothMode::parse(std::env::var("CMAC_MOUSE_CAMERA_SMOOTH").ok().as_deref(), default)
});

fn parse_direct_camera(value: Option<&str>) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()) {
        None => true,
        Some(v) if v.is_empty() => true,
        Some(v) => !matches!(v.as_str(), "0" | "off" | "false" | "no" | "stick" | "emulated"),
    }
}

/// Direct 1:1 mouse camera is on by default when mouse and keyboard are active,
/// unless opted out via `CMAC_MOUSE_CAMERA=stick|0|off|false|emulated`.
static WANTED: LazyLock<bool> = LazyLock::new(|| {
    mouse::mnk_enabled() && parse_direct_camera(std::env::var("CMAC_MOUSE_CAMERA").ok().as_deref())
});
/// Radians per count at `sensitivity = 1.0` (`CMAC_MOUSE_CAMERA_SENS`).
static CAMERA_SENS: LazyLock<f32> = LazyLock::new(|| {
    std::env::var("CMAC_MOUSE_CAMERA_SENS")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite() && (0.00005..=0.05).contains(v))
        .unwrap_or(DEFAULT_CAMERA_SENS)
});

thread_local! {
    /// Calls of `look_pull` under way on this thread: `(real_ret, block)`.
    static LOOK_CALLS: RefCell<Vec<(u64, u64)>> = const { RefCell::new(Vec::new()) };
}

fn now_us() -> u64 {
    START.elapsed().as_micros() as u64 + 1
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

/// The mapped image's size, from its headers.
fn image_size(base: usize) -> usize {
    // SAFETY: a mapped image keeps its headers: `e_lfanew` at 0x3c, and the
    // 64-bit optional header's `SizeOfImage` at NT headers + 0x50.
    unsafe {
        let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((nt + 0x50) as *const u32).read_unaligned() as usize
    }
}

fn bytes(base: usize, rva: usize, n: usize) -> Vec<u8> {
    if rva.saturating_add(n) > image_size(base) {
        return Vec::new();
    }
    // SAFETY: inside the mapped image, whose headers gave its size.
    unsafe { std::slice::from_raw_parts((base + rva) as *const u8, n) }.to_vec()
}

/// Whether the direct 1:1 mouse camera hook is installed (`CMAC_MOUSE_CAMERA=direct`).
pub fn active() -> bool {
    BASE.load(Ordering::Acquire) != 0
}

/// Refreshes the cached radial-wheel state from the 8 ms input poll thread.
pub fn refresh_radial_wheel_cache() -> bool {
    let open = is_radial_wheel_active();
    RADIAL_WHEEL_CACHED.store(open, Ordering::Relaxed);
    RADIAL_WHEEL_CACHED_US.store(now_us(), Ordering::Release);
    open
}

fn cached_radial_wheel_active() -> bool {
    let last = RADIAL_WHEEL_CACHED_US.load(Ordering::Acquire);
    if last != 0 && now_us().saturating_sub(last) <= RADIAL_HINT_MAX_AGE_US {
        RADIAL_WHEEL_CACHED.load(Ordering::Relaxed)
    } else {
        is_radial_wheel_active()
    }
}

/// Raw mouse motion (counts), from `WM_INPUT` while the mouse is captured.
pub fn add_motion(dx: i32, dy: i32) {
    if BASE.load(Ordering::Relaxed) != 0 {
        // Reflex 2 Frame Warp (vodka 0.8.1): the same counts, under the latch so the
        // pair of writes and the camera's drain stay in order.
        let _guard = cmac_gpu::framewarp::active().then(|| BLEND_LATCH.lock().unwrap_or_else(|e| e.into_inner()));
        CAM.add(dx, dy);
        cmac_gpu::framewarp::record_mouse_counts(dx, dy);
        stats::note_packet(now_us());
    }
}

/// Drops motion not yet given to the camera (the mouse was let go).
pub fn clear_motion() {
    clear_motion_for(false);
}

/// Drops motion not yet given to the camera, and the smoother's carry; `wheel`: the weapon wheel
/// is open (the black box counts those drops apart, event 664).
fn clear_motion_for(wheel: bool) {
    let (dx, dy) = CAM.take();
    let counts = u64::from(dx.unsigned_abs()) + u64::from(dy.unsigned_abs());
    stats::note_clear(wheel, counts);
    YIELD_DROPPED.fetch_add(counts, Ordering::Relaxed);
    cmac_gpu::framewarp::discard_mouse();
    if let Ok(mut latch) = BLEND_LATCH.try_lock() {
        latch.smoother.clear();
        latch.ex = 0.0;
        latch.ey = 0.0;
        latch.hold = 0.0;
    }
}

/// Whether the mouse turns the camera directly now: the hook is in, the
/// title asked for the camera lately, and no weapon / radio wheel is open.
/// Otherwise the mouse goes to the right stick.
pub fn camera_live() -> bool {
    // (2026-12-11: nor while the title has the look turned off on the block, vodka 8c65543.)
    if BASE.load(Ordering::Relaxed) == 0 || mouse::right_stick_mouse_active() || LOOK_LOCKED_BY_BLOCK.load(Ordering::Relaxed) {
        return false;
    }
    // (2026-12-22, lane inputa: with the port, at once when the title's menus or pause are up, not
    // a live window later.)
    if port_on() && cached_title_ui() != 0 {
        return false;
    }
    let last = LAST_LOOK_US.load(Ordering::Relaxed);
    last != 0 && now_us().saturating_sub(last) < FEEL.live_us && !cached_radial_wheel_active()
}

/// The motion since the last hand-out, through the smoother ([`SMOOTH_MODE`]; off: the counts as
/// they came), with the "looked lately" hold; repeated for a second camera ([`smooth::share_latched`]).
/// Motion gathered while the camera was not asked for (menus, the map) is dropped, so the view
/// does not jump afterwards.
///
/// 2026-12-11: `engine_ms` is the title's tick (its engine time in ms, 0 when not read); with the
/// raw input thread on (`CMAC_MOUSE_RAW_THREAD`), a second camera of the same tick gets the same
/// motion up to 50 ms later as well (vodka 79a6612).
///
/// `scale`: radians per count on each axis, for Frame Warp's calibration (vodka 0.8.1).
fn take_motion(block: usize, engine_ms: u32, scale: [f32; 2]) -> (f32, f32, f32) {
    let now = now_us();
    let last = LAST_LOOK_US.swap(now, Ordering::Relaxed);
    let feel = &*FEEL;
    let mut guard = BLEND_LATCH.lock().unwrap_or_else(|e| e.into_inner());
    let latch = &mut *guard;
    if smooth::share_latched(latch.block, block, latch.us, now, (latch.tick, engine_ms), mouse::raw_thread_wanted(), feel) {
        latch.stats.blend(now);
        return (latch.ex, latch.ey, latch.hold);
    }
    let (dx, dy) = CAM.take();
    let gap = now.saturating_sub(last);
    let stale = last == 0 || gap >= feel.live_us;
    let (dx, dy) = if stale {
        cmac_gpu::framewarp::discard_mouse();
        if last != 0 {
            latch.stats.note_stale(u64::from(dx.unsigned_abs()) + u64::from(dy.unsigned_abs()), gap);
        }
        latch.smoother.clear();
        (0, 0)
    } else {
        // Only a fresh drain moves Frame Warp's watermark (vodka 0.8.1 `take_delta`).
        cmac_gpu::framewarp::mark_input_consumed(scale);
        (dx, dy)
    };
    let (ex, ey, hold) = latch.smoother.filter(*SMOOTH_MODE, dx, dy, if stale { 16_667 } else { gap }, now);
    // This engine's own hold: full while the mouse moved this call (larp-more-better's fades).
    let hold = if port_on() {
        hold
    } else if ex != 0.0 || ey != 0.0 {
        1.0
    } else {
        0.0
    };
    latch.stats.primary(now, (!stale).then_some(gap), (dx, dy), latch.smoother.carrying(), stats::last_packet_us());
    (latch.block, latch.us, latch.tick, latch.ex, latch.ey, latch.hold) = (block, now, engine_ms, ex, ey, hold);
    let roll = latch.stats.due(now).then(|| latch.stats.roll(now, stats::take_globals(), mouse::raw_thread_wanted(), SMOOTH_MODE.code(), thread_id()));
    drop(guard);
    if let Some(roll) = roll {
        mudskipper_blackbox::event_raw(mudskipper_blackbox::EventKind::MouseLook as u16, roll.aux, mudskipper_blackbox::StrId::NONE, roll.look, None);
        if let Some(drops) = roll.drops {
            mudskipper_blackbox::event(mudskipper_blackbox::EventKind::MouseDrops, drops);
        }
    }
    (ex, ey, hold)
}

/// The calling thread's id (the black box's look thread, event 662).
fn thread_id() -> u32 {
    #[cfg(windows)]
    {
        // SAFETY: no arguments; the calling thread's own id.
        unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
    }
    #[cfg(not(windows))]
    {
        0
    }
}

unsafe extern "C" fn look_entered(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved volatile registers and stack return slot.
    let regs = unsafe { &mut *regs };
    let block = regs.rcx;
    if !ptr_ok(block) {
        return;
    }
    LOOK_CALLS.with(|c| c.borrow_mut().push((regs.ret, block)));
    regs.ret = AFTER.load(Ordering::Relaxed) as u64;
}

unsafe extern "C" fn look_returned(_rax: u64, slot: *mut u64) {
    let Some((ret, block)) = LOOK_CALLS.with(|c| c.borrow_mut().pop()) else {
        crate::hook_return_lost("the mouse look hook (mousehook)");
    };
    // SAFETY: `after_code`'s return-address slot on the stack.
    unsafe { *slot = ret };

    // 2026-12-11, vodka 8c65543: the title's `look_pull` zeroes the heading and pitch when `[block + 0x34c]` is
    // 0 (title+0xa050a6), and multiplies them by `[block + 0x20..+0x28]` and `[block + 0x30..+0x38]`
    // (title+0xe4e51a, +0xe4e52c). With the look turned off there, no mouse motion is put on the camera, and the
    // mouse goes to the right stick for the minigame ([`LOOK_LOCKED_BY_BLOCK`]).
    // SAFETY: `block` is the live `LookInputBlock` the title's function just read these fields of.
    let block_locked = unsafe {
        let at = |offset: usize| (block as *const u8).add(offset);
        let count = at(0x34c).cast::<u32>().read_unaligned();
        let s20 = at(0x20).cast::<f32>().read_unaligned();
        let s24 = at(0x24).cast::<f32>().read_unaligned();
        let s30 = at(0x30).cast::<f32>().read_unaligned();
        let s34 = at(0x34).cast::<f32>().read_unaligned();
        count == 0 || (s20 == 0.0 && s24 == 0.0) || (s30 == 0.0 && s34 == 0.0)
    };
    if LOOK_LOCKED_BY_BLOCK.swap(block_locked, Ordering::Relaxed) != block_locked {
        cmac_gpu::framewarp::set_look_locked(block_locked);
        tracing::info!(locked = block_locked, "mouse camera: the title's look is turned off on its block (a minigame): the mouse goes to the right stick");
    }
    if block_locked {
        clear_motion();
        LAST_LOOK_US.store(now_us(), Ordering::Relaxed);
        return;
    }

    // (2026-12-22, lane inputa: nor with keyboard and mouse turned off live, larp-more-better
    // v0.8.1's `mnk_enabled` check.)
    if !mouse::mouse_captured() || !mouse::mnk_enabled() {
        clear_motion();
        LAST_LOOK_US.store(now_us(), Ordering::Relaxed);
        return;
    }
    let wheel = cached_radial_wheel_active();
    if wheel || mouse::right_stick_mouse_active() {
        clear_motion_for(wheel);
        // Keep `LAST_LOOK_US` fresh while the title is actively calling `look_pull`
        // so releasing Alt / drag / radial wheel hands back directly to `camera_live()`
        // without a 1-poll fallback into `smooth_mouse_stick`.
        LAST_LOOK_US.store(now_us(), Ordering::Relaxed);
        return;
    }
    // (The title's tick, for a second camera of the same tick: 2026-12-11, vodka 79a6612.)
    let tick_base = BASE.load(Ordering::Relaxed);
    // SAFETY: `BASE` is set only for the known build; `ENGINE_TIME_MS` lies in its `.data`.
    let engine_ms = if tick_base != 0 { unsafe { ((tick_base + ENGINE_TIME_MS) as *const u32).read_unaligned() } } else { 0 };
    // F1 can adjust the direct camera base independently of the virtual
    // stick. Keep the existing master and ADS multipliers (2026-12-18).
    let sens = mouse::direct_aim_base(*CAMERA_SENS) * mouse::camera_look_sensitivity();
    let invert_y = mouse::look_invert_y();
    // SAFETY: the two look scales of the live `LookInputBlock` the title just filled.
    let zoom = |at: usize| {
        let z = unsafe { (block as *const u8).add(at).cast::<f32>().read_unaligned() };
        if z.is_finite() && (0.02..=2.0).contains(&z) { z } else { 1.0 }
    };
    let scale = [sens * zoom(0x30), if invert_y { sens * zoom(0x34) } else { -sens * zoom(0x34) }];
    let (dx, dy, hold) = take_motion(block as usize, engine_ms, scale);
    if dx == 0.0 && dy == 0.0 && hold <= 0.0 {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let base = BASE.load(Ordering::Relaxed);
        // SAFETY: `block` is the live `LookInputBlock` whose callee just
        // filled `+0x00..+0x38`; `base + ENGINE_TIME_MS` lies inside mapped `.data`.
        unsafe {
            if dx != 0.0 || dy != 0.0 {
                let zoom_x = (block as *const u8).add(0x30).cast::<f32>().read_unaligned();
                let zoom_y = (block as *const u8).add(0x34).cast::<f32>().read_unaligned();
                let sx = if zoom_x.is_finite() && (0.02..=2.0).contains(&zoom_x) { zoom_x } else { 1.0 };
                let sy = if zoom_y.is_finite() && (0.02..=2.0).contains(&zoom_y) { zoom_y } else { 1.0 };
                // Z up, right handed: the mouse right (+dx) turns clockwise
                // (-heading), the mouse up (-dy) raises the pitch.
                let dh = -dx * sens * sx;
                let dp = if invert_y { dy } else { -dy } * sens * sy;
                let heading_ptr = (block as *mut u8).cast::<f32>();
                let pitch_ptr = (block as *mut u8).add(0x04).cast::<f32>();
                let cur_h = heading_ptr.read_unaligned();
                let cur_p = pitch_ptr.read_unaligned();
                heading_ptr.write_unaligned(if cur_h.is_finite() { cur_h + dh } else { dh });
                pitch_ptr.write_unaligned(if cur_p.is_finite() { cur_p + dp } else { dp });
            }
            // The block's "looked lately" fields, as a stick that moved (with the port fading over
            // 150 ms after the mouse stops, larp-more-better v0.8.1, so the follow springs do not
            // snap back in slow pans).
            if hold > 0.0 {
                let now_ms = ((base + ENGINE_TIME_MS) as *const u32).read_unaligned();
                (block as *mut u8).add(0x8c).cast::<f32>().write_unaligned(hold);
                (block as *mut u8).add(0x90).cast::<u32>().write_unaligned(now_ms);
                (block as *mut u8).add(0x94).write(1);
            }
        }
    });
}

/// Whether the HUD component `hash` is shown, from the HUD manager's sorted
/// table (`count` entries at `entries`).
/// 2026-12-18: distinguish an unknown HUD from a hidden component. The
/// mouse keeps its old fallback, a pad keeps full travel on an unknown HUD.
unsafe fn hud_comp_visible(base: usize, entries: u64, count: usize, hash: u32) -> Option<bool> {
    let (mut lo, mut hi) = (0usize, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let entry = entries + (mid * 16) as u64;
        // SAFETY: the caller checked `entries` points at a table of `count` entries.
        let entry_hash = unsafe { (entry as *const u32).read_unaligned() };
        match entry_hash.cmp(&hash) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                // SAFETY: each pointer is checked before it is read through.
                unsafe {
                    let comp = ((entry + 8) as *const u64).read_unaligned();
                    if !ptr_ok(comp) {
                        return None;
                    }
                    let vtbl = (comp as *const u64).read_unaligned();
                    if !ptr_ok(vtbl)
                        || ((vtbl + 0x28) as *const u64).read_unaligned()
                            != (base + HUD_STD_STATE_VFN) as u64
                    {
                        return None;
                    }
                    if ((comp + 0x3a) as *const u8).read() != 2
                        || ((comp + 0x38) as *const u16).read_unaligned() != 0
                    {
                        return Some(false);
                    }
                    let vis = ((comp + 0x34) as *const u32).read_unaligned();
                    return Some((vis & 2) != 0 || (vis & 1) == 0);
                }
            }
        }
    }
    None
}

/// The HUD table, when it is there: `(entries, count)`.
unsafe fn hud_table(base: usize) -> Option<(u64, usize)> {
    // SAFETY: `base + UI_HUD_MGR` lies in the known build's `.data`; the
    // manager is checked before it is read through.
    unsafe {
        let mgr = ((base + UI_HUD_MGR) as *const u64).read_unaligned();
        if !ptr_ok(mgr) {
            return None;
        }
        let entries = ((mgr + 0x20) as *const u64).read_unaligned();
        let count = ((mgr + 0x28) as *const u16).read_unaligned() as usize;
        ((1..=4096).contains(&count) && ptr_ok(entries)).then_some((entries, count))
    }
}

/// Whether the title shows its weapon / equipment / radio wheel
/// (`hud_quick_select`), and no pause or shop menu.
pub fn is_radial_wheel_active() -> bool {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return false;
    }
    // SAFETY: `BASE` is set only for the known build; the RVAs lie in its `.data`.
    unsafe {
        if *((base + UI_FRONTEND_ACTIVE) as *const u8) != 0
            || *((base + USER_PAUSE) as *const u8) != 0
            || *((base + MENU_PAUSE) as *const u8) != 0
            || *((base + SYS_PAUSE) as *const u8) != 0
            || ((base + LOCAL_PLAYER) as *const u64).read_unaligned() == 0
        {
            return false;
        }
        if let Some((entries, count)) = hud_table(base) {
            // 2026-12-18: keep the existing mouse fallback when the HUD is incomplete.
            if hud_comp_visible(base, entries, count, HUD_PAUSE_MENU).unwrap_or(false)
                || hud_comp_visible(base, entries, count, HUD_SHOP_MENU).unwrap_or(false)
            {
                return false;
            }
            return hud_comp_visible(base, entries, count, HUD_QUICK_SELECT).unwrap_or(false);
        }
    }
    false
}

/// The title's menus and pause now, as [`yield_bits`] (0: play): its front-end, pause and system
/// flags, no local player, and the pause or shop menu's HUD component shown. The reads of
/// larp-more-better v0.8.1's (GPL-3.0) `is_ui_or_wheel_active` / `pause_state`, without the
/// weapon wheel (read apart, [`cached_radial_wheel_active`]); lane inputa, 2026-12-22.
fn title_ui_bits(base: usize) -> u64 {
    // SAFETY: `BASE` is set only for the known build; the RVAs lie in its `.data`, and the HUD's
    // pointers are checked before they are read through.
    unsafe {
        let flag = |rva: usize| ((base + rva) as *const u8).read() != 0;
        let mut bits = 0;
        for (rva, bit) in [
            (UI_FRONTEND_ACTIVE, yield_bits::FRONTEND),
            (USER_PAUSE, yield_bits::USER_PAUSE),
            (MENU_PAUSE, yield_bits::MENU_PAUSE),
            (SYS_PAUSE, yield_bits::SYS_PAUSE),
        ] {
            if flag(rva) {
                bits |= bit;
            }
        }
        if ((base + LOCAL_PLAYER) as *const u64).read_unaligned() == 0 {
            bits |= yield_bits::NO_PLAYER;
        }
        if let Some((entries, count)) = hud_table(base) {
            if hud_comp_visible(base, entries, count, HUD_PAUSE_MENU) == Some(true) {
                bits |= yield_bits::PAUSE_MENU;
            }
            if hud_comp_visible(base, entries, count, HUD_SHOP_MENU) == Some(true) {
                bits |= yield_bits::SHOP_MENU;
            }
        }
        bits
    }
}

/// [`title_ui_bits`] as the last poll read it, and when (µs; 0: never).
static TITLE_UI: AtomicU64 = AtomicU64::new(0);
static TITLE_UI_US: AtomicU64 = AtomicU64::new(0);

/// The title's menus and pause ([`title_ui_bits`]): the poll's reading while fresh, else read now.
fn cached_title_ui() -> u64 {
    let last = TITLE_UI_US.load(Ordering::Acquire);
    if last != 0 && now_us().saturating_sub(last) <= RADIAL_HINT_MAX_AGE_US {
        return TITLE_UI.load(Ordering::Relaxed);
    }
    match BASE.load(Ordering::Acquire) {
        0 => 0,
        base => title_ui_bits(base),
    }
}

/// Whether the title's pause, a menu or the shop is up (not the weapon wheel): with
/// `CMAC_MOUSE_PORT` the driving keys give way to it, so Space and Shift / Ctrl reach the menu
/// (larp-more-better v0.8.1, its #114: refuelling and in-car menus). False without the hook.
pub(crate) fn title_ui_open() -> bool {
    cached_title_ui() & !yield_bits::NO_PLAYER != 0
}

/// How the direct camera was set up (event 660's `state`): 0 the stick by switch, 1 installed,
/// 2 the title's code differs, 3 the return stub failed, 4 the hook's entry failed, 5 keyboard
/// and mouse off.
static SETUP_STATE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Event 660's `source` bits: 1 `CMAC_MOUSE_PORT`, 2 `CMAC_MOUSE_CAMERA` set.
static SETUP_SOURCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Events 660 and 661 were recorded.
static SETUP_TOLD: AtomicBool = AtomicBool::new(false);
/// Mouse counts dropped since the last give-way event (665).
static YIELD_DROPPED: AtomicU64 = AtomicU64::new(0);

/// The camera's setup (660) and where Raw Input went (661), once, at the first poll the black box
/// runs for.
fn tell_setup_once() {
    if SETUP_TOLD.load(Ordering::Relaxed) || !mudskipper_blackbox::running() || SETUP_TOLD.swap(true, Ordering::Relaxed) {
        return;
    }
    let sens = mouse::direct_aim_base(*CAMERA_SENS);
    let p = [
        u64::from(SETUP_STATE.load(Ordering::Relaxed)),
        SMOOTH_MODE.code(),
        pack_u32x2(u64::from(sens.to_bits()), u64::from(mouse::camera_look_sensitivity().to_bits())),
        u64::from(SETUP_SOURCE.load(Ordering::Relaxed)),
    ];
    mudskipper_blackbox::event(mudskipper_blackbox::EventKind::MouseCamera, p);
    if let Some((state, priority, start_us, why)) = mouse::raw_thread_report() {
        let p = [state, priority, 0, start_us];
        mudskipper_blackbox::event_raw(mudskipper_blackbox::EventKind::MouseRawThread as u16, 0, mudskipper_blackbox::StrId::NONE, p, why.as_deref());
    }
}

/// The give-way's state between polls: given way since `since_us`.
#[derive(Debug, Default)]
struct YieldTrack {
    yielded: bool,
    since_us: u64,
}

impl YieldTrack {
    /// A poll's `reasons` (0: the camera is the mouse's) at `now`: event 665's `[state, reasons,
    /// held_us]` when the state changed.
    fn step(&mut self, reasons: u64, now: u64) -> Option<[u64; 3]> {
        let yielded = reasons != 0;
        if yielded == self.yielded {
            return None;
        }
        let held = if self.since_us == 0 { 0 } else { now.saturating_sub(self.since_us) };
        self.yielded = yielded;
        self.since_us = now;
        Some([u64::from(yielded), reasons, held])
    }
}

static YIELD: Mutex<YieldTrack> = Mutex::new(YieldTrack { yielded: false, since_us: 0 });

/// From the input poll (every 8 ms, `mnk_pad`; lane inputa, 2026-12-22): the black box's setup
/// events once, the title's menus and pause read for [`camera_live`] and [`title_ui_open`], and
/// event 665 when the direct camera gives way or takes the mouse back.
pub(crate) fn poll_yield() {
    tell_setup_once();
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let now = now_us();
    let ui = title_ui_bits(base);
    TITLE_UI.store(ui, Ordering::Relaxed);
    TITLE_UI_US.store(now, Ordering::Release);
    let mut reasons = ui;
    for (on, bit) in [
        (!mouse::mouse_captured() || !mouse::mnk_enabled(), yield_bits::NOT_CAPTURED),
        (mouse::right_stick_mouse_active(), yield_bits::MOUSE_ON_STICK),
        (LOOK_LOCKED_BY_BLOCK.load(Ordering::Relaxed), yield_bits::LOOK_LOCKED),
        (cached_radial_wheel_active(), yield_bits::RADIAL),
    ] {
        if on {
            reasons |= bit;
        }
    }
    let last = LAST_LOOK_US.load(Ordering::Relaxed);
    if last == 0 || now.saturating_sub(last) >= FEEL.live_us {
        reasons |= yield_bits::NOT_ASKED;
    }
    let changed = YIELD.lock().unwrap_or_else(|e| e.into_inner()).step(reasons, now);
    if let Some([state, reasons, held]) = changed {
        let dropped = YIELD_DROPPED.swap(0, Ordering::Relaxed);
        mudskipper_blackbox::event_raw(
            mudskipper_blackbox::EventKind::MouseYield as u16,
            u16::from(port_on()),
            mudskipper_blackbox::StrId::NONE,
            [state, reasons, held, dropped],
            None,
        );
    }
}

/// 2026-12-18: the controller needs screen data even with the mouse disabled.
pub(crate) fn pad_screens_supported() -> bool {
    PAD_SCREENS.load(Ordering::Acquire) != 0
}

/// 2026-12-18: as in vodka 0.7.7 (vodka 6a4f304, GPL-3.0-or-later),
/// use custom response only during confirmed gameplay. Preserve full travel
/// on the map, in the frontend and on any unavailable or ambiguous HUD.
pub(crate) fn pad_gameplay() -> bool {
    let base = PAD_SCREENS.load(Ordering::Acquire);
    if base == 0 || crate::mapmouse::is_map_active() {
        return false;
    }
    // SAFETY: install publishes only the known mapped build before play.
    // Reuse the mouse's checked HUD lookup and check the modal before reading it.
    unsafe {
        if [UI_FRONTEND_ACTIVE, USER_PAUSE, MENU_PAUSE, SYS_PAUSE].into_iter().any(|offset| ((base + offset) as *const u8).read() != 0)
            || ((base + EXTRA_PAUSE) as *const u32).read_unaligned() != 0
            || !ptr_ok(((base + LOCAL_PLAYER) as *const u64).read_unaligned())
        {
            return false;
        }
        let modal = ((base + UI_MODAL_MGR) as *const u64).read_unaligned();
        if !ptr_ok(modal) || ((modal + 0x14) as *const u32).read_unaligned() != 0 {
            return false;
        }
        let Some((entries, count)) = hud_table(base) else { return false };
        [HUD_PAUSE_MENU, HUD_SHOP_MENU, HUD_QUICK_SELECT].into_iter()
            .all(|hash| hud_comp_visible(base, entries, count, hash) == Some(false))
    }
}

/// Places the look hook when `CMAC_MOUSE_CAMERA=direct` and the image is
/// build 1.0.2.1 (its hook's prologue matches).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    // 2026-12-18: gamepad-only players may never ask for a mouse hook.
    PAD_SCREENS.store(if blake3_hex.eq_ignore_ascii_case(PAD_BUILD) { base } else { 0 }, Ordering::Release);
    let camera_set = std::env::var_os("CMAC_MOUSE_CAMERA").is_some();
    SETUP_SOURCE.store(u8::from(port_on()) | (u8::from(camera_set) << 1), Ordering::Relaxed);
    if !*WANTED {
        SETUP_STATE.store(if mouse::mnk_enabled() { 0 } else { 5 }, Ordering::Relaxed);
        return;
    }
    let found = bytes(base, LOOK_PULL, LOOK_PULL_PROLOGUE.len());
    if found != LOOK_PULL_PROLOGUE {
        SETUP_STATE.store(2, Ordering::Relaxed);
        tracing::warn!(
            ?found,
            "mouse camera: the title's look function differs (another build?): the mouse stays on the right stick"
        );
        return;
    }
    let stub = match callhook::after_stub(look_returned) {
        Ok(stub) => stub,
        Err(e) => {
            SETUP_STATE.store(3, Ordering::Relaxed);
            tracing::warn!(error = %e, "mouse camera: no direct camera (after_stub failed)");
            return;
        }
    };
    AFTER.store(stub, Ordering::Relaxed);
    BASE.store(base, Ordering::Release);
    // SAFETY: the caller's promise; `hook_entry` checks the 8-byte prologue again.
    match unsafe { callhook::hook_entry(base + LOOK_PULL, &LOOK_PULL_PROLOGUE, look_entered) } {
        Ok(()) => {
            SETUP_STATE.store(1, Ordering::Relaxed);
            tracing::info!(
                at = format_args!("{:#x}", PREFERRED + LOOK_PULL),
                radians_per_count = mouse::direct_aim_base(*CAMERA_SENS),
                port = port_on(),
                smooth = SMOOTH_MODE.label(),
                live_ms = FEEL.live_us / 1000,
                "mouse camera: direct 1:1 camera hook installed (CMAC_MOUSE_CAMERA=direct; CMAC_MOUSE_PORT=1: larp-more-better's feel)"
            );
        }
        Err(e) => {
            SETUP_STATE.store(4, Ordering::Relaxed);
            BASE.store(0, Ordering::Release);
            tracing::warn!(error = %e, "mouse camera: hook not placed; the mouse stays on the right stick");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_direct_camera;

    /// Event 665 only at a change of the give-way, with how long the state before lasted.
    #[test]
    fn the_give_way_is_told_at_each_change_only() {
        use super::{YieldTrack, yield_bits};
        let mut t = YieldTrack::default();
        assert_eq!(t.step(0, 1_000), None, "the camera at the start is no change");
        let pause = yield_bits::USER_PAUSE | yield_bits::PAUSE_MENU;
        assert_eq!(t.step(pause, 2_000), Some([1, pause, 0]));
        assert_eq!(t.step(pause | yield_bits::NOT_ASKED, 3_000), None, "more reasons while given way: no event");
        assert_eq!(t.step(0, 502_000), Some([0, 0, 500_000]));
        assert_eq!(t.step(yield_bits::RADIAL, 600_000), Some([1, yield_bits::RADIAL, 98_000]));
    }

    #[test]
    fn atomic_pair_adds_and_takes_signed_counts_without_a_carry_between_them() {
        let pair = super::AtomicPair::new();
        assert_eq!(pair.take(), (0, 0));
        // A negative dx must not borrow from dy, and a negative dy keeps its sign.
        pair.add(-12, 7);
        pair.add(-3, -20);
        pair.add(5, 1);
        assert_eq!(pair.take(), (-10, -12));
        assert_eq!(pair.take(), (0, 0));
        pair.add(42, -99);
        pair.clear();
        assert_eq!(pair.take(), (0, 0));
    }

    /// The HUD names hash to the values the title's HUD manager keys by.
    #[test]
    fn hud_names_hash_to_the_titles_keys() {
        assert_eq!(super::HUD_QUICK_SELECT, 0x2c79_0e9c);
        assert_eq!(super::HUD_PAUSE_MENU, 0x01c4_6ad2);
        assert_eq!(super::HUD_SHOP_MENU, 0x4ce0_2008);
    }

    #[test]
    fn direct_camera_defaults_on_with_stick_opt_out() {
        assert!(parse_direct_camera(None));
        assert!(parse_direct_camera(Some("")));
        assert!(parse_direct_camera(Some("direct")));
        assert!(parse_direct_camera(Some("1")));
        assert!(parse_direct_camera(Some("native")));
        assert!(!parse_direct_camera(Some("stick")));
        assert!(!parse_direct_camera(Some("emulated")));
        assert!(!parse_direct_camera(Some("0")));
        assert!(!parse_direct_camera(Some("off")));
        assert!(!parse_direct_camera(Some("false")));
        assert!(!parse_direct_camera(Some(" OFF ")));
    }

    #[test]
    fn camera_live_is_true_immediately_after_fresh_last_look() {
        let prev_base = super::BASE.swap(0x1000, std::sync::atomic::Ordering::SeqCst);
        let prev_last = super::LAST_LOOK_US.swap(super::now_us(), std::sync::atomic::Ordering::SeqCst);
        let prev_wheel = super::RADIAL_WHEEL_CACHED.swap(false, std::sync::atomic::Ordering::SeqCst);
        let prev_wheel_us = super::RADIAL_WHEEL_CACHED_US.swap(super::now_us(), std::sync::atomic::Ordering::SeqCst);
        let live = super::camera_live();
        super::BASE.store(prev_base, std::sync::atomic::Ordering::SeqCst);
        super::LAST_LOOK_US.store(prev_last, std::sync::atomic::Ordering::SeqCst);
        super::RADIAL_WHEEL_CACHED.store(prev_wheel, std::sync::atomic::Ordering::SeqCst);
        super::RADIAL_WHEEL_CACHED_US.store(prev_wheel_us, std::sync::atomic::Ordering::SeqCst);
        assert!(live);
    }
}
