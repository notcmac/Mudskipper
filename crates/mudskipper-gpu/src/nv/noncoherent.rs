//! NVIDIA only: graphics memory the title does not ask to be kept coherent
//! is treated as write-combined memory is by `MUD_NV_WC_NO_BACK`
//! (`MUD_NV_NONCOHERENT_NO_BACK=1`): what shaders write in its copies on the
//! card is not copied back into title memory.
//!
//! Ported on 2026-12-05 from the Darner tree (`nvidia_support_and_lighting`,
//! `crates/darner-hle/src/modules/xmem.rs`, `noncoherent_no_back`;
//! GPL-3.0-or-later), which took it from the Scarlett tree, where it is on by
//! default; `darner play` sets it. Darner's note: graphics memory (GPU
//! read-only, or written by the GPU but not asked to be kept coherent with the
//! CPU's caches: no `PAGE_GRAPHICS_COHERENT`, 0x20000, per the GDK's
//! XMemVirtualAlloc) is memory where, on the console, the CPU cannot rely on
//! reading GPU writes without cache maintenance of its own; the memory where
//! it does is marked coherent (the 1.16 GB block). Measured there: frame
//! 42.4-43.6 -> 39.6-39.8 ms.
//!
//! Darner marks such memory write-combined; here it is kept apart
//! ([`within`]), so that this tree's count of write-combined memory
//! (`crate::watch`) stays as it was and only `MUD_NV_WC_NO_BACK`'s choice
//! (`super::wc_no_back`) reads it. The title's memory is asked for before
//! the card is known, so it is noted whenever the switch is set (only the
//! launcher's NVIDIA settings or a hand set it) and acted on only on an
//! NVIDIA card.

use std::sync::{Mutex, OnceLock};

/// Whether the switch is set (`MUD_NV_NONCOHERENT_NO_BACK=1`, or
/// `MUD_NONCOHERENT_NO_BACK=1` for any card).
fn asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| super::any_card("MUD_NONCOHERENT_NO_BACK").unwrap_or_else(|| super::switch("MUD_NV_NONCOHERENT_NO_BACK", false)))
}

/// Whether it is asked for every card (`MUD_NONCOHERENT_NO_BACK=1`; off on
/// all but NVIDIA's until then: an A/B on an AMD card first).
fn any() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| super::any_card("MUD_NONCOHERENT_NO_BACK") == Some(true))
}

/// Title memory noted: `(start, end)`.
static RANGES: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// The title asked for `[at, at + size)` with console protection `protect`
/// and XMem `flags` (`XMemVirtualAlloc`): noted when it is graphics memory
/// with GPU access and not coherent, as Darner's `noncoherent_no_back`.
pub fn title_memory(protect: u64, flags: u64, at: usize, size: usize) {
    const GRAPHICS: u64 = 0x3; // XMEM_GRAPHICS (and the 32-bit form)
    const COHERENT: u64 = 0x2_0000; // PAGE_GRAPHICS_COHERENT
    // GPU access given now (read-only, read-write or execute): a reservation
    // with none (0x801, the 32-bit heap's 0x1) is left alone; its parts are
    // noted with their own protections.
    const GPU_ACCESS: u64 = 0x1000 | 0x2000 | 0x4000 | 0x8000 | 0x1_0000;
    if !asked() || at == 0 || size == 0 || flags & GRAPHICS != GRAPHICS || protect & COHERENT != 0 || protect & GPU_ACCESS == 0 {
        return;
    }
    tracing::info!(
        at = format_args!("{at:#x}"),
        mb = size >> 20,
        protect = format_args!("{protect:#x}"),
        flags = format_args!("{flags:#x}"),
        "graphics memory not kept coherent: shader writes are not copied back (MUD_NV_NONCOHERENT_NO_BACK, from Darner)"
    );
    RANGES.lock().unwrap_or_else(|e| e.into_inner()).push((at, at + size));
}

/// Whether `[start, end)` lies in noted memory (on an NVIDIA card, or any
/// with `MUD_NONCOHERENT_NO_BACK=1`).
pub(crate) fn within(start: usize, end: usize) -> bool {
    if !asked() || !(super::nvidia() || any()) {
        return false;
    }
    RANGES.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|&(a, b)| a <= start && end <= b)
}
