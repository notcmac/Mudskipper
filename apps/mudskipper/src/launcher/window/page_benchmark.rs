//! The Benchmark page (2026-12-22): how to measure, the settings to try beside
//! the ones in use, the results so far, and up to four of them compared. What
//! it offers is vodka v0.9.0's benchmark page's (skuza-oss/vodka,
//! GPL-3.0-or-later), a web page; the page and its look are ours, and the work
//! is `super::super::benchmark`'s.
//!
//! A result is what the game drew. The rate shown with frame generation
//! stands under it, in a part of its own, and is never called speed.
//!
//! `draw` runs while the window's state is locked: it must not call the
//! window's own functions; `click` may.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{DT_WORDBREAK, *};
use windows_sys::Win32::Graphics::GdiPlus::*;

use super::super::benchmark::{self, COMPARED, Entry, FIELDS, How, Now, Plan, REPEATS, SECONDS, Status, Step, VARIANTS, Variant, tool, tune};
use super::super::choices::{Choices, Maker};
use super::ask;
use super::canvas::Canvas;
use super::kit::{self, BUTTON_H, Button, CHOICE_H, DIM, Hit, INK, Icon, LINE, NIGHT, Rect, Row, SUBTEXT, SWITCH_H, SWITCH_W, Tables, Tone, Ui, with_alpha};

// The page's clickable places (under `setup::BASE`).
const START: u32 = 1;
const STOP: u32 = 2;
const HOW: u32 = 3;
const TRACK: u32 = 5;
const TOOL: u32 = 7;
const TOOL_FOLDER: u32 = 8;
const REPEAT: u32 = 10;
const LENGTH: u32 = 13;
const WARM: u32 = 16;
const UNCAPPED: u32 = 17;
const ADD: u32 = 18;
const COMPARE: u32 = 19;
const BACK: u32 = 20;
const COPY: u32 = 21;
const SAVE: u32 = 22;
const TUNE: u32 = 23;
const UNTUNE: u32 = 24;
/// A variant's: this and its place times [`PER_VARIANT`]; 0 opens it, 1
/// removes it, then two for each of [`FIELDS`] (back, on).
const VARIANT: u32 = 100;
const PER_VARIANT: u32 = 20;
/// A result's: this and its place times [`PER_RESULT`].
const RESULT: u32 = 200;
const PER_RESULT: u32 = 4;
/// The track the shaders are tuned over (`tool::TRACKS`): the city, where the card has most to do.
const TUNED_OVER: usize = 4;
/// The most results listed.
const LISTED: usize = 100;

const PAD: i32 = 20;
const GAP: i32 = 14;
const HEAD: i32 = 46;
/// The width of a stepper.
const STEPPER_W: i32 = 250;

/// The results' colours in a comparison, by their place in it: four hues that
/// stay apart for every eye on a dark ground, each bar with its name beside it.
const COLOURS: [u32; COMPARED] = [0x338ced, 0xe76624, 0x00a888, 0xd28e05];

/// What the page is set to; for as long as the launcher runs.
struct Page {
    /// The scene flight, which needs nobody at the PC: chosen until the player
    /// says otherwise since 2026-12-23 (the owner took it "so it would just
    /// do it for me").
    flight: bool,
    track: usize,
    /// The place in [`REPEATS`] and the warm-up, of the timed test and of the
    /// flight: a flight takes minutes, so it is one run and no warm-up.
    repeats: [usize; 2],
    seconds: usize,
    warm: [bool; 2],
    uncapped: bool,
    variants: Vec<Variant>,
    open: Option<usize>,
    /// The results to compare, in the order they were picked.
    picked: Vec<String>,
    detail: Option<String>,
    comparing: bool,
}

thread_local! {
    static PAGE: RefCell<Page> = const {
        RefCell::new(Page {
            flight: true, track: 0, repeats: [1, 0], seconds: 1, warm: [true, false], uncapped: true, variants: Vec::new(), open: None,
            picked: Vec::new(), detail: None, comparing: false,
        })
    };
}

impl Page {
    fn plan(&self) -> Plan {
        Plan {
            how: if self.flight { How::Track(self.track) } else { How::Here },
            repeats: REPEATS[self.repeats[usize::from(self.flight)]],
            seconds: SECONDS[self.seconds],
            warm: self.warm[usize::from(self.flight)],
            uncapped: self.uncapped,
            variants: self.variants.clone(),
        }
    }

    /// The picked results that are still there, in their order.
    fn compared(&self, all: &[Entry]) -> Vec<Entry> {
        self.picked.iter().filter_map(|id| all.iter().find(|e| e.id == *id && e.whole()).cloned()).collect()
    }
}

/// Why no series can start now (`flight`: with the scene tool).
fn blocked(c: &Choices, flight: bool) -> Option<&'static str> {
    if c.exe.trim().is_empty() {
        Some(t("launcher.bench.no_game"))
    } else if super::BUSY.load(Ordering::Acquire) || super::super::update::installing() {
        Some(t("launcher.bench.busy"))
    } else if flight && !tool::view().installed {
        Some(t("launcher.bench.needs_tool"))
    } else {
        None
    }
}

// ---- rows ------------------------------------------------------------------

enum Control {
    None,
    /// Its options, the one chosen, and the first one's number.
    Pick(Vec<String>, usize, u32),
    /// Its value and the back arrow's number (the other arrow's is the next).
    Step(String, u32),
    Switch(bool, u32),
    /// Its label, picture, whether it is on, and its number.
    Button(String, Icon, bool, u32),
    /// A result's folder and, at the next number, its deletion.
    Files(u32),
}

/// A result's two buttons.
fn files() -> [Button<'static>; 2] {
    [Button::secondary(t("launcher.runtimes.open_folder")).icon(Icon::Folder), Button::secondary(t("launcher.hub.delete")).icon(Icon::Delete)]
}

impl Control {
    fn width(&self, ui: &Ui) -> i32 {
        match self {
            Control::None => 0,
            Control::Pick(options, ..) => ui.segmented_w(&options.iter().map(String::as_str).collect::<Vec<_>>()),
            Control::Step(..) => STEPPER_W,
            Control::Switch(..) => SWITCH_W,
            Control::Button(label, icon, ..) => ui.button_w(&Button::secondary(label).icon(*icon)),
            Control::Files(_) => files().iter().map(|b| ui.button_w(b)).sum::<i32>() + 8,
        }
    }

    fn draw(&self, ui: &mut Ui, right: Rect, on: bool) {
        let w = self.width(ui);
        let place = |h: i32| [right[0] + right[2] - w, right[1] + (right[3] - h) / 2, w, h];
        match self {
            Control::None => {}
            Control::Pick(options, chosen, id) => {
                let options: Vec<&str> = options.iter().map(String::as_str).collect();
                ui.segmented(place(CHOICE_H), &options, *chosen, on, |n| Hit::Page(id + n as u32));
            }
            Control::Step(value, id) => ui.stepper(place(CHOICE_H), value, on, *id, id + 1),
            Control::Switch(set, id) => ui.switch(place(SWITCH_H), *set, on, *id),
            Control::Files(id) => {
                let [folder, delete] = files();
                let [x, y, w, h] = place(BUTTON_H);
                let first = ui.button_w(&folder);
                ui.button([x, y, first, h], &folder, *id);
                ui.button([x + first + 8, y, w - first - 8, h], &delete.enabled(on), id + 1);
            }
            Control::Button(label, icon, active, id) => ui.button(place(BUTTON_H), &Button::secondary(label).icon(*icon).active(*active).enabled(on), *id),
        }
    }
}

struct Line {
    name: String,
    text: String,
    tag: Option<(String, Tone)>,
    control: Control,
    /// The number a press on its name gives, and whether it is open.
    press: Option<(u32, bool)>,
    on: bool,
    inset: i32,
}

impl Line {
    fn new(name: impl Into<String>, text: impl Into<String>, control: Control, on: bool) -> Line {
        Line { name: name.into(), text: text.into(), tag: None, control, press: None, on, inset: 0 }
    }

    fn row(&self, right: i32, last: bool) -> Row<'_> {
        let mut row = Row::new(&self.name).text(&self.text).right(right);
        if let Some((word, tone)) = &self.tag {
            row = row.tag(word, *tone);
        }
        if let Some((_, open)) = self.press {
            row = row.chevron(open);
        }
        if last { row.last() } else { row }
    }
}

/// A card with a title and rows; its height.
fn card(ui: &mut Ui, [x, y, w]: [i32; 3], title: &str, all: &[Line]) -> i32 {
    let inner = w - 2 * PAD;
    let rights: Vec<i32> = all.iter().map(|l| l.control.width(ui)).collect();
    let h = HEAD + all.iter().zip(&rights).map(|(l, &r)| ui.row_h(inner - l.inset, &l.row(r, false))).sum::<i32>() + 6;
    if ui.visible(y, h) {
        ui.card([x, y, w, h]);
        ui.c.text(title, [x + PAD, y + 13, inner, 26], 16, 600, INK, LINE);
    }
    let mut at = y + HEAD;
    for (n, (line, &right)) in all.iter().zip(&rights).enumerate() {
        let placed = ui.row(x + PAD + line.inset, at, inner - line.inset, &line.row(right, n + 1 == all.len()));
        line.control.draw(ui, placed.right, line.on);
        if let Some((id, _)) = line.press {
            ui.hit(placed.left, id);
        }
        at += placed.h;
    }
    h
}

fn number(v: f64) -> String {
    format!("{v:.1}")
}

/// A result's figures in a line, what the game drew first.
fn figures_said(f: &benchmark::Figures) -> String {
    let mut said = format!("{} FPS", number(f.fps));
    if f.low > 0.0 {
        said.push_str(&format!("  \u{b7}  {} {}", t("launcher.bench.low"), number(f.low)));
    }
    said.push_str(&format!("  \u{b7}  p95 {:.2} ms  \u{b7}  p99 {:.2} ms", f.p95, f.p99));
    if f.shown > f.fps * 1.02 {
        said.push_str(&format!("  \u{b7}  {} {}", t("launcher.bench.shown"), number(f.shown)));
    }
    said
}

// ---- the page ----------------------------------------------------------------

pub(super) fn draw(ui: &mut Ui, area: Rect, c: &Choices) {
    let all = benchmark::history();
    PAGE.with_borrow(|p| {
        if p.comparing {
            let compared = p.compared(&all);
            if !compared.is_empty() {
                return comparison(ui, area, &compared);
            }
        }
        page(ui, area, c, p, &all);
    });
}

fn page(ui: &mut Ui, area: Rect, c: &Choices, p: &Page, all: &[Entry]) {
    let now = benchmark::running();
    let why = if now.is_some() { None } else { blocked(c, p.flight) };
    // (Without its tool, the flight's button is the tool's: what stands
    // between the player and the flight is one press, and it says what.)
    let tool = tool::view();
    let fetch = now.is_none() && p.flight && !tool.installed && !c.exe.trim().is_empty();
    let get = tf("launcher.bench.tool_get", &[&tool::SIZE_MB]);
    let (button, id) = if now.is_some() {
        (Button::secondary(t("launcher.pop.stop.go")).icon(Icon::Cancel).enabled(!benchmark::stopping()), STOP)
    } else if fetch {
        (Button::primary(&get).icon(Icon::Down).enabled(tool.downloading.is_none()), TOOL)
    } else {
        (Button::primary(t("launcher.bench.start")).icon(Icon::Play).enabled(why.is_none()), START)
    };
    let left = ui.button_right(area[0] + area[2] - kit::PAGE_PAD, area[1] + 22, &button, id);
    let side = area[0] + area[2] - left;
    let [x, y, _, h] = ui.page_header([area[0], area[1], area[2] - side, area[3]], t("launcher.nav.benchmark"), t("launcher.bench.sub"));
    let w = area[2] - 2 * kit::PAGE_PAD;
    let top = ui.scroll_begin("bench", [x, y, w, h - 12]);
    let w = w - 12;
    let mut at = top;
    if let Some(now) = now {
        at += running_card(ui, [x, at, w], &now) + GAP;
    } else if let Some(said) = benchmark::said() {
        at += ui.notice([x, at, w], Tone::Bad, t("launcher.bench.not_through"), &said) + GAP;
    } else if let Some(why) = why {
        at += ui.notice([x, at, w], Tone::Warn, "", why) + GAP;
    }
    let on = now.is_none();
    at += card(ui, [x, at, w], t("launcher.bench.options"), &options(p, on)) + GAP;
    at += card(ui, [x, at, w], t("launcher.bench.configs"), &configurations(c, p, on)) + GAP;
    if p.flight && c.maker == Maker::NvidiaRtx {
        at += card(ui, [x, at, w], t("launcher.tune.title"), &tuning(on && why.is_none())) + GAP;
    }
    let latest = latest(all);
    if !latest.is_empty() {
        at += latest_card(ui, [x, at, w], &latest) + GAP;
    }
    at += results(ui, [x, at, w], p, all, on) + GAP;
    ui.scroll_end(at - top);
}

fn running_card(ui: &mut Ui, at: [i32; 3], now: &Now) -> i32 {
    let title = match now.step {
        Step::Tuning(_) => t("launcher.tune.title").to_owned(),
        _ => format!("{}  ({}/{})", benchmark::variant_name(now.variant), now.variant + 1, now.of),
    };
    let text = if benchmark::stopping() {
        t("launcher.bench.stopping").to_owned()
    } else {
        match now.step {
            Step::Starting => t("launcher.bench.step.starting").to_owned(),
            Step::Ready => t("launcher.bench.step.ready").to_owned(),
            Step::Shaders => t("launcher.bench.step.shaders").to_owned(),
            Step::Run(0) => t("launcher.bench.step.warm").to_owned(),
            Step::Run(n) => tf("launcher.bench.step.run", &[&n, &now.repeats]),
            Step::Flying(0) => t("launcher.bench.step.warm").to_owned(),
            Step::Flying(n) => tf("launcher.bench.step.run", &[&n, &now.repeats]),
            Step::Closing => t("launcher.bench.step.closing").to_owned(),
            Step::Tuning(n) => tf("launcher.tune.flight", &[&n, &tune::FLIGHTS]),
        }
    };
    ui.notice(at, Tone::Busy, &title, &text)
}

fn options(p: &Page, on: bool) -> Vec<Line> {
    let words = |keys: &[&'static str]| keys.iter().map(|k| t(k).to_owned()).collect::<Vec<_>>();
    let how = Control::Pick(words(&["launcher.bench.here", "launcher.bench.flight"]), usize::from(p.flight), HOW);
    let mut all = vec![Line::new(t("launcher.bench.how"), t(if p.flight { "launcher.bench.flight_text" } else { "launcher.bench.here_text" }), how, on)];
    if p.flight {
        all.push(tool_line());
        let long = tf("launcher.bench.flight_time", &[&tool::minutes(p.track)]);
        all.push(Line::new(t("launcher.bench.track"), long, Control::Step(tool::track_name(tool::TRACKS[p.track]), TRACK), on));
    }
    let repeats = REPEATS.iter().map(u32::to_string).collect();
    all.push(Line::new(t("launcher.bench.repeats"), t("launcher.bench.repeats_text"), Control::Pick(repeats, p.repeats[usize::from(p.flight)], REPEAT), on));
    if !p.flight {
        let seconds = SECONDS.iter().map(|s| format!("{s} s")).collect();
        all.push(Line::new(t("launcher.bench.length"), "", Control::Pick(seconds, p.seconds, LENGTH), on));
    }
    all.push(Line::new(t("launcher.bench.warm"), t("launcher.bench.warm_text"), Control::Switch(p.warm[usize::from(p.flight)], WARM), on));
    all.push(Line::new(t("launcher.bench.uncapped"), t("launcher.bench.uncapped_text"), Control::Switch(p.uncapped, UNCAPPED), on));
    all
}

/// The scene tool: what it is, how large, from where; its button downloads
/// it, and nothing else ever does.
fn tool_line() -> Line {
    let view = tool::view();
    let name = format!("VIrage {}", tool::VERSION);
    let about = tf("launcher.bench.tool_text", &[&tool::SIZE_MB, &"github.com/VIrage-bench/VIrage"]);
    if view.installed {
        let mut line = Line::new(name, about, Control::Button(t("launcher.runtimes.open_folder").to_owned(), Icon::Folder, false, TOOL_FOLDER), true);
        line.tag = Some((t("launcher.bench.tool_there").to_owned(), Tone::Good));
        return line;
    }
    if let Some((done, total)) = view.downloading {
        let mb = |bytes: u64| format!("{:.1}", bytes as f64 / 1e6);
        let said = tf("launcher.bench.downloading", &[&mb(done), &total.map_or_else(|| tool::SIZE_MB.to_owned(), mb)]);
        let mut line = Line::new(name, about, Control::None, true);
        line.tag = Some((said, Tone::Busy));
        return line;
    }
    let text = view.failed.map_or(about.clone(), |why| format!("{about}\n{}", tf("launcher.bench.tool_failed", &[&why])));
    Line::new(name, text, Control::Button(tf("launcher.bench.tool_get", &[&tool::SIZE_MB]), Icon::Down, false, TOOL), true)
}

/// The shaders tuned for this PC's own card ([`tune`], 2026-12-24): what it does, what it gained
/// here, and its button.
fn tuning(on: bool) -> Vec<Line> {
    let go = Control::Button(t("launcher.tune.go").to_owned(), Icon::Stopwatch, false, TUNE);
    let mut about = tf("launcher.tune.text", &[&tune::minutes(TUNED_OVER)]);
    if NO_GAIN.load(Ordering::Acquire) {
        about.push_str(&format!("\n{}", t("launcher.tune.no_gain")));
    }
    let mut all = vec![Line::new(t("launcher.tune.name"), about, go, on)];
    if let Some((from, to)) = tune::gained() {
        all[0].tag = Some((t("launcher.tune.done").to_owned(), Tone::Good));
        let undo = Control::Button(t("launcher.tune.undo").to_owned(), Icon::Delete, false, UNTUNE);
        all.push(Line::new(t("launcher.tune.in_use"), tf("launcher.tune.gain", &[&number(from), &number(to)]), undo, on));
    }
    all
}

/// About how long it takes (min): said in Settings too, by "Tune my PC".
pub(super) fn tuning_minutes() -> u32 {
    tune::minutes(TUNED_OVER)
}

/// Asks, and tunes. (Settings' "Tune my PC" on an RTX card is this too, 2026-12-24.)
pub(super) fn begin_tuning(window: HWND, c: &Choices) {
    if let Some(why) = blocked(c, true) {
        return ask::toast(window, Tone::Warn, why);
    }
    let popup = ask::Popup::question(t("launcher.tune.title")).text(tf("launcher.tune.ask", &[&tune::minutes(TUNED_OVER)])).yes(t("launcher.tune.go")).cancel(t("launcher.pop.cancel"));
    if !ask::yes(window, popup) {
        return;
    }
    let Some(c) = super::checked(window, c.clone()) else { return };
    if benchmark::start_tuning(window, c, TUNED_OVER, tuned) {
        kit::scroll_to("bench", 0);
    }
}

/// The last one found nothing better: said on its row until the launcher closes. (Nobody is at the
/// PC when it ends, so no toast.)
static NO_GAIN: AtomicBool = AtomicBool::new(false);

fn tuned(_: usize, outcome: tune::Outcome) {
    NO_GAIN.store(!matches!(outcome, tune::Outcome::Better { .. }), Ordering::Release);
}

/// A set of settings in a line.
fn settings_said(c: &Choices, variant: &Variant) -> String {
    benchmark::settings(c, variant)
        .into_iter()
        .enumerate()
        // (Texture detail is the engine's own row: said where a variant sets it.)
        .filter(|(field, _)| *field != 4 || variant[4] > 0)
        .map(|(_, (_, value))| value)
        .collect::<Vec<_>>()
        .join("  \u{b7}  ")
}

fn configurations(c: &Choices, p: &Page, on: bool) -> Vec<Line> {
    let room = p.variants.len() < VARIANTS;
    let add = Control::Button(t("launcher.bench.add").to_owned(), Icon::Add, false, ADD);
    let mut all = vec![
        // (A row's name is one line: what is to be said goes in its text.)
        Line::new(t("launcher.bench.current"), format!("{}\n{}", settings_said(c, &Variant::default()), t("launcher.bench.configs_text")), add, on && room),
    ];
    for (n, variant) in p.variants.iter().enumerate() {
        let id = VARIANT + n as u32 * PER_VARIANT;
        let open = p.open == Some(n);
        let remove = Control::Button(t("launcher.parts.remove").to_owned(), Icon::Delete, false, id + 1);
        let mut line = Line::new(benchmark::variant_name(n + 1), settings_said(c, variant), remove, on);
        line.press = Some((id, open));
        all.push(line);
        if !open {
            continue;
        }
        for (field, name) in FIELDS.iter().enumerate() {
            let value = match usize::from(variant[field]).checked_sub(1).and_then(|at| benchmark::choices(field).get(at).map(|(shown, _)| *shown)) {
                Some(shown) => shown.to_owned(),
                None => t("launcher.bench.as_set").to_owned(),
            };
            let mut line = Line::new(t(name), "", Control::Step(value, id + 2 + 2 * field as u32), on);
            line.inset = 24;
            all.push(line);
        }
    }
    all
}

/// The last series' whole results, the settings as they were first.
fn latest(all: &[Entry]) -> Vec<Entry> {
    let Some(series) = all.first().map(|e| e.series.clone()) else { return Vec::new() };
    let mut latest: Vec<Entry> = all.iter().filter(|e| e.series == series && e.whole()).cloned().collect();
    latest.sort_by_key(|e| e.variant);
    latest
}

fn latest_card(ui: &mut Ui, [x, y, w]: [i32; 3], all: &[Entry]) -> i32 {
    let h = HEAD + chart_h(ui, all, w - 2 * PAD) + 12;
    if ui.visible(y, h) {
        ui.card([x, y, w, h]);
        ui.c.text(t("launcher.bench.latest"), [x + PAD, y + 13, w - 2 * PAD, 26], 16, 600, INK, LINE);
        chart(ui, [x + PAD, y + HEAD, w - 2 * PAD], all);
    }
    h
}

fn results(ui: &mut Ui, [x, y, w]: [i32; 3], p: &Page, all: &[Entry], idle: bool) -> i32 {
    if all.is_empty() {
        let h = 210;
        ui.empty([x, y, w, h], Icon::Stopwatch, t("launcher.bench.none"), t("launcher.bench.none_text"));
        return h;
    }
    let compared = p.compared(all);
    let compare = Control::Button(t("launcher.bench.compare").to_owned(), Icon::Open, false, COMPARE);
    let mut lines = vec![Line::new(t("launcher.bench.report"), t("launcher.bench.history_text"), compare, !compared.is_empty())];
    for (n, e) in all.iter().take(LISTED).enumerate() {
        let id = RESULT + n as u32 * PER_RESULT;
        let open = p.detail.as_deref() == Some(e.id.as_str());
        let mut text = e.how_text();
        if let Some(mean) = e.mean() {
            text.push_str(&format!("  \u{b7}  {}", figures_said(&mean)));
        }
        if open {
            text = detail(e, text);
        } else if e.status == Status::Disturbed && !e.note.is_empty() {
            text.push_str(&format!("\n{}", e.note));
        }
        let picked = p.picked.contains(&e.id);
        let fits = e.whole() && (picked || (compared.len() < COMPARED && compared.first().is_none_or(|first| first.like(e))));
        let control = if e.whole() {
            Control::Button(t(if picked { "launcher.bench.picked" } else { "launcher.bench.pick" }).to_owned(), if picked { Icon::Check } else { Icon::Add }, picked, id)
        } else {
            Control::None
        };
        let mut line = Line::new(format!("{}  \u{b7}  {}", e.when, e.name()), text, control, fits);
        line.press = Some((id + 1, open));
        if e.status != Status::Complete {
            line.tag = Some((e.status.text().to_owned(), if e.status == Status::Failed { Tone::Bad } else { Tone::Warn }));
        }
        lines.push(line);
        if open {
            let mut files = Line::new(e.id.clone(), "", Control::Files(id + 2), idle);
            files.inset = 24;
            lines.push(files);
        }
    }
    card(ui, [x, y, w], t("launcher.bench.history"), &lines)
}

/// Everything kept of a result, under its line.
fn detail(e: &Entry, first: String) -> String {
    let mut all = vec![first];
    if !e.note.is_empty() {
        all.push(e.note.clone());
    }
    for f in &e.runs {
        let name = if f.run == 0 { t("launcher.bench.warm").to_owned() } else { tf("launcher.bench.run", &[&f.run]) };
        all.push(format!("{name}:  {}", figures_said(f)));
    }
    all.push(e.settings.iter().map(|(name, value)| format!("{}: {value}", benchmark::label(name))).collect::<Vec<_>>().join("  \u{b7}  "));
    let about: Vec<&str> = [e.picture.as_str(), e.card.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
    all.push(format!("{}  \u{b7}  Mudskipper {}", about.join("  \u{b7}  "), e.version));
    all.join("\n")
}

// ---- the chart -----------------------------------------------------------------

const BAR_ROW: i32 = 24;
const GROUP_H: i32 = 26;
const NAME_W: i32 = 190;

/// Each figure's name, its value for a result (0: not measured), and whether
/// it is the rate shown.
fn groups() -> [(String, fn(&benchmark::Figures) -> f64, bool); 5] {
    fn at(ms: f64) -> f64 {
        if ms > 0.0 { 1000.0 / ms } else { 0.0 }
    }
    [
        (format!("{} (FPS)", t("launcher.bench.drawn")), |f| f.fps, false),
        (format!("{} (FPS)", t("launcher.bench.low")), |f| f.low, false),
        (tf("launcher.bench.at", &[&"p95"]), |f| at(f.p95), false),
        (tf("launcher.bench.at", &[&"p99"]), |f| at(f.p99), false),
        (format!("{} (FPS)", t("launcher.bench.shown")), |f| if f.shown > f.fps * 1.02 { f.shown } else { 0.0 }, true),
    ]
}

/// The bars of a group: a result's place, and its value.
fn bars(all: &[Entry], of: fn(&benchmark::Figures) -> f64) -> Vec<(usize, f64)> {
    all.iter().enumerate().filter_map(|(n, e)| Some((n, of(&e.mean()?)))).filter(|(_, v)| *v > 0.0).collect()
}

fn chart_h(ui: &Ui, all: &[Entry], w: i32) -> i32 {
    groups()
        .iter()
        .map(|(_, of, shown)| match bars(all, *of).len() as i32 {
            0 => 0,
            n => GROUP_H + n * BAR_ROW + 8 + if *shown { ui.c.text_height(t("launcher.bench.shown_note"), w, 12, 400) + 6 } else { 0 },
        })
        .sum()
}

/// A result's name in a comparison: its settings', or when it was made where
/// two are named alike.
fn name_in(all: &[Entry], n: usize) -> String {
    let name = all[n].name();
    if all.iter().filter(|e| e.name() == name).count() > 1 { all[n].when.clone() } else { name }
}

/// The figures as bars, every one of them from the same nought and to the same
/// scale; the rate shown last, hollow, with what it is said under it.
fn chart(ui: &mut Ui, [x, mut y, w]: [i32; 3], all: &[Entry]) {
    let groups = groups();
    let most = groups.iter().flat_map(|(_, of, _)| bars(all, *of)).map(|(_, v)| v).fold(1.0, f64::max);
    let room = w - NAME_W - 70;
    for (name, of, shown) in &groups {
        let bars = bars(all, *of);
        if bars.is_empty() {
            continue;
        }
        if *shown {
            ui.hairline(x, y, w);
        }
        ui.c.text(name, [x, y + 4, w, 20], 12, 600, SUBTEXT, LINE);
        y += GROUP_H;
        for (n, value) in bars {
            ui.c.text(&name_in(all, n), [x, y, NAME_W - 12, BAR_ROW], 13, 500, INK, LINE);
            let long = ((value / most) * f64::from(room)).round().max(4.0) as i32;
            let bar = [x + NAME_W, y + 5, long, 14];
            let colour = COLOURS[n % COLOURS.len()];
            if *shown {
                ui.c.round_argb(bar, 4, with_alpha(colour, 0.16));
                ui.c.stroke_round_argb(bar, 4, 1.5, with_alpha(colour, 1.0));
            } else {
                ui.c.round_argb(bar, 4, with_alpha(colour, 1.0));
                ui.c.fill_rect_argb([bar[0], bar[1], 4, bar[3]], with_alpha(colour, 1.0));
            }
            ui.c.text(&number(value), [bar[0] + long + 8, y, 62, BAR_ROW], 13, 600, INK, LINE);
            y += BAR_ROW;
        }
        y += 8;
        if *shown {
            let h = ui.c.text_height(t("launcher.bench.shown_note"), w, 12, 400);
            ui.c.text(t("launcher.bench.shown_note"), [x, y - 2, w, h], 12, 400, DIM, DT_WORDBREAK);
            y += h + 6;
        }
    }
}

// ---- the comparison ---------------------------------------------------------------

fn comparison(ui: &mut Ui, area: Rect, all: &[Entry]) {
    let right = area[0] + area[2] - kit::PAGE_PAD;
    let y = area[1] + 22;
    let left = ui.button_right(right, y, &Button::primary(t("launcher.bench.save")).icon(Icon::Screen), SAVE);
    let left = ui.button_right(left - 8, y, &Button::secondary(t("launcher.console.copy")).icon(Icon::Copy), COPY);
    let left = ui.button_right(left - 8, y, &Button::quiet(t("launcher.setup.back")).icon(Icon::Left), BACK);
    let side = area[0] + area[2] - left;
    let [x, y, _, h] = ui.page_header([area[0], area[1], area[2] - side, area[3]], t("launcher.bench.report"), &all[0].how_text());
    let w = area[2] - 2 * kit::PAGE_PAD;
    let top = ui.scroll_begin("bench.report", [x, y, w, h - 12]);
    let made = report(ui, [x, top, w - 12], all);
    ui.scroll_end(made + GAP);
}

/// The results side by side and their figures as bars: on the page, and in
/// the picture that is saved. Its height.
fn report(ui: &mut Ui, [x, y, w]: [i32; 3], all: &[Entry]) -> i32 {
    let n = all.len().max(1) as i32;
    let each = (w - GAP * (n - 1)) / n;
    let inner = each - 36;
    let said: Vec<String> = all
        .iter()
        .map(|e| {
            let mut lines: Vec<String> = e.settings.iter().map(|(name, value)| format!("{}: {value}", benchmark::label(name))).collect();
            lines.extend([e.picture.clone(), e.card.clone()].into_iter().filter(|s| !s.is_empty()));
            lines.push(format!("Mudskipper {}  \u{b7}  {}", e.version, e.when));
            lines.join("\n")
        })
        .collect();
    let said_h = said.iter().map(|s| ui.c.text_height(s, inner, 12, 400)).max().unwrap_or(0);
    let h = 14 + 22 + 40 + 22 + 8 + said_h + 16;
    let base = all.first().and_then(Entry::mean).map_or(0.0, |m| m.fps);
    for (k, e) in all.iter().enumerate() {
        let left = x + k as i32 * (each + GAP);
        let mean = e.mean().unwrap_or_default();
        ui.card([left, y, each, h]);
        ui.c.fill_rect_argb([left + 1, y + 16, 4, h - 32], with_alpha(COLOURS[k % COLOURS.len()], 1.0));
        let tx = left + 18;
        ui.c.text(&name_in(all, k), [tx, y + 14, inner, 22], 14, 600, INK, LINE);
        ui.c.text(&format!("{} FPS", number(mean.fps)), [tx, y + 36, inner, 38], 26, 700, INK, LINE);
        let change = if k == 0 || base <= 0.0 { t("launcher.bench.drawn").to_owned() } else { format!("{:+.1} %", (mean.fps / base - 1.0) * 100.0) };
        ui.c.text(&change, [tx, y + 76, inner, 20], 13, 600, SUBTEXT, LINE);
        ui.c.text(&said[k], [tx, y + 106, inner, said_h], 12, 400, SUBTEXT, DT_WORDBREAK);
    }
    let chart_y = y + h + GAP;
    let ch = chart_h(ui, all, w - 2 * PAD) + 2 * 14;
    ui.card([x, chart_y, w, ch]);
    chart(ui, [x + PAD, chart_y + 14, w - 2 * PAD], all);
    h + GAP + ch
}

/// The comparison as a PNG in the results' folder; where it is.
fn save_picture(all: &[Entry]) -> anyhow::Result<PathBuf> {
    use anyhow::{Context, ensure};
    const W: i32 = 1180;
    const H: i32 = 1500;
    const PNG: windows_sys::core::GUID = windows_sys::core::GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
    const RGB32: i32 = 0x0002_2009;
    let dir = benchmark::folder()?.join("reports");
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    let stamp = super::super::local_stamp(std::time::SystemTime::now());
    let to = dir.join(format!("benchmark-{stamp}.png"));
    let name = super::wide(&to.to_string_lossy());
    let (pw, ph) = (super::px(W), super::px(H));
    let header = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: pw, biHeight: -ph, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..Default::default() };
    let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: a picture and its device context of ours, each used while it
    // lives and released here; GDI+ runs for the window's whole life, and the
    // GDI+ picture over the same bytes is gone before they are.
    let saved = unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if dib.is_null() || bits.is_null() {
            DeleteDC(dc);
            anyhow::bail!("no room for the picture");
        }
        let old = SelectObject(dc, dib);
        SetBkMode(dc, TRANSPARENT as i32);
        let mut graphics = std::ptr::null_mut();
        let mut saved = GdipCreateFromHDC(dc, &mut graphics);
        if saved == Ok {
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            let mut tables = Tables::default();
            let canvas = Canvas::new(graphics, dc);
            let mut ui = Ui::new(&canvas, &mut tables, 0);
            ui.c.fill_rect_argb([0, 0, W, H], with_alpha(NIGHT, 1.0));
            ui.c.text(&format!("Mudskipper  \u{b7}  {}", t("launcher.bench.report")), [36, 26, W - 72, 34], 24, 600, INK, LINE);
            ui.c.text(&all[0].how_text(), [36, 60, W - 72, 20], 13, 400, SUBTEXT, LINE);
            let made = 100 + report(&mut ui, [36, 100, W - 72], all) + 36;
            ui.finish();
            GdipDeleteGraphics(graphics);
            GdiFlush();
            let mut picture = std::ptr::null_mut();
            saved = GdipCreateBitmapFromScan0(pw, super::px(made).min(ph), pw * 4, RGB32, bits.cast(), &mut picture);
            if saved == Ok {
                saved = GdipSaveImageToFile(picture as *mut GpImage, name.as_ptr(), &PNG, std::ptr::null());
                GdipDisposeImage(picture as *mut GpImage);
            }
        }
        SelectObject(dc, old);
        DeleteObject(dib);
        DeleteDC(dc);
        saved
    };
    ensure!(saved == Ok, "{} could not be written (GDI+ {saved})", to.display());
    Result::Ok(to)
}

// ---- presses ------------------------------------------------------------------------

/// Esc or B: out of the comparison first. False where the page itself is left.
pub(super) fn back() -> bool {
    PAGE.with_borrow_mut(|p| std::mem::take(&mut p.comparing))
}

pub(super) fn click(window: HWND, id: u32, c: &Choices) {
    match id {
        START => return begin(window, c),
        STOP => return benchmark::stop(),
        TOOL => return tool::install(window),
        TOOL_FOLDER => {
            if let Some(dir) = tool::place() {
                super::open_folder(window, &dir);
            }
            return;
        }
        COPY | SAVE => return take(window, id == SAVE),
        TUNE => return begin_tuning(window, c),
        UNTUNE => {
            if let Err(why) = super::super::home().and_then(|home| tune::forget(&home.join("cmac"))) {
                ask::tell(window, ask::failed(t("launcher.tune.undo"), &why));
            }
            return benchmark::look(window);
        }
        _ => {}
    }
    if id >= RESULT {
        return pressed_result(window, ((id - RESULT) / PER_RESULT) as usize, (id - RESULT) % PER_RESULT);
    }
    PAGE.with_borrow_mut(|p| match id {
        _ if id == HOW || id == HOW + 1 => p.flight = id != HOW,
        TRACK => p.track = (p.track + tool::TRACKS.len() - 1) % tool::TRACKS.len(),
        _ if id == TRACK + 1 => p.track = (p.track + 1) % tool::TRACKS.len(),
        REPEAT..LENGTH => p.repeats[usize::from(p.flight)] = ((id - REPEAT) as usize).min(REPEATS.len() - 1),
        LENGTH..WARM => p.seconds = ((id - LENGTH) as usize).min(SECONDS.len() - 1),
        WARM => p.warm[usize::from(p.flight)] ^= true,
        UNCAPPED => p.uncapped = !p.uncapped,
        ADD if p.variants.len() < VARIANTS => {
            p.variants.push(Variant::default());
            p.open = Some(p.variants.len() - 1);
        }
        COMPARE => {
            p.comparing = true;
            kit::scroll_to("bench.report", 0);
        }
        BACK => p.comparing = false,
        VARIANT..RESULT => {
            let (n, what) = (((id - VARIANT) / PER_VARIANT) as usize, (id - VARIANT) % PER_VARIANT);
            if n >= p.variants.len() {
                return;
            }
            match what {
                0 => p.open = if p.open == Some(n) { None } else { Some(n) },
                1 => {
                    p.variants.remove(n);
                    p.open = p.open.filter(|&open| open != n).map(|open| open - usize::from(open > n));
                }
                _ => {
                    let field = ((what - 2) / 2) as usize;
                    if let Some(value) = p.variants[n].get_mut(field) {
                        let most = benchmark::choices(field).len() as u8;
                        *value = if what % 2 == 0 { value.checked_sub(1).unwrap_or(most) } else { (*value + 1) % (most + 1) };
                    }
                }
            }
        }
        _ => {}
    });
}

/// A press on the page's Start benchmark, and on the large button at the
/// window's foot while this page is open (2026-12-23: that one said PLAY and
/// started a plain game, where a player who had set a flight up pressed it).
pub(super) fn begin(window: HWND, c: &Choices) {
    let plan = PAGE.with_borrow(Page::plan);
    if let Some(why) = blocked(c, matches!(plan.how, How::Track(_))) {
        return ask::toast(window, Tone::Warn, why);
    }
    if !Path::new(&c.exe).is_file() {
        return ask::toast(window, Tone::Warn, t("launcher.bench.no_game"));
    }
    // (The questions Play asks of the choices, once for the whole series.)
    let Some(c) = super::checked(window, c.clone()) else { return };
    if benchmark::start(window, c, plan) {
        kit::scroll_to("bench", 0);
    }
}

fn take(window: HWND, picture: bool) {
    let all = PAGE.with_borrow(|p| p.compared(&benchmark::history()));
    if all.is_empty() {
        return;
    }
    if !picture {
        let put = kit::copy_text(window, &benchmark::as_text(&all));
        let (tone, said) = if put { (Tone::Good, "launcher.bench.copied") } else { (Tone::Warn, "launcher.console.copy_failed") };
        return ask::toast(window, tone, t(said));
    }
    match save_picture(&all) {
        Result::Ok(to) => {
            ask::toast(window, Tone::Good, &tf("launcher.bench.saved", &[&to.display()]));
            if let Some(dir) = to.parent() {
                super::open_folder(window, dir);
            }
        }
        Err(e) => ask::tell(window, ask::failed(t("launcher.bench.save"), &e)),
    }
}

fn pressed_result(window: HWND, n: usize, what: u32) {
    let all = benchmark::history();
    let Some(e) = all.get(n) else { return };
    match what {
        0 => PAGE.with_borrow_mut(|p| {
            if p.picked.contains(&e.id) {
                p.picked.retain(|id| *id != e.id);
                return;
            }
            // (What is not there any more, or was measured another way, goes.)
            let compared = p.compared(&all);
            p.picked = compared.iter().filter(|other| other.like(e)).map(|other| other.id.clone()).take(COMPARED - 1).collect();
            p.picked.push(e.id.clone());
        }),
        1 => PAGE.with_borrow_mut(|p| p.detail = if p.detail.as_deref() == Some(e.id.as_str()) { None } else { Some(e.id.clone()) }),
        2 => {
            if let Some(dir) = benchmark::place_of(&e.id) {
                super::open_folder(window, &dir);
            }
        }
        _ => {
            let popup = ask::Popup::danger(t("launcher.bench.delete"))
                .text(format!("{}  \u{b7}  {}", e.when, e.name()))
                .yes_danger(t("launcher.hub.delete"))
                .cancel(t("launcher.pop.cancel"));
            if ask::yes(window, popup) && let Err(why) = benchmark::delete(&e.id) {
                ask::tell(window, ask::failed(t("launcher.bench.delete"), &why));
            }
        }
    }
}
