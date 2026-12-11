//! The Home page (2026-12-10, the launcher rework; the user: Home "should be
//! cleaned up and maybe reworked, keeping a similar style possible but made
//! sleeker cooler"). Calm and clear, one screen, nothing to scroll:
//!
//! - **the hero**, in the middle where the logo always stood: the logo over
//!   a soft glow, the name, and the engine the next run plays with the
//!   version;
//! - **the engine choice** on an AMD card, under the hero: Mudskipper or
//!   Larp+ with its NEW tag and a sentence on each, greyed while something
//!   runs;
//! - **"Next run"** on the right, where the old Home had its current
//!   settings: what the next run gets, with a quiet "Change" that opens
//!   Settings;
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
use windows_sys::Win32::Graphics::Gdi::{DRAW_TEXT_FORMAT, DT_CENTER, DT_PATH_ELLIPSIS, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK};

use super::super::choices::Choices;
use super::kit::{BUTTON_H, Button, DIM, FAINT, INK, INK_DARK, Icon, LINE, ORANGE, PAGE_PAD, RADIUS, ROSE, ROSE_BRIGHT, Rect, SUBTEXT, TEAL, Ui, mix, with_alpha};

// The numbers of the page's clickable places (`click` gets them back).
/// Browse for the game, and "Change" once it is chosen.
const BROWSE: u32 = 1;
/// "Change" on the "Next run" card: opens Settings.
const SETTINGS: u32 = 2;
// (3, the link to PC Checks under the line of state, went with that line,
// 2026-12-11.)
/// The engine choice's two halves.
const ENGINE_MUDSKIPPER: u32 = 10;
const ENGINE_LARP: u32 = 11;

/// The "Next run" card's width, and the room between it and the hero's column.
const NEXT_W: i32 = 320;
const GAP: i32 = 32;
/// The card's heading, and a row of it.
const NEXT_HEAD: i32 = 52;
const ROW_STEP: i32 = 36;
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
/// The room between the engine and version and the engine choice.
const ENGINE_ABOVE: i32 = 22;
/// The game's row: what stands left of its text (the card's edge, the
/// number, a gap), and its height once the game is chosen.
const STEP_LEAD: i32 = 16 + 28 + 14;
const DONE_H: i32 = 48;
/// The game's row along the page's bottom (2026-12-11): the room kept
/// between it and what stands above it, and under it (above the bottom bar).
const ROW_ABOVE: i32 = 20;
const ROW_BELOW: i32 = 24;
/// The engine choice: what each engine is (catalog keys; Mudskipper, then
/// Larp+), and how far the NEW tag hangs under the choice.
const ENGINE_TEXT: [&str; 2] = ["launcher.home.engine.mudskipper", "launcher.home.engine.larp"];
const NEW_OVER: i32 = 10;

/// The engine choice an AMD card has, as the page shows it.
struct Engine {
    /// Mudskipper, then Larp+.
    names: [String; 2],
    /// Larp+ is the one chosen.
    larp: bool,
    /// False while something runs: shown greyed, not clickable.
    enabled: bool,
}

/// Everything the page shows, gathered once per paint ([`View::of`]; the
/// tests make it by hand for every state). (The line of state, its colour
/// and PC Checks' count went with the line, 2026-12-11.)
struct View {
    /// The engine the next run plays, and the launcher's version.
    engine_tag: &'static str,
    version: &'static str,
    /// Where the chosen game is; `None` until it is chosen.
    game: Option<String>,
    /// `None` on any card but an AMD one.
    engine: Option<Engine>,
    /// What the next run gets: name, value, the value's colour.
    rows: Vec<(String, String, u32)>,
}

impl View {
    /// The page for the choices `c`, as things are now. Safe in `draw`:
    /// nothing here takes the window.
    fn of(c: &Choices) -> View {
        View {
            engine_tag: super::engine_tag(c),
            version: super::version(),
            game: super::game_chosen(c).then(|| c.exe.clone()),
            engine: super::engine_choice(c).map(|e| Engine { names: e.names, larp: e.larp, enabled: e.enabled }),
            rows: super::next_run_rows(c),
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
    engine: i32,
    /// Where the column ends.
    end: i32,
}

/// Lays the hero's column out in an area from `top`, `room` high: the logo
/// as large as the rest allows (between [`LOGO_LEAST`] and [`LOGO_MOST`]),
/// and the whole column in the middle, up and down. `engine_h` is the
/// height of the engine choice (0 where there is none). (The line of state
/// and the game's row no longer stand in the column, 2026-12-11.)
fn stack(top: i32, room: i32, engine_h: i32) -> Stack {
    let words = NAME_ABOVE + NAME_H + TAG_H;
    let below = if engine_h > 0 { ENGINE_ABOVE + engine_h } else { 0 };
    let band = LOGO_TO - LOGO_FROM;
    let side = (((room - 2 * EDGE - words - below) as f32 / band) as i32).clamp(LOGO_LEAST, LOGO_MOST);
    let seen = (side as f32 * band).round() as i32;
    let all = seen + words + below;
    let from = top + ((room - all) / 2).max(4);
    let name = from + seen + NAME_ABOVE;
    let tag = name + NAME_H;
    let engine = tag + TAG_H + ENGINE_ABOVE;
    Stack { side, seen, top: from, name, tag, engine, end: from + all }
}

/// The height of the "Next run" card for `rows` rows.
fn next_h(rows: usize) -> i32 {
    NEXT_HEAD + rows as i32 * ROW_STEP + 8
}

/// Where everything on the page stands (2026-12-11): the hero's column on
/// the left and "Next run" on the right, both in the middle of the room
/// above the game's row, which runs along the page's bottom the whole width.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Layout {
    /// The column's left and width.
    x: i32,
    column_w: i32,
    stack: Stack,
    /// The "Next run" card.
    card: Rect,
    /// The game's row.
    row: Rect,
}

/// The page's layout in `area` (layout units) for a game's row `row_h`
/// high, an engine choice `engine_h` high (0: none) and a "Next run" card of
/// `rows` rows.
fn layout(area: Rect, row_h: i32, engine_h: i32, rows: usize) -> Layout {
    let [ax, ay, aw, ah] = area;
    let (x, w) = (ax + PAGE_PAD, aw - 2 * PAGE_PAD);
    let next_w = NEXT_W.min(w * 2 / 5);
    let column_w = w - next_w - GAP;
    let row = [x, ay + ah - ROW_BELOW - row_h, w, row_h];
    let room = row[1] - ROW_ABOVE - ay;
    let card_h = next_h(rows);
    Layout {
        x,
        column_w,
        stack: stack(ay, room, engine_h),
        card: [x + w - next_w, ay + ((room - card_h) / 2).max(4), next_w, card_h],
        row,
    }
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
    #[cfg(test)]
    let view = sampled_view(view);
    paint(ui, area, &view);
}

/// The page for `v` in `area`: the hero's column with the engine choice
/// under it and "Next run" on the right, both in the middle of the room
/// above the game's row along the bottom.
fn paint(ui: &mut Ui, area: Rect, v: &View) {
    let w = area[2] - 2 * PAGE_PAD;
    // (The column's width does not hang on the heights measured here.)
    let column_w = layout(area, 0, 0, 0).column_w;
    let row_h = step_height(ui, w, v.game.is_some());
    let engine_h = v.engine.as_ref().map_or(0, |e| engine_height(ui, column_w, e));
    let l = layout(area, row_h, engine_h, v.rows.len());

    hero(ui, l.x, l.column_w, &l.stack, v);
    if let Some(e) = &v.engine {
        engine(ui, l.x, l.stack.engine, l.column_w, e);
    }
    next_run(ui, l.card, v);
    step(ui, l.row, v);
}

/// The hero, in the middle of the column from `x`, `w` wide: the logo over
/// a soft glow, the name, and the engine the next run plays with the
/// version. (The line of state and the sentence under it, which stood
/// here, went on 2026-12-11.)
fn hero(ui: &mut Ui, x: i32, w: i32, s: &Stack, v: &View) {
    let c = ui.c;
    let cx = x + w / 2;
    // The glow: dusk rose behind the mudskipper, a warmer light where it
    // stands, and a thin horizon under it that fades out to both sides.
    c.radial_glow(cx, s.top + s.seen / 2, s.side * 3 / 4, s.seen, 0x30ff72a8);
    c.radial_glow(cx, s.top + s.seen, s.side / 2, s.seen / 2, 0x26ff9e5c);
    let (ground, half) = (s.top + s.seen + 1, s.side * 11 / 20);
    c.gradient_h_argb([cx - half, ground, half, 1], 0, with_alpha(ROSE_BRIGHT, 0.0), with_alpha(ROSE_BRIGHT, 0.60));
    c.gradient_h_argb([cx, ground, half, 1], 0, with_alpha(ROSE_BRIGHT, 0.60), with_alpha(ORANGE, 0.0));
    c.image(super::logo(), [cx - s.side / 2, s.top - (s.side as f32 * LOGO_FROM).round() as i32, s.side, s.side]);

    // The name (the launcher's own, in its heading face), then the engine
    // and the version on one line, as a group in the middle.
    c.heading("MUDSKIPPER", [x, s.name, w, NAME_H], 30, INK, LINE | DT_CENTER);
    let (tag_w, version_w) = (c.text_width(v.engine_tag, 13, 600), c.text_width(v.version, 13, 400));
    let from = cx - (tag_w + 22 + version_w) / 2;
    c.text(v.engine_tag, [from, s.tag, tag_w + 2, TAG_H], 13, 600, ROSE, LINE);
    c.text("\u{b7}", [from + tag_w, s.tag, 22, TAG_H], 13, 400, FAINT, LINE | DT_CENTER);
    c.text(v.version, [from + tag_w + 22, s.tag, version_w + 2, TAG_H], 13, 400, DIM, LINE);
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

/// The engine choice's text width in one half of a column `w` wide, and
/// the height of its two halves.
fn engine_sizes(ui: &Ui, w: i32) -> (i32, i32) {
    let text_w = (w / 2 - 44 - 18).max(80);
    let text_h = ENGINE_TEXT.iter().map(|key| ui.c.text_height(t(key), text_w, 13, 400)).max().unwrap_or(0);
    (text_w, 14 + 22 + 2 + text_h + 16)
}

/// The engine choice's height in a column `w` wide: its halves, the NEW
/// tag under them, and the line that says why it is greyed where it is.
fn engine_height(ui: &Ui, w: i32, e: &Engine) -> i32 {
    engine_sizes(ui, w).1 + NEW_OVER + if e.enabled { 0 } else { 6 + 20 }
}

/// The engine choice of an AMD card at `x`, `y`, `w` wide: a two-part
/// control, Mudskipper and Larp+, each half with its mark, its name and one
/// sentence on what it is; the one chosen is tinted in the accent, the
/// other is a click away. The NEW tag hangs under Larp+. Greyed, and not
/// clickable, while something runs, with a line that says so.
fn engine(ui: &mut Ui, x: i32, y: i32, w: i32, e: &Engine) {
    let (text_w, h) = engine_sizes(ui, w);
    let half = w / 2;
    ui.card([x, y, w, h]);
    for (n, id) in [ENGINE_MUDSKIPPER, ENGINE_LARP].into_iter().enumerate() {
        let chosen = usize::from(e.larp) == n;
        let left = x + n as i32 * half;
        let place = [left + 4, y + 4, half - 8, h - 8];
        let hover = if e.enabled && !chosen { ui.hit(place, id) } else { 0.0 };
        if chosen {
            let (tint, fill, edge) = if e.enabled { (ROSE, 0.14, 0.55) } else { (0xffffff, 0.06, 0.14) };
            ui.c.round_argb(place, RADIUS - 3, with_alpha(tint, fill));
            ui.c.stroke_round_argb(place, RADIUS - 3, 1.0, with_alpha(tint, edge));
        } else if hover > 0.01 {
            ui.c.round_argb(place, RADIUS - 3, with_alpha(0xffffff, 0.07 * hover));
        }
        let lit = |from: u32, to: u32| mix(0xff00_0000 | from, 0xff00_0000 | to, hover) & 0x00ff_ffff;
        let (mark, name_ink, text_ink) = match (e.enabled, chosen) {
            (true, true) => (ROSE_BRIGHT, INK, SUBTEXT),
            (true, false) => (lit(DIM, INK), lit(SUBTEXT, INK), lit(DIM, SUBTEXT)),
            (false, true) => (FAINT, DIM, FAINT),
            (false, false) => (FAINT, FAINT, FAINT),
        };
        // The mark: a ring, filled for the one chosen.
        let (mark_x, mark_y) = (left as f32 + 26.0, y as f32 + 25.0);
        ui.c.ring_f(mark_x, mark_y, 7.0, 1.5, with_alpha(mark, 1.0));
        if chosen {
            ui.c.circle_f(mark_x, mark_y, 3.5, with_alpha(mark, 1.0));
        }
        line(ui, &e.names[n], [left + 44, y + 14, text_w, 22], 15, 600, name_ink, LINE);
        ui.c.text(t(ENGINE_TEXT[n]), [left + 44, y + 38, text_w, h - 54], 13, 400, text_ink, DT_WORDBREAK);
    }
    // NEW, under Larp+: on the choice's lower edge, in the middle of its half.
    let new = t("launcher.engine.new");
    let new_w = ui.c.text_width(new, 12, 700) + 18;
    let tag = [x + half + (half - new_w) / 2, y + h - 20 + NEW_OVER, new_w, 20];
    if e.enabled {
        ui.c.gradient_h_argb(tag, 10, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
    } else {
        ui.c.round_argb(tag, 10, 0xff2b2138);
        ui.c.stroke_round_argb(tag, 10, 1.0, 0x1cffffff);
    }
    ui.c.text(new, [tag[0], tag[1] - 1, tag[2], tag[3]], 12, 700, if e.enabled { INK_DARK } else { FAINT }, LINE | DT_CENTER);
    if !e.enabled {
        line(ui, t("launcher.home.engine.busy"), [x, y + h + NEW_OVER + 6, w, 20], 13, 400, DIM, LINE | DT_CENTER);
    }
}

/// "Next run" in `at`: a card of what the next run gets, each a name and
/// its value in the value's own colour, and a quiet "Change" in its heading
/// that opens Settings.
fn next_run(ui: &mut Ui, at: Rect, v: &View) {
    let [x, y, w, _] = at;
    ui.card(at);
    let change = Button::link(t("launcher.home.change"));
    let change_w = ui.button_w(&change);
    line(ui, t("launcher.home.next.title"), [x + 18, y + 14, w - 36 - change_w - 12, 24], 15, 600, INK, LINE);
    ui.button([x + w - 18 - change_w, y + 8, change_w, BUTTON_H], &change, SETTINGS);
    ui.hairline(x + 1, y + NEXT_HEAD - 3, w - 2);
    let mut row_y = y + NEXT_HEAD;
    for (n, (name, value, ink)) in v.rows.iter().enumerate() {
        // The value keeps its width; the name has the rest.
        let value_w = ui.c.text_width(value, 13, 600).min(w - 36 - 72);
        line(ui, name, [x + 18, row_y, w - 36 - value_w - 14, ROW_STEP], 13, 400, SUBTEXT, LINE);
        line(ui, value, [x + w - 18 - value_w - 4, row_y, value_w + 4, ROW_STEP], 13, 600, *ink, LINE | DT_RIGHT);
        if n + 1 < v.rows.len() {
            ui.hairline(x + 18, row_y + ROW_STEP - 1, w - 36);
        }
        row_y += ROW_STEP;
    }
}

/// A click on one of this page's own regions: `id` is the number the page
/// gave when it drew it. The window paints again afterwards.
pub(super) fn click(window: HWND, id: u32, c: &Choices) {
    let _ = c;
    match id {
        BROWSE => super::browse(window),
        SETTINGS => super::open_settings(window, super::Tab::Graphics),
        ENGINE_MUDSKIPPER => super::choose_engine(window, false),
        ENGINE_LARP => super::choose_engine(window, true),
        _ => {}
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
/// - 0: as it is.
/// - 1: Larp+ chosen (on an AMD card). (The window's picture after it shows
///   its bottom bar all green: PC Checks keeps its own count, so the two agree.)
/// - 2: something runs: the engine choice greyed (on an AMD card).
/// - 3: Larp+ chosen (on an AMD card) and the game not chosen yet.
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
    let n = SAMPLE.get();
    let mut c = c.clone();
    if matches!(n, 1 | 3) && c.maker == super::super::choices::Maker::Amd {
        c.amd_larp = true;
    }
    if n == 3 {
        c.exe.clear();
    }
    c
}

/// The page as the sample has it ([`sample`]).
#[cfg(test)]
fn sampled_view(mut view: View) -> View {
    // Every sample but 2 is drawn with nothing running: the engine choice is
    // usable whatever another test in the same process is doing at that
    // moment (a job it starts sets the launcher's busy flag, which
    // `engine_choice` reads). Found 2026-12-10 when Home met the shell's tests.
    if let Some(e) = &mut view.engine {
        e.enabled = SAMPLE.get() != 2;
    }
    view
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
    fn choices(maker: Maker, larp: bool) -> Choices {
        let here = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let c = Choices { exe: here, maker, amd_larp: larp, fsr: 1, fsr4: true, framegen: true, cap: "16.667".into(), ..Choices::default() };
        if maker == Maker::NvidiaRtx { Choices { fsr: 2, dlss: true, cap: "8.333".into(), ..c } } else { c }
    }

    /// The page's view on a card of `maker`; the game chosen where `game`.
    fn view(maker: Maker, larp: bool, game: bool) -> View {
        let mut v = View::of(&choices(maker, larp));
        v.game = game.then(|| r"D:\Games\Console library\The title\Programs\game.exe".to_owned());
        v
    }

    /// Whether the picture's regions hold one of the page's number `id`.
    fn has(tables: &Tables, id: u32) -> bool {
        tables.regions().iter().any(|r| r.hit == Hit::Page(id))
    }

    /// What every picture of the page must keep: its clickable places lie
    /// inside its area and none over another, Browse (or Change) and the
    /// way to Settings are always there, Browse below everything else (the
    /// game's row is the page's bottom, 2026-12-11), the engine choice only
    /// on an AMD card and only while nothing runs (the half not chosen), and
    /// no single line of text is cut.
    fn check(name: &str, area: Rect, v: &View, tables: &Tables, cut: &[String]) {
        let regions = tables.regions();
        for (n, r) in regions.iter().enumerate() {
            assert_eq!(meet(r.at, area), Some(r.at), "{name}: {r:?} lies outside the page");
            for other in &regions[n + 1..] {
                assert_eq!(meet(r.at, other.at), None, "{name}: {r:?} and {other:?} overlap");
            }
        }
        assert!(has(tables, BROWSE) && has(tables, SETTINGS), "{name}");
        let browse = regions.iter().find(|r| r.hit == Hit::Page(BROWSE)).map(|r| r.at[1]).unwrap_or_default();
        for r in regions.iter().filter(|r| r.hit != Hit::Page(BROWSE)) {
            assert!(r.at[1] + r.at[3] <= browse, "{name}: {r:?} stands below the game's row");
        }
        let (mudskipper, larp) = (has(tables, ENGINE_MUDSKIPPER), has(tables, ENGINE_LARP));
        match &v.engine {
            Some(e) if e.enabled => assert_eq!((mudskipper, larp), (e.larp, !e.larp), "{name}: the other engine is a click away"),
            _ => assert!(!mudskipper && !larp, "{name}: no engine to choose"),
        }
        assert!(cut.is_empty(), "{name}: text cut: {cut:?}");
    }

    /// Every state the page has, on every kind of card: named, and as a
    /// view. (Since 2026-12-11 the line of state is not the page's: the
    /// states are the game chosen or not, and something running.)
    fn states() -> Vec<(String, View)> {
        let mut all = Vec::new();
        for (card, maker, larp) in [("nv", Maker::NvidiaRtx, false), ("amd", Maker::Amd, false), ("amd-larp", Maker::Amd, true), ("other", Maker::Other, false)] {
            all.push((format!("{card}-ready"), view(maker, larp, true)));
            all.push((format!("{card}-choose"), view(maker, larp, false)));
            // Something runs: the engine choice greyed, on a card that has one.
            let mut working = view(maker, larp, true);
            if let Some(e) = &mut working.engine {
                e.enabled = false;
            }
            all.push((format!("{card}-working"), working));
            // The Series S adds a row to "Next run": the longest card.
            let mut series_s = View::of(&Choices { series_s: true, ..choices(maker, larp) });
            series_s.game = None;
            all.push((format!("{card}-choose-series-s"), series_s));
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

    /// The game's row runs along the page's bottom, under the hero's column,
    /// the engine choice and "Next run" (2026-12-11, the user: "put the game
    /// chosen to bottom"); the column fits above it and stands in the middle
    /// of the room there; the logo is as large as the rest allows.
    #[test]
    fn the_game_row_is_at_the_bottom_and_the_column_fits_above_it() {
        for (row_h, engine_h, rows) in [(DONE_H, 0, 6), (64, 0, 7), (DONE_H, 128, 8), (80, 154, 8)] {
            let l = layout(AREA, row_h, engine_h, rows);
            let [_, row_y, row_w, h] = l.row;
            assert_eq!((row_y + h, h), (AREA[1] + AREA[3] - ROW_BELOW, row_h), "{l:?}: at the page's bottom");
            assert_eq!(row_w, AREA[2] - 2 * PAGE_PAD, "{l:?}: the whole width");
            assert!(l.stack.end + ROW_ABOVE <= row_y, "{l:?}: the column above it");
            assert!(engine_h == 0 || l.stack.engine + engine_h <= l.stack.end, "{l:?}: the engine choice in the column");
            assert!(l.card[1] + l.card[3] + ROW_ABOVE <= row_y && l.card[1] >= AREA[1], "{l:?}: Next run above it");
            assert!(l.stack.top >= AREA[1] + 4, "{l:?}");
        }
        // Little in the column (an NVIDIA card): the logo at its largest, in
        // the middle of the room above the row.
        let roomy = layout(AREA, DONE_H, 0, 6);
        assert_eq!(roomy.stack.side, LOGO_MOST);
        let room = roomy.row[1] - ROW_ABOVE - AREA[1];
        assert_eq!(roomy.stack.top - AREA[1], AREA[1] + room - roomy.stack.end, "in the middle, up and down");
        // The lines follow each other, none over another.
        for s in [roomy.stack, layout(AREA, 80, 154, 8).stack, stack(0, 400, 0)] {
            assert!(s.top + s.seen <= s.name && s.name < s.tag && s.tag < s.engine, "{s:?}");
            assert_eq!(s.seen, (s.side as f32 * (LOGO_TO - LOGO_FROM)).round() as i32);
        }
        assert_eq!(stack(0, 100, 0).side, LOGO_LEAST, "never smaller than its least");
        assert_eq!(next_h(7), NEXT_HEAD + 7 * ROW_STEP + 8);
    }

    /// Every state on every card, drawn: the pictures `home-...` (with
    /// `MUD_LAUNCHER_SHOTS`), and what each must keep.
    #[test]
    fn home_draws_every_state_on_every_card() {
        for (name, v) in states() {
            let (tables, cut) = picture(&format!("home-{name}"), None, AREA, Of::View(&v));
            check(&name, AREA, &v, &tables, &cut);
            assert_eq!(v.engine.is_some(), name.starts_with("amd"), "{name}: the engine choice is an AMD card's");
            assert!((6..=8).contains(&v.rows.len()), "{name}: {} rows", v.rows.len());
        }
        // A smaller area than the window gives: everything still inside it.
        let small = [40, 30, 860, 520];
        let v = view(Maker::Amd, true, false);
        let (tables, cut) = picture("home-small-area", None, small, Of::View(&v));
        check("small", small, &v, &tables, &cut);
        // The mouse over the engine not chosen, and over Browse.
        let v = view(Maker::Amd, false, false);
        picture("home-hover-larp", Some(ENGINE_LARP), AREA, Of::View(&v));
        picture("home-hover-browse", Some(BROWSE), AREA, Of::View(&v));
    }

    /// The page as the window draws it, through `draw` and the samples the
    /// window's own pictures use.
    #[test]
    fn the_samples_show_what_they_say() {
        let amd = choices(Maker::Amd, false);
        // 0, as it is: Mudskipper chosen, so Larp+ is the click; the game is there.
        sample(0);
        let (tables, _) = picture("home-sample-0", None, AREA, Of::Choices(&amd));
        assert!(has(&tables, ENGINE_LARP) && !has(&tables, ENGINE_MUDSKIPPER) && has(&tables, BROWSE));
        // 1: Larp+ chosen, so Mudskipper is the click.
        sample(1);
        let (tables, _) = picture("home-sample-1", None, AREA, Of::Choices(&amd));
        assert!(has(&tables, ENGINE_MUDSKIPPER) && !has(&tables, ENGINE_LARP));
        // 2: something runs, the engine choice greyed.
        sample(2);
        let (tables, _) = picture("home-sample-2", None, AREA, Of::Choices(&amd));
        assert!(!has(&tables, ENGINE_MUDSKIPPER) && !has(&tables, ENGINE_LARP));
        // 3: Larp+ and no game: the game's row offers Browse at the bottom.
        sample(3);
        let (tables, _) = picture("home-sample-3", None, AREA, Of::Choices(&amd));
        assert!(has(&tables, ENGINE_MUDSKIPPER) && has(&tables, BROWSE));
        // An NVIDIA card has no engine to choose, whatever the sample.
        let (tables, _) = picture("home-sample-3-nv", None, AREA, Of::Choices(&choices(Maker::NvidiaRtx, false)));
        assert!(!has(&tables, ENGINE_MUDSKIPPER) && !has(&tables, ENGINE_LARP) && has(&tables, SETTINGS) && has(&tables, BROWSE));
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
