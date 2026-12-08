//! What the translator is told of the host before its first translation
//! (spec: `spec-binding.md` 2.4, 8). A shader keeps the settings it was
//! translated with, and they are part of the shader cache's key, so they
//! are fixed once, here, before any shader is translated.

use std::sync::Once;

use windows::Win32::Graphics::Direct3D12::*;

/// Title view slots 1:1, then dynamic slots, then nulls up to the null
/// slot, the last of the first 2^21; raw twins from 2^21 (a raw load
/// through a view that is not raw has no end on AMD and loses the device).
pub(crate) const RAW_TWINS: u32 = 1 << 21;

/// The host view heap's null slot, once settled.
static NULL_SLOT: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
/// Whether the host heap has raw twins.
static TWINS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// The null slot every clamped view index reads.
pub(crate) fn null_slot() -> u32 {
    settle();
    NULL_SLOT.get().copied().unwrap_or(999_999)
}

/// Whether the view heap has raw twins at `RAW_TWINS + i`.
pub(crate) fn twins() -> bool {
    settle();
    TWINS.get().copied().unwrap_or(false)
}

/// Tells the translator about the host, once: wave lanes, AMD RDNA (its
/// float lowering), RDNA 2's lack of byte-offset views (its heap-index
/// guard), and the view heap's size and null slot.
pub(crate) fn settle() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let Some(host) = crate::host::host() else {
            tracing::error!("a shader was to be translated before the host device was made");
            return;
        };
        let device = &host.device;
        let mut o1 = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
        // SAFETY: plain capability queries on a live device.
        unsafe {
            if device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS1, (&raw mut o1).cast(), size_of_val(&o1) as u32).is_ok() {
                mudskipper_shader::emit::set_host_max_wave(o1.WaveLaneCountMax);
            }
        }
        let amd = host.vendor == 0x1002;
        mudskipper_shader::emit::set_host_rdna(amd && o1.WaveLaneCountMin == 32 && o1.WaveLaneCountMax == 64);
        // RDNA 2 under Windows, by what its driver lacks: byte-offset views
        // (OPTIONS22's second field). Its driver can make a wrong address
        // from a heap index loaded per lane in a pixel program.
        let no_byte_views = amd && {
            let mut options = [0i32; 4];
            // SAFETY: as above; the struct is four 32-bit fields.
            unsafe { device.CheckFeatureSupport(D3D12_FEATURE(65), options.as_mut_ptr().cast(), size_of_val(&options) as u32) }.is_err()
                || options[1] == 0
        };
        mudskipper_shader::emit::set_host_no_byte_views(no_byte_views);
        let fits = |count: u32| {
            // SAFETY: plain heap creation; the heap is released at once.
            let made: windows::core::Result<ID3D12DescriptorHeap> = unsafe {
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: count,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
            };
            made.is_ok()
        };
        let twins = fits(2 * RAW_TWINS);
        if twins {
            mudskipper_shader::emit::set_raw_views(RAW_TWINS);
        }
        let views = if twins || fits(RAW_TWINS) { RAW_TWINS } else { 1_000_000 };
        mudskipper_shader::emit::set_view_heap_limit(views - 1);
        let _ = NULL_SLOT.set(views - 1);
        let _ = TWINS.set(twins);
        tracing::info!(
            waves = format_args!("{}-{}", o1.WaveLaneCountMin, o1.WaveLaneCountMax),
            amd,
            rdna2_guard = no_byte_views,
            views,
            raw_twins = twins,
            "the translator is told of the host; view indices clamp to slot {}",
            views - 1
        );
    });
}
