//! First person from a controller (2026-12-25): View and a click of the right stick
//! together, in either order, as F7 on the keyboard. Every button of the
//! pad is the title's already: View alone is its map, the right stick's click looks behind.
//!
//! View on its own is held back for [`WAIT`], so that the map does not open on the way to the two
//! together. A tap shorter than that is given to the title as a tap of [`TAP`] once it is let go.
//! The settings menu's own View + Menu reads the pad before this, and gains by it: the map no
//! longer opens under it.
//!
//! A chord set in `controls.ini` (`pad_first_person`, `pad_menu`, 2026-12-30) may begin with any
//! of its buttons, so each of them waits as View does, and none of them is the title's while the
//! chord is held. A button of no chord never waits, and without a line only View does.

use std::time::{Duration, Instant};

use mudskipper_menu::keys::bind::{Chords, PAD_LINES, PadAction};

#[cfg(test)]
use super::RIGHT_STICK;
use super::{PADS, PadState, VIEW};

/// How long View waits for the stick's click: under what a hand notices on the map's opening.
const WAIT: Duration = Duration::from_millis(140);
/// How long a tap of View that was over before [`WAIT`] is given to the title for.
const TAP: Duration = Duration::from_millis(60);
#[cfg(test)]
const BOTH: u32 = VIEW | RIGHT_STICK;
/// The bits a pad's buttons have.
const BITS: usize = 14;

/// A button that begins a chord.
#[derive(Clone, Copy, Debug, Default)]
struct Begins {
    /// It is down and held back since then.
    waits: Option<Instant>,
    /// It is down and the title has it.
    given: bool,
    /// A tap is given to the title until then.
    tap: Option<Instant>,
}

#[derive(Clone, Copy, Debug, Default)]
struct One {
    begins: [Begins; BITS],
    /// The chord that was pressed: none of its buttons is the title's until all are let go.
    taken: u32,
    /// It is first person's.
    first_person: bool,
}

/// What the buttons of the chords are doing on each pad.
#[derive(Debug)]
pub(super) struct ViewChord {
    pads: [One; PADS],
    /// The chords, in [`PadAction`]'s order.
    chords: [Chords; PAD_LINES.len()],
}

impl Default for ViewChord {
    fn default() -> ViewChord {
        ViewChord { pads: Default::default(), chords: PAD_LINES.map(|(_, chords)| chords) }
    }
}

impl ViewChord {
    /// With the chords as they are set now.
    pub(super) fn with(&mut self, chords: [Chords; PAD_LINES.len()]) -> &mut ViewChord {
        if self.chords != chords {
            *self = ViewChord { pads: Default::default(), chords };
        }
        self
    }

    /// The chords that are taken from the title (first person's, and the menu's where they are
    /// the player's own: the default ones are pressed under a menu that takes the pad anyway),
    /// with whether each is first person's; and the buttons that wait.
    fn rules(&self) -> (impl Iterator<Item = (u32, bool)> + Clone + use<>, u32) {
        const FIRST_PERSON: usize = PadAction::FirstPerson as usize;
        let all = self.chords;
        let own = |action: usize, chord: u32| !PAD_LINES[action].1.contains(&chord);
        let each = (0..all.len()).flat_map(move |action| all[action].into_iter().map(move |chord| (action, chord))).filter(|c| c.1 != 0);
        let waits = each.clone().fold(0, |waits, (action, chord)| waits | if own(action, chord) { chord } else { chord & VIEW });
        let taken = each.filter(move |&(action, chord)| action == FIRST_PERSON || own(action, chord));
        (taken.map(|(action, chord)| (chord, action == FIRST_PERSON)), waits)
    }

    /// Takes the chords' buttons out of `pads` where they are not the title's, as of `now`. True
    /// while first person's chord is held on a pad. With the title's `map` open they are its own.
    pub(super) fn read(&mut self, pads: &mut [Option<PadState>; PADS], now: Instant, map: bool) -> bool {
        let (chords, waits) = self.rules();
        let mut held = false;
        for (one, pad) in self.pads.iter_mut().zip(pads.iter_mut()) {
            let Some(pad) = pad else {
                *one = One::default();
                continue;
            };
            let down = pad.buttons;
            if down & one.taken == 0 {
                one.taken = 0;
            }
            if one.taken == 0
                && !map
                && let Some((chord, first_person)) = chords.clone().find(|&(chord, _)| down & chord == chord)
            {
                (one.taken, one.first_person) = (chord, first_person);
            }
            if one.taken != 0 {
                pad.buttons &= !one.taken;
                held |= one.first_person;
            }
            for (n, begins) in one.begins.iter_mut().enumerate() {
                let button = 1 << n;
                if waits & button == 0 {
                    continue;
                }
                if one.taken & button != 0 {
                    *begins = Begins::default();
                } else if down & button != 0 {
                    let since = *begins.waits.get_or_insert(now);
                    if begins.given || map || now.duration_since(since) >= WAIT {
                        (begins.given, begins.tap) = (true, None);
                    } else {
                        pad.buttons &= !button;
                    }
                } else {
                    if begins.waits.take().is_some() && !std::mem::take(&mut begins.given) {
                        begins.tap = Some(now + TAP);
                    }
                    if begins.tap.is_some_and(|until| now < until) {
                        pad.buttons |= button;
                    } else {
                        begins.tap = None;
                    }
                }
            }
        }
        held
    }
}

/// Chords of the player's own.
#[cfg(test)]
mod own_tests {
    use super::super::{A, LEFT_SHOULDER, LEFT_STICK, MENU, RIGHT_SHOULDER, X};
    use super::*;

    fn through(chords: [Chords; 2], steps: &[(u64, u32)]) -> Vec<(u32, bool)> {
        let (mut chord, began) = (ViewChord::default(), Instant::now());
        steps
            .iter()
            .map(|&(ms, buttons)| {
                let mut pads = [None; PADS];
                pads[0] = Some(PadState { buttons, ..Default::default() });
                let held = chord.with(chords).read(&mut pads, began + Duration::from_millis(ms), false);
                (pads[0].unwrap().buttons, held)
            })
            .collect()
    }

    /// Whatever begins a chord, the title does not act on it.
    #[test]
    fn a_chord_of_ones_own_may_begin_with_any_of_its_buttons() {
        const CHORD: u32 = LEFT_SHOULDER | X;
        let chords = [[VIEW | MENU, 0], [CHORD, 0]];
        for first in [LEFT_SHOULDER, X] {
            let given = through(chords, &[(0, first | A), (100, first), (120, CHORD), (400, CHORD), (410, first), (900, first), (910, 0), (920, 0)]);
            assert_eq!(given[0], (A, false), "a button of no chord does not wait");
            assert!(given[1..].iter().all(|g| g.0 == 0), "{given:?}");
            assert_eq!(given.iter().map(|g| g.1).collect::<Vec<_>>(), [false, false, true, true, true, true, false, false]);
            // Alone it is the title's: held after the wait, a tap when it is over.
            let given = through(chords, &[(0, first), (139, first), (140, first), (300, 0), (1000, first), (1050, 0), (1109, 0), (1110, 0)]);
            assert_eq!(given.iter().map(|g| g.0).collect::<Vec<_>>(), [0, 0, first, 0, 0, first, first, 0]);
        }
    }

    /// Three buttons, and the menu's: taken from the title, but not first person.
    #[test]
    fn the_menus_own_chord_is_not_the_titles_either() {
        const CHORD: u32 = LEFT_STICK | RIGHT_STICK | RIGHT_SHOULDER;
        let given = through([[CHORD, 0], [0, 0]], &[(0, LEFT_STICK), (50, LEFT_STICK | RIGHT_SHOULDER), (100, CHORD), (110, 0), (120, RIGHT_STICK | VIEW)]);
        assert_eq!(given.iter().map(|g| g.0).collect::<Vec<_>>(), [0, 0, 0, 0, VIEW], "View is in no chord here: it does not wait");
        assert!(given.iter().all(|g| !g.1));
    }

    /// The buttons that wait without a line: View, and no other.
    #[test]
    fn only_view_waits_by_default() {
        let chord = ViewChord::default();
        assert_eq!(chord.rules().1, VIEW);
        assert_eq!(chord.rules().0.collect::<Vec<_>>(), [(VIEW | RIGHT_STICK, true)]);
        // The same chords by a line are the same.
        let mut same = ViewChord::default();
        assert_eq!(same.with([[VIEW | MENU, 0], [VIEW | RIGHT_STICK, 0]]).rules().1, VIEW);
        // Every other button goes through as it is, in every order.
        let steps: Vec<(u64, u32)> = (0..BITS as u64).map(|n| (n * 7, 1 << n)).filter(|s| s.1 != VIEW).collect();
        let given = through(PAD_LINES.map(|(_, c)| c), &steps);
        assert!(given.iter().zip(&steps).all(|(g, s)| *g == (s.1, false)), "{given:?}");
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