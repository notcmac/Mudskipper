//! The new AMD graphics engine (the 2026-12-08 rebuild; plan in
//! `docs/amd-engine/design.md`). Chosen with `MUD_AMD_ENGINE=new`; the old
//! engine (`mudskipper-gpu`) stays the default until this one passes every
//! gate.
//!
//! The title reaches it through `d3d12_xs.dll`'s exports, bound by the game
//! side (`mudskipper-hle`'s `d3d12x` module): [`device::configure_virtual_memory`],
//! [`create_device`], the [`root`] serializers and [`device::IID`].

#[cfg(windows)]
mod copies;
mod descriptor;
#[cfg(windows)]
mod draw;
pub mod device;
mod dxgi;
mod fence;
mod frame;
pub mod host;
mod ids;
#[cfg(windows)]
mod list;
pub mod memory;
mod misc;
mod pipeline;
pub mod object;
#[cfg(windows)]
mod present;
#[cfg(windows)]
mod queue;
#[cfg(windows)]
mod record;
#[cfg(windows)]
mod resource;
pub mod root;
#[cfg(windows)]
pub mod shader_cache;
#[cfg(windows)]
mod timeline;
#[cfg(windows)]
mod translate;
pub(crate) mod watch;

use object::{HRESULT, Iid, Object};

/// Whether the new engine is asked for (`MUD_AMD_ENGINE=new`; anything else,
/// or nothing, keeps the old engine). Read once.
/// Presents shown so far (a hang watch sees them stop).
pub fn presents_shown() -> u64 {
    watch::frames::presents()
}

pub fn chosen() -> bool {
    static CHOSEN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CHOSEN.get_or_init(|| choose(std::env::var("MUD_AMD_ENGINE").ok().as_deref()))
}

fn choose(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim().eq_ignore_ascii_case("new"))
}

/// `D3D12XboxCreateDevice`: the frame log starts, then the device.
pub extern "system" fn create_device(
    adapter: *const std::ffi::c_void,
    parameters: *const u32,
    iid: *const Iid,
    out: *mut *const Object,
) -> HRESULT {
    watch::frames::start();
    device::create(adapter, parameters, iid, out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_new_chooses_the_new_engine() {
        assert!(super::choose(Some("new")));
        assert!(super::choose(Some(" NEW ")));
        for other in [None, Some(""), Some("old"), Some("0"), Some("1")] {
            assert!(!super::choose(other), "{other:?}");
        }
    }
}
