//! F3's performance card: the medium panel since 2026-12-22, and the FPS counter (its first line
//! alone). The user: the F3 panel (words left out).
//!
//! Its ideas and measurements only: no code was copied. The painter below is Mudskipper's own,
//! for its software canvas (`super::painted::canvas`), in its own colours and faces; that HUD is
//! drawn by a pixel shader.
//!
//! What is Mudskipper's and differs:
//! - The first, larger rate is the title's own, counted; the rate after the arrow is the one the
//!   swap chain's presents were counted at (`super::perf::shown_fg_fps`). Theirs divides the rate
//!   shown by the count set.
//! - The lows are the last minute's (`super::stats`), as on the small panel, the page and the
//!   recording; theirs are of the last 600 frames shown.
//! - A spike is a frame more than half again as long as the median of the frames drawn and more
//!   than 4 ms longer ([`spike`]); theirs is one over 1.35 times the mean and over 16.6 ms, which
//!   marks nothing above 60 frames a second and moves with the spikes themselves.
//! - Under a rule, in quieter type, everything the medium panel showed before and the card above
//!   does not: the last minute's seconds as bars (the panel's bar graph, kept), its average, lows
//!   and longest frame, the card's busy share and what a frame copies, the PC's and the game's
//!   memory and the pipelines.
//!
//! The figures come as numbers ([`Card`]), made at the present by `super::perf`'s sampler four
//! times a second, and are put into words and painted here on `super::mud`'s thread.
//!
//! 2026-12-22, the second pass: the graph's line is drawn by the card itself at every present
//! ([`paint_for`]'s `live`), as that HUD's is, so it runs on smoothly instead of jumping four times
//! a second; and there is a large panel ([`Large`]) after the medium one, with what holds the frame
//! rate in words, twice the frames in its graph, how the last minute's frames are spread, and what
//! the picture is made on and with.

use mudskipper_menu::skins::themed;

use super::mud::{fill, round_fill};
use super::painted::canvas::{self, Canvas, Face};
use super::stage::Plot;

/// How frame generation stands, by the engine's own counts and not by what was asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Making {
    /// None is asked for.
    #[default]
    Off,
    /// Generated frames are shown: the presents counted are more than the title's frames.
    Active,
    /// A generator is set and shows the title's own frames alone for now (the map, a menu, no
    /// camera): the presents counted are the title's (`super::perf::FG_PAUSED_BELOW`).
    Paused,
    /// Asked for, and no generator runs (its runtime is not there, it was given up, it waits for
    /// the upscaler): the settings menu's row says why.
    NotRunning,
    /// A generator is set and the presents were not counted for long enough yet.
    Measuring,
}

/// [`Making`] from what is asked for (`asked`), the frames shown for each of the title's as the
/// generator is set (`each`, `super::perf::generation`), whether a rate of presents is known to
/// hold against the title's (`measured`) and whether a rate shown came of it (`shown`,
/// `super::perf::shown_fg_fps`).
pub(super) fn making(asked: bool, each: u32, measured: bool, shown: bool) -> Making {
    match (each > 1, shown, measured, asked) {
        (true, true, _, _) => Making::Active,
        (true, false, true, _) => Making::Paused,
        (true, false, false, _) => Making::Measuring,
        (false, _, _, true) => Making::NotRunning,
        (false, _, _, false) => Making::Off,
    }
}

/// Frame generation as the card shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Generation {
    /// Frames shown for each of the title's as the generator is set (0 or 1: none).
    pub(super) each: u32,
    /// The generator's name (`super::perf::generation`).
    pub(super) name: &'static str,
    pub(super) making: Making,
}

/// What runs in this run beside frame generation: each is a tag only while it is true.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Run {
    /// The upscaler that answers the title (`crate::dlss::upscaler`).
    pub(super) upscaler: u32,
    /// DLSS Ray Reconstruction took the last upscaling (`crate::rr`).
    pub(super) rr: bool,
    /// Host ray tracing runs (`crate::rt::hardware`).
    pub(super) rt: bool,
    /// The output is HDR (`crate::hdr::hdr_active`).
    pub(super) hdr: bool,
}

/// What the card is painted from: the figures as they were measured. A figure that is not known
/// is `None` and is shown as "-", never as a guess.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Card {
    /// The first line alone, as wide as it takes: the FPS counter.
    pub(super) counter: bool,
    /// The title's frames of the last second: their rate and their mean time (ms).
    pub(super) rate: Option<(f32, f32)>,
    /// The rate frames are shown at while generated ones are among them.
    pub(super) shown: Option<f32>,
    /// [`Card::shown`] is the title's rate times the count set and not a count of presents:
    /// with XeSS's frame generation, whose swap chain presents its frames itself. Marked "~".
    pub(super) shown_estimated: bool,
    pub(super) generation: Generation,
    pub(super) run: Run,
    /// The newest frames' times (ms), oldest first: the line graph.
    pub(super) times: Vec<f32>,
    /// The card's time a frame (ms): the frame less the time the card had nothing of ours
    /// queued. `None` while the card's clock does not watch both queues.
    pub(super) gpu_ms: Option<f32>,
    /// The engine's submitting thread's time preparing a frame's submissions (ms): see
    /// `super::perf`'s sampler, where it is taken.
    pub(super) cpu_ms: Option<f32>,
    /// The last minute's slowest hundredth and thousandth (mean ms) and longest frame.
    pub(super) lows: Option<[f32; 3]>,
    /// The last minute's mean frame time (ms).
    pub(super) average: Option<f32>,
    /// The card's own memory this process uses, and the budget Windows gives it (bytes).
    pub(super) vram: Option<(u64, u64)>,
    /// The slowest frame (ms) of each of the last minute's seconds, oldest first.
    pub(super) seconds: Vec<f32>,
    /// The card's busy share of the last second (%), and the MB of title memory a frame copied.
    pub(super) busy: Option<f32>,
    pub(super) copied_mb: Option<f32>,
    /// The PC's memory in use and installed (bytes).
    pub(super) ram: Option<(u64, u64)>,
    /// The process's committed private memory (bytes).
    pub(super) commit: u64,
    /// Host pipelines made and loaded so far, and while any is being made those being made now
    /// and those queued behind them.
    pub(super) pipelines: u64,
    pub(super) compiling: Option<(u64, u64)>,
    /// What the large panel shows more; with it the card is that one.
    pub(super) large: Option<Large>,
}

/// What the large panel shows and the medium one does not (2026-12-22): what holds the rate, how
/// the last minute's frames are spread, and what the picture is made on and with. The specs in a
/// performance display are another port's (`draw_hud_specs` of its `paint.rs`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Large {
    pub(super) limit: Option<Limit>,
    /// The title's frames a second at the cap that holds, if one does.
    pub(super) cap: Option<f32>,
    /// How many of the last minute's frames took how long (steps of [`SPREAD_TOP`] /
    /// [`SPREAD`] ms), and the shares of them at 60 and at 30 frames a second or better.
    pub(super) spread: Option<(Vec<u32>, [f32; 2])>,
    /// The graphics card, its driver, the processor and the memory, as people name them.
    pub(super) names: Option<[String; 4]>,
    /// The size shown, and the one the title renders at (the same without an upscaler).
    pub(super) output: Option<[u32; 2]>,
    pub(super) rendered: Option<[u32; 2]>,
    /// The engine that plays, by its name (`crate::engine_name`).
    pub(super) engine: &'static str,
}

/// The steps of the large panel's spread of frame times, and the time its last one ends at.
pub(super) const SPREAD: usize = 50;
pub(super) const SPREAD_TOP: f32 = 50.0;
/// The longest frame (ms) that still counts as one at 60 and at 30 frames a second.
pub(super) const AT_60_AND_30: [f32; 2] = [17.2, 34.0];

/// What holds the frame rate, as far as what is measured tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Limit {
    /// The frame-rate cap: the rate is at it.
    Cap,
    /// The graphics card works all of the frame.
    Card,
    /// The engine's own thread that prepares the frame does.
    Engine,
    /// None of these: the title's own threads, or something else it waits for.
    Game,
}

/// [`Limit`] from the title's rate and frame time, the cap that holds (title's frames a second),
/// the card's busy share (%), its time and the engine's preparing thread's (ms); none while the
/// card's share is not known.
pub(super) fn limit(rate: Option<(f32, f32)>, cap: Option<f32>, busy: Option<f32>, gpu_ms: Option<f32>, cpu_ms: Option<f32>) -> Option<Limit> {
    let (fps, ms) = rate?;
    if cap.is_some_and(|cap| fps >= cap * 0.97) {
        return Some(Limit::Cap);
    }
    if busy.is_some_and(|b| b >= 94.0) || gpu_ms.is_some_and(|g| g >= ms * 0.94) {
        return Some(Limit::Card);
    }
    if cpu_ms.is_some_and(|c| c >= ms * 0.85) {
        return Some(Limit::Engine);
    }
    (busy.is_some() || gpu_ms.is_some()).then_some(Limit::Game)
}

/// The large panel's line for `limit`: its text's key and its dot's colour.
fn limit_line(limit: Limit) -> (&'static str, [u8; 3]) {
    match limit {
        Limit::Cap => ("perf.card.limit_cap", MINT),
        Limit::Card => ("perf.card.limit_card", PEACH),
        Limit::Engine => ("perf.card.limit_engine", LILAC),
        Limit::Game => ("perf.card.limit_game", LILAC),
    }
}

/// A tag's kind, which sets its colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// Frame generation that shows its frames.
    Generation,
    /// Frame generation that is set and shows none now.
    GenerationIdle,
    Upscaler,
    Rt,
    Hdr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Tag {
    pub(super) text: String,
    pub(super) kind: Kind,
}

/// The card's tags, the most telling first (they are dropped from the end where they do not
/// fit): frame generation's generator and count while one is set, the upscaler that answers
/// the title (none for its own), "RT" and "HDR". Names, the same in every language.
pub(super) fn tags(generation: Generation, run: Run) -> Vec<Tag> {
    let mut all = Vec::new();
    let kind = match generation.making {
        Making::Active => Some(Kind::Generation),
        Making::Paused | Making::Measuring => Some(Kind::GenerationIdle),
        Making::Off | Making::NotRunning => None,
    };
    if let Some(kind) = kind.filter(|_| generation.each > 1) {
        // (The generators share their names with the upscalers: "DLSS FG 2x" beside "DLSS".)
        let name = match generation.name {
            "" => "FG".to_owned(),
            name if name.ends_with("FG") => name.to_owned(),
            name => format!("{name} FG"),
        };
        all.push(Tag { text: format!("{name} {}x", generation.each), kind });
    }
    let upscaler = match run.upscaler {
        crate::dlss::DLSS if run.rr => "DLSS RR",
        crate::dlss::DLSS => "DLSS",
        crate::dlss::FSR => "FSR",
        crate::dlss::DITTO => "DittoSR",
        crate::dlss::XESS => "XeSS",
        _ => "",
    };
    if !upscaler.is_empty() {
        all.push(Tag { text: upscaler.to_owned(), kind: Kind::Upscaler });
    }
    if run.rt {
        all.push(Tag { text: "RT".to_owned(), kind: Kind::Rt });
    }
    if run.hdr {
        all.push(Tag { text: "HDR".to_owned(), kind: Kind::Hdr });
    }
    all
}

/// The tags by row, as indices: one after the other with `gap` between, a new row where the
/// next does not fit in `room`, at most `most` rows; what is left then is dropped, and so is a
/// tag wider than the room.
pub(super) fn tag_rows(widths: &[f32], room: f32, gap: f32, most: usize) -> Vec<Vec<usize>> {
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut used = 0.0f32;
    for (i, &wide) in widths.iter().enumerate() {
        if wide > room {
            continue;
        }
        let rows_so_far = rows.len();
        match rows.last_mut() {
            Some(row) if used + gap + wide <= room => {
                row.push(i);
                used += gap + wide;
            }
            _ if rows_so_far < most => {
                rows.push(vec![i]);
                used = wide;
            }
            _ => break,
        }
    }
    rows
}

/// The frames the line graph draws: the newest of those kept (80 until 2026-12-22), and the large
/// panel's.
pub(super) const LINE_FRAMES: usize = 120;
pub(super) const LINE_FRAMES_LARGE: usize = 240;

/// The median of `times` (the upper of two middle ones, as the bar graph's: `super::perf::bars`);
/// 0 of none.
pub(super) fn median(times: &[f32]) -> f32 {
    let mut sorted = times.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted.get(sorted.len() / 2).copied().unwrap_or(0.0)
}

/// A frame is a spike when it is more than this many times the median of the frames drawn...
const SPIKE_TIMES: f32 = 1.5;
/// ...and more than this much longer (ms): at 240 frames a second a frame of 6.5 ms is half
/// again the median and nothing anybody sees.
const SPIKE_OVER_MS: f32 = 4.0;

/// Whether a frame of `ms` is a spike among frames whose median is `median`. Half again as
/// long as the median is the bar graph's hitch too (`super::perf::bars`). The median and not
/// the mean: a long frame moves the mean and with it the line for its neighbours. No floor at
/// 16.6 ms, which the reference HUD has: a doubled frame at 144 frames a second is one.
pub(super) fn spike(ms: f32, median: f32) -> bool {
    median > 0.0 && ms > median * SPIKE_TIMES && ms - median > SPIKE_OVER_MS
}

/// The graph's top never falls under this (ms): the guide at 16.6 stays inside it.
const RANGE_FLOOR: f32 = 20.0;
/// The graph's top is at least this many times the median, so the line runs near its middle
/// and a spike has room over it.
const RANGE_ROOM: f32 = 1.9;
/// The tops the graph takes: it steps from one to the next instead of moving with every frame.
const RANGE_STEPS: [f32; 15] =
    [20.0, 25.0, 33.4, 40.0, 50.0, 66.7, 83.4, 100.0, 133.4, 166.7, 200.0, 250.0, 333.4, 500.0, 1000.0];

/// The frame time (ms) at the top of the line graph of `times`: the first of [`RANGE_STEPS`]
/// that is [`RANGE_ROOM`] times their median, at least [`RANGE_FLOOR`]. By the median, so one
/// long frame does not flatten the line (it is drawn at the top, marked); a session at 30 frames
/// a second gets 66.7 ms and is not cut.
pub(super) fn range(times: &[f32]) -> f32 {
    let want = (median(times) * RANGE_ROOM).max(RANGE_FLOOR);
    RANGE_STEPS.iter().copied().find(|&step| step >= want).unwrap_or_else(|| want.ceil())
}

/// The guide lines (ms) of a graph `tall` pixels high whose top is `top` ms: 16.6 first, then
/// 8.3, then 33.3, each only inside the graph and `apart` pixels clear of those before it (its
/// label's height) and half that of the graph's edges.
pub(super) fn guides(top: f32, tall: f32, apart: f32) -> Vec<f32> {
    let at = |ms: f32| ms / top * tall;
    let mut shown: Vec<f32> = Vec::new();
    for ms in [16.6f32, 8.3, 33.3] {
        let y = at(ms);
        let inside = ms <= top && y >= apart * 0.5 && tall - y >= apart * 0.5;
        if inside && shown.iter().all(|&other| (at(other) - y).abs() >= apart) {
            shown.push(ms);
        }
    }
    shown
}

/// How full the card's memory is, which colours its bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Level {
    Calm,
    Amber,
    Red,
}

/// [`Level`] of `used` bytes of a `budget`: calm up to 85 %, amber above, red above 93 %.
pub(super) fn level(used: u64, budget: u64) -> Level {
    let (used, budget) = (u128::from(used), u128::from(budget));
    if budget == 0 {
        Level::Calm
    } else if used * 100 > budget * 93 {
        Level::Red
    } else if used * 100 > budget * 85 {
        Level::Amber
    } else {
        Level::Calm
    }
}

/// How the title's rate reads at a glance: the small panel's dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Health {
    Good,
    Fair,
    Poor,
}

/// [`Health`] of the title's own rate: good from 58 frames a second, fair from 40 (the
/// reference HUD's steps, which it holds the rate shown against).
pub(super) fn health(fps: f64) -> Health {
    if fps >= 58.0 {
        Health::Good
    } else if fps >= 40.0 {
        Health::Fair
    } else {
        Health::Poor
    }
}

/// The dot's colour for `health`.
pub(super) fn health_colour(health: Health) -> [u8; 3] {
    match health {
        Health::Good => MINT,
        Health::Fair => AMBER,
        Health::Poor => RED,
    }
}

/// A frame time without its unit: a decimal under 100 ms.
fn time_text(ms: f32) -> String {
    if ms < 99.95 { format!("{ms:.1}") } else { format!("{ms:.0}") }
}

/// A frame time (ms) without its unit, or "-" where it is not known.
pub(super) fn ms_or_dash(ms: Option<f32>) -> String {
    ms.filter(|v| v.is_finite()).map_or_else(|| "-".to_owned(), time_text)
}

/// The rate (frames a second) a frame time of `ms` makes, or "-" where it is not known.
pub(super) fn rate_or_dash(ms: Option<f32>) -> String {
    ms.filter(|v| v.is_finite() && *v > 0.0).map_or_else(|| "-".to_owned(), |ms| format!("{:.0}", 1000.0 / ms))
}

fn gb(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 30)
}

/// The card's first line in words.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Head {
    /// The title's rate ("-" before a frame was timed).
    pub(super) rate: String,
    /// The rate shown, after an arrow, while generated frames are shown.
    pub(super) shown: Option<String>,
    /// The frame time (ms).
    pub(super) ms: Option<String>,
}

/// The first line of `card`: the title's rate, then with frame generation the rate shown
/// ("62 -> 124"; "~" before one that is not counted), and the title's frame time.
pub(super) fn head(card: &Card) -> Head {
    match card.rate {
        Some((fps, ms)) => Head {
            rate: format!("{fps:.0}"),
            shown: card.shown.map(|shown| if card.shown_estimated { format!("~{shown:.0}") } else { format!("{shown:.0}") }),
            ms: Some(time_text(ms)),
        },
        None => Head { rate: "-".to_owned(), shown: None, ms: None },
    }
}

/// The footer's line for how frame generation stands: its text's key and the dot's and the
/// text's colours. Grey for off, mint for frames shown, amber for both ways it is set and shows
/// none (the dot of "on, not running" is hollow, [`Pen::footer`]): red is kept for the memory.
fn standing(making: Making) -> (&'static str, [u8; 3], [u8; 3]) {
    match making {
        Making::Off => ("perf.card.fg_off", GREY, DIM),
        Making::Active => ("perf.card.fg_active", MINT, TEXT),
        Making::Paused => ("perf.card.fg_paused", AMBER, AMBER),
        Making::NotRunning => ("perf.card.fg_not_running", AMBER, AMBER),
        Making::Measuring => ("perfpage.generation", GREY, DIM),
    }
}

/// `text` with its first letter a capital: the catalogs' words for a row's label ("pipelines")
/// beside names that have one ("Commit").
fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

// Mudskipper's colours (the launcher's and the menu's, `mudskipper_menu` `paint.rs`).
const WHITE: [u8; 3] = [246, 242, 250];
const TEXT: [u8; 3] = [208, 196, 222];
const DIM: [u8; 3] = [164, 150, 184];
const GREY: [u8; 3] = [150, 138, 166];
const PINK: [u8; 3] = [246, 138, 178];
const ROSE: [u8; 3] = [255, 112, 166];
const ORANGE: [u8; 3] = [255, 154, 82];
const PEACH: [u8; 3] = [255, 188, 157];
const MINT: [u8; 3] = [143, 226, 202];
const LILAC: [u8; 3] = [222, 198, 228];
const AMBER: [u8; 3] = [255, 198, 96];
const RED: [u8; 3] = [255, 110, 118];
const INK: [u8; 3] = [24, 16, 32];
const LINE: [u8; 3] = [132, 96, 156];

// The layout, in pixels of an output 1080 high (times `super::mud::scale`).
/// The card's width, and the large panel's.
const WIDE: f32 = 332.0;
const WIDE_LARGE: f32 = 640.0;
/// The most it is painted high before it is cut to what it took.
const MOST: f32 = 680.0;
/// Between the card's sides and what is on it.
const PAD: f32 = 18.0;
/// The room over the first line (the stripe along the top is 3 of it) and under the last.
const TOP: f32 = 13.0;
const BOTTOM: f32 = 12.0;
/// The card's corners.
const RADIUS: f32 = 14.0;
/// A tag's height, the room at its ends and between two.
const TAG_HIGH: f32 = 21.0;
const TAG_PAD: f32 = 9.0;
const TAG_GAP: f32 = 6.0;

/// A text's face, size (reference pixels) and weight.
#[derive(Clone, Copy)]
struct Style {
    face: Face,
    size: f32,
    weight: i32,
}

const fn names(size: f32) -> Style {
    Style { face: Face::Names, size, weight: 600 }
}

const fn body(size: f32, weight: i32) -> Style {
    Style { face: Face::Body, size, weight }
}

const BIG: Style = names(44.0);
const SHOWN: Style = names(28.0);
const UNIT: Style = names(15.0);
const MS: Style = names(21.0);
const MS_UNIT: Style = names(13.5);
const TAG: Style = names(13.0);
const CAPS: Style = body(10.5, 600);
const FIGURE: Style = names(22.0);
const FIGURE_UNIT: Style = names(13.0);
const VALUE: Style = names(15.0);
const GUIDE: Style = body(10.0, 400);
const SMALL: Style = names(14.0);
const SMALL_UNIT: Style = names(11.5);
const LABEL: Style = body(12.5, 400);
const FOOT: Style = body(12.5, 400);
const MARK: Style = names(11.5);

/// How far down its cell a face's letters stand: a text's top is its line less this share of
/// its cell's height. (The canvas lowers Bahnschrift a little, `Canvas::write`.)
fn rise(face: Face) -> f32 {
    match face {
        Face::Names => 0.86,
        Face::Body | Face::Plain => 0.80,
    }
}

/// Strokes gathered before they are laid on the picture: each pixel takes the most any of them
/// covers it by, so segments that meet are not laid twice where they overlap.
struct Strokes {
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    cover: Vec<f32>,
}

impl Strokes {
    /// For strokes inside the box `(x0, y0, x1, y1)`: what reaches past it is cut.
    fn new((x0, y0, x1, y1): (f32, f32, f32, f32)) -> Strokes {
        let (x0, y0) = (x0.floor() as i32, y0.floor() as i32);
        let (w, h) = ((x1.ceil() as i32 - x0).max(0), (y1.ceil() as i32 - y0).max(0));
        Strokes { x0, y0, w, h, cover: vec![0.0; (w * h) as usize] }
    }

    /// A line from `a` to `b`, `half` its width each side, its ends round.
    fn segment(&mut self, a: (f32, f32), b: (f32, f32), half: f32) {
        let reach = half + 1.0;
        let (lx, hx) = ((a.0.min(b.0) - reach).floor() as i32, (a.0.max(b.0) + reach).ceil() as i32);
        let (ly, hy) = ((a.1.min(b.1) - reach).floor() as i32, (a.1.max(b.1) + reach).ceil() as i32);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = dx * dx + dy * dy;
        for y in ly.max(self.y0)..hy.min(self.y0 + self.h) {
            for x in lx.max(self.x0)..hx.min(self.x0 + self.w) {
                let (px, py) = (x as f32 + 0.5 - a.0, y as f32 + 0.5 - a.1);
                let along = if length > 0.0 { ((px * dx + py * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
                let away = (px - along * dx).hypot(py - along * dy);
                let cover = (half + 0.5 - away).clamp(0.0, 1.0);
                let i = ((y - self.y0) * self.w + (x - self.x0)) as usize;
                if cover > self.cover[i] {
                    self.cover[i] = cover;
                }
            }
        }
    }

    /// A round dot at `at`.
    fn dot(&mut self, at: (f32, f32), radius: f32) {
        self.segment(at, at, radius);
    }

    /// Lays the strokes on `c` in `rgb` at `alpha`.
    fn lay(&self, c: &mut Canvas, rgb: [u8; 3], alpha: f32) {
        let rgb = themed(rgb);
        for y in 0..self.h {
            for x in 0..self.w {
                let cover = self.cover[(y * self.w + x) as usize];
                if cover > 0.0 {
                    c.put(self.x0 + x, self.y0 + y, rgb, cover * alpha);
                }
            }
        }
    }
}

/// A box with rounded corners filled from `from` at its left to `to` at its right.
fn round_gradient(c: &mut Canvas, b: (f32, f32, f32, f32), r: f32, from: [u8; 3], to: [u8; 3], alpha: f32) {
    let (from, to) = (themed(from), themed(to));
    let r = r.min((b.2 - b.0) / 2.0).min((b.3 - b.1) / 2.0).max(0.0);
    let wide = (b.2 - b.0).max(1.0);
    for y in b.1.floor() as i32..b.3.ceil() as i32 {
        for x in b.0.floor() as i32..b.2.ceil() as i32 {
            let cover = (0.5 - super::mud::outside((x as f32 + 0.5, y as f32 + 0.5), b, r)).clamp(0.0, 1.0);
            if cover > 0.0 {
                let t = ((x as f32 + 0.5 - b.0) / wide).clamp(0.0, 1.0);
                let rgb = std::array::from_fn(|i| (f32::from(from[i]) + (f32::from(to[i]) - f32::from(from[i])) * t).round() as u8);
                c.put(x, y, rgb, alpha * cover);
            }
        }
    }
}

/// The line `thick` wide just inside a box with rounded corners.
fn round_ring(c: &mut Canvas, b: (f32, f32, f32, f32), r: f32, thick: f32, rgb: [u8; 3], alpha: f32) {
    let rgb = themed(rgb);
    let r = r.min((b.2 - b.0) / 2.0).min((b.3 - b.1) / 2.0).max(0.0);
    for y in b.1.floor() as i32..b.3.ceil() as i32 {
        for x in b.0.floor() as i32..b.2.ceil() as i32 {
            let d = super::mud::outside((x as f32 + 0.5, y as f32 + 0.5), b, r);
            let cover = (0.5 - d).clamp(0.0, 1.0) - (0.5 - (d + thick)).clamp(0.0, 1.0);
            if cover > 0.0 {
                c.put(x, y, rgb, alpha * cover);
            }
        }
    }
}

/// The canvas with the layout's scale: texts are placed by the line they stand on.
struct Pen<'a> {
    c: &'a mut Canvas,
    k: f32,
}

impl Pen<'_> {
    fn measure(&self, s: Style, text: &str) -> (f32, f32) {
        canvas::measure(s.face, s.size * self.k, s.weight, text)
    }

    /// `text` from `x`, standing on the line `base`; its width.
    fn put(&mut self, s: Style, x: f32, base: f32, colour: [u8; 3], text: &str) -> f32 {
        let (w, h) = self.measure(s, text);
        self.c.write(s.face, x, base - h * rise(s.face), s.size * self.k, s.weight, colour, 1.0, text);
        w
    }

    /// `text` ending at `right`, standing on the line `base`; its width.
    fn put_right(&mut self, s: Style, right: f32, base: f32, colour: [u8; 3], text: &str) -> f32 {
        let (w, _) = self.measure(s, text);
        self.put(s, right - w, base, colour, text)
    }

    /// `s`, made smaller where `text` is wider than `room` (a translated label): not under
    /// seven tenths of its size.
    fn fitted(&self, s: Style, text: &str, room: f32) -> Style {
        let (w, _) = self.measure(s, text);
        if w <= room || w <= 0.0 { s } else { Style { size: s.size * (room / w).max(0.7), ..s } }
    }

    /// The first line's rate, the rate shown after an arrow, and "FPS", from `x` on the line
    /// `base`, all `by` their size; the width they take (only measured unless `draw`).
    fn rates(&mut self, head: &Head, x: f32, base: f32, by: f32, draw: bool) -> f32 {
        let k = self.k * by;
        let sized = |s: Style| Style { size: s.size * by, ..s };
        let mut at = x;
        let colour = if head.ms.is_some() { WHITE } else { DIM };
        at += self.piece(sized(BIG), at, base, colour, &head.rate, draw);
        if let Some(shown) = &head.shown {
            at += 8.0 * k;
            let wide = 17.0 * k;
            if draw {
                self.arrow((at, base - SHOWN.size * k * 0.34), wide, k);
            }
            at += wide + 7.0 * k;
            at += self.piece(sized(SHOWN), at, base, PEACH, shown, draw);
        }
        at += 6.0 * k;
        at += self.piece(sized(UNIT), at, base, PINK, "FPS", draw);
        at - x
    }

    fn piece(&mut self, s: Style, x: f32, base: f32, colour: [u8; 3], text: &str, draw: bool) -> f32 {
        if draw { self.put(s, x, base, colour, text) } else { self.measure(s, text).0 }
    }

    /// An arrow `wide` long from `from` to the right (drawn: no face need have one).
    fn arrow(&mut self, from: (f32, f32), wide: f32, k: f32) {
        let (tip, half) = ((from.0 + wide, from.1), (1.15 * k).max(0.8));
        let mut strokes = Strokes::new((from.0 - 3.0 * k, from.1 - 8.0 * k, tip.0 + 3.0 * k, from.1 + 8.0 * k));
        strokes.segment(from, tip, half);
        strokes.segment((tip.0 - 5.5 * k, tip.1 - 5.0 * k), tip, half);
        strokes.segment((tip.0 - 5.5 * k, tip.1 + 5.0 * k), tip, half);
        strokes.lay(self.c, LILAC, 0.9);
    }

    /// The frame time and its unit ending at `right` on the line `base`.
    fn frame_time(&mut self, ms: &str, right: f32, base: f32) {
        let unit = self.put_right(MS_UNIT, right, base, DIM, "ms");
        self.put_right(MS, right - unit - 4.0 * self.k, base, WHITE, ms);
    }

    /// How wide [`Pen::frame_time`] is.
    fn frame_time_wide(&self, ms: &str) -> f32 {
        self.measure(MS, ms).0 + 4.0 * self.k + self.measure(MS_UNIT, "ms").0
    }

    /// The first line between `left` and `right` from `y` down; where it ends.
    fn head(&mut self, head: &Head, left: f32, right: f32, y: f32) -> f32 {
        let k = self.k;
        let base = y + 37.0 * k;
        let time = head.ms.as_ref().map_or(0.0, |ms| self.frame_time_wide(ms) + 14.0 * k);
        let natural = self.rates(head, left, base, 1.0, false);
        // (A rate of five figures with one shown beside it: smaller, so the frame time stays.)
        let by = ((right - left - time) / natural.max(1.0)).clamp(0.55, 1.0);
        self.rates(head, left, base, by, true);
        if let Some(ms) = &head.ms {
            self.frame_time(ms, right, base);
        }
        y + 46.0 * k
    }

    /// The tags in rows under `y`; where they end (`y` with none).
    fn tags(&mut self, tags: &[Tag], left: f32, right: f32, y: f32) -> f32 {
        let k = self.k;
        let widths: Vec<f32> = tags.iter().map(|t| self.measure(TAG, &t.text).0 + 2.0 * TAG_PAD * k).collect();
        let rows = tag_rows(&widths, right - left, TAG_GAP * k, 2);
        if rows.is_empty() {
            return y;
        }
        let mut top = y + 6.0 * k;
        for row in &rows {
            let mut x = left;
            for &i in row {
                self.tag(&tags[i], (x, top, x + widths[i], top + TAG_HIGH * k));
                x += widths[i] + TAG_GAP * k;
            }
            top += (TAG_HIGH + TAG_GAP) * k;
        }
        top - TAG_GAP * k
    }

    /// One tag in the box `b`: frame generation that shows frames on the launcher's rose to
    /// orange, the others tinted in a colour of their own, and one that shows none hollow.
    fn tag(&mut self, tag: &Tag, b: (f32, f32, f32, f32)) {
        let k = self.k;
        let r = (b.3 - b.1) / 2.0;
        let line = k.max(1.0);
        let colour = match tag.kind {
            Kind::Generation => {
                round_gradient(self.c, b, r, ROSE, ORANGE, 1.0);
                INK
            }
            Kind::GenerationIdle => {
                round_ring(self.c, b, r, line, AMBER, 0.85);
                AMBER
            }
            Kind::Upscaler | Kind::Rt | Kind::Hdr => {
                let tint = match tag.kind {
                    Kind::Upscaler => MINT,
                    Kind::Rt => LILAC,
                    _ => PEACH,
                };
                round_fill(self.c, b, r, tint, 0.16);
                round_ring(self.c, b, r, line, tint, 0.55);
                tint
            }
        };
        let (_, h) = self.measure(TAG, &tag.text);
        let top = (b.1 + b.3) / 2.0 - h * 0.56;
        // (No shadow under dark letters on a bright tag: drawn straight.)
        if tag.kind == Kind::Generation {
            self.plain(TAG, b.0 + TAG_PAD * k, top, colour, &tag.text);
        } else {
            self.c.write(TAG.face, b.0 + TAG_PAD * k, top, TAG.size * k, TAG.weight, colour, 1.0, &tag.text);
        }
    }

    /// `text` with its cell's top at `top`, without the shadow `Canvas::write` lays under it:
    /// written on a picture of its own and laid over, less what the shadow darkened.
    fn plain(&mut self, s: Style, x: f32, top: f32, colour: [u8; 3], text: &str) {
        let colour = themed(colour);
        let (w, h) = self.measure(s, text);
        let (bw, bh) = ((w + 8.0).ceil() as u32, (h + 6.0).ceil() as u32);
        let mut own = Canvas::new(bw, bh);
        own.k = self.k;
        // In white: the shadow is black, so a pixel's red is how much the letters cover it.
        own.write(s.face, 0.0, 0.0, s.size * self.k, s.weight, [255, 255, 255], 1.0, text);
        let (x0, y0) = (x.round() as i32, top.round() as i32);
        for yy in 0..bh {
            for xx in 0..bw {
                let cover = f32::from(own.px[((yy * bw + xx) * 4) as usize]) / 255.0;
                if cover > 0.0 {
                    self.c.put(x0 + xx as i32, y0 + yy as i32, colour, cover);
                }
            }
        }
    }

    /// The line graph of the newest `across` frames' times under `y`, `high` pixels of it; where
    /// it ends. With `live` only what stands still is painted, and the line is given back for the
    /// card to draw at every present.
    #[allow(clippy::too_many_arguments)]
    fn graph(&mut self, times: &[f32], across: usize, left: f32, right: f32, y: f32, high: f32, live: bool) -> (f32, Option<Plot>) {
        let k = self.k;
        let b = (left, y + 9.0 * k, right, y + (9.0 + high) * k);
        round_fill(self.c, b, 9.0 * k, INK, 0.55);
        let shown = &times[times.len().saturating_sub(across)..];
        let (inset, gutter) = (7.0 * k, 27.0 * k);
        let plot = (b.0 + inset + gutter, b.1 + inset, b.2 - inset - 2.0 * k, b.3 - inset);
        let tall = plot.3 - plot.1;
        let top = range(shown);
        let at = |ms: f32| plot.3 - (ms / top).clamp(0.0, 1.0) * tall;
        // The guides, each with its time at the left.
        let label = self.measure(GUIDE, "16.6").1;
        let thick = k.round().max(1.0);
        for ms in guides(top, tall, label * 0.85) {
            let line = at(ms).round();
            fill(self.c, (plot.0, line - thick / 2.0, plot.2, line + thick / 2.0), LINE, 0.55);
            let text = format!("{ms:.1}");
            let (w, h) = self.measure(GUIDE, &text);
            self.c.write(GUIDE.face, plot.0 - 6.0 * k - w, line - h * 0.56, GUIDE.size * k, GUIDE.weight, DIM, 1.0, &text);
        }
        if shown.len() < 2 {
            return (b.3, None);
        }
        let middle = median(shown);
        if live {
            let ink = |c: [u8; 3]| {
                let [r, g, b] = themed(c).map(|v| f32::from(v) / 255.0);
                [r, g, b, 1.0]
            };
            // (The same line, colours and rule for a spike as below.)
            let line = Plot {
                frame: [plot.0, plot.1, plot.2, plot.3],
                clip: [plot.0, plot.1 - 3.0 * k, plot.2 + 2.0 * k, plot.3 + k],
                alpha: 1.0,
                across: across as f32,
                range: (0.0, top),
                spike: (middle * SPIKE_TIMES).max(middle + SPIKE_OVER_MS),
                line: ink(PINK),
                hot: ink(AMBER),
                width: (1.9 * k).max(1.5),
            };
            return (b.3, Some(line));
        }
        // A point a frame, the newest at the right; with fewer frames the line grows leftwards.
        let step = (plot.2 - plot.0) / (across - 1) as f32;
        let points: Vec<(f32, f32, bool)> = shown
            .iter()
            .enumerate()
            .map(|(i, &ms)| (plot.2 - (shown.len() - 1 - i) as f32 * step, at(ms), spike(ms, middle)))
            .collect();
        // A soft shade from the line down to the graph's foot. Under a spike it starts where the
        // calm line would be (the median): shaded from the spike's tip, a darker band stood
        // under each.
        let calm_at = at(middle);
        let shade = |p: &(f32, f32, bool)| if p.2 { calm_at } else { p.1 };
        let pink = themed(PINK);
        for x in points[0].0.ceil() as i32..=plot.2.floor() as i32 {
            let fx = x as f32 + 0.5;
            let i = (((fx - points[0].0) / step).floor().max(0.0) as usize).min(points.len() - 2);
            let along = ((fx - points[i].0) / step).clamp(0.0, 1.0);
            let line = shade(&points[i]) + (shade(&points[i + 1]) - shade(&points[i])) * along;
            for yy in line.ceil() as i32..plot.3.ceil() as i32 {
                let depth = (yy as f32 + 0.5 - line) / (plot.3 - line).max(1.0);
                self.c.put(x, yy, pink, 0.24 * (1.0 - depth).clamp(0.0, 1.0));
            }
        }
        // The line, and over it the spikes in the warm colour, each with a dot.
        let around = (plot.0 - 6.0 * k, plot.1 - 6.0 * k, plot.2 + 6.0 * k, plot.3 + 6.0 * k);
        let (mut calm, mut warm, mut light) = (Strokes::new(around), Strokes::new(around), Strokes::new(around));
        let half = (0.95 * k).max(0.75);
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if a.2 || b.2 {
                warm.segment((a.0, a.1), (b.0, b.1), half * 1.2);
            } else {
                calm.segment((a.0, a.1), (b.0, b.1), half);
                light.segment((a.0, a.1), (b.0, b.1), half * 3.4);
            }
        }
        for p in points.iter().filter(|p| p.2) {
            warm.dot((p.0, p.1), 3.0 * k);
        }
        // (A faint light around the calm line first, then the lines.)
        light.lay(self.c, PINK, 0.14);
        calm.lay(self.c, PINK, 1.0);
        warm.lay(self.c, AMBER, 1.0);
        (b.3, None)
    }

    /// The figures side by side under `y`: three, and on the large panel the last minute's others
    /// beside them; where they end.
    fn columns(&mut self, card: &Card, left: f32, right: f32, y: f32) -> f32 {
        let k = self.k;
        let (label, value) = (y + 20.0 * k, y + 43.0 * k);
        let named = |key: &str| cmac_core::i18n::text(key).to_uppercase();
        let mut cells = vec![
            ("GPU".to_owned(), ms_or_dash(card.gpu_ms), "ms"),
            (named("perf.card.cpu"), ms_or_dash(card.cpu_ms), "ms"),
            (named("perf.1pct_low"), rate_or_dash(card.lows.map(|l| l[0])), "fps"),
        ];
        if card.large.is_some() {
            cells.insert(2, (named("perf.average"), rate_or_dash(card.average), "fps"));
            cells.push((named("perf.01pct_low"), rate_or_dash(card.lows.map(|l| l[1])), "fps"));
            cells.push((named("perf.longest"), ms_or_dash(card.lows.map(|l| l[2])), "ms"));
        }
        let each = (right - left) / cells.len() as f32;
        for (i, (name, figure, unit)) in cells.iter().enumerate() {
            let x = left + each * i as f32;
            let style = self.fitted(CAPS, name, each - 8.0 * k);
            self.put(style, x, label, DIM, name);
            if figure == "-" {
                self.put(FIGURE, x, value, DIM, figure);
            } else {
                let wide = self.put(FIGURE, x, value, WHITE, figure);
                self.put(FIGURE_UNIT, x + wide + 4.0 * k, value, DIM, unit);
            }
        }
        value + 3.0 * k
    }

    /// A memory (`name`) under `y`: use / budget and its bar; where it ends.
    fn memory(&mut self, name: &str, vram: Option<(u64, u64)>, left: f32, right: f32, y: f32) -> f32 {
        let k = self.k;
        let base = y + 21.0 * k;
        self.put(CAPS, left, base, DIM, name);
        let bar = (left, base + 7.0 * k, right, base + 13.0 * k);
        round_fill(self.c, bar, 3.0 * k, WHITE, 0.10);
        match vram.filter(|&(_, budget)| budget > 0) {
            Some((used, budget)) => {
                let (from, to, text) = match level(used, budget) {
                    Level::Calm => (PINK, LILAC, WHITE),
                    Level::Amber => (AMBER, AMBER, AMBER),
                    Level::Red => (RED, RED, RED),
                };
                let unit = self.put_right(FIGURE_UNIT, right, base, DIM, "GB");
                self.put_right(VALUE, right - unit - 4.0 * k, base, text, &format!("{:.1} / {:.1}", gb(used), gb(budget)));
                let share = (used as f64 / budget as f64).clamp(0.0, 1.0) as f32;
                // (At least as long as it is high: a round end and not a sliver.)
                let end = bar.0 + ((bar.2 - bar.0) * share).max(bar.3 - bar.1);
                if used > 0 {
                    round_gradient(self.c, (bar.0, bar.1, end, bar.3), 3.0 * k, from, to, 1.0);
                }
            }
            None => {
                self.put_right(VALUE, right, base, DIM, "-");
            }
        }
        bar.3
    }

    /// A round dot at `at`.
    fn disc(&mut self, at: (f32, f32), radius: f32, rgb: [u8; 3], alpha: f32) {
        let mut strokes = Strokes::new((at.0 - radius - 2.0, at.1 - radius - 2.0, at.0 + radius + 2.0, at.1 + radius + 2.0));
        strokes.dot(at, radius);
        strokes.lay(self.c, rgb, alpha);
    }

    /// The line that says how frame generation stands, with its dot, under `y`, and
    /// Mudskipper's name and the `engine`'s (none where it is empty) at the right where there
    /// is room; where it ends.
    fn footer(&mut self, generation: Generation, engine: &str, left: f32, mut right: f32, y: f32) -> f32 {
        let k = self.k;
        let base = y + 23.0 * k;
        let (key, dot, colour) = standing(generation.making);
        let centre = (left + 4.5 * k, base - 4.2 * k);
        match generation.making {
            // Asked for and not there: a ring, nothing in it.
            Making::NotRunning => {
                let r = 4.0 * k;
                round_ring(self.c, (centre.0 - r, centre.1 - r, centre.0 + r, centre.1 + r), r, (1.5 * k).max(1.0), dot, 1.0);
            }
            making => {
                if making == Making::Active {
                    self.disc(centre, 6.5 * k, dot, 0.22);
                }
                self.disc(centre, 3.6 * k, dot, 1.0);
            }
        }
        let text = cmac_core::i18n::text(key);
        let from = left + 15.0 * k;
        let style = self.fitted(FOOT, text, right - from);
        let wide = self.put(style, from, base, colour, text);
        if !engine.is_empty() && from + wide + 14.0 * k + self.measure(LABEL, engine).0 <= right {
            right -= self.put_right(LABEL, right, base, DIM, engine) + 7.0 * k;
        }
        if from + wide + 14.0 * k + self.measure(MARK, "MUDSKIPPER").0 <= right {
            self.put_right(MARK, right, base, PINK, "MUDSKIPPER");
        }
        base + 4.0 * k
    }

    /// What holds the frame rate, ending at `right` on the line of the tags above `y`; false
    /// where it does not fit between `left` and there.
    fn limit(&mut self, limit: Limit, left: f32, right: f32, y: f32) -> bool {
        let k = self.k;
        let (key, colour) = limit_line(limit);
        let text = cmac_core::i18n::text(key);
        let (w, _) = self.measure(FOOT, text);
        let from = right - w;
        if from - 16.0 * k < left {
            return false;
        }
        let base = y - TAG_HIGH * k / 2.0 + 4.4 * k;
        self.disc((from - 9.0 * k, base - 4.2 * k), 6.5 * k, colour, 0.22);
        self.disc((from - 9.0 * k, base - 4.2 * k), 3.6 * k, colour, 1.0);
        self.put(FOOT, from, base, TEXT, text);
        true
    }

    /// The large panel's lower half under `y`: the memories, the last minute's seconds and how
    /// its frames are spread at the left, what the picture is made on and with at the right;
    /// where it ends.
    fn halves(&mut self, card: &Card, large: &Large, left: f32, right: f32, y: f32) -> f32 {
        let k = self.k;
        let rule = (y + 12.0 * k).round();
        fill(self.c, (left, rule, right, rule + k.round().max(1.0)), WHITE, 0.10);
        let half = (right - left - 28.0 * k) / 2.0;
        let (mid, other) = (left + half, right - half);
        // ---- left
        let mut y1 = self.memory("VRAM", card.vram, left, mid, rule - 2.0 * k);
        y1 = self.memory("RAM", card.ram, left, mid, y1);
        let top = y1 + 14.0 * k;
        let foot = top + 24.0 * k;
        let wide = self.put(GUIDE, left, foot - k, DIM, "60 s");
        let counted = super::perf::bars(card.seconds.iter().copied());
        let mut bars = vec![(0u8, super::Tone::Dim); SECONDS.saturating_sub(counted.len())];
        bars.extend(counted);
        super::mud::graph(self.c, &bars, (left + wide + 8.0 * k, top, mid, foot), k);
        // The spread: a bar for each millisecond, mint up to 60 frames a second, amber up to 30.
        let top = foot + 13.0 * k;
        let foot = top + 60.0 * k;
        fill(self.c, (left, foot, mid, foot + k.round().max(1.0)), WHITE, 0.16);
        let mut end = foot + 16.0 * k;
        if let Some((counts, [sixty, thirty])) = &large.spread {
            let most = counts.iter().copied().max().unwrap_or(0).max(1) as f32;
            let each = (mid - left) / counts.len() as f32;
            let step = SPREAD_TOP / counts.len() as f32;
            for (i, &n) in counts.iter().enumerate().filter(|(_, n)| **n > 0) {
                // (By its square root: a hundredth of the frames is still seen beside the rest.)
                let high = ((n as f32 / most).sqrt() * (foot - top)).max(1.5 * k);
                let from = i as f32 * step;
                let colour = if from <= AT_60_AND_30[0] { MINT } else if from < AT_60_AND_30[1] { AMBER } else { RED };
                let x = left + i as f32 * each;
                round_fill(self.c, (x + 0.6 * k, foot - high, x + each - 0.6 * k, foot), 1.2 * k, colour, 0.9);
            }
            let share = |v: f32| if v >= 0.9995 { "100".to_owned() } else { format!("{:.1}", (v * 1000.0).floor() / 10.0) };
            for (at, share_of, fps) in [(left, *sixty, "60"), (left + half * 0.5, *thirty, "30")] {
                let text = cmac_core::i18n::format("perf.card.at_least", &[&share(share_of), &fps]);
                let style = self.fitted(LABEL, &text, half * 0.5 - 8.0 * k);
                self.put(style, at, end, DIM, &text);
            }
        } else {
            self.put(LABEL, left, end, DIM, "-");
        }
        end += 4.0 * k;
        // ---- right
        let size = |s: Option<[u32; 2]>| s.map_or_else(|| "-".to_owned(), |[w, h]| format!("{w} x {h}"));
        let [gpu, driver, cpu, ram] = large.names.clone().unwrap_or_else(|| std::array::from_fn(|_| "-".to_owned()));
        let busy = card.busy.map_or_else(|| "-".to_owned(), |busy| format!("{busy:.0}%"));
        let copied = card.copied_mb.map_or_else(|| "-".to_owned(), |mb| format!("{mb:.0} MB"));
        let text = cmac_core::i18n::text;
        let rows = [
            (text("perf.card.graphics"), gpu),
            (text("perf.card.driver"), driver),
            (text("perf.card.processor"), cpu),
            (text("perf.card.memory"), ram),
            (text("perf.card.output"), size(large.output)),
            (text("perf.card.rendered"), size(large.rendered)),
            (text("perf.card.cap"), large.cap.map_or_else(|| text("perf.card.cap_none").to_owned(), |cap| format!("{cap:.0} FPS"))),
            (text("perf.card.busy"), busy),
            (text("perf.card.copied"), copied),
            ("Commit", format!("{:.1} GB", gb(card.commit))),
            (text("perf.pipelines"), format!("{}", card.pipelines)),
        ];
        let mut base = rule + 19.0 * k;
        let high = 17.5 * k;
        for (name, figure) in rows {
            let wide = self.put(LABEL, other, base, DIM, &capital(name));
            let style = self.fitted(SMALL, &figure, right - other - wide - 10.0 * k);
            self.put_right(style, right, base, TEXT, &figure);
            base += high;
        }
        if let Some((making, queued)) = card.compiling {
            self.put(LABEL, other, base, AMBER, &capital(text("perf.compiling")));
            self.put_right(SMALL, right, base, AMBER, &cmac_core::i18n::format("perf.compiling_detail", &[&making, &queued]));
            base += high;
        }
        end.max(base - high + 5.0 * k)
    }

    /// Under a rule, in quieter type, what the medium panel showed before and the card above
    /// does not; where it ends.
    fn quiet(&mut self, card: &Card, left: f32, right: f32, y: f32) -> f32 {
        let k = self.k;
        let rule = (y + 9.0 * k).round();
        fill(self.c, (left, rule, right, rule + k.round().max(1.0)), WHITE, 0.10);
        // The last minute's seconds, a bar each by its slowest frame, the newest at the right:
        // the panel's bar graph and its rule for a hitch (`super::perf::bars`). The line above
        // is of the last frames only, a second or two of them.
        let top = rule + 9.0 * k;
        let foot = top + 20.0 * k;
        let wide = self.put(GUIDE, left, foot - 1.0 * k, DIM, "60 s");
        let counted = super::perf::bars(card.seconds.iter().copied());
        // (A bar's room is a sixtieth of the graph whatever the seconds counted so far.)
        let mut bars = vec![(0u8, super::Tone::Dim); SECONDS.saturating_sub(counted.len())];
        bars.extend(counted);
        super::mud::graph(self.c, &bars, (left + wide + 8.0 * k, top, right, foot), k);
        // The last minute's figures: the average and the lows each as the rate its frame time
        // makes, with the time under it; the longest frame as its time (one frame has no rate).
        let (label, value, under) = (foot + 18.0 * k, foot + 34.0 * k, foot + 47.0 * k);
        let cells = [
            ("perf.average", card.average, true),
            ("perf.1pct_low", card.lows.map(|l| l[0]), true),
            ("perf.01pct_low", card.lows.map(|l| l[1]), true),
            ("perf.longest", card.lows.map(|l| l[2]), false),
        ];
        let each = (right - left) / cells.len() as f32;
        for (i, (key, ms, as_rate)) in cells.iter().enumerate() {
            let x = left + each * i as f32;
            let name = cmac_core::i18n::text(key).to_uppercase();
            let style = self.fitted(CAPS, &name, each - 6.0 * k);
            self.put(style, x, label, DIM, &name);
            match (ms, as_rate) {
                (Some(ms), true) => {
                    let wide = self.put(SMALL, x, value, TEXT, &rate_or_dash(Some(*ms)));
                    self.put(SMALL_UNIT, x + wide + 3.0 * k, value, DIM, "fps");
                    let wide = self.put(SMALL_UNIT, x, under, DIM, &time_text(*ms));
                    self.put(SMALL_UNIT, x + wide + 3.0 * k, under, DIM, "ms");
                }
                (Some(ms), false) => {
                    let wide = self.put(SMALL, x, value, TEXT, &time_text(*ms));
                    self.put(SMALL_UNIT, x + wide + 3.0 * k, value, DIM, "ms");
                }
                (None, _) => {
                    self.put(SMALL, x, value, DIM, "-");
                }
            }
        }
        // The card's last second, the memory and the pipelines: two to a row where they fit.
        let busy = card.busy.map_or_else(|| "-".to_owned(), |busy| format!("{busy:.0}%"));
        let card_row = match card.copied_mb {
            Some(copied) => format!("{busy} \u{b7} {copied:.0} MB/frame"),
            None => busy,
        };
        let rows = [
            ("GPU".to_owned(), card_row),
            (capital(cmac_core::i18n::text("perf.pipelines")), format!("{}", card.pipelines)),
            ("RAM".to_owned(), card.ram.map_or_else(|| "-".to_owned(), |(used, total)| format!("{:.1} / {:.1} GB", gb(used), gb(total)))),
            ("Commit".to_owned(), format!("{:.1} GB", gb(card.commit))),
        ];
        let between = 16.0 * k;
        let half = (right - left - between) / 2.0;
        let paired = rows.iter().all(|(name, figure)| self.measure(LABEL, name).0 + 10.0 * k + self.measure(SMALL, figure).0 <= half);
        let mut base = under + 21.0 * k;
        let high = 17.5 * k;
        for (i, (name, figure)) in rows.iter().enumerate() {
            let (from, to) = match (paired, i % 2) {
                (true, 0) => (left, left + half),
                (true, _) => (right - half, right),
                (false, _) => (left, right),
            };
            self.put(LABEL, from, base, DIM, name);
            self.put_right(SMALL, to, base, TEXT, figure);
            if !paired || i % 2 == 1 {
                base += high;
            }
        }
        if let Some((making, queued)) = card.compiling {
            let name = capital(cmac_core::i18n::text("perf.compiling"));
            self.put(LABEL, left, base, AMBER, &name);
            self.put_right(SMALL, right, base, AMBER, &cmac_core::i18n::format("perf.compiling_detail", &[&making, &queued]));
            base += high;
        }
        base - high + 5.0 * k
    }
}

/// The seconds the quiet section's bars are of.
pub(super) const SECONDS: usize = 60;

/// A painted card: its size and straight-alpha pixels.
pub(super) type Painted = (u32, u32, Vec<[u8; 4]>);

/// `card` painted whole for an output `height` high, the line of its graph too.
#[cfg(test)]
pub(super) fn paint(card: &Card, height: u32) -> Painted {
    paint_for(card, height, false).0
}

/// `card` painted for an output `height` high; with `live` without the line of its graph, which
/// comes beside it for the card to draw at every present (`super::stage`), its place given on
/// the picture.
pub(super) fn paint_for(card: &Card, height: u32, live: bool) -> (Painted, Option<Plot>) {
    let k = super::mud::scale(height);
    let head = head(card);
    if card.counter {
        return (counter(&head, k), None);
    }
    let w = (if card.large.is_some() { WIDE_LARGE } else { WIDE } * k).ceil() as u32;
    let mut c = Canvas::new(w, (MOST * k).ceil() as u32);
    c.k = k;
    let (left, right) = (PAD * k, w as f32 - PAD * k);
    let mut pen = Pen { c: &mut c, k };
    let mut y = TOP * k;
    y = pen.head(&head, left, right, y);
    let line;
    if let Some(large) = &card.large {
        // What holds the rate stands at the right of the tags, on a line of its own without any.
        let all = tags(card.generation, card.run);
        let widest = (right - left) * 0.52;
        let above = y;
        y = pen.tags(&all, left, left + widest, y);
        if let Some(limit) = large.limit {
            if y <= above {
                y += (TAG_HIGH + 2.0) * k;
            }
            pen.limit(limit, left, right, above + (6.0 + TAG_HIGH) * k);
        }
        (y, line) = pen.graph(&card.times, LINE_FRAMES_LARGE, left, right, y, 112.0, live);
        y = pen.columns(card, left, right, y);
        y = pen.halves(card, large, left, right, y);
        y = pen.footer(card.generation, large.engine, left, right, y);
    } else {
        y = pen.tags(&tags(card.generation, card.run), left, right, y);
        (y, line) = pen.graph(&card.times, LINE_FRAMES, left, right, y, 74.0, live);
        y = pen.columns(card, left, right, y);
        y = pen.memory("VRAM", card.vram, left, right, y);
        y = pen.footer(card.generation, "", left, right, y);
        y = pen.quiet(card, left, right, y);
    }
    let h = ((y + BOTTOM * k).ceil() as u32).min(c.h);
    (finish(c, h, k), line)
}

/// The FPS counter: the card's first line on a card as wide as it takes.
fn counter(head: &Head, k: f32) -> (u32, u32, Vec<[u8; 4]>) {
    let mut c = Canvas::new((WIDE * 2.0 * k).ceil() as u32, ((TOP + 46.0 + 6.0) * k).ceil() as u32);
    c.k = k;
    let h = c.h;
    let mut pen = Pen { c: &mut c, k };
    let (left, base) = (PAD * k, (TOP + 37.0) * k);
    let mut right = left + pen.rates(head, left, base, 1.0, true);
    if let Some(ms) = &head.ms {
        right += 16.0 * k + pen.frame_time_wide(ms);
        pen.frame_time(ms, right, base);
    }
    let w = ((right + PAD * k).ceil() as u32).min(c.w);
    // Cut to the width it took.
    let mut cut = Canvas::new(w, h);
    cut.k = k;
    for row in 0..h {
        let (from, to) = ((row * c.w * 4) as usize, (row * w * 4) as usize);
        cut.px[to..to + (w * 4) as usize].copy_from_slice(&c.px[from..from + (w * 4) as usize]);
    }
    finish(cut, h, k)
}

/// The picture's first `h` rows on Mudskipper's card, as straight-alpha pixels.
fn finish(mut c: Canvas, h: u32, k: f32) -> (u32, u32, Vec<[u8; 4]>) {
    let w = c.w;
    c.px.truncate((w * h * 4) as usize);
    super::mud::card_under_round(&mut c.px, w, h, k, RADIUS);
    (w, h, super::painted::straight(&c.px))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn generation(each: u32, name: &'static str, making: Making) -> Generation {
        Generation { each, name, making }
    }

    fn texts(tags: &[Tag]) -> Vec<&str> {
        tags.iter().map(|t| t.text.as_str()).collect()
    }

    /// How frame generation stands is what is counted, not what was asked for.
    #[test]
    fn frame_generation_stands_as_it_is_counted() {
        // None asked for, none set.
        assert_eq!(making(false, 0, false, false), Making::Off);
        assert_eq!(making(false, 1, true, false), Making::Off);
        // Asked for and no generator runs.
        assert_eq!(making(true, 0, true, false), Making::NotRunning);
        assert_eq!(making(true, 1, false, false), Making::NotRunning);
        // Set, and the presents counted are more than the title's frames.
        assert_eq!(making(true, 2, true, true), Making::Active);
        // (XeSS's swap chain: a rate shown without a count of presents.)
        assert_eq!(making(false, 2, false, true), Making::Active);
        // Set, and the presents counted are the title's own: it stands aside.
        assert_eq!(making(true, 2, true, false), Making::Paused);
        // Set, and nothing counted yet to say either.
        assert_eq!(making(true, 3, false, false), Making::Measuring);
    }

    /// A tag only for what is true of this run, the most telling first.
    #[test]
    fn the_tags_are_of_what_runs() {
        let none = Run::default();
        assert!(tags(Generation::default(), none).is_empty(), "native, no frame generation: no tag");
        // Frame generation by generator and count; asked for and not running, it has no tag.
        let on = tags(generation(2, "DLSS", Making::Active), none);
        assert_eq!((texts(&on), on[0].kind), (vec!["DLSS FG 2x"], Kind::Generation));
        assert_eq!(texts(&tags(generation(3, "MVFG", Making::Active), none)), ["MVFG 3x"]);
        assert_eq!(texts(&tags(generation(2, "XeSS", Making::Active), none)), ["XeSS FG 2x"]);
        assert_eq!(texts(&tags(generation(2, "", Making::Active), none)), ["FG 2x"]);
        for idle in [Making::Paused, Making::Measuring] {
            let set = tags(generation(2, "FSR", idle), none);
            assert_eq!((texts(&set), set[0].kind), (vec!["FSR FG 2x"], Kind::GenerationIdle));
        }
        assert!(tags(generation(0, "", Making::NotRunning), none).is_empty());
        assert!(tags(generation(0, "", Making::Off), none).is_empty());
        // The upscaler that answers; Ray Reconstruction only with DLSS.
        let upscaler = |upscaler, rr| tags(Generation::default(), Run { upscaler, rr, ..none });
        assert_eq!(texts(&upscaler(crate::dlss::DLSS, false)), ["DLSS"]);
        assert_eq!(texts(&upscaler(crate::dlss::DLSS, true)), ["DLSS RR"]);
        assert_eq!(texts(&upscaler(crate::dlss::FSR, true)), ["FSR"]);
        assert_eq!(texts(&upscaler(crate::dlss::XESS, false)), ["XeSS"]);
        assert_eq!(texts(&upscaler(crate::dlss::DITTO, false)), ["DittoSR"]);
        assert!(upscaler(crate::dlss::OWN, false).is_empty());
        // All of them, in their order.
        let all = tags(generation(4, "DLSS", Making::Active), Run { upscaler: crate::dlss::DLSS, rr: true, rt: true, hdr: true });
        assert_eq!(texts(&all), ["DLSS FG 4x", "DLSS RR", "RT", "HDR"]);
        assert_eq!(all.iter().map(|t| t.kind).collect::<Vec<_>>(), [Kind::Generation, Kind::Upscaler, Kind::Rt, Kind::Hdr]);
    }

    /// Tags go on to a second row and are dropped from the end after it.
    #[test]
    fn tags_wrap_and_are_dropped_from_the_end() {
        // All in one row.
        assert_eq!(tag_rows(&[40.0, 30.0, 20.0], 100.0, 5.0, 2), [vec![0, 1, 2]]);
        // The third does not fit: a second row.
        assert_eq!(tag_rows(&[60.0, 30.0, 20.0, 20.0], 100.0, 5.0, 2), [vec![0, 1], vec![2, 3]]);
        // No third row: the last is dropped.
        assert_eq!(tag_rows(&[90.0, 90.0, 90.0], 100.0, 5.0, 2), [vec![0], vec![1]]);
        assert_eq!(tag_rows(&[90.0, 90.0, 90.0], 100.0, 5.0, 1), [vec![0]]);
        // One wider than the room is left out, the others stay.
        assert_eq!(tag_rows(&[120.0, 30.0], 100.0, 5.0, 2), [vec![1]]);
        assert!(tag_rows(&[], 100.0, 5.0, 2).is_empty());
        // (The gap counts: two of 50 do not share a row of 100.)
        assert_eq!(tag_rows(&[50.0, 50.0], 100.0, 5.0, 2), [vec![0], vec![1]]);
    }

    /// The graph's top steps with the session's frame time, and a single long frame leaves it.
    #[test]
    fn the_graphs_range_follows_the_session() {
        let steady = |ms: f32| vec![ms; 80];
        assert_eq!(range(&[]), 20.0);
        assert_eq!(range(&steady(4.2)), 20.0, "240 fps: the floor, with the guide at 16.6 inside");
        assert_eq!(range(&steady(8.3)), 20.0);
        assert_eq!(range(&steady(16.7)), 33.4);
        // 30 frames a second is not cut: the line runs at half the graph's height.
        assert_eq!(range(&steady(33.3)), 66.7);
        assert_eq!(range(&steady(50.0)), 100.0);
        // Past the last step: what the frames need.
        assert_eq!(range(&steady(800.0)), 1520.0);
        // One frame of half a second among frames of 16.7 ms does not move it.
        let mut hitch = steady(16.7);
        hitch[40] = 500.0;
        assert_eq!(range(&hitch), 33.4);
        for ms in [4.2f32, 8.3, 11.1, 16.7, 22.2, 33.3, 41.0, 66.7] {
            assert!(range(&steady(ms)) >= ms * 1.5, "{ms}: a spike has room over the line");
        }
    }

    /// A spike is well over the median and noticeably longer; the median, not the mean.
    #[test]
    fn a_spike_is_half_again_the_median_and_four_ms_more() {
        // At 60 frames a second: from 25 ms.
        assert!(!spike(16.7, 16.7) && !spike(24.9, 16.7) && spike(25.2, 16.7));
        // At 240: half again the median is 6.3 ms, which nobody sees; from 8.2 ms.
        assert!(!spike(6.5, 4.2) && spike(8.3, 4.2));
        // At 144: a doubled frame (13.9 ms) is one, under the reference's floor of 16.6 ms.
        assert!(spike(13.9, 6.9));
        // At 30: 50 ms and up.
        assert!(!spike(49.0, 33.3) && spike(50.1, 33.3));
        assert!(!spike(10.0, 0.0), "no frames, no spike");
        // The median does not move with the spikes themselves.
        let mut times = vec![10.0f32; 80];
        times[10] = 400.0;
        times[11] = 400.0;
        assert_eq!(median(&times), 10.0);
        assert_eq!(times.iter().filter(|&&ms| spike(ms, median(&times))).count(), 2);
        assert_eq!(median(&[]), 0.0);
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
    }

    /// The guides are those that fit: 16.6 and 8.3, and 33.3 where the graph reaches it.
    #[test]
    fn the_guides_are_those_that_fit() {
        // 60 frames a second, a graph 56 pixels high, labels 10: both, 14 pixels apart.
        assert_eq!(guides(33.4, 56.0, 10.0), [16.6, 8.3]);
        assert_eq!(guides(20.0, 56.0, 10.0), [16.6, 8.3]);
        // 30 frames a second: 8.3 would sit on 16.6's label; 33.3 shows the session's own line.
        assert_eq!(guides(66.7, 56.0, 10.0), [16.6, 33.3]);
        // A higher graph has room for all three.
        assert_eq!(guides(66.7, 112.0, 10.0), [16.6, 8.3, 33.3]);
        // Far out, none is clear of the foot.
        assert!(guides(1000.0, 56.0, 10.0).is_empty());
    }

    /// Calm up to 85 % of the budget, amber above, red above 93 %.
    #[test]
    fn the_memory_bar_turns_amber_above_85_and_red_above_93() {
        let of = |percent: u64| level(percent * 1_000_000, 100_000_000);
        assert_eq!((of(0), of(50), of(85)), (Level::Calm, Level::Calm, Level::Calm));
        assert_eq!((of(86), of(88), of(93)), (Level::Amber, Level::Amber, Level::Amber));
        assert_eq!((of(94), of(95), of(100), of(130)), (Level::Red, Level::Red, Level::Red, Level::Red));
        assert_eq!(level(85_000_001, 100_000_000), Level::Amber);
        assert_eq!(level(93_000_001, 100_000_000), Level::Red);
        // No budget known: nothing to hold the use against.
        assert_eq!(level(5, 0), Level::Calm);
        // (Whole gigabytes do not overflow.)
        assert_eq!(level(u64::MAX, u64::MAX), Level::Red);
    }

    /// A figure that is not known reads "-", never 0 or a guess.
    #[test]
    fn what_is_not_known_reads_as_a_dash() {
        assert_eq!((ms_or_dash(None), ms_or_dash(Some(f32::NAN))), ("-".to_owned(), "-".to_owned()));
        assert_eq!((ms_or_dash(Some(7.24)), ms_or_dash(Some(0.0)), ms_or_dash(Some(123.4))), ("7.2".to_owned(), "0.0".to_owned(), "123".to_owned()));
        assert_eq!((rate_or_dash(None), rate_or_dash(Some(0.0)), rate_or_dash(Some(f32::INFINITY))), ("-".to_owned(), "-".to_owned(), "-".to_owned()));
        assert_eq!(rate_or_dash(Some(9.6)), "104");
        // Before a frame was timed the first line has no rate and no frame time.
        assert_eq!(head(&Card::default()), Head { rate: "-".to_owned(), shown: None, ms: None });
    }

    /// The first line: the title's rate alone, or with the rate shown after it.
    #[test]
    fn the_first_line_with_and_without_frame_generation() {
        let without = Card { rate: Some((61.6, 16.23)), ..Card::default() };
        assert_eq!(head(&without), Head { rate: "62".to_owned(), shown: None, ms: Some("16.2".to_owned()) });
        // With: the title's rate first, and the rate counted at the swap chain as it is, not
        // the title's doubled.
        let with = Card { shown: Some(117.4), ..without.clone() };
        assert_eq!(head(&with), Head { rate: "62".to_owned(), shown: Some("117".to_owned()), ms: Some("16.2".to_owned()) });
        // A rate that is the title's times a count (XeSS's swap chain) says so.
        let estimated = Card { shown: Some(123.2), shown_estimated: true, ..without.clone() };
        assert_eq!(head(&estimated).shown.as_deref(), Some("~123"));
    }

    /// The small panel's dot by the title's rate.
    #[test]
    fn the_dot_is_good_from_58_and_fair_from_40() {
        assert_eq!((health(144.0), health(58.0)), (Health::Good, Health::Good));
        assert_eq!((health(57.9), health(40.0)), (Health::Fair, Health::Fair));
        assert_eq!((health(39.9), health(0.0)), (Health::Poor, Health::Poor));
    }

    /// The footer has a line of its own for each way frame generation stands.
    #[test]
    fn each_standing_has_its_line() {
        let all = [Making::Off, Making::Active, Making::Paused, Making::NotRunning, Making::Measuring];
        let keys: std::collections::HashSet<&str> = all.iter().map(|&m| standing(m).0).collect();
        assert_eq!(keys.len(), all.len());
        for key in keys {
            assert!(cmac_core::i18n::lookup(key).is_some(), "{key} is in no catalog");
        }
        assert!(cmac_core::i18n::lookup("perf.card.cpu").is_some());
    }

    /// Frame times for a picture: `n` frames about `ms` long, with what `odd` adds to some.
    pub(in super::super) fn frames(n: usize, ms: f32, odd: impl Fn(usize) -> f32) -> Vec<f32> {
        (0..n).map(|i| ms + ((i * 37 % 11) as f32 - 5.0) * ms * 0.012 + odd(i)).collect()
    }

    /// The cards the pictures show (`super::super::mud`'s `pictures`), by name.
    pub(in super::super) fn samples() -> Vec<(&'static str, Card)> {
        const GB: u64 = 1 << 30;
        let quiet = Card {
            counter: false,
            rate: Some((138.2, 7.24)),
            shown: None,
            shown_estimated: false,
            generation: Generation::default(),
            run: Run { upscaler: crate::dlss::DLSS, rr: false, rt: true, hdr: false },
            times: frames(120, 7.2, |_| 0.0),
            gpu_ms: Some(6.8),
            cpu_ms: Some(2.1),
            lows: Some([9.6, 11.4, 24.1]),
            average: Some(7.6),
            vram: Some((8 * GB, 16 * GB)),
            seconds: frames(60, 9.5, |i| if i == 22 { 14.6 } else { 0.0 }),
            busy: Some(97.0),
            copied_mb: Some(41.0),
            ram: Some((18 * GB + GB / 5, 32 * GB - GB / 10)),
            commit: 9 * GB + GB * 4 / 5,
            pipelines: 12345,
            compiling: None,
            large: None,
        };
        // (Twice the frames of the medium one in its graph.)
        let long = frames(240, 7.2, |i| if i == 71 { 14.0 } else { 0.0 });
        let large = Large {
            limit: Some(Limit::Card),
            cap: None,
            spread: Some((
                (0..SPREAD).map(|i| match i { 5 => 90, 6 => 900, 7 => 2600, 8 => 1100, 9 => 420, 10 => 160, 11 => 60, 12 => 22, 14 => 9, 17 => 5, 24 => 3, 38 => 1, 49 => 2, _ => 0 }).collect(),
                [0.9978, 0.9994],
            )),
            names: Some(["RTX 5070 Ti".into(), "32.0.15.6614 (566.14)".into(), "Ryzen 7 9800X3D".into(), "32GB G.Skill DDR5-6000".into()]),
            output: Some([2560, 1440]),
            rendered: Some([1706, 960]),
            engine: "CMAC",
        };
        vec![
            // Frame generation off, the memory half full.
            ("fg-off", quiet.clone()),
            // Frame generation on, a spike in the graph, the memory at 88 %.
            (
                "fg-on",
                Card {
                    rate: Some((62.3, 16.05)),
                    shown: Some(123.6),
                    generation: Generation { each: 2, name: "DLSS", making: Making::Active },
                    run: Run { upscaler: crate::dlss::DLSS, rr: true, rt: true, hdr: false },
                    times: frames(120, 16.1, |i| match i {
                        77 => 14.0,
                        101 => 31.0,
                        _ => 0.0,
                    }),
                    gpu_ms: Some(14.9),
                    cpu_ms: Some(3.4),
                    lows: Some([21.3, 30.2, 47.0]),
                    average: Some(16.4),
                    vram: Some((88 * GB / 10, 10 * GB)),
                    seconds: frames(60, 19.0, |i| match i {
                        8 | 41 => 28.0,
                        _ => 0.0,
                    }),
                    ..quiet.clone()
                },
            ),
            // Every tag there is, frame generation standing aside, the memory at 95 %, a session
            // at 30 frames a second, pipelines being made.
            (
                "tags",
                Card {
                    rate: Some((30.1, 33.2)),
                    generation: Generation { each: 4, name: "DittoSR", making: Making::Paused },
                    run: Run { upscaler: crate::dlss::DITTO, rr: false, rt: true, hdr: true },
                    times: frames(120, 33.3, |i| match i {
                        60 => 30.0,
                        110 => 90.0,
                        _ => 0.0,
                    }),
                    gpu_ms: Some(31.8),
                    cpu_ms: Some(6.9),
                    lows: Some([48.0, 71.0, 123.4]),
                    average: Some(34.0),
                    vram: Some((95 * GB / 10, 10 * GB)),
                    seconds: frames(60, 40.0, |i| if i % 13 == 5 { 50.0 } else { 0.0 }),
                    compiling: Some((3, 12)),
                    ..quiet.clone()
                },
            ),
            // Nothing known yet: the first moment, and a card whose clock does not watch.
            (
                "unknown",
                Card {
                    counter: false,
                    generation: Generation { each: 0, name: "", making: Making::NotRunning },
                    times: Vec::new(),
                    seconds: Vec::new(),
                    commit: 3 * GB,
                    pipelines: 0,
                    ..Card::default()
                },
            ),
            // The large panel: held by the card, and by the cap with frame generation.
            ("large", Card { times: long, large: Some(large.clone()), ..quiet.clone() }),
            (
                "large-cap",
                Card {
                    rate: Some((58.6, 17.06)),
                    shown: Some(116.9),
                    generation: Generation { each: 2, name: "DLSS", making: Making::Active },
                    run: Run { upscaler: crate::dlss::DLSS, rr: true, rt: true, hdr: true },
                    times: frames(240, 17.0, |i| if i == 184 { 26.0 } else { 0.0 }),
                    gpu_ms: Some(12.4),
                    cpu_ms: Some(4.4),
                    busy: Some(73.0),
                    compiling: Some((3, 12)),
                    large: Some(Large { limit: Some(Limit::Cap), cap: Some(60.0), engine: "CMAC Native", ..large }),
                    ..quiet.clone()
                },
            ),
            // The FPS counter, with frame generation.
            (
                "counter",
                Card {
                    counter: true,
                    rate: Some((62.3, 16.05)),
                    shown: Some(123.6),
                    generation: Generation { each: 2, name: "DLSS", making: Making::Active },
                    ..Card::default()
                },
            ),
            ("counter-plain", Card { counter: true, rate: Some((138.2, 7.24)), ..Card::default() }),
        ]
    }

    /// What holds the rate is said only by what is measured.
    #[test]
    fn what_holds_the_rate_is_what_is_measured() {
        let at = |fps: f32| Some((fps, 1000.0 / fps));
        assert_eq!(limit(None, None, Some(99.0), None, None), None);
        assert_eq!(limit(at(60.0), None, None, None, Some(3.0)), None, "the card's share is not known");
        assert_eq!(limit(at(59.4), Some(60.0), Some(99.0), Some(16.5), None), Some(Limit::Cap));
        assert_eq!(limit(at(48.0), Some(60.0), Some(98.0), Some(20.4), Some(4.0)), Some(Limit::Card));
        assert_eq!(limit(at(48.0), None, Some(70.0), Some(14.0), Some(18.5)), Some(Limit::Engine));
        assert_eq!(limit(at(48.0), None, Some(70.0), Some(14.0), Some(5.0)), Some(Limit::Game));
        for l in [Limit::Cap, Limit::Card, Limit::Engine, Limit::Game] {
            assert!(cmac_core::i18n::lookup(limit_line(l).0).is_some(), "{l:?}");
        }
        for key in ["graphics", "driver", "processor", "memory", "output", "rendered", "cap", "cap_none", "busy", "copied", "at_least"] {
            assert!(cmac_core::i18n::lookup(&format!("perf.card.{key}")).is_some(), "{key}");
        }
    }

    /// The full panel names the engine, either one, on the line it has already.
    #[test]
    fn the_full_panel_names_the_engine_without_a_new_line() {
        let large = |name: &str| samples().into_iter().find(|(n, _)| *n == name).expect("a sample").1;
        for name in ["large", "large-cap"] {
            let paint = |engine: &'static str| {
                let mut card = large(name);
                card.large.as_mut().expect("a large one").engine = engine;
                paint_for(&card, 1080, false).0
            };
            let (none, standard, native) = (paint(""), paint("CMAC"), paint("CMAC Native"));
            assert!(none.2 != standard.2 && standard.2 != native.2, "{name}: named");
            assert_eq!([(standard.0, standard.1), (native.0, native.1)], [(none.0, none.1); 2], "{name}: no new line");
        }
    }

    /// With the line left to the card, the picture has the same size and its place on it.
    #[test]
    fn the_live_line_has_its_place_on_the_picture() {
        for (name, card) in samples() {
            let ((w, h, still), none) = paint_for(&card, 1080, false);
            let ((lw, lh, live), line) = paint_for(&card, 1080, true);
            assert_eq!(((w, h), none), ((lw, lh), None), "{name}");
            let Some(line) = line else {
                assert!(card.counter || card.times.is_empty(), "{name}");
                continue;
            };
            let f = line.frame;
            assert!(f[0] > 0.0 && f[1] > 0.0 && f[2] < w as f32 && f[3] < h as f32 && f[2] - f[0] > 200.0, "{name}: {f:?}");
            assert!(line.spike > median(&card.times) && line.range.1 >= RANGE_FLOOR);
            // Nothing else differs from the picture with its line.
            let outside = |i: usize| {
                let (x, y) = ((i % w as usize) as f32, (i / w as usize) as f32);
                x < f[0] - 8.0 || x > f[2] + 8.0 || y < f[1] - 8.0 || y > f[3] + 8.0
            };
            assert!((0..still.len()).filter(|&i| outside(i)).all(|i| still[i] == live[i]), "{name}");
            assert!(still != live, "{name}");
        }
    }

    /// The card is painted at every size with something on it, the counter as its first line.
    #[test]
    fn the_card_is_painted_at_every_size() {
        for height in [720u32, 1080, 1440, 2160] {
            let k = super::super::mud::scale(height);
            let mut sizes = Vec::new();
            for (name, card) in samples() {
                let (w, h, px) = paint(&card, height);
                assert_eq!(px.len(), (w * h) as usize, "{name} at {height}");
                assert!(px.iter().any(|p| p[3] == 255), "{name} at {height}: the stripe is solid");
                if card.counter {
                    assert!(w < (WIDE * k) as u32 && h < (80.0 * k) as u32, "{name} at {height}: {w} x {h}");
                } else {
                    let wide = if card.large.is_some() { WIDE_LARGE } else { WIDE };
                    assert_eq!(w, (wide * k).ceil() as u32, "{name} at {height}");
                    assert!(h > (300.0 * k) as u32 && h < (MOST * k) as u32, "{name} at {height}: {h}");
                    sizes.push(h);
                }
            }
            assert!(!sizes.is_empty());
        }
    }
}
