//! DLSS-G through Streamline taken up again after it stopped showing
//! generated frames: switched off at one present and on at the next.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later), v0.9.0,
//! `larp-gpu/src/dlssfg.rs` `streamline_frame` (its re-arm on a window's
//! regained focus, its stuck retries and their cooldown: vodka issues #67,
//! #205 and #227) and `streamline.rs` `dlssg_rearm`; ported 2026-12-22.
//! Vodka's counters are statics of its present; here they are one value
//! ([`Rearm`]) with no clock and no window of its own, so its steps are
//! tested. `CMAC_SL_REARM=0` leaves DLSS-G as it is, as before.
//!
//! Kept ours: vodka retries every 15 seconds for as long as one frame a
//! present is shown. Here that goes on only in a run where DLSS-G has shown
//! a generated frame ([`Rearm::shown`] with 2 or more): one that never did
//! is tried three times and then left alone.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Presents in a row with one frame shown at each before DLSS-G counts as stuck.
const STUCK_AFTER: u32 = 90;
/// Tries before the pause of [`COOLDOWN`].
const STUCK_TRIES: u32 = 3;
const COOLDOWN: Duration = Duration::from_secs(15);

/// `CMAC_SL_REARM` (on unless `0` or `off`), read once and said once.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_SL_REARM", "Streamline DLSS-G is switched off and on again when it stops showing generated frames")
}

/// Why DLSS-G is switched off and on again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Why {
    /// The window has the focus again (Alt+Tab back into the game).
    Focus,
    /// One frame shown at each of [`STUCK_AFTER`] presents, for the n-th time.
    Stuck(u32),
    /// Still so [`COOLDOWN`] after the last of [`STUCK_TRIES`] tries.
    Cooldown,
}

#[derive(Debug, Default)]
pub(super) struct Rearm {
    /// The window did not have the focus at the last present with inputs.
    away: bool,
    /// Presents in a row with one frame shown.
    stuck: u32,
    tries: u32,
    last_try: Option<Instant>,
    /// DLSS-G has shown a generated frame in this run.
    worked: bool,
    /// To be switched off at the next present ([`Rearm::shown`] asked).
    due: Option<Why>,
}

impl Rearm {
    /// Before a present with inputs, DLSS-G on (`on`) or not: whether it is
    /// to be switched off for this one. Off already (a pause), the next
    /// switch on is a fresh start and nothing is due.
    pub(super) fn before(&mut self, focused: bool, on: bool) -> Option<Why> {
        let regained = focused && std::mem::replace(&mut self.away, !focused);
        if !focused {
            self.away = true;
        }
        let due = self.due.take();
        if regained {
            // The tries are for a game that is played: a new start for them.
            (self.stuck, self.tries, self.last_try) = (0, 0, None);
        }
        if !on {
            return None;
        }
        if regained { Some(Why::Focus) } else { due }
    }

    /// After a present with DLSS-G on: `presented` frames shown since it was
    /// last asked (1 where it could not be asked).
    pub(super) fn shown(&mut self, now: Instant, focused: bool, presented: u32) {
        if presented >= 2 {
            self.worked = true;
            (self.stuck, self.tries, self.last_try) = (0, 0, None);
            return;
        }
        if !focused {
            // Windows holds the frames of a window in the background back; no try is spent on that.
            self.stuck = 0;
            return;
        }
        if self.tries < STUCK_TRIES {
            self.stuck += 1;
            if self.stuck >= STUCK_AFTER {
                self.stuck = 0;
                self.tries += 1;
                self.last_try = Some(now);
                self.due = Some(Why::Stuck(self.tries));
            }
        } else if self.worked && self.last_try.is_some_and(|t| now.saturating_duration_since(t) >= COOLDOWN) {
            (self.stuck, self.tries, self.last_try) = (0, 0, Some(now));
            self.due = Some(Why::Cooldown);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stuck(r: &mut Rearm, now: Instant, presents: u32) -> u32 {
        let mut asked = 0;
        for _ in 0..presents {
            r.shown(now, true, 1);
            asked += u32::from(r.before(true, true).is_some());
        }
        asked
    }

    #[test]
    fn a_regained_focus_switches_it_off_once() {
        let mut r = Rearm::default();
        assert_eq!(r.before(true, true), None, "played on");
        assert_eq!(r.before(false, true), None, "Alt+Tab away");
        assert_eq!(r.before(false, true), None);
        assert_eq!(r.before(true, true), Some(Why::Focus), "and back");
        assert_eq!(r.before(true, true), None, "once");
        // Back into a paused game: the next switch on is a fresh start.
        assert_eq!(r.before(false, true), None);
        assert_eq!(r.before(true, false), None);
        assert_eq!(r.before(true, true), None);
    }

    #[test]
    fn stuck_presents_are_tried_three_times_then_after_a_pause() {
        let start = Instant::now();
        let mut r = Rearm::default();
        r.shown(start, true, 2);
        assert_eq!(stuck(&mut r, start, 89), 0);
        r.shown(start, true, 1);
        assert_eq!(r.before(true, true), Some(Why::Stuck(1)));
        assert_eq!(stuck(&mut r, start, 90), 1);
        assert_eq!(stuck(&mut r, start, 90), 1);
        assert_eq!(stuck(&mut r, start + Duration::from_secs(14), 1000), 0, "three tries are spent");
        r.shown(start + Duration::from_secs(15), true, 1);
        assert_eq!(r.before(true, true), Some(Why::Cooldown));
        // A generated frame shown again: all as new.
        r.shown(start, true, 2);
        assert_eq!((r.stuck, r.tries, r.last_try), (0, 0, None));
    }

    #[test]
    fn a_run_that_never_showed_a_generated_frame_is_left_alone_after_three_tries() {
        let start = Instant::now();
        let mut r = Rearm::default();
        assert_eq!(stuck(&mut r, start, 270), 3);
        assert_eq!(stuck(&mut r, start + Duration::from_secs(600), 1000), 0);
        // Alt+Tab back gives it three more.
        assert_eq!(r.before(false, true), None);
        assert_eq!(r.before(true, true), Some(Why::Focus));
        assert_eq!(stuck(&mut r, start, 90), 1);
    }

    #[test]
    fn nothing_is_counted_in_the_background() {
        let start = Instant::now();
        let mut r = Rearm::default();
        assert_eq!(stuck(&mut r, start, 89), 0);
        r.shown(start, false, 1);
        assert_eq!(stuck(&mut r, start, 89), 0, "counted from new");
        for _ in 0..500 {
            r.shown(start, false, 1);
        }
        assert_eq!(r.due, None);
    }
}
