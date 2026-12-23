//! When an achievement is announced, and when it is only written down (2026-12-22, the owner:
//! "without a bulk unlock on load"). Pure: times and reports come in, what to say comes out.
//!
//! The game reports state, not events: a number and a percentage, with no time and no mark for
//! "this is new" (`swarm/notes/achievements-investigation.md`, section 3). Whether it sends old
//! ones again after a save is loaded is not known. So an unlock is announced only where every one
//! of these holds, and whatever fails one is written down as "complete before", silently:
//!
//! 1. **The first look is over.** Everything reported until the first quiet moment in the world
//!    ([`WORLD_QUIET`]) of the first run is the player's state as we found it.
//! 2. **It is quiet now.** The world has shown for [`WORLD_QUIET`], and [`LOAD_QUIET`] has passed
//!    since the title last read a save it did not write in this run (a save loaded, one from
//!    another PC). Each such read closes the gate again.
//! 3. **It went up to 100 % now.** Equal and lower reports are dropped.
//! 4. **It could be new.** One with steps that was never seen below 100 % is old: its steps would
//!    have been reported. One without steps is always first seen at 100 %, so it passes.
//! 5. **It did not come in a crowd.** Each waits [`HOLD`]; [`CROWD`] or more within
//!    [`CROWD_WITHIN`] are the game catching up, and none after the first two is announced. All
//!    that newly stand at 100 % count, also those that failed one of the rules above.
//!
//! And never twice: what the store has as complete is never news again.

use std::time::{Duration, Instant};

use mudskipper_menu::achievements::{self as shared, CROWN, How, Progress, Seen, Store};

/// How long the world has to have shown.
pub(super) const WORLD_QUIET: Duration = Duration::from_secs(60);
/// How long after a save was read. (Loading one takes the title up to a minute or so: MY
/// ESTIMATE; the rest is for what it may send once the world stands.)
pub(super) const LOAD_QUIET: Duration = Duration::from_secs(120);
/// How long an unlock waits for others to come with it.
pub(super) const HOLD: Duration = Duration::from_secs(2);
/// This many together are the game catching up, not the player.
pub(super) const CROWD: usize = 3;
pub(super) const CROWD_WITHIN: Duration = Duration::from_secs(20);

/// A step made, for the quiet progress note.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Step {
    pub(super) id: u32,
    pub(super) done: u32,
    pub(super) steps: u32,
}

/// What a report led to.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(super) struct Reported {
    /// The store changed: it has to be written.
    pub(super) changed: bool,
    /// Quarters passed by achievements whose steps are certain.
    pub(super) steps: Vec<Step>,
}

/// The rule and all it knows.
pub(super) struct Judge {
    store: Store,
    /// The store on the disk is not to be touched, and nothing is known well enough to say.
    keep_off: bool,
    /// Since when the world shows.
    world: Option<Instant>,
    /// When the title last read a save that was not written in this run.
    load: Option<Instant>,
    /// Went to 100 % and wait for [`HOLD`].
    held: Vec<(u32, Instant)>,
    /// When each that went to 100 % lately did, whatever became of it.
    lately: Vec<Instant>,
}

impl Judge {
    pub(super) fn new(read: shared::Read) -> Self {
        Self { store: read.store, keep_off: read.keep_off, world: None, load: None, held: Vec::new(), lately: Vec::new() }
    }

    pub(super) fn store(&self) -> &Store {
        &self.store
    }

    pub(super) fn keep_off(&self) -> bool {
        self.keep_off
    }

    /// Whether the world shows (`shows`), as looked at now.
    pub(super) fn world(&mut self, shows: bool, now: Instant) {
        if !shows {
            self.world = None;
        } else if self.world.is_none() {
            self.world = Some(now);
        }
    }

    /// The title read a save it did not write in this run. What still waits is dropped: it
    /// cannot be told from what that save brings.
    pub(super) fn save_read(&mut self, now: Instant) {
        self.load = Some(now);
        self.held.clear();
    }

    fn quiet(&self, now: Instant) -> bool {
        let past = |t: Instant, d: Duration| now.saturating_duration_since(t) >= d;
        self.world.is_some_and(|t| past(t, WORLD_QUIET)) && self.load.is_none_or(|t| past(t, LOAD_QUIET))
    }

    /// Ends the first look once it is quiet for the first time. Whether it did.
    pub(super) fn look_over(&mut self, now: Instant, unix: u64) -> bool {
        if self.store.first_look.is_some() || self.keep_off || !self.quiet(now) {
            return false;
        }
        self.store.first_look = Some(unix);
        true
    }

    fn announces(&self, now: Instant) -> bool {
        !self.keep_off && self.store.first_look.is_some() && self.quiet(now)
    }

    /// Takes a report of the title's. A new 100 % is written down as "before" at once, so that
    /// a crash can never make it news later; [`Judge::settle`] gives it its time.
    pub(super) fn report(&mut self, update: &Progress, now: Instant) -> Reported {
        let mut out = Reported::default();
        let announces = self.announces(now);
        for (&id, &percent) in update {
            let percent = percent.min(100);
            let known = self.store.seen.get(&id).map(|s| s.percent);
            if id == CROWN || known.is_some_and(|k| k >= percent) || (known.is_none() && self.store.seen.len() >= shared::MOST) {
                continue;
            }
            self.store.seen.insert(id, Seen { percent, how: if percent == 100 { How::Before } else { How::Open } });
            out.changed = true;
            // Before the gate is asked: a crowd that began while it was shut is one still.
            if percent == 100 {
                self.lately.push(now);
            }
            if !announces {
                continue;
            }
            let entry = shared::entry(id);
            if percent == 100 {
                if known.is_some() || entry.is_some_and(|e| e.steps == 1) {
                    self.held.push((id, now));
                }
            } else if let (Some(known), Some(e)) = (known, entry)
                && let Some(done) = shared::steps_done(e.steps, percent)
                && percent / 25 > known / 25
            {
                out.steps.push(Step { id, done, steps: e.steps });
            }
        }
        out
    }

    /// Whether something waits for [`Judge::settle`].
    pub(super) fn waits(&self) -> bool {
        !self.held.is_empty()
    }

    /// The unlocks to announce now, in the order they came, each marked with the time `unix` in
    /// the store. The crown comes with the one that completed the set.
    pub(super) fn settle(&mut self, now: Instant, unix: u64) -> Vec<u32> {
        let Some(&(_, first)) = self.held.first() else { return Vec::new() };
        if now.saturating_duration_since(first) < HOLD {
            return Vec::new();
        }
        let held = std::mem::take(&mut self.held);
        self.lately.retain(|t| first.saturating_duration_since(*t) < CROWD_WITHIN);
        if !self.announces(now) {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (id, at) in held {
            // By when it came, not by now: this may be asked long after (the title was suspended,
            // the PC slept), and a crowd is one all the same.
            let apart = |t: Instant| t.saturating_duration_since(at).max(at.saturating_duration_since(t));
            if self.lately.iter().filter(|t| apart(**t) < CROWD_WITHIN).count() >= CROWD {
                continue;
            }
            if let Some(s) = self.store.seen.get_mut(&id) {
                s.how = How::Unlocked(unix);
                out.push(id);
            }
        }
        if !out.is_empty() && self.store.of(CROWN).percent == 100 {
            out.push(CROWN);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudskipper_menu::achievements::{From, Read, TABLE};

    const S: Duration = Duration::from_secs(1);
    const UNIX: u64 = 1_766_300_000;

    fn p(pairs: &[(u32, u8)]) -> Progress {
        pairs.iter().copied().collect()
    }

    fn judge(store: Store) -> Judge {
        Judge::new(Read { store, from: From::File, keep_off: false })
    }

    /// A judge past its first look, in a world long shown, and the time it is there.
    fn settled(seen: &[(u32, u8)]) -> (Judge, Instant) {
        let mut store = Store { first_look: Some(1), ..Store::default() };
        store.take_in(&p(seen));
        let mut j = judge(store);
        let t = Instant::now();
        j.world(true, t);
        (j, t + WORLD_QUIET + S)
    }

    fn how(j: &Judge, id: u32) -> How {
        j.store().of(id).how
    }

    /// The first run: the player's whole state arrives, at the start, at the load and while the
    /// world is new. Nothing is announced, all of it is "before", and the look then ends.
    #[test]
    fn what_was_complete_at_first_sight_never_pops() {
        let mut j = judge(Store::default());
        let t0 = Instant::now();
        assert!(j.report(&p(&[(1, 100), (19, 100)]), t0).changed);
        j.save_read(t0 + 5 * S);
        j.report(&p(&[(20, 100), (47, 100), (41, 3)]), t0 + 6 * S);
        j.world(true, t0 + 200 * S);
        j.report(&p(&[(37, 100)]), t0 + 230 * S);
        for n in 0..300 {
            let now = t0 + n * S;
            assert!(j.settle(now, UNIX).is_empty(), "after {n} s");
        }
        assert!(!j.look_over(t0 + 259 * S, UNIX), "the world is too new");
        assert!(j.look_over(t0 + 260 * S, UNIX) && !j.look_over(t0 + 261 * S, UNIX), "once");
        for id in [1, 19, 20, 37, 47] {
            assert_eq!(how(&j, id), How::Before, "{id}");
        }
        assert_eq!(j.store().first_look, Some(UNIX));
        // The same again after the look: known, so dropped.
        assert_eq!(j.report(&p(&[(1, 100), (37, 100), (41, 3)]), t0 + 300 * S), Reported::default());
        assert!(j.settle(t0 + 400 * S, UNIX).is_empty());
    }

    /// All 54 sent in one report to an empty store that is past its look: the storm the rule is
    /// for.
    #[test]
    fn a_bulk_report_never_pops() {
        let every: Vec<(u32, u8)> = TABLE.iter().map(|e| (e.id, 100)).collect();
        let (mut j, now) = settled(&[]);
        assert!(j.report(&p(&every), now).changed);
        for n in 0..60 {
            assert!(j.settle(now + n * S, UNIX).is_empty());
        }
        assert!(TABLE.iter().all(|e| how(&j, e.id) == How::Before));
        assert_eq!(how(&j, CROWN), How::Before);
        // One request each, a tenth of a second apart, is the same storm.
        let (mut j, now) = settled(&[]);
        for (n, one) in every.iter().enumerate() {
            let at = now + n as u32 * S / 10;
            j.report(&p(&[*one]), at);
            assert!(j.settle(at, UNIX).is_empty(), "{one:?}");
        }
        assert!(j.settle(now + 30 * S, UNIX).is_empty());
    }

    /// Asked long after a crowd came (the title suspended, the PC asleep): it is silent still, and
    /// one that came alone later is said.
    #[test]
    fn a_crowd_looked_at_late_never_pops() {
        let (mut j, now) = settled(&[(31, 98)]);
        for (n, id) in [37, 38, 40].into_iter().enumerate() {
            j.report(&p(&[(id, 100)]), now + n as u32 * S);
        }
        j.report(&p(&[(31, 100)]), now + 90 * S);
        assert_eq!(j.settle(now + 600 * S, UNIX), [31]);
        for id in [37, 38, 40] {
            assert_eq!(how(&j, id), How::Before);
        }
        assert!(j.settle(now + 1200 * S, UNIX).is_empty());
    }

    /// A storm that begins before the gate opens and ends after it: its last ones are part of it.
    #[test]
    fn a_crowd_across_the_gate_never_pops() {
        let (mut j, now) = settled(&[]);
        j.save_read(now);
        let open = now + LOAD_QUIET;
        for (n, id) in [31, 38, 40].into_iter().enumerate() {
            j.report(&p(&[(id, 100)]), open - 5 * S + n as u32 * S);
        }
        j.report(&p(&[(37, 100)]), open + S);
        assert!(j.waits(), "the gate is open");
        assert!(j.settle(open + S + HOLD, UNIX).is_empty());
        assert_eq!(how(&j, 37), How::Before);
        // One of its own, well after: said.
        j.report(&p(&[(19, 100)]), open + 60 * S);
        assert_eq!(j.settle(open + 63 * S, UNIX), [19]);
    }

    /// A slow storm, one every three seconds: two could be the player's, the rest is not said.
    #[test]
    fn a_slow_storm_stops_at_two() {
        let (mut j, now) = settled(&[]);
        let mut said = 0;
        let single: Vec<u32> = TABLE.iter().filter(|e| e.steps == 1).map(|e| e.id).collect();
        for (n, id) in single.iter().enumerate() {
            let at = now + 3 * n as u32 * S;
            j.report(&p(&[(*id, 100)]), at);
            said += j.settle(at + HOLD, UNIX).len();
        }
        assert_eq!(said, 2);
    }

    #[test]
    fn a_real_unlock_pops_once() {
        let (mut j, now) = settled(&[(1, 100), (41, 98)]);
        assert!(j.report(&p(&[(37, 100)]), now).changed);
        assert_eq!(how(&j, 37), How::Before, "written down as before until it is said");
        assert!(j.waits() && j.settle(now + S, UNIX).is_empty(), "held a moment");
        assert_eq!(j.settle(now + HOLD, UNIX), [37]);
        assert_eq!(how(&j, 37), How::Unlocked(UNIX));
        assert!(!j.waits());
        // Sent again, now and in a later run: nothing.
        for n in [3, 10, 100, 1000] {
            assert_eq!(j.report(&p(&[(37, 100)]), now + n * S), Reported::default());
            assert!(j.settle(now + (n + 5) * S, UNIX + 99).is_empty());
        }
        let mut later = judge(j.store().clone());
        later.world(true, now);
        later.report(&p(&[(37, 100)]), now + 100 * S);
        assert!(later.settle(now + 200 * S, UNIX + 99).is_empty());
        assert_eq!(how(&later, 37), How::Unlocked(UNIX), "and it keeps its time");
        // One with steps, seen on its way: its last step pops.
        j.report(&p(&[(41, 100)]), now + 60 * S);
        assert_eq!(j.settle(now + 63 * S, UNIX + 60), [41]);
    }

    /// One action may complete two.
    #[test]
    fn two_together_both_pop() {
        let (mut j, now) = settled(&[(31, 98)]);
        j.report(&p(&[(38, 100), (31, 100)]), now);
        assert_eq!(j.settle(now + HOLD, UNIX), [31, 38]);
    }

    /// A save from another PC: its achievements arrive after the load, however few.
    #[test]
    fn a_save_loaded_closes_the_gate_again() {
        let (mut j, now) = settled(&[(1, 100)]);
        j.save_read(now);
        for n in [1, 30, 119] {
            j.report(&p(&[(20 + n, 100)]), now + n * S);
            assert!(j.settle(now + (n + 3) * S, UNIX).is_empty(), "{n} s after the load");
        }
        assert_eq!(how(&j, 21), How::Before);
        // One that waited as the save was read is not said either.
        let at = now + LOAD_QUIET + S;
        j.report(&p(&[(38, 100)]), at);
        j.save_read(at + S);
        assert!(j.settle(at + 5 * S, UNIX).is_empty());
        assert_eq!(how(&j, 38), How::Before);
        // And after the quiet the player's own pop again.
        let at = at + LOAD_QUIET + 30 * S;
        j.report(&p(&[(40, 100)]), at);
        assert_eq!(j.settle(at + HOLD, UNIX), [40]);
    }

    /// One with steps, never seen below 100 %: its steps would have been told.
    #[test]
    fn one_with_steps_first_seen_complete_is_old() {
        let (mut j, now) = settled(&[]);
        for id in [42, 47, 9000] {
            j.report(&p(&[(id, 100)]), now);
            assert!(j.settle(now + HOLD, UNIX).is_empty(), "{id}");
            assert_eq!(how(&j, id), How::Before);
        }
        // Its steps seen: news. (A number the table lacks as well.)
        j.report(&p(&[(53, 87), (9001, 50)]), now);
        j.report(&p(&[(53, 100)]), now + 30 * S);
        assert_eq!(j.settle(now + 32 * S, UNIX), [53]);
        j.report(&p(&[(9001, 100)]), now + 60 * S);
        assert_eq!(j.settle(now + 62 * S, UNIX), [9001]);
    }

    /// A store of a later version, or one that cannot be read: nothing is said this run.
    #[test]
    fn a_store_to_keep_off_says_nothing() {
        let mut j = Judge::new(Read { store: Store { first_look: Some(1), ..Store::default() }, from: From::Plain, keep_off: true });
        let t = Instant::now();
        j.world(true, t);
        let now = t + 600 * S;
        assert!(!j.look_over(now, UNIX));
        j.report(&p(&[(37, 100)]), now);
        assert!(j.settle(now + 10 * S, UNIX).is_empty());
    }

    /// The last of the 54 brings the crown, once.
    #[test]
    fn the_last_one_brings_the_crown() {
        let but_last: Vec<(u32, u8)> = TABLE.iter().filter(|e| e.id != 37).map(|e| (e.id, 100)).collect();
        let (mut j, now) = settled(&but_last);
        j.report(&p(&[(37, 100)]), now);
        assert_eq!(j.settle(now + HOLD, UNIX), [37, CROWN]);
        assert!(j.settle(now + 60 * S, UNIX).is_empty());
        // The title has no say in it.
        assert_eq!(j.report(&p(&[(CROWN, 100)]), now + 70 * S), Reported::default());
    }

    #[test]
    fn a_quarter_passed_is_a_note() {
        let (mut j, now) = settled(&[(41, 21), (14, 24)]);
        // 13 of 52 is a quarter; the next step is none.
        assert_eq!(j.report(&p(&[(41, 25)]), now).steps, [Step { id: 41, done: 13, steps: 52 }]);
        assert_eq!(j.report(&p(&[(41, 26)]), now), Reported { changed: true, steps: vec![] });
        // 250 steps cannot be told from the percentage.
        assert_eq!(j.report(&p(&[(14, 30)]), now), Reported { changed: true, steps: vec![] });
        // First seen, or while a load is new: no note.
        assert_eq!(j.report(&p(&[(42, 55)]), now), Reported { changed: true, steps: vec![] });
        j.save_read(now);
        assert_eq!(j.report(&p(&[(42, 77)]), now + S), Reported { changed: true, steps: vec![] });
    }
}
