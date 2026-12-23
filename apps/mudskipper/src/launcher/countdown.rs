//! One countdown for everything Play does before the game opens (2026-12-19,
//! the owner: "The timer needs to be correct. Right now it is very far off
//! ... It just looks at the amount of shaders left and estimates time based
//! off how long the other ones took ... You just estimate the time correctly.
//! Like every other timer does it.").
//!
//! The bar's time was each stage's own guess from its pace so far: the
//! shader stage's (`compile::StageEta`) and then the pipeline passes' (the
//! same, with other costs), each starting over, and neither knowing the
//! other's work. A stage's pace is far from even (cached items are a hundred
//! times quicker than new ones, the game's 44 GB are read first), so a pace
//! so far said "about 5 s left" for minutes, or hours that never came.
//!
//! Now the work is known up front ([`Plan`]): whether the shader stage runs
//! and whether its shaders are mostly new, how many pipelines a pass goes
//! through and how many of them have no blob on disk (each one the driver
//! compiles). Each kind of work has its own cost on this PC ([`Costs`]),
//! learnt from every finished stage and kept in `countdown.txt` beside CMAC's
//! cache; until then the reference PC's, scaled by this PC's workers. The
//! time left is the work left of each kind at its cost, the stage under way
//! corrected by what it has done so far, and the stages still to come at
//! their expected cost ([`Countdown::left`]).
//!
//! What is shown counts down ([`smooth`]): a faster pace brings it down over
//! a few seconds, a slower one slows the count, and it goes up only for a
//! real surprise (a stage far longer than planned, as shaders found to be new
//! where they were expected from the cache).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

/// The file this PC's costs are kept in, in CMAC's own folder.
const FILE: &str = "countdown.txt";

/// The reference PC's workers (a 9800X3D: three quarters of 16 threads).
const REF_WORKERS: f64 = 12.0;
/// The shader stage whole on the reference PC, seconds: mostly from the
/// cache, and mostly new (its runs of 2026-12-17 and 18, the game's files
/// read included; `compile::StageEta`).
const SHADERS_CACHED: f64 = 50.0;
const SHADERS_FRESH: f64 = 125.0;
/// Worker-seconds for one pipeline whose blob is on disk: its shaders' translations read back, its host
/// pipeline described and its blob found (a friend's RTX 5080 log of 2026-12-18: 83,548 in 262 s on two
/// workers, 0.0063 each, the game running beside them; a little more so the time errs long).
const PIPELINE_DISK: f64 = 0.008;
/// Worker-seconds for one pipeline the driver compiles (an RTX 5070 Ti and a 9800X3D on 2026-12-06: 458 in
/// 43 s on 12 workers; `compile::Engine::reference_rate`).
const PIPELINE_COMPILE: f64 = 1.1;
/// Seconds an engine process takes from its start to its first count.
const START: f64 = 8.0;
/// The pipelines a pass has counted before its share of compiles is taken
/// over the plan's ([`Countdown::pipelines_count`]).
const PRIOR_WEIGHT: f64 = 2_000.0;

/// What this PC's work costs: learnt, else the reference PC's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Costs {
    /// The shader stage whole, seconds, mostly cached and mostly new
    /// (`None`: not learnt, the reference's scaled by the workers).
    pub shaders: [Option<f64>; 2],
    /// Worker-seconds for a pipeline whose blob is on disk, and for one
    /// compiled.
    pub disk: f64,
    pub compile: f64,
    /// Seconds from an engine process's start to its first count.
    pub start: f64,
}

impl Default for Costs {
    fn default() -> Self {
        Costs { shaders: [None; 2], disk: PIPELINE_DISK, compile: PIPELINE_COMPILE, start: START }
    }
}

impl Costs {
    /// The costs kept in `text` (lines `<name> <value>`); the reference's
    /// for any missing or out of reason.
    pub(super) fn parse(text: &str) -> Costs {
        let mut costs = Costs::default();
        for line in text.lines() {
            let mut words = line.split_whitespace();
            let (Some(name), Some(value)) = (words.next(), words.next().and_then(|v| v.parse::<f64>().ok())) else {
                continue;
            };
            let within = |low: f64, high: f64| (low..=high).contains(&value).then_some(value);
            match name {
                "shaders_cached" => costs.shaders[0] = within(1.0, 7_200.0),
                "shaders_fresh" => costs.shaders[1] = within(1.0, 7_200.0),
                "disk" => costs.disk = within(1e-5, 10.0).unwrap_or(costs.disk),
                "compile" => costs.compile = within(1e-3, 120.0).unwrap_or(costs.compile),
                "start" => costs.start = within(0.5, 300.0).unwrap_or(costs.start),
                _ => {}
            }
        }
        costs
    }

    pub(super) fn text(&self) -> String {
        let mut text = String::new();
        if let Some(s) = self.shaders[0] {
            text.push_str(&format!("shaders_cached {s:.1}\n"));
        }
        if let Some(s) = self.shaders[1] {
            text.push_str(&format!("shaders_fresh {s:.1}\n"));
        }
        text.push_str(&format!("disk {:.6}\ncompile {:.4}\nstart {:.1}\n", self.disk, self.compile, self.start));
        text
    }

    /// The shader stage's seconds for its kind (`fresh`: mostly new) with
    /// `workers`.
    fn shader_stage(&self, fresh: bool, workers: usize) -> f64 {
        let i = usize::from(fresh);
        self.shaders[i].unwrap_or_else(|| {
            let reference = if fresh { SHADERS_FRESH } else { SHADERS_CACHED };
            reference * REF_WORKERS / workers.clamp(1, 64) as f64
        })
    }
}

/// The work Play has before the game, as known before it begins.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Plan {
    /// The shader stage runs (`Some`), its shaders mostly new (`true`) or
    /// mostly from the cache.
    pub shaders: Option<bool>,
    /// The pipelines a pass goes through (0: no pass), and of them those
    /// without a blob on disk.
    pub pipelines: u64,
    pub missing: u64,
    /// The workers this PC prepares with.
    pub workers: usize,
}

/// A stage's progress.
#[derive(Clone, Copy, Debug, Default)]
struct Stage {
    /// When it began (its process started), and its first count.
    began: Option<f64>,
    counted: Option<f64>,
    done: bool,
    /// Its time left at its last count, and when that was.
    left: Option<(f64, f64)>,
}

impl Stage {
    /// Seconds left of it at `now`: what it said at its last count, less the
    /// time since; before any count, its `expected` less the time it has run.
    fn left_at(&self, now: f64, expected: f64) -> f64 {
        if self.done {
            return 0.0;
        }
        match (self.left, self.began) {
            (Some((at, left)), _) => (left - (now - at)).max(1.0),
            (None, Some(began)) => (expected - (now - began)).max(1.0),
            (None, None) => expected,
        }
    }
}

/// The countdown of one Play's preparation ([`Plan`]).
#[derive(Debug)]
pub(super) struct Countdown {
    pub costs: Costs,
    pub plan: Plan,
    shaders: Stage,
    pipelines: Stage,
    /// The pipelines' counts at the stage's first count (made, cached, new).
    first: Option<(u64, u64, u64)>,
    /// The pipelines compiled by the passes before this one, and by this one.
    new_before: u64,
    last_new: u64,
    /// The share of new shaders the shader stage found (`None` before its end).
    fresh_share: Option<f64>,
    /// When the shader stage had read the game's files, and the shaders it
    /// had found by then.
    read_at: Option<(f64, usize)>,
    /// The worker-seconds the pipelines cost so far in this stage (disk,
    /// compile), fitted to its counts.
    live: Option<(f64, f64)>,
    shown: Option<(f64, f64)>,
}

impl Countdown {
    pub(super) fn new(costs: Costs, plan: Plan) -> Countdown {
        let mut c = Countdown {
            costs,
            plan,
            shaders: Stage::default(),
            pipelines: Stage::default(),
            first: None,
            new_before: 0,
            last_new: 0,
            fresh_share: None,
            read_at: None,
            live: None,
            shown: None,
        };
        c.shaders.done = plan.shaders.is_none();
        c.pipelines.done = plan.pipelines == 0;
        c
    }

    fn workers(&self) -> usize {
        self.plan.workers.max(1)
    }

    /// The shader stage's expected seconds, its start included.
    fn shaders_expected(&self) -> f64 {
        self.plan.shaders.map_or(0.0, |fresh| self.costs.start + self.costs.shader_stage(fresh, self.workers()))
    }

    /// The pipelines the passes are expected to compile.
    fn expected_new(&self) -> f64 {
        let all = self.plan.pipelines as f64;
        // New shaders make new host pipelines: their blobs on disk are another
        // translation's. A pipeline has two or three shaders, so its share of
        // new ones is larger than theirs.
        let by_shaders = match (self.fresh_share, self.plan.shaders) {
            (Some(share), _) => (share * 1.5).min(1.0),
            (None, Some(true)) => 1.0,
            _ => 0.0,
        };
        (self.plan.missing as f64).min(all).max(all * by_shaders)
    }

    /// The costs the pipeline stage goes by: this stage's fit once it has
    /// one, else this PC's.
    fn pipeline_costs(&self) -> (f64, f64) {
        self.live.unwrap_or((self.costs.disk, self.costs.compile))
    }

    /// The pipeline stage's expected seconds for `left` pipelines of which
    /// a share `new` is compiled.
    fn pipelines_for(&self, left: f64, new: f64) -> f64 {
        let (disk, compile) = self.pipeline_costs();
        left * (new * compile + (1.0 - new) * disk) / self.workers() as f64
    }

    fn pipelines_expected(&self) -> f64 {
        if self.plan.pipelines == 0 {
            return 0.0;
        }
        let all = self.plan.pipelines as f64;
        self.costs.start + self.pipelines_for(all, self.expected_new() / all)
    }

    /// The shader stage's process started at `now`.
    pub(super) fn shaders_began(&mut self, now: f64) {
        if self.plan.shaders.is_none() {
            self.plan.shaders = Some(false);
        }
        self.shaders.done = false;
        self.shaders.began.get_or_insert(now);
    }

    /// The shader stage is not needed (its mark covers this profile).
    pub(super) fn shaders_skipped(&mut self) {
        self.plan.shaders = None;
        self.shaders.done = true;
    }

    /// The shader stage's count at `now`: `read` of the game's bytes read,
    /// `cached` and `fresh` shaders so far of about `items` in all (the
    /// stage's last whole count here, `compile::StageEta`), with `workers`.
    ///
    /// The stage reads the game's whole install (44 to 58 GB) and finds
    /// most of its shaders at the end (a friend's PC on 2026-12-18: 64 at
    /// 42.8 of 57.7 GB), so neither count alone is its pace: the time left is
    /// the longest of the whole stage's time on this PC less the time run,
    /// the reading's pace for the bytes still to read, and once read, the
    /// pace of the shaders found since for those still to come.
    pub(super) fn shaders_count(&mut self, now: f64, read: f64, cached: usize, fresh: usize, items: usize, workers: usize) {
        self.shaders_began(now);
        if workers > 0 {
            self.plan.workers = workers;
        }
        let began = *self.shaders.counted.get_or_insert(now);
        // What the counts say of the kind: hundreds new where the plan had
        // the cache (a new translator), or thousands cached and none new.
        if fresh >= 200 {
            self.plan.shaders = Some(true);
        } else if fresh == 0 && cached >= 2_000 {
            self.plan.shaders = Some(false);
        }
        let body = self.costs.shader_stage(self.plan.shaders == Some(true), self.workers());
        let ran = (now - began).max(0.0);
        let read = read.clamp(0.0, 1.0);
        let planned = body - ran;
        let reading = if (0.05..0.98).contains(&read) && ran >= 5.0 { ran * (1.0 - read) / read } else { 0.0 };
        let found = cached + fresh;
        let translating = match self.read_at {
            None if read >= 0.98 => {
                self.read_at = Some((now, found));
                0.0
            }
            Some((at, then)) if now - at >= 5.0 && found >= then + 200 => {
                let pace = (found - then) as f64 / (now - at);
                items.saturating_sub(found) as f64 / pace
            }
            _ => 0.0,
        };
        let left = planned.max(reading).max(translating);
        self.shaders.left = Some((now, left.max(1.0)));
    }

    /// The shader stage finished at `now` with `cached` and `fresh` shaders:
    /// its time is this PC's for its kind, and its share of new shaders
    /// tells the pipelines' (unless `learn` is false: a run cut short).
    pub(super) fn shaders_done(&mut self, now: f64, cached: usize, fresh: usize, learn: bool) {
        self.shaders.done = true;
        let all = cached + fresh;
        if all > 0 {
            self.fresh_share = Some(fresh as f64 / all as f64);
        }
        if learn && all >= 100 && let Some(began) = self.shaders.counted.or(self.shaders.began) {
            let kind = usize::from(fresh > cached);
            let took = (now - began).max(1.0);
            self.costs.shaders[kind] = Some(self.costs.shaders[kind].map_or(took, |was| (was + took) / 2.0));
            if let (Some(start), Some(count)) = (self.shaders.began, self.shaders.counted) {
                self.costs.start = (self.costs.start + (count - start).max(0.5)) / 2.0;
            }
        }
    }

    /// A pipeline pass's process started at `now` (each pass's: one ended at
    /// the commit limit has another after it).
    pub(super) fn pass_began(&mut self, now: f64) {
        self.pipelines.done = false;
        self.pipelines.began = Some(now);
        self.pipelines.counted = None;
        self.first = None;
        self.new_before += std::mem::take(&mut self.last_new);
        // The time left of the work is kept; the new process's start comes on top.
        if let Some((at, left)) = self.pipelines.left {
            self.pipelines.left = Some((now, (left - (now - at)).max(1.0) + self.costs.start));
        }
    }

    /// The pass's count at `now`: `made` of `of`, of them `cached` from
    /// their blobs and `new` compiled (all since the pass's process began),
    /// with `workers`.
    pub(super) fn pipelines_count(&mut self, now: f64, made: u64, of: u64, cached: u64, new: u64, workers: usize) {
        if self.pipelines.began.is_none() {
            self.pass_began(now);
        }
        if workers > 0 {
            self.plan.workers = workers;
        }
        if of > 0 {
            self.plan.pipelines = of;
        }
        let counted = *self.pipelines.counted.get_or_insert(now);
        let (made0, cached0, new0) = *self.first.get_or_insert((made, cached, new));
        // A count lower than the first: another pass counting from 0, the
        // compiles of the one before kept.
        if made < made0 || cached < cached0 || new < new0 {
            self.new_before += self.last_new;
            self.last_new = 0;
            self.first = Some((made, cached, new));
            self.pipelines.counted = Some(now);
            return self.pipelines_count(now, made, of, cached, new, workers);
        }
        self.last_new = new;
        let (nc, nn) = ((cached - cached0) as f64, (new - new0) as f64);
        let ran = (now - counted).max(0.0);
        // This stage's own costs: this PC's, scaled so that its counts at
        // them take the worker-seconds the stage has taken, each kind by its
        // share of the time (as `compile::StageEta` learns its two).
        let (mut disk, mut compile) = (self.costs.disk, self.costs.compile);
        let spent = ran * self.workers() as f64;
        let expected = nc * disk + nn * compile;
        if nc + nn >= 200.0 && ran >= 5.0 && expected > 0.0 {
            let ratio = (spent / expected).clamp(0.05, 20.0);
            let (wd, wc) = (nc * disk / expected, nn * compile / expected);
            disk *= 1.0 + wd * (ratio - 1.0);
            compile *= 1.0 + wc * (ratio - 1.0);
            self.live = Some((disk.max(1e-6), compile.max(1e-4)));
        }
        // The compiles still to come: the plan's less those done (the
        // pipelines without a blob come in any order, often last), or the
        // counts' share where it is larger (blobs on disk that the driver
        // would not take, another translation's) once they are enough to say.
        let left = of.saturating_sub(made) as f64;
        let planned = (self.expected_new() - (self.new_before + new) as f64).max(0.0);
        let seen = nc + nn;
        let counted_share = if seen >= PRIOR_WEIGHT { nn / seen } else { 0.0 };
        let compiles = planned.max(counted_share * left).min(left);
        let share = if left > 0.0 { compiles / left } else { 0.0 };
        self.pipelines.left = Some((now, self.pipelines_for(left, share).max(1.0)));
    }

    /// The pipelines need no pass (its mark covers them).
    pub(super) fn pipelines_skipped(&mut self) {
        self.plan.pipelines = 0;
        self.pipelines.done = true;
    }

    /// The passes finished: this stage's costs are this PC's (unless
    /// `learn` is false).
    pub(super) fn pipelines_done(&mut self, learn: bool) {
        self.pipelines.done = true;
        if learn && let Some((disk, compile)) = self.live {
            // Half way to this run's: one odd run moves them only so far.
            self.costs.disk = (self.costs.disk + disk) / 2.0;
            self.costs.compile = (self.costs.compile + compile) / 2.0;
        }
        if learn && let (Some(began), Some(counted)) = (self.pipelines.began, self.pipelines.counted) {
            self.costs.start = (self.costs.start + (counted - began).max(0.5)) / 2.0;
        }
    }

    /// Seconds left of all of it at `now`, as worked out (not smoothed).
    pub(super) fn left(&self, now: f64) -> f64 {
        let shaders = self.shaders.left_at(now, self.shaders_expected());
        let pipelines = self.pipelines.left_at(now, self.pipelines_expected());
        shaders + pipelines
    }

    /// Seconds left at `now` as the bar goes by them (`window::kit`), `None`
    /// with nothing left. A stage that is over its time is taken to need a
    /// quarter more of what it has run since it last said anything: its own
    /// time left stays at a second then, and the bar would run to its end.
    pub(super) fn left_for_bar(&self, now: f64) -> Option<f64> {
        if self.shaders.done && self.pipelines.done {
            return None;
        }
        let more = |s: &Stage| match s.left.map(|(at, _)| at).or(s.began) {
            Some(since) if !s.done => (now - since).max(0.0) / 4.0,
            _ => 0.0,
        };
        let shaders = self.shaders.left_at(now, self.shaders_expected()).max(more(&self.shaders));
        let pipelines = self.pipelines.left_at(now, self.pipelines_expected()).max(more(&self.pipelines));
        Some((shaders + pipelines).max(1.0))
    }

    /// The seconds to show at `now` ([`smooth`]), `None` with nothing left.
    pub(super) fn shown(&mut self, now: f64) -> Option<u64> {
        if self.shaders.done && self.pipelines.done {
            return None;
        }
        let secs = smooth(self.shown, now, self.left(now));
        self.shown = Some((now, secs));
        Some(secs.round().max(1.0) as u64)
    }
}

/// What to show at `now` for a time left of `target`, `shown` the last
/// `(when, seconds)` shown:
///
/// - it counts down a second a second;
/// - a target below the count brings it down over about ten seconds;
/// - one above slows the count (to a quarter at most), never raising it;
/// - one far above (a third more and 20 s) is a real surprise, shown at once.
pub(super) fn smooth(shown: Option<(f64, f64)>, now: f64, target: f64) -> f64 {
    let Some((at, was)) = shown else { return target };
    let dt = (now - at).max(0.0);
    let counted = (was - dt).max(0.0);
    if target > counted * 1.3 + 20.0 {
        return target;
    }
    if target >= counted {
        let pace = if target > 0.0 { (counted / target).clamp(0.25, 1.0) } else { 1.0 };
        return (was - dt * pace).max(0.0);
    }
    let gap = counted - target;
    counted - gap * (dt / 10.0).min(1.0)
}

/// The countdown of the Play under way, with its clock and file.
static NOW: Mutex<Option<(Instant, Option<PathBuf>, Countdown)>> = Mutex::new(None);

/// This PC's costs kept in `own` (CMAC's folder).
pub(super) fn costs(own: &Path) -> Costs {
    Costs::parse(&std::fs::read_to_string(own.join(FILE)).unwrap_or_default())
}

/// Begins a countdown for `plan`, its costs kept in `own`, unless one is
/// under way (a stage of the same Play started it).
pub(super) fn begin(own: &Path, plan: Plan) {
    let mut now = NOW.lock().unwrap_or_else(|e| e.into_inner());
    if now.is_none() {
        *now = Some((Instant::now(), Some(own.join(FILE)), Countdown::new(costs(own), plan)));
    }
}

/// `f` with the countdown under way and its clock's seconds, if there is one.
pub(super) fn with<R>(f: impl FnOnce(&mut Countdown, f64) -> R) -> Option<R> {
    let mut now = NOW.lock().unwrap_or_else(|e| e.into_inner());
    let (began, _, countdown) = now.as_mut()?;
    let secs = began.elapsed().as_secs_f64();
    Some(f(countdown, secs))
}

/// The time left of the countdown under way in words for the bar, `None`
/// without one.
pub(super) fn text() -> Option<String> {
    with(|c, now| c.shown(now)).flatten().map(|secs| super::compile::time_left(Some(secs)))
}

/// The time left of the countdown under way for the bar's own pace
/// ([`Countdown::left_for_bar`]), `None` without one.
pub(super) fn left() -> Option<f32> {
    with(|c, now| c.left_for_bar(now)).flatten().map(|secs| secs as f32)
}

/// Ends the countdown under way, keeping the costs it learnt.
pub(super) fn end() {
    let ended = NOW.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((_, Some(file), countdown)) = ended
        && countdown.costs != Costs::parse(&std::fs::read_to_string(&file).unwrap_or_default())
    {
        let _ = std::fs::write(file, countdown.costs.text());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `c` a second at a time from `from` to `to` with `count(second)`
    /// at each; what it showed each second.
    fn run(c: &mut Countdown, from: u64, to: u64, mut count: impl FnMut(&mut Countdown, f64)) -> Vec<u64> {
        (from..=to)
            .map(|s| {
                let now = s as f64;
                count(c, now);
                c.shown(now).unwrap_or(0)
            })
            .collect()
    }

    /// Never up between two seconds, but for a real surprise.
    fn counts_down(shown: &[u64]) {
        for pair in shown.windows(2) {
            assert!(pair[1] <= pair[0], "went up from {} to {}", pair[0], pair[1]);
        }
    }

    #[test]
    fn the_whole_time_is_known_before_anything_runs() {
        // A first run on the reference PC: new shaders, 84,000 pipelines, none of them on disk.
        let plan = Plan { shaders: Some(true), pipelines: 84_000, missing: 84_000, workers: 12 };
        let c = Countdown::new(Costs::default(), plan);
        let expected = START + SHADERS_FRESH + START + 84_000.0 * PIPELINE_COMPILE / 12.0;
        assert!((c.left(0.0) - expected).abs() < 1.0, "{} against {expected}", c.left(0.0));
        // A new launcher whose translator did not change: the shaders from the
        // cache, the pipelines from their blobs.
        let plan = Plan { shaders: Some(false), pipelines: 84_000, missing: 0, workers: 12 };
        let c = Countdown::new(Costs::default(), plan);
        let expected = START + SHADERS_CACHED + START + 84_000.0 * PIPELINE_DISK / 12.0;
        assert!((c.left(0.0) - expected).abs() < 1.0, "{} against {expected}", c.left(0.0));
        // Prepared before: nothing.
        let mut c = Countdown::new(Costs::default(), Plan { workers: 12, ..Plan::default() });
        assert_eq!(c.left(0.0), 0.0);
        assert_eq!(c.shown(0.0), None);
    }

    #[test]
    fn half_the_workers_take_twice_as_long() {
        let plan = |workers| Plan { shaders: Some(true), pipelines: 10_000, missing: 10_000, workers };
        let (a, b) = (Countdown::new(Costs::default(), plan(12)), Countdown::new(Costs::default(), plan(6)));
        let work = |c: &Countdown| c.left(0.0) - 2.0 * START;
        assert!((work(&b) / work(&a) - 2.0).abs() < 1e-9);
    }

    /// The case the owner saw (2026-12-18): a shader stage whose reading
    /// is done at 20 s and whose shaders come after it for a minute and a
    /// half, then the pipelines. The time is near the truth from the first
    /// second, and counts down throughout.
    #[test]
    fn a_shader_stage_and_its_pipelines_count_down_as_one() {
        let plan = Plan { shaders: Some(true), pipelines: 60_000, missing: 0, workers: 12 };
        let mut c = Countdown::new(Costs::default(), plan);
        // A new translator: the shader stage 8 s to start, then 120 s, its
        // bytes read in 20 s, 20,000 shaders all new, most after the reading.
        // The pipelines: 8 s to start, then 60,000, all compiled (their blobs
        // on disk are the old translation's), at the reference's costs.
        let new = 60_000.0;
        let pipeline_work = (new * PIPELINE_COMPILE + (60_000.0 - new) * PIPELINE_DISK) / 12.0;
        let shaders_end = 128.0;
        let end = shaders_end + START + pipeline_work;
        c.shaders_began(0.0);
        let shown = run(&mut c, 0, end as u64 + 5, |c, now| {
            if (8.0..shaders_end).contains(&now) {
                let read = if now < 28.0 { (now - 8.0) / 20.0 } else { 1.0 };
                let found = if now < 28.0 { (now - 8.0) * 10.0 } else { 200.0 + (now - 28.0) / 100.0 * 19_800.0 };
                c.shaders_count(now, read, 0, found as usize, 20_000, 12);
            } else if (shaders_end..shaders_end + 1.0).contains(&now) {
                c.shaders_done(now, 0, 20_000, true);
                c.pass_began(now);
            } else if now >= shaders_end + START && now < end {
                let done = (now - shaders_end - START) / pipeline_work;
                let made = (done * 60_000.0) as u64;
                let compiled = ((done * new) as u64).min(made);
                c.pipelines_count(now, made, 60_000, made - compiled, compiled, 12);
            } else if now >= end && !c.pipelines.done {
                c.pipelines_done(true);
            }
        });
        counts_down(&shown[..end as usize]);
        for (s, &said) in shown.iter().enumerate().take(end as usize) {
            let truth = end - s as f64;
            assert!((said as f64 - truth).abs() <= truth * 0.35 + 15.0, "at {s} s: {said} against {truth}");
        }
    }

    /// Shaders found new where the plan had them from the cache (a new
    /// translator, the launcher could not tell): the time goes up at once,
    /// to about the truth, and counts down from there.
    #[test]
    fn new_shaders_where_the_cache_was_expected_are_said_at_once() {
        let plan = Plan { shaders: Some(false), pipelines: 30_000, missing: 0, workers: 12 };
        let mut c = Countdown::new(Costs::default(), plan);
        c.shaders_began(0.0);
        let before = run(&mut c, 0, 9, |_, _| {});
        c.shaders_count(10.0, 0.05, 50, 400, 25_753, 12);
        let after = c.shown(10.0).unwrap();
        assert!(after as f64 > before[9] as f64 * 1.3, "{after} after {}", before[9]);
        // The pipelines are taken as compiled now: their blobs are another translation's.
        assert!(c.expected_new() >= 30_000.0 * 0.99);
    }

    /// Pipelines from disk at first, compiles later: the plan's share of new
    /// ones holds the time near the truth until the counts tell.
    #[test]
    fn a_pass_is_timed_by_the_kinds_left() {
        let plan = Plan { shaders: None, pipelines: 50_000, missing: 5_000, workers: 10 };
        let mut c = Countdown::new(Costs::default(), plan);
        c.pass_began(0.0);
        // 45,000 from disk at 1,250 a second, then 5,000 compiled at 9 a second.
        let disk_secs = 36.0;
        let end = START + disk_secs + 5_000.0 / 9.0;
        let shown = run(&mut c, 0, end as u64 - 1, |c, now| {
            if now < START {
                return;
            }
            let t = now - START;
            let (cached, new) = if t < disk_secs { ((t * 1_250.0) as u64, 0) } else { (45_000, ((t - disk_secs) * 9.0) as u64) };
            c.pipelines_count(now, cached + new, 50_000, cached, new, 10);
        });
        counts_down(&shown);
        for (s, &said) in shown.iter().enumerate().skip(START as usize) {
            let truth = end - s as f64;
            assert!((said as f64 - truth).abs() <= truth * 0.4 + 20.0, "at {s} s: {said} against {truth}");
        }
    }

    #[test]
    fn a_second_pass_adds_its_start_and_goes_on_from_its_counts() {
        let plan = Plan { shaders: None, pipelines: 20_000, missing: 20_000, workers: 8 };
        let mut c = Countdown::new(Costs::default(), plan);
        c.pass_began(0.0);
        c.pipelines_count(10.0, 1_000, 20_000, 0, 1_000, 8);
        let before = c.left(10.0);
        c.pass_began(11.0);
        let after = c.left(11.0);
        assert!((after - (before - 1.0 + c.costs.start)).abs() < 1.0, "{after} after {before}");
        // Its counts start from 0 again.
        c.pipelines_count(20.0, 0, 20_000, 0, 0, 8);
        c.pipelines_count(30.0, 500, 20_000, 0, 500, 8);
        assert!(c.left(30.0) > 0.0);
    }

    #[test]
    fn smoothing_counts_down_and_rises_only_for_a_surprise() {
        assert_eq!(smooth(None, 0.0, 100.0), 100.0);
        // A second a second.
        assert_eq!(smooth(Some((0.0, 100.0)), 1.0, 99.0), 99.0);
        // Faster: down over ten seconds.
        let s = smooth(Some((0.0, 100.0)), 1.0, 50.0);
        assert!(s < 99.0 && s > 50.0, "{s}");
        // Slower: the count slows, never rises.
        let s = smooth(Some((0.0, 100.0)), 1.0, 110.0);
        assert!(s < 100.0 && s > 99.0, "{s}");
        // A surprise: at once.
        assert_eq!(smooth(Some((0.0, 100.0)), 1.0, 300.0), 300.0);
    }

    #[test]
    fn costs_are_kept_and_read_back_within_reason() {
        let costs = Costs { shaders: [Some(42.0), None], disk: 0.004, compile: 0.7, start: 6.0 };
        assert_eq!(Costs::parse(&costs.text()), costs);
        let odd = Costs::parse("shaders_fresh 0\ndisk -1\ncompile x\nstart 9000\njunk\n");
        assert_eq!(odd, Costs::default());
        // Learnt from a finished run, the reference's no longer stands.
        let plan = Plan { shaders: Some(true), pipelines: 0, missing: 0, workers: 12 };
        let mut c = Countdown::new(Costs::default(), plan);
        c.shaders_began(0.0);
        c.shaders_count(5.0, 0.5, 100, 900, 1_000, 12);
        c.shaders_done(95.0, 100, 900, true);
        assert_eq!(c.costs.shaders[1], Some(90.0));
        // A run cut short teaches nothing.
        let mut d = Countdown::new(Costs::default(), plan);
        d.shaders_began(0.0);
        d.shaders_done(3.0, 10, 10, false);
        assert_eq!(d.costs, Costs::default());
    }

    #[test]
    fn the_countdown_under_way_is_shared_and_ended() {
        let tmp = tempfile::tempdir().unwrap();
        end();
        begin(tmp.path(), Plan { shaders: Some(false), pipelines: 1_000, missing: 0, workers: 4 });
        // A second begin of the same Play keeps the first.
        begin(tmp.path(), Plan::default());
        assert_eq!(with(|c, _| c.plan.pipelines), Some(1_000));
        assert!(text().is_some_and(|t| t.contains("left")));
        with(|c, now| {
            c.shaders_began(now);
            c.shaders_count(now + 1.0, 0.5, 2_500, 0, 2_500, 4);
            c.shaders_done(now + 40.0, 2_500, 0, true);
        });
        end();
        assert_eq!(with(|c, _| c.plan.pipelines), None);
        assert!(costs(tmp.path()).shaders[0].is_some(), "learnt and kept");
    }
}
