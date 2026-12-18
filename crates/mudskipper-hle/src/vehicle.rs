//! No vehicle camera auto-centre, build 1.0.2.1 only (RVAs from the
//! preferred base `0x140000000`; the image's BLAKE3 hash is checked, and
//! the bytes of the one call hooked): F1 Game settings, Display: Vehicle
//! camera stays put, or `MUD_NO_AUTO_CENTER=1` from the start.
//!
//! The call to the follow camera's auto-centre update is hooked; while the
//! switch is on and the player is in a vehicle the camera is held where the
//! player left it, its springs at rest. With the switch off the hook only
//! reads the switch and the title's update runs as before.
//! Without `MUD_NO_AUTO_CENTER=1` no hook is placed at all (on by default again since 2026-12-07 at the user's word, as in the previous build; off from the 2026-12-06 evening merge, plan rule 1).
//! With the hook placed, F8 goes through larp's three modes since
//! 2026-12-11 (the user's request to bring larp's keys to the Mudskipper AMD
//! build; `mudskipper_gpu`'s `playkeys`): auto (held while the mouse turns
//! the camera, the game's auto-centre again 1.5 s after it stops), stays put,
//! the game's own. `MUD_NO_AUTO_CENTER=auto` starts in auto.
//!
//! Ported from larp (larp-github deb2a0d, `crates/larp-hle/src/vehicle.rs`,
//! GPL-3.0-or-later), which took it from Darner (`crates/darner-hle/src/
//! mousehook.rs`, GPL-3.0, TrustNo1): the auto-centre bypass. Whether the
//! player is in a vehicle comes from `gameinput`'s player state (the
//! globals `title_cheats` checks), not larp's walk of the entity tables;
//! larp's keyboard driving is not ported (Mudskipper's keys follow the
//! vehicle already, `MUD_KBM_CONTEXT`).

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use mudskipper_loader::callhook::{self, Regs};

/// The first 16 hex digits of build 1.0.2.1's BLAKE3 hash.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

const UI_FRONTEND_ACTIVE: usize = 0x0984_8c01;
const USER_PAUSE: usize = 0x0abb_e2e0;
const MENU_PAUSE: usize = 0x0abb_e2e1;
const SYS_PAUSE: usize = 0x0744_6278;
const LOCAL_PLAYER: usize = 0x0ab5_6e38;

/// The follow camera's call to its auto-centre update
/// (`0x1407c5ee1: call 0x140b69900`).
const AUTO_CENTER_CALL_SITE: usize = 0x007c_5ee1;
const AUTO_CENTER_UPDATE: usize = 0x00b6_9900;

/// `camInterface`'s camera directors (`0x145715680`, `0x144e747b0`,
/// `0x1450ea1c0`): the gameplay one, the two cinematic ones and the one
/// rendered now (2026-12-18, from the NVIDIA engine's `vehicle.rs`, which
/// has them from LarpCity, larpcity/larp, GPL-3.0-or-later).
const CAM_GAMEPLAY_DIRECTOR: usize = 0x099f_ece8;
const CAM_CINEMATIC_DIRECTOR: usize = 0x098c_1470;
const CAM_CINEMATIC_ALT_DIRECTOR: usize = 0x098c_1478;
const CAM_DOMINANT_DIRECTOR: usize = 0x098c_14e8;
/// `camBaseDirector::m_RenderState` (0 rendering, 1 in, 2 out, 3 not) and `m_Paused`.
const CAM_DIR_RENDER_STATE_OFF: u64 = 0x258;
const CAM_DIR_PAUSED_OFF: u64 = 0x25e;

/// The image, once the hook is in (0: not).
static BASE: AtomicUsize = AtomicUsize::new(0);
/// The image, for [`playing`] and [`is_cinematic_camera_active`], once a
/// reader that needs them is in ([`know_image`]; 0: not).
static IMAGE: AtomicUsize = AtomicUsize::new(0);
static AC_AFTER: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// Auto-centre updates under way on this thread, bypassed:
    /// `(real_ret, auto_center, heading, pitch)`.
    static AC_CALLS: RefCell<Vec<(u64, u64, f32, f32)>> = const { RefCell::new(Vec::new()) };
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

/// Whether the hook is to be placed (`MUD_NO_AUTO_CENTER=1`). Mudskipper(1)
/// placed it unless `0`; since the 2026-12-06 evening merge only when asked
/// (plan rule 1: a detour in the title's code on every run waits for its
/// A/B on an AMD and an NVIDIA card). Without it the menu's switch says the
/// hook is not placed.
fn wanted() -> bool {
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    std::env::var_os("MUD_NO_AUTO_CENTER").is_none_or(|v| v != "0")
}

/// Hooks the follow camera's auto-centre call in the image at `base`, if it
/// is build 1.0.2.1 (`blake3_hex`).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    // The play state for F1's stick rows and field of view (2026-12-18),
    // whatever the auto-centre switch says.
    if blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        // SAFETY: the caller's image, of the build checked.
        unsafe { know_image(base) };
        mudskipper_gpu::title_options::hooked(mudskipper_gpu::title_options::Hook::Sticks);
    }
    if !wanted() {
        return;
    }
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        tracing::info!("vehicle camera auto-centre: no hook for this build; the menu's row does nothing");
        return;
    }
    let stub = match callhook::after_stub(ac_returned) {
        Ok(stub) => stub,
        Err(e) => {
            tracing::warn!(error = %e, "vehicle camera auto-centre: not hooked (no return stub)");
            return;
        }
    };
    AC_AFTER.store(stub, Ordering::Relaxed);
    BASE.store(base, Ordering::Release);
    // SAFETY: the caller's promise; `redirect_call` checks the 5 bytes are
    // that call before it writes anything.
    match unsafe { callhook::redirect_call(base + AUTO_CENTER_CALL_SITE, base + AUTO_CENTER_UPDATE, ac_entered) } {
        Ok(()) => {
            mudskipper_gpu::auto_center_hooked();
            tracing::info!("vehicle camera auto-centre: the follow camera's call hooked (F1 Display, MUD_NO_AUTO_CENTER)");
        }
        Err(e) => {
            BASE.store(0, Ordering::Release);
            tracing::warn!(error = %e, "vehicle camera auto-centre: the call differs; the title's auto-centre stays");
        }
    }
}

/// Before the auto-centre update `(rcx = auto_center, dl = flag)`: when it
/// is to be bypassed, the heading / pitch it follows now are kept and its
/// return taken, so [`ac_returned`] can put them back.
unsafe extern "C" fn ac_entered(regs: *mut Regs) {
    // Held as the F1 row or F8 says: stays put, or F8's auto while the mouse
    // turned the camera in the last 1.5 s (2026-12-11, larp's three modes,
    // the user's request to bring larp's keys to the Mudskipper AMD build).
    if !mudskipper_gpu::vehicle_camera_held() {
        return;
    }
    // SAFETY: `callhook`'s saved volatile registers and stack return slot.
    let regs = unsafe { &mut *regs };
    let Ok(Some((h, p))) = std::panic::catch_unwind(|| auto_center_state(regs.rcx, regs.rdx)) else {
        return;
    };
    AC_CALLS.with(|c| c.borrow_mut().push((regs.ret, regs.rcx, h, p)));
    regs.ret = AC_AFTER.load(Ordering::Relaxed) as u64;
}

unsafe extern "C" fn ac_returned(_rax: u64, slot: *mut u64) {
    let Some((ret, ac, h, p)) = AC_CALLS.with(|c| c.borrow_mut().pop()) else {
        std::process::abort();
    };
    // SAFETY: the after stub's return-address slot on the stack.
    unsafe { *slot = ret };
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: `ac` was checked in `auto_center_state` for this call.
        unsafe { hold(ac, h, p) };
    });
}

/// The heading / pitch the auto-centre at `ac` follows, when its update is
/// to be bypassed (flag 0, the player in a vehicle, in play).
fn auto_center_state(ac: u64, flag: u64) -> Option<(f32, f32)> {
    let base = BASE.load(Ordering::Acquire);
    if (flag & 0xff) != 0 || !ptr_ok(ac) || base == 0 || !in_play(base) || !crate::modules::gameinput::player_in_vehicle() {
        return None;
    }
    // SAFETY: `ac + 0xd8` / `ac + 0xe0` hold pointers to the current heading
    // and pitch (the auto-centre's layout in 1.0.2.1), each checked.
    let (h, p) = unsafe {
        let h_ptr = ((ac + 0xd8) as *const u64).read_unaligned();
        let p_ptr = ((ac + 0xe0) as *const u64).read_unaligned();
        if !ptr_ok(h_ptr) || !ptr_ok(p_ptr) {
            return None;
        }
        ((h_ptr as *const f32).read_unaligned(), (p_ptr as *const f32).read_unaligned())
    };
    (h.is_finite() && p.is_finite()).then_some((h, p))
}

/// A damped spring (0x1c bytes) at rest at `val`.
///
/// # Safety
/// `spring` is one.
unsafe fn reset_spring(spring: *mut u8, val: f32) {
    // SAFETY: the caller's.
    unsafe {
        spring.cast::<f32>().write_unaligned(val);
        spring.add(0x04).cast::<f32>().write_unaligned(0.0);
        spring.add(0x10).cast::<f32>().write_unaligned(val);
        spring.add(0x18).cast::<f32>().write_unaligned(1.0);
    }
}

/// The auto-centre's outputs held at `(h, p)`, its springs at rest.
///
/// # Safety
/// `ac` is the live auto-centre whose update just returned.
unsafe fn hold(ac: u64, h: f32, p: f32) {
    let out = [h, p, 0.0f32, 0.0f32];
    // SAFETY: the caller's; the output pointer is checked before use.
    unsafe {
        let out_ptr = ((ac + 0xe8) as *const u64).read_unaligned();
        if ptr_ok(out_ptr) {
            (out_ptr as *mut [f32; 4]).write_unaligned(out);
        }
        let a = ac as *mut u8;
        a.add(0xf0).cast::<[f32; 4]>().write_unaligned(out);
        reset_spring(a.add(0x48), 0.0);
        reset_spring(a.add(0x64), 0.0);
        reset_spring(a.add(0x80), h);
        reset_spring(a.add(0x9c), p);
        a.add(0x178).cast::<f32>().write_unaligned(0.0);
    }
}

/// Lets [`playing`] and [`is_cinematic_camera_active`] read the image at
/// `base` (the field of view's hook, `crate::fov`).
///
/// # Safety
/// `base` is the mapped build 1.0.2.1 image.
pub unsafe fn know_image(base: usize) {
    IMAGE.store(base, Ordering::Release);
}

/// The title is in play: no front end, pause or map.
pub fn playing() -> bool {
    let base = IMAGE.load(Ordering::Acquire);
    base != 0 && in_play(base)
}

/// Whether the player is in a vehicle (`gameinput`'s player state).
pub fn in_vehicle() -> bool {
    crate::modules::gameinput::player_in_vehicle()
}

/// # Safety
/// `dir` may be any value; `dominant` is the director rendered now.
unsafe fn director_rendering(dir: u64, dominant: u64) -> bool {
    if !ptr_ok(dir) {
        return false;
    }
    if dir == dominant {
        return true;
    }
    // SAFETY: a pointer-checked `camBaseDirector*` from `.data`.
    unsafe {
        let render_state = ((dir + CAM_DIR_RENDER_STATE_OFF) as *const u32).read_unaligned();
        let paused = ((dir + CAM_DIR_PAUSED_OFF) as *const u8).read();
        paused == 0 && render_state < 3
    }
}

/// # Safety
/// `base` is the build 1.0.2.1 image (or a test's memory over every
/// director's slot).
unsafe fn cinematic_camera_active_in(base: usize) -> bool {
    // SAFETY: the caller's; the directors' globals lie in `.data`.
    unsafe {
        let dominant = ((base + CAM_DOMINANT_DIRECTOR) as *const u64).read_unaligned();
        let gameplay = ((base + CAM_GAMEPLAY_DIRECTOR) as *const u64).read_unaligned();
        let cin_a = ((base + CAM_CINEMATIC_DIRECTOR) as *const u64).read_unaligned();
        let cin_b = ((base + CAM_CINEMATIC_ALT_DIRECTOR) as *const u64).read_unaligned();
        director_rendering(cin_a, dominant) || director_rendering(cin_b, dominant) || (ptr_ok(dominant) && ptr_ok(gameplay) && dominant != gameplay)
    }
}

/// Whether the title's cinematic camera (or another camera that is not the
/// gameplay one) is rendering.
pub fn is_cinematic_camera_active() -> bool {
    static LAST: AtomicBool = AtomicBool::new(false);
    let base = IMAGE.load(Ordering::Acquire);
    // SAFETY: `IMAGE` is set only for build 1.0.2.1.
    let active = base != 0 && in_play(base) && unsafe { cinematic_camera_active_in(base) };
    if LAST.swap(active, Ordering::Relaxed) != active {
        tracing::info!(cinematic = active, "vehicle: cinematic camera changed");
    }
    active
}

/// The title is in play: no front end, pause or map, and a local player.
fn in_play(base: usize) -> bool {
    if crate::mapmouse::is_map_active() {
        return false;
    }
    // SAFETY: `.data` globals of the 1.0.2.1 image.
    unsafe {
        *((base + UI_FRONTEND_ACTIVE) as *const u8) == 0
            && *((base + USER_PAUSE) as *const u8) == 0
            && *((base + MENU_PAUSE) as *const u8) == 0
            && *((base + SYS_PAUSE) as *const u8) == 0
            && ((base + LOCAL_PLAYER) as *const u64).read_unaligned() != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spring_at_rest_holds_its_value() {
        let mut spring = [0xFFu8; 0x1c];
        // SAFETY: 0x1c bytes of our own.
        unsafe { reset_spring(spring.as_mut_ptr(), 2.5) };
        let f = |at: usize| f32::from_le_bytes(spring[at..at + 4].try_into().unwrap());
        assert_eq!((f(0), f(4), f(0x10), f(0x18)), (2.5, 0.0, 2.5, 1.0));
    }

    #[test]
    fn a_camera_other_than_the_gameplay_one_is_cinematic() {
        // Our own memory over the span of the directors' slots only.
        let low = CAM_CINEMATIC_DIRECTOR;
        let mut span = vec![0u64; (CAM_GAMEPLAY_DIRECTOR + 8 - low) / 8];
        let at = |rva: usize| (rva - low) / 8;
        span[at(CAM_GAMEPLAY_DIRECTOR)] = 0x10_0000;
        span[at(CAM_DOMINANT_DIRECTOR)] = 0x10_0000;
        let base = span.as_ptr() as usize - low;
        // SAFETY: every director's slot lies in `span` (no cinematic one set).
        assert!(!unsafe { cinematic_camera_active_in(base) });
        span[at(CAM_DOMINANT_DIRECTOR)] = 0x20_0000;
        let base = span.as_ptr() as usize - low;
        // SAFETY: as above.
        assert!(unsafe { cinematic_camera_active_in(base) });
    }

    #[test]
    fn nothing_is_bypassed_without_the_hook() {
        assert_eq!(auto_center_state(0x10_0000, 0), None);
    }
}
