//! The mudskipper in the theme's colours. The logo is painted as a sunset: violet-blue at the
//! back over hot pink to orange at the belly. On another theme each of its pixels keeps its place
//! on that way, its own light and dark, and takes the colour the theme has there
//! ([`crate::skins::fish`]: the back, the middle, the belly). The outline and the pupils
//! are too dark to have a colour and stay as they are; the rim round the outline takes the
//! middle's colour at least, so that it glows in the accent.
//!
//! Worked out on the copy scaled to the size it is drawn at, once a look: the launcher's window
//! (its `canvas::Scaled`) and the engine's loading picture (`overlay::logo`) both draw it.

use crate::skins::parts;

/// The sunset's own way by its hue: from this one, this far (degrees).
const FROM: f32 = 235.0;
const WAY: f32 = 165.0;
/// How light and how colourful the logo is along it (OKLab), at even steps.
const LIGHT: [f32; 7] = [0.44, 0.45, 0.535, 0.59, 0.66, 0.70, 0.79];
const COLOUR: [f32; 7] = [0.225, 0.23, 0.24, 0.24, 0.225, 0.18, 0.15];
/// Where along it the theme's middle colour stands, and from where on it is the belly's.
const MIDDLE: f32 = 0.52;
const BELLY: f32 = 0.92;
/// The rim is this deep, and gone here (shares of the picture's side): the outline lies between.
const RIM: f32 = 0.0075;
const RIM_END: f32 = 0.0125;
/// A pixel is left as it is up to this brightness (its largest part) and wholly painted from
/// this one.
const DARK: f32 = 0.24;
const SEEN: f32 = 0.42;
/// The lightest the middle and the belly may be, and what is grey (OKLab).
const MIDDLE_LIGHTEST: f32 = 0.87;
const BELLY_LIGHTEST: f32 = 0.97;
const GREY: f32 = 0.02;
/// Steps of the theme's way worked out beforehand, and of the curves from and to linear light.
const STEPS: usize = 1024;
const SCREEN: usize = 513;

/// `rgb` (0 to 1, linear light) in OKLab, with `root` for the cube root.
fn lab([r, g, b]: [f32; 3], root: impl Fn(f32) -> f32) -> [f32; 3] {
    let l = root(0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b);
    let m = root(0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b);
    let s = root(0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b);
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// Back from OKLab, what no screen can show cut off.
fn rgb([l, a, b]: [f32; 3]) -> [f32; 3] {
    let cube = |v: f32| v * v * v;
    let x = cube(l + 0.396_337_78 * a + 0.215_803_76 * b);
    let y = cube(l - 0.105_561_346 * a - 0.063_854_17 * b);
    let z = cube(l - 0.089_484_18 * a - 1.291_485_5 * b);
    [
        4.076_741_7 * x - 3.307_711_6 * y + 0.230_969_94 * z,
        -1.268_438 * x + 2.609_757_4 * y - 0.341_319_4 * z,
        -0.004_196_086_3 * x - 0.703_418_6 * y + 1.707_614_7 * z,
    ]
    .map(|v| v.clamp(0.0, 1.0))
}

fn to_linear(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// 0 up to `from`, 1 from `to` on, smoothly between.
fn rise(v: f32, from: f32, to: f32) -> f32 {
    let v = ((v - from) / (to - from)).clamp(0.0, 1.0);
    v * v * (3.0 - 2.0 * v)
}

/// `table` at `at` (0 to 1).
fn along<const N: usize>(table: &[f32; N], at: f32) -> f32 {
    let at = at * (N - 1) as f32;
    let n = (at as usize).min(N - 2);
    table[n] + (table[n + 1] - table[n]) * (at - n as f32)
}

/// How far on the sunset's way a colour (0 to 1 each part) lies, by its hue: 0 the back's
/// violet-blue, 1 the belly's orange.
fn place([r, g, b]: [f32; 3]) -> f32 {
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let c = most - least;
    if c <= 0.0 {
        return MIDDLE;
    }
    let hue = 60.0
        * if most == r {
            (g - b) / c
        } else if most == g {
            (b - r) / c + 2.0
        } else {
            (r - g) / c + 4.0
        };
    // (What the sunset has not, yellow to blue, goes to the end that is nearer.)
    let past = if hue < FROM { hue - FROM + 360.0 } else { hue - FROM };
    if past > (360.0 + WAY) / 2.0 { 0.0 } else { (past / WAY).min(1.0) }
}

/// The theme's way, [`STEPS`] colours from the back to the belly: how light, how colourful and
/// the hue's two parts. Between two colours the hue goes round the shorter way and the colour
/// stays as strong as they are, so that nothing turns grey between two far apart.
fn way(ramp: [u32; 3]) -> Vec<[f32; 4]> {
    let mut ends = ramp.map(|c| {
        let [l, a, b] = lab(parts(c).map(|v| to_linear(f32::from(v) / 255.0)), f32::cbrt);
        [l, a.hypot(b), b.atan2(a)]
    });
    // (An accent of the player's own can be nearly white: the drawing still has to be seen in it.)
    ends[1][0] = ends[1][0].min(MIDDLE_LIGHTEST);
    ends[2][0] = ends[2][0].min(BELLY_LIGHTEST);
    // A grey has no hue of its own: its neighbour's.
    let near = if ends[0][1] > ends[2][1] { 0 } else { 2 };
    for (grey, from) in [(1, near), (0, 1), (2, 1)] {
        if ends[grey][1] < GREY {
            ends[grey][2] = ends[from][2];
        }
    }
    (0..STEPS)
        .map(|n| {
            let at = n as f32 / (STEPS - 1) as f32;
            let (a, b, much) = if at < MIDDLE { (ends[0], ends[1], at / MIDDLE) } else { (ends[1], ends[2], ((at - MIDDLE) / (BELLY - MIDDLE)).min(1.0)) };
            let turn = (b[2] - a[2] + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            let hue = a[2] + turn * much;
            [a[0] + (b[0] - a[0]) * much, a[1] + (b[1] - a[1]) * much, hue.cos(), hue.sin()]
        })
        .collect()
}

/// How far each pixel is from the picture's clear part, in pixels (nearly: straight and slanted
/// steps), up to `most`.
fn depth(pixels: &[u8], w: usize, h: usize, most: f32) -> Vec<f32> {
    let mut far: Vec<f32> = pixels.chunks_exact(4).map(|p| if p[3] < 128 { 0.0 } else { most }).collect();
    const SLANT: f32 = std::f32::consts::SQRT_2;
    for y in 1..h.saturating_sub(1) {
        for x in 1..w - 1 {
            let i = y * w + x;
            if far[i] > 0.0 {
                far[i] = far[i].min(far[i - 1] + 1.0).min(far[i - w] + 1.0).min(far[i - w - 1] + SLANT).min(far[i - w + 1] + SLANT);
            }
        }
    }
    for y in (1..h.saturating_sub(1)).rev() {
        for x in (1..w - 1).rev() {
            let i = y * w + x;
            if far[i] > 0.0 {
                far[i] = far[i].min(far[i + 1] + 1.0).min(far[i + w] + 1.0).min(far[i + w + 1] + SLANT).min(far[i + w - 1] + SLANT);
            }
        }
    }
    far
}

/// The logo's `pixels` (`w` x `h`: premultiplied blue, green, red and alpha) painted in the
/// theme's `ramp`: the back's colour, the middle's and the belly's. The alpha stays.
pub fn wear(pixels: &mut [u8], w: usize, h: usize, ramp: [u32; 3]) {
    let way = way(ramp);
    let linear: [f32; 256] = std::array::from_fn(|v| to_linear(v as f32 / 255.0));
    // (Both by the square root of the light, where the dark end has its share of the steps:
    // worked out for each pixel they were most of the time this takes.)
    let light = |n: usize| (n as f32 / (SCREEN - 1) as f32).powi(2);
    let screen: [f32; SCREEN] = std::array::from_fn(|n| from_linear(light(n)));
    let root: [f32; SCREEN] = std::array::from_fn(|n| light(n).cbrt());
    let side = w as f32;
    let far = depth(pixels, w, h, side);
    for (p, far) in pixels.chunks_exact_mut(4).zip(far) {
        let alpha = u32::from(p[3]);
        if alpha == 0 {
            continue;
        }
        let own: [u8; 3] = [p[2], p[1], p[0]].map(|v| ((u32::from(v) * 255 + alpha / 2) / alpha).min(255) as u8);
        let much = rise(f32::from(own[0].max(own[1]).max(own[2])) / 255.0, DARK, SEEN);
        if much == 0.0 {
            continue;
        }
        let mut at = place(own.map(|v| f32::from(v) / 255.0));
        let [l, a, b] = lab(own.map(|v| linear[usize::from(v)]), |v| along(&root, v.sqrt()));
        // How light and colourful it is for its place, and so on the theme's way.
        let (light, colour) = (along(&LIGHT, at), (a * a + b * b).sqrt() / along(&COLOUR, at));
        at += (at.max(MIDDLE) - at) * (1.0 - rise(far / side, RIM, RIM_END));
        let [to_l, to_c, x, y] = way[(at * (STEPS - 1) as f32).round() as usize];
        let l = if l <= light { to_l * l / light } else { 1.0 - (1.0 - to_l) * (1.0 - l) / (1.0 - light) };
        let c = to_c * colour;
        let new = rgb([l, c * x, c * y]).map(|v| along(&screen, v.sqrt()));
        for (n, ch) in [2, 1, 0].into_iter().enumerate() {
            let was = f32::from(own[n]);
            let is = was + (new[n] * 255.0 - was) * much;
            p[ch] = (is * alpha as f32 / 255.0).round() as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::skins::{ALL, fish};

    use super::*;

    /// Between two of a theme's colours none is greyer than the greyer of them, and the back is
    /// the darkest of the three, so that the fish keeps its depth whatever the theme.
    #[test]
    fn a_themes_way_never_turns_grey_and_goes_from_dark_to_light() {
        for (n, skin) in ALL.iter().enumerate() {
            for own in [None, Some([0x20, 0xc0, 0x40]), Some([255; 3]), Some([0; 3]), Some([0x20, 0x40, 0xff])] {
                let Some(ramp) = fish(n, own) else { continue };
                let way = way(ramp);
                let least = ramp.map(|c| lab(parts(c).map(|v| to_linear(f32::from(v) / 255.0)), f32::cbrt)).map(|[_, a, b]| a.hypot(b)).into_iter().fold(1.0, f32::min);
                assert!(way.iter().all(|c| c[1] >= least - 1e-4), "{} {own:?}: grey between", skin.id);
                let middle = way[(MIDDLE * STEPS as f32) as usize][0];
                assert!(way[0][0] + 0.12 <= middle && way[0][0] + 0.2 <= way[STEPS - 1][0], "{} {own:?}: {} {middle} {}", skin.id, way[0][0], way[STEPS - 1][0]);
            }
        }
    }
}
