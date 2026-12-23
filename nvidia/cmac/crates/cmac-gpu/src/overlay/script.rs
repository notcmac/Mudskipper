//! `]`: the timed test, from Mudskipper's (`mudskipper-gpu`
//! `overlay/script.rs`, GPL-3.0-or-later), with steps of this engine's own
//! ([`steps`]: the layer's live settings, one or another changed for a
//! stretch between stretches of the settings as they were). On with
//! `CMAC_TIMED_TEST=1` (off by default; off, `]` is the title's).
//!
//! One press waits for the shaders being made to settle (none queued for
//! [`QUIET_S`], at most [`WAIT_AT_MOST_S`]), starts a recording
//! (`super::record`) if none runs, then goes through [`steps`]: each puts
//! back the settings as they were at its start and makes its own changes,
//! marks the recording with its name (a MARK line; the summary's parts are
//! named by them) and holds for its time. At the end every setting a step
//! changed is put back as it was, and the recording the test started stops.
//! `]` again stops it early, as does F2 stopping the recording: the
//! settings are put back all the same. The corner says the step and the
//! time left.
//!
//! The settings are changed where the settings menu changes them (the
//! layer's own asks), not in the menu's file: what the menu shows and saves
//! is not touched, and each is back as it was when the test ends.
//!
//! Everything moves on [`tick`], four times a second from the host's
//! present while the test is asked for or runs; the key only asks
//! ([`press`]). Idle, a present reads one atomic here.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// None of the shaders queued for this long (s) before the recording
/// starts; or, whatever is queued, this long (s) after the press.
const QUIET_S: f32 = 5.0;
const WAIT_AT_MOST_S: f32 = 90.0;
/// How often the test moves on.
const EVERY: Duration = Duration::from_millis(250);

/// A live setting of the layer's that a step may change: its name in the
/// recording, and how it is read and asked for, as a number.
pub(crate) struct Setting {
    name: &'static str,
    get: fn() -> f32,
    set: fn(f32),
}

fn sharpening() -> f32 {
    crate::sharpen::strength()
}

fn set_sharpening(v: f32) {
    crate::sharpen::ask(f64::from(v));
}

fn reflex() -> f32 {
    f32::from(crate::reflex::asked() as u8)
}

fn set_reflex(v: f32) {
    use crate::reflex::Mode;
    crate::reflex::set(match v.round() as i32 {
        0 => Mode::Off,
        2 => Mode::Boost,
        _ => Mode::On,
    });
}

fn generated() -> f32 {
    crate::dlssfg::asked_count() as f32
}

fn set_generated(v: f32) {
    crate::dlssfg::ask(v.max(0.0).round() as u32);
}

/// Sharpening's strength, 0 (off) to 1 (`crate::sharpen`; the settings
/// menu's Sharpening).
static SHARPENING: Setting = Setting { name: "Sharpening", get: sharpening, set: set_sharpening };
/// Reflex: 0 off, 1 on, 2 on and boost (`crate::reflex`; the menu's Reflex).
static REFLEX: Setting = Setting { name: "Reflex", get: reflex, set: set_reflex };
/// Frames generated to each of the title's, 0 (off) to 3 (`crate::dlssfg`;
/// the menu's Frame generation).
static GENERATED: Setting = Setting { name: "Frames generated", get: generated, set: set_generated };

/// A change a step makes: the setting to this value.
#[derive(Clone, Copy)]
struct Change(&'static Setting, f32);

/// A step: how long it holds (s), and what it changes from the settings as
/// at the test's start (nothing: those settings).
struct Step {
    seconds: f32,
    changes: Vec<Change>,
}

/// The test: 20 s with the settings as at the start, then each of the
/// layer's settings that costs the card or the frame's pacing taken off for
/// 20 s, each followed by 20 s as at the start (2:20 in all). The summary's
/// parts set the stretch with one off against those around it.
///
/// The one place the steps are made: change them here.
fn steps() -> Vec<Step> {
    let as_at_start = || Step { seconds: 20.0, changes: Vec::new() };
    let off = |setting: &'static Setting| Step { seconds: 20.0, changes: vec![Change(setting, 0.0)] };
    vec![as_at_start(), off(&SHARPENING), as_at_start(), off(&REFLEX), as_at_start(), off(&GENERATED), as_at_start()]
}

/// A setting as it was at the test's start.
#[derive(Clone, Copy)]
struct Saved(&'static Setting, f32);

impl Saved {
    fn put_back(self) {
        (self.0.set)(self.1);
    }
}

impl Change {
    /// Made, from the settings as at the test's start (`saved`); what it
    /// did, as "name was -> is".
    fn make(self, saved: &[Saved]) -> String {
        let Change(setting, to) = self;
        let was = saved.iter().find(|s| std::ptr::eq(s.0, setting)).map_or_else(|| (setting.get)(), |s| s.1);
        (setting.set)(to);
        format!("{} {} -> {}", setting.name, number(was), number(to))
    }
}

/// A setting's value as the recording writes it: `0.5`, `2`.
fn number(v: f32) -> String {
    let text = format!("{v:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Every setting the steps change, as it is now: each once.
fn saved(steps: &[Step]) -> Vec<Saved> {
    let mut saved: Vec<Saved> = Vec::new();
    for &Change(setting, _) in steps.iter().flat_map(|s| &s.changes) {
        if !saved.iter().any(|s| std::ptr::eq(s.0, setting)) {
            saved.push(Saved(setting, (setting.get)()));
        }
    }
    saved
}

/// Which of the steps lasting `seconds` the time `elapsed` (s) since the
/// first began falls in; `None`: past the last.
fn step_at(seconds: impl IntoIterator<Item = f32>, elapsed: f32) -> Option<usize> {
    let mut end = 0.0;
    for (i, s) in seconds.into_iter().enumerate() {
        end += s;
        if elapsed < end {
            return Some(i);
        }
    }
    None
}

/// Whether the wait for the shaders is over: none queued for [`QUIET_S`]
/// (`quiet_for`: how long none were, s), or [`WAIT_AT_MOST_S`] since the
/// press (`waited`, s).
pub(super) fn settled(quiet_for: Option<f32>, waited: f32) -> bool {
    quiet_for.is_some_and(|q| q >= QUIET_S) || waited >= WAIT_AT_MOST_S
}

/// The test going.
struct Run {
    began: Instant,
    steps: Vec<Step>,
    /// The step going (`usize::MAX`: none yet), and what it changed.
    at: usize,
    name: String,
    saved: Vec<Saved>,
    /// Whether the test started the recording (and stops it).
    ours: bool,
}

impl Run {
    fn seconds(&self) -> f32 {
        self.steps.iter().map(|s| s.seconds).sum()
    }

    /// Step `at` begins: the settings as at the start, then its changes,
    /// and the recording marked with them.
    fn go(&mut self, at: usize) {
        self.at = at;
        for s in &self.saved {
            s.put_back();
        }
        let step = &self.steps[at];
        let made: Vec<String> = step.changes.iter().map(|c| c.make(&self.saved)).collect();
        self.name = if made.is_empty() { "settings as at the start".to_owned() } else { made.join(", ") };
        let said = format!("step {}/{} of the timed test (]), {} s: {}", at + 1, self.steps.len(), step.seconds, self.name);
        super::record::mark_as(&self.name, &said);
        tracing::info!("timed test: {said}");
    }

    /// The test ends (`why`): the settings put back, the recording it
    /// started stopped.
    fn end(self, why: &str) {
        for s in &self.saved {
            s.put_back();
        }
        super::record::note(&format!("AUTO the timed test {why}; the settings it changed are back as they were"));
        if self.ours {
            super::record::stop();
        }
        tracing::info!("timed test {why}");
    }
}

enum Phase {
    Idle,
    /// Waiting for the shaders: the press, since when none were queued
    /// (none: some are), how many are.
    Waiting { asked: Instant, quiet: Option<Instant>, queued: u64 },
    Running(Run),
}

static PHASE: Mutex<Phase> = Mutex::new(Phase::Idle);
static PRESSED: AtomicBool = AtomicBool::new(false);
/// Pressed, waiting or running: [`tick`] is called.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static TICKED: Mutex<Option<Instant>> = Mutex::new(None);
/// The corner's line, made at each [`tick`] (the corner is made anew from
/// inside one: the recording's start and stop).
static CORNER: Mutex<Option<String>> = Mutex::new(None);

fn phase() -> std::sync::MutexGuard<'static, Phase> {
    PHASE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether `]` is the timed test's (`CMAC_TIMED_TEST`, off).
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    // (Or the Benchmark page's, 2026-12-22.)
    super::bench::on() || *ON.get_or_init(|| std::env::var("CMAC_TIMED_TEST").is_ok_and(|v| !matches!(v.trim(), "" | "0" | "off")))
}

/// `]`: starts the timed test, or stops the one going (at the next
/// [`tick`]). Nothing with the switch off.
pub fn press() {
    if !enabled() {
        return;
    }
    if super::bench::on() {
        return super::bench::press();
    }
    PRESSED.store(true, Relaxed);
    if !ACTIVE.swap(true, Relaxed) {
        *CORNER.lock().unwrap_or_else(|e| e.into_inner()) = Some("AUTO starting".to_owned());
    }
    super::specs::refresh();
}

/// Whether the test is asked for or runs.
#[inline]
pub(crate) fn active() -> bool {
    ACTIVE.load(Relaxed)
}

/// The test begins: the settings it changes as they are, the recording
/// started if none runs, the first step.
fn begin(now: Instant) -> Phase {
    let steps = steps();
    let saved = saved(&steps);
    let ours = !super::record::recording();
    if ours {
        super::record::start();
    }
    if !super::record::recording() {
        tracing::warn!("timed test: the recording could not start");
        return Phase::Idle;
    }
    let mut run = Run { began: now, steps, at: usize::MAX, name: String::new(), saved, ours };
    super::record::note(&format!(
        "AUTO the timed test (]) begins: {} steps over {}, each made from the settings as they are now, which are put back at the end",
        run.steps.len(),
        clock(run.seconds())
    ));
    run.go(0);
    Phase::Running(run)
}

/// At a present while [`active`]: four times a second, the press acted on,
/// the wait and the steps moved on.
pub(crate) fn tick() {
    let now = Instant::now();
    {
        let mut ticked = TICKED.lock().unwrap_or_else(|e| e.into_inner());
        if ticked.is_some_and(|t| now.duration_since(t) < EVERY) {
            return;
        }
        *ticked = Some(now);
    }
    let pressed = PRESSED.swap(false, Relaxed);
    let queued = crate::pipeline::host_counts()[3];
    let mut phase = phase();
    *phase = match std::mem::replace(&mut *phase, Phase::Idle) {
        Phase::Idle if pressed => {
            tracing::info!("timed test: waiting for the shaders being made to settle (])");
            Phase::Waiting { asked: now, quiet: None, queued }
        }
        Phase::Idle => Phase::Idle,
        Phase::Waiting { .. } if pressed => {
            tracing::info!("timed test: not started (])");
            Phase::Idle
        }
        Phase::Waiting { asked, quiet, .. } => {
            let quiet = if queued > 0 { None } else { quiet.or(Some(now)) };
            if settled(quiet.map(|q| (now - q).as_secs_f32()), (now - asked).as_secs_f32()) {
                begin(now)
            } else {
                Phase::Waiting { asked, quiet, queued }
            }
        }
        Phase::Running(run) if pressed => {
            run.end("stopped early (])");
            Phase::Idle
        }
        Phase::Running(run) if !super::record::recording() => {
            run.end("stopped with the recording (F2)");
            Phase::Idle
        }
        Phase::Running(mut run) => match step_at(run.steps.iter().map(|s| s.seconds), (now - run.began).as_secs_f32()) {
            None => {
                run.end("is done");
                Phase::Idle
            }
            Some(at) => {
                if at != run.at {
                    run.go(at);
                }
                Phase::Running(run)
            }
        },
    };
    let idle = matches!(*phase, Phase::Idle) && !PRESSED.load(Relaxed);
    let line = corner_of(&phase);
    drop(phase);
    *CORNER.lock().unwrap_or_else(|e| e.into_inner()) = line;
    if idle {
        ACTIVE.store(false, Relaxed);
        super::specs::refresh();
    }
}

/// For the corner: what the test does now (`None`: nothing), as the last
/// [`tick`] or the press made it.
pub(crate) fn corner() -> Option<String> {
    if super::bench::on() {
        return super::bench::corner();
    }
    if !active() {
        return None;
    }
    CORNER.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The corner's line for `phase`.
fn corner_of(phase: &Phase) -> Option<String> {
    match phase {
        Phase::Idle => PRESSED.load(Relaxed).then(|| "AUTO starting".to_owned()),
        Phase::Waiting { asked, queued, .. } => Some(format!(
            "AUTO waiting for the shaders: {queued} queued · {} · ] stops",
            clock(asked.elapsed().as_secs_f32())
        )),
        Phase::Running(run) => Some(format!(
            "AUTO {}/{} {} · {} left · ] stops",
            run.at.saturating_add(1).min(run.steps.len()),
            run.steps.len(),
            run.name,
            clock(run.seconds() - run.began.elapsed().as_secs_f32())
        )),
    }
}

/// `m:ss`.
pub(super) fn clock(seconds: f32) -> String {
    let s = seconds.max(0.0).round() as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_steps_follow_each_other_by_time() {
        let s = [30.0, 30.0, 20.0];
        assert_eq!(step_at(s, 0.0), Some(0));
        assert_eq!(step_at(s, 29.9), Some(0));
        assert_eq!(step_at(s, 30.0), Some(1));
        assert_eq!(step_at(s, 79.9), Some(2));
        assert_eq!(step_at(s, 80.0), None);
    }

    #[test]
    fn the_recording_waits_for_the_shaders_but_not_for_ever() {
        assert!(!settled(None, 10.0));
        assert!(!settled(Some(4.9), 10.0));
        assert!(settled(Some(5.0), 10.0));
        assert!(settled(None, 90.0));
    }

    /// Each setting off once, between stretches as at the start.
    #[test]
    fn the_test_takes_each_setting_off_between_the_settings_as_at_the_start() {
        let steps = steps();
        assert_eq!(steps.len(), 7);
        assert_eq!(steps.iter().map(|s| s.seconds).sum::<f32>(), 140.0);
        assert_eq!(clock(140.0), "2:20");
        let base: Vec<usize> = steps.iter().enumerate().filter(|(_, s)| s.changes.is_empty()).map(|(i, _)| i).collect();
        assert_eq!(base, [0, 2, 4, 6]);
        let names: Vec<&str> = steps.iter().flat_map(|s| &s.changes).map(|c| c.0.name).collect();
        assert_eq!(names, ["Sharpening", "Reflex", "Frames generated"]);
        assert!(steps.iter().flat_map(|s| &s.changes).all(|c| c.1 == 0.0));
        // Three settings, each kept once to be put back.
        assert_eq!(saved(&steps).len(), 3);
    }

    #[test]
    fn numbers_read_as_people_write_them() {
        assert_eq!(number(0.5), "0.5");
        assert_eq!(number(2.0), "2");
        assert_eq!(number(0.0), "0");
        assert_eq!(number(0.333), "0.33");
    }

    static VALUE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F00_0000);
    fn get() -> f32 {
        f32::from_bits(VALUE.load(Relaxed))
    }
    fn set(v: f32) {
        VALUE.store(v.to_bits(), Relaxed);
    }
    static ONE: Setting = Setting { name: "One", get, set };

    #[test]
    fn a_step_changes_from_the_start_and_all_is_put_back() {
        let steps = vec![
            Step { seconds: 1.0, changes: vec![Change(&ONE, 0.0)] },
            Step { seconds: 1.0, changes: vec![Change(&ONE, 1.0)] },
        ];
        let saved = saved(&steps);
        assert_eq!(saved.len(), 1);
        assert_eq!(Change(&ONE, 0.0).make(&saved), "One 0.5 -> 0");
        assert_eq!(get(), 0.0);
        // From the start again, not from now.
        assert_eq!(Change(&ONE, 1.0).make(&saved), "One 0.5 -> 1");
        for s in &saved {
            s.put_back();
        }
        assert_eq!(get(), 0.5);
    }
}
