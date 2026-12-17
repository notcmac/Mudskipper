//! The Home page (2026-12-10, the launcher rework; the user: Home "should be
//! cleaned up and maybe reworked, keeping a similar style possible but made
//! sleeker cooler"). Calm and clear, one screen, nothing to scroll:
//!
//! - **the hero**, in the middle where the logo always stood: the logo over
//!   a soft glow, the name, and the engine the next run plays with the
//!   version;
//! - (the engine choice an AMD card had under the hero, Mudskipper or CMAC,
//!   went with CMAC for AMD on 2026-12-11, the user: "for amd, remove cmac+,
//!   all engine details everything, keep mudskipper and all engine details";
//!   the hero still names the engine the next run plays);
//! - (**"Next run"**, what the next run gets with a quiet "Change" that
//!   opens Settings, stood on the right until 2026-12-11; it is in the
//!   window's left panel under "Your PC" since, the user: "the next run
//!   detils go under your pc details on left side - keep the logo and info
//!   centred": the hero has the page's whole width, in its middle);
//! - **the game's row** along the bottom of the page, under all of it:
//!   "Choose your game" (numbered, one sentence on what to pick, Browse)
//!   until the game is chosen, then a quiet "Game chosen" line with where it
//!   is and a "Change".
//!
//! Reworked 2026-12-11 (the user: "put the game chosen to bottom; remove
//! everything is in place ready to play thing, too messy"): the big line of
//! state in the middle ("Ready to play" in its colour, with its dot) and the
//! sentence under it ("Everything is in place. Press PLAY to start.", or the
//! link to PC Checks) are gone in every state; the bottom bar's line and
//! checks say it. The game's row moved from under the hero to the bottom.
//!
//! "Your PC" stands in the window's left panel and the readiness checks in
//! its bottom bar, so Home repeats neither.
//!
//! The page keeps no state of its own. `draw` runs while the window's state
//! is locked: it reads only what `window.rs` lists under "For the pages" as
//! safe in `draw`; `click` calls the ones that take the window.

use mudskipper_core::i18n::text as t;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{DRAW_TEXT_FORMAT, DT_CENTER, DT_PATH_ELLIPSIS, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK};

use super::super::choices::Choices;
use super::kit::{BUTTON_H, Button, DIM, FAINT, INK, INK_DARK, Icon, LINE, ORANGE, PAGE_PAD, RADIUS, ROSE, ROSE_BRIGHT, Rect, SUBTEXT, TEAL, Ui, with_alpha};

// The numbers of the page's clickable places (`click` gets them back).
/// Browse for the game, and "Change" once it is chosen.
const BROWSE: u32 = 1;
// (2, "Change" on the "Next run" card, went with the card to the left panel
// on 2026-12-11 (the shell's `Own::NextRun`); 3, the link to PC Checks under
// the line of state, went with that line, 2026-12-11; 10 and 11, the engine
// choice's halves, with CMAC for AMD the same day.)

// (`NEXT_W`, `GAP`, `NEXT_HEAD` and `ROW_STEP`, the "Next run" card's
// sizes, went with it to the left panel, 2026-12-11.)
/// The least room kept above and below the hero's column.
const EDGE: i32 = 16;
/// The logo is drawn in a square of this side at most and at least: as
/// large as the room left by what stands under it allows.
const LOGO_MOST: i32 = 300;
const LOGO_LEAST: i32 = 150;
/// The band of the logo's square the mudskipper itself stands in, from the
/// square's top (the picture is clear above and below it): the hero is laid
/// out by this band, not by the square.
const LOGO_FROM: f32 = 0.27;
const LOGO_TO: f32 = 0.73;
/// The hero's lines: the room between the logo and the name, the name, and
/// the engine and version. (The line of state under them went, 2026-12-11.)
const NAME_ABOVE: i32 = 10;
const NAME_H: i32 = 38;
const TAG_H: i32 = 20;
/// The opening theme's credit under the engine and version (2026-12-12 late
/// evening, the user: "the credits to m3dw1g didnt go in like i asked", after
/// "in launcher add a credit to m3dw1g for opening theme for both amd and
/// nvidia": it stood on the Info page alone, three cards down): the room above
/// it and its line. Its room is kept whether it shows or not, so the hero
/// never moves when the theme is turned on or off.
const CREDIT_ABOVE: i32 = 6;
const CREDIT_H: i32 = 18;
/// The game's row: what stands left of its text (the card's edge, the
/// number, a gap), and its height once the game is chosen.
const STEP_LEAD: i32 = 16 + 28 + 14;
const DONE_H: i32 = 48;
/// The game's row along the page's bottom (2026-12-11): the room kept
/// between it and what stands above it, and under it (above the bottom bar).
const ROW_ABOVE: i32 = 20;
const ROW_BELOW: i32 = 24;

/// Everything the page shows, gathered once per paint ([`View::of`]; the
/// tests make it by hand for every state). (The line of state, its colour
/// and PC Checks' count went with the line, 2026-12-11; the "Next run"
/// rows with their card to the left panel, the same day.)
struct View {
    /// The engine the next run plays, and the launcher's version.
    engine_tag: &'static str,
    version: &'static str,
    /// Where the chosen game is; `None` until it is chosen.
    game: Option<String>,
    /// Whether the opening theme is on (Settings > Game & tools > Sound):
    /// its maker is credited under the hero while it is (2026-12-12 late
    /// evening, [`CREDIT_H`]).
    theme: bool,
}

impl View {
    /// The page for the choices `c`, as things are now. Safe in `draw`:
    /// nothing here takes the window.
    fn of(c: &Choices) -> View {
        View {
            engine_tag: super::engine_tag(c),
            // 2026-12-17. Keep the requested comparison visible even if
            // the stored frame cap and generation settings differ.
            version: super::super::cmac::trial_label(c).unwrap_or_else(super::version),
            game: super::game_chosen(c).then(|| c.exe.clone()),
            theme: c.theme_tune,
        }
    }
}

/// Where the hero's column stands, from the top down: the logo's square and
/// the band of it the mudskipper is in, then each line's top.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stack {
    /// The logo's square's side, and the height of the band seen.
    side: i32,
    seen: i32,
    /// The top of the band seen (the square begins above it).
    top: i32,
    name: i32,
    tag: i32,
    /// The opening theme's credit's top (2026-12-12 late evening).
    credit: i32,
    /// Where the column ends.
    end: i32,
}

/// Lays the hero's column out in an area from `top`, `room` high: the logo
/// as large as the rest allows (between [`LOGO_LEAST`] and [`LOGO_MOST`]),
/// and the whole column in the middle, up and down. (The line of state and
/// the game's row no longer stand in the column, 2026-12-11; nor the engine
/// choice, with CMAC for AMD, the same day.)
fn stack(top: i32, room: i32) -> Stack {
    // (The opening theme's credit under the tag since 2026-12-12 late evening.)
    let words = NAME_ABOVE + NAME_H + TAG_H + CREDIT_ABOVE + CREDIT_H;
    let band = LOGO_TO - LOGO_FROM;
    let side = (((room - 2 * EDGE - words) as f32 / band) as i32).clamp(LOGO_LEAST, LOGO_MOST);
    let seen = (side as f32 * band).round() as i32;
    let all = seen + words;
    let from = top + ((room - all) / 2).max(4);
    let name = from + seen + NAME_ABOVE;
    let tag = name + NAME_H;
    let credit = tag + TAG_H + CREDIT_ABOVE;
    Stack { side, seen, top: from, name, tag, credit, end: from + all }
}

/// Where everything on the page stands (2026-12-11): the hero's column in
/// the middle of the room above the game's row, which runs along the page's
/// bottom the whole width. (Since the same day the column has the page's
/// whole width, centred: "Next run" beside it went to the left panel.)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Layout {
    /// The column's left and width.
    x: i32,
    column_w: i32,
    stack: Stack,
    /// The game's row.
    row: Rect,
}

/// The page's layout in `area` (layout units) for a game's row `row_h`
/// high.
fn layout(area: Rect, row_h: i32) -> Layout {
    let [ax, ay, aw, ah] = area;
    let (x, w) = (ax + PAGE_PAD, aw - 2 * PAGE_PAD);
    let row = [x, ay + ah - ROW_BELOW - row_h, w, row_h];
    let room = row[1] - ROW_ABOVE - ay;
    Layout { x, column_w: w, stack: stack(ay, room), row }
}

#[cfg(test)]
thread_local! {
    /// The pictures' sample ([`sample`]), per thread: tests run side by side.
    static SAMPLE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Single lines that did not fit their place in this thread's paints
    /// ([`line`]): a test in every language keeps it empty.
    static CUT: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// One line of text in `at`, cut with "..." where it does not fit. (The
/// tests note each one that is cut, so no language's text is cut unseen.)
fn line(ui: &Ui, text: &str, at: Rect, size: i32, weight: i32, rgb: u32, format: DRAW_TEXT_FORMAT) {
    #[cfg(test)]
    {
        let needs = ui.c.text_width(text, size, weight);
        if needs > at[2] {
            CUT.with_borrow_mut(|cut| cut.push(format!("{text:?} needs {needs} of {}", at[2])));
        }
    }
    ui.c.text(text, at, size, weight, rgb, format);
}

/// Draws the page in `area` (layout units: everything right of the left
/// panel, under the top bar and above the bottom bar) for the choices `c`.
/// Called at every paint.
pub(super) fn draw(ui: &mut Ui, area: Rect, c: &Choices) {
    #[cfg(test)]
    let c = &sampled_choices(c);
    let view = View::of(c);
    paint(ui, area, &view);
}

/// The page for `v` in `area`: the hero's column in the middle of the room
/// above the game's row along the bottom. ("Next run" on the right went to
/// the left panel, 2026-12-11.)
fn paint(ui: &mut Ui, area: Rect, v: &View) {
    let w = area[2] - 2 * PAGE_PAD;
    let row_h = step_height(ui, w, v.game.is_some());
    let l = layout(area, row_h);

    hero(ui, l.x, l.column_w, &l.stack, v);
    step(ui, l.row, v);
}

/// The hero, in the middle of the column from `x`, `w` wide: the logo over
/// a soft glow, the name, and the engine the next run plays with the
/// version. (The line of state and the sentence under it, which stood
/// here, went on 2026-12-11.)
fn hero(ui: &mut Ui, x: i32, w: i32, s: &Stack, v: &View) {
    let c = ui.c;
    let cx = x + w / 2;
    let glow = fish_glow(ui);
    // The glow: dusk rose behind the mudskipper, a warmer light where it
    // stands, and a thin horizon under it that fades out to both sides.
    // (Both lights rise and fall a little with the fish's glow, 2026-12-12;
    // much more since midday, the user: "breathe way more": from about half
    // to a third more than they were. Was 0.75 + 0.5 * glow.)
    let swell = 0.35 + 1.0 * glow;
    c.radial_glow(cx, s.top + s.seen / 2, s.side * 3 / 4, s.seen, with_alpha(ROSE_BRIGHT, 0x30 as f32 / 255.0 * swell));
    c.radial_glow(cx, s.top + s.seen, s.side / 2, s.seen / 2, with_alpha(ORANGE, 0x26 as f32 / 255.0 * swell));
    let (ground, half) = (s.top + s.seen + 1, s.side * 11 / 20);
    c.gradient_h_argb([cx - half, ground, half, 1], 0, with_alpha(ROSE_BRIGHT, 0.0), with_alpha(ROSE_BRIGHT, 0.60));
    c.gradient_h_argb([cx, ground, half, 1], 0, with_alpha(ROSE_BRIGHT, 0.60), with_alpha(ORANGE, 0.0));
    // The fish's own halo, in its shape, behind it (2026-12-12, the user:
    // "can we make the fish glow?"; `super::glow`).
    let fish = [cx - s.side / 2, s.top - (s.side as f32 * LOGO_FROM).round() as i32, s.side, s.side];
    super::glow::draw(c, super::logo(), fish, glow);
    // The fish itself breathes with its glow (2026-12-12 midday, the to-do
    // list: "audio responsive logo too"): a little larger at the glow's
    // brightest, about its middle (`glow::logo_scale`). (Since 2026-12-12
    // afternoon, the user: "the logo is breathing in like 5 fps make it
    // smoother": drawn at fractions of a pixel from one copy made at its
    // largest, `Canvas::image_breathing`. It grew in whole layout units
    // before, about ten steps a breath, and each new size had the 1024-pixel
    // logo scaled again with GDI+'s best filter, about 11 ms, in a paint.)
    // (Anchored since 2026-12-12 evening, the user: "anchor it, and just make
    // the glow breathe keep the fish static": drawn as a still picture, its
    // square fixed by the layout alone, on whole pixels, the same size in the
    // same place at every paint; nothing of the glow reaches it. Only the
    // halo behind it and the lights around it breathe. It was drawn grown
    // about its middle by the glow, `Canvas::image_breathing`, now gone.)
    c.image(super::logo(), fish);

    // The name (the launcher's own, in its heading face), then the engine
    // and the version on one line, as a group in the middle.
    c.heading("MUDSKIPPER", [x, s.name, w, NAME_H], 30, INK, LINE | DT_CENTER);
    let (tag_w, version_w) = (c.text_width(v.engine_tag, 13, 600), c.text_width(v.version, 13, 400));
    let from = cx - (tag_w + 22 + version_w) / 2;
    c.text(v.engine_tag, [from, s.tag, tag_w + 2, TAG_H], 13, 600, ROSE, LINE);
    c.text("\u{b7}", [from + tag_w, s.tag, 22, TAG_H], 13, 400, FAINT, LINE | DT_CENTER);
    c.text(v.version, [from + tag_w + 22, s.tag, version_w + 2, TAG_H], 13, 400, DIM, LINE);

    // The opening theme's maker, quietly under them, while the theme is on
    // (2026-12-12 late evening, the user: "the credits to m3dw1g didnt go in
    // like i asked"; the same words and name as the Info page's credits,
    // `page_info::THEME_BY`, so both engines' players see it where the theme
    // plays). Still: it does not breathe with the glow.
    if v.theme {
        let (label, by) = (t("launcher.info.credits.theme_label"), super::page_info::THEME_BY.join(", "));
        let (label_w, by_w) = (c.text_width(label, 12, 400), c.text_width(&by, 12, 600));
        let from = cx - (label_w + 5 + by_w) / 2;
        line(ui, label, [from, s.credit, label_w + 2, CREDIT_H], 12, 400, DIM, LINE);
        line(ui, &by, [from + label_w + 5, s.credit, by_w + 2, CREDIT_H], 12, 600, SUBTEXT, LINE);
    }
}

/// How bright the fish's glow is in this paint (2026-12-12, the user: "can we
/// make the fish glow? ... we launch game and it glows in line with music then
/// glows normally for all builds"): after PLAY, while the game makes sound in
/// its first minutes (either engine, `super::super::music`), it follows the
/// music wherever the window can be seen; otherwise it breathes while the
/// launcher is in front. Anywhere else, or with Windows' animations off, it
/// stands still ([`super::glow::STILL`]), and where it would move but may not
/// the window looks again twice a second ([`super::glow_held`]).
fn fish_glow(ui: &mut Ui) -> f32 {
    use super::glow::{STILL, breath, brightness};
    let heard = super::super::music::heard().map(|h| (h.level, h.weight));
    // (Breathing wherever it can be seen unless a game runs, 2026-12-12.)
    let playing = super::PLAYING.load(std::sync::atomic::Ordering::Relaxed);
    if !super::glow_may_move(super::sight(), heard.is_some(), playing) {
        // (Looked at again twice a second: Windows does not always paint a
        // window brought back to the front. In the tests nothing is seen, so
        // the pictures stay still.)
        super::glow_held();
        return STILL;
    }
    // (About 60 frames a second whenever the launcher is in front since
    // 2026-12-12 afternoon, the user: "the logo is breathing in like 5 fps
    // make it smoother"; until then only for the opening tune with no game
    // running, else the slow tick, `Ui::glow_clock`.)
    match ui.glow_clock() {
        Some(now) => brightness(breath(now), heard),
        // (Not the music either: a level caught by one paint would stay.)
        None => STILL,
    }
}

/// Browse, the game's row's button.
fn browse_button() -> Button<'static> {
    Button::primary(t("launcher.home.game.browse")).icon(Icon::Folder)
}

/// The width the game's row's text has in a row `w` wide, beside Browse.
fn step_text_w(ui: &Ui, w: i32) -> i32 {
    (w - STEP_LEAD - 16 - ui.button_w(&browse_button()) - 16).max(120)
}

/// The game's row's height, `w` wide.
fn step_height(ui: &Ui, w: i32, chosen: bool) -> i32 {
    if chosen {
        return DONE_H;
    }
    let text_h = ui.c.text_height(t("launcher.home.game.text"), step_text_w(ui, w), 13, 400);
    (14 + 22 + 2 + text_h + 14).max(64)
}

/// The game's row in `at`, along the page's bottom. Until the game is
/// chosen: its number, "Choose your game", one sentence on what to pick,
/// and Browse, on the accent's tint (the one thing to do here). Once it is
/// chosen: done, quietly, with where the game is and a "Change".
fn step(ui: &mut Ui, at: Rect, v: &View) {
    let [x, y, w, h] = at;
    let Some(place) = &v.game else {
        ui.c.round_argb(at, RADIUS, with_alpha(ROSE, 0.09));
        ui.c.stroke_round_argb(at, RADIUS, 1.0, with_alpha(ROSE, 0.42));
        let number = [x + 16, y + 15, 28, 28];
        ui.c.gradient_h_argb(number, 8, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
        ui.c.text("1", [number[0], number[1] - 1, number[2], number[3]], 14, 700, INK_DARK, LINE | DT_CENTER);
        let (text_x, text_w) = (x + STEP_LEAD, step_text_w(ui, w));
        line(ui, t("launcher.home.game.title"), [text_x, y + 14, text_w, 22], 15, 600, INK, LINE);
        ui.c.text(t("launcher.home.game.text"), [text_x, y + 38, text_w, h - 52], 13, 400, SUBTEXT, DT_WORDBREAK);
        let button = browse_button();
        let button_w = ui.button_w(&button);
        ui.button([x + w - 16 - button_w, y + (h - BUTTON_H) / 2, button_w, BUTTON_H], &button, BROWSE);
        return;
    };
    // Done: a shade quieter than a card, a teal check, where the game is
    // (a path is cut in its middle, its file name kept), and "Change".
    ui.c.round_argb(at, RADIUS, 0x08ffffff);
    ui.c.stroke_round_argb(at, RADIUS, 1.0, 0x14ffffff);
    let cy = y + h / 2;
    ui.c.circle_f(x as f32 + 28.0, cy as f32, 11.0, with_alpha(TEAL, 0.16));
    ui.icon(Icon::Check, [x + 17, cy - 11, 22, 22], 11, TEAL);
    let done = t("launcher.home.game.done");
    let done_w = ui.c.text_width(done, 13, 600);
    let change = Button::link(t("launcher.home.change"));
    let change_w = ui.button_w(&change);
    let right = x + w - 16 - change_w;
    line(ui, done, [x + 50, y - 1, (done_w + 2).min(right - 14 - x - 50), h], 13, 600, SUBTEXT, LINE);
    let from = x + 50 + done_w + 14;
    ui.c.mono(place, [from, y, (right - 14 - from).max(0), h], 12, DIM, DT_SINGLELINE | DT_VCENTER | DT_PATH_ELLIPSIS);
    ui.button([right, y + (h - BUTTON_H) / 2, change_w, BUTTON_H], &change, BROWSE);
}

// (The engine choice, `engine`, `engine_height` and `engine_sizes`, went with
// CMAC for AMD on 2026-12-11.)

// (`next_run`, the "Next run" card, went to the left panel on 2026-12-11:
// `shell::next_run`.)

/// A click on one of this page's own regions: `id` is the number the page
/// gave when it drew it. The window paints again afterwards.
pub(super) fn click(window: HWND, id: u32, c: &Choices) {
    let _ = c;
    // (SETTINGS, the card's "Change", is the left panel's since 2026-12-11:
    // Browse is the page's one place.)
    if id == BROWSE {
        super::browse(window);
    }
}

/// The mouse wheel turned over this page: nothing here scrolls (the page is
/// one screen), so the kit is left to it.
pub(super) fn wheel(by: i32) -> bool {
    let _ = by;
    false
}

/// For the pictures (tests only): puts the page in its sample state `n`
/// before it is drawn, on this thread.
///
/// - 0, 1 and 2: as it is. (1 was CMAC chosen on an AMD card, 2 the engine
///   choice greyed: both went with CMAC for AMD on 2026-12-11; the window's
///   own pictures still ask for 1.)
/// - 3: the game not chosen yet.
///
/// (4, PC Checks with things to look at, went with the link to it,
/// 2026-12-11.)
#[cfg(test)]
pub(super) fn sample(n: u32) {
    SAMPLE.set(n);
}

/// The choices as the sample has them ([`sample`]).
#[cfg(test)]
fn sampled_choices(c: &Choices) -> Choices {
    let mut c = c.clone();
    if SAMPLE.get() == 3 {
        c.exe.clear();
    }
    c
}

#[cfg(test)]
mod tests {
    use std::ptr::null_mut;
    use std::sync::Once;

    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC,
        SelectObject, SetBkMode, TRANSPARENT,
    };
    use windows_sys::Win32::Graphics::GdiPlus::{
        GdipCreateFromHDC, GdipDeleteGraphics, GdipSetInterpolationMode, GdipSetSmoothingMode, GdiplusStartup, GdiplusStartupInput,
        InterpolationModeHighQualityBicubic, SmoothingModeAntiAlias,
    };

    use super::super::super::choices::Maker;
    use super::super::kit::{self, Canvas, Hit, Motion, Tables, meet};
    use super::*;

    /// The window and the page's area in it, as the shell gives them: the
    /// window's own sizes since it grew to 1260 x 760 (2026-12-11; 1160 x
    /// 700 and the page at `[200, 52, 960, 568]` before).
    const WINDOW: (i32, i32) = (super::super::WIDTH, super::super::HEIGHT);
    const AREA: Rect = super::super::PAGE;
    /// The window's bars, drawn as plain bands round the page.
    const BARS: (i32, i32, i32) = (super::super::TOP_H, super::super::SIDE_W, super::super::BOTTOM_H);

    /// What a picture is of: the page as the window draws it, or a view
    /// made by hand.
    enum Of<'a> {
        Choices(&'a Choices),
        View(&'a View),
    }

    /// The page alone, drawn off screen as the window draws it (every
    /// animation at rest) on the window's ground, with the mouse over the
    /// region `hot` if one is given. Written to the shots folder as
    /// `name`.bgra where one is asked for (`MUD_LAUNCHER_SHOTS`, as the
    /// window's own pictures; the window's size). Returns the regions it
    /// registered and the single lines that did not fit their place.
    fn picture(name: &str, hot: Option<u32>, area: Rect, of: Of) -> (Tables, Vec<String>) {
        static GDIPLUS: Once = Once::new();
        GDIPLUS.call_once(|| {
            let mut token = 0;
            let startup = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
            // SAFETY: GDI+ is started once for the test process.
            assert_eq!(unsafe { GdiplusStartup(&mut token, &startup, null_mut()) }, 0);
        });
        let (width, height) = WINDOW;
        let mut tables = hot.map_or_else(Tables::default, |id| Tables::with_hot(Hit::Page(id)));
        CUT.with_borrow_mut(Vec::clear);
        // SAFETY: a 32-bit picture of our own in memory, drawn through the
        // page's own `paint`, and everything made here released.
        unsafe {
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = null_mut();
            let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!dib.is_null() && !bits.is_null());
            let old = SelectObject(dc, dib);
            SetBkMode(dc, TRANSPARENT as i32);
            let mut graphics = null_mut();
            assert_eq!(GdipCreateFromHDC(dc, &mut graphics), 0);
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
            {
                let canvas = Canvas::new(graphics, dc);
                tables.instant = true;
                let mut ui = Ui::new(&canvas, &mut tables, 5_000);
                // The window's ground (as the shell's backdrop has it), and
                // its three bars as plain dark bands.
                let (top, side, bottom) = BARS;
                ui.c.fill_rect_argb([0, 0, width, height], with_alpha(kit::NIGHT, 1.0));
                ui.c.gradient_v_argb([side, top, width - side, height - top - bottom], 0x30281a3c, 0x00281a3c);
                ui.c.radial_glow(width - 60, -28, 560, 380, 0x34d8487e);
                ui.c.radial_glow(320, height + 40, 520, 320, 0x305a2a8a);
                ui.bound(area);
                match of {
                    Of::Choices(c) => draw(&mut ui, area, c),
                    Of::View(v) => paint(&mut ui, area, v),
                }
                ui.unbound();
                // (Only round the window's own area: another is a test of fit alone.)
                if area == AREA {
                    for band in [[0, 0, width, top], [0, top, side, height - top - bottom], [0, height - bottom, width, bottom]] {
                        ui.c.fill_rect_argb(band, 0xff110b1b);
                    }
                }
                ui.finish();
            }
            GdipDeleteGraphics(graphics);
            GdiFlush();
            if let Some(dir) = std::env::var_os("MUD_LAUNCHER_SHOTS").map(std::path::PathBuf::from) {
                let _ = std::fs::create_dir_all(&dir);
                let raw = std::slice::from_raw_parts(bits as *const u8, (width * height * 4) as usize);
                let _ = std::fs::write(dir.join(format!("{name}.bgra")), raw);
            }
            SelectObject(dc, old);
            DeleteObject(dib);
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
        }
        assert_eq!(tables.motion(), Motion::Still, "{name}: nothing moves once everything is at rest");
        (tables, CUT.with_borrow_mut(std::mem::take))
    }

    /// What the next run gets on a card of `maker`, as the window's own
    /// pictures have it.
    fn choices(maker: Maker) -> Choices {
        let here = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let c = Choices { exe: here, maker, fsr: 1, fsr4: true, framegen: true, cap: "16.667".into(), ..Choices::default() };
        if maker == Maker::NvidiaRtx { Choices { fsr: 2, dlss: true, cap: "8.333".into(), ..c } } else { c }
    }

    /// The page's view on a card of `maker`; the game chosen where `game`.
    fn view(maker: Maker, game: bool) -> View {
        let mut v = View::of(&choices(maker));
        v.game = game.then(|| r"D:\Games\Console library\The title\Programs\game.exe".to_owned());
        v
    }

    /// Whether the picture's regions hold one of the page's number `id`.
    fn has(tables: &Tables, id: u32) -> bool {
        tables.regions().iter().any(|r| r.hit == Hit::Page(id))
    }

    /// What every picture of the page must keep: its clickable places lie
    /// inside its area and none over another, Browse (or Change) is always
    /// there (the way to Settings went with "Next run" to the left panel,
    /// 2026-12-11), Browse below everything else (the game's row is the
    /// page's bottom, 2026-12-11), and no single line of text is cut. (The
    /// engine choice's halves went with CMAC for AMD, 2026-12-11: no region
    /// of theirs is left, `the_samples_show_what_they_say`.)
    fn check(name: &str, area: Rect, v: &View, tables: &Tables, cut: &[String]) {
        let _ = v;
        let regions = tables.regions();
        for (n, r) in regions.iter().enumerate() {
            assert_eq!(meet(r.at, area), Some(r.at), "{name}: {r:?} lies outside the page");
            for other in &regions[n + 1..] {
                assert_eq!(meet(r.at, other.at), None, "{name}: {r:?} and {other:?} overlap");
            }
        }
        assert!(has(tables, BROWSE), "{name}");
        let browse = regions.iter().find(|r| r.hit == Hit::Page(BROWSE)).map(|r| r.at[1]).unwrap_or_default();
        for r in regions.iter().filter(|r| r.hit != Hit::Page(BROWSE)) {
            assert!(r.at[1] + r.at[3] <= browse, "{name}: {r:?} stands below the game's row");
        }
        assert!(cut.is_empty(), "{name}: text cut: {cut:?}");
    }

    /// Every state the page has, on every kind of card: named, and as a
    /// view. (Since 2026-12-11 the line of state is not the page's: the
    /// states are the game chosen or not. An AMD card's CMAC and its greyed
    /// engine choice went with CMAC for AMD the same day.)
    fn states() -> Vec<(String, View)> {
        let mut all = Vec::new();
        for (card, maker) in [("nv", Maker::NvidiaRtx), ("amd", Maker::Amd), ("other", Maker::Other)] {
            all.push((format!("{card}-ready"), view(maker, true)));
            all.push((format!("{card}-choose"), view(maker, false)));
            // (The Series S's own state, the longest "Next run", went with
            // the card to the left panel, 2026-12-11.)
        }
        all
    }

    /// The big line of state and the sentence under it are gone, texts and
    /// all (2026-12-11, the user: "remove everything is in place ready to
    /// play thing, too messy"); the bottom bar keeps its own line.
    #[test]
    fn the_line_of_state_is_gone_and_the_bottom_bar_keeps_its_own() {
        use mudskipper_core::i18n;
        for key in ["launcher.home.sub.ready", "launcher.home.sub.choose", "launcher.home.sub.look", "launcher.home.sub.problem", "launcher.home.sub.checking", "launcher.home.checks.one", "launcher.home.checks.many"] {
            assert!(i18n::english(key).is_none(), "{key} is still in the catalog");
        }
        assert_eq!(i18n::english("launcher.ready.all"), Some("Ready to play"), "the bottom bar's line");
        let source = include_str!("page_home.rs");
        let (code, _) = source.split_once("mod tests {").unwrap_or((source, ""));
        assert!(!code.contains("headline_now") && !code.contains("\"launcher.ready."), "Home draws no line of state");
    }

    /// The game's row runs along the page's bottom, under the hero's column
    /// (2026-12-11, the user: "put the game chosen to bottom"); the column
    /// fits above it and stands in the middle of the room there, and of the
    /// page's width ("keep the logo and info centred", the same day); the
    /// logo is as large as the rest allows.
    #[test]
    fn the_game_row_is_at_the_bottom_and_the_column_fits_above_it() {
        for row_h in [DONE_H, 64, 80] {
            let l = layout(AREA, row_h);
            let [row_x, row_y, row_w, h] = l.row;
            assert_eq!((row_y + h, h), (AREA[1] + AREA[3] - ROW_BELOW, row_h), "{l:?}: at the page's bottom");
            assert_eq!(row_w, AREA[2] - 2 * PAGE_PAD, "{l:?}: the whole width");
            assert!(l.stack.end + ROW_ABOVE <= row_y, "{l:?}: the column above it");
            assert!(l.stack.top >= AREA[1] + 4, "{l:?}");
            // The column is the page's width: the logo in the page's middle.
            assert_eq!((l.x, l.column_w), (row_x, row_w), "{l:?}: centred");
            assert_eq!(l.x + l.column_w / 2, AREA[0] + AREA[2] / 2, "{l:?}: the page's middle");
        }
        // Little in the column: the logo at its largest, in the middle of
        // the room above the row.
        let roomy = layout(AREA, DONE_H);
        assert_eq!(roomy.stack.side, LOGO_MOST);
        let room = roomy.row[1] - ROW_ABOVE - AREA[1];
        assert_eq!(roomy.stack.top - AREA[1], AREA[1] + room - roomy.stack.end, "in the middle, up and down");
        // The lines follow each other, none over another.
        for s in [roomy.stack, layout(AREA, 80).stack, stack(0, 400)] {
            // (The opening theme's credit under the tag, 2026-12-12 late evening.)
            assert!(s.top + s.seen <= s.name && s.name < s.tag && s.tag + TAG_H <= s.credit && s.credit + CREDIT_H <= s.end, "{s:?}");
            assert_eq!(s.seen, (s.side as f32 * (LOGO_TO - LOGO_FROM)).round() as i32);
        }
        assert_eq!(stack(0, 100).side, LOGO_LEAST, "never smaller than its least");
    }

    /// Every state on every card, drawn: the pictures `home-...` (with
    /// `MUD_LAUNCHER_SHOTS`), and what each must keep.
    #[test]
    fn home_draws_every_state_on_every_card() {
        for (name, v) in states() {
            let (tables, cut) = picture(&format!("home-{name}"), None, AREA, Of::View(&v));
            check(&name, AREA, &v, &tables, &cut);
        }
        // A smaller area than the window gives: everything still inside it.
        let small = [40, 30, 860, 520];
        let v = view(Maker::Amd, false);
        let (tables, cut) = picture("home-small-area", None, small, Of::View(&v));
        check("small", small, &v, &tables, &cut);
        // The mouse over Browse.
        picture("home-hover-browse", Some(BROWSE), AREA, Of::View(&v));
    }

    /// The page as the window draws it, through `draw` and the samples the
    /// window's own pictures use.
    #[test]
    fn the_samples_show_what_they_say() {
        let amd = choices(Maker::Amd);
        // No card has an engine to choose since 2026-12-11 (CMAC for AMD
        // removed), and "Next run" with its way to Settings is the left
        // panel's since the same day: Home's only place is Browse.
        let only_ours = |tables: &Tables| tables.regions().iter().all(|r| matches!(r.hit, Hit::Page(BROWSE)));
        for n in 0..=3 {
            sample(n);
            let (tables, _) = picture(&format!("home-sample-{n}"), None, AREA, Of::Choices(&amd));
            assert!(has(&tables, BROWSE) && only_ours(&tables), "sample {n}");
        }
        let (tables, _) = picture("home-sample-3-nv", None, AREA, Of::Choices(&choices(Maker::NvidiaRtx)));
        assert!(has(&tables, BROWSE) && only_ours(&tables));
        sample(0);
    }

    /// Every state on every card in every language: nothing clickable
    /// outside the page or over another, and no single line cut. The
    /// pictures are `home-<language>-...` (with `MUD_LAUNCHER_SHOTS`).
    ///
    /// Not run with the others: the display language is one for the whole
    /// test process, and the other tests read English. Run it alone:
    /// `cargo test -p mudskipper home_in_every_language -- --ignored`.
    #[test]
    #[ignore = "changes the display language of the whole test process: run it alone"]
    fn home_in_every_language() {
        use mudskipper_core::i18n;
        let tags: Vec<&str> = i18n::languages().map(|(tag, _)| tag).collect();
        assert_eq!(tags.len(), 9);
        for tag in tags {
            i18n::set_language(tag);
            for (name, v) in states() {
                let name = format!("{tag}-{name}");
                let (tables, cut) = picture(&format!("home-{name}"), None, AREA, Of::View(&v));
                check(&name, AREA, &v, &tables, &cut);
            }
        }
        i18n::set_language("en");
    }
}
