//! The title's streaming pool held to what the card has room for (`CMAC_STREAM_POOL_HOLD`).
//!
//! The title keeps what it streamed until its pool is full: a constant of the
//! console it thinks it runs on, 6,236 MB on the larger one, and it asks the
//! card nothing. So the models and textures of places the player left long ago
//! pile up on the card. On a player's 12 GB card (3440x1440, 2026-12-25) the
//! streamed geometry grew from 1.4 to 2.4 GB between minute 27 and minute 40,
//! the card went 900 MB past what Windows allows it, Windows moved the rest to
//! the PC's memory, and the game fell to 13 frames a second and less.
//!
//! So while the card's use is over its target the pool's budget goes down, a
//! step at a time, from what the pool holds: the title is then refused as it is
//! on a console whose pool is full, and lets go of what it needs least by its
//! own order. Once the card has room again the budget goes back up a step at a
//! time, to the title's own. Never under [`FLOOR`]; and where the title is
//! refused for long at a budget it was lowered to, that much is what it shows,
//! and the budget stays above it for a while ([`Hold::least`]).
//!
//! `super::raise` is the other half (a pool that is full on a card with room).
//! Ours, 2026-12-25.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use super::{ARENA, ASKED, Locked, title, title_use};

/// What the budget goes down and up by at once.
const STEP: u64 = 64 << 20;
/// The least the pool is held to. (2,200 and 2,500 MB ran on a 6 GB card;
/// about 1.7 GB did not: `super::auto_stream_budget`.)
const FLOOR: u64 = 2600 << 20;
/// Frames over the target before the budget goes down.
const OVER: u32 = 8;
/// Frames between two steps down: the title's fit runs and what it lets go
/// leaves the card meanwhile.
const SETTLE: u32 = 30;
/// Frames with room on the card before a step up.
const CALM: u32 = 240;
/// Frames refused (less those not) at a lowered budget after which the pool
/// holds what the title shows.
const HUNGRY: u32 = 600;
/// Frames [`Hold::least`] stands.
const LEAST_FOR: u32 = 5400;

/// The title's own budget; 0: nothing is held.
static OWN: AtomicU64 = AtomicU64::new(0);
/// The pool cannot be lowered further for the card now ([`spent`]).
static SPENT: AtomicBool = AtomicBool::new(false);
/// The least the budget was lowered to since the start, and the steps down;
/// for [`minute`].
static LOWEST: AtomicU64 = AtomicU64::new(u64::MAX);
static STEPS: AtomicU64 = AtomicU64::new(0);

/// `CMAC_STREAM_POOL_HOLD` (on unless `0`), read once.
fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_STREAM_POOL_HOLD", "the title's streaming pool is held to what the card has room for")
}

/// One frame of the pool and the card.
#[derive(Clone, Copy)]
struct Sample {
    /// The title's own budget.
    own: u64,
    /// The pool's use and budget now.
    used: u64,
    budget: u64,
    /// The card's use is over its target.
    over: bool,
    /// The card has room for more than a step up.
    room: bool,
    /// A hand-out was refused for the budget this frame.
    refused: bool,
}

struct Hold {
    since: u32,
    over: u32,
    calm: u32,
    hungry: u32,
    /// The budget is not lowered under this for [`Hold::least_for`] frames.
    least: u64,
    least_for: u32,
}

impl Hold {
    const NEW: Hold = Hold { since: SETTLE, over: 0, calm: 0, hungry: 0, least: 0, least_for: 0 };

    fn floor(&self, own: u64) -> u64 {
        FLOOR.max(self.least).min(own)
    }

    /// The budget to set after this frame, if another.
    fn step(&mut self, s: Sample) -> Option<u64> {
        self.since = self.since.saturating_add(1);
        self.least_for = self.least_for.saturating_sub(1);
        if self.least_for == 0 {
            self.least = 0;
        }
        self.over = if s.over { self.over + 1 } else { 0 };
        let lowered = s.budget < s.own;
        self.hungry = match (lowered, s.refused) {
            (false, _) => 0,
            (true, true) => self.hungry + 1,
            (true, false) => self.hungry.saturating_sub(1),
        };
        if self.hungry >= HUNGRY {
            let to = (s.budget + 2 * STEP).min(s.own);
            (self.hungry, self.since, self.calm) = (0, 0, 0);
            (self.least, self.least_for) = (to, LEAST_FOR);
            return Some(to);
        }
        if self.over >= OVER {
            self.calm = 0;
            // (Down again once the title has let go of the step before, or takes long to.)
            if self.since < SETTLE || (lowered && s.used > s.budget && self.since < 8 * SETTLE) {
                return None;
            }
            let to = s.budget.min(s.used.div_ceil(STEP) * STEP).saturating_sub(STEP).max(self.floor(s.own));
            if to >= s.budget {
                return None;
            }
            self.since = 0;
            return Some(to);
        }
        self.calm = if s.room && lowered { self.calm + 1 } else { 0 };
        if self.calm >= CALM {
            (self.calm, self.since) = (0, 0);
            return Some((s.budget + STEP).min(s.own));
        }
        None
    }
}

/// The arena is open and the title's budget set ([`super::open`]). Not where
/// the launch named a budget: that one stands.
pub(super) fn arm() {
    SPENT.store(false, Relaxed);
    let on = !cfg!(test) && enabled() && ASKED.load(Relaxed) == 0;
    OWN.store(if on { title_use().1 } else { 0 }, Relaxed);
}

/// Whether the pool gives the card no more: held at its least, or not held at
/// all by the switch. (`crate::cardmem::pressure_tick`: the far textures are
/// thinned after that only.)
pub(crate) fn spent() -> bool {
    OWN.load(Relaxed) == 0 || SPENT.load(Relaxed)
}

/// Once a frame of the title (`crate::cardmem::pressure_tick`).
pub(crate) fn tick(frame: u64) {
    static LAST: AtomicU64 = AtomicU64::new(u64::MAX);
    static HOLD: Mutex<(Hold, u64)> = Mutex::new((Hold::NEW, 0));
    let own = OWN.load(Relaxed);
    if own == 0 || ARENA[1].load(Relaxed) == 0 || LAST.swap(frame, Relaxed) == frame {
        return;
    }
    let Some(card) = crate::cardmem::pressure_figures(crate::cardmem::figures()) else { return };
    let Ok(mut g) = HOLD.try_lock() else { return };
    let (hold, seen) = &mut *g;
    let total = super::REFUSED_TOTAL.load(Relaxed);
    let refused = total.saturating_sub(std::mem::replace(seen, total)) > 0;
    let (used, budget) = title_use();
    let target = card.target();
    let s = Sample {
        own,
        used,
        budget,
        over: card.used > target,
        room: card.used.saturating_add(4 * STEP) <= target,
        refused,
    };
    SPENT.store(s.over && budget <= hold.floor(own), Relaxed);
    let Some(to) = hold.step(s) else { return };
    {
        // Under the title's lock, as its pager reads it.
        let l = Locked::take();
        // SAFETY: the title's pool budget, eight bytes in its image, written under its lock.
        unsafe { (title().budget as *mut u64).write_volatile(to) };
        if to < l.used() {
            // As a refused hand-out says it: the title's fit lets go of what it needs least.
            l.starve();
        }
    }
    if to < budget {
        STEPS.fetch_add(1, Relaxed);
        LOWEST.fetch_min(to, Relaxed);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::info!(
                "streamed memory: the card is over its target ({} of {} MB), so the title's pool is held to {} MB of its {} MB \
                 and lets go of what it needs least (CMAC_STREAM_POOL_HOLD; said once, then in each minute's line)",
                card.used >> 20,
                target >> 20,
                to >> 20,
                own >> 20
            );
        });
    }
}

/// What the minute's line of the streamed memory says of the pool: its use,
/// its budget now and the title's own, and how far it was lowered.
pub(super) fn minute() -> String {
    let (used, budget) = title_use();
    let own = OWN.load(Relaxed);
    let mb = |b: u64| b >> 20;
    let lowest = LOWEST.load(Relaxed);
    let held = if lowest == u64::MAX { "never lowered for the card".to_owned() } else { format!("lowered {} times for the card, to {} MB at the least", STEPS.load(Relaxed), mb(lowest)) };
    format!("the title's pool holds {} MB of its budget of {} MB (its own: {} MB; {held})", mb(used), mb(budget), mb(own))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;
    const OWN_MB: u64 = 6236 * MB;

    fn sample() -> Sample {
        Sample { own: OWN_MB, used: 4000 * MB, budget: OWN_MB, over: false, room: true, refused: false }
    }

    #[test]
    fn a_card_with_room_leaves_the_titles_budget() {
        let mut h = Hold::NEW;
        assert!((0..5000).all(|_| h.step(sample()).is_none()));
        // Nor does a look or two over the target.
        assert!((0..OVER - 1).all(|_| h.step(Sample { over: true, ..sample() }).is_none()));
    }

    #[test]
    fn over_the_target_it_goes_down_from_the_use_to_the_floor_and_no_further() {
        let mut h = Hold::NEW;
        let mut s = Sample { over: true, room: false, ..sample() };
        let mut seen = Vec::new();
        for _ in 0..20_000 {
            if let Some(to) = h.step(s) {
                seen.push(to);
                (s.budget, s.used) = (to, s.used.min(to));
            }
        }
        // The first step is under what the pool holds, not under the title's budget.
        assert!(seen[0] < 4000 * MB && seen[0] >= 4000 * MB - 2 * STEP, "{}", seen[0] / MB);
        assert!(seen.windows(2).all(|w| w[1] < w[0]));
        assert_eq!(*seen.last().unwrap(), FLOOR);
    }

    #[test]
    fn it_waits_for_the_title_to_let_go() {
        let mut h = Hold::NEW;
        let s = Sample { over: true, room: false, budget: 3900 * MB, ..sample() };
        let first = (1..).find(|_| h.step(s).is_some()).unwrap();
        // The pool still holds more than the budget: the next step takes longer.
        let next = (1..).find(|_| h.step(s).is_some()).unwrap();
        assert!(first >= OVER && next >= 8 * SETTLE - 1, "{first} {next}");
    }

    #[test]
    fn with_room_it_comes_back_to_the_titles_own() {
        let mut h = Hold::NEW;
        let mut s = Sample { budget: 3000 * MB, used: 2900 * MB, ..sample() };
        for _ in 0..100_000 {
            if let Some(to) = h.step(s) {
                assert!(to > s.budget);
                s.budget = to;
            }
        }
        assert_eq!(s.budget, OWN_MB);
        // Without room it stays.
        let mut h = Hold::NEW;
        let s = Sample { budget: 3000 * MB, room: false, ..sample() };
        assert!((0..5000).all(|_| h.step(s).is_none()));
    }

    #[test]
    fn refused_for_long_it_gives_the_title_more_and_stays_above() {
        let mut h = Hold::NEW;
        let mut s = Sample { budget: 3000 * MB, used: 3000 * MB, over: true, room: false, refused: true, ..sample() };
        h.since = 0;
        let mut up = None;
        for _ in 0..HUNGRY + 1 {
            if let Some(to) = h.step(s) {
                if to > s.budget {
                    up = Some(to);
                    s.budget = to;
                    break;
                }
                (s.budget, s.used) = (to, to);
            }
        }
        let up = up.expect("given more");
        // Over the target still: not under that for a while.
        s.refused = false;
        for _ in 0..LEAST_FOR - 1 {
            if let Some(to) = h.step(s) {
                assert!(to >= up);
                s.budget = to;
            }
        }
    }
}
