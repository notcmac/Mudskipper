//! Native mod DLL/ASI loader and MFG Unlocker loader for `cmac`.
//!
//! - `CMAC_MFG_UNLOCKER=1` or `CMAC_MFG_UNLOCKER_DLL=<path>`: loads the third-party MFG Unlocker
//!   (`MFGUnlocker.dll`, or an older `winmm.dll`) before the D3D12 device or Streamline initializes,
//!   unlocking DLSS Frame Generation / MFG on RTX 20/30/40 GPUs with Streamline's frame generation.
//! - Built-in `mods\` loader: loads every `.dll` / `.asi` in `<cmac-root>\mods`, `<exe-dir>\mods`,
//!   and `%LOCALAPPDATA%\cmac\mods` (deduplicated by filename). Set `CMAC_NO_MODS=1` to disable.
//!   `CMAC_MODS_DIR=<folder>` is searched before them, and with `CMAC_MODS_DIR_ONLY=1` it is the
//!   only one (the Benchmark page's runs; vodka v0.9.0's `LARP_MODS_DIR_ONLY`, 2026-12-22).
//! - A `winmm.dll` proxy beside `cmac.exe`: `winmm.dll` is delay-loaded (`build.rs`), so it is
//!   loaded here, first, by its full path, instead of while Windows starts the process (the
//!   log and the run summary say which `winmm.dll` was loaded and from where).
//! - `CMAC_HOST_NAME=<file name>` (`host_name`): the main module goes by that name while all of
//!   the above load, for mods that only start in a host program they know.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static MFG_LOADED: AtomicBool = AtomicBool::new(false);

/// (Nothing asks it yet: 2026-12-07, the code checker; kept with the
/// flag it reads.)
#[allow(dead_code)]
pub fn mfg_loaded() -> bool {
    MFG_LOADED.load(Ordering::Relaxed)
}

#[cfg(windows)]
fn load_library(path: &Path) -> Result<(), u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: NUL-terminated UTF-16 path.
    let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
    if handle.is_null() {
        Err(unsafe { GetLastError() })
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn load_library(_path: &Path) -> Result<(), u32> {
    Err(0)
}

/// The unlocker to load: `CMAC_MFG_UNLOCKER_DLL` as named (loaded whatever
/// else is set, as before), else with `CMAC_MFG_UNLOCKER=1` the first one
/// `cmac_gpu::streamline::mfg_unlocker_path` finds (Universal MFG-Unlocker's
/// `MFGUnlocker.dll` or the older `winmm.dll`, in `mfg\` beside cmac,
/// `%LOCALAPPDATA%\cmac\mfg`, `%LOCALAPPDATA%\darner\mfg`, or where the
/// Mudskipper launcher's Ready Check installs it; 2026-12-19: only
/// `winmm.dll` was looked for, so the launcher's copy was never loaded).
/// The second is the explicit path: no other check applies to it.
fn find_mfg_dll() -> Option<(PathBuf, bool)> {
    if let Some(explicit) = std::env::var_os("CMAC_MFG_UNLOCKER_DLL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        return Some((explicit, true));
    }
    let enabled = std::env::var("CMAC_MFG_UNLOCKER").is_ok_and(|v| v.trim() == "1");
    if !enabled {
        return None;
    }
    cmac_gpu::streamline::mfg_unlocker_path().map(|p| (p, false))
}

/// The MFG Unlocker's overlay settings, beside the working directory
/// (vodka 0.7.7, `process/runtimes.rs`).
const MFG_UI_INI: &str = "RTX40MFG-UI.ini";

/// `text` (an `RTX40MFG-UI.ini`) with `[Overlay] FirstLaunchMenuShown=1`, so
/// the unlocker does not open its menu over the game on the first start, or
/// `None` when it already says so. Players still open it with its hotkey.
/// From vodka 0.7.7 (skuza-oss/vodka, GPL-3.0-or-later), its
/// `mfg_menu_marked_seen`, 2026-12-19.
fn mfg_menu_marked_seen(text: &str) -> Option<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut section = String::new();
    let mut overlay_end = None;
    for (i, line) in lines.iter_mut().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            section = trimmed.to_ascii_lowercase();
            continue;
        }
        if section == "[overlay]" {
            overlay_end = Some(i + 1);
            if let Some((key, value)) = trimmed.split_once('=')
                && key.trim().eq_ignore_ascii_case("FirstLaunchMenuShown")
            {
                if value.trim() == "1" {
                    return None;
                }
                *line = "FirstLaunchMenuShown=1".to_owned();
                return Some(lines.join("\r\n") + "\r\n");
            }
        }
    }
    match overlay_end.or_else(|| lines.iter().position(|l| l.trim().eq_ignore_ascii_case("[overlay]")).map(|i| i + 1)) {
        Some(at) => lines.insert(at, "FirstLaunchMenuShown=1".to_owned()),
        None => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push("[Overlay]".to_owned());
            lines.push("FirstLaunchMenuShown=1".to_owned());
        }
    }
    Some(lines.join("\r\n") + "\r\n")
}

/// Keeps the unlocker's first-start menu closed (vodka's
/// `mark_mfg_menu_seen`): a file that cannot be read as text is left as it is.
fn mark_mfg_menu_seen() {
    let Ok(ini) = std::env::current_dir().map(|d| d.join(MFG_UI_INI)) else { return };
    let text = match std::fs::read_to_string(&ini) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            tracing::warn!(path = %ini.display(), %error, "MFG Unlocker: its settings could not be read");
            return;
        }
    };
    if let Some(seen) = mfg_menu_marked_seen(&text)
        && let Err(error) = std::fs::write(&ini, seen)
    {
        tracing::warn!(path = %ini.display(), %error, "MFG Unlocker: its settings could not be written");
    }
}

/// Loads MFG Unlocker before D3D12 / Streamline initialization when requested.
/// A third-party program, loaded only when asked for. Since 2026-12-19 (as
/// vodka 0.7.7 loads it) only with Streamline's frame generation and not
/// beside the DLSS INT8 runtime's frame generation, unless named by
/// `CMAC_MFG_UNLOCKER_DLL`.
pub fn load_mfg() {
    let Some((dll, explicit)) = find_mfg_dll() else {
        if std::env::var("CMAC_MFG_UNLOCKER").is_ok_and(|v| v.trim() == "1") {
            tracing::warn!(
                "CMAC_MFG_UNLOCKER=1 set, but neither MFGUnlocker.dll nor winmm.dll was found in mfg\\, %LOCALAPPDATA%\\cmac\\mfg\\, %LOCALAPPDATA%\\darner\\mfg\\ or %LOCALAPPDATA%\\mudskipper\\components\\mfg\\"
            );
        }
        return;
    };
    if !explicit && let Some(why) = cmac_gpu::streamline::mfg_unlocker_refused() {
        tracing::info!(path = %dll.display(), "MFG Unlocker: not loaded: {why}");
        eprintln!("MFG Unlocker not loaded: {why}.");
        return;
    }
    mark_mfg_menu_seen();
    match load_library(&dll) {
        Ok(()) => {
            MFG_LOADED.store(true, Ordering::Relaxed);
            cmac_gpu::streamline::note_mfg_unlocker_loaded();
            tracing::info!(path = %dll.display(), "MFG Unlocker loaded (third-party; Backspace opens its menu)");
            eprintln!("MFG Unlocker loaded ({}). Backspace opens its menu.", dll.display());
        }
        Err(code) => {
            tracing::warn!(path = %dll.display(), error = code, "MFG Unlocker failed to load");
            eprintln!("MFG Unlocker did not load (Windows error {code}): running without it.");
        }
    }
}

/// Loads `.dll` and `.asi` mods from `<cmac-root>\mods`, `<exe-dir>\mods`, and `%LOCALAPPDATA%\cmac\mods`.
pub fn load_mods() {
    if std::env::var("CMAC_NO_MODS").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    let (own, only) = folder_asked(
        std::env::var_os("CMAC_MODS_DIR").map(PathBuf::from),
        std::env::var("CMAC_MODS_DIR_ONLY").is_ok_and(|v| v.trim() == "1"),
    );
    if only {
        tracing::info!("mods: only those of CMAC_MODS_DIR (CMAC_MODS_DIR_ONLY=1)");
        return load_from(own.into_iter().collect());
    }
    // 2026-12-17. Only Play supplies a menu folder, never preparation.
    #[cfg(windows)]
    if let Some(folder) = std::env::var_os("CMAC_VISE_DIR") {
        vise::start(Path::new(&folder));
        // (2026-12-22: varied weather leaves a weather picked in a mod's menu alone; so below.)
        cmac_hle::weather::varied::mods_are_in();
    }
    let mut dirs: Vec<PathBuf> = own.into_iter().collect();
    // (Tidied for the code checker, 2026-12-07: same behaviour.)
    if let Ok(exe) = std::env::current_exe()
        && let Some(bin_dir) = exe.parent() {
            if let Some(root) = bin_dir.parent() {
                dirs.push(root.join("mods"));
            }
            dirs.push(bin_dir.join("mods"));
        }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        dirs.push(local.join("cmac").join("mods"));
        // 2026-12-17. Match the launcher's Mods page on both engines.
        // The extra folder is last so built-in filenames always win.
        let config = local.join("mudskipper");
        if config.join("native-mods.disabled").is_file() {
            return;
        }
        if let Ok(folder) = std::fs::read_to_string(config.join("native-mods.txt")) {
            let extra = PathBuf::from(folder.trim());
            if extra.is_absolute() && extra.is_dir() {
                dirs.push(extra);
            }
        }
    }

    load_from(dirs);
}

/// The mods folder asked for, searched first, and whether it is the only one:
/// only where one is named. From vodka v0.9.0's `mod_dirs_from` (skuza-oss/vodka,
/// GPL-3.0-or-later; 2026-12-22).
fn folder_asked(dir: Option<PathBuf>, only: bool) -> (Option<PathBuf>, bool) {
    let dir = dir.filter(|d| !d.as_os_str().is_empty());
    let only = only && dir.is_some();
    (dir, only)
}

/// Loads the mods of `dirs`, a file name seen in an earlier folder skipped.
fn load_from(dirs: Vec<PathBuf>) {
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut dlls: Vec<PathBuf> = Vec::new();

    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension().is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("dll") || ext.eq_ignore_ascii_case("asi")
                    })
            })
            .collect();
        found.sort();
        for path in found {
            // (Tidied for the code checker, 2026-12-07: same behaviour.)
            if let Some(file_name) = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase())
                && seen_names.insert(file_name) {
                    dlls.push(path);
                }
        }
    }

    for dll in dlls {
        let name = dll
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match load_library(&dll) {
            Ok(()) => {
                cmac_hle::weather::varied::mods_are_in();
                tracing::info!(mod_name = %name, path = %dll.display(), "mod loaded");
                eprintln!("Mod {name} loaded ({}).", dll.display());
            }
            Err(code) => {
                tracing::warn!(mod_name = %name, path = %dll.display(), error = code, "mod failed to load");
                eprintln!("Mod {name} did not load (Windows error {code}): running without it.");
            }
        }
    }
}

/// Loads `winmm.dll` (a proxy beside `cmac.exe`, else Windows' own), MFG
/// Unlocker and `mods\`, in that order. `host` (from `host_name::apply`,
/// called before anything else that can load a mod) is dropped, and the main
/// module's real name back, when they are loaded.
pub fn load_all(host: crate::host_name::Guard) {
    load_winmm(host.shown_as());
    load_mfg();
    load_mods();
    drop(host);
}

/// Loads (or finds) `winmm.dll` and says which one it is: the proxy beside
/// `cmac.exe`, loaded by its full path, or Windows' own. A library loaded
/// earlier (NVIDIA's, for one) may already have pulled the proxy in.
#[cfg(windows)]
fn load_winmm(host_name: Option<&str>) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW, LoadLibraryW};
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("winmm.dll")))
        .filter(|p| p.is_file());
    let name = wide("winmm.dll".as_ref());
    // SAFETY: NUL-terminated name.
    let mut module = unsafe { GetModuleHandleW(name.as_ptr()) };
    let already = !module.is_null();
    if module.is_null() {
        let target = beside.as_ref().map_or(name.clone(), |p| wide(p.as_os_str()));
        // SAFETY: NUL-terminated path or name.
        module = unsafe { LoadLibraryW(target.as_ptr()) };
    }
    if module.is_null() {
        tracing::warn!("winmm.dll did not load");
        eprintln!("mods: winmm.dll did not load.");
        return;
    }
    let mut path = [0u16; 520];
    // SAFETY: our own buffer and its length.
    let n = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) };
    let path = String::from_utf16_lossy(&path[..n as usize]);
    let mut system = [0u16; 260];
    // SAFETY: our own buffer and its length.
    let n = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) };
    let system = String::from_utf16_lossy(&system[..n as usize]).to_ascii_lowercase();
    let is_system = path.to_ascii_lowercase().starts_with(&system);
    let kind = if is_system { "Windows' own" } else { "proxy beside cmac" };
    if !is_system {
        cmac_hle::weather::varied::mods_are_in();
    }
    let when = if already { "already loaded at startup" } else { "loaded now" };
    let host = host_name.map_or("real name".to_owned(), |n| format!("shown as {n}"));
    tracing::info!(path = %path, kind, when, host = %host, "winmm.dll");
    println!("mods           winmm.dll: {path} ({kind}, {when}); program {host} while it loaded");
    if is_system && beside.is_some() {
        tracing::warn!("a winmm.dll beside cmac.exe exists, but Windows' own is the one loaded");
        println!("mods           winmm.dll beside cmac.exe NOT in use: Windows' own was loaded first");
    }
}

#[cfg(not(windows))]
fn load_winmm(_host_name: Option<&str>) {}

// 2026-12-17. Share both the ABI and the pinned menu digests.
#[cfg(windows)]
#[path = "../../../../../apps/mudskipper/src/vise.rs"]
mod vise;

#[cfg(test)]
mod tests {
    use super::mfg_menu_marked_seen;

    /// vodka's: the first-start menu marked seen in an empty file, in an
    /// `[Overlay]` section that says otherwise, and left where it says so.
    #[test]
    fn only_a_named_mods_folder_stands_alone() {
        use super::folder_asked;
        assert_eq!(folder_asked(Some("bench".into()), true), (Some("bench".into()), true));
        assert_eq!(folder_asked(Some("bench".into()), false), (Some("bench".into()), false));
        for dir in [None, Some(std::path::PathBuf::new())] {
            assert_eq!(folder_asked(dir, true), (None, false));
        }
    }

    #[test]
    fn the_unlockers_first_menu_is_marked_seen() {
        assert_eq!(mfg_menu_marked_seen("").as_deref(), Some("[Overlay]\r\nFirstLaunchMenuShown=1\r\n"));
        assert_eq!(
            mfg_menu_marked_seen("[Overlay]\nFirstLaunchMenuShown=0\n[Keys]\nMenu=8\n").as_deref(),
            Some("[Overlay]\r\nFirstLaunchMenuShown=1\r\n[Keys]\r\nMenu=8\r\n")
        );
        assert_eq!(mfg_menu_marked_seen("[overlay]\nFirstLaunchMenuShown = 1\n"), None);
        assert_eq!(
            mfg_menu_marked_seen("[Overlay]\nScale=1\n").as_deref(),
            Some("[Overlay]\r\nScale=1\r\nFirstLaunchMenuShown=1\r\n")
        );
    }
}