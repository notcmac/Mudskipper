//! The mouse's raw input on a thread of its own (`cmac-raw-mouse`), added 2026-12-11.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) 79a6612 (its 0.5.3, `mouselook.rs`
//! `start_raw_input_thread`), fitted to this tree's mouse ([`super`]). The mouse's `WM_INPUT`
//! went to the title's window, whose messages the title takes once a frame (`PeekMessage`): at a
//! held frame rate the counts came in bursts, a frame with none and the next with two frames'
//! worth, and the camera stepped. Here a hidden message-only window on its own thread, above
//! normal priority, takes the mouse's raw input for the process (`RIDEV_INPUTSINK`) and adds each
//! report as it comes ([`super::raw_thread_input`]); the title's window keeps its button and
//! wheel messages, which raw input does not take from it.
//!
//! `CMAC_MOUSE_RAW_THREAD` (vodka's name): on by default except on an AMD card
//! (`cmac_gpu::hwinfo::on_unless_amd`; upstream's AMD release has no such thread), `0` or `off`
//! keeps the title's window as before. Should the thread not start (no window, no
//! registration, or no answer within half a second), the title's window is used as before.
//! Never started in tests, which mock the system's calls.
//!
//! Since 2026-12-22 (`CMAC_MOUSE_RECLAIM`, on) it looks once a second whether the mouse is still its
//! own ([`super::raw_owner`], from vodka v0.9.0, ff08ad6 and e9debac, `mouselook.rs`,
//! GPL-3.0-or-later). Before, an overlay that took the mouse left the look dead until a restart.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::raw_owner::{MouseOwner, OwnerAction, ReclaimState, mouse_owner, registered_raw_devices, window_alive, window_class};

/// The thread's window has the mouse's raw input.
pub(super) static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The thread had it and stepped back: the title's window takes it while it is in front.
static STOOD_BACK: AtomicBool = AtomicBool::new(false);
/// The thread's window, 0 without one.
static WINDOW: AtomicUsize = AtomicUsize::new(0);

/// The timer on the thread's window that looks at the owner, and its period.
const OWNER_TIMER: usize = 1;
const OWNER_CHECK_MS: u32 = 1000;
/// Asks the thread to look at the owner now ([`check_soon`]).
const CHECK_NOW: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 1;

/// Whether the title's window `hwnd` may ask for the mouse while nobody noted has it: always, but
/// while the thread has stepped back for someone else's window only when it is in front, so that an
/// overlay being used keeps the mouse.
pub(super) fn window_may_take(hwnd: usize) -> bool {
    // SAFETY: a plain query.
    !STOOD_BACK.load(Ordering::Acquire)
        || unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } as usize == hwnd
}

/// Has the thread look at the owner now, not at its next second: the title's window just came to
/// the front or took the mouse for the look, so a menu or an overlay may just have closed.
pub(super) fn check_soon() {
    let window = WINDOW.load(Ordering::Acquire);
    if window != 0 {
        // SAFETY: a message without pointers; a window gone by now makes it fail, nothing more.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(window as *mut std::ffi::c_void, CHECK_NOW, 0, 0) };
    }
}

/// Whether the mouse's raw input goes to the thread now (the title's window gets none).
pub(super) fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Whether `CMAC_MOUSE_RAW_THREAD` asks for the thread (read once; never in tests). Unset: on
/// except on an AMD card, and on every card with `CMAC_MOUSE_PORT=1` (larp-more-better v0.8.1's
/// thread is on by default; lane inputa, 2026-12-22).
pub(super) fn wanted() -> bool {
    if cfg!(test) {
        return false;
    }
    static WANTED: OnceLock<bool> = OnceLock::new();
    *WANTED.get_or_init(|| {
        if crate::mousehook::port_on() && std::env::var_os("CMAC_MOUSE_RAW_THREAD").is_none() {
            tracing::info!("CMAC_MOUSE_RAW_THREAD: on (CMAC_MOUSE_PORT=1)");
            return true;
        }
        cmac_gpu::hwinfo::on_unless_amd("CMAC_MOUSE_RAW_THREAD")
    })
}

/// What became of the thread, for the black box (event 661): its state (1 the thread took the
/// mouse, 2 it failed, the title's window instead), the priority's code (2 HIGHEST, 1
/// ABOVE_NORMAL), µs from the spawn to its answer, and the failure's words.
static OUTCOME: OnceLock<(u64, u64, u64, Option<String>)> = OnceLock::new();

/// Event 661's payload words and note: [`OUTCOME`], or 4 (off by switch: the title's window) when
/// the thread was not asked for; `None` before the mouse was registered.
pub(super) fn report() -> Option<(u64, u64, u64, Option<String>)> {
    if !wanted() {
        return Some((4, 0, 0, None));
    }
    OUTCOME.get().cloned()
}

/// Starts the thread once, where `CMAC_MOUSE_RAW_THREAD` asks; whether it took the mouse's raw
/// input. Waits for its answer (at most half a second) at the first call only.
pub(super) fn ensure_started() -> bool {
    if !wanted() {
        return false;
    }
    static STARTED: OnceLock<bool> = OnceLock::new();
    *STARTED.get_or_init(start) && active()
}

/// The thread's priority: the highest with `CMAC_MOUSE_PORT=1` (larp-more-better v0.8.1's
/// `THREAD_PRIORITY_HIGHEST`), else above normal (vodka's); with the black box's code.
fn priority() -> (i32, u64) {
    use windows_sys::Win32::System::Threading::{THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_HIGHEST};
    if crate::mousehook::port_on() { (THREAD_PRIORITY_HIGHEST, 2) } else { (THREAD_PRIORITY_ABOVE_NORMAL, 1) }
}

unsafe extern "system" fn window_proc(hwnd: *mut std::ffi::c_void, msg: u32, wparam: usize, lparam: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{DefWindowProcW, WM_INPUT};
    if msg == WM_INPUT {
        super::raw_thread_input(lparam);
    }
    // SAFETY: every message goes on to the default procedure, which frees a `WM_INPUT`'s data.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Spawns the thread and waits for it to say whether it registered.
fn start() -> bool {
    let (tx, rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
    let spawned_at = std::time::Instant::now();
    let spawned = std::thread::Builder::new().name("cmac-raw-mouse".into()).spawn(move || run(&tx));
    let outcome = match spawned {
        Ok(_) => rx.recv_timeout(std::time::Duration::from_millis(500)).unwrap_or_else(|_| Err("no answer within 500 ms".into())),
        Err(e) => Err(format!("no thread: {e}")),
    };
    let start_us = spawned_at.elapsed().as_micros() as u64;
    let _ = OUTCOME.set(match &outcome {
        Ok(()) => (1, priority().1, start_us, None),
        Err(why) => (2, priority().1, start_us, Some(why.clone())),
    });
    match outcome {
        Ok(()) => {
            tracing::info!("mouse: raw input on its own thread (cmac-raw-mouse; CMAC_MOUSE_RAW_THREAD=0 turns it off)");
            true
        }
        Err(why) => {
            tracing::warn!(why, "mouse: no raw input thread; the title's window takes the mouse's raw input as before");
            false
        }
    }
}

/// The thread: a message-only window, the mouse's raw input to it, then its messages until the
/// process ends.
fn run(tx: &std::sync::mpsc::SyncSender<Result<(), String>>) {
    use windows_sys::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE, KillTimer, MSG, RegisterClassExW,
        SetTimer, WM_TIMER, WNDCLASSEXW,
    };
    // SAFETY: this thread's own priority; it only takes a few small messages, so above normal
    // keeps reports on time when the processor is busy (vodka's; the highest with the port,
    // larp-more-better's).
    unsafe { SetThreadPriority(GetCurrentThread(), priority().0) };
    let class_name: Vec<u16> = "CmacRawMouseInput\0".encode_utf16().collect();
    // SAFETY: a null name is this executable's module.
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: std::ptr::null_mut(),
    };
    // SAFETY: a filled class with a procedure of this module and a name that ends in a NUL.
    if unsafe { RegisterClassExW(&class) } == 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_CLASS_ALREADY_EXISTS as i32) {
            let _ = tx.send(Err(format!("RegisterClassExW: {err}")));
            return;
        }
    }
    // SAFETY: a hidden message-only window of that class, owned by this thread.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            std::ptr::null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        let _ = tx.send(Err(format!("CreateWindowExW (message-only): {}", std::io::Error::last_os_error())));
        return;
    }
    if !take_mouse(hwnd) {
        let _ = tx.send(Err(format!("RegisterRawInputDevices: {}", std::io::Error::last_os_error())));
        return;
    }
    ACTIVE.store(true, Ordering::Release);
    // Without the switch or the timer the mouse is never looked at again, as before 2026-12-22.
    // SAFETY: the timer posts WM_TIMER to this thread's own window.
    let watched = super::super::switches::mouse_reclaim() && unsafe { SetTimer(hwnd, OWNER_TIMER, OWNER_CHECK_MS, None) } != 0;
    if watched {
        WINDOW.store(hwnd as usize, Ordering::Release);
    }
    let _ = tx.send(Ok(()));
    let mut state = ReclaimState::default();
    // SAFETY: a zeroed message for the loop to fill.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    // SAFETY: this thread's own window's messages, one at a time.
    while unsafe { GetMessageW(&mut msg, hwnd, 0, 0) } > 0 {
        let look = watched && (msg.message == CHECK_NOW || (msg.message == WM_TIMER && msg.wParam == OWNER_TIMER));
        if look {
            if !check_owner(hwnd, &mut state, msg.message == CHECK_NOW) {
                break;
            }
            continue;
        }
        // SAFETY: a message just taken from this thread's queue.
        unsafe { DispatchMessageW(&msg) };
    }
    WINDOW.store(0, Ordering::Release);
    stand_back();
    // SAFETY: this thread's own timer and window. Whoever has the mouse now keeps it, and the
    // title's window asks for it at its next message.
    unsafe {
        KillTimer(hwnd, OWNER_TIMER);
        DestroyWindow(hwnd);
    }
}

/// The mouse (generic desktop page, usage 2), its reports to `hwnd` whichever window has the focus;
/// [`super::raw_thread_input`] takes them only while the title's window has the mouse captured and
/// the focus.
fn take_mouse(hwnd: *mut std::ffi::c_void) -> bool {
    use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_INPUTSINK, RegisterRawInputDevices};
    let device = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
    // SAFETY: one device entry for a window of this process.
    unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 }
}

/// Leaves the mouse to the title's window: no window is noted as having it, so the title's asks for
/// it at its next message ([`super::handle_window_message`]). In this order: a message handled
/// between the two still finds its window noted, not one it need not register.
fn stand_back() {
    STOOD_BACK.store(true, Ordering::Release);
    ACTIVE.store(false, Ordering::Release);
    *super::RAW_INPUT_HWND.lock().unwrap_or_else(|e| e.into_inner()) = 0;
}

/// One look at who has the mouse; `false` ends the thread. `soon`: asked for by [`check_soon`].
fn check_owner(ours: *mut std::ffi::c_void, state: &mut ReclaimState, soon: bool) -> bool {
    let game_window = super::MOUSE_WINDOW.load(Ordering::Acquire);
    // SAFETY: a plain query.
    let foreground = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } as usize;
    check_owner_for(ours, game_window, game_window != 0 && foreground == game_window, state, soon)
}

/// [`check_owner`] with the title's window and whether it is in front given (the tests').
fn check_owner_for(
    ours: *mut std::ffi::c_void,
    game_window: usize,
    game_focused: bool,
    state: &mut ReclaimState,
    soon: bool,
) -> bool {
    let Some(devices) = registered_raw_devices() else {
        return true;
    };
    let owner = mouse_owner(&devices, ours as usize);
    // A look asked for follows the player's own doing (a click, Alt+Tab, a menu closed): it neither
    // counts towards the fight's end nor as a quiet second.
    if soon && owner == MouseOwner::Ours {
        return true;
    }
    let streak = if soon { std::mem::take(&mut state.streak) } else { 0 };
    let parked = state.parked_foreign;
    let action = state.step(owner, game_window, game_focused, window_alive);
    if soon {
        state.streak = streak;
    }
    match action {
        OwnerAction::Keep => {
            STOOD_BACK.store(false, Ordering::Release);
            ACTIVE.store(true, Ordering::Release);
            true
        }
        OwnerAction::Wait => {
            // Once, so that the title's window is not made to ask again every second.
            if ACTIVE.load(Ordering::Acquire) {
                stand_back();
            }
            if state.parked_foreign != parked
                && let Some(hwnd) = state.parked_foreign
            {
                tracing::info!(
                    window = format_args!("{hwnd:#x}"),
                    class = %window_class(hwnd),
                    "mouse: another component took the raw mouse input; the raw input thread waits until it lets go (CMAC_MOUSE_RECLAIM)"
                );
            }
            true
        }
        OwnerAction::Reclaim => {
            // Under the lock the title's window registers itself under, so the two cannot cross.
            let guard = super::RAW_INPUT_HWND.lock().unwrap_or_else(|e| e.into_inner());
            if !take_mouse(ours) {
                tracing::warn!(
                    error = %std::io::Error::last_os_error(),
                    "mouse: the raw mouse input could not be taken back; the title's window keeps it"
                );
                return false;
            }
            STOOD_BACK.store(false, Ordering::Release);
            ACTIVE.store(true, Ordering::Release);
            drop(guard);
            tracing::info!(
                from = ?owner,
                attempt = state.streak,
                "mouse: raw mouse input taken back by its own thread after another component had it (CMAC_MOUSE_RECLAIM)"
            );
            true
        }
        OwnerAction::Yield => {
            tracing::warn!(
                to = ?owner,
                title_window = format_args!("{game_window:#x}"),
                reclaims = state.streak,
                "mouse: raw mouse input left to the title's window for good; the raw input thread ends"
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::raw_owner::tests::{message_window, register_mouse};
    use super::*;
    use windows_sys::Win32::UI::Input::{RIDEV_INPUTSINK, RIDEV_REMOVE};
    use windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow;

    fn owner_seen_from(window: *mut std::ffi::c_void) -> MouseOwner {
        mouse_owner(&registered_raw_devices().unwrap(), window as usize)
    }

    /// The statics as they were before the test.
    struct Restore {
        noted: usize,
        game: usize,
    }

    impl Restore {
        fn new() -> Self {
            Self { noted: super::super::raw_input_hwnd(), game: super::super::MOUSE_WINDOW.load(Ordering::Acquire) }
        }
    }

    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.store(false, Ordering::Release);
            STOOD_BACK.store(false, Ordering::Release);
            *super::super::RAW_INPUT_HWND.lock().unwrap_or_else(|e| e.into_inner()) = self.noted;
            super::super::MOUSE_WINDOW.store(self.game, Ordering::Release);
        }
    }

    /// vodka's `live_raw_mouse_reclaim_recovers_game_window_and_ephemeral_foreign_window`: waits
    /// while the game is behind, takes a redirect to the game's window back in front, leaves a live
    /// foreign window the mouse, and takes it back once `DestroyWindow` closed that window.
    #[test]
    fn live_raw_mouse_reclaim_recovers_game_window_and_ephemeral_foreign_window() {
        let _guard = super::super::test_lock();
        let _restore = Restore::new();
        let (ours, game, ephemeral) = (message_window(), message_window(), message_window());
        let mut state = ReclaimState::default();
        let noted = || super::super::raw_input_hwnd();

        assert!(register_mouse(ours, RIDEV_INPUTSINK));
        ACTIVE.store(true, Ordering::Release);
        *super::super::RAW_INPUT_HWND.lock().unwrap() = game as usize;

        // 1. Redirected onto the game window: wait while it is behind, reclaim once in front.
        assert!(register_mouse(game, 0));
        assert!(check_owner_for(ours, game as usize, false, &mut state, false));
        assert!(!active());
        assert_eq!(noted(), 0, "the title's window has to ask for the mouse itself now");
        assert_eq!(owner_seen_from(ours), MouseOwner::Other(game as usize));
        // Behind another window the title's window leaves the mouse where it is.
        assert!(!window_may_take(game as usize));

        assert!(check_owner_for(ours, game as usize, true, &mut state, false));
        assert!(active());
        assert_eq!(owner_seen_from(ours), MouseOwner::Ours);
        assert!(window_may_take(game as usize));

        // 2. A live foreign window takes the raw mouse: step back without stealing.
        assert!(register_mouse(ephemeral, RIDEV_INPUTSINK));
        assert!(check_owner_for(ours, game as usize, true, &mut state, false));
        assert!(!active());
        assert_eq!(owner_seen_from(ephemeral), MouseOwner::Ours);

        // Also when the game window registered itself meanwhile and the foreign window lives.
        assert!(register_mouse(game, 0));
        assert!(check_owner_for(ours, game as usize, true, &mut state, false));
        assert!(!active());
        assert_eq!(owner_seen_from(ours), MouseOwner::Other(game as usize));

        // 3. The foreign window is gone: back to ours with the game in front.
        // SAFETY: `ephemeral` was made above on this thread.
        unsafe { DestroyWindow(ephemeral) };
        assert!(check_owner_for(ours, game as usize, true, &mut state, false));
        assert!(active());
        assert_eq!(owner_seen_from(ours), MouseOwner::Ours);

        // 4. An overlay opened and closed between two looks left the mouse with nobody. The look
        // asked for when the game came to the front takes it back without counting.
        let streak = state.streak;
        assert!(register_mouse(std::ptr::null_mut(), RIDEV_REMOVE));
        assert_eq!(owner_seen_from(ours), MouseOwner::Unregistered);
        assert!(check_owner_for(ours, game as usize, true, &mut state, true));
        assert!(active());
        assert_eq!(owner_seen_from(ours), MouseOwner::Ours);
        assert_eq!(state.streak, streak);

        assert!(register_mouse(std::ptr::null_mut(), RIDEV_REMOVE));
        // SAFETY: the remaining windows were made above on this thread.
        unsafe {
            DestroyWindow(ours);
            DestroyWindow(game);
        }
    }

    /// End to end, vodka's `raw_thread_hands_over_when_another_component_takes_the_mouse`: the real
    /// thread sees a later registration of the mouse, steps back so that the title's window can take
    /// over, and does not steal the mouse. Without a title window it then ends.
    #[test]
    fn raw_thread_hands_over_when_another_component_takes_the_mouse() {
        use std::time::{Duration, Instant};
        if !super::super::super::switches::mouse_reclaim() {
            return;
        }
        let _guard = super::super::test_lock();
        let _restore = Restore::new();
        let game = message_window();
        super::super::MOUSE_WINDOW.store(game as usize, Ordering::Release);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || run(&tx));
        rx.recv_timeout(Duration::from_secs(5)).expect("no answer").expect("the thread did not start");
        assert!(active());

        let theirs = message_window();
        assert!(register_mouse(theirs, RIDEV_INPUTSINK));
        let deadline = Instant::now() + Duration::from_secs(5);
        while active() {
            assert!(Instant::now() < deadline, "the thread still counts as having the mouse");
            std::thread::sleep(Duration::from_millis(20));
        }
        // It did not take the mouse back, asked or not.
        check_soon();
        std::thread::sleep(Duration::from_millis(1300));
        assert_eq!(owner_seen_from(theirs), MouseOwner::Ours);
        assert!(!active());

        super::super::MOUSE_WINDOW.store(0, Ordering::Release);
        check_soon();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !thread.is_finished() {
            assert!(Instant::now() < deadline, "the thread did not end");
            std::thread::sleep(Duration::from_millis(20));
        }
        thread.join().unwrap();
        assert_eq!(WINDOW.load(Ordering::Acquire), 0);
        assert_eq!(owner_seen_from(theirs), MouseOwner::Ours);
        assert!(register_mouse(std::ptr::null_mut(), RIDEV_REMOVE));
        // SAFETY: the windows made above, on this thread.
        unsafe {
            DestroyWindow(theirs);
            DestroyWindow(game);
        }
    }
}
