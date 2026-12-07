//! NVIDIA-only behaviour. Nothing here runs on an AMD, Intel or any other
//! card unless asked: each item asks [`nvidia`] first, which is true only
//! once the host device was made on a card of PCI vendor 0x10DE, and each has
//! a switch of its own named `MUD_NV_<NAME>`. Three savings that do not
//! depend on the card (`wc_no_back`, `lazy_compare`, `noncoherent`) also
//! take a name without `NV_` that turns them on or off on any card
//! ([`any_card`]; 2026-12-06, plan-hardware-unlocks step 2.11-2.12), off on
//! every other card until it is set.
//!
//! Round 2 of the NVIDIA port (2026-12-05). The AMD path is the AMD build's
//! (`current_mud_amd_build`) and is not changed by anything in this module.

use std::sync::atomic::{AtomicU32, Ordering};

pub(crate) mod darner_light;
pub(crate) mod dlssg;
pub(crate) mod fg_camera;
pub(crate) mod lazy_compare;
pub(crate) mod leave_out;
pub(crate) mod ngx;
pub(crate) mod noncoherent;
pub(crate) mod shadow_lift;
pub(crate) mod static_samplers;
pub(crate) mod wc_no_back;

/// The PCI vendor of the card the host device was made on (0 before then).
static VENDOR: AtomicU32 = AtomicU32::new(0);

/// The host device was made on a card of `vendor` (called once, from the
/// device's creation).
pub(crate) fn card_is(vendor: u32) {
    VENDOR.store(vendor, Ordering::Relaxed);
}

/// Whether the host device is on an NVIDIA card.
pub(crate) fn nvidia() -> bool {
    VENDOR.load(Ordering::Relaxed) == crate::maker::NVIDIA_VENDOR
}

/// Whether the host device is on an AMD card (added 2026-12-06 for
/// `MUD_AMD_GLASS_PREPASS_SKIP`, `pipeline::make`; the vendor is the one
/// [`card_is`] was told).
pub(crate) fn amd() -> bool {
    VENDOR.load(Ordering::Relaxed) == 0x1002
}

/// Whether switch `name` is on: on an NVIDIA card it is on unless set to
/// `0` or `off` when `default` is true, and on only when set to `1` or `on`
/// otherwise. Read each time; callers keep the answer.
pub(crate) fn switch(name: &str, default: bool) -> bool {
    match std::env::var(name) {
        Ok(v) => match v.trim() {
            "0" | "off" | "false" => false,
            "1" | "on" | "true" => true,
            _ => default,
        },
        Err(_) => default,
    }
}

/// A switch for every card (`name`, without `NV_`): `Some` of what it says
/// where it is set, which then wins over the `MUD_NV_` one on an NVIDIA card
/// too; `None` where it is not.
pub(crate) fn any_card(name: &str) -> Option<bool> {
    std::env::var_os(name).map(|_| switch(name, false))
}

/// A switch's number, `default` when unset or not a number.
pub(crate) fn number(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}
