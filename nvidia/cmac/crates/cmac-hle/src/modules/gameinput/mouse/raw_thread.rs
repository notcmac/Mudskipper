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

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// The thread's window has the mouse's raw input.
static ACTIVE: AtomicBool = AtomicBool::new(false);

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
    use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_INPUTSINK, RegisterRawInputDevices};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG, RegisterClassExW, WNDCLASSEXW,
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
    // The mouse (generic desktop page, usage 2), its reports to this window whichever window has
    // the focus; [`super::raw_thread_input`] takes them only while the title's window has the
    // mouse captured and the focus.
    let device = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
    // SAFETY: one device entry for a window of this thread.
    if unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) } == 0 {
        let _ = tx.send(Err(format!("RegisterRawInputDevices: {}", std::io::Error::last_os_error())));
        return;
    }
    ACTIVE.store(true, Ordering::Release);
    let _ = tx.send(Ok(()));
    // SAFETY: a zeroed message for the loop to fill.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    // SAFETY: this thread's own window's messages, one at a time.
    while unsafe { GetMessageW(&mut msg, hwnd, 0, 0) } > 0 {
        // SAFETY: a message just taken from this thread's queue.
        unsafe { DispatchMessageW(&msg) };
    }
    ACTIVE.store(false, Ordering::Release);
}
