//! `CMAC_RT_BARRIER_FOLD` (lane idle-barriers, 2026-12-23; part (a) of the idle-gap plan's M4):
//! the global unordered access barrier [`super::give_sizes`] ends with is left out where it can
//! order nothing more. AMD cards alone: on an NVIDIA card every value is off and the barriers
//! are as before.
//!
//! A ray-tracing build call ([`super::record_jobs`]) records its builds, then one barrier call
//! over what they wrote and read ([`super::scoped::Order::barriers`]: the global unordered access
//! barrier, or one per buffer with `CMAC_RT_SCOPED_BARRIERS`), then `give_sizes`. Without a
//! post-build buffer (no structure of the call asked for its compacted size, or the buffer could
//! not be made) `give_sizes` records no command at all (each ask is counted and skipped) and only
//! its trailing global barrier.
//!
//! Values:
//! - unset, `1`, `on`: **exact**. Left out where there is no post-build buffer and the barrier call
//!   just before it already held the global barrier. Two global unordered access barriers with no
//!   command between them: D3D12 orders by the first every unordered access before it against
//!   every one after it, so the second orders nothing (DirectX-Specs, "UAV barriers": a NULL
//!   resource "indicates that any UAV access could require the barrier"). Same results on every
//!   card by the rules. On AMD cards `CMAC_RT_SCOPED_BARRIERS` is off (the launcher holds it back
//!   there, `NOT_YET_ON_AMD`), so the barrier before is the global one on every call and this case
//!   fires on every call without a post-build buffer (the counts should show `globals` equal to the
//!   barrier calls). Where that switch is on the barrier before is global only past 32 buffers or
//!   with none known; the counts (`barriers ours:` line, `rt_build_barriers` events) say how often.
//!
//! **Part (b)** (R1 of the idle-2 plan, lane idle2-rtbar; value `post`, and with `named`): with a post-build
//! buffer, `give_sizes` began with a call of the buffer's transition to a copy's source and a
//! global barrier, right behind the call after the builds with nothing between. Where that call
//! held the global barrier, the transition goes into it and `give_sizes`' own call is left out
//! ([`folds_post`]): the same barriers in the same place, one call fewer. Counted with the trailing
//! ones left out. Not counted as a gain (most likely ~0: the second wait finds the card idle).
//! Off by default; becomes part of exact (the default) if one standing run with `post` on AMD
//! shows the same pictures and no lost card, else the value is removed.
//! - `named`: also left out where the barrier before named the call's buffers one by one. Every
//!   unordered access of the call (the structures, the layer's and the title's scratch, the
//!   inputs that shaders can write, the positions pool, the counters) is named there, so the
//!   call's own work is ordered the same. What the trailing global barrier also ordered, by
//!   accident, is the title's own unordered work recorded before the call against the title's
//!   work after it: that is the title's barriers' to order (as every other title command's), and
//!   by D3D12's rules nothing else needs it, but it is not proven for this title on the card.
//!   Off unless asked for.
//! - `0`, `off`: never (as before).
//!
//! Becomes default or removed: off by default again (2026-12-24): a standing off/on pair showed
//! no measurable gain (48.2-50.7 fps baselines, 48.9 with it off). Removed with its code if the
//! next idle round finds no use for it; `1` turns exact on (AMD only) for testing.
//! The switch is removed with its `0` once a standing run and the owner's next drive on AMD show
//! no lost card and no change in the pictures; `named` becomes the AMD default if a standing run
//! with it shows the same pictures and the counts show it fires (≥1 a call), else it is removed.
//! Worth under 0.1 ms a frame by the plan's estimate: not counted as a gain.

use std::sync::OnceLock;

/// What the switch allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fold {
    Off,
    /// Behind a barrier call that held the global barrier.
    Exact,
    /// As `Exact`, and part (b).
    Post,
    /// Also behind one that named the call's buffers.
    Named,
}

/// The switch's value for a card (`amd`): off on any other card's.
pub(super) fn parse(value: Option<&str>, amd: bool) -> Fold {
    if !amd {
        return Fold::Off;
    }
    match value.map(|v| v.trim().to_ascii_lowercase()) {
        None => Fold::Off,
        Some(v) => match v.as_str() {
            "0" | "off" | "false" | "no" => Fold::Off,
            "named" => Fold::Named,
            "post" => Fold::Post,
            _ => Fold::Exact,
        },
    }
}

/// `CMAC_RT_BARRIER_FOLD`, read once (after the host device is made: the first build call).
pub(super) fn fold() -> Fold {
    static FOLD: OnceLock<Fold> = OnceLock::new();
    *FOLD.get_or_init(|| {
        let fold = parse(std::env::var("CMAC_RT_BARRIER_FOLD").ok().as_deref(), crate::hwinfo::amd_card());
        tracing::info!("host ray tracing: the build calls' trailing barrier left out where it orders nothing: {fold:?} (CMAC_RT_BARRIER_FOLD)");
        fold
    })
}

/// Whether `give_sizes`' trailing global barrier is left out: `post` whether the call has a
/// post-build buffer, `before_global` whether the barrier call before it held the global barrier.
pub(super) fn skips(fold: Fold, post: bool, before_global: bool) -> bool {
    !post
        && match fold {
            Fold::Off => false,
            Fold::Exact | Fold::Post => before_global,
            Fold::Named => true,
        }
}

/// Part (b): whether the post-build buffer's transition goes into the barrier call after the
/// builds, which held the global barrier (`after_global`), and `give_sizes` records no call of its
/// own for it. With `post` or `named`; off on another card than AMD's.
pub(super) fn folds_post(fold: Fold, after_global: bool) -> bool {
    matches!(fold, Fold::Post | Fold::Named) && after_global
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_b_moves_the_transition_only_behind_a_global_barrier() {
        assert_eq!(parse(Some("post"), true), Fold::Post);
        assert_eq!(parse(Some("post"), false), Fold::Off);
        assert!(folds_post(Fold::Post, true));
        assert!(folds_post(Fold::Named, true));
        assert!(!folds_post(Fold::Post, false));
        // (Not by default.)
        assert!(!folds_post(Fold::Exact, true));
        assert!(!folds_post(Fold::Off, true));
        assert!(skips(Fold::Post, false, true));
        assert!(!skips(Fold::Post, false, false));
    }

    #[test]
    fn the_switch_is_off_on_other_cards_and_off_by_default_on_amd() {
        assert_eq!(parse(None, false), Fold::Off);
        assert_eq!(parse(Some("named"), false), Fold::Off);
        assert_eq!(parse(None, true), Fold::Off);
        assert_eq!(parse(Some("1"), true), Fold::Exact);
        assert_eq!(parse(Some(" Named "), true), Fold::Named);
        assert_eq!(parse(Some("0"), true), Fold::Off);
        assert_eq!(parse(Some("off"), true), Fold::Off);
    }

    #[test]
    fn only_a_call_without_a_post_build_buffer_loses_its_trailing_barrier() {
        for fold in [Fold::Off, Fold::Exact, Fold::Named] {
            assert!(!skips(fold, true, true), "{fold:?}");
        }
        assert!(!skips(Fold::Off, false, true));
        assert!(skips(Fold::Exact, false, true));
        assert!(!skips(Fold::Exact, false, false));
        assert!(skips(Fold::Named, false, false));
    }
}
