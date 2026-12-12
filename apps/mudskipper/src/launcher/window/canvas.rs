//! The shapes and text of one painting pass: GDI+ for shapes, pictures and
//! translucent layers, GDI for ClearType text, both on the same device
//! context. Moved here from `window.rs` for the launcher rework (2026-12-10),
//! with the fonts kept for the pass, text widths, a monospace and an icon
//! face, and a clip for scroll views.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::Ordering;
use std::sync::{LazyLock, Mutex, OnceLock};

use windows_sys::Win32::Foundation::{RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Graphics::GdiPlus::*;

use super::{DPI, colour, px, wide};

/// The face of the name and PLAY (Windows 10 and later), and of everything
/// else; the body's face stands in where the heading's is missing.
const HEADING_FACE: &str = "Bahnschrift";
const BODY_FACE: &str = "Segoe UI";

/// A text's face (2026-12-10, the launcher rework). (Hashed since
/// 2026-12-11: a measure is kept by its face, [`MEASURED`].)
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Face {
    /// Segoe UI: everything people read.
    Body,
    /// Bahnschrift: the name and PLAY alone.
    Heading,
    /// Cascadia Mono, else Consolas: the Console page's lines, paths.
    Mono,
    /// Segoe Fluent Icons, else Segoe MDL2 Assets ([`super::kit::Icon`]).
    Icons,
}

/// Whether Windows has the font file `name` in its fonts folder.
fn has_font(name: &str) -> bool {
    let fonts = std::env::var_os("WINDIR").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join("Fonts");
    fonts.join(name).is_file()
}

/// [`HEADING_FACE`] where Windows has it (its file in the fonts folder),
/// else [`BODY_FACE`].
pub(super) fn heading_face() -> &'static str {
    static FACE: OnceLock<&'static str> = OnceLock::new();
    FACE.get_or_init(|| if has_font("bahnschrift.ttf") { HEADING_FACE } else { BODY_FACE })
}

/// The icon font: Windows 11's, else the one every Windows 10 has; both
/// hold the same pictures at the same places (2026-12-10).
pub(super) fn icon_face() -> &'static str {
    static FACE: OnceLock<&'static str> = OnceLock::new();
    FACE.get_or_init(|| if has_font("SegoeIcons.ttf") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" })
}

/// The monospace face: Windows 11's, else the one every Windows has.
fn mono_face() -> &'static str {
    static FACE: OnceLock<&'static str> = OnceLock::new();
    FACE.get_or_init(|| if has_font("CascadiaMono.ttf") { "Cascadia Mono" } else { "Consolas" })
}

impl Face {
    fn name(self) -> &'static str {
        match self {
            Face::Body => BODY_FACE,
            Face::Heading => heading_face(),
            Face::Mono => mono_face(),
            Face::Icons => icon_face(),
        }
    }
}

/// GDI+'s `PixelFormat32bppPARGB` (`gdipluspixelformats.h`: index 11, 32
/// bits, alpha, premultiplied alpha, GDI's: 0xE200B), which `windows-sys`
/// does not name: the form GDI+ draws onto the window's fastest.
/// (The fish's glow makes its halo in it too, 2026-12-12: `glow.rs`.)
pub(super) const PARGB: i32 = 11 | (32 << 8) | PixelFormatAlpha as i32 | PixelFormatPAlpha as i32 | PixelFormatGDI as i32;
// (The header's number, checked as the program is built: GDI+ refuses a
// wrong one, and then no copy is made.)
const _: () = assert!(PARGB == 0xE_200B);
/// How many scaled copies are kept: the logo at its two or three sizes.
const SCALED_MOST: usize = 6;

/// Pictures scaled once to the sizes they are drawn at (2026-12-10, the
/// launcher rework's polish), by the picture and the size in pixels; made
/// anew when the DPI changes, as the sizes in pixels do.
pub(super) struct Scaled {
    dpi: u32,
    made: Vec<((usize, i32, i32), usize)>,
}

pub(super) static SCALED: std::sync::Mutex<Scaled> = std::sync::Mutex::new(Scaled { dpi: 0, made: Vec::new() });

impl Scaled {
    /// The copy of `bitmap` at `w` x `h` pixels, made now where there is
    /// none; 0 where it cannot be made. The oldest goes past [`SCALED_MOST`].
    fn of(&mut self, bitmap: usize, w: i32, h: i32) -> usize {
        let dpi = DPI.load(Ordering::Relaxed);
        if self.dpi != dpi {
            self.forget();
            self.dpi = dpi;
        }
        if let Some((_, copy)) = self.made.iter().find(|(key, _)| *key == (bitmap, w, h)) {
            return *copy;
        }
        let copy = scale(bitmap, w, h);
        if copy != 0 {
            if self.made.len() >= SCALED_MOST {
                let (_, oldest) = self.made.remove(0);
                dispose(oldest);
            }
            self.made.push(((bitmap, w, h), copy));
        }
        copy
    }

    /// Lets every copy go.
    pub(super) fn forget(&mut self) {
        for (_, copy) in self.made.drain(..) {
            dispose(copy);
        }
    }

    /// How many copies are kept (tests only).
    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.made.len()
    }
}

/// `bitmap` drawn once into a new premultiplied picture of `w` x `h` pixels
/// with GDI+'s best filter, as the window drew it at every paint before; 0
/// where GDI+ cannot make it.
fn scale(bitmap: usize, w: i32, h: i32) -> usize {
    let mut copy: *mut GpBitmap = null_mut();
    // SAFETY: a new picture of ours and a graphics over it, deleted here;
    // `bitmap` is a live GDI+ picture.
    unsafe {
        if GdipCreateBitmapFromScan0(w, h, 0, PARGB, std::ptr::null(), &mut copy) != Ok || copy.is_null() {
            return 0;
        }
        let mut graphics = null_mut();
        if GdipGetImageGraphicsContext(copy as *mut GpImage, &mut graphics) != Ok || graphics.is_null() {
            GdipDisposeImage(copy as *mut GpImage);
            return 0;
        }
        GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
        // (Half a pixel's offset as GDI+'s best quality has it: the edges
        // come out as the window's own drawing made them.)
        GdipSetPixelOffsetMode(graphics, PixelOffsetModeHighQuality);
        GdipDrawImageRectI(graphics, bitmap as *mut GpImage, 0, 0, w, h);
        GdipDeleteGraphics(graphics);
    }
    copy as usize
}

/// Lets a copy made by [`scale`] go.
fn dispose(copy: usize) {
    // SAFETY: a picture of ours that nothing draws any more.
    unsafe { GdipDisposeImage(copy as *mut GpImage) };
}

/// The blend of a sheen's brush ([`Canvas::sheen`], 2026-12-12 afternoon):
/// the places along it (0 to 1, from the further left of the fill's and the
/// band's left edges to the further right of their right edges) where the
/// light is clear or at its peak (`true`), in order; none where the band,
/// `half` either side of `mid`, misses the fill `left..right` (pixels).
fn sheen_stops(left: f32, right: f32, mid: f32, half: f32) -> Vec<(f32, bool)> {
    if half <= 0.0 || mid + half <= left || mid - half >= right {
        return Vec::new();
    }
    let (from, to) = ((mid - half).min(left), (mid + half).max(right));
    let along = |v: f32| ((v - from) / (to - from)).clamp(0.0, 1.0);
    let mut stops = vec![(0.0, false)];
    let rise = along(mid - half);
    if rise > 0.0 {
        stops.push((rise, false));
    }
    stops.push((along(mid), true));
    let fall = along(mid + half);
    if fall < 1.0 {
        stops.push((fall, false));
    }
    stops.push((1.0, false));
    stops
}

/// One line, centred up and down, cut with "..." where it does not fit.
pub(super) const LINE: DRAW_TEXT_FORMAT = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;

/// The fonts made, by face name, size in pixels and weight (the handle as a
/// number): made once each and kept for the life of the program (2026-12-11:
/// they were made and deleted at every frame, which a frame at 60 a second
/// cannot afford; 2026-12-10 before that, once for every text). The
/// launcher uses a few dozen.
static FONTS: Mutex<Vec<((&'static str, i32, i32), usize)>> = Mutex::new(Vec::new());

/// What a text measures, by its face, size and weight, the width it is
/// wrapped to ([`ONE_LINE`]: one line, its width), the DPI and the text's hash
/// (2026-12-11): the pages measure the same texts at every frame, to lay
/// themselves out before they draw, and asking GDI each time cost a frame
/// a good part of its time. Cleared whole when it grows past
/// [`MEASURED_MOST`] (the Console's lines come and go).
type MeasureKey = (Face, i32, i32, i32, u32, u64);
static MEASURED: LazyLock<Mutex<HashMap<MeasureKey, i32>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
const MEASURED_MOST: usize = 8192;
/// The width a one-line measure is kept under: no wrapped text's.
const ONE_LINE: i32 = i32::MIN;

/// The key of `text` measured in `face` at `size` and `weight`, wrapped to
/// `width` ([`ONE_LINE`]: one line).
fn measure_key(face: Face, text: &str, size: i32, weight: i32, width: i32) -> MeasureKey {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    (face, size, weight, width, DPI.load(Ordering::Relaxed), hasher.finish())
}

/// `text`'s measure under `key`, worked out by `measure` the first time.
fn measured(key: MeasureKey, measure: impl FnOnce() -> i32) -> i32 {
    if let Some(&known) = MEASURED.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return known;
    }
    let value = measure();
    let mut all = MEASURED.lock().unwrap_or_else(|e| e.into_inner());
    if all.len() >= MEASURED_MOST {
        all.clear();
    }
    all.insert(key, value);
    value
}

/// The shapes and text of one painting pass.
pub(super) struct Canvas {
    pub(super) graphics: *mut GpGraphics,
    pub(super) dc: HDC,
}

// (Not every primitive is used by every page: the kit's whole set.)
#[allow(dead_code)]
impl Canvas {
    /// A canvas on `dc`, with GDI+'s `graphics` made from it.
    pub(super) fn new(graphics: *mut GpGraphics, dc: HDC) -> Canvas {
        Canvas { graphics, dc }
    }

    /// The font of `face` at `size` (layout units) and `weight`, from the
    /// fonts kept ([`FONTS`]).
    fn font(&self, face: &'static str, size: i32, weight: i32) -> HFONT {
        let key = (face, px(size), weight);
        let mut fonts = FONTS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, font)) = fonts.iter().find(|(k, _)| *k == key) {
            return *font as HFONT;
        }
        // SAFETY: a font of ours, kept for the life of the program.
        let font = unsafe { CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, wide(face).as_ptr()) };
        fonts.push((key, font as usize));
        font
    }

    pub(super) fn path(&self, at: [i32; 4], radius: i32, f: impl FnOnce(*mut GpPath)) {
        let [x, y, w, h] = at.map(|v| px(v) as f32);
        let r = (px(radius) as f32).min(w / 2.0).min(h / 2.0);
        let mut path = null_mut();
        // SAFETY: a path of ours, closed, used and released.
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut path);
            if r <= 0.5 {
                let rect = RectF { X: x, Y: y, Width: w, Height: h };
                GdipAddPathRectangle(path, rect.X, rect.Y, rect.Width, rect.Height);
            } else {
                let d = r * 2.0;
                GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
                GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
                GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
                GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
                GdipClosePathFigure(path);
            }
            f(path);
            GdipDeletePath(path);
        }
    }

    pub(super) fn fill_rect_argb(&self, at: [i32; 4], argb: u32) {
        let [x, y, w, h] = at.map(|v| px(v) as f32);
        let mut brush = null_mut();
        // SAFETY: a brush of ours on a live canvas.
        unsafe {
            GdipCreateSolidFill(argb, &mut brush);
            GdipFillRectangle(self.graphics, brush.cast(), x, y, w, h);
            GdipDeleteBrush(brush.cast());
        }
    }

    pub(super) fn round_argb(&self, at: [i32; 4], radius: i32, argb: u32) {
        self.path(at, radius, |path| {
            let mut brush = null_mut();
            // SAFETY: a brush of ours on a live canvas.
            unsafe {
                GdipCreateSolidFill(argb, &mut brush);
                GdipFillPath(self.graphics, brush.cast(), path);
                GdipDeleteBrush(brush.cast());
            }
        });
    }

    pub(super) fn stroke_round_argb(&self, at: [i32; 4], radius: i32, width: f32, argb: u32) {
        self.path(at, radius, |path| {
            let mut pen = null_mut();
            // SAFETY: a pen of ours on a live canvas.
            unsafe {
                GdipCreatePen1(argb, width * DPI.load(Ordering::Relaxed) as f32 / 96.0, UnitPixel, &mut pen);
                GdipDrawPath(self.graphics, pen, path);
                GdipDeletePen(pen);
            }
        });
    }

    pub(super) fn line_argb(&self, x1: i32, y1: i32, x2: i32, y2: i32, width: f32, argb: u32) {
        let mut pen = null_mut();
        // SAFETY: a pen of ours on a live canvas.
        unsafe {
            GdipCreatePen1(argb, width * DPI.load(Ordering::Relaxed) as f32 / 96.0, UnitPixel, &mut pen);
            GdipDrawLine(self.graphics, pen, px(x1) as f32, px(y1) as f32, px(x2) as f32, px(y2) as f32);
            GdipDeletePen(pen);
        }
    }

    pub(super) fn gradient_h_argb(&self, at: [i32; 4], radius: i32, left: u32, right: u32) {
        self.path(at, radius, |path| {
            let [x, y, w, _] = at.map(|v| px(v) as f32);
            let (from, to) = (PointF { X: x - 0.5, Y: y }, PointF { X: x + w + 0.5, Y: y });
            let mut brush = null_mut();
            // SAFETY: a brush of ours on a live canvas.
            unsafe {
                GdipCreateLineBrush(&from, &to, left, right, WrapModeTileFlipXY, &mut brush);
                GdipFillPath(self.graphics, brush.cast(), path);
                GdipDeleteBrush(brush.cast());
            }
        });
    }

    pub(super) fn gradient_v_argb(&self, at: [i32; 4], top: u32, bottom: u32) {
        let [x, y, w, h] = at.map(|v| px(v) as f32);
        let (from, to) = (PointF { X: x, Y: y - 0.5 }, PointF { X: x, Y: y + h + 0.5 });
        let mut brush = null_mut();
        // SAFETY: a brush of ours on a live canvas.
        unsafe {
            GdipCreateLineBrush(&from, &to, top, bottom, WrapModeTileFlipXY, &mut brush);
            GdipFillRectangle(self.graphics, brush.cast(), x, y, w, h);
            GdipDeleteBrush(brush.cast());
        }
    }

    /// A soft glow: an ellipse of `center_argb` in the middle, fading to
    /// nothing at its edge.
    pub(super) fn radial_glow(&self, cx: i32, cy: i32, rx: i32, ry: i32, center_argb: u32) {
        let (cx, cy, rx, ry) = (px(cx) as f32, px(cy) as f32, px(rx) as f32, px(ry) as f32);
        let mut path = null_mut();
        let mut brush = null_mut();
        // SAFETY: path + path-gradient brush created, drawn, and deleted here.
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut path);
            GdipAddPathEllipse(path, cx - rx, cy - ry, rx * 2.0, ry * 2.0);
            if GdipCreatePathGradientFromPath(path, &mut brush) == Ok && !brush.is_null() {
                GdipSetPathGradientCenterColor(brush, center_argb);
                let surround = [center_argb & 0x00ff_ffff];
                let mut count = 1i32;
                GdipSetPathGradientSurroundColorsWithCount(brush, surround.as_ptr(), &mut count);
                GdipFillPath(self.graphics, brush.cast(), path);
                GdipDeleteBrush(brush.cast());
            }
            GdipDeletePath(path);
        }
    }

    /// A filled circle; `r` and its middle in layout units (halves allowed).
    pub(super) fn circle_f(&self, cx: f32, cy: f32, r: f32, argb: u32) {
        let scale = DPI.load(Ordering::Relaxed) as f32 / 96.0;
        let (cx, cy, r) = (cx * scale, cy * scale, r * scale);
        let mut brush = null_mut();
        // SAFETY: a brush of ours on a live canvas.
        unsafe {
            GdipCreateSolidFill(argb, &mut brush);
            GdipFillEllipse(self.graphics, brush.cast(), cx - r, cy - r, r * 2.0, r * 2.0);
            GdipDeleteBrush(brush.cast());
        }
    }

    pub(super) fn circle_argb(&self, cx: i32, cy: i32, r: i32, argb: u32) {
        self.circle_f(cx as f32, cy as f32, r as f32, argb);
    }

    /// A circle's outline.
    pub(super) fn ring_f(&self, cx: f32, cy: f32, r: f32, width: f32, argb: u32) {
        let scale = DPI.load(Ordering::Relaxed) as f32 / 96.0;
        let (cx, cy, r) = (cx * scale, cy * scale, r * scale);
        let mut pen = null_mut();
        // SAFETY: a pen of ours on a live canvas.
        unsafe {
            GdipCreatePen1(argb, width * scale, UnitPixel, &mut pen);
            GdipDrawEllipse(self.graphics, pen, cx - r, cy - r, r * 2.0, r * 2.0);
            GdipDeletePen(pen);
        }
    }

    pub(super) fn triangle_argb(&self, pts: [(f32, f32); 3], argb: u32) {
        let scale = DPI.load(Ordering::Relaxed) as f32 / 96.0;
        let poly = pts.map(|(x, y)| PointF { X: x * scale, Y: y * scale });
        let mut brush = null_mut();
        // SAFETY: 3-point polygon on a live canvas.
        unsafe {
            GdipCreateSolidFill(argb, &mut brush);
            GdipFillPolygon(self.graphics, brush.cast(), poly.as_ptr(), 3, FillModeAlternate);
            GdipDeleteBrush(brush.cast());
        }
    }

    /// The picture `bitmap` in `at`, from a copy made once at that size in
    /// pixels ([`scaled`]): the logo is 1024 pixels wide, and making it
    /// small with GDI+'s best filter took about 11 ms at every paint, a
    /// third of a paint (2026-12-10, the launcher rework's polish). Where no
    /// copy can be made, the picture is drawn from itself as before.
    pub(super) fn image(&self, bitmap: usize, at: [i32; 4]) {
        if bitmap == 0 {
            return;
        }
        let [x, y, w, h] = at.map(px);
        if w <= 0 || h <= 0 {
            return;
        }
        // (Held while drawing: a GDI+ picture is drawn by one thread at a
        // time, and the tests paint on several.)
        let mut made = SCALED.lock().unwrap_or_else(|e| e.into_inner());
        let copy = made.of(bitmap, w, h);
        // SAFETY: a process-lifetime GpBitmap, or a copy of it the cache
        // keeps while it is held, drawn onto a live GpGraphics.
        unsafe {
            GdipDrawImageRectI(self.graphics, (if copy == 0 { bitmap } else { copy }) as *mut GpImage, x, y, w, h);
        }
    }

    /// The picture `bitmap` `scale` times the size of `at`, about `at`'s
    /// middle, placed and sized at fractions of a pixel, from one copy made
    /// at the most it grows to (`most`, at least `scale`) and drawn smaller
    /// with a smooth filter (2026-12-12 afternoon, the user: "the logo is
    /// breathing in like 5 fps make it smoother": the fish's breath, which
    /// went in whole layout units through [`Canvas::image`], about ten steps
    /// a breath, each new size a new copy).
    pub(super) fn image_breathing(&self, bitmap: usize, at: [i32; 4], scale: f32, most: f32) {
        if bitmap == 0 {
            return;
        }
        let [x, y, w, h] = at.map(px);
        let most = most.max(scale).max(1e-3);
        let (copy_w, copy_h) = ((w as f32 * most).ceil() as i32, (h as f32 * most).ceil() as i32);
        if w <= 0 || h <= 0 || copy_w <= 0 || copy_h <= 0 {
            return;
        }
        let (dw, dh) = (w as f32 * scale, h as f32 * scale);
        let (dx, dy) = (x as f32 + (w as f32 - dw) / 2.0, y as f32 + (h as f32 - dh) / 2.0);
        // (Held while drawing, as in `image`.)
        let mut made = SCALED.lock().unwrap_or_else(|e| e.into_inner());
        let copy = made.of(bitmap, copy_w, copy_h);
        // SAFETY: as in `image`; the graphics' filter and pixel offset are
        // read and given back around the one picture.
        unsafe {
            let (mut filter, mut offset) = (InterpolationModeHighQualityBicubic, PixelOffsetModeDefault);
            GdipGetInterpolationMode(self.graphics, &mut filter);
            GdipGetPixelOffsetMode(self.graphics, &mut offset);
            // A smooth filter that is cheap at every frame (the copy is at
            // most a few percent larger than drawn), and pixels' middles where
            // GDI+'s best quality has them, so a fraction of a pixel shows.
            GdipSetInterpolationMode(self.graphics, InterpolationModeHighQualityBilinear);
            GdipSetPixelOffsetMode(self.graphics, PixelOffsetModeHighQuality);
            GdipDrawImageRect(self.graphics, (if copy == 0 { bitmap } else { copy }) as *mut GpImage, dx, dy, dw, dh);
            GdipSetInterpolationMode(self.graphics, filter);
            GdipSetPixelOffsetMode(self.graphics, offset);
        }
    }

    /// A progress bar's sheen (2026-12-12 afternoon, the user: "the white
    /// dash ... is laggy and out of the bar length, make it smoother and in
    /// the bar length"): a band of light `band` wide (layout units) with its
    /// middle at `middle` (layout units, fractions allowed), `peak` at its
    /// middle and clear at both its edges, painted only inside `fill`'s
    /// rounded shape (`radius`), with its edges smoothed as every shape's
    /// are; nothing of it shows past the bar's filled part.
    pub(super) fn sheen(&self, fill: [i32; 4], radius: i32, middle: f32, band: f32, peak: u32) {
        let scale = DPI.load(Ordering::Relaxed) as f32 / 96.0;
        let [x, y, w, _] = fill.map(|v| px(v) as f32);
        let (mid, half) = (middle * scale, (band * scale / 2.0).max(0.5));
        let stops = sheen_stops(x, x + w, mid, half);
        if stops.is_empty() {
            return;
        }
        // The brush runs across the band and the fill both, clear wherever
        // the band is not.
        let (from, to) = ((mid - half).min(x), (mid + half).max(x + w));
        let clear = peak & 0x00ff_ffff;
        let colours: Vec<u32> = stops.iter().map(|&(_, lit)| if lit { peak } else { clear }).collect();
        let places: Vec<f32> = stops.iter().map(|&(at, _)| at).collect();
        self.path(fill, radius, |path| {
            let (a, b) = (PointF { X: from, Y: y }, PointF { X: to, Y: y });
            let mut brush = null_mut();
            // SAFETY: a brush of ours on a live canvas, its blend from
            // arrays as long as the count given.
            unsafe {
                if GdipCreateLineBrush(&a, &b, clear, clear, WrapModeTile, &mut brush) == Ok && !brush.is_null() {
                    GdipSetLinePresetBlend(brush, colours.as_ptr(), places.as_ptr(), colours.len() as i32);
                    GdipFillPath(self.graphics, brush.cast(), path);
                    GdipDeleteBrush(brush.cast());
                }
            }
        });
    }

    /// Body text, in Segoe UI.
    pub(super) fn text(&self, text: &str, at: [i32; 4], size: i32, weight: i32, rgb: u32, format: DRAW_TEXT_FORMAT) {
        self.text_in(Face::Body, text, at, size, weight, rgb, format);
    }

    /// The name or PLAY, in Bahnschrift.
    pub(super) fn heading(&self, text: &str, at: [i32; 4], size: i32, rgb: u32, format: DRAW_TEXT_FORMAT) {
        self.text_in(Face::Heading, text, at, size, 600, rgb, format);
    }

    /// Monospace text (the Console page's lines, a path).
    pub(super) fn mono(&self, text: &str, at: [i32; 4], size: i32, rgb: u32, format: DRAW_TEXT_FORMAT) {
        self.text_in(Face::Mono, text, at, size, 400, rgb, format);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn text_in(&self, face: Face, text: &str, at: [i32; 4], size: i32, weight: i32, rgb: u32, format: DRAW_TEXT_FORMAT) {
        if text.is_empty() {
            return;
        }
        let [x, y, w, h] = at.map(px);
        let mut rect = RECT { left: x, top: y, right: x + w, bottom: y + h };
        let mut line = wide(text);
        line.pop();
        // SAFETY: a font of ours, restored; `line` has `line.len()` UTF-16 units.
        unsafe {
            let old = SelectObject(self.dc, self.font(face.name(), size, weight));
            SetTextColor(self.dc, colour(rgb));
            DrawTextW(self.dc, line.as_mut_ptr(), line.len() as i32, &mut rect, format | DT_NOPREFIX);
            SelectObject(self.dc, old);
        }
    }

    /// The height (layout units) of body `text` wrapped to `width`.
    pub(super) fn text_height(&self, text: &str, width: i32, size: i32, weight: i32) -> i32 {
        self.height_in(Face::Body, text, width, size, weight)
    }

    /// The height (layout units) of `text` in `face` wrapped to `width`.
    /// Measured once and kept ([`MEASURED`], 2026-12-11).
    pub(super) fn height_in(&self, face: Face, text: &str, width: i32, size: i32, weight: i32) -> i32 {
        if text.is_empty() {
            return 0;
        }
        measured(measure_key(face, text, size, weight, width), || {
            let mut rect = RECT { left: 0, top: 0, right: px(width), bottom: 0 };
            let mut line = wide(text);
            line.pop();
            // SAFETY: as in `text_in`; DT_CALCRECT only measures.
            let device = unsafe {
                let old = SelectObject(self.dc, self.font(face.name(), size, weight));
                DrawTextW(self.dc, line.as_mut_ptr(), line.len() as i32, &mut rect, DT_WORDBREAK | DT_CALCRECT | DT_NOPREFIX);
                SelectObject(self.dc, old);
                rect.bottom - rect.top
            };
            let dpi = DPI.load(Ordering::Relaxed).max(1) as i32;
            (device * 96 + dpi - 1) / dpi
        })
    }

    /// The width (layout units) of one line of `text` in `face`. Measured
    /// once and kept ([`MEASURED`], 2026-12-11).
    pub(super) fn width_in(&self, face: Face, text: &str, size: i32, weight: i32) -> i32 {
        if text.is_empty() {
            return 0;
        }
        measured(measure_key(face, text, size, weight, ONE_LINE), || {
            let mut line = wide(text);
            line.pop();
            let mut size_out = SIZE::default();
            // SAFETY: as in `text_in`; only measures.
            unsafe {
                let old = SelectObject(self.dc, self.font(face.name(), size, weight));
                GetTextExtentPoint32W(self.dc, line.as_ptr(), line.len() as i32, &mut size_out);
                SelectObject(self.dc, old);
            }
            let dpi = DPI.load(Ordering::Relaxed).max(1) as i32;
            (size_out.cx * 96 + dpi - 1) / dpi
        })
    }

    /// The width (layout units) of one line of body `text`.
    pub(super) fn text_width(&self, text: &str, size: i32, weight: i32) -> i32 {
        self.width_in(Face::Body, text, size, weight)
    }

    /// Everything drawn from now on stays inside `at` (shapes and text
    /// both: GDI+ and GDI draw on the same device context, and each has its
    /// own clip), until [`Canvas::unclip`].
    pub(super) fn clip(&self, at: [i32; 4]) {
        let [x, y, w, h] = at.map(px);
        // SAFETY: a live canvas; the device context's state is saved and
        // given back by `unclip`.
        unsafe {
            GdipSetClipRectI(self.graphics, x, y, w, h, CombineModeReplace);
            SaveDC(self.dc);
            IntersectClipRect(self.dc, x, y, x + w, y + h);
        }
    }

    /// Ends [`Canvas::clip`].
    pub(super) fn unclip(&self) {
        // SAFETY: as in `clip`.
        unsafe {
            GdipResetClip(self.graphics);
            RestoreDC(self.dc, -1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sheen's light stays inside the bar (2026-12-12 afternoon, the user:
    /// "out of the bar length"): its blend runs from 0 to 1 in order, clear
    /// at both ends, lit once, and there is none where the band is off the
    /// filled part.
    #[test]
    fn a_sheen_is_lit_once_inside_the_bar_and_clear_at_its_ends() {
        let (left, right) = (100.0, 500.0);
        for mid in [80.0, 100.0, 130.0, 300.0, 480.0, 500.0, 520.0] {
            let stops = sheen_stops(left, right, mid, 28.0);
            assert!(!stops.is_empty(), "{mid}");
            assert_eq!(stops.first(), Some(&(0.0, false)), "{mid}");
            assert_eq!(stops.last(), Some(&(1.0, false)), "{mid}");
            assert!(stops.windows(2).all(|p| p[0].0 < p[1].0), "{mid}: {stops:?}");
            assert_eq!(stops.iter().filter(|s| s.1).count(), 1, "{mid}");
        }
        // The band wholly before or after the filled part: nothing.
        assert!(sheen_stops(left, right, 60.0, 28.0).is_empty());
        assert!(sheen_stops(left, right, 540.0, 28.0).is_empty());
        // In the middle, the peak sits where the band's middle is.
        let stops = sheen_stops(left, right, 300.0, 28.0);
        let peak = stops.iter().find(|s| s.1).unwrap().0;
        assert!((peak - 0.5).abs() < 1e-6, "{peak}");
    }
}