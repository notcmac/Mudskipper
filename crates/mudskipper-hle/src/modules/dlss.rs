//! NVIDIA DLSS Super Resolution in place of FSR's upscaling (`MUD_DLSS=1`),
//! on NVIDIA RTX cards, through NVIDIA Streamline (MIT; its DLLs are
//! NVIDIA's, which the user puts in a folder: `MUD_DLSS_DIR`, else `dlss`
//! beside the program).
//!
//! The title asks for AMD FidelityFX's upscaler (`super::fidelityfx`), which
//! the PC FidelityFX serves; DLSS takes the same inputs. So that stays as it
//! is (its context answers the title's queries, its render sizes), and at
//! each upscaling the textures it was given on the host (colour, depth,
//! motion vectors, exposure, output, in the states the title gives) are
//! handed to DLSS on the same list instead, with the jitter, motion-vector
//! scale, camera and reset of the upscaling. Frame generation's prepare pass
//! takes the same depth and motion vectors behind it either way.
//!
//! Streamline is used without its hooks (manual hooking: the device is ours,
//! as is the swap chain), its resources tagged per frame. Where anything is
//! missing or refused (not an NVIDIA RTX card, the files not there or not
//! signed, a size DLSS has no mode for, an evaluation refused) FSR upscales
//! as before, said once why; after a refused evaluation the rest of the run
//! stays with FSR (no switching back and forth).
//!
//! The title gives no camera matrices: a perspective of its field of view,
//! near and far planes is given (DLSS Super Resolution reads the jitter,
//! motion vectors and depth; Streamline wants the constants set).
//! `MUD_DLSS_JITTER_FLIP=1`: the jitter's sign the other way, should the
//! picture shimmer (untested on a card here: written for NVIDIA owners).

use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12GraphicsCommandList};
use windows::core::Interface;

/// The files Streamline's DLSS Super Resolution needs, in its folder.
pub const FILES: [&str; 4] = ["sl.interposer.dll", "sl.common.dll", "sl.dlss.dll", "nvngx_dlss.dll"];

/// Streamline 2.14.16, the headers this was written from.
const SDK_VERSION: u64 = (2 << 48) | (14 << 32) | (16 << 16) | 0xfedc;

const FEATURE_DLSS: u32 = 0;
const OK: i32 = 0;

// `PreferenceFlags`.
const DISABLE_CL_STATE_TRACKING: u64 = 1 << 0;
const DISABLE_DEBUG_TEXT: u64 = 1 << 1;
const USE_MANUAL_HOOKING: u64 = 1 << 2;
const FRAME_BASED_TAGGING: u64 = 1 << 7;

const RENDER_API_D3D12: u32 = 1;
const LOG_DEFAULT: u32 = 1;
/// `sl::EngineType::eCustom`.
const ENGINE_CUSTOM: u32 = 0;
/// What `slInit` is told of the engine and the project (a GUID made for
/// Mudskipper on 2026-12-05; any GUID does for a project without an
/// application ID from NVIDIA).
const ENGINE_VERSION: &CStr = c"1.0";
const PROJECT_ID: &CStr = c"42e76e91-ae2b-461d-8b90-85cdba87614d";

// `BufferType`.
const DEPTH: u32 = 0;
const MOTION_VECTORS: u32 = 1;
const INPUT_COLOR: u32 = 3;
const OUTPUT_COLOR: u32 = 4;
const EXPOSURE: u32 = 13;
/// `ResourceLifecycle::eValidUntilEvaluate`.
const VALID_UNTIL_EVALUATE: i32 = 2;

// `Boolean`.
const FALSE: i8 = 0;
const TRUE: i8 = 1;

const INVALID_FLOAT: f32 = f32::MAX;

// FidelityFX upscaler creation flags.
const FSR_HDR: u32 = 1 << 0;
const FSR_DISPLAY_RESOLUTION_MOTION_VECTORS: u32 = 1 << 1;
const FSR_JITTERED_MOTION_VECTORS: u32 = 1 << 2;
const FSR_DEPTH_INVERTED: u32 = 1 << 3;
const FSR_AUTO_EXPOSURE: u32 = 1 << 5;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid(u32, u16, u16, [u8; 8]);

/// `sl::BaseStructure`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Base {
    next: *mut c_void,
    kind: Guid,
    version: usize,
}

impl Base {
    const fn new(kind: Guid, version: usize) -> Self {
        Self { next: null_mut(), kind, version }
    }
}

const PREFERENCES: Guid = Guid(0x1ca1_0965, 0xbf8e, 0x432b, [0x8d, 0xa1, 0x67, 0x16, 0xd8, 0x79, 0xfb, 0x14]);
const VIEWPORT: Guid = Guid(0x171b_6435, 0x9b3c, 0x4fc8, [0x99, 0x94, 0xfb, 0xe5, 0x25, 0x69, 0xaa, 0xa4]);
const ADAPTER_INFO: Guid = Guid(0x0677_315f, 0xa746, 0x4492, [0x9f, 0x42, 0xcb, 0x61, 0x42, 0xc9, 0xc3, 0xd4]);
const RESOURCE: Guid = Guid(0x3a9d_70cf, 0x2418, 0x4b72, [0x83, 0x91, 0x13, 0xf8, 0x72, 0x1c, 0x72, 0x61]);
const RESOURCE_TAG: Guid = Guid(0x4c6a_5aad, 0xb445, 0x496c, [0x87, 0xff, 0x1a, 0xf3, 0x84, 0x5b, 0xe6, 0x53]);
const CONSTANTS: Guid = Guid(0xdcd3_5ad7, 0x4e4a, 0x4bad, [0xa9, 0x0c, 0xe0, 0xc4, 0x9e, 0xb2, 0x3a, 0xfe]);
const DLSS_OPTIONS: Guid = Guid(0x6ac8_26e4, 0x4c61, 0x4101, [0xa9, 0x2d, 0x63, 0x8d, 0x42, 0x10, 0x57, 0xb8]);
const DLSS_OPTIMAL: Guid = Guid(0xef1d_0957, 0xfd58, 0x4df7, [0xb5, 0x04, 0x8b, 0x69, 0xd8, 0xaa, 0x6b, 0x76]);

/// `sl::Preferences` (version 1).
#[repr(C)]
struct Preferences {
    base: Base,
    show_console: bool,
    log_level: u32,
    paths_to_plugins: *const *const u16,
    num_paths_to_plugins: u32,
    path_to_logs_and_data: *const u16,
    allocate_callback: *const c_void,
    release_callback: *const c_void,
    log_message_callback: Option<unsafe extern "C" fn(u32, *const c_char)>,
    flags: u64,
    features_to_load: *const u32,
    num_features_to_load: u32,
    application_id: u32,
    engine: u32,
    engine_version: *const c_char,
    project_id: *const c_char,
    render_api: u32,
}

/// `sl::AdapterInfo`.
#[repr(C)]
struct AdapterInfo {
    base: Base,
    luid: *const u8,
    luid_size: u32,
    vk_physical_device: *mut c_void,
}

/// `sl::ViewportHandle`.
#[repr(C)]
struct Viewport {
    base: Base,
    value: u32,
}

/// `sl::Resource`.
#[repr(C)]
struct SlResource {
    base: Base,
    kind: i8,
    native: *mut c_void,
    memory: *mut c_void,
    view: *mut c_void,
    state: u32,
    width: u32,
    height: u32,
    native_format: u32,
    mip_levels: u32,
    array_layers: u32,
    gpu_virtual_address: u64,
    flags: u32,
    usage: u32,
    internal_flags: u16,
    reserved: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Extent {
    top: u32,
    left: u32,
    width: u32,
    height: u32,
}

/// `sl::ResourceTag`.
#[repr(C)]
struct Tag {
    base: Base,
    resource: *mut SlResource,
    kind: u32,
    lifecycle: i32,
    extent: Extent,
}

type Matrix = [[f32; 4]; 4];

/// `sl::Constants` (version 2).
#[repr(C)]
struct Constants {
    base: Base,
    camera_view_to_clip: Matrix,
    clip_to_camera_view: Matrix,
    clip_to_lens_clip: Matrix,
    clip_to_prev_clip: Matrix,
    prev_clip_to_clip: Matrix,
    jitter_offset: [f32; 2],
    mvec_scale: [f32; 2],
    camera_pinhole_offset: [f32; 2],
    camera_pos: [f32; 3],
    camera_up: [f32; 3],
    camera_right: [f32; 3],
    camera_fwd: [f32; 3],
    camera_near: f32,
    camera_far: f32,
    camera_fov: f32,
    camera_aspect_ratio: f32,
    motion_vectors_invalid_value: f32,
    depth_inverted: i8,
    camera_motion_included: i8,
    motion_vectors_3d: i8,
    reset: i8,
    orthographic_projection: i8,
    motion_vectors_dilated: i8,
    motion_vectors_jittered: i8,
    min_relative_linear_depth_object_separation: f32,
}

/// `sl::DLSSOptions` (version 3).
#[repr(C)]
#[derive(Clone, Copy)]
struct DlssOptions {
    base: Base,
    mode: u32,
    output_width: u32,
    output_height: u32,
    sharpness: f32,
    pre_exposure: f32,
    exposure_scale: f32,
    color_buffers_hdr: i8,
    indicator_invert_axis_x: i8,
    indicator_invert_axis_y: i8,
    /// DLAA, quality, balanced, performance, ultra performance, ultra
    /// quality: the default preset each.
    presets: [u32; 6],
    use_auto_exposure: i8,
    alpha_upscaling_enabled: i8,
}

/// `sl::DLSSOptimalSettings`.
#[repr(C)]
#[derive(Default)]
struct OptimalSettings {
    optimal_width: u32,
    optimal_height: u32,
    optimal_sharpness: f32,
    width_min: u32,
    height_min: u32,
    width_max: u32,
    height_max: u32,
}

#[repr(C)]
struct DlssOptimal {
    base: Base,
    settings: OptimalSettings,
}

type Init = unsafe extern "C" fn(*const Preferences, u64) -> i32;
type IsFeatureSupported = unsafe extern "C" fn(u32, *const AdapterInfo) -> i32;
type SetDevice = unsafe extern "C" fn(*mut c_void) -> i32;
type NewFrameToken = unsafe extern "C" fn(*mut *mut c_void, *const u32) -> i32;
type SetConstants = unsafe extern "C" fn(*const Constants, *const c_void, *const Viewport) -> i32;
type SetTagForFrame = unsafe extern "C" fn(*const c_void, *const Viewport, *const Tag, u32, *mut c_void) -> i32;
type Evaluate = unsafe extern "C" fn(u32, *const c_void, *const *const Base, u32, *mut c_void) -> i32;
type FeatureFunction = unsafe extern "C" fn(u32, *const c_char, *mut *mut c_void) -> i32;
type SetOptions = unsafe extern "C" fn(*const Viewport, *const DlssOptions) -> i32;
type GetOptimal = unsafe extern "C" fn(*const DlssOptions, *mut DlssOptimal) -> i32;

struct Streamline {
    _library: super::fidelityfx::Library,
    new_frame_token: NewFrameToken,
    set_constants: SetConstants,
    set_tag_for_frame: SetTagForFrame,
    evaluate: Evaluate,
    set_options: SetOptions,
    get_optimal: GetOptimal,
}

// SAFETY: Streamline's functions are callable from any thread; ours are
// called under `STATE`'s lock.
unsafe impl Send for Streamline {}
// SAFETY: as above.
unsafe impl Sync for Streamline {}

static STREAMLINE: OnceLock<Streamline> = OnceLock::new();

/// What the upscalings so far asked of DLSS.
struct State {
    frame: u32,
    /// DLSS stopped for the run (an evaluation refused).
    off: bool,
    /// The last upscaling was DLSS's (else FSR's: DLSS's history is begun
    /// anew).
    used: bool,
    /// The options set, for the render and output size they were chosen
    /// for; `None` where DLSS has no mode for them.
    options: Option<([u32; 2], [u32; 2], Option<DlssOptions>)>,
}

// SAFETY: the options' `next` pointers are null (nothing they point at).
unsafe impl Send for State {}

static STATE: Mutex<State> = Mutex::new(State { frame: 0, off: false, used: false, options: None });

macro_rules! once {
    ($level:ident, $($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::$level!($($arg)*));
    }};
}

/// Whether the run asks for DLSS (`MUD_DLSS=1`).
pub fn asked() -> bool {
    std::env::var("MUD_DLSS").is_ok_and(|v| matches!(v.trim(), "1" | "on"))
}

/// The folder of Streamline's DLLs: `MUD_DLSS_DIR`, else `dlss` beside the
/// program.
pub fn folder() -> Option<PathBuf> {
    if let Some(named) = std::env::var_os("MUD_DLSS_DIR").filter(|v| !v.is_empty()) {
        return Some(named.into());
    }
    Some(std::env::current_exe().ok()?.parent()?.join("dlss"))
}

/// The files of [`FILES`] missing from `dir`.
pub fn missing(dir: &Path) -> Vec<&'static str> {
    FILES.into_iter().filter(|f| !dir.join(f).is_file()).collect()
}

/// Whether DLSS upscales (it started; not stopped).
pub fn on() -> bool {
    // NVIDIA: DLSS through NGX (`mudskipper_gpu::nv_ngx_upscales`).
    if BY_NGX.get().is_some() {
        return mudskipper_gpu::nv_ngx_upscales();
    }
    STREAMLINE.get().is_some() && !STATE.lock().unwrap_or_else(|e| e.into_inner()).off
}

/// NVIDIA only: DLSS upscales through NGX (CNF's path, in the GPU crate's
/// `nv::ngx`), the client DLSS frame generation uses too; Streamline is not
/// loaded.
static BY_NGX: OnceLock<()> = OnceLock::new();

/// Starts Streamline's DLSS on `device`, if asked for; FSR stays otherwise
/// (said why).
pub fn start(device: &ID3D12Device) {
    if !asked() {
        return;
    }
    // NVIDIA: NGX in place of Streamline where it starts (`MUD_NV_NGX`).
    if mudskipper_gpu::nv_ngx_start(device) {
        let _ = BY_NGX.set(());
        tracing::info!("DLSS: NVIDIA's NGX (the driver's DLSS) upscales in place of FSR; Streamline is not loaded (NVIDIA path, MUD_NV_NGX)");
        mudskipper_gpu::overlay::set_upscaler("NVIDIA DLSS (NGX)".to_owned());
        return;
    }
    let Some(dir) = folder() else { return };
    match load(&dir, device) {
        Ok(s) => {
            let _ = STREAMLINE.set(s);
            tracing::info!(folder = %dir.display(), "DLSS: NVIDIA Streamline's DLSS Super Resolution upscales in place of FSR");
            mudskipper_gpu::overlay::set_upscaler("NVIDIA DLSS (Streamline)".to_owned());
        }
        Err(e) => tracing::warn!(folder = %dir.display(), "DLSS was asked for (MUD_DLSS=1) and is not used, FSR upscales: {e}"),
    }
}

/// Whether the file at `path` carries a valid Authenticode signature
/// (Streamline's guide: check the interposer before loading it).
fn signed(path: &[u16]) -> bool {
    use windows_sys::Win32::Security::WinTrust::{
        WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE,
        WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE, WinVerifyTrust,
    };
    // SAFETY: plain structures, filled below; zero is their "none".
    let mut file: WINTRUST_FILE_INFO = unsafe { std::mem::zeroed() };
    file.cbStruct = size_of::<WINTRUST_FILE_INFO>() as u32;
    file.pcwszFilePath = path.as_ptr();
    // SAFETY: as above.
    let mut data: WINTRUST_DATA = unsafe { std::mem::zeroed() };
    data.cbStruct = size_of::<WINTRUST_DATA>() as u32;
    data.dwUIChoice = WTD_UI_NONE;
    data.fdwRevocationChecks = WTD_REVOKE_NONE;
    data.dwUnionChoice = WTD_CHOICE_FILE;
    data.Anonymous.pFile = &mut file;
    data.dwStateAction = WTD_STATEACTION_VERIFY;
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: a verification of a NUL-terminated path, then its state let go.
    unsafe {
        let code = WinVerifyTrust(null_mut(), &mut action, (&raw mut data).cast());
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(null_mut(), &mut action, (&raw mut data).cast());
        code == 0
    }
}

fn load(dir: &Path, device: &ID3D12Device) -> Result<Streamline, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    let lacking = missing(dir);
    if !lacking.is_empty() {
        return Err(format!("{} not in the folder (copy them from NVIDIA's Streamline SDK, 2.14 or newer)", lacking.join(", ")));
    }
    let dir = std::path::absolute(dir).map_err(|e| e.to_string())?;
    let path = dir.join(FILES[0]);
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    if !signed(&wide) {
        return Err(format!("{} is not signed (a development build of Streamline?)", FILES[0]));
    }
    let search = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
    // SAFETY: a NUL-terminated full path to the user's Streamline build.
    let module = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), search) };
    if module.is_null() {
        return Err(format!("{} did not load ({})", FILES[0], std::io::Error::last_os_error()));
    }
    let library = super::fidelityfx::Library(module);
    let find = |name: &CStr| {
        // SAFETY: a loaded module and a NUL-terminated name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }
            .map(|f| f as *const c_void)
            .ok_or_else(|| format!("{} has no {}", FILES[0], name.to_string_lossy()))
    };
    // SAFETY: Streamline's exports, with its declared signatures.
    let (init, supported, set_device, feature_function) = unsafe {
        (
            std::mem::transmute::<*const c_void, Init>(find(c"slInit")?),
            std::mem::transmute::<*const c_void, IsFeatureSupported>(find(c"slIsFeatureSupported")?),
            std::mem::transmute::<*const c_void, SetDevice>(find(c"slSetD3DDevice")?),
            std::mem::transmute::<*const c_void, FeatureFunction>(find(c"slGetFeatureFunction")?),
        )
    };
    // (Kept for the run: Streamline may keep the paths.)
    let plugins: &'static [u16] = Box::leak(dir.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>().into_boxed_slice());
    let paths: &'static [*const u16; 1] = Box::leak(Box::new([plugins.as_ptr()]));
    static FEATURES: [u32; 1] = [FEATURE_DLSS];
    let preferences = Preferences {
        base: Base::new(PREFERENCES, 1),
        show_console: false,
        log_level: LOG_DEFAULT,
        paths_to_plugins: paths.as_ptr(),
        num_paths_to_plugins: 1,
        path_to_logs_and_data: null(),
        allocate_callback: null(),
        release_callback: null(),
        log_message_callback: Some(log),
        // No downloads: no over-the-air updates or downloaded plugins.
        flags: DISABLE_CL_STATE_TRACKING | DISABLE_DEBUG_TEXT | USE_MANUAL_HOOKING | FRAME_BASED_TAGGING,
        features_to_load: FEATURES.as_ptr(),
        num_features_to_load: 1,
        // No application ID from NVIDIA: NGX (and so DLSS) starts on a
        // project's own GUID with a custom engine and its version instead;
        // with neither, Streamline says "Please provide correct application
        // id" and unloads every NGX feature (run inplace-dlss-quality,
        // 2026-12-05).
        application_id: 0,
        engine: ENGINE_CUSTOM,
        engine_version: ENGINE_VERSION.as_ptr(),
        project_id: PROJECT_ID.as_ptr(),
        render_api: RENDER_API_D3D12,
    };
    // SAFETY: Streamline's calls with structures of its layouts.
    unsafe {
        let code = init(&preferences, SDK_VERSION);
        if code != OK {
            return Err(format!("Streamline did not start (slInit: {})", result_name(code)));
        }
        let code = set_device(device.as_raw());
        if code != OK {
            return Err(format!("Streamline refused the device (slSetD3DDevice: {})", result_name(code)));
        }
        let luid = device.GetAdapterLuid();
        let adapter = AdapterInfo {
            base: Base::new(ADAPTER_INFO, 1),
            luid: (&raw const luid).cast(),
            luid_size: size_of_val(&luid) as u32,
            vk_physical_device: null_mut(),
        };
        let code = supported(FEATURE_DLSS, &adapter);
        if code != OK {
            return Err(format!("this graphics card or driver has no DLSS ({})", result_name(code)));
        }
        let function = |name: &CStr| {
            let mut f = null_mut();
            let code = feature_function(FEATURE_DLSS, name.as_ptr(), &mut f);
            if code != OK || f.is_null() {
                Err(format!("Streamline has no {} ({})", name.to_string_lossy(), result_name(code)))
            } else {
                Ok(f.cast_const())
            }
        };
        Ok(Streamline {
            new_frame_token: std::mem::transmute::<*const c_void, NewFrameToken>(find(c"slGetNewFrameToken")?),
            set_constants: std::mem::transmute::<*const c_void, SetConstants>(find(c"slSetConstants")?),
            set_tag_for_frame: std::mem::transmute::<*const c_void, SetTagForFrame>(find(c"slSetTagForFrame")?),
            evaluate: std::mem::transmute::<*const c_void, Evaluate>(find(c"slEvaluateFeature")?),
            set_options: std::mem::transmute::<*const c_void, SetOptions>(function(c"slDLSSSetOptions")?),
            get_optimal: std::mem::transmute::<*const c_void, GetOptimal>(function(c"slDLSSGetOptimalSettings")?),
            _library: library,
        })
    }
}

/// Streamline's messages, to our log.
unsafe extern "C" fn log(kind: u32, message: *const c_char) {
    if message.is_null() {
        return;
    }
    // SAFETY: a NUL-terminated message for the call.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    let text = text.trim_end();
    match kind {
        2 => tracing::warn!("Streamline: {text}"),
        1 => tracing::info!("Streamline: {text}"),
        _ => tracing::debug!("Streamline: {text}"),
    }
}

fn result_name(code: i32) -> String {
    const NAMES: [&str; 22] = [
        "ok",
        "IO error",
        "driver out of date",
        "Windows out of date",
        "hardware scheduling off",
        "device not made",
        "no supported adapter",
        "adapter not supported",
        "no plugins",
        "Vulkan error",
        "DXGI error",
        "D3D error",
        "NRD error",
        "NVAPI error",
        "Reflex error",
        "NGX failed",
        "JSON error",
        "missing proxy",
        "missing resource state",
        "invalid integration",
        "missing input",
        "not initialised",
    ];
    usize::try_from(code)
        .ok()
        .and_then(|i| NAMES.get(i))
        .map_or_else(|| format!("code {code}"), |name| format!("{name}, code {code}"))
}

/// One texture of an upscaling on the host: the resource and the D3D12
/// state it is in.
#[derive(Clone, Copy)]
pub struct Texture {
    pub resource: *mut c_void,
    pub state: u32,
}

/// What an upscaling gives DLSS: FidelityFX's, its textures the host's.
pub struct Upscaling {
    pub color: Texture,
    pub depth: Texture,
    pub motion: Texture,
    pub exposure: Option<Texture>,
    pub output: Texture,
    pub render_size: [u32; 2],
    pub output_size: [u32; 2],
    pub jitter: [f32; 2],
    pub motion_scale: [f32; 2],
    pub reset: bool,
    pub near: f32,
    pub far: f32,
    /// Vertical, in radians.
    pub fov: f32,
    pub pre_exposure: f32,
    /// FidelityFX's creation flags of the context.
    pub flags: u32,
}

/// DLSS's modes, from the most pixels rendered: DLAA, quality, balanced,
/// performance, ultra performance.
const MODES: [(u32, &str); 5] = [(6, "DLAA"), (3, "Quality"), (2, "Balanced"), (1, "Performance"), (4, "Ultra Performance")];

/// The mode whose render sizes (`ranges`, each mode's least and largest)
/// hold `render`, of [`MODES`] in order.
fn mode_for(render: [u32; 2], ranges: &[Option<([u32; 2], [u32; 2])>]) -> Option<usize> {
    ranges.iter().position(|r| {
        r.is_some_and(|(least, most)| (least[0]..=most[0]).contains(&render[0]) && (least[1]..=most[1]).contains(&render[1]))
    })
}

fn options(mode: u32, u: &Upscaling) -> DlssOptions {
    DlssOptions {
        base: Base::new(DLSS_OPTIONS, 3),
        mode,
        output_width: u.output_size[0],
        output_height: u.output_size[1],
        sharpness: 0.0,
        pre_exposure: if u.pre_exposure > 0.0 && u.pre_exposure.is_finite() { u.pre_exposure } else { 1.0 },
        exposure_scale: 1.0,
        color_buffers_hdr: if u.flags & FSR_HDR != 0 { TRUE } else { FALSE },
        indicator_invert_axis_x: FALSE,
        indicator_invert_axis_y: FALSE,
        presets: [0; 6],
        use_auto_exposure: if u.exposure.is_none() || u.flags & FSR_AUTO_EXPOSURE != 0 { TRUE } else { FALSE },
        alpha_upscaling_enabled: FALSE,
    }
}

/// The options for `u`'s sizes: the mode whose render sizes hold its
/// render size; `None` where none does.
fn choose(s: &Streamline, u: &Upscaling) -> Option<(DlssOptions, &'static str)> {
    let ranges: Vec<_> = MODES
        .iter()
        .map(|&(mode, _)| {
            let asked = options(mode, u);
            let mut optimal = DlssOptimal { base: Base::new(DLSS_OPTIMAL, 1), settings: OptimalSettings::default() };
            // SAFETY: Streamline's query with its structures.
            let code = unsafe { (s.get_optimal)(&asked, &mut optimal) };
            let o = &optimal.settings;
            (code == OK && o.width_max > 0).then_some(([o.width_min, o.height_min], [o.width_max, o.height_max]))
        })
        .collect();
    let at = mode_for(u.render_size, &ranges)?;
    Some((options(MODES[at].0, u), MODES[at].1))
}

/// A perspective for the camera, row-major, row vectors (D3D's): of a
/// vertical field of view `fov`, `aspect`, and planes `near` and `far`, the
/// depth reversed if `inverted`.
fn perspective(fov: f32, aspect: f32, near: f32, far: f32, inverted: bool) -> Matrix {
    let y = 1.0 / (fov * 0.5).tan();
    let x = y / aspect;
    let (n, f) = if inverted { (far, near) } else { (near, far) };
    let (a, b) = if f.is_finite() { (f / (f - n), -n * f / (f - n)) } else { (1.0, -n) };
    [[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, a, 1.0], [0.0, 0.0, b, 0.0]]
}

/// The inverse of `m`, if it has one.
fn inverse(m: &Matrix) -> Option<Matrix> {
    let mut a = *m;
    let mut out = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
    for c in 0..4 {
        let p = (c..4).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        if a[p][c].abs() < 1e-12 {
            return None;
        }
        a.swap(c, p);
        out.swap(c, p);
        let d = a[c][c];
        for k in 0..4 {
            a[c][k] /= d;
            out[c][k] /= d;
        }
        for r in 0..4 {
            if r != c {
                let f = a[r][c];
                for k in 0..4 {
                    a[r][k] -= f * a[c][k];
                    out[r][k] -= f * out[c][k];
                }
            }
        }
    }
    Some(out)
}

const IDENTITY: Matrix = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

fn constants(u: &Upscaling, reset: bool) -> Constants {
    let [w, h] = u.render_size.map(|v| v.max(1) as f32);
    let inverted = u.flags & FSR_DEPTH_INVERTED != 0;
    let (near, far) = (u.near.min(u.far), u.near.max(u.far));
    let near = if near > 0.0 && near.is_finite() { near } else { 0.1 };
    let fov = if u.fov > 0.0 && u.fov < std::f32::consts::PI { u.fov } else { 1.0 };
    let view_to_clip = perspective(fov, w / h, near, far, inverted);
    // Motion vectors in pixels after FSR's scale: of the render or the
    // output size, made a share of it.
    let [mw, mh] = if u.flags & FSR_DISPLAY_RESOLUTION_MOTION_VECTORS != 0 { u.output_size } else { u.render_size }
        .map(|v| v.max(1) as f32);
    let flip = if std::env::var("MUD_DLSS_JITTER_FLIP").is_ok_and(|v| v.trim() == "1") { -1.0 } else { 1.0 };
    let boolean = |b: bool| if b { TRUE } else { FALSE };
    Constants {
        base: Base::new(CONSTANTS, 2),
        camera_view_to_clip: view_to_clip,
        clip_to_camera_view: inverse(&view_to_clip).unwrap_or(IDENTITY),
        clip_to_lens_clip: IDENTITY,
        clip_to_prev_clip: IDENTITY,
        prev_clip_to_clip: IDENTITY,
        jitter_offset: u.jitter.map(|j| j * flip),
        mvec_scale: [u.motion_scale[0] / mw, u.motion_scale[1] / mh],
        camera_pinhole_offset: [0.0, 0.0],
        camera_pos: [0.0, 0.0, 0.0],
        camera_up: [0.0, 1.0, 0.0],
        camera_right: [1.0, 0.0, 0.0],
        camera_fwd: [0.0, 0.0, 1.0],
        camera_near: near,
        camera_far: if far.is_finite() && far > near { far } else { near * 1e6 },
        camera_fov: fov,
        camera_aspect_ratio: w / h,
        motion_vectors_invalid_value: INVALID_FLOAT,
        depth_inverted: boolean(inverted),
        camera_motion_included: TRUE,
        motion_vectors_3d: FALSE,
        reset: boolean(reset),
        orthographic_projection: FALSE,
        motion_vectors_dilated: FALSE,
        motion_vectors_jittered: boolean(u.flags & FSR_JITTERED_MOTION_VECTORS != 0),
        min_relative_linear_depth_object_separation: 40.0,
    }
}

fn resource(t: Texture) -> SlResource {
    // SAFETY: a live texture the caller holds.
    let desc = unsafe { windows::Win32::Graphics::Direct3D12::ID3D12Resource::from_raw_borrowed(&t.resource) }
        // SAFETY: as above.
        .map(|r| unsafe { r.GetDesc() })
        .unwrap_or_default();
    SlResource {
        base: Base::new(RESOURCE, 1),
        kind: 0,
        native: t.resource,
        memory: null_mut(),
        view: null_mut(),
        state: t.state,
        width: desc.Width as u32,
        height: desc.Height,
        native_format: desc.Format.0 as u32,
        mip_levels: u32::from(desc.MipLevels),
        array_layers: u32::from(desc.DepthOrArraySize),
        gpu_virtual_address: 0,
        flags: desc.Flags.0 as u32,
        usage: 0,
        internal_flags: 0,
        reserved: 0,
    }
}

/// Records DLSS's upscaling of `u` on `list` (the title's host list, open);
/// false: FSR upscales it (DLSS is off, or has no mode for its sizes, or
/// refused: then off for the run).
pub fn evaluate(list: &ID3D12GraphicsCommandList, u: &Upscaling) -> bool {
    // NVIDIA: DLSS through NGX (`mudskipper_gpu::nv_ngx_upscale`).
    if BY_NGX.get().is_some() {
        let t = |t: Texture| mudskipper_gpu::NvTexture { resource: t.resource, state: t.state };
        return mudskipper_gpu::nv_ngx_upscale(
            list,
            &mudskipper_gpu::NvUpscale {
                color: t(u.color),
                depth: t(u.depth),
                motion: t(u.motion),
                exposure: u.exposure.map(t),
                output: t(u.output),
                render: u.render_size,
                output_size: u.output_size,
                max_render: u.render_size,
                jitter: u.jitter,
                motion_scale: u.motion_scale,
                reset: u.reset,
                pre_exposure: u.pre_exposure,
                frame_ms: 0.0,
                flags: u.flags,
            },
        );
    }
    let Some(s) = STREAMLINE.get() else { return false };
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if state.off {
        return false;
    }
    if state.options.as_ref().is_none_or(|(r, o, _)| (*r, *o) != (u.render_size, u.output_size)) {
        let chosen = choose(s, u);
        match &chosen {
            Some((_, name)) => {
                tracing::info!(mode = name, render = ?u.render_size, output = ?u.output_size, "DLSS: mode for the upscaling's sizes");
                mudskipper_gpu::overlay::set_upscaler(format!(
                    "NVIDIA DLSS {name} (Streamline) · {}×{} → {}×{}",
                    u.render_size[0], u.render_size[1], u.output_size[0], u.output_size[1]
                ));
            }
            None => {
                tracing::warn!(render = ?u.render_size, output = ?u.output_size, "DLSS has no mode for these sizes; FSR upscales them");
            }
        }
        state.options = Some((u.render_size, u.output_size, chosen.map(|(o, _)| o)));
        state.used = false;
    }
    let Some((_, _, Some(options))) = state.options else {
        state.used = false;
        return false;
    };
    state.frame = state.frame.wrapping_add(1);
    let frame = state.frame;
    let viewport = Viewport { base: Base::new(VIEWPORT, 1), value: 0 };
    let reset = u.reset || !state.used;
    let constants = constants(u, reset);
    let mut color = resource(u.color);
    let mut depth = resource(u.depth);
    let mut motion = resource(u.motion);
    let mut output = resource(u.output);
    let mut exposure = u.exposure.map(resource);
    let render = Extent { top: 0, left: 0, width: u.render_size[0], height: u.render_size[1] };
    let shown = Extent { top: 0, left: 0, width: u.output_size[0], height: u.output_size[1] };
    let motion_extent = if u.flags & FSR_DISPLAY_RESOLUTION_MOTION_VECTORS != 0 { shown } else { render };
    let tag = |resource: &mut SlResource, kind: u32, extent: Extent| Tag {
        base: Base::new(RESOURCE_TAG, 1),
        resource,
        kind,
        lifecycle: VALID_UNTIL_EVALUATE,
        extent,
    };
    let mut tags = vec![
        tag(&mut color, INPUT_COLOR, render),
        tag(&mut depth, DEPTH, render),
        tag(&mut motion, MOTION_VECTORS, motion_extent),
        tag(&mut output, OUTPUT_COLOR, shown),
    ];
    if let Some(e) = exposure.as_mut() {
        tags.push(tag(e, EXPOSURE, Extent::default()));
    }
    let commands = list.as_raw();
    // SAFETY: Streamline's calls with structures of its layouts, all alive
    // through them; the list is open, its textures in the states given.
    let step = unsafe {
        let mut token = null_mut();
        let code = (s.new_frame_token)(&mut token, &frame);
        if code != OK || token.is_null() {
            Err(("slGetNewFrameToken", code))
        } else if let c @ 1.. = (s.set_constants)(&constants, token, &viewport) {
            Err(("slSetConstants", c))
        } else if let c @ 1.. = (s.set_tag_for_frame)(token, &viewport, tags.as_ptr(), tags.len() as u32, commands) {
            Err(("slSetTagForFrame", c))
        } else if let c @ 1.. = (s.set_options)(&viewport, &options) {
            Err(("slDLSSSetOptions", c))
        } else {
            let inputs = [(&raw const viewport).cast::<Base>()];
            match (s.evaluate)(FEATURE_DLSS, token, inputs.as_ptr(), 1, commands) {
                OK => Ok(()),
                c => Err(("slEvaluateFeature", c)),
            }
        }
    };
    match step {
        Ok(()) => {
            if !state.used {
                tracing::info!(render = ?u.render_size, output = ?u.output_size, "DLSS upscaled (its first, or after FSR)");
            }
            state.used = true;
            true
        }
        Err((call, code)) => {
            once!(warn, call, code, "DLSS refused an upscaling; FSR upscales from here on");
            tracing::warn!(call, result = result_name(code), "DLSS: the upscaling refused");
            state.off = true;
            state.used = false;
            mudskipper_gpu::overlay::set_upscaler("AMD FSR (PC FidelityFX), DLSS refused".to_owned());
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structures_have_streamlines_layouts() {
        assert_eq!(size_of::<Base>(), 32);
        assert_eq!(std::mem::offset_of!(Preferences, flags), 88);
        assert_eq!(std::mem::offset_of!(Preferences, render_api), 136);
        assert_eq!(std::mem::offset_of!(SlResource, native), 40);
        assert_eq!(std::mem::offset_of!(SlResource, gpu_virtual_address), 88);
        assert_eq!(size_of::<SlResource>(), 112);
        assert_eq!(std::mem::offset_of!(Tag, extent), 48);
        assert_eq!(std::mem::offset_of!(Constants, jitter_offset), 32 + 5 * 64);
        assert_eq!(std::mem::offset_of!(Constants, camera_near), 32 + 5 * 64 + 24 + 48);
        assert_eq!(std::mem::offset_of!(Constants, min_relative_linear_depth_object_separation), 32 + 5 * 64 + 24 + 48 + 20 + 8);
        assert_eq!(std::mem::offset_of!(DlssOptions, presets), 32 + 24 + 4);
        assert_eq!(size_of::<DlssOptions>(), 32 + 24 + 4 + 24 + 4);
    }

    #[test]
    fn the_mode_is_the_first_that_holds_the_render_size() {
        let r = |l: u32, m: u32| Some(([l, l], [m, m]));
        // DLAA renders the output size; quality two thirds of it.
        let ranges = [r(2160, 2160), r(1440, 2160), r(1253, 2160), r(1080, 2160), r(720, 2160)];
        assert_eq!(mode_for([2160, 2160], &ranges), Some(0));
        assert_eq!(mode_for([1440, 1440], &ranges), Some(1));
        assert_eq!(mode_for([1100, 1100], &ranges), Some(3));
        assert_eq!(mode_for([600, 600], &ranges), None);
        assert_eq!(mode_for([1440, 1440], &[None, r(1440, 2160)]), Some(1));
    }

    #[test]
    fn the_perspective_inverts() {
        let p = perspective(1.0, 16.0 / 9.0, 0.1, 1000.0, true);
        let i = inverse(&p).unwrap();
        for r in 0..4 {
            for c in 0..4 {
                let v: f32 = (0..4).map(|k| p[r][k] * i[k][c]).sum();
                assert!((v - f32::from(u8::from(r == c))).abs() < 1e-3, "{r},{c}: {v}");
            }
        }
        assert!(inverse(&[[0.0; 4]; 4]).is_none());
    }

    #[test]
    fn motion_vectors_are_made_a_share_of_their_size() {
        let t = Texture { resource: null_mut(), state: 0 };
        let u = Upscaling {
            color: t,
            depth: t,
            motion: t,
            exposure: None,
            output: t,
            render_size: [1920, 1080],
            output_size: [3840, 2160],
            jitter: [0.25, -0.25],
            motion_scale: [1920.0, -1080.0],
            reset: false,
            near: 0.1,
            far: f32::INFINITY,
            fov: 1.0,
            pre_exposure: 1.0,
            flags: FSR_DEPTH_INVERTED,
        };
        let c = constants(&u, true);
        assert_eq!(c.mvec_scale, [1.0, -1.0]);
        assert_eq!((c.depth_inverted, c.reset, c.motion_vectors_jittered), (TRUE, TRUE, FALSE));
        assert!(c.camera_far.is_finite() && c.camera_far > c.camera_near);
        let display = Upscaling { flags: FSR_DISPLAY_RESOLUTION_MOTION_VECTORS, ..u };
        assert_eq!(constants(&display, false).mvec_scale, [0.5, -0.5]);
        // No exposure texture: DLSS's own.
        assert_eq!(options(3, &display).use_auto_exposure, TRUE);
    }
}
