//! The Ready Check page (2026-12-18, the launcher revamp), rebuilt after
//! vodka 0.7.7's System page (skuza-oss/vodka, GPL-3.0-or-later:
//! `launcher/src/pages/system.ts`) in Mudskipper's own kit. One scrolling
//! page of three cards:
//!
//! - **PC recommendations** (`launcher\pcchecks.rs`): how many checks
//!   passed, "Check again", "Fix all (n)" (asked first with each change
//!   listed) and "Undo" for the Windows settings the fixes changed; the
//!   checks that want a look first, each with its state, one line and its
//!   action (with "Needs administrator" and "Restart" where so); the passed
//!   ones folded under "N checks passed".
//! - **Recommended settings for your card** (`launcher\recommend.rs`):
//!   vodka's settings for the card's video memory, with Apply. Last and
//!   folded since 2026-12-25 (the owner: minimised, with the components up).
//! - **Components** (`launcher\addons.rs`): "Recommended for your GPU" with
//!   how many are verified and "Install recommended", then "Optional", each
//!   with its state, which engine loads it, Install, Repair or Remove; the
//!   components folder with Open folder. The Components page of before
//!   (`page_runtimes.rs`) is folded into this card; opening it opens here.
//!
//! `draw` runs while the window's state is locked: it must not call the
//! window's own functions (`super::status`, `super::say`); `click` may.

use std::sync::atomic::{AtomicBool, Ordering};

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::DT_WORDBREAK;

use super::super::addons::{self, Job, Place, Status};
use super::super::choices::Choices;
use super::super::pcchecks::{self, Check, Fix, Level, Report};
use super::super::recommend::{self, Advice};
use super::ask;
use super::kit::{self, BUTTON_H, Button, Icon, LINE, Rect, Row, Tone, Ui};

/// The page's own clickable places.
const AGAIN: u32 = 1;
const FIX_ALL: u32 = 2;
const UNDO: u32 = 3;
const PASSED: u32 = 4;
const LOW_APPLY: u32 = 5;
const PARTS_ALL: u32 = 6;
const PARTS_FOLDER: u32 = 7;
/// The separate component manager (`Components.exe`, 2026-12-17) where it
/// is beside the launcher.
const PARTS_MANAGER: u32 = 8;
/// The recommended settings opened or closed.
const LOW: u32 = 9;
/// A check's own button, by its fix's place in `Fix::ALL`.
const FIX: u32 = 100;
/// A component's Install or Repair, and its Remove, by its place in
/// `addons::PACKAGES`.
const PART: u32 = 300;
const PART_REMOVE: u32 = 400;

const GAP: i32 = 14;
const PAD: i32 = 20;
/// The widest a row's action and its notes may be.
const ACTION_W: i32 = 210;

/// The passed checks unfolded (vodka's `<details>`).
static PASSED_OPEN: AtomicBool = AtomicBool::new(false);
/// The recommended settings unfolded (2026-12-25).
static LOW_OPEN: AtomicBool = AtomicBool::new(false);
/// "Components" asked for (a bottom chip, the old Components page): the
/// page scrolls there at its next paint.
static TO_COMPONENTS: AtomicBool = AtomicBool::new(false);

/// The sample the pictures show (tests only).
#[cfg(test)]
static SAMPLE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(not(test))]
fn shown(_c: &Choices) -> Report {
    pcchecks::report()
}

/// In the tests a sample PC's checks, never this PC's: 0 all passing, 1
/// several to look at, 2 the first look, 3 after "Fix all", 4 a fix being
/// made, 5 a fix refused (Windows' question answered No); 6 to 8 the
/// lower-end card and the components alone.
#[cfg(test)]
fn shown(c: &Choices) -> Report {
    match SAMPLE.load(Ordering::Relaxed) {
        5 => {
            let mut r = pcchecks::sample(c.maker, 1);
            r.said = Some(pcchecks::Said { ok: false, text: tf("launcher.checks.done.none", &[&t("launcher.checks.why.declined")]) });
            r
        }
        n if n >= 6 => pcchecks::sample(c.maker, 0),
        n => pcchecks::sample(c.maker, n),
    }
}

/// The card's name and memory ("" and `None`: not known; 2026-12-19, the
/// recommendation goes by the card, not its memory alone).
#[cfg(not(test))]
fn card() -> (String, Option<u64>) {
    crate::launcher::pc::pc().card.as_ref().map_or((String::new(), None), |(_, name, bytes)| (name.clone(), Some(*bytes)))
}

#[cfg(test)]
fn card() -> (String, Option<u64>) {
    if SAMPLE.load(Ordering::Relaxed) == 6 { ("NVIDIA GeForce RTX 2060".to_owned(), Some(6 << 30)) } else { ("NVIDIA GeForce RTX 4080".to_owned(), Some(16 << 30)) }
}

/// Which cards a sample shows (tests only): the components alone for 7 and
/// 8, the lower-end card on top for 6.
#[cfg(not(test))]
fn cards() -> (bool, bool) {
    (true, true)
}

#[cfg(test)]
fn cards() -> (bool, bool) {
    let n = SAMPLE.load(Ordering::Relaxed);
    (n < 6, n < 7)
}

/// Whether the game or a job runs: nothing is changed then.
fn running() -> bool {
    super::super::BUSY.load(Ordering::Acquire)
}

fn tone_of(level: Level) -> Tone {
    match level {
        Level::Good => Tone::Good,
        Level::Info => Tone::Idle,
        Level::Recommended => Tone::Warn,
        Level::Problem => Tone::Bad,
    }
}

/// Opens the page at its Components card (the bottom bar's chips and the
/// old Components page).
pub(super) fn to_components() {
    TO_COMPONENTS.store(true, Ordering::Relaxed);
}

pub(super) fn draw(ui: &mut Ui, area: Rect, c: &Choices) {
    #[cfg(test)]
    sample_for(c.maker);
    let r = shown(c);
    let parts = addons::view();
    let advice = { let (name, bytes) = card(); recommend::advice(c, &name, bytes, None) };
    let [x, y, w, h] = ui.page_header(area, t("launcher.nav.checks"), t("launcher.checks.page.sub"));
    let view = [x, y, w, h - 12];
    let top = ui.scroll_begin("checks", view);
    let mut at = top;
    let (pc, low) = cards();
    if pc {
        at += pc_card(ui, x, at, w - 12, &r) + GAP;
    }
    let components_at = at - top;
    at += parts_card(ui, x, at, w - 12, &parts) + GAP;
    if low {
        at += low_card(ui, x, at, w - 12, &advice) + GAP;
    }
    ui.scroll_end(at - top);
    if TO_COMPONENTS.swap(false, Ordering::Relaxed) {
        kit::scroll_to("checks", components_at);
        ui.keep_moving();
    }
}

/// A card's title row: its name, a tag beside it, and buttons from the
/// right (each: label, icon, primary, enabled, id). Returns the left edge
/// the buttons left.
fn title_row(ui: &mut Ui, x: i32, y: i32, w: i32, title: &str, tag: Option<(&str, Tone)>, buttons: &[(&str, Icon, bool, bool, u32)]) -> i32 {
    let mut right = x + w - PAD;
    for &(label, icon, primary, enabled, id) in buttons {
        let b = if primary { Button::primary(label) } else { Button::secondary(label) }.icon(icon).enabled(enabled);
        right = ui.button_right(right, y, &b, id);
    }
    ui.c.text(title, [x + PAD, y + 6, w - 2 * PAD, 26], 17, 600, kit::INK, LINE);
    if let Some((word, tone)) = tag {
        let tx = x + PAD + ui.c.text_width(title, 17, 600) + 12;
        if tx + ui.tag_w(word) < right {
            ui.tag(tx, y + 9, word, tone);
        }
    }
    right
}

/// A check's row with its action and notes; its height.
fn check_row(ui: &mut Ui, x: i32, y: i32, w: i32, k: &Check, busy: bool, last: bool) -> i32 {
    let notes: Vec<&str> = k.fix.map(Fix::notes).unwrap_or_default();
    let mut row = Row::new(&k.name).text(&k.found).dot(tone_of(k.level), false);
    // (Information has no word beside it: it is not a check's verdict.)
    if k.level != Level::Info {
        row = row.tag(k.level.word(), tone_of(k.level));
    }
    if k.fix.is_some() {
        row = row.right(ACTION_W);
    }
    // (The row's own line under it is left out: the action's notes can
    // make the row taller than its text, and the line goes under both.)
    row = row.last();
    let min_h = if k.fix.is_some() { 14 + BUTTON_H + 4 + 17 * notes.len() as i32 + 12 } else { 0 };
    let placed = ui.row(x, y, w, &row);
    let h = placed.h.max(min_h);
    if let Some(fix) = k.fix {
        let label = fix.label();
        let b = Button::secondary(label).icon(if fix.changes() { Icon::Repair } else { Icon::Open }).enabled(!busy && !running());
        let bw = ui.button_w(&b).min(ACTION_W);
        let bx = x + w - bw;
        ui.button([bx, y + 14, bw, BUTTON_H], &b, FIX + fix.index() as u32);
        for (n, note) in notes.iter().enumerate() {
            let icon = if fix.admin() && n == 0 { Icon::Admin } else { Icon::Refresh };
            let ny = y + 14 + BUTTON_H + 4 + 17 * n as i32;
            ui.icon(icon, [x + w - ACTION_W, ny, 14, 17], 10, kit::DIM);
            ui.c.text(note, [x + w - ACTION_W + 18, ny, ACTION_W - 18, 17], 12, 400, kit::DIM, LINE);
        }
    }
    if !last {
        ui.hairline(x, y + h - 1, w);
    }
    h
}

/// "PC recommendations": vodka's checks card. Its height. (The first setup's
/// "This PC" step shows it too, 2026-12-22.)
pub(super) fn pc_card(ui: &mut Ui, x: i32, y: i32, w: i32, r: &Report) -> i32 {
    let busy = r.looking || r.fixing || (!r.looked && !r.off);
    if r.off {
        ui.empty([x, y, w, 200], Icon::Shield, t("launcher.checks.page.off"), t("launcher.checks.page.off_text"));
        return 200;
    }
    let passing: Vec<&Check> = r.checks.iter().filter(|k| k.level == Level::Good).collect();
    // Information (2026-12-18): shown as it is, under what needs looking at,
    // and never counted as a check.
    let info: Vec<&Check> = r.checks.iter().filter(|k| k.level == Level::Info).collect();
    let counted = r.checks.len() - info.len();
    let failing: Vec<&Check> = {
        let mut v: Vec<&Check> = r.checks.iter().filter(|k| matches!(k.level, Level::Problem | Level::Recommended)).collect();
        v.sort_by_key(|k| std::cmp::Reverse(k.level));
        v
    };
    let fixes = pcchecks::fixable(&r.checks);
    let undo = !busy && has_undo();
    let fix_label = tf("launcher.checks.page.fix_all", &[&fixes.len()]);
    let mut buttons: Vec<(&str, Icon, bool, bool, u32)> = Vec::new();
    if !fixes.is_empty() {
        buttons.push((fix_label.as_str(), Icon::Check, true, !busy && !running(), FIX_ALL));
    }
    buttons.push((t("launcher.checks.page.again"), Icon::Refresh, false, !busy, AGAIN));
    if undo {
        buttons.push((t("launcher.checks.page.undo"), Icon::Restore, false, !running(), UNDO));
    }
    let passed = tf("launcher.checks.page.passed", &[&passing.len(), &counted]);
    let tag = if busy { None } else if failing.is_empty() { Some((passed.as_str(), Tone::Good)) } else { Some((passed.as_str(), Tone::Warn)) };
    // The card drawn behind once its height is known: its rows first into
    // a measure, then for real (the kit draws as it goes).
    let start = y;
    let mut at = y + 18;
    let title_y = at;

    // Title and the line under it.
    // (A fix that simply worked says nothing: its row leaves the list,
    // 2026-12-18, the user: "remove the 'done' screen".)
    let said = r.said.as_ref().filter(|s| !(s.ok && [t("launcher.checks.done.ok"), t("launcher.checks.undo.done")].contains(&s.text.as_str())));
    let line = match (said, busy) {
        (_, true) if r.fixing => (t("launcher.checks.page.fixing_text").to_owned(), kit::SUBTEXT),
        (_, true) => (t("launcher.checks.page.checking_text").to_owned(), kit::SUBTEXT),
        (Some(said), false) => (said.text.clone(), if said.ok { kit::TEAL } else { kit::AMBER }),
        (None, false) if failing.is_empty() => (t("launcher.checks.page.good_text").to_owned(), kit::SUBTEXT),
        (None, false) => (t("launcher.checks.page.hint").to_owned(), kit::SUBTEXT),
    };
    let text_w = w - 2 * PAD;
    let line_h = ui.c.text_height(&line.0, text_w, 13, 400);
    let rows_h: i32 = if !r.looked {
        150
    } else {
        failing.iter().chain(&info).map(|k| row_height(ui, w - 2 * PAD, k)).sum::<i32>()
            + 52
            + if PASSED_OPEN.load(Ordering::Relaxed) { passing.iter().map(|k| row_height(ui, w - 2 * PAD, k)).sum::<i32>() } else { 0 }
    };
    let total = 18 + BUTTON_H + 8 + line_h + 12 + rows_h + 10;
    ui.card([x, start, w, total]);
    title_row(ui, x, title_y, w, t("launcher.checks.title"), tag, &buttons);
    at += BUTTON_H + 8;
    if busy {
        ui.dot(x + PAD + 6, at + 9, Tone::Busy, true);
        ui.c.text(&line.0, [x + PAD + 20, at, text_w - 20, line_h], 13, 400, line.1, DT_WORDBREAK);
    } else {
        ui.c.text(&line.0, [x + PAD, at, text_w, line_h], 13, 400, line.1, DT_WORDBREAK);
    }
    at += line_h + 12;
    if !r.looked {
        ui.c.text(t("launcher.checks.page.looking_text"), [x + PAD, at + 40, text_w, 22], 13, 400, kit::DIM, LINE);
        return total;
    }
    ui.hairline(x + PAD, at, w - 2 * PAD);
    for k in failing.iter().chain(&info) {
        at += check_row(ui, x + PAD, at, w - 2 * PAD, k, busy, false);
    }
    // vodka's "N checks passed" fold.
    let open = PASSED_OPEN.load(Ordering::Relaxed);
    let fold = tf("launcher.checks.page.passed_fold", &[&passing.len()]);
    let fold_row = Row::new(&fold).dot(Tone::Good, false).chevron(open).last();
    let placed_h = 52;
    ui.hit([x + PAD, at, w - 2 * PAD, placed_h], PASSED);
    ui.row(x + PAD, at + (placed_h - ui.row_h(w - 2 * PAD, &fold_row)) / 2, w - 2 * PAD, &fold_row);
    at += placed_h;
    if open {
        for (n, k) in passing.iter().enumerate() {
            at += check_row(ui, x + PAD, at, w - 2 * PAD, k, busy, n + 1 == passing.len());
        }
    }
    total
}

/// The height [`check_row`] comes out at.
fn row_height(ui: &Ui, w: i32, k: &Check) -> i32 {
    let mut row = Row::new(&k.name).text(&k.found).dot(tone_of(k.level), false).last();
    if k.level != Level::Info {
        row = row.tag(k.level.word(), tone_of(k.level));
    }
    if k.fix.is_some() {
        row = row.right(ACTION_W);
    }
    let notes = k.fix.map(|f| f.notes().len()).unwrap_or(0) as i32;
    let min_h = if k.fix.is_some() { 14 + BUTTON_H + 4 + 17 * notes + 12 } else { 0 };
    ui.row_h(w, &row).max(min_h)
}

/// Whether Undo has anything to put back (read at most once a second).
#[cfg(not(test))]
fn has_undo() -> bool {
    static SEEN: std::sync::Mutex<(u64, bool)> = std::sync::Mutex::new((0, false));
    let now = super::now_ms();
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if now.saturating_sub(seen.0) > 1000 {
        *seen = (now, !pcchecks::undoable().is_empty());
    }
    seen.1
}

#[cfg(test)]
fn has_undo() -> bool {
    SAMPLE.load(Ordering::Relaxed) == 3
}

/// "Recommended settings for your card": the table's settings for the card. Its height.
/// Smaller and quieter since 2026-12-21 (the owner: players should pick their own settings;
/// shown, not pushed): lines of 30, no warning colour, and Apply a plain button.
fn low_card(ui: &mut Ui, x: i32, y: i32, w: i32, a: &Advice) -> i32 {
    const LINE_H: i32 = 30;
    const FOLDED_H: i32 = 52;
    let n = a.to_apply();
    let tag = if a.lines.is_empty() || n == 0 { (t("launcher.lowend.tag_ok"), Tone::Good) } else { (t("launcher.lowend.tag"), Tone::Idle) };
    let open = LOW_OPEN.load(Ordering::Relaxed);
    let fold = Row::new(t("launcher.recommend.title")).tag(tag.0, tag.1).chevron(open).last();
    if !open {
        ui.card([x, y, w, FOLDED_H]);
        ui.hit([x, y, w, FOLDED_H], LOW);
        ui.row(x + PAD, y + (FOLDED_H - ui.row_h(w - 2 * PAD, &fold)) / 2, w - 2 * PAD, &fold);
        return FOLDED_H;
    }
    let apply = tf("launcher.lowend.apply", &[&n]);
    let buttons: Vec<(&str, Icon, bool, bool, u32)> = if n > 0 { vec![(apply.as_str(), Icon::Check, false, !running(), LOW_APPLY)] } else { Vec::new() };
    let summary = a.summary();
    let text_w = w - 2 * PAD;
    let about = t("launcher.lowend.about");
    let about_h = ui.c.text_height(about, text_w, 12, 400);
    let summary_h = ui.c.text_height(&summary, text_w, 12, 400);
    let total = 14 + BUTTON_H + 4 + summary_h + 2 + about_h + 8 + LINE_H * a.lines.len() as i32 + 8;
    ui.card([x, y, w, total]);
    let left = title_row(ui, x, y + 14, w, "", None, &buttons);
    let named = [x + PAD, y + 14 + (BUTTON_H - ui.row_h(w - 2 * PAD, &fold)) / 2];
    ui.hit([x, y, left - x - 8, 14 + BUTTON_H], LOW);
    ui.row(named[0], named[1], left - x - PAD - 8, &fold);
    let mut at = y + 14 + BUTTON_H + 4;
    ui.c.text(&summary, [x + PAD, at, text_w, summary_h], 12, 400, kit::SUBTEXT, DT_WORDBREAK);
    at += summary_h + 2;
    ui.c.text(about, [x + PAD, at, text_w, about_h], 12, 400, kit::DIM, DT_WORDBREAK);
    at += about_h + 8;
    for line in &a.lines {
        ui.hairline(x + PAD, at, text_w);
        let tone = if !line.matches { Tone::Idle } else { Tone::Good };
        ui.dot(x + PAD + 7, at + LINE_H / 2, tone, false);
        ui.c.text(line.name, [x + PAD + 22, at + 5, 240, 20], 13, 600, kit::INK, LINE);
        let value = format!("{}  \u{2192}  {}", line.now, line.wanted);
        ui.c.text(&value, [x + PAD + 270, at + 5, text_w - 270, 20], 12, 400, kit::SUBTEXT, LINE);
        at += LINE_H;
    }
    total
}

/// A component's row: its state, the line of which engine loads it (or its
/// job), and its buttons. Its height.
fn part_row(ui: &mut Ui, x: i32, y: i32, w: i32, row: &addons::Row, locked: bool) -> i32 {
    let tone = match (&row.job, row.status) {
        (Some(Job::Working(..)), _) => Tone::Busy,
        (Some(Job::Failed(_)), _) => Tone::Bad,
        (_, Status::Verified) => Tone::Good,
        (_, Status::NeedsRepair) => Tone::Warn,
        (_, Status::Missing) => Tone::Idle,
    };
    let line = part_line(row);
    let r = Row::new(row.title).text(&line).dot(tone, matches!(row.job, Some(Job::Working(..)))).tag(row.word(), tone).right(ACTION_W);
    let placed = ui.row(x, y, w, &r);
    let index = addons::PACKAGES.iter().position(|p| p.id == row.id).unwrap_or(0) as u32;
    let mut right = x + w;
    let top = y + (placed.h - BUTTON_H) / 2;
    if let Some(Job::Working(done, total)) = &row.job {
        let ratio = total.map(|t| *done as f32 / t.max(1) as f32);
        ui.progress([x + w - ACTION_W, y + placed.h / 2 - 3, ACTION_W, 6], ratio, false);
        return placed.h;
    }
    let installed_here = matches!(row.place, Place::Folder(_)) && row.status != Status::Missing;
    match row.status {
        Status::Missing => right = ui.button_right(right, top, &Button::secondary(t("launcher.parts.install")).icon(Icon::Add).enabled(!locked), PART + index),
        Status::NeedsRepair => right = ui.button_right(right, top, &Button::secondary(t("launcher.parts.repair")).icon(Icon::Repair).tone(Tone::Warn).enabled(!locked), PART + index),
        Status::Verified => {}
    }
    if installed_here {
        ui.button_right(right, top, &Button::quiet(t("launcher.parts.remove")).icon(Icon::Delete).enabled(!locked), PART_REMOVE + index);
    }
    placed.h
}

/// A component's line: what it is and which engine loads it, or what its
/// last job came to.
fn part_line(row: &addons::Row) -> String {
    match &row.job {
        Some(Job::Failed(why)) => tf("launcher.parts.said.failed", &[why]),
        Some(Job::Done(said)) => format!("{said} {}", row.used()),
        _ => format!("{} {}", row.detail, row.used()),
    }
}

/// "Components": recommended for the card, then optional. Its height.
fn parts_card(ui: &mut Ui, x: i32, y: i32, w: i32, v: &addons::View) -> i32 {
    let locked = running() || v.looking || addons::busy();
    let (verified, n) = v.verified();
    let missing = v.to_install().len();
    let install = tf("launcher.parts.install_recommended", &[&missing]);
    let buttons: Vec<(&str, Icon, bool, bool, u32)> = if missing > 0 { vec![(install.as_str(), Icon::Add, true, !locked, PARTS_ALL)] } else { Vec::new() };
    let rw = w - 2 * PAD;
    let rows_h = |ui: &Ui, rows: &[addons::Row]| rows.iter().map(|r| ui.row_h(rw, &Row::new(r.title).text(&part_line(r)).dot(Tone::Good, false).tag(r.word(), Tone::Good).right(ACTION_W))).sum::<i32>();
    let body = if !v.known { 120 } else { 34 + rows_h(ui, &v.recommended) + 12 + 34 + rows_h(ui, &v.optional) + 12 + 30 };
    let total = 18 + BUTTON_H + 10 + body + 10;
    ui.card([x, y, w, total]);
    let tag = tf("launcher.parts.verified", &[&verified, &n]);
    let tone = if verified == n && v.known { Tone::Good } else { Tone::Warn };
    title_row(ui, x, y + 18, w, t("launcher.parts.title"), v.known.then_some((tag.as_str(), tone)), &buttons);
    let mut at = y + 18 + BUTTON_H + 10;
    if !v.known {
        ui.dot(x + PAD + 6, at + 9, Tone::Busy, true);
        ui.c.text(t("launcher.parts.looking"), [x + PAD + 20, at, rw - 20, 22], 13, 400, kit::SUBTEXT, LINE);
        return total;
    }
    at += ui.section(x + PAD, at, rw, t("launcher.parts.recommended"));
    for row in &v.recommended {
        at += part_row(ui, x + PAD, at, rw, row, locked);
    }
    at += 12;
    at += ui.section(x + PAD, at, rw, t("launcher.parts.optional"));
    for row in &v.optional {
        at += part_row(ui, x + PAD, at, rw, row, locked);
    }
    at += 12;
    let folder = tf("launcher.parts.folder", &[&v.folder.display()]);
    let b = Button::link(t("launcher.runtimes.open_folder")).icon(Icon::Folder);
    let mut left = ui.button_right(x + w - PAD, at - 6, &b, PARTS_FOLDER);
    if manager_here() {
        left = ui.button_right(left, at - 6, &Button::link(t("launcher.parts.manager")).enabled(!running()), PARTS_MANAGER);
    }
    ui.c.mono(&folder, [x + PAD, at, left - x - PAD - 8, 18], 12, kit::DIM, LINE);
    total
}

/// Whether `Components.exe` is beside the launcher (looked at once).
fn manager_here() -> bool {
    static HERE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HERE.get_or_init(|| std::env::current_exe().is_ok_and(|exe| exe.with_file_name("Components.exe").is_file()))
}

pub(super) fn click(window: HWND, id: u32, c: &Choices) {
    match id {
        LOW => _ = LOW_OPEN.fetch_xor(true, Ordering::Relaxed),
        AGAIN => {
            pcchecks::look(window, c, true);
            addons::look(window, c.maker, true);
        }
        FIX_ALL => make(window, c, &pcchecks::fixable(&pcchecks::report().checks)),
        UNDO => {
            let kept = pcchecks::undoable();
            if !kept.is_empty() && ask::yes(window, undo_box(&kept)) {
                if pcchecks::undo(window, c) {
                    super::hub::watch_fix();
                } else {
                    busy(window);
                }
            }
        }
        PASSED => {
            PASSED_OPEN.fetch_xor(true, Ordering::Relaxed);
        }
        LOW_APPLY => apply_low(window, c),
        PARTS_ALL => {
            let ids = addons::view().to_install();
            parts(window, c, ids, false);
        }
        PARTS_FOLDER => addons::open_folder(window, &addons::view().folder),
        PARTS_MANAGER => super::hub::act(window, super::hub::Action::Components),
        _ if id >= PART_REMOVE => {
            if let Some(p) = addons::PACKAGES.get((id - PART_REMOVE) as usize) {
                parts(window, c, vec![p.id], true);
            }
        }
        _ if id >= PART => {
            if let Some(p) = addons::PACKAGES.get((id - PART) as usize) {
                parts(window, c, vec![p.id], false);
            }
        }
        _ => {
            if let Some(fix) = id.checked_sub(FIX).and_then(|n| Fix::ALL.get(n as usize)) {
                make(window, c, &[*fix]);
            }
        }
    }
}

/// Installs, repairs or removes components, asking first: what is
/// downloaded from where, or what is taken out.
fn parts(window: HWND, c: &Choices, ids: Vec<&'static str>, remove: bool) {
    if ids.is_empty() || running() {
        return;
    }
    let v = addons::view();
    let rows: Vec<&addons::Row> = v.recommended.iter().chain(v.optional.iter()).filter(|r| ids.contains(&r.id)).collect();
    if ask::yes(window, parts_box(&rows, remove)) && !addons::start(window, c.maker, ids, remove) {
        busy(window);
    }
}

/// Components installed or taken out: each, and where it comes from or goes.
pub(super) fn parts_box(rows: &[&addons::Row], remove: bool) -> ask::Popup {
    let mut popup = ask::Popup::question(t(if remove { "launcher.pop.parts.remove_title" } else { "launcher.pop.parts.title" })).icon(Icon::Layers);
    for r in rows {
        popup = popup.line(r.title, match (&r.place, remove) {
            (Place::BuiltIn(..), false) => t("launcher.pop.parts.from_exe").to_owned(),
            (Place::Folder(dir), _) => dir.display().to_string(),
            _ => String::new(),
        });
    }
    if remove {
        popup.yes_danger(t("launcher.pop.parts.remove_go")).cancel(t("launcher.pop.cancel"))
    } else {
        popup.note(t("launcher.pop.parts.note")).yes(t("launcher.pop.parts.go")).cancel(t("launcher.pop.cancel"))
    }
}

/// What the fixes change on this PC, a line each, and what they ask of the
/// player.
pub(super) fn fix_box(asked: &pcchecks::Asked) -> ask::Popup {
    let popup = ask::Popup::question(t("launcher.pop.fix.title")).icon(Icon::Repair).note(asked.notes.join("\n"));
    asked.lines.iter().fold(popup, |p, line| p.line(line.as_str(), "")).yes(t("launcher.pop.fix.go")).cancel(t("launcher.pop.cancel"))
}

/// What Undo puts back, a line each.
pub(super) fn undo_box(kept: &[String]) -> ask::Popup {
    let popup = ask::Popup::question(t("launcher.pop.undo.title")).icon(Icon::Clock);
    kept.iter().fold(popup, |p, line| p.line(line.as_str(), "")).yes(t("launcher.pop.undo.go")).cancel(t("launcher.pop.cancel"))
}

/// Something of these pages runs already: only said.
fn busy(window: HWND) {
    ask::toast(window, Tone::Warn, t("launcher.checks.page.busy"));
}

/// Makes `fixes`, asking first where one changes this PC.
fn make(window: HWND, c: &Choices, fixes: &[Fix]) {
    if fixes.is_empty() {
        return;
    }
    if let Some(asked) = pcchecks::question(fixes)
        && !ask::yes(window, fix_box(&asked))
    {
        return;
    }
    if !pcchecks::apply(window, c, fixes) {
        busy(window);
    } else if fixes.iter().any(|f| f.changes()) {
        super::hub::watch_fix();
    }
}

/// Apply on the lower-end card: the choices changed and kept at once.
fn apply_low(window: HWND, c: &Choices) {
    if running() {
        ask::toast(window, Tone::Warn, t("launcher.recommend.busy"));
        return;
    }
    let (name, bytes) = card();
    let n = show_low(window, c, &name, bytes);
    super::saved(window);
    let text = match n {
        1 => t("launcher.recommend.applied_one").to_owned(),
        n => tf("launcher.recommend.applied_many", &[&n]),
    };
    ask::toast(window, Tone::Good, &text);
}

/// The recommendation for the card `name` of `bytes` put into the choices `c`
/// and shown in the window; how many settings it changed.
///
/// 2026-12-22. Shown before it is kept: `saved` reads the launch overrides
/// back from their box, so the texture detail and the stream budget, which
/// are kept there, were lost. (Apart from [`apply_low`] so that a test can
/// ask the box what `saved` would keep, without keeping anything.)
fn show_low(window: HWND, c: &Choices, name: &str, bytes: Option<u64>) -> usize {
    let advice = recommend::advice(c, name, bytes, None);
    let mut c = c.clone();
    let n = recommend::apply(&mut c, &advice);
    super::show(window, c);
    n
}

/// The mouse wheel: the kit moves the page.
pub(super) fn wheel(by: i32) -> bool {
    let _ = by;
    false
}

#[cfg(test)]
pub(super) fn sample(n: u32) {
    SAMPLE.store(n, Ordering::Relaxed);
    LOW_OPEN.store(n == 6, Ordering::Relaxed);
    PASSED_OPEN.store(n == 3, Ordering::Relaxed);
}

/// The components' samples for `maker` (tests only).
#[cfg(test)]
pub(super) fn sample_for(maker: super::super::choices::Maker) {
    let n = SAMPLE.load(Ordering::Relaxed);
    addons::samples::show(maker, match n {
        0 | 3 | 8 => 1,
        2 => 3,
        1 | 4 | 5 | 7 => 2,
        _ => 1,
    });
}

/// What the page offered to click for its sample `n` (tests only).
#[cfg(test)]
pub(super) fn offered(n: u32, ids: &[u32]) {
    let rows = ids.iter().filter(|id| (FIX..PART).contains(*id)).count();
    match n {
        1 | 5 => assert!(ids.contains(&AGAIN) && ids.contains(&FIX_ALL) && rows >= 1, "{n}: {ids:?}"),
        2 | 4 => assert!(!ids.contains(&FIX_ALL) && rows == 0 && !ids.contains(&AGAIN), "{n}: {ids:?}"),
        3 => assert!(ids.contains(&AGAIN) && !ids.contains(&FIX_ALL) && ids.contains(&UNDO), "{n}: {ids:?}"),
        6 => assert!(ids.contains(&LOW_APPLY), "{n}: {ids:?}"),
        7 => assert!(ids.iter().any(|id| (PART..PART_REMOVE).contains(id)) && ids.iter().any(|id| *id >= PART_REMOVE), "{n}: {ids:?}"),
        8 => assert!(ids.iter().any(|id| (PART..PART_REMOVE).contains(id)) && !ids.contains(&PARTS_ALL), "{n}: {ids:?}"),
        _ => assert!(ids.contains(&AGAIN) && !ids.contains(&FIX_ALL), "{n}: {ids:?}"),
    }
    assert!(ids.iter().filter(|id| (FIX..PART).contains(*id)).all(|id| ((id - FIX) as usize) < Fix::ALL.len()), "{ids:?}");
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_CHILD, WS_POPUP};

    use super::super::super::choices::Maker;
    use super::super::{EXE, EXTRA, TARGET, text};
    use super::*;

    /// A window of the test's own with the launcher's three text boxes in it,
    /// as `window::edits` makes them. Never shown, and not the launcher's:
    /// nothing is drawn, and nothing of the player's is read or kept.
    struct Boxes(HWND);

    impl Boxes {
        fn new() -> Boxes {
            let wide = super::super::super::wide;
            // SAFETY: Windows' own classes, texts that end in 0 and outlive the calls.
            unsafe {
                let instance = GetModuleHandleW(std::ptr::null());
                let none = std::ptr::null_mut();
                let window = CreateWindowExW(0, wide("STATIC").as_ptr(), wide("").as_ptr(), WS_POPUP, 0, 0, 200, 100, none, none, instance, std::ptr::null());
                assert!(!window.is_null(), "{}", std::io::Error::last_os_error());
                for id in [EXE, EXTRA, TARGET] {
                    let edit = CreateWindowExW(0, wide("EDIT").as_ptr(), wide("").as_ptr(), WS_CHILD, 0, 0, 100, 20, window, id as usize as _, instance, std::ptr::null());
                    assert!(!edit.is_null(), "{}", std::io::Error::last_os_error());
                }
                Boxes(window)
            }
        }
    }

    impl Drop for Boxes {
        fn drop(&mut self) {
            // SAFETY: the test's own window, with its boxes.
            unsafe { DestroyWindow(self.0) };
        }
    }

    /// 2026-12-22. Apply on the lower-end card: the texture detail and the
    /// stream budget, which are kept in the launch overrides, are in their box
    /// when the choices are kept. `saved` keeps what the boxes hold
    /// (`window::chosen`); until that day the advice was put into the choices
    /// alone, the box still held the old text, and both were lost while the
    /// status line said how many settings had been changed.
    ///
    /// Nothing is kept here (`saved` writes the player's own file, so it is
    /// not called): the box is asked what it would give.
    #[test]
    fn the_lower_end_cards_advice_is_in_the_box_it_is_kept_from() {
        // A 6 GB RTX card: Series S, textures a step down, the game's own stream budget.
        let (card, memory) = ("NVIDIA GeForce RTX 2060", Some(6u64 << 30));
        let before = Choices {
            maker: Maker::NvidiaRtx,
            exe: r"D:\Games\Some Game\game.exe".into(),
            target_fps: "60".into(),
            extra: "MUD_X=1; start.stream_budget=3000".into(),
            ..Choices::default()
        };

        let boxes = Boxes::new();
        super::super::show(boxes.0, before.clone());
        assert_eq!(text(boxes.0, EXTRA), before.extra, "the box as the launcher opens");

        let mut wanted = before.clone();
        let advised = recommend::apply(&mut wanted, &recommend::advice(&before, card, memory, None));
        assert!(wanted.extra.contains("CMAC_TEXTURE_DETAIL=1") && !wanted.extra.contains("stream_budget"), "the advice itself: {}", wanted.extra);

        let changed = show_low(boxes.0, &before, card, memory);
        assert_eq!(changed, advised);
        assert!(changed >= 2, "{changed}");
        // What `saved` reads back and keeps.
        let kept = text(boxes.0, EXTRA);
        assert_eq!(kept, wanted.extra);
        assert!(kept.contains("CMAC_TEXTURE_DETAIL=1"), "the texture detail is lost: {kept}");
        assert!(!kept.contains("start.stream_budget"), "the old stream budget stays: {kept}");
        assert!(kept.contains("MUD_X=1"), "what the player typed is gone: {kept}");
        // The game's place and the target rate are as they were.
        assert_eq!((text(boxes.0, EXE), text(boxes.0, TARGET)), (before.exe.clone(), before.target_fps.clone()));

        // Pressed again, nothing is left to change, and the box holds the same.
        let again = Choices { extra: kept.clone(), ..wanted };
        assert_eq!(show_low(boxes.0, &again, card, memory), 0);
        assert_eq!(text(boxes.0, EXTRA), kept);
    }
}
