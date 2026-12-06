//! `]`: the build's timed test (docs/render-cost-plan.md, step R3b: the
//! card measured, our own indirect light in place of the game's with its
//! probes at one frame in 3, then in 5, between stretches with ours off),
//! run by itself, so
//! that one press records it all. The press waits for the shaders being
//! made to settle (none for [`QUIET_S`], at most [`WAIT_AT_MOST_S`]),
//! starts a recording (`super::record`) if none runs, then goes through
//! [`steps`]: each puts back the settings as they were at its start and
//! makes its own changes, marks the recording with its name (a MARK line;
//! the summary's parts are named by them) and holds for its time. At the
//! end every setting a step changed is put back as it was, and the
//! recording the test started stops. `]` again stops it early, as does F2
//! stopping the recording: the settings are put back all the same. The
//! corner says the step and the time left.
//!
//! Everything moves on [`tick`], from the overlay's samples (four times a
//! second, on the presenting thread); the key only asks ([`press`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Instant;

use crate::live::{LiveBool, LiveF32};

/// None of the shaders being made for this long (s) before the recording
/// starts; or, whatever is being made, this long (s) after the press.
const QUIET_S: f32 = 5.0;
const WAIT_AT_MOST_S: f32 = 90.0;

/// A setting a step changes, with its name in the menu. (G5's test only
/// flips; G4's, kept with the tests, used the others.)
#[derive(Clone, Copy)]
#[cfg_attr(not(test), allow(dead_code))]
enum Change {
    /// The switch the other way from how it was at the test's start.
    Flip(&'static str, &'static LiveBool),
    /// The switch on.
    On(&'static str, &'static LiveBool),
    /// The number to this.
    To(&'static str, &'static LiveF32, f32),
}

/// A step: how long it holds (s), and what it changes from the settings as
/// at the test's start (nothing: those settings).
struct Step {
    seconds: f32,
    changes: Vec<Change>,
}

/// The test (step R3b of docs/render-cost-plan.md), the card measured in
/// every step: 20 s with ours off, 30 s with our indirect light in place of
/// the game's and its probes' front end at one frame in 3, 30 s the same
/// at one in 5, 20 s with ours off again. FAMILIES and PROGRAMS give what
/// the game's probes take, OURS ours, and the card's time against the
/// stretches with ours off what in place saves. (R3a's: [`steps_r3a`];
/// R2's: [`steps_r2`]; R1's: [`steps_r1`]; R0's: [`steps_r0`]; G5's:
/// [`steps_g5`]; G4's: [`steps_g4`].)
fn steps() -> Vec<Step> {
    use crate::live::{OUR_LIGHT, OUR_LIGHT_EVERY, SHADER_COSTS};
    let measured = || Change::On("Measuring the card", &SHADER_COSTS);
    let off = || vec![measured(), Change::To("Our indirect light", &OUR_LIGHT, 0.0)];
    let in_place = |every: f32| {
        vec![
            measured(),
            Change::To("Our indirect light", &OUR_LIGHT, crate::ambient::front::IN_PLACE as f32),
            Change::To("Game's probes every", &OUR_LIGHT_EVERY, every),
        ]
    };
    vec![
        Step { seconds: 20.0, changes: off() },
        Step { seconds: 30.0, changes: in_place(3.0) },
        Step { seconds: 30.0, changes: in_place(5.0) },
        Step { seconds: 20.0, changes: off() },
    ]
}

/// Step R3a's test (recording 2026-12-03 00:25), the card measured in
/// every step: 20 s as at the start, 30 s with our indirect light in the
/// left half of the picture (the light as it is in the right half), 30 s
/// with ours everywhere, 20 s as at the start again.
#[cfg(test)]
fn steps_r3a() -> Vec<Step> {
    use crate::live::{OUR_LIGHT, SHADER_COSTS};
    let measured = || Change::On("Measuring the card", &SHADER_COSTS);
    let ours = |view: f32| vec![measured(), Change::To("Our indirect light (view)", &OUR_LIGHT, view)];
    vec![
        Step { seconds: 20.0, changes: vec![measured()] },
        Step { seconds: 30.0, changes: ours(1.0) },
        Step { seconds: 30.0, changes: ours(2.0) },
        Step { seconds: 20.0, changes: vec![measured()] },
    ]
}

/// Step R2's test (recording 2026-12-02 23:52): the card measured for three
/// stretches of 30 s, nothing else changed (the translation's more proofs
/// are chosen at launch).
#[cfg(test)]
fn steps_r2() -> Vec<Step> {
    use crate::live::SHADER_COSTS;
    let measured = || Change::On("Measuring the card", &SHADER_COSTS);
    (0..3).map(|_| Step { seconds: 30.0, changes: vec![measured()] }).collect()
}

/// Step R1's test (recording 2026-12-02 22:54), the card measured in every
/// step: the two ways to cheaper argument clamp passes (batches kept open
/// past the game's waits; the passes' tables in the card's memory), each the
/// other way from the start twice for 22 s, every one after 22 s of the
/// settings as at the start; then 30 s with both and who reads what noted.
#[cfg(test)]
fn steps_r1() -> Vec<Step> {
    use crate::live::{BATCH_PAST_WAITS, CLAMP_TABLES_ON_CARD, READS_WATCH, SHADER_COSTS};
    let measured = || Change::On("Measuring the card", &SHADER_COSTS);
    let past = || Change::Flip("Fewer argument clamp passes", &BATCH_PAST_WAITS);
    let card = || Change::Flip("Clamp tables in the card's memory", &CLAMP_TABLES_ON_CARD);
    let step = |seconds: f32, changes: Vec<Change>| Step { seconds, changes };
    vec![
        step(22.0, vec![measured()]),
        step(22.0, vec![measured(), past()]),
        step(22.0, vec![measured()]),
        step(22.0, vec![measured(), card()]),
        step(22.0, vec![measured()]),
        step(22.0, vec![measured(), past()]),
        step(22.0, vec![measured()]),
        step(22.0, vec![measured(), card()]),
        step(30.0, vec![measured(), past(), card(), Change::On("Who reads what", &READS_WATCH)]),
    ]
}

/// Step R0's test (recording 2026-12-02 22:22): the card measured
/// throughout, the stand-in's indirect light at 0 three times 25 s, each
/// after 25 s as at the start; then 30 s with the read-backs.
#[cfg(test)]
fn steps_r0() -> Vec<Step> {
    use crate::live::{AMBIENT_LEVEL, READ_BACK_WORK, READS_WATCH, SHADER_COSTS};
    let measured = || Change::On("Measuring the card", &SHADER_COSTS);
    let base = || vec![measured()];
    let off = || vec![measured(), Change::To("Stand-in indirect light", &AMBIENT_LEVEL, 0.0)];
    let step = |seconds: f32, changes: Vec<Change>| Step { seconds, changes };
    vec![
        step(25.0, base()),
        step(25.0, off()),
        step(25.0, base()),
        step(25.0, off()),
        step(25.0, base()),
        step(25.0, off()),
        step(
            30.0,
            vec![
                measured(),
                Change::On("Read back what indirect commands ran", &READ_BACK_WORK),
                Change::On("Who reads what", &READS_WATCH),
            ],
        ),
    ]
}

/// Build G5's test (recording 2026-12-02 20:40): the reads elsewhere done
/// on the card, three times 30 s, each after 30 s of the settings as at the
/// start.
#[cfg(test)]
fn steps_g5() -> Vec<Step> {
    use crate::live::CARD_REFRESH;
    let on = || vec![Change::Flip("Reads elsewhere on the card", &CARD_REFRESH)];
    let step = |seconds: f32, changes: Vec<Change>| Step { seconds, changes };
    vec![
        step(30.0, vec![]),
        step(30.0, on()),
        step(30.0, vec![]),
        step(30.0, on()),
        step(30.0, vec![]),
        step(30.0, on()),
    ]
}

/// Build G4's test (recording 2026-12-02 19:05): each try held 30 s with the
/// settings as at the start (20 s) between them; the card measured last.
#[cfg(test)]
fn steps_g4() -> Vec<Step> {
    use crate::live::{JOIN_BORROW, JOIN_LISTS, JOIN_PARTS, PRELUDE_FOLD, SHADER_COSTS, SKIP_EMPTY_LISTS};
    let step = |seconds: f32, changes: Vec<Change>| Step { seconds, changes };
    vec![
        step(30.0, vec![]),
        step(30.0, vec![Change::Flip("Leave out empty lists", &SKIP_EMPTY_LISTS)]),
        step(20.0, vec![]),
        step(30.0, vec![Change::Flip("Fold state lists", &PRELUDE_FOLD)]),
        step(20.0, vec![]),
        step(30.0, vec![Change::To("Lists joined", &JOIN_LISTS, 96.0)]),
        step(30.0, vec![Change::To("Parts joined", &JOIN_PARTS, 16.0), Change::To("Lists joined", &JOIN_LISTS, 96.0)]),
        step(20.0, vec![]),
        step(30.0, vec![Change::Flip("Join past other queues' writes", &JOIN_BORROW)]),
        step(20.0, vec![]),
        step(60.0, vec![Change::On("Measuring the card", &SHADER_COSTS)]),
    ]
}

/// A setting as it was at the test's start.
#[derive(Clone, Copy)]
enum Saved {
    Bool(&'static LiveBool, bool),
    Number(&'static LiveF32, f32),
}

impl Saved {
    fn put_back(self) {
        match self {
            Saved::Bool(s, on) => s.set(on),
            Saved::Number(s, v) => s.set(v),
        }
    }
}

impl Change {
    /// The setting it changes, as it is now.
    fn now(self) -> Saved {
        match self {
            Change::Flip(_, s) | Change::On(_, s) => Saved::Bool(s, s.get()),
            Change::To(_, s, _) => Saved::Number(s, s.get()),
        }
    }

    /// Whether `saved` is the setting it changes.
    fn of(self, saved: Saved) -> bool {
        match (self, saved) {
            (Change::Flip(_, a) | Change::On(_, a), Saved::Bool(b, _)) => std::ptr::eq(a, b),
            (Change::To(_, a, _), Saved::Number(b, _)) => std::ptr::eq(a, b),
            _ => false,
        }
    }

    /// Made, from the settings as at the test's start (`saved`); what it
    /// did, as "name was -> is".
    fn make(self, saved: &[Saved]) -> String {
        let was = saved.iter().copied().find(|&s| self.of(s));
        match self {
            Change::Flip(name, s) | Change::On(name, s) => {
                let was = match was {
                    Some(Saved::Bool(_, on)) => on,
                    _ => s.get(),
                };
                let on = matches!(self, Change::On(..)) || !was;
                s.set(on);
                format!("{name} {} -> {}", on_off(was), on_off(on))
            }
            Change::To(name, s, v) => {
                let was = match was {
                    Some(Saved::Number(_, v)) => v,
                    _ => s.get(),
                };
                s.set(v);
                format!("{name} {was} -> {v}")
            }
        }
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// Every setting the steps change, as it is now: each once.
fn saved(steps: &[Step]) -> Vec<Saved> {
    let mut saved: Vec<Saved> = Vec::new();
    for &c in steps.iter().flat_map(|s| &s.changes) {
        if !saved.iter().any(|&s| c.of(s)) {
            saved.push(c.now());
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

/// Whether the wait for the shaders is over: none made for [`QUIET_S`]
/// (`quiet_for`: how long none were, s), or [`WAIT_AT_MOST_S`] since the
/// press (`waited`, s).
fn settled(quiet_for: Option<f32>, waited: f32) -> bool {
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
    /// Waiting for the shaders: the press, since when none were being made
    /// (none: some are), how many are.
    Waiting { asked: Instant, quiet: Option<Instant>, making: u64 },
    Running(Run),
}

static PHASE: Mutex<Phase> = Mutex::new(Phase::Idle);
static PRESSED: AtomicBool = AtomicBool::new(false);

fn phase() -> std::sync::MutexGuard<'static, Phase> {
    PHASE.lock().unwrap_or_else(|e| e.into_inner())
}

/// `]`: starts the timed test, or stops the one going (at the next
/// [`tick`]).
pub(crate) fn press() {
    PRESSED.store(true, Relaxed);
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

/// The overlay sampled its numbers (four times a second): the press acted
/// on, the wait and the steps moved on. `making`: the shaders being made.
pub(crate) fn tick(making: u64) {
    let pressed = PRESSED.swap(false, Relaxed);
    let now = Instant::now();
    let mut phase = phase();
    *phase = match std::mem::replace(&mut *phase, Phase::Idle) {
        Phase::Idle if pressed => {
            tracing::info!("timed test: waiting for the shaders being made to settle (])");
            Phase::Waiting { asked: now, quiet: None, making }
        }
        Phase::Idle => Phase::Idle,
        Phase::Waiting { .. } if pressed => {
            tracing::info!("timed test: not started (])");
            Phase::Idle
        }
        Phase::Waiting { asked, quiet, .. } => {
            let quiet = if making > 0 { None } else { quiet.or(Some(now)) };
            if settled(quiet.map(|q| (now - q).as_secs_f32()), (now - asked).as_secs_f32()) {
                begin(now)
            } else {
                Phase::Waiting { asked, quiet, making }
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
}

/// For the corner: what the test does now (`None`: nothing).
pub(crate) fn corner() -> Option<String> {
    match &*phase() {
        Phase::Idle => PRESSED.load(Relaxed).then(|| "AUTO starting".to_owned()),
        Phase::Waiting { asked, making, .. } => Some(format!(
            "AUTO waiting for the shaders: {making} being made · {} · ] stops",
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
fn clock(seconds: f32) -> String {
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

    /// R3b's: the card measured throughout; ours in place with the
    /// game's probes at one frame in 3, then 5, between stretches with
    /// ours off.
    #[test]
    fn r3bs_test_puts_ours_in_place_at_one_in_three_then_five() {
        let steps = steps();
        assert_eq!(steps.len(), 4);
        assert_eq!(steps.iter().map(|s| s.seconds).sum::<f32>(), 100.0);
        assert_eq!(clock(100.0), "1:40");
        assert!(steps.iter().all(|s| matches!(s.changes[0], Change::On("Measuring the card", _))));
        let to = |s: &Step, name: &str| {
            s.changes.iter().find_map(|c| match c {
                Change::To(n, _, v) if *n == name => Some(*v),
                _ => None,
            })
        };
        let ours: Vec<_> = steps.iter().map(|s| to(s, "Our indirect light")).collect();
        assert_eq!(ours, [Some(0.0), Some(3.0), Some(3.0), Some(0.0)]);
        let every: Vec<_> = steps.iter().map(|s| to(s, "Game's probes every")).collect();
        assert_eq!(every, [None, Some(3.0), Some(5.0), None]);
        assert_eq!(saved(&steps).len(), 3);
    }

    /// R3a's: the card measured throughout; ours beside the light as it
    /// is, then everywhere, between stretches as at the start.
    #[test]
    fn r3as_test_shows_ours_beside_then_everywhere() {
        let steps = steps_r3a();
        assert_eq!(steps.len(), 4);
        assert_eq!(steps.iter().map(|s| s.seconds).sum::<f32>(), 100.0);
        assert_eq!(clock(100.0), "1:40");
        assert!(steps.iter().all(|s| matches!(s.changes[0], Change::On("Measuring the card", _))));
        let view = |s: &Step| {
            s.changes.iter().find_map(|c| match c {
                Change::To("Our indirect light (view)", _, v) => Some(*v),
                _ => None,
            })
        };
        assert_eq!(steps.iter().map(view).collect::<Vec<_>>(), [None, Some(1.0), Some(2.0), None]);
        assert_eq!(saved(&steps).len(), 2);
    }

    /// R2's: the card measured for three stretches, nothing else changed.
    #[test]
    fn r2s_test_measures_three_stretches() {
        let steps = steps_r2();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps.iter().map(|s| s.seconds).sum::<f32>(), 90.0);
        assert_eq!(clock(90.0), "1:30");
        assert!(steps.iter().all(|s| s.changes.len() == 1 && matches!(s.changes[0], Change::On("Measuring the card", _))));
        assert_eq!(saved(&steps).len(), 1);
    }

    /// R1's: the card measured in every step; each clamp switch tried
    /// twice, every try after a stretch as at the start; both last, with
    /// who reads what.
    #[test]
    fn r1s_test_tries_each_clamp_switch_twice_between_the_settings_as_at_the_start() {
        let steps = steps_r1();
        assert_eq!(steps.len(), 9);
        assert_eq!(steps.iter().map(|s| s.seconds).sum::<f32>(), 206.0);
        assert!(steps.iter().all(|s| s.changes.iter().any(|c| matches!(c, Change::On("Measuring the card", _)))));
        let with = |name: &str| -> Vec<usize> {
            steps
                .iter()
                .enumerate()
                .filter(|(_, s)| s.changes.iter().any(|c| matches!(c, Change::Flip(n, _) if *n == name)))
                .map(|(i, _)| i)
                .collect()
        };
        assert_eq!(with("Fewer argument clamp passes"), [1, 5, 8]);
        assert_eq!(with("Clamp tables in the card's memory"), [3, 7, 8]);
        let base: Vec<usize> = steps.iter().enumerate().filter(|(_, s)| s.changes.len() == 1).map(|(i, _)| i).collect();
        assert_eq!(base, [0, 2, 4, 6]);
        assert_eq!(steps[8].changes.len(), 4);
        // Four settings, each kept once to be put back.
        assert_eq!(saved(&steps).len(), 4);
    }

    /// R0's: the card measured in every step, the stand-in at 0 after each
    /// stretch as at the start, the read-backs last.
    #[test]
    fn r0s_test_measures_throughout_and_reads_back_last() {
        let steps = steps_r0();
        assert_eq!(steps.len(), 7);
        assert_eq!(steps.iter().map(|s| s.seconds).sum::<f32>(), 180.0);
        assert!(steps.iter().all(|s| s.changes.iter().any(|c| matches!(c, Change::On("Measuring the card", _)))));
        let base: Vec<usize> = steps.iter().enumerate().filter(|(_, s)| s.changes.len() == 1).map(|(i, _)| i).collect();
        assert_eq!(base, [0, 2, 4]);
        let off: Vec<usize> =
            steps.iter().enumerate().filter(|(_, s)| s.changes.iter().any(|c| matches!(c, Change::To(..)))).map(|(i, _)| i).collect();
        assert_eq!(off, [1, 3, 5]);
        assert_eq!(steps[6].changes.len(), 3);
        // Four settings, each kept once to be put back.
        assert_eq!(saved(&steps).len(), 4);
    }

    #[test]
    fn g5s_test_tried_the_switch_three_times_between_the_settings_as_at_the_start() {
        let steps = steps_g5();
        assert_eq!(steps.len(), 6);
        assert_eq!(steps.iter().map(|s| s.seconds).sum::<f32>(), 180.0);
        assert_eq!(clock(180.0), "3:00");
        let base: Vec<usize> = steps.iter().enumerate().filter(|(_, s)| s.changes.is_empty()).map(|(i, _)| i).collect();
        assert_eq!(base, [0, 2, 4]);
        assert_eq!(saved(&steps).len(), 1);
    }

    #[test]
    fn g4s_test_tried_each_switch_between_the_settings_as_at_the_start() {
        let steps = steps_g4();
        assert_eq!(steps.len(), 11);
        assert_eq!(steps.iter().map(|s| s.seconds).sum::<f32>(), 320.0);
        assert_eq!(clock(320.0), "5:20");
        // The settings as at the start first and between the tries (the two
        // joins one after the other; the card measured last, on its own).
        let base: Vec<usize> = steps.iter().enumerate().filter(|(_, s)| s.changes.is_empty()).map(|(i, _)| i).collect();
        assert_eq!(base, [0, 2, 4, 7, 9]);
        // Six settings, each kept once to be put back.
        assert_eq!(saved(&steps).len(), 6);
    }

    static ONE: LiveBool = LiveBool::new("timed test one", || true);
    static TWO: LiveF32 = LiveF32::new("timed test two", || 48.0);

    #[test]
    fn a_step_changes_from_the_start_and_all_is_put_back() {
        let steps = vec![
            Step { seconds: 1.0, changes: vec![Change::Flip("One", &ONE)] },
            Step { seconds: 1.0, changes: vec![Change::To("Two", &TWO, 96.0), Change::Flip("One", &ONE)] },
        ];
        let saved = saved(&steps);
        assert_eq!(saved.len(), 2);
        assert_eq!(Change::Flip("One", &ONE).make(&saved), "One on -> off");
        assert!(!ONE.get());
        // Flipped from the start again, not from now.
        assert_eq!(Change::Flip("One", &ONE).make(&saved), "One on -> off");
        assert!(!ONE.get());
        assert_eq!(Change::To("Two", &TWO, 96.0).make(&saved), "Two 48 -> 96");
        assert_eq!(Change::On("One", &ONE).make(&saved), "One on -> on");
        for s in &saved {
            s.put_back();
        }
        assert!(ONE.get());
        assert_eq!(TWO.get(), 48.0);
    }
}
