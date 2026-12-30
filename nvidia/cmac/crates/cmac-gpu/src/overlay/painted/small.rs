//! The small performance panel, Mudskipper's own since 2026-12-12: on Mudskipper's card, the
//! frame rate large, then each figure in a segment of its own between fine dividers, in
//! Mudskipper's words: "60 fps | 120 fg | 16.7 ms | low 56". With frame generation the rate
//! shown comes second, as "fesr" when Mud-Vision's slides make the frames (frame extrapolation
//! slide reconstruction) and "fg" for FSR / DLSS / XeSS frame generation (the user, 2026-12-30);
//! then the frame time and the 1 % low unless the menu hides them. Mudskipper's
//! engine draws the same (`mudskipper-gpu`'s `overlay/look.rs`, `paint_small`).

use super::super::panels::{self, Part};
use super::canvas::{Align, Canvas, FIGURES};
use super::paint::{O_CYAN, O_LABEL, O_WHITE, Snapshot};

/// The reference's height: layouts are drawn for a screen of this many pixels and scaled to the
/// screen's own.
const REF_H: f32 = 941.0;

/// Reference units to pixels for a screen `height` high.
pub(super) fn scale(height: u32) -> f32 {
    (height as f32 / REF_H).max(0.5)
}

/// The sizes: the frame rate, the other figures and the words (reference units).
const BIG: f32 = 21.0;
const FIGURE: f32 = 14.0;
const WORD: f32 = 12.0;
/// The card's height, the line the texts stand on (from its top, under its stripe), the room at
/// its ends, between a figure and its word, and each side of a divider.
const HIGH: f32 = 36.0;
const BASE: f32 = 26.0;
const PAD: f32 = 14.0;
const GAP: f32 = 4.0;
const SPLIT: f32 = 11.0;

/// One text of a segment: what it says, its size, its weight and its colour.
type Piece = (String, f32, i32, [u8; 3]);

/// The small panel's segments for `s`, each its texts in order; `detail` adds the frame time and
/// the 1 % low ("--" until frames count).
fn segments(s: &Snapshot, detail: bool) -> Vec<Vec<Piece>> {
    let word = |w: &str| (w.to_owned(), WORD, 400, O_LABEL);
    let mut all = vec![vec![(format!("{:.0}", s.fps), BIG, 600, O_WHITE), word("fps")]];
    if s.generation.0 > 1 {
        all.push(vec![
            (format!("{:.0}", s.screen_fps), FIGURE, 600, O_CYAN),
            word(if s.slides { "fesr" } else { "fg" }),
        ]);
    }
    if detail {
        all.push(vec![
            (format!("{:.1}", s.frame_ms), FIGURE, 600, O_WHITE),
            word("ms"),
        ]);
        let low = if s.counted {
            format!("{:.0}", s.low1_fps)
        } else {
            "--".into()
        };
        all.push(vec![word("low"), (low, FIGURE, 600, O_WHITE)]);
    }
    all
}

/// Where a text's cell starts so that it stands on [`BASE`] (reference units): the canvas draws
/// figures of 18 units or less larger ([`FIGURES`]), and a face's line is about its size down.
fn top_for(size: f32, weight: i32) -> f32 {
    let drawn = if weight >= 600 && size <= 18.0 {
        size * FIGURES
    } else {
        size
    };
    BASE - drawn * 0.98
}

/// A fine divider at `x` (reference units) down the card's middle.
fn divider(c: &mut Canvas, x: f32, k: f32) {
    let (x0, wide) = ((x * k).round() as i32, k.round().max(1.0) as i32);
    let (y0, y1) = ((HIGH * 0.34 * k).round() as i32, (HIGH * 0.80 * k).round() as i32);
    for y in y0..y1 {
        for dx in 0..wide {
            c.put(x0 + dx, y, [255, 255, 255], 0.22);
        }
    }
}

/// The dot's radius, the line its middle is on, and the room after it (reference units).
const DOT: f32 = 3.4;
const DOT_AT: f32 = 19.0;
const DOT_GAP: f32 = 8.0;

/// A dot from `x` (reference units) that says how the title's own rate reads at a glance
/// (`super::super::card::health`: mint from 58 frames a second, amber from 40, red under), as
/// the dot of the line under F3's card (2026-12-22). Not a segment: the words are as they were.
/// Gives the room it took.
fn dot(c: &mut Canvas, x: f32, fps: f64, k: f32) -> f32 {
    let rgb = super::super::card::health_colour(super::super::card::health(fps));
    let (cx, cy, r) = ((x + DOT) * k, DOT_AT * k, DOT * k);
    for py in (cy - r - 1.0).floor() as i32..=(cy + r + 1.0).ceil() as i32 {
        for px in (cx - r - 1.0).floor() as i32..=(cx + r + 1.0).ceil() as i32 {
            let away = (px as f32 + 0.5 - cx).hypot(py as f32 + 0.5 - cy);
            let cover = (r + 0.5 - away).clamp(0.0, 1.0);
            if cover > 0.0 {
                c.put(px, py, rgb, cover);
            }
        }
    }
    DOT * 2.0 + DOT_GAP
}

/// The small panel ([`segments`]) on a picture as wide as it takes; the card goes under it
/// (`super::super::mud::card_under`).
pub(super) fn paint(s: &Snapshot, height: u32) -> Canvas {
    let k = scale(height) * panels::scale();
    let h = (HIGH * k).ceil() as u32;
    // Drawn on a wide picture first, then cut to what it took: the same room at both ends.
    let mut c = Canvas::new((1400.0 * k).ceil() as u32, h);
    c.k = k;
    let mut x = PAD;
    x += dot(&mut c, x, s.fps, k);
    for (n, segment) in segments(s, panels::shows(Part::SmallDetail)).iter().enumerate() {
        if n > 0 {
            x += SPLIT;
            divider(&mut c, x, k);
            x += SPLIT + 1.0;
        }
        for (i, (t, size, weight, colour)) in segment.iter().enumerate() {
            if i > 0 {
                x += GAP;
            }
            x += c.text(
                x * k,
                top_for(*size, *weight) * k,
                size * k,
                *weight,
                *colour,
                1.0,
                Align::Left,
                t,
            ) / k;
        }
    }
    let w = (((x + PAD) * k).ceil() as u32).min(c.w);
    let mut out = Canvas::new(w, h);
    out.k = k;
    for row in 0..h {
        let from = (row * c.w * 4) as usize;
        let to = (row * w * 4) as usize;
        out.px[to..to + (w * 4) as usize].copy_from_slice(&c.px[from..from + (w * 4) as usize]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(generation: u32, counted: bool) -> Snapshot {
        Snapshot {
            fps: 60.0,
            frame_ms: 16.7,
            low1_fps: 56.0,
            generation: (generation, false),
            screen_fps: 120.0,
            slides: false,
            counted,
            height: 1080,
        }
    }

    fn words(segments: &[Vec<Piece>]) -> Vec<Vec<&str>> {
        segments
            .iter()
            .map(|s| s.iter().map(|p| p.0.as_str()).collect())
            .collect()
    }

    #[test]
    fn the_small_panel_speaks_mudskippers_words_not_cmacs() {
        let all = segments(&snapshot(2, true), true);
        assert_eq!(
            words(&all),
            [
                vec!["60", "fps"],
                vec!["120", "fg"],
                vec!["16.7", "ms"],
                vec!["low", "56"]
            ]
        );
        assert!(all
            .iter()
            .flatten()
            .all(|p| !matches!(p.0.as_str(), "FPS" | "1%")));
        // The frame rate is the one large figure.
        assert!(all.iter().flatten().filter(|p| p.1 == BIG).count() == 1 && all[0][0].1 == BIG);
    }

    /// Mud-Vision's slides are "fesr", other frame generation "fg" (the user, 2026-12-30).
    #[test]
    fn mud_vision_slides_say_fesr_and_frame_generation_fg() {
        let fesr = Snapshot { slides: true, ..snapshot(4, true) };
        assert_eq!(words(&segments(&fesr, false)), [vec!["60", "fps"], vec!["120", "fesr"]]);
        assert_eq!(words(&segments(&snapshot(2, true), false)), [vec!["60", "fps"], vec!["120", "fg"]]);
        // No generated frames: neither word.
        let none = Snapshot { slides: true, ..snapshot(0, true) };
        assert_eq!(words(&segments(&none, false)), [vec!["60", "fps"]]);
    }

    #[test]
    fn without_frame_generation_or_detail_it_is_shorter() {
        assert_eq!(
            words(&segments(&snapshot(0, false), true)),
            [vec!["60", "fps"], vec!["16.7", "ms"], vec!["low", "--"]]
        );
        assert_eq!(words(&segments(&snapshot(0, true), false)), [vec!["60", "fps"]]);
    }

    #[test]
    fn every_text_stands_on_one_line() {
        // Bottoms (top plus drawn size, about) meet within a unit.
        for (size, weight) in [(BIG, 600), (FIGURE, 600), (WORD, 400)] {
            let drawn = if weight >= 600 && size <= 18.0 {
                size * FIGURES
            } else {
                size
            };
            assert!((top_for(size, weight) + drawn * 0.98 - BASE).abs() < 1e-3);
            assert!(top_for(size, weight) >= 0.0);
        }
    }
}
