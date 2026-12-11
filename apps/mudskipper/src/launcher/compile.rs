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
//!   ends, which the passes give back.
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
/// would weigh too much).
const MEASURE_MADE: u64 = 200;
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
        (made > 0.0 && secs > 0.0).then(|| made / secs)
    })
}

fn read(home: &Path) -> String {
    std::fs::read_to_string(home.join(RATE_FILE)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_kept_a_line_for_each_engine() {
        let text = with_rate("", Engine::Larp, 458, 43.0);
        let text = with_rate(&text, Engine::Mudskipper, 88_479, 780.0);
        let text = with_rate(&text, Engine::Larp, 1200, 150.0);
        assert_eq!(text, "mudskipper 88479 780.0\nlarp 1200 150.0\n");
        assert_eq!(parse_rate(&text, Engine::Larp), Some(8.0));
        assert!((parse_rate(&text, Engine::Mudskipper).unwrap() - 113.4).abs() < 0.1);
        assert_eq!(parse_rate("larp 0 10\n", Engine::Larp), None);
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
        note(&home, Engine::Mudskipper, 12_345, 123.4);
        let q = Question::new(Engine::Mudskipper, 12_345, &home, None).unwrap();
        assert!(q.measured && (q.minutes - 123.4 / 60.0).abs() < 1e-6, "{q:?}");
        assert!(!q.text().contains("estimate"));
        // (too short a compile to tell keeps the rate as it was)
        note(&home, Engine::Mudskipper, 10, 1.0);
        assert!((rate(&home, Engine::Mudskipper).0 - 12_345.0 / 123.4).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&home);
    }
}
