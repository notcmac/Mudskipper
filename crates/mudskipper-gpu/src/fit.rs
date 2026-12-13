//! Sizes fitted to the PC: the run's fixed amounts of the card's memory and
//! of the PC's memory, as they were set on an RX 7900 XTX (24 GB) with
//! 64 GB of RAM, made smaller in step with a smaller card or less RAM.
//!
//! A PC with a card of [`FULL_CARD`] or more and [`FULL_RAM`] of RAM or more
//! gets every amount exactly as set, as it did before this existed; so does
//! any PC with `MUD_FIT=0`, and a card or RAM that could not be read. A
//! switch that names an amount itself (`MUD_CARD_WINDOWS_MB` and the like)
//! is taken as it is, never fitted.
//!
//! What it fits: on the card, the room kept for render targets
//! (`MUD_CARD_ROOM_FOR_TARGETS_MB`), windows' copies there
//! (`MUD_CARD_WINDOWS_MB`) and in card memory the CPU writes
//! (`MUD_WINDOWS_BAR_MB`), title memory by address there
//! (`MUD_MEMORY_CARD_MB`); in the PC's memory, the spare scratch, snapshot
//! buffers, large blocks and staging blocks kept for reuse.

use std::sync::OnceLock;

const GIB: u64 = 1 << 30;

/// A card of this much memory or more gets every amount as set: a 20 GB
/// card. Cards report a little under their size (an RX 7900 XTX
/// 25,753,026,560 bytes, 16 MiB under 24 GiB), so 20 GiB itself would have
/// left out every 20 GB card; no card is sold between 16 and 20 GB.
const FULL_CARD: u64 = 19 * GIB;
/// The card the amounts were set on.
const SET_CARD: u64 = 24 * GIB;
/// RAM of this much or more gets every amount as set: 48 GB. Windows
/// reports the RAM less what the firmware and an integrated GPU keep
/// (47.6-47.9 GiB of 48), so 48 GiB itself would have left out every
/// 48 GB PC; the next size down is 32 GB.
const FULL_RAM: u64 = 46 * GIB;
/// The RAM the amounts were set on.
const SET_RAM: u64 = 64 * GIB;

static CARD: OnceLock<u64> = OnceLock::new();

/// The card's own memory in bytes (`DXGI_ADAPTER_DESC1::DedicatedVideoMemory`),
/// told when the host device is made.
pub(crate) fn card_known(bytes: u64) {
    let _ = CARD.set(bytes);
}

/// Whether amounts are fitted (`MUD_FIT`, on unless `0` or `off`).
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_FIT").map_or(true, |v| !matches!(v.trim(), "0" | "off")))
}

/// The run's card's memory if the host device told it already; never makes
/// the device (`crate::texdistance`, asked on title threads).
pub(crate) fn card_if_known() -> Option<u64> {
    CARD.get().copied()
}

fn card() -> Option<u64> {
    if CARD.get().is_none() {
        // Made once; it tells the card's memory as it is made.
        let _ = crate::host::host();
    }
    CARD.get().copied()
}

pub(crate) fn ram() -> Option<u64> {
    static RAM: OnceLock<Option<u64>> = OnceLock::new();
    *RAM.get_or_init(|| {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: a sized structure the call fills.
        (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some(m.ullTotalPhys)
    })
}

/// `set` in step with `have` against `set_on`, where `have` is under `full`.
fn fitted(set: u64, have: Option<u64>, full: u64, set_on: u64) -> u64 {
    match have {
        Some(have) if have < full => (u128::from(set) * u128::from(have) / u128::from(set_on)) as u64,
        _ => set,
    }
}

/// An amount of the card's memory set on a 24 GB card, for this card.
pub(crate) fn on_card(set: u64) -> u64 {
    if !on() {
        return set;
    }
    fitted(set, card(), FULL_CARD, SET_CARD)
}

/// An amount of the PC's memory set with 64 GB of RAM, for this PC: as set
/// with `MUD_FIT_RAM=valve` ([`ram_valve`]).
pub(crate) fn in_ram(set: u64) -> u64 {
    if !on() {
        return set;
    }
    ram_fitted(set, ram(), ram_valve())
}

/// [`in_ram`] for `ram` bytes of RAM: [`fitted`], or as set where `valve`.
fn ram_fitted(set: u64, ram: Option<u64>, valve: bool) -> u64 {
    if valve { set } else { fitted(set, ram, FULL_RAM, SET_RAM) }
}

/// `MUD_FIT_RAM=valve` (plan-hardware-unlocks step 3.4; Mudskipper(1) made
/// it the default by estimate; since the 2026-12-06 evening merge the
/// scaling is the default again until an A/B on an AMD and an NVIDIA card,
/// plan rule 1):
/// the reuse caches in the PC's memory (large blocks, staging blocks, spare
/// scratch, snapshot buffers) keep their amounts as set however much RAM
/// the PC has, the commit valve (`commit.rs`, which reacts to real memory
/// pressure) their only guard. Nothing changes on 48 GB or more.
fn ram_valve() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    *ON.get_or_init(|| std::env::var("MUD_FIT_RAM").ok().is_none_or(|v| v.trim() != "scaled"))
}

/// A card of this much memory or more is a 12 GB one or bigger (12 GB cards
/// report 11.7-12 GiB); [`copies_fitted`] leaves its copies' amounts as set
/// with `MUD_FIT_CARD_AMOUNTS=budget`.
const TWELVE_GB_CARD: u64 = 11 * GIB;

/// `MUD_FIT_CARD_AMOUNTS=budget` (plan-hardware-unlocks step 3.1;
/// Mudskipper(1) made it the default by estimate; since the 2026-12-06
/// evening merge the old scaled amounts are the default again until an A/B
/// on an AMD and an NVIDIA card, plan rule 1): on a card of 12 GB or more
/// the copies' amounts
/// (`MUD_CARD_WINDOWS_MB`, `MUD_WINDOWS_BAR_MB`, `MUD_MEMORY_CARD_MB`) are
/// not made smaller in step with the card, so that the room line of the
/// card's budget (`MUD_WINDOWS_ROOM_PERCENT`, 80), which scales with the
/// card already, is their only limit.
fn card_amounts_budget() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    *ON.get_or_init(|| std::env::var("MUD_FIT_CARD_AMOUNTS").ok().is_none_or(|v| v.trim() != "scaled"))
}

/// Whether the run's card is a full one ([`FULL_CARD`]: 20 GB or more).
pub(crate) fn card_is_full() -> bool {
    card().is_some_and(|c| c >= FULL_CARD)
}

/// A card under this much memory is a small one (10 GB or less): it gets
/// half again of the copies' amounts ([`copies_on_card`]), pipelines made
/// again after the driver ran out of memory ([`retried`]), and the
/// launcher's small-card choices. Nothing of it on a bigger card.
const SMALL_CARD: u64 = 10_752 << 20;

/// Whether the run's card is a small one ([`SMALL_CARD`]).
pub(crate) fn small_card() -> bool {
    on() && card().is_some_and(|c| c < SMALL_CARD)
}

/// An amount of our copies of title memory on the card, set on a 24 GB
/// card: [`on_card`], and half that on a small card ([`SMALL_CARD`]).
/// The RTX 3070 (8 GB) of 2026-12-05 waited 37 s in all for card memory
/// with a third of each before the game stopped making frames.
pub(crate) fn copies_on_card(set: u64) -> u64 {
    if !on() {
        return set;
    }
    copies_fitted(set, card(), card_amounts_budget())
}

/// [`copies_on_card`] for a card of `card` bytes: [`fitted`] and half that
/// on a small card; as set on a card of 12 GB or more where `budget`
/// (`MUD_FIT_CARD_AMOUNTS=budget`).
fn copies_fitted(set: u64, card: Option<u64>, budget: bool) -> u64 {
    if budget && card.is_some_and(|c| c >= TWELVE_GB_CARD) {
        return set;
    }
    let fitted = fitted(set, card, FULL_CARD, SET_CARD);
    if card.is_some_and(|c| c < SMALL_CARD) { fitted / 2 } else { fitted }
}

/// `make` (a pipeline made by the driver), made again up to three times,
/// 200 ms apart, where it ran out of memory (`E_OUTOFMEMORY`) on a small
/// card ([`SMALL_CARD`]): the same 8 GB card had four compute pipelines
/// refused so in a second. Elsewhere, and on any other answer, as made.
pub(crate) fn retried<T>(make: impl Fn() -> windows::core::Result<T>) -> windows::core::Result<T> {
    let mut made = make();
    for _ in 0..3 {
        match &made {
            Err(e) if e.code() == windows::Win32::Foundation::E_OUTOFMEMORY && small_card() => {
                tracing::warn!("a pipeline ran out of memory in the driver: made again in 200 ms (small card)");
                std::thread::sleep(std::time::Duration::from_millis(200));
                made = make();
            }
            _ => break,
        }
    }
    made
}

/// The budget of the card's own memory the system gave this process, for
/// all that follows it (what is kept, made and let go on the card), as
/// given on every card since 2026-12-08. It was at most 5 GB on an 8 GB
/// card (from an RTX 3070 whose system budget fell to 5,808 MB and which
/// hung, 2026-12-05); taken out at the user's word, "remove the card safety
/// feature and the tier system, looks like it might starve game and ruin
/// textures" (a friend's RTX 3060 Ti of 8 GB on larp, whose same cap left
/// every texture flat), on both engines as the parity rule has it.
///
/// `MUD_VRAM_BUDGET_CAP_MB=<mb>` (unset or `0`: off; added 2026-12-13, a
/// test tool for the memory plan's step B2): the budget is at most that
/// many MB, as if other programs held the rest, so a collapse and the
/// tiers' reaction to it (`MUD_VRAM_TIERS`) can be made standing still.
/// Everything that goes by the budget sees the capped one.
pub(crate) fn card_budget(budget: u64) -> u64 {
    match budget_cap() {
        Some(cap) => budget.min(cap),
        None => budget,
    }
}

/// [`card_budget`]'s cap in bytes, read once.
fn budget_cap() -> Option<u64> {
    static CAP: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        let cap = budget_cap_of(std::env::var("MUD_VRAM_BUDGET_CAP_MB").ok().as_deref());
        if let Some(cap) = cap {
            tracing::info!(mb = cap >> 20, "the card's budget is capped for a test (MUD_VRAM_BUDGET_CAP_MB)");
        }
        cap
    })
}

/// [`budget_cap`] for the variable's text: unset, `0` or not a number none;
/// else that many MB (at least 1,024).
fn budget_cap_of(value: Option<&str>) -> Option<u64> {
    match value.and_then(|v| v.trim().parse::<u64>().ok()) {
        None | Some(0) => None,
        Some(mb) => Some(mb.max(1_024) << 20),
    }
}

/// The memory of the card a run draws on (`crate::maker::pc`: the first in
/// the system's high-performance order), asked without a device. It was the
/// card of the most memory until 2026-12-06, which a Ryzen's own Radeon
/// graphics could be, not the card the game plays on.
/// `pub(crate)` since the Mudskipper(1) merge (2026-12-06): its texture
/// detail by distance (`texdistance`) reads it too.
pub(crate) fn largest_card() -> Option<u64> {
    crate::maker::pc().card.as_ref().map(|&(_, _, memory)| memory)
}

/// Whether this PC's card of the most memory is a full one ([`FULL_CARD`]:
/// 20 GB or more), whatever the RAM, asked without a device: the launcher
/// places more of the title's memory on such a card.
pub fn pc_card_is_full() -> bool {
    largest_card().is_some_and(|c| c >= FULL_CARD)
}

/// Whether this PC is one every amount is set for (a card of [`FULL_CARD`]
/// or more, [`FULL_RAM`] of RAM or more), asked without a device: the
/// launcher's defaults follow it. The card is the one of the most memory.
pub fn pc_like_the_tuned_one() -> bool {
    largest_card().is_some_and(|c| c >= FULL_CARD) && ram().is_some_and(|r| r >= FULL_RAM)
}

/// Whether this PC's card is a small one ([`SMALL_CARD`]: 10 GB or less),
/// asked without a device: the launcher's small-card choices follow it.
pub fn pc_card_is_small() -> bool {
    largest_card().is_some_and(|c| c < SMALL_CARD)
}

/// What the run made of the PC, for the log once.
pub(crate) fn said() {
    static SAID: OnceLock<()> = OnceLock::new();
    SAID.get_or_init(|| {
        let (card, ram) = (CARD.get().copied(), ram());
        let full = !on()
            || (card.is_none_or(|c| c >= FULL_CARD) && ram.is_none_or(|r| r >= FULL_RAM));
        tracing::info!(
            card_mb = card.map(|c| c >> 20),
            ram_mb = ram.map(|r| r >> 20),
            full,
            "memory amounts fitted to this PC (MUD_FIT): as set where full"
        );
    });
}

#[cfg(test)]
mod tests {
    use super::{FULL_CARD, FULL_RAM, GIB, SET_CARD, SET_RAM, copies_fitted, fitted, ram_fitted};

    /// `MUD_VRAM_BUDGET_CAP_MB`: off unset, `0` or not a number; else MB,
    /// at least 1,024.
    #[test]
    fn the_test_cap_of_the_budget_reads_as_it_says() {
        use super::budget_cap_of;
        assert_eq!(budget_cap_of(None), None);
        assert_eq!(budget_cap_of(Some("0")), None);
        assert_eq!(budget_cap_of(Some("x")), None);
        assert_eq!(budget_cap_of(Some(" 12000 ")), Some(12_000 << 20));
        assert_eq!(budget_cap_of(Some("10")), Some(1_024 << 20));
    }

    /// `MUD_FIT_CARD_AMOUNTS=budget`: a 16 GB and a 20 GB card keep the
    /// copies' 8000 MiB, as a 24 GB card always did; a 12 GB card too; an
    /// 8 GB card is fitted (and halved) as before. Off, every card as before.
    #[test]
    fn copies_amounts_on_a_budget_are_left_as_set_from_12_gb() {
        let set = 8000 << 20;
        let (card8, card12, card16, card20, card24) = (
            (8 * GIB) - (200 << 20),
            (12 * GIB) - (300 << 20),
            (16 * GIB) - (16 << 20),
            (20 * GIB) - (16 << 20),
            (24 * GIB) - (16 << 20),
        );
        for card in [card12, card16, card20, card24] {
            assert_eq!(copies_fitted(set, Some(card), true), set);
        }
        assert_eq!(copies_fitted(set, Some(card8), true), copies_fitted(set, Some(card8), false));
        assert!(copies_fitted(set, Some(card8), true) < set / 2);
        // Off: as before (a 16 GB card about 5.3 GB; 20 and 24 GB as set).
        assert_eq!(copies_fitted(set, Some(card16), false), fitted(set, Some(card16), FULL_CARD, SET_CARD));
        assert!(copies_fitted(set, Some(card16), false) < 5400 << 20);
        assert_eq!(copies_fitted(set, Some(card20), false), set);
        assert_eq!(copies_fitted(set, Some(card24), false), set);
        assert_eq!(copies_fitted(set, None, true), set);
    }

    /// `MUD_FIT_RAM=valve`: a 32 GB PC keeps the caches' amounts as set
    /// (off: half); a 64 GB PC as set either way.
    #[test]
    fn a_32_gb_pc_keeps_the_caches_with_the_valve() {
        let (set, ram32, ram64) = (512 << 20, (32 * GIB) - (300 << 20), (64 * GIB) - (300 << 20));
        assert_eq!(ram_fitted(set, Some(ram32), true), set);
        assert!(ram_fitted(set, Some(ram32), false) < 257 << 20);
        assert_eq!(ram_fitted(set, Some(ram64), false), set);
        assert_eq!(ram_fitted(set, Some(ram64), true), set);
    }

    #[test]
    fn a_pc_like_the_one_they_were_set_on_keeps_every_amount() {
        let card = 25_753_026_560; // an RX 7900 XTX
        let ram = 68_508_000_000; // 64 GB
        for set in [3072 << 20, 8000 << 20, 4096 << 20] {
            assert_eq!(fitted(set, Some(card), FULL_CARD, SET_CARD), set);
        }
        for set in [512 << 20, 1 << 30] {
            assert_eq!(fitted(set, Some(ram), FULL_RAM, SET_RAM), set);
        }
        assert_eq!(fitted(8000 << 20, None, FULL_CARD, SET_CARD), 8000 << 20);
    }

    #[test]
    fn smaller_ones_get_less_in_step() {
        assert_eq!(fitted(8000 << 20, Some(12 * GIB), FULL_CARD, SET_CARD), 4000 << 20);
        assert_eq!(fitted(3072 << 20, Some(16 * GIB), FULL_CARD, SET_CARD), 2048 << 20);
        assert_eq!(fitted(512 << 20, Some(32 * GIB), FULL_RAM, SET_RAM), 256 << 20);
    }

    #[test]
    fn a_20_gb_card_and_48_gb_of_ram_count_as_full() {
        // An RX 7900 XT reports 16 MiB under 20 GiB; 48 GB of RAM reports
        // a little under 48 GiB.
        let card = (20 * GIB) - (16 << 20);
        assert_eq!(fitted(8000 << 20, Some(card), FULL_CARD, SET_CARD), 8000 << 20);
        let ram = (48 * GIB) - (300 << 20);
        assert_eq!(fitted(512 << 20, Some(ram), FULL_RAM, SET_RAM), 512 << 20);
        // A 16 GB card and 32 GB of RAM still get less.
        assert!(fitted(8000 << 20, Some((16 * GIB) - (16 << 20)), FULL_CARD, SET_CARD) < 8000 << 20);
        assert!(fitted(512 << 20, Some((32 * GIB) - (300 << 20)), FULL_RAM, SET_RAM) < 512 << 20);
    }

    // (`eight_gb_cards_count_on_five` went with the 5 GB cap, 2026-12-08.)
}
