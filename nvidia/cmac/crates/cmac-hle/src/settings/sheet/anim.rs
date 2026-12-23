//! The sheet's motion: every duration, spring and limit named in one place, and the two ways a
//! value moves. A spring (position and speed kept when its target changes, so held repeats read
//! as one glide) and a timed ease-out. Time is always passed in, so the tests need no clock.

use std::time::{Duration, Instant};

pub(super) use cmac_gpu::overlay::spring::{Kind, Spring};

/// The menu pulling out from the output's edge: 90 % of the way at about 175 ms, about 0.2 %
/// past its place (LARP More Better's own drawer spring, `larp-ingame-ui/src/shell.rs`).
pub(super) const OPEN: Kind = (380.0, 0.90);
/// The details pulling out from behind the first drawer: a little softer, so that it follows.
pub(super) const CARD: Kind = (330.0, 0.88);
/// Both of them going: quicker than they came, and never back.
pub(super) const LEAVE: Kind = (620.0, 1.0);
/// The page marker, the list's scroll, a slider's fill: 90 % at about 104 ms, never past.
pub(super) const FOCUS: Kind = (1400.0, 1.0);
/// The focus outline's edges: the one in front of its way and the one behind. The outline
/// stretches as it sets off and is itself again as it arrives, so the eye can follow it.
pub(super) const LEAD: Kind = (1900.0, 1.0);
pub(super) const TRAIL: Kind = (1050.0, 1.0);
/// The light under the mouse's pointer.
pub(super) const HOVER: Kind = (1500.0, 1.0);
/// The toast coming out: 90 % at about 118 ms, about 4 % past.
pub(super) const TOAST: Kind = (520.0, 0.72);
/// A switch's knob: about 5 % past, then back.
pub(super) const KNOB: Kind = (1000.0, 0.70);

/// How far the menu rises as it opens in the middle, in reference pixels.
pub(super) const OPEN_RISE: f32 = 26.0;
/// The opening's opacity is its spring times this (opaque after about 68 ms).
pub(super) const OPEN_OPAQUE: f32 = 2.5;
/// How long the details have to go behind the first drawer before that one goes.
pub(super) const CARD_FIRST: Duration = Duration::from_millis(45);
/// How long the first drawer is on its way in before the details follow it.
pub(super) const CARD_AFTER: Duration = Duration::from_millis(110);
/// A closing menu is taken away after this whatever its springs say.
pub(super) const CLOSE_LIMIT: Duration = Duration::from_millis(500);
/// A changed value's accent.
pub(super) const PULSE: Duration = Duration::from_millis(420);
/// How long the word of a change ("LIVE", "RESTART REQUIRED") stays lit on its row.
pub(super) const BADGE: Duration = Duration::from_millis(1500);
/// A value arrow's push in the direction pressed.
pub(super) const ARROW: Duration = Duration::from_millis(160);
/// The nudge of a row that cannot go further.
pub(super) const BUMP: Duration = Duration::from_millis(180);
/// How far that nudge goes, in reference pixels.
pub(super) const BUMP_BY: f32 = 5.0;
/// A key cap's light after its key was let go.
pub(super) const CAP: Duration = Duration::from_millis(150);
/// Rows that come in one after the other: how long after the one before each sets off, how long
/// each is on its way (milliseconds), and how far it comes (reference pixels).
pub(super) const CASCADE_STEP: f32 = 13.0;
pub(super) const CASCADE_ROW: f32 = 170.0;
pub(super) const CASCADE_RISE: f32 = 22.0;
/// No more than this many rows wait for one another: the list never takes long to stand.
pub(super) const CASCADE_MOST: usize = 14;
/// How long a toast stays.
pub(super) const TOAST_FOR: Duration = Duration::from_millis(2500);
/// How long one that offers the way back stays.
pub(super) const UNDO_FOR: Duration = Duration::from_millis(4500);
/// How long after a live change the frame rate is compared.
pub(super) const FPS_AFTER: Duration = Duration::from_millis(1000);
/// The least time between two paintings of what is painted moving (60 a second). What moves
/// without being painted moves at every present.
pub(super) const STEP: Duration = Duration::from_micros(16_600);
/// How often the header's frame rate is read.
pub(super) const LIVE: Duration = Duration::from_millis(250);

/// How long a cascade of `rows` lines takes until the last of them stands.
pub(super) fn cascade_over(rows: usize) -> Duration {
    Duration::from_millis((rows.min(CASCADE_MOST) as f32 * CASCADE_STEP + CASCADE_ROW) as u64 + 1)
}

fn seconds(began: Instant, now: Instant) -> f32 {
    now.saturating_duration_since(began).as_secs_f32()
}

/// A value on its way from `from` to `to` over `over`, fast first and slowing in (ease-out
/// cubic): `from` at `began` and before, `to` once `over` has passed.
pub(super) fn eased(from: f32, to: f32, began: Instant, now: Instant, over: Duration) -> f32 {
    let t = (seconds(began, now) / over.as_secs_f32().max(1e-6)).clamp(0.0, 1.0);
    let left = 1.0 - t;
    from + (to - from) * (1.0 - left * left * left)
}

/// A light that starts full at `began` and is out after `over`.
pub(super) fn fading(began: Instant, now: Instant, over: Duration) -> f32 {
    eased(1.0, 0.0, began, now, over)
}

/// Whether something begun at `began` and lasting `over` is still under way.
pub(super) fn during(began: Instant, now: Instant, over: Duration) -> bool {
    now.saturating_duration_since(began) < over
}

/// A nudge out and back: 0 at both ends, about 1 a third of the way.
pub(super) fn nudge(began: Instant, now: Instant, over: Duration) -> f32 {
    let t = (seconds(began, now) / over.as_secs_f32().max(1e-6)).clamp(0.0, 1.0);
    (t * std::f32::consts::PI).sin() * (1.0 - t) * 1.6
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn eased_starts_ends_and_rests() {
        let t0 = Instant::now();
        assert_eq!(eased(10.0, 30.0, t0, t0, ms(120)), 10.0);
        // Before its start it has not moved.
        assert_eq!(eased(10.0, 30.0, t0 + ms(50), t0, ms(120)), 10.0);
        // Half the time is well past half the way (it slows in).
        let middle = eased(10.0, 30.0, t0, t0 + ms(60), ms(120));
        assert!((middle - 27.5).abs() < 0.01, "{middle}");
        assert_eq!(eased(10.0, 30.0, t0, t0 + ms(120), ms(120)), 30.0);
        // At rest after: the same however much later.
        assert_eq!(eased(10.0, 30.0, t0, t0 + ms(5000), ms(120)), 30.0);
        assert!(during(t0, t0 + ms(119), ms(120)) && !during(t0, t0 + ms(120), ms(120)));
        assert_eq!(fading(t0, t0, CAP), 1.0);
        assert_eq!(fading(t0, t0 + CAP, CAP), 0.0);
        assert_eq!(nudge(t0, t0, BUMP), 0.0);
        assert!(nudge(t0, t0 + ms(60), BUMP) > 0.8);
        assert!(nudge(t0, t0 + BUMP, BUMP).abs() < 1e-5);
    }

    #[test]
    fn the_focus_spring_never_overshoots_and_comes_to_rest() {
        let t0 = Instant::now();
        let mut s = Spring::at(0.0, FOCUS, 0.25, t0);
        assert!(!s.moving(t0));
        s.aim(100.0, t0);
        assert!(s.moving(t0));
        assert_eq!(s.value(t0), 0.0);
        let mut last = 0.0;
        for i in 1..=400 {
            let v = s.value(t0 + ms(i));
            assert!(v >= last - 1e-3 && v <= 100.0 + 1e-3, "{i} ms: {v}");
            last = v;
        }
        // 90 % of the way at about 104 ms.
        let at = s.value(t0 + ms(104));
        assert!((at - 90.0).abs() < 1.5, "{at}");
        assert!(!s.moving(t0 + ms(400)));
        assert_eq!(s.value(t0 + ms(400)), 100.0);
    }

    #[test]
    fn a_new_target_keeps_the_place_and_the_speed() {
        let t0 = Instant::now();
        let mut s = Spring::at(0.0, FOCUS, 0.25, t0);
        s.aim(50.0, t0);
        let then = t0 + ms(40);
        let (at, speed) = s.state(then);
        assert!(speed > 0.0);
        s.aim(100.0, then);
        let (at2, speed2) = s.state(then);
        assert!((at - at2).abs() < 1e-3 && (speed - speed2).abs() < 1e-2);
        // Still moving on, never back.
        assert!(s.value(then + ms(10)) > at);
        s.jump(7.0, then);
        assert!(!s.moving(then));
        assert_eq!(s.value(then + ms(1)), 7.0);
    }

    #[test]
    fn the_opening_and_the_knob_end_where_they_should() {
        let t0 = Instant::now();
        for (kind, most) in [(OPEN, 1.01), (CARD, 1.02), (TOAST, 1.06), (KNOB, 1.06), (LEAVE, 1.001)] {
            let mut s = Spring::at(0.0, kind, 0.002, t0);
            s.aim(1.0, t0);
            let peak = (0..600).map(|i| s.value(t0 + ms(i))).fold(0.0, f32::max);
            assert!(peak <= most && peak >= 0.998, "{kind:?}: {peak}");
            assert!(!s.moving(t0 + ms(900)), "{kind:?}");
        }
        // The panel is 90 % open at about 175 ms.
        let mut s = Spring::at(0.0, OPEN, 0.002, t0);
        s.aim(1.0, t0);
        let at = s.value(t0 + ms(175));
        assert!((at - 0.9).abs() < 0.02, "{at}");
        // A spring left alone stops being asked for after two seconds at the latest.
        let mut slow = Spring::at(0.0, (1.0, 0.05), 0.0, t0);
        slow.aim(1.0, t0);
        assert!(!slow.moving(t0 + ms(2001)));
    }
}
