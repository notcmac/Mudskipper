//! The Settings page. Since 2026-12-18 (the launcher revamp) it follows
//! vodka's Settings page (launcher/src/pages/settings.ts and settings/*,
//! skuza-oss/vodka, GPL-3.0-or-later): a search over every setting, the
//! settings changed from their defaults with a way back for one, a group or
//! all, the presets and profiles in one slim row, and an approximate video
//! memory bar from the launcher's own budget (`memory.rs`). Ctrl+F, Ctrl+K
//! or / go to the search; Esc clears it.
//!
//! 2026-12-23, the owner: "let's just do what Vodka does, make it easier for
//! people to kind of skim through settings", with the explanation "on the
//! right hand side of the screen", everything "pushed up really far", no
//! title and a small search box over the video memory. So one topic is open
//! at a time ([`Tab`]), its settings one compact line each under headings
//! (`catalog::heading`), and what the one under the mouse or the keys does
//! stands on the right in full ([`about`]). (Until then: groups that opened
//! and closed down one page, each setting with its text under it.)
//!
//! Every card and engine has its own rows ([`catalog::entries`]): none
//! that means nothing there.

use std::cell::RefCell;
use std::path::Path;
use std::sync::atomic::Ordering;

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Foundation::{HWND, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{DT_RIGHT, DT_SINGLELINE, DT_WORDBREAK};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_OEM_2, VK_RETURN};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetDlgItem, SendMessageW};

use super::canvas::Face;
use super::kit::{self, AMBER, BUTTON_H, Button, CHOICE_H, DIM, FAINT, FIELD, Hit, INK, Icon, LINE, NIGHT, ORANGE, PAGE_MS, ROSE, ROSE_BRIGHT, Rect, SUBTEXT, SWITCH_H, SWITCH_W, TEAL, Tone, Ui, centred, mix, with_alpha};
use super::profiles::{self, Action, own};
use super::super::choices::{Choices, Maker, share_rate_ms};
use super::super::{BUSY, CacheHealth, fmt_num};
use super::{EDIT_SIZE, EDITS, Own, Page, SEARCH, State, Tab, What, advanced, again, controls, dlss_files, edit_hint, help_text, hub, lang, passes, set_text, switch_of, switch_page, usable, with};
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

/// The groups a tab shows, top down.
fn groups_of(tab: Tab) -> &'static [Group] {
    match tab {
        Tab::Upscaling => &[Group::Upscaling],
        Tab::Quality => &[Group::Quality],
        Tab::Display => &[Group::Display],
        Tab::Controller => &[Group::Controller],
        Tab::Game => &[Group::Game],
        Tab::Launcher => &[Group::Launcher],
        // ("Adaptive Engine" and "Tune my PC" first on the tab, 2026-12-23.)
        Tab::Advanced => &[Group::Adaptive, Group::Advanced, Group::Experimental],
        // (Custom's own menu: one list, by its own sections, from whichever group,
        // [`catalog::custom_place`]; these for the search's tab names.)
        Tab::Graphics => &[Group::Display, Group::Upscaling, Group::Quality],
    }
}

/// What the page shows (2026-12-24, the owner: "all of the profiles should match there
/// respective console and not have any other option settings in the settings page, setting
/// should only appear once the Custom mode is selected ... if you click advanced it gives you
/// access to all the setting options").
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum View {
    /// A preset in use: what it is, and no graphics setting but the screen's.
    Preset(usize),
    /// Custom: the settings a game's own graphics menu has.
    Custom,
    /// Custom with Advanced: every setting there is, as the page had them all until then.
    Advanced,
}

/// The page's view for the settings `c`.
pub(super) fn view_of(c: &Choices) -> View {
    match profiles::preset_in_use(c) {
        Some(n) => View::Preset(n),
        None if LOOK.with_borrow(|l| l.advanced) => View::Advanced,
        None => View::Custom,
    }
}

/// The tabs a view has, in their order.
fn tabs_of(view: View) -> &'static [Tab] {
    match view {
        View::Preset(_) => &[Tab::Display, Tab::Game, Tab::Controller, Tab::Launcher],
        View::Custom => &[Tab::Graphics, Tab::Game, Tab::Controller, Tab::Launcher],
        View::Advanced => &Tab::ALL,
    }
}

/// The tab `tab` opens in `view`: itself where the view has it, else the view's first.
fn tab_in(view: View, tab: Tab) -> Tab {
    let tabs = tabs_of(view);
    if tabs.contains(&tab) { tab } else { tabs[0] }
}

/// Whether the view shows the setting `e`: the settings that are no graphics settings in
/// every view; in a preset only the screen's besides (its graphics are its console's), in
/// Custom its own menu's.
pub(super) fn shows(view: View, e: &Entry) -> bool {
    let not_graphics = catalog::NOT_GRAPHICS.contains(&e.group);
    match view {
        View::Preset(_) => not_graphics || catalog::PRESET_SHOWS.contains(&e.id),
        View::Custom => not_graphics || catalog::custom_place(e.id).is_some(),
        View::Advanced => true,
    }
}

/// The settings the view `view` shows for `c` ([`shows`]), each under the group it stands
/// under there: in a preset the frame cap and the rows the player sets in it stand with the
/// screen's (2026-12-24: the cap is the player's, which no preset sets; their own groups,
/// Upscaling and Quality, are no preset's tab).
fn entries_in(view: View, c: &Choices) -> Vec<Entry> {
    catalog::entries(c, true)
        .into_iter()
        .filter(|e| shows(view, e))
        .map(|mut e| {
            if matches!(view, View::Preset(_)) && (e.id == Id::Row(What::Cap) || catalog::PRESET_PLAYS.contains(&e.id)) {
                e.group = Group::Display;
            }
            e
        })
        .collect()
}

/// The settings the preset shown puts in, where one is (2026-12-24): what the rows the player
/// sets in it (`catalog::PRESET_PLAYS`) rest at there, for its Reset and its changed ones.
fn preset_rest(view: View, c: &Choices) -> Option<Choices> {
    let View::Preset(n) = view else { return None };
    let mut p = c.clone();
    profiles::preset(&mut p, n);
    Some(p)
}

/// What `id` rests at in `view`: a player's row of a preset at the preset's own (`rest`), every
/// other at this PC's default (`d`).
fn rest_of<'a>(id: Id, d: &'a Choices, rest: Option<&'a Choices>) -> &'a Choices {
    match rest {
        Some(p) if catalog::PRESET_PLAYS.contains(&id) => p,
        _ => d,
    }
}

/// Custom's own menu again the next time Custom is shown, not Advanced's every setting
/// (2026-12-24: a preset was picked).
pub(super) fn advanced_off() {
    LOOK.with_borrow_mut(|l| l.advanced = false);
}

/// The page with Advanced on or off, as the pictures show it.
#[cfg(test)]
pub(super) fn advanced_as(on: bool) {
    LOOK.with_borrow_mut(|l| l.advanced = on);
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

/// The tabs' change's key: 0.0 as another opens, 1.0 once it is in place.
pub(super) fn tab_key() -> u64 {
    kit::key("settings.tab", 0)
}

/// The settings' scroll view, and the explanation's.
pub(super) const ROWS: &str = "settings.rows";
const ABOUT: &str = "settings.about";

/// What the page holds besides the choices: the search, the "changed"
/// filter, the profile menu and the setting explained (per thread: the tests
/// draw on threads of their own).
#[derive(Default)]
struct Look {
    query: String,
    changed_only: bool,
    menu: bool,
    /// The setting last under the mouse or the keys: it stays explained until
    /// another is.
    at: Option<Id>,
    /// Every output size is shown under Output resolution (2026-12-23: all of
    /// them stood there always, which hid the rest of the tab's settings).
    sizes: bool,
    /// Every setting there is shown in Custom, not its own menu alone (2026-12-24).
    advanced: bool,
}

thread_local! {
    static LOOK: RefCell<Look> = RefCell::new(Look::default());
}

/// The search's text as typed (`EN_CHANGE` of [`SEARCH`]).
pub(super) fn typed(text: &str) {
    let text = text.trim().to_owned();
    let changed = LOOK.with_borrow_mut(|l| std::mem::replace(&mut l.query, text.clone()) != text);
    if changed {
        kit::scroll_to(ROWS, 0);
    }
}

/// The whole of a tab to be seen: the search emptied, the filter off and the
/// profile menu away.
pub(super) fn whole(window: HWND) {
    let searched = LOOK.with_borrow_mut(|l| {
        (l.changed_only, l.menu) = (false, false);
        !l.query.is_empty()
    });
    if searched {
        set_text(window, SEARCH, "");
        typed("");
    }
}

/// The profile menu put away; false where it was not open.
pub(super) fn menu_away() -> bool {
    LOOK.with_borrow_mut(|l| std::mem::take(&mut l.menu))
}

/// The page's own actions, which change only what it shows: done here,
/// `true`; else the menu closes and `false` (the action is the profiles').
pub(super) fn page_act(a: Action) -> bool {
    LOOK.with_borrow_mut(|l| match a {
        Action::Changed => {
            l.changed_only = !l.changed_only;
            kit::scroll_to(ROWS, 0);
            true
        }
        Action::Sizes => {
            l.sizes = !l.sizes;
            true
        }
        Action::Advanced => {
            l.advanced = !l.advanced;
            kit::scroll_to(ROWS, 0);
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
            if !settings {
                switch_page(window, Page::Settings);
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
            if menu_away() {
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
    // (A group's Reset puts back the settings the page shows under it alone, those it counts:
    // in a preset not the console row and the screen's others it hides, in Custom not what was
    // set in Advanced. 2026-12-24.)
    // (In a preset the rows the player sets in it go back to the preset's own, 2026-12-24.)
    let rest = group.and_then(|_| preset_rest(view_of(c), c));
    let all = match group {
        Some(_) => entries_in(view_of(c), c),
        None => catalog::entries(c, cmac),
    };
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
                catalog::set(id, catalog::default_of(id, rest_of(id, &d, rest.as_ref())), c);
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
    all.push((t(Page::Console.name()), Icon::Terminal, Hit::Own(Own::Nav(Page::Console))));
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

/// How far under the top bar the page begins, and the room between its two
/// columns.
const TOP: i32 = 14;
const GAP: i32 = 30;
/// A setting's one line.
const ROW_H: i32 = 44;

/// The page. On the left the tabs, the presets and profiles, then the open
/// tab's settings, scrolled; on the right the search, the video memory, what
/// the setting under the mouse or the keys does, and the settings changed. A
/// search and the "changed" filter look through every tab.
pub(super) fn draw(ui: &mut Ui, area: Rect, s: &State) {
    let [x, y, w, h] = [area[0] + kit::PAGE_PAD, area[1] + TOP, area[2] - 2 * kit::PAGE_PAD, area[3] - TOP];
    let side_w = if w >= 1000 { 340 } else { 300 };
    let (left_w, side_x) = (w - side_w - GAP, x + w - side_w);
    let came = ui.anim(tab_key(), 1.0, PAGE_MS);
    let drop = ((1.0 - came) * 10.0).round() as i32;

    let c = &s.choices;
    let cmac = true;
    let enabled = !BUSY.load(Ordering::Acquire);
    let d = catalog::defaults(c);
    // (A view's own settings alone, for the search and the "changed" filter too.)
    let shown_as = view_of(c);
    let tab = tab_in(shown_as, s.tab);
    let all: Vec<Entry> = entries_in(shown_as, c);
    // (In a preset the rows the player sets in it are changed from the preset's own, 2026-12-24.)
    let rest = preset_rest(shown_as, c);
    let differs: Vec<bool> = all.iter().map(|e| changed(e.id, c, rest_of(e.id, &d, rest.as_ref()))).collect();
    let n_changed = differs.iter().filter(|&&b| b).count();
    let (query, changed_only, menu, was) = LOOK.with_borrow(|l| (l.query.clone(), l.changed_only && n_changed > 0, l.menu, l.at));
    let terms = catalog::terms(&query);
    let filtering = changed_only || !terms.is_empty();
    let shown = |n: usize, e: &Entry| (!changed_only || differs[n]) && (terms.is_empty() || catalog::matches(&catalog::haystack(e, c), &terms));

    // The left column's head: the preset picker, then the tabs (Advanced with them), then the
    // profile in use (2026-12-24, the owner: "all of those tabs to be below the preset options").
    let (more, bar_h) = profiles::bar(ui, c, [x, y, left_w], enabled);
    let tabs_y = y + bar_h + 12;
    tabs(ui, [x, tabs_y, left_w], (!filtering).then_some(tab), shown_as);
    let tools_y = tabs_y + 48;
    profiles::tools(ui, c, [x, tools_y, left_w], enabled);

    // The settings.
    let list_y = tools_y + profiles::TOOLS_H + 6;
    let view = [x - 12, list_y, left_w + 28, y + h - list_y];
    let top = ui.scroll_begin(ROWS, view);
    let mut at = top + drop;
    // A preset: what it is, and the way to change its settings (Custom).
    if let View::Preset(n) = shown_as
        && !filtering
    {
        let title = tf("launcher.preset.note.title", &[&t(profiles::CHOICES[n]), &profiles::about(n)]);
        at += ui.notice([x, at + 4, left_w], Tone::Accent, &title, t("launcher.preset.note.text")) + 14;
    }
    // The search goes to the launcher's other pages and the profile's
    // actions too (2026-12-22): they stand first, each a button.
    let places = if terms.is_empty() { Vec::new() } else { places_found(&query) };
    let mut any = !places.is_empty();
    if any {
        at += 4 + ui.section(x, at, left_w, t("launcher.search.goto"));
        let mut bx = x;
        for (name, icon, hit) in places {
            let button = Button::secondary(name).icon(icon);
            let bw = ui.button_w(&button);
            if bx > x && bx + bw > x + left_w {
                bx = x;
                at += BUTTON_H + 8;
            }
            if ui.visible(at, BUTTON_H) {
                ui.button([bx, at, bw, BUTTON_H], &button, hit);
            }
            bx += bw + 8;
        }
        at += BUTTON_H + 12;
    }
    let groups = if filtering { &Group::ALL[..] } else { groups_of(tab) };
    // Custom's own menu: one list, in its own order and under its own headings.
    let menu_tab = tab == Tab::Graphics && !filtering;
    // (A preset's screen rows and the player's rows in it under Custom's own headings: the
    // output, the upscaler, frame generation, ray tracing. 2026-12-24.)
    let menu_places = menu_tab || matches!(shown_as, View::Preset(_));
    let place = |e: &Entry| -> (u8, &'static str) {
        match catalog::custom_place(e.id) {
            Some(((section, _), name)) if menu_places => (section, name),
            _ => catalog::heading(e),
        }
    };
    let lists: Vec<(Group, Vec<(usize, &Entry)>)> = if menu_tab {
        let mut found: Vec<(usize, &Entry)> = all.iter().enumerate().filter(|(n, e)| catalog::custom_place(e.id).is_some() && shown(*n, e)).collect();
        found.sort_by_key(|(_, e)| catalog::custom_place(e.id).map(|(at, _)| at));
        vec![(Group::Display, found)]
    } else {
        groups
            .iter()
            .map(|&group| {
                let mut found: Vec<(usize, &Entry)> = all.iter().enumerate().filter(|(n, e)| e.group == group && shown(*n, e)).collect();
                // (Those under one heading together, else in their order.)
                found.sort_by_key(|(_, e)| place(e).0);
                (group, found)
            })
            .collect()
    };
    let lists: Vec<_> = lists.into_iter().filter(|(_, found)| !found.is_empty()).collect();
    any |= !lists.is_empty();
    // The setting explained: the one under the mouse, else the last, else the
    // first there is. (The one the keys are on is known once it is drawn.)
    let ids: Vec<Id> = lists.iter().flat_map(|(_, found)| found.iter().map(|(_, e)| e.id)).collect();
    let by_keys = controls::focused().is_some();
    let mut now = ids.iter().find(|&&id| !by_keys && ui.over(row_key(id))).or_else(|| ids.iter().find(|&&id| was == Some(id))).or(ids.first()).copied();
    // Every line drawn, for the one the keys are on.
    let mut lines: Vec<(Id, Rect)> = Vec::new();
    for (group, found) in lists {
        let n_group = all.iter().zip(&differs).filter(|(e, differs)| e.group == group && **differs).count();
        let mut under = None;
        for (n, e) in found {
            // (Found by a search or the filter: under their tab's name.)
            let (place, name) = if filtering { (0, group.name()) } else { place(e) };
            if under != Some(place) {
                // (Custom's menu mixes groups: no group's "back" on its headings.)
                let back = (under.is_none() && !menu_tab).then_some((group, n_group));
                at += heading(ui, [x, at, left_w], t(name), back, enabled);
                if group == Group::Experimental && !filtering && under.is_none() {
                    let words = "First the engine's new pieces, one by one; then settings of the game itself that nobody has tested: some may look wrong or stop the game. Each can be changed back in the in-game menu (F1).";
                    at += ui.notice([x, at + 2, left_w], Tone::Warn, "", words) + 10;
                }
                under = Some(place);
            }
            let row_h = entry(ui, s, e.id, cmac, [x, at, left_w], view, Stands { differs: differs[n], enabled, explained: now == Some(e.id) });
            lines.push((e.id, [x - 8, at, left_w + 16, row_h]));
            at += row_h;
        }
        if group == Group::Advanced && !filtering {
            at += tools(ui, [x, at + 12, left_w], cmac, enabled) + 12;
        }
        at += 10;
    }
    if !any {
        ui.empty([x, at + 8, left_w, 180], Icon::Info, t("look.sheet.find_none"), &query);
        at += 200;
    }
    ui.scroll_end(at - top + 20);
    ui.sheet(view, NIGHT, 1.0 - came);

    let keyed = controls::focused().and_then(|hit| ui.region(hit)).and_then(|[kx, ky, kw, kh]| lines.iter().find(|(_, at)| kit::inside(*at, kx + kw / 2, ky + kh / 2)));
    if let Some(&(id, _)) = keyed
        && now != Some(id)
    {
        now = Some(id);
        // (Its line is lit at the next paint.)
        ui.keep_moving();
    }
    if now != was {
        LOOK.with_borrow_mut(|l| l.at = now);
        kit::scroll_to(ABOUT, 0);
    }

    // The right column.
    search_box(ui, s, [side_x, y, side_w, 34], &query);
    let mut side_y = y + 34 + 10;
    if card_mb(s).is_some() {
        memory_bar(ui, s, [side_x + 12, side_y, side_w - 24]);
        side_y += MEMORY_H + 10;
    }
    // At its foot the settings changed: how many, only them, and every one
    // back; on two rows where one does not hold their words.
    let reset = Button::quiet(t("look.foot.reset_all")).icon(Icon::Refresh).enabled(enabled && n_changed > 0);
    let reset_w = ui.button_w(&reset);
    let label = tf("look.sheet.several", &[&n_changed]);
    let filter = Button::secondary(&label).active(changed_only).enabled(n_changed > 0);
    let foot = y + h - 14 - BUTTON_H;
    let two = ui.button_w(&filter) + 8 + reset_w > side_w;
    let (filter_at, reset_at) = if two {
        ([side_x, foot - BUTTON_H - 6, side_w, BUTTON_H], [side_x, foot, side_w, BUTTON_H])
    } else {
        ([side_x, foot, side_w - reset_w - 8, BUTTON_H], [side_x + side_w - reset_w, foot, reset_w, BUTTON_H])
    };
    ui.button(filter_at, &filter, own(Action::Changed));
    ui.button(reset_at, &reset, own(Action::ResetAll));
    let words = t("launcher.settings.sub");
    let words_h = ui.c.text_height(words, side_w - 8, 12, 400);
    let words_y = filter_at[1] - 10 - words_h;
    ui.c.text(words, [side_x + 4, words_y, side_w - 8, words_h], 12, 400, DIM, DT_WORDBREAK);
    about(ui, s, now.and_then(|id| all.iter().find(|e| e.id == id)), cmac, [side_x, side_y, side_w, words_y - 10 - side_y]);

    if menu {
        profile_menu(ui, area, more, c, enabled);
    }
}

/// The tabs along the page's top, the open one marked by a line that slides
/// under it; none is while a search or the filter looks through them all.
fn tabs(ui: &mut Ui, [x, y, w]: [i32; 3], open: Option<Tab>, view: View) {
    // Advanced at the right in Custom (2026-12-24): lit while every setting is shown.
    let mut room = w;
    if !matches!(view, View::Preset(_)) {
        let advanced = Button::secondary(t("launcher.settings.advanced")).icon(Icon::Settings).active(view == View::Advanced);
        let bw = ui.button_w(&advanced);
        ui.button([x + w - bw, y, bw, BUTTON_H], &advanced, own(Action::Advanced));
        room -= bw + 12;
    }
    let all = tabs_of(view);
    // (As much room about the names as there is, at most 14 a side.)
    let names: i32 = all.iter().map(|tab| ui.c.text_width(t(tab.name()), 14, 600)).sum();
    let pad = ((room - names) / (2 * all.len() as i32)).clamp(4, 14);
    let mut tx = x;
    let mut line = None;
    for &tab in all {
        let name = t(tab.name());
        let name_w = ui.c.text_width(name, 14, 600);
        let at = [tx, y, name_w + 2 * pad, 36];
        let is_open = open == Some(tab);
        let hover = ui.hit(at, Own::SubTab(tab));
        let ink = if is_open { INK } else { mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, hover) & 0x00ff_ffff };
        ui.c.text(name, [tx + pad, y - 1, name_w + 4, 34], 14, 600, ink, LINE);
        if is_open {
            line = Some((tx + pad, name_w));
        }
        tx += at[2];
    }
    ui.hairline(x, y + 37, w);
    if let Some((lx, lw)) = line {
        let ux = ui.anim(kit::key("settings.under", 0), lx as f32, PAGE_MS);
        let uw = ui.anim(kit::key("settings.under", 1), lw as f32, PAGE_MS);
        ui.c.gradient_h_argb([ux.round() as i32, y + 35, uw.round() as i32, 3], 1, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
    }
}

/// A heading over the settings that belong together. On a group's first, at
/// the right, how many of the group's settings are changed and the way back
/// for them. Returns its height.
fn heading(ui: &mut Ui, [x, y, w]: [i32; 3], name: &str, group: Option<(Group, usize)>, enabled: bool) -> i32 {
    let h = ui.section(x, y, w, name);
    if let Some((group, n)) = group.filter(|&(_, n)| n > 0)
        && ui.visible(y, h)
    {
        let back = Button::link(t("look.foot.reset")).enabled(enabled);
        let back_w = ui.button_w(&back);
        ui.button([x + w - back_w, y + 7, back_w, 24], &back, own(Action::ResetGroup(group)));
        let word = tf("look.sheet.several", &[&n]);
        ui.tag(x + w - back_w - 10 - ui.tag_w(&word), y + 9, &word, Tone::Accent);
    }
    h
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

/// The page as the pictures show it: the search, the "changed" filter, the
/// profile menu and the setting explained.
#[cfg(test)]
pub(super) fn look_as(query: &str, changed_only: bool, menu: bool, at: Option<Id>) {
    LOOK.with_borrow_mut(|l| *l = Look { query: query.to_owned(), changed_only, menu, at, sizes: at == Some(Id::Row(What::Output)), advanced: l.advanced });
}

/// The setting explained at the last paint.
#[cfg(test)]
pub(super) fn explained() -> Option<Id> {
    LOOK.with_borrow(|l| l.at)
}

/// Advanced's buttons: the Info page, and (cmac) a fresh
/// pipeline cache. Returns their height.
fn tools(ui: &mut Ui, [x, y, w]: [i32; 3], cmac: bool, enabled: bool) -> i32 {
    if ui.visible(y, BUTTON_H) {
        let r = ui.button_right(x + w, y, &Button::secondary(t("launcher.nav.info")), Own::Hub(hub::Action::Go(Page::Info)));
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

/// The video memory card's height.
const MEMORY_H: i32 = 62;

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
    ui.card([x - 12, y, w + 24, MEMORY_H]);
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
        // (The figure over the bar says GB for them all.)
        let word = format!("{name} {}", gb(*mb).trim_end_matches(" GB"));
        let ww = ui.c.text_width(&word, 11, 400);
        if lx + 9 + ww > x + w {
            break;
        }
        ui.c.circle_f(lx as f32 + 3.0, (y + 49) as f32, 3.0, *argb);
        ui.c.text(&word, [lx + 9, y + 41, ww + 4, 16], 11, 400, SUBTEXT, LINE);
        lx += ww + 9 + 9;
    }
}
/// What a setting's line is drawn by besides the setting.
struct Stands {
    differs: bool,
    enabled: bool,
    /// What it does stands on the right.
    explained: bool,
}

/// The key a setting's line is told by under the mouse.
fn row_key(id: Id) -> u64 {
    match id {
        Id::Row(what) => kit::key("settings.row", what as u64),
        Id::Mine(mine) => kit::key("settings.mine", mine as u64),
        Id::Key(key) => kit::key(key, 1),
        Id::Ini(key) => kit::key(key, 2),
        Id::Start(key) => kit::key(key, 3),
    }
}

/// Whether the setting can be changed now.
fn can_change(s: &State, id: Id, enabled: bool) -> bool {
    let c = &s.choices;
    match id {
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
    }
}

/// Whether its control is a switch.
fn is_switch(id: Id) -> bool {
    matches!(id, Id::Mine(Mine::Minimise | Mine::Remember | Mine::Lazy | Mine::BeerRr | Mine::Adaptive)) || catalog::kind(id) == Kind::Switch
}

/// Whether a switch is on.
fn is_on(id: Id, c: &Choices) -> bool {
    match id {
        Id::Row(what) => switch_of(what, &mut c.clone()).is_some_and(|b| *b),
        _ => catalog::options(id, c).1 == 1,
    }
}

/// One setting's line at `[x, y, w]`: its name, with a dot and a way back to
/// the default where it differs from it, and its control on the right. (The
/// launch overrides' box and the output sizes stand under theirs.) Returns
/// its height.
fn entry(ui: &mut Ui, s: &State, id: Id, cmac: bool, [x, y, w]: [i32; 3], view: Rect, stands: Stands) -> i32 {
    let c = &s.choices;
    let Stands { differs, enabled, explained } = stands;
    let kind = catalog::kind(id);
    let what = if let Id::Row(what) = id { Some(what) } else { None };
    let sized = what == Some(What::Output) && cmac;
    let sizes = (sized && LOOK.with_borrow(|l| l.sizes)).then(|| output_sizes::Panel::of(ui, c, w - 24));
    let below = if kind == Kind::Overrides { 38 + 10 } else { sizes.as_ref().map_or(0, |p| p.h) };
    let total = ROW_H + below;
    if !ui.visible(y, total) {
        return total;
    }

    let on = can_change(s, id, enabled);
    let switch = is_switch(id);
    let (all, chosen) = catalog::options(id, c);
    let labels: Vec<&str> = all.iter().map(String::as_str).collect();
    let side_by_side = kind == Kind::Step && !switch && !labels.is_empty() && labels.len() <= 4 && ui.segmented_w(&labels) <= 300;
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

    // Its ground: lit under the mouse, in the accent while it is explained.
    let lit = ui.hover([x - 8, y, w + 16, total], row_key(id));
    let chosen_now = ui.anim(row_key(id) ^ 0x51ed, if explained { 1.0 } else { 0.0 }, 100);
    ui.c.round_argb([x - 8, y + 1, w + 16, total - 2], 8, with_alpha(0xffffff, 0.045 * lit.max(chosen_now)));
    ui.c.round_argb([x - 8, y + 1, w + 16, total - 2], 8, with_alpha(ROSE, 0.07 * chosen_now));
    ui.c.round_argb([x - 8, y + 10, 3, ROW_H - 20], 1, with_alpha(ROSE, chosen_now));

    let ctl = [x + w - 8 - control_w, y, control_w, ROW_H];
    if differs {
        ui.dot(x + 5, y + ROW_H / 2, Tone::Accent, false);
        // One way back, beside its control.
        const BACK: i32 = 28;
        let at = [ctl[0] - BACK - 8, y + (ROW_H - BACK) / 2, BACK, BACK];
        let hover = if on { ui.hit(at, own(Action::Reset(id))) } else { 0.0 };
        ui.c.round_argb(at, 8, with_alpha(0xffffff, 0.05 + 0.12 * hover));
        ui.icon(Icon::Refresh, at, 12, if on { mix(0xff00_0000 | ROSE, 0xff00_0000 | INK, hover) & 0x00ff_ffff } else { FAINT });
    }
    // (The way back's place is kept: a name is not cut anew as it is changed.)
    let name = catalog::label(id);
    let room = ctl[0] - 44 - x - 16;
    if sized {
        // Its name opens every size there is under it.
        let name_w = ui.c.text_width(name, 14, 600).min(room - 26);
        let at = [x + 8, y + 6, name_w + 38, ROW_H - 12];
        let hover = ui.hit(at, own(Action::Sizes));
        ui.c.round_argb(at, 8, with_alpha(0xffffff, 0.05 + 0.08 * hover));
        ui.icon(if sizes.is_some() { Icon::Up } else { Icon::Down }, [x + 20 + name_w, y, 20, ROW_H], 10, mix(0xff00_0000 | DIM, 0xff00_0000 | INK, hover) & 0x00ff_ffff);
        ui.c.text(name, [x + 16, y, name_w + 2, ROW_H], 14, 600, INK, LINE);
    } else {
        ui.c.text(name, [x + 16, y, room, ROW_H], 14, 600, if on { INK } else { FAINT }, LINE);
    }

    match (what, kind) {
        (Some(what), _) if switch => ui.switch(centred(ctl, SWITCH_W, SWITCH_H), is_on(id, c), on, Own::Toggle(what)),
        (None, _) if switch => ui.switch(centred(ctl, SWITCH_W, SWITCH_H), chosen == 1, on, own(Action::Choose(id, u16::from(chosen == 0)))),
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
            if let Some(note) = &note {
                ui.c.text(note, [ctl[0], y, control_w - 122, ROW_H], 13, 400, if on { DIM } else { FAINT }, LINE | DT_RIGHT);
            }
            field(ui, s, 2, [ctl[0] + control_w - 110, y + (ROW_H - 36) / 2, 110, 36], on, view);
        }
        (Some(what), Kind::Button) => {
            // Amber where it is the thing to do: shaders out of date,
            // pipelines to warm, DLSS files missing.
            let wanted = on
                && match what {
                    What::Shaders => s.cache.needs_shaders(),
                    What::Warm => s.cache.needs_warm(),
                    What::DlssFiles => !dlss_files().0,
                    _ => false,
                };
            let button = if wanted { button.tone(Tone::Warn) } else { button };
            ui.button(centred(ctl, control_w, BUTTON_H), &button.enabled(on), Own::Do(what));
        }
        (None, Kind::Button) => {
            let action = match id {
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
            };
            ui.button(centred(ctl, control_w, BUTTON_H), &button.enabled(on), own(action));
        }
        (_, Kind::Overrides) => field(ui, s, 1, [x + 8, y + ROW_H - 2, w - 16, 38], true, view),
        _ => {}
    }
    if let Some(sizes) = &sizes {
        sizes.draw(ui, c, [x + 16, y + ROW_H + 4, w - 24], on);
    }
    ui.hairline(x + 16, y + total - 1, w - 24);
    total
}

/// What the setting `of` does, in full, in the card at `[x, y, w, h]`: where
/// it stands, its name, its value now, its help, what that value does, and
/// what else there is to know of it. It scrolls where it is longer than the
/// card.
fn about(ui: &mut Ui, s: &State, of: Option<&Entry>, cmac: bool, [x, y, w, h]: Rect) {
    ui.card([x, y, w, h]);
    let Some(e) = of else { return };
    let (c, id) = (&s.choices, e.id);
    let what = if let Id::Row(what) = id { Some(what) } else { None };

    let mut parts: Vec<(String, i32, i32, u32, i32)> = Vec::new();
    let tab = Tab::ALL.into_iter().find(|&tab| groups_of(tab).contains(&e.group)).map_or("", |tab| t(tab.name()));
    let under = t(catalog::heading(e).1);
    parts.push((if tab == under { tab.to_owned() } else { format!("{tab}  \u{b7}  {under}") }, 12, 600, DIM, 6));
    parts.push((catalog::label(id).to_owned(), 18, 700, INK, 4));
    let value = match (what, catalog::kind(id)) {
        // NVIDIA's DLSS files: whether they are in place, and where.
        (Some(What::DlssFiles), _) => {
            let (ready, dir, lacking) = dlss_files();
            if ready { format!("{}\n{}", t("launcher.dlss.in_place"), dir.display()) } else { format!("{}\n{}", tf("launcher.dlss.n_missing", &[&lacking.len()]), lacking.join(", ")) }
        }
        _ if is_switch(id) => t(if is_on(id, c) { "launcher.value.on" } else { "launcher.value.off" }).to_owned(),
        (_, Kind::Step) => {
            let (all, chosen) = catalog::options(id, c);
            all.get(chosen).cloned().unwrap_or_default()
        }
        _ => String::new(),
    };
    parts.push((value, 14, 600, ROSE, 12));
    let mut help = what.map_or_else(|| catalog::help(id).to_owned(), |what| help_text(what, cmac));
    // What the next start passes, with the launch overrides
    // (2026-12-07, plan UI-11: it stood under Play's help).
    if what == Some(What::Overrides) {
        let passed = passes(c);
        if !passed.is_empty() {
            help = format!("{help}\n\n{passed}");
        }
    }
    parts.push((help, 14, 400, SUBTEXT, 12));
    if let Some(why) = catalog::why(id, c) {
        parts.push((why, 13, 600, mix(0xff00_0000 | ROSE, 0xff00_0000 | SUBTEXT, 0.35) & 0x00ff_ffff, 14));
    }
    for (name, value, ink) in what.map(|what| more(s, what, cmac)).unwrap_or_default() {
        parts.push((name.to_owned(), 12, 600, DIM, 1));
        parts.push((value, 13, 600, ink, 10));
    }

    let top = ui.scroll_begin(ABOUT, [x + 2, y + 6, w - 4, h - 12]);
    let (tx, tw) = (x + 18, w - 38);
    let mut at = top + 10;
    for (text, size, weight, ink, gap) in parts.iter().filter(|part| !part.0.is_empty()) {
        let th = ui.c.text_height(text, tw, *size, *weight);
        if ui.visible(at, th) {
            ui.c.text(text, [tx, at, tw, th], *size, *weight, *ink, DT_WORDBREAK);
        }
        at += th + gap;
    }
    ui.scroll_end(at - top);
}

/// The width a stepper takes for the choices `all`: its widest text and
/// its two arrows.
fn stepper_w(ui: &Ui, all: &[String]) -> i32 {
    let widest = all.iter().map(|v| ui.c.text_width(v, 13, 600)).max().unwrap_or(0);
    (widest + 2 * (CHOICE_H - 6) + 36).clamp(200, 300)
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

/// What else there is to know of a row, under its full help.
fn more(s: &State, what: What, cmac: bool) -> Vec<(&'static str, String, u32)> {
    let c = &s.choices;
    let mut more: Vec<(&'static str, String, u32)> = Vec::new();
    let shared = (t("launcher.meta.in_game_sync"), t("launcher.meta.shared_f1").to_owned(), ROSE);
    match what {
        // (Cmac's frame generation row too, 2026-12-08.)
        What::Fsr | What::FsrVersion | What::Framegen | What::FramegenLevel => {
            // (The Series S leaves these rows as they are: no "requires Series X" since 2026-12-24.)
            more.push(shared);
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
            more.push((t("launcher.meta.requires"), t("launcher.meta.needs_fg").to_owned(), SUBTEXT));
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

    /// The rows of the three tabs about the picture.
    fn graphics(c: &Choices) -> Vec<What> {
        [Tab::Upscaling, Tab::Display, Tab::Quality].into_iter().flat_map(|tab| rows(tab, c)).collect()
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

        let g = graphics(&nvidia);
        assert!(g.contains(&What::Reflex) && g.contains(&What::FramegenLevel));
        assert!(!g.contains(&What::AntiLag) && !g.contains(&What::Framegen) && !g.contains(&What::FramegenTarget));
        // 2026-12-22. An AMD card: cmac's rows, with Anti-Lag 2 and no Reflex or DLSS 5.
        let g = graphics(&amd);
        assert!(g.contains(&What::AntiLag) && g.contains(&What::FramegenLevel));
        assert!(!g.contains(&What::Framegen) && !g.contains(&What::FramegenTimes) && !g.contains(&What::FramegenTarget));
        assert!(!g.contains(&What::Reflex) && !g.contains(&What::Neural));
        let g = graphics(&other);
        assert!(!g.contains(&What::Reflex) && !g.contains(&What::AntiLag), "neither maker's own on another card");
        for c in [&nvidia, &amd, &other] {
            assert!(graphics(c).contains(&What::Sharpen), "{:?}", c.maker);
        }
        for c in [&nvidia, &amd, &other] {
            let g = graphics(c);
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
                assert!(!graphics(&c).contains(&What::RtParts), "{:?}", c.maker);
            }
        }

        // Advanced.
        // (Mudskipper's renderer, shader cache and warm-up rows were an AMD card's.)
        // (2026-12-22: no card plays Mudskipper's engine now; one engine for both makers.)
        let p = rows(Tab::Advanced, &amd);
        assert!(!p.contains(&What::Shaders) && !p.contains(&What::Prepare) && !p.contains(&What::Fast));
        assert!(!p.contains(&What::DlssFiles), "no DLSS files on an AMD card");
        let p = rows(Tab::Advanced, &nvidia);
        assert!(p.contains(&What::CompileFirst) && p.contains(&What::DlssFiles) && p.contains(&What::Overrides));
        // (The performance overlay sits with the display's rows since
        // 2026-12-19, as vodka 0.8.1's Display > Overlays has it.)
        assert!(!p.contains(&What::PerfOverlay) && graphics(&nvidia).contains(&What::PerfOverlay));
        assert!(!p.contains(&What::Shaders) && !p.contains(&What::Prepare) && !p.contains(&What::Fast));
        assert!(!rows(Tab::Advanced, &other).contains(&What::DlssFiles));
        for c in [&nvidia, &amd, &other] {
            assert_eq!(rows(Tab::Launcher, c), [What::ThemeTune]);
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

    /// 2026-12-24. A preset shows no graphics setting but the screen's and the player's own in it
    /// (ray tracing, the upscaler and its mode, frame generation); Custom a game's own
    /// graphics menu (ray tracing, frame generation, the upscaler, quality and distances), each
    /// of its settings one there is, under its own section; Advanced every setting there is.
    /// The settings that are no graphics settings stand in every view.
    #[test]
    fn a_preset_shows_no_graphics_settings_and_custom_its_own_menu() {
        for maker in [Maker::NvidiaRtx, Maker::Amd] {
            let c = Choices { maker, ..Choices::default() };
            let all = catalog::entries(&c, true);
            let ids = |view: View| all.iter().filter(|e| shows(view, e)).map(|e| e.id).collect::<Vec<_>>();
            let (preset, custom, advanced) = (ids(View::Preset(profiles::POTATO)), ids(View::Custom), ids(View::Advanced));
            assert_eq!(advanced.len(), all.len());
            for e in &all {
                let graphics = !catalog::NOT_GRAPHICS.contains(&e.group);
                assert_eq!(preset.contains(&e.id), !graphics || catalog::PRESET_SHOWS.contains(&e.id), "{maker:?} {:?}", e.id);
                if !graphics {
                    assert!(custom.contains(&e.id), "{maker:?} {:?}", e.id);
                }
            }
            for id in [Id::Row(What::Draw), Id::Row(What::Sharpen), Id::Key("CMAC_TEXTURE_DETAIL"), Id::Key("CMAC_CROWD_DENSITY"), Id::Ini("directional_shadow_quality"), Id::Key("CMAC_VSYNC"), Id::Row(What::Console)] {
                assert!(custom.contains(&id), "{maker:?}: {id:?} in Custom");
                assert!(!preset.contains(&id), "{maker:?}: {id:?} in a preset");
            }
            // The screen's, the frame cap and the player's own (2026-12-24): in a preset and in
            // Custom's own menu.
            for id in catalog::PRESET_SHOWS {
                assert!(custom.contains(&id) && preset.contains(&id), "{maker:?}: {id:?}");
            }
            // No other frame generation row in a preset (XeSS's, the backend, the old switch).
            for id in [Id::Row(What::XessFg), Id::Row(What::FgBackend), Id::Row(What::Framegen), Id::Row(What::FramegenTimes)] {
                assert!(!preset.contains(&id), "{maker:?}: {id:?} in a preset");
            }
            // Reflex on an RTX card, Anti-Lag 2 on AMD's.
            let latency = if maker == Maker::NvidiaRtx { What::Reflex } else { What::AntiLag };
            assert!(custom.contains(&Id::Row(latency)), "{maker:?}");
            // Advanced's own (Tune my PC, the Experimental levels) in Advanced alone.
            let advanced_own = |e: &&Entry| matches!(e.group, Group::Adaptive | Group::Advanced | Group::Experimental);
            assert!(all.iter().filter(advanced_own).all(|e| !preset.contains(&e.id)), "{maker:?}");
            for group in [Group::Adaptive, Group::Advanced, Group::Experimental] {
                assert!(all.iter().any(|e| e.group == group && !custom.contains(&e.id)), "{maker:?} {group:?}");
            }
        }
        // Each of Custom's own is a setting there is, and each section has one name.
        let every: Vec<Id> = [Maker::NvidiaRtx, Maker::Amd].into_iter().flat_map(|maker| catalog::entries(&Choices { maker, ..Choices::default() }, true)).map(|e| e.id).collect();
        let mut names = std::collections::HashMap::new();
        for e in catalog::entries(&Choices { maker: Maker::NvidiaRtx, ..Choices::default() }, true) {
            if let Some(((section, _), name)) = catalog::custom_place(e.id) {
                assert_eq!(*names.entry(section).or_insert(name), name, "{section}");
                assert!(!t(name).is_empty() && t(name) != name, "{name}: no text");
            }
        }
        for (id, ..) in catalog::custom_menu() {
            assert!(every.contains(id), "{id:?}: no such setting");
        }
        // Tabs: a preset's and Custom's, then Advanced's every one.
        assert_eq!(tabs_of(View::Preset(0)), &[Tab::Display, Tab::Game, Tab::Controller, Tab::Launcher]);
        assert_eq!((tab_in(View::Custom, Tab::Upscaling), tab_in(View::Preset(1), Tab::Quality), tab_in(View::Advanced, Tab::Graphics)), (Tab::Graphics, Tab::Display, Tab::Upscaling));
        assert_eq!(tabs_of(View::Advanced), &Tab::ALL);
        // The Advanced button: on and off, Custom then.
        LOOK.with_borrow_mut(|l| *l = Look::default());
        profiles::use_for_test(Some(profiles::CUSTOM), None);
        let c = Choices::default();
        assert_eq!(view_of(&c), View::Custom);
        assert!(page_act(Action::Advanced));
        assert_eq!(view_of(&c), View::Advanced);
        assert!(page_act(Action::Advanced));
        assert_eq!(view_of(&c), View::Custom);
        let mut p = c.clone();
        profiles::preset(&mut p, profiles::HIGH);
        profiles::use_for_test(Some(profiles::HIGH), None);
        assert_eq!(view_of(&p), View::Preset(profiles::HIGH));
        profiles::use_for_test(None, None);
    }

    /// Every group stands under one tab, and every setting under a heading
    /// of its own tab, each heading's place its own.
    #[test]
    fn every_setting_stands_under_a_tab_and_a_heading() {
        for group in Group::ALL {
            assert_eq!(Tab::ALL.iter().filter(|&&tab| groups_of(tab).contains(&group)).count(), 1, "{group:?}");
        }
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, neural: usize::from(maker == Maker::NvidiaRtx), ..Choices::default() };
            let mut names: Vec<(Group, u8, &str)> = Vec::new();
            for e in catalog::entries(&c, true) {
                let (place, name) = catalog::heading(&e);
                assert!(!t(name).is_empty() && !t(name).starts_with("look.") && !t(name).starts_with("launcher."), "{:?}: {name}", e.id);
                if let Some(other) = names.iter().find(|n| n.0 == e.group && (n.1 == place) != (n.2 == name)) {
                    panic!("{:?}: {name} and {}", e.id, other.2);
                }
                names.push((e.group, place, name));
            }
        }
    }

    /// The profile menu closes on any other action, and Reset all puts back
    /// the defaults while keeping the game's place and what else Extra holds.
    #[test]
    fn the_menu_closes_and_reset_puts_back_the_defaults() {
        LOOK.with_borrow_mut(|l| *l = Look::default());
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
        // (2026-12-24: a group's Reset puts back only what the page shows under it. In Custom's
        // own menu an Experimental level set in Advanced is not shown, so it stays.)
        profiles::use_for_test(Some(profiles::CUSTOM), None);
        assert_eq!(view_of(&quality), View::Custom);
        reset(&mut quality, Some(Group::Experimental)).unwrap();
        assert!(changed(Id::Ini("water_reflection_quality"), &quality, &d), "hidden in Custom's menu: kept");
        // (The launcher's own behaviours are files of the PC: not reset
        // here, Launcher's group is left alone.)
        LOOK.with_borrow_mut(|l| l.advanced = true);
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
        LOOK.with_borrow_mut(|l| l.advanced = false);
        profiles::use_for_test(None, None);
    }

    /// 2026-12-24: in a preset, the Display group's Reset puts back the rows the page shows
    /// there alone (the output, the window, the frame cap), never the console or VSync it
    /// hides; the frame cap stands with the screen's rows there. Picking a preset leaves
    /// Advanced, so Custom opens on its own menu again.
    #[test]
    fn a_presets_reset_leaves_what_it_hides() {
        LOOK.with_borrow_mut(|l| *l = Look::default());
        let mut c = Choices { maker: Maker::Amd, exe: "x.exe".into(), ..Choices::default() };
        profiles::preset(&mut c, profiles::LOW);
        profiles::use_for_test(Some(profiles::LOW), None);
        assert_eq!(view_of(&c), View::Preset(profiles::LOW));
        let shown = entries_in(view_of(&c), &c);
        assert!(shown.iter().any(|e| e.id == Id::Row(What::Cap) && e.group == Group::Display), "the frame cap with the screen's");
        assert!(!shown.iter().any(|e| e.id == Id::Row(What::Console) || e.id == Id::Key("CMAC_VSYNC")));
        let d = catalog::defaults(&c);
        catalog::set(Id::Key("CMAC_VSYNC"), 1, &mut c);
        catalog::set(Id::Row(What::Borderless), 0, &mut c);
        assert!(c.series_s && changed(Id::Row(What::Borderless), &c, &d));
        reset(&mut c, Some(Group::Display)).unwrap();
        assert!(!changed(Id::Row(What::Borderless), &c, &d), "shown: put back");
        assert!(c.series_s, "the console: the preset's, hidden, kept");
        assert!(changed(Id::Key("CMAC_VSYNC"), &c, &d), "VSync: hidden, kept");
        // Advanced off once a preset is picked.
        LOOK.with_borrow_mut(|l| l.advanced = true);
        advanced_off();
        assert!(!LOOK.with_borrow(|l| l.advanced));
        profiles::use_for_test(None, None);
    }

    /// 2026-12-24, the owner: "rt and resolution and upscale option must be avalible for all
    /// presets and frame gen". Every preset shows ray tracing, the upscaler's mode, the
    /// upscaler and frame generation on its Display tab, under Custom's own headings; changed
    /// there by their rows, the page stays on the preset; its Display Reset puts the preset's
    /// own back, and picking another preset puts that one's.
    #[test]
    fn a_preset_shows_and_keeps_the_players_rays_upscaler_and_frame_generation() {
        LOOK.with_borrow_mut(|l| *l = Look::default());
        let plays = catalog::PRESET_PLAYS;
        let at = |c: &Choices| plays.map(|id| catalog::options(id, c).1);
        for maker in [Maker::NvidiaRtx, Maker::Amd] {
            for n in 0..profiles::CUSTOM {
                let mut c = Choices { maker, exe: "x.exe".into(), ..Choices::default() };
                profiles::preset(&mut c, n);
                profiles::use_for_test(Some(n), None);
                assert_eq!(view_of(&c), View::Preset(n), "{maker:?} {n}");
                let shown = entries_in(view_of(&c), &c);
                for id in plays {
                    let e = shown.iter().find(|e| e.id == id).unwrap_or_else(|| panic!("{maker:?} {n}: {id:?} not shown"));
                    assert_eq!(e.group, Group::Display, "{maker:?} {n}: {id:?} on the preset's Display tab");
                    assert!(catalog::custom_place(id).is_some(), "{id:?}: a heading of Custom's own");
                }
                let own = at(&c);
                let d = catalog::defaults(&c);
                let rest = preset_rest(view_of(&c), &c);
                assert!(plays.iter().all(|&id| !changed(id, &c, rest_of(id, &d, rest.as_ref()))), "{maker:?} {n}: as the preset has them");
                // Each row to another value: still the preset.
                for (k, id) in plays.into_iter().enumerate() {
                    let count = catalog::options(id, &c).0.len();
                    if count > 1 {
                        catalog::set(id, (own[k] + 1) % count, &mut c);
                    }
                    assert_eq!(view_of(&c), View::Preset(n), "{maker:?} {n}: {id:?} changed");
                }
                assert_ne!(at(&c), own, "{maker:?} {n}: changed");
                assert!(plays.iter().any(|&id| changed(id, &c, rest_of(id, &d, rest.as_ref()))), "{maker:?} {n}");
                // The Display group's Reset: the preset's own again, and still the preset.
                let mut reset_c = c.clone();
                reset(&mut reset_c, Some(Group::Display)).unwrap();
                assert_eq!(at(&reset_c), own, "{maker:?} {n}: reset");
                assert_eq!(view_of(&reset_c), View::Preset(n));
                // Another preset picked: its own.
                for b in 0..profiles::CUSTOM {
                    let mut other = c.clone();
                    profiles::preset(&mut other, b);
                    let mut fresh = Choices { maker, exe: "x.exe".into(), ..Choices::default() };
                    profiles::preset(&mut fresh, b);
                    assert_eq!(at(&other), at(&fresh), "{maker:?} {n} then {b}");
                }
            }
        }
        // Custom and Advanced: as they were, these rows changed against this PC's defaults.
        profiles::use_for_test(Some(profiles::CUSTOM), None);
        let c = Choices { maker: Maker::Amd, ..Choices::default() };
        assert_eq!(view_of(&c), View::Custom);
        assert!(preset_rest(View::Custom, &c).is_none() && preset_rest(View::Advanced, &c).is_none());
        assert!(entries_in(View::Custom, &c).iter().filter(|e| plays.contains(&e.id)).all(|e| e.group != Group::Display));
        profiles::use_for_test(None, None);
    }
}
