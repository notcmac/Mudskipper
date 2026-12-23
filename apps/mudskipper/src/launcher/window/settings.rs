//! The Settings page. Since 2026-12-18 (the launcher revamp) it follows
//! vodka 0.7.7's Settings page (launcher/src/pages/settings.ts and
//! settings/*, skuza-oss/vodka, GPL-3.0-or-later): every setting in groups
//! that open and close (all closed at first, several open at once, each
//! header with its name, a short summary of its values, how many differ
//! from the defaults and a chevron), a search over every group that opens
//! the groups it finds something in, the settings changed from their
//! defaults with a way back for one, a group or all, the presets and
//! profiles in one slim row, and an approximate video memory bar from the
//! launcher's own budget (`memory.rs`). Under each value a line says what
//! that value does. Ctrl+F, Ctrl+K or / go to the search; Esc clears it.
//!
//! Every card and engine has its own rows ([`catalog::entries`]): none
//! that means nothing there.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::sync::atomic::Ordering;

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Foundation::{HWND, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{DT_RIGHT, DT_SINGLELINE, DT_WORDBREAK};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_OEM_2, VK_RETURN};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetDlgItem, SendMessageW};

use super::canvas::Face;
use super::kit::{self, AMBER, BUTTON_H, Button, CHOICE_H, DIM, FAINT, FIELD, Hit, INK, Icon, LINE, NIGHT, ORANGE, PAGE_MS, ROSE, ROSE_BRIGHT, Rect, Row, SUBTEXT, SWITCH_H, SWITCH_W, TEAL, Tone, Ui, centred, mix, with_alpha};
use super::profiles::{self, Action, own};
use super::super::choices::{Choices, Maker, share_rate_ms};
use super::super::{BUSY, CacheHealth, fmt_num};
use super::{EDIT_SIZE, EDITS, Own, Page, SEARCH, State, Tab, What, advanced, again, cache_summary, dlss_files, edit_hint, help_text, hub, lang, open_settings, passes, set_text, switch_of, usable, with};
#[cfg(test)]
use super::values;

/// Every setting: its group, values, defaults and search words.
pub(super) mod catalog;
/// The output sizes by shape, and their place on this screen.
mod output_sizes;
/// Settings > Launcher: the window's place kept, the desktop shortcut.
pub(super) mod window_place;

pub(super) use catalog::{Group, Id, Mine};
use catalog::Entry;


/// What a row's control is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    /// A choice of several: side by side where they are few and short,
    /// else one at a time between two arrows.
    Step,
    Switch,
    /// A short text box on the right (the target frame rate).
    Field,
    Button,
    /// Where the game is: a wide text box under the row, and Browse.
    Path,
    /// The launch overrides: a wide text box under the row.
    Overrides,
}

pub(super) fn kind_of(what: What) -> Kind {
    match what {
        What::Framegen
        | What::Borderless
        | What::Fast
        | What::Stream
        | What::Soft
        | What::Log
        | What::GpuOpt
        | What::SlowCores
        | What::Prepare
        | What::CompileFirst
        | What::ThemeTune
        // (The saves choice, 2026-12-12.)
        | What::FreshGame
        | What::ImportSave => Kind::Switch,
        What::FramegenTarget => Kind::Field,
        What::Browse => Kind::Path,
        What::Overrides => Kind::Overrides,
        What::Safe | What::Defaults | What::Shaders | What::Warm | What::WarmAll | What::DlssFiles => Kind::Button,
        _ => Kind::Step,
    }
}


/// One thing down a sub-tab: a section's heading (a catalog key), or a row.
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    #[allow(dead_code)]
    Heading(&'static str),
    Row(What),
}

/// The groups a sub-tab of the old page stands for: what the Home page's
/// and the next run's shortcuts open (`open_settings`, `Own::SubTab`).
fn groups_of(tab: Tab) -> &'static [Group] {
    match tab {
        Tab::Graphics => &[Group::Upscaling, Group::Display, Group::Quality],
        Tab::Controller => &[Group::Controller],
        Tab::Performance => &[Group::Adaptive, Group::Advanced, Group::NewWork],
        Tab::Tools => &[Group::Launcher],
        Tab::Console => &[],
    }
}

/// The window's own rows ([`What`]) the groups of `tab` hold for the
/// choices `c` (`cmac`: cmac plays), top down: the language tests' and the
/// pictures' way to every row.
#[cfg(test)]
pub(super) fn items(tab: Tab, c: &Choices, cmac: bool) -> Vec<Item> {
    catalog::entries(c, cmac)
        .into_iter()
        .filter(|e| groups_of(tab).contains(&e.group))
        .filter_map(|e| if let Id::Row(what) = e.id { Some(Item::Row(what)) } else { None })
        .collect()
}

/// The page's change of view's key: 0.0 as the console opens or closes,
/// 1.0 once it is in place.
pub(super) fn tab_key() -> u64 {
    kit::key("settings.tab", 0)
}

/// The page's scroll view (the console keeps its own).
pub(super) fn scroll_key(tab: Tab) -> &'static str {
    match tab {
        Tab::Console => "settings.console",
        _ => "settings.groups",
    }
}

/// What the page holds besides the choices: the groups open, the search,
/// the "changed" filter and the profile menu (per thread: the tests draw
/// on threads of their own).
#[derive(Default)]
struct Look {
    open: u16,
    query: String,
    changed_only: bool,
    menu: bool,
    /// A group just opened, scrolled up to where it shows.
    reveal: Option<Group>,
}

thread_local! {
    static LOOK: RefCell<Look> = RefCell::new(Look::default());
    /// The sub-tab last seen: a shortcut to another opens its groups.
    static LAST_TAB: Cell<Tab> = const { Cell::new(Tab::Graphics) };
}

/// The search's text as typed (`EN_CHANGE` of [`SEARCH`]).
pub(super) fn typed(text: &str) {
    let text = text.trim().to_owned();
    let changed = LOOK.with_borrow_mut(|l| std::mem::replace(&mut l.query, text.clone()) != text);
    if changed {
        kit::scroll_to(scroll_key(Tab::Graphics), 0);
    }
}

/// The page's own actions, which change only what it shows: done here,
/// `true`; else the menu closes and `false` (the action is the profiles').
pub(super) fn page_act(a: Action) -> bool {
    LOOK.with_borrow_mut(|l| match a {
        Action::Open(g) => {
            l.open ^= g.bit();
            l.reveal = (l.open & g.bit() != 0).then_some(g);
            true
        }
        Action::Changed => {
            l.changed_only = !l.changed_only;
            kit::scroll_to(scroll_key(Tab::Graphics), 0);
            true
        }
        Action::Menu => {
            l.menu = !l.menu;
            true
        }
        Action::Shape(n) => {
            output_sizes::show(n);
            true
        }
        _ => {
            l.menu = false;
            false
        }
    })
}

/// The keys the page takes before the rest of the window: Ctrl+F, Ctrl+K
/// or / (from anywhere but a text box) go to the search; Enter in it gives
/// the keys back (without starting the game), and Esc clears it or puts the
/// profile menu away.
pub(super) fn keys(window: HWND, w: WPARAM) -> bool {
    let key = w as u16;
    // SAFETY: our window and its search box; the keyboard's state.
    unsafe {
        let ctrl = GetKeyState(i32::from(VK_CONTROL)) < 0;
        let search = GetDlgItem(window, SEARCH);
        let focused = !search.is_null() && GetFocus() == search;
        let settings = with(|s| s.page == Page::Settings).unwrap_or(false);
        if (ctrl && (key == u16::from(b'F') || key == u16::from(b'K'))) || (!ctrl && key == VK_OEM_2 && !focused && settings) {
            if !settings || with(|s| s.tab == Tab::Console).unwrap_or(false) {
                open_settings(window, Tab::Graphics);
            }
            SetFocus(search);
            // (EM_SETSEL: all of it, to type over.)
            SendMessageW(search, 0x00b1, 0, -1);
            return true;
        }
        if focused && key == VK_RETURN {
            SetFocus(window);
            return true;
        }
        if key == VK_ESCAPE && settings {
            if LOOK.with_borrow_mut(|l| std::mem::take(&mut l.menu)) {
                again(window);
                return true;
            }
            let query = LOOK.with_borrow(|l| !l.query.is_empty());
            if focused || query {
                set_text(window, SEARCH, "");
                typed("");
                SetFocus(window);
                again(window);
                return true;
            }
        }
    }
    false
}

/// Launcher behaviours kept outside the choices ([`set_mine`]).
pub(super) fn outside(m: Mine) -> bool {
    matches!(m, Mine::Minimise | Mine::Remember | Mine::Skin | Mine::Size | Mine::Colour)
}

/// Sets one of the launcher's own behaviours.
pub(super) fn set_mine(m: Mine, n: usize) -> anyhow::Result<()> {
    match m {
        Mine::Skin => super::skin::choose(n),
        Mine::Remember => window_place::set_remember(n == 1)?,
        Mine::Minimise => {
            let root = super::super::home()?;
            let path = root.join("minimise-on-play");
            if n == 0 {
                if path.is_file() {
                    std::fs::remove_file(path)?;
                }
            } else {
                std::fs::create_dir_all(&root)?;
                std::fs::write(path, b"1")?;
            }
            profiles::MINIMISE.store(n > 0, Ordering::Release);
        }
        // (The window takes the size after the change: `window::fit_size`.)
        Mine::Size => {
            let percent = super::super::comfort::SIZES.get(n).copied().unwrap_or(0);
            window_place::keep_size(percent)?;
            super::choose_size(percent);
        }
        // (Its button asks for the colour, `profiles::colour_asked`; here
        // only Reset: the theme's own accent again.)
        Mine::Colour => {
            if n == 0 {
                super::skin::choose_own(None);
            }
        }
        Mine::Mode | Mine::Lazy | Mine::Shortcut | Mine::Steam | Mine::Setup | Mine::Earlier | Mine::PackSave | Mine::PackUse | Mine::BeerRr => {}
        // (Kept in the choices, `catalog::set`; buttons, `profiles::act`. 2026-12-23.)
        Mine::Adaptive | Mine::TuneNow | Mine::LibrarySize | Mine::LibraryReset | Mine::TuneReset => {}
    }
    Ok(())
}

/// Every setting of `group` (all where `None`) back to its default. "All"
/// puts back the defaults of this PC whole, with the game's place, the
/// saves choice and what else the Extra settings hold kept.
pub(super) fn reset(c: &mut Choices, group: Option<Group>) -> anyhow::Result<()> {
    let cmac = true;
    let mut d = catalog::defaults(c);
    let all = catalog::entries(c, cmac);
    if group.is_none() {
        *c = d.clone();
    }
    // (LARP More Better's one click and presets first, 2026-12-22: what they bring
    // back is then set to its default as well.)
    let resets = |id: Id| all.iter().any(|e| e.id == id && group.is_none_or(|g| e.group == g));
    if resets(Id::Mine(Mine::BeerRr)) {
        super::super::more_better::beer(c, false);
    }
    if resets(Id::Row(What::MediumGraphics)) {
        super::super::more_better::leave(c);
    }
    for e in all.iter().filter(|e| group.is_none_or(|g| e.group == g)) {
        match e.id {
            Id::Mine(m) if outside(m) => set_mine(m, 0)?,
            // (Its rows go to their own defaults, which are what it sets: 2026-12-23.)
            Id::Mine(Mine::BeerRr) => {}
            id if catalog::has_value(id) => {
                catalog::set(id, catalog::default_of(id, &d), c);
                // (What a row rests at goes by the four group rows, which stand first in `entries`, 2026-12-22.)
                d.extra.clone_from(&c.extra);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Where the search goes besides the settings (2026-12-22; vodka v0.9.0's
/// search over everything the launcher can do, written anew over
/// `comfort::find`): the other pages, the console, and the profile menu's
/// New, Import and Export. Each with its name, its picture and what a press
/// on it is.
fn places() -> Vec<(&'static str, Icon, Hit)> {
    let mut all: Vec<(&'static str, Icon, Hit)> =
        Page::TABS.into_iter().filter(|page| *page != Page::Settings).map(|page| (t(page.name()), super::shell::icon_of(page), Hit::Own(Own::Nav(page)))).collect();
    all.push((t(Page::Info.name()), Icon::Info, Hit::Own(Own::Nav(Page::Info))));
    all.push((t("launcher.heading.diagnostics"), Icon::Terminal, Hit::Own(Own::SubTab(Tab::Console))));
    for (name, action) in [("launcher.hub.create", Action::Create), ("look.share.import.label", Action::Import), ("look.share.export.label", Action::Export)] {
        all.push((t(name), Icon::Page, Hit::Own(own(action))));
    }
    all
}

/// Those of [`places`] that fit what is typed, the nearest first; six at
/// the most.
fn places_found(query: &str) -> Vec<(&'static str, Icon, Hit)> {
    let all = places();
    let names: Vec<&str> = all.iter().map(|(name, ..)| *name).collect();
    super::super::comfort::find(query, &names).into_iter().take(6).map(|n| all[n]).collect()
}

/// Whether `id` differs from its default `d`.
fn changed(id: Id, c: &Choices, d: &Choices) -> bool {
    match id {
        Id::Mine(m) if outside(m) => catalog::mine_on(m) != 0,
        _ if catalog::has_value(id) => catalog::options(id, c).1 != catalog::default_of(id, d),
        _ => false,
    }
}

/// The page: its header; the search with the "changed" filter and Reset
/// all; the presets and profiles; then, scrolled, the groups (the video
/// memory meter on the header's right). The console (Advanced > Console) stands in their place
/// while it is open.
pub(super) fn draw(ui: &mut Ui, area: Rect, s: &State) {
    // The video memory meter sits on the header's right (2026-12-18, the
    // user: "make the video memory smaller and to the side": as a card over
    // the groups it left room for three options of an opened one).
    let side = if card_mb(s).is_some() { MEMORY_W + 24 } else { 0 };
    let [x, y, _, h] = ui.page_header([area[0], area[1], area[2] - side, area[3]], t("launcher.nav.settings"), t("launcher.settings.sub"));
    let w = area[2] - 2 * kit::PAGE_PAD;
    let came = ui.anim(tab_key(), 1.0, PAGE_MS);
    let drop = ((1.0 - came) * 10.0).round() as i32;
    // A shortcut to a sub-tab of the old page opens its groups.
    if LAST_TAB.get() != s.tab {
        LAST_TAB.set(s.tab);
        if s.tab != Tab::Graphics {
            LOOK.with_borrow_mut(|l| groups_of(s.tab).iter().for_each(|g| l.open |= g.bit()));
        }
    }
    // The Settings and Console tabs, as 1.5.4 had them (2026-12-18, the
    // owner: "is console gone? ... put it back in like we had it").
    let header_y = y;
    strip(ui, [x, y, w], s.tab);
    let (y, h) = (y + STRIP_H, h - STRIP_H);
    if s.tab == Tab::Console {
        super::page_console::draw(ui, [x, y + 10 + drop, w, h - 10], &s.choices);
        ui.sheet([x - 12, y, w + 28, h], NIGHT, 1.0 - came);
        return;
    }

    memory_bar(ui, s, [x + w - MEMORY_W, header_y - kit::HEADER_H + 12, MEMORY_W]);
    let c = &s.choices;
    let cmac = true;
    let enabled = !BUSY.load(Ordering::Acquire);
    let d = catalog::defaults(c);
    let all = catalog::entries(c, cmac);
    let differs: Vec<bool> = all.iter().map(|e| changed(e.id, c, &d)).collect();
    let n_changed = differs.iter().filter(|&&b| b).count();
    let (query, changed_only, open, menu, reveal) = LOOK.with_borrow_mut(|l| (l.query.clone(), l.changed_only && n_changed > 0, l.open, l.menu, l.reveal.take()));
    let terms = catalog::terms(&query);
    let shown: Vec<bool> = all
        .iter()
        .zip(&differs)
        .map(|(e, &differs)| (!changed_only || differs) && (terms.is_empty() || catalog::matches(&catalog::haystack(e, c), &terms)))
        .collect();
    let filtering = changed_only || !terms.is_empty();

    // The search, the "changed" filter and Reset all.
    let reset = Button::quiet("Reset all").icon(Icon::Refresh).enabled(enabled && n_changed > 0);
    let label = if n_changed == 0 { "No changes".to_owned() } else { format!("Changed  {n_changed}") };
    let filter = Button::secondary(&label).active(changed_only).enabled(n_changed > 0);
    let (rw, cw) = (ui.button_w(&reset), ui.button_w(&filter).max(116));
    let sw = w - rw - cw - 16;
    search_box(ui, s, [x, y, sw, 36], &query);
    ui.button([x + sw + 8, y, cw, 36], &filter, own(Action::Changed));
    ui.button([x + w - rw, y, rw, 36], &reset, own(Action::ResetAll));
    // The presets and profiles, one slim row.
    let more = profiles::bar(ui, c, [x, y + 46, w], enabled);
    profiles::tools(ui, c, [x, y + 88, w], enabled);

    let view = [x - 12, y + 132, w + 28, h - 132];
    let top = ui.scroll_begin(scroll_key(s.tab), view);
    let mut at = top + 6 + drop;
    let mut any = false;
    // The search goes to the launcher's other pages and the profile's
    // actions too (2026-12-22): they stand first, each a button.
    let places = if terms.is_empty() { Vec::new() } else { places_found(&query) };
    if !places.is_empty() {
        any = true;
        at += 4 + ui.section(x + 8, at + 2, w - 16, t("launcher.search.goto"));
        let mut bx = x + 8;
        for (name, icon, hit) in places {
            let button = Button::secondary(name).icon(icon);
            let bw = ui.button_w(&button);
            if bx > x + 8 && bx + bw > x + w - 8 {
                bx = x + 8;
                at += BUTTON_H + 8;
            }
            if ui.visible(at, BUTTON_H) {
                ui.button([bx, at, bw, BUTTON_H], &button, hit);
            }
            bx += bw + 8;
        }
        at += BUTTON_H + 16;
    }
    for group in Group::ALL {
        let members: Vec<(usize, &Entry)> = all.iter().enumerate().filter(|(_, e)| e.group == group).collect();
        if members.is_empty() {
            continue;
        }
        let found: Vec<(usize, &Entry)> = members.iter().copied().filter(|(n, _)| shown[*n]).collect();
        if filtering && found.is_empty() {
            continue;
        }
        any = true;
        // A group opened low on the page comes up to where it shows.
        if reveal == Some(group) && at - top > view[3] / 3 {
            kit::scroll_to(scroll_key(s.tab), at - top - 6 - drop);
        }
        let n_group = members.iter().filter(|(n, _)| differs[*n]).count();
        let is_open = filtering || open & group.bit() != 0;
        let summary = match group {
            _ if filtering => format!("{} found", found.len()),
            // (The shader cache's state with Mudskipper's engine.)
            Group::Advanced if !cmac => format!("{}  \u{b7}  {}", catalog::summary(group, c, cmac), cache_summary(s.cache).0),
            _ => catalog::summary(group, c, cmac),
        };
        at += header(ui, group, [x, at, w], is_open, n_group, &summary, enabled && !filtering);
        if !is_open {
            continue;
        }
        let body = at;
        if group == Group::Experimental && !filtering {
            at += note(ui, [x + 8, at + 4, w - 16], "First the engine's new pieces, one by one; then settings of the game itself that nobody has tested: some may look wrong or stop the game. Each can be changed back in the in-game menu (F1).");
        }
        let mut sub = None;
        for (n, e) in found {
            if e.sub.is_some() && e.sub != sub {
                sub = e.sub;
                at += 4 + ui.section(x + 8, at + 2, w - 16, e.sub.map_or("", |s| s.name()));
            }
            at += entry(ui, s, e.id, cmac, [x + 8, at, w - 16], view, differs[n], enabled);
        }
        if group == Group::Advanced && !filtering {
            at += tools(ui, [x + 8, at + 10, w - 24], cmac, enabled) + 10;
        }
        // The group's body, a thread down its left.
        if ui.visible(body, at - body) {
            ui.c.fill_rect_argb([x - 6, body + 4, 2, (at - body - 8).max(0)], with_alpha(ROSE, 0.30));
        }
        at += 14;
    }
    if !any {
        let words = if terms.is_empty() { "Nothing has been changed from the defaults.".to_owned() } else { format!("No setting matches \u{201c}{query}\u{201d}.") };
        ui.empty([x, at + 8, w, 180], Icon::Info, "Nothing to show", &words);
        at += 200;
    }
    ui.scroll_end(at - top + 24);
    ui.sheet(view, NIGHT, 1.0 - came);
    if menu {
        profile_menu(ui, area, more, c, enabled);
    }
}

/// The tab strip's height, with its line and the gap under it.
const STRIP_H: i32 = 46;

/// The tab strip at the top of the page: Settings and Console, the open one
/// marked by a sliding underline (1.5.4's strip, where the console was a tab
/// beside Graphics, Performance and Tools).
fn strip(ui: &mut Ui, [x, y, w]: [i32; 3], open: Tab) {
    let mut tx = x;
    let mut open_at = (x, 0);
    for (tab, key) in [(Tab::Graphics, "launcher.nav.settings"), (Tab::Console, Tab::Console.name())] {
        let name = t(key);
        let name_w = ui.c.text_width(name, 14, 600);
        let at = [tx, y, name_w + 28, 36];
        let is_open = (open == Tab::Console) == (tab == Tab::Console);
        let hover = ui.hit(at, Own::SubTab(tab));
        let ink = if is_open { INK } else { mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, hover) & 0x00ff_ffff };
        ui.c.text(name, [tx + 14, y - 1, name_w + 4, 34], 14, 600, ink, LINE);
        if is_open {
            open_at = (tx + 14, name_w);
        }
        tx += at[2] + 4;
    }
    ui.hairline(x, y + 37, w);
    let ux = ui.anim(kit::key("settings.under", 0), open_at.0 as f32, PAGE_MS);
    let uw = ui.anim(kit::key("settings.under", 1), open_at.1 as f32, PAGE_MS);
    ui.c.gradient_h_argb([ux.round() as i32, y + 35, uw.round() as i32, 3], 1, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
}

/// The search box: its frame, a magnifier, the text (the real box stands
/// over it, [`State::edits`]), and the key that leads to it.
fn search_box(ui: &mut Ui, s: &State, at: Rect, query: &str) {
    let lit = !query.is_empty();
    ui.c.round_argb(at, 10, with_alpha(FIELD, 1.0));
    ui.c.stroke_round_argb(at, 10, 1.0, if lit { with_alpha(ROSE, 0.6) } else { 0x34ffffff });
    // (Segoe's magnifier.)
    ui.c.text_in(Face::Icons, "\u{e721}", [at[0] + 12, at[1], 18, at[3]], 14, 400, if lit { ROSE } else { DIM }, LINE);
    let hint = "Ctrl+F";
    let hint_w = ui.c.text_width(hint, 12, 600) + 14;
    let inner = [at[0] + 40, at[1] + (at[3] - 20) / 2, at[2] - 40 - hint_w - 12, 20];
    let (shown, ink) = if lit { (query, INK) } else { (edit_hint(SEARCH), FAINT) };
    ui.c.text(shown, inner, EDIT_SIZE, 400, ink, DT_SINGLELINE);
    let key = [at[0] + at[2] - hint_w - 8, at[1] + 8, hint_w, at[3] - 16];
    ui.c.stroke_round_argb(key, 5, 1.0, 0x2cffffff);
    ui.c.text(hint, key, 12, 600, DIM, LINE | windows_sys::Win32::Graphics::Gdi::DT_CENTER);
    ui.hit(at, Own::Field(SEARCH));
    let mut edits = s.edits.get();
    edits[3] = Some(inner);
    s.edits.set(edits);
}

/// The page as the pictures show it: the groups open, the search, the
/// "changed" filter and the profile menu.
#[cfg(test)]
pub(super) fn look_as(open: &[Group], query: &str, changed_only: bool, menu: bool) {
    LOOK.with_borrow_mut(|l| *l = Look { open: open.iter().fold(0, |b, g| b | g.bit()), query: query.to_owned(), changed_only, menu, reveal: open.first().copied() });
    LAST_TAB.set(Tab::Graphics);
}

/// A group's header: its name, the summary of its values, how many of
/// them differ from the defaults with a way back, and its chevron. A
/// click opens or closes it. Returns its height.
fn header(ui: &mut Ui, group: Group, [x, y, w]: [i32; 3], open: bool, n_changed: usize, summary: &str, can_close: bool) -> i32 {
    const H: i32 = 58;
    let ground = [x - 12, y, w + 24, H - 6];
    if !ui.visible(y, H) {
        return H;
    }
    // (Where it has changes, its Reset stands apart: the header's click is
    // on either side of it.)
    let back = Button::link("Reset");
    let word = format!("{n_changed} changed");
    let chevron_x = x + w - 26;
    let tag_x = chevron_x - ui.tag_w(&word) - 12;
    let back_w = ui.button_w(&back);
    let back_x = tag_x - back_w - 14;
    let hover = match (can_close, n_changed > 0) {
        (false, _) => 0.0,
        (true, false) => ui.hit(ground, own(Action::Open(group))),
        (true, true) => {
            let a = ui.hit([ground[0], y, back_x - 6 - ground[0], ground[3]], own(Action::Open(group)));
            a.max(ui.hit([back_x + back_w + 6, y, ground[0] + ground[2] - back_x - back_w - 6, ground[3]], own(Action::Open(group))))
        }
    };
    let opening = ui.anim(kit::key("settings.group", group as u64), if open { 1.0 } else { 0.0 }, 160);
    ui.c.round_argb(ground, 10, with_alpha(0xffffff, 0.045 + 0.035 * hover + 0.015 * opening));
    ui.c.stroke_round_argb(ground, 10, 1.0, mix(0x1cffffff, with_alpha(ROSE, 0.45), opening * 0.6));
    ui.c.text(group.name(), [x + 4, y + 7, w / 2, 22], 15, 600, INK, LINE);
    let mut right = chevron_x;
    ui.icon(if open { Icon::Up } else { Icon::Down }, [chevron_x, y, 22, H - 6], 10, mix(0xff00_0000 | DIM, 0xff00_0000 | INK, hover) & 0x00ff_ffff);
    if n_changed > 0 {
        ui.tag(tag_x, y + (H - 6 - 20) / 2, &word, Tone::Accent);
        ui.button([back_x, y + 14, back_w, H - 34], &back, own(Action::ResetGroup(group)));
        right = back_x;
    }
    ui.c.text(summary, [x + 4, y + 29, right - x - 16, 18], 13, 400, DIM, LINE);
    H
}

/// A line of warning on an amber ground ([`Ui::notice`]). Returns its height.
fn note(ui: &mut Ui, [x, y, w]: [i32; 3], text: &str) -> i32 {
    ui.notice([x, y, w], Tone::Warn, "", text) + 10
}

/// Advanced's buttons: the console, the Info page, and (cmac) a fresh
/// pipeline cache. Returns their height.
fn tools(ui: &mut Ui, [x, y, w]: [i32; 3], cmac: bool, enabled: bool) -> i32 {
    if ui.visible(y, BUTTON_H) {
        let r = ui.button_right(x + w, y, &Button::secondary(t("launcher.heading.diagnostics")).icon(Icon::Terminal), Own::SubTab(Tab::Console));
        let r = ui.button_right(r, y, &Button::secondary(t("launcher.nav.info")), Own::Hub(hub::Action::Go(Page::Info)));
        if cmac {
            ui.button_right(r, y, &Button::secondary(t("launcher.hub.rebuild")).enabled(enabled), own(Action::Rebuild));
        }
    }
    BUTTON_H
}

/// The open profile menu's rows that can be pressed now, from the top, each
/// with what a press on it is and its name, for the keys (2026-12-22,
/// `controls`); none where the menu is closed.
pub(super) fn menu_rows(c: &Choices) -> Option<Vec<(Hit, String)>> {
    if !LOOK.with_borrow(|l| l.menu) {
        return None;
    }
    let enabled = !BUSY.load(Ordering::Acquire);
    Some(profiles::menu_items(c).into_iter().filter(|(.., on)| *on && enabled).map(|(label, action, _)| (Hit::Own(own(action)), label.to_owned())).collect())
}

/// The profile menu, under its button over the page: New profile, Rename,
/// Delete, Import, Export. A click anywhere else puts it away.
fn profile_menu(ui: &mut Ui, area: Rect, more: Rect, c: &Choices, enabled: bool) {
    let items = profiles::menu_items(c);
    let item_h = 36;
    let w = 330;
    let at = [more[0] + more[2] - w, more[1] + more[3] + 6, w, items.len() as i32 * item_h + 12];
    ui.hit(area, own(Action::Menu));
    ui.c.round_argb([at[0] + 2, at[1] + 4, at[2], at[3]], 12, 0x40000000);
    ui.c.round_argb(at, 12, with_alpha(0x2a1d3d, 1.0));
    ui.c.stroke_round_argb(at, 12, 1.0, 0x30ffffff);
    for (n, (label, action, on)) in items.into_iter().enumerate() {
        let place = [at[0] + 6, at[1] + 6 + n as i32 * item_h, w - 12, item_h];
        let on = on && enabled;
        let hover = if on { ui.hit(place, own(action)) } else { 0.0 };
        ui.c.round_argb(place, 8, with_alpha(0xffffff, 0.08 * hover));
        ui.c.text(label, [place[0] + 12, place[1], place[2] - 24, item_h], 13, 600, if on { INK } else { FAINT }, LINE);
    }
}

/// The video memory meter's width on the header's right.
const MEMORY_W: i32 = 360;

/// The card's memory in MB: the sample's in the pictures, else this PC's.
fn card_mb(s: &State) -> Option<u64> {
    #[cfg(test)]
    if let Some(sample) = s.sample {
        return sample.vram.trim().parse::<u64>().ok().map(|gb| gb * 1024);
    }
    let _ = s;
    crate::launcher::pc::pc().card.as_ref().map(|&(_, _, bytes)| bytes >> 20)
}

/// The last run's peak of the card's own memory, in MB (a fixed share of
/// the card in the pictures of tests).
fn last_peak(s: &State, card: u64) -> Option<u64> {
    #[cfg(test)]
    if s.sample.is_some() {
        return Some(card * 62 / 100);
    }
    let _ = (s, card);
    super::session::peak().map(|p| p.card_mb).filter(|&mb| mb > 0)
}

/// The video memory bar (vodka 0.7.7's VRAM meter, `settings/vram-fit.ts`),
/// from the launcher's own budget ([`super::super::memory::plan`]: what
/// Windows gives a game, what the game needs at these choices, and the
/// texture budget that keeps it at 85%). Approximate, and it says so: the
/// figures are rounded from play logs, and other programs are not counted.
/// Approximate; other programs are not counted.
fn memory_bar(ui: &mut Ui, s: &State, [x, y, w]: [i32; 3]) {
    use super::super::memory::{gb, plan};
    let Some(card) = card_mb(s) else { return };
    let c = &s.choices;
    let p = plan(c, card, 0);
    let no_rt = plan(&Choices { ray_tracing: false, ..c.clone() }, card, 0).need_mb;
    let no_fg = plan(&Choices { framegen: false, ..c.clone() }, card, 0).need_mb;
    let rays = p.need_mb.saturating_sub(no_rt);
    let generated = p.need_mb.saturating_sub(no_fg);
    let game = p.need_mb - rays - generated;
    let textures = p.textures_mb.unwrap_or(0);
    let total = game + rays + generated + textures;
    let parts = [("Game", game, with_alpha(0xb9a6d6, 0.9)), ("RT", rays, with_alpha(ORANGE, 1.0)), ("Frame gen", generated, with_alpha(ROSE, 1.0)), ("Textures", textures, with_alpha(TEAL, 0.9))];
    ui.card([x - 12, y, w + 24, 62]);
    let title = t("launcher.row.video_memory");
    ui.c.text(title, [x, y + 7, w / 2, 20], 13, 600, INK, LINE);
    let figure = format!("~{} of {}", gb(total), gb(p.usable_mb));
    ui.c.text(&figure, [x + w / 2, y + 7, w / 2, 20], 12, 600, if p.fits { SUBTEXT } else { AMBER }, LINE | DT_RIGHT);
    let bar = [x, y + 30, w, 6];
    ui.c.round_argb(bar, 3, 0x16ffffff);
    let scale = p.usable_mb.max(total).max(1) as f64;
    // "Last run" (vodka 0.8.0, 2026-12-19): the card memory the last run
    // held at most, from its play log (`session::peak`), as a pill by the
    // title and a tick on the bar. Read after the game ends, never during.
    if let Some(peak) = last_peak(s, card) {
        let word = tf("launcher.vram.last_run", &[&gb(peak)]);
        let tw = ui.c.text_width(title, 13, 600);
        let ww = ui.c.text_width(&word, 11, 600);
        let px = x + tw + 12;
        if px + ww + 16 < x + w - ui.c.text_width(&figure, 12, 600) - 8 {
            ui.c.round_argb([px, y + 8, ww + 16, 18], 9, with_alpha(ROSE, 0.18));
            ui.c.text(&word, [px + 8, y + 8, ww + 4, 18], 11, 600, ROSE, LINE);
        }
        let kx = bar[0] + ((peak as f64 / scale).min(1.0) * f64::from(bar[2])).round() as i32;
        ui.c.fill_rect_argb([kx - 1, bar[1] - 4, 2, bar[3] + 8], with_alpha(ROSE, 1.0));
    }
    let mut px = bar[0];
    for (_, mb, argb) in parts {
        let pw = ((mb as f64 / scale) * f64::from(bar[2])).round() as i32;
        if pw > 0 {
            ui.c.round_argb([px, bar[1], pw.max(3), bar[3]], 3, argb);
            px += pw;
        }
    }
    // The aim: 85% of what the game is given.
    let ax = bar[0] + ((p.aim_mb as f64 / scale) * f64::from(bar[2])).round() as i32;
    ui.c.fill_rect_argb([ax, bar[1] - 3, 2, bar[3] + 6], 0xe0ffffff);
    if !p.fits {
        // "Trim to fit" (2026-12-19, vodka 0.8.0): the fewest steps down
        // that fit (`memory::trim`), undoable from the preset bar.
        let trim = Button::link(t("launcher.vram.trim")).enabled(super::super::memory::trim(c, card).is_some());
        let trim_w = ui.button_w(&trim);
        ui.c.text(t("launcher.vram.over"), [x, y + 41, w - trim_w - 8, 16], 11, 600, AMBER, LINE);
        ui.button([x + w - trim_w, y + 39, trim_w, 20], &trim, own(Action::Trim));
        return;
    }
    let mut lx = x;
    for (name, mb, argb) in parts.iter().filter(|(_, mb, _)| *mb > 0) {
        ui.c.circle_f(lx as f32 + 3.0, (y + 49) as f32, 3.0, *argb);
        let word = format!("{name} {}", gb(*mb));
        let ww = ui.c.text_width(&word, 11, 400);
        if lx + 9 + ww > x + w {
            break;
        }
        ui.c.text(&word, [lx + 9, y + 41, ww + 4, 16], 11, 400, SUBTEXT, LINE);
        lx += ww + 20;
    }
}
/// One setting at `[x, y, w]`: its name (a dot where it differs from its
/// default), what it does, a line on what its value does, its control,
/// and Reset where it differs. A row of the window's own opens its full
/// help on a click on its name. Returns its height.
#[allow(clippy::too_many_arguments)]
fn entry(ui: &mut Ui, s: &State, id: Id, cmac: bool, [x, y, w]: [i32; 3], view: Rect, differs: bool, enabled: bool) -> i32 {
    let c = &s.choices;
    let on = match id {
        Id::Row(what) => usable(what, c, s.progress.is_some()),
        // (DLSS Ray Reconstruction's needs, 2026-12-19.)
        Id::Ini("ray_reconstruction") => enabled && catalog::ray_reconstruction_usable(c),
        // (Beer RR's: 2026-12-22.)
        Id::Key(super::super::more_better::BEER) => enabled && catalog::beer_rr_missing(c).is_none(),
        Id::Mine(Mine::BeerRr) => enabled && catalog::beer_rr_once_missing(c).is_none(),
        Id::Mine(m) if outside(m) || matches!(m, Mine::Shortcut | Mine::Steam) => true,
        // (The learning rows greyed while "Adaptive Engine" is off, 2026-12-23; a reset not while
        // the game or a reset runs.)
        Id::Mine(Mine::LibraryReset | Mine::TuneReset) => enabled && catalog::learning_usable(id, c) && !super::super::cmac::learning::game_running(),
        _ => enabled && catalog::learning_usable(id, c),
    };
    let kind = catalog::kind(id);
    let switch = matches!(id, Id::Mine(Mine::Minimise | Mine::Remember | Mine::Lazy | Mine::BeerRr | Mine::Adaptive)) || kind == Kind::Switch;
    let (all, chosen) = catalog::options(id, c);
    let labels: Vec<&str> = all.iter().map(String::as_str).collect();
    let side_by_side = kind == Kind::Step && !switch && !labels.is_empty() && labels.len() <= 4 && ui.segmented_w(&labels) <= 330;
    let note = (kind == Kind::Field).then(|| target_note(c, on));
    // (Your colour's button carries the colour that is chosen, 2026-12-22.)
    let colour = super::skin::own_text();
    let button = match id {
        Id::Row(what) => Button::secondary(lang::button(what)),
        Id::Mine(Mine::Colour) => Button::secondary(colour.as_deref().unwrap_or(t("launcher.colour.button"))),
        // (Add to Steam, 2026-12-22: `launcher::steam`.)
        Id::Mine(Mine::Steam) => Button::secondary(t("launcher.steam.button")),
        // (The first setup again, 2026-12-22: `setup`.)
        Id::Mine(Mine::Setup) => Button::secondary(t("launcher.setup.again.button")),
        // (An earlier version, 2026-12-22: `super::earlier_pressed`.)
        Id::Mine(Mine::Earlier) => Button::secondary(t("launcher.update.earlier.button")),
        // (Cache packs, 2026-12-22: `cmac::cachepack`.)
        Id::Mine(Mine::PackSave) => Button::secondary(t("launcher.pack.save.button")),
        Id::Mine(Mine::PackUse) => Button::secondary(t("launcher.pack.use.button")),
        // (The learning library and the self-tuning shaders, 2026-12-23: `cmac::learning`.)
        Id::Mine(Mine::TuneNow) => Button::secondary(t("launcher.tune.now.button")),
        Id::Mine(Mine::LibraryReset) => Button::secondary(t("launcher.library.reset.button")),
        Id::Mine(Mine::TuneReset) => Button::secondary(t("launcher.tune.reset.button")),
        _ => Button::secondary("Make shortcut"),
    };
    let control_w = match kind {
        _ if switch => SWITCH_W,
        Kind::Step if side_by_side => ui.segmented_w(&labels).max(96),
        Kind::Step => stepper_w(ui, &all),
        Kind::Field => 110 + 12 + note.as_ref().map_or(0, |n| ui.c.text_width(n, 13, 400)),
        Kind::Button => ui.button_w(&button).max(132),
        _ => 0,
    };
    let back = Button::link("Reset");
    let back_w = if differs { ui.button_w(&back) + 16 } else { 0 };
    let what = if let Id::Row(what) = id { Some(what) } else { None };
    let open = what.is_some() && s.expanded == what;

    // NVIDIA's DLSS files: whether they are in place, and where.
    let dlss = (what == Some(What::DlssFiles)).then(dlss_files);
    let dlss_state = dlss.as_ref().map(|(ready, dir, lacking)| {
        if *ready { (t("launcher.dlss.in_place").to_owned(), Tone::Good, dir.display().to_string()) } else { (tf("launcher.dlss.n_missing", &[&lacking.len()]), Tone::Warn, lacking.join(", ")) }
    });
    let mut look = Row::new(catalog::label(id)).text(catalog::help(id)).right(control_w + back_w).enabled(on).last();
    if what.is_some() {
        look = look.chevron(open);
    }
    if differs {
        look = look.dot(Tone::Accent, false);
    }
    if let Some((word, tone, where_)) = &dlss_state {
        look = look.tag(word, *tone).note(where_);
    }
    let why = catalog::why(id, c);
    let row_h = ui.row_h(w - 8, &look);
    let why_h = if why.is_some() { 16 } else { 0 };
    let sizes = (what == Some(What::Output) && cmac).then(|| output_sizes::Panel::of(ui, c, w - 8));
    let below = if kind == Kind::Overrides { 38 + 10 } else { sizes.as_ref().map_or(0, |p| p.h) };
    let key = match id {
        Id::Row(what) => what as u64,
        _ => 10_000 + kit::key(catalog::label(id), 0) % 1_000_000,
    };
    let opening = ui.anim(kit::key("settings.open", key), if open { 1.0 } else { 0.0 }, 160);
    let detail = what.filter(|_| opening > 0.0).map(|what| Detail::of(ui, s, what, cmac, w));
    let detail_h = detail.as_ref().map_or(0, |d| (d.h as f32 * opening).round() as i32);
    let total = row_h + why_h + below + detail_h;

    let lit = ui.hover([x - 8, y, w + 16, total], kit::key("settings.row", key));
    if ui.visible(y, total) {
        ui.c.round_argb([x - 8, y + 1, w + 16, total - 2], 8, with_alpha(0xffffff, 0.035 * lit + 0.025 * opening));
    }
    let placed = ui.row(x, y, w - 8, &look);
    if let Some(what) = what {
        ui.hit([placed.left[0], y, placed.left[2] - 12, row_h - 6], Own::Expand(what));
    }
    let ctl = [placed.right[0] + back_w, y, control_w, row_h];
    if let Some(why) = &why
        && ui.visible(y + row_h - 12, 18)
    {
        ui.c.text(why, [x + 22 * i32::from(differs), y + row_h - 12, placed.left[2] - 24, 18], 12, 600, mix(0xff00_0000 | ROSE, 0xff00_0000 | SUBTEXT, 0.35) & 0x00ff_ffff, LINE);
    }
    if differs && ui.visible(y, row_h) {
        let bw = back_w - 16;
        ui.button([placed.right[0], y + (row_h - 24) / 2, bw, 24], &back.enabled(on), own(Action::Reset(id)));
    }

    match (what, kind) {
        (Some(what), _) if switch => {
            let set = switch_of(what, &mut c.clone()).is_some_and(|b| *b);
            ui.switch(centred(ctl, SWITCH_W, SWITCH_H), set, on, Own::Toggle(what));
        }
        (None, _) if switch => {
            ui.switch(centred(ctl, SWITCH_W, SWITCH_H), chosen == 1, on, own(Action::Choose(id, u16::from(chosen == 0))));
        }
        (_, Kind::Step) => {
            let place = centred(ctl, control_w, CHOICE_H);
            let count = all.len().max(1);
            let pick = |n: usize| match what {
                Some(what) => Hit::Own(Own::Pick(what, n as u8)),
                None => Hit::Own(own(Action::Choose(id, n as u16))),
            };
            if side_by_side {
                ui.segmented(place, &labels, chosen, on && labels.len() > 1, pick);
            } else {
                let (back, fwd) = match what {
                    Some(what) => (Hit::Own(Own::Step(what, true)), Hit::Own(Own::Step(what, false))),
                    None => (pick((chosen + count - 1) % count), pick((chosen + 1) % count)),
                };
                ui.stepper(place, all.get(chosen).map_or("", String::as_str), on, back, fwd);
                // The choice itself steps on too.
                if on {
                    ui.hit([place[0] + CHOICE_H, place[1], place[2] - 2 * CHOICE_H, place[3]], fwd);
                }
            }
        }
        (_, Kind::Field) => {
            let frame = centred(ctl, 110, 36);
            if let Some(note) = &note
                && ui.visible(y, row_h)
            {
                ui.c.text(note, [ctl[0], y, control_w - 122, row_h], 13, 400, if on { DIM } else { FAINT }, LINE | DT_RIGHT);
            }
            field(ui, s, 2, frame, on, view);
        }
        (Some(what), Kind::Button) => {
            // Amber where it is the thing to do: shaders out of date,
            // pipelines to warm, DLSS files missing.
            let wanted = on
                && match what {
                    What::Shaders => s.cache.needs_shaders(),
                    What::Warm => s.cache.needs_warm(),
                    What::DlssFiles => dlss.as_ref().is_some_and(|(ready, ..)| !ready),
                    _ => false,
                };
            let button = if wanted { button.tone(Tone::Warn) } else { button };
            ui.button(centred(ctl, control_w, BUTTON_H), &button.enabled(on), Own::Do(what));
        }
        (None, Kind::Button) => ui.button(centred(ctl, control_w, BUTTON_H), &button.enabled(on), own(match id {
            Id::Mine(Mine::Steam) => Action::Steam,
            Id::Mine(Mine::Setup) => Action::Setup,
            Id::Mine(Mine::Earlier) => Action::Earlier,
            Id::Mine(Mine::Colour) => Action::Colour,
            Id::Mine(Mine::PackSave) => Action::PackSave,
            Id::Mine(Mine::PackUse) => Action::PackUse,
            Id::Mine(Mine::TuneNow) => Action::TuneNow,
            Id::Mine(Mine::LibraryReset) => Action::LibraryReset,
            Id::Mine(Mine::TuneReset) => Action::TuneReset,
            _ => Action::Shortcut,
        })),
        (_, Kind::Overrides) => field(ui, s, 1, [x, y + row_h + why_h - 4, w - 8, 38], true, view),
        _ => {}
    }

    if let Some(sizes) = &sizes {
        sizes.draw(ui, c, [x, y + row_h + why_h, w - 8], on);
    }
    // The full help opens under the row, its height easing in.
    if let Some(detail) = &detail
        && detail_h > 0
    {
        let top = y + row_h + why_h + below;
        ui.clip_begin([x, top, w, detail_h]);
        detail.draw(ui, x, top, w - 8);
        ui.clip_end();
    }
    ui.hairline(x, y + total - 1, w - 8);
    total
}

/// The width a stepper takes for the choices `all`: its widest text and
/// its two arrows.
fn stepper_w(ui: &Ui, all: &[String]) -> i32 {
    let widest = all.iter().map(|v| ui.c.text_width(v, 13, 600)).max().unwrap_or(0);
    (widest + 2 * (CHOICE_H - 6) + 36).clamp(200, 330)
}

/// What stands beside the target frame rate's box: what the typed rate does.
fn target_note(c: &Choices, on: bool) -> String {
    let times = u32::from(c.framegen_times.clamp(2, 4));
    match share_rate_ms(&c.target_fps, times) {
        Some(ms) if on => tf("launcher.target.note", &[&format!("{:.0}", 1000.0 / ms.parse::<f64>().unwrap_or(1000.0))]),
        _ if on => "fps".to_owned(),
        _ => t("launcher.target.needs").to_owned(),
    }
}


/// A text box's frame in `at`, for the box of place `n` in [`EDITS`] (the
/// game's place, the launch overrides, the target frame rate). The page
/// draws the box's own text in it, so that a picture and a row scrolled
/// half out of sight show it; where the whole frame is to be seen the real
/// control stands over it ([`State::edits`], `place_edits`), and a click on
/// the frame gives it the keys.
pub(super) fn field(ui: &mut Ui, s: &State, n: usize, at: Rect, on: bool, view: Rect) {
    if !ui.visible(at[1], at[3]) {
        return;
    }
    ui.c.round_argb(at, 8, with_alpha(FIELD, 1.0));
    ui.c.stroke_round_argb(at, 8, 1.0, if on { 0x34ffffff } else { 0x18ffffff });
    let inner = [at[0] + 12, at[1] + (at[3] - 20) / 2, at[2] - 24, 20];
    let text = match n {
        0 => &s.choices.exe,
        1 => &s.choices.extra,
        _ => &s.choices.target_fps,
    };
    let (shown, ink) = if text.is_empty() { (edit_hint(EDITS[n]), FAINT) } else { (text.as_str(), if on { INK } else { FAINT }) };
    ui.c.text(shown, inner, EDIT_SIZE, 400, ink, DT_SINGLELINE);
    if on {
        ui.hit(at, Own::Field(EDITS[n]));
        // (The control only where its whole frame shows: it cannot be cut.)
        if at[1] >= view[1] && at[1] + at[3] <= view[1] + view[3] {
            let mut edits = s.edits.get();
            edits[n] = Some(inner);
            s.edits.set(edits);
        }
    }
}

/// A row's full help: the text, and what else there is to know of it (what
/// it needs, where the game's own menu has it, the setting's name), each a
/// name and a value.
struct Detail {
    help: String,
    help_h: i32,
    more: Vec<(&'static str, String, u32)>,
    h: i32,
}

impl Detail {
    fn of(ui: &Ui, s: &State, what: What, cmac: bool, w: i32) -> Detail {
        let mut help = help_text(what, cmac);
        // What the next start passes, with the launch overrides
        // (2026-12-07, plan UI-11: it stood under Play's help).
        if what == What::Overrides {
            let passed = passes(&s.choices);
            if !passed.is_empty() {
                help = format!("{help}\n\n{passed}");
            }
        }
        let help_h = ui.c.text_height(&help, w - 40, 13, 400);
        let more = more(s, what, cmac);
        let h = 2 + help_h + if more.is_empty() { 0 } else { 10 + 22 * more.len() as i32 } + 16;
        Detail { help, help_h, more, h }
    }

    fn draw(&self, ui: &mut Ui, x: i32, y: i32, w: i32) {
        ui.c.text(&self.help, [x, y + 2, w - 40, self.help_h], 13, 400, SUBTEXT, DT_WORDBREAK);
        let mut at = y + 2 + self.help_h + 10;
        for (name, value, ink) in &self.more {
            ui.c.text(name, [x, at, 176, 20], 12, 600, DIM, LINE);
            ui.c.text(value, [x + 184, at, w - 224, 20], 13, 600, *ink, LINE);
            at += 22;
        }
    }
}

/// What else there is to know of a row, under its full help (the
/// inspector's lines beside the rows until 2026-12-10).
fn more(s: &State, what: What, cmac: bool) -> Vec<(&'static str, String, u32)> {
    let c = &s.choices;
    let mut more: Vec<(&'static str, String, u32)> = Vec::new();
    let shared = (t("launcher.meta.in_game_sync"), t("launcher.meta.shared_f1").to_owned(), ROSE);
    let series_x = (t("launcher.meta.requires"), t("launcher.meta.series_x").to_owned(), AMBER);
    match what {
        // (Cmac's frame generation row too, 2026-12-08.)
        What::Fsr | What::FsrVersion | What::Framegen | What::FramegenLevel => {
            more.push(if c.series_s { series_x } else { shared });
            if what == What::FsrVersion && c.maker == Maker::NvidiaRtx {
                let (ready, _, lacking) = dlss_files();
                let state = if ready { t("launcher.dlss.in_place").to_owned() } else { tf("launcher.dlss.missing", &[&lacking.join(", ")]) };
                more.push((t("launcher.meta.dlss_files"), state, if ready { TEAL } else { AMBER }));
            }
        }
        // (Reflex and AMD Anti-Lag 2 are in the F1 menu too, 2026-12-08 and 2026-12-10.)
        // (DLSS 5 and the optional components' rows too, 2026-12-19: F1's
        // Upscaling start rows.)
        What::Cap | What::AntiLag | What::Reflex | What::Neural | What::XessFg | What::FgBackend | What::MfgUnlocker | What::Int8 => more.push(shared),
        // (DLSS 5's eight controls too, 2026-12-22: F1's live rows.)
        row if super::neural_row(row).is_some() => more.push(shared),
        What::FramegenTimes | What::FramegenTarget => {
            more.push(if c.series_s { series_x } else { (t("launcher.meta.requires"), t("launcher.meta.needs_fg").to_owned(), SUBTEXT) });
        }
        // The folder Import a save copies from, while it is on (2026-12-12).
        What::ImportSave if c.import_save => more.push((t("launcher.meta.folder"), c.import_from.clone(), TEAL)),
        What::DlssFiles => {
            let (_, dir, _) = dlss_files();
            let folder = dir.file_name().map_or_else(|| "dlss".to_owned(), |n| n.to_string_lossy().into_owned());
            more.push((t("launcher.meta.folder"), tf("launcher.dlss.beside", &[&folder]), SUBTEXT));
        }
        // (Restore defaults where cmac plays: no renderer mode, which is
        // Mudskipper's engine's, 2026-12-08.)
        What::Defaults if cmac => {}
        What::Fast | What::Stream | What::Soft | What::GpuOpt | What::Safe | What::Defaults => {
            let mode = if c.safe() { (t("launcher.value.safe"), AMBER) } else { (t("launcher.value.fast"), TEAL) };
            more.push((t("launcher.meta.renderer_mode"), mode.0.to_owned(), mode.1));
            // An NVIDIA RTX card runs the title's graphics memory on its twin,
            // which the Fast settings tear: they are left out there
            // (`Choices::fast_in_effect`).
            if what == What::Fast && c.maker == Maker::NvidiaRtx {
                more.push((t("launcher.meta.this_card"), t("launcher.meta.not_on_nvidia").to_owned(), AMBER));
            }
            if what == What::GpuOpt && c.gpu_opt && !matches!(s.cache, CacheHealth::Warm(_)) {
                more.push((t("launcher.meta.cache"), t("launcher.meta.needs_warm").to_owned(), AMBER));
            }
        }
        What::Browse | What::Prepare | What::CompileFirst | What::Shaders | What::Warm | What::WarmAll => {
            let found = Path::new(&c.exe).is_file();
            more.push((
                t("launcher.meta.game_binary"),
                t(if found { "launcher.meta.located" } else { "launcher.meta.not_selected" }).to_owned(),
                if found { TEAL } else { AMBER },
            ));
            // (The shader cache's lines are Mudskipper's engine's: where cmac
            // plays its pipelines are its own, 2026-12-08.)
            match s.cache {
                _ if cmac => {}
                CacheHealth::Checking => more.push((t("launcher.meta.shaders"), t("launcher.meta.checking").to_owned(), SUBTEXT)),
                CacheHealth::Cold => {
                    more.push((t("launcher.meta.shaders"), t("launcher.meta.not_translated").to_owned(), AMBER));
                    more.push((t("launcher.meta.used_pipelines"), t("launcher.meta.none_recorded").to_owned(), DIM));
                }
                CacheHealth::NeedsWork(counts) | CacheHealth::Warm(counts) => {
                    let shaders = if counts.shaders_fresh {
                        (tf("launcher.meta.up_to_date_n", &[&fmt_num(counts.shaders_count)]), TEAL)
                    } else if counts.shaders_any {
                        (t("launcher.meta.rebuild").to_owned(), AMBER)
                    } else {
                        (t("launcher.meta.not_translated").to_owned(), AMBER)
                    };
                    more.push((t("launcher.meta.shaders"), shaders.0, shaders.1));
                    let pipelines = if counts.used_total == 0 {
                        (t("launcher.meta.none_yet").to_owned(), DIM)
                    } else if counts.used_missing > 0 {
                        (tf("launcher.meta.to_warm", &[&fmt_num(counts.used_missing), &fmt_num(counts.used_total)]), AMBER)
                    } else {
                        (tf("launcher.meta.warm_n", &[&fmt_num(counts.used_total), &fmt_num(counts.used_total)]), TEAL)
                    };
                    more.push((t("launcher.meta.used_pipelines"), pipelines.0, pipelines.1));
                }
            }
        }
        _ => {}
    }
    // The setting's own name, for who writes launch overrides.
    if let Some(name) = advanced(what, cmac) {
        more.push((t("launcher.meta.advanced"), name.to_owned(), SUBTEXT));
    }
    more
}


#[cfg(test)]
mod tests {
    use super::*;

    fn rows(tab: Tab, c: &Choices) -> Vec<What> {
        let cmac = true;
        items(tab, c, cmac).into_iter().filter_map(|item| if let Item::Row(what) = item { Some(what) } else { None }).collect()
    }

    /// Each card and engine has its own rows, and none that means nothing
    /// there: Reflex and the DLSS files on an NVIDIA RTX card alone, Anti-Lag
    /// 2 on an AMD card, Mudskipper's renderer and shader cache only where
    /// its engine plays (on no card since 2026-12-22: an AMD card plays cmac,
    /// one engine for both makers).
    #[test]
    fn each_card_and_engine_has_its_own_rows() {
        let nvidia = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        let amd = Choices { maker: Maker::Amd, ray_tracing: false, ..Choices::default() };
        let other = Choices { maker: Maker::Other, ..Choices::default() };

        let g = rows(Tab::Graphics, &nvidia);
        assert!(g.contains(&What::Reflex) && g.contains(&What::FramegenLevel));
        assert!(!g.contains(&What::AntiLag) && !g.contains(&What::Framegen) && !g.contains(&What::FramegenTarget));
        // 2026-12-22. An AMD card: cmac's rows, with Anti-Lag 2 and no Reflex or DLSS 5.
        let g = rows(Tab::Graphics, &amd);
        assert!(g.contains(&What::AntiLag) && g.contains(&What::FramegenLevel));
        assert!(!g.contains(&What::Framegen) && !g.contains(&What::FramegenTimes) && !g.contains(&What::FramegenTarget));
        assert!(!g.contains(&What::Reflex) && !g.contains(&What::Neural));
        let g = rows(Tab::Graphics, &other);
        assert!(!g.contains(&What::Reflex) && !g.contains(&What::AntiLag), "neither maker's own on another card");
        for c in [&nvidia, &amd, &other] {
            assert!(rows(Tab::Graphics, c).contains(&What::Sharpen), "{:?}", c.maker);
        }
        for c in [&nvidia, &amd, &other] {
            let g = rows(Tab::Graphics, c);
            for what in [What::Fsr, What::FsrVersion, What::Cap, What::Output, What::Console, What::Borderless, What::RayTracing, What::MediumGraphics] {
                assert!(g.contains(&what), "{:?}: {what:?}", c.maker);
            }
        }

        // The sort of ray tracing: where Mudskipper played, just under Ray
        // tracing and only while it was on; never where cmac plays.
        // (2026-12-22: no card plays Mudskipper's engine now; one engine for both makers.)
        for c in [&nvidia, &amd, &other] {
            for (ray_tracing, rt_level) in [(true, 3), (false, 0)] {
                let c = Choices { ray_tracing, rt_level, ..(*c).clone() };
                assert!(!rows(Tab::Graphics, &c).contains(&What::RtParts), "{:?}", c.maker);
            }
        }

        // Advanced.
        // (Mudskipper's renderer, shader cache and warm-up rows were an AMD card's.)
        // (2026-12-22: no card plays Mudskipper's engine now; one engine for both makers.)
        let p = rows(Tab::Performance, &amd);
        assert!(!p.contains(&What::Shaders) && !p.contains(&What::Prepare) && !p.contains(&What::Fast));
        assert!(!p.contains(&What::DlssFiles), "no DLSS files on an AMD card");
        let p = rows(Tab::Performance, &nvidia);
        assert!(p.contains(&What::CompileFirst) && p.contains(&What::DlssFiles) && p.contains(&What::Overrides));
        // (The performance overlay sits with the display's rows since
        // 2026-12-19, as vodka 0.8.1's Display > Overlays has it.)
        assert!(!p.contains(&What::PerfOverlay) && rows(Tab::Graphics, &nvidia).contains(&What::PerfOverlay));
        assert!(!p.contains(&What::Shaders) && !p.contains(&What::Prepare) && !p.contains(&What::Fast));
        assert!(!rows(Tab::Performance, &other).contains(&What::DlssFiles));
        for c in [&nvidia, &amd, &other] {
            assert_eq!(rows(Tab::Tools, c), [What::ThemeTune]);
            assert!(rows(Tab::Console, c).is_empty());
        }
    }

    /// Every row has a control of its kind, and each row stands once.
    #[test]
    fn every_row_stands_once_and_has_a_kind() {
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            for ray_tracing in [false, true] {
                let c = Choices { maker, ray_tracing, ..Choices::default() };
                let mut seen = Vec::new();
                for tab in Tab::ALL {
                    for what in rows(tab, &c) {
                        assert!(!seen.contains(&what), "{maker:?}: {what:?} twice");
                        seen.push(what);
                        match kind_of(what) {
                            Kind::Step => assert!(!values(what, &c).0.is_empty(), "{what:?} has no choices"),
                            Kind::Switch => assert!(switch_of(what, &mut c.clone()).is_some(), "{what:?} has no switch"),
                            Kind::Field | Kind::Button | Kind::Path | Kind::Overrides => {}
                        }
                    }
                }
            }
        }
    }

    /// The groups open and close by themselves, the profile menu closes on
    /// any other action, a shortcut to a sub-tab opens its group, and
    /// Reset all puts back the defaults while keeping the game's place and
    /// what else Extra holds.
    #[test]
    fn groups_open_and_reset_puts_back_the_defaults() {
        LOOK.with_borrow_mut(|l| *l = Look::default());
        assert!(page_act(Action::Open(Group::Quality)) && page_act(Action::Open(Group::Game)));
        assert_eq!(LOOK.with_borrow(|l| l.open), Group::Quality.bit() | Group::Game.bit());
        assert!(page_act(Action::Open(Group::Quality)));
        assert_eq!(LOOK.with_borrow(|l| l.open), Group::Game.bit());
        // (The search's places, 2026-12-22: every one is found by its own
        // name, the Settings page is not among them, and nothing typed or
        // nothing like it finds none.)
        for (name, _, hit) in places() {
            assert!(hit != Hit::Own(Own::Nav(Page::Settings)) && places_found(name).iter().any(|found| found.2 == hit), "{name}");
        }
        assert!(places_found("").is_empty() && places_found("  ").is_empty() && places_found("qqqq zzzz").is_empty());
        assert!(places().len() >= 10 && places_found("a").len() <= 6);
        assert!(page_act(Action::Menu) && LOOK.with_borrow(|l| l.menu));
        assert!(!page_act(Action::Create) && !LOOK.with_borrow(|l| l.menu));
        typed("  vsync ");
        assert_eq!(LOOK.with_borrow(|l| l.query.clone()), "vsync");
        typed("");

        let mut c = Choices { maker: Maker::NvidiaRtx, exe: "x.exe".into(), extra: "MUD_KEEP=1".into(), ..Choices::default() };
        let d = catalog::defaults(&c);
        catalog::set(Id::Row(What::Borderless), 0, &mut c);
        catalog::set(Id::Key("CMAC_VSYNC"), 1, &mut c);
        catalog::set(Id::Ini("water_reflection_quality"), 1, &mut c);
        assert!(changed(Id::Row(What::Borderless), &c, &d) && changed(Id::Key("CMAC_VSYNC"), &c, &d));
        let mut quality = c.clone();
        reset(&mut quality, Some(Group::Display)).unwrap();
        assert!(!changed(Id::Row(What::Borderless), &quality, &d) && !changed(Id::Key("CMAC_VSYNC"), &quality, &d));
        assert!(changed(Id::Ini("water_reflection_quality"), &quality, &d), "another group's stays");
        // (The launcher's own behaviours are files of the PC: not reset
        // here, Launcher's group is left alone.)
        reset(&mut quality, Some(Group::Experimental)).unwrap();
        assert!(!changed(Id::Ini("water_reflection_quality"), &quality, &d));
        // Ray Reconstruction turned off by its one click comes back with its group, and
        // the click shows no change then (2026-12-23).
        let mut rays = Choices { exe: "x.exe".into(), ..Choices::default().for_maker(Maker::NvidiaRtx) };
        let d = catalog::defaults(&rays);
        let once = Id::Mine(Mine::BeerRr);
        assert!(!changed(once, &rays, &d));
        catalog::set(once, 0, &mut rays);
        assert!(changed(once, &rays, &d));
        reset(&mut rays, Some(Group::Upscaling)).unwrap();
        assert!(!changed(once, &rays, &d) && rays.before_beer.is_empty(), "{}", rays.extra);
        assert_eq!(quality.exe, "x.exe");
        assert!(quality.extra.contains("MUD_KEEP=1") && !quality.extra.contains("ini.water_reflection_quality"), "{}", quality.extra);
    }
}
