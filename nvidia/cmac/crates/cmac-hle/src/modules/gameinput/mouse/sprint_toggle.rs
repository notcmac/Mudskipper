//! The Shift sprint toggle (`shift_sprint_toggle = 1` in `controls.ini` or
//! `bindings.ini`, else `CMAC_SHIFT_SPRINT_TOGGLE=1`; off by default,
//! 2026-12-22): on foot, a tap of Shift latches L3 (run in the title's
//! Default pad scheme) until Shift is tapped again or the move keys are let
//! go, so running needs no held key.
//!
//! Ported from larp-more-better v0.8.1 (GPL-3.0), `gameinput/mouse.rs`
//! `step_shift_sprint_toggle` (its Vodka profile turned it on; ours has no
//! Vodka profile, so only the setting does). Here it also stands aside in a
//! seat, on the map and in a paused title.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);
static PREV_HELD: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Latches turned on since the start (for the log line and tests).
static LATCHES: AtomicU32 = AtomicU32::new(0);

fn on_off(v: &str) -> bool {
    let v = v.trim();
    ["1", "on", "true", "yes"].iter().any(|w| v.eq_ignore_ascii_case(w))
}

/// The setting in the file's entries, else the switch.
fn wanted(entries: &HashMap<String, String>) -> bool {
    entries
        .get("shift_sprint_toggle")
        .map(|v| on_off(v))
        .unwrap_or_else(|| cmac_core::switch::on("CMAC_SHIFT_SPRINT_TOGGLE"))
}

/// Reads the setting from the file's entries (then the switch).
pub(super) fn sync(entries: &HashMap<String, String>) {
    let on = wanted(entries);
    let was = ENABLED.swap(on, Ordering::Relaxed);
    if on != was {
        tracing::info!(on, "mouse & keyboard: Shift sprint toggle");
    }
}

pub(super) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// One poll: whether L3 is latched now (REF `step_shift_sprint_toggle`).
pub(super) fn step(enabled: bool, shift_held: bool, moving: bool, prev_held: &AtomicBool, active: &AtomicBool) -> bool {
    if !enabled {
        prev_held.store(false, Ordering::Relaxed);
        active.store(false, Ordering::Relaxed);
        return false;
    }
    let was_held = prev_held.swap(shift_held, Ordering::Relaxed);
    if shift_held && !was_held {
        let next = !active.load(Ordering::Relaxed);
        active.store(next, Ordering::Relaxed);
        if next {
            LATCHES.fetch_add(1, Ordering::Relaxed);
        }
    }
    if !moving {
        active.store(false, Ordering::Relaxed);
    }
    active.load(Ordering::Relaxed)
}

/// The poll's step with the live state; `on_foot` gates it (a seat, the
/// map, a menu let go of the latch).
pub(super) fn poll(shift_held: bool, moving: bool, on_foot: bool) -> bool {
    step(enabled() && on_foot, shift_held, moving, &PREV_HELD, &ACTIVE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latches_and_clears_when_stopping() {
        let (prev, active) = (AtomicBool::new(false), AtomicBool::new(false));
        assert!(step(true, true, true, &prev, &active));
        assert!(step(true, false, true, &prev, &active));
        assert!(!step(true, true, true, &prev, &active));
        let _ = step(true, false, true, &prev, &active);
        assert!(step(true, true, true, &prev, &active));
        assert!(!step(true, false, false, &prev, &active));
        // Off: nothing latched, state cleared.
        assert!(!step(false, true, true, &prev, &active));
        assert!(!prev.load(Ordering::Relaxed));
    }

    #[test]
    fn setting_reads_file_entry() {
        let mut e = HashMap::new();
        e.insert("shift_sprint_toggle".to_owned(), "on".to_owned());
        assert!(wanted(&e));
        e.insert("shift_sprint_toggle".to_owned(), "0".to_owned());
        assert!(!wanted(&e));
    }
}
