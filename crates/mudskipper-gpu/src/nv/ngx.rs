//! NVIDIA only: DLSS through NGX, the driver's own core (`_nvngx.dll`):
//! Super Resolution in place of Streamline's where DLSS is asked for
//! (`MUD_DLSS=1`), and the frame generation of [`super::dlssg`]. One NGX
//! client serves both: Streamline's DLSS initialises NGX on its own, and two
//! clients of one core in one process is not a form either SDK describes.
//! On by default on an NVIDIA card; `MUD_NV_NGX=0`: Streamline's DLSS as
//! before, and Mudskipper's own frame generation (DLSS's needs NGX).
//!
//! Ported on 2026-12-05 from CNF-Larp v2026.12.05
//! (`crates/larp-gpu/src/dlss.rs`: the core's loading, its parameter maps,
//! `prepare`, `make_feature` and the evaluation of `dispatch`), GPL-3.0.
//! What differs here: the title's FidelityFX dispatch is still answered by
//! the PC FidelityFX bridge (`mudskipper_hle::modules::fidelityfx`), which
//! hands its host textures and states to [`upscale`] where it hands them to
//! Streamline otherwise; the model files are looked for in the DLSS folder
//! the launcher fills (`MUD_DLSS_DIR`, else `dlss` beside the program:
//! `nvngx_dlss.dll`, `nvngx_dlssg.dll`); nothing is downloaded.
//!
//! CNF's notes, kept because they are the reasons:
//! - NGX is called by function pointer from the driver's core library, not
//!   linked: nothing of NVIDIA's is part of this program. Its parameter maps
//!   are a C++ interface, called through its table of virtual functions,
//!   whose layout is checked at start ([`Layout`], [`probe`]).
//! - NGX's calls are not thread-safe: every one goes under [`lock`].
//! - A feature is made for the largest render size the context allows, so
//!   a dynamic render size does not make it again.
//!
//! Switches: `MUD_NV_NGX` (on unless `0`), `MUD_NV_DLSS_PRESET` (a letter A-O or
//! its number; default M, as CNF's), `MUD_NV_DLSS_LOG=1` (NGX's own lines,
//! at debug level). On an AMD or Intel card nothing here runs.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES,
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::core::Interface;

// FidelityFX's creation flags (`ffx_upscale.h`), as the bridge passes them.
const FFX_HDR: u32 = 1 << 0;
const FFX_DISPLAY_RESOLUTION_MV: u32 = 1 << 1;
const FFX_MV_JITTERED: u32 = 1 << 2;
const FFX_DEPTH_INVERTED: u32 = 1 << 3;
const FFX_AUTO_EXPOSURE: u32 = 1 << 5;

// NGX constants (`nvsdk_ngx_defs.h`).
const NGX_VERSION_API: u32 = 0x15;
const NGX_ENGINE_CUSTOM: i32 = 0;
const NGX_FEATURE_SUPER_SAMPLING: i32 = 1;
const DLSS_IS_HDR: i32 = 1 << 0;
const DLSS_MV_LOW_RES: i32 = 1 << 1;
const DLSS_MV_JITTERED: i32 = 1 << 2;
const DLSS_DEPTH_INVERTED: i32 = 1 << 3;
const DLSS_AUTO_EXPOSURE: i32 = 1 << 6;
/// `NVSDK_NGX_DLSS_Hint_Render_Preset_M` (CNF's default).
const PRESET_M: u32 = 13;

/// `NVSDK_NGX_SUCCEED`.
pub(crate) fn succeeded(result: u32) -> bool {
    result & 0xFFF0_0000 != 0xBAD0_0000
}

// The core's exports (`nvsdk_ngx.h`; `__cdecl`, the Win64 convention).
type InitProjectId = unsafe extern "C" fn(
    project: *const u8,
    engine: i32,
    engine_version: *const u8,
    data_path: *const u16,
    device: *mut c_void,
    version: u32,
    info: *const CommonInfo,
) -> u32;
pub(crate) type GetParams = unsafe extern "C" fn(out: *mut *mut Params) -> u32;
pub(crate) type DestroyParams = unsafe extern "C" fn(params: *mut Params) -> u32;
pub(crate) type CreateFeature =
    unsafe extern "C" fn(list: *mut c_void, feature: i32, params: *mut Params, handle: *mut *mut c_void) -> u32;
pub(crate) type EvaluateFeature =
    unsafe extern "C" fn(list: *mut c_void, handle: *const c_void, params: *const Params, progress: *const c_void) -> u32;
pub(crate) type ReleaseFeature = unsafe extern "C" fn(handle: *mut c_void) -> u32;
type LogCallback = unsafe extern "C" fn(message: *const u8, level: u32, feature: i32);

/// `NVSDK_NGX_FeatureCommonInfo`.
#[repr(C)]
struct CommonInfo {
    paths: *const *const u16,
    path_count: u32,
    internal: *mut c_void,
    log: Option<LogCallback>,
    log_level: u32,
    other_sinks_off: bool,
}

/// `NVSDK_NGX_Parameter`: a C++ object, its virtual function table first.
#[repr(C)]
pub(crate) struct Params {
    vtable: *const usize,
}

/// Where each `Set` and `Get` overload of `NVSDK_NGX_Parameter` is in its
/// table. Declared: `Set` for u64, f32, f64, u32, i32, D3D11, D3D12,
/// pointer, the same eight `Get`, then `Reset`. MSVC places the overloads
/// of one name in reverse order of declaration; which layout the core has
/// is found at start ([`probe`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    set_u32: usize,
    set_i32: usize,
    set_f32: usize,
    set_d3d12: usize,
    set_pointer: usize,
    get_u32: usize,
    get_i32: usize,
    get_f32: usize,
    name: &'static str,
}

const LAYOUTS: [Layout; 2] = [
    Layout {
        set_u32: 4,
        set_i32: 3,
        set_f32: 6,
        set_d3d12: 1,
        set_pointer: 0,
        get_u32: 12,
        get_i32: 11,
        get_f32: 14,
        name: "overloads in reverse order",
    },
    Layout {
        set_u32: 3,
        set_i32: 4,
        set_f32: 1,
        set_d3d12: 6,
        set_pointer: 7,
        get_u32: 11,
        get_i32: 12,
        get_f32: 9,
        name: "overloads in declared order",
    },
];

/// A parameter map of NGX's and the layout of its table.
#[derive(Clone, Copy)]
pub(crate) struct Map {
    pub(crate) params: *mut Params,
    pub(crate) layout: Layout,
}

impl Map {
    fn slot(&self, index: usize) -> usize {
        // SAFETY: a live map from the core; its table has 17 entries and
        // every index here is below that.
        unsafe { (*self.params).vtable.add(index).read() }
    }

    pub(crate) fn set_u32(&self, name: &std::ffi::CStr, value: u32) {
        // SAFETY: the table's entry for this overload ([`Layout`]).
        let f: unsafe extern "C" fn(*mut Params, *const u8, u32) = unsafe { std::mem::transmute(self.slot(self.layout.set_u32)) };
        // SAFETY: a live map and a terminated name.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    pub(crate) fn set_i32(&self, name: &std::ffi::CStr, value: i32) {
        // SAFETY: as `set_u32`.
        let f: unsafe extern "C" fn(*mut Params, *const u8, i32) = unsafe { std::mem::transmute(self.slot(self.layout.set_i32)) };
        // SAFETY: as `set_u32`.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    pub(crate) fn set_f32(&self, name: &std::ffi::CStr, value: f32) {
        // SAFETY: as `set_u32`.
        let f: unsafe extern "C" fn(*mut Params, *const u8, f32) = unsafe { std::mem::transmute(self.slot(self.layout.set_f32)) };
        // SAFETY: as `set_u32`.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    pub(crate) fn set_resource(&self, name: &std::ffi::CStr, value: *mut c_void) {
        // SAFETY: as `set_u32`.
        let f: unsafe extern "C" fn(*mut Params, *const u8, *mut c_void) =
            unsafe { std::mem::transmute(self.slot(self.layout.set_d3d12)) };
        // SAFETY: as `set_u32`; NGX holds no reference to the resource.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    /// A pointer the feature reads at its evaluation (a matrix): it must stay
    /// valid until then.
    pub(crate) fn set_pointer(&self, name: &std::ffi::CStr, value: *const c_void) {
        // SAFETY: as `set_u32`.
        let f: unsafe extern "C" fn(*mut Params, *const u8, *const c_void) =
            unsafe { std::mem::transmute(self.slot(self.layout.set_pointer)) };
        // SAFETY: as `set_u32`.
        unsafe { f(self.params, name.as_ptr().cast(), value) };
    }

    /// A `Get` overload into eight bytes (wider than any of the kinds read).
    fn get(&self, index: usize, name: &std::ffi::CStr) -> Option<u64> {
        let mut out = 0u64;
        // SAFETY: the table's entry; every overload takes a pointer to at
        // most eight bytes.
        let f: unsafe extern "C" fn(*const Params, *const u8, *mut u64) -> u32 = unsafe { std::mem::transmute(self.slot(index)) };
        // SAFETY: a live map, a terminated name and eight writable bytes.
        let result = unsafe { f(self.params, name.as_ptr().cast(), &mut out) };
        succeeded(result).then_some(out)
    }

    pub(crate) fn get_i32(&self, name: &std::ffi::CStr) -> Option<i32> {
        self.get(self.layout.get_i32, name).map(|v| v as u32 as i32)
    }

    pub(crate) fn get_u32(&self, name: &std::ffi::CStr) -> Option<u32> {
        self.get(self.layout.get_u32, name).map(|v| v as u32)
    }
}

/// The core's functions and what init gave.
pub(crate) struct Ngx {
    pub(crate) capability: GetParams,
    pub(crate) allocate: GetParams,
    pub(crate) destroy: DestroyParams,
    pub(crate) create: CreateFeature,
    pub(crate) evaluate: EvaluateFeature,
    pub(crate) release: ReleaseFeature,
    pub(crate) layout: Layout,
    preset: u32,
}

// SAFETY: function pointers into the core, and plain values.
unsafe impl Send for Ngx {}
// SAFETY: as above; calls into NGX go under [`LOCK`].
unsafe impl Sync for Ngx {}

static NGX: OnceLock<Ngx> = OnceLock::new();

/// NGX, once [`start`] made it ready.
pub(crate) fn ngx() -> Option<&'static Ngx> {
    NGX.get()
}

/// NGX's calls are not thread-safe: every one goes under this.
static LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether NGX is to be used: an NVIDIA card, `MUD_NV_NGX` not `0`.
pub(crate) fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    super::nvidia() && *ASKED.get_or_init(|| super::switch("MUD_NV_NGX", true))
}

/// A UTF-16 string, terminated.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The folders the registry names for NGX's core, in the order NVIDIA's
/// own loader reads them (`nvsdk_ngx_loader.h`): the driver's keys (a
/// driver installed into the driver store), then the older location.
fn core_folders() -> Vec<String> {
    [
        (r"SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\NGXCore", "NGXPath"),
        (r"SYSTEM\CurrentControlSet\Services\nvlddmkm\NGXCore", "NGXPath"),
        (r"SOFTWARE\NVIDIA Corporation\Global\NGXCore", "FullPath"),
    ]
    .into_iter()
    .filter_map(|(key, value)| registry_text(key, value))
    .collect()
}

/// A text value under `HKEY_LOCAL_MACHINE`.
fn registry_text(key: &str, value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let key = wide(key);
    let value = wide(value);
    let mut buffer = vec![0u16; 1024];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: terminated strings and a buffer of `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

/// Loads NGX's core: from the registry's folders, else by name.
fn load_core() -> Result<(usize, String), String> {
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
    let mut tried = Vec::new();
    let named = core_folders().into_iter().map(|folder| format!(r"{}\_nvngx.dll", folder.trim_end_matches('\\')));
    for path in named.chain(["_nvngx.dll".to_owned(), "nvngx.dll".to_owned()]) {
        let w = wide(&path);
        // SAFETY: a terminated path.
        let module = unsafe { LoadLibraryW(w.as_ptr()) };
        if !module.is_null() {
            return Ok((module as usize, path));
        }
        tried.push(path);
    }
    Err(format!("no NGX core ({})", tried.join(", ")))
}

fn export(module: usize, name: &std::ffi::CStr) -> Result<usize, String> {
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    // SAFETY: a loaded module and a terminated name.
    match unsafe { GetProcAddress(module as _, name.as_ptr().cast()) } {
        Some(f) => Ok(f as usize),
        None => Err(format!("the NGX core has no {}", name.to_string_lossy())),
    }
}

/// NGX's own log lines (`MUD_NV_DLSS_LOG=1`).
unsafe extern "C" fn ngx_log(message: *const u8, _level: u32, _feature: i32) {
    if message.is_null() {
        return;
    }
    // SAFETY: NGX passes a terminated string, valid for the call.
    let text = unsafe { std::ffi::CStr::from_ptr(message.cast()) };
    tracing::debug!("NGX: the library says: {}", text.to_string_lossy().trim_end());
}

/// Which layout the core's parameter maps have: an integer and a float set
/// and read back on a map of its own. None if neither layout reads them.
fn probe(allocate: GetParams, destroy: DestroyParams) -> Option<Layout> {
    for layout in LAYOUTS {
        let mut params = std::ptr::null_mut();
        // SAFETY: the core's export; it writes the map's pointer.
        if !succeeded(unsafe { allocate(&mut params) }) || params.is_null() {
            return None;
        }
        let map = Map { params, layout };
        map.set_u32(c"mud.probe.u32", 0x1234_5678);
        map.set_f32(c"mud.probe.f32", 2.5);
        let whole = map.get_u32(c"mud.probe.u32") == Some(0x1234_5678)
            && map.get(layout.get_f32, c"mud.probe.f32").map(|v| v as u32) == Some(2.5f32.to_bits());
        // SAFETY: a map from `allocate`.
        unsafe { destroy(params) };
        if whole {
            return Some(layout);
        }
    }
    None
}

/// The preset asked (`MUD_NV_DLSS_PRESET`: a letter or the number), else M.
fn preset() -> u32 {
    match std::env::var("MUD_NV_DLSS_PRESET") {
        Ok(v) => {
            let v = v.trim();
            match v.parse::<u32>() {
                Ok(n) => n,
                Err(_) => match v.to_ascii_uppercase().as_bytes() {
                    [c @ b'A'..=b'O'] => u32::from(c - b'A') + 1,
                    _ => PRESET_M,
                },
            }
        }
        Err(_) => PRESET_M,
    }
}

fn preset_name(preset: u32) -> String {
    match preset {
        1..=15 => char::from(b'A' + (preset - 1) as u8).to_string(),
        n => n.to_string(),
    }
}

/// The model folder: `MUD_DLSS_DIR`, else `dlss` beside the program (the
/// folder the launcher fills for DLSS).
fn model_folder() -> Option<String> {
    if let Some(named) = std::env::var("MUD_DLSS_DIR").ok().filter(|v| !v.trim().is_empty()) {
        return Some(named);
    }
    let dir = std::env::current_exe().ok()?.parent()?.join("dlss");
    dir.is_dir().then(|| dir.to_string_lossy().into_owned())
}

/// What [`start`] gave: the line said, or why NGX is not used.
static STARTED: OnceLock<Result<String, String>> = OnceLock::new();

/// Makes NGX ready on the host `device`, once, if asked for ([`asked`]):
/// loads the core, initialises it with a project identifier, asks whether
/// DLSS is there and checks the parameter maps' layout. `None` when not
/// asked; `Some(Err)` says why DLSS by NGX is not used.
pub(crate) fn start(device: &ID3D12Device) -> Option<&'static Result<String, String>> {
    if !asked() {
        return None;
    }
    Some(STARTED.get_or_init(|| {
        let started = init(device);
        match &started {
            Ok(line) => tracing::info!("DLSS by NGX (NVIDIA path, MUD_NV_NGX; CNF's): {line}"),
            Err(why) => tracing::warn!("DLSS by NGX was asked for (NVIDIA path) and is not used: {why}"),
        }
        started
    }))
}

/// Whether NGX's DLSS upscales: started and not refused.
pub(crate) fn upscales() -> bool {
    NGX.get().is_some() && !REFUSED_FOR_RUN.load(Relaxed)
}

fn init(device: &ID3D12Device) -> Result<String, String> {
    let (module, core) = load_core()?;
    let init = export(module, c"NVSDK_NGX_D3D12_Init_ProjectID")?;
    let get_capability = export(module, c"NVSDK_NGX_D3D12_GetCapabilityParameters")?;
    let allocate = export(module, c"NVSDK_NGX_D3D12_AllocateParameters")?;
    let destroy = export(module, c"NVSDK_NGX_D3D12_DestroyParameters")?;
    let create = export(module, c"NVSDK_NGX_D3D12_CreateFeature")?;
    let evaluate = export(module, c"NVSDK_NGX_D3D12_EvaluateFeature")?;
    let release = export(module, c"NVSDK_NGX_D3D12_ReleaseFeature")?;
    // SAFETY: the core's exports, of these signatures (`nvsdk_ngx.h`).
    let (init, get_capability, allocate, destroy, create, evaluate, release): (
        InitProjectId,
        GetParams,
        GetParams,
        DestroyParams,
        CreateFeature,
        EvaluateFeature,
        ReleaseFeature,
    ) = unsafe {
        (
            std::mem::transmute::<usize, InitProjectId>(init),
            std::mem::transmute::<usize, GetParams>(get_capability),
            std::mem::transmute::<usize, GetParams>(allocate),
            std::mem::transmute::<usize, DestroyParams>(destroy),
            std::mem::transmute::<usize, CreateFeature>(create),
            std::mem::transmute::<usize, EvaluateFeature>(evaluate),
            std::mem::transmute::<usize, ReleaseFeature>(release),
        )
    };
    let model = model_folder();
    // Kept for the run: NGX may look in the folder after init returns.
    let paths: &'static [*const u16] =
        Box::leak(model.as_deref().map(|p| Box::leak(wide(p).into_boxed_slice()).as_ptr()).into_iter().collect());
    let log = super::switch("MUD_NV_DLSS_LOG", false);
    let info: &'static CommonInfo = Box::leak(Box::new(CommonInfo {
        paths: if paths.is_empty() { std::ptr::null() } else { paths.as_ptr() },
        path_count: paths.len() as u32,
        internal: std::ptr::null_mut(),
        log: log.then_some(ngx_log as LogCallback),
        log_level: u32::from(log),
        other_sinks_off: false,
    }));
    // NGX writes its own files (logs) under this folder.
    let data = wide(&std::env::temp_dir().to_string_lossy());
    // A project identifier of ours (GUID form), engine "custom".
    const PROJECT: &std::ffi::CStr = c"3b8f6a2e-1c47-4d0b-9a5e-7f2c6d81e403";
    // SAFETY: the export, with terminated strings, the live host device and
    // an information block that outlives the call.
    let result = unsafe {
        init(PROJECT.as_ptr().cast(), NGX_ENGINE_CUSTOM, c"1.0".as_ptr().cast(), data.as_ptr(), device.as_raw(), NGX_VERSION_API, info)
    };
    if !succeeded(result) {
        return Err(format!("NGX init refused ({result:#x}; core {core})"));
    }
    let layout = probe(allocate, destroy).ok_or("NGX's parameter maps have neither known layout")?;
    let mut caps = std::ptr::null_mut();
    // SAFETY: the export; it writes the map's pointer.
    let result = unsafe { get_capability(&mut caps) };
    if !succeeded(result) || caps.is_null() {
        return Err(format!("NGX gave no capability parameters ({result:#x})"));
    }
    let map = Map { params: caps, layout };
    let available = map.get_i32(c"SuperSampling.Available");
    let old_driver = map.get_i32(c"SuperSampling.NeedsUpdatedDriver");
    let init_result = map.get_i32(c"SuperSampling.FeatureInitResult");
    // SAFETY: a map from `get_capability`, which the caller destroys.
    unsafe { destroy(caps) };
    if old_driver.is_some_and(|v| v != 0) {
        return Err("DLSS needs a newer driver".to_owned());
    }
    if available != Some(1) {
        return Err(format!(
            "DLSS is not available (SuperSampling.Available {available:?}, FeatureInitResult {init_result:?}; model folder {})",
            model.as_deref().unwrap_or("none: MUD_DLSS_DIR unset and no dlss folder beside the program")
        ));
    }
    let preset = preset();
    let _ = NGX.set(Ngx { capability: get_capability, allocate, destroy, create, evaluate, release, layout, preset });
    Ok(format!(
        "NGX core {core}, model folder {}, preset {}, parameter maps with {}",
        model.as_deref().unwrap_or("none (the program's own)"),
        preset_name(preset),
        layout.name
    ))
}

/// A DLSS feature and the parameter map it is evaluated with.
struct Feature {
    handle: usize,
    params: usize,
    /// Render and output size it was made for, auto exposure, FidelityFX's
    /// flags.
    render: [u32; 2],
    output: [u32; 2],
    auto_exposure: bool,
    flags: u32,
}

impl Drop for Feature {
    fn drop(&mut self) {
        let Some(ngx) = NGX.get() else { return };
        let _held = lock();
        // SAFETY: a handle and a map from the core, used by nothing that is
        // still to run ([`retire`] kept it until then).
        unsafe {
            let result = (ngx.release)(self.handle as *mut c_void);
            if !succeeded(result) {
                tracing::warn!(result = format_args!("{result:#x}"), "DLSS (NGX): a feature could not be released");
            }
            (ngx.destroy)(self.params as *mut Params);
        }
    }
}

// SAFETY: two integers that name NGX objects; they are used under `LOCK`.
unsafe impl Send for Feature {}
// SAFETY: as above.
unsafe impl Sync for Feature {}

/// The feature in use, and what could not be made (not asked again).
static FEATURE: Mutex<Option<Arc<Feature>>> = Mutex::new(None);
static REFUSED: Mutex<Option<([u32; 2], [u32; 2], bool, u32)>> = Mutex::new(None);
/// Features replaced, each with the title present after which no list that
/// evaluated it is still to run.
static RETIRED: Mutex<Vec<(u64, Arc<Feature>)>> = Mutex::new(Vec::new());
/// An evaluation refused: Streamline's or FSR's upscaling for the rest of
/// the run (no switching back and forth).
static REFUSED_FOR_RUN: AtomicBool = AtomicBool::new(false);
static EVALUATED: AtomicU64 = AtomicU64::new(0);

/// Lets go of retired features whose lists have run (16 title presents on:
/// a list is submitted within a frame or two of its recording).
fn retire(old: Option<Arc<Feature>>) {
    let now = crate::queue::title_presents();
    let mut retired = RETIRED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = old {
        retired.push((now + 16, old));
    }
    retired.retain(|(after, _)| *after > now);
}

fn perf_quality(ratio: f32) -> i32 {
    match ratio {
        r if r >= 0.98 => 5, // DLAA
        r if r >= 0.65 => 2, // MaxQuality (0.667)
        r if r >= 0.57 => 1, // Balanced (0.58)
        r if r >= 0.49 => 0, // MaxPerf (0.5)
        _ => 3,              // UltraPerformance (0.333)
    }
}

/// Makes a feature on `list` for a render size up to `render` and an output
/// of `output`.
fn make_feature(ngx: &Ngx, flags_ffx: u32, list: *mut c_void, render: [u32; 2], output: [u32; 2], auto_exposure: bool) -> Option<Feature> {
    let mut params = std::ptr::null_mut();
    // SAFETY: the export; it writes the map's pointer.
    let result = unsafe { (ngx.allocate)(&mut params) };
    if !succeeded(result) || params.is_null() {
        tracing::warn!(result = format_args!("{result:#x}"), "DLSS (NGX): no parameter map");
        return None;
    }
    let map = Map { params, layout: ngx.layout };
    let quality = perf_quality(render[0] as f32 / output[0].max(1) as f32);
    let mut flags = 0;
    if flags_ffx & FFX_HDR != 0 {
        flags |= DLSS_IS_HDR;
    }
    if flags_ffx & FFX_DISPLAY_RESOLUTION_MV == 0 {
        flags |= DLSS_MV_LOW_RES;
    }
    if flags_ffx & FFX_MV_JITTERED != 0 {
        flags |= DLSS_MV_JITTERED;
    }
    if flags_ffx & FFX_DEPTH_INVERTED != 0 {
        flags |= DLSS_DEPTH_INVERTED;
    }
    if auto_exposure {
        flags |= DLSS_AUTO_EXPOSURE;
    }
    map.set_u32(c"CreationNodeMask", 1);
    map.set_u32(c"VisibilityNodeMask", 1);
    map.set_u32(c"Width", render[0]);
    map.set_u32(c"Height", render[1]);
    map.set_u32(c"OutWidth", output[0]);
    map.set_u32(c"OutHeight", output[1]);
    map.set_i32(c"PerfQualityValue", quality);
    map.set_i32(c"DLSS.Feature.Create.Flags", flags);
    map.set_i32(c"DLSS.Enable.Output.Subrects", 0);
    map.set_i32(c"FreeMemOnReleaseFeature", 1);
    for hint in [
        c"DLSS.Hint.Render.Preset.DLAA",
        c"DLSS.Hint.Render.Preset.Quality",
        c"DLSS.Hint.Render.Preset.Balanced",
        c"DLSS.Hint.Render.Preset.Performance",
        c"DLSS.Hint.Render.Preset.UltraPerformance",
        c"DLSS.Hint.Render.Preset.UltraQuality",
    ] {
        map.set_u32(hint, ngx.preset);
    }
    let mut handle = std::ptr::null_mut();
    if let Some(host) = crate::host::host() {
        host.log_video_memory("right before the DLSS feature (NGX) is made");
    }
    // SAFETY: an open host list, a map of the core's and its out pointer.
    let result = unsafe { (ngx.create)(list, NGX_FEATURE_SUPER_SAMPLING, params, &mut handle) };
    if let Some(host) = crate::host::host() {
        host.log_video_memory("right after the DLSS feature (NGX) is made");
    }
    if !succeeded(result) || handle.is_null() {
        // SAFETY: a map from `allocate`.
        unsafe { (ngx.destroy)(params) };
        tracing::warn!(result = format_args!("{result:#x}"), "DLSS (NGX): the feature could not be made");
        return None;
    }
    tracing::info!(
        render = format_args!("{}x{}", render[0], render[1]),
        output = format_args!("{}x{}", output[0], output[1]),
        perf_quality = quality,
        preset = preset_name(ngx.preset),
        flags = format_args!("{flags:#x}"),
        "DLSS (NGX): feature made"
    );
    Some(Feature { handle: handle as usize, params: params as usize, render, output, auto_exposure, flags: flags_ffx })
}

/// One texture of an upscaling on the host: the resource and the D3D12
/// state it is in.
#[derive(Clone, Copy)]
pub struct Texture {
    pub resource: *mut c_void,
    pub state: u32,
}

/// What an upscaling gives DLSS: FidelityFX's, its textures the host's.
pub struct Upscale {
    pub color: Texture,
    pub depth: Texture,
    pub motion: Texture,
    pub exposure: Option<Texture>,
    pub output: Texture,
    pub render: [u32; 2],
    pub output_size: [u32; 2],
    pub max_render: [u32; 2],
    pub jitter: [f32; 2],
    pub motion_scale: [f32; 2],
    pub reset: bool,
    pub pre_exposure: f32,
    pub frame_ms: f32,
    /// FidelityFX's creation flags of the context.
    pub flags: u32,
}

/// The state NGX reads an input in, or writes the output in: a barrier to
/// it and back where the title's is another.
fn barrier(list: &ID3D12GraphicsCommandList, t: Texture, wanted: D3D12_RESOURCE_STATES, back: bool) {
    let state = D3D12_RESOURCE_STATES(t.state as i32);
    if state.0 & wanted.0 == wanted.0 {
        return;
    }
    // SAFETY: a live texture the caller holds.
    let Some(resource) = (unsafe { ID3D12Resource::from_raw_borrowed(&t.resource) }) else { return };
    let (before, after) = if back { (wanted, state) } else { (state, wanted) };
    // SAFETY: an open list; the texture is in `before` there.
    unsafe { list.ResourceBarrier(&[crate::host::transition(resource, before, after)]) };
}

/// Records DLSS's upscaling of `u` on `list` (the title's host list, open);
/// false: the caller upscales it its own way (NGX is not there, no feature
/// for these sizes, or an evaluation was refused: then for the run).
pub(crate) fn upscale(list: &ID3D12GraphicsCommandList, u: &Upscale) -> bool {
    let Some(ngx) = NGX.get() else { return false };
    if REFUSED_FOR_RUN.load(Relaxed) {
        return false;
    }
    let raw = list.as_raw();
    let render_max = [u.max_render[0].max(u.render[0]), u.max_render[1].max(u.render[1])];
    let auto_exposure = u.flags & FFX_AUTO_EXPOSURE != 0 || u.exposure.is_none();
    let feature = {
        let mut slot = FEATURE.lock().unwrap_or_else(|e| e.into_inner());
        let fits = slot.as_ref().is_some_and(|f| {
            f.output == u.output_size
                && u.render[0] <= f.render[0]
                && u.render[1] <= f.render[1]
                && (f.auto_exposure || !auto_exposure)
                && f.flags == u.flags
        });
        if fits {
            slot.clone()
        } else {
            let asked = (render_max, u.output_size, auto_exposure, u.flags);
            let mut refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
            if *refused == Some(asked) {
                None
            } else {
                let made = {
                    let _held = lock();
                    make_feature(ngx, u.flags, raw, render_max, u.output_size, auto_exposure)
                };
                *refused = made.is_none().then_some(asked);
                let feature = made.map(Arc::new);
                let old = std::mem::replace(&mut *slot, feature.clone());
                drop(slot);
                retire(old);
                if feature.is_some() {
                    crate::overlay::set_upscaler(format!(
                        "NVIDIA DLSS (NGX) · {}×{} → {}×{}",
                        u.render[0], u.render[1], u.output_size[0], u.output_size[1]
                    ));
                }
                feature
            }
        }
    };
    let Some(feature) = feature else { return false };
    const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let inputs: Vec<Texture> = [Some(u.color), Some(u.depth), Some(u.motion), u.exposure].into_iter().flatten().collect();
    for &t in &inputs {
        barrier(list, t, READ, false);
    }
    barrier(list, u.output, WRITE, false);
    let map = Map { params: feature.params as *mut Params, layout: ngx.layout };
    let result = {
        let _held = lock();
        map.set_resource(c"Color", u.color.resource);
        map.set_resource(c"Output", u.output.resource);
        map.set_resource(c"Depth", u.depth.resource);
        map.set_resource(c"MotionVectors", u.motion.resource);
        map.set_resource(c"ExposureTexture", u.exposure.map_or(std::ptr::null_mut(), |e| e.resource));
        map.set_f32(c"Jitter.Offset.X", u.jitter[0]);
        map.set_f32(c"Jitter.Offset.Y", u.jitter[1]);
        map.set_f32(c"MV.Scale.X", if u.motion_scale[0] == 0.0 { 1.0 } else { u.motion_scale[0] });
        map.set_f32(c"MV.Scale.Y", if u.motion_scale[1] == 0.0 { 1.0 } else { u.motion_scale[1] });
        map.set_i32(c"Reset", i32::from(u.reset));
        map.set_f32(c"Sharpness", 0.0);
        map.set_u32(c"DLSS.Render.Subrect.Dimensions.Width", u.render[0]);
        map.set_u32(c"DLSS.Render.Subrect.Dimensions.Height", u.render[1]);
        map.set_f32(c"DLSS.Pre.Exposure", if u.pre_exposure > 0.0 && u.pre_exposure.is_finite() { u.pre_exposure } else { 1.0 });
        map.set_f32(c"DLSS.Exposure.Scale", 1.0);
        if u.frame_ms > 0.0 {
            map.set_f32(c"FrameTimeDeltaInMsec", u.frame_ms);
        }
        // SAFETY: an open host list, a live feature and its map.
        unsafe { (ngx.evaluate)(raw, feature.handle as *const c_void, map.params, std::ptr::null()) }
    };
    barrier(list, u.output, WRITE, true);
    for &t in inputs.iter().rev() {
        barrier(list, t, READ, true);
    }
    // Kept until the list has run.
    retire(None);
    RETIRED.lock().unwrap_or_else(|e| e.into_inner()).push((crate::queue::title_presents() + 16, feature));
    if succeeded(result) {
        if EVALUATED.fetch_add(1, Relaxed) == 0 {
            tracing::info!(render = ?u.render, output = ?u.output_size, "DLSS (NGX): first upscaling");
        }
        true
    } else {
        tracing::warn!(result = format_args!("{result:#x}"), "DLSS (NGX) refused an upscaling; the other upscaler takes over for the run");
        REFUSED_FOR_RUN.store(true, Relaxed);
        false
    }
}
