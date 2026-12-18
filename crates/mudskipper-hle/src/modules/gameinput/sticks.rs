//! Physical stick sensitivity and radial curves: F1's four stick rows
//! (`mudskipper_gpu::title_options`). Ported 2026-12-18 from the NVIDIA
//! engine's `cmac-hle` `modules/gameinput/sticks.rs` (the owner: the same F1
//! menu on both engines), which adapted it from vodka 0.7.7,
//! `crates/larp-hle/src/modules/gameinput/sticks.rs` (GPL-3.0-or-later).
//! Only the pads' own axes are shaped, and only in play: the scripted sticks
//! (`MUD_KEYS`) are merged after, and the menus, the map and the pipelines'
//! wait keep full travel.

use super::PadState;

#[derive(Clone, Copy, PartialEq)]
struct Response {
    gain: f32,
    quadratic: bool,
}

impl Response {
    const RAW: Self = Self { gain: 1.0, quadratic: false };

    /// F1's choice for a stick (`right`: the camera stick).
    fn chosen(right: bool) -> Self {
        let (gain, quadratic) = mudskipper_gpu::title_options::stick(right);
        Self { gain, quadratic }
    }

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
        let amount = if self.quadratic { travel * travel } else { travel };
        let scale = (amount * self.gain).min(1.0) / travel;
        (x * scale, y * scale)
    }
}

/// The pads read shaped as F1 says, while `gameplay` says the title is in play.
pub(super) fn apply(pads: &mut [Option<PadState>], gameplay: impl FnOnce() -> bool) {
    apply_with(pads, Response::chosen(false), Response::chosen(true), gameplay);
}

fn apply_with(pads: &mut [Option<PadState>], left: Response, right: Response, gameplay: impl FnOnce() -> bool) {
    if (left == Response::RAW && right == Response::RAW) || pads.iter().all(Option::is_none) || !gameplay() {
        return;
    }
    for pad in pads.iter_mut().flatten() {
        (pad.left_x, pad.left_y) = left.shape(pad.left_x, pad.left_y);
        (pad.right_x, pad.right_y) = right.shape(pad.right_x, pad.right_y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CURVED: Response = Response { gain: 1.0, quadratic: true };
    const HALF: Response = Response { gain: 0.5, quadratic: false };

    #[test]
    fn defaults_skip_the_play_check_and_keep_every_bit() {
        let mut pads = [Some(PadState { left_x: -0.0, right_y: f32::NAN, ..Default::default() })];
        assert!(Response::chosen(false) == Response::RAW && Response::chosen(true) == Response::RAW);
        apply_with(&mut pads, Response::RAW, Response::RAW, || unreachable!());
        let pad = pads[0].unwrap();
        assert_eq!(pad.left_x.to_bits(), (-0.0_f32).to_bits());
        assert_eq!(pad.right_y.to_bits(), f32::NAN.to_bits());
        apply_with(&mut [None], CURVED, HALF, || unreachable!());
    }

    #[test]
    fn the_curve_softens_small_moves_and_keeps_full_diagonals() {
        assert_eq!(CURVED.shape(0.5, 0.0), (0.25, 0.0));
        assert_eq!(CURVED.shape(0.0, 0.0), (0.0, 0.0));
        assert_eq!(CURVED.shape(-0.9, 0.9), (-0.9, 0.9));
        let fast = Response { gain: 2.0, quadratic: false };
        assert_eq!(fast.shape(0.9, 0.0), (1.0, 0.0));
        assert_eq!(fast.shape(-1.0, 1.0), (-1.0, 1.0));
        assert_eq!(HALF.shape(-1.0, 1.0), (-0.5, 0.5));
    }

    #[test]
    fn out_of_play_and_buttons_and_triggers_are_left_alone() {
        let pad = PadState { buttons: 7, left_x: -1.0, right_y: 0.5, left_trigger: 0.75, right_trigger: 1.0, ..Default::default() };
        let mut pads = [Some(pad), None, Some(pad)];
        apply_with(&mut pads, HALF, CURVED, || false);
        assert_eq!(pads, [Some(pad), None, Some(pad)]);
        apply_with(&mut pads, HALF, CURVED, || true);
        let shaped = Some(PadState { left_x: -0.5, right_y: 0.25, ..pad });
        assert_eq!(pads, [shaped, None, shaped]);
    }
}
