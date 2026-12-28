//! The opening film (2026-12-26, the owner: (words left out)
//!, then: "it insta loads so when you double click exe it plays
//! the sound then the logo zoom in and ta da, logo is big so it takes up the
//! windows then zooms in"): the window opens with the mudskipper wider than
//! it is, a solid of enamel and chrome; it zooms into its place over the name
//! while the light runs over both, the stars flash, and they land on the
//! page's own logo and name. Two seconds, once a start; any click, key or
//! button ends it.
//!
//! It is made ready while the launcher starts ([`prepare`]), so that its
//! first picture is there when the window opens ([`first_picture`]).
//!
//! After Tequila v0.7.0's opening (`launcher/src/splash.ts`, `logo3d.ts`;
//! recompdev, GPL-3.0-or-later), whose launcher is a web page: written anew
//! for this window, with Mudskipper's own fish, name and colours.
//!
//! It is drawn on a thread of its own ([`card`]) and shown by the window's
//! paint like everything else. Where the card or Windows cannot make it, the
//! launcher opens as it did before (black, then fading in); so it does where
//! Windows' animations are off, and where "Opening film" is off in Settings.

mod card;
mod solid;

use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, IsIconic, IsWindow, IsWindowVisible, PostMessageW, WM_APP};

use card::{Card, Landing, Moment, Piece, Scene};
use solid::Outline;

/// The film is over (posted to the window): `w` is 1 where it was shown, 0
/// where it could not be made.
pub(super) const OVER: u32 = WM_APP + 71;
/// The film must have its first picture by then, or the launcher opens
/// without it (milliseconds).
pub(super) const PATIENCE_MS: u32 = 2_500;

/// The logo's width and height in its own units, and where the camera rests.
const WIDTH: f32 = 430.0;
const HEIGHT: f32 = 240.0;
const REST_YAW: f32 = 0.0405;
const REST_PITCH: f32 = -0.2182;
const REST_DIST: f32 = 1154.0;
/// When the camera stands, when the logo leaves for the page, when it is
/// there and when the last of it is gone, in seconds.
const SETTLED: f32 = 1.05;
const LEAVE: f32 = 1.35;
const LANDED: f32 = 1.95;
const GONE: f32 = 0.2;
/// How long it takes to go where it is skipped.
const SKIPPED: f32 = 0.15;

fn ramp(from: f32, to: f32, v: f32) -> f32 {
    ((v - from) / (to - from)).clamp(0.0, 1.0)
}

fn smooth(from: f32, to: f32, v: f32) -> f32 {
    let f = ramp(from, to, v);
    f * f * (3.0 - 2.0 * f)
}

/// The newest picture of the film.
struct Shown {
    size: [u32; 2],
    pixels: Vec<u32>,
    /// The page shows through it: the window draws the page under it.
    through: bool,
    /// The window has not painted it yet.
    fresh: bool,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
static PAINTED: Condvar = Condvar::new();
/// The film runs (from `begin` until the window has heard that it is over).
static ON: AtomicBool = AtomicBool::new(false);
/// The page has been drawn under it.
static PAGE: AtomicBool = AtomicBool::new(false);
static SKIP: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
/// The key that ended it is still down: its repeats do nothing.
static HELD: AtomicBool = AtomicBool::new(false);
/// Where the page has the logo and the name, as it was last drawn.
static LANDING: Mutex<Option<[Landing; 2]>> = Mutex::new(None);

fn shown() -> std::sync::MutexGuard<'static, Option<Shown>> {
    SHOWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The window the film's thread waits for, once it is ready ([`prepare`]).
static READY: Mutex<Option<std::sync::mpsc::Sender<usize>>> = Mutex::new(None);

/// Makes the film ready on its own thread, before there is a window: the
/// solids, the card and the shaders. It then waits for [`begin`]; dropped by
/// [`never_mind`], it ends.
pub(super) fn prepare() {
    let (tell, told) = std::sync::mpsc::channel::<usize>();
    let work = move || {
        super::before_the_workers();
        let made = scene().and_then(|scene| Card::new(&scene, false).map_err(|e| e.to_string()));
        let Ok(handle) = told.recv() else { return };
        let seen = match made.and_then(|card| run(handle, card)) {
            Ok(seen) => seen,
            Err(why) => {
                crate::launcher::console::note(crate::launcher::console::Level::Plain, &format!("The opening film cannot be shown here: {why}"));
                false
            }
        };
        // SAFETY: a message with a number; a closed window refuses it.
        unsafe { PostMessageW(handle as HWND, OVER, usize::from(seen), 0) };
    };
    let began = std::thread::Builder::new().name("opening film".into()).spawn(work).is_ok();
    *READY.lock().unwrap_or_else(|e| e.into_inner()) = began.then_some(tell);
}

/// There is no film this time: what [`prepare`] made goes.
pub(super) fn never_mind() {
    *READY.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Begins the film for `window`, which need not show yet: its first picture
/// is drawn, and the film runs on from the window's first paint. False where
/// it was not made ready ([`prepare`]).
pub(super) fn begin(window: HWND) -> bool {
    for flag in [&PAGE, &SKIP, &STOP, &HELD] {
        flag.store(false, Ordering::Relaxed);
    }
    *LANDING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *shown() = None;
    let tell = READY.lock().unwrap_or_else(|e| e.into_inner()).take();
    let began = tell.is_some_and(|tell| tell.send(window as usize).is_ok());
    ON.store(began, Ordering::Release);
    began
}

/// Waits for the film's first picture, no longer than `most`: the window then
/// opens with it.
pub(super) fn first_picture(most: Duration) {
    let until = Instant::now() + most;
    while on() && !seen() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Whether the film runs.
pub(super) fn on() -> bool {
    ON.load(Ordering::Acquire)
}

/// Whether it has shown a picture.
pub(super) fn seen() -> bool {
    shown().is_some()
}

/// Ends it: it fades at once. `key`: a key did, whose repeats are to do
/// nothing while it is held.
pub(super) fn skip(key: bool) {
    SKIP.store(true, Ordering::Relaxed);
    if key {
        HELD.store(true, Ordering::Relaxed);
    }
}

/// Ends it without a fade (a game starts, the window goes).
pub(super) fn stop() {
    STOP.store(true, Ordering::Relaxed);
}

/// Whether a key press is the ending key's repeat (`again`: Windows says the
/// key was down already).
pub(super) fn held(again: bool) -> bool {
    if !again {
        HELD.store(false, Ordering::Relaxed);
    }
    again && HELD.load(Ordering::Relaxed)
}

/// The window has heard that the film is over: everything of it goes.
pub(super) fn end() {
    ON.store(false, Ordering::Release);
    *shown() = None;
    PAINTED.notify_all();
    UNDER.with_borrow_mut(|u| *u = None);
}

/// Told by Home as it draws: where the fish's picture is (`fish`, in layout
/// units) and where the name's line stands (its middle, its baseline, its
/// width and its size, in pixels).
pub(super) fn lands(fish: [i32; 4], [middle, base, width, size]: [f32; 4]) {
    if !on() {
        return;
    }
    let (ox, oy) = super::origin();
    let (ox, oy) = (ox as f32, oy as f32);
    let [x, y, w, h] = fish.map(|v| super::px(v) as f32);
    let art = w / ART;
    *LANDING.lock().unwrap_or_else(|e| e.into_inner()) = Some([
        Landing { middle: [ox + x + w / 2.0, oy + y + h / 2.0], scale: [art, art] },
        Landing { middle: [ox + middle, oy + base], scale: [width / WIDTH, size / f32::from_bits(NAME_SIZE.load(Ordering::Relaxed)).max(1.0)] },
    ]);
}

// ---- The film's own thread ------------------------------------------------

/// The client area of `window` in pixels, `None` while it cannot be seen;
/// `opens`: it is about to be shown for the first time.
fn client(window: usize, opens: bool) -> Option<[u32; 2]> {
    let window = window as HWND;
    let mut r = RECT::default();
    // SAFETY: plain questions about a window; a closed one answers no.
    unsafe {
        if IsWindow(window) == 0 || !opens && IsWindowVisible(window) == 0 || IsIconic(window) != 0 || GetClientRect(window, &mut r) == 0 {
            return None;
        }
    }
    (r.right > 64 && r.bottom > 64).then_some([r.right as u32, r.bottom as u32])
}

/// Plays it. Whether anything of it was shown.
fn run(window: usize, mut card: Card) -> Result<bool, String> {
    let period = super::steady_period(super::refresh_hz(window as HWND), 0);
    let (mut time, mut gone, mut detail, mut slow) = (0.0f32, 0.0f32, 1.0f32, 0.0f32);
    let mut spare = Vec::new();
    let mut last = Instant::now();
    let mut due = last;
    let mut frames = 0u32;
    loop {
        let Some(size) = client(window, frames == 0).filter(|_| !STOP.load(Ordering::Relaxed)) else { return Ok(frames > 0) };
        // (Ended before it began: the launcher simply comes in.)
        if frames == 0 && SKIP.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let now = Instant::now();
        let step = (now - last).as_secs_f32();
        last = now;
        if frames > 0 {
            // A hitch slows the film down instead of cutting a piece out.
            time += step.min(0.040);
            slow = if step > 0.024 { slow + 1.0 } else { (slow - 0.5).max(0.0) };
            if slow > 6.0 {
                slow = 0.0;
                detail = (detail * 0.72).max(0.4);
            }
            if SKIP.load(Ordering::Relaxed) {
                gone += step.min(0.040);
            }
        }
        let landing = *LANDING.lock().unwrap_or_else(|e| e.into_inner());
        let moment = moment(time, gone, landing);
        if moment.keep <= 0.0 {
            return Ok(true);
        }
        // (No more than the film needs on a very large screen.)
        let shrink = (2560.0 * 1440.0 / (size[0] * size[1]) as f32).sqrt().min(1.0) * detail;
        let small = size.map(|v| ((v as f32 * shrink).round() as u32).max(16));
        let to_draw = Moment { landing: landing.map(|l| l.map(|l| Landing { middle: l.middle.map(|v| v * shrink), scale: l.scale.map(|v| v * shrink) })), ..moment };
        card.draw(&to_draw, small, &mut spare).map_err(|e| e.to_string())?;
        {
            let mut s = shown();
            let old = s.replace(Shown { size: small, pixels: std::mem::take(&mut spare), through: moment.open < 1.0 || moment.keep < 1.0, fresh: true });
            spare = old.map(|o| o.pixels).unwrap_or_default();
        }
        frames += 1;
        if frames == 1 {
            // The first picture waits for the window to open and paint it.
            let s = shown();
            let _ = PAINTED.wait_timeout_while(s, Duration::from_secs(2), |s| s.as_ref().is_some_and(|s| s.fresh) && !STOP.load(Ordering::Relaxed));
            (last, due) = (Instant::now(), Instant::now());
        }
        super::again(window as HWND);
        // The next once the window has painted this one, and not before a
        // refresh has passed.
        {
            let s = shown();
            let _ = PAINTED.wait_timeout_while(s, Duration::from_millis(120), |s| s.as_ref().is_some_and(|s| s.fresh) && !STOP.load(Ordering::Relaxed));
        }
        due = (due + period).max(Instant::now() - period);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
}

/// The film at `time`, `gone` seconds after it was told to end. Without a
/// place to land on the logo goes with its studio.
fn moment(time: f32, gone: f32, landing: Option<[Landing; 2]>) -> Moment {
    let leave = ramp(LEAVE, LANDED, time);
    let fly = leave * leave * leave * (leave * (leave * 6.0 - 15.0) + 10.0);
    let open = 1.0 - smooth(LEAVE + 0.06, LANDED - 0.04, time);
    let last = if landing.is_some() { 1.0 - ramp(LANDED, LANDED + GONE, time) } else { open };
    Moment { time: time.min(LANDED), fly: if landing.is_some() { fly } else { 0.0 }, open, keep: last.min(1.0 - ramp(0.0, SKIPPED, gone)), landing }
}

// ---- What it is made of ----------------------------------------------------

/// How wide the fish is, the top of the logo and the name's baseline, in the
/// logo's units.
const FISH_W: f32 = 380.0;
const TOP: f32 = HEIGHT / 2.0;
const BASE: f32 = -HEIGHT / 2.0;
/// The side of the fish's whole picture in the logo's units: the picture's
/// solid part is 992 of its 1024 pixels wide.
const ART: f32 = FISH_W * 1024.0 / 992.0;

/// The name's size (its letters' em) in the logo's units, as [`scene`] found
/// it: an `f32`'s bits.
static NAME_SIZE: AtomicU32 = AtomicU32::new(0);

fn scene() -> Result<Scene, String> {
    let (picture, side) = fish_pixels().ok_or("the logo's picture does not decode")?;
    let s = side as usize;
    let alpha: Vec<u8> = picture.chunks_exact(4).map(|p| p[3]).collect();
    let found = solid::trace(&alpha, s, s);
    let (mut left, mut right, mut top) = (f32::MAX, f32::MIN, f32::MAX);
    for p in found.iter().flatten() {
        (left, right, top) = (left.min(p[0]), right.max(p[0]), top.min(p[1]));
    }
    if left >= right {
        return Err("the logo's picture has no edge".into());
    }
    // (A pixel's middle is half a pixel from its corner.)
    let unit = ART / side as f32;
    let art_top = TOP + (top + 0.5) * unit;
    let place = |p: &[f32; 2]| [(p[0] + 0.5) * unit - ART / 2.0, art_top - (p[1] + 0.5) * unit];
    let fish: Vec<Outline> = found.iter().map(|o| solid::even(&o.iter().map(place).collect::<Outline>(), 2.0, 6)).collect();
    let (name, em) = letters().ok_or("the name's letters cannot be read")?;
    NAME_SIZE.store(em.to_bits(), Ordering::Relaxed);
    // (The name's bevel is finer: its strokes are.)
    let trim = 0.66;
    let caps = 0.7 * em;
    let ink = super::skin::paint(super::kit::INK);
    let linear = |v: u32| {
        let v = (v & 255) as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    Ok(Scene {
        pieces: [
            Piece { solid: solid::build(fish, 1.0, 1.1), middle: [0.0, art_top - ART / 2.0], kind: [0.0, 0.0, 1.0, 1.0] },
            Piece { solid: solid::build(name, trim, -0.2), middle: [0.0, BASE], kind: [1.0, BASE + caps * 0.46, 92.0 / caps, trim] },
        ],
        picture,
        side,
        art: [-ART / 2.0, art_top, ART, 0.0],
        ink: [linear(ink >> 16), linear(ink >> 8), linear(ink)],
    })
}

/// The logo's pixels (blue, green, red and opacity, multiplied in) and side.
fn fish_pixels() -> Option<(Vec<u8>, u32)> {
    use windows_sys::Win32::Graphics::GdiPlus::*;
    use windows_sys::Win32::UI::Shell::SHCreateMemStream;
    let png = super::LOGO_PNG;
    let mut bitmap: *mut GpBitmap = null_mut();
    let (mut w, mut h) = (0u32, 0u32);
    // SAFETY: a picture of our own from bytes that live as long as the
    // program, its rows copied while they are locked. (The stream stays, as
    // `png_bitmap`'s does: GDI+ holds it for the picture.)
    unsafe {
        let stream = SHCreateMemStream(png.as_ptr(), png.len() as u32);
        if stream.is_null() || GdipCreateBitmapFromStream(stream, &mut bitmap) != Ok || bitmap.is_null() {
            return None;
        }
        GdipGetImageWidth(bitmap.cast(), &mut w);
        GdipGetImageHeight(bitmap.cast(), &mut h);
        let mut data = BitmapData::default();
        let all = Rect { X: 0, Y: 0, Width: w as i32, Height: h as i32 };
        let mut out = None;
        if w == h && w > 0 && GdipBitmapLockBits(bitmap, &all, ImageLockModeRead as u32, super::canvas::PARGB, &mut data) == Ok {
            let row = w as usize * 4;
            let mut pixels = Vec::with_capacity(row * h as usize);
            for y in 0..h as isize {
                pixels.extend_from_slice(std::slice::from_raw_parts(data.Scan0.cast::<u8>().offset(y * data.Stride as isize), row));
            }
            GdipBitmapUnlockBits(bitmap, &mut data);
            out = Some((pixels, w));
        }
        GdipDisposeImage(bitmap.cast());
        out
    }
}

/// The outlines of the name in the launcher's heading face, as wide as the
/// logo with its baseline at the logo's foot, and its size in the logo's
/// units. (Traced from the filled letters: the face makes some of them of
/// pieces that lie over each other.)
fn letters() -> Option<(Vec<Outline>, f32)> {
    const SIZE_PX: i32 = 800;
    const PAD: i32 = 16;
    let mut name = super::wide(super::page_home::NAME);
    name.pop();
    let (mut long, mut tall) = (SIZE::default(), TEXTMETRICW::default());
    let (alpha, w, h);
    // SAFETY: a device context, a font and a layer of ours, all let go; the
    // layer's pixels are read once GDI is done with them.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let font = CreateFontW(-SIZE_PX, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, super::wide(super::canvas::heading_face()).as_ptr());
        let old = SelectObject(dc, font);
        GetTextExtentPoint32W(dc, name.as_ptr(), name.len() as i32, &mut long);
        GetTextMetricsW(dc, &mut tall);
        SelectObject(dc, old);
        DeleteDC(dc);
        (w, h) = ((long.cx + 2 * PAD + 1) / 2 * 2, (tall.tmHeight + 2 * PAD + 1) / 2 * 2);
        let layer = if long.cx > 0 { super::Layer::new(w, h) } else { None };
        let Some(layer) = layer else {
            DeleteObject(font);
            return None;
        };
        let old = SelectObject(layer.dc, font);
        SetTextAlign(layer.dc, TA_BASELINE | TA_LEFT);
        SetPolyFillMode(layer.dc, WINDING);
        let filled = BeginPath(layer.dc) != 0
            && TextOutW(layer.dc, PAD, PAD + tall.tmAscent, name.as_ptr(), name.len() as i32) != 0
            && EndPath(layer.dc) != 0
            && {
                let was = SelectObject(layer.dc, GetStockObject(WHITE_BRUSH));
                let filled = FillPath(layer.dc) != 0;
                SelectObject(layer.dc, was);
                filled
            };
        GdiFlush();
        SelectObject(layer.dc, old);
        DeleteObject(font);
        if !filled {
            return None;
        }
        // Every two by two pixels one, so that an edge lies between levels.
        let pixels = std::slice::from_raw_parts(layer.bits.cast::<u32>(), w as usize * h as usize);
        let (w, half) = (w as usize, w as usize / 2);
        let lit = |x: usize, y: usize| pixels[y * w + x] & 255;
        alpha = (0..half * (h as usize / 2))
            .map(|i| (2 * (i % half), 2 * (i / half)))
            .map(|(x, y)| ((lit(x, y) + lit(x + 1, y) + lit(x, y + 1) + lit(x + 1, y + 1)) / 4) as u8)
            .collect::<Vec<u8>>();
    }
    let unit = WIDTH / long.cx as f32;
    let base = (PAD + tall.tmAscent) as f32;
    let place = |p: &[f32; 2]| [(2.0 * p[0] + 1.0 - PAD as f32) * unit - WIDTH / 2.0, BASE + (base - 2.0 * p[1] - 1.0) * unit];
    let out: Vec<Outline> = solid::trace(&alpha, w as usize / 2, h as usize / 2).iter().map(|o| solid::cornered(&o.iter().map(place).collect::<Outline>(), 0.05, 2.0)).collect();
    (!out.is_empty()).then_some((out, SIZE_PX as f32 * unit))
}
// ---- The window's side -----------------------------------------------------

thread_local! {
    /// What a picture of the film the page shows through is put together in,
    /// on the thread that paints.
    static UNDER: std::cell::RefCell<Option<((i32, i32), super::Layer)>> = const { std::cell::RefCell::new(None) };
}

/// Paints the film's newest picture onto the window: alone, or over the page
/// once that shows through it.
///
/// # Safety
/// `dc` is the window's live device context, and GDI+ is started.
pub(super) unsafe fn paint(window: HWND, dc: HDC) {
    let mut client = RECT::default();
    // SAFETY: our own window, layers and pixels; every size is checked.
    unsafe {
        GetClientRect(window, &mut client);
        let (w, h) = (client.right, client.bottom);
        if w <= 0 || h <= 0 {
            return;
        }
        // A box that asks something is not to wait behind it.
        if super::ask::modal() {
            skip(false);
        }
        let through = shown().as_ref().map(|s| s.through);
        match through {
            None => {
                let brush = CreateSolidBrush(0);
                FillRect(dc, &client, brush);
                DeleteObject(brush);
            }
            Some(false) => {
                if let Some(s) = shown().as_mut() {
                    let header = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: s.size[0] as i32, biHeight: -(s.size[1] as i32), biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..Default::default() };
                    let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
                    SetStretchBltMode(dc, HALFTONE);
                    StretchDIBits(dc, 0, 0, w, h, 0, 0, s.size[0] as i32, s.size[1] as i32, s.pixels.as_ptr().cast(), &info, DIB_RGB_COLORS, SRCCOPY);
                    s.fresh = false;
                }
            }
            Some(true) => {
                if !PAGE.swap(true, Ordering::Relaxed) {
                    // The page and the tabs come in as at every opening.
                    let (mut tables, now) = (super::kit_tables(), super::now_ms());
                    tables.restart(super::page_key(), 0.0, now);
                    tables.restart(super::intro_key(), 0.0, now);
                }
                UNDER.with_borrow_mut(|under| {
                    if under.as_ref().is_none_or(|(size, _)| *size != (w, h)) {
                        *under = super::Layer::new(w, h).map(|l| ((w, h), l));
                    }
                    let Some((_, layer)) = under.as_ref() else { return };
                    super::paint_page(window, layer.dc, client);
                    GdiFlush();
                    let page = std::slice::from_raw_parts_mut(layer.bits.cast::<u32>(), w as usize * h as usize);
                    if let Some(s) = shown().as_mut() {
                        lay_over(page, [w as usize, h as usize], &s.pixels, s.size.map(|v| v as usize));
                        s.fresh = false;
                    }
                    BitBlt(dc, 0, 0, w, h, layer.dc, 0, 0, SRCCOPY);
                });
                // (A layer that could not be made must not hold the film up.)
                if let Some(s) = shown().as_mut() {
                    s.fresh = false;
                }
            }
        }
    }
    PAINTED.notify_all();
}

/// Lays `film` (its colours multiplied by their opacity, light added on top)
/// over `page`, never brighter than white; stretched where the film is
/// smaller.
fn lay_over(page: &mut [u32], [w, h]: [usize; 2], film: &[u32], [fw, fh]: [usize; 2]) {
    if fw == 0 || fh == 0 || film.len() < fw * fh || page.len() < w * h {
        return;
    }
    let one = |under: u32, over: u32| {
        let left = 255 - (over >> 24);
        let part = |shift: u32| {
            let v = (under >> shift & 255) * left + 127;
            ((over >> shift & 255) + (v + (v >> 8) >> 8)).min(255) << shift
        };
        part(0) | part(8) | part(16)
    };
    for (y, row) in page.chunks_exact_mut(w).take(h).enumerate() {
        let from = &film[y * fh / h * fw..][..fw];
        if fw == w {
            for (under, over) in row.iter_mut().zip(from) {
                *under = one(*under, *over);
            }
        } else {
            for (x, under) in row.iter_mut().enumerate() {
                *under = one(*under, from[x * fw / w]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GDI+ for a test's thread (the logo's picture is decoded with it).
    fn gdiplus() {
        use windows_sys::Win32::Graphics::GdiPlus::*;
        let mut token = 0;
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        // SAFETY: started once a test and left on, as the program does.
        unsafe { GdiplusStartup(&mut token, &input, null_mut()) };
    }

    #[test]
    fn it_is_whole_until_it_leaves_and_gone_after_it_landed() {
        let l = Some([Landing { middle: [0.0; 2], scale: [1.0; 2] }; 2]);
        for time in [0.0, 1.0, LEAVE] {
            let m = moment(time, 0.0, None);
            assert_eq!((m.open, m.keep, m.fly), (1.0, 1.0, 0.0), "{time}");
        }
        let m = moment(LANDED, 0.0, l);
        assert_eq!((m.open, m.fly, m.keep), (0.0, 1.0, 1.0));
        assert_eq!(moment(LANDED + GONE, 0.0, l).keep, 0.0);
        // With nowhere to land it goes with its studio; skipped, at once.
        assert_eq!(moment(LANDED, 0.0, None).keep, 0.0);
        assert!(moment(0.5, SKIPPED / 2.0, None).keep < 0.6);
        assert_eq!(moment(0.5, SKIPPED, None).keep, 0.0);
    }

    /// Light added on top of a bright page stays white; nothing over the page
    /// leaves it as it is.
    #[test]
    fn it_lies_over_the_page() {
        let mut page = vec![0x00ff_8040, 0x00ff_ffff, 0x0010_2030, 0x0010_2030];
        lay_over(&mut page, [4, 1], &[0, 0x0040_4040, 0xff11_2233, 0x8000_0000], [4, 1]);
        assert_eq!(page[..3], [0x00ff_8040, 0x00ff_ffff, 0x0011_2233]);
        assert_eq!(page[3], 0x0008_1018);
        let mut page = vec![0; 4];
        lay_over(&mut page, [4, 1], &[0xff00_00ff, 0xff00_ff00], [2, 1]);
        assert_eq!(page, [0xff, 0xff, 0xff00, 0xff00]);
    }

    /// The ending key's repeats do nothing; the next press counts.
    #[test]
    fn a_held_key_does_not_reach_the_page() {
        skip(true);
        assert!(held(true) && held(true));
        assert!(!held(false));
        assert!(!held(true));
        SKIP.store(false, Ordering::Relaxed);
    }

    /// The whole film drawn: dark at first, lit once the light has passed,
    /// nothing of the page seen before it leaves; landed, the fish is the
    /// page's own picture and the rest is clear. With `MUD_LAUNCHER_SHOTS`
    /// its pictures are written (`film-*.bgra`).
    #[test]
    fn the_film_is_drawn_and_lands_on_the_logo() {
        gdiplus();
        let scene = scene().expect("what it is made of");
        assert!(scene.pieces.iter().all(|p| p.solid.vertices.len() > 1_000));
        // The name's ten letters are one outline each and what they hold: D one, P two of one, R one.
        assert_eq!(letters().expect("the name").0.len(), 14, "no letter is made of pieces");
        let mut card = Card::new(&scene, false).or_else(|_| Card::new(&scene, true)).expect("a card, or the processor in its place");
        let (w, h) = (1260u32, 760u32);
        // (Home's own places, near enough: the fish 300 wide, the name 30 high.)
        let landing = [Landing { middle: [735.0, 226.0], scale: [300.0 / ART; 2] }, Landing { middle: [735.0, 332.0], scale: [190.0 / WIDTH, 0.44] }];
        let shots = std::env::var_os("MUD_LAUNCHER_SHOTS").map(std::path::PathBuf::from);
        let mut out = Vec::new();
        let mut at = |time: f32| {
            let began = Instant::now();
            card.draw(&moment(time, 0.0, (time > LEAVE).then_some(landing)), [w, h], &mut out).expect("a picture");
            assert_eq!(out.len(), (w * h) as usize);
            if let Some(dir) = &shots {
                eprintln!("film {time:.2}: {:.1} ms", began.elapsed().as_secs_f64() * 1000.0);
                let _ = std::fs::create_dir_all(dir);
                let bytes: Vec<u8> = out.iter().flat_map(|p| p.to_le_bytes()).collect();
                let _ = std::fs::write(dir.join(format!("film-{:03}.bgra", (time * 100.0).round() as i32)), bytes);
            }
            out.clone()
        };
        let sum = |p: &[u32]| p.iter().map(|c| u64::from((c & 255) + (c >> 8 & 255) + (c >> 16 & 255))).sum::<u64>() / p.len() as u64;
        let first = at(0.03);
        for time in [0.1, 0.2, 0.3, 0.45, 0.6, 0.8, 1.0] {
            at(time);
        }
        let rest = at(SETTLED + 0.2);
        assert!(rest.iter().chain(&first).all(|p| p >> 24 >= 254), "nothing shows through before it leaves");
        // It opens with the fish from edge to edge, seen at once; at rest there is room around it.
        let bright = |p: &[u32], x: u32| (0..h).filter(|y| p[(y * w + x) as usize] & 0x00f0_f0f0 > 0x0040_0000).count();
        let across = |p: &[u32]| (0..w).filter(|&x| bright(p, x) > 8).count() as u32;
        assert!(across(&first) > w * 8 / 10, "{} of {w} columns lit", across(&first));
        assert!((w * 3 / 10..w * 7 / 10).contains(&across(&rest)), "{} of {w} columns lit", across(&rest));
        assert!(sum(&first) > 30 && sum(&rest) > 30, "{} {}", sum(&first), sum(&rest));
        for time in [1.5, 1.6, 1.7, 1.8] {
            at(time);
        }
        let landed = at(LANDED);
        assert_eq!(landed[(700 * w + 60) as usize], 0, "the page is clear where nothing stands");
        // The fish's own picture at a place inside it.
        let (px, py) = (735 + 40, 226 + 5);
        let art = |v: u32, m: f32| ((v as f32 + 0.5 - m) / 300.0 + 0.5) * scene.side as f32;
        let (ax, ay) = (art(px, 735.0) as usize, art(py, 226.0) as usize);
        let want = &scene.picture[(ay * scene.side as usize + ax) * 4..][..3];
        let is = landed[(py * w + px) as usize];
        for (i, want) in want.iter().enumerate() {
            let is = (is >> (8 * i) & 255) as i32;
            assert!((is - i32::from(*want)).abs() < 40, "{is} for {want} in part {i}");
        }
    }
}
