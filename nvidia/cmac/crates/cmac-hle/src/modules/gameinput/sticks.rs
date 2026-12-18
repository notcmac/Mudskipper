//! 2026-12-18: physical stick sensitivity and radial curves for F1, adapted from
//! vodka 0.7.7, crates/larp-hle/src/modules/gameinput/sticks.rs
//! (GPL-3.0-or-later). CMAC keeps each host slot separate and knows exactly
//! which axes a script owns. Shape only the player's axes during gameplay.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use cmac_game::settings::Stick;

use super::PadState;

#[derive(Clone, Copy, PartialEq)]
struct Response {
    gain: f32,
    quadratic: bool,
}

impl Response {
    const RAW: Self = Self {
        gain: 1.0,
        quadratic: false,
    };

    // Scale along the original direction. A full diagonal on a square gate
    // can exceed radius one, so keep its reach instead of clipping the axes.
    fn shape(self, x: f32, y: f32) -> (f32, f32) {
        if self == Self::RAW {
            return (x, y);
        }
        let radius = x.hypot(y);
        if radius == 0.0 || !radius.is_finite() {
            return (x, y);
        }
        let travel = radius.min(1.0);
        let amount = if self.quadratic {
            travel * travel
        } else {
            travel
        };
        let scale = (amount * self.gain).min(1.0) / travel;
        (x * scale, y * scale)
    }
}

// Keep the polling thread independent from the settings lock. Each F1
// change publishes a single value and defaults have no gameplay overhead
// beyond reading these atomics and testing the neutral response.
struct Setting {
    percent: AtomicU32,
    quadratic: AtomicBool,
}

impl Setting {
    const fn new() -> Self {
        Self {
            percent: AtomicU32::new(100),
            quadratic: AtomicBool::new(false),
        }
    }

    fn response(&self) -> Response {
        Response {
            gain: self.percent.load(Relaxed) as f32 / 100.0,
            quadratic: self.quadratic.load(Relaxed),
        }
    }
}

static LEFT: Setting = Setting::new();
static RIGHT: Setting = Setting::new();

fn setting(stick: Stick) -> &'static Setting {
    match stick {
        Stick::Left => &LEFT,
        Stick::Right => &RIGHT,
    }
}

pub(crate) fn set_sensitivity(stick: Stick, value: f64) {
    setting(stick)
        .percent
        .store((value * 100.0).round() as u32, Relaxed);
}

pub(crate) fn set_quadratic(stick: Stick, value: bool) {
    setting(stick).quadratic.store(value, Relaxed);
}

pub(super) fn apply(
    pads: &mut [Option<PadState>],
    scripted: [bool; 2],
    gameplay: impl FnOnce() -> bool,
) {
    apply_with(pads, scripted, LEFT.response(), RIGHT.response(), gameplay);
}

fn apply_with(
    pads: &mut [Option<PadState>],
    scripted: [bool; 2],
    left: Response,
    right: Response,
    gameplay: impl FnOnce() -> bool,
) {
    if (left == Response::RAW && right == Response::RAW)
        || pads.iter().all(Option::is_none)
        || !gameplay()
    {
        return;
    }
    for (slot, pad) in pads.iter_mut().enumerate() {
        let Some(pad) = pad else { continue };
        if slot != 0 || !scripted[0] {
            (pad.left_x, pad.left_y) = left.shape(pad.left_x, pad.left_y);
        }
        if slot != 0 || !scripted[1] {
            (pad.right_x, pad.right_y) = right.shape(pad.right_x, pad.right_y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CURVED: Response = Response {
        gain: 1.0,
        quadratic: true,
    };
    const HALF: Response = Response {
        gain: 0.5,
        quadratic: false,
    };

    #[test]
    fn defaults_skip_screen_reads_and_keep_every_bit() {
        let mut pads = [Some(PadState {
            left_x: -0.0,
            right_y: f32::NAN,
            ..Default::default()
        })];
        let neutral = Setting::new().response();
        apply_with(&mut pads, [false; 2], neutral, neutral, || unreachable!());
        let pad = pads[0].unwrap();
        assert_eq!(pad.left_x.to_bits(), (-0.0_f32).to_bits());
        assert_eq!(pad.right_y.to_bits(), f32::NAN.to_bits());
        apply_with(&mut [None], [false; 2], CURVED, HALF, || unreachable!());
    }

    #[test]
    fn response_softens_small_moves_and_preserves_full_diagonals() {
        assert_eq!(CURVED.shape(0.5, 0.0), (0.25, 0.0));
        assert_eq!(CURVED.shape(0.0, 0.0), (0.0, 0.0));
        assert_eq!(CURVED.shape(-0.9, 0.9), (-0.9, 0.9));
        let fast = Response {
            gain: 2.0,
            quadratic: false,
        };
        assert_eq!(fast.shape(0.9, 0.0), (1.0, 0.0));
        assert_eq!(fast.shape(-1.0, 1.0), (-1.0, 1.0));
        assert_eq!(HALF.shape(-1.0, 1.0), (-0.5, 0.5));
        let (x, y) = CURVED.shape(0.3, -0.4);
        assert!((x - 0.15).abs() < 1e-6 && (y + 0.2).abs() < 1e-6);
    }

    #[test]
    fn menus_scripts_buttons_triggers_and_other_slots_are_independent() {
        let pad = PadState {
            buttons: 7,
            left_x: -1.0,
            right_y: 0.5,
            left_trigger: 0.75,
            right_trigger: 1.0,
            ..Default::default()
        };
        let mut pads = [Some(pad), None, Some(pad)];
        apply_with(&mut pads, [false; 2], HALF, CURVED, || false);
        assert_eq!(pads, [Some(pad), None, Some(pad)]);
        apply_with(&mut pads, [true, false], HALF, CURVED, || true);
        assert_eq!(
            pads[0],
            Some(PadState {
                right_y: 0.25,
                ..pad
            })
        );
        assert_eq!(pads[1], None);
        assert_eq!(
            pads[2],
            Some(PadState {
                left_x: -0.5,
                right_y: 0.25,
                ..pad
            })
        );
        apply_with(&mut pads, [false, true], HALF, CURVED, || true);
        assert_eq!(
            pads[0],
            Some(PadState {
                left_x: -0.5,
                right_y: 0.25,
                ..pad
            })
        );
    }
}
