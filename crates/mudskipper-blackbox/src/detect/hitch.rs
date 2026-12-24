//! Hitch attribution (2026-12-18): each hitch frame (at least [`HITCH_MS`] and
//! [`HITCH_TIMES`] the typical frame, the F2 recording's HITCH rule) scored
//! against five causes, the dominant one named with its share, and repeated
//! causes grouped ("34 hitches, 28 from the title being late").
//!
//! Scores are microseconds of the hitch's excess (its time over the typical
//! frame) that a cause can explain, each from the frame's columns over their
//! median in the frames before (so a column that is always high explains
//! nothing):
//! - title late: the title's threads ready but off CPU, its main/render
//!   thread's extra CPU time, the present asked late, our line waiting for the
//!   title;
//! - our line: our line's extra working time or the title's time inside our
//!   calls (our code either way), less our fence waits (the card's), and its
//!   waits for locks, the memory sweep and the rest (a long lock hold counts
//!   as a wait), and the title held at its presents for room in our line
//!   (`wait_queue_us`: our line full and behind);
//! - card: the card's extra time, our waits on fences; a card time of 90% of
//!   the frame time or more marks the frame card-bound and explains it all;
//! - paging/storage: pager commits (estimated [`PAGER_COMMIT_US`] each), the
//!   title's storage faults ([`STORAGE_FAULT_US`] each), DirectStorage
//!   starved (requests queued, none served), private RAM growing by
//!   [`RAM_JUMP`] or more during the frame;
//! - compile: compiling time, pipeline waits (events), draws skipped while
//!   pipelines were being made.
//!
//! A process stall (no thread of ours ran: the `stall_us` column or Stall
//! events) covering half the excess or more overrides them all.

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, EventKind, EventRec, FrameRec, flags};

/// A hitch: a frame at least this long (ms) …
pub const HITCH_MS: f64 = 50.0;
/// … and this many times the typical frame.
pub const HITCH_TIMES: f64 = 1.6;
/// The typical frame follows the frames that were no hitch this fast.
const TYPICAL_ALPHA: f64 = 0.05;
/// Frames before a hitch whose medians are the baseline.
const BASELINE_FRAMES: usize = 120;
/// Estimated cost of one pager commit (µs).
pub const PAGER_COMMIT_US: u64 = 300;
/// Estimated cost of one storage fault (µs).
pub const STORAGE_FAULT_US: u64 = 5_000;
/// A private-RAM jump this big over the baseline (bytes) counts as paging, …
const RAM_JUMP: u64 = 64 << 20;
/// … each [`RAM_JUMP`] estimated this costly (µs).
const RAM_JUMP_US: u64 = 1_000;
/// Causes explaining less than this share of the excess leave it unknown.
const EXPLAINED_MIN: f64 = 0.25;
/// Most worst-hitch steps cited per verdict.
const STEPS: usize = 8;

/// What a hitch came from. The code goes in Hitch events' `cause`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Cause {
    Unknown = 0,
    Title = 1,
    Line = 2,
    Card = 3,
    Paging = 4,
    Compile = 5,
    Stall = 6,
}

impl Cause {
    /// The five scored causes, in score order.
    pub const SCORED: [Cause; 5] = [Cause::Title, Cause::Line, Cause::Card, Cause::Paging, Cause::Compile];

    pub fn name(self) -> &'static str {
        match self {
            Cause::Unknown => "unknown",
            Cause::Title => "title_late",
            Cause::Line => "our_line",
            Cause::Card => "card",
            Cause::Paging => "paging_storage",
            Cause::Compile => "compile",
            Cause::Stall => "process_stall",
        }
    }

    /// In plain words, after "from".
    pub fn words(self) -> &'static str {
        match self {
            Cause::Unknown => "no cause the counters show",
            Cause::Title => "the title being late (its own threads)",
            Cause::Line => "our command line working, waiting or full (the title held at presents)",
            Cause::Card => "the card taking longer than the frame",
            Cause::Paging => "paging and storage",
            Cause::Compile => "shader compiling",
            Cause::Stall => "the whole process stalling",
        }
    }

    pub fn from_code(c: u64) -> Cause {
        match c {
            1 => Cause::Title,
            2 => Cause::Line,
            3 => Cause::Card,
            4 => Cause::Paging,
            5 => Cause::Compile,
            6 => Cause::Stall,
            _ => Cause::Unknown,
        }
    }

    fn slot(self) -> Option<usize> {
        Cause::SCORED.iter().position(|c| *c == self)
    }

    fn next(self) -> &'static [&'static str] {
        match self {
            Cause::Title => &[
                "The title's own threads were off CPU or asked to present late: look at CPU contention (other programs, E-cores) and the title's job waits around these frames",
                "MUD_LOCK_HOLDS=1 shows whether one of our locks kept the title's threads waiting",
            ],
            Cause::Line => &[
                "MUD_LOCK_HOLDS=1 names the locks held long",
                "Compare wait_lock_us / wait_memory_us (our line waiting) and wait_queue_us (the title held at presents for room in our line) around these frames to see which grew",
            ],
            Cause::Card => &[
                "Check the vram_collapse verdict and rt_build_bytes around these frames (card work stepping up)",
                "Use the card-cost panel's Measure at a hitching spot",
            ],
            Cause::Paging => &[
                "Check pager_commits, storage_faults and ds_queued around these frames; a RAM step means the title streamed in",
                "MUD_PAGER_CARD_CACHE and the memory verdicts for where the memory went",
            ],
            Cause::Compile => &[
                "MUD_PIPELINE_BLOBS=1 keeps each pipeline in its own file (no library saves)",
                "Warm the pipeline cache over this area once and drive it again: the second drive should not hitch here",
            ],
            Cause::Stall => &["See the process_stall verdict: nothing of ours ran, look at the system (paging, antivirus, power)"],
            Cause::Unknown => &["The counters do not explain these: add a mark (F4) at the next hitch and record with F2 for its surroundings"],
        }
    }
}

/// The columns each scored cause reads (for "never recorded" notes).
const INPUTS: [&[Col]; 5] = [
    &[Col::TitleOffCpuUs, Col::TitleMainCpuUs, Col::TitleRenderCpuUs, Col::PresentLateUs, Col::WaitTitleUs],
    &[Col::LineWorkUs, Col::TitleCallUs, Col::WaitLockUs, Col::WaitQueueUs, Col::WaitMemoryUs, Col::WaitOtherUs, Col::LockHoldMaxUs],
    &[Col::CardUs, Col::WaitFenceUs],
    &[Col::PagerCommits, Col::StorageFaults, Col::DsQueued, Col::DsServed, Col::RamPrivate],
    &[Col::CompileUs, Col::ShadersCompiled, Col::SkipBeingMade],
];

/// The baseline columns (medians before a hitch).
const BASE_COLS: [Col; 19] = [
    Col::TitleOffCpuUs,
    Col::TitleMainCpuUs,
    Col::TitleRenderCpuUs,
    Col::PresentLateUs,
    Col::WaitTitleUs,
    Col::TitleCallUs,
    Col::LineWorkUs,
    Col::WaitLockUs,
    Col::WaitQueueUs,
    Col::WaitMemoryUs,
    Col::WaitOtherUs,
    Col::LockHoldMaxUs,
    Col::CardUs,
    Col::WaitFenceUs,
    Col::PagerCommits,
    Col::StorageFaults,
    Col::CompileUs,
    Col::DsServed,
    Col::SkipBeingMade,
];

/// The waits a frame's scoring found over their baseline (µs), apart from
/// the work (design D04, 2026-12-22: the lows toolkit's Waiting class; the
/// hitch's own scores are unchanged).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Waits {
    /// Our waits on the card's fences.
    pub fence: u64,
    /// The title held at its presents for room in our line (our line behind,
    /// not our line waiting).
    pub queue: u64,
    /// Lock waits, or the longest lock hold if longer.
    pub lock: u64,
    pub memory: u64,
    pub other: u64,
}

/// One hitch frame and what it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Hitch {
    /// Its place in the view's frames.
    pub index: usize,
    pub frame: u64,
    pub us: u64,
    pub frame_us: u64,
    pub typical_us: u64,
    /// Microseconds of the excess each of [`Cause::SCORED`] explains.
    pub scores: [u64; 5],
    pub stall_us: u64,
    pub cause: Cause,
    /// The dominant cause's share of the scores, 0 to 1.
    pub share: f32,
    /// How sure: the share times how much of the excess was explained.
    pub confidence: f32,
    /// The card's time reached 90% of the frame's.
    pub card_bound: bool,
    /// What stood out, in words ("title off CPU 41.0 ms (+38.2)").
    pub parts: Vec<String>,
    /// The cause each of `parts` counts for.
    pub part_causes: Vec<Cause>,
    /// Event ids in the frame that were evidence (stalls, lock holds, pipeline waits).
    pub events: Vec<u64>,
    /// The waits over their baseline, each on its own (design D04).
    pub waits: Waits,
    /// Our line's working time over its baseline, less fence waits (design D04).
    pub line_work: u64,
    /// The card's time over its baseline, fence waits not included (design D04).
    pub card_over: u64,
}

impl Hitch {
    pub fn excess_us(&self) -> u64 {
        self.frame_us.saturating_sub(self.typical_us)
    }

    /// One line: "frame 812 98.4 ms (typical 16.7): title_late 71% — title off CPU 41.0 ms …".
    pub fn text(&self) -> String {
        let mut s = format!(
            "frame {} {:.1} ms (typical {:.1}): {} {:.0}%",
            self.frame,
            self.frame_us as f64 / 1e3,
            self.typical_us as f64 / 1e3,
            self.cause.name(),
            self.share * 100.0
        );
        if !self.parts.is_empty() {
            s.push_str(" — ");
            s.push_str(&self.parts.join(", "));
        }
        s
    }
}

/// A frame the hitch rule and the typical frame skip: generated frames,
/// loading screens, and frames with our menu open (lane m-report,
/// 2026-12-22: drive 26's menu-open frames made most of its card spikes;
/// [`menu_hitches`] counts them apart).
fn skipped(f: &FrameRec) -> bool {
    skipped_by(f, flags::GENERATED | flags::LOADING | flags::OUR_MENU)
}

fn skipped_by(f: &FrameRec, mask: u64) -> bool {
    f.get(Col::Flags) & mask != 0 || f.get(Col::FrameUs) == 0
}

/// Whether a frame of `ms` is a hitch beside the typical one.
pub fn is_hitch(ms: f64, typical: f64) -> bool {
    ms >= HITCH_MS && ms >= HITCH_TIMES * typical
}

/// The hitch frames of `frames` (indexes) with the typical frame (µs) then,
/// following the F2 recording: the typical frame is a slow mean of the
/// frames that were no hitch.
pub fn find(frames: &[FrameRec]) -> Vec<(usize, u64)> {
    find_by(frames, flags::GENERATED | flags::LOADING | flags::OUR_MENU)
}

/// The hitches among the frames with our menu open (indexes, typical µs),
/// by the same rule with the menu's frames in the typical frame.
pub fn menu_hitches(frames: &[FrameRec]) -> Vec<(usize, u64)> {
    let mut v = find_by(frames, flags::GENERATED | flags::LOADING);
    v.retain(|&(i, _)| frames[i].get(Col::Flags) & flags::OUR_MENU != 0);
    v
}

fn find_by(frames: &[FrameRec], mask: u64) -> Vec<(usize, u64)> {
    let mut typical = 0.0f64;
    let mut out = Vec::new();
    for (i, f) in frames.iter().enumerate() {
        if skipped_by(f, mask) {
            continue;
        }
        let ms = f.ms(Col::FrameUs);
        if typical > 0.0 && is_hitch(ms, typical) {
            out.push((i, (typical * 1e3).round() as u64));
        } else {
            typical = if typical > 0.0 { typical + (ms - typical) * TYPICAL_ALPHA } else { ms };
        }
    }
    out
}

fn median(v: &mut [u64]) -> u64 {
    if v.is_empty() {
        return 0;
    }
    let mid = v.len() / 2;
    *v.select_nth_unstable(mid).1
}

/// The medians of [`BASE_COLS`] over up to [`BASELINE_FRAMES`] frames before
/// `index` that were no hitch.
pub(crate) fn baseline(frames: &[FrameRec], index: usize, hitch: &[bool]) -> [u64; BASE_COLS.len()] {
    let mut picked: Vec<&FrameRec> = Vec::with_capacity(BASELINE_FRAMES);
    for i in (0..index).rev() {
        if picked.len() >= BASELINE_FRAMES {
            break;
        }
        if !hitch[i] && !skipped(&frames[i]) {
            picked.push(&frames[i]);
        }
    }
    let mut out = [0u64; BASE_COLS.len()];
    let mut col = Vec::with_capacity(picked.len());
    for (k, c) in BASE_COLS.iter().enumerate() {
        col.clear();
        col.extend(picked.iter().map(|f| f.get(*c)));
        out[k] = median(&mut col);
    }
    out
}

/// The events in the frame ending at `frames[index]` (after the frame
/// before's time, up to its own).
pub(crate) fn frame_events<'a>(frames: &[FrameRec], index: usize, events: &'a [EventRec]) -> &'a [EventRec] {
    let end = frames[index].time_us();
    let start = if index > 0 {
        frames[index - 1].time_us()
    } else {
        end.saturating_sub(frames[index].get(Col::FrameUs))
    };
    let a = events.partition_point(|e| e.us <= start);
    let b = events.partition_point(|e| e.us <= end);
    &events[a..b.max(a)]
}

fn ms(us: u64) -> f64 {
    us as f64 / 1e3
}

/// Every hitch in the view, each with its cause.
pub fn attribute(view: &View<'_>) -> Vec<Hitch> {
    let frames = view.frames;
    let found = find(frames);
    let mut is_h = vec![false; frames.len()];
    for (i, _) in &found {
        is_h[*i] = true;
    }
    found.iter().map(|(i, typical)| score(frames, *i, *typical, &is_h, view.events)).collect()
}

/// Scores the frame at `index` against the causes, its excess measured from
/// `typical_us`; `is_h` marks the frames left out of the baseline (the
/// [`find`] set). The lows toolkit (`detect::slow`, design D04) calls it with
/// a capped reference.
pub(crate) fn score(frames: &[FrameRec], index: usize, typical_us: u64, is_h: &[bool], events: &[EventRec]) -> Hitch {
    let f = &frames[index];
    let base = baseline(frames, index, is_h);
    let b = |c: Col| BASE_COLS.iter().position(|x| *x == c).map_or(0, |k| base[k]);
    let over = |c: Col| f.get(c).saturating_sub(b(c));
    let frame_us = f.get(Col::FrameUs);
    let excess = frame_us.saturating_sub(typical_us).max(1);
    let evs = frame_events(frames, index, events);
    let mut parts = Vec::new();
    let mut cited = Vec::new();
    let note = |parts: &mut Vec<String>, name: &str, c: Col| {
        let o = over(c);
        if o * 10 >= excess {
            parts.push(format!("{name} {:.1} ms (+{:.1})", ms(f.get(c)), ms(o)));
        }
        o
    };

    // Title late.
    let off = note(&mut parts, "title off CPU", Col::TitleOffCpuUs);
    let main = note(&mut parts, "title main thread CPU", Col::TitleMainCpuUs);
    let render = note(&mut parts, "title render thread CPU", Col::TitleRenderCpuUs);
    let late = note(&mut parts, "present asked late", Col::PresentLateUs);
    let wait_title = note(&mut parts, "our line waiting for the title", Col::WaitTitleUs);
    let title = off + main.max(render) + late.max(wait_title);
    let mut part_causes = vec![Cause::Title; parts.len()];

    // Card (first: its fence waits are taken out of our line's time).
    let card_over = note(&mut parts, "card", Col::CardUs);
    let fence = note(&mut parts, "fence waits", Col::WaitFenceUs);
    let card_bound = frame_us > 0 && f.get(Col::CardUs) * 10 >= frame_us * 9;
    let mut card = card_over.max(fence);
    if card_bound {
        card = card.max(excess);
        parts.push(format!("card-bound (card {:.1} ms)", ms(f.get(Col::CardUs))));
    }
    part_causes.resize(parts.len(), Cause::Card);

    // Our line (the title's time inside our calls is our time; both less
    // what was spent waiting on the card's fences).
    let calls = note(&mut parts, "title inside our calls", Col::TitleCallUs);
    let work = note(&mut parts, "our line working", Col::LineWorkUs).max(calls).saturating_sub(fence);
    let lock = note(&mut parts, "lock waits", Col::WaitLockUs);
    // (`wait_queue_us`: the title held at its presents for room in our
    // line — our line behind, not our line waiting; 2026-12-18.)
    let queue = note(&mut parts, "title held at presents for room in our line", Col::WaitQueueUs);
    let memory = note(&mut parts, "memory-sweep waits", Col::WaitMemoryUs);
    let other = note(&mut parts, "other waits", Col::WaitOtherUs);
    let mut hold = over(Col::LockHoldMaxUs);
    for e in evs.iter().filter(|e| e.kind == EventKind::LockHold as u16) {
        hold = hold.max(e.p[0]);
        cited.push(e.id);
    }
    if hold * 10 >= excess {
        parts.push(format!("lock held {:.1} ms", ms(hold)));
    }
    let line = work + lock.max(hold) + queue + memory + other;
    part_causes.resize(parts.len(), Cause::Line);

    // Paging and storage.
    let commits = over(Col::PagerCommits);
    let faults = f.get(Col::StorageFaults);
    let mut paging = commits * PAGER_COMMIT_US + faults * STORAGE_FAULT_US;
    if commits > 0 {
        parts.push(format!("{commits} extra pager commits"));
    }
    if faults > 0 {
        parts.push(format!("{faults} storage faults"));
    }
    if f.get(Col::DsQueued) > 0 && f.get(Col::DsServed) == 0 && b(Col::DsServed) > 0 {
        paging += excess / 3;
        parts.push(format!("DirectStorage starved ({} queued, none served)", f.get(Col::DsQueued)));
    }
    // RAM grown during this frame (from the frame before).
    let ram = if index > 0 { f.get(Col::RamPrivate).saturating_sub(frames[index - 1].get(Col::RamPrivate)) } else { 0 };
    if ram >= RAM_JUMP {
        paging += ram / RAM_JUMP * RAM_JUMP_US;
        parts.push(format!("private RAM +{} MB in the frame", ram >> 20));
    }
    for e in evs.iter().filter(|e| e.kind == EventKind::DsAnomaly as u16) {
        paging += e.p[2].min(excess);
        cited.push(e.id);
    }
    // The CMAC engine's streaming at this frame (event 897, the learning plan's Phase 0,
    // 2026-12-23; AMD only), recorded just after the record and found by its frame number: the
    // title polling an unfinished batch counts whole (up to the excess); a late read only a
    // quarter of the excess (a late read on another thread is no proof the frame waited for
    // it, and the control frames show how often one is just there).
    if let Some(e) = super::stream_hitch::of_frame(frames, index, events) {
        let s = crate::payload::learning::StreamAtHitch::of(e);
        let l = super::stream_hitch::link(&s, excess);
        if l.strong {
            let polled = super::stream_hitch::polled_us(&s);
            paging += polled.min(excess);
            parts.push(format!("the title polled an unfinished streaming batch {:.0} ms", ms(polled)));
            cited.push(e.id);
        } else if l.weak {
            paging += excess / 4;
            parts.push(format!(
                "{} late streaming reads (oldest waiting {:.0} ms, longest {:.0} ms)",
                s.late_finished,
                ms(s.oldest_waiting_us),
                ms(s.longest_finished_us)
            ));
            cited.push(e.id);
        }
    }
    part_causes.resize(parts.len(), Cause::Paging);

    // Compile.
    let mut compile = over(Col::CompileUs);
    if compile * 10 >= excess {
        parts.push(format!("{} shaders compiled ({:.1} ms)", f.get(Col::ShadersCompiled), ms(f.get(Col::CompileUs))));
    }
    let mut waited = 0;
    for e in evs.iter().filter(|e| e.kind == EventKind::PipelineWait as u16) {
        waited += e.p[1];
        cited.push(e.id);
    }
    if waited > 0 {
        compile = compile.max(waited);
        parts.push(format!("pipeline waits {:.1} ms", ms(waited)));
    }
    let being_made = f.get(Col::SkipBeingMade);
    if being_made > 0 {
        if compile == 0 {
            compile = excess / 5;
        }
        parts.push(format!("{being_made} draws skipped (pipeline being made)"));
    }
    part_causes.resize(parts.len(), Cause::Compile);

    // A process stall.
    let mut stall = f.get(Col::StallUs);
    for e in evs.iter().filter(|e| e.kind == EventKind::Stall as u16) {
        stall = stall.max(e.p[0]);
        cited.push(e.id);
    }

    let scores = [title, line, card, paging, compile].map(|s| s.min(excess));
    let sum: u64 = scores.iter().sum();
    let (best, top) = scores.iter().enumerate().max_by_key(|(_, s)| **s).map(|(i, s)| (i, *s)).unwrap_or((0, 0));
    let explained = (sum as f64 / excess as f64).min(1.0);
    let (cause, share, confidence) = if stall * 2 >= excess {
        parts.insert(0, format!("process stalled {:.1} ms", ms(stall)));
        part_causes.insert(0, Cause::Stall);
        (Cause::Stall, 1.0, (stall as f64 / excess as f64).min(1.0) as f32 * 0.95)
    } else if sum == 0 || explained < EXPLAINED_MIN {
        (Cause::Unknown, 0.0, 0.0)
    } else {
        let share = top as f64 / sum as f64;
        (Cause::SCORED[best], share as f32, (share * explained) as f32)
    };
    Hitch {
        index,
        frame: f.frame(),
        us: f.time_us(),
        frame_us,
        typical_us,
        scores,
        stall_us: stall,
        cause,
        share,
        confidence,
        card_bound,
        parts,
        part_causes,
        events: cited,
        waits: Waits { fence, queue, lock: lock.max(hold), memory, other },
        line_work: work,
        card_over,
    }
}

/// Inputs never recorded in the view (all zero), by cause.
fn missing(view: &View<'_>) -> Vec<String> {
    let mut out = Vec::new();
    for (k, cols) in INPUTS.iter().enumerate() {
        let absent: Vec<&str> =
            cols.iter().filter(|c| view.frames.iter().all(|f| f.get(**c) == 0)).map(|c| c.name()).collect();
        if absent.len() == cols.len() {
            out.push(format!("{}: not measured (none of {} recorded)", Cause::SCORED[k].name(), absent.join(", ")));
        } else if !absent.is_empty() {
            out.push(format!("{}: {} never recorded", Cause::SCORED[k].name(), absent.join(", ")));
        }
    }
    out
}

/// The detector: a summary of every hitch, then one verdict per cause.
pub fn hitches(view: &View<'_>) -> Vec<Verdict> {
    let all = attribute(view);
    if all.is_empty() {
        return Vec::new();
    }
    let missing = missing(view);
    let mut groups: Vec<(Cause, Vec<&Hitch>)> = Vec::new();
    for h in &all {
        match groups.iter_mut().find(|g| g.0 == h.cause) {
            Some(g) => g.1.push(h),
            None => groups.push((h.cause, vec![h])),
        }
    }
    groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    let worst = all.iter().map(|h| h.frame_us).max().unwrap_or(0);
    let mut out = Vec::new();
    // The card's advice names the collapse verdict only where there is one
    // (2026-12-18: the good drive's report sent the reader to a verdict that
    // was not there).
    let collapse = groups.iter().any(|g| g.0 == Cause::Card) && !super::memory::vram_collapse(view).is_empty();
    let advice = |cause: Cause| -> Vec<String> {
        cause
            .next()
            .iter()
            .map(|s| {
                if cause == Cause::Card && s.starts_with("Check the vram_collapse verdict") {
                    if collapse {
                        "The VRAM collapse verdict covers card hitches after its step: check it, and rt_build_bytes around these frames".to_string()
                    } else {
                        "No VRAM collapse was found: check rt_build_bytes and what was on screen around these frames (card work stepping up)".to_string()
                    }
                } else {
                    s.to_string()
                }
            })
            .collect()
    };

    // The summary.
    let n = all.len();
    let (lead, lead_n) = (groups[0].0, groups[0].1.len());
    let mut v = Verdict::new(
        if n >= 3 || worst >= 100_000 { Severity::Problem } else { Severity::Warning },
        format!("{n} hitch{} (≥{HITCH_MS:.0} ms), {lead_n} from {}", if n == 1 { "" } else { "es" }, lead.words()),
    );
    v.what = format!(
        "{n} frames took at least {HITCH_MS:.0} ms and {HITCH_TIMES}× the typical frame; the worst {:.1} ms. By cause: {}.",
        ms(worst),
        groups.iter().map(|g| format!("{} {}", g.0.name(), g.1.len())).collect::<Vec<_>>().join(", ")
    );
    v.cause = format!("{} ({lead_n} of {n})", lead.words());
    v.confidence = (lead_n as f32 / n as f32) * mean_conf(&groups[0].1);
    fill(&mut v, &all.iter().collect::<Vec<_>>());
    v.missing = missing.clone();
    v.next = advice(lead);
    v.key = "hitch:summary".into();
    out.push(v);

    // One verdict per cause.
    for (cause, hs) in &groups {
        let worst = hs.iter().map(|h| h.frame_us).max().unwrap_or(0);
        let count = hs.len();
        let sev = if count >= 3 || worst >= 100_000 { Severity::Problem } else { Severity::Warning };
        let mut v = Verdict::new(
            sev,
            format!("{count} hitch{} from {}", if count == 1 { "" } else { "es" }, cause.words()),
        );
        let excess: u64 = hs.iter().map(|h| h.excess_us()).sum();
        v.what = format!(
            "{count} hitch frames (worst {:.1} ms, {:.0} ms over the typical frame in all){}.",
            ms(worst),
            ms(excess),
            match cause.slot() {
                Some(k) => {
                    let mean_share = hs.iter().map(|h| h.share as f64).sum::<f64>() / count as f64;
                    let explained: u64 = hs.iter().map(|h| h.scores[k]).sum();
                    format!(
                        "; this cause explains {:.0} ms of it, {:.0}% of the scored causes on average",
                        ms(explained),
                        mean_share * 100.0
                    )
                }
                None => String::new(),
            }
        );
        v.cause = cause_text(*cause, hs);
        v.confidence = mean_conf(hs);
        fill(&mut v, hs);
        if *cause == Cause::Unknown {
            v.missing = missing.clone();
        } else if let Some(k) = cause.slot() {
            v.missing = missing.iter().filter(|m| m.starts_with(Cause::SCORED[k].name())).cloned().collect();
        }
        v.next = advice(*cause);
        v.key = format!("hitch:{}", cause.name());
        out.push(v);
    }
    out
}

fn mean_conf(hs: &[&Hitch]) -> f32 {
    if hs.is_empty() {
        return 0.0;
    }
    hs.iter().map(|h| h.confidence).sum::<f32>() / hs.len() as f32
}

/// Frames, times, events and the worst hitches as steps (in time order).
fn fill(v: &mut Verdict, hs: &[&Hitch]) {
    v.frames = (hs.iter().map(|h| h.frame).min().unwrap_or(0), hs.iter().map(|h| h.frame).max().unwrap_or(0));
    v.us = (hs.iter().map(|h| h.us).min().unwrap_or(0), hs.iter().map(|h| h.us).max().unwrap_or(0));
    let mut worst: Vec<&&Hitch> = hs.iter().collect();
    worst.sort_by_key(|h| std::cmp::Reverse(h.frame_us));
    worst.truncate(STEPS);
    worst.sort_by_key(|h| h.us);
    v.steps = worst.iter().map(|h| Step { us: h.us, frame: h.frame, text: h.text() }).collect();
    for h in worst {
        v.events.extend(&h.events);
    }
}

/// The cause in words, with what most of the group's frames showed.
fn cause_text(cause: Cause, hs: &[&Hitch]) -> String {
    let mut s = cause.words().to_string();
    match cause {
        Cause::Card => {
            let bound = hs.iter().filter(|h| h.card_bound).count();
            if bound > 0 {
                s.push_str(&format!("; {bound} of {} card-bound (card time 90% of the frame time or more)", hs.len()));
            }
        }
        Cause::Stall => {
            let total: u64 = hs.iter().map(|h| h.stall_us).sum();
            s.push_str(&format!("; {:.0} ms stalled in all", ms(total)));
        }
        _ => {}
    }
    // The most frequent evidence phrase (its words before the numbers).
    let mut seen: Vec<(String, usize)> = Vec::new();
    for h in hs {
        // This cause's own evidence (all of it when the cause is unknown).
        let own = h.parts.iter().zip(&h.part_causes).filter(|(_, c)| cause == Cause::Unknown || **c == cause);
        for (p, _) in own {
            let p = p.trim_start_matches(|c: char| c.is_ascii_digit() || c == ' ');
            let head = p.split(|c: char| c.is_ascii_digit() || c == '(').next().unwrap_or(p);
            let head = head.trim_end_matches(['+', ' ']).to_string();
            match seen.iter_mut().find(|x| x.0 == head) {
                Some(x) => x.1 += 1,
                None => seen.push((head, 1)),
            }
        }
    }
    seen.sort_by_key(|x| std::cmp::Reverse(x.1));
    let common: Vec<String> = seen.iter().take(3).filter(|x| !x.0.is_empty()).map(|x| format!("{} ({}×)", x.0, x.1)).collect();
    if !common.is_empty() {
        s.push_str(&format!(" — most seen: {}", common.join(", ")));
    }
    s
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::detect::Source;

    pub(crate) fn frames(n: usize) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i as u64);
                f.set(Col::TimeUs, 1_000 + i as u64 * 16_667);
                f.set(Col::FrameUs, 16_000 + (i as u64 % 7) * 100);
                f.set(Col::CardUs, 9_000);
                f.set(Col::LineWorkUs, 4_000);
                f.set(Col::TitleMainCpuUs, 8_000);
                f.set(Col::TitleOffCpuUs, 500);
                f.set(Col::RamPrivate, 6 << 30);
                f
            })
            .collect()
    }

    pub(crate) fn view<'a>(f: &'a [FrameRec], e: &'a [EventRec]) -> View<'a> {
        View { frames: f, events: e, history: &[], source: Source::None, online: false }
    }

    fn ev(id: u64, us: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec { id, us, kind: kind as u16, p, ..EventRec::default() }
    }

    #[test]
    fn the_hitch_rule_follows_the_typical_frame() {
        let mut f = frames(300);
        f[100].set(Col::FrameUs, 40_000); // long but under 50 ms
        f[200].set(Col::FrameUs, 60_000);
        let h = find(&f);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].0, 200);
        assert!((16_000..17_000).contains(&h[0].1));
        // A slow typical frame: 60 ms is not 1.6×.
        let mut g = frames(300);
        for x in g.iter_mut() {
            x.set(Col::FrameUs, 45_000);
        }
        g[200].set(Col::FrameUs, 60_000);
        assert!(find(&g).is_empty());
        // Generated and loading frames are no hitches.
        let mut l = frames(300);
        l[200].set(Col::FrameUs, 90_000);
        l[200].set(Col::Flags, flags::LOADING);
        assert!(find(&l).is_empty());
    }

    #[test]
    fn each_cause_is_named() {
        let mut f = frames(600);
        // Title late.
        f[100].set(Col::FrameUs, 80_000);
        f[100].set(Col::TitleOffCpuUs, 55_000);
        // Our line: lock waits.
        f[200].set(Col::FrameUs, 70_000);
        f[200].set(Col::WaitLockUs, 50_000);
        // Card-bound.
        f[300].set(Col::FrameUs, 90_000);
        f[300].set(Col::CardUs, 92_000);
        // Paging.
        f[400].set(Col::FrameUs, 75_000);
        f[400].set(Col::PagerCommits, 150);
        f[400].set(Col::StorageFaults, 2);
        // Compile.
        f[500].set(Col::FrameUs, 120_000);
        f[500].set(Col::ShadersCompiled, 3);
        f[500].set(Col::CompileUs, 95_000);
        f[500].set(Col::SkipBeingMade, 40);
        // Unknown.
        f[550].set(Col::FrameUs, 70_000);
        let h = attribute(&view(&f, &[]));
        let causes: Vec<(u64, Cause)> = h.iter().map(|h| (h.frame, h.cause)).collect();
        assert_eq!(
            causes,
            vec![
                (100, Cause::Title),
                (200, Cause::Line),
                (300, Cause::Card),
                (400, Cause::Paging),
                (500, Cause::Compile),
                (550, Cause::Unknown)
            ]
        );
        assert!(h[2].card_bound);
        assert!(h[1].waits.lock >= 45_000, "{:?}", h[1].waits);
        assert!(h[0].share > 0.8, "{:?}", h[0]);
        assert!(h[0].text().contains("title off CPU"), "{}", h[0].text());
    }

    #[test]
    fn a_stall_overrides_and_events_count() {
        let mut f = frames(300);
        f[100].set(Col::FrameUs, 90_000);
        f[100].set(Col::CardUs, 30_000);
        let t = f[100].time_us();
        f[200].set(Col::FrameUs, 70_000);
        let t2 = f[200].time_us();
        let e = vec![
            ev(1, t - 5_000, EventKind::Stall, [60_000, 3, 0, 0]),
            ev(2, t2 - 1_000, EventKind::PipelineWait, [0xabc, 45_000, 12, 0]),
        ];
        let h = attribute(&view(&f, &e));
        assert_eq!(h[0].cause, Cause::Stall);
        assert_eq!(h[0].events, vec![1]);
        assert_eq!(h[1].cause, Cause::Compile);
        assert_eq!(h[1].events, vec![2]);
    }

    #[test]
    fn repeated_causes_are_grouped() {
        let mut f = frames(2_000);
        for k in 0..28 {
            let i = 50 + k * 60;
            f[i].set(Col::FrameUs, 70_000 + k as u64 * 1000);
            f[i].set(Col::TitleOffCpuUs, 50_000);
        }
        for k in 0..6 {
            let i = 80 + k * 200;
            f[i].set(Col::FrameUs, 65_000);
            f[i].set(Col::CardUs, 66_000);
        }
        let v = hitches(&view(&f, &[]));
        assert_eq!(v[0].key, "hitch:summary");
        assert!(v[0].title.starts_with("34 hitches"), "{}", v[0].title);
        assert!(v[0].title.contains("28 from the title"), "{}", v[0].title);
        assert_eq!(v[1].key, "hitch:title_late");
        assert_eq!(v[2].key, "hitch:card");
        assert!(v[1].steps.len() <= STEPS && !v[1].steps.is_empty());
        assert!(v[1].steps.windows(2).all(|w| w[0].us <= w[1].us));
        // Paging inputs never recorded are said.
        assert!(v[0].missing.iter().any(|m| m.contains("pager_commits")), "{:?}", v[0].missing);
        assert!(!v[1].next.is_empty());
    }

    /// The D2 detectors over the imported real logs (by hand:
    /// `cargo test -p mudskipper-blackbox d2_on_imported -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn d2_on_imported() {
        let Ok(local) = std::env::var("LOCALAPPDATA") else { return };
        let dir = std::path::Path::new(&local).join("mudskipper").join("blackbox").join("imported");
        let Ok(rd) = std::fs::read_dir(&dir) else { return };
        for p in rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "bb")) {
            let s = crate::read::Session::open_parts(std::slice::from_ref(&p)).unwrap();
            let v = View {
                frames: s.frames(),
                events: s.events(),
                history: &[],
                source: Source::Session(&s),
                online: false,
            };
            println!("== {} ({} frames, {} events)", p.display(), s.frames().len(), s.events().len());
            let t = std::time::Instant::now();
            let mut all = hitches(&v);
            all.extend(crate::detect::texture::half_written(&v));
            all.extend(crate::detect::texture::stale(&v));
            all.extend(crate::detect::texture::stand_ins(&v));
            all.extend(crate::detect::compile::compile_stalls(&v));
            println!("   ({:.0} ms)", t.elapsed().as_secs_f64() * 1e3);
            for x in &all {
                println!("[{}] {} — {}\n   cause: {} ({:.0}%)", x.severity.name(), x.title, x.what, x.cause, x.confidence * 100.0);
                for st in x.steps.iter().take(4) {
                    println!("   · {}", st.text);
                }
                for m in &x.missing {
                    println!("   missing: {m}");
                }
            }
        }
    }

    /// The learning plan's Phase 0 (2026-12-23): an 897 recorded after its hitch's record (its
    /// time past the frame, its number the frame's) with the title polling an unfinished batch
    /// names the storage; a late read alone takes a quarter of the excess.
    #[test]
    fn hitch_scores_a_stream_event_recorded_after_its_frame() {
        use crate::payload::learning::StreamAtHitch;
        let mut f = frames(200);
        f[150].set(Col::FrameUs, 120_000);
        let at = f[150].time_us() + 50;
        let strong = StreamAtHitch { amd: true, polled_wait_4ms: 25, ..Default::default() }.event();
        let e = vec![EventRec { id: 9, us: at, frame: 150, kind: EventKind::StreamAtHitch as u16, aux: strong.0, p: strong.1, ..Default::default() }];
        let hs = attribute(&view(&f, &e));
        let h = hs.iter().find(|h| h.index == 150).expect("the hitch");
        assert_eq!(h.cause, Cause::Paging, "{}", h.text());
        assert!(h.events.contains(&9));
        let weak = StreamAtHitch { amd: true, late_finished: 3, ..Default::default() }.event();
        let e = vec![EventRec { id: 10, us: at, frame: 150, kind: EventKind::StreamAtHitch as u16, aux: weak.0, p: weak.1, ..Default::default() }];
        let hs = attribute(&view(&f, &e));
        let h = hs.iter().find(|h| h.index == 150).expect("the hitch");
        assert!(h.events.contains(&10));
        assert_eq!(h.scores[3], h.excess_us() / 4, "{:?}", h.scores);
    }

    #[test]
    fn no_frames_no_verdicts() {
        assert!(hitches(&view(&[], &[])).is_empty());
        assert!(hitches(&view(&frames(500), &[])).is_empty());
    }
}
