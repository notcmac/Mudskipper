//! AMD Anti-Lag 2 (`MUD_ANTILAG=1`; off unless exactly `1`).
//!
//! A port of the DirectX 12 path of `ffx_antilag2_dx12.h` from AMD's Anti-Lag
//! 2.0 SDK, Copyright (c) 2024 Advanced Micro Devices, Inc., under the MIT
//! licence; its text is in `antilag2-LICENSE.txt` next to this file.
//!
//! As the header does: once the host device is made ([`init`]), the AMD
//! driver's `amdxc64.dll`, only if the driver has already loaded it (it is not
//! loaded by us), gives its extension interface through
//! `AmdExtD3DCreateInterface`, which is asked for the Anti-Lag interface
//! (`IAmdExtAntiLagApi`). It is set to on with no frame limit, and then, once a
//! frame, just before the title takes its input ([`before_input`], from the
//! title's first `GetCurrentReading` of a frame), `UpdateAntiLagState(NULL)`
//! lets the driver hold the title there for as long as lowers the lag.
//!
//! No AMD driver (NVIDIA, Intel, the software adapter), or one without Anti-Lag
//! 2: said once in the log, and nothing is done. The frame generation marks of
//! the header (`MarkEndOfFrameRendering`, `SetFrameGenFrameType`) are not sent.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::core::{GUID, Interface};

/// The switch's name.
pub const SWITCH: &str = "MUD_ANTILAG";

/// `IAmdExtAntiLagApi`'s interface id (the header's `MIDL_INTERFACE`).
const IID_ANTI_LAG: GUID = GUID::from_u128(0x44085fbe_e839_40c5_bf38_0ebc5ab4d0a6);

/// The header's `APIData_v1`: the state set (mode 1 on, 2 off; a frame limit,
/// 0 for none).
#[repr(C)]
struct ApiDataV1 {
    size: u32,
    version: u32,
    mode: u32,
    control: *const u8,
    control_length: u32,
    max_fps: u32,
}
const _: () = assert!(size_of::<ApiDataV1>() == 32);

impl ApiDataV1 {
    fn new(on: bool, max_fps: u32) -> ApiDataV1 {
        ApiDataV1 {
            size: size_of::<ApiDataV1>() as u32,
            version: 1,
            mode: if on { 1 } else { 2 },
            control: std::ptr::null(),
            control_length: 0,
            max_fps,
        }
    }
}

/// `IAmdExtAntiLagApi`'s table: `IUnknown`'s three, then `UpdateAntiLagState`.
#[repr(C)]
struct Vtbl {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut Object) -> u32,
    update_anti_lag_state: unsafe extern "system" fn(*mut Object, *mut c_void) -> i32,
}

#[repr(C)]
struct Object {
    vtbl: *const Vtbl,
}

/// The driver's interface, kept for the process (the device lives as long).
struct Api(*mut Object);
// SAFETY: the driver's interface is free-threaded; `before_input` calls it at
// most once a frame, `LAST_FRAME` deciding which thread does.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

impl Api {
    fn update(&self, data: *mut c_void) -> i32 {
        // SAFETY: a live interface the driver gave (`init`); `data` is null or
        // a v1 state that lives over the call.
        unsafe { ((*(*self.0).vtbl).update_anti_lag_state)(self.0, data) }
    }
}

static API: OnceLock<Option<Api>> = OnceLock::new();
/// The title's frame whose input the driver last held for.
static LAST_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);

/// Whether a value of `MUD_ANTILAG` turns it on: on by default since
/// 2026-12-06 (only where the AMD driver has it); `0` or `off`: off.
fn asked(value: Option<&str>) -> bool {
    !matches!(value.map(str::trim), Some("0" | "off"))
}

/// Whether the title's frame `frame` is new to the driver ([`LAST_FRAME`] was
/// `last`).
fn new_frame(last: u64, frame: u64) -> bool {
    last != frame
}

/// Once, with the host device: Anti-Lag 2 where it is asked for and the
/// driver has it.
pub(crate) fn init(device: &ID3D12Device) {
    if !asked(std::env::var(SWITCH).ok().as_deref()) {
        return;
    }
    API.get_or_init(|| match open(device) {
        Ok(api) => {
            tracing::info!("AMD Anti-Lag 2 on ({SWITCH}=1): the driver holds the title before it takes its input");
            Some(api)
        }
        Err(why) => {
            tracing::info!("{SWITCH}=1: AMD Anti-Lag 2 is not there ({why}); nothing done");
            None
        }
    });
}

/// The header's `Initialize`, then its first `Update(enable, 0)`.
fn open(device: &ID3D12Device) -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    type Create = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;
    // SAFETY: a module already loaded (none is loaded here) and an export
    // with the header's signature.
    let module = unsafe { GetModuleHandleA(c"amdxc64.dll".as_ptr().cast()) };
    if module.is_null() {
        return Err("no AMD driver: amdxc64.dll is not loaded".into());
    }
    let create = unsafe { GetProcAddress(module, c"AmdExtD3DCreateInterface".as_ptr().cast()) }
        .ok_or("the AMD driver has no AmdExtD3DCreateInterface")?;
    let create: Create = unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, Create>(create) };
    let mut object: *mut c_void = std::ptr::null_mut();
    let hr = unsafe { create(device.as_raw(), &IID_ANTI_LAG, &mut object) };
    if hr != 0 || object.is_null() {
        return Err(format!("the AMD driver has no Anti-Lag 2 interface ({:#010x})", hr as u32));
    }
    let api = Api(object.cast());
    // Off first, as the header's Initialize, then on with no frame limit.
    for on in [false, true] {
        let mut data = ApiDataV1::new(on, 0);
        let hr = api.update((&raw mut data).cast());
        if hr != 0 {
            // SAFETY: the interface was given above and is not kept.
            unsafe { ((*(*api.0).vtbl).release)(api.0) };
            return Err(format!("the AMD driver did not take the Anti-Lag 2 state ({:#010x})", hr as u32));
        }
    }
    Ok(api)
}

/// Just before the title takes its input: the first time in each of the
/// title's frames, the driver's delay (the header's per-frame `Update`).
/// Nothing where Anti-Lag 2 is off or not there.
pub fn before_input() {
    let Some(Some(api)) = API.get() else {
        return;
    };
    let frame = crate::frames_begun();
    if new_frame(LAST_FRAME.swap(frame, Ordering::AcqRel), frame) {
        // S_OK and S_FALSE are both success; an error is the driver's to keep.
        let _ = api.update(std::ptr::null_mut());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_unless_turned_off() {
        for v in [None, Some("1"), Some(""), Some(" 1")] {
            assert!(asked(v), "{v:?}");
        }
        for v in [Some("0"), Some(" 0 "), Some("off")] {
            assert!(!asked(v), "{v:?}");
        }
    }

    #[test]
    fn once_a_frame() {
        assert!(new_frame(u64::MAX, 0));
        assert!(new_frame(4, 5));
        assert!(!new_frame(5, 5));
    }

    #[test]
    fn state_is_the_headers_v1() {
        let on = ApiDataV1::new(true, 0);
        assert_eq!((on.size, on.version, on.mode, on.max_fps), (32, 1, 1, 0));
        assert!(on.control.is_null() && on.control_length == 0);
        assert_eq!(ApiDataV1::new(false, 60).mode, 2);
        assert_eq!(std::mem::offset_of!(ApiDataV1, control), 16);
        assert_eq!(std::mem::offset_of!(ApiDataV1, max_fps), 28);
    }
}
