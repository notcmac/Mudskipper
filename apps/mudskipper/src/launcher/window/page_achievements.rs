//! The Achievements page (2026-12-22): all the game's achievements
//! as tiles to move through, filter and order, and one of them opened with
//! everything there is to say of it. The NVIDIA engine's F1 menu has the same
//! list (`cmac-hle\src\settings\sheet\awards.rs`), from the same store, table,
//! orders and badges (`mudskipper_menu::{achievements, badge}`).
//!
//! It only shows: the store is read by `super::achievements` and written by the engine
//! alone. Its table's names and descriptions are credited on the page.
//!
//! The mouse opens a tile; the arrow keys and a pad go over the tiles, also
//! those scrolled out of sight ([`key`]); Esc or B leaves an opened one, then
//! the page.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use mudskipper_core::i18n::{format as tf, text as t};
use mudskipper_menu::achievements::{self as shared, CROWN, Filter, How, Order, Row, Store, TABLE, Totals};
use mudskipper_menu::badge::{self, Kind, Metal};
use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_RIGHT, DT_WORDBREAK};
use windows_sys::Win32::Graphics::GdiPlus::{GdipCreateBitmapFromScan0, GdipDisposeImage, GdipDrawImageRectI, GpBitmap, GpImage, Ok as GDIPLUS_OK};

use super::canvas::PARGB;
use super::kit::{self, Button, CARD_ARGB, CHOICE_H, DIM, FAINT, Hit, INK, INK_DARK, Icon, LINE, NIGHT, ORANGE, RADIUS, ROSE, ROSE_BRIGHT, Rect, SUBTEXT, TEAL, Ui, mix, with_alpha};

// The numbers of the page's clickable places (`click` gets them back).
/// The four filters: this and the next three.
const FILTER: u32 = 1;
const ORDER: u32 = 5;
const BACK: u32 = 6;
const PREV: u32 = 7;
const NEXT: u32 = 8;
const REVEAL: u32 = 9;
/// The tiles: this and on, by their place in the list.
const TILE: u32 = 100;

/// The list's scroll view.
const LIST: &str = "achievements.list";
/// The least a tile is wide where there are more than two beside each other.
const TILE_W: i32 = 480;
const TILE_H: i32 = 76;
const TILE_GAP: i32 = 10;
const SUMMARY_H: i32 = 68;
/// From the page's content down to the list: the summary, then the filters.
const LIST_TOP: i32 = SUMMARY_H + 14 + CHOICE_H + 12;
/// An opened one fades in and its bar fills in this many milliseconds.
const OPEN_MS: u32 = 380;

fn open_key() -> u64 {
    kit::key("achievements.open", 0)
}

/// How the page stands.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Stand {
    filter: Filter,
    order: Order,
    /// The one opened.
    open: Option<u32>,
    /// The one gone to last.
    picked: Option<u32>,
    /// Secret ones whose words the player asked to see.
    revealed: BTreeSet<u32>,
    /// The list's height in sight and its tiles beside each other at the last
    /// paint, for the keys.
    seen_h: i32,
    cols: usize,
}

static STAND: Mutex<Stand> =
    Mutex::new(Stand { filter: Filter::All, order: Order::Game, open: None, picked: None, revealed: BTreeSet::new(), seen_h: 400, cols: 2 });

/// How many tiles stand beside each other in a list `w` wide.
fn columns(w: i32) -> usize {
    ((w - 14 + TILE_GAP) / (TILE_W + TILE_GAP)).max(2) as usize
}

fn stand() -> MutexGuard<'static, Stand> {
    STAND.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the page shows.
struct View {
    store: Arc<Store>,
    stand: Stand,
    /// The line under the title: whose record this is, or why it is empty.
    sub: &'static str,
}

impl View {
    fn now() -> View {
        let store = super::achievements::store();
        let sub = match super::achievements::shown() {
            super::achievements::Shown::Nothing => t("launcher.achievements.nothing"),
            _ => t("launcher.achievements.recorded"),
        };
        View { store, stand: stand().clone(), sub }
    }

    fn rows(&self) -> Vec<Row> {
        shared::list(&self.store, self.stand.filter, self.stand.order)
    }
}

/// An achievement's name and description, or what stands for them.
fn words_of(row: &Row, open: bool) -> (String, String) {
    if row.covered() && !open {
        return (t("achievements.secret").to_owned(), t("achievements.secret.about").to_owned());
    }
    let named = |part: &str| mudskipper_core::i18n::lookup(&format!("achievement.{}.{part}", row.id));
    match (named("name"), named("about")) {
        (Some(name), Some(about)) if row.entry.is_some() => (name.to_owned(), about.to_owned()),
        _ => (tf("achievements.unknown", &[&row.id]), t("achievements.unknown.about").to_owned()),
    }
}

/// A progress bar in `at`, `share` of it filled; nothing at 0. (Not `Ui::progress`, whose light
/// goes on moving: a page full of them would be painted without end.)
fn bar(ui: &Ui, at: Rect, share: f32, done: bool) {
    let r = at[3] / 2;
    ui.c.round_argb(at, r, 0x20ffffff);
    if share > 0.0 {
        let filled = [at[0], at[1], ((at[2] as f32 * share.min(1.0)).round() as i32).max(at[3]), at[3]];
        if done {
            ui.c.round_argb(filled, r, with_alpha(TEAL, 1.0));
        } else {
            ui.c.gradient_h_argb(filled, r, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
        }
    }
}

fn progress_of(row: &Row) -> String {
    match row.steps() {
        Some((done, steps)) => tf("achievements.steps", &[&done, &steps]),
        None => format!("{}%", row.seen.percent),
    }
}

fn filter_word(f: Filter) -> &'static str {
    t(match f {
        Filter::All => "achievements.filter.all",
        Filter::Unlocked => "achievements.filter.unlocked",
        Filter::Started => "achievements.filter.started",
        Filter::Locked => "achievements.filter.locked",
    })
}

fn order_word(o: Order) -> &'static str {
    t(match o {
        Order::Game => "achievements.order.game",
        Order::Recent => "achievements.order.recent",
        Order::Nearest => "achievements.order.nearest",
        Order::Score => "achievements.order.score",
    })
}

fn tier_word(row: &Row) -> &'static str {
    t(match Metal::from(row.tier()) {
        Metal::Bronze => "achievements.tier.bronze",
        Metal::Silver => "achievements.tier.silver",
        Metal::Gold => "achievements.tier.gold",
        Metal::Crown => "achievements.tier.crown",
    })
}

fn rgb(c: [u8; 3]) -> u32 {
    u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2])
}

fn light(row: &Row) -> u32 {
    rgb(Metal::from(row.tier()).colours().0)
}

/// A badge in the square `at`, painted once for its size in pixels and kept.
/// (Not by `Canvas::image`: that keeps six scaled copies in all.)
pub(super) fn badge(ui: &Ui, kind: Kind, at: Rect) {
    /// The picture and the pixels GDI+ draws it from.
    type Made = HashMap<(Kind, i32), (usize, Vec<u32>)>;
    static MADE: Mutex<Option<Made>> = Mutex::new(None);
    let size = super::px(at[2]);
    if size < 4 {
        return;
    }
    // (Held while drawing: a GDI+ picture is drawn by one thread at a time,
    // and the tests paint on several.)
    let mut held = MADE.lock().unwrap_or_else(|e| e.into_inner());
    let made = held.get_or_insert_with(HashMap::new);
    if made.len() > 300 {
        for (_, (picture, pixels)) in made.drain() {
            // SAFETY: a picture of ours that nothing draws any more; its pixels go after it.
            unsafe { GdipDisposeImage(picture as *mut GpImage) };
            drop(pixels);
        }
    }
    let (picture, _) = made.entry((kind, size)).or_insert_with(|| {
        let mut pixels: Vec<u32> = badge::paint(kind, size as u32)
            .into_iter()
            .map(|[r, g, b, a]| {
                let times = |c: u8| u32::from(c) * u32::from(a) / 255;
                u32::from(a) << 24 | times(r) << 16 | times(g) << 8 | times(b)
            })
            .collect();
        let mut picture: *mut GpBitmap = std::ptr::null_mut();
        // SAFETY: `pixels` is `size` rows of `size` 32-bit pixels, and is kept beside the picture
        // for as long as that is (moving the vector does not move what it holds).
        let made = unsafe { GdipCreateBitmapFromScan0(size, size, size * 4, PARGB, pixels.as_mut_ptr().cast(), &mut picture) };
        (if made == GDIPLUS_OK { picture as usize } else { 0 }, pixels)
    });
    if *picture != 0 {
        // SAFETY: a live picture of ours onto a live canvas.
        unsafe { GdipDrawImageRectI(ui.c.graphics, *picture as *mut GpImage, super::px(at[0]), super::px(at[1]), size, size) };
    }
}

/// Draws the page in `area`.
pub(super) fn draw(ui: &mut Ui, area: Rect) {
    let v = View::now();
    let seen_h = paint(ui, area, &v);
    let mut s = stand();
    (s.seen_h, s.cols) = (seen_h, columns(area[2] - 2 * kit::PAGE_PAD));
}

/// One line of text in `at`; the tests note each one that is cut.
fn line(ui: &Ui, text: &str, at: Rect, size: i32, weight: i32, rgb: u32, format: u32) {
    #[cfg(test)]
    tests::fits(text, ui.c.text_width(text, size, weight), at[2]);
    ui.c.text(text, at, size, weight, rgb, LINE | format);
}

/// The page for `v`; gives the list's height in sight.
fn paint(ui: &mut Ui, area: Rect, v: &View) -> i32 {
    let rows = v.rows();
    let inner = ui.page_header(area, t("achievements.title"), v.sub);
    let [x, y, w, h] = inner;
    let opened = v.stand.open.and_then(|id| rows.iter().position(|r| r.id == id));
    if let Some(at) = opened {
        detail(ui, [x, y - 6, w, h - 12], v, &rows, at);
        return v.stand.seen_h;
    }
    summary(ui, [x, y, w, SUMMARY_H], &shared::totals(&v.store));
    // The filters, each with how many it lets through, and the order.
    let top = y + SUMMARY_H + 14;
    let names: Vec<String> = Filter::EACH.iter().map(|&f| format!("{}  {}", filter_word(f), shared::list(&v.store, f, Order::Game).len())).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let chosen = Filter::EACH.iter().position(|&f| f == v.stand.filter).unwrap_or(0);
    let filters_w = ui.segmented_w(&names).min(w);
    ui.segmented([x, top, filters_w, CHOICE_H], &names, chosen, true, |n| Hit::Page(FILTER + n as u32));
    let order = tf("achievements.order", &[&order_word(v.stand.order)]);
    let button = Button::secondary(&order).icon(Icon::Sort);
    let order_w = ui.button_w(&button);
    #[cfg(test)]
    tests::fits(&order, filters_w + 12 + order_w, w);
    ui.button([x + w - order_w, top - 1, order_w, CHOICE_H + 2], &button, ORDER);

    let view = [x, y + LIST_TOP, w, h - LIST_TOP - 12];
    if rows.is_empty() {
        ui.empty(view, Icon::Star, filter_word(v.stand.filter), t("achievements.none"));
        return view[3];
    }
    let from = ui.scroll_begin(LIST, view);
    let cols = columns(w);
    let tile_w = (w - 14 - TILE_GAP * (cols as i32 - 1)) / cols as i32;
    for (n, row) in rows.iter().enumerate() {
        let at = [x + (n % cols) as i32 * (tile_w + TILE_GAP), from + (n / cols) as i32 * (TILE_H + TILE_GAP), tile_w, TILE_H];
        if ui.visible(at[1], TILE_H) {
            tile(ui, at, row, v.stand.revealed.contains(&row.id), TILE + n as u32);
        }
    }
    let lines = rows.len().div_ceil(cols) as i32;
    ui.scroll_end(lines * (TILE_H + TILE_GAP) - TILE_GAP);
    view[3]
}

/// The whole at a glance: the crown on its way, how many, the score.
fn summary(ui: &mut Ui, at: Rect, sums: &Totals) {
    let [x, y, w, h] = at;
    ui.card(at);
    badge(ui, crown_of(sums), [x + 14, y + (h - 48) / 2, 48, 48]);
    let left = x + 76;
    let title = tf("achievements.unlocked_of", &[&sums.complete, &sums.total]);
    let started = tf("achievements.started", &[&sums.started]);
    let words_w = ui.c.text_width(&title, 16, 600).max(ui.c.text_width(&started, 13, 400)).min(w / 3);
    line(ui, &title, [left, y + 12, words_w + 4, 24], 16, 600, INK, 0);
    line(ui, &started, [left, y + 36, words_w + 4, 20], 13, 400, SUBTEXT, 0);
    let score = format!("{} / {} G", sums.score, sums.score_total);
    let score_w = ui.c.text_width(&score, 20, 700);
    line(ui, &score, [x + w - 20 - score_w - 4, y, score_w + 4, h], 20, 700, ROSE_BRIGHT, DT_RIGHT);
    let percent = format!("{}%", sums.percent());
    let percent_w = ui.c.text_width("100%", 14, 700);
    let right = x + w - 20 - score_w - 28;
    line(ui, &percent, [right - percent_w - 2, y, percent_w + 2, h], 14, 700, SUBTEXT, DT_RIGHT);
    let from = left + words_w + 28;
    if right - percent_w - 16 - from > 40 {
        bar(ui, [from, y + h / 2 - 4, right - percent_w - 16 - from, 8], sums.complete as f32 / sums.total.max(1) as f32, sums.complete == sums.total);
    }
}

/// The crown's badge as far as `sums` have come.
pub(super) fn crown_of(sums: &Totals) -> Kind {
    match sums.percent() {
        100 => Kind::Done(Metal::Crown),
        0 if sums.complete == 0 => Kind::Locked,
        n => Kind::Going(Metal::Crown, n as u8),
    }
}

/// How one stands, in a word and a colour.
fn standing(row: &Row) -> (&'static str, u32, Icon) {
    match row.seen.how {
        How::Unlocked(_) => (t("achievements.state.unlocked"), TEAL, Icon::Check),
        How::Before => (t("achievements.state.before"), SUBTEXT, Icon::Check),
        How::Open if row.seen.percent > 0 => (t("achievements.state.started"), ORANGE, Icon::Clock),
        How::Open => (t("achievements.state.locked"), DIM, Icon::Star),
    }
}

/// One achievement in the list.
fn tile(ui: &mut Ui, at: Rect, row: &Row, revealed: bool, hit: u32) {
    let [x, y, w, h] = at;
    let over = ui.hit(at, hit);
    let (complete, light) = (row.complete(), light(row));
    ui.c.round_argb(at, RADIUS, mix(CARD_ARGB, 0x24ffffff, over));
    ui.c.stroke_round_argb(at, RADIUS, 1.0, mix(if complete { with_alpha(light, 0.34) } else { 0x1cffffff }, with_alpha(ROSE_BRIGHT, 0.85), over));
    badge(ui, Kind::of(row, revealed), [x + 12, y + (h - 52) / 2, 52, 52]);
    let (name, about) = words_of(row, revealed);
    let left = x + 78;
    // The right column: the score over how it stands.
    let mut end = x + w - 16;
    if row.score() > 0 {
        let score = format!("{} G", row.score());
        let score_w = ui.c.text_width(&score, 14, 700);
        line(ui, &score, [end - score_w - 2, y + 14, score_w + 2, 22], 14, 700, if complete { light } else { DIM }, DT_RIGHT);
        end -= score_w + 14;
    }
    line(ui, &name, [left, y + 14, end - left, 22], 14, 600, if complete || row.seen.percent > 0 { INK } else { SUBTEXT }, 0);
    let mut end = x + w - 16;
    let word = match row.seen.how {
        How::Unlocked(at) => shared::local(at).map(|l| (l.date(), TEAL)),
        How::Before => Some((t("achievements.state.before.short").to_owned(), SUBTEXT)),
        How::Open if row.seen.percent > 0 => Some((progress_of(row), ORANGE)),
        How::Open => None,
    };
    if let Some((word, ink)) = word {
        let word_w = ui.c.text_width(&word, 12, 600);
        line(ui, &word, [end - word_w - 2, y + 39, word_w + 2, 20], 12, 600, ink, DT_RIGHT);
        end -= word_w + 8;
        if complete {
            ui.icon(Icon::Check, [end - 14, y + 39, 14, 20], 10, ink);
            end -= 22;
        } else {
            bar(ui, [end - 74, y + 46, 70, 6], f32::from(row.seen.percent) / 100.0, false);
            end -= 86;
        }
    }
    // (Cut with dots where it is long: opened, it is there whole.)
    ui.c.text(&about, [left, y + 38, end - 10 - left, 22], 12, 400, DIM, LINE);
}

/// One opened: everything there is to say of it.
fn detail(ui: &mut Ui, area: Rect, v: &View, rows: &[Row], at: usize) {
    let [x, y, w, h] = area;
    let row = &rows[at];
    let opened = ui.anim(open_key(), 1.0, OPEN_MS);
    let revealed = v.stand.revealed.contains(&row.id);
    let (name, about) = words_of(row, revealed);
    let (complete, light) = (row.complete(), light(row));

    // Back, where in the list this is, and the secret's cover.
    let back = Button::secondary(t("launcher.achievements.back")).icon(Icon::Left);
    let back_w = ui.button_w(&back);
    ui.button([x, y, back_w, 34], &back, BACK);
    let place = format!("{}  \u{b7}  {} / {}", filter_word(v.stand.filter), at + 1, rows.len());
    line(ui, &place, [x + back_w + 16, y, 280, 34], 13, 400, DIM, 0);
    if row.covered() {
        let word = t(if revealed { "achievements.cover" } else { "achievements.reveal" });
        ui.button_right(x + w, y, &Button::secondary(word).icon(Icon::Star), REVEAL);
    }

    // The card, in the metal's light where it is complete.
    let foot_h = if rows.len() > 1 { 58 + 12 } else { 0 };
    let card = [x, y + 46, w, h - 46 - foot_h];
    ui.card(card);
    if complete {
        ui.c.gradient_h_argb(card, RADIUS, with_alpha(light, 0.13), with_alpha(light, 0.0));
        ui.c.stroke_round_argb(card, RADIUS, 1.0, with_alpha(light, 0.42));
    }
    let side_w = (w * 3 / 10).clamp(230, 320);
    let size = 176.min(card[3] - 190).max(96);
    let (cx, badge_y) = (x + side_w / 2 + 8, card[1] + 34);
    if complete {
        ui.c.radial_glow(cx, badge_y + size / 2, size, size, with_alpha(light, 0.30 * opened));
    }
    badge(ui, Kind::of(row, revealed), [cx - size / 2, badge_y, size, size]);
    let mut ty = badge_y + size + 14;
    line(ui, tier_word(row), [x + 16, ty, side_w - 16, 22], 14, 600, light, DT_CENTER);
    ty += 22;
    if row.score() > 0 {
        line(ui, &format!("{} G", row.score()), [x + 16, ty, side_w - 16, 36], 26, 700, if complete { INK } else { SUBTEXT }, DT_CENTER);
    }
    // Whose words the names are, at the card's foot.
    let note = t("achievements.names");
    let note_h = ui.c.text_height(note, side_w - 40, 11, 400);
    ui.c.text(note, [x + 28, card[1] + card[3] - 16 - note_h, side_w - 40, note_h], 11, 400, FAINT, DT_WORDBREAK | DT_CENTER);

    let left = x + side_w + 28;
    let room = x + w - 32 - left;
    let mut ty = card[1] + 30;
    let name_h = ui.c.text_height(&name, room, 26, 700);
    ui.c.text(&name, [left, ty, room, name_h], 26, 700, INK, DT_WORDBREAK);
    ty += name_h + 8;
    ui.c.gradient_h_argb([left, ty, 44, 3], 1, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
    ty += 15;
    let about_h = ui.c.text_height(&about, room, 15, 400);
    ui.c.text(&about, [left, ty, room, about_h], 15, 400, SUBTEXT, DT_WORDBREAK);
    ty += about_h + 22;
    // Its progress, large.
    let ink = if complete { TEAL } else { ORANGE };
    // (Where the steps are not known the percentage at the right says it all.)
    let steps = if row.steps().is_some() { progress_of(row) } else { t("achievements.progress").to_owned() };
    line(ui, &steps, [left, ty, room - 80, 22], 15, 600, INK, 0);
    line(ui, &format!("{}%", (f32::from(row.seen.percent) * opened).round()), [left + room - 80, ty, 80, 22], 15, 700, ink, DT_RIGHT);
    bar(ui, [left, ty + 28, room, 10], f32::from(row.seen.percent) / 100.0 * opened, complete);
    ty += 54;
    if row.id == CROWN {
        ty = every(ui, left, ty, room, &v.store) + 14;
    }
    // How it came to be so.
    let (word, tone, icon) = standing(row);
    let about = match row.seen.how {
        How::Unlocked(at) => shared::local(at).map(|l| tf("achievements.state.unlocked.about", &[&l.date(), &l.time()])).unwrap_or_default(),
        How::Before => t("achievements.state.before.about").to_owned(),
        How::Open if row.seen.percent > 0 => t("achievements.state.started.about").to_owned(),
        How::Open => t("achievements.state.locked.about").to_owned(),
    };
    let about_h = ui.c.text_height(&about, room - 70, 13, 400);
    let state = [left, ty, room, 14 + 22 + about_h + 14];
    #[cfg(test)]
    tests::fits("how it stands", state[1] + state[3], card[1] + card[3] - 10);
    ui.c.round_argb(state, RADIUS, with_alpha(tone, 0.09));
    ui.c.stroke_round_argb(state, RADIUS, 1.0, with_alpha(tone, 0.38));
    ui.c.circle_f((left + 30) as f32, (ty + 25) as f32, 13.0, with_alpha(tone, 0.18));
    ui.icon(icon, [left + 17, ty + 12, 26, 26], 12, tone);
    line(ui, word, [left + 56, ty + 13, room - 70, 22], 14, 600, tone, 0);
    ui.c.text(&about, [left + 56, ty + 36, room - 70, about_h], 13, 400, SUBTEXT, DT_WORDBREAK);

    // The ones beside it in the list.
    if rows.len() > 1 {
        let half = (w - 12) / 2;
        let foot = y + h - 58;
        for (hit, at, other) in [
            (PREV, [x, foot, half, 58], &rows[(at + rows.len() - 1) % rows.len()]),
            (NEXT, [x + w - half, foot, half, 58], &rows[(at + 1) % rows.len()]),
        ] {
            beside(ui, at, other, v.stand.revealed.contains(&other.id), hit);
        }
    }
    // Text has no alpha of its own: a sheet of the ground's colour, thinner and thinner, is the
    // fade (the list below never shows through it).
    ui.sheet([card[0] - 1, card[1] - 1, card[2] + 2, card[3] + 2], NIGHT, (1.0 - opened * 1.6).clamp(0.0, 1.0));
}

/// The way to a neighbour of the opened one.
fn beside(ui: &mut Ui, at: Rect, row: &Row, revealed: bool, hit: u32) {
    let [x, y, w, h] = at;
    let over = ui.hit(at, hit);
    ui.c.round_argb(at, RADIUS, mix(CARD_ARGB, 0x24ffffff, over));
    ui.c.stroke_round_argb(at, RADIUS, 1.0, mix(0x1cffffff, with_alpha(ROSE_BRIGHT, 0.85), over));
    let ink = mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, over) & 0x00ff_ffff;
    let name = words_of(row, revealed).0;
    let forward = hit == NEXT;
    let (arrow, badge_x, text, format) = if forward {
        ([x + w - 34, y, 20, h], x + w - 34 - 46, [x + 14, y, w - 14 - 34 - 58, h], DT_RIGHT)
    } else {
        ([x + 14, y, 20, h], x + 44, [x + 92, y, w - 92 - 14, h], 0)
    };
    ui.icon(if forward { Icon::Right } else { Icon::Left }, arrow, 12, if over > 0.5 { ROSE_BRIGHT } else { ROSE });
    badge(ui, Kind::of(row, revealed), [badge_x, y + (h - 38) / 2, 38, 38]);
    line(ui, &name, text, 13, 600, ink, format);
}

/// All the game's achievements as small coins, the complete ones lit; gives where they end.
fn every(ui: &mut Ui, x: i32, y: i32, room: i32, store: &Store) -> i32 {
    let step = room as f32 / 18.0;
    for (i, e) in TABLE.iter().enumerate() {
        let (cx, cy) = (x as f32 + ((i % 18) as f32 + 0.5) * step, (y + 11 + (i / 18) as i32 * 26) as f32);
        let (light, deep) = Metal::from(e.tier).colours();
        if store.of(e.id).percent == 100 {
            ui.c.circle_f(cx, cy, 9.0, with_alpha(rgb(light), 1.0));
            ui.icon(Icon::Check, [cx as i32 - 9, cy as i32 - 9, 18, 18], 9, INK_DARK);
        } else {
            ui.c.circle_f(cx, cy, 9.0, 0x40000000);
            ui.c.ring_f(cx, cy, 8.5, 1.5, with_alpha(rgb(deep), 0.55));
        }
    }
    y + 3 * 26
}

// ---------------------------------------------------------------- what is done

/// The page is opened: its list, not the one looked at last time.
pub(super) fn opened() {
    let mut s = stand();
    s.open = None;
}

impl Stand {
    fn rows(&self, store: &Store) -> Vec<Row> {
        shared::list(store, self.filter, self.order)
    }

    /// The one at place `at` of the list is opened.
    fn open_at(&mut self, at: usize, store: &Store) -> bool {
        let Some(row) = self.rows(store).get(at).copied() else { return false };
        (self.open, self.picked) = (Some(row.id), Some(row.id));
        true
    }

    /// The neighbour of the opened one, `by` places on, round at the ends.
    fn step(&mut self, by: i32, store: &Store) -> bool {
        let rows = self.rows(store);
        let Some(at) = self.open.and_then(|id| rows.iter().position(|r| r.id == id)) else { return false };
        self.open_at((at as i32 + by).rem_euclid(rows.len() as i32) as usize, store)
    }

    /// Leaves an opened one: its place in the list.
    fn leave(&mut self, store: &Store) -> Option<usize> {
        let id = self.open.take()?;
        self.rows(store).iter().position(|r| r.id == id)
    }

    /// A secret's words shown, or covered again.
    fn reveal(&mut self) {
        if let Some(id) = self.open
            && !self.revealed.remove(&id)
        {
            self.revealed.insert(id);
        }
    }

    /// Whether the opened one is a secret with the button that shows its words.
    fn has_reveal(&self, store: &Store) -> bool {
        self.open.is_some_and(|id| shared::row(store, id).covered())
    }
}

/// An opened one comes in: its fade from the start, and the keys' focus nowhere.
fn came() {
    super::kit_tables().restart(open_key(), 0.0, super::now_ms());
    super::controls::clear();
}

/// Leaves an opened one for the list, where it is gone on from; false where none is open.
pub(super) fn back() -> bool {
    let mut s = stand();
    if s.open.is_none() {
        return false;
    }
    let (at, seen) = (s.leave(&super::achievements::store()), (s.seen_h, s.cols));
    drop(s);
    if let Some(at) = at {
        go_to(at, seen, super::controls::focused().is_some());
    }
    true
}

/// The list, `seen_h` of it in sight and `cols` beside each other, scrolled so that the one at
/// `at` shows; the keys' focus on it where `focus`.
fn go_to(at: usize, (seen_h, cols): (i32, usize), focus: bool) {
    let y = (at / cols) as i32 * (TILE_H + TILE_GAP);
    kit::scroll_to(LIST, (y - (seen_h - TILE_H) / 2).max(0));
    if focus {
        super::controls::focus(Hit::Page(TILE + at as u32));
    }
}

/// A click on one of the page's own places.
pub(super) fn click(id: u32) {
    let store = super::achievements::store();
    match id {
        FILTER..ORDER => {
            stand().filter = Filter::EACH[(id - FILTER) as usize];
            kit::scroll_to(LIST, 0);
        }
        ORDER => {
            let mut s = stand();
            s.order = s.order.next();
            kit::scroll_to(LIST, 0);
        }
        BACK => {
            back();
        }
        PREV | NEXT => {
            if stand().step(if id == NEXT { 1 } else { -1 }, &store) {
                came();
            }
        }
        REVEAL => stand().reveal(),
        _ if id >= TILE => {
            if stand().open_at((id - TILE) as usize, &store) {
                came();
            }
        }
        _ => {}
    }
}

/// An arrow key (or the pad's): over the tiles, those out of sight too, and from an opened one
/// to its neighbour. Enter or the space (the pad's A) with the focus nowhere, as an opened one leaves
/// it: a secret's words shown, or covered again. False: the window's own way of the keys goes on.
pub(super) fn key(key: usize) -> bool {
    const ARROWS: std::ops::RangeInclusive<usize> = 0x25..=0x28;
    let store = super::achievements::store();
    if matches!(key, 13 | 32) {
        let mut s = stand();
        let shows = super::controls::focused().is_none() && s.has_reveal(&store);
        if shows {
            s.reveal();
        }
        return shows;
    }
    if !ARROWS.contains(&key) {
        return false;
    }
    let (rows, opened, picked, seen) = {
        let s = stand();
        let rows = shared::list(&store, s.filter, s.order);
        let picked = s.picked.and_then(|id| rows.iter().position(|r| r.id == id));
        (rows.len(), s.open.is_some(), picked, (s.seen_h, s.cols))
    };
    if opened {
        let by = match key {
            0x25 => -1,
            0x27 => 1,
            _ => return false,
        };
        if stand().step(by, &store) {
            came();
        }
        return true;
    }
    let at = match super::controls::focused() {
        Some(Hit::Page(id)) if id >= TILE => (id - TILE) as usize,
        // The keys used for the first time here: the one looked at last, or the first.
        None if rows > 0 => {
            go_to(picked.unwrap_or(0), seen, true);
            return true;
        }
        _ => return false,
    };
    let Some(to) = moved(at, key, rows, seen.1) else { return false };
    go_to(to, seen, true);
    true
}

/// The tile an arrow leads to from the one at `at` of `n`, `cols` beside each other; `None` out
/// of the list.
fn moved(at: usize, key: usize, n: usize, cols: usize) -> Option<usize> {
    match key {
        0x25 => (!at.is_multiple_of(cols)).then(|| at - 1),
        0x26 => at.checked_sub(cols),
        0x27 => (at % cols + 1 < cols && at + 1 < n).then_some(at + 1),
        // (Down from the last whole line to a shorter one: its last.)
        _ if at + cols < n => Some(at + cols),
        _ if at / cols < (n.max(1) - 1) / cols => Some(n - 1),
        // At the end it stays: the bars below are Tab's and the mouse's.
        _ => Some(at),
    }
}

/// For the window's pictures (tests only): the list as it opens (0), one filtered and ordered
/// (1), one opened: unlocked while playing (2), done before (3), under way (4), a secret (5), the
/// crown (6).
#[cfg(test)]
pub(super) fn sample(n: u32) {
    let mut s = stand();
    (s.filter, s.order, s.open) = match n {
        1 => (Filter::Started, Order::Nearest, None),
        2 => (Filter::Unlocked, Order::Recent, Some(43)),
        3 => (Filter::All, Order::Game, Some(1)),
        4 => (Filter::Started, Order::Game, Some(41)),
        5 => (Filter::Locked, Order::Game, Some(5)),
        6 => (Filter::All, Order::Game, Some(CROWN)),
        _ => (Filter::All, Order::Game, None),
    };
}

#[cfg(test)]
pub(super) mod tests;
