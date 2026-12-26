//! sc-barriers-21 (PLAN.md F0039): the card's clock (`host.rs` `CardClock`) left out, for one
//! optional low-priority A/B on the Potato preset (`CMAC_AMD_CARD_CLOCK_OFF`, AMD cards only, off by
//! default, so the clock stays on).
//!
//! The clock is a measurement: four threads (`cmac-card-clock-*`) wait on the fences' marks the
//! sends already set, and each mark costs one lock of the clock's state and one `notify_one`
//! (`Host::card_mark`); its watcher coalesces marks (one wake per newest landed mark). It adds no
//! signal and no command. With the switch on, `Host::card_clock` gives none: no thread is started,
//! no mark or wait is noted. What reads the clock then reads "unknown": the frame line says
//! `the card's busy share unknown (card clock off ...)`, the recording's and the black box's card
//! idle time stays 0 (so their card time reads the whole frame: judge such a flight by fps, not by
//! card time), and the CARD_TIMES clock line is not written.
//!
//! The switch is refused (the clock stays on, with a warning once) while the submission controller
//! that reads the clock runs (`CMAC_ADAPTIVE_SUBMIT` or the split trial, `crate::rev4`), so it can
//! never change what is submitted. Nothing of the picture, the frame generation or the commands
//! depends on the clock.
//!
//! The black box: code 767 `card_clock_off`, once a frame-rate line while off: aux = frames (at most
//! `AUX_FRAMES`) | `AUX_SWITCH`; p0 = pack_u32x2(asks for the clock skipped since the last line,
//! frames), p1-p3 = 0. A refusal is one `event_note` (aux 0). The log line is the frame line's own
//! (its busy share says `card clock off`), plus one INFO line when it first goes off.
//!
//! Off (and on every other card): one atomic load a call, no line and no event.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// This item's black-box code (the lane's 764-771): `card_clock_off`.
pub const CODE: u16 = 767;

/// The switch. (PLAN.md proposed `CMAC_AMD_CARD_CLOCK=0` with the clock on by default; the speed
/// plan's switches are off by default and on with an on word, so the switch names the off.)
pub const SWITCH: &str = "CMAC_AMD_CARD_CLOCK_OFF";

static ASKED: super::super::Switch = super::super::Switch::new(SWITCH);

/// The decision, made at the first ask and kept (the clock is made at the first send and never
/// again, so it does not come and go).
static OFF: OnceLock<bool> = OnceLock::new();

/// Asks for the clock skipped since the last frame-rate line (marks and waits not noted).
static SKIPPED: AtomicU64 = AtomicU64::new(0);

/// The words of the frame line's busy share with no clock: the old text unless the switch is on.
pub const NO_CLOCK: &str = "the card's busy share unknown (no card clock)";
pub const CLOCK_OFF: &str = "the card's busy share unknown (card clock off: CMAC_AMD_CARD_CLOCK_OFF; sc-barriers-21)";

/// What the switch does (pure): off only when on (set and an AMD card) and no controller reads the
/// clock.
pub const fn decide(on: bool, controller: bool) -> bool {
    on && !controller
}

/// Whether a submission controller reads the clock's figures (`crate::rev4::second`).
fn controller() -> bool {
    crate::rev4::adaptive() || crate::rev5::split()
}

/// Hook (`Host::card_clock`, first line): whether the clock is left out. Off: one atomic load
/// once decided (the environment is read once; an unset switch says nothing).
#[inline]
pub fn off() -> bool {
    let off = *OFF.get_or_init(|| {
        if !ASKED.on() {
            return false;
        }
        let controller = controller();
        let off = decide(true, controller);
        if off {
            tracing::info!(
                "card clock off: no clock threads, no marks or waits watched; the frame line's busy share is \
                 unknown and the card idle time reads 0 (judge by fps) ({SWITCH}; sc-barriers-21)"
            );
        } else {
            tracing::warn!(
                "card clock kept on: {SWITCH} is refused while the adaptive submission controller reads the clock \
                 (CMAC_ADAPTIVE_SUBMIT / the split trial) (sc-barriers-21)"
            );
            if mudskipper_blackbox::running() {
                super::super::event_note(CODE, 0, [0; 4], "card clock kept on: a submission controller reads it");
            }
        }
        off
    });
    if off {
        SKIPPED.fetch_add(1, Relaxed);
    }
    off
}

/// Whether the clock was left out (without counting an ask): false until decided.
fn is_off() -> bool {
    OFF.get().copied().unwrap_or(false)
}

/// The frame line's busy share with no clock (pure).
pub const fn busy_unknown_for(off: bool) -> &'static str {
    if off { CLOCK_OFF } else { NO_CLOCK }
}

/// Hook (`host.rs` `busy_text`, its `None` arm): the old words unless the clock is off.
pub fn busy_unknown() -> &'static str {
    busy_unknown_for(is_off())
}

/// The black box's aux and four words for one frame-rate line while off.
pub fn words(skipped: u64, frames: f64) -> (u16, [u64; 4]) {
    let pack = mudskipper_blackbox::payload::pack_u32x2;
    let c = |v: u64| v.min(u64::from(u32::MAX));
    let frames = frames.max(0.0) as u64;
    let aux = frames.min(u64::from(mudskipper_blackbox::AUX_FRAMES)) as u16 | mudskipper_blackbox::AUX_SWITCH;
    (aux, [pack(c(skipped), c(frames)), 0, 0, 0])
}

/// Hook (`host.rs` `card_clock_line`, inside its `if !ready {`): the black box's `card_clock_off`
/// (767) once a frame-rate line while off. Off: one atomic load.
pub fn second(frames: f64) {
    if !is_off() {
        return;
    }
    let skipped = SKIPPED.swap(0, Relaxed);
    if mudskipper_blackbox::running() {
        let (aux, p) = words(skipped, frames);
        super::super::event(CODE, aux, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_or_on_another_card_the_clock_stays() {
        // Unset (the tests set no CMAC_AMD_*): never asked, so never off, on any card.
        let s = super::super::super::Switch::new(SWITCH);
        assert!(!crate::amd_speed::test_card(true, || s.on()));
        assert!(!crate::amd_speed::test_card(false, || s.on()));
        // Asked on another card: the vendor gate keeps it on.
        assert!(!decide(crate::amd_speed::on_for(true, false), false));
        assert!(!decide(crate::amd_speed::on_for(false, true), false));
        // Asked on AMD with a controller that reads the clock: refused.
        assert!(!decide(crate::amd_speed::on_for(true, true), true));
        assert!(decide(crate::amd_speed::on_for(true, true), false));
    }

    #[test]
    fn off_the_frame_lines_words_are_the_old_ones() {
        assert_eq!(busy_unknown_for(false), "the card's busy share unknown (no card clock)");
        assert!(busy_unknown_for(true).contains("card clock off"));
        // Not decided (or decided on): the old words, nothing counted.
        if !is_off() {
            assert_eq!(busy_unknown(), NO_CLOCK);
        }
    }

    #[test]
    fn the_words() {
        let (aux, p) = words(41, 60.0);
        assert_eq!(aux, 60 | mudskipper_blackbox::AUX_SWITCH);
        assert_eq!(mudskipper_blackbox::payload::unpack_u32x2(p[0]), [41, 60]);
        assert_eq!(&p[1..], &[0, 0, 0]);
        assert!(crate::amd_speed::plan_code(CODE));
    }
}
