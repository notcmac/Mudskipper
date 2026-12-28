//! np-r3fix (2026-12-27): why `CMAC_D3D12_DEBUG` got no layer, and from where the layer came.
//!
//! The Agility SDK runtime (1.620.2) answers `D3D12GetDebugInterface` with
//! `DXGI_ERROR_SDK_COMPONENT_MISSING` (0x887A002D) when `DXGIDebug.dll` cannot be loaded, even
//! with its own `d3d12SDKLayers.dll` beside `D3D12Core.dll`. `DXGIDebug.dll` comes only with
//! Windows' optional feature "Graphics Tools" (it is no redistributable file). Measured
//! 2026-12-27 with a minimal program exporting `D3D12SDKVersion` 620 and `D3D12SDKPath`
//! `.\D3D12\` (both files of the package beside it): without `DXGIDebug.dll` the runtime's own
//! debug output says "Using the D3D12 SDKLayers dll requires that the latest SDKLayers for
//! Windows 10 is installed" and the call fails 0x887A002D; with a `DXGIDebug.dll` findable the
//! call succeeds and `d3d12SDKLayers.dll` loads from `D3D12SDKPath`. (A stand-in `DXGIDebug.dll`
//! is no way out: the device then fails with E_NOINTERFACE.) So the fix is the optional
//! feature on the machine; this module names that cause and the paths used, in the log and in
//! the black box's meta `d3d12.debug_layer`. Every card the same: debug tooling only, nothing
//! changes in how the layer is asked for.

use std::path::{Path, PathBuf};

/// `DXGI_ERROR_SDK_COMPONENT_MISSING`.
pub(crate) const SDK_COMPONENT_MISSING: i32 = 0x887A_002Du32 as i32;

/// Why the layer did not come on, where it can be told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Missing {
    /// No `DXGIDebug.dll` (Windows' optional feature "Graphics Tools" is not installed).
    GraphicsTools,
    /// No `d3d12SDKLayers.dll` in the Agility SDK folder the program asks for.
    LayersFile,
}

impl Missing {
    /// The short word in the black box's meta.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::GraphicsTools => "graphics-tools-missing",
            Self::LayersFile => "layers-file-missing",
        }
    }

    /// What the log says to do about it.
    pub(crate) fn advice(self) -> &'static str {
        match self {
            Self::GraphicsTools => {
                "DXGIDebug.dll is missing: install Windows' optional feature \"Graphics Tools\" \
                 (Settings > System > Optional features), which the Agility SDK's debug layer needs"
            }
            Self::LayersFile => "d3d12SDKLayers.dll is missing from the Agility SDK folder (a build with \
                 CMAC_RUNTIME_DEBUG_LAYER=1, packed with MUD_CMAC_PACK_DEBUG_LAYER=1, places it)",
        }
    }
}

/// The cause of a failed interface call, from what is on disk. Pure.
///
/// `code`: what the call answered (0 for success without an interface). `dxgidebug`: whether
/// `DXGIDebug.dll` can be found. `layers_file`: whether `d3d12SDKLayers.dll` is in the Agility
/// SDK folder (`None`: the program asks for no Agility SDK folder, so Windows' own runtime is in
/// use and its layer is the optional feature's too). Only 0x887A002D has a known cause here.
pub(crate) fn missing(code: i32, dxgidebug: bool, layers_file: Option<bool>) -> Option<Missing> {
    if code != SDK_COMPONENT_MISSING {
        return None;
    }
    match (dxgidebug, layers_file) {
        (false, _) => Some(Missing::GraphicsTools),
        (true, Some(false)) => Some(Missing::LayersFile),
        (true, Some(true) | None) => None,
    }
}

/// The folder the D3D12 loader takes the Agility SDK from: `D3D12SDKPath` (relative to the
/// program, as Windows reads it) joined to the program's folder. Pure.
pub(crate) fn sdk_folder(exe_dir: &Path, sdk_path: &str) -> PathBuf {
    let trimmed = sdk_path.trim_start_matches(".\\").trim_start_matches("./");
    let trimmed = trimmed.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() || trimmed == "." { exe_dir.to_path_buf() } else { exe_dir.join(trimmed) }
}

/// What the program asks the D3D12 loader for: its exports `D3D12SDKVersion` and
/// `D3D12SDKPath`, read as Windows reads them (`None`: no such exports, Windows' own runtime).
#[cfg(windows)]
pub(crate) fn requested() -> Option<(u32, String)> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    // SAFETY: the main module's own exports; `D3D12SDKVersion` is a `u32` and `D3D12SDKPath` a
    // pointer to a NUL-terminated string (apps/cmac `agility.rs`), both static for the process.
    unsafe {
        let main = GetModuleHandleW(std::ptr::null());
        if main.is_null() {
            return None;
        }
        let version = GetProcAddress(main, c"D3D12SDKVersion".as_ptr().cast())?;
        let path = GetProcAddress(main, c"D3D12SDKPath".as_ptr().cast())?;
        let version = *(version as *const u32);
        let text = *(path as *const *const std::ffi::c_char);
        if text.is_null() {
            return None;
        }
        Some((version, std::ffi::CStr::from_ptr(text).to_string_lossy().into_owned()))
    }
}

#[cfg(not(windows))]
pub(crate) fn requested() -> Option<(u32, String)> {
    None
}

/// Whether `DXGIDebug.dll` can be found where the runtime looks: System32 (the optional
/// feature's place) or the program's folder.
#[cfg(windows)]
pub(crate) fn dxgidebug_present(exe_dir: Option<&Path>) -> bool {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 512];
    // SAFETY: a buffer of the length given.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let system = (n > 0 && n < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])));
    system.iter().map(PathBuf::as_path).chain(exe_dir).any(|d| d.join("DXGIDebug.dll").is_file())
}

#[cfg(not(windows))]
pub(crate) fn dxgidebug_present(_exe_dir: Option<&Path>) -> bool {
    false
}

/// The file a loaded module came from (`None`: not loaded).
#[cfg(windows)]
pub(crate) fn module_path(name: &std::ffi::CStr) -> Option<PathBuf> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleA};
    // SAFETY: a NUL-terminated name; a buffer of the length given.
    unsafe {
        let module = GetModuleHandleA(name.as_ptr().cast());
        if module.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let n = GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) as usize;
        (n > 0 && n < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])))
    }
}

#[cfg(not(windows))]
pub(crate) fn module_path(_name: &std::ffi::CStr) -> Option<PathBuf> {
    None
}

/// What was looked at around the interface call, for the log.
pub(crate) struct Seen {
    /// The Agility SDK version and folder asked for (`None`: Windows' own runtime).
    pub(crate) sdk: Option<(u32, PathBuf)>,
    /// Whether `d3d12SDKLayers.dll` is in that folder.
    pub(crate) layers_file: Option<bool>,
    pub(crate) dxgidebug: bool,
}

/// Reads what [`missing`] decides on, before the interface call.
pub(crate) fn look() -> Seen {
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let sdk = requested().and_then(|(v, p)| exe_dir.as_deref().map(|d| (v, sdk_folder(d, &p))));
    let layers_file = sdk.as_ref().map(|(_, folder)| folder.join("d3d12SDKLayers.dll").is_file());
    Seen { sdk, layers_file, dxgidebug: dxgidebug_present(exe_dir.as_deref()) }
}

impl Seen {
    /// What [`look`] read, settled by the runtime the call really loaded (review, 2026-12-27):
    /// the Agility SDK folder counts as in use only when `core` (the loaded `D3D12Core.dll`)
    /// lies in it. apps/cmac's `agility::choose()` keeps the `.\D3D12\` export when it picks
    /// Windows' own runtime (`CMAC_AGILITY=0`, or no SDK `D3D12Core.dll` there), so the export
    /// alone does not say which runtime runs. Otherwise the folder and its layer file are left
    /// out (`None`), and [`missing`] does not blame a file that runtime never reads. Pure.
    pub(crate) fn settled(self, core: Option<&Path>) -> Seen {
        let in_use = match (&self.sdk, core.and_then(Path::parent)) {
            (Some((_, folder)), Some(core_dir)) => same_dir(folder, core_dir),
            _ => false,
        };
        if in_use { self } else { Seen { sdk: None, layers_file: None, dxgidebug: self.dxgidebug } }
    }
}

/// Whether two folders are one, as Windows names them (case and trailing separators aside). Pure.
fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

/// The log line's text for the paths used, after the interface call. Pure.
pub(crate) fn paths_text(seen: &Seen, core: Option<&Path>, layers: Option<&Path>) -> String {
    let sdk = match &seen.sdk {
        Some((v, folder)) => format!("Agility SDK {v} from {}", folder.display()),
        None => "Windows' own runtime (no Agility SDK folder in use)".to_owned(),
    };
    let shown = |p: Option<&Path>| p.map_or_else(|| "not loaded".to_owned(), |p| p.display().to_string());
    format!(
        "{sdk}; D3D12Core.dll {}; d3d12SDKLayers.dll {} (in the folder: {}); DXGIDebug.dll {}",
        shown(core),
        shown(layers),
        match seen.layers_file {
            Some(true) => "yes",
            Some(false) => "no",
            None => "-",
        },
        if seen.dxgidebug { "found" } else { "not found (Graphics Tools not installed)" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_missing_without_dxgidebug_is_the_optional_feature() {
        assert_eq!(missing(SDK_COMPONENT_MISSING, false, Some(true)), Some(Missing::GraphicsTools));
        assert_eq!(missing(SDK_COMPONENT_MISSING, false, None), Some(Missing::GraphicsTools));
        assert_eq!(missing(SDK_COMPONENT_MISSING, false, Some(false)), Some(Missing::GraphicsTools));
    }

    #[test]
    fn component_missing_with_dxgidebug_and_no_layers_file_is_the_file() {
        assert_eq!(missing(SDK_COMPONENT_MISSING, true, Some(false)), Some(Missing::LayersFile));
    }

    #[test]
    fn no_known_cause_otherwise() {
        assert_eq!(missing(SDK_COMPONENT_MISSING, true, Some(true)), None);
        assert_eq!(missing(SDK_COMPONENT_MISSING, true, None), None);
        assert_eq!(missing(0, false, Some(false)), None);
        assert_eq!(missing(0x8000_4002u32 as i32, false, Some(false)), None);
    }

    #[test]
    fn the_sdk_folder_is_relative_to_the_program() {
        let exe = Path::new(r"C:\x\engine");
        assert_eq!(sdk_folder(exe, ".\\D3D12\\"), exe.join("D3D12"));
        assert_eq!(sdk_folder(exe, ".\\D3D12-preview\\"), exe.join("D3D12-preview"));
        assert_eq!(sdk_folder(exe, "D3D12/"), exe.join("D3D12"));
        assert_eq!(sdk_folder(exe, ".\\"), exe.to_path_buf());
        assert_eq!(sdk_folder(exe, ""), exe.to_path_buf());
    }

    fn seen(folder: &str) -> Seen {
        Seen { sdk: Some((616, PathBuf::from(folder))), layers_file: Some(false), dxgidebug: true }
    }

    #[test]
    fn the_sdk_folder_counts_only_when_its_core_is_loaded() {
        let s = seen(r"C:\x\engine\D3D12").settled(Some(Path::new(r"C:\x\engine\D3D12\D3D12Core.dll")));
        assert_eq!(s.sdk, Some((616, PathBuf::from(r"C:\x\engine\D3D12"))));
        assert_eq!(s.layers_file, Some(false));
        let s = seen(r"C:\x\engine\D3D12\").settled(Some(Path::new(r"c:\X\Engine\d3d12\D3D12Core.dll")));
        assert!(s.sdk.is_some(), "case and a trailing separator aside, one folder");
    }

    #[test]
    fn windows_own_runtime_leaves_the_sdk_folder_out() {
        let s = seen(r"C:\x\engine\D3D12").settled(Some(Path::new(r"C:\Windows\System32\D3D12Core.dll")));
        assert_eq!((s.sdk, s.layers_file, s.dxgidebug), (None, None, true));
        // The unused folder's missing layer file is not blamed.
        assert_eq!(missing(SDK_COMPONENT_MISSING, s.dxgidebug, s.layers_file), None);
        let s = seen(r"C:\x\engine\D3D12").settled(None);
        assert_eq!((s.sdk, s.layers_file), (None, None));
    }

    #[test]
    fn the_words_are_distinct() {
        assert_ne!(Missing::GraphicsTools.word(), Missing::LayersFile.word());
    }

    #[test]
    fn a_test_binary_exports_no_agility_request() {
        // Test binaries are built without apps/cmac's `/EXPORT`s.
        assert_eq!(requested(), None);
    }
}
