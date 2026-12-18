//! Outside mods on Mudskipper's own engine (AMD cards): every `.dll` and
//! `.asi` in a `mods` folder loaded as a play run starts (2026-12-12, the
//! user's to-do list: "amd mod loading capabilities for outside menus dll
//! files like nvidia has"; a friend's own mod menu, a DLL, loaded on NVIDIA
//! only until now).
//!
//! The CMAC Engine's loader (`nvidia/cmac/apps/cmac/src/mods.rs`,
//! `load_mods`), one to one, as the user asked: the same kinds of file, the
//! same order (each folder's files by name, a file name loaded once), the
//! same moment (a play run, before the title's image is loaded and before
//! any of its code runs) and on by default as there. Its other parts are
//! NVIDIA's own and not here: MFG Unlocker (DLSS frame generation), the
//! `winmm.dll` proxy and the host name.
//!
//! The folders, in order:
//! 1. `%LOCALAPPDATA%\mudskipper\mods`, Mudskipper's own (beside its logs and
//!    caches; kept through every update);
//! 2. `mods` beside `mudskipper.exe`;
//! 3. `%LOCALAPPDATA%\cmac\mods`, the CMAC Engine's, so a mod set up for an
//!    NVIDIA card loads on an AMD card too.
//!
//! `MUD_NO_MODS=1` loads none (the twin of `CMAC_NO_MODS`).
//!
//! A mod is the player's own program and runs with this one's rights: what
//! it does is its own. Each load is said in the run's log, and a mod that
//! fails to load is passed over (the run goes on without it).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The switch that loads no mod (`CMAC_NO_MODS`'s twin).
const OFF: &str = "MUD_NO_MODS";

/// Whether `value` (the switch's) turns the loader off: `1` only, as
/// `CMAC_NO_MODS` reads it.
fn off(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// The folders mods are read from, in order (the module's list): the
/// local application data folder `local`, this program's `exe`.
fn folders(local: Option<&Path>, exe: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(local) = local {
        dirs.push(local.join("mudskipper").join("mods"));
    }
    if let Some(dir) = exe.and_then(Path::parent) {
        dirs.push(dir.join("mods"));
    }
    if let Some(local) = local {
        dirs.push(local.join("cmac").join("mods"));
    }
    dirs
}

/// The VISE folder both engines start VISE from (2026-12-18): `VISE` beside
/// this program where it holds VISE's runtime (an installed copy), else
/// `%LOCALAPPDATA%\mudskipper\VISE`, where the launcher puts the kit it
/// carries (`launcher::window::mods_page`). The CMAC engine gets it as
/// `CMAC_VISE_DIR`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn vise_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    vise_dir_of(exe.as_deref(), local.as_deref())
}

/// [`vise_dir`] for this program's `exe` and the local application data
/// folder `local`.
fn vise_dir_of(exe: Option<&Path>, local: Option<&Path>) -> Option<PathBuf> {
    let beside = exe.and_then(Path::parent).map(|dir| dir.join("VISE"));
    if beside.as_ref().is_some_and(|dir| dir.join("vise_core.dll").is_file()) {
        return beside;
    }
    local.map(|local| local.join("mudskipper").join("VISE")).or(beside)
}

/// The mods in `dirs`, in load order: each folder's `.dll` and `.asi` files
/// by name, a file name (in any case) only the first time it is seen.
fn mods_in(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("dll") || ext.eq_ignore_ascii_case("asi")))
            .collect();
        found.sort();
        for path in found {
            if let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase())
                && seen.insert(name)
            {
                out.push(path);
            }
        }
    }
    out
}

#[cfg(windows)]
fn load_library(path: &Path) -> Result<(), u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: a NUL-ended path. The mod's own start-up code runs in it; the
    // player put it in a mods folder to be run.
    let module = unsafe { LoadLibraryW(wide.as_ptr()) };
    if module.is_null() {
        // SAFETY: no arguments.
        Err(unsafe { GetLastError() })
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn load_library(_path: &Path) -> Result<(), u32> {
    Err(0)
}

/// Loads every mod in the mods folders (the module's list), unless
/// `MUD_NO_MODS=1`; each said in the log.
pub(crate) fn load_all() {
    if off(std::env::var(OFF).ok().as_deref()) {
        println!("mods           none loaded ({OFF}=1)");
        return;
    }
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let exe = std::env::current_exe().ok();
    // 2026-12-17. Share the launcher's optional extra folder and native
    // loader switch across engines. Built-in folders always win conflicts.
    // 2026-12-17. The optional menu has its own switch on the Mods page.
    #[cfg(windows)]
    if let Some(folder) = vise_dir_of(exe.as_deref(), local.as_deref()) {
        vise::start(&folder);
    }
    let mut dirs = folders(local.as_deref(), exe.as_deref());
    if let Some(local) = &local {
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
    let mods = mods_in(&dirs);
    if mods.is_empty() {
        tracing::info!("mods: none in the mods folders");
        return;
    }
    for path in mods {
        let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match load_library(&path) {
            Ok(()) => {
                tracing::info!(mod_name = %name, path = %path.display(), "mod loaded");
                println!("Mod {name} loaded ({}).", path.display());
            }
            Err(code) => {
                tracing::warn!(mod_name = %name, path = %path.display(), error = code, "mod failed to load");
                println!("Mod {name} did not load (Windows error {code}): running without it.");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (2026-12-12) Off with `1` only, as the CMAC Engine's switch.
    #[test]
    fn only_one_turns_the_loader_off() {
        assert!(!off(None));
        assert!(!off(Some("0")));
        assert!(!off(Some("")));
        assert!(off(Some("1")));
        assert!(off(Some(" 1 ")));
    }

    /// (2026-12-12) Mudskipper's folder, the one beside the program, then
    /// the CMAC Engine's.
    #[test]
    fn the_folders_go_in_order() {
        let local = Path::new(r"C:\Local");
        let exe = Path::new(r"D:\Game\mudskipper.exe");
        assert_eq!(
            folders(Some(local), Some(exe)),
            [local.join("mudskipper").join("mods"), Path::new(r"D:\Game").join("mods"), local.join("cmac").join("mods")]
        );
        assert_eq!(folders(None, Some(exe)), [Path::new(r"D:\Game").join("mods")]);
    }

    /// (2026-12-18) An installed copy beside the program first, else the
    /// launcher's own folder.
    #[test]
    fn vise_is_beside_the_program_or_in_the_launchers_folder() {
        let root = tempfile::tempdir().unwrap();
        let (game, local) = (root.path().join("game"), root.path().join("local"));
        let exe = game.join("mudskipper.exe");
        assert_eq!(vise_dir_of(Some(&exe), Some(&local)), Some(local.join("mudskipper").join("VISE")));
        assert_eq!(vise_dir_of(Some(&exe), None), Some(game.join("VISE")));
        std::fs::create_dir_all(game.join("VISE")).unwrap();
        std::fs::write(game.join("VISE").join("vise_core.dll"), b"").unwrap();
        assert_eq!(vise_dir_of(Some(&exe), Some(&local)), Some(game.join("VISE")));
    }

    /// (2026-12-12) DLLs and ASIs by name, a file name once, other files not.
    #[test]
    fn each_mod_is_loaded_once_in_name_order() {
        let root = std::env::temp_dir().join(format!("mudskipper-mods-test-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        for (dir, file) in [(&a, "Zed.dll"), (&a, "alpha.ASI"), (&a, "notes.txt"), (&b, "zed.DLL"), (&b, "menu.dll")] {
            std::fs::write(dir.join(file), b"").unwrap();
        }
        let names: Vec<String> = mods_in(&[a.clone(), b.clone(), root.join("none")])
            .iter()
            .map(|p| p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(names, ["a/Zed.dll", "a/alpha.ASI", "b/menu.dll"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}

// 2026-12-17. Shared menu loader for both renderers.
#[cfg(windows)]
#[path = "vise.rs"]
mod vise;
