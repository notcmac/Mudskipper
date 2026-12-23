//! The Console (2026-12-10, the launcher rework; a tab of the Settings page
//! since 2026-12-11, the user: "console move to settings as a tab next to
//! games and tools"): what the game and the
//! launcher's jobs print, shown as it happens. Modelled on the Console page
//! of vodka's launcher (skuza-oss/vodka, GPL-3.0-or-later, f779d93,
//! `launcher/src/main.ts`: a toolbar over a monospace log that follows its
//! newest line, with a button back to it), in our own look. Its
//! All/Game/Shaders filter and its count of lines are left out, at the
//! user's word. The lines themselves are `launcher\console.rs`'s.
//!
//! The page keeps its own state in its own statics. `draw` runs while the
//! window's state is locked: it must not call the window's own functions
//! (`super::status`, `super::say`); `click` and `wheel` may.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, Once};

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{DRAW_TEXT_FORMAT, DT_NOCLIP, DT_SINGLELINE, DT_VCENTER};

use super::super::choices::Choices;
use super::super::console::{self, Level, Line};
use super::ask;
use super::kit::{self, BUTTON_H, Button, Face, Icon, Rect, Tone, Ui};

/// The log's scroll view, as the kit knows it.
const VIEW: &str = "console";
/// The page's own places to click (`click` gets the number back).
const AUTO_SCROLL: u32 = 1;
const COPY: u32 = 2;
const CLEAR: u32 = 3;
const OPEN_LOGS: u32 = 4;
const JUMP: u32 = 5;
/// The bug report's button (2026-12-11).
const BUG_REPORT: u32 = 6;
/// "Copy diagnostics" (2026-12-22, `super::copy_report`).
const COPY_REPORT: u32 = 7;
/// The size of the log's text and the height of one row of it.
const SIZE: i32 = 13;
const ROW_H: i32 = 19;
/// The log's margin left and right inside its panel, and above its first
/// and under its last line.
const PAD: i32 = 14;
const EDGE: i32 = 8;
/// The columns a line's time takes: `HH:MM:SS` and a gap of two.
const TIME_COLS: usize = 10;
/// The fewest columns the text is wrapped to, however narrow the page.
const FEWEST_COLS: usize = 16;
/// The panel's ground: darker than the page, so that the lines stand out
/// (this colour, two fifths of it over the page).
const GROUND_RGB: u32 = 0x0a0612;
/// How far the log's top and bottom edges fade where it goes on beyond them.
const FADE: i32 = 18;
/// One row of the log: not cut at its box's edge (the scroll view cuts).
const ROW: DRAW_TEXT_FORMAT = DT_SINGLELINE | DT_VCENTER | DT_NOCLIP;
/// A run of one character whose width gives a column's, to a fraction.
const RULER: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// Auto-scroll: the log keeps to its newest line.
static AUTO: AtomicBool = AtomicBool::new(true);
/// How far down the log was at the last paint (layout units), and the
/// furthest it could go.
static OFFSET: AtomicI32 = AtomicI32::new(0);
static MOST: AtomicI32 = AtomicI32::new(0);
/// The rows each line takes, kept from paint to paint ([`Laid`]).
static LAID: Mutex<Laid> = Mutex::new(Laid::new());

/// The columns `ch` takes in the monospace face: two for the wide
/// characters of East Asian writing (drawn from another font, about twice as
/// wide), one for everything else.
fn columns_of(ch: char) -> usize {
    let wide = matches!(
        ch as u32,
        0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe30..=0xfe4f | 0xff00..=0xff60 | 0xffe0..=0xffe6 | 0x1f300..=0x1faff | 0x20000..=0x3fffd
    );
    if wide { 2 } else { 1 }
}

/// `text` in rows of `cols` columns at most, each given to `row` in turn. A
/// row ends after a space where that leaves it half full or more, else in
/// the middle of a long word (a path, a hash). An empty text is one row.
fn wrap<'a>(text: &'a str, cols: usize, mut row: impl FnMut(&'a str)) {
    let cols = cols.max(FEWEST_COLS);
    let (mut start, mut used) = (0, 0);
    // The last space of the row: where the text goes on after it, and the
    // columns used up to there.
    let mut space: Option<(usize, usize)> = None;
    for (at, ch) in text.char_indices() {
        let wide = columns_of(ch);
        if used + wide > cols && at > start {
            let (cut, kept) = match space {
                Some((cut, kept)) if kept * 2 >= cols => (cut, kept),
                _ => (at, used),
            };
            row(&text[start..cut]);
            start = cut;
            used -= kept;
            space = None;
        }
        used += wide;
        if ch == ' ' {
            space = Some((at + 1, used));
        }
    }
    row(&text[start..]);
}

/// How many bytes at the start of `text` are an engine log line's own date
/// and time with the spaces after it (`2026-12-10T21:04:11.105300Z  INFO
/// ...`: up to `INFO`); 0 where it does not begin with one.
fn stamp_len(text: &str) -> usize {
    let b = text.as_bytes();
    let dated = b.len() > 19
        && b[..4].iter().all(u8::is_ascii_digit)
        && [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')].iter().all(|&(at, sign)| b[at] == sign);
    if !dated {
        return 0;
    }
    let end = text.find(' ').unwrap_or(text.len());
    end + text[end..].bytes().take_while(|&c| c == b' ').count()
}

/// How many rows `text` takes in `cols` columns ([`wrap`]).
fn rows_of(text: &str, cols: usize) -> u32 {
    let mut rows = 0;
    wrap(text, cols, |_| rows += 1);
    rows
}

/// The rows each line of the console takes at a width, kept from paint to
/// paint: the console holds thousands of lines and the window may paint
/// sixty times a second, so only lines that are new are wrapped again.
struct Laid {
    /// The columns the lines were wrapped to.
    cols: usize,
    /// The number (`Line::seq`) of the line `rows` begins with.
    first_seq: u64,
    rows: VecDeque<u32>,
}

impl Laid {
    const fn new() -> Laid {
        Laid { cols: 0, first_seq: 0, rows: VecDeque::new() }
    }

    /// Brings the rows up to `lines` at `cols` columns. Returns the rows of
    /// the lines that went from the front since the last time (the console
    /// keeps the newest few thousand): a view that is not following moves up
    /// by them, so that what is being read stays in its place.
    ///
    /// The lines are numbered one after the other, and a line never changes
    /// once another has come after it; the last one may (a `PROGRESS` row
    /// counts up in place), so that one is always wrapped again.
    fn take_in(&mut self, lines: &[Line], cols: usize) -> u32 {
        let Some(first) = lines.first() else {
            *self = Laid::new();
            return 0;
        };
        let known = self.cols == cols && (self.first_seq..self.first_seq + self.rows.len() as u64).contains(&first.seq);
        let mut gone = 0;
        if known {
            for _ in self.first_seq..first.seq {
                gone += self.rows.pop_front().unwrap_or(0);
            }
            self.rows.pop_back();
            self.rows.truncate(lines.len());
        } else {
            // Another width, the first paint, or a console emptied since.
            self.rows.clear();
        }
        self.cols = cols;
        self.first_seq = first.seq;
        for line in &lines[self.rows.len()..] {
            self.rows.push_back(rows_of(&line.text, cols));
        }
        gone
    }
}

/// What a paint does about Auto-scroll ([`turn`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    /// Nothing: it is as the player left it.
    Stay,
    /// Keep to the end again: the kit let go of it, but everything fits, so
    /// there was nowhere to scroll away to.
    Hold,
    /// Off: the wheel or the thumb took the log away from its newest line.
    Off,
    /// On again: the player scrolled back down to the newest line.
    On,
}

/// Auto-scroll after what the mouse did since the last paint. `auto`: it is
/// on. `sticks`: the kit is keeping the view to its end (it lets go when the
/// wheel or the thumb moves the view up). `offset` of `most`: how far down
/// the view is now and the furthest it can go; `before`: where it was at the
/// last paint.
///
/// Turned off by hand at the newest line it stays off (the view has not
/// moved); it comes back on only when the view is brought down to the end.
fn turn(auto: bool, sticks: bool, offset: i32, most: i32, before: i32) -> Turn {
    if auto && !sticks {
        if most == 0 { Turn::Hold } else { Turn::Off }
    } else if !auto && most > 0 && offset >= most && offset > before {
        Turn::On
    } else {
        Turn::Stay
    }
}

/// Draws the console in `area` (layout units: the room under the Settings
/// page's sub-tabs since 2026-12-11, the user: "console move to settings as
/// a tab next to games and tools"; a page of its own with its own header
/// before) for the choices `c`. Called at every paint.
pub(super) fn draw(ui: &mut Ui, area: Rect, c: &Choices) {
    // (The same on every card and engine: it shows whatever the run printed.)
    let _ = c;
    // (Settings' header names the page; the tab's own line says what it is.)
    let [x, y, w, h] = area;
    // Asked at every paint: that is also what lets the console tell the
    // window of the next lines (`console::lines`).
    let lines = console::lines();
    // The log's panel: under the toolbar, down to a margin over the bottom.
    let panel = [x, y + BUTTON_H + 12, w, (h - BUTTON_H - 12 - 20).max(ROW_H * 3)];
    let (auto, jump) = if lines.is_empty() {
        ui.empty(panel, Icon::Terminal, t("launcher.console.empty.title"), t("launcher.console.empty.text"));
        (AUTO.load(Ordering::Relaxed), false)
    } else {
        log(ui, panel, &lines)
    };
    toolbar(ui, [x, y, w, BUTTON_H], auto, !lines.is_empty());
    // Away from the newest line: a button back to it, over the log's corner
    // (vodka's "Jump to latest").
    if jump {
        let back = Button::primary(t("launcher.console.jump")).icon(Icon::Down);
        let back_w = ui.button_w(&back);
        let at = [panel[0] + panel[2] - back_w - 26, panel[1] + panel[3] - BUTTON_H - 18, back_w, BUTTON_H];
        // (A soft dark edge around it, in three steps, so the lines under
        // it do not run into it.)
        for (out, alpha) in [(16, 0.30), (11, 0.45), (6, 0.60)] {
            ui.c.round_argb([at[0] - out, at[1] - out, at[2] + 2 * out, at[3] + 2 * out], 8 + out, kit::with_alpha(GROUND_RGB, alpha));
        }
        ui.button(at, &back, JUMP);
    }
}

/// The toolbar in `at`: Auto-scroll on the left (lit while it is on), then
/// Copy, Clear, Copy diagnostics, Open logs folder and Bug report on the
/// right. `some`: there are lines (Copy and Clear have something to do).
fn toolbar(ui: &mut Ui, at: Rect, auto: bool, some: bool) {
    let [x, y, w, _] = at;
    let follow = Button::secondary(t("launcher.console.auto_scroll")).icon(Icon::Down).active(auto);
    let copy = Button::secondary(t("launcher.console.copy")).icon(Icon::Copy).enabled(some);
    let clear = Button::secondary(t("launcher.console.clear")).icon(Icon::Delete).enabled(some);
    let logs = Button::secondary(t("launcher.console.open_logs")).icon(Icon::Folder);
    // Beside Open logs folder (2026-12-11, the user: "the button will be in
    // the new console tab in there next to open logs folder"): one zip of
    // the logs a bug report needs, on the Desktop (`super::bug_report`). It
    // was a row of the Game & tools tab before.
    let report = Button::primary(t("launcher.bug_report.label")).icon(Icon::Page);
    // With the two that are for someone who helps (2026-12-22, from vodka
    // v0.9.0's "Copy diagnostics"): the short text for a chat, where the bug
    // report is the zip. It has something to say with an empty console too
    // (the PC, the choices, the last failure kept).
    let short = Button::secondary(t("launcher.console.copy_report")).icon(Icon::Pc);
    let all = [(&follow, AUTO_SCROLL), (&copy, COPY), (&clear, CLEAR), (&short, COPY_REPORT), (&logs, OPEN_LOGS), (&report, BUG_REPORT)];
    let gaps = (all.len() as i32 - 1) * 8;
    let natural = all.iter().map(|(b, _)| ui.button_w(b)).sum::<i32>() + gaps;
    if natural > w {
        // A page narrower than its buttons: equal shares of the row, the
        // labels cut where they do not fit.
        let each = ((w - gaps) / all.len() as i32).max(0);
        for (n, (b, id)) in all.into_iter().enumerate() {
            ui.button([x + n as i32 * (each + 8), y, each, BUTTON_H], b, id);
        }
        return;
    }
    ui.button([x, y, ui.button_w(&follow), BUTTON_H], &follow, AUTO_SCROLL);
    let mut right = x + w;
    for (b, id) in [(&report, BUG_REPORT), (&logs, OPEN_LOGS), (&short, COPY_REPORT), (&clear, CLEAR), (&copy, COPY)] {
        right = ui.button_right(right, y, b, id);
    }
}

/// The log in `panel`: every line with its time, long ones wrapped,
/// warnings amber and errors red, in a view that scrolls and keeps to the
/// newest line while Auto-scroll is on. Returns whether Auto-scroll is on
/// after this paint, and whether the view is away from the newest line with
/// it off (the button back is shown then).
fn log(ui: &mut Ui, panel: Rect, lines: &[Line]) -> (bool, bool) {
    let [x, y, w, h] = panel;
    ui.c.round_argb(panel, kit::RADIUS, kit::with_alpha(GROUND_RGB, 0.4));
    ui.c.stroke_round_argb(panel, kit::RADIUS, 1.0, kit::CARD_EDGE_ARGB);
    // One column's width in the monospace face, and from it the time's place
    // and the text's (a strip on the right is the scroll thumb's).
    let column = (ui.c.width_in(Face::Mono, RULER, SIZE, 400) as f32 / RULER.len() as f32).max(1.0);
    let time_w = (column * TIME_COLS as f32).ceil() as i32;
    let text_x = x + PAD + time_w;
    let text_w = (w - 2 * PAD - time_w - 6).max(0);
    let cols = ((text_w as f32 / column) as usize).max(FEWEST_COLS);

    let mut laid = LAID.lock().unwrap_or_else(|e| e.into_inner());
    let gone = laid.take_in(lines, cols);
    let content_h = laid.rows.iter().sum::<u32>() as i32 * ROW_H + 2 * EDGE;
    let mut auto = AUTO.load(Ordering::Relaxed);
    let before = OFFSET.load(Ordering::Relaxed);
    if !auto && gone > 0 {
        kit::scroll_to(VIEW, (before - gone as i32 * ROW_H).max(0));
    }
    // The first time there is something to show: at its newest line.
    static START: Once = Once::new();
    START.call_once(|| {
        if auto {
            kit::scroll_to_end(VIEW);
        }
    });
    // (A little inside the panel, clear of its round corners.)
    let view = [x + 1, y + 4, w - 2, h - 8];
    let top = ui.scroll_begin(VIEW, view);
    let offset = view[1] - top;
    let most = (content_h - view[3]).max(0);
    match turn(auto, ui.sticks(VIEW), offset, most, before) {
        Turn::Stay => {}
        Turn::Hold => kit::scroll_to_end(VIEW),
        Turn::Off => auto = false,
        Turn::On => {
            auto = true;
            kit::scroll_to_end(VIEW);
        }
    }
    AUTO.store(auto, Ordering::Relaxed);
    OFFSET.store(offset, Ordering::Relaxed);
    MOST.store(most, Ordering::Relaxed);

    let mut at = top + EDGE;
    for (line, &rows) in lines.iter().zip(&laid.rows) {
        if at >= view[1] + view[3] {
            break;
        }
        let tall = rows as i32 * ROW_H;
        if ui.visible(at, tall) {
            // A warning or an error stands on a band of its colour with a
            // bar at its left, so it is found while scrolling; the
            // launcher's own lines (a job's start and end) are in the accent.
            let (ink, band) = match (line.level, line.note) {
                (Level::Error, _) => (kit::RED, Some(kit::RED)),
                (Level::Warning, _) => (kit::AMBER, Some(kit::AMBER)),
                (Level::Plain, true) => (kit::ROSE, None),
                (Level::Plain, false) => (kit::SUBTEXT, None),
            };
            if let Some(tone) = band {
                ui.c.fill_rect_argb([x + 3, at, w - 6, tall], kit::with_alpha(tone, 0.09));
                ui.c.fill_rect_argb([x + 3, at, 2, tall], kit::with_alpha(tone, 0.9));
            }
            ui.c.mono(&line.time.to_string(), [x + PAD, at, time_w, ROW_H], SIZE, kit::FAINT, ROW);
            let weight = if line.note { 600 } else { 400 };
            // An engine log line's own date and time, at its start, is
            // drawn quieter: the console has the time beside every line
            // already, and what the line says begins after it.
            let mut stamp = stamp_len(&line.text);
            let mut row_y = at;
            wrap(&line.text, cols, |row| {
                if ui.visible(row_y, ROW_H) {
                    let mut from = text_x;
                    let mut rest = row;
                    if stamp > 0 && stamp < row.len() {
                        ui.c.text_in(Face::Mono, &row[..stamp], [from, row_y, text_w, ROW_H], SIZE, weight, kit::FAINT, ROW);
                        from += ui.c.width_in(Face::Mono, &row[..stamp], SIZE, weight);
                        rest = &row[stamp..];
                    }
                    ui.c.text_in(Face::Mono, rest, [from, row_y, text_w, ROW_H], SIZE, weight, ink, ROW);
                }
                // (Only the line's first row has it.)
                stamp = 0;
                row_y += ROW_H;
            });
        }
        at += tall;
    }
    // Where the log goes on above or below what shows, its edge fades into
    // the ground instead of cutting a row of text in half.
    let (clear, dark) = (kit::with_alpha(GROUND_RGB, 0.0), kit::with_alpha(GROUND_RGB, 0.9));
    if offset > 0 {
        ui.c.gradient_v_argb([view[0], view[1], view[2], FADE], dark, clear);
    }
    if offset < most {
        ui.c.gradient_v_argb([view[0], view[1] + view[3] - FADE, view[2], FADE], clear, dark);
    }
    ui.scroll_end(content_h);
    (auto, !auto && offset < most)
}

/// A click on one of this page's own regions: `id` is the number the page
/// gave when it drew it. The window paints again afterwards.
pub(super) fn click(window: HWND, id: u32, c: &Choices) {
    match id {
        // Off: the view stays where it is, and the kit no longer keeps it
        // to its end.
        AUTO_SCROLL if AUTO.load(Ordering::Relaxed) => {
            AUTO.store(false, Ordering::Relaxed);
            kit::scroll_to(VIEW, OFFSET.load(Ordering::Relaxed));
        }
        AUTO_SCROLL | JUMP => {
            AUTO.store(true, Ordering::Relaxed);
            kit::scroll_to_end(VIEW);
        }
        COPY => copy(window),
        CLEAR => {
            console::clear();
            // The next lines begin at the top again (and are followed, where
            // Auto-scroll is on): the view is not left where the old ones
            // were.
            kit::scroll_to(VIEW, 0);
            OFFSET.store(0, Ordering::Relaxed);
            MOST.store(0, Ordering::Relaxed);
            if AUTO.load(Ordering::Relaxed) {
                kit::scroll_to_end(VIEW);
            }
            ask::toast(window, Tone::Accent, t("launcher.console.cleared"));
        }
        OPEN_LOGS => super::open_logs(window),
        // (2026-12-11: from the Game & tools tab, beside Open logs folder.)
        BUG_REPORT => super::bug_report(window),
        COPY_REPORT => super::copy_report(window, c),
        _ => {}
    }
}

/// Copy: every line of the console on the clipboard, and how many said for a
/// few seconds.
fn copy(window: HWND) {
    let text = console::text();
    let count = text.lines().count();
    if count == 0 {
        return ask::toast(window, Tone::Accent, t("launcher.console.copy_empty"));
    }
    // Another program may hold the clipboard for a moment (a clipboard
    // manager reading the last copy): a few tries, a tenth of a second in all.
    let put = (0..5).any(|n| {
        if n > 0 {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        kit::copy_text(window, &text)
    });
    if put {
        ask::toast(window, Tone::Good, &tf("launcher.console.copied", &[&count]));
    } else {
        ask::toast(window, Tone::Warn, t("launcher.console.copy_failed"));
    }
}

/// The mouse wheel turned over this page: the kit moves the log, and the
/// next paint sees what that means for Auto-scroll ([`turn`]). One case the
/// paint cannot see: the wheel turned down with the log at its newest line
/// already and Auto-scroll off (turned off by hand there). Nothing moves
/// then, and asking for more of the end turns it on again.
pub(super) fn wheel(by: i32) -> bool {
    if by > 0 && !AUTO.load(Ordering::Relaxed) && OFFSET.load(Ordering::Relaxed) >= MOST.load(Ordering::Relaxed) {
        AUTO.store(true, Ordering::Relaxed);
        kit::scroll_to_end(VIEW);
    }
    false
}

/// For the pictures (tests only): puts the page in its sample state `n`
/// before it is drawn. 0: nothing to show yet. 1: a short run, followed. 2: a
/// long run scrolled away from, Auto-scroll off, with the button back.
#[cfg(test)]
pub(super) fn sample(n: u32) {
    console::clear();
    *LAID.lock().unwrap_or_else(|e| e.into_inner()) = Laid::new();
    OFFSET.store(0, Ordering::Relaxed);
    MOST.store(0, Ordering::Relaxed);
    AUTO.store(n != 2, Ordering::Relaxed);
    let run = [
        "Detected: a graphics card with 16 GB  \u{00b7}  8 cores / 16 threads  \u{00b7}  32 GB RAM",
        "preload        made before for this engine and driver: none to make",
        "2026-12-10T21:04:11.105300Z  INFO cmac::run: title: started",
        "2026-12-10T21:04:12.220100Z  INFO cmac_gpu::host: device: made on the card, feature level 12_2, ray tracing tier 1.1, mesh shaders, 14.7 GB of card memory for the game",
        "2026-12-10T21:04:12.640800Z  WARN cmac_hle::modules::gameinput: no controls file found (default keybinds in use). To change keys, copy the sample file beside the program.",
        "PROGRESS preload 41250 60619",
        "2026-12-10T21:04:15.001200Z  INFO cmac_gpu::frames: frames: 60.0 fps over the last 5 s, 16.6 ms a frame, card memory 9.8 of 14.7 GB",
    ];
    match n {
        0 => {}
        1 => {
            console::note(Level::Plain, "=== The game ===");
            for line in run {
                console::line(line);
            }
            console::line("2026-12-10T21:09:47.310000Z ERROR cmac_gpu::host: device: removed by the driver (0x887A0005) while 3 lists were in flight");
            console::line("  the card hung or ran out of memory: update the graphics driver and close programs that use the card");
            console::note(Level::Error, "=== The game: ended with exit code 0x887A0005 ===");
            kit::scroll_to_end(VIEW);
        }
        _ => {
            console::note(Level::Plain, "=== Warming the pipelines you have used ===");
            console::line("PROGRESS warm 2000 2000 420 1580 75");
            console::note(Level::Plain, "=== Warming the pipelines you have used: finished ===");
            console::note(Level::Plain, "=== The game ===");
            for round in 0..12 {
                for line in run {
                    console::line(line);
                }
                console::line(&format!(
                    "2026-12-10T21:{:02}:15.001200Z  INFO cmac_gpu::memory: memory: process commit {} MB; system commit {} of 113721 MB",
                    5 + round,
                    18_040 + round * 37,
                    41_200 + round * 52
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn line(seq: u64, text: &str) -> Line {
        Line { seq, time: console::Time::default(), level: Level::Plain, note: false, text: Arc::from(text) }
    }

    fn rows(text: &str, cols: usize) -> Vec<&str> {
        let mut rows = Vec::new();
        wrap(text, cols, |row| rows.push(row));
        rows
    }

    #[test]
    fn a_long_line_wraps_after_a_space_or_inside_a_long_word() {
        assert_eq!(rows("", 20), [""]);
        assert_eq!(rows("short", 20), ["short"]);
        assert_eq!(rows("exactly twenty chars", 20), ["exactly twenty chars"]);
        // After the last space that fits, where the row is half full by then.
        assert_eq!(rows("frames: 60.0 fps over the last 5 s", 20), ["frames: 60.0 fps ", "over the last 5 s"]);
        // A long word (a path, a hash) is cut where the row ends.
        assert_eq!(rows("0123456789abcdefghijklmnop", 20), ["0123456789abcdefghij", "klmnop"]);
        // A space early in the row is no place to break: the row would be
        // mostly empty.
        assert_eq!(rows("at 0123456789abcdefghijklmnop", 20), ["at 0123456789abcdefg", "hijklmnop"]);
        // A wide character is two columns.
        assert_eq!(rows("\u{6e38}\u{620f}\u{6e38}\u{620f}\u{6e38}\u{620f}\u{6e38}\u{620f}\u{6e38}\u{620f}\u{6e38}\u{620f}", 16), ["\u{6e38}\u{620f}\u{6e38}\u{620f}\u{6e38}\u{620f}\u{6e38}\u{620f}", "\u{6e38}\u{620f}\u{6e38}\u{620f}"]);
        // Nothing is lost or added, whatever the width.
        let text = "2026-12-10T21:04:12.640800Z  WARN cmac_hle::modules::gameinput: no controls file found (default keybinds in use). \u{e9}\u{e8}";
        for cols in [FEWEST_COLS, 23, 40, 97, 400] {
            let all = rows(text, cols);
            assert_eq!(all.concat(), text, "{cols}");
            assert!(all.iter().all(|row| row.chars().map(columns_of).sum::<usize>() <= cols), "{cols}: {all:?}");
            assert_eq!(rows_of(text, cols) as usize, all.len());
        }
        // Never fewer columns than a row needs to get anywhere.
        assert_eq!(rows("0123456789abcdefghij", 1), ["0123456789abcdef", "ghij"]);
    }

    #[test]
    fn an_engine_lines_own_date_and_time_are_found() {
        assert_eq!(stamp_len("2026-12-10T21:04:11.105300Z  INFO cmac::run: title: started"), "2026-12-10T21:04:11.105300Z  ".len());
        assert_eq!(stamp_len("2026-12-10T21:04:11Z ERROR x"), "2026-12-10T21:04:11Z ".len());
        // The whole line and nothing after it: all of it (nothing is dimmed
        // then, the row has no rest).
        assert_eq!(stamp_len("2026-12-10T21:04:11.105300Z"), 27);
        for plain in ["", "preload        pass 2: 1200 pipelines made", "2026 was the year", "PROGRESS warm 10 20 5 5 3", "12:00:05 not a date"] {
            assert_eq!(stamp_len(plain), 0, "{plain}");
        }
    }

    #[test]
    fn only_new_lines_are_wrapped_again() {
        let mut laid = Laid::new();
        let mut lines: Vec<Line> = (1..=4).map(|seq| line(seq, "0123456789abcdefghij0123456789")).collect();
        assert_eq!(laid.take_in(&lines, 20), 0);
        assert_eq!(laid.rows, [2, 2, 2, 2]);
        // One more line, and the last one grew meanwhile (a PROGRESS row).
        lines[3] = line(4, "0123456789abcdefghij0123456789abcdefghij0123456789");
        lines.push(line(5, "short"));
        assert_eq!(laid.take_in(&lines, 20), 0);
        assert_eq!(laid.rows, [2, 2, 2, 3, 1]);
        // The two oldest went (the cap): their rows are told, for a view
        // that is not following.
        lines.drain(..2);
        lines.push(line(6, "short"));
        assert_eq!(laid.take_in(&lines, 20), 4);
        assert_eq!((laid.first_seq, laid.rows.len()), (3, 4));
        assert_eq!(laid.rows, [2, 3, 1, 1]);
        // Another width: everything again, nothing told as gone.
        assert_eq!(laid.take_in(&lines, 40), 0);
        assert_eq!(laid.rows, [1, 2, 1, 1]);
        // Cleared and filled again: the numbers go on, nothing is kept.
        let again = [line(9, "short"), line(10, "0123456789abcdefghij0123456789abcdefghij0")];
        assert_eq!(laid.take_in(&again, 40), 0);
        assert_eq!((laid.first_seq, laid.rows.len()), (9, 2));
        assert_eq!(laid.rows, [1, 2]);
        assert_eq!(laid.take_in(&[], 40), 0);
        assert!(laid.rows.is_empty());
    }

    #[test]
    fn the_log_follows_until_it_is_scrolled_away_and_again_at_its_end() {
        // Following, the kit keeping it to the end: nothing to do.
        assert_eq!(turn(true, true, 500, 500, 480), Turn::Stay);
        // The wheel or the thumb moved it up (the kit let go): off.
        assert_eq!(turn(true, false, 500, 500, 500), Turn::Off);
        assert_eq!(turn(true, false, 320, 500, 500), Turn::Off);
        // Everything fits: there is nowhere to scroll away to.
        assert_eq!(turn(true, false, 0, 0, 0), Turn::Hold);
        // Off and read further up, or new lines came in under it: as it is.
        assert_eq!(turn(false, false, 320, 500, 320), Turn::Stay);
        assert_eq!(turn(false, false, 500, 620, 500), Turn::Stay);
        // On its way down but not there yet: as it is.
        assert_eq!(turn(false, false, 460, 500, 380), Turn::Stay);
        // Brought down to the newest line: on again.
        assert_eq!(turn(false, false, 500, 500, 460), Turn::On);
        // Turned off by hand at the newest line: it stays off (the view has
        // not moved), also where everything fits.
        assert_eq!(turn(false, false, 500, 500, 500), Turn::Stay);
        assert_eq!(turn(false, false, 0, 0, 0), Turn::Stay);
    }

    /// The page's texts are in the catalogs (all nine are checked against
    /// the English one by `mudskipper_core::i18n`'s own test).
    /// (`launcher.console.label` and `.help` are older and not this page's:
    /// they name the console the game believes it runs on, a setting.)
    #[test]
    fn the_pages_texts_are_in_the_catalog() {
        for key in [
            "launcher.nav.console",
            "launcher.console.subtitle",
            "launcher.console.auto_scroll",
            "launcher.console.copy",
            "launcher.console.clear",
            "launcher.console.open_logs",
            "launcher.console.jump",
            "launcher.console.empty.title",
            "launcher.console.empty.text",
            "launcher.console.copied",
            "launcher.console.copy_empty",
            "launcher.console.copy_failed",
            "launcher.console.cleared",
            "launcher.console.copy_report",
            "launcher.status.report_making",
            "launcher.status.report_copied",
        ] {
            // (The English text: another test may have chosen a language.)
            assert!(mudskipper_core::i18n::english(key).is_some_and(|text| !text.trim().is_empty()), "{key}");
        }
        // Copy says how many lines went.
        assert!(mudskipper_core::i18n::english("launcher.console.copied").is_some_and(|text| text.contains("{0}")));
    }
}
