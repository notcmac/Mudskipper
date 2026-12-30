//! The launcher's kit (2026-12-10, the launcher rework): what every page is
//! drawn with, so they look and move alike.
//!
//! - **Hit regions made while drawing.** A component draws itself and
//!   registers its rectangle with a [`Hit`]; the window answers hover, click
//!   and cursor from the regions of the last paint. A page's own regions
//!   carry a number of its choosing (`u32`), which its `click` gets back.
//! - **Animation values** by key ([`Ui::anim`]), eased towards a target over
//!   a time; the window's timer runs only while one is on its way.
//! - **A scroll view** ([`Ui::scroll_begin`], [`Ui::scroll_end`]): clipped,
//!   moved by the mouse wheel, with a thin thumb.
//! - **Components**: page header, card, row, buttons, chip, tag, badge,
//!   switch, stepper, segmented choice, status dot, icon, progress bar.
//!
//! A page in short (`page_checks.rs` and its two sisters are the pattern):
//!
//! ```ignore
//! pub(super) fn draw(ui: &mut Ui, area: Rect, c: &Choices) {
//!     let [x, y, w, h] = ui.page_header(area, "PC Checks", "3 to look at");
//!     ui.card([x, y, w, 72]);
//!     ui.button_right(x + w - 16, y + 18, &Button::primary("Fix all").icon(Icon::Check), FIX_ALL);
//!     let top = ui.scroll_begin("checks", [x, y + 84, w, h - 84]);
//!     let mut at = top;
//!     for (n, item) in items.iter().enumerate() {
//!         let row = ui.row(x, at, w, &Row::new(&item.name).text(&item.found).dot(Tone::Warn, false).right(140));
//!         ui.button(centred(row.right, 120, BUTTON_H), &Button::secondary("Fix"), FIX + n as u32);
//!         at += row.h;
//!     }
//!     ui.scroll_end(at - top);
//! }
//! pub(super) fn click(window: HWND, id: u32, c: &Choices) { /* FIX_ALL, FIX + n ... */ }
//! ```
//!
//! All places and sizes are layout units (the window is 1260 x 760 of them
//! since 2026-12-11, 1160 x 700 before), scaled to the screen's DPI when
//! drawn, or a little less where the screen's work area is smaller than the
//! window at its DPI. Text is never smaller than 12.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_NOCLIP, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK};

pub(super) use super::canvas::{Canvas, Face, LINE};

/// A place: left, top, width, height.
pub(super) type Rect = [i32; 4];

// The palette: the dusk-plum night, near-white text, a clear lavender-grey
// for what is said second, the rose-to-orange accent, and the three status
// colours. 0xRRGGBB (text takes these; shapes add an alpha in front).
pub(super) const NIGHT: u32 = 0x161022;
pub(super) const FIELD: u32 = 0x231736;
pub(super) const INK: u32 = 0xf6f2fa;
pub(super) const SUBTEXT: u32 = 0xcfc3de;
pub(super) const DIM: u32 = 0xab9ec0;
/// The quietest ink: marks and counts only, never a sentence.
pub(super) const FAINT: u32 = 0x8d80a3;
/// Text on the accent (PLAY, a primary button, the open page's name).
pub(super) const INK_DARK: u32 = 0x1a1022;
pub(super) const ROSE: u32 = 0xf68ab2;
pub(super) const ROSE_BRIGHT: u32 = 0xff72a8;
pub(super) const ROSE_HOT: u32 = 0xff8bbd;
pub(super) const ORANGE: u32 = 0xff9e5c;
pub(super) const ORANGE_HOT: u32 = 0xffb77d;
pub(super) const TEAL: u32 = 0x44daca;
pub(super) const AMBER: u32 = 0xffc660;
pub(super) const RED: u32 = 0xff6b81;
/// A card's fill and edge, a hairline between rows (white, mostly clear).
pub(super) const CARD_ARGB: u32 = 0x0effffff;
pub(super) const CARD_EDGE_ARGB: u32 = 0x1cffffff;
pub(super) const HAIRLINE_ARGB: u32 = 0x18ffffff;

/// The heights the components are made for.
pub(super) const BUTTON_H: i32 = 36;
pub(super) const CHIP_H: i32 = 26;
pub(super) const TAG_H: i32 = 20;
pub(super) const SWITCH_W: i32 = 44;
pub(super) const SWITCH_H: i32 = 24;
pub(super) const CHOICE_H: i32 = 34;
/// A page's margin left and right of its content, and from its top to the
/// content under its header ([`Ui::page_header`]).
pub(super) const PAGE_PAD: i32 = 36;
// (Compact since 2026-12-18: 108 before.)
pub(super) const HEADER_H: i32 = 84;
/// The longest a line of small text runs before it wraps, however wide its
/// card: longer ones are hard to read.
pub(super) const READ_W: i32 = 960;
/// A card's corner, and a button's.
pub(super) const RADIUS: i32 = 10;
const BUTTON_RADIUS: i32 = 8;
/// One notch of the mouse wheel, in layout units.
pub(super) const WHEEL_STEP: i32 = 84;
/// How long a move takes: hover, a switch's knob, a page's change, a scroll.
pub(super) const HOVER_MS: u32 = 120;
pub(super) const SWITCH_MS: u32 = 140;
// 2026-12-17. Shorter transition for frequent switches from the dock.
pub(super) const PAGE_MS: u32 = 135;
/// (A wheel's notch lands in 90 ms since 2026-12-11, 140 before:
/// scrolling felt slow, and a turn of several notches trailed behind the
/// wheel. Still eased, at 60 frames a second and more: `super::paint`.)
const SCROLL_MS: u32 = 90;
/// A pulse's length there and back, and how long one may go on while the
/// window sits idle: after that the dot stands still (nothing animates
/// forever).
const PULSE_MS: u64 = 1400;
const PULSE_MOST_MS: u64 = 30_000;

/// What a status is: its colour.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
// (The kit's whole set: not every page uses every tone.)
#[allow(dead_code)]
pub(super) enum Tone {
    /// Green: good.
    Good,
    /// Amber: worth a look, does not stop play.
    Warn,
    /// Red: a problem.
    Bad,
    /// Grey with a pulse: being checked.
    Busy,
    /// Grey: not needed, optional, built in.
    Idle,
    /// The accent's rose.
    Accent,
}

impl Tone {
    pub(super) fn rgb(self) -> u32 {
        match self {
            Tone::Good => TEAL,
            Tone::Warn => AMBER,
            Tone::Bad => RED,
            Tone::Busy | Tone::Idle => DIM,
            Tone::Accent => ROSE,
        }
    }
}

/// The pictures of the system's icon font (Segoe Fluent Icons, or Segoe MDL2
/// Assets on Windows 10: the same places in both).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
// (The kit's whole set: not every page uses every picture.)
#[allow(dead_code)]
pub(super) enum Icon {
    Home,
    Shield,
    Settings,
    Info,
    Layers,
    Terminal,
    Play,
    Check,
    Refresh,
    Folder,
    Add,
    Copy,
    Delete,
    Link,
    Chat,
    Code,
    Warning,
    Error,
    Left,
    Right,
    Up,
    Down,
    Minimize,
    /// The window's maximise and restore buttons (2026-12-11).
    Maximize,
    Restore,
    Close,
    Repair,
    Admin,
    Keyboard,
    Game,
    Heart,
    Globe,
    Sync,
    Pc,
    Screen,
    Bulb,
    People,
    Open,
    Edit,
    Bolt,
    Help,
    Page,
    Clock,
    Cancel,
    /// A list with ticks: PC Checks' tab since 2026-12-11
    /// (the shield before).
    Checklist,
    /// The achievements, and a list's order (2026-12-22).
    Star,
    Sort,
    /// The Benchmark page (2026-12-22).
    Stopwatch,
    /// Settings' places (2026-12-25): the picture, the speed, a player.
    Picture,
    Gauge,
    Person,
    /// The Marketplace (2026-12-28).
    Bag,
}

impl Icon {
    fn glyph(self) -> &'static str {
        match self {
            Icon::Home => "\u{e80f}",
            Icon::Shield => "\u{ea18}",
            Icon::Settings => "\u{e713}",
            Icon::Info => "\u{e946}",
            Icon::Layers => "\u{e81e}",
            Icon::Terminal => "\u{e756}",
            Icon::Play => "\u{e768}",
            Icon::Check => "\u{e73e}",
            Icon::Refresh => "\u{e72c}",
            Icon::Folder => "\u{e8b7}",
            Icon::Add => "\u{e710}",
            Icon::Copy => "\u{e8c8}",
            Icon::Delete => "\u{e74d}",
            Icon::Link => "\u{e71b}",
            Icon::Chat => "\u{e8bd}",
            Icon::Code => "\u{e943}",
            Icon::Warning => "\u{e7ba}",
            Icon::Error => "\u{ea39}",
            Icon::Left => "\u{e76b}",
            Icon::Right => "\u{e76c}",
            Icon::Up => "\u{e70e}",
            Icon::Down => "\u{e70d}",
            Icon::Minimize => "\u{e921}",
            Icon::Maximize => "\u{e922}",
            Icon::Restore => "\u{e923}",
            Icon::Close => "\u{e8bb}",
            Icon::Repair => "\u{e90f}",
            Icon::Admin => "\u{e7ef}",
            Icon::Keyboard => "\u{e765}",
            Icon::Game => "\u{e7fc}",
            Icon::Heart => "\u{eb51}",
            Icon::Globe => "\u{e774}",
            Icon::Sync => "\u{e895}",
            Icon::Pc => "\u{e7f8}",
            Icon::Screen => "\u{e7f4}",
            Icon::Bulb => "\u{ea80}",
            Icon::People => "\u{e716}",
            Icon::Open => "\u{e8a7}",
            Icon::Edit => "\u{e70f}",
            Icon::Bolt => "\u{e945}",
            Icon::Help => "\u{e897}",
            Icon::Page => "\u{e8a5}",
            Icon::Clock => "\u{e823}",
            Icon::Cancel => "\u{e711}",
            // "CheckList" in Segoe MDL2 Assets and Segoe Fluent Icons alike.
            Icon::Checklist => "\u{e9d5}",
            // ("FavoriteStar" and "Sort", in both fonts as well.)
            Icon::Star => "\u{e734}",
            Icon::Sort => "\u{e8cb}",
            // ("Stopwatch", in both fonts as well.)
            Icon::Picture => "\u{e8b9}",
            Icon::Gauge => "\u{ec4a}",
            Icon::Person => "\u{e77b}",
            // ("Shop", in both fonts as well.)
            Icon::Bag => "\u{e719}",
            Icon::Stopwatch => "\u{e916}",
        }
    }
}

/// What a region does when it is clicked.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Hit {
    /// One of the open page's own: the page's `click` gets the number back.
    Page(u32),
    /// The window's own (the top bar, the left buttons, the Settings rows):
    /// pages never make these.
    Own(super::Own),
}

impl From<u32> for Hit {
    fn from(id: u32) -> Hit {
        Hit::Page(id)
    }
}

impl From<super::Own> for Hit {
    fn from(own: super::Own) -> Hit {
        Hit::Own(own)
    }
}

/// A clickable place of the last paint.
#[derive(Clone, Copy, Debug)]
pub(super) struct Region {
    pub(super) at: Rect,
    pub(super) hit: Hit,
}

/// Whether `(x, y)` is in `at`.
pub(super) fn inside(at: Rect, x: i32, y: i32) -> bool {
    (at[0]..at[0] + at[2]).contains(&x) && (at[1]..at[1] + at[3]).contains(&y)
}

/// The part of `a` inside `b`; `None` where they do not meet.
pub(super) fn meet(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a[0].max(b[0]), a[1].max(b[1]));
    let (r, btm) = ((a[0] + a[2]).min(b[0] + b[2]), (a[1] + a[3]).min(b[1] + b[3]));
    (r > x && btm > y).then_some([x, y, r - x, btm - y])
}

/// How wide a progress bar's sheen is (layout units): its light rises over
/// the first half and falls over the second ([`Ui::progress`]).
const SHEEN_BAND: i32 = 56;

/// How near its end a job's bar comes while the job's work is not over
/// ([`Ui::glide`]): full is for work that is done.
const GLIDE_ALMOST: f32 = 0.99;
/// The fastest a job's bar moves, however far ahead the job's count is: its
/// whole length in this many milliseconds.
const GLIDE_WHOLE_MS: f32 = 8_000.0;
/// The shortest and the longest time taken to lie between two of a job's
/// counts, milliseconds: the bar covers the way to a new count in the time
/// that count took to come, so it is still moving when the next one comes.
const GLIDE_EVERY_MS: [u64; 2] = [250, 3_000];

/// What a job says of itself at a paint, for its bar ([`Ui::glide`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Fed {
    /// The step it is at, from 1, and how many it has.
    pub(super) step: usize,
    pub(super) steps: usize,
    /// How far the step's own count is, 0.0 to 1.0; `None` while it has none.
    pub(super) count: Option<f32>,
    /// The seconds the whole job still takes, where it knows them
    /// (`launcher::countdown`): the bar then goes by them, and not by the
    /// steps and their counts.
    pub(super) left: Option<f32>,
}

/// A job's bar between paints ([`Ui::glide`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Glide {
    /// What is shown, 0.0 to 1.0, and where it heads: neither is ever lower
    /// than it was.
    pub(super) shown: f32,
    goal: f32,
    /// What it moves by in a millisecond.
    pace: f32,
    /// The paint it was last moved at, and when the job last said more (a
    /// higher count, or another step).
    at: u64,
    said: u64,
    /// The step the job is at, and whether that step counts: its count was
    /// seen under its end, and it has one now.
    step: usize,
    under: bool,
    /// Whether the job's own place is under where the bar heads: its count
    /// went back (another pass counts again), and the bar waits for it.
    behind: bool,
}

/// Why a job's bar stands where it is ([`Glide::stands`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Stands {
    /// The step the job is at gives no count of its own now.
    NoCount,
    /// Its count went back to an earlier point: the bar waits for it.
    Behind,
    /// Its count has not risen.
    Quiet,
}

impl Glide {
    /// Whether the bar is full: the job's work is done.
    pub(super) fn done(&self) -> bool {
        self.shown >= 1.0
    }

    /// How long, at `now`, the bar has stood where the job's last word put
    /// it, in milliseconds; 0 while it is on its way there.
    pub(super) fn still(&self, now: u64) -> u64 {
        if self.shown < self.goal { 0 } else { now.saturating_sub(self.said) }
    }

    /// Why it stands, while it does ([`Glide::still`]).
    pub(super) fn stands(&self) -> Stands {
        if !self.under {
            Stands::NoCount
        } else if self.behind {
            Stands::Behind
        } else {
            Stands::Quiet
        }
    }
}

/// One paint of a job's bar ([`Ui::glide`]): `was` (`None`: seen first) with
/// what the job says at `now`.
fn glide_step(was: Option<Glide>, fed: Fed, now: u64) -> Glide {
    let steps = fed.steps.max(1);
    let step = fed.step.clamp(1, steps);
    let count = fed.count.map(|c| c.clamp(0.0, 1.0));
    let mut g = was.unwrap_or(Glide { shown: 0.0, goal: 0.0, pace: 0.0, at: now, said: now, step, under: false, behind: false });
    let since = now.saturating_sub(g.said);
    if g.step != step {
        g.step = step;
        g.under = false;
        g.said = now;
    }
    // (Counting: a count seen under its end, and so for as long as there is one.)
    let counting = g.under;
    g.under = count.is_some_and(|c| counting || c < 1.0);
    // Each step has an equal share of the bar, and a step without a count
    // stands at its start. Full only where the last step's count came to its
    // end under our eyes: a step first seen at its end has no count of its
    // own (cmac's driver cache step repeats the pipelines' count while it
    // still works).
    let over = step == steps && g.under && count.is_some_and(|c| c >= 1.0);
    let real = ((step - 1) as f32 + count.unwrap_or(0.0)) / steps as f32;
    let goal = real.min(if over { 1.0 } else { GLIDE_ALMOST });
    // 2026-12-23: the bar still lagged. The steps' counts come
    // in bursts with silences of half a minute between them (the engine opens
    // the card, reads its lists), and a bar that follows them runs and stands.
    // Where the job knows its time left, the bar covers the rest of its way in
    // that time: always moving, slower or faster as the time left changes,
    // never back.
    if let Some(left) = fed.left.filter(|_| !over) {
        let gone = now.saturating_sub(g.at).min(100) as f32 / 1_000.0;
        g.shown = (g.shown + (1.0 - g.shown) * (gone / left.max(1.0)).min(1.0)).min(GLIDE_ALMOST);
        (g.goal, g.at, g.said, g.behind) = (g.goal.max(g.shown), now, now, false);
        return g;
    }
    if was.is_none() {
        return Glide { shown: goal, goal, ..g };
    }
    // Never back: a count that starts over (another pass) or a job's next
    // stage counting from nothing is waited for where the bar stands.
    if goal > g.goal {
        let every = since.clamp(GLIDE_EVERY_MS[0], GLIDE_EVERY_MS[1]) as f32;
        g.pace = ((goal - g.shown) / every).min(1.0 / GLIDE_WHOLE_MS);
        g.goal = goal;
        g.said = now;
    }
    g.behind = goal < g.goal;
    // (A long gap between paints, the window hidden or the clock stalled,
    // moves no further than a tenth of a second would.)
    let gone = now.saturating_sub(g.at).min(100) as f32;
    g.shown = (g.shown + g.pace * gone).min(g.goal);
    g.at = now;
    g
}

/// A box `w` by `h` in the middle of `of` up and down, at its right edge.
pub(super) fn centred(of: Rect, w: i32, h: i32) -> Rect {
    [of[0] + of[2] - w, of[1] + (of[3] - h) / 2, w, h]
}

/// Ease-out (cubic): fast at first, settling at the end. `t` from 0 to 1.
pub(super) fn ease_out(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

/// Ease-out with a small overshoot, for a badge that pops in.
pub(super) fn ease_back(t: f32) -> f32 {
    const BACK: f32 = 1.70158;
    let u = t.clamp(0.0, 1.0) - 1.0;
    1.0 + (BACK + 1.0) * u * u * u + BACK * u * u
}

/// The colour `t` of the way from `a` to `b` (0xAARRGGBB, each part by itself), both in the skin
/// in use (`skin::paint`): the canvas knows Dusk's colours by their values, and one between two
/// of them is none. (2026-12-28: a button showed Dusk's
/// colours for a moment under the mouse in the Graphite skin.) At either end it is that colour as given, which
/// the canvas paints.
pub(super) fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    if t == 0.0 {
        return a;
    }
    if t == 1.0 {
        return b;
    }
    let (a, b) = (super::skin::paint(a), super::skin::paint(b));
    let part = |shift: u32| {
        let (from, to) = ((a >> shift & 0xff) as f32, (b >> shift & 0xff) as f32);
        ((from + (to - from) * t).round() as u32 & 0xff) << shift
    };
    part(24) | part(16) | part(8) | part(0)
}

/// `rgb` with `alpha` (0.0 to 1.0) in front, for a shape.
pub(super) fn with_alpha(rgb: u32, alpha: f32) -> u32 {
    ((alpha.clamp(0.0, 1.0) * 255.0).round() as u32) << 24 | (rgb & 0x00ff_ffff)
}

/// An animation's key: a name and a number (a row's place, say).
pub(super) fn key(name: &str, n: u64) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut hasher);
    n.hash(&mut hasher);
    hasher.finish()
}

/// The key of what belongs to a region (its hover, a switch's knob).
fn key_of(name: &str, hit: Hit) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut hasher);
    hit.hash(&mut hasher);
    hasher.finish()
}

/// A value on its way from `from` to `to`, begun at `start` (milliseconds)
/// and taking `ms`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Anim {
    from: f32,
    to: f32,
    start: u64,
    ms: u32,
}

impl Anim {
    /// Where it is at `now`: eased out, at `to` once the time is over.
    fn value(&self, now: u64) -> f32 {
        let gone = now.saturating_sub(self.start);
        if self.ms == 0 || gone >= u64::from(self.ms) {
            return self.to;
        }
        self.from + (self.to - self.from) * ease_out(gone as f32 / self.ms as f32)
    }

    fn moving(&self, now: u64) -> bool {
        self.from != self.to && now.saturating_sub(self.start) < u64::from(self.ms)
    }

    /// Heads for `to` from where it is now, over `ms`.
    fn head(&mut self, to: f32, now: u64, ms: u32) {
        if self.to != to {
            *self = Anim { from: self.value(now), to, start: now, ms };
        }
    }
}

/// A scroll view's state: how far down it is (on its way from `from` to
/// `to`), the furthest it can go, and where it was drawn last.
#[derive(Clone, Copy, Debug)]
struct Scroll {
    at: Anim,
    most: i32,
    view: Rect,
    /// Keeps to the end as the content grows ([`scroll_to_end`]).
    stick: bool,
}

impl Default for Scroll {
    fn default() -> Scroll {
        Scroll { at: Anim { from: 0.0, to: 0.0, start: 0, ms: 0 }, most: 0, view: [0; 4], stick: false }
    }
}

/// The thumb's track and the thumb itself for a view `view` scrolled
/// `offset` of `most`; `None` where everything fits.
fn thumb(view: Rect, offset: f32, most: i32) -> Option<(Rect, Rect)> {
    if most <= 0 {
        return None;
    }
    let track = [view[0] + view[2] - 7, view[1] + 4, 4, (view[3] - 8).max(8)];
    let content = view[3] + most;
    let h = (track[3] * view[3] / content.max(1)).clamp(28.min(track[3]), track[3]);
    let y = track[1] + ((track[3] - h) as f32 * (offset / most as f32).clamp(0.0, 1.0)).round() as i32;
    Some((track, [track[0], y, track[2], h]))
}

/// What is asked of a scroll view from outside a paint ([`scroll_to`],
/// [`scroll_to_end`]): done when the view is next drawn.
enum Ask {
    To(i32),
    End,
}

static ASKED: Mutex<Vec<(&'static str, Ask)>> = Mutex::new(Vec::new());

/// The scroll view `key` shows its content from `y` down at its next paint
/// (0: its start). From anywhere, any thread.
// (For the pages: the Console's own "to the top".)
#[allow(dead_code)]
pub(super) fn scroll_to(key: &'static str, y: i32) {
    ASKED.lock().unwrap_or_else(|e| e.into_inner()).push((key, Ask::To(y)));
}

#[cfg(test)]
thread_local! {
    /// What each [`Ui::stepper`] drawn said, and where it stood.
    pub(super) static STEPPED: std::cell::RefCell<Vec<(Rect, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The scroll view `key` shows its end at its next paint, and keeps to it as
/// its content grows until the wheel moves it. From anywhere, any thread.
// (For the pages: the Console's auto-scroll.)
#[allow(dead_code)]
pub(super) fn scroll_to_end(key: &'static str) {
    ASKED.lock().unwrap_or_else(|e| e.into_inner()).push((key, Ask::End));
}

/// How fast the window's timer has to tick for what the last paint showed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Motion {
    /// Nothing moves: no timer.
    Still,
    /// A pulse or a sheen alone: a slow tick does.
    Slow,
    /// Something that moves all the time is seen in front (the fish's
    /// breath, a job's sheen): about 60 frames a second, in step with the
    /// screen, and no faster (2026-12-12 afternoon; both had the slow tick, about 16 frames a second).
    Steady,
    /// Something eases to its place: every frame.
    Fast,
}

/// What the kit keeps between paints: the animation values, the scroll
/// views, the regions of the last paint and which one the mouse is over.
#[derive(Default)]
pub(super) struct Tables {
    anims: HashMap<u64, Anim>,
    /// The jobs' bars ([`Ui::glide`]): what is shown, where it heads and
    /// how fast.
    glides: HashMap<u64, Glide>,
    scrolls: HashMap<&'static str, Scroll>,
    seen: HashMap<u64, u64>,
    regions: Vec<Region>,
    wheels: Vec<(Rect, &'static str)>,
    /// Places that only light up under the mouse ([`Ui::hover`]), and the
    /// one it is over.
    hovers: Vec<(Rect, u64)>,
    hovered: Option<u64>,
    /// The region the mouse is over.
    pub(super) hot: Option<Hit>,
    /// Where the mouse is (layout units); `None` outside the window.
    pub(super) mouse: Option<(i32, i32)>,
    /// When the pulse now on screen began.
    pulse_since: Option<u64>,
    motion: Option<Motion>,
    /// Windows' "show animations" is off: everything jumps to its place.
    pub(super) instant: bool,
}

impl Tables {
    /// The region at `(x, y)`: the one drawn last, which lies on top.
    pub(super) fn at(&self, x: i32, y: i32) -> Option<Hit> {
        self.regions.iter().rev().find(|r| inside(r.at, x, y)).map(|r| r.hit)
    }

    /// The controller navigates the exact same clipped regions, 2026-12-17.
    pub(super) fn regions(&self) -> &[Region] {
        &self.regions
    }

    /// Tables with the mouse over hit (for the pictures of a hover).
    #[cfg(test)]
    pub(super) fn with_hot(hit: Hit) -> Tables {
        Tables { hot: Some(hit), ..Tables::default() }
    }

    /// The mouse is at `(x, y)` now, or gone: whether another region is
    /// under it than before (the window paints again then).
    pub(super) fn moved(&mut self, to: Option<(i32, i32)>) -> bool {
        self.mouse = to;
        let now = to.and_then(|(x, y)| self.at(x, y));
        let lit = to.and_then(|(x, y)| self.lit_at(x, y));
        let other = std::mem::replace(&mut self.hovered, lit) != lit;
        std::mem::replace(&mut self.hot, now) != now || other
    }

    /// The hover-only place at `(x, y)`: the one drawn last.
    fn lit_at(&self, x: i32, y: i32) -> Option<u64> {
        self.hovers.iter().rev().find(|(at, _)| inside(*at, x, y)).map(|(_, key)| *key)
    }

    /// The scroll view under `(x, y)`, if one is there.
    pub(super) fn view_at(&self, x: i32, y: i32) -> Option<&'static str> {
        self.wheels.iter().rev().find(|(at, _)| inside(*at, x, y)).map(|(_, key)| *key)
    }

    /// The wheel turned over `(x, y)`: the view there moves `by` layout
    /// units (down where positive). Whether one was there to move.
    pub(super) fn wheel(&mut self, x: i32, y: i32, by: i32, now: u64) -> bool {
        let Some(key) = self.view_at(x, y) else { return false };
        self.scroll_by(key, by, now);
        true
    }

    /// The view `key` moves `by` layout units, eased.
    pub(super) fn scroll_by(&mut self, key: &'static str, by: i32, now: u64) {
        let instant = self.instant;
        if let Some(s) = self.scrolls.get_mut(key) {
            let to = (s.at.to + by as f32).clamp(0.0, s.most as f32);
            s.stick = by > 0 && to >= s.most as f32 && s.stick;
            s.at.head(to, now, if instant { 0 } else { SCROLL_MS });
        }
    }

    /// The view `key` moves, eased, as far as it takes to show what stands from `y` down `h` in
    /// its content.
    pub(super) fn reveal(&mut self, key: &'static str, y: i32, h: i32, now: u64) {
        let Some(s) = self.scrolls.get(key) else { return };
        let (at, y, h, high) = (s.at.to, y as f32, h as f32, s.view[3] as f32);
        let to = if y < at { y } else { at.max(y + h - high) };
        self.scroll_by(key, (to - at).round() as i32, now);
    }

    /// Whether the view `key` is on its way.
    pub(super) fn scrolling(&self, key: &'static str, now: u64) -> bool {
        self.scrolls.get(key).is_some_and(|s| s.at.moving(now))
    }

    /// The thumb of the view `key`, if it has one: its track and itself.
    pub(super) fn thumb_of(&self, key: &'static str, now: u64) -> Option<(Rect, Rect)> {
        let s = self.scrolls.get(key)?;
        thumb(s.view, s.at.value(now), s.most)
    }

    /// The thumb of `key` is dragged so that its top is at `top`: the view
    /// follows at once.
    pub(super) fn drag_thumb(&mut self, key: &'static str, top: i32, now: u64) {
        let Some((track, bar)) = self.thumb_of(key, now) else { return };
        let Some(s) = self.scrolls.get_mut(key) else { return };
        let room = (track[3] - bar[3]).max(1) as f32;
        let to = ((top - track[1]) as f32 / room).clamp(0.0, 1.0) * s.most as f32;
        s.at = Anim { from: to, to, start: now, ms: 0 };
        s.stick = false;
    }

    /// The value `key` starts again from `from` (a page's slide and fade).
    pub(super) fn restart(&mut self, key: u64, from: f32, now: u64) {
        self.anims.insert(key, Anim { from, to: from, start: now, ms: 0 });
    }

    /// What the window's timer has to do after the last paint.
    pub(super) fn motion(&self) -> Motion {
        self.motion.unwrap_or(Motion::Still)
    }

    /// Values long at rest are dropped, so the table stays small.
    fn tidy(&mut self, now: u64) {
        if self.anims.len() > 2048 {
            self.anims.retain(|_, a| a.moving(now) || now.saturating_sub(a.start) < 60_000);
        }
    }
}

/// A button's look.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Look {
    /// The one thing to do here: the rose-to-orange gradient.
    Primary,
    /// Anything else worth a button: a quiet fill and an edge.
    Secondary,
    /// A button that is only text until the mouse is over it.
    Quiet,
    /// A link in the accent's rose ("Change").
    Link,
}

/// A button: [`Button::primary`], [`Button::secondary`], [`Button::quiet`]
/// or [`Button::link`], then what else it has.
#[derive(Clone, Copy, Debug)]
pub(super) struct Button<'a> {
    label: &'a str,
    look: Look,
    icon: Option<Icon>,
    enabled: bool,
    active: bool,
    tone: Option<Tone>,
    round: bool,
}

// (The kit's whole set: not every page uses every part.)
#[allow(dead_code)]
impl<'a> Button<'a> {
    fn new(label: &'a str, look: Look) -> Button<'a> {
        Button { label, look, icon: None, enabled: true, active: false, tone: None, round: false }
    }

    pub(super) fn primary(label: &'a str) -> Button<'a> {
        Button::new(label, Look::Primary)
    }

    pub(super) fn secondary(label: &'a str) -> Button<'a> {
        Button::new(label, Look::Secondary)
    }

    pub(super) fn quiet(label: &'a str) -> Button<'a> {
        Button::new(label, Look::Quiet)
    }

    pub(super) fn link(label: &'a str) -> Button<'a> {
        Button::new(label, Look::Link)
    }

    /// A picture before the text.
    pub(super) fn icon(mut self, icon: Icon) -> Button<'a> {
        self.icon = Some(icon);
        self
    }

    /// Greyed, and not clickable, where `false`.
    pub(super) fn enabled(mut self, on: bool) -> Button<'a> {
        self.enabled = on;
        self
    }

    /// A toggle that is on (Auto-scroll): tinted with the accent.
    pub(super) fn active(mut self, on: bool) -> Button<'a> {
        self.active = on;
        self
    }

    /// A secondary button tinted in a status colour (amber for a fix that
    /// is recommended).
    pub(super) fn tone(mut self, tone: Tone) -> Button<'a> {
        self.tone = Some(tone);
        self
    }

    /// Round ends, as the choices beside it have.
    pub(super) fn round(mut self) -> Button<'a> {
        self.round = true;
        self
    }
}

/// A row: its name in semibold, one plain sentence under it, and room on the
/// right for its controls. [`Row::new`], then what else it has.
#[derive(Clone, Copy, Debug)]
pub(super) struct Row<'a> {
    name: &'a str,
    text: &'a str,
    note: &'a str,
    dot: Option<(Tone, bool)>,
    tag: Option<(&'a str, Tone)>,
    right: i32,
    enabled: bool,
    line: bool,
    chevron: Option<bool>,
}

// (The kit's whole set: not every page uses every part.)
#[allow(dead_code)]
impl<'a> Row<'a> {
    pub(super) fn new(name: &'a str) -> Row<'a> {
        Row { name, text: "", note: "", dot: None, tag: None, right: 0, enabled: true, line: true, chevron: None }
    }

    /// One or two lines of plain explanation under the name (wrapped).
    pub(super) fn text(mut self, text: &'a str) -> Row<'a> {
        self.text = text;
        self
    }

    /// A small line under the explanation in the monospace face (a place, a file).
    pub(super) fn note(mut self, note: &'a str) -> Row<'a> {
        self.note = note;
        self
    }

    /// A status dot before the name, pulsing where `pulsing`.
    pub(super) fn dot(mut self, tone: Tone, pulsing: bool) -> Row<'a> {
        self.dot = Some((tone, pulsing));
        self
    }

    /// A small state word after the name ("OK", "Recommended").
    pub(super) fn tag(mut self, word: &'a str, tone: Tone) -> Row<'a> {
        self.tag = Some((word, tone));
        self
    }

    /// The width kept free on the right for the row's controls.
    pub(super) fn right(mut self, width: i32) -> Row<'a> {
        self.right = width;
        self
    }

    /// Greyed where `false`.
    pub(super) fn enabled(mut self, on: bool) -> Row<'a> {
        self.enabled = on;
        self
    }

    /// Without the hairline under it (the last row of a card).
    pub(super) fn last(mut self) -> Row<'a> {
        self.line = false;
        self
    }

    /// A small arrow after the name: down where there is more to open,
    /// up where it is open.
    pub(super) fn chevron(mut self, open: bool) -> Row<'a> {
        self.chevron = Some(open);
        self
    }
}

/// Where a row went: its height, the box for its controls on the right, and
/// the box its name and text stand in.
#[derive(Clone, Copy, Debug)]
// (The kit's whole set: not every page reads every part.)
#[allow(dead_code)]
pub(super) struct Placed {
    pub(super) h: i32,
    pub(super) right: Rect,
    pub(super) left: Rect,
}

/// One painting pass through the kit.
pub(super) struct Ui<'a> {
    /// The shapes and text themselves, for what no component draws.
    pub(super) c: &'a Canvas,
    t: &'a mut Tables,
    now: u64,
    regions: Vec<Region>,
    /// Which of them have round ends ([`Ui::hit_round`]).
    rounds: Vec<usize>,
    wheels: Vec<(Rect, &'static str)>,
    hovers: Vec<(Rect, u64)>,
    /// Regions are cut to this (the page's area, a scroll view).
    bounds: Vec<Rect>,
    /// What is drawn is cut to the last of these ([`Ui::clip_begin`]).
    clips: Vec<Rect>,
    open: Option<(&'static str, Rect, i32)>,
    motion: Motion,
    pulsed: bool,
}

// (The kit's whole set: not every page uses every part.)
#[allow(dead_code)]
impl<'a> Ui<'a> {
    /// A pass at `now` (milliseconds, [`super::now_ms`]) over `tables`.
    pub(super) fn new(c: &'a Canvas, tables: &'a mut Tables, now: u64) -> Ui<'a> {
        Ui { c, t: tables, now, regions: Vec::new(), rounds: Vec::new(), wheels: Vec::new(), hovers: Vec::new(), bounds: Vec::new(), clips: Vec::new(), open: None, motion: Motion::Still, pulsed: false }
    }

    /// The pass is over: its regions are the ones the mouse meets from now
    /// on, and the tables know whether anything still moves.
    pub(super) fn finish(self) {
        let Ui { t, regions, wheels, hovers, mut motion, pulsed, now, .. } = self;
        t.regions = regions;
        t.wheels = wheels;
        t.hovers = hovers;
        if !pulsed {
            t.pulse_since = None;
        }
        // The page under the mouse may have changed without the mouse moving.
        if let Some((x, y)) = t.mouse {
            let (hot, lit) = (t.at(x, y), t.lit_at(x, y));
            if hot != t.hot || lit != t.hovered {
                t.hot = hot;
                t.hovered = lit;
                motion = Motion::Fast;
            }
        }
        t.motion = Some(motion);
        t.tidy(now);
    }

    /// This pass's time, in milliseconds.
    pub(super) fn now(&self) -> u64 {
        self.now
    }

    fn fast(&mut self) {
        self.motion = Motion::Fast;
    }

    fn slow(&mut self) {
        if self.motion == Motion::Still {
            self.motion = Motion::Slow;
        }
    }

    /// About 60 frames a second unless something eases ([`Motion::Steady`],
    /// 2026-12-12 afternoon).
    fn steady(&mut self) {
        if matches!(self.motion, Motion::Still | Motion::Slow) {
            self.motion = Motion::Steady;
        }
    }

    /// Something that moves all the time (the fish's glow, a job's sheen):
    /// smoothly, about 60 frames a second, while the launcher is in front and
    /// can be watched; the slow tick otherwise, which leaves the processor to
    /// whatever is in front instead (a game). Nothing where Windows' "show
    /// animations" is off. (2026-12-12 afternoon; both had the slow tick everywhere.)
    pub(super) fn ambient(&mut self) {
        if self.t.instant {
            return;
        }
        if super::sight() == super::FRONT {
            self.steady();
        } else {
            self.slow();
        }
    }

    /// A job's bar, smoothly wherever it can be seen and not in front alone (2026-12-25:
    /// it ran at 10 fps when the launcher had just opened): Windows often opens the launcher
    /// behind what started it, where the slow tick was all the bar had. Beside a game that runs
    /// it keeps the slow tick: the processor is the game's.
    fn watched(&mut self) {
        if !self.t.instant && super::sight() == super::SEEN && !super::PLAYING.load(std::sync::atomic::Ordering::Relaxed) {
            self.steady();
        } else {
            self.ambient();
        }
    }

    // ---- hit regions --------------------------------------------------

    /// Everything registered from now on is cut to `at` (the page's own
    /// area), until [`Ui::unbound`].
    pub(super) fn bound(&mut self, at: Rect) {
        self.bounds.push(at);
    }

    pub(super) fn unbound(&mut self) {
        self.bounds.pop();
    }

    fn cut(&self, at: Rect) -> Option<Rect> {
        self.bounds.iter().try_fold(at, |at, b| meet(at, *b))
    }

    /// Makes `at` clickable: a click there is `hit`'s (a page gives a number
    /// of its own, and its `click` gets it back). Returns how much the mouse
    /// is over it, from 0.0 to 1.0, eased over [`HOVER_MS`]: draw with it.
    pub(super) fn hit(&mut self, at: Rect, hit: impl Into<Hit>) -> f32 {
        let hit = hit.into();
        if let Some(at) = self.cut(at) {
            self.regions.push(Region { at, hit });
        }
        let over = self.t.hot == Some(hit);
        self.anim(key_of("hover", hit), if over { 1.0 } else { 0.0 }, HOVER_MS)
    }

    /// [`Ui::hit`] for a control with round ends: the keys' ring goes round
    /// it as it is ([`Ui::region`]).
    pub(super) fn hit_round(&mut self, at: Rect, hit: impl Into<Hit>) -> f32 {
        let before = self.regions.len();
        let hover = self.hit(at, hit);
        if self.regions.len() > before {
            self.rounds.push(before);
        }
        hover
    }

    /// Whether the mouse is over a region of `hit`.
    pub(super) fn hot(&self, hit: impl Into<Hit>) -> bool {
        self.t.hot == Some(hit.into())
    }

    /// 2026-12-17. Keep keyboard focus attached while a page animates. With
    /// the corners' radius: half the height of what has round ends
    /// (2026-12-29), a button's elsewhere.
    pub(super) fn region(&self, hit: Hit) -> Option<(Rect, i32)> {
        let n = self.regions.iter().position(|r| r.hit == hit)?;
        let at = self.regions[n].at;
        Some((at, if self.rounds.contains(&n) { at[3] / 2 } else { BUTTON_RADIUS }))
    }

    /// The wheel over `at` moves the view `key` too, which stands in it (a
    /// page whose top stays while its list scrolls). Before the view itself.
    pub(super) fn wheel_too(&mut self, at: Rect, key: &'static str) {
        if let Some(at) = self.cut(at) {
            self.wheels.push((at, key));
        }
    }

    /// A place that only lights up under the mouse (a row's ground): it is
    /// not clickable and keeps the arrow cursor. `key` tells the places
    /// apart ([`key`]). Returns how much the mouse is over it, from 0.0 to
    /// 1.0, eased like [`Ui::hit`]'s. What is drawn after it and clickable
    /// keeps its own hover: both can be lit at once.
    pub(super) fn hover(&mut self, at: Rect, key: u64) -> f32 {
        if let Some(at) = self.cut(at) {
            self.hovers.push((at, key));
        }
        let over = self.t.hovered == Some(key);
        self.anim(key ^ 0x5bd1_e995, if over { 1.0 } else { 0.0 }, HOVER_MS)
    }

    /// Whether the mouse is over the place [`Ui::hover`] was given `key` for.
    pub(super) fn over(&self, key: u64) -> bool {
        self.t.hovered == Some(key)
    }

    /// Everything drawn so far stops answering the mouse: what is drawn
    /// next lies over it all (a question over the window).
    pub(super) fn cover(&mut self) {
        self.regions.clear();
        self.rounds.clear();
        self.wheels.clear();
        self.hovers.clear();
    }

    // ---- animation ----------------------------------------------------

    /// For a picture of something on its way (tests only): the clock stands
    /// at `now`, and what moves is where it is then.
    #[cfg(test)]
    pub(super) fn moment(&mut self, now: u64) {
        self.t.instant = false;
        self.now = now;
    }

    /// The value `key` on its way to `target`, taking `ms` from the moment
    /// the target changes; eased out. A value first asked for is at its
    /// target at once (see [`Ui::anim_from`]). With Windows' "show
    /// animations" off it is always at its target.
    pub(super) fn anim(&mut self, key: u64, target: f32, ms: u32) -> f32 {
        self.anim_from(key, target, target, ms)
    }

    /// [`Ui::anim`] for a value that is first seen at `first` and moves to
    /// its target from there (something that slides in).
    pub(super) fn anim_from(&mut self, key: u64, first: f32, target: f32, ms: u32) -> f32 {
        if self.t.instant {
            self.t.anims.insert(key, Anim { from: target, to: target, start: self.now, ms: 0 });
            return target;
        }
        let now = self.now;
        let a = self.t.anims.entry(key).or_insert(Anim { from: first, to: first, start: now, ms: 0 });
        a.head(target, now, ms);
        let (value, moving) = (a.value(now), a.moving(now));
        if moving {
            self.fast();
        }
        value
    }

    /// A wave from 0.0 to 1.0 and back every 1.4 s, for a dot that says
    /// "checking". It keeps the window's timer going while it is drawn, for
    /// 30 s at most: after that it stands still at 0.0.
    pub(super) fn pulse(&mut self) -> f32 {
        if self.t.instant {
            return 0.0;
        }
        self.pulsed = true;
        let since = *self.t.pulse_since.get_or_insert(self.now);
        if self.now.saturating_sub(since) > PULSE_MOST_MS {
            return 0.0;
        }
        self.slow();
        self.wave(PULSE_MS)
    }

    /// A light round what stands in `at`, a button that is the thing to press now (2026-12-28,
    /// "Report a problem" after a crash): it comes and goes as long as [`Ui::pulse`] does, and
    /// stays lit after that.
    pub(super) fn call_out(&mut self, at: Rect) {
        let [x, y, w, h] = at;
        let much = 1.0 - self.pulse();
        for (out, alpha) in [(6, 0.16), (4, 0.30)] {
            self.c.stroke_round_argb([x - out, y - out, w + 2 * out, h + 2 * out], BUTTON_RADIUS + out, 2.0, with_alpha(AMBER, alpha * much));
        }
        self.c.round_argb(at, BUTTON_RADIUS, with_alpha(AMBER, 0.22 * much));
        self.c.stroke_round_argb([x - 2, y - 2, w + 4, h + 4], BUTTON_RADIUS + 2, 2.0, with_alpha(AMBER, 0.35 + 0.65 * much));
    }

    /// A wave from 0.0 to 1.0 and back every `period` milliseconds, by the
    /// clock alone (the caller keeps the timer going, [`Ui::keep_moving`]).
    fn wave(&self, period: u64) -> f32 {
        let phase = (self.now % period) as f32 / period as f32;
        0.5 - 0.5 * (phase * std::f32::consts::TAU).cos()
    }

    /// The time for a glow that breathes or follows the music (2026-12-12,
    /// the fish's glow, `glow.rs`), and the window's clock kept going: about
    /// 60 frames a second while the launcher is in front ([`Ui::ambient`]),
    /// else the slow tick (light on a processor the game may be using);
    /// `None` where Windows' "show animations" is off: the glow stands still
    /// then. (Until 2026-12-12 afternoon the slow tick, about 16 frames a
    /// second, unless the opening tune played with the launcher in front and
    /// no game running.)
    pub(super) fn glow_clock(&mut self) -> Option<u64> {
        if self.t.instant {
            return None;
        }
        self.ambient();
        Some(self.now)
    }

    /// The window paints again soon although no value is on its way: only
    /// for something that ends by itself (a job's progress bar).
    pub(super) fn keep_moving(&mut self) {
        if !self.t.instant {
            self.slow();
        }
    }

    /// A job's bar `key` for what the job says now (`fed`), moved at the
    /// screen's pace (2026-12-20: the preparation bar moved like
    /// 2 fps, jumping to each ratio the engine reported a few times a
    /// second). One bar for the whole job since 2026-12-22 (it
    /// must never jump, never stand still without saying why and never go
    /// back; each step's own 0 to 100% fell to nothing at the next step, and
    /// a fill that closed two thirds of the way in a fifth of a second moved,
    /// then stood, between counts a second apart): each step has an equal
    /// share, the fill covers the way to a new count in the time that count
    /// took to come and no faster than [`GLIDE_WHOLE_MS`], it never goes
    /// back, and it is full only when the last step's count has come to its
    /// end ([`glide_step`]). The window ticks about 60 times a second while
    /// it moves. Seen first, or with Windows' "show animations" off, it is
    /// where the job is at once.
    pub(super) fn glide(&mut self, key: u64, fed: Fed) -> Glide {
        let mut g = glide_step(self.t.glides.get(&key).copied(), fed, self.now);
        if self.t.instant {
            g.shown = g.goal;
        }
        self.t.glides.insert(key, g);
        if g.shown < g.goal || fed.left.is_some() {
            self.steady();
        }
        g
    }

    /// The fill `key` is gone (its job over): the next one starts afresh.
    pub(super) fn glide_end(&mut self, key: u64) {
        self.t.glides.remove(&key);
    }

    /// Whether `value` is another than the one given for `key` at the last
    /// paint (a number that changed: its badge pops). False the first time.
    pub(super) fn changed(&mut self, key: u64, value: u64) -> bool {
        self.t.seen.insert(key, value).is_some_and(|was| was != value)
    }

    // ---- scroll view --------------------------------------------------

    /// Begins a scroll view named `key` in `view`: what is drawn until
    /// [`Ui::scroll_end`] is clipped to it, and the mouse wheel over it
    /// moves it. Returns the y to draw the content's top at (above `view`'s
    /// top once it is scrolled). One at a time.
    pub(super) fn scroll_begin(&mut self, key: &'static str, view: Rect) -> i32 {
        let now = self.now;
        let asked: Vec<Ask> = {
            let mut all = ASKED.lock().unwrap_or_else(|e| e.into_inner());
            let mut mine = Vec::new();
            let mut n = 0;
            while n < all.len() {
                if all[n].0 == key { mine.push(all.remove(n).1) } else { n += 1 }
            }
            mine
        };
        let s = self.t.scrolls.entry(key).or_default();
        s.view = view;
        for ask in asked {
            match ask {
                Ask::To(y) => {
                    let to = (y as f32).clamp(0.0, s.most as f32);
                    s.at = Anim { from: to, to, start: now, ms: 0 };
                    s.stick = false;
                }
                Ask::End => s.stick = true,
            }
        }
        if s.stick {
            s.at = Anim { from: s.most as f32, to: s.most as f32, start: now, ms: 0 };
        }
        let offset = s.at.value(now).round() as i32;
        if s.at.moving(now) {
            self.fast();
        }
        self.clip_begin(view);
        if let Some(at) = self.cut(view) {
            self.wheels.push((at, key));
        }
        self.open = Some((key, view, offset));
        view[1] - offset
    }

    /// Ends the scroll view begun last; `content_h` is the height of
    /// everything drawn in it. Draws its thumb where not everything fits.
    pub(super) fn scroll_end(&mut self, content_h: i32) {
        let Some((key, view, offset)) = self.open.take() else { return };
        self.clip_end();
        let now = self.now;
        let most = (content_h - view[3]).max(0);
        let mut again = false;
        if let Some(s) = self.t.scrolls.get_mut(key) {
            s.most = most;
            // Shorter content than before, or the end moved on while kept to.
            if s.at.to > most as f32 || (s.stick && s.at.to != most as f32) {
                s.at = Anim { from: most as f32, to: most as f32, start: now, ms: 0 };
            }
            again = s.at.value(now).round() as i32 != offset;
        }
        if again {
            self.fast();
        }
        // Scrolled, a line at the view's top: what scrolls on goes under the
        // page's header with a clean edge, not cut off below it (2026-12-18).
        if offset > 0 {
            self.c.fill_rect_argb([view[0], view[1], view[2], 1], 0x26ffffff);
        }
        if let Some((_, bar)) = thumb(view, offset as f32, most) {
            let grab = [bar[0] - 6, bar[1], bar[2] + 12, bar[3]];
            let hover = self.hit(grab, super::Own::Thumb(key));
            self.c.round_argb(bar, 2, mix(0x38ffffff, 0x80ffffff, hover));
        }
    }

    /// What is drawn from now on stays inside `at`, shapes and text both,
    /// and what is registered there is cut to it, until [`Ui::clip_end`].
    /// One may stand in another (a part that opens inside a scroll view):
    /// then only what lies in both shows.
    pub(super) fn clip_begin(&mut self, at: Rect) {
        let inner = self.clips.last().map_or(Some(at), |outer| meet(at, *outer)).unwrap_or([at[0], at[1], 0, 0]);
        if !self.clips.is_empty() {
            self.c.unclip();
        }
        self.c.clip(inner);
        self.clips.push(inner);
        self.bounds.push(inner);
    }

    /// Ends the clip begun last.
    pub(super) fn clip_end(&mut self) {
        if self.clips.pop().is_some() {
            self.bounds.pop();
            self.c.unclip();
            if let Some(outer) = self.clips.last() {
                self.c.clip(*outer);
            }
        }
    }

    /// How far down the scroll view `key` was at the last paint, and the
    /// furthest it can go (both 0 before it was ever drawn).
    pub(super) fn scrolled(&self, key: &'static str) -> (i32, i32) {
        self.t.scrolls.get(key).map_or((0, 0), |s| (s.at.value(self.now).round() as i32, s.most))
    }

    /// The scroll view `key` stands at `to` at once, its content `most` longer than its view: for
    /// one that opens with a place in sight, before its first paint has told how long it is.
    pub(super) fn scroll_put(&mut self, key: &'static str, to: i32, most: i32) {
        let most = most.max(0);
        let at = to.clamp(0, most) as f32;
        let s = self.t.scrolls.entry(key).or_default();
        (s.at, s.most, s.stick) = (Anim { from: at, to: at, start: self.now, ms: 0 }, most, false);
    }

    /// Whether the scroll view `key` keeps to its end ([`scroll_to_end`]
    /// asked for it, and neither the wheel nor the thumb has moved it away).
    pub(super) fn sticks(&self, key: &'static str) -> bool {
        self.t.scrolls.get(key).is_some_and(|s| s.stick)
    }

    /// Whether anything from `y` down `h` shows in the open scroll view (or
    /// at all): what does not need not be drawn.
    pub(super) fn visible(&self, y: i32, h: i32) -> bool {
        match self.open {
            Some((_, view, _)) => y < view[1] + view[3] && y + h > view[1],
            None => true,
        }
    }

    // ---- components ---------------------------------------------------

    /// A page's title and the line under it. Returns the area left for the
    /// page's content: [`PAGE_PAD`] in from both sides, [`HEADER_H`] down,
    /// to the area's bottom edge.
    pub(super) fn page_header(&mut self, area: Rect, title: &str, sub: &str) -> Rect {
        let [x, y, w, h] = area;
        self.c.text(title, [x + PAGE_PAD, y + 18, w - 2 * PAGE_PAD - 96, 34], 24, 600, INK, LINE);
        self.c.text(sub, [x + PAGE_PAD, y + 52, w - 2 * PAGE_PAD, 20], 13, 400, SUBTEXT, LINE);
        [x + PAGE_PAD, y + HEADER_H, w - 2 * PAGE_PAD, h - HEADER_H]
    }

    /// A card: a rounded panel a shade lighter than the page, with a thin edge.
    pub(super) fn card(&mut self, at: Rect) {
        self.c.round_argb(at, RADIUS, CARD_ARGB);
        self.c.stroke_round_argb(at, RADIUS, 1.0, CARD_EDGE_ARGB);
    }

    /// A card that says something: tinted in `tone`, with its mark on the left.
    pub(super) fn banner(&mut self, at: Rect, tone: Tone) {
        self.c.round_argb(at, RADIUS, with_alpha(tone.rgb(), 0.10));
        self.c.stroke_round_argb(at, RADIUS, 1.0, with_alpha(tone.rgb(), 0.38));
        self.c.round_argb([at[0] + 1, at[1] + 10, 3, at[3] - 20], 1, with_alpha(tone.rgb(), 1.0));
    }

    /// A state that lasts, on the page it is about (2026-12-22, one of the
    /// pop-ups' family, `ask`): a [`Ui::banner`] with the tone's mark, a title
    /// where there is one, and text of any length, which wraps. Its height.
    pub(super) fn notice(&mut self, [x, y, w]: [i32; 3], tone: Tone, title: &str, text: &str) -> i32 {
        const PAD: i32 = 13;
        const TEXT_AT: i32 = 46;
        let room = (w - TEXT_AT - 18).min(READ_W);
        // (Alone, the text is what is said: as large as a title.)
        let (size, weight, ink) = if title.is_empty() { (14, 500, INK) } else { (13, 400, SUBTEXT) };
        let title_h = if title.is_empty() { 0 } else { self.c.text_height(title, room, 14, 600) + if text.is_empty() { 0 } else { 4 } };
        let text_h = if text.is_empty() { 0 } else { self.c.text_height(text, room, size, weight) };
        let h = title_h + text_h + 2 * PAD;
        if self.visible(y, h) {
            self.banner([x, y, w, h], tone);
            let mark = match tone {
                Tone::Good => Icon::Check,
                Tone::Warn => Icon::Warning,
                Tone::Bad => Icon::Error,
                _ => Icon::Info,
            };
            if tone == Tone::Busy {
                self.dot(x + 25, y + PAD + 10, tone, true);
            } else {
                self.icon(mark, [x + 14, y + PAD, 22, 20], 14, tone.rgb());
            }
            self.c.text(title, [x + TEXT_AT, y + PAD, room, title_h], 14, 600, INK, DT_WORDBREAK);
            self.c.text(text, [x + TEXT_AT, y + PAD + title_h, room, text_h], size, weight, ink, DT_WORDBREAK);
        }
        h
    }

    /// A hairline from `x`, `w` wide.
    pub(super) fn hairline(&mut self, x: i32, y: i32, w: i32) {
        self.c.fill_rect_argb([x, y, w, 1], HAIRLINE_ARGB);
    }

    /// A section's heading over a group of rows; 34 high.
    pub(super) fn section(&mut self, x: i32, y: i32, w: i32, title: &str) -> i32 {
        if self.visible(y, 34) {
            self.c.gradient_h_argb([x, y + 13, 3, 14], 1, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
            self.c.text(title, [x + 12, y + 8, w - 12, 24], 13, 700, ROSE, LINE);
        }
        34
    }

    /// A picture of the icon font, `size` high, in the middle of `at`.
    pub(super) fn icon(&mut self, icon: Icon, at: Rect, size: i32, rgb: u32) {
        self.c.text_in(Face::Icons, icon.glyph(), at, size, 400, rgb, DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOCLIP);
    }

    /// A status dot at its middle, pulsing where `pulsing` (and always for
    /// [`Tone::Busy`]).
    pub(super) fn dot(&mut self, cx: i32, cy: i32, tone: Tone, pulsing: bool) {
        let rgb = tone.rgb();
        if pulsing || tone == Tone::Busy {
            let p = self.pulse();
            self.c.circle_f(cx as f32, cy as f32, 4.0 + 5.0 * p, with_alpha(rgb, 0.30 * (1.0 - p)));
            self.c.circle_f(cx as f32, cy as f32, 4.0, with_alpha(rgb, 0.65 + 0.35 * (1.0 - p)));
        } else {
            self.c.circle_f(cx as f32, cy as f32, 6.5, with_alpha(rgb, 0.18));
            self.c.circle_f(cx as f32, cy as f32, 4.0, with_alpha(rgb, 1.0));
        }
    }

    /// The width [`Ui::chip`] takes for `label`.
    pub(super) fn chip_w(&self, label: &str) -> i32 {
        26 + self.c.text_width(label, 13, 600) + 14
    }

    /// A chip: a coloured dot and a word, [`CHIP_H`] high. Returns its width.
    pub(super) fn chip(&mut self, x: i32, y: i32, label: &str, tone: Tone) -> i32 {
        let w = self.chip_w(label);
        if !self.visible(y, CHIP_H) {
            return w;
        }
        let at = [x, y, w, CHIP_H];
        self.c.round_argb(at, CHIP_H / 2, with_alpha(tone.rgb(), 0.10));
        self.c.stroke_round_argb(at, CHIP_H / 2, 1.0, with_alpha(tone.rgb(), 0.34));
        self.dot(x + 14, y + CHIP_H / 2, tone, false);
        let ink = if matches!(tone, Tone::Busy | Tone::Idle) { SUBTEXT } else { mix(0xff00_0000 | tone.rgb(), 0xff00_0000 | INK, 0.35) & 0x00ff_ffff };
        self.c.text(label, [x + 26, y, w - 34, CHIP_H], 13, 600, ink, LINE);
        w
    }

    /// The width [`Ui::tag`] takes for `word`.
    pub(super) fn tag_w(&self, word: &str) -> i32 {
        self.c.text_width(word, 12, 700) + 16
    }

    /// A small state word on a tinted ground ("OK", "Recommended",
    /// "Problem"), [`TAG_H`] high. Returns its width.
    pub(super) fn tag(&mut self, x: i32, y: i32, word: &str, tone: Tone) -> i32 {
        let w = self.tag_w(word);
        if self.visible(y, TAG_H) {
            self.c.round_argb([x, y, w, TAG_H], 6, with_alpha(tone.rgb(), 0.16));
            let ink = if matches!(tone, Tone::Busy | Tone::Idle) { SUBTEXT } else { tone.rgb() };
            self.c.text(word, [x, y, w, TAG_H], 12, 700, ink, LINE | DT_CENTER);
        }
        w
    }

    /// A number badge with its right edge at `right`, its middle at `cy`:
    /// nothing for 0. It pops when the number appears or changes (`key`
    /// tells the badges apart).
    pub(super) fn badge(&mut self, key: u64, right: i32, cy: i32, n: u32, tone: Tone) {
        self.badge_in(key, right, cy, n, tone.rgb(), INK_DARK);
    }

    /// [`Ui::badge`] in colours of the caller's choosing: `fill` behind the
    /// number, `ink` for it (a badge on the accent stands dark).
    pub(super) fn badge_in(&mut self, key: u64, right: i32, cy: i32, n: u32, fill: u32, ink: u32) {
        if self.changed(key, u64::from(n)) && n > 0 {
            self.t.restart(key, 0.0, self.now);
        }
        if n == 0 {
            return;
        }
        let grow = self.anim(key, 1.0, 260);
        let text = if n > 99 { "99+".to_owned() } else { n.to_string() };
        let w = (self.c.text_width(&text, 12, 700) + 12).max(20);
        let scale = 0.6 + 0.4 * ease_back(grow);
        let (sw, sh) = ((w as f32 * scale).round() as i32, (20.0 * scale).round() as i32);
        let at = [right - w + (w - sw) / 2, cy - sh / 2, sw, sh];
        self.c.round_argb(at, sh / 2, with_alpha(fill, 1.0));
        if grow > 0.5 {
            self.c.text(&text, [right - w, cy - 10, w, 20], 12, 700, ink, LINE | DT_CENTER);
        }
    }

    /// The width a button takes by itself.
    pub(super) fn button_w(&self, b: &Button) -> i32 {
        if b.look == Look::Link {
            return self.c.text_width(b.label, 13, 600) + if b.icon.is_some() { 22 } else { 0 } + 4;
        }
        (self.c.text_width(b.label, 13, 600) + if b.icon.is_some() { 24 } else { 0 } + 32).max(64)
    }

    /// A button in `at`, clickable as `hit` where it is enabled.
    pub(super) fn button(&mut self, at: Rect, b: &Button, hit: impl Into<Hit>) {
        if !self.visible(at[1], at[3]) {
            return;
        }
        let hover = match (b.enabled, b.round) {
            (false, _) => 0.0,
            (true, false) => self.hit(at, hit),
            (true, true) => self.hit_round(at, hit),
        };
        let tone = b.tone.map(Tone::rgb);
        let ink = match (b.enabled, b.look) {
            (false, _) => FAINT,
            (true, Look::Primary) => INK_DARK,
            (true, Look::Secondary) => tone.unwrap_or(INK),
            (true, Look::Quiet) => mix(0xff00_0000 | if b.active { INK } else { SUBTEXT }, 0xff00_0000 | INK, hover) & 0x00ff_ffff,
            (true, Look::Link) => mix(0xff00_0000 | ROSE, 0xff00_0000 | ROSE_HOT, hover) & 0x00ff_ffff,
        };
        let r = if b.round { at[3] / 2 } else { BUTTON_RADIUS };
        match (b.enabled, b.look) {
            (_, Look::Link) => {}
            (false, Look::Quiet) => {}
            (false, _) => {
                self.c.round_argb(at, r, 0x0cffffff);
                self.c.stroke_round_argb(at, r, 1.0, 0x14ffffff);
            }
            (true, Look::Primary) => {
                let (from, to) = (mix(0xff00_0000 | ROSE_BRIGHT, 0xff00_0000 | ROSE_HOT, hover), mix(0xff00_0000 | ORANGE, 0xff00_0000 | ORANGE_HOT, hover));
                self.c.gradient_h_argb(at, r, from, to);
                self.c.stroke_round_argb(at, r, 1.0, mix(0x30ffffff, 0x80ffffff, hover));
            }
            (true, Look::Secondary) => match tone {
                Some(rgb) => {
                    self.c.round_argb(at, r, with_alpha(rgb, 0.12 + 0.10 * hover));
                    self.c.stroke_round_argb(at, r, 1.0, with_alpha(rgb, 0.50 + 0.30 * hover));
                }
                None if b.active => {
                    self.c.round_argb(at, r, with_alpha(ROSE, 0.20 + 0.08 * hover));
                    self.c.stroke_round_argb(at, r, 1.0, with_alpha(ROSE, 0.60));
                }
                None => {
                    self.c.round_argb(at, r, mix(0x16ffffff, 0x2affffff, hover));
                    self.c.stroke_round_argb(at, r, 1.0, mix(0x2cffffff, 0x50ffffff, hover));
                }
            },
            (true, Look::Quiet) => {
                let rest = if b.active { with_alpha(ROSE, 0.18) } else { 0x00ffffff };
                let over = if b.active { with_alpha(ROSE, 0.28) } else { 0x18ffffff };
                self.c.round_argb(at, r, mix(rest, over, hover));
                if b.active {
                    self.c.stroke_round_argb(at, r, 1.0, with_alpha(ROSE, 0.55));
                }
            }
        }
        let text_w = self.c.text_width(b.label, 13, 600);
        let icon_w = if b.icon.is_some() { 24 } else { 0 };
        let pad = if b.look == Look::Link { 0 } else { 10 };
        let room = (at[2] - 2 * pad).max(0);
        let all = (text_w + icon_w).min(room);
        let x = at[0] + pad + (room - all) / 2;
        if let Some(icon) = b.icon {
            self.icon(icon, [x, at[1], 16, at[3]], 15, ink);
        }
        self.c.text(b.label, [x + icon_w, at[1] - 1, all - icon_w + 2, at[3]], 13, 600, ink, LINE);
        if b.look == Look::Link && b.enabled && hover > 0.05 {
            let y = at[1] + at[3] / 2 + 9;
            self.c.fill_rect_argb([x + icon_w, y, text_w, 1], with_alpha(ROSE_HOT, hover));
        }
    }

    /// A button as wide as its text, [`BUTTON_H`] high, its right edge at
    /// `right` and its top at `y`. Returns its left edge, less a gap of 8:
    /// where the next one to its left ends.
    pub(super) fn button_right(&mut self, right: i32, y: i32, b: &Button, hit: impl Into<Hit>) -> i32 {
        let w = self.button_w(b);
        self.button([right - w, y, w, BUTTON_H], b, hit);
        right - w - 8
    }

    /// A switch in `at` ([`SWITCH_W`] by [`SWITCH_H`]): its knob slides.
    pub(super) fn switch(&mut self, at: Rect, on: bool, enabled: bool, hit: impl Into<Hit>) {
        if !self.visible(at[1], at[3]) {
            return;
        }
        let hit = hit.into();
        let hover = if enabled { self.hit_round(at, hit) } else { 0.0 };
        let slide = self.anim(key_of("switch", hit), if on { 1.0 } else { 0.0 }, SWITCH_MS);
        let r = at[3] / 2;
        if enabled {
            self.c.round_argb(at, r, mix(0x26ffffff, 0x36ffffff, hover));
            self.c.stroke_round_argb(at, r, 1.0, 0x48ffffff);
            if slide > 0.01 {
                self.c.gradient_h_argb(at, r, with_alpha(ROSE_BRIGHT, slide), with_alpha(ORANGE, slide));
            }
        } else {
            self.c.round_argb(at, r, 0x12ffffff);
            self.c.stroke_round_argb(at, r, 1.0, 0x20ffffff);
        }
        let cx = at[0] as f32 + r as f32 + (at[2] - 2 * r) as f32 * if enabled { slide } else { 0.0 };
        let knob = if enabled { mix(0xffd9cfe6, 0xffffffff, slide.max(hover)) } else { 0xff5f5370 };
        self.c.circle_f(cx, at[1] as f32 + r as f32, r as f32 - 3.5, knob);
    }

    /// The width [`Ui::segmented`] takes for `options` by itself.
    pub(super) fn segmented_w(&self, options: &[&str]) -> i32 {
        options.iter().map(|o| self.c.text_width(o, 13, 600) + 28).sum::<i32>() + 6
    }

    /// Where each of `options` stands in [`Ui::segmented`]'s place `at`.
    pub(super) fn segments(&self, at: Rect, options: &[&str]) -> Vec<Rect> {
        let natural: Vec<i32> = options.iter().map(|o| self.c.text_width(o, 13, 600) + 28).collect();
        let spare = (at[2] - 6 - natural.iter().sum::<i32>()) / options.len().max(1) as i32;
        let mut x = at[0] + 3;
        let mut places = Vec::with_capacity(options.len());
        for w in &natural {
            places.push([x, at[1] + 3, w + spare, at[3] - 6]);
            x += w + spare;
        }
        places
    }

    /// A choice of a few, side by side in `at` ([`CHOICE_H`] high), its ends
    /// and each option's round; the one chosen is filled, and the fill slides
    /// when another is chosen. `hit_of` gives each option's region. A `chosen`
    /// past the last fills none.
    pub(super) fn segmented(&mut self, at: Rect, options: &[&str], chosen: usize, enabled: bool, hit_of: impl Fn(usize) -> Hit) {
        if options.is_empty() || !self.visible(at[1], at[3]) {
            return;
        }
        let r = at[3] / 2;
        self.c.round_argb(at, r, 0x12ffffff);
        self.c.stroke_round_argb(at, r, 1.0, 0x22ffffff);
        let places = self.segments(at, options);
        let filled = chosen.min(options.len() - 1);
        let id = key_of("choice", hit_of(0));
        let px_ = self.anim(id, places[filled][0] as f32, SWITCH_MS);
        let pw = self.anim(id ^ 1, places[filled][2] as f32, SWITCH_MS);
        let pill = [px_.round() as i32, places[filled][1], pw.round() as i32, places[filled][3]];
        if filled != chosen {
            // (None of them: a saved profile beside the presets.)
        } else if enabled {
            self.c.gradient_h_argb(pill, r - 3, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
        } else {
            self.c.round_argb(pill, r - 3, 0x1cffffff);
        }
        for (n, (option, place)) in options.iter().zip(&places).enumerate() {
            let hover = if enabled && n != chosen { self.hit_round(*place, hit_of(n)) } else { 0.0 };
            let ink = match (enabled, n == chosen) {
                (true, true) => INK_DARK,
                (true, false) => mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, hover) & 0x00ff_ffff,
                (false, true) => DIM,
                (false, false) => FAINT,
            };
            if hover > 0.01 {
                self.c.round_argb(*place, r - 3, with_alpha(0xffffff, 0.08 * hover));
            }
            self.c.text(option, [place[0], place[1] - 1, place[2], place[3]], 13, 600, ink, LINE | DT_CENTER);
        }
    }

    /// A choice of many: the one shown between two arrows, in `at`
    /// ([`CHOICE_H`] high), round as [`Ui::segmented`]. `back` and `forward`
    /// are the arrows' regions.
    pub(super) fn stepper(&mut self, at: Rect, value: &str, enabled: bool, back: impl Into<Hit>, forward: impl Into<Hit>) {
        if !self.visible(at[1], at[3]) {
            return;
        }
        self.c.round_argb(at, at[3] / 2, 0x12ffffff);
        self.c.stroke_round_argb(at, at[3] / 2, 1.0, 0x22ffffff);
        let side = at[3] - 6;
        let arrows = [([at[0] + 3, at[1] + 3, side, side], Icon::Left, back.into()), ([at[0] + at[2] - 3 - side, at[1] + 3, side, side], Icon::Right, forward.into())];
        for (place, icon, hit) in arrows {
            let hover = if enabled { self.hit_round(place, hit) } else { 0.0 };
            self.c.round_argb(place, side / 2, mix(0x14ffffff, 0x30ffffff, hover));
            let ink = if enabled { mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, hover) & 0x00ff_ffff } else { FAINT };
            self.icon(icon, place, 11, ink);
        }
        let ink = if enabled { INK } else { FAINT };
        self.c.text(value, [at[0] + side + 8, at[1] - 1, at[2] - 2 * side - 16, at[3]], 13, 600, ink, LINE | DT_CENTER);
        #[cfg(test)]
        STEPPED.with_borrow_mut(|all| all.push((at, value.to_owned())));
    }

    /// A progress bar in `at`: `ratio` of it filled (0.0 to 1.0), or a
    /// moving piece where it is not known; teal once `done`. A sheen moves
    /// over the filled part while it is not done.
    pub(super) fn progress(&mut self, at: Rect, ratio: Option<f32>, done: bool) {
        let r = at[3] / 2;
        self.c.round_argb(at, r, 0x20ffffff);
        let period = 1600;
        let phase = if self.t.instant { 0.35 } else { (self.now % period) as f32 / period as f32 };
        let fill = match ratio {
            Some(ratio) => [at[0], at[1], ((at[2] as f32 * ratio.clamp(0.0, 1.0)).round() as i32).clamp(at[3].min(at[2]), at[2]), at[3]],
            None => {
                let w = (at[2] / 4).max(40).min(at[2]);
                [at[0] + ((at[2] - w) as f32 * (0.5 - 0.5 * (phase * std::f32::consts::TAU).cos())).round() as i32, at[1], w, at[3]]
            }
        };
        if done {
            self.c.round_argb(fill, r, with_alpha(TEAL, 1.0));
            return;
        }
        self.c.gradient_h_argb(fill, r, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
        if ratio.is_some() && fill[2] > 48 {
            // The sheen: a soft light band that crosses the filled part.
            // (Since 2026-12-12 afternoon: drawn inside the filled
            // part's own rounded shape, where it was only cut top and bottom
            // and showed past both ends, and placed at fractions of a pixel
            // at about 60 frames a second, `Ui::ambient`, where it stepped
            // at the slow tick.)
            let band = SHEEN_BAND as f32;
            let middle = fill[0] as f32 - band / 2.0 + (fill[2] as f32 + band) * phase;
            self.c.sheen(fill, r, middle, band, 0x50ffffff);
        }
        self.watched();
    }

    /// The width a row's text has in a row `w` wide, its text's height, its
    /// note's, and the row's own.
    fn row_sizes(&self, w: i32, row: &Row) -> (i32, i32, i32, i32) {
        let lead = if row.dot.is_some() { 22 } else { 0 };
        let text_w = (w - lead - row.right - if row.right > 0 { 24 } else { 0 }).max(80);
        let text_h = self.c.text_height(row.text, text_w.min(READ_W), 13, 400);
        let note_h = if row.note.is_empty() { 0 } else { 20 };
        (text_w, text_h, note_h, (14 + 22 + if text_h > 0 { text_h + 2 } else { 0 } + note_h + 14).max(58))
    }

    /// How high [`Ui::row`] comes out for `row` in `w`, before it is drawn
    /// (to put something behind it first).
    pub(super) fn row_h(&self, w: i32, row: &Row) -> i32 {
        self.row_sizes(w, row).3
    }

    /// A row at `x`, `y`, `w` wide: draws its dot, name, tag, explanation
    /// and note, and a hairline under it; returns how high it came out and
    /// where its controls go.
    pub(super) fn row(&mut self, x: i32, y: i32, w: i32, row: &Row) -> Placed {
        let lead = if row.dot.is_some() { 22 } else { 0 };
        let (text_w, text_h, note_h, h) = self.row_sizes(w, row);
        let placed = Placed { h, right: [x + w - row.right, y, row.right, h], left: [x, y, w - row.right, h] };
        if !self.visible(y, h) {
            return placed;
        }
        let (name_ink, text_ink) = if row.enabled { (INK, SUBTEXT) } else { (FAINT, FAINT) };
        // (A row of a single line stands in the middle of its height.)
        let top = y + if text_h == 0 && note_h == 0 { (h - 22) / 2 } else { 14 };
        if let Some((tone, pulsing)) = row.dot {
            self.dot(x + 7, top + 11, tone, pulsing);
        }
        let name_w = self.c.text_width(row.name, 14, 600).min(text_w);
        self.c.text(row.name, [x + lead, top, name_w + 2, 22], 14, 600, name_ink, LINE);
        let mut after = x + lead + name_w + 10;
        if let Some((word, tone)) = row.tag {
            after += self.tag(after, top + 1, word, tone) + 8;
        }
        if let Some(open) = row.chevron {
            self.icon(if open { Icon::Up } else { Icon::Down }, [after - 2, top + 1, 16, 20], 9, DIM);
        }
        if text_h > 0 {
            self.c.text(row.text, [x + lead, top + 24, text_w.min(READ_W), text_h], 13, 400, text_ink, DT_WORDBREAK);
        }
        if note_h > 0 {
            self.c.mono(row.note, [x + lead, top + 24 + if text_h > 0 { text_h + 2 } else { 0 }, text_w, 18], 12, DIM, LINE);
        }
        if row.line {
            self.hairline(x, y + h - 1, w);
        }
        placed
    }

    /// A friendly word where there is nothing to show yet: a picture, a
    /// title and a line, in the middle of a card in `at`.
    pub(super) fn empty(&mut self, at: Rect, icon: Icon, title: &str, text: &str) {
        self.card(at);
        let [x, y, w, h] = at;
        let text_w = (w - 96).min(520);
        let text_h = self.c.text_height(text, text_w, 14, 400);
        let all = 64 + 16 + 26 + 6 + text_h;
        let top = y + (h - all) / 2;
        let cx = x + w / 2;
        self.c.circle_f(cx as f32, top as f32 + 32.0, 32.0, with_alpha(ROSE, 0.12));
        self.c.ring_f(cx as f32, top as f32 + 32.0, 32.0, 1.0, with_alpha(ROSE, 0.35));
        self.icon(icon, [cx - 32, top, 64, 64], 24, ROSE);
        self.c.text(title, [x + 24, top + 80, w - 48, 26], 16, 600, INK, LINE | DT_CENTER);
        self.c.text(text, [x + (w - text_w) / 2, top + 112, text_w, text_h], 14, 400, SUBTEXT, DT_WORDBREAK | DT_CENTER);
    }

    /// A sheet of the colour `rgb` over `at`, `alpha` of it (0.0 to 1.0):
    /// how text, which has no alpha of its own, fades in or out.
    pub(super) fn sheet(&mut self, at: Rect, rgb: u32, alpha: f32) {
        if alpha > 0.004 {
            self.c.fill_rect_argb(at, with_alpha(rgb, alpha));
        }
    }
}

/// Puts `text` on the clipboard (the Console page's Copy). Whether it was put.
// (For the pages.)
#[allow(dead_code)]
pub(super) fn copy_text(window: HWND, text: &str) -> bool {
    const CF_UNICODETEXT: u32 = 13;
    on_clipboard(window, CF_UNICODETEXT, &text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>())
}

/// The file `path` on the clipboard, as File Explorer's Copy puts it there:
/// Ctrl+V in a chat sends the file itself (2026-12-26, for a problem's
/// report). Whether it is there now.
pub(super) fn copy_file(window: HWND, path: &std::path::Path) -> bool {
    const CF_HDROP: u32 = 15;
    on_clipboard(window, CF_HDROP, &dropped_file(path))
}

/// Windows' DROPFILES with one file: where the names begin (after these 20
/// bytes), no point, wide letters; then the name and the list's end.
fn dropped_file(path: &std::path::Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    let head = [20u32, 0, 0, 0, 1].into_iter().flat_map(u32::to_le_bytes);
    head.chain(path.as_os_str().encode_wide().chain([0, 0]).flat_map(u16::to_le_bytes)).collect()
}

/// The text on the clipboard, or nothing where it has none.
pub(super) fn pasted_text(window: HWND) -> Option<String> {
    use std::ffi::c_void;
    use std::ptr::null_mut;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(owner: HWND) -> i32;
        fn GetClipboardData(format: u32) -> *mut c_void;
        fn CloseClipboard() -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalLock(memory: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(memory: *mut c_void) -> i32;
        fn GlobalSize(memory: *mut c_void) -> usize;
    }
    const CF_UNICODETEXT: u32 = 13;
    // SAFETY: the clipboard is opened for our window and closed again; its
    // memory is read while it is locked, no further than its size, and stays
    // the clipboard's.
    unsafe {
        if OpenClipboard(window) == 0 {
            return None;
        }
        let memory = GetClipboardData(CF_UNICODETEXT);
        let from = if memory.is_null() { null_mut() } else { GlobalLock(memory).cast::<u16>() };
        let text = (!from.is_null()).then(|| {
            let units = std::slice::from_raw_parts(from, (GlobalSize(memory) / 2).min(1 << 16));
            let text = String::from_utf16_lossy(units.split(|&u| u == 0).next().unwrap_or_default());
            GlobalUnlock(memory);
            text
        });
        CloseClipboard();
        text
    }
}

/// `bytes` on the clipboard as `format`. Whether they are there now.
fn on_clipboard(window: HWND, format: u32, bytes: &[u8]) -> bool {
    use std::ffi::c_void;
    // The clipboard's and the global heap's functions, by hand: the
    // `windows-sys` features that hold them are not turned on for this
    // program, and they are five.
    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(owner: HWND) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, data: *mut c_void) -> *mut c_void;
        fn CloseClipboard() -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(memory: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(memory: *mut c_void) -> i32;
        fn GlobalFree(memory: *mut c_void) -> *mut c_void;
    }
    const GMEM_MOVEABLE: u32 = 2;
    // SAFETY: the clipboard is opened for our window and closed again; the
    // memory is ours until the clipboard takes it, and freed where it does not.
    unsafe {
        if OpenClipboard(window) == 0 {
            return false;
        }
        EmptyClipboard();
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        let mut put = false;
        if !memory.is_null() {
            let to = GlobalLock(memory).cast::<u8>();
            if !to.is_null() {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len());
                GlobalUnlock(memory);
                put = !SetClipboardData(format, memory).is_null();
            }
            if !put {
                GlobalFree(memory);
            }
        }
        CloseClipboard();
        put
    }
}

/// Every component on one sheet, for the pictures (tests only): what the
/// kit looks like, in every state.
#[cfg(test)]
pub(super) fn gallery(ui: &mut Ui, area: Rect) {
    let [x, y, w, _] = ui.page_header([area[0], area[1], area[2], area[3]], "The kit", "Every component, in every state.");
    // Buttons.
    let mut right = x + w;
    for (n, b) in [
        Button::primary("Primary").icon(Icon::Check),
        Button::secondary("Secondary").icon(Icon::Refresh),
        Button::secondary("Recommended").tone(Tone::Warn),
        Button::secondary("Active").active(true),
        Button::quiet("Quiet").icon(Icon::Folder),
        Button::quiet("Quiet on").active(true),
        Button::link("Link"),
        Button::primary("Off").enabled(false),
        Button::secondary("Off").enabled(false),
    ]
    .iter()
    .enumerate()
    {
        right = ui.button_right(right, y - 60, b, 100 + n as u32);
    }
    // Chips, tags, dots and badges.
    let mut cx = x;
    for (label, tone) in [("Ready", Tone::Good), ("Recommended", Tone::Warn), ("Missing", Tone::Bad), ("Checking", Tone::Busy), ("Built in", Tone::Idle), ("New", Tone::Accent)] {
        cx += ui.chip(cx, y, label, tone) + 8;
    }
    for (word, tone) in [("OK", Tone::Good), ("Recommended", Tone::Warn), ("Problem", Tone::Bad), ("Optional", Tone::Idle)] {
        cx += ui.tag(cx, y + 3, word, tone) + 8;
    }
    for (n, (count, tone)) in [(3, Tone::Warn), (12, Tone::Bad), (120, Tone::Accent)].into_iter().enumerate() {
        cx += 40;
        ui.badge(key("gallery.badge", n as u64), cx, y + 13, count, tone);
    }
    // Switches, a segmented choice, a stepper, progress bars.
    let cy = y + 44;
    ui.switch([x, cy + 5, SWITCH_W, SWITCH_H], true, true, 200u32);
    ui.switch([x + 56, cy + 5, SWITCH_W, SWITCH_H], false, true, 201u32);
    ui.switch([x + 112, cy + 5, SWITCH_W, SWITCH_H], false, false, 202u32);
    let options = ["Off", "2x", "3x", "4x"];
    let sw = ui.segmented_w(&options);
    ui.segmented([x + 176, cy, sw, CHOICE_H], &options, 1, true, |n| Hit::Page(210 + n as u32));
    ui.segmented([x + 190 + sw, cy, sw, CHOICE_H], &options, 2, false, |n| Hit::Page(220 + n as u32));
    ui.stepper([x + 210 + 2 * sw, cy, 250, CHOICE_H], "DLSS Balanced (1270p to 4K)", true, 230u32, 231u32);
    ui.progress([x, cy + 50, 260, 8], Some(0.64), false);
    ui.progress([x + 280, cy + 50, 260, 8], Some(1.0), true);
    ui.progress([x + 560, cy + 50, 260, 8], None, false);
    // Icons.
    let icons = [
        Icon::Home, Icon::Shield, Icon::Settings, Icon::Info, Icon::Layers, Icon::Terminal, Icon::Play, Icon::Check, Icon::Refresh, Icon::Folder, Icon::Add,
        Icon::Copy, Icon::Delete, Icon::Link, Icon::Chat, Icon::Code, Icon::Warning, Icon::Error, Icon::Left, Icon::Right, Icon::Up, Icon::Down, Icon::Minimize,
        Icon::Close, Icon::Repair, Icon::Admin, Icon::Keyboard, Icon::Game, Icon::Heart, Icon::Globe, Icon::Sync, Icon::Pc, Icon::Screen, Icon::Bulb, Icon::People,
        Icon::Open, Icon::Edit, Icon::Bolt, Icon::Help, Icon::Page, Icon::Clock, Icon::Cancel,
    ];
    for (n, icon) in icons.into_iter().enumerate() {
        ui.icon(icon, [x + 26 * n as i32, cy + 70, 24, 24], 16, SUBTEXT);
    }
    // Rows in a scroll view, and an empty state beside them.
    let top = cy + 104;
    let list = [x, top, 640, area[1] + area[3] - top - 110];
    ui.card([list[0] - 12, list[1] - 8, list[2] + 24, list[3] + 16]);
    let from = ui.scroll_begin("gallery", list);
    let mut at = from;
    at += ui.section(x, at, list[2] - 16, "A section");
    let rows = [
        Row::new("Graphics driver").text("Version 32.0.15.9597, from October 2026.").dot(Tone::Good, false).tag("OK", Tone::Good),
        Row::new("Windows page file").text("It is smaller than the game needs: let Windows manage its size, or the game may close when memory runs short.").dot(Tone::Warn, false).tag("Recommended", Tone::Warn).right(150),
        Row::new("NVIDIA DLSS 310.9").text("Sharper upscaling on RTX cards.").note("dlss\\nvngx_dlss.dll").dot(Tone::Bad, false).tag("Missing", Tone::Bad).right(250),
        Row::new("Being looked at").dot(Tone::Busy, true),
        Row::new("Frame generation").text("Extra frames between the game's own.").chevron(false).right(170),
        Row::new("Not on this card").text("Greyed where it cannot be used.").enabled(false).right(60),
    ];
    for (n, row) in rows.iter().enumerate() {
        let placed = ui.row(x, at, list[2] - 16, row);
        match n {
            1 => ui.button(centred(placed.right, 130, BUTTON_H), &Button::secondary("Fix").tone(Tone::Warn).icon(Icon::Repair), 300u32),
            2 => {
                let left = ui.button_right(placed.right[0] + placed.right[2], placed.right[1] + (placed.h - BUTTON_H) / 2, &Button::quiet("Open folder").icon(Icon::Folder), 301u32);
                ui.button_right(left, placed.right[1] + (placed.h - BUTTON_H) / 2, &Button::secondary("Add files..."), 302u32);
            }
            4 => ui.segmented(centred(placed.right, 170, CHOICE_H), &["Off", "2x", "3x"], 1, true, |n| Hit::Page(310 + n as u32)),
            5 => ui.switch(centred(placed.right, SWITCH_W, SWITCH_H), false, false, 320u32),
            _ => {}
        }
        at += placed.h;
    }
    ui.scroll_end(at - from + 240);
    ui.empty([x + 668, top - 8, w - 668, list[3] + 16], Icon::Terminal, "Nothing here yet", "A friendly line where there is nothing to show.");
    ui.banner([x, area[1] + area[3] - 84, w, 56], Tone::Warn);
    ui.c.text("A banner: a card that says something.", [x + 20, area[1] + area[3] - 84, w - 40, 56], 14, 600, INK, LINE);
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Ease-out starts fast and lands exactly; the pop goes past 1 and comes back.
    #[test]
    fn easing_starts_fast_and_lands() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert!(ease_out(0.5) > 0.8, "{}", ease_out(0.5));
        assert!(ease_out(0.25) < ease_out(0.5) && ease_out(0.5) < ease_out(0.75));
        assert_eq!(ease_out(7.0), 1.0);
        assert_eq!(ease_out(-1.0), 0.0);
        assert!((ease_back(1.0) - 1.0).abs() < 1e-5 && ease_back(0.0).abs() < 1e-5);
        assert!(ease_back(0.7) > 1.0, "the pop overshoots: {}", ease_back(0.7));
    }

    /// Paints of `tables` at the times `at`, each asking for `key` on its way
    /// to `target` over `ms`: the values seen, and what the window's timer
    /// was told after each paint. (No drawing: a canvas over nothing.)
    fn paints(tables: &mut Tables, key: u64, target: f32, ms: u32, at: impl IntoIterator<Item = u64>) -> Vec<(f32, Motion)> {
        let c = Canvas::new(std::ptr::null_mut(), std::ptr::null_mut());
        at.into_iter()
            .map(|now| {
                let mut ui = Ui::new(&c, tables, now);
                let value = ui.anim(key, target, ms);
                ui.finish();
                (value, tables.motion())
            })
            .collect()
    }

    /// A progress bar's fill glides: at its first ratio at once, then towards
    /// each new one frame by frame at about 60 frames a second, never back
    /// for a fall however large (since 2026-12-22: a count that starts over
    /// is waited for), from the start again only for a new job, and the
    /// timer stops once it is there. With Windows' animations off it jumps.
    #[test]
    fn a_progress_fill_glides_to_each_ratio() {
        let c = Canvas::new(std::ptr::null_mut(), std::ptr::null_mut());
        let mut t = Tables::default();
        let bar = key("glide-test", 1);
        let paint = |t: &mut Tables, count: f32, now: u64| {
            let mut ui = Ui::new(&c, t, now);
            let value = ui.glide(bar, Fed { step: 1, steps: 1, count: Some(count), left: None }).shown;
            ui.finish();
            (value, t.motion())
        };
        assert_eq!(paint(&mut t, 0.2, 1_000), (0.2, Motion::Still), "first seen: at once");
        let mut seen = vec![];
        for n in 0..=250 {
            seen.push(paint(&mut t, 0.6, 1_016 + n * 16));
        }
        assert!(seen[0].0 > 0.2 && seen[0].0 < 0.3 && seen[0].1 == Motion::Steady, "on its way: {seen:?}");
        assert!(seen.windows(2).all(|w| w[1].0 >= w[0].0 && w[1].0 <= 0.6), "never back, never past: {seen:?}");
        assert_eq!(*seen.last().unwrap(), (0.6, Motion::Still), "there, and the timer stops");
        assert_eq!(paint(&mut t, 0.55, 6_000).0, 0.6, "a small fall: held");
        assert_eq!(paint(&mut t, 0.05, 6_016), (0.6, Motion::Still), "a count that starts over: held too");
        t.instant = true;
        assert_eq!(paint(&mut t, 0.9, 6_032), (0.9, Motion::Still), "reduced motion: a jump");
        assert_eq!(paint(&mut t, 0.3, 6_048), (0.9, Motion::Still), "and never back either");
        // The job over, its bar gone: the next job's starts afresh.
        t.instant = false;
        let mut ui = Ui::new(&c, &mut t, 7_000);
        ui.glide_end(bar);
        ui.finish();
        assert_eq!(paint(&mut t, 0.05, 7_016), (0.05, Motion::Still), "a new job: from its start");
    }

    /// What a job's bar shows at paints 16 ms apart while the job says each
    /// of `says` for a second, from `g` on: each paint's time and fill, and
    /// the bar at the end.
    fn job(mut g: Option<Glide>, says: &[Fed], from: u64) -> (Vec<(u64, f32)>, Option<Glide>) {
        let mut shown = vec![];
        for (second, fed) in says.iter().enumerate() {
            for frame in 0..62 {
                let now = from + second as u64 * 1_000 + frame * 16;
                let next = glide_step(g, *fed, now);
                shown.push((now, next.shown));
                g = Some(next);
            }
        }
        (shown, g)
    }

    /// A job's bar (2026-12-22: it must never jump, never go back
    /// and reach its end only when the work is done). A Play on cmac as the
    /// launcher feeds it: the shader step counted to its end, the pipelines'
    /// pass first without a count, then counted, a second pass counting from
    /// nothing again, the driver cache step (the pipelines' count over again,
    /// at its end from the start, while it still works), and "Starting the
    /// game" (one step of one, no count). Then a job whose last step really
    /// counts to its end: full then, and not before.
    #[test]
    fn a_jobs_bar_never_goes_back_and_is_full_only_when_done() {
        let fed = |step: usize, steps: usize, count: Option<f32>| Fed { step, steps, count, left: None };
        let tenths = |step: usize, steps: usize, to: u32| (0..=to).map(move |n| Fed { step, steps, count: Some(n as f32 / 10.0), left: None });
        let mut says = vec![fed(1, 3, None)];
        says.extend(tenths(1, 3, 10));
        let shaders = says.len();
        says.push(fed(2, 3, None));
        says.extend(tenths(2, 3, 6));
        let first_pass = says.len();
        says.extend(tenths(2, 3, 5));
        let recount = says.len();
        says.extend(tenths(2, 3, 10).skip(6));
        let pipelines = says.len();
        says.extend((0..8).map(|_| fed(3, 3, Some(1.0))));
        let flush = says.len();
        says.extend((0..3).map(|_| fed(1, 1, None)));
        let (shown, last) = job(None, &says, 10_000);
        assert_eq!(shown[0].1, 0.0, "nothing counted: nothing shown");
        assert!(shown.windows(2).all(|w| w[1].1 >= w[0].1), "never back: {shown:?}");
        let most = |ms: u64| ms as f32 / GLIDE_WHOLE_MS + 1e-6;
        assert!(shown.windows(2).all(|w| w[1].1 - w[0].1 <= most(w[1].0 - w[0].0)), "never a jump: {shown:?}");
        assert!(shown.iter().all(|&(_, s)| s <= GLIDE_ALMOST), "never full while the job still works: {shown:?}");
        // Where it stands at the end of each part (62 paints for each thing said).
        let at = |said: usize| shown[said * 62 - 1].1;
        assert!((at(shaders) - 1.0 / 3.0).abs() < 0.01, "the shaders done: a third, {}", at(shaders));
        assert!((at(first_pass) - (1.0 + 0.6) / 3.0).abs() < 0.01, "the first pass: {}", at(first_pass));
        assert!((at(recount) - at(first_pass)).abs() < 0.01, "the second pass counts again: waited for, {}", at(recount));
        assert!((at(pipelines) - 2.0 / 3.0).abs() < 0.01, "the pipelines done: two thirds, {}", at(pipelines));
        assert_eq!(at(flush), GLIDE_ALMOST, "the driver cache step: all counted, not done");
        let last = last.unwrap();
        assert_eq!((last.shown, last.done(), last.stands()), (GLIDE_ALMOST, false, Stands::NoCount), "starting the game: held, not full");
        // It says how long it has stood (since the job's last word) and why,
        // and nothing while it is on its way.
        assert!(last.still(shown.last().unwrap().0) >= 2_000, "{last:?}");
        let (_, moving) = job(None, &[fed(1, 2, Some(0.1)), fed(1, 2, Some(0.9))], 0);
        assert_eq!((moving.unwrap().still(60_000), moving.unwrap().stands()), (0, Stands::Quiet), "on its way: not standing");
        let (_, waiting) = job(None, &says[..recount], 10_000);
        let waiting = waiting.unwrap();
        assert_eq!(waiting.stands(), Stands::Behind, "the second pass: its count is under the bar");
        assert!(waiting.still(10_000 + recount as u64 * 1_000) >= 5_000, "{waiting:?}");
        let (_, saving) = job(None, &says[..flush], 10_000);
        assert_eq!(saving.unwrap().stands(), Stands::NoCount, "the driver cache step: no count of its own");

        // Two counted steps: full only once the last one's count is at its end.
        let mut ends = vec![fed(1, 2, Some(0.5)), fed(1, 2, Some(1.0)), fed(2, 2, Some(0.4))];
        let counted = ends.len();
        ends.extend((0..5).map(|_| fed(2, 2, Some(1.0))));
        let (shown, last) = job(None, &ends, 50_000);
        assert!(shown[..counted * 62].iter().all(|&(_, s)| s <= 0.7 + 1e-6), "its last step under way: {shown:?}");
        assert!(shown.windows(2).all(|w| w[1].1 >= w[0].1 && w[1].1 - w[0].1 <= most(w[1].0 - w[0].0)), "{shown:?}");
        assert!(last.unwrap().done() && shown.last().unwrap().1 == 1.0, "done: full");
        // A last step first seen at its end never says done by itself.
        let (shown, last) = job(None, &[fed(1, 2, Some(1.0)), fed(2, 2, Some(1.0)), fed(2, 2, Some(1.0)), fed(2, 2, Some(1.0)), fed(2, 2, Some(1.0)), fed(2, 2, Some(1.0))], 90_000);
        assert!(!last.unwrap().done() && shown.last().unwrap().1 == GLIDE_ALMOST, "{shown:?}");
    }

    /// A job that knows its time left (2026-12-23): the bar moves at every
    /// paint, through the silences too, never back and never by a jump, and is
    /// near its end when the time is over; a time that turns out longer only
    /// slows it.
    #[test]
    fn a_jobs_bar_goes_by_the_time_left_where_it_is_known() {
        // A minute's job that says nothing of its steps for its first half, then
        // finds at 40 s that it has 40 s more, not 20.
        let left = |s: f32| if s < 40.0 { 60.0 - s } else { 80.0 - s };
        let (mut g, mut shown) = (None, vec![]);
        for paint in 0..5_000u64 {
            let s = paint as f32 * 0.016;
            let count = (s > 30.0).then_some(0.5);
            let next = glide_step(g, Fed { step: 1, steps: 3, count, left: Some(left(s).max(1.0)) }, 5_000 + paint * 16);
            assert_eq!(next.still(5_000 + paint * 16), 0, "never standing");
            shown.push(next.shown);
            g = Some(next);
        }
        assert_eq!(shown[0], 0.0);
        let most = shown.windows(2).map(|w| w[1] - w[0]).fold(0.0, f32::max);
        assert!(shown.windows(2).all(|w| w[1] > w[0] || w[1] == GLIDE_ALMOST) && most < 0.002, "moving, no jump: {most}");
        let at = |s: usize| shown[s * 1_000 / 16];
        assert!((at(30) - 0.5).abs() < 0.02, "half the time, half the bar: {}", at(30));
        assert!(at(60) > at(40) && at(60) < 0.9 && at(79) > 0.95, "{} {} {}", at(40), at(60), at(79));
        assert!(!g.unwrap().done(), "full is for work that is done");
    }

    /// The motion timing through a paint (2026-12-10, the launcher rework's
    /// polish): a value first asked for is at its target and nothing moves;
    /// once its target changes it eases there, the timer ticking every frame,
    /// lands on it exactly when its time is over, and the timer stops. The
    /// page's open animation (`switch_page`: its value back to 0, then on to
    /// 1 over `PAGE_MS`) finishes the same way, frame by frame without going
    /// back. With Windows' animations off everything is at once.
    #[test]
    fn an_animation_ends_at_its_target_and_the_open_one_finishes() {
        let mut t = Tables::default();
        let hover = key("hover-test", 1);
        assert_eq!(paints(&mut t, hover, 0.0, HOVER_MS, [1_000]), [(0.0, Motion::Still)]);
        let ms = u64::from(HOVER_MS);
        let seen = paints(&mut t, hover, 1.0, HOVER_MS, [2_000, 2_000 + ms / 2, 2_000 + ms, 2_000 + ms * 3]);
        assert_eq!(seen[0], (0.0, Motion::Fast), "on its way from where it was");
        assert!(seen[1].0 > 0.5 && seen[1].0 < 1.0 && seen[1].1 == Motion::Fast, "eased out: past half at half time, {seen:?}");
        assert_eq!(seen[2], (1.0, Motion::Still), "at its target when its time is over, and the timer stops");
        assert_eq!(seen[3], (1.0, Motion::Still));

        // The page opening: from 0, every 15 ms frame, to 1 at PAGE_MS.
        let page = super::super::page_key();
        t.restart(page, 0.0, 10_000);
        let frames: Vec<u64> = (0..=u64::from(PAGE_MS) / 15 + 1).map(|n| 10_000 + n * 15).collect();
        let seen = paints(&mut t, page, 1.0, PAGE_MS, frames.iter().copied());
        assert_eq!(seen[0].0, 0.0, "it opens from where it was set back to");
        assert!(seen.windows(2).all(|w| w[1].0 >= w[0].0 && (0.0..=1.0).contains(&w[1].0)), "never back, never past: {seen:?}");
        let done = frames.iter().position(|&f| f >= 10_000 + u64::from(PAGE_MS)).expect("a frame at its end");
        assert!(seen[..done].iter().all(|(v, m)| *v < 1.0 && *m == Motion::Fast), "moving until its time: {seen:?}");
        assert!(seen[done..].iter().all(|s| *s == (1.0, Motion::Still)), "open, and the timer stops: {seen:?}");

        // Reduced motion: the page is open at the first paint.
        t.instant = true;
        t.restart(page, 0.0, 20_000);
        assert_eq!(paints(&mut t, page, 1.0, PAGE_MS, [20_000]), [(1.0, Motion::Still)]);
    }

    /// A value heads for its target from where it is, and rests there when
    /// its time is over.
    #[test]
    fn a_value_eases_to_its_target_and_rests() {
        let mut a = Anim { from: 0.0, to: 0.0, start: 0, ms: 0 };
        assert!(!a.moving(0));
        a.head(1.0, 100, 120);
        assert_eq!(a.value(100), 0.0);
        assert!(a.moving(160) && a.value(160) > 0.5 && a.value(160) < 1.0);
        assert_eq!(a.value(220), 1.0);
        assert!(!a.moving(220), "at rest when its time is over");
        // Turned round half way: from where it is, not from an end.
        a.head(1.0, 300, 120);
        a.head(0.0, 400, 120);
        let mid = Anim { from: 0.0, to: 1.0, start: 300, ms: 120 }.value(360);
        let mut b = Anim { from: 0.0, to: 1.0, start: 300, ms: 120 };
        b.head(0.0, 360, 120);
        assert_eq!(b.from, mid);
        assert_eq!(b.value(360), mid);
        assert_eq!(b.value(480), 0.0);
        // The same target again does not start it over.
        let before = b;
        b.head(0.0, 400, 120);
        assert_eq!(b, before);
    }

    #[test]
    fn colours_mix_part_by_part() {
        assert_eq!(mix(0xff000000, 0xffffffff, 0.0), 0xff000000);
        assert_eq!(mix(0xff000000, 0xffffffff, 1.0), 0xffffffff);
        assert_eq!(mix(0x00102030, 0xff203040, 0.5), 0x80182838);
        assert_eq!(with_alpha(0x123456, 0.5), 0x80123456);
        assert_eq!(with_alpha(0xff123456, 1.0), 0xff123456);
    }

    #[test]
    fn rectangles_meet_and_hold_points() {
        assert_eq!(meet([0, 0, 10, 10], [5, 5, 10, 10]), Some([5, 5, 5, 5]));
        assert_eq!(meet([0, 0, 10, 10], [10, 0, 5, 5]), None);
        assert!(inside([10, 10, 5, 5], 10, 14) && !inside([10, 10, 5, 5], 15, 14));
        assert_eq!(centred([100, 50, 200, 60], 80, 36), [220, 62, 80, 36]);
    }

    /// The region drawn last answers the mouse, and a cover leaves only
    /// what is drawn after it.
    #[test]
    fn the_region_on_top_answers() {
        let mut t = Tables { regions: vec![Region { at: [0, 0, 100, 100], hit: Hit::Page(1) }, Region { at: [10, 10, 20, 20], hit: Hit::Page(2) }], ..Tables::default() };
        assert_eq!(t.at(15, 15), Some(Hit::Page(2)));
        assert_eq!(t.at(50, 50), Some(Hit::Page(1)));
        assert_eq!(t.at(150, 50), None);
        assert!(t.moved(Some((15, 15))), "another region: paint again");
        assert!(!t.moved(Some((16, 16))), "the same region: nothing to do");
        assert!(t.moved(None));
        assert_eq!(t.hot, None);
    }

    /// The wheel moves the view under the mouse, never past its ends; its
    /// thumb is as long as the share shown and goes with it.
    #[test]
    fn a_scroll_view_stays_within_its_content() {
        let view = [100, 100, 400, 200];
        let mut t = Tables { wheels: vec![(view, "list")], ..Tables::default() };
        t.scrolls.insert("list", Scroll { most: 300, view, ..Scroll::default() });
        assert!(!t.wheel(10, 10, WHEEL_STEP, 0), "no view there");
        assert!(t.wheel(150, 150, WHEEL_STEP, 0));
        assert_eq!(t.scrolls["list"].at.to, WHEEL_STEP as f32);
        assert!(t.scrolls["list"].at.moving(10), "eased, not jumped");
        for _ in 0..10 {
            t.wheel(150, 150, WHEEL_STEP, 1000);
        }
        assert_eq!(t.scrolls["list"].at.to, 300.0, "not past the end");
        for _ in 0..10 {
            t.wheel(150, 150, -WHEEL_STEP, 2000);
        }
        assert_eq!(t.scrolls["list"].at.to, 0.0, "not before the start");
        let (track, bar) = t.thumb_of("list", 5000).unwrap();
        assert_eq!(bar[1], track[1], "at the start, the thumb is at the top");
        assert_eq!(bar[3], track[3] * 200 / 500, "two fifths shown, two fifths long");
        t.drag_thumb("list", track[1] + track[3], 5000);
        assert_eq!(t.scrolls["list"].at.value(5000), 300.0, "dragged to the bottom: the end");
        let (track, bar) = t.thumb_of("list", 5000).unwrap();
        assert_eq!(bar[1] + bar[3], track[1] + track[3]);
        assert_eq!(thumb(view, 0.0, 0), None, "everything fits: no thumb");
    }

    /// A badge's and a row's keys differ by name and by number.
    #[test]
    fn keys_tell_things_apart() {
        assert_ne!(key("row", 1), key("row", 2));
        assert_ne!(key("row", 1), key("badge", 1));
        assert_eq!(key("row", 1), key("row", 1));
        assert_ne!(key_of("hover", Hit::Page(1)), key_of("switch", Hit::Page(1)));
    }
}
