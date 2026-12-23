//! The half-trigger key (`partial_trigger = <keys>` in `controls.ini`, or
//! `HalfTrigger` in `bindings.ini`; unbound by default, 2026-12-22): while
//! it is held, a pressed trigger (aim, fire, keyboard throttle and brake)
//! goes down only to `partial_trigger_level` (0.5 by default), for a light
//! throttle or a half-pull. With it held, D-pad Up / Down (the arrow keys)
//! step the level by 0.1 instead of pressing the D-pad.
//!
//! Ported from larp-more-better v0.8.1 (GPL-3.0), `gameinput/mouse.rs`:
//! `partial_trigger_level_from`, `stepped_partial_level`, `press_partially`,
//! `pressure_steps`, `keyboard_pressure`. Its mouse-wheel step and its pad
//! chord (`LARP_PAD_PARTIAL_TRIGGER`) are not taken: cmac's wheel already
//! steps weapons, the scope and radial panels.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

use super::super::{DOWN, UP};

const DEFAULT_LEVEL: f32 = 0.5;

static LEVEL_BITS: AtomicU32 = AtomicU32::new(DEFAULT_LEVEL.to_bits());
/// The D-pad bits held as level steps at the last poll.
static STEPS_HELD: AtomicU32 = AtomicU32::new(0);

/// `partial_trigger_level` in the entries, 0..1 (0.5 when unset).
pub(super) fn level_from(entries: &HashMap<String, String>) -> f32 {
    entries
        .get("partial_trigger_level")
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(DEFAULT_LEVEL)
        .clamp(0.0, 1.0)
}

/// Takes the level from the file (a load, a reload, an F1 save).
pub(super) fn sync(entries: &HashMap<String, String>) {
    LEVEL_BITS.store(level_from(entries).to_bits(), Ordering::Relaxed);
}

/// `level` moved by `notches` tenths, kept in 0..1 on whole hundredths.
fn stepped(level: f32, notches: i32) -> f32 {
    ((level + notches as f32 / 10.0) * 100.0).round().clamp(0.0, 100.0) / 100.0
}

/// One poll with the key `held`: D-pad Up / Down taken off `buttons` and
/// turned into level steps (each press once), the level returned.
pub(super) fn step_level(buttons: &mut u32, held: bool, level: f32, steps_held: &AtomicU32) -> f32 {
    let steps = if held { *buttons & (UP | DOWN) } else { 0 };
    *buttons &= !steps;
    let previous = steps_held.swap(steps, Ordering::Relaxed);
    let pressed = steps & !previous;
    let notches = i32::from(pressed & UP != 0) - i32::from(pressed & DOWN != 0);
    if notches == 0 { level } else { stepped(level, notches) }
}

/// The poll's half-trigger: with `held`, the triggers capped at the level.
pub(super) fn apply(held: bool, buttons: &mut u32, left: &mut f32, right: &mut f32) {
    let level = f32::from_bits(LEVEL_BITS.load(Ordering::Relaxed));
    let next = step_level(buttons, held, level, &STEPS_HELD);
    if next != level {
        LEVEL_BITS.store(next.to_bits(), Ordering::Relaxed);
        tracing::info!(level = next, "mouse & keyboard: half-trigger level");
    }
    if held {
        *left = left.min(next);
        *right = right.min(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_read_and_clamped() {
        let e = |v: &str| HashMap::from([("partial_trigger_level".to_owned(), v.to_owned())]);
        assert_eq!(level_from(&HashMap::new()), 0.5);
        assert_eq!(level_from(&e("0.3")), 0.3);
        assert_eq!(level_from(&e("4")), 1.0);
        assert_eq!(level_from(&e("nan")), 0.5);
    }

    #[test]
    fn dpad_steps_once_per_press_only_while_held() {
        let held = AtomicU32::new(0);
        let mut b = UP;
        assert_eq!(step_level(&mut b, true, 0.5, &held), 0.6);
        assert_eq!(b, 0, "the D-pad press is taken");
        let mut b = UP;
        assert_eq!(step_level(&mut b, true, 0.6, &held), 0.6, "held, not a new press");
        let mut b = DOWN;
        assert_eq!(step_level(&mut b, true, 0.6, &held), 0.5);
        let mut b = UP;
        assert_eq!(step_level(&mut b, false, 0.5, &held), 0.5);
        assert_eq!(b, UP, "without the key the D-pad is the D-pad");
        assert_eq!(stepped(0.95, 1), 1.0);
        assert_eq!(stepped(0.05, -1), 0.0);
    }
}
