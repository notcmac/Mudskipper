//! Streamed textures finer than the title asks for (the texture detail's "1 level up" and
//! "2 levels up", 2026-12-30): textures further away are loaded as fine as near ones, while the
//! card has the memory for it.
//!
//! Each level up is up to four times the bytes of a texture, so the raise stands only while there
//! is room ([`Gate`]). The layer's caches give way first (they fill the card up to their own line,
//! so a raise that went at that line would never stand); it is taken back before the title's pool
//! (`crate::pager::hold`) and the streaming pressure ([`super::Pressure`]) have to give way for it,
//! and comes back only with far more room than it was taken back at, after a calm that doubles
//! each time it did not last.
//!
//! Stepped once a frame ([`tick`]); a band choice reads one number ([`now`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use super::{Figures, PRESSURE_LEVEL, figures, pressure_figures};

/// The most levels up: from the third band to the finest is two.
const MOST: u32 = 2;
/// Short frames (less those not) after which the raise is held back.
const SHORT_FRAMES: u32 = 8;
/// Frames with room, in a row, before it comes back; doubled for each time it did not last
/// [`LASTED`] frames, up to [`MOST_BOUNCES`] times.
const CALM_FRAMES: u32 = 450;
const MOST_BOUNCES: u32 = 5;
const LASTED: u32 = 18_000;

/// The levels the player asked for, and those in effect now.
static ASKED: AtomicU64 = AtomicU64::new(0);
static NOW: AtomicU64 = AtomicU64::new(0);

/// The levels every band is raised by now; read at every band the title chooses.
#[inline]
pub(crate) fn now() -> u32 {
    NOW.load(Relaxed) as u32
}

/// The player's texture detail above the title's choice, in levels; 0: none.
pub fn ask_texture_raise(levels: u32) {
    let levels = u64::from(levels.min(MOST));
    if ASKED.swap(levels, Relaxed) != levels {
        // (More only with the next frame's look at the card.)
        NOW.fetch_min(levels, Relaxed);
        tracing::info!("card memory: streamed textures {levels} levels above the title's choice asked for");
    }
}

/// Whether the raise asked for is held back, for the menu.
pub(super) fn held() -> bool {
    NOW.load(Relaxed) < ASKED.load(Relaxed)
}

/// The use from which the raise is held back: half the reserve under the target. (The layer's
/// caches give way from the whole reserve on, `Figures::past_kept`: they go first.)
fn short(f: &Figures) -> bool {
    f.used.saturating_add(f.reserve() / 2) > f.target()
}

/// Room for it to come back: twice the reserve under the target.
fn room(f: &Figures) -> bool {
    f.used.saturating_add(2 * f.reserve()) <= f.target()
}

/// One frame's figures for [`Gate::step`].
#[derive(Clone, Copy)]
struct Sample {
    /// The card is close to its budget, or the title was refused memory for its textures.
    short: bool,
    /// The card has room for the raise.
    room: bool,
}

struct Gate {
    open: bool,
    short: u32,
    calm: u32,
    /// The calm asked for, and the times in a row the raise did not last.
    wait: u32,
    bounces: u32,
    /// Frames since it opened.
    stood: u32,
}

impl Gate {
    /// Held back, and open with the first frame that has room.
    const NEW: Gate = Gate { open: false, short: 0, calm: 0, wait: 1, bounces: 0, stood: 0 };

    /// No raise is asked for: closed, and open again with the first frame that has room, or after
    /// the calm it still owes.
    fn close(&mut self) {
        if self.open {
            *self = Gate { bounces: self.bounces, ..Gate::NEW };
        }
    }

    /// Steps by one frame: whether the raise stands, if that changed.
    fn step(&mut self, s: Sample) -> Option<bool> {
        if self.open {
            self.stood = self.stood.saturating_add(1);
            self.short = if s.short { self.short + 1 } else { self.short.saturating_sub(1) };
            if self.short < SHORT_FRAMES {
                return None;
            }
            self.bounces = if self.stood >= LASTED { 0 } else { (self.bounces + 1).min(MOST_BOUNCES) };
            (self.open, self.short, self.calm, self.wait) = (false, 0, 0, CALM_FRAMES << self.bounces);
            return Some(false);
        }
        self.calm = if s.room && !s.short { self.calm + 1 } else { 0 };
        if self.calm < self.wait {
            return None;
        }
        (self.open, self.short, self.stood) = (true, 0, 0);
        Some(true)
    }
}

/// Once a frame of the title ([`super::pressure_tick`]).
pub(super) fn tick(frame: u64) {
    static LAST: AtomicU64 = AtomicU64::new(u64::MAX);
    static GATE: Mutex<(Gate, u64)> = Mutex::new((Gate::NEW, 0));
    static SAID: AtomicBool = AtomicBool::new(false);
    let asked = ASKED.load(Relaxed);
    if asked == 0 {
        NOW.store(0, Relaxed);
        // (Asked for again later, it looks for room first: the card may have filled meanwhile.)
        if let Ok(mut g) = GATE.try_lock() {
            g.0.close();
        }
        return;
    }
    if LAST.swap(frame, Relaxed) == frame {
        return;
    }
    let Ok(mut g) = GATE.try_lock() else { return };
    let (gate, seen) = &mut *g;
    let (refused, ..) = crate::pager::pressure_sample().unwrap_or_default();
    let refusing = refused > std::mem::replace(seen, refused);
    // (No figures: not known to have room, so no raise.)
    let card = pressure_figures(figures());
    let pressed = refusing || PRESSURE_LEVEL.load(Relaxed) > 0;
    let changed = gate.step(Sample { short: pressed || card.as_ref().is_some_and(short), room: card.as_ref().is_some_and(room) });
    let levels = if gate.open { asked } else { 0 };
    let more = NOW.swap(levels, Relaxed) < levels;
    let (used, budget) = card.map_or((0, 0), |f| (f.used >> 20, f.budget >> 20));
    if more {
        tracing::info!(
            "card memory: streamed textures up to {levels} levels finer than the title's choice from here on ({used} MB of \
             the card's {budget} MB in use)"
        );
    }
    match changed {
        // (Once in the log of every build: on a card at its limit it can come and go for hours.)
        Some(false) if !SAID.swap(true, Relaxed) => tracing::info!(
            refusing,
            "card memory: the finer streamed textures are held back, {used} MB of the card's {budget} MB in use; they come \
             back when there is room (said once)"
        ),
        Some(false) => tracing::debug!(refusing, used, budget, wait = gate.wait, "card memory: the finer streamed textures are held back"),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;
    const FINE: Sample = Sample { short: false, room: true };
    const NEAR: Sample = Sample { short: false, room: false };
    const SHORT: Sample = Sample { short: true, room: false };

    /// The frames of `s` until the gate changes, at most `most`.
    fn until(g: &mut Gate, s: Sample, most: u32) -> Option<(u32, bool)> {
        (1..=most).find_map(|n| g.step(s).map(|open| (n, open)))
    }

    #[test]
    fn a_raise_stands_from_the_first_frame_with_room_and_is_held_back_without() {
        let mut g = Gate::NEW;
        assert_eq!(until(&mut g, NEAR, 10_000), None, "no room known: no raise");
        assert_eq!(until(&mut g, FINE, 10), Some((1, true)));
        assert_eq!(until(&mut g, NEAR, 100_000), None, "between the two lines it stays");
        // A refused load now and then is none.
        for _ in 0..1000 {
            assert_eq!((g.step(SHORT), g.step(NEAR)), (None, None));
        }
        assert_eq!(until(&mut g, SHORT, 100), Some((SHORT_FRAMES, false)));
        assert_eq!(until(&mut g, NEAR, 100_000), None, "nor does it come back between them");
    }

    #[test]
    fn one_that_does_not_last_comes_back_later_each_time() {
        let mut g = Gate::NEW;
        assert_eq!(g.step(FINE), Some(true));
        let mut waits = Vec::new();
        for _ in 0..7 {
            assert_eq!(until(&mut g, SHORT, 100).map(|c| c.1), Some(false));
            waits.push(until(&mut g, FINE, 100_000).expect("back with room").0 / CALM_FRAMES);
        }
        assert_eq!(waits, [2, 4, 8, 16, 32, 32, 32]);
        // The calm is one without a break.
        until(&mut g, SHORT, 100);
        assert_eq!(until(&mut g, FINE, 1000), None);
        g.step(SHORT);
        assert_eq!(until(&mut g, FINE, 100_000), Some((32 * CALM_FRAMES, true)));
        // One that lasted starts again.
        assert_eq!(until(&mut g, NEAR, LASTED), None);
        until(&mut g, SHORT, 100);
        assert_eq!(until(&mut g, FINE, 100_000), Some((CALM_FRAMES, true)));
    }

    #[test]
    fn one_asked_for_again_looks_for_room_first() {
        let mut g = Gate::NEW;
        assert_eq!(g.step(FINE), Some(true));
        g.close();
        assert_eq!(until(&mut g, SHORT, 1000), None, "the card filled meanwhile");
        assert_eq!(until(&mut g, FINE, 10), Some((1, true)));
        // Off and on again does not shorten the calm of one that did not last.
        until(&mut g, SHORT, 100);
        g.close();
        assert_eq!(until(&mut g, FINE, 100_000), Some((2 * CALM_FRAMES, true)));
    }

    #[test]
    fn it_goes_before_the_target_and_comes_back_with_far_more_room() {
        for budget in [5 * GIB, 7 * GIB, 11 * GIB, 15 * GIB, 23 * GIB] {
            let at = |used: u64| Figures { budget, system: budget, used };
            let target = at(0).target();
            assert!(short(&at(target)) && !room(&at(target)), "at the target: {budget}");
            let first = (0..=target).step_by(16 << 20).find(|&used| short(&at(used))).expect("a line");
            let last = (0..=target).step_by(16 << 20).filter(|&used| room(&at(used))).last().expect("a line");
            assert!(first < target && first - last >= 256 << 20, "{budget}: {last} to {first}");
        }
    }
}
