//! The lows toolkit's analysis (design D04, 2026-12-22): every counted frame
//! over 18.2 ms (55 fps) and over 20.0 ms (the 50 fps fallback) counted, the
//! slow frames labelled with one of seven classes, and each class's share of
//! the 1% and the 0.1% lows.
//!
//! The hitch detector ([`super::hitch`]) explains frames of 50 ms or more;
//! the frames from 18.2 to 50 ms decide the lows and nothing labelled them.
//! This module reuses the hitch scoring ([`hitch::score`]) with a capped
//! reference (the lower of the typical frame and 15.5 ms) so a uniformly slow
//! stretch still has an excess to explain, and splits the waits (fences,
//! locks, the memory sweep, the rest) out of our line's work as their own
//! class. `HITCH_MS` stays 50: no older verdict changes.
//!
//! Which frames are labelled: every frame of 50 ms or more, every frame in the
//! 1% lows (at or over the 99th-percentile frame, so the 1% and 0.1% shares
//! are exact), and one in [`SAMPLE_EVERY`] of the remaining frames over
//! 18.2 ms (by ordinal among them), weighted so the estimate covers them all.
//!
//! Detectors: `slow_frames` (557), `lows_by_class` (558), `fallback_50`
//! (559), `slow_captures` (560, events 674-676 of the GPU crate's `lows`),
//! `slow_streaks` (561, with event 678 when present). No switch: it reads
//! only frame columns every run records.

use super::hitch::{self, Cause};
use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, EventKind, EventRec, FrameRec};

/// 55 fps: frames over this (ms) are slow.
pub const SLOW_MS: f64 = 18.2;
/// 50 fps (the user's fallback call).
pub const FALLBACK_MS: f64 = 20.0;
/// Frames this long (ms) or longer are labelled in full (the hitch rule's length).
pub const FULL_MS: f64 = hitch::HITCH_MS;
/// [`SLOW_MS`] in µs; "over" is strictly greater, as the engine counts.
pub const SLOW_US: u64 = 18_200;
/// [`FALLBACK_MS`] in µs (strictly greater).
pub const FALLBACK_US: u64 = 20_000;
/// [`FULL_MS`] in µs (at or over).
pub const FULL_US: u64 = 50_000;
/// One in this many of the slow frames outside the lows and under 50 ms is labelled.
pub const SAMPLE_EVERY: usize = 20;
/// The reference a slow frame's excess is measured from: the lower of the
/// typical frame and this (15.5 ms, 85% of 18.2).
const REF_CAP_US: u64 = 15_500;
/// Scores explaining less than this share of the excess fall to the level rules.
const EXPLAINED_MIN: f64 = 0.25;
/// The typical frame's weight of a new frame (as the hitch rule's).
const TYPICAL_ALPHA: f64 = 0.05;
/// Most labels cited as steps.
const STEPS: usize = 8;
/// A stretch: a window of this many counted frames …
const STRETCH_WINDOW: usize = 60;

/// The seven classes of a slow frame (plan v3, 6b).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SlowClass {
    CardLong = 1,
    LineLong = 2,
    GameThreadLong = 3,
    Waiting = 4,
    Compile = 5,
    Streaming = 6,
    System = 7,
}

impl SlowClass {
    pub const ALL: [SlowClass; 7] = [
        SlowClass::CardLong,
        SlowClass::LineLong,
        SlowClass::GameThreadLong,
        SlowClass::Waiting,
        SlowClass::Compile,
        SlowClass::Streaming,
        SlowClass::System,
    ];

    /// Snake-case, for keys and JSON.
    pub fn name(self) -> &'static str {
        match self {
            SlowClass::CardLong => "card_long",
            SlowClass::LineLong => "line_long",
            SlowClass::GameThreadLong => "game_thread_long",
            SlowClass::Waiting => "waiting",
            SlowClass::Compile => "shader_compile",
            SlowClass::Streaming => "streaming_memory",
            SlowClass::System => "system",
        }
    }

    /// For people ("Card-long").
    pub fn title(self) -> &'static str {
        match self {
            SlowClass::CardLong => "Card-long",
            SlowClass::LineLong => "Line-long",
            SlowClass::GameThreadLong => "Game-thread-long",
            SlowClass::Waiting => "Waiting",
            SlowClass::Compile => "Shader compile",
            SlowClass::Streaming => "Streaming/memory",
            SlowClass::System => "System",
        }
    }

    /// What it looks like.
    pub fn words(self) -> &'static str {
        match self {
            SlowClass::CardLong => "the card took longer than the frame budget (card time over 18.2 ms or 90% of the frame)",
            SlowClass::LineLong => "our command line's own work grew (recording, translating, the title inside our calls; or the line behind, the title held at presents)",
            SlowClass::GameThreadLong => "the title's own threads took longer (main/render thread CPU, off CPU, presents asked late)",
            SlowClass::Waiting => "our threads waited (fences, locks, the memory sweep, other waits) rather than worked",
            SlowClass::Compile => "shaders or pipelines were being compiled",
            SlowClass::Streaming => "paging and streaming (pager commits, storage faults, RAM steps, DirectStorage starved)",
            SlowClass::System => "none of the above: the system (Windows, the driver, the process stalled) or not explained by the counters",
        }
    }

    /// The fixes by class (verdict `next`).
    pub fn fixes(self) -> &'static [&'static str] {
        match self {
            SlowClass::CardLong => &[
                "Card time at these frames: MUD_CARD_TIMING=1 then card_spike_passes; MUD_LOWS_CAPTURE=4 forces a pass dump for slow frames that are no card spike",
                "Cut the steady card cost at the spots (RT, the upscaler's input, passes that grew); an RGP capture (MUD_LOWS_RGP=1, standing runs only) shows the passes",
            ],
            SlowClass::LineLong => &[
                "Our line's work at these frames: the line verdicts (line_parts, line_budget) and the worst frames' rows",
                "Move work off the frame thread or make it cheaper (translation caches, recording)",
            ],
            SlowClass::GameThreadLong => &[
                "The title's threads: check CPU contention (other programs, E-cores, the run's conditions) and the title's job waits",
                "MUD_LOCK_HOLDS=1 shows whether one of our locks kept the title's threads waiting",
            ],
            SlowClass::Waiting => &[
                "Which wait grew: wait_fence_us, wait_lock_us, wait_memory_us, wait_other_us around these frames",
                "Replace the wait by finishing the work earlier (hook the completion) rather than waiting longer",
            ],
            SlowClass::Compile => &[
                "Warm the pipeline cache over this area and run it again: the second run should not be slow here",
                "MUD_PIPELINE_BLOBS=1 keeps each pipeline in its own file",
            ],
            SlowClass::Streaming => &[
                "pager_commits, storage_faults and ds_queued around these frames; a RAM step means the title streamed in",
                "Spend memory for speed: keep more resident (the memory verdicts say where it went)",
            ],
            SlowClass::System => &[
                "Look at the system around these frames: the process_stall verdict, the run's conditions, other processes",
                "Record with PresentMon beside the run: its CPU-busy/GPU-busy split names what the counters do not",
            ],
        }
    }

    pub fn from_code(c: u64) -> Option<SlowClass> {
        SlowClass::ALL.iter().copied().find(|k| *k as u64 == c)
    }
}

/// How a label was decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// A score stood out over the frames before (as the hitch's).
    Step,
    /// Nothing stood out: by the frame's absolute shares.
    Level,
}

impl How {
    pub fn name(self) -> &'static str {
        match self {
            How::Step => "step",
            How::Level => "level",
        }
    }
}

/// One labelled slow frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    /// Its place in the view's frames.
    pub index: usize,
    pub frame: u64,
    pub us: u64,
    pub frame_us: u64,
    pub class: SlowClass,
    /// The class's share of the scores (step) or of the frame (level), 0 to 1.
    pub share: f32,
    pub confidence: f32,
    pub how: How,
    /// How many slow frames this label stands for (1, or about
    /// [`SAMPLE_EVERY`] for a sampled one).
    pub weight: f64,
    pub in_low1: bool,
    pub in_low01: bool,
    /// What stood out, in words (the hitch scoring's parts).
    pub parts: Vec<String>,
}

impl Label {
    /// "frame 812 24.0 ms: Card-long 71% (step) — card 23.0 ms (+14.0)".
    pub fn text(&self) -> String {
        let mut s = format!(
            "frame {} {:.1} ms: {} {:.0}% ({})",
            self.frame,
            self.frame_us as f64 / 1e3,
            self.class.title(),
            self.share * 100.0,
            self.how.name()
        );
        if !self.parts.is_empty() {
            s.push_str(" — ");
            s.push_str(&self.parts.join(", "));
        }
        s
    }
}

/// One class's numbers.
#[derive(Clone, Debug, PartialEq)]
pub struct ClassRow {
    pub class: SlowClass,
    /// Estimated frames over 18.2 ms (weighted).
    pub frames_est: f64,
    /// Estimated ms over the 18.2 ms budget (weighted): what ranks classes.
    pub over_ms_est: f64,
    /// Frames in the 1% lows (exact).
    pub low1: u32,
    /// Frames in the 0.1% lows (exact).
    pub low01: u32,
    /// Its worst frames (frame numbers, worst first, at most 8).
    pub worst: Vec<u64>,
    /// Of its labels, how many were decided by the step rule.
    pub step: u32,
    pub labels: u32,
}

/// The run's slow frames and lows by class.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lows {
    /// Counted frames (the report's counted frames).
    pub counted: u64,
    pub over_18_2: u64,
    pub over_20: u64,
    pub over_50: u64,
    /// µs of the counted frames (for rates).
    pub total_us: u64,
    pub p99_us: u64,
    pub p999_us: u64,
    /// Frames at or over the 99th / 99.9th percentile.
    pub low1_n: u32,
    pub low01_n: u32,
    /// larp's form of the 1% low: the mean of the slowest 1% of frames, as fps.
    pub low1_mean_fps: f64,
    pub labelled: u32,
    /// Of the labels, the sampled ones (1 in [`SAMPLE_EVERY`]).
    pub sampled: u32,
    /// By `over_ms_est`, most first.
    pub rows: Vec<ClassRow>,
    /// In time order.
    pub labels: Vec<Label>,
}

impl Lows {
    fn pct(&self, n: u64) -> f64 {
        if self.counted == 0 { 0.0 } else { n as f64 * 100.0 / self.counted as f64 }
    }

    pub fn over_18_2_pct(&self) -> f64 {
        self.pct(self.over_18_2)
    }

    pub fn over_20_pct(&self) -> f64 {
        self.pct(self.over_20)
    }

    /// The 1% low (the 99th-percentile frame), fps.
    pub fn low1_fps(&self) -> f64 {
        fps(self.p99_us)
    }

    /// The 0.1% low (the 99.9th-percentile frame), fps.
    pub fn low01_fps(&self) -> f64 {
        fps(self.p999_us)
    }

    /// The class with the most frames in the 0.1% lows (`None` without labels).
    pub fn low01_top(&self) -> Option<SlowClass> {
        self.rows.iter().filter(|r| r.low01 > 0).max_by(|a, b| a.low01.cmp(&b.low01).then(b.class.cmp(&a.class))).map(|r| r.class)
    }

    /// The row of a class.
    pub fn row(&self, class: SlowClass) -> Option<&ClassRow> {
        self.rows.iter().find(|r| r.class == class)
    }

    /// Weighted ms over budget, all classes.
    pub fn over_ms_total(&self) -> f64 {
        self.rows.iter().map(|r| r.over_ms_est).sum()
    }
}

fn fps(us: u64) -> f64 {
    if us == 0 { 0.0 } else { 1e6 / us as f64 }
}

fn ms(us: u64) -> f64 {
    us as f64 / 1e3
}

/// The percentile the report's summary uses (the same function, so the
/// numbers match its line).
pub(crate) fn percentile(sorted: &[u64], q: f64) -> u64 {
    crate::report::at(sorted, q)
}

/// The counted frames' places and the typical frame (µs) before each: a
/// running mean not moved by frames of 50 ms or more.
fn walk(frames: &[FrameRec]) -> Vec<(usize, u64)> {
    let mask = crate::report::counted_mask(frames);
    let mut typical = 0.0f64;
    let mut out = Vec::new();
    for (i, f) in frames.iter().enumerate() {
        if !mask[i] {
            continue;
        }
        let us = f.get(Col::FrameUs);
        out.push((i, (typical * 1e3).round() as u64));
        if us < FULL_US {
            let m = us as f64 / 1e3;
            typical = if typical > 0.0 { typical + (m - typical) * TYPICAL_ALPHA } else { m };
        }
    }
    out
}

/// The hitch rule's set (left out of the baselines, as `hitch::attribute` does).
fn hitch_mask(frames: &[FrameRec]) -> Vec<bool> {
    let mut is_h = vec![false; frames.len()];
    for (i, _) in hitch::find(frames) {
        is_h[i] = true;
    }
    is_h
}

/// Labels one frame (weight and lows flags left for the caller).
fn label(frames: &[FrameRec], index: usize, typical_us: u64, is_h: &[bool], events: &[EventRec]) -> Label {
    let f = &frames[index];
    let reference = if typical_us == 0 { REF_CAP_US } else { typical_us.min(REF_CAP_US) };
    let h = hitch::score(frames, index, reference, is_h, events);
    let frame_us = f.get(Col::FrameUs);
    let excess = frame_us.saturating_sub(reference).max(1);
    let card_us = f.get(Col::CardUs);
    let bound = h.card_bound || card_us >= SLOW_US;
    // (Card-bound: the card explains the whole excess. A card time over
    // 18.2 ms alone explains its own time over the reference: checked on a
    // real drive, a 572 ms frame with 63 ms of card time and 367 ms of our
    // line's work read Card-long when any card over 18.2 ms took it all.)
    let card = if h.card_bound {
        excess
    } else if card_us >= SLOW_US {
        h.card_over.max(card_us - reference)
    } else {
        h.card_over
    };
    let w = h.waits;
    let waiting = if bound { 0 } else { w.fence } + w.lock + w.memory + w.other;
    let line = h.line_work + w.queue;
    let game = h.scores[0];
    let streaming = h.scores[3];
    let compile = h.scores[4];
    // (Card first: it wins a tie.)
    let classes = [
        SlowClass::CardLong,
        SlowClass::LineLong,
        SlowClass::GameThreadLong,
        SlowClass::Waiting,
        SlowClass::Compile,
        SlowClass::Streaming,
    ];
    let scores = [card, line, game, waiting, compile, streaming].map(|s| s.min(excess));
    let sum: u64 = scores.iter().sum();
    let mut best = 0;
    for (k, s) in scores.iter().enumerate().skip(1) {
        if *s > scores[best] {
            best = k;
        }
    }
    let explained = (sum as f64 / excess as f64).min(1.0);
    let (class, share, confidence, how) = if h.cause == Cause::Stall {
        (SlowClass::System, 1.0, h.confidence, How::Step)
    } else if sum > 0 && explained >= EXPLAINED_MIN {
        let share = scores[best] as f64 / sum as f64;
        (classes[best], share as f32, (share * explained) as f32, How::Step)
    } else {
        let (class, share) = level(f);
        let conf = if class == SlowClass::System { 0.2 } else { (0.5 * share).min(1.0) as f32 };
        (class, share as f32, conf, How::Level)
    };
    Label {
        index,
        frame: f.frame(),
        us: f.time_us(),
        frame_us,
        class,
        share,
        confidence,
        how,
        weight: 1.0,
        in_low1: false,
        in_low01: false,
        parts: h.parts,
    }
}

/// The level rules: by absolute share of the frame (nothing stood out over
/// the frames before). The class and its share of the frame.
fn level(f: &FrameRec) -> (SlowClass, f64) {
    let fus = f.get(Col::FrameUs).max(1) as f64;
    let card = f.get(Col::CardUs);
    let game = f.get(Col::TitleMainCpuUs).max(f.get(Col::TitleRenderCpuUs)) + f.get(Col::TitleOffCpuUs);
    let line = f.get(Col::LineWorkUs) + f.get(Col::WaitQueueUs);
    let waits = f.get(Col::WaitFenceUs) + f.get(Col::WaitLockUs) + f.get(Col::WaitMemoryUs) + f.get(Col::WaitOtherUs);
    let s = |v: u64| (v as f64 / fus).min(1.0);
    if s(card) >= 0.9 || card >= SLOW_US {
        (SlowClass::CardLong, s(card))
    } else if s(game) >= 0.8 {
        (SlowClass::GameThreadLong, s(game))
    } else if s(line) >= 0.5 {
        (SlowClass::LineLong, s(line))
    } else if s(waits) >= 0.5 {
        (SlowClass::Waiting, s(waits))
    } else {
        (SlowClass::System, 0.0)
    }
}

/// The run's slow frames, labels and lows by class (computed once per call).
pub fn lows(view: &View<'_>) -> Lows {
    let frames = view.frames;
    let walked = walk(frames);
    if walked.is_empty() {
        return Lows::default();
    }
    let mut times: Vec<u64> = walked.iter().map(|(i, _)| frames[*i].get(Col::FrameUs)).collect();
    let total_us: u64 = times.iter().sum();
    let over_18_2 = times.iter().filter(|t| **t > SLOW_US).count() as u64;
    let over_20 = times.iter().filter(|t| **t > FALLBACK_US).count() as u64;
    let over_50 = times.iter().filter(|t| **t >= FULL_US).count() as u64;
    times.sort_unstable();
    let p99_us = percentile(&times, 0.99);
    let p999_us = percentile(&times, 0.999);
    let slowest = (times.len() / 100).max(1);
    let slow_mean = times[times.len() - slowest..].iter().sum::<u64>() as f64 / slowest as f64;
    let low1_mean_fps = if slow_mean > 0.0 { 1e6 / slow_mean } else { 0.0 };

    // Which frames get a label: full (50 ms+ or in the 1% lows), the rest
    // over 18.2 ms sampled by ordinal.
    let full = |us: u64| us >= FULL_US || us >= p99_us;
    let rest: Vec<usize> = walked
        .iter()
        .enumerate()
        .filter(|(_, (i, _))| {
            let us = frames[*i].get(Col::FrameUs);
            us > SLOW_US && !full(us)
        })
        .map(|(k, _)| k)
        .collect();
    let sampled_n = rest.len().div_ceil(SAMPLE_EVERY);
    let weight = if sampled_n > 0 { rest.len() as f64 / sampled_n as f64 } else { 1.0 };
    let mut pick = vec![0.0f64; walked.len()];
    for (k, (i, _)) in walked.iter().enumerate() {
        if full(frames[*i].get(Col::FrameUs)) {
            pick[k] = 1.0;
        }
    }
    for (ord, k) in rest.iter().enumerate() {
        if ord % SAMPLE_EVERY == 0 {
            pick[*k] = weight;
        }
    }

    let is_h = hitch_mask(frames);
    let mut labels = Vec::new();
    let mut sampled = 0u32;
    for (k, (i, typical)) in walked.iter().enumerate() {
        if pick[k] == 0.0 {
            continue;
        }
        let us = frames[*i].get(Col::FrameUs);
        let mut l = label(frames, *i, *typical, &is_h, view.events);
        l.weight = pick[k];
        l.in_low1 = us >= p99_us;
        l.in_low01 = us >= p999_us;
        if !full(us) {
            sampled += 1;
        }
        labels.push(l);
    }

    let mut rows: Vec<ClassRow> = Vec::new();
    for l in &labels {
        let r = match rows.iter_mut().position(|r| r.class == l.class) {
            Some(p) => &mut rows[p],
            None => {
                rows.push(ClassRow { class: l.class, frames_est: 0.0, over_ms_est: 0.0, low1: 0, low01: 0, worst: Vec::new(), step: 0, labels: 0 });
                rows.last_mut().unwrap()
            }
        };
        if l.frame_us > SLOW_US {
            r.frames_est += l.weight;
            r.over_ms_est += l.weight * ms(l.frame_us - SLOW_US);
        }
        r.low1 += l.in_low1 as u32;
        r.low01 += l.in_low01 as u32;
        r.labels += 1;
        r.step += (l.how == How::Step) as u32;
    }
    for r in rows.iter_mut() {
        let mut own: Vec<&Label> = labels.iter().filter(|l| l.class == r.class).collect();
        own.sort_by_key(|l| std::cmp::Reverse(l.frame_us));
        r.worst = own.iter().take(STEPS).map(|l| l.frame).collect();
    }
    rows.sort_by(|a, b| b.over_ms_est.total_cmp(&a.over_ms_est).then(b.low1.cmp(&a.low1)).then(a.class.cmp(&b.class)));
    Lows {
        counted: walked.len() as u64,
        over_18_2,
        over_20,
        over_50,
        total_us,
        p99_us,
        p999_us,
        low1_n: labels.iter().filter(|l| l.in_low1).count() as u32,
        low01_n: labels.iter().filter(|l| l.in_low01).count() as u32,
        low1_mean_fps,
        labelled: labels.len() as u32,
        sampled,
        rows,
        labels,
    }
}

/// The class of each counted frame whose number is in `wanted` (one walk;
/// the A/B section's 0.1% lows per side). Frame numbers and classes, in
/// time order.
pub(crate) fn classes_of(view: &View<'_>, wanted: &std::collections::HashSet<u64>) -> Vec<(u64, SlowClass)> {
    if wanted.is_empty() {
        return Vec::new();
    }
    let frames = view.frames;
    let is_h = hitch_mask(frames);
    walk(frames)
        .into_iter()
        .filter(|(i, _)| wanted.contains(&frames[*i].frame()))
        .map(|(i, typical)| (frames[i].frame(), label(frames, i, typical, &is_h, view.events).class))
        .collect()
}

/// What a view is, for [`shared`]: its slices' places and lengths, their ends, its times.
type ViewKey = (usize, usize, usize, usize, u64, u64, u64, u64);

fn view_key(view: &View<'_>) -> ViewKey {
    (
        view.frames.as_ptr() as usize,
        view.frames.len(),
        view.events.as_ptr() as usize,
        view.events.len(),
        view.frames.first().map_or(0, |f| f.time_us()),
        view.frames.last().map_or(0, |f| f.time_us()),
        view.events.last().map_or(0, |e| e.id),
        // (The frame and card times summed: a view changed in place reads anew.)
        view.frames.iter().fold(0u64, |a, f| a.wrapping_add(f.get(Col::FrameUs)).wrapping_add(f.get(Col::CardUs) << 20)),
    )
}

thread_local! {
    static LAST: std::cell::RefCell<Option<(ViewKey, std::rc::Rc<Lows>)>> = const { std::cell::RefCell::new(None) };
}

/// [`lows`] of the view, computed once for the five detectors (they run one
/// after another on the same thread over the same view).
pub(crate) fn shared(view: &View<'_>) -> std::rc::Rc<Lows> {
    let key = view_key(view);
    if let Some(l) = LAST.with(|c| c.borrow().as_ref().filter(|(k, _)| *k == key).map(|(_, l)| l.clone())) {
        return l;
    }
    let l = std::rc::Rc::new(lows(view));
    LAST.with(|c| *c.borrow_mut() = Some((key, l.clone())));
    l
}

/// The label of the frame numbered `frame` (one of the lows' labels, or
/// labelled now); `None` when it is not a counted frame of the view.
fn label_of(view: &View<'_>, lows: &Lows, frame: u64) -> Option<Label> {
    if let Some(l) = lows.labels.iter().find(|l| l.frame == frame) {
        return Some(l.clone());
    }
    let frames = view.frames;
    let (i, typical) = walk(frames).into_iter().find(|(i, _)| frames[*i].frame() == frame)?;
    Some(label(frames, i, typical, &hitch_mask(frames), view.events))
}

/// Frames, times and the worst labels as steps (in time order).
fn fill(v: &mut Verdict, ls: &[&Label]) {
    v.frames = (ls.iter().map(|l| l.frame).min().unwrap_or(0), ls.iter().map(|l| l.frame).max().unwrap_or(0));
    v.us = (ls.iter().map(|l| l.us).min().unwrap_or(0), ls.iter().map(|l| l.us).max().unwrap_or(0));
    let mut worst: Vec<&&Label> = ls.iter().collect();
    worst.sort_by_key(|l| std::cmp::Reverse(l.frame_us));
    worst.truncate(STEPS);
    worst.sort_by_key(|l| l.us);
    v.steps = worst.iter().map(|l| Step { us: l.us, frame: l.frame, text: l.text() }).collect();
}

fn mean_conf(ls: &[&Label]) -> f32 {
    if ls.is_empty() {
        return 0.0;
    }
    ls.iter().map(|l| l.confidence).sum::<f32>() / ls.len() as f32
}

fn pct(n: u32, of: u32) -> f64 {
    if of == 0 { 0.0 } else { n as f64 * 100.0 / of as f64 }
}

/// Detector 557: the slow frames counted, the biggest class.
pub fn slow_frames(view: &View<'_>) -> Vec<Verdict> {
    let lw = shared(view);
    slow_frames_of(&lw)
}

fn slow_frames_of(lw: &Lows) -> Vec<Verdict> {
    if lw.over_18_2 == 0 {
        return Vec::new();
    }
    let total = lw.over_ms_total();
    let top = lw.rows.first();
    let sev = if lw.low01_fps() < 55.0 {
        Severity::Problem
    } else if lw.low1_fps() < 55.0 {
        Severity::Warning
    } else {
        Severity::Info
    };
    let mut v = Verdict::new(
        sev,
        format!(
            "{} frames over {SLOW_MS} ms ({:.2}%), {} over {FALLBACK_MS:.1} ms ({:.2}%), {} of {FULL_MS:.0} ms or more{}",
            lw.over_18_2,
            lw.over_18_2_pct(),
            lw.over_20,
            lw.over_20_pct(),
            lw.over_50,
            match top {
                Some(r) if total > 0.0 => format!("; the biggest class {}, {:.0}% of the time over {SLOW_MS} ms", r.class.title(), r.over_ms_est * 100.0 / total),
                _ => String::new(),
            }
        ),
    );
    v.what = format!(
        "{} counted frames; 1% low {:.1} fps ({:.1} fps as the mean of the slowest 1%), 0.1% low {:.1} fps; labelled {} ({} sampled 1 in {SAMPLE_EVERY}). By ms over budget: {}.",
        lw.counted,
        lw.low1_fps(),
        lw.low1_mean_fps,
        lw.low01_fps(),
        lw.labelled,
        lw.sampled,
        lw.rows.iter().map(|r| format!("{} {:.0} ms", r.class.name(), r.over_ms_est)).collect::<Vec<_>>().join(", ")
    );
    let all: Vec<&Label> = lw.labels.iter().filter(|l| l.frame_us > SLOW_US).collect();
    if let Some(r) = top {
        let own: Vec<&Label> = all.iter().copied().filter(|l| l.class == r.class).collect();
        v.cause = format!("{} ({:.0} of an estimated {:.0} slow frames)", r.class.words(), r.frames_est, lw.over_18_2 as f64);
        v.confidence = mean_conf(&own);
        v.next = r.class.fixes().iter().map(|s| s.to_string()).collect();
    }
    if lw.sampled > 0 && lw.sampled < 100 {
        v.missing.push(format!("only {} frames sampled outside the lows: the class shares of the rest are noisy", lw.sampled));
    }
    fill(&mut v, &all);
    v.key = "slow:summary".into();
    vec![v]
}

/// Detector 558: one verdict per class in the 1% lows, the most in the 0.1% lows first.
pub fn lows_by_class(view: &View<'_>) -> Vec<Verdict> {
    let lw = shared(view);
    lows_by_class_of(&lw)
}

fn lows_by_class_of(lw: &Lows) -> Vec<Verdict> {
    // (Only when the 1% low misses 55 fps: otherwise the lows are no problem.)
    if lw.p99_us <= SLOW_US {
        return Vec::new();
    }
    let mut rows: Vec<&ClassRow> = lw.rows.iter().filter(|r| r.low1 > 0).collect();
    rows.sort_by(|a, b| b.low01.cmp(&a.low01).then(b.low1.cmp(&a.low1)).then(a.class.cmp(&b.class)));
    let sev = if lw.low01_fps() < 55.0 { Severity::Warning } else { Severity::Info };
    rows.iter()
        .map(|r| {
            let mut v = Verdict::new(
                sev,
                format!(
                    "{}: {:.0}% of the 1% lows, {:.0}% of the 0.1% lows ({} of {} frames)",
                    r.class.title(),
                    pct(r.low1, lw.low1_n),
                    pct(r.low01, lw.low01_n),
                    r.low01,
                    lw.low01_n
                ),
            );
            let own: Vec<&Label> = lw.labels.iter().filter(|l| l.class == r.class && l.in_low1).collect();
            v.what = format!(
                "{} of the {} frames at or over the 1% low's {:.1} ms; est. {:.0} frames over {SLOW_MS} ms and {:.0} ms over budget in all; {} of {} labels by the step rule.",
                r.low1,
                lw.low1_n,
                ms(lw.p99_us),
                r.frames_est,
                r.over_ms_est,
                r.step,
                r.labels
            );
            v.cause = r.class.words().to_string();
            v.confidence = mean_conf(&own);
            v.next = r.class.fixes().iter().map(|s| s.to_string()).collect();
            fill(&mut v, &own);
            v.key = format!("slow:class:{}", r.class.name());
            v
        })
        .collect()
}

/// The 50 fps fallback in words: "passes 50 and 55", "passes 50, misses 55", "misses 50".
pub fn fallback_words(low01_fps: f64) -> &'static str {
    if low01_fps >= 55.0 {
        "passes 50 and 55"
    } else if low01_fps >= 50.0 {
        "passes 50, misses 55"
    } else {
        "misses 50"
    }
}

/// Detector 559: the lows against 50 fps (the user's fallback call).
pub fn fallback_50(view: &View<'_>) -> Vec<Verdict> {
    let lw = shared(view);
    fallback_50_of(&lw)
}

fn fallback_50_of(lw: &Lows) -> Vec<Verdict> {
    if lw.over_18_2 == 0 {
        return Vec::new();
    }
    let minutes = lw.total_us as f64 / 60e6;
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "for the 50 fps fallback call: 0.1% low {:.1} fps, {}",
            lw.low01_fps(),
            fallback_words(lw.low01_fps())
        ),
    );
    v.what = format!(
        "{} frames over {FALLBACK_MS:.1} ms ({:.2}%, {:.1} a minute); 1% low {:.1} fps, 0.1% low {:.1} fps against 50 fps.",
        lw.over_20,
        lw.over_20_pct(),
        if minutes > 0.0 { lw.over_20 as f64 / minutes } else { 0.0 },
        lw.low1_fps(),
        lw.low01_fps()
    );
    v.cause = "the 50 fps fallback is the user's call only; the goal stays 55 fps".into();
    v.confidence = 1.0;
    let over: Vec<&Label> = lw.labels.iter().filter(|l| l.frame_us > FALLBACK_US).collect();
    fill(&mut v, &over);
    v.key = "slow:fallback_50".into();
    vec![v]
}

/// The skip reasons of event 675.
fn skip_reason(r: u64) -> &'static str {
    match r {
        1 => "cooldown",
        2 => "limit reached",
        3 => "no streak",
        4 => "card not timed (taken without the pass dump)",
        _ => "unknown reason",
    }
}

/// Detector 560: the engine's spike-triggered captures (events 674-676).
pub fn slow_captures(view: &View<'_>) -> Vec<Verdict> {
    let taken: Vec<&EventRec> = view.events_of(EventKind::SlowCapture).collect();
    let skips: Vec<&EventRec> = view.events_of(EventKind::SlowCaptureSkip).collect();
    let rgp: Vec<&EventRec> = view.events_of(EventKind::RgpTrigger).collect();
    if taken.is_empty() && skips.is_empty() && rgp.is_empty() {
        return Vec::new();
    }
    let lw = shared(view);
    let mut by_reason: Vec<(u64, u32)> = Vec::new();
    for e in &skips {
        match by_reason.iter_mut().find(|r| r.0 == e.p[2]) {
            Some(r) => r.1 += 1,
            None => by_reason.push((e.p[2], 1)),
        }
    }
    by_reason.sort();
    let failed: Vec<&&EventRec> = rgp.iter().filter(|e| e.p[0] == 0 || e.p[3] != 0).collect();
    let sev = if failed.is_empty() { Severity::Info } else { Severity::Warning };
    let mut v = Verdict::new(
        sev,
        format!(
            "{} slow-frame capture{} taken, {} skip{} recorded; RGP triggers: {} sent, {} failed",
            taken.len(),
            if taken.len() == 1 { "" } else { "s" },
            skips.len(),
            if skips.len() == 1 { "" } else { "s" },
            rgp.len(),
            failed.len()
        ),
    );
    v.what = format!(
        "Skips by reason (one recorded per reason per 10 s): {}.{}",
        if by_reason.is_empty() {
            "none".to_string()
        } else {
            by_reason.iter().map(|(r, n)| format!("{} {n}", skip_reason(*r))).collect::<Vec<_>>().join(", ")
        },
        if failed.is_empty() {
            String::new()
        } else {
            format!(
                " RGP failures: {}.",
                failed.iter().map(|e| format!("{} of 6 inputs accepted, error {}", e.p[0], e.p[3])).collect::<Vec<_>>().join("; ")
            )
        }
    );
    v.cause = "the engine's lows toolkit (MUD_LOWS_CAPTURE, MUD_LOWS_RGP); an RGP capture holds the frames after the trigger, the pass dump the slow frame's own".into();
    v.confidence = 1.0;
    for (k, e) in taken.iter().enumerate() {
        let frame = e.p[0];
        let class = label_of(view, &lw, frame).map_or("not a counted frame".to_string(), |l| l.class.title().to_string());
        let dump = if e.p[3] & 1 != 0 { " (pass dump: see card_spike_pass for that frame)" } else { "" };
        let rgp_sent = if e.p[3] & 2 != 0 { ", RGP hotkey sent" } else { "" };
        v.steps.push(Step {
            us: e.us,
            frame,
            text: format!(
                "capture {}: frame {frame}, {:.1} ms, card {:.1} ms, {class}{dump}{rgp_sent}",
                k + 1,
                ms(e.p[1]),
                ms(e.p[2])
            ),
        });
        v.events.push(e.id);
    }
    if !failed.is_empty() {
        v.next.push("Check that the Radeon Developer Panel is connected and its capture hotkey matches MUD_LOWS_RGP_KEY".into());
    }
    if taken.iter().any(|e| e.p[3] & 1 == 0) {
        v.next.push("MUD_CARD_TIMING=1 lets a capture force the slow frame's pass dump".into());
    }
    let all: Vec<&EventRec> = taken.iter().chain(&skips).chain(&rgp).copied().collect();
    if let (Some(a), Some(b)) = (all.iter().map(|e| e.us).min(), all.iter().map(|e| e.us).max()) {
        v.us = (a, b);
    }
    let fr: Vec<u64> = all.iter().map(|e| u64::from(e.frame)).collect();
    v.frames = (fr.iter().copied().min().unwrap_or(0), fr.iter().copied().max().unwrap_or(0));
    v.key = "slow:captures".into();
    vec![v]
}

/// A stretch: counted frames (by place among the counted) first..=last.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stretch {
    first: usize,
    last: usize,
}

/// The stretches of `times` (counted frames' µs, in order): runs of frames
/// covered by a [`STRETCH_WINDOW`]-frame window with more than half its
/// frames over 18.2 ms. Pure.
fn stretches(times: &[u64]) -> Vec<Stretch> {
    let n = times.len();
    if n < STRETCH_WINDOW {
        return Vec::new();
    }
    let mut prefix = vec![0u32; n + 1];
    for (i, t) in times.iter().enumerate() {
        prefix[i + 1] = prefix[i] + (*t > SLOW_US) as u32;
    }
    let mut covered = vec![false; n];
    let mut reach = 0usize;
    for s in 0..=n - STRETCH_WINDOW {
        if (prefix[s + STRETCH_WINDOW] - prefix[s]) as usize * 2 > STRETCH_WINDOW {
            for c in covered.iter_mut().take(s + STRETCH_WINDOW).skip(s.max(reach)) {
                *c = true;
            }
            reach = s + STRETCH_WINDOW;
        }
    }
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in covered.iter().enumerate() {
        match (start, *c) {
            (None, true) => start = Some(i),
            (Some(a), false) => {
                out.push(Stretch { first: a, last: i - 1 });
                start = None;
            }
            _ => {}
        }
    }
    if let Some(a) = start {
        out.push(Stretch { first: a, last: n - 1 });
    }
    out
}

/// Detector 561: isolated slow frames (spikes) against stretches of slow frames.
pub fn slow_streaks(view: &View<'_>) -> Vec<Verdict> {
    let frames = view.frames;
    let walked = walk(frames);
    let times: Vec<u64> = walked.iter().map(|(i, _)| frames[*i].get(Col::FrameUs)).collect();
    if !times.iter().any(|t| *t > SLOW_US) {
        return Vec::new();
    }
    let lw = shared(view);
    let st = stretches(&times);
    let over = |t: u64| t.saturating_sub(SLOW_US);
    let total_over: u64 = times.iter().map(|t| over(*t)).sum();
    let inside: u64 = st.iter().map(|s| times[s.first..=s.last].iter().map(|t| over(*t)).sum::<u64>()).sum();
    let seconds: f64 = st.iter().map(|s| times[s.first..=s.last].iter().sum::<u64>() as f64 / 1e6).sum();
    let in_pct = if total_over > 0 { inside as f64 * 100.0 / total_over as f64 } else { 0.0 };
    let engine: Vec<&EventRec> = view.events_of(EventKind::SlowStreak).collect();
    let sev = if st.is_empty() { Severity::Info } else { Severity::Warning };
    let mut v = Verdict::new(
        sev,
        if st.is_empty() {
            format!("slow frames are spikes: no stretch of slow frames; spikes hold 100% of the time over {SLOW_MS} ms")
        } else {
            format!(
                "{} stretch{} of slow frames ({seconds:.1} s) hold {in_pct:.0}% of the time over {SLOW_MS} ms; spikes {:.0}%",
                st.len(),
                if st.len() == 1 { "" } else { "es" },
                100.0 - in_pct
            )
        },
    );
    v.what = format!(
        "A stretch: {STRETCH_WINDOW}-frame windows with more than half the frames over {SLOW_MS} ms. {:.0} ms over budget in all, {:.0} ms of it inside stretches.{}",
        ms(total_over),
        ms(inside),
        if engine.is_empty() {
            String::new()
        } else {
            format!(
                " The engine's streaks (event 678, its own rule: open at 3 of 8 frames over {SLOW_MS} ms, closed at 8 clean): {}, the longest {} frames.",
                engine.len(),
                engine.iter().map(|e| e.p[1]).max().unwrap_or(0)
            )
        }
    );
    v.cause = if st.is_empty() {
        "isolated slow frames: fix their causes (the labels' classes)".into()
    } else {
        "stretches mean the fix is the steady cost at those spots, not a spike cause".into()
    };
    v.confidence = 0.8;
    let mut longest = st.clone();
    longest.sort_by_key(|s| std::cmp::Reverse(s.last - s.first));
    longest.truncate(3);
    longest.sort_by_key(|s| s.first);
    for s in &longest {
        let (a, b) = (walked[s.first].0, walked[s.last].0);
        let fa = &frames[a];
        let fb = &frames[b];
        let mut by: Vec<(SlowClass, f64)> = Vec::new();
        for l in lw.labels.iter().filter(|l| l.index >= a && l.index <= b) {
            match by.iter_mut().find(|x| x.0 == l.class) {
                Some(x) => x.1 += l.weight,
                None => by.push((l.class, l.weight)),
            }
        }
        let top = by.iter().max_by(|x, y| x.1.total_cmp(&y.1)).map_or("not labelled", |x| x.0.title());
        let n = s.last - s.first + 1;
        let slow = times[s.first..=s.last].iter().filter(|t| **t > SLOW_US).count();
        v.steps.push(Step {
            us: fa.time_us(),
            frame: fa.frame(),
            text: format!("frames {}-{}: {n} frames, {slow} over {SLOW_MS} ms, mostly {top}", fa.frame(), fb.frame()),
        });
    }
    for e in &engine {
        v.events.push(e.id);
    }
    if let (Some(f), Some(l)) = (longest.first(), longest.last()) {
        v.frames = (frames[walked[f.first].0].frame(), frames[walked[l.last].0].frame());
        v.us = (frames[walked[f.first].0].time_us(), frames[walked[l.last].0].time_us());
    }
    v.key = "slow:streaks".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::hitch::tests::{frames, view};
    use crate::schema::flags;

    fn ev(id: u64, us: u64, frame: u32, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec { id, us, frame, kind: kind as u16, p, ..EventRec::default() }
    }

    fn set_all(f: &mut [FrameRec], c: Col, v: u64) {
        for x in f.iter_mut() {
            x.set(c, v);
        }
    }

    #[test]
    fn counts_are_exact() {
        let mut f = frames(1000);
        for k in 0..37 {
            f[20 + k * 20].set(Col::FrameUs, 19_000);
        }
        for k in 0..12 {
            f[30 + k * 20].set(Col::FrameUs, 21_000);
        }
        f[505].set(Col::FrameUs, 60_000);
        f[705].set(Col::FrameUs, 60_000);
        f[901].set(Col::FrameUs, 30_000);
        f[901].set(Col::Flags, flags::LOADING);
        f[903].set(Col::FrameUs, 30_000);
        f[903].set(Col::Flags, flags::OUR_MENU);
        let l = lows(&view(&f, &[]));
        assert_eq!(l.counted, 998);
        assert_eq!((l.over_18_2, l.over_20, l.over_50), (51, 14, 2));
    }

    #[test]
    fn sampling_one_in_twenty_weights_the_rest() {
        let mut f = frames(3000);
        for k in 0..400 {
            f[100 + k * 5].set(Col::FrameUs, 19_000);
        }
        for k in 0..40 {
            f[2200 + k * 10].set(Col::FrameUs, 40_000);
        }
        let l = lows(&view(&f, &[]));
        assert_eq!(l.p99_us, 40_000);
        assert_eq!(l.sampled, 20);
        let w: f64 = l.labels.iter().filter(|x| x.frame_us == 19_000).map(|x| x.weight).sum();
        assert!((w - 400.0).abs() < 0.01, "{w}");
        let est: f64 = l.rows.iter().map(|r| r.frames_est).sum();
        assert!((est - 440.0).abs() < 0.01, "{est}");
    }

    #[test]
    fn lows_are_labelled_in_full() {
        let mut f = frames(5000);
        for k in 0..120 {
            f[50 + k * 40].set(Col::FrameUs, 19_000 + k as u64 * 150);
        }
        let l = lows(&view(&f, &[]));
        let times: Vec<u64> = f.iter().map(|x| x.get(Col::FrameUs)).collect();
        for (i, t) in times.iter().enumerate() {
            if *t >= l.p99_us {
                let lab = l.labels.iter().find(|x| x.index == i).expect("a 1% frame is labelled");
                assert_eq!(lab.weight, 1.0);
                assert!(lab.in_low1);
            }
        }
        assert!(l.labels.iter().filter(|x| x.in_low01).all(|x| x.in_low1));
        assert!(l.low01_n <= l.low1_n && l.low1_n >= 50);
    }

    /// One frame per class at 24 ms over a 16 ms typical frame.
    #[test]
    fn each_class_is_named() {
        let mut f = frames(1200);
        let at = |f: &mut Vec<FrameRec>, i: usize, c: Col, v: u64| {
            f[i].set(Col::FrameUs, 24_000);
            f[i].set(c, v);
        };
        at(&mut f, 150, Col::CardUs, 23_000);
        at(&mut f, 300, Col::LineWorkUs, 12_000);
        at(&mut f, 450, Col::WaitOtherUs, 8_000);
        at(&mut f, 600, Col::WaitQueueUs, 8_000);
        at(&mut f, 750, Col::TitleOffCpuUs, 8_500);
        at(&mut f, 900, Col::CompileUs, 8_000);
        at(&mut f, 1050, Col::PagerCommits, 30);
        f[1150].set(Col::FrameUs, 24_000);
        let l = lows(&view(&f, &[]));
        let slow: Vec<&Label> = l.labels.iter().filter(|x| x.frame_us > SLOW_US).collect();
        let got: Vec<(usize, SlowClass)> = slow.iter().map(|x| (x.index, x.class)).collect();
        assert_eq!(
            got,
            vec![
                (150, SlowClass::CardLong),
                (300, SlowClass::LineLong),
                (450, SlowClass::Waiting),
                (600, SlowClass::LineLong),
                (750, SlowClass::GameThreadLong),
                (900, SlowClass::Compile),
                (1050, SlowClass::Streaming),
                (1150, SlowClass::System),
            ]
        );
        assert_eq!(slow[7].how, How::Level);
        assert!(slow[0].how == How::Step && slow[0].confidence > 0.5, "{:?}", slow[0]);
    }

    #[test]
    fn fence_waits_are_waiting_unless_card_bound() {
        let mut f = frames(600);
        f[300].set(Col::FrameUs, 24_000);
        f[300].set(Col::WaitFenceUs, 8_000);
        f[300].set(Col::CardUs, 12_000);
        let l = lows(&view(&f, &[]));
        assert_eq!(l.labels.iter().find(|x| x.index == 300).unwrap().class, SlowClass::Waiting);
        f[300].set(Col::CardUs, 23_000);
        let l = lows(&view(&f, &[]));
        assert_eq!(l.labels.iter().find(|x| x.index == 300).unwrap().class, SlowClass::CardLong);
    }

    #[test]
    fn uniform_slow_stretch_uses_level() {
        let mut f = frames(600);
        set_all(&mut f, Col::FrameUs, 21_000);
        set_all(&mut f, Col::CardUs, 20_000);
        let l = lows(&view(&f, &[]));
        assert_eq!(l.labels.len(), 600);
        assert!(l.labels.iter().all(|x| x.class == SlowClass::CardLong && x.how == How::Step));
        let mut g = frames(600);
        set_all(&mut g, Col::FrameUs, 21_000);
        set_all(&mut g, Col::TitleMainCpuUs, 19_000);
        let l = lows(&view(&g, &[]));
        // (The first frame has no frames before: its baseline is empty.)
        assert!(l.labels.iter().skip(1).all(|x| x.class == SlowClass::GameThreadLong && x.how == How::Level), "{:?}", l.labels[1]);
    }

    #[test]
    fn stall_is_system() {
        let mut f = frames(600);
        f[300].set(Col::FrameUs, 30_000);
        f[300].set(Col::CardUs, 15_000);
        let t = f[300].time_us();
        let e = [ev(1, t - 2_000, 300, EventKind::Stall, [25_000, 3, 0, 0])];
        let l = lows(&view(&f, &e));
        let x = l.labels.iter().find(|x| x.index == 300).unwrap();
        assert_eq!(x.class, SlowClass::System);
        assert_eq!(x.how, How::Step);
    }

    fn mixed() -> Vec<FrameRec> {
        let mut f = frames(6000);
        for k in 0..300 {
            let i = 10 + k * 19;
            f[i].set(Col::FrameUs, 19_000 + (k as u64 % 9) * 900);
            match k % 4 {
                0 => f[i].set(Col::CardUs, 19_000),
                1 => f[i].set(Col::LineWorkUs, 11_000),
                2 => f[i].set(Col::WaitLockUs, 6_000),
                _ => {}
            }
        }
        f[3000].set(Col::FrameUs, 70_000);
        f
    }

    #[test]
    fn shares_sum_to_one() {
        let f = mixed();
        let l = lows(&view(&f, &[]));
        assert_eq!(l.rows.iter().map(|r| r.low1).sum::<u32>(), l.low1_n);
        assert_eq!(l.rows.iter().map(|r| r.low01).sum::<u32>(), l.low01_n);
        assert!(l.rows.windows(2).all(|w| w[0].over_ms_est >= w[1].over_ms_est));
        let v = lows_by_class(&view(&f, &[]));
        assert!(!v.is_empty());
        assert!(v[0].key.starts_with("slow:class:"), "{}", v[0].key);
        let s = slow_frames(&view(&f, &[]));
        assert_eq!(s.len(), 1);
        assert!(s[0].title.starts_with("301 frames over 18.2 ms"), "{}", s[0].title);
        assert!(s[0].steps.len() <= STEPS && !s[0].steps.is_empty());
        assert!(s[0].steps.windows(2).all(|w| w[0].us <= w[1].us));
    }

    #[test]
    fn fallback_50_text() {
        let mut f = frames(1000);
        for k in 0..5 {
            f[100 + k * 100].set(Col::FrameUs, 21_000);
        }
        let v = fallback_50(&view(&f, &[]));
        assert!(v[0].title.ends_with("misses 50"), "{}", v[0].title);
        for k in 0..5 {
            f[100 + k * 100].set(Col::FrameUs, 19_000);
        }
        let v = fallback_50(&view(&f, &[]));
        assert!(v[0].title.ends_with("passes 50, misses 55"), "{}", v[0].title);
        assert!(fallback_50(&view(&frames(500), &[])).is_empty());
    }

    #[test]
    fn streaks_vs_spikes() {
        let mut f = frames(1200);
        for x in f.iter_mut().skip(400).take(180) {
            x.set(Col::FrameUs, 21_000);
        }
        let v = slow_streaks(&view(&f, &[]));
        assert!(v[0].title.starts_with("1 stretch of slow frames"), "{}", v[0].title);
        assert_eq!(v[0].steps.len(), 1);
        let mut g = frames(1200);
        for k in 0..20 {
            g[30 + k * 50].set(Col::FrameUs, 25_000);
        }
        let v = slow_streaks(&view(&g, &[]));
        assert!(v[0].title.contains("no stretch") && v[0].title.contains("100%"), "{}", v[0].title);
        assert!(slow_streaks(&view(&frames(300), &[])).is_empty());
    }

    #[test]
    fn captures_from_events() {
        let mut f = frames(600);
        f[300].set(Col::FrameUs, 27_400);
        f[300].set(Col::CardUs, 25_100);
        let t = f[300].time_us();
        let e = [
            ev(1, t + 10, 300, EventKind::SlowCapture, [300, 27_400, 25_100, 3]),
            ev(2, t + 20, 300, EventKind::RgpTrigger, [6, 0x43, 3, 0]),
            ev(3, t + 30, 301, EventKind::SlowCaptureSkip, [301, 19_000, 3, 1]),
            ev(4, t + 40, 302, EventKind::SlowCaptureSkip, [302, 19_000, 1, 1]),
            ev(5, t + 50, 303, EventKind::RgpTrigger, [0, 0x43, 3, 5]),
        ];
        let v = slow_captures(&view(&f, &e));
        assert_eq!(v.len(), 1);
        assert!(v[0].title.starts_with("1 slow-frame capture taken, 2 skips recorded; RGP triggers: 2 sent, 1 failed"), "{}", v[0].title);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("cooldown 1, no streak 1"), "{}", v[0].what);
        assert!(v[0].what.contains("0 of 6 inputs accepted, error 5"), "{}", v[0].what);
        assert!(v[0].steps[0].text.starts_with("capture 1: frame 300, 27.4 ms, card 25.1 ms, Card-long (pass dump"), "{}", v[0].steps[0].text);
        assert!(slow_captures(&view(&f, &[])).is_empty());
    }

    #[test]
    fn hitch_rule_unchanged() {
        let mut f = mixed();
        f[4000].set(Col::FrameUs, 45_000);
        assert_eq!(hitch::HITCH_MS, 50.0);
        let h = hitch::find(&f);
        assert_eq!(h.iter().map(|x| x.0).collect::<Vec<_>>(), vec![3000]);
        let l = lows(&view(&f, &[]));
        assert_eq!(l.over_50, 1);
    }

    #[test]
    fn stretches_are_pure() {
        let mut t = vec![16_000u64; 300];
        assert!(stretches(&t).is_empty());
        for x in t.iter_mut().skip(100).take(40) {
            *x = 21_000;
        }
        let s = stretches(&t);
        assert_eq!(s.len(), 1);
        assert!(s[0].first <= 100 && s[0].last >= 139, "{s:?}");
    }

    #[test]
    fn lows_cost_stays_small() {
        let mut f = frames(30_000);
        for k in 0..3_000 {
            f[k * 10].set(Col::FrameUs, 19_000 + (k as u64 % 30) * 200);
        }
        let t = std::time::Instant::now();
        let l = lows(&view(&f, &[]));
        let took = t.elapsed();
        assert!(l.labelled > 0);
        // (Logged only: debug builds are slow; the design asks < 20 ms in release.)
        eprintln!("lows() over 30k frames: {:.1} ms, {} labels", took.as_secs_f64() * 1e3, l.labelled);
    }

    /// A long frame whose card time is over 18.2 ms but a small part of it:
    /// the card explains only its own time, our line's work wins.
    #[test]
    fn a_long_card_is_not_the_whole_frame() {
        let mut f = frames(600);
        f[300].set(Col::FrameUs, 200_000);
        f[300].set(Col::CardUs, 40_000);
        f[300].set(Col::LineWorkUs, 150_000);
        let l = lows(&view(&f, &[]));
        assert_eq!(l.labels.iter().find(|x| x.index == 300).unwrap().class, SlowClass::LineLong);
    }
}
