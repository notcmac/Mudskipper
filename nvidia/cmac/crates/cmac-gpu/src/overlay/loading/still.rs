//! The loading picture painted by the processor (2026-12-30): what stands in the game's window
//! before its first present, where the card has nothing to draw into yet.
//!
//! It takes the same parts the card is given ([`super::parts`]) and paints them by the rules of the
//! card's programs (`super::super::stage`), so the picture of the first present stands on the very
//! pixels this one stood on.

use super::Sheet;
use crate::overlay::stage::{Ink, Part, Piece, Shape};

/// `parts` back to front on a ground `w` x `h`, their pieces of `sheet`: blue, green, red and an
/// unused byte a pixel, rows top to bottom, as a window's bitmap has them.
pub(super) fn painted((w, h): (u32, u32), parts: &[Part], sheet: &Sheet) -> Vec<u8> {
    let size = (w as usize, h as usize);
    let mut px = vec![0u8; size.0 * size.1 * 4];
    for part in parts {
        match part {
            Part::Shape(s) => shape(&mut px, size, s),
            Part::Piece(p) => piece(&mut px, size, p, sheet),
            // (Glass and lines of frame times: this picture has none.)
            Part::Pane(_) | Part::Plot(_) => {}
        }
    }
    px
}

/// `rgb` at `alpha` over a pixel, rounded as the card's blend rounds.
fn over(px: &mut [u8], rgb: [f32; 3], alpha: f32) {
    let alpha = alpha.clamp(0.0, 1.0);
    for (to, c) in px.iter_mut().zip([rgb[2], rgb[1], rgb[0]]) {
        *to = (c * 255.0 * alpha + f32::from(*to) * (1.0 - alpha) + 0.5) as u8;
    }
}

fn mix(a: Ink, b: Ink, by: f32) -> Ink {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * by)
}

/// The pixels of `most` whose middles lie between `from` and `to`, and one more on either side.
fn between(from: f32, to: f32, most: usize) -> std::ops::Range<usize> {
    let at = |v: f32| v.clamp(0.0, most as f32) as usize;
    at((from - 1.0).floor())..at((to + 1.0).ceil())
}

/// A rounded box: its fill, and the light around it. (Its outline is left out: no shape of this
/// picture has one.)
fn shape(px: &mut [u8], (w, h): (usize, usize), s: &Shape) {
    let [x0, y0, x1, y1] = s.frame;
    let r = s.radius.min((x1 - x0) / 2.0).min((y1 - y0) / 2.0).max(0.0);
    let middle = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
    let half = [(x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r];
    // The ground: every pixel well inside a box without corners, a row of it one colour.
    let ground = s.down && r == 0.0 && x0 <= -1.0 && y0 <= -1.0 && x1 >= w as f32 + 1.0 && y1 >= h as f32 + 1.0;
    let solid = ground && s.fill.iter().all(|f| f[3] * s.alpha >= 1.0);
    for y in between(y0 - s.reach, y1 + s.reach, h) {
        let at = y as f32 + 0.5;
        let down = ((at - y0) / (y1 - y0).max(1.0)).clamp(0.0, 1.0);
        let row = &mut px[y * w * 4..][..w * 4];
        if solid {
            let [r, g, b, _] = mix(s.fill[0], s.fill[1], down).map(|c| (c * 255.0 + 0.5) as u8);
            row.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[b, g, r, 0]));
            continue;
        }
        let qy = (at - middle[1]).abs() - half[1];
        for x in between(x0 - s.reach, x1 + s.reach, w) {
            let along = x as f32 + 0.5;
            let qx = (along - middle[0]).abs() - half[0];
            // How far the pixel's middle is outside the box.
            let (ox, oy) = (qx.max(0.0), qy.max(0.0));
            let off = (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r;
            let cover = (0.5 - off).clamp(0.0, 1.0);
            let light = if s.reach > 0.0 { (1.0 - off.max(0.0) / s.reach).max(0.0) } else { 0.0 };
            let light = light * light * s.glow[3] * (1.0 - cover);
            let fill = mix(s.fill[0], s.fill[1], if s.down { down } else { ((along - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0) });
            let filled = fill[3] * cover;
            let all = filled + light;
            if all > 0.0 {
                let rgb = std::array::from_fn(|i| (fill[i] * filled + s.glow[i] * light) / all.max(0.0001));
                over(&mut row[x * 4..][..3], rgb, all * s.alpha);
            }
        }
    }
}

/// A part of the painted sheet as large as it was painted, on whole pixels.
fn piece(px: &mut [u8], (w, h): (usize, usize), p: &Piece, (wide, _, pixels): &Sheet) {
    let from = p.from.map(|v| v.max(0.0) as usize);
    let to = p.to.map(|v| v.round() as i64);
    for (n, y) in (from[1]..from[3]).enumerate() {
        for (m, x) in (from[0]..from[2]).enumerate() {
            let (tx, ty) = (to[0] + m as i64, to[1] + n as i64);
            let Some(&[r, g, b, a]) = pixels.get(y * *wide as usize + x).filter(|c| c[3] > 0) else { continue };
            if tx < 0 || ty < 0 || tx >= w as i64 || ty >= h as i64 {
                continue;
            }
            let rgb = [r, g, b].map(|c| f32::from(c) / 255.0);
            over(&mut px[(ty as usize * w + tx as usize) * 4..][..3], rgb, f32::from(a) / 255.0 * p.alpha);
        }
    }
}
