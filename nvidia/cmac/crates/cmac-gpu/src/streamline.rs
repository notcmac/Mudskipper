//! Streamline's helpers that DLSS 5 neural rendering (`crate::dlss::nr`)
//! needs: the Authenticode check that a DLL is signed by a named signer;
//! the third-party MFG Unlocker's place and whether it is resident (loaded
//! by `apps/cmac` `mods.rs` before the device); and the DLSS INT8 runtime
//! for RTX 20 and 30 cards, loaded before NGX or Streamline start.
//!
//! From vodka 0.7.7 (skuza-oss/vodka, GPL-3.0-or-later,
//! `crates/larp-gpu/src/streamline.rs`: `load_mfg_unlocker`,
//! `mfg_unlocker_loaded`, `load_dlss_int8` and their helpers), 2026-12-19;
//! vodka's `LARP_*` switches are cmac's `CMAC_*` here.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid(u32, u16, u16, [u8; 8]);

// ---- whether Streamline is started ---------------------------------------

/// Why Streamline is not started this run though it is the backend of frame
/// generation (`crate::slfg::init` asks once, before the device); `None`: it
/// is. `CMAC_SL_PRELOAD`:
///
/// - unset: started for every run of the game, frame generation on or off, so
///   that F1 can turn it on in the middle of a game; not for a preparation
///   run (`CMAC_PRELOAD`), which shows nothing and leaves;
/// - `0`: not started either where frame generation is off when the game
///   starts. Turning it on then needs a restart, which F1's status says;
/// - `1`: always started, the preparation run too, as before 2026-12-22.
///
/// The MFG Unlocker and the DLSS INT8 runtime's own frame generation both sit
/// on Streamline and always get it in a run of the game.
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0 e64bf0c,
/// `crates/larp-gpu/src/streamline.rs` `preload_requested` and
/// `skip_for_fg_off`, which vodka adapted from larp-more-better v0.8.0
/// (b72e757d06, GPL-3.0-or-later). There the skip is the default; here it is
/// asked for, because this tree's F1 row turns frame generation on without a
/// restart.
pub(crate) fn start_skipped() -> Option<&'static str> {
    let value = |name: &str| std::env::var(name).ok();
    let skipped = skip_start(
        value("CMAC_SL_PRELOAD").as_deref(),
        value("CMAC_PRELOAD").as_deref(),
        crate::dlssfg::asked_count() != 0,
        mfg_unlocker_resident() || dlss_int8_takes_frame_generation(),
    );
    tracing::info!(
        CMAC_SL_PRELOAD = value("CMAC_SL_PRELOAD").as_deref().unwrap_or("not set"),
        started = skipped.is_none(),
        "Streamline at the start"
    );
    skipped
}

/// [`start_skipped`] for the two switches' values, whether frames are asked
/// for at the start, and whether something else here needs Streamline.
fn skip_start(preload: Option<&str>, preparation: Option<&str>, asked: bool, needed: bool) -> Option<&'static str> {
    let word = |value: Option<&str>, words: &[&str]| {
        value.map(str::trim).is_some_and(|v| words.iter().any(|w| v.eq_ignore_ascii_case(w)))
    };
    let on = ["1", "on", "true", "yes"];
    if word(preload, &on) {
        return None;
    }
    // (The words `CMAC_PRELOAD` is read by: `crate::pipeline`'s `preload_asked`.)
    if word(preparation, &on) {
        return Some("not started, this run only prepares pipelines and shows no frame");
    }
    if word(preload, &["0", "off", "false", "no"]) && !asked && !needed {
        return Some(
            "not started, frame generation was off when the game started (CMAC_SL_PRELOAD=0); \
             leave it on and start the game again",
        );
    }
    None
}

#[cfg(test)]
#[test]
fn streamline_starts_unless_nothing_of_the_run_can_use_it() {
    // As before in every run of the game: the default needs no restart for F1's row.
    for (asked, needed) in [(false, false), (true, false), (false, true), (true, true)] {
        assert_eq!(skip_start(None, None, asked, needed), None);
        assert_eq!(skip_start(Some("maybe"), None, asked, needed), None, "an unknown word changes nothing");
        assert_eq!(skip_start(Some("1"), Some("1"), asked, needed), None, "always, when asked");
        assert!(skip_start(None, Some("1"), asked, needed).is_some(), "a preparation run");
        // `0 `, which cmd keeps in `set CMAC_PRELOAD=0 && ...`, is a run of the game.
        assert_eq!(skip_start(None, Some("0 "), asked, needed), None);
        // Asked to be left out: only with frame generation off and nothing else on it.
        assert_eq!(skip_start(Some(" Off "), None, asked, needed).is_some(), !asked && !needed);
    }
}

// ---- MFG Unlocker -------------------------------------------------------

/// The MFG Unlocker's DLL is loaded ([`note_mfg_unlocker_loaded`]).
static MFG_UNLOCKER_LOADED: AtomicBool = AtomicBool::new(false);

/// Said by whoever loaded the MFG Unlocker's DLL (`apps/cmac` `mods.rs`).
pub fn note_mfg_unlocker_loaded() {
    MFG_UNLOCKER_LOADED.store(true, Relaxed);
}

/// Raw residency, independent of the generated-frame multiplier policy
/// (vodka's `mfg_unlocker_resident`).
pub(crate) fn mfg_unlocker_resident() -> bool {
    MFG_UNLOCKER_LOADED.load(Relaxed)
}

/// The DLSS INT8 DLL was loaded with its frame generation part.
static DLSS_INT8_FG_LOADED: AtomicBool = AtomicBool::new(false);

/// Whether an unlocker (the MFG Unlocker or DLSS INT8's frame generation)
/// makes DLSS-G run here; false for the card's own (vodka v0.9.0, 2026-12-22,
/// for Reflex's sleep: `crate::reflex`).
pub(crate) fn dlss_fg_unlocker_active() -> bool {
    mfg_unlocker_resident() || DLSS_INT8_FG_LOADED.load(Relaxed)
}

fn unlocker_multiplier(resident: bool, most: Option<&str>) -> bool {
    resident && most.map(str::trim) != Some("1")
}

/// Whether the MFG Unlocker is loaded: it changes the generated-frame count
/// inside DLSS-G, while Streamline still reports the card's own most (one on
/// RTX 20/30/40), so `crate::slfg` does not hold to that most. A count
/// DLSS-G refuses is still stepped down. `CMAC_MFG_STREAMLINE_MOST=1` holds
/// to Streamline's most anyway (vodka #198).
pub(crate) fn mfg_unlocker_loaded() -> bool {
    unlocker_multiplier(mfg_unlocker_resident(), std::env::var("CMAC_MFG_STREAMLINE_MOST").ok().as_deref())
}

/// The unlocker's file names: Universal MFG-Unlocker 1.7's, then the older
/// `winmm.dll` proxy's.
const MFG_NAMES: [&str; 2] = ["MFGUnlocker.dll", "winmm.dll"];

/// Where the MFG Unlocker is: the first of `CMAC_MFG_UNLOCKER_DIR` (the
/// Mudskipper launcher names its Ready Check's copy there; 2026-12-19),
/// `mfg\` beside `cmac.exe` and beside its folder, `%LOCALAPPDATA%\cmac\mfg`,
/// `%LOCALAPPDATA%\darner\mfg` and `%LOCALAPPDATA%\mudskipper\components\mfg`
/// that holds one of [`MFG_NAMES`]. `CMAC_MFG_UNLOCKER_DLL` is not read here
/// (`mods.rs` takes it first).
pub fn mfg_unlocker_path() -> Option<PathBuf> {
    let mut folders: Vec<PathBuf> = cmac_core::config::env_path("CMAC_MFG_UNLOCKER_DIR").into_iter().collect();
    if let Some(bin) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(std::path::Path::to_path_buf)) {
        folders.push(bin.join("mfg"));
        if let Some(root) = bin.parent() {
            folders.push(root.join("mfg"));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        folders.push(local.join("cmac").join("mfg"));
        folders.push(local.join("darner").join("mfg"));
        folders.push(local.join("mudskipper").join("components").join("mfg"));
    }
    folders.into_iter().flat_map(|dir| MFG_NAMES.map(|name| dir.join(name))).find(|p| p.is_file())
}

/// Why the MFG Unlocker is not loaded this run, if it is not to be: it
/// works with Streamline's frame generation (vodka loads it only with
/// Streamline there), and not beside the DLSS INT8 runtime's own frame
/// generation, which hooks NGX too (the two crash together; vodka).
pub fn mfg_unlocker_refused() -> Option<&'static str> {
    if dlss_int8_takes_frame_generation() {
        Some("DLSS INT8 provides frame generation (the two crash together; CMAC_DLSS_INT8_FG)")
    } else if !crate::slfg::backend_streamline() {
        Some("it works with Streamline's frame generation (F1 > Upscaling > frame generation backend: Streamline)")
    } else {
        None
    }
}

// ---- DLSS INT8 ----------------------------------------------------------

/// The INT8 runtime's model and precision for each `CMAC_DLSS_INT8` value
/// (vodka's `dlss_int8_modes`): `None` off, `Err` a value it does not know.
fn dlss_int8_modes(value: &str) -> Result<Option<(&'static str, &'static str)>, ()> {
    let modes = match value.trim().to_ascii_lowercase().as_str() {
        "" | "off" | "0" => return Ok(None),
        "auto-precision" | "auto-int8" => ("Auto-INT8", "Mixed"),
        "auto-performance" | "auto-perf" => ("Auto-PERF", "Performance"),
        "m-int8" | "preset-m-precision" => ("M-INT8", "Mixed"),
        "m-perf" | "preset-m-performance" => ("M-PERF", "Performance"),
        "l-int8" | "preset-l-precision" => ("L-INT8", "Mixed"),
        "l-perf" | "preset-l-performance" => ("L-PERF", "Performance"),
        _ => return Err(()),
    };
    Ok(Some(modes))
}

/// The INT8 package's own DLSS frame generation for RTX 20/30
/// (`[General] Enabled=1`), in place of the MFG Unlocker. The two both hook
/// NGX and cannot share a process (vodka: sl.common's NGX init fails,
/// Streamline unloads its plugins and a stale callback crashes the first
/// DLSS call). So when both are asked for, the package does frame generation
/// and the Unlocker is not loaded. `CMAC_DLSS_INT8_FG=1`/`0` overrides that.
fn dlss_int8_fg() -> bool {
    int8_fg_for(std::env::var("CMAC_DLSS_INT8_FG").ok().as_deref(), std::env::var("CMAC_MFG_UNLOCKER").ok().as_deref())
}

fn int8_fg_for(fg: Option<&str>, unlocker: Option<&str>) -> bool {
    match fg.map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => unlocker.is_some_and(|v| v.trim() == "1"),
    }
}

/// Whether `CMAC_DLSS_INT8` asks for a mode (the runtime will be loaded).
pub fn dlss_int8_wanted() -> bool {
    std::env::var("CMAC_DLSS_INT8").ok().is_some_and(|v| matches!(dlss_int8_modes(&v), Ok(Some(_))))
}

/// Whether the INT8 runtime will do DLSS frame generation this run.
pub fn dlss_int8_takes_frame_generation() -> bool {
    dlss_int8_wanted() && dlss_int8_fg()
}

/// The INT8 runtime's folder: `CMAC_DLSS_INT8_DIR`, else `dlss-int8` beside
/// `cmac.exe`.
pub fn dlss_int8_dir() -> Option<PathBuf> {
    cmac_core::config::env_path("CMAC_DLSS_INT8_DIR")
        .or_else(|| std::env::current_exe().ok().map(|exe| exe.with_file_name("dlss-int8")))
}

/// Whether the INT8 runtime's two DLLs are in `dir`.
pub fn dlss_int8_present(dir: &std::path::Path) -> bool {
    dir.join("dlssg_sm86.dll").is_file() && dir.join("dlssg_sm86").join("backend").join("sm86_backend.dll").is_file()
}

fn dlss_int8_ini(sr_mode: &str, rr_mode: &str, fg: bool) -> String {
    let enabled = u8::from(fg);
    format!(
        "; Generated by CMAC from CMAC_DLSS_INT8\n\
         [General]\nEnabled={enabled}\n\n\
         [SuperResolution]\nMode={sr_mode}\n\n\
         [RayReconstruction]\nMode={rr_mode}\n\n\
         [Logging]\nLevel=2\nDirectory=dlssg_sm86\\logs\n"
    )
}

/// Loads the INT8 runtime asked for by `CMAC_DLSS_INT8` for the rest of the
/// run, its settings written beside it first. It must be loaded before NGX
/// or Streamline start: `crate::dlss::prepare` and `crate::slfg::init` call
/// this first (once).
pub(crate) fn load_dlss_int8() {
    static LOAD: std::sync::Once = std::sync::Once::new();
    LOAD.call_once(|| {
        let Some(value) = std::env::var_os("CMAC_DLSS_INT8") else { return };
        let (sr_mode, rr_mode) = match value.to_str().ok_or(()).and_then(dlss_int8_modes) {
            Ok(Some(modes)) => modes,
            Ok(None) => return,
            Err(()) => {
                tracing::warn!(?value, "DLSS INT8: unrecognized CMAC_DLSS_INT8 mode");
                return;
            }
        };
        let Some(dir) = dlss_int8_dir().and_then(|d| std::path::absolute(d).ok()) else {
            tracing::warn!("DLSS INT8: could not resolve the runtime directory");
            return;
        };
        if !dlss_int8_present(&dir) {
            tracing::warn!(
                directory = %dir.display(),
                "DLSS INT8: install the DLSS INT8 runtime (Ready Check > Components) or point CMAC_DLSS_INT8_DIR to it"
            );
            return;
        }
        let fg = dlss_int8_fg();
        let ini = dir.join("dlssg_sm86.ini");
        if let Err(error) = std::fs::write(&ini, dlss_int8_ini(sr_mode, rr_mode, fg)) {
            tracing::warn!(path = %ini.display(), %error, "DLSS INT8: could not write the runtime configuration");
            return;
        }
        let dll = dir.join("dlssg_sm86.dll");
        let name = wide(dll.as_os_str());
        // SAFETY: a terminated, absolute path to the explicitly enabled runtime DLL.
        let module = unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryW(name.as_ptr()) };
        if module.is_null() {
            let error = std::io::Error::last_os_error();
            tracing::warn!(path = %dll.display(), %error, "DLSS INT8: could not load the DLL");
        } else {
            DLSS_INT8_FG_LOADED.store(fg, Relaxed);
            tracing::info!(path = %dll.display(), sr_mode, rr_mode, frame_generation = fg, "DLSS INT8: DLL loaded");
        }
    });
}

/// [`verify_signature`], and that the certificate `path` is signed with is
/// issued to `signer` (its subject's simple display name, the name Windows
/// shows under Digital Signatures): a valid signature of anyone else's is
/// refused.
pub(crate) fn verify_signed_by(path: &std::path::Path, signer: &str) -> Result<(), String> {
    verify(path, Some(signer))
}

fn verify(path: &std::path::Path, signer: Option<&str>) -> Result<(), String> {
    #[repr(C)]
    struct FileInfo {
        size: u32,
        path: *const u16,
        file: *mut c_void,
        subject: *const Guid,
    }
    #[repr(C)]
    struct TrustData {
        size: u32,
        policy_callback_data: *mut c_void,
        sip_client_data: *mut c_void,
        ui_choice: u32,
        revocation_checks: u32,
        union_choice: u32,
        file: *mut FileInfo,
        state_action: u32,
        state_data: *mut c_void,
        url_reference: *const u16,
        provider_flags: u32,
        ui_context: u32,
        signature_settings: *mut c_void,
    }
    /// The start of `CRYPT_PROVIDER_CERT` (`wintrust.h`): what is read of it.
    #[repr(C)]
    struct ProviderCert {
        size: u32,
        cert: *const c_void,
    }
    #[link(name = "wintrust")]
    unsafe extern "system" {
        fn WinVerifyTrust(window: *mut c_void, action: *const Guid, data: *mut TrustData) -> i32;
        fn WTHelperProvDataFromStateData(state: *mut c_void) -> *mut c_void;
        fn WTHelperGetProvSignerFromChain(
            provider: *mut c_void,
            signer: u32,
            counter_signer: i32,
            counter: u32,
        ) -> *mut c_void;
        fn WTHelperGetProvCertFromChain(signer: *mut c_void, cert: u32) -> *mut ProviderCert;
    }
    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CertGetNameStringW(
            cert: *const c_void,
            kind: u32,
            flags: u32,
            kind_parameter: *const c_void,
            name: *mut u16,
            length: u32,
        ) -> u32;
    }
    /// `CERT_NAME_SIMPLE_DISPLAY_TYPE`.
    const SIMPLE_DISPLAY: u32 = 4;
    const GENERIC_VERIFY_V2: Guid = Guid(0x00aac56b, 0xcd44, 0x11d0, [0x8c, 0xc2, 0x00, 0xc0, 0x4f, 0xc2, 0x95, 0xee]);
    let name = wide(path.as_os_str());
    let mut file = FileInfo { size: size_of::<FileInfo>() as u32, path: name.as_ptr(), file: std::ptr::null_mut(), subject: std::ptr::null() };
    let mut data = TrustData {
        size: size_of::<TrustData>() as u32,
        policy_callback_data: std::ptr::null_mut(),
        sip_client_data: std::ptr::null_mut(),
        ui_choice: 2,        // WTD_UI_NONE
        revocation_checks: 0, // WTD_REVOKE_NONE
        union_choice: 1,     // WTD_CHOICE_FILE
        file: &mut file,
        state_action: 1, // WTD_STATEACTION_VERIFY
        state_data: std::ptr::null_mut(),
        url_reference: std::ptr::null(),
        // NR verification must stay offline, including chain retrieval.
        // Preserve Streamline's existing policy for its own components.
        provider_flags: if signer.is_some() { 0x1010 } else { 0x10 }, // WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE
        ui_context: 0,
        signature_settings: std::ptr::null_mut(),
    };
    // SAFETY: structures of the layouts `wintrust.h` gives, alive for the
    // calls; the signer's certificate is read from the verification's
    // state while it is open (the first certificate of the first signer's
    // chain is the one it signed with), and the state is closed again.
    let (status, signed_by) = unsafe {
        let status = WinVerifyTrust(std::ptr::null_mut(), &GENERIC_VERIFY_V2, &mut data);
        let signed_by = if status == 0 && signer.is_some() {
            let provider = WTHelperProvDataFromStateData(data.state_data);
            let first = if provider.is_null() {
                std::ptr::null_mut()
            } else {
                WTHelperGetProvSignerFromChain(provider, 0, 0, 0)
            };
            let cert = if first.is_null() {
                std::ptr::null_mut()
            } else {
                WTHelperGetProvCertFromChain(first, 0)
            };
            if cert.is_null() || (*cert).cert.is_null() {
                None
            } else {
                let mut name = [0u16; 256];
                let length = CertGetNameStringW(
                    (*cert).cert,
                    SIMPLE_DISPLAY,
                    0,
                    std::ptr::null(),
                    name.as_mut_ptr(),
                    name.len() as u32,
                );
                // The count includes the terminating null; 1 is no name.
                (length > 1).then(|| String::from_utf16_lossy(&name[..length as usize - 1]))
            }
        } else {
            None
        };
        data.state_action = 2; // WTD_STATEACTION_CLOSE
        WinVerifyTrust(std::ptr::null_mut(), &GENERIC_VERIFY_V2, &mut data);
        (status, signed_by)
    };
    if status != 0 {
        return Err(format!("{} is not validly signed (WinVerifyTrust {:#010x})", path.display(), status as u32));
    }
    match (signer, signed_by) {
        (None, _) => Ok(()),
        (Some(wanted), Some(name)) if name == wanted => Ok(()),
        (Some(wanted), Some(name)) => {
            Err(format!("{} is signed by {name}, not {wanted}", path.display()))
        }
        (Some(wanted), None) => Err(format!(
            "{}: who signed it could not be read (wanted {wanted})",
            path.display()
        )),
    }
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// vodka's #198: the unlocker lifts Streamline's most unless told not to.
    #[test]
    fn the_unlocker_lifts_streamlines_most_unless_held() {
        assert!(unlocker_multiplier(true, None));
        assert!(unlocker_multiplier(true, Some("0")));
        assert!(!unlocker_multiplier(true, Some(" 1 ")));
        assert!(!unlocker_multiplier(false, None));
    }

    /// vodka's INT8 modes by the launcher's words, and off.
    #[test]
    fn int8_modes_are_vodkas() {
        assert_eq!(dlss_int8_modes("off"), Ok(None));
        assert_eq!(dlss_int8_modes(""), Ok(None));
        assert_eq!(dlss_int8_modes("auto-precision"), Ok(Some(("Auto-INT8", "Mixed"))));
        assert_eq!(dlss_int8_modes("M-PERF"), Ok(Some(("M-PERF", "Performance"))));
        assert_eq!(dlss_int8_modes("l-int8"), Ok(Some(("L-INT8", "Mixed"))));
        assert_eq!(dlss_int8_modes("fast"), Err(()));
    }

    /// The INT8 runtime does frame generation where the unlocker was asked
    /// for, unless `CMAC_DLSS_INT8_FG` says otherwise; its settings file says so.
    #[test]
    fn int8_takes_frame_generation_in_place_of_the_unlocker() {
        assert!(int8_fg_for(None, Some("1")));
        assert!(!int8_fg_for(None, None));
        assert!(!int8_fg_for(Some("0"), Some("1")));
        assert!(int8_fg_for(Some("1"), None));
        let ini = dlss_int8_ini("M-INT8", "Mixed", true);
        assert!(ini.contains("[General]\nEnabled=1\n") && ini.contains("[SuperResolution]\nMode=M-INT8\n"), "{ini}");
        assert!(ini.contains("[RayReconstruction]\nMode=Mixed\n") && dlss_int8_ini("L-PERF", "Performance", false).contains("Enabled=0"));
    }

    #[test]
    fn int8_needs_both_of_its_dlls() {
        let dir = std::env::temp_dir().join(format!("cmac-int8-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!dlss_int8_present(&dir));
        std::fs::write(dir.join("dlssg_sm86.dll"), b"x").unwrap();
        assert!(!dlss_int8_present(&dir));
        let backend = dir.join("dlssg_sm86").join("backend");
        std::fs::create_dir_all(&backend).unwrap();
        std::fs::write(backend.join("sm86_backend.dll"), b"x").unwrap();
        assert!(dlss_int8_present(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}