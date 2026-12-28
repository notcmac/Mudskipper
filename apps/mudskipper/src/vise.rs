//! 2026-12-17. Use the documented VISE runtime entry point (MIT; 1.2.0)
//! only during Play. No proxy DLL in the render or input search path.
//! The two stock plugins can be removed. Extra plugins are user-installed
//! native code, with the same trust boundary as the existing ASI loader.
//! (2026-12-18: the digests moved to `vise_pins.rs`, which `build.rs` and
//! the launcher's Mods page read too.)
use std::path::Path;

include!("vise_pins.rs");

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
    let dll = root.join(VISE_CORE.0);
    if !dll.is_file() {
        eprintln!("VISE skipped: {} is not there", dll.display());
        return;
    }
    // Another version starts too (2026-12-23, the owner: the comparison is
    // not to keep the menu out). Said in the log, for a crash that follows.
    let other = |path: &Path, digest: &str| path.is_file() && !verified(path, digest);
    if other(&dll, VISE_CORE.1) || VISE_PLUGINS.iter().any(|(name, digest)| other(&root.join("plugins").join(name), digest)) {
        eprintln!("VISE: not the version this launcher comes with; started all the same");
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
    leave_f4();
}

/// The menu plugin's file name.
const MENU: &str = "vise-menu.asi";
/// F4, which the launcher's keys give to the recording's mark.
const F4: i32 = 0x73;

/// 2026-12-21. VISE's menu always reads F4 as a second key beside the one it is set to
/// (Insert), so marking a recording with F4 opened the menu too. Its file is left as it is:
/// in this process its import of `GetAsyncKeyState` answers "up" for F4 alone. The plugins
/// load on VISE's own thread, so a thread of ours waits for the menu.
fn leave_f4() {
    let wait = || {
        for _ in 0..1200 {
            if let Some(slot) = key_slot(module(MENU)) {
                // (Its import is a delayed one: a first call under way elsewhere can still
                // write the slot after us, so it is looked at again for a while.)
                for _ in 0..20 {
                    // SAFETY: the slot of a module that stays loaded, as `key_slot` found it.
                    if !unsafe { put(slot, key_but_f4 as *const () as usize) } {
                        eprintln!("VISE: F4 could not be kept from the mod menu");
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
                eprintln!("VISE: the mod menu opens with Insert; F4 marks a recording");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    let _ = std::thread::Builder::new().name("vise f4".into()).spawn(wait);
}

/// `GetAsyncKeyState` as the menu gets it.
unsafe extern "system" fn key_but_f4(key: i32) -> i16 {
    if key == F4 {
        return 0;
    }
    windows_keys().map_or(0, |ask| {
        // SAFETY: a plain query.
        unsafe { ask(key) }
    })
}

type Keys = unsafe extern "system" fn(i32) -> i16;

/// Windows' own `GetAsyncKeyState`, asked for by name and not through this program's import
/// (2026-12-28): while the menu is open it keeps its keys (the arrows, Enter, Escape) from the
/// game by standing in for that import, so the menu heard through it that its own keys are up.
/// It opened with Insert and then took no key.
fn windows_keys() -> Option<Keys> {
    static KEYS: std::sync::OnceLock<Option<Keys>> = std::sync::OnceLock::new();
    *KEYS.get_or_init(|| {
        let user = module("user32.dll");
        if user == 0 {
            return None;
        }
        // SAFETY: a loaded system DLL that stays, a terminated name, and the function's own
        // signature.
        unsafe {
            let found = windows_sys::Win32::System::LibraryLoader::GetProcAddress(user as _, c"GetAsyncKeyState".as_ptr().cast())?;
            Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, Keys>(found))
        }
    })
}

/// Where the module named `name` stands, 0 where it is not loaded.
fn module(name: &str) -> usize {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: a terminated name; no reference is taken.
    unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(name.as_ptr()) as usize }
}

/// The slot of the delayed import of `GetAsyncKeyState` in the 64-bit image mapped at
/// `base` (0: none).
fn key_slot(base: usize) -> Option<usize> {
    if base == 0 {
        return None;
    }
    // SAFETY: `base` is an image the Windows loader mapped; its headers and its delayed
    // import directory are readable, and every offset read is checked against its size.
    unsafe {
        let nt = base + (base as *const u8).add(0x3c).cast::<u32>().read_unaligned() as usize;
        // (The optional header follows the signature and the file header.)
        let optional = nt + 24;
        let size = ((optional + 56) as *const u32).read_unaligned() as usize;
        if (nt as *const u32).read_unaligned() != 0x4550 || (optional as *const u16).read_unaligned() != 0x20b {
            return None;
        }
        let read = |rva: usize| (rva + 4 <= size).then(|| ((base + rva) as *const u32).read_unaligned() as usize);
        let is = |rva: usize, text: &[u8]| {
            rva + text.len() < size && std::slice::from_raw_parts((base + rva) as *const u8, text.len() + 1) == [text, &[0]].concat()
        };
        const DELAYED: usize = 13;
        let mut at = ((optional + 112 + DELAYED * 8) as *const u32).read_unaligned() as usize;
        while at != 0 {
            // Its attributes, the DLL's name, its handle, the slots, the names.
            let (attributes, dll, slots, names) = (read(at)?, read(at + 4)?, read(at + 12)?, read(at + 16)?);
            if attributes == 0 || dll == 0 {
                return None;
            }
            for n in (0..).step_by(8) {
                let (name, by_number) = (read(names + n)?, read(names + n + 4)?);
                if name == 0 && by_number == 0 {
                    break;
                }
                // (The name stands after its two-byte hint.)
                if by_number == 0 && is(name + 2, b"GetAsyncKeyState") {
                    return (slots + n + 8 <= size).then_some(base + slots + n);
                }
            }
            at += 32;
        }
        None
    }
}

/// Writes `value` into the pointer at `slot`.
///
/// # Safety
/// `slot` is an aligned pointer in a loaded image.
unsafe fn put(slot: usize, value: usize) -> bool {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let mut before = 0;
    // SAFETY: the caller's; the page gets back the protection it had.
    unsafe {
        if AtomicUsize::from_ptr(slot as *mut usize).load(Ordering::Relaxed) == value {
            return true;
        }
        if VirtualProtect(slot as _, size_of::<usize>(), PAGE_READWRITE, &mut before) == 0 {
            return false;
        }
        AtomicUsize::from_ptr(slot as *mut usize).store(value, Ordering::Release);
        VirtualProtect(slot as _, size_of::<usize>(), before, &mut before) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f4_is_never_down_for_the_mod_menu() {
        // SAFETY: plain queries.
        assert_eq!(unsafe { key_but_f4(F4) }, 0);
        assert_eq!(key_slot(0), None);
        // (This executable imports nothing of that name with a delay.)
        // SAFETY: null asks for the executable itself.
        let own = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) };
        assert_eq!(key_slot(own as usize), None);
    }

    /// The menu's keys are asked of Windows itself: code inside user32, wherever this
    /// program's own import has been led to.
    #[test]
    fn the_mod_menu_asks_windows_itself_for_its_keys() {
        let at = windows_keys().expect("Windows has the function") as *const () as usize;
        let user = module("user32.dll");
        // SAFETY: the headers of a loaded system DLL.
        let size = unsafe {
            let nt = user + (user as *const u8).add(0x3c).cast::<u32>().read_unaligned() as usize;
            ((nt + 24 + 56) as *const u32).read_unaligned() as usize
        };
        assert!((user..user + size).contains(&at), "{at:#x} is not in user32");
    }

    /// Another version of VISE's runtime starts too (2026-12-23): the kit at
    /// the repository's root, copied with some bytes added to its DLL.
    #[test]
    #[ignore = "needs the VISE kit, and loads its runtime into this process"]
    fn another_vise_version_is_started() {
        let kit = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().map(|d| d.join("VISE")).find(|d| d.join(VISE_CORE.0).is_file()).unwrap();
        let root = std::env::temp_dir().join(format!("another-vise-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut dll = std::fs::read(kit.join(VISE_CORE.0)).unwrap();
        dll.extend_from_slice(b"another version");
        std::fs::write(root.join(VISE_CORE.0), dll).unwrap();
        std::fs::copy(kit.join("vise.ini"), root.join("vise.ini")).unwrap();
        assert!(!verified(&root.join(VISE_CORE.0), VISE_CORE.1));
        assert_eq!(module(VISE_CORE.0), 0);
        start(&root);
        assert_ne!(module(VISE_CORE.0), 0, "loaded though its hash is another");
    }

    /// The kit's menu, mapped without running any of it.
    #[test]
    #[ignore = "needs the VISE kit"]
    fn the_menus_key_slot_is_found_and_changed() {
        use windows_sys::Win32::System::LibraryLoader::{DONT_RESOLVE_DLL_REFERENCES, LoadLibraryExW};
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().map(|d| d.join("VISE/plugins").join(MENU)).find(|f| f.is_file()).unwrap();
        let file = file.canonicalize().unwrap();
        assert!(verified(&file, VISE_PLUGINS.iter().find(|(n, _)| *n == MENU).unwrap().1));
        let wide: Vec<u16> = file.to_string_lossy().encode_utf16().chain([0]).collect();
        // SAFETY: a terminated path; no code of the image runs.
        let base = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), DONT_RESOLVE_DLL_REFERENCES) } as usize;
        assert_eq!(module(MENU), base);
        let slot = key_slot(base).unwrap();
        println!("the slot every key read of the menu goes through: {:#x}", slot - base);
        // SAFETY: the slot of the image just mapped.
        assert!(unsafe { put(slot, key_but_f4 as *const () as usize) });
        // SAFETY: as above.
        assert_eq!(unsafe { *(slot as *const usize) }, key_but_f4 as *const () as usize);
    }
}
