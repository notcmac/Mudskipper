//! The PC Checks page (2026-12-10, the launcher rework): what
//! `launcher\pcchecks.rs` found on this PC, what wants a look first, each
//! check with its dot, name, state word and one plain sentence, and a button
//! where there is a fix. From vodka's PC Setup page (skuza-oss/vodka,
//! GPL-3.0-or-later, 63c69fa, skuza) in its layout: a header card with the
//! count, "Check again" and "Fix all recommended (n)", then the rows.
//!
//! Nothing is changed without the player's word: a fix that changes the PC
//! is asked about first (`pcchecks::question`, the window's Yes/No box), and
//! says under its button whether Windows will ask for an administrator and
//! whether a restart is needed.
//!
//! The page keeps no state of its own but the checks' (`pcchecks::report`).
//! `draw` runs while the window's state is locked: it must not call the
//! window's own functions (`super::status`, `super::say`); `click` may.
//!
//! Under the header card since 2026-12-11, a card of its own: "Recommended
//! settings for lower-end PCs" (`launcher\recommend.rs`), cmac's proposal
//! for this PC's kind of hardware, from the table cmac built out of the
//! LarpCity community's settings-by-spec reports. It is not a check: no dot,
//! no level, and it is in none of the counts, tags, badges or chips. Its
//! button opens a review over the page (each change: the setting, what is
//! set now, what is proposed and why) with Apply and Cancel; nothing changes
//! until Apply.

use std::sync::atomic::Ordering;

use mudskipper_core::i18n::{format as tf, lookup, text as t};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_RIGHT, DT_WORDBREAK};

use super::super::choices::{Choices, OUTPUTS, PROFILES, shown as shown_name};
use super::super::pcchecks::{self, Check, Fix, Level, Report};
use super::super::recommend::{self, Failure, Goes, Line, Rec, Review};
use super::kit::{self, BUTTON_H, Button, Icon, LINE, Rect, Row, Tone, Ui};

/// The page's own clickable places: "Check again", "Fix all recommended",
/// and from [`FIX`] on a check's own button, by its fix's place in
/// `Fix::ALL`.
const AGAIN: u32 = 1;
const FIX_ALL: u32 = 2;
/// The recommended settings' card and review (2026-12-11): "Show
/// recommended settings" (or "Try again"), and the review's Apply and
/// Cancel (or Close).
const REC_SHOW: u32 = 3;
const REC_APPLY: u32 = 4;
const REC_CLOSE: u32 = 5;
const FIX: u32 = 100;

/// The header card's height, and the gap under it.
const CARD_H: i32 = 76;
const GAP: i32 = 12;
/// The widest a row's button and the lines under it may be, and the height
/// of one such line.
const FIX_W: i32 = 216;
const NOTE_H: i32 = 17;
/// The colour of the shade at the list's edge where it goes on (the night's
/// own, a little darker than a card).
const SHADE: u32 = 0x18_10_24;

/// The sample the pictures show (tests only): `pcchecks::sample`'s number.
#[cfg(test)]
static SAMPLE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// What the page shows: the checks as last looked at.
#[cfg(not(test))]
fn shown(_c: &Choices) -> Report {
    pcchecks::report()
}

/// In the tests a sample PC's checks for the card of `c`, never the checks
/// of the PC the tests run on. (The recommended settings' samples, 5 on,
/// stand over the PC's checks all in order: 2026-12-11.)
#[cfg(test)]
fn shown(c: &Choices) -> Report {
    let n = SAMPLE.load(std::sync::atomic::Ordering::Relaxed);
    pcchecks::sample(c.maker, if n >= 5 { 0 } else { n })
}

/// The recommended settings as the card and the review show them
/// (2026-12-11): the last look's.
#[cfg(not(test))]
fn rec_shown(_c: &Choices) -> Rec {
    recommend::state()
}

/// In the tests a sample's (`recommend::sample`), never a look at the PC
/// the tests run on.
#[cfg(test)]
fn rec_shown(c: &Choices) -> Rec {
    recommend::sample(c, SAMPLE.load(std::sync::atomic::Ordering::Relaxed))
}

/// Whether the game or a job runs (2026-12-11): the recommendation is not
/// read or applied then, as no choice is kept while one runs.
fn running() -> bool {
    super::super::BUSY.load(Ordering::Acquire)
}

fn tone_of(level: Level) -> Tone {
    match level {
        Level::Good => Tone::Good,
        Level::Recommended => Tone::Warn,
        Level::Problem => Tone::Bad,
    }
}

/// The number of `checks` at `level`.
fn count(checks: &[Check], level: Level) -> usize {
    checks.iter().filter(|k| k.level == level).count()
}

/// Draws the page in `area` (layout units: everything beside the window's
/// own bars) for the choices `c`. Called at every paint. Everything is laid
/// out from `area`, whatever its size.
pub(super) fn draw(ui: &mut Ui, area: Rect, c: &Choices) {
    let r = shown(c);
    let rec = rec_shown(c);
    let inside = ui.page_header(area, t("launcher.nav.checks"), t("launcher.checks.page.sub"));
    // 2026-12-17. Required libraries and optional installs belong to Ready Check.
    use super::{Own, Page, hub};
    let right = ui.button_right(inside[0] + inside[2], area[1] + 30,
        &Button::secondary(t("launcher.hub.required")), Own::Hub(hub::Action::Go(Page::Runtimes)));
    ui.button_right(right, area[1] + 30, &Button::secondary(t("launcher.hub.optional"))
        .enabled(!running()), Own::Hub(hub::Action::Components));
    checks(ui, inside, &r, &rec);
    // The recommended settings' review over the whole page while it is open
    // (2026-12-11): nothing under it answers the mouse.
    if let Some(review) = &rec.review {
        review_panel(ui, area, c, review);
    }
}

/// The checks in `at` (under the page's title): the header card, the
/// recommended settings' card (2026-12-11), then the list.
fn checks(ui: &mut Ui, at: Rect, r: &Report, rec: &Rec) {
    let [x, y, w, h] = at;
    // (The recommended settings' card is not a check: it stands whether the
    // checks are on or off, and is not clicked while a look or fix runs, as
    // nothing on the page is.)
    let busy = r.looking || r.fixing || (!r.looked && !r.off);
    if r.off {
        let card_h = recommend_card(ui, x, y, w, rec, false);
        let top = y + card_h + GAP;
        ui.empty([x, top, w, (h - (top - y) - 28).clamp(160, 320)], Icon::Shield, t("launcher.checks.page.off"), t("launcher.checks.page.off_text"));
        return;
    }
    header(ui, [x, y, w, CARD_H], r);
    let card_h = recommend_card(ui, x, y + CARD_H + GAP, w, rec, busy);
    let top = y + CARD_H + GAP + card_h + GAP;
    let list = [x, top, w, h - (top - y) - 16];
    if !r.looked {
        // The first look is still running: a friendly word in the list's place.
        ui.empty([list[0], list[1], list[2], list[3].clamp(160, 300)], Icon::Shield, t("launcher.checks.page.looking"), t("launcher.checks.page.looking_text"));
        return;
    }
    ui.card(list);
    let busy = r.looking || r.fixing;
    // 2026-12-17. Keep required fixes first. The optional components
    // catalogue lives beside required libraries above this list.
    let view = [list[0] + 1, list[1] + 6, list[2] - 2, list[3] - 12];
    let top = ui.scroll_begin("checks", view);
    let (rx, rw) = (list[0] + 20, list[2] - 46);
    let mut at = top;
    for (level, key) in [
        (Level::Problem, "launcher.hub.needed"),
        (Level::Recommended, "recommend.title"),
        (Level::Good, "launcher.side.pc"),
    ] {
        let rows = r.checks.iter().filter(|k| k.level == level).collect::<Vec<_>>();
        if rows.is_empty() { continue; }
        if at != top { at += 10; }
        at += ui.section(rx, at, rw, &format!("{}  ·  {}", t(key), rows.len()));
        for (n, check) in rows.iter().enumerate() {
            at += row(ui, rx, at, rw, check, busy, n + 1 == rows.len());
        }
    }
    ui.scroll_end(at - top + 4);
    // A soft shade at an edge the list goes on past: there is more that way.
    let (offset, most) = ui.scrolled("checks");
    let shade = |ui: &mut Ui, key: u64, on: bool, edge: Rect, from: u32, to: u32| {
        let shown = ui.anim(key, if on { 1.0 } else { 0.0 }, kit::HOVER_MS);
        if shown > 0.01 {
            ui.c.gradient_v_argb(edge, kit::with_alpha(SHADE, from as f32 / 100.0 * shown), kit::with_alpha(SHADE, to as f32 / 100.0 * shown));
        }
    };
    shade(ui, kit::key("checks.shade", 0), offset > 0, [view[0] + 3, view[1], view[2] - 6, 18], 46, 0);
    shade(ui, kit::key("checks.shade", 1), offset < most, [view[0] + 3, view[1] + view[3] - 26, view[2] - 6, 26], 0, 52);
}

/// The header card: how the PC stands in a line, what was last done or what
/// to expect under it, and the page's two buttons on the right.
fn header(ui: &mut Ui, at: Rect, r: &Report) {
    let [x, y, w, h] = at;
    ui.card(at);
    let busy = r.looking || r.fixing || !r.looked;
    let (problems, recommended) = (count(&r.checks, Level::Problem), count(&r.checks, Level::Recommended));
    let (tone, headline) = if r.fixing {
        (Tone::Busy, t("launcher.checks.page.fixing").to_owned())
    } else if busy {
        (Tone::Busy, t("launcher.checks.page.checking").to_owned())
    } else {
        match problems + recommended {
            0 => (Tone::Good, t("launcher.checks.page.good").to_owned()),
            1 => (if problems > 0 { Tone::Bad } else { Tone::Warn }, t("launcher.checks.page.attention_one").to_owned()),
            n => (if problems > 0 { Tone::Bad } else { Tone::Warn }, tf("launcher.checks.page.attention_many", &[&n])),
        }
    };
    // The buttons, from the right: "Fix all" only where there is something to fix.
    let fixes = pcchecks::fixable(&r.checks);
    let mut right = x + w - 20;
    let top = y + (h - BUTTON_H) / 2;
    if !fixes.is_empty() {
        let label = tf("launcher.checks.page.fix_all", &[&fixes.len()]);
        right = ui.button_right(right, top, &Button::primary(&label).icon(Icon::Check).enabled(!busy), FIX_ALL);
    }
    right = ui.button_right(right, top, &Button::secondary(t("launcher.checks.page.again")).icon(Icon::Refresh).enabled(!busy), AGAIN);
    // The words, in the room left of them.
    let room = (right - 8 - (x + 46)).max(120);
    ui.dot(x + 26, y + 27, tone, busy);
    ui.c.text(&headline, [x + 46, y + 14, room, 26], 16, 600, kit::INK, LINE);
    // How many of each kind, as tags after the headline, where there is room.
    if !busy {
        let tags: Vec<(String, Tone)> = [(problems, Level::Problem), (recommended, Level::Recommended)]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, level)| (format!("{} \u{b7} {n}", level.word()), tone_of(level)))
            .collect();
        let mut tx = x + 46 + ui.c.text_width(&headline, 16, 600) + 14;
        if tx + tags.iter().map(|(word, _)| ui.tag_w(word) + 6).sum::<i32>() <= x + 46 + room {
            for (word, tone) in &tags {
                tx += ui.tag(tx, y + 17, word, *tone) + 6;
            }
        }
    }
    let (under, ink) = match (&r.said, busy) {
        (Some(said), false) => (said.text.as_str(), if said.ok { kit::TEAL } else { kit::AMBER }),
        (_, true) if r.fixing => (t("launcher.checks.page.fixing_text"), kit::SUBTEXT),
        (_, true) => (t("launcher.checks.page.checking_text"), kit::SUBTEXT),
        (None, false) if problems + recommended == 0 => (t("launcher.checks.page.good_text"), kit::SUBTEXT),
        (None, false) => (t("launcher.checks.page.hint"), kit::SUBTEXT),
    };
    ui.c.text(under, [x + 46, y + 41, room, 22], 13, 400, ink, LINE);
}

/// The recommended settings' card at `x`, `y`, `w` wide (2026-12-11): a
/// light bulb, its title with an "Optional" tag, a sentence or two on what
/// it is (or why it could not be read, or what Apply came to), and its
/// button on the right. Not a check: no dot or level, in no count. The
/// button is greyed while `busy` (a look or a fix of the checks), while the
/// game or a job runs, and while cmac is being asked. Returns its height.
fn recommend_card(ui: &mut Ui, x: i32, y: i32, w: i32, rec: &Rec, busy: bool) -> i32 {
    let (label, icon) = if rec.looking {
        (t("launcher.recommend.looking"), Icon::Clock)
    } else if rec.failed.is_some() {
        (t("launcher.recommend.try_again"), Icon::Refresh)
    } else {
        (t("launcher.recommend.show"), Icon::Bulb)
    };
    let button = Button::secondary(label).icon(icon).tone(Tone::Accent).enabled(!busy && !rec.looking && !running());
    let button_w = ui.button_w(&button);
    let tx = x + 64;
    let text_w = (w - 64 - button_w - 44).max(160);
    let (text, ink) = match (rec.failed, &rec.said) {
        (Some(why), _) => (t(match why {
            Failure::Missing => "launcher.recommend.failed.missing",
            Failure::Timeout => "launcher.recommend.failed.timeout",
            Failure::Failed => "launcher.recommend.failed.error",
        })
        .to_owned(), kit::AMBER),
        (None, Some((ok, said))) => (said.clone(), if *ok { kit::TEAL } else { kit::AMBER }),
        (None, None) => (t("launcher.recommend.text").to_owned(), kit::SUBTEXT),
    };
    let text_h = ui.c.text_height(&text, text_w, 13, 400);
    let h = (16 + 22 + 4 + text_h + 16).max(76);
    ui.card([x, y, w, h]);
    // The light bulb in a soft ring, as the page's friendly words have theirs.
    let (cx, cy) = (x + 34, y + h / 2);
    ui.c.circle_f(cx as f32, cy as f32, 19.0, kit::with_alpha(kit::ROSE, 0.12));
    ui.c.ring_f(cx as f32, cy as f32, 19.0, 1.0, kit::with_alpha(kit::ROSE, 0.35));
    ui.icon(Icon::Bulb, [cx - 19, cy - 19, 38, 38], 16, kit::ROSE);
    let top = y + (h - (22 + 4 + text_h)) / 2;
    let title = t("launcher.recommend.title");
    let title_w = ui.c.text_width(title, 15, 600).min(text_w);
    ui.c.text(title, [tx, top, title_w + 2, 22], 15, 600, kit::INK, LINE);
    let tag = t("launcher.recommend.tag");
    if title_w + 10 + ui.tag_w(tag) <= text_w {
        ui.tag(tx + title_w + 10, top + 1, tag, Tone::Idle);
    }
    ui.c.text(&text, [tx, top + 26, text_w, text_h], 13, 400, ink, DT_WORDBREAK);
    ui.button([x + w - 20 - button_w, y + (h - BUTTON_H) / 2, button_w, BUTTON_H], &button, REC_SHOW);
    h
}

/// A setting's name in the review: the launcher's own row names where it
/// has the setting, else the review's own (2026-12-11).
fn setting_name(key: &str) -> String {
    match key {
        "console" => t("launcher.row.console"),
        "resolution" => t("launcher.row.output"),
        "upscaler_mode" => t("launcher.row.upscaler"),
        "frame_generation" => t("launcher.row.frame_generation"),
        "stream_budget" => t("launcher.recommend.key.stream_budget"),
        "card_budget" => t("launcher.recommend.key.card_budget"),
        "global_illumination_quality" => t("launcher.recommend.key.global_illumination"),
        other => other,
    }
    .to_owned()
}

/// A value of cmac's (`value`, for `key`) as the launcher shows it: the
/// Settings page's names for the console, the output, the upscaler and
/// frame generation, MB for a budget, "Default" for cmac's own default
/// (2026-12-11).
fn value_name(c: &Choices, key: &str, value: &str) -> String {
    match (key, value) {
        // (The output's "" is the game's default size, as Settings names it.)
        ("resolution", size) => OUTPUTS.iter().find(|(s, _)| *s == size).map_or_else(|| size.replace('x', " \u{d7} "), |(_, name)| shown_name(name).to_owned()),
        (_, "" | "default") => t("launcher.recommend.value.default").to_owned(),
        ("console", "series-s") => "Xbox Series S".to_owned(),
        ("console", "series-x") => "Xbox Series X".to_owned(),
        ("upscaler_mode" | "frame_generation", "off") => t("launcher.value.off").to_owned(),
        ("upscaler_mode", mode) => {
            let name = mode.replace(' ', "_");
            match PROFILES.iter().find(|(n, _)| *n == name) {
                Some((_, label)) if c.uses_dlss() => shown_name(label).replacen("FSR", "DLSS", 1),
                Some((_, label)) => shown_name(label).to_owned(),
                None => mode.to_owned(),
            }
        }
        ("frame_generation", v) => v.strip_suffix('x').and_then(|n| n.parse::<u32>().ok()).map_or_else(|| v.to_owned(), |n| tf("launcher.value.framegen_on", &[&n])),
        ("stream_budget" | "card_budget", mb) if mb.parse::<u64>().is_ok() => format!("{mb} MB"),
        (_, "high") => t("launcher.graphics.high").to_owned(),
        (_, "ultra") => t("launcher.recommend.value.ultra").to_owned(),
        (_, other) => other.to_owned(),
    }
}

/// Why a line is proposed: the launcher's own words for cmac's reason
/// (`launcher.recommend.why.*`, in every display language), else cmac's own
/// text (2026-12-11).
fn reason_of(line: &Line) -> String {
    lookup(&format!("launcher.{}", line.why)).map_or_else(|| line.reason.clone(), str::to_owned)
}

/// The width kept on the right of a review row for "now → proposed".
const CHANGE_W: i32 = 260;

/// A review row's words (2026-12-11): the setting's name, why, where it
/// goes as a tag, and whether Apply changes it (CMAC's alone are greyed).
struct Part {
    name: String,
    reason: String,
    tag: &'static str,
    tone: Tone,
    applied: bool,
}

impl Part {
    fn of(line: &Line, goes: Goes) -> Part {
        let (tag, tone) = match goes {
            Goes::Launcher => (t("launcher.recommend.goes.launcher"), Tone::Accent),
            Goes::Cmac => (t("launcher.recommend.goes.game"), Tone::Accent),
            Goes::CmacOnly => (t("launcher.recommend.goes.cmac_only"), Tone::Idle),
        };
        Part { name: setting_name(&line.key), reason: reason_of(line), tag, tone, applied: goes != Goes::CmacOnly }
    }

    /// The kit's row for it, with room on the right for "now → proposed".
    fn row(&self) -> Row<'_> {
        Row::new(&self.name).text(&self.reason).tag(self.tag, self.tone).right(CHANGE_W).enabled(self.applied)
    }
}

/// The review over the page `area` (2026-12-11), in the look of the window's
/// question (`ask.rs`): the title, for which card it was made, each line (the
/// setting, where it goes, why, and what is set now → what is proposed),
/// a word on when it takes effect, and Apply with Cancel (or Close where
/// nothing would change). Everything drawn before it stops answering the
/// mouse.
fn review_panel(ui: &mut Ui, area: Rect, c: &Choices, review: &Review) {
    ui.cover();
    ui.c.fill_rect_argb(area, 0xcc0c0714);
    let lines = &review.proposal.lines;
    let applicable = review.applicable();
    let only_cmac = lines.iter().any(|l| review.goes(l) == Goes::CmacOnly);
    let panel_w = (area[2] - 96).min(840);
    let inner_w = panel_w - 64;
    let gb = (review.proposal.vram_mb + 512) >> 10;
    let gpu = if review.proposal.gpu.is_empty() { t("launcher.found.none").to_owned() } else { review.proposal.gpu.clone() };
    let intro = tf("launcher.recommend.review.for", &[&gpu, &gb]);
    let intro_h = ui.c.text_height(&intro, inner_w, 14, 400);
    let note = match (lines.is_empty(), review.cmac, applicable, only_cmac) {
        (true, ..) => None,
        (false, false, 0, _) => Some(t("launcher.recommend.note.only_cmac")),
        (false, false, _, true) => Some(t("launcher.recommend.note.mudskipper")),
        (false, true, _, _) if lines.iter().any(|l| review.goes(l) == Goes::Cmac) => Some(t("launcher.recommend.note.cmac")),
        _ => Some(t("launcher.recommend.note.next_play")),
    };
    let note_h = note.map_or(0, |n| ui.c.text_height(n, inner_w, 12, 400) + 12);
    // Each line as a kit row: its name, where it goes as a tag, its reason.
    let parts: Vec<Part> = lines.iter().map(|l| Part::of(l, review.goes(l))).collect();
    let rows_h: i32 = if parts.is_empty() { 150 } else { parts.iter().map(|p| ui.row_h(inner_w, &p.row())).sum() };
    // The panel's height, the list's at most what the page has room for.
    let fixed = 78 + intro_h + 14 + 12 + note_h + 14 + BUTTON_H + 24;
    let list_h = rows_h.min(area[3] - 40 - fixed).max(120);
    let panel_h = fixed + list_h;
    let panel = [area[0] + (area[2] - panel_w) / 2, area[1] + (area[3] - panel_h) / 2, panel_w, panel_h];
    let [left, top, _, height] = panel;
    ui.c.round_argb(panel, 14, 0xff211634);
    ui.c.stroke_round_argb(panel, 14, 1.0, 0x3cffffff);
    let x = left + 32;
    ui.c.text(t("launcher.recommend.review.title"), [x, top + 24, inner_w, 30], 20, 600, kit::INK, LINE);
    ui.c.gradient_h_argb([x, top + 60, 64, 3], 1, kit::with_alpha(kit::ROSE_BRIGHT, 1.0), kit::with_alpha(kit::ORANGE, 1.0));
    ui.c.text(&intro, [x, top + 78, inner_w, intro_h], 14, 400, kit::SUBTEXT, DT_WORDBREAK);
    let list = [x, top + 78 + intro_h + 14, inner_w, list_h];
    if parts.is_empty() {
        // Nothing to change: a friendly word in the list's place.
        let (cx, cy) = (list[0] + list[2] / 2, list[1] + 34);
        ui.c.circle_f(cx as f32, cy as f32, 26.0, kit::with_alpha(kit::TEAL, 0.12));
        ui.c.ring_f(cx as f32, cy as f32, 26.0, 1.0, kit::with_alpha(kit::TEAL, 0.40));
        ui.icon(Icon::Check, [cx - 26, cy - 26, 52, 52], 20, kit::TEAL);
        ui.c.text(t("launcher.recommend.review.none"), [list[0], cy + 36, list[2], 24], 16, 600, kit::INK, LINE | DT_CENTER);
        let text = t("launcher.recommend.review.none_text");
        let text_w = (list[2] - 80).min(560);
        let text_h = ui.c.text_height(text, text_w, 13, 400);
        ui.c.text(text, [list[0] + (list[2] - text_w) / 2, cy + 64, text_w, text_h], 13, 400, kit::SUBTEXT, DT_WORDBREAK | DT_CENTER);
    } else {
        ui.hairline(list[0], list[1] - 1, list[2]);
        let first = ui.scroll_begin("recommend.review", list);
        let mut at = first;
        for (n, (p, l)) in parts.iter().zip(lines).enumerate() {
            let r = if n + 1 == parts.len() { p.row().last() } else { p.row() };
            let placed = ui.row(list[0], at, inner_w, &r);
            if ui.visible(at, placed.h) {
                change(ui, c, l, p.applied, [placed.right[0], at + 14, CHANGE_W, 22]);
            }
            at += placed.h;
        }
        ui.scroll_end(at - first);
        ui.hairline(list[0], list[1] + list[3], list[2]);
    }
    if let Some(note) = note {
        ui.c.text(note, [x, list[1] + list[3] + 12, inner_w, note_h], 12, 400, kit::DIM, DT_WORDBREAK);
    }
    // The buttons, from the right: Apply (the lines that change something)
    // and Cancel, or Close alone.
    let by = top + height - 24 - BUTTON_H;
    let right = left + panel_w - 32;
    if applicable > 0 {
        let label = tf("launcher.recommend.review.apply", &[&applicable]);
        let right = ui.button_right(right, by, &Button::primary(&label).icon(Icon::Check).enabled(!running()), REC_APPLY);
        ui.button_right(right, by, &Button::secondary(t("launcher.recommend.review.cancel")), REC_CLOSE);
    } else {
        ui.button_right(right, by, &Button::secondary(t("launcher.recommend.review.close")), REC_CLOSE);
    }
}

/// "now → proposed" for `line` on the right of its row, in `at`: what is set
/// now dimmed, the proposal in teal (dimmed too where it is not applied).
fn change(ui: &mut Ui, c: &Choices, line: &Line, applied: bool, at: Rect) {
    let (from, to) = (value_name(c, &line.key, &line.from), value_name(c, &line.key, &line.to));
    let to_w = ui.c.text_width(&to, 13, 600).min(at[2] / 2);
    let [x, y, w, h] = at;
    ui.c.text(&to, [x + w - to_w - 2, y, to_w + 2, h], 13, 600, if applied { kit::TEAL } else { kit::DIM }, LINE | DT_RIGHT);
    ui.c.text(&format!("{from}  \u{2192}"), [x, y, w - to_w - 10, h], 13, 400, kit::DIM, LINE | DT_RIGHT);
}

/// A fix's button: plain for a page it opens, tinted in the check's colour
/// for a change to the PC, with a shield where Windows will ask for an
/// administrator.
fn button_of<'a>(fix: Fix, level: Level, enabled: bool) -> Button<'a> {
    let b = Button::secondary(fix.label()).enabled(enabled);
    if !fix.changes() {
        b.icon(Icon::Open)
    } else {
        b.tone(tone_of(level)).icon(if fix.admin() { Icon::Admin } else { Icon::Repair })
    }
}

/// One check at `x`, `y`, `w` wide: the kit's row, with its fix's button on
/// the right and under the button what the fix asks of the player. Returns
/// the row's height.
fn row(ui: &mut Ui, x: i32, y: i32, w: i32, k: &Check, busy: bool, last: bool) -> i32 {
    let tone = tone_of(k.level);
    // The room on the right: the button, and under it a line for each
    // thing the fix asks of the player.
    let fix = k.fix.map(|fix| {
        let button = button_of(fix, k.level, !busy);
        let notes = fix.notes();
        let button_w = ui.button_w(&button).clamp(96, FIX_W);
        let widest = notes.iter().map(|n| ui.c.text_width(n, 12, 400) + 2).max().unwrap_or(0);
        (fix, button, button_w, button_w.max(widest.min(FIX_W)), notes)
    });
    let column = fix.as_ref().map_or(0, |f| f.3);
    let under = fix.as_ref().map_or(0, |f| if f.4.is_empty() { 0 } else { 4 + NOTE_H * f.4.len() as i32 });
    let line = Row::new(&k.name).text(&k.found).dot(tone, false).tag(k.level.word(), tone).right(column).last();
    let needed = if fix.is_some() { 14 + BUTTON_H + under + 14 } else { 0 };
    let h = ui.row_h(w, &line).max(needed);
    if !ui.visible(y, h) {
        return h;
    }
    // The row lights up a little under the mouse.
    let lit = ui.hover([x - 12, y, w + 24, h], kit::key("checks.row", k.id as u64));
    if lit > 0.01 {
        ui.c.round_argb([x - 12, y + 2, w + 24, h - 4], 8, kit::with_alpha(0xffffff, 0.035 * lit));
    }
    ui.row(x, y, w, &line);
    if let Some((fix, button, button_w, column, notes)) = fix {
        let top = y + (h - BUTTON_H - under) / 2;
        ui.button([x + w - button_w, top, button_w, BUTTON_H], &button, FIX + fix.index() as u32);
        for (n, note) in notes.iter().enumerate() {
            ui.c.text(note, [x + w - column, top + BUTTON_H + 4 + NOTE_H * n as i32, column, NOTE_H], 12, 400, kit::DIM, LINE | DT_RIGHT);
        }
    }
    if !last {
        ui.hairline(x, y + h - 1, w);
    }
    h
}

/// A click on one of this page's own regions: `id` is the number the page
/// gave when it drew it. The window paints again afterwards.
pub(super) fn click(window: HWND, id: u32, c: &Choices) {
    match id {
        AGAIN => pcchecks::look(window, c, true),
        FIX_ALL => make(window, c, &pcchecks::fixable(&pcchecks::report().checks)),
        // The recommended settings (2026-12-11): cmac is asked with what
        // the window shows (the game's place as typed too); its review opens
        // when it answers. Not while the game or a job runs.
        REC_SHOW if running() => super::status(window, t("launcher.recommend.busy")),
        REC_SHOW => recommend::look(window, &super::chosen(window)),
        REC_APPLY => apply_review(window),
        REC_CLOSE => recommend::close(),
        _ => {
            if let Some(fix) = id.checked_sub(FIX).and_then(|n| Fix::ALL.get(n as usize)) {
                make(window, c, &[*fix]);
            }
        }
    }
}

/// Makes `fixes`, asking first where one changes this PC (a page opened in
/// the browser changes nothing and is not asked about).
fn make(window: HWND, c: &Choices, fixes: &[Fix]) {
    if fixes.is_empty() {
        return;
    }
    if let Some(question) = pcchecks::question(fixes)
        && !super::yes(window, &question)
    {
        return;
    }
    if !pcchecks::apply(window, c, fixes) {
        super::status(window, t("launcher.checks.page.busy"));
    } else if fixes.iter().any(|f| f.changes()) {
        // 2026-12-17. Show the read-back result and any pending restart once.
        super::hub::watch_fix();
    }
}

/// Apply in the recommended settings' review, the player's own word
/// (2026-12-11): the lines the launcher owns go into its choices, kept at
/// once as any choice changed on a page (so the Settings page shows them and
/// the next Play writes them); cmac's own lines go into its files. The card
/// then says how many were applied. Not while the game or a job runs.
fn apply_review(window: HWND) {
    let Some(review) = recommend::state().review else { return };
    if running() {
        super::status(window, t("launcher.recommend.busy"));
        return;
    }
    let applied = super::with(|s| recommend::apply_to_choices(&mut s.choices, &review)).unwrap_or_default();
    super::saved(window);
    let c = super::chosen(window);
    let written = super::super::home().map_err(|e| format!("{e:#}")).and_then(|home| recommend::apply_to_cmac(&c, &home, &review, &applied));
    let (ok, text) = match written {
        Ok(n) => match applied.len() + n {
            1 => (true, t("launcher.recommend.applied_one").to_owned()),
            n => (true, tf("launcher.recommend.applied_many", &[&n])),
        },
        Err(why) => (false, tf("launcher.recommend.write_failed", &[&why])),
    };
    super::status(window, &text);
    recommend::applied(ok, text);
}

/// The mouse wheel turned over this page: the kit moves the list.
pub(super) fn wheel(by: i32) -> bool {
    let _ = by;
    false
}

/// For the pictures (tests only): the sample the page shows when it is
/// drawn, `pcchecks::sample`'s number (0: all in order; 1: with things to
/// look at; 2: the first look running; 3: after "Fix all"; 4: while a fix
/// is made), and since 2026-12-11 the recommended settings'
/// (`recommend::sample`: 5, the review with lines; 6, the review with
/// nothing to change; 7, the card when cmac could not be read; 8, the card
/// after Apply).
#[cfg(test)]
pub(super) fn sample(n: u32) {
    SAMPLE.store(n, std::sync::atomic::Ordering::Relaxed);
}

/// What the page offered to click when its sample `n` was drawn (tests
/// only): `ids` are the numbers of the regions that paint registered.
/// With things to look at there is "Check again", "Fix all" and a row's own
/// button; after "Fix all" nothing is left for it; while the first look
/// runs or a fix is made nothing on the page can be clicked, so nothing is
/// started twice.
#[cfg(test)]
pub(super) fn offered(n: u32, ids: &[u32]) {
    let rows = ids.iter().filter(|id| **id >= FIX).count();
    match n {
        1 => assert!(ids.contains(&AGAIN) && ids.contains(&FIX_ALL) && rows >= 1, "{ids:?}"),
        2 | 4 => assert!(ids.is_empty(), "{ids:?}"),
        3 => assert!(ids.contains(&AGAIN) && !ids.contains(&FIX_ALL), "{ids:?}"),
        // The review over the page (2026-12-11): its own buttons alone,
        // Apply and Cancel, or Close where nothing would change.
        5 => assert!(ids.contains(&REC_APPLY) && ids.contains(&REC_CLOSE) && !ids.contains(&AGAIN) && !ids.contains(&REC_SHOW), "{ids:?}"),
        6 => assert!(ids == [REC_CLOSE], "{ids:?}"),
        // The card's own button, as "Try again" or after Apply.
        7 | 8 => assert!(ids.contains(&AGAIN) && ids.contains(&REC_SHOW) && rows == 0, "{ids:?}"),
        _ => assert!(ids.contains(&AGAIN) && !ids.contains(&FIX_ALL) && rows == 0, "{ids:?}"),
    }
    // The recommended settings' card is there to click wherever the page is
    // (2026-12-11), never while a look or a fix runs.
    if matches!(n, 0 | 1 | 3) {
        assert!(ids.contains(&REC_SHOW), "{ids:?}");
    }
    // Every row's button is one of the fixes there are.
    assert!(ids.iter().filter(|id| **id >= FIX).all(|id| ((id - FIX) as usize) < Fix::ALL.len()), "{ids:?}");
}
