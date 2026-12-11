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
use std::sync::atomic::{AtomicUsize, Ordering};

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

/// The image, once the hook is in (0: not).
static BASE: AtomicUsize = AtomicUsize::new(0);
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
    fn nothing_is_bypassed_without_the_hook() {
        assert_eq!(auto_center_state(0x10_0000, 0), None);
    }
}
