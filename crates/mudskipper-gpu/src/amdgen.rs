//! An AMD card's generation by its PCI device id, not by what its driver
//! offers, and the RX 9000 mesh program left out by default.
//!
//! Ported on 2026-12-07 from larp-amd (`iceboerg00/larp-amd`, GPL-3.0-or-later):
//! `crates/larp-gpu/src/amdgen.rs` (commit 9e3068f, larp-amd #80) and
//! `LARP_AMD_LEAVE_OUT` of `pipeline/make.rs` (commit a8ec6b5, larp-amd #65,
//! #68).
//!
//! Generation (`MUD_AMD_GEN_BY_ID`, on; `0`: the driver rule alone). The
//! RX 6000 workarounds (`MUD_HEAP_FIRST_LANE`, `MUD_HEAP_NONUNIFORM`) used to
//! follow one driver property: an AMD card whose driver offers no byte offset
//! views (`D3D12_OPTIONS22`) was taken for an RX 6000 card. An RX 9070 XT
//! with the March 2026 driver (Adrenalin 26.3.1) offers none either and got
//! them. The device id names the generation whatever the driver: an RX 6000
//! card has them on, an RX 7000 or RX 9000 card off; an id the table does not
//! know (integrated graphics) and RDNA 1 keep the driver rule.
//!
//! Leave-out (`MUD_AMD_LEAVE_OUT`). Every GPU crash record with breadcrumbs
//! from an RX 9000 card stopped at the `DispatchMesh` of
//! [`AMD_MESH_RX9000`] (larp-amd #65, the gun shop; wizardslop #10) or of
//! [`AMD_MESH_ASKED`] (#68). On an RX 9000 card, known by its device id, the
//! first is left out by default: its draws are skipped, as `MUD_NV_LEAVE_OUT`
//! does on NVIDIA. Nothing changes on an RX 7000 card such as the RX 7900 XTX.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::pipeline::host::HostPipeline;

/// An AMD card generation the device id names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AmdGen {
    /// RX 5000 (Navi 10, 12, 14).
    Rdna1,
    /// RX 6000 (Navi 21, 22, 23, 24).
    Rdna2,
    /// RX 7000 (Navi 31, 32, 33).
    Rdna3,
    /// RX 9000 (Navi 48, 44).
    Rdna4,
}

impl AmdGen {
    /// The name for the log.
    pub(crate) fn name(self) -> &'static str {
        match self {
            AmdGen::Rdna1 => "RDNA 1 (RX 5000)",
            AmdGen::Rdna2 => "RDNA 2 (RX 6000)",
            AmdGen::Rdna3 => "RDNA 3 (RX 7000)",
            AmdGen::Rdna4 => "RDNA 4 (RX 9000)",
        }
    }
}

/// The generation of the discrete AMD card with PCI device id `device_id`,
/// if the table knows it.
pub(crate) fn generation(device_id: u32) -> Option<AmdGen> {
    match device_id {
        // Navi 10 (0x731f: RX 5700 XT), Navi 14 (0x7340s: RX 5500), Navi 12 (0x7360).
        0x7310..=0x737f => Some(AmdGen::Rdna1),
        // Navi 21 (0x73bf: RX 6800, 6800 XT, 6900 XT; 0x73a5: RX 6950 XT), Navi 22 (0x73df:
        // RX 6700 XT, 6750 XT), Navi 23 (0x73ff, 0x73ef: RX 6600, 6600 XT, 6650 XT), Navi 24
        // (0x743f: RX 6400, 6500 XT).
        0x73a0..=0x73ff | 0x7420..=0x743f => Some(AmdGen::Rdna2),
        // Navi 31 (0x744c: RX 7900 XTX, XT, GRE), Navi 32 (0x747e: RX 7700 XT, 7800 XT),
        // Navi 33 (0x7480: RX 7600, 7600 XT).
        0x7440..=0x749f => Some(AmdGen::Rdna3),
        // Navi 48 (0x7550: RX 9070, 9070 XT), Navi 44 (0x7590: RX 9060 XT).
        0x7500..=0x75ff => Some(AmdGen::Rdna4),
        _ => None,
    }
}

/// Whether the device id decides the generation (`MUD_AMD_GEN_BY_ID`, on
/// unless `0`).
fn by_id() -> bool {
    std::env::var_os("MUD_AMD_GEN_BY_ID").is_none_or(|v| v != "0")
}

/// Whether the RX 6000 workarounds go on: by the generation where the table
/// knows the card (and `by_id`), else by the driver rule, no byte offset
/// views.
pub(crate) fn rdna2_workarounds(generation: Option<AmdGen>, byte_offset_views: bool, by_id: bool) -> bool {
    match generation.filter(|_| by_id) {
        Some(AmdGen::Rdna2) => true,
        Some(AmdGen::Rdna3 | AmdGen::Rdna4) => false,
        Some(AmdGen::Rdna1) | None => !byte_offset_views,
    }
}

/// [`rdna2_workarounds`] for this run's switch.
pub(crate) fn rdna2_on_host(generation: Option<AmdGen>, byte_offset_views: bool) -> bool {
    rdna2_workarounds(generation, byte_offset_views, by_id())
}

/// The host card's PCI device id, once the host device is made on an AMD
/// card ([`set_host`]); 0 otherwise.
static HOST_DEVICE: AtomicU32 = AtomicU32::new(0);

/// Notes the AMD card the host device was made on.
pub(crate) fn set_host(device_id: u32) {
    HOST_DEVICE.store(device_id, Relaxed);
}

/// The PCI vendor and device id of `device`'s adapter.
pub(crate) fn adapter_ids(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) -> Option<(u32, u32)> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4};
    // SAFETY: plain queries.
    unsafe {
        CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter1>(device.GetAdapterLuid()))
            .and_then(|a| a.GetDesc1())
            .ok()
            .map(|d| (d.VendorId, d.DeviceId))
    }
}

/// Mesh program at whose `DispatchMesh` AMD's RX 9000 driver loses the
/// device (page fault, 0x887A0006; larp-amd #65 on an RX 9060 XT at the gun
/// shop, wizardslop #10). Left out by default on an RX 9000 card.
const AMD_MESH_RX9000: &str = "06a8af4c912176a2";

/// The other mesh program such records stopped at (larp-amd #68 on an
/// RX 9070 XT). Fewer reports: left out only when `MUD_AMD_LEAVE_OUT` names it.
const AMD_MESH_ASKED: &str = "4cc64e0e379e2541";

/// The programs `MUD_AMD_LEAVE_OUT` leaves out on an AMD card: unset or
/// `default`, [`AMD_MESH_RX9000`] on an RX 9000 card and none on others;
/// `off` (or `0`, `none`), none; else a list of `default`, `on` (or `1`: that
/// program on any AMD card) and 16-digit hashes, as
/// `default,4cc64e0e379e2541`. A list without `default` replaces it.
fn leave_out_list(value: Option<&str>, rx9000: bool) -> Vec<String> {
    let value = value.map(str::trim).filter(|v| !v.is_empty()).unwrap_or("default");
    if matches!(value.to_ascii_lowercase().as_str(), "off" | "0" | "none") {
        return Vec::new();
    }
    let mut list = Vec::new();
    for token in value.split(',').map(|t| t.trim().to_ascii_lowercase()) {
        let add = match token.as_str() {
            "default" if rx9000 => AMD_MESH_RX9000.to_owned(),
            "default" => continue,
            "on" | "1" => AMD_MESH_RX9000.to_owned(),
            h if h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()) => token,
            _ => continue,
        };
        if !list.contains(&add) {
            list.push(add);
        }
    }
    list
}

/// [`leave_out_list`] for this host: none on a card that is not AMD's. Read
/// at the first draw, after the host device is made.
fn leave_out() -> &'static [String] {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    HASHES.get_or_init(|| {
        if !crate::nv::amd() {
            return Vec::new();
        }
        let rx9000 = generation(HOST_DEVICE.load(Relaxed)) == Some(AmdGen::Rdna4);
        let list = leave_out_list(std::env::var("MUD_AMD_LEAVE_OUT").ok().as_deref(), rx9000);
        if !list.is_empty() {
            let why: Vec<String> = list
                .iter()
                .map(|h| match h.as_str() {
                    AMD_MESH_RX9000 => format!("{h} (AMD RX 9000: the driver loses the device at its mesh dispatch)"),
                    AMD_MESH_ASKED => format!("{h} (named: mesh program of a second RX 9000 crash record)"),
                    _ => format!("{h} (named)"),
                })
                .collect();
            tracing::info!("the title's programs of these shaders are left out (MUD_AMD_LEAVE_OUT=off draws them): {}", why.join("; "));
        }
        list
    })
}

/// Whether `p`'s draws or dispatches are left out on this AMD card: one of
/// its shaders is in [`leave_out`].
pub(crate) fn left_out(p: &HostPipeline) -> bool {
    let hashes = leave_out();
    !hashes.is_empty() && p.stages.iter().any(|s| hashes.iter().any(|h| s.shader.hash.eq_ignore_ascii_case(h)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_by_device_id() {
        assert_eq!(generation(0x7550), Some(AmdGen::Rdna4)); // RX 9070 XT
        assert_eq!(generation(0x7590), Some(AmdGen::Rdna4)); // RX 9060 XT
        assert_eq!(generation(0x744c), Some(AmdGen::Rdna3)); // RX 7900 XTX
        assert_eq!(generation(0x747e), Some(AmdGen::Rdna3)); // RX 7800 XT
        assert_eq!(generation(0x7480), Some(AmdGen::Rdna3)); // RX 7600
        assert_eq!(generation(0x73bf), Some(AmdGen::Rdna2)); // RX 6800 XT, 6900 XT
        assert_eq!(generation(0x73a5), Some(AmdGen::Rdna2)); // RX 6950 XT
        assert_eq!(generation(0x73df), Some(AmdGen::Rdna2)); // RX 6700 XT, 6750 XT
        assert_eq!(generation(0x73ef), Some(AmdGen::Rdna2)); // RX 6650 XT
        assert_eq!(generation(0x743f), Some(AmdGen::Rdna2)); // RX 6500 XT
        assert_eq!(generation(0x731f), Some(AmdGen::Rdna1)); // RX 5700 XT
        assert_eq!(generation(0x15bf), None); // Radeon 780M
        assert_eq!(generation(0x164e), None); // Ryzen 7000 desktop graphics
        assert_eq!(generation(0x0000), None);
    }

    #[test]
    fn rdna2_workarounds_by_card_then_driver() {
        // An RX 9070 XT whose old driver offers no byte offset views keeps them off.
        assert!(!rdna2_workarounds(Some(AmdGen::Rdna4), false, true));
        assert!(!rdna2_workarounds(Some(AmdGen::Rdna3), false, true));
        // An RX 6000 card has them on, whatever its driver offers.
        assert!(rdna2_workarounds(Some(AmdGen::Rdna2), true, true));
        // Unknown ids and RDNA 1: the driver rule.
        assert!(rdna2_workarounds(None, false, true));
        assert!(!rdna2_workarounds(None, true, true));
        assert!(rdna2_workarounds(Some(AmdGen::Rdna1), false, true));
        // MUD_AMD_GEN_BY_ID=0: the driver rule alone, as before.
        assert!(rdna2_workarounds(Some(AmdGen::Rdna4), false, false));
        assert!(!rdna2_workarounds(Some(AmdGen::Rdna2), true, false));
    }

    #[test]
    fn leave_out_defaults_and_switch() {
        let rx9000 = |v: Option<&str>| leave_out_list(v, true);
        let other = |v: Option<&str>| leave_out_list(v, false);
        assert_eq!(rx9000(None), [AMD_MESH_RX9000]);
        assert_eq!(rx9000(Some(" default ")), [AMD_MESH_RX9000]);
        assert!(other(None).is_empty());
        for off in ["off", "0", "NONE"] {
            assert!(rx9000(Some(off)).is_empty(), "{off}");
        }
        assert_eq!(other(Some("on")), [AMD_MESH_RX9000]);
        assert_eq!(rx9000(Some("default,4CC64E0E379E2541")), [AMD_MESH_RX9000, AMD_MESH_ASKED]);
        // A list without `default` replaces it.
        assert_eq!(rx9000(Some("4cc64e0e379e2541")), [AMD_MESH_ASKED]);
        assert!(rx9000(Some("junk")).is_empty());
    }
}
