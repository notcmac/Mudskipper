//! The room the card memory target and the copies leave for frame generation,
//! Ray Reconstruction, DLSS 5 and Frame Warp, and what a budget of zero means.
//!
//! From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later),
//! `crates/larp-gpu/src/cardmem.rs`: 2d9c4a5 (#3351), 635b010, 5347af8,
//! efeaa2a (#4993) and 7b6aca2 (#4378, #4381); and LARP More Better v0.8.1
//! (commit 82a3657, GPL-3.0-or-later), whose 512 MiB for frame generation is
//! the same reserve as vodka's and is taken once. 2026-12-22.
//!
//! Each part is on, with a switch of its own whose `0` gives the answer from
//! before:
//! - `CMAC_BUDGET_ZERO_UNKNOWN`: a budget of zero is "not known yet";
//! - `CMAC_FG_HEADROOM`: the target ([`super::Figures::target`]) leaves
//!   frame generation's burst room;
//! - `CMAC_FEATURE_RESERVE` (`vodka` for vodka's own rule on large cards):
//!   the copies placed on the card leave the running DLSS features their own
//!   memory ([`Reserve`]);
//! - `CMAC_KEPT_FOLLOW`: the kept mip textures go by the target before
//!   frame generation's room, and by every look of a long frame
//!   (`crate::mips` `Store::trim`).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::{Figures, SHARE_UNDER, target_for};

/// The switch `name`, on unless turned off, read once and said.
fn asked(cell: &OnceLock<bool>, name: &'static str, what: &'static str) -> bool {
    *cell.get_or_init(|| {
        let on = cmac_core::switch::on_unless_off(name);
        tracing::info!(on, "card memory: {what} ({name}; 0: as before)");
        on
    })
}

// ---------------------------------------------------------------------------
// A budget of zero.

/// `CMAC_BUDGET_ZERO_UNKNOWN` (on). The system can report a budget of zero for a
/// moment (a display change, a driver that has not answered yet). Taken as a
/// budget, zero is under every line: the first look then said "a card under
/// 10 GB" for the whole run ([`super::share_pool`], [`super::pack_copies`]:
/// the alias pool shared on a card with room), the texture heaps were made
/// small ([`super::tight_budget`]), and every look counted as over the
/// target. Not known, those answers wait for the first budget that is one.
/// What is refused for want of a budget stays refused, as in vodka: no heap
/// grows ([`super::may_grow`]) and no copy is placed on the card
/// ([`super::may_place`]).
pub(super) fn zero_unknown() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    asked(&ON, "CMAC_BUDGET_ZERO_UNKNOWN", "a budget of zero is not known yet, not a small card")
}

/// `card` where it says how much room the card has: not with a budget of
/// zero where `zero_unknown` ([`zero_unknown`]). The raw figures stay what
/// the account's line and the placing go by.
pub(super) fn usable(card: Option<Figures>, zero_unknown: bool) -> Option<Figures> {
    card.filter(|f| !zero_unknown || f.budget != 0)
}

/// The figures as a sign of how short the card is ([`usable`]): what the
/// answers kept for the run, the streaming pressure and the count of looks
/// over the target go by. vodka's name.
pub(crate) fn pressure_figures(card: Option<Figures>) -> Option<Figures> {
    usable(card, zero_unknown())
}

/// Whether the budget is under [`SHARE_UNDER`], kept in `cache` for the run
/// from the first figures that say ([`usable`]); until then no, and nothing
/// is kept. vodka's `cached_tight_budget`.
pub(super) fn cached_tight_budget(
    cache: &OnceLock<bool>,
    sample: impl FnOnce() -> Option<Figures>,
    zero_unknown: bool,
) -> bool {
    match cache.get() {
        Some(&tight) => tight,
        None => usable(sample(), zero_unknown).is_some_and(|f| *cache.get_or_init(|| f.budget < SHARE_UNDER)),
    }
}

// ---------------------------------------------------------------------------
// Frame generation's burst room, off the target.

/// Room for a map load and the first generated frames on resume. The copies'
/// reserve ([`Reserve`]) counts the runtime's resident memory apart (vodka's
/// two figures, not one counted twice).
pub(super) fn fg_headroom(generated: u32) -> u64 {
    match generated {
        0 => 0,
        n => (384 + 64 * u64::from(n - 1)) << 20,
    }
}

/// [`fg_headroom`] for the frames generated now; 0 with `CMAC_FG_HEADROOM=0`.
pub(super) fn headroom_now() -> u64 {
    static ON: OnceLock<bool> = OnceLock::new();
    if !asked(&ON, "CMAC_FG_HEADROOM", "the target leaves room for a map load while frames are generated") {
        return 0;
    }
    fg_headroom(generated_now())
}

/// Frames generated to each of the title's, by either way of generating.
fn generated_now() -> u32 {
    crate::dlssfg::generated_each().max(slfg_reserved_each())
}

/// Streamline's generated frames as they count here: the count that stays
/// over a pause.
fn slfg_reserved_each() -> u32 {
    crate::slfg::reserved_generated_each()
}

/// Whether Ray Reconstruction holds memory: a feature of it is alive.
fn rr_resident() -> bool {
    crate::dlss::rr_resident()
}

// ---------------------------------------------------------------------------
// The features' own memory, off the copies' limit.

const RR_ROOM: u64 = 512 << 20;
const NR_ROOM: u64 = 768 << 20;
const FG_BASE_ROOM: u64 = 512 << 20;
const FG_EXTRA_FRAME_ROOM: u64 = 128 << 20;
const FRAME_WARP_ROOM: u64 = 256 << 20;

/// What the running features make for themselves outside every pool of the
/// layer (vodka's list and its estimates; nothing for one that is off):
/// Ray Reconstruction, DLSS 5's neural pass, the frames generated to each of
/// the title's, Frame Warp.
pub(super) fn feature_reserve_bytes(rr: bool, nr: bool, generated: u32, frame_warp: bool) -> u64 {
    let mut reserve = 0;
    if rr {
        reserve += RR_ROOM;
    }
    if nr {
        reserve += NR_ROOM;
    }
    if generated > 0 {
        reserve += FG_BASE_ROOM + u64::from((generated - 1).min(2)) * FG_EXTRA_FRAME_ROOM;
    }
    if frame_warp {
        reserve += FRAME_WARP_ROOM;
    }
    reserve
}

/// How the copies leave room for the features (`CMAC_FEATURE_RESERVE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reserve {
    /// `0`: not by the features (the 512 or 768 MiB of a card under 10 GiB
    /// stay as they were).
    Off,
    /// Unset or `1`: under 10 GiB as vodka; from 10 GiB on the features' room is taken
    /// first from what the target leaves above four fifths of the budget, so
    /// a card with room places its copies as before.
    Room,
    /// `vodka`: off four fifths of the budget on every card, as vodka v0.9.0.
    Vodka,
}

pub(super) fn reserve_asked() -> Reserve {
    static ASKED: OnceLock<Reserve> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let reserve = reserve_of(cmac_core::switch::word("CMAC_FEATURE_RESERVE", &["0", "off", "1", "on", "vodka"]));
        if reserve != Reserve::Off {
            tracing::info!(
                ?reserve,
                "card memory: copies on the card leave room for Ray Reconstruction, DLSS 5, frame generation and Frame \
                 Warp while they run (CMAC_FEATURE_RESERVE)"
            );
        }
        reserve
    })
}

pub(super) fn reserve_of(word: Option<&str>) -> Reserve {
    match word {
        Some("0" | "off") => Reserve::Off,
        Some("vodka") => Reserve::Vodka,
        _ => Reserve::Room,
    }
}

/// [`feature_reserve_bytes`] of what runs now.
pub(super) fn features_now() -> u64 {
    feature_reserve_bytes(
        rr_resident(),
        crate::dlss::nr::reserve_active(),
        generated_now(),
        crate::framewarp::active(),
    )
}

/// The use copies placed on the card may bring it to on a budget of `budget`
/// bytes while the features hold `features` and the target leaves `headroom`
/// for frame generation: never under half the budget. `plain` is the limit
/// without this module, which is the answer with [`Reserve::Off`].
pub(super) fn feature_cap(reserve: Reserve, budget: u64, features: u64, headroom: u64, plain: u64) -> u64 {
    let four_fifths = budget / 10 * 8;
    let cap = match reserve {
        Reserve::Off => return plain,
        // `plain` has the least room of a card under 10 GiB off already.
        _ if budget < SHARE_UNDER => four_fifths.saturating_sub(features).min(plain),
        Reserve::Room => four_fifths.min(target_for(budget, headroom).saturating_sub(features)),
        Reserve::Vodka => four_fifths.saturating_sub(features),
    };
    cap.max(budget / 2)
}

// ---------------------------------------------------------------------------
// The kept mip textures' look at the card.

/// `CMAC_KEPT_FOLLOW` (on): see the module comment. (vodka 7b6aca2, efeaa2a.)
pub(crate) fn kept_follow() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    asked(&ON, "CMAC_KEPT_FOLLOW", "the kept mip textures go by every look at the card, before frame generation's room")
}

/// Looks taken since the start ([`super::look`]); apart from the count of the
/// minute line, which starts again with each line.
static SAMPLE: AtomicU64 = AtomicU64::new(0);

pub(super) fn sampled() {
    SAMPLE.fetch_add(1, Relaxed);
}

/// The number of the last look: tells a new one apart with no lock.
pub(crate) fn sample_id() -> u64 {
    SAMPLE.load(Relaxed)
}
