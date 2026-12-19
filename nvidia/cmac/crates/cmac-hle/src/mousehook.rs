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

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use cmac_loader::callhook::{self, Regs};

use crate::modules::gameinput::mouse;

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
/// The camera counts as live while the title asked for it this recently.
const LIVE_US: u64 = 100_000;
/// A second look camera that asks within this time gets the same motion.
const BLEND_US: u64 = 1_500;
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
/// `(block, when, title tick, dx, dy)` of the last hand-out, for the second camera (the tick
/// added 2026-12-11, vodka 79a6612).
static BLEND_LATCH: Mutex<(usize, u64, u32, i32, i32)> = Mutex::new((0, 0, 0, 0, 0));
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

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
    }
}

/// Drops motion not yet given to the camera (the mouse was let go).
pub fn clear_motion() {
    CAM.clear();
    cmac_gpu::framewarp::discard_mouse();
}

/// Whether the mouse turns the camera directly now: the hook is in, the
/// title asked for the camera lately, and no weapon / radio wheel is open.
/// Otherwise the mouse goes to the right stick.
pub fn camera_live() -> bool {
    // (2026-12-11: nor while the title has the look turned off on the block, vodka 8c65543.)
    if BASE.load(Ordering::Relaxed) == 0 || mouse::right_stick_mouse_active() || LOOK_LOCKED_BY_BLOCK.load(Ordering::Relaxed) {
        return false;
    }
    let last = LAST_LOOK_US.load(Ordering::Relaxed);
    last != 0 && now_us().saturating_sub(last) < LIVE_US && !cached_radial_wheel_active()
}

/// The motion since the last hand-out; repeated for the second camera that
/// asks within [`BLEND_US`]. Motion gathered while the camera was not asked
/// for (menus, the map) is dropped, so the view does not jump afterwards.
///
/// 2026-12-11: `engine_ms` is the title's tick (its engine time in ms, 0 when not read); with the
/// raw input thread on (`CMAC_MOUSE_RAW_THREAD`), a second camera of the same tick gets the same
/// motion up to 50 ms later as well ([`share_latched`], vodka 79a6612).
///
/// `scale`: radians per count on each axis, for Frame Warp's calibration (vodka 0.8.1).
fn take_motion(block: usize, engine_ms: u32, scale: [f32; 2]) -> (i32, i32) {
    let now = now_us();
    let last = LAST_LOOK_US.swap(now, Ordering::Relaxed);
    let mut latch = BLEND_LATCH.lock().unwrap_or_else(|e| e.into_inner());
    let (last_block, last_us, last_ms, last_dx, last_dy) = *latch;
    if share_latched(last_block, block, last_us, now, (last_ms, engine_ms), mouse::raw_thread_wanted()) {
        return (last_dx, last_dy);
    }
    let (dx, dy) = CAM.take();
    let (dx, dy) = if last == 0 || now.saturating_sub(last) >= LIVE_US {
        cmac_gpu::framewarp::discard_mouse();
        (0, 0)
    } else {
        // Only a fresh drain moves Frame Warp's watermark (vodka 0.8.1 `take_delta`).
        cmac_gpu::framewarp::mark_input_consumed(scale);
        (dx, dy)
    };
    *latch = (block, now, engine_ms, dx, dy);
    (dx, dy)
}

/// Whether `block`'s run of the look at `now` gets the motion the last run (on `last_block`, at
/// `last_us`) was given: another camera within [`BLEND_US`], as before; with `by_tick`, also
/// another camera of the same title tick (`ticks`: the last run's and this one's, 0 when not
/// read) within 50 ms. From vodka (skuza-oss/vodka, GPL-3.0-or-later) 79a6612 (`share_latched`),
/// 2026-12-11.
fn share_latched(last_block: usize, block: usize, last_us: u64, now: u64, ticks: (u32, u32), by_tick: bool) -> bool {
    if last_block == 0 || block == last_block {
        return false;
    }
    let dt = now.saturating_sub(last_us);
    dt < BLEND_US || (by_tick && ticks.1 != 0 && ticks.0 == ticks.1 && dt < 50_000)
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

    if !mouse::mouse_captured() {
        clear_motion();
        LAST_LOOK_US.store(now_us(), Ordering::Relaxed);
        return;
    }
    if cached_radial_wheel_active() || mouse::right_stick_mouse_active() {
        clear_motion();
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
    let (dx, dy) = take_motion(block as usize, engine_ms, scale);
    if dx == 0 && dy == 0 {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let base = BASE.load(Ordering::Relaxed);
        // SAFETY: `block` is the live `LookInputBlock` whose callee just
        // filled `+0x00..+0x38`; `base + ENGINE_TIME_MS` lies inside mapped `.data`.
        unsafe {
            let zoom_x = (block as *const u8).add(0x30).cast::<f32>().read_unaligned();
            let zoom_y = (block as *const u8).add(0x34).cast::<f32>().read_unaligned();
            let sx = if zoom_x.is_finite() && (0.02..=2.0).contains(&zoom_x) { zoom_x } else { 1.0 };
            let sy = if zoom_y.is_finite() && (0.02..=2.0).contains(&zoom_y) { zoom_y } else { 1.0 };
            // Z up, right handed: the mouse right (+dx) turns clockwise
            // (-heading), the mouse up (-dy) raises the pitch.
            let dh = -(dx as f32) * sens * sx;
            let dp = if invert_y { dy as f32 } else { -(dy as f32) } * sens * sy;
            let heading_ptr = (block as *mut u8).cast::<f32>();
            let pitch_ptr = (block as *mut u8).add(0x04).cast::<f32>();
            let cur_h = heading_ptr.read_unaligned();
            let cur_p = pitch_ptr.read_unaligned();
            heading_ptr.write_unaligned(if cur_h.is_finite() { cur_h + dh } else { dh });
            pitch_ptr.write_unaligned(if cur_p.is_finite() { cur_p + dp } else { dp });
            // The block's "looked lately" fields, as a stick that moved.
            let now_ms = ((base + ENGINE_TIME_MS) as *const u32).read_unaligned();
            (block as *mut u8).add(0x8c).cast::<f32>().write_unaligned(1.0);
            (block as *mut u8).add(0x90).cast::<u32>().write_unaligned(now_ms);
            (block as *mut u8).add(0x94).write(1);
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
    if !*WANTED {
        return;
    }
    let found = bytes(base, LOOK_PULL, LOOK_PULL_PROLOGUE.len());
    if found != LOOK_PULL_PROLOGUE {
        tracing::warn!(
            ?found,
            "mouse camera: the title's look function differs (another build?): the mouse stays on the right stick"
        );
        return;
    }
    let stub = match callhook::after_stub(look_returned) {
        Ok(stub) => stub,
        Err(e) => {
            tracing::warn!(error = %e, "mouse camera: no direct camera (after_stub failed)");
            return;
        }
    };
    AFTER.store(stub, Ordering::Relaxed);
    BASE.store(base, Ordering::Release);
    // SAFETY: the caller's promise; `hook_entry` checks the 8-byte prologue again.
    match unsafe { callhook::hook_entry(base + LOOK_PULL, &LOOK_PULL_PROLOGUE, look_entered) } {
        Ok(()) => tracing::info!(
            at = format_args!("{:#x}", PREFERRED + LOOK_PULL),
            radians_per_count = mouse::direct_aim_base(*CAMERA_SENS),
            "mouse camera: direct 1:1 camera hook installed (CMAC_MOUSE_CAMERA=direct)"
        ),
        Err(e) => {
            BASE.store(0, Ordering::Release);
            tracing::warn!(error = %e, "mouse camera: hook not placed; the mouse stays on the right stick");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_direct_camera;

    // From vodka 79a6612 (2026-12-11).
    #[test]
    fn a_second_camera_shares_the_motion_within_the_blend_or_with_the_tick() {
        use super::share_latched;
        // The same camera never takes the last run's motion again.
        assert!(!share_latched(0x1000, 0x1000, 10_000, 10_500, (500, 500), true));
        // Another within 1.5 ms shares, tick or not, switch or not.
        assert!(share_latched(0x1000, 0x2000, 10_000, 11_000, (0, 0), false));
        // Another later in the same tick shares only with the switch on.
        assert!(share_latched(0x1000, 0x2000, 10_000, 18_000, (500, 500), true));
        assert!(!share_latched(0x1000, 0x2000, 10_000, 18_000, (500, 500), false));
        // A new tick, or more than 50 ms on: fresh motion.
        assert!(!share_latched(0x1000, 0x2000, 10_000, 43_333, (500, 533), true));
        assert!(!share_latched(0x1000, 0x2000, 10_000, 70_000, (500, 500), true));
        // Nothing handed out yet.
        assert!(!share_latched(0, 0x2000, 10_000, 10_100, (500, 500), true));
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
