//! Hardware ray tracing on the host card: what the device offers, asked
//! once at its creation (`crate::host`). The base of host ray tracing
//! (`plan-dxr-port.md`, phase 0), gated on the card's DXR tier
//! and never on its vendor: the game's structures built by the driver
//! need tier 1.1 (inline ray queries, the tier-1.1 vertex formats), which
//! every RDNA 2 or later AMD card and every RTX card has.
//!
//! With `MUD_RT_HOST=1` on an AMD card with tier 1.1 the title's structures
//! are built on the card through DXR (`builds`) and traced by larp's
//! replacement programs (`replace`, `contract`, `bind`); with it unset
//! nothing of that is made or reached, and the title's own builder
//! (`MUD_BVH_BUILDER`) is unchanged.

pub mod replace;
// The binding contract of the replacements (phase 2): their adapter, root
// views and census, and the view heap slots they read as null.
pub(crate) mod contract;
// The translator's ray-query lifting as a fallback for a refused
// replacement (phase 7, `MUD_RT_LIFT`).
pub(crate) mod lift;
pub(crate) mod slots;
#[cfg(test)]
mod titles;
// Structure memory on the card (phase 4, `MUD_RT_HOST=1`): `sparse`'s blocks,
// slabs and positions' pool on `pool`'s heaps.
mod pool;
pub(crate) mod sparse;
// The builds (phase 5): the title's descriptions, the passes that decode
// them, the builds' own buffers and the builds themselves.
mod inputs;
mod passes;
pub(crate) mod work;
pub mod builds;
// Which families of the title's rays it traces (`MUD_RT_PARTS`).
pub(crate) mod parts;
// For the title's patch made at load while the shadows are not traced
// (`MUD_RT_UNTRACED_SHADOWS`, 2026-12-14).
pub use parts::{host_asked, shadows_traced_asked};
// Binding the structures to the replacements and turning them on (phase 6).
pub(crate) mod bind;
// Their time on the CPU, by part (the "host built" line).
mod spent;
#[cfg(test)]
mod testing;

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE_D3D12_OPTIONS5, D3D12_FEATURE_DATA_D3D12_OPTIONS5, D3D12_RAYTRACING_TIER_1_1, ID3D12Device,
};

/// The device's `D3D12_RAYTRACING_TIER` (10 for 1.0, 11 for 1.1; 0
/// without ray tracing or before the device is made).
static TIER: AtomicU32 = AtomicU32::new(0);

/// Asks the host device its ray-tracing tier and says it (called once, at
/// the device's creation).
pub(crate) fn probe(device: &ID3D12Device) {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS5, (&raw mut options).cast(), size_of_val(&options) as u32)
    };
    let tier = if asked.is_ok() { options.RaytracingTier.0.max(0) as u32 } else { 0 };
    TIER.store(tier, Relaxed);
    tracing::info!(
        tier = format_args!("{}.{}", tier / 10, tier % 10),
        inline_queries = hardware(),
        "host ray tracing: the card's DXR tier"
    );
    replace::open(crate::indirect::amd(device));
}

/// Whether host ray tracing runs: replacements are in use (`MUD_RT_HOST=1`
/// on an AMD card with DXR tier 1.1). One flag; false with the switch unset.
pub(crate) fn host() -> bool {
    contract::on()
}

/// `MUD_RT_HEAP_1M=1` with host ray tracing on: the view heaps take the
/// layout larp's replacement shaders are compiled for, as larp-amd and
/// ReVictory give them on AMD (`descriptor::host::probe_view_limit`):
/// 1,000,000 views, the null slot 999,999, the title's slots ending at
/// 606,782 and no raw twins. Without it the heaps are 2^22 views with raw
/// twins from 2^21, which the replacements clamp to slot 999,999 (null):
/// every buffer they read through a table reads zeros. Read where the
/// heaps' size is picked, once, after the device is made (the replacements
/// are read then).
pub(crate) fn portable_heap() -> bool {
    host() && crate::switch::on("MUD_RT_HEAP_1M")
}

/// Whether the host card has DXR tier 1.1 or later.
pub fn hardware() -> bool {
    TIER.load(Relaxed) >= D3D12_RAYTRACING_TIER_1_1.0 as u32
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_tier_is_asked_of_a_device() {
        let Some(host) = crate::host::host() else { return };
        super::probe(&host.device);
        // Every card this runs on with a host device answers; 1.1 or not is the card's.
        let _ = super::hardware();
    }
}
