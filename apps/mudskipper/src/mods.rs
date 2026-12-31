//! The VISE folder (2026-12-18): where the launcher puts the VISE kit it
//! carries and where the CMAC Engine starts VISE from (`CMAC_VISE_DIR`).
//! (The AMD engine's own mods loader, which was here, went with that engine on
//! 2026-12-22; the CMAC Engine loads outside mods itself,
//! `nvidia/cmac/apps/cmac/src/mods.rs`, which includes `vise.rs` beside this file.)

use std::path::{Path, PathBuf};

/// The VISE folder both engines start VISE from (2026-12-18): `VISE` beside
/// this program where it holds VISE's runtime (an installed copy), else
/// `%LOCALAPPDATA%\mudskipper\VISE`, where the launcher puts the kit it
/// carries (`launcher::window::mods_page`). The CMAC engine gets it as
/// `CMAC_VISE_DIR`.
// (Its one caller, the launcher, is built for Windows alone.)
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
