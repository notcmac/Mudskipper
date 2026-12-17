//! 2026-12-17. Use the documented VISE c7dbaae runtime entry point (MIT)
//! only during Play. No proxy DLL in the render or input search path.
//! The two stock plugins can be removed. Extra plugins are user-installed
//! native code, with the same trust boundary as the existing ASI loader.
use std::path::Path;

fn verified(path: &Path, digest: &str) -> bool {
    std::fs::read(path).is_ok_and(|bytes| blake3::hash(&bytes).to_hex().as_str() == digest)
}

pub(super) fn start(root: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
        LoadLibraryExW,
    };
    if !root.is_absolute() || !root.is_dir() || root.join("disabled").try_exists().unwrap_or(true) {
        return;
    }
    let dll = root.join("vise_core.dll");
    let plugins = [
        (
            "vise-menu.asi",
            "5f2576e14cd2fb31907ffabc138b7c15aa890ed12c48eee50f46ce6172434bad",
        ),
        (
            "vise-luau.asi",
            "bfbe2d23570bff86f82adebad0fa17ae5f077ac8326dfef329d6f0f7303d97a3",
        ),
    ];
    if !verified(
        &dll,
        "176dfc1a83465fd200f66cf38174c0233c5440fe22cd58dcdbf7c3ab9ae20211",
    ) || plugins.iter().any(|(name, hash)| {
        let path = root.join("plugins").join(name);
        path.try_exists().unwrap_or(true) && !verified(&path, hash)
    }) {
        eprintln!("VISE skipped: bundled file missing or changed");
        return;
    }
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    // SAFETY: paths are absolute and terminated, the module stays loaded for
    // process lifetime. The signature is declared in vise/core_runtime.h.
    unsafe {
        let handle = LoadLibraryExW(
            wide(&dll).as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        if handle.is_null() {
            eprintln!("VISE unavailable: {}", std::io::Error::last_os_error());
            return;
        }
        let Some(symbol) = GetProcAddress(handle, c"vise_core_bootstrap".as_ptr().cast()) else {
            eprintln!("VISE bootstrap unavailable");
            return;
        };
        let bootstrap: unsafe extern "C" fn(*const u16) -> i32 = std::mem::transmute(symbol);
        eprintln!(
            "VISE bootstrap result {} (see VISE log for active plugins)",
            bootstrap(wide(root).as_ptr())
        );
    }
}
