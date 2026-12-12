//! The master plan's compile-before-play question (S2.2), one flow for both
//! engines. When Play is pressed and many of the game's pipelines are still
//! to be made, the launcher asks:
//!
//! > Compile all N pipelines before playing? This removes stutters and
//! > hitches. It can take 10 to 20 minutes or more depending on your PC and
//! > the number of pipelines (about M on this PC).
//!
//! with **Compile now** | **Play now** | **Always do this**. Added 2026-12-06
//! evening: the user chose the plan's dialog over larp's old always-compile
//! ("choice of course?? follow the plan"). What each answer does:
//!
//! - **Mudskipper**: Compile now translates the shaders and compiles every
//!   known pipeline (`warm`) before the run. Play now is the run as before:
//!   its workers make the pipelines as the title creates them, those of
//!   earlier runs first, so there may be hitches until it has them.
//! - **Larp**: Compile now is the launcher's preload passes, which every
//!   start had until now (`larp::preload`). Play now leaves them out: larp
//!   makes the rest itself at the game's menu, the count at the top, and the
//!   world starts when they are made. It is offered only where they fit in
//!   this PC's memory (`larp::fits_in_play`): NVIDIA's compiler keeps 70 to
//!   130 MB of commit for each pipeline it compiles fresh until the process
//!   ends, which the passes give back. (Larp+ for AMD's own passes, added
//!   earlier on 2026-12-11, went with Larp+ for AMD the same day.)
//! - **Always do this**: Compile now, and every later start compiles first
//!   without asking (`Choices::compile_first`; Settings > Game & tools turns
//!   it off, the launcher rework's place for it since 2026-12-10).
//!
//! While Compile now runs, the bar shows its progress, CANCEL stops it, and
//! PLAY NOW ends the compile and starts the game (`window::play_now`).
//!
//! M comes from this PC's own rate, kept after each compile of 200
//! pipelines or more ([`note`], `pipeline-rate.txt` in the launcher's
//! folder); until then from a measured rate scaled by the processor's
//! threads ([`Engine::reference_rate`]), and the question says it is an
//! estimate.

use std::path::Path;

/// Fewer than this still to make: no question, Play goes on as before.
/// About larp's own threshold for new preload passes (`PRELOAD_GROWN`: 64 KiB
/// of its list, ~100 pipelines).
pub(super) const ASK_FROM: u64 = 100;

/// The file this PC's compile rates are kept in, in the launcher's folder:
/// a line `<engine> <pipelines made> <seconds>` for each engine.
const RATE_FILE: &str = "pipeline-rate.txt";

/// A compile shorter than this does not set the rate (its start-up time
/// would weigh too much), and a rate kept from one is not read. 200 until
/// 2026-12-12; then 20,000, well past a compile's slow start (the first
/// thousands come at a fraction of the later pace, [`Eta`]'s notes): a compile
/// stopped in it kept a rate far too slow, and the question offered hours (the
/// user's PC had 6,322 in 671 s kept, about 2 hours 40 minutes for 89,746).
/// Below it the reference rate for the processor stands.
const MEASURE_MADE: u64 = 20_000;
const MEASURE_SECS: f64 = 20.0;

/// Which engine's pipelines the question is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Engine {
    Mudskipper,
    Larp,
}

impl Engine {
    fn key(self) -> &'static str {
        match self {
            Engine::Mudskipper => "mudskipper",
            Engine::Larp => "larp",
        }
    }

    /// Pipelines a second on 16 processor threads where this PC has no rate
    /// of its own yet.
    fn reference_rate(self) -> f64 {
        match self {
            // The plan (S2.2): the RX 9070 XT tester's 9800X3D (16 threads)
            // made 1,000 pipelines about every 8.5 s.
            Engine::Mudskipper => 1000.0 / 8.5,
            // An RTX 5070 Ti with a 9800X3D (16 threads), 2026-12-06: a
            // launcher preload pass made 458 pipelines in 43 s, larp's start
            // included. NVIDIA's compiler is far slower than AMD's.
            Engine::Larp => 458.0 / 43.0,
        }
    }
}

/// The question Play asks, worked out for this PC.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Question {
    pub engine: Engine,
    /// Pipelines still to be made.
    pub missing: u64,
    /// About how long compiling them takes here, in minutes.
    pub minutes: f64,
    /// Whether the time is from this PC's own rate (else an estimate).
    pub measured: bool,
    /// Why Play now is not offered (larp, where the rest would not fit in
    /// memory), else `None`.
    pub no_play_now: Option<String>,
}

impl Question {
    /// The question for `missing` pipelines of `engine`, the time from the
    /// rate kept in `home`; `None` when there are too few to ask about.
    pub(super) fn new(engine: Engine, missing: u64, home: &Path, no_play_now: Option<String>) -> Option<Question> {
        if missing < ASK_FROM {
            return None;
        }
        let (rate, measured) = rate(home, engine);
        Some(Question { engine, missing, minutes: minutes(missing, rate), measured, no_play_now })
    }

    /// The question's heading.
    pub(super) fn heading(&self) -> String {
        format!("Compile all {} pipelines before playing?", super::fmt_num(self.missing as usize))
    }

    /// The question's text under its heading (the plan's, with "or more":
    /// on NVIDIA it can take longer than 20 minutes).
    pub(super) fn text(&self) -> String {
        format!(
            "This removes stutters and hitches. It can take 10 to 20 minutes or more depending on your PC and the number \
             of pipelines (about {} on this PC{}).",
            duration(self.minutes),
            if self.measured { "" } else { ", an estimate until it has compiled once" }
        )
    }

    /// What each answer does, a line each, in the order of the buttons.
    pub(super) fn answers(&self) -> [&'static str; 3] {
        // ("Always do this" names its switch's place as the launcher has it
        // since 2026-12-10, the launcher rework: Settings > Game & tools.)
        match self.engine {
            Engine::Mudskipper => [
                "Compile now: the shaders are translated and the pipelines compiled first, with a bar. CANCEL stops; \
                 PLAY NOW starts the game at any time.",
                "Play now: the game starts at once and compiles them as it goes, so there may be hitches until it has \
                 them all.",
                "Always do this: every start compiles first without asking (Settings > Game & tools turns it off).",
            ],
            Engine::Larp => [
                "Compile now: they are compiled in passes before the game opens, with a bar. CANCEL stops; PLAY NOW \
                 starts the game at any time.",
                "Play now: the game opens at once and compiles them at its menu, the count at the top; the world starts \
                 when they are made.",
                "Always do this: every start compiles first without asking (Settings > Game & tools turns it off).",
            ],
        }
    }

    /// The small line under each button.
    pub(super) fn button_notes(&self) -> [String; 3] {
        [
            format!("about {}", duration(self.minutes)),
            match self.engine {
                Engine::Mudskipper => "compile in the background".to_owned(),
                Engine::Larp => "compile at the game's menu".to_owned(),
            },
            "compile first every time".to_owned(),
        ]
    }
}

/// The four steps in plain words, shown in the question in place of its
/// answers by "What are pipelines? (H)" (2026-12-06, the master plan's S2.1:
/// pipelines explained in the launcher itself, not only in
/// `docs/pipelines.md`, which says the same at more length).
pub(super) const FOUR_STEPS_HEADING: &str = "What compiling pipelines means";
pub(super) const FOUR_STEPS: [&str; 4] = [
    "1. Translating: the console's shaders become DXIL, the shader language Direct3D 12 on Windows understands. \
     Mudskipper does it once for each new build of its translator and keeps the results; larp brings its own \
     shaders and skips this step.",
    "2. Compiling a pipeline: the graphics driver turns a shader and the way it draws into code for your card. It \
     takes processor time and memory, hardly the card. The driver keeps what it made on disk; a driver update \
     starts again from nothing.",
    "3. Preload: the pipelines earlier runs used are asked for before the game needs them. Fast where the driver \
     has them already, slow where it does not.",
    "4. In play: a pipeline the game needs that is not made yet is waited for, which is a hitch, or skipped, which \
     is a missing object or flicker.",
];
pub(super) const FOUR_STEPS_END: &str =
    "So the fewer are left to make when the game starts, the smoother it plays.";

/// This PC's rate for `engine` in pipelines a second, and whether it was
/// measured here (else the reference rate for its processor threads).
pub(super) fn rate(home: &Path, engine: Engine) -> (f64, bool) {
    let threads = std::thread::available_parallelism().map_or(8, |n| n.get());
    match parse_rate(&read(home), engine) {
        Some(rate) => (rate, true),
        None => (scaled(engine, threads), false),
    }
}

/// The reference rate for `threads` processor threads.
fn scaled(engine: Engine, threads: usize) -> f64 {
    engine.reference_rate() * threads.max(1) as f64 / 16.0
}

/// Minutes to make `missing` pipelines at `rate` a second.
pub(super) fn minutes(missing: u64, rate: f64) -> f64 {
    missing as f64 / rate.max(0.01) / 60.0
}

/// `minutes` in words: "under a minute", "12 minutes", "2 hours 5 minutes".
pub(super) fn duration(minutes: f64) -> String {
    let whole = minutes.round() as u64;
    match whole {
        0 => "under a minute".to_owned(),
        1 => "1 minute".to_owned(),
        2..60 => format!("{whole} minutes"),
        _ => {
            let (h, m) = (whole / 60, whole % 60);
            let hours = if h == 1 { "1 hour".to_owned() } else { format!("{h} hours") };
            if m == 0 { hours } else { format!("{hours} {m} minutes") }
        }
    }
}

/// Keeps a finished (or ended) compile's rate, `made` pipelines in `secs`,
/// for the next question: where it was long enough to tell.
pub(super) fn note(home: &Path, engine: Engine, made: u64, secs: f64) {
    if made < MEASURE_MADE || secs < MEASURE_SECS {
        return;
    }
    let _ = std::fs::create_dir_all(home);
    let _ = std::fs::write(home.join(RATE_FILE), with_rate(&read(home), engine, made, secs));
}

/// `text` with `engine`'s line replaced by `made` and `secs`.
fn with_rate(text: &str, engine: Engine, made: u64, secs: f64) -> String {
    let mut out: String = text
        .lines()
        .filter(|l| !l.trim().is_empty() && l.split_whitespace().next() != Some(engine.key()))
        .map(|l| format!("{l}\n"))
        .collect();
    out.push_str(&format!("{} {made} {secs:.1}\n", engine.key()));
    out
}

/// `engine`'s rate in `text`, pipelines a second.
fn parse_rate(text: &str, engine: Engine) -> Option<f64> {
    text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        if words.next()? != engine.key() {
            return None;
        }
        let made: f64 = words.next()?.parse().ok()?;
        let secs: f64 = words.next()?.parse().ok()?;
        // (One kept from a compile stopped in its slow start is not read,
        // 2026-12-12: [`MEASURE_MADE`].)
        (made >= MEASURE_MADE as f64 && secs > 0.0).then(|| made / secs)
    })
}

fn read(home: &Path) -> String {
    std::fs::read_to_string(home.join(RATE_FILE)).unwrap_or_default()
}

// The time left of a compile under way, for the launcher's bar (2026-12-11,
// the user's note: "the eta for pipelines needs to be updated, so right now it
// says like 181mins and that not true cuz it will shoot up so need a decent eta
// for time to do that for both amd and nvidia"). It was the pipelines left at
// the average rate since the pass began: the first seconds make the pipelines
// the driver already has (fast), the rest are compiled fresh (slow), so the
// early time was far too short and then climbed for the whole compile. Now:
//
// - the rate is the lower of the last 10-second slice's ([`ETA_SLICE`]) and
//   the median of the last three slices': one fast burst does not move it
//   (the median), and a slowing compile (later pipelines are slower) is
//   followed at once (the last slice), a faster one once it lasts two slices;
// - that rate is smoothed ([`ETA_SMOOTH_SECS`]) and the time shown may move
//   by at most 5% a second beyond counting down ([`ETA_STEP`]), so it never
//   jumps between refreshes; a quiet moment only counts it down;
// - until there are 30 seconds of counts, and while nothing has been made for
//   20 seconds ([`ETA_STALL`]), there is no time: "estimating" is shown.
//
// 2026-12-12, the user: "pipelines still give a wrong estimate, it goes slow
// at first the pipelines then really fast so its not accurate ... like 0-3k is
// slow and then it shoots to like 50 odd k". The note above read "it will
// shoot up" as the time; it is the count. A compile starts slow (the first
// pipelines bring new shaders to translate and the driver to compile; later
// ones reuse them, his preload.log of 00:16: about 20 a second for the first
// 3,000 of 89,746) and then runs many times faster. So now:
//
// - no time is shown over the slow start, the first 4% of the list made in
//   the pass (at most 4,000, [`ETA_HEAD`]), and the rate is measured from its
//   end, so the slow start's pace never stands for the whole compile;
// - a faster rate brings the time down at once (it still goes up by at most
//   5% a second): it trailed a speed-up by minutes before.

/// The slices the rate is taken in, seconds, and how many are looked at.
const ETA_SLICE: f64 = 10.0;
const ETA_SLICES: usize = 3;
/// The counts kept, seconds: the slices and one more.
const ETA_WINDOW: f64 = ETA_SLICE * (ETA_SLICES as f64 + 1.0);
/// Pipelines made in the counts kept before a time is shown at all.
const ETA_MIN_MADE: u64 = 10;
/// Seconds with none made that are a stall: no time is shown then.
const ETA_STALL: f64 = 20.0;
/// How quickly the smoothed rate follows the measured one (seconds to about
/// two thirds of a change).
const ETA_SMOOTH_SECS: f64 = 10.0;
/// How far the time shown may go up in a second beyond counting down, as a
/// share of itself (and 2 s at least). (Down it may go at once since
/// 2026-12-12.)
const ETA_STEP: f64 = 0.05;
/// The slow start, as a share of the list (1 in 25: 4%), and its most:
/// "estimating" until that many are made in the pass (2026-12-12).
const ETA_HEAD_SHARE: u64 = 25;
const ETA_HEAD_MOST: u64 = 4_000;

/// How many of a list of `of` the slow start is ([`ETA_HEAD_SHARE`]).
fn eta_head(of: u64) -> u64 {
    (of / ETA_HEAD_SHARE).min(ETA_HEAD_MOST)
}

/// The time left of a compile from its counts ([`Eta::update`]).
#[derive(Debug, Default)]
pub(super) struct Eta {
    /// `(seconds, made)` of the counts kept, oldest first.
    counts: std::collections::VecDeque<(f64, u64)>,
    /// When the count last went up.
    moved: f64,
    /// The smoothed rate, pipelines a second, and when it was last updated.
    rate: Option<(f64, f64)>,
    /// The time shown last, seconds left, and when.
    shown: Option<(f64, f64)>,
    /// The count at the pass's first reading, and whether the slow start
    /// past it is behind ([`eta_head`]; 2026-12-12).
    began: Option<u64>,
    head_done: bool,
}

impl Eta {
    /// The count `made` of `of` at `secs` (seconds on any clock that only goes
    /// forward, read about once a second): about how many seconds are left,
    /// `None` while there is no honest time ("estimating"). A count that goes
    /// down (larp's next pass counts from 0 again) starts the estimate over.
    pub(super) fn update(&mut self, secs: f64, made: u64, of: u64) -> Option<u64> {
        if self.counts.back().is_some_and(|&(t, m)| made < m || secs < t) {
            *self = Eta::default();
        }
        if of > 0 && made >= of {
            self.shown = Some((secs, 0.0));
            return Some(0);
        }
        // The slow start (2026-12-12): no time, and only the latest count
        // kept, so the rate is measured from where it ends.
        let began = *self.began.get_or_insert(made);
        if !self.head_done {
            if made.saturating_sub(began) < eta_head(of) {
                self.counts.clear();
                self.counts.push_back((secs, made));
                self.moved = secs;
                return None;
            }
            self.head_done = true;
        }
        if self.counts.back().is_none_or(|&(_, m)| made > m) {
            self.moved = secs;
        }
        self.counts.push_back((secs, made));
        // The oldest kept is the last at or before the window's start.
        while self.counts.len() > 2 && self.counts[1].0 <= secs - ETA_WINDOW {
            self.counts.pop_front();
        }
        // A stall: no time, and the counts before it are let go, so the time
        // after it is from the rate after it (30 seconds of it, as at the start).
        if secs - self.moved >= ETA_STALL {
            self.counts.clear();
            self.counts.push_back((secs, made));
            self.rate = None;
            self.shown = None;
            return None;
        }
        let measured = self.measured_rate(secs, made);
        if measured.is_none() {
            self.rate = None;
            self.shown = None;
            return None;
        }
        // A quiet moment (no slice rate, not yet a stall): the time shown
        // counts down.
        let counted = self.shown.map(|(at, was)| (at, was, (was - (secs - at).max(0.0)).max(0.0)));
        let left = match (measured, counted) {
            (Some(measured), _) if measured > 0.0 => {
                let rate = match self.rate {
                    Some((r, at)) => r + (measured - r) * (1.0 - (-(secs - at).max(0.0) / ETA_SMOOTH_SECS).exp()),
                    None => measured,
                };
                self.rate = Some((rate, secs));
                let target = of.saturating_sub(made) as f64 / rate;
                match counted {
                    // (Up by a step at most; down at once, 2026-12-12: a
                    // compile that speeds up is shown so straight away.)
                    Some((at, was, counted)) => {
                        let step = (was * ETA_STEP).max(2.0) * (secs - at).max(1.0);
                        target.min(counted + step)
                    }
                    None => target,
                }
            }
            (_, Some((.., counted))) => counted,
            _ => return None,
        };
        self.shown = Some((secs, left));
        Some(left.round() as u64)
    }

    /// The rate the time is worked out at ([`Eta`]'s notes), 0 in a quiet
    /// slice; `None` before 30 seconds of counts or with too few made.
    fn measured_rate(&self, secs: f64, made: u64) -> Option<f64> {
        let &(first, first_made) = self.counts.front()?;
        if secs - first < ETA_SLICE * ETA_SLICES as f64 || made.saturating_sub(first_made) < ETA_MIN_MADE {
            return None;
        }
        // The count at `t`: the last one read at or before it.
        let at = |t: f64| self.counts.iter().take_while(|&&(when, _)| when <= t).last().map_or(first_made, |&(_, m)| m);
        let slices: Vec<f64> = (0..ETA_SLICES)
            .map(|k| {
                let end = secs - ETA_SLICE * k as f64;
                at(end).saturating_sub(at(end - ETA_SLICE)) as f64 / ETA_SLICE
            })
            .collect();
        let mut sorted = slices.clone();
        sorted.sort_by(f64::total_cmp);
        Some(slices[0].min(sorted[ETA_SLICES / 2]))
    }
}

/// About `secs` left, in words for the bar (2026-12-11, with [`Eta`]): seconds
/// under a minute (to 5 s), minutes under an hour, then hours and minutes (to 5
/// minutes); `None` is "estimating time left".
pub(super) fn time_left(secs: Option<u64>) -> String {
    use mudskipper_core::i18n::{format, text};
    let Some(secs) = secs else { return text("launcher.progress.eta_estimating").to_owned() };
    if secs < 60 {
        return format("launcher.progress.eta_seconds", &[&(secs.div_ceil(5) * 5).max(5)]);
    }
    let minutes = (secs + 30) / 60;
    if minutes < 60 {
        return format("launcher.progress.eta_minutes", &[&minutes]);
    }
    let fives = (minutes + 2) / 5 * 5;
    format("launcher.progress.eta_hours", &[&(fives / 60), &(fives % 60)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_kept_a_line_for_each_engine() {
        let text = with_rate("", Engine::Larp, 458, 43.0);
        let text = with_rate(&text, Engine::Mudskipper, 88_479, 780.0);
        let text = with_rate(&text, Engine::Larp, 24_000, 3000.0);
        assert_eq!(text, "mudskipper 88479 780.0\nlarp 24000 3000.0\n");
        assert_eq!(parse_rate(&text, Engine::Larp), Some(8.0));
        assert!((parse_rate(&text, Engine::Mudskipper).unwrap() - 113.4).abs() < 0.1);
        assert_eq!(parse_rate("larp 0 10\n", Engine::Larp), None);
        // (2026-12-12: one from a compile stopped in its slow start, as the
        // user's PC kept, is not read.)
        assert_eq!(parse_rate("larp 6322 670.8\n", Engine::Larp), None);
        assert_eq!(parse_rate("larp x 10\n", Engine::Larp), None);
        assert_eq!(parse_rate("", Engine::Mudskipper), None);
    }

    /// The plan's example: 88,479 pipelines at 1,000 every 8.5 s, about 13
    /// minutes on the tester's 16 threads; half the threads, twice as long.
    #[test]
    fn the_estimate_matches_the_plans_example() {
        let m = minutes(88_479, scaled(Engine::Mudskipper, 16));
        assert!((12.0..13.0).contains(&m), "{m}");
        assert_eq!(duration(m), "13 minutes");
        let half = minutes(88_479, scaled(Engine::Mudskipper, 8));
        assert!((half / m - 2.0).abs() < 1e-9);
        assert_eq!(duration(0.2), "under a minute");
        assert_eq!(duration(1.2), "1 minute");
        assert_eq!(duration(60.0), "1 hour");
        assert_eq!(duration(125.4), "2 hours 5 minutes");
    }

    #[test]
    fn few_pipelines_ask_nothing_and_the_text_says_n_and_m() {
        let home = std::env::temp_dir().join(format!("mudskipper-compile-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(Question::new(Engine::Larp, ASK_FROM - 1, &home, None), None);
        let q = Question::new(Engine::Mudskipper, 12_345, &home, None).unwrap();
        assert!(!q.measured);
        assert_eq!(q.heading(), "Compile all 12,345 pipelines before playing?");
        assert!(q.text().contains("10 to 20 minutes") && q.text().contains("an estimate"), "{}", q.text());
        // (the file keeps tenths of a second)
        // (24,690 in 246.8 s: the same rate as 12,345 in 123.4 s, which is
        // too few to keep since 2026-12-12, `MEASURE_MADE`.)
        note(&home, Engine::Mudskipper, 24_690, 246.8);
        let q = Question::new(Engine::Mudskipper, 12_345, &home, None).unwrap();
        assert!(q.measured && (q.minutes - 123.4 / 60.0).abs() < 1e-6, "{q:?}");
        assert!(!q.text().contains("estimate"));
        // (too short a compile to tell keeps the rate as it was)
        note(&home, Engine::Mudskipper, 10, 1.0);
        assert!((rate(&home, Engine::Mudskipper).0 - 24_690.0 / 246.8).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&home);
    }

    // The time-left estimate's cases (2026-12-11, the user's note: "need a
    // decent eta for time to do that for both amd and nvidia"), with counts
    // made up a second apart.

    /// Feeds `eta` the counts of `rate(second)` pipelines a second from
    /// `from` to `to` seconds, starting at `made`; what it said each second
    /// and the count reached.
    fn feed(eta: &mut Eta, from: u64, to: u64, mut made: f64, of: u64, rate: impl Fn(u64) -> f64) -> (Vec<Option<u64>>, f64) {
        let mut said = Vec::new();
        for s in from..=to {
            said.push(eta.update(s as f64, made as u64, of));
            made += rate(s);
        }
        (said, made)
    }

    #[test]
    fn a_steady_compile_is_estimated_after_30_seconds_and_counts_down() {
        let mut eta = Eta::default();
        let (said, made) = feed(&mut eta, 0, 120, 0.0, 6_000, |_| 10.0);
        assert!(said[..30].iter().all(Option::is_none), "estimating first: {said:?}");
        // 6,000 at 10 a second: 600 s in all, 480 s left at 120 s.
        let left = said[120].unwrap();
        assert!((470..=490).contains(&left), "{left}");
        assert!((made - 1_210.0).abs() < 1e-9);
        // Each second it counts down by about one (from the first time
        // shown: after the slow start's 240 since 2026-12-12).
        let first = said.iter().position(Option::is_some).unwrap();
        for pair in said[first..].windows(2) {
            let (a, b) = (pair[0].unwrap() as i64, pair[1].unwrap() as i64);
            assert!((0..=2).contains(&(a - b)), "{a} then {b}");
        }
    }

    /// The case the user saw: the first seconds fast (pipelines the driver
    /// had), then fresh compiles at a tenth of the rate. The old estimate
    /// (the average since the start) was far too short and climbed; this one
    /// is near the truth once it shows a time and does not climb after.
    #[test]
    fn a_fast_start_does_not_make_the_time_too_short() {
        let mut eta = Eta::default();
        let of = 40_000;
        let rate = |s: u64| if s < 15 { 1_000.0 } else { 10.0 };
        let (said, made) = feed(&mut eta, 0, 300, 0.0, of, rate);
        // What is truly left at 300 s at 10 a second.
        let truth = (of as f64 - made) / 10.0;
        let first = said.iter().position(Option::is_some).unwrap();
        let shown: Vec<u64> = said[first..].iter().map(|s| s.unwrap()).collect();
        assert!(shown[0] as f64 > truth * 0.8, "the first time shown ({}) near the truth ({truth})", shown[0]);
        assert!(
            (said[300].unwrap() as f64 - truth).abs() < truth * 0.05,
            "{} against {truth}",
            said[300].unwrap()
        );
        for pair in shown.windows(2) {
            assert!(pair[1] <= pair[0] + 1, "never climbs: {} then {}", pair[0], pair[1]);
        }
        // The old way at 30 s: 15,150 made, 24,850 left at 505 a second.
        let old = (of as f64 - 15_150.0) * 30.0 / 15_150.0;
        assert!(old < truth * 0.25, "the old estimate was far too short: {old}");
    }

    /// Later pipelines slower: the time follows the slowing rate up, but by
    /// at most 5% a second, and settles at the slower rate's time.
    #[test]
    fn a_slowing_compile_raises_the_time_gently() {
        let mut eta = Eta::default();
        let of = 20_000;
        let (said, made) = feed(&mut eta, 0, 400, 0.0, of, |s| if s < 120 { 20.0 } else { 5.0 });
        // (From the first time shown: the slow start's 800 come first since
        // 2026-12-12.)
        let first = said.iter().position(Option::is_some).unwrap();
        for pair in said[first..].windows(2) {
            let (a, b) = (pair[0].unwrap() as f64, pair[1].unwrap() as f64);
            assert!(b <= a + (a * ETA_STEP).max(2.0) + 1.0, "a jump from {a} to {b}");
        }
        let truth = (of as f64 - made) / 5.0;
        let last = said[400].unwrap() as f64;
        assert!((last - truth).abs() < truth * 0.05, "{last} against {truth}");
    }

    /// Nothing made for a while: "estimating" (no time) after 20 seconds of
    /// it, a time again once the compile goes on.
    #[test]
    fn a_stall_shows_estimating_until_the_compile_goes_on() {
        let mut eta = Eta::default();
        let of = 10_000;
        let rate = |s: u64| if (100..160).contains(&s) { 0.0 } else { 10.0 };
        let (said, _) = feed(&mut eta, 0, 260, 0.0, of, rate);
        assert!(said[99].is_some());
        assert!(said[125..=160].iter().all(Option::is_none), "estimating in the stall: {:?}", &said[100..=165]);
        assert!(said[200..].iter().all(Option::is_some), "a time again after it");
        // From the rate after the stall: 8,600 left at 200 s at 10 a second.
        let left = said[200].unwrap() as f64;
        assert!((left - 860.0).abs() < 860.0 * 0.05, "{left}");
    }

    /// A new pass counts from 0 again: the estimate starts over; the end
    /// is nothing left.
    #[test]
    fn a_new_pass_starts_over_and_the_end_is_nothing_left() {
        let mut eta = Eta::default();
        let (said, _) = feed(&mut eta, 0, 60, 0.0, 5_000, |_| 10.0);
        assert!(said[60].is_some());
        assert_eq!(eta.update(61.0, 3, 5_000), None, "the next pass's first count");
        assert_eq!(eta.update(62.0, 5_000, 5_000), Some(0));
    }

    /// The case the user saw on 2026-12-12 ("it goes slow at first the
    /// pipelines then really fast ... 0-3k is slow and then it shoots to like
    /// 50 odd k"), as his preload.log had it: 89,746 listed, 1,289 there at
    /// the first count, about 20 a second to 3,000, then many times faster.
    /// No time over the slow start (it said over an hour there), and once the
    /// fast pace has run 30 seconds the time is near the truth.
    #[test]
    fn a_slow_start_then_fast_shows_no_time_until_the_pace_tells() {
        let mut eta = Eta::default();
        let of = 89_746;
        let rate = |made: f64| if made < 3_000.0 { 20.0 } else { 600.0 };
        let mut made = 1_289.0;
        let mut said = Vec::new();
        let mut fast_from = None;
        for s in 0..=200u64 {
            said.push(eta.update(s as f64, made as u64, of));
            if made >= 3_000.0 && fast_from.is_none() {
                fast_from = Some(s as usize);
            }
            made += rate(made);
        }
        let fast_from = fast_from.unwrap();
        // The slow start (about 86 s here): estimating throughout.
        assert!(said[..fast_from].iter().all(Option::is_none), "no time over the slow start");
        let first = said.iter().position(Option::is_some).expect("a time once the pace tells");
        assert!(first <= fast_from + 40, "shown {} s after the speed-up", first - fast_from);
        // Near the truth from the first time shown on.
        for (s, shown) in said.iter().enumerate().skip(first) {
            let Some(shown) = shown else { continue };
            let at = 1_289.0 + (fast_from as f64) * 20.0 + (s - fast_from) as f64 * 600.0;
            let truth = ((of as f64 - at) / 600.0).max(0.0);
            assert!((*shown as f64 - truth).abs() <= truth * 0.15 + 5.0, "at {s} s: {shown} against {truth}");
        }
    }

    /// A compile that speeds up part way brings its time down at once
    /// (2026-12-12): it fell by at most 5% a second before.
    #[test]
    fn a_compile_that_speeds_up_shows_it_at_once() {
        let mut eta = Eta::default();
        let of = 60_000;
        let (said, made) = feed(&mut eta, 0, 160, 0.0, of, |s| if s < 100 { 50.0 } else { 400.0 });
        let truth = (of as f64 - made) / 400.0;
        let last = said[160].unwrap() as f64;
        assert!((last - truth).abs() < truth * 0.15 + 5.0, "{last} against {truth}");
    }

    #[test]
    fn the_time_left_is_rounded_for_reading() {
        assert_eq!(time_left(None), "estimating time left");
        assert_eq!(time_left(Some(0)), "about 5 s left");
        assert_eq!(time_left(Some(42)), "about 45 s left");
        assert_eq!(time_left(Some(89)), "about 1 min left");
        assert_eq!(time_left(Some(90)), "about 2 min left");
        assert_eq!(time_left(Some(59 * 60 + 20)), "about 59 min left");
        assert_eq!(time_left(Some(59 * 60 + 40)), "about 1 h 0 min left");
        assert_eq!(time_left(Some(181 * 60)), "about 3 h 0 min left");
        assert_eq!(time_left(Some(2 * 3600 + 17 * 60)), "about 2 h 15 min left");
    }
}
