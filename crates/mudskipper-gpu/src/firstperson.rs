//! The title's first-person view, which no control of its reaches: F1 Game
//! settings, Display: First-person view, or F7 (from larp's
//! `firstperson.rs`, larp-github deb2a0d, GPL-3.0-or-later; the NVIDIA
//! engine has it as `first_person` and F7).
//!
//! The title's own test for that view is true when its view mode is 2; its
//! camera selector then picks the first-person camera. While the switch is
//! on, the mode is kept at 2 from the selector's entry ([`selecting`]),
//! which runs on the title's camera thread; switched off, the value found
//! there is put back. A short black cut, as when the title changes view.
//! The hook: `apps/mudskipper` `firstperson.rs`, from the per-build table
//! (`mudskipper_game::hooks::FirstPerson`).
//!
//! `MUD_FIRST_PERSON`: `1`, the hook is placed and it starts first person
//! (the menu and F7 switch it); unset or `0`, no hook at all (as before).
//! Mudskipper(1) placed the hook unless `0`; since the 2026-12-06 evening
//! merge only with `1` (plan rule 1: a detour in the title's code on every
//! run waits for its A/B on an AMD and an NVIDIA card).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::live::FIRST_PERSON;

/// The title's view mode for first person.
const MODE: u32 = 2;

/// The hook is placed (the menu says so when it is not).
static HOOKED: AtomicBool = AtomicBool::new(false);
/// The mode is ours, and what the title's was.
static HELD: AtomicBool = AtomicBool::new(false);
static SAVED: AtomicU32 = AtomicU32::new(0);

/// Whether the hook is to be placed (`MUD_FIRST_PERSON=1`, plan rule 1,
/// 2026-12-06 evening).
pub fn wanted() -> bool {
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    std::env::var_os("MUD_FIRST_PERSON").is_none_or(|v| v != "0")
}

/// The hook is placed.
pub fn hooked() {
    HOOKED.store(true, Ordering::Release);
    if FIRST_PERSON.get() {
        tracing::info!("first-person view: on from the start (MUD_FIRST_PERSON)");
    }
}

/// Whether the menu's row and F7 do anything.
pub(crate) fn available() -> bool {
    HOOKED.load(Ordering::Acquire)
}

/// Whether the first-person view is on now (the field of view's hook,
/// `mudskipper_hle::fov`, picks its first-person views by it; 2026-12-18).
pub fn on() -> bool {
    available() && FIRST_PERSON.get()
}

/// F7: the view switched over.
pub(crate) fn key() {
    if !available() {
        return;
    }
    let on = !FIRST_PERSON.get();
    FIRST_PERSON.store(on);
    tracing::info!("F7: MUD_FIRST_PERSON = {}", u8::from(on));
}

/// At the entry of the title's camera selector: the view mode at `mode`
/// is made first person while the switch is on, and the title's own again
/// once it is off.
///
/// # Safety
/// `mode` is the title's view mode, readable and writable, on the thread
/// that selects the camera.
pub unsafe fn selecting(mode: *mut u32) {
    hold(mode, FIRST_PERSON.get());
}

fn hold(mode: *mut u32, on: bool) {
    // SAFETY: the caller's view mode.
    let now = unsafe { mode.read_unaligned() };
    if on {
        if now != MODE {
            if !HELD.swap(true, Ordering::Relaxed) {
                SAVED.store(now, Ordering::Relaxed);
            }
            // SAFETY: as above.
            unsafe { mode.write_unaligned(MODE) };
        }
    } else if HELD.swap(false, Ordering::Relaxed) {
        // SAFETY: as above.
        unsafe { mode.write_unaligned(SAVED.load(Ordering::Relaxed)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_first_person_and_gives_the_titles_mode_back() {
        let mut mode = 1u32;
        let mut select = |on| {
            hold(&mut mode, on);
            mode
        };
        assert_eq!(select(false), 1);
        assert_eq!(select(true), MODE);
        // Held: a second look does not take 2 for the title's mode.
        assert_eq!(select(true), MODE);
        assert_eq!(select(false), 1);
        assert_eq!(select(false), 1);
    }
}
