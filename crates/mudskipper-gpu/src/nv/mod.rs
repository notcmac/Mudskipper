//! NVIDIA-only behaviour. Nothing here runs on an AMD, Intel or any other
//! card: each item asks [`nvidia`] first, which is true only once the host
//! device was made on a card of PCI vendor 0x10DE, and each has a switch of
//! its own named `MUD_NV_<NAME>`.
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

/// A switch's number, `default` when unset or not a number.
pub(crate) fn number(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}
