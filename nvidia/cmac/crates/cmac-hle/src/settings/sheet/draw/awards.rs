//! What the achievements look like in this engine (2026-12-22): their page of the F1 menu (the
//! list, one achievement opened, the options) and the pop-up of an unlock. The page is a drawer
//! over the menu's own, laid out by the same measures and painted with the same type, colours and
//! shapes ([`super`]), so that the two are one menu; the card at its side is the menu's second
//! drawer, which pulls further out for an opened one. Like the menu's, each picture is a pure
//! function of what is said (a view) and where everything stands (a pose). The badges are
//! `mudskipper_menu::badge`'s.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use mudskipper_menu::achievements::{TABLE, Totals};
use mudskipper_menu::badge::{self, Kind, Metal};
use mudskipper_menu::input::Rect;

use super::{
    Area, At, BERRY, CAP_DOWN, CAP_PREV, CAP_UP, CAPS, CARD_CORNER, CARD_END, CARD_PAD, CARD_TOP, CARD_X, Canvas, Cascade, DIM, EDGE, FOCUS, FOOT, FOOT_RULE,
    GAP, Geo, Glyphs, HEADER, HEIGHT, INK, IVORY, LILAC, LIST_BOTTOM, LIST_LOOSE, LIST_TOP, LIST_X0, LIST_X1, MAIN_W, MINT, PAGE_KEYS, PEACH, PINK, PLUM, Paint,
    RADIUS, RAIL_W, Rgb, SECOND, SHOWS, SLIVER, SNOW, SWITCH_W, TOOLS_END, TRACK, TRAY, WARM, WHITE, anim, below, brand, canvas, cap, chevron, clear, feet, first, marker_at,
    merged, mix, page_keys, rect, ruled, say, second, slider, strip, tray,
};

// The page's canvas in reference pixels: the menu's two drawers as they are (`super`), and a wider
// card for an opened one beside them.
//
//   0          MAIN_W  CARD_X    CARD_END  OPEN_X              WIDTH
//   +---------------+  +------------+      +------------------+
//   | rail |  list  |  | at a glance|      |  one opened      |
//   +---------------+  +------------+      +------------------+
/// The second drawer pulled further out: one achievement opened.
const OPEN_W: f32 = 720.0;
const OPEN_X: f32 = CARD_END + GAP;
const WIDTH: f32 = OPEN_X + OPEN_W;
pub(in crate::settings::sheet) const ROW_H: f32 = 68.0;
/// The filters stand where the menu's pages do, under the whole at a glance.
const TILE_TOP: f32 = 330.0;
const TILE_H: f32 = 64.0;
/// The row of keys' middle, as the menu's at rest.
const FOOT_MID: f32 = 989.0;

/// The large badge and the light around it, a picture of its own: it grows from its place on the
/// card into the opened one as the card pulls out.
const MEDAL: f32 = 392.0;
const MEDAL_SIZE: f32 = 288.0;
const GLANCE_SIZE: f32 = 148.0;
/// The badge's middle on the card and on the opened one.
const GLANCE_MID: f32 = CARD_TOP + 112.0;
const OPEN_MID: f32 = CARD_TOP + 196.0;
/// How large the medal is on the card, of its own size.
pub(in crate::settings::sheet) const MEDAL_SMALL: f32 = GLANCE_SIZE / MEDAL_SIZE;

type Px = canvas::Px;
type Box4 = (f32, f32, f32, f32);

/// How an achievement stands, as it is said.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(in crate::settings::sheet) enum Status {
    Open,
    /// Complete when it was first seen.
    Before,
    /// Seen to unlock: the date and the time.
    Unlocked(String, String),
}

/// One achievement as it is shown.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(in crate::settings::sheet) struct Line {
    pub(in crate::settings::sheet) id: u32,
    pub(in crate::settings::sheet) name: String,
    pub(in crate::settings::sheet) about: String,
    pub(in crate::settings::sheet) badge: Kind,
    pub(in crate::settings::sheet) metal: Metal,
    pub(in crate::settings::sheet) score: u16,
    pub(in crate::settings::sheet) percent: u8,
    /// "3 of 52", or the percentage where the steps are not certain; empty for one without steps.
    pub(in crate::settings::sheet) progress: String,
    pub(in crate::settings::sheet) status: Status,
    /// Its name and description are covered; true once revealed as well.
    pub(in crate::settings::sheet) covered: bool,
}

/// What has the keys.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::settings::sheet) enum Front {
    List,
    /// The picked one opened beside the list.
    Detail,
    /// The options on the card, this one picked.
    Options(usize),
}

/// The words that stay the same while the page is open.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(in crate::settings::sheet) struct Words {
    /// The menu's own name, over the filters as over its pages.
    pub(in crate::settings::sheet) brand: String,
    pub(in crate::settings::sheet) heading: String,
    pub(in crate::settings::sheet) place: String,
    pub(in crate::settings::sheet) filters: [String; 4],
    pub(in crate::settings::sheet) filter_hint: String,
    pub(in crate::settings::sheet) before: String,
    pub(in crate::settings::sheet) before_short: String,
    pub(in crate::settings::sheet) before_about: String,
    pub(in crate::settings::sheet) unlocked: String,
    pub(in crate::settings::sheet) unlocked_about: String,
    pub(in crate::settings::sheet) going: String,
    pub(in crate::settings::sheet) going_about: String,
    pub(in crate::settings::sheet) locked: String,
    pub(in crate::settings::sheet) locked_about: String,
    pub(in crate::settings::sheet) tiers: [String; 4],
    pub(in crate::settings::sheet) progress: String,
    pub(in crate::settings::sheet) nothing: String,
    pub(in crate::settings::sheet) options: String,
    pub(in crate::settings::sheet) names: String,
    /// The headings over the nearest to done and over the last ones unlocked.
    pub(in crate::settings::sheet) near: String,
    pub(in crate::settings::sheet) latest: String,
    pub(in crate::settings::sheet) on: String,
    pub(in crate::settings::sheet) off: String,
}

/// What the page says.
#[derive(Clone, PartialEq, Debug)]
pub(in crate::settings::sheet) struct View {
    pub(in crate::settings::sheet) see: u8,
    pub(in crate::settings::sheet) text: f32,
    pub(in crate::settings::sheet) chinese: bool,
    pub(in crate::settings::sheet) glyphs: Glyphs,
    pub(in crate::settings::sheet) words: Arc<Words>,
    pub(in crate::settings::sheet) totals: Totals,
    /// "11 in progress"; none with none.
    pub(in crate::settings::sheet) started: Option<String>,
    pub(in crate::settings::sheet) counts: [usize; 4],
    /// Bronze, silver and gold: how many are complete, and of how many.
    pub(in crate::settings::sheet) tiers: [(usize, usize); 3],
    pub(in crate::settings::sheet) filter: usize,
    pub(in crate::settings::sheet) order: String,
    pub(in crate::settings::sheet) rows: Arc<Vec<Line>>,
    pub(in crate::settings::sheet) picked: usize,
    /// Where the list is to stand scrolled.
    pub(in crate::settings::sheet) scroll: f32,
    pub(in crate::settings::sheet) front: Front,
    /// Which of the game's own are complete, for the crown's page.
    pub(in crate::settings::sheet) done: Arc<Vec<bool>>,
    /// The nearest to done, and the last ones unlocked.
    pub(in crate::settings::sheet) near: Arc<Vec<Line>>,
    pub(in crate::settings::sheet) latest: Arc<Vec<Line>>,
    /// Each option: its name, what it does, whether it is on.
    pub(in crate::settings::sheet) options: Vec<(String, String, bool)>,
    /// The foot's buttons: a word and its key, as the menu's.
    pub(in crate::settings::sheet) buttons: Vec<(String, char)>,
}

/// Where everything that is painted moving stands. (The page itself, the focus outline, the
/// filter's marker, the card's width and the medal are the stage's.)
#[derive(Clone, PartialEq, Debug)]
pub(in crate::settings::sheet) struct Pose {
    pub(in crate::settings::sheet) scroll: f32,
    pub(in crate::settings::sheet) cascade: Option<Cascade>,
    /// How far the rings and bars have filled, 0 to 1.
    pub(in crate::settings::sheet) fill: f32,
    /// The same for an opened one's bar, and how far its words have come.
    pub(in crate::settings::sheet) grow: f32,
    pub(in crate::settings::sheet) come: f32,
    /// An option's knob on its way: which, and where it is, 0 off to 1 on.
    pub(in crate::settings::sheet) knob: Option<(usize, f32)>,
    pub(in crate::settings::sheet) caps: [f32; CAPS],
}

impl Pose {
    pub(in crate::settings::sheet) fn rest(v: &View) -> Self {
        Self { scroll: v.scroll, cascade: None, fill: 1.0, grow: 1.0, come: 1.0, knob: None, caps: [0.0; CAPS] }
    }
}

/// What a mouse can press.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::settings::sheet) enum Hot {
    Row(usize),
    Filter(usize),
    Option(usize),
    /// A button of the foot, by its key.
    Key(char),
    /// The picture on the card: opens it.
    Open,
    /// One of those named on the card: opens that one.
    Go(u32),
    Step(bool),
}

/// The large badge of an opened one.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(in crate::settings::sheet) struct Medal {
    badge: Kind,
    metal: Metal,
    /// It stands in its metal's light.
    lit: bool,
}

impl Medal {
    pub(in crate::settings::sheet) fn lit(self) -> bool {
        self.lit
    }
}

impl View {
    pub(in crate::settings::sheet) fn geo(&self, w: u32, h: u32) -> Geo {
        Geo { k: (w as f32 / 1920.0).min(h as f32 / 1080.0), text: self.text.clamp(1.0, 1.4), chinese: self.chinese }
    }

    /// The medal of the one that is opened.
    pub(in crate::settings::sheet) fn medal(&self) -> Option<Medal> {
        self.picked_medal().filter(|_| self.front == Front::Detail)
    }

    /// The medal the one picked has once it is opened.
    pub(in crate::settings::sheet) fn picked_medal(&self) -> Option<Medal> {
        let l = self.rows.get(self.picked)?;
        Some(Medal { badge: l.badge, metal: l.metal, lit: l.percent == 100 })
    }
}

/// How far the list of `n` rows stands scrolled so that `picked` shows whole with the row after it
/// and the one before, moved no further than that takes from `from` ([`super::scroll_to`]).
pub(in crate::settings::sheet) fn scroll_for(n: usize, picked: usize, from: f32) -> f32 {
    let seen = LIST_BOTTOM - LIST_TOP;
    let most = (n as f32 * ROW_H - seen).max(0.0);
    let top = picked as f32 * ROW_H;
    let below = top + ROW_H * if picked + 1 < n { 2.0 } else { 1.0 };
    from.clamp(0.0, most).min((top - ROW_H).max(0.0)).max(below - seen).clamp(0.0, most)
}

/// Where the focus outline belongs on the first drawer: round the row picked.
pub(in crate::settings::sheet) fn ring_of(v: &View) -> [f32; 4] {
    let y = LIST_TOP + v.picked as f32 * ROW_H - v.scroll;
    [LIST_X0 - 8.0, y + 3.0, LIST_X1 + 4.0, y + ROW_H - 3.0]
}

/// The marker of the filter that is on, standing at `at` (in filters), and the bar at its left.
pub(in crate::settings::sheet) fn marker(at: f32) -> ([f32; 4], [f32; 4]) {
    marker_at(TILE_TOP, TILE_H, 4, at)
}

fn tile(i: usize) -> (f32, f32) {
    let y = TILE_TOP + i as f32 * TILE_H;
    (y, y + TILE_H)
}

// ---------------------------------------------------------------- the ground

/// The canvas's size in pixels.
pub(in crate::settings::sheet) fn size(g: Geo) -> (i32, i32) {
    ((WIDTH * g.k).round() as i32, g.size().1)
}

/// The opened one's card on the canvas, in whole pixels.
pub(in crate::settings::sheet) fn open(g: Geo) -> [f32; 4] {
    let (w, h) = size(g);
    [(OPEN_X * g.k).round(), (CARD_TOP * g.k).round(), w as f32, h as f32]
}

/// The drawers with nothing on them, as the menu's own ([`super::ground`]).
pub(in crate::settings::sheet) fn ground(g: Geo, see: u8) -> Canvas {
    let (pw, ph) = size(g);
    let mut c = Canvas::new(pw, ph);
    c.px.fill(clear());
    let alpha = (255.0 * (1.0 - f32::from(see.min(99)) / 100.0)).round() as u8;
    first(&mut c, g, alpha);
    second(&mut c, g, g.details(), alpha);
    second(&mut c, g, open(g), alpha);
    c
}

// ---------------------------------------------------------------- shapes

/// A badge's pixels at `size`, kept; the colour times the alpha, as [`Canvas::stamp`] takes it.
fn badge_at(kind: Kind, size: i32) -> Arc<Vec<Px>> {
    type Kept = HashMap<(Kind, i32), Arc<Vec<Px>>>;
    static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
    let mut held = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let kept = held.get_or_insert_with(HashMap::new);
    if let Some(p) = kept.get(&(kind, size)) {
        return Arc::clone(p);
    }
    // (Some thirty are in sight at a time; a size for each output and page.)
    if kept.len() > 400 {
        kept.clear();
    }
    let times = |p: [u8; 4]| {
        let m = |c: u8| (u32::from(c) * u32::from(p[3]) / 255) as u8;
        [m(p[0]), m(p[1]), m(p[2]), p[3]]
    };
    let made = Arc::new(badge::paint(kind, size.max(0) as u32).into_iter().map(times).collect::<Vec<_>>());
    kept.insert((kind, size), Arc::clone(&made));
    made
}

/// Draws a badge `size` wide with its middle at `(cx, cy)`, all in reference pixels.
fn stamp_badge(c: &mut Canvas, g: Geo, kind: Kind, cx: f32, cy: f32, size: f32, a: f32) {
    let px = g.s(size).round() as i32;
    if px < 4 || !c.sees(g.s(cx) - px as f32, g.s(cy) - px as f32, g.s(cx) + px as f32, g.s(cy) + px as f32) {
        return;
    }
    let at = |v: f32| (g.s(v) - px as f32 / 2.0).round() as i32;
    c.stamp(at(cx), at(cy), px, &badge_at(kind, px), a);
}

fn light(metal: Metal) -> Rgb {
    let c = metal.colours().0;
    (c[0], c[1], c[2])
}

fn deep(metal: Metal) -> Rgb {
    let c = metal.colours().1;
    (c[0], c[1], c[2])
}

/// The light a complete one's badge stands in, `size` its badge's.
fn halo(c: &mut Canvas, g: Geo, cx: f32, cy: f32, size: f32, metal: Metal) {
    // (Under the badge's teeth, so that the light stands between them too.)
    let r = size * 0.43;
    c.glow(g.b((cx - r, cy - r, cx + r, cy + r)), g.s(r), g.s(size * 0.236), light(metal), 0.42);
}

/// A ring's part from the top with the clock, `share` of it, over a dim whole one.
#[allow(clippy::too_many_arguments)]
fn donut(c: &mut Canvas, g: Geo, cx: f32, cy: f32, r: f32, t: f32, share: f32, from: Rgb, to: Rgb) {
    let (cx, cy, r, t) = (g.s(cx), g.s(cy), g.s(r), g.s(t));
    let area = Area::of(cx - r - 1.0, cy - r - 1.0, cx + r + 1.0, cy + r + 1.0).meet(c.clip());
    let (dim, from, to) = (mix(INK, TRACK, 0.55), canvas::themed(from), canvas::themed(to));
    for y in area.y0..area.y1 {
        for x in area.x0..area.x1 {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let d = dx.hypot(dy);
            let cover = (r + 0.5 - d).clamp(0.0, 1.0) * (d - (r - t) + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let turn = (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.0);
            // Its end is a pixel soft.
            let lit = ((share - turn) * std::f32::consts::TAU * d + 0.5).clamp(0.0, 1.0) * f32::from(u8::from(share > 0.0));
            let rgb = canvas::blend(dim, canvas::blend(from, to, turn), lit);
            let a = cover * (0.75 + 0.25 * lit);
            let p = &mut c.px[(y * c.w + x) as usize];
            let over = |under: u8, own: u8| (f32::from(under) + (f32::from(own) - f32::from(under)) * a).round() as u8;
            *p = [over(p[0], rgb.0), over(p[1], rgb.1), over(p[2], rgb.2), over(p[3], 255)];
        }
    }
}

/// A progress bar filled to `at` of 1.
fn bar(c: &mut Canvas, g: Geo, b: Box4, at: f32, full: bool) {
    let r = (b.3 - b.1) / 2.0;
    c.round(g.b(b), g.s(r), Paint::Flat(mix(INK, TRACK, 0.55)), 0.9);
    if at > 0.0 {
        let end = b.0 + (b.2 - b.0) * at.clamp(0.0, 1.0);
        let (from, to) = if full { (MINT, mix(MINT, IVORY, 0.35)) } else { (PEACH, PINK) };
        c.round(g.b((b.0, b.1, end.max(b.0 + 2.0 * r), b.3)), g.s(r), Paint::Across(from, to), 1.0);
    }
}

fn tick(c: &mut Canvas, g: Geo, cx: f32, cy: f32, size: f32, rgb: Rgb) {
    let p = |x: f32, y: f32| (g.s(cx + x * size), g.s(cy + y * size));
    let t = g.s(size * 0.22).max(1.4);
    c.line(p(-0.5, 0.02), p(-0.13, 0.38), t, rgb, 1.0);
    c.line(p(-0.13, 0.38), p(0.52, -0.38), t, rgb, 1.0);
}

/// "15 G" in a tier's colours, its right edge at `x`; gives its left edge.
fn score(c: &mut Canvas, g: Geo, size: f32, x: f32, mid: f32, score: u16, metal: Metal, dim: bool) -> f32 {
    let ink = if dim { DIM } else { light(metal) };
    let w = say(c, g, true, size, x, mid, At::Right, &format!("{score} G"), ink, 1.0);
    x - w
}

/// A band of light across a disc, from its upper left to its lower right; adds to what is there.
fn shine(c: &mut Canvas, g: Geo, cx: f32, cy: f32, r: f32, at: f32) {
    let (cx, cy, r) = (g.s(cx), g.s(cy), g.s(r));
    let area = Area::of(cx - r, cy - r, cx + r, cy + r).meet(c.clip());
    let line = (at * 2.6 - 1.3) * r * std::f32::consts::SQRT_2;
    for y in area.y0..area.y1 {
        for x in area.x0..area.x1 {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            if dx.hypot(dy) > r {
                continue;
            }
            let off = ((dx + dy * 0.6) / 1.17 - line).abs() / (r * 0.22);
            if off < 1.0 {
                let add = ((1.0 - off) * (1.0 - off) * 120.0) as u8;
                let p = &mut c.px[(y * c.w + x) as usize];
                for v in &mut p[..3] {
                    *v = v.saturating_add(add);
                }
            }
        }
    }
}

// ---------------------------------------------------------------- the medal

/// The medal's picture is this many pixels square.
pub(in crate::settings::sheet) fn medal_size(g: Geo) -> i32 {
    (MEDAL * g.k).round() as i32
}

/// Its middle's height on the output from the card's top, in reference pixels: on the card, and
/// on the opened one.
pub(in crate::settings::sheet) const MEDAL_AT: (f32, f32) = (GLANCE_MID - CARD_TOP, OPEN_MID - CARD_TOP);

/// The medal with its light, on nothing.
pub(in crate::settings::sheet) fn medal(g: Geo, m: Medal) -> Canvas {
    let n = medal_size(g);
    let mut c = Canvas::new(n, n);
    // (Clear, but of the colour that is laid on it, so that no soft edge has black in it.)
    let base = if m.lit { light(m.metal) } else { canvas::themed(PLUM) };
    c.px.fill([base.0, base.1, base.2, 0]);
    if m.lit {
        halo(&mut c, g, MEDAL / 2.0, MEDAL / 2.0, MEDAL_SIZE, m.metal);
    }
    stamp_badge(&mut c, g, m.badge, MEDAL / 2.0, MEDAL / 2.0, MEDAL_SIZE, 1.0);
    c
}

/// The light that passes over a complete one: 0 before it, 1 past it.
pub(in crate::settings::sheet) fn medal_shine(c: &mut Canvas, g: Geo, at: f32) {
    if at > 0.0 && at < 1.0 {
        shine(c, g, MEDAL / 2.0, MEDAL / 2.0, MEDAL_SIZE / 2.0 * 0.95, at);
    }
}

// ---------------------------------------------------------------- the first drawer

fn rail(c: &mut Canvas, g: Geo, v: &View, p: &Pose) {
    if !c.sees(0.0, 0.0, g.s(RAIL_W), g.s(FOOT_RULE)) {
        return;
    }
    brand(c, g, &v.words.brand);
    // The whole at a glance: a ring, how many, the score.
    let t = &v.totals;
    let (mid, cy, r) = (RAIL_W / 2.0, WHOLE_MID, 68.0);
    let share = t.complete as f32 / t.total.max(1) as f32;
    if share >= 1.0 {
        c.glow(g.b((mid - r, cy - r, mid + r, cy + r)), g.s(r), g.s(18.0), MINT, 0.35);
    }
    donut(c, g, mid, cy, r, 12.0, share * p.fill, PINK, PEACH);
    let big = g.cap(1.1);
    let percent = (t.percent() as f32 * p.fill).round() as u32;
    say(c, big, true, 34.0, mid, cy - 8.0, At::Middle, &format!("{percent}%"), WHITE, 1.0);
    say(c, big, true, 14.0, mid, cy + 20.0, At::Middle, &format!("{} / {}", t.complete, t.total), LILAC, 1.0);
    let small = g.cap(1.15);
    say(c, small, true, 20.0, mid, cy + 94.0, At::Middle, &format!("{} / {} G", (t.score as f32 * p.fill).round(), t.score_total), PEACH, 1.0);
    if let Some(started) = &v.started {
        say(c, small, false, 13.5, mid, cy + 119.0, At::Middle, &small.fit(false, 13.5, started, RAIL_W - 36.0), DIM, 1.0);
    }
    // The filters, as the menu's pages (the marker of the one that is on is the stage's).
    for (i, word) in v.words.filters.iter().enumerate() {
        let (y0, y1) = tile(i);
        let mid = (y0 + y1) / 2.0;
        let near = if i == v.filter { 1.0 } else { 0.0 };
        say(c, g.cap(1.1), true, 13.0, 34.0, mid, At::Middle, &(i + 1).to_string(), mix(TRACK, PEACH, near), 1.0);
        let t = g.cap(1.2);
        let w = say(c, t, true, 14.0, RAIL_W - 28.0, mid, At::Right, &v.counts[i].to_string(), mix(DIM, PEACH, near), 1.0);
        let word = t.fit(true, 17.5, word, RAIL_W - 28.0 - w - 10.0 - 52.0);
        say(c, t, true, 17.5, 52.0, mid, At::Left, &word, mix(LILAC, WHITE, near), 1.0);
    }
    page_keys(c, g, v.glyphs, &v.words.filter_hint, &p.caps);
    below(c, g, &v.words.place);
}

/// The middle of the ring on the page list.
const WHOLE_MID: f32 = 178.0;

fn header(c: &mut Canvas, g: Geo, v: &View) {
    if !c.sees(g.s(HEADER.0), g.s(HEADER.1), g.s(HEADER.2), g.s(HEADER.3)) {
        return;
    }
    let t = g.cap(1.2);
    let room = TOOLS_END - LIST_X0;
    say(c, t, true, 30.0, LIST_X0, 44.0, At::Left, &t.fit(true, 30.0, &v.words.heading, room), WHITE, 1.0);
    let n = v.rows.len();
    let at = if n > 0 { v.picked + 1 } else { 0 };
    let small = g.cap(1.1);
    let under = if n > 0 { format!("{at} / {n}  \u{b7}  {}", v.order) } else { v.order.clone() };
    say(c, small, true, 13.5, LIST_X0, SECOND, At::Left, &small.fit(true, 13.5, &under, room), DIM, 1.0);
    ruled(c, g);
    // The metals won, where the menu's own pages have the frame rate.
    tray(c, g);
    let t = g.cap(1.0);
    let words = v.tiers.map(|(done, all)| (done.to_string(), format!("/ {all}")));
    // (Each as wide as what it says, with the same room between them.)
    let wide = words.each_ref().map(|(done, all)| 38.0 + t.wide(true, 19.0, done) + t.wide(false, 12.5, all));
    let room = ((TRAY.2 - TRAY.0) - wide.iter().sum::<f32>()) / 4.0;
    let (mut x, mid) = (TRAY.0 + room, (TRAY.1 + TRAY.3) / 2.0);
    for (i, metal) in [Metal::Bronze, Metal::Silver, Metal::Gold].into_iter().enumerate() {
        let won = v.tiers[i].0 > 0;
        stamp_badge(c, g, Kind::Done(metal), x + 15.0, mid, 30.0, if won { 1.0 } else { 0.45 });
        let w = say(c, t, true, 19.0, x + 35.0, mid - 1.0, At::Left, &words[i].0, if won { WHITE } else { DIM }, 1.0);
        say(c, t, false, 12.5, x + 38.0 + w, mid + 1.5, At::Left, &words[i].1, DIM, 1.0);
        x += wide[i] + room;
    }
}

fn list(c: &mut Canvas, g: Geo, v: &View, p: &Pose) {
    let outer = c.clip();
    if g.area(LIST_LOOSE).meet(outer).empty() {
        return;
    }
    if v.rows.is_empty() {
        let t = g.cap(1.2);
        let mid = (LIST_X0 + LIST_X1) / 2.0;
        stamp_badge(c, g, Kind::Locked, mid, 400.0, 120.0, 0.8);
        for (i, line) in t.wrap(false, 18.0, &v.words.nothing, 480.0, 3).iter().enumerate() {
            say(c, t, false, 18.0, mid, 500.0 + i as f32 * 27.0 * t.text, At::Middle, line, LILAC, 1.0);
        }
        return;
    }
    // (The focus outline glides over the rows, and the stage draws it.)
    c.set_clip(g.area((LIST_LOOSE.0, LIST_TOP - 2.0, LIST_LOOSE.2, LIST_BOTTOM + 2.0)).meet(outer));
    let mut coming = 0;
    for (i, l) in v.rows.iter().enumerate() {
        let mut y = LIST_TOP + i as f32 * ROW_H - p.scroll;
        // (A sliver at the list's edge is left out, as in the menu's lists.)
        let sliver = y.max(LIST_TOP) + ROW_H * SLIVER > (y + ROW_H).min(LIST_BOTTOM);
        if sliver && i != v.picked || y + ROW_H < LIST_TOP - 4.0 || y > LIST_BOTTOM + 4.0 {
            continue;
        }
        let mut come = 1.0;
        if let Some(cascade) = p.cascade {
            come = cascade.of(coming);
            coming += 1;
            if come <= 0.0 {
                continue;
            }
            y += cascade.from * (1.0 - come) * anim::CASCADE_RISE;
        }
        if !c.sees(0.0, g.s(y - 2.0), g.s(MAIN_W), g.s(y + ROW_H + 2.0)) {
            continue;
        }
        c.veil(come);
        row(c, g, v, p, i, l, y);
    }
    c.veil(1.0);
    c.set_clip(outer);
    slider(c, g, LIST_TOP + v.rows.len() as f32 * ROW_H, p.scroll);
}

fn row(c: &mut Canvas, g: Geo, v: &View, p: &Pose, i: usize, l: &Line, y: f32) {
    let (mid, on) = (y + ROW_H / 2.0, i == v.picked);
    if !on && i + 1 != v.picked {
        c.rect(g.s(LIST_X0 + 68.0), g.s(y + ROW_H) - 1.0, g.s(LIST_X1), g.s(y + ROW_H), IVORY, 0.055);
    }
    let complete = l.percent == 100;
    stamp_badge(c, g, l.badge, LIST_X0 + 31.0, mid, 48.0, 1.0);
    let t = g.cap(1.2);
    // The right column: the score over how it stands.
    let (up, down) = (mid - 11.5, mid + 12.5);
    let left = if l.score > 0 { score(c, t, 16.5, EDGE, up, l.score, l.metal, !complete) } else { EDGE };
    let under = match &l.status {
        Status::Unlocked(date, _) => {
            let w = say(c, t, false, 13.5, EDGE, down, At::Right, date, MINT, 1.0);
            tick(c, g, EDGE - w - 13.0, down, 11.0, MINT);
            EDGE - w - 22.0
        }
        Status::Before => {
            let word = t.fit(false, 13.5, &v.words.before_short, 180.0);
            let w = say(c, t, false, 13.5, EDGE, down, At::Right, &word, LILAC, 1.0);
            tick(c, g, EDGE - w - 13.0, down, 11.0, LILAC);
            EDGE - w - 22.0
        }
        Status::Open if l.percent > 0 => {
            let w = say(c, t, true, 13.5, EDGE, down, At::Right, &l.progress, PEACH, 1.0);
            let b = (EDGE - w - 12.0 - 96.0, down - 3.0, EDGE - w - 12.0, down + 3.0);
            bar(c, g, b, f32::from(l.percent) / 100.0 * p.fill, false);
            b.0
        }
        Status::Open => EDGE,
    };
    let x = LIST_X0 + 68.0;
    let ink = if on { IVORY } else if complete || l.percent > 0 { WHITE } else { LILAC };
    say(c, t, true, 18.0, x, up, At::Left, &t.fit(true, 18.0, &l.name, left - 16.0 - x), ink, 1.0);
    let ink = if on { LILAC } else { DIM };
    say(c, t, false, 14.5, x, down, At::Left, &t.fit(false, 14.5, &l.about, under - 18.0 - x), ink, 1.0);
}

// ---------------------------------------------------------------- the card

/// The word and the colour of how one stands, and what more there is to say of it.
fn standing<'a>(v: &'a View, l: &'a Line) -> (Rgb, &'a str, String) {
    match &l.status {
        Status::Unlocked(date, time) => (MINT, &v.words.unlocked, v.words.unlocked_about.replace("{0}", date).replace("{1}", time)),
        Status::Before => (LILAC, &v.words.before, v.words.before_about.clone()),
        Status::Open if l.percent > 0 => (PEACH, &v.words.going, v.words.going_about.clone()),
        Status::Open => (DIM, &v.words.locked, v.words.locked_about.clone()),
    }
}

/// "Bronze · 15 G".
fn tier(v: &View, l: &Line) -> String {
    let word = &v.words.tiers[match l.metal {
        Metal::Bronze => 0,
        Metal::Silver => 1,
        Metal::Gold => 2,
        Metal::Crown => 3,
    }];
    if l.score > 0 { format!("{word}  \u{b7}  {} G", l.score) } else { word.clone() }
}

fn tier_ink(l: &Line) -> Rgb {
    mix(deep(l.metal), light(l.metal), 0.65)
}

/// Where what is named under the picked one begins on the card, and how many of each there is
/// room for.
fn sections(g: Geo) -> (f32, usize) {
    let t = g.cap(1.25).text;
    let top = 590.0 + (t - 1.0) * 160.0;
    let each = ((HEIGHT - CARD_PAD - top - 2.0 * SECTION_H - 14.0) / (2.0 * NAMED_H)).floor().max(0.0);
    (top, (each as usize).min(3))
}

const SECTION_H: f32 = 34.0;
const NAMED_H: f32 = 46.0;

/// What is named on the card, each with its box: the nearest to done, then the last unlocked.
fn named<'a>(g: Geo, v: &'a View) -> (Vec<(f32, &'a str)>, Vec<(Box4, &'a Line)>) {
    let (mut y, each) = sections(g);
    let (mut titles, mut out) = (Vec::new(), Vec::new());
    for (title, lines) in [(&v.words.near, &v.near), (&v.words.latest, &v.latest)] {
        if lines.is_empty() || each == 0 {
            continue;
        }
        titles.push((y, title.as_str()));
        y += SECTION_H;
        for l in lines.iter().take(each) {
            out.push(((CARD_X + CARD_PAD - 8.0, y, CARD_END - CARD_PAD + 8.0, y + NAMED_H), l));
            y += NAMED_H;
        }
        y += 14.0;
    }
    (titles, out)
}

/// The card beside the list: the picked one at a glance, then the nearest to done and the last
/// ones unlocked.
fn glance(c: &mut Canvas, g: Geo, v: &View, p: &Pose) {
    let t = g.cap(1.25);
    let (mid, room) = ((CARD_X + CARD_END) / 2.0, CARD_END - CARD_X - 2.0 * CARD_PAD);
    if let Some(l) = v.rows.get(v.picked) {
        if l.percent == 100 {
            halo(c, g, mid, GLANCE_MID, GLANCE_SIZE, l.metal);
        }
        stamp_badge(c, g, l.badge, mid, GLANCE_MID, GLANCE_SIZE, 1.0);
        let mut y = 298.0;
        for line in t.wrap(true, 23.0, &l.name, room, 2) {
            say(c, t, true, 23.0, mid, y, At::Middle, &line, WHITE, 1.0);
            y += 30.0 * t.text;
        }
        say(c, t, true, 14.5, mid, y - 1.0, At::Middle, &t.fit(true, 14.5, &tier(v, l), room), tier_ink(l), 1.0);
        y += 28.0 * t.text;
        for line in t.wrap(false, 16.0, &l.about, room, 4) {
            say(c, t, false, 16.0, mid, y, At::Middle, &line, LILAC, 1.0);
            y += 22.0 * t.text;
        }
        y += 14.0;
        let (tone, word, _) = standing(v, l);
        match &l.status {
            Status::Open if l.percent > 0 => {
                bar(c, g, (CARD_X + CARD_PAD, y - 3.0, CARD_END - CARD_PAD, y + 5.0), f32::from(l.percent) / 100.0 * p.fill, false);
                y += 24.0;
                let w = say(c, t, true, 15.0, CARD_END - CARD_PAD, y, At::Right, &l.progress, WHITE, 1.0);
                say(c, t, true, 15.0, CARD_X + CARD_PAD, y, At::Left, &t.fit(true, 15.0, word, room - w - 12.0), tone, 1.0);
            }
            _ => {
                let text = match &l.status {
                    Status::Unlocked(date, time) => format!("{word}  \u{b7}  {date}  {time}"),
                    _ => word.to_owned(),
                };
                let text = t.fit(true, 15.0, &text, room - 30.0);
                let done = l.percent == 100;
                let w = say(c, t, true, 15.0, mid + if done { 9.0 } else { 0.0 }, y, At::Middle, &text, tone, 1.0);
                if done {
                    tick(c, g, mid - w / 2.0 - 4.0, y, 12.0, tone);
                }
            }
        }
    }
    if v.rows.is_empty() {
        metals(c, g, v, p);
    }
    let (titles, lines) = named(g, v);
    let s = g.cap(1.2);
    for (y, title) in titles {
        let title = s.fit(true, 12.5, title, room);
        let w = say(c, s, true, 12.5, CARD_X + CARD_PAD, y + 14.0, At::Left, &title, PEACH, 0.95);
        c.rect(g.s(CARD_X + CARD_PAD + w + 12.0), g.s(y + 14.0), g.s(CARD_END - CARD_PAD), g.s(y + 14.0) + 1.0, IVORY, 0.08);
    }
    for (b, l) in lines {
        let mid = (b.1 + b.3) / 2.0;
        stamp_badge(c, g, l.badge, b.0 + 26.0, mid, 34.0, 1.0);
        let (x, end) = (b.0 + 54.0, b.2 - 8.0);
        let left = match &l.status {
            Status::Unlocked(date, _) => end - say(c, s, false, 13.0, end, mid, At::Right, date, MINT, 1.0),
            _ => {
                // Its bar under its name, over the whole width.
                bar(c, g, (x, mid + 11.0, end, mid + 15.0), f32::from(l.percent) / 100.0 * p.fill, false);
                end - say(c, s, true, 13.0, end, mid - 4.0, At::Right, &l.progress, PEACH, 1.0)
            }
        };
        let up = if matches!(l.status, Status::Unlocked(..)) { mid } else { mid - 4.0 };
        say(c, s, true, 15.0, x, up, At::Left, &s.fit(true, 15.0, &l.name, left - 12.0 - x), WHITE, 1.0);
    }
}

/// With no row in the list to show, the card says how far each metal is.
fn metals(c: &mut Canvas, g: Geo, v: &View, p: &Pose) {
    let t = g.cap(1.2);
    let (x, end) = (CARD_X + CARD_PAD, CARD_END - CARD_PAD);
    for (i, metal) in [Metal::Bronze, Metal::Silver, Metal::Gold].into_iter().enumerate() {
        let (mid, (done, all)) = (CARD_TOP + 62.0 + i as f32 * 78.0, v.tiers[i]);
        stamp_badge(c, g, Kind::Done(metal), x + 26.0, mid, 52.0, if done > 0 { 1.0 } else { 0.45 });
        let (left, up) = (x + 68.0, mid - 9.0);
        let w = say(c, t, true, 15.0, end, up, At::Right, &format!("{done} / {all}"), if done > 0 { PEACH } else { DIM }, 1.0);
        say(c, t, true, 17.0, left, up, At::Left, &t.fit(true, 17.0, &v.words.tiers[i], end - w - 12.0 - left), WHITE, 1.0);
        bar(c, g, (left, mid + 12.0, end, mid + 18.0), done as f32 / all.max(1) as f32 * p.fill, done == all);
    }
}

fn option_box(i: usize) -> Box4 {
    let y = CARD_TOP + 68.0 + i as f32 * 126.0;
    (CARD_X + 14.0, y, CARD_END - 14.0, y + 116.0)
}

/// The options, on the card.
fn options(c: &mut Canvas, g: Geo, v: &View, p: &Pose, picked: usize) {
    let t = g.cap(1.2);
    let (x, room) = (CARD_X + CARD_PAD, CARD_END - CARD_X - 2.0 * CARD_PAD);
    let y = CARD_TOP + CARD_PAD;
    say(c, t, true, 21.0, x, y + 13.0, At::Left, &t.fit(true, 21.0, &v.words.options, room), WHITE, 1.0);
    c.round(g.b((x, y + 30.0, x + 34.0, y + 33.0)), g.s(1.5), Paint::Across(PEACH, PINK), 1.0);
    for (i, (name, about, on)) in v.options.iter().enumerate() {
        let o = option_box(i);
        if i == picked {
            c.glow(g.b(o), g.s(RADIUS), g.s(12.0), FOCUS, 0.32);
            c.round(g.b(o), g.s(RADIUS), Paint::Across(FOCUS, FOCUS), 0.13);
            c.ring(g.b(o), g.s(RADIUS), g.s(2.0).max(1.5), FOCUS, 1.0);
        } else {
            c.round(g.b(o), g.s(RADIUS), Paint::Flat(IVORY), 0.04);
        }
        let mid = o.1 + 27.0;
        let at = p.knob.filter(|k| k.0 == i).map_or(if *on { 1.0 } else { 0.0 }, |k| k.1);
        let lit = at.clamp(0.0, 1.0);
        let pill = (o.2 - 14.0 - SWITCH_W, mid - 13.0, o.2 - 14.0, mid + 13.0);
        c.round(g.b(pill), g.s(13.0), Paint::Flat(mix(INK, TRACK, 0.35)), 0.9);
        c.round(g.b(pill), g.s(13.0), Paint::Across(PEACH, PINK), lit);
        c.ring(g.b(pill), g.s(13.0), 1.0, mix(TRACK, IVORY, lit), 0.55);
        let kx = pill.0 + 13.0 + at.clamp(-0.08, 1.08) * (SWITCH_W - 26.0);
        c.disc(g.s(kx), g.s(mid) + g.s(1.0), g.s(9.5), INK, 0.25);
        c.disc(g.s(kx), g.s(mid), g.s(9.0), mix(LILAC, IVORY, lit), 1.0);
        let w = say(c, t, true, 14.0, pill.0 - 10.0, mid, At::Right, if *on { &v.words.on } else { &v.words.off }, if i == picked { IVORY } else { LILAC }, 1.0);
        let room = pill.0 - 10.0 - w - 12.0 - (o.0 + 14.0);
        say(c, t, true, 17.0, o.0 + 14.0, mid, At::Left, &t.fit(true, 17.0, name, room), WHITE, 1.0);
        let small = g.cap(1.1);
        for (n, line) in small.wrap(false, 14.0, about, o.2 - o.0 - 28.0, 3).iter().enumerate() {
            say(c, small, false, 14.0, o.0 + 14.0, o.1 + 56.0 + n as f32 * 19.0 * small.text, At::Left, line, LILAC, 1.0);
        }
    }
    // Whose words the names are.
    let t = g.cap(1.05);
    let lines = t.wrap(false, 13.0, &v.words.names, room, 4);
    for (n, line) in lines.iter().enumerate() {
        let y = HEIGHT - CARD_PAD - 8.0 - (lines.len() - 1 - n) as f32 * 18.0 * t.text;
        say(c, t, false, 13.0, x, y, At::Left, line, mix(TRACK, DIM, 0.6), 1.0);
    }
}

// ---------------------------------------------------------------- one opened

/// The rule over the ones beside it in the list, and those two.
const STEP_RULE: f32 = 968.0;

fn step_box(forward: bool) -> Box4 {
    let mid = OPEN_X + OPEN_W / 2.0;
    let (top, bottom) = (STEP_RULE + 8.0, HEIGHT - 10.0);
    if forward { (mid + 8.0, top, WIDTH - 14.0, bottom) } else { (OPEN_X + 14.0, top, mid - 8.0, bottom) }
}

/// Space at the left and right of what is said of an opened one.
const OPEN_PAD: f32 = 44.0;

/// One achievement opened: everything there is to say of it. (Its medal is a picture of its own.)
#[allow(clippy::too_many_lines)]
fn opened(c: &mut Canvas, g: Geo, v: &View, p: &Pose) {
    let Some(l) = v.rows.get(v.picked) else { return };
    let complete = l.percent == 100;
    let b = open(g);
    let whole = (b[0], b[1], b[2], b[3]);
    if complete {
        // The card takes the metal's colour, faintly.
        c.round(whole, g.s(CARD_CORNER), Paint::Down(light(l.metal), BERRY), 0.10);
        c.ring(whole, g.s(CARD_CORNER), 1.0, light(l.metal), 0.34);
    }
    let t = g.cap(1.25);
    let (x, end) = (OPEN_X + OPEN_PAD, WIDTH - OPEN_PAD);
    let (mid, room) = ((x + end) / 2.0, end - x);
    // The words come up a little as another one is stepped to.
    c.veil(p.come);
    let mut y = 456.0 + (1.0 - p.come) * 12.0;
    for line in t.wrap(true, 32.0, &l.name, room, 2) {
        say(c, t, true, 32.0, mid, y, At::Middle, &line, IVORY, 1.0);
        y += 40.0 * t.text;
    }
    say(c, t, true, 17.0, mid, y - 2.0, At::Middle, &t.fit(true, 17.0, &tier(v, l), room), tier_ink(l), 1.0);
    y += 22.0 * t.text;
    c.round(g.b((mid - 27.0, y - 2.0, mid + 27.0, y + 2.0)), g.s(2.0), Paint::Across(PEACH, PINK), 1.0);
    y += 26.0;
    // What is under the description keeps its room; it has the rest.
    let (tone, word, about) = standing(v, l);
    let why = t.wrap(false, 15.5, &about, room - 86.0, 2);
    let box_h = 50.0 + why.len() as f32 * 22.0 * t.text;
    let coins = if l.metal == Metal::Crown { 104.0 } else { 0.0 };
    let line_h = 26.0 * t.text;
    let low = STEP_RULE - 14.0 - box_h - coins - 78.0;
    let lines = (((low - y) / line_h).floor().max(1.0) as usize).min(5);
    for line in t.wrap(false, 18.0, &l.about, room - 40.0, lines) {
        say(c, t, false, 18.0, mid, y + 4.0, At::Middle, &line, LILAC, 1.0);
        y += line_h;
    }
    c.veil(1.0);
    // Its progress, large.
    let mut y = (y + 22.0).clamp(654.0_f32.min(low + 10.0), low + 10.0);
    let at = f32::from(l.percent) / 100.0 * p.grow;
    // (Where the steps are not known the percentage at the right says it all.)
    let steps = if l.progress.ends_with('%') { &v.words.progress } else { &l.progress };
    say(c, t, true, 17.0, x, y, At::Left, &t.fit(true, 17.0, steps, room - 120.0), WHITE, 1.0);
    say(c, t, true, 17.0, end, y, At::Right, &format!("{}%", (f32::from(l.percent) * p.grow).round()), if complete { MINT } else { PEACH }, 1.0);
    bar(c, g, (x, y + 18.0, end, y + 32.0), at, complete);
    y += 54.0;
    if coins > 0.0 {
        every(c, g, v, x, y - 6.0, room);
        y += coins;
    }
    // How it came to be so.
    c.veil(p.come);
    let b = (x, y, end, y + box_h);
    c.round(g.b(b), g.s(RADIUS), Paint::Flat(tone), 0.10);
    c.ring(g.b(b), g.s(RADIUS), 1.0, tone, 0.40);
    let (ix, iy) = (b.0 + 32.0, b.1 + 26.0);
    c.disc(g.s(ix), g.s(iy), g.s(14.0), tone, 0.22);
    match &l.status {
        Status::Unlocked(..) | Status::Before => tick(c, g, ix, iy, 15.0, tone),
        // Under way, a dot; not begun, a ring.
        Status::Open if l.percent > 0 => c.disc(g.s(ix), g.s(iy), g.s(5.5), tone, 1.0),
        Status::Open => c.ring(g.b((ix - 6.5, iy - 6.5, ix + 6.5, iy + 6.5)), g.s(6.5), g.s(2.0), tone, 1.0),
    }
    say(c, t, true, 17.0, b.0 + 60.0, iy, At::Left, &t.fit(true, 17.0, word, room - 86.0), tone, 1.0);
    for (n, line) in why.iter().enumerate() {
        say(c, t, false, 15.5, b.0 + 60.0, iy + 25.0 + n as f32 * 22.0 * t.text, At::Left, line, LILAC, 1.0);
    }
    c.veil(1.0);
    y = b.3;
    // Whose words the names are, where there is room for it.
    let s = g.cap(1.05);
    let lines = s.wrap(false, 12.5, &v.words.names, room, 2);
    let first = STEP_RULE - 14.0 - (lines.len().max(1) - 1) as f32 * 17.0 * s.text;
    if first - 10.0 > y {
        for (n, line) in lines.iter().enumerate() {
            say(c, s, false, 12.5, mid, first + n as f32 * 17.0 * s.text, At::Middle, line, mix(TRACK, DIM, 0.6), 1.0);
        }
    }
    // The ones beside it in the list.
    let n = v.rows.len();
    if n > 1 {
        let s = g.cap(1.15);
        c.rect(g.s(OPEN_X + 20.0), g.s(STEP_RULE), g.s(WIDTH - 20.0), g.s(STEP_RULE) + 1.0, IVORY, 0.08);
        for forward in [false, true] {
            let b = step_box(forward);
            let other = &v.rows[(v.picked + if forward { 1 } else { n - 1 }) % n];
            let mid = (b.1 + b.3) / 2.0;
            let lit = p.caps[if forward { CAP_DOWN } else { CAP_UP }];
            let name = s.fit(false, 15.0, &other.name, b.2 - b.0 - 84.0);
            let ink = mix(LILAC, IVORY, lit);
            // (Up and down go through the list beside it: so point its arrows.)
            let (dir, tone) = (if forward { 1.0 } else { -1.0 }, mix(DIM, FOCUS, lit));
            let near = if forward { b.2 } else { b.0 };
            chevron(c, g, near - dir * 16.0, mid + dir * 3.0 * lit, 12.0, (0.0, dir), tone, 1.0);
            stamp_badge(c, g, other.badge, near - dir * 46.0, mid, 30.0, 1.0);
            say(c, s, false, 15.0, near - dir * 70.0, mid, if forward { At::Right } else { At::Left }, &name, ink, 1.0);
        }
    }
}

/// All the game's achievements as small coins, the complete ones lit.
fn every(c: &mut Canvas, g: Geo, v: &View, x: f32, y: f32, room: f32) {
    let step = room / 18.0;
    for (i, e) in TABLE.iter().enumerate() {
        let (cx, cy) = (x + (i % 18) as f32 * step + step / 2.0, y + 14.0 + (i / 18) as f32 * 31.0);
        let metal = Metal::from(e.tier);
        if v.done.get(i) == Some(&true) {
            c.disc(g.s(cx), g.s(cy), g.s(10.5), light(metal), 1.0);
            tick(c, g, cx, cy, 9.0, INK);
        } else {
            c.disc(g.s(cx), g.s(cy), g.s(10.5), INK, 0.5);
            c.ring(g.b((cx - 10.5, cy - 10.5, cx + 10.5, cy + 10.5)), g.s(10.5), g.s(1.5), mix(TRACK, deep(metal), 0.4), 0.9);
        }
    }
}

// ---------------------------------------------------------------- all of it

fn boxed(b: [f32; 4]) -> Area {
    Area::of(b[0], b[1], b[2], b[3])
}

/// Paints the clip's part of the page over `ground` ([`ground`]). Of the two cards only the one
/// in front is: the other goes as it was.
pub(in crate::settings::sheet) fn paint(c: &mut Canvas, g: Geo, ground: &[Px], v: &View, p: &Pose) {
    let outer = c.clip();
    c.set_clip(boxed(g.main()).meet(outer));
    if !c.clip().empty() {
        c.restore(ground);
        rail(c, g, v, p);
        header(c, g, v);
        list(c, g, v, p);
        if c.sees(0.0, g.s(FOOT_RULE), g.s(MAIN_W), g.s(HEIGHT)) {
            strip(c, g, FOOT_MID, v.glyphs, &feet(g, &v.buttons, false, v.glyphs), &p.caps);
        }
    }
    let card = if v.front == Front::Detail { open(g) } else { g.details() };
    c.set_clip(boxed(card).meet(outer));
    if !c.clip().empty() {
        c.restore(ground);
        match v.front {
            Front::List => glance(c, g, v, p),
            Front::Detail => opened(c, g, v, p),
            Front::Options(i) => options(c, g, v, p, i),
        }
    }
    c.set_clip(outer);
}

/// What has to be painted again to go from one picture to another, in pixels: none if nothing does.
pub(in crate::settings::sheet) fn touched(g: Geo, old: (&View, &Pose), new: (&View, &Pose)) -> Vec<Area> {
    let (pw, ph) = size(g);
    let whole = Area { x0: 0, y0: 0, x1: pw, y1: ph };
    let (a, b, from, to) = (old.0, new.0, old.1, new.1);
    let card = if b.front == Front::Detail { open(g) } else { g.details() };
    if a.see != b.see || a.text != b.text || a.chinese != b.chinese || a.glyphs != b.glyphs || a.words != b.words {
        return vec![boxed(g.main()), boxed(card)];
    }
    let mut out = Vec::new();
    let page_list = (2.0, 4.0, RAIL_W, FOOT_RULE - 2.0);
    let whole_changed = a.totals != b.totals || a.counts != b.counts || a.tiers != b.tiers || a.started != b.started;
    if whole_changed || a.filter != b.filter {
        out.push(g.area(page_list));
    } else if from.fill != to.fill {
        out.push(g.area((8.0, WHOLE_MID - 88.0, RAIL_W - 8.0, WHOLE_MID + 110.0)));
    }
    if whole_changed || a.picked != b.picked || a.rows.len() != b.rows.len() || a.order != b.order {
        out.push(g.area(HEADER));
    }
    let rows_changed = !Arc::ptr_eq(&a.rows, &b.rows) && a.rows != b.rows;
    if rows_changed || from.scroll != to.scroll || from.cascade != to.cascade || from.fill != to.fill {
        out.push(g.area(LIST_LOOSE));
    } else if a.picked != b.picked {
        // (The row above the one picked has no rule under it.)
        for i in [a.picked, b.picked] {
            let y = LIST_TOP + i as f32 * ROW_H - to.scroll;
            out.push(g.area((LIST_LOOSE.0, (y - ROW_H).max(LIST_LOOSE.1), LIST_LOOSE.2, (y + ROW_H + 2.0).min(LIST_LOOSE.3))));
        }
    }
    let same_card = a.front == b.front && a.picked == b.picked && !rows_changed;
    match b.front {
        _ if !same_card || whole_changed || a.done != b.done => out.push(boxed(card)),
        Front::List if a.near != b.near || a.latest != b.latest || from.fill != to.fill => out.push(boxed(card)),
        Front::Detail if from.come != to.come || from.grow != to.grow => {
            // (What is under the medal's place.)
            out.push(g.area((OPEN_X + 8.0, 420.0, WIDTH - 8.0, STEP_RULE - 2.0)));
        }
        Front::Options(_) if a.options != b.options || from.knob != to.knob => out.push(boxed(card)),
        _ => {}
    }
    if b.front == Front::Detail && from.caps[CAP_UP..=CAP_DOWN] != to.caps[CAP_UP..=CAP_DOWN] {
        out.push(g.area((OPEN_X + 8.0, STEP_RULE + 2.0, WIDTH - 8.0, HEIGHT - 3.0)));
    }
    if a.buttons != b.buttons || from.caps[..CAP_PREV] != to.caps[..CAP_PREV] {
        out.push(g.area(FOOT));
    }
    if from.caps[CAP_PREV..] != to.caps[CAP_PREV..] {
        out.push(g.area((12.0, PAGE_KEYS - 28.0, RAIL_W - 2.0, PAGE_KEYS + 28.0)));
    }
    merged(whole, out)
}

/// What a mouse can press in the picture at rest, in the canvas's pixels: on the first drawer, and
/// on the card in front.
pub(in crate::settings::sheet) fn hots(g: Geo, v: &View) -> (Vec<(Rect, Hot)>, Vec<(Rect, Hot)>) {
    let px = |b: Box4| rect(g.b(b));
    let mut main: Vec<(Rect, Hot)> = (0..4)
        .map(|i| {
            let (y0, y1) = tile(i);
            (px((14.0, y0, RAIL_W - 14.0, y1)), Hot::Filter(i))
        })
        .collect();
    for i in 0..v.rows.len() {
        let y = LIST_TOP + i as f32 * ROW_H - v.scroll;
        let (top, bottom) = (y.max(LIST_TOP), (y + ROW_H).min(LIST_BOTTOM));
        if bottom - top >= ROW_H * SHOWS {
            main.push((px((LIST_X0, top, LIST_X1, bottom)), Hot::Row(i)));
        }
    }
    main.extend(feet(g, &v.buttons, false, v.glyphs).into_iter().map(|f| (px((f.cap_x.0 - 5.0, FOOT_MID - 23.0, f.end + 5.0, FOOT_MID + 23.0)), Hot::Key(f.key))));
    let mut card = Vec::new();
    match v.front {
        Front::Detail => {
            if v.rows.len() > 1 {
                card.extend([false, true].map(|forward| (px(step_box(forward)), Hot::Step(forward))));
            }
        }
        Front::Options(_) => card.extend((0..v.options.len()).map(|i| (px(option_box(i)), Hot::Option(i)))),
        Front::List => {
            if !v.rows.is_empty() {
                card.push((px((CARD_X + 14.0, CARD_TOP + 14.0, CARD_END - 14.0, sections(g).0 - 12.0)), Hot::Open));
            }
            card.extend(named(g, v).1.into_iter().map(|(b, l)| (px(b), Hot::Go(l.id))));
        }
    }
    (main, card)
}

/// The page as one picture with nothing moving, for where the stage cannot place its parts: the
/// first drawer and the card in front beside it. Gives its size, its pixels, and what a mouse can
/// press in it.
pub(in crate::settings::sheet) fn plain(w: u32, h: u32, v: &View) -> ((u32, u32), Vec<Px>, Vec<(Rect, Hot)>) {
    let g = v.geo(w, h);
    let mut c = ground(g, v.see);
    let bare = c.px.clone();
    paint(&mut c, g, &bare, v, &Pose::rest(v));
    // What the stage draws over it: the marker of the filter that is on, and the focus outline.
    let b4 = |b: [f32; 4]| g.b((b[0], b[1], b[2], b[3]));
    let (tile, bar) = marker(v.filter as f32);
    c.round(b4(tile), g.s(RADIUS), Paint::Flat(SNOW), 0.08);
    c.ring(b4(tile), g.s(RADIUS), 1.0, SNOW, 0.13);
    c.round(b4(bar), g.s(2.2), Paint::Down(WARM, FOCUS), 1.0);
    if !v.rows.is_empty() {
        let (ring, strong) = (b4(ring_of(v)), if matches!(v.front, Front::Options(_)) { 0.4 } else { 1.0 });
        c.glow(ring, g.s(RADIUS), g.s(13.0), FOCUS, 0.36 * strong);
        c.round(ring, g.s(RADIUS), Paint::Flat(FOCUS), 0.13 * strong);
        c.ring(ring, g.s(RADIUS), g.s(2.0).max(1.5), FOCUS, strong);
    }
    let (main, card) = (g.main(), if v.front == Front::Detail { open(g) } else { g.details() });
    if let Some(m) = v.medal() {
        let m = medal(g, m);
        let (x0, y0) = (((card[0] + card[2] - m.w as f32) / 2.0) as i32, (g.s(OPEN_MID) - m.h as f32 / 2.0) as i32);
        for (i, s) in m.px.iter().enumerate().filter(|(_, s)| s[3] > 0) {
            let (x, y) = (x0 + i as i32 % m.w, y0 + i as i32 / m.w);
            if x >= 0 && y >= 0 && x < c.w && y < c.h {
                let p = &mut c.px[(y * c.w + x) as usize];
                let a = u32::from(s[3]);
                for j in 0..3 {
                    p[j] = ((u32::from(p[j]) * (255 - a) + u32::from(s[j]) * a) / 255) as u8;
                }
                p[3] = (u32::from(p[3]) + (255 - u32::from(p[3])) * a / 255) as u8;
            }
        }
    }
    let gap = (GAP * g.k).round() as usize;
    let (left, right) = (main[2] as usize, (card[2] - card[0]) as usize);
    let (pw, ph, x0) = (left + gap + right, c.h as usize, card[0] as usize);
    let mut out = Vec::with_capacity(pw * ph);
    for line in c.px.chunks_exact(c.w as usize).take(ph) {
        out.extend_from_slice(&line[..left]);
        out.extend(std::iter::repeat_n(clear(), gap));
        out.extend_from_slice(&line[x0..x0 + right]);
    }
    let (mut hots, on_card) = hots(g, v);
    let by = (left + gap) as f32 - card[0];
    hots.extend(on_card.into_iter().map(|(r, hot)| (Rect { x0: r.x0 + by, x1: r.x1 + by, ..r }, hot)));
    ((pw as u32, ph as u32), out, hots)
}
// ---------------------------------------------------------------- the pop-up

/// The pop-up's size in reference pixels, its light around it included.
const TOAST_W: f32 = 520.0;
const TOAST_H: f32 = 136.0;
const TOAST_PAD: f32 = 14.0;
/// A small one for a step: narrower and lower.
const NOTE_W: f32 = 400.0;
const NOTE_H: f32 = 96.0;

/// What a pop-up says.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(in crate::settings::sheet) struct Toast {
    /// "ACHIEVEMENT UNLOCKED".
    pub(in crate::settings::sheet) head: String,
    pub(in crate::settings::sheet) name: String,
    pub(in crate::settings::sheet) about: String,
    pub(in crate::settings::sheet) badge: Kind,
    pub(in crate::settings::sheet) metal: Metal,
    pub(in crate::settings::sheet) score: u16,
    /// A step's note: how far it is, and it is the small one.
    pub(in crate::settings::sheet) step: Option<(String, u8)>,
    /// "F1", where a press of it opens this one.
    pub(in crate::settings::sheet) key: Option<String>,
    pub(in crate::settings::sheet) chinese: bool,
}

/// Where the pop-up's parts stand: the badge's size (0 to 1, a little past it on the way), how
/// far the plate is rolled out behind it, the light over the badge, and how solid it all is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(in crate::settings::sheet) struct ToastAt {
    pub(in crate::settings::sheet) badge: f32,
    pub(in crate::settings::sheet) open: f32,
    pub(in crate::settings::sheet) shine: f32,
    pub(in crate::settings::sheet) solid: f32,
}

/// The pop-up as a picture for an output `w` x `h`: its size and its pixels.
pub(in crate::settings::sheet) fn toast(w: u32, h: u32, t: &Toast, at: ToastAt) -> (u32, u32, Vec<Px>) {
    let g = Geo { k: (w as f32 / 1920.0).min(h as f32 / 1080.0), text: 1.0, chinese: t.chinese };
    let small = t.step.is_some();
    let (tw, th) = if small { (NOTE_W, NOTE_H) } else { (TOAST_W, TOAST_H) };
    let (pw, ph) = ((tw * g.k).round().max(8.0) as i32, (th * g.k).round().max(8.0) as i32);
    let mut c = Canvas::new(pw, ph);
    let (top, bottom, end) = (TOAST_PAD, th - TOAST_PAD, tw - TOAST_PAD);
    let high = bottom - top;
    // Rolled up it is a disc at the right end; it rolls out to the left, the badge going with it.
    let left = TOAST_PAD + (1.0 - at.open.clamp(0.0, 1.05)) * (end - TOAST_PAD - high);
    let plate = (left.max(2.0), top, end, bottom);
    let (light, r) = (light(t.metal), if small { high / 2.0 } else { 30.0 + (1.0 - at.open.clamp(0.0, 1.0)) * (high / 2.0 - 30.0) });
    let rolled = at.badge.clamp(0.0, 1.0);
    if rolled > 0.0 {
        c.glow(g.b(plate), g.s(r), g.s(12.0), if small { FOCUS } else { light }, if small { 0.22 } else { 0.42 } * rolled);
        c.round(g.b(plate), g.s(r), Paint::Across(mix(BERRY, light, 0.10), PLUM), 0.95 * rolled);
        c.ring(g.b(plate), g.s(r), g.s(1.5).max(1.0), mix(BERRY, light, 0.65), 0.9 * rolled);
    }
    // The words, uncovered from the badge on as the plate rolls out.
    let words = plate.0 + high + 4.0;
    if at.open > 0.05 {
        c.set_clip(g.area((words - 6.0, top, end - 8.0, bottom)));
        let ink = ((at.open - 0.25) / 0.6).clamp(0.0, 1.0);
        let x = TOAST_PAD + high + 6.0;
        let mut room = end - 24.0 - x;
        if let Some((far, percent)) = &t.step {
            let w = say(&mut c, g, true, 14.0, end - 26.0, top + 25.0, At::Right, far, PEACH, ink);
            say(&mut c, g, true, 16.0, x, top + 25.0, At::Left, &g.fit(true, 16.0, &t.name, room - w - 14.0), WHITE, ink);
            bar(&mut c, g, (x, top + 43.0, end - 26.0, top + 50.0), f32::from(*percent) / 100.0 * ink, false);
        } else {
            say(&mut c, g, true, 12.5, x, top + 22.0, At::Left, &g.fit(true, 12.5, &t.head, room - 60.0), mix(PEACH, light, 0.5), ink);
            if let Some(key) = &t.key {
                let w = g.wide(true, 11.5, key) + 14.0;
                let b = (end - 18.0 - w, top + 12.0, end - 18.0, top + 32.0);
                let tone = cap(&mut c, g, b, 0.0);
                say(&mut c, g, true, 11.5, (b.0 + b.2) / 2.0, top + 22.0, At::Middle, key, tone, ink);
            }
            if t.score > 0 {
                let from = score(&mut c, g, 23.0, end - 20.0, top + 52.0, t.score, t.metal, false);
                room = from - 16.0 - x;
            }
            say(&mut c, g, true, 22.0, x, top + 50.0, At::Left, &g.fit(true, 22.0, &t.name, room), IVORY, ink);
            say(&mut c, g, false, 14.0, x, top + 80.0, At::Left, &g.fit(false, 14.0, &t.about, end - 24.0 - x), LILAC, ink);
        }
        c.set_clip(c.whole());
    }
    // The badge, popping in; painted at two sizes only and scaled by its place in between.
    if at.badge > 0.02 {
        let (cx, cy) = (plate.0 + high / 2.0, (top + bottom) / 2.0);
        let full = high - if small { 14.0 } else { 16.0 };
        scaled_badge(&mut c, g, t.badge, cx, cy, full, at.badge.min(1.12));
        if at.shine > 0.0 && at.shine < 1.0 {
            shine(&mut c, g, cx, cy, full / 2.0 * 0.95, at.shine);
        }
    }
    let solid = (at.solid.clamp(0.0, 1.0) * 256.0) as u32;
    if solid < 256 {
        for p in &mut c.px {
            p[3] = ((u32::from(p[3]) * solid) >> 8) as u8;
        }
    }
    (pw as u32, ph as u32, c.px)
}

/// [`stamp_badge`] at `by` of `size`, taken from the picture kept at `size` (the nearest pixel:
/// it is on its way for a quarter of a second).
fn scaled_badge(c: &mut Canvas, g: Geo, kind: Kind, cx: f32, cy: f32, size: f32, by: f32) {
    if (by - 1.0).abs() < 0.004 {
        return stamp_badge(c, g, kind, cx, cy, size, 1.0);
    }
    let from = g.s(size).round() as i32;
    let to = (g.s(size) * by).round() as i32;
    if from < 4 || to < 2 {
        return;
    }
    let whole = badge_at(kind, from);
    let pick = |v: i32| ((v as f32 + 0.5) * from as f32 / to as f32) as i32;
    let px: Vec<Px> = (0..to * to).map(|i| whole[(pick(i / to).min(from - 1) * from + pick(i % to).min(from - 1)) as usize]).collect();
    let at = |v: f32| (g.s(v) - to as f32 / 2.0).round() as i32;
    c.stamp(at(cx), at(cy), to, &px, by.min(1.0));
}
