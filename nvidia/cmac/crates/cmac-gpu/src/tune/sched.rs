//! B6: when tuning happens (the learning plan's §5 B6, design-b5b6b8 §3.2-3.3). One program at
//! a time: the scheduler arms a variant (its `live.bin` entry written first, then
//! `tune::ACTIVE` set), the check (B3) and the duel (B4) work on it while the gate allows,
//! and once its verdict is settled the next one is armed. Pure: the caller hands the run's
//! state in a [`View`] and applies the [`Action`].
//!
//! The gate for the next second ([`may_work`]): the mode is `1` or `session`; 10 s or more of
//! steady world since the last scene break (`crate::sessionwatch::steady_s`); the F1 menu not
//! shown; in-world draws; no collapse (the card wait under 4 × the run's best second's, or
//! under 20 ms); no full card-time marks run. The plan's two quiet-play rows (no frame over
//! 50 ms in the last 2 s; card headroom under the player's cap) are dropped: the worst frame
//! a second and the frame cap are not readable here (UNVERIFIED in the design, not found);
//! the steady and collapse rows keep the work out of hitches.
//!
//! Pixel programs (the plan's §5b, design-px §5-§6): they come from the listing's graphics
//! binds (`cardzones::duel::list_bind`) like compute ones, but their checks and duels run only in
//! "Tune my PC" (a draw check makes its frame 1-2 ms slower), and only one that runs at most
//! [`DRAW_MOST_A_FRAME`] draws a frame for at least [`DRAW_LEAST_MS`] is offered (a many-draw
//! material's stretches hold other draws' tails). In quiet play a pixel choice is only applied
//! from a saved verdict: [`offer_draw`] keeps the scheduler from arming one there.
//!
//! The rewrite search (the plan's §6c) takes the seconds the scheduler leaves: with nothing
//! armed, [`Sched::search_step`] names one settled hot program a second for `search`.
//!
//! Cache: NONE.

use super::{Mode, Verdict, VariantId};

/// Seconds of steady world a second of work needs.
pub(crate) const STEADY_S: f32 = 10.0;
/// In-world draws a frame (the session watch's `WORLD_DRAWS`).
pub(crate) const WORLD_DRAWS: f64 = 1000.0;
/// A second whose card wait is this many times the run's best second's, and at least
/// [`COLLAPSE_LEAST_MS`], is a collapse (the session watch's rule).
pub(crate) const COLLAPSE_TIMES: f64 = 4.0;
pub(crate) const COLLAPSE_LEAST_MS: f64 = 20.0;
/// Seconds of work with no dispatch of the armed program before it is parked.
pub(crate) const PARK_S: u32 = 60;
/// A parked program comes back when it was dispatched within this many seconds.
pub(crate) const BACK_S: u32 = 10;
/// The shadow check's rate, one dispatch of the program every so many frames.
pub(crate) const CHECK_EVERY_PLAY: u32 = 30;
pub(crate) const CHECK_EVERY_SESSION: u32 = 4;
/// The duel's blocks of frames (A B B A), in both modes.
#[allow(dead_code)] // (`cardzones::duel::BLOCK` is the one used.)
pub(crate) const DUEL_BLOCK: u32 = 8;
/// Programs on the hot list.
pub(crate) const HOT: usize = 24;
/// A pixel program is offered to the check and the duel only with at most this many draws a
/// frame, and at least this many card ms a frame (design-px §5).
pub(crate) const DRAW_MOST_A_FRAME: f64 = 8.0;
pub(crate) const DRAW_LEAST_MS: f64 = 0.1;

/// B6's rule for a pixel program (design-px §6.2): "Tune my PC" only, and the listing saw it at
/// most [`DRAW_MOST_A_FRAME`] draws and at least [`DRAW_LEAST_MS`] a frame (`seen`: draws a
/// frame, ms a frame; `None`: not listed yet).
pub(crate) fn offer_draw(mode: Mode, seen: Option<(f64, f64)>) -> bool {
    mode == Mode::Session && seen.is_some_and(|(draws, ms)| draws > 0.0 && draws <= DRAW_MOST_A_FRAME && ms >= DRAW_LEAST_MS)
}

/// Whether the scheduler may arm `program` now: a compute program always, a pixel program by
/// [`offer_draw`].
fn offered(program: u64) -> bool {
    !crate::cardzones::duel::is_draw_program(program) || offer_draw(super::mode(), crate::cardzones::duel::draw_seen(program))
}
/// The rewrite search looks at a program again after this many seconds of the run (its round
/// may have closed meanwhile).
#[allow(dead_code)] // (the search's step; goes when the search is wired, `tune/search.rs`)
pub(crate) const SEARCH_AGAIN_S: u32 = 60;

/// One second as the gate sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Second {
    pub mode: Mode,
    /// Seconds of world since the last break sample.
    pub steady_s: f32,
    /// The F1 menu shows.
    pub menu: bool,
    pub draws: f64,
    pub gpu_ms: f64,
    /// The run's best (lowest) second's card wait so far, 0: none yet.
    pub best_gpu_ms: f64,
    /// Full card-time marks run (`CMAC_CARD_TIMES`): their marks would mix with the duel's.
    pub card_times: bool,
}

/// Whether the program under test may be worked on during the next second.
pub(crate) fn may_work(s: &Second) -> bool {
    let mode = matches!(s.mode, Mode::Play | Mode::Session);
    let collapsed = s.best_gpu_ms > 0.0 && s.gpu_ms >= COLLAPSE_LEAST_MS && s.gpu_ms >= COLLAPSE_TIMES * s.best_gpu_ms;
    mode && s.steady_s >= STEADY_S && !s.menu && s.draws >= WORLD_DRAWS && !collapsed && !s.card_times
}

/// The shadow check's rate in a mode (frames between two checked dispatches), 0: none.
pub(crate) const fn check_every(mode: Mode) -> u32 {
    match mode {
        Mode::Play => CHECK_EVERY_PLAY,
        Mode::Session => CHECK_EVERY_SESSION,
        Mode::Off | Mode::Saved => 0,
    }
}

/// Whether a verdict still needs work under test (check or duel).
pub(crate) const fn open(v: Verdict) -> bool {
    matches!(v, Verdict::Untried | Verdict::Checking | Verdict::CheckedThisRun | Verdict::Passed)
}

/// What the run hands the scheduler each second.
pub(crate) struct View<'a> {
    /// The gate's answer for the next second.
    pub work: bool,
    /// The hot list, the heaviest first, without the programs never tuned.
    pub hot: &'a [u64],
    /// The next variant of a program to try (made this run, verdict open), if any.
    pub next: &'a dyn Fn(u64) -> Option<VariantId>,
    /// A variant's verdict.
    pub verdict: &'a dyn Fn(u64, VariantId) -> Option<Verdict>,
    /// A program's dispatches so far this run (monotonic), `None`: not counted.
    pub dispatches: &'a dyn Fn(u64) -> Option<u64>,
}

/// What to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Stay,
    /// Write `live.bin` naming it, then set `ACTIVE`.
    Arm(u64, VariantId),
    /// Clear `ACTIVE` and its `live.bin` entry; `parked`: for want of dispatches.
    Disarm { program: u64, variant: VariantId, parked: bool },
}

/// The scheduler's state for the run.
#[derive(Debug, Default)]
pub(crate) struct Sched {
    armed: Option<(u64, VariantId)>,
    /// Seconds of work with no dispatch of the armed program, and its count then.
    quiet_s: u32,
    count: u64,
    /// Parked programs: the count when parked, the last count seen, the tick it last moved.
    parked: Vec<(u64, u64, u32)>,
    tick: u32,
    /// The rewrite search: the programs looked at this run, and the tick.
    #[allow(dead_code)] // (as `SEARCH_AGAIN_S`)
    searched: Vec<(u64, u32)>,
}

impl Sched {
    pub(crate) fn armed(&self) -> Option<(u64, VariantId)> {
        self.armed
    }

    #[cfg_attr(not(test), allow(dead_code))] // (Its callers are tests; wave 3.)
    pub(crate) fn parked(&self) -> usize {
        self.parked.len()
    }

    /// The next step.
    pub(crate) fn step(&mut self, v: &View<'_>) -> Action {
        self.tick += 1;
        // The parked programs' counts.
        for p in &mut self.parked {
            if let Some(n) = (v.dispatches)(p.0)
                && n != p.1
            {
                p.1 = n;
                p.2 = self.tick;
            }
        }
        if let Some((program, variant)) = self.armed {
            let settled = (v.verdict)(program, variant).is_none_or(|s| !open(s));
            if settled {
                self.armed = None;
                return Action::Disarm { program, variant, parked: false };
            }
            if v.work {
                match (v.dispatches)(program) {
                    Some(n) if n == self.count => self.quiet_s += 1,
                    Some(n) => {
                        self.count = n;
                        self.quiet_s = 0;
                    }
                    None => self.quiet_s = 0,
                }
                if self.quiet_s >= PARK_S {
                    self.armed = None;
                    let tick = self.tick;
                    self.parked.retain(|p| p.0 != program);
                    self.parked.push((program, self.count, tick.saturating_sub(BACK_S + 1)));
                    return Action::Disarm { program, variant, parked: true };
                }
            }
            return Action::Stay;
        }
        if !v.work {
            return Action::Stay;
        }
        let tick = self.tick;
        for &program in v.hot.iter().take(HOT) {
            if let Some(p) = self.parked.iter().find(|p| p.0 == program)
                && tick.saturating_sub(p.2) > BACK_S
            {
                continue;
            }
            if !offered(program) {
                continue;
            }
            if let Some(variant) = (v.next)(program) {
                self.parked.retain(|p| p.0 != program);
                self.armed = Some((program, variant));
                self.count = (v.dispatches)(program).unwrap_or(0);
                self.quiet_s = 0;
                return Action::Arm(program, variant);
            }
        }
        Action::Stay
    }

    /// The rewrite search's step (the plan's §6c), after [`Sched::step`] gave `Stay`: the next
    /// hot program whose fixed menu has settled (`settled`: no variant of B1, C1 or a pack
    /// left open) and that this run has not looked at in the last [`SEARCH_AGAIN_S`] seconds,
    /// one a second, only while the gate allows work and nothing is armed. The caller settles
    /// its open chains and plans its next round (`search::settle`, `search::plan`); the new
    /// candidates are made at the next preparation, never mid-drive.
    #[allow(dead_code)] // (as `SEARCH_AGAIN_S`)
    pub(crate) fn search_step(&mut self, work: bool, search: bool, hot: &[u64], settled: &dyn Fn(u64) -> bool) -> Option<u64> {
        if !work || !search || self.armed.is_some() {
            return None;
        }
        let tick = self.tick;
        for &program in hot.iter().take(HOT) {
            if self.searched.iter().any(|&(p, at)| p == program && tick.saturating_sub(at) < SEARCH_AGAIN_S) {
                continue;
            }
            if !settled(program) {
                continue;
            }
            self.searched.retain(|&(p, _)| p != program);
            self.searched.push((program, tick));
            return Some(program);
        }
        None
    }

    /// Nothing armed and nothing left to arm (parked programs aside: they may come back).
    pub(crate) fn idle(&self, v: &View<'_>) -> bool {
        self.armed.is_none() && v.hot.iter().take(HOT).all(|&p| (v.next)(p).is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    fn second() -> Second {
        Second { mode: Mode::Play, steady_s: 12.0, menu: false, draws: 4000.0, gpu_ms: 8.0, best_gpu_ms: 6.0, card_times: false }
    }

    #[test]
    fn gate_conditions() {
        assert!(may_work(&second()));
        assert!(may_work(&Second { mode: Mode::Session, ..second() }));
        assert!(!may_work(&Second { mode: Mode::Saved, ..second() }));
        assert!(!may_work(&Second { mode: Mode::Off, ..second() }));
        assert!(!may_work(&Second { steady_s: 9.0, ..second() }), "steady 10 s");
        assert!(!may_work(&Second { menu: true, ..second() }), "the F1 menu");
        assert!(!may_work(&Second { draws: 400.0, ..second() }), "a menu or a load");
        assert!(!may_work(&Second { gpu_ms: 30.0, best_gpu_ms: 6.0, ..second() }), "a collapse");
        assert!(may_work(&Second { gpu_ms: 19.0, best_gpu_ms: 2.0, ..second() }), "under 20 ms is no collapse");
        assert!(may_work(&Second { best_gpu_ms: 0.0, gpu_ms: 50.0, ..second() }), "no best yet");
        assert!(!may_work(&Second { card_times: true, ..second() }), "full card-time marks");
        assert_eq!((check_every(Mode::Play), check_every(Mode::Session), check_every(Mode::Saved)), (30, 4, 0));
    }

    struct World {
        next: HashMap<u64, Vec<VariantId>>,
        verdicts: RefCell<HashMap<(u64, VariantId), Verdict>>,
        counts: RefCell<HashMap<u64, u64>>,
    }

    fn v(k: u32) -> VariantId {
        VariantId { knobs: k, ..VariantId::default() }
    }

    impl World {
        fn new(next: &[(u64, &[u32])]) -> Self {
            World {
                next: next.iter().map(|&(p, ks)| (p, ks.iter().map(|&k| v(k)).collect())).collect(),
                verdicts: RefCell::new(HashMap::new()),
                counts: RefCell::new(HashMap::new()),
            }
        }
        fn step(&self, s: &mut Sched, hot: &[u64], work: bool) -> Action {
            let next = |p: u64| {
                let verdicts = self.verdicts.borrow();
                self.next.get(&p)?.iter().copied().find(|x| verdicts.get(&(p, *x)).is_none_or(|s| open(*s)))
            };
            let verdict = |p: u64, x: VariantId| Some(*self.verdicts.borrow().get(&(p, x)).unwrap_or(&Verdict::Untried));
            let dispatches = |p: u64| Some(*self.counts.borrow().get(&p).unwrap_or(&0));
            s.step(&View { work, hot, next: &next, verdict: &verdict, dispatches: &dispatches })
        }
        fn settle(&self, p: u64, k: u32, s: Verdict) {
            self.verdicts.borrow_mut().insert((p, v(k)), s);
        }
        fn dispatch(&self, p: u64) {
            *self.counts.borrow_mut().entry(p).or_default() += 1;
        }
    }

    #[test]
    fn one_program_at_a_time_in_the_hot_order_and_its_variants_in_turn() {
        let w = World::new(&[(1, &[10, 11]), (2, &[20])]);
        let mut s = Sched::default();
        assert_eq!(w.step(&mut s, &[1, 2], false), Action::Stay, "nothing armed without the gate");
        assert_eq!(w.step(&mut s, &[1, 2], true), Action::Arm(1, v(10)));
        w.dispatch(1);
        assert_eq!(w.step(&mut s, &[1, 2], true), Action::Stay);
        w.settle(1, 10, Verdict::BadDifferent);
        assert_eq!(w.step(&mut s, &[1, 2], true), Action::Disarm { program: 1, variant: v(10), parked: false });
        assert_eq!(w.step(&mut s, &[1, 2], true), Action::Arm(1, v(11)));
        w.settle(1, 11, Verdict::Won);
        w.step(&mut s, &[1, 2], true);
        assert_eq!(w.step(&mut s, &[1, 2], true), Action::Arm(2, v(20)));
        // Passed still needs its duel: it stays armed.
        w.settle(2, 20, Verdict::Passed);
        w.dispatch(2);
        assert_eq!(w.step(&mut s, &[1, 2], true), Action::Stay);
        w.settle(2, 20, Verdict::Lost);
        w.step(&mut s, &[1, 2], true);
        let next = |p: u64| w.next.get(&p).and_then(|l| l.iter().copied().find(|x| w.verdicts.borrow().get(&(p, *x)).is_none_or(|s| open(*s))));
        let verdict = |_: u64, _: VariantId| -> Option<Verdict> { None };
        let dispatches = |_: u64| -> Option<u64> { None };
        assert!(s.idle(&View { work: true, hot: &[1, 2], next: &next, verdict: &verdict, dispatches: &dispatches }));
    }

    #[test]
    fn a_parked_program_yields_to_one_with_dispatches() {
        let w = World::new(&[(1, &[10]), (2, &[20])]);
        let mut s = Sched::default();
        assert_eq!(w.step(&mut s, &[1, 2], true), Action::Arm(1, v(10)));
        // Seconds without the gate do not count towards parking.
        for _ in 0..100 {
            assert_eq!(w.step(&mut s, &[1, 2], false), Action::Stay);
        }
        for _ in 0..PARK_S - 1 {
            assert_eq!(w.step(&mut s, &[1, 2], true), Action::Stay);
        }
        assert_eq!(w.step(&mut s, &[1, 2], true), Action::Disarm { program: 1, variant: v(10), parked: true });
        assert_eq!(s.parked(), 1);
        assert_eq!(w.step(&mut s, &[1, 2], true), Action::Arm(2, v(20)));
        w.settle(2, 20, Verdict::Won);
        w.step(&mut s, &[1, 2], true);
        // Program 1 is still parked: it was not dispatched.
        assert_eq!(w.step(&mut s, &[1, 2], true), Action::Stay);
        // It is dispatched again: it comes back.
        w.dispatch(1);
        assert_eq!(w.step(&mut s, &[1, 2], true), Action::Arm(1, v(10)));
        assert_eq!(s.parked(), 0);
    }

    #[test]
    fn the_search_step_takes_settled_programs_one_a_second_and_waits_to_look_again() {
        let mut s = Sched::default();
        let settled = |p: u64| p != 2;
        let hot = [1u64, 2, 3];
        assert_eq!(s.search_step(false, true, &hot, &settled), None, "only while the gate allows work");
        assert_eq!(s.search_step(true, false, &hot, &settled), None, "CMAC_TUNE=nosearch or no rules");
        let w = World::new(&[(1, &[10])]);
        // Something armed: the check and the duel have the seconds.
        assert_eq!(w.step(&mut s, &hot, true), Action::Arm(1, v(10)));
        assert_eq!(s.search_step(true, true, &hot, &settled), None);
        w.settle(1, 10, Verdict::Lost);
        w.step(&mut s, &hot, true);
        // Program 2's fixed menu is still open: skipped.
        assert_eq!(s.search_step(true, true, &hot, &settled), Some(1));
        assert_eq!(s.search_step(true, true, &hot, &settled), Some(3));
        assert_eq!(s.search_step(true, true, &hot, &settled), None, "each looked at once");
        for _ in 0..SEARCH_AGAIN_S {
            w.step(&mut s, &hot, true);
        }
        assert_eq!(s.search_step(true, true, &hot, &settled), Some(1), "again after a minute");
        // Only the hot list's first HOT programs.
        let many: Vec<u64> = (100..100 + HOT as u64 + 5).collect();
        let mut s = Sched::default();
        let mut seen = Vec::new();
        while let Some(p) = s.search_step(true, true, &many, &|_| true) {
            seen.push(p);
        }
        assert_eq!(seen.len(), HOT);
    }

    /// §5b: a pixel program only in "Tune my PC", with few draws and enough time a frame.
    #[test]
    fn draws_are_offered_only_in_a_session_with_few_heavy_draws() {
        assert!(offer_draw(Mode::Session, Some((1.0, 0.45))));
        assert!(offer_draw(Mode::Session, Some((8.0, 0.1))));
        assert!(!offer_draw(Mode::Play, Some((1.0, 0.45))), "quiet play: saved verdicts only");
        assert!(!offer_draw(Mode::Saved, Some((1.0, 0.45))));
        assert!(!offer_draw(Mode::Session, Some((9.0, 2.0))), "a many-draw material");
        assert!(!offer_draw(Mode::Session, Some((1.0, 0.09))), "too light to time");
        assert!(!offer_draw(Mode::Session, Some((0.0, 0.0))), "named by B2g, not listed yet");
        assert!(!offer_draw(Mode::Session, None));
        // In this test run the mode is off: a pixel program on the hot list is passed over, a
        // compute one after it armed.
        let draw = 0x0d4a_3000_0000_0001;
        crate::cardzones::duel::note_draw_program(draw);
        let w = World::new(&[(draw, &[10]), (2, &[20])]);
        let mut s = Sched::default();
        assert_eq!(w.step(&mut s, &[draw, 2], true), Action::Arm(2, v(20)));
    }

    #[test]
    fn coverage_spans_runs_but_a_duel_does_not() {
        // A new run's scheduler starts with nothing armed: a variant left in its duel (Passed)
        // is armed again from the start, and one left checking keeps its compares (the file's).
        let w = World::new(&[(1, &[10])]);
        w.settle(1, 10, Verdict::Passed);
        let mut s = Sched::default();
        assert_eq!(w.step(&mut s, &[1], true), Action::Arm(1, v(10)));
        assert!(s.armed().is_some());
    }
}
