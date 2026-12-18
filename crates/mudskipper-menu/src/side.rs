//! In-game F1 on both engines. Rebuilt 2026-12-18 to keep the scene visible
//! while adjusting settings. F3 and F5 use their own painters.
//! The control audit used vodka v0.7.7 F10 (settings/menu.rs, GPL-3.0-or-later).
//! Layout, symbols and rendering here are Mudskipper's own.

use crate::input::{Hits, Rect};
use crate::paint::{
    BODY_FACE, DIM, Geo, HEAD_FACE, INK, IVORY, LILAC, PINK, Rgb, TRACK, WHITE, mix_rgb,
};
use crate::raster::{Canvas, Font};
use crate::view::Control;

const PLUM: Rgb = (35, 22, 48);
const BERRY: Rgb = (67, 33, 70);
const RAIL: Rgb = (25, 16, 36);
const PEACH: Rgb = (255, 188, 157);
const MINT: Rgb = (143, 226, 202);

/// A line of a page as it is laid out.
#[derive(Clone, PartialEq, Debug)]
pub enum SideLine {
    /// A group of the page, closed or open; while open its lines follow it
    /// (indented) up to the next group. `count` says what it holds ("14
    /// settings").
    Group {
        title: String,
        open: bool,
        count: String,
    },
    Heading(String),
    /// A row: `default` marks a value the player has not chosen (the game's
    /// or the engine's own), shown with a small tag instead of "Game (2)".
    Row {
        label: String,
        value: String,
        values: Vec<String>,
        control: Control,
        dim: bool,
        pending: bool,
        default: bool,
    },
    /// Figures over time as bars, with the latest one's text.
    Graph {
        label: String,
        value: String,
        points: Vec<f32>,
    },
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

// 2026-12-18: use the same reference units for paint, scroll and mouse input.
// At 1080p the panel leaves 230 pixels on either side and 110 above and below.
const WIDTH: f32 = 1460.0;
const HEIGHT: f32 = 860.0;
const RAIL_W: f32 = 282.0;
const LIST_X0: f32 = 306.0;
const LIST_X1: f32 = 1016.0;
const LIST_TOP: f32 = 102.0;
const LIST_BOTTOM: f32 = 760.0;
const ROW_H: f32 = 50.0;
const GROUP_H: f32 = 57.0;
const HEADING_H: f32 = 39.0;
const GRAPH_H: f32 = 59.0;
const INDENT: f32 = 16.0;
const CARD_X: f32 = 1045.0;
const CARD_END: f32 = WIDTH - 24.0;

/// A rounded rectangle by its signed distance.
fn rounded(c: &mut Canvas, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32, rgb: Rgb, a: f32) {
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (hx, hy) = ((x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r);
    c.shape((x0, y0, x1, y1), rgb, a, true, |px, py| {
        let (qx, qy) = (
            ((px - cx).abs() - hx).max(0.0),
            ((py - cy).abs() - hy).max(0.0),
        );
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
            SideLine::Heading(_) => (
                if i > 0 && !matches!(lines[i - 1], SideLine::Group { .. }) {
                    18.0
                } else {
                    0.0
                },
                HEADING_H,
            ),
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
fn scroll_for(
    lines: &[SideLine],
    ys: &[(f32, f32)],
    end: f32,
    picked: usize,
    previous: f32,
) -> f32 {
    let most = (end - LIST_BOTTOM).max(0.0);
    // (A stored offset that is no number, or past a list that got shorter.)
    let mut scroll = if previous.is_finite() {
        previous.clamp(0.0, most)
    } else {
        0.0
    };
    if let Some(&(_, bottom)) = ys.get(picked) {
        let first = if picked > 0 && matches!(lines[picked - 1], SideLine::Heading(_)) {
            picked - 1
        } else {
            picked
        };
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

// 2026-12-18: coordinates below are panel-local until the painter publishes
// them. Text and controls share the same scale on fractional display sizes.
fn area(g: Geo, a: f32, b: f32, x: f32, y: f32) -> Rect {
    Rect {
        x0: g.x(a),
        y0: g.y(b),
        x1: g.x(x),
        y1: g.y(y),
    }
}

fn tile(
    c: &mut Canvas,
    g: Geo,
    x: f32,
    y: f32,
    end: f32,
    bottom: f32,
    r: f32,
    color: Rgb,
    alpha: f32,
) {
    let r = r.min((end - x) * 0.5).min((bottom - y) * 0.5);
    rounded(
        c,
        (g.x(x), g.y(y), g.x(end), g.y(bottom)),
        g.s(r),
        color,
        alpha,
    );
}

fn rule(c: &mut Canvas, g: Geo, x: f32, y: f32, end: f32) {
    c.rect(
        g.x(x),
        g.y(y),
        g.x(end),
        g.y(y) + g.s(1.).max(1.),
        IVORY,
        0.12,
        true,
    );
}

fn body(g: Geo, px: f32) -> Font {
    (BODY_FACE, g.px(px), 400)
}
fn strong(g: Geo, px: f32) -> Font {
    (HEAD_FACE, g.px(px), 600)
}

fn label(c: &mut Canvas, g: Geo, x: f32, end: f32, y: f32, text: &str, font: Font, color: Rgb) {
    let text = c.fitted(text, font, g.s(end - x));
    c.text(g.x(x), g.y(y), &text, font, color);
}

// 2026-12-18: use the same transparent Mudskipper artwork as the launcher.
// Decode once, then average the source pixels at each output size.
mod logo {
    use std::ffi::c_void;
    type Handle = *mut c_void;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateIconFromResourceEx(
            data: *const u8,
            size: u32,
            icon: i32,
            version: u32,
            width: i32,
            height: i32,
            flags: u32,
        ) -> Handle;
        fn DrawIconEx(
            dc: Handle,
            x: i32,
            y: i32,
            icon: Handle,
            w: i32,
            h: i32,
            step: u32,
            brush: Handle,
            flags: u32,
        ) -> i32;
        fn DestroyIcon(icon: Handle) -> i32;
    }

    // Draw the icon once over a transparent DIB. DrawIconEx writes
    // premultiplied BGRA, so downsampling also smooths the outer silhouette.
    const SIDE: usize = 256;
    fn load() -> Option<Vec<u8>> {
        const PNG: &[u8] = include_bytes!("../../../apps/mudskipper/assets/mudskipper.png");
        let mut tile = super::Canvas::new(SIDE as u32, SIDE as u32, false)?;
        tile.px().fill(0);
        let edge = SIDE as i32;
        // SAFETY: PNG is a complete static resource. We own both the DC and
        // the non-shared icon and always release the handle after drawing.
        unsafe {
            let icon = CreateIconFromResourceEx(
                PNG.as_ptr(),
                PNG.len() as u32,
                1,
                0x00030000,
                edge,
                edge,
                0,
            );
            if icon.is_null() {
                return None;
            }
            let ok = DrawIconEx(tile.dc, 0, 0, icon, edge, edge, 0, std::ptr::null_mut(), 3);
            DestroyIcon(icon);
            if ok == 0 {
                return None;
            }
        }
        Some(tile.px().to_vec())
    }
    pub(super) fn draw(c: &mut super::Canvas, g: super::Geo) -> bool {
        static PICTURE: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
        let Some(src) = PICTURE.get_or_init(load) else {
            return false;
        };
        let size = g.s(76.).round().max(1.) as usize;
        let (left, top) = (g.x(12.).round() as usize, g.y(7.).round() as usize);
        let stride = c.w as usize;
        let dest = c.px();
        for y in 0..size {
            for x in 0..size {
                let mut rgba = [0u32; 4];
                let mut n = 0;
                for sy in y * SIDE / size..((y + 1) * SIDE).div_ceil(size) {
                    for sx in x * SIDE / size..((x + 1) * SIDE).div_ceil(size) {
                        let p = (sy * SIDE + sx) * 4;
                        for (j, sum) in rgba.iter_mut().enumerate() {
                            *sum += u32::from(src[p + j]);
                        }
                        n += 1;
                    }
                }
                let i = ((top + y) * stride + left + x) * 4;
                let remain = 255 - rgba[3] / n;
                for j in 0..3 {
                    dest[i + j] =
                        (rgba[j] / n + u32::from(dest[i + j]) * remain / 255).min(255) as u8;
                }
                dest[i + 3] = (255 - (255 - u32::from(dest[i + 3])) * remain / 255) as u8;
            }
        }
        true
    }
}

// 2026-12-18: page numbers follow the actual localized page list, even when
// an engine or a running session has fewer pages.
fn navigation(c: &mut Canvas, g: Geo, v: &SideView, hits: &mut Hits) {
    c.rect(0., 0., g.x(RAIL_W), g.y(HEIGHT), RAIL, 0.88, true);
    let has_logo = logo::draw(c, g);
    let brand = Geo {
        text: g.text.min(1.05),
        ..g
    };
    label(
        c,
        brand,
        if has_logo { 94. } else { 22. },
        RAIL_W - 12.,
        46.,
        &v.title,
        strong(brand, 29.),
        IVORY,
    );
    rule(c, g, 22., 88., RAIL_W - 22.);
    let step = ((LIST_BOTTOM - LIST_TOP - 68.) / v.pages.len().max(1) as f32).min(65.);
    for (i, page) in v.pages.iter().enumerate() {
        let y = LIST_TOP + i as f32 * step;
        let mid = y + step / 2.;
        let selected = i == v.page;
        let focused = selected && v.in_pages;
        if selected {
            tile(
                c,
                g,
                14.,
                y + 4.,
                RAIL_W - 14.,
                y + step - 4.,
                11.,
                PINK,
                if focused { 1. } else { 0.19 },
            );
            if !focused {
                tile(c, g, 14., mid - 14., 18., mid + 14., 2., PINK, 1.);
            }
        }
        let color = if focused {
            INK
        } else if selected {
            PINK
        } else {
            DIM
        };
        c.text(
            g.x(30.),
            g.y(mid),
            &format!("{:02}", i + 1),
            strong(brand, 20.),
            color,
        );
        // 2026-12-18: keep the experimental warning legible in the narrow
        // sidebar. Both lines still belong to a single navigation target.
        let ink = if focused { INK } else if selected { IVORY } else { LILAC };
        let mut caption = |text: &str, y, size| {
            let mut font = strong(g, size);
            while font.1 > g.px(18.) && c.width(text, font) > g.s(RAIL_W - 88.) {
                font.1 -= 1;
            }
            label(c, g, 66., RAIL_W - 22., y, text, font, ink);
        };
        if step >= 60. && let Some(at) = page.find(['(', '（']) {
            caption(page[..at].trim_end(), mid - 12., 23. / g.text);
            caption(&page[at..], mid + 12., 20. / g.text);
        } else {
            caption(page, mid, 25.);
        }
        hits.tabs.push((area(g, 14., y, RAIL_W - 14., y + step), i));
    }
    // Page shortcuts stay in one place when a row's context changes.
    let key = if v.pad { "LB / RB" } else { "Q / E" };
    let f = strong(brand, 20.);
    let end = 44. + c.width(key, f) / g.k;
    if v.choosing.is_none() {
        tile(c, g, 24., 711., end, 743., 6., IVORY, 0.12);
        c.text(g.x(34.), g.y(727.), key, f, WHITE);
        label(
            c,
            g,
            end + 10.,
            RAIL_W - 12.,
            727.,
            &v.words.pages_hint,
            body(brand, 18.),
            DIM,
        );
    }
    label(
        c,
        brand,
        26.,
        RAIL_W - 14.,
        817.,
        &v.engine,
        strong(brand, 23.),
        LILAC,
    );
    label(
        c,
        g,
        LIST_X0 + 9.,
        CARD_X - 30.,
        45.,
        &v.heading,
        strong(g, 40.),
        IVORY,
    );
    rule(c, g, LIST_X0, 88., CARD_END);
    // The count refers to focusable entries only, skipping headings and charts.
    let selectable =
        |line: &&SideLine| matches!(line, SideLine::Row { .. } | SideLine::Group { .. });
    let n = v.lines.iter().filter(selectable).count();
    let at = v
        .lines
        .iter()
        .take(v.picked.saturating_add(1))
        .filter(selectable)
        .count();
    if n > 0 {
        c.text_right(
            g.x(CARD_END),
            g.y(46.),
            &format!("{at:02}  /  {n:02}"),
            strong(brand, 24.),
            LILAC,
        );
        c.capsule(g.x(CARD_END - 260.), g.y(44.), g.s(140.), g.s(5.), TRACK);
        let fill = 140. * at as f32 / n as f32;
        c.capsule(
            g.x(CARD_END - 260.),
            g.y(44.),
            g.s(fill.max(5.)),
            g.s(5.),
            PINK,
        );
    }
}

// 2026-12-18: keep the actual value at the right edge, budgeting space for it
// before fitting long labels. Mouse targets share the arrows' painted centers.
fn rows(c: &mut Canvas, g: Geo, v: &SideView, hits: &mut Hits) {
    let (ys, end) = heights(&v.lines);
    let scroll = scroll_for(&v.lines, &ys, end, v.picked, v.scroll);
    let inset = indented(&v.lines);
    let right = LIST_X1 - 18.;
    for (i, (line, &(a, b))) in v.lines.iter().zip(&ys).enumerate() {
        let (top, bottom) = (a - scroll, b - scroll);
        if top < LIST_TOP || bottom > LIST_BOTTOM {
            continue;
        }
        let mid = (top + bottom) / 2.;
        let left = LIST_X0 + if inset[i] { INDENT } else { 0. };
        let on = i == v.picked && !v.in_pages;
        let ink = if on { INK } else { WHITE };
        let soft = if on { (88, 53, 92) } else { DIM };
        let accent = if on { (137, 42, 90) } else { PINK };
        if matches!(line, SideLine::Row { .. } | SideLine::Group { .. }) {
            hits.rows.push((area(g, left, top, LIST_X1, bottom), i));
            if on {
                picked_bar(
                    c,
                    (g.x(left), g.y(top + 2.), g.x(LIST_X1), g.y(bottom - 2.)),
                    g.s(9.),
                );
            }
        }
        match line {
            SideLine::Heading(text) => {
                let font = strong(g, 21.);
                let title = c.fitted(&text.to_uppercase(), font, g.s(right - left - 16.));
                c.text(g.x(left + 10.), g.y(mid), &title, font, PEACH);
                let x = left + 26. + c.width(&title, font) / g.k;
                if x < right {
                    rule(c, g, x, mid, right);
                }
            }
            SideLine::Group { title, open, count } => {
                if !on {
                    tile(
                        c,
                        g,
                        left,
                        top + 2.,
                        LIST_X1,
                        bottom - 2.,
                        9.,
                        IVORY,
                        if *open { 0.14 } else { 0.07 },
                    );
                }
                if *open {
                    chevron_down(c, g.x(left + 25.), g.y(mid), g.s(16.), accent);
                } else {
                    c.chevron(g.x(left + 25.), g.y(mid), g.s(16.), true, accent);
                }
                let f = body(g, 18.);
                let count = c.fitted(count, f, g.s(210.));
                c.text_right(g.x(right), g.y(mid), &count, f, soft);
                let stop = right - c.width(&count, f) / g.k - 12.;
                label(c, g, left + 50., stop, mid, title, strong(g, 26.), ink);
            }
            SideLine::Graph {
                label: name,
                value,
                points,
            } => {
                label(
                    c,
                    g,
                    left + 16.,
                    left + 290.,
                    mid,
                    name,
                    body(g, 19.),
                    WHITE,
                );
                let max = points.iter().copied().fold(f32::EPSILON, f32::max);
                let x = left + 304.;
                let step = (right - 167. - x) / points.len().max(1) as f32;
                for (j, &p) in points.iter().enumerate() {
                    let a = g.x(x + j as f32 * step);
                    c.rect(
                        a,
                        g.y(mid + 18. - 36. * p.max(0.) / max),
                        a + g.s(step - 1.).max(1.),
                        g.y(mid + 18.),
                        PINK,
                        0.9,
                        true,
                    );
                }
                let font = body(g, 19.);
                let value = c.fitted(value, font, g.s(155.));
                c.text_right(g.x(right), g.y(mid), &value, font, WHITE);
            }
            SideLine::Row {
                label: name,
                value,
                values,
                control,
                dim,
                pending,
                default,
            } => {
                if !on {
                    rule(c, g, left + 15., bottom - 1., right);
                }
                if *pending {
                    c.disc(g.x(left + 8.), g.y(mid), g.s(4.), accent);
                }
                let arrows = matches!(control, Control::Number(_))
                    || matches!(control, Control::Choice) && values.len() > 1;
                if arrows && !dim {
                    for (ax, direction) in [(right - 46., false), (right - 6., true)] {
                        c.chevron(
                            g.x(ax),
                            g.y(mid),
                            g.s(14.),
                            direction,
                            if on { accent } else { LILAC },
                        );
                        hits.arrows
                            .push((area(g, ax - 19., top, ax + 19., bottom), i, direction));
                    }
                }
                let f = strong(g, 23.);
                let value_ink = if *dim {
                    soft
                } else if on {
                    INK
                } else {
                    IVORY
                };
                let start = match control {
                    Control::Switch(yes) => {
                        let x = right - 50.;
                        c.capsule(
                            g.x(x),
                            g.y(mid - 12.),
                            g.s(50.),
                            g.s(24.),
                            if *yes { accent } else { TRACK },
                        );
                        c.disc(
                            g.x(if *yes { right - 12. } else { x + 12. }),
                            g.y(mid),
                            g.s(9.),
                            IVORY,
                        );
                        // 2026-12-18: step back from On to Off. Stepping
                        // forward can wrap to Default on three-state rows.
                        if !dim {
                            hits.arrows
                                .push((area(g, x - 8., top, LIST_X1, bottom), i, !*yes));
                        }
                        let word = if *yes { &v.words.on } else { &v.words.off };
                        let word = c.fitted(word, f, g.s(180.));
                        c.text_right(g.x(x - 13.), g.y(mid), &word, f, value_ink);
                        x - 13. - c.width(&word, f) / g.k
                    }
                    Control::Input(typing) => {
                        crate::paint::input_box(
                            c,
                            g,
                            (g.x(right - 235.), g.x(right)),
                            g.y(mid),
                            value,
                            *typing,
                            on,
                            body(g, 20.),
                        ) / g.k
                    }
                    Control::Choice | Control::Number(_) => {
                        let x = right - if arrows && !dim { 74. } else { 0. };
                        // 2026-12-18: long modes can include a resolution.
                        // Use the row's spare room before truncating them.
                        let available =
                            (x - left - 48. - c.width(name, body(g, 21.)) / g.k).clamp(235., 390.);
                        let text = c.fitted(value, f, g.s(available));
                        c.text_right(g.x(x), g.y(mid), &text, f, value_ink);
                        let mut start = x - c.width(&text, f) / g.k;
                        if let Control::Number(t) = control {
                            let end = start - 20.;
                            let begin = (end - 128.).max(left + 324.);
                            if end - begin > 56. {
                                let x = begin + (end - begin) * t.clamp(0., 1.);
                                c.capsule(
                                    g.x(begin),
                                    g.y(mid - 2.5),
                                    g.s(end - begin),
                                    g.s(5.),
                                    TRACK,
                                );
                                if x - begin > 5. {
                                    c.capsule(
                                        g.x(begin),
                                        g.y(mid - 2.5),
                                        g.s(x - begin),
                                        g.s(5.),
                                        accent,
                                    );
                                }
                                c.disc(g.x(x), g.y(mid), g.s(7.), accent);
                                start = begin - 6.;
                            }
                        }
                        start
                    }
                };
                let font = if on { strong(g, 25.) } else { body(g, 21.) };
                let name = c.fitted(name, font, g.s(start - left - 32.));
                c.text(
                    g.x(left + 17.),
                    g.y(mid),
                    &name,
                    font,
                    if *dim { soft } else { ink },
                );
                if *default {
                    let x = left + 30. + c.width(&name, font) / g.k;
                    let f = strong(g, 16.);
                    let end = x + c.width(&v.words.default, f) / g.k + 15.;
                    if end + 10. < start {
                        tile(c, g, x, mid - 11., end, mid + 11., 5., ink, 0.10);
                        c.text(
                            g.x(x + 7.5),
                            g.y(mid),
                            &v.words.default,
                            f,
                            if on { soft } else { LILAC },
                        );
                    }
                }
            }
        }
    }
    hits.list = Some(area(g, LIST_X0, LIST_TOP, LIST_X1, LIST_BOTTOM));
    if end > LIST_BOTTOM {
        let span = LIST_BOTTOM - LIST_TOP;
        let length = (span * span / (end - LIST_TOP)).max(25.);
        let y = LIST_TOP + (span - length) * scroll / (end - LIST_BOTTOM);
        tile(
            c,
            g,
            LIST_X1 + 12.,
            LIST_TOP,
            LIST_X1 + 16.,
            LIST_BOTTOM,
            2.,
            IVORY,
            0.12,
        );
        tile(
            c,
            g,
            LIST_X1 + 12.,
            y,
            LIST_X1 + 16.,
            y + length,
            2.,
            LILAC,
            0.9,
        );
    }
}

/// 2026-12-18: the cropped painter supports direct selection from the help
/// card. Keep option IDs separate from the footer and dialog buttons.
pub const OPTION_BUTTON: usize = 1 << 16;

// Reserve space at the bottom for restart / unavailable messages before
// wrapping help. The selected choice stays visible even in very long lists.
fn details(c: &mut Canvas, g: Geo, v: &SideView, hits: &mut Hits, interactive: bool) {
    let (a, b) = (CARD_X + 22., CARD_END - 22.);
    let room = g.s(b - a);
    let g = Geo {
        text: g.text.min(1.3),
        ..g
    };
    let step = 26. * g.text;
    let font = body(g, 19.);
    tile(
        c,
        g,
        CARD_X,
        LIST_TOP,
        CARD_END,
        LIST_BOTTOM,
        14.,
        RAIL,
        0.68,
    );
    let mut notes = Vec::new();
    for note in &v.notes {
        let (warning, extra) = note.split_once('\t').unwrap_or((note, ""));
        for (text, color) in [(warning, PEACH), (extra, LILAC)] {
            notes.extend(
                c.wrap(text, font, room)
                    .into_iter()
                    .map(|line| (line, color)),
            );
        }
    }
    let choice_height = 37. * g.text;
    let reserve = if v.options.is_empty() {
        0.
    } else {
        57. + choice_height * v.options.len().min(3) as f32
    };
    let max_notes = (((LIST_BOTTOM - LIST_TOP - 145. - reserve) / step) as usize).min(notes.len());
    let mut limit = LIST_BOTTOM - 17.;
    if max_notes > 0 {
        limit -= max_notes as f32 * step + 15.;
        rule(c, g, a, limit, b);
        for (i, (text, color)) in notes.iter().take(max_notes).enumerate() {
            let more = i + 1 == max_notes && notes.len() > max_notes;
            let line = if more {
                format!("{text}…")
            } else {
                text.clone()
            };
            label(
                c,
                g,
                a,
                b,
                limit + 15. + (i as f32 + 0.5) * step,
                &line,
                font,
                *color,
            );
        }
        limit -= 12.;
    }
    let mut y = LIST_TOP + 17.;
    let title = strong(g, 29.);
    for line in c.wrap(&v.help_title, title, room).iter().take(2) {
        label(c, g, a, b, y + 16. * g.text, line, title, IVORY);
        y += 32. * g.text;
    }
    y += 10.;
    let help = c.wrap(&v.help_text, font, room);
    let n = (((limit - y - reserve) / step) as usize).min(help.len());
    for (i, line) in help.iter().take(n).enumerate() {
        let text = if i + 1 == n && n < help.len() {
            format!("{line}…")
        } else {
            line.clone()
        };
        label(c, g, a, b, y + step / 2., &text, font, LILAC);
        y += step;
    }
    if v.options.is_empty() {
        return;
    }
    y += 12.;
    rule(c, g, a, y, b);
    let count = v.options.len();
    let pos = v
        .choosing
        .or_else(|| v.options.iter().position(|o| o.1))
        .unwrap_or(0)
        .min(count - 1);
    let visible = (((limit - y - 45.) / choice_height) as usize)
        .max(1)
        .min(count);
    let first = pos.saturating_sub(visible / 2).min(count - visible);
    label(
        c,
        g,
        a,
        b - 100.,
        y + 23.,
        &v.words.options.to_uppercase(),
        strong(g, 20.),
        PINK,
    );
    if visible < count {
        c.text_right(
            g.x(b),
            g.y(y + 23.),
            &format!("{} / {}", pos + 1, count),
            body(g, 17.),
            DIM,
        );
    }
    y += 45.;
    for (i, (text, active)) in v.options.iter().enumerate().skip(first).take(visible) {
        let mid = y + choice_height / 2.;
        let focus = v.choosing == Some(i);
        if focus || *active {
            tile(
                c,
                g,
                a - 7.,
                y + 1.,
                b + 7.,
                y + choice_height - 1.,
                7.,
                if focus { PINK } else { MINT },
                if focus { 1. } else { 0.12 },
            );
        }
        let ink = if focus {
            INK
        } else if *active {
            MINT
        } else {
            WHITE
        };
        if *active {
            c.line(
                (g.x(a + 1.), g.y(mid)),
                (g.x(a + 6.), g.y(mid + 5.)),
                g.s(2.4),
                ink,
            );
            c.line(
                (g.x(a + 6.), g.y(mid + 5.)),
                (g.x(a + 15.), g.y(mid - 5.)),
                g.s(2.4),
                ink,
            );
        }
        label(
            c,
            g,
            a + 25.,
            b,
            mid,
            text,
            if *active || focus {
                strong(g, 22.)
            } else {
                font
            },
            ink,
        );
        if interactive && !v.in_pages {
            hits.buttons.push((
                area(g, a - 7., y, b + 7., y + choice_height),
                OPTION_BUTTON + i,
            ));
        }
        y += choice_height;
    }
}

// 2026-12-18: measure shortcut labels in the current locale. Each key and
// its caption are one target, including both answers to a confirmation.
fn actions(
    c: &mut Canvas,
    g: Geo,
    v: &SideView,
    hits: &mut Hits,
    items: &[(String, char)],
    left: f32,
    mut right: f32,
    mid: f32,
) {
    let scale = Geo {
        text: g.text.min(1.17),
        ..g
    };
    let f = strong(scale, 20.);
    let key_font = strong(scale, 18.);
    let mut buttons = Vec::new();
    for (index, (text, key)) in items.iter().enumerate() {
        if v.ask.is_none() && v.choosing.is_some() && !matches!(key, 'A' | 'B') {
            continue;
        }
        let key_text = match (*key, v.pad) {
            ('T', true) => "LB / RB".to_owned(),
            ('T', false) => "Q / E".to_owned(),
            (_, true) => key.to_string(),
            ('A', _) => "Enter".to_owned(),
            ('X', _) => "Space".to_owned(),
            ('Y', _) => "F".to_owned(),
            _ => "Esc".to_owned(),
        };
        let w = (c.width(&key_text, key_font) / g.k + 17.).max(32.);
        buttons.push((index, text, key_text, w, c.width(text, f) / g.k));
    }
    let space = right - left - buttons.iter().map(|b| b.3 + 35.).sum::<f32>();
    let ratio = (space / buttons.iter().map(|b| b.4).sum::<f32>().max(1.)).clamp(0., 1.);
    for (i, text, k, w, width) in buttons.into_iter().rev() {
        let x = right - width * ratio - w - 11.;
        tile(
            c,
            g,
            x,
            mid - 16.,
            x + w,
            mid + 16.,
            if v.pad { 16. } else { 6. },
            LILAC,
            0.17,
        );
        let key_x = x + (w - c.width(&k, key_font) / g.k) / 2.;
        c.text(g.x(key_x), g.y(mid), &k, key_font, IVORY);
        label(c, g, x + w + 10., right + 1., mid, text, f, WHITE);
        hits.buttons
            .push((area(g, x - 5., mid - 23., right + 5., mid + 23.), i));
        right = x - 24.;
    }
}

fn footer(c: &mut Canvas, g: Geo, v: &SideView, hits: &mut Hits) {
    rule(c, g, LIST_X0, 774., CARD_END);
    let y = if let Some(note) = &v.foot_note {
        c.disc(g.x(LIST_X0 + 8.), g.y(795.), g.s(4.), PEACH);
        label(
            c,
            g,
            LIST_X0 + 22.,
            CARD_END,
            795.,
            note,
            body(
                Geo {
                    text: g.text.min(1.14),
                    ..g
                },
                18.,
            ),
            PEACH,
        );
        832.
    } else {
        817.
    };
    actions(c, g, v, hits, &v.words.buttons, LIST_X0, CARD_END, y);
}

fn dialog(c: &mut Canvas, g: Geo, v: &SideView, ask: &Ask, hits: &mut Hits) {
    *hits = Hits::default();
    c.rect(0., 0., g.x(WIDTH), g.y(HEIGHT), RAIL, 0.82, true);
    let x = 310.;
    let end = WIDTH - x;
    let font = body(g, 21.);
    let step = 31. * g.text;
    let lines = c.wrap(&ask.text, font, g.s(end - x - 76.));
    let n = (450. / step) as usize;
    let shown = lines.len().min(n);
    let count = (n - shown).min(ask.items.len());
    let y = (HEIGHT - 194. - (shown + count) as f32 * step) * 0.5;
    let bottom = HEIGHT - y;
    tile(c, g, x - 1., y - 1., end + 1., bottom + 1., 18., PINK, 0.6);
    tile(c, g, x, y, end, bottom, 17., PLUM, 1.);
    label(
        c,
        g,
        x + 36.,
        end - 36.,
        y + 46.,
        &ask.title,
        strong(g, 34.),
        IVORY,
    );
    rule(c, g, x + 36., y + 86., end - 36.);
    let mut at = y + 105. + step / 2.;
    for text in lines.iter().take(shown) {
        label(c, g, x + 36., end - 36., at, text, font, LILAC);
        at += step;
    }
    for (i, text) in ask.items.iter().take(count).enumerate() {
        c.disc(g.x(x + 43.), g.y(at), g.s(4.), PINK);
        let more = i + 1 == count && count < ask.items.len();
        label(
            c,
            g,
            x + 61.,
            end - 36.,
            at,
            if more { "…" } else { text },
            font,
            WHITE,
        );
        at += step;
    }
    actions(
        c,
        g,
        v,
        hits,
        &[(ask.yes.clone(), 'A'), (ask.no.clone(), 'B')],
        x + 30.,
        end - 36.,
        bottom - 44.,
    );
}

// 2026-12-18: translate every target exactly once, including modal answers.
// Both engines dispatch input in the coordinates of the whole output.
fn translate(hits: &mut Hits, dx: f32, dy: f32) {
    let shift = |r: &mut Rect| {
        r.x0 += dx;
        r.x1 += dx;
        r.y0 += dy;
        r.y1 += dy;
    };
    for (r, _) in hits
        .tabs
        .iter_mut()
        .chain(&mut hits.rows)
        .chain(&mut hits.tracks)
        .chain(&mut hits.buttons)
    {
        shift(r);
    }
    for (r, _, _) in &mut hits.arrows {
        shift(r);
    }
    if let Some(r) = &mut hits.list {
        shift(r);
    }
}

fn panel(
    v: &SideView,
    w: u32,
    h: u32,
    interactive: bool,
) -> Option<(u32, u32, Vec<[u8; 4]>, Hits)> {
    if w < 64 || h < 36 {
        return None;
    }
    let k = (w as f32 / 1920.).min(h as f32 / 1080.);
    let (pw, ph) = ((WIDTH * k).round() as u32, (HEIGHT * k).round() as u32);
    let g = Geo {
        k,
        ox: 0.,
        oy: 0.,
        text: v.text.clamp(1., 1.4),
    };
    let mut c = Canvas::new(pw, ph, v.chinese)?;
    let alpha = (255. * (1. - f32::from(v.see.min(99)) / 100.)).round() as u8;
    for (y, row) in c.px().chunks_exact_mut(pw as usize * 4).enumerate() {
        let ty = y as f32 / ph as f32;
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            let color = mix_rgb(PLUM, BERRY, (x as f32 / pw as f32) * (1. - ty * 0.8));
            p.copy_from_slice(&[color.2, color.1, color.0, alpha]);
        }
    }
    let mut hits = Hits::default();
    navigation(&mut c, g, v, &mut hits);
    rows(&mut c, g, v, &mut hits);
    details(&mut c, g, v, &mut hits, interactive);
    footer(&mut c, g, v, &mut hits);
    if let Some(ask) = &v.ask {
        dialog(&mut c, g, v, ask, &mut hits);
    }
    translate(&mut hits, ((w - pw) / 2) as f32, ((h - ph) / 2) as f32);
    // GDI restores zero alpha on text. Apply the rounded mask after finish.
    let mut px = c.finish();
    let radius = g.s(22.);
    for y in 0..radius.ceil() as u32 {
        for x in 0..radius.ceil() as u32 {
            let d = (radius - x as f32 - 0.5).hypot(radius - y as f32 - 0.5);
            let coverage = (radius + 0.5 - d).clamp(0., 1.);
            for j in [y, ph - 1 - y] {
                for i in [x, pw - 1 - x] {
                    let p = &mut px[(j * pw + i) as usize];
                    p[3] = (f32::from(p[3]) * coverage).round() as u8;
                }
            }
        }
    }
    Some((pw, ph, px, hits))
}

/// A tight upload for centered overlays, including their opaque RGB fallback.
/// Hits still refer to the whole output, not the cropped texture.
pub fn paint_side_box(v: &SideView, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>, Hits)> {
    panel(v, w, h, true)
}

/// Engines that stretch their texture across the whole viewport need a
/// transparent margin. The panel and mouse positions match the tight version.
pub fn paint_side(v: &SideView, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>, Hits)> {
    let (pw, ph, px, hits) = panel(v, w, h, false)?;
    let mut output = vec![[0; 4]; w as usize * h as usize];
    let x = ((w - pw) / 2) as usize;
    let y = ((h - ph) / 2) as usize;
    for (dest, src) in output
        .chunks_exact_mut(w as usize)
        .skip(y)
        .zip(px.chunks_exact(pw as usize))
    {
        dest[x..x + src.len()].copy_from_slice(src);
    }
    Some((w, h, output, hits))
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
            SideLine::Group {
                title: "Quality".into(),
                open: true,
                count: "40 settings".into(),
            },
            SideLine::Heading("Detail".into()),
        ];
        lines.extend((0..rows).map(|i| row(&format!("Setting {i}"), i % 2 == 0)));
        lines.push(SideLine::Group {
            title: "Shadows".into(),
            open: false,
            count: "12 settings".into(),
        });
        SideView {
            chinese: false,
            title: "MUDSKIPPER".into(),
            engine: "NVIDIA engine".into(),
            pages: [
                "Display",
                "Controls",
                "Upscaling",
                "Graphics",
                "HUD and stats",
                "Memory & Tools",
                "Cheats",
            ]
            .map(String::from)
            .to_vec(),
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
                buttons: [
                    ('Y', "RESET ALL"),
                    ('X', "RESET"),
                    ('A', "SELECT"),
                    ('B', "BACK"),
                ]
                .map(|(k, w)| (w.to_owned(), k))
                .to_vec(),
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
    // 2026-12-18: verify both upload forms, the fallback probe, large text,
    // odd dimensions and the click coordinates used on an ultrawide output.
    fn centered_panel_keeps_the_scene_and_the_same_hit_targets() {
        let mut v = sample(false, 26);
        v.text = 1.4;
        v.pad = true;
        for (w, h) in [
            (320, 180),
            (1280, 720),
            (1601, 901),
            (2560, 1080),
            (1024, 768),
        ] {
            let (pw, ph, px, mut local) = paint_side_box(&v, w, h).unwrap();
            let (_, _, screen, global) = paint_side(&v, w, h).unwrap();
            // Only the cropped renderer handles direct clicks on the card.
            local.buttons.retain(|(_, b)| *b < OPTION_BUTTON);
            assert_eq!(local, global);
            assert!(pw < w && ph < h && pw > w / 2 && ph > h / 2);
            let (x, y) = ((w - pw) / 2, (h - ph) / 2);
            assert_eq!(px[0][3], 0);
            assert_eq!(screen[0][3], 0);
            assert_eq!(screen[((h / 2) * w + x - 1) as usize][3], 0);
            assert_eq!(
                screen[((y + ph / 2) * w + x + pw / 2) as usize],
                px[((ph / 2) * pw + pw / 2) as usize]
            );
            assert_eq!(
                global.at(x as f32 - 1., h as f32 / 2.),
                crate::input::Hit::Nothing
            );
            for (r, i) in &global.tabs {
                assert_eq!(
                    global.at((r.x0 + r.x1) / 2., (r.y0 + r.y1) / 2.),
                    crate::input::Hit::Tab(*i)
                );
            }
            assert!(global.rows.iter().any(|(_, i)| *i == v.picked));
        }
    }

    // 2026-12-18: even with a long warning and large type, the chosen
    // entry near the end of a long list must be visible and clickable.
    #[test]
    fn long_picker_keeps_the_cursor_above_the_footer() {
        let mut v = sample(false, 3);
        v.options = (0..100).map(|i| (format!("Value {i}"), i == 2)).collect();
        v.choosing = Some(97);
        v.text = 1.4;
        v.notes = vec!["A long warning about a restart. ".repeat(20)];
        v.help_text = "A detailed explanation. ".repeat(40);
        v.help_title = "Very long label for a setting that wraps".into();
        let (_, _, _, hits) = paint_side_box(&v, 1920, 1080).unwrap();
        let &(r, i) = hits
            .buttons
            .iter()
            .find(|(_, i)| *i == OPTION_BUTTON + 97)
            .unwrap();
        assert!(r.y1 <= hits.list.unwrap().y1);
        assert_eq!(
            hits.at((r.x0 + r.x1) / 2., (r.y0 + r.y1) / 2.),
            crate::input::Hit::Button(i)
        );
    }

    // 2026-12-18: click the switch itself to select the opposite value in
    // one step, without wrapping to the default on a three-state setting.
    #[test]
    fn switch_knob_steps_in_the_correct_direction() {
        for yes in [true, false] {
            let mut v = sample(false, 1);
            if let SideLine::Row { control, .. } = &mut v.lines[v.picked] {
                *control = Control::Switch(yes);
            }
            let (_, _, _, hits) = paint_side_box(&v, 1920, 1080).unwrap();
            let &(r, line, direction) = hits.arrows.first().unwrap();
            assert_eq!((line, direction), (v.picked, !yes));
            assert_eq!(
                hits.at((r.x0 + r.x1) / 2., (r.y0 + r.y1) / 2.),
                crate::input::Hit::Arrow { line, right: !yes }
            );
        }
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
        let lines: Vec<SideLine> = (0..40)
            .map(|i| row(&format!("Setting {i}"), false))
            .collect();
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
        for (picked, from) in [
            (39, 0.0),
            (38, last),
            (2, last),
            (0, 5000.0),
            (20, f32::NAN),
        ] {
            let once = side_scroll(&lines, picked, from);
            assert_eq!(side_scroll(&lines, picked, once), once);
            assert!((0.0..=end - LIST_BOTTOM).contains(&once));
        }
    }

    #[test]
    fn scrolling_up_keeps_the_heading_with_its_first_row() {
        let mut lines: Vec<SideLine> = (0..40)
            .map(|i| row(&format!("Setting {i}"), false))
            .collect();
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
        let line_y = |hits: &Hits, line: usize| {
            hits.rows
                .iter()
                .find(|&&(_, l)| l == line)
                .map(|(r, _)| r.y0)
                .expect("the line is drawn")
        };
        // At the last row, then one row up with the list where it stood.
        v.picked = v.lines.len() - 2;
        v.scroll = side_scroll(&v.lines, v.picked, 0.0);
        let (.., at_bottom) = paint_side(&v, 1920, 1080).expect("painted");
        let was = line_y(&at_bottom, v.picked - 1);
        v.picked -= 1;
        v.scroll = side_scroll(&v.lines, v.picked, v.scroll);
        let (.., one_up) = paint_side(&v, 1920, 1080).expect("painted");
        assert_eq!(
            line_y(&one_up, v.picked),
            was,
            "the line stays where it was drawn"
        );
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
        let Some(dir) = std::env::var_os("MUD_MENU_SHOT") else {
            return;
        };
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
