//! AMD FidelityFX frame generation (FSR frame interpolation) on top of the
//! PC FSR upscaler (`mudskipper_hle::modules::fidelityfx`). Opt-in:
//! `MUD_FSR_FRAMEGEN=1` (`0` off; unset: what the menu saved last, off
//! by default), and only with the PC upscaler (-Fsr3/-Fsr4K), whose
//! dispatch has the depth, motion vectors and camera values it needs.
//!
//! Pieces:
//! - [`use_dir`]: `amd_fidelityfx_framegeneration_dx12.dll` from the same
//!   folder as the upscaler (`MUD_FIDELITYFX_DIR`). Missing, a warning
//!   says which file of which release to copy there, and the run upscales
//!   only.
//! - The presenter (`crate::host`) makes its swap chain through the DLL
//!   ([`Swap::create`]): FFX's frame-interpolation swap chain, which stands
//!   in for the DXGI one (same buffers, same `Present`), presents the real
//!   frames and the generated ones in between on its own thread, and paces
//!   them.
//! - [`prepare`], called by the upscaler bridge right after it recorded the
//!   title's upscaling on the title's list: the same depth and motion
//!   vectors in the same states, the jitter, the frame time and the camera
//!   values go to FFX's prepare pass on that list. The frame generation
//!   context is made at the first one, for the swap chain's size and format
//!   and the upscaler's flags and largest render size.
//! - Per present ([`Swap::before_present`]): the configuration (on or off,
//!   the frame number, the picture's rectangle in the buffer); generation
//!   runs for a present only when a prepare was recorded for it (the title's
//!   menus and loading screens skip the upscaler: they are shown as they are).
//!   The menu's switch ([`crate::live::FRAMEGEN`]) turns it on and off from
//!   one frame to the next; the swap chain stays FFX's.
//! - Our overlay is drawn into a texture of its own that FFX lays over each
//!   presented frame, real and generated ([`Swap::overlay`]), so it is not
//!   interpolated. The title's HUD is kept out of interpolation by the
//!   picture as it was before the title's UI composite, given to FFX as the
//!   HUD-less picture ([`hudless_on`], [`capture_hudless`], [`Swap::hudless`]).
//!
//! The FFI below is written by hand after the public API headers of AMD's
//! FidelityFX SDK v2.4.0 (`ffx_api.h`, `ffx_api_types.h`,
//! `ffx_framegeneration.h`, `dx12/ffx_api_framegeneration_dx12.h`;
//! Copyright (c) Advanced Micro Devices, Inc., MIT licence): type ids and
//! the layouts of the few descriptions used, nothing else of the headers.

use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

/// The DLL frame generation needs, next to the upscaler's.
pub const DLL: &str = "amd_fidelityfx_framegeneration_dx12.dll";
/// Where it comes from: the release the folder's other two DLLs are of.
pub const SOURCE: &str = "AMD FidelityFX SDK v2.4.0 (github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK, release v2.4.0), file Kits/FidelityFX/signedbin/amd_fidelityfx_framegeneration_dx12.dll";

/// The API's type ids and descriptions (see the module's note).
#[allow(dead_code)]
mod ffi {
    use std::ffi::c_void;

    pub const OK: u32 = 0;
    pub const UNKNOWN_DESCTYPE: u32 = 2;
    pub const NO_PROVIDER: u32 = 4;
    pub const PARAMETER: u32 = 6;
    pub const NO_SUPPORT_NEW_DESCTYPE: u32 = 7;

    pub const BACKEND_DX12: u64 = 2;
    pub const GET_VERSIONS: u64 = 4;
    pub const OVERRIDE_VERSION: u64 = 5;
    pub const GET_PROVIDER_VERSION: u64 = 6;

    pub const CREATE_FRAMEGENERATION: u64 = 0x2_0001;
    pub const CONFIGURE_FRAMEGENERATION: u64 = 0x2_0002;
    pub const DISPATCH_FRAMEGENERATION: u64 = 0x2_0003;
    pub const PREPARE: u64 = 0x2_0004;
    pub const PREPARE_V2: u64 = 0x2_000c;
    pub const CREATE_FRAMEGENERATION_VERSION: u64 = 0x2_000e;
    /// 4.0.2, as `(major << 22) | (minor << 12) | patch`.
    pub const FRAMEGENERATION_VERSION: u32 = (4 << 22) | 2;

    pub const SWAPCHAIN_FOR_HWND: u64 = 0x3_0006;
    pub const SWAPCHAIN_REGISTER_UI: u64 = 0x3_0002;
    pub const SWAPCHAIN_WAIT_FOR_PRESENTS: u64 = 0x3_0007;
    pub const SWAPCHAIN_VERSION: u64 = 0x3_000b;
    /// 4.0.0.
    pub const SWAPCHAIN_DX12_VERSION: u32 = 4 << 22;

    // Creation flags of frame generation (bits 1 to 4 are the upscaler's).
    pub const DISPLAY_RESOLUTION_MOTION_VECTORS: u32 = 1 << 1;
    pub const MOTION_VECTORS_JITTER_CANCELLATION: u32 = 1 << 2;
    pub const DEPTH_INVERTED: u32 = 1 << 3;
    pub const DEPTH_INFINITE: u32 = 1 << 4;
    pub const HIGH_DYNAMIC_RANGE: u32 = 1 << 5;

    // Composition of the UI texture.
    pub const UI_PREMULTIPLIED: u32 = 1 << 0;
    pub const UI_DOUBLE_BUFFERED: u32 = 1 << 1;

    // Resource description values.
    pub const TEXTURE_2D: u32 = 2;
    pub const USAGE_RENDER_TARGET: u32 = 1;
    pub const STATE_PIXEL_COMPUTE_READ: u32 = 0x4 | 0x8;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Header {
        pub kind: u64,
        pub next: *mut Header,
    }

    impl Header {
        pub const fn new(kind: u64) -> Header {
            Header {
                kind,
                next: std::ptr::null_mut(),
            }
        }
    }

    /// A resource, its description (type, format, width, height, depth,
    /// mips, flags, usage) and its state.
    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Resource {
        pub resource: *mut c_void,
        pub description: [u32; 8],
        pub state: u32,
    }

    impl Resource {
        pub const EMPTY: Resource = Resource {
            resource: std::ptr::null_mut(),
            description: [0; 8],
            state: 0,
        };
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Rect {
        pub left: i32,
        pub top: i32,
        pub width: i32,
        pub height: i32,
    }

    #[repr(C)]
    pub struct Backend {
        pub header: Header,
        pub device: *mut c_void,
    }

    #[repr(C)]
    pub struct Version {
        pub header: Header,
        pub version: u32,
    }

    #[repr(C)]
    pub struct OverrideVersion {
        pub header: Header,
        pub id: u64,
    }

    #[repr(C)]
    pub struct GetVersions {
        pub header: Header,
        pub create_kind: u64,
        pub device: *mut c_void,
        pub count: *mut u64,
        pub ids: *mut u64,
        pub names: *mut *const std::ffi::c_char,
    }

    #[repr(C)]
    pub struct ProviderVersion {
        pub header: Header,
        pub id: u64,
        pub name: *const std::ffi::c_char,
    }

    #[repr(C)]
    pub struct CreateFrameGeneration {
        pub header: Header,
        pub flags: u32,
        pub display_size: [u32; 2],
        pub max_render_size: [u32; 2],
        pub back_buffer_format: u32,
    }

    pub type Generate = unsafe extern "C" fn(*mut DispatchFrameGeneration, *mut c_void) -> u32;
    pub type PresentCallback = unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32;

    #[repr(C)]
    pub struct ConfigureFrameGeneration {
        pub header: Header,
        pub swap_chain: *mut c_void,
        pub present_callback: Option<PresentCallback>,
        pub present_callback_context: *mut c_void,
        pub generate: Option<Generate>,
        pub generate_context: *mut c_void,
        pub enabled: bool,
        pub allow_async: bool,
        pub hudless: Resource,
        pub flags: u32,
        pub only_generated: bool,
        pub rect: Rect,
        pub frame: u64,
    }

    /// What the swap chain asks the generation callback to record.
    #[repr(C)]
    pub struct DispatchFrameGeneration {
        pub header: Header,
        pub list: *mut c_void,
        pub present_color: Resource,
        pub outputs: [Resource; 4],
        pub generated: u32,
        pub reset: bool,
        pub transfer_function: u32,
        pub luminance: [f32; 2],
        pub rect: Rect,
        pub frame: u64,
    }

    /// The prepare pass, as the SDK first had it (no camera vectors).
    #[repr(C)]
    pub struct Prepare {
        pub header: Header,
        pub frame: u64,
        pub flags: u32,
        pub list: *mut c_void,
        pub render_size: [u32; 2],
        pub jitter: [f32; 2],
        pub motion_scale: [f32; 2],
        pub frame_time_ms: f32,
        pub reset: bool,
        pub near: f32,
        pub far: f32,
        pub fov: f32,
        pub meters: f32,
        pub depth: Resource,
        pub motion: Resource,
    }

    /// The prepare pass with the camera's position and axes.
    #[repr(C)]
    pub struct PrepareV2 {
        pub v1: Prepare,
        pub position: [f32; 3],
        pub up: [f32; 3],
        pub right: [f32; 3],
        pub forward: [f32; 3],
    }

    #[repr(C)]
    pub struct SwapChainForHwnd {
        pub header: Header,
        pub swap_chain: *mut *mut c_void,
        pub hwnd: *mut c_void,
        pub desc: *mut c_void,
        pub fullscreen: *mut c_void,
        pub factory: *mut c_void,
        pub queue: *mut c_void,
    }

    #[repr(C)]
    pub struct RegisterUi {
        pub header: Header,
        pub ui: Resource,
        pub flags: u32,
    }

    const _: () = assert!(size_of::<Resource>() == 48);
    const _: () = assert!(size_of::<CreateFrameGeneration>() == 40);
    const _: () = assert!(size_of::<ConfigureFrameGeneration>() == 144);
    const _: () = assert!(std::mem::offset_of!(ConfigureFrameGeneration, hudless) == 64);
    const _: () = assert!(std::mem::offset_of!(ConfigureFrameGeneration, rect) == 120);
    const _: () = assert!(std::mem::offset_of!(DispatchFrameGeneration, reset) == 268);
    const _: () = assert!(size_of::<DispatchFrameGeneration>() == 312);
    const _: () = assert!(std::mem::offset_of!(Prepare, list) == 32);
    const _: () = assert!(std::mem::offset_of!(Prepare, near) == 72);
    const _: () = assert!(std::mem::offset_of!(Prepare, depth) == 88);
    const _: () = assert!(size_of::<Prepare>() == 184);
    const _: () = assert!(size_of::<PrepareV2>() == 232);
    const _: () = assert!(size_of::<SwapChainForHwnd>() == 64);
    const _: () = assert!(size_of::<RegisterUi>() == 72);
}

pub use ffi::Resource;

type Create = unsafe extern "C" fn(*mut *mut c_void, *mut ffi::Header, *const c_void) -> u32;
type Destroy = unsafe extern "C" fn(*mut *mut c_void, *const c_void) -> u32;
type Call = unsafe extern "C" fn(*mut *mut c_void, *mut ffi::Header) -> u32;

struct Api {
    _library: Library,
    create: Create,
    destroy: Destroy,
    configure: Call,
    dispatch: Call,
    /// The frame generation provider asked for (the newest FSR 3.1), and
    /// its name; `None`: the DLL's default.
    provider: Option<(u64, String)>,
}

struct Library(windows_sys::Win32::Foundation::HMODULE);

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: this owns the reference LoadLibraryExW returned.
        unsafe { windows_sys::Win32::Foundation::FreeLibrary(self.0) };
    }
}

// SAFETY: a loaded module's code and its handle.
unsafe impl Send for Api {}
// SAFETY: as above.
unsafe impl Sync for Api {}

static API: OnceLock<Api> = OnceLock::new();

/// What this run's frame generation is, for the menu and the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    /// Not asked for.
    Off,
    /// Asked for without the PC upscaler.
    NoUpscaler,
    /// Asked for; the DLL is not in the folder (its path).
    Missing(PathBuf),
    /// Asked for; the DLL or its swap chain failed (why).
    Failed(String),
    /// The DLL is loaded; no swap chain yet.
    Loaded,
    /// The swap chain is FFX's: generation switches from frame to frame.
    Ready,
    /// The swap chain is a plain one: our in-between frames are shown by our
    /// own thread ([`own_pacer`]).
    Own,
}

/// `MUD_FG_OWN_PACER=1` (off by default): frame generation without FFX's
/// swap chain (from larp, `fsrfg.rs` and `dlssfg.rs`). The swap chain is a
/// plain DXGI one; our in-between frames (`crate::interp`, the game's
/// motion) are made at the game's present and shown by our own thread,
/// evenly over the game's frame time, at 2x as at 3x and 4x
/// (`crate::host::multi`). FFX's prepare pass is not recorded and no FFX
/// context is made: the game's motion is still stashed for our frames.
/// With frame generation off, nothing of FFX's is in place. Frames our
/// method cannot make (no game motion, as in menus) are shown as they are.
pub(crate) fn own_pacer() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_FG_OWN_PACER").is_some_and(|v| v == "1"))
}

/// The presenter's swap chain is made or its buffers changed: with our own
/// pacer ([`Status::Own`]), the size and format the game's motion is stashed
/// for.
pub(crate) fn presenting(size: (u32, u32), format: DXGI_FORMAT) {
    if status() != Status::Own {
        return;
    }
    if let Some(s) = state().as_mut() {
        s.display = Some(Display { swap_chain: 0, size, format });
    }
}

static STATUS: Mutex<Status> = Mutex::new(Status::Off);

fn set_status(status: Status) {
    *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = status;
}

pub(crate) fn status() -> Status {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// `MUD_FSR_FRAMEGEN` (`1` on, `0` off), else what the menu saved
/// (`fsr_framegen`), else off.
fn parse_asked(variable: Option<&str>, saved: Option<&str>) -> bool {
    match variable.map(str::trim) {
        Some(v) if !v.is_empty() => v != "0",
        _ => saved.is_some_and(|v| v.trim() == "1"),
    }
}

/// Whether this run asks for frame generation (read once).
pub fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| {
        parse_asked(
            std::env::var("MUD_FSR_FRAMEGEN").ok().as_deref(),
            crate::overlay::saved("fsr_framegen").as_deref(),
        )
    })
}

/// Frame generation was asked for but the run has no PC upscaler.
pub fn no_upscaler() {
    if asked() {
        tracing::warn!(
            "FidelityFX frame generation was asked for (MUD_FSR_FRAMEGEN) but the run has no PC FSR upscaler (-Fsr3 or -Fsr4K, MUD_FSR_4K), whose depth and motion vectors it needs: not used"
        );
        set_status(Status::NoUpscaler);
    }
}

/// Loads the frame generation DLL from `dir` (the upscaler's folder) if
/// frame generation is asked for. Without it, says what to copy there.
pub fn use_dir(dir: &Path) {
    // (Asked for or not: the swap chain is FFX's from the start of a run with
    // the upscaler, so the menu turns generation on while playing.)
    if API.get().is_some() {
        return;
    }
    let path = dir.join(DLL);
    if !path.is_file() && !asked() {
        return;
    }
    if !path.is_file() {
        tracing::warn!(
            folder = %dir.display(),
            file = DLL,
            from = SOURCE,
            "FidelityFX frame generation was asked for (MUD_FSR_FRAMEGEN) but its DLL is not in the FidelityFX folder: upscaling only. Copy the file named here from the release named here into that folder"
        );
        set_status(Status::Missing(path));
        return;
    }
    match load(&path) {
        Ok(api) => {
            let provider = api
                .provider
                .as_ref()
                .map_or("the DLL's default", |(_, name)| name.as_str())
                .to_owned();
            if API.set(api).is_ok() {
                tracing::info!(folder = %dir.display(), provider, "FidelityFX: frame generation loaded; the swap chain is made through it");
                set_status(Status::Loaded);
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "FidelityFX frame generation could not be used: upscaling only");
            set_status(Status::Failed(e));
        }
    }
}

fn load(path: &Path) -> Result<Api, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
        LoadLibraryExW,
    };
    let path = std::path::absolute(path).map_err(|e| e.to_string())?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a NUL-terminated full path; its own folder and System32 only.
    let module = unsafe {
        LoadLibraryExW(
            wide.as_ptr(),
            null_mut(),
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        return Err(format!(
            "{DLL} did not load ({})",
            std::io::Error::last_os_error()
        ));
    }
    let library = Library(module);
    let find = |name: &CStr| {
        // SAFETY: a loaded module and a NUL-terminated name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }
            .map(|f| f as *const c_void)
            .ok_or_else(|| format!("{DLL} has no {}", name.to_string_lossy()))
    };
    // SAFETY: the API's exports, with its signatures.
    let (create, destroy, configure, query, dispatch) = unsafe {
        (
            std::mem::transmute::<*const c_void, Create>(find(c"ffxCreateContext")?),
            std::mem::transmute::<*const c_void, Destroy>(find(c"ffxDestroyContext")?),
            std::mem::transmute::<*const c_void, Call>(find(c"ffxConfigure")?),
            std::mem::transmute::<*const c_void, Call>(find(c"ffxQuery")?),
            std::mem::transmute::<*const c_void, Call>(find(c"ffxDispatch")?),
        )
    };
    let device = crate::host::host()
        .ok_or("there is no host GPU")?
        .device
        .clone();
    let offered = versions(query, &device);
    tracing::info!(
        offered = ?offered.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(),
        "FidelityFX: frame generation versions the SDK offers this adapter"
    );
    // (FSR 4's generation where the SDK offers it for the card, with a fixed
    // camera in place of the one the title's upscaling does not give: seen
    // from above, 3.1 left a faint second copy of cars and people on the road
    // beside them. `MUD_FRAMEGEN_VERSION=3`: 3.1.)
    let four = std::env::var_os("MUD_FRAMEGEN_VERSION").is_none_or(|v| v != "3");
    let newest = offered.iter().position(|(_, name)| name.starts_with("4.")).filter(|_| four);
    let provider = newest.or_else(|| choose(&offered)).map(|at| offered[at].clone());
    if newest.is_some() {
        PREPARE_V2.store(true, Relaxed);
    }
    if provider.is_none() {
        tracing::warn!(
            "FidelityFX: no FSR 3.1 frame generation offered; the DLL's default is used, without the camera position it may want (the upscaler's dispatch has none)"
        );
    }
    Ok(Api {
        _library: library,
        create,
        destroy,
        configure,
        dispatch,
        provider,
    })
}

/// The frame generation versions offered for the device: ids and names.
fn versions(query: Call, device: &ID3D12Device) -> Vec<(u64, String)> {
    let mut count = 0u64;
    let mut q = ffi::GetVersions {
        header: ffi::Header::new(ffi::GET_VERSIONS),
        create_kind: ffi::CREATE_FRAMEGENERATION,
        device: device.as_raw(),
        count: &mut count,
        ids: null_mut(),
        names: null_mut(),
    };
    // SAFETY: a version query naming the host device.
    if unsafe { query(null_mut(), &mut q.header) } != ffi::OK || count == 0 {
        return Vec::new();
    }
    let mut ids = vec![0u64; count as usize];
    let mut names = vec![null::<c_char>(); count as usize];
    (q.ids, q.names) = (ids.as_mut_ptr(), names.as_mut_ptr());
    // SAFETY: as above, with room for `count` entries.
    if unsafe { query(null_mut(), &mut q.header) } != ffi::OK {
        return Vec::new();
    }
    ids.into_iter()
        .zip(names)
        .take(count as usize)
        .filter(|(_, n)| !n.is_null())
        // SAFETY: NUL-terminated names the DLL keeps.
        .map(|(id, n)| {
            (
                id,
                unsafe { CStr::from_ptr(n) }.to_string_lossy().into_owned(),
            )
        })
        .collect()
}

/// `3.1.6` → 6; any other version (`4.0.2`, `3.10.0`) → `None`.
fn fsr_3_1_patch(name: &str) -> Option<u32> {
    let name = name.trim();
    let name = match name.get(..3) {
        Some(head) if head.eq_ignore_ascii_case("fsr") => name[3..].trim_start(),
        _ => name,
    };
    let name = name.strip_prefix(['v', 'V']).unwrap_or(name);
    let patch = name.strip_prefix("3.1.")?;
    let digits = patch.len() - patch.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    patch[..digits].parse().ok()
}

/// The newest FSR 3.1 frame generation offered: it works from the depth and
/// motion vectors the upscaler has; FSR 4's wants the camera's position and
/// axes, which the title's upscaling does not give.
fn choose(offered: &[(u64, String)]) -> Option<usize> {
    offered
        .iter()
        .enumerate()
        .filter_map(|(at, (_, name))| fsr_3_1_patch(name).map(|patch| (patch, at)))
        .max_by_key(|&(patch, _)| patch)
        .map(|(_, at)| at)
}

/// The FFX surface format of a swap chain format.
fn surface_format(format: DXGI_FORMAT) -> Option<u32> {
    Some(match format {
        DXGI_FORMAT_R16G16B16A16_FLOAT => 4,
        DXGI_FORMAT_R8G8B8A8_UNORM => 10,
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => 12,
        DXGI_FORMAT_B8G8R8A8_UNORM => 14,
        DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => 15,
        DXGI_FORMAT_R10G10B10A2_UNORM => 17,
        _ => return None,
    })
}

/// Frame generation's creation flags from the upscaler's (the same bits for
/// motion vectors at display resolution, jitter cancellation, inverted and
/// infinite depth) and the swap chain's format (scRGB is HDR).
fn create_flags(upscaler: u32, format: DXGI_FORMAT) -> u32 {
    let shared = ffi::DISPLAY_RESOLUTION_MOTION_VECTORS
        | ffi::MOTION_VECTORS_JITTER_CANCELLATION
        | ffi::DEPTH_INVERTED
        | ffi::DEPTH_INFINITE;
    // (And HDR10, PQ in 10 bits, while it is shown: `crate::hdr`.)
    let hdr = if format == DXGI_FORMAT_R16G16B16A16_FLOAT || (format == DXGI_FORMAT_R10G10B10A2_UNORM && crate::hdr::active()) {
        ffi::HIGH_DYNAMIC_RANGE
    } else {
        0
    };
    (upscaler & shared) | hdr
}

/// What a frame generation context is made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    display: (u32, u32),
    format: u32,
    flags: u32,
    max_render: [u32; 2],
}

/// A frame generation context. The handle is boxed: its address is the
/// generation callback's context.
struct Generator {
    handle: Box<*mut c_void>,
    key: Key,
}

impl Generator {
    fn slot(&mut self) -> *mut *mut c_void {
        &mut *self.handle
    }
}

/// The swap chain as frame generation sees it.
#[derive(Clone, Copy)]
struct Display {
    swap_chain: usize,
    size: (u32, u32),
    format: DXGI_FORMAT,
}

#[derive(Default)]
struct State {
    /// The swap chain context (boxed: its address is passed to every call).
    swap: Option<Box<*mut c_void>>,
    display: Option<Display>,
    current: Option<Generator>,
    /// Replaced contexts, with the frame they were replaced at: title lists
    /// recorded before may still run their prepare passes, so they go a few
    /// frames later.
    retired: Vec<(Generator, u64)>,
    /// A creation refused for this key is not asked again each frame.
    refused: Option<Key>,
    /// Generation ran for the last present.
    was_on: bool,
}

// SAFETY: FFX context handles and a swap chain address, used under the lock.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title's reset (a camera cut), taken by the next generation.
static RESET: AtomicBool = AtomicBool::new(false);
/// The title frame (present number) of the last prepare, and prepares since
/// the last present.
static PREPARED_FOR: AtomicU64 = AtomicU64::new(0);
static PREPARES: AtomicU64 = AtomicU64::new(0);
/// The number of the last pass recorded.
static PREPARE_ID: AtomicU64 = AtomicU64::new(0);

/// `MUD_FG_SKIP_PREPARE` (on by default; `0` or `off`: as before): FSR's prepare pass is not run
/// while our own in-between frames make them (`crate::interp::on`): its
/// results feed FSR's interpolation alone, which then does not run. The
/// pass is still numbered and its context made, so the presents go as
/// before. An in-between frame ours leaves to FSR for a pass that was not
/// run shows the real frame again ([`repeat`]), never FSR's work on
/// stale inputs; the next pass that runs begins FSR's history anew.
fn skip_prepare() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("MUD_FG_SKIP_PREPARE").is_none_or(|v| v != "0" && v != "off");
        if on {
            tracing::info!("frame generation: FSR's prepare pass is skipped while our own in-between frames are made (MUD_FG_SKIP_PREPARE)");
        }
        on
    })
}

/// Which of the last 64 prepare passes were not run ([`skip_prepare`]): bit
/// `id % 64`, set or cleared as each is numbered; whether FSR's history must
/// begin anew at the next that runs; passes not run, and in-between frames
/// shown as the real one for want of one.
static SKIPPED_BITS: AtomicU64 = AtomicU64::new(0);
static SKIPPED_SINCE: AtomicBool = AtomicBool::new(false);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static REPEATED: AtomicU64 = AtomicU64::new(0);

/// The list with prepare pass `id` is being submitted. Lists are translated
/// ahead of the presents before them: numbered by the present it was recorded
/// at, a pass was put with another frame's picture (motion of one frame over
/// the pixels of another), or two had one number.
pub(crate) fn submitted_prepare(id: u64) {
    // NVIDIA: DLSS frame generation's inputs (`crate::nv::dlssg`).
    if crate::nv::dlssg::in_place() && crate::nv::dlssg::submitted(id) {
        return;
    }
    PREPARED_FOR.store(id, Relaxed);
    PREPARES.fetch_add(1, Relaxed);
}
/// The prepare pass is sent with the camera vectors (the DLL refused the
/// first form).
static PREPARE_V2: AtomicBool = AtomicBool::new(false);

macro_rules! once {
    ($level:ident, $($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::$level!($($arg)*));
    }};
}

/// Every call on a frame generation context, one at a time: the prepare pass
/// (a title thread, recording its list), the generation (inside the swap
/// chain's `Present`, on the presenting thread, through [`generate`]),
/// configuring, making and letting go. The SDK says these are not safe to
/// run at once, and they are not: its backend appends the context's GPU jobs
/// to one array without a lock, and a prepare beside a generation left a job
/// without its pipeline (an access violation in the DLL reading it,
/// play-20261128-001034 and -001000, a few seconds after the first prepare).
/// Taken after `STATE` where both are, never held across `Present` (the
/// generation takes it there).
static CALLS: Mutex<()> = Mutex::new(());

fn serialized<R>(f: impl FnOnce() -> R) -> R {
    thread_local! {
        /// This thread holds [`CALLS`] (FFX calling back into us from inside
        /// a call of ours goes on without waiting for itself).
        static HOLDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if HOLDING.get() {
        return f();
    }
    let _one = CALLS.lock().unwrap_or_else(|e| e.into_inner());
    HOLDING.set(true);
    struct Release;
    impl Drop for Release {
        fn drop(&mut self) {
            HOLDING.set(false);
        }
    }
    let _release = Release;
    f()
}

/// The HUD-less picture configured for the present of a prepare pass, by its
/// number, for our in-between frames (`crate::interp`'s HUD view).
struct HudlessFor(u64, Resource);
// SAFETY: a borrowed pointer to a texture of ours that outlives the presents.
unsafe impl Send for HudlessFor {}
static HUDLESS_FOR: Mutex<Option<HudlessFor>> = Mutex::new(None);

/// FFX's present asks for a generated frame: the title's reset goes with it,
/// then the dispatch on the context the callback was given, never beside
/// another call on it ([`CALLS`]).
unsafe extern "C" fn generate(
    params: *mut ffi::DispatchFrameGeneration,
    context: *mut c_void,
) -> u32 {
    let Some(api) = API.get() else {
        return ffi::NO_PROVIDER;
    };
    if params.is_null() || context.is_null() {
        return ffi::PARAMETER;
    }
    // The frames asked for are shown before the real one (`crate::latency`'s
    // matching of the swap chain's own presents; nothing without its hook).
    // SAFETY: FFX's description, checked non-null.
    crate::latency::generating(unsafe { (*params).generated });
    serialized(|| {
        // SAFETY: FFX passes its description; the context is a live
        // Generator's handle slot (contexts are taken off the callback
        // before they go).
        unsafe {
            if RESET.swap(false, Relaxed) {
                (*params).reset = true;
            }
            // F2's pictures of the frames shown: the real one before the
            // in-between frames are made of it.
            let mut pictures = crate::overlay::pictures::Shown::begin();
            if let Some(p) = pictures.as_mut() {
                pictures_of(&*params, p, false);
            }
            // The in-between frames of our own (`crate::interp`), where it
            // can make them; FSR's otherwise (not taken: FFX may leave its
            // outputs in other states than it gave).
            if crate::interp::on() && motion(&*params) {
                if let Some(mut p) = pictures {
                    pictures_of(&*params, &mut p, true);
                    p.send();
                }
                return ffi::OK;
            }
            // FSR's interpolation has no prepare pass for this frame
            // (`skip_prepare`): the real frame again.
            if SKIPPED_BITS.load(Relaxed) & (1u64 << ((*params).frame % 64)) != 0 && repeat(&*params) {
                if let Some(p) = pictures {
                    p.send();
                }
                return ffi::OK;
            }
            if let Some(p) = pictures {
                p.send();
            }
            let code = (api.dispatch)(context.cast(), &raw mut (*params).header);
            // (`MUD_FG_SHADOW_MASK=4`: the band whose sun shadow changed made
            // afresh in the generated frame, on FFX's list after its pass.)
            if code == ffi::OK
                && crate::fgshadow::mode() == 4
                && let Some(list) = ID3D12GraphicsCommandList::from_raw_borrowed(&(*params).list)
                && let Some(out) = ID3D12Resource::from_raw_borrowed(&(*params).outputs[0].resource)
                && let Some(after) = ID3D12Resource::from_raw_borrowed(&(*params).present_color.resource)
            {
                crate::fgshadow::blend(
                    list,
                    (*params).frame,
                    (out, d3d12_state((*params).outputs[0].state)),
                    (after, d3d12_state((*params).present_color.state)),
                    (*params).generated,
                );
            }
            code
        }
    })
}

/// The in-between frames FFX asks for as copies of the real one (a prepare
/// pass not run, [`skip_prepare`]): whether they were recorded.
fn repeat(params: &ffi::DispatchFrameGeneration) -> bool {
    let n = (params.generated as usize).clamp(1, params.outputs.len());
    // SAFETY: FFX's live list and resources for the length of the call.
    unsafe {
        let Some(list) = ID3D12GraphicsCommandList::from_raw_borrowed(&params.list) else {
            return false;
        };
        let Some(frame) = ID3D12Resource::from_raw_borrowed(&params.present_color.resource) else {
            return false;
        };
        let frame_state = d3d12_state(params.present_color.state);
        let desc = frame.GetDesc();
        for out in &params.outputs[..n] {
            let Some(r) = ID3D12Resource::from_raw_borrowed(&out.resource) else {
                return false;
            };
            let d = r.GetDesc();
            if (d.Width, d.Height, d.Format) != (desc.Width, desc.Height, desc.Format) {
                return false;
            }
        }
        for out in &params.outputs[..n] {
            let Some(r) = ID3D12Resource::from_raw_borrowed(&out.resource) else { continue };
            let state = d3d12_state(out.state);
            let around = |before, after, to: &ID3D12Resource, to_before, to_after| {
                let mut barriers = Vec::new();
                if before != after {
                    barriers.push(crate::host::transition(frame, before, after));
                }
                if to_before != to_after {
                    barriers.push(crate::host::transition(to, to_before, to_after));
                }
                if !barriers.is_empty() {
                    list.ResourceBarrier(&barriers);
                }
            };
            around(frame_state, D3D12_RESOURCE_STATE_COPY_SOURCE, r, state, D3D12_RESOURCE_STATE_COPY_DEST);
            list.CopyResource(r, frame);
            around(D3D12_RESOURCE_STATE_COPY_SOURCE, frame_state, r, D3D12_RESOURCE_STATE_COPY_DEST, state);
        }
    }
    let repeated = REPEATED.fetch_add(1, Relaxed) + 1;
    if repeated == 1 || repeated.is_multiple_of(1000) {
        tracing::info!(
            repeated,
            skipped = SKIPPED.load(Relaxed),
            "frame generation: in-between frames shown as the real one, FSR's prepare pass not run for them (MUD_FG_SKIP_PREPARE)"
        );
    }
    true
}

/// F2's pictures of the frames shown (`crate::overlay::pictures`), on FFX's
/// list: the real frame (`between` false), or the in-between frames ours
/// made.
fn pictures_of(params: &ffi::DispatchFrameGeneration, pictures: &mut crate::overlay::pictures::Shown, between: bool) {
    // SAFETY: FFX's live list and resources for the length of the call.
    unsafe {
        let Some(list) = ID3D12GraphicsCommandList::from_raw_borrowed(&params.list) else {
            return;
        };
        if !between {
            if let Some(frame) = ID3D12Resource::from_raw_borrowed(&params.present_color.resource) {
                pictures.take(list, frame, d3d12_state(params.present_color.state), None);
            }
            return;
        }
        let n = (params.generated as usize).clamp(1, params.outputs.len());
        for (i, out) in params.outputs[..n].iter().enumerate() {
            if let Some(r) = ID3D12Resource::from_raw_borrowed(&out.resource) {
                pictures.take(list, r, d3d12_state(out.state), Some(i));
            }
        }
    }
}

/// FFX's resource state as D3D12's.
fn d3d12_state(state: u32) -> D3D12_RESOURCE_STATES {
    // (FFX: common 1, unordered access 2, compute read 4, pixel read 8, copy
    // source 16, copy destination 32, indirect argument 64, present 128,
    // render target 256.)
    let mut out = D3D12_RESOURCE_STATE_COMMON;
    for (bit, d3d12) in [
        (2, D3D12_RESOURCE_STATE_UNORDERED_ACCESS),
        (4, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
        (8, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE),
        (16, D3D12_RESOURCE_STATE_COPY_SOURCE),
        (32, D3D12_RESOURCE_STATE_COPY_DEST),
        (64, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT),
        (128, D3D12_RESOURCE_STATE_PRESENT),
        (256, D3D12_RESOURCE_STATE_RENDER_TARGET),
    ] {
        if state & bit != 0 {
            out |= d3d12;
        }
    }
    out
}

/// The in-between frames FFX asks for, made by `crate::interp`: whether it
/// recorded them (false: FSR's interpolation does).
fn motion(params: &ffi::DispatchFrameGeneration) -> bool {
    let n = (params.generated as usize).clamp(1, params.outputs.len());
    // SAFETY: FFX's live list and resources for the length of the call.
    unsafe {
        let Some(list) = ID3D12GraphicsCommandList::from_raw_borrowed(&params.list) else {
            return false;
        };
        let Some(frame) = ID3D12Resource::from_raw_borrowed(&params.present_color.resource) else {
            return false;
        };
        let mut outputs = Vec::with_capacity(n);
        for out in &params.outputs[..n] {
            let Some(r) = ID3D12Resource::from_raw_borrowed(&out.resource) else {
                return false;
            };
            outputs.push((r, d3d12_state(out.state)));
        }
        let rect = params.rect;
        let hud_raw = HUDLESS_FOR.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|h| {
            (h.0 == params.frame && !h.1.resource.is_null()).then_some((h.1.resource, h.1.state))
        });
        let hudless = hud_raw.as_ref().and_then(|(raw, state)| {
            // SAFETY: a texture of ours, live across the presents.
            ID3D12Resource::from_raw_borrowed(raw).map(|r| (r, d3d12_state(*state)))
        });
        crate::interp::generate(&crate::interp::Request {
            hudless,
            list,
            frame,
            frame_state: d3d12_state(params.present_color.state),
            outputs,
            reset: params.reset,
            game: Some(params.frame),
            rect: (rect.width > 0 && rect.height > 0)
                .then(|| [rect.left.max(0) as u32, rect.top.max(0) as u32, rect.width as u32, rect.height as u32]),
        })
    }
}

/// What the upscaler bridge has for a prepare pass: the textures as it gave
/// them to the upscaler (host resources, the title's descriptions, FFX
/// states) and the dispatch's values.
pub struct PrepareInputs {
    pub depth: Resource,
    pub motion: Resource,
    /// The reactive and transparency masks the title gave the upscaler
    /// (a null resource: none), for our own in-between frames.
    pub reactive: Resource,
    pub transparency: Resource,
    pub render_size: [u32; 2],
    pub jitter: [f32; 2],
    pub motion_scale: [f32; 2],
    /// Milliseconds.
    pub frame_time_ms: f32,
    pub reset: bool,
    pub near: f32,
    pub far: f32,
    /// Radians.
    pub fov: f32,
    pub meters: f32,
    /// The upscaler context's creation flags and largest render size.
    pub upscaler_flags: u32,
    pub max_render: [u32; 2],
}

/// Records frame generation's prepare pass on the list the title's upscaling
/// was just recorded on. False if it was not (frame generation off, no
/// swap chain of FFX's yet, a refusal).
pub fn prepare(list: &crate::external::Recording<'_>, inputs: &PrepareInputs) -> bool {
    // NVIDIA: DLSS frame generation in place of this one (`crate::nv::dlssg`).
    if crate::nv::dlssg::in_place() {
        crate::nv::dlssg::dispatched(list, inputs);
        return false;
    }
    let Some(api) = API.get() else { return false };
    if !crate::live::FRAMEGEN.get() {
        return false;
    }
    let mut guard = state();
    let Some(state) = guard.as_mut() else {
        return false;
    };
    let Some(screen) = state.display else {
        return false;
    };
    // Our own pacer: no FFX pass; the pass numbered and the game's motion
    // stashed for our in-between frames ([`own_pacer`]).
    if status() == Status::Own {
        let frame = PREPARE_ID.load(Relaxed) + 1;
        if inputs.reset {
            RESET.store(true, Relaxed);
        }
        PREPARE_ID.store(frame, Relaxed);
        list.prepared(frame);
        if crate::interp::stash_wanted() {
            stash_motion(list.commands(), frame, inputs, screen.size);
        }
        once!(info, frame, render = ?inputs.render_size, display = ?screen.size, "frame generation (MUD_FG_OWN_PACER): the game's motion first stashed");
        return true;
    }
    let Some(format) = surface_format(screen.format) else {
        once!(
            warn,
            format = screen.format.0,
            "FidelityFX frame generation: the swap chain's format is not one it takes"
        );
        return false;
    };
    let key = Key {
        display: screen.size,
        format,
        flags: create_flags(inputs.upscaler_flags, screen.format),
        max_render: inputs.max_render,
    };
    if state.current.as_ref().is_none_or(|g| g.key != key) {
        if state.refused == Some(key) {
            return false;
        }
        let frame = crate::queue::title_presents();
        if let Some(old) = state.current.take() {
            state.retired.push((old, frame));
        }
        match create_generator(api, key) {
            Ok(g) => state.current = Some(g),
            Err(code) => {
                tracing::warn!(
                    code,
                    ?key,
                    "FidelityFX refused the frame generation context: upscaling only"
                );
                state.refused = Some(key);
                return false;
            }
        }
    }
    let Some(generator) = state.current.as_mut() else {
        return false;
    };
    // (A number of the passes' own, one after the other as FFX wants them,
    // under the state's lock. Which present a pass is for is known when its
    // list is submitted: [`submitted_prepare`].)
    let frame = PREPARE_ID.load(Relaxed) + 1;
    // (`MUD_FG_SHADOW_MASK`: the pixels whose sun shadow changed since the
    // last real frame, for the UI patch at the present; with `=2` FFX is
    // given our copy of the motion vectors, the shadows' own motion where
    // found. Nothing without the switch.)
    let mut motion = inputs.motion;
    if crate::fgshadow::on()
        // SAFETY: the bridge's host resource, live while the list records.
        && let Some(title) = unsafe { ID3D12Resource::from_raw_borrowed(&inputs.motion.resource) }
        && let Some(ours) = crate::fgshadow::prepare(list, title, d3d12_state(inputs.motion.state), inputs.motion_scale, frame)
    {
        // (Ours is kept by `crate::fgshadow` while lists may use it.)
        motion = Resource { resource: ours.as_raw(), state: ffi::STATE_PIXEL_COMPUTE_READ, ..inputs.motion };
    }
    let v1 = ffi::Prepare {
        header: ffi::Header::new(ffi::PREPARE),
        frame,
        flags: 0,
        list: list.commands().as_raw(),
        render_size: inputs.render_size,
        jitter: inputs.jitter,
        motion_scale: inputs.motion_scale,
        frame_time_ms: inputs.frame_time_ms,
        reset: inputs.reset,
        near: inputs.near,
        far: inputs.far,
        fov: inputs.fov,
        meters: inputs.meters,
        depth: inputs.depth,
        motion,
    };
    let skip = skip_prepare() && crate::interp::on();
    let mut v1 = v1;
    let bit = 1u64 << (frame % 64);
    if skip {
        SKIPPED_BITS.fetch_or(bit, Relaxed);
    } else {
        SKIPPED_BITS.fetch_and(!bit, Relaxed);
        if SKIPPED_SINCE.swap(false, Relaxed) {
            // FSR's history ended at the passes not run: begun anew.
            v1.reset = true;
        }
    }
    let code = if skip {
        SKIPPED_SINCE.store(true, Relaxed);
        SKIPPED.fetch_add(1, Relaxed);
        ffi::OK
    } else if PREPARE_V2.load(Relaxed) {
        prepare_v2(api, generator, v1)
    } else {
        let mut v1 = v1;
        // SAFETY: a prepare description on a live context, recording on the
        // title's open host list; the textures are held by that list.
        let code = serialized(|| unsafe { (api.dispatch)(generator.slot(), &mut v1.header) });
        if code == ffi::UNKNOWN_DESCTYPE || code == ffi::NO_SUPPORT_NEW_DESCTYPE {
            tracing::warn!(
                code,
                "FidelityFX frame generation refused the prepare pass without camera vectors; sent from now on with fixed ones (the upscaler's dispatch has no camera position), which may cost quality"
            );
            PREPARE_V2.store(true, Relaxed);
            prepare_v2(api, generator, v1)
        } else {
            code
        }
    };
    if code != ffi::OK {
        once!(
            warn,
            code,
            "FidelityFX frame generation refused the prepare pass; frames are not generated"
        );
        return false;
    }
    if inputs.reset {
        RESET.store(true, Relaxed);
    }
    PREPARE_ID.store(frame, Relaxed);
    list.prepared(frame);
    // The game's motion for our own in-between frames (`crate::interp`).
    if crate::interp::stash_wanted() {
        stash_motion(list.commands(), frame, inputs, screen.size);
    }
    if frame.is_multiple_of(60) {
        tracing::info!(
            frame,
            render = ?inputs.render_size,
            jitter = ?inputs.jitter,
            motion_scale = ?inputs.motion_scale,
            frame_time_ms = inputs.frame_time_ms,
            reset = inputs.reset,
            near = inputs.near,
            far = inputs.far,
            fov = inputs.fov,
            meters = inputs.meters,
            v2 = PREPARE_V2.load(Relaxed),
            depth = ?inputs.depth.description,
            motion = ?inputs.motion.description,
            "FidelityFX frame generation: what a prepare pass is given"
        );
    }
    once!(info, frame, render = ?inputs.render_size, display = ?screen.size, "FidelityFX frame generation: first prepare pass recorded");
    true
}

/// The game's motion vectors and depth of prepare pass `frame` stashed for
/// `crate::interp`'s in-between frames.
fn stash_motion(list: &ID3D12GraphicsCommandList, frame: u64, inputs: &PrepareInputs, display: (u32, u32)) {
    // SAFETY: the bridge's host resources, live while the list records.
    let (Some(motion), Some(depth)) = (unsafe { ID3D12Resource::from_raw_borrowed(&inputs.motion.resource) }, unsafe {
        ID3D12Resource::from_raw_borrowed(&inputs.depth.resource)
    }) else {
        return;
    };
    let flags = inputs.upscaler_flags;
    let grid = if flags & ffi::DISPLAY_RESOLUTION_MOTION_VECTORS != 0 { [display.0, display.1] } else { inputs.render_size };
    let done = crate::interp::stash(&crate::interp::GameMotion {
        list,
        frame,
        motion: (motion, d3d12_state(inputs.motion.state)),
        depth: (depth, d3d12_state(inputs.depth.state)),
        render: inputs.render_size,
        grid,
        scale: inputs.motion_scale,
        inverted: flags & ffi::DEPTH_INVERTED != 0,
        // SAFETY: as above (a null resource: none given).
        reactive: unsafe { ID3D12Resource::from_raw_borrowed(&inputs.reactive.resource) }.map(|r| (r, d3d12_state(inputs.reactive.state))),
        // SAFETY: as above.
        transparency: unsafe { ID3D12Resource::from_raw_borrowed(&inputs.transparency.resource) }
            .map(|r| (r, d3d12_state(inputs.transparency.state))),
    });
    once!(info, done, render = ?inputs.render_size, ?grid, scale = ?inputs.motion_scale, "motion interpolation: the game's motion stashed for the in-between frames");
}

fn prepare_v2(api: &Api, generator: &mut Generator, mut v1: ffi::Prepare) -> u32 {
    v1.header.kind = ffi::PREPARE_V2;
    let mut v2 = ffi::PrepareV2 {
        v1,
        position: [0.0; 3],
        up: [0.0, 1.0, 0.0],
        right: [1.0, 0.0, 0.0],
        forward: [0.0, 0.0, 1.0],
    };
    // SAFETY: as for the first form.
    serialized(|| unsafe { (api.dispatch)(generator.slot(), &mut v2.v1.header) })
}

fn create_generator(api: &Api, key: Key) -> Result<Generator, u32> {
    let device = crate::host::host().ok_or(ffi::NO_PROVIDER)?.device.clone();
    let attempt = |with_version: bool| -> Result<Generator, u32> {
        let mut version = ffi::Version {
            header: ffi::Header::new(ffi::CREATE_FRAMEGENERATION_VERSION),
            version: ffi::FRAMEGENERATION_VERSION,
        };
        let mut provider = ffi::OverrideVersion {
            header: ffi::Header::new(ffi::OVERRIDE_VERSION),
            id: api.provider.as_ref().map_or(0, |(id, _)| *id),
        };
        let mut backend = ffi::Backend {
            header: ffi::Header::new(ffi::BACKEND_DX12),
            device: device.as_raw(),
        };
        let mut create = ffi::CreateFrameGeneration {
            header: ffi::Header::new(ffi::CREATE_FRAMEGENERATION),
            flags: key.flags,
            display_size: [key.display.0, key.display.1],
            max_render_size: key.max_render,
            back_buffer_format: key.format,
        };
        create.header.next = &raw mut backend.header;
        let mut last = &raw mut backend.header;
        if api.provider.is_some() {
            // SAFETY: `last` is a live description of this frame.
            unsafe { (*last).next = &raw mut provider.header };
            last = &raw mut provider.header;
        }
        if with_version {
            // SAFETY: as above.
            unsafe { (*last).next = &raw mut version.header };
        }
        let mut handle = Box::new(null_mut::<c_void>());
        // SAFETY: a creation chain of live descriptions, read during the call.
        let code = serialized(|| unsafe { (api.create)(&mut *handle, &mut create.header, null()) });
        if code != ffi::OK {
            return Err(code);
        }
        Ok(Generator { handle, key })
    };
    let made = attempt(true).or_else(|code| {
        tracing::info!(
            code,
            "FidelityFX: frame generation refused its version description; asked again without"
        );
        attempt(false)
    })?;
    tracing::info!(
        display = ?key.display,
        max_render = ?key.max_render,
        format = key.format,
        flags = format_args!("{:#x}", key.flags),
        provider = api.provider.as_ref().map_or("default", |(_, n)| n.as_str()),
        "FidelityFX: frame generation context made"
    );
    Ok(made)
}

/// Turns a context's generation off and takes the callback off it (the swap
/// chain then shows real frames only until another is configured).
fn quiet(api: &Api, swap_chain: usize, generator: &mut Generator) {
    let mut c = configuration(
        swap_chain,
        null_mut(),
        false,
        0,
        ffi::Rect {
            left: 0,
            top: 0,
            width: 0,
            height: 0,
        },
    );
    c.generate = None;
    // SAFETY: a configuration of a live context.
    let _ = serialized(|| unsafe { (api.configure)(generator.slot(), &mut c.header) });
}

/// `MUD_FRAMEGEN_DEBUG=1`: FFX's own debug view over each generated frame
/// (its motion vectors, what it holds for uncovered, the pictures it makes the
/// frame of) and marks where its history began anew.
fn debug_flags() -> u32 {
    const RESET_INDICATORS: u32 = 1 << 1;
    const DEBUG_VIEW: u32 = 1 << 2;
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("MUD_FRAMEGEN_DEBUG").is_some_and(|v| v == "1")) {
        RESET_INDICATORS | DEBUG_VIEW
    } else {
        0
    }
}

fn configuration(
    swap_chain: usize,
    context: *mut c_void,
    enabled: bool,
    frame: u64,
    rect: ffi::Rect,
) -> ffi::ConfigureFrameGeneration {
    ffi::ConfigureFrameGeneration {
        header: ffi::Header::new(ffi::CONFIGURE_FRAMEGENERATION),
        swap_chain: swap_chain as *mut c_void,
        present_callback: None,
        present_callback_context: null_mut(),
        generate: Some(generate),
        generate_context: context,
        enabled,
        allow_async: false,
        hudless: Resource::EMPTY,
        flags: debug_flags(),
        only_generated: false,
        rect,
        frame,
    }
}

/// Whether a present of title frame `frame` gets a generated frame before it:
/// switched on, a context, and a prepare pass recorded for it (or, the title
/// recording ahead of what is shown, one since the last present).
fn generates(
    switched_on: bool,
    has_context: bool,
    prepared_for: u64,
    prepares: u64,
    frame: u64,
) -> bool {
    switched_on && has_context && (prepared_for == frame || prepares > 0)
}

/// The presented frame rate from the swap chain's statistics over
/// `seconds`, if they are plausible for `real` frames: at least as many,
/// at most four times as many.
fn presented_rate(before: u32, after: u32, real: u32, seconds: f64) -> Option<f64> {
    let shown = after.wrapping_sub(before);
    (seconds > 0.0 && real > 0 && shown >= real && shown <= real * 4)
        .then(|| f64::from(shown) / seconds)
}

/// What a present adds to the rate meter: real frames, generated frames, and
/// generated frames made with the HUD-less picture. `between`: one of our
/// in-between frames, three for one (whether made with the HUD-less
/// picture); `generated`: FFX generated a frame before this one (its
/// HUD-less picture is counted at the configuration).
fn counted(between: Option<bool>, generated: bool) -> [u32; 3] {
    match between {
        Some(hudless) => [0, 1, u32::from(hudless)],
        None => [1, u32::from(generated), 0],
    }
}

/// The presenter's part: the overlay's texture and the rate meter.
pub(crate) struct Swap {
    ui: Option<(ID3D12Resource, (u32, u32), DXGI_FORMAT)>,
    /// The swap chain has a texture of ours to lay over the frames.
    registered: bool,
    since: Instant,
    real: u32,
    generated: u32,
    statistics: Option<u32>,
    rate: Option<crate::overlay::ui::Generation>,
    /// Generated frames given a HUD-less picture since the last rate.
    with_hudless: u32,
    /// The HUD-less picture as FFX takes it: the swap chain's buffers' size
    /// and format, the title's picture where the presenter puts it.
    hudless_full: Option<(ID3D12Resource, (u32, u32), DXGI_FORMAT)>,
}

impl Swap {
    /// Makes the swap chain through FFX in place of `CreateSwapChainForHwnd`;
    /// `None` (said why) leaves it to the caller.
    pub(crate) fn create(
        factory: &IDXGIFactory2,
        hwnd: HWND,
        desc: &DXGI_SWAP_CHAIN_DESC1,
        queue: &ID3D12CommandQueue,
    ) -> Option<(Swap, IDXGISwapChain3)> {
        // NVIDIA: DLSS frame generation in place of this one, where NGX
        // offers it (`crate::nv::dlssg`); else this one, as on other cards.
        if crate::nv::dlssg::replaces_fsr() {
            return None;
        }
        let api = API.get()?;
        if own_pacer() {
            state().get_or_insert_with(State::default).display =
                Some(Display { swap_chain: 0, size: (desc.Width, desc.Height), format: desc.Format });
            set_status(Status::Own);
            tracing::info!(
                "frame generation: a plain swap chain, our in-between frames shown by our own thread (MUD_FG_OWN_PACER); FFX's swap chain is not made"
            );
            return None;
        }
        let mut desc = *desc;
        let attempt = |desc: &mut DXGI_SWAP_CHAIN_DESC1,
                       with_version: bool|
         -> Result<(Box<*mut c_void>, IDXGISwapChain4), u32> {
            let mut raw: *mut c_void = null_mut();
            let mut version = ffi::Version {
                header: ffi::Header::new(ffi::SWAPCHAIN_VERSION),
                version: ffi::SWAPCHAIN_DX12_VERSION,
            };
            let mut create = ffi::SwapChainForHwnd {
                header: ffi::Header::new(ffi::SWAPCHAIN_FOR_HWND),
                swap_chain: &mut raw,
                hwnd: hwnd.0,
                desc: (desc as *mut DXGI_SWAP_CHAIN_DESC1).cast(),
                fullscreen: null_mut(),
                factory: factory.as_raw(),
                queue: queue.as_raw(),
            };
            if with_version {
                create.header.next = &raw mut version.header;
            }
            let mut handle = Box::new(null_mut::<c_void>());
            // SAFETY: a creation chain of live descriptions; the swap chain
            // comes back with a reference that becomes ours.
            let code = unsafe { (api.create)(&mut *handle, &mut create.header, null()) };
            if code != ffi::OK || raw.is_null() {
                return Err(code);
            }
            // SAFETY: the DLL's IDXGISwapChain4, with its reference.
            Ok((handle, unsafe { IDXGISwapChain4::from_raw(raw) }))
        };
        let made = attempt(&mut desc, true).or_else(|code| {
            tracing::info!(code, "FidelityFX: the frame generation swap chain refused its version description; asked again without");
            attempt(&mut desc, false)
        });
        let (handle, swap_chain) = match made {
            Ok(made) => made,
            Err(code) => {
                tracing::warn!(
                    code,
                    "FidelityFX did not make its frame generation swap chain: an ordinary one, upscaling only"
                );
                set_status(Status::Failed(format!(
                    "the swap chain was refused (code {code})"
                )));
                return None;
            }
        };
        let swap_chain = match swap_chain.cast::<IDXGISwapChain3>() {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "FidelityFX's swap chain is not a swap chain 3: an ordinary one, upscaling only");
                set_status(Status::Failed(e.to_string()));
                return None;
            }
        };
        *state() = Some(State {
            swap: Some(handle),
            display: Some(Display {
                swap_chain: swap_chain.as_raw() as usize,
                size: (desc.Width, desc.Height),
                format: desc.Format,
            }),
            ..State::default()
        });
        set_status(Status::Ready);
        tracing::info!(
            width = desc.Width,
            height = desc.Height,
            format = desc.Format.0,
            "FidelityFX: presenting through the frame generation swap chain (generation switches live: MUD_FSR_FRAMEGEN, the menu's Game settings)"
        );
        let now = Instant::now();
        Some((
            Swap {
                ui: None,
                registered: false,
                since: now,
                real: 0,
                generated: 0,
                statistics: None,
                rate: None,
                with_hudless: 0,
                hudless_full: None,
            },
            swap_chain,
        ))
    }

    /// With our own pacer ([`Status::Own`]): the rate meter alone, for the
    /// plain swap chain (no FFX part), so our in-between frames are counted
    /// as generated. `None` otherwise: nothing changes without the switch.
    pub(crate) fn own_meter() -> Option<Swap> {
        (status() == Status::Own).then(|| Swap {
            ui: None,
            registered: false,
            since: Instant::now(),
            real: 0,
            generated: 0,
            statistics: None,
            rate: None,
            with_hudless: 0,
            hudless_full: None,
        })
    }

    /// Before the swap chain's buffers are made again: generation off, the
    /// swap chain's presents done, the context retired (title lists may
    /// still hold its prepare passes).
    pub(crate) fn resizing(&mut self) {
        // (The swap chain lets go of the overlay's texture before it goes.)
        self.no_overlay();
        if let Some(api) = API.get()
            && let Some(state) = state().as_mut()
        {
            if let Some(display) = state.display.take()
                && let Some(mut g) = state.current.take()
            {
                quiet(api, display.swap_chain, &mut g);
                state.retired.push((g, crate::queue::title_presents()));
            }
            wait_for_presents(api, state);
        }
        self.ui = None;
    }

    /// The buffers were made again.
    pub(crate) fn resized(
        &mut self,
        swap_chain: &IDXGISwapChain3,
        size: (u32, u32),
        format: DXGI_FORMAT,
    ) {
        if let Some(state) = state().as_mut() {
            state.display = Some(Display {
                swap_chain: swap_chain.as_raw() as usize,
                size,
                format,
            });
            state.refused = None;
        }
    }

    /// The state the overlay's texture is kept in between frames (and given
    /// to FFX in).
    pub(crate) const OVERLAY_STATE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATES(
        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0
            | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0,
    );

    /// Has the overlay drawn (`draw`, if `showing`) into a texture of its
    /// own, cleared, in [`Self::OVERLAY_STATE`], and gives it to the swap
    /// chain to lay over every presented frame; nothing drawn, none. With
    /// `MUD_FG_SHADOW_MASK`, [`Self::overlay_patched`] on `list`.
    pub(crate) fn overlay(
        &mut self,
        device: &ID3D12Device,
        list: &crate::host::HostList,
        size: (u32, u32),
        format: DXGI_FORMAT,
        showing: bool,
        draw: impl FnOnce(&ID3D12Resource) -> bool,
    ) {
        if crate::fgshadow::on() {
            self.overlay_patched(device, list, size, format, showing, draw);
            return;
        }
        self.overlay_plain(device, size, format, showing, draw);
    }

    /// [`Self::overlay`] as it was before `MUD_FG_SHADOW_MASK`.
    fn overlay_plain(
        &mut self,
        device: &ID3D12Device,
        size: (u32, u32),
        format: DXGI_FORMAT,
        showing: bool,
        draw: impl FnOnce(&ID3D12Resource) -> bool,
    ) {
        let texture = if showing {
            self.ui_texture(device, size, format)
        } else {
            None
        };
        let drawn = texture.as_ref().is_some_and(draw);
        let ui = match (&texture, surface_format(format)) {
            (Some(t), Some(ffx_format)) if drawn => Resource {
                resource: t.as_raw(),
                description: [
                    ffi::TEXTURE_2D,
                    ffx_format,
                    size.0,
                    size.1,
                    1,
                    1,
                    0,
                    ffi::USAGE_RENDER_TARGET,
                ],
                state: ffi::STATE_PIXEL_COMPUTE_READ,
            },
            _ => Resource::EMPTY,
        };
        if !ui.resource.is_null() || self.registered {
            self.register(ui);
        }
    }

    /// [`Self::overlay`] with `MUD_FG_SHADOW_MASK` (`crate::fgshadow`): the
    /// UI texture is made every frame, the overlay drawn into it if
    /// `showing`, then the pixels whose sun shadow changed since the last
    /// real frame are written from this frame's HUD-less picture where the
    /// overlay drew nothing, on `list`; the texture is given to the swap
    /// chain if either wrote it.
    pub(crate) fn overlay_patched(
        &mut self,
        device: &ID3D12Device,
        list: &crate::host::HostList,
        size: (u32, u32),
        format: DXGI_FORMAT,
        showing: bool,
        draw: impl FnOnce(&ID3D12Resource) -> bool,
    ) {
        let Some(texture) = self.ui_texture(device, size, format) else {
            self.overlay_plain(device, size, format, showing, draw);
            return;
        };
        let drawn = showing && draw(&texture);
        // (The HUD-less picture of the buffer's size, taken for this frame.)
        let hudless = self.hudless_full.as_ref().filter(|(_, s, f)| (*s, *f) == (size, format)).map(|(t, ..)| t.clone());
        let patched = crate::fgshadow::ui_format_fits(device, format)
            && crate::fgshadow::patch(list, &texture, size, Self::OVERLAY_STATE, drawn, hudless.as_ref());
        let ui = match surface_format(format) {
            Some(ffx_format) if drawn || patched => Resource {
                resource: texture.as_raw(),
                description: [ffi::TEXTURE_2D, ffx_format, size.0, size.1, 1, 1, 0, ffi::USAGE_RENDER_TARGET],
                state: ffi::STATE_PIXEL_COMPUTE_READ,
            },
            _ => Resource::EMPTY,
        };
        if !ui.resource.is_null() || self.registered {
            self.register(ui);
        }
    }

    /// The overlay is drawn on the buffer itself this frame (no frame is
    /// generated before it): the swap chain lays nothing over it.
    pub(crate) fn no_overlay(&mut self) {
        if self.registered {
            self.register(Resource::EMPTY);
        }
    }

    fn register(&mut self, ui: Resource) {
        self.registered = !ui.resource.is_null();
        let Some(api) = API.get() else { return };
        let mut guard = state();
        let Some(swap) = guard.as_mut().and_then(|s| s.swap.as_mut()) else {
            return;
        };
        let mut register = ffi::RegisterUi {
            header: ffi::Header::new(ffi::SWAPCHAIN_REGISTER_UI),
            ui,
            flags: ffi::UI_PREMULTIPLIED | ffi::UI_DOUBLE_BUFFERED,
        };
        // SAFETY: a configuration of the live swap chain context; the
        // texture is ours and the swap chain copies it at the present.
        let code = unsafe { (api.configure)(&mut **swap, &mut register.header) };
        if code != ffi::OK {
            once!(
                warn,
                code,
                "FidelityFX: the overlay's texture was refused; the HUD and menu may not show with frame generation"
            );
        }
    }

    fn ui_texture(
        &mut self,
        device: &ID3D12Device,
        size: (u32, u32),
        format: DXGI_FORMAT,
    ) -> Option<ID3D12Resource> {
        if let Some((t, s, f)) = &self.ui
            && *s == size
            && *f == format
        {
            return Some(t.clone());
        }
        self.ui = None;
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        // (`MUD_FG_SHADOW_MASK`: written by its patch pass too, where the
        // format allows; as before without the switch.)
        let patched = crate::fgshadow::on() && crate::fgshadow::ui_format_fits(device, format);
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size.0),
            Height: size.1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: if patched {
                D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
            } else {
                D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
            },
            ..Default::default()
        };
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a render target.
        let made = unsafe {
            device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                Self::OVERLAY_STATE,
                None,
                &mut texture,
            )
        };
        if let Err(e) = made {
            once!(warn, error = %e, "FidelityFX: no texture for the overlay; it is not shown with frame generation");
            return None;
        }
        let texture = texture?;
        self.ui = Some((texture.clone(), size, format));
        Some(texture)
    }

    /// Configures the present of title frame `frame`, whose picture is
    /// `rect` of the buffer, with the HUD-less picture `hudless` (or
    /// none: [`Self::hudless`]); retired contexts whose lists have run go
    /// first (`settle`: waits for the card). Whether a frame is generated
    /// before it.
    pub(crate) fn before_present(
        &mut self,
        frame: u64,
        rect: (u32, u32, u32, u32),
        hudless: Resource,
        settle: impl FnOnce(),
    ) -> bool {
        let Some(api) = API.get() else { return false };
        let due = |state: &State| state.retired.iter().any(|(_, at)| frame >= at + 8);
        if state().as_ref().is_some_and(due) {
            // (Not under the lock: the title's threads take it to prepare.)
            settle();
        }
        let mut guard = state();
        let Some(state) = guard.as_mut() else {
            return false;
        };
        let Some(display) = state.display else {
            return false;
        };
        if due(state) {
            let (mut gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut state.retired)
                .into_iter()
                .partition(|(_, at)| frame >= at + 8);
            state.retired = kept;
            for (g, _) in &mut gone {
                quiet(api, display.swap_chain, g);
            }
            wait_for_presents(api, state);
            for (mut g, _) in gone {
                // SAFETY: a context of ours that nothing records with or
                // calls back into any more.
                let code = serialized(|| unsafe { (api.destroy)(g.slot(), null()) });
                tracing::info!(
                    code,
                    "FidelityFX: a frame generation context made for another size was let go"
                );
            }
        }
        let prepares = PREPARES.swap(0, Relaxed);
        // (Our thread showing in-between frames of ours, three for one:
        // FFX generates none, and shows what it is given.)
        let switched_on = crate::live::FRAMEGEN.get() && !crate::host::multi::pacing();
        let on = generates(
            switched_on,
            state.current.is_some(),
            if prepares > 0 { frame } else { u64::MAX },
            prepares,
            frame,
        );
        // The number of the pass that was submitted for this present.
        let id = PREPARED_FOR.load(Relaxed);
        if on && !state.was_on {
            // History from before the pause is stale.
            RESET.store(true, Relaxed);
        }
        state.was_on = on;
        let Some(g) = state.current.as_mut() else {
            return false;
        };
        let context = (&mut *g.handle as *mut *mut c_void).cast::<c_void>();
        let rect = ffi::Rect {
            left: rect.0 as i32,
            top: rect.1 as i32,
            width: rect.2 as i32,
            height: rect.3 as i32,
        };
        let mut c = configuration(display.swap_chain, context, on, id, rect);
        if on {
            c.hudless = hudless;
            self.with_hudless += u32::from(!hudless.resource.is_null());
            *HUDLESS_FOR.lock().unwrap_or_else(|e| e.into_inner()) = Some(HudlessFor(id, hudless));
            // A debug view of our in-between frames: only they are shown.
            c.only_generated = crate::interp::on() && crate::interp::view() > 0;
        }
        // SAFETY: a configuration of a live context; the callback's context
        // is its handle slot, which lives as long as it.
        let code = serialized(|| unsafe { (api.configure)(g.slot(), &mut c.header) });
        if code != ffi::OK {
            once!(
                warn,
                code,
                "FidelityFX refused the frame generation configuration; frames are not generated"
            );
            return false;
        }
        on
    }

    /// After the present: counts it (and, generating, the frame before it)
    /// and every second reads how many the swap chain presented. One of our
    /// in-between frames, three for one (`crate::host::multi`), counts as
    /// generated, not as one of the game's.
    pub(crate) fn after_present(&mut self, swap_chain: &IDXGISwapChain3, generated: bool) {
        let [real, made, hudless] = counted(crate::host::multi::showing_between(), generated);
        self.real += real;
        self.generated += made;
        self.with_hudless += hudless;
        let seconds = self.since.elapsed().as_secs_f64();
        if seconds < 1.0 {
            return;
        }
        let mut stats = DXGI_FRAME_STATISTICS::default();
        // SAFETY: a plain query of our swap chain.
        let count = unsafe { swap_chain.GetFrameStatistics(&mut stats) }
            .ok()
            .map(|()| stats.PresentCount);
        let measured = match (self.statistics, count) {
            (Some(before), Some(after)) => presented_rate(before, after, self.real, seconds),
            _ => None,
        };
        let real_fps = f64::from(self.real) / seconds;
        let share = f64::from(self.generated) / f64::from(self.real.max(1));
        let hudless = f64::from(self.with_hudless) / f64::from(self.generated.max(1));
        static LINES: AtomicU64 = AtomicU64::new(0);
        if self.generated > 0 && LINES.fetch_add(1, Relaxed).is_multiple_of(10) {
            tracing::info!(
                "FidelityFX frame generation: {} of {} frames generated, {} of them with the HUD-less picture",
                self.generated,
                self.real,
                self.with_hudless
            );
        }
        self.rate = (self.generated > 0 || crate::live::FRAMEGEN.get()).then(|| {
            crate::overlay::ui::Generation {
                presented_fps: measured.unwrap_or(real_fps * (1.0 + share)),
                real_fps,
                measured: measured.is_some(),
                share,
                hudless,
            }
        });
        (self.since, self.real, self.generated, self.statistics) = (Instant::now(), 0, 0, count);
        self.with_hudless = 0;
    }

    /// This present's HUD-less picture: the copy taken on the title's list
    /// before its UI composite ([`capture_hudless`]), if one was taken since
    /// the last present and is of the picture's size, put where the picture
    /// goes in the buffer (`at`, borderless; black around it as on the
    /// buffer). Recorded on the presenter's `list`, which runs after the
    /// title's lists and before the present; none (empty) otherwise.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn hudless(
        &mut self,
        host: &crate::host::Host,
        list: &crate::host::HostList,
        picture: (u32, u32),
        at: Option<(u32, u32)>,
        buffer: (u32, u32),
        format: DXGI_FORMAT,
    ) -> Resource {
        // (The in-between frames shown by our thread have FFX generate none;
        // the game's present took the picture for them.)
        if crate::host::multi::pacing() || !hudless_on() {
            return Resource::EMPTY;
        }
        let title = taken_hudless();
        let Some(ffx_format) = surface_format(format) else {
            return Resource::EMPTY;
        };
        // (Without a place in the buffer the picture is the buffer.)
        let Some((title, size, _)) =
            title.filter(|(_, size, _)| *size == picture && (at.is_some() || picture == buffer))
        else {
            return Resource::EMPTY;
        };
        if self
            .hudless_full
            .as_ref()
            .is_none_or(|(_, s, f)| (*s, *f) != (buffer, format))
        {
            self.hudless_full = texture(&host.device, buffer, format, Self::OVERLAY_STATE, true)
                .map(|t| (t, buffer, format));
        }
        let Some((full, ..)) = &self.hudless_full else {
            return Resource::EMPTY;
        };
        list.keep(&title);
        list.keep(full);
        let read = Self::OVERLAY_STATE;
        let l = &list.list;
        // SAFETY: an open list; our two textures, the title's copy kept in
        // the common state between uses and ours in `read`.
        unsafe {
            l.ResourceBarrier(&[crate::host::transition(
                &title,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            match at {
                Some((x, y)) => {
                    // Black around the picture, as the buffer has it.
                    l.ResourceBarrier(&[crate::host::transition(
                        full,
                        read,
                        D3D12_RESOURCE_STATE_RENDER_TARGET,
                    )]);
                    l.ClearRenderTargetView(
                        host.rtv(Some(full), None),
                        &[0.0, 0.0, 0.0, 1.0],
                        None,
                    );
                    l.ResourceBarrier(&[crate::host::transition(
                        full,
                        D3D12_RESOURCE_STATE_RENDER_TARGET,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    )]);
                    let to = D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::transmute_copy(full),
                        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                            SubresourceIndex: 0,
                        },
                    };
                    let from = D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::transmute_copy(&title),
                        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                            SubresourceIndex: 0,
                        },
                    };
                    l.CopyTextureRegion(&to, x, y, 0, &from, None);
                }
                None => {
                    l.ResourceBarrier(&[crate::host::transition(
                        full,
                        read,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    )]);
                    l.CopyResource(full, &title);
                }
            }
            l.ResourceBarrier(&[
                crate::host::transition(full, D3D12_RESOURCE_STATE_COPY_DEST, read),
                crate::host::transition(
                    &title,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                    D3D12_RESOURCE_STATE_COMMON,
                ),
            ]);
        }
        once!(info, picture = ?size, buffer = ?buffer, "FidelityFX frame generation: the HUD-less picture (taken before the title's UI composite) goes with the generated frames; the title's UI is kept out of interpolation");
        Resource {
            resource: full.as_raw(),
            description: [ffi::TEXTURE_2D, ffx_format, buffer.0, buffer.1, 1, 1, 0, 0],
            state: ffi::STATE_PIXEL_COMPUTE_READ,
        }
    }

    /// The rates for the overlay.
    pub(crate) fn rate(&self) -> Option<crate::overlay::ui::Generation> {
        self.rate
    }
}

/// The HUD-less picture (`MUD_FRAMEGEN_HUDLESS`, on unless `0`; only
/// with frame generation asked for): the title's picture as it is right
/// before its UI composite, given to FFX with each generated frame so that
/// the UI's pixels are kept out of interpolation.
///
/// The title draws its HUD (Scaleform) into a target of its own, cleared
/// each frame, then lays it over the finished picture with one triangle over
/// the screen of the programs `sga_dr_vs_pos_color_tex` and `default_ps_tex`
/// into the picture it presents (capture-1, lists 332-337: the TAA2 spatial
/// upscale writes #66, the UI goes into #3947, `337:14` composites #3947
/// over #66). Before the first such draw of a frame whose target is the
/// presented picture's size and format, the target is copied on the title's
/// list ([`capture_hudless`]); the presenter puts the copy where the picture
/// goes in the buffer ([`Swap::hudless`]). A frame without it (menus,
/// another composite) has none, as before.
pub(crate) fn hudless_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let possible = asked() || API.get().is_some();
        let on = possible && hudless_switch(std::env::var("MUD_FRAMEGEN_HUDLESS").ok().as_deref());
        if possible {
            tracing::info!(on, "FidelityFX frame generation: the HUD-less picture before the title's UI composite (MUD_FRAMEGEN_HUDLESS)");
        }
        on
    })
}

fn hudless_switch(value: Option<&str>) -> bool {
    value.map(str::trim) != Some("0")
}

/// A program of the title's UI composite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UiPart {
    Vertex,
    Pixel,
}

/// The UI composite's programs, by the names in their containers.
const UI_COMPOSITE: [(&str, &[u8], UiPart); 2] = [
    ("vertex", b"sga_dr_vs_pos_color_tex", UiPart::Vertex),
    ("pixel", b"default_ps_tex", UiPart::Pixel),
];

fn ui_part_of(stage: &str, container: &[u8]) -> Option<UiPart> {
    UI_COMPOSITE
        .iter()
        .find(|(s, name, _)| *s == stage && container.windows(name.len()).any(|w| w == *name))
        .map(|(.., part)| *part)
}

/// Its part in the title's UI composite, for a shader of `stage` (none
/// without the HUD-less picture).
pub(crate) fn ui_part(stage: &str, container: &[u8]) -> Option<UiPart> {
    hudless_on().then(|| ui_part_of(stage, container)).flatten()
}

/// The title's presented picture: width and height, and format (from the
/// presenter, each present).
static PICTURE: AtomicU64 = AtomicU64::new(0);
static PICTURE_FORMAT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

pub(crate) fn presented_picture(size: (u32, u32), format: DXGI_FORMAT) {
    PICTURE.store((u64::from(size.0) << 32) | u64::from(size.1), Relaxed);
    PICTURE_FORMAT.store(format.0, Relaxed);
}

/// Formats one swap chain format is copied from (as the presenter's).
fn family(format: i32) -> Option<u8> {
    Some(match format {
        27..=32 => 1,
        87 | 90 | 91 => 2,
        23..=25 => 3,
        9..=14 => 4,
        _ => return None,
    })
}

/// Whether a target of `size` and `format` is the presented picture's.
fn is_picture(size: (u32, u32), format: i32, picture: u64, picture_format: i32) -> bool {
    let (w, h) = ((picture >> 32) as u32, picture as u32);
    w != 0 && size == (w, h) && family(format).is_some() && family(format) == family(picture_format)
}

/// The title's copy of the HUD-less picture (kept in the common state
/// between uses), its size and format.
static HUDLESS: Mutex<Option<(ID3D12Resource, (u32, u32), DXGI_FORMAT)>> = Mutex::new(None);
/// Lists with a copy submitted since the last present ([`submitted_hudless`]).
static CAPTURES: AtomicU64 = AtomicU64::new(0);

/// A list that copies the HUD-less picture is being submitted. Lists are
/// translated on several threads ahead of the presents before them: which
/// frame a copy is of is known only here, on the thread that presents too.
/// (Counted as it was recorded, the next frame's copy was taken for this
/// one's, or left out as a second one, and the UI was interpolated.)
pub(crate) fn submitted_hudless(list: usize) {
    CAPTURES.fetch_add(1, Relaxed);
    if crate::hudfirst::on() {
        crate::hudfirst::submitted(list);
    }
}

/// At a present: the title's HUD-less picture for it, its size and format,
/// if a copy was submitted since the present before (the first of them
/// with `MUD_FRAMEGEN_HUD_FIRST`, the last otherwise); counted for the
/// recording's HUDLESS line.
fn taken_hudless() -> Option<(ID3D12Resource, (u32, u32), DXGI_FORMAT)> {
    let copies = CAPTURES.swap(0, Relaxed);
    let taken = if crate::hudfirst::on() {
        crate::hudfirst::presented()
    } else if copies == 0 {
        None
    } else {
        HUDLESS.lock().unwrap_or_else(|e| e.into_inner()).clone()
    };
    crate::hudfirst::counted(copies, taken.is_some());
    taken
}

/// For our own in-between frames shown three for one (`crate::host::multi`),
/// at the game's present: the title's HUD-less picture of this frame (the
/// common state), if one was taken for it and it is `picture`'s size.
pub(crate) fn hudless_picture(picture: (u32, u32)) -> Option<ID3D12Resource> {
    if !hudless_on() {
        return None;
    }
    let title = taken_hudless();
    title.filter(|(_, size, _)| *size == picture).map(|(t, ..)| t)
}

/// The number of the prepare pass submitted for this present (its stash of
/// the game's motion: `crate::interp`'s request).
pub(crate) fn prepared_for() -> u64 {
    PREPARED_FOR.load(Relaxed)
}

/// The title's reset (a camera cut) since the last generation, taken.
pub(crate) fn take_reset() -> bool {
    RESET.swap(false, Relaxed)
}

/// Before the title's UI composite on `list`, whose first target is
/// `resource` (host texture `texture`, in the render target state): copies
/// it, once a frame, if it is the presented picture and frames are being
/// generated. On the same queue as the presenter, so the copy runs before
/// that frame's present and after the one before.
pub(crate) fn capture_hudless(
    list: &crate::host::HostList,
    resource: crate::object::This,
    texture: &ID3D12Resource,
) {
    if !crate::live::FRAMEGEN.get() || !matches!(status(), Status::Ready | Status::Own) {
        return;
    }
    // SAFETY: a plain query of a live texture.
    let desc = unsafe { texture.GetDesc() };
    let size = (desc.Width as u32, desc.Height);
    // (A copy of the whole texture: one level, one layer, one sample, as ours.)
    let plain = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.MipLevels == 1
        && desc.DepthOrArraySize == 1
        && desc.SampleDesc.Count == 1;
    if !plain
        || !is_picture(
            size,
            desc.Format.0,
            PICTURE.load(Relaxed),
            PICTURE_FORMAT.load(Relaxed),
        )
    {
        once!(
            info,
            ?size,
            format = desc.Format.0,
            "FidelityFX frame generation: a UI composite into another target than the presented picture; no HUD-less picture from it"
        );
        return;
    }
    // (The first of a list: the title has one composite a frame.)
    const HUDLESS_COPY: usize = usize::MAX - 0x4a;
    if !list.first_use(HUDLESS_COPY) {
        return;
    }
    let frame = crate::queue::title_presents() + 1;
    // (MUD_FRAMEGEN_HUD_FIRST: each copy in a texture of its own, the
    // present takes the first of its frame: `crate::hudfirst`.)
    let mut kept = HUDLESS.lock().unwrap_or_else(|e| e.into_inner());
    let copy = if crate::hudfirst::on() {
        drop(kept);
        let made = || texture_made(size, desc.Format).map(|(t, ..)| t);
        let Some(copy) = crate::hudfirst::texture_for(list.id(), size, desc.Format, made) else {
            return;
        };
        copy
    } else {
        if kept
            .as_ref()
            .is_none_or(|(_, s, f)| (*s, *f) != (size, desc.Format))
        {
            *kept = texture_made(size, desc.Format);
        }
        let Some((copy, ..)) = kept.as_ref() else {
            return;
        };
        copy.clone()
    };
    let copy = &copy;
    const RENDER_TARGET: u32 = 0x4;
    const COPY_SOURCE: u32 = 0x800;
    crate::list::ensure_state(list, resource, COPY_SOURCE);
    list.keep(copy);
    // SAFETY: an open list (its held barriers go first, by its `Deref`); the
    // title's target is in the copy state, ours common between uses.
    unsafe {
        let l = &list.list;
        l.ResourceBarrier(&[crate::host::transition(
            copy,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_DEST,
        )]);
        l.CopyResource(copy, texture);
        l.ResourceBarrier(&[crate::host::transition(
            copy,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_COMMON,
        )]);
    }
    crate::list::ensure_state(list, resource, RENDER_TARGET);
    list.copies_hudless();
    once!(
        info,
        ?size,
        format = desc.Format.0,
        frame,
        "FidelityFX frame generation: the picture is copied before the title's UI composite (HUD-less)"
    );
}

fn texture_made(
    size: (u32, u32),
    format: DXGI_FORMAT,
) -> Option<(ID3D12Resource, (u32, u32), DXGI_FORMAT)> {
    let device = &crate::host::host()?.device;
    texture(device, size, format, D3D12_RESOURCE_STATE_COMMON, false).map(|t| (t, size, format))
}

/// A texture of ours, in `state`; a render target if `target`.
fn texture(
    device: &ID3D12Device,
    size: (u32, u32),
    format: DXGI_FORMAT,
    state: D3D12_RESOURCE_STATES,
    target: bool,
) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size.0),
        Height: size.1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: if target {
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
        } else {
            D3D12_RESOURCE_FLAG_NONE
        },
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a texture.
    match unsafe {
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)
    } {
        Ok(()) => made,
        Err(e) => {
            once!(warn, error = %e, ?size, format = format.0, "FidelityFX frame generation: no texture for the HUD-less picture; frames go without it");
            None
        }
    }
}

fn wait_for_presents(api: &Api, state: &mut State) {
    if let Some(swap) = state.swap.as_mut() {
        let mut wait = ffi::Header::new(ffi::SWAPCHAIN_WAIT_FOR_PRESENTS);
        // SAFETY: a dispatch on the live swap chain context.
        let _ = unsafe { (api.dispatch)(&mut **swap, &mut wait) };
    }
}

/// A line for the menu: what frame generation is this run.
pub(crate) fn status_line() -> (String, bool) {
    match status() {
        Status::Off => ("Not started with it: applies on restart.".to_owned(), false),
        Status::NoUpscaler => (
            "Needs the PC FSR upscaler (-Fsr3 / -Fsr4K): applies on restart with it.".to_owned(),
            false,
        ),
        Status::Missing(path) => (
            format!(
                "{} is missing ({}): copy it from {SOURCE}; applies on restart.",
                DLL,
                path.display()
            ),
            false,
        ),
        Status::Failed(why) => (
            format!("Could not be used: {why}. Upscaling only; see the log."),
            false,
        ),
        Status::Loaded => ("Loaded; waiting for the swap chain.".to_owned(), false),
        Status::Ready => (
            "Switches at the next frame (FFX's swap chain is in place).".to_owned(),
            true,
        ),
        Status::Own => (
            "Switches at the next frame (our own pacer, MUD_FG_OWN_PACER; FFX's swap chain is not in place).".to_owned(),
            true,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_comes_from_the_variable_then_the_menu() {
        assert!(!parse_asked(None, None));
        assert!(parse_asked(Some("1"), None));
        assert!(!parse_asked(Some("0"), Some("1")));
        assert!(parse_asked(Some(" 1 "), Some("0")));
        assert!(parse_asked(None, Some("1")));
        assert!(!parse_asked(Some(""), Some("0")));
        assert!(parse_asked(Some(""), Some("1")));
        assert!(!parse_asked(None, Some("yes")));
    }

    #[test]
    fn the_newest_fsr_3_1_frame_generation_is_asked_for() {
        let offered = |names: &[&str]| -> Vec<(u64, String)> {
            names
                .iter()
                .zip(1..)
                .map(|(n, id)| (id, n.to_string()))
                .collect()
        };
        assert_eq!(choose(&offered(&["4.0.2", "3.1.6", "3.1.5"])), Some(1));
        assert_eq!(choose(&offered(&["FSR 3.1.10", "3.1.9"])), Some(0));
        assert_eq!(choose(&offered(&["4.0.2", "3.10.0"])), None);
        assert_eq!(choose(&[]), None);
        assert_eq!(fsr_3_1_patch("v3.1.6"), Some(6));
    }

    #[test]
    fn flags_follow_the_upscaler_and_the_format() {
        // The title's: HDR colour, inverted depth, auto exposure; and with
        // motion vectors at display resolution.
        assert_eq!(
            create_flags(0x29, DXGI_FORMAT_R8G8B8A8_UNORM),
            ffi::DEPTH_INVERTED
        );
        assert_eq!(
            create_flags(0x2b, DXGI_FORMAT_R10G10B10A2_UNORM),
            ffi::DEPTH_INVERTED | ffi::DISPLAY_RESOLUTION_MOTION_VECTORS
        );
        assert_eq!(
            create_flags(0x14, DXGI_FORMAT_R16G16B16A16_FLOAT),
            ffi::DEPTH_INFINITE | ffi::MOTION_VECTORS_JITTER_CANCELLATION | ffi::HIGH_DYNAMIC_RANGE
        );
        assert_eq!(surface_format(DXGI_FORMAT_R8G8B8A8_UNORM), Some(10));
        assert_eq!(surface_format(DXGI_FORMAT_B8G8R8A8_UNORM), Some(14));
        assert_eq!(surface_format(DXGI_FORMAT_R10G10B10A2_UNORM), Some(17));
        assert_eq!(surface_format(DXGI_FORMAT_R16G16B16A16_FLOAT), Some(4));
        assert_eq!(surface_format(DXGI_FORMAT_R32_FLOAT), None);
    }

    /// Calls on a context never overlap across threads (the prepare beside
    /// the generation crashed in the DLL), and one made from inside another
    /// on the same thread does not wait for itself.
    #[test]
    fn calls_on_a_context_take_turns() {
        use std::sync::atomic::AtomicU32;
        static INSIDE: AtomicU32 = AtomicU32::new(0);
        static MOST: AtomicU32 = AtomicU32::new(0);
        let threads: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..200 {
                        serialized(|| {
                            let now = INSIDE.fetch_add(1, Relaxed) + 1;
                            MOST.fetch_max(now, Relaxed);
                            // FFX calling back from inside: no deadlock.
                            serialized(std::hint::spin_loop);
                            INSIDE.fetch_sub(1, Relaxed);
                        });
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(MOST.load(Relaxed), 1);
    }

    /// The UI composite's two programs are found by their names (capture-1,
    /// `337:14`), each in its own stage; their kin are not.
    #[test]
    fn the_ui_composite_is_found_by_its_programs() {
        let container = |name: &str| {
            [
                b"DXBC....".as_slice(),
                name.as_bytes(),
                b"\0RDAT".as_slice(),
            ]
            .concat()
        };
        assert_eq!(
            ui_part_of("vertex", &container("sga_dr_vs_pos_color_tex")),
            Some(UiPart::Vertex)
        );
        assert_eq!(
            ui_part_of("pixel", &container("default_ps_tex")),
            Some(UiPart::Pixel)
        );
        assert_eq!(ui_part_of("vertex", &container("sga_dr_vs_pos")), None);
        assert_eq!(ui_part_of("pixel", &container("sga_dr_ps")), None);
        assert_eq!(
            ui_part_of("pixel", &container("sga_dr_vs_pos_color_tex")),
            None
        );
        assert_eq!(ui_part_of("compute", &container("default_ps_tex")), None);
        assert!(hudless_switch(None) && hudless_switch(Some("1")) && !hudless_switch(Some(" 0")));
    }

    /// The copy is taken only of a target that is the presented picture:
    /// its size, and a format the presenter copies alike.
    #[test]
    fn only_the_presented_picture_is_taken() {
        let picture = (3840u64 << 32) | 2160;
        assert!(is_picture((3840, 2160), 28, picture, 28));
        assert!(is_picture((3840, 2160), 29, picture, 28)); // its sRGB view's format
        assert!(!is_picture((3840, 2160), 87, picture, 28));
        assert!(!is_picture((2560, 1440), 28, picture, 28)); // the UI's own target at another size
        assert!(!is_picture((3840, 2160), 28, 0, 28)); // nothing presented yet
        assert!(!is_picture((3840, 2160), 41, picture, 41));
    }

    #[test]
    fn a_frame_is_generated_only_after_a_prepare() {
        assert!(generates(true, true, 41, 1, 41));
        // Recorded ahead: counted at the present before, its own present
        // finds its number.
        assert!(generates(true, true, 42, 0, 42));
        assert!(generates(true, true, 40, 1, 41)); // one since the last present
        assert!(!generates(true, true, 40, 0, 41)); // menus: no upscaling
        assert!(!generates(false, true, 41, 1, 41));
        assert!(!generates(true, false, 41, 1, 41));
    }

    #[test]
    fn our_in_between_frames_count_as_generated() {
        assert_eq!(counted(None, false), [1, 0, 0]);
        assert_eq!(counted(None, true), [1, 1, 0]);
        assert_eq!(counted(Some(true), false), [0, 1, 1]);
        assert_eq!(counted(Some(false), false), [0, 1, 0]);
        // Three for one at 10 fps: 10 real, 20 generated, 30 shown.
        let second = (0..10).flat_map(|_| [Some(true), Some(true), None]).map(|b| counted(b, false));
        let sum = second.fold([0; 3], |a, c| [a[0] + c[0], a[1] + c[1], a[2] + c[2]]);
        assert_eq!(sum, [10, 20, 20]);
    }

    #[test]
    fn presented_rates_must_be_plausible() {
        assert_eq!(presented_rate(100, 220, 60, 1.0), Some(120.0));
        assert_eq!(presented_rate(u32::MAX - 9, 50, 30, 1.0), Some(60.0));
        assert_eq!(presented_rate(100, 120, 60, 1.0), None);
        assert_eq!(presented_rate(100, 400, 60, 1.0), None);
        assert_eq!(presented_rate(100, 160, 0, 1.0), None);
    }

    #[test]
    fn without_the_dll_upscaling_goes_on_and_the_file_is_named() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!dir.path().join(DLL).is_file());
        assert!(SOURCE.contains("v2.4.0") && SOURCE.contains(DLL));
        let (line, live) = {
            set_status(Status::Missing(dir.path().join(DLL)));
            status_line()
        };
        assert!(
            !live && line.contains(DLL) && line.contains("restart"),
            "{line}"
        );
        set_status(Status::Off);
    }
}
