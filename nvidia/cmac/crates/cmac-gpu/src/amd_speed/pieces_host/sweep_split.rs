//! sc-barriers-08 (PLAN.md F0038, step 2): the sweep's sub-steps on the "prep places" hitch line.
//!
//! The "prep places" line (`crate::submitzones::places`, black box `prep_places` 956) times the
//! sweep before a submission as one stage, "sweep". This splits that stage into its sub-steps:
//! `Host::sweep`'s `release_early` and `tick`, and the free function `host::sweep`'s `tick`, the
//! staged views' sweep and its once-a-second body, call by call. A hitch frame then gets a second
//! line, "prep places: submit: sweep N µs ...", after the prep places line (at most one a second,
//! as that line), and the black box's `sweep_split` (764) on every hitch frame.
//!
//! Only a measurement: nothing runs elsewhere or in another order (step 3, moving parts of the
//! body off the submitting thread behind `CMAC_AMD_SWEEP_WORKER`, is not built: the gate-logs read
//! found the sweep at 1-3 ms only inside 65-1,170 ms hitch frames).
//!
//! On only with the plan's counters (`CMAC_AMD_W0_COUNTERS`, an AMD card, [`super::super::w0::on`])
//! and the prep places timing on (an AMD card, `CMAC_PREP_PLACES` not off). Off (and on every other
//! card) a [`Split`] reads no clock and writes no atomic, [`take`] touches nothing, and no line or
//! event is made: the sweep and the frame's line are as they were.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// This item's black-box code (the lane's 764-771): `sweep_split`.
pub const CODE: u16 = 764;

/// A sub-step of the sweep, in the order it runs.
// (Used by host.rs once the registry applies `hooks/pieces-host.md`.)
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Step {
    /// `Host::sweep`: `release_early`.
    ReleaseEarly,
    /// `tick` (in `Host::sweep` and again in `host::sweep`).
    Tick,
    /// `crate::descriptor::stage::sweep`.
    StageSweep,
    /// `crate::pipeline::save_lists_soon`.
    SaveLists,
    /// `crate::commit::sample`.
    CommitSample,
    /// `crate::shadow::let_go_idle`.
    ShadowLetGo,
    /// `crate::ownedslab::sweep`.
    OwnedSlab,
    /// `crate::madeahead::second`.
    MadeAhead,
    /// `crate::rt::trim_transients`.
    RtTrim,
    /// `crate::heaps::trim_idle_card_spare`.
    SpareTrim,
    /// `crate::commit::valve`.
    CommitValve,
    /// `crate::resource::sweep_placed`.
    SweepPlaced,
    /// `crate::texevents::prune_stale`.
    TexPrune,
    /// `crate::watch::prune_journal`.
    WatchPrune,
    /// `crate::mips::readpool::trim_idle` (with `finished()` before it).
    ReadPool,
    /// `crate::shadow::trim_uploads`.
    ShadowTrim,
    /// `crate::heapfeed::trim_uploads`.
    HeapfeedTrim,
    /// `crate::releases::report`.
    ReleasesReport,
}

/// The sub-steps.
pub(crate) const STEPS: usize = Step::ReleasesReport as usize + 1;

/// The sub-steps' names on the line, in [`Step`]'s order (the black box's step numbers).
pub const NAMES: [&str; STEPS] = [
    "release_early",
    "tick",
    "staged views",
    "save_lists_soon",
    "commit::sample",
    "shadow::let_go_idle",
    "ownedslab",
    "madeahead",
    "rt::trim_transients",
    "card spare trim",
    "commit::valve",
    "sweep_placed",
    "texevents prune",
    "watch journal prune",
    "readpool trim",
    "shadow::trim_uploads",
    "heapfeed::trim_uploads",
    "releases::report",
];

/// µs a sub-step this frame, over all threads.
static US: [AtomicU64; STEPS] = [const { AtomicU64::new(0) }; STEPS];
/// The once-a-second bodies run this frame.
static BODIES: AtomicU64 = AtomicU64::new(0);

/// Whether the split times, from its two answers (pure, for the tests).
pub(crate) const fn timing_for(w0: bool, places: bool) -> bool {
    w0 && places
}

/// Whether the split times: the plan's counters on (AMD only) and the prep places timing on.
/// (The counters first: off, the prep places' state is not asked.)
#[inline]
pub(crate) fn timing() -> bool {
    super::super::w0::on() && timing_for(true, crate::submitzones::places::on())
}

/// The sweep's clock from its start, one [`Split::mark`] after each sub-step. Inert when not
/// [`timing`].
// (Used by host.rs once the registry applies `hooks/pieces-host.md`.)
#[cfg_attr(not(test), allow(dead_code))]
#[must_use]
pub(crate) struct Split {
    at: Option<Instant>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl Split {
    /// At the sweep's start.
    #[inline]
    pub(crate) fn start() -> Self {
        Self::when(timing())
    }

    fn when(on: bool) -> Self {
        Self { at: on.then(Instant::now) }
    }

    /// `step` has just run: its time since the last mark.
    #[inline]
    pub(crate) fn mark(&mut self, step: Step) {
        self.mark_in(&US, step);
    }

    fn mark_in(&mut self, us: &[AtomicU64; STEPS], step: Step) {
        if let Some(at) = self.at.as_mut() {
            let now = Instant::now();
            us[step as usize].fetch_add(now.saturating_duration_since(*at).as_micros() as u64, Relaxed);
            *at = now;
        }
    }

    /// The once-a-second body has begun (counted once per run).
    #[inline]
    pub(crate) fn body(&mut self) {
        if self.at.is_some() {
            BODIES.fetch_add(1, Relaxed);
        }
    }
}

/// A frame's sub-steps, as [`take`] gives them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Taken {
    pub us: [u64; STEPS],
    pub bodies: u64,
}

impl Taken {
    const NONE: Self = Self { us: [0; STEPS], bodies: 0 };

    /// µs in all the sub-steps.
    pub fn total_us(&self) -> u64 {
        self.us.iter().sum()
    }

    /// The sub-steps with time, heaviest first (ties in [`Step`]'s order), as (step, µs).
    pub fn heaviest(&self) -> Vec<(usize, u64)> {
        let mut v: Vec<(usize, u64)> = self.us.iter().copied().enumerate().filter(|&(_, us)| us > 0).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    }
}

/// The prep places' frame (each title present, `submitzones::places::frame`): the frame's sub-steps,
/// reset. Not timing: nothing is read or written.
pub fn take() -> Taken {
    take_from(timing(), &US, &BODIES)
}

fn take_from(on: bool, us: &[AtomicU64; STEPS], bodies: &AtomicU64) -> Taken {
    if !on {
        return Taken::NONE;
    }
    Taken { us: us.each_ref().map(|c| c.swap(0, Relaxed)), bodies: bodies.swap(0, Relaxed) }
}

/// The black box's four words: (frame µs, the prep places' sweep µs), (sub-steps' µs, bodies), and
/// the two heaviest sub-steps as (step, µs) (step 0xFFFF_FFFF and 0 µs: none). `aux`: how many
/// sub-steps had time.
pub fn words(interval_us: u64, sweep_us: u64, t: &Taken) -> (u16, [u64; 4]) {
    let pack = mudskipper_blackbox::payload::pack_u32x2;
    let top = t.heaviest();
    let at = |i: usize| top.get(i).map_or(pack(0xFFFF_FFFF, 0), |&(s, us)| pack(s as u64, us));
    (top.len() as u16, [pack(interval_us, sweep_us), pack(t.total_us(), t.bodies), at(0), at(1)])
}

/// A hitch frame (after its `prep_places` event): `sweep_split` (764) when anything was timed.
pub fn note(interval_us: u64, sweep_us: u64, t: &Taken) {
    if t.total_us() == 0 || !mudskipper_blackbox::running() {
        return;
    }
    let (aux, p) = words(interval_us, sweep_us, t);
    super::super::event(CODE, aux, p);
}

/// The line's text: the prep places' sweep and its sub-steps, heaviest first (six at most).
pub fn line(interval_us: u64, sweep_us: u64, t: &Taken) -> String {
    let top = t.heaviest();
    let mut s = format!(
        "prep places: submit: sweep {sweep_us} µs in a frame of {:.1} ms; its sub-steps {} µs over {} once-a-second bodies",
        interval_us as f64 / 1000.0,
        t.total_us(),
        t.bodies
    );
    for (i, &(step, us)) in top.iter().take(6).enumerate() {
        s.push_str(if i == 0 { ": " } else { ", " });
        s.push_str(&format!("{} {us} µs", NAMES[step]));
    }
    s.push_str(" (CMAC_AMD_W0_COUNTERS; sc-barriers-08)");
    s
}

/// The prep places line has just been said: its sweep line, when anything was timed.
pub fn say(interval_us: u64, sweep_us: u64, t: &Taken) {
    if t.total_us() == 0 {
        return;
    }
    tracing::info!(sweep_us, substeps_us = t.total_us(), bodies = t.bodies, "{}", line(interval_us, sweep_us, t));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> [AtomicU64; STEPS] {
        [const { AtomicU64::new(0) }; STEPS]
    }

    #[test]
    fn off_or_on_another_card_nothing_is_timed() {
        // The counters off (unset, or any card but AMD's) or the prep places off: no timing.
        assert!(!timing_for(false, true));
        assert!(!timing_for(true, false));
        assert!(!timing_for(false, false));
        assert!(timing_for(true, true));
        // Another card: off whatever the environment says.
        assert!(!crate::amd_speed::test_card(false, timing));
    }

    #[test]
    fn an_inert_split_reads_no_clock_and_writes_nothing() {
        let us = table();
        let mut s = Split::when(false);
        assert!(s.at.is_none());
        s.mark_in(&us, Step::ReleaseEarly);
        s.mark_in(&us, Step::ReleasesReport);
        assert!(us.iter().all(|c| c.load(Relaxed) == 0));
        // Off, the frame's take touches no count and gives nothing.
        us[3].store(7, Relaxed);
        let bodies = AtomicU64::new(2);
        assert_eq!(take_from(false, &us, &bodies), Taken::NONE);
        assert_eq!((us[3].load(Relaxed), bodies.load(Relaxed)), (7, 2));
    }

    #[test]
    fn a_timing_split_charges_each_step_and_take_resets() {
        let us = table();
        let mut s = Split::when(true);
        s.mark_in(&us, Step::Tick);
        s.mark_in(&us, Step::StageSweep);
        us[Step::CommitSample as usize].fetch_add(900, Relaxed);
        let bodies = AtomicU64::new(1);
        let t = take_from(true, &us, &bodies);
        assert_eq!(t.us[Step::CommitSample as usize], 900);
        assert_eq!(t.bodies, 1);
        assert!(us.iter().all(|c| c.load(Relaxed) == 0));
        assert_eq!(bodies.load(Relaxed), 0);
    }

    #[test]
    fn the_names_follow_the_steps() {
        assert_eq!(STEPS, 18);
        assert_eq!(NAMES[Step::ReleaseEarly as usize], "release_early");
        assert_eq!(NAMES[Step::CommitSample as usize], "commit::sample");
        assert_eq!(NAMES[Step::ReleasesReport as usize], "releases::report");
        assert!(crate::amd_speed::plan_code(CODE));
        assert_eq!(mudskipper_blackbox::schema::reserved_events::speed_plan_lane(CODE), Some("speed plan: pieces-host"));
    }

    #[test]
    fn words_and_line_name_the_heaviest() {
        let mut t = Taken { us: [0; STEPS], bodies: 1 };
        t.us[Step::CommitSample as usize] = 800;
        t.us[Step::ReleasesReport as usize] = 300;
        t.us[Step::Tick as usize] = 300;
        let (aux, p) = words(68_000, 1_200, &t);
        let un = mudskipper_blackbox::payload::unpack_u32x2;
        assert_eq!(aux, 3);
        assert_eq!(un(p[0]), [68_000, 1_200]);
        assert_eq!(un(p[1]), [1_400, 1]);
        assert_eq!(un(p[2]), [Step::CommitSample as u64, 800]);
        assert_eq!(un(p[3]), [Step::Tick as u64, 300]);
        assert_eq!(
            line(68_000, 1_200, &t),
            "prep places: submit: sweep 1200 µs in a frame of 68.0 ms; its sub-steps 1400 µs over 1 once-a-second \
             bodies: commit::sample 800 µs, tick 300 µs, releases::report 300 µs (CMAC_AMD_W0_COUNTERS; sc-barriers-08)"
        );
        // Nothing timed: no sub-steps, the empty marks.
        let (aux, p) = words(70_000, 0, &Taken::NONE);
        assert_eq!(aux, 0);
        assert_eq!(un(p[2]), [0xFFFF_FFFF, 0]);
    }
}
