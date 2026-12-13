//! The menu's painter: the plum gradient, the tabs, the rows and their
//! controls, the help and the foot buttons, into a picture of any size.
//!
//! Moved here from cmac's `cmac-hle` `settings\look.rs` on 2026-12-07 (plan
//! UI-1), unchanged but for the `pub` marks; cmac's menu shot
//! (`CMAC_MENU_SHOT`) is the same, byte for byte, before and after.

use crate::input::{Hits, Rect};
use crate::raster::*;
use crate::view::{Control, Line, View};

pub type Rgb = (u8, u8, u8);

// The palette of Mudskipper's own menu and launcher (`mudskipper-gpu`
// `overlay/ui.rs`), so that both engines' menus look the same: its shell's
// corners, text, ink on the selection bar, rose accent and dim text.
pub(crate) const PLUM_TL: Rgb = (46, 26, 66);
pub(crate) const PLUM_BL: Rgb = (28, 16, 44);
pub(crate) const PLUM_TR: Rgb = (102, 46, 90);
pub(crate) const PLUM_BR: Rgb = (70, 32, 68);
pub(crate) const WHITE: Rgb = (246, 242, 250);
pub(crate) const IVORY: Rgb = (255, 255, 255);
pub(crate) const LILAC: Rgb = (222, 198, 228);
pub(crate) const INK: Rgb = (24, 16, 32);
pub(crate) const PINK: Rgb = (246, 138, 178);
pub(crate) const DIM: Rgb = (176, 162, 194);
/// A switch's track when off (picked; not picked), and the reset dialog.
pub(crate) const TRACK_PICKED: Rgb = (176, 162, 194);
pub(crate) const TRACK: Rgb = (112, 96, 130);
pub(crate) const DIALOG: Rgb = (70, 32, 68);

// 2026-12-11, the user's note "f1 menu": "Change font", with "make it look 1
// to 1 same for all menus": the titles, tabs, pages, groups, headings and the
// foot's words are Segoe UI Semibold, the body's face at its semibold weight,
// in place of Bahnschrift SemiBold Condensed, so every menu this painter draws
// (the F1 menu's both looks and the mod menu, on all three engines) reads in
// one clean family. These menus measure every word (`Canvas::width`, by GDI)
// and lay it out by that, so a proportional face fits them; the grid's cells
// (`crate::font::cell_mask`) take a monospace one instead.
pub(crate) const TITLE_FACE: &str = "Segoe UI Semibold";
pub(crate) const HEAD_FACE: &str = "Segoe UI Semibold";
pub(crate) const BODY_FACE: &str = "Segoe UI";
pub(crate) const CHINESE_FACE: &str = "Microsoft YaHei UI";

pub(crate) fn mix(a: u8, b: u8, t: f32) -> u8 {
    (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round().clamp(0.0, 255.0) as u8
}

pub(crate) fn mix_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    (mix(a.0, b.0, t), mix(a.1, b.1, t), mix(a.2, b.2, t))
}

/// The reference's measures scaled into the picture: `k` reference pixels to one, and the
/// 16:9 area's corner.
#[derive(Clone, Copy)]
pub(crate) struct Geo {
    pub(crate) k: f32,
    pub(crate) ox: f32,
    pub(crate) oy: f32,
    /// The text's own scale ([`TEXTS`]).
    pub(crate) text: f32,
}

impl Geo {
    pub(crate) fn x(&self, v: f32) -> f32 {
        self.ox + v * self.k
    }
    pub(crate) fn y(&self, v: f32) -> f32 {
        self.oy + v * self.k
    }
    pub(crate) fn s(&self, v: f32) -> f32 {
        v * self.k
    }
    pub(crate) fn px(&self, v: f32) -> u32 {
        (v * self.k * self.text).round().max(8.0) as u32
    }
}

/// A row's control at the right of the list, its middle at `mid`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_control(
    c: &mut Canvas,
    geo: Geo,
    control: Control,
    value: &str,
    values: &[String],
    mid: f32,
    arrow_right: f32,
    picked: bool,
    dim: bool,
    font: Font,
    label_end: f32,
    yes_no: (&str, &str),
) {
    let ink = if picked { INK } else if dim { DIM } else { WHITE };
    let chevron_h = geo.s(17.0);
    match control {
        Control::Switch(on) => {
            // The word, then the switch at the right.
            let (x, wd, ht) = (geo.x(875.0), geo.s(61.0), geo.s(28.0));
            let track = if on { PINK } else if picked { TRACK_PICKED } else { TRACK };
            c.capsule(x, mid - ht / 2.0, wd, ht, track);
            let r = ht / 2.0 - geo.s(3.0);
            let cx = if on { x + wd - ht / 2.0 } else { x + ht / 2.0 };
            c.disc(cx, mid, r, IVORY);
            c.text_right(geo.x(855.0), mid, if on { yes_no.0 } else { yes_no.1 }, font, ink);
        }
        Control::Choice => {
            // As Darner's: the value, its place in the list ("1 / 4"), then both arrows at the right
            // (the counter as Mudskipper's menu writes it).
            let left = geo.x(arrow_right - 36.0);
            let right = geo.x(arrow_right);
            let at = values.iter().position(|v| v == value);
            let mut end = geo.x(855.0);
            if let (Some(i), true) = (at, values.len() > 1) {
                let count = format!("{} / {}", i + 1, values.len());
                c.text_right(end, mid, &count, font, ink);
                end -= c.width(&count, font) + geo.s(26.0);
            }
            let room = (end - label_end - geo.s(40.0)).max(geo.s(200.0));
            let shown = c.fitted(value, font, room);
            c.text_right(end, mid, &shown, font, ink);
            if values.len() > 1 {
                c.chevron(left, mid, chevron_h, false, ink);
                c.chevron(right, mid, chevron_h, true, ink);
            }
        }
        Control::Number(at) => {
            // A number in fine steps (2026-12-07, plan UI-4): a track, pink up
            // to the value, its knob, the value and unit, both arrows to step.
            let (x0, x1) = (geo.x(NUMBER_TRACK.0), geo.x(NUMBER_TRACK.1));
            let th = geo.s(6.0);
            let kx = x0 + (x1 - x0) * at.clamp(0.0, 1.0);
            c.capsule(x0, mid - th / 2.0, x1 - x0, th, if picked { TRACK_PICKED } else { TRACK });
            if kx > x0 + th {
                c.capsule(x0, mid - th / 2.0, kx - x0, th, PINK);
            }
            c.disc(kx, mid, geo.s(11.0), IVORY);
            c.text_right(geo.x(855.0), mid, value, font, ink);
            c.chevron(geo.x(arrow_right - 36.0), mid, chevron_h, false, ink);
            c.chevron(geo.x(arrow_right), mid, chevron_h, true, ink);
        }
        Control::Input(typing) => {
            // A box to type a number into (2026-12-12 evening), where the
            // other controls' values and arrows stand.
            input_box(c, geo, (geo.x(NUMBER_TRACK.0), geo.x(arrow_right + 10.0)), mid, value, typing, picked, font);
        }
    }
}

/// The input box of [`Control::Input`] between `x0` and `x1` (pixels), its
/// middle at `mid`: a dark field framed lilac, or pink while it is typed,
/// `value` at its left and, while typed, a caret after it, then the unit
/// "fps" at its right in a dim ink (2026-12-12 evening, the user's "a input
/// box" for the frame cap they set themselves). Where its text begins.
#[allow(clippy::too_many_arguments)]
pub(crate) fn input_box(c: &mut Canvas, geo: Geo, (x0, x1): (f32, f32), mid: f32, value: &str, typing: bool, picked: bool, font: Font) -> f32 {
    let (half, pad, edge) = (geo.s(17.0), geo.s(12.0), geo.s(2.0).max(1.0));
    let (y0, y1) = (mid - half, mid + half);
    c.rect(x0, y0, x1, y1, PANEL_FIELD, 0.92, true);
    let frame = if typing { PINK } else if picked { TRACK_PICKED } else { TRACK };
    c.outline(x0, y0, x1, y1, edge, frame, 1.0);
    let ink = if typing || picked { IVORY } else { WHITE };
    let room = (x1 - x0 - 2.0 * pad).max(0.0);
    let shown = c.fitted(value, font, room);
    c.text(x0 + pad, mid, &shown, font, ink);
    if typing {
        // The caret: a bar after the digits, with the unit at the right.
        let at = x0 + pad + c.width(&shown, font) + geo.s(3.0);
        c.rect(at, mid - geo.s(11.0), at + geo.s(2.0).max(1.0), mid + geo.s(11.0), PINK, 1.0, true);
        c.text_right(x1 - pad, mid, "fps", font, DIM);
    }
    x0
}
/// The input box's field: the panel's dusk, a little deeper.
pub(crate) const PANEL_FIELD: Rgb = (14, 8, 24);

/// A number row's track, in reference pixels from the left (2026-12-07, UI-4).
pub(crate) const NUMBER_TRACK: (f32, f32) = (600.0, 760.0);

/// A graph row (2026-12-07, plan UI-4): its label, its figures as bars from
/// the oldest at the left, and the latest figure's text at the right.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_graph(c: &mut Canvas, geo: Geo, label: &str, value: &str, points: &[f32], mid: f32, font: Font, x0: f32) {
    c.text(geo.x(x0 + 16.0), mid, label, font, WHITE);
    let (gx0, gx1) = (geo.x(420.0), geo.x(800.0));
    let (gh, top) = (geo.s(44.0), mid + geo.s(22.0));
    let most = points.iter().copied().fold(0.0f32, f32::max).max(f32::EPSILON);
    if !points.is_empty() {
        let bw = (gx1 - gx0) / points.len() as f32;
        for (i, &p) in points.iter().enumerate() {
            let hh = (p.max(0.0) / most) * gh;
            let bx = gx0 + bw * i as f32;
            c.rect(bx, top - hh, bx + (bw - geo.s(1.0)).max(1.0), top, PINK, 0.85, true);
        }
    }
    c.text_right(geo.x(925.0), mid, value, font, WHITE);
}

/// A button's word and its key at the foot, ending at `right`. Where it begins.
#[allow(clippy::too_many_arguments)]
pub(crate) fn foot_button(c: &mut Canvas, geo: Geo, right: f32, mid: f32, word: &str, key: char, pad: bool, px: u32) -> f32 {
    let r = geo.s(17.0) * geo.text;
    let gap = geo.s(14.0) * geo.text;
    let key_font = (HEAD_FACE, geo.px(19.0), 400);
    let boxed = |c: &mut Canvas, k: &str| {
        let kw = c.width(k, key_font);
        let key_w = kw + geo.s(22.0);
        c.outline(right - key_w, mid - r, right, mid + r, geo.s(2.0).max(1.0), WHITE, 1.0);
        c.text(right - key_w + geo.s(11.0), mid, k, key_font, WHITE);
        key_w
    };
    let key_w = if key == 'T' {
        boxed(c, if pad { "LB / RB" } else { "Q / E" })
    } else if pad {
        let cx = right - r;
        c.ring(cx, mid, r - geo.s(1.0), geo.s(2.2), WHITE);
        let k = key.to_string();
        let kf = (HEAD_FACE, geo.px(22.0), 400);
        let kw = c.width(&k, kf);
        c.text(cx - kw / 2.0, mid, &k, kf, WHITE);
        2.0 * r
    } else {
        boxed(
            c,
            match key {
                'A' => "ENTER",
                'X' => "SPACE",
                'Y' => "F",
                _ => "ESC",
            },
        )
    };
    let font = (HEAD_FACE, px, 400);
    let ww = c.width(word, font);
    let x = right - key_w - gap - ww;
    c.text(x, mid, word, font, WHITE);
    x
}

/// The picture of `v` for an output `w` x `h`.
pub fn paint(v: &View, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    paint_hits(v, w, h).map(|(w, h, px, _)| (w, h, px))
}

/// The list's sight in reference pixels: its first line's top and its foot.
const LIST_TOP: f32 = 171.0;
const LIST_BOTTOM: f32 = 850.0;

/// Each line's top and bottom in reference pixels, and where they end: rows
/// always 68 high (the list scrolls), a heading 68 high with 30 before it.
fn list_bounds(lines: &[Line]) -> (Vec<(f32, f32)>, f32) {
    let mut ys: Vec<(f32, f32)> = Vec::with_capacity(lines.len());
    let mut y = LIST_TOP;
    for (i, l) in lines.iter().enumerate() {
        if matches!(l, Line::Heading(_)) && i > 0 {
            y += 30.0;
        }
        ys.push((y, y + 68.0));
        y += 68.0;
    }
    (ys, y)
}

/// How far the list is scrolled so the line picked (and a heading over it)
/// is in sight, starting from where it stood (`previous`).
fn scroll_from(lines: &[Line], ys: &[(f32, f32)], end: f32, picked: usize, previous: f32) -> f32 {
    let most = (end - LIST_BOTTOM).max(0.0);
    // (A kept offset that is no number, or past a list that got shorter.)
    let mut scroll = if previous.is_finite() { previous.clamp(0.0, most) } else { 0.0 };
    if let Some(&(_, bottom)) = ys.get(picked) {
        let first = if picked > 0 && matches!(lines[picked - 1], Line::Heading(_)) { picked - 1 } else { picked };
        if bottom - scroll > LIST_BOTTOM {
            scroll = bottom - LIST_BOTTOM;
        }
        if ys[first].0 - scroll < LIST_TOP {
            scroll = ys[first].0 - LIST_TOP;
        }
    }
    scroll.clamp(0.0, most)
}

/// Where a tab's list stands scrolled for `picked`, having stood at
/// `previous` (reference pixels): for an engine to keep per tab and hand to
/// [`paint_hits_from`].
///
/// From upstream LarpCity #4408 (5cfdc250, by Altroo; 2026-12-10): the list stays
/// where it was unless the picked line would leave the sight, so moving back
/// up from the bottom moves the highlight inside the list instead of dragging
/// the list with it. With `previous` 0 it is the rule as it was.
pub fn list_scroll(lines: &[Line], picked: usize, previous: f32) -> f32 {
    let (ys, end) = list_bounds(lines);
    scroll_from(lines, &ys, end, picked, previous)
}

/// [`paint`], with where it put what a mouse can use (2026-12-07, plan
/// UI-4): the same picture, and the places for [`Hits::at`]. The list is laid
/// out anew each time (no offset kept): see [`paint_hits_from`].
pub fn paint_hits(v: &View, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>, Hits)> {
    paint_hits_from(v, w, h, 0.0)
}

/// [`paint_hits`] with the list standing where the engine kept it
/// (`previous`, from [`list_scroll`]; upstream LarpCity #4408, 2026-12-10). The
/// view itself is unchanged, so an engine that keeps no offset goes on
/// calling [`paint_hits`] and gets the picture it got before.
pub fn paint_hits_from(v: &View, w: u32, h: u32, previous: f32) -> Option<(u32, u32, Vec<[u8; 4]>, Hits)> {
    let mut hits = Hits::default();
    if w < 64 || h < 36 {
        return None;
    }
    let mut c = Canvas::new(w, h, v.chinese)?;
    let k = (w as f32 / 1920.0).min(h as f32 / 1080.0);
    let geo = Geo { k, ox: (w as f32 - 1920.0 * k) / 2.0, oy: (h as f32 - 1080.0 * k) / 2.0, text: v.text };
    // The background: the plum gradient (darkest bottom left, lightest top right), see-through.
    {
        let alpha = (255.0 * (1.0 - f32::from(v.see) / 100.0)).round() as u8;
        let (fw, fh) = ((w.max(2) - 1) as f32, (h.max(2) - 1) as f32);
        let px = c.px();
        for y in 0..h as usize {
            let t = y as f32 / fh;
            let (l, r) = (mix_rgb(PLUM_TL, PLUM_BL, t), mix_rgb(PLUM_TR, PLUM_BR, t));
            for x in 0..w as usize {
                let col = mix_rgb(l, r, x as f32 / fw);
                let i = (y * w as usize + x) * 4;
                px[i..i + 4].copy_from_slice(&[col.2, col.1, col.0, alpha]);
            }
        }
    }
    let line_t = geo.s(1.5).max(1.0);
    let tab_font = (TITLE_FACE, geo.px(27.0), 400);
    let heading_font = (HEAD_FACE, geo.px(35.0), 400);
    let label_font = (BODY_FACE, geo.px(24.0), 400);
    let help_font = (BODY_FACE, geo.px(25.0), 400);
    let help_strong = (BODY_FACE, geo.px(25.0), 600);

    // The title and the tabs.
    let title_font = (TITLE_FACE, geo.px(37.0), 400);
    c.text(geo.x(33.0), geo.y(45.0), &v.title, title_font, WHITE);
    // The engine's tag, small and dim after it, as Mudskipper's menu names its own.
    let tag_x = geo.x(33.0) + c.width(&v.title, title_font) + geo.s(14.0);
    c.text(tag_x, geo.y(47.0), &v.engine, (BODY_FACE, geo.px(19.0), 400), DIM);
    // As Darner's tab bar: a narrow strip over the list's width, each tab a light see-through
    // block as wide as its name, slanted at both sides, the tab shown white with dark letters.
    // What does not fit is hidden, faded out where it begins; the strip slides so the tab shown
    // is in sight. The keys that turn the tabs at both ends.
    let (ty0, ty1) = (geo.y(77.0), geo.y(112.0));
    let tmid = (ty0 + ty1) / 2.0;
    let (key_l, key_r) = if v.pad { ("LB", "RB") } else { ("Q", "E") };
    let (room0, room1) = (geo.x(76.0), geo.x(985.0));
    let (pad_x, gap, slant, fade) = (geo.s(15.0), geo.s(6.0), geo.s(6.0), geo.s(56.0));
    let widths: Vec<f32> = v.tabs.iter().map(|n| c.width(n, tab_font) + 2.0 * pad_x).collect();
    let mut starts = Vec::with_capacity(widths.len());
    let mut x = 0.0;
    for wd in &widths {
        starts.push(x);
        x += wd + gap;
    }
    let row_len = x - gap;
    let room = room1 - room0;
    let shown_end = starts[v.tab] + widths[v.tab] + if v.tab + 1 < widths.len() { fade } else { 0.0 };
    let shift = (shown_end - room).max(0.0).min((row_len - room).max(0.0));
    // The strip's ground before the tabs: what hidden parts and the fade go back to.
    let (sx0, sx1) = (0u32, ((room1 + slant * 2.0 + geo.s(400.0)) as u32).min(w));
    let (sy0, sy1) = ((ty0.floor() as u32).saturating_sub(1), (ty1.ceil() as u32 + 1).min(h));
    let ground: Vec<[u8; 4]> = {
        let bits = c.px();
        (sy0..sy1)
            .flat_map(|y| (sx0..sx1).map(move |x| (x, y)))
            .map(|(x, y)| {
                let i = ((y * w + x) * 4) as usize;
                [bits[i], bits[i + 1], bits[i + 2], bits[i + 3]]
            })
            .collect()
    };
    for (i, name) in v.tabs.iter().enumerate() {
        let x0 = room0 + starts[i] - shift;
        let x1 = x0 + widths[i];
        if x1 <= room0 - slant || x0 >= room1 + slant {
            continue;
        }
        let active = i == v.tab;
        let (hh, s) = (ty1 - ty0, slant);
        // Both sides lean as "/": the bottom further left than the top.
        // From upstream LarpCity #3574 (7c9ff1ee, by Magn-coder; 2026-12-10): the tab shown is solid
        // too. It was drawn without raising the picture's alpha, so on a see-through menu the
        // white tab let the game show through under its dark letters.
        c.shape((x0 - s, ty0, x1 + s, ty1), WHITE, if active { 1.0 } else { 0.16 }, true, |px, py| {
            let off = s * ((py - ty0) / hh - 0.5);
            (x0 - off - px).max(px - (x1 - off)).max(ty0 - py).max(py - ty1)
        });
        let tw = c.width(name, tab_font);
        c.text(x0 + (widths[i] - tw) / 2.0, tmid, name, tab_font, if active { INK } else { WHITE });
        hits.tabs.push((Rect { x0: x0.max(room0), y0: ty0, x1: x1.min(room1), y1: ty1 }, i));
    }
    // Past the ends: the ground again; just inside an end with more hidden past it, a fade to it.
    let (hidden_l, hidden_r) = (shift > 0.5, row_len - shift > room + 0.5);
    {
        let out = c.px();
        for y in sy0..sy1 {
            for x in sx0..sx1 {
                let fx = x as f32 + 0.5;
                let back = if fx < room0 || fx > room1 {
                    1.0
                } else if hidden_r && fx > room1 - fade {
                    (fx - (room1 - fade)) / fade
                } else if hidden_l && fx < room0 + fade {
                    ((room0 + fade) - fx) / fade
                } else {
                    0.0
                };
                if back > 0.0 {
                    let g = ground[((y - sy0) * (sx1 - sx0) + (x - sx0)) as usize];
                    let (i, k) = (((y * w + x) * 4) as usize, back.min(1.0));
                    for b in 0..3 {
                        out[i + b] = (f32::from(out[i + b]) * (1.0 - k) + f32::from(g[b]) * k).round() as u8;
                    }
                    // GDI's letters leave the alpha at 0: the ground's is kept.
                    out[i + 3] = g[3].max(out[i + 3]);
                }
            }
        }
    }
    let right_key = (room0 + row_len.min(room) + geo.s(35.0)).min(room1 + geo.s(35.0));
    for (kname, kx) in [(key_l, geo.x(48.0)), (key_r, right_key)] {
        let kf = (HEAD_FACE, geo.px(19.0), 700);
        let kw = c.width(kname, kf);
        let (bw, bh) = ((kw + geo.s(12.0)).max(geo.s(30.0)), geo.s(22.0));
        c.rect(kx - bw / 2.0, tmid - bh / 2.0, kx + bw / 2.0, tmid + bh / 2.0, WHITE, 1.0, true);
        c.text(kx - kw / 2.0, tmid, kname, kf, INK);
    }

    // The list: rows always 68 high (the list scrolls), a heading 68 high with 30 before it
    // (`list_bounds`), standing where it stood unless the picked line needs it moved
    // (`scroll_from`; upstream LarpCity #4408, 2026-12-10).
    let (top, bottom): (f32, f32) = (LIST_TOP, LIST_BOTTOM);
    let (ys, content_end) = list_bounds(&v.lines);
    let scroll = scroll_from(&v.lines, &ys, content_end, v.picked, previous);
    let (lx0, lx1): (f32, f32) = (33.0, 970.0);
    let arrow_right = 925.0;
    // The on/off words come in the view (2026-12-07, UI-1: this painter no
    // longer reads cmac's catalog, so both engines can use it).
    let yes_no = (v.words.on.as_str(), v.words.off.as_str());
    let mut counter = (0, 0);
    for (i, (l, &(y0, y1))) in v.lines.iter().zip(&ys).enumerate() {
        if matches!(l, Line::Row { .. }) {
            counter.1 += 1;
            if i == v.picked {
                counter.0 = counter.1;
            }
        }
        let (y0, y1) = (y0 - scroll, y1 - scroll);
        if y0 < top - 0.5 || y1 > bottom + 0.5 {
            continue;
        }
        // A heading is not left at the foot without its first row.
        if matches!(l, Line::Heading(_)) && ys.get(i + 1).is_some_and(|&(_, next)| next - scroll > bottom + 0.5) {
            continue;
        }
        let mid = geo.y((y0 + y1) / 2.0);
        match l {
            Line::Heading(title) => c.text(geo.x(lx0), geo.y(y0 + 35.0), title, heading_font, WHITE),
            Line::Graph { label, value, points } => draw_graph(&mut c, geo, label, value, points, mid, label_font, lx0),
            Line::Row { label, value, values, control, dim, pending } => {
                let picked = i == v.picked;
                let ink = if picked { INK } else if *dim { DIM } else { WHITE };
                if picked {
                    c.gradient(geo.x(lx0), geo.y(y0 + 2.0), geo.x(lx1), geo.y(y1 - 2.0), IVORY, LILAC);
                } else {
                    c.rect(geo.x(lx0), geo.y(y1) - line_t, geo.x(950.0), geo.y(y1), WHITE, 0.18, false);
                }
                if *pending {
                    c.disc(geo.x(lx0 + 7.0), mid, geo.s(3.5), PINK);
                }
                let label = c.fitted(label, label_font, geo.s(520.0));
                c.text(geo.x(lx0 + 16.0), mid, &label, label_font, ink);
                let label_end = geo.x(lx0 + 16.0) + c.width(&label, label_font);
                draw_control(&mut c, geo, *control, value, values, mid, arrow_right, picked, *dim, label_font, label_end, yes_no);
                // Where a mouse finds the row, its arrows and its slider (2026-12-07, UI-4).
                let (ry0, ry1) = (geo.y(y0), geo.y(y1));
                hits.rows.push((Rect { x0: geo.x(lx0), y0: ry0, x1: geo.x(lx1), y1: ry1 }, i));
                let arrows = matches!(control, Control::Number(_)) || (matches!(control, Control::Choice) && values.len() > 1);
                if arrows {
                    for (ax, right) in [(arrow_right - 36.0, false), (arrow_right, true)] {
                        hits.arrows.push((Rect { x0: geo.x(ax - 18.0), y0: ry0, x1: geo.x(ax + 18.0), y1: ry1 }, i, right));
                    }
                }
                if matches!(control, Control::Number(_)) {
                    hits.tracks.push((Rect { x0: geo.x(NUMBER_TRACK.0), y0: ry0, x1: geo.x(NUMBER_TRACK.1), y1: ry1 }, i));
                }
            }
        }
    }
    // Where the row picked is in the list, under it at the left: "17 / 24".
    if counter.0 > 0 {
        let (cf, cy) = ((BODY_FACE, geo.px(23.0), 400), geo.y(879.0));
        let here = counter.0.to_string();
        let rest = format!("  /  {}", counter.1);
        c.text(geo.x(lx0), cy, &here, cf, WHITE);
        let hw = c.width(&here, cf);
        c.text(geo.x(lx0) + hw, cy, &rest, cf, DIM);
    }
    // More above or below: a thin light bar at the list's right, as long as the part shown.
    let total = content_end - top;
    if total > bottom - top + 0.5 {
        let (bx0, bx1) = (geo.x(978.0), geo.x(985.0));
        let shown = (bottom - top) / total;
        let t0 = top + (bottom - top) * (scroll / total);
        let t1 = (t0 + (bottom - top) * shown).min(bottom);
        c.rect(bx0, geo.y(t0), bx1, geo.y(t1), WHITE, 0.3, true);
    }

    // The help on the right: the title level with the first heading, a pink line under it,
    // then the text 39 a line.
    let (hx0, hx1): (f32, f32) = (1182.0, 1869.0);
    let mut hy = top;
    c.text(geo.x(hx0), geo.y(hy + 35.0), &v.help_title, heading_font, WHITE);
    c.rect(geo.x(hx0), geo.y(hy + 63.0), geo.x(hx1), geo.y(hy + 63.0) + line_t, PINK, 0.9, true);
    hy += 109.0;
    let step = 39.0;
    for l in c.wrap(&v.help_text, help_font, geo.s(hx1 - hx0)) {
        c.text(geo.x(hx0), geo.y(hy), &l, help_font, WHITE);
        hy += step;
    }
    if v.options.len() > 1 {
        hy += 18.0;
        c.text(geo.x(hx0), geo.y(hy), &v.words.options, help_strong, WHITE);
        hy += 40.0;
        for (n, (o, current)) in v.options.iter().enumerate() {
            if hy > 960.0 {
                break;
            }
            if v.choosing == Some(n) {
                c.rect(geo.x(hx0), geo.y(hy - 19.0), geo.x(hx1), geo.y(hy + 19.0), WHITE, 0.25, true);
                c.rect(geo.x(hx0), geo.y(hy - 19.0), geo.x(hx0 + 6.0), geo.y(hy + 19.0), PINK, 0.9, true);
            }
            c.text(geo.x(hx0 + 26.0), geo.y(hy), o, if *current { help_strong } else { help_font }, if *current { IVORY } else { WHITE });
            hy += 38.0;
        }
    }
    if !v.notes.is_empty() {
        hy += 18.0;
        for note in &v.notes {
            // A line after a tab: plain help under the pink warning, in white.
            let (warn, plain) = note.split_once('\t').unwrap_or((note.as_str(), ""));
            for (part, ink, f) in [(warn, PINK, (BODY_FACE, geo.px(23.0), 400)), (plain, WHITE, help_font)] {
                for l in c.wrap(part, f, geo.s(hx1 - hx0)) {
                    if hy > 990.0 {
                        break;
                    }
                    c.text(geo.x(hx0), geo.y(hy), &l, f, ink);
                    hy += step;
                }
            }
        }
    }

    // The foot: what the menu says, and the buttons.
    let foot_mid = geo.y(1036.0);
    let foot_px = geo.px(30.0);
    hits.list = Some(Rect { x0: geo.x(lx0), y0: geo.y(top), x1: geo.x(lx1), y1: geo.y(bottom) });
    let mut right = geo.x(1884.0);
    let button_h = geo.s(17.0) * geo.text;
    for (n, (word, key)) in v.words.buttons.iter().enumerate().rev() {
        let end = right;
        right = foot_button(&mut c, geo, right, foot_mid, word, *key, v.pad, foot_px);
        hits.buttons.push((Rect { x0: right, y0: foot_mid - button_h, x1: end, y1: foot_mid + button_h }, n));
        right -= geo.s(36.0);
    }
    if let Some(note) = &v.foot_note {
        let f = (BODY_FACE, geo.px(24.0), 400);
        let beside = right - geo.x(33.0);
        let (mid, room) = if c.width(note, f) <= beside { (foot_mid, beside) } else { (geo.y(990.0), geo.s(1851.0)) };
        let note = c.fitted(note, f, room);
        c.text(geo.x(33.0), mid, &note, f, PINK);
    }

    // Reset the tab? Over all of it.
    if v.ask_reset {
        c.rect(0.0, 0.0, w as f32, h as f32, DIALOG, 1.0, true);
        let big = (HEAD_FACE, geo.px(80.0), 400);
        let mut yy = 448.0;
        for l in c.wrap(&v.words.reset_title, big, geo.s(900.0)) {
            c.text(geo.x(480.0), geo.y(yy), &l, big, WHITE);
            yy += 86.0;
        }
        let ly = yy - 86.0 + 53.0;
        c.gradient(geo.x(480.0), geo.y(ly), geo.x(1130.0), geo.y(ly) + geo.s(2.0).max(1.0), PINK, mix_rgb(PINK, DIALOG, 0.8));
        let mut ty = ly + 45.0;
        for l in c.wrap(&v.words.reset_text, help_font, geo.s(620.0)) {
            c.text(geo.x(480.0), geo.y(ty), &l, help_font, WHITE);
            ty += 39.0;
        }
        let mut right = geo.x(1884.0);
        right = foot_button(&mut c, geo, right, foot_mid, &v.words.no, 'B', v.pad, foot_px);
        right -= geo.s(36.0);
        foot_button(&mut c, geo, right, foot_mid, &v.words.yes, 'A', v.pad, foot_px);
    }
    if v.ask_reset {
        // Over all of it: only the dialog's two buttons are there to use.
        hits = Hits::default();
    }
    Some((w, h, c.finish(), hits))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::Words;

    fn row(label: &str) -> Line {
        Line::Row { label: label.into(), value: "b".into(), values: vec!["a".into(), "b".into()], control: Control::Choice, dim: false, pending: false }
    }

    fn sample(rows: usize) -> View {
        let mut lines = vec![Line::Heading("H".into())];
        lines.extend((0..rows).map(|i| row(&format!("Setting {i}"))));
        View {
            chinese: false,
            title: "MUDSKIPPER".into(),
            engine: "AMD engine".into(),
            tabs: (0..7).map(|i| format!("TAB NUMBER {i}")).collect(),
            tab: 5,
            lines,
            picked: 1,
            help_title: "T".into(),
            help_text: "some help text that wraps".into(),
            options: Vec::new(),
            choosing: None,
            notes: Vec::new(),
            foot_note: None,
            pad: false,
            ask_reset: false,
            see: 20,
            text: 1.0,
            words: Words {
                options: "Options".into(),
                buttons: [('Y', "RESET TAB"), ('X', "RESET"), ('T', "TAB"), ('A', "SELECT"), ('B', "BACK")].map(|(k, w)| (w.to_owned(), k)),
                reset_title: "RESET?".into(),
                reset_text: String::new(),
                yes: "YES".into(),
                no: "NO".into(),
                on: "On".into(),
                off: "Off".into(),
            },
        }
    }

    /// Upstream LarpCity #3574's test (7c9ff1ee; 2026-12-10), with this menu's white.
    #[test]
    fn the_tab_shown_is_solid_on_a_see_through_background() {
        let mut v = sample(2);
        (v.tab, v.see) = (0, 80);
        let (w, _, px) = paint(&v, 1920, 1080).expect("painted");
        // Inside the first tab, left of its name.
        assert_eq!(px[(80 * w + 84) as usize], [WHITE.0, WHITE.1, WHITE.2, 255]);
        // A tab not shown stays a light see-through block: not solid.
        v.tab = 1;
        let (w, _, px) = paint(&v, 1920, 1080).expect("painted");
        assert!(px[(80 * w + 84) as usize][3] < 255);
    }

    /// Upstream LarpCity #4408's tests (5cfdc250; 2026-12-10), on the list's rule.
    #[test]
    fn moving_up_from_the_bottom_moves_the_highlight_inside_the_list() {
        let lines: Vec<Line> = (0..24).map(|i| row(&format!("Setting {i}"))).collect();
        let (ys, end) = list_bounds(&lines);
        assert!(end > LIST_BOTTOM, "the list is longer than its sight");
        // The last line: scrolled to, at the foot.
        let last = list_scroll(&lines, 23, 0.0);
        assert_eq!(ys[23].1 - last, LIST_BOTTOM);
        // One up from there: the list stays, the highlight moves up inside it.
        let up = list_scroll(&lines, 22, last);
        assert_eq!(up, last);
        assert!(ys[22].1 - up < LIST_BOTTOM);
        // Laid out anew, the picked line is at the foot again (as `paint_hits` does).
        assert_eq!(ys[22].1 - list_scroll(&lines, 22, 0.0), LIST_BOTTOM);
        // The rule holds what it gave, and stays inside the list.
        for (picked, from) in [(23, 0.0), (22, last), (2, last), (0, 5000.0), (12, f32::NAN)] {
            let once = list_scroll(&lines, picked, from);
            assert_eq!(list_scroll(&lines, picked, once), once);
            assert!((0.0..=end - LIST_BOTTOM).contains(&once));
        }
    }

    #[test]
    fn scrolling_up_keeps_the_heading_with_its_first_row() {
        let mut lines: Vec<Line> = (0..24).map(|i| row(&format!("Setting {i}"))).collect();
        lines[9] = Line::Heading("section".into());
        let (ys, _) = list_bounds(&lines);
        let bottom = list_scroll(&lines, 23, 0.0);
        let up = list_scroll(&lines, 10, bottom);
        assert_eq!(ys[9].0 - up, LIST_TOP);
        // A list that fits is not scrolled, whatever stood before.
        assert_eq!(list_scroll(&lines[..3], 2, up), 0.0);
    }

    #[test]
    fn the_painter_keeps_the_list_where_the_engine_says_it_stood() {
        let mut v = sample(30);
        let line_y = |hits: &Hits, line: usize| hits.rows.iter().find(|&&(_, l)| l == line).map(|(r, _)| r.y0).expect("the line is drawn");
        // At the last row, then one row up with the list where it stood.
        v.picked = v.lines.len() - 1;
        let kept = list_scroll(&v.lines, v.picked, 0.0);
        let (.., at_bottom) = paint_hits_from(&v, 1920, 1080, kept).expect("painted");
        let was = line_y(&at_bottom, v.picked - 1);
        v.picked -= 1;
        let kept = list_scroll(&v.lines, v.picked, kept);
        let (.., one_up) = paint_hits_from(&v, 1920, 1080, kept).expect("painted");
        assert_eq!(line_y(&one_up, v.picked), was, "the line stays where it was drawn");
        // With no offset kept the picture is the one `paint_hits` always gave.
        let anew = paint_hits_from(&v, 1920, 1080, 0.0).expect("painted");
        let plain = paint_hits(&v, 1920, 1080).expect("painted");
        assert!(anew.2 == plain.2, "the same picture");
        assert!(line_y(&plain.3, v.picked) > was);
    }
}