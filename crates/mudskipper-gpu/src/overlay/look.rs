//! Larp+'s on-screen panels on Mudskipper's engine, drawn by Larp+'s own
//! drawing code (2026-12-11, the user after testing that day's build: "the f1
//! and f5 arent 1 to 1 like nvidia they look slithgly different make it look 1
//! to 1 same for all menus, 1 to 1 means that all options for nvidia are shown
//! and the nvidia options arent shown in amd and visa versa").
//!
//! Ported from the Larp+ builds (`larp-gpu` `overlay/mud.rs`, `overlay/painted.rs`,
//! `overlay/painted/{canvas,small,paint}.rs`, `overlay/perf.rs`' panel and
//! `overlay/specs.rs`' rows, `overlay/panels.rs`' corner): the same card (dark
//! plum, the rose-to-orange stripe, the fine line round it), the same fonts
//! (Windows' Bahnschrift SemiBold Condensed and Segoe UI through GDI), sizes,
//! rows, value formats, graph, tiles and meter, in the same places (the top
//! left corner and the top right, `14 / 941` of the output's height from its
//! edges). The pictures are painted on the processor as there and shown as a
//! texture of the egui overlay at whole pixels (no scaling), so they are the
//! same pixels.
//!
//! Fed from Mudskipper's engine's figures (`super::ui::Stats`, `super::specs`)
//! and the frame times it notes ([`frame`]). Rows Larp+ for AMD shows that
//! this engine has no figure for are left out, never made up: the GPU row
//! gives the card's busy share without larp's "MB/frame" (this engine copies
//! no title memory a frame), and the compiling row gives the pipelines being
//! made without a queue (this engine keeps none). Rows only NVIDIA's build has
//! (DLSS, DLSS-G through Streamline, XeSS) are not here: Larp+ for AMD has
//! none of them either.
//!
//! As on Larp+ (2026-12-09 there), the corner's and the top right's panels
//! wait while the F1 or F11 menu shows. Where a picture cannot be painted
//! (GDI gives nothing), the egui panels of `super::ui` draw it as before.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use super::lang::{t, tf};
use super::ui::Stats;

// ---------------------------------------------------------------------------
// The panel grid (Larp+'s `overlay.rs` types, the parts its panels use).
// ---------------------------------------------------------------------------

/// The colour of a span of text (Larp+'s `Tone`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Heading,
    Text,
    Dim,
    /// A value as it stands.
    Value,
    /// A value over its limit (larp: "fixed elsewhere"; amber).
    Fixed,
    /// A colour of its own.
    Rgb([u8; 3]),
}

/// Larp+'s `overlay::tone`: Mudskipper's palette.
fn tone(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Heading => [246, 242, 250],
        Tone::Text => [208, 196, 222],
        Tone::Dim => [144, 130, 164],
        Tone::Value => [246, 138, 178],
        Tone::Fixed => [255, 198, 96],
        Tone::Rgb(colour) => colour,
    }
}

/// What a row is, which sets its height (Larp+'s `Band`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Band {
    Plain,
    Title,
    Rule,
    Bars(Vec<(u8, Tone)>),
    Head,
    Meter { parts: Vec<(u16, [u8; 3])>, mark: Option<u16>, thick: u8 },
    Tiles(Vec<Tile>),
}

/// One of [`Band::Tiles`]' figures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tile {
    pub(crate) label: String,
    pub(crate) value: String,
    pub(crate) note: String,
    pub(crate) tone: Tone,
}

/// Text at a column of the panel's grid.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Span {
    pub(crate) column: u16,
    pub(crate) text: String,
    pub(crate) tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Row {
    pub(crate) band: Band,
    pub(crate) spans: Vec<Span>,
}

/// A panel: rows of spans on a grid `columns` characters wide.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Panel {
    pub(crate) columns: u16,
    pub(crate) rows: Vec<Row>,
}

/// The columns kept clear between a row's left text and its value (larp's).
const FIT_GAP: u16 = 2;

/// Larp+'s `i18n::display_width`: a wide (East Asian) character takes two
/// columns.
fn display_width(text: &str) -> usize {
    text.chars()
        .map(|c| {
            let u = c as u32;
            let wide = matches!(u, 0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFD);
            if wide { 2 } else { 1 }
        })
        .sum()
}

impl Panel {
    /// Larp+'s `Panel::fit`: widened to what its rows need, the values held
    /// against the right edge moved out with it.
    fn fit(mut self, least: u16) -> Self {
        let edge = self.columns;
        let width = |row: &Row, i: usize| {
            let big = if row.band == Band::Head && i == 0 { 2 } else { 1 };
            display_width(&row.spans[i].text) as u16 * big
        };
        let mut wanted = edge.max(least);
        for row in &self.rows {
            if matches!(row.band, Band::Bars(_) | Band::Meter { .. } | Band::Rule | Band::Tiles(_)) {
                continue;
            }
            let mut spans: Vec<(u16, u16)> =
                (0..row.spans.len()).map(|i| (row.spans[i].column, row.spans[i].column + width(row, i))).collect();
            spans.sort_unstable();
            let mut reach = 0u16;
            for (start, end) in spans {
                if end == edge && start > 0 && reach > 0 {
                    wanted = wanted.max(edge + (reach + FIT_GAP).saturating_sub(start));
                } else {
                    wanted = wanted.max(end);
                }
                reach = reach.max(end);
            }
        }
        let moved = wanted - edge;
        if moved > 0 {
            for row in &mut self.rows {
                for i in 0..row.spans.len() {
                    if row.spans[i].column + width(row, i) == edge && row.spans[i].column > 0 {
                        row.spans[i].column += moved;
                    }
                }
            }
        }
        self.columns = wanted;
        self
    }
}

// ---------------------------------------------------------------------------
// The frames (Larp+'s `perf.rs` sampler and `painted.rs` recorder).
// ---------------------------------------------------------------------------

/// Larp+'s panel width in characters with English labels.
const COLUMNS: u16 = 30;
/// The frames the graph has bars for (larp's `graph(COLUMNS)`).
const GRAPH: usize = COLUMNS as usize * 4;
/// The rate and the time are of the last second's frames (larp's).
const RATE_OVER_MS: f32 = 1000.0;
/// The lows and the longest frame are of the last minute's (larp's).
const LOWS_OVER_MS: f32 = 60_000.0;
/// After the small panel opens, frames are not counted for this long
/// (larp's `painted::WARM_MS`).
const WARM_MS: f32 = 2000.0;
/// How often the small panel is painted anew (larp's `painted::EVERY`).
const SMALL_EVERY: Duration = Duration::from_millis(500);

/// The frames noted since the panel took its size.
struct Frames {
    /// The panel's size they are for (`super::HUD`): a change starts anew, as
    /// larp's sampler and recorder do.
    size: u8,
    /// The last [`GRAPH`] frames' times (ms), oldest first.
    times: VecDeque<f32>,
    /// The last minute's, and their sum.
    minute: VecDeque<f32>,
    minute_ms: f32,
    /// Milliseconds noted since the start (the small panel's warm-up).
    noted_ms: f32,
}

static FRAMES: Mutex<Frames> =
    Mutex::new(Frames { size: u8::MAX, times: VecDeque::new(), minute: VecDeque::new(), minute_ms: 0.0, noted_ms: 0.0 });

/// One of the title's frames was presented, `ms` after the one before
/// (`crate::host::panel`, while any panel shows).
pub(crate) fn frame(ms: f32) {
    let size = super::HUD.load(Relaxed);
    let mut f = FRAMES.lock().unwrap_or_else(|e| e.into_inner());
    if f.size != size {
        *f = Frames { size, times: VecDeque::new(), minute: VecDeque::new(), minute_ms: 0.0, noted_ms: 0.0 };
    }
    f.noted_ms += ms;
    f.times.push_back(ms);
    while f.times.len() > GRAPH {
        f.times.pop_front();
    }
    // (The small panel counts its lows after a warm-up, as larp's does.)
    if size != super::HUD_SMALL || f.noted_ms >= WARM_MS {
        f.minute.push_back(ms);
        f.minute_ms += ms;
        while f.minute.len() > 1 && f.minute_ms - f.minute[0] >= LOWS_OVER_MS {
            f.minute_ms -= f.minute.pop_front().unwrap_or(0.0);
        }
    }
}

/// Larp+'s `perf::frame_lows`: the 1 % low, the 0.1 % low (each the mean of
/// the slowest frames) and the longest frame; none under 100 frames.
fn frame_lows(times: impl ExactSizeIterator<Item = f32>) -> Option<[f32; 3]> {
    let count = times.len();
    if count < 100 {
        return None;
    }
    let mut samples: Vec<_> = times.collect();
    let one = count.div_ceil(100);
    let tenth = count.div_ceil(1000);
    let descending = |a: &f32, b: &f32| b.total_cmp(a);
    samples.select_nth_unstable_by(one - 1, descending);
    let tail = &mut samples[..one];
    tail.sort_unstable_by(descending);
    Some([tail.iter().sum::<f32>() / one as f32, tail[..tenth].iter().sum::<f32>() / tenth as f32, tail[0]])
}

/// The last `over` ms of frames: how many and their summed time.
fn last(times: &VecDeque<f32>, over: f32) -> (u32, f32) {
    let (mut n, mut sum) = (0u32, 0.0f32);
    for &ms in times.iter().rev() {
        if sum >= over {
            break;
        }
        (n, sum) = (n + 1, sum + ms);
    }
    (n, sum)
}

/// Frame generation: frames shown for each of the title's (0: off), as
/// larp's `perf::generation` counts them, from this engine's rates.
fn generation_each(s: &Stats) -> u32 {
    match s.generation {
        Some(g) if g.share > 0.0 => (1.0 + g.share).round() as u32,
        _ => 0,
    }
}

/// The rate frames are shown at while some are generated.
fn shown_fps(s: &Stats) -> Option<f64> {
    s.generation.filter(|g| g.share > 0.0).map(|g| g.presented_fps)
}

/// What upscales, as larp names it ("FSR"; "" for the game's own). This
/// engine names FidelityFX's upscaler `AMD FSR ...` (`super::upscaler`).
fn upscaler_short() -> &'static str {
    match super::upscaler() {
        Some(line) if line.starts_with("NVIDIA") => "DLSS",
        Some(line) if line.contains("FSR") || line.contains("FidelityFX") => "FSR",
        _ => "",
    }
}

// ---------------------------------------------------------------------------
// The panels' rows (Larp+'s `perf.rs` `Sampler::panel` and `specs.rs` `rows`).
// ---------------------------------------------------------------------------

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span { column, text: text.into(), tone }
}

/// A span that ends at the panel's right edge.
fn right(text: impl Into<String>, tone: Tone) -> Span {
    let text = text.into();
    span(COLUMNS.saturating_sub(display_width(&text) as u16), text, tone)
}

fn rule() -> Row {
    Row { band: Band::Rule, spans: Vec::new() }
}

/// A row of a label at the left and its value at the right.
fn line(label: &str, value: impl Into<String>, tone: Tone) -> Row {
    Row { band: Band::Plain, spans: vec![span(0, label, Tone::Dim), right(value, tone)] }
}

/// Larp's title band's note: what upscales and how many frames are shown for
/// each of the title's ("FSR · 2x").
fn title_note(each: u32) -> String {
    match (upscaler_short(), each > 1) {
        ("", false) => String::new(),
        ("", true) => format!("{each}x"),
        (u, false) => u.to_owned(),
        (u, true) => format!("{u} \u{b7} {each}x"),
    }
}

/// A frame time alone: "7.2 ms", a decimal under 100 ms.
fn time(ms: f32) -> String {
    if ms < 99.95 { format!("{ms:.1} ms") } else { format!("{ms:.0} ms") }
}

/// A tile of the last minute's frames.
fn tile(key: &'static str, ms: Option<f32>, tone: Tone) -> Tile {
    let label = t(key).to_owned();
    match ms {
        Some(ms) => Tile { label, value: format!("{:.0}", 1000.0 / ms.max(0.001)), note: format!("fps \u{b7} {}", time(ms)), tone },
        None => Tile { label, value: "-".to_owned(), note: String::new(), tone: Tone::Dim },
    }
}

fn gb(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 30)
}

/// The rate frame generation presents at, in the head (larp's).
const GENERATED: [u8; 3] = [132, 204, 148];

/// The performance panel's head row: the rate large, the shown rate in
/// brackets, "FPS" and the frame time at the right.
fn head(f: &Frames, s: &Stats) -> Row {
    let (n, sum) = last(&f.times, RATE_OVER_MS);
    let mut head = Vec::new();
    if n > 0 {
        let rate = format!("{:.0}", n as f32 * 1000.0 / sum);
        let mut after = rate.chars().count() as u16 * 2 + 1;
        head.push(span(0, rate, Tone::Heading));
        if let Some(shown) = shown_fps(s) {
            let shown = format!("({shown:.0})");
            let width = shown.chars().count() as u16;
            head.push(span(after, shown, Tone::Rgb(GENERATED)));
            after += width + 1;
        }
        head.push(span(after, "FPS", Tone::Value));
        head.push(right(format!("{:.1} ms", sum / n as f32), Tone::Heading));
    } else {
        head.push(span(0, "-", Tone::Dim));
        head.push(span(3, "FPS", Tone::Value));
    }
    Row { band: Band::Head, spans: head }
}

/// F3/F9's full panel (larp's medium one), as Larp+ for AMD makes it.
fn perf_panel(f: &Frames, s: &Stats) -> Panel {
    let each = generation_each(s);
    let mut rows = vec![Row { band: Band::Title, spans: vec![span(0, "MUDSKIPPER", Tone::Value), right(title_note(each), Tone::Dim)] }];
    rows.push(head(f, s));
    // The frames' times, a bar each; a hitch (half again the median) in amber.
    let longest = f.times.iter().copied().fold(0.0f32, f32::max);
    let mut sorted: Vec<f32> = f.times.iter().copied().collect();
    sorted.sort_by(f32::total_cmp);
    let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
    let top = longest.max(1000.0 / 30.0);
    let bars = f
        .times
        .iter()
        .map(|&ms| {
            let tone = if ms > 1.5 * median { Tone::Fixed } else { Tone::Value };
            ((ms / top * 255.0).clamp(0.0, 255.0) as u8, tone)
        })
        .collect();
    rows.push(Row { band: Band::Bars(bars), spans: Vec::new() });
    let lows = frame_lows(f.minute.iter().copied());
    let average = (!f.minute.is_empty()).then(|| f.minute_ms / f.minute.len() as f32);
    rows.push(Row {
        band: Band::Tiles(vec![
            tile("perf.average", average, Tone::Heading),
            tile("perf.1pct_low", lows.map(|l| l[0]), Tone::Value),
            tile("perf.01pct_low", lows.map(|l| l[1]), Tone::Value),
        ]),
        spans: Vec::new(),
    });
    rows.push(line(t("perf.longest"), lows.map_or_else(|| "-".to_owned(), |l| time(l[2])), Tone::Dim));
    rows.push(rule());
    // The card's busy share (larp adds the MB of title memory a frame copies:
    // this engine copies none, so that part is left out).
    if s.card_ms > 0.0 || s.card_busy > 0.0 {
        rows.push(line("GPU", format!("{:.0}%", s.card_busy), Tone::Value));
    }
    // (Larp's "Commit" here was the process's commit, which on this driver
    // holds the card's own memory too, 29-39 GB in play: 2026-12-13, the RAM
    // as Task Manager counts it and without the card's memory instead.)
    rows.push(line("RAM", format!("{:.1} GB", gb(s.ram_working)), Tone::Value));
    rows.push(line(t("perf.ram_less_card"), format!("{:.1} GB", gb(s.ram_less_card)), Tone::Value));
    if let Some((used, budget)) = s.vram_local {
        let colour = if used > budget { Tone::Fixed } else { Tone::Value };
        rows.push(line("VRAM", format!("{:.1} / {:.1} GB", gb(used), gb(budget)), colour));
        let share = (u128::from(used.min(budget)) * u128::from(u16::MAX) / u128::from(budget.max(1))) as u16;
        rows.push(Row { band: Band::Meter { parts: vec![(share, tone(colour))], mark: None, thick: 3 }, spans: Vec::new() });
    }
    rows.push(line(t("perf.pipelines"), format!("{}", s.pipelines.iter().sum::<u64>()), Tone::Value));
    if s.pipelines_making > 0 {
        // (This engine keeps no queue behind those being made: larp's
        // "{0} now, {1} queued" with none queued.)
        rows.push(line(t("perf.compiling"), tf("perf.compiling_detail", &[&s.pipelines_making, &0]), Tone::Fixed));
    }
    Panel { columns: COLUMNS, rows }
}

/// The FPS counter (`MUD_FPS_COUNTER`, larp's `LARP_FPS_COUNTER`): the
/// panel's head row alone.
fn counter_panel(f: &Frames, s: &Stats) -> Panel {
    Panel { columns: COLUMNS, rows: vec![head(f, s)] }
}

/// The specs' panel width (larp's `specs::COLUMNS`).
const SPECS_COLUMNS: u16 = 40;

/// A specs row (larp's `specs::line`: ASCII only, as larp's).
fn specs_line(label: &str, value: &str, tone: Tone) -> Row {
    let value: String = value.chars().map(|c| if c.is_ascii() { c } else { '?' }).collect();
    let width = value.chars().count() as u16;
    Row { band: Band::Plain, spans: vec![span(0, label, Tone::Dim), span(SPECS_COLUMNS.saturating_sub(width), value, tone)] }
}

/// F5's rows, as Larp+ for AMD shows them (its `specs::rows`).
fn specs_rows(s: &Stats) -> Vec<Row> {
    use super::specs::{adapter_read, ram, ram_line, short_cpu, short_gpu, windows_read};
    let heading = "SYSTEM SPECS";
    let mut rows = vec![Row {
        band: Band::Title,
        spans: vec![span(0, "MUDSKIPPER", Tone::Value), span(SPECS_COLUMNS - heading.len() as u16, heading, Tone::Dim)],
    }];
    if s.gpu_name.is_empty() {
        rows.push(specs_line("GPU", "not known yet", Tone::Dim));
    } else {
        rows.push(specs_line("GPU", &short_gpu(&s.gpu_name), Tone::Text));
        let vram = match (s.vram_local, s.vram_dedicated.filter(|&d| d > 0)) {
            (Some((used, _)), Some(all)) => format!("{:.1} / {:.1} GB", gb(used), gb(all)),
            (Some((used, budget)), None) => format!("{:.1} / {:.1} GB", gb(used), gb(budget)),
            (None, Some(all)) => format!("{:.1} GB", gb(all)),
            (None, None) => "-".to_owned(),
        };
        rows.push(specs_line("VRAM", &vram, Tone::Value));
        // (What is not read yet, `super::specs`' thread reads it, is left
        // out, not waited for.)
        if let Some(a) = adapter_read() {
            rows.push(specs_line("Driver", &a.driver, Tone::Text));
        }
        if !s.cpu_name.is_empty() {
            rows.push(specs_line("CPU", &short_cpu(&s.cpu_name), Tone::Text));
        }
        rows.push(specs_line("RAM", &ram_line(ram(), s.ram_total), Tone::Text));
        // (2026-12-15, the user's: the game's own RAM, as Task Manager counts
        // it (the private working set), of the PC's, not the whole PC's use;
        // the process's private bytes where the working set was not read.)
        let game = if s.ram_working > 0 { s.ram_working } else { s.commit };
        rows.push(specs_line("Game RAM", &format!("{:.1} / {:.1} GB", gb(game), gb(s.ram_total)), Tone::Value));
        if let Some(w) = windows_read() {
            rows.push(specs_line("Windows", w, Tone::Text));
        }
    }
    let size = if s.size.0 > 0 { format!("{}x{}", s.size.0, s.size.1) } else { "-".to_owned() };
    rows.push(specs_line("Output", &size, Tone::Text));
    let upscaler = match upscaler_short() {
        "" => "the game's own",
        u => u,
    };
    rows.push(specs_line("Upscaler", upscaler, Tone::Text));
    let each = generation_each(s);
    let generation = if each > 1 {
        let by = crate::interp::method_label().map_or("FSR", |m| if m.contains("FSR") { "FSR" } else { m });
        format!("{by} {each}x")
    } else {
        "off".to_owned()
    };
    rows.push(specs_line("Frame generation", &generation, Tone::Text));
    rows.push(specs_line("Engine", super::specs::ENGINE, Tone::Dim));
    rows
}

/// The top right corner's panel (larp's `specs::refresh`): the recording's
/// lines, then the specs while F5 shows them; none for nothing.
fn right_panel(s: &Stats, specs: bool) -> Option<Panel> {
    let rec = super::record::corner_lines();
    if rec.is_empty() && !specs {
        return None;
    }
    let widest = rec.iter().map(|l| display_width(l) as u16).max().unwrap_or(0);
    let mut rows: Vec<Row> = rec.into_iter().map(|l| Row { band: Band::Plain, spans: vec![span(0, l, Tone::Value)] }).collect();
    if specs {
        rows.extend(specs_rows(s));
    }
    Some(Panel { columns: if specs { SPECS_COLUMNS.max(widest.min(72)) } else { widest.clamp(24, 72) }, rows })
}

// ---------------------------------------------------------------------------
// Painting (Larp+'s `overlay/mud.rs`).
// ---------------------------------------------------------------------------

/// Where a panel is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Corner,
    Right,
    /// F1's performance alert, at the top centre (2026-12-18, as the NVIDIA
    /// engine's `Place::Alert`).
    Alert,
}

const REF_H: f32 = 1080.0;
const SMALLER: f32 = 0.85;
const PAD: f32 = 16.0;
const STRIPE: f32 = 3.0;
const TOP: f32 = STRIPE + 8.0;
const BOTTOM: f32 = 12.0;
const RADIUS: f32 = 10.0;
const GAP: f32 = 18.0;
const SPACE: f32 = 7.0;
/// The panels' size from larp's menu (`LARP_PANEL_SCALE`): 100 % unless set
/// there; this engine has no such setting, so its default.
const PANEL_SCALE: f32 = 1.0;
/// The shade's strength from larp's menu (`LARP_PANEL_OPACITY`): its default.
const PANEL_OPACITY: f32 = 0.5;

fn least(place: Place) -> f32 {
    match place {
        Place::Corner => 292.0,
        Place::Right => 330.0,
        Place::Alert => 400.0,
    }
}

fn row_height(band: &Band) -> f32 {
    match band {
        Band::Title => 30.0,
        Band::Head => 56.0,
        Band::Bars(_) => 46.0,
        Band::Rule => 13.0,
        Band::Plain => 23.0,
        Band::Meter { thick, .. } => f32::from(*thick) + 7.0,
        Band::Tiles(_) => 74.0,
    }
}

#[derive(Clone, Copy)]
struct Style {
    face: Face,
    size: f32,
    weight: i32,
}

const TITLE: Style = Style { face: Face::Names, size: 16.0, weight: 600 };
const NOTE: Style = Style { face: Face::Body, size: 12.5, weight: 400 };
const BIG: Style = Style { face: Face::Names, size: 46.0, weight: 600 };
const HEAD_SMALL: Style = Style { face: Face::Names, size: 18.0, weight: 600 };
const HEAD_RIGHT: Style = Style { face: Face::Names, size: 24.0, weight: 600 };
const LABEL: Style = Style { face: Face::Body, size: 14.0, weight: 400 };
const HEADING: Style = Style { face: Face::Names, size: 17.0, weight: 600 };
const VALUE: Style = Style { face: Face::Names, size: 16.5, weight: 600 };
const TILE_LABEL: Style = Style { face: Face::Body, size: 11.0, weight: 600 };
const TILE_VALUE: Style = Style { face: Face::Names, size: 27.0, weight: 600 };
const TILE_NOTE: Style = Style { face: Face::Body, size: 12.0, weight: 400 };

struct Placed {
    x: f32,
    edge: bool,
    style: Style,
    colour: [u8; 3],
    text: String,
    w: f32,
    h: f32,
}

/// The text as painted: no space at its ends, runs of spaces made two.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut spaces = 0;
    for c in text.trim().chars() {
        if c == ' ' {
            spaces += 1;
            if spaces <= 2 {
                out.push(c);
            }
        } else {
            spaces = 0;
            out.push(c);
        }
    }
    out
}

fn at_edge(panel: &Panel, band: &Band, i: usize, span: &Span) -> bool {
    let big = if *band == Band::Head && i == 0 { 2 } else { 1 };
    span.column > 0 && span.column + display_width(&span.text) as u16 * big == panel.columns
}

fn lay_out(panel: &Panel, row: &Row, k: f32) -> Vec<Placed> {
    let mut spans: Vec<(usize, &Span)> = row.spans.iter().enumerate().collect();
    spans.sort_by_key(|(_, s)| s.column);
    let mut placed = Vec::new();
    let mut x = PAD * k;
    for (i, span) in spans {
        let edge = at_edge(panel, &row.band, i, span);
        let style = match (&row.band, edge, i) {
            (Band::Head, false, 0) => BIG,
            (Band::Head, false, _) => HEAD_SMALL,
            (Band::Head, true, _) => HEAD_RIGHT,
            (Band::Title, false, 0) => TITLE,
            (Band::Title, _, _) => NOTE,
            (_, true, _) => VALUE,
            _ if span.tone == Tone::Heading && span.column == 0 => HEADING,
            _ => LABEL,
        };
        let text = tidy(&span.text);
        if text.is_empty() {
            continue;
        }
        let (w, h) = measure(style.face, style.size * k, style.weight, &text);
        let start = if edge {
            0.0
        } else {
            let by_column = PAD * k + f32::from(span.column) * LABEL.size * 0.5 * k;
            let at = if placed.is_empty() { by_column } else { x.max(by_column) };
            x = at + w + SPACE * k;
            at
        };
        placed.push(Placed { x: start, edge, style, colour: tone(span.tone), text, w, h });
    }
    placed
}

fn needs(panel: &Panel, row: &Row, k: f32) -> f32 {
    if let Band::Tiles(tiles) = &row.band {
        let widest = tiles.iter().map(|t| tile_width(t, k)).fold(0.0f32, f32::max);
        let n = tiles.len().max(1) as f32;
        return 2.0 * PAD * k + n * widest + (n - 1.0) * 8.0 * k;
    }
    let placed = lay_out(panel, row, k);
    let left = placed.iter().filter(|p| !p.edge).map(|p| p.x + p.w).fold(PAD * k, f32::max);
    let right = placed.iter().filter(|p| p.edge).map(|p| p.w).fold(0.0f32, f32::max);
    if right > 0.0 { left + GAP * k + right + PAD * k } else { left + PAD * k }
}

fn tile_width(tile: &Tile, k: f32) -> f32 {
    let label = measure(TILE_LABEL.face, TILE_LABEL.size * k, TILE_LABEL.weight, &tile.label.to_uppercase()).0;
    let value = measure(TILE_VALUE.face, TILE_VALUE.size * k, TILE_VALUE.weight, &tile.value).0;
    let note = measure(TILE_NOTE.face, TILE_NOTE.size * k, TILE_NOTE.weight, &tile.note).0;
    label.max(value).max(note) + 22.0 * k
}

/// `panel` painted for an output `height` high at `place`: its size and
/// premultiplied RGBA bytes; none if it has no rows or nothing was drawn.
fn paint(panel: &Panel, place: Place, height: u32) -> Option<(u32, u32, Vec<u8>)> {
    if panel.rows.is_empty() || !gdi_works() {
        return None;
    }
    let k = (height as f32 / REF_H).max(0.75) * SMALLER * PANEL_SCALE;
    let width = panel.rows.iter().map(|r| needs(panel, r, k)).fold(least(place) * k, f32::max);
    let tall = (TOP + BOTTOM) * k + panel.rows.iter().map(|r| row_height(&r.band) * k).sum::<f32>();
    let (w, h) = (width.ceil() as u32, tall.ceil() as u32);
    let mut c = Canvas::new(w, h);
    c.k = k;
    let (left, right) = (PAD * k, w as f32 - PAD * k);
    let mut y = TOP * k;
    for row in &panel.rows {
        let rh = row_height(&row.band) * k;
        let mid = y + rh / 2.0;
        match &row.band {
            Band::Bars(bars) => graph(&mut c, bars, (left, y + 4.0 * k, right, y + rh - 3.0 * k), k),
            Band::Rule => fill(&mut c, (left, mid - 0.5 * k.max(1.0), right, mid + 0.5 * k.max(1.0)), WHITE, 0.12),
            Band::Meter { parts, mark, thick } => {
                let bar = (y + 2.0 * k, y + 2.0 * k + f32::from(*thick).max(1.0) * k);
                meter(&mut c, parts, *mark, (left, bar.0, right, bar.1), (y, y + rh), k);
            }
            Band::Tiles(tiles) => draw_tiles(&mut c, tiles, (left, y + 4.0 * k, right, y + rh - 4.0 * k), k),
            Band::Plain | Band::Title | Band::Head => {
                let placed = lay_out(panel, row, k);
                let base = (row.band == Band::Head).then(|| {
                    let big = placed.first().map_or(rh * 0.6, |p| p.h);
                    y + (rh - big) / 2.0 + big * 0.80
                });
                for p in &placed {
                    let top = match base {
                        Some(base) => base - p.h * 0.80,
                        None => mid - p.h * 0.55,
                    };
                    let x = if p.edge { right - p.w } else { p.x };
                    c.write(p.style.face, x, top, p.style.size * k, p.style.weight, p.colour, 1.0, &p.text);
                }
            }
        }
        y += rh;
    }
    card_under(&mut c.px, w, h, k);
    Some((w, h, c.px))
}

const WHITE: [u8; 3] = [246, 242, 250];
const ROSE: [u8; 3] = [255, 112, 166];
const ORANGE: [u8; 3] = [255, 154, 82];
const LINE: [u8; 3] = [132, 96, 156];

fn fill(c: &mut Canvas, (x0, y0, x1, y1): (f32, f32, f32, f32), rgb: [u8; 3], alpha: f32) {
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    for y in y0.floor() as i32..y1.ceil() as i32 {
        let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
        for x in x0.floor() as i32..x1.ceil() as i32 {
            let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
            c.put(x, y, rgb, alpha * cx * cy);
        }
    }
}

fn outside((x, y): (f32, f32), (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32) -> f32 {
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (hx, hy) = ((x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r);
    let (qx, qy) = ((x - cx).abs() - hx, (y - cy).abs() - hy);
    (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - r
}

fn round_fill(c: &mut Canvas, b: (f32, f32, f32, f32), r: f32, rgb: [u8; 3], alpha: f32) {
    let r = r.min((b.2 - b.0) / 2.0).min((b.3 - b.1) / 2.0).max(0.0);
    for y in b.1.floor() as i32..b.3.ceil() as i32 {
        for x in b.0.floor() as i32..b.2.ceil() as i32 {
            let cover = (0.5 - outside((x as f32 + 0.5, y as f32 + 0.5), b, r)).clamp(0.0, 1.0);
            if cover > 0.0 {
                c.put(x, y, rgb, alpha * cover);
            }
        }
    }
}

fn graph(c: &mut Canvas, bars: &[(u8, Tone)], (x0, y0, x1, y1): (f32, f32, f32, f32), k: f32) {
    fill(c, (x0, y1 - k.max(1.0), x1, y1), WHITE, 0.14);
    if bars.is_empty() {
        return;
    }
    let slot = ((x1 - x0) / bars.len() as f32).max(1.5);
    let shown = (((x1 - x0) / slot) as usize).min(bars.len());
    let bar = (slot * 0.62).max(1.0);
    let tall = y1 - y0 - k.max(1.0);
    for (n, &(height, tone_of)) in bars[bars.len() - shown..].iter().enumerate() {
        let x = x1 - (shown - n) as f32 * slot + (slot - bar) / 2.0;
        let top = y1 - k.max(1.0) - (f32::from(height) / 255.0 * tall).max(if height > 0 { 1.0 } else { 0.0 });
        fill(c, (x, top, x + bar, y1 - k.max(1.0)), tone(tone_of), 0.95);
    }
}

fn meter(
    c: &mut Canvas,
    parts: &[(u16, [u8; 3])],
    mark: Option<u16>,
    (x0, y0, x1, y1): (f32, f32, f32, f32),
    rows: (f32, f32),
    k: f32,
) {
    let r = (y1 - y0) / 2.0;
    round_fill(c, (x0, y0, x1, y1), r, WHITE, 0.10);
    let along = |share: f32| x0 + share / f32::from(u16::MAX) * (x1 - x0);
    let mut at = 0.0f32;
    for &(len, rgb) in parts {
        let next = (at + f32::from(len)).min(f32::from(u16::MAX));
        fill(c, (along(at), y0, along(next), y1), rgb, 1.0);
        at = next;
    }
    if let Some(mark) = mark {
        let x = along(f32::from(mark)).min(x1 - k.max(1.0));
        fill(c, (x, rows.0 + k, x + 1.5 * k.max(1.0), rows.1 - k), WHITE, 0.9);
    }
}

fn draw_tiles(c: &mut Canvas, tiles: &[Tile], (x0, y0, x1, y1): (f32, f32, f32, f32), k: f32) {
    let n = tiles.len().max(1) as f32;
    let gap = 8.0 * k;
    let each = (x1 - x0 - (n - 1.0) * gap) / n;
    for (i, tile) in tiles.iter().enumerate() {
        let left = x0 + i as f32 * (each + gap);
        round_fill(c, (left, y0, left + each, y1), 7.0 * k, WHITE, 0.07);
        let inner = left + 11.0 * k;
        let label = tile.label.to_uppercase();
        let (_, lh) = measure(TILE_LABEL.face, TILE_LABEL.size * k, TILE_LABEL.weight, &label);
        let dim = tone(Tone::Dim);
        c.write(TILE_LABEL.face, inner, y0 + 11.0 * k - lh * 0.55, TILE_LABEL.size * k, TILE_LABEL.weight, dim, 1.0, &label);
        let (_, vh) = measure(TILE_VALUE.face, TILE_VALUE.size * k, TILE_VALUE.weight, &tile.value);
        let colour = tone(tile.tone);
        c.write(TILE_VALUE.face, inner, y0 + 34.0 * k - vh * 0.55, TILE_VALUE.size * k, TILE_VALUE.weight, colour, 1.0, &tile.value);
        if !tile.note.is_empty() {
            let (_, nh) = measure(TILE_NOTE.face, TILE_NOTE.size * k, TILE_NOTE.weight, &tile.note);
            c.write(TILE_NOTE.face, inner, y1 - 12.0 * k - nh * 0.55, TILE_NOTE.size * k, TILE_NOTE.weight, dim, 1.0, &tile.note);
        }
    }
}

/// Larp's card colours with its default background (black): Mudskipper's
/// dark plum.
const CARD: [[f32; 3]; 4] = [[40.0, 22.0, 58.0], [68.0, 32.0, 78.0], [20.0, 11.0, 32.0], [36.0, 17.0, 48.0]];

/// Larp+'s `mud::card_under`: the card under a premultiplied picture.
fn card_under(px: &mut [u8], w: u32, h: u32, k: f32) {
    let corners = CARD;
    let solid = (0.3 + 0.7 * PANEL_OPACITY).clamp(0.0, 1.0);
    let b = (0.0, 0.0, w as f32, h as f32);
    let r = (RADIUS * k).max(2.0).min(h as f32 / 2.0);
    let stripe = (STRIPE * k).max(2.0);
    let span = |v: u32| (v.max(2) - 1) as f32;
    for y in 0..h {
        let fy = y as f32 / span(h);
        for x in 0..w {
            let d = outside((x as f32 + 0.5, y as f32 + 0.5), b, r);
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let fx = x as f32 / span(w);
            let (mut colour, mut alpha): ([f32; 3], f32) = if (y as f32) < stripe {
                (std::array::from_fn(|i| f32::from(ROSE[i]) + (f32::from(ORANGE[i]) - f32::from(ROSE[i])) * fx), 1.0)
            } else {
                let at: [f32; 3] = std::array::from_fn(|i| {
                    let top = corners[0][i] + (corners[1][i] - corners[0][i]) * fx;
                    let bottom = corners[2][i] + (corners[3][i] - corners[2][i]) * fx;
                    top + (bottom - top) * fy
                });
                (at, solid)
            };
            let line = (1.0 - (d + 0.75).abs() / 0.75).clamp(0.0, 1.0) * 0.55;
            if line > 0.0 && (y as f32) >= stripe {
                colour = std::array::from_fn(|i| {
                    (f32::from(LINE[i]) * line + colour[i] * alpha * (1.0 - line)) / (line + alpha * (1.0 - line)).max(1e-3)
                });
                alpha = line + alpha * (1.0 - line);
            }
            let a = alpha * cover;
            let i = ((y * w + x) * 4) as usize;
            let over = f32::from(px[i + 3]) / 255.0;
            let under = a * (1.0 - over);
            for n in 0..3 {
                px[i + n] = (f32::from(px[i + n]) + colour[n] * under).round().min(255.0) as u8;
            }
            px[i + 3] = ((over + under) * 255.0).round().min(255.0) as u8;
        }
    }
}

// ---------------------------------------------------------------------------
// The small panel (Larp+'s `painted/small.rs` and `painted/paint.rs`).
// Mudskipper's own since 2026-12-12 on both engines (the user: "can we quickly
// revise the small f3 menu so it doesnt look like a rip off of larp"): the
// frame rate large, then each figure in a segment of its own between fine
// dividers, "60 fps | 120 shown | 16.7 ms | low 56", where it was LarpCity's
// one line, "60 FPS FG 120 16.7 ms 1% 56".
// ---------------------------------------------------------------------------

/// The figures the small panel is painted from (larp's `Snapshot`).
#[derive(Clone, PartialEq)]
struct Snapshot {
    fps: f64,
    frame_ms: f64,
    low1_fps: f64,
    /// Frames shown for each of the title's (0: off).
    generation: u32,
    screen_fps: f64,
    counted: bool,
}

const O_WHITE: [u8; 3] = [255, 255, 255];
const O_LABEL: [u8; 3] = [213, 162, 212];
const O_CYAN: [u8; 3] = [253, 116, 175];

fn snapshot(f: &Frames, s: &Stats) -> Snapshot {
    // (The rate over the half second between paints, as larp's.)
    let (n, sum) = last(&f.times, SMALL_EVERY.as_secs_f32() * 1000.0);
    let fps = if n > 0 { f64::from(n) * 1000.0 / f64::from(sum) } else { 0.0 };
    let lows = frame_lows(f.minute.iter().copied());
    let each = generation_each(s);
    Snapshot {
        fps,
        frame_ms: if fps > 0.0 { 1000.0 / fps } else { 0.0 },
        low1_fps: lows.map_or(0.0, |[ms, _, _]| 1000.0 / f64::from(ms)),
        generation: each,
        screen_fps: if each > 1 { shown_fps(s).unwrap_or(fps * f64::from(each)) } else { fps },
        counted: lows.is_some(),
    }
}

/// The small panel's sizes: the frame rate, the other figures and the words
/// (reference units), as Larp+'s (`painted/small.rs`).
const SMALL_BIG: f32 = 21.0;
const SMALL_FIGURE: f32 = 14.0;
const SMALL_WORD: f32 = 12.0;
/// The card's height, the line the texts stand on (from its top, under its
/// stripe), the room at its ends, between a figure and its word, and each
/// side of a divider.
const SMALL_HIGH: f32 = 36.0;
const SMALL_BASE: f32 = 26.0;
const SMALL_PAD: f32 = 14.0;
const SMALL_GAP: f32 = 4.0;
const SMALL_SPLIT: f32 = 11.0;

/// One text of a segment: what it says, its size, its weight and its colour.
type Piece = (String, f32, i32, [u8; 3]);

/// The small panel's segments for `s`, each its texts in order: the frame
/// rate, the rate shown with frame generation, the frame time and the 1 % low
/// ("--" until frames count). (Larp's `panel_small_detail`, shown unless its
/// menu hides it: always here.)
fn small_segments(s: &Snapshot) -> Vec<Vec<Piece>> {
    let word = |w: &str| (w.to_owned(), SMALL_WORD, 400, O_LABEL);
    let mut all = vec![vec![(format!("{:.0}", s.fps), SMALL_BIG, 600, O_WHITE), word("fps")]];
    if s.generation > 1 {
        all.push(vec![(format!("{:.0}", s.screen_fps), SMALL_FIGURE, 600, O_CYAN), word("shown")]);
    }
    all.push(vec![(format!("{:.1}", s.frame_ms), SMALL_FIGURE, 600, O_WHITE), word("ms")]);
    let low = if s.counted { format!("{:.0}", s.low1_fps) } else { "--".into() };
    all.push(vec![word("low"), (low, SMALL_FIGURE, 600, O_WHITE)]);
    all
}

/// Where a text's cell starts so that it stands on [`SMALL_BASE`]: figures of
/// 18 units or less are drawn larger ([`FIGURES`]).
fn small_top(size: f32, weight: i32) -> f32 {
    let drawn = if weight >= 600 && size <= 18.0 { size * FIGURES } else { size };
    SMALL_BASE - drawn * 0.98
}

/// Larp+'s `painted::small::paint`, on its card (`painted::paint_loop`).
fn paint_small(s: &Snapshot, height: u32) -> Option<(u32, u32, Vec<u8>)> {
    if !gdi_works() {
        return None;
    }
    let k = (height as f32 / 941.0).max(0.5) * PANEL_SCALE;
    let h = (SMALL_HIGH * k).ceil() as u32;
    let mut c = Canvas::new((1400.0 * k).ceil() as u32, h);
    c.k = k;
    let mut x = SMALL_PAD;
    for (n, segment) in small_segments(s).iter().enumerate() {
        if n > 0 {
            // A fine divider down the card's middle.
            x += SMALL_SPLIT;
            let (x0, wide) = ((x * k).round() as i32, k.round().max(1.0) as i32);
            for y in (SMALL_HIGH * 0.34 * k).round() as i32..(SMALL_HIGH * 0.80 * k).round() as i32 {
                for dx in 0..wide {
                    c.put(x0 + dx, y, [255, 255, 255], 0.22);
                }
            }
            x += SMALL_SPLIT + 1.0;
        }
        for (i, (text, size, weight, colour)) in segment.iter().enumerate() {
            if i > 0 {
                x += SMALL_GAP;
            }
            x += c.text(x * k, small_top(*size, *weight) * k, size * k, *weight, *colour, 1.0, text) / k;
        }
    }
    let w = (((x + SMALL_PAD) * k).ceil() as u32).min(c.w);
    let mut out = vec![0u8; (w * h * 4) as usize];
    for row in 0..h {
        let from = (row * c.w * 4) as usize;
        let to = (row * w * 4) as usize;
        out[to..to + (w * 4) as usize].copy_from_slice(&c.px[from..from + (w * 4) as usize]);
    }
    card_under(&mut out, w, h, k);
    Some((w, h, out))
}

// ---------------------------------------------------------------------------
// The canvas and Windows' fonts (Larp+'s `painted/canvas.rs`).
// ---------------------------------------------------------------------------

/// How much larger the figures (Bahnschrift) are drawn than the size asked.
const FIGURES: f32 = 1.18;

/// A premultiplied RGBA picture.
struct Canvas {
    w: u32,
    h: u32,
    px: Vec<u8>,
    face: Face,
    k: f32,
}

/// A text's face: Verdana, Bahnschrift SemiBold Condensed, or Segoe UI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Face {
    #[default]
    Plain,
    Names,
    Body,
}

impl Face {
    fn name(self) -> &'static str {
        match self {
            Face::Plain => "Verdana",
            Face::Names => "Bahnschrift SemiBold Condensed",
            Face::Body => "Segoe UI",
        }
    }
}

impl Canvas {
    fn new(w: u32, h: u32) -> Canvas {
        Canvas { w, h, px: vec![0; (w * h * 4) as usize], face: Face::Body, k: 1.0 }
    }

    fn put(&mut self, x: i32, y: i32, [r, g, b]: [u8; 3], alpha: f32) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 || alpha <= 0.0 {
            return;
        }
        let a = alpha.min(1.0);
        let i = ((y as u32 * self.w + x as u32) * 4) as usize;
        let keep = 1.0 - a;
        let p = &mut self.px[i..i + 4];
        p[0] = (f32::from(r) * a + f32::from(p[0]) * keep).round() as u8;
        p[1] = (f32::from(g) * a + f32::from(p[1]) * keep).round() as u8;
        p[2] = (f32::from(b) * a + f32::from(p[2]) * keep).round() as u8;
        p[3] = (255.0 * a + f32::from(p[3]) * keep).round() as u8;
    }

    /// The small panel's text (larp's `Canvas::text`, left aligned): with a
    /// dark halo; returns its width.
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, x: f32, y: f32, size: f32, weight: i32, color: [u8; 3], alpha: f32, text: &str) -> f32 {
        let size = if weight >= 600 && size <= 18.0 * self.k { size * FIGURES } else { size };
        let face = if weight >= 600 { Face::Names } else { self.face };
        let Some(found) = drawn(face, size, weight, text) else {
            return 0.0;
        };
        let (w, h, mask) = (found.0, found.1, &found.2);
        let x0 = x.round() as i32;
        let lower = if narrow_here(face) { size * 0.08 } else { 0.0 };
        let y0 = (y + lower).round() as i32;
        let off = (size / 14.0).round().max(1.0) as i32;
        for (dx, dy, c, a) in [
            (off, off, [0u8, 0, 0], 0.80 * alpha),
            (off, 0, [0u8, 0, 0], 0.55 * alpha),
            (0, off, [0u8, 0, 0], 0.55 * alpha),
            (-off, 0, [0u8, 0, 0], 0.30 * alpha),
            (0, -off, [0u8, 0, 0], 0.30 * alpha),
            (0, 0, color, alpha),
        ] {
            for yy in 0..h {
                for xx in 0..w {
                    let m = mask[(yy * w + xx) as usize];
                    if m > 0 {
                        self.put(x0 + xx as i32 + dx, y0 + yy as i32 + dy, c, a * f32::from(m) / 255.0);
                    }
                }
            }
        }
        w as f32
    }

    /// The card panels' text (larp's `Canvas::write`): over a soft shadow;
    /// returns its width.
    #[allow(clippy::too_many_arguments)]
    fn write(&mut self, face: Face, x: f32, y: f32, size: f32, weight: i32, color: [u8; 3], alpha: f32, text: &str) -> f32 {
        let Some(found) = drawn(face, size, weight, text) else {
            return 0.0;
        };
        let (w, h, mask) = (found.0, found.1, &found.2);
        let lower = if narrow_here(face) { size * 0.08 } else { 0.0 };
        let (x0, y0) = (x.round() as i32, (y + lower).round() as i32);
        let off = (size / 16.0).round().max(1.0) as i32;
        for (dx, dy, c, a) in [(off, off, [0u8, 0, 0], 0.45 * alpha), (0, 0, color, alpha)] {
            for yy in 0..h {
                for xx in 0..w {
                    let m = mask[(yy * w + xx) as usize];
                    if m > 0 {
                        self.put(x0 + xx as i32 + dx, y0 + yy as i32 + dy, c, a * f32::from(m) / 255.0);
                    }
                }
            }
        }
        w.saturating_sub(4) as f32
    }
}

/// `text` drawn in `face` at `size` and `weight` on this thread (kept).
fn drawn(face: Face, size: f32, weight: i32, text: &str) -> Option<std::rc::Rc<(u32, u32, Vec<u8>)>> {
    GDI.with(|g| {
        let mut g = g.borrow_mut();
        let g = g.get_or_insert_with(Gdi::new);
        g.choose(face);
        g.cached(size, weight, text)
    })
}

/// Whether this thread's GDI can draw at all (a memory DC and its picture).
fn gdi_works() -> bool {
    GDI.with(|g| {
        let mut g = g.borrow_mut();
        let g = g.get_or_insert_with(Gdi::new);
        !g.dc.is_null() && !g.bits.is_null()
    })
}

/// How wide and how high `text` is drawn in `face` at `size` and `weight`.
fn measure(face: Face, size: f32, weight: i32, text: &str) -> (f32, f32) {
    drawn(face, size, weight, text).map_or((0.0, size * 1.3), |d| (d.0.saturating_sub(4) as f32, d.1 as f32))
}

fn narrow_here(face: Face) -> bool {
    face == Face::Names && GDI.with(|g| g.borrow().as_ref().is_some_and(|g| g.found.get(&face) == Some(&true)))
}

fn is_digit(unit: u16) -> bool {
    (u16::from(b'0')..=u16::from(b'9')).contains(&unit)
}

fn tabular(weight: i32, wide: &[u16]) -> bool {
    weight == 600 && wide.iter().any(|&u| is_digit(u)) && !wide.iter().any(|u| (0xD800..0xE000).contains(u))
}

thread_local! {
    static GDI: RefCell<Option<Gdi>> = const { RefCell::new(None) };
}

/// A memory device context with a 32-bit picture to draw text into, and the
/// fonts made so far.
struct Gdi {
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    bits: *mut u8,
    bitmap: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    bw: u32,
    bh: u32,
    fonts: Vec<((Face, u32, i32), windows_sys::Win32::Graphics::Gdi::HFONT)>,
    face: Face,
    found: std::collections::HashMap<Face, bool>,
    cache: std::collections::HashMap<(Face, u32, i32, String), std::rc::Rc<(u32, u32, Vec<u8>)>>,
}

impl Drop for Gdi {
    fn drop(&mut self) {
        use windows_sys::Win32::Graphics::Gdi::{DeleteDC, DeleteObject};
        // SAFETY: our DC first, then the bitmap and the fonts we made; none
        // is used after.
        unsafe {
            DeleteDC(self.dc);
            DeleteObject(self.bitmap);
            for &(_, font) in &self.fonts {
                DeleteObject(font);
            }
        }
    }
}

impl Gdi {
    fn new() -> Gdi {
        use windows_sys::Win32::Graphics::Gdi::*;
        let (bw, bh) = (4096u32, 512u32);
        // SAFETY: a memory DC and a DIB section of our own, selected into it.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = bw as i32;
            bi.bmiHeader.biHeight = -(bh as i32);
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB;
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            SelectObject(dc, bmp);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0x00FF_FFFF);
            Gdi {
                dc,
                bits: bits.cast(),
                bitmap: bmp,
                bw,
                bh,
                fonts: Vec::new(),
                face: Face::Plain,
                found: std::collections::HashMap::new(),
                cache: std::collections::HashMap::new(),
            }
        }
    }

    fn choose(&mut self, face: Face) {
        use windows_sys::Win32::Graphics::Gdi::GetTextFaceW;
        if face != Face::Plain && !self.found.contains_key(&face) {
            self.face = face;
            self.font(20.0, 400);
            let mut name = [0u16; 64];
            // SAFETY: our DC, with the font just selected; the buffer and its length.
            let n = unsafe { GetTextFaceW(self.dc, name.len() as i32, name.as_mut_ptr()) };
            let got = String::from_utf16_lossy(&name[..(n.max(0) as usize).min(name.len())]);
            self.found.insert(face, got.trim_end_matches('\0') == face.name());
        }
        let here = self.found.get(&face) == Some(&true);
        self.face = if here { face } else { Face::Plain };
    }

    fn font(&mut self, size: f32, weight: i32) {
        use windows_sys::Win32::Graphics::Gdi::*;
        let key = (self.face, size.round() as u32, weight);
        let font = match self.fonts.iter().find(|f| f.0 == key) {
            Some(f) => f.1,
            None => {
                let face: Vec<u16> = self.face.name().encode_utf16().chain([0]).collect();
                // SAFETY: a plain font creation; kept for the run.
                let f = unsafe {
                    CreateFontW(
                        -(key.1 as i32),
                        0,
                        0,
                        0,
                        weight,
                        0,
                        0,
                        0,
                        u32::from(DEFAULT_CHARSET),
                        u32::from(OUT_TT_PRECIS),
                        u32::from(CLIP_DEFAULT_PRECIS),
                        u32::from(ANTIALIASED_QUALITY),
                        u32::from(VARIABLE_PITCH | FF_SWISS),
                        face.as_ptr(),
                    )
                };
                self.fonts.push((key, f));
                f
            }
        };
        // SAFETY: our DC and a font of ours.
        unsafe { SelectObject(self.dc, font) };
    }

    fn times(&self, size: f32) -> u32 {
        (self.bh / (size.round().max(1.0) as u32 * 2)).clamp(1, 4)
    }

    fn places(&self, wide: &[u16]) -> (Vec<i32>, u32) {
        use windows_sys::Win32::Graphics::Gdi::GetTextExtentPoint32W;
        let width = |unit: u16| {
            let mut sz = windows_sys::Win32::Foundation::SIZE::default();
            // SAFETY: our DC; one character.
            unsafe { GetTextExtentPoint32W(self.dc, &unit, 1, &mut sz) };
            sz.cx.max(0)
        };
        let cell = (u16::from(b'0')..=u16::from(b'9')).map(width).max().unwrap_or(0);
        let mut x = 0;
        let places = wide
            .iter()
            .map(|&unit| {
                let own = width(unit);
                let room = if is_digit(unit) { cell } else { own };
                let at = x + (room - own) / 2;
                x += room;
                at
            })
            .collect();
        (places, x.max(0) as u32)
    }

    fn cached(&mut self, size: f32, weight: i32, text: &str) -> Option<std::rc::Rc<(u32, u32, Vec<u8>)>> {
        let key = (self.face, (size * 4.0).round() as u32, weight, text.to_owned());
        if let Some(found) = self.cache.get(&key) {
            return Some(found.clone());
        }
        if self.cache.len() > 2000 {
            self.cache.clear();
        }
        let made = std::rc::Rc::new(self.draw(size, weight, text)?);
        self.cache.insert(key, made.clone());
        Some(made)
    }

    fn draw(&mut self, size: f32, weight: i32, text: &str) -> Option<(u32, u32, Vec<u8>)> {
        use windows_sys::Win32::Graphics::Gdi::*;
        if self.dc.is_null() || self.bits.is_null() || text.is_empty() {
            return None;
        }
        let times = self.times(size);
        self.font(size.round() * times as f32, weight);
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut sz = windows_sys::Win32::Foundation::SIZE::default();
        // SAFETY: our DC, its DIB's memory (bw x bh x 4 bytes), the string and its length.
        unsafe {
            GetTextExtentPoint32W(self.dc, wide.as_ptr(), wide.len() as i32, &mut sz);
            let places = (match self.face {
                Face::Plain => tabular(weight, &wide),
                Face::Body | Face::Names => tabular(600, &wide),
            })
            .then(|| self.places(&wide));
            if let Some((_, total)) = &places {
                sz.cx = *total as i32;
            }
            let (w, h) = (
                ((sz.cx.max(1) as u32).div_ceil(times) + 4).min(self.bw / times),
                ((sz.cy.max(1) as u32).div_ceil(times) + 2).min(self.bh / times),
            );
            let (lw, lh) = (w * times, h * times);
            for row in 0..lh {
                std::ptr::write_bytes(self.bits.add((row * self.bw * 4) as usize), 0, (lw * 4) as usize);
            }
            if let Some((places, _)) = &places {
                for (unit, &at) in wide.iter().zip(places) {
                    TextOutW(self.dc, at, 0, unit, 1);
                }
            } else {
                TextOutW(self.dc, 0, 0, wide.as_ptr(), wide.len() as i32);
            }
            GdiFlush();
            let mut sum = vec![0u32; (w * h) as usize];
            for row in 0..lh {
                for col in 0..lw {
                    let p = self.bits.add(((row * self.bw + col) * 4) as usize);
                    let cover = (*p).max(*p.add(1)).max(*p.add(2));
                    sum[((row / times) * w + col / times) as usize] += u32::from(cover);
                }
            }
            let whole = (times * times * 255) as f32;
            let mask = sum.iter().map(|&v| ((v as f32 / whole).powf(0.8) * 255.0).round() as u8).collect();
            Some((w, h, mask))
        }
    }
}

// ---------------------------------------------------------------------------
// Showing them (Larp+'s `overlay.rs` places, through the egui overlay).
// ---------------------------------------------------------------------------

/// What a picture was painted from: it is painted again only when that
/// changes.
#[derive(Clone, PartialEq)]
enum Made {
    Panel(Panel),
    Small(Snapshot),
}

/// A place's picture, kept as an egui texture.
struct Picture {
    kind: Kind,
    made: Made,
    output: (u32, u32),
    size: (u32, u32),
    texture: egui::TextureHandle,
    /// When it was made ([`Kind::every`]).
    at: Instant,
}

/// The pictures shown, kept by the overlay's panel (`crate::host::panel`).
#[derive(Default)]
pub(crate) struct Shown {
    corner: Option<Picture>,
    right: Option<Picture>,
    alert: Option<Picture>,
}

/// Which places could not be painted (the egui panels of `super::ui` draw
/// those as before).
#[derive(Default, Clone, Copy)]
pub(crate) struct Fell {
    pub(crate) corner: bool,
    pub(crate) right: bool,
}

/// Larp+'s margin from the output's edges for its painted panels.
fn inset(height: u32) -> u32 {
    (14 * height).div_ceil(941)
}

/// Paints (if changed) and shows the corner's and the top right's panels
/// over an output `output` large at `ppp` pixels a point; with `menu` (F1 or
/// F11 open) they wait, as on Larp+.
pub(crate) fn show(ctx: &egui::Context, shown: &mut Shown, stats: &Stats, output: (u32, u32), ppp: f32, menu: bool) -> Fell {
    let mut fell = Fell::default();
    if !super::enabled() || output.0 == 0 || output.1 == 0 {
        return fell;
    }
    // The corner's panel: which, and made anew as often as Larp+ makes it
    // (the full panel and the counter four times a second, the small one
    // twice); in between the picture painted stays.
    let kind = if menu {
        None
    } else if super::hud_shown() {
        Some(Kind::Full)
    } else if super::HUD.load(Relaxed) == super::HUD_SMALL {
        Some(Kind::Small)
    } else if super::counter_shown() {
        Some(Kind::Counter)
    } else {
        None
    };
    let corner = kind.map(|kind| match &shown.corner {
        Some(p) if p.kind == kind && p.output == output && p.at.elapsed() < kind.every() => (kind, p.made.clone()),
        _ => {
            let f = FRAMES.lock().unwrap_or_else(|e| e.into_inner());
            let made = match kind {
                Kind::Full => Made::Panel(perf_panel(&f, stats).fit(COLUMNS)),
                Kind::Small => Made::Small(snapshot(&f, stats)),
                _ => Made::Panel(counter_panel(&f, stats).fit(COLUMNS)),
            };
            (kind, made)
        }
    });
    fell.corner = !place(ctx, &mut shown.corner, corner, Place::Corner, output, ppp);
    // The top right's: made anew once a second, as Larp+'s specs and its
    // recording's line are, or at once when F5 or F2 changes what it holds.
    let right = if menu {
        None
    } else {
        let specs = super::specs_shown();
        let recording = !super::record::corner_lines().is_empty();
        let kind = Kind::Right { specs, recording };
        match &shown.right {
            Some(p) if p.kind == kind && p.output == output && p.at.elapsed() < kind.every() => Some((kind, p.made.clone())),
            _ => right_panel(stats, specs).map(|panel| (kind, Made::Panel(panel))),
        }
    };
    fell.right = !place(ctx, &mut shown.right, right, Place::Right, output, ppp);
    // F1's performance alert (2026-12-18, `super::alerts`): one line at the
    // top centre, waiting while a menu shows, as on the NVIDIA engine.
    let alert = if menu { None } else { super::alerts::current(stats).map(|(key, always)| (Kind::Alert, Made::Panel(alert_panel(t(key), always)))) };
    place(ctx, &mut shown.alert, alert, Place::Alert, output, ppp);
    fell
}

/// The alert's card: its one line, amber as a warning (auto) or as a
/// heading where it always shows.
fn alert_panel(text: &str, always: bool) -> Panel {
    let tone = if always { Tone::Heading } else { Tone::Fixed };
    Panel { columns: 36, rows: vec![Row { band: Band::Plain, spans: vec![span(0, text, tone)] }] }.fit(36)
}

/// Which panel a picture is, and how often Larp+ makes it anew.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// F3/F9's full panel (larp's medium).
    Full,
    /// F3/F9's small panel.
    Small,
    /// The FPS counter.
    Counter,
    /// The top right's: the specs, the recording's lines, or both.
    Right { specs: bool, recording: bool },
    /// F1's performance alert.
    Alert,
}

impl Kind {
    fn every(self) -> Duration {
        match self {
            // (larp's `perf::sampler::REFRESH`.)
            Kind::Full | Kind::Counter => Duration::from_millis(250),
            Kind::Small => SMALL_EVERY,
            // (larp's `record::specs_tick` and its recording's refresh.)
            Kind::Right { .. } | Kind::Alert => Duration::from_secs(1),
        }
    }
}

/// Shows `made` at `place` (painting it if it changed); false if it could
/// not be painted.
fn place(
    ctx: &egui::Context,
    kept: &mut Option<Picture>,
    made: Option<(Kind, Made)>,
    place: Place,
    output: (u32, u32),
    ppp: f32,
) -> bool {
    let Some((kind, made)) = made else {
        *kept = None;
        return true;
    };
    let fresh = kept.as_ref().is_none_or(|p| p.kind != kind || p.made != made || p.output != output);
    if fresh {
        let painted = match &made {
            Made::Panel(panel) => paint(panel, place, output.1),
            Made::Small(s) => paint_small(s, output.1),
        };
        let Some((w, h, px)) = painted else {
            *kept = None;
            return false;
        };
        let image = egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], &px);
        let name = match place {
            Place::Corner => "mudskipper larp corner",
            Place::Right => "mudskipper larp right",
            Place::Alert => "mudskipper alert",
        };
        match kept.as_mut() {
            Some(p) => {
                p.texture.set(image, egui::TextureOptions::NEAREST);
                (p.kind, p.made, p.output, p.size, p.at) = (kind, made, output, (w, h), Instant::now());
            }
            None => {
                let texture = ctx.load_texture(name, image, egui::TextureOptions::NEAREST);
                *kept = Some(Picture { kind, made, output, size: (w, h), texture, at: Instant::now() });
            }
        }
    }
    let Some(p) = kept.as_ref() else { return true };
    let (w, h) = p.size;
    let (width, height) = output;
    // (Not drawn where it does not fit, as on Larp+.)
    if w > width || h > height {
        return true;
    }
    let inset = inset(height);
    let (x, y) = match place {
        Place::Corner => (inset.min(width - w), inset.min(height - h)),
        Place::Right => (width - w - inset.min(width - w), inset.min(height - h)),
        Place::Alert => ((width - w) / 2, inset.min(height - h)),
    };
    let rect = egui::Rect::from_min_size(
        egui::pos2(x as f32 / ppp, y as f32 / ppp),
        egui::vec2(w as f32 / ppp, h as f32 / ppp),
    );
    let layer = egui::LayerId::new(egui::Order::Background, egui::Id::new(("mudskipper larp panel", place as u8)));
    ctx.layer_painter(layer).image(
        p.texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats() -> Stats {
        Stats {
            gpu_name: "AMD Radeon RX 7900 XTX".to_owned(),
            cpu_name: "AMD Ryzen 7 9800X3D 8-Core Processor".to_owned(),
            vram_local: Some((7 << 30, 20 << 30)),
            vram_dedicated: Some(24 << 30),
            ram_used: 12 << 30,
            ram_total: 32 << 30,
            commit: 9 << 30,
            card_busy: 97.0,
            card_ms: 7.0,
            size: (2560, 1440),
            ..Stats::default()
        }
    }

    fn frames(n: usize) -> Frames {
        let mut f = Frames { size: super::super::HUD_FULL, times: VecDeque::new(), minute: VecDeque::new(), minute_ms: 0.0, noted_ms: 0.0 };
        for i in 0..n {
            let ms = if i % 37 == 0 { 24.0 } else { 7.0 };
            f.times.push_back(ms);
            f.minute.push_back(ms);
            f.minute_ms += ms;
        }
        while f.times.len() > GRAPH {
            f.times.pop_front();
        }
        f
    }

    /// The full panel has Larp+ for AMD's rows in its order, none of
    /// NVIDIA's, and is painted with something in it at every size.
    #[test]
    fn the_full_panel_is_larps() {
        let p = perf_panel(&frames(400), &stats()).fit(COLUMNS);
        let labels: Vec<&str> = p.rows.iter().filter(|r| r.band == Band::Plain).map(|r| r.spans[0].text.as_str()).collect();
        // (2026-12-13: the RAM and the RAM without the card's memory where
        // larp's commit was.)
        assert_eq!(labels[1..5], ["GPU", "RAM", t("perf.ram_less_card"), "VRAM"]);
        assert_eq!(p.rows[0].band, Band::Title);
        assert_eq!(p.rows[1].band, Band::Head);
        assert!(matches!(p.rows[2].band, Band::Bars(_)));
        assert!(matches!(p.rows[3].band, Band::Tiles(_)));
        assert!(!format!("{p:?}").contains("DLSS") && !format!("{p:?}").contains("Reflex"));
        for height in [720, 1080, 1440, 2160] {
            let (w, h, px) = paint(&p, Place::Corner, height).expect("painted");
            assert_eq!(px.len(), (w * h * 4) as usize);
            assert!(px.chunks_exact(4).any(|c| c[3] == 255), "the stripe is solid");
        }
    }

    /// The specs have Larp+ for AMD's rows and its engine line as this
    /// engine's.
    #[test]
    fn the_specs_are_larps() {
        let rows = specs_rows(&stats());
        let labels: Vec<&str> = rows.iter().skip(1).map(|r| r.spans[0].text.as_str()).collect();
        assert_eq!(labels[..2], ["GPU", "VRAM"]);
        assert!(labels.ends_with(&["Output", "Upscaler", "Frame generation", "Engine"]));
        let p = Panel { columns: SPECS_COLUMNS, rows };
        let (w, _, _) = paint(&p, Place::Right, 1080).expect("painted");
        assert!(w as f32 >= 330.0 * SMALLER * 0.99);
    }

    /// The specs' RAM in use is the game's (its working set, else its
    /// private bytes) of the PC's, not the whole PC's use (2026-12-15).
    #[test]
    fn the_specs_show_the_games_ram_not_the_pcs() {
        let value = |s: &Stats| {
            let rows = specs_rows(s);
            let row = rows.iter().find(|r| r.spans[0].text == "Game RAM").expect("a Game RAM row");
            row.spans[1].text.trim().to_owned()
        };
        // The PC uses 12 GiB; the game 5 GiB of its working set.
        assert_eq!(value(&Stats { ram_working: 5 << 30, ..stats() }), "5.0 / 32.0 GB");
        // No working set read: its private bytes (9 GiB).
        assert_eq!(value(&stats()), "9.0 / 32.0 GB");
        assert!(specs_rows(&stats()).iter().all(|r| r.spans[0].text != "RAM in use"));
    }

    /// The small panel is one line on the card.
    #[test]
    fn the_small_panel_is_painted() {
        let s = snapshot(&frames(400), &stats());
        assert!(s.counted && s.fps > 0.0);
        let (w, h, px) = paint_small(&s, 1080).expect("painted");
        assert!(w > 0 && h > 0 && px.len() == (w * h * 4) as usize);
    }

    /// Mudskipper's words on the small panel, as Larp+'s (2026-12-12: no
    /// "FPS", "FG" or "1%", LarpCity's).
    #[test]
    fn the_small_panel_speaks_mudskippers_words_not_larps() {
        let s = Snapshot { fps: 60.0, frame_ms: 16.7, low1_fps: 56.0, generation: 2, screen_fps: 120.0, counted: true };
        let words = |s: &Snapshot| small_segments(s).iter().map(|g| g.iter().map(|p| p.0.clone()).collect::<Vec<_>>()).collect::<Vec<_>>();
        assert_eq!(words(&s), [vec!["60", "fps"], vec!["120", "shown"], vec!["16.7", "ms"], vec!["low", "56"]]);
        assert_eq!(words(&Snapshot { generation: 0, counted: false, ..s.clone() }), [vec!["60", "fps"], vec!["16.7", "ms"], vec!["low", "--"]]);
        assert!(small_segments(&s).iter().flatten().filter(|p| p.1 == SMALL_BIG).count() == 1);
        assert!(small_top(SMALL_BIG, 600) >= 0.0);
    }

    #[test]
    fn lows_need_a_hundred_frames() {
        assert!(frame_lows([7.0f32; 99].into_iter()).is_none());
        let lows = frame_lows((0..200).map(|i| if i == 0 { 90.0 } else { 10.0 })).unwrap();
        assert_eq!(lows, [50.0, 90.0, 90.0]);
    }

    #[test]
    fn a_value_at_the_edge_moves_out_with_a_long_label() {
        let p = Panel { columns: COLUMNS, rows: vec![line("a label much longer than the panel", "12.3 GB", Tone::Value)] }.fit(COLUMNS);
        assert!(p.columns > COLUMNS);
        assert!(at_edge(&p, &p.rows[0].band, 1, &p.rows[0].spans[1]));
    }
}
