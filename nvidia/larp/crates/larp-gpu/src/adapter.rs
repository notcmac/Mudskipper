//! The card the host device is made on: the high-performance one, so that
//! a laptop with integrated graphics and a graphics card draws on the card
//! (DXGI's default adapter there is often the integrated one). From
//! Mudskipper (`mudskipper-shader` `emit/host.rs` `create_preferred_device`,
//! `mudskipper-gpu` `maker.rs`, GPL-3.0-or-later).
//!
//! `LARP_D3D12_ADAPTER=<index or part of a name>` picks an adapter by its
//! DXGI index or name (any case); `LARP_D3D12_ADAPTER=0` is DXGI's default,
//! as larp chose before. On a PC with one card the two are the same.

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::{D3D12CreateDevice, ID3D12Device};
use windows::Win32::Graphics::Dxgi::*;

/// A software adapter (the Basic Render Driver).
fn software(desc: &DXGI_ADAPTER_DESC1) -> bool {
    desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || (desc.VendorId == 0x1414 && desc.DeviceId == 0x8c)
}

fn name(desc: &DXGI_ADAPTER_DESC1) -> String {
    let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
    String::from_utf16_lossy(&desc.Description[..len])
}

/// Whether `requested` names the adapter at `index` called `name`: its
/// index, or part of its name in any case.
fn names(requested: &str, index: u32, name: &str) -> bool {
    match requested.parse::<u32>() {
        Ok(wanted) => wanted == index,
        Err(_) => !requested.is_empty() && name.to_lowercase().contains(&requested.to_lowercase()),
    }
}

/// The adapter to make the device on, with its name; `None`: DXGI's
/// default (no factory, or no hardware adapter that takes a device).
pub(crate) fn preferred() -> Option<(IDXGIAdapter1, String)> {
    let requested = std::env::var("LARP_D3D12_ADAPTER").unwrap_or_default();
    let requested = requested.trim();
    // SAFETY: plain factory and adapter queries.
    unsafe {
        if !requested.is_empty() {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
            let found = (0..)
                .map_while(|index| factory.EnumAdapters1(index).ok().map(|adapter| (index, adapter)))
                .filter_map(|(index, adapter)| adapter.GetDesc1().ok().map(|desc| (index, adapter, desc)))
                .find(|(index, _, desc)| !software(desc) && names(requested, *index, &name(desc)));
            if found.is_none() {
                tracing::warn!(requested, "LARP_D3D12_ADAPTER matched no hardware adapter: DXGI's default is used");
            }
            return found.map(|(_, adapter, desc)| (adapter, name(&desc)));
        }
        let factory: IDXGIFactory6 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        (0..)
            .map_while(|index| factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(index, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE).ok())
            .filter_map(|adapter| adapter.GetDesc1().ok().map(|desc| (adapter, desc)))
            .find(|(adapter, desc)| {
                !software(desc) && D3D12CreateDevice::<_, ID3D12Device>(adapter, D3D_FEATURE_LEVEL_12_0, std::ptr::null_mut()).is_ok()
            })
            .map(|(adapter, desc)| (adapter, name(&desc)))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_adapter_is_named_by_index_or_part_of_its_name() {
        assert!(super::names("1", 1, "NVIDIA GeForce RTX 4070 Laptop GPU"));
        assert!(!super::names("0", 1, "NVIDIA GeForce RTX 4070 Laptop GPU"));
        assert!(super::names("rtx", 1, "NVIDIA GeForce RTX 4070 Laptop GPU"));
        assert!(!super::names("radeon", 0, "Intel(R) UHD Graphics"));
    }
}
