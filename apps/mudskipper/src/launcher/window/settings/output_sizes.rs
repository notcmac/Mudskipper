//! Under Settings > Display > Output resolution, where cmac plays: every size
//! it runs at, filtered by shape, and how the chosen one stands on this
//! screen (vodka v0.9.0's sizes grouped by aspect ratio, skuza-oss/vodka,
//! GPL-3.0-or-later; the picture of the bars is Mudskipper's own; 2026-12-22).

use std::cell::Cell;

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_WORDBREAK};

use super::super::super::choices::{Choices, OUTPUTS, native_wide, screen};
use super::super::super::outputs::{self, Bars, SHAPES};
use super::super::kit::{self, Button, DIM, FAINT, Hit, INK, LINE, ROSE, Rect, SUBTEXT, Ui, with_alpha};
use super::super::profiles::{Action, own};
use super::{Own, What};

/// The width kept for the picture of the screen, and its largest size.
const SIDE: i32 = 208;
const SCREEN: (i32, i32) = (176, 96);
const SHAPE_H: i32 = 30;
const SIZE_H: i32 = 28;

thread_local! {
    /// The shape shown: 0 every one, else a place in [`SHAPES`] and one;
    /// `None` until one is picked (the chosen size's, else the screen's).
    static SHAPE: Cell<Option<u8>> = const { Cell::new(None) };
}

/// A press on a shape.
pub(super) fn show(shape: u8) {
    SHAPE.set(Some(shape));
}

/// The size a run makes with the choices `c`: the one chosen, the screen's
/// own where ultrawide sizes it to that, else the game's 4K.
fn picture(c: &Choices, screen: Option<(u32, u32)>) -> (u32, u32) {
    outputs::size(c.output_in_effect())
        .or_else(|| screen.filter(|&(w, h)| c.ultrawide_asked() && native_wide(w, h)))
        .unwrap_or((3840, 2160))
}

/// What the row shows under itself: laid out once, for its height and its
/// picture alike.
pub(super) struct Panel {
    shape: usize,
    sizes: Vec<(usize, Rect)>,
    screen: Option<(u32, u32)>,
    picture: (u32, u32),
    words: String,
    words_h: i32,
    pub(super) h: i32,
}

impl Panel {
    pub(super) fn of(ui: &Ui, c: &Choices, w: i32) -> Panel {
        let screen = screen().map(|(w, h, _)| (w, h));
        let picture = picture(c, screen);
        let shape = SHAPE.get().map_or_else(
            || outputs::size(c.output).or(screen).and_then(|(w, h)| outputs::shape_of(w, h)).map_or(0, |n| n + 1),
            |n| usize::from(n).min(SHAPES.len()),
        );
        let room = w - SIDE - 16;
        let (mut x, mut y) = (0, SHAPE_H + 10);
        let mut sizes = Vec::new();
        for at in outputs::of_shape(shape.checked_sub(1)) {
            let bw = ui.button_w(&Button::secondary(OUTPUTS[at].1)).max(104);
            if x > 0 && x + bw > room {
                (x, y) = (0, y + SIZE_H + 6);
            }
            sizes.push((at, [x, y, bw, SIZE_H]));
            x += bw + 6;
        }
        let mut words = String::new();
        let mut say = |text: &str| {
            if !words.is_empty() {
                words.push('\n');
            }
            words.push_str(text);
        };
        if let Some(screen) = screen {
            let name = format!("{} \u{d7} {}", screen.0, screen.1);
            say(&match outputs::bars(picture, screen) {
                Bars::None => tf("launcher.output.fills", &[&name]),
                Bars::Sides => tf("launcher.output.sides", &[&name]),
                Bars::AboveAndBelow => tf("launcher.output.above", &[&name]),
            });
            if picture.0 > screen.0 || picture.1 > screen.1 {
                say(t("launcher.output.larger"));
            }
        }
        if c.output >= outputs::EVERY_ENGINE {
            say(t("launcher.output.fitted"));
        }
        let words_h = if words.is_empty() { 0 } else { ui.c.text_height(&words, SIDE - 8, 12, 400) };
        let left = y + SIZE_H;
        let h = left.max(SCREEN.1 + 8 + words_h) + 18;
        Panel { shape, sizes, screen, picture, words, words_h, h }
    }

    pub(super) fn draw(&self, ui: &mut Ui, c: &Choices, [x, y, w]: [i32; 3], on: bool) {
        if !ui.visible(y, self.h) {
            return;
        }
        let names: Vec<&str> = std::iter::once(t("launcher.output.all")).chain(SHAPES.iter().map(|s| s.0)).collect();
        let sw = ui.segmented_w(&names).min(w - SIDE - 16);
        ui.segmented([x, y, sw, SHAPE_H], &names, self.shape, on, |n| Hit::Own(own(Action::Shape(n as u8))));
        for &(at, [bx, by, bw, bh]) in &self.sizes {
            let button = Button::secondary(OUTPUTS[at].1).active(c.output == at).enabled(on);
            ui.button([x + bx, y + by, bw, bh], &button, Own::Pick(What::Output, at as u8));
        }

        // The screen, black, with the picture on it as the run shows it.
        let of = self.screen.unwrap_or(self.picture);
        let k = (f64::from(SCREEN.0) / f64::from(of.0)).min(f64::from(SCREEN.1) / f64::from(of.1));
        let (gw, gh) = ((f64::from(of.0) * k).round() as i32, (f64::from(of.1) * k).round() as i32);
        let left = x + w - SIDE;
        let glass = [left + (SIDE - gw) / 2, y + (SCREEN.1 - gh) / 2, gw, gh];
        let [px, py, pw, ph] = outputs::on_screen(self.picture, of);
        let inside = [glass[0] + gw * px / 10_000, glass[1] + gh * py / 10_000, gw * pw / 10_000, gh * ph / 10_000];
        ui.c.fill_rect_argb(glass, 0xff00_0000);
        ui.c.fill_rect_argb(inside, with_alpha(ROSE, 0.34));
        ui.c.stroke_round_argb([glass[0] - 2, glass[1] - 2, gw + 4, gh + 4], 4, 1.5, with_alpha(0xffffff, 0.34));
        let name = format!("{} \u{d7} {}", self.picture.0, self.picture.1);
        ui.c.text(&name, inside, 12, 600, INK, LINE | DT_CENTER);
        if !self.words.is_empty() {
            let ink = if on { SUBTEXT } else { FAINT };
            ui.c.text(&self.words, [left + 4, y + SCREEN.1 + 8, SIDE - 8, self.words_h], 12, 400, kit::mix(0xff00_0000 | DIM, 0xff00_0000 | ink, 0.6) & 0x00ff_ffff, DT_WORDBREAK | DT_CENTER);
        }
    }
}
