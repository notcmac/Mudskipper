//! A title bar that follows the Windows dark/light theme, on the title's
//! top-level windows. From larp (larp-github deb2a0d, `modules/theme.rs`,
//! ported there from Darner; GPL-3.0-or-later).
//!
//! `MUD_DARK_TITLE`: unset or `auto` follows the system's app theme (a
//! light system keeps the light bar, as before), `1` is always dark, `0`
//! leaves the window alone.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Auto,
    Dark,
    Off,
}

impl Mode {
    fn parse(text: Option<&str>) -> Mode {
        match text.map(str::trim) {
            Some("1") => Mode::Dark,
            Some("0") => Mode::Off,
            _ => Mode::Auto,
        }
    }
}

/// Whether the bar is to be dark (`None`: leave it).
fn wants_dark(mode: Mode, apps_use_light_theme: Option<u32>) -> Option<bool> {
    match mode {
        Mode::Off => None,
        Mode::Dark => Some(true),
        Mode::Auto => Some(apps_use_light_theme == Some(0)),
    }
}

#[cfg(windows)]
pub(crate) use imp::{apply, apply_for_setting};

#[cfg(windows)]
mod imp {
    use super::*;
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;
    use windows_sys::core::w;

    fn apps_use_light_theme() -> Option<u32> {
        let mut value = 0u32;
        let mut size = 4u32;
        // SAFETY: a DWORD value read into a DWORD of ours.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                std::ptr::addr_of_mut!(value).cast(),
                &mut size,
            )
        };
        (status == 0).then_some(value)
    }

    /// Gives the top-level window `hwnd` the bar the switch asks for.
    pub(crate) fn apply(hwnd: HWND) {
        if hwnd.is_null() {
            return;
        }
        // SAFETY: a window of this process; a plain query.
        if unsafe { wm::GetWindowLongPtrW(hwnd, wm::GWL_STYLE) } as u32 & wm::WS_CHILD != 0 {
            return;
        }
        let setting = std::env::var("MUD_DARK_TITLE").ok();
        let Some(dark) = wants_dark(Mode::parse(setting.as_deref()), apps_use_light_theme()) else {
            return;
        };
        let value = i32::from(dark);
        // SAFETY: a window of this process and an i32 of ours; 19 is the
        // attribute's number before Windows 10 20H1.
        let ok = unsafe {
            let set = |attribute: u32| DwmSetWindowAttribute(hwnd, attribute, std::ptr::addr_of!(value).cast(), 4) >= 0;
            set(DWMWA_USE_IMMERSIVE_DARK_MODE as u32) || set(19)
        };
        if !ok {
            return;
        }
        // SAFETY: as above; the frame drawn again, nothing else changed.
        unsafe {
            wm::SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                wm::SWP_FRAMECHANGED | wm::SWP_NOMOVE | wm::SWP_NOSIZE | wm::SWP_NOZORDER | wm::SWP_NOACTIVATE,
            );
        }
        tracing::debug!(dark, "title bar theme applied");
    }

    /// `WM_SETTINGCHANGE`: the theme changed ("ImmersiveColorSet"), the bar
    /// follows.
    pub(crate) fn apply_for_setting(hwnd: HWND, lparam: LPARAM) {
        if lparam == 0 {
            return;
        }
        let ptr = lparam as *const u16;
        let mut len = 0usize;
        // SAFETY: the message's text, a null-ended UTF-16 string; read to
        // its end or 64 characters.
        unsafe {
            while len < 64 && *ptr.add(len) != 0 {
                len += 1;
            }
            let text = std::slice::from_raw_parts(ptr, len);
            if text.iter().copied().eq("ImmersiveColorSet".encode_utf16()) {
                apply(hwnd);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_and_the_system_theme_decide() {
        assert_eq!(wants_dark(Mode::parse(None), Some(0)), Some(true));
        assert_eq!(wants_dark(Mode::parse(Some("auto")), Some(1)), Some(false));
        assert_eq!(wants_dark(Mode::parse(None), None), Some(false));
        assert_eq!(wants_dark(Mode::parse(Some("1")), Some(1)), Some(true));
        assert_eq!(wants_dark(Mode::parse(Some(" 0 ")), Some(0)), None);
    }
}
