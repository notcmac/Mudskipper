//! **p17-a4 (2026-12-26): an AMD default for the kept mip textures' ceiling.**
//!
//! The kept store (`crate::mips` `Store`) is held to a ceiling of a twenty-fourth of the card's
//! memory target, 128 to 512 MiB (`kept_limit`, `CMAC_KEPT_MIPS_CEILING`), unless
//! `CMAC_KEPT_MIPS_MB` names one. On a card with 20 GB or more that ceiling drops textures the
//! budget would let the store keep, and a change that asks for one again reads, detiles and uploads
//! it again (p17-a1 counts those: "dropped for the ceiling then asked for again"). The speed plan
//! flies `CMAC_KEPT_MIPS_MB=4096` (p17-a2); this is that value as a default, behind its own switch.
//!
//! `CMAC_AMD_KEPT_MIPS_DEFAULT` (on by default on an AMD card since 2026-12-27, the AMD defaults
//! table `amd_speed::AMD_DEFAULT_ON`; `=0` turns it off): on an AMD card (0x1002) whose own memory is at
//! least [`LEAST_CARD`], with the ceiling on and no `CMAC_KEPT_MIPS_MB` given, the ceiling is
//! [`DEFAULT_MB`] MiB. The card's budget still trims the store as before (`Store::trim`'s loop),
//! so this only lets the store hold more where the card has room; the memory a card has is not
//! the gate by itself, the maker is too. Off (unset), on any other card, on a smaller card or with
//! `CMAC_KEPT_MIPS_CEILING=0`, nothing changes: the ceiling is the one it was.
//!
//! Black box: the meta `amd.kept_mips_default` (the choice and the card's memory) once, when the
//! switch is set on an AMD card, and the log line `kept-mip cap default: N MB ...`. (The lane's
//! codes 817-824 are all used by p17-a1 and p15-a1, so this one-time choice is a meta, not an
//! event; the switch's own meta `speed.CMAC_AMD_KEPT_MIPS_DEFAULT` comes from the registry's seam.)

use std::sync::OnceLock;

use super::super::Switch;

/// The switch (AMD cards only; on by default there, the AMD defaults table).
pub(crate) static SWITCH: Switch = Switch::new("CMAC_AMD_KEPT_MIPS_DEFAULT");

/// The ceiling in MiB this default sets: the value p17-a2 flies (`CMAC_KEPT_MIPS_MB=4096`).
pub(crate) const DEFAULT_MB: u64 = 4096;

/// The least card memory the default takes: 20 GB parts report a little under 20 GiB
/// (`DedicatedVideoMemory`), and every 16 GB part reports under 16 GiB.
pub(crate) const LEAST_CARD: u64 = 19 << 30;

/// What the default chose, from what it was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    /// Not on: the switch unset, or not an AMD card. Nothing said.
    Off,
    /// `CMAC_KEPT_MIPS_CEILING=0`: no ceiling was asked for, so none is set.
    NoCeiling,
    /// The card's own memory is not known (0) or under [`LEAST_CARD`].
    SmallCard,
    /// The ceiling, in bytes.
    Cap(u64),
}

impl Choice {
    /// The ceiling it gives `kept_limit` (`None`: the one there was).
    pub(crate) const fn bytes(self) -> Option<u64> {
        match self {
            Choice::Cap(b) => Some(b),
            _ => None,
        }
    }
}

/// The choice, pure: `on` is the switch's answer (set AND an AMD card, [`super::super::on_for`]),
/// `ceiling` whether the store's ceiling is on, `dedicated` the card's own memory in bytes.
pub(crate) const fn choose(on: bool, ceiling: bool, dedicated: u64) -> Choice {
    if !on {
        Choice::Off
    } else if !ceiling {
        Choice::NoCeiling
    } else if dedicated < LEAST_CARD {
        Choice::SmallCard
    } else {
        Choice::Cap(DEFAULT_MB << 20)
    }
}

/// The choice, once made (the first [`cap`] after the host device, with the switch set).
static CHOSEN: OnceLock<Choice> = OnceLock::new();

/// What [`cap`] chose, if it has (np-keptlive: [`super::kept_live`] says why it is not acting).
pub(crate) fn chosen() -> Option<Choice> {
    CHOSEN.get().copied()
}

/// The ceiling this default gives the store (`crate::mips` `Store::trim`, where no
/// `CMAC_KEPT_MIPS_MB` is set); `None` leaves it as it was. Off (the switch unset) this is one
/// read of a cached answer. Before the host device is made it says `None` and fixes nothing.
pub(crate) fn cap(ceiling: bool) -> Option<u64> {
    if !SWITCH.asked() {
        return None;
    }
    if let Some(c) = CHOSEN.get() {
        return c.bytes();
    }
    let host = crate::host::host_if_initialized()?;
    CHOSEN
        .get_or_init(|| {
            let dedicated = host.adapter_memory();
            let choice = choose(SWITCH.on(), ceiling, dedicated);
            if let Some(text) = said(choice, dedicated) {
                tracing::info!("{text}");
                mudskipper_blackbox::set_meta("amd.kept_mips_default", &text);
                let aux = match choice {
                    Choice::Off => 0,
                    Choice::NoCeiling => 1,
                    Choice::SmallCard => 2,
                    Choice::Cap(_) => 3,
                };
                super::super::event(super::EV_KEPT_DEFAULT, aux, [choice.bytes().unwrap_or(0), dedicated, LEAST_CARD, 0]);
            }
            choice
        })
        .bytes()
}

/// The log line and the meta's text (`None` when off: nothing is said).
fn said(choice: Choice, dedicated: u64) -> Option<String> {
    let card = dedicated >> 20;
    let least = LEAST_CARD >> 30;
    Some(match choice {
        Choice::Off => return None,
        Choice::NoCeiling => format!(
            "kept-mip cap default: none, CMAC_KEPT_MIPS_CEILING=0 asks for no ceiling (CMAC_AMD_KEPT_MIPS_DEFAULT, card {card} MiB)"
        ),
        Choice::SmallCard => format!(
            "kept-mip cap default: none, the card has {card} MiB of its own, under {least} GiB (CMAC_AMD_KEPT_MIPS_DEFAULT)"
        ),
        Choice::Cap(b) => format!(
            "kept-mip cap default: {} MB, in place of the ceiling of 128-512 MiB (CMAC_AMD_KEPT_MIPS_DEFAULT, card {card} MiB; CMAC_KEPT_MIPS_MB wins)",
            b >> 20
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::super::super::{on_for, test_card};
    use super::*;

    const GIB: u64 = 1 << 30;

    /// Off, or on any card not AMD's, the ceiling is the one it was, whatever the card's memory.
    #[test]
    fn off_and_on_another_card_the_ceiling_is_as_it_was() {
        for asked in [false, true] {
            for ceiling in [false, true] {
                for dedicated in [0, 8 * GIB, 24 * GIB, u64::MAX] {
                    let c = choose(on_for(asked, false), ceiling, dedicated);
                    assert_eq!(c, Choice::Off, "another card: {asked} {ceiling} {dedicated}");
                    assert_eq!(c.bytes(), None);
                    assert_eq!(said(c, dedicated), None, "nothing said");
                    assert_eq!(choose(on_for(false, true), ceiling, dedicated), Choice::Off, "unset on AMD");
                }
            }
        }
        // The switch is never set in tests: unset it is in the AMD defaults table, so on an AMD card
        // only (2026-12-27); before the host device is made no ceiling is given, nothing is fixed.
        for amd in [false, true] {
            test_card(amd, || {
                assert_eq!(SWITCH.on(), amd);
                assert_eq!(cap(true), None);
                assert_eq!(cap(false), None);
            });
        }
    }

    /// The memory alone is not the gate: an AMD card of 20 GB or more takes the default; a 16 GB
    /// one, one of no known size, or the ceiling turned off does not.
    #[test]
    fn an_amd_card_of_twenty_gb_or_more_takes_the_default() {
        let on = on_for(true, true);
        assert_eq!(choose(on, true, 24 * GIB - (40 << 20)), Choice::Cap(4096 << 20), "a 24 GB part");
        assert_eq!(choose(on, true, 20 * GIB - (16 << 20)), Choice::Cap(4096 << 20), "a 20 GB part");
        assert_eq!(choose(on, true, 16 * GIB - (8 << 20)), Choice::SmallCard, "a 16 GB part");
        assert_eq!(choose(on, true, 0), Choice::SmallCard, "no known size");
        assert_eq!(choose(on, false, 24 * GIB), Choice::NoCeiling);
        assert_eq!(Choice::Cap(4096 << 20).bytes(), Some(4096 << 20));
    }

    #[test]
    fn the_line_names_the_default_and_the_card() {
        let text = said(Choice::Cap(4096 << 20), 24560 << 20).unwrap();
        assert!(text.starts_with("kept-mip cap default: 4096 MB"), "{text}");
        assert!(text.contains("card 24560 MiB"), "{text}");
        assert!(said(Choice::SmallCard, 16368 << 20).unwrap().contains("16368 MiB of its own, under 19 GiB"));
    }
}
