//! The F1 menu's sidebar look (made 2026-12-09 for cmac's menu, the NVIDIA
//! engine's; the user: "i want the list of pages to stretch the screen so i
//! dont have to scroll and see what we have and make each pages settings go
//! to bottom so i dont have to scroll down so much - also update visuals,
//! looks too similar to cmac", and the look chosen: "Sidebar, Mudskipper
//! style").
//!
//! Every page in one full-height list at the left, the page's rows from its
//! title down to the foot in the middle, and what the row picked does in a
//! card at the right. A page may hold groups that start closed (the Graphics
//! page's Quality, Shadows, ...) and open in place. A question over all of it
//! (reset the page, or restart for the changes made) takes the keys.
//!
//! Mudskipper's own menu (the AMD engine's, another developer's) keeps the
//! tab look of [`crate::paint`]: nothing there changed.

use crate::input::{Hits, Rect};
use crate::paint::{BODY_FACE, DIALOG, DIM, Geo, HEAD_FACE, INK, IVORY, LILAC, PINK, Rgb, TITLE_FACE, TRACK, TRACK_PICKED, WHITE, foot_button, mix_rgb};
use crate::raster::Canvas;
use crate::view::Control;

// The sidebar look's own colours beside the shared palette: a deeper plum
// for the ground, darker still for the page list (2026-12-09).
const GROUND_TL: Rgb = (34, 18, 50);
const GROUND_BR: Rgb = (58, 24, 60);
const SIDEBAR: Rgb = (16, 9, 26);
const CARD: Rgb = (255, 255, 255);

/// A line of a page as it is laid out.
#[derive(Clone, PartialEq, Debug)]
pub enum SideLine {
    /// A group of the page, closed or open; while open its lines follow it
    /// (indented) up to the next group. `count` says what it holds ("14
    /// settings").
    Group { title: String, open: bool, count: String },
    Heading(String),
    /// A row: `default` marks a value the player has not chosen (the game's
    /// or the engine's own), shown with a small tag instead of "Game (2)".
    Row { label: String, value: String, values: Vec<String>, control: Control, dim: bool, pending: bool, default: bool },
    /// Figures over time as bars, with the latest one's text.
    Graph { label: String, value: String, points: Vec<f32> },
}

/// A question over the whole menu: its title, its text, the names it is
/// about (shown as a list), and its two answers (A, B).
#[derive(Clone, PartialEq, Debug)]
pub struct Ask {
    pub title: String,
    pub text: String,
    pub items: Vec<String>,
    pub yes: String,
    pub no: String,
}

/// The look's own words in the language shown.
#[derive(Clone, PartialEq, Debug)]
pub struct SideWords {
    pub options: String,
    /// The foot's buttons, each a word and its key ('Y', 'X', 'T', 'A', 'B').
    pub buttons: Vec<(String, char)>,
    pub on: String,
    pub off: String,
    /// The tag of a row at its default ("DEFAULT").
    pub default: String,
    /// Under the page list, beside its keys ("Switch page").
    pub pages_hint: String,
}

/// What the picture shows, read under the engine's lock (compared, so that it
/// is painted again only when it changed).
#[derive(Clone, PartialEq, Debug)]
pub struct SideView {
    pub chinese: bool,
    pub title: String,
    pub engine: String,
    pub pages: Vec<String>,
    pub page: usize,
    /// The keys move in the page list (true) or in the page's lines.
    pub in_pages: bool,
    /// The page's title over its lines.
    pub heading: String,
    pub lines: Vec<SideLine>,
    pub picked: usize,
    /// How far the list stood scrolled before, in reference pixels: the
    /// engine keeps it per page ([`side_scroll`]) and the painter moves it only
    /// as far as the picked line needs. 0 lays the list out anew each time, as
    /// before. From upstream LarpCity #4408 (5cfdc250, by Altroo): moving back up
    /// from the bottom moves the highlight inside the list instead of dragging
    /// the list with it (2026-12-10).
    pub scroll: f32,
    pub help_title: String,
    pub help_text: String,
    pub options: Vec<(String, bool)>,
    /// The option the cursor is on while a value is chosen from the list.
    pub choosing: Option<usize>,
    pub notes: Vec<String>,
    pub foot_note: Option<String>,
    pub pad: bool,
    pub ask: Option<Ask>,
    /// How see-through the ground is, in percent.
    pub see: u8,
    /// The text's own scale.
    pub text: f32,
    pub words: SideWords,
}

// The layout, in pixels of the 1920 x 1080 reference.
const SIDE_W: f32 = 400.0;
const LIST_X0: f32 = 450.0;
const LIST_X1: f32 = 1290.0;
const LIST_TOP: f32 = 128.0;
const LIST_BOTTOM: f32 = 980.0;
const CARD_X0: f32 = 1330.0;
const CARD_X1: f32 = 1880.0;
const ARROW_RIGHT: f32 = LIST_X1 - 34.0;
const ROW_H: f32 = 54.0;
const GROUP_H: f32 = 66.0;
const HEADING_H: f32 = 50.0;
const GRAPH_H: f32 = 64.0;
/// How far the lines of an open group are set in.
const INDENT: f32 = 18.0;

/// A rounded rectangle by its signed distance.
fn rounded(c: &mut Canvas, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32, rgb: Rgb, a: f32) {
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (hx, hy) = ((x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r);
    c.shape((x0, y0, x1, y1), rgb, a, true, |px, py| {
        let (qx, qy) = (((px - cx).abs() - hx).max(0.0), ((py - cy).abs() - hy).max(0.0));
        (qx * qx + qy * qy).sqrt() - r
    });
}

/// A rounded bar picked: the light gradient of the shared look, its ends round.
fn picked_bar(c: &mut Canvas, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32) {
    c.gradient(x0 + r, y0, x1 - r, y1, IVORY, LILAC);
    rounded(c, (x0, y0, x0 + 2.0 * r, y1), r, IVORY, 1.0);
    rounded(c, (x1 - 2.0 * r, y0, x1, y1), r, LILAC, 1.0);
}

/// A chevron pointing down, its middle at `(x, y)`, `h` wide.
fn chevron_down(c: &mut Canvas, x: f32, y: f32, h: f32, rgb: Rgb) {
    let d = h * 0.45;
    let t = (h * 0.13).max(1.4);
    c.line((x - h / 2.0, y - d / 2.0), (x, y + d / 2.0), t, rgb);
    c.line((x, y + d / 2.0), (x + h / 2.0, y - d / 2.0), t, rgb);
}

/// Each line's top and bottom in reference pixels, and where they end.
fn heights(lines: &[SideLine]) -> (Vec<(f32, f32)>, f32) {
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

/// Which lines are inside an open group (set in).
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

/// How far the list is scrolled so the line picked (and the heading or group
/// over it) is in sight, starting from where it stood (`previous`).
///
/// From upstream LarpCity #4408 (5cfdc250, by Altroo; 2026-12-10): the list stays
/// where it was unless the picked line would leave the sight, so moving back
/// up from the bottom moves the highlight inside the list. With `previous` 0
/// it is the rule as it was (the picked line at the bottom edge when below it).
fn scroll_for(lines: &[SideLine], ys: &[(f32, f32)], end: f32, picked: usize, previous: f32) -> f32 {
    let most = (end - LIST_BOTTOM).max(0.0);
    // (A stored offset that is no number, or past a list that got shorter.)
    let mut scroll = if previous.is_finite() { previous.clamp(0.0, most) } else { 0.0 };
    if let Some(&(_, bottom)) = ys.get(picked) {
        let first = if picked > 0 && matches!(lines[picked - 1], SideLine::Heading(_)) { picked - 1 } else { picked };
        if bottom - scroll > LIST_BOTTOM {
            scroll = bottom - LIST_BOTTOM;
        }
        if ys[first].0 - scroll < LIST_TOP {
            scroll = ys[first].0 - LIST_TOP;
        }
    }
    scroll.clamp(0.0, most)
}

/// Where a page's list stands scrolled for `picked`, having stood at
/// `previous`: for an engine to keep per page and hand back in
/// [`SideView::scroll`] (upstream LarpCity #4408, 2026-12-10). The painter applies
/// the same rule, so a value from here is painted as it is.
pub fn side_scroll(lines: &[SideLine], picked: usize, previous: f32) -> f32 {
    let (ys, end) = heights(lines);
    scroll_for(lines, &ys, end, picked, previous)
}

/// A row's control at the right of the list, its middle at `mid`: where its
/// value's text begins.
#[allow(clippy::too_many_arguments)]
fn draw_control(c: &mut Canvas, geo: Geo, control: Control, value: &str, values: &[String], mid: f32, ink: Rgb, picked: bool, font: crate::raster::Font, room: f32, yes_no: (&str, &str)) -> f32 {
    let chevron_h = geo.s(16.0);
    let value_right = geo.x(ARROW_RIGHT - 70.0);
    match control {
        Control::Switch(on) => {
            let (x, wd, ht) = (geo.x(ARROW_RIGHT - 50.0), geo.s(61.0), geo.s(28.0));
            let track = if on { PINK } else if picked { TRACK_PICKED } else { TRACK };
            c.capsule(x, mid - ht / 2.0, wd, ht, track);
            let r = ht / 2.0 - geo.s(3.0);
            let cx = if on { x + wd - ht / 2.0 } else { x + ht / 2.0 };
            c.disc(cx, mid, r, IVORY);
            let word = if on { yes_no.0 } else { yes_no.1 };
            c.text_right(value_right, mid, word, font, ink);
            value_right - c.width(word, font)
        }
        Control::Choice => {
            let shown = c.fitted(value, font, room);
            c.text_right(value_right, mid, &shown, font, ink);
            if values.len() > 1 {
                c.chevron(geo.x(ARROW_RIGHT - 36.0), mid, chevron_h, false, ink);
                c.chevron(geo.x(ARROW_RIGHT), mid, chevron_h, true, ink);
            }
            value_right - c.width(&shown, font)
        }
        Control::Number(at) => {
            let (x0, x1) = (geo.x(ARROW_RIGHT - 330.0), geo.x(ARROW_RIGHT - 190.0));
            let th = geo.s(6.0);
            let kx = x0 + (x1 - x0) * at.clamp(0.0, 1.0);
            c.capsule(x0, mid - th / 2.0, x1 - x0, th, if picked { TRACK_PICKED } else { TRACK });
            if kx > x0 + th {
                c.capsule(x0, mid - th / 2.0, kx - x0, th, PINK);
            }
            c.disc(kx, mid, geo.s(11.0), IVORY);
            c.text_right(value_right, mid, value, font, ink);
            c.chevron(geo.x(ARROW_RIGHT - 36.0), mid, chevron_h, false, ink);
            c.chevron(geo.x(ARROW_RIGHT), mid, chevron_h, true, ink);
            x0
        }
        // A box to type a number into, where a slider stands (2026-12-12
        // evening, the user: "a input box" for their own frame cap).
        Control::Input(typing) => crate::paint::input_box(c, geo, (geo.x(ARROW_RIGHT - 250.0), geo.x(ARROW_RIGHT + 10.0)), mid, value, typing, picked, font),
    }
}

/// The picture of `v` for an output `w` x `h`, with where it put what a mouse
/// can use (pages as tabs, lines as rows, arrows, the foot's buttons; while a
/// question is asked only its answers: 0 yes, 1 no).
pub fn paint_side(v: &SideView, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>, Hits)> {
    let mut hits = Hits::default();
    if w < 64 || h < 36 {
        return None;
    }
    let mut c = Canvas::new(w, h, v.chinese)?;
    let k = (w as f32 / 1920.0).min(h as f32 / 1080.0);
    let geo = Geo { k, ox: (w as f32 - 1920.0 * k) / 2.0, oy: (h as f32 - 1080.0 * k) / 2.0, text: v.text };
    // The ground: a deep plum, lighter to the bottom right, see-through.
    {
        let alpha = (255.0 * (1.0 - f32::from(v.see) / 100.0)).round() as u8;
        let (fw, fh) = ((w.max(2) - 1) as f32, (h.max(2) - 1) as f32);
        let px = c.px();
        for y in 0..h as usize {
            let ty = y as f32 / fh;
            for x in 0..w as usize {
                let col = mix_rgb(GROUND_TL, GROUND_BR, (x as f32 / fw + ty) / 2.0);
                let i = (y * w as usize + x) * 4;
                px[i..i + 4].copy_from_slice(&[col.2, col.1, col.0, alpha]);
            }
        }
    }
    let line_t = geo.s(1.5).max(1.0);

    // The page list: the whole height at the left, from the output's edge.
    let side_right = geo.x(SIDE_W);
    c.rect(0.0, 0.0, side_right, h as f32, SIDEBAR, 0.72, true);
    c.rect(side_right - line_t, 0.0, side_right, h as f32, PINK, 0.45, true);
    let mut title_font = (TITLE_FACE, geo.px(44.0), 400);
    // (2026-12-11, the user's note "f1 menu": "Change font": in the new,
    // wider heading face a long title at the largest text size is drawn
    // smaller rather than past the page list's edge.)
    let (title_w, title_room) = (c.width(&v.title, title_font), geo.s(SIDE_W - 60.0));
    if title_w > title_room {
        title_font.1 = ((title_font.1 as f32 * title_room / title_w).floor() as u32).max(8);
    }
    c.text(geo.x(40.0), geo.y(62.0), &v.title, title_font, WHITE);
    c.rect(geo.x(40.0), geo.y(92.0), geo.x(112.0), geo.y(96.0), PINK, 1.0, true);
    c.text(geo.x(40.0), geo.y(122.0), &v.engine, (BODY_FACE, geo.px(19.0), 400), DIM);
    let n = v.pages.len().max(1) as f32;
    let (pages_top, pages_end) = (176.0, 950.0);
    let step = ((pages_end - pages_top) / n).min(76.0);
    let page_font = (HEAD_FACE, geo.px(30.0), 400);
    for (i, name) in v.pages.iter().enumerate() {
        let y0 = pages_top + step * i as f32;
        let mid = geo.y(y0 + step / 2.0);
        let bar = (geo.x(20.0), geo.y(y0 + 5.0), geo.x(SIDE_W - 20.0), geo.y(y0 + step - 5.0));
        let ink = if i == v.page {
            if v.in_pages {
                picked_bar(&mut c, bar, geo.s(10.0));
                INK
            } else {
                rounded(&mut c, bar, geo.s(10.0), CARD, 0.12);
                c.rect(bar.0, bar.1 + geo.s(8.0), bar.0 + geo.s(5.0), bar.3 - geo.s(8.0), PINK, 1.0, true);
                WHITE
            }
        } else {
            LILAC
        };
        let name = c.fitted(name, page_font, geo.s(SIDE_W - 100.0));
        c.text(geo.x(52.0), mid, &name, page_font, ink);
        hits.tabs.push((Rect { x0: bar.0, y0: geo.y(y0), x1: bar.2, y1: geo.y(y0 + step) }, i));
    }
    // The keys that turn the pages, at the list's foot.
    {
        let keys = if v.pad { "LB / RB" } else { "Q / E" };
        let kf = (HEAD_FACE, geo.px(19.0), 700);
        let kw = c.width(keys, kf);
        let (x, mid) = (geo.x(40.0), geo.y(1030.0));
        let (bw, bh) = (kw + geo.s(14.0), geo.s(26.0));
        c.rect(x, mid - bh / 2.0, x + bw, mid + bh / 2.0, WHITE, 1.0, true);
        c.text(x + geo.s(7.0), mid, keys, kf, INK);
        c.text(x + bw + geo.s(12.0), mid, &v.words.pages_hint, (BODY_FACE, geo.px(20.0), 400), DIM);
    }

    // The page's title over its lines.
    c.text(geo.x(LIST_X0), geo.y(62.0), &v.heading, (TITLE_FACE, geo.px(46.0), 400), WHITE);
    c.rect(geo.x(LIST_X0), geo.y(100.0), geo.x(CARD_X1), geo.y(100.0) + line_t, WHITE, 0.14, true);

    // The lines, down to the foot; the picked one kept in sight.
    let (ys, end) = heights(&v.lines);
    let scroll = scroll_for(&v.lines, &ys, end, v.picked, v.scroll);
    let set_in = indented(&v.lines);
    let label_font = (BODY_FACE, geo.px(24.0), 400);
    let group_font = (HEAD_FACE, geo.px(31.0), 400);
    let heading_font = (HEAD_FACE, geo.px(25.0), 400);
    let tag_font = (BODY_FACE, geo.px(15.0), 700);
    let yes_no = (v.words.on.as_str(), v.words.off.as_str());
    for (i, (l, &(y0, y1))) in v.lines.iter().zip(&ys).enumerate() {
        let (y0, y1) = (y0 - scroll, y1 - scroll);
        if y0 < LIST_TOP - 0.5 || y1 > LIST_BOTTOM + 0.5 {
            continue;
        }
        let picked = i == v.picked;
        let lx = LIST_X0 + if set_in[i] { INDENT } else { 0.0 };
        let mid = geo.y((y0 + y1) / 2.0);
        let row_box = (geo.x(lx), geo.y(y0 + 3.0), geo.x(LIST_X1 - 16.0), geo.y(y1 - 3.0));
        match l {
            SideLine::Group { title, open, count } => {
                let lit = picked && !v.in_pages;
                if lit {
                    picked_bar(&mut c, row_box, geo.s(12.0));
                } else {
                    rounded(&mut c, row_box, geo.s(12.0), CARD, if *open { 0.13 } else { 0.08 });
                }
                if *open {
                    c.rect(row_box.0, row_box.1 + geo.s(10.0), row_box.0 + geo.s(5.0), row_box.3 - geo.s(10.0), PINK, 1.0, true);
                }
                // (No white outline round the picked group while the pages
                // column has the focus: 2026-12-11, the user's to-do list:
                // "f1 menu highlights first box with a white outline remove
                // it". The pink bar still shows the picked row once the list
                // has the focus.)
                let ink = if lit { INK } else { WHITE };
                if *open {
                    chevron_down(&mut c, geo.x(lx + 30.0), mid, geo.s(16.0), ink);
                } else {
                    c.chevron(geo.x(lx + 30.0), mid, geo.s(18.0), true, ink);
                }
                c.text(geo.x(lx + 56.0), mid, title, group_font, ink);
                c.text_right(geo.x(LIST_X1 - 44.0), mid, count, (BODY_FACE, geo.px(20.0), 400), if lit { INK } else { DIM });
                hits.rows.push((Rect { x0: row_box.0, y0: geo.y(y0), x1: row_box.2, y1: geo.y(y1) }, i));
            }
            SideLine::Heading(title) => {
                let x = geo.x(lx + 4.0);
                let at = geo.y(y1 - 18.0);
                c.text(x, at, title, heading_font, PINK);
                let after = x + c.width(title, heading_font) + geo.s(16.0);
                if after < row_box.2 {
                    c.rect(after, at, row_box.2, at + line_t, PINK, 0.3, true);
                }
            }
            SideLine::Graph { label, value, points } => {
                c.text(geo.x(lx + 22.0), mid, label, label_font, WHITE);
                let (gx0, gx1) = (geo.x(lx + 330.0), geo.x(ARROW_RIGHT - 160.0));
                let (gh, base) = (geo.s(40.0), mid + geo.s(20.0));
                let most = points.iter().copied().fold(0.0f32, f32::max).max(f32::EPSILON);
                if !points.is_empty() && gx1 > gx0 {
                    let bw = (gx1 - gx0) / points.len() as f32;
                    for (j, &p) in points.iter().enumerate() {
                        let hh = (p.max(0.0) / most) * gh;
                        let bx = gx0 + bw * j as f32;
                        c.rect(bx, base - hh, bx + (bw - geo.s(1.0)).max(1.0), base, PINK, 0.85, true);
                    }
                }
                c.text_right(geo.x(ARROW_RIGHT), mid, value, label_font, WHITE);
            }
            SideLine::Row { label, value, values, control, dim, pending, default } => {
                let lit = picked && !v.in_pages;
                let ink = if lit { INK } else if *dim { DIM } else { WHITE };
                if lit {
                    picked_bar(&mut c, row_box, geo.s(10.0));
                } else {
                    // (The picked row's white outline while the pages column
                    // has the focus is gone: 2026-12-11, the user's to-do list,
                    // "f1 menu highlights first box with a white outline
                    // remove it".)
                    c.rect(row_box.0 + geo.s(14.0), geo.y(y1) - line_t, row_box.2 - geo.s(14.0), geo.y(y1), WHITE, 0.10, true);
                }
                if *pending {
                    c.disc(geo.x(lx + 9.0), mid, geo.s(4.0), PINK);
                }
                let label_x = geo.x(lx + 22.0);
                let label = c.fitted(label, label_font, geo.s(440.0));
                c.text(label_x, mid, &label, label_font, ink);
                let label_end = label_x + c.width(&label, label_font);
                let room = (geo.x(ARROW_RIGHT - 70.0) - label_end - geo.s(130.0)).max(geo.s(140.0));
                let start = draw_control(&mut c, geo, *control, value, values, mid, ink, lit, label_font, room, yes_no);
                // The tag of a value the player has not chosen.
                if *default && !*dim {
                    let tag = &v.words.default;
                    let tw = c.width(tag, tag_font);
                    let right = start - geo.s(14.0);
                    if right - tw > label_end + geo.s(16.0) {
                        let (pad_x, ht) = (geo.s(8.0), geo.s(22.0));
                        rounded(&mut c, (right - tw - 2.0 * pad_x, mid - ht / 2.0, right, mid + ht / 2.0), ht / 2.0, if lit { INK } else { WHITE }, if lit { 0.12 } else { 0.10 });
                        c.text(right - tw - pad_x, mid, tag, tag_font, if lit { INK } else { DIM });
                    }
                }
                let (ry0, ry1) = (geo.y(y0), geo.y(y1));
                hits.rows.push((Rect { x0: row_box.0, y0: ry0, x1: row_box.2, y1: ry1 }, i));
                let arrows = matches!(control, Control::Number(_)) || (matches!(control, Control::Choice) && values.len() > 1);
                if arrows {
                    for (ax, right) in [(ARROW_RIGHT - 36.0, false), (ARROW_RIGHT, true)] {
                        hits.arrows.push((Rect { x0: geo.x(ax - 18.0), y0: ry0, x1: geo.x(ax + 18.0), y1: ry1 }, i, right));
                    }
                }
            }
        }
    }
    // More above or below: a thin bar at the list's right, as long as the part shown.
    let total = end - LIST_TOP;
    if total > LIST_BOTTOM - LIST_TOP + 0.5 {
        let shown = (LIST_BOTTOM - LIST_TOP) / total;
        let t0 = LIST_TOP + (LIST_BOTTOM - LIST_TOP) * (scroll / total);
        let t1 = (t0 + (LIST_BOTTOM - LIST_TOP) * shown).min(LIST_BOTTOM);
        rounded(&mut c, (geo.x(LIST_X1 - 7.0), geo.y(t0), geo.x(LIST_X1 - 2.0), geo.y(t1)), geo.s(2.5), WHITE, 0.35);
    }
    hits.list = Some(Rect { x0: geo.x(LIST_X0), y0: geo.y(LIST_TOP), x1: geo.x(LIST_X1), y1: geo.y(LIST_BOTTOM) });

    // The card at the right: what the line picked is and does.
    rounded(&mut c, (geo.x(CARD_X0), geo.y(LIST_TOP), geo.x(CARD_X1), geo.y(LIST_BOTTOM)), geo.s(16.0), CARD, 0.06);
    let (hx0, hx1) = (CARD_X0 + 30.0, CARD_X1 - 30.0);
    let help_font = (BODY_FACE, geo.px(23.0), 400);
    let help_strong = (BODY_FACE, geo.px(23.0), 600);
    let card_title = (HEAD_FACE, geo.px(32.0), 400);
    let mut hy = LIST_TOP + 44.0;
    for l in c.wrap(&v.help_title, card_title, geo.s(hx1 - hx0)).into_iter().take(2) {
        c.text(geo.x(hx0), geo.y(hy), &l, card_title, WHITE);
        hy += 38.0;
    }
    c.rect(geo.x(hx0), geo.y(hy - 8.0), geo.x(hx1), geo.y(hy - 8.0) + line_t, PINK, 0.9, true);
    hy += 30.0;
    let step = 34.0;
    let limit = LIST_BOTTOM - 24.0;
    for l in c.wrap(&v.help_text, help_font, geo.s(hx1 - hx0)) {
        if hy > limit {
            break;
        }
        c.text(geo.x(hx0), geo.y(hy), &l, help_font, WHITE);
        hy += step;
    }
    if v.options.len() > 1 && hy < limit - 60.0 {
        hy += 16.0;
        c.text(geo.x(hx0), geo.y(hy), &v.words.options, help_strong, WHITE);
        hy += 38.0;
        // While a value is chosen, the list slides so the cursor stays in the card.
        let room = ((limit - hy) / 36.0).floor().max(1.0) as usize;
        let first = v.choosing.map_or(0, |k| (k + 1).saturating_sub(room)).min(v.options.len().saturating_sub(room));
        for (n, (o, current)) in v.options.iter().enumerate().skip(first).take(room) {
            if v.choosing == Some(n) {
                rounded(&mut c, (geo.x(hx0 - 8.0), geo.y(hy - 17.0), geo.x(hx1), geo.y(hy + 17.0)), geo.s(8.0), WHITE, 0.22);
                c.rect(geo.x(hx0 - 8.0), geo.y(hy - 12.0), geo.x(hx0 - 3.0), geo.y(hy + 12.0), PINK, 1.0, true);
            }
            if *current {
                c.disc(geo.x(hx0 + 8.0), geo.y(hy), geo.s(4.0), PINK);
            }
            let o = c.fitted(o, help_font, geo.s(hx1 - hx0 - 30.0));
            c.text(geo.x(hx0 + 24.0), geo.y(hy), &o, if *current { help_strong } else { help_font }, if *current { IVORY } else { WHITE });
            hy += 36.0;
        }
    }
    if !v.notes.is_empty() {
        hy += 16.0;
        for note in &v.notes {
            // A line after a tab: plain help under the pink note, in white.
            let (warn, plain) = note.split_once('\t').unwrap_or((note.as_str(), ""));
            for (part, ink, f) in [(warn, PINK, (BODY_FACE, geo.px(21.0), 400)), (plain, WHITE, (BODY_FACE, geo.px(21.0), 400))] {
                for l in c.wrap(part, f, geo.s(hx1 - hx0)) {
                    if hy > limit {
                        break;
                    }
                    c.text(geo.x(hx0), geo.y(hy), &l, f, ink);
                    hy += 31.0;
                }
            }
        }
    }

    // The foot: what the menu says at the left, the buttons at the right.
    let foot_mid = geo.y(1036.0);
    let foot_px = geo.px(26.0);
    let mut right = geo.x(1884.0);
    let button_h = geo.s(17.0) * geo.text;
    for (n, (word, key)) in v.words.buttons.iter().enumerate().rev() {
        let end = right;
        right = foot_button(&mut c, geo, right, foot_mid, word, *key, v.pad, foot_px);
        hits.buttons.push((Rect { x0: right, y0: foot_mid - button_h, x1: end, y1: foot_mid + button_h }, n));
        right -= geo.s(30.0);
    }
    if let Some(note) = &v.foot_note {
        let f = (BODY_FACE, geo.px(22.0), 400);
        let room = (right - geo.x(LIST_X0) - geo.s(20.0)).max(geo.s(200.0));
        let note = c.fitted(note, f, room);
        c.text(geo.x(LIST_X0), foot_mid, &note, f, PINK);
    }

    // A question over all of it: only its two answers can be used.
    if let Some(ask) = &v.ask {
        hits = Hits::default();
        c.rect(0.0, 0.0, w as f32, h as f32, DIALOG, 0.9, true);
        let (x0, x1) = (560.0, 1360.0);
        let big = (HEAD_FACE, geo.px(54.0), 400);
        let text_font = (BODY_FACE, geo.px(25.0), 400);
        let item_font = (BODY_FACE, geo.px(24.0), 600);
        // Its height from what it says.
        let title_lines = c.wrap(&ask.title, big, geo.s(x1 - x0 - 100.0));
        let text_lines = c.wrap(&ask.text, text_font, geo.s(x1 - x0 - 100.0));
        let shown_items = ask.items.len().min(8);
        let more = ask.items.len() > shown_items;
        let inner = title_lines.len() as f32 * 62.0 + 40.0 + text_lines.len() as f32 * 36.0 + (shown_items + usize::from(more)) as f32 * 36.0 + 130.0;
        let y0 = (540.0 - (inner + 60.0) / 2.0).max(60.0);
        let y1 = (y0 + inner + 60.0).min(1020.0);
        rounded(&mut c, (geo.x(x0), geo.y(y0), geo.x(x1), geo.y(y1)), geo.s(18.0), GROUND_TL, 1.0);
        c.rect(geo.x(x0 + 18.0), geo.y(y0), geo.x(x1 - 18.0), geo.y(y0 + 5.0), PINK, 1.0, true);
        let mut yy = y0 + 70.0;
        for l in &title_lines {
            c.text(geo.x(x0 + 50.0), geo.y(yy), l, big, WHITE);
            yy += 62.0;
        }
        c.gradient(geo.x(x0 + 50.0), geo.y(yy - 22.0), geo.x(x1 - 50.0), geo.y(yy - 22.0) + geo.s(2.0).max(1.0), PINK, mix_rgb(PINK, GROUND_TL, 0.8));
        yy += 20.0;
        for l in &text_lines {
            c.text(geo.x(x0 + 50.0), geo.y(yy), l, text_font, WHITE);
            yy += 36.0;
        }
        for item in ask.items.iter().take(shown_items) {
            c.disc(geo.x(x0 + 62.0), geo.y(yy), geo.s(4.0), PINK);
            let item = c.fitted(item, item_font, geo.s(x1 - x0 - 140.0));
            c.text(geo.x(x0 + 80.0), geo.y(yy), &item, item_font, IVORY);
            yy += 36.0;
        }
        if more {
            c.text(geo.x(x0 + 80.0), geo.y(yy), "…", item_font, DIM);
        }
        let mid = geo.y(y1 - 50.0);
        let mut right = geo.x(x1 - 40.0);
        let end = right;
        right = foot_button(&mut c, geo, right, mid, &ask.no, 'B', v.pad, foot_px);
        hits.buttons.push((Rect { x0: right, y0: mid - button_h, x1: end, y1: mid + button_h }, 1));
        right -= geo.s(30.0);
        let end = right;
        right = foot_button(&mut c, geo, right, mid, &ask.yes, 'A', v.pad, foot_px);
        hits.buttons.push((Rect { x0: right, y0: mid - button_h, x1: end, y1: mid + button_h }, 0));
    }
    Some((w, h, c.finish(), hits))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(label: &str, default: bool) -> SideLine {
        SideLine::Row {
            label: label.into(),
            value: "High".into(),
            values: vec!["Low".into(), "High".into()],
            control: Control::Choice,
            dim: false,
            pending: false,
            default,
        }
    }

    fn sample(ask: bool, rows: usize) -> SideView {
        let mut lines = vec![
            SideLine::Group { title: "Quality".into(), open: true, count: "40 settings".into() },
            SideLine::Heading("Detail".into()),
        ];
        lines.extend((0..rows).map(|i| row(&format!("Setting {i}"), i % 2 == 0)));
        lines.push(SideLine::Group { title: "Shadows".into(), open: false, count: "12 settings".into() });
        SideView {
            chinese: false,
            title: "MUDSKIPPER".into(),
            engine: "NVIDIA engine".into(),
            pages: ["Display", "Controls", "Upscaling", "Graphics", "HUD and stats", "Memory & Tools", "Cheats"].map(String::from).to_vec(),
            page: 3,
            in_pages: false,
            heading: "Graphics".into(),
            picked: lines.len() - 2,
            lines,
            scroll: 0.0,
            help_title: "Setting".into(),
            help_text: "What it does, in a few words that wrap in the card.".into(),
            options: vec![("Default · High".into(), true), ("Low".into(), false)],
            choosing: None,
            notes: vec!["Takes effect at once\tthe game's own value".into()],
            foot_note: Some("Some changes apply when the game restarts.".into()),
            pad: false,
            ask: ask.then(|| Ask {
                title: "Restart needed".into(),
                text: "These changes take effect after a restart:".into(),
                items: vec!["Resolution".into(), "Frame generation".into()],
                yes: "RESTART NOW".into(),
                no: "LATER".into(),
            }),
            see: 20,
            text: 1.0,
            words: SideWords {
                options: "Options".into(),
                buttons: [('Y', "RESET ALL"), ('X', "RESET"), ('A', "SELECT"), ('B', "BACK")].map(|(k, w)| (w.to_owned(), k)).to_vec(),
                on: "On".into(),
                off: "Off".into(),
                default: "DEFAULT".into(),
                pages_hint: "Switch page".into(),
            },
        }
    }

    #[test]
    fn paints_every_page_and_keeps_the_picked_line_in_sight() {
        let v = sample(false, 30);
        let (w, h, px, hits) = paint_side(&v, 1920, 1080).expect("painted");
        assert_eq!(px.len(), (w * h) as usize);
        // Every page has its place in the list, none scrolled away.
        assert_eq!(hits.tabs.len(), v.pages.len());
        assert!(hits.tabs.iter().all(|(r, _)| r.y1 <= 1080.0));
        // The last row, far down the list, is drawn (scrolled to).
        assert!(hits.rows.iter().any(|&(_, line)| line == v.picked));
        // The ground is see-through, the page list more solid.
        assert!(px.iter().any(|p| p[3] == 204));
        assert!(px.iter().any(|p| p[3] > 204 && p[3] < 255));
    }

    #[test]
    fn a_question_leaves_only_its_answers() {
        let (_, _, _, hits) = paint_side(&sample(true, 4), 1280, 720).expect("painted");
        assert!(hits.tabs.is_empty() && hits.rows.is_empty() && hits.list.is_none());
        let answers: Vec<usize> = hits.buttons.iter().map(|b| b.1).collect();
        assert_eq!(answers.len(), 2);
        assert!(answers.contains(&0) && answers.contains(&1));
    }

    #[test]
    fn lines_of_an_open_group_are_set_in() {
        let v = sample(false, 2);
        assert_eq!(indented(&v.lines), vec![false, true, true, true, false]);
        let (ys, _) = heights(&v.lines);
        // No gap between a group and its first heading; rows follow at once.
        assert_eq!(ys[1].0, ys[0].1);
        assert_eq!(ys[2].0, ys[1].1);
    }

    /// Upstream LarpCity #4408's tests (5cfdc250), for this look's list (2026-12-10).
    #[test]
    fn moving_up_from_the_bottom_moves_the_highlight_inside_the_list() {
        let lines: Vec<SideLine> = (0..40).map(|i| row(&format!("Setting {i}"), false)).collect();
        let (ys, end) = heights(&lines);
        assert!(end > LIST_BOTTOM, "the list is longer than its sight");
        // The last line: scrolled to, at the bottom edge.
        let last = side_scroll(&lines, 39, 0.0);
        assert_eq!(ys[39].1 - last, LIST_BOTTOM);
        // One up from there: the list stays, the highlight moves up inside it.
        let up = side_scroll(&lines, 38, last);
        assert_eq!(up, last);
        assert!(ys[38].1 - up < LIST_BOTTOM);
        // Without what stood before, the picked line is at the bottom edge again.
        assert_eq!(ys[38].1 - side_scroll(&lines, 38, 0.0), LIST_BOTTOM);
        // Up past the top of the sight: the list follows, the line at the top edge.
        let top = side_scroll(&lines, 2, last);
        assert_eq!(ys[2].0 - top, LIST_TOP);
        // The rule holds what it gave (the painter applies it again).
        for (picked, from) in [(39, 0.0), (38, last), (2, last), (0, 5000.0), (20, f32::NAN)] {
            let once = side_scroll(&lines, picked, from);
            assert_eq!(side_scroll(&lines, picked, once), once);
            assert!((0.0..=end - LIST_BOTTOM).contains(&once));
        }
    }

    #[test]
    fn scrolling_up_keeps_the_heading_with_its_first_row() {
        let mut lines: Vec<SideLine> = (0..40).map(|i| row(&format!("Setting {i}"), false)).collect();
        lines[9] = SideLine::Heading("Section".into());
        let (ys, _) = heights(&lines);
        let bottom = side_scroll(&lines, 39, 0.0);
        let up = side_scroll(&lines, 10, bottom);
        assert_eq!(ys[9].0 - up, LIST_TOP);
        // A list that fits is not scrolled, whatever stood before.
        assert_eq!(side_scroll(&lines[..3], 2, up), 0.0);
    }

    #[test]
    fn the_painter_keeps_the_list_where_the_view_says_it_stood() {
        let mut v = sample(false, 40);
        let (ys, _) = heights(&v.lines);
        let line_y = |hits: &Hits, line: usize| hits.rows.iter().find(|&&(_, l)| l == line).map(|(r, _)| r.y0).expect("the line is drawn");
        // At the last row, then one row up with the list where it stood.
        v.picked = v.lines.len() - 2;
        v.scroll = side_scroll(&v.lines, v.picked, 0.0);
        let (.., at_bottom) = paint_side(&v, 1920, 1080).expect("painted");
        let was = line_y(&at_bottom, v.picked - 1);
        v.picked -= 1;
        v.scroll = side_scroll(&v.lines, v.picked, v.scroll);
        let (.., one_up) = paint_side(&v, 1920, 1080).expect("painted");
        assert_eq!(line_y(&one_up, v.picked), was, "the line stays where it was drawn");
        // Laid out anew (no offset kept) the same line sits lower, at the bottom edge.
        v.scroll = 0.0;
        let (.., anew) = paint_side(&v, 1920, 1080).expect("painted");
        assert!(line_y(&anew, v.picked) > was);
        assert!(ys[v.picked].1 > LIST_BOTTOM);
    }

    /// Pictures of the look in the folder `MUD_MENU_SHOT` names (the shared
    /// menu's picture switch): `side.ppm`, and `side-ask.ppm` with a question.
    #[test]
    #[ignore = "writes pictures; run with MUD_MENU_SHOT set to a folder"]
    fn side_picture() {
        let Some(dir) = std::env::var_os("MUD_MENU_SHOT") else { return };
        for (name, ask) in [("side.ppm", false), ("side-ask.ppm", true)] {
            let (w, h, px, _) = paint_side(&sample(ask, 12), 1920, 1080).unwrap();
            let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
            for p in px {
                ppm.extend_from_slice(&p[..3]);
            }
            std::fs::write(std::path::Path::new(&dir).join(name), ppm).unwrap();
        }
    }
}
