//! The Marketplace page (2026-12-28, the owner: (words left out), with
//! a picture of such a page, and "when you install a mod etc from that it
//! should do it automatically like the components"): the mods of the sources
//! the player added, as cards with a picture, a name and one button; those
//! installed; those with a newer version; one opened with all that is known of
//! it; and the sources themselves.
//!
//! It shows and asks: what is read, fetched and installed is `super::super::market`'s.

use std::sync::{Arc, Mutex, MutexGuard};

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_SINGLELINE, DT_WORDBREAK};
use windows_sys::Win32::Graphics::GdiPlus::{GdipCreateBitmapFromScan0, GdipDisposeImage, GdipDrawImageRectI, GpBitmap, GpImage, Ok as GDIPLUS_OK};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use super::super::market::{self, Kept, Key, Lead, Listed, Market, Said, Step, Tell};
use super::canvas::{Face, PARGB};
use super::kit::{self, BUTTON_H, Button, CARD_ARGB, CHOICE_H, DIM, FAINT, FIELD, Hit, INK, Icon, LINE, RADIUS, ROSE, ROSE_BRIGHT, Rect, SUBTEXT, TEAL, Tone, Ui, mix, with_alpha};
use super::{EDIT_SIZE, MARKET_SEARCH, Own, State, ask, edit_hint};

// The numbers of the page's clickable places (`click` gets them back).
/// The three lists: this and the next two.
const LISTS: u32 = 1;
const ORDER: u32 = 5;
const BACK: u32 = 6;
const AGAIN: u32 = 7;
const MANAGE: u32 = 8;
const ADD: u32 = 9;
const MORE: u32 = 10;
const ALL_UPDATES: u32 = 11;
const WEB_PAGE: u32 = 12;
/// The opened mod's own buttons.
const DO: u32 = 13;
const UNDO: u32 = 14;
/// Which source's mods: all, then each.
const CHIP: u32 = 100;
/// A source taken away.
const FORGET: u32 = 200;
/// One of several files.
const FILE: u32 = 300;
/// The cards, three numbers each: opened, its button, the other button.
const CARD: u32 = 1000;
const MOST_CARDS: usize = 30_000;

/// The scroll views.
const LIST: &str = "market.list";
const ABOUT: &str = "market.about";
const GAP: i32 = 14;
/// A card less its picture.
const WORDS_H: i32 = 112;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum List {
    #[default]
    Browse,
    Installed,
    Updates,
}

impl List {
    const EACH: [List; 3] = [List::Browse, List::Installed, List::Updates];
}

/// How the page stands.
#[derive(Clone, Default)]
struct Stand {
    list: List,
    /// The sources are open.
    manage: bool,
    /// The mod opened.
    open: Option<Key>,
    /// The one source looked at; all of them without.
    source: Option<String>,
    query: String,
    by_name: bool,
    /// The cards of the last paint, by their numbers.
    shown: Vec<Key>,
}

static STAND: Mutex<Option<Stand>> = Mutex::new(None);

struct Held(MutexGuard<'static, Option<Stand>>);

impl std::ops::Deref for Held {
    type Target = Stand;
    fn deref(&self) -> &Stand {
        self.0.as_ref().expect("made where it is held")
    }
}

impl std::ops::DerefMut for Held {
    fn deref_mut(&mut self) -> &mut Stand {
        self.0.as_mut().expect("made where it is held")
    }
}

fn stand() -> Held {
    let mut held = STAND.lock().unwrap_or_else(|e| e.into_inner());
    held.get_or_insert_with(Stand::default);
    Held(held)
}

/// A mod as a card shows it.
struct Item<'a> {
    key: Key,
    title: &'a str,
    author: &'a str,
    version: &'a str,
    updated: &'a str,
    picture: Option<&'a str>,
    page: Option<&'a str>,
    source: &'a str,
    listed: Option<&'a Listed>,
    kept: Option<&'a Kept>,
    update: Option<&'a Listed>,
    step: Option<&'a Step>,
}

fn name_of<'a>(m: &'a Market, address: &str) -> &'a str {
    m.sources.iter().find(|s| s.address == address).map_or("", |s| s.name.as_str())
}

fn listed_item<'a>(m: &'a Market, source: &str, l: &'a Listed) -> Item<'a> {
    let key = (source.to_owned(), l.id.clone());
    let kept = m.kept(&key);
    Item {
        title: &l.title,
        author: &l.author,
        version: &l.version,
        updated: &l.updated,
        picture: l.picture.as_deref(),
        page: l.page.as_deref(),
        source: name_of(m, source),
        listed: Some(l),
        kept,
        update: kept.and_then(|k| m.update_of(k)),
        step: m.step(&key),
        key,
    }
}

fn kept_item<'a>(m: &'a Market, k: &'a Kept) -> Item<'a> {
    let listed = m.listed(&k.key);
    Item {
        key: k.key.clone(),
        title: &k.title,
        author: listed.map_or("", |l| l.author.as_str()),
        version: &k.version,
        updated: &k.updated,
        picture: k.picture.as_deref().or_else(|| listed?.picture.as_deref()),
        page: k.page.as_deref(),
        source: name_of(m, &k.key.0),
        listed,
        kept: Some(k),
        update: m.update_of(k),
        step: m.step(&k.key),
    }
}

fn item<'a>(m: &'a Market, key: &Key) -> Option<Item<'a>> {
    m.listed(key).map(|l| listed_item(m, &key.0, l)).or_else(|| m.kept(key).map(|k| kept_item(m, k)))
}

/// The mods the page lists now.
fn items<'a>(m: &'a Market, s: &Stand) -> Vec<Item<'a>> {
    let mut all: Vec<Item> = match s.list {
        List::Browse => m.sources.iter().filter_map(|source| Some((source, m.shelves.get(&source.address)?))).flat_map(|(source, shelf)| shelf.mods.iter().map(|l| listed_item(m, &source.address, l))).collect(),
        List::Installed => m.kept.iter().map(|k| kept_item(m, k)).collect(),
        List::Updates => m.kept.iter().filter(|k| m.update_of(k).is_some()).map(|k| kept_item(m, k)).collect(),
    };
    if s.list == List::Browse
        && let Some(source) = &s.source
    {
        all.retain(|i| i.key.0 == *source);
    }
    let query = s.query.trim().to_lowercase();
    if !query.is_empty() {
        let has = |text: &str, word: &str| text.to_lowercase().contains(word);
        all.retain(|i| query.split_whitespace().all(|word| has(i.title, word) || has(i.author, word) || i.listed.is_some_and(|l| has(&l.about, word))));
    }
    if s.by_name {
        all.sort_by_key(|i| i.title.to_lowercase());
    } else {
        // (Those without a day stay in their source's own order, behind.)
        all.sort_by(|a, b| b.updated.cmp(a.updated));
    }
    all.truncate(MOST_CARDS);
    all
}

/// Tells the window that something changed.
fn teller(window: HWND) -> Tell {
    let target = window as usize;
    Arc::new(move || {
        // SAFETY: a message to our window (gone: not delivered).
        unsafe { PostMessageW(target as HWND, super::REFRESH, 0, 0) };
    })
}

// ---------------------------------------------------------------- the painting

/// One line of text in `at`; the tests note each one that is cut.
fn line(ui: &Ui, text: &str, at: Rect, size: i32, weight: i32, rgb: u32, format: u32) {
    #[cfg(test)]
    tests::fits(text, ui.c.text_width(text, size, weight), at[2]);
    ui.c.text(text, at, size, weight, rgb, LINE | format);
}

/// Draws the page in `area`.
pub(super) fn draw(ui: &mut Ui, area: Rect, s: &State) {
    let now = Stand { shown: Vec::new(), ..stand().clone() };
    let m = market::market();
    let (shown, field) = paint(ui, area, &m, &now);
    drop(m);
    stand().shown = shown;
    let mut edits = s.edits.get();
    edits[4] = field;
    s.edits.set(edits);
}

/// The page for `m` and `s`; gives the cards in their order and where the
/// search's text box stands.
fn paint(ui: &mut Ui, area: Rect, m: &Market, s: &Stand) -> (Vec<Key>, Option<Rect>) {
    let [x, y, w, h] = ui.page_header(area, t("launcher.nav.market"), t("launcher.market.sub"));
    if let Some(i) = s.open.as_ref().and_then(|key| item(m, key)) {
        detail(ui, [x, y - 6, w, h - 12], &i);
        return (Vec::new(), None);
    }
    if s.manage {
        sources(ui, [x, y - 6, w, h - 12], m);
        return (Vec::new(), None);
    }
    // The three lists, and what is done with the sources.
    let updates = m.updates().len();
    let names = [t("launcher.market.browse").to_owned(), tf("launcher.market.installed_tab", &[&m.kept.len()]), tf("launcher.market.updates_tab", &[&updates])];
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let chosen = List::EACH.iter().position(|&l| l == s.list).unwrap_or(0);
    let lists_w = ui.segmented_w(&names).min(w);
    ui.segmented([x, y, lists_w, CHOICE_H], &names, chosen, true, |n| Hit::Page(LISTS + n as u32));
    let manage = Button::secondary(t("launcher.market.manage")).icon(Icon::Globe);
    let manage_w = ui.button_w(&manage);
    ui.button([x + w - manage_w, y - 1, manage_w, CHOICE_H + 2], &manage, MANAGE);
    let reading = m.sources.iter().any(|s| m.shelves.get(&s.address).is_some_and(|s| s.reading));
    let again = Button::secondary("").icon(Icon::Refresh).enabled(!reading && !m.sources.is_empty());
    ui.button([x + w - manage_w - 8 - 40, y - 1, 40, CHOICE_H + 2], &again, AGAIN);
    #[cfg(test)]
    tests::fits("the first row", lists_w + 12 + 48 + manage_w, w);

    // The search and the order.
    let mut top = y + CHOICE_H + 12;
    let order = Button::secondary(t(if s.by_name { "launcher.market.by_name" } else { "launcher.market.newest" })).icon(Icon::Sort);
    let order_w = ui.button_w(&order);
    ui.button([x + w - order_w, top, order_w, BUTTON_H], &order, ORDER);
    let mut end = x + w - order_w - 10;
    if s.list == List::Updates && updates > 0 {
        let all = Button::primary(t("launcher.market.update_all")).icon(Icon::Down);
        let all_w = ui.button_w(&all);
        ui.button([end - all_w, top, all_w, BUTTON_H], &all, ALL_UPDATES);
        end -= all_w + 10;
    }
    let field = search_box(ui, [x, top, end - x, BUTTON_H], &s.query);
    top += BUTTON_H + 10;

    // One source or all of them.
    if s.list == List::Browse && m.sources.len() > 1 {
        let mut at = x;
        for (n, name) in std::iter::once(t("launcher.market.all")).chain(m.sources.iter().map(|s| s.name.as_str())).enumerate() {
            let on = if n == 0 { s.source.is_none() } else { s.source.as_deref() == Some(m.sources[n - 1].address.as_str()) };
            let chip_w = (ui.c.text_width(name, 13, 600) + 28).min(220);
            // (Those that do not fit are under "Manage sources", each with its mods.)
            if at + chip_w > x + w {
                break;
            }
            chip(ui, [at, top, chip_w, 30], name, on, CHIP + n as u32);
            at += chip_w + 8;
        }
        top += 40;
    }
    if let Some(address) = &m.adding {
        top += ui.notice([x, top, w], Tone::Busy, "", &tf("launcher.market.looking", &[&host(address)])) + 10;
    }

    let view = [x, top, w, y + h - top - 12];
    let all = items(m, s);
    if all.is_empty() {
        nothing(ui, view, m, s, reading);
        return (Vec::new(), Some(field));
    }
    let shown = cards(ui, view, m, s, &all, reading);
    (shown, Some(field))
}

fn host(address: &str) -> &str {
    address.split_once("://").map_or(address, |(_, rest)| rest).split('/').next().unwrap_or(address)
}

/// A pill to choose one of several.
fn chip(ui: &mut Ui, at: Rect, name: &str, on: bool, hit: u32) {
    let over = ui.hit(at, hit);
    let r = at[3] / 2;
    ui.c.round_argb(at, r, if on { with_alpha(ROSE, 0.22) } else { mix(0x10ffffff, 0x26ffffff, over) });
    ui.c.stroke_round_argb(at, r, 1.0, if on { with_alpha(ROSE_BRIGHT, 0.8) } else { 0x24ffffff });
    ui.c.text(name, [at[0] + 12, at[1] - 1, at[2] - 24, at[3]], 13, 600, if on { INK } else { SUBTEXT }, LINE | DT_CENTER);
}

/// The search: its frame and its text; the real box stands over it at the
/// place this gives.
fn search_box(ui: &mut Ui, at: Rect, query: &str) -> Rect {
    let lit = !query.is_empty();
    ui.c.round_argb(at, 10, with_alpha(FIELD, 1.0));
    ui.c.stroke_round_argb(at, 10, 1.0, if lit { with_alpha(ROSE, 0.6) } else { 0x34ffffff });
    // (Segoe's magnifier.)
    ui.c.text_in(Face::Icons, "\u{e721}", [at[0] + 12, at[1], 18, at[3]], 14, 400, if lit { ROSE } else { DIM }, LINE);
    let inner = [at[0] + 38, at[1] + (at[3] - 20) / 2, at[2] - 52, 20];
    let (shown, ink) = if lit { (query, INK) } else { (edit_hint(MARKET_SEARCH), FAINT) };
    ui.c.text(shown, inner, EDIT_SIZE, 400, ink, DT_SINGLELINE);
    ui.hit(at, Own::Field(MARKET_SEARCH));
    inner
}

/// The list is empty: why, and what to do.
fn nothing(ui: &mut Ui, view: Rect, m: &Market, s: &Stand, reading: bool) {
    let [x, y, w, h] = view;
    let (icon, title, text) = match s.list {
        _ if !s.query.trim().is_empty() && !m.sources.is_empty() => (Icon::Layers, "launcher.market.nothing", "launcher.market.nothing.text"),
        List::Installed => (Icon::Layers, "launcher.market.none_installed", "launcher.market.none_installed.text"),
        List::Updates => (Icon::Check, "launcher.market.none_newer", "launcher.market.none_newer.text"),
        List::Browse if m.sources.is_empty() => (Icon::Globe, "launcher.market.no_sources", "launcher.market.no_sources.text"),
        List::Browse if reading => (Icon::Refresh, "launcher.market.reading", "launcher.market.reading.text"),
        List::Browse => (Icon::Warning, "launcher.market.silent", "launcher.market.silent.text"),
    };
    ui.empty(view, icon, t(title), t(text));
    if s.list == List::Browse && m.sources.is_empty() && m.adding.is_none() {
        let add = Button::primary(t("launcher.market.add")).icon(Icon::Add);
        let add_w = ui.button_w(&add);
        let at = y + h - BUTTON_H - 22;
        if at > y + h / 2 + 60 {
            ui.button([x + (w - add_w) / 2, at, add_w, BUTTON_H], &add, ADD);
        }
    }
}

/// The cards, and the way to more of them.
fn cards(ui: &mut Ui, view: Rect, m: &Market, s: &Stand, all: &[Item], reading: bool) -> Vec<Key> {
    let [x, _, w, _] = view;
    let from = ui.scroll_begin(LIST, view);
    // (The scroll bar's room at the right.)
    let room = w - 14;
    let cols = ((room + GAP) / (212 + GAP)).max(1);
    let card_w = (room - (cols - 1) * GAP) / cols;
    let card_h = card_w * 9 / 16 + WORDS_H;
    for (n, i) in all.iter().enumerate() {
        let at = [x + (n as i32 % cols) * (card_w + GAP), from + (n as i32 / cols) * (card_h + GAP), card_w, card_h];
        if ui.visible(at[1], card_h) {
            card(ui, at, i, CARD + 3 * n as u32);
        }
    }
    let mut end = (all.len() as i32 + cols - 1) / cols * (card_h + GAP) - GAP;
    let looked = |address: &String| s.source.as_ref().is_none_or(|one| one == address);
    if s.list == List::Browse && m.shelves.iter().any(|(address, shelf)| looked(address) && shelf.next.is_some()) {
        let more = Button::secondary(t("launcher.market.more")).icon(Icon::Down).enabled(!reading);
        let more_w = ui.button_w(&more);
        ui.button([x + (room - more_w) / 2, from + end + GAP, more_w, BUTTON_H], &more, MORE);
        end += GAP + BUTTON_H + 4;
    }
    ui.scroll_end(end);
    all.iter().map(|i| i.key.clone()).collect()
}

/// A mod's picture in `at`, or what stands for one.
fn picture(ui: &mut Ui, at: Rect, url: Option<&str>, round: i32) {
    ui.c.round_argb(at, round, 0x18ffffff);
    let size = [super::px(at[2]), super::px(at[3]), super::px(round)];
    let here = url.and_then(|url| market::pictures::get(url, size, &TELL.lock().unwrap_or_else(|e| e.into_inner()).clone()?));
    let Some(here) = here else {
        ui.icon(Icon::Picture, at, 26, with_alpha(FAINT, 1.0) & 0x00ff_ffff);
        return;
    };
    let mut made: *mut GpBitmap = std::ptr::null_mut();
    // SAFETY: `here` holds `h` rows of `w` 32-bit pixels, which GDI+ only
    // reads, until the picture made over them is gone again; a live canvas.
    unsafe {
        if GdipCreateBitmapFromScan0(here.w, here.h, here.w * 4, PARGB, here.pixels.as_ptr().cast(), &mut made) == GDIPLUS_OK {
            GdipDrawImageRectI(ui.c.graphics, made as *mut GpImage, super::px(at[0]), super::px(at[1]), here.w, here.h);
            GdipDisposeImage(made as *mut GpImage);
        }
    }
}

/// Whom the pictures tell once they are there: the window the page is in.
static TELL: Mutex<Option<Tell>> = Mutex::new(None);

/// `v1.2`, or the word as it is where it begins with a letter.
fn version_word(version: &str) -> String {
    if version.starts_with(|c: char| c.is_ascii_digit()) { format!("v{version}") } else { version.to_owned() }
}

/// What stands under a mod's name: its source, version and day.
fn facts(i: &Item) -> String {
    let version = match i.update {
        Some(new) if !new.version.is_empty() && !i.version.is_empty() && i.kept.is_some() => {
            format!("{} \u{2192} {}", version_word(&i.kept.map_or(String::new(), |k| k.version.clone())), version_word(&new.version))
        }
        _ => version_word(i.version),
    };
    [i.source, &version, i.updated].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("  \u{b7}  ")
}

/// One mod in the list.
fn card(ui: &mut Ui, at: Rect, i: &Item, hit: u32) {
    let [x, y, w, h] = at;
    let open = [x, y, w, h - 52];
    let over = ui.hit(open, hit);
    ui.c.round_argb(at, RADIUS, mix(CARD_ARGB, 0x20ffffff, over));
    ui.c.stroke_round_argb(at, RADIUS, 1.0, mix(0x1cffffff, with_alpha(ROSE_BRIGHT, 0.85), over));
    let pic_h = w * 9 / 16;
    picture(ui, [x + 6, y + 6, w - 12, pic_h - 6], i.picture, RADIUS - 3);
    // (Cut with dots where they are long: opened, they are there whole.)
    ui.c.text(i.title, [x + 12, y + pic_h + 7, w - 24, 22], 14, 600, INK, LINE);
    ui.c.text(&facts(i), [x + 12, y + pic_h + 30, w - 24, 20], 12, 400, DIM, LINE);
    doing(ui, [x + 10, y + h - 46, w - 20, BUTTON_H], i, hit + 1, hit + 2);
}

/// What can be done with a mod, or how far it is, in one row: its button at
/// `go`, the other (stop, take out) at `other`.
fn doing(ui: &mut Ui, at: Rect, i: &Item, go: u32, other: u32) {
    let [x, y, w, h] = at;
    let small = [x + w - h, y, h, h];
    let wide = [x, y, w - h - 8, h];
    if let Some(step) = i.step.filter(|step| step.busy()) {
        let (word, share) = match step {
            Step::Loading(done, Some(all)) if *all > 0 => (format!("{} %", done * 100 / all), Some(*done as f32 / *all as f32)),
            Step::Loading(done, _) => (format!("{:.1} MB", *done as f64 / f64::from(1 << 20)), None),
            Step::Placing => (t("launcher.market.placing").to_owned(), None),
            Step::Waiting => (t("launcher.market.waiting").to_owned(), None),
            _ => (t("launcher.market.asking").to_owned(), None),
        };
        line(ui, &word, [x + 2, y + 1, wide[2] - 2, 20], 12, 600, SUBTEXT, 0);
        ui.progress([x, y + 24, wide[2], 6], share, false);
        ui.button(small, &Button::quiet("").icon(Icon::Close), other);
        return;
    }
    let full = |ui: &mut Ui, b: Button| {
        #[cfg(test)]
        tests::fits("a card's button", ui.button_w(&b), w);
        ui.button(at, &b, go);
    };
    match (i.step, i.update, i.kept) {
        // (Opened, its files stand beside this, each with its own button.)
        (Some(Step::Choose(_)), ..) if go == DO => {
            ui.button(at, &Button::secondary(t("launcher.pop.cancel")).icon(Icon::Close), other);
        }
        (Some(Step::Choose(_)), ..) => full(ui, Button::primary(t("launcher.market.choose")).icon(Icon::Page)),
        // (An update that failed: the mod is still there, and can go.)
        (Some(_), _, Some(_)) => {
            let again = Button::secondary(t("launcher.market.again")).icon(Icon::Refresh).tone(Tone::Warn);
            #[cfg(test)]
            tests::fits("the button to try again", ui.button_w(&again), wide[2]);
            ui.button(wide, &again, go);
            ui.button(small, &Button::secondary("").icon(Icon::Delete), other);
        }
        (Some(_), ..) => full(ui, Button::secondary(t("launcher.market.again")).icon(Icon::Refresh).tone(Tone::Warn)),
        (None, Some(_), Some(_)) => {
            let update = Button::primary(t("launcher.market.update")).icon(Icon::Down);
            #[cfg(test)]
            tests::fits("the update button", ui.button_w(&update), wide[2]);
            ui.button(wide, &update, go);
            ui.button(small, &Button::secondary("").icon(Icon::Delete), other);
        }
        (None, _, Some(_)) => {
            ui.icon(Icon::Check, [x + 2, y, 18, h], 12, TEAL);
            line(ui, t("launcher.market.installed"), [x + 24, y, wide[2] - 24, h], 13, 600, TEAL, 0);
            ui.button(small, &Button::secondary("").icon(Icon::Delete), other);
        }
        _ => full(ui, Button::primary(t("launcher.market.install")).icon(Icon::Down)),
    }
}

/// One mod opened: everything there is to say of it.
fn detail(ui: &mut Ui, area: Rect, i: &Item) {
    let [x, y, w, h] = area;
    let back = Button::secondary(t("launcher.market.back")).icon(Icon::Left);
    let back_w = ui.button_w(&back);
    ui.button([x, y, back_w, 34], &back, BACK);
    if i.page.is_some() {
        ui.button_right(x + w, y, &Button::secondary(t("launcher.market.web")).icon(Icon::Open), WEB_PAGE);
    }
    let card = [x, y + 46, w, h - 46];
    ui.card(card);
    let side_w = (w * 2 / 5).clamp(280, 460);
    let pic_h = side_w * 9 / 16;
    picture(ui, [x + 18, card[1] + 18, side_w, pic_h], i.picture, RADIUS);
    let mut ty = card[1] + 18 + pic_h + 16;
    doing(ui, [x + 18, ty, side_w, BUTTON_H], i, DO, UNDO);
    ty += BUTTON_H + 16;
    let kept = i.kept.map(|k| k.version.as_str()).filter(|v| !v.is_empty());
    let version = i.update.map_or(i.version, |new| new.version.as_str());
    let rows = [
        ("launcher.market.fact.source", i.source.to_owned()),
        ("launcher.market.fact.author", i.author.to_owned()),
        ("launcher.market.fact.version", version_word(version)),
        ("launcher.market.fact.yours", kept.filter(|v| *v != version).map(version_word).unwrap_or_default()),
        ("launcher.market.fact.updated", i.updated.to_owned()),
    ];
    for (name, value) in rows.iter().filter(|(_, value)| !value.is_empty()) {
        if ty + 24 > card[1] + card[3] - 8 {
            break;
        }
        line(ui, t(name), [x + 18, ty, 130, 22], 13, 400, DIM, 0);
        ui.c.text(value, [x + 150, ty, side_w - 132, 22], 13, 600, SUBTEXT, LINE);
        ty += 24;
    }

    // Its words, which go on under the edge where there are many.
    let left = x + 18 + side_w + 26;
    let view = [left, card[1] + 14, x + w - 14 - left, card[3] - 28];
    let from = ui.scroll_begin(ABOUT, view);
    let room = view[2] - 16;
    let mut ty = from + 4;
    let title_h = ui.c.text_height(i.title, room, 24, 700);
    ui.c.text(i.title, [left, ty, room, title_h], 24, 700, INK, DT_WORDBREAK);
    ty += title_h + 12;
    match i.step {
        Some(Step::Failed(why)) => ty += ui.notice([left, ty, room], Tone::Bad, t("launcher.market.failed_title"), why) + 12,
        Some(Step::Waiting) => ty += ui.notice([left, ty, room], Tone::Busy, t("launcher.market.waiting"), t("launcher.market.waiting.text")) + 12,
        Some(Step::Choose(leads)) => {
            ty += ui.notice([left, ty, room], Tone::Accent, "", t("launcher.market.files")) + 10;
            for (n, lead) in leads.iter().enumerate() {
                let at = [left, ty, room, 44];
                ui.card(at);
                let take = Button::primary(t("launcher.market.install")).icon(Icon::Down);
                let take_w = ui.button_w(&take);
                ui.c.text(file_word(lead), [left + 14, ty, room - take_w - 36, 44], 13, 600, INK, LINE);
                ui.button([left + room - take_w - 5, ty + 4, take_w, BUTTON_H], &take, FILE + n as u32);
                ty += 52;
            }
        }
        _ => {}
    }
    let needs = i.listed.map(|l| l.needs.join(", ")).filter(|n| !n.is_empty());
    if let Some(needs) = needs {
        ty += ui.notice([left, ty, room], Tone::Warn, "", &tf("launcher.market.needs", &[&needs])) + 12;
    }
    let about = i.listed.map(|l| l.about.as_str()).filter(|a| !a.is_empty()).unwrap_or_else(|| t("launcher.market.no_words"));
    let about_h = ui.c.text_height(about, room, 14, 400);
    ui.c.text(about, [left, ty, room, about_h], 14, 400, SUBTEXT, DT_WORDBREAK);
    ty += about_h + 14;
    ui.scroll_end(ty - from);
}

fn file_word(lead: &Lead) -> &str {
    lead.url.split('?').next().unwrap_or("").rsplit('/').next().unwrap_or("")
}

/// The sources: what each has, taken away, and one more.
fn sources(ui: &mut Ui, area: Rect, m: &Market) {
    let [x, y, w, h] = area;
    let back = Button::secondary(t("launcher.market.back")).icon(Icon::Left);
    let back_w = ui.button_w(&back);
    ui.button([x, y, back_w, 34], &back, BACK);
    ui.button_right(x + w, y, &Button::primary(t("launcher.market.add")).icon(Icon::Add).enabled(m.adding.is_none()), ADD);
    let mut top = y + 46;
    let text = m.adding.as_ref().map_or_else(|| t("launcher.market.sources").to_owned(), |address| tf("launcher.market.looking", &[&host(address)]));
    top += ui.notice([x, top, w], if m.adding.is_some() { Tone::Busy } else { Tone::Idle }, "", &text) + 12;
    let view = [x, top, w, y + h - top];
    if m.sources.is_empty() {
        return ui.empty(view, Icon::Globe, t("launcher.market.no_sources"), t("launcher.market.no_sources.text"));
    }
    let from = ui.scroll_begin(LIST, view);
    let room = w - 14;
    for (n, source) in m.sources.iter().enumerate() {
        let at = [x, from + n as i32 * 70, room, 60];
        if !ui.visible(at[1], 60) {
            continue;
        }
        ui.card(at);
        let forget = Button::secondary(t("launcher.market.remove")).icon(Icon::Delete);
        let forget_w = ui.button_w(&forget);
        ui.button([x + room - forget_w - 12, at[1] + 12, forget_w, BUTTON_H], &forget, FORGET + n as u32);
        let (word, ink) = match m.shelves.get(&source.address) {
            Some(shelf) if shelf.reading => (t("launcher.market.reading").to_owned(), DIM),
            Some(shelf) if shelf.trouble.is_some() => (shelf.trouble.clone().unwrap_or_default(), Tone::Warn.rgb()),
            Some(shelf) => (tf("launcher.market.mods", &[&shelf.mods.len()]), TEAL),
            None => (String::new(), DIM),
        };
        let half = (room - forget_w - 60) / 2;
        ui.icon(Icon::Globe, [x + 12, at[1], 24, 60], 15, ROSE);
        ui.c.text(&source.name, [x + 46, at[1] + 9, half, 22], 14, 600, INK, LINE);
        ui.c.text(&source.address, [x + 46, at[1] + 31, half, 20], 12, 400, DIM, LINE);
        ui.c.text(&word, [x + 58 + half, at[1], half - 14, 60], 13, 600, ink, LINE);
    }
    ui.scroll_end(m.sources.len() as i32 * 70 - 10);
}

// ---------------------------------------------------------------- what is done

/// The page is opened: its list, not the mod looked at last time.
pub(super) fn opened(window: HWND) {
    let tell = teller(window);
    *TELL.lock().unwrap_or_else(|e| e.into_inner()) = Some(tell.clone());
    let mut s = stand();
    (s.open, s.manage) = (None, false);
    drop(s);
    market::opened(&tell);
}

/// Something changed on another thread: what the player is told of it.
pub(super) fn landed(window: HWND) {
    let said = market::market().take_said();
    let changed = said.iter().any(|s| matches!(s, Said::Good(_)));
    for one in said {
        match one {
            Said::Good(text) => ask::toast(window, Tone::Good, &text),
            Said::Bad(text) => ask::toast(window, Tone::Bad, &text),
            Said::Open(url) => super::open_link(window, &url),
        }
    }
    if changed {
        super::library::refresh(&super::chosen(window));
    }
}

/// What is typed into the search.
pub(super) fn typed(text: &str) {
    let mut s = stand();
    if s.query != text {
        s.query = text.to_owned();
        kit::scroll_to(LIST, 0);
    }
}

/// Leaves an opened mod, or the sources; false where neither is open.
pub(super) fn back() -> bool {
    let mut s = stand();
    let was = s.open.is_some() || s.manage;
    (s.open, s.manage) = (None, false);
    if was {
        kit::scroll_to(LIST, 0);
    }
    was
}

/// The box a source is added in: what may be named, and the one warning.
pub(super) fn add_box() -> ask::Popup {
    ask::Popup::question(t("launcher.market.add")).icon(Icon::Globe).text(t("launcher.market.add.text")).ok(t("launcher.market.add.go")).cancel(t("launcher.pop.cancel"))
}

/// A mod's button: installed, updated, tried again, or opened where a file is to
/// be chosen.
fn go(key: &Key, tell: &Tell) {
    if matches!(market::market().step(key), Some(Step::Choose(_))) {
        stand().open = Some(key.clone());
        return kit::scroll_to(ABOUT, 0);
    }
    market::install(key, None, tell);
}

/// A mod's other button: an install called off, or the mod taken out.
fn stop_or_take(window: HWND, key: &Key) {
    let (busy, title) = {
        let m = market::market();
        let step = m.step(key);
        (step.is_some_and(|step| step.busy() || matches!(step, Step::Choose(_))), m.kept(key).map(|k| k.title.clone()).unwrap_or_default())
    };
    // (What came of an install before goes with it: a failure, the files to
    // choose from.)
    market::call_off(key);
    if busy || title.is_empty() {
        return;
    }
    match market::take(key) {
        Ok(()) => ask::toast(window, Tone::Good, &tf("launcher.mods.zip.removed", &[&title])),
        Err(e) => ask::toast(window, Tone::Bad, &e.to_string()),
    }
    super::library::refresh(&super::chosen(window));
}

/// A click on one of the page's own places.
pub(super) fn click(window: HWND, id: u32) {
    let tell = teller(window);
    let open = stand().open.clone();
    match id {
        LISTS..ORDER => {
            stand().list = List::EACH[((id - LISTS) as usize).min(2)];
            kit::scroll_to(LIST, 0);
        }
        ORDER => {
            let mut s = stand();
            s.by_name = !s.by_name;
            kit::scroll_to(LIST, 0);
        }
        BACK => {
            back();
        }
        AGAIN => market::refresh(&tell),
        MANAGE => {
            stand().manage = true;
            kit::scroll_to(LIST, 0);
        }
        ADD => {
            if let Some(address) = ask::ask_text(window, add_box(), "", &market::address_fault).and_then(|typed| market::address_of(&typed)) {
                market::add(address, &tell);
            }
        }
        MORE => {
            let one = stand().source.clone();
            let all: Vec<String> = market::market().sources.iter().map(|s| s.address.clone()).filter(|a| one.as_ref().is_none_or(|one| one == a)).collect();
            for source in all {
                market::more(&source, &tell);
            }
        }
        ALL_UPDATES => {
            let all = market::market().updates();
            for key in all {
                market::install(&key, None, &tell);
            }
        }
        WEB_PAGE => {
            let page = open.and_then(|key| {
                let m = market::market();
                item(&m, &key).and_then(|i| i.page.map(str::to_owned))
            });
            if let Some(url) = page {
                super::open_link(window, &url);
            }
        }
        DO => {
            if let Some(key) = open {
                go(&key, &tell);
            }
        }
        UNDO => {
            if let Some(key) = open {
                stop_or_take(window, &key);
            }
        }
        CHIP..FORGET => {
            let source = (id - CHIP).checked_sub(1).and_then(|n| market::market().sources.get(n as usize).map(|s| s.address.clone()));
            stand().source = source;
            kit::scroll_to(LIST, 0);
        }
        FORGET..FILE => {
            let source = market::market().sources.get((id - FORGET) as usize).map(|s| s.address.clone());
            if let Some(source) = source {
                market::forget(&source);
                let mut s = stand();
                if s.source.as_ref() == Some(&source) {
                    s.source = None;
                }
            }
        }
        FILE..CARD => {
            let Some(key) = open else { return };
            let lead = match market::market().step(&key) {
                Some(Step::Choose(leads)) => leads.get((id - FILE) as usize).cloned(),
                _ => None,
            };
            if let Some(lead) = lead {
                market::install(&key, Some(lead), &tell);
            }
        }
        _ => {
            let (n, what) = ((id - CARD) / 3, (id - CARD) % 3);
            let Some(key) = stand().shown.get(n as usize).cloned() else { return };
            match what {
                0 => {
                    stand().open = Some(key);
                    kit::scroll_to(ABOUT, 0);
                }
                1 => go(&key, &tell),
                _ => stop_or_take(window, &key),
            }
        }
    }
}

/// For the window's pictures (tests only): nothing added yet (0), the list
/// (1), one opened that waits for a choice (2), the installed (3), the updates
/// (4), the sources (5).
#[cfg(test)]
pub(super) fn sample(n: u32) {
    market::sample(n == 0);
    let one = "https://mods.example.com/list.json".to_owned();
    *stand() = Stand {
        list: List::EACH[match n {
            3 => 1,
            4 => 2,
            _ => 0,
        }],
        manage: n == 5,
        open: (n == 2).then(|| (one, "mod-4".to_owned())),
        ..Stand::default()
    };
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::super::{PAGE, SIDE_W, WIDTH};
    use super::*;

    thread_local! {
        /// What did not fit its place in this thread's paints.
        static CUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn fits(text: &str, needs: i32, room: i32) {
        if needs > room {
            CUT.with_borrow_mut(|cut| cut.push(format!("{text:?} needs {needs} of {room}")));
        }
    }

    /// The samples are one for the whole test process.
    static ONE: Mutex<()> = Mutex::new(());

    fn check(tag: &str) {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        for n in 0..=5 {
            sample(n);
            let s = stand().clone();
            CUT.with_borrow_mut(Vec::clear);
            let mut shown = Vec::new();
            let (tables, _) = super::super::page_achievements::tests::drawn(PAGE, |ui| {
                shown = paint(ui, PAGE, &market::market(), &s).0;
            });
            let cut = CUT.with_borrow(Vec::clone);
            assert!(cut.is_empty(), "{tag} {n}: {cut:?}");
            let regions = tables.regions();
            for (k, r) in regions.iter().enumerate() {
                assert_eq!(kit::meet(r.at, PAGE), Some(r.at), "{tag} {n}: {r:?} lies outside the page");
                for other in &regions[k + 1..] {
                    assert_eq!(kit::meet(r.at, other.at), None, "{tag} {n}: {r:?} and {other:?}");
                }
            }
            let has = |id: u32| regions.iter().any(|r| r.hit == Hit::Page(id));
            match n {
                0 => assert!(has(ADD) && has(MANAGE) && shown.is_empty(), "{tag}"),
                // (The first one comes in: it can be stopped, not installed. The
                // second one has an update and can be taken out.)
                1 => {
                    assert!(has(CARD) && !has(CARD + 1) && has(CARD + 2) && has(CARD + 4) && has(CARD + 5), "{tag}");
                    assert!(has(CHIP) && has(CHIP + 2) && shown.len() == 8, "{tag}: {}", shown.len());
                }
                2 => assert!(has(FILE) && has(FILE + 1) && has(BACK) && has(WEB_PAGE) && has(UNDO) && !has(DO), "{tag}"),
                3 => assert_eq!(shown.len(), 2, "{tag}"),
                4 => assert!(shown.len() == 1 && has(ALL_UPDATES) && has(CARD + 1), "{tag}"),
                _ => assert!(has(FORGET) && has(FORGET + 1) && has(ADD), "{tag}"),
            }
        }
        sample(0);
        assert!(WIDTH > SIDE_W);
    }

    #[test]
    fn every_state_is_painted_whole() {
        check("en");
    }

    /// The same in every language. Run it alone (the display language is one
    /// for the whole test process):
    /// `cargo test -p mudskipper market_in_every_language -- --ignored`.
    #[test]
    #[ignore = "changes the display language of the whole test process: run it alone"]
    fn market_in_every_language() {
        use mudskipper_core::i18n;
        let tags: Vec<&str> = i18n::languages().map(|(tag, _)| tag).collect();
        for tag in tags {
            i18n::set_language(tag);
            check(tag);
        }
        i18n::set_language("en");
    }

    #[test]
    fn the_list_is_searched_and_put_in_order() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        sample(1);
        let m = market::market();
        let titles = |s: &Stand| items(&m, s).iter().map(|i| i.title.to_owned()).collect::<Vec<_>>();
        assert_eq!(titles(&Stand::default())[0], "Car Pack (157 Vehicles)");
        assert_eq!(titles(&Stand { by_name: true, ..Stand::default() })[0], "Beach Camp Tents");
        assert_eq!(titles(&Stand { query: "camp BEACH".into(), ..Stand::default() }), ["Beach Camp Tents"]);
        assert!(titles(&Stand { source: Some("https://github.com/some-one/night-drive".into()), ..Stand::default() }).is_empty());
        drop(m);
        sample(0);
    }
}
