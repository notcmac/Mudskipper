//! Presents not held to the screen's refresh (on by default since
//! 2026-12-11, the user's word: "we have a monitor hz refresh rate cap so we
//! should turn that off if we want to be able to see the max fps";
//! `MUD_PRESENT_CAP=1` puts the cap back).
//!
//! With the window covering the screen, Windows can scan our buffers out
//! directly (independent flip, or a hardware plane that scales them). A
//! present then waits for the screen's next refresh unless tearing is
//! allowed, so the frames shown a second stop at the refresh rate. With
//! frame generation that halves the game: an in-between frame and a real
//! one per game frame, 60 presents a second on a 60 Hz screen, 30 real
//! frames. Measured on 2026-12-11 (L3, L4: the desktop at 1920×1080, 59 Hz,
//! 30.0 fps and 30 ms more latency, against about 50 fps on the 2560×1440
//! desktop the runs before had).
//!
//! So, where DXGI allows tearing (`CheckFeatureSupport`,
//! `DXGI_FEATURE_PRESENT_ALLOW_TEARING`): the swap chain (ours, or FFX's
//! frame generation one, made from the same description) is made with
//! `DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING`, its buffers made again with it, and
//! every present of ours (the game's frames, our pacer's in-between ones)
//! asks for `DXGI_PRESENT_ALLOW_TEARING`: shown at once, never held to the
//! refresh. Composed by the desktop (the window not covering the screen
//! with buffers of its size), a present of a flip-discard swap chain with
//! sync interval 0 does not wait for the refresh either: the desktop shows
//! the newest. Three buffers instead of two, so a present never waits for a
//! buffer the screen still shows. The swap chain is never made exclusive
//! fullscreen (where the tearing flag is refused).
//!
//! At the start, and when the buffers are made again, a line says whether
//! tearing is allowed, whether the window can be scanned out directly or is
//! composed, and the screen's size and refresh.

use std::sync::OnceLock;

use windows::Win32::Foundation::HWND;
use windows::core::BOOL;
use windows::Win32::Graphics::Dxgi::{
    DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_PRESENT, DXGI_PRESENT_ALLOW_TEARING, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING, IDXGIFactory2, IDXGIFactory5,
};
use windows::core::Interface;

/// `MUD_PRESENT_CAP=1`: presents held to the screen's refresh as before
/// (two buffers, no tearing).
pub(crate) fn capped() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_PRESENT_CAP"))
}

/// Whether DXGI allows tearing here (asked once, of the factory the swap
/// chain is made by; false until then).
static TEARING: OnceLock<bool> = OnceLock::new();

/// Asks `factory` whether tearing is allowed (once).
pub(crate) fn ask(factory: &IDXGIFactory2) -> bool {
    *TEARING.get_or_init(|| {
        let Ok(factory) = factory.cast::<IDXGIFactory5>() else {
            return false;
        };
        let mut allowed = BOOL(0);
        // SAFETY: a plain query of our factory into a BOOL of ours.
        let asked = unsafe {
            factory.CheckFeatureSupport(
                DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                (&raw mut allowed).cast(),
                size_of::<BOOL>() as u32,
            )
        };
        asked.is_ok() && allowed.as_bool()
    })
}

/// Whether the presents tear (allowed, not capped, and not refused).
pub(crate) fn tearing() -> bool {
    !capped() && !REFUSED.load(std::sync::atomic::Ordering::Relaxed) && TEARING.get().copied().unwrap_or(false)
}

/// A present with tearing was refused (`DXGI_ERROR_INVALID_CALL`): the
/// rest of the run presents without it.
static REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The swap chain refused a present with tearing: presents go on without
/// it (said once).
pub(crate) fn refused() {
    if !REFUSED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        tracing::warn!(
            "the swap chain refused a present with tearing (DXGI_PRESENT_ALLOW_TEARING): presents go on without it, held to              the screen's refresh where it is scanned out directly"
        );
    }
}

/// The swap chain's buffers: three, or two capped.
pub(crate) fn buffers() -> u32 {
    if capped() { 2 } else { 3 }
}

/// The swap chain's flags: tearing's where it is on, and
/// `crate::lowlag`'s waitable object's with `MUD_FRAME_LATENCY`.
pub(crate) fn swap_chain_flags() -> DXGI_SWAP_CHAIN_FLAG {
    let tearing = if tearing() { DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 } else { 0 };
    DXGI_SWAP_CHAIN_FLAG(tearing | crate::lowlag::swap_chain_flags().0)
}

/// A present's flags: tearing allowed where it is on.
pub(crate) fn present_flags() -> DXGI_PRESENT {
    if tearing() { DXGI_PRESENT_ALLOW_TEARING } else { DXGI_PRESENT(0) }
}

/// How the window's picture reaches the screen, as far as the sizes tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    /// The window covers the screen with buffers of its size: Windows can
    /// scan them out directly (independent flip).
    Direct,
    /// Anything else: the desktop composes the window.
    Composed,
}

/// The way for a window at `window` (left, top, width, height) with buffers
/// of `buffers`, on a screen of `screen`.
pub(crate) fn way(window: (i32, i32, u32, u32), buffers: (u32, u32), screen: (u32, u32)) -> Way {
    if (window.0, window.1) == (0, 0) && (window.2, window.3) == screen && buffers == screen {
        Way::Direct
    } else {
        Way::Composed
    }
}

/// The primary screen's size and refresh (Hz), if Windows tells them.
fn screen() -> Option<(u32, u32, u32)> {
    use windows_sys::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    // SAFETY: a zeroed DEVMODEW is a valid one to fill.
    let mut mode: DEVMODEW = unsafe { std::mem::zeroed() };
    mode.dmSize = size_of::<DEVMODEW>() as u16;
    // SAFETY: the primary screen's current mode into a mode of ours.
    let ok = unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut mode) };
    (ok != 0).then_some((mode.dmPelsWidth, mode.dmPelsHeight, mode.dmDisplayFrequency))
}

/// The window's place and size on the screen (its client area).
fn window_rect(hwnd: HWND) -> Option<(i32, i32, u32, u32)> {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let mut rect = RECT::default();
    let mut corner = POINT::default();
    // SAFETY: plain queries of a window of this process.
    unsafe {
        GetClientRect(hwnd, &mut rect).ok()?;
        ClientToScreen(hwnd, &mut corner).ok().ok()?;
    }
    Some((corner.x, corner.y, (rect.right - rect.left).max(0) as u32, (rect.bottom - rect.top).max(0) as u32))
}

/// The line at the start and when the buffers are made again (of `size`):
/// tearing, the way the picture reaches the screen, the screen.
pub(crate) fn say(hwnd: HWND, size: (u32, u32)) {
    let allowed = TEARING.get().copied().unwrap_or(false);
    let screen = screen();
    let window = window_rect(hwnd);
    let way = match (window, screen) {
        (Some(w), Some((sw, sh, _))) => match way(w, size, (sw, sh)) {
            Way::Direct => "the window covers the screen with buffers of its size: Windows may scan them out directly (independent flip)".to_owned(),
            Way::Composed => format!(
                "composed by the desktop (the window {}x{} at {},{}, buffers {}x{})",
                w.2, w.3, w.0, w.1, size.0, size.1
            ),
        },
        _ => "not known".to_owned(),
    };
    let screen = screen.map_or_else(|| "not known".to_owned(), |(w, h, hz)| format!("{w}x{h} at {hz} Hz"));
    if capped() {
        tracing::info!(
            "presents held to the screen's refresh (MUD_PRESENT_CAP=1): {} buffers, no tearing (DXGI allows it: {allowed}); \
             the picture: {way}; the screen {screen}",
            buffers(),
        );
    } else {
        tracing::info!(
            "presents not held to the screen's refresh (MUD_PRESENT_CAP=1 holds them): {} buffers, tearing {}; the picture: \
             {way}; the screen {screen}",
            buffers(),
            if allowed { "allowed (DXGI_PRESENT_ALLOW_TEARING)" } else { "not allowed by DXGI here: presents composed by the desktop are not held, ones scanned out directly still are" },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_window_covering_the_screen_with_its_buffers_goes_direct() {
        assert_eq!(way((0, 0, 1920, 1080), (1920, 1080), (1920, 1080)), Way::Direct);
        // The 2560x1440 window and buffers on a 1920x1080 screen.
        assert_eq!(way((0, 0, 2560, 1440), (2560, 1440), (1920, 1080)), Way::Composed);
        assert_eq!(way((8, 30, 1920, 1080), (1920, 1080), (1920, 1080)), Way::Composed);
        assert_eq!(way((0, 0, 1920, 1080), (2560, 1440), (1920, 1080)), Way::Composed);
    }

    #[test]
    fn capped_or_not_the_flags_follow_tearing() {
        // Nothing asked yet (or not allowed): no tearing flags.
        if TEARING.get().is_none() {
            assert_eq!(present_flags(), DXGI_PRESENT(0));
            assert_eq!(swap_chain_flags().0 & DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0, 0);
        }
        assert!(buffers() >= 2);
    }
}
