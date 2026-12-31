//! The run report (2026-12-18): one self-contained HTML page per session
//! (inline CSS and SVG, no outside files, readable offline, light and dark),
//! a short markdown summary and a JSON form, plus a side-by-side comparison of
//! two sessions ([`compare`]).
//!
//! [`build`] turns a [`Session`] into a [`Report`] (every number the pages
//! show); [`html::page`], [`md::summary`] and [`json::report`] write it.
//! [`write_latest`] is the one call for the end of a run: it reports on the
//! newest session in the black box's folder and writes `<session>.html` next
//! to it.
//!
//! Verdicts come first: [`crate::detect::run_all`]'s, plus any `Verdict`
//! events the online detectors recorded that the offline run did not repeat.
//! Hitches are coloured by cause: a `Hitch` event's cause, else the verdict
//! covering the frame, else a simple fallback from the frame's own columns
//! ([`Cause::guess`]).

use crate::detect::{self, Severity, Verdict};
use crate::read::Session;
use crate::schema::{Col, EventKind, EventRec, FrameRec, flags, unpack_fmt_w_h};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};

pub mod ab;
pub mod attr;
pub mod bench;
pub mod compare;
pub mod feel;
pub mod html;
pub mod json;
pub mod md;
// Lane d09-route (plan v3 Phase 2): the city route section (key `route`).
pub mod route;

/// Most points drawn in the frame-time timeline (each the slowest frame of its slice).
pub const TIMELINE_POINTS: usize = 1200;
/// Most points drawn in the memory chart.
pub const MEMORY_POINTS: usize = 600;
/// Rows of the texture-problems table.
pub const TEXTURE_ROWS: usize = 100;
/// Rows of the top-hitches table.
pub const TOP_HITCHES: usize = 10;
/// The memory goals drawn on the memory chart (the project's: VRAM 12 GB, RAM 16 GB).
pub const VRAM_GOAL: u64 = 12 << 30;
pub const RAM_GOAL: u64 = 16 << 30;

/// Why a hitch happened (the colours of the timeline). The code stored in a
/// `Hitch` event's `cause` field is [`Cause::code`], the same numbers as
/// [`detect::hitch::Cause`]'s; 0 = not known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Cause {
    /// The title's own threads were late (main/render off CPU, present asked late).
    Title = 1,
    /// Our command line worked, waited (fences, locks, the memory sweep) or
    /// was full: the title held at its presents for room in it
    /// (`wait_queue_us`).
    Line = 2,
    /// The card's work took the frame.
    Card = 3,
    /// Memory paging or storage (pager commits, storage faults, VRAM over budget).
    Paging = 4,
    /// Pipelines compiled or draws skipped while one was made.
    Compile = 5,
    /// The whole process stalled.
    Stall = 6,
    /// Not decided.
    Unknown = 0,
}

impl Cause {
    /// In the order of the legend (and of the colour slots).
    pub const ALL: [Cause; 7] = [Cause::Title, Cause::Line, Cause::Card, Cause::Paging, Cause::Compile, Cause::Stall, Cause::Unknown];

    pub fn code(self) -> u64 {
        self as u64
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

    /// Snake case, for JSON and CSS classes.
    pub fn key(self) -> &'static str {
        match self {
            Cause::Title => "title",
            Cause::Line => "line",
            Cause::Card => "card",
            Cause::Paging => "paging",
            Cause::Compile => "compile",
            Cause::Stall => "stall",
            Cause::Unknown => "unknown",
        }
    }

    /// In plain words.
    pub fn label(self) -> &'static str {
        match self {
            Cause::Title => "game threads late",
            Cause::Line => "our line slow or full",
            Cause::Card => "card work",
            Cause::Paging => "memory / storage",
            Cause::Compile => "shader compile",
            Cause::Stall => "process stall",
            Cause::Unknown => "not decided",
        }
    }

    /// A cause from a verdict's detector name, if it names one.
    pub fn of_detector(name: &str) -> Option<Cause> {
        let n = name.to_ascii_lowercase();
        Some(if n.contains("stall") {
            Cause::Stall
        } else if n.contains("compile") || n.contains("pipeline") || n.contains("shader") {
            Cause::Compile
        } else if n.contains("collapse") || n.contains("paging") || n.contains("storage") {
            // (Not memory_targets: "over 16 GB" spans most of a run and
            // explains no one frame.)
            Cause::Paging
        } else {
            return None;
        })
    }

    /// The fallback: which part of the frame's own columns explains most of
    /// the time over the baseline. Returns the cause, a confidence (0 to 1)
    /// and the evidence in words.
    pub fn guess(f: &FrameRec, baseline_us: u64) -> (Cause, f32, String) {
        let frame = f.get(Col::FrameUs);
        let excess = frame.saturating_sub(baseline_us).max(1) as f64;
        let ms = |v: u64| v as f64 / 1000.0;
        let stall = f.get(Col::StallUs);
        let compile = f.get(Col::CompileUs) + if f.get(Col::SkipBeingMade) > 0 { (excess * 0.3) as u64 } else { 0 };
        let waits = f.get(Col::WaitFenceUs)
            + f.get(Col::WaitLockUs)
            + f.get(Col::WaitQueueUs)
            + f.get(Col::WaitMemoryUs)
            + f.get(Col::WaitOtherUs);
        let line = waits.max(f.get(Col::LockHoldMaxUs));
        let card = f.get(Col::CardUs).saturating_sub(baseline_us);
        let paging = if f.get(Col::PagerCommits) > 0 || f.get(Col::StorageFaults) > 0 {
            (excess * 0.5) as u64 + f.get(Col::WaitMemoryUs)
        } else {
            0
        } + if f.get(Col::VramBudget) > 0 && f.get(Col::VramInUse) > f.get(Col::VramBudget) { (excess * 0.3) as u64 } else { 0 };
        let title = f.get(Col::TitleOffCpuUs).max(f.get(Col::PresentLateUs)).max(f.get(Col::WaitTitleUs));
        let scores = [
            (Cause::Stall, stall),
            (Cause::Compile, compile),
            (Cause::Card, card),
            (Cause::Line, line),
            (Cause::Paging, paging),
            (Cause::Title, title),
        ];
        let why = format!(
            "frame {:.1} ms vs {:.1} ms usual; card {:.1}, our line's waits {:.1} (title held at presents for room in our line {:.1}), compile {:.1}, stall {:.1}, title off-CPU {:.1}, pager commits {}",
            ms(frame),
            ms(baseline_us),
            ms(f.get(Col::CardUs)),
            ms(waits - f.get(Col::WaitQueueUs)),
            ms(f.get(Col::WaitQueueUs)),
            ms(f.get(Col::CompileUs)),
            ms(stall),
            ms(f.get(Col::TitleOffCpuUs)),
            f.get(Col::PagerCommits)
        );
        // A stall that covers half the excess decides it.
        if stall as f64 >= excess * 0.5 {
            return (Cause::Stall, 0.9, why);
        }
        let best = scores.iter().copied().max_by_key(|s| s.1).unwrap_or((Cause::Unknown, 0));
        let share = best.1 as f64 / excess;
        if share < 0.25 {
            return (Cause::Unknown, 0.0, why);
        }
        (best.0, (share.min(1.0) * 0.8) as f32, why)
    }
}

/// One hitch frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Hitch {
    pub frame: u64,
    pub us: u64,
    pub frame_us: u64,
    pub baseline_us: u64,
    pub cause: Cause,
    /// 0 to 1.
    pub confidence: f32,
    /// Where the cause came from: "event", "verdict <name>" or "frame columns".
    pub from: String,
    /// The evidence in words.
    pub why: String,
}

/// The run's frame-time numbers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub frames: u64,
    pub seconds: f64,
    pub mean_ms: f64,
    pub mean_fps: f64,
    pub median_ms: f64,
    pub p99_ms: f64,
    pub p999_ms: f64,
    /// The rate at the 99th percentile frame time (the overlay's definition).
    pub low1_fps: f64,
    pub low01_fps: f64,
    /// The highest frame rate: of the shortest counted frame (`max_fps`),
    /// and at the 1st percentile frame time (`high1_fps`, the "1% high",
    /// which one odd short frame does not move). Lane v154-lows.
    pub max_fps: f64,
    pub high1_fps: f64,
    /// Frames well over their neighbours (`feel::is_stutter`), a minute.
    pub stutters_per_min: f64,
    pub longest_ms: f64,
    pub longest_frame: u64,
    pub hitches: u64,
    pub hitches_per_min: f64,
    pub card_mean_ms: f64,
    /// Share of frames slower than 45 fps (22.2 ms), percent.
    pub slower_than_45_pct: f64,
    /// Frames over 18.2 ms (55 fps), over 20.0 ms (the 50 fps fallback), of
    /// 50 ms or more, and the first two as a percent of the frames (design
    /// D04, the lows toolkit; `detect::slow` counts the same).
    pub over_18_2: u64,
    pub over_20: u64,
    pub over_50: u64,
    pub over_18_2_pct: f64,
    pub over_20_pct: f64,
    /// Frames under a loading screen (left out of the numbers above).
    pub loading_frames: u64,
    /// Presents a second shown, frame generation's and gap frames included
    /// (the `presents` column, schema 2; 0: not recorded). The numbers above
    /// are the game's own frames only (2026-12-18).
    pub presented_fps: f64,
    /// Plan item M-1 (lane m-report, 2026-12-22): the best and worst 5-s
    /// windows, p90, smoothness ([`feel`]).
    pub feel: feel::Feel,
    /// Game frames with our menu open (left out of every number above).
    pub menu_frames: u64,
    pub menu_seconds: f64,
    /// Of them, hitches by the hitch rule ([`detect::hitch::menu_hitches`]).
    pub menu_hitches: u64,
}

impl Summary {
    /// The numbers of every run in one line (lane v154-lows): `0.1%
    /// low 41.2 fps · 1% low 52.0 · mean 61.8 · highest 142.9 (1% high
    /// 75.1) · 12 stutters · 2 hitches (frames of 50 ms or more) · 310
    /// frames over 18.2 ms (2.10%) · 120 over 20.0 ms (0.81%)`.
    pub fn user_numbers(&self) -> String {
        format!(
            "0.1% low {:.1} fps · 1% low {:.1} · mean {:.1} · highest {:.1} (1% high {:.1}) · {} stutters · {} hitches (frames of 50 ms or more) · {} frames over 18.2 ms ({:.2}%) · {} over 20.0 ms ({:.2}%)",
            self.low01_fps,
            self.low1_fps,
            self.mean_fps,
            self.max_fps,
            self.high1_fps,
            self.feel.stutters,
            self.over_50,
            self.over_18_2,
            self.over_18_2_pct,
            self.over_20,
            self.over_20_pct
        )
    }

    /// `menu open: N frames, X s, Y hitches (left out)`; empty without.
    pub fn menu_text(&self) -> String {
        if self.menu_frames == 0 {
            return String::new();
        }
        format!(
            "menu open: {} frames, {:.1} s, {} hitches (left out of the rates, lows, hitches and verdicts)",
            self.menu_frames, self.menu_seconds, self.menu_hitches
        )
    }
}

/// One point of the timeline: the slowest frame of a slice of time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimePoint {
    pub t_s: f64,
    pub frame: u64,
    pub max_ms: f64,
    pub mean_ms: f64,
}

/// A frame-time histogram bin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bin {
    pub lo_ms: f64,
    /// `f64::INFINITY` for the last.
    pub hi_ms: f64,
    pub frames: u64,
}

/// Memory at a moment (peaks of a slice).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MemPoint {
    pub t_s: f64,
    pub budget: u64,
    pub in_use: u64,
    pub ours: u64,
    pub holes: u64,
    pub on_bus: u64,
    /// The private working set (`ram_private`).
    pub ram: u64,
    /// VRAM the system counts for us that nothing of ours notes (schema 3).
    pub unknown: u64,
    /// Other programs' card memory (schema 3; 0: not sampled).
    pub others: u64,
    /// RAM as the goal counts it: private commit less the card's (schema 3).
    pub ram_cl: u64,
}

impl MemPoint {
    /// The RAM the goal reads: commit less card where the session records
    /// it ([`Report::ram_commit_less_card`]), else the working set.
    pub fn ram_goal(&self, commit_less_card: bool) -> u64 {
        if commit_less_card { self.ram_cl } else { self.ram }
    }
}

/// One row of the targets table (2026-12-18).
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub name: String,
    pub target: String,
    pub measured: String,
    /// `None`: not recorded.
    pub pass: Option<bool>,
}

impl Target {
    pub fn verdict(&self) -> &'static str {
        match self.pass {
            Some(true) => "pass",
            Some(false) => "FAIL",
            None => "not recorded",
        }
    }
}

/// The targets (the project's: Series X-like memory, 70 fps mean, 45 fps lows).
pub const VRAM_STEADY_GOAL: u64 = 11 << 30;
pub const VRAM_LINE: u64 = 15 << 30;
pub const FPS_GOAL: f64 = 70.0;
pub const FRAME_GOAL_MS: f64 = 1000.0 / FPS_GOAL;
pub const LOW_GOAL_FPS: f64 = 45.0;

/// Problems of one texture (a slot and address).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TexRow {
    pub slot: u64,
    pub address: u64,
    pub late_finds: u64,
    pub marked_finds: u64,
    pub reuploads: u64,
    /// Re-uploads found still changing afterwards (half-written).
    pub settled_differ: u64,
    pub shown_other: u64,
    pub stand_ins: u64,
    pub stand_in_max_us: u64,
    /// Format, width, height ([`unpack_fmt_w_h`]) from a re-upload, if seen.
    pub fmt_w_h: Option<(u32, u32, u32)>,
    pub bytes: u64,
    pub first_frame: u64,
    pub last_frame: u64,
    /// The first few event ids.
    pub events: Vec<u64>,
}

impl TexRow {
    /// How bad it looks (the table's order). A slot shown another texture
    /// weighs nothing: by design, the slot keeps its previous texture while
    /// the new one waits (2026-12-18).
    pub fn score(&self) -> u64 {
        self.settled_differ * 10 + self.stand_ins * 3 + self.marked_finds * 2 + self.late_finds + self.reuploads
    }
}

/// A mark (F4, a hotkey, a test script).
#[derive(Clone, Debug, PartialEq)]
pub struct MarkRow {
    pub n: u64,
    pub frame: u64,
    pub us: u64,
    pub label: String,
    pub event: u64,
}

/// A case folder an earlier version wrote (`<session>.cases/case-<n>/` with
/// `case.md` and optionally `thumb.png` / `thumb.jpg`).
#[derive(Clone, Debug, PartialEq)]
pub struct CaseRef {
    pub n: u64,
    pub dir: PathBuf,
    /// `case.md`'s first line.
    pub title: String,
    pub thumb: Option<PathBuf>,
}

/// Everything the pages show.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub session: String,
    /// The first part's path.
    pub path: PathBuf,
    pub build: String,
    pub started_unix_ms: u64,
    pub parts: usize,
    pub pc: Vec<(String, String)>,
    /// Switches set for the run (all `MUD_*`/`CMAC_*` set are not defaults).
    pub switches: Vec<(String, String)>,
    /// Settings changed while running (last value).
    pub settings: Vec<(String, String)>,
    /// Other facts (last value of each meta key, threads left out).
    pub meta: Vec<(String, String)>,
    /// Problems of the recording itself (truncated, lost records …).
    pub health: Vec<String>,
    pub summary: Summary,
    pub timeline: Vec<TimePoint>,
    pub histogram: Vec<Bin>,
    /// Every hitch, in time order.
    pub hitches: Vec<Hitch>,
    pub verdicts: Vec<Verdict>,
    pub memory: Vec<MemPoint>,
    /// The peak of each memory column over the run.
    pub memory_peak: MemPoint,
    /// How far `ours` can be trusted (schema 3 / upgraded: split by owner).
    pub ours: Option<detect::memory::Ours>,
    /// The largest owners at the frame of the highest VRAM in use (unknown
    /// among them), largest first, at most 3 (schema 3).
    pub owners_at_peak: Vec<(String, u64)>,
    /// RAM is `ram_commit_less_card` (true) or the working set (false).
    pub ram_commit_less_card: bool,
    /// Pass/fail against the targets.
    pub targets: Vec<Target>,
    /// Columns with no source yet (reserved, or named by the session's
    /// `bb.columns_without_source`).
    pub no_source: Vec<String>,
    /// The median VRAM in use over the game frames (the steady level).
    pub vram_median: u64,
    pub textures: Vec<TexRow>,
    /// Texture rows before the table's cut.
    pub texture_total: usize,
    /// (kind name, count), most first.
    pub event_counts: Vec<(String, u64)>,
    pub marks: Vec<MarkRow>,
    pub cases: Vec<CaseRef>,
    /// Armed frames' draw tables (F4 / Ctrl+F4; [`attr`]), as HTML and
    /// markdown, empty when none was armed (2026-12-18).
    pub draw_tables_html: String,
    pub draw_tables_md: String,
    /// The windows over the texture pool against the card texture copies
    /// (`MUD_WINDOW_CENSUS`, plan Phase G item 2; empty without a census).
    pub window_census_html: String,
    pub window_census_md: String,
    /// The run's slowest game frames, each with its cause (lane
    /// rw-lows-worst, `detect::worst`).
    pub worst_frames: Vec<detect::worst::Row>,
    /// The A/B section: `MUD_AB`'s phases side by side (lane bb-ab; `None`
    /// without `MUD_AB`).
    pub ab: Option<ab::AbReport>,
    /// The fixed benchmark's window (`MUD_BENCH_RUN`'s marks), if the run marked one.
    pub bench: Option<bench::Bench>,
    /// The city route (`MUD_ROUTE`), if the run flew one.
    pub route: Option<route::Route>,
    /// The run's conditions: the fast cores' clock, other processes' load
    /// (event 521; lane m-report; `None`: not sampled).
    pub conditions: Option<detect::conditions::Conditions>,
    /// The run's scene conditions (event 522 and the frames' draws; lane
    /// fx-report), what `--compare` checks before judging two runs.
    pub scene: detect::scene::Scene,
    /// The lows toolkit (design D04): slow frames over 18.2 / 20.0 ms by
    /// class, the 1% and 0.1% lows by class ([`detect::slow::lows`]).
    pub lows: detect::slow::Lows,
}

impl Report {
    /// 2026-12-27 (the next plan's risk-10): the card the header names (`card`, else the engine's
    /// `gpu`, in `pc` or the meta).
    pub fn card(&self) -> Option<&str> {
        ["card", "gpu"].iter().find_map(|k| self.pc.iter().chain(&self.meta).find(|p| p.0 == *k)).map(|p| p.1.as_str())
    }

    /// 2026-12-27 (the next plan's risk-10): the card driver's version the header records (`pc`'s
    /// `driver`, the engine's black box writes it at the start), for the stamp on every verdict.
    pub fn driver(&self) -> Option<&str> {
        self.pc.iter().chain(&self.meta).find(|p| p.0 == "driver").map(|p| p.1.as_str()).filter(|d| !d.is_empty())
    }

    /// The driver stamp's words: the version, or `not recorded`.
    pub fn driver_text(&self) -> &str {
        self.driver().unwrap_or("not recorded")
    }

    /// The memory peaks in words (md and html; 2026-12-18): VRAM in use,
    /// budget, ours (and whether it is split), not noted by us, the top
    /// owners at the peak, holes, windows on the bus, RAM and its source.
    pub fn memory_text(&self) -> String {
        use detect::memory::Ours;
        let m = &self.memory_peak;
        let ours = match self.ours {
            Some(Ours::Split) => format!("ours {:.2} GB (the system's count less what we do not note), not noted by us {:.2} GB", gb(m.ours), gb(m.unknown)),
            Some(Ours::Total) => format!("ours {:.2} GB (owners not recorded)", gb(m.ours)),
            _ => format!("ours not split ({:.2} GB recorded: textures, tiles and targets only)", gb(m.ours)),
        };
        let owners = if self.owners_at_peak.is_empty() {
            String::new()
        } else {
            let v: Vec<String> = self.owners_at_peak.iter().map(|(n, b)| format!("{n} {:.2} GB", gb(*b))).collect();
            format!(" · largest at the peak: {}", v.join(", "))
        };
        format!(
            "VRAM in use {:.2} GB (lowest budget {:.2} GB, median {:.2} GB) · {ours}{owners} · pool holes {:.2} GB · windows on the bus {}{} · RAM {:.2} GB ({})",
            gb(m.in_use),
            gb(m.budget),
            gb(self.vram_median),
            gb(m.holes),
            m.on_bus,
            if m.others > 0 { format!(" · other programs {:.2} GB", gb(m.others)) } else { String::new() },
            gb(m.ram_goal(self.ram_commit_less_card)),
            if self.ram_commit_less_card { "private commit less the card's" } else { "working set; commit less card not recorded" }
        )
    }

    /// The slowest hitches, slowest first.
    pub fn top_hitches(&self, n: usize) -> Vec<&Hitch> {
        let mut v: Vec<&Hitch> = self.hitches.iter().collect();
        v.sort_by(|a, b| b.frame_us.cmp(&a.frame_us).then(a.frame.cmp(&b.frame)));
        v.truncate(n);
        v
    }

    /// Hitches per cause, in [`Cause::ALL`] order (zero counts left out).
    pub fn hitch_causes(&self) -> Vec<(Cause, u64)> {
        Cause::ALL
            .iter()
            .map(|c| (*c, self.hitches.iter().filter(|h| h.cause == *c).count() as u64))
            .filter(|c| c.1 > 0)
            .collect()
    }

    /// Verdicts per severity, worst first.
    pub fn verdict_counts(&self) -> Vec<(Severity, usize)> {
        [Severity::Critical, Severity::Problem, Severity::Warning, Severity::Info]
            .iter()
            .map(|s| (*s, self.verdicts.iter().filter(|v| v.severity == *s).count()))
            .filter(|c| c.1 > 0)
            .collect()
    }
}

/// A sorted slice's value at share `q` (the overlay's percentile).
/// (`pub(crate)`: the lows toolkit, `detect::slow`, uses the same one so its
/// numbers match the summary line; design D04.)
pub(crate) fn at(sorted: &[u64], q: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    sorted[((sorted.len() as f64 * q) as usize).min(sorted.len() - 1)]
}

fn is_loading(f: &FrameRec) -> bool {
    f.get(Col::Flags) & flags::LOADING != 0
}

/// The frames counted: the game's own (not generated), not under a loading
/// screen or the title's UI only, with a frame time. A frame flagged LOADING
/// whose 32-frame window drew as the world does counts (the title's loading
/// state read 1 under world frames before 2026-12-18: session-1797635181 had
/// 2,736 such frames; `crate::schema::ui_only::world_frames`).
///
/// Frames with our menu open ([`flags::OUR_MENU`]) are left out too (lane
/// m-report, 2026-12-22: 86 of drive 26's 96 card spikes came with the F1
/// menu open); [`Summary::menu_frames`] lists them apart.
fn counted(frames: &[FrameRec]) -> impl Iterator<Item = &FrameRec> {
    frames.iter().zip(counted_mask(frames)).filter(|(_, c)| *c).map(|(f, _)| f)
}

/// Whether each frame is counted ([`counted`]), by place (lane
/// rw-lows-worst's worst frames).
pub(crate) fn counted_mask(frames: &[FrameRec]) -> Vec<bool> {
    let world = crate::schema::ui_only::world_frames(frames);
    frames
        .iter()
        .zip(world)
        .map(|(f, w)| (w || !is_loading(f)) && f.get(Col::Flags) & (flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::FrameUs) > 0)
        .collect()
}

/// Whether each frame is a game frame but for our menu open over it
/// ([`counted_mask`] with the menu flag asked for instead), by place.
pub(crate) fn menu_mask(frames: &[FrameRec]) -> Vec<bool> {
    let world = crate::schema::ui_only::world_frames(frames);
    frames
        .iter()
        .zip(world)
        .map(|(f, w)| {
            (w || !is_loading(f))
                && f.get(Col::Flags) & flags::GENERATED == 0
                && f.get(Col::Flags) & flags::OUR_MENU != 0
                && f.get(Col::FrameUs) > 0
        })
        .collect()
}

fn summary(frames: &[FrameRec], hitches: usize) -> Summary {
    let mut times: Vec<u64> = counted(frames).map(|f| f.get(Col::FrameUs)).collect();
    let n = times.len();
    let world = crate::schema::ui_only::world_frames(frames);
    let loading_frames = frames.iter().zip(&world).filter(|(f, w)| is_loading(f) && !**w).count() as u64;
    // (Our menu's frames apart; lane m-report.)
    let menu = menu_mask(frames);
    let menu_frames = menu.iter().filter(|m| **m).count() as u64;
    let menu_seconds = frames.iter().zip(&menu).filter(|(_, m)| **m).map(|(f, _)| f.get(Col::FrameUs)).sum::<u64>() as f64 / 1e6;
    let menu_hitches = detect::hitch::menu_hitches(frames).len() as u64;
    let out = Summary { loading_frames, menu_frames, menu_seconds, menu_hitches, ..Summary::default() };
    if n == 0 {
        return out;
    }
    let fs: Vec<&FrameRec> = counted(frames).collect();
    let feel = feel::of(&fs);
    let total: u64 = times.iter().sum();
    let longest = counted(frames).max_by_key(|f| f.get(Col::FrameUs)).map(|f| (f.get(Col::FrameUs), f.frame())).unwrap_or_default();
    let card: Vec<u64> = counted(frames).map(|f| f.get(Col::CardUs)).collect();
    let slow = times.iter().filter(|&&t| t > 22_222).count();
    // (Design D04: over 18.2 ms and 20.0 ms strictly, 50 ms or more.)
    let over_18_2 = times.iter().filter(|&&t| t > crate::detect::slow::SLOW_US).count() as u64;
    let over_20 = times.iter().filter(|&&t| t > crate::detect::slow::FALLBACK_US).count() as u64;
    let over_50 = times.iter().filter(|&&t| t >= crate::detect::slow::FULL_US).count() as u64;
    times.sort_unstable();
    let ms = |us: u64| us as f64 / 1000.0;
    let fps = |us: u64| if us == 0 { 0.0 } else { 1e6 / us as f64 };
    let seconds = total as f64 / 1e6;
    let mean_us = total as f64 / n as f64;
    Summary {
        frames: n as u64,
        seconds,
        mean_ms: mean_us / 1000.0,
        mean_fps: if mean_us > 0.0 { 1e6 / mean_us } else { 0.0 },
        median_ms: ms(at(&times, 0.5)),
        p99_ms: ms(at(&times, 0.99)),
        p999_ms: ms(at(&times, 0.999)),
        low1_fps: fps(at(&times, 0.99)),
        low01_fps: fps(at(&times, 0.999)),
        max_fps: fps(times[0]),
        high1_fps: fps(at(&times, 0.01)),
        stutters_per_min: if seconds > 0.0 { feel.stutters as f64 * 60.0 / seconds } else { 0.0 },
        longest_ms: ms(longest.0),
        longest_frame: longest.1,
        hitches: hitches as u64,
        hitches_per_min: if seconds > 0.0 { hitches as f64 * 60.0 / seconds } else { 0.0 },
        card_mean_ms: card.iter().sum::<u64>() as f64 / card.len() as f64 / 1000.0,
        slower_than_45_pct: slow as f64 * 100.0 / n as f64,
        over_18_2,
        over_20,
        over_50,
        over_18_2_pct: over_18_2 as f64 * 100.0 / n as f64,
        over_20_pct: over_20 as f64 * 100.0 / n as f64,
        loading_frames,
        presented_fps: if seconds > 0.0 { counted(frames).map(|f| f.get(Col::Presents)).sum::<u64>() as f64 / seconds } else { 0.0 },
        feel,
        ..out
    }
}

/// The x axes' zero: the session's start (times stay session times, as the
/// hitches', marks' and verdicts' are).
fn t0(_frames: &[FrameRec]) -> u64 {
    0
}

fn timeline(frames: &[FrameRec]) -> Vec<TimePoint> {
    let fs: Vec<&FrameRec> = counted(frames).collect();
    if fs.is_empty() {
        return Vec::new();
    }
    let start = t0(frames);
    let per = fs.len().div_ceil(TIMELINE_POINTS).max(1);
    fs.chunks(per)
        .map(|c| {
            let worst = c.iter().max_by_key(|f| f.get(Col::FrameUs)).unwrap();
            let mean = c.iter().map(|f| f.get(Col::FrameUs)).sum::<u64>() as f64 / c.len() as f64;
            TimePoint {
                t_s: worst.time_us().saturating_sub(start) as f64 / 1e6,
                frame: worst.frame(),
                max_ms: worst.ms(Col::FrameUs),
                mean_ms: mean / 1000.0,
            }
        })
        .collect()
}

/// Bin edges in ms: 2 ms steps to 50, then 50-66.7, 66.7-100, 100+.
fn histogram(frames: &[FrameRec]) -> Vec<Bin> {
    let mut edges: Vec<f64> = (0..=25).map(|i| i as f64 * 2.0).collect();
    edges.extend([66.7, 100.0, f64::INFINITY]);
    let mut bins: Vec<Bin> = edges.windows(2).map(|w| Bin { lo_ms: w[0], hi_ms: w[1], frames: 0 }).collect();
    for f in counted(frames) {
        let ms = f.ms(Col::FrameUs);
        if let Some(b) = bins.iter_mut().find(|b| ms >= b.lo_ms && ms < b.hi_ms) {
            b.frames += 1;
        }
    }
    // Leave out the empty bins at both ends (keep at least the 60 fps area).
    while bins.len() > 1 && bins.last().is_some_and(|b| b.frames == 0) {
        bins.pop();
    }
    let first = bins.iter().position(|b| b.frames > 0 || b.hi_ms >= 16.0).unwrap_or(0);
    bins.drain(..first);
    bins
}

/// The lows toolkit's numbers (design D04) over the whole session.
fn lows(s: &Session) -> detect::slow::Lows {
    let view = detect::View { frames: s.frames(), events: s.events(), history: &[], source: detect::Source::Session(s), online: false };
    // (The detectors just computed it over the same slices: reused.)
    (*detect::slow::shared(&view)).clone()
}

/// Every hitch: the hitch detector's ([`detect::hitch::attribute`]: at least
/// 50 ms and 1.6 times the typical frame, scored against the causes), plus
/// frames a producer flagged (a `Hitch` event or [`flags::HITCH`]) that the
/// rule did not take. A `Hitch` event's cause wins; a cause left unknown takes
/// that of a verdict covering the frame (a stall, a compile, a memory one).
fn hitches(s: &Session, verdicts: &[Verdict]) -> Vec<Hitch> {
    let history = detect::history::build(s.frames());
    let view = detect::View {
        frames: s.frames(),
        events: s.events(),
        history: &history,
        source: detect::Source::Session(s),
        online: false,
    };
    let hitch_events: HashMap<u64, &EventRec> = s.events_of(EventKind::Hitch).map(|e| (e.frame as u64, e)).collect();
    let mut out: Vec<Hitch> = detect::hitch::attribute(&view)
        .into_iter()
        .map(|h| Hitch {
            frame: h.frame,
            us: h.us,
            frame_us: h.frame_us,
            baseline_us: h.typical_us,
            cause: Cause::from_code(h.cause as u64),
            confidence: h.confidence,
            from: "hitch detector".into(),
            why: if h.parts.is_empty() { h.text() } else { h.parts.join(", ") },
        })
        .collect();
    // Flagged frames the rule did not take.
    let taken: std::collections::HashSet<u64> = out.iter().map(|h| h.frame).collect();
    let mut prev_us = 0;
    for f in counted(s.frames()) {
        let frame = f.frame();
        let event = hitch_events.get(&frame);
        if !taken.contains(&frame) && (event.is_some() || f.get(Col::Flags) & flags::HITCH != 0) {
            let base = event.map_or(0, |e| e.p[1]).max(prev_us.min(f.get(Col::FrameUs)));
            let (cause, confidence, why) = Cause::guess(f, base);
            out.push(Hitch {
                frame,
                us: f.time_us(),
                frame_us: f.get(Col::FrameUs),
                baseline_us: base,
                cause,
                confidence,
                from: "flagged; frame columns".into(),
                why,
            });
        }
        prev_us = f.get(Col::FrameUs);
    }
    out.sort_by_key(|h| (h.us, h.frame));
    for h in &mut out {
        if let Some(e) = hitch_events.get(&h.frame) {
            let c = Cause::from_code(e.p[2]);
            if c != Cause::Unknown {
                h.cause = c;
                h.confidence = (e.p[3].min(100) as f32) / 100.0;
                h.from = "hitch event".into();
            }
            if e.p[1] > 0 {
                h.baseline_us = e.p[1];
            }
        }
        if h.cause == Cause::Unknown {
            let covering = verdicts.iter().filter(|v| v.frames.0 <= h.frame && h.frame <= v.frames.1.max(v.frames.0));
            if let Some((v, c)) = covering.filter_map(|v| Cause::of_detector(v.detector).map(|c| (v, c))).next() {
                h.cause = c;
                h.confidence = v.confidence;
                h.from = format!("verdict {}", v.detector);
            }
        }
    }
    out
}

fn memory(frames: &[FrameRec]) -> (Vec<MemPoint>, MemPoint) {
    let start = t0(frames);
    let point = |c: &[FrameRec]| {
        let max = |col: Col| c.iter().map(|f| f.get(col)).max().unwrap_or(0);
        MemPoint {
            t_s: c.last().map_or(0, |f| f.time_us().saturating_sub(start)) as f64 / 1e6,
            budget: c.iter().map(|f| f.get(Col::VramBudget)).filter(|&b| b > 0).min().unwrap_or(0),
            in_use: max(Col::VramInUse),
            ours: max(Col::VramOurs),
            holes: max(Col::VramHoles),
            on_bus: max(Col::VramOnBus),
            ram: max(Col::RamPrivate),
            unknown: max(Col::VramUnknown),
            others: max(Col::VramOthers),
            ram_cl: max(Col::RamCommitLessCard),
        }
    };
    let peak = point(frames);
    let any = frames.iter().any(|f| {
        [Col::VramBudget, Col::VramInUse, Col::VramOurs, Col::RamPrivate, Col::VramHoles, Col::VramOnBus, Col::RamCommitLessCard]
            .iter()
            .any(|c| f.get(*c) > 0)
    });
    if !any {
        return (Vec::new(), MemPoint::default());
    }
    let per = frames.len().div_ceil(MEMORY_POINTS).max(1);
    (frames.chunks(per).map(point).collect(), peak)
}

/// The largest owners (and unknown) at the frame of the highest VRAM in use.
fn owners_at_peak(frames: &[FrameRec]) -> Vec<(String, u64)> {
    let Some(f) = frames.iter().filter(|f| f.get(Col::VramInUse) > 0).max_by_key(|f| f.get(Col::VramInUse)) else { return Vec::new() };
    let owners: Vec<u64> = detect::history::OWNERS.iter().map(|(c, _)| f.get(*c)).collect();
    detect::history::top_owners(&owners, f.get(Col::VramUnknown), 3).into_iter().map(|(n, b)| (n.to_owned(), b)).collect()
}

/// The median VRAM in use over the game frames that record it.
fn vram_median(frames: &[FrameRec]) -> u64 {
    let mut v: Vec<u64> = counted(frames).map(|f| f.get(Col::VramInUse)).filter(|b| *b > 0).collect();
    v.sort_unstable();
    at(&v, 0.5)
}

/// The pass/fail table.
fn targets(s: &Summary, peak: &MemPoint, median: u64, cl: bool) -> Vec<Target> {
    let gb_row = |name: &str, goal: u64, v: u64| Target {
        name: name.to_owned(),
        target: format!("≤ {:.0} GB", gb(goal)),
        measured: if v > 0 { format!("{:.2} GB", gb(v)) } else { "-".into() },
        pass: (v > 0).then_some(v <= goal),
    };
    let fps = s.frames > 0;
    let ram = peak.ram_goal(cl);
    vec![
        gb_row("VRAM in use, peak", VRAM_GOAL, peak.in_use),
        gb_row("VRAM in use, steady (median)", VRAM_STEADY_GOAL, median),
        gb_row("VRAM in use, peak (hard line)", VRAM_LINE, peak.in_use),
        gb_row(
            if cl { "RAM, peak (private commit less the card's)" } else { "RAM, peak (working set: commit less card not recorded)" },
            RAM_GOAL,
            ram,
        ),
        Target {
            name: "mean fps (game frames)".into(),
            target: format!("≥ {FPS_GOAL:.0}"),
            measured: if fps { format!("{:.1}", s.mean_fps) } else { "-".into() },
            pass: fps.then_some(s.mean_fps >= FPS_GOAL),
        },
        Target {
            name: "median frame".into(),
            target: format!("≤ {FRAME_GOAL_MS:.1} ms"),
            measured: if fps { format!("{:.1} ms", s.median_ms) } else { "-".into() },
            pass: fps.then_some(s.median_ms <= FRAME_GOAL_MS),
        },
        Target {
            name: "1% low".into(),
            target: format!("≥ {LOW_GOAL_FPS:.0} fps"),
            measured: if fps { format!("{:.1} fps", s.low1_fps) } else { "-".into() },
            pass: fps.then_some(s.low1_fps >= LOW_GOAL_FPS),
        },
    ]
}

/// Columns with no source yet: the schema's reserved ones still all zero,
/// and those the session's `bb.columns_without_source` names.
fn no_source(s: &Session) -> Vec<String> {
    let mut v: Vec<String> = crate::schema::RESERVED_SOURCES
        .iter()
        .filter(|c| s.frames().iter().all(|f| f.get(**c) == 0))
        .map(|c| c.name().to_owned())
        .collect();
    if let Some(m) = s.meta_value("bb.columns_without_source") {
        for n in m.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            if !v.iter().any(|x| x == n) {
                v.push(n.to_owned());
            }
        }
    }
    v
}

fn textures(s: &Session) -> (Vec<TexRow>, usize) {
    let mut rows: BTreeMap<(u64, u64), TexRow> = BTreeMap::new();
    for e in s.events() {
        let Some(kind) = e.kind() else { continue };
        let (slot, addr) = (e.p[0], e.p[1]);
        let r = match kind {
            EventKind::LateFind
            | EventKind::MarkedFind
            | EventKind::Reupload
            | EventKind::ReuploadSettled
            | EventKind::SlotShownOther
            | EventKind::StandInBegin
            | EventKind::StandInEnd => rows.entry((slot, addr)).or_insert_with(|| TexRow {
                slot,
                address: addr,
                first_frame: e.frame as u64,
                ..TexRow::default()
            }),
            _ => continue,
        };
        r.last_frame = e.frame as u64;
        if r.events.len() < 5 {
            r.events.push(e.id);
        }
        match kind {
            // (Late and marked finds carry the format, width and height in p3,
            // as re-uploads do.)
            EventKind::LateFind | EventKind::MarkedFind | EventKind::Reupload => {
                match kind {
                    EventKind::LateFind => r.late_finds += 1,
                    EventKind::MarkedFind => r.marked_finds += 1,
                    _ => {
                        r.reuploads += 1;
                        r.bytes = r.bytes.max(e.p[2]);
                    }
                }
                if e.p[3] != 0 && (r.fmt_w_h.is_none() || kind == EventKind::Reupload) {
                    r.fmt_w_h = Some(unpack_fmt_w_h(e.p[3]));
                }
            }
            EventKind::ReuploadSettled => r.settled_differ += u64::from(e.p[2] != 0),
            EventKind::SlotShownOther => r.shown_other += 1,
            EventKind::StandInBegin => r.stand_ins += 1,
            EventKind::StandInEnd => r.stand_in_max_us = r.stand_in_max_us.max(e.p[3]),
            _ => {}
        }
    }
    let mut v: Vec<TexRow> = rows.into_values().filter(|r| r.score() > 0).collect();
    v.sort_by(|a, b| b.score().cmp(&a.score()).then(a.first_frame.cmp(&b.first_frame)));
    let total = v.len();
    v.truncate(TEXTURE_ROWS);
    (v, total)
}

/// A kind's name: this build's table, else the file's header, else its
/// code; codes reserved for a lane ([`crate::schema::reserved_events`]) say
/// "lane <name> code N" (2026-12-18).
fn kind_name(s: &Session, code: u16) -> String {
    if let Some(k) = EventKind::from_code(code) {
        return k.name().to_owned();
    }
    let named = s.header.event_kinds.iter().find(|k| k.0 == code).map(|k| k.1.clone());
    match (crate::schema::reserved_events::lane_of(code), named) {
        (Some(lane), Some(n)) => format!("{n} (lane {lane} code {code})"),
        (Some(lane), None) => format!("lane {lane} code {code}"),
        (None, Some(n)) => n,
        (None, None) => format!("code {code}"),
    }
}

fn event_counts(s: &Session) -> Vec<(String, u64)> {
    let mut by: BTreeMap<u16, u64> = BTreeMap::new();
    for e in s.events() {
        *by.entry(e.kind).or_default() += 1;
    }
    let mut v: Vec<(String, u64)> = by.into_iter().map(|(k, n)| (kind_name(s, k), n)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

fn marks(s: &Session) -> Vec<MarkRow> {
    s.events_of(EventKind::Mark)
        .map(|e| MarkRow {
            n: e.p[0],
            frame: e.frame as u64,
            us: e.us,
            label: s.note(e.id).unwrap_or_default().to_owned(),
            event: e.id,
        })
        .collect()
}

/// Verdicts recorded while running ([`EventKind::Verdict`]) that the offline
/// run did not find again (same detector and first frame).
fn online_verdicts(s: &Session, offline: &[Verdict]) -> Vec<Verdict> {
    let mut out: Vec<Verdict> = Vec::new();
    for e in s.events_of(EventKind::Verdict) {
        let id = e.p[0] as u16;
        let first = e.p[3];
        if offline.iter().chain(&out).any(|v| v.detector_id == id && v.frames.0 == first) {
            continue;
        }
        // (Older builds' compile verdicts on the start, frames 0 and 1, are
        // left out as the offline detector now leaves them; 2026-12-18.)
        if id == 40 && first < detect::compile::FIRST_GAME_FRAME {
            continue;
        }
        let name = detect::DETECTORS.iter().find(|d| d.id == id).map_or("online", |d| d.name);
        let note = s.note(e.id).unwrap_or_default();
        out.push(Verdict {
            detector: name,
            detector_id: id,
            severity: Severity::from_code(e.p[1]).unwrap_or_default(),
            title: if note.is_empty() { format!("{name} (recorded while running)") } else { note.to_owned() },
            what: "Recorded by the online detector while the game ran.".into(),
            cause: String::new(),
            confidence: e.p[2].min(100) as f32 / 100.0,
            frames: (first, first),
            us: (e.us, e.us),
            events: vec![e.id],
            key: format!("online-{id}-{first}"),
            ..Verdict::default()
        });
    }
    out
}

/// Case folders of a session (phase 2): `<dir>/<session>.cases/case-<n>/`.
pub fn find_cases(dir: &Path, session: &str) -> Vec<CaseRef> {
    let root = dir.join(format!("{session}.cases"));
    let Ok(rd) = std::fs::read_dir(&root) else { return Vec::new() };
    let mut v: Vec<CaseRef> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let n: u64 = name.strip_prefix("case-")?.parse().ok()?;
            let dir = e.path();
            let title = std::fs::read_to_string(dir.join("case.md"))
                .ok()
                .and_then(|t| t.lines().next().map(|l| l.trim_start_matches('#').trim().to_owned()))
                .unwrap_or_else(|| name.clone());
            let thumb = ["thumb.png", "thumb.jpg"].iter().map(|t| dir.join(t)).find(|p| p.is_file());
            Some(CaseRef { n, dir, title, thumb })
        })
        .collect();
    v.sort_by_key(|c| c.n);
    v
}

fn health(s: &Session) -> Vec<String> {
    let mut h = Vec::new();
    if s.truncated {
        h.push("The last file ends mid-write (the game was closed or killed while writing); read up to its last whole second.".into());
    }
    if s.bad_chunks > 0 {
        h.push(format!("{} damaged chunk(s) skipped.", s.bad_chunks));
    }
    if s.stats.frames_lost > 0 || s.stats.events_lost > 0 {
        h.push(format!(
            "Lost in memory before writing: {} frame records, {} events (raise MUD_BB_MB).",
            s.stats.frames_lost, s.stats.events_lost
        ));
    }
    if s.stats.notes_lost > 0 || s.stats.strings_dropped > 0 {
        h.push(format!("Notes lost: {}, strings not kept: {}.", s.stats.notes_lost, s.stats.strings_dropped));
    }
    // (Step A5, 2026-12-19: each second put on the disk itself, so a PC
    // freeze keeps all but the last one.)
    if s.stats.syncs_slow > 0 {
        h.push(format!(
            "{} of {} disk syncs took 50 ms or more (worst {} ms; on the black box's own thread, not a frame's): the disk was busy.",
            s.stats.syncs_slow,
            s.stats.syncs,
            s.stats.sync_max_us / 1000
        ));
    }
    if s.stats.syncs == 0 && s.frames().len() > 600 {
        h.push("Not put on the disk each second (MUD_BB_SYNC=0, or a build before 2026-12-19): a PC freeze may have lost its last seconds.".into());
    }
    if !s.frames().is_empty()
        && s.events_of(EventKind::GpuProcs).next().is_none()
        && s.frames().iter().all(|f| f.get(Col::VramOthers) == 0)
    {
        // (Step A4, 2026-12-19: `MUD_BB_GPU_PROCS` unset no longer samples;
        // each sample cost a hitch of about 4.6 ms.)
        h.push(
            "Other programs' use of the card was not sampled (MUD_BB_GPU_PROCS unset or 0; `budget` samples at each budget change, at a hitch of about 4.6 ms each).".into(),
        );
    }
    if !s.unknown_columns.is_empty() {
        h.push(format!("Columns this build does not know (left out): {}.", s.unknown_columns.join(", ")));
    }
    if s.header.part > 0 {
        h.push(format!("The session's first {} part(s) were deleted to keep the folder under its cap.", s.header.part));
    }
    if s.frames().is_empty() {
        h.push("No frame records: the session has no frames (the game did not reach a frame, or the black box was off).".into());
    }
    h
}

/// Builds the report of a session.
pub fn build(s: &Session) -> Report {
    let mut verdicts = detect::run_all(s);
    verdicts.extend(online_verdicts(s, &verdicts));
    // (Merged per detector and kind, ranked; 2026-12-18.)
    let verdicts = detect::rank::consolidate(verdicts);
    let hitches = hitches(s, &verdicts);
    let (memory, memory_peak) = memory(s.frames());
    let (textures, texture_total) = textures(s);
    let mut last: BTreeMap<&str, &str> = BTreeMap::new();
    for m in &s.meta {
        last.insert(&m.key, &m.value);
    }
    let settings = last
        .iter()
        .filter_map(|(k, v)| k.strip_prefix("setting.").map(|k| (k.to_owned(), (*v).to_owned())))
        .collect();
    let meta = last
        .iter()
        .filter(|(k, _)| !k.starts_with("setting.") && !k.starts_with("thread."))
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let path = s.parts.first().cloned().unwrap_or_default();
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let summary = summary(s.frames(), hitches.len());
    let cl = s.frames().iter().any(|f| f.get(Col::RamCommitLessCard) > 0);
    let median = vram_median(s.frames());
    Report {
        targets: targets(&summary, &memory_peak, median, cl),
        vram_median: median,
        ram_commit_less_card: cl,
        ours: (!memory.is_empty()).then(|| detect::memory::Ours::of_session(s)),
        owners_at_peak: owners_at_peak(s.frames()),
        no_source: no_source(s),
        session: s.header.session.clone(),
        path,
        build: s.header.build.clone(),
        started_unix_ms: s.header.started_unix_ms,
        parts: s.parts.len(),
        pc: s.header.pc.clone(),
        switches: s.header.switches.clone(),
        settings,
        meta,
        health: health(s),
        summary,
        timeline: timeline(s.frames()),
        histogram: histogram(s.frames()),
        verdicts,
        memory,
        memory_peak,
        textures,
        texture_total,
        event_counts: event_counts(s),
        marks: marks(s),
        cases: find_cases(&dir, &s.header.session),
        draw_tables_html: attr::html(&attr::tables(s)),
        draw_tables_md: attr::md(&attr::tables(s)),
        window_census_html: detect::mem_census::section_html(s),
        window_census_md: detect::mem_census::section_md(s),
        worst_frames: detect::worst::worst(s.frames(), &counted_mask(s.frames()), s.events(), detect::worst::ROWS),
        ab: ab::build(s, &hitches),
        bench: bench::build(s),
        route: route::build(s),
        conditions: detect::conditions::Conditions::of(s.events().iter()),
        scene: detect::scene::Scene::of(s.frames(), &counted_mask(s.frames()), s.events(), bench::window(s).map(|(_, a, b)| (a, b))),
        lows: lows(s),
        hitches,
    }
}

/// Where a session's report goes by default: `<dir>/<session>.html` (`ext` = "html", "md", "json").
pub fn default_out(r: &Report, ext: &str) -> PathBuf {
    let dir = r.path.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = if r.session.is_empty() { "session".to_owned() } else { r.session.clone() };
    dir.join(format!("{name}.{ext}"))
}

/// Builds and writes the HTML report of the session at `path` (any part)
/// next to it; returns the page's path.
pub fn write_for(path: &Path) -> io::Result<PathBuf> {
    // (Old sessions get their memory columns from the play log: `crate::upgrade`.)
    let s = crate::upgrade::open(path)?;
    let r = build(&s);
    let out = default_out(&r, "html");
    std::fs::write(&out, html::page(&r))?;
    Ok(out)
}

/// The end-of-run report: this process's session ([`crate::session_path`]),
/// else the newest session in the black box's folder
/// ([`crate::store::default_dir`]) → `<session>.html` next to it. Call it
/// after [`crate::stop`] (the files are complete then). Never panics; `None`
/// when there is no session, an error for one over [`MISSING_MOST_BYTES`].
pub fn write_latest() -> io::Result<Option<PathBuf>> {
    if let Some(p) = crate::session_path() {
        small_enough(p)?;
        return match std::panic::catch_unwind(|| write_for(p)) {
            Ok(r) => r.map(Some),
            Err(_) => Err(io::Error::other("the report panicked")),
        };
    }
    write_latest_in(&crate::store::default_dir())
}

/// Sessions larger than this (all parts) are not reported at the end of their
/// run ([`write_latest`]) nor at the next start ([`write_missing`]): reading
/// one takes about its size times 20 in memory while the game is there.
/// (64 MB since 2026-12-31; a real session has 30 MB at most.)
pub const MISSING_MOST_BYTES: u64 = 64 << 20;

/// An error where the session that `path` is a part of is over
/// [`MISSING_MOST_BYTES`]: it says how its report is made later.
fn small_enough(path: &Path) -> io::Result<()> {
    let session_of = |name: &std::ffi::OsStr| crate::store::parse_part_name(&name.to_string_lossy()).map(|(session, _)| session);
    let Some(name) = path.file_name() else { return Ok(()) };
    let session = session_of(name);
    let mut size = 0;
    for e in std::fs::read_dir(path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new(".")))?.flatten() {
        if session.is_some() && session_of(&e.file_name()) == session {
            size += e.metadata().map_or(0, |m| m.len());
        }
    }
    if size <= MISSING_MOST_BYTES {
        return Ok(());
    }
    let name = name.to_string_lossy();
    Err(io::Error::other(format!("{name} is over {} MB: `mudskipper report {name}` writes its report", MISSING_MOST_BYTES >> 20)))
}

/// The report a killed run never wrote (2026-12-18: session-1797564062's
/// process was killed before its stop): the newest session in `dir` other
/// than `current` whose `<session>.html` is not there gets it now. For the
/// next run's start, on a low-priority thread. `Ok(None)`: nothing to do.
pub fn write_missing(dir: &Path, current: Option<&str>) -> io::Result<Option<PathBuf>> {
    let mut best: Option<(String, u64)> = None;
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some((session, _)) = crate::store::parse_part_name(&name) else { continue };
        if Some(session.as_str()) == current {
            continue;
        }
        let at: u64 = session.strip_prefix("session-").and_then(|s| s.split('-').next()).and_then(|s| s.parse().ok()).unwrap_or(0);
        if best.as_ref().is_none_or(|b| at > b.1) {
            best = Some((session, at));
        }
    }
    let Some((session, _)) = best else { return Ok(None) };
    if dir.join(format!("{session}.html")).exists() {
        return Ok(None);
    }
    let path = dir.join(crate::store::part_file_name(&session, 0));
    small_enough(&path)?;
    let out = dir.join(format!("{session}.html"));
    let write = || -> io::Result<PathBuf> {
        let r = build(&crate::upgrade::open(&path)?);
        std::fs::write(&out, html::page(&r))?;
        Ok(out.clone())
    };
    match std::panic::catch_unwind(write) {
        Ok(r) => r.map(Some),
        Err(_) => Err(io::Error::other("the report panicked")),
    }
}

/// [`write_latest`] for another folder.
pub fn write_latest_in(dir: &Path) -> io::Result<Option<PathBuf>> {
    let Some(p) = crate::read::latest(dir)? else { return Ok(None) };
    small_enough(&p)?;
    match std::panic::catch_unwind(|| write_for(&p)) {
        Ok(r) => r.map(Some),
        Err(_) => Err(io::Error::other("the report panicked")),
    }
}

/// Bytes in GB (1024³), for the pages.
pub fn gb(b: u64) -> f64 {
    b as f64 / (1u64 << 30) as f64
}

/// Unix milliseconds as a UTC date and time ("2026-12-18 01:16:17 UTC").
pub fn utc(ms: u64) -> String {
    if ms == 0 {
        return "unknown".into();
    }
    let secs = ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", rem / 3600, rem / 60 % 60, rem % 60)
}

/// "mm:ss" (or "h:mm:ss").
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) }
}

#[cfg(test)]
mod tests;
