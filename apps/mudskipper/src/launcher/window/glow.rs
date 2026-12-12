//! The fish's glow (2026-12-12, the user: "can we make the fish glow? and in
//! future can we make it glow with a background launch so we launch game and
//! it glows in line with music then glows normally for all builds?").
//!
//! A halo in the fish's own shape: the logo's outline blurred and tinted dusk
//! rose above to orange below, made once at the size it is drawn at (and again
//! when that changes), drawn behind the logo through GDI's `AlphaBlend` with
//! one alpha for the whole picture, so a frame costs no work per pixel of
//! ours. How bright it is ([`brightness`]): a slow breath while the launcher
//! is in front ([`breath`]), still at [`STILL`] otherwise; after PLAY, the
//! game's music on either engine (`super::super::music`), then the breath
//! again. Windows' "show animations" off keeps it still.

use std::cell::RefCell;
use std::ptr::null_mut;

use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC, HGDIOBJ, SelectObject,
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
/// A breath's length, there and back, ms.
const BREATH_MS: u64 = 4_600;
/// The breath's dimmest and brightest, and the glow when it stands still.
const REST_LOW: f32 = 0.50;
const REST_HIGH: f32 = 0.85;
pub(super) const STILL: f32 = 0.70;
/// The glow with the music silent and at its loudest.
const MUSIC_LOW: f32 = 0.30;
const MUSIC_HIGH: f32 = 1.0;
/// The blur's reach as a share of the halo's side, and how much the blurred
/// edge is strengthened (so the light hugs the fish before it fades).
const BLUR_SHARE: f32 = 0.045;
const GAIN: u32 = 230;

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
            let to = MUSIC_LOW + (MUSIC_HIGH - MUSIC_LOW) * level.clamp(0.0, 1.0);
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
    for y in 0..h {
        let t = if h > 1 { y as f32 / (h - 1) as f32 } else { 0.0 };
        let (r, g, b) = (mix(ROSE_BRIGHT >> 16, ORANGE >> 16, t), mix(ROSE_BRIGHT >> 8 & 0xff, ORANGE >> 8 & 0xff, t), mix(ROSE_BRIGHT & 0xff, ORANGE & 0xff, t));
        for x in 0..w {
            let a = u32::from(alpha[y * w + x]);
            let px = &mut out[(y * w + x) * 4..][..4];
            px.copy_from_slice(&[(b * a / 255) as u8, (g * a / 255) as u8, (r * a / 255) as u8, a as u8]);
        }
    }
    out
}

/// The halo made at one size: a 32-bit picture of ours with a device context
/// over it, for `AlphaBlend`.
struct Halo {
    /// The logo, the halo's size in pixels and the logo's inset in it.
    key: (usize, i32, i32, i32),
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
}

impl Drop for Halo {
    fn drop(&mut self) {
        // SAFETY: our own objects, the bitmap selected out before it goes.
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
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
    let header = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..Default::default() };
    let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
    let mut bits: *mut std::ffi::c_void = null_mut();
    // SAFETY: a memory DC and a DIB section of ours (let go in `Drop`, or
    // here where one could not be made), filled with `halo`'s bytes, which
    // are exactly its size.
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
        std::ptr::copy_nonoverlapping(halo.as_ptr(), bits.cast::<u8>(), halo.len());
        let old = SelectObject(dc, bitmap);
        Some(Halo { key: (logo, w, h, inset), dc, bitmap, old })
    }
}

/// The halo of `logo` around its place `at` (layout units: the logo's own
/// square), at `brightness` (0 to 1).
pub(super) fn draw(c: &Canvas, logo: usize, at: [i32; 4], brightness: f32) {
    let alpha = (brightness.clamp(0.0, 1.0) * 255.0).round() as u8;
    if logo == 0 || alpha == 0 {
        return;
    }
    let grow = (at[2] as f32 * SPREAD).round() as i32;
    let [x, y, w, h] = [at[0] - grow, at[1] - grow, at[2] + 2 * grow, at[3] + 2 * grow].map(px);
    let inset = px(grow);
    if w <= 2 * inset || h <= 2 * inset {
        return;
    }
    HALO.with_borrow_mut(|halo| {
        if halo.as_ref().is_none_or(|made| made.key != (logo, w, h, inset)) {
            *halo = None;
            *halo = make(logo, w, h, inset);
        }
        let Some(made) = halo.as_ref() else { return };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
        // SAFETY: the canvas's own DC, taken from GDI+ (which flushes what it
        // drew first) and given back; our halo's DC.
        unsafe {
            let mut dc = null_mut();
            if GdipGetDC(c.graphics, &mut dc) != GP_OK || dc.is_null() {
                return;
            }
            AlphaBlend(dc, x, y, w, h, made.dc, 0, 0, w, h, blend);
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
    fn the_glow_breathes_in_front_and_follows_music_wherever_seen() {
        use super::super::{FRONT, HIDDEN, SEEN, glow_may_move};
        assert!(glow_may_move(FRONT, false) && !glow_may_move(SEEN, false) && !glow_may_move(HIDDEN, false));
        assert!(glow_may_move(FRONT, true) && glow_may_move(SEEN, true) && !glow_may_move(HIDDEN, true));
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
