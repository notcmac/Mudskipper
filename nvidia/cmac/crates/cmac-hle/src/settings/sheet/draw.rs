//! What the sheet looks like: its measures, its colours and the painting of one picture from a
//! scene (what the menu says) and a pose (where everything that moves stands at this instant).
//! The painting is a pure function of the two, so the same pair always gives the same pixels,
//! whether the whole picture is painted or only a clipped part of it.

// The achievements' browser and pop-up (2026-12-22), which use what is here.
pub(super) mod awards;

use mudskipper_menu::input::{Hits, Rect};
use mudskipper_menu::side::{Ask, OPTION_BUTTON, SideLine, SideView};
use mudskipper_menu::view::Control;

use super::anim;
use super::canvas::{self, Area, Canvas, Face, Paint, Rgb, mix};

// The canvas in reference pixels (an output 1920 x 1080). It holds the two drawers side by side
// and, over the second, the pill a change is announced in; where each stands on the output is
// the stage's to say (`super::place`), at every present.
//
//   0           MAIN_W   CARD_X            WIDTH
//   +-----------------+  +------------------+  0
//   | rail |  list    |  |  the pill        |
//   |      |          |  +------------------+  CARD_TOP
//   |      |          |  |  the details     |
//   |  the keys       |  |                  |
//   +-----------------+  +------------------+  HEIGHT
/// The first drawer: the pages, the list, the keys.
pub(super) const MAIN_W: f32 = 960.0;
/// Between the two drawers.
pub(super) const GAP: f32 = 16.0;
/// The second one: what the row picked does, and its values.
pub(super) const CARD_W: f32 = 400.0;
const CARD_X: f32 = MAIN_W + GAP;
pub(super) const WIDTH: f32 = CARD_X + CARD_W;
/// As high as the output, less the margin above and below.
pub(super) const HEIGHT: f32 = 1032.0;
/// Between the drawers and the output's edges.
pub(super) const MARGIN: f32 = 24.0;
const RAIL_W: f32 = 236.0;
const LIST_X0: f32 = 262.0;
const LIST_X1: f32 = 934.0;
pub(super) const LIST_TOP: f32 = 114.0;
pub(super) const LIST_BOTTOM: f32 = 932.0;
const ROW_H: f32 = 50.0;
const GROUP_H: f32 = 57.0;
const HEADING_H: f32 = 39.0;
const GRAPH_H: f32 = 59.0;
const INDENT: f32 = 16.0;
const CARD_END: f32 = WIDTH;
pub(super) const CARD_TOP: f32 = 76.0;
/// Where the pill of a change has its room, at the top of the second drawer's column.
const TOAST_H: f32 = 64.0;
const FOOT_RULE: f32 = 946.0;
const TILES_TOP: f32 = 104.0;
const TILES_END: f32 = 862.0;
/// The first drawer's corners, and the second's.
pub(super) const CORNER: f32 = 22.0;
pub(super) const CARD_CORNER: f32 = 18.0;
pub(super) const RADIUS: f32 = 12.0;

// Mudskipper's colours.
const PLUM: Rgb = (35, 22, 48);
const BERRY: Rgb = (67, 33, 70);
const RAIL: Rgb = (25, 16, 36);
const PEACH: Rgb = (255, 188, 157);
const MINT: Rgb = (143, 226, 202);
const WHITE: Rgb = (246, 242, 250);
const IVORY: Rgb = (255, 255, 255);
const LILAC: Rgb = (222, 198, 228);
const INK: Rgb = (24, 16, 32);
const PINK: Rgb = (246, 138, 178);
const DIM: Rgb = (176, 162, 194);
const TRACK: Rgb = (112, 96, 130);
const SKY: Rgb = (160, 190, 255);
/// The focus outline and everything that says "you are here".
pub(super) const FOCUS: Rgb = PINK;
pub(super) const SNOW: Rgb = IVORY;
pub(super) const WARM: Rgb = PEACH;
pub(super) const NIGHT: Rgb = INK;

/// When a row's change takes effect.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mark {
    /// Nothing to say (a button, a figure, a row fixed from outside).
    None,
    Live,
    Restart,
}

/// Which signs the hint row shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Glyphs {
    Keys,
    Xbox,
    PlayStation,
}

/// What a toast says happened: its sign.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Sign {
    /// Changed at once.
    Applied,
    /// Kept, and in the game after a restart.
    Saved,
    /// It cannot be changed here.
    Refused,
    /// A change taken back.
    Undone,
}

/// The search over every page while it is open.
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct Find {
    pub(crate) text: String,
    /// Said in the field while nothing was typed.
    pub(crate) hint: String,
    /// How many rows were found, or that none was.
    pub(crate) count: String,
    pub(crate) none: bool,
    /// What was typed, a word each and in small letters: marked in the rows' names.
    pub(crate) words: Vec<String>,
}

/// The changes that wait for a restart: what the banner says and its two buttons.
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct Waiting {
    pub(crate) text: String,
    pub(crate) now: String,
    pub(crate) later: String,
}

/// A key with a word in the header: its cap, the word, and the button a click on it is.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Tool {
    pub(crate) cap: &'static str,
    pub(crate) word: String,
    pub(crate) button: usize,
}

/// The buttons that are not among the foot's (those count from 0) nor the card's options.
pub(crate) const RESTART_NOW: usize = 1 << 20;
pub(crate) const RESTART_LATER: usize = RESTART_NOW + 1;
pub(crate) const FIND: usize = RESTART_NOW + 2;
pub(crate) const OPEN_ALL: usize = RESTART_NOW + 3;

/// The sheet's own words in the language shown.
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct Words {
    pub(crate) live: String,
    pub(crate) restart: String,
    pub(crate) restart_needed: String,
    pub(crate) applied: String,
    pub(crate) saved: String,
    pub(crate) undo: String,
}

/// Which side of the output the menu pulls out from (its row, `+menu_side`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Side {
    #[default]
    Right,
    Left,
    /// In the middle, where it was until 2026-12-22: it rises into place.
    Centre,
}

/// The frame rate as the header shows it, read a few times a second.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) struct Live {
    /// The title's own frames a second, and the ones shown with frame generation.
    pub(crate) fps: i32,
    pub(crate) shown: Option<i32>,
    /// A frame's time in tenths of a millisecond.
    pub(crate) tenths: i32,
    /// The times (ms) at the graph's top, and from which on one is a spike.
    pub(crate) top: f32,
    pub(crate) spike: f32,
    /// The output's size.
    pub(crate) output: (u32, u32),
}

/// What the menu says: the shared view and what only this painter shows.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Scene {
    pub(crate) side: Side,
    pub(crate) view: SideView,
    /// A mark for each of the view's lines.
    pub(crate) marks: Vec<Mark>,
    pub(crate) words: Words,
    pub(crate) glyphs: Glyphs,
    pub(crate) find: Option<Find>,
    pub(crate) waiting: Option<Waiting>,
    /// From the right one leftwards.
    pub(crate) tools: Vec<Tool>,
}

/// The key caps that can light: the four directions, confirm, back, the two resets, and the
/// page keys.
pub(super) const CAPS: usize = 10;
pub(super) const CAP_UP: usize = 0;
pub(super) const CAP_DOWN: usize = 1;
pub(super) const CAP_LEFT: usize = 2;
pub(super) const CAP_RIGHT: usize = 3;
pub(super) const CAP_A: usize = 4;
pub(super) const CAP_B: usize = 5;
pub(super) const CAP_X: usize = 6;
pub(super) const CAP_Y: usize = 7;
pub(super) const CAP_PREV: usize = 8;
pub(super) const CAP_NEXT: usize = 9;

#[derive(Clone, PartialEq, Debug)]
pub(super) struct ToastPose {
    pub(super) text: String,
    pub(super) sign: Sign,
    /// It can be taken back: said at its end.
    pub(super) undo: Option<String>,
    /// The frame rate's change since, once known.
    pub(super) fps: Option<i32>,
}

/// Rows coming in one after the other: a page turned, a group opened.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Cascade {
    /// The first line that comes and the first after them that does not.
    pub(super) lines: (usize, usize),
    /// From below (1) or from above (-1).
    pub(super) from: f32,
    /// Milliseconds since it began.
    pub(super) ms: f32,
}

impl Cascade {
    /// How far line `i`, the `nth` that comes, is in: 0 not yet, 1 in its place.
    fn of(&self, nth: usize) -> f32 {
        let t = ((self.ms - nth.min(anim::CASCADE_MOST) as f32 * anim::CASCADE_STEP) / anim::CASCADE_ROW).clamp(0.0, 1.0);
        let left = 1.0 - t;
        1.0 - left * left * left
    }
}

/// Where everything that is painted moving stands in one picture. (What moves without being
/// painted, the drawers, the focus outline, the page's marker and the pill, is the stage's.)
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Pose {
    pub(super) scroll: f32,
    pub(super) cascade: Option<Cascade>,
    pub(super) live: Option<Live>,
    /// A switch's knob on its way: the line and where it is, 0 off to 1 on.
    pub(super) knob: Option<(usize, f32)>,
    /// A changed value: the line, the accent's strength and the word's.
    pub(super) pulse: Option<(usize, f32, f32)>,
    /// A value arrow pushed: the line, the right one or the left, how far.
    pub(super) arrow: Option<(usize, bool, f32)>,
    /// A row nudged: the line and how far across and down, in reference pixels.
    pub(super) bump: Option<(usize, f32, f32)>,
    pub(super) caps: [f32; CAPS],
    pub(super) toast: Option<ToastPose>,
}

#[cfg(test)]
impl Pose {
    /// Everything in its place, nothing lit.
    pub(super) fn rest(s: &Scene) -> Self {
        Self {
            scroll: scroll_of(&s.view),
            cascade: None,
            live: None,
            knob: None,
            pulse: None,
            arrow: None,
            bump: None,
            caps: [0.0; CAPS],
            toast: None,
        }
    }
}

/// The picture's scale and the text's own.
#[derive(Clone, Copy, Debug)]
pub(super) struct Geo {
    pub(super) k: f32,
    pub(super) text: f32,
    pub(super) chinese: bool,
}

impl Geo {
    pub(super) fn of(w: u32, h: u32, v: &SideView) -> Self {
        Self { k: (w as f32 / 1920.0).min(h as f32 / 1080.0), text: v.text.clamp(1.0, 1.4), chinese: v.chinese }
    }

    /// The canvas's size in pixels.
    pub(super) fn size(self) -> (i32, i32) {
        ((WIDTH * self.k).round() as i32, (HEIGHT * self.k).round() as i32)
    }

    /// The first drawer on the canvas, in whole pixels.
    pub(super) fn main(self) -> [f32; 4] {
        [0.0, 0.0, (MAIN_W * self.k).round(), self.size().1 as f32]
    }

    /// The second drawer on the canvas, in whole pixels.
    pub(super) fn details(self) -> [f32; 4] {
        let (w, h) = self.size();
        [(CARD_X * self.k).round(), (CARD_TOP * self.k).round(), w as f32, h as f32]
    }

    /// The pill's room on the canvas, in whole pixels.
    pub(super) fn pill_room(self) -> [f32; 4] {
        [(CARD_X * self.k).round(), 0.0, self.size().0 as f32, (TOAST_H * self.k).round()]
    }

    fn s(self, v: f32) -> f32 {
        v * self.k
    }

    fn b(self, (x0, y0, x1, y1): (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
        (x0 * self.k, y0 * self.k, x1 * self.k, y1 * self.k)
    }

    /// With the text's scale held to `most`.
    fn cap(self, most: f32) -> Self {
        Self { text: self.text.min(most), ..self }
    }

    fn face(self, head: bool) -> Face {
        match (self.chinese, head) {
            (true, true) => Face::ChineseHead,
            (true, false) => Face::Chinese,
            (false, true) => Face::Head,
            (false, false) => Face::Body,
        }
    }

    fn px(self, size: f32) -> f32 {
        (size * self.k * self.text * if self.chinese { 0.94 } else { 1.0 }).max(6.0)
    }

    /// A text's width in reference pixels.
    fn wide(self, head: bool, size: f32, s: &str) -> f32 {
        canvas::width(self.face(head), self.px(size), s) / self.k
    }

    fn fit(self, head: bool, size: f32, s: &str, most: f32) -> String {
        canvas::fitted(self.face(head), self.px(size), s, most * self.k)
    }

    fn wrap(self, head: bool, size: f32, s: &str, most: f32, lines: usize) -> Vec<String> {
        canvas::wrapped(self.face(head), self.px(size), s, most * self.k, lines)
    }

    pub(super) fn area(self, (x0, y0, x1, y1): (f32, f32, f32, f32)) -> Area {
        Area::of(x0 * self.k, y0 * self.k, x1 * self.k, y1 * self.k)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum At {
    Left,
    Middle,
    Right,
}

/// Writes `s` with its middle line at `mid` and its `at` edge at `x`; gives its width. All in
/// reference pixels.
#[allow(clippy::too_many_arguments)]
fn say(c: &mut Canvas, g: Geo, head: bool, size: f32, x: f32, mid: f32, at: At, s: &str, rgb: Rgb, a: f32) -> f32 {
    let Some(m) = canvas::mask(g.face(head), g.px(size), s) else { return 0.0 };
    let w = (m.w - 2) as f32;
    let left = match at {
        At::Left => g.s(x),
        At::Middle => g.s(x) - w / 2.0,
        At::Right => g.s(x) - w,
    };
    c.mask(left.round() as i32 - 1, (g.s(mid) - m.h as f32 / 2.0).round() as i32, &m, rgb, a);
    w / g.k
}

fn rect(a: (f32, f32, f32, f32)) -> Rect {
    Rect { x0: a.0, y0: a.1, x1: a.2, y1: a.3 }
}

// ---------------------------------------------------------------- the list's measures

/// Each line's top and bottom in reference pixels before any scroll, and where they end.
pub(super) fn tops(lines: &[SideLine]) -> (Vec<(f32, f32)>, f32) {
    let mut ys = Vec::with_capacity(lines.len());
    let mut y = LIST_TOP;
    for (i, l) in lines.iter().enumerate() {
        let (before, h) = match l {
            SideLine::Group { .. } => (if i > 0 { 10.0 } else { 0.0 }, GROUP_H),
            SideLine::Heading(_) => (if i > 0 && !matches!(lines[i - 1], SideLine::Group { .. }) { 18.0 } else { 0.0 }, HEADING_H),
            SideLine::Row { .. } => (0.0, ROW_H),
            SideLine::Graph { .. } => (0.0, GRAPH_H),
        };
        y += before;
        ys.push((y, y + h));
        y += h;
    }
    (ys, y)
}

fn indented(lines: &[SideLine]) -> Vec<bool> {
    let mut inside = false;
    lines
        .iter()
        .map(|l| {
            if let SideLine::Group { open, .. } = l {
                inside = *open;
                false
            } else {
                inside
            }
        })
        .collect()
}

/// How far a list of `lines` stands scrolled so that the one picked shows whole, from where it
/// stood (`previous`): moved no further than that takes. With a line of room to the next one, so
/// that where the list goes on is seen before the edge is reached. (The shared look's own rule,
/// `mudskipper_menu::side::side_scroll`, for this painter's higher list.)
pub(super) fn scroll_to(lines: &[SideLine], picked: usize, previous: f32) -> f32 {
    let (ys, end) = tops(lines);
    let most = (end - LIST_BOTTOM).max(0.0);
    let mut scroll = previous.clamp(0.0, most);
    if let Some(&(top, bottom)) = ys.get(picked) {
        // The line before the first that can be picked is its heading: shown with it.
        let first = lines.iter().position(selectable).is_some_and(|i| i >= picked);
        let above = if first { ys[0].0 } else { top - ROW_H };
        let below = if picked + 1 < lines.len() { bottom + ROW_H } else { bottom };
        scroll = scroll.min(above - LIST_TOP).max(below - LIST_BOTTOM);
    }
    scroll.clamp(0.0, most)
}

/// How far the list stands scrolled at rest: the menu's own rule.
pub(super) fn scroll_of(v: &SideView) -> f32 {
    scroll_to(&v.lines, v.picked, v.scroll)
}

/// Where the focus outline belongs on the first drawer: round the page while the page list has
/// the keys, else round the line picked.
pub(super) fn ring_of(v: &SideView) -> [f32; 4] {
    if v.in_pages {
        let (y0, y1) = tile(v.page, v.pages.len());
        return [14.0, y0 + 3.0, RAIL_W - 14.0, y1 - 3.0];
    }
    let (ys, _) = tops(&v.lines);
    let (t, b) = ys.get(v.picked).copied().unwrap_or((LIST_TOP, LIST_TOP + ROW_H));
    let inside = indented(&v.lines).get(v.picked).copied().unwrap_or(false);
    let scroll = scroll_of(v);
    [LIST_X0 - 8.0 + if inside { INDENT } else { 0.0 }, t - scroll + 3.0, LIST_X1 + 4.0, b - scroll - 3.0]
}

/// The marker of the page shown, standing at `tab` (in pages), and the bar at its left.
pub(super) fn marker(pages: usize, tab: f32) -> ([f32; 4], [f32; 4]) {
    let (m0, m1) = tile(0, pages);
    marker_at(m0, m1 - m0, pages, tab)
}

/// The same for `pages` tiles of `step` each from `first` on.
fn marker_at(first: f32, step: f32, pages: usize, tab: f32) -> ([f32; 4], [f32; 4]) {
    let top = first + tab.clamp(-0.1, pages.saturating_sub(1) as f32 + 0.1) * step;
    ([14.0, top + 3.0, RAIL_W - 14.0, top + step - 3.0], [14.0, top + step * 0.28, 18.5, top + step * 0.72])
}

/// Where the header's graph of frame times stands.
pub(super) fn graph() -> [f32; 4] {
    [LIST_X1 - 262.0, 28.0, LIST_X1 - 122.0, 66.0]
}

fn selectable(l: &SideLine) -> bool {
    matches!(l, SideLine::Row { .. } | SideLine::Group { .. })
}

/// A row's control and where it sits (reference pixels, across only).
enum Ctl {
    /// A switch: its pill's left edge.
    Switch(f32, bool),
    /// A value between two arrows: their middles, and the value's text.
    Arrows(f32, f32, String),
    /// A typed value's box: its left edge, and whether it is being typed.
    Input(f32, bool),
    /// A track from here to there, filled this far, and its figure.
    Number(f32, f32, f32, String),
    /// The value alone.
    Plain(String),
}

const EDGE: f32 = LIST_X1 - 12.0;
/// How much of a line has to show for a mouse to take it.
pub(super) const SHOWS: f32 = 0.6;
/// Less of a line than this at the list's edge is not painted.
const SLIVER: f32 = 0.3;
/// The list with room for the focus outline's light around it.
const LIST_LOOSE: (f32, f32, f32, f32) = (LIST_X0 - 22.0, LIST_TOP - 14.0, LIST_X1 + 22.0, LIST_BOTTOM + 14.0);
const SWITCH_W: f32 = 50.0;
const INPUT_W: f32 = 235.0;
const ARROW_REACH: f32 = 19.0;

fn control_of(g: Geo, line: &SideLine) -> Ctl {
    let SideLine::Row { value, values, control, dim, .. } = line else { return Ctl::Plain(String::new()) };
    match control {
        Control::Switch(yes) => Ctl::Switch(EDGE - SWITCH_W, *yes),
        Control::Input(typing) => Ctl::Input(EDGE - INPUT_W, *typing),
        Control::Number(at) => Ctl::Number(EDGE - 250.0, EDGE - 70.0, at.clamp(0.0, 1.0), value.clone()),
        Control::Choice if values.len() > 1 && !dim => {
            let text = g.fit(true, 17.0, value, 330.0);
            let room = (g.wide(true, 17.0, &text) + 64.0).clamp(250.0, 394.0);
            Ctl::Arrows(EDGE - room + 12.0, EDGE - 12.0, text)
        }
        Control::Choice => Ctl::Plain(g.fit(true, 17.0, value, 390.0)),
    }
}

/// Where a control begins (what is left of it is the label's).
fn control_left(g: Geo, ctl: &Ctl) -> f32 {
    match ctl {
        Ctl::Switch(x, _) => *x - 12.0 - 46.0,
        Ctl::Arrows(l, _, _) => *l - 14.0,
        Ctl::Input(x, _) => *x,
        Ctl::Number(x, _, _, _) => *x,
        Ctl::Plain(text) => EDGE - g.wide(true, 17.0, text),
    }
}

/// The size a row's name is written in: a name too long for its `room` in smaller letters
/// (2026-12-30: it was cut with three dots, in some languages at the normal text size too),
/// and never smaller than 13 of the normal text size's.
fn name_size(g: Geo, name: &str, room: f32) -> f32 {
    let mut size = 18.5;
    while size * g.text > 13.0 && g.wide(false, size, name) > room {
        size -= 0.5;
    }
    size
}

/// The names of `v`'s rows, and its card's words, that are cut on an output `w` x `h`.
#[cfg(test)]
pub(super) fn cut(w: u32, h: u32, v: &SideView) -> Vec<String> {
    let g = Geo::of(w, h, v);
    let inside = indented(&v.lines);
    let rows = v.lines.iter().enumerate().filter_map(|(i, line)| {
        let SideLine::Row { label, .. } = line else { return None };
        let left = LIST_X0 + if inside[i] { INDENT } else { 0.0 };
        let room = control_left(g, &control_of(g, line)) - 14.0 - (left + 28.0);
        (g.wide(false, name_size(g, label, room), label) > room).then(|| label.clone())
    });
    let card = card(g, v);
    let ends = [(card.title, &v.help_title), (card.help, &v.help_text)];
    let cut = |(lines, text): &(Vec<String>, &String)| lines.concat().replace(' ', "") != text.replace([' ', '\n'], "");
    let card = ends.into_iter().filter(cut).map(|(_, text)| format!("{}, its card: {text}", v.help_title));
    rows.chain(card).collect()
}

// ---------------------------------------------------------------- the hint row's measures

struct Foot {
    index: usize,
    key: char,
    /// The cap's text, or none for a pad's sign.
    cap: Option<&'static str>,
    cap_x: (f32, f32),
    word: String,
    word_x: f32,
    end: f32,
}

fn foot_mid(s: &Scene) -> f32 {
    if s.view.foot_note.is_some() || s.waiting.is_some() { 1007.0 } else { 989.0 }
}

fn key_name(key: char, glyphs: Glyphs) -> Option<&'static str> {
    match (glyphs, key) {
        (Glyphs::Keys, 'T') => Some("Q / E"),
        (Glyphs::Keys, 'A') => Some("Enter"),
        (Glyphs::Keys, 'X') => Some("Space"),
        (Glyphs::Keys, 'Y') => Some("F"),
        (Glyphs::Keys, _) => Some("Esc"),
        (Glyphs::Xbox, 'T') => Some("LB / RB"),
        (Glyphs::PlayStation, 'T') => Some("L1 / R1"),
        _ => None,
    }
}

fn cap_of(key: char) -> Option<usize> {
    match key {
        'A' => Some(CAP_A),
        'B' => Some(CAP_B),
        'X' => Some(CAP_X),
        'Y' => Some(CAP_Y),
        _ => None,
    }
}

/// The foot's buttons from the right edge leftwards, as they are painted and clicked.
fn foot(g: Geo, s: &Scene) -> Vec<Foot> {
    feet(g, &s.view.words.buttons, s.view.choosing.is_some(), s.glyphs)
}

/// Those of `buttons`; only confirm and back while something is `chosen` from a list.
fn feet(g: Geo, buttons: &[(String, char)], chosen: bool, glyphs: Glyphs) -> Vec<Foot> {
    let g = g.cap(1.17);
    let mut out = Vec::new();
    let mut end = LIST_X1;
    for (index, (word, key)) in buttons.iter().enumerate().rev() {
        if chosen && !matches!(key, 'A' | 'B') {
            continue;
        }
        let cap = key_name(*key, glyphs);
        let cap_w = cap.map_or(28.0, |t| (g.wide(true, 13.0, t) + 18.0).max(30.0));
        let word = g.fit(true, 13.5, word, 220.0);
        let word_w = g.wide(true, 13.5, &word);
        let word_x = end - word_w;
        let cap_x = (word_x - 9.0 - cap_w, word_x - 9.0);
        out.push(Foot { index, key: *key, cap, cap_x, word, word_x, end });
        end = cap_x.0 - 24.0;
    }
    out
}

/// Where the row of keys begins: it runs under the page list too.
const FOOT_X0: f32 = 26.0;

/// The four direction caps at the foot's left: their boxes.
fn direction_caps(mid: f32) -> [(usize, (f32, f32, f32, f32)); 4] {
    let at = |i: f32| (FOOT_X0 + i * 34.0, mid - 14.0, FOOT_X0 + i * 34.0 + 28.0, mid + 14.0);
    [(CAP_UP, at(0.0)), (CAP_DOWN, at(1.0)), (CAP_LEFT, at(2.0)), (CAP_RIGHT, at(3.0))]
}

fn tile(i: usize, n: usize) -> (f32, f32) {
    let step = ((TILES_END - TILES_TOP) / n.max(1) as f32).min(64.0);
    let y = TILES_TOP + i as f32 * step;
    (y, y + step)
}

// ---------------------------------------------------------------- the card's measures

struct Card {
    title: Vec<String>,
    help: Vec<String>,
    /// A note's lines and whether it warns.
    notes: Vec<(Vec<String>, bool)>,
    /// Where the options' title sits, the first option shown and how many.
    options: Option<(f32, usize, usize)>,
}

const OPTION_H: f32 = 34.0;
const CARD_PAD: f32 = 22.0;
/// Where the details end.
const CARD_BOTTOM: f32 = HEIGHT;

fn card(g: Geo, v: &SideView) -> Card {
    let g = g.cap(1.3);
    let room = CARD_END - CARD_X - 2.0 * CARD_PAD;
    let title = g.wrap(true, 21.0, &v.help_title, room, 3);
    let mut y = CARD_TOP + CARD_PAD + title.len() as f32 * 28.0 * g.text + 8.0;
    let options_h = |n: usize| if n == 0 { 0.0 } else { 40.0 + n as f32 * OPTION_H };
    // The options keep at least four lines; the words above them take what is left.
    let least = options_h(v.options.len().min(4));
    let line = 22.0 * g.text;
    let lines_for = |y: f32| (((CARD_BOTTOM - CARD_PAD - least - y) / line).floor().max(1.0)) as usize;
    let help = g.wrap(false, 15.5, &v.help_text, room, lines_for(y).min(14));
    y += help.len() as f32 * line + 10.0;
    let mut notes = Vec::new();
    for note in &v.notes {
        for (i, part) in note.split('\t').enumerate() {
            if part.trim().is_empty() || lines_for(y) < 2 {
                continue;
            }
            let lines = g.wrap(false, 14.5, part.trim(), room - 16.0, lines_for(y).min(4));
            y += lines.len() as f32 * 20.0 * g.text + 8.0;
            notes.push((lines, i == 0));
        }
    }
    let options = (!v.options.is_empty()).then(|| {
        let shown = (((CARD_BOTTOM - CARD_PAD - y - 40.0) / OPTION_H).floor().max(1.0) as usize).min(v.options.len());
        // The one the cursor is on (or the one set) stays in sight.
        let keep = v.choosing.or_else(|| v.options.iter().position(|o| o.1)).unwrap_or(0).min(v.options.len() - 1);
        let first = (keep + 1).saturating_sub(shown).min(v.options.len() - shown);
        (y + 6.0, first, shown)
    });
    Card { title, help, notes, options }
}

fn option_box(top: f32, i: usize) -> (f32, f32, f32, f32) {
    let y = top + 34.0 + i as f32 * OPTION_H;
    (CARD_X + CARD_PAD - 8.0, y, CARD_END - CARD_PAD + 8.0, y + OPTION_H - 4.0)
}

// ---------------------------------------------------------------- the question's measures

struct Asked {
    frame: (f32, f32, f32, f32),
    text: Vec<String>,
    items: Vec<String>,
    yes: (f32, f32, f32, f32),
    no: (f32, f32, f32, f32),
}

fn asked(g: Geo, ask: &Ask) -> Asked {
    let g = g.cap(1.2);
    let (x0, x1) = (70.0, MAIN_W - 70.0);
    let room = x1 - x0 - 72.0;
    let text = g.wrap(false, 17.0, &ask.text, room, 6);
    let items: Vec<String> = ask.items.iter().take(8).map(|i| g.fit(false, 16.0, i, room - 30.0)).collect();
    let h = 36.0 + 40.0 * g.text + text.len() as f32 * 25.0 * g.text + 14.0 + items.len() as f32 * 25.0 * g.text + 26.0 + 46.0 + 30.0;
    let y0 = ((HEIGHT - h) / 2.0).max(20.0);
    let y1 = (y0 + h).min(HEIGHT - 20.0);
    let width = |word: &str| (g.wide(true, 15.0, word) + 86.0).max(170.0);
    let (yes_w, no_w) = (width(&ask.yes), width(&ask.no));
    let no = (x1 - 36.0 - no_w, y1 - 30.0 - 46.0, x1 - 36.0, y1 - 30.0);
    let yes = (no.0 - 16.0 - yes_w, no.1, no.0 - 16.0, no.3);
    Asked { frame: (x0, y0, x1, y1), text, items, yes, no }
}

// ---------------------------------------------------------------- where a mouse can go

/// What a mouse can use in the picture at rest, in the panel's pixels.
pub(super) fn hits_of(g: Geo, s: &Scene) -> Hits {
    let v = &s.view;
    let mut hits = Hits::default();
    let px = |a: (f32, f32, f32, f32)| rect(g.b(a));
    if let Some(ask) = &v.ask {
        let a = asked(g, ask);
        hits.buttons.push((px(a.yes), 0));
        hits.buttons.push((px(a.no), 1));
        return hits;
    }
    for i in 0..v.pages.len() {
        let (y0, y1) = tile(i, v.pages.len());
        hits.tabs.push((px((14.0, y0, RAIL_W - 14.0, y1)), i));
    }
    let (ys, _) = tops(&v.lines);
    let inside = indented(&v.lines);
    let scroll = scroll_of(v);
    for (i, line) in v.lines.iter().enumerate() {
        let (top, bottom) = (ys[i].0 - scroll, ys[i].1 - scroll);
        // Only what shows whole enough to be read is clicked: a sliver of a row at the list's
        // edge, its words cut away, is no target.
        let whole = bottom - top;
        let (top, bottom) = (top.max(LIST_TOP), bottom.min(LIST_BOTTOM));
        if bottom - top < whole * SHOWS || !selectable(line) {
            continue;
        }
        let left = LIST_X0 + if inside[i] { INDENT } else { 0.0 };
        hits.rows.push((px((left, top, LIST_X1, bottom)), i));
        let SideLine::Row { dim, .. } = line else { continue };
        match control_of(g, line) {
            Ctl::Arrows(l, r, _) => {
                hits.arrows.push((px((l - ARROW_REACH, top, l + ARROW_REACH, bottom)), i, false));
                hits.arrows.push((px((r - ARROW_REACH, top, r + ARROW_REACH, bottom)), i, true));
            }
            Ctl::Switch(x, yes) if !dim => hits.arrows.push((px((x - 8.0, top, LIST_X1, bottom)), i, !yes)),
            Ctl::Number(x0, x1, _, _) if !dim => hits.tracks.push((px((x0, top, x1, bottom)), i)),
            _ => {}
        }
    }
    hits.list = Some(px((LIST_X0, LIST_TOP, LIST_X1, LIST_BOTTOM)));
    if !v.in_pages
        && let Some((top, first, shown)) = card(g, v).options
    {
        for i in 0..shown {
            hits.buttons.push((px(option_box(top, i)), OPTION_BUTTON + first + i));
        }
    }
    let mid = foot_mid(s);
    for f in foot(g, s) {
        hits.buttons.push((px((f.cap_x.0 - 5.0, mid - 23.0, f.end + 5.0, mid + 23.0)), f.index));
    }
    if let Some(w) = waiting(s) {
        let (now, later) = answers(g, w);
        hits.buttons.push((px(now), RESTART_NOW));
        hits.buttons.push((px(later), RESTART_LATER));
    }
    for (tool, b) in s.tools.iter().zip(tools(g, &s.tools)) {
        hits.buttons.push((px((b.0 - 4.0, b.1 - 3.0, b.2 + 6.0, b.3 + 3.0)), tool.button));
    }
    hits
}

/// The banner of what waits for a restart, unless the menu has something else to say there.
fn waiting(s: &Scene) -> Option<&Waiting> {
    s.waiting.as_ref().filter(|_| s.view.foot_note.is_none())
}

/// Where the banner over the keys stands.
const BANNER: (f32, f32, f32, f32) = (FOOT_X0, 952.0, LIST_X1, 984.0);

/// The banner's two buttons: restart now, and later.
fn answers(g: Geo, w: &Waiting) -> ((f32, f32, f32, f32), (f32, f32, f32, f32)) {
    let t = g.cap(1.17);
    let wide = |word: &str| t.wide(true, 13.0, word).min(210.0) + 26.0;
    let later = (BANNER.2 - 5.0 - wide(&w.later), BANNER.1 + 4.0, BANNER.2 - 5.0, BANNER.3 - 4.0);
    let now = (later.0 - 6.0 - wide(&w.now), later.1, later.0 - 6.0, later.3);
    (now, later)
}

/// Where the header's tools end: the graph is right of them.
const TOOLS_END: f32 = LIST_X1 - 282.0;
/// The middle of the header's second line.
const SECOND: f32 = 75.0;

/// The search's bar under a page's name, from its top to its bottom (2026-12-28, the owner: (words left out)
///; a small "/" with a word beside it was all there was to see of it).
const BAR: (f32, f32) = (57.0, 89.0);
const BAR_MID: f32 = (BAR.0 + BAR.1) / 2.0;

/// Each tool's box: the search's bar takes what the others, from the right leftwards, leave of
/// the line under the page's name.
fn tools(g: Geo, tools: &[Tool]) -> Vec<(f32, f32, f32, f32)> {
    let t = g.cap(1.1);
    let mut end = TOOLS_END;
    let mut out: Vec<_> = tools
        .iter()
        .map(|tool| {
            if tool.button == FIND {
                return (LIST_X0, BAR.0, TOOLS_END, BAR.1);
            }
            let w = tool_cap(t, tool) + 7.0 + t.wide(true, 13.0, &tool.word);
            let b = (end - w, BAR_MID - 12.0, end, BAR_MID + 12.0);
            end = b.0 - 16.0;
            b
        })
        .collect();
    if let Some(at) = tools.iter().position(|tool| tool.button == FIND) {
        out[at].2 = end;
    }
    out
}

fn tool_cap(t: Geo, tool: &Tool) -> f32 {
    (t.wide(true, 12.5, tool.cap) + 14.0).max(24.0)
}

// ---------------------------------------------------------------- the ground

/// Clear, but of the pill's own dark, so that its soft edge has no black in it.
fn clear() -> canvas::Px {
    let (r, g, b) = canvas::themed(INK);
    [r, g, b, 0]
}

/// The two drawers with nothing on them: the gradient, the glass's sheen and hairline, the rail,
/// the keys' strip. Painted once for a size and a see-through, and copied from after. What is
/// outside them shows nothing.
pub(super) fn ground(g: Geo, see: u8) -> Canvas {
    let (pw, ph) = g.size();
    let mut c = Canvas::new(pw, ph);
    c.px.fill(clear());
    let alpha = (255.0 * (1.0 - f32::from(see.min(99)) / 100.0)).round() as u8;
    first(&mut c, g, alpha);
    second(&mut c, g, g.details(), alpha);
    c
}

/// The first drawer's ground.
fn first(c: &mut Canvas, g: Geo, alpha: u8) {
    let main = g.main();
    drawer(c, g, main, alpha, |x, y| mix(PLUM, BERRY, x * (1.0 - y * 0.8)));
    // The rail and the keys' strip, a shade darker, and the lines that part them from the page.
    let (w, h) = (main[2], main[3]);
    c.rect(0.0, 0.0, g.s(RAIL_W), g.s(FOOT_RULE), RAIL, 0.62);
    c.rect(g.s(RAIL_W), 0.0, g.s(RAIL_W) + 1.0, g.s(FOOT_RULE), IVORY, 0.06);
    c.rect(0.0, g.s(FOOT_RULE), w, h, RAIL, 0.40);
    c.rect(0.0, g.s(FOOT_RULE), w, g.s(FOOT_RULE) + 1.0, IVORY, 0.09);
    finish(c, main, g.s(CORNER));
}

/// A second drawer's ground, in the box `card` of the canvas.
fn second(c: &mut Canvas, g: Geo, card: [f32; 4], alpha: u8) {
    drawer(c, g, card, alpha, |x, y| mix(mix(BERRY, IVORY, 0.05), PLUM, (x * 0.25 + y * 0.75).clamp(0.0, 1.0)));
    finish(c, card, g.s(CARD_CORNER));
}

/// A drawer's glass: a colour for each place in it (0 to 1 across and down; evenly from the left
/// edge's to the right edge's) and a sheen from its top.
fn drawer(c: &mut Canvas, g: Geo, b: [f32; 4], alpha: u8, tone: impl Fn(f32, f32) -> Rgb) {
    let (x0, y0, x1, y1) = (b[0] as i32, b[1] as i32, b[2] as i32, b[3] as i32);
    for y in y0..y1 {
        let ty = (y - y0) as f32 / (y1 - y0) as f32;
        // (All of it is painted at each opening, and the menu waits for it: a step a pixel in
        // place of the whole sum.)
        let (left, right) = (tone(0.0, ty), tone(1.0, ty));
        let ends = [(left.0, right.0), (left.1, right.1), (left.2, right.2)].map(|(a, b)| (i32::from(a) << 16, i32::from(b) << 16));
        let step = ends.map(|(a, b)| (b - a) / (x1 - x0).max(1));
        let mut at = ends.map(|(a, _)| a + 0x8000);
        for p in &mut c.px[(y * c.w + x0) as usize..(y * c.w + x1.max(x0)) as usize] {
            *p = [(at[0] >> 16) as u8, (at[1] >> 16) as u8, (at[2] >> 16) as u8, alpha];
            for (at, step) in at.iter_mut().zip(step) {
                *at += step;
            }
        }
    }
    let sheen = g.s(150.0).min(b[3] - b[1]);
    for y in 0..sheen as i32 {
        let a = (1.0 - y as f32 / sheen).powi(2) * 0.075;
        c.rect(b[0], b[1] + y as f32, b[2], b[1] + y as f32 + 1.0, IVORY, a);
    }
}

/// A drawer's hairline and its round corners: what is outside them shows nothing.
fn finish(c: &mut Canvas, b: [f32; 4], r: f32) {
    c.ring((b[0], b[1], b[2], b[3]), r, 1.0, IVORY, 0.16);
    c.rect(b[0] + r, b[1] + 1.0, b[2] - r, b[1] + 2.0, IVORY, 0.10);
    let (x0, y0, x1, y1) = (b[0] as i32, b[1] as i32, b[2] as i32, b[3] as i32);
    for y in 0..r.ceil() as i32 {
        for x in 0..r.ceil() as i32 {
            let d = (r - x as f32 - 0.5).hypot(r - y as f32 - 0.5);
            let cover = (r + 0.5 - d).clamp(0.0, 1.0);
            for j in [y0 + y, y1 - 1 - y] {
                for i in [x0 + x, x1 - 1 - x] {
                    let p = &mut c.px[(j * c.w + i) as usize];
                    p[3] = (f32::from(p[3]) * cover).round() as u8;
                }
            }
        }
    }
}

// ---------------------------------------------------------------- the painting

#[allow(clippy::too_many_arguments)]
fn chevron(c: &mut Canvas, g: Geo, x: f32, y: f32, h: f32, dir: (f32, f32), rgb: Rgb, a: f32) {
    // A chevron pointing along `dir`, `h` across its open side.
    let (dx, dy) = dir;
    let (nx, ny) = (-dy, dx);
    let d = h * 0.45;
    let tip = (x + dx * d / 2.0, y + dy * d / 2.0);
    let t = g.s((h * 0.16).max(1.8));
    for side in [-1.0, 1.0] {
        let from = (x - dx * d / 2.0 + nx * side * h / 2.0, y - dy * d / 2.0 + ny * side * h / 2.0);
        c.line((g.s(from.0), g.s(from.1)), (g.s(tip.0), g.s(tip.1)), t, rgb, a);
    }
}

/// A key's cap: darker glass with a hairline, lit by `lit` when its key is down.
fn cap(c: &mut Canvas, g: Geo, b: (f32, f32, f32, f32), lit: f32) -> Rgb {
    let b = g.b(b);
    if lit > 0.0 {
        c.glow(b, g.s(7.0), g.s(8.0), FOCUS, 0.45 * lit);
    }
    c.round(b, g.s(7.0), Paint::Flat(mix(INK, FOCUS, lit)), 0.78 + 0.22 * lit);
    c.ring(b, g.s(7.0), 1.0, mix(TRACK, IVORY, lit), 0.9);
    c.rect(b.0 + g.s(6.0), b.3 - g.s(3.0), b.2 - g.s(6.0), b.3 - g.s(1.5), mix(IVORY, INK, lit), 0.10);
    mix(WHITE, INK, lit)
}

/// A pad's face button as its sign.
fn pad_sign(c: &mut Canvas, g: Geo, key: char, glyphs: Glyphs, cx: f32, mid: f32, lit: f32) {
    let r = 13.0;
    let tone = match key {
        'A' => if glyphs == Glyphs::PlayStation { SKY } else { MINT },
        'B' => PINK,
        'X' => if glyphs == Glyphs::PlayStation { LILAC } else { SKY },
        _ => if glyphs == Glyphs::PlayStation { MINT } else { PEACH },
    };
    let (x, y) = (g.s(cx), g.s(mid));
    if lit > 0.0 {
        c.glow((x - g.s(r), y - g.s(r), x + g.s(r), y + g.s(r)), g.s(r), g.s(8.0), tone, 0.5 * lit);
    }
    if glyphs == Glyphs::Xbox {
        c.disc(x, y, g.s(r), mix(tone, IVORY, lit * 0.6), 1.0);
        say(c, g.cap(1.0), true, 15.0, cx, mid, At::Middle, &key.to_string(), INK, 1.0);
        return;
    }
    c.disc(x, y, g.s(r), mix(INK, tone, lit * 0.5), 0.9);
    c.ring((x - g.s(r), y - g.s(r), x + g.s(r), y + g.s(r)), g.s(r), 1.0, TRACK, 0.9);
    let (q, t) = (g.s(5.2), g.s(1.9));
    let ink = mix(tone, IVORY, lit);
    match key {
        'A' => {
            c.line((x - q, y - q), (x + q, y + q), t, ink, 1.0);
            c.line((x - q, y + q), (x + q, y - q), t, ink, 1.0);
        }
        'B' => c.ring((x - q * 1.2, y - q * 1.2, x + q * 1.2, y + q * 1.2), q * 1.2, t, ink, 1.0),
        'X' => c.ring((x - q, y - q, x + q, y + q), g.s(1.0), t, ink, 1.0),
        _ => {
            let (top, l, r) = ((x, y - q * 1.15), (x - q * 1.2, y + q * 0.9), (x + q * 1.2, y + q * 0.9));
            c.line(top, l, t, ink, 1.0);
            c.line(l, r, t, ink, 1.0);
            c.line(r, top, t, ink, 1.0);
        }
    }
}

/// The logo and the name at the top of the page list.
fn brand(c: &mut Canvas, g: Geo, title: &str) {
    let brand = g.cap(1.05);
    let mut x = 28.0;
    if let Some(logo) = canvas::icon(g.s(44.0)) {
        let size = g.s(44.0).round() as i32;
        c.stamp(g.s(22.0).round() as i32, (g.s(46.0) - size as f32 / 2.0).round() as i32, size, &logo, 1.0);
        x = 74.0;
    }
    let title = brand.fit(true, 22.0, title, RAIL_W - x - 14.0);
    say(c, brand, true, 22.0, x, 46.0, At::Left, &title, WHITE, 1.0);
}

/// The page keys at the page list's foot with what they do, lit while they are down.
fn page_keys(c: &mut Canvas, g: Geo, glyphs: Glyphs, hint: &str, caps: &[f32; CAPS]) {
    let t = g.cap(1.1);
    let names = match glyphs {
        Glyphs::Keys => ["Q", "E"],
        Glyphs::Xbox => ["LB", "RB"],
        Glyphs::PlayStation => ["L1", "R1"],
    };
    let mut x = 26.0;
    for (name, which) in names.into_iter().zip([CAP_PREV, CAP_NEXT]) {
        let w = (t.wide(true, 13.0, name) + 18.0).max(30.0);
        let ink = cap(c, g, (x, PAGE_KEYS - 14.0, x + w, PAGE_KEYS + 14.0), caps[which]);
        say(c, t, true, 13.0, x + w / 2.0, PAGE_KEYS, At::Middle, name, ink, 1.0);
        x += w + 6.0;
    }
    say(c, t, false, 14.0, x + 6.0, PAGE_KEYS, At::Left, &t.fit(false, 14.0, hint, RAIL_W - x - 14.0), DIM, 1.0);
}

/// The quiet line under them.
fn below(c: &mut Canvas, g: Geo, text: &str) {
    let t = g.cap(1.05);
    say(c, t, false, 13.5, 28.0, 926.0, At::Left, &t.fit(false, 13.5, text, RAIL_W - 52.0), TRACK, 1.0);
}

fn rail(c: &mut Canvas, g: Geo, s: &Scene, p: &Pose) {
    let v = &s.view;
    if !c.sees(0.0, 0.0, g.s(RAIL_W), g.s(FOOT_RULE)) {
        return;
    }
    brand(c, g, &v.title);
    let n = v.pages.len();
    let step = tile(0, n).1 - tile(0, n).0;
    // (The marker of the page shown slides over from page to page: the stage draws it.)
    for (i, page) in v.pages.iter().enumerate() {
        let (y0, y1) = tile(i, n);
        let mid = (y0 + y1) / 2.0;
        let near = if i == v.page { 1.0 } else { 0.0 };
        let ink = mix(LILAC, WHITE, near);
        say(c, g.cap(1.1), true, 13.0, 34.0, mid, At::Middle, &(i + 1).to_string(), mix(TRACK, PEACH, near), 1.0);
        let room = RAIL_W - 14.0 - 52.0 - 8.0;
        match page.find(" (").filter(|_| step >= 60.0) {
            Some(at) => {
                let t = g.cap(1.15);
                say(c, t, true, 17.5, 52.0, mid - 10.0, At::Left, &t.fit(true, 17.5, &page[..at], room), ink, 1.0);
                say(c, t, false, 13.5, 52.0, mid + 12.0, At::Left, &t.fit(false, 13.5, &page[at + 1..], room), DIM, 1.0);
            }
            None => {
                let t = g.cap(1.2);
                say(c, t, true, 17.5, 52.0, mid, At::Left, &t.fit(true, 17.5, page, room), ink, 1.0);
            }
        }
    }
    // (Not while a value is chosen.)
    if v.choosing.is_none() {
        page_keys(c, g, s.glyphs, &v.words.pages_hint, &p.caps);
    }
    below(c, g, &v.engine);
}

/// The middle of the page keys at the page list's foot.
const PAGE_KEYS: f32 = 892.0;

/// What the header takes of the first drawer.
const HEADER: (f32, f32, f32, f32) = (RAIL_W + 2.0, 4.0, MAIN_W - 4.0, LIST_TOP - 15.0);

fn header(c: &mut Canvas, g: Geo, s: &Scene, live: Option<&Live>) {
    if !c.sees(g.s(HEADER.0), g.s(HEADER.1), g.s(HEADER.2), g.s(HEADER.3)) {
        return;
    }
    let v = &s.view;
    let t = g.cap(1.2);
    let end = TOOLS_END;
    let small = g.cap(1.1);
    let named = LIST_X0 + say(c, t, true, 28.0, LIST_X0, 35.0, At::Left, &t.fit(true, 28.0, &v.heading, end - LIST_X0), WHITE, 1.0) + 14.0;
    // Beside the name, where there is room: the picture's size, or how much was found (with
    // nothing found it is said in the list's place). (Which row of how many one was on stood
    // here until 2026-12-26: the pages are short now, and the slider at the list's right says it.)
    let beside = match &s.find {
        Some(_) if v.lines.is_empty() => String::new(),
        Some(find) => find.count.clone(),
        None => live.filter(|l| l.output.0 > 0).map_or_else(String::new, |l| format!("{} \u{d7} {}", l.output.0, l.output.1)),
    };
    if named + small.wide(true, 13.5, &beside) <= end {
        say(c, small, true, 13.5, named, 38.0, At::Left, &beside, DIM, 1.0);
    }
    if s.find.is_some() {
        search(c, g, (LIST_X0, BAR.0, end, BAR.1), s.find.as_ref(), None);
    }
    for (tool, b) in s.tools.iter().zip(tools(g, &s.tools)) {
        if tool.button == FIND {
            search(c, g, b, None, Some(tool));
            continue;
        }
        let w = tool_cap(small, tool);
        let ink = cap(c, g, (b.0, b.1, b.0 + w, b.3), 0.0);
        say(c, small, true, 12.5, b.0 + w / 2.0, BAR_MID, At::Middle, tool.cap, ink, 1.0);
        say(c, small, true, 13.0, b.0 + w + 7.0, BAR_MID, At::Left, &tool.word, LILAC, 1.0);
    }
    ruled(c, g);
    // The frame rate now, beside the line of the last frames (which the stage draws).
    let Some(l) = live else { return };
    let b = graph();
    tray(c, g);
    let t = g.cap(1.0);
    let w = say(c, t, false, 12.0, LIST_X1 - 12.0, 47.0, At::Right, "FPS", DIM, 1.0);
    say(c, t, true, 28.0, LIST_X1 - 17.0 - w, 42.0, At::Right, &l.fps.to_string(), WHITE, 1.0);
    let time = format!("{}.{} ms", l.tenths / 10, l.tenths % 10);
    say(c, t, false, 12.5, LIST_X1 - 12.0, 67.0, At::Right, &time, LILAC, 1.0);
    if let Some(shown) = l.shown {
        // (The title's own rate first and large; what frame generation shows after it, small.)
        say(c, t, true, 12.5, b[2] + 14.0, 67.0, At::Left, &format!("\u{2192} {shown}"), MINT, 1.0);
    }
}

/// The search's bar at `b` with a glass in front: `find` is what is typed while it is open;
/// `tool`, its word and its key while it waits for a click.
fn search(c: &mut Canvas, g: Geo, b: (f32, f32, f32, f32), find: Option<&Find>, tool: Option<&Tool>) {
    let open = find.is_some();
    let t = g.cap(1.15);
    c.round(g.b(b), g.s(9.0), Paint::Flat(INK), if open { 0.62 } else { 0.42 });
    let (edge, ink, much) = if open { (g.s(1.6).max(1.0), FOCUS, 0.9) } else { (1.0, IVORY, 0.20) };
    c.ring(g.b(b), g.s(9.0), edge, ink, much);
    let (x, y) = (b.0 + 18.0, BAR_MID - 1.5);
    let glass = if open { PEACH } else { LILAC };
    c.ring(g.b((x - 6.5, y - 6.5, x + 5.5, y + 5.5)), g.s(6.0), g.s(1.9), glass, 1.0);
    c.line((g.s(x + 4.0), g.s(y + 4.0)), (g.s(x + 8.5), g.s(y + 8.5)), g.s(2.1), glass, 1.0);
    let left = b.0 + 36.0;
    if let Some(tool) = tool {
        let mut room = b.2 - left - 12.0;
        if !tool.cap.is_empty() {
            let w = tool_cap(t, tool);
            let key = (b.2 - 5.0 - w, BAR_MID - 11.0, b.2 - 5.0, BAR_MID + 11.0);
            let ink = cap(c, g, key, 0.0);
            say(c, t, true, 12.5, key.0 + w / 2.0, BAR_MID, At::Middle, tool.cap, ink, 1.0);
            room = key.0 - left - 8.0;
        }
        say(c, t, false, 15.0, left, BAR_MID, At::Left, &t.fit(false, 15.0, &tool.word, room), LILAC, 1.0);
    }
    let Some(find) = find else { return };
    let room = b.2 - left - 14.0;
    let caret = if find.text.is_empty() {
        say(c, t, false, 15.0, left + 6.0, BAR_MID, At::Left, &t.fit(false, 15.0, &find.hint, room - 6.0), DIM, 1.0);
        left
    } else {
        // (The end of what was typed stays in sight.)
        let mut from = 0;
        while t.wide(true, 16.5, &find.text[from..]) > room
            && let Some(next) = find.text[from..].chars().next()
        {
            from += next.len_utf8();
        }
        left + say(c, t, true, 16.5, left, BAR_MID, At::Left, &find.text[from..], WHITE, 1.0) + 2.0
    };
    c.rect(g.s(caret), g.s(BAR.0 + 7.0), g.s(caret) + g.s(2.0).max(1.0), g.s(BAR.1 - 7.0), FOCUS, 1.0);
}

/// The thin line between a page's header and its list.
fn ruled(c: &mut Canvas, g: Geo) {
    c.rect(g.s(LIST_X0), g.s(94.0), g.s(LIST_X1), g.s(94.0) + 1.0, IVORY, 0.10);
}

/// What the figures at the header's right stand on.
const TRAY: (f32, f32, f32, f32) = (LIST_X1 - 270.0, 20.0, LIST_X1, 80.0);

fn tray(c: &mut Canvas, g: Geo) {
    c.round(g.b(TRAY), g.s(10.0), Paint::Flat(INK), 0.30);
    c.ring(g.b(TRAY), g.s(10.0), 1.0, IVORY, 0.07);
}

/// Where a list that ends at `end` stands, when there is more of it than shows.
fn slider(c: &mut Canvas, g: Geo, end: f32, scroll: f32) {
    if end > LIST_BOTTOM {
        let span = LIST_BOTTOM - LIST_TOP;
        let length = (span * span / (end - LIST_TOP)).max(25.0);
        let most = (end - LIST_BOTTOM).max(1.0);
        let y = LIST_TOP + (span - length) * (scroll / most).clamp(0.0, 1.0);
        c.round(g.b((LIST_X1 + 12.0, LIST_TOP, LIST_X1 + 16.0, LIST_BOTTOM)), g.s(2.0), Paint::Flat(IVORY), 0.06);
        c.round(g.b((LIST_X1 + 12.0, y, LIST_X1 + 16.0, y + length)), g.s(2.0), Paint::Flat(LILAC), 0.55);
    }
}

fn mark_look(s: &Scene, mark: Mark, pending: bool) -> Option<(Rgb, &str)> {
    match (mark, pending) {
        (Mark::None, true) => Some((PINK, "")),
        (Mark::None, false) => None,
        (Mark::Live, _) => Some((MINT, s.words.live.as_str())),
        (Mark::Restart, true) => Some((PEACH, s.words.restart_needed.as_str())),
        (Mark::Restart, false) => Some((DIM, s.words.restart.as_str())),
    }
}

/// Where each of `words` (in small letters) is first found in `text`, as byte places in it.
fn marked(text: &str, words: &[String]) -> Vec<(usize, usize)> {
    // The text in small letters, and for each byte of it the byte place of its letter.
    let mut small = String::with_capacity(text.len());
    let mut place = Vec::with_capacity(text.len() + 1);
    for (at, ch) in text.char_indices() {
        for l in ch.to_lowercase() {
            small.push(l);
            place.extend(std::iter::repeat_n(at, l.len_utf8()));
        }
    }
    place.push(text.len());
    words
        .iter()
        .filter(|w| !w.is_empty())
        .filter_map(|w| small.find(w.as_str()).map(|at| (place[at], at + w.len())))
        .map(|(from, end)| {
            // (To the end of the letter the last byte is of.)
            let last = place[end - 1];
            (from, last + text[last..].chars().next().map_or(0, char::len_utf8))
        })
        .collect()
}

#[allow(clippy::too_many_lines)]
fn rows(c: &mut Canvas, g: Geo, s: &Scene, p: &Pose) {
    let v = &s.view;
    let outer = c.clip();
    if g.area(LIST_LOOSE).meet(outer).empty() {
        return;
    }
    // (The focus outline is not here: it glides over the rows, and the stage draws it.)
    let (ys, end) = tops(&v.lines);
    let inside = indented(&v.lines);
    c.set_clip(g.area((LIST_LOOSE.0, LIST_TOP - 2.0, LIST_LOOSE.2, LIST_BOTTOM + 2.0)).meet(outer));
    if let Some(find) = s.find.as_ref().filter(|_| v.lines.is_empty()) {
        // Nothing to list: a large glass, and why.
        let (x, y) = ((LIST_X0 + LIST_X1) / 2.0, LIST_TOP + 0.36 * (LIST_BOTTOM - LIST_TOP));
        c.ring(g.b((x - 34.0, y - 34.0, x + 22.0, y + 22.0)), g.s(28.0), g.s(6.0), LILAC, 0.30);
        c.line((g.s(x + 14.5), g.s(y + 14.5)), (g.s(x + 33.0), g.s(y + 33.0)), g.s(8.0), LILAC, 0.30);
        let t = g.cap(1.2);
        let tone = if find.none { PEACH } else { DIM };
        say(c, t, true, 18.0, x, y + 72.0, At::Middle, &t.fit(true, 18.0, &find.count, LIST_X1 - LIST_X0), tone, 1.0);
    }
    // How many of the lines that come in one after the other were met.
    let mut coming = 0;
    for (i, line) in v.lines.iter().enumerate() {
        let (mut top, mut bottom) = (ys[i].0 - p.scroll, ys[i].1 - p.scroll);
        if bottom < LIST_TOP - 6.0 || top > LIST_BOTTOM + 6.0 || !c.sees(0.0, g.s(top - 14.0), g.s(WIDTH), g.s(bottom + 14.0)) {
            continue;
        }
        // A sliver of a line at the list's edge is a speck of its text, not a line: left out
        // (the line picked is never one for longer than its glide).
        if i != v.picked && bottom.min(LIST_BOTTOM) - top.max(LIST_TOP) < (bottom - top) * SLIVER {
            continue;
        }
        let on = i == v.picked && !v.in_pages;
        let mut left = LIST_X0 + if inside[i] { INDENT } else { 0.0 };
        let mut shift = 0.0;
        if let Some(cascade) = p.cascade.filter(|x| (x.lines.0..x.lines.1).contains(&i)) {
            let t = cascade.of(coming);
            coming += 1;
            if t <= 0.0 {
                continue;
            }
            let by = cascade.from * (1.0 - t) * anim::CASCADE_RISE;
            top += by;
            bottom += by;
            c.veil(t);
        } else {
            c.veil(1.0);
        }
        if let Some((line, dx, dy)) = p.bump
            && line == i
        {
            shift = dx;
            left += dx;
            top += dy;
            bottom += dy;
        }
        let mid = (top + bottom) / 2.0;
        match line {
            SideLine::Group { title, open, count } => {
                let tile = g.b((left, top + 4.0, LIST_X1, bottom - 4.0));
                if !on {
                    c.round(tile, g.s(RADIUS), Paint::Flat(IVORY), 0.055);
                    c.ring(tile, g.s(RADIUS), 1.0, IVORY, 0.08);
                }
                let dir = if *open { (0.0, 1.0) } else { (1.0, 0.0) };
                chevron(c, g, left + 24.0, mid, 11.0, dir, if on { WHITE } else { LILAC }, 1.0);
                let count_w = say(c, g, false, 14.5, EDGE + shift, mid, At::Right, count, if on { LILAC } else { DIM }, 1.0);
                let room = EDGE - count_w - 20.0 - (left + 44.0);
                say(c, g, true, 19.0, left + 44.0, mid, At::Left, &g.fit(true, 19.0, title, room), WHITE, 1.0);
            }
            SideLine::Heading(title) => {
                let w = say(c, g, true, 13.0, left + 2.0, mid + 4.0, At::Left, &g.fit(true, 13.0, title, 560.0), PEACH, 0.95);
                c.rect(g.s(left + w + 14.0), g.s(mid + 4.0), g.s(LIST_X1), g.s(mid + 4.0) + 1.0, IVORY, 0.08);
            }
            SideLine::Graph { label, value, points } => {
                say(c, g, false, 16.0, left + 26.0, top + 16.0, At::Left, &g.fit(false, 16.0, label, 300.0), LILAC, 1.0);
                say(c, g, true, 16.0, EDGE, top + 16.0, At::Right, value, WHITE, 1.0);
                let most = points.iter().copied().fold(1e-6, f32::max);
                let (x0, x1, base) = (left + 26.0, EDGE, bottom - 8.0);
                let w = (x1 - x0) / points.len().max(1) as f32;
                for (j, &pt) in points.iter().enumerate() {
                    let h = (pt / most).clamp(0.0, 1.0) * 22.0;
                    let x = x0 + j as f32 * w;
                    c.rect(g.s(x), g.s(base - h), g.s(x + (w - 1.0).max(1.0)), g.s(base), MINT, 0.85);
                }
            }
            SideLine::Row { label, dim, pending, default, .. } => {
                let ctl = control_of(g, line);
                let mark = s.marks.get(i).copied().unwrap_or(Mark::None);
                let (pulse, badge) = p.pulse.filter(|x| x.0 == i).map_or((0.0, 0.0), |x| (x.1, x.2));
                // When a change takes effect, and whether this is the default, are said on the row
                // one is on, and where a change waits (2026-12-26, the owner: (words left out)
                //; each row said both).
                let look = mark_look(s, mark, *pending).filter(|_| on || *pending || badge > 0.0);
                let accent = look.map_or(FOCUS, |l| if l.0 == DIM { PEACH } else { l.0 });
                if pulse > 0.0 {
                    let slab = g.b((left - 4.0, top + 5.0, LIST_X1, bottom - 5.0));
                    c.round(slab, g.s(RADIUS - 2.0), Paint::Flat(accent), 0.16 * pulse);
                }
                if !on && i + 1 != v.picked {
                    c.rect(g.s(left + 8.0), g.s(bottom) - 1.0, g.s(LIST_X1), g.s(bottom), IVORY, 0.055);
                }
                // The dot that says when a change takes effect, then the label, then the word.
                if let Some((tone, _)) = look {
                    let r = if *pending { 4.5 } else { 3.5 } + 1.5 * badge;
                    if *pending || badge > 0.0 {
                        c.disc(g.s(left + 13.0), g.s(mid), g.s(r + 4.0), tone, 0.22);
                    }
                    c.disc(g.s(left + 13.0), g.s(mid), g.s(r), tone, if *dim || tone == DIM { 0.55 } else { 1.0 });
                }
                let mut value_left = control_left(g, &ctl);
                if *default && on {
                    let t = g.cap(1.15);
                    let w = t.wide(true, 11.0, &v.words.default) + 14.0;
                    let tag = (value_left - 10.0 - w, mid - 10.0, value_left - 10.0, mid + 10.0);
                    c.round(g.b(tag), g.s(6.0), Paint::Flat(IVORY), 0.07);
                    c.ring(g.b(tag), g.s(6.0), 1.0, IVORY, 0.14);
                    say(c, t, true, 11.0, (tag.0 + tag.2) / 2.0, mid, At::Middle, &v.words.default, DIM, 1.0);
                    value_left = tag.0;
                }
                let room = (value_left - 14.0 - (left + 28.0)).max(40.0);
                let ink = if *dim { TRACK } else if on { IVORY } else { WHITE };
                let size = name_size(g, label, room);
                let shown = g.fit(false, size, label, room);
                for (from, to) in s.find.iter().flat_map(|f| marked(&shown, &f.words)) {
                    // What was searched for, lit in the name.
                    let (a, b) = (g.wide(false, size, &shown[..from]), g.wide(false, size, &shown[..to]));
                    let slab = (left + 28.0 + a - 2.0, mid - 13.0, left + 28.0 + b + 2.0, mid + 13.0);
                    c.round(g.b(slab), g.s(5.0), Paint::Across(PEACH, PINK), 0.34);
                }
                let label_w = say(c, g, false, size, left + 28.0, mid, At::Left, &shown, ink, 1.0);
                if let Some((tone, word)) = look.filter(|l| !l.1.is_empty()) {
                    let t = g.cap(1.15);
                    let w = t.wide(true, 12.0, word);
                    let x = left + 28.0 + label_w + 14.0;
                    if x + w + 16.0 <= value_left - 8.0 {
                        let lit = badge.max(if on || *pending { 0.55 } else { 0.0 });
                        if badge > 0.0 {
                            let pill = (x - 8.0, mid - 11.0, x + w + 8.0, mid + 11.0);
                            c.round(g.b(pill), g.s(11.0), Paint::Flat(tone), 0.20 * badge);
                            c.ring(g.b(pill), g.s(11.0), 1.0, tone, 0.8 * badge);
                        }
                        say(c, t, true, 12.0, x, mid, At::Left, word, mix(tone, IVORY, 0.25 * lit), 0.62 + 0.38 * lit);
                    }
                }
                let value_ink = mix(if *dim { TRACK } else if on { IVORY } else { LILAC }, accent, pulse * 0.85);
                match ctl {
                    Ctl::Switch(x, yes) => {
                        let at = p.knob.filter(|k| k.0 == i).map_or(if yes { 1.0 } else { 0.0 }, |k| k.1);
                        let lit = at.clamp(0.0, 1.0);
                        let pill = (x + shift, mid - 13.0, x + shift + SWITCH_W, mid + 13.0);
                        let fade = if *dim { 0.45 } else { 1.0 };
                        c.round(g.b(pill), g.s(13.0), Paint::Flat(mix(INK, TRACK, 0.35)), 0.9 * fade);
                        c.round(g.b(pill), g.s(13.0), Paint::Across(PEACH, PINK), lit * fade);
                        c.ring(g.b(pill), g.s(13.0), 1.0, mix(TRACK, IVORY, lit), 0.55 * fade);
                        let kx = pill.0 + 13.0 + at.clamp(-0.08, 1.08) * (SWITCH_W - 26.0);
                        c.disc(g.s(kx), g.s(mid) + g.s(1.0), g.s(9.5), INK, 0.25 * fade);
                        c.disc(g.s(kx), g.s(mid), g.s(9.0), mix(LILAC, IVORY, lit), fade);
                        let word = if yes { &v.words.on } else { &v.words.off };
                        say(c, g, true, 15.0, pill.0 - 12.0, mid, At::Right, word, value_ink, 1.0);
                    }
                    Ctl::Arrows(l, r, text) => {
                        for (x, right) in [(l, false), (r, true)] {
                            let push = p.arrow.filter(|a| a.0 == i && a.1 == right).map_or(0.0, |a| a.2);
                            let dir = if right { 1.0 } else { -1.0 };
                            let tone = mix(if on { WHITE } else { DIM }, FOCUS, push);
                            if push > 0.0 {
                                c.disc(g.s(x + shift + dir * 3.0 * push), g.s(mid), g.s(13.0), FOCUS, 0.22 * push);
                            }
                            chevron(c, g, x + shift + dir * 4.0 * push, mid, 11.0 + 2.0 * push, (dir, 0.0), tone, 1.0);
                        }
                        // Where the value stands among those there are, as notches under it.
                        let SideLine::Row { value, values, .. } = line else { continue };
                        let n = values.len();
                        // (On the row one is on alone, and the value stays at one height.)
                        let notched = on && (3..=14).contains(&n);
                        let middle = (l + r) / 2.0 + shift;
                        say(c, g, true, 17.0, middle, mid - 1.0, At::Middle, &text, value_ink, 1.0);
                        if notched && let Some(at) = values.iter().position(|v| v == value) {
                            let each = (110.0 / n as f32).min(14.0);
                            let x0 = middle - each * n as f32 / 2.0;
                            for j in 0..n {
                                let (a, b) = (x0 + each * j as f32 + 1.5, x0 + each * (j + 1) as f32 - 1.5);
                                let y = mid + 15.5;
                                if j == at {
                                    c.round(g.b((a, y - 1.5, b, y + 1.5)), g.s(1.5), Paint::Across(PEACH, PINK), 1.0);
                                } else {
                                    c.round(g.b((a, y - 1.0, b, y + 1.0)), g.s(1.0), Paint::Flat(TRACK), 0.75);
                                }
                            }
                        }
                    }
                    Ctl::Input(x, typing) => {
                        let input = g.b((x + shift, mid - 17.0, EDGE + shift, mid + 17.0));
                        c.round(input, g.s(9.0), Paint::Flat(INK), 0.72);
                        c.ring(input, g.s(9.0), if typing { g.s(2.0).max(1.5) } else { 1.0 }, if typing { FOCUS } else { TRACK }, 1.0);
                        let SideLine::Row { value, .. } = line else { continue };
                        let text = g.fit(true, 16.5, value, INPUT_W - 34.0);
                        let w = say(c, g, true, 16.5, x + shift + 14.0, mid, At::Left, &text, if typing { IVORY } else { value_ink }, 1.0);
                        if typing {
                            c.rect(g.s(x + shift + 17.0 + w), g.s(mid - 10.0), g.s(x + shift + 17.0 + w) + g.s(2.0).max(1.0), g.s(mid + 10.0), FOCUS, 1.0);
                        }
                    }
                    Ctl::Number(x0, x1, at, text) => {
                        // The fill eases to a new value (the pose's knob, as for a switch).
                        let at = p.knob.filter(|k| k.0 == i).map_or(at, |k| k.1.clamp(0.0, 1.0));
                        let bar = (x0 + shift, mid - 3.0, x1 + shift, mid + 3.0);
                        c.round(g.b(bar), g.s(3.0), Paint::Flat(TRACK), 0.7);
                        let kx = bar.0 + (bar.2 - bar.0) * at;
                        c.round(g.b((bar.0, bar.1, kx, bar.3)), g.s(3.0), Paint::Across(PEACH, PINK), 1.0);
                        c.disc(g.s(kx), g.s(mid), g.s(8.5), IVORY, 1.0);
                        say(c, g, true, 16.0, EDGE + shift, mid, At::Right, &text, value_ink, 1.0);
                    }
                    Ctl::Plain(text) => {
                        say(c, g, true, 17.0, EDGE + shift, mid, At::Right, &text, value_ink, 1.0);
                    }
                }
            }
        }
    }
    c.veil(1.0);
    c.set_clip(outer);
    slider(c, g, end, p.scroll);
}

fn details(c: &mut Canvas, g: Geo, s: &Scene) {
    let v = &s.view;
    let b = g.details();
    if !c.sees(b[0], b[1], b[2], b[3]) {
        return;
    }
    let lay = card(g, v);
    let t = g.cap(1.3);
    let x = CARD_X + CARD_PAD;
    let mut y = CARD_TOP + CARD_PAD;
    for line in &lay.title {
        say(c, t, true, 21.0, x, y + 13.0 * t.text, At::Left, line, WHITE, 1.0);
        y += 28.0 * t.text;
    }
    // (Clear of the letters that reach below the line.)
    c.round(g.b((x, y + 2.0, x + 34.0, y + 5.0)), g.s(1.5), Paint::Across(PEACH, PINK), 1.0);
    y += 8.0;
    let step = 22.0 * t.text;
    for line in &lay.help {
        say(c, t, false, 15.5, x, y + step / 2.0, At::Left, line, LILAC, 1.0);
        y += step;
    }
    y += 10.0;
    for (lines, warns) in &lay.notes {
        let tone = if *warns { PEACH } else { LILAC };
        let h = lines.len() as f32 * 20.0 * t.text;
        c.round(g.b((x, y + 2.0, x + 3.0, y + h - 2.0)), g.s(1.5), Paint::Flat(tone), 0.9);
        for (i, line) in lines.iter().enumerate() {
            say(c, t, false, 14.5, x + 14.0, y + (i as f32 + 0.5) * 20.0 * t.text, At::Left, line, tone, 0.95);
        }
        y += h + 8.0;
    }
    let Some((top, first, shown)) = lay.options else { return };
    say(c, t, true, 12.5, x, top + 14.0, At::Left, &v.words.options, PEACH, 0.95);
    let count = format!("{} / {}", v.choosing.or_else(|| v.options.iter().position(|o| o.1)).map_or(0, |i| i + 1), v.options.len());
    if shown < v.options.len() {
        say(c, t, true, 12.5, CARD_END - CARD_PAD, top + 14.0, At::Right, &count, DIM, 1.0);
    }
    for i in 0..shown {
        let (text, set) = &v.options[first + i];
        let b = option_box(top, i);
        let mid = (b.1 + b.3) / 2.0;
        let on = v.choosing == Some(first + i);
        if on {
            c.glow(g.b(b), g.s(9.0), g.s(8.0), FOCUS, 0.30);
            c.round(g.b(b), g.s(9.0), Paint::Across(PINK, PEACH), 1.0);
        } else if *set {
            c.round(g.b(b), g.s(9.0), Paint::Flat(IVORY), 0.06);
        }
        let ink = if on { INK } else if *set { WHITE } else { LILAC };
        if *set {
            let tone = if on { INK } else { MINT };
            let (cx, cy) = (g.s(b.0 + 18.0), g.s(mid));
            c.line((cx - g.s(5.0), cy), (cx - g.s(1.5), cy + g.s(4.0)), g.s(2.0), tone, 1.0);
            c.line((cx - g.s(1.5), cy + g.s(4.0)), (cx + g.s(5.5), cy - g.s(4.5)), g.s(2.0), tone, 1.0);
        }
        let shown_text = t.fit(*set || on, 16.0, text, b.2 - b.0 - 46.0);
        say(c, t, *set || on, 16.0, b.0 + 34.0, mid, At::Left, &shown_text, ink, 1.0);
    }
}

fn footer(c: &mut Canvas, g: Geo, s: &Scene, p: &Pose) {
    let v = &s.view;
    if !c.sees(0.0, g.s(FOOT_RULE), g.s(MAIN_W), g.s(HEIGHT)) {
        return;
    }
    let t = g.cap(1.17);
    let mid = foot_mid(s);
    // What the menu has to say, or what waits for a restart, as a banner over the keys.
    let note = v.foot_note.as_ref().or(s.waiting.as_ref().map(|w| &w.text));
    if let Some(note) = note {
        let middle = (BANNER.1 + BANNER.3) / 2.0;
        c.round(g.b(BANNER), g.s(9.0), Paint::Flat(PEACH), 0.13);
        c.ring(g.b(BANNER), g.s(9.0), 1.0, PEACH, 0.35);
        c.disc(g.s(BANNER.0 + 15.0), g.s(middle), g.s(4.0), PEACH, 1.0);
        let mut end = BANNER.2 - 16.0;
        if let Some(w) = waiting(s) {
            let (now, later) = answers(g, w);
            c.round(g.b(now), g.s(7.0), Paint::Across(PINK, PEACH), 1.0);
            say(c, t, true, 13.0, (now.0 + now.2) / 2.0, middle, At::Middle, &t.fit(true, 13.0, &w.now, 210.0), INK, 1.0);
            c.round(g.b(later), g.s(7.0), Paint::Flat(IVORY), 0.08);
            c.ring(g.b(later), g.s(7.0), 1.0, IVORY, 0.20);
            say(c, t, true, 13.0, (later.0 + later.2) / 2.0, middle, At::Middle, &t.fit(true, 13.0, &w.later, 210.0), WHITE, 1.0);
            end = now.0 - 12.0;
        }
        let text = t.fit(true, 14.0, note, end - BANNER.0 - 28.0);
        say(c, t, true, 14.0, BANNER.0 + 28.0, middle, At::Left, &text, PEACH, 1.0);
    }
    strip(c, g, mid, s.glyphs, &foot(g, s), &p.caps);
}

/// The row of keys: the directions at the left, the buttons at the right.
fn strip(c: &mut Canvas, g: Geo, mid: f32, glyphs: Glyphs, feet: &[Foot], caps: &[f32; CAPS]) {
    let t = g.cap(1.17);
    for (which, b) in direction_caps(mid) {
        let ink = cap(c, g, b, caps[which]);
        let (cx, cy) = ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
        let dir = match which {
            CAP_UP => (0.0, -1.0),
            CAP_DOWN => (0.0, 1.0),
            CAP_LEFT => (-1.0, 0.0),
            _ => (1.0, 0.0),
        };
        chevron(c, g, cx, cy, 9.0, dir, ink, 1.0);
    }
    for f in feet {
        let lit = cap_of(f.key).map_or(0.0, |i| caps[i]);
        match f.cap {
            Some(name) => {
                let ink = cap(c, g, (f.cap_x.0, mid - 14.0, f.cap_x.1, mid + 14.0), lit);
                say(c, t, true, 13.0, (f.cap_x.0 + f.cap_x.1) / 2.0, mid, At::Middle, name, ink, 1.0);
            }
            None => pad_sign(c, g, f.key, glyphs, (f.cap_x.0 + f.cap_x.1) / 2.0, mid, lit),
        }
        say(c, t, true, 13.5, f.word_x, mid, At::Left, &f.word, mix(LILAC, IVORY, lit), 1.0);
    }
}

/// The pill of a change laid out: its box on the canvas, its text as it fits, and the frame
/// rate's change if it is known.
fn pill(g: Geo, side: Side, toast: &ToastPose) -> ((f32, f32, f32, f32), String, Option<String>) {
    let t = g.cap(1.15);
    let fps = toast.fps.filter(|d| *d != 0).map(|d| format!("{d:+} FPS"));
    let more = fps.as_ref().map_or(0.0, |f| t.wide(true, 13.0, f) + 26.0) + toast.undo.as_ref().map_or(0.0, |u| undo_w(t, u) + 12.0);
    let text = t.fit(true, 15.0, &toast.text, CARD_W - 60.0 - more);
    let w = t.wide(true, 15.0, &text) + 58.0 + more;
    // Held against the first drawer's side of the column.
    let x = if side == Side::Right { CARD_END - w } else { CARD_X };
    ((x, 8.0, x + w, 52.0), text, fps)
}

/// How wide the pill's way back is: its key and its word.
fn undo_w(t: Geo, word: &str) -> f32 {
    24.0 + 6.0 + t.wide(true, 12.5, word)
}

/// The pill's box on the canvas, in pixels: for its shadow, and for a click on it.
pub(super) fn pill_box(g: Geo, side: Side, toast: &ToastPose) -> [f32; 4] {
    let b = g.b(pill(g, side, toast).0);
    [b.0, b.1, b.2, b.3]
}

/// The word of a change. It is painted in its place; the stage slides it out and away.
fn toast(c: &mut Canvas, g: Geo, side: Side, toast: &ToastPose) {
    let room = g.pill_room();
    if !c.sees(room[0], room[1], room[2], room[3]) {
        return;
    }
    let t = g.cap(1.15);
    let tone = match toast.sign {
        Sign::Applied => MINT,
        Sign::Saved => PEACH,
        Sign::Refused => PINK,
        Sign::Undone => SKY,
    };
    let (b, text, fps) = pill(g, side, toast);
    let (r, mid) = ((b.3 - b.1) / 2.0, (b.1 + b.3) / 2.0);
    c.round(g.b(b), g.s(r), Paint::Flat(mix(INK, BERRY, 0.5)), 0.97);
    c.ring(g.b(b), g.s(r), 1.0, tone, 0.75);
    // Its sign: a tick for what applied, a turning arrow for what waits for a restart.
    let (cx, cy) = (b.0 + 25.0, mid);
    c.disc(g.s(cx), g.s(cy), g.s(11.0), tone, 0.22);
    let mut line = |a: (f32, f32), b: (f32, f32)| c.line((g.s(cx + a.0), g.s(cy + a.1)), (g.s(cx + b.0), g.s(cy + b.1)), g.s(2.2), tone, 1.0);
    match toast.sign {
        Sign::Applied => {
            line((-5.0, 0.0), (-1.5, 4.0));
            line((-1.5, 4.0), (5.5, -4.5));
        }
        Sign::Saved => {
            c.ring(g.b((cx - 5.5, cy - 5.5, cx + 5.5, cy + 5.5)), g.s(5.5), g.s(2.0), tone, 1.0);
            chevron(c, g, cx + 5.0, cy - 3.0, 6.0, (0.0, -1.0), tone, 1.0);
        }
        Sign::Refused => {
            line((-4.0, -4.0), (4.0, 4.0));
            line((-4.0, 4.0), (4.0, -4.0));
        }
        Sign::Undone => {
            line((-5.5, 0.0), (5.5, 0.0));
            line((-5.5, 0.0), (-1.5, -4.0));
            line((-5.5, 0.0), (-1.5, 4.0));
        }
    }
    say(c, t, true, 15.0, b.0 + 44.0, mid, At::Left, &text, WHITE, 1.0);
    let mut end = b.2 - 11.0;
    if let Some(word) = &toast.undo {
        // The way back: its key and its word.
        let x = end - undo_w(t, word);
        let ink = cap(c, g, (x, mid - 12.0, x + 24.0, mid + 12.0), 0.0);
        say(c, t, true, 12.5, x + 12.0, mid, At::Middle, "U", ink, 1.0);
        say(c, t, true, 12.5, x + 30.0, mid, At::Left, word, LILAC, 1.0);
        end = x - 12.0;
    }
    if let (Some(f), Some(d)) = (&fps, toast.fps) {
        let fw = t.wide(true, 13.0, f) + 16.0;
        let chip = (end - fw, mid - 12.0, end, mid + 12.0);
        let tone = if d > 0 { MINT } else { PINK };
        c.round(g.b(chip), g.s(12.0), Paint::Flat(tone), 0.9);
        say(c, t, true, 13.0, (chip.0 + chip.2) / 2.0, mid, At::Middle, f, INK, 1.0);
    }
}

fn question(c: &mut Canvas, g: Geo, s: &Scene, ask: &Ask) {
    let b = g.main();
    if !c.sees(b[0], b[1], b[2], b[3]) {
        return;
    }
    c.round((b[0], b[1], b[2], b[3]), g.s(CORNER), Paint::Flat(RAIL), 0.82);
    let a = asked(g, ask);
    let t = g.cap(1.2);
    c.glow(g.b(a.frame), g.s(18.0), g.s(14.0), FOCUS, 0.30);
    c.round(g.b(a.frame), g.s(18.0), Paint::Down(mix(PLUM, BERRY, 0.7), PLUM), 1.0);
    c.ring(g.b(a.frame), g.s(18.0), g.s(2.0).max(1.5), FOCUS, 1.0);
    let x = a.frame.0 + 36.0;
    let mut y = a.frame.1 + 36.0;
    let title = t.fit(true, 24.0, &ask.title, a.frame.2 - a.frame.0 - 72.0);
    say(c, t, true, 24.0, x, y + 14.0 * t.text, At::Left, &title, WHITE, 1.0);
    y += 40.0 * t.text;
    for line in &a.text {
        say(c, t, false, 17.0, x, y + 12.5 * t.text, At::Left, line, LILAC, 1.0);
        y += 25.0 * t.text;
    }
    y += 14.0;
    for item in &a.items {
        c.disc(g.s(x + 8.0), g.s(y + 12.5 * t.text), g.s(3.5), PEACH, 1.0);
        say(c, t, false, 16.0, x + 24.0, y + 12.5 * t.text, At::Left, item, WHITE, 1.0);
        y += 25.0 * t.text;
    }
    for (b, word, key, first) in [(a.yes, &ask.yes, 'A', true), (a.no, &ask.no, 'B', false)] {
        let mid = (b.1 + b.3) / 2.0;
        if first {
            c.round(g.b(b), g.s(12.0), Paint::Across(PINK, PEACH), 1.0);
        } else {
            c.round(g.b(b), g.s(12.0), Paint::Flat(IVORY), 0.07);
            c.ring(g.b(b), g.s(12.0), 1.0, IVORY, 0.25);
        }
        let ink = if first { INK } else { WHITE };
        match key_name(key, s.glyphs) {
            Some(name) => {
                let w = t.wide(true, 12.5, name) + 14.0;
                let k = (b.0 + 12.0, mid - 12.0, b.0 + 12.0 + w, mid + 12.0);
                c.round(g.b(k), g.s(6.0), Paint::Flat(INK), if first { 0.85 } else { 0.6 });
                say(c, t, true, 12.5, (k.0 + k.2) / 2.0, mid, At::Middle, name, WHITE, 1.0);
                say(c, t, true, 15.0, (k.2 + b.2) / 2.0, mid, At::Middle, &t.fit(true, 15.0, word, b.2 - k.2 - 16.0), ink, 1.0);
            }
            None => {
                pad_sign(c, g, key, s.glyphs, b.0 + 26.0, mid, 0.0);
                say(c, t, true, 15.0, (b.0 + 44.0 + b.2) / 2.0, mid, At::Middle, &t.fit(true, 15.0, word, b.2 - b.0 - 60.0), ink, 1.0);
            }
        }
    }
}

/// Paints the scene in its pose over the ground, inside the canvas's clip.
pub(super) fn paint(c: &mut Canvas, g: Geo, ground: &[canvas::Px], s: &Scene, p: &Pose) {
    c.restore(ground);
    rail(c, g, s, p);
    header(c, g, s, p.live.as_ref());
    rows(c, g, s, p);
    details(c, g, s);
    footer(c, g, s, p);
    if let Some(t) = &p.toast {
        toast(c, g, s.side, t);
    }
    if let Some(ask) = &s.view.ask {
        question(c, g, s, ask);
    }
}

/// The part of the canvas a line of the list takes, its nudge and its light with it.
fn row_area(g: Geo, lines: &[SideLine], scroll: f32, line: usize) -> Option<Area> {
    let (ys, _) = tops(lines);
    ys.get(line).map(|&(t, b)| g.area((LIST_LOOSE.0, t - scroll - 14.0, LIST_LOOSE.2, b - scroll + 14.0)))
}

/// What of the canvas a change from one pose to another touches, in pixels.
fn posed(g: Geo, s: &Scene, from: &Pose, to: &Pose, out: &mut Vec<Area>) {
    let lines = &s.view.lines;
    if from.scroll != to.scroll || from.cascade != to.cascade {
        out.push(g.area(LIST_LOOSE));
    } else {
        for (a, b, moved) in [
            (from.knob.map(|x| x.0), to.knob.map(|x| x.0), from.knob != to.knob),
            (from.pulse.map(|x| x.0), to.pulse.map(|x| x.0), from.pulse != to.pulse),
            (from.arrow.map(|x| x.0), to.arrow.map(|x| x.0), from.arrow != to.arrow),
            (from.bump.map(|x| x.0), to.bump.map(|x| x.0), from.bump != to.bump),
        ] {
            for line in [a, b].into_iter().flatten().filter(|_| moved) {
                out.extend(row_area(g, lines, to.scroll, line));
            }
        }
    }
    if from.live != to.live {
        out.push(g.area(HEADER));
    }
    if from.caps[..CAP_PREV] != to.caps[..CAP_PREV] {
        out.push(g.area(FOOT));
    }
    if from.caps[CAP_PREV..] != to.caps[CAP_PREV..] {
        out.push(g.area((12.0, PAGE_KEYS - 28.0, RAIL_W - 2.0, PAGE_KEYS + 28.0)));
    }
    if from.toast != to.toast {
        let b = g.pill_room();
        out.push(Area::of(b[0], b[1], b[2], b[3]));
    }
}

/// The keys' strip.
const FOOT: (f32, f32, f32, f32) = (3.0, FOOT_RULE + 2.0, MAIN_W - 3.0, HEIGHT - 3.0);

/// What of the canvas a change from one scene to another touches, in pixels: false if that is
/// not known and all of it has to be painted.
fn told(g: Geo, old: &Scene, new: &Scene, scroll: f32, out: &mut Vec<Area>) -> bool {
    let (a, b) = (&old.view, &new.view);
    let same_look = a.chinese == b.chinese
        && a.text == b.text
        && a.title == b.title
        && a.engine == b.engine
        && a.see == b.see
        && a.pages == b.pages
        && old.words == new.words
        && old.glyphs == new.glyphs
        && old.find.is_some() == new.find.is_some()
        && old.side == new.side
        && a.words.options == b.words.options
        && a.words.on == b.words.on
        && a.words.off == b.words.off
        && a.words.default == b.words.default
        && a.words.pages_hint == b.words.pages_hint;
    if !same_look || a.ask != b.ask {
        return false;
    }
    if b.ask.is_some() {
        // A question lies over the drawer: whatever changed under it, all of it.
        return old == new;
    }
    if a.page != b.page || a.choosing.is_some() != b.choosing.is_some() {
        out.push(g.area((2.0, 4.0, RAIL_W, FOOT_RULE - 2.0)));
    }
    if a.heading != b.heading || old.find != new.find || old.tools != new.tools {
        out.push(g.area(HEADER));
    }
    if a.lines.len() != b.lines.len() || a.heading != b.heading || old.find != new.find {
        out.push(g.area(LIST_LOOSE));
    } else {
        let mut line = |i: usize| out.extend(row_area(g, &b.lines, scroll, i));
        for i in 0..b.lines.len() {
            if a.lines[i] != b.lines[i] || old.marks.get(i) != new.marks.get(i) {
                line(i);
            }
        }
        if a.picked != b.picked || a.in_pages != b.in_pages || a.choosing.is_some() != b.choosing.is_some() {
            // (The line above the one picked has no rule under it.)
            for i in [a.picked, b.picked] {
                line(i);
                line(i.saturating_sub(1));
            }
        }
    }
    if a.help_title != b.help_title || a.help_text != b.help_text || a.options != b.options || a.choosing != b.choosing || a.notes != b.notes {
        let b = g.details();
        out.push(Area::of(b[0], b[1], b[2], b[3]));
    }
    if a.foot_note != b.foot_note || old.waiting != new.waiting || a.words.buttons != b.words.buttons || a.choosing.is_some() != b.choosing.is_some() {
        out.push(g.area(FOOT));
    }
    true
}

/// What has to be painted again to go from one picture to another, in pixels: none if nothing
/// does, the whole canvas if most of it does.
pub(super) fn touched(g: Geo, old: (&Scene, &Pose), new: (&Scene, &Pose)) -> Vec<Area> {
    let (pw, ph) = g.size();
    let whole = Area { x0: 0, y0: 0, x1: pw, y1: ph };
    let mut out: Vec<Area> = Vec::new();
    if !std::ptr::eq(old.0, new.0) && !told(g, old.0, new.0, new.1.scroll, &mut out) {
        return vec![whole];
    }
    posed(g, new.0, old.1, new.1, &mut out);
    merged(whole, out)
}

/// Those parts of a canvas (`whole`) with the ones that overlap as one, so that nothing is painted
/// twice; all of it if they are most of it.
fn merged(whole: Area, mut out: Vec<Area>) -> Vec<Area> {
    out.retain_mut(|a| {
        *a = a.meet(whole);
        !a.empty()
    });
    let mut i = 0;
    while i < out.len() {
        match (i + 1..out.len()).find(|&j| !out[i].meet(out[j]).empty()) {
            Some(j) => {
                let b = out.swap_remove(j);
                let a = out[i];
                out[i] = Area { x0: a.x0.min(b.x0), y0: a.y0.min(b.y0), x1: a.x1.max(b.x1), y1: a.y1.max(b.y1) };
                i = 0;
            }
            None => i += 1,
        }
    }
    if out.iter().map(|a| a.size()).sum::<i64>() * 10 > whole.size() * 8 {
        return vec![whole];
    }
    out
}
