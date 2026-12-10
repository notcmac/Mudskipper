//! The mod menu's side panel (2026-12-09, the user: "click a key or a
//! particular combination of button on the controller ... to open a side
//! menu for the mod menu"): a narrow list at the left of the screen in the
//! style trainers use, a banner, the menu's path and place, its rows, and
//! a box with what the row picked does and what came of it. Painted with
//! GDI like the settings menu (`crate::side`); the rest of the picture is
//! left all but clear, so the game shows beside it.
//!
//! Only larp (the NVIDIA engine) shows it; Mudskipper's menu is untouched.

use crate::paint::{BODY_FACE, DIM, Geo, HEAD_FACE, INK, IVORY, PINK, Rgb, TITLE_FACE, WHITE, mix_rgb};
use crate::raster::Canvas;

/// The panel's ground and banner colours.
const GROUND: Rgb = (18, 10, 28);
const BANNER_L: Rgb = (246, 138, 178);
const BANNER_R: Rgb = (120, 48, 122);

/// What a row of the panel is: a press, a submenu, a switch, or a value
/// picked with left and right.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PanelKind {
    Action,
    Sub,
    Toggle(bool),
    Choice,
}

#[derive(Clone, PartialEq, Debug)]
pub struct PanelRow {
    pub label: String,
    /// The value of a choice (or a note after an action, dim).
    pub value: String,
    pub kind: PanelKind,
    /// Not offered now: dimmed.
    pub dim: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct PanelView {
    pub chinese: bool,
    /// The banner's word.
    pub title: String,
    /// Where in the menu ("MAIN MENU", "VEHICLE").
    pub path: String,
    pub rows: Vec<PanelRow>,
    pub picked: usize,
    /// What the row picked does.
    pub about: String,
    /// What came of the row's last press: made (true) or why not.
    pub note: Option<(bool, String)>,
    /// The keys, at the foot.
    pub hint: String,
    /// The menu's text size (1.0 the default).
    pub text: f32,
}

/// The panel's place at 1920 x 1080 (scaled to the output).
const X0: f32 = 64.0;
const X1: f32 = 560.0;
const TOP: f32 = 84.0;
const BANNER_H: f32 = 104.0;
const PATH_H: f32 = 40.0;
const ROW_H: f32 = 42.0;
/// Rows shown at once; more scroll.
const SHOWN: usize = 13;

/// The panel as a picture `w` x `h` (RGBA), or none if GDI cannot paint.
pub fn paint_panel(v: &PanelView, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if w < 64 || h < 36 {
        return None;
    }
    let mut c = Canvas::new(w, h, v.chinese)?;
    let k = (w as f32 / 1920.0).min(h as f32 / 1080.0);
    // (Anchored at the left, not centred: the panel stays at the screen's edge.)
    let geo = Geo { k, ox: 0.0, oy: (h as f32 - 1080.0 * k) / 2.0, text: v.text };
    // All but clear everywhere: a pixel GDI does not touch is made solid at
    // the end (`Canvas::finish`), so the ground is given the least alpha.
    for p in c.px().chunks_exact_mut(4) {
        p.copy_from_slice(&[0, 0, 0, 1]);
    }
    let (x0, x1) = (geo.x(X0), geo.x(X1));
    let pad = geo.s(18.0);

    // The banner: a pink to plum band with the title.
    let (b0, b1) = (geo.y(TOP), geo.y(TOP + BANNER_H));
    {
        let (wi, hi) = (w as i32, h as i32);
        let px = c.px();
        for y in (b0 as i32).max(0)..(b1 as i32).min(hi) {
            for x in (x0 as i32).max(0)..(x1 as i32).min(wi) {
                let col = mix_rgb(BANNER_L, BANNER_R, (x as f32 - x0) / (x1 - x0).max(1.0));
                Canvas::put(px, wi, hi, x, y, col, 0.96, true);
            }
        }
    }
    let title_font = (TITLE_FACE, geo.px(58.0), 400);
    let tw = c.width(&v.title, title_font);
    c.text((x0 + x1 - tw) / 2.0, (b0 + b1) / 2.0, &v.title, title_font, IVORY);

    // The path and the place: "VEHICLE        2 / 4".
    let (p0, p1) = (b1, b1 + geo.s(PATH_H));
    c.rect(x0, p0, x1, p1, GROUND, 0.94, true);
    let small = (HEAD_FACE, geo.px(22.0), 400);
    c.text(x0 + pad, (p0 + p1) / 2.0, &v.path, small, PINK);
    let place = if v.rows.is_empty() { String::new() } else { format!("{} / {}", v.picked.min(v.rows.len() - 1) + 1, v.rows.len()) };
    c.text_right(x1 - pad, (p0 + p1) / 2.0, &place, small, DIM);

    // The rows, scrolled so the picked one shows.
    let first = if v.rows.len() <= SHOWN { 0 } else { v.picked.saturating_sub(SHOWN / 2).min(v.rows.len() - SHOWN) };
    let row_h = geo.s(ROW_H);
    let font = (BODY_FACE, geo.px(21.0), 400);
    let mut y = p1;
    for (i, row) in v.rows.iter().enumerate().skip(first).take(SHOWN) {
        let picked = i == v.picked;
        let (r0, r1) = (y, y + row_h);
        let mid = (r0 + r1) / 2.0;
        if picked {
            c.rect(x0, r0, x1, r1, IVORY, 0.97, true);
            c.rect(x0, r0, x0 + geo.s(5.0), r1, PINK, 1.0, true);
        } else {
            c.rect(x0, r0, x1, r1, GROUND, 0.82, true);
        }
        let ink = match (picked, row.dim) {
            (true, false) => INK,
            (true, true) => (120, 108, 136),
            (false, false) => WHITE,
            (false, true) => (120, 108, 136),
        };
        // The value at the right first, so the label can be cut before it.
        let mut right = x1 - pad;
        match row.kind {
            PanelKind::Sub => {
                c.chevron(right - geo.s(5.0), mid, geo.s(14.0), true, if picked { INK } else { PINK });
                right -= geo.s(22.0);
            }
            PanelKind::Toggle(on) => {
                let s = geo.s(20.0);
                let bx = (right - s, mid - s / 2.0, right, mid + s / 2.0);
                if on {
                    c.rect(bx.0, bx.1, bx.2, bx.3, PINK, 1.0, true);
                    c.line((bx.0 + s * 0.22, mid), (bx.0 + s * 0.42, bx.3 - s * 0.24), geo.s(2.5), IVORY);
                    c.line((bx.0 + s * 0.42, bx.3 - s * 0.24), (bx.2 - s * 0.2, bx.1 + s * 0.24), geo.s(2.5), IVORY);
                } else {
                    c.outline(bx.0, bx.1, bx.2, bx.3, geo.s(2.0), ink, 1.0);
                }
                right -= s + geo.s(12.0);
            }
            PanelKind::Choice => {
                let room = (x1 - x0) * 0.5;
                let text = c.fitted(&row.value, font, room);
                let vw = c.width(&text, font);
                let arrow = geo.s(12.0);
                c.chevron(right - geo.s(3.0), mid, arrow, true, ink);
                let tx = right - geo.s(16.0) - vw;
                c.text(tx, mid, &text, font, ink);
                c.chevron(tx - geo.s(12.0), mid, arrow, false, ink);
                right = tx - geo.s(28.0);
            }
            PanelKind::Action => {
                if !row.value.is_empty() {
                    let room = (x1 - x0) * 0.4;
                    let text = c.fitted(&row.value, font, room);
                    let vw = c.width(&text, font);
                    c.text(right - vw, mid, &text, font, if picked { (110, 96, 124) } else { DIM });
                    right -= vw + geo.s(14.0);
                }
            }
        }
        let label = c.fitted(&row.label, font, (right - x0 - pad * 1.2).max(0.0));
        c.text(x0 + pad, mid, &label, font, ink);
        y = r1;
    }
    // More above or below: a pink tick at the edge.
    if first > 0 {
        c.rect(x0, p1, x1, p1 + geo.s(3.0), PINK, 0.8, true);
    }
    if first + SHOWN < v.rows.len() {
        c.rect(x0, y - geo.s(3.0), x1, y, PINK, 0.8, true);
    }

    // What the row does, and what came of it.
    let about_font = (BODY_FACE, geo.px(18.0), 400);
    let room = x1 - x0 - pad * 2.0;
    let mut lines: Vec<(String, Rgb)> = c.wrap(&v.about, about_font, room).into_iter().map(|l| (l, WHITE)).collect();
    if let Some((made, note)) = &v.note {
        let colour = if *made { (150, 230, 170) } else { PINK };
        lines.extend(c.wrap(note, about_font, room).into_iter().map(|l| (l, colour)));
    }
    lines.truncate(6);
    if !lines.is_empty() {
        let line_h = geo.s(25.0);
        let (d0, d1) = (y + geo.s(8.0), y + geo.s(8.0) + line_h * lines.len() as f32 + pad);
        c.rect(x0, d0, x1, d1, GROUND, 0.9, true);
        c.rect(x0, d0, x1, d0 + geo.s(3.0), PINK, 1.0, true);
        for (i, (line, colour)) in lines.iter().enumerate() {
            c.text(x0 + pad, d0 + pad / 2.0 + line_h * (i as f32 + 0.5) + geo.s(2.0), line, about_font, *colour);
        }
        y = d1;
    }
    // The keys.
    let hint_font = (BODY_FACE, geo.px(16.0), 400);
    let hint = c.fitted(&v.hint, hint_font, x1 - x0);
    let hy0 = y + geo.s(6.0);
    let hy1 = hy0 + geo.s(30.0);
    c.rect(x0, hy0, x1, hy1, GROUND, 0.75, true);
    c.text(x0 + pad, (hy0 + hy1) / 2.0, &hint, hint_font, DIM);
    Some((w, h, c.finish()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PanelView {
        let row = |label: &str, value: &str, kind: PanelKind| PanelRow { label: label.into(), value: value.into(), kind, dim: false };
        PanelView {
            chinese: false,
            title: "MUDSKIPPER".into(),
            path: "VEHICLE".into(),
            rows: vec![
                row("Spawn vehicle", "Sports coupe (7)", PanelKind::Choice),
                row("Repair vehicle", "", PanelKind::Action),
                row("God mode", "", PanelKind::Toggle(true)),
                row("Never wanted", "", PanelKind::Toggle(false)),
                row("World", "", PanelKind::Sub),
            ],
            picked: 0,
            about: "Spawns one of the game's own cheat vehicles in front of you.".into(),
            note: Some((true, "Spawned in front of you.".into())),
            hint: "Enter select · Esc back · ← → change · F8 close".into(),
            text: 1.0,
        }
    }

    /// The panel paints at small and large sizes, and the screen beside it
    /// is all but clear.
    #[test]
    fn the_panel_paints_and_leaves_the_rest_clear() {
        for (w, h) in [(320, 180), (1920, 1080), (3840, 2160)] {
            let (pw, ph, px) = paint_panel(&sample(), w, h).expect("painted");
            assert_eq!((pw, ph, px.len()), (w, h, (w * h) as usize));
            // A pixel at the right of the screen, far from the panel.
            let p = px[(h as usize / 2) * w as usize + w as usize - 4];
            assert!(p[3] <= 1, "{p:?}");
        }
    }

    /// A picture of the panel for a look, written as `panel.ppm` to the
    /// folder `MUD_MENU_SHOT` names (as the menu's own pictures).
    #[test]
    #[ignore]
    fn panel_picture() {
        let Some(dir) = std::env::var_os("MUD_MENU_SHOT") else { return };
        let (w, h, px) = paint_panel(&sample(), 1920, 1080).expect("painted");
        let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
        for p in px {
            // Over a mid grey, as the game would be behind it.
            let a = f32::from(p[3]) / 255.0;
            out.extend((0..3).map(|i| (f32::from(p[i]) * a + 90.0 * (1.0 - a)).round() as u8));
        }
        std::fs::write(std::path::Path::new(&dir).join("panel.ppm"), out).expect("written");
    }
}
