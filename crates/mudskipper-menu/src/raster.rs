//! Text and shapes into a picture with GDI (a DIB section): the canvas the
//! painter draws on.
//!
//! Moved here from cmac's `cmac-hle` `settings\look.rs` on 2026-12-07 (plan
//! UI-1), unchanged but for the `pub` marks and where the text width is
//! read (`crate::i18n`).

use std::collections::HashMap;
use std::ffi::c_void;

use crate::paint::*;
use crate::skins::themed_rgb;

#[repr(C)]
pub(crate) struct BitmapInfoHeader {
    pub(crate) size: u32,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) planes: u16,
    pub(crate) bit_count: u16,
    pub(crate) compression: u32,
    pub(crate) size_image: u32,
    pub(crate) x_pels_per_meter: i32,
    pub(crate) y_pels_per_meter: i32,
    pub(crate) clr_used: u32,
    pub(crate) clr_important: u32,
}

#[repr(C)]
pub(crate) struct BitmapInfo {
    pub(crate) header: BitmapInfoHeader,
    pub(crate) colors: [u32; 1],
}

#[repr(C)]
pub(crate) struct GdiSize {
    pub(crate) cx: i32,
    pub(crate) cy: i32,
}

#[link(name = "gdi32")]
unsafe extern "system" {
    pub(crate) fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    pub(crate) fn DeleteDC(hdc: *mut c_void) -> i32;
    pub(crate) fn CreateDIBSection(
        hdc: *mut c_void,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut c_void,
        section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    pub(crate) fn SelectObject(hdc: *mut c_void, object: *mut c_void) -> *mut c_void;
    pub(crate) fn DeleteObject(object: *mut c_void) -> i32;
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strikeout: u32,
        charset: u32,
        out_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch_and_family: u32,
        face: *const u16,
    ) -> *mut c_void;
    pub(crate) fn SetBkMode(hdc: *mut c_void, mode: i32) -> i32;
    pub(crate) fn SetTextColor(hdc: *mut c_void, color: u32) -> u32;
    pub(crate) fn TextOutW(hdc: *mut c_void, x: i32, y: i32, text: *const u16, count: i32) -> i32;
    pub(crate) fn GetTextExtentPoint32W(hdc: *mut c_void, text: *const u16, count: i32, size: *mut GdiSize) -> i32;
    pub(crate) fn GdiFlush() -> i32;
}

pub(crate) const TRANSPARENT: i32 = 1;
pub(crate) const ANTIALIASED_QUALITY: u32 = 4;
pub(crate) const DEFAULT_CHARSET: u32 = 1;

pub(crate) type Font = (&'static str, u32, i32);

/// How much of the size asked the heading face is drawn at (2026-12-11, the
/// user's note (words left out): (words left out); see [`Canvas::drawn_px`]).
pub(crate) const HEAD_SCALE: f32 = 0.86;

/// A DIB section to paint on: shapes into its pixels, text with GDI as it
/// comes (GDI leaves the alpha byte of the pixels it touched at 0, which
/// [`Canvas::finish`] makes solid).
pub(crate) struct Canvas {
    pub(crate) dc: *mut c_void,
    pub(crate) bitmap: *mut c_void,
    pub(crate) old: *mut c_void,
    pub(crate) bits: *mut u8,
    pub(crate) w: i32,
    pub(crate) h: i32,
    pub(crate) fonts: HashMap<Font, *mut c_void>,
    pub(crate) chinese: bool,
}

impl Canvas {
    pub(crate) fn new(w: u32, h: u32, chinese: bool) -> Option<Canvas> {
        let info = BitmapInfo {
            header: BitmapInfoHeader {
                size: size_of::<BitmapInfoHeader>() as u32,
                width: w as i32,
                height: -(h as i32),
                planes: 1,
                bit_count: 32,
                compression: 0,
                size_image: 0,
                x_pels_per_meter: 0,
                y_pels_per_meter: 0,
                clr_used: 0,
                clr_important: 0,
            },
            colors: [0],
        };
        // SAFETY: a DC and a DIB section of our own, released in `drop`.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(dc, &info, 0, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            SetBkMode(dc, TRANSPARENT);
            Some(Canvas { dc, bitmap, old, bits: bits.cast(), w: w as i32, h: h as i32, fonts: HashMap::new(), chinese })
        }
    }

    pub(crate) fn px(&mut self) -> &mut [u8] {
        // SAFETY: the DIB section's pixels, 4 bytes each, ours while the canvas lives; GDI's
        // drawing so far is finished first.
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize)
        }
    }

    /// The pixels `font` is drawn at: the size asked, but the heading face at
    /// [`HEAD_SCALE`] of it.
    ///
    /// 2026-12-11, the user's note (words left out): (words left out): the heading face
    /// is Segoe UI Semibold now (`crate::paint::HEAD_FACE`). The painters' head
    /// sizes were set for Bahnschrift SemiBold Condensed, whose letters are
    /// about a third narrower; drawn a little smaller, the titles, pages,
    /// groups and the foot's words keep inside the places made for them at
    /// every text size (the largest is 1.4 times). Chinese text keeps its own
    /// face at the size asked, as before.
    pub(crate) fn drawn_px(&self, (face, px, _): Font) -> f32 {
        if !self.chinese && face == HEAD_FACE { px as f32 * HEAD_SCALE } else { px as f32 }
    }

    pub(crate) fn font(&mut self, font: Font) -> *mut c_void {
        let (face, px, weight) = font;
        let em = self.drawn_px(font).round() as i32;
        let face = if self.chinese { CHINESE_FACE } else { face };
        *self.fonts.entry((face, px, weight)).or_insert_with(|| {
            let name: Vec<u16> = face.encode_utf16().chain([0]).collect();
            // SAFETY: a font of our own, deleted in `drop`.
            unsafe { CreateFontW(-em, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, 0, 0, ANTIALIASED_QUALITY, 0, name.as_ptr()) }
        })
    }

    pub(crate) fn width(&mut self, text: &str, font: Font) -> f32 {
        let f = self.font(font);
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut size = GdiSize { cx: 0, cy: 0 };
        // SAFETY: our DC and font; the text and size are ours.
        unsafe {
            SelectObject(self.dc, f);
            GetTextExtentPoint32W(self.dc, wide.as_ptr(), wide.len() as i32, &mut size);
        }
        size.cx as f32
    }

    /// Text at `x` with its middle at `mid`.
    /// (Each colour in the launcher's theme, here as in the shapes below: 2026-12-30.)
    pub(crate) fn text(&mut self, x: f32, mid: f32, text: &str, font: Font, rgb: Rgb) {
        let (r, g, b) = themed_rgb(rgb);
        let f = self.font(font);
        let wide: Vec<u16> = text.encode_utf16().collect();
        // (2026-12-11, the user's note (words left out): (words left out): the heading
        // face is Segoe UI Semibold now, whose rise is the body's, so every
        // face sits by 0.70 of the size it is drawn at; 0.62 was Bahnschrift's,
        // kept for Chinese text, which is drawn as before.)
        let top = if self.chinese {
            mid - font.1 as f32 * if font.0 == BODY_FACE { 0.70 } else { 0.62 }
        } else {
            mid - self.drawn_px(font) * 0.70
        };
        // SAFETY: our DC and font; the text is ours.
        unsafe {
            SelectObject(self.dc, f);
            SetTextColor(self.dc, u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16);
            TextOutW(self.dc, x.round() as i32, top.round() as i32, wide.as_ptr(), wide.len() as i32);
        }
    }

    pub(crate) fn text_right(&mut self, right: f32, mid: f32, text: &str, font: Font, rgb: Rgb) {
        let w = self.width(text, font);
        self.text(right - w, mid, text, font, rgb);
    }

    /// `text` cut with "…" to fit `room`.
    pub(crate) fn fitted(&mut self, text: &str, font: Font, room: f32) -> String {
        if self.width(text, font) <= room {
            return text.to_owned();
        }
        let chars: Vec<char> = text.chars().collect();
        for n in (0..chars.len()).rev() {
            let cut = chars[..n].iter().collect::<String>().trim_end().to_owned() + "…";
            if self.width(&cut, font) <= room {
                return cut;
            }
        }
        String::new()
    }

    /// `text` broken into lines no wider than `room`.
    pub(crate) fn wrap(&mut self, text: &str, font: Font, room: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut line = String::new();
        let cjk = text.chars().any(|c| crate::i18n::char_width(c) > 1);
        let pieces: Vec<String> =
            if cjk { text.chars().map(String::from).collect() } else { text.split_whitespace().map(|w| format!("{w} ")).collect() };
        for p in pieces {
            let next = format!("{line}{p}");
            if !line.is_empty() && self.width(next.trim_end(), font) > room {
                lines.push(line.trim_end().to_owned());
                line = p;
            } else {
                line = next;
            }
        }
        if !line.trim().is_empty() {
            lines.push(line.trim_end().to_owned());
        }
        lines
    }

    /// `rgb` over pixel `(x, y)` by `a`; `solid`: the pixel becomes as solid as that much of it.
    pub(crate) fn put(px: &mut [u8], w: i32, h: i32, x: i32, y: i32, (r, g, b): Rgb, a: f32, solid: bool) {
        if x < 0 || y < 0 || x >= w || y >= h || a <= 0.0 {
            return;
        }
        let a = a.min(1.0);
        let i = (y * w + x) as usize * 4;
        let p = &mut px[i..i + 4];
        p[0] = mix(p[0], b, a);
        p[1] = mix(p[1], g, a);
        p[2] = mix(p[2], r, a);
        if solid {
            let old = if p[3] == 0 { 255.0 } else { f32::from(p[3]) };
            p[3] = (old + (255.0 - old) * a).round().clamp(1.0, 255.0) as u8;
        }
    }

    pub(crate) fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, rgb: Rgb, a: f32, solid: bool) {
        let rgb = themed_rgb(rgb);
        let (w, h) = (self.w, self.h);
        let px = self.px();
        for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(h) {
            let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
            for x in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(w) {
                let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
                Self::put(px, w, h, x, y, rgb, a * cx * cy, solid);
            }
        }
    }

    pub(crate) fn gradient(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, left: Rgb, right: Rgb) {
        let (left, right) = (themed_rgb(left), themed_rgb(right));
        let (w, h) = (self.w, self.h);
        let px = self.px();
        let span = (x1 - x0).max(1.0);
        for x in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(w) {
            let t = ((x as f32 + 0.5 - x0) / span).clamp(0.0, 1.0);
            let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
            let c = mix_rgb(left, right, t);
            for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(h) {
                let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
                Self::put(px, w, h, x, y, c, cx * cy, true);
            }
        }
    }

    pub(crate) fn outline(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, t: f32, rgb: Rgb, a: f32) {
        self.rect(x0, y0, x1, y0 + t, rgb, a, true);
        self.rect(x0, y1 - t, x1, y1, rgb, a, true);
        self.rect(x0, y0 + t, x0 + t, y1 - t, rgb, a, true);
        self.rect(x1 - t, y0 + t, x1, y1 - t, rgb, a, true);
    }

    /// A shape by its signed distance (negative inside) over its box, smoothed at the edge.
    pub(crate) fn shape(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), rgb: Rgb, a: f32, solid: bool, d: impl Fn(f32, f32) -> f32) {
        let rgb = themed_rgb(rgb);
        let (w, h) = (self.w, self.h);
        let px = self.px();
        for y in (y0.floor() as i32 - 1).max(0)..(y1.ceil() as i32 + 1).min(h) {
            for x in (x0.floor() as i32 - 1).max(0)..(x1.ceil() as i32 + 1).min(w) {
                let cover = (0.5 - d(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if cover > 0.0 {
                    Self::put(px, w, h, x, y, rgb, a * cover, solid);
                }
            }
        }
    }

    pub(crate) fn capsule(&mut self, x: f32, y: f32, w: f32, h: f32, rgb: Rgb) {
        let r = h / 2.0;
        // Never an end before the start: a round capsule (`w == h`) can
        // round `x + w - r` a hair under `x + r`, and `clamp` panics on that
        // (2026-12-18: the F1 menu stopped at 196.41667 > 196.41666).
        let (ax, cy) = (x + r, y + r);
        let bx = (x + w - r).max(ax);
        self.shape((x, y, x + w, y + h), rgb, 1.0, true, |px, py| {
            let qx = px.clamp(ax, bx);
            ((px - qx).powi(2) + (py - cy).powi(2)).sqrt() - r
        });
    }

    pub(crate) fn disc(&mut self, cx: f32, cy: f32, r: f32, rgb: Rgb) {
        self.shape((cx - r, cy - r, cx + r, cy + r), rgb, 1.0, true, |px, py| ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r);
    }

    pub(crate) fn ring(&mut self, cx: f32, cy: f32, r: f32, t: f32, rgb: Rgb) {
        self.shape((cx - r - t, cy - r - t, cx + r + t, cy + r + t), rgb, 1.0, true, |px, py| {
            (((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r).abs() - t / 2.0
        });
    }

    pub(crate) fn line(&mut self, (ax, ay): (f32, f32), (bx, by): (f32, f32), t: f32, rgb: Rgb) {
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let r = t / 2.0;
        let b = (ax.min(bx) - r, ay.min(by) - r, ax.max(bx) + r, ay.max(by) + r);
        self.shape(b, rgb, 1.0, true, |px, py| {
            let s = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0);
            ((px - ax - s * dx).powi(2) + (py - ay - s * dy).powi(2)).sqrt() - r
        });
    }

    /// A chevron pointing left or right, its middle at `(x, y)`, `h` high.
    pub(crate) fn chevron(&mut self, x: f32, y: f32, h: f32, right: bool, rgb: Rgb) {
        let w = h * 0.45 * if right { 1.0 } else { -1.0 };
        let t = (h * 0.13).max(1.4);
        self.line((x - w / 2.0, y - h / 2.0), (x + w / 2.0, y), t, rgb);
        self.line((x + w / 2.0, y), (x - w / 2.0, y + h / 2.0), t, rgb);
    }

    /// The picture as RGBA: GDI's letters (alpha left at 0) made solid.
    pub(crate) fn finish(mut self) -> Vec<[u8; 4]> {
        self.px().chunks_exact(4).map(|p| [p[2], p[1], p[0], if p[3] == 0 { 255 } else { p[3] }]).collect()
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: objects created by `new` and `font`, deselected before deletion.
        unsafe {
            SelectObject(self.dc, self.old);
            for &f in self.fonts.values() {
                DeleteObject(f);
            }
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A round capsule anywhere on the panel (2026-12-18: one at a place where
    /// `x + w - r` rounded under `x + r` stopped the F1 menu).
    #[test]
    fn a_round_capsule_draws_anywhere() {
        // The rounding happens: somewhere the end falls a hair under the start.
        let under = (0..20_000).map(|i| i as f32 * 0.029_17).any(|x| [7.0f32, 11.5, 14.0 / 3.0, 196.41667 / 9.0].iter().any(|&s| x + s - s / 2.0 < x + s / 2.0));
        assert!(under, "the case is not reached");
        let Some(mut c) = Canvas::new(600, 64, false) else { return };
        for i in 0..20_000 {
            let x = i as f32 * 0.029_17;
            for size in [7.0, 11.5, 14.0 / 3.0, 196.41667 / 9.0] {
                c.capsule(x, 4.0, size, size, (255, 255, 255));
            }
        }
    }
}
