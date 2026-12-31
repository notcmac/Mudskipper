//! What the F1 panel's painter ([`crate::side`]) draws with: the palette, the
//! faces, the measures and the box a number is typed into.
//!
//! Moved here from cmac's `cmac-hle` `settings\look.rs` on 2026-12-07 (plan
//! UI-1). The menu over the whole screen it drew then is gone: the panel took
//! its place on 2026-12-18.

use crate::raster::*;

pub type Rgb = (u8, u8, u8);

// The palette of Mudskipper's own menu and launcher (`mudskipper-gpu`
// `overlay/ui.rs`), so that both engines' menus look the same: its text, ink
// on the selection bar, rose accent and dim text.
pub(crate) const WHITE: Rgb = (246, 242, 250);
pub(crate) const IVORY: Rgb = (255, 255, 255);
pub(crate) const LILAC: Rgb = (222, 198, 228);
pub(crate) const INK: Rgb = (24, 16, 32);
pub(crate) const PINK: Rgb = (246, 138, 178);
pub(crate) const DIM: Rgb = (176, 162, 194);
/// A switch's track when off (picked; not picked).
pub(crate) const TRACK_PICKED: Rgb = (176, 162, 194);
pub(crate) const TRACK: Rgb = (112, 96, 130);

// 2026-12-11, one font for all menus: the titles, tabs, pages, groups, headings and the
// foot's words are Segoe UI Semibold, the body's face at its semibold weight,
// in place of Bahnschrift SemiBold Condensed, so every menu this crate draws reads in
// one clean family. These menus measure every word (`Canvas::width`, by GDI)
// and lay it out by that, so a proportional face fits them; the grid's cells
// (`crate::font::cell_mask`) take a monospace one instead.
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

/// The input box of [`crate::view::Control::Input`] between `x0` and `x1` (pixels), its
/// middle at `mid`: a dark field framed lilac, or pink while it is typed,
/// `value` at its left and, while typed, a caret after it, then the unit
/// "fps" at its right in a dim ink (2026-12-12, for a frame cap typed by
/// hand). Where its text begins.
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
