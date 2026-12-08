//! Keyboard keys by where the player is (`LARP_KBM_SITUATIONS=1`, off by
//! default), from Mudskipper's (`mudskipper-hle` `modules/gameinput.rs`,
//! `MUD_KBM_CONTEXT`, `MUD_KBM_STEER_MS`, GPL-3.0-or-later):
//!
//! - At the wheel of a car, boat or bike: larp's keyboard driving
//!   (`crate::vehicle`, turned on with this switch), with the pedals and the
//!   steering moved by keys over a short time instead of at once:
//!   `LARP_KBM_STEER_MS` (250 by default, the left stick) and
//!   `LARP_KBM_PEDAL_MS` (150, the triggers) from rest to full, back towards
//!   rest faster; `0` at once.
//! - At an aircraft's controls: throttle up / down on the move up / down
//!   keys (W / S: the right / left triggers), yaw on move left / right
//!   (A / D: X / B), roll and pitch on the number pad's 4 / 6 and 8 / 5 and
//!   pitch on Shift / Ctrl (the left stick), G the undercarriage (L3), the
//!   mouse's left button shoots (RB); ramped as above.
//! - On a bicycle (a vehicle kind `LARP_KBM_BICYCLE_KINDS` names, none by
//!   default; Mudskipper's `MUD_KBM_BICYCLE_KINDS` numbers): W / S pedal and
//!   brake, A / D steer, Shift sprints (A), Ctrl leans back, Space
//!   bunnyhops (B), E rings the bell (L3), R is melee (X); ramped as above.
//! - On foot: larp's keys as before.
//!
//! The bindings of `controls.ini` stay: the move keys are the ones bound
//! there.

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use super::{A, B, LEFT_STICK, PadState, X};

/// Whether the keys follow where the player is (`LARP_KBM_SITUATIONS=1`).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("LARP_KBM_SITUATIONS").is_some_and(|v| v == "1");
        if on {
            tracing::info!("keyboard: keys by where the player is, ramped in vehicles (LARP_KBM_SITUATIONS)");
        }
        on
    })
}

/// Seconds from rest to full: the left stick, the triggers.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ramp {
    steer: f32,
    pedal: f32,
}

const STEER_BACK: f32 = 2.5;
const PEDAL_BACK: f32 = 3.0;

impl Ramp {
    const DEFAULT: Ramp = Ramp { steer: 0.25, pedal: 0.15 };

    fn from_env() -> Ramp {
        let ms = |name: &str, default: f32| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite() && (0.0..=5000.0).contains(v))
                .map_or(default, |v| v / 1000.0)
        };
        Ramp { steer: ms("LARP_KBM_STEER_MS", Ramp::DEFAULT.steer), pedal: ms("LARP_KBM_PEDAL_MS", Ramp::DEFAULT.pedal) }
    }
}

fn ramp_times() -> Ramp {
    static RAMP: OnceLock<Ramp> = OnceLock::new();
    *RAMP.get_or_init(Ramp::from_env)
}

/// `current` moved towards `target` by `dt` (seconds) where rest to full
/// takes `time`; towards rest (or the other side) `back` times as fast.
fn ramp(current: f32, target: f32, dt: f32, time: f32, back: f32) -> f32 {
    if time <= 0.0 {
        return target;
    }
    let outward = target != 0.0 && current * target >= 0.0 && target.abs() > current.abs();
    let step = dt / time * if outward { 1.0 } else { back };
    if current < target { (current + step).min(target) } else { (current - step).max(target) }
}

/// The ramped values: left and right triggers, left stick x and y; when.
struct Ramped {
    values: [f32; 4],
    at: Option<Instant>,
}

static RAMPED: Mutex<Ramped> = Mutex::new(Ramped { values: [0.0; 4], at: None });

/// The pad's triggers and left stick moved towards what the keys ask over
/// time (`vehicle`: in a vehicle's driver's or pilot's seat), or as they are
/// (on foot: the ramps start from rest at the next vehicle).
pub(super) fn smooth(pad: &mut PadState, vehicle: bool) {
    let mut r = RAMPED.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let target = [pad.left_trigger, pad.right_trigger, pad.left_x.clamp(-1.0, 1.0), pad.left_y.clamp(-1.0, 1.0)];
    if !vehicle {
        *r = Ramped { values: [0.0; 4], at: None };
        return;
    }
    // (A poll late by more than 0.1 s moves as one of 0.1 s.)
    let dt = r.at.map_or(0.0, |at| now.duration_since(at).as_secs_f32().min(0.1));
    let t = ramp_times();
    for (i, want) in target.into_iter().enumerate() {
        let (time, back) = if i < 2 { (t.pedal, PEDAL_BACK) } else { (t.steer, STEER_BACK) };
        r.values[i] = ramp(r.values[i], want, dt, time, back);
    }
    r.at = Some(now);
    [pad.left_trigger, pad.right_trigger, pad.left_x, pad.left_y] = r.values;
}

/// At an aircraft's controls: the keys' pad, `held` telling whether a key
/// is down; `up`, `down`, `left`, `right` the move keys (`controls.ini`).
// Upstream's keyboard flight keys (`mouse.rs`) took this one's place in the
// R5-3 merge (2026-12-07); kept for `LARP_SITUATIONS`' own tests.
#[allow(dead_code)]
pub(super) fn aircraft(held: impl Fn(u8) -> bool, [up, down, left, right]: [u8; 4], pad: &mut PadState) {
    let on = |vk: u8| if held(vk) { 1.0 } else { 0.0 };
    pad.right_trigger = pad.right_trigger.max(on(up));
    pad.left_trigger = pad.left_trigger.max(on(down));
    if held(left) {
        pad.buttons |= X;
    }
    if held(right) {
        pad.buttons |= B;
    }
    if held(b'G') {
        pad.buttons |= LEFT_STICK;
    }
    // Roll: numpad 4 / 6; pitch: numpad 8 / 5 and Shift / Ctrl (stick up is
    // nose down).
    let shift = held(0x10) || held(0xA0) || held(0xA1);
    let ctrl = held(0x11) || held(0xA2) || held(0xA3);
    pad.left_x = on(0x66) - on(0x64);
    pad.left_y = (on(0x68) - on(0x65) + f32::from(u8::from(shift)) - f32::from(u8::from(ctrl))).clamp(-1.0, 1.0);
}

/// Keys a bicycle takes for its own ([`bicycle`]): Space, E and R (Shift
/// and Ctrl are the lean keys, left out already).
// Not read since the R5-3 merge (2026-12-07): upstream's key reader
// passes the keys; kept for the bicycle's own row.
#[allow(dead_code)]
pub(super) fn bicycle_key(vk: u8) -> bool {
    matches!(vk, 0x20 | b'E' | b'R')
}

/// On a bicycle: the keys' buttons and lean, over the driving keys' pad
/// (the pedals and steering stay), `held` telling whether a key is down.
pub(super) fn bicycle(held: impl Fn(u8) -> bool, pad: &mut PadState) {
    let shift = held(0x10) || held(0xA0) || held(0xA1);
    let ctrl = held(0x11) || held(0xA2) || held(0xA3);
    for (down, bit) in [(shift, A), (held(0x20), B), (held(b'E'), LEFT_STICK), (held(b'R'), X)] {
        if down {
            pad.buttons |= bit;
        }
    }
    // Shift sprints here: only Ctrl leans (back, the stick down).
    pad.left_y = if ctrl { -1.0 } else { 0.0 };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_move_the_stick_over_time_and_back_faster() {
        // 250 ms to full: 0.1 s is 0.4 of the way.
        assert!((ramp(0.0, 1.0, 0.1, 0.25, STEER_BACK) - 0.4).abs() < 1e-6);
        assert_eq!(ramp(0.9, 1.0, 0.1, 0.25, STEER_BACK), 1.0);
        // Back: 2.5 times as fast.
        assert!((ramp(1.0, 0.0, 0.1, 0.25, STEER_BACK) - 0.0).abs() < 1e-6);
        assert!((ramp(1.0, 0.0, 0.04, 0.25, STEER_BACK) - 0.6).abs() < 1e-6);
        // The other side: back first, as fast as back.
        assert!((ramp(0.5, -1.0, 0.04, 0.25, STEER_BACK) - 0.1).abs() < 1e-6);
        // 0: at once.
        assert_eq!(ramp(0.0, 1.0, 0.0, 0.0, STEER_BACK), 1.0);
    }

    #[test]
    fn a_bicycle_sprints_bunnyhops_and_leans_back() {
        let held = |keys: &'static [u8]| move |vk: u8| keys.contains(&vk);
        let mut pad = PadState { right_trigger: 1.0, left_x: -1.0, left_y: 1.0, ..PadState::default() };
        bicycle(held(&[0xA0, 0x20]), &mut pad);
        assert_eq!(pad.buttons, A | B);
        // The pedal and steering stay; Shift no longer leans.
        assert_eq!((pad.right_trigger, pad.left_x, pad.left_y), (1.0, -1.0, 0.0));
        let mut pad = PadState::default();
        bicycle(held(&[0xA2, b'E', b'R']), &mut pad);
        assert_eq!(pad.buttons, LEFT_STICK | X);
        assert_eq!(pad.left_y, -1.0);
        assert!(bicycle_key(0x20) && bicycle_key(b'E') && bicycle_key(b'R') && !bicycle_key(b'W'));
    }

    #[test]
    fn an_aircraft_flies_on_the_move_keys_and_the_number_pad() {
        let held = |keys: &'static [u8]| move |vk: u8| keys.contains(&vk);
        // (Tidied for the code checker, 2026-12-07: same behaviour.)
        let moves = *b"WSAD";
        let mut pad = PadState::default();
        aircraft(held(&[b'W', b'A', 0x66, 0xA0]), moves, &mut pad);
        assert_eq!((pad.right_trigger, pad.left_trigger), (1.0, 0.0));
        assert_eq!(pad.buttons, X);
        assert_eq!((pad.left_x, pad.left_y), (1.0, 1.0));
        let mut pad = PadState::default();
        aircraft(held(&[b'S', b'D', b'G', 0x65, 0x64]), moves, &mut pad);
        assert_eq!((pad.right_trigger, pad.left_trigger), (0.0, 1.0));
        assert_eq!(pad.buttons, B | LEFT_STICK);
        assert_eq!((pad.left_x, pad.left_y), (-1.0, -1.0));
    }
}
