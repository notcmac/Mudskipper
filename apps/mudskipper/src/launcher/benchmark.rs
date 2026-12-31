//! The Benchmark page's work (`window\page_benchmark.rs`): the game is started
//! once with the settings as they are and once for each set of changes to
//! them, measured with a warm-up and so many runs, and every result is kept
//! and can be compared.
//!
//! Written anew, with these differences:
//! - frame generation stays as it is set. What the game itself drew is the
//!   result, and the rate shown with frame generation stands beside it as a
//!   figure of its own.
//!
//! A run's changes go to the engine for that start alone, as launch overrides
//! typed for it: no setting of the player's is written.
//!
//! 2026-12-22.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Foundation::HWND;

use super::choices::{Choices, OUTPUTS};
use super::recommend::with_typed;
use super::{BUSY, Job, cmac};

pub(super) mod tool;
pub(super) mod tune;

/// The most variants beside the settings as they are, and the most results
/// compared at once.
pub(super) const VARIANTS: usize = 3;
pub(super) const COMPARED: usize = 4;
pub(super) const REPEATS: [u32; 3] = [1, 3, 5];
/// How long a run of the timed test is (s), and its warm-up.
pub(super) const SECONDS: [u32; 3] = [30, 60, 120];
const WARM_S: u32 = 30;
/// The game stands this long after its last run, so that the corner is read.
const CLOSE_AFTER: Duration = Duration::from_secs(6);

/// What a variant may change, in the order of [`Variant`]'s places.
pub(super) const FIELDS: [&str; 8] = [
    "launcher.output.label",
    "launcher.row.upscaler",
    "setting.upscaler_mode.label",
    "launcher.framegen.label",
    "setting.texture_detail.label",
    "launcher.bench.profile",
    "launcher.bench.field.learning",
    "launcher.engine.label",
];
const OUTPUT: usize = 0;
const FRAME_GENERATION: usize = 3;
const PROFILE: usize = 5;
/// The learning library and the self-tuning shaders off or on (2026-12-23, the learning plan's
/// A5 and §0b: a tester's off run and on run). On uses the saved tuning (`saved`): the on run
/// measures the choices made, never tunes during it.
const LEARNING: usize = 6;
/// Which engine plays (2026-12-27): asked where the card has both ([`cmac::native::offered`]).
pub(super) const ENGINE: usize = 7;
const LEARNING_OFF: &str = "CMAC_ADAPTIVE=0;CMAC_LIBRARY=0;CMAC_TUNE=0;CMAC_CONST_LEARN=0;CMAC_LDS_AUTO_TRIM=0";
const LEARNING_ON: &str = "CMAC_ADAPTIVE=1;CMAC_NVIDIA_NEW_WORK=1;CMAC_LIBRARY=1;CMAC_TUNE=saved;CMAC_CONST_LEARN=1;CMAC_LDS_AUTO_TRIM=1";

/// A variant's changes: 0 as set, else a place in [`choices`] and one.
pub(super) type Variant = [u8; FIELDS.len()];

/// What `field` may be changed to: the word shown, and the engine's switches
/// for it (empty for the console profile, which is a choice of the launcher's).
pub(super) fn choices(field: usize) -> Vec<(&'static str, String)> {
    let of = |name: &str, all: &[(&'static str, &str)]| all.iter().map(|(shown, value)| (*shown, format!("{name}={value}"))).collect();
    match field {
        OUTPUT => OUTPUTS.iter().skip(1).map(|(size, shown)| (*shown, format!("CMAC_RESOLUTION={size}"))).collect(),
        1 => of("CMAC_UPSCALER", &[(t("launcher.value.off"), "off"), ("DLSS", "dlss"), ("FSR", "fsr"), ("XeSS", "xess")]),
        2 => of(
            "CMAC_UPSCALER_SCALE",
            &[
                (t("menu.choice.native"), "native"),
                (t("menu.choice.ultra_quality"), "ultra quality"),
                (t("menu.choice.quality"), "quality"),
                (t("menu.choice.balanced"), "balanced"),
                (t("menu.choice.performance"), "performance"),
                (t("menu.choice.ultra_performance"), "ultra performance"),
            ],
        ),
        // (Intel's own frame generation would stand in its place.)
        FRAME_GENERATION => of("CMAC_XESS_FG=0;CMAC_FRAME_GENERATION", &[(t("launcher.value.off"), "off"), ("2x", "2x"), ("3x", "3x"), ("4x", "4x")]),
        4 => of("CMAC_TEXTURE_DETAIL", &[("\u{2212}2", "2"), ("\u{2212}1", "1"), (t("menu.value.default"), "0"), ("+1", "up1"), ("+2", "up2")]),
        PROFILE => vec![("Series X", String::new()), ("Series S", String::new())],
        LEARNING => vec![(t("launcher.value.off"), LEARNING_OFF.to_owned()), (t("launcher.value.on"), LEARNING_ON.to_owned())],
        ENGINE => vec![(cmac::native::STANDARD, String::new()), (cmac::native::NAME, String::new())],
        _ => Vec::new(),
    }
}

/// How it is measured: at the player's place, or along a track of the scene
/// tool's ([`tool::TRACKS`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum How {
    /// The timed test at the player's place: the page no longer offers it (2026-12-25), its results are still read.
    #[cfg_attr(not(test), expect(dead_code, reason = "no longer offered on the page"))]
    Here,
    Track(usize),
    /// A track over and over in one game, for about so many minutes (2026-12-29, the command
    /// line's `--minutes`): to see what grows as the game goes on.
    Long(usize, u32),
}

#[derive(Clone, Debug)]
pub(super) struct Plan {
    pub(super) how: How,
    pub(super) repeats: u32,
    pub(super) seconds: u32,
    pub(super) warm: bool,
    pub(super) uncapped: bool,
    pub(super) variants: Vec<Variant>,
    /// How many of the player's mods a scene flight has on (the command line's `--with-mods`,
    /// 2026-12-30); `None`, as ever, without any.
    pub(super) mods: Option<usize>,
}

/// What a result of `plan` keeps as its [`Entry::how`]: one with mods has their number in it, so
/// that [`Entry::like`] never takes it for a plain one.
fn how_name(plan: &Plan, tuning: bool) -> String {
    let before = if tuning { TUNE_PREFIX } else { "" };
    let mods = plan.mods.map_or_else(String::new, |n| format!("-with-{n}-mods"));
    match plan.how {
        How::Here => format!("here {}", plan.seconds),
        How::Track(at) => format!("{before}{}{mods}", tool::TRACKS[at.min(tool::TRACKS.len() - 1)]),
        How::Long(at, asked) => format!("{before}{}{mods}", tool::long_name(at, asked)),
    }
}

/// The switches `extra` with those of `switches` (`;` between) in place of
/// any typed before.
pub(super) fn with_switches(extra: &str, switches: &str) -> String {
    switches.split(';').filter_map(|part| part.split_once('=')).fold(extra.to_owned(), |extra, (name, value)| with_typed(&extra, name, Some(value)))
}

/// The choices `c` for one start with the changes of `variant`.
fn applied(c: &Choices, variant: &Variant, uncapped: bool) -> Choices {
    let mut c = c.clone();
    // (A benchmark starts no new game and imports no save.)
    (c.fresh_game, c.import_save) = (false, false);
    // (Nor varied weather, on by default since 2026-12-22: each run would be measured in another weather.)
    c.extra = with_switches(&c.extra, "CMAC_VARIED_WEATHER=off");
    if uncapped {
        c.extra = with_switches(&c.extra, "CMAC_FRAME_RATE=uncapped;CMAC_VSYNC=0");
    }
    for (field, &picked) in variant.iter().enumerate() {
        let Some(at) = usize::from(picked).checked_sub(1) else { continue };
        if field == PROFILE {
            c.series_s = at == 1;
        } else if field == ENGINE {
            c.native_engine = at == 1;
        } else if let Some((_, switches)) = choices(field).get(at) {
            c.extra = with_switches(&c.extra, switches);
        }
    }
    c
}

/// What a start with the choices `c` plays with, for the results: the name of
/// each field (a catalog key) and its value, `variant`'s in place of the
/// launcher's.
pub(super) fn settings(c: &Choices, variant: &Variant) -> Vec<(&'static str, String)> {
    let set = |field: usize| -> String {
        match field {
            OUTPUT => super::outputs::size(c.output_in_effect()).map_or_else(|| "3840 \u{d7} 2160".to_owned(), |(w, h)| format!("{w} \u{d7} {h}")),
            1 if c.fsr == 0 => t("launcher.value.off").to_owned(),
            1 => (if c.xess_sr && c.maker != super::choices::Maker::Amd { "XeSS" } else if c.uses_dlss() { "DLSS" } else { "FSR" }).to_owned(),
            2 => match c.fsr {
                0 => "\u{2013}".to_owned(),
                1 => t("menu.choice.quality").to_owned(),
                2 => t("menu.choice.balanced").to_owned(),
                3 => t("menu.choice.performance").to_owned(),
                5 => t("menu.choice.native").to_owned(),
                6 => t("menu.choice.ultra_performance").to_owned(),
                _ => t("menu.choice.ultra_quality").to_owned(),
            },
            // (Intel XeSS frame generation where it is the generator chosen, 2026-12-29.)
            FRAME_GENERATION if c.xess_fg_main() && c.fsr != 0 => format!("XeSS {}x", c.xess_fg_times()),
            FRAME_GENERATION if c.framegen && c.fsr != 0 => format!("{}x", c.framegen_times.clamp(2, 4)),
            FRAME_GENERATION => t("launcher.value.off").to_owned(),
            4 | LEARNING => t("launcher.bench.as_set").to_owned(),
            ENGINE => cmac::native::in_use(c).to_owned(),
            _ => (if c.series_s { "Series S" } else { "Series X" }).to_owned(),
        }
    };
    FIELDS
        .iter()
        .enumerate()
        .map(|(field, name)| {
            let picked = usize::from(variant[field]).checked_sub(1).and_then(|at| choices(field).get(at).map(|(shown, _)| (*shown).to_owned()));
            (*name, picked.unwrap_or_else(|| set(field)))
        })
        .collect()
}

/// Frame generation off for a scene flight, whatever is set: the scene tool counts every
/// frame that is shown, and would give the generated ones as the game's own.
const NO_GENERATION: &str = "CMAC_XESS_FG=0;CMAC_FRAME_GENERATION=off";

/// Test-only (2026-12-29, Mud-Vision testing): `MUD_BENCH_KEEP_FG=1` typed in Extra keeps the
/// frame generation chosen in a scene flight. The tool then counts every frame shown, the
/// generated ones too: such a result's `how` ends in [`SHOWN_SUFFIX`], it says so wherever it
/// is shown, and it is never compared with a flight of the game's own frames ([`Entry::like`]).
const KEEP_GENERATION: &str = "MUD_BENCH_KEEP_FG";
/// The end of a flight's `how` where every frame shown was counted ([`KEEP_GENERATION`]).
const SHOWN_SUFFIX: &str = " +shown";

/// Whether the choices `c` keep frame generation on in a scene flight ([`KEEP_GENERATION`]):
/// the last of the switch typed, `1`, `on`, `true` or `yes`.
fn keeps_generation(c: &Choices) -> bool {
    c.extra
        .split([';', '\n'])
        .filter_map(|p| p.split_once('='))
        .rfind(|(k, _)| k.trim().eq_ignore_ascii_case(KEEP_GENERATION))
        .is_some_and(|(_, v)| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// [`settings`] as they are measured by `how`.
pub(super) fn settings_of(c: &Choices, variant: &Variant, how: How) -> Vec<(&'static str, String)> {
    let mut all = settings(c, variant);
    if matches!(how, How::Track(_) | How::Long(..)) && !keeps_generation(c) {
        all[FRAME_GENERATION].1 = t("launcher.value.off").to_owned();
    }
    // (Where there is one engine only, nobody is told which.)
    all.retain(|(name, _)| *name != FIELDS[ENGINE] || cmac::native::offered(c));
    all
}

// ---- results -------------------------------------------------------------

/// The figures of one run; `run` 0 is the warm-up, which counts for nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Figures {
    pub(super) run: u32,
    /// The rate of the frames the game drew: the result.
    pub(super) fps: f64,
    /// The slowest hundredth's rate; 0 where it was not measured.
    pub(super) low: f64,
    pub(super) p95: f64,
    pub(super) p99: f64,
    /// The rate shown with frame generation; 0 where it was not measured.
    pub(super) shown: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Status {
    /// Begun, and never ended: the launcher was closed meanwhile.
    #[default]
    Broken,
    Complete,
    /// The player stopped it, or closed the game before it was over.
    Stopped,
    /// The scene tool says something disturbed it.
    Disturbed,
    Failed,
}

impl Status {
    const ALL: [(Status, &'static str); 5] = [
        (Status::Broken, "broken"),
        (Status::Complete, "complete"),
        (Status::Stopped, "stopped"),
        (Status::Disturbed, "disturbed"),
        (Status::Failed, "failed"),
    ];

    fn word(self) -> &'static str {
        Status::ALL.iter().find(|(s, _)| *s == self).map_or("broken", |(_, w)| w)
    }

    pub(super) fn text(self) -> &'static str {
        match self {
            Status::Broken | Status::Stopped => t("launcher.bench.status.stopped"),
            Status::Complete => t("launcher.bench.status.complete"),
            Status::Disturbed => t("launcher.bench.status.disturbed"),
            Status::Failed => t("launcher.bench.status.failed"),
        }
    }
}

/// A result: one set of settings, measured.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Entry {
    /// Its folder's name.
    pub(super) id: String,
    /// The series it is of, and its place in it (0: the settings as they were).
    pub(super) series: String,
    pub(super) variant: usize,
    /// When it began, as this PC's clock said.
    pub(super) when: String,
    /// `here <seconds>`, or the track.
    pub(super) how: String,
    /// Which file the track was (its SHA-256, as the tool says), if any.
    pub(super) track: String,
    pub(super) status: Status,
    pub(super) note: String,
    pub(super) version: String,
    pub(super) card: String,
    /// What the game says it ran with.
    pub(super) picture: String,
    pub(super) settings: Vec<(String, String)>,
    pub(super) runs: Vec<Figures>,
}

impl Entry {
    /// The mean of its runs, the warm-up left out.
    pub(super) fn mean(&self) -> Option<Figures> {
        let runs: Vec<&Figures> = self.runs.iter().filter(|f| f.run > 0).collect();
        let n = runs.len() as f64;
        let mean = |of: fn(&Figures) -> f64| runs.iter().map(|f| of(f)).sum::<f64>() / n;
        (!runs.is_empty()).then(|| Figures { run: runs.len() as u32, fps: mean(|f| f.fps), low: mean(|f| f.low), p95: mean(|f| f.p95), p99: mean(|f| f.p99), shown: mean(|f| f.shown) })
    }

    /// Whether it was measured to its end, and can stand in a comparison. (One
    /// that another program disturbed counts, and says so wherever it is shown:
    /// a browser or an editor left open does it, and until 2026-12-23 the whole
    /// flight was thrown away for it.)
    pub(super) fn whole(&self) -> bool {
        matches!(self.status, Status::Complete | Status::Disturbed) && self.mean().is_some()
    }

    /// Whether both were measured the same way.
    pub(super) fn like(&self, other: &Entry) -> bool {
        self.how == other.how && self.track == other.track
    }

    /// Whether its figures count every frame shown, generated ones too: a scene flight with
    /// frame generation kept ([`KEEP_GENERATION`]).
    pub(super) fn every_frame_shown(&self) -> bool {
        self.how.ends_with(SHOWN_SUFFIX)
    }

    /// Whether frames were generated in it.
    pub(super) fn generated(&self) -> bool {
        self.mean().is_some_and(|m| m.shown > m.fps * 1.02)
    }

    pub(super) fn how_text(&self) -> String {
        // (A flight that counted every frame shown says so beside its track.)
        if let Some(how) = self.how.strip_suffix(SHOWN_SUFFIX) {
            let plain = Entry { how: how.to_owned(), ..Entry::default() };
            return format!("{} \u{b7} {}", plain.how_text(), t("launcher.bench.shown"));
        }
        // ("Tune my PC"'s run, 2026-12-23: kept, never compared with a measuring one.)
        if let Some(track) = self.how.strip_prefix(TUNE_PREFIX) {
            return tf("launcher.bench.tune_run", &[&tool::track_name(track)]);
        }
        match self.how.strip_prefix("here ") {
            Some(seconds) => tf("launcher.bench.here_for", &[&seconds]),
            None => tool::track_name(&self.how),
        }
    }

    pub(super) fn name(&self) -> String {
        variant_name(self.variant)
    }

    fn said(&self) -> String {
        let one = |s: &str| s.replace(['\r', '\n'], " ");
        let mut text = format!(
            "series={}\nvariant={}\nwhen={}\nhow={}\ntrack={}\nstatus={}\nnote={}\nversion={}\ncard={}\npicture={}\n",
            self.series, self.variant, self.when, self.how, self.track, self.status.word(), one(&self.note), self.version, one(&self.card), one(&self.picture)
        );
        for (name, value) in &self.settings {
            text.push_str(&format!("set={name} {}\n", one(value)));
        }
        for f in &self.runs {
            text.push_str(&format!("run={} {:.3} {:.3} {:.3} {:.3} {:.3}\n", f.run, f.fps, f.low, f.p95, f.p99, f.shown));
        }
        text
    }

    fn read(id: &str, text: &str) -> Entry {
        let mut e = Entry { id: id.to_owned(), ..Entry::default() };
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let value = value.to_owned();
            match key {
                "series" => e.series = value,
                "variant" => e.variant = value.parse().unwrap_or(0),
                "when" => e.when = value,
                "how" => e.how = value,
                "track" => e.track = value,
                "status" => e.status = Status::ALL.iter().find(|(_, w)| *w == value).map_or(Status::Broken, |(s, _)| *s),
                "note" => e.note = value,
                "version" => e.version = value,
                "card" => e.card = value,
                "picture" => e.picture = value,
                "set" => e.settings.extend(value.split_once(' ').map(|(n, v)| (n.to_owned(), v.to_owned()))),
                "run" => e.runs.extend(figures_of(&value)),
                _ => {}
            }
        }
        e
    }
}

pub(super) fn variant_name(variant: usize) -> String {
    if variant == 0 { t("launcher.bench.current").to_owned() } else { tf("launcher.bench.variant", &[&variant]) }
}

/// `<run> <fps> <low> <p95> <p99> <shown>`, as the engine and [`Entry::said`]
/// write a run.
fn figures_of(text: &str) -> Option<Figures> {
    let mut parts = text.split_whitespace();
    let run = parts.next()?.parse().ok()?;
    let mut next = || parts.next()?.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0);
    Some(Figures { run, fps: next()?, low: next()?, p95: next()?, p99: next()?, shown: next()? })
}

/// Where the results are kept, one folder each.
pub(super) fn folder() -> Result<PathBuf> {
    Ok(super::home()?.join("benchmarks"))
}

/// The folder of the result `id`: only ever one of ours, by its name.
fn folder_of(id: &str) -> Result<PathBuf> {
    ensure!(id.starts_with("run-") && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')), "not a benchmark result: {id}");
    let dir = folder()?.join(id);
    ensure!(dir.join(ENTRY).is_file(), "the result is not there any more: {}", dir.display());
    Ok(dir)
}

const ENTRY: &str = "result.txt";
const MEASURED: &str = "measured.txt";

static HISTORY: Mutex<Option<Vec<Entry>>> = Mutex::new(None);

fn history_now() -> MutexGuard<'static, Option<Vec<Entry>>> {
    HISTORY.lock().unwrap_or_else(|e| e.into_inner())
}

/// The results, the newest first, as last looked at.
pub(super) fn history() -> Vec<Entry> {
    history_now().clone().unwrap_or_default()
}

fn read_all(root: &Path) -> Vec<Entry> {
    let mut all: Vec<Entry> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().into_string().ok().filter(|n| n.starts_with("run-"))?;
            let text = std::fs::read_to_string(e.path().join(ENTRY)).ok()?;
            Some(Entry::read(&id, &text))
        })
        .collect();
    all.sort_by(|a, b| b.id.cmp(&a.id));
    all
}

/// Reads the results again, on a thread of its own; the window paints after.
pub(super) fn look(window: HWND) {
    let target = window as usize;
    std::thread::spawn(move || {
        tool::look();
        tune::look();
        let all = folder().map(|f| read_all(&f)).unwrap_or_default();
        *history_now() = Some(all);
        refresh(target);
    });
}

fn refresh(window: usize) {
    if window == 0 {
        return;
    }
    // SAFETY: a message to our window (gone: not delivered).
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(window as HWND, super::window::REFRESH, 0, 0) };
}

/// Takes the result `id` away, with its folder.
pub(super) fn delete(id: &str) -> Result<()> {
    let dir = folder_of(id)?;
    std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))?;
    if let Some(all) = history_now().as_mut() {
        all.retain(|e| e.id != id);
    }
    Ok(())
}

pub(super) fn place_of(id: &str) -> Option<PathBuf> {
    folder_of(id).ok()
}

// ---- a series ------------------------------------------------------------

/// What a series does now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Starting,
    /// The game is up and waits for `]`.
    Ready,
    Shaders,
    /// A run, 0 the warm-up.
    Run(u32),
    Closing,
    /// The scene tool flies.
    Flying(u32),
    /// It flies to tune the shaders ([`tune`]): the flight's number.
    Tuning(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Now {
    pub(super) variant: usize,
    pub(super) of: usize,
    pub(super) repeats: u32,
    pub(super) step: Step,
}

static RUNNING: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static NOW: Mutex<Option<Now>> = Mutex::new(None);
/// Why the last series did not go through.
static SAID: Mutex<Option<String>> = Mutex::new(None);

pub(super) fn running() -> Option<Now> {
    if !RUNNING.load(Ordering::Acquire) {
        return None;
    }
    *NOW.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn said() -> Option<String> {
    SAID.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub(super) fn stopping() -> bool {
    STOP.load(Ordering::Acquire)
}

fn now(window: usize, to: Now) {
    let mut held = NOW.lock().unwrap_or_else(|e| e.into_inner());
    if *held != Some(to) {
        *held = Some(to);
        drop(held);
        refresh(window);
    }
}

/// Stops the series: the game that runs for it is asked to close (or its
/// start called off), and no other is started.
pub(super) fn stop() {
    if RUNNING.load(Ordering::Acquire) {
        STOP.store(true, Ordering::Release);
    }
}

/// Starts the series `plan` with the choices `c`. False where one runs, or
/// the game or another job does.
pub(super) fn start(window: HWND, c: Choices, plan: Plan) -> bool {
    let first = Now { variant: 0, of: plan.variants.len() + 1, repeats: plan.repeats, step: Step::Starting };
    run(window, first, move |target| series(target, &c, &plan))
}

/// Tunes the shaders for this PC's card over the track `track` ([`tune`], 2026-12-24); `over` is
/// told how it ended. False as [`start`].
pub(super) fn start_tuning(window: HWND, c: Choices, track: usize, over: fn(usize, tune::Outcome)) -> bool {
    let at = |flight| Now { variant: 0, of: 1, repeats: 1, step: Step::Tuning(flight) };
    run(window, at(1), move |target| {
        let own = super::home()?.join("cmac");
        match tune::tune(&c, track, &own, target, &|flight| now(target, at(flight))) {
            Ok(outcome) => over(target, outcome),
            Err(_) if stopping() => {}
            Err(e) => return Err(e),
        }
        Ok(())
    })
}

/// Has `job` run on a thread of its own as the one thing this page does.
fn run(window: HWND, first: Now, job: impl FnOnce(usize) -> Result<()> + Send + 'static) -> bool {
    if BUSY.load(Ordering::Acquire) || RUNNING.swap(true, Ordering::AcqRel) {
        return false;
    }
    STOP.store(false, Ordering::Release);
    *SAID.lock().unwrap_or_else(|e| e.into_inner()) = None;
    now(window as usize, first);
    let target = window as usize;
    std::thread::spawn(move || {
        if let Err(e) = job(target) {
            tracing::warn!("benchmark: {e:#}");
            *SAID.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("{e:#}"));
        }
        RUNNING.store(false, Ordering::Release);
        *NOW.lock().unwrap_or_else(|e| e.into_inner()) = None;
        look(target as HWND);
    });
    true
}

/// The series `plan` from the command line (`mudskipper benchmark`,
/// 2026-12-23): the page's own, on this thread and without a window; what it
/// made is kept and shown there like any other.
pub(super) fn run_here(c: &Choices, plan: &Plan) -> Result<Vec<Entry>> {
    let root = folder()?;
    let before: Vec<String> = read_all(&root).into_iter().map(|e| e.id).collect();
    let went = series(0, c, plan);
    let mut made: Vec<Entry> = read_all(&root).into_iter().filter(|e| !before.contains(&e.id)).collect();
    made.sort_by_key(|e| e.variant);
    if let Err(e) = went {
        println!("not finished: {e:#}");
    }
    Ok(made)
}

fn series(window: usize, c: &Choices, plan: &Plan) -> Result<()> {
    let root = folder()?;
    std::fs::create_dir_all(&root).with_context(|| format!("making {}", root.display()))?;
    let stamp = super::local_stamp(std::time::SystemTime::now());
    let card = crate::launcher::pc::pc().card.as_ref().map(|(_, name, _)| name.clone()).unwrap_or_default();
    let all: Vec<Variant> = std::iter::once(Variant::default()).chain(plan.variants.iter().copied()).collect();
    let of = all.len();
    for (n, variant) in all.iter().enumerate() {
        if stopping() {
            break;
        }
        now(window, Now { variant: n, of, repeats: plan.repeats, step: Step::Starting });
        let id = format!("run-{stamp}-{n}");
        let dir = root.join(&id);
        std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
        let mut entry = Entry {
            id,
            series: stamp.clone(),
            variant: n,
            when: words(&super::local_stamp(std::time::SystemTime::now())),
            how: how_name(plan, tuning(c)) + if !matches!(plan.how, How::Here) && keeps_generation(c) { SHOWN_SUFFIX } else { "" },
            version: env!("CARGO_PKG_VERSION").to_owned(),
            card: card.clone(),
            settings: settings_of(c, variant, plan.how).into_iter().map(|(name, value)| (name.to_owned(), value)).collect(),
            ..Entry::default()
        };
        write(&dir, &entry)?;
        let mut choices = applied(c, variant, plan.uncapped);
        if matches!(plan.how, How::Track(_) | How::Long(..)) && !keeps_generation(c) {
            choices.extra = with_switches(&choices.extra, NO_GENERATION);
        }
        let say = |step| now(window, Now { variant: n, of, repeats: plan.repeats, step });
        let went = match plan.how {
            How::Here => here(window, choices, plan, &dir, &mut entry, &say),
            How::Track(at) | How::Long(at, _) => tool::fly(window, &choices, at, plan, &dir, &mut entry, &say),
        };
        if let Err(e) = &went {
            entry.status = Status::Failed;
            entry.note = format!("{e:#}");
        } else if stopping() && !entry.whole() {
            entry.status = Status::Stopped;
        }
        write(&dir, &entry)?;
        look(window as HWND);
        went?;
        if !entry.whole() {
            if !stopping() {
                bail!("{}", if entry.note.is_empty() { t("launcher.bench.ended_early").to_owned() } else { entry.note });
            }
            break;
        }
    }
    Ok(())
}

/// A "Tune my PC" series' `how` before its track (2026-12-23): the tuner swaps shaders during
/// it, so its figures are honest but stand apart ([`Entry::like`] never matches a measuring run).
const TUNE_PREFIX: &str = "tune ";

/// Whether the choices `c` start the engine's tuning session (`CMAC_TUNE=session`, "Tune my PC").
fn tuning(c: &Choices) -> bool {
    c.extra.split([';', '\n']).filter_map(|p| p.split_once('=')).any(|(k, v)| k.trim().eq_ignore_ascii_case("CMAC_TUNE") && v.trim().eq_ignore_ascii_case("session"))
}

/// `2026-12-22_22-05-10` as it is read: `2026-12-22 22:05`.
fn words(stamp: &str) -> String {
    match stamp.split_once('_') {
        Some((day, time)) => format!("{day} {}", time.get(..5).unwrap_or(time).replace('-', ":")),
        None => stamp.to_owned(),
    }
}

fn write(dir: &Path, entry: &Entry) -> Result<()> {
    let to = dir.join(ENTRY);
    std::fs::write(&to, entry.said()).with_context(|| format!("writing {}", to.display()))
}

/// Waits while `on` says so; false where the series is stopped first.
fn wait_while(on: impl Fn() -> bool, most: Duration) -> bool {
    let until = Instant::now() + most;
    while on() {
        if stopping() || Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    true
}

/// The timed test at the player's place: the game is started as Play starts
/// it, without mods, and measures itself; its file is read until it is over,
/// and the game is then asked to close.
fn here(window: usize, mut c: Choices, plan: &Plan, dir: &Path, entry: &mut Entry, say: &dyn Fn(Step)) -> Result<()> {
    let out = dir.join(MEASURED);
    let warm = if plan.warm { WARM_S } else { 0 };
    c.extra = with_switches(&c.extra, &format!("CMAC_NO_MODS=1;CMAC_BENCH={warm},{},{}", plan.repeats, plan.seconds));
    c.extra = with_typed(&c.extra, "CMAC_BENCH_OUT", Some(&out.to_string_lossy()));
    // (The run before may still be closing, and the window has its end to show.)
    if !wait_while(|| BUSY.load(Ordering::Acquire), Duration::from_secs(60)) {
        ensure!(stopping(), "the game before has not closed");
        return Ok(());
    }
    if entry.variant > 0 {
        std::thread::sleep(Duration::from_secs(2));
    }
    super::start(window as HWND, vec![Job::Play], c);
    let (mut asked, mut over) = (false, None::<Instant>);
    while BUSY.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(250));
        let (step, done) = read_measured(&out, entry);
        if done {
            over.get_or_insert_with(Instant::now);
        } else {
            over = None;
        }
        say(if asked { Step::Closing } else { step.unwrap_or(Step::Starting) });
        if !asked && (stopping() || over.is_some_and(|at| at.elapsed() >= CLOSE_AFTER)) {
            asked = super::stop::request();
            if !asked && stopping() {
                // (Not up yet: its preparing is called off, as Cancel does.)
                super::cancel();
                asked = true;
            }
        }
    }
    let (_, done) = read_measured(&out, entry);
    entry.status = if done && entry.mean().is_some() { Status::Complete } else { Status::Stopped };
    Ok(())
}

/// What the engine's file says: what it does now, and whether it is over; the
/// runs and the picture go to `entry`.
fn read_measured(out: &Path, entry: &mut Entry) -> (Option<Step>, bool) {
    let Ok(text) = std::fs::read_to_string(out) else { return (None, false) };
    let value = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).unwrap_or("").trim();
    entry.runs = text.lines().filter_map(|l| figures_of(l.strip_prefix("run=")?)).collect();
    let picture: Vec<&str> = ["size", "upscaler", "generation"].into_iter().map(value).filter(|v| !v.is_empty()).collect();
    entry.picture = picture.join(" \u{b7} ");
    let state = value("state");
    let step = match state {
        "ready" | "stopped" => Some(Step::Ready),
        "waiting" => Some(Step::Shaders),
        "done" => Some(Step::Closing),
        _ => state.strip_prefix("run ").and_then(|n| n.parse().ok()).map(Step::Run),
    };
    (step, state == "done")
}

/// The comparison as text, for the clipboard.
pub(super) fn as_text(all: &[Entry]) -> String {
    let mut text = format!("Mudskipper {}\n", t("launcher.bench.report"));
    for e in all {
        let Some(m) = e.mean() else { continue };
        text.push_str(&format!("\n{}: {}, {}, Mudskipper {}\n", e.name(), e.when, e.how_text(), e.version));
        if e.status == Status::Disturbed {
            text.push_str(&format!("  {}: {}\n", e.status.text(), e.note));
        }
        // (A flight with frame generation kept counted every frame shown: not the game's own.)
        let counted = if e.every_frame_shown() { t("launcher.bench.shown") } else { t("launcher.bench.drawn") };
        text.push_str(&format!("  {counted}: {:.1} FPS\n", m.fps));
        if m.low > 0.0 {
            text.push_str(&format!("  {}: {:.1} FPS\n", t("launcher.bench.low"), m.low));
        }
        text.push_str(&format!("  p95: {:.2} ms, p99: {:.2} ms\n", m.p95, m.p99));
        if e.generated() {
            text.push_str(&format!("  {}: {:.1} FPS\n", t("launcher.bench.shown"), m.shown));
        }
        for (name, value) in &e.settings {
            text.push_str(&format!("  {}: {value}\n", label(name)));
        }
        if !e.card.is_empty() {
            text.push_str(&format!("  {}\n", e.card));
        }
    }
    text.push_str(&format!("\n{}\n", t("launcher.bench.shown_note")));
    text
}

/// The name of a setting kept in a result.
pub(super) fn label(name: &str) -> &'static str {
    FIELDS.iter().find(|f| **f == name).map_or("", |f| t(f))
}

#[cfg(test)]
pub(super) fn sample() -> Vec<Entry> {
    let c = Choices::default();
    // (As the file keeps them: three places.)
    let kept = |v: f64| (v * 1000.0).round() / 1000.0;
    let entry = |n: usize, fps: f64, shown: f64| Entry {
        id: format!("run-2026-12-22_22-00-00-{n}"),
        series: "2026-12-22_22-00-00".into(),
        variant: n,
        when: words("2026-12-22_22-00-00"),
        how: "here 60".into(),
        status: Status::Complete,
        version: "2.1.3".into(),
        card: "NVIDIA GeForce RTX 5070 Ti".into(),
        picture: "2560x1440 \u{b7} DLSS \u{b7} DLSS 2x".into(),
        settings: settings(&c, &[0, n as u8, 0, 0, 0, 0, 0, 0]).into_iter().map(|(a, b)| (a.to_owned(), b)).collect(),
        runs: (0..4).map(|run| Figures { run, fps: fps + f64::from(run), low: kept(fps * 0.7), p95: kept(1200.0 / fps), p99: kept(1500.0 / fps), shown }).collect(),
        ..Entry::default()
    };
    vec![entry(1, 104.0, 104.0), entry(0, 88.0, 171.0), Entry { status: Status::Stopped, runs: Vec::new(), ..entry(2, 1.0, 1.0) }]
}

#[cfg(test)]
mod tests {
    use super::super::choices::Maker;
    use super::*;

    #[test]
    fn a_result_is_read_as_it_was_written() {
        for e in sample() {
            assert_eq!(Entry::read(&e.id, &e.said()), e);
        }
        // Nothing in a note makes a line of its own.
        let e = Entry { id: "run-1".into(), note: "a\nstatus=complete".into(), ..Entry::default() };
        assert_eq!(Entry::read("run-1", &e.said()).status, Status::Broken);
    }

    #[test]
    fn the_warm_up_counts_for_nothing_and_generated_frames_are_not_the_result() {
        let e = &sample()[1];
        let m = e.mean().unwrap();
        assert_eq!((m.run, m.fps), (3, 90.0));
        assert!(e.generated() && m.shown == 171.0);
        assert!(!sample()[0].generated());
        assert!(!sample()[2].whole());
        // One another program disturbed counts, and its text says so.
        let disturbed = Entry { status: Status::Disturbed, note: "editor64".into(), ..e.clone() };
        assert!(disturbed.whole() && as_text(&[disturbed]).contains("editor64"));
        assert!(!Entry { status: Status::Disturbed, runs: Vec::new(), ..e.clone() }.whole());
    }

    #[test]
    fn a_variant_changes_only_what_it_names_and_for_its_start_alone() {
        let c = Choices { extra: "CMAC_REFLEX=on; CMAC_RESOLUTION=1280x720".into(), ..Choices::default() };
        let same = applied(&c, &Variant::default(), false);
        assert_eq!((same.extra, same.series_s), (with_switches(&c.extra, "CMAC_VARIED_WEATHER=off"), c.series_s));
        let changed = applied(&c, &[2, 0, 3, 1, 0, 2, 0, 0], true);
        for part in ["CMAC_REFLEX=on", "CMAC_RESOLUTION=2560x1440", "CMAC_UPSCALER_SCALE=quality", "CMAC_FRAME_GENERATION=off", "CMAC_XESS_FG=0", "CMAC_FRAME_RATE=uncapped"] {
            assert_eq!(changed.extra.matches(part).count(), 1, "{part} in {}", changed.extra);
        }
        assert!(!changed.extra.contains("1280x720") && changed.series_s);
    }

    #[test]
    fn a_flight_counts_no_generated_frames() {
        let c = Choices { framegen: true, ..Choices::default() };
        let how = |how| settings_of(&c, &[0, 0, 0, 3, 0, 0, 0, 0], how)[FRAME_GENERATION].1.clone();
        assert_eq!((how(How::Here).as_str(), how(How::Track(0)).as_str()), ("3x", t("launcher.value.off")));
        assert_eq!(how(How::Long(0, 40)), t("launcher.value.off"));
        let extra = with_switches(&applied(&c, &[0, 0, 0, 3, 0, 0, 0, 0], true).extra, NO_GENERATION);
        assert!(extra.contains("CMAC_FRAME_GENERATION=off") && !extra.contains("3x"), "{extra}");
    }

    /// 2026-12-29 (test-only): `MUD_BENCH_KEEP_FG=1` keeps frame generation in a flight, and its
    /// result says it counted every frame shown; without it nothing changes.
    #[test]
    fn a_flight_keeps_frame_generation_only_when_asked_and_says_what_it_counted() {
        let variant = [0, 0, 0, 3, 0, 0, 0, 0];
        let fg = |extra: &str| {
            let c = Choices { framegen: true, extra: extra.into(), ..Choices::default() };
            (keeps_generation(&c), settings_of(&c, &variant, How::Track(0))[FRAME_GENERATION].1.clone())
        };
        assert_eq!(fg(""), (false, t("launcher.value.off").to_owned()));
        assert_eq!(fg("MUD_BENCH_KEEP_FG=0"), (false, t("launcher.value.off").to_owned()));
        assert_eq!(fg("CMAC_REFLEX=on; mud_bench_keep_fg = 1"), (true, "3x".to_owned()));
        assert_eq!(fg("MUD_BENCH_KEEP_FG=1; MUD_BENCH_KEEP_FG=off"), (false, t("launcher.value.off").to_owned()));
        // Off by default: the timed test is untouched either way.
        let here = Choices { framegen: true, extra: "MUD_BENCH_KEEP_FG=1".into(), ..Choices::default() };
        assert_eq!(settings_of(&here, &variant, How::Here), settings_of(&Choices { extra: String::new(), ..here.clone() }, &variant, How::Here));

        // Its result counts every frame shown, says so, and is never compared with a plain one.
        let plain = Entry { how: tool::TRACKS[0].into(), runs: vec![Figures { run: 1, fps: 60.0, ..Figures::default() }], status: Status::Complete, ..Entry::default() };
        let kept = Entry { how: format!("{}{SHOWN_SUFFIX}", tool::TRACKS[0]), ..plain.clone() };
        assert!(kept.every_frame_shown() && !plain.every_frame_shown() && !kept.like(&plain));
        assert_eq!(kept.how_text(), format!("{} \u{b7} {}", plain.how_text(), t("launcher.bench.shown")));
        assert_eq!(Entry::read(&kept.id, &kept.said()), kept);
        let (kept_text, plain_text) = (as_text(&[kept]), as_text(&[plain]));
        assert!(kept_text.contains(&format!("{}: 60.0 FPS", t("launcher.bench.shown"))) && !kept_text.contains(&format!("{}: 60.0", t("launcher.bench.drawn"))), "{kept_text}");
        assert!(plain_text.contains(&format!("{}: 60.0 FPS", t("launcher.bench.drawn"))), "{plain_text}");
    }

    /// 2026-12-27: a variant names the engine; where only one can play, no result speaks of it.
    #[test]
    fn a_variant_may_play_with_the_other_engine() {
        let nvidia = Choices { maker: Maker::NvidiaRtx, native_engine: false, ..Choices::default() };
        let mut other = Variant::default();
        other[ENGINE] = 2;
        assert!(!cmac::native::chosen(&nvidia) && cmac::native::chosen(&applied(&nvidia, &other, false)));
        let engine = |c: &Choices, variant: &Variant| settings_of(c, variant, How::Track(0)).into_iter().find(|(name, _)| *name == FIELDS[ENGINE]).map(|(_, value)| value);
        assert_eq!((engine(&nvidia, &Variant::default()).as_deref(), engine(&nvidia, &other).as_deref()), (Some("CMAC"), Some(cmac::native::NAME)));
        let native = Choices { native_engine: true, ..nvidia };
        other[ENGINE] = 1;
        assert!(cmac::native::chosen(&applied(&native, &Variant::default(), false)) && !cmac::native::chosen(&applied(&native, &other, false)));
        // (Both learn.)
        let mut learns = Variant::default();
        learns[LEARNING] = 2;
        assert_eq!(settings(&native, &learns)[LEARNING].1, t("launcher.value.on"));
        let amd = Choices { maker: Maker::Amd, native_engine: true, ..Choices::default() };
        assert!(engine(&amd, &Variant::default()).is_none() && !cmac::native::chosen(&amd));
    }

    /// 2026-12-23, the learning plan's A5: the Learning field's off and on runs, the profile still
    /// field 5, and a "Tune my PC" run kept apart from measuring ones.
    #[test]
    fn the_learning_field_and_a_tuning_run() {
        assert_eq!((FIELDS[PROFILE], FIELDS[LEARNING]), ("launcher.bench.profile", "launcher.bench.field.learning"));
        let c = Choices::default();
        let mut on = Variant::default();
        on[LEARNING] = 2;
        let extra = applied(&c, &on, false).extra;
        for part in ["CMAC_ADAPTIVE=1", "CMAC_NVIDIA_NEW_WORK=1", "CMAC_LIBRARY=1", "CMAC_TUNE=saved", "CMAC_CONST_LEARN=1", "CMAC_LDS_AUTO_TRIM=1"] {
            assert_eq!(extra.matches(part).count(), 1, "{part} in {extra}");
        }
        on[LEARNING] = 1;
        let off = applied(&c, &on, false);
        assert!(off.extra.contains("CMAC_ADAPTIVE=0") && off.extra.contains("CMAC_TUNE=0") && !off.series_s, "{}", off.extra);
        assert_eq!(settings(&c, &on)[LEARNING].1, t("launcher.value.off"));
        assert_eq!(settings(&c, &Variant::default())[PROFILE].1, "Series X");
        let tune = Choices { extra: with_switches("", "CMAC_TUNE=session"), ..Choices::default() };
        assert!(tuning(&tune) && !tuning(&c));
        let measured = Entry { how: tool::TRACKS[0].to_owned(), ..Entry::default() };
        let tuned = Entry { how: format!("{TUNE_PREFIX}{}", tool::TRACKS[0]), ..Entry::default() };
        assert!(!tuned.like(&measured) && tuned.like(&tuned.clone()));
        assert!(tuned.how_text().contains(&tool::track_name(tool::TRACKS[0])));
        // (Nor is a long flight, 2026-12-29, compared with one over the track once.)
        let long = Entry { how: tool::long_name(0, 40), ..Entry::default() };
        assert!(!long.like(&measured));
        assert_eq!(long.how_text(), "Virage Reference 40 Min");
    }

    /// 2026-12-30: a flight with mods says so in its file and its row, and is compared only with
    /// one that had as many.
    #[test]
    fn a_flight_with_mods_is_marked_and_stands_apart() {
        let entry = |how, mods| {
            let plan = Plan { how, repeats: 1, seconds: 60, warm: false, uncapped: true, variants: Vec::new(), mods };
            Entry { how: how_name(&plan, false), track: "ab".into(), runs: vec![Figures { run: 1, fps: 50.0, ..Figures::default() }], ..Entry::default() }
        };
        let (plain, three) = (entry(How::Track(7), None), entry(How::Track(7), Some(3)));
        assert_eq!((plain.how.as_str(), entry(How::Here, None).how.as_str(), entry(How::Long(0, 40), None).how.as_str()), ("jason-house", "here 60", "virage-reference-40-min"));
        assert!(three.said().contains("how=jason-house-with-3-mods\n") && Entry::read("", &three.said()).how == three.how);
        assert!(three.how_text() == "Jason House With 3 Mods" && as_text(std::slice::from_ref(&three)).contains("With 3 Mods"));
        assert!(!three.like(&plain) && !plain.like(&three) && !three.like(&entry(How::Track(7), Some(4))) && three.like(&three.clone()));
        assert_eq!(entry(How::Long(0, 40), Some(3)).how, "virage-reference-40-min-with-3-mods");
    }

    #[test]
    fn only_our_own_folders_are_ever_named() {
        for bad in ["", "run-..\\x", "run-a/b", "..", "logs", "run-1:2"] {
            assert!(folder_of(bad).is_err(), "{bad}");
        }
    }
}
