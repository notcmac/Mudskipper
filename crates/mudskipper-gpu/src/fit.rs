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

/// A card of this much memory or more gets every amount as set.
const FULL_CARD: u64 = 20 * GIB;
/// The card the amounts were set on.
const SET_CARD: u64 = 24 * GIB;
/// RAM of this much or more gets every amount as set.
const FULL_RAM: u64 = 48 * GIB;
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

/// An amount of the PC's memory set with 64 GB of RAM, for this PC.
pub(crate) fn in_ram(set: u64) -> u64 {
    if !on() {
        return set;
    }
    fitted(set, ram(), FULL_RAM, SET_RAM)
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
    let fitted = on_card(set);
    if small_card() { fitted / 2 } else { fitted }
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

/// A card under this much memory is an 8 GB one (they report 7.8 to 8 GB).
const EIGHT_GB_CARD: u64 = 9 << 30;
/// The most of the card's memory a run on an 8 GB card counts on.
const EIGHT_GB_BUDGET: u64 = 5 << 30;

/// The budget of the card's own memory the system gave this process, for
/// all that follows it (what is kept, made and let go on the card): as
/// given, but at most 5 GB on an 8 GB card ([`EIGHT_GB_CARD`]), so that
/// the driver's own (pipelines being made), the game's and the PC's other
/// programs keep the rest. On an RTX 3070 the system's budget fell from
/// 7,249 MB to 5,808 MB, the run used 97 % of it, pipelines ran out of
/// memory in the driver and the card hung (2026-12-05). Reads the card only
/// once it is known (never makes the device: called while it is made).
pub(crate) fn card_budget(budget: u64) -> u64 {
    match CARD.get() {
        Some(&card) if card < EIGHT_GB_CARD && on() => budget.min(EIGHT_GB_BUDGET),
        _ => budget,
    }
}

/// The memory of the PC's card of the most memory, asked without a device.
fn largest_card() -> Option<u64> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS, IDXGIFactory4};
    // SAFETY: plain DXGI calls on a factory of our own.
    unsafe {
        CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0)).ok().and_then(|factory| {
            (0..)
                .map_while(|i| factory.EnumAdapters1(i).ok())
                .filter_map(|adapter| adapter.GetDesc1().ok())
                .filter(|desc| desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
                .map(|desc| desc.DedicatedVideoMemory as u64)
                .max()
        })
    }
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
    use super::{FULL_CARD, FULL_RAM, GIB, SET_CARD, SET_RAM, fitted};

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
    fn eight_gb_cards_count_on_five() {
        use super::{EIGHT_GB_BUDGET, EIGHT_GB_CARD};
        let budget = |card: u64, given: u64| if card < EIGHT_GB_CARD { given.min(EIGHT_GB_BUDGET) } else { given };
        assert_eq!(budget(8017 << 20, 7249 << 20), 5 << 30);
        assert_eq!(budget(8017 << 20, 4000 << 20), 4000 << 20);
        assert_eq!(budget(10_240 << 20, 9000 << 20), 9000 << 20);
        assert_eq!(budget(25_753_026_560, 23 << 30), 23 << 30);
    }
}
