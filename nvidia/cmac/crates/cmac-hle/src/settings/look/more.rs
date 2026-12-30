//! What the animated F1 menu does beyond moving through its rows (2026-12-22): the search over
//! every page, the way back from a change, every group of a page opened at once, and what waits
//! for a restart said with its two answers.
//!
//! The search (`/`, live as it is typed, Esc leaves it) and the banner with "Restart now" and
//! "Later" are another port's, as is taking a change back, which that menu offers for its automatic
//! fixes. No code was copied. Mudskipper's own: every change of the menu can be taken back, one
//! after the other, for as long as it is open; a row found can be changed where it is found; Enter
//! goes to it on its own page.
//!
//! Only with the menu's animations: the plain painter has no place to show any of it.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::super::sheet::{self, Find, Sign, Tool, Waiting};
use super::*;

/// The actions a key can be while something is searched for: the others are letters then.
const FIND_KEYS: u32 = UP | DOWN | LEFT | RIGHT | CONFIRM | BACK | menu::TOGGLE;
/// No more rows are shown than this: who sees that many types another letter.
const MOST: usize = 60;
/// How many changes can be taken back.
const KEPT: usize = 100;

/// The word on the keys at the start (`hint`): not asked for yet, waiting for the start to be
/// over, shown, and no more in this run.
const UNREAD: u8 = 0;
const WAITS: u8 = 1;
const SHOWS: u8 = 2;
const DONE: u8 = 3;
static HINT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(UNREAD);
static HINT_SINCE: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
/// How long the start is over before the word comes, and how long it stays.
const HINT_AFTER: Duration = Duration::from_secs(3);
const HINT_FOR: Duration = Duration::from_secs(7);
/// The menu's file's word for a player who has opened the menu.
const KNOWN: &str = "menu_known";

/// Says once in a run, when the start is over, which keys open the menu and show the
/// performance panel, until the player has opened the menu for the first time ever. (That
/// menu's own line comes at every start; `BOOT_HINT` of its `shell.rs`.) At each poll while the
/// menu is closed: one atomic once it is done with.
pub(in super::super) fn hint(s: &State, now: Instant) {
    use std::sync::atomic::Ordering::Relaxed;
    use cmac_gpu::overlay::alerts;
    let stands = HINT.load(Relaxed);
    if stands == DONE {
        return;
    }
    let mut since = HINT_SINCE.lock().unwrap_or_else(|e| e.into_inner());
    let long = |since: &Option<Instant>, over: Duration| since.is_some_and(|at| now.saturating_duration_since(at) >= over);
    match stands {
        UNREAD => HINT.store(if menu::value(s, KNOWN).is_some() { DONE } else { WAITS }, Relaxed),
        WAITS if !alerts::start_is_over() => *since = None,
        WAITS if since.is_none() => *since = Some(now),
        WAITS if long(&since, HINT_AFTER) => {
            use crate::modules::gameinput::mouse::hotkeys::{Hotkey, named};
            let menu = named(Hotkey::Menu).unwrap_or_default();
            let text = match named(Hotkey::Panel) {
                Some(panel) => cmac_core::i18n::format("look.hint.boot", &[&menu, &panel]),
                None => cmac_core::i18n::format("look.hint.boot_menu", &[&menu]),
            };
            let shown = alerts::hint(Some(&text));
            HINT.store(if shown { SHOWS } else { DONE }, Relaxed);
            *since = Some(now);
        }
        SHOWS if long(&since, HINT_FOR) => {
            alerts::hint(None);
            HINT.store(DONE, Relaxed);
        }
        _ => {}
    }
}

/// The menu opens: the player knows the key.
fn known(s: &mut State) {
    use std::sync::atomic::Ordering::Relaxed;
    if HINT.swap(DONE, Relaxed) == SHOWS {
        cmac_gpu::overlay::alerts::hint(None);
    }
    if menu::value(s, KNOWN).is_none() {
        menu::set_value(s, KNOWN, Some("1"));
    }
}

#[derive(Default)]
pub(super) struct More {
    find: Option<Search>,
    /// For each page whose groups were all opened at once: those closed again since.
    wide: [Option<Vec<&'static str>>; PAGES.len()],
    /// Every choice as it stood at the last showing, and before each change since the opening.
    seen: Option<Stand>,
    back: Vec<Stand>,
    /// "Later" was answered to this many changes that wait: said again when there are others.
    later: usize,
}

#[derive(Default)]
struct Search {
    text: String,
    /// Which of the rows found is picked.
    at: usize,
    scroll: f32,
}

/// Every choice of the menu: each option's, with a cap typed over it, and the menu's own file.
#[derive(Clone, PartialEq)]
struct Stand {
    opts: Vec<(Option<usize>, Option<u32>)>,
    own: BTreeMap<String, String>,
}

/// A row found: its page (its place in [`PAGES`]), its part there, and itself.
#[derive(Clone, Copy, PartialEq)]
struct Found {
    def: usize,
    part: usize,
    item: Item,
}

/// The menu opened: nothing is searched for, nothing was changed yet, and the groups stand as
/// they were left.
pub(super) fn opened(s: &mut State) {
    known(s);
    s.menu.look.more = More::default();
    open_again(s);
    s.menu.look.more.seen = Some(stand(s));
    sheet::can_undo(false);
}

// ---------------------------------------------------------------- the groups left open

/// The menu's file's word for the groups left open (2026-12-30): each as `page/group`, by their
/// message keys, a comma between.
const OPEN: &str = "menu_open";

fn open_name(page: &Shown, group: &str) -> String {
    format!("{}/{group}", PAGES[page.def].name)
}

/// Keeps which groups are open, for the next opening and the next start.
pub(super) fn keep_open(s: &mut State) {
    let mut open = Vec::new();
    for page in &pages(s) {
        open.extend(groups(page).into_iter().filter(|g| is_open(s, page.def, g)).map(|g| open_name(page, g)));
    }
    let open = open.join(",");
    if menu::value(s, OPEN).unwrap_or_default() != open {
        menu::set_value(s, OPEN, (!open.is_empty()).then_some(open.as_str()));
    }
}

fn open_again(s: &mut State) {
    let Some(kept) = menu::value(s, OPEN) else { return };
    for page in &pages(s) {
        let (open, shut): (Vec<_>, Vec<_>) = groups(page).into_iter().partition(|g| kept.split(',').any(|k| k == open_name(page, g)));
        match open[..] {
            [] => {}
            [one] => s.menu.look.open[page.def] = Some(one),
            // (Several are open only where all were opened at once.)
            _ => s.menu.look.more.wide[page.def] = Some(shut),
        }
    }
}

// ---------------------------------------------------------------- every group at once

/// Whether the group `name` of page `def` is open.
pub(super) fn is_open(s: &State, def: usize, name: &str) -> bool {
    match s.menu.look.more.wide.get(def) {
        Some(Some(shut)) => !shut.contains(&name),
        _ => s.menu.look.open.get(def).is_some_and(|o| *o == Some(name)),
    }
}

/// The group `name` of page `def` opened or closed: with every group open that one alone, else
/// one is open at a time.
pub(super) fn set_open(s: &mut State, def: usize, name: &'static str, open: bool) {
    let look = &mut s.menu.look;
    match look.more.wide.get_mut(def) {
        Some(Some(shut)) => {
            shut.retain(|n| *n != name);
            if !open {
                shut.push(name);
            }
        }
        _ => look.open[def] = open.then_some(name),
    }
}

/// The groups of the page shown.
fn groups(page: &Shown) -> Vec<&'static str> {
    page.parts.iter().filter(|p| collapsible(page, p)).map(|p| p.name).collect()
}

/// Opens every group of the page shown, or closes them all where all are open. The cursor stays
/// on its row, or on that row's group once it is closed.
fn open_all(s: &mut State) {
    let pages = pages(s);
    let Some(page) = pages.get(page_at(s, &pages)) else { return };
    let all = groups(page);
    if all.is_empty() {
        return;
    }
    let list = entries(s, page);
    let at = s.menu.look.row.get(page.def).copied().unwrap_or(0).min(list.len().saturating_sub(1));
    let on = list.get(at).copied();
    let group = list[..list.len().min(at + 1)].iter().rev().find_map(|e| if let Entry::Group(g) = e { Some(*g) } else { None });
    let close = all.iter().all(|g| is_open(s, page.def, g));
    s.menu.look.more.wide[page.def] = (!close).then(Vec::new);
    s.menu.look.open[page.def] = None;
    // (Listed anew: the Performance group has its figures only while it is open.)
    let pages = self::pages(s);
    let Some(page) = pages.get(page_at(s, &pages)) else { return };
    let now = entries(s, page);
    let place = |e: Option<Entry>| e.and_then(|e| now.iter().position(|x| *x == e));
    s.menu.look.row.resize(PAGES.len(), 0);
    s.menu.look.row[page.def] = place(on).or(place(group.map(Entry::Group))).unwrap_or(0);
    keep_open(s);
}

// ---------------------------------------------------------------- the way back

fn stand(s: &State) -> Stand {
    Stand { opts: s.opts.iter().map(|o| (o.wanted, o.typed.map(|v| v as u32))).collect(), own: menu::own(s) }
}

/// A row's name.
fn label_of(s: &State, item: Item) -> String {
    match item {
        Item::Opt(o) => menu::setting_label(s.opts[o].def).to_owned(),
        Item::Start(i) => menu::start_label(super::super::extra::STARTS[i].key).to_owned(),
        Item::Text => t("look.text.label").to_owned(),
        Item::See => t("look.see.label").to_owned(),
        Item::Console => t("look.console.label").to_owned(),

        Item::TypedCap => t("look.frame_cap_typed.label").to_owned(),
        _ => String::new(),
    }
}

/// The rows that stand differently in `a` and `b`.
fn between(s: &State, a: &Stand, b: &Stand) -> Vec<Item> {
    let mut out = Vec::new();
    for (o, (x, y)) in a.opts.iter().zip(&b.opts).enumerate() {
        if x.0 != y.0 {
            out.push(Item::Opt(o));
        } else if x.1 != y.1 {
            out.push(Item::TypedCap);
        }
    }
    let keys: std::collections::BTreeSet<&String> = a.own.keys().chain(b.own.keys()).collect();
    for key in keys {
        if a.own.get(key) == b.own.get(key) {
            continue;
        }
        let item = match key.as_str() {
            "text" => Some(Item::Text),
            "see" => Some(Item::See),
            "console" => Some(Item::Console),

            key => super::super::extra::start(key).map(Item::Start),
        };
        // (Keys that are no row, the typed cap's among them, are the change of another.)
        if let Some(item) = item.filter(|i| !label_of(s, *i).is_empty()) {
            out.push(item);
        }
    }
    out
}

/// At each showing: what changed since the last one can be taken back from now on.
pub(super) fn note(s: &mut State) {
    let now = stand(s);
    let Some(was) = s.menu.look.more.seen.take() else {
        s.menu.look.more.seen = Some(now);
        return;
    };
    if was != now {
        let rows = between(s, &was, &now).len();
        let more = &mut s.menu.look.more;
        if rows > 0 {
            more.back.push(was);
            if more.back.len() > KEPT {
                more.back.remove(0);
            }
        }
        if rows > 1 {
            sheet::tell(Sign::Applied, cmac_core::i18n::format("look.sheet.several", &[&rows]));
        }
    }
    sheet::can_undo(!s.menu.look.more.back.is_empty());
    s.menu.look.more.seen = Some(now);
}

/// Takes the last change back, and goes to its row.
pub(super) fn undo(s: &mut State) {
    let Some(was) = s.menu.look.more.back.pop() else {
        sheet::tell(Sign::Refused, t("look.sheet.nothing_to_undo").to_owned());
        return;
    };
    let rows = between(s, &was, &stand(s));
    // (A graphics preset changes the levels it covers as it is set: gone over again, each is
    // as it was at the end.)
    for _ in 0..3 {
        for item in between(s, &was, &stand(s)) {
            put_back(s, &was, item);
        }
    }
    let now = stand(s);
    s.menu.look.more.seen = Some(now);
    sheet::can_undo(!s.menu.look.more.back.is_empty());
    let what = match rows[..] {
        [one] => {
            go_to(s, one);
            cmac_core::i18n::format("look.sheet.undone", &[&label_of(s, one)])
        }
        _ => cmac_core::i18n::format("look.sheet.undone_several", &[&rows.len()]),
    };
    sheet::tell(Sign::Undone, what);
}

fn put_back(s: &mut State, was: &Stand, item: Item) {
    let own = |key: &str| was.own.get(key).cloned();
    match item {
        Item::Opt(o) => menu::change(s, o, was.opts[o].0),
        Item::TypedCap => {
            let cap = s.opts.iter().position(|o| o.def.key == "frame_rate").and_then(|o| was.opts[o].1);
            menu::set_typed_cap(s, cap);
        }
        Item::Start(i) => {
            let row = &super::super::extra::STARTS[i];
            let at = match own(row.key) {
                Some(v) => row.values.iter().position(|x| x.0 == v),
                None => Some(super::super::extra::default_of(row)),
            };
            match at {
                Some(at) => super::super::extra::set(s, i, at),
                // (A value set by hand, none of the row's.)
                None => menu::set_value(s, row.key, own(row.key).as_deref()),
            }
        }
        Item::Text => menu::set_value(s, "text", own("text").as_deref()),
        Item::See => menu::set_value(s, "see", own("see").as_deref()),
        Item::Console => menu::set_value(s, "console", own("console").as_deref()),

        _ => {}
    }
}

// ---------------------------------------------------------------- the search

/// Whether the search is open: letters go to it.
pub(super) fn finding(s: &State) -> bool {
    s.menu.look.more.find.is_some()
}

/// What a row is found by besides its name: its key's words, its section and its group.
fn also(s: &State, page: &Shown, part: &Part, section: &Section, item: Item) -> String {
    let key = match item {
        Item::Opt(o) => s.opts[o].def.key,
        Item::Start(i) => super::super::extra::STARTS[i].key,
        _ => "",
    };
    format!("{} {} {} {}", key.replace('_', " "), t(section.title), t(part.name), t(PAGES[page.def].name)).to_lowercase()
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase().split_whitespace().map(str::to_owned).collect()
}

/// The rows whose name holds each word typed come first, page by page; then those found by
/// their key, section or group. Nothing typed finds nothing.
fn found(s: &State, pages: &[Shown], text: &str) -> Vec<Found> {
    let words = words(text);
    if words.is_empty() {
        return Vec::new();
    }
    let (mut named, mut others) = (Vec::new(), Vec::new());
    for page in pages {
        for (i, part) in page.parts.iter().enumerate() {
            for section in &part.sections {
                for &item in &section.items {
                    let hit = Found { def: page.def, part: i, item };
                    if matches!(item, Item::Stat(..)) || named.contains(&hit) {
                        continue;
                    }
                    let SideLine::Row { label, .. } = line_of(s, part, item, &mut false) else { continue };
                    // (Its whole name where the row leaves the brackets out.)
                    let label = Some(label_of(s, item)).filter(|name| !name.is_empty()).unwrap_or(label).to_lowercase();
                    if words.iter().all(|w| label.contains(w)) {
                        named.push(hit);
                    } else {
                        let more = also(s, page, part, section, item);
                        if words.iter().all(|w| label.contains(w) || more.contains(w)) {
                            others.push(hit);
                        }
                    }
                }
            }
        }
    }
    named.extend(others);
    named.truncate(MOST);
    named
}

/// The rows found now and which is picked.
fn hits(s: &State) -> (Vec<Found>, usize) {
    let Some(find) = &s.menu.look.more.find else { return (Vec::new(), 0) };
    let all = found(s, &pages(s), &find.text);
    let at = find.at.min(all.len().saturating_sub(1));
    (all, at)
}

/// Opens the page of `hit` with its group and picks it there.
fn show_hit(s: &mut State, hit: Found) {
    let pages = pages(s);
    let Some(page) = pages.iter().find(|p| p.def == hit.def) else { return };
    let Some(part) = page.parts.get(hit.part) else { return };
    if collapsible(page, part) && !is_open(s, page.def, part.name) {
        set_open(s, page.def, part.name, true);
    }
    if let Some(at) = entries(s, page).iter().position(|e| *e == Entry::Item(hit.item)) {
        s.menu.look.row.resize(PAGES.len(), 0);
        s.menu.look.row[page.def] = at;
        s.menu.look.page = page.def;
        s.menu.look.in_pages = false;
        s.menu.look.choosing = None;
    }
}

/// Goes to the row of `item`, wherever it is; stays where it is if no page has it.
fn go_to(s: &mut State, item: Item) {
    if finding(s) {
        return;
    }
    let hit = pages(s).iter().find_map(|page| {
        let part = page.parts.iter().position(|p| p.sections.iter().any(|x| x.items.contains(&item)))?;
        Some(Found { def: page.def, part, item })
    });
    if let Some(hit) = hit {
        show_hit(s, hit);
    }
}

/// Does `what` on the row of `hit` as on its own page, and comes back to the search.
fn on_its_page(s: &mut State, hit: Found, what: impl FnOnce(&mut State)) {
    let (page, row, open, in_pages) = (s.menu.look.page, s.menu.look.row.clone(), s.menu.look.open, s.menu.look.in_pages);
    let wide = s.menu.look.more.wide.clone();
    let find = s.menu.look.more.find.take();
    show_hit(s, hit);
    what(s);
    // (What it asks or opens it does on the row's own page.)
    if s.menu.look.choosing.is_none() && s.menu.look.typing.is_none() && s.menu.look.ask_restart.is_none() && s.menu.review.is_none() {
        let look = &mut s.menu.look;
        (look.page, look.row, look.open, look.in_pages) = (page, row, open, in_pages);
        look.more.wide = wide;
        look.more.find = find;
    }
}

/// The search's share of a press.
pub(super) fn act(s: &mut State, act: u32) {
    let (all, at) = hits(s);
    if act & BACK != 0 {
        s.menu.look.more.find = None;
        return;
    }
    let Some(&hit) = all.get(at) else { return };
    let n = all.len();
    let mut to = |at: usize| {
        if let Some(find) = &mut s.menu.look.more.find {
            find.at = at;
        }
    };
    if act & UP != 0 {
        to((at + n - 1) % n);
    } else if act & DOWN != 0 {
        to((at + 1) % n);
    } else if act & CONFIRM != 0 {
        s.menu.look.more.find = None;
        show_hit(s, hit);
    } else if act & (LEFT | RIGHT | RESET) != 0 {
        on_its_page(s, hit, |s| act_on(s, act));
    }
}

/// A click while the search is open: `hit` is what it is on.
pub(super) fn click(s: &mut State, hit: Hit) {
    let (all, at) = hits(s);
    // The rows found are the lines that are no heading.
    let row = |s: &State, line: usize| {
        let (view, _) = found_lines(s, &pages(s), &all);
        view.get(..=line).map(|l| l.iter().filter(|l| matches!(l, SideLine::Row { .. })).count()).and_then(|n| n.checked_sub(1))
    };
    match hit {
        Hit::Tab(i) => {
            let page = pages(s).get(i).map(|p| p.def);
            s.menu.look.more.find = None;
            if let Some(def) = page {
                s.menu.look.page = def;
                s.menu.look.in_pages = false;
            }
        }
        Hit::Row(line) => {
            let Some(i) = row(s, line) else { return };
            if i == at {
                act(s, CONFIRM);
            } else if let Some(find) = &mut s.menu.look.more.find {
                find.at = i;
            }
        }
        Hit::Arrow { line, right } => {
            let Some(i) = row(s, line) else { return };
            if let Some(find) = &mut s.menu.look.more.find {
                find.at = i;
            }
            sheet::tap(if right { RIGHT } else { LEFT }, std::time::Instant::now());
            act(s, if right { RIGHT } else { LEFT });
        }
        Hit::Button(b) if b >= OPTION_BUTTON => {
            let Some(&found) = all.get(at) else { return };
            sheet::tap(CONFIRM, std::time::Instant::now());
            on_its_page(s, found, |s| {
                if values_of(s, &found.item).is_some_and(|(n, _)| b - OPTION_BUTTON < n) {
                    set_to(s, found.item, b - OPTION_BUTTON);
                }
            });
        }
        // The foot's own two, in their order.
        Hit::Button(0) => act(s, CONFIRM),
        Hit::Button(_) => act(s, BACK),
        Hit::Track { .. } | Hit::Nothing => {}
    }
}

/// The rows found as lines, under a heading for each page and group, with their marks.
fn found_lines(s: &State, pages: &[Shown], all: &[Found]) -> (Vec<SideLine>, Vec<sheet::Mark>) {
    let (mut lines, mut marks) = (Vec::new(), Vec::new());
    let mut under = None;
    for hit in all {
        let Some(page) = pages.iter().find(|p| p.def == hit.def) else { continue };
        let part = &page.parts[hit.part];
        if under != Some((hit.def, hit.part)) {
            under = Some((hit.def, hit.part));
            let (page_name, part_name) = (t(PAGES[page.def].name), t(part.name));
            let title = if page_name == part_name { page_name.to_owned() } else { format!("{page_name}  \u{203a}  {part_name}") };
            lines.push(SideLine::Heading(title));
            marks.push(sheet::Mark::None);
        }
        lines.push(line_of(s, part, hit.item, &mut false));
        marks.push(mark_of(s, hit.item));
    }
    (lines, marks)
}

/// The view with the search's rows in place of the page's.
pub(super) fn searched(s: &mut State, v: &mut SideView, marks: &mut Vec<sheet::Mark>) {
    if !finding(s) {
        return;
    }
    let all_pages = pages(s);
    let (all, at) = hits(s);
    (v.lines, *marks) = found_lines(s, &all_pages, &all);
    v.picked = v.lines.iter().enumerate().filter(|(_, l)| matches!(l, SideLine::Row { .. })).nth(at).map_or(0, |x| x.0);
    v.in_pages = false;
    v.choosing = None;
    v.heading = t("look.sheet.find").to_owned();
    (v.help_title, v.help_text, v.options, v.notes) = match all.get(at) {
        Some(hit) => {
            // The page's marker stands where the row picked is.
            v.page = all_pages.iter().position(|p| p.def == hit.def).unwrap_or(v.page);
            let part = all_pages.iter().find(|p| p.def == hit.def).and_then(|p| p.parts.get(hit.part));
            help_of(s, part, hit.item)
        }
        None => (t("look.sheet.find").to_owned(), t("look.sheet.find_about").to_owned(), Vec::new(), Vec::new()),
    };
    v.words.buttons = vec![(t("look.sheet.find_go").to_uppercase(), 'A'), (t("look.foot.back").to_uppercase(), 'B')];
    if let Some(find) = &mut s.menu.look.more.find {
        find.at = at;
        find.scroll = sheet::scroll(&v.lines, v.picked, find.scroll);
        v.scroll = find.scroll;
    }
}

/// The character a key gives on the keyboard as it is laid out, in small letters.
fn letter(vk: u8) -> Option<char> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_CHAR, MapVirtualKeyW};
    match vk {
        0x60..=0x69 => return Some(char::from(b'0' + (vk - 0x60))),
        0x20 => return Some(' '),
        // Only keys that write: letters, digits, and the ones beside them.
        0x30..=0x39 | 0x41..=0x5A | 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2 => {}
        _ => return None,
    }
    // SAFETY: a plain query of the keyboard's layout.
    let c = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_CHAR) };
    // (The top bit says that it is an accent waiting for its letter.)
    char::from_u32(c & 0xFFFF).filter(|c| c.is_alphanumeric() || matches!(c, '-' | '.' | '+' | '/')).and_then(|c| c.to_lowercase().next())
}

// ---------------------------------------------------------------- the menu's keys

/// The keys that are no action of the menu's: `/` searches, U takes the last change back, M
/// opens every group; and while something is searched for, what is typed. `fresh` are the keys
/// gone down since the last poll, `raw` all that are down; `act` loses what was letters. True if
/// the menu has to be shown again.
pub(in crate::settings) fn keys(s: &mut State, fresh: &[u8], raw: &[u8], act: &mut u32) -> bool {
    if !motion() || menu::classic(s) || s.opts.is_empty() || s.menu.review.is_some() {
        return false;
    }
    let ctrl = raw.iter().any(|k| matches!(k, 0x11 | 0xA2 | 0xA3));
    let asked = s.menu.look.ask_restart.is_some() || s.menu.look.ask_reset;
    if asked || s.menu.look.typing.is_some() || sheet::awards::is_open() {
        return false;
    }
    if finding(s) {
        *act &= FIND_KEYS;
        let mut typed = false;
        for &vk in fresh {
            let Some(find) = &mut s.menu.look.more.find else { break };
            match vk {
                0x08 if ctrl => find.text.clear(),
                // Backspace with nothing left leaves the search.
                0x08 if find.text.pop().is_none() => s.menu.look.more.find = None,
                0x08 => {}
                _ => match letter(vk).filter(|_| !ctrl && find.text.chars().count() < 40) {
                    Some(c) if c != ' ' || !find.text.is_empty() => find.text.push(c),
                    _ => continue,
                },
            }
            if let Some(find) = &mut s.menu.look.more.find {
                (find.at, find.scroll) = (0, 0.0);
            }
            typed = true;
        }
        return typed;
    }
    for &vk in fresh {
        match vk {
            // `/` (on its own key and on the number pad), or Ctrl+F.
            0xBF | 0x6F => press(s, sheet::FIND),
            0x46 if ctrl => {
                *act = 0;
                press(s, sheet::FIND);
            }
            // U, or Ctrl+Z.
            0x55 => undo(s),
            0x5A if ctrl => undo(s),
            0x4D => press(s, sheet::OPEN_ALL),
            _ => continue,
        }
        return true;
    }
    false
}

/// The keys held as the sheet's caps show them: letters are none while something is typed.
pub(in crate::settings) fn shown_keys(s: &State, held: u32) -> u32 {
    if finding(s) { held & FIND_KEYS } else { held }
}

/// One of the sheet's own buttons, clicked or by its key.
pub(super) fn press(s: &mut State, button: usize) {
    match button {
        sheet::FIND => {
            let open = finding(s);
            s.menu.look.choosing = None;
            s.menu.look.more.find = (!open).then(Search::default);
        }
        sheet::OPEN_ALL => open_all(s),
        sheet::RESTART_LATER => s.menu.look.more.later = waits(s),
        sheet::RESTART_NOW => {
            if !super::super::extra::restart(s) {
                s.menu.note = Some(t("look.restart.failed").to_owned());
            }
        }
        _ => {}
    }
}

/// How many rows were changed and are not in the game before a restart.
fn waits(s: &State) -> usize {
    restart_values(s).iter().filter(|v| v.3).count()
}

// ---------------------------------------------------------------- what the sheet shows of it

/// The search's field, if it is open.
pub(super) fn field(s: &State, v: &SideView) -> Option<Find> {
    let find = s.menu.look.more.find.as_ref()?;
    let rows = v.lines.iter().filter(|l| matches!(l, SideLine::Row { .. })).count();
    let words = words(&find.text);
    let none = rows == 0 && !words.is_empty();
    let count = if words.is_empty() {
        t("look.sheet.find_empty").to_owned()
    } else if none {
        t("look.sheet.find_none").to_owned()
    } else {
        cmac_core::i18n::format("look.sheet.find_count", &[&rows])
    };
    Some(Find { text: find.text.clone(), hint: t("look.sheet.find_hint").to_owned(), count, none, words })
}

/// The changes that wait for a restart, unless "Later" was answered to them.
pub(super) fn waiting(s: &State) -> Option<Waiting> {
    let n = waits(s);
    (n > 0 && n != s.menu.look.more.later).then(|| Waiting {
        text: cmac_core::i18n::format("look.sheet.waiting", &[&n]),
        now: t("look.ask_restart.now").to_owned(),
        later: t("look.ask_restart.later").to_owned(),
    })
}

/// The header's own: the search's bar, always there to be clicked (2026-12-28), with its key; and
/// the key that opens every group. (A pad has no such keys: the bar alone.)
pub(super) fn tools(s: &State) -> Vec<Tool> {
    if finding(s) {
        return Vec::new();
    }
    let pad = s.menu.look.pad;
    let mut out = vec![Tool { cap: if pad { "" } else { "/" }, word: t("look.sheet.find").to_owned(), button: sheet::FIND }];
    if pad {
        return out;
    }
    let pages = pages(s);
    if let Some(page) = pages.get(page_at(s, &pages)) {
        let all = groups(page);
        if !all.is_empty() {
            let word = if all.iter().all(|g| is_open(s, page.def, g)) { "look.sheet.close_all" } else { "look.sheet.open_all" };
            out.push(Tool { cap: "M", word: t(word).to_owned(), button: sheet::OPEN_ALL });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::super::file;
    use super::*;

    fn state(name: &str) -> (State, std::path::PathBuf) {
        let file = file::File::parse("");
        // (A folder of its own: the menu's file is written beside the settings file.)
        let dir = std::env::temp_dir().join(format!("f1-more-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.ini");
        let mut s = State {
            opts: super::super::super::startup_options(&path, &file),
            path,
            file,
            menu: menu::Menu::default(),
            manager: None,
            live: false,
            applied: false,
        };
        super::super::opened(&mut s);
        (s, dir)
    }

    fn label(s: &State, hit: Found) -> String {
        label_of(s, hit.item)
    }

    #[test]
    fn a_row_is_found_by_its_name_on_whatever_page_it_is() {
        let (mut s, dir) = state("find");
        let mut act_bits = PREV_PAGE | DOWN;
        assert!(keys(&mut s, &[0xBF], &[0xBF], &mut act_bits), "the search opens");
        assert!(finding(&s));
        let mut act_bits = 0;
        // Every option of every page is found by its whole name, first among what is found.
        let shown = pages(&s);
        let mut tried = 0;
        for page in &shown {
            for item in all_items(page) {
                let Item::Opt(_) = item else { continue };
                let name = label_of(&s, item);
                let all = found(&s, &shown, &name.to_uppercase());
                assert!(all.iter().any(|h| h.item == item), "{name} is not found");
                assert!(words(&name).iter().all(|w| label(&s, all[0]).to_lowercase().contains(w)), "{name}: {} first", label(&s, all[0]));
                tried += 1;
            }
        }
        assert!(tried > 40, "{tried} rows");
        assert!(found(&s, &shown, "").is_empty() && found(&s, &shown, "zzqq").is_empty());
        // Typed letter by letter; Q and E are letters now, no page keys.
        for vk in *b"VIGNE" {
            let mut act = if vk == b'E' { NEXT_PAGE } else { 0 };
            assert!(keys(&mut s, &[vk], &[vk], &mut act));
            assert_eq!(act, 0);
        }
        let (all, at) = hits(&s);
        assert!(!all.is_empty() && at == 0);
        // What the painter gets: a heading with the page, the row under it, picked.
        let (v, marks) = marked_view(&mut s);
        assert_eq!(v.lines.len(), marks.len());
        assert!(matches!(v.lines[0], SideLine::Heading(_)) && matches!(v.lines[v.picked], SideLine::Row { .. }));
        assert_eq!(field(&s, &v).unwrap().words, ["vigne"]);
        // Changed where it was found; the search stays, the page behind it too.
        let Item::Opt(o) = all[0].item else { panic!("an option") };
        let (was, page) = (s.opts[o].wanted, s.menu.look.page);
        act(&mut s, RIGHT);
        assert!(s.opts[o].wanted != was && finding(&s) && s.menu.look.page == page);
        // Enter goes to it on its own page.
        act(&mut s, CONFIRM);
        assert!(!finding(&s) && !s.menu.look.in_pages);
        let shown = pages(&s);
        let page = &shown[page_at(&s, &shown)];
        assert_eq!(entries(&s, page)[s.menu.look.row[page.def]], Entry::Item(all[0].item));
        // Backspace with nothing typed, and Esc, leave the search.
        assert!(keys(&mut s, &[0xBF], &[0xBF], &mut act_bits) && finding(&s));
        assert!(keys(&mut s, &[0x08], &[0x08], &mut act_bits) && !finding(&s));
        assert!(keys(&mut s, &[0xBF], &[0xBF], &mut act_bits) && finding(&s));
        act(&mut s, BACK);
        assert!(!finding(&s));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn every_change_can_be_taken_back_the_last_one_first() {
        let (mut s, dir) = state("undo");
        let start = stand(&s);
        note(&mut s);
        assert!(s.menu.look.more.back.is_empty(), "nothing was changed");
        let o = s.opts.iter().position(|o| o.def.key == "vignette").unwrap();
        let first = s.opts[o].wanted;
        menu::change(&mut s, o, Some(0));
        note(&mut s);
        menu::change(&mut s, o, Some(1));
        note(&mut s);
        let side = super::super::super::extra::start("menu_side").unwrap();
        super::super::super::extra::set(&mut s, side, 1);
        note(&mut s);
        menu::set_typed_cap(&mut s, Some(75));
        note(&mut s);
        assert_eq!(s.menu.look.more.back.len(), 4);
        undo(&mut s);
        assert!(s.opts.iter().all(|o| o.typed.is_none()));
        undo(&mut s);
        assert_eq!(menu::value(&s, "menu_side"), None);
        undo(&mut s);
        assert_eq!(s.opts[o].wanted, Some(0));
        // The cursor is on the row that was put back.
        let shown = pages(&s);
        let page = &shown[page_at(&s, &shown)];
        assert_eq!(entries(&s, page)[s.menu.look.row[page.def]], Entry::Item(Item::Opt(o)));
        undo(&mut s);
        assert_eq!(s.opts[o].wanted, first);
        assert!(stand(&s) == start, "as it was at the opening");
        note(&mut s);
        assert!(s.menu.look.more.back.is_empty(), "what is taken back is no change of its own");
        undo(&mut s);
        assert!(stand(&s) == start);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn every_group_opens_at_once_and_one_can_be_closed_alone() {
        let (mut s, dir) = state("groups");
        let shown = pages(&s);
        let page = shown.iter().find(|p| groups(p).len() > 1).expect("a page of groups");
        s.menu.look.page = page.def;
        s.menu.look.in_pages = false;
        let all = groups(page);
        let closed = entries(&s, page).len();
        // From the last group's own line: the cursor stays on it.
        let last = Entry::Group(all[all.len() - 1]);
        s.menu.look.row.resize(PAGES.len(), 0);
        s.menu.look.row[page.def] = entries(&s, page).iter().position(|e| *e == last).unwrap();
        press(&mut s, sheet::OPEN_ALL);
        assert!(all.iter().all(|g| is_open(&s, page.def, g)));
        // (Listed anew: an open Performance group has its figures.)
        let now = pages(&s).into_iter().find(|p| p.def == page.def).unwrap();
        assert!(entries(&s, &now).len() > closed);
        assert!(entries(&s, &now)[s.menu.look.row[page.def]] == last);
        act_on(&mut s, CONFIRM);
        assert!(!is_open(&s, page.def, all[all.len() - 1]), "{all:?} on page {}, shut {:?}", page.def, s.menu.look.more.wide[page.def]);
        assert!(all[..all.len() - 1].iter().all(|g| is_open(&s, page.def, g)), "{all:?} on page {}, shut {:?}", page.def, s.menu.look.more.wide[page.def]);
        press(&mut s, sheet::OPEN_ALL);
        press(&mut s, sheet::OPEN_ALL);
        assert!(all.iter().all(|g| !is_open(&s, page.def, g)));
        assert_eq!(entries(&s, page).len(), closed);
        // One at a time again.
        set_open(&mut s, page.def, all[0], true);
        set_open(&mut s, page.def, all[1], true);
        assert!(!is_open(&s, page.def, all[0]) && is_open(&s, page.def, all[1]));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 2026-12-30: the groups are as they were left at the next opening, and every row of every
    /// page, the folded ones too, is reached with the down key alone.
    #[test]
    fn groups_stay_open_and_every_row_is_reached() {
        let (mut s, dir) = state("folds");
        let shown = pages(&s);
        let folded = shown.iter().filter(|p| groups(p).contains(&mudskipper_menu::rows::MORE_NAME)).count();
        assert!(folded > 5, "{folded} pages have More");
        s.menu.look.row.resize(PAGES.len(), 0);
        for page in &shown {
            assert!(groups(page).iter().all(|g| !is_open(&s, page.def, g)), "closed at first");
            s.menu.look.page = page.def;
            s.menu.look.in_pages = false;
            press(&mut s, sheet::OPEN_ALL);
            // (Listed anew: an open Performance group has its figures.)
            let now = pages(&s).into_iter().find(|p| p.def == page.def).unwrap();
            let mut reached = Vec::new();
            for _ in 0..entries(&s, &now).len() {
                if let Entry::Item(item) = entries(&s, &now)[s.menu.look.row[page.def]] {
                    reached.push(item);
                }
                act_on(&mut s, DOWN);
            }
            assert!(all_items(page).iter().all(|i| reached.contains(i)), "{}", PAGES[page.def].name);
        }
        super::super::opened(&mut s);
        for page in &shown {
            assert!(groups(page).iter().all(|g| is_open(&s, page.def, g)), "{} as it was left", PAGES[page.def].name);
        }
        // One group alone, and none.
        for page in &shown {
            s.menu.look.page = page.def;
            press(&mut s, sheet::OPEN_ALL);
        }
        super::super::opened(&mut s);
        assert_eq!(menu::value(&s, OPEN), None);
        let page = shown.iter().find(|p| groups(p).len() > 1).expect("a page of groups");
        let all = groups(page);
        s.menu.look.page = page.def;
        s.menu.look.in_pages = false;
        s.menu.look.row.resize(PAGES.len(), 0);
        s.menu.look.row[page.def] = entries(&s, page).iter().position(|e| *e == Entry::Group(all[1])).unwrap();
        act_on(&mut s, RIGHT);
        super::super::opened(&mut s);
        assert!(is_open(&s, page.def, all[1]) && !is_open(&s, page.def, all[0]));
        assert!(stand(&s) == *s.menu.look.more.seen.as_ref().unwrap(), "no change of a setting");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn its_words_are_in_the_catalog() {
        for key in [
            "look.sheet.find", "look.sheet.find_about", "look.sheet.find_go", "look.sheet.find_hint", "look.sheet.find_empty",
            "look.sheet.find_none", "look.sheet.find_count", "look.sheet.open_all", "look.sheet.close_all", "look.sheet.undo",
            "look.sheet.undone", "look.sheet.undone_several", "look.sheet.several", "look.sheet.nothing_to_undo", "look.sheet.waiting",
            "look.start.menu_side.label", "look.start.menu_side.about", "look.menu_side.right", "look.menu_side.left", "look.menu_side.centre",
        ] {
            assert!(cmac_core::i18n::lookup(key).is_some(), "{key} is in the catalog");
        }
    }
}
