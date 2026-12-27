//! **np-keptlive (2026-12-27): the kept mip textures' 4096 MiB ceiling, live by the card's room.**
//!
//! `CMAC_AMD_KEPT_MIPS_DEFAULT` ([`super::kept_default`]) picks the store's 4096 MiB ceiling once a
//! session, from the card's size. On the C4 flights that ceiling held about 4.0 GB more of the
//! card (used 14528 -> 18543 MB) while Windows' budget fell 23748 -> 22103 MB, so the room left
//! fell from about 9.2 to about 3.5 GB (`research/speed-plan/exec/c4-full.md`). Another program,
//! or a heavier scene, can take that room.
//!
//! `CMAC_AMD_KEPT_MIPS_LIVE` (off by default; AMD cards only, [`super::super::Switch`]; it acts
//! only where the default chose its ceiling, and `CMAC_KEPT_MIPS_MB` still wins): at each budget
//! look of the store (`crate::mips` `Store::trim`) the free budget is the target less what is used
//! less the reserve (`crate::cardmem` `Figures`). While it is under [`MARGIN_MB`] the store is held
//! to the old ceiling (the one `kept_limit` gives with no cap: a twenty-fourth of the target, 128 to
//! 512 MiB); once it is [`MARGIN_MB`] + [`HYSTERESIS_MB`] or more, to the default's 4096 MiB
//! again. It never flips more than once in [`HOLD_LOOKS`] looks.
//!
//! Why these numbers (read in code, `crate::cardmem`; figures from c4-full.md): with the 4096 MiB
//! ceiling at budget 22103 MB and used 18543 MB the target is 22103 - 22103/32 = 21413 MB, the
//! reserve 1024 MB (a sixteenth, at most 1 GiB), so about 1846 MB is free (about 1460 MB with one
//! generated frame's 384 MB of burst room). A margin of 1024 MiB stays under that, so the measured
//! steady state keeps the larger ceiling, and it flips only once the room has shrunk by about
//! another gigabyte. Going back to the old ceiling frees at most 4096 - 512 = 3584 MiB of kept
//! textures; a hysteresis of 4096 MiB is more than that, so the room the drop itself frees
//! (margin + 3584 < margin + 4096) cannot flip it straight back: only room made elsewhere does.
//! The hold (120 looks, about 2 s at 60 fps; a look is at most once a frame) keeps a scene that
//! sits on a threshold from flipping each frame. Between flips the budget's own trim
//! (`Store::trim`'s loop) still drops what the budget asks for, as before.
//!
//! Black box: event 758 `amd.kept_mips_live` at each flip (aux 1 to the old ceiling, 2 to the
//! default's; the free budget in MB, the ceiling chosen in bytes, the looks since the last flip,
//! the flips so far), the log line `kept-mip cap live: ...` with it, and the meta
//! `amd.kept_mips_live` (the margin, the hysteresis and the hold) once, at the first look while on.
//! Off (unset), on any other card, or where the default did not choose its ceiling, nothing runs.

use std::sync::Mutex;

use super::super::Switch;

/// The switch (AMD cards only; off by default).
pub(crate) static SWITCH: Switch = Switch::new("CMAC_AMD_KEPT_MIPS_LIVE");

/// `amd.kept_mips_live` (the registry's spare 758), at each flip.
pub const EV_KEPT_LIVE: u16 = 758;

/// Under this much free budget the store takes the old ceiling.
pub(crate) const MARGIN_MB: u64 = 1024;
/// The default's ceiling again at [`MARGIN_MB`] + this much free budget or more.
pub(crate) const HYSTERESIS_MB: u64 = 4096;
/// The fewest looks between two flips.
pub(crate) const HOLD_LOOKS: u32 = 120;

/// The live choice between looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Live {
    /// The old ceiling is in force.
    pub(crate) old: bool,
    /// Looks since the last flip (saturating; [`HOLD_LOOKS`] at the start, so the first flip is
    /// not held).
    pub(crate) since: u32,
    /// Flips so far.
    pub(crate) flips: u32,
}

impl Live {
    /// The start: the default's ceiling, no flip held.
    pub(crate) const START: Live = Live { old: false, since: HOLD_LOOKS, flips: 0 };
}

/// A flip one look made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flip {
    /// To the old ceiling (the free budget under the margin).
    ToOld,
    /// To the default's ceiling (the free budget at margin + hysteresis or more).
    ToDefault,
}

/// One budget look, pure: `free` the free budget in bytes. Returns the flip it made (with the
/// looks the state had held since the last), if any.
pub(crate) fn look(s: &mut Live, free: u64) -> Option<(Flip, u32)> {
    s.since = s.since.saturating_add(1);
    let free_mb = free >> 20;
    let want_old = if s.old { free_mb < MARGIN_MB + HYSTERESIS_MB } else { free_mb < MARGIN_MB };
    if want_old == s.old || s.since < HOLD_LOOKS {
        return None;
    }
    let held = s.since;
    s.old = want_old;
    s.since = 0;
    s.flips = s.flips.saturating_add(1);
    Some((if want_old { Flip::ToOld } else { Flip::ToDefault }, held))
}

/// The state, and whether the meta was said (taken only while on, once a look).
static STATE: Mutex<(Live, bool)> = Mutex::new((Live::START, false));

/// The ceiling for `crate::mips` `Store::trim`: `default` is what [`super::kept_default::cap`]
/// gave. Unchanged unless the switch is on and the default chose its ceiling; then the default's
/// ceiling, or `None` (the old ceiling) while the free budget is short. `free` is the free budget
/// in bytes and `old` the old ceiling (for the event), each read only while on.
pub(crate) fn ceiling(default: Option<u64>, free: impl FnOnce() -> u64, old: impl FnOnce() -> Option<u64>) -> Option<u64> {
    let cap = default?;
    if !SWITCH.on() {
        return Some(cap);
    }
    let free = free();
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if !state.1 {
        state.1 = true;
        let text = meta_text();
        tracing::info!("{text}");
        mudskipper_blackbox::set_meta("amd.kept_mips_live", &text);
    }
    if let Some((flip, held)) = look(&mut state.0, free) {
        let chosen = match flip {
            Flip::ToOld => old().unwrap_or(0),
            Flip::ToDefault => cap,
        };
        tracing::info!("{}", flip_text(flip, free, chosen, held));
        let aux = match flip {
            Flip::ToOld => 1,
            Flip::ToDefault => 2,
        };
        super::super::event(EV_KEPT_LIVE, aux, [free >> 20, chosen, u64::from(held), u64::from(state.0.flips)]);
    }
    if state.0.old { None } else { Some(cap) }
}

/// The meta's text and its log line.
fn meta_text() -> String {
    format!(
        "kept-mip cap live: the old ceiling under {MARGIN_MB} MiB of free budget, the default's again at {} MiB (hysteresis {HYSTERESIS_MB} MiB), at most one flip in {HOLD_LOOKS} looks (CMAC_AMD_KEPT_MIPS_LIVE)",
        MARGIN_MB + HYSTERESIS_MB
    )
}

/// A flip's log line.
fn flip_text(flip: Flip, free: u64, chosen: u64, held: u32) -> String {
    let to = match flip {
        Flip::ToOld => "the old ceiling",
        Flip::ToDefault => "the default's ceiling",
    };
    format!("kept-mip cap live: {to}, {} MB, at {} MB free ({held} looks since the last flip)", chosen >> 20, free >> 20)
}

#[cfg(test)]
mod tests {
    use super::super::super::test_card;
    use super::*;

    const MB: u64 = 1 << 20;

    /// Runs `n` looks at `free` MiB; the flips made.
    fn looks(s: &mut Live, free_mb: u64, n: u32) -> Vec<(Flip, u32)> {
        (0..n).filter_map(|_| look(s, free_mb * MB)).collect()
    }

    /// The first look under the margin flips at once (no flip to hold it); at the margin it does not.
    #[test]
    fn under_the_margin_flips_to_the_old_ceiling() {
        let mut s = Live::START;
        assert_eq!(look(&mut s, MARGIN_MB * MB), None, "at the margin: stays");
        assert_eq!(look(&mut s, 1846 * MB), None, "c4's steady state with the cap: stays");
        assert!(!s.old);
        assert_eq!(look(&mut s, MARGIN_MB * MB - 1), Some((Flip::ToOld, HOLD_LOOKS + 3)));
        assert_eq!(s, Live { old: true, since: 0, flips: 1 });
    }

    /// Back to the default's ceiling only at margin + hysteresis: what the drop itself frees (at
    /// most 3584 MiB over the margin) does not reach it.
    #[test]
    fn back_only_at_margin_plus_hysteresis() {
        let mut s = Live { old: true, since: HOLD_LOOKS, flips: 1 };
        assert_eq!(look(&mut s, (MARGIN_MB + 4096 - 512) * MB), None, "the drop's own room: stays old");
        assert_eq!(look(&mut s, MARGIN_MB * MB), None);
        assert_eq!(look(&mut s, (MARGIN_MB + HYSTERESIS_MB) * MB - MB), None, "a MiB short");
        assert!(s.old);
        assert_eq!(look(&mut s, (MARGIN_MB + HYSTERESIS_MB) * MB), Some((Flip::ToDefault, HOLD_LOOKS + 4)));
        assert_eq!(s, Live { old: false, since: 0, flips: 2 });
    }

    /// No two flips within the hold: a room that swings each look flips once per hold, at most.
    #[test]
    fn the_hold_spaces_the_flips() {
        let mut s = Live::START;
        assert_eq!(looks(&mut s, 0, 1), vec![(Flip::ToOld, HOLD_LOOKS + 1)]);
        assert_eq!(looks(&mut s, 9000, HOLD_LOOKS - 1), vec![], "held");
        assert_eq!(looks(&mut s, 9000, 1), vec![(Flip::ToDefault, HOLD_LOOKS)], "the hold's last look");
        assert_eq!(looks(&mut s, 0, HOLD_LOOKS - 1), vec![]);
        assert_eq!(looks(&mut s, 0, 1), vec![(Flip::ToOld, HOLD_LOOKS)]);
        // Swinging every look for ten holds: one flip a hold.
        let mut flips = 0;
        for i in 0..10 * HOLD_LOOKS {
            flips += usize::from(look(&mut s, if i % 2 == 0 { 0 } else { 9000 * MB }).is_some());
        }
        assert!(flips <= 10, "{flips} flips in ten holds");
        assert_eq!(s.flips, 3 + flips as u32);
    }

    /// Between the thresholds nothing flips, whichever ceiling is in force.
    #[test]
    fn between_the_thresholds_it_stays() {
        for old in [false, true] {
            let mut s = Live { old, since: HOLD_LOOKS, flips: 0 };
            assert_eq!(looks(&mut s, 3000, 5 * HOLD_LOOKS), vec![], "old {old}");
            assert_eq!(s.old, old);
        }
    }

    /// Off (unset in tests), on any card, or with no default ceiling, the ceiling is the one given,
    /// and neither figure is read.
    #[test]
    fn off_or_without_the_default_nothing_changes() {
        for amd in [false, true] {
            test_card(amd, || {
                assert!(!SWITCH.on(), "off by default");
                let unread = || -> u64 { panic!("free read while off") };
                let old = || -> Option<u64> { panic!("old read while off") };
                assert_eq!(ceiling(Some(4096 * MB), unread, old), Some(4096 * MB));
                assert_eq!(ceiling(None, unread, old), None);
            });
        }
    }

    #[test]
    fn the_lines_name_the_numbers() {
        assert!(meta_text().contains("under 1024 MiB"));
        assert!(meta_text().contains("at 5120 MiB (hysteresis 4096 MiB)"));
        assert_eq!(
            flip_text(Flip::ToOld, 900 * MB, 512 * MB, 130),
            "kept-mip cap live: the old ceiling, 512 MB, at 900 MB free (130 looks since the last flip)"
        );
    }
}
