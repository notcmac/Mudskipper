//! The device the title gets from device creation, laid out as its inlined
//! code expects: the object header, then device fields (the layout is the
//! console's, carried over from `mudskipper-gpu` with its checks). Stage 1:
//! the device answers for its interfaces; every other method logs its table
//! offset and fails, so a run shows the next one to write.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;

use crate::object::{E_NOTIMPL};

use crate::object::{self, E_INVALIDARG, E_NOINTERFACE, HRESULT, Iid, Object, S_FALSE, S_OK, Table, This, guid, guid_text};

/// The device interface id (the same as on PC). Titles also import it as
/// data.
pub static IID: Iid = guid(
    0x189819f1,
    0x1db6,
    0x4b57,
    [0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7],
);

/// The levels the device answers to, as on PC: `ID3D12Device1` to
/// `ID3D12Device8`, and `ID3D12Device11`, which the title creates
/// its device as. Each level's table is the one before plus its methods.
const LEVEL_IIDS: [Iid; 9] = [
    guid(
        0x77acce80,
        0x638e,
        0x4e65,
        [0x88, 0x95, 0xc1, 0xf2, 0x33, 0x86, 0x86, 0x3e],
    ),
    guid(
        0x30baa41e,
        0xb15b,
        0x475c,
        [0xa0, 0xbb, 0x1a, 0xf5, 0xc5, 0xb6, 0x43, 0x28],
    ),
    guid(
        0x81dadc15,
        0x2bad,
        0x4392,
        [0x93, 0xc5, 0x10, 0x13, 0x45, 0xc4, 0xaa, 0x98],
    ),
    guid(
        0xe865df17,
        0xa9ee,
        0x46f9,
        [0xa4, 0x63, 0x30, 0x98, 0x31, 0x5a, 0xa2, 0xe5],
    ),
    guid(
        0x8b4f173b,
        0x2fea,
        0x4b80,
        [0x8f, 0x58, 0x43, 0x07, 0x19, 0x1a, 0xb9, 0x5d],
    ),
    guid(
        0xc70b221b,
        0x40e4,
        0x4a17,
        [0x89, 0xaf, 0x02, 0x5a, 0x07, 0x27, 0xa6, 0xdc],
    ),
    guid(
        0x5c014b53,
        0x68a1,
        0x4b9b,
        [0x8b, 0xd1, 0xdd, 0x60, 0x46, 0xb9, 0x35, 0x8b],
    ),
    guid(
        0x728f1fa2,
        0xea11,
        0x4a9f,
        [0x9b, 0x52, 0x9b, 0x42, 0xa4, 0x84, 0xd5, 0xc9],
    ),
    guid(
        0x5405c344,
        0xd457,
        0x444e,
        [0xb4, 0xdd, 0x23, 0x66, 0xe4, 0x5a, 0xee, 0x39],
    ),
];

/// Whether `iid` names the device: its first interface or a newer level.
pub(crate) fn is_device(iid: *const Iid) -> bool {
    object::is(iid, &[IID]) || object::is(iid, &LEVEL_IIDS)
}

/// The interface version these layouts were checked against (2.4). Both
/// Minecraft (March 2022) and the title (April 2026) pass it.
pub const CHECKED_VERSION: u32 = 0x0002_0004;

/// Feature level 12_2, the highest the console's GPU has.
const HIGHEST_FEATURE_LEVEL: u32 = 0xc200;
/// The D3D error for no supported feature level.
const UNSUPPORTED: HRESULT = 0x887A_0004_u32 as i32;

#[repr(C)]
pub struct Device {
    object: Object,
    /// GPU address of a null constant buffer; none yet.
    null_constant_buffer: u64,
    /// Byte 0 non-zero: calls the title would otherwise inline come to the
    /// table. The rest is reserved.
    out_of_line: [u32; 16],
}
const _: () = assert!(size_of::<Device>() == 0x58);

/// One device per process, as on the console.
pub(crate) static DEVICE: Device = Device {
    object: Object::new(&FUNCTIONS),
    null_constant_buffer: 0,
    out_of_line: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
};

pub(crate) fn device() -> This {
    (&raw const DEVICE).cast()
}

/// Set when the title creates the device as `ID3D12Device11`: its lists and
/// queues then have the newer layouts (two more methods each).
static NEWER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[allow(dead_code)]
pub(crate) fn newer() -> bool {
    NEWER.load(std::sync::atomic::Ordering::Relaxed)
}

/// Device creation: `(adapter, parameters, iid, out)`. The parameters start
/// with the interface version.
pub extern "system" fn create(_adapter: *const c_void, parameters: *const u32, iid: *const Iid, out: *mut This) -> HRESULT {
    if parameters.is_null() || iid.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null; the title passes its parameters and an id.
    let (version, iid) = unsafe { (parameters.read(), &*iid) };
    tracing::info!(version = format_args!("{version:#x}"), "D3D12.X device (the new AMD engine, MUD_AMD_ENGINE=new)");
    if version != CHECKED_VERSION {
        tracing::warn!(version = format_args!("{version:#x}"), "device layouts were checked against {CHECKED_VERSION:#x} only");
    }
    if !is_device(iid) {
        tracing::warn!(iid = %guid_text(iid), "device created as an unknown interface");
        return E_NOINTERFACE;
    }
    if out.is_null() {
        return S_FALSE;
    }
    if *iid == LEVEL_IIDS[8] {
        NEWER.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if let Err(why) = crate::host::start() {
        crate::host::fail(&format!("no host device: {why}"));
    }
    object::answer(object::DEVICE, iid, Some(device()), out)
}

/// Feature query 2: the highest of the requested feature levels we support.
#[repr(C)]
struct FeatureLevels {
    count: u32,
    requested: *const u32,
    highest: u32,
}

/// Feature query 0, what an RDNA 2 GPU reports. The console's layout has
/// one field more than PC's (index 11).
const OPTIONS: [u32; 16] = [
    1,  // double-precision shader operations
    1,  // output-merger logic operations
    2,  // minimum precision: 16-bit
    3,  // tiled resources tier
    3,  // resource binding tier
    1,  // stencil reference from pixel shaders
    1,  // typed UAV loads of more formats
    1,  // rasterizer-ordered views
    3,  // conservative rasterization tier
    40, // GPU address bits per resource
    0,  // 64 KiB standard swizzle
    0,  // console-only field
    0,  // cross-node sharing tier
    0,  // cross-adapter row-major textures
    1,  // viewport and render target index from any stage
    2,  // resource heap tier
];

extern "system" fn check_feature_support(
    _: This,
    feature: u32,
    data: *mut c_void,
    size: u32,
) -> HRESULT {
    const OPTIONS_QUERY: u32 = 0;
    const ARCHITECTURE: u32 = 1;
    const FEATURE_LEVELS: u32 = 2;
    const FORMAT_SUPPORT: u32 = 3;
    const MULTISAMPLE: u32 = 4;
    let expected = match feature {
        OPTIONS_QUERY => size_of_val(&OPTIONS),
        ARCHITECTURE => 16,
        FEATURE_LEVELS => size_of::<FeatureLevels>(),
        FORMAT_SUPPORT => 12,
        MULTISAMPLE => 16,
        _ => {
            tracing::warn!(feature, size, "device feature query not implemented");
            return E_NOTIMPL;
        }
    };
    if data.is_null() || size as usize != expected {
        return E_INVALIDARG;
    }
    match feature {
        OPTIONS_QUERY => {
            // SAFETY: checked size and non-null.
            unsafe { data.cast::<[u32; 16]>().write_unaligned(OPTIONS) };
            S_OK
        }
        ARCHITECTURE => {
            // SAFETY: checked size and non-null.
            let a = unsafe { &mut *data.cast::<[u32; 4]>() };
            if a[0] != 0 {
                return E_INVALIDARG; // one node only
            }
            // Not tile-based; unified, cache-coherent memory.
            a[1..].copy_from_slice(&[0, 1, 1]);
            S_OK
        }
        FORMAT_SUPPORT => {
            // SAFETY: checked size and non-null.
            let q = unsafe { &mut *data.cast::<[u32; 3]>() };
            // shortcut: every use of every format; answer from the host
            // device once there is one.
            q[1] = 0x7fff_ffff;
            q[2] = 0xffff;
            S_OK
        }
        MULTISAMPLE => {
            // SAFETY: checked size and non-null.
            let q = unsafe { &mut *data.cast::<[u32; 4]>() };
            // Format, sample count, flags in; one quality level out for the
            // counts the hardware has.
            q[3] = u32::from(matches!(q[1], 1 | 2 | 4 | 8));
            S_OK
        }
        _ => feature_levels(data),
    }
}

fn feature_levels(data: *mut c_void) -> HRESULT {
    // SAFETY: the caller checked size and non-null.
    let query = unsafe { &mut *data.cast::<FeatureLevels>() };
    if query.requested.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: the title passes `count` levels.
    let requested = unsafe { std::slice::from_raw_parts(query.requested, query.count as usize) };
    match requested
        .iter()
        .copied()
        .filter(|&l| l <= HIGHEST_FEATURE_LEVEL)
        .max()
    {
        Some(level) => {
            query.highest = level;
            S_OK
        }
        None => UNSUPPORTED,
    }
}

/// Device methods 0x1c8 and 0x218: pipelines from the title's own cache of
/// precompiled ones. Not made here: `*out` is null and the call fails, and
/// the title then makes the same pipeline the ordinary way (0x1f0, 0x2b0), so
/// nothing goes undrawn. Answering S_OK without a pipeline would hand the
/// title whatever its stack held as an object.
extern "system" fn precompiled_pipeline(_: This, _desc: *const u8, _iid: *const Iid, out: *mut This) -> HRESULT {
    if !out.is_null() {
        // SAFETY: the title's out pointer.
        unsafe { out.write(std::ptr::null()) };
    }
    crate::object::E_NOTIMPL
}

extern "system" fn node_count(_: This) -> u32 {
    1
}

/// 0x128: the host device's removal reason, else S_OK. Must not be left
/// missing: E_NOTIMPL reads as a lost device.
extern "system" fn removed_reason(_: This) -> HRESULT {
    #[cfg(windows)]
    if let Some(host) = crate::host::host() {
        // SAFETY: a plain query on a live device.
        if let Err(e) = unsafe { host.device.GetDeviceRemovedReason() } {
            return e.code().0;
        }
    }
    S_OK
}

/// The device's interfaces.
extern "system" fn query_interface(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    if object::is(iid, &crate::dxgi::DEVICE_IIDS) && !object::is(iid, &[]) {
        return object::answer(object::DEVICE, iid, Some(crate::dxgi::device()), out);
    }
    object::answer(object::DEVICE, iid, is_device(iid).then_some(this), out)
}

static FUNCTIONS: Table<160> = Table({
    let mut f = object::d3d12_object(object::missing_table::<{ object::DEVICE }, 160>());
    f[0] = query_interface as *const ();
    f[7] = node_count as *const (); // 0x38
    f[8] = crate::queue::create as *const (); // 0x40
    f[13] = check_feature_support as *const (); // 0x68
    f[16] = crate::root::create as *const (); // 0x80
    f[39] = crate::misc::create_query_heap as *const (); // 0x138
    f[41] = crate::misc::create_command_signature as *const (); // 0x148
    f[57] = precompiled_pipeline as *const (); // 0x1c8
    f[67] = precompiled_pipeline as *const (); // 0x218
    f[9] = crate::list::create_allocator as *const (); // 0x48
    f[12] = crate::list::create_list as *const (); // 0x60
    f[25] = crate::resource::allocation_info as *const (); // 0xc8
    f[26] = crate::resource::custom_heap_properties as *const (); // 0xd0
    f[27] = crate::resource::create_committed as *const (); // 0xd8
    f[28] = crate::resource::create_heap as *const (); // 0xe0
    f[29] = crate::resource::create_placed as *const (); // 0xe8
    f[36] = crate::fence::create as *const (); // 0x120
    f[38] = crate::resource::copyable_footprints as *const (); // 0x130
    f[48] = crate::queue::create_x as *const (); // 0x180
    f[73] = crate::list::create_list_x as *const (); // 0x248
    f[74] = crate::resource::register_page_pool as *const (); // 0x250
    f[75] = crate::resource::unregister_page_pool as *const (); // 0x258
    f[76] = crate::resource::create_committed as *const (); // 0x260
    f[108] = crate::resource::allocation_info2 as *const (); // 0x360
    f[127] = crate::resource::create_committed3 as *const (); // 0x3f8
    f[133] = crate::resource::create_at_address as *const (); // 0x428
    f[37] = removed_reason as *const (); // 0x128
    f[69] = object::ignore as *const (); // 0x228 debug error filter
    f[78] = crate::frame::set_interval as *const (); // 0x270
    f[79] = crate::frame::schedule as *const (); // 0x278
    f[80] = crate::frame::wait as *const (); // 0x280
    f[81] = crate::frame::statistics as *const (); // 0x288
    f[10] = crate::pipeline::create_graphics as *const (); // 0x50
    f[11] = crate::pipeline::create_compute as *const (); // 0x58
    f[62] = crate::pipeline::create_compute_x as *const (); // 0x1f0
    f[86] = crate::pipeline::create_stream as *const (); // 0x2b0
    f[14] = crate::descriptor::create_heap as *const (); // 0x70
    f[15] = crate::descriptor::increment_size as *const (); // 0x78
    f[17] = crate::descriptor::create_cbv as *const (); // 0x88
    f[18] = crate::descriptor::create_srv as *const (); // 0x90
    f[19] = crate::descriptor::create_uav as *const (); // 0x98
    f[20] = crate::descriptor::create_rtv as *const (); // 0xa0
    f[21] = crate::descriptor::create_dsv as *const (); // 0xa8
    f[22] = crate::descriptor::create_sampler as *const (); // 0xb0
    f[23] = crate::descriptor::copy as *const (); // 0xb8
    f[24] = crate::descriptor::copy_simple as *const (); // 0xc0
    f[61] = crate::descriptor::create_sampler_x as *const (); // 0x1e8
    f[70] = crate::descriptor::create_placed_srv as *const (); // 0x230
    f[71] = crate::descriptor::create_placed_uav as *const (); // 0x238
    f
});

/// What `D3D12ConfigureVirtualMemoryX` takes and fills in.
#[repr(C)]
pub struct VirtualMemory {
    flags: u32,
    /// GPU page table size in 4 MiB pages.
    page_table_pages: u32,
    /// Memory kept across title processes for the frame buffer.
    preserved_bytes: u32,
    /// Out: the range graphics addresses fall in.
    lowest: u64,
    highest: u64,
}
const _: () = assert!(size_of::<VirtualMemory>() == 0x20);

/// `d3d12_xs!D3D12ConfigureVirtualMemoryX`, called before any graphics
/// allocation. The inputs size console structures we do not have; the
/// range out is all of user space, since GPU addresses are CPU addresses.
pub extern "system" fn configure_virtual_memory(config: *mut VirtualMemory) -> HRESULT {
    // SAFETY: the title passes its configuration (null is tolerated).
    let Some(config) = (unsafe { config.as_mut() }) else {
        return E_INVALIDARG;
    };
    tracing::info!(
        flags = config.flags,
        page_table_pages = config.page_table_pages,
        preserved_bytes = config.preserved_bytes,
        "graphics virtual memory"
    );
    (config.lowest, config.highest) = user_space();
    S_OK
}

fn user_space() -> (u64, u64) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
        // SAFETY: plain data, filled in by the call.
        let mut info: SYSTEM_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer.
        unsafe { GetSystemInfo(&mut info) };
        (
            info.lpMinimumApplicationAddress as u64,
            info.lpMaximumApplicationAddress as u64,
        )
    }
    #[cfg(not(windows))]
    (0x1_0000, 0x7fff_fffe_ffff)
}

