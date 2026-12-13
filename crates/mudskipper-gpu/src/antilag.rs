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
//! the header (`MarkEndOfFrameRendering`, `SetFrameGenFrameType`) are sent
//! only with `MUD_ANTILAG_FG_MARKS=1` ([`fg_marks`], 2026-12-11).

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
        // The SDK's calls do not overlap (the input read, our line's thread
        // and FFX's present thread may each make one).
        static CALLS: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = CALLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // SAFETY: a live interface the driver gave (`init`); `data` is null or
        // a v1 or v2 state that lives over the call.
        unsafe { ((*(*self.0).vtbl).update_anti_lag_state)(self.0, data) }
    }
}

/// The header's `APIData_v2`: frame generation's marks (the flags below),
/// the frame's index always 0 as the header gives it.
#[repr(C)]
struct ApiDataV2 {
    size: u32,
    version: u32,
    flags: u32,
    frame: u64,
    reserved: [u64; 19],
}
const _: () = assert!(size_of::<ApiDataV2>() == 176 && std::mem::offset_of!(ApiDataV2, frame) == 16);

/// `APIData_v2::Flags`: `signalFgFrameType`, `isInterpolatedFrame` and
/// `signalEndOfFrameIdx`.
const SIGNAL_FG_FRAME_TYPE: u32 = 1 << 2;
const IS_INTERPOLATED: u32 = 1 << 3;
const SIGNAL_END_OF_FRAME: u32 = 1 << 5;

impl ApiDataV2 {
    fn new(flags: u32) -> ApiDataV2 {
        ApiDataV2 { size: size_of::<ApiDataV2>() as u32, version: 2, flags, frame: 0, reserved: [0; 19] }
    }
}

/// `MUD_ANTILAG_FG_MARKS=1` (off by default): with Anti-Lag 2 on, the
/// header's two frame generation marks, which it asks for while frames are
/// generated: `MarkEndOfFrameRendering` on our line's thread once the
/// frame's work is submitted, before our `Present` ([`end_of_rendering`]),
/// and `SetFrameGenFrameType` on the presenting thread (FFX's, with frame
/// generation) just before each of the swap chain's own presents, generated
/// or real ([`frame_type`]; seen by `crate::latency`'s hook on DXGI's
/// presents, placed for this too).
///
/// `MUD_AB` can pick it (2026-12-12, the latency review's item 7: L3 was
/// void, the desktop's mode changed under it), so that one standing run
/// with `MUD_LATENCY=1` compares both: the hook on DXGI's presents is
/// placed while it may be on ([`fg_marks_armed`]).
pub(crate) fn fg_marks() -> bool {
    match marks_bit() {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// Whether the marks may be sent in this run: the switch, or `MUD_AB`
/// naming it.
pub(crate) fn fg_marks_armed() -> bool {
    !matches!(marks_bit(), Ok(false))
}

/// [`fg_marks`]: on or off for the run, or `MUD_AB`'s bit.
fn marks_bit() -> &'static Result<bool, u32> {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    BIT.get_or_init(|| {
        let bit = match crate::ab::bit("MUD_ANTILAG_FG_MARKS") {
            Some(bit) => Err(bit),
            None => Ok(crate::switch::on("MUD_ANTILAG_FG_MARKS")),
        };
        if bit != Ok(false) {
            tracing::info!(
                ab = bit.is_err(),
                "Anti-Lag 2's frame generation marks (MUD_ANTILAG_FG_MARKS): sent where Anti-Lag 2 is on"
            );
        }
        bit
    })
}

/// Marks sent since the last [`marks_said`]: frame ends, generated frames'
/// types, real frames' types, and those the driver refused.
static MARKS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
const MARK_END: usize = 0;
const MARK_GENERATED: usize = 1;
const MARK_REAL: usize = 2;
const MARK_REFUSED: usize = 3;

/// The marks for `crate::latency`'s line: on or off, and what was sent
/// since the last line.
pub(crate) fn marks_said() -> String {
    let [end, generated, real, refused] = MARKS.each_ref().map(|m| m.swap(0, Ordering::Relaxed));
    if !fg_marks_armed() {
        return "off".to_owned();
    }
    format!(
        "{} (MUD_ANTILAG_FG_MARKS: {end} frame ends, {generated} generated and {real} real frames' types sent, {refused} refused)",
        if fg_marks() { "on" } else { "off this phase" }
    )
}

/// Whether Anti-Lag 2 is on (the driver has it and it was asked for).
pub(crate) fn active() -> bool {
    matches!(API.get(), Some(Some(_)))
}

/// Sends the mark `flags`, counted as `kind` ([`MARKS`]). A refusal is
/// counted and said once (a driver without the header's version 2 data).
fn mark(flags: u32, kind: usize) {
    if let Some(Some(api)) = API.get() {
        let mut data = ApiDataV2::new(flags);
        let hr = api.update((&raw mut data).cast());
        // S_OK and S_FALSE are both success.
        if hr == 0 || hr == 1 {
            MARKS[kind].fetch_add(1, Ordering::Relaxed);
        } else {
            MARKS[MARK_REFUSED].fetch_add(1, Ordering::Relaxed);
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(hr = format_args!("{:#010x}", hr as u32), flags, "Anti-Lag 2: the driver refused a frame generation mark");
            });
        }
    }
}

/// Our line's thread submitted the frame's work and is about to present it
/// ([`fg_marks`]).
pub(crate) fn end_of_rendering() {
    if fg_marks() {
        mark(SIGNAL_END_OF_FRAME, MARK_END);
    }
}

/// The swap chain's own present is about to be made of a generated frame
/// (`Some(true)`) or a real one (`Some(false)`); `None`: not known
/// ([`fg_marks`]).
pub(crate) fn frame_type(generated: Option<bool>) {
    if let Some(generated) = generated
        && fg_marks()
    {
        let kind = if generated { MARK_GENERATED } else { MARK_REAL };
        mark(SIGNAL_FG_FRAME_TYPE | if generated { IS_INTERPOLATED } else { 0 }, kind);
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
        let before = crate::latency::now_if_wanted();
        // S_OK and S_FALSE are both success; an error is the driver's to keep.
        let _ = api.update(std::ptr::null_mut());
        if let Some(before) = before {
            crate::latency::al2_held(before.elapsed());
        }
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
    fn marks_are_the_headers_v2() {
        let end = ApiDataV2::new(SIGNAL_END_OF_FRAME);
        assert_eq!((end.size, end.version, end.flags, end.frame), (176, 2, 0b10_0000, 0));
        assert_eq!(SIGNAL_FG_FRAME_TYPE | IS_INTERPOLATED, 0b1100);
        assert_eq!(std::mem::offset_of!(ApiDataV2, flags), 8);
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
