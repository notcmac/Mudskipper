//! The title's window made borderless over its screen, or put back, while
//! the title runs: F1 Game settings, Display: Borderless window, or
//! Alt+Enter (from larp's `alt_enter`/`switch_borderless`, cnf-amd
//! 2026.12.05-amd-4.2, GPL-3.0-or-later). `MUD_BORDERLESS=1` makes it so
//! from the start (`mudskipper_hle::modules::lifecycle`), as before.
//!
//! The window is changed on its own thread (the title's): the menu posts it
//! a message of ours, and Alt+Enter is one of its messages. The swap chain
//! is not touched here: the present reads the switch at every frame
//! ([`crate::live::BORDERLESS`]) and makes its buffers the window's size
//! with the picture at its own size in the middle and black around it where
//! it fits, or the picture's size stretched to the window (`host.rs`
//! `pillarbox`), as with the switch at the start. Put back, the window is
//! as it was before (its frame, place and size), or, if it started
//! borderless, a framed window of the picture's proportions in the screen's
//! work area.

use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The title's picture window (`mudskipper_hle` lifecycle); 0 before it.
static PICTURE_WINDOW: AtomicIsize = AtomicIsize::new(0);

/// The title made its picture window `hwnd`.
pub fn picture_window(hwnd: isize) {
    PICTURE_WINDOW.store(hwnd, Relaxed);
}

/// The desktop's scale taken off `hwnd`'s pixels: 96 over the window's DPI.
/// 1 in a process not aware of the scale (Windows gives it 96 and scales
/// its windows itself: the default), 2/3 at 150% with `MUD_DPI_AWARE=1`
/// (`mudskipper_hle::runtime::dpi_aware_if_asked`). Sizes and moves in
/// these units are what they were without the switch: the picture is
/// placed in the window, and the mouse turns the view, as before.
pub fn unscale(hwnd: isize) -> f32 {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDpiForWindow(hwnd: HWND) -> u32;
    }
    // SAFETY: a plain query; 0 for a window that is not (any more).
    let dpi = unsafe { GetDpiForWindow(hwnd as HWND) };
    if dpi > 96 { 96.0 / dpi as f32 } else { 1.0 }
}

/// `size` in `hwnd`'s pixels, in the units [`unscale`] gives.
pub(crate) fn unscaled(size: (u32, u32), hwnd: isize) -> (u32, u32) {
    let scale = unscale(hwnd);
    if scale >= 1.0 {
        return size;
    }
    ((size.0 as f32 * scale).round() as u32, (size.1 as f32 * scale).round() as u32)
}

/// Our message to the window: make it as the switch says.
fn switch_message() -> u32 {
    static MESSAGE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: a constant name.
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(windows_sys::w!("mudskipper.borderless")) })
}

/// The menu changed the switch: the window is told, on its thread.
pub(crate) fn borderless_changed() {
    let hwnd = PICTURE_WINDOW.load(Relaxed);
    if hwnd != 0 {
        // SAFETY: a window of this process; the message is ours.
        unsafe { PostMessageW(hwnd as HWND, switch_message(), 0, 0) };
    }
}

/// For the window procedure (the title's window, on its thread), before
/// the title sees `msg`: `Some` with the answer if the title is not to see
/// it: our message, or Alt+Enter, which turns the switch over.
pub fn message(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> Option<isize> {
    if hwnd == 0 || hwnd != PICTURE_WINDOW.load(Relaxed) {
        return None;
    }
    if msg == switch_message() {
        make(hwnd as HWND, crate::live::BORDERLESS.get());
        return Some(0);
    }
    // Alt held: bit 29 of the key's flags; a repeat: bit 30.
    const ALT: isize = 1 << 29;
    const REPEAT: isize = 1 << 30;
    let enter = match msg {
        WM_SYSKEYDOWN => wparam == usize::from(VK_RETURN_CODE),
        // The character the key makes (the default procedure would beep).
        WM_SYSCHAR => wparam == usize::from(b'\r'),
        _ => false,
    };
    if !enter || lparam & ALT == 0 || !alt_enter() {
        return None;
    }
    if msg == WM_SYSKEYDOWN && lparam & REPEAT == 0 {
        let on = !crate::live::BORDERLESS.get();
        crate::live::BORDERLESS.store(on);
        tracing::info!("Alt+Enter: MUD_BORDERLESS = {}", u8::from(on));
        make(hwnd as HWND, on);
    }
    Some(0)
}

/// `VK_RETURN`.
const VK_RETURN_CODE: u8 = 0x0D;

/// Whether Alt+Enter turns borderless over (`MUD_ALT_ENTER=1`; off by
/// default: the title gets the key as before).
fn alt_enter() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_ALT_ENTER").is_some_and(|v| v == "1"))
}

/// How the window was before it was made borderless.
struct Windowed {
    hwnd: isize,
    style: isize,
    ex_style: isize,
    placement: WINDOWPLACEMENT,
}

// SAFETY: a window's handle as a number and plain values.
unsafe impl Send for Windowed {}

static WINDOWED: Mutex<Option<Windowed>> = Mutex::new(None);

/// The window edges a borderless window has none of.
const EDGES: u32 = WS_EX_DLGMODALFRAME | WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE | WS_EX_STATICEDGE;

/// Makes `hwnd` borderless over the monitor it is on (`on`), or framed
/// again. On the window's thread; nothing if it is so already.
fn make(hwnd: HWND, on: bool) {
    // SAFETY: a window of this process, on its own thread; plain calls on it.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let borderless = style & WS_POPUP as isize != 0 && style & WS_CAPTION as isize == 0;
        let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..std::mem::zeroed() };
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut monitor) == 0 {
            tracing::warn!("borderless: the window's monitor is not known; the window stays as it is");
            return;
        }
        let flags = SWP_NOOWNERZORDER | SWP_FRAMECHANGED | SWP_SHOWWINDOW;
        if on {
            if borderless {
                return;
            }
            let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..std::mem::zeroed() };
            if GetWindowPlacement(hwnd, &mut placement) == 0 {
                tracing::warn!("borderless: the window's place is not known; the window stays as it is");
                return;
            }
            *WINDOWED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Windowed { hwnd: hwnd as isize, style, ex_style, placement });
            let kept = style & (WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS) as isize;
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX) as isize | kept);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style & !(EDGES as isize));
            let m = monitor.rcMonitor;
            SetWindowPos(hwnd, HWND_TOP, m.left, m.top, m.right - m.left, m.bottom - m.top, flags);
            tracing::info!(width = m.right - m.left, height = m.bottom - m.top, "borderless: the window covers its monitor, without a frame");
            return;
        }
        if !borderless {
            return;
        }
        let was = WINDOWED.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(was) = was.filter(|w| w.hwnd == hwnd as isize) {
            SetWindowLongPtrW(hwnd, GWL_STYLE, was.style);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, was.ex_style);
            SetWindowPlacement(hwnd, &was.placement);
            SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | flags);
            tracing::info!("borderless: the window is framed again, as it was");
            return;
        }
        // Borderless from the start: a framed window of 16:9 (the picture's
        // proportions) in the monitor's work area, in the middle.
        let kept = style & (WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS) as isize;
        let framed = WS_OVERLAPPEDWINDOW as isize | kept;
        SetWindowLongPtrW(hwnd, GWL_STYLE, framed);
        let mut frame = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        AdjustWindowRectEx(&mut frame, framed as u32, 0, ex_style as u32);
        let area = monitor.rcWork;
        let room = (
            (area.right - area.left) - (frame.right - frame.left),
            (area.bottom - area.top) - (frame.bottom - frame.top),
        );
        let (w, h) = fit_16_9(room);
        let (outer_w, outer_h) = (w + frame.right - frame.left, h + frame.bottom - frame.top);
        let left = area.left + ((area.right - area.left) - outer_w) / 2;
        let top = area.top + ((area.bottom - area.top) - outer_h) / 2;
        SetWindowPos(hwnd, HWND_TOP, left, top, outer_w, outer_h, flags);
        tracing::info!(width = w, height = h, "borderless: the window is framed, in the screen's work area");
    }
}

/// The largest 16:9 client area within `room`.
fn fit_16_9((w, h): (i32, i32)) -> (i32, i32) {
    let (w, h) = (w.max(16), h.max(9));
    if w * 9 <= h * 16 { (w, w * 9 / 16) } else { (h * 16 / 9, h) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_framed_window_keeps_the_pictures_proportions() {
        assert_eq!(super::fit_16_9((5120, 2100)), (3733, 2100));
        assert_eq!(super::fit_16_9((2560, 1400)), (2488, 1400));
        assert_eq!(super::fit_16_9((1900, 1400)), (1900, 1068));
    }
}
