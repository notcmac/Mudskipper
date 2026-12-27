//! The generation of an AMD card, by its PCI device id rather than by what its driver offers.
//!
//! From larp-amd (iceboerg00/larp-amd, GPL-3.0-or-later) 9e3068f, by larp-amd-fix, taken
//! 2026-12-10 for the workarounds that are one generation's: the RX 6000 one
//! (`CMAC_HEAP_NONUNIFORM`) and the RX 9000 one (`CMAC_AMD_LEAVE_OUT`).
//!
//! There the RX 6000 workarounds used to follow a driver property alone: an AMD card whose
//! driver offers no byte offset views (`D3D12_OPTIONS22`) was taken for an RX 6000 card. An
//! RX 9070 XT with the March 2026 driver (Adrenalin 26.3.1, 32.0.23033.1002) offers none
//! either, so it got the RX 6000 workarounds (larp-amd issue 80). The card's device id says the
//! generation whatever the driver: the id ranges below are AMD's discrete Navi chips. An id
//! outside them (an integrated GPU, a card this table does not know) keeps the driver rule.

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

/// The generation of the discrete AMD card with PCI device id `device_id`, if the table knows it.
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

/// Whether the RX 6000 workarounds go on: by the generation where the table knows the card, else
/// (an unknown id, RDNA 1) by the driver rule, no byte offset views.
pub(crate) fn rdna2_workarounds(generation: Option<AmdGen>, byte_offset_views: bool) -> bool {
    match generation {
        Some(AmdGen::Rdna2) => true,
        Some(AmdGen::Rdna3 | AmdGen::Rdna4) => false,
        Some(AmdGen::Rdna1) | None => !byte_offset_views,
    }
}

/// Whether the card is of a known AMD family before RDNA 4 (RX 5000, 6000, 7000 by device id),
/// whose split joins default off (`cmac_shader::emit::amd_split_joins_for`): AMD's compiler crash
/// on the widened form (larp-amd issue 348) is only known on RDNA 4. An RDNA 4 card and a card
/// the table does not know (an integrated GPU, a newer family) keep them. 2026-12-23.
pub(crate) fn pre_rdna4(generation: Option<AmdGen>) -> bool {
    matches!(generation, Some(AmdGen::Rdna1 | AmdGen::Rdna2 | AmdGen::Rdna3))
}

/// [`pre_rdna4`] for an adapter's (vendor, device) ids: false for every card not AMD's (0x1002).
pub(crate) fn host_pre_rdna4(ids: Option<(u32, u32)>) -> bool {
    ids.is_some_and(|(vendor, device)| vendor == 0x1002 && pre_rdna4(generation(device)))
}

/// The next plan's risk-1 (2026-12-27): whether the card is an RDNA 3 card (RX 7000: Navi 31, 32,
/// 33, by device id), where an area-2 translator default goes on
/// (`cmac_shader::emit::amd_speed::AMD_DEFAULT_ON_RDNA3`). Every other generation, and an id the
/// table does not know, keeps stock until it is compiled clean there.
pub(crate) fn rdna3(generation: Option<AmdGen>) -> bool {
    generation == Some(AmdGen::Rdna3)
}

/// [`rdna3`] for an adapter's (vendor, device) ids: false for every card not AMD's (0x1002).
pub(crate) fn host_rdna3(ids: Option<(u32, u32)>) -> bool {
    ids.is_some_and(|(vendor, device)| vendor == 0x1002 && rdna3(generation(device)))
}

/// Whether the driver is older than those the RX 7000 and RX 9000 reports came with: such a
/// card whose driver offers no byte offset views (every driver of 2026-11 offers them on these
/// cards; the 26.3.1 of larp-amd issue 80 does not).
pub(crate) fn driver_too_old(generation: Option<AmdGen>, byte_offset_views: bool) -> bool {
    matches!(generation, Some(AmdGen::Rdna3 | AmdGen::Rdna4)) && !byte_offset_views
}

/// The user-mode driver version `IDXGIAdapter::CheckInterfaceSupport` gives, as Windows writes
/// it (32.0.32029.2010).
pub(crate) fn driver_version(umd: i64) -> String {
    let v = umd as u64;
    format!("{}.{}.{}.{}", v >> 48, (v >> 32) & 0xffff, (v >> 16) & 0xffff, v & 0xffff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_by_device_id() {
        // Cards of the reports.
        assert_eq!(generation(0x7550), Some(AmdGen::Rdna4)); // RX 9070 XT (PCI 1002:7550)
        assert_eq!(generation(0x7590), Some(AmdGen::Rdna4)); // RX 9060 XT
        assert_eq!(generation(0x744c), Some(AmdGen::Rdna3)); // RX 7900 XTX
        assert_eq!(generation(0x747e), Some(AmdGen::Rdna3)); // RX 7800 XT
        assert_eq!(generation(0x7480), Some(AmdGen::Rdna3)); // RX 7600
        assert_eq!(generation(0x73bf), Some(AmdGen::Rdna2)); // RX 6800 XT, 6900 XT
        assert_eq!(generation(0x73a5), Some(AmdGen::Rdna2)); // RX 6950 XT
        assert_eq!(generation(0x73df), Some(AmdGen::Rdna2)); // RX 6700 XT, 6750 XT
        assert_eq!(generation(0x73ff), Some(AmdGen::Rdna2)); // RX 6600 XT
        assert_eq!(generation(0x73ef), Some(AmdGen::Rdna2)); // RX 6650 XT
        assert_eq!(generation(0x743f), Some(AmdGen::Rdna2)); // RX 6500 XT
        assert_eq!(generation(0x731f), Some(AmdGen::Rdna1)); // RX 5700 XT
        // Integrated GPUs and ids the table does not know keep the driver rule.
        assert_eq!(generation(0x15bf), None); // Radeon 780M
        assert_eq!(generation(0x164e), None); // Ryzen 7000 desktop graphics
        assert_eq!(generation(0x7380), None);
        assert_eq!(generation(0x0000), None);
    }

    #[test]
    fn rdna2_workarounds_by_card_then_driver() {
        // An RX 9070 XT whose old driver offers no byte offset views keeps them off.
        assert!(!rdna2_workarounds(Some(AmdGen::Rdna4), false));
        assert!(!rdna2_workarounds(Some(AmdGen::Rdna4), true));
        assert!(!rdna2_workarounds(Some(AmdGen::Rdna3), false));
        // An RX 6000 card has them on, whatever its driver offers.
        assert!(rdna2_workarounds(Some(AmdGen::Rdna2), false));
        assert!(rdna2_workarounds(Some(AmdGen::Rdna2), true));
        // Unknown ids and RDNA 1: the driver rule, as before.
        assert!(rdna2_workarounds(None, false));
        assert!(!rdna2_workarounds(None, true));
        assert!(rdna2_workarounds(Some(AmdGen::Rdna1), false));
    }

    /// Split joins by card (2026-12-23): off on a known family before RDNA 4, on on RDNA 4 and on
    /// an AMD card the table does not know; an NVIDIA host stays off, as before; the switch wins.
    #[test]
    fn split_joins_default_by_card() {
        use cmac_shader::emit::{SplitJoinsWhy as W, amd_split_joins_for as decide};
        let by = |vendor: u32, device: u32, asked: Option<bool>| decide(asked, vendor == 0x1002, host_pre_rdna4(Some((vendor, device))));
        // RX 7900 XTX (RDNA 3), RX 6800 XT (RDNA 2), RX 5700 XT (RDNA 1): off.
        for device in [0x744c, 0x73bf, 0x731f] {
            assert_eq!(by(0x1002, device, None), (false, W::OlderFamily), "{device:#x}");
        }
        // RX 9070 XT, 9070 GRE / AI PRO R9700 (Navi 48), RX 9060 XT (Navi 44): on.
        for device in [0x7550, 0x7551, 0x7590] {
            assert_eq!(by(0x1002, device, None), (true, W::Rdna4OrUnknown), "{device:#x}");
        }
        // An AMD id the table does not know (an integrated GPU, a newer family): on.
        for device in [0x15bf, 0x7600, 0x0000] {
            assert_eq!(by(0x1002, device, None), (true, W::Rdna4OrUnknown), "{device:#x}");
        }
        // NVIDIA (an id that would read as RDNA 3 on AMD changes nothing): off, as before.
        assert!(!host_pre_rdna4(Some((0x10de, 0x744c))));
        assert!(!host_pre_rdna4(None));
        assert_eq!(by(0x10de, 0x2684, None), (false, W::NotAmd));
        assert_eq!(by(0x10de, 0x744c, None), (false, W::NotAmd));
        // The switch both ways, on either card.
        assert_eq!(by(0x1002, 0x744c, Some(true)), (true, W::Switch));
        assert_eq!(by(0x1002, 0x7550, Some(false)), (false, W::Switch));
        assert_eq!(by(0x10de, 0x2684, Some(true)), (true, W::Switch));
    }

    /// risk-1 (2026-12-27): RDNA 3 by device id alone; every other generation, unknown ids and
    /// every card not AMD's are not.
    #[test]
    fn rdna3_by_device_id_and_amd_only() {
        // RX 7900 XTX (Navi 31), RX 7800 XT (Navi 32), RX 7600 (Navi 33).
        for device in [0x744c, 0x747e, 0x7480] {
            assert!(host_rdna3(Some((0x1002, device))), "{device:#x}");
        }
        // RX 5700 XT, RX 6800 XT, RX 9070 XT, an integrated GPU, an unknown id.
        for device in [0x731f, 0x73bf, 0x7550, 0x15bf, 0x0000] {
            assert!(!host_rdna3(Some((0x1002, device))), "{device:#x}");
        }
        // NVIDIA, even with an id that would read as RDNA 3 on AMD; no adapter.
        assert!(!host_rdna3(Some((0x10de, 0x744c))));
        assert!(!host_rdna3(None));
        assert!(rdna3(Some(AmdGen::Rdna3)));
        for g in [None, Some(AmdGen::Rdna1), Some(AmdGen::Rdna2), Some(AmdGen::Rdna4)] {
            assert!(!rdna3(g), "{g:?}");
        }
    }

    #[test]
    fn old_driver_warned_on_rx7000_and_rx9000_only() {
        assert!(driver_too_old(Some(AmdGen::Rdna4), false));
        assert!(driver_too_old(Some(AmdGen::Rdna3), false));
        assert!(!driver_too_old(Some(AmdGen::Rdna4), true));
        assert!(!driver_too_old(Some(AmdGen::Rdna2), false));
        assert!(!driver_too_old(None, false));
    }

    #[test]
    fn driver_version_as_windows_writes_it() {
        let v = |a: u64, b: u64, c: u64, d: u64| (a << 48 | b << 32 | c << 16 | d) as i64;
        assert_eq!(driver_version(v(32, 0, 32029, 2010)), "32.0.32029.2010");
        assert_eq!(driver_version(v(32, 0, 23033, 1002)), "32.0.23033.1002");
        assert_eq!(driver_version(v(32, 0, 21045, 29003)), "32.0.21045.29003");
    }
}
