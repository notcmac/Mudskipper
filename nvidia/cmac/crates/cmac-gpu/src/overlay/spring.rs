//! A spring for what moves over the game: the F1 menu's drawers (`cmac_hle`'s sheet) and the
//! panels at the output's edges (`super::glide`).

use std::time::Instant;

/// A spring's stiffness and damping ratio.
pub type Kind = (f32, f32);

/// A damped spring solved exactly, so any time can be asked for and no step is ever missed.
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    from: f32,
    speed: f32,
    to: f32,
    kind: Kind,
    began: Instant,
    /// Nearer than this to its target, and slower than ten times this a second, is at rest.
    rest: f32,
}

impl Spring {
    /// At rest at `value`.
    pub fn at(value: f32, kind: Kind, rest: f32, now: Instant) -> Self {
        Self { from: value, speed: 0.0, to: value, kind, began: now, rest }
    }

    /// Where it is and how fast it moves at `now`.
    pub fn state(&self, now: Instant) -> (f32, f32) {
        let t = now.saturating_duration_since(self.began).as_secs_f32();
        let (k, zeta) = self.kind;
        let w = k.max(1.0).sqrt();
        let y = self.from - self.to;
        if zeta < 0.999 {
            let wd = w * (1.0 - zeta * zeta).sqrt();
            let b = (self.speed + zeta * w * y) / wd;
            let e = (-zeta * w * t).exp();
            let (sin, cos) = (wd * t).sin_cos();
            (self.to + e * (y * cos + b * sin), e * ((b * wd - zeta * w * y) * cos - (y * wd + zeta * w * b) * sin))
        } else {
            let c = self.speed + w * y;
            let e = (-w * t).exp();
            (self.to + (y + c * t) * e, (self.speed - w * c * t) * e)
        }
    }

    pub fn value(&self, now: Instant) -> f32 {
        if self.moving(now) { self.state(now).0 } else { self.to }
    }

    /// Whether it is a spring of this kind.
    pub fn is(&self, kind: Kind) -> bool {
        self.kind == kind
    }

    /// A new target from `now` on: the position and the speed are kept.
    pub fn aim(&mut self, to: f32, now: Instant) {
        if to == self.to {
            return;
        }
        let (at, speed) = if self.moving(now) { self.state(now) } else { (self.to, 0.0) };
        *self = Self { from: at, speed, to, began: now, ..*self };
    }

    /// A new target reached another way (another stiffness): the position and the speed are kept.
    pub fn aim_as(&mut self, kind: Kind, to: f32, now: Instant) {
        if to == self.to {
            return;
        }
        let (at, speed) = if self.moving(now) { self.state(now) } else { (self.to, 0.0) };
        *self = Self { from: at, speed, to, kind, began: now, ..*self };
    }

    /// Where it is on its way to.
    pub fn target(&self) -> f32 {
        self.to
    }

    /// At `to` at once, at rest.
    pub fn jump(&mut self, to: f32, now: Instant) {
        *self = Self { from: to, speed: 0.0, to, began: now, ..*self };
    }

    /// Whether it is still on its way at `now` (never for longer than two seconds).
    pub fn moving(&self, now: Instant) -> bool {
        if self.from == self.to && self.speed == 0.0 {
            return false;
        }
        if now.saturating_duration_since(self.began).as_secs_f32() > 2.0 {
            return false;
        }
        let (at, speed) = self.state(now);
        (at - self.to).abs() > self.rest || speed.abs() > self.rest * 10.0
    }
}
