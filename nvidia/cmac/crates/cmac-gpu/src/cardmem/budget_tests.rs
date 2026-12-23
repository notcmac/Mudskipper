//! Tests of the one card memory budget (card-memory, 2026-12-22): what
//! vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later; `crates/larp-gpu/src/cardmem.rs`,
//! commits 7b6aca2, 2d9c4a5, 635b010, 5347af8, efeaa2a) and LARP More Better
//! v0.8.1 (82a3657, GPL-3.0-or-later; `crates/larp-gpu/src/cardmem.rs`) brought,
//! with the sources' own tests where they fit, and the decisions on the
//! owner's card by the figures of the owner's play logs.

use std::sync::OnceLock;

use super::room::usable;
use super::*;

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;
/// What the system gives a card of 8 GB, about.
const EIGHT_GB_BUDGET: u64 = 71 * GIB / 10;

/// The owner's card (RTX 5070 Ti, 16 GB; 2560x1440, DLSS, Ray Reconstruction,
/// frame generation 2x) as the play logs have it, in MB: the use and the
/// budget of one "card memory by pool" line each. 649 such lines in 33
/// sessions were read (2026-12-22 20:04); these are the highest use of all
/// (session 2026-12-20 21:39), the two tightest lines of the 113 minute
/// session of 2026-12-22 01:14, and the highest of test build 2.
pub(super) const OWNER_SEEN: [(u64, u64); 5] =
    [(11_873, 14_558), (10_903, 13_756), (10_748, 13_520), (11_041, 15_227), (10_921, 15_227)];
/// Not seen together: the highest use of all against the lowest budget of
/// all. What holds here holds for every line of the logs.
pub(super) const OWNER_WORST_MIX: (u64, u64) = (11_873, 13_299);

pub(super) fn card(used_mb: u64, budget_mb: u64) -> Figures {
    Figures { budget: budget_mb * MIB, system: budget_mb * MIB, used: used_mb * MIB }
}

// ---------------------------------------------------------------------------
// Piece 1: a budget of zero is not known (vodka 7b6aca2; larp-more-better v0.8.1).

#[test]
fn a_budget_of_zero_is_not_known_and_a_real_one_is() {
    let zero = Figures { budget: 0, system: 0, used: GIB };
    assert!(usable(Some(zero), true).is_none());
    assert!(usable(None, true).is_none());
    assert_eq!(usable(Some(card(900, 7_270)), true).map(|f| f.budget), Some(7_270 * MIB));
    // `CMAC_BUDGET_ZERO_UNKNOWN=0`: as before, zero is a budget.
    assert_eq!(usable(Some(zero), false).map(|f| f.budget), Some(0));
    assert!(usable(None, false).is_none());
}

// After vodka 7b6aca2's `cached_tight_budget`: the answer kept for the run
// waits for a budget that is one.
#[test]
fn the_first_real_budget_decides_for_the_run_not_a_zero_before_it() {
    let zero = Figures { budget: 0, system: 0, used: GIB };
    let kept = OnceLock::new();
    assert!(!cached_tight_budget(&kept, || None, true));
    assert!(!cached_tight_budget(&kept, || Some(zero), true));
    assert_eq!(kept.get(), None, "nothing is kept from a budget of zero");
    assert!(!cached_tight_budget(&kept, || Some(card(1_315, 15_227)), true));
    assert_eq!(kept.get(), Some(&false));
    // Kept: a later, lower budget does not change it, and is not asked for.
    assert!(!cached_tight_budget(&kept, || panic!("kept for the run"), true));

    let small = OnceLock::new();
    assert!(cached_tight_budget(&small, || Some(Figures { budget: EIGHT_GB_BUDGET, system: EIGHT_GB_BUDGET, used: 0 }), true));
    assert_eq!(small.get(), Some(&true));

    // `CMAC_BUDGET_ZERO_UNKNOWN=0`: the fault as it was. A zero at the first look said
    // "under 10 GB" for the run, on any card.
    let before = OnceLock::new();
    assert!(cached_tight_budget(&before, || Some(zero), false));
    assert!(cached_tight_budget(&before, || Some(card(1_315, 15_227)), false));
}

#[test]
fn piece_1_changes_nothing_on_the_owners_card() {
    for (used, budget) in OWNER_SEEN.into_iter().chain([OWNER_WORST_MIX]) {
        let f = card(used, budget);
        for zero_unknown in [true, false] {
            let seen = usable(Some(f), zero_unknown).expect("a real budget");
            assert_eq!((seen.budget, seen.used), (f.budget, f.used));
            let kept = OnceLock::new();
            assert!(!cached_tight_budget(&kept, || Some(f), zero_unknown), "{used} of {budget} MB: not a small card");
        }
    }
}
