//! The fish's glow (2026-12-12, the user: "can we make the fish glow? and in
//! future can we make it glow with a background launch so we launch game and
//! it glows in line with music then glows normally for all builds?").
//!
//! A halo in the fish's own shape: the logo's outline blurred and tinted dusk
//! rose above to orange below, made once at the size it is drawn at (and again
//! when that changes), drawn behind the logo through GDI's `AlphaBlend`. (Each
//! frame's halo is made from it at the size, place and brightness it is
//! drawn, smoothly, since 2026-12-12 afternoon, the user: "the glow around the
//! logo is blocky fix": [`resample`], about a millisecond a frame. It was
//! stretched by `AlphaBlend` before, which smooths nothing.) How bright it is
//! ([`brightness`]): a slow breath while the launcher
//! is in front ([`breath`]), still at [`STILL`] otherwise; after PLAY, the
//! game's music on either engine (`super::super::music`), then the breath
//! again. Windows' "show animations" off keeps it still.

use std::cell::RefCell;
use std::ptr::null_mut;

use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    GdipCreateBitmapFromScan0, GdipDeleteGraphics, GdipDisposeImage, GdipDrawImageRectI, GdipGetDC, GdipGetImageGraphicsContext, GdipReleaseDC, GdipSetInterpolationMode, GdipSetPixelOffsetMode, GpImage,
    InterpolationModeHighQualityBicubic, Ok as GP_OK, PixelOffsetModeHighQuality,
};

use super::canvas::{Canvas, PARGB};
use super::kit::{ORANGE, ROSE_BRIGHT};
use super::px;

/// How far the halo reaches past the logo on each side, as a share of the
/// logo's side.
pub(super) const SPREAD: f32 = 0.22;
/// A breath's length, there and back, ms. (4.2 s since 2026-12-12 midday, a
/// calm breath's pace; was 4.6 s.)
const BREATH_MS: u64 = 4_200;
/// The breath's dimmest and brightest, and the glow when it stands still.
/// (Brighter since 2026-12-12, the to-do list: "more glow and audio
/// responsive logo too and glow"; were 0.50, 0.85 and 0.70. Deeper at midday,
/// the user: "make the fish glow way more like breathe way more with the music
/// and breathe in general too like so its noticeable": from nearly dark to
/// full, so the breath is seen at a glance; the dimmest was 0.60.)
const REST_LOW: f32 = 0.15;
const REST_HIGH: f32 = 1.0;
pub(super) const STILL: f32 = 0.80;
/// The glow with the music silent and at its loudest. (The silent glow
/// lower, the loud one as before, so the music moves it more: 2026-12-12,
/// "audio responsive"; was 0.30, then 0.25 until midday.)
const MUSIC_LOW: f32 = 0.08;
const MUSIC_HIGH: f32 = 1.0;
/// The music's level is raised to this power before it lights the glow
/// (2026-12-12 midday, "breathe way more with the music"): the steady middle
/// of a song sits lower and a beat stands out above it.
const MUSIC_CURVE: f32 = 1.6;
/// How much the halo and the fish grow from the glow's darkest to its
/// brightest. Nothing since 2026-12-12 evening, the user: "make the fish stop
/// moving left and right just pulse and breathe the glow": as they grew and
/// shrank about their middle, the fish's head and tail (and its halo's, in
/// the same shape) slid out and back with every breath, which reads as the
/// fish swaying from side to side. Both now stand still at their own size and
/// only the glow's brightness breathes (and follows the music). (Were 0.20
/// for the halo and 0.04 for the fish, from 2026-12-12 midday, the to-do
/// list's "audio responsive logo too and glow".)
const HALO_GROWS: f32 = 0.0;
// (The fish's own `LOGO_GROWS` and `logo_scale` went later that evening, the
// user: "anchor it, and just make the glow breathe keep the fish static": the
// fish is drawn as a still picture, `page_home::hero`, and has no size to grow.)

/// The halo's size for a glow `brightness`, as a share of its own: always
/// its own size since 2026-12-12 evening ([`HALO_GROWS`]; 0.90 to 1.10 from
/// midday).
pub(super) fn halo_scale(brightness: f32) -> f32 {
    1.0 + HALO_GROWS * (brightness.clamp(0.0, 1.0) - 0.5)
}

/// The blur's reach as a share of the halo's side, and how much the blurred
/// edge is strengthened (so the light hugs the fish before it fades).
/// (Stronger since 2026-12-12, "more glow"; was 230. The reach, `SPREAD`, is
/// unchanged, so nothing around the fish moves.)
const BLUR_SHARE: f32 = 0.045;
const GAIN: u32 = 300;

/// The breath at `now` (ms): from [`REST_LOW`] to [`REST_HIGH`] and back.
pub(super) fn breath(now: u64) -> f32 {
    let phase = (now % BREATH_MS) as f32 / BREATH_MS as f32;
    REST_LOW + (REST_HIGH - REST_LOW) * (0.5 - 0.5 * (phase * std::f32::consts::TAU).cos())
}

/// The glow for `rest` (the breath or [`STILL`]) and what the music gives:
/// its shaped `level` and how much it is followed (`weight`, 0 to 1).
pub(super) fn brightness(rest: f32, music: Option<(f32, f32)>) -> f32 {
    match music {
        None => rest,
        Some((level, weight)) => {
            // (Through [`MUSIC_CURVE`] since 2026-12-12 midday.)
            let to = MUSIC_LOW + (MUSIC_HIGH - MUSIC_LOW) * level.clamp(0.0, 1.0).powf(MUSIC_CURVE);
            rest + (to - rest) * weight.clamp(0.0, 1.0)
        }
    }
}

/// `alpha` (a `w` x `h` picture's coverage) blurred by about `radius`
/// pixels (three box blurs each way, near a Gaussian) and strengthened by
/// [`GAIN`] (in 128ths).
fn halo_alpha(alpha: &[u8], w: usize, h: usize, radius: usize) -> Vec<u8> {
    let mut a: Vec<u32> = alpha.iter().map(|&v| u32::from(v)).collect();
    let mut b = vec![0u32; a.len()];
    for _ in 0..3 {
        box_pass(&a, &mut b, w, h, radius, true);
        box_pass(&b, &mut a, w, h, radius, false);
    }
    a.iter().map(|&v| (v * GAIN / 128).min(255) as u8).collect()
}

/// One box blur of `from` into `to`, along rows (`rows`) or columns, `radius`
/// each side, the edges taken as clear.
fn box_pass(from: &[u32], to: &mut [u32], w: usize, h: usize, radius: usize, rows: bool) {
    let (lines, len) = if rows { (h, w) } else { (w, h) };
    let at = |line: usize, i: usize| if rows { line * w + i } else { i * w + line };
    let span = (2 * radius + 1) as u32;
    for line in 0..lines {
        let mut sum: u32 = (0..=radius.min(len.saturating_sub(1))).map(|i| from[at(line, i)]).sum();
        for i in 0..len {
            to[at(line, i)] = sum / span;
            if i + radius + 1 < len {
                sum += from[at(line, i + radius + 1)];
            }
            if i >= radius {
                sum -= from[at(line, i - radius)];
            }
        }
    }
}

/// The halo's pixels from its `alpha`, `h` rows: premultiplied blue, green,
/// red and alpha, rose at the top to orange at the bottom.
fn tint(alpha: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mix = |a: u32, b: u32, t: f32| (a as f32 + (b as f32 - a as f32) * t).round() as u32;
    let mut out = vec![0u8; w * h * 4];
    // (In the skin's accent, 2026-12-18.)
    let (top, bottom) = (super::skin::rgb(ROSE_BRIGHT), super::skin::rgb(ORANGE));
    for y in 0..h {
        let t = if h > 1 { y as f32 / (h - 1) as f32 } else { 0.0 };
        let (r, g, b) = (mix(top >> 16, bottom >> 16, t), mix(top >> 8 & 0xff, bottom >> 8 & 0xff, t), mix(top & 0xff, bottom & 0xff, t));
        for x in 0..w {
            let a = u32::from(alpha[y * w + x]);
            let px = &mut out[(y * w + x) * 4..][..4];
            px.copy_from_slice(&[(b * a / 255) as u8, (g * a / 255) as u8, (r * a / 255) as u8, a as u8]);
        }
    }
    out
}

/// The halo made at one size (2026-12-12 afternoon, the user: "the glow
/// around the logo is blocky fix"): its pixels at its own size, and a
/// picture of ours as large as it grows, which each frame's halo is made in
/// at the size and place it is drawn ([`resample`]) and drawn from as it is,
/// pixel for pixel. (Until then the halo was one picture stretched by
/// `AlphaBlend` as it grew, and `AlphaBlend` stretches without smoothing,
/// whatever the stretch mode: each of its pixels came out as a block.)
struct Halo {
    /// The logo, the halo's size in pixels and the logo's inset in it, and
    /// the skin it is coloured for (2026-12-18).
    key: (usize, i32, i32, i32, usize),
    /// The halo at its own size: premultiplied blue, green, red and alpha.
    pixels: Vec<u8>,
    frame: Frame,
}

/// A 32-bit picture of ours with a device context over it, for
/// `AlphaBlend`, and where its pixels are (2026-12-12 afternoon).
struct Frame {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: our own objects, the bitmap selected out before it goes.
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

/// A frame `w` x `h` pixels, clear; `None` where Windows cannot make it.
fn frame(w: i32, h: i32) -> Option<Frame> {
    let header = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..Default::default() };
    let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
    let mut bits: *mut std::ffi::c_void = null_mut();
    // SAFETY: a memory DC and a DIB section of ours (let go in `Drop`, or
    // here where one could not be made).
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bitmap);
        Some(Frame { dc, bitmap, old, bits: bits.cast(), w, h })
    }
}

/// A 4 x 4 ordered dither, in sixteenths: the halo's faint outer light comes
/// out as a smooth fade instead of rings of one shade each (2026-12-12
/// afternoon, "blocky").
const DITHER: [[u64; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// The halo `src` (`sw` x `sh` pixels, premultiplied) made `scale` times its
/// size with its top-left `ox`, `oy` pixels into `out` (`stride` pixels a
/// row), into `out`'s first `bw` x `bh` pixels, smoothly (each pixel from
/// the four it falls between) and at `alpha` (in 256ths), so the halo grows
/// and moves by fractions of a pixel (2026-12-12 afternoon, the user: "the
/// glow around the logo is blocky fix").
#[allow(clippy::too_many_arguments)]
fn resample(src: &[u8], sw: usize, sh: usize, out: &mut [u8], stride: usize, bw: usize, bh: usize, ox: f32, oy: f32, scale: f32, alpha: u32) {
    // Where each column and row of `out` falls in `src`: the pixel before it
    // and how far past it, in 256ths.
    let along = |i: usize, o: f32| {
        let at = (i as f32 + 0.5 - o) / scale - 0.5;
        let from = at.floor();
        let part = ((at - from) * 256.0).round() as u64;
        if part >= 256 { (from as isize + 1, 0) } else { (from as isize, part) }
    };
    let columns: Vec<(isize, u64)> = (0..bw).map(|i| along(i, ox)).collect();
    let alpha = u64::from(alpha.min(256));
    let get = |x: isize, y: isize, ch: usize| -> u64 {
        if x < 0 || y < 0 || x as usize >= sw || y as usize >= sh {
            return 0;
        }
        u64::from(src[(y as usize * sw + x as usize) * 4 + ch])
    };
    for j in 0..bh {
        let (y0, fy) = along(j, oy);
        let row = &mut out[j * stride * 4..][..bw * 4];
        for (i, &(x0, fx)) in columns.iter().enumerate() {
            let dither = ((DITHER[j % 4][i % 4] * 2 + 1) << 24) / 32;
            for ch in 0..4 {
                let top = get(x0, y0, ch) * (256 - fx) + get(x0 + 1, y0, ch) * fx;
                let bottom = get(x0, y0 + 1, ch) * (256 - fx) + get(x0 + 1, y0 + 1, ch) * fx;
                let sum = top * (256 - fy) + bottom * fy;
                row[i * 4 + ch] = ((sum * alpha + dither) >> 24).min(255) as u8;
            }
        }
    }
}

thread_local! {
    /// The halo as last made, on the thread that paints (each test's own).
    static HALO: RefCell<Option<Halo>> = const { RefCell::new(None) };
}

/// The halo of `logo` (a GDI+ picture) `w` x `h` pixels, the logo `inset`
/// pixels in from each side; `None` where Windows cannot make it.
fn make(logo: usize, w: i32, h: i32, inset: i32) -> Option<Halo> {
    let (wu, hu) = (w as usize, h as usize);
    let mut pixels = vec![0u8; wu * hu * 4];
    // SAFETY: a GDI+ picture over our own buffer (`w * 4` a row, as long as
    // the picture lives) and a graphics over it, both let go here; `logo` is
    // a live GDI+ picture.
    unsafe {
        let mut bitmap = null_mut();
        if GdipCreateBitmapFromScan0(w, h, w * 4, PARGB, pixels.as_mut_ptr(), &mut bitmap) != GP_OK || bitmap.is_null() {
            return None;
        }
        let mut graphics = null_mut();
        if GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut graphics) == GP_OK && !graphics.is_null() {
            GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
            GdipSetPixelOffsetMode(graphics, PixelOffsetModeHighQuality);
            GdipDrawImageRectI(graphics, logo as *mut GpImage, inset, inset, w - 2 * inset, h - 2 * inset);
            GdipDeleteGraphics(graphics);
        }
        GdipDisposeImage(bitmap as *mut GpImage);
    }
    let alpha: Vec<u8> = pixels.chunks_exact(4).map(|p| p[3]).collect();
    let radius = ((w.min(h) as f32 * BLUR_SHARE).round() as usize).max(1);
    let halo = tint(&halo_alpha(&alpha, wu, hu, radius), wu, hu);
    // (The frame as large as the halo grows, with a pixel to spare each side
    // for a place between pixels, 2026-12-12 afternoon.)
    let most = halo_scale(1.0);
    let frame = frame((w as f32 * most).ceil() as i32 + 2, (h as f32 * most).ceil() as i32 + 2)?;
    Some(Halo { key: (logo, w, h, inset, super::skin::current()), pixels: halo, frame })
}

/// The halo of `logo` around its place `at` (layout units: the logo's own
/// square, at its own size), at `brightness` (0 to 1), and grown about its
/// middle by [`halo_scale`] (2026-12-12 midday). The halo is made once at
/// its own size; each frame it is made again from those pixels at the size
/// and place it is drawn, smoothly and at fractions of a pixel, and drawn
/// pixel for pixel (2026-12-12 afternoon, the user: "the glow around the
/// logo is blocky fix"; it was stretched by `AlphaBlend`, without smoothing).
pub(super) fn draw(c: &Canvas, logo: usize, at: [i32; 4], brightness: f32) {
    let alpha = (brightness.clamp(0.0, 1.0) * 256.0).round() as u32;
    if logo == 0 || alpha == 0 {
        return;
    }
    let grow = (at[2] as f32 * SPREAD).round() as i32;
    let [x, y, w, h] = [at[0] - grow, at[1] - grow, at[2] + 2 * grow, at[3] + 2 * grow].map(px);
    let inset = px(grow);
    if w <= 2 * inset || h <= 2 * inset {
        return;
    }
    // Where it is drawn, grown about its middle, at fractions of a pixel,
    // and the whole pixels that hold it.
    let scale = halo_scale(brightness);
    let (dw, dh) = (w as f32 * scale, h as f32 * scale);
    let (left, top) = (x as f32 + (w as f32 - dw) / 2.0, y as f32 + (h as f32 - dh) / 2.0);
    let (bx, by) = (left.floor() as i32, top.floor() as i32);
    let (bw, bh) = ((left + dw).ceil() as i32 - bx, (top + dh).ceil() as i32 - by);
    HALO.with_borrow_mut(|halo| {
        if halo.as_ref().is_none_or(|made| made.key != (logo, w, h, inset, super::skin::current())) {
            *halo = None;
            *halo = make(logo, w, h, inset);
        }
        let Some(made) = halo.as_mut() else { return };
        let (bw, bh) = (bw.min(made.frame.w), bh.min(made.frame.h));
        if bw <= 0 || bh <= 0 {
            return;
        }
        // SAFETY: GDI is done with the frame (the last frame's `AlphaBlend`)
        // before its pixels are written: `GdiFlush`, as Windows asks of a
        // DIB section's memory; the pixels are the frame's own, `w * h * 4`
        // bytes, written by this thread alone.
        let out = unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(made.frame.bits, (made.frame.w * made.frame.h * 4) as usize)
        };
        resample(&made.pixels, w as usize, h as usize, out, made.frame.w as usize, bw as usize, bh as usize, left - bx as f32, top - by as f32, scale, alpha);
        // (Its brightness is in its pixels: drawn as it is.)
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        // SAFETY: the canvas's own DC, taken from GDI+ (which flushes what it
        // drew first) and given back; our frame's DC, drawn from pixel for
        // pixel.
        unsafe {
            let mut dc = null_mut();
            if GdipGetDC(c.graphics, &mut dc) != GP_OK || dc.is_null() {
                return;
            }
            AlphaBlend(dc, bx, by, bw, bh, made.frame.dc, 0, 0, bw, bh, blend);
            GdipReleaseDC(c.graphics, dc);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_breath_goes_between_its_dimmest_and_brightest() {
        assert!((breath(0) - REST_LOW).abs() < 1e-6);
        assert!((breath(BREATH_MS / 2) - REST_HIGH).abs() < 1e-6);
        assert!((breath(BREATH_MS) - REST_LOW).abs() < 1e-6);
        for t in (0..BREATH_MS).step_by(100) {
            assert!((REST_LOW..=REST_HIGH).contains(&breath(t)));
        }
    }

    #[test]
    fn the_music_takes_over_by_its_weight() {
        assert_eq!(brightness(0.7, None), 0.7);
        assert_eq!(brightness(0.7, Some((1.0, 0.0))), 0.7, "no weight: the breath");
        assert!((brightness(0.7, Some((1.0, 1.0))) - MUSIC_HIGH).abs() < 1e-6, "a beat at full weight");
        assert!((brightness(0.7, Some((0.0, 1.0))) - MUSIC_LOW).abs() < 1e-6, "silence at full weight");
        let half = brightness(0.7, Some((1.0, 0.5)));
        assert!(half > 0.7 && half < MUSIC_HIGH);
    }

    #[test]
    fn the_glow_breathes_and_follows_music_wherever_seen() {
        use super::super::{FRONT, HIDDEN, SEEN, glow_may_move};
        // (Breathing wherever seen since 2026-12-12; in front only while a game runs.)
        assert!(glow_may_move(FRONT, false, false) && glow_may_move(SEEN, false, false) && !glow_may_move(HIDDEN, false, false));
        assert!(glow_may_move(FRONT, false, true) && !glow_may_move(SEEN, false, true) && !glow_may_move(HIDDEN, false, true));
        assert!(glow_may_move(FRONT, true, true) && glow_may_move(SEEN, true, true) && !glow_may_move(HIDDEN, true, true));
    }

    #[test]
    fn the_breath_is_deep_and_the_beat_shows() {
        // (2026-12-12, the user: "make the fish glow way more like breathe way
        // more with the music": at least half the light comes and goes.)
        let (low, high) = (breath(0), breath(BREATH_MS / 2));
        assert!(high - low >= 0.75, "{low} {high}");
        // A beat at three quarters is far brighter than the music at a quarter.
        let (soft, loud) = (brightness(0.6, Some((0.25, 1.0))), brightness(0.6, Some((0.75, 1.0))));
        assert!(loud - soft > 0.4, "{soft} {loud}");
        // (The fish and its halo swelled with the glow from 2026-12-12 midday
        // until the evening; asserted the other way since: see below.)
    }

    /// The fish's halo stands still at its own size through the whole breath
    /// and any beat (2026-12-12 evening, the user: "make the fish stop moving
    /// left and right just pulse and breathe the glow"): only the glow's
    /// brightness changes. (The fish itself is a still picture since later
    /// that evening, "anchor it": it has no scale left to test.)
    #[test]
    fn the_fish_stands_still_and_only_the_glow_breathes() {
        for t in (0..BREATH_MS).step_by(50) {
            assert_eq!(halo_scale(breath(t)), 1.0, "the halo at {t} ms");
        }
        for level in [0.0, 0.25, 0.5, 0.75, 1.0] {
            assert_eq!(halo_scale(brightness(0.6, Some((level, 1.0)))), 1.0, "a beat at {level}");
        }
        // The glow itself still comes and goes deeply.
        assert!(breath(BREATH_MS / 2) - breath(0) >= 0.75);
    }

    #[test]
    fn the_halo_spreads_past_the_shape_and_fades() {
        // A 9-pixel square in the middle of 41 x 41.
        let (w, h) = (41, 41);
        let mut alpha = vec![0u8; w * h];
        for y in 16..25 {
            for x in 16..25 {
                alpha[y * w + x] = 255;
            }
        }
        let halo = halo_alpha(&alpha, w, h, 3);
        let at = |x: usize, y: usize| halo[y * w + x];
        assert_eq!(at(20, 20), 255, "full in the middle");
        assert!(at(27, 20) > 0, "past the edge: {}", at(27, 20));
        assert!(at(27, 20) < at(25, 20), "fading out");
        assert_eq!(at(0, 0), 0, "nothing far away");
        assert_eq!(halo_alpha(&vec![0; w * h], w, h, 3), vec![0; w * h], "no shape, no halo");
    }

    /// The halo is made again at each size smoothly, not in blocks
    /// (2026-12-12 afternoon, the user: "the glow around the logo is blocky
    /// fix"): at its own size and place it comes out as it is; grown by a
    /// fraction of a pixel, a hard edge comes out with shades between, where
    /// a stretch without smoothing gives only the two; its brightness is in
    /// its pixels, and it stays premultiplied.
    #[test]
    fn the_halo_is_made_again_smoothly_at_each_size() {
        let (w, h) = (24usize, 24usize);
        let mut alpha = vec![0u8; w * h];
        for y in 6..18 {
            for x in 6..18 {
                alpha[y * w + x] = 255;
            }
        }
        let src = tint(&alpha, w, h);
        let (fw, fh) = (w + 4, h + 4);
        let mut out = vec![0u8; fw * fh * 4];
        resample(&src, w, h, &mut out, fw, w, h, 0.0, 0.0, 1.0, 256);
        for y in 0..h {
            assert_eq!(&out[y * fw * 4..][..w * 4], &src[y * w * 4..][..w * 4], "row {y}: as it is");
        }
        // Grown a little and moved a fraction of a pixel.
        let mut out = vec![0u8; fw * fh * 4];
        resample(&src, w, h, &mut out, fw, fw, fh, 0.6, 0.6, 1.07, 256);
        let alphas: Vec<u8> = out.chunks_exact(4).map(|p| p[3]).collect();
        assert!(alphas.iter().any(|&a| a > 20 && a < 235), "shades between at the edge");
        assert!(out.chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]), "premultiplied");
        // Half bright: about half of each pixel.
        let mut half = vec![0u8; fw * fh * 4];
        resample(&src, w, h, &mut half, fw, w, h, 0.0, 0.0, 1.0, 128);
        let middle = (12 * fw + 12) * 4 + 3;
        assert!((127..=128).contains(&half[middle]), "{}", half[middle]);
        // Nothing at no brightness.
        let mut none = vec![7u8; fw * fh * 4];
        resample(&src, w, h, &mut none, fw, w, h, 0.0, 0.0, 1.0, 0);
        assert!(none[..w * 4].iter().all(|&v| v == 0));
    }

    #[test]
    fn the_tint_is_rose_above_orange_below_and_premultiplied() {
        let (w, h) = (2, 3);
        let px = tint(&[255, 128, 255, 255, 255, 0], w, h);
        // Top-left: rose, opaque (blue, green, red, alpha).
        assert_eq!(&px[0..4], &[(ROSE_BRIGHT & 0xff) as u8, (ROSE_BRIGHT >> 8 & 0xff) as u8, (ROSE_BRIGHT >> 16) as u8, 255]);
        // Half covered: half the colour.
        assert_eq!(px[7], 128);
        assert!(px[6] <= (ROSE_BRIGHT >> 16) as u8 / 2 + 1);
        // Bottom-left: orange.
        assert_eq!(&px[16..20], &[(ORANGE & 0xff) as u8, (ORANGE >> 8 & 0xff) as u8, (ORANGE >> 16) as u8, 255]);
        // Clear stays clear.
        assert_eq!(&px[20..24], &[0, 0, 0, 0]);
    }
}
