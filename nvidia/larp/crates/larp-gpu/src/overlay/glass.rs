//! The overlay's panels in Mudskipper's look (`mudskipper_gpu::overlay::ui`:
//! `hud`, `specs`, `rec_mark`; written fresh for larp): dark violet glass
//! with a thin light edge and round corners, a proportional face, the frame
//! rate large in teal, amber or red over a rose graph of the last ten
//! seconds' frames. Painted with GDI into RGBA and blended over the frame
//! (`super::show_painted_in_corner`, `_at_top`, `_at_right`), at
//! Mudskipper's measures for 1080 lines scaled with the output's height.
//!
//! The canvas starts clear (alpha [`CLEAR`]); GDI's letters leave the alpha
//! of what they touch at 0, which [`Canvas::finish`] makes solid, so the
//! panels' round corners stay see-through.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;

use super::Painter;
use super::perf::Numbers;

type Rgb = (u8, u8, u8);

/// Mudskipper's `HUD_BG`, `BORDER_CRISP`, `PANEL_INNER` and text colours.
const GLASS: Rgb = (22, 13, 36);
const GLASS_A: f32 = 224.0 / 255.0;
const EDGE_A: f32 = 44.0 / 255.0;
const WHITE: Rgb = (255, 255, 255);
const INNER: Rgb = (14, 8, 24);
const INNER_A: f32 = 142.0 / 255.0;
const TEXT: Rgb = (246, 242, 250);
const SUBTEXT: Rgb = (208, 196, 222);
const DIM: Rgb = (176, 162, 194);
const ROSE: Rgb = (246, 138, 178);
const ROSE_BRIGHT: Rgb = (255, 114, 168);
const TEAL: Rgb = (68, 218, 202);
const AMBER: Rgb = (255, 198, 96);
const BAD: Rgb = (255, 102, 128);
const REC: Rgb = (255, 70, 70);

const FACE: &str = "Segoe UI";
const REGULAR: i32 = 400;
const SEMIBOLD: i32 = 600;

/// The seconds of frames the graph shows (Mudskipper's `GRAPH_SECONDS`).
pub(crate) const GRAPH_SECONDS: f32 = 10.0;

/// Mudskipper's measures (for 1080 lines) to the output's.
fn scale_for(height: u32) -> f32 {
    (height as f32 / 1080.0).clamp(0.5, 4.0)
}

/// How far the panels stand in from the output's edges.
pub(crate) fn inset_for(height: u32) -> u32 {
    (16.0 * scale_for(height)).round() as u32
}

/// Good, so so, bad: for frames a second (Mudskipper's `fps_color`).
fn fps_colour(fps: f32) -> Rgb {
    if fps >= 28.0 {
        TEAL
    } else if fps >= 18.0 {
        AMBER
    } else {
        BAD
    }
}

/// For a frame time in milliseconds.
fn frame_colour(ms: f32) -> Rgb {
    if ms <= 38.0 {
        TEAL
    } else if ms <= 72.0 {
        AMBER
    } else {
        BAD
    }
}

/// For a share that is worse as it grows: warn and bad from.
fn share_colour(pct: f64, warn: f64, bad: f64) -> Rgb {
    if pct >= bad {
        BAD
    } else if pct >= warn {
        AMBER
    } else {
        TEXT
    }
}

/// A font's height in pixels.
fn px(v: f32) -> u32 {
    (v.round() as u32).max(6)
}

/// The stats panel (F3) for the numbers of a refresh and its graph's frames
/// (seconds ago and milliseconds, oldest first).
pub(crate) fn hud(n: Numbers, frames: Vec<(f32, f32)>) -> Painter {
    Arc::new(move |_, h| paint_hud(&n, &frames, scale_for(h)))
}

/// The pipelines' progress at the top: its title, how many are made of how many.
pub(crate) fn progress(title: String, made: u64, of: u64) -> Painter {
    Arc::new(move |_, h| paint_progress(&title, made, of, scale_for(h)))
}

/// One line of the system's specs: a name and its load in percent, coloured
/// from `warn` and `bad` on.
pub(crate) struct Load {
    pub name: String,
    pub pct: Option<f32>,
    pub warn: f64,
    pub bad: f64,
}

/// The top right corner: the recording's mark (its clock and marks) and
/// the system's specs, either or both.
pub(crate) fn right(rec: Option<(String, u32)>, loads: Vec<Load>) -> Painter {
    let loads = Arc::new(loads);
    Arc::new(move |_, h| paint_right(rec.as_ref(), &loads, scale_for(h)))
}

/// A glass panel over the box.
fn glass(c: &mut Canvas, (x0, y0, x1, y1): (f32, f32, f32, f32), s: f32) {
    let r = 6.0 * s;
    c.rounded((x0, y0, x1, y1), r, GLASS, GLASS_A);
    c.rounded_edge((x0, y0, x1, y1), r, s.max(1.0), WHITE, EDGE_A);
}

fn paint_hud(n: &Numbers, frames: &[(f32, f32)], s: f32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    let (mx, my, iw) = (12.0 * s, 10.0 * s, 214.0 * s);
    let (header, graph_h, gap, row_h) = (36.0 * s, 34.0 * s, 3.0 * s, 18.5 * s);
    let mut rows: Vec<(&str, String, Rgb)> = Vec::new();
    if let Some(busy) = n.gpu_busy {
        rows.push(("GPU busy", format!("{busy:.0}%"), share_colour(f64::from(busy), 90.0, 99.0)));
    }
    if let Some([used, _, budget]) = n.vram_gb {
        let pct = used * 100.0 / budget.max(0.001);
        rows.push(("VRAM", format!("{used:.1} / {budget:.1} GB · {pct:.0}%"), share_colour(pct, 90.0, 100.0)));
    }
    if n.making > 0 || n.queued > 0 {
        let v = if n.queued > 0 { format!("{} compiling · {} queued", n.making, n.queued) } else { format!("{} compiling", n.making) };
        rows.push(("Pipelines", v, AMBER));
    }
    let ih = header + gap + graph_h + if rows.is_empty() { 0.0 } else { gap + rows.len() as f32 * row_h };
    let (w, h) = ((iw + 2.0 * mx).ceil() as u32, (ih + 2.0 * my).ceil() as u32);
    let mut c = Canvas::new(w, h)?;
    glass(&mut c, (0.0, 0.0, w as f32, h as f32), s);
    let (x0, y0, right) = (mx, my, mx + iw);
    // The rate shown (with frame generation, its frames too), and the
    // title's own beneath "FPS" then.
    let shown = n.shown_fps.or(n.fps);
    let real = n.shown_fps.and(n.fps);
    let big_font = (px(29.0 * s), SEMIBOLD);
    let big = shown.map_or_else(|| "-".to_owned(), |f| format!("{f:.0}"));
    c.text(x0, y0 + 18.0 * s, &big, big_font, shown.map_or(DIM, fps_colour));
    let lx = x0 + c.width(&big, big_font) + 6.0 * s;
    c.text(lx, y0 + if real.is_some() { 12.0 } else { 20.0 } * s, "FPS", (px(10.0 * s), SEMIBOLD), ROSE);
    if let Some(real) = real {
        c.text(lx, y0 + 25.0 * s, &format!("{real:.0} real"), (px(9.5 * s), REGULAR), DIM);
    }
    if let Some(ms) = n.frame_ms {
        c.text_right(right, y0 + 11.0 * s, &format!("{ms:.1} ms"), (px(13.0 * s), REGULAR), TEXT);
    }
    let lows = match (n.low_1_ms, n.longest_ms) {
        (Some(l), Some(m)) => format!("1% {l:.0} · max {m:.0}"),
        (None, Some(m)) => format!("max {m:.0}"),
        _ => String::new(),
    };
    if !lows.is_empty() {
        c.text_right(right, y0 + 26.0 * s, &lows, (px(10.0 * s), REGULAR), DIM);
    }
    let gy = y0 + header + gap;
    graph(&mut c, (x0, gy, right, gy + graph_h), frames, s);
    let row_font = (px(11.5 * s), REGULAR);
    let mut y = gy + graph_h + gap;
    for (key, value, colour) in &rows {
        let mid = y + row_h / 2.0;
        c.text(x0, mid, key, row_font, DIM);
        c.text_right(right, mid, value, row_font, *colour);
        y += row_h;
    }
    Some((w, h, c.finish()))
}

/// The frame times as a line with a fading fill under it, guides at 60, 30
/// and 15 frames a second, and the frames slower than 72 ms marked
/// (Mudskipper's `graph`).
fn graph(c: &mut Canvas, (x0, y0, x1, y1): (f32, f32, f32, f32), frames: &[(f32, f32)], s: f32) {
    c.rounded((x0, y0, x1, y1), 2.0 * s, INNER, INNER_A);
    c.rounded_edge((x0, y0, x1, y1), 2.0 * s, s.max(1.0), WHITE, 24.0 / 255.0);
    let peak = frames.iter().map(|f| f.1).fold(40.0f32, f32::max).min(250.0);
    let top = [50.0f32, 100.0, 133.0, 200.0, 250.0].into_iter().find(|t| peak <= *t).unwrap_or(250.0);
    let pad = 4.0 * s;
    let y = |ms: f32| y1 - pad - (ms / top).clamp(0.0, 1.0) * (y1 - y0 - 2.0 * pad);
    let x = |age: f32| x1 - 3.0 * s - age / GRAPH_SECONDS * (x1 - x0 - 6.0 * s);
    let t = s.max(1.0) / 2.0;
    for ms in [16.7f32, 33.3, 66.7] {
        if ms < top {
            let at = y(ms);
            c.rect((x0 + pad, at - t, x1 - pad, at + t), WHITE, 26.0 / 255.0);
        }
    }
    let points: Vec<(f32, f32)> =
        frames.iter().filter(|f| f.0 <= GRAPH_SECONDS).map(|&(age, ms)| (x(age), y(ms))).collect();
    if points.len() >= 2 {
        let base = y1 - 2.0 * s;
        let (w, h) = (c.w, c.h);
        let px = c.px();
        let mut k = 0;
        let last = points[points.len() - 1].0;
        for xi in (points[0].0.ceil() as i32).max(0)..=(last.floor() as i32).min(w - 1) {
            let xf = xi as f32 + 0.5;
            while k + 2 < points.len() && points[k + 1].0 < xf {
                k += 1;
            }
            let (a, b) = (points[k], points[k + 1]);
            let f = if b.0 > a.0 { ((xf - a.0) / (b.0 - a.0)).clamp(0.0, 1.0) } else { 0.0 };
            let ly = a.1 + (b.1 - a.1) * f;
            for yi in (ly.floor() as i32).max(0)..(base.ceil() as i32).min(h) {
                let fade = ((base - (yi as f32 + 0.5)) / (base - ly).max(1.0)).clamp(0.0, 1.0);
                Canvas::put(px, w, h, xi, yi, ROSE_BRIGHT, 0.32 * fade);
            }
        }
        for pair in points.windows(2) {
            c.line(pair[0], pair[1], 1.6 * s, ROSE);
        }
    }
    for &(age, ms) in frames.iter().filter(|f| f.0 <= GRAPH_SECONDS && f.1 > 72.0) {
        c.disc(x(age), y(ms), 2.4 * s, frame_colour(ms));
    }
}

fn paint_progress(title: &str, made: u64, of: u64, s: f32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    let (mx, my, iw, ih) = (12.0 * s, 8.0 * s, 300.0 * s, 28.0 * s);
    let (w, h) = ((iw + 2.0 * mx).ceil() as u32, (ih + 2.0 * my).ceil() as u32);
    let mut c = Canvas::new(w, h)?;
    glass(&mut c, (0.0, 0.0, w as f32, h as f32), s);
    let font = (px(13.0 * s), REGULAR);
    let (x0, y0, right) = (mx, my, mx + iw);
    c.text(x0, y0 + 9.0 * s, title, font, SUBTEXT);
    c.text_right(right, y0 + 9.0 * s, &format!("{made} / {of}"), font, TEXT);
    let (by, bh) = (y0 + 21.0 * s, 4.0 * s);
    c.capsule((x0, by, right, by + bh), WHITE, 34.0 / 255.0);
    let share = if of == 0 { 1.0 } else { (made as f32 / of as f32).clamp(0.0, 1.0) };
    if share > 0.0 {
        c.capsule((x0, by, x0 + (iw * share).max(bh), by + bh), ROSE_BRIGHT, 1.0);
    }
    Some((w, h, c.finish()))
}

fn paint_right(rec: Option<&(String, u32)>, loads: &[Load], s: f32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    let rec_font = (px(18.0 * s), SEMIBOLD);
    let marks_font = (px(13.0 * s), REGULAR);
    let line_font = (px(15.0 * s), SEMIBOLD);
    let (mx, my, gap, row_h) = (12.0 * s, 8.0 * s, 8.0 * s, 23.0 * s);
    let pct = |l: &Load| l.pct.map_or_else(|| "(-)".to_owned(), |p| format!("({:.0}%)", p.clamp(0.0, 100.0)));
    // Measured first, on a canvas of a pixel.
    let mut m = Canvas::new(1, 1)?;
    let rec_text = rec.map(|(clock, marks)| {
        let marks = if *marks > 0 { format!("{marks} marked (F4)") } else { String::new() };
        (format!("● {clock}"), marks)
    });
    let rec_w = rec_text.as_ref().map(|(t, marks)| {
        let mw = if marks.is_empty() { 0.0 } else { m.width(marks, marks_font) + 10.0 * s };
        m.width(t, rec_font) + mw + 2.0 * mx
    });
    let names = loads.iter().map(|l| m.width(&l.name, line_font)).fold(0.0f32, f32::max);
    let pcts = loads.iter().map(|l| m.width(&pct(l), line_font)).fold(0.0f32, f32::max);
    let specs_w = (!loads.is_empty()).then(|| names + 10.0 * s + pcts + 2.0 * mx);
    drop(m);
    let rec_h = 40.0 * s;
    let specs_h = loads.len() as f32 * row_h - 3.0 * s + 2.0 * my;
    let w = rec_w.unwrap_or(0.0).max(specs_w.unwrap_or(0.0)).ceil();
    let h = match (rec_w, specs_w) {
        (Some(_), Some(_)) => rec_h + gap + specs_h,
        (Some(_), None) => rec_h,
        (None, Some(_)) => specs_h,
        (None, None) => return None,
    }
    .ceil();
    let mut c = Canvas::new(w as u32, h as u32)?;
    let mut y = 0.0;
    if let (Some((text, marks)), Some(rw)) = (&rec_text, rec_w) {
        let x0 = w - rw;
        glass(&mut c, (x0, 0.0, w, rec_h), s);
        c.text(x0 + mx, rec_h / 2.0, text, rec_font, REC);
        if !marks.is_empty() {
            c.text_right(w - mx, rec_h / 2.0, marks, marks_font, DIM);
        }
        y = rec_h + gap;
    }
    if let Some(sw) = specs_w {
        let x0 = w - sw;
        glass(&mut c, (x0, y, w, y + specs_h), s);
        let mut row = y + my;
        for l in loads {
            let mid = row + (row_h - 3.0 * s) / 2.0;
            let colour = l.pct.map_or(DIM, |p| share_colour(f64::from(p), l.warn, l.bad));
            c.text(x0 + mx, mid, &l.name, line_font, SUBTEXT);
            c.text_right(w - mx, mid, &pct(l), line_font, colour);
            row += row_h;
        }
    }
    Some((w as u32, h as u32, c.finish()))
}

/// A processor's name without its maker's words (Mudskipper's `short_cpu`).
pub(crate) fn short_cpu(name: &str) -> String {
    let name = name.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    let name = name.split(" @ ").next().unwrap_or(&name);
    let words: Vec<&str> =
        name.split_whitespace().filter(|w| !matches!(*w, "Intel" | "Core" | "AMD" | "CPU" | "Processor")).collect();
    let end = words.iter().position(|w| matches!(*w, "w/" | "with")).unwrap_or(words.len());
    let short = words[..end].join(" ");
    if short.is_empty() { name.trim().to_owned() } else { short }
}

/// A graphics card's name without its maker's words (Mudskipper's `short_gpu`).
pub(crate) fn short_gpu(name: &str) -> String {
    let name = name.replace("(R)", "").replace("(TM)", "");
    let words: Vec<&str> = name
        .split_whitespace()
        .filter(|w| !matches!(*w, "AMD" | "Radeon" | "NVIDIA" | "GeForce" | "Intel" | "Graphics"))
        .collect();
    let short = words.join(" ");
    if short.is_empty() { name.trim().to_owned() } else { short }
}

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_pels_per_meter: i32,
    y_pels_per_meter: i32,
    clr_used: u32,
    clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}

#[repr(C)]
struct GdiSize {
    cx: i32,
    cy: i32,
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn DeleteDC(hdc: *mut c_void) -> i32;
    fn CreateDIBSection(
        hdc: *mut c_void,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut c_void,
        section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    fn SelectObject(hdc: *mut c_void, object: *mut c_void) -> *mut c_void;
    fn DeleteObject(object: *mut c_void) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn CreateFontW(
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
    fn SetBkMode(hdc: *mut c_void, mode: i32) -> i32;
    fn SetTextColor(hdc: *mut c_void, color: u32) -> u32;
    fn TextOutW(hdc: *mut c_void, x: i32, y: i32, text: *const u16, count: i32) -> i32;
    fn GetTextExtentPoint32W(hdc: *mut c_void, text: *const u16, count: i32, size: *mut GdiSize) -> i32;
    fn GdiFlush() -> i32;
}

const TRANSPARENT: i32 = 1;
const ANTIALIASED_QUALITY: u32 = 4;
const DEFAULT_CHARSET: u32 = 1;

/// The alpha of a pixel nothing was painted on.
const CLEAR: u8 = 1;

type Font = (u32, i32);

/// A DIB section to paint on: shapes into its pixels, text with GDI.
struct Canvas {
    dc: *mut c_void,
    bitmap: *mut c_void,
    old: *mut c_void,
    bits: *mut u8,
    w: i32,
    h: i32,
    fonts: HashMap<Font, *mut c_void>,
}

impl Canvas {
    fn new(w: u32, h: u32) -> Option<Canvas> {
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            return None;
        }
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
        let mut c = unsafe {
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
            Canvas { dc, bitmap, old, bits: bits.cast(), w: w as i32, h: h as i32, fonts: HashMap::new() }
        };
        for p in c.px().chunks_exact_mut(4) {
            p.copy_from_slice(&[0, 0, 0, CLEAR]);
        }
        Some(c)
    }

    fn px(&mut self) -> &mut [u8] {
        // SAFETY: the DIB section's pixels, 4 bytes each, ours while the
        // canvas lives; GDI's drawing so far is finished first.
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize)
        }
    }

    fn font(&mut self, (px, weight): Font) -> *mut c_void {
        *self.fonts.entry((px, weight)).or_insert_with(|| {
            let name: Vec<u16> = FACE.encode_utf16().chain([0]).collect();
            // SAFETY: a font of our own, deleted in `drop`.
            unsafe { CreateFontW(-(px as i32), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, 0, 0, ANTIALIASED_QUALITY, 0, name.as_ptr()) }
        })
    }

    fn width(&mut self, text: &str, font: Font) -> f32 {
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

    /// Text at `x` with the middle of its capitals and figures at `mid`.
    fn text(&mut self, x: f32, mid: f32, text: &str, font: Font, (r, g, b): Rgb) {
        let f = self.font(font);
        let wide: Vec<u16> = text.encode_utf16().collect();
        // Segoe UI: the cell's top is 1.08 of the height above the
        // baseline, capitals 0.70 high.
        let top = mid - font.0 as f32 * 0.73;
        // SAFETY: our DC and font; the text is ours.
        unsafe {
            SelectObject(self.dc, f);
            SetTextColor(self.dc, u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16);
            TextOutW(self.dc, x.round() as i32, top.round() as i32, wide.as_ptr(), wide.len() as i32);
        }
    }

    fn text_right(&mut self, right: f32, mid: f32, text: &str, font: Font, rgb: Rgb) {
        let w = self.width(text, font);
        self.text(right - w, mid, text, font, rgb);
    }

    /// `rgb` over pixel `(x, y)` by `a`, the pixel as solid as both together.
    fn put(px: &mut [u8], w: i32, h: i32, x: i32, y: i32, (r, g, b): Rgb, a: f32) {
        if x < 0 || y < 0 || x >= w || y >= h || a <= 0.0 {
            return;
        }
        let a = a.min(1.0);
        let i = (y * w + x) as usize * 4;
        let p = &mut px[i..i + 4];
        let old = match p[3] {
            CLEAR => 0.0,
            0 => 1.0,
            v => f32::from(v) / 255.0,
        };
        let out = a + old * (1.0 - a);
        let (keep, take) = (old * (1.0 - a) / out, a / out);
        let blend = |was: u8, new: u8| (f32::from(was) * keep + f32::from(new) * take).round().clamp(0.0, 255.0) as u8;
        p[0] = blend(p[0], b);
        p[1] = blend(p[1], g);
        p[2] = blend(p[2], r);
        p[3] = (out * 255.0).round().clamp(2.0, 255.0) as u8;
    }

    fn rect(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), rgb: Rgb, a: f32) {
        let (w, h) = (self.w, self.h);
        let px = self.px();
        for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(h) {
            let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
            for x in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(w) {
                let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
                Self::put(px, w, h, x, y, rgb, a * cx * cy);
            }
        }
    }

    /// A shape by its signed distance (negative inside) over its box,
    /// smoothed at the edge.
    fn shape(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), rgb: Rgb, a: f32, d: impl Fn(f32, f32) -> f32) {
        let (w, h) = (self.w, self.h);
        let px = self.px();
        for y in (y0.floor() as i32 - 1).max(0)..(y1.ceil() as i32 + 1).min(h) {
            for x in (x0.floor() as i32 - 1).max(0)..(x1.ceil() as i32 + 1).min(w) {
                let cover = (0.5 - d(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if cover > 0.0 {
                    Self::put(px, w, h, x, y, rgb, a * cover);
                }
            }
        }
    }

    /// The distance to a box with round corners of radius `r`.
    fn box_distance((x0, y0, x1, y1): (f32, f32, f32, f32), r: f32) -> impl Fn(f32, f32) -> f32 {
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let r = r.min((x1 - x0) / 2.0).min((y1 - y0) / 2.0).max(0.0);
        let (hx, hy) = ((x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r);
        move |x, y| {
            let (qx, qy) = ((x - cx).abs() - hx, (y - cy).abs() - hy);
            (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
        }
    }

    fn rounded(&mut self, b: (f32, f32, f32, f32), r: f32, rgb: Rgb, a: f32) {
        let d = Self::box_distance(b, r);
        self.shape(b, rgb, a, d);
    }

    /// A line `t` wide along the inside of a box with round corners.
    fn rounded_edge(&mut self, b: (f32, f32, f32, f32), r: f32, t: f32, rgb: Rgb, a: f32) {
        let d = Self::box_distance(b, r);
        self.shape(b, rgb, a, move |x, y| (d(x, y) + t / 2.0).abs() - t / 2.0);
    }

    fn capsule(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), rgb: Rgb, a: f32) {
        self.rounded((x0, y0, x1, y1), (y1 - y0) / 2.0, rgb, a);
    }

    fn disc(&mut self, cx: f32, cy: f32, r: f32, rgb: Rgb) {
        self.shape((cx - r, cy - r, cx + r, cy + r), rgb, 1.0, |x, y| ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r);
    }

    fn line(&mut self, (ax, ay): (f32, f32), (bx, by): (f32, f32), t: f32, rgb: Rgb) {
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let r = t / 2.0;
        let b = (ax.min(bx) - r, ay.min(by) - r, ax.max(bx) + r, ay.max(by) + r);
        self.shape(b, rgb, 1.0, |x, y| {
            let s = (((x - ax) * dx + (y - ay) * dy) / len2).clamp(0.0, 1.0);
            ((x - ax - s * dx).powi(2) + (y - ay - s * dy).powi(2)).sqrt() - r
        });
    }

    /// The picture as RGBA: GDI's letters (alpha left at 0) solid, what
    /// nothing was painted on clear.
    fn finish(mut self) -> Vec<[u8; 4]> {
        self.px()
            .chunks_exact(4)
            .map(|p| match p[3] {
                0 => [p[2], p[1], p[0], 255],
                CLEAR => [0, 0, 0, 0],
                a => [p[2], p[1], p[0], a],
            })
            .collect()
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

    fn sample() -> Numbers {
        Numbers {
            fps: Some(41.0),
            frame_ms: Some(24.4),
            shown_fps: Some(82.0),
            low_1_ms: Some(34.5),
            low_01_ms: Some(55.0),
            longest_ms: Some(182.0),
            gpu_busy: Some(93.0),
            copied_mb: Some(0.0),
            ram_gb: 10.9,
            vram_gb: Some([11.2, 14.0, 15.2]),
            shared_gb: None,
            pipelines: 88_000,
            making: 12,
            queued: 340,
            frame_cap: 1000,
        }
    }

    /// Writes the panels to `LARP_HUD_SHOT` (a PPM over grey) when set, and
    /// checks that each paints with clear corners and a solid middle.
    #[test]
    fn paints() {
        let frames: Vec<(f32, f32)> =
            (0..600).map(|i| (10.0 - i as f32 / 60.0, 24.0 + ((i % 37) as f32) * 0.4 + if i % 97 == 0 { 70.0 } else { 0.0 })).collect();
        let pictures = [
            paint_hud(&sample(), &frames, 1.333).expect("hud"),
            paint_progress("Compiling pipelines", 85_498, 102_240, 1.333).expect("progress"),
            paint_right(
                Some(&("REC 01:23".to_owned(), 2)),
                &[
                    Load { name: short_cpu("AMD Ryzen 7 9800X3D 8-Core Processor"), pct: Some(31.0), warn: 85.0, bad: 97.0 },
                    Load { name: short_gpu("NVIDIA GeForce RTX 5070 Ti"), pct: Some(93.0), warn: 101.0, bad: 101.0 },
                    Load { name: "32GB RAM".to_owned(), pct: Some(61.0), warn: 85.0, bad: 95.0 },
                ],
                1.333,
            )
            .expect("right"),
        ];
        for (w, h, px) in &pictures {
            assert_eq!(px.len(), (w * h) as usize);
            assert_eq!(px[0][3], 0, "a round corner is clear");
            assert!(px[(h / 2 * w + w / 2) as usize][3] > 200, "the middle is solid");
        }
        if let Some(path) = std::env::var_os("LARP_HUD_SHOT") {
            let width = pictures.iter().map(|p| p.0).max().unwrap_or(0) + 40;
            let height: u32 = pictures.iter().map(|p| p.1 + 20).sum::<u32>() + 20;
            let mut out = vec![[90u8, 96, 104]; (width * height) as usize];
            let mut top = 20;
            for (w, h, px) in &pictures {
                for y in 0..*h {
                    for x in 0..*w {
                        let s = px[(y * w + x) as usize];
                        let d = &mut out[((top + y) * width + 20 + x) as usize];
                        let a = f32::from(s[3]) / 255.0;
                        for i in 0..3 {
                            d[i] = (f32::from(d[i]) * (1.0 - a) + f32::from(s[i]) * a).round() as u8;
                        }
                    }
                }
                top += h + 20;
            }
            let mut bytes = format!("P6\n{width} {height}\n255\n").into_bytes();
            bytes.extend(out.iter().flatten());
            std::fs::write(path, bytes).expect("written");
        }
    }

    #[test]
    fn names_are_shortened_like_mudskippers() {
        assert_eq!(short_cpu("AMD Ryzen 7 7800X3D 8-Core Processor"), "Ryzen 7 7800X3D 8-Core");
        assert_eq!(short_gpu("NVIDIA GeForce RTX 5070 Ti"), "RTX 5070 Ti");
        assert_eq!(short_gpu("AMD Radeon RX 7900 XTX"), "RX 7900 XTX");
    }
}
