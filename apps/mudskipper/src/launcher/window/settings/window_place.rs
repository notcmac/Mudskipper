//! 2026-12-18, the launcher revamp (vodka 0.7.7's "Remember window size and
//! position" and "Desktop shortcut", launcher/src/pages/settings-launcher-rows.ts;
//! skuza-oss/vodka, GPL-3.0-or-later). Settings > Launcher: the window comes
//! back where it was and maximised where it was (its size is the layout's
//! own, so its place and whether it fills the screen are what is kept), and
//! a shortcut to the launcher on the desktop.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, IsZoomed, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, WINDOWPLACEMENT};

/// Whether the window's place is kept (the file `remember-window` in the
/// launcher's folder, as `minimise-on-play` is kept).
static REMEMBER: AtomicBool = AtomicBool::new(false);
const SWITCH_FILE: &str = "remember-window";
const PLACE_FILE: &str = "launcher-window.txt";

pub(in super::super) fn remembered() -> bool {
    REMEMBER.load(Ordering::Acquire)
}

/// Read again from the launcher's folder (`profiles::refresh`).
pub(in super::super) fn refresh() {
    if let Ok(home) = super::super::home() {
        REMEMBER.store(home.join(SWITCH_FILE).is_file(), Ordering::Release);
    }
}

/// Turned on or off; off forgets the place kept.
pub(in super::super) fn set_remember(on: bool) -> Result<()> {
    let home = super::super::home()?;
    let path = home.join(SWITCH_FILE);
    if on {
        std::fs::create_dir_all(&home)?;
        std::fs::write(path, b"1")?;
    } else {
        for file in [path, home.join(PLACE_FILE)] {
            if file.is_file() {
                std::fs::remove_file(file)?;
            }
        }
    }
    REMEMBER.store(on, Ordering::Release);
    Ok(())
}

/// The window's place and whether it was maximised, as the file keeps them.
fn parse(text: &str) -> Option<(i32, i32, bool)> {
    let get = |key: &str| text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().to_owned()));
    Some((get("x")?.parse().ok()?, get("y")?.parse().ok()?, get("maximised").is_some_and(|v| v == "1")))
}

/// As the launcher closes (`WM_DESTROY`): where it stood, when kept.
pub(in super::super) fn keep(window: HWND) {
    if !remembered() {
        return;
    }
    let mut place = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    // SAFETY: our window, still there while it is destroyed; a filled description.
    let (got, zoomed) = unsafe { (GetWindowPlacement(window, &mut place) != 0, IsZoomed(window) != 0) };
    let Ok(home) = super::super::home() else { return };
    if got {
        let r = place.rcNormalPosition;
        let _ = std::fs::write(home.join(PLACE_FILE), format!("x={}\ny={}\nmaximised={}\n", r.left, r.top, u8::from(zoomed || super::super::full())));
    }
}

/// As the launcher opens: back where it was, where that is still on a
/// screen, and maximised if it was.
pub(in super::super) fn restore(window: HWND) {
    refresh();
    if !remembered() {
        return;
    }
    let Some((x, y, maximised)) = super::super::home().ok().and_then(|h| std::fs::read_to_string(h.join(PLACE_FILE)).ok()).and_then(|t| parse(&t)) else { return };
    // SAFETY: a point on the desktop; our window.
    unsafe {
        if !MonitorFromPoint(POINT { x: x + 60, y: y + 20 }, MONITOR_DEFAULTTONULL).is_null() {
            SetWindowPos(window, std::ptr::null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
    if maximised {
        super::super::toggle_maximise(window);
    }
}

/// Puts a shortcut to this launcher on the desktop (`Mudskipper.lnk`):
/// where it was made.
pub(in super::super) fn shortcut() -> Result<PathBuf> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface};
    let exe = std::env::current_exe().context("the launcher's own place")?;
    let desktop = desktop().context("the desktop's folder")?;
    let file = desktop.join("Mudskipper.lnk");
    // SAFETY: COM for this thread around the call, balanced; the link and
    // its file interface are released when dropped.
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let made = (|| -> windows::core::Result<()> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(exe.as_os_str()))?;
            if let Some(dir) = exe.parent() {
                link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
            }
            link.SetDescription(&HSTRING::from("Mudskipper"))?;
            link.cast::<IPersistFile>()?.Save(&HSTRING::from(file.as_os_str()), true)
        })();
        if com.is_ok() {
            CoUninitialize();
        }
        made.context("the shortcut could not be made")?;
    }
    Ok(file)
}

/// The desktop's folder (it may be moved, to OneDrive say).
fn desktop() -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath};
    let mut path: *mut u16 = std::ptr::null_mut();
    // SAFETY: the known folder's path is ours to free; read up to its end.
    unsafe {
        if SHGetKnownFolderPath(&FOLDERID_Desktop, 0, std::ptr::null_mut(), &mut path) < 0 || path.is_null() {
            return None;
        }
        let n = (0..).take_while(|&i| *path.add(i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(path, n));
        CoTaskMemFree(path as *const _);
        Some(PathBuf::from(text))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_place_reads_back() {
        assert_eq!(super::parse("x=-1200\ny=40\nmaximised=1\n"), Some((-1200, 40, true)));
        assert_eq!(super::parse("x=10\n"), None);
    }
}
