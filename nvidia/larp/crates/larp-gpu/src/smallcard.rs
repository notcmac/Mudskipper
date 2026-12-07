//! Small-card protection (`LARP_SMALL_CARD=1`, read once; off by default),
//! on a card of 10 GB or less only. Ported from Mudskipper (`mudskipper-gpu`
//! `fit.rs`: `small_card`, `retried`, `card_budget`, and the launcher's
//! small-card settings; GPL-3.0-or-later, as this; plan-hardware-unlocks
//! step 4.1). With it, on such a card:
//! - four pipeline workers, not three quarters of the logical processors
//!   (`pipeline::make` `worker_count`; `LARP_PRELOAD_THREADS` still wins);
//! - a pipeline the driver refused for want of memory (`E_OUTOFMEMORY`) is
//!   made again up to three times, 200 ms apart ([`retried`]);
//! - at most 5 GB of the card's own memory counted on, on an 8 GB card
//!   ([`card_budget`], `crate::cardmem`);
//! - the game's texture level pool at 2 GB ([`texture_pool_mb`]; a
//!   `LARP_TITLE_TEX_POOL_MB` of its own still wins);
//! - at most 512 MB of windows' copies in the card's memory, not a third of
//!   the card ([`card_windows_mb`]; `LARP_CARD_WINDOWS_MB` still wins).
//!
//! The card copies of title buffers (`LARP_CARD_BUFFERS`) and of windows
//! also stop at four fifths of the capped budget (`crate::cardmem::may_place`).
//!
//! An RTX 3070 (8 GB) under Mudskipper (2026-12-05): a budget of 5.8 GB
//! with the PC's other programs, 97 % of it used, four compute pipelines
//! refused for want of memory in a second, then the card hung; these
//! settings got it past that. Nothing of it on a bigger card, a card that
//! could not be read, or with the switch unset.

use std::sync::OnceLock;

/// A card under this much memory is a small one (10 GB or less).
const SMALL_CARD: u64 = 10_752 << 20;
/// A card under this much memory is an 8 GB one (they report 7.8 to 8 GB).
const EIGHT_GB_CARD: u64 = 9 << 30;
/// The most of the card's own memory a run on an 8 GB card counts on.
const EIGHT_GB_BUDGET: u64 = 5 << 30;
/// Pipeline workers on a small card.
const WORKERS: usize = 4;
/// Windows' copies in the card's memory on a small card, in MB (else a
/// third of the card's memory).
const CARD_WINDOWS_MB: u64 = 512;
/// The game's texture level pool on a small card, in MB (its own 6,236).
const POOL_MB: u32 = 2048;

/// Whether the protection is asked for (`LARP_SMALL_CARD=1`).
fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| std::env::var_os("LARP_SMALL_CARD").is_some_and(|v| v == "1"))
}

/// The memory of the card the device is made on (`crate::adapter::preferred`),
/// read once; `None`: not known.
fn card() -> Option<u64> {
    static CARD: OnceLock<Option<u64>> = OnceLock::new();
    *CARD.get_or_init(|| {
        let (adapter, _) = crate::adapter::preferred()?;
        // SAFETY: a plain query of an adapter of our own.
        let desc = unsafe { adapter.GetDesc1() }.ok()?;
        Some(desc.DedicatedVideoMemory as u64)
    })
}

/// Whether a card of `card` bytes is a small one.
fn small(card: Option<u64>) -> bool {
    card.is_some_and(|c| c < SMALL_CARD)
}

/// The budget counted on for a card of `card` bytes the system gave `budget`.
fn budget_of(card: Option<u64>, budget: u64) -> u64 {
    if card.is_some_and(|c| c < EIGHT_GB_CARD) { budget.min(EIGHT_GB_BUDGET) } else { budget }
}

/// Pipeline workers for a card of `card` bytes, where the protection is on
/// (`None`: as larp counts them).
fn workers_of(asked: bool, card: Option<u64>) -> Option<usize> {
    (asked && small(card)).then_some(WORKERS)
}

/// Whether the protection is on: asked for, on a small card. Said once.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if !asked() {
            return false;
        }
        let card = card();
        let on = small(card);
        let mb = card.map_or(0, |c| c >> 20);
        if on {
            tracing::info!(
                card_mb = mb,
                "small card (LARP_SMALL_CARD): {WORKERS} pipeline workers, pipelines made again after the driver ran out \
                 of memory, at most {} MB of the card counted on, a texture level pool of {POOL_MB} MB, \
                 {CARD_WINDOWS_MB} MB of windows' copies on the card",
                budget_of(card, u64::MAX) >> 20
            );
        } else {
            tracing::info!(card_mb = mb, "LARP_SMALL_CARD=1: the card is not one of 10 GB or less (or not known); nothing changes");
        }
        on
    })
}

/// Pipeline workers on a small card with the protection on; `None`: as
/// larp counts them.
pub(crate) fn workers() -> Option<usize> {
    if !asked() {
        return None;
    }
    workers_of(on(), card())
}

/// The budget of the card's own memory the layer goes by: as the system
/// gave it, but at most 5 GB on an 8 GB card with the protection on.
pub(crate) fn card_budget(budget: u64) -> u64 {
    if asked() && on() { budget_of(card(), budget) } else { budget }
}

/// Windows given a copy in the card's memory, in MB, on a small card with
/// the protection on, where `LARP_CARD_WINDOWS_MB` is unset (`crate::shadow`
/// `card_windows_most`: else a third of the card); `None` otherwise.
pub(crate) fn card_windows_mb() -> Option<u64> {
    (asked() && on()).then_some(CARD_WINDOWS_MB)
}

/// The game's texture level pool, in MB, on a small card with the
/// protection on (for `larp_loader`'s `LARP_TITLE_TEX_POOL_MB` patch where
/// that is unset); `None` otherwise.
pub fn texture_pool_mb() -> Option<u32> {
    (asked() && on()).then_some(POOL_MB)
}

/// `make` (a pipeline made by the driver), made again up to three times,
/// 200 ms apart, where it ran out of memory (`E_OUTOFMEMORY`) with the
/// protection on. Elsewhere, and on any other answer, as made.
pub(crate) fn retried<T>(make: impl Fn() -> windows::core::Result<T>) -> windows::core::Result<T> {
    let mut made = make();
    for _ in 0..3 {
        match &made {
            Err(e) if e.code() == windows::Win32::Foundation::E_OUTOFMEMORY && asked() && on() => {
                tracing::warn!("a pipeline ran out of memory in the driver: made again in 200 ms (LARP_SMALL_CARD)");
                std::thread::sleep(std::time::Duration::from_millis(200));
                made = make();
            }
            _ => break,
        }
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    #[test]
    fn small_cards_are_those_of_10_gb_or_less() {
        // An RTX 3070 (8 GB), an RTX 3080 (10 GB): small.
        assert!(small(Some(8_017 * MB)));
        assert!(small(Some(10_240 * MB)));
        // 12 GB and up, and a card not read: not.
        assert!(!small(Some(12_282 * MB)));
        assert!(!small(Some(16_376 * MB)));
        assert!(!small(None));
    }

    #[test]
    fn four_workers_only_when_asked_on_a_small_card() {
        assert_eq!(workers_of(true, Some(8_017 * MB)), Some(4));
        assert_eq!(workers_of(true, Some(10_240 * MB)), Some(4));
        assert_eq!(workers_of(false, Some(8_017 * MB)), None);
        assert_eq!(workers_of(true, Some(16_376 * MB)), None);
        assert_eq!(workers_of(true, None), None);
    }

    #[test]
    fn eight_gb_cards_count_on_five() {
        assert_eq!(budget_of(Some(8_017 * MB), 7_249 * MB), 5 << 30);
        assert_eq!(budget_of(Some(8_017 * MB), 4_000 * MB), 4_000 * MB);
        // A 10 GB card keeps the system's budget (it still gets the rest).
        assert_eq!(budget_of(Some(10_240 * MB), 9_000 * MB), 9_000 * MB);
        assert_eq!(budget_of(Some(25_753_026_560), 23 << 30), 23 << 30);
        assert_eq!(budget_of(None, 7_249 * MB), 7_249 * MB);
    }

    #[test]
    fn off_unless_asked() {
        // The tests run without LARP_SMALL_CARD: nothing changes.
        if std::env::var_os("LARP_SMALL_CARD").is_none() {
            assert_eq!(workers(), None);
            assert_eq!(card_budget(7_249 * MB), 7_249 * MB);
            assert_eq!(texture_pool_mb(), None);
            assert_eq!(card_windows_mb(), None);
            let calls = std::cell::Cell::new(0);
            let r: windows::core::Result<()> = retried(|| {
                calls.set(calls.get() + 1);
                Err(windows::Win32::Foundation::E_OUTOFMEMORY.into())
            });
            assert!(r.is_err());
            assert_eq!(calls.get(), 1);
        }
    }
}
