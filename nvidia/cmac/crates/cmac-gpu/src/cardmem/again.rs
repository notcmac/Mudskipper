//! When something the system refused the memory for is asked for again.
//!
//! [`super::commit`] makes a refused call once more at once, after what nothing
//! uses was given back. What is refused then too was missing until the next
//! start: a texture read as nothing, a buffer kept its old bytes. Now whoever
//! lacks something says so at a [`Gate`] of its own, keeps what it needs to ask
//! again, and asks when the gate lets it:
//! - one thing after a pause that doubles with each refusal ([`FIRST_MS`] up to
//!   [`LONGEST_MS`]), so that nothing is asked for over and over near the
//!   card's limit;
//! - one thing sooner where memory was given back since ([`Room`]: the figures
//!   the layer has anyway, nothing is counted here), but not for what a refused
//!   call gave back itself ([`SETTLE_MS`]);
//! - once one was made, up to [`MOST`] a frame until all are there or one is
//!   refused again.
//!
//! With nothing lacking a gate costs one load ([`Gate::due`]).
//!
//! 2026-12-30.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The pause after a first refusal, and the longest one.
const FIRST_MS: u64 = 1_000;
const LONGEST_MS: u64 = 30_000;
/// Memory given back ends a pause early, but no sooner after the last try than
/// this, nor than an eighth of the pause.
const SOONEST_MS: u64 = 250;
/// This much given back is worth a try.
const BACK: u64 = 64 << 20;
/// What a refused call gives back itself ([`super::commit::gave_at`]) was not
/// enough for it and is no reason to try sooner, or each try would be the reason
/// for the next. The figures show it late: they may be older than it, the PC's is
/// taken once a second, and idle copies go sooner for three seconds after it
/// (`crate::host::relieve`). So room is measured from the figures as they are this
/// long after it.
const SETTLE_MS: u64 = 5_000;
/// The most asked for in a frame while nothing is refused.
const MOST: usize = 4;
/// A gate says that something was refused at most this often.
const SAY_MS: u64 = 10_000;
/// With no frame begun (a load), a frame's worth is let through this often.
const NO_FRAME_MS: u64 = 50;

/// The room there is, as last seen: the card's memory in use, and what the PC
/// has left to commit; and when a refused call last gave memory back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Room {
    used: Option<u64>,
    left: Option<u64>,
    gave: Option<u64>,
}

impl Room {
    fn now() -> Room {
        Room { used: super::last_figures().map(|f| f.used), left: crate::commit::left(), gave: super::commit::gave_at() }
    }

    /// Whether [`BACK`] or more was given back since `before`.
    fn more_than(self, before: Room) -> bool {
        let fell = |from: Option<u64>, to: Option<u64>| from.zip(to).is_some_and(|(from, to)| from >= to.saturating_add(BACK));
        fell(before.used, self.used) || fell(self.left, before.left)
    }
}

/// When the next try is let through.
struct Pace {
    /// 0: nothing refused since the last one made.
    pause: u64,
    until: u64,
    /// The last try let through, and the frame then.
    last: u64,
    frame: u64,
    /// The room at the refusal that began or lengthened the pause, or since, and
    /// when it was taken ([`SETTLE_MS`]).
    room: Room,
    taken: u64,
}

impl Pace {
    const fn new() -> Pace {
        Pace { pause: 0, until: 0, last: 0, frame: u64::MAX, room: Room { used: None, left: None, gave: None }, taken: 0 }
    }

    /// How many things may be asked for again at `now`.
    fn ask(&mut self, now: u64, frame: u64, room: Room) -> usize {
        if self.pause == 0 {
            if self.frame == frame && now < self.last.saturating_add(NO_FRAME_MS) {
                return 0;
            }
            (self.frame, self.last) = (frame, now);
            return MOST;
        }
        if room.gave.is_some_and(|gave| self.taken < gave.saturating_add(SETTLE_MS)) {
            (self.room, self.taken) = (room, now);
        }
        let back = room.more_than(self.room) && now >= self.last.saturating_add(SOONEST_MS.max(self.pause / 8));
        if now < self.until && !back {
            return 0;
        }
        // (The next is as far off again: a try nobody hears the end of holds up nothing.)
        (self.frame, self.last, self.until) = (frame, now, now.saturating_add(self.pause));
        1
    }

    /// Something was refused at `now`: `again` where it was a try let through
    /// here. Any other changes nothing while a pause runs.
    fn refused(&mut self, now: u64, room: Room, again: bool) {
        if self.pause != 0 && !again {
            return;
        }
        self.pause = if self.pause == 0 { FIRST_MS } else { self.pause.saturating_mul(2).min(LONGEST_MS) };
        (self.last, self.until, self.room, self.taken) = (now, now.saturating_add(self.pause), room, now);
    }

    fn made(&mut self) {
        self.pause = 0;
    }
}

/// What came of the refusals since the last line that said all is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Count {
    since: u64,
    refused: u64,
    tried: u64,
    made: u64,
}

const NONE: Count = Count { since: 0, refused: 0, tried: 0, made: 0 };

struct State {
    pace: Pace,
    count: Count,
    /// When a refusal was last said, and whether that one's end is still to be.
    said: Option<u64>,
    telling: bool,
}

impl State {
    const fn new() -> State {
        State { pace: Pace::new(), count: NONE, said: None, telling: false }
    }

    /// Whether it is to be said.
    fn refused(&mut self, now: u64, room: Room) -> bool {
        self.pace.refused(now, room, false);
        if self.count.refused == 0 {
            self.count.since = now;
        }
        self.count.refused += 1;
        let say = !self.telling && self.said.is_none_or(|at| now >= at.saturating_add(SAY_MS));
        if say {
            (self.telling, self.said) = (true, Some(now));
        }
        say
    }

    fn tried(&mut self, now: u64, room: Room, made: bool) {
        self.count.tried += 1;
        if made {
            self.count.made += 1;
            self.pace.made();
        } else {
            self.pace.refused(now, room, true);
        }
    }

    /// Nothing is lacking any more: the counts, if that is to be said.
    fn all_there(&mut self) -> Option<Count> {
        self.pace.made();
        std::mem::take(&mut self.telling).then(|| std::mem::replace(&mut self.count, NONE))
    }
}

/// One place's refused things: when it may ask for them again, and its two
/// lines in the log. The things are the place's own to keep; each call says how
/// many it keeps by then.
pub(crate) struct Gate {
    what: &'static str,
    lacking: AtomicUsize,
    state: Mutex<State>,
}

impl Gate {
    /// `what`: the things, as the lines name them.
    pub(crate) const fn new(what: &'static str) -> Gate {
        Gate { what, lacking: AtomicUsize::new(0), state: Mutex::new(State::new()) }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One thing more was refused for want of memory and is kept to be asked
    /// for again: `lacking` are.
    pub(crate) fn refused(&self, lacking: usize) {
        let (now, room) = (crate::host::now_ms(), Room::now());
        let say = self.state().refused(now, room);
        self.lacking.store(lacking, Relaxed);
        if say {
            tracing::warn!(
                what = self.what,
                lacking,
                card_used_mb = room.used.map(|b| b >> 20),
                commit_left_mb = room.left.map(|b| b >> 20),
                "card memory: refused for want of memory; asked for again after a pause and when memory is given back"
            );
        }
    }

    /// How many of them may be asked for again now. After one that is refused
    /// the caller asks for no other.
    #[inline]
    pub(crate) fn due(&self) -> usize {
        if self.lacking.load(Relaxed) == 0 { 0 } else { self.due_now() }
    }

    #[cold]
    fn due_now(&self) -> usize {
        let (now, frame, room) = (crate::host::now_ms(), crate::frame::current(), Room::now());
        self.state().pace.ask(now, frame, room)
    }

    /// One let through by [`Gate::due`] was made, or refused again: `lacking`
    /// are kept now.
    pub(crate) fn tried(&self, made: bool, lacking: usize) {
        let (now, room) = (crate::host::now_ms(), Room::now());
        self.state().tried(now, room, made);
        self.left(lacking);
    }

    /// Memory of the kind they lack was had for something else: the pause is over.
    pub(crate) fn room(&self) {
        self.state().pace.made();
    }

    /// `lacking` are kept now: the others came, or nobody wants them any more.
    pub(crate) fn left(&self, lacking: usize) {
        self.lacking.store(lacking, Relaxed);
        if lacking != 0 {
            return;
        }
        let Some(count) = self.state().all_there() else { return };
        tracing::info!(
            what = self.what,
            refused = count.refused,
            tried_again = count.tried,
            made = count.made,
            seconds = crate::host::now_ms().saturating_sub(count.since) / 1000,
            "card memory: nothing refused is lacking any more"
        );
    }

    /// The pause is over (tests: no clock is waited for).
    #[cfg(test)]
    pub(crate) fn hurry(&self) {
        let mut state = self.state();
        (state.pace.until, state.pace.last, state.pace.frame) = (0, 0, u64::MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: Room = Room { used: Some(8 << 30), left: Some(1 << 30), gave: None };

    /// Asks every 16 ms (a frame each) from `from` to `to`, each try refused: when they were let through.
    fn refused_from(pace: &mut Pace, from: u64, to: u64, room: impl Fn(u64) -> Room) -> Vec<u64> {
        let mut at = Vec::new();
        for now in (from..to).step_by(16) {
            let n = pace.ask(now, now / 16, room(now));
            assert!(n <= 1, "one try at a time while memory is refused");
            if n == 1 {
                at.push(now);
                pace.refused(now, room(now), true);
            }
        }
        at
    }

    #[test]
    fn refused_for_good_is_asked_for_ever_more_rarely() {
        let mut pace = Pace::new();
        pace.refused(0, FULL, false);
        let at = refused_from(&mut pace, 0, 600_000, |_| FULL);
        // After 1, 2, 4, 8, 16 and then every 30 seconds: 24 tries in ten minutes of 37,500 frames.
        assert!((20..=26).contains(&at.len()), "{} tries", at.len());
        let gaps: Vec<u64> = at.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(at[0] >= FIRST_MS && gaps.windows(2).all(|g| g[1] + 16 >= g[0]), "{gaps:?}");
        assert!(gaps.iter().all(|&g| g < LONGEST_MS + 32));
    }

    #[test]
    fn memory_going_up_and_down_makes_no_loop() {
        // 100 MB more and less with every second look, for ten minutes.
        let room = |now: u64| if now / 16 % 2 == 0 { FULL } else { Room { used: Some((8 << 30) - (100 << 20)), ..FULL } };
        let mut pace = Pace::new();
        pace.refused(0, FULL, false);
        let at = refused_from(&mut pace, 0, 600_000, room);
        assert!(at.len() < 180, "{} tries", at.len());
        assert!(at.windows(2).all(|w| w[1] - w[0] >= SOONEST_MS));
        assert!(at[at.len() - 10..].windows(2).all(|w| w[1] - w[0] >= LONGEST_MS / 8), "{at:?}");
    }

    #[test]
    fn memory_given_back_ends_the_pause_and_one_made_opens_the_gate() {
        for back in [Room { used: Some((8 << 30) - BACK), ..FULL }, Room { left: Some((1 << 30) + BACK), ..FULL }] {
            let mut pace = Pace::new();
            pace.refused(0, FULL, false);
            refused_from(&mut pace, 0, 100_000, |_| FULL);
            let last = pace.last;
            assert_eq!(pace.ask(last + 5_000, 1, FULL), 0, "a long pause by now");
            let less = Room { used: Some((8 << 30) - BACK + 1), left: Some((1 << 30) + BACK - 1), gave: None };
            assert_eq!(pace.ask(last + 5_000, 1, less), 0, "too little given back");
            assert_eq!(pace.ask(last + 5_000, 1, back), 1, "at once");
            pace.made();
            // The rest a few a frame, and a frame that lasts (a load) does not hold them up.
            assert_eq!(pace.ask(last + 5_016, 2, back), MOST);
            assert_eq!(pace.ask(last + 5_017, 2, back), 0);
            assert_eq!(pace.ask(last + 5_016 + NO_FRAME_MS, 2, back), MOST);
            assert_eq!(pace.ask(last + 5_100, 3, back), MOST);
            // Refused again: from the first pause on.
            pace.refused(last + 5_100, back, true);
            assert_eq!((pace.pause, pace.ask(last + 5_100 + FIRST_MS - 1, 4, back)), (FIRST_MS, 0));
        }
    }

    /// A try refused with a pause of 16 s gave 300 MB back. The figures taken then are from
    /// before it; those of the next frames show it, 200 MB at once and the rest three seconds
    /// later.
    #[test]
    fn what_a_try_gave_back_itself_is_no_reason_for_the_next() {
        const MB: u64 = 1 << 20;
        let mut pace = Pace::new();
        for now in [0, 1_000, 3_000, 7_000, 15_000] {
            pace.refused(now, FULL, true);
        }
        let last = 15_000;
        assert_eq!((pace.pause, pace.until), (16_000, last + 16_000));
        let shown = |mb: u64| Room { used: Some((8 << 30) - mb * MB), left: Some((1 << 30) + mb * MB), gave: Some(last) };
        let shows = |now: u64| match now - last {
            0..16 => shown(0),
            16..3_000 => shown(200),
            _ => shown(300),
        };
        for now in (last + 16..last + 12_000).step_by(16) {
            assert_eq!(pace.ask(now, now / 16, shows(now)), 0, "{} ms after it", now - last);
        }
        // As much again as is worth a try, given back by something else.
        assert_eq!(pace.ask(last + 12_000, 1, shown(363)), 0);
        assert_eq!(pace.ask(last + 12_000, 1, shown(364)), 1);
        // Nobody asked while the figures settled (a load): measured from the first look after.
        pace.refused(last + 12_000, shown(364), true);
        let late = Room { gave: Some(last + 12_000), ..shown(700) };
        assert_eq!(pace.ask(last + 20_000, 2, late), 0);
        assert_eq!(pace.ask(last + 20_016, 3, Room { gave: late.gave, ..shown(764) }), 1);
    }

    #[test]
    fn a_try_with_no_end_and_other_refusals_hold_up_nothing() {
        let mut pace = Pace::new();
        pace.refused(0, FULL, false);
        assert_eq!(pace.ask(FIRST_MS, 1, FULL), 1);
        // Nobody says what came of it, and others are refused meanwhile.
        for now in FIRST_MS..2 * FIRST_MS {
            pace.refused(now, FULL, false);
            assert_eq!(pace.ask(now, 2, FULL), 0);
        }
        assert_eq!((pace.pause, pace.ask(2 * FIRST_MS, 3, FULL)), (FIRST_MS, 1));
    }

    #[test]
    fn one_line_when_refused_and_one_when_all_is_there() {
        let mut state = State::new();
        let mut said = 0;
        // Refused in every frame for a minute.
        for now in (0..60_000).step_by(16) {
            said += u32::from(state.refused(now, FULL));
        }
        assert_eq!(said, 1);
        state.tried(60_000, FULL, false);
        state.tried(62_000, FULL, true);
        let count = state.all_there().expect("the end of what was said");
        assert_eq!((count.since, count.refused, count.tried, count.made), (0, 3750, 2, 1));
        assert_eq!((state.all_there(), state.count), (None, NONE), "once");
        // Again and again: neither is said more than once in ten seconds.
        let mut said = [0, 0];
        for now in (70_000..100_000).step_by(500) {
            said[0] += u32::from(state.refused(now, FULL));
            state.tried(now + 100, FULL, true);
            said[1] += u32::from(state.all_there().is_some());
        }
        assert_eq!(said, [3, 3]);
    }

    #[test]
    fn a_gate_lets_nothing_through_while_nothing_is_lacking() {
        let gate = Gate::new("a test's");
        assert_eq!(gate.due(), 0);
        gate.refused(2);
        assert_eq!(gate.due(), 0, "the first pause");
        gate.hurry();
        assert_eq!(gate.due(), 1);
        gate.tried(true, 1);
        gate.hurry();
        assert_eq!(gate.due(), MOST);
        gate.tried(true, 0);
        gate.hurry();
        assert_eq!(gate.due(), 0);
    }
}
