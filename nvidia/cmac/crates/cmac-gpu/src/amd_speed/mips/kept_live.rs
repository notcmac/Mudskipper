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
//! look of the store (`crate::mips` `Store::trim`) the room is the free budget (the target less
//! what is used less the reserve, `crate::cardmem` `Figures`) plus the free pieces of the host
//! textures' heaps (the holes the budget loop credits, `CMAC_KEPT_HOLES`). While the room is under
//! [`MARGIN_MB`] the store is held to the old ceiling (the one `kept_limit` gives with no cap: a
//! twenty-fourth of the target, 128 to 512 MiB); once it is [`MARGIN_MB`] + [`HYSTERESIS_MB`] or
//! more, to the default's 4096 MiB again. It never flips twice within [`HOLD_MS`].
//!
//! Why the holes count (2026-12-27 review; read in code, `crate::texheap::bytes`): a heap goes back
//! to the system only when it is empty, so letting kept textures go turns them into holes and, as
//! a rule, does not lower the card's memory in use. With the free budget alone the store, once
//! dropped, would seldom see the room to come back. Counted with the holes, the drop's own effect
//! is known: it turns at most 4096 - 512 = 3584 MiB of kept textures into holes.
//!
//! Why these numbers (read in code, `crate::cardmem`; figures from c4-full.md): with the 4096 MiB
//! ceiling at budget 22103 MB and used 18543 MB the target is 22103 - 22103/32 = 21413 MB, the
//! reserve 1024 MB (a sixteenth, at most 1 GiB), so about 1846 MB is free before any holes. The
//! store's target is the one without frame generation's burst room while `CMAC_KEPT_FOLLOW` is on
//! (its default, `Store::trim` `base_target`), so frame generation does not change that figure;
//! only with `CMAC_KEPT_FOLLOW=0` does its 384 MB come off. A margin of 1024 MiB stays under it,
//! so the measured steady state keeps the larger ceiling, and it flips only once the room has
//! shrunk by about another gigabyte. A hysteresis of 4096 MiB is more than the 3584 MiB a flip
//! moves either way: the drop raises the room by at most 3584 MiB (holes), so it cannot reach
//! margin + 4096 and flip straight back; going back lets the store grow by at most 3584 MiB (into
//! holes first, then new heaps), so the room stays over the margin and cannot flip straight down.
//! Only room made or taken elsewhere flips it. The hold (2 s, by the clock, so a load's 50 ms
//! looks or a high frame rate do not shorten it) keeps a scene that sits on a threshold from
//! flipping each look. Between flips the budget's own trim (`Store::trim`'s loop) still drops what
//! the budget asks for, as before.
//!
//! Black box: event 758 `amd.kept_mips_live` at each flip (aux 1 to the old ceiling, 2 to the
//! default's; `pack_u32x2(free budget MB, holes MB)`, the ceiling chosen in bytes, the ms since the
//! last flip (or the first look), the flips so far), the log line `kept-mip cap live: ...` with
//! it, and the meta `amd.kept_mips_live` (the margin, the hysteresis and the hold) once, at the
//! first look while on. Set on an AMD card where it cannot act (`CMAC_KEPT_MIPS_MB` set, the
//! default off, `CMAC_KEPT_MIPS_CEILING=0` or a card under 19 GiB), the meta says so and why,
//! once. Off (unset), or on any other card, nothing runs and nothing is said.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use super::super::Switch;
use super::kept_default::{self, Choice};

/// The switch (AMD cards only; off by default).
pub(crate) static SWITCH: Switch = Switch::new("CMAC_AMD_KEPT_MIPS_LIVE");

/// `amd.kept_mips_live` (the registry's spare 758), at each flip.
pub const EV_KEPT_LIVE: u16 = 758;

/// Under this much room the store takes the old ceiling.
pub(crate) const MARGIN_MB: u64 = 1024;
/// The default's ceiling again at [`MARGIN_MB`] + this much room or more.
pub(crate) const HYSTERESIS_MB: u64 = 4096;
/// The least time between two flips, in ms.
pub(crate) const HOLD_MS: u64 = 2000;

/// The room at one look, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Room {
    /// The free budget: the target less what is used less the reserve.
    pub(crate) free: u64,
    /// The free pieces of the host textures' heaps (0 where `CMAC_KEPT_HOLES` credits none).
    pub(crate) holes: u64,
}

impl Room {
    fn total(self) -> u64 {
        self.free.saturating_add(self.holes)
    }
}

/// The live choice between looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Live {
    /// The old ceiling is in force.
    pub(crate) old: bool,
    /// When the last flip was, in ms from the first look (`None`: no flip yet, so the first is
    /// not held).
    pub(crate) last: Option<u64>,
    /// Flips so far.
    pub(crate) flips: u32,
}

impl Live {
    /// The start: the default's ceiling, no flip held.
    pub(crate) const START: Live = Live { old: false, last: None, flips: 0 };
}

/// A flip one look made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flip {
    /// To the old ceiling (the room under the margin).
    ToOld,
    /// To the default's ceiling (the room at margin + hysteresis or more).
    ToDefault,
}

/// One budget look, pure: `room` in bytes, `now` in ms from the first look. Returns the flip it
/// made with the ms since the last flip (or since the first look), if any.
pub(crate) fn look(s: &mut Live, room: u64, now: u64) -> Option<(Flip, u64)> {
    let room_mb = room >> 20;
    let want_old = if s.old { room_mb < MARGIN_MB + HYSTERESIS_MB } else { room_mb < MARGIN_MB };
    if want_old == s.old || s.last.is_some_and(|last| now.saturating_sub(last) < HOLD_MS) {
        return None;
    }
    let held = now.saturating_sub(s.last.unwrap_or(0));
    s.old = want_old;
    s.last = Some(now);
    s.flips = s.flips.saturating_add(1);
    Some((if want_old { Flip::ToOld } else { Flip::ToDefault }, held))
}

/// The live state and whether the meta was said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct State {
    pub(crate) live: Live,
    pub(crate) said: bool,
}

impl State {
    pub(crate) const START: State = State { live: Live::START, said: false };
}

/// A flip, with what goes in its event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Flipped {
    pub(crate) flip: Flip,
    /// The ms since the last flip (or the first look).
    pub(crate) held: u64,
    /// The ceiling it chose, in bytes (0: the old ceiling gave none).
    pub(crate) chosen: u64,
}

/// What one look while on decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Decision {
    /// The ceiling for `kept_limit` (`None`: the old one).
    pub(crate) ceiling: Option<u64>,
    /// The flip this look made, if any.
    pub(crate) flip: Option<Flipped>,
    /// The meta is to be said now (the first look while on).
    pub(crate) say_meta: bool,
}

/// One look while on, pure: `cap` the default's ceiling, `old` the old ceiling (called only on a
/// flip to it).
pub(crate) fn decide(state: &mut State, cap: u64, room: Room, now: u64, old: impl FnOnce() -> Option<u64>) -> Decision {
    let say_meta = !state.said;
    state.said = true;
    let flip = look(&mut state.live, room.total(), now).map(|(flip, held)| Flipped {
        flip,
        held,
        chosen: match flip {
            Flip::ToOld => old().unwrap_or(0),
            Flip::ToDefault => cap,
        },
    });
    Decision { ceiling: if state.live.old { None } else { Some(cap) }, flip, say_meta }
}

/// Why the switch, set, would not act (an AMD card only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Idle {
    /// Not known yet (no host device, or the default has not chosen): ask again.
    NotYet,
    /// Nothing to say: another card, or the default chose its ceiling (the switch acts there).
    Nothing,
    /// It cannot act, for this reason.
    Inactive(&'static str),
}

/// Why it would not act, pure: `amd` the card's maker once the host device is made, `mb_set`
/// whether `CMAC_KEPT_MIPS_MB` gave the ceiling, `default_asked` whether
/// `CMAC_AMD_KEPT_MIPS_DEFAULT` is asked for, `choice` what it chose (if it has).
pub(crate) fn idle(amd: Option<bool>, mb_set: bool, default_asked: bool, choice: Option<Choice>) -> Idle {
    match amd {
        None => return Idle::NotYet,
        Some(false) => return Idle::Nothing,
        Some(true) => {}
    }
    if mb_set {
        return Idle::Inactive("CMAC_KEPT_MIPS_MB is set and wins");
    }
    if !default_asked {
        return Idle::Inactive("CMAC_AMD_KEPT_MIPS_DEFAULT is off");
    }
    match choice {
        None => Idle::NotYet,
        Some(Choice::Cap(_) | Choice::Off) => Idle::Nothing,
        Some(Choice::NoCeiling) => Idle::Inactive("CMAC_KEPT_MIPS_CEILING=0 asks for no ceiling"),
        Some(Choice::SmallCard) => Idle::Inactive("the card is under 19 GiB, so the default chose no ceiling"),
    }
}

/// Whether [`note_idle`] has settled (said, or found nothing to say).
static IDLE_SETTLED: AtomicBool = AtomicBool::new(false);

/// Where the default's ceiling is not in force (`mb_set`: `CMAC_KEPT_MIPS_MB` gave the ceiling):
/// once, on an AMD card with the switch set, the meta says it is inactive and why. One atomic
/// load a look once settled; on any other card it settles at the first look after the device.
pub(crate) fn note_idle(mb_set: bool) {
    if IDLE_SETTLED.load(Ordering::Relaxed) {
        return;
    }
    let amd = crate::host::host_if_initialized().map(crate::host::Host::is_amd);
    let default_asked = amd == Some(true) && kept_default::SWITCH.asked();
    match idle(amd, mb_set, default_asked, kept_default::chosen()) {
        Idle::NotYet => {}
        Idle::Nothing => IDLE_SETTLED.store(true, Ordering::Relaxed),
        Idle::Inactive(why) => {
            if !IDLE_SETTLED.swap(true, Ordering::Relaxed) && SWITCH.asked() {
                let text = idle_text(why);
                tracing::info!("{text}");
                mudskipper_blackbox::set_meta("amd.kept_mips_live", &text);
            }
        }
    }
}

/// The state (taken only while on, once a look).
static STATE: Mutex<State> = Mutex::new(State::START);

/// The first look's time: the clock of the hold.
static EPOCH: OnceLock<Instant> = OnceLock::new();

/// The ceiling for `crate::mips` `Store::trim` where `CMAC_KEPT_MIPS_MB` is not set: `default` is
/// what [`super::kept_default::cap`] gave. Unchanged unless the switch is on and the default chose
/// its ceiling; then the default's ceiling, or `None` (the old ceiling) while the room is short.
/// `room` and `old` (the old ceiling, for the event) are each read only while on.
pub(crate) fn ceiling(default: Option<u64>, room: impl FnOnce() -> Room, old: impl FnOnce() -> Option<u64>) -> Option<u64> {
    let Some(cap) = default else {
        note_idle(false);
        return None;
    };
    if !SWITCH.on() {
        return Some(cap);
    }
    let room = room();
    let now = u64::try_from(EPOCH.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX);
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let d = decide(&mut state, cap, room, now, old);
    if d.say_meta {
        let text = meta_text();
        tracing::info!("{text}");
        mudskipper_blackbox::set_meta("amd.kept_mips_live", &text);
    }
    if let Some(f) = d.flip {
        tracing::info!("{}", flip_text(f, room));
        let aux = match f.flip {
            Flip::ToOld => 1,
            Flip::ToDefault => 2,
        };
        let rooms = mudskipper_blackbox::payload::pack_u32x2(room.free >> 20, room.holes >> 20);
        super::super::event(EV_KEPT_LIVE, aux, [rooms, f.chosen, f.held, u64::from(state.live.flips)]);
    }
    d.ceiling
}

/// The meta's text and its log line.
fn meta_text() -> String {
    format!(
        "kept-mip cap live: the old ceiling under {MARGIN_MB} MiB of room (free budget + heap holes), the default's again at {} MiB (hysteresis {HYSTERESIS_MB} MiB), at most one flip in {HOLD_MS} ms (CMAC_AMD_KEPT_MIPS_LIVE)",
        MARGIN_MB + HYSTERESIS_MB
    )
}

/// The meta's text where it cannot act.
fn idle_text(why: &str) -> String {
    format!("kept-mip cap live: set but inactive, {why} (CMAC_AMD_KEPT_MIPS_LIVE)")
}

/// A flip's log line.
fn flip_text(f: Flipped, room: Room) -> String {
    let to = match f.flip {
        Flip::ToOld => "the old ceiling",
        Flip::ToDefault => "the default's ceiling",
    };
    format!(
        "kept-mip cap live: {to}, {} MB, at {} MB free + {} MB holes ({} ms since the last flip)",
        f.chosen >> 20,
        room.free >> 20,
        room.holes >> 20,
        f.held
    )
}

#[cfg(test)]
mod tests {
    use super::super::super::test_card;
    use super::*;

    const MB: u64 = 1 << 20;
    const CAP: u64 = 4096 * MB;

    fn room(free_mb: u64, holes_mb: u64) -> Room {
        Room { free: free_mb * MB, holes: holes_mb * MB }
    }

    /// The first look under the margin flips at once (no flip to hold it); at the margin it does not.
    #[test]
    fn under_the_margin_flips_to_the_old_ceiling() {
        let mut s = Live::START;
        assert_eq!(look(&mut s, MARGIN_MB * MB, 10), None, "at the margin: stays");
        assert_eq!(look(&mut s, 1846 * MB, 20), None, "c4's steady state with the cap: stays");
        assert!(!s.old);
        assert_eq!(look(&mut s, MARGIN_MB * MB - 1, 30), Some((Flip::ToOld, 30)));
        assert_eq!(s, Live { old: true, last: Some(30), flips: 1 });
    }

    /// Back to the default's ceiling only at margin + hysteresis: what the drop itself turns into
    /// holes (at most 3584 MiB over the margin) does not reach it.
    #[test]
    fn back_only_at_margin_plus_hysteresis() {
        let mut s = Live { old: true, last: Some(0), flips: 1 };
        let t = HOLD_MS;
        assert_eq!(look(&mut s, (MARGIN_MB - 1 + 4096 - 512) * MB, t), None, "the drop's own holes: stays old");
        assert_eq!(look(&mut s, MARGIN_MB * MB, t + 1), None);
        assert_eq!(look(&mut s, (MARGIN_MB + HYSTERESIS_MB) * MB - MB, t + 2), None, "a MiB short");
        assert!(s.old);
        assert_eq!(look(&mut s, (MARGIN_MB + HYSTERESIS_MB) * MB, t + 3), Some((Flip::ToDefault, t + 3)));
        assert_eq!(s, Live { old: false, last: Some(t + 3), flips: 2 });
        // Going back lets the store grow by at most 3584 MiB: the room stays over the margin.
        assert_eq!(look(&mut s, (MARGIN_MB + HYSTERESIS_MB - 3584) * MB, 2 * t + 10), None, "regrown: stays");
    }

    /// No two flips within the hold, by the clock: a room that swings each look flips exactly once
    /// a hold.
    #[test]
    fn the_hold_spaces_the_flips() {
        let mut s = Live::START;
        assert_eq!(look(&mut s, 0, 5), Some((Flip::ToOld, 5)));
        assert_eq!(look(&mut s, 9000 * MB, 5 + HOLD_MS - 1), None, "held");
        assert_eq!(look(&mut s, 9000 * MB, 5 + HOLD_MS), Some((Flip::ToDefault, HOLD_MS)), "the hold's end");
        assert_eq!(look(&mut s, 0, 5 + HOLD_MS + 1), None, "held again");
        // Many looks a millisecond apart (a load's or a fast frame rate's) do not shorten it.
        let t0 = 5 + 2 * HOLD_MS;
        assert_eq!(look(&mut s, 0, t0), Some((Flip::ToOld, HOLD_MS)));
        assert_eq!(s.flips, 3);
        // Swinging every look, 16 ms apart, for ten holds: the hold is 125 looks, and the 125th
        // look's room is always the other way (125 is odd), so exactly one flip each 125 looks.
        assert_eq!(HOLD_MS % 16, 0);
        let per_hold = HOLD_MS / 16;
        let mut flips = vec![];
        for j in 1..=10 * per_hold {
            let r = if j % 2 == 0 { 0 } else { 9000 * MB };
            if let Some(f) = look(&mut s, r, t0 + 16 * j) {
                flips.push((j, f));
            }
        }
        assert_eq!(flips.len(), 10);
        for (i, (j, (flip, held))) in flips.iter().enumerate() {
            let i = i as u64 + 1;
            assert_eq!(*j, i * per_hold);
            assert_eq!(*held, HOLD_MS);
            assert_eq!(*flip, if i % 2 == 1 { Flip::ToDefault } else { Flip::ToOld });
        }
        assert_eq!(s.flips, 13);
    }

    /// Between the thresholds nothing flips, whichever ceiling is in force.
    #[test]
    fn between_the_thresholds_it_stays() {
        for old in [false, true] {
            let mut s = Live { old, last: None, flips: 0 };
            for t in 0..500 {
                assert_eq!(look(&mut s, 3000 * MB, t * 100), None, "old {old}");
            }
            assert_eq!(s.old, old);
        }
    }

    /// The holes count: a short free budget with the heaps' free pieces enough is not short.
    #[test]
    fn the_holes_count_as_room() {
        let mut s = Live::START;
        assert_eq!(look(&mut s, room(200, 900).total(), 0), None, "200 free + 900 holes");
        let mut s = Live { old: true, last: None, flips: 1 };
        assert_eq!(look(&mut s, room(600, 4600).total(), 0), Some((Flip::ToDefault, 0)), "600 free + 4600 holes");
        assert_eq!(Room { free: u64::MAX, holes: 1 }.total(), u64::MAX);
    }

    /// The on path: the ceiling follows the state, the old ceiling is read only on a flip to it,
    /// the meta is said once.
    #[test]
    fn decide_gives_the_ceiling_and_says_the_meta_once() {
        let mut st = State::START;
        let unread = || -> Option<u64> { panic!("old read without a flip to it") };
        let d = decide(&mut st, CAP, room(1846, 0), 0, unread);
        assert_eq!(d, Decision { ceiling: Some(CAP), flip: None, say_meta: true });
        let d = decide(&mut st, CAP, room(500, 100), 10, || Some(512 * MB));
        assert_eq!(
            d,
            Decision { ceiling: None, flip: Some(Flipped { flip: Flip::ToOld, held: 10, chosen: 512 * MB }), say_meta: false }
        );
        let d = decide(&mut st, CAP, room(500, 100), 20, unread);
        assert_eq!(d, Decision { ceiling: None, flip: None, say_meta: false }, "old stays in force");
        let d = decide(&mut st, CAP, room(9000, 0), 20 + HOLD_MS, unread);
        assert_eq!(
            d,
            Decision { ceiling: Some(CAP), flip: Some(Flipped { flip: Flip::ToDefault, held: HOLD_MS + 10, chosen: CAP }), say_meta: false }
        );
        assert_eq!(st.live.flips, 2);
        // The old ceiling giving none is said as 0.
        let mut st = State::START;
        let d = decide(&mut st, CAP, room(0, 0), 0, || None);
        assert_eq!(d.flip.map(|f| f.chosen), Some(0));
        assert_eq!(d.ceiling, None);
    }

    /// Why it would not act, on an AMD card only, and nothing until the card and the choice are known.
    #[test]
    fn idle_says_why_only_on_an_amd_card() {
        for mb in [false, true] {
            for asked in [false, true] {
                for c in [None, Some(Choice::Off), Some(Choice::SmallCard), Some(Choice::Cap(CAP))] {
                    assert_eq!(idle(Some(false), mb, asked, c), Idle::Nothing, "another card");
                    assert_eq!(idle(None, mb, asked, c), Idle::NotYet, "no device yet");
                }
            }
        }
        assert!(matches!(idle(Some(true), true, true, Some(Choice::Cap(CAP))), Idle::Inactive(w) if w.contains("CMAC_KEPT_MIPS_MB")));
        assert!(matches!(idle(Some(true), false, false, None), Idle::Inactive(w) if w.contains("DEFAULT is off")));
        assert!(matches!(idle(Some(true), false, true, Some(Choice::NoCeiling)), Idle::Inactive(w) if w.contains("CEILING=0")));
        assert!(matches!(idle(Some(true), false, true, Some(Choice::SmallCard)), Idle::Inactive(w) if w.contains("19 GiB")));
        assert_eq!(idle(Some(true), false, true, Some(Choice::Cap(CAP))), Idle::Nothing, "acting");
        assert_eq!(idle(Some(true), false, true, None), Idle::NotYet, "not chosen yet");
    }

    /// Off (unset in tests), on any card, or with no default ceiling, the ceiling is the one given,
    /// and neither figure is read.
    #[test]
    fn off_or_without_the_default_nothing_changes() {
        for amd in [false, true] {
            test_card(amd, || {
                // Unset it is an AMD default (2026-12-27): on exactly on an AMD card, so only another
                // card's run is the off case here.
                assert_eq!(SWITCH.on(), amd, "an AMD default");
                if amd {
                    return;
                }
                let unread = || -> Room { panic!("room read while off") };
                let old = || -> Option<u64> { panic!("old read while off") };
                assert_eq!(ceiling(Some(CAP), unread, old), Some(CAP));
                assert_eq!(ceiling(None, unread, old), None);
            });
        }
    }

    #[test]
    fn the_lines_name_the_numbers() {
        assert!(meta_text().contains("under 1024 MiB"));
        assert!(meta_text().contains("at 5120 MiB (hysteresis 4096 MiB)"));
        assert!(meta_text().contains("2000 ms"));
        assert!(idle_text("why").contains("set but inactive, why"));
        assert_eq!(
            flip_text(Flipped { flip: Flip::ToOld, held: 2100, chosen: 512 * MB }, room(900, 40)),
            "kept-mip cap live: the old ceiling, 512 MB, at 900 MB free + 40 MB holes (2100 ms since the last flip)"
        );
    }
}
