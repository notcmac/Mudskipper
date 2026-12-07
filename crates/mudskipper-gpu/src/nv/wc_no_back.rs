//! NVIDIA only: what shaders write into a copy in the card's memory of
//! write-combined title memory stays on the card. It is not snapshotted,
//! compared, fetched and merged back into title memory (`MUD_NV_WC_NO_BACK`).
//!
//! Ported from the Darner tree (`nvidia_support_and_lighting`,
//! `crates/darner-gpu/src/shadow.rs`: `wc_no_back`, `wc_no_back_min`, and
//! the write-combined branch of `Shadow::gpu_writes`), GPL-3.0-or-later,
//! 2026-12-05. Darner's notes, kept here because they are the reasons:
//!
//! - Of what a gameplay frame compared, about 360 of 730 MB a frame lay in
//!   the title's write-combined memory (protection 0x2404), and 36 MB a frame
//!   of it came back. Write-combined memory is what the CPU writes and the
//!   GPU reads; read back it is uncached on the console too, and results the
//!   CPU reads go to cacheable memory.
//! - Copying write-combined memory back is what made skinned clothes and skin
//!   stretch and explode, with or without RT (the same fault with it off,
//!   clean with it on; RTX 5070 Ti).
//! - With every copy left on the card, cutscenes went near black: small
//!   results the title reads back (exposure, in copies of 64-256 bytes) came
//!   back stale. So only copies of at least `MUD_NV_WC_NO_BACK_MIN_KB` (1024,
//!   the value of the Darner-derived engine's 02:32 run on this PC; or
//!   `MUD_NV_WC_NO_BACK_MIN_BYTES`) are left.
//!
//! What it risks: the title's CPU reading what shaders wrote there reads
//! older bytes; a 4 KiB page the CPU writes goes up whole from title memory
//! and takes back what shaders wrote in it since. A copy left so is not in
//! the list's written copies (`HostList::wrote_any_copy`), which only
//! `MUD_BATCH_PAST_WAITS` (off) asks.
//!
//! This tree already knows which title memory is write-combined
//! (`crate::watch::write_combined`, from `XMemVirtualAlloc`'s protection);
//! until now it was only counted.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// Whether it is on: `MUD_WC_NO_BACK` on any card where it is set (off on
/// all but NVIDIA's until then: an A/B on an AMD card first); else an
/// NVIDIA card and `MUD_NV_WC_NO_BACK=1`.
pub(crate) fn on() -> bool {
    static ANY: OnceLock<Option<bool>> = OnceLock::new();
    static ON: OnceLock<bool> = OnceLock::new();
    ANY.get_or_init(|| super::any_card("MUD_WC_NO_BACK"))
        .unwrap_or_else(|| super::nvidia() && *ON.get_or_init(|| super::switch("MUD_NV_WC_NO_BACK", false)))
}

/// The least size of a copy whose shader writes are left on the card.
fn min_bytes() -> u64 {
    static MIN: OnceLock<u64> = OnceLock::new();
    *MIN.get_or_init(|| match std::env::var("MUD_NV_WC_NO_BACK_MIN_BYTES").ok().and_then(|v| v.trim().parse().ok()) {
        Some(bytes) => bytes,
        None => super::number("MUD_NV_WC_NO_BACK_MIN_KB", 1024) * 1024,
    })
}

/// Bytes declared written by shaders and left on the card.
static LEFT: AtomicU64 = AtomicU64::new(0);

/// Whether the shader writes of `len` bytes into the copy of title memory
/// `[start, start + size)` stay on the card: on, the copy in the card's
/// memory (`card`), at least the least size, and all of its memory
/// write-combined. Counted when they do.
pub(crate) fn leaves(card: bool, start: u64, size: u64, len: u64) -> bool {
    if !card || !on() || size < min_bytes() {
        return false;
    }
    thread_local! {
        static KNOWN: RefCell<HashMap<(u64, u64), bool>> = RefCell::new(HashMap::new());
    }
    let wc = KNOWN.with(|known| {
        *known
            .borrow_mut()
            .entry((start, size))
            .or_insert_with(|| {
                // (With `MUD_NV_NONCOHERENT_NO_BACK=1`, the title's graphics
                // memory it did not ask to be coherent too: `super::noncoherent`.)
                let wc = crate::watch::write_combined(start as usize, (start + size) as usize)
                    || super::noncoherent::within(start as usize, (start + size) as usize);
                if wc {
                    said(start, size);
                }
                wc
            })
    });
    if wc {
        LEFT.fetch_add(len, Ordering::Relaxed);
        every_five_seconds();
    }
    wc
}

/// A line every five seconds: the bytes left on the card since the last.
fn every_five_seconds() {
    static BASE: OnceLock<std::time::Instant> = OnceLock::new();
    static NEXT: AtomicU64 = AtomicU64::new(5);
    let now = BASE.get_or_init(std::time::Instant::now).elapsed().as_secs();
    let next = NEXT.load(Ordering::Relaxed);
    if now < next || NEXT.compare_exchange(next, now + 5, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let left = LEFT.swap(0, Ordering::Relaxed);
    tracing::info!(
        mb_per_second = format_args!("{:.1}", left as f64 / 1e6 / (now + 5 - next).max(1) as f64),
        "shader writes left on the card in write-combined copies (MUD_NV_WC_NO_BACK): the lengths declared written, \
         a declaration counted each time it is made, so not bytes moved"
    );
}

/// One line per copy left on the card (the first 100).
fn said(start: u64, size: u64) {
    static SAID: AtomicUsize = AtomicUsize::new(0);
    if SAID.fetch_add(1, Ordering::Relaxed) < 100 {
        tracing::info!(
            start = format_args!("{start:#x}"),
            len = format_args!("{size:#x}"),
            min_kb = min_bytes() / 1024,
            "write-combined title memory in the card's memory: what shaders write in its copy is not copied back (MUD_NV_WC_NO_BACK, from Darner)"
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn off_without_an_nvidia_card() {
        // No device made in tests: the vendor is 0, so nothing is left.
        assert!(!super::leaves(true, 0x1000_0000, 64 << 20, 4096));
    }
}
