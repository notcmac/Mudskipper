//! 2026-12-15: supply modest resistance on a physical pull when the title
//! stopped supplying effects. Keep this per connection and independent of
//! the analogue values returned to the title. No polling on the game thread.
use super::super::ps5_trigger::{Intensity, scale_encoded};
use super::{Trigger, Triggers, title_presets};

#[derive(Default)]
struct Pull {
    held: bool,
    owned: bool,
}

impl Pull {
    // 2026-12-15: start before the first resistance zone and use hysteresis.
    // Once a title effect takes over, respect its release for this whole pull.
    fn apply(&mut self, travel: f32, native: Trigger, fallback: Trigger) -> Trigger {
        if travel <= 0.045 || !travel.is_finite() {
            *self = Self::default();
        } else if travel >= 0.10 {
            self.held = true;
        }
        // 2026-12-15: keep an early title release during the initial travel.
        self.owned |= travel.is_finite() && travel > 0.045 && native[0] != 0;
        if self.held && !self.owned && native[0] == 0 {
            fallback
        } else {
            native
        }
    }
}

#[derive(Default)]
pub(super) struct Feedback {
    left: Pull,
    right: Pull,
}

impl Feedback {
    // 2026-12-15: a softer, progressive right side and a firmer left side.
    // These are fallback curves, not a reconstruction of a title effect.
    pub(super) fn resolve(
        &mut self,
        native: Triggers,
        travel: [f32; 2],
        intensity: Intensity,
        active: bool,
    ) -> Triggers {
        if !active || intensity == Intensity::Off {
            *self = Self::default();
            return Triggers::default();
        }
        let curve = |zones| scale_encoded(title_presets::resistance(zones), intensity);
        Triggers {
            left: self.left.apply(
                travel[0],
                native.left,
                curve([0, 0, 2, 3, 4, 5, 5, 4, 3, 2]),
            ),
            right: self.right.apply(
                travel[1],
                native.right,
                curve([0, 0, 2, 2, 3, 3, 4, 4, 3, 2]),
            ),
        }
    }

    /// 2026-12-19. What goes to the pad: [`Feedback::resolve`] while `active`,
    /// else the title's own effects (`native`) and none of ours. The owner's
    /// adaptive triggers "sometimes work, sometimes don't": his play of 14:23
    /// took the title's L2 and R2 effects (kinds 7, 2 and 4) and wrote none in
    /// six minutes, the focus and menu test having held every one back. Vodka
    /// 0.8.1 (GPL-3.0-or-later) forwards the title's effects as they come; the
    /// title stops them itself when it pauses. Our pull curve stays behind the
    /// test, and an Off strength is no effect at all (`super::triggers`).
    pub(super) fn wire(&mut self, native: Triggers, travel: [f32; 2], intensity: Intensity, active: bool) -> Triggers {
        let ours = self.resolve(native, travel, intensity, active);
        if active || intensity == Intensity::Off { ours } else { native }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Sony, effect_off, resolve_trigger_transition, rumble_report};
    use super::*;

    // 2026-12-15: reproduce the drive's two silent sides, then check USB
    // and Bluetooth enable bits, payload locations and the release report.
    #[test]
    fn both_sides_pull_independently_and_release_in_the_wire_report() {
        let mute = Triggers::default();
        let mut f = Feedback::default();
        let mut pull = |l, r| f.resolve(mute, [l, r], Intensity::Strong, true);
        assert_eq!(pull(0.08, 0.), mute);
        let l = pull(0.20, 0.);
        assert_eq!((l.left[0], l.right[0]), (0x21, 0));
        let both = pull(0.075, 0.50);
        assert_eq!(both.left, l.left);
        assert_eq!(both.right[0], 0x21);
        assert_ne!(both.left, both.right);
        for (bt, offset) in [(false, 1), (true, 3)] {
            let bytes = rumble_report(Sony::DualSense, bt, 78, 0, 0, both);
            assert_eq!(bytes[offset] & 12, 12);
            assert_eq!(&bytes[offset + 10..offset + 21], &both.right);
            assert_eq!(&bytes[offset + 21..offset + 32], &both.left);
        }
        // 2026-12-15: a short HID capability must still fit a left report.
        let short = rumble_report(Sony::DualSense, false, 32, 0, 0, both);
        assert_eq!(&short[22..33], &both.left);
        let r = pull(0., 0.4);
        assert_eq!(resolve_trigger_transition(both, r).left, effect_off());
        assert_eq!(r.right, both.right);
        assert_eq!(
            resolve_trigger_transition(r, pull(0., 0.)).right,
            effect_off()
        );
    }

    // 2026-12-15: a real effect, intensity change, focus loss or shutdown
    // takes priority, and releasing one side must not release the other.
    #[test]
    fn respect_native_effect_release_strength_and_off() {
        let mut f = Feedback::default();
        let mute = Triggers::default();
        let real = Triggers {
            left: super::super::zone_effect(0x26, 6, 40),
            ..mute
        };
        let pull = [0.6, 0.7];
        // 2026-12-15: a title release during a shallow pull stays released.
        f.resolve(real, [0.07, 0.], Intensity::Strong, true);
        assert_eq!(
            f.resolve(mute, pull, Intensity::Strong, true).left,
            mute.left
        );
        f.resolve(mute, [0., 0.], Intensity::Strong, true);
        let both = f.resolve(mute, pull, Intensity::Strong, true);
        let t = f.resolve(real, pull, Intensity::Strong, true);
        assert_eq!(t.left, real.left);
        assert_eq!(t.right, both.right);
        let t = f.resolve(mute, pull, Intensity::Weak, true);
        assert_eq!(t.left, mute.left);
        assert_ne!(t.right, both.right);
        assert_eq!(t.right[0], 0x21);
        assert_eq!(f.resolve(mute, [0., 0.], Intensity::Strong, true), mute);
        assert_eq!(f.resolve(mute, pull, Intensity::Strong, true), both);
        assert_eq!(f.resolve(real, pull, Intensity::Off, true), mute);
        assert_eq!(f.resolve(real, pull, Intensity::Strong, false), mute);
    }

    /// 2026-12-19. Out of focus or under the menu, the title's own effect still
    /// reaches the pad; our pull curve does not, and comes back with focus.
    #[test]
    fn the_titles_effects_reach_the_pad_without_focus_and_ours_do_not() {
        let mut f = Feedback::default();
        let mute = Triggers::default();
        let real = Triggers { right: super::super::zone_effect(0x26, 6, 40), ..mute };
        let pull = [0.6, 0.7];
        assert_eq!(f.wire(real, pull, Intensity::Strong, false), real);
        assert_eq!(f.wire(mute, pull, Intensity::Strong, false), mute);
        let ours = f.wire(mute, pull, Intensity::Strong, true);
        assert_eq!((ours.left[0], ours.right[0]), (0x21, 0x21));
        assert_eq!(f.wire(real, pull, Intensity::Off, false), mute);
        assert_eq!(f.wire(real, pull, Intensity::Off, true), mute);
    }
}
