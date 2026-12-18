//! Saved mouse preferences (2026-12-18). The optional
//! sprint timing follow vodka 0.7.7 (commit 6a4f304, GPL-3.0-or-later,
//! settings/menu.rs and modules/gameinput/mnk.rs). CMAC uses a time-based
//! stick filter, so expose a multiplier there. Keep all existing defaults and
//! keep auto-sprint independent of the action already named sprint in files.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use super::{
    A, ADS_SENS_BITS, Bindings, KeyState, LEFT_STICK, WHEEL_RADIAL_PANELS,
};
use super::{any_bound_vk_held, bound_vk_held};

static AIM_BITS: AtomicU32 = AtomicU32::new(0);
static STICK_BITS: AtomicU32 = AtomicU32::new(0);
// The mode is a preference, not part of profile comparison. Changing
// it alone must leave a named key layout named after reload (2026-12-18).
static SPRINT_MODE: AtomicUsize = AtomicUsize::new(0);

const SPRINT: &[&str] = &["off", "tap", "holda", "click", "hold"];

// 2026-12-18: retain runtime behavior for saved files without F1 editors.
fn on(value: &str) -> bool {
    value == "1" || value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("on")
}

fn number(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok().filter(|v| v.is_finite())
}

fn aim_override() -> Option<f32> {
    number(&std::env::var("CMAC_MOUSE_CAMERA_SENS").ok()?).filter(|v| (0.00005..=0.05).contains(v))
}

pub(super) fn scope_override() -> Option<bool> {
    std::env::var("CMAC_SCOPE_WHEEL_ZOOM")
        .ok()
        .map(|v| on(v.trim()))
}

pub(super) fn ads_value(entries: &HashMap<String, String>) -> f32 {
    entries
        .get("ads_sensitivity")
        .and_then(|v| number(v))
        .or_else(|| number(&std::env::var("CMAC_ADS_SENS").ok()?))
        .unwrap_or(1.0)
        .clamp(0.1, 2.0)
}

pub(super) fn sync(entries: &HashMap<String, String>) {
    let aim = entries
        .get("aim_sensitivity")
        .and_then(|v| number(v))
        .filter(|v| (0.00005..=0.05).contains(v));
    let stick = entries
        .get("stick_sensitivity")
        .and_then(|v| number(v))
        .filter(|v| (0.25..=3.0).contains(v))
        .unwrap_or(1.0);
    let radial = entries
        .get("wheel_radial_panels")
        .map(|v| on(v))
        .unwrap_or_else(|| std::env::var("CMAC_WHEEL_RADIAL_PANELS").is_ok_and(|v| on(v.trim())));
    AIM_BITS.store(
        aim_override().or(aim).unwrap_or_default().to_bits(),
        Ordering::Relaxed,
    );
    STICK_BITS.store(stick.to_bits(), Ordering::Relaxed);
    ADS_SENS_BITS.store(ads_value(entries).to_bits(), Ordering::Relaxed);
    WHEEL_RADIAL_PANELS.store(radial, Ordering::Relaxed);
    let sprint = entries.get("sprint_mode");
    let mode = SPRINT
        .iter()
        .position(|&mode| sprint.is_some_and(|v| v.eq_ignore_ascii_case(mode)))
        .unwrap_or_default();
    SPRINT_MODE.store(mode, Ordering::Relaxed);
    stop_sprint();
}

pub(crate) fn direct_aim_base(original: f32) -> f32 {
    match AIM_BITS.load(Ordering::Relaxed) {
        0 => original,
        bits => f32::from_bits(bits),
    }
}

pub(super) fn stick_speed(original: f32) -> f32 {
    match STICK_BITS.load(Ordering::Relaxed) {
        0 => original,
        bits => original * f32::from_bits(bits),
    }
}

// One gesture per keyboard. Stop motion on release so the next click or
// tap starts from the first pulse even if the player just reopened F1.
static START_US: AtomicU64 = AtomicU64::new(0);

pub(super) fn stop_sprint() {
    START_US.store(0, Ordering::Relaxed);
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Sprint {
    pub(super) keys: Vec<u8>,
}

impl Sprint {
    pub(super) fn apply(
        &self,
        cfg: &Bindings,
        keys: &[KeyState],
        mb: u32,
        moving: bool,
        buttons: &mut u32,
    ) {
        let mode = SPRINT_MODE.load(Ordering::Relaxed);
        if mode == 0 || self.keys.is_empty() {
            return;
        }
        let wanted = moving
            && any_bound_vk_held(keys, mb, &self.keys)
            && crate::mousehook::pad_gameplay()
            && crate::vehicle::seat() == crate::vehicle::Seat::None;
        if !wanted {
            stop_sprint();
            return;
        }
        let now = super::super::now().max(1);
        let start = START_US
            .compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed)
            .err()
            .unwrap_or(now);
        self.press(mode, now.saturating_sub(start), cfg, keys, mb, buttons);
    }

    fn press(
        &self,
        mode: usize,
        elapsed_us: u64,
        cfg: &Bindings,
        keys: &[KeyState],
        mb: u32,
        buttons: &mut u32,
    ) {
        let (button, on) = match SPRINT[mode] {
            "tap" => (A, elapsed_us % 160_000 < 70_000),
            "holda" => (A, true),
            "click" => (LEFT_STICK, (60_000..180_000).contains(&elapsed_us)),
            "hold" => (LEFT_STICK, true),
            _ => return,
        };
        // A shared action key must release between pulses without losing
        // a separately held confirm key on the same virtual button.
        if on {
            *buttons |= button;
        } else if cfg.buttons.iter().any(|&(vk, mask)| {
            mask == button && self.keys.contains(&vk) && bound_vk_held(keys, mb, vk)
        }) && !cfg.buttons.iter().any(|&(vk, mask)| {
            mask == button && !self.keys.contains(&vk) && bound_vk_held(keys, mb, vk)
        }) {
            *buttons &= !button;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Profile, build_bindings, infer_profile, parse_ini_text, preset_entries};
    use super::*;

    // Test the same timing boundaries used by the poller without sleeping
    // or requiring a running game. Release only shared buttons (2026-12-18).
    #[test]
    fn optional_sprint_is_unbound_and_preserves_a_separate_confirm_press() {
        let mut defaults = preset_entries(Profile::Classic);
        defaults.insert("sprint_mode".to_owned(), "tap".to_owned());
        assert_eq!(infer_profile(&defaults), Profile::Classic);
        assert!(build_bindings(&defaults).sprint.keys.is_empty());
        let cfg = build_bindings(&parse_ini_text(
            "auto_sprint = F\nsprint = F\nconfirm = Enter\n",
        ));
        let pressed = |mode: usize, time: u64, also_confirm: bool| {
            let mut keys = vec![KeyState {
                virtual_key: b'F',
                ..Default::default()
            }];
            if also_confirm {
                keys.push(KeyState {
                    virtual_key: 0x0d,
                    ..Default::default()
                });
            }
            let mut buttons = if mode < 3 { A } else { 0 };
            cfg.sprint.press(mode, time, &cfg, &keys, 0, &mut buttons);
            buttons
        };
        assert_eq!(pressed(1, 69_999, false), A);
        assert_eq!(pressed(1, 70_000, false), 0);
        assert_eq!(pressed(1, 70_000, true), A);
        assert_eq!(pressed(1, 160_000, false), A);
        assert_eq!(pressed(2, 100_000, false), A);
        assert_eq!(pressed(3, 59_999, false), 0);
        assert_eq!(pressed(3, 60_000, false), LEFT_STICK);
        assert_eq!(pressed(3, 180_000, false), 0);
        assert_eq!(pressed(4, 200_000, false), LEFT_STICK);
    }
}
