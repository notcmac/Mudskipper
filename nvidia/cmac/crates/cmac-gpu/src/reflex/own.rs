//! 2026-12-24. Our own low latency wait before a game tick, in place of the
//! driver's sleep (`CMAC_TICK_PACE`).
//!
//! The driver times its sleep by the first list of a frame, and the card can
//! then run out of work before the long ones come: in a session of 2026-12-23
//! the card had none for 2.1 to 2.6 ms of frames of 21 to 23 ms. Ours goes by
//! every list of a frame (`crate::cardpace`): it holds the next tick back by
//! what waited for nothing, and gives time back as soon as the card has none.
//!
//! It stands in only where Reflex is on or at Boost, the driver has it, no
//! frames are generated, and neither a frame cap nor VSync holds the frames.
//! Everywhere else Reflex works as before. While it stands in, the driver's
//! mode is off, as with Reflex off.
//!
//! 2026-12-30. At Boost too, unless `CMAC_TICK_PACE=1` (until then only with
//! `boost`). Of the driver's Boost only the sleep goes: the card's clocks stay
//! up as Boost asks ([`keeps_clocks`]). Measured on an RTX 5070 Ti at 2560x1440,
//! three flights against three: 54.1 frames a second instead of 52.5, the card
//! without work for 0.06 ms of a frame instead of 0.28 to 0.42, and 1.7 to
//! 1.9 ms more of input delay by our own count.
//!
//! Its authors measured 62.0 frames a second instead of 56.7 in the city on an RTX 5080
//! at 2560x1440; the figures of our engine are in the change's notes.
//!
//! Two things are ours. The card is left 0.05 ms without work in a frame, not
//! 0.15. And what a loading screen taught the rule is unlearnt also while no
//! tick waits ([`UNLEARNT_US`]): the card runs dry there for frames on end, the
//! rule then wants its lists 20 ms ahead, holds no tick back for that, and
//! changed its mind only at ticks held back. In flights of 60 s the lists lay
//! 10 ms ahead of the card for the first 20 to 50 s so, and 1 to 2 ms after.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use super::{API, Mode, WANTED};
use crate::cardpace::{self, Pace};

/// Frames the card's time is taken over.
const WORKS: usize = 4;
/// The time without work the card is left in a frame, in microseconds.
const IDLE_US: i64 = 50;
/// What the wanted spare comes down by at a frame the card had work all along
/// and no tick waits: down to the first wish. (Not only to when the last list
/// came: there the rule holds no tick back either, and the lists stay as far
/// ahead of the card as they are.)
const UNLEARNT_US: i64 = 150;
/// A frame's idle time counts for no more than this (a hitch is no rule).
const MOST_IDLE_US: i64 = 3_000;
/// How long before its need the last list is wanted at first, and the bounds
/// the rule may move that to.
const FIRST_SPARE_US: i64 = 2_000;
const SPARE_US: [i64; 2] = [-10_000, 20_000];
/// Ticks of the last eight that must have brought a frame's times.
const SEEN_OF_8: u32 = 6;
const LEAST_WAIT: Duration = Duration::from_micros(200);
const MOST_WAIT: Duration = Duration::from_millis(50);

/// How long after the last game tick the next one starts.
#[derive(Debug)]
struct Law {
    works: VecDeque<i64>,
    spare: i64,
    wanted: i64,
    /// One bit a tick: a frame's times came, and the tick waited.
    seen: u8,
    held: u8,
}

impl Law {
    const fn new() -> Self {
        Self { works: VecDeque::new(), spare: 0, wanted: FIRST_SPARE_US, seen: 0, held: 0 }
    }

    fn period(&mut self, paces: impl IntoIterator<Item = Pace>) -> Option<Duration> {
        let mut seen = false;
        for pace in paces {
            seen = true;
            if self.works.len() == 2 * WORKS {
                self.works.pop_front();
            }
            self.works.push_back(pace.work);
            self.spare = pace.spare;
            // (Without a wait of ours the processor is late by itself.)
            let over = pace.idle.min(MOST_IDLE_US) - IDLE_US;
            if self.held != 0 {
                self.wanted = (self.wanted + over / 4).clamp(SPARE_US[0], SPARE_US[1]);
            } else if over < 0 {
                self.wanted = self.wanted.min((self.wanted - UNLEARNT_US).max(FIRST_SPARE_US));
            }
        }
        self.seen = self.seen << 1 | u8::from(seen);
        if self.seen.count_ones() < SEEN_OF_8 {
            return None;
        }
        let work = self.work();
        let us = work + (self.spare - self.wanted).min(2 * work) * 3 / 20;
        Some(Duration::from_micros(us.max(0).unsigned_abs()))
    }

    /// The card's time for a frame: the mean of the last [`WORKS`], each for
    /// no more than half as much again as the longest of those before.
    fn work(&self) -> i64 {
        let before = self.works.len().saturating_sub(WORKS);
        let most = self.works.iter().take(before).max().map_or(i64::MAX, |longest| longest * 3 / 2);
        let last = self.works.iter().skip(before);
        let frames = last.len().max(1) as i64;
        last.map(|&work| work.min(most)).sum::<i64>() / frames
    }

    fn wait(&mut self, paces: impl IntoIterator<Item = Pace>, since_last: Option<Duration>) -> Duration {
        let left = match (self.period(paces), since_last) {
            (Some(period), Some(since)) => period.saturating_sub(since).min(MOST_WAIT),
            _ => Duration::ZERO,
        };
        let wait = if left < LEAST_WAIT { Duration::ZERO } else { left };
        self.held = self.held << 1 | u8::from(!wait.is_zero());
        wait
    }
}

/// `CMAC_TICK_PACE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    /// `0`: the driver's sleep alone, as before 2026-12-24.
    Never,
    /// Unset, and `boost`: in place of the driver's sleep, where the driver
    /// has one, with Reflex on and at Boost.
    InPlace,
    /// `1`: not at Boost, and also on a card whose driver has no Reflex (for
    /// trials).
    Always,
}

fn choice_by(value: Option<&str>) -> Choice {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off" | "false" | "no") => Choice::Never,
        Some("1" | "on" | "true" | "always") => Choice::Always,
        _ => Choice::InPlace,
    }
}

/// Whether our wait may have the ticks at the mode asked for (`wanted`): at On,
/// and at Boost unless the choice is `1`.
const fn on_at(choice: Choice, wanted: u8) -> bool {
    wanted == Mode::On as u8 || (wanted == Mode::Boost as u8 && matches!(choice, Choice::InPlace))
}

fn choice() -> Choice {
    static CHOICE: OnceLock<Choice> = OnceLock::new();
    *CHOICE.get_or_init(|| {
        let choice = choice_by(std::env::var("CMAC_TICK_PACE").ok().as_deref());
        tracing::info!(
            ?choice,
            "low latency: our own wait before a game tick in place of the driver's sleep, without generated frames, a \
             frame cap or VSync (CMAC_TICK_PACE; 0: the driver's sleep alone; 1: not at Reflex's Boost)"
        );
        choice
    })
}

/// What decides whether our wait stands in.
#[derive(Clone, Copy, Debug)]
struct Now {
    /// Reflex is asked to be at a mode our wait may have ([`on_at`]).
    on: bool,
    /// The driver has Reflex.
    driver: bool,
    /// Frames are generated or about to be, or Frame Warp needs the markers.
    generating: bool,
    /// A frame cap or the screen holds the frames.
    held: bool,
    /// The card's times can be taken.
    timed: bool,
}

const fn ours(choice: Choice, now: Now) -> bool {
    let offered = match choice {
        Choice::Never => false,
        Choice::InPlace => now.driver,
        Choice::Always => true,
    };
    offered && now.on && !now.generating && !now.held && now.timed
}

/// Whether our own wait stands in for the driver's sleep now.
pub(crate) fn stands_in() -> bool {
    let choice = choice();
    if choice == Choice::Never {
        return false;
    }
    ours(
        choice,
        Now {
            on: on_at(choice, WANTED.load(Relaxed)),
            driver: API.get().is_some_and(Result::is_ok),
            generating: crate::dlssfg::asked_count() != 0
                || crate::dlssfg::generator_effective()
                || crate::slfg::generated_each() != 0
                || crate::xefg::on()
                || crate::framewarp::active(),
            // (An interval of a microsecond is this tree's "uncapped".)
            held: crate::host::vsync_requested()
                || crate::frame::cap_rendered().is_some()
                || crate::frame::interval_us() > 1,
            timed: cardpace::able(),
        },
    )
}

/// Whether our wait stands in at Boost now: the driver's mode is off then, and
/// only the clocks of its Boost are asked for (`super::lift_now`).
pub(super) fn keeps_clocks() -> bool {
    WANTED.load(Relaxed) == Mode::Boost as u8 && stands_in()
}

static TICKS: LazyLock<Mutex<(Law, Option<Instant>)>> = LazyLock::new(|| Mutex::new((Law::new(), None)));
static STANDING: AtomicBool = AtomicBool::new(false);
/// Since the last line: ticks, those that waited and for how long, frames
/// timed, and the sums of their times.
static COUNTED: AtomicU64 = AtomicU64::new(0);
static WAITED: AtomicU64 = AtomicU64::new(0);
static WAITED_US: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);
static SUMS: [AtomicI64; 3] = [const { AtomicI64::new(0) }; 3];

/// A game tick is about to run: our wait, where it stands in.
pub(super) fn before_tick() {
    let on = stands_in();
    cardpace::want(on);
    if STANDING.swap(on, Relaxed) != on {
        tracing::info!(
            "low latency: {}",
            if !on {
                "the driver's sleep, no wait of ours"
            } else if keeps_clocks() {
                "our own wait stands in for the driver's sleep at Boost, the driver's low latency mode off and the \
                 card's clocks kept up meanwhile (CMAC_TICK_PACE; 0: the driver's sleep)"
            } else {
                "our own wait stands in for the driver's sleep"
            }
        );
        *TICKS.lock().unwrap_or_else(PoisonError::into_inner) = (Law::new(), None);
    }
    if !on {
        return;
    }
    let paces = cardpace::take();
    FRAMES.fetch_add(paces.len() as u64, Relaxed);
    for (sum, us) in SUMS.iter().zip([|p: &Pace| p.work, |p: &Pace| p.idle, |p: &Pace| p.spare] as [fn(&Pace) -> i64; 3]) {
        sum.fetch_add(paces.iter().map(us).sum(), Relaxed);
    }
    COUNTED.fetch_add(1, Relaxed);
    let mut ticks = TICKS.lock().unwrap_or_else(PoisonError::into_inner);
    let (law, last) = &mut *ticks;
    let wait = law.wait(paces, last.map(|at| at.elapsed()));
    if !wait.is_zero() {
        let _zone = cmac_tracy::zone!("low latency: our own wait before the game tick");
        let began = Instant::now();
        std::thread::sleep(wait);
        let us = began.elapsed().as_micros() as u64;
        crate::host::note_hitch_us(crate::host::HITCH_REFLEX, us);
        WAITED.fetch_add(1, Relaxed);
        WAITED_US.fetch_add(us, Relaxed);
    }
    *last = Some(Instant::now());
}

/// The log's line of the time since the last one.
pub(super) fn line() {
    let ticks = COUNTED.swap(0, Relaxed);
    let (waited, waited_us) = (WAITED.swap(0, Relaxed), WAITED_US.swap(0, Relaxed));
    let frames = FRAMES.swap(0, Relaxed);
    let [work, idle, spare] = [0, 1, 2].map(|i| SUMS[i].swap(0, Relaxed) as f64 / 1e3 / frames.max(1) as f64);
    if ticks == 0 {
        return;
    }
    tracing::info!(
        "  Low latency, our own wait: {waited} of {ticks} game ticks waited, {:.1} ms on average over all of them; over \
         {frames} frames the card worked {work:.1} ms, was without work {idle:.2} ms, and the list that came last was \
         there {spare:.1} ms before the card asked for it",
        waited_us as f64 / 1e3 / ticks as f64,
    );
    if keeps_clocks() {
        let wanted = TICKS.lock().unwrap_or_else(PoisonError::into_inner).0.wanted;
        tracing::info!(
            "  Low latency, our own wait at Boost: it adds {:.1} ms of input delay (so long a frame's last list lay \
             ready before the card asked for it, on average); it aims at {:.1} ms now",
            spare.max(0.0),
            wanted.max(0) as f64 / 1e3,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_read_and_unset_stands_in_for_the_driver() {
        for off in ["0", "off", " No ", "FALSE"] {
            assert_eq!(choice_by(Some(off)), Choice::Never, "{off:?}");
        }
        for on in ["1", "on", "always"] {
            assert_eq!(choice_by(Some(on)), Choice::Always, "{on:?}");
        }
        assert_eq!([None, Some(""), Some("auto"), Some("boost"), Some(" Boost ")].map(choice_by), [Choice::InPlace; 5]);
    }

    #[test]
    fn boost_is_ours_unless_the_choice_is_1() {
        let [off, on, boost] = [Mode::Off, Mode::On, Mode::Boost].map(|mode| mode as u8);
        assert_eq!([off, on, boost].map(|mode| on_at(Choice::InPlace, mode)), [false, true, true]);
        assert_eq!([off, on, boost].map(|mode| on_at(Choice::Always, mode)), [false, true, false]);
    }

    /// A driver that takes every mode and whose sleep is over at once.
    mod driver {
        use std::ffi::c_void;
        use std::sync::PoisonError;
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

        use super::super::super::testing::{TOLD, driver_told};
        use super::super::super::{API, Api, Marker, SleepMode, tick_begin, tick_end};

        static SLEPT: AtomicU64 = AtomicU64::new(0);

        unsafe extern "C" fn set_sleep_mode(_: *mut c_void, mode: *mut SleepMode) -> i32 {
            // SAFETY: the caller's structure.
            let mode = unsafe { &*mode };
            driver_told(mode.low_latency != 0, mode.boost != 0).unwrap()
        }

        unsafe extern "C" fn sleep(_: *mut c_void) -> i32 {
            SLEPT.fetch_add(1, Relaxed);
            0
        }

        unsafe extern "C" fn marker(_: *mut c_void, _: *mut Marker) -> i32 {
            0
        }

        pub(super) fn install() {
            *TOLD.lock().unwrap_or_else(PoisonError::into_inner) = Some(Vec::new());
            assert!(API.set(Ok(Api { streamline: false, device: 0, set_sleep_mode, sleep, marker, get_latency: None })).is_ok());
        }

        /// What it was told since the last call, as low latency and boost.
        pub(super) fn told() -> Vec<(bool, bool)> {
            std::mem::take(TOLD.lock().unwrap_or_else(PoisonError::into_inner).as_mut().unwrap())
        }

        /// Runs a game tick: what the driver was told, and how often it slept.
        pub(super) fn tick() -> (Vec<(bool, bool)>, u64) {
            tick_begin();
            tick_end();
            (told(), SLEPT.swap(0, Relaxed))
        }
    }

    /// The driver's mode off, then the clocks of Boost.
    const OURS: [(bool, bool); 2] = [(false, false), (false, true)];
    const DRIVERS: [(bool, bool); 1] = [(true, true)];

    fn drivers_from_here(what: &str) {
        assert_eq!(driver::tick(), (DRIVERS.to_vec(), 1), "{what}: Boost is the driver's again from this tick on");
        assert!(!stands_in() && !STANDING.load(Relaxed) && super::super::ACTIVE.load(Relaxed), "{what}");
        assert_eq!(driver::tick(), (vec![], 1), "{what}: told once, and it sleeps before every tick");
    }

    fn ours_from_here(what: &str) {
        assert_eq!(driver::tick(), (OURS.to_vec(), 0), "{what}: no sleep of the driver's from this tick on");
        assert!(stands_in() && STANDING.load(Relaxed) && !super::super::ACTIVE.load(Relaxed), "{what}");
        {
            let mut ticks = TICKS.lock().unwrap();
            let law = &mut ticks.0;
            assert!(law.works.is_empty() && law.wanted == FIRST_SPARE_US && law.held == 0, "{what}: it begins afresh");
            // Something learnt, that must not outlive the next change.
            law.works.push_back(40_000);
            law.wanted = 9_000;
        }
        assert_eq!(driver::tick(), (vec![], 0), "{what}: told once");
    }

    /// Frame generation, a frame cap and VSync switched on and off in play, with Reflex at Boost: at the next
    /// tick there is one wait, the driver's or ours, and the card's clocks are up with either.
    #[test]
    fn at_boost_the_ticks_change_hands_at_every_switch() {
        const NAME: &str = "at_boost_the_ticks_change_hands_at_every_switch";
        crate::host::alone_in_process::alone(module_path!(), NAME, &[("CMAC_TICK_PACE", ""), ("CMAC_REFLEX_CPU_SLEEP", "always")], || {
            let generate = |on: bool| {
                crate::dlssfg::ask(u32::from(on));
            };
            let cap = |on: bool| crate::frame::cap(Some(if on { 90 } else { 0 }));
            let vsync = |on: bool| crate::host::set_vsync(on);
            driver::install();
            super::super::set(Mode::Boost);
            cap(false);
            vsync(false);
            ours_from_here("the start");

            let switches: [(&str, &dyn Fn(bool)); 3] = [("frame generation", &generate), ("a frame cap", &cap), ("VSync", &vsync)];
            for (what, switch) in switches {
                switch(true);
                drivers_from_here(&format!("{what} on"));
                switch(false);
                ours_from_here(&format!("{what} off"));
            }

            // Two at once: ours only when both are off.
            generate(true);
            cap(true);
            drivers_from_here("frame generation and a cap");
            generate(false);
            assert_eq!(driver::tick(), (vec![], 1), "the cap still holds the frames");
            vsync(true);
            cap(false);
            assert_eq!(driver::tick(), (vec![], 1), "VSync does now");
            vsync(false);
            ours_from_here("both off");

            // There and back between two ticks, seen by the thread that presents.
            generate(true);
            assert!(super::super::api().is_some());
            assert_eq!(driver::told(), DRIVERS);
            generate(false);
            assert!(super::super::api().is_none());
            assert_eq!(driver::told(), OURS);
            assert_eq!(driver::tick(), (vec![], 0));

            // The mode itself: the clocks go with Boost and come back with it, the wait stays ours.
            for (mode, told, stands) in [
                (Mode::On, (false, false), true),
                (Mode::Boost, (false, true), true),
                (Mode::Off, (false, false), false),
                (Mode::Boost, (false, true), true),
            ] {
                super::super::set(mode);
                assert_eq!(driver::tick(), (vec![told], 0), "{mode:?}");
                assert_eq!(STANDING.load(Relaxed), stands, "{mode:?}");
            }
        });
    }

    #[test]
    fn reflex_keeps_every_frame_it_is_needed_for() {
        let free = Now { on: true, driver: true, generating: false, held: false, timed: true };
        assert!(ours(Choice::InPlace, free));
        assert!(!ours(Choice::Never, free));
        for (what, now) in [
            ("another mode", Now { on: false, ..free }),
            ("generated frames", Now { generating: true, ..free }),
            ("a cap or VSync", Now { held: true, ..free }),
            ("no timestamps", Now { timed: false, ..free }),
        ] {
            for choice in [Choice::InPlace, Choice::Always] {
                assert!(!ours(choice, now), "{what}, {choice:?}");
            }
        }
        let amd = Now { driver: false, ..free };
        assert!(!ours(Choice::InPlace, amd), "nothing changes on a card without Reflex");
        assert!(ours(Choice::Always, amd), "but for a trial");
    }

    #[test]
    fn what_a_loading_screen_taught_is_unlearnt_in_play() {
        let mut law = Law::new();
        let since = Some(Duration::from_millis(1));
        // The card runs dry while the title loads, a tick held back now and then.
        for _ in 0..400 {
            law.wait([Pace { work: 3_000, idle: 9_000, spare: -900 }], since);
        }
        assert!(law.wanted > 9_000, "{}", law.wanted);
        // In play it always has work, and the lists come 10 ms ahead of it.
        let mut ticks = 0;
        while law.wait([Pace { work: 19_000, idle: 0, spare: 10_000 }], Some(Duration::from_millis(19))).is_zero() {
            ticks += 1;
            assert!(ticks < 200, "still {} ms wanted, and no tick held back", law.wanted / 1_000);
        }
    }


    /// Frames until a frame's times are known, and how many the title's
    /// threads may be ahead of the card.
    const LATE: usize = 3;
    const AHEAD: usize = 2;

    #[derive(Clone, Copy)]
    struct Load {
        update: f64,
        /// When each list is sent, from the start of the rendering, and its
        /// share of the card's time.
        lists: [(f64, f64); 4],
        render: f64,
        uneven: f64,
    }

    const LOAD: Load = Load { update: 8.0, lists: [(1.0, 0.1), (2.0, 0.1), (3.0, 0.1), (11.0, 0.7)], render: 13.0, uneven: 0.0 };

    #[derive(Default, Debug)]
    struct Course {
        frame_ms: f64,
        latency_ms: f64,
        idle_ms: f64,
        wait_ms: f64,
    }

    fn course(load: Load, card: impl Fn(usize) -> f64, paced: bool, frames: std::ops::Range<usize>) -> Course {
        let mut law = Law::new();
        let (mut ends, mut paces) = (vec![0.0f64], Vec::new());
        let (mut rendered, mut began) = (0.0f64, 0.0f64);
        let mut sum = Course::default();
        let mut first_end = 0.0;
        for frame in 0..frames.end {
            let swing = 1.0 + load.uneven * [0.0, 1.0, -0.6, 0.4, -1.0, 0.2][frame % 6];
            let taken = (began + load.update * swing).max(rendered);
            rendered = taken + load.render * swing;
            let before = *ends.last().unwrap();
            let (mut end, mut spare, mut hole) = (before, f64::MAX, 0.0);
            for (at, share) in load.lists {
                let sent = taken + at * swing;
                spare = spare.min(end - sent);
                hole += (sent - end).max(0.0);
                end = end.max(sent) + share * card(frame);
            }
            ends.push(end);
            paces.push(Pace { work: (card(frame) * 1e3) as i64, idle: (hole * 1e3) as i64, spare: (spare * 1e3) as i64 });
            let soonest = taken.max(ends[(frame + 2).saturating_sub(AHEAD + 1)]);
            let known = frame.checked_sub(LATE).map(|k| paces[k]).filter(|_| paced);
            let wait = law.wait(known, Some(Duration::from_secs_f64((soonest - began).max(0.0) / 1e3))).as_secs_f64() * 1e3;
            if frame == frames.start {
                first_end = before;
            }
            if frames.contains(&frame) {
                sum.latency_ms += end - began;
                sum.idle_ms += hole;
                sum.wait_ms += wait;
            }
            began = soonest + wait;
        }
        let n = frames.len() as f64;
        Course {
            frame_ms: (ends.last().unwrap() - first_end) / n,
            latency_ms: sum.latency_ms / n,
            idle_ms: sum.idle_ms / n,
            wait_ms: sum.wait_ms / n,
        }
    }

    fn even(work: i64, idle: i64, spare: i64) -> [Pace; 1] {
        [Pace { work, idle, spare }]
    }

    #[test]
    fn a_tick_follows_the_last_by_the_cards_time_and_a_part_of_what_is_spare() {
        let mut law = Law::new();
        for _ in 1..SEEN_OF_8 {
            assert_eq!(law.period(even(20_000, 0, FIRST_SPARE_US)), None);
        }
        assert_eq!(law.period(even(20_000, 0, FIRST_SPARE_US)), Some(Duration::from_millis(20)));
        assert_eq!(law.period(even(20_000, 0, FIRST_SPARE_US + 10_000)), Some(Duration::from_micros(21_500)));
        assert_eq!(law.period(even(20_000, 0, FIRST_SPARE_US - 10_000)), Some(Duration::from_micros(18_500)));
        assert_eq!(law.period(even(24_000, 0, FIRST_SPARE_US)), Some(Duration::from_millis(21)));
        assert_eq!(law.period(even(1_000, 0, -900_000)), Some(Duration::ZERO));
    }

    #[test]
    fn times_that_stop_coming_never_wait() {
        let mut law = Law::new();
        let since = Some(Duration::ZERO);
        for tick in 0..64 {
            let known = (tick % 2 == 0).then(|| even(20_000, 0, 9_000)).into_iter().flatten();
            assert_eq!(law.wait(known, since), Duration::ZERO, "tick {tick}");
        }
        assert_eq!(law.wait(even(900_000, 0, FIRST_SPARE_US), None), Duration::ZERO, "no tick before");
    }

    #[test]
    fn it_takes_the_queue_away_and_no_frame() {
        for uneven in [0.0, 0.15, 0.3] {
            let load = Load { uneven, ..LOAD };
            let [free, paced] = [false, true].map(|on| course(load, |_| 21.0, on, 600..1_200));
            assert!(paced.frame_ms < free.frame_ms * 1.01, "{uneven}: {free:?} {paced:?}");
            assert!(paced.latency_ms < free.latency_ms - 20.0, "{uneven}: {free:?} {paced:?}");
        }
    }

    #[test]
    fn a_heavier_frame_in_every_two_to_four_costs_nothing() {
        for (light, heavy, every) in [(15.0, 30.0, 2), (16.0, 32.0, 3), (20.0, 40.0, 4), (15.0, 60.0, 4)] {
            let card = |frame| if frame % every == 0 { heavy } else { light };
            let [free, paced] = [false, true].map(|on| course(LOAD, card, on, 600..1_200));
            assert!(paced.frame_ms < free.frame_ms * 1.01, "one in {every}, {light} and {heavy}: {free:?} {paced:?}");
        }
    }

    #[test]
    fn it_does_nothing_where_the_card_waits_for_the_processor() {
        let [free, paced] = [false, true].map(|on| course(LOAD, |_| 9.0, on, 600..1_200));
        assert_eq!((paced.wait_ms, paced.frame_ms), (0.0, free.frame_ms), "{free:?} {paced:?}");
    }

    #[test]
    fn a_scene_suddenly_lighter_costs_three_frames_at_most() {
        let card = |frame| if frame < 600 { 26.0 } else { 16.0 };
        let before = course(LOAD, card, true, 400..600);
        let after = course(LOAD, card, true, 600..660);
        assert!(before.wait_ms > 10.0, "{before:?}");
        assert!(after.idle_ms * 60.0 < 3.0 * 26.0, "{after:?}");
    }
}
