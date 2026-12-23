//! Buffer shader resource views by byte offset.
//!
//! `ID3D12Device::CreateShaderResourceView` places a buffer view by element
//! and, on Microsoft's runtime, takes none that ends past the buffer's
//! first 4 GiB: it removes the device (DXGI_ERROR_INVALID_CALL), with or
//! without the debug layer, for raw, typed and structured views alike
//! (measured on D3D12Core 10.0.26100.9278 and on the Agility SDK's
//! 1.620.2; a raw view ending at byte
//! 0xFFFFFFC0 is taken, one ending at 0xFFFFFFF0 is not; unordered access
//! views are not held to it; vkd3d-proton takes any). A view inside a
//! host copy longer than 4 GiB needs a byte offset; the buffers of pieces
//! (`crate::pieces`) are far shorter.
//!
//! `ID3D12Device15::TryCreateShaderResourceView` with
//! `D3D12_SRV_DIMENSION_BUFFER_BYTE_OFFSET` places the view by a 64-bit
//! byte offset and size (Microsoft's `D3D12RevisedCreateViews.md`), is
//! taken anywhere in the buffer, and answers a view it refuses with an
//! error in place of the removal. It needs the Agility SDK's runtime
//! (`apps/cmac` names it to the loader) and a driver that reports
//! `D3D12_OPTIONS22.CreateByteOffsetViewsSupported`. Where the device has
//! it every buffer view is made that way; where it has not (vkd3d-proton),
//! by element as before.
//!
//! `CMAC_BYTE_VIEWS=0` makes every buffer view by element, as on a device
//! without them, so a device removal that goes with this path can be told
//! from one that does not (a view ending past 4 GiB is then made null, as on
//! any device without byte offset views, unless `CMAC_BIG_VIEW_NULL=0`; see
//! [`srv`]; 2026-12-11).

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// `ID3D12Device15`.
const DEVICE15: GUID = GUID::from_u128(0x76cff76f_1e9b_4450_8cdc_34f1af788e5b);
/// `D3D12_FEATURE_D3D12_OPTIONS22`.
const OPTIONS22: D3D12_FEATURE = D3D12_FEATURE(65);
/// `D3D12_SRV_DIMENSION_BUFFER_BYTE_OFFSET`.
const BYTE_OFFSET: D3D12_SRV_DIMENSION = D3D12_SRV_DIMENSION(12);
/// The last byte end a buffer view by element may have on Microsoft's runtime (the module
/// notes: 0xFFFFFFC0 is taken, 0xFFFFFFF0 removes the device). 2026-12-11, from MiniXS
/// (Androtim/MiniXS, GPL-3.0-or-later) 3112463 (#446, Androtim), itself from larp-amd
/// (iceboerg00/larp-amd, GPL-3.0-or-later) 05e4140; upstream's AMD release has the same
/// (larpcity/larp 59e84336).
const LIMIT: u64 = 0xFFFF_FFC0;

/// Where a buffer view by element of `num_elements` from `first_element`, `element` bytes each,
/// ends, when that is past [`LIMIT`]; `None` inside it or for an element of no size.
/// 2026-12-11, MiniXS 3112463's `element_view_end`.
fn element_view_end(first_element: u64, num_elements: u32, element: u64) -> Option<u64> {
    if element == 0 {
        return None;
    }
    let end = first_element.saturating_add(u64::from(num_elements)).saturating_mul(element);
    (end > LIMIT).then_some(end)
}

/// `desc` as a null view may be made of it: the same format, stride and flags, one element from
/// the first (a range the runtime takes with no resource). 2026-12-11, MiniXS 3112463's
/// `safe_null_buffer_desc`.
fn safe_null_buffer_desc(desc: &D3D12_SHADER_RESOURCE_VIEW_DESC) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    // SAFETY: the caller's view is a buffer's.
    let view = unsafe { desc.Anonymous.Buffer };
    let mut safe = *desc;
    safe.Anonymous = D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
        Buffer: D3D12_BUFFER_SRV {
            FirstElement: 0,
            NumElements: 1,
            StructureByteStride: view.StructureByteStride,
            Flags: view.Flags,
        },
    };
    safe
}

/// Whether a view by element that ends past [`LIMIT`] is made null (`CMAC_BIG_VIEW_NULL`, on
/// unless `0`/`off`/`false`/`no`; every card, as MiniXS and upstream's AMD release have it).
/// 2026-12-11.
fn big_view_null() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("CMAC_BIG_VIEW_NULL")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
    })
}

/// `D3D12_SHADER_RESOURCE_VIEW_DESC` with its `D3D12_BUFFER_SRV_BYTE_OFFSET`.
#[repr(C)]
struct Desc {
    format: DXGI_FORMAT,
    dimension: D3D12_SRV_DIMENSION,
    mapping: u32,
    offset: u64,
    size: u64,
    stride: u32,
    flags: D3D12_BUFFER_SRV_FLAGS,
}
const _: () = assert!(size_of::<Desc>() == size_of::<D3D12_SHADER_RESOURCE_VIEW_DESC>());

type TryCreate =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *const Desc, D3D12_CPU_DESCRIPTOR_HANDLE) -> HRESULT;

/// The device as `ID3D12Device15`, with its `TryCreateShaderResourceView`.
struct ByOffset {
    device: IUnknown,
    create: TryCreate,
}
// SAFETY: a D3D12 device is free-threaded.
unsafe impl Send for ByOffset {}
// SAFETY: as above.
unsafe impl Sync for ByOffset {}

/// Asked of the host device once, and said.
fn by_offset(device: &ID3D12Device) -> Option<&'static ByOffset> {
    static BY_OFFSET: OnceLock<Option<ByOffset>> = OnceLock::new();
    BY_OFFSET
        .get_or_init(|| {
            if std::env::var("CMAC_BYTE_VIEWS").is_ok_and(|v| matches!(v.trim(), "0" | "off")) {
                tracing::info!(
                    "buffer views by byte offset: off (CMAC_BYTE_VIEWS=0), every buffer view is made by element"
                );
                return None;
            }
            // `D3D12_FEATURE_DATA_D3D12_OPTIONS22`: BOOL ShaderExecutionReorderingActuallyReorders,
            // BOOL CreateByteOffsetViewsSupported, UINT Max1DDispatchSize, UINT Max1DDispatchMeshSize.
            let mut options = [0i32; 4];
            // SAFETY: writes `options` of the given size.
            let asked =
                unsafe { device.CheckFeatureSupport(OPTIONS22, options.as_mut_ptr().cast(), size_of_val(&options) as u32) };
            let supported = asked.is_ok() && options[1] != 0;
            let mut raw: *mut c_void = std::ptr::null_mut();
            // SAFETY: a live device; `raw` takes a reference of its own.
            let device15 = unsafe { device.query(&DEVICE15, &mut raw) }
                .ok()
                .ok()
                .filter(|()| !raw.is_null())
                // SAFETY: the reference `query` gave.
                .map(|()| unsafe { IUnknown::from_raw(raw) });
            tracing::info!(
                device15 = device15.is_some(),
                asked = ?asked.as_ref().err(),
                supported,
                "buffer views by byte offset (ID3D12Device15, D3D12_OPTIONS22): without them a view ending past a \
                 buffer's first 4 GiB is refused by Microsoft's runtime, which removes the device"
            );
            let device = device15.filter(|_| supported)?;
            // `ID3D12Device15` adds RegisterTrimNotificationCallback,
            // UnregisterTrimNotificationCallback and then
            // TryCreateShaderResourceView to `ID3D12Device14`'s methods.
            let index = size_of::<ID3D12Device14_Vtbl>() / size_of::<usize>() + 2;
            // SAFETY: a COM object's first word is its table of methods,
            // which for this interface has more than `index` entries.
            let create = unsafe { *(*device.as_raw().cast::<*const TryCreate>()).add(index) };
            Some(ByOffset { device, create })
        })
        .as_ref()
}

/// The buffer view `desc` (dimension BUFFER) of `buffer` into the slot `at`:
/// by byte offset where the device has it, else by element. `element` is the
/// bytes of one of its elements (4 for a raw view, the stride of a
/// structured one, the format's size of a typed one). A view the runtime
/// refuses by byte offset is made a null view of the same kind, said once:
/// the slot reads zeros, never what it showed before ([`or_null`]). Whether the
/// slot shows the view that was asked for (vodka v0.9.0 446fc38, 2026-12-22).
pub(crate) fn srv(
    device: &ID3D12Device,
    buffer: &ID3D12Resource,
    desc: &D3D12_SHADER_RESOURCE_VIEW_DESC,
    element: u64,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
) -> bool {
    let Some(by_offset) = by_offset(device).filter(|_| element > 0) else {
        // By element (a device without byte offset views, AMD RDNA 2 among them, or
        // `CMAC_BYTE_VIEWS=0`): a view that ends past the buffer's first 4 GiB is one
        // Microsoft's runtime does not take (the module notes); it removed the device or left a
        // view that faulted. It is made a null view instead, said once (`CMAC_BIG_VIEW_NULL`).
        // Not under Wine, where vkd3d-proton takes such a view, as upstream's AMD release
        // (59e84336) has it. 2026-12-11, from MiniXS (Androtim/MiniXS, GPL-3.0-or-later)
        // 3112463 (#446, Androtim), after larp-amd (iceboerg00/larp-amd) 05e4140.
        // SAFETY: the caller's view is a buffer's.
        let view = unsafe { desc.Anonymous.Buffer };
        if let Some(end) = element_view_end(view.FirstElement, view.NumElements, element)
            && big_view_null()
            && !crate::host::on_wine()
        {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(
                    end = format_args!("{end:#x}"),
                    first = view.FirstElement,
                    count = view.NumElements,
                    element,
                    "buffer view by element ending past 4 GiB (no byte offset views on this device): made null (said once)"
                );
            });
            let safe = safe_null_buffer_desc(desc);
            // SAFETY: a null view of the same kind into a slot of a heap of ours.
            unsafe { device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&safe), at) };
            crate::shows::wrote(at, None, "as a null buffer view");
            return false;
        }
        // SAFETY: a live buffer and a slot of a heap of ours.
        unsafe { device.CreateShaderResourceView(buffer, Some(desc), at) };
        crate::shows::wrote(at, Some(buffer), "as a buffer view");
        return true;
    };
    // SAFETY: the caller's view is a buffer's.
    let view = unsafe { desc.Anonymous.Buffer };
    let by_bytes = Desc {
        format: desc.Format,
        dimension: BYTE_OFFSET,
        mapping: desc.Shader4ComponentMapping,
        offset: view.FirstElement * element,
        size: u64::from(view.NumElements) * element,
        stride: view.StructureByteStride,
        flags: view.Flags,
    };
    // SAFETY: the device's own method, a live buffer, a slot of a heap of ours.
    let made = unsafe { (by_offset.create)(by_offset.device.as_raw(), buffer.as_raw(), &by_bytes, at) };
    let taken = or_null(made, || {
        let safe = safe_null_buffer_desc(desc);
        // SAFETY: a null view of the same kind into a slot of a heap of ours.
        unsafe { device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&safe), at) };
        crate::shows::wrote(at, None, "as a null buffer view");
    });
    if taken {
        crate::shows::wrote(at, Some(buffer), "as a buffer view");
    }
    if made.is_err() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = %windows::core::Error::from(made),
                format = desc.Format.0,
                offset = format_args!("{:#x}", by_bytes.offset),
                size = format_args!("{:#x}", by_bytes.size),
                stride = by_bytes.stride,
                flags = by_bytes.flags.0,
                "buffer view by byte offset: refused, its slot is made a null view (said once)"
            );
        });
    }
    taken
}

/// What the runtime answered for a view by byte offset: whether it made it.
/// A view it refused leaves its slot showing what the slot showed before,
/// which a slot used again took from another buffer: `null` writes a null
/// view there instead, so the slot reads zeros, as the console answers a view
/// of no bytes. Every caller is covered here: a single slot
/// (`HostHeap::raw_at`) and a staged one, whose old content would also go
/// into its CPU copy and stay as long as the view is kept. 2026-12-22, the
/// fault of vodka (skuza-oss/vodka, GPL-3.0-or-later) 529f808, 6ac9aaa,
/// 36c8b25 and 3edc3b2, which hand the answer to the callers and keep the
/// slot out of their caches; here the slot is made null where it is refused.
fn or_null(made: HRESULT, null: impl FnOnce()) -> bool {
    if made.is_err() {
        null();
    }
    made.is_ok()
}

/// MiniXS 3112463's tests (2026-12-11; Androtim/MiniXS, GPL-3.0-or-later).
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_view_end_guards_4gib_limit() {
        assert_eq!(element_view_end(0, 1, 0), None);
        assert_eq!(element_view_end(0, 0x3FFF_FFF0, 4), None);
        assert_eq!(element_view_end(0, 0x3FFF_FFF1, 4), Some(0xFFFF_FFC4));
        assert_eq!(element_view_end(0x1_0000_0000, 1, 4), Some(0x4_0000_0004));
        assert_eq!(element_view_end(u64::MAX, 10, 16), Some(u64::MAX));
    }

    #[test]
    fn safe_null_buffer_desc_resets_range_and_preserves_kind() {
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT(41),
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV {
                    FirstElement: 0x1_0000_0000,
                    NumElements: 4096,
                    StructureByteStride: 16,
                    Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                },
            },
        };
        let safe = safe_null_buffer_desc(&desc);
        assert_eq!(safe.Format, desc.Format);
        assert_eq!(safe.ViewDimension, desc.ViewDimension);
        assert_eq!(safe.Shader4ComponentMapping, desc.Shader4ComponentMapping);
        // SAFETY: the buffer variant, set above.
        let buf = unsafe { safe.Anonymous.Buffer };
        assert_eq!(buf.FirstElement, 0);
        assert_eq!(buf.NumElements, 1);
        assert_eq!(buf.StructureByteStride, 16);
        assert_eq!(buf.Flags, D3D12_BUFFER_SRV_FLAG_RAW);
    }

    /// 2026-12-22: a view the runtime refused never leaves its slot as it
    /// was (another buffer's view); one it made is left alone.
    #[test]
    fn a_refused_view_is_made_null_and_a_made_one_is_left() {
        let mut nulls = 0;
        assert!(or_null(HRESULT(0), || nulls += 1));
        assert_eq!(nulls, 0);
        // E_INVALIDARG, as the runtime answers a view it does not take.
        assert!(!or_null(HRESULT(0x8007_0057_u32 as i32), || nulls += 1));
        assert_eq!(nulls, 1);
    }
}
