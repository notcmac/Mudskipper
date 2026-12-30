//! The sheet's own surface: RGBA pixels with straight alpha, a clip so that only what moved is
//! painted again, shapes by their distance to the edge, and text as coverage masks that GDI
//! draws once and the surface keeps (a mask is blended, never drawn by GDI into the picture).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub(super) use mudskipper_menu::skins::themed_rgb as themed;

pub(super) type Rgb = (u8, u8, u8);
pub(super) type Px = [u8; 4];

/// A block of whole pixels, its far edges not in it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Area {
    pub(super) x0: i32,
    pub(super) y0: i32,
    pub(super) x1: i32,
    pub(super) y1: i32,
}

impl Area {
    pub(super) fn of(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self { x0: x0.floor() as i32, y0: y0.floor() as i32, x1: x1.ceil() as i32, y1: y1.ceil() as i32 }
    }

    pub(super) fn meet(self, o: Self) -> Self {
        Self { x0: self.x0.max(o.x0), y0: self.y0.max(o.y0), x1: self.x1.min(o.x1), y1: self.y1.min(o.y1) }
    }

    pub(super) fn empty(self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub(super) fn size(self) -> i64 {
        if self.empty() { 0 } else { i64::from(self.x1 - self.x0) * i64::from(self.y1 - self.y0) }
    }
}

/// What a shape is filled with: one colour, or two from top to bottom or from left to right.
#[derive(Clone, Copy)]
pub(super) enum Paint {
    Flat(Rgb),
    Down(Rgb, Rgb),
    Across(Rgb, Rgb),
}

impl Paint {
    /// Its colours in the launcher's theme.
    fn themed(self) -> Self {
        match self {
            Paint::Flat(c) => Paint::Flat(themed(c)),
            Paint::Down(t, b) => Paint::Down(themed(t), themed(b)),
            Paint::Across(l, r) => Paint::Across(themed(l), themed(r)),
        }
    }
}

/// Between `a` and `b`, each in the launcher's theme. (As everything here that is given a colour:
/// `mudskipper_menu::skins` knows the menu's, and one it does not know stays as it is.)
pub(super) fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    blend(themed(a), themed(b), t)
}

/// [`mix`] of two colours that are in the theme already: for every pixel.
pub(super) fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

pub(super) struct Canvas {
    pub(super) w: i32,
    pub(super) h: i32,
    pub(super) px: Vec<Px>,
    clip: Area,
    /// How strongly everything is laid down, of 256 (a row fading in).
    veil: u32,
}

/// `rgb` over `p` with `cover` of 256: the colour mixed in, the pixel made that much more solid.
#[inline(always)]
fn over(p: &mut Px, rgb: Rgb, cover: u32) {
    let keep = 256 - cover;
    p[0] = ((u32::from(p[0]) * keep + u32::from(rgb.0) * cover) >> 8) as u8;
    p[1] = ((u32::from(p[1]) * keep + u32::from(rgb.1) * cover) >> 8) as u8;
    p[2] = ((u32::from(p[2]) * keep + u32::from(rgb.2) * cover) >> 8) as u8;
    p[3] = (u32::from(p[3]) + (((255 - u32::from(p[3])) * cover) >> 8)) as u8;
}

fn cover_of(v: f32) -> u32 {
    (v.clamp(0.0, 1.0) * 256.0) as u32
}

impl Canvas {
    pub(super) fn new(w: i32, h: i32) -> Self {
        Self { w, h, px: vec![[0; 4]; (w.max(0) * h.max(0)) as usize], clip: Area { x0: 0, y0: 0, x1: w, y1: h }, veil: 256 }
    }

    /// From now on everything is laid down at this much of its strength (1: as it is).
    pub(super) fn veil(&mut self, strength: f32) {
        self.veil = cover_of(strength);
    }

    pub(super) fn whole(&self) -> Area {
        Area { x0: 0, y0: 0, x1: self.w, y1: self.h }
    }

    pub(super) fn set_clip(&mut self, a: Area) {
        self.clip = a.meet(self.whole());
    }

    pub(super) fn clip(&self) -> Area {
        self.clip
    }

    /// Whether anything of the box shows inside the clip.
    pub(super) fn sees(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> bool {
        !Area::of(x0, y0, x1, y1).meet(self.clip).empty()
    }

    fn part(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Option<Area> {
        let a = Area::of(x0, y0, x1, y1).meet(self.clip);
        (!a.empty()).then_some(a)
    }

    /// The clip's pixels taken from `from`, a picture of the same size.
    pub(super) fn restore(&mut self, from: &[Px]) {
        let a = self.clip;
        if a.empty() || from.len() != self.px.len() {
            return;
        }
        for y in a.y0..a.y1 {
            let row = (y * self.w) as usize;
            let (i, j) = (row + a.x0 as usize, row + a.x1 as usize);
            self.px[i..j].copy_from_slice(&from[i..j]);
        }
    }

    /// A box with soft edges where they fall between pixels.
    pub(super) fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, rgb: Rgb, a: f32) {
        let Some(area) = self.part(x0, y0, x1, y1) else { return };
        let rgb = themed(rgb);
        for y in area.y0..area.y1 {
            let cy = ((y + 1) as f32).min(y1) - (y as f32).max(y0);
            let row = (y * self.w) as usize;
            for x in area.x0..area.x1 {
                let cx = ((x + 1) as f32).min(x1) - (x as f32).max(x0);
                let cover = cover_of(cx * cy * a) * self.veil >> 8;
                if cover > 0 {
                    over(&mut self.px[row + x as usize], rgb, cover);
                }
            }
        }
    }

    /// A rounded box, filled.
    pub(super) fn round(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32, paint: Paint, a: f32) {
        if x1 <= x0 || y1 <= y0 || a <= 0.0 {
            return;
        }
        let r = r.min((x1 - x0) / 2.0).min((y1 - y0) / 2.0);
        if r < 1.0 {
            let rgb = match paint {
                Paint::Flat(c) | Paint::Down(c, _) | Paint::Across(c, _) => c,
            };
            return self.rect(x0, y0, x1, y1, rgb, a);
        }
        let Some(area) = self.part(x0, y0, x1, y1) else { return };
        let paint = paint.themed();
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let (hx, hy) = ((x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r);
        for y in area.y0..area.y1 {
            let py = y as f32 + 0.5;
            let qy = (py - cy).abs() - hy;
            let row = (y * self.w) as usize;
            let flat = match paint {
                Paint::Flat(c) => c,
                Paint::Down(t, b) => blend(t, b, (py - y0) / (y1 - y0)),
                Paint::Across(l, _) => l,
            };
            // The stretch between the corners has one coverage for the whole row.
            let inner = cover_of((0.5 - (qy.max(0.0) - r)).clamp(0.0, 1.0) * a) * self.veil >> 8;
            for x in area.x0..area.x1 {
                let px = x as f32 + 0.5;
                let qx = (px - cx).abs() - hx;
                let cover = if qx <= 0.0 {
                    inner
                } else {
                    let d = (qx * qx + qy.max(0.0) * qy.max(0.0)).sqrt() - r;
                    cover_of((0.5 - d).clamp(0.0, 1.0) * a) * self.veil >> 8
                };
                if cover == 0 {
                    continue;
                }
                let rgb = match paint {
                    Paint::Across(l, rr) => blend(l, rr, (px - x0) / (x1 - x0)),
                    _ => flat,
                };
                over(&mut self.px[row + x as usize], rgb, cover);
            }
        }
    }

    /// The pixels whose distance to a rounded box's edge is between `lo` (inside, negative)
    /// and `hi` (outside), each covered by what `cover` says of its distance.
    fn band(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32, lo: f32, hi: f32, rgb: Rgb, cover: impl Fn(f32) -> f32) {
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let r = r.min((x1 - x0) / 2.0).min((y1 - y0) / 2.0).max(0.0);
        let Some(area) = self.part(x0 - hi - 1.0, y0 - hi - 1.0, x1 + hi + 1.0, y1 + hi + 1.0) else { return };
        let rgb = themed(rgb);
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let (hx, hy) = ((x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r);
        // Deeper inside than this on both axes, nothing is covered: skipped a row at a time.
        let (sx, sy) = ((x1 - x0) / 2.0 + lo - 1.0, (y1 - y0) / 2.0 + lo - 1.0);
        for y in area.y0..area.y1 {
            let py = y as f32 + 0.5;
            let qy = (py - cy).abs() - hy;
            let row = (y * self.w) as usize;
            // In the rows of the corners only the stretch between them is that deep: the arcs
            // come further in than the straight edges (2026-12-22: skipped, they were notches).
            let skip = if (py - cy).abs() >= sy {
                0.0
            } else if qy <= 0.0 {
                sx
            } else {
                sx.min(hx)
            };
            let mut x = area.x0;
            while x < area.x1 {
                let px = x as f32 + 0.5;
                if (px - cx).abs() < skip {
                    // Over the inside to its far edge.
                    x = ((cx + skip).floor() as i32).max(x + 1);
                    continue;
                }
                let qx = (px - cx).abs() - hx;
                let d = (qx.max(0.0) * qx.max(0.0) + qy.max(0.0) * qy.max(0.0)).sqrt() + qx.max(qy).min(0.0) - r;
                let c = cover_of(cover(d)) * self.veil >> 8;
                if c > 0 {
                    over(&mut self.px[row + x as usize], rgb, c);
                }
                x += 1;
            }
        }
    }

    /// A rounded box's outline, `t` thick, inside its edge.
    pub(super) fn ring(&mut self, b: (f32, f32, f32, f32), r: f32, t: f32, rgb: Rgb, a: f32) {
        if a <= 0.0 {
            return;
        }
        self.band(b, r, -t, 0.0, rgb, |d| ((0.5 - d).clamp(0.0, 1.0) - (0.5 - d - t).clamp(0.0, 1.0)) * a);
    }

    /// A light around a rounded box, reaching `reach` outwards and falling off with the square.
    pub(super) fn glow(&mut self, b: (f32, f32, f32, f32), r: f32, reach: f32, rgb: Rgb, a: f32) {
        if a <= 0.0 || reach <= 0.0 {
            return;
        }
        self.band(b, r, -1.0, reach, rgb, |d| {
            let out = (1.0 - d.max(0.0) / reach).clamp(0.0, 1.0);
            out * out * a * (d + 1.0).clamp(0.0, 1.0)
        });
    }

    pub(super) fn disc(&mut self, cx: f32, cy: f32, r: f32, rgb: Rgb, a: f32) {
        self.round((cx - r, cy - r, cx + r, cy + r), r, Paint::Flat(rgb), a);
    }

    /// A stroke with round ends, `t` thick.
    pub(super) fn line(&mut self, (ax, ay): (f32, f32), (bx, by): (f32, f32), t: f32, rgb: Rgb, a: f32) {
        let h = t / 2.0;
        let Some(area) = self.part(ax.min(bx) - h - 1.0, ay.min(by) - h - 1.0, ax.max(bx) + h + 1.0, ay.max(by) + h + 1.0) else {
            return;
        };
        let rgb = themed(rgb);
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        for y in area.y0..area.y1 {
            let py = y as f32 + 0.5;
            let row = (y * self.w) as usize;
            for x in area.x0..area.x1 {
                let px = x as f32 + 0.5;
                let u = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0);
                let d = ((px - ax - dx * u).powi(2) + (py - ay - dy * u).powi(2)).sqrt() - h;
                let cover = cover_of((0.5 - d).clamp(0.0, 1.0) * a) * self.veil >> 8;
                if cover > 0 {
                    over(&mut self.px[row + x as usize], rgb, cover);
                }
            }
        }
    }

    /// A text's mask laid down with its top left at `(x, y)`.
    pub(super) fn mask(&mut self, x: i32, y: i32, m: &Mask, rgb: Rgb, a: f32) {
        let area = Area { x0: x, y0: y, x1: x + m.w, y1: y + m.h }.meet(self.clip);
        if area.empty() || a <= 0.0 {
            return;
        }
        let rgb = themed(rgb);
        let a = cover_of(a) * self.veil >> 8;
        for py in area.y0..area.y1 {
            let row = (py * self.w) as usize;
            let from = ((py - y) * m.w - x) as isize;
            for px in area.x0..area.x1 {
                let c = u32::from(m.cover[(from + px as isize) as usize]);
                if c > 0 {
                    over(&mut self.px[row + px as usize], rgb, (c * a + 128) >> 8);
                }
            }
        }
    }

    /// A picture with its colour already times its alpha (an icon), its top left at `(x, y)`.
    pub(super) fn stamp(&mut self, x: i32, y: i32, w: i32, pixels: &[Px], a: f32) {
        if w <= 0 {
            return;
        }
        let h = pixels.len() as i32 / w;
        let area = Area { x0: x, y0: y, x1: x + w, y1: y + h }.meet(self.clip);
        let a = cover_of(a) * self.veil >> 8;
        for py in area.y0..area.y1 {
            for px in area.x0..area.x1 {
                let s = pixels[((py - y) * w + (px - x)) as usize];
                let sa = (u32::from(s[3]) * a) >> 8;
                if sa == 0 {
                    continue;
                }
                let p = &mut self.px[(py * self.w + px) as usize];
                for i in 0..3 {
                    p[i] = (((u32::from(p[i]) * (255 - sa)) / 255) + ((u32::from(s[i]) * a) >> 8)).min(255) as u8;
                }
                p[3] = (u32::from(p[3]) + ((255 - u32::from(p[3])) * sa) / 255) as u8;
            }
        }
    }
}

// ---------------------------------------------------------------- text

/// The faces of the look: the heavier one for titles, the plain one, and the Chinese one.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Face {
    Head,
    Body,
    Chinese,
    ChineseHead,
}

impl Face {
    fn name(self) -> &'static str {
        match self {
            Face::Head => "Segoe UI Semibold",
            Face::Body => "Segoe UI",
            Face::Chinese | Face::ChineseHead => "Microsoft YaHei UI",
        }
    }

    fn weight(self) -> i32 {
        match self {
            Face::Head => 600,
            Face::Body | Face::Chinese => 400,
            Face::ChineseHead => 700,
        }
    }
}

/// A text's coverage, a byte a pixel.
pub(super) struct Mask {
    pub(super) w: i32,
    pub(super) h: i32,
    cover: Vec<u8>,
}

struct Gdi {
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    bitmap: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    bits: *mut u32,
    size: (i32, i32),
    fonts: HashMap<(Face, i32), windows_sys::Win32::Graphics::Gdi::HFONT>,
    masks: HashMap<(Face, i32), HashMap<String, Option<Arc<Mask>>>>,
    count: usize,
    icons: HashMap<i32, Option<Arc<Vec<Px>>>>,
}

// SAFETY: the handles are only used under `GDI`'s lock, by whichever thread holds it; a memory
// DC and its bitmap belong to the process, not to the thread that made them.
unsafe impl Send for Gdi {}

static GDI: Mutex<Option<Gdi>> = Mutex::new(None);

/// The most masks kept: the Performance tab's figures make new ones every second.
const MOST_MASKS: usize = 3000;

impl Gdi {
    fn new() -> Option<Self> {
        use windows_sys::Win32::Graphics::Gdi::*;
        // SAFETY: plain GDI calls; the DC is ours.
        let dc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
        if dc.is_null() {
            return None;
        }
        let mut g = Gdi {
            dc,
            bitmap: std::ptr::null_mut(),
            bits: std::ptr::null_mut(),
            size: (0, 0),
            fonts: HashMap::new(),
            masks: HashMap::new(),
            count: 0,
            icons: HashMap::new(),
        };
        g.fit(1024, 96).then_some(g)
    }

    /// Makes the bitmap at least `w` by `h`.
    fn fit(&mut self, w: i32, h: i32) -> bool {
        use windows_sys::Win32::Graphics::Gdi::*;
        if w <= self.size.0 && h <= self.size.1 && !self.bits.is_null() {
            return true;
        }
        let (w, h) = ((w.max(self.size.0) + 255) / 256 * 256, (h.max(self.size.1) + 31) / 32 * 32);
        if w > 16384 || h > 4096 {
            return false;
        }
        // SAFETY: a top-down 32-bit bitmap of our own, selected into our DC; the old one is
        // deleted once it is no longer selected.
        unsafe {
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(self.dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                return false;
            }
            SelectObject(self.dc, bitmap);
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            SetBkMode(self.dc, TRANSPARENT as i32);
            SetTextColor(self.dc, 0x00FF_FFFF);
            self.bitmap = bitmap;
            self.bits = bits.cast();
            self.size = (w, h);
        }
        true
    }

    fn clear(&mut self, w: i32, h: i32, to: u32) {
        for y in 0..h.min(self.size.1) {
            // SAFETY: inside the bitmap, `size.0` pixels a row.
            unsafe { std::slice::from_raw_parts_mut(self.bits.add((y * self.size.0) as usize), w.min(self.size.0) as usize) }.fill(to);
        }
    }

    fn font(&mut self, face: Face, px: i32) -> bool {
        use windows_sys::Win32::Graphics::Gdi::*;
        let font = *self.fonts.entry((face, px)).or_insert_with(|| {
            let name: Vec<u16> = face.name().encode_utf16().chain([0]).collect();
            // SAFETY: a plain GDI call with a terminated name.
            unsafe {
                CreateFontW(
                    -px,
                    0,
                    0,
                    0,
                    face.weight(),
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    OUT_TT_PRECIS as u32,
                    CLIP_DEFAULT_PRECIS as u32,
                    ANTIALIASED_QUALITY as u32,
                    0,
                    name.as_ptr(),
                )
            }
        });
        if font.is_null() {
            return false;
        }
        // SAFETY: our DC and a font we made.
        unsafe { SelectObject(self.dc, font) };
        true
    }

    fn draw(&mut self, face: Face, px: i32, text: &str) -> Option<Arc<Mask>> {
        use windows_sys::Win32::Graphics::Gdi::*;
        if text.is_empty() || px < 4 || !self.font(face, px) {
            return None;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut size = windows_sys::Win32::Foundation::SIZE { cx: 0, cy: 0 };
        // SAFETY: our DC, the text's own length.
        unsafe { GetTextExtentPoint32W(self.dc, wide.as_ptr(), wide.len() as i32, &mut size) };
        let (w, h) = (size.cx + 2, size.cy);
        if w <= 2 || h <= 0 || !self.fit(w, h) {
            return None;
        }
        self.clear(w, h, 0);
        // SAFETY: drawn inside the bitmap just cleared, read back after the flush.
        unsafe {
            TextOutW(self.dc, 1, 0, wide.as_ptr(), wide.len() as i32);
            GdiFlush();
        }
        let mut cover = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            // SAFETY: inside the bitmap.
            let row = unsafe { std::slice::from_raw_parts(self.bits.add((y * self.size.0) as usize), w as usize) };
            cover.extend(row.iter().map(|v| (v >> 8) as u8));
        }
        Some(Arc::new(Mask { w, h, cover }))
    }

    fn mask(&mut self, face: Face, px: i32, text: &str) -> Option<Arc<Mask>> {
        if let Some(found) = self.masks.get(&(face, px)).and_then(|m| m.get(text)) {
            return found.clone();
        }
        if self.count >= MOST_MASKS {
            self.masks.clear();
            self.count = 0;
        }
        let made = self.draw(face, px, text);
        self.masks.entry((face, px)).or_default().insert(text.to_owned(), made.clone());
        self.count += 1;
        made
    }

    /// The logo at `size` pixels: drawn over black and over white, which gives its alpha, and
    /// larger than asked for, as Windows leaves pixels out where it makes a picture smaller.
    fn icon(&mut self, size: i32) -> Option<Arc<Vec<Px>>> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, DestroyIcon, DrawIconEx};
        if let Some(found) = self.icons.get(&size) {
            return found.clone();
        }
        let made = (|| {
            if !(8..=512).contains(&size) {
                return None;
            }
            let (small, times) = (size, (512 / size).clamp(1, 8));
            let size = small * times;
            if !self.fit(size, size) {
                return None;
            }
            // SAFETY: the bytes are a whole PNG, which the call takes as an icon's picture.
            let icon = unsafe { CreateIconFromResourceEx(LOGO.as_ptr(), LOGO.len() as u32, 1, 0x0003_0000, size, size, 0) };
            if icon.is_null() {
                return None;
            }
            let mut shots = [Vec::new(), Vec::new()];
            for (shot, ground) in shots.iter_mut().zip([0u32, 0x00FF_FFFF]) {
                self.clear(size, size, ground);
                // SAFETY: our DC and the icon just made; read back after the flush.
                unsafe {
                    DrawIconEx(self.dc, 0, 0, icon, size, size, 0, std::ptr::null_mut(), 3);
                    windows_sys::Win32::Graphics::Gdi::GdiFlush();
                }
                for y in 0..size {
                    // SAFETY: inside the bitmap.
                    shot.extend_from_slice(unsafe { std::slice::from_raw_parts(self.bits.add((y * self.size.0) as usize), size as usize) });
                }
            }
            // SAFETY: the icon made above, not used after.
            unsafe { DestroyIcon(icon) };
            let pixel = |x: i32, y: i32| {
                let mut sum = [0i32; 4];
                for i in (y * times..(y + 1) * times).flat_map(|v| (x * times..(x + 1) * times).map(move |u| (v * size + u) as usize)) {
                    let (black, white) = (shots[0][i], shots[1][i]);
                    let alpha = 255 - (((white >> 8) & 0xFF) as i32 - ((black >> 8) & 0xFF) as i32).clamp(0, 255);
                    for (s, v) in sum.iter_mut().zip([(black >> 16 & 0xFF) as i32, (black >> 8 & 0xFF) as i32, (black & 0xFF) as i32, alpha]) {
                        *s += v;
                    }
                }
                sum.map(|s| ((s + times * times / 2) / (times * times)) as u8)
            };
            let pixels = (0..small).flat_map(|y| (0..small).map(move |x| (x, y))).map(|(x, y)| pixel(x, y)).collect();
            Some(Arc::new(pixels))
        })();
        self.icons.insert(size, made.clone());
        made
    }
}

/// Mudskipper's mark, the same picture the launcher shows.
static LOGO: &[u8] = include_bytes!("../../../../../../../apps/mudskipper/assets/mudskipper.png");

fn with<T>(f: impl FnOnce(&mut Gdi) -> Option<T>) -> Option<T> {
    let mut held = GDI.lock().unwrap_or_else(|e| e.into_inner());
    if held.is_none() {
        *held = Gdi::new();
    }
    f(held.as_mut()?)
}

/// The mask of `text` in `face` at `px` pixels (kept), or none if GDI gives none.
pub(super) fn mask(face: Face, px: f32, text: &str) -> Option<Arc<Mask>> {
    with(|g| g.mask(face, px.round() as i32, text))
}

/// Whether GDI can draw text at all here.
pub(super) fn ready() -> bool {
    mask(Face::Body, 16.0, "Ag").is_some()
}

pub(super) fn icon(size: f32) -> Option<Arc<Vec<Px>>> {
    with(|g| g.icon(size.round() as i32))
}

/// How wide `text` is.
pub(super) fn width(face: Face, px: f32, text: &str) -> f32 {
    mask(face, px, text).map_or(0.0, |m| (m.w - 2) as f32)
}

/// `text`, cut with three dots if it is wider than `most`.
pub(super) fn fitted(face: Face, px: f32, text: &str, most: f32) -> String {
    if width(face, px, text) <= most {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let cut: String = chars[..mid].iter().collect::<String>().trim_end().to_owned() + "...";
        if width(face, px, &cut) <= most { lo = mid } else { hi = mid - 1 }
    }
    chars[..lo].iter().collect::<String>().trim_end().to_owned() + "..."
}

/// `text` in lines no wider than `most`, at most `lines` of them (the last cut with dots).
/// Broken at spaces; a text without them (Chinese) at any character.
pub(super) fn wrapped(face: Face, px: f32, text: &str, most: f32, lines: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split_inclusive(' ') {
            let both = format!("{line}{word}");
            if line.is_empty() || width(face, px, both.trim_end()) <= most {
                line = both;
            } else {
                out.push(std::mem::replace(&mut line, word.to_owned()).trim_end().to_owned());
            }
            // A word wider than the line is broken where it must be.
            while width(face, px, line.trim_end()) > most && line.chars().count() > 1 {
                let chars: Vec<char> = line.chars().collect();
                let mut n = chars.len() - 1;
                while n > 1 && width(face, px, &chars[..n].iter().collect::<String>()) > most {
                    n -= 1;
                }
                out.push(chars[..n].iter().collect());
                line = chars[n..].iter().collect();
            }
        }
        if !line.trim().is_empty() {
            out.push(line.trim_end().to_owned());
        }
    }
    if out.len() > lines {
        out.truncate(lines);
        if let Some(last) = out.last_mut() {
            *last = fitted(face, px, &format!("{last}..."), most);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_stay_inside_the_clip_and_make_the_ground_solid() {
        let mut c = Canvas::new(40, 20);
        c.set_clip(Area { x0: 10, y0: 5, x1: 30, y1: 15 });
        c.round((0.0, 0.0, 40.0, 20.0), 6.0, Paint::Flat((255, 0, 0)), 1.0);
        c.ring((2.0, 2.0, 38.0, 18.0), 5.0, 2.0, (0, 255, 0), 1.0);
        c.glow((12.0, 7.0, 28.0, 13.0), 3.0, 6.0, (0, 0, 255), 0.5);
        c.line((0.0, 0.0), (40.0, 20.0), 2.0, (255, 255, 255), 1.0);
        c.rect(0.0, 0.0, 40.0, 20.0, (9, 9, 9), 0.5);
        for y in 0..20 {
            for x in 0..40 {
                let inside = (10..30).contains(&x) && (5..15).contains(&y);
                assert_eq!(c.px[(y * 40 + x) as usize] != [0; 4], inside, "{x},{y}");
            }
        }
        // The middle of a filled box is the colour itself, solid.
        let mut c = Canvas::new(40, 20);
        c.round((0.0, 0.0, 40.0, 20.0), 6.0, Paint::Flat((255, 0, 0)), 1.0);
        assert_eq!(c.px[10 * 40 + 20], [255, 0, 0, 255]);
        assert_eq!(c.px[0], [0; 4], "the corner is left out");
        // A faint fill is faint everywhere, deep inside as at the edge (2026-12-22: it came
        // out solid, the banner an opaque bar).
        let mut c = Canvas::new(40, 20);
        c.round((0.0, 0.0, 40.0, 20.0), 6.0, Paint::Flat((255, 255, 255)), 0.25);
        c.line((0.0, 10.0), (40.0, 10.0), 6.0, (255, 255, 255), 0.25);
        for at in [10 * 40 + 20, 3 * 40 + 20, 10 * 40 + 2] {
            assert!(c.px[at][0] < 130 && c.px[at][0] > 30, "{:?}", c.px[at]);
        }
        // An outline goes round its corners (2026-12-22: the arcs were left out as "inside"),
        // and leaves the inside alone.
        let mut c = Canvas::new(80, 80);
        c.ring((0.0, 0.0, 80.0, 80.0), 24.0, 2.0, (255, 255, 255), 1.0);
        assert_eq!(c.px[7 * 80 + 7][3], 255, "the middle of the corner's arc");
        assert_eq!(c.px[72 * 80 + 72][3], 255);
        assert_eq!(c.px[40], [255, 255, 255, 255], "the straight edge");
        assert_eq!(c.px[40 * 80 + 40], [0; 4]);
        assert_eq!(c.px[12 * 80 + 12], [0; 4], "inside the arc");
    }

    #[test]
    fn text_is_cut_and_wrapped_to_its_room() {
        if !ready() {
            return;
        }
        let long = "The quick brown fox jumps over the lazy dog and keeps on running";
        let cut = fitted(Face::Body, 18.0, long, 200.0);
        assert!(cut.ends_with("...") && width(Face::Body, 18.0, &cut) <= 200.0, "{cut}");
        assert_eq!(fitted(Face::Body, 18.0, "Short", 200.0), "Short");
        let lines = wrapped(Face::Body, 18.0, long, 200.0, 8);
        assert!(lines.len() >= 2 && lines.iter().all(|l| width(Face::Body, 18.0, l) <= 200.0), "{lines:?}");
        assert_eq!(lines.join(" "), long);
        let two = wrapped(Face::Body, 18.0, long, 200.0, 2);
        assert!(two.len() == 2 && two[1].ends_with("..."), "{two:?}");
        // No spaces to break at: broken at characters.
        let chinese = "选择菜单背景的透明度文字和控件保持不透明选择菜单背景的透明度";
        let lines = wrapped(Face::Chinese, 18.0, chinese, 120.0, 9);
        assert!(lines.len() >= 2 && lines.iter().all(|l| width(Face::Chinese, 18.0, l) <= 120.0), "{lines:?}");
        assert_eq!(lines.concat(), chinese);
    }
}
