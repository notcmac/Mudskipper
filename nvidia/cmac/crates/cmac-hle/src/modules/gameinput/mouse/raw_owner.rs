//! Who has the mouse's raw input, and when `cmac-raw-mouse` ([`super::raw_thread`]) takes it back.
//!
//! From vodka (skuza-oss/vodka), v0.9.0, ff08ad6 and e9debac (#4069, #4921; credit @Gaetarra),
//! `crates/larp-hle/src/mouselook.rs` (`MouseOwner`, `OwnerAction`, `ReclaimState`,
//! `registered_raw_devices`, `check_raw_mouse_owner`), GPL-3.0-or-later; ported 2026-12-22 for
//! `CMAC_MOUSE_RECLAIM` (on; `0`: registered once and never looked at again, as before).
//!
//! Windows keeps one raw mouse target per process. An overlay in the game's process (NVIDIA's
//! `nvspcap64.dll` on Alt+Z, for one) registers the mouse for a window of its own, or for the
//! game's. The thread's window then heard nothing any more, and since it still counted as the one
//! that has the mouse, the title's window ignored its own reports too: the look stayed dead until a
//! restart. Now the thread asks Windows once a second who has the mouse. It steps back while a
//! window of someone else's has it (the title's window takes the reports, as without the thread),
//! and takes it back once the game is in front and that window let go.
//!
//! Different from vodka, on purpose:
//! - A mouse nobody has (an overlay opened and closed between two checks) is taken back too, not
//!   given up for good: nobody is there to be fought.
//! - Where the overlay keeps its window but the title's window has had the mouse for
//!   [`WINDOW_HELD_CHECKS`] checks, the overlay no longer uses it: the thread takes it from the
//!   title's window, at most [`LIVE_RECLAIMS`] times a run. vodka stays on the title's window, with
//!   its once-a-frame reports, for as long as that overlay window lives.

use windows_sys::Win32::UI::Input::RAWINPUTDEVICE;

/// Checks in a row that may take the mouse back before the fight is taken for a lasting one and the
/// title's window keeps it.
pub(super) const MAX_STREAK: u8 = 3;
/// Checks in a row with the mouse ours before the count above starts again.
const HEALTHY_CHECKS: u8 = 2;
/// Checks in a row the title's window has to have had the mouse, with a live overlay window about,
/// before the thread takes it back.
const WINDOW_HELD_CHECKS: u8 = 3;
/// How often that may happen in one run.
const LIVE_RECLAIMS: u8 = 3;

/// Where the process's mouse reports (generic desktop page 1, usage 2) go, seen from one window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MouseOwner {
    Ours,
    /// Another window (0: no window named, the reports follow the focus).
    Other(usize),
    /// Nobody asked for them.
    Unregistered,
}

pub(super) fn mouse_owner(devices: &[RAWINPUTDEVICE], ours: usize) -> MouseOwner {
    match devices.iter().find(|d| d.usUsagePage == 0x01 && d.usUsage == 0x02) {
        Some(d) if d.hwndTarget as usize == ours => MouseOwner::Ours,
        Some(d) => MouseOwner::Other(d.hwndTarget as usize),
        None => MouseOwner::Unregistered,
    }
}

/// The process's raw input registrations (`None`: they could not be read).
pub(super) fn registered_raw_devices() -> Option<Vec<RAWINPUTDEVICE>> {
    use windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
    use windows_sys::Win32::UI::Input::GetRegisteredRawInputDevices;
    let mut list = vec![RAWINPUTDEVICE::default(); 8];
    for _ in 0..3 {
        let mut count = list.len() as u32;
        // SAFETY: `list` has room for `count` entries of the size given.
        let got = unsafe { GetRegisteredRawInputDevices(list.as_mut_ptr(), &mut count, size_of::<RAWINPUTDEVICE>() as u32) };
        if got != u32::MAX {
            list.truncate(got as usize);
            return Some(list);
        }
        let short = std::io::Error::last_os_error().raw_os_error() == Some(ERROR_INSUFFICIENT_BUFFER as i32);
        if !short || count as usize <= list.len() {
            return None;
        }
        list.resize(count as usize, RAWINPUTDEVICE::default());
    }
    None
}

/// Whether the mouse's reports are known to go somewhere else than `hwnd`.
pub(super) fn is_elsewhere(hwnd: usize) -> bool {
    registered_raw_devices().is_some_and(|list| mouse_owner(&list, hwnd) != MouseOwner::Ours)
}

pub(super) fn window_class(hwnd: usize) -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut buf = [0u16; 128];
    // SAFETY: a plain query into a local buffer; a stale handle just fails (0).
    let n = unsafe { GetClassNameW(hwnd as *mut std::ffi::c_void, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub(super) fn window_alive(hwnd: usize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
    // SAFETY: a plain question about a handle; a stale one answers 0.
    hwnd != 0 && unsafe { IsWindow(hwnd as *mut std::ffi::c_void) } != 0
}

/// What the thread does after one look at the owner.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum OwnerAction {
    /// The mouse is ours.
    Keep,
    /// Step back without taking anything: the game is not in front, or a live window of someone
    /// else's has the mouse.
    Wait,
    /// Take the mouse back.
    Reclaim,
    /// Leave it to the title's window for good and end the thread.
    Yield,
}

#[derive(Default)]
pub(super) struct ReclaimState {
    pub(super) streak: u8,
    healthy: u8,
    /// The window someone else took the mouse with. It is never fought while it lives and has the
    /// mouse.
    pub(super) parked_foreign: Option<usize>,
    /// Checks in a row with that window alive but the mouse at the title's window.
    window_held: u8,
    live_reclaims: u8,
}

impl ReclaimState {
    pub(super) fn step(
        &mut self,
        owner: MouseOwner,
        game_window: usize,
        game_focused: bool,
        is_window: impl Fn(usize) -> bool,
    ) -> OwnerAction {
        match owner {
            MouseOwner::Ours => {
                self.parked_foreign = None;
                self.window_held = 0;
                if self.streak > 0 {
                    self.healthy = self.healthy.saturating_add(1);
                    if self.healthy >= HEALTHY_CHECKS {
                        self.streak = 0;
                        self.healthy = 0;
                    }
                }
                return OwnerAction::Keep;
            }
            // With no window named the reports go to whatever window of ours has the focus, the
            // title's: whoever asked for that wants them there.
            MouseOwner::Other(0) => {
                self.parked_foreign = None;
                return OwnerAction::Yield;
            }
            _ => {}
        }
        self.healthy = 0;
        // Without the title's window the focus cannot be judged, nor its registration told from
        // someone else's.
        if game_window == 0 {
            self.parked_foreign = None;
            return OwnerAction::Yield;
        }
        // Someone else's window that took the mouse is left alone while it lives, also when the
        // title's window has taken the mouse since. One that unregistered the mouse is done with
        // it, window or not: nobody else would register it again (e9debac).
        if let Some(foreign) = self.parked_foreign
            && owner != MouseOwner::Unregistered
            && is_window(foreign)
        {
            if owner == MouseOwner::Other(game_window) && game_focused && self.live_reclaims < LIVE_RECLAIMS {
                self.window_held += 1;
                if self.window_held >= WINDOW_HELD_CHECKS {
                    self.window_held = 0;
                    self.live_reclaims += 1;
                    return self.reclaim_when_focused(game_focused);
                }
            } else {
                self.window_held = 0;
            }
            return OwnerAction::Wait;
        }
        self.window_held = 0;
        if let MouseOwner::Other(hwnd) = owner
            && hwnd != game_window
        {
            self.parked_foreign = Some(hwnd);
            if is_window(hwnd) {
                return OwnerAction::Wait;
            }
        }
        self.reclaim_when_focused(game_focused)
    }

    fn reclaim_when_focused(&mut self, game_focused: bool) -> OwnerAction {
        if !game_focused {
            return OwnerAction::Wait;
        }
        self.parked_foreign = None;
        if self.streak >= MAX_STREAK {
            return OwnerAction::Yield;
        }
        self.streak += 1;
        OwnerAction::Reclaim
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn mouse_owner_tells_ours_from_another_window_or_none() {
        let dev = |usage: u16, hwnd: usize| RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: usage,
            dwFlags: 0,
            hwndTarget: hwnd as *mut std::ffi::c_void,
        };
        let ours = 0x1230;
        assert_eq!(mouse_owner(&[], ours), MouseOwner::Unregistered);
        // Another device class (the keyboard, usage 6) elsewhere does not matter.
        assert_eq!(mouse_owner(&[dev(0x06, 0x9990), dev(0x02, 0x1230)], ours), MouseOwner::Ours);
        assert_eq!(mouse_owner(&[dev(0x06, 0x1230)], ours), MouseOwner::Unregistered);
        assert_eq!(mouse_owner(&[dev(0x02, 0x4560)], ours), MouseOwner::Other(0x4560));
        assert_eq!(mouse_owner(&[dev(0x02, 0)], ours), MouseOwner::Other(0));
    }

    /// vodka's `reclaim_state_recovers_game_window_and_ephemeral_foreign_takeover`, but for its last
    /// line: a mouse nobody has is taken back here ([`an_unregistered_mouse_is_taken_back`]).
    #[test]
    fn reclaim_state_recovers_game_window_and_ephemeral_foreign_takeover() {
        let game = 0x2000usize;
        let ephemeral = 0x9000usize;
        let other_foreign = 0xA000usize;
        let mut state = ReclaimState::default();

        // While the game window is unfocused (an overlay holds the focus), wait without burning the streak.
        assert_eq!(state.step(MouseOwner::Other(game), game, false, |_| true), OwnerAction::Wait);
        assert_eq!(state.step(MouseOwner::Other(game), game, false, |_| true), OwnerAction::Wait);
        assert_eq!(state.streak, 0);

        // Once focused again, reclaim succeeds and resets after sustained ownership.
        assert_eq!(state.step(MouseOwner::Other(game), game, true, |_| true), OwnerAction::Reclaim);
        assert_eq!(state.streak, 1);
        assert_eq!(state.step(MouseOwner::Ours, game, true, |_| true), OwnerAction::Keep);
        assert_eq!(state.streak, 1);
        assert_eq!(state.step(MouseOwner::Ours, game, true, |_| true), OwnerAction::Keep);
        assert_eq!(state.streak, 0);

        // A live foreign window parks politely, even if the title's window registers itself while
        // the foreign window stays open.
        assert_eq!(state.step(MouseOwner::Other(ephemeral), game, true, |h| h == ephemeral), OwnerAction::Wait);
        assert_eq!(state.parked_foreign, Some(ephemeral));
        assert_eq!(state.step(MouseOwner::Other(game), game, true, |h| h == ephemeral), OwnerAction::Wait);

        // Once the ephemeral foreign window is destroyed, wait if unfocused, then reclaim on focus.
        assert_eq!(state.step(MouseOwner::Unregistered, game, false, |_| false), OwnerAction::Wait);
        assert_eq!(state.parked_foreign, Some(ephemeral));
        assert_eq!(state.step(MouseOwner::Unregistered, game, true, |_| false), OwnerAction::Reclaim);
        assert_eq!(state.parked_foreign, None);
        assert_eq!(state.streak, 1);
        assert_eq!(state.step(MouseOwner::Ours, game, true, |_| false), OwnerAction::Keep);
        assert_eq!(state.step(MouseOwner::Ours, game, true, |_| false), OwnerAction::Keep);
        assert_eq!(state.streak, 0);

        // If a destroyed foreign window is replaced by another live foreign window, stay parked.
        assert_eq!(state.step(MouseOwner::Other(ephemeral), game, true, |h| h == ephemeral), OwnerAction::Wait);
        assert_eq!(state.step(MouseOwner::Other(other_foreign), game, true, |h| h == other_foreign), OwnerAction::Wait);
        assert_eq!(state.parked_foreign, Some(other_foreign));
        assert_eq!(state.streak, 0);

        // An overlay that lets the mouse go but keeps its window open: reclaim once focused.
        let mut kept_open = ReclaimState::default();
        assert_eq!(kept_open.step(MouseOwner::Other(ephemeral), game, true, |_| true), OwnerAction::Wait);
        assert_eq!(kept_open.step(MouseOwner::Unregistered, game, false, |_| true), OwnerAction::Wait);
        assert_eq!(kept_open.step(MouseOwner::Unregistered, game, true, |_| true), OwnerAction::Reclaim);
        assert_eq!(kept_open.streak, 1);

        // Persistent contention on the game window yields once the streak cap is reached.
        let mut contend = ReclaimState::default();
        for expected in 1..=MAX_STREAK {
            assert_eq!(contend.step(MouseOwner::Other(game), game, true, |_| false), OwnerAction::Reclaim);
            assert_eq!(contend.streak, expected);
        }
        assert_eq!(contend.step(MouseOwner::Other(game), game, true, |_| false), OwnerAction::Yield);

        // No window named and an unknown game window still yield immediately.
        let mut fresh = ReclaimState::default();
        assert_eq!(fresh.step(MouseOwner::Other(0), game, true, |_| true), OwnerAction::Yield);
        assert_eq!(fresh.step(MouseOwner::Other(ephemeral), 0, true, |_| true), OwnerAction::Yield);
        assert_eq!(fresh.step(MouseOwner::Other(game), 0, false, |_| true), OwnerAction::Yield);
    }

    /// An overlay that opened and closed between two checks leaves the mouse with nobody: it is
    /// taken back once the game is in front, and given up after [`MAX_STREAK`] times in a row.
    #[test]
    fn an_unregistered_mouse_is_taken_back() {
        let game = 0x2000;
        let mut state = ReclaimState::default();
        assert_eq!(state.step(MouseOwner::Unregistered, game, false, |_| true), OwnerAction::Wait);
        for _ in 0..MAX_STREAK {
            assert_eq!(state.step(MouseOwner::Unregistered, game, true, |_| true), OwnerAction::Reclaim);
        }
        assert_eq!(state.step(MouseOwner::Unregistered, game, true, |_| true), OwnerAction::Yield);
    }

    /// The overlay keeps its window for ever but no longer has the mouse: the title's window had it
    /// for [`WINDOW_HELD_CHECKS`] checks with the game in front, and the thread takes it back. Not
    /// while the overlay has it, not while the game is behind, and [`LIVE_RECLAIMS`] times a run.
    #[test]
    fn a_live_overlay_window_without_the_mouse_does_not_keep_the_thread_out() {
        let (game, overlay) = (0x2000, 0x9000);
        let mut state = ReclaimState::default();
        for _ in 0..10 {
            assert_eq!(state.step(MouseOwner::Other(overlay), game, true, |_| true), OwnerAction::Wait);
        }
        for _ in 0..10 {
            assert_eq!(state.step(MouseOwner::Other(game), game, false, |_| true), OwnerAction::Wait);
        }
        for round in 0..LIVE_RECLAIMS + 2 {
            for _ in 1..WINDOW_HELD_CHECKS {
                assert_eq!(state.step(MouseOwner::Other(game), game, true, |_| true), OwnerAction::Wait);
            }
            let expected = if round < LIVE_RECLAIMS { OwnerAction::Reclaim } else { OwnerAction::Wait };
            assert_eq!(state.step(MouseOwner::Other(game), game, true, |_| true), expected, "round {round}");
            // Ours again for a while, then the overlay takes it once more.
            for _ in 0..HEALTHY_CHECKS {
                assert_eq!(state.step(MouseOwner::Ours, game, true, |_| true), OwnerAction::Keep);
            }
            assert_eq!(state.step(MouseOwner::Other(overlay), game, true, |_| true), OwnerAction::Wait);
        }
    }

    /// A message-only window of a system class (destroy with `DestroyWindow`).
    pub(in super::super) fn message_window() -> *mut std::ffi::c_void {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, HWND_MESSAGE};
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: a NUL-terminated system class name; no parent but the message root.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!hwnd.is_null());
        hwnd
    }

    /// Registers (or with `RIDEV_REMOVE` and no window, removes) the mouse.
    pub(in super::super) fn register_mouse(hwnd: *mut std::ffi::c_void, flags: u32) -> bool {
        use windows_sys::Win32::UI::Input::RegisterRawInputDevices;
        let device = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: flags, hwndTarget: hwnd };
        // SAFETY: one entry, for a window of this process (or none to remove).
        unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 }
    }

    /// The real API, as the thread sees it: the last registration of the mouse wins and the
    /// process's list names the new window.
    #[test]
    fn raw_mouse_registration_follows_the_last_window() {
        use windows_sys::Win32::UI::Input::{RIDEV_INPUTSINK, RIDEV_REMOVE};
        use windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow;
        let _guard = super::super::test_lock();
        let (ours, theirs) = (message_window(), message_window());
        assert!(register_mouse(ours, RIDEV_INPUTSINK));
        assert_eq!(mouse_owner(&registered_raw_devices().unwrap(), ours as usize), MouseOwner::Ours);
        assert!(!is_elsewhere(ours as usize));
        assert!(register_mouse(theirs, RIDEV_INPUTSINK));
        assert_eq!(mouse_owner(&registered_raw_devices().unwrap(), ours as usize), MouseOwner::Other(theirs as usize));
        assert!(is_elsewhere(ours as usize));
        assert!(window_class(theirs as usize).eq_ignore_ascii_case("static"));
        assert!(register_mouse(std::ptr::null_mut(), RIDEV_REMOVE));
        assert_eq!(mouse_owner(&registered_raw_devices().unwrap(), ours as usize), MouseOwner::Unregistered);
        // SAFETY: the windows made above, on this thread.
        unsafe {
            DestroyWindow(ours);
            DestroyWindow(theirs);
        }
        assert!(!window_alive(ours as usize) && !window_alive(0));
    }
}
