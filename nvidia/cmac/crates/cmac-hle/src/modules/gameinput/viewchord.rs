//! First person from a controller (2026-12-25, the owner: "give a keybind for controller for first
//! person too"): View and a click of the right stick together, in either order, as F7 on the
//! keyboard. Every button of the pad is the title's already: View alone is its map, the right
//! stick's click looks behind.
//!
//! View on its own is held back for [`WAIT`], so that the map does not open on the way to the two
//! together. A tap shorter than that is given to the title as a tap of [`TAP`] once it is let go.
//! The settings menu's own View + Menu reads the pad before this, and gains by it: the map no
//! longer opens under it.

use std::time::{Duration, Instant};

use super::{PADS, PadState, RIGHT_STICK, VIEW};

/// How long View waits for the stick's click: under what a hand notices on the map's opening.
const WAIT: Duration = Duration::from_millis(140);
/// How long a tap of View that was over before [`WAIT`] is given to the title for.
const TAP: Duration = Duration::from_millis(60);
const BOTH: u32 = VIEW | RIGHT_STICK;

#[derive(Clone, Copy, Debug, Default)]
struct One {
    /// View is down and held back since then.
    waits: Option<Instant>,
    /// View is down and the title has it.
    given: bool,
    /// A tap is given to the title until then.
    tap: Option<Instant>,
    /// Both were pressed: neither is the title's until both are let go.
    both: bool,
}

/// What each pad's View is doing.
#[derive(Debug, Default)]
pub(super) struct ViewChord([One; PADS]);

impl ViewChord {
    /// Takes the two buttons out of `pads` where they are not the title's, as of `now`. True while
    /// the two are held together on a pad. With the title's `map` open they are its own.
    pub(super) fn read(&mut self, pads: &mut [Option<PadState>; PADS], now: Instant, map: bool) -> bool {
        let mut held = false;
        for (one, pad) in self.0.iter_mut().zip(pads.iter_mut()) {
            let Some(pad) = pad else {
                *one = One::default();
                continue;
            };
            let down = pad.buttons & BOTH;
            if one.both && down == 0 {
                one.both = false;
            }
            if one.both || (down == BOTH && !map) {
                *one = One { both: true, ..One::default() };
                pad.buttons &= !BOTH;
                held = true;
            } else if down & VIEW != 0 {
                let since = *one.waits.get_or_insert(now);
                if one.given || map || now.duration_since(since) >= WAIT {
                    (one.given, one.tap) = (true, None);
                } else {
                    pad.buttons &= !VIEW;
                }
            } else {
                if one.waits.take().is_some() && !std::mem::take(&mut one.given) {
                    one.tap = Some(now + TAP);
                }
                if one.tap.is_some_and(|until| now < until) {
                    pad.buttons |= VIEW;
                } else {
                    one.tap = None;
                }
            }
        }
        held
    }
}

#[cfg(test)]
mod tests {
    use super::super::MENU;
    use super::*;

    /// One pad through `steps` of (milliseconds, buttons): what the title is given at each, and
    /// whether the two are held together.
    fn through(map: bool, steps: &[(u64, u32)]) -> Vec<(u32, bool)> {
        let (mut chord, began) = (ViewChord::default(), Instant::now());
        steps
            .iter()
            .map(|&(ms, buttons)| {
                let mut pads = [None; PADS];
                pads[1] = Some(PadState { buttons, ..Default::default() });
                let held = chord.read(&mut pads, began + Duration::from_millis(ms), map);
                (pads[1].unwrap().buttons, held)
            })
            .collect()
    }

    #[test]
    fn both_together_in_either_order_are_the_view_and_not_the_titles() {
        // View first: the title never hears of it, nor as the two are let go one after the other.
        let given = through(false, &[(0, VIEW), (90, VIEW), (100, BOTH), (300, BOTH), (310, VIEW), (500, VIEW), (510, 0), (520, 0)]);
        assert_eq!(given, [(0, false), (0, false), (0, true), (0, true), (0, true), (0, true), (0, false), (0, false)]);
        // The stick first: it looks behind until View comes.
        let given = through(false, &[(0, RIGHT_STICK), (200, BOTH), (210, RIGHT_STICK), (220, 0), (230, RIGHT_STICK)]);
        assert_eq!(given, [(RIGHT_STICK, false), (0, true), (0, true), (0, false), (RIGHT_STICK, false)]);
    }

    #[test]
    fn view_alone_is_the_titles_a_moment_later() {
        // Held: from the wait's end until it is let go, no second press after.
        let given = through(false, &[(0, VIEW | MENU), (139, VIEW), (140, VIEW), (900, VIEW), (910, 0), (920, 0)]);
        assert_eq!(given.iter().map(|g| g.0).collect::<Vec<_>>(), [MENU, 0, VIEW, VIEW, 0, 0]);
        // A quick tap: a press of its own once it is over, and once only.
        let given = through(false, &[(0, VIEW), (50, 0), (100, 0), (109, 0), (110, 0), (200, 0)]);
        assert_eq!(given.iter().map(|g| g.0).collect::<Vec<_>>(), [0, VIEW, VIEW, VIEW, 0, 0]);
        assert!(given.iter().all(|g| !g.1));
        // On the map nothing waits and nothing is taken.
        let given = through(true, &[(0, VIEW), (10, BOTH), (20, 0)]);
        assert_eq!(given, [(VIEW, false), (BOTH, false), (0, false)]);
    }
}