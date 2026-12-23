//! 2026-12-18, the launcher revamp (vodka 0.7.7's "Remember window size and
//! position" and "Desktop shortcut", launcher/src/pages/settings-launcher-rows.ts;
//! skuza-oss/vodka, GPL-3.0-or-later). Settings > Launcher: the window comes
//! back where it was, at the size it was (since 2026-12-18) and maximised
//! where it was, and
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

/// What the file keeps of the window: its place, its size where kept
/// (2026-12-18, the user: "after i rezied it manuall doesnt stick"; a file
/// of before has none), and whether it was maximised.
#[derive(Debug, PartialEq)]
struct Place {
    x: i32,
    y: i32,
    size: Option<(i32, i32)>,
    maximised: bool,
}

fn parse(text: &str) -> Option<Place> {
    let get = |key: &str| text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().to_owned()));
    let number = |key: &str| get(key).and_then(|v| v.parse::<i32>().ok());
    let size = number("width").zip(number("height")).filter(|&(w, h)| w > 0 && h > 0);
    Some(Place { x: number("x")?, y: number("y")?, size, maximised: get("maximised").is_some_and(|v| v == "1") })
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
        let _ = std::fs::write(
            home.join(PLACE_FILE),
            format!("x={}\ny={}\nwidth={}\nheight={}\nmaximised={}\n", r.left, r.top, r.right - r.left, r.bottom - r.top, u8::from(zoomed || super::super::full())),
        );
    }
}

/// As the launcher opens: back where it was, where that is still on a
/// screen, and maximised if it was.
pub(in super::super) fn restore(window: HWND) {
    refresh();
    if !remembered() {
        return;
    }
    let Some(Place { x, y, size, maximised }) = super::super::home().ok().and_then(|h| std::fs::read_to_string(h.join(PLACE_FILE)).ok()).and_then(|t| parse(&t)) else { return };
    // SAFETY: a point on the desktop; our window. The size given back is
    // held to the window's least by its WM_GETMINMAXINFO.
    unsafe {
        if !MonitorFromPoint(POINT { x: x + 60, y: y + 20 }, MONITOR_DEFAULTTONULL).is_null() {
            let (w, h, flags) = match size {
                Some((w, h)) => (w, h, SWP_NOZORDER | SWP_NOACTIVATE),
                None => (0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE),
            };
            SetWindowPos(window, std::ptr::null_mut(), x, y, w, h, flags);
        }
    }
    if maximised {
        super::super::toggle_maximise(window);
    }
}

/// The interface size chosen is kept in this file of the launcher's folder,
/// in percent (2026-12-22, `window::SIZE`). No file: automatic.
const SIZE_FILE: &str = "launcher-size.txt";

/// The size a kept `text` names: one of those offered (`comfort::SIZES`),
/// else 0, automatic.
fn size_of_text(text: &str) -> u32 {
    text.trim().trim_end_matches('%').trim().parse().ok().filter(|p| super::super::super::comfort::SIZES.contains(p)).unwrap_or(0)
}

/// The interface size kept, in percent; 0 is automatic.
pub(in super::super) fn size_kept() -> u32 {
    super::super::home().ok().and_then(|h| std::fs::read_to_string(h.join(SIZE_FILE)).ok()).map_or(0, |t| size_of_text(&t))
}

/// Keeps the interface size `percent` for the next start; automatic (0)
/// takes the file away.
pub(in super::super) fn keep_size(percent: u32) -> Result<()> {
    let home = super::super::home()?;
    let path = home.join(SIZE_FILE);
    if percent == 0 {
        if path.is_file() {
            std::fs::remove_file(path)?;
        }
    } else {
        std::fs::create_dir_all(&home)?;
        std::fs::write(path, format!("{percent}\n"))?;
    }
    Ok(())
}

/// The shortcut's file name.
const SHORTCUT: &str = "Mudskipper.lnk";

/// Whether the desktop has the launcher's shortcut (2026-12-22, the first
/// setup).
pub(in super::super) fn has_shortcut() -> bool {
    desktop().is_some_and(|desktop| desktop.join(SHORTCUT).is_file())
}

/// Puts a shortcut to this launcher on the desktop (`Mudskipper.lnk`):
/// where it was made.
pub(in super::super) fn shortcut() -> Result<PathBuf> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface};
    let exe = std::env::current_exe().context("the launcher's own place")?;
    let desktop = desktop().context("the desktop's folder")?;
    let file = desktop.join(SHORTCUT);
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
        use super::{Place, parse};
        // A file of before 2026-12-18: no size.
        assert_eq!(parse("x=-1200\ny=40\nmaximised=1\n"), Some(Place { x: -1200, y: 40, size: None, maximised: true }));
        assert_eq!(parse("x=10\ny=20\nwidth=1600\nheight=900\nmaximised=0\n"), Some(Place { x: 10, y: 20, size: Some((1600, 900)), maximised: false }));
        assert_eq!(parse("x=10\ny=20\nwidth=0\nheight=900\n").unwrap().size, None);
        assert_eq!(parse("x=10\n"), None);
    }

    /// The interface size kept is one of those offered, else automatic.
    #[test]
    fn a_kept_size_is_one_of_those_offered() {
        for (text, size) in [("130\n", 130), (" 90 % ", 90), ("150", 150), ("100", 100), ("", 0), ("0", 0), ("125", 0), ("big", 0), ("-90", 0)] {
            assert_eq!(super::size_of_text(text), size, "{text:?}");
        }
    }
}
