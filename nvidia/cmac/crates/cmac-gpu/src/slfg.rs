//! DLSS Frame Generation and Reflex through NVIDIA Streamline: the second
//! frame generation backend, ported from Darner (`darner-gpu::streamline`,
//! its Linux/NVIDIA fork "ultimate"), where it is the path that shows
//! generated frames under Proton.
//!
//! `CMAC_FG_BACKEND` picks the backend of DLSS frame generation:
//!
//! - `streamline` (opt-in, never the default): Streamline's `sl.interposer.dll`
//!   and its plugins (`sl.dlss_g.dll`, `sl.reflex.dll`, `sl.pcl.dll`,
//!   `sl.common.dll`, `nvngx_dlssg.dll`) are loaded from a folder
//!   ([`dir`]) when the host device is made; the direct queue is made through
//!   Streamline's device proxy and the swap chain through its DXGI factory
//!   proxy, so the swap chain is Streamline's and DLSS-G generates and paces
//!   the frames itself at each of our presents. Every present is tagged with
//!   the copies of the frame's depth and motion vectors that
//!   [`crate::dlssfg`] takes at the title's upscaler dispatch, and with
//!   constants made from the same camera. Reflex's sleep and PCL markers
//!   ([`crate::reflex`]) go through Streamline (DLSS-G needs them).
//! - `ngx` (the default, on Windows and under Wine alike): cmac's own path, NGX's frame generation
//!   evaluated by the layer and paced by its own thread ([`crate::dlssfg`]).
//!
//! `CMAC_STREAMLINE_DIR` names the folder; without it the first of
//! `<exe>\streamline` and `<exe>\dlss` that
//! holds `sl.interposer.dll`. `CMAC_STREAMLINE_VERIFY=0` skips the
//! signature check of the interposer. `CMAC_STREAMLINE_LOG=<folder>`:
//! Streamline's own verbose log there. `CMAC_SL_BUFFERS` (2..8, default 4):
//! back buffers of the swap chain while Streamline owns it.
//!
//! How many frames are generated follows the layer's frame generation
//! setting (its menu: 2x to 6x), within what DLSS-G says this card gives.
//! Anything missing leaves our plain present as it was, with a warning.
//! Without `CMAC_FG_BACKEND=streamline` nothing of this module runs:
//! [`init`] is not called, nothing is loaded, and every hook in
//! `crate::host`, `crate::dlssfg` and `crate::reflex` sees it as off.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

pub(crate) mod abi;

use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
// 2026-12-15: adapt LarpCity #6897 (4499cc0, GPL-3.0-or-later).
mod samples;
pub(crate) use samples::reflex_latency_reports;
// 2026-12-22, from vodka v0.9.0: the picture without the interface, and DLSS-G taken up again.
pub(crate) mod interface;
pub(crate) mod panel;
mod rearm;

use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

const INTERPOSER: &str = "sl.interposer.dll";
/// The project id NGX is given (engine "custom", no NVIDIA application id).
const PROJECT_ID: &CStr = c"4e1b7a3c-52d9-4f60-8c2e-91a7d3b5f04c";
const ENGINE_VERSION: &CStr = c"cmac 0.1";
/// Frame generation wants viewport 0.
const VIEWPORT_FG: u32 = 0;
/// `D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE`: the state of rest of
/// the input copies of `crate::dlssfg`.
const INPUT_STATE: u32 = 0x40;

macro_rules! once {
    ($level:ident, $($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::$level!($($arg)*));
    }};
}

/// Whether DLSS frame generation goes through Streamline: only with
/// `CMAC_FG_BACKEND=streamline` (or `sl`). Unset or anything else: cmac's
/// own NGX path, on Windows and under Wine alike.
pub fn backend_streamline() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = asks_streamline(std::env::var_os("CMAC_FG_BACKEND").as_deref());
        if on {
            tracing::info!("frame generation: Streamline backend asked for (CMAC_FG_BACKEND=streamline)");
        }
        on
    })
}

/// `CMAC_FG_BACKEND` names Streamline (`streamline` or `sl`), as
/// [`cmac_core::switch::word`] reads it.
fn asks_streamline(value: Option<&std::ffi::OsStr>) -> bool {
    let backends = ["ngx", "streamline", "sl"];
    let backend = cmac_core::switch::word_in("CMAC_FG_BACKEND", value, &backends);
    matches!(backend, Some("streamline" | "sl"))
}
struct Library(windows_sys::Win32::Foundation::HMODULE);

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: this owns the reference LoadLibraryExW took.
        unsafe { windows_sys::Win32::Foundation::FreeLibrary(self.0) };
    }
}

// SAFETY: a module handle.
unsafe impl Send for Library {}
// SAFETY: as above.
unsafe impl Sync for Library {}

struct Sl {
    _library: Library,
    init: abi::SlInit,
    is_feature_supported: abi::SlIsFeatureSupported,
    set_tag_for_frame: abi::SlSetTagForFrame,
    get_feature_requirements: abi::SlGetFeatureRequirements,
    get_feature_version: abi::SlGetFeatureVersion,
    upgrade_interface: abi::SlUpgradeInterface,
    set_constants: abi::SlSetConstants,
    get_native_interface: abi::SlGetNativeInterface,
    get_feature_function: abi::SlGetFeatureFunction,
    get_new_frame_token: abi::SlGetNewFrameToken,
    set_d3d_device: abi::SlSetD3DDevice,
}

static SL: OnceLock<Sl> = OnceLock::new();

#[derive(Default)]
struct Functions {
    dlssg_set_options: Option<abi::SlDlssgSetOptions>,
    dlssg_get_state: Option<abi::SlDlssgGetState>,
    // 2026-12-15: optional readback for the driver trial.
    reflex_get_state: Option<abi::SlReflexGetState>,
    reflex_set_options: Option<abi::SlReflexSetOptions>,
    reflex_sleep: Option<abi::SlReflexSleep>,
    pcl_set_marker: Option<abi::SlPclSetMarker>,
}

static FUNCTIONS: OnceLock<Functions> = OnceLock::new();
/// slInit said DLSS-G and Reflex are supported on this adapter.
static SUPPORTED: AtomicBool = AtomicBool::new(false);
/// The device was handed over and the functions found.
static FG_READY: AtomicBool = AtomicBool::new(false);
static REFLEX_READY: AtomicBool = AtomicBool::new(false);
/// Our swap chain is Streamline's proxy.
static SWAP_CHAIN_PROXIED: AtomicBool = AtomicBool::new(false);
/// Why Streamline is not in, for the menu's status.
static WHY_NOT: OnceLock<String> = OnceLock::new();
/// The card Streamline's support was checked on ([`default_adapter`]).
static CHECKED_ON: OnceLock<windows::Win32::Foundation::LUID> = OnceLock::new();

struct Proxies {
    _device: ID3D12Device,
    queue: ID3D12CommandQueue,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Proxies {}
// SAFETY: as above.
unsafe impl Sync for Proxies {}

static PROXIES: OnceLock<Proxies> = OnceLock::new();

/// Frame generation through Streamline can run: device and swap chain are
/// its proxies.
pub(crate) fn live() -> bool {
    FG_READY.load(Acquire) && SWAP_CHAIN_PROXIED.load(Acquire)
}

/// The device was handed to Streamline for frame generation (its swap chain
/// is made through it when the presenter is made).
pub(crate) fn ready() -> bool {
    FG_READY.load(Acquire)
}

/// 2026-12-24. Whether our swap chain is Streamline's proxy only while frame generation is asked
/// for (`CMAC_SL_SWAP_CHAIN`: unset or `asked`), or in the whole run, as before (`always`).
///
/// Streamline's swap chain has a queue of its own: at each present the picture goes to it, and our
/// queue waits until it has been taken, with frame generation off too. Measured on an RTX 5070 Ti
/// (`CMAC_CARD_TIMES`): the card stood 0.35 ms after each present so, and 0.02 ms without it.
fn chain_when_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let value = std::env::var("CMAC_SL_SWAP_CHAIN").ok();
        let on = chain_when_asked_by(value.as_deref());
        tracing::info!(
            CMAC_SL_SWAP_CHAIN = value.as_deref().unwrap_or("not set"),
            "Streamline: our swap chain is its proxy {}",
            if on { "while frame generation is on, a plain one otherwise" } else { "always" }
        );
        on
    })
}

fn chain_when_asked_by(value: Option<&str>) -> bool {
    !value.is_some_and(|v| ["always", "1", "on"].iter().any(|w| v.trim().eq_ignore_ascii_case(w)))
}

/// Whether the swap chain is Streamline's proxy, or the next one made is to be.
pub(crate) fn owns_chain() -> bool {
    ready() && (SWAP_CHAIN_PROXIED.load(Acquire) || chain_wanted(chain_when_asked(), crate::dlssfg::asked_count()))
}

fn chain_wanted(when_asked: bool, asked: u32) -> bool {
    !when_asked || asked != 0
}

/// The presents in a row frame generation is off for before its swap chain is let go: a player who
/// steps through F1's choices passes "off" on the way.
const PRESENTS_OFF: u32 = 120;

/// Asked once at each present: whether the swap chain that stands is of the other kind than frame
/// generation, on or off, calls for, and is to be made again now.
pub(crate) fn chain_to_change() -> bool {
    static OFF_FOR: AtomicU32 = AtomicU32::new(0);
    if !ready() || !chain_when_asked() {
        return false;
    }
    let off_for = if crate::dlssfg::asked_count() != 0 { 0 } else { OFF_FOR.load(Relaxed).saturating_add(1) };
    OFF_FOR.store(off_for, Relaxed);
    changes(SWAP_CHAIN_PROXIED.load(Acquire), off_for)
}

/// [`chain_to_change`] for the chain that stands (`proxied`) and the presents in a row frame
/// generation has been off for.
fn changes(proxied: bool, off_for: u32) -> bool {
    if proxied { off_for >= PRESENTS_OFF } else { off_for == 0 }
}

/// Diagnostics builds, for a test without a hand on F1: `CMAC_FG_FLIP_EVERY=<presents>` turns frame
/// generation on and off by itself, each time after that many presents.
#[cfg(feature = "diagnostics")]
pub(crate) fn flip_for_a_test() {
    static EVERY: OnceLock<Option<u32>> = OnceLock::new();
    static PRESENTED: AtomicU32 = AtomicU32::new(0);
    let every = EVERY.get_or_init(|| std::env::var("CMAC_FG_FLIP_EVERY").ok()?.trim().parse().ok().filter(|n| *n > 0));
    if let Some(every) = every
        && PRESENTED.fetch_add(1, Relaxed) % every == every - 1
    {
        let on = crate::dlssfg::asked_count() == 0;
        tracing::info!(on, live = live(), "CMAC_FG_FLIP_EVERY: frame generation turned on or off");
        crate::dlssfg::ask(u32::from(on));
    }
}

/// Our swap chain is let go, or a plain one was made while frame generation is off: none of
/// Streamline's until [`swap_chain_made`] says so again. Frame generation stays ready.
pub(crate) fn chain_let_go() {
    SWAP_CHAIN_PROXIED.store(false, Release);
}

/// The device and its direct queue were made through Streamline's proxies
/// for frame generation at some point of this run, whether or not frame
/// generation through it is still ready: a swap chain made then gets no
/// queue of its own (`crate::present_queue`, 2026-12-22), as Streamline
/// knows the one queue it was given.
pub(crate) fn has_device() -> bool {
    PROXIES.get().is_some()
}

/// Reflex goes through Streamline ([`crate::reflex`]).
pub(crate) fn reflex_ready() -> bool {
    REFLEX_READY.load(Acquire)
}

/// The back buffers of a swap chain Streamline owns.
pub(crate) fn buffers() -> u32 {
    static N: OnceLock<u32> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("CMAC_SL_BUFFERS").ok().and_then(|v| v.trim().parse::<u32>().ok()).filter(|n| (2..=8).contains(n)).unwrap_or(4)
    })
}

/// The folder Streamline is loaded from: `CMAC_STREAMLINE_DIR`, else the
/// first of the usual places that holds the interposer.
pub fn dir() -> Option<PathBuf> {
    if let Some(v) = cmac_core::config::env_path("CMAC_STREAMLINE_DIR") {
        return Some(v);
    }
    let mut candidates = Vec::new();
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        candidates.push(exe_dir.join("streamline"));
        candidates.push(exe_dir.join("dlss"));
    }
    if let Some(dlss) = cmac_core::config::env_path("CMAC_DLSS_PATH") {
        candidates.push(dlss);
    }
    candidates.into_iter().find(|d| d.join(INTERPOSER).is_file())
}

/// Loads Streamline and asks for DLSS-G, Reflex and PCL; call once, before
/// the host device is made, and only with [`backend_streamline`] (the
/// caller checks; this checks again). Fails soft: logged, and the plain
/// present stays.
pub(crate) fn init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if !backend_streamline() {
            return;
        }
        // The DLSS INT8 runtime before Streamline starts NGX (vodka 0.7.7's
        // `init`, 2026-12-19).
        crate::streamline::load_dlss_int8();
        // (Not where nothing of this run could use it: vodka v0.9.0 e64bf0c, 2026-12-22.)
        if let Some(why) = crate::streamline::start_skipped() {
            tracing::info!("Streamline: {why}");
            let _ = WHY_NOT.set(why.into());
            return;
        }
        match load_and_init() {
            Ok(()) => {}
            Err(why) => {
                tracing::warn!("Streamline frame generation (CMAC_FG_BACKEND=streamline): {why}; cmac's own present stays");
                let _ = WHY_NOT.set(why);
            }
        }
    });
}

fn load_and_init() -> Result<(), String> {
    let dir = dir().ok_or_else(|| {
        format!("no {INTERPOSER} found (CMAC_STREAMLINE_DIR, <exe>\\streamline, <exe>\\dlss)")
    })?;
    let path = std::path::absolute(dir.join(INTERPOSER)).map_err(|e| e.to_string())?;
    if !path.is_file() {
        return Err(format!("no {INTERPOSER} in {}", dir.display()));
    }
    if std::env::var("CMAC_STREAMLINE_VERIFY").is_ok_and(|v| v.trim() == "0") {
        tracing::warn!("Streamline: the interposer's signature is not checked (CMAC_STREAMLINE_VERIFY=0)");
    } else {
        verify_signature(&path)?;
    }
    let loaded = load(&path)?;
    let _ = SL.set(loaded);
    let sl = SL.get().ok_or("Streamline was loaded twice")?;
    let (model, extra) = crate::dlss::search_folders();
    let dlss_dir = model.map(PathBuf::from).filter(|d| d.is_dir());
    let mut search_dirs = plugin_search_paths(&dir, dlss_dir.as_deref());
    // NGX keeps the folders of its first init, and Streamline's comes first:
    // DLSS 5's, Frame Warp's and Ray Reconstruction's folders go here too, or
    // NGX never finds their runtimes (`crate::dlss::search_folders`, 2026-12-19).
    for folder in extra.into_iter().map(PathBuf::from).filter(|d| d.is_dir()) {
        if !search_dirs.iter().any(|d| same_path(d, &folder)) {
            search_dirs.push(folder);
        }
    }
    let wide_dirs: Vec<Vec<u16>> = search_dirs.iter().map(|p| wide(p)).collect();
    let paths: Vec<*const u16> = wide_dirs.iter().map(|w| w.as_ptr()).collect();
    let log_dir = std::env::var_os("CMAC_STREAMLINE_LOG").filter(|v| !v.is_empty() && v != "0").map(PathBuf::from);
    let log_wide = log_dir.as_deref().map(wide);
    let features = [abi::FEATURE_DLSS_G, abi::FEATURE_REFLEX, abi::FEATURE_PCL];
    let preferences = abi::Preferences {
        base: abi::BaseStructure::new(abi::PREFERENCES, 1),
        show_console: false,
        log_level: if log_dir.is_some() { abi::LOG_VERBOSE } else { abi::LOG_DEFAULT },
        paths_to_plugins: paths.as_ptr(),
        num_paths_to_plugins: paths.len() as u32,
        path_to_logs_and_data: log_wide.as_ref().map_or(std::ptr::null(), |w| w.as_ptr()),
        allocate_callback: std::ptr::null(),
        release_callback: std::ptr::null(),
        log_message_callback: Some(log_message),
        // No downloads (OTA): only what is in the folder runs.
        flags: abi::DISABLE_CL_STATE_TRACKING
            | abi::DISABLE_DEBUG_TEXT
            | abi::USE_MANUAL_HOOKING
            | abi::USE_DXGI_FACTORY_PROXY
            | abi::USE_FRAME_BASED_RESOURCE_TAGGING,
        features_to_load: features.as_ptr(),
        num_features_to_load: features.len() as u32,
        application_id: 0,
        engine: abi::ENGINE_CUSTOM,
        engine_version: ENGINE_VERSION.as_ptr(),
        project_id: PROJECT_ID.as_ptr(),
        render_api: abi::RENDER_API_D3D12,
    };
    // SAFETY: a filled preferences structure; the library copies what it keeps.
    let code = unsafe { (sl.init)(&preferences, abi::SDK_VERSION) };
    if code != 0 {
        return Err(format!("slInit failed: {} ({code})", abi::result_name(code)));
    }
    let adapter = default_adapter();
    let luid = adapter.as_ref().map(|a| a.1);
    if let Some(luid) = luid {
        let _ = CHECKED_ON.set(luid);
    }
    let supported = |feature: u32, name: &str| -> bool {
        let Some(luid) = luid else { return false };
        let info = abi::AdapterInfo {
            base: abi::BaseStructure::new(abi::ADAPTER_INFO, 1),
            device_luid: std::ptr::from_ref(&luid).cast(),
            device_luid_size: size_of_val(&luid) as u32,
            vk_physical_device: std::ptr::null_mut(),
        };
        // SAFETY: an adapter description that lives through the call.
        let code = unsafe { (sl.is_feature_supported)(feature, &info) };
        let needs = requirements(sl, feature);
        if code == abi::RESULT_OK {
            tracing::info!(requirements = needs, "Streamline: {name} is supported on this GPU");
            true
        } else {
            tracing::warn!(requirements = needs, "Streamline: {name} is not supported here: {} ({code})", abi::result_name(code));
            false
        }
    };
    let framegen = supported(abi::FEATURE_DLSS_G, "DLSS Frame Generation");
    let reflex = supported(abi::FEATURE_REFLEX, "Reflex");
    tracing::info!(
        library = %path.display(),
        adapter = adapter.as_ref().map_or("?", |a| a.0.as_str()),
        framegen,
        reflex,
        "Streamline loaded (manual hooking, no downloads)"
    );
    if !(framegen && reflex) {
        return Err("DLSS Frame Generation or Reflex is not supported on this adapter (see above)".into());
    }
    SUPPORTED.store(true, Release);
    Ok(())
}

fn requirements(sl: &Sl, feature: u32) -> String {
    // SAFETY: plain data; pointers null, counts zero.
    let mut r: abi::FeatureRequirements = unsafe { std::mem::zeroed() };
    r.base = abi::BaseStructure::new(abi::FEATURE_REQUIREMENTS, 2);
    // SAFETY: a structure to fill.
    if unsafe { (sl.get_feature_requirements)(feature, &mut r) } != 0 {
        return "?".into();
    }
    format!(
        "OS {} (needs {}), driver {} (needs {}){}{}",
        r.os_version_detected,
        r.os_version_required,
        r.driver_version_detected,
        r.driver_version_required,
        if r.flags & abi::REQUIRES_HARDWARE_SCHEDULING != 0 { ", hardware GPU scheduling" } else { "" },
        if r.flags & abi::REQUIRES_VSYNC_OFF != 0 { ", v-sync off" } else { "" },
    )
}

/// The card the host device is made on first (`host::create_host_device`,
/// #852): the first hardware card of DXGI's high-performance order, else
/// DXGI's first card. On a hybrid laptop DXGI's first card is often the
/// integrated GPU, which Streamline was asked about before (#617).
fn default_adapter() -> Option<(String, windows::Win32::Foundation::LUID)> {
    // The adapter the host device is made on (`crate::adapter`).
    if let Some((adapter, name)) = crate::adapter::preferred()
        // SAFETY: a plain adapter query.
        && let Ok(desc) = unsafe { adapter.GetDesc1() }
    {
        return Some((name, desc.AdapterLuid));
    }
    // SAFETY: plain factory and adapter queries.
    unsafe {
        let mut listed = Vec::new();
        if let Ok(factory) = CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)) {
            // As in create_host_device: the order ends at the first error.
            while let Ok(adapter) = factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                listed.len() as u32,
                DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
            ) {
                listed.push(adapter.GetDesc1().ok());
            }
        }
        let desc = match first_tried(&listed) {
            // A card without a description is tried there too; it has no
            // LUID to check here.
            Some(at) => listed[at]?,
            None => CreateDXGIFactory1::<IDXGIFactory1>()
                .ok()?
                .EnumAdapters1(0)
                .ok()?
                .GetDesc1()
                .ok()?,
        };
        let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        Some((String::from_utf16_lossy(&desc.Description[..len]), desc.AdapterLuid))
    }
}

/// The place of the first card of `listed` that `create_host_device` tries:
/// not a software adapter (a card without a description is tried too).
fn first_tried(listed: &[Option<DXGI_ADAPTER_DESC1>]) -> Option<usize> {
    listed.iter().position(|desc| {
        desc.is_none_or(|desc| desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) == 0)
    })
}

/// Matches Streamline's per-present `setDynamicMFGParams failed` log line on
/// Wine/dxvk-nvapi, which lacks `NvAPI_D3D_SetReflexSync`.
fn is_wine_rsync_mfg_noise(text: &str) -> bool {
    text.contains("setDynamicMFGParams failed")
}

unsafe extern "C" fn log_message(kind: u32, message: *const c_char) {
    if message.is_null() {
        return;
    }
    // SAFETY: a NUL-terminated message for the call.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    let text = text.trim_end();
    // (Every plugin in the folder that was not asked for says so.)
    if text.contains("since it is was not requested by the host") {
        return;
    }
    if is_wine_rsync_mfg_noise(text) && crate::host::on_wine() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(
                target: "streamline",
                "{text} (suppressed on subsequent presents: Wine/dxvk-nvapi lacks NvAPI_D3D_SetReflexSync)"
            );
        });
        return;
    }
    static SAID: AtomicU64 = AtomicU64::new(0);
    match kind {
        abi::LOG_ERROR | abi::LOG_WARN => {
            // A bound: Streamline repeats itself every frame when unhappy.
            let n = SAID.fetch_add(1, Relaxed);
            if n < 200 || n.is_multiple_of(1000) {
                if kind == abi::LOG_ERROR {
                    tracing::error!(target: "streamline", "{text}");
                } else {
                    tracing::warn!(target: "streamline", "{text}");
                }
            }
        }
        _ => tracing::debug!(target: "streamline", "{text}"),
    }
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Plugin and NGX feature search folders passed to `slInit`: Streamline's own
/// folder always comes first (so Streamline loads its plugins from there),
/// followed by the DLSS model folder (`CMAC_DLSS_PATH` / `<exe>\dlss`) when
/// distinct. Streamline's `sl.common` forwards all `paths_to_plugins` entries
/// to `NVSDK_NGX_FeatureCommonInfo::PathListInfo` on `slSetD3DDevice`, so
/// omitting the DLSS folder causes cmac's subsequent NGX DLSS Super Resolution
/// init to fail with `0xBAD00004` (`FeatureNotFound`) unless `nvngx_dlss.dll`
/// is duplicated into `<exe>\streamline` (issue #1080).
fn plugin_search_paths(streamline_dir: &Path, dlss_dir: Option<&Path>) -> Vec<PathBuf> {
    let primary = std::path::absolute(streamline_dir).unwrap_or_else(|_| streamline_dir.to_path_buf());
    let mut dirs = vec![primary.clone()];
    if let Some(dlss) = dlss_dir {
        let secondary = std::path::absolute(dlss).unwrap_or_else(|_| dlss.to_path_buf());
        if !same_path(&primary, &secondary) {
            dirs.push(secondary);
        }
    }
    dirs
}

fn same_path(a: &Path, b: &Path) -> bool {
    if let (Ok(ca), Ok(cb)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        return ca == cb;
    }
    let norm = |p: &Path| {
        p.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .replace('/', "\\")
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

/// The interposer is NVIDIA's, by its Authenticode signature.
fn verify_signature(path: &Path) -> Result<(), String> {
    use windows_sys::Win32::Security::WinTrust::*;
    let file = wide(path);
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: file.as_ptr(),
        hFile: std::ptr::null_mut(),
        pgKnownSubject: std::ptr::null_mut(),
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: filled structures that live through both calls.
    let code = unsafe { WinVerifyTrust(std::ptr::null_mut(), &mut action, (&raw mut data).cast()) };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: as above; closes the state the first call opened.
    unsafe { WinVerifyTrust(std::ptr::null_mut(), &mut action, (&raw mut data).cast()) };
    if code == 0 {
        Ok(())
    } else {
        Err(format!(
            "{} is not validly signed ({:#x}; CMAC_STREAMLINE_VERIFY=0 skips the check)",
            path.display(),
            code as u32
        ))
    }
}

fn load(path: &Path) -> Result<Sl, String> {
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    let file = wide(path);
    // Its own folder and System32 only, never the current folder.
    // SAFETY: a NUL-terminated full path.
    let module =
        unsafe { LoadLibraryExW(file.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        return Err(format!("{INTERPOSER} did not load ({})", std::io::Error::last_os_error()));
    }
    let library = Library(module);
    let find = |name: &CStr| {
        // SAFETY: a loaded module and a NUL-terminated name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }
            .map(|f| f as *const c_void)
            .ok_or_else(|| format!("{INTERPOSER} has no {}", name.to_string_lossy()))
    };
    macro_rules! get {
        ($name:literal, $t:ty) => {
            // SAFETY: the export of that name has the header's signature.
            unsafe { std::mem::transmute::<*const c_void, $t>(find($name)?) }
        };
    }
    Ok(Sl {
        init: get!(c"slInit", abi::SlInit),
        is_feature_supported: get!(c"slIsFeatureSupported", abi::SlIsFeatureSupported),
        set_tag_for_frame: get!(c"slSetTagForFrame", abi::SlSetTagForFrame),
        get_feature_requirements: get!(c"slGetFeatureRequirements", abi::SlGetFeatureRequirements),
        get_feature_version: get!(c"slGetFeatureVersion", abi::SlGetFeatureVersion),
        upgrade_interface: get!(c"slUpgradeInterface", abi::SlUpgradeInterface),
        set_constants: get!(c"slSetConstants", abi::SlSetConstants),
        get_native_interface: get!(c"slGetNativeInterface", abi::SlGetNativeInterface),
        get_feature_function: get!(c"slGetFeatureFunction", abi::SlGetFeatureFunction),
        get_new_frame_token: get!(c"slGetNewFrameToken", abi::SlGetNewFrameToken),
        set_d3d_device: get!(c"slSetD3DDevice", abi::SlSetD3DDevice),
        _library: library,
    })
}

fn log_version(sl: &Sl, feature: u32, name: &str) {
    let mut version = abi::FeatureVersion {
        base: abi::BaseStructure::new(abi::FEATURE_VERSION, 1),
        version_sl: abi::Version::default(),
        version_ngx: abi::Version::default(),
    };
    // SAFETY: a structure to fill.
    let code = unsafe { (sl.get_feature_version)(feature, &mut version) };
    if code == 0 {
        tracing::info!(streamline = %version.version_sl, ngx = %version.version_ngx, "Streamline: {name} loaded");
    }
}

/// Why Streamline stays out: the host device was made on another card than
/// its support was checked on (that card could not make the device the
/// layer needs, and `create_host_device` went on to the next one).
fn another_card(
    checked: Option<windows::Win32::Foundation::LUID>,
    made: windows::Win32::Foundation::LUID,
) -> Option<String> {
    let checked = checked?;
    (checked != made)
        .then(|| "the device was made on a different card from the one checked".to_owned())
}

#[cfg(test)]
mod card_tests {
    use super::{another_card, first_tried};
    use windows::Win32::Foundation::LUID;
    use windows::Win32::Graphics::Dxgi::{DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE};

    fn luid(low: u32) -> LUID {
        LUID {
            LowPart: low,
            HighPart: 0,
        }
    }

    fn card(low: u32, software: bool) -> DXGI_ADAPTER_DESC1 {
        DXGI_ADAPTER_DESC1 {
            AdapterLuid: luid(low),
            Flags: if software {
                DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32
            } else {
                0
            },
            ..Default::default()
        }
    }

    /// #617: checked on the integrated GPU, device made on the dedicated one.
    #[test]
    fn streamline_stays_out_when_the_device_is_on_another_card() {
        assert_eq!(another_card(Some(luid(1)), luid(1)), None);
        assert_eq!(another_card(None, luid(1)), None);
        assert!(
            another_card(Some(luid(2)), luid(1)).is_some_and(|why| why.contains("different card"))
        );
    }

    #[test]
    fn the_first_hardware_card_of_the_order_is_checked() {
        let order = [
            Some(card(9, true)),
            Some(card(1, false)),
            Some(card(2, false)),
        ];
        assert_eq!(first_tried(&order), Some(1));
        // A card without a description is tried, as create_host_device does.
        assert_eq!(first_tried(&[Some(card(9, true)), None]), Some(1));
        assert_eq!(first_tried(&[Some(card(9, true))]), None);
        assert_eq!(first_tried(&[]), None);
    }
}

/// The host device is made: it is handed to Streamline, and the direct
/// queue is made through Streamline's device proxy. The native queue behind
/// that proxy is returned for the host's own submissions (the swap chain is
/// made on the proxy, [`swap_chain_factory`]); `None`: the host makes its
/// queue as before.
pub(crate) fn device_made(device: &ID3D12Device) -> Option<ID3D12CommandQueue> {
    if !SUPPORTED.load(Acquire) {
        return None;
    }
    // SAFETY: a plain query of the device.
    let made = unsafe { device.GetAdapterLuid() };
    if let Some(why) = another_card(CHECKED_ON.get().copied(), made) {
        SUPPORTED.store(false, Release);
        tracing::warn!("Streamline frame generation: {why}; cmac's own present stays");
        let _ = WHY_NOT.set(why);
        return None;
    }
    let sl = SL.get()?;
    // SAFETY: the native device.
    let code = unsafe { (sl.set_d3d_device)(device.as_raw()) };
    if code != 0 {
        tracing::warn!("Streamline: slSetD3DDevice failed: {} ({code}); frame generation through it stays off", abi::result_name(code));
        return None;
    }
    let function = |feature: u32, name: &CStr| -> Option<*mut c_void> {
        let mut f = std::ptr::null_mut();
        // SAFETY: a NUL-terminated name and an out pointer.
        let code = unsafe { (sl.get_feature_function)(feature, name.as_ptr(), &mut f) };
        if code != 0 || f.is_null() {
            tracing::warn!("Streamline: no {} ({}, {code})", name.to_string_lossy(), abi::result_name(code));
            return None;
        }
        Some(f)
    };
    macro_rules! f {
        ($feature:expr, $name:literal, $t:ty) => {
            // SAFETY: the function of that name has the header's signature.
            function($feature, $name).map(|f| unsafe { std::mem::transmute::<*mut c_void, $t>(f) })
        };
    }
    let functions = Functions {
        dlssg_set_options: f!(abi::FEATURE_DLSS_G, c"slDLSSGSetOptions", abi::SlDlssgSetOptions),
        dlssg_get_state: f!(abi::FEATURE_DLSS_G, c"slDLSSGGetState", abi::SlDlssgGetState),
        // 2026-12-15: keep queries off in every scored profile.
        reflex_get_state: if crate::rev5::driver() {
            f!(abi::FEATURE_REFLEX, c"slReflexGetState", abi::SlReflexGetState)
        } else { None },
        reflex_set_options: f!(abi::FEATURE_REFLEX, c"slReflexSetOptions", abi::SlReflexSetOptions),
        reflex_sleep: f!(abi::FEATURE_REFLEX, c"slReflexSleep", abi::SlReflexSleep),
        pcl_set_marker: f!(abi::FEATURE_PCL, c"slPCLSetMarker", abi::SlPclSetMarker),
    };
    log_version(sl, abi::FEATURE_DLSS_G, "DLSS Frame Generation");
    log_version(sl, abi::FEATURE_REFLEX, "Reflex");
    let reflex = functions.reflex_set_options.is_some() && functions.reflex_sleep.is_some() && functions.pcl_set_marker.is_some();
    let have = reflex && functions.dlssg_set_options.is_some() && functions.dlssg_get_state.is_some();
    let _ = FUNCTIONS.set(functions);
    REFLEX_READY.store(reflex, Release);
    let queue = if have { proxied_queue(sl, device) } else { None };
    FG_READY.store(queue.is_some(), Release);
    if queue.is_none() {
        tracing::warn!("Streamline: DLSS Frame Generation stays off: the device hand-over did not complete");
    }
    queue
}

fn proxied_queue(sl: &Sl, device: &ID3D12Device) -> Option<ID3D12CommandQueue> {
    let mut raw = device.as_raw();
    // SAFETY: an owned reference of ours; on success `raw` is a new proxy
    // that holds its own reference to the device.
    let code = unsafe { (sl.upgrade_interface)(&mut raw) };
    if code != 0 || raw.is_null() || raw == device.as_raw() {
        tracing::warn!("Streamline: the device was not upgraded: {} ({code})", abi::result_name(code));
        return None;
    }
    // SAFETY: the proxy's one reference, now ours.
    let proxy_device = unsafe { ID3D12Device::from_raw(raw) };
    let desc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
    // SAFETY: plain queue creation through the proxy.
    let proxy_queue: ID3D12CommandQueue = match unsafe { proxy_device.CreateCommandQueue(&desc) } {
        Ok(q) => q,
        Err(e) => {
            tracing::warn!(error = %e, "Streamline: no queue from the device proxy");
            return None;
        }
    };
    let mut native = std::ptr::null_mut();
    // SAFETY: a proxy queue; the native one comes back with a reference.
    let code = unsafe { (sl.get_native_interface)(proxy_queue.as_raw(), &mut native) };
    if code != 0 || native.is_null() {
        tracing::warn!("Streamline: no native queue behind the proxy: {} ({code})", abi::result_name(code));
        return None;
    }
    // SAFETY: the reference slGetNativeInterface added.
    let native = unsafe { ID3D12CommandQueue::from_raw(native) };
    tracing::info!("Streamline: the direct queue was made through the device proxy (frame generation)");
    let _ = PROXIES.set(Proxies { _device: proxy_device, queue: proxy_queue });
    Some(native)
}

/// Streamline's proxy of `factory` and its proxy of the direct queue, for
/// the swap chain; `None` where frame generation through it is not ready.
pub(crate) fn swap_chain_factory(factory: &IDXGIFactory2) -> Option<(IDXGIFactory2, ID3D12CommandQueue)> {
    if !FG_READY.load(Acquire) {
        return None;
    }
    // (Off when the swap chain is made: a plain one, until it is turned on. 2026-12-24.)
    if !chain_wanted(chain_when_asked(), crate::dlssfg::asked_count()) {
        return None;
    }
    let sl = SL.get()?;
    let queue = PROXIES.get()?.queue.clone();
    let mut raw = factory.as_raw();
    // SAFETY: as for the device: a new proxy with its own reference.
    let code = unsafe { (sl.upgrade_interface)(&mut raw) };
    if code != 0 || raw.is_null() || raw == factory.as_raw() {
        tracing::warn!("Streamline: the DXGI factory was not upgraded: {} ({code})", abi::result_name(code));
        FG_READY.store(false, Release);
        return None;
    }
    // SAFETY: the proxy's reference, now ours.
    Some((unsafe { IDXGIFactory2::from_raw(raw) }, queue))
}

pub(crate) fn swap_chain_made(proxied: bool, error: Option<&windows::core::Error>) {
    SWAP_CHAIN_PROXIED.store(proxied, Release);
    if proxied {
        // (Their lines in the log at the start, not at the first generated frame.)
        interface::mode();
        rearm::on();
        tracing::info!(buffers = buffers(), "Streamline: our swap chain is Streamline's proxy; DLSS Frame Generation runs on its presents");
    } else {
        FG_READY.store(false, Release);
        tracing::warn!(
            error = error.map(|e| e.to_string()).unwrap_or_default(),
            "Streamline: the swap chain could not be made through the proxy; made as before, frame generation off"
        );
    }
}

fn frame_token(sl: &Sl, index: u32) -> Option<*mut abi::FrameToken> {
    let mut token = std::ptr::null_mut();
    // SAFETY: an out pointer and an index.
    let code = unsafe { (sl.get_new_frame_token)(&mut token, &index) };
    (code == 0 && !token.is_null()).then_some(token)
}

/// Frame numbers given to Streamline are 32-bit and never 0.
fn index(frame: u64) -> u32 {
    (frame as u32).max(1)
}

// Reflex through Streamline, for `crate::reflex` (same frame numbers, same
// marker kinds: SL's PCL markers are NVAPI's).

/// `slReflexSetOptions`: 0 off, 1 low latency, 2 with boost, and the shortest
/// frame it allows in microseconds (0: no limit). The SL result.
pub(crate) fn reflex_set(mode: u32, frame_limit_us: u32) -> i32 {
    let Some(set) = FUNCTIONS.get().and_then(|f| f.reflex_set_options) else { return -1 };
    let options = abi::ReflexOptions {
        base: abi::BaseStructure::new(abi::REFLEX_OPTIONS, 1),
        mode,
        frame_limit_us,
        // 2026-12-15: separate two-buffer comparison, following vodka
        // v0.7.5 (926b76c, GPL-3.0-or-later). Keep normal Reflex untouched.
        use_markers_to_optimize: crate::rev5::slmarkers(),
        virtual_key: 0,
        id_thread: 0,
    };
    // 2026-12-15: gate calls only for the optional driver report.
    // SAFETY: live plugin and initialized options.
    let run = || unsafe { set(&options) };
    if crate::rev5::driver() { samples::with_reflex_direct(run) } else { run() }
}

/// `slReflexSleep` for frame `frame`.
pub(crate) fn reflex_sleep(frame: u64) -> i32 {
    let (Some(sl), Some(sleep)) = (SL.get(), FUNCTIONS.get().and_then(|f| f.reflex_sleep)) else { return -1 };
    let Some(token) = frame_token(sl, index(frame)) else { return -1 };
    // 2026-12-15: gate calls only for the optional driver report.
    // SAFETY: live plugin and a valid frame token.
    let run = || unsafe { sleep(token) };
    if crate::rev5::driver() { samples::with_reflex_direct(run) } else { run() }
}

/// `slPCLSetMarker` of `kind` (NVAPI's numbering) for frame `frame`.
pub(crate) fn pcl_marker(frame: u64, kind: u32) -> i32 {
    let (Some(sl), Some(marker)) = (SL.get(), FUNCTIONS.get().and_then(|f| f.pcl_set_marker)) else { return -1 };
    let Some(token) = frame_token(sl, index(frame)) else { return -1 };
    // 2026-12-15: gate calls only for the optional driver report.
    // SAFETY: live plugin and a valid frame token.
    let run = || unsafe { marker(kind, token) };
    if crate::rev5::driver() { samples::with_pcl_marker(run) } else { run() }
}

// Frame generation at the present.

#[derive(Default)]
struct State {
    /// Frame generation on, and the frames generated to each it was asked.
    on: bool,
    generated: u32,
    /// The most the card generates, as DLSS-G said (0 not asked yet).
    most: u32,
    /// The input copies tagged last: kept until a later present.
    kept: Vec<Box<dyn std::any::Any + Send>>,
    /// Render, motion-vector and output sizes of the last usable present,
    /// and the formats DLSS-G was told of with it (vodka v0.9.0 starts the
    /// history anew when they change too; 2026-12-22).
    previous: Option<([[u32; 2]; 3], interface::Formats)>,
    /// The formats last given to `slDLSSGSetOptions`.
    formats: interface::Formats,
    /// When DLSS-G is to be switched off and on again.
    rearm: rearm::Rearm,
    /// The most frames DLSS-G took after it refused a higher count (0: it
    /// refused none): later asks are held to it, so its options are not
    /// asked again and refused at every present ([`step_down`]; from vodka
    /// 9ce1d88, 2026-12-10).
    stepped_down: u32,
    /// The result of the last `slDLSSGSetOptions` that was refused (0: the
    /// last one was taken): a refusal is said once, not at every present.
    refused: i32,
    /// DLSS-G was last switched off with its resources kept (a pause): an
    /// off that is no pause still has them to let go ([`lets_go`]; from
    /// vodka fabbe24, 2026-12-22).
    kept_off: bool,
    /// The present about to be made is the one DLSS-G was switched off for
    /// ([`off_for_one_present`]): it is asked what it showed after that one
    /// too ([`drains`]; added in review, 2026-12-22).
    rearmed: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Reflex 2 Frame Warp's distortion field under DLSS-G (`crate::framewarp::field`;
/// vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later, its `streamline_frame`), adapted:
/// recorded on the host's present list ([`record_field`]) and tagged with this
/// present's inputs ([`before_present`]).
struct WarpField {
    field: Option<crate::framewarp::field::Field>,
    /// Recorded for the present about to be made.
    recorded: bool,
    /// DLSS-G refused it, or it could not be made: not tried again until a resize.
    refused: bool,
}

static WARP_FIELD: Mutex<WarpField> = Mutex::new(WarpField { field: None, recorded: false, refused: false });

fn warp_field() -> std::sync::MutexGuard<'static, WarpField> {
    WARP_FIELD.lock().unwrap_or_else(|e| e.into_inner())
}

/// DLSS-G refused the distortion field (until a resize).
pub(crate) fn field_refused() -> bool {
    warp_field().refused
}

/// Records the distortion field from `rendered` (the frame's view) to
/// `target` (the warp's) on `list`, for the present about to be made in a
/// window of `window`. After the first warp a still frame writes a zero field,
/// never the rotation before it. The field to hold until the list has run,
/// if one was recorded.
pub(crate) fn record_field(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    window: [u32; 2],
    rendered: &crate::dlssfg::View,
    target: Option<&crate::dlssfg::View>,
    mvec_scale: [f32; 2],
) -> Option<crate::framewarp::field::Field> {
    let mut slot = warp_field();
    slot.recorded = false;
    if slot.refused || (target.is_none() && slot.field.is_none()) {
        return None;
    }
    // Keep the old identity alive across replacement so its address cannot
    // be recycled by the new allocation.
    let old = slot.field.as_ref().map(|f| f.texture.clone());
    if let Err(error) = crate::framewarp::field::Field::ensure(&mut slot.field, device, window) {
        tracing::warn!(%error, "frame warp: could not create the DLSS-G distortion field");
        slot.refused = true;
        crate::framewarp::note(crate::framewarp::WarpState::FieldRefused);
        return None;
    }
    crate::framewarp::tag_new(old.as_ref(), slot.field.as_ref().map(|f| &f.texture), |texture| {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        crate::hostmem::committed(crate::hostmem::Pool::FrameGen, &heap, texture);
    });
    drop(old);
    let field = slot.field.clone()?;
    if !field.record(list, rendered, target.unwrap_or(rendered), mvec_scale) {
        slot.refused = true;
        crate::framewarp::note(crate::framewarp::WarpState::FieldRefused);
        tracing::warn!("frame warp: distortion field unavailable, leaving DLSS-G unwarped until resize");
        return None;
    }
    slot.recorded = true;
    Some(field)
}
static FG_PER: AtomicU32 = AtomicU32::new(1);
static FG_STATUS: AtomicU32 = AtomicU32::new(0);
static TAGGED: AtomicU64 = AtomicU64::new(0);
static UNTAGGED: AtomicU64 = AtomicU64::new(0);
static SHOWN: AtomicU64 = AtomicU64::new(0);
static PRESENTS: AtomicU64 = AtomicU64::new(0);
// 2026-12-11 (round 3 upstream sync): the release line's #4478 (its "no
// generated frame was shown" count, `QUIET`/`quiet_step`/`refused`), which
// came to main with the release merge #5804 (lysergia25), is left out: it
// rests on `crate::mfg`'s OptiScaler and MFG Unlocker detection, which this
// tree does not carry. #4409's kept inputs and Wine log line (below) are in.

/// Where the picture is in a back buffer of `size`: the part `bars` (the
/// window's aspect viewport) covers, or all of it where there are no bars.
fn picture_in(bars: Option<D3D12_VIEWPORT>, size: [u32; 2]) -> abi::Extent {
    bars.map_or(abi::Extent::sized(size), |v| picture_extent(&v))
}

/// The back buffer's pixels a viewport covers (the pixels whose centres
/// are inside it), as Streamline's extent.
fn picture_extent(v: &D3D12_VIEWPORT) -> abi::Extent {
    let edge = |x: f32| (x - 0.5).ceil().max(0.0) as u32;
    let (left, top) = (edge(v.TopLeftX), edge(v.TopLeftY));
    abi::Extent {
        top,
        left,
        width: edge(v.TopLeftX + v.Width).saturating_sub(left),
        height: edge(v.TopLeftY + v.Height).saturating_sub(top),
    }
}

/// Before the present of frame `frame` (its Reflex number) of a picture of
/// `size` and `format` (the back buffer's) on `swap_chain`: the frame's
/// constants and tags, and frame generation switched as the layer's setting
/// asks. Call only on a swap chain that is Streamline's ([`live`]).
pub(crate) fn before_present(frame: u64, size: [u32; 2], format: Common::DXGI_FORMAT, swap_chain: &IDXGISwapChain3) {
    if !live() {
        return;
    }
    let (Some(sl), Some(functions)) = (SL.get(), FUNCTIONS.get()) else { return };
    PRESENTS.fetch_add(1, Relaxed);
    let wanted = crate::dlssfg::asked_count();
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = state.get_or_insert_with(State::default);
    let inputs = crate::dlssfg::for_streamline(wanted != 0 && frame != 0);
    let previous = state.previous.take();
    // The picture without the interface, where the present's list recorded one.
    let hudless = interface::recorded();
    // And what the settings menu covers of the finished one, while it shows.
    let layer = panel::recorded();
    if wanted == 0 {
        // Turned off by the player: the textures go once the card is through
        // with them, as DLSS-G's own do ([`retain_when_off`]; 2026-12-22).
        interface::let_go(false);
        panel::let_go(false);
        for old in state.kept.drain(..) {
            crate::host::retire(old);
        }
    }
    if frame == 0 {
        // Reflex is not active: no frame number, no markers, no generation.
        if wanted != 0 {
            once!(warn, "Streamline: a present without a Reflex frame number (Reflex refused?): frame generation needs Reflex");
        }
        switch(functions, state, false, wanted, size, None);
        return;
    }
    let Some(token) = frame_token(sl, index(frame)) else {
        once!(warn, frame, "Streamline: no frame token");
        switch(functions, state, false, wanted, size, None);
        return;
    };
    let viewport = abi::ViewportHandle::new(VIEWPORT_FG);
    let formats = inputs.as_ref().map(|f| panel::told(interface::formats(format, f.formats[1], f.formats[0])));
    let made = inputs.as_ref().map(|f| [f.render, f.vectors_size, size]).zip(formats);
    let field_recorded = std::mem::take(&mut warp_field().recorded);
    let mut kept_field: Option<crate::framewarp::field::Field> = None;
    let tagged = inputs.as_ref().is_some_and(|f| {
        let constants = f.constants(previous != made);
        // SAFETY: constants for this frame and viewport.
        let code = unsafe { (sl.set_constants)(&constants, token, &viewport) };
        if code != 0 {
            once!(warn, "Streamline: slSetConstants: {} ({code})", abi::result_name(code));
            return false;
        }
        let mut depth = abi::Resource::texture(f.depth.as_raw(), INPUT_STATE);
        let mut vectors = abi::Resource::texture(f.vectors.as_raw(), INPUT_STATE);
        // Where the picture is in the back buffer: all of it, or the middle
        // with bars where the window's aspect differs (`planes::aspect_viewport`).
        // Untold, DLSS-G lays the depth and vectors over the whole buffer, the
        // bars included, so they miss the picture and every edge that moves
        // gets a halo in the generated frames (a 2560x1440 swap chain on a
        // 3440x1440 monitor: each vector 1.34x too wide).
        let picture = picture_in(crate::planes::aspect_viewport(size), size);
        let mut tags = vec![
            abi::ResourceTag::new(&mut depth, abi::BUFFER_DEPTH, abi::VALID_UNTIL_PRESENT, abi::Extent::sized(f.render)),
            abi::ResourceTag::new(&mut vectors, abi::BUFFER_MOTION_VECTORS, abi::VALID_UNTIL_PRESENT, abi::Extent::sized(f.vectors_size)),
            abi::ResourceTag::new(std::ptr::null_mut(), abi::BUFFER_BACKBUFFER, abi::VALID_UNTIL_PRESENT, picture),
        ];
        // The picture before the interface and our panel went over it (vodka
        // v0.9.0's `streamline_frame`, 2026-12-22): what is only in the back
        // buffer, DLSS-G leaves where it is. None recorded for this present:
        // said so, so that it takes none of an earlier one.
        let mut hudless_resource = hudless.as_ref().map(|t| abi::Resource::texture(t.as_raw(), interface::REST.0 as u32));
        if interface::on() {
            let resource = hudless_resource.as_mut().map_or(std::ptr::null_mut(), std::ptr::from_mut);
            tags.push(abi::ResourceTag::new(resource, abi::BUFFER_HUDLESS_COLOR, abi::VALID_UNTIL_PRESENT, picture));
        }
        // The settings menu as a layer of its own ([`panel`], 2026-12-26); none for this present
        // is said too, for the same reason.
        let mut layer_resource = layer.as_ref().map(|t| abi::Resource::texture(t.as_raw(), interface::REST.0 as u32));
        if panel::on() {
            let resource = layer_resource.as_mut().map_or(std::ptr::null_mut(), std::ptr::from_mut);
            tags.push(abi::ResourceTag::new(resource, abi::BUFFER_UI_COLOR_AND_ALPHA, abi::VALID_UNTIL_PRESENT, picture));
        }
        // Frame Warp's distortion field, where the host's present list
        // recorded one for this present (vodka 0.8.1 0e53bc9 and its
        // `streamline_frame`): DLSS-G pairs the warped picture with these
        // unwarped depth and motion vectors through it.
        let field = warp_field().field.clone().filter(|_| field_recorded);
        let mut field_resource = field.as_ref().map(|f| abi::Resource::texture(f.texture.as_raw(), crate::framewarp::field::REST.0 as u32));
        if let (Some(field), Some(resource)) = (&field, field_resource.as_mut()) {
            tags.push(abi::ResourceTag::new(
                resource,
                abi::BUFFER_BIDIRECTIONAL_DISTORTION_FIELD,
                abi::VALID_UNTIL_PRESENT,
                abi::Extent::sized(field.size),
            ));
        }
        // SAFETY: tags of live textures of ours in their state of rest;
        // the lists that wrote them were submitted before this present.
        let code = unsafe { (sl.set_tag_for_frame)(token, &viewport, tags.as_ptr(), tags.len() as u32, std::ptr::null_mut()) };
        if code != 0 {
            once!(warn, "Streamline: slSetTagForFrame: {} ({code})", abi::result_name(code));
            if field.is_some() {
                // As vodka: a field recorded but not taken is not tried again until a resize.
                warp_field().refused = true;
                crate::framewarp::note(crate::framewarp::WarpState::FieldRefused);
                tracing::warn!("frame warp: distortion field unavailable, leaving DLSS-G unwarped until resize");
            }
            return false;
        }
        if let Some(field) = field {
            kept_field = Some(field);
        }
        once!(
            info,
            render = ?f.render,
            motion_vectors = ?f.vectors_size,
            back_buffer = ?size,
            camera = f.has_camera(),
            near = constants.camera_near,
            far = constants.camera_far,
            fov = constants.camera_fov,
            depth_inverted = constants.depth_inverted,
            jitter = ?constants.jitter_offset,
            mvec_scale = ?constants.mvec_scale,
            picture = ?picture,
            without_interface = hudless.is_some(),
            formats = ?formats,
            "Streamline: the first frame with depth and motion vectors tagged"
        );
        true
    });
    if !tagged && state.on {
        // A menu, load or rejected input invalidates the previous tags.
        let kinds = [
            abi::BUFFER_DEPTH,
            abi::BUFFER_MOTION_VECTORS,
            abi::BUFFER_BACKBUFFER,
            abi::BUFFER_HUDLESS_COLOR,
            abi::BUFFER_UI_COLOR_AND_ALPHA,
        ];
        let tags = kinds
            .map(|kind| abi::ResourceTag::new(std::ptr::null_mut(), kind, abi::VALID_UNTIL_PRESENT, abi::Extent::sized(size)));
        // (`CMAC_SL_HUDLESS=0`: the three as before.)
        let count = interface::null_kinds(interface::on(), panel::on()).min(tags.len());
        // SAFETY: null tags.
        unsafe { (sl.set_tag_for_frame)(token, &viewport, tags.as_ptr(), count as u32, std::ptr::null_mut()) };
    }
    if tagged { &TAGGED } else { &UNTAGGED }.fetch_add(1, Relaxed);
    if let Some(f) = inputs {
        // (One entry a present, so that the limit counts presents: the
        // distortion field had one of its own before 2026-12-22.)
        state.kept.push(Box::new((f.keep, kept_field, hudless, layer)));
        let keep_limit = kept_limit(buffers());
        while state.kept.len() > keep_limit {
            let old = state.kept.remove(0);
            crate::host::retire(old);
        }
    }
    // DLSS-G taken up again (vodka v0.9.0, 2026-12-22): off for this present,
    // on at the next. The two are never given at one present (vodka #227).
    let why = if tagged && rearm::on() {
        let focused = crate::dlssfg::focused_window(swap_chain);
        state.rearm.before(focused, state.on)
    } else {
        None
    };
    if let Some(why) = why {
        off_for_one_present(functions, state, size, why);
        return;
    }
    switch(functions, state, tagged, wanted, size, formats);
    if tagged && state.on {
        state.previous = made;
    }
}

/// DLSS-G off for the present about to be made, its resources kept; the next
/// present with inputs switches it on again ([`switch`], as `state.on` says
/// off; also where this call was refused). The count for the frame clock's cap
/// ([`GENERATING`]) stays, so the pace does not jump for one present. From
/// vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0 `dlssg_rearm`, 2026-12-22.
fn off_for_one_present(functions: &Functions, state: &mut State, size: [u32; 2], why: rearm::Why) {
    let Some(set_options) = functions.dlssg_set_options else { return };
    let mut options = abi::DlssgOptions::new(abi::DLSSG_OFF);
    options.num_frames_to_generate = state.generated.max(1);
    options.flags = abi::DLSSG_RETAIN_RESOURCES_WHEN_OFF;
    options.num_back_buffers = buffers();
    options.color_width = size[0];
    options.color_height = size[1];
    set_formats(&mut options, state.formats);
    options.on_error_callback = Some(present_error);
    // SAFETY: filled options for viewport 0, on the presenting thread.
    let code = unsafe { set_options(&abi::ViewportHandle::new(VIEWPORT_FG), &options) };
    state.on = false;
    state.kept_off = true;
    state.rearmed = true;
    tracing::info!(
        ?why,
        code,
        status = format_args!("{:#x}", FG_STATUS.load(Relaxed)),
        "Streamline: DLSS Frame Generation switched off for one present, on again at the next (CMAC_SL_REARM)"
    );
}

/// The formats DLSS-G is told of: 0 leaves them to it.
fn set_formats(options: &mut abi::DlssgOptions, formats: interface::Formats) {
    options.color_buffer_format = formats.color;
    options.mvec_buffer_format = formats.mvec;
    options.depth_buffer_format = formats.depth;
    options.hud_less_buffer_format = formats.hudless;
    options.ui_buffer_format = formats.ui;
}

/// Keeps enough prior tagged input textures alive to cover the proxy
/// swapchain depth plus two frames in flight.
fn kept_limit(swapchain_buffers: u32) -> usize {
    (swapchain_buffers as usize).saturating_add(2)
}

fn switch(
    functions: &Functions,
    state: &mut State,
    on: bool,
    wanted: u32,
    size: [u32; 2],
    formats: Option<interface::Formats>,
) {
    let Some(set_options) = functions.dlssg_set_options else { return };
    // Off is given with the last ones, as vodka does.
    let formats = formats.unwrap_or(state.formats);
    let viewport = abi::ViewportHandle::new(VIEWPORT_FG);
    let on = on && wanted != 0;
    if on && state.most == 0 {
        let mut options = abi::DlssgOptions::new(abi::DLSSG_ON);
        options.num_back_buffers = buffers();
        options.color_width = size[0];
        options.color_height = size[1];
        let mut s = abi::DlssgState::default();
        // SAFETY: a structure to fill, options informing the estimate.
        let code = functions.dlssg_get_state.map_or(-1, |get| unsafe { get(&viewport, &mut s, &options) });
        // 2026-12-11: DLSS-G's eWarnOutOfVRAM (39) is a filled state, not a failure: the most it generates
        // is read from it too, instead of falling to one frame (vodka 901ec6c, its v0.5.4 hotfix; vodka issue #205).
        // The MFG Unlocker generates up to 4x whatever DLSS-G reports here
        // (vodka 0.7.7's `dlssfg`, its #198; 2026-12-19): a count it refuses
        // is still stepped down below.
        state.most = most_of(code, s.num_frames_to_generate_max, crate::streamline::mfg_unlocker_loaded());
        tracing::info!(most = state.most, code, "Streamline: DLSS Frame Generation: most frames generated to each on this card");
    }
    // Held to what DLSS-G took before, where it refused more ([`step_down`];
    // from vodka 9ce1d88, 2026-12-10).
    let asked = if on { wanted.min(state.most.max(1)) } else { 0 };
    // More chosen than the card and its driver give (5x and 6x are there to
    // choose since 2026-12-22): its most is used, said once for each choice.
    if let Some((chosen, given)) = fewer_than_chosen(wanted, asked) {
        static SAID: AtomicU32 = AtomicU32::new(0);
        if SAID.swap(wanted, Relaxed) != wanted {
            tracing::info!(
                chosen = format_args!("{chosen}x"),
                used = format_args!("{given}x"),
                "Streamline: DLSS Frame Generation: this card and driver give fewer generated frames than chosen; \
                 the most they give is used"
            );
        }
    }
    let generated = held_to(asked, state.stepped_down, step_down());
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) fabbe24 (#4814), 2026-12-22: only a pause keeps
    // DLSS-G's resources while it is off. Turned off by the player, it is told to let them go, also
    // when the last frame was a pause (the menu the player turned it off in).
    let retain = retain_when_off(wanted);
    if on == state.on
        && generated == state.generated
        && (!on || formats == state.formats)
        && !lets_go(on, state.on, state.kept_off, retain)
    {
        return;
    }
    let mut count = generated;
    let code = loop {
        let mut options = abi::DlssgOptions::new(if on { abi::DLSSG_ON } else { abi::DLSSG_OFF });
        options.num_frames_to_generate = count.max(1);
        options.flags = if retain { abi::DLSSG_RETAIN_RESOURCES_WHEN_OFF } else { 0 };
        options.num_back_buffers = buffers();
        options.color_width = size[0];
        options.color_height = size[1];
        set_formats(&mut options, formats);
        options.on_error_callback = Some(present_error);
        // SAFETY: filled options for viewport 0, on the presenting thread.
        let code = unsafe { set_options(&viewport, &options) };
        let taken = code == abi::RESULT_OK || code == abi::RESULT_WARN_OUT_OF_VRAM;
        // Refused with more than one frame asked for: one fewer, as vodka
        // does, down to one (9ce1d88, 2026-12-10).
        if !taken && on && count > 1 && step_down() {
            count -= 1;
            continue;
        }
        break code;
    };
    let taken = code == abi::RESULT_OK || code == abi::RESULT_WARN_OUT_OF_VRAM;
    // A refusal is said once for its result, not at every present it is
    // asked again at (2026-12-10).
    if taken || std::mem::replace(&mut state.refused, code) != code {
        tracing::info!(on, times = if on { count + 1 } else { 1 }, code, result = abi::result_name(code), "Streamline: DLSS Frame Generation switched");
    }
    if taken {
        state.refused = 0;
        if on && count < asked {
            state.stepped_down = count;
            tracing::info!(
                asked,
                taken = count,
                "Streamline: DLSS Frame Generation took fewer frames than asked for; later asks are held to that \
                 (CMAC_SL_STEP_DOWN=0 asks for the full count each time)"
            );
        }
        state.on = on;
        state.generated = count;
        state.formats = formats;
        state.kept_off = !on && retain;
        // For the frame clock's cap (`crate::frame`, 2026-12-08).
        GENERATING.store(if on { count } else { 0 }, Relaxed);
        RESERVED_EACH.store(reserved(RESERVED_EACH.load(Relaxed), on, count, retain), Relaxed);
        if !on {
            FG_PER.store(1, Relaxed);
        }
    }
}

/// The most frames DLSS-G generates to each of the title's: what
/// `slDLSSGGetState` reports (`code` its result, `reported` its
/// `numFramesToGenerateMax`), held to one to five (2x to 6x), one where the
/// call failed; at least three with the MFG Unlocker (`unlocker`). The hold
/// to five is from LARP More Better v0.8.1 (82a3657, GPL-3.0-or-later,
/// `crates/larp-gpu/src/slfg.rs` `set_switch`:
/// `num_frames_to_generate_max.clamp(1, 5)`), 2026-12-22; its own unlocker's
/// limit (`mfg::effective_max_generated`) is not part of this.
fn most_of(code: i32, reported: u32, unlocker: bool) -> u32 {
    let most = if code == abi::RESULT_OK || code == abi::RESULT_WARN_OUT_OF_VRAM {
        crate::dlssfg::held_to_most(Some(reported))
    } else {
        1
    };
    if unlocker { most.max(3) } else { most }
}

/// Where fewer frames are generated than chosen (`wanted` chosen, `asked` of
/// DLSS-G, both as frames generated to each of the title's): the rate chosen
/// and the rate used, for the log's line. None while it is off (`asked` 0).
fn fewer_than_chosen(wanted: u32, asked: u32) -> Option<(u32, u32)> {
    (asked != 0 && wanted > asked).then_some((wanted + 1, asked + 1))
}

/// For the row's status line: the rate to name as the card's most where
/// DLSS-G generates fewer frames than chosen (its own most, or what it took
/// after refusing more, [`step_down`]). None where it generates what was
/// chosen, or is off.
fn most_to_say(chosen: u32, generated: u32) -> Option<u32> {
    (generated != 0 && chosen > generated).then_some(generated + 1)
}

#[cfg(test)]
#[test]
fn the_cards_most_is_held_to_six_x_and_a_lower_one_is_said() {
    // What the driver reports is taken up to five generated (6x).
    assert_eq!(most_of(abi::RESULT_OK, 5, false), 5, "an RTX 50 driver that reports five: 6x");
    assert_eq!(most_of(abi::RESULT_OK, 3, false), 3);
    assert_eq!(most_of(abi::RESULT_OK, 1, false), 1, "an RTX 40 card: 2x");
    assert_eq!(most_of(abi::RESULT_OK, 0, false), 1, "no word is one frame");
    assert_eq!(most_of(abi::RESULT_OK, 9, false), 5, "more than the layer generates is held to five");
    assert_eq!(most_of(abi::RESULT_WARN_OUT_OF_VRAM, 5, false), 5, "a filled state, not a failure");
    assert_eq!(most_of(-1, 5, false), 1, "a failed call: one frame");
    // The MFG Unlocker's floor stays where it was (4x), and takes nothing from a card that gives more.
    assert_eq!(most_of(abi::RESULT_OK, 1, true), 3);
    assert_eq!(most_of(-1, 0, true), 3);
    assert_eq!(most_of(abi::RESULT_OK, 5, true), 5);
    // 6x chosen on a card that gives 4x: said, as rates.
    assert_eq!(fewer_than_chosen(5, 3), Some((6, 4)));
    assert_eq!(fewer_than_chosen(5, 5), None, "what was chosen is given");
    assert_eq!(fewer_than_chosen(1, 1), None, "2x on any card: nothing to say");
    assert_eq!(fewer_than_chosen(5, 0), None, "off for a pause is no lower most");
    // The status line names the rate generated, where it is below the one chosen.
    assert_eq!(most_to_say(5, 3), Some(4));
    assert_eq!(most_to_say(4, 1), Some(2), "stepped down to one frame");
    assert_eq!(most_to_say(1, 1), None);
    assert_eq!(most_to_say(3, 3), None);
    assert_eq!(most_to_say(5, 0), None, "off: the status says so itself");
}

/// `CMAC_SL_STEP_DOWN` (on unless `0` or `off`): a count of generated frames
/// DLSS-G refuses is asked again one lower, down to one, and what it then
/// takes is kept for the run. Off: the count is asked as it is, at every
/// present while it is refused, as before. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 9ce1d88 (`streamline.rs` `dlssg`: its persisted
/// step-down, so cards of two generations ago are not asked for options
/// they refuse at every present), ported 2026-12-10.
fn step_down() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_SL_STEP_DOWN", "Streamline DLSS-G keeps a stepped-down frame count")
}

/// `asked` frames held to `stepped_down` (0: none kept) where the step-down
/// is `on`; 0 (off) stays 0.
fn held_to(asked: u32, stepped_down: u32, on: bool) -> u32 {
    if on && stepped_down != 0 { asked.min(stepped_down) } else { asked }
}

#[cfg(test)]
#[test]
fn a_stepped_down_count_holds_later_asks() {
    // From vodka 9ce1d88 (2026-12-10).
    assert_eq!(held_to(3, 0, true), 3, "nothing refused yet");
    assert_eq!(held_to(3, 1, true), 1, "DLSS-G took one after refusing three");
    assert_eq!(held_to(1, 2, true), 1, "an ask under what it took stays");
    assert_eq!(held_to(0, 1, true), 0, "off stays off");
    assert_eq!(held_to(3, 1, false), 3, "CMAC_SL_STEP_DOWN=0: asked as it is");
}

/// Whether DLSS-G keeps its resources while it is off: only while frame
/// generation is still asked for (`wanted` frames to each of the title's: a
/// pause for a menu, a load or a frame without inputs), so it comes back
/// without a stall. Turned off by the player (0), it lets them go, and the
/// card has that memory back (how much was not measured here). From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) fabbe24 (#4814, its `retain_when_off`),
/// ported 2026-12-22.
fn retain_when_off(wanted: u32) -> bool {
    wanted != 0
}

/// Whether an off that changes nothing else is still to be given: DLSS-G went
/// off for a pause with its resources kept (`kept_off`), and is now off for
/// good (no `retain`). Vodka's key for the options last given says the same
/// (fabbe24, `dlssg_key`: "releasing after a pause must reach Streamline even
/// when the mode and generated count did not change").
fn lets_go(on: bool, was_on: bool, kept_off: bool, retain: bool) -> bool {
    !on && !was_on && kept_off && !retain
}

#[cfg(test)]
#[test]
fn only_a_pause_keeps_dlss_g_resources() {
    // From vodka fabbe24 (2026-12-22).
    assert!(retain_when_off(1) && retain_when_off(3), "still asked for: a pause");
    assert!(!retain_when_off(0), "turned off by the player");
    // Off for good after a pause that kept them: given once more, to let them go.
    assert!(lets_go(false, false, true, false));
    // Still a pause, nothing kept, or a switch that is given anyway: nothing more to give.
    assert!(!lets_go(false, false, true, true), "a pause goes on");
    assert!(!lets_go(false, false, false, false), "already let go, or never on");
    assert!(!lets_go(false, true, false, false), "going off is given as a switch");
    assert!(!lets_go(true, false, true, true), "coming back on is given as a switch");
}

unsafe extern "C" fn present_error(error: *const i32) {
    // SAFETY: the error for the call.
    let code = unsafe { error.as_ref() }.copied().unwrap_or(0);
    once!(warn, hresult = format_args!("{:#x}", code as u32), "Streamline: DLSS Frame Generation: a present failed");
}

/// After the present on `swap_chain`: what DLSS-G says it showed. `accepted`:
/// the present took the picture ([`crate::host::presented`]).
pub(crate) fn after_present(swap_chain: &IDXGISwapChain3, accepted: bool) {
    if !live() {
        return;
    }
    let Some(get_state) = FUNCTIONS.get().and_then(|f| f.dlssg_get_state) else { return };
    let (on, rearmed) = STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .map_or((false, false), |s| (s.on, std::mem::take(&mut s.rearmed)));
    let mut state = abi::DlssgState::default();
    let viewport = abi::ViewportHandle::new(VIEWPORT_FG);
    if !on {
        if drains(on, rearmed) {
            // SAFETY: a structure to fill, no options. What it says is not used.
            unsafe { get_state(&viewport, &mut state, std::ptr::null()) };
        }
        return;
    }
    // SAFETY: a structure to fill, no options.
    let code = unsafe { get_state(&viewport, &mut state, std::ptr::null()) };
    // 2026-12-11: eWarnOutOfVRAM (39) still fills the state; reading it keeps the shown-frame count and the
    // pacing going while DLSS-G is short of memory: 8 GB cards past ~7 GB (vodka 901ec6c, v0.5.4).
    let filled = code == abi::RESULT_OK || code == abi::RESULT_WARN_OUT_OF_VRAM;
    if rearm::on() {
        // Unreadable counts as one frame shown (vodka's issue #205, v0.9.0; 2026-12-22).
        let shown = if filled { state.num_frames_actually_presented } else { 1 };
        let focused = crate::dlssfg::focused_window(swap_chain);
        if let Some(s) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            s.rearm.shown(std::time::Instant::now(), focused, shown);
        }
    }
    if !filled {
        return;
    }
    FG_PER.store(state.num_frames_actually_presented.max(1), Relaxed);
    SHOWN.fetch_add(u64::from(state.num_frames_actually_presented), Relaxed);
    // 2026-12-22: what it showed beyond the title's own frame goes into the overlay's count of
    // presents, which is never set back (`SHOWN` is, by the log's line), so the rate shown on
    // F3, on F1's page and in the recording is measured. It was the title's rate times the
    // last present's count above. One atomic add, at a present it generated for.
    crate::overlay::perf::presented_more(shown_more(accepted, state.num_frames_actually_presented));
    // Whether DLSS-G can hold its presents to the refresh, for `CMAC_VSYNC`
    // (`crate::host::present_params`; from vodka 9ce1d88, 2026-12-10).
    let vsync = if state.is_vsync_support_available != 0 { 2 } else { 1 };
    if VSYNC_SUPPORTED.swap(vsync, Relaxed) != vsync {
        tracing::info!(
            supported = vsync == 2,
            asked = crate::host::vsync_requested(),
            "Streamline: DLSS Frame Generation says whether it supports VSync"
        );
    }
    let before = FG_STATUS.swap(state.status, Relaxed);
    if state.status != before {
        tracing::warn!(
            status = format_args!("{:#x}", state.status),
            "Streamline: DLSS Frame Generation status changed (0 ok, 1 output too small, 2 Reflex not seen, 4 HDR format, 8 constants invalid, 16 back buffer index not asked)"
        );
    }
}

/// Whether DLSS-G is asked what it showed after a present it was off for, the answer thrown away:
/// only after the one present it was switched off for to take it up again (`rearmed`). Its count is
/// of the frames since it was last asked, so without this the first present after that one could
/// say two frames while still showing one to each: [`rearm::Rearm::shown`] would take that for a
/// generated frame and start its three tries anew, and a DLSS-G that never showed one would be
/// switched off and on every 91 presents for the whole run. Vodka (v0.9.0) asks at every tagged
/// present, the one it re-arms at among them. Added in review, 2026-12-22. (Whether Streamline
/// counts a present made with DLSS-G off is not known here; asking costs one call at that present.)
fn drains(on: bool, rearmed: bool) -> bool {
    !on && rearmed
}

/// A DLSS-G that shows one frame to each of the title's, its count kept as Streamline's is taken to
/// be (every present since it was last asked): how often it is switched off in `presents`, with
/// the present it is off for asked too (`asked_off`) or not.
#[cfg(test)]
fn stuck_tries(presents: u32, asked_off: bool) -> u32 {
    let now = std::time::Instant::now();
    let (mut r, mut on, mut since, mut tries) = (rearm::Rearm::default(), false, 0u32, 0u32);
    for _ in 0..presents {
        let mut rearmed = false;
        if r.before(true, on).is_some() {
            (on, rearmed) = (false, true);
            tries += 1;
        } else {
            on = true;
        }
        since += 1;
        if on {
            r.shown(now, true, since);
            since = 0;
        } else if asked_off && drains(on, rearmed) {
            since = 0;
        }
    }
    tries
}

#[cfg(test)]
#[test]
fn a_stuck_dlssg_spends_three_tries_where_the_present_it_is_off_for_is_asked_too() {
    assert!(drains(false, true));
    assert!(!drains(false, false), "a pause is not asked");
    assert!(!drains(true, true) && !drains(true, false), "on: asked as ever");
    // Three tries, then left alone: it never showed a generated frame.
    assert_eq!(stuck_tries(2_000, true), 3);
    // Not asked, the count of two after each try read as a generated frame: tried without end.
    assert!(stuck_tries(2_000, false) > 15, "{}", stuck_tries(2_000, false));
}

/// The frames DLSS-G showed at a present beyond the title's own, from what it says it presented
/// since it was last asked (`num_frames_actually_presented`, the title's among them): none when
/// it made none for the frame (1) or says it presented nothing (0). As vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 2c10381 counts them for its panel (`presented - 1` from 2 on), without its
/// grace after a re-arm (it adds the frames asked for at up to five presents that showed none:
/// a count that was not measured); 2026-12-22. None either where the present did not take the
/// picture (`accepted`; a hidden or lost window): vodka v0.9.0's `shown_extra`, same day.
pub(crate) fn shown_more(accepted: bool, presented: u32) -> u64 {
    if accepted { u64::from(presented.saturating_sub(1)) } else { 0 }
}

#[cfg(test)]
#[test]
fn only_the_frames_beyond_the_titles_own_are_added() {
    assert_eq!([0u32, 1, 2, 3, 4].map(|n| shown_more(true, n)), [0u64, 0, 1, 2, 3]);
    // From vodka v0.9.0's test: a hidden or failed present adds no generated frame.
    assert_eq!([0u32, 1, 2, 3, 4].map(|n| shown_more(false, n)), [0; 5]);
}

/// What DLSS-G last said of VSync (`is_vsync_support_available`): 0 not
/// said yet, 1 not supported, 2 supported. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 9ce1d88, ported 2026-12-10.
static VSYNC_SUPPORTED: AtomicU32 = AtomicU32::new(0);

/// Whether DLSS-G through Streamline can present at the screen's refresh
/// (`CMAC_VSYNC`), as it last said; `None` before it said (vodka 9ce1d88,
/// 2026-12-10).
pub(crate) fn dlssg_vsync_supported() -> Option<bool> {
    match VSYNC_SUPPORTED.load(Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Before the swap chain's buffers are made again: frame generation off
/// (asked on again at the next present).
pub(crate) fn resizing() {
    if !live() {
        return;
    }
    {
        // A new size makes a new field; a refusal is tried again (vodka 0.8.1).
        let mut slot = warp_field();
        slot.field = None;
        slot.recorded = false;
        slot.refused = false;
    }
    interface::let_go(true);
    panel::let_go(true);
    let Some(set_options) = FUNCTIONS.get().and_then(|f| f.dlssg_set_options) else { return };
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = state.as_mut().filter(|s| s.on) {
        let options = abi::DlssgOptions::new(abi::DLSSG_OFF);
        let viewport = abi::ViewportHandle::new(VIEWPORT_FG);
        // SAFETY: filled options.
        unsafe { set_options(&viewport, &options) };
        s.on = false;
        s.generated = 0;
        s.previous = None;
        FG_PER.store(1, Relaxed);
        GENERATING.store(0, Relaxed);
    }
}

/// Frames shown for each of the title's, as DLSS-G last said (1: none
/// generated).
pub fn shown_per_frame() -> u32 {
    if live() { FG_PER.load(Relaxed) } else { 1 }
}

/// The frames DLSS-G was set to generate to each of the title's (0: off),
/// kept beside the state's `generated` for readers that must not wait on
/// its lock. Added 2026-12-08 for the frame clock (`crate::frame`): the cap
/// counts the frames shown, so it needs the steady count it was set to,
/// not [`shown_per_frame`], which says 1 for a frame DLSS-G did not make.
static GENERATING: AtomicU32 = AtomicU32::new(0);

/// Frames DLSS-G generates to each of the title's as it was set (0: off or
/// not through Streamline). 2026-12-08, for `crate::frame`'s cap.
pub(crate) fn generated_each() -> u32 {
    if live() { GENERATING.load(Relaxed) } else { 0 }
}

/// The frames DLSS-G was last set to generate to each of the title's, kept while a pause or a new
/// size has it off and 0 once it is turned off: the room its bursts need on the card is kept
/// through a menu. After vodka v0.9.0's `dlssfg.rs` `RESERVED_EACH` and `reserved_generated_each`
/// (skuza-oss/vodka, GPL-3.0-or-later; 2026-12-22), for the card memory's reserve (`crate::cardmem`).
static RESERVED_EACH: AtomicU32 = AtomicU32::new(0);

#[allow(dead_code)]
pub(crate) fn reserved_generated_each() -> u32 {
    if live() { RESERVED_EACH.load(Relaxed) } else { 0 }
}

/// [`RESERVED_EACH`] after a switch Streamline took: `retain`, an off that is only a pause.
fn reserved(before: u32, on: bool, count: u32, retain: bool) -> u32 {
    match (on, retain) {
        (true, _) => count,
        (false, true) => before,
        (false, false) => 0,
    }
}

#[cfg(test)]
#[test]
fn the_reserved_count_survives_a_pause_and_not_the_off() {
    assert_eq!(reserved(0, true, 3, true), 3);
    assert_eq!(reserved(3, false, 0, true), 3, "a pause");
    assert_eq!(reserved(3, true, 1, true), 1);
    assert_eq!(reserved(3, false, 0, false), 0, "turned off");
}

/// For the layer's menu: what Streamline does, or why it does not.
pub(crate) fn status() -> Option<String> {
    if !backend_streamline() {
        return None;
    }
    if let Some(why) = WHY_NOT.get() {
        return Some(format!("Streamline: {why}."));
    }
    if !live() && !(ready() && chain_when_asked()) {
        return Some("Streamline: not in (see the log).".to_owned());
    }
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    Some(match state.as_ref() {
        Some(s) if s.on => {
            let mut said = format!("DLSS-G through Streamline: {}x (shown {}x).", s.generated + 1, FG_PER.load(Relaxed));
            // Fewer than chosen (the card's most, or what DLSS-G took after
            // refusing more): the row says so, in the words the layer's own
            // generators have for it (`crate::dlssfg::status`). 2026-12-22.
            if let Some(most) = most_to_say(crate::dlssfg::asked_count(), s.generated) {
                said.push(' ');
                said.push_str(&cmac_core::i18n::format("status.fg_most", &[&most]));
            }
            said
        }
        _ => "DLSS-G through Streamline: off (on at the next frame with the upscaler's inputs).".to_owned(),
    })
}

/// A line for the frame-rate report.
#[allow(dead_code)]
pub(crate) fn line(frames: f64) {
    if !live() {
        return;
    }
    let presents = PRESENTS.swap(0, Relaxed);
    if presents == 0 {
        return;
    }
    tracing::debug!(
        "  Streamline frame generation: {presents} presents ({:.2} per title frame), {} tagged, {} without inputs, {} frames shown by DLSS-G, status {:#x}",
        presents as f64 / frames.max(1.0),
        TAGGED.swap(0, Relaxed),
        UNTAGGED.swap(0, Relaxed),
        SHOWN.swap(0, Relaxed),
        FG_STATUS.load(Relaxed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_swap_chain_is_streamlines_only_while_frame_generation_is_on() {
        for value in [None, Some(""), Some("asked"), Some("0")] {
            assert!(chain_when_asked_by(value), "{value:?}");
        }
        for value in ["always", " Always ", "1"] {
            assert!(!chain_when_asked_by(Some(value)), "{value}");
        }
        // Which one is made: a plain one only with frame generation off, and never with `always`.
        assert!(!chain_wanted(true, 0) && chain_wanted(true, 1));
        assert!(chain_wanted(false, 0) && chain_wanted(false, 3));
        // Turned on: at the next present. Turned off: once it stays off. Nothing else changes it.
        assert!(changes(false, 0) && changes(true, PRESENTS_OFF));
        assert!(!changes(true, 0) && !changes(true, 1) && !changes(true, PRESENTS_OFF - 1));
        assert!(!changes(false, 1) && !changes(false, u32::MAX));
    }

    #[test]
    fn a_barred_picture_is_its_part_of_the_back_buffer() {
        // 2560x1440 shown on 3440x1440: 1905.1 wide, centred.
        let w = 2560.0 * (2560.0 / 1440.0) / (3440.0 / 1440.0);
        let v = D3D12_VIEWPORT { TopLeftX: (2560.0 - w) / 2.0, TopLeftY: 0.0, Width: w, Height: 1440.0, MinDepth: 0.0, MaxDepth: 1.0 };
        let e = picture_extent(&v);
        assert_eq!((e.top, e.height), (0, 1440));
        assert!(e.width == 1905 || e.width == 1906, "{e:?}");
        assert!(e.left.abs_diff(2560 - e.left - e.width) <= 1, "{e:?}");
        // 2560x1440 shown on 1920x1200: 1296 high, 72 rows of bar above and below.
        let v = D3D12_VIEWPORT { TopLeftX: 0.0, TopLeftY: 72.0, Width: 2560.0, Height: 1296.0, MinDepth: 0.0, MaxDepth: 1.0 };
        assert_eq!(picture_extent(&v), abi::Extent { top: 72, left: 0, width: 2560, height: 1296 });
        // No bars (a matching aspect, or CMAC_STRETCH=1): the whole buffer, not an empty extent.
        assert_eq!(picture_in(None, [2560, 1440]), abi::Extent::sized([2560, 1440]));
        assert_eq!(picture_in(Some(v), [2560, 1440]), picture_extent(&v));
        // A viewport over all of it: the whole buffer too.
        let whole = D3D12_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: 2560.0, Height: 1440.0, MinDepth: 0.0, MaxDepth: 1.0 };
        assert_eq!(picture_extent(&whole), abi::Extent::sized([2560, 1440]));
    }

    #[test]
    fn backend_variable_asks_streamline_only_by_its_names() {
        let asks = |v: &str| asks_streamline(Some(std::ffi::OsStr::new(v)));
        assert!(asks("streamline"));
        assert!(asks("sl"));
        assert!(asks("SL"));
        assert!(asks(" Streamline\r"));
        assert!(!asks_streamline(None), "unset");
        for v in ["ngx", "NGX", "", "streamlin", "1"] {
            assert!(!asks(v), "{v:?}");
        }
    }

    #[test]
    fn plugin_search_paths_includes_distinct_dlss_folder_second() {
        let sl = Path::new(r"C:\Cmac\bin\streamline");
        let dlss = Path::new(r"C:\Cmac\bin\dlss");
        let paths = plugin_search_paths(sl, Some(dlss));
        assert_eq!(paths.len(), 2);
        assert!(same_path(&paths[0], sl));
        assert!(same_path(&paths[1], dlss));
    }

    #[test]
    fn plugin_search_paths_deduplicates_same_folder_and_omits_none() {
        let sl = Path::new(r"C:\Cmac\bin\streamline");
        let sl_variant = Path::new(r"c:/cmac/bin/streamline/");
        assert_eq!(plugin_search_paths(sl, Some(sl_variant)).len(), 1);
        assert_eq!(plugin_search_paths(sl, None).len(), 1);
    }

    #[test]
    fn kept_limit_scales_with_swapchain_buffers_and_saturates() {
        assert_eq!(kept_limit(0), 2);
        assert_eq!(kept_limit(2), 4);
        assert_eq!(kept_limit(4), 6);
        assert_eq!(kept_limit(u32::MAX), (u32::MAX as usize).saturating_add(2));
    }

    #[test]
    fn suppresses_only_wine_rsync_dynamic_mfg_noise() {
        assert!(is_wine_rsync_mfg_noise(
            "[20-14-47][streamline][error][tid:612][3s:687ms:391us]rsync.cpp:660[setDynamicMFGParams] RSYNC: setDynamicMFGParams failed with status 1"
        ));
        assert!(!is_wine_rsync_mfg_noise(
            "generic.cpp:1408[setReflexSyncFG] NvAPI_D3D_SetReflexSync(...) failed error -3"
        ));
        assert!(!is_wine_rsync_mfg_noise(
            "sl.dlss_g: DLSS Frame Generation present failed"
        ));
    }
}
