//! What the Cyberpunk theme draws on its ground (2026-12-30), yellow and cyan: a cut corner and a row
//! of teeth at the right edge under every page ([`edge`], drawn once with the ground), and long
//! angular lines behind the Play page ([`lines`]), whose middle is free. Not behind the others: there
//! they would run through rows and buttons.

use super::kit::{ROSE, Ui, with_alpha};
use super::skin::{self, GLOW_FOOT};
use super::{TOP_H, lh, lw};

/// The theme's yellow, or the player's own accent.
fn yellow(alpha: f32) -> u32 {
    with_alpha(ROSE, alpha)
}

fn cyan(alpha: f32) -> u32 {
    with_alpha(GLOW_FOOT, alpha)
}

fn on() -> bool {
    skin::ALL[skin::current()].id == "cyberpunk"
}

fn way(ui: &Ui, points: &[(i32, i32)], width: f32, argb: u32) {
    for p in points.windows(2) {
        ui.c.line_argb(p[0].0, p[0].1, p[1].0, p[1].1, width, argb);
    }
}

/// The corner under the window's buttons and the teeth, clear of what the pages hold.
pub(super) fn edge(ui: &Ui) {
    if !on() {
        return;
    }
    let w = lw();
    let (x, y) = (w as f32, TOP_H as f32);
    ui.c.triangle_argb([(x - 26.0, y), (x, y), (x, y + 26.0)], yellow(0.85));
    way(ui, &[(w - 38, TOP_H), (w, TOP_H + 38)], 2.0, cyan(0.8));
    for n in 0..9 {
        let y = y + 246.0 + n as f32 * 13.0;
        ui.c.triangle_argb([(x, y), (x, y + 11.0), (x - 11.0, y)], cyan(0.7));
    }
}

/// The lines behind the Play page: in from the right edge, down at 45 degrees and on to the left;
/// and from the left edge down to the foot. What the page holds in its
/// middle, the cards and the left buttons are clear of them.
pub(super) fn lines(ui: &Ui) {
    if !on() {
        return;
    }
    let (w, h) = (lw(), lh());
    let top = TOP_H + 96;
    // (They end clear of the fish's glow in the middle, and over the cards.)
    way(ui, &[(w, top), (w - 170, top), (w - 262, top + 92), (w - 330, top + 92)], 3.0, yellow(0.5));
    way(ui, &[(w, top + 12), (w - 165, top + 12), (w - 257, top + 104), (w - 304, top + 104)], 1.0, yellow(0.4));
    for n in 0..5 {
        let x = w - 354 - n * 9;
        way(ui, &[(x, top + 98), (x + 12, top + 86)], 2.0, yellow(0.5));
    }
    // (Over the left buttons and down between them and the middle, clear of both.)
    let left = h - 330;
    way(ui, &[(0, left), (118, left), (296, left + 178), (296, h)], 3.0, cyan(0.4));
    way(ui, &[(0, left + 13), (112, left + 13), (283, left + 184), (283, h)], 1.0, cyan(0.3));
}
