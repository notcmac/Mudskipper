//! The launcher's Benchmark page measures here: a warm-up and then so many
//! runs of so many seconds each, one after the other at the place the player
//! chose, with the settings the game was started with. The page starts the
//! game once for each set of settings, reads what this writes and closes the
//! game when it is done.
//!
//! Only with `CMAC_BENCH=<warm-up seconds>,<runs>,<seconds a run>` and
//! `CMAC_BENCH_OUT=<file>`, which the page sets for its own starts. `]` then
//! begins it (`super::script::press`), or stops it: once the shaders being
//! made have settled, as the timed test waits for them.
//!
//! What a run says: the rate of the frames the game itself drew, the mean of
//! the slowest hundredth as a rate, the frame times 95 and 99 of a hundred
//! frames keep under, and beside them the rate shown with frame generation.
//! The shown rate is a separate figure and never part of the first ones: a
//! generated frame is no frame drawn. (The page and its runs are after vodka
//! v0.9.0's benchmark page, skuza-oss/vodka, GPL-3.0-or-later, whose own
//! measuring is an outside tool; this measuring is ours. 2026-12-22.)

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use super::script::{clock, settled};

/// What was asked for.
#[derive(Debug, PartialEq)]
struct Plan {
    warm: f32,
    runs: u32,
    seconds: f32,
}

/// `<warm-up s>,<runs>,<s a run>`: a warm-up of 0 to 600 s, 1 to 20 runs of
/// 5 to 600 s.
fn plan_of(text: &str) -> Option<Plan> {
    let mut parts = text.split(',').map(str::trim);
    let warm = parts.next()?.parse::<f32>().ok().filter(|s| (0.0..=600.0).contains(s))?;
    let runs = parts.next()?.parse::<u32>().ok().filter(|n| (1..=20).contains(n))?;
    let seconds = parts.next()?.parse::<f32>().ok().filter(|s| (5.0..=600.0).contains(s))?;
    parts.next().is_none().then_some(Plan { warm, runs, seconds })
}

fn plan() -> Option<&'static (Plan, PathBuf)> {
    static PLAN: OnceLock<Option<(Plan, PathBuf)>> = OnceLock::new();
    PLAN.get_or_init(|| {
        let plan = plan_of(&std::env::var("CMAC_BENCH").ok()?);
        let out = std::env::var_os("CMAC_BENCH_OUT").filter(|p| !p.is_empty());
        if plan.is_none() || out.is_none() {
            tracing::warn!("benchmark: CMAC_BENCH is <warm-up s>,<runs>,<s a run> and needs CMAC_BENCH_OUT; not used");
        }
        Some((plan?, PathBuf::from(out?)))
    })
    .as_ref()
}

/// Whether the Benchmark page started this game.
#[inline]
pub(crate) fn on() -> bool {
    plan().is_some()
}

/// One run's figures. `run` 0 is the warm-up.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Figures {
    run: u32,
    fps: f64,
    low: f64,
    p95: f64,
    p99: f64,
    shown: f64,
}

/// The time `part` of all the frames keep under (`part` 0 to 1), of times
/// already in order: the nearest one of them.
fn under(sorted: &[f32], part: f64) -> f64 {
    let at = (sorted.len() as f64 * part).ceil() as usize;
    sorted.get(at.clamp(1, sorted.len().max(1)) - 1).map_or(0.0, |&ms| f64::from(ms))
}

/// The figures of the frame times `ms`; `shown` the rate shown with frame
/// generation, where frames are generated.
fn figures(run: u32, ms: &[f32], shown: impl FnOnce(f64) -> Option<f64>) -> Figures {
    let all: f64 = ms.iter().map(|&m| f64::from(m)).sum();
    let fps = if all > 0.0 { ms.len() as f64 * 1000.0 / all } else { 0.0 };
    let low = super::perf::slowest(ms.iter().copied()).map_or(0.0, |[mean, _, _]| 1000.0 / f64::from(mean).max(1e-3));
    let mut sorted = ms.to_vec();
    sorted.sort_by(f32::total_cmp);
    Figures { run, fps, low, p95: under(&sorted, 0.95), p99: under(&sorted, 0.99), shown: shown(fps).unwrap_or(fps) }
}

enum Phase {
    /// The game is up; the player goes to the place to measure.
    Ready,
    Waiting { asked: Instant, quiet: Option<Instant> },
    /// `run` 0 is the warm-up.
    Measuring { run: u32, began: Instant, last: Instant, ms: Vec<f32>, presents: u64 },
    Done,
    Stopped,
}

struct State {
    phase: Phase,
    made: Vec<Figures>,
    /// Nothing was written yet.
    new: bool,
}

static STATE: Mutex<State> = Mutex::new(State { phase: Phase::Ready, made: Vec::new(), new: true });
static PRESSED: AtomicBool = AtomicBool::new(false);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// `]`: begins the measuring, stops it, or does it again once it is over.
pub(crate) fn press() {
    PRESSED.store(true, Relaxed);
}

fn seconds_of(plan: &Plan, run: u32) -> f32 {
    if run == 0 { plan.warm } else { plan.seconds }
}

fn begin(run: u32) -> Phase {
    let now = Instant::now();
    Phase::Measuring { run, began: now, last: now, ms: Vec::with_capacity(16_384), presents: super::perf::presents() }
}

/// One of the title's frames reached the present (`super::record::frame`).
pub(crate) fn frame() {
    let Some((plan, out)) = plan() else { return };
    let now = Instant::now();
    let mut held = state();
    let s = &mut *held;
    let mut write = std::mem::take(&mut s.new);
    if PRESSED.swap(false, Relaxed) {
        s.phase = match s.phase {
            Phase::Waiting { .. } | Phase::Measuring { .. } => Phase::Stopped,
            _ => {
                s.made.clear();
                Phase::Waiting { asked: now, quiet: None }
            }
        };
        write = true;
    }
    let next = match &mut s.phase {
        Phase::Waiting { asked, quiet } => {
            let queued = crate::pipeline::host_counts()[3];
            *quiet = if queued > 0 { None } else { quiet.or(Some(now)) };
            settled(quiet.map(|q| (now - q).as_secs_f32()), (now - *asked).as_secs_f32())
                .then(|| begin(u32::from(plan.warm <= 0.0)))
        }
        Phase::Measuring { run, began, last, ms, presents } => {
            ms.push(now.duration_since(*last).as_secs_f32() * 1000.0);
            *last = now;
            let took = now.duration_since(*began).as_secs_f64();
            if took >= f64::from(seconds_of(plan, *run)) {
                let shown = super::perf::presents().saturating_sub(*presents) as f64 / took.max(1e-3);
                let (each, _, _, streamline) = super::perf::generation();
                let made = figures(*run, ms, |fps| super::perf::shown_fg_fps(fps, Some(shown), each, streamline));
                tracing::info!(
                    "benchmark: {}: {:.1} fps drawn, 1% low {:.1}, p95 {:.2} ms, p99 {:.2} ms; {:.1} fps shown",
                    if *run == 0 { "warm-up".to_owned() } else { format!("run {run} of {}", plan.runs) },
                    made.fps, made.low, made.p95, made.p99, made.shown
                );
                s.made.push(made);
                Some(if *run >= plan.runs { Phase::Done } else { begin(*run + 1) })
            } else {
                None
            }
        }
        _ => None,
    };
    if let Some(next) = next {
        s.phase = next;
        write = true;
    }
    if write {
        if let Err(e) = std::fs::write(out, said(&s.phase, &s.made)) {
            tracing::warn!("benchmark: {} could not be written: {e}", out.display());
        }
        // (The file is no part of what is measured.)
        if let Phase::Measuring { began, last, .. } = &mut s.phase {
            (*began, *last) = { let now = Instant::now(); (now, now) };
        }
        drop(held);
        super::specs::refresh();
    }
}

/// The file the page reads: what happens now, the picture as it runs, and a
/// line for each run that is over.
fn said(phase: &Phase, made: &[Figures]) -> String {
    let word = match phase {
        Phase::Ready => "ready".to_owned(),
        Phase::Waiting { .. } => "waiting".to_owned(),
        Phase::Measuring { run, .. } => format!("run {run}"),
        Phase::Done => "done".to_owned(),
        Phase::Stopped => "stopped".to_owned(),
    };
    let mut text = format!("state={word}\n");
    if let Some([w, h]) = super::specs::output_size() {
        text.push_str(&format!(
            "size={w}x{h}\nupscaler={}\ngeneration={}\n",
            super::specs::upscaler_text(),
            super::specs::generation_text()
        ));
    }
    for f in made {
        text.push_str(&format!("run={} {:.3} {:.3} {:.3} {:.3} {:.3}\n", f.run, f.fps, f.low, f.p95, f.p99, f.shown));
    }
    text
}

/// The corner's line (`super::script::corner`).
pub(crate) fn corner() -> Option<String> {
    let (plan, _) = plan()?;
    Some(match &state().phase {
        Phase::Ready => "BENCHMARK go to your place, then press ]".to_owned(),
        Phase::Waiting { asked, .. } => {
            format!("BENCHMARK waiting for the shaders \u{b7} {} \u{b7} ] stops", clock(asked.elapsed().as_secs_f32()))
        }
        Phase::Measuring { run, began, .. } => {
            let left = clock(seconds_of(plan, *run) - began.elapsed().as_secs_f32());
            if *run == 0 {
                format!("BENCHMARK warm-up \u{b7} {left} left \u{b7} ] stops")
            } else {
                format!("BENCHMARK run {run}/{} \u{b7} {left} left \u{b7} ] stops", plan.runs)
            }
        }
        Phase::Done => "BENCHMARK done \u{b7} the launcher closes the game".to_owned(),
        Phase::Stopped => "BENCHMARK stopped \u{b7} ] begins again".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plan_is_read_whole_or_not_at_all() {
        assert_eq!(plan_of("20,3,60"), Some(Plan { warm: 20.0, runs: 3, seconds: 60.0 }));
        assert_eq!(plan_of(" 0 , 1 , 30 "), Some(Plan { warm: 0.0, runs: 1, seconds: 30.0 }));
        for bad in ["", "20", "20,3", "20,0,60", "20,3,1", "20,3,60,1", "-1,3,60", "a,b,c"] {
            assert_eq!(plan_of(bad), None, "{bad}");
        }
    }

    /// The shown rate stands beside the drawn one and changes none of it.
    #[test]
    fn a_run_is_measured_by_the_frames_drawn() {
        let mut ms = vec![10.0f32; 99];
        ms.push(50.0);
        let plain = figures(1, &ms, |_| None);
        assert!((plain.fps - 100_000.0 / 1040.0).abs() < 1e-6);
        assert!((plain.low - 20.0).abs() < 1e-6);
        assert_eq!((plain.p95, plain.p99), (10.0, 10.0));
        assert_eq!(plain.shown, plain.fps);
        let doubled = figures(1, &ms, |fps| Some(2.0 * fps));
        assert_eq!((doubled.fps, doubled.low, doubled.p99), (plain.fps, plain.low, plain.p99));
        assert_eq!(doubled.shown, 2.0 * plain.fps);
        assert_eq!(figures(1, &[], |_| None).fps, 0.0);
    }
}
